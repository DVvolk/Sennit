//! The editor's language-server hooks for one open file: completion hover and go to
//! definition (merged with what extensions answer) and quick fixes. Each request first sends the
//! server the editor's current text, so answers never lag behind typing.
use crate::bridge;
use crate::ext_completions::is_basic;
use crate::ext_info::{merge_hover, ExtSource};
use crate::workbench::Workbench;
use gpui_kit::component::input::{CodeActionProvider, CompletionProvider, EditorState};
use gpui_kit::component::{Rope, RopeExt};
use gpui_kit::*;
use lsp_types::{
    CodeAction, CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse,
    Diagnostic, Hover, LocationLink,
};
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// What every hook needs: the server and the file.
#[derive(Clone)]
pub struct Doc {
    pub server: Arc<lsp::Server>,
    pub path: PathBuf,
}

impl Doc {
    /// Runs `f` against the server after syncing `text`; any failure gives `None`.
    fn ask<T: Send + 'static, F>(
        &self,
        text: &Rope,
        offset: usize,
        cx: &mut App,
        f: impl FnOnce(Arc<lsp::Server>, PathBuf, lsp_types::Position) -> F + Send + 'static,
    ) -> Task<Option<T>>
    where
        F: std::future::Future<Output = Result<T, lsp::Error>> + Send + 'static,
    {
        let pos = text.offset_to_position(offset);
        let text = text.to_string();
        let (server, path) = (self.server.clone(), self.path.clone());
        cx.spawn(async move |_| {
            bridge::run(async move {
                server.change(&path, &text);
                f(server, path, pos).await.ok()
            })
            .await
            .ok()
            .flatten()
        })
    }
}

/// Completion from the server plus whatever the extensions offer for this file.
pub struct LspCompletion {
    pub doc: Doc,
    pub extensions: Option<Rc<dyn CompletionProvider>>,
}

pub fn items_of(r: CompletionResponse) -> Vec<CompletionItem> {
    match r {
        CompletionResponse::Array(v) => v,
        CompletionResponse::List(l) => l.items,
    }
}

/// The names of the snippets a server offers itself.
fn blocks_in(items: &[CompletionItem]) -> HashSet<String> {
    let snippets = items
        .iter()
        .filter(|i| i.kind == Some(CompletionItemKind::SNIPPET));
    snippets.map(|i| i.label.trim().to_string()).collect()
}

impl CompletionProvider for LspCompletion {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let ext = self
            .extensions
            .as_ref()
            .map(|e| e.completions(text, offset, trigger, window, cx));
        let from_server = self.doc.ask(text, offset, cx, |s, p, pos| async move {
            s.completion(&p, pos).await
        });
        cx.spawn(async move |_| {
            let mut items = from_server
                .await
                .flatten()
                .map(items_of)
                .unwrap_or_default();
            if let Some(ext) = ext {
                if let Ok(r) = ext.await {
                    let theirs = blocks_in(&items);
                    let ours = items_of(r).into_iter();
                    items.extend(ours.filter(|i| !(is_basic(i) && theirs.contains(&i.label))));
                }
            }
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '>'))
    }
}

/// Hover from the server, with what the extensions show below it.
pub struct EditorHover {
    pub server: Option<Doc>,
    pub extensions: Option<ExtSource>,
}

impl gpui_kit::component::input::HoverProvider for EditorHover {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Option<Hover>>> {
        let server = self.server.as_ref().map(|doc| {
            doc.ask(text, offset, cx, |s, p, pos| async move {
                s.hover(&p, pos).await
            })
        });
        let ext = self.extensions.clone().map(|e| {
            let text = text.clone();
            cx.spawn(async move |_| e.hover(text, offset).await)
        });
        cx.spawn(async move |_| {
            let server = match server {
                Some(t) => t.await.flatten(),
                None => None,
            };
            let ext = match ext {
                Some(t) => t.await,
                None => None,
            };
            Ok(merge_hover(server, ext))
        })
    }
}

/// Go to definition: the server's answer, or the extensions' if it has none.
pub struct EditorDefinition {
    pub server: Option<Doc>,
    pub extensions: Option<ExtSource>,
}

/// An extension's (already checked) answer as the editor takes it.
fn link_to(d: extensions::Definition) -> Option<LocationLink> {
    let at = lsp_types::Position::new(d.line, d.column);
    let range = lsp_types::Range::new(at, at);
    Some(LocationLink {
        origin_selection_range: None,
        target_uri: lsp::uri::path_to_uri(&d.path)?,
        target_range: range,
        target_selection_range: range,
    })
}

impl gpui_kit::component::input::DefinitionProvider for EditorDefinition {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<LocationLink>>> {
        let server = self.server.as_ref().map(|doc| {
            doc.ask(text, offset, cx, |s, p, pos| async move {
                s.definition(&p, pos).await
            })
        });
        let (ext, text) = (self.extensions.clone(), text.clone());
        cx.spawn(async move |_| {
            let mut found = match server {
                Some(t) => t.await.unwrap_or_default(),
                None => Vec::new(),
            };
            if let (true, Some(ext)) = (found.is_empty(), ext) {
                let answer = ext.definition(text, offset).await;
                found.extend(answer.and_then(link_to));
            }
            Ok(found)
        })
    }
}

/// Quick fixes: the menu is the editor's, the edits are made by the workbench (they can
/// touch other files).
pub struct LspCodeActions {
    pub doc: Doc,
    pub wb: WeakEntity<Workbench>,
}

/// The problems a selection touches, for the server to find their fixes.
fn touching(list: &[Diagnostic], range: lsp_types::Range) -> Vec<Diagnostic> {
    list.iter()
        .filter(|d| d.range.start <= range.end && range.start <= d.range.end)
        .cloned()
        .collect()
}

/// The app's own row in the quick fix menu, where there is a problem.
const FIX_WITH_AI: &str = "Fix with AI";

/// A no-break space.
const PAD: char = '\u{a0}';
/// What fits in the editor's quick fix menu.
const MENU_CHARS: usize = 48;

/// The menu is as wide as its first row, which would cut off longer ones: pads that row
/// (the menu's font is monospaced).
fn fit_menu(mut list: Vec<CodeAction>) -> Vec<CodeAction> {
    let chars = |a: &CodeAction| a.title.chars().count();
    let widest = list.iter().map(chars).max().unwrap_or(0).min(MENU_CHARS);
    if let Some(first) = list.first_mut() {
        let missing = widest.saturating_sub(chars(first));
        first.title.extend(std::iter::repeat_n(PAD, missing));
    }
    list
}

impl CodeActionProvider for LspCodeActions {
    fn id(&self) -> SharedString {
        "lsp".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<CodeAction>>> {
        let text = state.read(cx).text().clone();
        let span = lsp_types::Range::new(
            text.offset_to_position(range.start),
            text.offset_to_position(range.end),
        );
        let path = self.doc.path.clone();
        let problems = self
            .wb
            .update(cx, |wb, _| {
                wb.offered_fixes(&path)
                    .map(|all| touching(all, span))
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let any = !problems.is_empty();
        let answer = self
            .doc
            .ask(&text, range.start, cx, move |s, p, _| async move {
                s.code_actions(&p, span, &problems).await
            });
        let wb = self.wb.clone();
        cx.spawn(async move |cx| {
            let list = answer.await;
            if !any && list.as_ref().is_none_or(Vec::is_empty) {
                let text = match list {
                    Some(_) => "No quick fixes here.",
                    None => "The language server did not answer.",
                };
                wb.update(cx, |wb, cx| wb.say(text, cx)).ok();
            }
            let mut list = list.unwrap_or_default();
            if any {
                list.push(CodeAction {
                    title: FIX_WITH_AI.into(),
                    ..Default::default()
                });
            }
            Ok(fit_menu(list))
        })
    }

    fn perform_code_action(
        &self,
        state: Entity<EditorState>,
        mut action: CodeAction,
        _push_to_history: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>> {
        action
            .title
            .truncate(action.title.trim_end_matches(PAD).len());
        let (wb, server) = (self.wb.clone(), self.doc.server.clone());
        // The editor is being updated right now, and the workbench will want to change it.
        window.defer(cx, move |window, cx| {
            // The box with the problem this is for.
            state.update(cx, |s, cx| s.clear_diagnostic_popover(cx));
            wb.update(cx, |wb, cx| {
                if action.title == FIX_WITH_AI && action.edit.is_none() && action.command.is_none()
                {
                    wb.fix_with_ai(window, cx);
                } else {
                    wb.run_code_action(server, action, window, cx);
                }
            })
            .ok();
        });
        Task::ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::Position;

    #[core::prelude::v1::test]
    fn the_first_row_makes_room_for_the_others() {
        let a = |t: &str| CodeAction {
            title: t.into(),
            ..Default::default()
        };
        let list = fit_menu(vec![a("fix"), a("longer")]);
        assert_eq!(list[0].title, "fix\u{a0}\u{a0}\u{a0}");
        assert_eq!(list[0].title.trim_end_matches(PAD), "fix");
        assert_eq!(list[1].title, "longer");
        assert!(fit_menu(vec![]).is_empty());
    }

    #[core::prelude::v1::test]
    fn picks_the_problems_under_the_selection() {
        let at = |l, a, b| lsp_types::Range::new(Position::new(l, a), Position::new(l, b));
        let d = |range| Diagnostic {
            range,
            ..Default::default()
        };
        let all = [d(at(1, 4, 8)), d(at(1, 10, 12)), d(at(3, 0, 2))];
        assert_eq!(touching(&all, at(1, 8, 8)).len(), 1);
        assert_eq!(touching(&all, at(1, 0, 20)).len(), 2);
        assert!(touching(&all, at(2, 0, 0)).is_empty());
    }
}
