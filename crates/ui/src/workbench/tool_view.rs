//! Tool calls in the chat log: a line per call that opens to what it was given and returned,
//! and one line for a group of them.
use super::chat_log::ChatLog;
use super::ToolCard;
use crate::shape::Corners as _;
use crate::tool_calls::{seconds, summarize, Kind};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use store::{Message, ToolDetail};

/// Calls in a row that become one line.
const GROUP: usize = 3;

/// Most lines of a difference that are drawn. Copying takes all.
const MAX_DIFF_LINES: usize = 400;

/// A call in the log: stored under its message's id, or running.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Stored(i64),
    Live(String),
}

impl Key {
    fn element(&self, what: &'static str) -> ElementId {
        match self {
            Key::Stored(id) => (what, *id as usize).into(),
            Key::Live(id) => SharedString::from(format!("{what}-{id}")).into(),
        }
    }
}

/// Which calls and groups are open. A group goes by its first call.
#[derive(Default)]
pub(super) struct Opened {
    calls: HashSet<Key>,
    groups: HashSet<Key>,
    /// What was read from the database for the open ones.
    details: HashMap<i64, ToolDetail>,
}

impl Opened {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    fn toggle(set: &mut HashSet<Key>, key: Key) {
        if !set.remove(&key) {
            set.insert(key);
        }
    }

    /// Running calls were stored, each under the id next to it. What is open stays open.
    pub(super) fn stored(&mut self, calls: &[(&ToolCard, i64)]) {
        let Some((_, first)) = calls.first() else {
            return;
        };
        let mut group = false;
        for (card, id) in calls {
            let live = Key::Live(card.id.clone());
            group |= self.groups.remove(&live);
            if self.calls.remove(&live) {
                self.calls.insert(Key::Stored(*id));
                self.details.insert(*id, card.detail.clone());
            }
        }
        // Those of one reply are a single group now.
        if group {
            self.groups.insert(Key::Stored(*first));
        }
    }
}

/// One call, ready to draw.
pub(super) struct Call {
    key: Key,
    line: String,
    /// `None` while it runs, then whether it succeeded.
    ok: Option<bool>,
    /// How long it has been running, or ran.
    time: Option<Duration>,
    openable: bool,
    /// What a running reply knows about it, when it is open.
    detail: Option<ToolDetail>,
}

impl Call {
    pub(super) fn stored(m: &Message) -> Self {
        Self {
            key: Key::Stored(m.id),
            line: m.content.clone(),
            ok: Some(!super::chat::tool_failed(&m.content)),
            time: None,
            openable: m.detail,
            detail: None,
        }
    }

    pub(super) fn live(t: &ToolCard, opened: &Opened) -> Self {
        let key = Key::Live(t.id.clone());
        let line = if t.summary.is_empty() {
            "Thinking…".into()
        } else {
            t.summary.clone()
        };
        let time = t.took.unwrap_or_else(|| t.started.elapsed());
        Self {
            detail: opened.calls.contains(&key).then(|| t.detail.clone()),
            key,
            line,
            ok: t.ok,
            // Its line says it already.
            time: (time.as_secs() > 0 && (t.ok.is_none() || !t.is_thought())).then_some(time),
            openable: t.openable(),
        }
    }
}

impl ChatLog {
    fn toggle_call(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(key, Key::Live(_)) {
            // At the end of a running reply, the end stays in view.
            if let Some(wb) = self.wb.upgrade().filter(|wb| wb.read(cx).near_bottom()) {
                wb.read(cx).scroll_chat_to_end(window);
            }
        }
        if let Key::Stored(id) = key {
            let detail = self
                .wb
                .upgrade()
                .and_then(|wb| wb.read(cx).db.tool_detail(id).ok().flatten());
            self.opened.details.insert(id, detail.unwrap_or_default());
        }
        Opened::toggle(&mut self.opened.calls, key);
        cx.notify();
    }

    /// Calls that came right after each other.
    pub(super) fn calls_view(
        &self,
        calls: Vec<Call>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut col = div().w_full().min_w_0().flex().flex_col().gap_1p5();
        let Some(first) = calls.first().map(|c| c.key.clone()) else {
            return col.into_any_element();
        };
        let inset = calls.len() >= GROUP;
        let open = !inset || self.opened.groups.contains(&first);
        if inset {
            col = col.child(group_line(&calls, first, open, theme, cx));
        }
        // What runs, and what the user opened, shows in a folded group too.
        let shows = |c: &&Call| open || c.ok.is_none() || self.opened.calls.contains(&c.key);
        for call in calls.iter().filter(shows) {
            let line = self.call_view(call, theme, window, cx);
            col = col.child(
                div()
                    .w_full()
                    .min_w_0()
                    .when(inset, |d| d.pl_4())
                    .child(line),
            );
        }
        col.into_any_element()
    }

    fn call_view(
        &self,
        call: &Call,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = call.openable && self.opened.calls.contains(&call.key);
        let (icon, color) = match call.ok {
            None => (IconName::LoaderCircle, theme.primary),
            Some(false) => (IconName::X, theme.danger),
            Some(true) if Kind::of(&call.line) == Kind::Thought => {
                (IconName::Brain, theme.muted_foreground)
            }
            Some(true) => (IconName::Check, theme.success),
        };
        let time = call.time.map(seconds);
        let key = call.key.clone();
        let line = div()
            .id(call.key.element("call"))
            .flex()
            .items_center()
            .gap_2()
            .max_w_full()
            .px_2p5()
            .py_1()
            .corners_md()
            .bg(theme.muted)
            .text_xs()
            .font_family(theme.mono_font_family.clone())
            .text_color(theme.muted_foreground)
            .child(Icon::new(icon).with_size(Size::XSmall).text_color(color))
            .child(div().min_w_0().truncate().child(call.line.clone()))
            .children(time.map(|t| div().flex_none().opacity(0.7).child(t)))
            .when(call.openable, |d| {
                d.cursor_pointer()
                    .hover(|d| d.text_color(theme.foreground))
                    .child(Icon::new(chevron(open)).with_size(Size::XSmall))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_call(key.clone(), window, cx);
                    }))
            });
        let detail = open.then(|| {
            let known = match &call.key {
                Key::Stored(id) => self.opened.details.get(id),
                Key::Live(_) => call.detail.as_ref(),
            };
            self.detail_view(call, &known.cloned().unwrap_or_default(), theme, window, cx)
        });
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().child(line))
            .children(detail)
            .into_any_element()
    }

    /// An open call: what it was given, what it changed and what it returned.
    fn detail_view(
        &self,
        call: &Call,
        d: &ToolDetail,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = Kind::of(&call.line);
        let note = |text: String| {
            div()
                .font_family(theme.font_family.clone())
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let mut body = div()
            .id(call.key.element("call-body"))
            .max_h(px(320.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_2p5();
        if !d.input.is_empty() {
            let prompt = if kind == Kind::Shell { "$ " } else { "" };
            body = body.child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(format!("{prompt}{}", d.input)),
            );
        }
        if !d.diff.is_empty() {
            let mut lines = div().flex().flex_col();
            for l in d.diff.lines().take(MAX_DIFF_LINES) {
                let color = match l.chars().next() {
                    Some('+') => theme.success,
                    Some('-') => theme.danger,
                    _ => theme.muted_foreground,
                };
                lines = lines.child(div().text_color(color).child(l.to_string()));
            }
            let more = d.diff.lines().count().saturating_sub(MAX_DIFF_LINES);
            body = body.child(lines);
            if more > 0 {
                body = body.child(note(format!("{more} more lines")));
            }
        }
        // After a change, the CLI only says that it worked.
        let told = !d.diff.is_empty() && call.ok == Some(true);
        if !d.output.is_empty() && !told {
            let words = kind == Kind::Thought || call.line == "Thinking…";
            body = body.child(
                div()
                    .when(words, |x| x.font_family(theme.font_family.clone()))
                    .child(d.output.clone()),
            );
        } else if call.ok.is_none() {
            body = body.child(note(
                "Still working. What it returns shows when it is done.".into(),
            ));
        } else if !told {
            body = body.child(note("It returned nothing.".into()));
        }
        if let Some(ms) = d.ms.filter(|ms| *ms >= 1000 && kind != Kind::Thought) {
            let took = seconds(Duration::from_millis(ms.unsigned_abs()));
            body = body.child(note(format!("Took {took}")));
        }

        let copy = |what: &'static str, label: &'static str, text: &str| {
            let text = text.to_string();
            (!text.is_empty()).then(|| {
                Button::new(call.key.element(what))
                    .xsmall()
                    .ghost()
                    .icon(Icon::new(IconName::Copy))
                    .label(label)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    })
            })
        };
        let (out_label, result) = match kind {
            _ if told => ("Changes", &d.diff),
            Kind::Shell => ("Output", &d.output),
            _ => ("Copy", &d.output),
        };
        let mut buttons = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_0p5()
            .border_t_1()
            .border_color(theme.border)
            .children(copy("copy-out", out_label, result));
        if kind == Kind::Shell && !d.input.is_empty() {
            let command = d.input.clone();
            buttons = buttons
                .children(copy("copy-in", "Command", &d.input))
                .child(
                    Button::new(call.key.element("call-run"))
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::SquareTerminal))
                        .label("Run in terminal")
                        .tooltip("Runs this command again, in a new terminal in the chat's folder")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let command = command.clone();
                            this.wb
                                .update(cx, |wb, cx| wb.run_call_again(command, window, cx))
                                .ok();
                        })),
                );
        }
        let id = call.key.element("call-scroll");
        // The handle `with_scrollbar` keeps under this id.
        let scroll = window
            .use_keyed_state(id.clone(), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        div()
            .w_full()
            .min_w_0()
            .corners_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_xs()
            .font_family(theme.mono_font_family.clone())
            .child(
                div()
                    .id(call.key.element("call-wrap"))
                    // A box that fits leaves the wheel to the conversation.
                    .on_scroll(move |_, _, cx| {
                        if scroll.max_offset().y > px(0.) {
                            cx.stop_propagation();
                        }
                    })
                    .child(super::with_scrollbar(id, body, window, cx)),
            )
            .child(buttons)
            .into_any_element()
    }
}

fn chevron(open: bool) -> IconName {
    if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    }
}

fn group_line(
    calls: &[Call],
    first: Key,
    open: bool,
    theme: &Theme,
    cx: &mut Context<ChatLog>,
) -> AnyElement {
    let keys: Vec<Key> = calls.iter().map(|c| c.key.clone()).collect();
    let failed = calls.iter().filter(|c| c.ok == Some(false)).count();
    // Thinking that still goes on has no line of its own yet.
    let lines = calls.iter().map(|c| c.line.as_str());
    div()
        .flex()
        .child(
            div()
                .id(first.element("calls"))
                .flex()
                .items_center()
                .gap_2()
                .max_w_full()
                .py_0p5()
                .text_xs()
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|d| d.text_color(theme.foreground))
                .child(Icon::new(chevron(open)).with_size(Size::XSmall))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(summarize(lines.filter(|l| *l != "Thinking…"))),
                )
                .when(failed > 0, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_color(theme.danger)
                            .child(format!("{failed} failed")),
                    )
                })
                .on_click(cx.listener(move |this, _, _w, cx| {
                    if open {
                        this.opened.calls.retain(|k| !keys.contains(k));
                    }
                    Opened::toggle(&mut this.opened.groups, first.clone());
                    cx.notify();
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn an_open_call_stays_open_when_the_reply_ends() {
        let card = |id: &str| ToolCard::new(id.into(), "Bash", "Bash x".into(), "x".into(), 0);
        let (a, b, c, d) = (card("a"), card("b"), card("c"), card("d"));
        let mut o = Opened::default();
        o.calls.insert(Key::Live("b".into()));
        o.calls.insert(Key::Live("other".into()));
        o.stored(&[(&a, 7), (&b, 8)]);
        assert_eq!(o.details[&8].input, "x");
        assert!(o.calls.contains(&Key::Stored(8)) && !o.calls.contains(&Key::Stored(7)));
        assert!(o.calls.contains(&Key::Live("other".into())));
        assert!(o.groups.is_empty());
        o.groups.insert(Key::Live("d".into()));
        o.stored(&[(&c, 9), (&d, 10)]);
        assert!(o.groups.contains(&Key::Stored(9)));
    }
}
