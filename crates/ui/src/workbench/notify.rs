//! System notifications for chats that finish, fail or wait for the user while Sennit is not the
//! window in front.
use super::Workbench;
use gpui_kit::*;

/// What just happened in a chat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum News {
    /// A reply is over.
    Replied,
    Failed,
    /// The agent stopped in the middle of its reply to ask something.
    Asks,
    /// The same, but it wants more than a yes or no.
    Question,
}

/// The line under the chat's name, or `None` when there is nothing to come back for. `asking`:
/// refused calls wait for an answer. `goes_on`: the next message is already being worked on.
fn status(news: News, asking: bool, goes_on: bool) -> Option<&'static str> {
    match news {
        News::Asks => Some("Waits for your OK"),
        News::Question => Some("Has a question for you"),
        News::Failed => Some("The reply failed"),
        News::Replied if asking => Some("Waits for your OK"),
        News::Replied if goes_on => None,
        News::Replied => Some("The reply is ready"),
    }
}

/// Names the notification, so that a click on it leads back to its chat.
fn tag(chat_id: i64) -> String {
    format!("chat-{chat_id}")
}

fn chat_of(tag: &str) -> Option<i64> {
    tag.strip_prefix("chat-")?.parse().ok()
}

impl Workbench {
    /// Tells the user about a chat, if they are looking at something else.
    pub(super) fn notify_away(
        &mut self,
        chat_id: i64,
        news: News,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The assistant's bubble is on screen whatever window is in front.
        let in_bubble = self.assistant.shown() && self.assistant.chat == Some(chat_id);
        if window.is_window_active() || in_bubble || !self.settings.bool("notify_replies") {
            return;
        }
        let run = self.runs.get(&chat_id);
        let goes_on = run.is_some_and(|r| !r.waiting || !r.steered.is_empty());
        let asking = self.approvals.contains_key(&chat_id);
        let Some(status) = status(news, asking, goes_on) else {
            return;
        };
        // The name is the title because that is plain text everywhere; Linux reads markup in the
        // body. What the reply says stays out: notifications also show on a locked screen.
        cx.show_system_notification(SystemNotification {
            tag: tag(chat_id).into(),
            title: self.chat_title(chat_id).into(),
            body: status.into(),
            actions: Vec::new(),
        });
        if self.settings.bool("notify_sound") {
            window.play_system_bell();
        }
    }

    /// A click on a notification brings the window forward with that chat.
    pub(super) fn open_from_notifications(&self, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let handle = window.window_handle();
        cx.on_system_notification_response(move |clicked, cx| {
            handle
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    let Some(id) = chat_of(&clicked.tag) else {
                        return;
                    };
                    me.update(cx, |this, cx| {
                        // It may be deleted by now.
                        let chats = this.db.list_chats().unwrap_or_default();
                        if chats.iter().any(|c| c.id == id) {
                            this.select_chat(id, window, cx);
                        }
                    })
                    .ok();
                })
                .ok();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn says_what_the_user_should_come_back_for() {
        assert_eq!(
            status(News::Replied, false, false),
            Some("The reply is ready")
        );
        assert_eq!(status(News::Failed, false, false), Some("The reply failed"));
        // Refused calls are asked about after the reply.
        assert_eq!(
            status(News::Replied, true, false),
            Some("Waits for your OK")
        );
        // The CLI still runs then, but it does nothing until there is an answer.
        assert_eq!(status(News::Asks, false, true), Some("Waits for your OK"));
    }

    #[core::prelude::v1::test]
    fn is_quiet_while_queued_messages_are_answered() {
        assert_eq!(status(News::Replied, false, true), None);
    }

    #[core::prelude::v1::test]
    fn a_click_leads_back_to_the_chat() {
        assert_eq!(chat_of(&tag(42)), Some(42));
        assert_eq!(chat_of("something-else"), None);
    }
}
