//! Ask, Plan and Edit: what a chat may do. A plan is an ordinary reply that ends with one; it can
//! be carried out as it is, or changed in the message box first.
use super::palette::Pick;
use super::Workbench;
use agents::Mode;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::HashMap;
use store::Db;

actions!(chat_mode, [PickMode]);

/// The mode of each chat that is not in Edit; `None` is the new chat nothing was sent in yet.
pub(crate) type PerChat = HashMap<Option<i64>, Mode>;

const RUN: &str = "Carry out the plan above.";
const RUN_CHANGED: &str = "Carry out this plan. I may have changed it since you wrote it:";

pub(crate) fn load(db: &Db) -> PerChat {
    let stored = db.chat_modes().unwrap_or_default().into_iter();
    stored
        .filter_map(|(id, mode)| Some((Some(id), Mode::from_id(&mode)?)))
        .collect()
}

fn name(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "Ask",
        Mode::Plan => "Plan",
        Mode::Edit => "Edit",
    }
}

fn about(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "Ask: only reads and answers",
        Mode::Plan => "Plan: writes a plan first, changes nothing",
        Mode::Edit => "Edit: changes files and runs commands",
    }
}

fn icon(mode: Mode) -> IconName {
    match mode {
        Mode::Ask => IconName::MessageCircleQuestionMark,
        Mode::Plan => IconName::ListChecks,
        Mode::Edit => IconName::Pencil,
    }
}

/// The plan at the end of a reply: what follows its last heading "Plan".
pub(super) fn plan_of(reply: &str) -> Option<&str> {
    let (mut fence, mut at, mut plan) = (None, 0, None);
    for line in reply.split_inclusive('\n') {
        at += line.len();
        let text = line.trim();
        let mark = ["```", "~~~"].into_iter().find(|m| text.starts_with(m));
        match (fence, mark) {
            (None, Some(_)) => fence = mark,
            (Some(open), Some(m)) if open == m => fence = None,
            _ => {}
        }
        let heading = text.trim_start_matches('#');
        let word = heading.trim_matches([' ', '*', ':']);
        if fence.is_none() && heading.len() < text.len() && word.eq_ignore_ascii_case("plan") {
            plan = Some(at);
        }
    }
    let plan = reply[plan?..].trim();
    (!plan.is_empty()).then_some(plan)
}

/// The message that has a plan carried out that was in the message box.
fn run_changed(plan: &str) -> String {
    format!("{RUN_CHANGED}\n\n{plan}")
}

impl Workbench {
    pub(crate) fn mode_of(&self, chat: Option<i64>) -> Mode {
        let usual = || match chat {
            Some(_) => Mode::Edit,
            None => Mode::from_id(&self.settings.text("new_chat_mode")).unwrap_or_default(),
        };
        self.chat_modes.get(&chat).copied().unwrap_or_else(usual)
    }

    pub(crate) fn set_mode(&mut self, chat: Option<i64>, mode: Mode, cx: &mut Context<Self>) {
        self.chat_modes.insert(chat, mode);
        if let Some(id) = chat {
            let stored = mode.only_reads().then(|| mode.id());
            let _ = self.db.set_chat_mode(id, stored);
        }
        cx.notify();
    }

    /// The new chat became chat `id`.
    pub(crate) fn keep_new_chat_mode(&mut self, id: i64, cx: &mut Context<Self>) {
        let mode = self.mode_of(None);
        self.chat_modes.remove(&None);
        self.set_mode(Some(id), mode, cx);
    }

    /// The button with the mode of the chat on screen.
    pub(super) fn mode_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.mode_of(self.current);
        let color = match now {
            Mode::Edit => cx.theme().muted_foreground,
            _ => cx.theme().primary,
        };
        let me = cx.entity().downgrade();
        Button::new("mode-picker")
            .small()
            .ghost()
            .icon(Icon::new(icon(now)).text_color(color))
            .label(name(now))
            .dropdown_caret(true)
            .tooltip("What the agent may do in this chat")
            .dropdown_menu(move |mut menu, _, _| {
                for mode in Mode::ALL {
                    let me = me.clone();
                    let item = PopupMenuItem::new(about(mode)).checked(mode == now);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        me.update(cx, |this, cx| this.set_mode(this.current, mode, cx))
                            .ok();
                    }));
                }
                menu
            })
    }

    fn mode_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.mode_of(self.current);
        let rows = Mode::ALL.map(|mode| {
            Pick::new(icon(mode), about(mode), move |this, _, cx| {
                this.set_mode(this.current, mode, cx)
            })
            .checked(mode == now)
        });
        self.open_picks("What the agent may do…", rows.into(), window, cx);
    }

    /// The plan the chat on screen ends with, if it waits to be carried out.
    pub(super) fn waiting_plan(&self) -> Option<&str> {
        if self.mode_of(self.current) != Mode::Plan || self.planning {
            return None;
        }
        let last = super::chat_keys::redoable(&self.messages)?;
        let reply = self.messages.iter().find(|m| m.id == last)?;
        if super::chat::was_stopped(&reply.content) {
            return None;
        }
        plan_of(&reply.content)
    }

    pub(super) fn run_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting_plan().is_none() || self.run_here().is_some() {
            return;
        }
        let chat = self.current;
        self.set_mode(chat, Mode::Edit, cx);
        if !self.dispatch(chat, RUN.into(), &[], window, cx) {
            self.set_mode(chat, Mode::Plan, cx);
        }
    }

    /// Puts the plan in the message box; sending it from there carries it out.
    pub(super) fn edit_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.waiting_plan().map(str::to_owned) else {
            return;
        };
        if self.run_here().is_some() || self.draft_in_the_way(cx) {
            return;
        }
        self.planning = true;
        self.chat_input.update(cx, |s, cx| {
            s.set_value(plan, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// The message to send for what is in the message box. A plan switches the chat to Edit;
    /// `plan_not_sent` takes that back.
    pub(super) fn take_plan(&mut self, text: String, cx: &mut Context<Self>) -> (String, bool) {
        if !std::mem::take(&mut self.planning) {
            return (text, false);
        }
        self.set_mode(self.current, Mode::Edit, cx);
        (run_changed(&text), true)
    }

    pub(super) fn plan_not_sent(&mut self, cx: &mut Context<Self>) {
        self.planning = true;
        self.set_mode(self.current, Mode::Plan, cx);
    }
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &PickMode, w, cx| this.mode_menu(w, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn finds_the_plan_at_the_end_of_a_reply() {
        let reply = "I looked at it.\n\n## Plan\n\n1. Change `a.rs`.\n2. Run the tests.\n";
        let plan = "1. Change `a.rs`.\n2. Run the tests.";
        assert_eq!(plan_of(reply), Some(plan));
        assert_eq!(plan_of("### **Plan:**\r\n1. x"), Some("1. x"));
        // The last one counts, with its own smaller headings.
        let two = "# Plan\nold\n# Plan\n1. new\n### Check\n- run it";
        assert_eq!(plan_of(two), Some("1. new\n### Check\n- run it"));
    }

    #[core::prelude::v1::test]
    fn a_reply_without_a_plan_has_none() {
        for reply in [
            "",
            "Which database do you use?",
            "Plan\n1. x",
            "## Plan\n\n",
            "## Planning ahead\nno",
            "```md\n## Plan\n1. x\n```",
        ] {
            assert_eq!(plan_of(reply), None, "{reply:?}");
        }
    }
}
