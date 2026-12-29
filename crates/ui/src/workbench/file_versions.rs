//! Putting files back to how they were at a message: recording what each reply changed, and the
//! question that shows what would happen before anything does (`crate::file_versions` has the
//! part without views).
use super::found_changes::Watch;
use super::reply_acts::over_everything;
use super::Workbench;
use crate::apply_code;
use crate::bridge;
use crate::disk_changes::{Baseline, Unseen};
use crate::file_versions::{self as files, Act, Contents, Item, Reply, Told};
use gpui_kit::component::button::*;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use store::{FileVersion, Message, Role};

/// What a note in the chat about files put back begins with.
const NOTE: &str = "Files put back to how they were ";
/// Texts larger than this together are not compared.
const MAX_SHOWN: usize = 400 * 1024;

/// Whether a message is a note about files that were put back.
pub(super) fn is_note(m: &Message) -> bool {
    m.role == Role::Note && m.content.starts_with(NOTE)
}

/// Adds to a prompt that files were put back since the last reply, or the agent would go on from
/// what it remembers of them.
pub(super) fn tell_agent(text: String, prior: &[Message]) -> String {
    let since = prior.iter().rev();
    let mut notes: Vec<&str> = since
        .take_while(|m| m.role != Role::Assistant)
        .filter(|m| is_note(m))
        .map(|m| m.content.as_str())
        .collect();
    // A command takes everything after it as its own.
    if notes.is_empty() || text.starts_with('/') {
        return text;
    }
    notes.reverse();
    format!(
        "{text}\n\n[Since your last reply I changed files on the disk. {}. Read a file again \
         before you rely on what it held.]",
        notes.join(". ")
    )
}

/// What `files::record` needs, taken from a reply that ended.
struct Job {
    base: Option<Arc<Result<Baseline, Unseen>>>,
    told: Vec<Told>,
    others: HashSet<PathBuf>,
    unsure: bool,
    after_message: i64,
    contents: Contents,
}

impl Job {
    fn run(self) -> Vec<FileVersion> {
        let reply = Reply {
            after_message: self.after_message,
            base: self.base.as_deref().and_then(|b| b.as_ref().ok()),
            told: self.told,
            others: self.others,
            unsure: self.unsure,
        };
        files::record(&reply, &self.contents)
    }
}

/// The question whether to put files back.
pub struct PutBack {
    chat: i64,
    /// `before “…”` or `after the reply to “…”`.
    when: String,
    rows: Vec<Row>,
    selected: usize,
    /// The differences of the selected file.
    view: Option<Entity<DiffState>>,
    focus: FocusHandle,
}

struct Row {
    item: Item,
    name: String,
    picked: bool,
    /// `None` if there are no lines to show.
    patch: Option<String>,
    added: usize,
    removed: usize,
}

impl Row {
    fn new(item: Item) -> Self {
        let texts = item.texts.as_ref();
        let patch = texts
            .filter(|(now, then)| now != then && now.len() + then.len() <= MAX_SHOWN)
            .map(|(now, then)| {
                let name = item.path.file_name().unwrap_or_default().to_string_lossy();
                apply_code::patch(&name, now, then)
            });
        let count = |sign: char| {
            let lines = patch.iter().flat_map(|p| p.lines().skip(3));
            lines.filter(|l| l.starts_with(sign)).count()
        };
        Self {
            name: String::new(),
            picked: item.trouble.is_none() && item.warning.is_none(),
            added: count('+'),
            removed: count('-'),
            patch,
            item,
        }
    }
}

/// `a.rs, b.rs and 2 more`
fn name_some(names: &[String]) -> String {
    let some = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(3) {
        0 => some,
        more => format!("{some} and {more} more"),
    }
}

/// The start of a message, to tell which one is meant.
fn quote(content: &str) -> String {
    let (text, _) = super::chat::split_attachments(content);
    let line = text.lines().find(|l| !l.trim().is_empty());
    let line = line.unwrap_or("your message").trim();
    let short: String = line.chars().take(40).collect();
    let more = if short.len() < line.len() { "…" } else { "" };
    format!("“{short}{more}”")
}

/// Which state message `id` stands for, in words.
fn when(messages: &[Message], id: i64) -> Option<String> {
    let at = messages.iter().position(|m| m.id == id)?;
    let m = &messages[at];
    Some(match m.role {
        Role::User => format!("before {}", quote(&m.content)),
        Role::Assistant => {
            let question = messages[..at].iter().rfind(|m| m.role == Role::User);
            let of = question.map_or_else(|| "a message".into(), |m| quote(&m.content));
            format!("after the reply to {of}")
        }
        _ => "before that".into(),
    })
}

impl Workbench {
    fn kept_files(&self) -> Contents {
        Contents(self.root.join("file-versions"))
    }

    /// Reads whether files of the chat on screen can be put back.
    pub(super) fn read_file_log(&mut self) {
        let log = self.current.and_then(|id| self.db.file_versions(id).ok());
        self.versions.files = log.and_then(|l| {
            let (first, last) = (l.first()?, l.last()?);
            Some((first.after_message, last.after_message))
        });
    }

    /// At startup: forgets the oldest records when there are too many.
    pub(super) fn prune_file_versions(&self, cx: &mut Context<Self>) {
        let states = self.db.file_states().unwrap_or_default();
        let contents = self.kept_files();
        cx.spawn(async move |this, cx| {
            let prune = async move { contents.prune(&states, files::MAX_KEPT) };
            if let Some(last) = cx.background_spawn(prune).await {
                this.update(cx, |this, _| {
                    let _ = this.db.forget_file_versions(last);
                    this.read_file_log();
                })
                .ok();
            }
        })
        .detach();
    }

    /// What to record of the chat's last reply, once.
    fn record_job(&mut self, chat_id: i64) -> Option<Job> {
        if !self.settings.bool("keep_file_versions") {
            return None;
        }
        let contents = self.kept_files();
        let w = self.watches.get_mut(&chat_id)?;
        let on_server = matches!(w.base.as_deref(), Some(Err(Unseen::Remote)));
        if !w.worked || w.recorded || on_server {
            return None;
        }
        w.recorded = true;
        let w: &Watch = w;
        let rows = self.changes.get(&chat_id).map_or(&[][..], |r| r);
        let told = rows.iter().filter(|r| !r.reverted).filter_map(|r| {
            let before = w.kept.get(&r.path).map(|k| k.0);
            let parts = r.hunks.iter().skip(before.unwrap_or(0));
            // Nothing new of this reply.
            if before.is_some_and(|n| r.hunks.len() <= n) {
                return None;
            }
            // Undone one by one until none was left.
            if !r.hunks.is_empty() && parts.clone().all(|(_, undone)| *undone) {
                return None;
            }
            Some(Told {
                path: r.path.clone(),
                parts: parts.filter(|h| !h.1).map(|h| h.0.clone()).collect(),
                created: r.created && before.is_none(),
                original: r.original.clone().filter(|_| before.is_none()),
            })
        });
        Some(Job {
            told: told.collect(),
            base: w.base.clone(),
            others: w.others.keys().cloned().collect(),
            unsure: w.unsure,
            after_message: w.after_message,
            contents,
        })
    }

    /// Records what the files of the chat's reply held before it and hold now. `after` some time
    /// for what is just being stopped.
    pub(super) fn record_files(&mut self, chat_id: i64, after: Duration, cx: &mut Context<Self>) {
        let Some(job) = self.record_job(chat_id) else {
            return;
        };
        self.files_recording.push(chat_id);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            let done = bridge::run(async move {
                tokio::task::spawn_blocking(move || job.run())
                    .await
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, cx| {
                if let Some(i) = this.files_recording.iter().position(|c| *c == chat_id) {
                    this.files_recording.remove(i);
                }
                this.keep_records(chat_id, &done);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The same when the app closes, which nothing outlives.
    pub(super) fn record_files_now(&mut self, chat_id: i64) {
        if let Some(job) = self.record_job(chat_id) {
            self.keep_records(chat_id, &job.run());
        }
    }

    fn keep_records(&mut self, chat_id: i64, records: &[FileVersion]) {
        if records.is_empty() {
            return;
        }
        // Fails when the chat was deleted meanwhile.
        let _ = self.db.add_file_versions(chat_id, records);
        if self.current == Some(chat_id) {
            self.read_file_log();
        }
    }

    /// Finds out which files differ from how they were at message `id` of the chat on screen,
    /// and asks which to put back.
    pub(super) fn ask_put_back(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(chat), None) = (self.current, self.run_here()) else {
            return;
        };
        let Some(when) = when(&self.messages, id) else {
            return;
        };
        let reply = self
            .messages
            .iter()
            .any(|m| m.id == id && m.role == Role::Assistant);
        let contents = self.kept_files();
        cx.spawn_in(window, async move |this, cx| {
            // The last reply may have been stopped just now.
            while this
                .read_with(cx, |this, _| this.files_recording.contains(&chat))
                .unwrap_or(false)
            {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let input = this.read_with(cx, |this, _| {
                let unsaved = this.tabs.iter().filter(|t| t.dirty);
                let unsaved: HashSet<PathBuf> = unsaved.map(|t| t.path.clone()).collect();
                (this.db.file_versions(chat).unwrap_or_default(), unsaved)
            });
            let Ok((records, unsaved)) = input else {
                return;
            };
            let rows = cx
                .background_spawn(async move {
                    let items = files::plan(&records, id, reply, &unsaved, &contents);
                    items.into_iter().map(Row::new).collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                if this.current != Some(chat) || this.run_here().is_some() {
                    return;
                }
                cx.notify();
                if rows.is_empty() {
                    this.info_notice = "The files are already as they were then.".into();
                    return;
                }
                let named = rows.into_iter().map(|r| Row {
                    name: this.shown_name(&r.item.path),
                    ..r
                });
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                this.put_back = Some(PutBack {
                    chat,
                    when,
                    rows: named.collect(),
                    selected: 0,
                    view: None,
                    focus,
                });
                this.select_put_back(0, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows the differences of one of the files.
    fn select_put_back(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(p) = &mut self.put_back else {
            return;
        };
        let Some(row) = p.rows.get(i) else {
            return;
        };
        p.selected = i;
        let parsed = row.patch.as_ref().map(|patch| DiffFile::parse(patch));
        p.view = parsed
            .and_then(Result::ok)
            .map(|files| cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Split)));
        cx.notify();
    }

    fn toggle_put_back(&mut self, i: usize, cx: &mut Context<Self>) {
        let row = self.put_back.as_mut().and_then(|p| p.rows.get_mut(i));
        if let Some(r) = row.filter(|r| r.item.trouble.is_none()) {
            r.picked = !r.picked;
            cx.notify();
        }
    }

    fn confirm_put_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = |p: &PutBack| p.rows.iter().any(|r| r.picked);
        let Some(p) = self.put_back.take_if(|p| picked(p)) else {
            return;
        };
        cx.notify();
        if self.runs.contains_key(&p.chat) {
            self.info_notice = "The agent is working, so no files were put back.".into();
            return;
        }
        let (chat, when) = (p.chat, p.when);
        let picked = p.rows.into_iter().filter(|r| r.picked);
        let items: Vec<Item> = picked.map(|r| r.item).collect();
        let contents = self.kept_files();
        cx.spawn_in(window, async move |this, cx| {
            let done = bridge::run(files::put_back(items, 0, contents)).await;
            this.update_in(cx, |this, window, cx| {
                match done {
                    Ok((done, failed)) => {
                        this.files_put_back(chat, &when, done, window, cx);
                        if let Some((path, why)) = failed.first() {
                            let more = match failed.len() - 1 {
                                0 => String::new(),
                                n => format!(" (and {n} more)"),
                            };
                            this.info_notice =
                                format!("{} was left as it is{more}: {why}", this.shown_name(path));
                        }
                    }
                    Err(e) => this.info_notice = format!("Could not put the files back: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Notes it in the chat, with what is needed to undo it, and tells the rest of the app.
    fn files_put_back(
        &mut self,
        chat: i64,
        when: &str,
        mut done: Vec<FileVersion>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if done.is_empty() {
            return;
        }
        let earlier = self.db.file_versions(chat).unwrap_or_default();
        let names: Vec<String> = done
            .iter()
            .map(|f| self.shown_name(f.path.as_ref()))
            .collect();
        let note = format!("{NOTE}{when}: {}", name_some(&names));
        match self.db.add_message(chat, Role::Note, &note, None) {
            Ok(m) => {
                done.iter_mut().for_each(|f| f.after_message = m.id);
                self.keep_records(chat, &done);
                self.show_message(m);
            }
            Err(e) => self.info_notice = format!("Could not note it in the chat: {e}"),
        }
        for f in &done {
            let path = PathBuf::from(&f.path);
            self.wrote_file(&path, None, cx);
            self.refresh_after_disk_change(&path, window, cx);
            // The list of the last reply's changes says which of them are still there.
            let left = earlier.iter().rfind(|r| {
                let undone = |m: &Message| m.id == r.after_message && is_note(m);
                r.path == f.path && !self.messages.iter().any(undone)
            });
            let rows = self.changes.get_mut(&chat);
            let row = rows.and_then(|r| r.iter_mut().find(|c| c.path == path));
            if let (Some(row), Some(left)) = (row, left) {
                row.reverted = left.after != f.after;
                row.show_diff = None;
            }
        }
        self.keep_all_changes(chat);
        self.changes_touched(chat);
        self.proof_outdated(chat);
    }

    pub(super) fn view_put_back(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.put_back.as_ref()?;
        let theme = cx.theme().clone();
        let count = p.rows.iter().filter(|r| r.picked).count();
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(40.))
            .flex_none()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .child(format!("Put files back to how they were {}?", p.when)),
            )
            .child(
                Button::new("files-back-cancel")
                    .small()
                    .ghost()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.put_back = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("files-back-confirm")
                    .small()
                    .primary()
                    .disabled(count == 0)
                    .label(match count {
                        1 => "Put 1 file back".to_string(),
                        n => format!("Put {n} files back"),
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.confirm_put_back(w, cx))),
            );
        let list = div()
            .id("files-back-list")
            .max_h(relative(0.4))
            .flex_none()
            .overflow_y_scroll()
            .p_1()
            .border_b_1()
            .border_color(theme.border)
            .children((0..p.rows.len()).map(|i| self.put_back_row(p, i, &theme, cx)));
        let row = p.rows.get(p.selected);
        let diff = match &p.view {
            Some(view) => Diff::new(view)
                .soft_wrap(true)
                .size_full()
                .into_any_element(),
            None => div()
                .p_3()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(match row.map(|r| &r.item) {
                    Some(i) if i.trouble.is_some() => "Nothing to compare.",
                    Some(i) if i.texts.is_some() => {
                        "No lines to show: it is empty, too large, or only whether it can be run changed."
                    }
                    _ => "Not a text file.",
                })
                .into_any_element(),
        };
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&p.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let Some(at) = this.put_back.as_ref().map(|p| p.selected) else {
                    return;
                };
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        this.put_back = None;
                        cx.notify();
                    }
                    "enter" => this.confirm_put_back(window, cx),
                    "space" => this.toggle_put_back(at, cx),
                    "down" => this.select_put_back(at + 1, cx),
                    "up" => this.select_put_back(at.saturating_sub(1), cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(head)
            .child(list)
            .child(div().flex_1().min_h_0().child(diff))
            .into_any_element();
        Some(over_everything(
            "files-back-overlay",
            content,
            window,
            cx,
            |this, _| this.put_back = None,
        ))
    }

    fn put_back_row(
        &self,
        p: &PutBack,
        i: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let r = &p.rows[i];
        let act = match r.item.act() {
            Act::Change => "changes",
            Act::Create => "comes back",
            Act::Trash => "goes to the trash",
        };
        let about = r.item.trouble.or(r.item.warning);
        let color = if r.item.trouble.is_some() {
            theme.muted_foreground
        } else {
            theme.warning
        };
        div()
            .id(("files-back-row", i))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .text_sm()
            .when(i == p.selected, |d| d.bg(theme.accent))
            .on_click(cx.listener(move |this, _, _, cx| this.select_put_back(i, cx)))
            .child(
                Checkbox::new(("files-back-pick", i))
                    .checked(r.picked)
                    .disabled(r.item.trouble.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_put_back(i, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(r.name.clone()))
                    .children(about.map(|t| div().text_xs().text_color(color).child(t))),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(act),
            )
            .when(r.patch.is_some(), |d| {
                let count = |color, text| div().flex_none().text_xs().text_color(color).child(text);
                d.child(count(theme.success, format!("+{}", r.added)))
                    .child(count(theme.danger, format!("−{}", r.removed)))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: i64, role: Role, content: &str) -> Message {
        Message {
            id,
            chat_id: 1,
            role,
            content: content.into(),
            account_id: None,
            account_name: None,
            detail: false,
            answer_at: 0,
            created_at: 0,
            bookmarked: false,
            cost: None,
        }
    }

    #[core::prelude::v1::test]
    fn the_agent_hears_of_files_put_back_since_its_reply() {
        let note = format!("{NOTE}before “a”: x.rs");
        let mut prior = vec![
            msg(1, Role::User, "a"),
            msg(2, Role::Note, &note),
            msg(3, Role::Assistant, "done"),
        ];
        assert_eq!(tell_agent("go".into(), &prior), "go", "it replied since");
        prior.push(msg(4, Role::Note, &note));
        prior.push(msg(5, Role::Note, "Continued on “b”"));
        let told = tell_agent("go".into(), &prior);
        assert!(
            told.starts_with("go\n\n[") && told.contains("x.rs"),
            "{told}"
        );
        assert!(!told.contains("Continued"));
        assert_eq!(tell_agent("/fix".into(), &prior), "/fix");
    }

    #[core::prelude::v1::test]
    fn says_which_state_is_meant() {
        let long = "x".repeat(50);
        let chat = [
            msg(1, Role::User, "price the teas\nplease"),
            msg(2, Role::Assistant, "done"),
            msg(3, Role::User, &long),
            msg(4, Role::Note, NOTE),
        ];
        let say = |id| when(&chat, id).unwrap();
        assert_eq!(say(1), "before “price the teas”");
        assert_eq!(say(2), "after the reply to “price the teas”");
        assert_eq!(say(3), format!("before “{}…”", "x".repeat(40)));
        assert_eq!(say(4), "before that");
        assert!(when(&chat, 9).is_none());
    }

    #[core::prelude::v1::test]
    fn names_only_a_few_files() {
        let names = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
        assert_eq!(name_some(&names(2)), "0, 1");
        assert_eq!(name_some(&names(5)), "0, 1, 2 and 2 more");
    }
}
