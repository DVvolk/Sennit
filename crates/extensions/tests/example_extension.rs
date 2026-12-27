//! The example extension from `extensions-sdk/` (a real Rust program compiled to WebAssembly),
//! checked, installed and run through the same code the app uses.
use extensions::{
    apply_writes, inspect_dir, install, list, resolve_settings, CallContext, CallError,
    CompletionRequest, Permission, PositionRequest, Runtime,
};
use std::path::PathBuf;

fn example_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../extensions-sdk/examples/hello")
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ext-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn runtime(perms: &[Permission]) -> Runtime {
    let wasm = std::fs::read(example_dir().join("ext.wasm"))
        .expect("build it with extensions-sdk/build-example.sh");
    let mut rt = Runtime::new();
    rt.load("example.hello", &wasm, perms).unwrap();
    rt.set_settings("example.hello", settings(&[]));
    rt
}

/// The example's settings with these stored values.
fn settings(stored: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    let m = inspect_dir(&example_dir()).package.unwrap().manifest;
    let stored = stored
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    resolve_settings(&m.contributes.settings, &stored)
}

const ALL: [Permission; 8] = [
    Permission::UiNotify,
    Permission::EditorEdit,
    Permission::WorkspaceWrite,
    Permission::Completions,
    Permission::Commands,
    Permission::Hover,
    Permission::Definitions,
    Permission::EditorRead,
];

fn req(prefix: &str) -> CompletionRequest {
    CompletionRequest {
        language: "rust".into(),
        prefix: prefix.into(),
        line_text: prefix.into(),
        line: 0,
        column: prefix.len() as u32,
        path: None,
    }
}

#[test]
fn the_example_passes_every_install_check_and_installs() {
    let report = inspect_dir(&example_dir());
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let pkg = report.package.unwrap();
    let module = pkg.module.clone().unwrap();
    assert!(module.has_completions && module.has_command);
    assert!(module.has_hover && module.has_definition);
    // `log` and `setting` need no permission.
    let mut imports = module.imports.clone();
    imports.sort_unstable();
    assert_eq!(
        imports,
        [
            "doc_text",
            "insert_text",
            "log",
            "notify",
            "setting",
            "write_file"
        ]
    );
    assert_eq!(pkg.theme_names, ["Hello Dark"]);
    assert_eq!(pkg.snippet_count, 4);
    assert!(pkg.total_size < 200 * 1024, "{} bytes", pkg.total_size);

    let root = tmp("install");
    let inst = install(&pkg, &root, None).unwrap();
    assert!(inst.runnable());
    assert_eq!(list(&root).len(), 1);
    assert_eq!(inst.granted.len(), 8);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn completions_come_from_the_real_module() {
    let rt = runtime(&ALL);
    let (items, _) = rt
        .completions("example.hello", &req("hello_w"), CallContext::default())
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "hello_world");
    assert!(items[0]
        .insert_text
        .as_deref()
        .unwrap()
        .starts_with("fn ${1:hello_world}()"));
    assert!(items[0].snippet);
    let (none, _) = rt
        .completions("example.hello", &req("zzz"), CallContext::default())
        .unwrap();
    assert!(none.is_empty());
    let mut other = req("hello");
    other.language = "python".into();
    assert!(rt
        .completions("example.hello", &other, CallContext::default())
        .unwrap()
        .0
        .is_empty());
}

#[test]
fn hover_and_definitions_come_from_the_real_module() {
    let ws = tmp("defs");
    std::fs::write(ws.join("other.rs"), "one\ntwo\n").unwrap();
    let ask = |word: &str, line_text: &str| PositionRequest {
        language: "rust".into(),
        word: word.into(),
        line_text: line_text.into(),
        line: 0,
        column: 0,
        path: None,
    };
    let ctx = || CallContext {
        path: Some("/x/main.rs".into()),
        doc_text: Some("struct Big;\npub fn small(a: u8) {\n}\n".into()),
        workspace_root: Some(ws.clone()),
        ..Default::default()
    };
    let rt = runtime(&ALL);
    let id = "example.hello";
    let h = rt.hover(id, &ask("small", ""), ctx()).unwrap().unwrap();
    assert_eq!(h.code, "pub fn small(a: u8)");
    assert_eq!(h.text, "Hello Example: line 2 of this file");
    assert_eq!(rt.hover(id, &ask("none", ""), ctx()).unwrap(), None);

    let go = |word: &str, line: &str| {
        rt.definition(id, &ask(word, line), ctx())
            .unwrap()
            .map(|d| (d.path, d.line, d.column))
    };
    assert_eq!(go("small", ""), Some(("/x/main.rs".into(), 1, 7)));
    assert_eq!(
        go("x", "x // see other.rs:2"),
        Some((ws.join("other.rs"), 1, 0))
    );
    assert_eq!(go("x", "x // see ../other.rs:2"), None);

    // Without `editor.read` the module does not get to see the text.
    let rt = runtime(&[Permission::Hover]);
    assert_eq!(rt.hover(id, &ask("small", ""), ctx()).unwrap(), None);
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn commands_do_only_what_was_granted() {
    let ws = tmp("ws");
    let ctx = CallContext {
        workspace_root: Some(ws.clone()),
        ..Default::default()
    };
    let rt = runtime(&ALL);

    let fx = rt
        .command("example.hello", "example.hello.say", "", ctx.clone())
        .unwrap();
    assert_eq!(fx.notifications, ["Hello, world!"]);
    let fx = rt
        .command("example.hello", "example.hello.stamp", "", ctx.clone())
        .unwrap();
    assert_eq!(fx.inserts, ["// reviewed with example.hello\n"]);

    // The explorer command writes a file in the clicked folder; the app applies it.
    let fx = rt
        .command(
            "example.hello",
            "example.hello.note",
            "docs/api",
            ctx.clone(),
        )
        .unwrap();
    assert_eq!(fx.writes.len(), 1);
    assert_eq!(fx.writes[0].path, "docs/api/HELLO.txt");
    assert!(apply_writes(&ws, &fx.writes).is_empty());
    assert!(ws.join("docs/api/HELLO.txt").is_file());

    // A path that climbs out of the folder is refused by the host, so the command fails.
    let err = rt
        .command(
            "example.hello",
            "example.hello.note",
            "../outside",
            ctx.clone(),
        )
        .unwrap_err();
    assert!(matches!(err, CallError::Failed(1)), "{err:?}");
    assert!(!ws.parent().unwrap().join("outside/HELLO.txt").exists());

    assert!(matches!(
        rt.command("example.hello", "no.such.command", "", ctx),
        Err(CallError::Failed(1))
    ));
    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn commands_follow_the_settings() {
    let rt = runtime(&ALL);
    let run = |cmd: &str| {
        rt.command("example.hello", cmd, "", CallContext::default())
            .unwrap()
    };
    rt.set_settings(
        "example.hello",
        settings(&[
            ("name", "Zoë"),
            ("loud", "true"),
            ("lines", "2"),
            ("comment", "hash"),
        ]),
    );
    assert_eq!(run("example.hello.say").notifications, ["HELLO, ZOË!"]);
    assert_eq!(
        run("example.hello.stamp").inserts,
        ["# reviewed with example.hello\n# reviewed with example.hello\n"]
    );
    // Values that do not fit (any more) count as not set.
    rt.set_settings(
        "example.hello",
        settings(&[("lines", "999"), ("comment", "semicolon"), ("loud", "")]),
    );
    assert_eq!(run("example.hello.say").notifications, ["Hello, world!"]);
    assert_eq!(
        run("example.hello.stamp").inserts,
        ["// reviewed with example.hello\n"]
    );
}

#[test]
fn withheld_permissions_make_the_host_refuse() {
    let ws = tmp("ws2");
    let ctx = CallContext {
        workspace_root: Some(ws.clone()),
        ..Default::default()
    };
    // Only the two entry-point permissions: notify, insert and write are all refused.
    let rt = runtime(&[Permission::Completions, Permission::Commands]);
    let say = rt
        .command("example.hello", "example.hello.say", "", ctx.clone())
        .unwrap();
    assert!(say.notifications.is_empty(), "no ui.notify, so no message");
    assert!(matches!(
        rt.command("example.hello", "example.hello.stamp", "", ctx.clone()),
        Err(CallError::Failed(1))
    ));
    assert!(matches!(
        rt.command("example.hello", "example.hello.note", "x", ctx),
        Err(CallError::Failed(1))
    ));
    assert!(!ws.join("x").exists());
    let _ = std::fs::remove_dir_all(&ws);
}
