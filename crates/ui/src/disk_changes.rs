//! What changed in a folder while an agent replied, whether its CLI reported it or not: a shell
//! command, a formatter, a code generator. `Baseline::take` notes the folder before the reply,
//! `Baseline::scan` compares it afterwards.
//!
//! Git finds the files, so only folders in a git repository work and ignored files stay out. It
//! works on a copy of the index: the user's index, branches, stash and object store are only read.
//! Files that already differ from the index are remembered with their content, so the user's own
//! uncommitted work is never taken for the agent's.
//!
//! UI-free, and everything here blocks (`Undo::run` aside): call it off the UI thread.

use crate::attempts::TempIndex;
use crate::proof;
use agents::Hunk;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::fs::Metadata;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// How long a reply may wait for the look at its folder. Without one the reply goes ahead, and
/// only what the CLI reports is listed.
pub const TAKE_LIMIT: Duration = Duration::from_secs(2);
/// The same after the reply, when nothing waits for it.
pub const SCAN_LIMIT: Duration = Duration::from_secs(20);
/// Most files that may differ from the index (many: packages that nobody told git to ignore).
const MAX_DIFFERING: usize = 3000;
/// Most files listed as changed.
const MAX_LISTED: usize = 200;
/// Files larger than this are noticed, but their content is not kept or shown.
const MAX_FILE: u64 = 512 * 1024;
/// The most content kept from before a reply.
const MAX_KEPT: usize = 16 * 1024 * 1024;
/// The most text shown as differences for one reply.
const MAX_SHOWN: usize = 2 * 1024 * 1024;
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;

/// Why changes that the CLI does not report cannot be found.
#[derive(Debug, Clone, PartialEq)]
pub enum Unseen {
    NoGit,
    Ignored,
    TooSlow,
    TooMany,
    /// The folder is on a server.
    Remote,
    Failed(String),
}

impl Unseen {
    pub fn text(&self) -> String {
        match self {
            Self::NoGit => "this folder is not in a git repository".into(),
            Self::Ignored => "git ignores this folder".into(),
            Self::TooSlow => "looking through this folder takes too long".into(),
            Self::TooMany => format!("more than {MAX_DIFFERING} files differ from git's"),
            Self::Remote => "this folder is on a server".into(),
            Self::Failed(e) => e.clone(),
        }
    }
}

/// Enough about a file to tell that nobody wrote to it since.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    len: u64,
    /// Nanoseconds since 1970.
    modified: i64,
    /// When anything about it changed, which programs cannot set. 0 where there is no such time.
    changed: i64,
}

impl Seen {
    fn of(meta: &Metadata) -> Self {
        let nanos = |t: SystemTime| {
            let d = t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
            i64::try_from(d.as_nanos()).unwrap_or(i64::MAX)
        };
        #[cfg(unix)]
        let changed = {
            use std::os::unix::fs::MetadataExt;
            meta.ctime()
                .saturating_mul(1_000_000_000)
                .saturating_add(meta.ctime_nsec())
        };
        #[cfg(not(unix))]
        let changed = 0;
        Self {
            len: meta.len(),
            modified: meta.modified().map(nanos).unwrap_or(0),
            changed,
        }
    }

    pub fn to_json(self) -> Value {
        json!([self.len, self.modified, self.changed])
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            len: v[0].as_u64()?,
            modified: v[1].as_i64()?,
            changed: v[2].as_i64()?,
        })
    }
}

type Bytes = Arc<Vec<u8>>;

/// What was at a path at some moment.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Missing,
    File {
        /// `None`: too large to keep.
        bytes: Option<Bytes>,
        /// `None`: known from git, not from the disk.
        seen: Option<Seen>,
        exec: bool,
    },
    /// A link, with the path it holds. Never followed.
    Link(PathBuf),
    /// A folder (another repository), or something that is no file.
    Other,
}

impl State {
    pub fn read(path: &Path) -> Self {
        Self::read_unless(path, None)
    }

    /// Reads a file's content, unless it is still as in `known`.
    fn read_unless(path: &Path, known: Option<&State>) -> Self {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return Self::Missing;
        };
        if meta.is_symlink() {
            return Self::Link(std::fs::read_link(path).unwrap_or_default());
        }
        if !meta.is_file() {
            return Self::Other;
        }
        let seen = Some(Seen::of(&meta));
        match known {
            Some(State::File { seen: before, .. }) if *before == seen => {
                return known.cloned().unwrap_or(Self::Other);
            }
            _ => {}
        }
        let read = || {
            let mut bytes = Vec::new();
            let file = std::fs::File::open(path).ok()?;
            file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
            (bytes.len() as u64 <= MAX_FILE).then(|| Arc::new(bytes))
        };
        Self::File {
            bytes: (meta.len() <= MAX_FILE).then(read).flatten(),
            seen,
            exec: is_exec(&meta),
        }
    }

    fn same(&self, other: &State) -> bool {
        match (self, other) {
            (
                Self::File { bytes, seen, exec },
                Self::File {
                    bytes: b,
                    seen: s,
                    exec: e,
                },
            ) => {
                exec == e
                    && match (bytes, b) {
                        (Some(x), Some(y)) => x == y,
                        // One is too large to have been read, so go by what the disk says.
                        _ => seen.is_some() && seen == s,
                    }
            }
            _ => self == other,
        }
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::File { bytes: Some(b), .. } if !b.contains(&0) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }

    fn seen(&self) -> Option<Seen> {
        match self {
            Self::File { seen, .. } => *seen,
            _ => None,
        }
    }

    fn drop_content(&mut self) {
        if let Self::File { bytes, .. } = self {
            *bytes = None;
        }
    }
}

#[cfg(unix)]
fn is_exec(meta: &Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o100 != 0
}

/// Windows has no such mark.
#[cfg(not(unix))]
fn is_exec(_: &Metadata) -> bool {
    false
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    New,
    Edited,
    Deleted,
}

/// What the CLI reported about a file in this reply, as far as it is still in place.
#[derive(Debug, Clone)]
pub struct Reported {
    pub path: PathBuf,
    pub hunks: Vec<Hunk>,
    pub created: bool,
}

/// A change that what the CLI reported does not explain.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    pub kind: Kind,
    /// The CLI reported a change to this file, but not all of it.
    pub reported: bool,
    /// Empty if the differences cannot be shown or taken apart; `note` says why.
    pub hunks: Vec<Hunk>,
    /// The content from before, if it was kept.
    pub before: Option<Bytes>,
    /// Whether it could be run as a program before.
    pub exec: bool,
    /// The file as the reply left it. `None`: gone, or no file.
    pub seen: Option<Seen>,
    pub note: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Scan {
    pub found: Vec<Found>,
    /// Reported files that are as they were before the reply.
    pub undone: Vec<PathBuf>,
    /// Files someone else wrote during the reply, which it may have changed before that.
    pub shared: Vec<PathBuf>,
    /// How many more changed than are listed.
    pub more: usize,
}

/// A folder as it was before a reply.
pub struct Baseline {
    folder: PathBuf,
    index: TempIndex,
    /// The files that differed from the index, by their path in the folder.
    differing: HashMap<String, State>,
    taken: SystemTime,
}

/// A git call in `folder`, with an end to how long it may take.
struct Git<'a> {
    folder: &'a Path,
    index: Option<&'a Path>,
    until: Instant,
}

impl Git<'_> {
    fn run(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, Unseen> {
        let (ok, out, err) = self.output(args, input)?;
        if ok {
            Ok(out)
        } else {
            Err(Unseen::Failed(format!("git failed: {}", err.trim())))
        }
    }

    fn output(
        &self,
        args: &[&str],
        input: Option<Vec<u8>>,
    ) -> Result<(bool, Vec<u8>, String), Unseen> {
        let failed = |e: std::io::Error| Unseen::Failed(format!("could not run git: {e}"));
        let mut cmd = Command::new("git");
        agents::quiet_std(&mut cmd)
            .arg("-C")
            .arg(self.folder)
            .args(["-c", "core.fsmonitor=false"])
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            // Nothing here may use the network.
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(i) = self.index {
            cmd.env("GIT_INDEX_FILE", i);
        }
        let mut child = cmd.spawn().map_err(failed)?;
        if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
            std::thread::spawn(move || {
                let _ = stdin.write_all(&data);
            });
        }
        let (tx, rx) = channel();
        let pipe = |s: Option<Box<dyn Read + Send>>, tx: std::sync::mpsc::Sender<_>, which| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(s) = s {
                    let _ = s.take(MAX_OUTPUT).read_to_end(&mut buf);
                }
                let _ = tx.send((which, buf));
            });
        };
        pipe(
            child.stdout.take().map(|s| Box::new(s) as _),
            tx.clone(),
            true,
        );
        pipe(child.stderr.take().map(|s| Box::new(s) as _), tx, false);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        for _ in 0..2 {
            let left = self.until.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok((true, b)) => out = b,
                Ok((false, b)) => err = b,
                Err(RecvTimeoutError::Timeout) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Unseen::TooSlow);
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        if out.len() as u64 >= MAX_OUTPUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Unseen::TooMany);
        }
        let ok = child.wait().map_err(failed)?.success();
        Ok((ok, out, String::from_utf8_lossy(&err).into_owned()))
    }

    /// Files that differ from the index and files it does not know, ignored ones left out.
    fn differing(&self) -> Result<BTreeSet<String>, Unseen> {
        let args = ["ls-files", "-m", "-o", "--exclude-standard", "-z"];
        let out = self.run(&args, None)?;
        let files: BTreeSet<String> = out
            .split(|b| *b == 0)
            // A name that is no UTF-8 cannot be stored. A trailing slash is another repository.
            .filter_map(|n| std::str::from_utf8(n).ok())
            .filter(|n| !n.is_empty() && !n.ends_with('/'))
            .map(str::to_owned)
            .collect();
        if files.len() > MAX_DIFFERING {
            return Err(Unseen::TooMany);
        }
        Ok(files)
    }

    /// What the index holds for these files, as git would write it to the disk. Those it does
    /// not know are left out.
    fn indexed(&self, files: &[String]) -> Result<HashMap<String, State>, Unseen> {
        let mut out = HashMap::new();
        let mut wanted: Vec<(String, String, bool)> = Vec::new();
        // Windows limits how long a command line may be.
        for some in files.chunks(40) {
            let mut args = vec!["--literal-pathspecs", "ls-files", "-s", "-z", "--"];
            args.extend(some.iter().map(String::as_str));
            for line in self.run(&args, None)?.split(|b| *b == 0) {
                let Some((about, name)) = std::str::from_utf8(line)
                    .ok()
                    .and_then(|l| l.split_once('\t'))
                else {
                    continue;
                };
                let mut about = about.split(' ');
                let (mode, id) = (about.next(), about.next());
                let Some(id) = id else { continue };
                match mode {
                    Some("120000") => {
                        let target = self.run(&["cat-file", "blob", id], None)?;
                        let target = String::from_utf8_lossy(&target).into_owned();
                        out.insert(name.to_owned(), State::Link(target.into()));
                    }
                    Some("160000") => {
                        out.insert(name.to_owned(), State::Other);
                    }
                    _ => wanted.push((name.into(), id.into(), mode == Some("100755"))),
                }
            }
        }
        if wanted.is_empty() {
            return Ok(out);
        }
        let list: String = wanted.iter().map(|w| format!("{}\n", w.1)).collect();
        let sizes = self.run(&["cat-file", "--batch-check"], Some(list.into_bytes()))?;
        let sizes = String::from_utf8_lossy(&sizes).into_owned();
        let small = |line: &str| {
            let size = line.split(' ').nth(2).and_then(|n| n.parse::<u64>().ok());
            size.is_some_and(|n| n <= MAX_FILE)
        };
        let sizes: Vec<bool> = sizes.lines().map(small).collect();
        let (mut kept, mut read) = (0, 0);
        for (i, (name, _, exec)) in wanted.into_iter().enumerate() {
            let mut bytes = None;
            if sizes.get(i) == Some(&true) && kept < MAX_KEPT && read < MAX_LISTED * 2 {
                read += 1;
                // `--filters` gives line endings as they are on the disk.
                let args = ["cat-file", "--filters", &format!(":./{name}")];
                let b = self.run(&args, None)?;
                if !b.starts_with(b"version https://git-lfs") && b.len() as u64 <= MAX_FILE {
                    kept += b.len();
                    bytes = Some(Arc::new(b));
                }
            }
            out.insert(
                name,
                State::File {
                    bytes,
                    seen: None,
                    exec,
                },
            );
        }
        Ok(out)
    }
}

impl Baseline {
    /// Notes how the folder is now. `scratch`: where the copy of the index goes.
    pub fn take(folder: &Path, scratch: &Path) -> Result<Self, Unseen> {
        Self::take_until(folder, scratch, Instant::now() + TAKE_LIMIT)
    }

    fn take_until(folder: &Path, scratch: &Path, until: Instant) -> Result<Self, Unseen> {
        let taken = SystemTime::now();
        let git = Git {
            folder,
            index: None,
            until,
        };
        let (ok, out, _) = git.output(&["rev-parse", "--git-path", "index"], None)?;
        if !ok {
            return Err(Unseen::NoGit);
        }
        if git.output(&["check-ignore", "-q", "."], None)?.0 {
            return Err(Unseen::Ignored);
        }
        let failed = |e: std::io::Error| Unseen::Failed(format!("could not copy the index: {e}"));
        let index = TempIndex::new(scratch).map_err(Unseen::Failed)?;
        sweep(scratch);
        let own = folder.join(String::from_utf8_lossy(&out).trim_end_matches(['\n', '\r']));
        // A new repository has none yet.
        if let Ok(meta) = std::fs::metadata(&own) {
            std::fs::copy(&own, index.path()).map_err(failed)?;
            // Git distrusts entries as new as the index itself, so the copy must not look newer.
            std::fs::File::options()
                .write(true)
                .open(index.path())
                .and_then(|f| f.set_modified(meta.modified()?))
                .map_err(failed)?;
        }
        let git = Git {
            index: Some(index.path()),
            ..git
        };
        let mut kept = 0;
        let mut differing = HashMap::new();
        for name in git.differing()? {
            if Instant::now() > until {
                return Err(Unseen::TooSlow);
            }
            let mut state = State::read(&proof::file_in(folder, &name));
            if let State::File { bytes: Some(b), .. } = &state {
                kept += b.len();
            }
            if kept > MAX_KEPT {
                state.drop_content();
            }
            differing.insert(name, state);
        }
        Ok(Self {
            folder: folder.to_path_buf(),
            index,
            differing,
            taken,
        })
    }

    /// What changed since. `others`: files that somebody else is known to have written meanwhile,
    /// as they left them (`None` if that is not known). Only what changed after that counts.
    pub fn scan(
        &self,
        reported: &[Reported],
        others: &HashMap<PathBuf, Option<State>>,
        scratch: &Path,
    ) -> Result<Scan, Unseen> {
        let git = Git {
            folder: &self.folder,
            index: Some(self.index.path()),
            until: Instant::now() + SCAN_LIMIT,
        };
        let mut names = git.differing()?;
        let new: Vec<String> = names
            .iter()
            .filter(|n| !self.differing.contains_key(*n))
            .cloned()
            .collect();
        let indexed = git.indexed(&new)?;
        names.extend(self.differing.keys().cloned());

        let canon = self.folder.canonicalize().ok();
        let by_name: HashMap<String, &Reported> = reported
            .iter()
            .filter_map(|r| Some((self.name_of(&r.path, canon.as_deref())?, r)))
            .collect();
        let others: HashMap<String, &Option<State>> = others
            .iter()
            .filter_map(|(p, s)| Some((self.name_of(p, canon.as_deref())?, s)))
            .collect();

        let mut changes: Vec<(String, State, State)> = Vec::new();
        for name in &names {
            let mut before = self
                .differing
                .get(name)
                .or_else(|| indexed.get(name))
                .cloned()
                .unwrap_or(State::Missing);
            let now = State::read_unless(&proof::file_in(&self.folder, name), Some(&before));
            if let Some(other) = others.get(name) {
                match other {
                    // Its parts cannot be told apart from what the other one wrote.
                    _ if by_name.contains_key(name) => continue,
                    Some(s) => before = s.clone(),
                    None => continue,
                }
            }
            if !before.same(&now) {
                changes.push((name.clone(), before, now));
            }
        }
        // Files git ignored until now are not new because it stopped ignoring them.
        let rules = |n: &str| n == ".gitignore" || n.ends_with("/.gitignore");
        if changes.iter().any(|(n, ..)| rules(n)) {
            // Windows cannot tell when a file was moved, but its content was elsewhere before.
            let removed: Vec<State> = changes
                .iter()
                .filter(|(.., now)| *now == State::Missing)
                .map(|(_, before, _)| before.clone())
                .collect();
            let moved = |now: &State| {
                let State::File { bytes: Some(b), .. } = now else {
                    return false;
                };
                removed
                    .iter()
                    .any(|r| matches!(r, State::File { bytes: Some(o), .. } if o == b))
            };
            changes.retain(|(n, before, now)| {
                *before != State::Missing
                    || moved(now)
                    || touched_since(&proof::file_in(&self.folder, n), self.taken)
            });
        }

        let mut scan = Scan {
            shared: others
                .keys()
                .filter(|n| names.contains(*n) || by_name.contains_key(*n))
                .map(|n| proof::file_in(&self.folder, n))
                .collect(),
            ..Scan::default()
        };
        scan.shared.sort();
        // Reported files that did not change after all.
        for (name, r) in &by_name {
            if others.contains_key(name) || changes.iter().any(|(n, ..)| n == name) {
                continue;
            }
            // One that git ignores is not looked at, so nothing is known about it.
            let ignored = !names.contains(name)
                && State::read(&r.path) != State::Missing
                && git.indexed(std::slice::from_ref(name))?.is_empty();
            let now = State::read(&r.path);
            if !ignored && !explains(r, &now, &now) {
                scan.undone.push(r.path.clone());
            }
        }

        let mut left = Vec::new();
        for (name, before, now) in changes {
            let r = by_name.get(&name);
            let known = r.is_some_and(|r| {
                // What cannot be read here cannot be checked either: the report stays.
                let unreadable = !r.hunks.is_empty()
                    && ![&before, &now].contains(&&State::Missing)
                    && (before.text().is_none() || now.text().is_none());
                unreadable || explains(r, &before, &now)
            });
            if !known {
                left.push((name, before, now, r.copied()));
            }
        }
        // What is listed already stays listed.
        left.sort_by_key(|(.., r)| r.is_none());
        scan.more = left.len().saturating_sub(MAX_LISTED);
        left.truncate(MAX_LISTED);
        scan.found = describe(&self.folder, left, scratch, git.until)?;
        Ok(scan)
    }

    /// Hands `each` every file that is not what it was, with what it was and what it is, whoever
    /// changed it. One by one: together they can be a lot.
    pub fn everything(&self, mut each: impl FnMut(PathBuf, State, State)) -> Result<(), Unseen> {
        let git = Git {
            folder: &self.folder,
            index: Some(self.index.path()),
            until: Instant::now() + SCAN_LIMIT,
        };
        let mut names = git.differing()?;
        let new: Vec<String> = names
            .iter()
            .filter(|n| !self.differing.contains_key(*n))
            .cloned()
            .collect();
        let mut indexed = git.indexed(&new)?;
        names.extend(self.differing.keys().cloned());
        let rules = |n: &String| n == ".gitignore" || n.ends_with("/.gitignore");
        let mut unignored = false;
        // The rules first: files git ignored until now are not new because it stopped that.
        let (first, rest): (Vec<_>, Vec<_>) = names.into_iter().partition(rules);
        for name in first.into_iter().chain(rest) {
            let before = self
                .differing
                .get(&name)
                .cloned()
                .or_else(|| indexed.remove(&name))
                .unwrap_or(State::Missing);
            let path = proof::file_in(&self.folder, &name);
            let now = State::read_unless(&path, Some(&before));
            if before.same(&now) {
                continue;
            }
            unignored |= rules(&name);
            if unignored && before == State::Missing && !touched_since(&path, self.taken) {
                continue;
            }
            each(path, before, now);
        }
        Ok(())
    }

    /// Where this path is when it is in the folder, however a CLI writes it.
    pub fn path_of(&self, path: &Path) -> Option<PathBuf> {
        let canon = self.folder.canonicalize().ok();
        let name = self.name_of(path, canon.as_deref())?;
        Some(proof::file_in(&self.folder, &name))
    }

    /// A path as git names it here, if it is in the folder.
    fn name_of(&self, path: &Path, canon: Option<&Path>) -> Option<String> {
        let rel = match path.strip_prefix(&self.folder) {
            Ok(rel) => rel.to_path_buf(),
            // The CLI may have followed a link to the folder. The file itself may be gone.
            Err(_) => {
                let dir = path.parent()?.canonicalize().ok()?;
                dir.strip_prefix(canon?).ok()?.join(path.file_name()?)
            }
        };
        let rel = rel.to_str()?;
        Some(if cfg!(windows) {
            rel.replace('\\', "/")
        } else {
            rel.to_owned()
        })
    }
}

/// Removes what a crash left behind long ago.
fn sweep(scratch: &Path) {
    let old = Duration::from_secs(7 * 24 * 3600);
    for e in std::fs::read_dir(scratch).into_iter().flatten().flatten() {
        // Not when it was modified: a copy has the time of the user's index.
        let made = e.metadata().and_then(|m| m.created()).ok();
        if made.is_some_and(|t| t.elapsed().is_ok_and(|a| a > old)) {
            let _ = std::fs::remove_file(e.path());
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn touched_since(path: &Path, start: SystemTime) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return true;
    };
    // The clock that stamps files can lag a little behind.
    let start = start - Duration::from_millis(50);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let changed = Duration::new(
            u64::try_from(meta.ctime()).unwrap_or(0),
            u32::try_from(meta.ctime_nsec()).unwrap_or(0),
        );
        SystemTime::UNIX_EPOCH + changed >= start
    }
    #[cfg(not(unix))]
    {
        let after = |t: std::io::Result<SystemTime>| t.is_ok_and(|t| t >= start);
        after(meta.created()) || after(meta.modified())
    }
}

/// Whether what the CLI reported is all that happened: without it, `now` is `before`.
fn explains(r: &Reported, before: &State, now: &State) -> bool {
    if r.hunks.is_empty() {
        return false;
    }
    let Some(text) = now.text() else {
        return false;
    };
    match (without_parts(text, &r.hunks, r.created), before) {
        (Ok(None), State::Missing) => true,
        (Ok(Some(t)), before) => before.text().is_some_and(|b| same_lines(b, &t)),
        _ => false,
    }
}

/// Equal, whatever ends the last line.
fn same_lines(a: &str, b: &str) -> bool {
    let cut = |t: &str| t.trim_end_matches(['\n', '\r']).len();
    a[..cut(a)] == b[..cut(b)]
}

/// `text` without these parts of a change, the latest taken out first. `None`: nothing is left
/// of a file the agent `created`, so it can go.
pub fn without_parts(
    text: &str,
    parts: &[Hunk],
    created: bool,
) -> Result<Option<String>, &'static str> {
    let mut text = text.to_owned();
    for part in parts.iter().rev() {
        text = part.revert_in(&text)?;
    }
    Ok((!created || !text.trim().is_empty()).then_some(text))
}

/// Works out what to show for each change.
fn describe(
    folder: &Path,
    changes: Vec<(String, State, State, Option<&Reported>)>,
    scratch: &Path,
    until: Instant,
) -> Result<Vec<Found>, Unseen> {
    let mut shown = 0;
    let mut pairs: Vec<(usize, &str, &str, &str)> = Vec::new();
    let mut out: Vec<Found> = Vec::new();
    let all = |sign: char, text: &str| Hunk {
        lines: text.lines().map(|l| format!("{sign}{l}")).collect(),
    };
    for (i, (name, before, now, reported)) in changes.iter().enumerate() {
        let kind = match (before, now) {
            (State::Missing, _) => Kind::New,
            (_, State::Missing) => Kind::Deleted,
            _ => Kind::Edited,
        };
        let mut found = Found {
            path: reported.map_or_else(|| proof::file_in(folder, name), |r| r.path.clone()),
            kind,
            reported: reported.is_some(),
            hunks: Vec::new(),
            before: match before {
                State::File { bytes, .. } => bytes.clone(),
                _ => None,
            },
            exec: matches!(before, State::File { exec: true, .. }),
            seen: now.seen(),
            note: None,
        };
        let size = |s: &State| s.text().map_or(0, str::len);
        let link = |s: &State| matches!(s, State::Link(_) | State::Other);
        let large = |s: &State| matches!(s, State::File { bytes: None, .. });
        let readable = |s: &State| *s == State::Missing || s.text().is_some();
        if link(before) || link(now) {
            found.note = Some("A link or a folder of its own, not a plain file.".into());
        } else if large(before) || large(now) {
            found.note = Some("Not shown: too large, or too many files changed.".into());
        } else if !readable(before) || !readable(now) {
            found.note = Some("Not a text file.".into());
        } else if shown + size(before) + size(now) > MAX_SHOWN {
            found.note = Some("Not shown: this reply changed too much.".into());
        } else {
            shown += size(before) + size(now);
            match (before.text(), now.text()) {
                (None, Some(t)) if !t.is_empty() => found.hunks.push(all('+', t)),
                (Some(t), None) if !t.is_empty() => found.hunks.push(all('-', t)),
                (Some(a), Some(b)) if a == b => {
                    found.note = Some("Only whether it can be run as a program changed.".into());
                }
                (Some(a), Some(b)) if a.contains("\r\n") != b.contains("\r\n") => {
                    found.note = Some("Its line endings changed.".into());
                }
                (Some(a), Some(b)) if same_lines(a, b) => {
                    found.note = Some("Only the end of its last line changed.".into());
                }
                (Some(a), Some(b)) => pairs.push((i, name, a, b)),
                _ => {}
            }
        }
        out.push(found);
    }
    let mut hunks = differences(&pairs, scratch, until)?;
    for (i, _, before, now) in pairs {
        let parts = hunks.remove(&i).unwrap_or_default();
        // Parts that would not lead back to what was there are no use for undoing.
        let back = without_parts(now, &parts, false).ok().flatten();
        if back.is_some_and(|t| !same_lines(&t, before)) {
            out[i].note = Some("Not shown: its line endings are mixed.".into());
        } else {
            out[i].hunks = parts;
        }
    }
    // A move is a deleted file and a new one with the same content.
    for i in 0..out.len() {
        let (_, before, now, _) = &changes[i];
        let (State::Missing, State::File { bytes: Some(b), .. }) = (before, now) else {
            continue;
        };
        let from = changes.iter().find(|(_, old, new, _)| {
            matches!(old, State::File { bytes: Some(o), .. } if o == b && !b.is_empty())
                && *new == State::Missing
        });
        if let Some((from, ..)) = from {
            out[i].note = Some(format!("Has the content of the deleted “{from}”."));
        }
    }
    Ok(out)
}

/// The changed parts of each pair of texts, by its number.
fn differences(
    pairs: &[(usize, &str, &str, &str)],
    scratch: &Path,
    until: Instant,
) -> Result<HashMap<usize, Vec<Hunk>>, Unseen> {
    let mut out: HashMap<usize, Vec<Hunk>> = HashMap::new();
    if pairs.is_empty() {
        return Ok(out);
    }
    // Git compares two folders at once, so it only has to start once.
    let dir = TempDir::new(scratch).map_err(Unseen::Failed)?;
    let failed = |e: std::io::Error| Unseen::Failed(format!("{}: {e}", dir.0.display()));
    for side in ["before", "after"] {
        std::fs::create_dir(dir.0.join(side)).map_err(failed)?;
    }
    for (i, name, before, after) in pairs {
        // The ending tells text from code (`is_prose`).
        let ext = Path::new(name).extension().and_then(|e| e.to_str());
        let ext = ext.filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()));
        let file = format!("{i}.{}", ext.unwrap_or("x"));
        std::fs::write(dir.0.join("before").join(&file), before).map_err(failed)?;
        std::fs::write(dir.0.join("after").join(&file), after).map_err(failed)?;
    }
    let git = Git {
        folder: &dir.0,
        index: None,
        until,
    };
    let (_, patch, err) = git.output(
        &[
            "-c",
            "core.autocrlf=false",
            "diff",
            "--no-index",
            "--text",
            "--no-renames",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "before",
            "after",
        ],
        None,
    )?;
    if patch.is_empty() && !err.trim().is_empty() {
        return Err(Unseen::Failed(format!("git failed: {}", err.trim())));
    }
    for part in proof::parts_of_patch(&String::from_utf8_lossy(&patch), Path::new("")) {
        let number = part.path.file_stem().and_then(|s| s.to_str()?.parse().ok());
        if let (Some(i), Some(h)) = (number, part.hunk) {
            out.entry(i).or_default().push(h);
        }
    }
    Ok(out)
}

/// A folder of our own, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(scratch: &Path) -> Result<Self, String> {
        // Has a name nobody else uses, and removes nothing as nothing is there.
        let name = TempIndex::new(scratch)?;
        let dir = name.path().with_extension("diff");
        std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Putting one found change back.
pub struct Undo {
    pub path: PathBuf,
    pub kind: Kind,
    pub before: Option<Bytes>,
    pub exec: bool,
    pub seen: Option<Seen>,
    /// The parts still in place, for when the file as a whole cannot be put back.
    pub parts: Vec<Hunk>,
}

enum Step {
    Write(Vec<u8>),
    Create(Vec<u8>),
    Trash,
}

impl Undo {
    /// Changes nothing if that would lose something written since.
    pub async fn run(self) -> Result<(), String> {
        let (path, exec) = (self.path.clone(), self.exec);
        let step = tokio::task::spawn_blocking(move || self.plan())
            .await
            .map_err(|e| e.to_string())??;
        match step {
            Step::Write(bytes) => {
                let whole = crate::workspace::save_bytes(&path, &bytes).await;
                whole.map_err(|e| e.to_string())
            }
            Step::Create(bytes) => tokio::task::spawn_blocking(move || create(&path, &bytes, exec))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string()),
            // To the trash, so undoing can be undone.
            Step::Trash => tokio::task::spawn_blocking(move || {
                trash::delete(&path).map_err(|e| format!("could not move it to the trash: {e}"))
            })
            .await
            .map_err(|e| e.to_string())?,
        }
    }

    fn plan(self) -> Result<Step, String> {
        const LATER: &str = "It changed since the reply, so it is left as it is.";
        let meta = std::fs::symlink_metadata(&self.path).ok();
        if self.kind == Kind::Deleted {
            if meta.is_some() {
                return Err("There is a file with this name again.".into());
            }
            let bytes = self
                .before
                .ok_or("What it held was not kept. Source Control may still have it.")?;
            return Ok(Step::Create(bytes.to_vec()));
        }
        let meta = meta.ok_or("It is gone.")?;
        if !meta.is_file() {
            return Err("It is not a plain file.".into());
        }
        let untouched = self.seen == Some(Seen::of(&meta));
        if untouched && self.kind == Kind::New {
            return Ok(Step::Trash);
        }
        // `save_bytes` keeps the permissions the file has now.
        if untouched && self.exec == is_exec(&meta) {
            if let Some(b) = &self.before {
                return Ok(Step::Write(b.to_vec()));
            }
        }
        if self.parts.is_empty() {
            return Err(if untouched {
                "What it held before was not kept, or only its permissions changed. Source \
                 Control may help."
            } else {
                LATER
            }
            .into());
        }
        if meta.len() > MAX_FILE * 2 {
            return Err(LATER.into());
        }
        let text = std::fs::read_to_string(&self.path).map_err(|_| LATER)?;
        Ok(
            match without_parts(&text, &self.parts, self.kind == Kind::New)? {
                Some(t) => Step::Write(t.into_bytes()),
                None => Step::Trash,
            },
        )
    }
}

/// Never writes over a file that appeared meanwhile.
pub(crate) fn create(path: &Path, bytes: &[u8], exec: bool) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::File::create_new(path)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    if exec {
        use std::os::unix::fs::PermissionsExt;
        let mut p = file.metadata()?.permissions();
        p.set_mode(p.mode() | ((p.mode() & 0o444) >> 2));
        file.set_permissions(p)?;
    }
    #[cfg(not(unix))]
    let _ = exec;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Project {
        dir: PathBuf,
        repo: PathBuf,
        scratch: PathBuf,
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    impl Project {
        /// Two committed files, one of them with an uncommitted edit, an untracked file and an
        /// ignored folder.
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("sennit-test-disk-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let p = Self {
                repo: dir.join("repo"),
                scratch: dir.join("scratch"),
                dir,
            };
            std::fs::create_dir_all(&p.repo).unwrap();
            git(&p.repo, &["init", "-q"]);
            git(&p.repo, &["config", "core.autocrlf", "false"]);
            p.write(".gitignore", "target/\n");
            p.write("src/a.rs", "fn a() {}\n");
            p.write("src/mine.rs", "fn mine() {}\n");
            git(&p.repo, &["add", "-A"]);
            git(&p.repo, &["commit", "-qm", "first"]);
            p.write("src/mine.rs", "fn mine() {}\n// my own work\n");
            p.write("notes.txt", "draft\n");
            p.write("target/out", "x");
            p
        }

        fn write(&self, name: &str, text: impl AsRef<[u8]>) {
            let p = self.repo.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.repo.join(name)).unwrap()
        }

        fn remove(&self, name: &str) {
            std::fs::remove_file(self.repo.join(name)).unwrap();
        }

        fn take(&self) -> Baseline {
            Baseline::take_until(
                &self.repo,
                &self.scratch,
                Instant::now() + Duration::from_secs(60),
            )
            .unwrap()
        }

        fn scan(&self, base: &Baseline, reported: &[Reported]) -> Scan {
            base.scan(reported, &HashMap::new(), &self.scratch).unwrap()
        }

        /// Everything the user can see in git, and what is stored there.
        fn git_state(&self) -> String {
            let index = std::fs::read(self.repo.join(".git/index")).unwrap();
            format!(
                "{}{}{}{index:?}",
                git(
                    &self.repo,
                    &["--no-optional-locks", "status", "--porcelain"]
                ),
                git(&self.repo, &["for-each-ref"]),
                git(&self.repo, &["count-objects", "-v"]),
            )
        }
    }

    fn names(scan: &Scan) -> Vec<(String, Kind)> {
        let name = |f: &Found| f.path.file_name().unwrap().to_string_lossy().into_owned();
        scan.found.iter().map(|f| (name(f), f.kind)).collect()
    }

    fn hunk(lines: &[&str]) -> Hunk {
        Hunk {
            lines: lines.iter().map(|l| l.to_string()).collect(),
        }
    }

    fn undo(f: &Found) -> Result<(), String> {
        let u = Undo {
            path: f.path.clone(),
            kind: f.kind,
            before: f.before.clone(),
            exec: f.exec,
            seen: f.seen,
            parts: f.hunks.clone(),
        };
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(u.run())
    }

    #[core::prelude::v1::test]
    fn finds_what_commands_did_and_leaves_the_users_work_and_git_alone() {
        let p = Project::new("flow");
        let state = p.git_state();
        let base = p.take();
        assert_eq!(p.scan(&base, &[]), Scan::default(), "nothing happened");

        p.write("src/a.rs", "fn b() {}\n");
        p.write("src/mine.rs", "fn yours() {}\n// my own work\n");
        p.write("src/new.rs", "fn new() {}\n");
        p.write("target/out", "built");
        p.remove("notes.txt");
        let scan = p.scan(&base, &[]);
        assert_eq!(
            names(&scan),
            [
                ("notes.txt".to_string(), Kind::Deleted),
                ("a.rs".to_string(), Kind::Edited),
                ("mine.rs".to_string(), Kind::Edited),
                ("new.rs".to_string(), Kind::New),
            ]
        );
        // Against what the user had, not against the last commit.
        assert_eq!(
            scan.found[2].hunks,
            [hunk(&[
                "-fn mine() {}",
                "+fn yours() {}",
                " // my own work"
            ])]
        );
        assert!(scan.found.iter().all(|f| !f.reported && f.note.is_none()));

        for f in &scan.found {
            if f.kind != Kind::New {
                undo(f).unwrap();
            }
        }
        assert_eq!(p.read("src/a.rs"), "fn a() {}\n");
        assert_eq!(p.read("src/mine.rs"), "fn mine() {}\n// my own work\n");
        assert_eq!(p.read("notes.txt"), "draft\n");
        p.remove("src/new.rs");
        assert_eq!(p.git_state(), state);
        drop(base);
        let left = std::fs::read_dir(&p.scratch).unwrap().count();
        assert_eq!(left, 0, "nothing stays behind");
    }

    #[core::prelude::v1::test]
    fn a_commit_or_a_checkout_by_the_agent_does_not_hide_or_invent_changes() {
        let p = Project::new("commit");
        let base = p.take();
        p.write("src/a.rs", "fn b() {}\n");
        git(&p.repo, &["add", "-A"]);
        git(&p.repo, &["commit", "-qm", "agent"]);
        assert_eq!(names(&p.scan(&base, &[])), [("a.rs".into(), Kind::Edited)]);
        // Throws away the user's uncommitted line.
        git(&p.repo, &["checkout", "-q", "HEAD~1", "--", "src"]);
        let scan = p.scan(&base, &[]);
        assert_eq!(names(&scan), [("mine.rs".into(), Kind::Edited)]);
        undo(&scan.found[0]).unwrap();
        assert_eq!(p.read("src/mine.rs"), "fn mine() {}\n// my own work\n");
    }

    #[core::prelude::v1::test]
    fn a_file_the_cli_reported_is_listed_once() {
        let p = Project::new("reported");
        let base = p.take();
        p.write("src/a.rs", "fn b() {}\n");
        let edit = |lines: &[&str]| Reported {
            path: p.repo.join("src/a.rs"),
            hunks: vec![hunk(lines)],
            created: false,
        };
        let r = edit(&["-fn a() {}", "+fn b() {}"]);
        assert_eq!(p.scan(&base, std::slice::from_ref(&r)), Scan::default());

        // A formatter ran after it: one entry, with everything.
        p.write("src/a.rs", "fn b() {\n}\n");
        let scan = p.scan(&base, std::slice::from_ref(&r));
        assert_eq!(names(&scan), [("a.rs".into(), Kind::Edited)]);
        assert!(scan.found[0].reported);
        assert_eq!(
            scan.found[0].hunks,
            [hunk(&["-fn a() {}", "+fn b() {", "+}"])]
        );

        // It was put back by a command.
        p.write("src/a.rs", "fn a() {}\n");
        let scan = p.scan(&base, std::slice::from_ref(&r));
        assert_eq!((scan.found.len(), scan.undone.len()), (0, 1));

        // Made with the CLI's tool, then removed. Not the one git ignores.
        let made = |name: &str| Reported {
            path: p.repo.join(name),
            hunks: vec![hunk(&["+x"])],
            created: true,
        };
        p.write("target/log", "x\n");
        let scan = p.scan(&base, &[made("tmp.rs"), made("target/log")]);
        assert_eq!(scan.undone, [p.repo.join("tmp.rs")]);
    }

    #[core::prelude::v1::test]
    fn what_others_wrote_meanwhile_is_not_the_agents() {
        let p = Project::new("others");
        let base = p.take();
        p.write("src/a.rs", "fn user() {}\n");
        let path = p.repo.join("src/a.rs");
        let mut others = HashMap::from([(path.clone(), Some(State::read(&path)))]);
        let scan = base.scan(&[], &others, &p.scratch).unwrap();
        assert!(scan.found.is_empty());
        assert_eq!(scan.shared, std::slice::from_ref(&path));
        // Only what came after counts, and undoing that keeps the user's text.
        p.write("src/a.rs", "fn user() {}\nfn agent() {}\n");
        let scan = base.scan(&[], &others, &p.scratch).unwrap();
        undo(&scan.found[0]).unwrap();
        assert_eq!(p.read("src/a.rs"), "fn user() {}\n");
        // Not known what they wrote: nothing is claimed.
        p.write("src/a.rs", "fn any() {}\n");
        others.insert(path, None);
        assert!(base
            .scan(&[], &others, &p.scratch)
            .unwrap()
            .found
            .is_empty());
    }

    #[core::prelude::v1::test]
    fn undoing_never_loses_what_was_written_later() {
        let p = Project::new("later");
        p.write("data.bin", b"a\0b");
        let base = p.take();
        p.write("src/a.rs", "fn b() {}\n");
        p.write("src/new.rs", "fn new() {}\n");
        p.write("data.bin", b"a\0c");
        p.remove("notes.txt");
        let scan = p.scan(&base, &[]);
        let found = |name: &str| scan.found.iter().find(|f| f.path.ends_with(name)).unwrap();

        p.write("src/a.rs", "fn b() {}\nfn mine() {}\n");
        undo(found("a.rs")).unwrap();
        assert_eq!(p.read("src/a.rs"), "fn a() {}\nfn mine() {}\n");
        p.write("src/new.rs", "fn new() {}\nfn mine() {}\n");
        undo(found("new.rs")).unwrap();
        assert_eq!(p.read("src/new.rs"), "fn mine() {}\n");
        p.write("notes.txt", "again\n");
        assert!(undo(found("notes.txt")).is_err());
        assert_eq!(p.read("notes.txt"), "again\n");

        let bin = found("data.bin");
        assert!(bin.note.is_some() && bin.hunks.is_empty());
        undo(bin).unwrap();
        assert_eq!(p.read("data.bin"), "a\0b");
        p.write("data.bin", b"a\0mine");
        assert!(undo(bin).is_err());
        assert_eq!(p.read("data.bin"), "a\0mine");
    }

    #[core::prelude::v1::test]
    fn moves_large_files_and_new_ignore_rules() {
        let p = Project::new("odd");
        p.write("old.log", "from before\n");
        p.write(".gitignore", "target/\n*.log\n");
        std::thread::sleep(Duration::from_millis(100));
        let base = p.take();
        std::fs::rename(p.repo.join("src/a.rs"), p.repo.join("src/z.rs")).unwrap();
        p.write("big.txt", "x".repeat(MAX_FILE as usize + 1));
        let scan = p.scan(&base, &[]);
        assert_eq!(
            names(&scan),
            [
                ("big.txt".to_string(), Kind::New),
                ("a.rs".to_string(), Kind::Deleted),
                ("z.rs".to_string(), Kind::New),
            ]
        );
        assert!(scan.found[0].hunks.is_empty() && scan.found[0].before.is_none());
        let note = scan.found[2].note.as_deref();
        assert_eq!(note, Some("Has the content of the deleted “src/a.rs”."));
        // `old.log` and `target/out` were there all along.
        p.write(".gitignore", "");
        let more = names(&p.scan(&base, &[]));
        assert_eq!(more.len(), 4, "{more:?}");
        assert_eq!(more[0], (".gitignore".to_string(), Kind::Edited));
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn links_are_not_followed_and_scripts_stay_runnable() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let p = Project::new("links");
        p.write("run.sh", "echo hi\n");
        let run = p.repo.join("run.sh");
        std::fs::set_permissions(&run, PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(p.dir.join("outside"), "secret\n").unwrap();
        let base = p.take();
        p.remove("run.sh");
        symlink(p.dir.join("outside"), p.repo.join("link")).unwrap();
        p.remove("src/a.rs");
        symlink("mine.rs", p.repo.join("src/a.rs")).unwrap();
        let scan = p.scan(&base, &[]);
        assert_eq!(scan.found.len(), 3);
        for f in &scan.found {
            if f.path == run {
                undo(f).unwrap();
            } else {
                assert!(f.hunks.is_empty() && f.note.is_some());
                assert!(undo(f).is_err());
            }
        }
        assert!(is_exec(&std::fs::metadata(&run).unwrap()));
        let outside = std::fs::read_to_string(p.dir.join("outside")).unwrap();
        assert_eq!(outside, "secret\n");
        assert_eq!(p.read("src/mine.rs"), "fn mine() {}\n// my own work\n");
    }

    #[core::prelude::v1::test]
    fn line_endings_come_back_as_they_were() {
        let p = Project::new("crlf");
        p.write(".gitattributes", "*.win text eol=crlf\n");
        p.write("a.win", "one\r\ntwo\r\nthree\r\n");
        git(&p.repo, &["add", "-A"]);
        git(&p.repo, &["commit", "-qm", "win"]);
        let base = p.take();
        p.write("a.win", "one\r\n2\r\nthree\r\n");
        let scan = p.scan(&base, &[]);
        assert_eq!(
            scan.found[0].hunks,
            [hunk(&[" one", "-two", "+2", " three"])]
        );
        undo(&scan.found[0]).unwrap();
        assert_eq!(p.read("a.win"), "one\r\ntwo\r\nthree\r\n");
        p.write("a.win", "one\ntwo\nthree\n");
        let scan = p.scan(&base, &[]);
        // Git counts this as no change, and so do we, or as one that is not taken apart.
        assert!(scan.found.iter().all(|f| f.hunks.is_empty()));
    }

    #[core::prelude::v1::test]
    fn says_why_a_folder_cannot_be_watched() {
        let p = Project::new("why");
        let long = Instant::now() + Duration::from_secs(60);
        let why = |dir: &Path, until| Baseline::take_until(dir, &p.scratch, until).err();
        assert_eq!(why(&p.dir, long), Some(Unseen::NoGit));
        assert_eq!(why(&p.repo.join("target"), long), Some(Unseen::Ignored));
        assert_eq!(why(&p.repo, Instant::now()), Some(Unseen::TooSlow));
        assert_eq!(why(&p.repo.join("src"), long), None, "part of a repository");

        for i in 0..=MAX_DIFFERING {
            p.write(&format!("many/{i}"), "");
        }
        assert_eq!(why(&p.repo, long), Some(Unseen::TooMany));
        // A repository without a commit has no index.
        let empty = p.dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        git(&empty, &["init", "-q"]);
        let base = Baseline::take_until(&empty, &p.scratch, long).unwrap();
        std::fs::write(empty.join("a"), "x\n").unwrap();
        let scan = base.scan(&[], &HashMap::new(), &p.scratch).unwrap();
        assert_eq!(names(&scan), [("a".into(), Kind::New)]);
    }

    #[core::prelude::v1::test]
    fn works_in_an_attempts_copy() {
        let p = Project::new("attempt");
        let start = crate::attempts::snapshot(&p.repo, &p.scratch).unwrap();
        let copy = p.dir.join("copy");
        crate::attempts::add_copy(&p.repo, &copy, &start).unwrap();
        let long = Instant::now() + Duration::from_secs(60);
        let base = Baseline::take_until(&copy, &p.scratch, long).unwrap();
        std::fs::write(copy.join("src/a.rs"), "fn b() {}\n").unwrap();
        let scan = base.scan(&[], &HashMap::new(), &p.scratch).unwrap();
        assert_eq!(names(&scan), [("a.rs".into(), Kind::Edited)]);
    }

    #[core::prelude::v1::test]
    fn many_changes_are_counted_and_a_merge_conflict_is_no_problem() {
        let p = Project::new("many");
        git(&p.repo, &["commit", "-qam", "mine"]);
        git(&p.repo, &["checkout", "-qb", "side", "HEAD~1"]);
        p.write("src/mine.rs", "fn other() {}\n");
        git(&p.repo, &["commit", "-qam", "other"]);
        let merge = Command::new("git")
            .arg("-C")
            .arg(&p.repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
            .args(["merge", "-q", "-"])
            .output()
            .unwrap();
        assert!(!merge.status.success(), "a conflict");
        let base = p.take();
        assert_eq!(p.scan(&base, &[]), Scan::default());
        for i in 0..MAX_LISTED + 5 {
            p.write(&format!("gen/{i}.rs"), "fn x() {}\n");
        }
        let scan = p.scan(&base, &[]);
        assert_eq!((scan.found.len(), scan.more), (MAX_LISTED, 5));
    }

    /// `SENNIT_WATCH_DIR=<repository> cargo test -p ui watch_speed -- --ignored --nocapture`
    #[core::prelude::v1::test]
    #[ignore]
    fn watch_speed() {
        let dir = PathBuf::from(std::env::var("SENNIT_WATCH_DIR").unwrap());
        let scratch = std::env::temp_dir().join("sennit-watch-speed");
        for _ in 0..3 {
            let t = Instant::now();
            let base = Baseline::take(&dir, &scratch);
            println!("before: {:?} {:?}", t.elapsed(), base.as_ref().err());
            let Ok(base) = base else { continue };
            let t = Instant::now();
            let scan = base.scan(&[], &HashMap::new(), &scratch).unwrap();
            println!("after: {:?}, {} found", t.elapsed(), scan.found.len());
        }
    }
}
