//! Finding your way in one chat: searching it, going from one of your own messages to the next,
//! and back to the end. The state is part of the chat log, which does the scrolling.
use super::chat_log::ChatLog;
use super::chat_rows::Rows;
use super::Workbench;
use crate::shape::Corners as _;
use crate::widgets::icon_button;
use crate::workspace::match_ranges;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, Search};
use gpui_kit::component::text::RangeHighlight;
use gpui_kit::component::*;
use gpui_kit::*;
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use store::{Message, Role};

actions!(
    chat_find,
    [FindInChat, PreviousOwnMessage, NextOwnMessage, EndOfChat]
);

/// How far below the top of the view a message is put that was gone to.
const MARGIN: f32 = 16.;
/// Messages drawn above one that was not loaded yet.
const AROUND: usize = 4;

/// One place where the text was found: the message, and which one of those in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hit {
    message: i64,
    nth: usize,
}

/// The search bar and what it found.
pub(super) struct Find {
    chat: Option<i64>,
    input: Entity<InputState>,
    _typed: Subscription,
    query: String,
    hits: Vec<Hit>,
    at: Option<usize>,
    /// Tells which messages were searched.
    of: u64,
    /// What is marked in the messages now: the place, and whether it is the current one.
    marked: HashMap<i64, Vec<(Range<usize>, bool)>>,
}

/// Where the log has to go once it knows how high everything is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    Message(i64),
    Hit(Hit),
}

/// Moving around in the log.
#[derive(Default)]
pub(super) struct Finder {
    pub find: Option<Find>,
    /// The messages or their texts are not those that were searched.
    pub stale: bool,
    target: Option<Target>,
    /// The message that was gone to last, until the user scrolls.
    pub own: Option<i64>,
    /// The end of the chat when it was last in view.
    seen: (Option<i64>, usize),
}

impl Finder {
    /// The message that was gone to, or that has the current hit.
    pub(super) fn marked(&self) -> Option<i64> {
        let hit = || self.find.as_ref()?.current();
        self.own.or_else(|| hit().map(|h| h.message))
    }
}

/// Where the current hit goes when the hits change: the same one, else the last one in the
/// same message or before it, else the newest.
fn keep_place(hits: &[Hit], order: &HashMap<i64, usize>, old: Option<Hit>) -> Option<usize> {
    let last = hits.len().checked_sub(1)?;
    let place = |h: &Hit| order.get(&h.message).map(|i| (*i, h.nth));
    let Some(old) = old.as_ref().and_then(place) else {
        return Some(last);
    };
    let before = hits.iter().rposition(|h| place(h) <= Some(old));
    Some(before.unwrap_or(0))
}

/// The next own message up or down. `own`: their positions from top to bottom; `mark`: the one
/// gone to last; `view`: the visible part.
fn step_own(
    own: &[(i64, Option<f32>)],
    mark: Option<i64>,
    view: Range<f32>,
    up: bool,
) -> Option<i64> {
    let i = match mark.and_then(|m| own.iter().position(|(id, _)| *id == m)) {
        Some(at) if up => at.checked_sub(1)?,
        Some(at) => at + 1,
        // Up from the end: the last question, even when it is still in view.
        None if up => own
            .iter()
            .rposition(|(_, top)| top.is_none_or(|t| t < view.end))?,
        None => own
            .iter()
            .position(|(_, top)| top.is_some_and(|t| t > view.start + 2. * MARGIN))?,
    };
    own.get(i).map(|(id, _)| *id)
}

/// A message that is not drawn, about as it would look: a word can be partly bold. Unless the
/// query itself has such marks.
fn unmarked<'a>(content: &'a str, query: &str) -> Cow<'a, str> {
    let mark = |c: char| matches!(c, '*' | '`');
    if query.contains(mark) || !content.contains(mark) {
        return content.into();
    }
    content.replace(mark, "").into()
}

/// Whether a message is searched: what was said, not the tool calls.
fn searched(m: &Message) -> bool {
    matches!(m.role, Role::User | Role::Assistant)
}

impl Find {
    fn current(&self) -> Option<Hit> {
        self.hits.get(self.at?).copied()
    }

    /// Searches `messages` again. Drawn ones are searched as they look, the others as written.
    fn search(&mut self, messages: &[Message], rows: &Rows, cx: &App) {
        let old = self.current();
        let mut order = HashMap::new();
        self.hits.clear();
        for (i, m) in messages.iter().enumerate().filter(|(_, m)| searched(m)) {
            order.insert(m.id, i);
            let found = match rows.parsed(m.id, cx) {
                Some(text) => match_ranges(text.read(cx).rendered_text().as_str(), &self.query),
                None => match_ranges(&unmarked(&m.content, &self.query), &self.query),
            };
            let message = m.id;
            self.hits
                .extend((0..found.len()).map(|nth| Hit { message, nth }));
        }
        self.at = keep_place(&self.hits, &order, old);
    }

    /// Marks the hits in the messages that are drawn. Texts whose marks stay are left alone, as
    /// each change draws the log again.
    fn mark(&mut self, rows: &Rows, cx: &mut App) {
        let theme = cx.theme();
        let (color, strong) = (theme.warning.opacity(0.3), theme.warning.opacity(0.75));
        let current = self.current();
        for (id, text) in rows.all_parsed(cx) {
            let rendered = text.read(cx).rendered_text();
            let ranges = match_ranges(rendered.as_str(), &self.query);
            let marks: Vec<(Range<usize>, bool)> = ranges
                .into_iter()
                .enumerate()
                .map(|(nth, r)| (r, current == Some(Hit { message: id, nth })))
                .collect();
            if self.marked.get(&id).map_or(&[][..], |m| m) == marks {
                continue;
            }
            text.update(cx, |text, cx| {
                let marks = marks.iter().map(|(r, now)| {
                    RangeHighlight::new(r.clone(), if *now { strong } else { color })
                });
                let _ = text.set_range_highlights(marks, cx);
            });
            self.marked.insert(id, marks);
        }
    }
}

impl ChatLog {
    /// Opens the search bar, or goes back to it. `query` is searched for right away.
    pub(super) fn open_find(
        &mut self,
        chat: Option<i64>,
        query: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.finder.find.as_ref().is_none_or(|f| f.chat != chat) {
            self.close_find(cx);
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search in this chat"));
            let typed = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
                InputEvent::Change => {
                    let query = input.read(cx).value().trim().to_string();
                    this.search_for(query, cx);
                }
                InputEvent::PressEnter { shift, .. } => this.step_hit(!shift, cx),
                _ => {}
            });
            self.finder.find = Some(Find {
                chat,
                input,
                _typed: typed,
                query: String::new(),
                hits: Vec::new(),
                at: None,
                of: 0,
                marked: HashMap::new(),
            });
        }
        let Some(find) = &self.finder.find else {
            return;
        };
        let has_query = query.is_some();
        let input = find.input.clone();
        input.update(cx, |input, cx| {
            if let Some(query) = &query {
                input.set_value(query.clone(), window, cx);
            }
            // From a search of all chats the cursor stays there, to look at the next result.
            if !has_query {
                input.focus(window, cx);
            }
        });
        // Setting the value does not count as typing.
        if let Some(query) = query {
            self.search_for(query, cx);
        }
        cx.notify();
    }

    pub(super) fn close_find(&mut self, cx: &mut Context<Self>) {
        if self.finder.find.take().is_some() {
            for (_, text) in self.rows.all_parsed(cx) {
                text.update(cx, |text, cx| text.clear_range_highlights(cx));
            }
            cx.notify();
        }
        if matches!(self.finder.target, Some(Target::Hit(_))) {
            self.finder.target = None;
        }
    }

    fn search_for(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(find) = self.finder.find.as_mut().filter(|f| f.query != query) else {
            return;
        };
        find.query = query;
        // Typing on starts at the newest again.
        find.at = None;
        find.hits.clear();
        self.finder.stale = true;
        self.refresh_find(cx);
        self.go_to_hit(cx);
    }

    /// The hit above (older) or below, round and round.
    pub(super) fn step_hit(&mut self, up: bool, cx: &mut Context<Self>) {
        self.refresh_find(cx);
        let Some(find) = self.finder.find.as_mut() else {
            return;
        };
        let n = find.hits.len();
        let Some(at) = find.at.filter(|_| n > 0) else {
            return;
        };
        find.at = Some(if up { (at + n - 1) % n } else { (at + 1) % n });
        self.finder.stale = true;
        self.go_to_hit(cx);
    }

    fn go_to_hit(&mut self, cx: &mut Context<Self>) {
        let hit = self.finder.find.as_ref().and_then(Find::current);
        if let Some(hit) = hit {
            self.go_to(Target::Hit(hit), hit.message, cx);
        }
        cx.notify();
    }

    /// Searches again if something changed.
    pub(super) fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let Some(wb) = self.wb.upgrade() else {
            return;
        };
        if self.finder.find.as_ref().map(|f| f.chat) != Some(wb.read(cx).current) {
            // Each chat is searched on its own.
            self.close_find(cx);
        }
        let Some(find) = &mut self.finder.find else {
            return;
        };
        let messages = &wb.read(cx).messages;
        let mut of = DefaultHasher::new();
        messages.iter().for_each(|m| m.id.hash(&mut of));
        let of = of.finish();
        if std::mem::take(&mut self.finder.stale) || find.of != of {
            find.of = of;
            find.search(messages, &self.rows, cx);
            find.mark(&self.rows, cx);
        }
    }

    /// Goes to a message, which may have to be loaded and measured first.
    fn go_to(&mut self, target: Target, message: i64, cx: &mut Context<Self>) {
        self.follow.on = false;
        self.finder.target = Some(target);
        self.finder.own = None;
        self.wb
            .update(cx, |wb, cx| {
                let at = wb.messages.iter().position(|m| m.id == message);
                let needed = at.map_or(0, |i| wb.messages.len() - i);
                if needed > wb.chat_visible {
                    wb.chat_visible = needed + AROUND;
                    cx.notify();
                }
            })
            .ok();
        cx.notify();
    }

    /// Scrolls to a message without marking it.
    pub(super) fn bring_message(&mut self, id: i64, cx: &mut Context<Self>) {
        self.go_to(Target::Message(id), id, cx);
    }

    pub(super) fn go_to_message(&mut self, id: i64, cx: &mut Context<Self>) {
        self.go_to(Target::Message(id), id, cx);
        self.finder.own = Some(id);
    }

    /// The user's message above or below the last one gone to, or else the visible part.
    pub(super) fn step_own(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(wb) = self.wb.upgrade() else {
            return;
        };
        let own: Vec<(i64, Option<f32>)> = wb
            .read(cx)
            .messages
            .iter()
            .filter(|m| m.role == Role::User)
            .map(|m| (m.id, self.rows.top_of(m.id)))
            .collect();
        let top = -self.scroll.offset().y.as_f32();
        let view = top..top + self.scroll.bounds().size.height.as_f32();
        match step_own(&own, self.finder.own, view, up) {
            Some(id) => self.go_to_message(id, cx),
            None if !up => self.go_to_end(cx),
            None => {}
        }
    }

    /// Before drawing: scrolls to where the log was asked to go, if that is known by now.
    pub(super) fn reach_target(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.finder.target else {
            return;
        };
        let (id, nth) = match target {
            Target::Message(id) => (id, None),
            Target::Hit(h) => (h.message, Some(h.nth)),
        };
        // Everything new is drawn once to measure it; after that the log is drawn again.
        let Some(row) = self.rows.top_of(id) else {
            return;
        };
        let top = -self.scroll.offset().y.as_f32();
        let screen = self.scroll.bounds().size.height.as_f32();
        let to = match nth {
            None => Some(row - MARGIN),
            Some(nth) => {
                let Some(text) = self.rows.parsed(id, cx) else {
                    return;
                };
                let query = self.finder.find.as_ref().map_or("", |f| &f.query);
                let found = match_ranges(text.read(cx).rendered_text().as_str(), query);
                if let Some(range) = found.into_iter().nth(nth) {
                    // The text itself knows on which line that is (`on_reveal`).
                    text.update(cx, |text, cx| text.reveal_range(range, cx))
                        .ok();
                }
                let height = self.rows.height_of(id).unwrap_or(0.);
                let drawn = row < top + screen && row + height > top;
                (!drawn).then_some(row - MARGIN)
            }
        };
        self.finder.target = None;
        if let Some(to) = to {
            let max = self.scroll.max_offset().y.as_f32();
            let to = to.clamp(0., max);
            self.scroll.set_offset(point(px(0.), px(-to)));
            self.follow.laid_out(to);
        }
    }

    /// Whether the log has to be drawn again to get somewhere.
    pub(super) fn is_going(&self) -> bool {
        self.finder.target.is_some()
    }

    /// Whether something came in below since the end was last in view. `end` is the last message
    /// and how much of the running reply there is.
    pub(super) fn news_below(&mut self, end: (Option<i64>, usize)) -> bool {
        if self.follow.on {
            self.finder.seen = end;
        }
        self.finder.seen != end
    }

    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.finder.find.as_ref()?;
        let theme = cx.theme().clone();
        let count = match find.at {
            _ if find.query.is_empty() => String::new(),
            Some(at) => format!("{} of {}", at + 1, find.hits.len()),
            None => "Nothing found".into(),
        };
        let none = find.hits.is_empty();
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(theme.border)
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    this.leave_find(window, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&find.input).small()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(count),
                )
                .child(
                    icon_button("find-up", IconName::ChevronUp, "Older (Enter)")
                        .disabled(none)
                        .on_click(cx.listener(|this, _, _w, cx| this.step_hit(true, cx))),
                )
                .child(
                    icon_button("find-down", IconName::ChevronDown, "Newer (Shift+Enter)")
                        .disabled(none)
                        .on_click(cx.listener(|this, _, _w, cx| this.step_hit(false, cx))),
                )
                .child(
                    icon_button("find-close", IconName::X, "Close (Escape)")
                        .on_click(cx.listener(|this, _, window, cx| this.leave_find(window, cx))),
                )
                .into_any_element(),
        )
    }

    fn leave_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_find(cx);
        self.wb
            .update(cx, |wb, cx| {
                wb.chat_input
                    .update(cx, |input, cx| input.focus(window, cx));
            })
            .ok();
    }

    /// Shown while the end of the chat is out of view: to the own messages, and to the end.
    pub(super) fn way_bar(&self, news: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let end = Button::new("way-end")
            .xsmall()
            .icon(Icon::new(IconName::ArrowDown))
            .tooltip("Go to the end of the chat");
        let end = if news {
            end.primary().label("New messages")
        } else {
            end.ghost()
        };
        div()
            .absolute()
            .bottom_2()
            .right_5()
            .occlude()
            .flex()
            .items_center()
            .gap_0p5()
            .p_0p5()
            .corners_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .child(
                icon_button("way-up", IconName::ChevronUp, "Your previous message")
                    .xsmall()
                    .on_click(cx.listener(|this, _, _w, cx| this.step_own(true, cx))),
            )
            .child(
                icon_button("way-down", IconName::ChevronDown, "Your next message")
                    .xsmall()
                    .on_click(cx.listener(|this, _, _w, cx| this.step_own(false, cx))),
            )
            .child(end.on_click(cx.listener(|this, _, _w, cx| this.go_to_end(cx))))
            .into_any_element()
    }
}

impl Workbench {
    pub(crate) fn find_in_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.messages.is_empty() {
            return;
        }
        self.show_chat_pane();
        let chat = self.current;
        self.chat_log
            .clone()
            .update(cx, |log, cx| log.open_find(chat, None, window, cx));
        cx.notify();
    }

    /// Opens a chat from the list. While the list is being searched, the chat opens at what was
    /// searched for, if it says so.
    pub(crate) fn open_found_chat(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.select_chat(id, window, cx);
        let query = self.chat_query.text.clone();
        let said = |m: &Message| {
            searched(m) && !match_ranges(&unmarked(&m.content, &query), &query).is_empty()
        };
        if query.is_empty() || self.current != Some(id) || !self.messages.iter().any(said) {
            return;
        }
        // After the log went to the end, as it does for each chat that is opened.
        let log = self.chat_log.downgrade();
        window.on_next_frame(move |window, cx| {
            log.update(cx, |log, cx| {
                log.open_find(Some(id), Some(query), window, cx)
            })
            .ok();
        });
    }

    /// Opens a chat at a message, also when that is in a version that is not on screen.
    pub(crate) fn open_message(
        &mut self,
        chat: i64,
        message: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_chat(chat, window, cx);
        let here = |this: &Self| this.messages.iter().any(|m| m.id == message);
        if !here(self) {
            self.show_version(message, cx);
        }
        if !here(self) {
            if self.notice.is_empty() {
                self.notice = "That message is in another version of this chat. \
                               Wait until the reply is done to go to it."
                    .into();
            }
            return;
        }
        // After the log went to the end, as it does for each chat that is opened.
        let log = self.chat_log.downgrade();
        window.on_next_frame(move |_, cx| {
            log.update(cx, |log, cx| log.go_to_message(message, cx))
                .ok();
        });
    }

    fn step_own_message(&mut self, up: bool, cx: &mut Context<Self>) {
        if self.messages.is_empty() {
            return;
        }
        self.show_chat_pane();
        // Later: the log reads the workbench for it.
        let log = self.chat_log.downgrade();
        cx.defer(move |cx| {
            log.update(cx, |log, cx| log.step_own(up, cx)).ok();
        });
        cx.notify();
    }
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &FindInChat, window, cx| this.find_in_chat(window, cx)))
        .on_action(
            cx.listener(|this, _: &PreviousOwnMessage, _w, cx| this.step_own_message(true, cx)),
        )
        .on_action(cx.listener(|this, _: &NextOwnMessage, _w, cx| this.step_own_message(false, cx)))
        .on_action(cx.listener(|this, _: &EndOfChat, window, _cx| this.scroll_chat_to_end(window)))
}

/// The text fields in the chat panel have their own search key; there it searches the chat.
pub(super) fn takes_search_key(panel: Div, cx: &mut Context<Workbench>) -> Div {
    panel.capture_action(cx.listener(|this, _: &Search, window, cx| {
        this.find_in_chat(window, cx);
        cx.stop_propagation();
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(message: i64, nth: usize) -> Hit {
        Hit { message, nth }
    }

    #[core::prelude::v1::test]
    fn the_current_hit_stays_when_others_come_and_go() {
        // The ids say nothing about the order.
        let order: HashMap<i64, usize> = [(9, 0), (2, 1), (5, 2)].into();
        let hits = [hit(9, 0), hit(2, 0), hit(2, 1), hit(5, 0)];
        assert_eq!(keep_place(&hits, &order, None), Some(3));
        assert_eq!(keep_place(&hits, &order, Some(hit(2, 1))), Some(2));
        // Written `**a**`, it was counted more often than it is shown.
        assert_eq!(keep_place(&hits, &order, Some(hit(2, 7))), Some(2));
        // Its message has no hits left, or is gone.
        assert_eq!(keep_place(&hits[..1], &order, Some(hit(5, 0))), Some(0));
        assert_eq!(keep_place(&hits, &order, Some(hit(77, 0))), Some(3));
        assert_eq!(keep_place(&[], &order, Some(hit(2, 0))), None);
    }

    #[core::prelude::v1::test]
    fn finds_words_that_are_partly_bold() {
        assert_eq!(unmarked("The **ket**tle `x`", "kettle"), "The kettle x");
        assert_eq!(unmarked("a * b", "a *"), "a * b");
    }

    #[core::prelude::v1::test]
    fn steps_through_the_own_messages() {
        let own = [
            (1, None),
            (2, Some(100.)),
            (3, Some(900.)),
            (4, Some(1500.)),
        ];
        // At the end, with the last question in view.
        assert_eq!(step_own(&own, None, 1200. ..1800., true), Some(4));
        assert_eq!(step_own(&own, Some(4), 1200. ..1800., true), Some(3));
        // Not loaded yet.
        assert_eq!(step_own(&own, Some(2), 84. ..684., true), Some(1));
        assert_eq!(step_own(&own, Some(1), 0. ..600., true), None);
        assert_eq!(step_own(&own, Some(3), 884. ..1484., false), Some(4));
        assert_eq!(step_own(&own, Some(4), 1200. ..1800., false), None);
        // Scrolled there by hand.
        assert_eq!(step_own(&own, None, 500. ..700., true), Some(2));
        assert_eq!(step_own(&own, None, 500. ..700., false), Some(3));
        assert_eq!(step_own(&[], None, 0. ..600., true), None);
    }
}
