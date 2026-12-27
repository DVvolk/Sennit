//! Who last changed each line of a file.
use super::{git, Path, PathBuf};
use std::collections::HashMap;
use std::io::Write as _;
use std::process::{Command, Stdio};

/// A commit that lines of the file come from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Origin {
    pub hash: String,
    pub author: String,
    /// Seconds since 1970.
    pub time: i64,
    pub summary: String,
}

/// Where the lines of one text come from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Blame {
    /// The file's folder, to ask git about its commits.
    pub dir: PathBuf,
    commits: Vec<Origin>,
    /// Which commit each line is from.
    lines: Vec<usize>,
}

/// What is known about one line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineOrigin<'a> {
    Commit(&'a Origin),
    NotCommitted,
}

impl Blame {
    /// `None` past the end, where the editor shows an empty last line that git does not count.
    pub fn line(&self, row: usize) -> Option<LineOrigin<'_>> {
        let c = self.commits.get(*self.lines.get(row)?)?;
        // Lines that are only in the text have a hash of zeros.
        Some(if c.hash.bytes().all(|b| b == b'0') {
            LineOrigin::NotCommitted
        } else {
            LineOrigin::Commit(c)
        })
    }
}

/// Blames `text`, which is what the file at `path` would hold if it was saved now. `None`
/// when git has nothing to say: no git, a file outside a repository or one it does not know.
pub fn blame(path: &Path, text: &[u8]) -> Option<Blame> {
    // Git does not follow links: ask it about the file they lead to.
    let path = path.canonicalize().ok()?;
    let (dir, name) = (path.parent()?, path.file_name()?);
    git(dir, &["rev-parse", "--show-toplevel"])?;
    let mut cmd = Command::new("git");
    agents::quiet_std(&mut cmd)
        .arg("-C")
        .arg(dir)
        .args(["blame", "--porcelain", "--no-textconv", "--contents", "-"])
        .arg("--")
        .arg(name)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    // Git reads all of it before it writes. If it gave up earlier, its exit code says so.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text);
    }
    let out = child.wait_with_output().ok()?;
    let (commits, lines) = out
        .status
        .success()
        .then(|| parse(&String::from_utf8_lossy(&out.stdout)))?;
    Some(Blame {
        dir: dir.to_path_buf(),
        commits,
        lines,
    })
}

/// Reads `git blame --porcelain`: a line `<hash> <old line> <line> [<count>]`, then what is
/// known about the commit the first time it comes up, then the text after a tab.
fn parse(out: &str) -> (Vec<Origin>, Vec<usize>) {
    let mut commits: Vec<Origin> = Vec::new();
    let mut known: HashMap<&str, usize> = HashMap::new();
    let mut lines = Vec::new();
    let mut current: Option<usize> = None;
    for l in out.split('\n') {
        if l.starts_with('\t') {
            lines.extend(current.take());
            continue;
        }
        let (word, rest) = l.split_once(' ').unwrap_or((l, ""));
        match current.and_then(|i| commits.get_mut(i)) {
            Some(c) => match word {
                "author" => c.author = rest.to_string(),
                "author-time" => c.time = rest.parse().unwrap_or(0),
                "summary" => c.summary = rest.to_string(),
                _ => {}
            },
            None if !word.is_empty() => {
                current = Some(*known.entry(word).or_insert_with(|| {
                    commits.push(Origin {
                        hash: word.to_string(),
                        ..Origin::default()
                    });
                    commits.len() - 1
                }));
            }
            None => {}
        }
    }
    (commits, lines)
}

/// "3 days ago", for a moment `secs` seconds back.
pub fn ago(secs: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    let (n, unit) = match secs {
        s if s < MINUTE => return "just now".into(),
        s if s < HOUR => (s / MINUTE, "minute"),
        s if s < DAY => (s / HOUR, "hour"),
        s if s < 14 * DAY => (s / DAY, "day"),
        s if s < 60 * DAY => (s / (7 * DAY), "week"),
        s if s < 365 * DAY => (s / (30 * DAY), "month"),
        s => (s / (365 * DAY), "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_porcelain_output() {
        let zeros = "0".repeat(40);
        let out = format!(
            "aaa 1 1 2\nauthor Ada L\nauthor-mail <a@example.com>\nauthor-time 100\n\
             summary First: add\nfilename f\n\taaa 9 9\naaa 2 2\n\t\n\
             {zeros} 3 3 1\nauthor Not Committed Yet\nsummary x\nfilename f\n\tnew\naaa 3 4 1\n\tlast\n"
        );
        let (commits, lines) = parse(&out);
        let b = Blame {
            commits,
            lines,
            ..Blame::default()
        };
        let ada = Origin {
            hash: "aaa".into(),
            author: "Ada L".into(),
            time: 100,
            summary: "First: add".into(),
        };
        for row in [0, 1, 3] {
            assert_eq!(b.line(row), Some(LineOrigin::Commit(&ada)), "{row}");
        }
        assert_eq!(b.line(2), Some(LineOrigin::NotCommitted));
        assert_eq!(b.line(4), None);
    }

    #[test]
    fn says_how_long_ago() {
        let day = 86_400;
        for (secs, text) in [
            (-5, "just now"),
            (59, "just now"),
            (60, "1 minute ago"),
            (7200, "2 hours ago"),
            (13 * day, "13 days ago"),
            (14 * day, "2 weeks ago"),
            (60 * day, "2 months ago"),
            (364 * day, "12 months ago"),
            (365 * day, "1 year ago"),
        ] {
            assert_eq!(ago(secs), text);
        }
    }
}
