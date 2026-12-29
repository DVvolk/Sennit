//! Puts a code block from a reply where it belongs in a file: over the lines it is a new
//! version of. The user sees the result before anything changes.

/// Most cells of the comparison table, so a huge file cannot stall the app.
const MAX_CELLS: usize = 12_000_000;
/// How much of the block has to be found in the file before we trust the place.
const ENOUGH: f32 = 0.3;

/// Why a block could not be placed, for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// `// ... existing code ...`: putting it in would delete what it stands for.
    LeavesOut,
    NotFound,
    PatchDoesNotFit,
    TooBig,
    Same,
}

impl Trouble {
    pub fn message(self) -> &'static str {
        match self {
            Trouble::LeavesOut => {
                "This block leaves parts of the code out (“...”), so it cannot be applied as it is. \
                 Ask for the full version, or let the agent make the change."
            }
            Trouble::NotFound => {
                "Nothing in this file looks like the block. Put the cursor where it should go and \
                 use “Insert at cursor”."
            }
            Trouble::PatchDoesNotFit => "This patch does not fit the file as it is now.",
            Trouble::TooBig => "This file is too big to find the place in.",
            Trouble::Same => "The file already has this code.",
        }
    }
}

/// A line that stands for code that was left out.
fn stands_for_more(line: &str) -> bool {
    let text = line.trim();
    let bare = text
        .trim_start_matches(['/', '#', '-', '*', '<', '!', ';', '{', ' '])
        .trim_end_matches(['*', '/', '-', '>', '}', ' ']);
    let dots = |s: &str| s.starts_with("...") || s.starts_with('…');
    // `...` alone is real code in Python stubs; there it follows a colon on its own line.
    (dots(bare) && bare.len() < text.len())
        || (dots(bare) && bare.chars().any(char::is_alphabetic) && !bare.contains(['(', ')', ',']))
}

/// How much a line says. Closing brackets are everywhere and prove little.
fn weight(line: &str) -> f32 {
    match line.chars().filter(|c| c.is_alphanumeric()).count() {
        0 => 0.1,
        1..=3 => 0.4,
        _ => 1.0,
    }
}

/// How alike two different lines are, from the characters they share at both ends: 0 to 1.
fn alike(a: &str, b: &str) -> f32 {
    let start = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
    let (n, m) = (a.chars().count(), b.chars().count());
    let end = a
        .chars()
        .rev()
        .zip(b.chars().rev())
        .take(n.min(m) - start.min(n.min(m)))
        .take_while(|(a, b)| a == b)
        .count();
    2. * (start + end) as f32 / (n + m).max(1) as f32
}

/// Where in a file a block goes.
struct Region {
    from: usize,
    to: usize,
    /// A line of the block and a line of the file that are the same.
    pair: Option<(usize, usize)>,
}

/// The lines of `file` that `code` is a new version of.
fn region(file: &[&str], code: &[&str]) -> Result<Region, Trouble> {
    let (n, m) = (code.len(), file.len());
    if n.saturating_mul(m) > MAX_CELLS {
        return Err(Trouble::TooBig);
    }
    let code_t: Vec<&str> = code.iter().map(|l| l.trim()).collect();
    let file_t: Vec<&str> = file.iter().map(|l| l.trim()).collect();
    // The whole block against any stretch of the file. Every cell keeps its best score, the
    // file line the stretch starts at, how much was really found and one equal pair.
    #[derive(Clone, Copy)]
    struct Cell {
        score: f32,
        found: f32,
        from: usize,
        pair: Option<(usize, usize)>,
    }
    let start = |from| Cell {
        score: 0.,
        found: 0.,
        from,
        pair: None,
    };
    const LEFT_OUT: f32 = 0.25;
    const NEW: f32 = 0.15;
    let mut above: Vec<Cell> = (0..=m).map(start).collect();
    for (i, line) in code_t.iter().enumerate() {
        let w = weight(line);
        let mut row = Vec::with_capacity(m + 1);
        row.push(Cell {
            score: above[0].score - NEW,
            ..above[0]
        });
        for j in 0..m {
            let mut best = Cell {
                score: above[j + 1].score - NEW,
                ..above[j + 1]
            };
            let left: Cell = row[j];
            if left.score - LEFT_OUT > best.score {
                best = Cell {
                    score: left.score - LEFT_OUT,
                    ..left
                };
            }
            let diagonal = above[j];
            if *line == file_t[j] {
                let score = diagonal.score + w;
                if score > best.score {
                    best = Cell {
                        score,
                        found: diagonal.found + w,
                        from: diagonal.from,
                        pair: diagonal.pair.or((w >= 0.4).then_some((i, j))),
                    };
                }
            } else {
                let near = alike(line, file_t[j]);
                if near >= 0.5 {
                    let score = diagonal.score + w * near * 0.7;
                    if score > best.score {
                        best = Cell {
                            score,
                            found: diagonal.found + w * near * 0.7,
                            ..diagonal
                        };
                    }
                }
            }
            row.push(best);
        }
        above = row;
    }
    let (end, best) = above
        .iter()
        .enumerate()
        .max_by(|(ia, a), (ib, b)| a.score.total_cmp(&b.score).then(ib.cmp(ia)))
        .ok_or(Trouble::NotFound)?;
    let all: f32 = code_t.iter().map(|l| weight(l)).sum();
    if best.score <= 0. || best.found < all * ENOUGH || best.from >= end {
        return Err(Trouble::NotFound);
    }
    Ok(Region {
        from: best.from,
        to: end,
        pair: best.pair,
    })
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// `code` indented like the file, going by one line that is in both.
fn indented_like(code: &[&str], pair: Option<(usize, usize)>, file: &[&str]) -> Vec<String> {
    let as_is = || code.iter().map(|l| l.to_string()).collect();
    let Some((ours, theirs)) = pair.map(|(i, j)| (indent_of(code[i]), indent_of(file[j]))) else {
        return as_is();
    };
    if let Some(extra) = theirs.strip_suffix(ours).filter(|e| !e.is_empty()) {
        code.iter()
            .map(|l| match l.trim().is_empty() {
                true => String::new(),
                false => format!("{extra}{l}"),
            })
            .collect()
    } else if let Some(extra) = ours.strip_suffix(theirs).filter(|e| !e.is_empty()) {
        code.iter()
            .map(|l| l.strip_prefix(extra).unwrap_or(l).to_string())
            .collect()
    } else {
        as_is()
    }
}

fn is_patch(lang: &str, code: &str) -> bool {
    matches!(lang, "diff" | "patch")
        || code.lines().any(|l| l.starts_with("@@ ")) && code.contains("\n+")
}

/// The file after the patch `code`: its hunks are looked for by their text, as agents get the
/// line numbers wrong.
fn patched<'a>(file: &[&'a str], code: &'a str) -> Result<Vec<String>, Trouble> {
    let mut hunks: Vec<(Vec<&str>, Vec<&str>)> = Vec::new();
    let mut open = true;
    for l in code.lines() {
        if l.starts_with("@@") {
            open = true;
            continue;
        }
        let header = [
            "--- ",
            "+++ ",
            "diff ",
            "index ",
            "new file",
            "\\ No newline",
        ];
        if header.iter().any(|h| l.starts_with(h)) {
            open = true;
            continue;
        }
        if open {
            hunks.push(Default::default());
            open = false;
        }
        let Some((old, new)) = hunks.last_mut() else {
            continue;
        };
        if let Some(l) = l.strip_prefix('+') {
            new.push(l);
        } else if let Some(l) = l.strip_prefix('-') {
            old.push(l);
        } else {
            let l = l.strip_prefix(' ').unwrap_or(l);
            old.push(l);
            new.push(l);
        }
    }
    let mut out: Vec<String> = file.iter().map(|l| l.to_string()).collect();
    let mut done = false;
    let mut from = 0;
    for (old, new) in hunks {
        if old == new {
            continue;
        }
        if old.is_empty() {
            if out.iter().all(|l| l.is_empty()) {
                out = new.iter().map(|l| l.to_string()).collect();
                done = true;
                continue;
            }
            return Err(Trouble::PatchDoesNotFit);
        }
        let fits = |i: usize| {
            out[i..]
                .iter()
                .zip(&old)
                .all(|(a, b)| a.trim_end() == b.trim_end())
        };
        let last = (out.len() + 1).saturating_sub(old.len());
        // Hunks come in order; an earlier place is only the second choice.
        let i = (from.min(last)..last)
            .chain(0..from.min(last))
            .find(|i| fits(*i))
            .ok_or(Trouble::PatchDoesNotFit)?;
        out.splice(i..i + old.len(), new.iter().map(|l| l.to_string()));
        from = i + new.len();
        done = true;
    }
    done.then_some(out).ok_or(Trouble::PatchDoesNotFit)
}

/// `file` with the code block in its place.
pub fn apply(file: &str, code: &str, lang: &str) -> Result<String, Trouble> {
    let crlf = file.contains("\r\n");
    let plain = file.replace("\r\n", "\n");
    let code = code.replace("\r\n", "\n");
    let ends = plain.ends_with('\n') || plain.is_empty();
    let lines: Vec<&str> = plain.lines().collect();
    let new: Vec<String> = if is_patch(lang, &code) {
        patched(&lines, &code)?
    } else {
        let code: Vec<&str> = code.trim_matches('\n').lines().collect();
        if code.iter().any(|l| stands_for_more(l)) {
            return Err(Trouble::LeavesOut);
        }
        if plain.trim().is_empty() {
            code.iter().map(|l| l.to_string()).collect()
        } else {
            let Region { from, to, pair } = region(&lines, &code)?;
            let fitted = indented_like(&code, pair, &lines);
            let mut out: Vec<String> = lines[..from].iter().map(|l| l.to_string()).collect();
            out.extend(fitted);
            out.extend(lines[to..].iter().map(|l| l.to_string()));
            out
        }
    };
    let mut text = new.join("\n");
    if ends {
        text.push('\n');
    }
    if text == plain {
        return Err(Trouble::Same);
    }
    Ok(if crlf {
        text.replace('\n', "\r\n")
    } else {
        text
    })
}

/// The change from `old` to `new` as a patch with one hunk, for the diff viewer.
pub fn patch(name: &str, old: &str, new: &str) -> String {
    const AROUND: usize = 3;
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let tail = a[same..]
        .iter()
        .rev()
        .zip(b[same..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let from = same.saturating_sub(AROUND);
    let (a_end, b_end) = (a.len() - tail, b.len() - tail);
    let after = tail.min(AROUND);
    let start = |len: usize| if len == 0 { 0 } else { from + 1 };
    let (a_len, b_len) = (a_end + after - from, b_end + after - from);
    let mut out = format!(
        "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -{},{a_len} +{},{b_len} @@\n",
        start(a_len),
        start(b_len),
    );
    let mut put = |sign: char, lines: &[&str]| {
        for l in lines {
            out.push(sign);
            out.push_str(l);
            out.push('\n');
        }
    };
    put(' ', &a[from..same]);
    // Lines that stay in between are shown as such, or a small change would look like a big one.
    let (mut i, mut j) = (same, same);
    while i < a_end || j < b_end {
        let next = (i..a_end).find_map(|x| {
            let near = &b[j..b_end];
            near.iter()
                .position(|l| *l == a[x] && weight(l) >= 0.4)
                .map(|y| (x, j + y))
        });
        let (mut x, mut y) = next.unwrap_or((a_end, b_end));
        // The brackets and empty lines before it stayed as well.
        while next.is_some() && x > i && y > j && a[x - 1] == b[y - 1] {
            (x, y) = (x - 1, y - 1);
        }
        put('-', &a[i..x]);
        put('+', &b[j..y]);
        (i, j) = (x, y);
        while i < a_end && j < b_end && a[i] == b[j] {
            put(' ', &a[i..i + 1]);
            (i, j) = (i + 1, j + 1);
        }
    }
    put(' ', &a[a_end..a_end + after]);
    out
}

/// The commands in a shell block, ready to run: without the `$ ` some replies put before them,
/// and without control characters, which a terminal would act on.
pub fn commands(code: &str) -> String {
    let prompts = code.lines().any(|l| l.starts_with("$ "));
    let lines = code.lines().filter_map(|l| match l.strip_prefix("$ ") {
        Some(command) => Some(command),
        // What follows a command there is its output.
        None => (!prompts).then_some(l),
    });
    let text = lines.collect::<Vec<_>>().join("\n");
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect::<String>()
        .trim()
        .to_string()
}

/// Whether a block in this language is something to run rather than to put in a file.
pub fn is_shell(lang: &str) -> bool {
    matches!(
        lang,
        "bash"
            | "sh"
            | "shell"
            | "zsh"
            | "fish"
            | "console"
            | "shell-session"
            | "powershell"
            | "ps1"
            | "pwsh"
            | "bat"
            | "cmd"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str =
        "use x;\n\nfn one() {\n    a();\n    b();\n}\n\nfn two() {\n    a();\n    c();\n}\n";

    #[test]
    fn replaces_the_function_it_is_a_new_version_of() {
        let new = apply(FILE, "fn two() {\n    a();\n    d();\n    c();\n}", "rust").unwrap();
        assert_eq!(new, FILE.replace("    c();", "    d();\n    c();"));
        // Also with another signature.
        let new = apply(FILE, "fn two(n: u8) {\n    a();\n    c();\n}\n", "rust").unwrap();
        assert_eq!(new, FILE.replace("fn two()", "fn two(n: u8)"));
    }

    #[test]
    fn takes_over_the_indentation() {
        let file =
            "class A:\n    def f(self):\n        return 1\n\n    def g(self):\n        return 2\n";
        let new = apply(file, "def g(self):\n    x = 3\n    return 2", "python").unwrap();
        assert_eq!(
            new,
            file.replace("        return 2", "        x = 3\n        return 2")
        );
    }

    #[test]
    fn a_whole_file_replaces_the_file() {
        let new = FILE.replace("use x;", "use y;").replace("b();", "bb();");
        assert_eq!(apply(FILE, &new, "rust").unwrap(), new);
        assert_eq!(apply("", "a\nb", "").unwrap(), "a\nb\n");
    }

    #[test]
    fn says_why_it_cannot() {
        let no = |code: &str, lang: &str| apply(FILE, code, lang).unwrap_err();
        assert_eq!(
            no("fn two() {\n    // ... existing code ...\n}", ""),
            Trouble::LeavesOut
        );
        assert_eq!(no("SELECT name FROM teas;", "sql"), Trouble::NotFound);
        assert_eq!(no("fn two() {\n    a();\n    c();\n}", ""), Trouble::Same);
        assert_eq!(
            no("@@ -1 +1 @@\n-nope\n+x", "diff"),
            Trouble::PatchDoesNotFit
        );
    }

    #[test]
    fn a_stub_or_spread_leaves_nothing_out() {
        assert!(!stands_for_more("    ..."));
        assert!(!stands_for_more("  ...props,"));
        assert!(!stands_for_more("f(...args)"));
        assert!(stands_for_more("// ..."));
        assert!(stands_for_more("  # … rest of the code"));
        assert!(stands_for_more("... existing code ..."));
    }

    #[test]
    fn applies_a_patch_with_wrong_line_numbers() {
        let code = "--- a/x.rs\n+++ b/x.rs\n@@ -90,3 +90,3 @@\n fn two() {\n-    a();\n+    z();\n     c();";
        assert_eq!(
            apply(FILE, code, "diff").unwrap(),
            FILE.replace("    a();\n    c();", "    z();\n    c();")
        );
    }

    #[test]
    fn keeps_windows_line_ends() {
        let file = FILE.replace('\n', "\r\n");
        let new = apply(&file, "fn one() {\n    a();\n    q();\n    b();\n}", "").unwrap();
        assert_eq!(new, file.replace("    b();", "    q();\r\n    b();"));
    }

    #[test]
    fn the_patch_shows_only_what_changed() {
        let new = FILE.replace("b();", "e();").replace("c();", "d();");
        assert_eq!(
            patch("x.rs", FILE, &new),
            "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -2,10 +2,10 @@\n \n fn one() {\n     \
             a();\n-    b();\n+    e();\n }\n \n fn two() {\n     a();\n-    c();\n+    d();\n }\n"
        );
    }

    #[test]
    fn commands_lose_prompts_and_control_characters() {
        assert_eq!(commands("$ ls\na b\n$ pwd\n"), "ls\npwd");
        assert_eq!(commands("ls\npwd\n"), "ls\npwd");
        assert_eq!(commands("echo \u{1b}[31mx"), "echo [31mx");
    }
}
