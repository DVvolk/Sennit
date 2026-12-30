//! The basic code blocks offered while typing (a function, a loop, a class), one list per
//! language. They are fixed text in the program: nothing is generated and no AI is asked.
use extensions::Snippet;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Language names (as `workspace::language_name` gives them) to a snippet file each.
const FILE: &str = include_str!("../assets/basics.json");

/// Languages that also get another one's.
fn shared(language: &str) -> &str {
    match language {
        "tsx" => "typescript",
        "rattle" => "rust",
        other => other,
    }
}

fn load() -> HashMap<String, Vec<Snippet>> {
    let all: HashMap<String, serde_json::Value> = serde_json::from_str(FILE).unwrap_or_default();
    all.into_iter()
        .map(|(language, file)| {
            let list = extensions::parse_snippets(&file.to_string()).unwrap_or_default();
            (language, list)
        })
        .collect()
}

/// The code blocks for a language; none for one we have no list for.
pub fn of(language: &str) -> Vec<Snippet> {
    static ALL: OnceLock<HashMap<String, Vec<Snippet>>> = OnceLock::new();
    let all = ALL.get_or_init(load);
    let own = all.get(shared(language)).cloned().unwrap_or_default();
    match language {
        // Everything JavaScript has works in TypeScript too.
        "typescript" | "tsx" => {
            let js = all.get("javascript").into_iter().flatten().cloned();
            let js = js.filter(|j| own.iter().all(|o| o.prefix != j.prefix));
            own.iter().cloned().chain(js).collect()
        }
        _ => own,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_block_can_be_read() {
        let all: HashMap<String, serde_json::Value> = serde_json::from_str(FILE).unwrap();
        for (language, file) in &all {
            let list = extensions::parse_snippets(&file.to_string()).unwrap();
            let names: HashSet<_> = list.iter().map(|s| &s.prefix).collect();
            assert_eq!(names.len(), list.len(), "{language}: a name twice");
            for s in &list {
                assert!(!s.body.stops.is_empty(), "{language} {}", s.prefix);
                assert!(!s.description.is_empty(), "{language} {}", s.prefix);
                // Steps are tabs, so that they become the file's own indentation.
                assert!(!s.body.text.contains("\n "), "{language} {}", s.prefix);
            }
        }
    }

    #[test]
    fn typescript_has_its_own_and_those_of_javascript() {
        let names = |l: &str| -> Vec<String> { of(l).into_iter().map(|s| s.prefix).collect() };
        let ts = names("tsx");
        assert_eq!(ts, names("typescript"));
        assert_eq!(ts.iter().filter(|p| *p == "function").count(), 1);
        assert!(["interface", "while"]
            .iter()
            .all(|w| ts.iter().any(|p| p == w)));
        assert!(names("text").is_empty());
    }
}
