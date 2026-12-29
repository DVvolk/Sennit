//! Going to a name instead of a line: the outline of the open file (Ctrl+Shift+O) and a
//! search through the names of the whole project (Ctrl+T). Both come from the language
//! servers and are shown in the command palette.
use super::*;
use crate::bridge;
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use lsp::lsp_types::{Position, SymbolKind};
use lsp::Symbol;
use std::sync::Arc;
use std::time::Duration;

actions!(symbol_cmds, [FileOutline, FindSymbol]);

/// Servers can answer a short search with thousands of names.
const MOST_FOUND: usize = 200;

/// What the palette lists while it is used for names.
pub(crate) enum SymbolList {
    Outline {
        path: PathBuf,
        symbols: Vec<Symbol>,
    },
    Project {
        found: Vec<(PathBuf, Symbol)>,
        /// Shown when there is nothing to list.
        note: String,
        _search: Task<()>,
    },
}

/// A kind in a word, for the right side of a row.
fn kind_word(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::FILE => "file",
        SymbolKind::MODULE | SymbolKind::NAMESPACE | SymbolKind::PACKAGE => "module",
        SymbolKind::CLASS => "class",
        SymbolKind::METHOD => "method",
        SymbolKind::PROPERTY => "property",
        SymbolKind::FIELD => "field",
        SymbolKind::CONSTRUCTOR => "constructor",
        SymbolKind::ENUM => "enum",
        SymbolKind::INTERFACE => "interface",
        SymbolKind::FUNCTION => "function",
        SymbolKind::CONSTANT => "constant",
        SymbolKind::ENUM_MEMBER => "enum value",
        SymbolKind::STRUCT => "struct",
        SymbolKind::EVENT => "event",
        SymbolKind::OPERATOR => "operator",
        SymbolKind::TYPE_PARAMETER => "type parameter",
        SymbolKind::OBJECT => "object",
        SymbolKind::KEY => "key",
        SymbolKind::VARIABLE => "variable",
        _ => "value",
    }
}

/// Files of the project before those outside it (servers also list system headers), and in
/// both the best matches first: the exact name, names that start with it, names that contain it, then
/// the server's looser guesses. Equals keep the server's order.
pub(super) fn rank(found: &mut Vec<(PathBuf, Symbol)>, query: &str, root: &std::path::Path) {
    let query = query.trim().to_lowercase();
    found.sort_by_cached_key(|(path, s)| {
        let name = s.name.to_lowercase();
        let fit = match name.find(&query) {
            Some(0) if name.len() == query.len() => 0,
            Some(0) => 1,
            Some(_) => 2,
            None => 3,
        };
        (!path.starts_with(root), fit)
    });
    found.truncate(MOST_FOUND);
}

fn row(name: String, detail: String, side: String, indent: usize) -> impl Fn(&mut App) -> Div {
    move |cx| {
        let quiet = cx.theme().muted_foreground;
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .pl(px(14. * indent.min(8) as f32))
            .child(
                div()
                    .flex_none()
                    .max_w(px(320.))
                    .truncate()
                    .child(name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(quiet)
                    .child(detail.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(px(280.))
                    .truncate()
                    .text_xs()
                    .text_color(quiet)
                    .child(side.clone()),
            )
    }
}

impl Workbench {
    fn open_symbol_list(&mut self, list: SymbolList, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(cx);
        self.toggle_palette(window, cx);
        self.palette_symbols = Some(list);
    }

    pub(crate) fn show_outline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.focused_text_tab(window, cx).map(|i| &self.tabs[i]);
        let found = tab.and_then(|t| Some((t, self.server_for(&t.path)?)));
        let Some((tab, server)) = found.filter(|(_, s)| s.supports("documentSymbolProvider"))
        else {
            self.say("The outline needs a language server for this file.", cx);
            return;
        };
        let (path, text) = (tab.path.clone(), tab.editor.read(cx).value().to_string());
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move {
                server.change(&p, &text);
                server.outline(&p).await
            })
            .await
            .and_then(|r| r.map_err(|e| e.to_string()));
            this.update_in(cx, |this, window, cx| match res {
                // The user went on to something else while the server was thinking.
                Ok(_) if this.tabs.get(this.active).is_none_or(|t| t.path != path) => {}
                Ok(symbols) if symbols.is_empty() => {
                    this.say("The language server lists nothing in this file.", cx)
                }
                Ok(symbols) => {
                    this.open_symbol_list(SymbolList::Outline { path, symbols }, window, cx)
                }
                Err(e) => this.say(&format!("Outline: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn show_symbol_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.symbol_servers().is_empty() {
            let why =
                "Finding names needs a running language server: open a file of the project first.";
            self.say(why, cx);
            return;
        }
        let list = SymbolList::Project {
            found: Vec::new(),
            note: "Type part of a function, type or variable name.".into(),
            _search: Task::ready(()),
        };
        self.open_symbol_list(list, window, cx);
    }

    /// Asks every server for `query`. A newer query drops the one before it.
    fn search_symbols(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let query = query.trim().to_string();
        let servers = self.symbol_servers();
        let root = self.workspace.clone().unwrap_or_default();
        let Some(state) = self.palette.clone() else {
            return;
        };
        let Some(SymbolList::Project {
            found,
            note,
            _search,
        }) = &mut self.palette_symbols
        else {
            return;
        };
        let searching = !query.is_empty();
        state.update(cx, |s, cx| s.set_loading(searching, window, cx));
        if !searching {
            found.clear();
            *note = "Type part of a function, type or variable name.".into();
            *_search = Task::ready(());
            cx.notify();
            return;
        }
        *_search = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let q = query.clone();
            let answers = bridge::run(async move {
                let ask = |s: Arc<lsp::Server>| {
                    let q = q.clone();
                    tokio::spawn(async move { s.find_symbols(&q).await })
                };
                let asked: Vec<_> = servers.into_iter().map(ask).collect();
                let mut answers = Vec::new();
                for a in asked {
                    answers.extend(a.await);
                }
                answers
            })
            .await
            .unwrap_or_default();
            let (mut all, mut error) = (Vec::new(), None);
            for a in answers {
                match a {
                    Ok(list) => all.extend(list),
                    Err(e) => error = Some(e.to_string()),
                }
            }
            rank(&mut all, &query, &root);
            this.update_in(cx, |this, window, cx| {
                if let Some(SymbolList::Project { found, note, .. }) = &mut this.palette_symbols {
                    *found = all;
                    *note = error.unwrap_or_else(|| "No such name in the project.".into());
                    state.update(cx, |s, cx| s.set_loading(false, window, cx));
                    cx.notify();
                }
            })
            .ok();
        });
    }

    fn pick_symbol(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let place = match &self.palette_symbols {
            Some(SymbolList::Outline { path, symbols }) => {
                symbols.get(ix).map(|s| (path.clone(), s.at))
            }
            Some(SymbolList::Project { found, .. }) => {
                found.get(ix).map(|(path, s)| (path.clone(), s.at))
            }
            None => None,
        };
        self.close_palette(cx);
        if let Some((path, Position { line, character })) = place {
            self.open_file_at(path.clone(), Some(line as usize), window, cx);
            // On the name itself, so that F12 and Shift+F12 work from there. A file that is
            // still being opened gets only the line.
            if self.tabs.get(self.active).is_some_and(|t| t.path == path) {
                self.jump_active_to(line, character, window, cx);
            }
        }
    }

    /// The palette's list while it shows names.
    pub(super) fn symbol_command(
        &self,
        state: &Entity<CommandState>,
        cx: &mut Context<Self>,
    ) -> Option<Command> {
        let list = self.palette_symbols.as_ref()?;
        let item = |s: &Symbol, side: String| {
            let build = row(s.name.clone(), s.detail.clone(), side, s.depth);
            CommandItem::new()
                .label(s.name.clone())
                .child(move |_, cx| build(cx))
        };
        let me = cx.entity().downgrade();
        let command = Command::new(state).on_confirm({
            let me = me.clone();
            move |ix, window, cx| {
                me.update(cx, |this, cx| this.pick_symbol(ix.row, window, cx))
                    .ok();
            }
        });
        Some(match list {
            SymbolList::Outline { symbols, .. } => command
                .placeholder(format!("Outline ({}). Type to filter…", symbols.len()))
                .items(symbols.iter().map(|s| item(s, kind_word(s.kind).into()))),
            SymbolList::Project { found, note, .. } => {
                let note = note.clone();
                command
                    .placeholder("Find a name in the project…")
                    .filterable(false)
                    .on_query(move |query, window, cx| {
                        me.update(cx, |this, cx| this.search_symbols(query, window, cx))
                            .ok();
                    })
                    .items(found.iter().map(|(path, s)| {
                        item(s, format!("{}:{}", self.relative(path), s.at.line + 1))
                    }))
                    .empty(move |_, _, cx| {
                        div()
                            .p_3()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(note.clone())
                    })
            }
        })
    }
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &FileOutline, window, cx| this.show_outline(window, cx)))
        .on_action(
            cx.listener(|this, _: &FindSymbol, window, cx| this.show_symbol_search(window, cx)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn the_closest_names_come_first() {
        let names = ["readd", "a_d_d", "Address", "add", "added"];
        let mut found: Vec<_> = names
            .iter()
            .map(|n| {
                let s = Symbol {
                    name: n.to_string(),
                    kind: SymbolKind::FUNCTION,
                    detail: String::new(),
                    depth: 0,
                    at: Position::default(),
                };
                (PathBuf::from("/w/a.c"), s)
            })
            .collect();
        found.insert(0, (PathBuf::from("/usr/a.h"), found[3].1.clone()));
        rank(&mut found, " Add ", std::path::Path::new("/w"));
        let got: Vec<_> = found.iter().map(|(_, s)| s.name.as_str()).collect();
        assert_eq!(got, ["add", "Address", "added", "readd", "a_d_d", "add"]);
        assert_eq!(found[5].0, std::path::Path::new("/usr/a.h"));
    }
}
