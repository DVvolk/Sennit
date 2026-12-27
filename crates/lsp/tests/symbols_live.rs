//! The outline and the project search against real servers. Each test is skipped when its
//! server is not installed; put other servers on `PATH` to try them.
#![cfg(unix)]
use lsp::{servers, Server};
use std::time::Duration;

/// Opens `text`, checks its outline, and searches the project for `query`.
async fn check(lang: &str, name: &str, text: &str, outline: &[(&str, usize)], query: &str) {
    let Some(spec) = servers::find(lang) else {
        eprintln!("no server for {lang}; skipped");
        return;
    };
    let dir = std::env::temp_dir().join(format!("lsp-names-{lang}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let file = dir.join(name);
    std::fs::write(&file, text).unwrap();
    let (server, _events) = match Server::start(&spec, &dir).await {
        Ok(s) => s,
        // typescript-language-server without a TypeScript to use.
        Err(e) if e.to_string().contains("valid TypeScript") => {
            eprintln!("{e}; skipped");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    server.open(&file, lang, text);
    let list = server.outline(&file).await.unwrap();
    for want in outline {
        let has = list.iter().any(|s| (s.name.as_str(), s.depth) == *want);
        assert!(has, "{want:?} is missing in {list:?}");
    }
    // The index may still be filling.
    let mut found = Vec::new();
    for _ in 0..40 {
        found = server.find_symbols(query).await.unwrap();
        if !found.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let hit = found.iter().find(|(_, s)| s.name.starts_with(query));
    assert_eq!(hit.expect("found in the project").0, file);
    server.shutdown().await;
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn clangd_lists_names() {
    let text = "struct Shop { int size; };\nint openShop(struct Shop s) { return s.size; }\n";
    let want = [("Shop", 0), ("size", 1), ("openShop", 0)];
    check("c", "main.c", text, &want, "openShop").await;
}

#[tokio::test]
async fn typescript_lists_names() {
    let text = "export class Shop {\n  open() { return 1; }\n}\nexport const size = 2;\n";
    let want = [("Shop", 0), ("open", 1), ("size", 0)];
    check("typescript", "main.ts", text, &want, "Shop").await;
}

#[tokio::test]
async fn pyright_lists_names() {
    let text = "class Shop:\n    def open(self):\n        return 1\n";
    let want = [("Shop", 0), ("open", 1)];
    check("python", "main.py", text, &want, "Shop").await;
}
