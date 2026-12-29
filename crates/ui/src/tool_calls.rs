//! What the chat says about tool calls: which kind a call is, a line for a whole group of
//! them, and what the agent is doing right now. Works on the stored lines ("Bash make"), which
//! start with a word per kind that differs a little between the CLIs.
use std::collections::HashSet;
use std::time::Duration;

/// The start of the line about a stretch of thinking.
const THOUGHT: &str = "Thought for ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Read,
    Change,
    Shell,
    Search,
    Web,
    Subagent,
    Todo,
    Thought,
    Other,
}

impl Kind {
    pub fn of(line: &str) -> Self {
        if line.starts_with(THOUGHT) {
            return Kind::Thought;
        }
        match line.split_whitespace().next().unwrap_or("") {
            "Read" => Kind::Read,
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "Create" | "Delete" => Kind::Change,
            "Bash" | "PowerShell" | "Shell" | "Run" => Kind::Shell,
            "Grep" | "Glob" | "LS" | "Ls" | "Search" | "WebSearch" => Kind::Search,
            "WebFetch" => Kind::Web,
            "Agent" | "Task" => Kind::Subagent,
            "To-do" => Kind::Todo,
            _ => Kind::Other,
        }
    }

    /// `n` calls of this kind, in the past tense.
    fn count(self, n: usize) -> String {
        let of = |verb: &str, one: &str, many: &str| match n {
            1 => format!("{verb} 1 {one}"),
            n => format!("{verb} {n} {many}"),
        };
        match self {
            Kind::Read => of("read", "file", "files"),
            Kind::Change => of("changed", "file", "files"),
            Kind::Shell => of("ran", "command", "commands"),
            Kind::Search => of("searched", "time", "times"),
            Kind::Web => of("opened", "web page", "web pages"),
            Kind::Subagent => of("started", "subagent", "subagents"),
            Kind::Todo => "updated the to-do list".into(),
            Kind::Thought => "thought about it".into(),
            Kind::Other => of("used", "other tool", "other tools"),
        }
    }
}

/// What a group of calls did: "Read 6 files, ran 2 commands". Files count once, however often
/// they were read or changed.
pub fn summarize<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut seen = HashSet::new();
    let mut counts: Vec<(Kind, usize)> = Vec::new();
    for line in lines {
        let kind = Kind::of(line);
        let files = matches!(kind, Kind::Read | Kind::Change);
        let new = !files || seen.insert((kind, line.split_once(' ').map_or("", |(_, f)| f)));
        match counts.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, n)) => *n += usize::from(new),
            None => counts.push((kind, 1)),
        }
    }
    // Thinking goes with everything, so it only counts where there is nothing else.
    if counts.len() > 1 {
        counts.retain(|(k, _)| *k != Kind::Thought);
    }
    let parts: Vec<String> = counts.into_iter().map(|(k, n)| k.count(n)).collect();
    let text = parts.join(", ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

/// What the agent does while the call of `line` runs.
pub fn doing(line: &str) -> String {
    let rest = line.split_once(' ').map_or("", |(_, rest)| rest);
    let verb = match Kind::of(line) {
        _ if rest.is_empty() => return format!("{line}…"),
        Kind::Read => "Reading",
        Kind::Change => "Changing",
        Kind::Shell => "Running",
        Kind::Search => "Searching for",
        Kind::Web => "Opening",
        Kind::Subagent => "Subagent:",
        Kind::Todo => return "Updating the to-do list…".into(),
        Kind::Thought | Kind::Other => return format!("{line}…"),
    };
    format!("{verb} {rest}…")
}

/// The line for a stretch of thinking that took this long.
pub fn thought_line(took: Duration) -> String {
    format!("{THOUGHT}{}", seconds(took.max(Duration::from_secs(1))))
}

/// "4s", "1m 12s", "2h 03m".
pub fn seconds(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, _) => format!("{h}h {m:02}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_says_what_it_did() {
        let of = |lines: &[&str]| summarize(lines.iter().copied());
        assert_eq!(
            of(&[
                "Thought for 3s",
                "Read a.rs",
                "Read b.rs",
                "Read a.rs",
                "Bash make (failed)",
                "Edit a.rs"
            ]),
            "Read 2 files, ran 1 command, changed 1 file"
        );
        assert_eq!(
            of(&["Thought for 3s", "Thought for 1s"]),
            "Thought about it"
        );
        assert_eq!(
            of(&["shop: find", "Run ls", "Shell ls"]),
            "Used 1 other tool, ran 2 commands"
        );
        assert_eq!(of(&[]), "");
    }

    #[test]
    fn says_what_the_agent_does_now() {
        assert_eq!(doing("Bash cargo test"), "Running cargo test…");
        assert_eq!(doing("Read a b.txt"), "Reading a b.txt…");
        assert_eq!(doing("Skill"), "Skill…");
        assert_eq!(doing("shop: find"), "shop: find…");
    }

    #[test]
    fn durations_are_short() {
        let of = |s| seconds(Duration::from_secs(s));
        assert_eq!([of(4), of(72), of(7380)], ["4s", "1m 12s", "2h 03m"]);
        assert_eq!(thought_line(Duration::from_millis(200)), "Thought for 1s");
        assert_eq!(Kind::of(&thought_line(Duration::ZERO)), Kind::Thought);
    }
}
