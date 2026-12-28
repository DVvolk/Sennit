//! Parameter hints: a small box at the cursor with the signature of the call being typed and
//! the current parameter marked. The language server decides when the cursor left the call.
use super::Workbench;
use crate::bridge;
use crate::shape::Corners as _;
use gpui_kit::component::input::{EditorState, Escape};
use gpui_kit::component::{ActiveTheme as _, RopeExt};
use gpui_kit::*;
use lsp_types::{Documentation, ParameterLabel, SignatureHelp, SignatureInformation};
use std::ops::Range;

actions!(signature, [ParameterHints]);

/// Longest text shown under the signature.
const DOC_CHARS: usize = 240;

pub(crate) struct Hints {
    editor: Entity<EditorState>,
    /// The cursor and edit count of the last request.
    asked: (usize, u64),
    /// `None` until the first answer.
    help: Option<SignatureHelp>,
    /// The overload the user switched to, instead of the server's choice.
    picked: Option<usize>,
    _follow: Subscription,
    _request: Task<()>,
}

impl Workbench {
    /// After an edit: opens the hints when a character was typed that starts a call.
    pub(crate) fn hint_while_typing(
        &mut self,
        editor_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hints.is_some() || !self.settings.bool("parameter_hints") {
            return;
        }
        let Some(i) = self
            .editor_with_focus(window, cx)
            .filter(|&i| self.tabs[i].in_use().entity_id() == editor_id)
        else {
            return;
        };
        let Some(server) = self.server_for(&self.tabs[i].path) else {
            return;
        };
        let e = self.tabs[i].in_use().read(cx);
        let typed = e.cursor().checked_sub(1).and_then(|i| e.text().char_at(i));
        if typed.is_some_and(|c| server.signature_triggers().contains(&c)) {
            self.open_hints(i, window, cx);
        }
    }

    fn show_hints(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let able = self.focused_text_tab(window, cx).filter(|&i| {
            self.server_for(&self.tabs[i].path)
                .is_some_and(|s| s.supports("signatureHelpProvider"))
        });
        match able {
            Some(i) => {
                let editor = self.tabs[i].in_use().clone();
                editor.update(cx, |e, cx| e.focus(window, cx));
                self.open_hints(i, window, cx);
            }
            None => self.say("Parameter hints need a language server for this file.", cx),
        }
    }

    fn open_hints(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.tabs[i].in_use().clone();
        let follow = cx.observe_in(&editor, window, |this, _, window, cx| {
            this.follow_hints(window, cx)
        });
        self.hints = Some(Hints {
            editor,
            asked: (usize::MAX, 0),
            help: None,
            picked: None,
            _follow: follow,
            _request: Task::ready(()),
        });
        self.follow_hints(window, cx);
    }

    /// Asks again when the cursor or the text changed. No signature means the call is done.
    fn follow_hints(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = &self.hints else { return };
        let tab = self
            .tabs
            .iter()
            .find(|t| t.has_editor(h.editor.entity_id()));
        let Some((path, gen)) = tab.map(|t| (t.path.clone(), t.edit_gen)) else {
            self.hints = None;
            return;
        };
        let e = h.editor.read(cx);
        let now = (e.cursor(), gen);
        if now == h.asked {
            return;
        }
        let (text, pos) = (e.text().to_string(), e.text().offset_to_position(now.0));
        let Some(server) = self.server_for(&path) else {
            self.hints = None;
            return;
        };
        let request = cx.spawn_in(window, async move |this, cx| {
            let help = bridge::run(async move {
                server.change(&path, &text);
                server.signature_help(&path, pos).await.ok().flatten()
            })
            .await
            .ok()
            .flatten()
            .filter(|h| !h.signatures.is_empty());
            this.update(cx, |this, cx| {
                match (help, &mut this.hints) {
                    (Some(help), Some(h)) => {
                        // Another call has its own overloads.
                        let same = h.help.as_ref().is_some_and(|old| {
                            old.signatures.len() == help.signatures.len()
                                && old.signatures[0].label == help.signatures[0].label
                        });
                        if !same {
                            h.picked = None;
                        }
                        h.help = Some(help);
                    }
                    _ => this.hints = None,
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(h) = &mut self.hints {
            h.asked = now;
            // Replacing the task drops an older request, so answers never arrive out of order.
            h._request = request;
        }
    }

    /// Escape closes the hints, unless one of the editor's menus is open: that goes first.
    fn escape_hints(&mut self, cx: &mut Context<Self>) {
        let Some(h) = &self.hints else { return };
        let e = h.editor.read(cx);
        if h.help.is_none() || e.completion_menu_state().open || e.code_action_menu_state().open {
            return;
        }
        self.hints = None;
        cx.stop_propagation();
        cx.notify();
    }

    fn pick_overload(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(h) = &mut self.hints {
            if let Some(help) = &h.help {
                let n = help.signatures.len() as isize;
                let at = shown_index(help, h.picked) as isize;
                h.picked = Some((at + step).rem_euclid(n) as usize);
                cx.notify();
            }
        }
    }

    pub(crate) fn view_hints(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let h = self.hints.as_ref()?;
        if !h.editor.focus_handle(cx).is_focused(window) {
            self.hints = None;
            return None;
        }
        let help = h.help.as_ref()?;
        let at = shown_index(help, h.picked);
        let sig = help.signatures.get(at)?;
        let count = help.signatures.len();
        let active = active_parameter(help, at);
        let theme = cx.theme().clone();

        let marked = active.and_then(|p| parameter_range(sig, p)).map(|r| {
            let style = HighlightStyle {
                color: Some(theme.primary),
                font_weight: Some(FontWeight::BOLD),
                ..Default::default()
            };
            (r, style)
        });
        let label = StyledText::new(sig.label.clone()).with_highlights(marked);
        let about = active
            .and_then(|p| sig.parameters.as_ref()?.get(p)?.documentation.as_ref())
            .and_then(short_doc)
            .or_else(|| sig.documentation.as_ref().and_then(short_doc));

        let mut top = div().flex().items_start().gap_2();
        if count > 1 {
            let step = |id: &'static str, text: &'static str, by: isize| {
                div()
                    .id(id)
                    .px_1()
                    .corners_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    // On press, and nothing else: the editor keeps the keyboard.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            this.pick_overload(by, cx);
                        }),
                    )
                    .child(text)
            };
            top = top.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .text_color(theme.muted_foreground)
                    .child(step("hint-prev", "‹", -1))
                    .child(format!("{}/{count}", at + 1))
                    .child(step("hint-next", "›", 1)),
            );
        }
        let content = div()
            .id("parameter-hints")
            .occlude()
            .max_w(px(620.))
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .corners_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_md()
            .text_xs()
            .child(
                top.child(
                    div()
                        .min_w_0()
                        .font_family(theme.mono_font_family.clone())
                        .child(label),
                ),
            )
            .children(about.map(|t| div().text_color(theme.muted_foreground).child(t)));
        Some(at_cursor(h.editor.clone(), content.into_any_element()))
    }
}

/// Puts `content` just above the cursor's line, or below it where there is no room. The place
/// is worked out while drawing, after the editor's own layout, so it never lags behind.
fn at_cursor(editor: Entity<EditorState>, content: AnyElement) -> AnyElement {
    const GAP: Pixels = px(4.);
    let mut content = Some(content);
    let place = move |_: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let g = editor.read(cx).prepaint_caret_geometry()?;
        let line = g.cursor_bounds().origin.y + g.scroll_offset().y;
        let area = g.input_bounds();
        // Scrolled out of sight.
        if line + g.line_height() < area.top() || line > area.bottom() {
            return None;
        }
        let mut content = content.take()?;
        let room = window.viewport_size();
        let size = content.layout_as_root(
            size(
                AvailableSpace::Definite(room.width),
                AvailableSpace::Definite(room.height),
            ),
            window,
            cx,
        );
        let above = line - GAP - size.height;
        let y = if above >= px(0.) {
            above
        } else {
            line + g.line_height() + GAP
        };
        let x = g.cursor_bounds().origin.x.min(room.width - size.width);
        content.prepaint_at(point(x.max(px(0.)), y), window, cx);
        Some(content)
    };
    deferred(
        canvas(place, |_, content, window, cx| {
            if let Some(mut c) = content {
                c.paint(window, cx);
            }
        })
        .absolute()
        .size_0(),
    )
    .into_any_element()
}

/// The signature to show: the user's pick, else the server's choice.
fn shown_index(help: &SignatureHelp, picked: Option<usize>) -> usize {
    let at = picked.unwrap_or(help.active_signature.unwrap_or(0) as usize);
    at.min(help.signatures.len().saturating_sub(1))
}

fn active_parameter(help: &SignatureHelp, signature: usize) -> Option<usize> {
    let own = help.signatures.get(signature)?.active_parameter;
    own.or(help.active_parameter).map(|p| p as usize)
}

/// Where a parameter stands in the signature's label, in bytes. Servers give UTF-16 offsets
/// or just the parameter's text.
fn parameter_range(sig: &SignatureInformation, index: usize) -> Option<Range<usize>> {
    let params = sig.parameters.as_ref()?;
    match &params.get(index)?.label {
        ParameterLabel::LabelOffsets([a, b]) => {
            let byte = |units: u32| {
                let mut seen = 0;
                for (i, c) in sig.label.char_indices() {
                    if seen >= units {
                        return i;
                    }
                    seen += c.len_utf16() as u32;
                }
                sig.label.len()
            };
            let (a, b) = (byte(*a), byte(*b));
            (a < b).then_some(a..b)
        }
        ParameterLabel::Simple(_) => {
            // One after the other, so `b` is not found inside the `a: byte` before it.
            let mut from = sig.label.find('(').map_or(0, |i| i + 1);
            let mut range = None;
            for p in &params[..=index] {
                let ParameterLabel::Simple(text) = &p.label else {
                    return None;
                };
                let at = from + sig.label.get(from..)?.find(text.as_str())?;
                from = at + text.len();
                range = Some(at..from);
            }
            range.filter(|r| !r.is_empty())
        }
    }
}

/// The first paragraph of a documentation text.
fn short_doc(doc: &Documentation) -> Option<String> {
    let text = match doc {
        Documentation::String(s) => s,
        Documentation::MarkupContent(m) => &m.value,
    };
    let first = text.trim().split("\n\n").next()?;
    let line = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return None;
    }
    Some(match line.char_indices().nth(DOC_CHARS) {
        Some((i, _)) => format!("{}…", line[..i].trim_end()),
        None => line,
    })
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &ParameterHints, window, cx| this.show_hints(window, cx)))
        .capture_action(cx.listener(|this, _: &Escape, _, cx| this.escape_hints(cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sig(v: serde_json::Value) -> SignatureInformation {
        serde_json::from_value(v).unwrap()
    }

    #[core::prelude::v1::test]
    fn finds_the_parameter_in_the_label() {
        let s = sig(json!({"label": "f(é: 😀, b: u8)", "parameters": [
            {"label": [2, 7]}, {"label": [9, 14]}, {"label": [3, 3]}
        ]}));
        assert_eq!(&s.label[parameter_range(&s, 0).unwrap()], "é: 😀");
        assert_eq!(&s.label[parameter_range(&s, 1).unwrap()], "b: u8");
        assert_eq!(parameter_range(&s, 2), None);
        assert_eq!(parameter_range(&s, 9), None);

        let s = sig(json!({"label": "b(a: byte, b)", "parameters": [
            {"label": "a: byte"}, {"label": "b"}
        ]}));
        assert_eq!(parameter_range(&s, 1), Some(11..12));
    }

    #[core::prelude::v1::test]
    fn follows_the_servers_choice_until_the_user_picks() {
        let help: SignatureHelp = serde_json::from_value(json!({
            "signatures": [{"label": "f()"}, {"label": "f(a)", "activeParameter": 0}],
            "activeSignature": 1, "activeParameter": 3
        }))
        .unwrap();
        assert_eq!(shown_index(&help, None), 1);
        assert_eq!(shown_index(&help, Some(0)), 0);
        assert_eq!(shown_index(&help, Some(8)), 1);
        assert_eq!(active_parameter(&help, 1), Some(0));
        assert_eq!(active_parameter(&help, 0), Some(3));
    }

    #[core::prelude::v1::test]
    fn shortens_documentation() {
        let doc = |s: &str| short_doc(&Documentation::String(s.into()));
        assert_eq!(doc("One\ntwo.\n\nMore.").as_deref(), Some("One two."));
        assert_eq!(doc("  \n"), None);
        assert_eq!(
            doc(&"é".repeat(300)).unwrap().chars().count(),
            DOC_CHARS + 1
        );
    }
}
