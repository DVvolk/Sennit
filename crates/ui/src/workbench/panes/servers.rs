//! The tools of the program in the pane, for the chats that work in the open project: an MCP
//! server that only its own runs of Claude are told about, each through a file of its own.
use super::super::{project, Workbench};
use super::Panes;
use ::panes::manifest::server_name;
use agents::mcp::{self, McpServer, Transport};
use agents::RunRequest;
use gpui_kit::*;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use store::Provider;

/// What the names of the panes' servers start with. No other server may take one.
const RESERVED: &str = "pane-";
/// Marks a folder of run files as in use, for as long as its app runs.
const LOCK: &str = "lock";

pub(crate) fn is_reserved(name: &str) -> bool {
    name.get(..RESERVED.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(RESERVED))
}

/// A name for a server found elsewhere, without the start that is reserved.
pub(crate) fn unreserved(name: &str) -> &str {
    let mut name = name;
    while is_reserved(name) {
        name = &name[RESERVED.len()..];
    }
    if name.is_empty() {
        "server"
    } else {
        name
    }
}

/// What decides whether a run gets the tools.
#[derive(Clone, Copy)]
struct Case<'a> {
    provider: Provider,
    /// The open project, and whether it is on a server.
    open: Option<&'a Path>,
    remote: bool,
    /// The project the chat belongs to, and the folder the run works in.
    chat: Option<&'a str>,
    cwd: &'a Path,
    attempt: bool,
    /// It is the chat of the assistant on screen.
    assistant: bool,
    /// The project the program was started for.
    program: Option<&'a Path>,
    /// It is running and said it was ready.
    ready: bool,
}

impl Case<'_> {
    fn gets_tools(self) -> bool {
        let Some(open) = self.open.filter(|_| !self.remote) else {
            return false;
        };
        self.provider == Provider::Claude
            && !self.attempt
            && !self.assistant
            && self.chat == Some(project::key(open, None).as_str())
            && self.cwd == open
            && self.program == Some(open)
            && self.ready
    }
}

fn server(name: &str, port: u16, token: &str) -> McpServer {
    McpServer {
        name: server_name(name),
        transport: Transport::Http {
            url: format!("http://127.0.0.1:{port}/mcp"),
            sse: false,
            headers: vec![("Authorization".into(), format!("Bearer {token}"))],
        },
        enabled: true,
        trusted: false,
    }
}

/// The user's servers and the pane's. An error if the user has one of that name, also when it is
/// off: what was allowed for that one would count for the pane. `project`: those of the project's
/// own `.mcp.json`, which Claude reads itself.
fn with_pane(
    mut servers: Vec<McpServer>,
    project: &[McpServer],
    pane: McpServer,
) -> Result<Vec<McpServer>, String> {
    let taken = |s: &McpServer| s.name.eq_ignore_ascii_case(&pane.name);
    if servers.iter().chain(project).any(taken) {
        return Err(format!("there is another MCP server named {}", pane.name));
    }
    servers.push(pane);
    Ok(servers)
}

/// The folder with the files of this app's runs.
struct Folder {
    dir: PathBuf,
    /// Not there any more once the folder is being removed.
    lock: Option<File>,
}

impl Folder {
    fn open(root: &Path) -> io::Result<Self> {
        let dir = root.join(::panes::token::new()?);
        fs::create_dir_all(&dir)?;
        let lock = File::create(dir.join(LOCK))?;
        lock.try_lock()?;
        Ok(Self {
            dir,
            lock: Some(lock),
        })
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Windows cannot delete the lock file while it is open.
        self.lock.take();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Removes what apps that are gone left behind.
fn remove_leftovers(root: &Path) {
    for old in fs::read_dir(root).into_iter().flatten().flatten() {
        // No lock file: an app that is just starting.
        let Ok(lock) = File::options().write(true).open(old.path().join(LOCK)) else {
            continue;
        };
        if lock.try_lock().is_ok() {
            drop(lock);
            let _ = fs::remove_dir_all(old.path());
        }
    }
}

/// The files that tell Claude about the servers of one run. They hold the token.
#[derive(Clone)]
pub(super) struct RunFiles {
    root: PathBuf,
    folder: Arc<Mutex<Option<Folder>>>,
}

impl RunFiles {
    pub(super) fn new(data: &Path) -> Self {
        Self {
            root: data.join("mcp").join("runs"),
            folder: Default::default(),
        }
    }

    /// Slow, like the others here: for worker threads.
    pub(super) fn remove_leftovers(&self) {
        remove_leftovers(&self.root);
    }

    fn write(&self, servers: &[McpServer]) -> io::Result<RunFile> {
        let mut folder = self.folder.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = match &mut *folder {
            Some(folder) => folder,
            none => none.insert(Folder::open(&self.root)?),
        };
        let file = RunFile(folder.dir.join(format!("{}.json", ::panes::token::new()?)));
        mcp::write_claude_config(&file.0, servers)?;
        Ok(file)
    }

    /// Removes them all, when the app ends.
    pub(super) fn close(&self) {
        self.folder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

/// Gone when this is dropped.
pub(crate) struct RunFile(PathBuf);

impl RunFile {
    /// Only where the file is goes into the request, which ends up on a command line.
    fn give_to(&self, req: &mut RunRequest) {
        req.mcp_config = Some(self.0.clone());
    }
}

impl Drop for RunFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        // Left when it could not be written to the end.
        let _ = fs::remove_file(self.0.with_extension("json.tmp"));
    }
}

/// The servers a project brings along for Claude.
fn servers_of_project(folder: &Path) -> Vec<McpServer> {
    fs::read_to_string(folder.join(".mcp.json"))
        .map(|text| mcp::discover::parse_servers(&text, "mcpServers"))
        .unwrap_or_default()
}

/// Whether a rule allows tools of this program.
fn is_rule_for(rule: &str, name: &str) -> bool {
    rule.strip_prefix("mcp__")
        .and_then(|r| r.strip_prefix(server_name(name).as_str()))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("__"))
}

impl Panes {
    /// The server of the program, if it is running and offers tools.
    fn server(&self) -> Option<McpServer> {
        let r = self.running.as_ref()?;
        let access = self.access.get(&r.spec.name)?;
        let port = access.port.filter(|p| *p != 0)?;
        (!access.token.is_empty()).then(|| server(&r.spec.name, port, &access.token))
    }
}

impl Workbench {
    fn pane_server_for(&self, chat_id: i64, provider: Provider, cwd: &Path) -> Option<McpServer> {
        let r = self.panes.running.as_ref()?;
        let chat = self.db.chat_folder(chat_id).ok().flatten();
        let case = Case {
            provider,
            open: self.workspace.as_deref(),
            remote: self.remote.is_some(),
            chat: chat.as_deref(),
            cwd,
            attempt: self.attempt_dir_for(chat_id).is_some(),
            assistant: self.assistant.chat == Some(chat_id),
            program: r.folder.as_deref(),
            ready: r.ready && r.program.is_some(),
        };
        case.gets_tools().then(|| self.panes.server()).flatten()
    }

    /// Call right before a run starts: gives it the tools of the pane, if they are for its chat.
    /// Keep the result until the run is over.
    pub(crate) async fn add_pane_tools(
        this: &WeakEntity<Self>,
        chat_id: i64,
        provider: Provider,
        req: &mut RunRequest,
        cx: &mut AsyncWindowContext,
    ) -> Option<RunFile> {
        let cwd = req.cwd.clone()?;
        let (pane, servers, files) = this
            .update(cx, |this, _| {
                let pane = this.pane_server_for(chat_id, provider, &cwd)?;
                Some((pane, this.mcp.servers.clone(), this.panes.files.clone()))
            })
            .ok()
            .flatten()?;
        let written = cx
            .background_spawn(async move {
                let servers = with_pane(servers, &servers_of_project(&cwd), pane)?;
                files.write(&servers).map_err(|e| e.to_string())
            })
            .await;
        match written {
            Ok(file) => {
                file.give_to(req);
                Some(file)
            }
            Err(why) => {
                this.update(cx, |this, cx| {
                    let text = format!("Claude does not have the tools of the pane: {why}.");
                    this.chat_notice(chat_id, text);
                    cx.notify();
                })
                .ok();
                None
            }
        }
    }

    /// Takes back what the user allowed for the tools of a program. For when it is removed or its
    /// command changes: the yes was for the program before.
    #[allow(dead_code)] // for the settings card
    pub(super) fn forget_pane_permission(&mut self, name: &str) {
        self.settings
            .allowed_tools
            .retain(|rule| !is_rule_for(rule, name));
        self.settings.save_tools(&self.db);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef";

    fn own(name: &str, enabled: bool) -> McpServer {
        McpServer {
            name: name.into(),
            transport: Transport::Stdio {
                command: "npx".into(),
                args: vec!["server".into()],
                env: vec![("KEY".into(), "value".into())],
            },
            enabled,
            trusted: true,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[core::prelude::v1::test]
    fn only_chats_working_in_the_open_project_get_tools() {
        let (a, b) = (Path::new("/work/a"), Path::new("/work/b"));
        let yes = Case {
            provider: Provider::Claude,
            open: Some(a),
            remote: false,
            chat: Some("/work/a"),
            cwd: a,
            attempt: false,
            assistant: false,
            program: Some(a),
            ready: true,
        };
        #[rustfmt::skip]
        let table = [
            ("a chat of the open project", yes, true),
            ("Codex", Case { provider: Provider::Codex, ..yes }, false),
            ("Cursor", Case { provider: Provider::Cursor, ..yes }, false),
            ("no folder is open", Case { open: None, chat: None, program: None, ..yes }, false),
            ("a project on a server", Case { remote: true, ..yes }, false),
            ("its chat", Case { remote: true, chat: Some("ssh:h:/work/a"), ..yes }, false),
            ("a chat of another project", Case { chat: Some("/work/b"), cwd: b, ..yes }, false),
            // Its folder is gone, so it works in the open one.
            ("a chat of a lost project", Case { chat: Some("/work/b"), ..yes }, false),
            ("a chat without a project", Case { chat: None, ..yes }, false),
            ("another folder of the project", Case { cwd: Path::new("/work/a/x"), ..yes }, false),
            ("an attempt in its copy", Case { attempt: true, cwd: b, ..yes }, false),
            ("an attempt anywhere", Case { attempt: true, ..yes }, false),
            ("the assistant on screen", Case { assistant: true, ..yes }, false),
            ("the program of another project", Case { program: Some(b), ..yes }, false),
            ("a program without a project", Case { program: None, ..yes }, false),
            ("a program that is not ready", Case { ready: false, ..yes }, false),
        ];
        for (what, case, tools) in table {
            assert_eq!(case.gets_tools(), tools, "{what}");
        }
    }

    #[core::prelude::v1::test]
    fn the_users_servers_stay_as_they_are() {
        let mine = vec![own("github", true), own("off", false)];
        let all = with_pane(mine.clone(), &[], server("tutor", 4711, TOKEN)).unwrap();
        assert_eq!(all[..2], mine);
        let config: serde_json::Value = serde_json::from_str(&mcp::claude_config(&all)).unwrap();
        let before: serde_json::Value = serde_json::from_str(&mcp::claude_config(&mine)).unwrap();
        let servers = &config["mcpServers"];
        assert_eq!(servers["github"], before["mcpServers"]["github"]);
        assert_eq!(servers.as_object().unwrap().len(), 2);
        let pane = &servers["pane-tutor"];
        assert_eq!(pane["type"], "http");
        assert_eq!(pane["url"], "http://127.0.0.1:4711/mcp");
        assert_eq!(pane["headers"]["Authorization"], format!("Bearer {TOKEN}"));
        // Claude asks before it uses them.
        assert!(!all[2].trusted);
    }

    #[core::prelude::v1::test]
    fn a_server_of_the_same_name_is_not_replaced() {
        for name in ["pane-tutor", "Pane-Tutor"] {
            for on in [true, false] {
                let mine = vec![own(name, on)];
                assert!(with_pane(mine, &[], server("tutor", 1, TOKEN)).is_err());
            }
            let project = [own(name, true)];
            assert!(with_pane(vec![], &project, server("tutor", 1, TOKEN)).is_err());
        }
        let near = vec![own("tutor", true), own("pane-tutor2", true)];
        assert!(with_pane(near, &[], server("tutor", 1, TOKEN)).is_ok());
    }

    #[core::prelude::v1::test]
    fn servers_of_the_project_are_read() {
        let d = scratch("pane-project-servers");
        assert!(servers_of_project(&d).is_empty());
        let text = r#"{"mcpServers":{"pane-tutor":{"command":"x"}}}"#;
        fs::write(d.join(".mcp.json"), text).unwrap();
        assert_eq!(servers_of_project(&d)[0].name, "pane-tutor");
        fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn names_of_panes_are_reserved() {
        assert!(is_reserved("pane-a") && is_reserved("PANE-a") && is_reserved("pane-"));
        assert!(!is_reserved("pane") && !is_reserved("panes-a") && !is_reserved("größe"));
        assert_eq!(unreserved("github"), "github");
        assert_eq!(unreserved("pane-Pane-github"), "github");
        assert_eq!(unreserved("pane-"), "server");
    }

    #[core::prelude::v1::test]
    fn a_run_file_lives_as_long_as_its_run() {
        let d = scratch("pane-run-file");
        let files = RunFiles::new(&d);
        let servers = [server("tutor", 4711, TOKEN)];
        let (one, two) = (
            files.write(&servers).unwrap(),
            files.write(&servers).unwrap(),
        );
        assert_ne!(one.0, two.0);
        assert!(!one.0.to_string_lossy().contains(TOKEN));
        assert!(fs::read_to_string(&one.0).unwrap().contains(TOKEN));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&one.0).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let gone = one.0.clone();
        drop(one);
        assert!(!gone.exists() && two.0.exists());
        files.close();
        assert!(!two.0.exists());
        assert_eq!(fs::read_dir(&files.root).unwrap().count(), 0);
        fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn the_token_is_not_in_what_a_run_is_started_with() {
        let d = scratch("pane-token");
        let files = RunFiles::new(&d);
        let all = with_pane(vec![own("github", true)], &[], server("tutor", 4711, TOKEN)).unwrap();
        let file = files.write(&all).unwrap();
        let mut req = RunRequest {
            config_dir: d.clone(),
            prompt: "hi".into(),
            resume: None,
            cwd: None,
            allow_edits: false,
            model: None,
            effort: None,
            allowed_tools: vec![],
            ask: true,
            approved_removals: vec![],
            allow_shell: false,
            instructions: String::new(),
            mcp_config: None,
            mcp_own: vec![],
            extra_args: vec![],
            images: vec![],
        };
        file.give_to(&mut req);
        assert_eq!(req.mcp_config.as_ref(), Some(&file.0));
        // The command line is made of nothing else.
        let all = format!("{req:?}");
        assert!(!all.contains(TOKEN) && !all.contains("pane-tutor"), "{all}");
        files.close();
        fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn only_files_of_apps_that_are_gone_are_removed() {
        let d = scratch("pane-leftovers");
        let (other, own) = (RunFiles::new(&d), RunFiles::new(&d));
        let running = other.write(&[server("tutor", 1, TOKEN)]).unwrap();
        let crashed = own.root.join("crashed");
        fs::create_dir_all(&crashed).unwrap();
        fs::write(crashed.join(LOCK), "").unwrap();
        fs::write(crashed.join("a.json"), TOKEN).unwrap();
        own.remove_leftovers();
        assert!(!crashed.exists());
        assert!(running.0.exists());
        other.close();
        fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn permission_is_found_by_the_exact_program() {
        for rule in ["mcp__pane-tutor", "mcp__pane-tutor__run"] {
            assert!(is_rule_for(rule, "tutor"), "{rule}");
        }
        for rule in [
            "mcp__pane-tutor2",
            "mcp__pane-tutor-b__run",
            "mcp__tutor",
            "Bash(ls:*)",
        ] {
            assert!(!is_rule_for(rule, "tutor"), "{rule}");
        }
    }
}
