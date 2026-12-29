//! A second opinion: another account judges a reply. It gets a chat of its own inside the chat
//! the reply is in, so the main chat and its session stay as they are. It only reads.
use super::chat::was_cut_off;
use super::chat_log::ChatLog;
use super::palette::Pick;
use super::reply_acts::quoted;
use super::{Status, Workbench};
use crate::widgets::{dot, icon_button};
use agents::Mode;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use store::{Message, Role};

actions!(second_opinion, [SecondOpinion]);

/// The first message of such a chat, which is also how one is told from a subagent's.
const ASK: &str = "Give me a second opinion on the last reply.";
/// Goes to the agent with it.
const HOW: &str = "The assistant's messages above were written by another assistant, not by you. \
    Judge its last reply on its own merits, and do not go on with the work. Check what it claims \
    against the files here where you can; do not change anything. Begin with your verdict in one \
    or two sentences: do you agree? Then name what is wrong, risky or missing, the most important \
    first, and what you would do instead. Say so plainly if there is nothing to add, and say what \
    you could not check.";

/// The prompt for a turn: with how to judge, if it asks for a second opinion.
pub(super) fn how_to_judge(text: String) -> String {
    if text == ASK {
        format!("{text}\n\n{HOW}")
    } else {
        text
    }
}

fn is_opinion(messages: &[Message]) -> bool {
    let first = messages.iter().find(|m| m.role == Role::User);
    first.is_some_and(|m| m.content == ASK)
}

/// The opinion itself, without what was said while looking into it, and whose it is. None if it
/// was not finished.
fn opinion(messages: &[Message]) -> Option<(&str, &str)> {
    let reply = messages.iter().rfind(|m| m.role == Role::Assistant)?;
    if was_cut_off(&reply.content) {
        return None;
    }
    let answer = reply
        .content
        .get(reply.answer_at..)
        .unwrap_or(&reply.content)
        .trim();
    let answer = if answer.is_empty() {
        reply.content.trim()
    } else {
        answer
    };
    let from = reply.account_name.as_deref().unwrap_or("another account");
    (!answer.is_empty()).then_some((from, answer))
}

/// What the main chat's agent is told.
fn passed_on(from: &str, opinion: &str) -> String {
    let quote = quoted(opinion);
    format!(
        "I asked “{from}” for a second opinion on your reply. What do you make of it?\n\n{quote}"
    )
}

/// The button of a reply.
pub(super) fn button(id: i64, cx: &mut Context<ChatLog>) -> AnyElement {
    icon_button(
        ("second-opinion", id as usize),
        IconName::Users,
        "Second opinion from another account…",
    )
    .xsmall()
    .on_click(cx.listener(move |this, _, window, cx| {
        this.wb
            .update(cx, |wb, cx| wb.ask_second_opinion(id, window, cx))
            .ok();
    }))
    .into_any_element()
}

impl Workbench {
    /// Lists the accounts that can judge reply `id`. Picking one asks it.
    pub(super) fn ask_second_opinion(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(reply) = self.messages.iter().find(|m| m.id == id) else {
            return;
        };
        let by = reply.account_id;
        let ready = self.accounts.iter().filter(|r| r.status == Status::Ready);
        let rows: Vec<Pick> = ready
            .filter(|r| Some(r.account.id) != by)
            .map(|r| {
                let account = r.account.id;
                let kind = r.account.provider.label();
                let label = format!("{} ({kind})", r.account.name);
                Pick::new(IconName::User, label, move |this, w, cx| {
                    this.start_opinion(id, account, w, cx)
                })
            })
            .collect();
        if rows.is_empty() {
            self.info_notice = "A second opinion needs another account that is signed in.".into();
            cx.notify();
            return;
        }
        self.open_picks("Second opinion from…", rows, window, cx);
    }

    fn start_opinion(
        &mut self,
        reply: i64,
        account: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.current.filter(|_| self.shown_parent().is_none()) else {
            return;
        };
        // The list may have been open for a while.
        let Some(at) = self.messages.iter().position(|m| m.id == reply) else {
            return;
        };
        let row = self.accounts.iter().find(|r| r.account.id == account);
        let Some(row) = row.filter(|r| r.status == Status::Ready) else {
            return;
        };
        let account = row.account.clone();
        if self.mounting {
            self.info_notice = "Wait until the folder on the server is connected.".into();
            cx.notify();
            return;
        }
        let prior = self.messages[..=at].to_vec();
        let title = format!("Second opinion: {}", account.name);
        let new = match self.db.create_sub_chat(chat, &title) {
            Ok(new) => new.id,
            Err(e) => {
                self.notice = format!("Could not create chat: {e}");
                cx.notify();
                return;
            }
        };
        let _ = self.db.set_chat_account(new, account.id);
        // It looks at the same files: those of the attempt or project the main chat works in.
        let attempt = self.attempt_dir_for(chat);
        let folder = attempt.map(|d| d.to_string_lossy().into_owned());
        if let Some(folder) = folder.or_else(|| self.db.chat_folder(chat).ok().flatten()) {
            let _ = self.db.set_chat_folder(new, &folder);
        }
        self.set_mode(Some(new), Mode::Ask, cx);
        self.open_groups.insert(chat);
        if let Err(e) = self.db.add_message(new, Role::User, ASK, None) {
            self.notice = format!("Could not save message: {e}");
            cx.notify();
            return;
        }
        self.refresh_chats(cx);
        // Also when the chat list is being searched, and the new chat is not in it.
        self.sub_parents.insert(new, chat);
        self.show_chat_tab(Some(new), window, cx);
        self.start_turn(new, ASK.into(), account, prior, window, cx);
    }

    fn opinion_on_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.messages.iter().rfind(|m| m.role == Role::Assistant);
        match last.map(|m| m.id).filter(|_| self.shown_parent().is_none()) {
            Some(id) => self.ask_second_opinion(id, window, cx),
            None => {
                self.info_notice = "There is no reply here to judge.".into();
                cx.notify();
            }
        }
    }

    /// Puts the opinion on screen in the message box of the main chat.
    fn pass_on_opinion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.shown_parent() else {
            return;
        };
        let Some((from, answer)) = opinion(&self.messages) else {
            return;
        };
        let text = passed_on(from, answer);
        self.select_chat(parent, window, cx);
        self.add_to_draft(&text, window, cx);
    }

    /// What the chat of a second opinion shows in place of the composer.
    pub(super) fn opinion_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let parent = self.shown_parent()?;
        if !is_opinion(&self.messages) {
            return None;
        }
        let working = self.run_here().is_some();
        let done = !working && opinion(&self.messages).is_some();
        let theme = cx.theme().clone();
        let color = if working {
            theme.primary
        } else {
            theme.muted_foreground
        };
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(dot(color))
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .truncate()
                    .child(format!("Second opinion for “{}”", self.chat_title(parent))),
            );
        if working {
            row = row.child(
                Button::new("opinion-stop")
                    .small()
                    .label("Stop")
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            );
        }
        if done {
            row = row.child(
                Button::new("opinion-use")
                    .small()
                    .primary()
                    .label("Use in main chat")
                    .tooltip("Puts it in the message box there. Nothing is sent yet.")
                    .on_click(cx.listener(|this, _, w, cx| this.pass_on_opinion(w, cx))),
            );
        }
        row = row.child(
            Button::new("opinion-main")
                .small()
                .label("Open main chat")
                .on_click(cx.listener(move |this, _, w, cx| this.select_chat(parent, w, cx))),
        );
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(theme.border)
                .children(self.approval_bar(cx))
                .child(row)
                .into_any_element(),
        )
    }
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &SecondOpinion, w, cx| this.opinion_on_last(w, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: Role, content: &str, answer_at: usize) -> Message {
        Message {
            id: 1,
            chat_id: 1,
            role,
            content: content.into(),
            account_id: None,
            account_name: (role == Role::Assistant).then(|| "Work".into()),
            detail: false,
            answer_at,
            created_at: 0,
            bookmarked: false,
            cost: None,
        }
    }

    #[core::prelude::v1::test]
    fn only_the_request_itself_is_told_how_to_judge() {
        assert!(how_to_judge(ASK.into()).ends_with(HOW));
        assert_eq!(how_to_judge("Go on.".into()), "Go on.");
    }

    #[core::prelude::v1::test]
    fn tells_an_opinion_from_a_subagent() {
        assert!(is_opinion(&[message(Role::User, ASK, 0)]));
        assert!(!is_opinion(&[message(Role::User, "Find the uses", 0)]));
        assert!(!is_opinion(&[]));
    }

    #[core::prelude::v1::test]
    fn passes_on_the_verdict_without_the_steps_before_it() {
        let steps = "Let me look.\n\n";
        let reply = format!("{steps}I agree.\n\nOne risk.");
        let chat = [
            message(Role::User, ASK, 0),
            message(Role::Assistant, &reply, steps.len()),
        ];
        assert_eq!(opinion(&chat), Some(("Work", "I agree.\n\nOne risk.")));
        assert_eq!(opinion(&chat[..1]), None);
        let stopped = message(Role::Assistant, "I agree\n\n[stopped]", 0);
        assert_eq!(opinion(&[stopped]), None);
        let text = passed_on("Work", "I agree.\n\nOne risk.");
        assert!(text.contains("“Work”"));
        assert!(text.ends_with("\n\n> I agree.\n>\n> One risk."));
    }
}
