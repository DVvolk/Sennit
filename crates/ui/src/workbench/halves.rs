//! The same file in both halves of a split editor. An editor state can be drawn only once,
//! so the second half gets one of its own, the mirror. The tab's own editor stays the
//! document: it alone is saved, copied for crash recovery and sent to the language server,
//! and it alone keeps the undo history. Edits in the mirror are made there too, and every
//! change of it is shown in the mirror. Cursors, selections and scrolling are per half.
//!
//! A mirror lives only while both halves show the file. When one of them leaves, the tab's
//! editor takes over the place of the half that stays.
use super::edit_ops::{self, Sel};
use super::{Tab, Workbench};
use gpui_kit::component::input::{
    EditorState, InputEdit, InputEditsEvent, InputEvent, Redo, Rope, RopeExt, Undo,
};
use gpui_kit::*;
use std::ops::Range;
use std::path::Path;
use std::time::Duration;

/// How long after the last edit in the mirror the other half gets its own cursor back. Until
/// then that cursor stays where the typing is, so that a word is one undo step.
const TYPING_PAUSE: Duration = Duration::from_millis(1000);

/// The second editor of a file shown in both halves.
pub(crate) struct Mirror {
    pub editor: Entity<EditorState>,
    /// It is the left half (the tab's own editor is then the right one).
    left: bool,
    /// It had the keyboard last.
    in_use: bool,
    /// The place of the tab's own editor while its cursor is lent to edits made here, and
    /// the count of those edits.
    lent: Option<View>,
    edits: u64,
    pub find_query: String,
    _subs: Vec<Subscription>,
}

/// Where a half is in the file.
#[derive(Clone)]
pub(crate) struct View {
    sels: Vec<Sel>,
    scroll: f64,
}

impl View {
    fn of(editor: &Entity<EditorState>, cx: &App) -> Self {
        let e = editor.read(cx);
        View {
            sels: e.selections(),
            scroll: e.scroll_y_f64(),
        }
    }

    fn put(self, editor: &Entity<EditorState>, cx: &mut App) {
        editor.update(cx, |e, cx| {
            let len = e.text().len();
            let clip = |(r, back): Sel| (r.start.min(len)..r.end.min(len), back);
            e.set_selections(self.sels.into_iter().map(clip).collect(), cx);
            // Last: setting the cursor scrolls to it.
            e.set_scroll_y_f64(self.scroll, cx);
        });
    }
}

/// Where `sels` belong after `range` was replaced by `new_len` bytes: with the text they were
/// at. Ends inside the replaced text keep their distance from its start as far as it goes.
fn moved(sels: &[Sel], range: &Range<usize>, new_len: usize) -> Vec<Sel> {
    let at = |p: usize| {
        if p >= range.end && !(range.is_empty() && p == range.start) {
            p - range.len() + new_len
        } else {
            p.min(range.start + new_len)
        }
    };
    let one = |(r, back): &Sel| (at(r.start)..at(r.end), *back);
    sels.iter().map(one).collect()
}

/// An edit that puts the same text in one or more places (several cursors), the last place in
/// the text first, so that each range is right for the text before the edit.
#[derive(Debug, PartialEq)]
struct TypedEdit {
    ranges: Vec<Range<usize>>,
    text: String,
}

impl TypedEdit {
    /// What an event reports, if that turns `old` into `new` and is of this kind.
    fn of(edits: &[(InputEdit, Rope)], old: &Rope, new: &Rope) -> Option<Self> {
        let (first, after) = edits.first()?;
        let text = after
            .slice(first.start_byte..first.new_end_byte)
            .to_string();
        let mut len = old.len();
        let mut from = old.len();
        for (e, after) in edits {
            let same = after.slice(e.start_byte..e.new_end_byte) == text.as_str();
            if !same || e.old_end_byte > from {
                return None;
            }
            len = len - (e.old_end_byte - e.start_byte) + text.len();
            from = e.start_byte;
        }
        (edits.last()?.1 == *new && len == new.len()).then(|| TypedEdit {
            ranges: edits
                .iter()
                .map(|(e, _)| e.start_byte..e.old_end_byte)
                .collect(),
            text,
        })
    }

    /// The selections to make it with. Undo brings them back, so what was deleted does not
    /// come back selected.
    fn cursors(&self) -> Vec<Sel> {
        match self.ranges.as_slice() {
            [r] if self.text.is_empty() => vec![(r.end..r.end, false)],
            all => all.iter().rev().map(|r| (r.clone(), false)).collect(),
        }
    }
}

/// Whether the new half is the left one when a file starts to show in both. The tab's own
/// editor stays in the half it was in.
fn stays(on_left: bool, on_right: bool, mirror_left: bool, in_use: bool) -> bool {
    match (on_left, on_right) {
        (true, false) => mirror_left,
        (false, true) => !mirror_left,
        _ => in_use,
    }
}

/// Makes one edit in an editor as an undo step of its own and leaves the place to the caller.
fn replace(
    editor: &Entity<EditorState>,
    range: Range<usize>,
    text: String,
    window: &mut Window,
    cx: &mut App,
) {
    editor.update(cx, |e, cx| {
        e.set_selected_range(range, cx);
        e.replace(text, window, cx);
    });
}

/// Makes `to` read like `from`. `to` keeps its place in the text and on the screen, or gets
/// `sels` as its selections and shows them. Returns the edit made.
fn follow(
    from: &Entity<EditorState>,
    to: &Entity<EditorState>,
    sels: Option<Vec<Sel>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<(Range<usize>, usize)> {
    if from.read(cx).text() == to.read(cx).text() {
        if let Some(sels) = sels {
            to.update(cx, |e, cx| e.set_selections(sels, cx));
        }
        return None;
    }
    let (new, old) = (from.read(cx).value(), to.read(cx).value());
    let edit = edit_ops::diff_edit(&old, &new, Vec::new());
    let (range, len) = (edit.range.clone(), edit.text.len());
    let mut view = View::of(to, cx);
    let keep = Anchor::of(to, &range, cx);
    replace(to, edit.range, edit.text, window, cx);
    match sels {
        Some(sels) => to.update(cx, |e, cx| {
            // From where it was, not from where the edit went.
            e.set_scroll_y_f64(view.scroll, cx);
            e.set_selections(sels, cx);
        }),
        None => {
            view.sels = moved(&view.sels, &range, len);
            view.scroll = keep.scroll(to, view.scroll, cx);
            view.put(to, cx);
        }
    }
    Some((range, len))
}

/// Keeps the text on screen in place when lines are added or removed above it.
struct Anchor {
    rows: usize,
    above: bool,
}

impl Anchor {
    fn of(editor: &Entity<EditorState>, range: &Range<usize>, cx: &App) -> Self {
        let e = editor.read(cx);
        let map = e.display_map();
        let top = e
            .line_height()
            .map_or(0., |h| -e.scroll_y_f64() / f64::from(f32::from(h)));
        Anchor {
            rows: map.display_row_count(),
            above: (map.offset_to_display_row(range.end, false) as f64) < top.floor(),
        }
    }

    fn scroll(&self, editor: &Entity<EditorState>, was: f64, cx: &App) -> f64 {
        let e = editor.read(cx);
        let Some(h) = e.line_height().filter(|_| self.above) else {
            return was;
        };
        let rows = e.display_map().display_row_count();
        let more = rows as f64 - self.rows as f64;
        (was - more * f64::from(f32::from(h))).min(0.)
    }
}

impl Tab {
    /// Its editors: its own, and the mirror while both halves show the file.
    pub(crate) fn editors(&self) -> impl Iterator<Item = &Entity<EditorState>> {
        std::iter::once(&self.editor).chain(self.mirror.as_ref().map(|m| &m.editor))
    }

    /// The editor the user works in: in a file shown in both halves, the one that had the
    /// keyboard last.
    pub(crate) fn in_use(&self) -> &Entity<EditorState> {
        match &self.mirror {
            Some(m) if m.in_use => &m.editor,
            _ => &self.editor,
        }
    }

    pub(crate) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.editors()
            .any(|e| e.focus_handle(cx).contains_focused(window, cx))
    }

    pub(crate) fn has_editor(&self, id: EntityId) -> bool {
        self.editors().any(|e| e.entity_id() == id)
    }

    /// The find-bar text last acted on in the editor with this id.
    pub(crate) fn find_query_of(&mut self, id: EntityId) -> &mut String {
        match &mut self.mirror {
            Some(m) if m.editor.entity_id() == id => &mut m.find_query,
            _ => &mut self.find_query,
        }
    }
}

impl Workbench {
    /// Gives the active file a second editor when the right half shows it too, and takes it
    /// away again when it does not. Runs before drawing, and before a jump into a file.
    pub(crate) fn settle_halves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle_side_pane();
        let right = self.side_tab();
        let both = right.filter(|&i| i == self.active && self.tabs[i].image.is_none());
        for i in 0..self.tabs.len() {
            if self.tabs[i].mirror.is_some() && both != Some(i) {
                self.end_mirror(i, i == self.active, right == Some(i), window, cx);
            }
        }
        if let Some(i) = both.filter(|&i| self.tabs[i].mirror.is_none()) {
            self.start_mirror(i, window, cx);
        }
        for (i, t) in self.tabs.iter_mut().enumerate() {
            // While both show it, the mirror knows.
            if t.mirror.is_none() {
                t.on_right = right == Some(i);
            }
        }
    }

    fn start_mirror(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let t = &self.tabs[i];
        let (path, owner, config) = (t.path.clone(), t.editor.clone(), t.applied.clone());
        let (marks, left) = (t.marks.clone(), t.on_right);
        let view = t.other_half.clone().unwrap_or_else(|| View::of(&owner, cx));
        let text = owner.read(cx).value();
        let editor = self.new_editor(&path, text.into(), &config, &marks, window, cx);
        self.install_completions(&editor, &path, cx);
        let id = editor.entity_id();
        let subs = vec![
            cx.subscribe_in(
                &editor,
                window,
                move |this, _, ev: &InputEditsEvent, window, cx| {
                    this.mirror_edited(id, ev, window, cx)
                },
            ),
            cx.subscribe_in(&editor, window, move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Focus) {
                    this.half_focused(id, cx);
                }
            }),
            cx.observe(&editor, |this, editor, cx| {
                this.find_as_you_type(&editor, cx);
                this.follow_blame(cx);
            }),
        ];
        view.put(&editor, cx);
        self.tabs[i].mirror = Some(Mirror {
            editor,
            left,
            in_use: true,
            lent: None,
            edits: 0,
            find_query: String::new(),
            _subs: subs,
        });
        self.hook_fixes(i, cx);
        self.show_diagnostics(&path, cx);
    }

    /// Ends the mirror of tab `i`, which now shows only on the left, only on the right, or not
    /// at all. The tab's own editor takes the place of the half that stays.
    fn end_mirror(
        &mut self,
        i: usize,
        on_left: bool,
        on_right: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mirror_catch_up(i, window, cx);
        let t = &mut self.tabs[i];
        let Some(m) = t.mirror.take() else { return };
        let here = View::of(&m.editor, cx);
        let there = m.lent.unwrap_or_else(|| View::of(&t.editor, cx));
        let (stay, go) = if stays(on_left, on_right, m.left, m.in_use) {
            (here, there)
        } else {
            (there, here)
        };
        t.other_half = Some(go);
        stay.put(&t.editor, cx);
        let focused = m.editor.focus_handle(cx).contains_focused(window, cx);
        if focused && (on_left || on_right) {
            t.editor.update(cx, |e, cx| e.focus(window, cx));
        }
    }

    /// Takes over what the mirror holds that its change events did not bring yet.
    fn mirror_catch_up(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let t = &self.tabs[i];
        let Some(m) = t.mirror.as_ref().filter(|m| m.in_use) else {
            return;
        };
        if m.editor.read(cx).text() != t.editor.read(cx).text() {
            let (from, to) = (m.editor.clone(), t.editor.clone());
            self.lend_cursor(i, cx);
            let edit = follow(&from, &to, None, window, cx);
            self.move_lent(i, edit);
        }
    }

    /// An edit in the mirror: makes the same one in the tab's own editor, which then reports
    /// it like any other (unsaved mark, auto save, language server).
    fn mirror_edited(
        &mut self,
        id: EntityId,
        ev: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = |t: &Tab| {
            t.mirror
                .as_ref()
                .is_some_and(|m| m.editor.entity_id() == id)
        };
        let Some(i) = self.tabs.iter().position(own) else {
            return;
        };
        let Some(m) = &self.tabs[i].mirror else {
            return;
        };
        let (mirror, owner) = (m.editor.clone(), self.tabs[i].editor.clone());
        let (new, old) = (
            mirror.read(cx).text().clone(),
            owner.read(cx).text().clone(),
        );
        // Also the echo of an edit that came from there.
        if new == old {
            return;
        }
        self.lend_cursor(i, cx);
        let edit = TypedEdit::of(ev.edits(), &old, &new).unwrap_or_else(|| {
            let e = edit_ops::diff_edit(&old.to_string(), &new.to_string(), Vec::new());
            TypedEdit {
                ranges: vec![e.range],
                text: e.text,
            }
        });
        let lent = self.tabs[i].mirror.as_ref().and_then(|m| m.lent.as_ref());
        let scroll = lent.map_or(0., |v| v.scroll);
        let anchor = Anchor::of(&owner, &edit.ranges[0], cx);
        let close = self.tabs[i].applied.close;
        owner.update(cx, |e, cx| {
            // Moving the cursors ends the undo step, so not while typing goes on.
            let wanted = edit.cursors();
            let mut now = e.selections();
            now.sort_by_key(|(r, _)| r.start);
            if now != wanted {
                e.set_selections(wanted, cx);
            }
            // As typed text, so that a word becomes one undo step, but without what the
            // editor does by itself then: the mirror did that already.
            let completions = e.lsp_mut().completion_provider.take();
            e.set_auto_close(false, window, cx);
            let units = |at: usize| e.text().offset_to_offset_utf16(at);
            let one = match edit.ranges.as_slice() {
                [r] => Some(units(r.start)..units(r.end)),
                _ => None,
            };
            e.replace_text_in_range(one, &edit.text, window, cx);
            e.set_auto_close(close, window, cx);
            e.lsp_mut().completion_provider = completions;
        });
        let scroll = anchor.scroll(&owner, scroll, cx);
        owner.update(cx, |e, cx| e.set_scroll_y_f64(scroll, cx));
        for r in edit.ranges {
            self.move_lent(i, Some((r, edit.text.len())));
        }
        if let Some(v) = self.tabs[i].mirror.as_mut().and_then(|m| m.lent.as_mut()) {
            v.scroll = scroll;
        }
        // The mirror is what the user sees and typed in, so it is right.
        follow(&mirror, &owner, None, window, cx);
        self.hint_while_typing(id, window, cx);
        self.return_cursor_later(i, window, cx);
    }

    /// Before an edit from the mirror: notes the place of the tab's own editor.
    fn lend_cursor(&mut self, i: usize, cx: &App) {
        let t = &mut self.tabs[i];
        if let Some(m) = &mut t.mirror {
            m.edits += 1;
            m.lent.get_or_insert_with(|| View::of(&t.editor, cx));
        }
    }

    fn move_lent(&mut self, i: usize, edit: Option<(Range<usize>, usize)>) {
        let lent = self.tabs[i].mirror.as_mut().and_then(|m| m.lent.as_mut());
        if let (Some(v), Some((range, len))) = (lent, edit) {
            v.sels = moved(&v.sels, &range, len);
        }
    }

    /// Gives the tab's own editor its cursor back.
    fn return_cursor(&mut self, i: usize, cx: &mut Context<Self>) {
        let t = &mut self.tabs[i];
        if let Some(v) = t.mirror.as_mut().and_then(|m| m.lent.take()) {
            // It may have been scrolled with the wheel since.
            let scroll = t.editor.read(cx).scroll_y_f64();
            View { scroll, ..v }.put(&t.editor, cx);
        }
    }

    fn return_cursor_later(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &self.tabs[i].mirror else {
            return;
        };
        let (id, edits) = (m.editor.entity_id(), m.edits);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            this.update(cx, |this, cx| {
                let quiet = |t: &Tab| {
                    let m = t.mirror.as_ref();
                    m.is_some_and(|m| m.editor.entity_id() == id && m.edits == edits)
                };
                if let Some(i) = this.tabs.iter().position(quiet) {
                    this.return_cursor(i, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The editor with this id got the keyboard.
    pub(crate) fn half_focused(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t.has_editor(id)) else {
            return;
        };
        let own = self.tabs[i].editor.entity_id() == id;
        if let Some(m) = &mut self.tabs[i].mirror {
            m.in_use = !own;
            if own {
                self.return_cursor(i, cx);
            }
        }
    }

    /// The tab's own editor changed: shows it in the mirror too. Returns whether the change
    /// was made here, not in the mirror.
    pub(crate) fn owner_edited(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(i) = self.tabs.iter().position(|t| t.editor.entity_id() == id) else {
            return true;
        };
        let Some(m) = &self.tabs[i].mirror else {
            return true;
        };
        let (mirror, owner) = (m.editor.clone(), self.tabs[i].editor.clone());
        let edit = follow(&owner, &mirror, None, window, cx);
        let here = edit.is_some();
        self.move_lent(i, edit);
        here
    }

    /// Puts a text into tab `i` that is not an edit of the user: read again from disk, or
    /// tidied by saving. Does not mark it as changed.
    pub(crate) fn set_tab_text(
        &mut self,
        i: usize,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = self.tabs[i].editor.clone();
        let Some(m) = &mut self.tabs[i].mirror else {
            owner.update(cx, |e, cx| e.set_value(text, window, cx));
            return;
        };
        let mirror = m.editor.clone();
        let mut view = m.lent.take().unwrap_or_else(|| View::of(&owner, cx));
        let e = edit_ops::diff_edit(&owner.read(cx).value(), &text, Vec::new());
        view.sels = moved(&view.sels, &e.range, e.text.len());
        let anchor = Anchor::of(&owner, &e.range, cx);
        owner.update(cx, |e, cx| e.set_value(text, window, cx));
        view.scroll = anchor.scroll(&owner, view.scroll, cx);
        view.put(&owner, cx);
        follow(&owner, &mirror, None, window, cx);
    }

    /// Undo or redo in the mirror: the history is with the tab's own editor.
    fn replay_from_mirror(
        &mut self,
        id: EntityId,
        action: Box<dyn Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.tabs.iter().position(|t| t.has_editor(id)) else {
            return;
        };
        self.mirror_catch_up(i, window, cx);
        self.lend_cursor(i, cx);
        let owner = self.tabs[i].editor.clone();
        let wb = cx.entity().downgrade();
        // Not from inside this update: the action goes through the whole window.
        window.defer(cx, move |window, cx| {
            let before = owner.read(cx).text().clone();
            owner
                .focus_handle(cx)
                .dispatch_action(action.as_ref(), window, cx);
            let changed = *owner.read(cx).text() != before;
            wb.update(cx, |this, cx| {
                let Some(i) = this.tabs.iter().position(|t| t.has_editor(id)) else {
                    return;
                };
                let Some(m) = &this.tabs[i].mirror else {
                    return;
                };
                if changed {
                    // The cursors the undo step brought back belong to this half.
                    let (mirror, sels) = (m.editor.clone(), owner.read(cx).selections());
                    let edit = follow(&owner, &mirror, Some(sels), window, cx);
                    this.move_lent(i, edit);
                }
                let scroll = this.tabs[i].mirror.as_ref().and_then(|m| m.lent.as_ref());
                if let Some(y) = scroll.map(|v| v.scroll) {
                    owner.update(cx, |e, cx| e.set_scroll_y_f64(y, cx));
                }
                this.return_cursor_later(i, window, cx);
            })
            .ok();
        });
    }

    /// One half of the editor area showing `tab`.
    pub(crate) fn view_half(
        &self,
        tab: &Tab,
        left: bool,
        code_size: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = (
            self.settings.int("line_height") as f32 / 100.,
            self.settings.bool("ligatures"),
        );
        let body = |e| super::editor_view::tab_body(tab, e, code_size, text, cx);
        let Some(m) = &tab.mirror else {
            return body(&tab.editor);
        };
        let id = m.editor.entity_id();
        if m.left != left {
            let own = tab.editor.entity_id();
            return div()
                .size_full()
                .child(body(&tab.editor))
                // Before the click itself, which then puts the cursor where it belongs.
                .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                    if let Some(i) = this.tabs.iter().position(|t| t.has_editor(own)) {
                        this.return_cursor(i, cx);
                    }
                }))
                .into_any_element();
        }
        // The find bar's own text field keeps its undo.
        let code = m.editor.focus_handle(cx);
        let code2 = code.clone();
        div()
            .size_full()
            .child(body(&m.editor))
            .capture_action(cx.listener(move |this, _: &Undo, window, cx| {
                if code.is_focused(window) {
                    cx.stop_propagation();
                    this.replay_from_mirror(id, Box::new(Undo), window, cx);
                }
            }))
            .capture_action(cx.listener(move |this, _: &Redo, window, cx| {
                if code2.is_focused(window) {
                    cx.stop_propagation();
                    this.replay_from_mirror(id, Box::new(Redo), window, cx);
                }
            }))
            .into_any_element()
    }

    /// Every editor on `path`, to feed all of them.
    pub(crate) fn editors_of(&self, path: &Path) -> Vec<Entity<EditorState>> {
        let tab = self.tabs.iter().find(|t| t.path == path);
        tab.map(|t| t.editors().cloned().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn cursors_stay_with_their_text() {
        let sels = [(2..2, false), (10..14, true)];
        // Typed in front of both, between them, and behind them.
        assert_eq!(
            moved(&sels, &(0..0), 3),
            vec![(5..5, false), (13..17, true)]
        );
        assert_eq!(moved(&sels, &(4..6), 0), vec![(2..2, false), (8..12, true)]);
        assert_eq!(moved(&sels, &(20..21), 9), sels.to_vec());
        // The other half types right at this one's cursor: it stays in front of that text.
        assert_eq!(moved(&[(2..2, false)], &(2..2), 1), vec![(2..2, false)]);
        // Its text was replaced or removed.
        assert_eq!(moved(&[(5..8, false)], &(4..9), 2), vec![(5..6, false)]);
        assert_eq!(moved(&[(5..8, false)], &(4..9), 0), vec![(4..4, false)]);
    }

    /// Makes the edits one after the other and reports them the way an editor does.
    fn report(old: &str, edits: &[(Range<usize>, &str)]) -> (Rope, Vec<(InputEdit, Rope)>, Rope) {
        let old = Rope::from(old);
        let mut now = old.clone();
        let mut out = Vec::new();
        for (r, text) in edits {
            let (start, end) = (now.offset_to_point(r.start), now.offset_to_point(r.end));
            now.replace(r.clone(), text);
            let new_end = r.start + text.len();
            let edit = InputEdit {
                start_byte: r.start,
                old_end_byte: r.end,
                new_end_byte: new_end,
                start_position: start,
                old_end_position: end,
                new_end_position: now.offset_to_point(new_end),
            };
            out.push((edit, now.clone()));
        }
        (old, out, now)
    }

    #[core::prelude::v1::test]
    fn typing_is_repeated_where_it_happened() {
        // The second of two equal letters: comparing the texts could not tell which.
        let (old, ev, new) = report("aa", &[(2..2, "a")]);
        let e = TypedEdit::of(&ev, &old, &new).unwrap();
        assert_eq!((e.ranges[0].clone(), e.text.as_str()), (2..2, "a"));
        // With two cursors.
        let (old, ev, new) = report("one two", &[(4..7, "x"), (0..3, "x")]);
        let e = TypedEdit::of(&ev, &old, &new).unwrap();
        assert_eq!(e.ranges, vec![4..7, 0..3]);
        assert_eq!(e.cursors(), vec![(0..3, false), (4..7, false)]);
        // What was deleted does not come back selected.
        let (old, ev, new) = report("abc", &[(1..2, "")]);
        let e = TypedEdit::of(&ev, &old, &new).unwrap();
        assert_eq!(e.cursors(), vec![(2..2, false)]);
    }

    #[core::prelude::v1::test]
    fn other_edits_are_worked_out_from_the_texts() {
        let of = |(old, ev, new): (Rope, Vec<_>, Rope)| TypedEdit::of(&ev, &old, &new);
        // Different texts, and places that build on each other.
        assert_eq!(of(report("one two", &[(4..7, "x"), (0..3, "y")])), None);
        assert_eq!(of(report("one two", &[(0..3, "x"), (2..5, "x")])), None);
        // Something else happened since.
        let (old, ev, _) = report("ab", &[(0..0, "x")]);
        assert_eq!(TypedEdit::of(&ev, &old, &Rope::from("xabz")), None);
        assert_eq!(TypedEdit::of(&ev, &Rope::from("abab"), &ev[0].1), None);
        assert_eq!(TypedEdit::of(&[], &old, &old), None);
    }

    #[core::prelude::v1::test]
    fn the_half_that_stays_keeps_its_place() {
        // The mirror was on the right. The left half went to another file.
        assert!(stays(false, true, false, false));
        // The split was closed: the left half, the tab's own editor, stays.
        assert!(!stays(true, false, false, true));
        // The mirror was on the left.
        assert!(stays(true, false, true, false));
        assert!(!stays(false, true, true, true));
        // Both went away: the one used last.
        assert!(stays(false, false, true, true));
        assert!(!stays(false, false, true, false));
    }
}
