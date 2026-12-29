//! A step of the agent while its reply streams: a tool call, or a stretch of thinking. Also its
//! to-do list, shown above the message box.
use super::{ActiveRun, Workbench};
use crate::reply_parts;
use crate::shape::Corners as _;
use crate::tool_calls::{self, Kind};
use agents::{tool_text, Todo, TodoState};
use gpui_kit::assets::IconName;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::{Duration, Instant};
use store::ToolDetail;

/// Most that is kept about tool calls, over all chats. The oldest go first.
pub(super) const MAX_KEPT: i64 = 200 * 1024 * 1024;

/// A step shown while the turn streams, and what is known about it so far.
pub struct ToolCard {
    pub id: String,
    pub summary: String,
    /// `None` while running, then whether it succeeded.
    pub ok: Option<bool>,
    /// How much of the reply text there was when the step started (where it goes in the
    /// live view).
    pub at: usize,
    pub detail: ToolDetail,
    pub started: Instant,
    pub took: Option<Duration>,
    /// What it did on the screen, which is never kept.
    private: bool,
}

impl ToolCard {
    pub fn new(id: String, tool: &str, summary: String, input: String, at: usize) -> Self {
        Self {
            id,
            summary,
            ok: None,
            at,
            detail: ToolDetail {
                input,
                ..ToolDetail::default()
            },
            started: Instant::now(),
            took: None,
            private: tool == "Computer" || tool.starts_with("mcp__sennit-computer__"),
        }
    }

    pub fn is_thought(&self) -> bool {
        // Its line is only known at the end.
        self.summary.is_empty() || Kind::of(&self.summary) == Kind::Thought
    }

    /// Its to-do list has a place of its own, so changing it is not listed.
    pub fn is_todo(&self) -> bool {
        Kind::of(&self.summary) == Kind::Todo
    }

    pub fn finish(&mut self, ok: bool, output: String, diff: &[String]) {
        self.ok = Some(ok);
        self.took = Some(self.started.elapsed());
        if !self.private {
            self.detail.output = output;
            self.detail.diff = tool_text(&diff.join("\n"));
        }
        self.detail.ms = self.took.and_then(|t| i64::try_from(t.as_millis()).ok());
    }

    /// Whether there is anything to see when it is opened.
    pub fn openable(&self) -> bool {
        !self.private
    }
}

/// Adds to what the model thinks: to the step it is in, or in a new one.
pub(super) fn think(tools: &mut Vec<ToolCard>, at: usize, text: &str) {
    match tools.last_mut() {
        Some(t) if t.is_thought() && t.ok.is_none() => t.detail.output.push_str(text),
        _ => {
            let id = format!("thought-{}", tools.len());
            let mut card = ToolCard::new(id, "", String::new(), String::new(), at);
            card.detail.output = text.to_string();
            tools.push(card);
        }
    }
}

/// The model goes on to something else.
pub(super) fn stop_thinking(tools: &mut [ToolCard]) {
    let Some(t) = tools
        .last_mut()
        .filter(|t| t.is_thought() && t.ok.is_none())
    else {
        return;
    };
    let text = tool_text(t.detail.output.trim());
    t.finish(true, text, &[]);
    t.summary = tool_calls::thought_line(t.took.unwrap_or_default());
}

/// Where the answer starts in the text of a reply that took these steps.
pub(super) fn answer_at(buf: &str, tools: &[ToolCard]) -> usize {
    let ats: Vec<usize> = tools.iter().map(|t| t.at).collect();
    reply_parts::answer_at(buf, &ats)
}

impl ActiveRun {
    /// What the agent does right now, in a few words.
    pub(super) fn doing(&self) -> String {
        match self.tools.iter().rev().find(|t| t.ok.is_none()) {
            Some(t) if !t.is_thought() => tool_calls::doing(&t.summary),
            None if self.tools.last().map_or(0, |t| t.at) < self.buf.len() => "Writing…".into(),
            _ => "Thinking…".into(),
        }
    }
}

impl Workbench {
    /// Once a second: the time in the status line of a running reply goes on.
    pub(super) fn tick_chat(&mut self, cx: &mut Context<Self>) {
        let working = self.current.is_some_and(|id| self.subs.contains_key(&id));
        if self.run_here().is_some() || working {
            self.chat_log.update(cx, |_, cx| cx.notify());
        }
    }

    /// The agent's to-do list: how far it is, and unfolded every step.
    pub(super) fn todo_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.todos.get(&self.current?)?;
        let done = done(list);
        if list.is_empty() || (done == list.len() && self.run_here().is_none()) {
            return None;
        }
        let theme = cx.theme().clone();
        let now = list.iter().find(|t| t.state == TodoState::Doing);
        let fold = if self.todos_folded {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let head = div()
            .id("todo-head")
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1p5()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _w, cx| {
                this.todos_folded = !this.todos_folded;
                cx.notify();
            }))
            .child(Icon::new(fold).with_size(Size::XSmall))
            .child(
                div()
                    .flex_none()
                    .child(format!("To-do {done} of {}", list.len())),
            )
            .when(self.todos_folded, |d| {
                d.children(now.map(|t| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(t.title.clone())
                }))
            });
        let steps = (!self.todos_folded).then(|| {
            let mut rows = div()
                .id("todo-steps")
                .max_h(px(180.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .pb_2();
            for t in list {
                let (icon, color) = match t.state {
                    TodoState::Done => (IconName::CircleCheck, theme.success),
                    TodoState::Doing => (IconName::LoaderCircle, theme.primary),
                    TodoState::Open => (IconName::Circle, theme.muted_foreground),
                };
                rows = rows.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(
                            Icon::new(icon)
                                .with_size(Size::XSmall)
                                .mt_0p5()
                                .flex_none()
                                .text_color(color),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .when(t.state == TodoState::Done, |d| {
                                    d.text_color(theme.muted_foreground).line_through()
                                })
                                .child(t.title.clone()),
                        ),
                );
            }
            super::own_scroll("todo-wrap", rows)
        });
        Some(
            div()
                .text_xs()
                .corners_lg()
                .border_1()
                .border_color(theme.border)
                .child(head)
                .children(steps)
                .into_any_element(),
        )
    }
}

fn done(list: &[Todo]) -> usize {
    list.iter().filter(|t| t.state == TodoState::Done).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn thinking_is_a_step_until_something_else_happens() {
        let mut tools = Vec::new();
        think(&mut tools, 0, "Let me ");
        think(&mut tools, 0, "look.\n\n");
        assert_eq!(tools.len(), 1);
        assert!(tools[0].is_thought() && tools[0].ok.is_none());
        stop_thinking(&mut tools);
        assert_eq!(tools[0].detail.output, "Let me look.");
        assert_eq!(tools[0].summary, "Thought for 1s");
        // Nothing to end: a call that runs stays as it is.
        let call = ToolCard::new("a".into(), "Bash", "Bash make".into(), "make".into(), 0);
        tools.push(call);
        stop_thinking(&mut tools);
        assert_eq!(tools[1].ok, None);
        think(&mut tools, 0, "Next");
        assert_eq!(tools.len(), 3);
    }

    #[core::prelude::v1::test]
    fn what_is_on_the_screen_is_not_kept() {
        let mut card = ToolCard::new(
            "a".into(),
            "mcp__sennit-computer__read_screen",
            "Computer: read screen".into(),
            String::new(),
            0,
        );
        card.finish(true, "private text".into(), &[]);
        assert_eq!(card.detail.output, "");
        assert!(!card.openable());
    }
}
