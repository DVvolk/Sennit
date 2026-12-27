//! Snippet files (VS Code's JSON format) and turning a snippet body into text with tab stops.
use serde_json::Value;
use std::collections::HashMap;
use std::iter::Peekable;
use std::ops::Range;

/// One snippet: type `prefix`, accept it, and `body` is inserted.
#[derive(Debug, Clone, PartialEq)]
pub struct Snippet {
    pub name: String,
    pub prefix: String,
    pub description: String,
    pub body: Expansion,
}

const MAX_FILE: usize = 256 * 1024;
const MAX_SNIPPETS: usize = 500;
/// Longest snippet body, from a file or from a module.
pub(crate) const MAX_BODY: usize = 8 * 1024;

/// Parses a snippet file:
/// `{ "Name": { "prefix": "fn" | ["a", "b"], "body": "text" | ["line", ...], "description": "..." } }`.
/// A snippet with several prefixes becomes one entry per prefix.
pub fn parse(json: &str) -> Result<Vec<Snippet>, String> {
    if json.len() > MAX_FILE {
        return Err("the snippet file is larger than 256 KB".into());
    }
    let v: Value = serde_json::from_str(json).map_err(|e| format!("not valid JSON: {e}"))?;
    let obj = v
        .as_object()
        .ok_or("a snippet file must be a JSON object")?;
    let mut out = Vec::new();
    for (name, def) in obj {
        let def = def
            .as_object()
            .ok_or_else(|| format!("“{name}” must be an object"))?;
        let prefixes: Vec<String> = match def.get("prefix") {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect(),
            _ => return Err(format!("“{name}” needs a prefix")),
        };
        let body = match def.get("body") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            _ => return Err(format!("“{name}” needs a body")),
        };
        if body.len() > MAX_BODY {
            return Err(format!("“{name}” has a body over 8 KB"));
        }
        let description = def
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(200)
            .collect::<String>();
        for prefix in prefixes {
            let ok = !prefix.is_empty()
                && prefix.chars().count() <= 40
                && !prefix.chars().any(|c| c.is_whitespace() || c.is_control());
            if !ok {
                return Err(format!(
                    "“{name}”: a prefix must be 1 to 40 characters without spaces"
                ));
            }
            out.push(Snippet {
                name: name.chars().take(80).collect(),
                prefix,
                description: description.clone(),
                body: expand(&body),
            });
            if out.len() > MAX_SNIPPETS {
                return Err("more than 500 snippets in one file".into());
            }
        }
    }
    Ok(out)
}

/// A snippet body as it is inserted: its text, and where the cursor stops in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expansion {
    pub text: String,
    /// Every place of every tab stop, in text order; one inside another comes after it. When
    /// there are any, one of them is the final stop (index 0).
    pub stops: Vec<Stop>,
}

/// One place of a tab stop. A stop used several times has several, edited together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    /// 1, 2, 3 ... in the order they are visited; 0 is the last one.
    pub index: u32,
    /// How many other stops it is inside of.
    pub depth: usize,
    /// Bytes of [`Expansion::text`].
    pub range: Range<usize>,
}

/// Deeper placeholders are taken as plain text. Also bounds the recursion.
const MAX_DEPTH: usize = 8;
/// Stops after these are only text.
const MAX_STOPS: usize = 100;
/// Repeated stops stop repeating their text once the result is this long.
const MAX_EXPANDED: usize = 64 * 1024;

/// Expands snippet syntax: `$1`, `${1:default}` and `${1|a,b|}` (its first choice) are tab
/// stops, `$0` is where the cursor ends up, and `\$` is a literal dollar sign. Variables
/// (`$NAME`) disappear or become their default. Anything malformed becomes some text.
pub fn expand(body: &str) -> Expansion {
    let nodes = Parser {
        chars: body.chars().filter(|c| *c != '\r').peekable(),
    }
    .nodes(0);
    let mut defaults = HashMap::new();
    collect_defaults(&nodes, &mut defaults);
    let mut out = Expansion::default();
    render(&nodes, &defaults, 0, &mut out);
    if !out.stops.is_empty() && out.stops.iter().all(|s| s.index != 0) {
        let end = out.text.len();
        out.stops.push(Stop {
            index: 0,
            depth: 0,
            range: end..end,
        });
    }
    out
}

enum Node {
    Text(String),
    Stop {
        index: u32,
        /// `None` for `$1`, which repeats the text another place of the stop has.
        inner: Option<Vec<Node>>,
    },
}

struct Parser<I: Iterator<Item = char>> {
    chars: Peekable<I>,
}

fn push_char(out: &mut Vec<Node>, c: char) {
    match out.last_mut() {
        Some(Node::Text(t)) => t.push(c),
        _ => out.push(Node::Text(c.into())),
    }
}

impl<I: Iterator<Item = char>> Parser<I> {
    /// Reads to the end, or to the `}` that closes the placeholder at this depth.
    fn nodes(&mut self, depth: usize) -> Vec<Node> {
        let mut out = Vec::new();
        while let Some(c) = self.chars.next() {
            match c {
                '}' if depth > 0 => break,
                '\\' => {
                    let escaped = self.chars.next_if(|n| matches!(n, '$' | '}' | '\\'));
                    push_char(&mut out, escaped.unwrap_or(c));
                }
                '$' => self.dollar(depth, &mut out),
                _ => push_char(&mut out, c),
            }
        }
        out
    }

    fn dollar(&mut self, depth: usize, out: &mut Vec<Node>) {
        match self.chars.peek() {
            Some(c) if c.is_ascii_digit() => {
                let index = self.number();
                out.push(Node::Stop { index, inner: None });
            }
            Some(c) if c.is_ascii_alphabetic() || *c == '_' => self.skip_name(),
            Some('{') if depth < MAX_DEPTH => {
                self.chars.next();
                let index = match self.chars.peek() {
                    Some(c) if c.is_ascii_digit() => Some(self.number()),
                    _ => {
                        self.skip_name();
                        None
                    }
                };
                let inner = match self.chars.next() {
                    Some(':') => Some(self.nodes(depth + 1)),
                    Some('|') => Some(vec![Node::Text(self.first_choice())]),
                    Some('}') | None => None,
                    // A transform (`${1/a/b/}`), or nothing we know.
                    Some(_) => {
                        self.skip_to_close();
                        None
                    }
                };
                match (index, inner) {
                    (Some(index), inner) => out.push(Node::Stop { index, inner }),
                    (None, Some(default)) => out.extend(default),
                    (None, None) => {}
                }
            }
            _ => push_char(out, '$'),
        }
    }

    fn number(&mut self) -> u32 {
        let mut n = 0u32;
        while let Some(c) = self.chars.next_if(char::is_ascii_digit) {
            n = n
                .saturating_mul(10)
                .saturating_add(c.to_digit(10).unwrap_or(0));
        }
        n
    }

    fn skip_name(&mut self) {
        while self
            .chars
            .next_if(|c| c.is_ascii_alphanumeric() || *c == '_')
            .is_some()
        {}
    }

    fn skip_to_close(&mut self) {
        let mut open = 1;
        while let Some(c) = self.chars.next() {
            match c {
                '\\' => {
                    self.chars.next();
                }
                '{' => open += 1,
                '}' => open -= 1,
                _ => {}
            }
            if open == 0 {
                break;
            }
        }
    }

    /// The first of `a,b|}`, reading all of it.
    fn first_choice(&mut self) -> String {
        let mut first = String::new();
        let mut done = false;
        while let Some(c) = self.chars.next() {
            let c = match c {
                '\\' => match self.chars.next() {
                    Some(c) => c,
                    None => break,
                },
                '|' => {
                    self.chars.next_if_eq(&'}');
                    break;
                }
                ',' => {
                    done = true;
                    continue;
                }
                c => c,
            };
            if !done {
                first.push(c);
            }
        }
        first
    }
}

/// The text of the first place of each stop that has one.
fn collect_defaults(nodes: &[Node], out: &mut HashMap<u32, String>) {
    for n in nodes {
        if let Node::Stop {
            index,
            inner: Some(inner),
        } = n
        {
            if !out.contains_key(index) {
                let mut text = String::new();
                plain(inner, &mut text);
                out.insert(*index, text);
            }
            collect_defaults(inner, out);
        }
    }
}

fn plain(nodes: &[Node], out: &mut String) {
    for n in nodes {
        match n {
            Node::Text(t) => out.push_str(t),
            Node::Stop {
                inner: Some(inner), ..
            } => plain(inner, out),
            Node::Stop { .. } => {}
        }
    }
}

fn render(nodes: &[Node], defaults: &HashMap<u32, String>, depth: usize, out: &mut Expansion) {
    for n in nodes {
        match n {
            Node::Text(t) => out.text.push_str(t),
            Node::Stop { index, inner } => {
                let (at, start) = (out.stops.len(), out.text.len());
                let counts = at < MAX_STOPS;
                if counts {
                    out.stops.push(Stop {
                        index: *index,
                        depth,
                        range: start..start,
                    });
                }
                match inner {
                    Some(inner) => render(inner, defaults, depth + 1, out),
                    None => {
                        if let Some(t) = defaults.get(index) {
                            if start + t.len() <= MAX_EXPANDED {
                                out.text.push_str(t);
                            }
                        }
                    }
                }
                if counts {
                    out.stops[at].range.end = out.text.len();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(body: &str) -> String {
        expand(body).text
    }

    /// The stops as (index, depth, text), in text order.
    fn stops(body: &str) -> Vec<(u32, usize, String)> {
        let e = expand(body);
        e.stops
            .iter()
            .map(|s| (s.index, s.depth, e.text[s.range.clone()].to_string()))
            .collect()
    }

    #[test]
    fn finds_the_tab_stops() {
        let s = |i, d, t: &str| (i, d, t.to_string());
        assert_eq!(
            stops("fn ${1:name}($2) {\n\t$0\n}"),
            [s(1, 0, "name"), s(2, 0, ""), s(0, 0, "")]
        );
        let e = expand("é${1:ü}$0!");
        assert_eq!(
            (e.stops[0].range.clone(), e.stops[1].range.clone()),
            (2..4, 4..4)
        );
        // Without `$0` the cursor ends up behind the text; without any stop there are none.
        let e = expand("a${2:b}c");
        assert_eq!(e.stops[1].range, 3..3);
        assert_eq!(e.stops[1].index, 0);
        assert!(expand("plain $NAME ${OTHER:x}").stops.is_empty());
        // One inside another, and one used twice: `$1` repeats the default, also before it.
        assert_eq!(
            stops("${1:a ${2:b}}$0"),
            [s(1, 0, "a b"), s(2, 1, "b"), s(0, 0, "")]
        );
        assert_eq!(text("$1 = ${1:x}; $1$0"), "x = x; x");
        assert_eq!(text("${1:me $1}"), "me me ");
        assert_eq!(text("$1abc ${1/a/{b}/}d"), "abc d");
        assert_eq!(text("${1|a\\,b,c|}!"), "a,b!");
        assert_eq!(text("a\r\nb"), "a\nb");
    }

    #[test]
    fn malformed_and_huge_bodies_are_harmless() {
        for odd in [
            "$",
            "${",
            "${}",
            "${1",
            "${1:",
            "${1|",
            "${1|a",
            "${1|a,",
            "${1/",
            "\\",
            "${1:\\",
            "}",
            "${-1}",
            "${99999999999999999999:x}",
            "$99999999999999999999",
            "${1:${1:${1}}}",
            "${é:ü}",
            "${1|\\",
        ] {
            let e = expand(odd);
            for s in &e.stops {
                assert!(e.text.get(s.range.clone()).is_some(), "{odd}: {e:?}");
            }
        }
        expand(&"${1:".repeat(100_000));
        expand(&"${1|".repeat(100_000));
        expand(&"${a/".repeat(100_000));
        assert!(expand(&"$1".repeat(5000)).stops.len() <= MAX_STOPS + 1);
        // Repeating a long default does not multiply it without end.
        let bomb = format!("${{1:{}}}{}", "x".repeat(4000), "$1".repeat(2000));
        assert!(expand(&bomb).text.len() <= MAX_EXPANDED);
    }

    #[test]
    fn flattens_tab_stops_and_defaults() {
        assert_eq!(text("fn ${1:name}($2) {\n\t$0\n}"), "fn name() {\n\t\n}");
        assert_eq!(text("let ${1:x} = ${2:${3:1} + 1};"), "let x = 1 + 1;");
        assert_eq!(text("a ${1|one,two|} b"), "a one b");
        assert_eq!(text("cost \\$5 and $TM_FILENAME"), "cost $5 and ");
        assert_eq!(text("100$ done $"), "100$ done $");
        assert_eq!(text("${unclosed:oops"), "oops");
    }

    #[test]
    fn parses_vscode_snippet_files() {
        let s = parse(r#"{
            "Function": { "prefix": ["fn", "func"], "body": ["fn ${1:name}() {", "\t$0", "}"], "description": "A function" },
            "Print": { "prefix": "pl", "body": "println!(\"$1\");" }
        }"#)
        .unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].prefix, "fn");
        assert_eq!(s[0].body.text, "fn name() {\n\t\n}");
        assert_eq!(s[1].prefix, "func");
        assert_eq!(s[2].body.text, "println!(\"\");");
    }

    #[test]
    fn rejects_bad_snippet_files() {
        assert!(parse("[]").is_err());
        assert!(parse("not json").is_err());
        assert!(parse(r#"{"A": {"body": "x"}}"#).is_err());
        assert!(parse(r#"{"A": {"prefix": "a b", "body": "x"}}"#).is_err());
        assert!(parse(r#"{"A": {"prefix": "a"}}"#).is_err());
        let huge = format!(
            r#"{{"A": {{"prefix": "a", "body": "{}"}}}}"#,
            "x".repeat(9000)
        );
        assert!(parse(&huge).is_err());
    }
}
