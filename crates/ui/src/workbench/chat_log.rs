//! The conversation's message list, as a view of its own.
//!
//! Every click in the app re-renders the workbench, and a long chat (each reply a markdown
//! view) made each of those renders slow. Here the log is a separate view that the
//! workbench shows cached: gpui reuses its last layout and paint until the log is told
//! something changed (`Workbench::sync_chat_log`). When it does render, only the messages
//! near the visible part are drawn (`chat_rows.rs`).
use super::chat::CHAT_WINDOW;
use super::chat_rows::{heights_between, Look, Part, Rows};
use super::chat_view::tool_line;
use super::choices::is_answer;
use super::Workbench;
use crate::account_colors::avatar;
use crate::shape::Corners as _;
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::text::TextView;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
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
    show_tools: bool,
    /// The colors of accounts, by name.
    colors: HashMap<String, Hsla>,
}

/// The message list. It reads what to show from the workbench when it renders.
pub struct ChatLog {
    wb: WeakEntity<Workbench>,
    scroll: ScrollHandle,
    pub(super) rows: Rows,
}

impl ChatLog {
    pub fn new(wb: WeakEntity<Workbench>, scroll: ScrollHandle) -> Self {
        Self {
            wb,
            scroll,
            rows: Rows::default(),
        }
    }
}

/// The reply being streamed, copied out of the workbench for one render.
struct Streaming {
    account: String,
    buf: String,
    /// Tool summary, state, and where in `buf` it happened.
    tools: Vec<(String, Option<bool>, usize)>,
    /// Shown while there is nothing else.
    idle: String,
}

/// The reply split at its tool calls: text before the first tool, between tools, and after
/// the last one (as many parts as tools plus one). Offsets are clamped to `buf`.
pub(crate) fn split_at_tools<'a>(buf: &'a str, ats: &[usize]) -> Vec<&'a str> {
    let mut parts = Vec::with_capacity(ats.len() + 1);
    let mut prev = 0;
    for &a in ats {
        let mut a = a.clamp(prev, buf.len());
        while !buf.is_char_boundary(a) {
            a -= 1;
        }
        parts.push(&buf[prev..a]);
        prev = a;
    }
    parts.push(&buf[prev..]);
    parts
}

impl Render for ChatLog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        // What `gap_5` below comes to: gpui lays out in whole pixels of the screen.
        let gap = window.pixel_snap(window.rem_size() * 1.25).as_f32();
        let Some(wb) = self.wb.upgrade() else {
            return div().into_any_element();
        };
        // Copy what is needed so the workbench is not borrowed while building elements.
        let (messages, first, streaming, show_tools, chat_font, idle, last_reply, width, look) = {
            let wb = wb.read(cx);
            // A subagent's chat is only read, so its messages cannot be edited either.
            let busy = wb.run_here().is_some() || wb.shown_parent().is_some();
            // Regenerate only when the chat ends in a reply to its last question.
            let last_is_reply = wb
                .messages
                .iter()
                .rev()
                .find(|m| m.role != Role::Tool)
                .is_some_and(|m| m.role == Role::Assistant);
            let first = wb.messages.len().saturating_sub(wb.chat_visible);
            let show_tools = wb.settings.bool("show_tool_calls");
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
                show_tools,
                colors: colors.collect(),
            };
            let chat_font = px(wb.settings.int("chat_font_size") as f32);
            let streaming = wb.run_here().map(|r| Streaming {
                account: r.account.name.clone(),
                buf: r.buf.clone(),
                tools: r
                    .tools
                    .iter()
                    .map(|t| (t.summary.clone(), t.ok, t.at))
                    .collect(),
                idle: if !r.questions.is_empty() {
                    "Waiting for your answer below".into()
                } else if r.waiting {
                    super::subagents::waiting_text(wb.working_subagents(wb.current), &r.commands)
                } else {
                    "Thinking…".into()
                },
            });
            let streaming = streaming.or_else(|| {
                let sub = wb.subs.get(&wb.current?)?;
                Some(Streaming {
                    account: sub.account.name.clone(),
                    buf: String::new(),
                    tools: sub
                        .tools
                        .iter()
                        .map(|t| (t.summary.clone(), t.ok, 0))
                        .collect(),
                    idle: "Working…".into(),
                })
            });
            // Edit any of your messages and redo the newest reply, when nothing is running.
            let idle = streaming.is_none() && !busy;
            let shown = &wb.messages[first..];
            let last_reply = shown
                .iter()
                .rev()
                .find(|m| m.role == Role::Assistant)
                .map(|m| m.id)
                .filter(|_| last_is_reply);
            let ids: Vec<i64> = shown.iter().map(|m| m.id).collect();
            self.rows.prepare(
                Look {
                    chat: wb.current,
                    show_tools,
                    style,
                    font: chat_font,
                    theme_font: theme.font_size,
                    families: (theme.font_family.clone(), theme.mono_font_family.clone()),
                },
                &ids,
            );
            let top = -self.scroll.offset().y.as_f32();
            let screen = self.scroll.bounds().size.height.as_f32();
            // Only what is drawn is copied.
            let messages: Vec<Shown> = self
                .rows
                .parts(&ids, top..top + screen, gap, window, cx)
                .into_iter()
                .map(|part| match part {
                    Part::Row(i) => Shown::Message(shown[i].clone()),
                    Part::Space(height) => Shown::Space(px(height)),
                })
                .collect();
            (
                messages, first, streaming, show_tools, chat_font, idle, last_reply, width, shared,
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
        for shown in &messages {
            let m = match shown {
                Shown::Message(m) => m,
                Shown::Space(height) => {
                    all = false;
                    children.push(None);
                    log = log.child(div().flex_none().h(*height));
                    continue;
                }
            };
            let acts = RowActions {
                edit: idle && m.role == Role::User,
                regenerate: idle && Some(m.id) == last_reply,
            };
            children.push(Some(m.id));
            log = log.child(message_row(m, acts, &look, &mut self.rows, cx));
        }
        if let Some(run) = streaming {
            // Text and tool calls in the order they happened, each part its own paragraph.
            let ats: Vec<usize> = run.tools.iter().map(|t| t.2).collect();
            let parts = split_at_tools(&run.buf, &ats);
            let mut col = div().flex().flex_col().gap_3();
            for (i, part) in parts.iter().enumerate() {
                if !part.trim().is_empty() {
                    col = col.child(with_code_copy(TextView::markdown(
                        ElementId::from(("stream", i)),
                        part.trim().to_string(),
                    )));
                }
                match run.tools.get(i) {
                    Some((line, ..)) if is_answer(line) => {
                        col = col.child(answer_line(line, &theme));
                    }
                    Some((summary, ok, _)) if show_tools => {
                        col = col.child(tool_line(summary, Some(*ok), &theme));
                    }
                    _ => {}
                }
            }
            if run.buf.trim().is_empty() && (run.tools.is_empty() || !show_tools) {
                col = col.child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(run.idle.clone()),
                );
            }
            let body: AnyElement = col.into_any_element();
            log = log.child(bubble(
                usize::MAX,
                run.account,
                body,
                HoverButtons {
                    copy: None,
                    extra: Vec::new(),
                },
                true,
                &look,
                cx,
            ));
        }
        let me = cx.weak_entity();
        let log = log.on_children_prepainted(move |bounds, _window, cx| {
            let Some(width) = bounds.first().map(|b| b.size.width) else {
                return;
            };
            let tops: Vec<f32> = bounds.iter().map(|b| b.top().as_f32()).collect();
            let last = bounds.last().map_or(0., |b| b.size.height.as_f32());
            let drawn: Vec<(i64, f32)> = children
                .iter()
                .zip(heights_between(&tops, gap, last))
                .filter_map(|(id, h)| Some(((*id)?, h)))
                .collect();
            let again = me
                .update(cx, |this, _| this.rows.measured(width, &drawn, all))
                .unwrap_or(false);
            if again {
                let me = me.clone();
                cx.defer(move |cx| {
                    me.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        });
        // The whole width scrolls, also beside a column of limited width.
        div()
            .text_size(chat_font)
            .id("chat-log")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(log)
            .into_any_element()
    }
}

/// A message to draw, or the room kept for messages that are not.
enum Shown {
    Message(Message),
    Space(Pixels),
}

/// Which extra buttons a message shows on hover.
#[derive(Clone, Copy)]
struct RowActions {
    edit: bool,
    regenerate: bool,
}

/// A copy button in the corner of every code block.
fn with_code_copy(tv: TextView) -> TextView {
    tv.code_block_actions(|block, _window, _cx| {
        let code = block.code().to_string();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        code.hash(&mut h);
        Button::new(("copy-code", h.finish() as usize))
            .xsmall()
            .ghost()
            .icon(Icon::new(IconName::Copy))
            .tooltip("Copy code")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
            })
    })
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
        // Part of the conversation, so whole and also with the tool calls hidden.
        Role::Tool if is_answer(&m.content) => answer_line(&m.content, theme),
        Role::Tool if !look.show_tools => div().into_any_element(),
        Role::Tool => {
            let failed = super::chat::tool_failed(&m.content);
            tool_line(&m.content, failed.then_some(Some(false)), theme)
        }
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
                let text = rows.text(m.id, &content, cx);
                with_code_copy(TextView::new(&text))
                    .selectable(true)
                    .into_any_element()
            } else {
                // Selectable like replies, but shown exactly as typed (no markdown).
                let text = rows.text(m.id, &literal_markdown(&content), cx);
                TextView::new(&text).selectable(true).into_any_element()
            };
            let id = m.id;
            let mut extra: Vec<AnyElement> = Vec::new();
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
                },
                assistant,
                look,
                cx,
            )
        }
    }
}

impl Workbench {
    /// A fingerprint of everything the chat log shows. When it changes, the cached log view
    /// is told to render again; otherwise it is reused as it was.
    fn chat_log_fingerprint(&self, cx: &App) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.current.hash(&mut h);
        self.messages.len().hash(&mut h);
        if let Some(last) = self.messages.last() {
            (last.id, last.content.len()).hash(&mut h);
        }
        self.chat_visible.hash(&mut h);
        self.agent_view.active.hash(&mut h);
        self.settings.bool("show_tool_calls").hash(&mut h);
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
        if let Some(run) = self.run_here() {
            run.account.name.hash(&mut h);
            run.buf.len().hash(&mut h);
            run.tools.len().hash(&mut h);
            for t in &run.tools {
                (t.ok, t.summary.len()).hash(&mut h);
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
struct HoverButtons {
    copy: Option<String>,
    extra: Vec<AnyElement>,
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
    let HoverButtons { copy, extra } = buttons;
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
                    .invisible()
                    .group_hover(group.clone(), |s| s.visible())
                    .children(extra),
            )
            .children(copy.map(|text| copy_button(text, "Copy message")))
            .child(
                div()
                    .max_w(relative(0.88))
                    .px_3()
                    .py_2()
                    .corners_xl()
                    .bg(theme.primary.opacity(0.14))
                    .border_1()
                    .border_color(theme.primary.opacity(0.28))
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
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .child(who),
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
fn literal_markdown(text: &str) -> String {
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
    use super::{literal_markdown, split_at_tools};

    #[core::prelude::v1::test]
    fn splits_the_reply_at_its_tool_calls() {
        assert_eq!(split_at_tools("ab", &[]), ["ab"]);
        assert_eq!(split_at_tools("one\n\ntwo", &[3]), ["one", "\n\ntwo"]);
        assert_eq!(split_at_tools("x", &[0, 0, 5]), ["", "", "x", ""]);
        assert_eq!(split_at_tools("é", &[1]), ["", "é"]);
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
