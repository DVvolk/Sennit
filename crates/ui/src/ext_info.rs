//! What extensions' modules answer about an open file: the requests, made off the UI thread,
//! and hover text as the editor shows it.
use crate::bridge;
use extensions::{CallContext, Definition, HoverText, PositionRequest, Runtime};
use gpui_kit::component::{Rope, RopeExt};
use lsp_types::{Hover, HoverContents, MarkedString, MarkupContent, MarkupKind};
use std::path::PathBuf;
use std::sync::Arc;

/// Longer lines (minified files) are not sent to extensions for hover and definitions.
const MAX_LINE: usize = 16 * 1024;

/// The extensions that answer one kind of question about one open file.
#[derive(Clone)]
pub struct ExtSource {
    pub language: String,
    pub path: String,
    pub runtime: Arc<Runtime>,
    /// Extensions whose modules answer for this language.
    pub modules: Vec<String>,
    /// Whether any of them may read the document (so it is worth copying it per request).
    pub needs_doc: bool,
    /// The open folder, if it is on this computer.
    pub workspace: Option<PathBuf>,
}

/// The identifier around `at` (bytes), or just before it.
fn word_around(line: &str, at: usize) -> &str {
    let at = line.floor_char_boundary(at);
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let start = line[..at]
        .rfind(|c| !part(c))
        .map_or(0, |i| line.ceil_char_boundary(i + 1));
    let end = line[at..].find(|c| !part(c)).map_or(line.len(), |i| at + i);
    &line[start..end]
}

impl ExtSource {
    pub fn context(&self, text: &Rope) -> CallContext {
        CallContext {
            language: self.language.clone(),
            path: Some(self.path.clone()),
            doc_text: self.needs_doc.then(|| Arc::from(text.to_string())),
            workspace_root: self.workspace.clone(),
        }
    }

    fn request(&self, text: &Rope, offset: usize) -> Option<PositionRequest> {
        let pos = text.offset_to_position(offset);
        let line = text.slice_line(pos.line as usize);
        if line.len() > MAX_LINE {
            return None;
        }
        let line_text = line.to_string();
        let at = offset.saturating_sub(text.line_start_offset(pos.line as usize));
        Some(PositionRequest {
            language: self.language.clone(),
            word: word_around(&line_text, at).to_string(),
            line_text,
            line: pos.line,
            column: pos.character,
            path: Some(self.path.clone()),
        })
    }

    /// What the extensions show about a position, as Markdown.
    pub async fn hover(self, text: Rope, offset: usize) -> Option<String> {
        let shown = blocking(move || {
            let req = self.request(&text, offset)?;
            let ctx = self.context(&text);
            // A failing extension is skipped (and counted towards its switch-off).
            let answers = self.modules.iter().filter_map(|id| {
                let answer = self.runtime.hover(id, &req, ctx.clone()).ok()??;
                Some(hover_markdown(&answer, &self.language))
            });
            Some(answers.collect::<Vec<_>>().join(RULE))
        });
        shown.await.filter(|s| !s.is_empty())
    }

    /// Where the first extension that knows says the name at a position is defined.
    pub async fn definition(self, text: Rope, offset: usize) -> Option<Definition> {
        blocking(move || {
            let req = self.request(&text, offset)?;
            let ctx = self.context(&text);
            self.modules.iter().find_map(|id| {
                let answer = self.runtime.definition(id, &req, ctx.clone());
                answer.ok().flatten()
            })
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    bridge::run(async move { tokio::task::spawn_blocking(f).await.ok().flatten() })
        .await
        .ok()
        .flatten()
}

/// Between the answers of several sources.
const RULE: &str = "\n\n---\n\n";

/// The Markdown for an answer. What the extension wrote stays plain text: a link or a picture
/// could carry the user's code to a server.
fn hover_markdown(h: &HoverText, language: &str) -> String {
    let mut out = String::new();
    if !h.code.is_empty() {
        // A longer fence than any row of backticks inside, so the code cannot end it.
        let longest = h.code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(longest.max(2) + 1);
        out = format!("{fence}{language}\n{}\n{fence}", h.code);
    }
    if !h.text.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&escape_markdown(&h.text));
    }
    out
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let mut lines = text.lines().map(str::trim).peekable();
    while let Some(line) = lines.next() {
        for c in line.chars() {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
        }
        if let Some(next) = lines.peek() {
            // A single line break has to be asked for; an empty line starts a paragraph.
            if !line.is_empty() && !next.is_empty() {
                out.push('\\');
            }
            out.push('\n');
        }
    }
    out
}

/// One hover from the language server's answer and the extensions': the server's comes first.
pub fn merge_hover(server: Option<Hover>, extensions: Option<String>) -> Option<Hover> {
    let Some(extra) = extensions else {
        return server;
    };
    let range = server.as_ref().and_then(|h| h.range);
    let marked = |m| match m {
        MarkedString::String(s) => s,
        MarkedString::LanguageString(s) => s.value,
    };
    let first = match server.map(|h| h.contents) {
        Some(HoverContents::Scalar(m)) => marked(m),
        Some(HoverContents::Array(all)) => {
            all.into_iter().map(marked).collect::<Vec<_>>().join("\n\n")
        }
        Some(HoverContents::Markup(m)) => m.value,
        None => String::new(),
    };
    let value = match first.trim_end() {
        "" => extra,
        first => format!("{first}{RULE}{extra}"),
    };
    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value,
        }),
        range,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_word_around_a_position() {
        for (at, word) in [
            (0, "let"),
            (3, "let"),
            (5, "é_1"),
            (6, "é_1"),
            (8, "é_1"),
            (9, ""),
            (99, "x"),
        ] {
            assert_eq!(word_around("let é_1 = x", at), word, "{at}");
        }
        assert_eq!(word_around("", 0), "");
        assert_eq!(word_around("日本", 4), "日本");
    }

    #[test]
    fn what_an_extension_writes_stays_plain() {
        let md = |code: &str, text: &str| {
            let h = HoverText {
                code: code.into(),
                text: text.into(),
            };
            hover_markdown(&h, "rust")
        };
        assert_eq!(md("fn a()", ""), "```rust\nfn a()\n```");
        assert_eq!(
            md("", "![x](https://a.b/?q=1)\n<img>\n\n    # no"),
            "\\!\\[x\\]\\(https\\:\\/\\/a\\.b\\/\\?q\\=1\\)\\\n\\<img\\>\n\n\\# no"
        );
        // Code cannot end its own fence.
        assert_eq!(
            md("a\n````\n![x](y)", "t"),
            "`````rust\na\n````\n![x](y)\n`````\n\nt"
        );
    }

    #[test]
    fn the_servers_hover_comes_first() {
        let server = |s: &str| Hover {
            contents: HoverContents::Scalar(MarkedString::String(s.into())),
            range: Some(Default::default()),
        };
        assert_eq!(merge_hover(None, None), None);
        assert_eq!(merge_hover(Some(server("a")), None), Some(server("a")));
        let text = |h: Option<Hover>| match h.unwrap().contents {
            HoverContents::Markup(m) => m.value,
            other => panic!("{other:?}"),
        };
        assert_eq!(text(merge_hover(None, Some("b".into()))), "b");
        assert_eq!(text(merge_hover(Some(server(" ")), Some("b".into()))), "b");
        let both = merge_hover(Some(server("a\n")), Some("b".into()));
        assert!(both.as_ref().unwrap().range.is_some());
        assert_eq!(text(both), "a\n\n---\n\nb");
    }
}
