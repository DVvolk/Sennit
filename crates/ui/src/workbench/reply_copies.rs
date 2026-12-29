//! Copies of replies that are still being written, so a crash does not lose them. A reply gets
//! into the history when it ends or the app closes; until then a copy of it lies with those of
//! unsaved edits (`crate::recovery`), and the next start puts what is left there in its chat.
use super::chat::{tool_lines, CLOSED};
use super::Workbench;
use crate::bridge;
use gpui_kit::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use store::{Role, ToolDetail};

/// What a running reply had written when it was last copied.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReplyCopy {
    chat: i64,
    account: i64,
    /// The last message stored in the chat by then: the question.
    after: i64,
    text: String,
    /// Where in it the answer starts (`Message::answer_at`).
    answer_at: usize,
    /// The tool calls as the history shows them. Their output is not copied.
    tools: Vec<String>,
    /// The CLI's session, if it can be resumed, and the folder it belongs to.
    session: Option<String>,
    cwd: String,
}

/// Tells whether a copy is up to date: the reply, its question, text, calls and session.
type Mark = (Instant, i64, usize, usize, usize, bool);

/// The copies on disk by key; `None` for one from an app that is gone, already dealt with.
#[derive(Default)]
pub(crate) struct ReplyCopies {
    kept: HashMap<String, Option<Mark>>,
    busy: bool,
}

fn key(chat: i64) -> String {
    format!("reply-{chat}")
}

impl ReplyCopy {
    fn to_json(&self) -> String {
        json!({
            "chat": self.chat,
            "account": self.account,
            "after": self.after,
            "reply": self.text,
            "answer_at": self.answer_at,
            "tools": self.tools,
            "session": self.session,
            "cwd": self.cwd,
        })
        .to_string()
    }

    /// `None` if `text` is something else, such as the copy of a file.
    pub(crate) fn from_json(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let tools = v["tools"].as_array()?.iter();
        Some(Self {
            chat: v["chat"].as_i64()?,
            account: v["account"].as_i64()?,
            after: v["after"].as_i64()?,
            text: v["reply"].as_str()?.into(),
            // Missing in a copy by an older app.
            answer_at: v["answer_at"].as_u64().unwrap_or(0) as usize,
            tools: tools.filter_map(|t| Some(t.as_str()?.into())).collect(),
            session: v["session"].as_str().map(Into::into),
            cwd: v["cwd"].as_str()?.into(),
        })
    }

    /// Puts the reply in its chat, unless it got there before the app was gone. Returns whether
    /// it did.
    fn restore(&self, db: &store::Db) -> store::Result<bool> {
        let exists = db.chat_title(self.chat)?.is_some();
        let done = db
            .messages(self.chat)?
            .iter()
            .any(|m| m.id > self.after && matches!(m.role, Role::User | Role::Assistant));
        if !exists || done {
            return Ok(false);
        }
        let calls: Vec<(String, Option<ToolDetail>)> =
            self.tools.iter().map(|t| (t.clone(), None)).collect();
        db.add_tool_messages(self.chat, &calls)?;
        let accounts = db.list_accounts()?;
        let account = accounts.iter().find(|a| a.id == self.account);
        if let Some((a, sid)) = account.zip(self.session.as_ref()) {
            db.set_session(self.chat, a.id, sid, &self.cwd)?;
        }
        // As for a reply the app was closed on (`Workbench::cut_off`).
        if self.session.is_some() || !self.text.trim().is_empty() {
            let content = format!("{}{CLOSED}", self.text);
            db.add_reply(self.chat, &content, self.answer_at, None, account)?;
        }
        Ok(true)
    }
}

impl Workbench {
    /// Once a second: copies what the running replies wrote since the last time, and deletes
    /// the copies of those that ended.
    pub(crate) fn keep_replies(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.recovery.store() else {
            return;
        };
        if self.reply_copies.busy {
            return;
        }
        let keep_details = self.settings.bool("keep_tool_output");
        let mut wanted = HashSet::new();
        let mut changed = Vec::new();
        for (&chat, run) in &self.runs {
            // Once a reply is stored, a run may still wait for work in the background.
            if run.waiting || !run.began() {
                continue;
            }
            let Ok(after) = self.db.last_message_id(chat) else {
                continue;
            };
            wanted.insert(key(chat));
            let ended = run.tools.iter().filter(|t| t.ok.is_some()).count();
            let mark = (
                run.started,
                after,
                run.buf.len(),
                run.tools.len(),
                ended,
                run.session_id.is_some(),
            );
            if self.reply_copies.kept.get(&key(chat)) == Some(&Some(mark)) {
                continue;
            }
            let lines = tool_lines(&run.tools, &run.never_ran(), keep_details);
            changed.push(ReplyCopy {
                chat,
                account: run.account.id,
                after,
                text: run.buf.clone(),
                answer_at: super::tool_card::answer_at(&run.buf, &run.tools),
                tools: lines.into_iter().map(|(_, line)| line).collect(),
                session: run.session_id.clone(),
                cwd: run.cwd.to_string_lossy().into_owned(),
            });
            self.reply_copies.kept.insert(key(chat), Some(mark));
        }
        let kept = self.reply_copies.kept.keys();
        let gone: HashSet<String> = kept.filter(|k| !wanted.contains(*k)).cloned().collect();
        if changed.is_empty() && gone.is_empty() {
            return;
        }
        self.reply_copies.kept.retain(|k, _| wanted.contains(k));
        self.reply_copies.busy = true;
        cx.spawn(async move |this, cx| {
            let _ = bridge::run(async move {
                tokio::task::spawn_blocking(move || {
                    if let Ok(mut s) = store.lock() {
                        let texts = changed.iter().map(|c| (key(c.chat), c.to_json()));
                        s.sync_texts(texts, &gone);
                    }
                })
                .await
            })
            .await;
            this.update(cx, |this, _| this.reply_copies.busy = false)
                .ok();
        })
        .detach();
    }

    /// Puts the replies of an app that is gone in their chats.
    pub(super) fn restore_replies(&mut self, copies: Vec<ReplyCopy>, cx: &mut Context<Self>) {
        let mut back = Vec::new();
        for c in &copies {
            match c.restore(&self.db) {
                Ok(true) => back.push(c.chat),
                Ok(false) => {}
                Err(e) => {
                    // The copy stays for the next start.
                    self.chat_notice(c.chat, format!("Could not bring back a reply: {e}"));
                    continue;
                }
            }
            // Deleted with the next ones that are not needed any more.
            self.reply_copies.kept.insert(key(c.chat), None);
        }
        if back.is_empty() {
            return;
        }
        if self.current.is_some_and(|id| back.contains(&id)) {
            self.reload_messages();
        }
        for id in back {
            if self.current != Some(id) {
                self.unread.insert(id);
            }
        }
        self.refresh_chats(cx);
    }

    /// The keys of all copies of replies, which the history has now.
    pub(super) fn reply_copy_keys(&mut self) -> Vec<String> {
        self.reply_copies.kept.drain().map(|(k, _)| k).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{Db, Provider};

    fn setup() -> (Db, ReplyCopy) {
        let db = Db::open_in_memory().unwrap();
        let account = db.add_account("Work", Provider::Claude, "/a").unwrap();
        let chat = db.create_chat("Tea").unwrap().id;
        let q = db.add_message(chat, Role::User, "how?", None).unwrap();
        let copy = ReplyCopy {
            chat,
            account: account.id,
            after: q.id,
            text: "First boil".into(),
            answer_at: 6,
            tools: vec!["Read tea.md".into()],
            session: Some("s1".into()),
            cwd: "/w".into(),
        };
        (db, copy)
    }

    #[core::prelude::v1::test]
    fn a_reply_cut_off_by_a_crash_comes_back_once() {
        let (db, copy) = setup();
        let copy = ReplyCopy::from_json(&copy.to_json()).unwrap();
        assert!(copy.restore(&db).unwrap());
        // A second time, as after a crash right then.
        assert!(!copy.restore(&db).unwrap());
        let all = db.messages(copy.chat).unwrap();
        let texts: Vec<&str> = all.iter().map(|m| m.content.as_str()).collect();
        let reply = format!("First boil{CLOSED}");
        assert_eq!(texts, ["how?", "Read tea.md", &reply]);
        assert_eq!(all[2].account_id, Some(copy.account));
        assert_eq!(all[2].answer_at, 6);
        // The next message goes on in the CLI's session.
        let session = db.get_session(copy.chat, copy.account, "/w").unwrap();
        assert_eq!(session.as_deref(), Some("s1"));
    }

    #[core::prelude::v1::test]
    fn a_reply_that_was_stored_after_all_is_not_doubled() {
        let (db, copy) = setup();
        db.add_message(copy.chat, Role::Assistant, "First boil water.", None)
            .unwrap();
        assert!(!copy.restore(&db).unwrap());
        assert_eq!(db.messages(copy.chat).unwrap().len(), 2);
    }

    #[core::prelude::v1::test]
    fn deleted_chats_and_removed_accounts_are_no_problem() {
        let (db, copy) = setup();
        db.remove_account(copy.account).unwrap();
        assert!(copy.restore(&db).unwrap());
        let (db, copy) = setup();
        db.delete_chat(copy.chat).unwrap();
        assert!(!copy.restore(&db).unwrap());
    }

    #[core::prelude::v1::test]
    fn copies_of_files_are_not_replies() {
        assert_eq!(ReplyCopy::from_json(r#"{"path":"/a","text":"x"}"#), None);
        assert_eq!(ReplyCopy::from_json("half a fi"), None);
    }
}
