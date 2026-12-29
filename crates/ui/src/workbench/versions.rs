//! The versions of a chat: editing a message or redoing a reply starts a new one and keeps the
//! old, with `‹ 2/3 ›` where they part. Also starting a new chat from any message.
use super::chat_log::ChatLog;
use super::{file_versions, Workbench};
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::BTreeMap;
use store::{Message, Role, Versions};

/// What the message log shows about the versions of the chat on screen, and its recorded files.
#[derive(Default, Hash)]
pub(super) struct ChatVersions {
    /// By the message it is shown under.
    switches: BTreeMap<i64, Vec<Switch>>,
    /// The first message of what was gone back from while nothing took its place.
    left_behind: Option<i64>,
    /// The first and last `FileVersion::after_message` of the chat.
    pub(super) files: Option<(i64, i64)>,
}

/// One `‹ 2/3 ›`.
#[derive(Debug, Clone, PartialEq, Hash)]
struct Switch {
    /// Which of `all` is shown.
    at: usize,
    /// The message each version starts with.
    all: Vec<i64>,
}

/// Where to show the switches: under the message of the user where versions part, or under the
/// reply. A version can also start with a note or a tool call, which may not be drawn.
fn place(messages: &[Message], versions: Vec<Versions>) -> BTreeMap<i64, Vec<Switch>> {
    let mut out: BTreeMap<i64, Vec<Switch>> = BTreeMap::new();
    for v in versions {
        let Some(from) = messages.iter().position(|m| m.id == v.at) else {
            continue;
        };
        let rest = &messages[from..];
        // A note about another account can stand before an edited message.
        let own = rest.iter().find(|m| m.role != Role::Note);
        let under = match own {
            Some(m) if m.role == Role::User => m.id,
            _ => {
                let turn = rest.iter().take_while(|m| m.role != Role::User);
                let reply = turn.filter(|m| m.role == Role::Assistant).last();
                let question = messages[..from].iter().rfind(|m| m.role == Role::User);
                reply.or(question).map_or(v.at, |m| m.id)
            }
        };
        let at = v.all.iter().position(|id| *id == v.at).unwrap_or(0);
        out.entry(under)
            .or_default()
            .push(Switch { at, all: v.all });
    }
    out
}

/// The name for a chat started from another one.
fn branch_title(title: &str) -> String {
    const MARK: &str = " (branch)";
    format!("{}{MARK}", title.trim_end_matches(MARK))
}

impl Workbench {
    /// Reads which versions the chat on screen has.
    pub(super) fn read_versions(&mut self) {
        let Some(chat) = self.current else {
            self.versions = ChatVersions::default();
            return;
        };
        let all = self.db.versions(chat).unwrap_or_default();
        self.versions.switches = place(&self.messages, all);
        let left = self.db.left_behind(chat).unwrap_or_default();
        self.versions.left_behind = left.last().copied();
    }

    /// Shows the version of the chat that starts with message `id`.
    pub(super) fn show_version(&mut self, id: i64, cx: &mut Context<Self>) {
        let (Some(chat), None) = (self.current, self.run_here()) else {
            return;
        };
        cx.notify();
        if self.editing.is_some() {
            self.notice = "Send or cancel the message you are editing first.".into();
            return;
        }
        if let Err(e) = self.db.show_version(chat, id) {
            self.notice = format!("Could not show that version: {e}");
            return;
        }
        // They were about the reply that is not shown any more.
        self.approvals.remove(&chat);
        self.grants.remove(&chat);
        self.notice.clear();
        self.reload_messages();
    }

    /// What the versions before and after the one shown under message `id` start with.
    pub(super) fn versions_beside(&self, id: i64) -> (Option<i64>, Option<i64>) {
        let switch = self.versions.switches.get(&id).and_then(|s| s.first());
        switch.map_or((None, None), |s| {
            let back = s.at.checked_sub(1).map(|i| s.all[i]);
            (back, s.all.get(s.at + 1).copied())
        })
    }

    /// Shows the version before or after the one under message `id`. Gives the message the
    /// switch is under now.
    pub(super) fn other_version(
        &mut self,
        id: i64,
        back: bool,
        cx: &mut Context<Self>,
    ) -> Option<i64> {
        let (earlier, later) = self.versions_beside(id);
        let to = if back { earlier } else { later }?;
        self.show_version(to, cx);
        let shown = |s: &Switch| s.all.get(s.at) == Some(&to);
        let mut switches = self.versions.switches.iter();
        let under = switches.find(|(_, all)| all.iter().any(shown));
        under.map(|(id, _)| *id)
    }

    /// Whether files can go back to how they were around this message.
    pub(super) fn can_put_back(&self, m: &Message) -> bool {
        let reply = m.role == Role::Assistant;
        let known = |(_, last): (i64, i64)| reply || last >= m.id;
        self.run_here().is_none()
            && self.shown_parent().is_none()
            && self.versions.files.is_some_and(known)
    }

    /// Opens a new chat with everything up to this message. For one of the user's it goes up to
    /// before it, and the message is in the message box, ready to be changed.
    pub(super) fn branch_from(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.current else {
            return;
        };
        let Some(at) = self.messages.iter().position(|m| m.id == id) else {
            return;
        };
        let m = &self.messages[at];
        let mine = (m.role == Role::User).then(|| super::chat::split_attachments(&m.content));
        let last = match mine {
            Some(_) => at.checked_sub(1).map(|i| self.messages[i].id),
            None => Some(id),
        };
        let title = branch_title(&self.chat_title(chat));
        let new = match self.db.branch_chat(chat, last, &title) {
            Ok(new) => new.id,
            Err(e) => {
                self.notice = format!("Could not start a new chat from here: {e}");
                cx.notify();
                return;
            }
        };
        self.set_mode(Some(new), self.mode_of(Some(chat)), cx);
        if let Some(options) = self.chat_options.get(&Some(chat)).cloned() {
            self.chat_options.insert(Some(new), options);
        }
        self.refresh_chats(cx);
        self.show_chat_tab(Some(new), window, cx);
        if let Some((text, files)) = mine {
            self.attachments = files;
            self.chat_input
                .update(cx, |s, cx| s.set_value(text, window, cx));
        }
        self.chat_input.update(cx, |s, cx| s.focus(window, cx));
    }
}

/// The buttons of a message for going back to it.
pub(super) fn buttons(
    m: &Message,
    idle: bool,
    wb: &WeakEntity<Workbench>,
    cx: &mut Context<ChatLog>,
) -> Vec<AnyElement> {
    let Some(this) = wb.upgrade() else {
        return Vec::new();
    };
    let wb = this.read(cx);
    if wb.shown_parent().is_some() {
        return Vec::new();
    }
    let (id, reply) = (m.id, m.role == Role::Assistant);
    let mut out = Vec::new();
    if idle && wb.can_put_back(m) {
        let tip = if reply {
            "Put files back to how they were after this reply"
        } else {
            "Put files back to how they were before this message"
        };
        out.push(
            icon_button(("files-back", id as usize), IconName::RotateCcw, tip)
                .xsmall()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.wb
                        .update(cx, |wb, cx| wb.ask_put_back(id, window, cx))
                        .ok();
                }))
                .into_any_element(),
        );
    }
    let tip = if reply {
        "New chat from here"
    } else {
        "New chat from before this message"
    };
    if reply {
        out.push(super::second_opinion::button(id, cx));
    }
    out.push(
        icon_button(("branch", id as usize), IconName::GitBranch, tip)
            .xsmall()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.wb
                    .update(cx, |wb, cx| wb.branch_from(id, window, cx))
                    .ok();
            }))
            .into_any_element(),
    );
    out
}

/// `row` with the switches that belong under message `m`, and Undo under a note about files.
pub(super) fn with_versions(
    row: AnyElement,
    m: &Message,
    idle: bool,
    wb: &WeakEntity<Workbench>,
    cx: &mut Context<ChatLog>,
) -> AnyElement {
    let Some(this) = wb.upgrade() else {
        return row;
    };
    let switches = this.read(cx).versions.switches.get(&m.id).cloned();
    let undo = idle && file_versions::is_note(m);
    if switches.is_none() && !undo {
        return row;
    }
    let theme = cx.theme().clone();
    let mut line = div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(theme.muted_foreground);
    line = match m.role {
        Role::User => line.justify_end(),
        Role::Note => line.justify_center(),
        // Below the text, which starts beside the avatar.
        _ => line.pl(px(36.)),
    };
    for (n, s) in switches.into_iter().flatten().enumerate() {
        let step = |name: &'static str, icon, tip, to: Option<i64>, cx: &mut Context<ChatLog>| {
            let button = icon_button((name, m.id as usize * 8 + n), icon, tip).xsmall();
            match to.filter(|_| idle) {
                Some(to) => button.on_click(cx.listener(move |this, _, _, cx| {
                    this.wb.update(cx, |wb, cx| wb.show_version(to, cx)).ok();
                })),
                None => button.disabled(true),
            }
        };
        let back = s.at.checked_sub(1).map(|i| s.all[i]);
        let on = s.all.get(s.at + 1).copied();
        line = line.child(
            div()
                .flex()
                .items_center()
                .child(step(
                    "version-back",
                    IconName::ChevronLeft,
                    "Earlier version",
                    back,
                    cx,
                ))
                .child(format!("{}/{}", s.at + 1, s.all.len()))
                .child(step(
                    "version-on",
                    IconName::ChevronRight,
                    "Later version",
                    on,
                    cx,
                )),
        );
    }
    if undo {
        let id = m.id;
        line = line.child(
            Button::new(("files-undo", id as usize))
                .xsmall()
                .ghost()
                .label("Undo")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.wb
                        .update(cx, |wb, cx| wb.ask_put_back(id, window, cx))
                        .ok();
                })),
        );
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(row)
        .child(line)
        .into_any_element()
}

/// Below the chat, when it was gone back in and nothing was sent yet (a redone reply that was
/// stopped before it began, for example).
pub(super) fn left_behind(
    idle: bool,
    wb: &WeakEntity<Workbench>,
    cx: &mut Context<ChatLog>,
) -> Option<AnyElement> {
    let id = wb.upgrade()?.read(cx).versions.left_behind?;
    if !idle {
        return None;
    }
    let theme = cx.theme().clone();
    Some(
        div()
            .flex()
            .justify_center()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child("What came after this is kept.")
            .child(
                Button::new("left-behind")
                    .xsmall()
                    .ghost()
                    .label("Show it")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.wb.update(cx, |wb, cx| wb.show_version(id, cx)).ok();
                    })),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(rows: &[(i64, Role)]) -> Vec<Message> {
        let message = |(id, role): &(i64, Role)| Message {
            id: *id,
            chat_id: 1,
            role: *role,
            content: String::new(),
            account_id: None,
            account_name: None,
            detail: false,
            answer_at: 0,
            created_at: 0,
            bookmarked: false,
            cost: None,
        };
        rows.iter().map(message).collect()
    }

    fn at(messages: &[Message], id: i64) -> Vec<i64> {
        let versions = vec![Versions {
            at: id,
            all: vec![id - 1, id],
        }];
        let placed = place(messages, versions);
        assert!(placed.values().flatten().all(|s| s.at == 1));
        placed.into_keys().collect()
    }

    #[core::prelude::v1::test]
    fn versions_are_shown_under_what_they_are_versions_of() {
        use Role::*;
        let m = chat(&[
            (1, User),
            (10, Tool),
            (11, Assistant),
            (12, Note),
            (13, User),
            (14, Note),
            (15, Tool),
        ]);
        assert_eq!(at(&m, 1), [1], "an edited message");
        assert_eq!(at(&m, 10), [11], "a reply that starts with a tool call");
        assert_eq!(at(&m, 12), [13], "a message with a note before it");
        assert_eq!(at(&m, 14), [13], "a reply without text: under its question");
        assert!(at(&m, 99).is_empty());
    }

    #[core::prelude::v1::test]
    fn a_branch_of_a_branch_is_named_once() {
        assert_eq!(branch_title("Tea"), "Tea (branch)");
        assert_eq!(branch_title("Tea (branch)"), "Tea (branch)");
    }
}
