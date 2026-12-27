//! Names in a file or project (functions, types, variables), as servers list them. The
//! protocol has four shapes for this; here they become one.
use crate::twins;
use crate::uri::uri_to_path;
use lsp_types::{Location, Position, Range, SymbolKind};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    /// What the server says next to the name: a signature, or what it is inside of.
    pub detail: String,
    /// How deep it is nested in other symbols of the list (outline only).
    pub depth: usize,
    pub at: Position,
}

/// The symbols of one file, in the order of the file.
pub(crate) fn outline(answer: &Value) -> Vec<Symbol> {
    let mut out = Vec::new();
    nested(answer, 0, &mut out);
    // The flat form comes in any order.
    if out.iter().all(|s| s.depth == 0) {
        out.sort_by_key(|s| s.at);
    }
    out
}

fn nested(list: &Value, depth: usize, out: &mut Vec<Symbol>) {
    for v in list.as_array().into_iter().flatten() {
        let range = v
            .get("selectionRange")
            .or_else(|| v.pointer("/location/range"));
        if let Some(s) = symbol(v, range, depth) {
            out.push(s);
            nested(&v["children"], depth + 1, out);
        }
    }
}

/// The symbols of a project search with their files, each place once.
pub(crate) fn found(answer: &Value) -> Vec<(PathBuf, Symbol)> {
    let (mut symbols, mut places) = (Vec::new(), Vec::new());
    for v in answer.as_array().into_iter().flatten() {
        // Without a range (allowed since 3.17) the file itself is still worth showing.
        let range = v.pointer("/location/range");
        let uri = v.pointer("/location/uri").cloned();
        let uri = uri.and_then(|u| serde_json::from_value(u).ok());
        if let (Some(s), Some(uri)) = (symbol(v, range, 0), uri) {
            let range = Range::new(s.at, s.at);
            symbols.push(s);
            places.push(Location { uri, range });
        }
    }
    twins::rename_places(&mut places);
    let mut out: Vec<(PathBuf, Symbol)> = Vec::with_capacity(symbols.len());
    for (s, place) in symbols.into_iter().zip(places) {
        let Some(path) = uri_to_path(&place.uri.to_string()) else {
            continue;
        };
        let known = |(p, o): &(PathBuf, Symbol)| *p == path && o.at == s.at && o.name == s.name;
        if !out.iter().any(known) {
            out.push((path, s));
        }
    }
    out
}

fn symbol(v: &Value, range: Option<&Value>, depth: usize) -> Option<Symbol> {
    let text = |key: &str| {
        let s = v.get(key).and_then(Value::as_str).unwrap_or_default();
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let name = text("name");
    let detail = Some(text("detail")).filter(|d| !d.is_empty());
    let range = range.and_then(|r| serde_json::from_value::<Range>(r.clone()).ok());
    (!name.is_empty()).then(|| Symbol {
        name,
        kind: serde_json::from_value(v["kind"].clone()).unwrap_or(SymbolKind::VARIABLE),
        detail: detail.unwrap_or_else(|| text("containerName")),
        depth,
        at: range.map(|r| r.start).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(line: u32) -> Value {
        json!({ "start": { "line": line, "character": 4 }, "end": { "line": line, "character": 9 } })
    }

    #[test]
    fn a_nested_outline_keeps_its_levels() {
        let v = json!([
            { "name": "Shop", "kind": 5, "range": range(0), "selectionRange": range(1),
              "children": [
                { "name": "open", "kind": 6, "detail": "fn(&self)\n  -> bool", "range": range(2), "selectionRange": range(2) },
                { "kind": 6 },
            ]},
            { "name": "main", "kind": 12, "range": range(8), "selectionRange": range(8) },
        ]);
        let got: Vec<_> = outline(&v)
            .into_iter()
            .map(|s| (s.name, s.detail, s.depth, s.at.line))
            .collect();
        let want = [
            ("Shop", "", 0, 1),
            ("open", "fn(&self) -> bool", 1, 2),
            ("main", "", 0, 8),
        ];
        assert_eq!(got, want.map(|(n, d, i, l)| (n.into(), d.into(), i, l)));
    }

    #[test]
    fn a_flat_outline_is_put_in_file_order() {
        let at = |l| json!({ "uri": "file:///a.py", "range": range(l) });
        let v = json!([
            { "name": "b", "kind": 12, "location": at(7), "containerName": "A" },
            { "name": "A", "kind": 5, "location": at(3) },
        ]);
        let got = outline(&v);
        assert_eq!((got[0].name.as_str(), got[1].name.as_str()), ("A", "b"));
        assert_eq!(got[1].detail, "A");
        assert_eq!(outline(&Value::Null), []);
    }

    #[test]
    fn a_project_search_lists_each_place_once() {
        let hit = |name: &str| json!({ "name": name, "kind": 12, "location": { "uri": "file:///w/a.c", "range": range(3) } });
        let v = json!([
            hit("add"), hit("add"), hit("sub"),
            { "name": "whole_file", "kind": 2, "location": { "uri": "file:///w/b.c" } },
            { "name": "nowhere", "kind": 2 },
        ]);
        let got = found(&v);
        let names: Vec<_> = got.iter().map(|(_, s)| s.name.as_str()).collect();
        assert_eq!(names, ["add", "sub", "whole_file"]);
        assert_eq!(got[2].1.at, Position::new(0, 0));
    }
}
