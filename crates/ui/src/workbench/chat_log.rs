//! The conversation's message list, as a view of its own.
//!
//! Every click in the app re-renders the workbench, and a long chat (each reply a markdown
//! view) made each of those renders slow. Here the log is a separate view that the
//! workbench shows cached: gpui reuses its last layout and paint until the log is told
//! something changed (`Workbench::sync_chat_log`). When it does render, only the messages
//! near the visible part are drawn (`chat_rows.rs`).
use super::chat::CHAT_WINDOW;
use super::chat_find::Finder;
use super::chat_keys::{redoable, Reader};
use super::chat_marks::bookmark_button;
use super::chat_rows::{heights_between, Look, Part, Rows};
use super::choices::is_answer;
use super::reply_acts::reply_text;
use super::reveal::{Follow, Reveal, TICK};
use super::tool_view::{Call, Opened};
use super::Workbench;
use crate::account_colors::avatar;
use crate::chat_times;
use crate::reply_links::linkify;
use crate::reply_parts::{answer_apart, quoted, split_at_tools};
use crate::shape::Corners as _;
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
use gpui_kit::component::text::{TextView, TextViewMotion};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil::Date;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::time::{Duration, Instant};
use store::{Message, Role};

/// Which messages are in a bubble.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Style {
    Mine,
    Both,
    Flat,
}

impl Style {
    /// The setting `chat_style`.
    fn of(setting: &str) -> Self {
        match setting {
            "both" => Style::Both,
            "flat" => Style::Flat,
            _ => Style::Mine,
        }
    }
}

/// What all messages have in common.
struct Shared {
    theme: Theme,
    style: Style,
    /// The colors of accounts, by name.
    colors: HashMap<String, Hsla>,
    /// The message that was gone to.
    gone_to: Option<i64>,
    /// Messages say when they were written.
    times: bool,
    /// Replies say what they took.
    costs: bool,
    scroll: ScrollHandle,
}

impl Shared {
    /// `text`, scrolling the log when a place in it is to be shown.
    fn revealing(&self, text: TextView) -> TextView {
        let scroll = self.scroll.clone();
        text.on_reveal(move |line, window, _| {
            let view = scroll.bounds();
            // A third down, so there is something to read before it as well.
            let to = view.top() + view.size.height * 0.33;
            let max = scroll.max_offset().y;
            let y = (scroll.offset().y + to - line.top()).clamp(-max, px(0.));
            scroll.set_offset(point(px(0.), y));
            window.refresh();
        })
    }
}

/// The message list. It reads what to show from the workbench when it renders.
pub struct ChatLog {
    pub(super) wb: WeakEntity<Workbench>,
    pub(super) scroll: ScrollHandle,
    pub(super) rows: Rows,
    pub(super) opened: Opened,
    /// The chat `opened` is about.
    chat: Option<i64>,
    reveal: Reveal,
    pub(super) follow: Follow,
    pub(super) finder: Finder,
    pub(super) reader: Reader,
    /// Height of the button above the messages, with the space below it.
    head: f32,
    /// Shows more of the reply in a moment.
    tick: Option<Task<()>>,
}

impl ChatLog {
    pub fn new(wb: WeakEntity<Workbench>, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        Self {
            wb,
            scroll,
            rows: Rows::default(),
            opened: Opened::default(),
            chat: None,
            reveal: Reveal::default(),
            follow: Follow::default(),
            finder: Finder::default(),
            reader: Reader::new(cx),
            head: 0.,
            tick: None,
        }
    }

    /// Goes to the end of the chat, and stays there while it grows.
    pub(super) fn go_to_end(&mut self, cx: &mut Context<Self>) {
        self.follow.on = true;
        self.finder.own = None;
        cx.notify();
    }

    /// Draws the log again shortly, for the rest of the text that arrived.
    fn show_more_soon(&mut self, cx: &mut Context<Self>) {
        if self.tick.is_some() {
            return;
        }
        self.tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TICK).await;
            this.update(cx, |this, cx| {
                this.tick = None;
                cx.notify();
            })
            .ok();
        }));
    }
}

/// A message the agent has not got yet.
struct Pending {
    text: String,
    /// Its place in the queue; `None` once it is on its way into the running reply.
    queued: Option<usize>,
}

/// The reply being streamed, copied out of the workbench for one render.
struct Streaming {
    account: String,
    /// As much of the reply as is shown by now, and whether there is more.
    buf: String,
    more: bool,
    /// The steps so far, and where in `buf` each happened.
    tools: Vec<(Step, usize)>,
    /// What it does now, and for how long the reply has been going.
    status: String,
    time: Option<Duration>,
}

/// A step of a running reply.
enum Step {
    Hidden,
    Call(Call),
    /// What the user answered to a question.
    Answer(String),
}

impl Step {
    fn of(t: &super::ToolCard, previews: bool, opened: &mut Opened) -> Self {
        if is_answer(&t.summary) {
            Step::Answer(t.summary.clone())
        } else if t.is_todo() {
            Step::Hidden
        } else {
            Step::Call(Call::live(t, previews, opened))
        }
    }
}

/// What the log shows as one row.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Item {
    Message(usize),
    /// Tool calls that came right after each other.
    Calls(Range<usize>),
}

impl Item {
    fn first(&self) -> usize {
        match self {
            Item::Message(i) => *i,
            Item::Calls(range) => range.start,
        }
    }
}

/// The rows for `messages`. Tool calls are left out unless `show_tools`; the user's answers to
/// questions are part of the conversation and always there.
pub(super) fn items(messages: &[Message], show_tools: bool) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if m.role != Role::Tool || is_answer(&m.content) {
            items.push(Item::Message(i));
        } else if show_tools {
            match items.last_mut() {
                Some(Item::Calls(range)) if range.end == i => range.end += 1,
                _ => items.push(Item::Calls(i..i + 1)),
            }
        }
    }
    items
}

impl Render for ChatLog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        // What `gap_5` below comes to: gpui lays out in whole pixels of the screen.
        let gap = window.pixel_snap(window.rem_size() * 1.25).as_f32();
        let Some(wb) = self.wb.upgrade() else {
            return div().into_any_element();
        };
        self.refresh_find(cx);
        let max = self.scroll.max_offset().y.as_f32();
        let top = -self.scroll.offset().y.as_f32();
        if self.follow.is_moved(top) {
            self.finder.own = None;
        }
        if self.follow.moved(top, max) {
            self.scroll.scroll_to_bottom();
        }
        self.reach_target(cx);
        let top = -self.scroll.offset().y.as_f32();
        // Copy what is needed so the workbench is not borrowed while building elements.
        let (
            messages,
            first,
            streaming,
            show_tools,
            previews,
            folder,
            chat_font,
            idle,
            last_reply,
            width,
            look,
            pending,
        ) = {
            let wb = wb.read(cx);
            if self.chat != wb.current {
                self.chat = wb.current;
                self.opened.clear();
                self.finder.own = None;
                self.reader.at = None;
            }
            // A subagent's chat is only read, so its messages cannot be edited either.
            let busy = wb.run_here().is_some() || wb.shown_parent().is_some();
            let first = wb.messages.len().saturating_sub(wb.chat_visible);
            let show_tools = wb.settings.bool("show_tool_calls");
            let times = wb.settings.bool("chat_times");
            let previews = show_tools && wb.settings.bool("code_previews");
            let style = Style::of(&wb.settings.text("chat_style"));
            let width = wb
                .agent_view
                .active
                .then(|| super::agent_view::chat_width(&wb.settings.text("chat_width")));
            let colors = wb.accounts.iter().filter_map(|r| {
                let color = wb.account_colors.get(r.account.id)?;
                Some((r.account.name.clone(), color.of(&theme)))
            });
            let shared = Shared {
                theme: theme.clone(),
                style,
                colors: colors.collect(),
                gone_to: self.finder.own,
                times,
                costs: wb.settings.bool("reply_costs"),
                scroll: self.scroll.clone(),
            };
            let chat_font = px(wb.settings.int("chat_font_size") as f32);
            let shown_to = wb.current.zip(wb.run_here()).map_or(0, |(chat, r)| {
                let at_once = cx.reduce_motion();
                self.reveal
                    .advance(chat, r.started, &r.buf, Instant::now(), at_once)
            });
            let pending = wb.waiting_messages();
            let streaming = wb.run_here().map(|r| Streaming {
                more: shown_to < r.buf.len(),
                account: r.account.name.clone(),
                buf: r.buf[..shown_to].to_string(),
                tools: r
                    .tools
                    .iter()
                    .filter(|t| t.at <= shown_to)
                    .map(|t| (Step::of(t, previews, &mut self.opened), t.at))
                    .collect(),
                time: Some(r.started.elapsed()),
                status: if !r.questions.is_empty() {
                    "Waiting for your answer below".into()
                } else if r.waiting {
                    super::subagents::waiting_text(wb.working_subagents(wb.current), &r.commands)
                } else {
                    r.doing()
                },
            });
            let streaming = streaming.or_else(|| {
                let sub = wb.subs.get(&wb.current?)?;
                Some(Streaming {
                    account: sub.account.name.clone(),
                    more: false,
                    buf: String::new(),
                    tools: sub
                        .tools
                        .iter()
                        .map(|t| (Step::of(t, previews, &mut self.opened), 0))
                        .collect(),
                    time: None,
                    status: "Working…".into(),
                })
            });
            // Edit any of your messages and redo the newest reply, when nothing is running.
            let idle = streaming.is_none() && !busy;
            let shown = &wb.messages[first..];
            let last_reply = redoable(&wb.messages);
            let items = items(shown, show_tools);
            let ids: Vec<i64> = items.iter().map(|i| shown[i.first()].id).collect();
            self.rows.prepare(
                Look {
                    chat: wb.current,
                    show_tools,
                    previews,
                    times,
                    style,
                    font: chat_font,
                    theme_font: theme.font_size,
                    families: (theme.font_family.clone(), theme.mono_font_family.clone()),
                },
                &ids,
            );
            let head = if first > 0 { self.head } else { 0. };
            self.rows.place(&ids, gap + head, gap);
            let screen = self.scroll.bounds().size.height.as_f32();
            // Only what is drawn is copied.
            let today = chat_times::day(crate::usage::now());
            let messages: Vec<(Shown, Option<String>)> = self
                .rows
                .parts(&ids, top..top + screen, gap, window, cx)
                .into_iter()
                .map(|part| match part {
                    Part::Row(i) => {
                        let at = items[i].first();
                        let before = match i {
                            0 => first.checked_sub(1).map(|n| &wb.messages[n]),
                            _ => Some(&shown[items[i - 1].first()]),
                        };
                        let day = times.then(|| new_day(before, &shown[at], today)).flatten();
                        let row = match &items[i] {
                            Item::Message(at) => Shown::Message(shown[*at].clone()),
                            Item::Calls(range) => Shown::Calls(shown[range.clone()].to_vec()),
                        };
                        (row, day)
                    }
                    Part::Space(height) => (Shown::Space(px(height)), None),
                })
                .collect();
            (
                messages,
                first,
                streaming,
                show_tools,
                previews,
                wb.shown_chat_dir(),
                chat_font,
                idle,
                last_reply,
                width,
                shared,
                pending,
            )
        };

        let mut log = div()
            .when_some(width, |d, most| {
                d.w_full().when_some(most, |d, w| d.max_w(w)).mx_auto()
            })
            .flex()
            .flex_col()
            .gap_5()
            .px_4()
            .py_5();
        // What each child of the log is, to know whose height was measured.
        let mut children: Vec<Option<i64>> = Vec::new();
        if first > 0 {
            children.push(None);
            log = log.child(
                div().flex().justify_center().child(
                    Button::new("chat-earlier")
                        .small()
                        .ghost()
                        .label(format!("Show {} earlier messages", first.min(CHAT_WINDOW)))
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.wb
                                .update(cx, |wb, cx| {
                                    wb.chat_visible += CHAT_WINDOW;
                                    cx.notify();
                                })
                                .ok();
                        })),
                ),
            );
        }
        let mut all = true;
        let texts = self.rows.text_count();
        for (shown, day) in &messages {
            let day = |row| with_day(row, day.as_deref(), &theme);
            let reading = self.reader.shown(window);
            let m = match shown {
                Shown::Message(m) => m,
                Shown::Calls(calls) => {
                    children.push(calls.first().map(|m| m.id));
                    let db = &wb.read(cx).db;
                    let of = |m| Call::stored(m, previews, &mut self.opened, db);
                    let calls = calls.iter().map(of).collect();
                    let calls = self.calls_view(calls, &folder, &theme, window, cx);
                    let here = starts_with(shown) == reading && reading.is_some();
                    log = log.child(day(in_hand(calls, here, &theme)));
                    continue;
                }
                Shown::Space(height) => {
                    all = false;
                    children.push(None);
                    log = log.child(div().flex_none().h(*height));
                    continue;
                }
            };
            let acts = RowActions {
                idle,
                edit: idle && m.role == Role::User,
                regenerate: idle && Some(m.id) == last_reply,
            };
            children.push(Some(m.id));
            let row = message_row(m, acts, &look, &mut self.rows, &self.wb, cx);
            let row = super::versions::with_versions(row, m, idle, &self.wb, cx);
            // A bubble shows with its border that it was gone to.
            let bubble = m.role == Role::User && look.style != Style::Flat;
            let here = reading == Some(m.id) || (look.gone_to == Some(m.id) && !bubble);
            log = log.child(day(in_hand(row, here, &theme)));
        }
        if let Some(line) = super::versions::left_behind(idle, &self.wb, cx) {
            children.push(None);
            log = log.child(line);
        }
        if self.finder.find.is_some() && self.rows.text_count() != texts {
            self.finder.stale = true;
        }
        let running = streaming.is_some();
        let end = {
            let wb = wb.read(cx);
            let written = wb.run_here().map_or(0, |r| r.buf.len() + r.tools.len());
            (wb.messages.last().map(|m| m.id), written)
        };
        let news = self.news_below(end);
        let away = !self.follow.on && max - top > 60.;
        if let Some(run) = streaming {
            if run.more {
                self.show_more_soon(cx);
            }
            // Text and tool calls in the order they happened, each part its own paragraph.
            let ats: Vec<usize> = run.tools.iter().map(|t| t.1).collect();
            let parts = split_at_tools(&run.buf, &ats);
            // What was said before a later step is not the answer.
            let last = parts.iter().rposition(|p| !p.trim().is_empty());
            let mut col = div().flex().flex_col().gap_3();
            let mut calls: Vec<Call> = Vec::new();
            let mut steps = run.tools.into_iter();
            for (i, part) in parts.iter().enumerate() {
                if !part.trim().is_empty() {
                    if !calls.is_empty() {
                        let calls = std::mem::take(&mut calls);
                        col = col.child(self.calls_view(calls, &folder, &theme, window, cx));
                    }
                    let mut text = linkify(part.trim());
                    if Some(i) != last {
                        text = quoted(&text);
                    }
                    let text = TextView::markdown(ElementId::from(("stream", i)), text);
                    let fade = TextViewMotion::default()
                        .with_stream_fade(Duration::from_millis(180))
                        .with_stream_fade_stagger(Duration::from_millis(12));
                    col = col.child(reply_text(text.motion(fade), None, &self.wb));
                }
                match steps.next().map(|(step, _)| step) {
                    Some(Step::Answer(line)) => {
                        if !calls.is_empty() {
                            let calls = std::mem::take(&mut calls);
                            col = col.child(self.calls_view(calls, &folder, &theme, window, cx));
                        }
                        col = col.child(answer_line(&line, &theme));
                    }
                    Some(Step::Call(call)) if show_tools => calls.push(call),
                    _ => {}
                }
            }
            if !calls.is_empty() {
                col = col.child(self.calls_view(calls, &folder, &theme, window, cx));
            }
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().min_w_0().truncate().child(run.status))
                    .children(run.time.map(|t| {
                        div()
                            .flex_none()
                            .opacity(0.7)
                            .child(crate::tool_calls::seconds(t))
                    })),
            );
            let body: AnyElement = col.into_any_element();
            log = log.child(bubble(
                usize::MAX,
                run.account,
                body,
                HoverButtons::default(),
                true,
                &look,
                cx,
            ));
        }
        for (n, p) in pending.into_iter().enumerate() {
            log = log.child(self.pending_row(n, p, running, &theme, cx));
        }
        self.color_edits(&theme, cx);
        let me = cx.weak_entity();
        let log = log.on_children_prepainted(move |bounds, _window, cx| {
            let Some(width) = bounds.first().map(|b| b.size.width) else {
                return;
            };
            let tops: Vec<f32> = bounds.iter().map(|b| b.top().as_f32()).collect();
            let last = bounds.last().map_or(0., |b| b.size.height.as_f32());
            let head = (first > 0).then(|| bounds[0].size.height.as_f32());
            let drawn: Vec<(i64, f32)> = children
                .iter()
                .zip(heights_between(&tops, gap, last))
                .filter_map(|(id, h)| Some(((*id)?, h)))
                .collect();
            let again = me
                .update(cx, |this, _| {
                    this.follow.laid_out(-this.scroll.offset().y.as_f32());
                    if let Some(head) = head {
                        this.head = head + gap;
                    }
                    this.rows.measured(width, &drawn, all) || this.is_going() || this.finder.stale
                })
                .unwrap_or(false);
            if again {
                let me = me.clone();
                cx.defer(move |cx| {
                    me.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        });
        // The whole width scrolls, also beside a column of limited width.
        let selected = self.rows.selection(cx);
        let bar = selected.map(|text| self.selection_bar(text, !idle, cx));
        let way = away.then(|| self.way_bar(news, cx));
        let hint = self.reading_hint(window, cx);
        let log = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .text_size(chat_font)
                    .id("chat-log")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(log),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::new(&self.scroll)
                        .id("chat-log-bar")
                        .axis(ScrollbarAxis::Vertical)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
            )
            .children(way)
            .children(bar);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.reading_element(cx))
            .children(self.find_bar(cx))
            .child(log)
            .children(hint)
            .into_any_element()
    }
}

/// A message to draw, or the room kept for messages that are not.
enum Shown {
    Message(Message),
    Calls(Vec<Message>),
    Space(Pixels),
}

/// The message a row starts with.
fn starts_with(shown: &Shown) -> Option<i64> {
    match shown {
        Shown::Message(m) => Some(m.id),
        Shown::Calls(calls) => calls.first().map(|m| m.id),
        Shown::Space(_) => None,
    }
}

/// `row` with a line beside it when it is the one in hand. Takes no room, so nothing moves.
fn in_hand(row: AnyElement, here: bool, theme: &Theme) -> AnyElement {
    if !here {
        return row;
    }
    div()
        .relative()
        .w_full()
        .child(row)
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(-9.))
                .w(px(3.))
                .rounded_full()
                .bg(theme.primary),
        )
        .into_any_element()
}

/// Which extra buttons a message shows on hover.
#[derive(Clone, Copy)]
struct RowActions {
    /// Nothing is running in the chat.
    idle: bool,
    edit: bool,
    regenerate: bool,
}

/// What the user answered to the agent's questions, whole.
fn answer_line(line: &str, theme: &Theme) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(line.to_string())
        .into_any_element()
}

fn message_row(
    m: &Message,
    acts: RowActions,
    look: &Shared,
    rows: &mut Rows,
    wb: &WeakEntity<Workbench>,
    cx: &mut Context<ChatLog>,
) -> AnyElement {
    let theme = &look.theme;
    match m.role {
        Role::Note => div()
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().h(px(1.)).bg(theme.border))
            .child(div().min_w_0().child(m.content.clone()))
            .child(div().flex_1().h(px(1.)).bg(theme.border))
            .into_any_element(),
        // Other tool calls are drawn by `calls_view`.
        Role::Tool => answer_line(&m.content, theme),
        Role::User | Role::Assistant => {
            let assistant = m.role == Role::Assistant;
            let who = if assistant {
                m.account_name
                    .clone()
                    .unwrap_or_else(|| "removed account".into())
            } else {
                "You".into()
            };
            let content = m.content.clone();
            let body: AnyElement = if assistant {
                let text = rows.text(m.id, &answer_apart(&content, m.answer_at), cx);
                let text = look.revealing(TextView::new(&text));
                reply_text(text, Some(content.clone().into()), wb)
                    .selectable(true)
                    .into_any_element()
            } else {
                // Selectable like replies, but shown exactly as typed (no markdown).
                let text = rows.text(m.id, &literal_markdown(&content), cx);
                look.revealing(TextView::new(&text))
                    .selectable(true)
                    .into_any_element()
            };
            let id = m.id;
            let mut extra = super::versions::buttons(m, acts.idle, wb, cx);
            let bookmark = bookmark_button(m, cx);
            let mut marked = None;
            if m.bookmarked {
                marked = Some(bookmark);
            } else {
                extra.insert(0, bookmark);
            }
            if acts.edit {
                extra.push(
                    icon_button(
                        ("edit-msg", id as usize),
                        IconName::Pencil,
                        "Edit and send again",
                    )
                    .xsmall()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.wb
                            .update(cx, |wb, cx| wb.edit_message(id, window, cx))
                            .ok();
                    }))
                    .into_any_element(),
                );
            }
            if acts.regenerate {
                extra.push(
                    icon_button(
                        ("regen", id as usize),
                        IconName::RefreshCw,
                        "Regenerate (with the account picked now)",
                    )
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.wb.update(cx, |wb, cx| wb.regenerate(window, cx)).ok();
                    }))
                    .into_any_element(),
                );
            }
            bubble(
                m.id as usize,
                who,
                body,
                HoverButtons {
                    copy: Some(content),
                    extra,
                    marked,
                    time: Some(m.created_at).filter(|t| look.times && *t > 0),
                    cost: m.cost.filter(|_| look.costs),
                },
                assistant,
                look,
                cx,
            )
        }
    }
}

impl ChatLog {
    /// A message that is written but not with the agent yet, below everything else.
    fn pending_row(
        &self,
        n: usize,
        p: Pending,
        running: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = match p.queued {
            None => "Sent, the agent reads it at its next step",
            Some(_) if running => "Queued for after this reply",
            Some(_) => "Not sent yet",
        };
        let mut foot = div()
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(state);
        if let Some(i) = p.queued {
            let button = |name: &'static str, icon, tip: &'static str| {
                icon_button((name, i), icon, tip).xsmall()
            };
            let send = if running { "Send now" } else { "Send" };
            foot = foot
                .child(
                    button("queued-send", IconName::ArrowUp, send).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.wb
                                .update(cx, |wb, cx| wb.steer_queued(i, window, cx))
                                .ok();
                        },
                    )),
                )
                .child(
                    button("queued-edit", IconName::Pencil, "Edit").on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.wb
                                .update(cx, |wb, cx| wb.edit_queued(i, window, cx))
                                .ok();
                        },
                    )),
                )
                .child(
                    button("queued-x", IconName::X, "Remove").on_click(cx.listener(
                        move |this, _, _w, cx| {
                            this.wb.update(cx, |wb, cx| wb.drop_queued(i, cx)).ok();
                        },
                    )),
                );
        }
        let text = TextView::markdown(("pending", n), literal_markdown(&p.text));
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(
                div()
                    .max_w(relative(0.88))
                    .px_3()
                    .py_2()
                    .corners_xl()
                    .bg(theme.primary.opacity(0.07))
                    .border_1()
                    .border_dashed()
                    .border_color(theme.primary.opacity(0.28))
                    .child(text),
            )
            .child(foot)
            .into_any_element()
    }
}

impl Workbench {
    /// The messages of the chat on screen that the agent has not got yet, oldest first.
    fn waiting_messages(&self) -> Vec<Pending> {
        let steered = self.run_here().into_iter().flat_map(|r| &r.steered);
        let queued = self.queued.iter().enumerate();
        steered
            .map(|q| Pending {
                text: q.content(),
                queued: None,
            })
            .chain(
                queued
                    .filter(|(_, q)| Some(q.chat_id) == self.current)
                    .map(|(i, q)| Pending {
                        text: q.content(),
                        queued: Some(i),
                    }),
            )
            .collect()
    }

    /// A fingerprint of everything the chat log shows. When it changes, the cached log view
    /// is told to render again; otherwise it is reused as it was.
    fn chat_log_fingerprint(&self, cx: &App) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.current.hash(&mut h);
        self.messages.len().hash(&mut h);
        if let Some(last) = self.messages.last() {
            (last.id, last.content.len()).hash(&mut h);
        }
        self.versions.hash(&mut h);
        for m in self.messages.iter().filter(|m| m.bookmarked) {
            m.id.hash(&mut h);
        }
        self.settings.bool("chat_times").hash(&mut h);
        self.settings.bool("reply_costs").hash(&mut h);
        // "Today" becomes "Yesterday" at midnight.
        chat_times::day(crate::usage::now()).hash(&mut h);
        for p in self.waiting_messages() {
            (p.text, p.queued).hash(&mut h);
        }
        self.chat_visible.hash(&mut h);
        self.agent_view.active.hash(&mut h);
        self.settings.bool("show_tool_calls").hash(&mut h);
        self.settings.bool("code_previews").hash(&mut h);
        self.settings.int("chat_font_size").hash(&mut h);
        self.settings.text("chat_style").hash(&mut h);
        self.settings.text("chat_width").hash(&mut h);
        self.account_colors.hash(&mut h);
        let theme = cx.theme();
        format!(
            "{:?}{:?}{:?}{:?}{:?}{:?}",
            theme.radius,
            theme.background,
            theme.foreground,
            theme.primary,
            theme.muted_foreground,
            theme.font_size
        )
        .hash(&mut h);
        std::sync::Arc::as_ptr(&theme.highlight_theme).hash(&mut h);
        if let Some(run) = self.run_here() {
            run.account.name.hash(&mut h);
            run.buf.len().hash(&mut h);
            run.tools.len().hash(&mut h);
            for t in &run.tools {
                (t.ok, t.summary.len(), t.detail.output.len()).hash(&mut h);
            }
            (
                run.waiting,
                run.questions.is_empty(),
                self.working_subagents(self.current),
                &run.commands,
            )
                .hash(&mut h);
        } else if let Some(sub) = self.current.and_then(|id| self.subs.get(&id)) {
            1u8.hash(&mut h);
            for t in &sub.tools {
                t.id.hash(&mut h);
            }
        } else {
            0u8.hash(&mut h);
        }
        h.finish()
    }

    /// Re-renders the chat log if (and only if) what it shows changed.
    pub(crate) fn sync_chat_log(&mut self, cx: &mut Context<Self>) {
        let sig = self.chat_log_fingerprint(cx);
        if sig != self.chat_log_sig {
            self.chat_log_sig = sig;
            self.chat_log.update(cx, |_, cx| cx.notify());
        }
    }
}

/// The buttons a message shows while hovered: copy (with the text to copy) and any others.
#[derive(Default)]
struct HoverButtons {
    copy: Option<String>,
    extra: Vec<AnyElement>,
    /// The button of a bookmarked message, which always shows.
    marked: Option<AnyElement>,
    /// When it was written.
    time: Option<i64>,
    /// What the reply took.
    cost: Option<store::ReplyCost>,
}

/// The day `m` was written on, when `before` was written on another one. A chat that starts
/// today does not say so.
fn new_day(before: Option<&Message>, m: &Message, today: Option<Date>) -> Option<String> {
    let known = |m: &Message| {
        let secs = Some(m.created_at).filter(|t| *t > 0)?;
        chat_times::day(secs)
    };
    let (day, today) = (known(m)?, today?);
    let last = match before {
        Some(before) => known(before)?,
        None => today,
    };
    (day != last).then(|| chat_times::day_name(day, today))
}

/// `row` below a line with the name of a day.
fn with_day(row: AnyElement, day: Option<&str>, theme: &Theme) -> AnyElement {
    let Some(day) = day else {
        return row;
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_5()
        .child(
            div()
                .flex()
                .justify_center()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(day.to_string()),
        )
        .child(row)
        .into_any_element()
}

/// One chat message: a reply with the account's avatar and name on top, or one of yours,
/// a bubble on the right or (flat) with a header as well.
fn bubble(
    id: usize,
    who: String,
    body: AnyElement,
    buttons: HoverButtons,
    assistant: bool,
    look: &Shared,
    cx: &mut Context<ChatLog>,
) -> AnyElement {
    let theme = &look.theme;
    let HoverButtons {
        copy,
        extra,
        marked,
        time,
        cost,
    } = buttons;
    let cost = cost.map(|cost| {
        div()
            .id(("cost", id))
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(super::context::cost_label(&cost))
            .tooltip(move |window, cx| {
                let text = super::context::cost_details(&cost);
                gpui_kit::component::tooltip::Tooltip::new(text).build(window, cx)
            })
    });
    let time = time.map(|secs| {
        div()
            .id(("time", id))
            .flex_none()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(chat_times::clock(secs))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(chat_times::full(secs)).build(window, cx)
            })
    });
    let group = SharedString::from(format!("msg-{id}"));
    let copy_button = |text: String, tip: &'static str| {
        div()
            .flex_none()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .child(
                icon_button(("copy", id), IconName::Copy, tip)
                    .xsmall()
                    .on_click(cx.listener(move |_, _, _w, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    })),
            )
    };
    if !assistant && look.style != Style::Flat {
        return div()
            .group(group.clone())
            .w_full()
            .flex()
            .justify_end()
            .items_start()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .invisible()
                    .group_hover(group.clone(), |s| s.visible())
                    .children(time)
                    .child(div().flex().children(extra)),
            )
            .children(copy.map(|text| copy_button(text, "Copy message")))
            .children(marked)
            .child(
                div()
                    .max_w(relative(0.88))
                    .px_3()
                    .py_2()
                    .corners_xl()
                    .bg(theme.primary.opacity(0.14))
                    .border_1()
                    .border_color(if look.gone_to == Some(id as i64) {
                        theme.primary
                    } else {
                        theme.primary.opacity(0.28)
                    })
                    .child(body),
            )
            .into_any_element();
    }
    let color = if assistant {
        look.colors.get(&who).copied().unwrap_or(theme.primary)
    } else {
        theme.muted_foreground
    };
    let face = avatar(&who, color, px(24.));
    let body = if look.style == Style::Both {
        div()
            .flex()
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .corners_xl()
                    .bg(theme.secondary)
                    .border_1()
                    .border_color(theme.border)
                    .child(body),
            )
            .into_any_element()
    } else {
        body
    };
    let mut header = div().flex().items_center().h(px(24.)).child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_baseline()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(who),
            )
            .children(time)
            .children(cost),
    );
    header = header.child(
        div()
            .flex()
            .flex_none()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .children(extra),
    );
    if let Some(text) = copy {
        header = header.child(copy_button(
            text,
            if assistant {
                "Copy reply"
            } else {
                "Copy message"
            },
        ));
    }
    header = header.children(marked);
    div()
        .group(group)
        .w_full()
        .flex()
        .items_start()
        .gap_3()
        .child(face)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(header)
                .child(body),
        )
        .into_any_element()
}

/// Markdown that shows `text` exactly as typed: punctuation escaped, line breaks kept,
/// leading spaces kept (so an indented line is not read as a code block).
pub(super) fn literal_markdown(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    for (i, line) in lines.iter().enumerate() {
        let body = line.trim_start_matches([' ', '\t']);
        for c in line[..line.len() - body.len()].chars() {
            let n = if c == '\t' { 4 } else { 1 };
            out.extend(std::iter::repeat_n('\u{a0}', n));
        }
        for c in body.chars() {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
        }
        if let Some(next) = lines.get(i + 1) {
            // A backslash before the newline is a hard line break, except around blank
            // lines, which already separate paragraphs.
            if !line.trim().is_empty() && !next.trim().is_empty() {
                out.push('\\');
            }
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{items, literal_markdown, Item};
    use store::{Message, Role};

    #[core::prelude::v1::test]
    fn tool_calls_in_a_row_are_one_row() {
        let messages: Vec<Message> = [
            (Role::User, "hi"),
            (Role::Tool, "Read a"),
            (Role::Tool, "Bash b"),
            (Role::Tool, "You answered: Red? → Blue"),
            (Role::Tool, "Read c"),
            (Role::Assistant, "done"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (role, content))| Message {
            id: i as i64,
            chat_id: 1,
            role,
            content: content.into(),
            account_id: None,
            account_name: None,
            detail: false,
            answer_at: 0,
            created_at: 0,
            bookmarked: false,
            cost: None,
        })
        .collect();
        let one = Item::Message;
        assert_eq!(
            items(&messages, true),
            [one(0), Item::Calls(1..3), one(3), Item::Calls(4..5), one(5)]
        );
        assert_eq!(items(&messages, false), [one(0), one(3), one(5)]);
    }

    #[core::prelude::v1::test]
    fn a_day_is_named_where_it_begins() {
        const DAY: i64 = 86_400;
        let now = 1_772_452_800;
        let at = |created_at| Message {
            id: 1,
            chat_id: 1,
            role: Role::User,
            content: String::new(),
            account_id: None,
            account_name: None,
            detail: false,
            answer_at: 0,
            created_at,
            bookmarked: false,
            cost: None,
        };
        let today = crate::chat_times::day(now);
        let name =
            |before: Option<i64>, m: i64| super::new_day(before.map(at).as_ref(), &at(m), today);
        assert_eq!(name(None, now), None);
        assert_eq!(name(None, now - DAY).as_deref(), Some("Yesterday"));
        assert_eq!(name(Some(now - DAY), now).as_deref(), Some("Today"));
        assert_eq!(name(Some(now), now), None);
        assert_eq!(name(Some(now), 0), None, "not known");
    }

    #[core::prelude::v1::test]
    fn user_text_is_shown_as_typed() {
        assert_eq!(literal_markdown("hi there"), "hi there");
        assert_eq!(literal_markdown("*not bold* # x"), "\\*not bold\\* \\# x");
        assert_eq!(literal_markdown("a\nb"), "a\\\nb");
        assert_eq!(literal_markdown("a\n\nb"), "a\n\nb");
        assert_eq!(literal_markdown("    code"), "\u{a0}\u{a0}\u{a0}\u{a0}code");
        assert_eq!(literal_markdown("1. x"), "1\\. x");
        assert_eq!(literal_markdown("é ü"), "é ü");
    }
}
