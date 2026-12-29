//! What the message box offers while a message is written: which files and folders fit an
//! `@word`, text put in as a block, saved prompts, and going back to earlier messages.
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Text up to this size is put in the message itself; longer text becomes a file.
const INLINE_LINES: usize = 40;
const INLINE_BYTES: usize = 3_000;
/// Longest name of a saved prompt.
const NAME_MAX: usize = 32;

/// The folders that hold `files`, from `root` down.
pub fn folders_of(files: &[PathBuf], root: &Path) -> Vec<PathBuf> {
    let mut all = BTreeSet::new();
    for file in files {
        for dir in file.ancestors().skip(1) {
            // Its parents are there too, then.
            if dir == root || !dir.starts_with(root) || !all.insert(dir.to_path_buf()) {
                break;
            }
        }
    }
    all.into_iter().collect()
}

pub fn fits_inline(text: &str) -> bool {
    text.len() <= INLINE_BYTES && text.lines().count() <= INLINE_LINES
}

/// `text` as a Markdown code block, fenced so that fences inside it do not end it.
pub fn block(lang: &str, text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}{lang}\n{}\n{fence}", text.trim_end())
}

/// `add` as a paragraph of its own in place of `text[start..end]`, and where the cursor goes.
pub fn put_in(text: &str, start: usize, end: usize, add: &str) -> (String, usize) {
    let (Some(before), Some(after)) = (text.get(..start), text.get(end..)) else {
        return (text.to_string(), text.len());
    };
    let (before, after) = (before.trim_end(), after.trim_start());
    let gap = if before.is_empty() { "" } else { "\n\n" };
    let head = format!("{before}{gap}{add}\n\n");
    let at = head.len();
    (head + after, at)
}

/// The last `max` lines of a terminal that say something.
pub fn last_output(lines: &[String], max: usize) -> String {
    let end = lines
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map_or(0, |i| i + 1);
    let from = end.saturating_sub(max);
    let start = lines[from..end]
        .iter()
        .position(|l| !l.trim().is_empty())
        .map_or(end, |i| from + i);
    lines[start..end].join("\n")
}

/// A message the user keeps to use again, as `/name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompts(pub Vec<Prompt>);

impl Prompts {
    /// Anything missing or malformed is left out.
    pub fn from_json(text: &str) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        let list = v.as_array().into_iter().flatten().filter_map(|p| {
            Some(Prompt {
                name: p["name"].as_str()?.to_string(),
                text: p["text"].as_str()?.to_string(),
            })
        });
        Self(list.collect())
    }

    pub fn to_json(&self) -> String {
        let list = self.0.iter();
        json!(list
            .map(|p| json!({"name": p.name, "text": p.text}))
            .collect::<Vec<_>>())
        .to_string()
    }

    /// Keeps `text` and returns the name it got: its first words, made different from `taken`
    /// (skills) and from the prompts already here. The same text is not kept twice.
    pub fn add(&mut self, text: &str, taken: impl Fn(&str) -> bool) -> String {
        if let Some(p) = self.0.iter().find(|p| p.text == text) {
            return p.name.clone();
        }
        let base = name_for(text);
        let free = |n: &str| !taken(n) && !self.0.iter().any(|p| p.name == n);
        let name = std::iter::once(base.clone())
            .chain((2..).map(|i| format!("{base}-{i}")))
            .find(|n| free(n))
            .unwrap_or(base);
        self.0.push(Prompt {
            name: name.clone(),
            text: text.to_string(),
        });
        name
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|p| p.name != name);
    }
}

/// `Write tests for this file, please` becomes `write-tests-for-this`.
fn name_for(text: &str) -> String {
    let mut name = String::new();
    let words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    for word in words.take(4) {
        let next = word.to_lowercase();
        if !name.is_empty() && name.chars().count() + next.chars().count() >= NAME_MAX {
            break;
        }
        if !name.is_empty() {
            name.push('-');
        }
        name.extend(next.chars().take(NAME_MAX));
    }
    if name.is_empty() {
        "prompt".into()
    } else {
        name
    }
}

/// Going through the earlier messages of a chat in the message box, like in a shell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recall {
    /// How many messages back, and what was put in the box for it.
    at: Option<(usize, String)>,
}

impl Recall {
    /// What the box should show after Up (`back`) or Down. `sent`: the messages, newest last.
    /// `None` when the key is not ours: something else is written there.
    pub fn step(&mut self, back: bool, box_text: &str, sent: &[String]) -> Option<String> {
        let now = match &self.at {
            Some((n, shown)) if shown == box_text => Some(*n),
            _ => None,
        };
        if now.is_none() && !(box_text.is_empty() && back) {
            self.at = None;
            return None;
        }
        // The same message twice in a row is one step.
        let mut list: Vec<&String> = sent.iter().rev().collect();
        list.dedup();
        let next = match (now, back) {
            (None, _) => 0,
            (Some(n), true) => (n + 1).min(list.len().saturating_sub(1)),
            (Some(0), false) => {
                self.at = None;
                return Some(String::new());
            }
            (Some(n), false) => n - 1,
        };
        let text = list.get(next)?.to_string();
        self.at = Some((next, text.clone()));
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_each_folder_once() {
        let files = ["/w/a/b/x.rs", "/w/a/y.rs", "/w/z.rs", "/other/q.rs"].map(PathBuf::from);
        assert_eq!(
            folders_of(&files, Path::new("/w")),
            [PathBuf::from("/w/a"), PathBuf::from("/w/a/b")]
        );
    }

    #[test]
    fn a_block_survives_fences_inside() {
        assert_eq!(block("rs", "a\n"), "```rs\na\n```");
        assert_eq!(block("", "```\nx\n```"), "````\n```\nx\n```\n````");
    }

    #[test]
    fn text_goes_in_as_its_own_paragraph() {
        let (text, at) = put_in("see @dif now", 4, 8, "BLOCK");
        assert_eq!(text, "see\n\nBLOCK\n\nnow");
        assert_eq!(&text[at..], "now");
        assert_eq!(put_in("@d", 0, 2, "B"), ("B\n\n".into(), 3));
        assert_eq!(put_in("é", 1, 1, "B").0, "é");
    }

    #[test]
    fn takes_the_end_of_the_terminal() {
        let lines = ["", "a", "", "b", "c", "", ""].map(String::from);
        assert_eq!(last_output(&lines, 100), "a\n\nb\nc");
        assert_eq!(last_output(&lines, 2), "b\nc");
        assert_eq!(last_output(&lines, 3), "b\nc");
        assert_eq!(last_output(&[], 3), "");
    }

    #[test]
    fn prompts_get_a_name_and_come_back() {
        let mut p = Prompts::default();
        assert_eq!(
            p.add("Write tests for this file!", |_| false),
            "write-tests-for-this"
        );
        assert_eq!(
            p.add("write tests for this one", |_| false),
            "write-tests-for-this-2"
        );
        assert_eq!(
            p.add("Write tests for this file!", |_| false),
            "write-tests-for-this"
        );
        assert_eq!(p.add("Review", |n| n == "review"), "review-2");
        assert_eq!(p.add("?!", |_| false), "prompt");
        assert_eq!(Prompts::from_json(&p.to_json()), p);
        p.remove("prompt");
        assert_eq!(p.0.len(), 3);
        assert_eq!(Prompts::from_json("[{\"name\":1}]"), Prompts::default());
        assert_eq!(Prompts::from_json("nonsense"), Prompts::default());
    }

    #[test]
    fn up_and_down_go_through_earlier_messages() {
        let sent = ["one", "two", "two", "three"].map(String::from);
        let mut r = Recall::default();
        assert_eq!(r.step(true, "", &sent).as_deref(), Some("three"));
        assert_eq!(r.step(true, "three", &sent).as_deref(), Some("two"));
        assert_eq!(r.step(true, "two", &sent).as_deref(), Some("one"));
        assert_eq!(r.step(true, "one", &sent).as_deref(), Some("one"));
        assert_eq!(r.step(false, "one", &sent).as_deref(), Some("two"));
        assert_eq!(r.step(false, "two", &sent).as_deref(), Some("three"));
        assert_eq!(r.step(false, "three", &sent).as_deref(), Some(""));
        // Down in an empty box, and anything the user wrote or changed, is left alone.
        assert_eq!(r.step(false, "", &sent), None);
        assert_eq!(r.step(true, "", &sent).as_deref(), Some("three"));
        assert_eq!(r.step(true, "three!", &sent), None);
        assert_eq!(r.step(true, "mine", &sent), None);
        assert_eq!(r.step(true, "", &[]), None);
    }
}
