//! The part of the Extensions page that lists what can be installed: the language servers of
//! `lsp::catalog`. The list is built into the app, so showing it asks nobody anything; only the
//! Install button goes online.
use super::{Screen, Workbench};
use crate::bridge;
use crate::shape::Corners as _;
use crate::widgets;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::*;
use gpui_kit::*;
use lsp::catalog::{self, Entry, Source, CATALOG};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Show {
    All,
    Servers,
    Extensions,
}

/// An install or removal that is running.
struct Job {
    done: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    removing: bool,
}

/// What is on this computer, by the id of the entry.
#[derive(Default)]
struct Found {
    /// Installed by the app: the version.
    own: HashMap<&'static str, String>,
    /// Installed by the user: where.
    on_path: HashMap<&'static str, PathBuf>,
}

pub(crate) struct Market {
    pub filter: Entity<InputState>,
    pub show: Show,
    found: Found,
    jobs: HashMap<&'static str, Job>,
    problems: HashMap<&'static str, String>,
}

/// The folder of the servers installed by the app.
pub(crate) fn servers_dir() -> PathBuf {
    super::data_root().join("servers")
}

/// Whether every word of the search is in one of the texts.
pub(crate) fn matches(query: &str, texts: &[&str]) -> bool {
    let all = texts.join(" ").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| all.contains(word))
}

fn look(root: &Path) -> Found {
    let dir = servers_dir();
    let mut found = Found::default();
    for e in CATALOG {
        if let Some(v) = lsp::install::installed(e, &dir) {
            found.own.insert(e.id, v);
        }
        let on_path = e.programs.iter().find_map(|p| agents::find_program(p));
        if let Some(p) = on_path.filter(|p| !lsp::servers::is_placeholder(p, root)) {
            found.on_path.insert(e.id, p);
        }
    }
    found
}

fn megabytes(bytes: u64) -> String {
    format!("{:.0} MB", (bytes as f64 / 1e6).max(1.))
}

/// How an entry gets here; `None` if it cannot be installed on this computer.
fn origin(e: &Entry) -> Option<String> {
    match &e.source {
        Source::Download(_) => e
            .file()
            .map(|f| format!("Downloads {} from github.com", megabytes(f.size))),
        Source::Npm(_) => Some("Installed with npm from the npm registry; needs Node.js".into()),
        Source::Go(_) => Some("Built with Go from its module proxy; needs Go".into()),
        Source::Manual(_) => None,
    }
}

impl Market {
    pub fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search by name or language, for example Python")
        });
        cx.subscribe_in(&filter, window, |_, _, ev: &InputEvent, _w, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            filter,
            show: Show::All,
            found: Found::default(),
            jobs: HashMap::new(),
            problems: HashMap::new(),
        }
    }
}

impl Workbench {
    /// Opens the Extensions page.
    pub(crate) fn show_extensions(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Extensions;
        self.look_for_servers(cx);
        cx.notify();
    }

    /// Opens the Extensions page at the server for a language.
    pub(crate) fn show_server_for(
        &mut self,
        lang: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(e) = catalog::for_language(lang) {
            self.market.show = Show::Servers;
            self.market
                .filter
                .update(cx, |f, cx| f.set_value(e.name, window, cx));
        }
        self.show_extensions(cx);
    }

    fn look_for_servers(&mut self, cx: &mut Context<Self>) {
        let root = self
            .workspace
            .clone()
            .or_else(std::env::home_dir)
            .unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let found = bridge::run(async move {
                tokio::task::spawn_blocking(move || look(&root))
                    .await
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, cx| {
                this.market.found = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Installs a server, brings it up to the version in the list, or removes it.
    fn change_server(
        &mut self,
        entry: &'static Entry,
        removing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.market.jobs.contains_key(entry.id) {
            return;
        }
        self.market.problems.remove(entry.id);
        if self.market.found.own.contains_key(entry.id) {
            // Windows does not let go of the files of a program that runs.
            self.stop_servers_of(entry, cx);
        }
        let (done, cancel) = (
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let job = Job {
            done: done.clone(),
            cancel: cancel.clone(),
            removing,
        };
        self.market.jobs.insert(entry.id, job);
        // It can take minutes, so it gets a thread of its own.
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let dir = servers_dir();
            let _ = tx.send(if removing {
                lsp::install::remove(entry, &dir)
            } else {
                let store = |bytes| done.store(bytes, Ordering::Relaxed);
                lsp::install::install(entry, &dir, &cancel, store)
            });
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.await.unwrap_or_else(|_| Err("it stopped".into()));
            this.update_in(cx, |this, window, cx| {
                let cancelled = this
                    .market
                    .jobs
                    .remove(entry.id)
                    .is_some_and(|j| j.cancel.load(Ordering::SeqCst));
                match result {
                    Ok(()) if removing => this.ext_notice = format!("Removed {}.", entry.name),
                    Ok(()) => this.ext_notice = format!("Installed {}.", entry.name),
                    Err(_) if cancelled => {}
                    Err(e) => {
                        this.market.problems.insert(entry.id, e);
                    }
                }
                this.restart_servers_of(entry, window, cx);
                this.look_for_servers(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Redraws the figure while it runs.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let going = this.update(cx, |this, cx| {
                cx.notify();
                this.market.jobs.contains_key(entry.id)
            });
            if !going.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    /// The search box and what to show.
    pub(super) fn market_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut chips = div().flex().gap_2();
        for (id, label, show) in [
            ("market-all", "All", Show::All),
            ("market-servers", "Language servers", Show::Servers),
            ("market-extensions", "Extensions", Show::Extensions),
        ] {
            chips = chips.child(widgets::chip(
                id,
                label,
                self.market.show == show,
                &theme,
                cx.listener(move |this, _, _w, cx| {
                    this.market.show = show;
                    cx.notify();
                }),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(input::Input::new(&self.market.filter).cleanable(true))
            .child(chips)
            .into_any_element()
    }

    /// The language servers that match the search; `None` if there are none.
    pub(super) fn market_servers(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let query = self.market.filter.read(cx).value().to_string();
        let mut list: Vec<&'static Entry> = CATALOG
            .iter()
            .filter(|e| {
                let programs = e.programs.join(" ");
                matches(&query, &[e.name, e.languages, &programs, "language server"])
            })
            .collect();
        if list.is_empty() {
            return None;
        }
        // What the open files need comes first, then what is there already.
        let needed: Vec<&str> = self
            .tabs
            .iter()
            .filter_map(|t| catalog::for_language(crate::workspace::language_name(&t.path)))
            .map(|e| e.id)
            .collect();
        list.sort_by_key(|e| {
            (
                !needed.contains(&e.id),
                !self.market.found.own.contains_key(e.id),
            )
        });
        let mut section = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(widgets::section_label("Language servers", &theme))
            .child(div().text_sm().text_color(theme.muted_foreground).child(
                "They find problems and give completion, hover text and definitions. This list comes with Sennit: nothing is contacted until you press Install. An installed server goes into Sennit's own folder and is used instead of one from elsewhere on this computer.",
            ));
        if !self.settings.bool("lsp_enabled") {
            section = section.child(widgets::banner(
                "Language servers are switched off in Settings > Editor.",
                theme.warning,
            ));
        } else if self.remote.is_some() {
            section = section.child(widgets::banner(
                "Language servers do not run for a folder on a server.",
                theme.warning,
            ));
        }
        for e in list {
            section = section.child(self.server_card(e, cx));
        }
        Some(section.into_any_element())
    }

    fn server_card(&self, e: &'static Entry, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let own = self.market.found.own.get(e.id);
        let on_path = self.market.found.on_path.get(e.id);
        let job = self.market.jobs.get(e.id);
        let outdated = own.is_some_and(|v| v != e.version);
        let failed = self.server_failure(e);
        let (status, color) = match (own, on_path) {
            _ if failed.is_some() => ("Does not work", theme.danger),
            (Some(_), _) if outdated => ("Update available", theme.warning),
            (Some(_), _) => ("Installed", theme.success),
            (None, Some(_)) => ("On this computer", theme.success),
            (None, None) => ("Not installed", muted),
        };
        let version = own.map_or(e.version, String::as_str);
        let small = |text: String| div().text_xs().text_color(muted).child(text);
        let mut card = widgets::card(&theme)
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(e.name))
                    .child(
                        div()
                            .text_xs()
                            .px_1p5()
                            .corners_pill()
                            .border_1()
                            .border_color(theme.border)
                            .text_color(muted)
                            .child(e.languages),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(color)
                            .child(widgets::dot(color))
                            .child(status),
                    ),
            )
            .child(div().text_sm().text_color(muted).child(e.about));
        let mut facts = Vec::new();
        if !version.is_empty() {
            facts.push(version.to_string());
        }
        if outdated {
            facts.push(format!("new: {}", e.version));
        }
        facts.push(e.license.to_string());
        let origin = origin(e);
        if own.is_none() || outdated {
            facts.extend(origin.clone());
        }
        card = card.child(small(facts.join(" · ")));
        if let Some(p) = on_path.filter(|_| own.is_none()) {
            card = card.child(small(format!("Found at {}", p.display())));
        }
        if let Source::Manual(how) = e.source {
            card = card.child(div().text_sm().child(how));
        } else if origin.is_none() {
            card = card.child(div().text_sm().child(
                "There is no download for this kind of computer. Your system's package manager may have it.",
            ));
        }
        let problem = self.market.problems.get(e.id).cloned();
        for text in problem.into_iter().chain(failed.clone()) {
            card = card.child(widgets::banner(text, theme.danger));
        }
        let mut buttons = div().flex().items_center().gap_2();
        if let Some(job) = job {
            let done = job.done.load(Ordering::Relaxed);
            let text = match e.file() {
                _ if job.removing => "Removing…".to_string(),
                Some(f) if done >= f.size => "Unpacking…".into(),
                Some(f) => format!("Downloading {} of {}", done / 1_000_000, megabytes(f.size)),
                None => "Installing…".into(),
            };
            buttons = buttons.child(small(text));
            if !job.removing {
                buttons = buttons.child(
                    Button::new(("server-cancel", index(e)))
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(move |this, _, _w, cx| {
                            if let Some(j) = this.market.jobs.get(e.id) {
                                j.cancel.store(true, Ordering::SeqCst);
                            }
                            cx.notify();
                        })),
                );
            }
        } else {
            if origin.is_some() && (own.is_none() || outdated) {
                let button = Button::new(("server-install", index(e)))
                    .small()
                    .label(if outdated { "Update" } else { "Install" })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_server(e, false, window, cx)
                    }));
                buttons =
                    buttons.child(if on_path.is_some() && own.is_none() && failed.is_none() {
                        button
                    } else {
                        button.primary()
                    });
            }
            if failed.is_some() {
                buttons = buttons.child(
                    Button::new(("server-again", index(e)))
                        .small()
                        .label("Try again")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.restart_servers_of(e, window, cx);
                            this.look_for_servers(cx);
                        })),
                );
            }
            if own.is_some() {
                buttons = buttons.child(
                    Button::new(("server-remove", index(e)))
                        .small()
                        .danger()
                        .label("Remove")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.change_server(e, true, window, cx)
                        })),
                );
            }
        }
        buttons = buttons.child(
            Button::new(("server-site", index(e)))
                .small()
                .ghost()
                .label("Website")
                .on_click(cx.listener(move |_, _, _w, cx| cx.open_url(e.website))),
        );
        card.child(buttons).into_any_element()
    }
}

/// A number for the ids of an entry's buttons.
fn index(e: &Entry) -> usize {
    CATALOG.iter().position(|o| o.id == e.id).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn searches_names_and_languages() {
        let texts = ["Pyright", "Python", "pyright-langserver"];
        assert!(matches("", &texts) && matches("PYTHON", &texts) && matches("lang pyr", &texts));
        assert!(!matches("python rust", &texts));
    }

    #[core::prelude::v1::test]
    fn says_where_a_server_comes_from() {
        let of = |id| origin(catalog::entry(id).unwrap());
        assert!(of("pyright").unwrap().contains("Node.js"));
        assert!(of("jdtls").is_none());
        assert_eq!(megabytes(15_817_564), "16 MB");
        assert_eq!(megabytes(10), "1 MB");
    }
}
