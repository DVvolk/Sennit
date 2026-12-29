//! Installs every server of the catalog for this computer and has it answer. Downloads about
//! 300 MB, so it only runs when asked:
//! `cargo test -p lsp --test install_live -- --ignored --nocapture`
use lsp::catalog::{Source, CATALOG};
use lsp::{install, servers, Server};
use std::sync::atomic::AtomicBool;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads all servers"]
async fn every_server_installs_and_starts() {
    let dir = std::env::temp_dir().join(format!("sennit-servers-{}", std::process::id()));
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut jobs = Vec::new();
    for entry in CATALOG {
        if matches!(entry.source, Source::Manual(_)) {
            continue;
        }
        let dir = dir.clone();
        jobs.push(tokio::task::spawn_blocking(move || {
            let r = install::install(entry, &dir, &AtomicBool::new(false), |_| ());
            (entry, r)
        }));
    }
    let mut bad = Vec::new();
    for job in jobs {
        let (entry, result) = job.await.unwrap();
        if let Err(e) = result {
            bad.push(format!("{}: {e}", entry.id));
        }
    }
    for lang in [
        "rust",
        "typescript",
        "python",
        "c",
        "go",
        "html",
        "css",
        "json",
        "php",
        "bash",
        "yaml",
        "toml",
        "markdown",
    ] {
        let spec = servers::find_for(lang, &dir, &work).expect(lang);
        if !spec.program.starts_with(&dir) {
            bad.push(format!("{lang}: not the installed one"));
            continue;
        }
        match Server::start(&spec, &work).await {
            Ok((s, _events)) => {
                eprintln!("{lang}: {} answers", spec.name);
                s.shutdown().await;
            }
            Err(e) => bad.push(format!("{lang}: {e}")),
        }
    }
    std::fs::remove_dir_all(&dir).ok();
    assert!(bad.is_empty(), "{bad:#?}");
}
