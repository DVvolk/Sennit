//! Runs the program in the pane: starts and stops it, follows the project and the look of the app,
//! and takes in what it sends.
use super::super::{data_root, Workbench};
use super::canvas::{decode_frame, Canvas, Place};
use super::{decode, Picture, Running, Spec};
use crate::bridge;
use crate::colors::hex;
use ::panes::messages::{SavedBy, PROTOCOL};
use ::panes::{limits, Event, FromProgram, Start, Theme as PaneTheme, ToProgram};
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a program gets for its first message. The first start with `npx` or `uv` downloads.
const READY_TIME: Duration = Duration::from_secs(120);
/// How many lines of the log are kept, and how much of each.
const LOG_LINES: usize = 500;
const LOG_LINE: usize = 1000;

/// What decides the look that programs are told, cheap to compare.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Look {
    dark: bool,
    colors: [Hsla; 4],
    font_size: Pixels,
}

impl Look {
    fn now(theme: &Theme) -> Self {
        Self {
            dark: theme.is_dark(),
            colors: [
                theme.background,
                theme.foreground,
                theme.primary,
                theme.border,
            ],
            font_size: theme.font_size,
        }
    }
}

fn pane_theme(theme: &Theme) -> PaneTheme {
    let colors = [
        ("background", theme.background),
        ("foreground", theme.foreground),
        ("muted", theme.muted_foreground),
        ("border", theme.border),
        ("primary", theme.primary),
        ("success", theme.success),
        ("warning", theme.warning),
        ("danger", theme.danger),
    ];
    PaneTheme {
        dark: theme.is_dark(),
        colors: colors.map(|(n, c)| (n.to_string(), hex(c))).into(),
        font: theme.font_family.to_string(),
        font_size: theme.font_size.into(),
    }
}

/// Where a program keeps its files for a project.
fn data_dir(root: &Path, name: &str, folder: Option<&Path>) -> PathBuf {
    use sha2::{Digest, Sha256};
    let project = folder.map_or("no-project".to_string(), |f| {
        let hash = Sha256::digest(f.to_string_lossy().as_bytes());
        hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
    });
    root.join("panes").join(name).join(project)
}

/// The file a program wants to open, if it is in the project, also after links are followed.
fn file_in_project(folder: &Path, path: &str) -> Option<PathBuf> {
    let path = folder.join(path);
    let (real, folder) = (path.canonicalize().ok()?, folder.canonicalize().ok()?);
    (real.starts_with(folder) && real.is_file()).then_some(path)
}

impl Running {
    /// What the user should know about it, above its content.
    pub(super) fn notice(&self) -> Option<String> {
        if self.program.is_none() {
            Some(self.note.clone())
        } else if self.stuck {
            Some("The program does not respond. You can start it again.".into())
        } else {
            None
        }
    }

    pub(super) fn log(&mut self, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line.chars().take(LOG_LINE).collect());
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        eprintln!("[pane] {line}");
    }
}

impl Workbench {
    /// Shows a program in the pane. The one that is there is ended first.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub(crate) fn start_pane(&mut self, spec: Spec, window: &mut Window, cx: &mut Context<Self>) {
        self.panes.shown = true;
        self.panes.area.over = true;
        cx.notify();
        if self.panes.running.as_ref().is_some_and(|r| !r.ended()) {
            // It may hold on to its files until it is gone.
            self.stop_pane(cx);
            self.panes.next = Some(spec);
        } else {
            self.start_pane_now(spec, window, cx);
        }
    }

    pub(super) fn restart_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(spec) = self.panes.running.as_ref().map(|r| r.spec.clone()) {
            self.start_pane(spec, window, cx);
        }
    }

    pub(super) fn stop_pane(&mut self, cx: &mut Context<Self>) {
        self.panes.next = None;
        self.end_pane("You stopped the program.".into());
        cx.notify();
    }

    fn end_pane(&mut self, why: String) {
        if let Some(r) = &mut self.panes.running {
            if let Some(program) = r.program.take() {
                program.stop();
                r.stopping = true;
                r.note = why;
            }
        }
    }

    fn start_pane_now(&mut self, spec: Spec, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.workspace.clone();
        let data = data_dir(&data_root(), &spec.name, folder.as_deref());
        let theme = cx.theme();
        let look = Look::now(theme);
        let mut running = Running {
            title: spec.title.clone(),
            folder: folder.clone(),
            program: None,
            ready: false,
            stuck: false,
            stopping: false,
            size: None,
            look: Some(look),
            log: VecDeque::new(),
            view: None,
            canvas: None,
            pictures: HashMap::new(),
            kept: Default::default(),
            offer: None,
            visible: false,
            note: "Starting…".into(),
            _events: Task::ready(()),
            _ready: Task::ready(()),
            spec,
        };
        let cwd = self.agent_cwd();
        let access = self
            .panes
            .access
            .entry(running.spec.name.clone())
            .or_default();
        if access.token.is_empty() {
            // Without one, the program offers no tools.
            access.token = ::panes::token::new().unwrap_or_default();
        }
        let start = Start {
            command: running.spec.command.clone(),
            folder: cwd,
            hello: ToProgram::Hello {
                protocol: PROTOCOL,
                app: format!("{} {}", crate::brand::APP_NAME, crate::update::CURRENT),
                os: std::env::consts::OS.into(),
                folder: folder.map(|f| f.to_string_lossy().into_owned()),
                data_dir: data.to_string_lossy().into_owned(),
                theme: pane_theme(theme),
                mcp_token: access.token.clone(),
                mcp_port: access.port,
            },
        };
        let started = std::fs::create_dir_all(&data)
            .map_err(|e| format!("Could not create the folder for its files: {e}"))
            .and_then(|()| {
                let _guard = bridge::enter();
                ::panes::start(start).map_err(|e| format!("The program was not started: {e}."))
            });
        match started {
            Err(e) => running.note = e,
            Ok((program, mut events)) => {
                running.program = Some(program);
                running._events = cx.spawn_in(window, async move |this, cx| {
                    while let Some(event) = events.recv().await {
                        // One after the other: a program that is too fast has to wait.
                        let taken = match event {
                            Event::Message(FromProgram::Image { id, format }, bytes) => {
                                let picture = cx
                                    .background_spawn(async move { decode(&bytes, format) })
                                    .await;
                                this.update(cx, |this, cx| this.pane_picture(id, picture, cx))
                            }
                            Event::Message(
                                FromProgram::Frame {
                                    seq,
                                    format,
                                    width,
                                    height,
                                },
                                bytes,
                            ) => {
                                let picture = cx
                                    .background_spawn(async move {
                                        decode_frame(bytes, format, width, height)
                                    })
                                    .await;
                                this.update(cx, |this, cx| this.pane_frame(seq, picture, cx))
                            }
                            event => this.update_in(cx, |this, window, cx| {
                                this.pane_event(event, window, cx)
                            }),
                        };
                        if taken.is_err() {
                            break;
                        }
                    }
                });
                let name = running.spec.name.clone();
                running._ready = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(READY_TIME).await;
                    this.update(cx, |this, cx| {
                        let late = |r: &Running| !r.ready && r.spec.name == name;
                        if this.panes.running.as_ref().is_some_and(late) {
                            this.end_pane("The program did not say it was ready in time.".into());
                            cx.notify();
                        }
                    })
                    .ok();
                });
            }
        }
        self.panes.running = Some(running);
        cx.notify();
    }

    fn pane_picture(
        &mut self,
        id: String,
        picture: Result<Picture, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        let fits = picture.and_then(|p| {
            let (w, h) = p.size();
            let others = r.pictures.iter().filter(|(other, _)| **other != id);
            limits::room_for(others.map(|(_, p)| p.size()), w, h)
                .map(|()| p)
                .map_err(|e| e.to_string())
        });
        match fits {
            Ok(picture) => {
                r.pictures.insert(id, picture);
                cx.notify();
            }
            Err(text) => {
                r.log(&text);
                self.panes.send(ToProgram::Error { text });
            }
        }
    }

    fn pane_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let after_input = self.panes.after_input();
        let Some(r) = &mut self.panes.running else {
            return;
        };
        match event {
            Event::Message(message, _) => match message {
                FromProgram::Ready { protocol, mcp_port } => {
                    if protocol != PROTOCOL {
                        let why = format!(
                            "The program speaks version {protocol} of the protocol, and {} speaks version {PROTOCOL}.",
                            crate::brand::APP_NAME
                        );
                        self.end_pane(why);
                    } else {
                        r.ready = true;
                        r.note = "Nothing to show yet.".into();
                        if let Some(access) = self.panes.access.get_mut(&r.spec.name) {
                            access.port = mcp_port;
                        }
                    }
                }
                FromProgram::Title { title } => r.title = title,
                FromProgram::View { root } => {
                    r.kept.new_view(&root);
                    r.view = Some(root);
                    self.panes.end_canvas();
                }
                FromProgram::Canvas { label } => match &mut r.canvas {
                    Some(canvas) => canvas.label = label.into(),
                    None => r.canvas = Some(Canvas::new(label, window, cx)),
                },
                FromProgram::Copy { text } if after_input => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }
                FromProgram::OpenFile { path, line } if after_input => {
                    self.pane_opens_file(path, line, window, cx)
                }
                FromProgram::Offer { text, image } if after_input => {
                    self.pane_offers(&text, image.as_deref())
                }
                FromProgram::Copy { .. }
                | FromProgram::OpenFile { .. }
                | FromProgram::Offer { .. } => self.panes.send(ToProgram::Error {
                    text: "This works only right after the user clicked in the pane.".into(),
                }),
                FromProgram::Log { text } => {
                    r.log(&text);
                    return;
                }
                _ => return,
            },
            Event::Unusable { why, line, seq } => {
                r.log(&format!("{why}: {line}"));
                self.panes.send(ToProgram::Error { text: why });
                if let Some(seq) = seq {
                    self.panes.send(ToProgram::Drawn { seq, shown: false });
                }
                return;
            }
            Event::Stuck(stuck) => r.stuck = stuck,
            Event::Log(line) => {
                r.log(&line);
                return;
            }
            Event::Exited(why) => {
                r.program = None;
                // Why the app ended it says more.
                if !std::mem::take(&mut r.stopping) {
                    r.note = why;
                }
                if let Some(next) = self.panes.next.take() {
                    self.start_pane_now(next, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn pane_opens_file(
        &mut self,
        path: String,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.workspace.clone().filter(|_| self.remote.is_none()) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn(async move { file_in_project(&folder, &path) })
                .await;
            this.update_in(cx, |this, window, cx| match found {
                Some(path) => {
                    this.open_file_at(path, line.map(|l| l.saturating_sub(1)), window, cx)
                }
                None => this.panes.send(ToProgram::Error {
                    text: "There is no such file in the project.".into(),
                }),
            })
            .ok();
        })
        .detach();
    }

    /// Called on every render: a program works for one project, and may draw in the app's colors.
    pub(super) fn follow_app(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        if r.folder != self.workspace && !r.ended() && r.program.is_some() {
            let spec = r.visible.then(|| r.spec.clone());
            self.end_pane("Another project was opened.".into());
            self.panes.next = spec;
            return;
        }
        let look = Look::now(cx.theme());
        if r.look.replace(look) != Some(look) {
            let theme = pane_theme(cx.theme());
            self.panes.send(ToProgram::Theme(theme));
        }
    }

    /// Measures the pane, for programs that draw to its size.
    pub(super) fn pane_size_probe(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        canvas(
            move |bounds, window, cx| {
                let scale = window.scale_factor();
                let (width, height) = Place::of(bounds, scale).size;
                let size = (width, height, scale);
                me.update(cx, |this, _| {
                    if let Some(r) = &mut this.panes.running {
                        if r.size.replace(size) != Some(size) {
                            let (width, height, scale) = size;
                            this.panes.send(ToProgram::Size {
                                width,
                                height,
                                scale,
                            });
                        }
                    }
                })
                .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Tells the program about a file that was written, by a chat or the user.
    pub(crate) fn pane_file_written(&self, path: &Path, by: Option<i64>) {
        if self
            .workspace
            .as_ref()
            .is_some_and(|folder| path.starts_with(folder))
        {
            self.panes.send(ToProgram::Saved {
                path: path.to_string_lossy().into_owned(),
                by: if by.is_some() {
                    SavedBy::Agent
                } else {
                    SavedBy::User
                },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn each_project_has_its_own_files() {
        let dir = |folder: Option<&str>| data_dir(Path::new("d"), "tutor", folder.map(Path::new));
        assert_ne!(dir(Some("a")), dir(Some("b")));
        assert_eq!(dir(Some("a")), dir(Some("a")));
        assert!(dir(None).starts_with(Path::new("d").join("panes").join("tutor")));
    }

    #[core::prelude::v1::test]
    fn only_files_of_the_project_are_opened() {
        let d = std::env::temp_dir().join(format!("sennit-test-pane-open-{}", std::process::id()));
        let project = d.join("project");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("src").join("a.py"), "").unwrap();
        std::fs::write(d.join("secret.txt"), "").unwrap();
        let open = |path: &str| file_in_project(&project, path);
        assert!(open("src/a.py").is_some());
        assert!(open("../secret.txt").is_none());
        assert!(open(&d.join("secret.txt").to_string_lossy()).is_none());
        assert!(open("src").is_none());
        assert!(open("missing.py").is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
