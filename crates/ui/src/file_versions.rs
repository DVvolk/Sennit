//! What files held before and after each reply, so that they can be put back to how they were at
//! any message of a chat (`workbench/file_versions.rs` is the part with the views).
//!
//! The database says which file changed in which reply; the contents lie in a folder of their
//! own, each under its SHA-256, so that the same one is stored once. UI-free, and everything
//! here blocks (`put_back` aside): call it off the UI thread.

use crate::disk_changes::{create, without_parts, Baseline, State};
use crate::recovery::{private_dir, private_file};
use agents::Hunk;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use store::FileVersion;

/// Most that is kept over all chats. The oldest goes first.
pub const MAX_KEPT: u64 = 200 * 1024 * 1024;
/// Most that is kept of one reply (a build that git was not told to ignore, for example).
const MAX_REPLY: usize = 32 * 1024 * 1024;
/// Most files recorded for one reply.
const MAX_FILES: usize = 1000;

/// What was at a path, as the database holds it.
#[derive(Debug, Clone, PartialEq)]
pub enum Held {
    Missing,
    /// Too large to keep, a link or a folder.
    Unknown,
    File {
        hash: String,
        exec: bool,
    },
}

impl Held {
    fn parse(s: &str) -> Self {
        match s {
            "" => Self::Missing,
            "?" => Self::Unknown,
            _ => match s.strip_suffix("+x") {
                Some(hash) => Self::File {
                    hash: hash.into(),
                    exec: true,
                },
                None => Self::File {
                    hash: s.into(),
                    exec: false,
                },
            },
        }
    }

    fn store(&self) -> String {
        match self {
            Self::Missing => String::new(),
            Self::Unknown => "?".into(),
            Self::File { hash, exec } => format!("{hash}{}", if *exec { "+x" } else { "" }),
        }
    }

    /// Without keeping the content.
    fn of(state: &State) -> Self {
        match state {
            State::Missing => Self::Missing,
            State::File {
                bytes: Some(b),
                exec,
                ..
            } => Self::File {
                hash: hash(b),
                exec: *exec,
            },
            _ => Self::Unknown,
        }
    }
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The folder with the contents.
#[derive(Debug, Clone)]
pub struct Contents(pub PathBuf);

impl Contents {
    fn file(&self, hash: &str) -> PathBuf {
        self.0.join(hash)
    }

    fn put(&self, bytes: &[u8]) -> std::io::Result<String> {
        let hash = hash(bytes);
        let path = self.file(&hash);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) {
            // `prune` leaves alone what was just used.
            let file = std::fs::File::options().append(true).open(&path)?;
            let _ = file.set_modified(std::time::SystemTime::now());
            return Ok(hash);
        }
        private_dir(&self.0)?;
        let tmp = path.with_extension(format!("{}-tmp", std::process::id()));
        let written = private_file(&tmp).and_then(|mut f| f.write_all(bytes));
        let done = written.and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = done {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(hash)
    }

    /// `None` if it was forgotten, or is not what was stored.
    fn get(&self, wanted: &str) -> Option<Vec<u8>> {
        let bytes = std::fs::read(self.file(wanted)).ok()?;
        (hash(&bytes) == wanted).then_some(bytes)
    }

    fn keep(&self, state: &State) -> Held {
        let held = Held::of(state);
        match state {
            State::File { bytes: Some(b), .. } if self.put(b).is_err() => Held::Unknown,
            _ => held,
        }
    }

    /// Deletes the contents that nothing in `states` (`Db::file_states`) needs, and says up to
    /// which of them to forget so that at most `max` bytes stay.
    pub fn prune(&self, states: &[(i64, String, String)], max: u64) -> Option<i64> {
        let mut needed: HashSet<String> = HashSet::new();
        let (mut size, mut forget) = (0, None);
        for (id, before, after) in states {
            for held in [before, after] {
                let Held::File { hash, .. } = Held::parse(held) else {
                    continue;
                };
                if !needed.contains(&hash) {
                    size += std::fs::metadata(self.file(&hash)).map_or(0, |m| m.len());
                    if size <= max {
                        needed.insert(hash);
                    }
                }
            }
            if size > max {
                forget = Some(*id);
                break;
            }
        }
        let recent = Duration::from_secs(3600);
        for e in std::fs::read_dir(&self.0).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let changed = e.metadata().and_then(|m| m.modified()).ok();
            // One of a reply that is being recorded right now is in no row yet.
            let old = changed.is_some_and(|t| t.elapsed().is_ok_and(|a| a > recent));
            if old && !needed.contains(&name) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        forget
    }
}

/// A file the CLI said it changed in a reply, for where the folder itself was not looked at.
#[derive(Debug, Clone)]
pub struct Told {
    pub path: PathBuf,
    /// The parts of the change that are still in place.
    pub parts: Vec<Hunk>,
    pub created: bool,
    /// The whole file before, if the CLI said so.
    pub original: Option<String>,
}

impl Told {
    fn before(&self, now: &State) -> State {
        let file = |text: String| State::File {
            bytes: Some(std::sync::Arc::new(text.into_bytes())),
            seen: None,
            exec: matches!(now, State::File { exec: true, .. }),
        };
        // Without parts the CLI did not say what it did.
        let parts = now
            .text()
            .filter(|_| !self.parts.is_empty())
            .map(|t| without_parts(t, &self.parts, self.created));
        match (parts, &self.original) {
            (Some(Ok(Some(text))), _) => file(text),
            (Some(Ok(None)), _) => State::Missing,
            (_, Some(text)) => file(text.clone()),
            (_, None) if self.created => State::Missing,
            _ => State::Other,
        }
    }
}

/// A reply that ended, and what is known about the files it changed.
pub struct Reply<'a> {
    /// The newest message when it began.
    pub after_message: i64,
    pub base: Option<&'a Baseline>,
    pub told: Vec<Told>,
    /// Files somebody else wrote meanwhile.
    pub others: HashSet<PathBuf>,
    /// Somebody else may have written any of them.
    pub unsure: bool,
}

/// Keeps what the files of a reply held before and hold now.
pub fn record(reply: &Reply, contents: &Contents) -> Vec<FileVersion> {
    let mut out: Vec<FileVersion> = Vec::new();
    let mut size = 0;
    let mut add = |path: &Path, before: &State, now: &State| {
        let Some(name) = path.to_str().filter(|_| out.len() < MAX_FILES) else {
            return;
        };
        for s in [before, now] {
            if let State::File { bytes: Some(b), .. } = s {
                size += b.len();
            }
        }
        let keep = |s: &State| {
            if size > MAX_REPLY {
                Held::of(s)
            } else {
                contents.keep(s)
            }
        };
        let (before, after) = (keep(before), keep(now));
        if before != after {
            out.push(FileVersion {
                after_message: reply.after_message,
                path: name.into(),
                before: before.store(),
                after: after.store(),
                shared: reply.unsure || reply.others.contains(path),
            });
        }
    };
    let mut seen = HashSet::new();
    if let Some(base) = reply.base {
        // What it cannot tell, the CLI may still have.
        let _ = base.everything(|path, before, now| {
            add(&path, &before, &now);
            seen.insert(path);
        });
    }
    for t in &reply.told {
        let path = reply.base.and_then(|b| b.path_of(&t.path));
        let path = path.unwrap_or_else(|| t.path.clone());
        if seen.contains(&path) {
            continue;
        }
        let now = State::read(&path);
        add(&path, &t.before(&now), &now);
    }
    out
}

/// Where a file should go back to.
#[derive(Debug, Clone, PartialEq)]
struct Target {
    path: String,
    to: Held,
    /// What this chat left there last.
    left: Held,
    /// Changed between this chat's replies.
    between: bool,
    shared: bool,
}

/// The files that went on after message `id`. `reply`: also those that only changed before it,
/// as somebody else may have changed them since.
fn targets(records: &[FileVersion], id: i64, reply: bool) -> Vec<Target> {
    let mut order: Vec<&str> = Vec::new();
    let mut by_path: HashMap<&str, Vec<&FileVersion>> = HashMap::new();
    for r in records {
        let of = by_path.entry(&r.path).or_default();
        if of.is_empty() {
            order.push(&r.path);
        }
        of.push(r);
    }
    let mut out = Vec::new();
    for path in order {
        let all = &by_path[path];
        let (before, later): (Vec<&FileVersion>, Vec<&FileVersion>) =
            all.iter().partition(|r| r.after_message < id);
        let to = match (later.first(), before.last()) {
            (Some(first), _) => &first.before,
            (None, Some(last)) if reply => &last.after,
            _ => continue,
        };
        let (Some(last), to) = (all.last(), Held::parse(to)) else {
            continue;
        };
        out.push(Target {
            path: path.into(),
            to,
            left: Held::parse(&last.after),
            between: later.windows(2).any(|w| w[0].after != w[1].before),
            shared: later.iter().any(|r| r.shared),
        });
    }
    out
}

/// One file in the question whether to put files back.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    to: Held,
    now: Held,
    /// The texts to compare; `None` for what is no text.
    pub texts: Option<(String, String)>,
    /// Why it cannot be put back.
    pub trouble: Option<&'static str>,
    /// What putting it back would also undo. Such a file is not picked by itself.
    pub warning: Option<&'static str>,
}

/// What putting an item back does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Change,
    Create,
    Trash,
}

impl Item {
    pub fn act(&self) -> Act {
        match (&self.now, &self.to) {
            (_, Held::Missing) => Act::Trash,
            (Held::Missing, _) => Act::Create,
            _ => Act::Change,
        }
    }
}

const CHANGED_SINCE: &str = "Changed since by you or another program. That is undone too.";
const CHANGED_BETWEEN: &str = "Also changed between the replies. That is undone too.";
const SHARED: &str = "You or another chat may have changed it too. That is undone too.";

/// The files that differ from how they were at message `id`: before one of the user's, after a
/// reply. `unsaved`: files with edits that are not on the disk.
pub fn plan(
    records: &[FileVersion],
    id: i64,
    reply: bool,
    unsaved: &HashSet<PathBuf>,
    contents: &Contents,
) -> Vec<Item> {
    let mut out = Vec::new();
    for t in targets(records, id, reply) {
        let path = PathBuf::from(&t.path);
        let state = State::read(&path);
        let now = Held::of(&state);
        if now == t.to && now != Held::Unknown {
            continue;
        }
        let old = match &t.to {
            Held::File { hash, .. } => contents.get(hash),
            _ => Some(Vec::new()),
        };
        let trouble = if t.to == Held::Unknown || old.is_none() {
            Some("What it held then was not kept.")
        } else if now == Held::Unknown {
            Some("It is too large, or not a plain file.")
        } else if unsaved.contains(&path) {
            Some("It has unsaved edits. Save or discard them first.")
        } else {
            None
        };
        let warning = if now != t.left {
            Some(CHANGED_SINCE)
        } else if t.between {
            Some(CHANGED_BETWEEN)
        } else {
            t.shared.then_some(SHARED)
        };
        let text = |b: Vec<u8>| (!b.contains(&0)).then(|| String::from_utf8(b).ok())?;
        let current = match &state {
            State::Missing => Some(String::new()),
            s => s.text().map(str::to_owned),
        };
        out.push(Item {
            path,
            to: t.to,
            now,
            texts: current.zip(old.and_then(text)),
            trouble,
            warning: warning.filter(|_| trouble.is_none()),
        });
    }
    out
}

/// Puts files back. What they held is kept first, so that this can be undone too: returns the
/// records of it, and what could not be put back and why.
pub async fn put_back(
    items: Vec<Item>,
    after_message: i64,
    contents: Contents,
) -> (Vec<FileVersion>, Vec<(PathBuf, String)>) {
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for item in items {
        match one_back(&item, &contents).await {
            Ok(()) => done.push(FileVersion {
                after_message,
                path: item.path.to_string_lossy().into_owned(),
                before: item.now.store(),
                after: item.to.store(),
                shared: false,
            }),
            Err(e) => failed.push((item.path, e)),
        }
    }
    (done, failed)
}

async fn one_back(item: &Item, contents: &Contents) -> Result<(), String> {
    let (path, now, to, kept) = (
        item.path.clone(),
        item.now.clone(),
        item.to.clone(),
        contents.clone(),
    );
    let write = blocking(move || {
        let state = State::read(&path);
        if Held::of(&state) != now {
            return Err("It changed meanwhile.".to_owned());
        }
        if kept.keep(&state) != now {
            return Err("What it holds now could not be kept.".into());
        }
        let Held::File { hash, exec } = to else {
            // To the trash as well, where people look for a file that is gone.
            return trash::delete(&path)
                .map(|()| None)
                .map_err(|e| format!("could not move it to the trash: {e}"));
        };
        let bytes = kept.get(&hash).ok_or("What it held then was not kept.")?;
        if state == State::Missing {
            create(&path, &bytes, exec).map_err(|e| e.to_string())?;
            return Ok(None);
        }
        Ok(Some((bytes, exec)))
    })
    .await?;
    let Some((bytes, exec)) = write else {
        return Ok(());
    };
    crate::workspace::save_bytes(&item.path, &bytes)
        .await
        .map_err(|e| e.to_string())?;
    let path = item.path.clone();
    blocking(move || set_exec(&path, exec).map_err(|e| e.to_string())).await
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

/// Whether a file can be run as a program. Windows has no such mark.
fn set_exec(path: &Path, exec: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut p = std::fs::metadata(path)?.permissions();
        if (p.mode() & 0o100 != 0) != exec {
            let mode = if exec {
                p.mode() | ((p.mode() & 0o444) >> 2)
            } else {
                p.mode() & !0o111
            };
            p.set_mode(mode);
            std::fs::set_permissions(path, p)?;
        }
    }
    #[cfg(not(unix))]
    let _ = (path, exec);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let name = format!("sennit-test-versions-{tag}-{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("p")).unwrap();
            Self(dir)
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.join("p").join(name)
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.path(name), text).unwrap();
        }

        fn read(&self, name: &str) -> Option<String> {
            std::fs::read_to_string(self.path(name)).ok()
        }

        fn contents(&self) -> Contents {
            Contents(self.0.join("kept"))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    fn told(path: PathBuf, lines: &[&str], created: bool) -> Told {
        Told {
            path,
            parts: vec![Hunk {
                lines: lines.iter().map(|l| l.to_string()).collect(),
            }],
            created,
            original: None,
        }
    }

    fn reply(after_message: i64, base: Option<&Baseline>, told: Vec<Told>) -> Reply<'_> {
        Reply {
            after_message,
            base,
            told,
            others: HashSet::new(),
            unsure: false,
        }
    }

    fn back(items: Vec<Item>, at: i64, c: &Contents) -> (Vec<FileVersion>, Vec<(PathBuf, String)>) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(put_back(items, at, c.clone()))
    }

    fn plan_at(r: &[FileVersion], id: i64, reply: bool, c: &Contents) -> Vec<Item> {
        plan(r, id, reply, &HashSet::new(), c)
    }

    #[test]
    fn files_go_back_to_any_message_and_forward_again() {
        let d = Dir::new("both");
        let c = d.contents();
        // Message 1 is a question, 2 its reply, 3 the next question, 4 its reply.
        d.write("a.txt", "one\n");
        d.write("a.txt", "one\ntwo\n");
        let mut log = record(
            &reply(
                1,
                None,
                vec![told(d.path("a.txt"), &[" one", "+two"], false)],
            ),
            &c,
        );
        d.write("a.txt", "one\ntwo\nthree\n");
        log.extend(record(
            &reply(
                3,
                None,
                vec![told(d.path("a.txt"), &[" two", "+three"], false)],
            ),
            &c,
        ));
        assert_eq!(log.len(), 2);

        assert!(plan_at(&log, 4, true, &c).is_empty(), "as it is now");
        let after_first = plan_at(&log, 2, true, &c);
        assert_eq!(after_first.len(), 1);
        assert_eq!(after_first[0].warning, None);
        let texts = ("one\ntwo\nthree\n".into(), "one\ntwo\n".into());
        assert_eq!(after_first[0].texts, Some(texts));

        // To before everything, which is a step of its own in the log.
        let (done, failed) = back(plan_at(&log, 1, false, &c), 4, &c);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(d.read("a.txt").unwrap(), "one\n");
        log.extend(done);
        // And to after the last reply again.
        let (done, _) = back(plan_at(&log, 4, true, &c), 4, &c);
        assert_eq!(d.read("a.txt").unwrap(), "one\ntwo\nthree\n");
        assert_eq!(done.len(), 1);
    }

    #[test]
    fn what_others_wrote_is_pointed_out() {
        let d = Dir::new("others");
        let c = d.contents();
        d.write("a.txt", "one\ntwo\n");
        let first = told(d.path("a.txt"), &[" one", "+two"], false);
        let mut log = record(&reply(1, None, vec![first]), &c);
        d.write("a.txt", "one\ntwo\nmine\n");
        assert_eq!(
            plan_at(&log, 1, false, &c)[0].warning,
            Some(CHANGED_SINCE),
            "after the last reply"
        );
        // The same edit, found between two replies.
        d.write("a.txt", "one\ntwo\nmine\nfour\n");
        let next = told(d.path("a.txt"), &[" mine", "+four"], false);
        log.extend(record(&reply(3, None, vec![next]), &c));
        assert_eq!(
            plan_at(&log, 1, false, &c)[0].warning,
            Some(CHANGED_BETWEEN)
        );
        assert_eq!(plan_at(&log, 3, false, &c)[0].warning, None);
        let unsaved = HashSet::from([d.path("a.txt")]);
        let open = plan(&log, 3, false, &unsaved, &c);
        assert!(open[0].trouble.is_some());
        // Written after the question was shown: nothing is lost.
        let items = plan_at(&log, 3, false, &c);
        d.write("a.txt", "new\n");
        let (done, failed) = back(items, 4, &c);
        assert_eq!((done.len(), failed.len()), (0, 1));
        assert_eq!(d.read("a.txt").unwrap(), "new\n");
    }

    #[test]
    fn records_what_commands_did_in_a_repository() {
        let d = Dir::new("git");
        let c = d.contents();
        let repo = d.0.join("p");
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "core.autocrlf", "false"]);
        d.write(".gitignore", "out/\n");
        d.write("kept.txt", "k\n");
        d.write("gone.txt", "g\n");
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "first"]);
        d.write("mine.txt", "my own work\n");
        std::fs::create_dir(repo.join("out")).unwrap();
        d.write("out/x", "1");

        let base = Baseline::take(&repo, &d.0.join("scratch")).unwrap();
        d.write("kept.txt", "K\n");
        std::fs::remove_file(d.path("gone.txt")).unwrap();
        d.write("mine.txt", "my own work\nand more\n");
        d.write("out/x", "2");
        // Git leaves this one out, but the CLI said it wrote it.
        let ignored = told(d.path("out/x"), &["-1", "+2"], false);
        let seen = told(d.path("kept.txt"), &["-k", "+K"], false);
        let log = record(&reply(7, Some(&base), vec![ignored, seen]), &c);
        let mut names: Vec<&str> = log
            .iter()
            .filter_map(|r| Path::new(&r.path).file_name()?.to_str())
            .collect();
        names.sort();
        assert_eq!(names, ["gone.txt", "kept.txt", "mine.txt", "x"]);

        let items = plan_at(&log, 7, false, &c);
        let act = |n: &str| {
            let i = items.iter().find(|i| i.path.ends_with(n));
            i.map(Item::act)
        };
        assert_eq!(act("gone.txt"), Some(Act::Create));
        assert_eq!(act("kept.txt"), Some(Act::Change));
        let (_, failed) = back(items, 8, &c);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(d.read("gone.txt").unwrap(), "g\n");
        assert_eq!(d.read("kept.txt").unwrap(), "k\n");
        assert_eq!(d.read("mine.txt").unwrap(), "my own work\n");
        assert_eq!(d.read("out/x").unwrap(), "1");
    }

    #[test]
    fn a_new_file_would_go_to_the_trash() {
        let d = Dir::new("new");
        let c = d.contents();
        d.write("n.txt", "x\n");
        let log = record(
            &reply(1, None, vec![told(d.path("n.txt"), &["+x"], true)]),
            &c,
        );
        let items = plan_at(&log, 1, false, &c);
        assert_eq!(items[0].act(), Act::Trash);
        // The CLI only said that it wrote the file.
        let blind = Told {
            path: d.path("n.txt"),
            parts: Vec::new(),
            created: false,
            original: None,
        };
        let log = record(&reply(1, None, vec![blind]), &c);
        let items = plan_at(&log, 1, false, &c);
        assert!(items[0].trouble.is_some(), "nobody knows what it held");
    }

    #[test]
    fn contents_that_nothing_needs_are_deleted() {
        let d = Dir::new("prune");
        let c = d.contents();
        let old = |hash: &str| {
            let f = std::fs::File::options()
                .append(true)
                .open(c.file(hash))
                .unwrap();
            let then = std::time::SystemTime::now() - Duration::from_secs(7200);
            f.set_modified(then).unwrap();
        };
        let kept: Vec<String> = ["a", "b", "c", "d"]
            .iter()
            .map(|t| c.put(t.repeat(10).as_bytes()).unwrap())
            .collect();
        kept.iter().for_each(|h| old(h));
        assert_eq!(c.get(&kept[0]).unwrap(), b"aaaaaaaaaa");
        let row = |id, a: &str, b: &str| (id, a.to_owned(), b.to_owned());
        // The newest first; `d` is in no row.
        let rows = [
            row(9, &kept[1], &format!("{}+x", kept[2])),
            row(4, "", &kept[0]),
        ];
        assert_eq!(c.prune(&rows, 1000), None);
        assert!(c.get(&kept[3]).is_none());
        assert!(c.get(&kept[0]).is_some());
        assert_eq!(c.prune(&rows, 25), Some(4));
        assert!(c.get(&kept[0]).is_none());
        assert!(c.get(&kept[1]).is_some() && c.get(&kept[2]).is_some());
        // One of another reply, stored a moment ago.
        let new = c.put(b"new").unwrap();
        c.prune(&rows, 25);
        assert!(c.get(&new).is_some());
        std::fs::write(c.file(&new), "changed").unwrap();
        assert!(c.get(&new).is_none(), "not what was stored");
    }

    #[test]
    fn a_state_survives_being_stored() {
        for s in ["", "?", "ab12", "ab12+x"] {
            assert_eq!(Held::parse(s).store(), s);
        }
    }
}
