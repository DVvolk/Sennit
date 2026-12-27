//! A small extension that shows what the SDK can do: completions with tab stops, hover text,
//! go to definition, and commands that show a message, insert text and write a file. Two of
//! the commands follow the user's settings.
use sennit_ext_sdk::{self as ide, CompletionItem, CompletionRequest, Hover, Location, PositionRequest};

ide::export_extension!(completions = complete, command = run, hover = hover, definition = define);

/// Suggestions while typing in Rust files. Tab moves between `$1`, `$2` ... and ends at `$0`.
fn complete(req: &CompletionRequest) -> Vec<CompletionItem> {
    if req.language != "rust" {
        return Vec::new();
    }
    let all = [
        (
            "hello_world",
            "fn ${1:hello_world}() {\n    println!(\"${2:Hello, world!}\");\n}$0",
            "a greeting function",
        ),
        ("hello_vec", "let ${1:items}: Vec<${2:String}> = Vec::new();$0", "an empty list"),
    ];
    all.iter()
        .filter(|(label, _, _)| label.starts_with(req.prefix.as_str()))
        .map(|(label, body, detail)| {
            CompletionItem::new(*label).snippet(*body).detail(*detail).kind("snippet")
        })
        .collect()
}

/// The line that starts a function, struct or enum called `name` in the open file.
fn declaration(name: &str) -> Option<(u32, u32, String)> {
    if name.is_empty() {
        return None;
    }
    let text = ide::doc_text()?;
    for (n, line) in text.lines().enumerate() {
        for keyword in ["fn ", "struct ", "enum "] {
            let Some(at) = line.find(keyword) else { continue };
            let after = &line[at + keyword.len()..];
            let end = after.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(after.len());
            if &after[..end] == name && !line[..at].contains("//") {
                let column = line[..at + keyword.len()].chars().count();
                return Some((n as u32, column as u32, line.trim().trim_end_matches('{').trim().to_string()));
            }
        }
    }
    None
}

/// Shows how the function, struct or enum under the pointer is declared in this file.
fn hover(req: &PositionRequest) -> Option<Hover> {
    let (line, _, code) = declaration(&req.word)?;
    Some(Hover::text(format!("Hello Example: line {} of this file", line + 1)).code(code))
}

/// Goes to the declaration in this file, or to the file named in a comment such as
/// `// see src/lib.rs:12`.
fn define(req: &PositionRequest) -> Option<Location> {
    if let Some((line, column, _)) = declaration(&req.word) {
        return Some(Location::here(line, column));
    }
    let place = req.line_text.split_once("// see ")?.1.split_whitespace().next()?;
    let (path, line) = place.rsplit_once(':').unwrap_or((place, "1"));
    Some(Location::in_file(path, line.parse::<u32>().ok()?.saturating_sub(1)))
}

/// Commands from the palette and the explorer menu (see `extension.toml`).
fn run(command: &str, arg: &str) -> Result<(), String> {
    match command {
        "example.hello.say" => {
            let mut text = format!("Hello, {}!", ide::setting("name").unwrap_or_default());
            if ide::setting_bool("loud") {
                text = text.to_uppercase();
            }
            ide::notify(&text);
            Ok(())
        }
        "example.hello.stamp" => {
            let mark = match ide::setting("comment").as_deref() {
                Some("hash") => "#",
                _ => "//",
            };
            let line = format!("{mark} reviewed with example.hello\n");
            let text = line.repeat(ide::setting_number("lines") as usize);
            ide::insert_text(&text).map_err(|e| format!("insert failed ({e})"))
        }
        "example.hello.note" => {
            // `arg` is the clicked folder, relative to the open folder ("" for the folder itself).
            let path = if arg.is_empty() { "HELLO.txt".to_string() } else { format!("{arg}/HELLO.txt") };
            ide::write_file(&path, b"Written by the example extension.\n").map_err(|e| format!("write failed ({e})"))?;
            ide::notify(&format!("Wrote {path}"));
            Ok(())
        }
        other => Err(format!("unknown command {other}")),
    }
}
