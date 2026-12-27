//! Tab stops of a snippet that was just inserted: Tab and Shift+Tab move between them until the
//! last one is reached, the text is changed anywhere else, or Escape is pressed.
//!
//! The editor inserts completions itself and does not say which, so the completion source
//! notes what it offers and the edit that inserts one of those is recognized.
use super::Workbench;
use extensions::Expansion;
use gpui_kit::component::input::{EditorState, Escape, IndentInline, InputEditsEvent};
use gpui_kit::component::Rope;
use gpui_kit::*;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// A snippet in the completion list, and the text it would replace.
pub(crate) struct Offer {
    pub editor: EntityId,
    pub range: Range<usize>,
    pub body: Expansion,
}

/// The snippets of the latest completion request.
pub(crate) type Offers = Rc<RefCell<Vec<Offer>>>;

#[derive(Default)]
pub(crate) struct SnippetState {
    pub offers: Offers,
    active: Option<Active>,
}

struct Active {
    editor: WeakEntity<EditorState>,
    stops: Stops,
    /// The document the ranges are for.
    text: Rope,
}

/// The offered snippet that replacing `range` made of the text, if it was one.
fn accepted(
    offers: &mut Vec<Offer>,
    editor: EntityId,
    range: Range<usize>,
    inserted: &str,
) -> Option<Expansion> {
    let i = offers
        .iter()
        .position(|o| o.editor == editor && o.range == range && o.body.text == inserted)?;
    let body = offers.swap_remove(i).body;
    offers.clear();
    Some(body)
}

struct Place {
    index: u32,
    depth: usize,
    range: Range<usize>,
}

/// The tab stops of one inserted snippet, kept in place while the user types.
struct Stops {
    /// In text order; a stop inside another comes after it.
    places: Vec<Place>,
    /// The stop the cursor is at.
    current: u32,
}

impl Stops {
    /// `None` if there are no stops.
    fn new(body: &Expansion, at: usize) -> Option<Self> {
        let places: Vec<Place> = body
            .stops
            .iter()
            .map(|s| Place {
                index: s.index,
                depth: s.depth,
                range: at + s.range.start..at + s.range.end,
            })
            .collect();
        let first = places.iter().map(|p| p.index).min_by_key(|i| visit(*i))?;
        Some(Self {
            places,
            current: first,
        })
    }

    fn ranges(&self) -> Vec<Range<usize>> {
        let here = self.places.iter().filter(|p| p.index == self.current);
        here.map(|p| p.range.clone()).collect()
    }

    fn at_end(&self) -> bool {
        self.current == 0
    }

    fn holds(&self, offset: usize) -> bool {
        self.ranges()
            .iter()
            .any(|r| r.start <= offset && offset <= r.end)
    }

    /// Moves to the next stop, or the one before; stays at the first and the last one.
    fn step(&mut self, back: bool) {
        let here = visit(self.current);
        let all = self.places.iter().map(|p| visit(p.index));
        let to = if back {
            all.filter(|v| *v < here).max()
        } else {
            all.filter(|v| *v > here).min()
        };
        if let Some((_, index)) = to {
            self.current = index;
        }
    }

    /// Follows an edit that replaced `old` with `len` bytes. False if it was not inside the
    /// current stop: the user went on to something else.
    fn edit(&mut self, old: Range<usize>, len: usize) -> bool {
        let Some(at) = self.places.iter().position(|p| {
            p.index == self.current && p.range.start <= old.start && old.end <= p.range.end
        }) else {
            return false;
        };
        let depth = self.places[at].depth;
        let inside = self.places[at + 1..]
            .iter()
            .take_while(|p| p.depth > depth)
            .count();
        // Only what lies behind the edit moves, so this never goes below zero.
        let moved = |offset: usize| offset - old.len() + len;

        // The stops around this one grow with it.
        let mut around = depth;
        for p in self.places[..at].iter_mut().rev() {
            if p.depth < around {
                around = p.depth;
                p.range.end = moved(p.range.end);
            }
        }
        self.places[at].range.end = moved(self.places[at].range.end);
        for p in &mut self.places[at + 1 + inside..] {
            p.range = moved(p.range.start)..moved(p.range.end);
        }
        let mut i = 0;
        self.places.retain_mut(|p| {
            i += 1;
            if i <= at + 1 || i > at + 1 + inside {
                return true;
            }
            if old.end <= p.range.start {
                p.range = moved(p.range.start)..moved(p.range.end);
            } else if p.range.start <= old.start && old.end <= p.range.end && p.range != old {
                p.range.end = moved(p.range.end);
            } else if p.range.end > old.start {
                // Typed over together with the stop around it.
                return false;
            }
            true
        });
        true
    }

    /// Follows a change reported only as "the whole text" (accents and other input methods).
    fn rewrite(&mut self, old: &Rope, new: &Rope) -> bool {
        let Some(r) = self.ranges().into_iter().find(|r| {
            let tail = old.len() - r.end;
            new.len() >= r.start + tail
                && new.is_char_boundary(r.start)
                && new.is_char_boundary(new.len() - tail)
                && old.slice(..r.start) == new.slice(..r.start)
                && old.slice(r.end..) == new.slice(new.len() - tail..)
        }) else {
            return false;
        };
        let len = new.len() - (old.len() - r.end) - r.start;
        self.edit(r, len)
    }
}

/// The order stops are visited in: 1, 2, 3 ... and 0 last.
fn visit(index: u32) -> (bool, u32) {
    (index == 0, index)
}

impl Workbench {
    /// Watches an editor for inserted snippets, for as long as it is open.
    pub(crate) fn watch_snippets(
        &self,
        editor: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            editor,
            window,
            |this, editor, ev: &InputEditsEvent, _, cx| this.follow_snippet(editor, ev, cx),
        )
        .detach();
    }

    fn follow_snippet(
        &mut self,
        editor: &Entity<EditorState>,
        ev: &InputEditsEvent,
        cx: &mut Context<Self>,
    ) {
        if let [(e, after)] = ev.edits() {
            let mut offers = self.snippets.offers.borrow_mut();
            let wanted = |o: &Offer| o.body.text.len() == e.new_end_byte - e.start_byte;
            if offers.iter().any(wanted) {
                let inserted = after.slice(e.start_byte..e.new_end_byte).to_string();
                let range = e.start_byte..e.old_end_byte;
                let body = accepted(&mut offers, editor.entity_id(), range, &inserted);
                drop(offers);
                if let Some(body) = body {
                    self.snippets.active = Stops::new(&body, e.start_byte).map(|stops| Active {
                        editor: editor.downgrade(),
                        stops,
                        text: after.clone(),
                    });
                    self.select_stop(cx);
                    return;
                }
            }
        }
        let Some(active) = &mut self.snippets.active else {
            return;
        };
        if active.editor != editor.downgrade() {
            return;
        }
        for (e, after) in ev.edits() {
            let old = e.start_byte..e.old_end_byte;
            let whole = old == (0..active.text.len()) && e.new_end_byte == after.len();
            let follows = active.stops.edit(old, e.new_end_byte - e.start_byte)
                || (whole && active.stops.rewrite(&active.text, after));
            if !follows {
                self.snippets.active = None;
                return;
            }
            active.text = after.clone();
        }
    }

    /// Selects the text of the current stop, at every place it is used. The last stop ends it.
    fn select_stop(&mut self, cx: &mut Context<Self>) {
        let Some(active) = &self.snippets.active else {
            return;
        };
        let ranges = active.stops.ranges().into_iter().map(|r| (r, false));
        let selections = ranges.collect();
        let shown = active
            .editor
            .update(cx, |e, cx| e.set_selections(selections, cx));
        if shown.is_err() || active.stops.at_end() {
            self.snippets.active = None;
        }
    }

    /// Tab or Shift+Tab. Without a snippet around the cursor it indents, as always.
    fn step_snippet(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = &mut self.snippets.active else {
            return;
        };
        let Some(editor) = active.editor.upgrade() else {
            self.snippets.active = None;
            return;
        };
        // Tab in another box, such as the search bar, is not about the snippet.
        if !editor.focus_handle(cx).is_focused(window) {
            return;
        }
        if !active.stops.holds(editor.read(cx).cursor()) {
            self.snippets.active = None;
            return;
        }
        active.stops.step(back);
        self.select_stop(cx);
        cx.stop_propagation();
    }

    /// Escape ends it, unless there is a menu or box to close first.
    fn escape_snippet(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self
            .snippets
            .active
            .as_ref()
            .and_then(|a| a.editor.upgrade())
        else {
            return;
        };
        let e = editor.read(cx);
        let open = e.completion_menu_state().open || e.code_action_menu_state().open;
        if !open && self.hints.is_none() {
            self.snippets.active = None;
        }
    }
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.capture_action(
        cx.listener(|this, _: &IndentInline, window, cx| this.step_snippet(false, window, cx)),
    )
    .capture_action(cx.listener(
        |this, _: &gpui_kit::component::input::OutdentInline, window, cx| {
            this.step_snippet(true, window, cx)
        },
    ))
    .capture_action(cx.listener(|this, _: &Escape, _, cx| this.escape_snippet(cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use extensions::expand_snippet;

    /// A document and the stops of a snippet inserted into it after `before`.
    struct Doc {
        text: String,
        stops: Stops,
    }

    impl Doc {
        fn new(before: &str, body: &str, after: &str) -> Self {
            let e = expand_snippet(body);
            Self {
                stops: Stops::new(&e, before.len()).unwrap(),
                text: format!("{before}{}{after}", e.text),
            }
        }

        /// Replaces the current stop's text, as typing over the selection does.
        fn over(&mut self, with: &str) {
            // The editor makes several edits from the last one to the first.
            for r in self.stops.ranges().into_iter().rev() {
                assert!(self.change(r, with));
            }
        }

        fn change(&mut self, r: Range<usize>, with: &str) -> bool {
            self.text.replace_range(r.clone(), with);
            self.stops.edit(r, with.len())
        }

        fn selected(&self) -> Vec<&str> {
            let r = self.stops.ranges().into_iter();
            r.map(|r| &self.text[r]).collect()
        }
    }

    #[core::prelude::v1::test]
    fn walks_through_the_stops_while_typing() {
        let mut d = Doc::new("é ", "fn ${1:name}(${2:a}: $3) {$0}", "\nrest");
        assert_eq!(d.selected(), ["name"]);
        d.over("longer_name");
        d.stops.step(false);
        assert_eq!(d.selected(), ["a"]);
        d.over("");
        // Typing at an empty stop grows it, one character at a time.
        let at = d.stops.ranges()[0].start;
        assert!(d.change(at..at, "x") && d.change(at + 1..at + 1, "y"));
        assert_eq!(d.selected(), ["xy"]);
        d.stops.step(false);
        d.over("u8");
        d.stops.step(true);
        assert_eq!(d.selected(), ["xy"]);
        d.stops.step(true);
        d.stops.step(true);
        assert_eq!(d.selected(), ["longer_name"]);
        for _ in 0..5 {
            d.stops.step(false);
        }
        assert!(d.stops.at_end());
        d.over("!");
        assert_eq!(d.text, "é fn longer_name(xy: u8) {!}\nrest");
    }

    #[core::prelude::v1::test]
    fn neighbors_and_repeated_stops_stay_apart() {
        // All three start at the same place.
        let mut d = Doc::new("", "$1$2$3", "");
        d.over("a");
        d.stops.step(false);
        d.over("b");
        d.stops.step(false);
        d.over("c");
        assert_eq!(d.text, "abc");
        d.stops.step(true);
        assert_eq!(d.selected(), ["b"]);
        d.stops.step(true);
        assert_eq!(d.selected(), ["a"]);

        let mut d = Doc::new("", "for ${1:i} in 0..${2:n} { $1; }$0", "");
        assert_eq!(d.selected(), ["i", "i"]);
        d.over("row");
        assert_eq!(d.selected(), ["row", "row"]);
        d.stops.step(false);
        d.over("10");
        assert_eq!(d.text, "for row in 0..10 { row; }");
    }

    #[core::prelude::v1::test]
    fn a_stop_inside_another() {
        let mut d = Doc::new("(", "${1:one ${2:two} three}$3", ")");
        d.stops.step(false);
        d.over("2");
        d.stops.step(true);
        assert_eq!(d.selected(), ["one 2 three"]);
        // Changed around the inner stop, that one is kept.
        assert!(d.change(1..4, "1"));
        d.stops.step(false);
        assert_eq!(d.selected(), ["2"]);
        d.stops.step(true);
        // Typed over, it is gone.
        d.over("x");
        d.stops.step(false);
        assert_eq!(d.stops.current, 3);
        d.over("y");
        assert_eq!(d.text, "(xy)");
    }

    #[core::prelude::v1::test]
    fn an_edit_elsewhere_ends_it() {
        let mut d = Doc::new("ab", "${1:x} ${2:y}", "cd");
        assert!(!d.stops.edit(0..0, 1));
        assert!(!d.stops.edit(1..3, 0));
        assert!(!d.stops.edit(4..5, 1));
        assert!(!d.stops.edit(0..7, 7));
        assert!(d.stops.holds(2) && d.stops.holds(3) && !d.stops.holds(4));
    }

    #[core::prelude::v1::test]
    fn an_accent_reported_as_a_whole_new_text_is_followed() {
        let mut s = Stops::new(&expand_snippet("(${1:x}, $2)"), 2).unwrap();
        let (old, new) = (Rope::from("a (x, )z"), Rope::from("a (é, )z"));
        assert!(s.rewrite(&old, &new));
        assert_eq!(s.ranges()[0], 3..5);
        s.step(false);
        assert_eq!(s.ranges()[0], 7..7);
        assert!(!s.rewrite(&new, &Rope::from("b (é, )z")));
        assert!(!s.rewrite(&new, &Rope::from("")));
    }

    #[core::prelude::v1::test]
    fn recognizes_only_the_snippet_that_was_offered() {
        let (here, other) = (EntityId::from(1u64), EntityId::from(2u64));
        let offers = || {
            let offer = |body: &str| Offer {
                editor: here,
                range: 4..6,
                body: expand_snippet(body),
            };
            vec![offer("a($1)"), offer("b($1)")]
        };
        let mut list = offers();
        assert!(accepted(&mut list, here, 4..6, "typed").is_none());
        assert!(accepted(&mut list, here, 4..5, "b()").is_none());
        assert!(accepted(&mut list, other, 4..6, "b()").is_none());
        assert_eq!(accepted(&mut list, here, 4..6, "b()").unwrap().text, "b()");
        // Undo and redo make the same edit again; that is not a new snippet.
        assert!(list.is_empty());
    }
}
