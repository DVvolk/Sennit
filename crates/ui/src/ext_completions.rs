//! Code completion from extensions (their snippets plus whatever their WASM modules offer) and the
//! app's own code blocks (`basics`).
use crate::bridge;
use crate::ext_info::ExtSource;
use crate::workbench::{Offer, Offers};
use extensions::{expand_snippet, CompletionRequest, Snippet};
use gpui_kit::component::{Rope, RopeExt};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Position, Range, TextEdit,
};

/// The editor's completion source for one open file.
pub struct ExtCompletions {
    /// The extensions whose modules complete for this language, and the file.
    pub source: ExtSource,
    pub snippets: Vec<Snippet>,
    /// The app's own, left out where something else has the same name.
    pub basics: Vec<Snippet>,
    pub editor: EntityId,
    /// Where offered snippets are noted, for their tab stops.
    pub offers: Offers,
}

/// The identifier being typed just before `offset`: its start offset (bytes) and text.
pub fn word_before(text: &str, offset: usize) -> (usize, String) {
    let head = &text[..offset.min(text.len())];
    let start = head
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()
        .map_or(head.len(), |(i, _)| i);
    (start, head[start..].to_string())
}

/// Whether a word behind `before` stands on its own, and is not a member of something
/// (`a.b`, `a->b`, `a::b`), where a loop or a function makes no sense.
fn starts_a_name(before: &str) -> bool {
    ![".", "->", "::"].iter().any(|s| before.ends_with(s))
}

/// Snippets whose prefix starts with what was typed (case-insensitive). Nothing typed: none.
pub fn matching_snippets<'a>(snippets: &'a [Snippet], typed: &str) -> Vec<&'a Snippet> {
    if typed.is_empty() {
        return Vec::new();
    }
    let t = typed.to_lowercase();
    snippets
        .iter()
        .filter(|s| s.prefix.to_lowercase().starts_with(&t) && s.prefix.len() >= typed.len())
        .collect()
}

/// Marks the app's own code blocks in a list.
const BASIC: &str = "basic";

pub fn is_basic(item: &CompletionItem) -> bool {
    item.data.as_ref().is_some_and(|d| d == BASIC)
}

/// A code block's text as its description.
fn shown_code(language: &str, code: &str) -> lsp_types::Documentation {
    // Longer than any fence in the code, which so cannot end it.
    let mut fence = String::from("```");
    while code.contains(&fence) {
        fence.push('`');
    }
    lsp_types::Documentation::MarkupContent(lsp_types::MarkupContent {
        kind: lsp_types::MarkupKind::Markdown,
        value: format!("{fence}{language}\n{code}\n{fence}"),
    })
}

fn kind_of(k: Option<&str>) -> CompletionItemKind {
    match k {
        Some("function") | Some("method") => CompletionItemKind::FUNCTION,
        Some("variable") => CompletionItemKind::VARIABLE,
        Some("keyword") => CompletionItemKind::KEYWORD,
        Some("snippet") => CompletionItemKind::SNIPPET,
        Some("class") | Some("struct") => CompletionItemKind::CLASS,
        Some("module") => CompletionItemKind::MODULE,
        Some("constant") => CompletionItemKind::CONSTANT,
        Some("property") | Some("field") => CompletionItemKind::PROPERTY,
        _ => CompletionItemKind::TEXT,
    }
}

impl gpui_kit::component::input::CompletionProvider for ExtCompletions {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        // What is being typed, and where (LSP positions, so the editor can replace it).
        let pos = text.offset_to_position(offset);
        let line_start = text.line_start_offset(pos.line as usize);
        let line_text = text.slice(line_start..offset).to_string();
        let (start_in_line, word) = word_before(&line_text, line_text.len());
        let end = pos.character;
        let start = end.saturating_sub(word.encode_utf16().count() as u32);
        let range = Range {
            start: Position {
                line: pos.line,
                character: start,
            },
            end: Position {
                line: pos.line,
                character: end,
            },
        };
        let edit = |new_text: String| Some(CompletionTextEdit::Edit(TextEdit { range, new_text }));
        let mut found = matching_snippets(&self.snippets, &word);
        let extensions = found.len();
        let ours = match starts_a_name(&line_text[..start_in_line]) {
            true => self.basics.as_slice(),
            false => &[],
        };
        let basics = matching_snippets(ours, &word).into_iter();
        let basics = basics.filter(|b| self.snippets.iter().all(|s| s.prefix != b.prefix));
        found.extend(basics.collect::<Vec<_>>());
        let (editor, offers) = (self.editor, self.offers.clone());
        let replaced = offset - word.len()..offset;
        let offer = move |body| Offer {
            editor,
            range: replaced.clone(),
            body,
        };
        *offers.borrow_mut() = found.iter().map(|s| offer(s.body.clone())).collect();
        let mut items: Vec<CompletionItem> = found
            .into_iter()
            .enumerate()
            .map(|(i, s)| CompletionItem {
                label: s.prefix.clone(),
                kind: Some(CompletionItemKind::SNIPPET),
                detail: Some(if s.description.is_empty() {
                    s.name.clone()
                } else {
                    s.description.clone()
                }),
                documentation: Some(shown_code(&self.source.language, &s.body.text)),
                text_edit: edit(s.body.text.clone()),
                data: (i >= extensions).then(|| BASIC.into()),
                ..Default::default()
            })
            .collect();
        if self.source.modules.is_empty() || word.is_empty() {
            return Task::ready(Ok(CompletionResponse::Array(items)));
        }
        // Ask the extensions' modules off the UI thread (each call has a fuel budget).
        let req = CompletionRequest {
            language: self.source.language.clone(),
            prefix: word,
            line_text: text.slice_line(pos.line as usize).to_string(),
            line: pos.line,
            column: pos.character,
            path: Some(self.source.path.clone()),
        };
        let (source, text) = (self.source.clone(), text.clone());
        cx.spawn(async move |_| {
            let found = bridge::run(async move {
                tokio::task::spawn_blocking(move || {
                    let ctx = source.context(&text);
                    let mut out = Vec::new();
                    for id in &source.modules {
                        // A failing extension is skipped (and counted towards its switch-off).
                        if let Ok((list, _)) = source.runtime.completions(id, &req, ctx.clone()) {
                            out.extend(list.into_iter().map(|c| {
                                let text = c.insert_text.as_deref().unwrap_or(&c.label);
                                let body = c.snippet.then(|| expand_snippet(text));
                                (id.clone(), c, body)
                            }));
                        }
                    }
                    out
                })
                .await
                .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            for (id, c, body) in found {
                let new_text = match body {
                    Some(body) => {
                        let text = body.text.clone();
                        offers.borrow_mut().push(offer(body));
                        text
                    }
                    None => c.insert_text.unwrap_or_else(|| c.label.clone()),
                };
                items.push(CompletionItem {
                    label: c.label,
                    kind: Some(kind_of(c.kind.as_deref())),
                    detail: Some(c.detail.unwrap_or(id)),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text })),
                    ..Default::default()
                });
            }
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snip(prefix: &str) -> Snippet {
        Snippet {
            name: prefix.into(),
            prefix: prefix.into(),
            description: String::new(),
            body: expand_snippet(prefix),
        }
    }

    #[core::prelude::v1::test]
    fn members_are_not_the_start_of_a_block() {
        assert!(starts_a_name("") && starts_a_name("    x = ") && starts_a_name("a > "));
        assert!(!starts_a_name("list.") && !starts_a_name("p->") && !starts_a_name("a::"));
    }

    #[core::prelude::v1::test]
    fn code_cannot_leave_its_block() {
        let lsp_types::Documentation::MarkupContent(m) = shown_code("md", "```\nx\n```") else {
            panic!("not markdown");
        };
        assert_eq!(m.value, "````md\n```\nx\n```\n````");
    }

    #[core::prelude::v1::test]
    fn finds_the_word_before_the_cursor() {
        assert_eq!(word_before("let foo_bar", 11), (4, "foo_bar".into()));
        assert_eq!(word_before("let foo", 4), (4, String::new()));
        assert_eq!(word_before("x.pri", 5), (2, "pri".into()));
        assert_eq!(word_before("日本語", "日本語".len()), (0, "日本語".into()));
        assert_eq!(word_before("", 0), (0, String::new()));
    }

    #[core::prelude::v1::test]
    fn snippets_match_by_prefix_case_insensitively() {
        let all = [snip("fn"), snip("for"), snip("println"), snip("Fmt")];
        let names = |typed: &str| {
            matching_snippets(&all, typed)
                .iter()
                .map(|s| s.prefix.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("f"), ["fn", "for", "Fmt"]);
        assert_eq!(names("FN"), ["fn"]);
        assert_eq!(names("fnn"), Vec::<String>::new());
        assert!(names("").is_empty());
    }
}
