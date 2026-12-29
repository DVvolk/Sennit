//! What a file edit in the chat shows of itself: the changed lines, with the colors of the
//! code. Works on the text kept with the call, lines that each start with ' ', '+' or '-'.
use crate::workspace::language_name;
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_kit::component::input::Rope;
use gpui_kit::HighlightStyle;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// Lines shown of a folded edit.
const FOLDED: usize = 8;
/// Most lines that are drawn of an open one. Copying takes all.
const OPEN: usize = 400;
/// Most characters drawn of a line.
const MAX_CHARS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Added,
    Removed,
    Same,
    /// Not code: says that a part was left out.
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub mark: Mark,
    pub text: String,
}

/// The colored pieces of each line, none for a line without any.
pub type Colors = Vec<Vec<(Range<usize>, HighlightStyle)>>;

pub struct EditPreview {
    pub path: String,
    /// As it was kept, for copying.
    pub diff: String,
    pub lines: Arc<Vec<Line>>,
    /// Lines added and removed; not known when a part of the change was left out.
    pub counts: Option<(usize, usize)>,
    pub colors: Colors,
    /// The theme `colors` are from, or are being worked out for.
    pub theme: Option<Arc<HighlightTheme>>,
}

impl EditPreview {
    /// `None` when nothing is known about what changed.
    pub fn new(path: &str, diff: &str) -> Option<Self> {
        let lines = parse(diff);
        let of = |mark| lines.iter().filter(|l| l.mark == mark).count();
        let (added, removed, gaps) = (of(Mark::Added), of(Mark::Removed), of(Mark::Gap));
        (added + removed > 0).then(|| Self {
            path: path.into(),
            diff: diff.into(),
            counts: (gaps == 0).then_some((added, removed)),
            lines: Arc::new(lines),
            colors: Vec::new(),
            theme: None,
        })
    }

    /// The lines to draw.
    pub fn shown(&self, open: bool) -> Range<usize> {
        if open {
            return 0..self.lines.len().min(OPEN);
        }
        // One line before the change tells where it is; the others can wait.
        let first = self.lines.iter().position(|l| l.mark != Mark::Same);
        let from = first.unwrap_or(0).saturating_sub(1);
        // Rather more before it than an empty place after it.
        let from = from.min(self.lines.len().saturating_sub(FOLDED));
        from..self.lines.len().min(from + FOLDED)
    }
}

fn parse(diff: &str) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut cut = false;
    for l in diff.lines() {
        let mark = match l.chars().next() {
            // `agents::tool_text` puts this in the middle of a long text, between empty lines.
            Some('…') => {
                while lines.last().is_some_and(|l| l.text.is_empty()) {
                    lines.pop();
                }
                cut = true;
                Mark::Gap
            }
            None if cut => continue,
            // It goes on somewhere in a line, so that one starts with anything.
            _ if cut => {
                cut = false;
                continue;
            }
            Some('+') => Mark::Added,
            Some('-') => Mark::Removed,
            // "\ No newline at end of file"
            Some('\\') => continue,
            _ => Mark::Same,
        };
        let text = if mark == Mark::Gap {
            l
        } else {
            l.get(1..).unwrap_or("")
        };
        let mut text = text.replace('\t', "    ");
        if let Some((end, _)) = text.char_indices().nth(MAX_CHARS) {
            text.truncate(end);
            text.push('…');
        }
        lines.push(Line { mark, text });
    }
    lines
}

/// The colors of the code, for a file of this name. Takes a moment for a long change.
pub fn colors(path: &str, lines: &[Line], theme: &HighlightTheme) -> Colors {
    let mut colors: Colors = vec![Vec::new(); lines.len()];
    let lang = language_name(Path::new(path));
    if lang == "text" {
        return colors;
    }
    // The file before and after are each code that can be read; the two mixed are not.
    for (side, keep) in [
        (Mark::Removed, [Mark::Removed, Mark::Same]),
        (Mark::Added, [Mark::Added, Mark::Same]),
    ] {
        if side == Mark::Removed && lines.iter().all(|l| l.mark != side) {
            continue;
        }
        let mut code = String::new();
        let mut starts = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            if keep.contains(&l.mark) {
                starts.push((i, code.len()));
                code.push_str(&l.text);
                code.push('\n');
            }
        }
        let mut highlighter = SyntaxHighlighter::new(lang);
        highlighter.update(None, &Rope::from_str(&code), None);
        let styles = highlighter.styles(&(0..code.len()), theme);
        let mut next = 0;
        for (i, start) in starts {
            let end = start + lines[i].text.len();
            while styles.get(next).is_some_and(|(r, _)| r.end <= start) {
                next += 1;
            }
            colors[i] = styles[next..]
                .iter()
                .take_while(|(r, _)| r.start < end)
                .map(|(r, s)| (r.start.max(start) - start..r.end.min(end) - start, *s))
                .filter(|(r, s)| !r.is_empty() && *s != HighlightStyle::default())
                .collect();
        }
    }
    colors
}

/// The name of a file and the folder it is in, seen from `folder`.
pub fn name_and_folder(path: &str, folder: &Path) -> (String, String) {
    let rel = Path::new(path).strip_prefix(folder).ok();
    let rel = rel.map_or(path.into(), |p| p.to_string_lossy().into_owned());
    match rel.rsplit_once(['/', '\\']) {
        Some((dir, name)) if !name.is_empty() => (name.into(), dir.into()),
        _ => (rel, String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(diff: &str) -> EditPreview {
        EditPreview::new("/w/a.rs", diff).unwrap()
    }

    #[test]
    fn reads_the_lines_of_a_change() {
        let p = of(" a\n-\tb\n+c\n+\n\\ No newline at end of file");
        let lines: Vec<(Mark, &str)> = p.lines.iter().map(|l| (l.mark, &*l.text)).collect();
        assert_eq!(
            lines,
            [
                (Mark::Same, "a"),
                (Mark::Removed, "    b"),
                (Mark::Added, "c"),
                (Mark::Added, "")
            ]
        );
        assert_eq!(p.counts, Some((2, 1)));
        assert!(EditPreview::new("a", "").is_none());
        assert!(EditPreview::new("a", " same").is_none());
        let long = of(&format!("+{}", "é".repeat(900)));
        assert_eq!(long.lines[0].text.chars().count(), MAX_CHARS + 1);
    }

    #[test]
    fn a_change_that_was_cut_says_so() {
        let line = "+let teas = 1;\n";
        let p = of(&agents::tool_text(&line.repeat(5000)));
        assert_eq!(p.counts, None);
        let gaps = p.lines.iter().filter(|l| l.mark == Mark::Gap).count();
        assert_eq!(gaps, 1);
        // The part after it starts in the middle of a line, which is not shown as another one.
        let at = p.lines.iter().position(|l| l.mark == Mark::Gap).unwrap();
        assert_eq!(p.lines[at + 1].mark, Mark::Added);
        assert_eq!(p.lines[at + 1].text, "let teas = 1;");
    }

    #[test]
    fn a_folded_change_starts_where_it_changes() {
        let p = of(&format!(" a\n b\n c\n-d\n{}", "+e\n".repeat(20)));
        assert_eq!(p.shown(false), 2..10);
        assert_eq!(p.shown(true), 0..24);
        assert_eq!(of("+a\n+b").shown(false), 0..2);
        // Short enough to show whole.
        assert_eq!(of(" a\n b\n c\n+d").shown(false), 0..4);
        let long = of(&"+e\n".repeat(900));
        assert_eq!(long.shown(true).len(), OPEN);
    }

    #[test]
    fn both_sides_of_a_change_are_colored() {
        let theme = HighlightTheme::default_dark();
        let keyword = theme.style("keyword").and_then(|s| s.color);
        let p = of(" fn é() {\n-    return 1;\n+    let x = 2;\n }");
        let colors = colors("/w/a.rs", &p.lines, &theme);
        let of = |line: usize, word: &str| {
            let at = p.lines[line].text.find(word).unwrap();
            let piece = colors[line].iter().find(|(r, _)| r.contains(&at));
            piece.and_then(|(_, s)| s.color)
        };
        assert!(keyword.is_some());
        assert_eq!(of(0, "fn"), keyword);
        assert_eq!(of(1, "return"), keyword);
        assert_eq!(of(2, "let"), keyword);
        for (l, pieces) in p.lines.iter().zip(&colors) {
            assert!(pieces.iter().all(|(r, _)| l.text.get(r.clone()).is_some()));
        }
        let plain = super::colors("/w/a.unknown", &p.lines, &theme);
        assert!(plain.iter().all(|c| c.is_empty()));
    }

    #[test]
    fn files_are_named_from_the_folder_of_the_chat() {
        let of = |p: &str| name_and_folder(p, Path::new("/w"));
        assert_eq!(of("/w/src/a.rs"), ("a.rs".into(), "src".into()));
        assert_eq!(of("/w/a.rs"), ("a.rs".into(), String::new()));
        assert_eq!(of("/else/a.rs"), ("a.rs".into(), "/else".into()));
        assert_eq!(of("b.rs"), ("b.rs".into(), String::new()));
    }
}
