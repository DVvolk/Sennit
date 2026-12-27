//! The files an agent changed in its latest reply, kept in the database so that they are still
//! listed, and can be undone, after a restart.
use super::found_changes::FoundRow;
use super::{ChangeRow, Workbench};
use serde_json::{json, Value};
use std::path::Path;

/// A row as it is stored. What the file held before is left out: by the time it is read back
/// the file may have moved on, so undoing goes by the parts (`without_parts`). A deleted file
/// has nothing to go by, so its content is stored.
fn to_json(row: &ChangeRow) -> String {
    let hunks: Vec<Value> = row
        .hunks
        .iter()
        .map(|(h, undone)| json!({ "lines": h.lines, "undone": undone }))
        .collect();
    json!({
        "created": row.created,
        "reverted": row.reverted,
        "diff": row.diff,
        "hunks": hunks,
        "found": row.found.as_ref().map(FoundRow::to_json),
    })
    .to_string()
}

fn from_json(path: &str, content: &str) -> Option<ChangeRow> {
    let v: Value = serde_json::from_str(content).ok()?;
    let lines = |v: &Value| -> Option<Vec<String>> {
        let list = v.as_array()?.iter();
        list.map(|l| l.as_str().map(str::to_owned)).collect()
    };
    let hunks = v["hunks"].as_array()?.iter();
    Some(ChangeRow {
        path: path.into(),
        original: None,
        created: v["created"].as_bool()?,
        diff: lines(&v["diff"])?,
        hunks: hunks
            .map(|h| {
                let lines = lines(&h["lines"])?;
                Some((agents::Hunk { lines }, h["undone"].as_bool()?))
            })
            .collect::<Option<_>>()?,
        show_diff: None,
        reverted: v["reverted"].as_bool()?,
        restored: true,
        // Not there in rows of older versions.
        found: FoundRow::from_json(&v["found"]),
    })
}

impl Workbench {
    /// Stores what is known about one changed file, as it is now.
    pub(super) fn keep_change(&self, chat_id: i64, path: &Path) {
        let row = self
            .changes
            .get(&chat_id)
            .and_then(|rows| rows.iter().find(|r| r.path == path));
        // Under the row's own path: on Windows the same one can be written in two ways.
        if let Some((row, path)) = row.and_then(|r| Some((r, r.path.to_str()?))) {
            let _ = self.db.set_changed_file(chat_id, path, &to_json(row));
        }
    }

    /// Stores all rows of a chat in place of what is stored now.
    pub(super) fn keep_all_changes(&self, chat_id: i64) {
        let rows = self.changes.get(&chat_id).map_or(&[][..], |r| r);
        let rows: Vec<(&str, String)> = rows
            .iter()
            .filter_map(|r| Some((r.path.to_str()?, to_json(r))))
            .collect();
        let _ = self.db.replace_changed_files(chat_id, &rows);
    }

    /// Forgets the changes of a chat's previous reply.
    pub(super) fn drop_changes(&mut self, chat_id: i64) {
        self.changes.remove(&chat_id);
        self.change_notes.remove(&chat_id);
        let _ = self.db.clear_changed_files(chat_id);
    }

    /// Reads a chat's changes back, unless this session already knows them.
    pub(super) fn restore_changes(&mut self, chat_id: i64) {
        if self.changes.contains_key(&chat_id) {
            return;
        }
        let stored = self.db.changed_files(chat_id).unwrap_or_default();
        let rows: Vec<_> = stored
            .iter()
            .filter_map(|(path, content)| from_json(path, content))
            .collect();
        if !rows.is_empty() {
            self.changes.insert(chat_id, rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk_changes::without_parts;

    fn hunk(lines: &[&str]) -> agents::Hunk {
        agents::Hunk {
            lines: lines.iter().map(|l| l.to_string()).collect(),
        }
    }

    #[core::prelude::v1::test]
    fn a_change_survives_being_stored() {
        let row = ChangeRow {
            path: "/p/a.rs".into(),
            original: Some("old".into()),
            created: false,
            diff: vec!["-old".into(), "+new “x”".into()],
            hunks: vec![(hunk(&["-old", "+new “x”"]), true), (hunk(&["+b"]), false)],
            show_diff: Some(true),
            reverted: false,
            restored: false,
            found: None,
        };
        let back = from_json("/p/a.rs", &to_json(&row)).unwrap();
        assert_eq!(back.path, row.path);
        assert_eq!(back.diff, row.diff);
        assert_eq!(back.hunks, row.hunks);
        assert!(!back.created && !back.reverted && back.restored);
        assert_eq!(back.original, None);
        assert!(from_json("/p/a.rs", "{}").is_none());
        assert!(from_json("/p/a.rs", "not json").is_none());
    }

    #[core::prelude::v1::test]
    fn undoing_later_keeps_what_was_written_since() {
        let parts = [hunk(&[" a", "+b"]), hunk(&[" c", "+d"])];
        let undone = without_parts("mine\na\nb\nc\nd\n", &parts, false);
        assert_eq!(undone, Ok(Some("mine\na\nc\n".into())));
        // A part that is no longer there stops it.
        assert!(without_parts("a\nB\nc\nd\n", &parts, false).is_err());
        // A new file goes only when nothing else is in it.
        let new = [hunk(&["+x", "+y"])];
        assert_eq!(without_parts("x\ny\n", &new, true), Ok(None));
        let more = without_parts("x\ny\nmine\n", &new, true);
        assert_eq!(more, Ok(Some("mine\n".into())));
        assert_eq!(
            without_parts("x\ny\n", &new, false),
            Ok(Some(String::new()))
        );
    }
}
