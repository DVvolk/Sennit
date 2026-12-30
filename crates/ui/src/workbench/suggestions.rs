//! The list of suggestions while typing, with the selected one's description next to it.
//!
//! The editor component has such a list, but it draws a description at its full height, which
//! pushes the whole list to the top of the window. So `Suggest` keeps the answers from it and
//! gives them to the workbench, which draws the list and puts in what is picked.
use super::snippet_stops::Offer;
use super::{with_scrollbar, Workbench};
use crate::lsp_providers::items_of;
use crate::shape::Corners as _;
use extensions::{expand_snippet, Expansion, Stop};
use gpui_kit::component::input::{
    highlight_characters, CompletionProvider, EditorState, Enter, Escape, MoveDown, MoveUp,
};
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{ActiveTheme as _, Rope, RopeExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, Documentation,
    InsertTextFormat, MarkupKind, Position,
};
use std::ops::Range;
use std::rc::Rc;

const ROW: Pixels = px(24.);
/// Rows shown at once; the rest scrolls.
const ROWS: usize = 10;
const LIST_WIDTH: Pixels = px(360.);
const ABOUT_WIDTH: Pixels = px(420.);
/// Tallest description, next to the list and (where there is no room there) under it.
const ABOUT_HEIGHT: Pixels = px(240.);
const ABOUT_HEIGHT_UNDER: Pixels = px(140.);
const GAP: Pixels = px(4.);
/// Longest description that is shown, in bytes.
const ABOUT_MAX: usize = 20_000;
/// A detail longer than this does not fit in its row and is repeated in the description.
const DETAIL_CHARS: usize = 24;
/// A cursor further from the start of the word than this is somewhere else.
const WORD_MAX: usize = 200;

/// Asks `from` for suggestions and shows them in the workbench's list.
pub(crate) struct Suggest {
    pub from: Rc<dyn CompletionProvider>,
    pub wb: WeakEntity<Workbench>,
    pub editor: WeakEntity<EditorState>,
}

impl CompletionProvider for Suggest {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let answer = self.from.completions(text, offset, trigger, window, cx);
        let (wb, editor, text) = (self.wb.clone(), self.editor.clone(), text.clone());
        // The editor drops this task when it asks again, so an old answer never shows.
        window.spawn(cx, async move |cx| {
            let items = answer.await.map(items_of).unwrap_or_default();
            wb.update_in(cx, |wb, window, cx| {
                if let Some(editor) = editor.upgrade() {
                    wb.show_suggestions(editor, &text, offset, items, window, cx);
                }
            })
            .ok();
            // Nothing for the editor's own list, which so never opens.
            Ok(CompletionResponse::Array(Vec::new()))
        })
    }

    fn is_completion_trigger(&self, offset: usize, new_text: &str, cx: &mut App) -> bool {
        self.from.is_completion_trigger(offset, new_text, cx)
    }
}

pub(crate) struct Suggestions {
    editor: Entity<EditorState>,
    /// Where the word being typed starts.
    start: usize,
    /// The cursor when the source was asked, and now.
    asked: Position,
    at: usize,
    word: String,
    all: Vec<CompletionItem>,
    /// What fits the word, best first.
    shown: Vec<usize>,
    selected: usize,
    /// Changes with the selected row, so that each description starts at its top.
    serial: usize,
    scroll: UniformListScrollHandle,
    _follow: Subscription,
}

impl Suggestions {
    fn selected_item(&self) -> Option<&CompletionItem> {
        self.all.get(*self.shown.get(self.selected)?)
    }

    fn select(&mut self, row: usize) {
        self.selected = row;
        self.serial += 1;
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// How well a suggestion fits what was typed; lower is better, `None` is not at all.
fn fit(name: &str, word: &str) -> Option<u8> {
    if word.is_empty() || name == word {
        return Some(0);
    }
    if name.starts_with(word) {
        return Some(1);
    }
    let (name, word) = (name.to_lowercase(), word.to_lowercase());
    if name.starts_with(&word) {
        return Some(2);
    }
    let mut rest = name.chars();
    word.chars()
        .all(|c| rest.any(|n| n == c))
        .then_some(if name.contains(&word) { 3 } else { 4 })
}

fn is_snippet(item: &CompletionItem) -> bool {
    item.insert_text_format == Some(InsertTextFormat::SNIPPET)
        || item.kind == Some(lsp_types::CompletionItemKind::SNIPPET)
}

/// The suggestions that fit `word`, best first. Servers may send everything they know and
/// leave this to the editor.
fn arrange(items: &[CompletionItem], word: &str) -> Vec<usize> {
    let mut found: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let name = item.filter_text.as_ref().unwrap_or(&item.label).trim();
            let fit = fit(name, word)?;
            // `for` typed in full: the whole loop before the bare word.
            let bare = fit == 0 && !word.is_empty() && !is_snippet(item);
            let order = item.sort_text.as_ref().unwrap_or(&item.label);
            // Equally good for the server: `push` before `push_mut`.
            Some((fit, bare, order, name.len(), i))
        })
        .collect();
    found.sort();
    found.into_iter().map(|f| f.4).collect()
}

/// `body` as it goes into a line indented with `indent`: the lines after the first get the same
/// indentation, and the tabs they start with become the file's own `unit`.
fn laid_out(body: &Expansion, indent: &str, unit: &str) -> Expansion {
    let mut text = String::with_capacity(body.text.len());
    // Where each byte of the old text went.
    let mut moved = Vec::with_capacity(body.text.len() + 1);
    let mut leading = false;
    let mut chars = body.text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        moved.extend(std::iter::repeat_n(text.len(), c.len_utf8()));
        leading = c == '\n' || (leading && c == '\t');
        if c == '\t' && leading {
            text.push_str(unit);
        } else {
            text.push(c);
        }
        if c == '\n' {
            let blank = chars.peek().is_some_and(|(_, next)| *next == '\n');
            let stop = |s: &Stop| s.range.start == i + 1 || s.range.end == i + 1;
            if !blank || body.stops.iter().any(stop) {
                text.push_str(indent);
            }
        }
    }
    moved.push(text.len());
    let mut stops = body.stops.clone();
    for s in &mut stops {
        s.range = moved[s.range.start]..moved[s.range.end];
    }
    Expansion { text, stops }
}

/// What a suggestion puts in, and the range of `text` it replaces. `at` is the cursor now,
/// `asked` where it was when the suggestion was made.
fn insertion(
    item: &CompletionItem,
    text: &Rope,
    start: usize,
    asked: Position,
    at: usize,
) -> (Range<usize>, String) {
    let (range, new) = match &item.text_edit {
        Some(CompletionTextEdit::Edit(e)) => (Some(e.range), &e.new_text),
        Some(CompletionTextEdit::InsertAndReplace(e)) => (Some(e.insert), &e.new_text),
        None => (None, item.insert_text.as_ref().unwrap_or(&item.label)),
    };
    let range = match range {
        Some(r) => {
            // Typing went on since, and the end moved along with the cursor.
            let behind = r.end.character.saturating_sub(asked.character);
            text.position_to_offset(&r.start).min(at)..at + width(text, at, behind)
        }
        None => start..at,
    };
    (range, new.clone())
}

/// The bytes that `units` UTF-16 units after `from` take, at most to the end of the line.
fn width(text: &Rope, from: usize, units: u32) -> usize {
    let (mut seen, mut bytes) = (0, 0);
    for c in text.slice(from..).chars() {
        if seen >= units || c == '\n' {
            break;
        }
        seen += c.len_utf16() as u32;
        bytes += c.len_utf8();
    }
    bytes
}

/// A suggestion's changes away from the cursor (an import, or the `x.` in front of `x.if`), last
/// one first. Those behind the cursor on its line are left out: that text has moved.
fn other_edits(
    item: &CompletionItem,
    text: &Rope,
    main: &Range<usize>,
) -> Vec<(Range<usize>, String)> {
    let line = text.offset_to_position(main.start).line;
    let edits = item.additional_text_edits.iter().flatten();
    let mut edits: Vec<_> = edits
        .map(|e| {
            let r = text.position_to_offset(&e.range.start)..text.position_to_offset(&e.range.end);
            (r, e)
        })
        .filter(|(r, e)| r.start <= r.end && (r.end <= main.start || e.range.start.line > line))
        .map(|(r, e)| (r, e.new_text.clone()))
        .collect();
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    edits
}

/// The description of a suggestion as Markdown.
fn about(item: &CompletionItem) -> Option<String> {
    let (text, plain) = match item.documentation.as_ref()? {
        Documentation::String(s) => (s, true),
        Documentation::MarkupContent(m) => (&m.value, m.kind == MarkupKind::PlainText),
    };
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let cut = &text[..text.floor_char_boundary(ABOUT_MAX)];
    Some(match plain {
        true => super::chat_log::literal_markdown(cut),
        false => cut.to_string(),
    })
}

impl Workbench {
    fn show_suggestions(
        &mut self,
        editor: Entity<EditorState>,
        text: &Rope,
        offset: usize,
        items: Vec<CompletionItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = editor.read(cx);
        if e.cursor() != offset || e.text() != text || !editor.focus_handle(cx).is_focused(window) {
            return;
        }
        let typed = text.chars_at(offset).reversed().take_while(|c| is_word(*c));
        let start = offset - typed.map(char::len_utf8).sum::<usize>();
        let word = text.slice(start..offset).to_string();
        let shown = arrange(&items, &word);
        cx.notify();
        if shown.is_empty() {
            self.suggestions = None;
            return;
        }
        // The user may have gone down the list while the answer was on its way.
        let kept = self
            .suggestions
            .as_ref()
            .filter(|s| s.editor == editor && s.start == start && s.word == word && s.selected > 0)
            .and_then(|s| s.selected_item())
            .and_then(|old| shown.iter().position(|&i| items[i].label == old.label));
        let serial = self.suggestions.as_ref().map_or(0, |s| s.serial);
        let follow = cx.observe(&editor, |this, _, cx| this.follow_suggestions(cx));
        let mut list = Suggestions {
            editor,
            start,
            asked: text.offset_to_position(offset),
            at: offset,
            word,
            all: items,
            shown,
            selected: 0,
            serial,
            scroll: UniformListScrollHandle::new(),
            _follow: follow,
        };
        list.select(kept.unwrap_or(0));
        self.suggestions = Some(list);
    }

    /// Narrows the list while the word is typed, and closes it when the cursor leaves the word.
    fn follow_suggestions(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.suggestions else {
            return;
        };
        let e = s.editor.read(cx);
        let (at, text) = (e.cursor(), e.text());
        if at == s.at {
            return;
        }
        let near = at > s.start && at - s.start <= WORD_MAX && text.is_char_boundary(s.start);
        let word = near.then(|| text.slice(s.start..at).to_string());
        let word = word.filter(|w| w.chars().all(is_word));
        let shown = word.as_ref().map(|w| arrange(&s.all, w));
        match (word, shown) {
            (Some(word), Some(shown)) if !shown.is_empty() => {
                (s.at, s.word, s.shown) = (at, word, shown);
                s.select(0);
            }
            _ => self.suggestions = None,
        }
        cx.notify();
    }

    /// The list, if it is open for the editor that has the keyboard.
    fn open_suggestions(&mut self, window: &Window, cx: &App) -> Option<&mut Suggestions> {
        self.suggestions
            .as_mut()
            .filter(|s| s.editor.focus_handle(cx).is_focused(window))
    }

    fn step_suggestion(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.open_suggestions(window, cx) else {
            return;
        };
        let n = s.shown.len();
        s.select((s.selected + if up { n - 1 } else { 1 }) % n);
        cx.stop_propagation();
        cx.notify();
    }

    fn close_suggestions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_suggestions(window, cx).is_some() {
            self.suggestions = None;
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn enter_suggestion(&mut self, enter: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if enter.secondary || self.open_suggestions(window, cx).is_none() {
            return;
        }
        cx.stop_propagation();
        self.accept_suggestion(window, cx);
    }

    /// Puts the selected suggestion in the text.
    fn accept_suggestion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(s) = self.suggestions.take() else {
            return;
        };
        let Some(item) = s.selected_item() else {
            return;
        };
        let id = s.editor.entity_id();
        let tab = self.tabs.iter().find(|t| t.has_editor(id));
        let unit = match tab.map(|t| &t.applied) {
            Some(c) if !c.hard_tabs => " ".repeat(c.tab_size),
            _ => "\t".into(),
        };

        let text = s.editor.read(cx).text().clone();
        let (mut range, new) = insertion(item, &text, s.start, s.asked, s.at);
        let line = text.offset_to_position(range.start).line as usize;
        let indent = text.slice(text.line_start_offset(line)..range.start);
        let indent: String = indent
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect();
        let body = if item.insert_text_format == Some(InsertTextFormat::SNIPPET) {
            expand_snippet(&new)
        } else {
            // One of ours or an extension's, already taken apart.
            let offers = self.snippets.offers.borrow();
            let offer = offers.iter().find(|o| o.editor == id && o.body.text == new);
            offer.map_or_else(
                || Expansion {
                    text: new.clone(),
                    stops: Vec::new(),
                },
                |o| o.body.clone(),
            )
        };
        let body = laid_out(&body, &indent, &unit);

        let others = other_edits(item, &text, &range);
        if !others.is_empty() {
            s.editor.update(cx, |e, cx| {
                // Not typed by the user, so nothing to suggest anything for.
                let source = e.lsp_mut().completion_provider.take();
                for (r, new) in others {
                    if r.end <= range.start {
                        let by = |at: usize| at - r.len() + new.len();
                        range = by(range.start)..by(range.end);
                    }
                    let units = |at: usize| e.text().offset_to_offset_utf16(at);
                    let r = units(r.start)..units(r.end);
                    e.replace_text_in_range(Some(r), &new, window, cx);
                }
                e.lsp_mut().completion_provider = source;
            });
        }
        // Recognized when the editor reports the change, which starts its tab stops.
        *self.snippets.offers.borrow_mut() = match body.stops.is_empty() {
            true => Vec::new(),
            false => vec![Offer {
                editor: id,
                range: range.clone(),
                body: body.clone(),
            }],
        };
        let plain = CompletionItem {
            label: body.text,
            ..Default::default()
        };
        s.editor
            .update(cx, |e, cx| e.insert_completion(&plain, range, window, cx));
    }

    pub(crate) fn view_suggestions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.open_suggestions(window, cx).is_none() {
            self.suggestions = None;
        }
        let s = self.suggestions.as_ref()?;
        let item = s.selected_item()?;
        let theme = cx.theme().clone();
        let frame = || {
            div()
                .occlude()
                // The editor keeps the keyboard.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .corners_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .shadow_md()
                .text_xs()
        };
        let list = frame().w(LIST_WIDTH).p_1().child(
            uniform_list(
                "suggestion-rows",
                s.shown.len(),
                cx.processor(|this, rows: Range<usize>, _, cx| {
                    rows.filter_map(|row| this.suggestion_row(row, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .h(ROW * s.shown.len().min(ROWS) as f32)
            .track_scroll(&s.scroll),
        );

        let detail = item.detail.clone().filter(|d| !d.trim().is_empty());
        let docs = about(item);
        let detail = detail.filter(|d| docs.is_some() || d.chars().count() > DETAIL_CHARS);
        let serial = s.serial;
        let panel = (detail.is_some() || docs.is_some()).then(|| {
            let frame = frame().w(ABOUT_WIDTH);
            let mono = theme.mono_font_family.clone();
            let muted = theme.muted_foreground;
            move |height: Pixels, window: &mut Window, cx: &mut App| {
                let style = TextViewStyle::default()
                    .paragraph_gap(rems(0.5))
                    .heading_font_size(|_, base| base)
                    .code_block(
                        StyleRefinement::default()
                            .bg(transparent_black())
                            .p_0()
                            .border_0()
                            .text_size(rems(0.75)),
                    );
                let text = div()
                    .id(("suggestion-about", serial))
                    .max_h(height)
                    .overflow_y_scroll()
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(detail.map(|d| {
                        div()
                            .flex_none()
                            .font_family(mono)
                            .text_color(muted)
                            .child(d)
                    }))
                    .children(docs.map(|d| {
                        // Without the bar with the language and the copy button.
                        let docs = TextView::markdown(("suggestion-docs", serial), d)
                            .style(style)
                            .code_block_actions(|_, _, _| Empty);
                        div().flex_none().child(docs)
                    }));
                let bar = ("suggestion-bar", serial);
                frame
                    .child(with_scrollbar(bar, text, window, cx))
                    .into_any_element()
            }
        });
        Some(at_cursor(s.editor.clone(), list.into_any_element(), panel))
    }

    fn suggestion_row(&self, row: usize, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let s = self.suggestions.as_ref()?;
        let item = s.all.get(*s.shown.get(row)?)?;
        let theme = cx.theme();
        let marked = highlight_characters(&s.word, item).into_iter().map(|r| {
            let style = HighlightStyle {
                color: Some(theme.primary),
                ..Default::default()
            };
            (r, style)
        });
        let old = item.deprecated.unwrap_or(false);
        let detail = item.detail.as_ref().and_then(|d| d.lines().next());
        Some(
            div()
                .id(("suggestion", row))
                .h(ROW)
                .w_full()
                .px_2()
                .flex()
                .items_center()
                .gap_3()
                .corners_sm()
                .cursor_pointer()
                .when(row == s.selected, |d| d.bg(theme.list_active))
                .when(row != s.selected, |d| d.hover(|d| d.bg(theme.list_hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        if let Some(s) = &mut this.suggestions {
                            s.selected = row;
                        }
                        this.accept_suggestion(window, cx);
                    }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(relative(0.7))
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .when(old, |d| d.line_through())
                        .child(StyledText::new(item.label.clone()).with_highlights(marked)),
                )
                .children(detail.map(|d| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .text_color(theme.muted_foreground)
                        .child(d.to_string())
                })),
        )
    }
}

/// Where the description goes: next to the list if there is room, else on the list's far side
/// from the cursor.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Side {
    Right,
    Left,
    Beyond,
}

fn side(x: Pixels, room: Pixels) -> Side {
    if x + LIST_WIDTH + GAP + ABOUT_WIDTH <= room {
        Side::Right
    } else if x >= GAP + ABOUT_WIDTH {
        Side::Left
    } else {
        Side::Beyond
    }
}

/// Puts the list just below the cursor's line, or above it where there is more room, and the
/// description next to it. The list's place does not depend on the description, so it stays put
/// while going through the rows. Worked out while drawing, after the editor's own layout.
fn at_cursor<F>(editor: Entity<EditorState>, list: AnyElement, panel: Option<F>) -> AnyElement
where
    F: FnOnce(Pixels, &mut Window, &mut App) -> AnyElement + 'static,
{
    let place = move |_: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let mut list = list;
        let g = editor.read(cx).prepaint_caret_geometry()?;
        let top = g.cursor_bounds().origin.y + g.scroll_offset().y;
        let bottom = top + g.line_height();
        let area = g.input_bounds();
        // Scrolled out of sight.
        if bottom < area.top() || top > area.bottom() {
            return None;
        }
        let room = window.viewport_size();
        let free = size(
            AvailableSpace::Definite(room.width),
            AvailableSpace::Definite(room.height),
        );
        let below = room.height - bottom;
        let above = below < ABOUT_HEIGHT + GAP * 2. && top > below;
        let y = |height: Pixels, from: Pixels| match above {
            true => (top - from - height).max(px(0.)),
            false => bottom + from,
        };

        let shape = list.layout_as_root(free, window, cx);
        let x = g.cursor_bounds().origin.x;
        let x = x.min(room.width - LIST_WIDTH).max(px(0.));
        list.prepaint_at(point(x, y(shape.height, GAP)), window, cx);
        let mut drawn = vec![list];
        if let Some(panel) = panel {
            let side = side(x, room.width);
            let height = match side {
                Side::Beyond => ABOUT_HEIGHT_UNDER,
                _ => ABOUT_HEIGHT,
            };
            let mut panel = panel(height, window, cx);
            let size = panel.layout_as_root(free, window, cx);
            let at = match side {
                Side::Right => point(x + LIST_WIDTH + GAP, y(size.height, GAP)),
                Side::Left => point(x - GAP - size.width, y(size.height, GAP)),
                Side::Beyond => point(
                    x.min(room.width - size.width).max(px(0.)),
                    y(size.height, GAP * 2. + shape.height),
                ),
            };
            panel.prepaint_at(at, window, cx);
            drawn.push(panel);
        }
        Some(drawn)
    };
    deferred(
        canvas(place, |_, drawn, window, cx| {
            for mut element in drawn.into_iter().flatten() {
                element.paint(window, cx);
            }
        })
        .absolute()
        .size_0(),
    )
    .into_any_element()
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
        this.step_suggestion(true, window, cx);
    }))
    .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
        this.step_suggestion(false, window, cx);
    }))
    .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
        this.enter_suggestion(enter, window, cx);
    }))
    .capture_action(cx.listener(|this, _: &Escape, window, cx| this.close_suggestions(window, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(v: serde_json::Value) -> CompletionItem {
        serde_json::from_value(v).unwrap()
    }

    #[core::prelude::v1::test]
    fn the_best_fit_comes_first_and_the_rest_goes() {
        let items: Vec<_> = [
            json!({"label": "before", "sortText": "1"}),
            json!({"label": "For", "sortText": "1"}),
            json!({"label": "format", "sortText": "2"}),
            json!({"label": "forget", "sortText": "1"}),
            json!({"label": "for"}),
            json!({"label": "for", "kind": 15}),
            json!({"label": "flour", "sortText": "0"}),
            json!({"label": " fork(int a)", "filterText": "fork", "sortText": "0"}),
            json!({"label": "while"}),
        ]
        .into_iter()
        .map(item)
        .collect();
        assert_eq!(arrange(&items, "for"), [5, 4, 7, 3, 2, 1, 0, 6]);
        assert_eq!(arrange(&items, "").len(), items.len());
        assert!(arrange(&items, "forx").is_empty());

        let same = ["push_mut", "push"].map(|l| item(json!({"label": l, "sortText": "7"})));
        assert_eq!(arrange(&same, "pu"), [1, 0]);
    }

    #[core::prelude::v1::test]
    fn later_lines_follow_the_indentation() {
        let body = expand_snippet("fn ${1:f}() {\n\t$0\n\n\t\tx\ty\n}");
        let new = laid_out(&body, "  ", "    ");
        assert_eq!(new.text, "fn f() {\n      \n\n          x\ty\n  }");
        assert_eq!(&new.text[new.stops[0].range.clone()], "f");
        // The cursor ends up behind the indentation.
        assert_eq!(new.stops[1].range, 15..15);
        assert_eq!(laid_out(&body, "", "\t"), body);
        let at_start = laid_out(&expand_snippet("a\n$0\nb"), "\t", "\t");
        assert_eq!(
            (at_start.text.as_str(), at_start.stops[0].range.start),
            ("a\n\t\n\tb", 3)
        );
    }

    #[core::prelude::v1::test]
    fn replaces_the_word_as_it_is_now() {
        let edit = |a: u32, b: u32| {
            item(
                json!({"label": "x", "textEdit": {"newText": "print", "range": {
                "start": {"line": 1, "character": a}, "end": {"line": 1, "character": b}}}}),
            )
        };
        // Asked behind "pr", and "in" was typed since.
        let text = Rope::from("é\né prin()\n");
        let asked = Position::new(1, 4);
        let (r, new) = insertion(&edit(2, 4), &text, 6, asked, 10);
        assert_eq!(
            (text.slice(r).to_string().as_str(), new.as_str()),
            ("prin", "print")
        );
        // The server also wanted the bracket behind the cursor.
        assert_eq!(insertion(&edit(2, 5), &text, 6, asked, 10).0, 6..11);
        // Never past the end of the line.
        assert_eq!(insertion(&edit(2, 99), &text, 6, asked, 10).0, 6..12);
        let plain = item(json!({"label": "a", "insertText": "b"}));
        assert_eq!(insertion(&plain, &text, 6, asked, 10), (6..10, "b".into()));
    }

    #[core::prelude::v1::test]
    fn finds_the_changes_away_from_the_cursor() {
        let at = |l: u32, a: u32, b: u32, t: &str| {
            json!({"newText": t, "range": {
                "start": {"line": l, "character": a}, "end": {"line": l, "character": b}}})
        };
        let it = item(json!({"label": "if", "additionalTextEdits": [
            at(0, 0, 0, "use a;\n"), at(1, 0, 2, ""), at(1, 5, 6, "no"), at(2, 0, 1, "z")
        ]}));
        let text = Rope::from("top\nx.if ;\ny\n");
        let edits = other_edits(&it, &text, &(6..8));
        let edits: Vec<_> = edits.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
        assert_eq!(edits, [(11..12, "z"), (4..6, ""), (0..0, "use a;\n")]);
    }

    #[core::prelude::v1::test]
    fn descriptions_are_cut_and_plain_text_stays_plain() {
        let doc = |v| about(&item(json!({"label": "x", "documentation": v})));
        assert_eq!(doc(json!("a *b*")).as_deref(), Some("a \\*b\\*"));
        let md = json!({"kind": "markdown", "value": "a *b*"});
        assert_eq!(doc(md).as_deref(), Some("a *b*"));
        assert_eq!(doc(json!(" \n")), None);
        let long = json!({"kind": "markdown", "value": "é".repeat(ABOUT_MAX)});
        assert_eq!(doc(long).unwrap().len(), ABOUT_MAX);
    }

    #[core::prelude::v1::test]
    fn the_description_goes_where_there_is_room() {
        assert_eq!(side(px(100.), px(1600.)), Side::Right);
        assert_eq!(side(px(1000.), px(1600.)), Side::Left);
        assert_eq!(side(px(300.), px(1000.)), Side::Beyond);
    }
}
