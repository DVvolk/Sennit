//! What was written in a chat but not sent, kept in the database: with the chat it is for, or, in
//! a new chat, with the project. So it does not matter which tabs were open or come back.
use super::chat_tabs::ParkedChat;
use super::{Queued, Workbench};
use gpui_kit::*;
use serde_json::{json, Value};
use std::collections::HashSet;

/// The unsent part of one chat.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Draft {
    text: String,
    files: Vec<String>,
    /// Messages waiting for the running reply, with their files.
    queued: Vec<(String, Vec<String>)>,
    /// The sent message this one replaces.
    editing: Option<i64>,
    /// The text is a plan to carry out.
    planning: bool,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty() && self.queued.is_empty()
    }

    fn to_json(&self) -> String {
        json!({
            "text": self.text,
            "files": self.files,
            "queued": self.queued,
            "editing": self.editing,
            "planning": self.planning,
        })
        .to_string()
    }

    /// Anything missing or malformed is left out.
    fn from_json(text: &str) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        Self {
            text: v["text"].as_str().unwrap_or_default().to_owned(),
            files: serde_json::from_value(v["files"].clone()).unwrap_or_default(),
            queued: serde_json::from_value(v["queued"].clone()).unwrap_or_default(),
            editing: v["editing"].as_i64(),
            planning: v["planning"].as_bool().unwrap_or_default(),
        }
    }
}

/// Settings key of the draft in a project's new chat (`None`: without a folder).
fn new_chat_setting(project: Option<&str>) -> String {
    format!("draft:{}", project.unwrap_or_default())
}

impl Workbench {
    fn draft_of(&self, id: Option<i64>, cx: &App) -> Draft {
        let (text, files, editing, planning) = if id == self.current {
            let text = self.chat_input.read(cx).value().to_string();
            (text, self.attachments.clone(), self.editing, self.planning)
        } else {
            let parked = self.parked.get(&id);
            parked.map_or_else(Default::default, |p| {
                (p.text.clone(), p.files.clone(), p.editing, p.planning)
            })
        };
        // What was sent into a reply but not read yet goes back to the queue if the app is gone
        // before the agent gets to it.
        let run = id.and_then(|id| self.runs.get(&id));
        let steered = run.into_iter().flat_map(|r| &r.steered);
        let queued = self.queued.iter().filter(|q| Some(q.chat_id) == id);
        let queued = steered.chain(queued);
        Draft {
            text,
            files,
            queued: queued.map(|q| (q.text.clone(), q.files.clone())).collect(),
            editing,
            planning,
        }
    }

    fn stored_draft(&self, id: Option<i64>) -> Draft {
        let stored = match id {
            Some(id) => self.db.draft(id),
            None => self
                .db
                .get_setting(&new_chat_setting(self.project().as_deref())),
        };
        Draft::from_json(&stored.ok().flatten().unwrap_or_default())
    }

    fn store_draft(&self, id: Option<i64>, draft: &Draft) {
        let json = (!draft.is_empty()).then(|| draft.to_json());
        let _ = match id {
            Some(id) => self.db.set_draft(id, json.as_deref()),
            None => {
                let key = new_chat_setting(self.project().as_deref());
                self.db.set_setting(&key, &json.unwrap_or_default())
            }
        };
    }

    /// Whether the draft of chat `id` was read or written since the start. What is in memory
    /// counts from then on.
    pub(super) fn knows_draft(&self, id: Option<i64>) -> bool {
        self.drafts_saved.contains_key(&id) || !self.stored_draft(id).is_empty()
    }

    /// Stores the drafts that changed since the last time. Cheap enough for the 2 s tick.
    pub(super) fn save_drafts(&mut self, cx: &App) {
        let mut ids: HashSet<Option<i64>> = self.parked.keys().copied().collect();
        ids.insert(self.current);
        ids.extend(self.queued.iter().map(|q| Some(q.chat_id)));
        ids.extend(self.runs.keys().map(|id| Some(*id)));
        // Also those sent or cleared since.
        ids.extend(self.drafts_saved.keys());
        for id in ids {
            let draft = self.draft_of(id, cx);
            let same = match self.drafts_saved.get(&id) {
                Some(saved) => *saved == draft,
                None => draft.is_empty(),
            };
            if !same {
                self.store_draft(id, &draft);
                self.drafts_saved.insert(id, draft);
            }
        }
    }

    /// The composer of chat `id`, which is about to be shown: as it was left, or from the
    /// database the first time.
    pub(super) fn take_draft(&mut self, id: Option<i64>) -> ParkedChat {
        let parked = self.parked.remove(&id);
        let Some(chat_id) = id.filter(|_| !self.drafts_saved.contains_key(&id)) else {
            return parked.unwrap_or_default();
        };
        if let Some(parked) = parked {
            return parked;
        }
        let draft = self.stored_draft(id);
        self.drafts_saved.insert(id, draft.clone());
        let queued = draft.queued.into_iter();
        self.queued.extend(queued.map(|(text, files)| Queued {
            chat_id,
            text,
            files,
        }));
        ParkedChat {
            text: draft.text,
            files: draft.files,
            editing: draft.editing,
            planning: draft.planning,
            account: None,
        }
    }

    /// Puts back what was written in this project's new chat, at startup.
    pub(super) fn restore_new_chat_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let own = self.stored_draft(None);
        if !own.is_empty() && self.draft_of(None, cx).is_empty() {
            self.set_new_chat_draft(own, window, cx);
        }
    }

    /// After a switch from project `from`: a draft in the new chat comes along, unless this
    /// project has one of its own. Then each stays with its project.
    pub(super) fn switch_new_chat_draft(
        &mut self,
        from: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = self.stored_draft(None);
        if !own.is_empty() {
            self.set_new_chat_draft(own, window, cx);
            return;
        }
        let _ = self.db.set_setting(&new_chat_setting(from), "");
        self.drafts_saved.remove(&None);
        // Attachments are paths in the other folder.
        if self.current.is_none() {
            self.attachments.clear();
        } else if let Some(p) = self.parked.get_mut(&None) {
            p.files.clear();
        }
    }

    fn set_new_chat_draft(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.drafts_saved.insert(None, draft.clone());
        if self.current.is_none() {
            self.attachments = draft.files;
            self.chat_input
                .update(cx, |s, cx| s.set_value(draft.text, window, cx));
        } else {
            let parked = self.parked.entry(None).or_default();
            (parked.text, parked.files) = (draft.text, draft.files);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn round_trips() {
        let d = Draft {
            text: "two\nlines".into(),
            files: vec!["src/a.rs".into()],
            queued: vec![("next".into(), vec!["b.png".into()])],
            editing: Some(4),
            planning: true,
        };
        assert_eq!(Draft::from_json(&d.to_json()), d);
        for odd in ["", "not json", "[]", r#"{"files":3}"#] {
            assert_eq!(Draft::from_json(odd), Draft::default(), "{odd}");
        }
    }

    #[core::prelude::v1::test]
    fn only_what_could_be_sent_is_a_draft() {
        let text = |t: &str| Draft {
            text: t.into(),
            ..Default::default()
        };
        assert!(text(" \n").is_empty());
        assert!(!text("x").is_empty());
        let file = Draft {
            files: vec!["a".into()],
            ..Default::default()
        };
        assert!(!file.is_empty());
    }

    #[core::prelude::v1::test]
    fn each_project_has_its_own_new_chat() {
        assert_ne!(new_chat_setting(None), new_chat_setting(Some("/a")));
    }
}
