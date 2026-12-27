//! A running language server: JSON-RPC over its stdin/stdout, document sync, and typed
//! requests for the features the editor uses.
use crate::servers::ServerSpec;
use crate::symbols::{self, Symbol};
use crate::transport::{read_message, write_message};
use crate::twins;
use crate::uri::{path_to_uri_string, uri_to_path};
use lsp_types::{
    CodeAction, CodeActionOrCommand, CompletionResponse, Diagnostic, GotoDefinitionResponse, Hover,
    Location, LocationLink, Position, Range, SignatureHelp, WorkspaceEdit,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};

/// Something the server reported on its own.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerEvent {
    /// The full, current list of problems in one file (replaces the previous list).
    Diagnostics {
        path: PathBuf,
        diagnostics: Vec<Diagnostic>,
    },
    /// Background work (such as indexing) started, moved on, or ended.
    Progress {
        token: String,
        title: Option<String>,
        done: bool,
    },
    /// A message for the user (errors and warnings only).
    Message { error: bool, text: String },
    /// A command the user picked wants this edit made. Answer with [`Server::answer_edit`]
    /// once it is (or is not) done.
    ApplyEdit { id: Value, edit: WorkspaceEdit },
    /// The server process ended; the text says why when known.
    Exited(String),
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not start the language server: {0}")]
    Start(std::io::Error),
    #[error("the language server stopped")]
    Stopped,
    #[error("the language server stopped: {0}")]
    Exited(String),
    #[error("the language server did not answer in time")]
    Timeout,
    #[error("the language server answered with an error: {0}")]
    Server(String),
    #[error("the language server sent an answer that could not be read: {0}")]
    Decode(String),
}

type Reply = Result<Value, Error>;
type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Reply>>>>;

/// How long a request may take (the first ones can be slow while a big project loads).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the server gets to start up.
const INIT_TIMEOUT: Duration = Duration::from_secs(120);
/// The end of stderr kept for the "it stopped" message.
const STDERR_KEEP: usize = 4096;

#[derive(Clone, Copy)]
struct DocState {
    version: i32,
    hash: u64,
}

/// A started language server. Dropping it kills the process.
pub struct Server {
    pub name: &'static str,
    out: mpsc::UnboundedSender<Value>,
    pending: Pending,
    next_id: AtomicI64,
    docs: Mutex<HashMap<String, DocState>>,
    capabilities: Mutex<Value>,
    /// Commands of the user running right now; edits the server asks for are only passed on
    /// while there is one.
    commands: Arc<AtomicUsize>,
    _child: Mutex<Option<Child>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A panic while holding one of these locks leaves plain data behind; keep going.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn text_hash(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl Server {
    /// Starts the server for the folder `root` and runs the `initialize` handshake.
    /// Must be called inside a tokio runtime.
    pub async fn start(
        spec: &ServerSpec,
        root: &Path,
    ) -> Result<(Arc<Server>, mpsc::UnboundedReceiver<ServerEvent>), Error> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        agents::quiet(&mut cmd);
        let mut child = cmd.spawn().map_err(Error::Start)?;
        let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(Error::Stopped);
        };

        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel::<ServerEvent>();
        let pending: Pending = Arc::default();
        let commands: Arc<AtomicUsize> = Arc::default();

        tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                if write_message(&mut stdin, &msg).await.is_err() {
                    break;
                }
            }
        });
        let tail = Arc::new(Mutex::new(Vec::<u8>::new()));
        let tail_w = tail.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut t = lock(&tail_w);
                t.extend_from_slice(&buf[..n]);
                if t.len() > STDERR_KEEP * 2 {
                    let cut = t.len() - STDERR_KEEP;
                    t.drain(..cut);
                }
            }
        });
        let root_uri = path_to_uri_string(root);
        {
            let (commands, pending, out, events, root_uri) = (
                commands.clone(),
                pending.clone(),
                out_tx.clone(),
                ev_tx.clone(),
                root_uri.clone(),
            );
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                while let Ok(Some(msg)) = read_message(&mut reader).await {
                    let may_edit = commands.load(Ordering::SeqCst) > 0;
                    dispatch(msg, &pending, &out, &events, &root_uri, may_edit);
                }
                // Everything still waiting gets an error instead of hanging.
                for (_, tx) in lock(&pending).drain() {
                    let _ = tx.send(Err(Error::Stopped));
                }
                // Give stderr a moment to be read to its end.
                tokio::time::sleep(Duration::from_millis(100)).await;
                let err = String::from_utf8_lossy(&lock(&tail)).trim().to_string();
                let last = err.lines().last().unwrap_or("").to_string();
                let _ = events.send(ServerEvent::Exited(last));
            });
        }

        let server = Arc::new(Server {
            name: spec.name,
            out: out_tx,
            pending,
            next_id: AtomicI64::new(1),
            docs: Mutex::default(),
            capabilities: Mutex::new(Value::Null),
            commands,
            _child: Mutex::new(Some(child)),
        });
        let folder_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let init = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "sennit" },
            "rootUri": root_uri,
            "workspaceFolders": [{ "uri": root_uri, "name": folder_name }],
            "capabilities": client_capabilities(),
        });
        let mut ev_rx = ev_rx;
        let res = match server.request_with("initialize", init, INIT_TIMEOUT).await {
            Ok(r) => r,
            Err(Error::Stopped) => {
                // It died while starting: its last error line says why.
                let why = tokio::time::timeout(Duration::from_secs(1), async {
                    while let Some(ev) = ev_rx.recv().await {
                        if let ServerEvent::Exited(why) = ev {
                            return why;
                        }
                    }
                    String::new()
                })
                .await
                .unwrap_or_default();
                return Err(if why.is_empty() {
                    Error::Stopped
                } else {
                    Error::Exited(why)
                });
            }
            Err(e) => return Err(e),
        };
        *lock(&server.capabilities) = res.get("capabilities").cloned().unwrap_or(Value::Null);
        server.notify("initialized", json!({}));
        Ok((server, ev_rx))
    }

    /// Whether the server said it supports a feature (`capabilities.<key>` present and
    /// not `false`).
    pub fn supports(&self, key: &str) -> bool {
        match lock(&self.capabilities).get(key) {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(_) => true,
        }
    }

    /// A list of strings inside the server's capabilities, by JSON pointer.
    fn capability_list(&self, pointer: &str) -> Vec<String> {
        lock(&self.capabilities)
            .pointer(pointer)
            .and_then(Value::as_array)
            .map(|v| {
                v.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Characters that open the parameter hints when typed.
    pub fn signature_triggers(&self) -> Vec<char> {
        self.capability_list("/signatureHelpProvider/triggerCharacters")
            .iter()
            .filter_map(|s| s.chars().next())
            .collect()
    }

    fn notify(&self, method: &str, params: Value) {
        let _ = self
            .out
            .send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    async fn request_with(&self, method: &str, params: Value, timeout: Duration) -> Reply {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if self.out.send(msg).is_err() {
            lock(&self.pending).remove(&id);
            return Err(Error::Stopped);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(Error::Stopped),
            Err(_) => {
                lock(&self.pending).remove(&id);
                // Tell the server it may stop working on it.
                self.notify("$/cancelRequest", json!({ "id": id }));
                Err(Error::Timeout)
            }
        }
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, Error> {
        let v = self.request_with(method, params, REQUEST_TIMEOUT).await?;
        serde_json::from_value(v).map_err(|e| Error::Decode(e.to_string()))
    }

    // ---- documents ----

    /// Tells the server a file is open with this text (or sends the new text if it already
    /// was). Cheap to call again with unchanged text.
    pub fn open(&self, path: &Path, language_id: &str, text: &str) {
        let uri = path_to_uri_string(path);
        let mut docs = lock(&self.docs);
        if docs.contains_key(&uri) {
            drop(docs);
            self.change(path, text);
            return;
        }
        docs.insert(
            uri.clone(),
            DocState {
                version: 1,
                hash: text_hash(text),
            },
        );
        drop(docs);
        self.notify(
            "textDocument/didOpen",
            json!({ "textDocument": {
                "uri": uri, "languageId": language_id, "version": 1, "text": text,
            }}),
        );
    }

    /// Sends the file's whole new text, if it changed since last sent. Unopened files are
    /// ignored.
    pub fn change(&self, path: &Path, text: &str) {
        let uri = path_to_uri_string(path);
        let hash = text_hash(text);
        let version = {
            let mut docs = lock(&self.docs);
            let Some(d) = docs.get_mut(&uri) else {
                return;
            };
            if d.hash == hash {
                return;
            }
            d.version += 1;
            d.hash = hash;
            d.version
        };
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }],
            }),
        );
    }

    pub fn is_open(&self, path: &Path) -> bool {
        lock(&self.docs).contains_key(&path_to_uri_string(path))
    }

    pub fn saved(&self, path: &Path) {
        if self.is_open(path) {
            self.notify(
                "textDocument/didSave",
                json!({ "textDocument": { "uri": path_to_uri_string(path) } }),
            );
        }
    }

    pub fn close(&self, path: &Path) {
        let uri = path_to_uri_string(path);
        if lock(&self.docs).remove(&uri).is_some() {
            self.notify(
                "textDocument/didClose",
                json!({ "textDocument": { "uri": uri } }),
            );
        }
    }

    // ---- features ----

    fn at(path: &Path, pos: Position) -> Value {
        json!({
            "textDocument": { "uri": path_to_uri_string(path) },
            "position": { "line": pos.line, "character": pos.character },
        })
    }

    pub async fn completion(
        &self,
        path: &Path,
        pos: Position,
    ) -> Result<Option<CompletionResponse>, Error> {
        self.request("textDocument/completion", Self::at(path, pos))
            .await
    }

    pub async fn hover(&self, path: &Path, pos: Position) -> Result<Option<Hover>, Error> {
        self.request("textDocument/hover", Self::at(path, pos))
            .await
    }

    /// Where the symbol is defined, as links (plain locations are turned into links).
    pub async fn definition(&self, path: &Path, pos: Position) -> Result<Vec<LocationLink>, Error> {
        let r: Option<GotoDefinitionResponse> = self
            .request("textDocument/definition", Self::at(path, pos))
            .await?;
        let link = |l: Location| LocationLink {
            origin_selection_range: None,
            target_uri: l.uri,
            target_range: l.range,
            target_selection_range: l.range,
        };
        Ok(match r {
            None => Vec::new(),
            Some(GotoDefinitionResponse::Scalar(l)) => vec![link(l)],
            Some(GotoDefinitionResponse::Array(v)) => v.into_iter().map(link).collect(),
            Some(GotoDefinitionResponse::Link(v)) => v,
        })
    }

    pub async fn references(&self, path: &Path, pos: Position) -> Result<Vec<Location>, Error> {
        let mut params = Self::at(path, pos);
        params["context"] = json!({ "includeDeclaration": true });
        let r: Option<Vec<Location>> = self.request("textDocument/references", params).await?;
        Ok(twins::places(r.unwrap_or_default()))
    }

    pub async fn rename(
        &self,
        path: &Path,
        pos: Position,
        new_name: &str,
    ) -> Result<Option<WorkspaceEdit>, Error> {
        let mut params = Self::at(path, pos);
        params["newName"] = json!(new_name);
        let r: Option<WorkspaceEdit> = self.request("textDocument/rename", params).await?;
        Ok(r.map(twins::edit))
    }

    /// The functions, types and other names of a file, in its order.
    pub async fn outline(&self, path: &Path) -> Result<Vec<Symbol>, Error> {
        let params = json!({ "textDocument": { "uri": path_to_uri_string(path) } });
        let r: Value = self.request("textDocument/documentSymbol", params).await?;
        Ok(symbols::outline(&r))
    }

    /// Names in the whole project that match `query`; how loosely is up to the server.
    pub async fn find_symbols(&self, query: &str) -> Result<Vec<(PathBuf, Symbol)>, Error> {
        let params = json!({ "query": query });
        let r: Value = self.request("workspace/symbol", params).await?;
        // Looks up real paths, which can be slow on a network disk.
        Ok(tokio::task::spawn_blocking(move || symbols::found(&r))
            .await
            .unwrap_or_default())
    }

    /// Quick fixes and refactorings for a range, best first. Left out are the ones that
    /// cannot be done here: disabled, or a command only another editor knows.
    pub async fn code_actions(
        &self,
        path: &Path,
        range: Range,
        diagnostics: &[Diagnostic],
    ) -> Result<Vec<CodeAction>, Error> {
        let params = json!({
            "textDocument": { "uri": path_to_uri_string(path) },
            "range": range,
            "context": { "diagnostics": diagnostics, "triggerKind": 1 },
        });
        let r: Option<Vec<CodeActionOrCommand>> =
            self.request("textDocument/codeAction", params).await?;
        Ok(usable_actions(
            r.unwrap_or_default(),
            &self.capability_list("/executeCommandProvider/commands"),
            self.resolves_actions(),
        ))
    }

    fn resolves_actions(&self) -> bool {
        lock(&self.capabilities).pointer("/codeActionProvider/resolveProvider")
            == Some(&Value::Bool(true))
    }

    /// Fills in the edit of an action, for servers that work it out only once it is picked.
    pub async fn resolve_action(&self, action: CodeAction) -> Result<CodeAction, Error> {
        let mut done = if action.edit.is_none() && self.resolves_actions() {
            self.request("codeAction/resolve", json!(action)).await?
        } else {
            action
        };
        done.edit = done.edit.map(twins::edit);
        Ok(done)
    }

    /// Runs a command the user picked. Its edits arrive as [`ServerEvent::ApplyEdit`].
    /// Commands the server does not offer are skipped.
    pub async fn run_command(&self, command: &lsp_types::Command) -> Result<(), Error> {
        if !self
            .capability_list("/executeCommandProvider/commands")
            .contains(&command.command)
        {
            return Ok(());
        }
        let _running = Running::new(&self.commands);
        let params = json!({
            "command": command.command,
            "arguments": command.arguments.clone().unwrap_or_default(),
        });
        self.request_with("workspace/executeCommand", params, REQUEST_TIMEOUT)
            .await
            .map(|_| ())
    }

    /// Tells the server whether the edit it asked for was made.
    pub fn answer_edit(&self, id: Value, applied: bool) {
        let _ = self
            .out
            .send(json!({ "jsonrpc": "2.0", "id": id, "result": { "applied": applied } }));
    }

    /// The signatures of the call around `pos`, if it is inside one.
    pub async fn signature_help(
        &self,
        path: &Path,
        pos: Position,
    ) -> Result<Option<SignatureHelp>, Error> {
        self.request("textDocument/signatureHelp", Self::at(path, pos))
            .await
    }

    /// Asks the server to stop, then lets the process go (it is killed when dropped).
    pub async fn shutdown(&self) {
        let _ = self
            .request_with("shutdown", Value::Null, Duration::from_secs(2))
            .await;
        self.notify("exit", Value::Null);
    }
}

/// Counts a running command, also when its request is dropped halfway.
struct Running<'a>(&'a AtomicUsize);

impl<'a> Running<'a> {
    fn new(n: &'a AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        Running(n)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn usable_actions(
    list: Vec<CodeActionOrCommand>,
    commands: &[String],
    resolves: bool,
) -> Vec<CodeAction> {
    let mut out: Vec<CodeAction> = list
        .into_iter()
        .map(|a| match a {
            CodeActionOrCommand::CodeAction(a) => a,
            CodeActionOrCommand::Command(c) => CodeAction {
                title: c.title.clone(),
                command: Some(c),
                ..Default::default()
            },
        })
        .filter(|a| {
            let runs = a
                .command
                .as_ref()
                .is_some_and(|c| commands.contains(&c.command));
            let resolvable = resolves && a.data.is_some();
            a.disabled.is_none() && (a.edit.is_some() || runs || resolvable)
        })
        .collect();
    // Stable: within a group the server's own order stays.
    out.sort_by_key(|a| {
        let fix = a
            .kind
            .as_ref()
            .is_some_and(|k| k.as_str().starts_with("quickfix"));
        (!fix, a.is_preferred != Some(true))
    });
    out
}

fn client_capabilities() -> Value {
    // Every kind the protocol has.
    let symbol_kinds: Vec<u32> = (1..=26).collect();
    json!({
        "general": { "positionEncodings": ["utf-16"] },
        "window": { "workDoneProgress": true, "showMessage": {} },
        "workspace": {
            "workspaceFolders": true,
            "configuration": true,
            "applyEdit": true,
            "executeCommand": {},
            "symbol": { "symbolKind": { "valueSet": symbol_kinds } },
            "workspaceEdit": { "documentChanges": true },
        },
        "textDocument": {
            "synchronization": { "didSave": true, "dynamicRegistration": false },
            "completion": {
                "completionItem": {
                    "snippetSupport": false,
                    "documentationFormat": ["markdown", "plaintext"],
                },
                "contextSupport": true,
            },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
            "definition": { "linkSupport": true },
            "references": {},
            "documentSymbol": {
                "hierarchicalDocumentSymbolSupport": true,
                "symbolKind": { "valueSet": symbol_kinds },
            },
            "rename": { "prepareSupport": false },
            "codeAction": {
                "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                    "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                    "refactor.rewrite", "source", "source.organizeImports",
                ]}},
                "isPreferredSupport": true,
                "dataSupport": true,
                "resolveSupport": { "properties": ["edit"] },
            },
            "signatureHelp": {
                "signatureInformation": {
                    "documentationFormat": ["plaintext"],
                    "parameterInformation": { "labelOffsetSupport": true },
                    "activeParameterSupport": true,
                },
            },
            // `dataSupport`: what the server needs back to find the fix for a problem.
            "publishDiagnostics": { "relatedInformation": false, "dataSupport": true },
        },
    })
}

/// Handles one message from the server: an answer, a request it needs answered, or a
/// notification.
fn dispatch(
    msg: Value,
    pending: &Pending,
    out: &mpsc::UnboundedSender<Value>,
    events: &mpsc::UnboundedSender<ServerEvent>,
    root_uri: &str,
    may_edit: bool,
) {
    let method = msg.get("method").and_then(Value::as_str);
    let id = msg.get("id").cloned();
    match (method, id) {
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else { return };
            let Some(tx) = lock(pending).remove(&id) else {
                return;
            };
            let reply = match msg.get("error") {
                Some(e) => Err(Error::Server(
                    e.get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                        .to_string(),
                )),
                None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = tx.send(reply);
        }
        (Some(method), Some(id)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            if method == "workspace/applyEdit" && may_edit {
                let edit = params.get("edit").cloned().unwrap_or(Value::Null);
                if let Ok(edit) = serde_json::from_value::<WorkspaceEdit>(edit) {
                    let edit = twins::edit(edit);
                    let _ = events.send(ServerEvent::ApplyEdit { id, edit });
                    return;
                }
            }
            let reply = match server_request(method, &params, root_uri) {
                Some(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                None => json!({ "jsonrpc": "2.0", "id": id, "error": {
                    "code": -32601, "message": "method not supported",
                }}),
            };
            let _ = out.send(reply);
        }
        (Some(method), None) => {
            if let Some(ev) = notification(method, msg.get("params").unwrap_or(&Value::Null)) {
                let _ = events.send(ev);
            }
        }
        (None, None) => {}
    }
}

/// The answer to a request the server sends us; `None` if not supported.
fn server_request(method: &str, params: &Value, root_uri: &str) -> Option<Value> {
    Some(match method {
        // No settings of our own: one `null` per item asked for (the server's defaults).
        "workspace/configuration" => {
            let n = params
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            Value::Array(vec![Value::Null; n])
        }
        "workspace/workspaceFolders" => json!([{ "uri": root_uri, "name": "" }]),
        "window/workDoneProgress/create"
        | "client/registerCapability"
        | "client/unregisterCapability"
        | "window/showMessageRequest"
        | "workspace/diagnostic/refresh"
        | "workspace/semanticTokens/refresh"
        | "workspace/inlayHint/refresh"
        | "workspace/codeLens/refresh" => Value::Null,
        // Edits are only ever applied by the user's own action (rename, a quick fix): one
        // that comes while no command of theirs runs is refused.
        "workspace/applyEdit" => json!({ "applied": false }),
        _ => return None,
    })
}

fn notification(method: &str, p: &Value) -> Option<ServerEvent> {
    match method {
        "textDocument/publishDiagnostics" => {
            let path = uri_to_path(p.get("uri")?.as_str()?)?;
            let diagnostics =
                serde_json::from_value(p.get("diagnostics")?.clone()).unwrap_or_default();
            Some(ServerEvent::Diagnostics { path, diagnostics })
        }
        "$/progress" => {
            let token = match p.get("token")? {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let v = p.get("value")?;
            let kind = v.get("kind")?.as_str()?;
            let title = v.get("title").and_then(Value::as_str).map(str::to_owned);
            Some(ServerEvent::Progress {
                token,
                title,
                done: kind == "end",
            })
        }
        "window/showMessage" => {
            // 1 = error, 2 = warning; info and log messages are not shown.
            let level = p.get("type")?.as_i64()?;
            let text = p.get("message")?.as_str()?.to_string();
            (level <= 2).then_some(ServerEvent::Message {
                error: level == 1,
                text,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_server_requests() {
        let r = server_request(
            "workspace/configuration",
            &json!({"items": [{}, {}]}),
            "file:///w",
        );
        assert_eq!(r, Some(json!([null, null])));
        assert_eq!(
            server_request("workspace/applyEdit", &json!({}), "file:///w"),
            Some(json!({"applied": false}))
        );
        assert_eq!(
            server_request("custom/thing", &json!({}), "file:///w"),
            None
        );
    }

    #[test]
    fn passes_edits_on_only_while_a_command_runs() {
        let msg =
            json!({"id": 7, "method": "workspace/applyEdit", "params": {"edit": {"changes": {}}}});
        let (out, mut sent) = mpsc::unbounded_channel();
        let (events, mut got) = mpsc::unbounded_channel();
        let pending = Pending::default();
        dispatch(msg.clone(), &pending, &out, &events, "file:///w", false);
        assert!(got.try_recv().is_err());
        assert_eq!(
            sent.try_recv().unwrap()["result"],
            json!({"applied": false})
        );
        dispatch(msg, &pending, &out, &events, "file:///w", true);
        assert!(matches!(
            got.try_recv(),
            Ok(ServerEvent::ApplyEdit { id, .. }) if id == json!(7)
        ));
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn offers_only_actions_that_can_be_done_and_fixes_first() {
        let list: Vec<CodeActionOrCommand> = serde_json::from_value(json!([
            {"title": "extract", "kind": "refactor.extract", "edit": {}},
            {"title": "client only", "command": "editor.showHints"},
            {"title": "server command", "command": "srv.fix"},
            {"title": "fix", "kind": "quickfix", "data": 1},
            {"title": "best fix", "kind": "quickfix", "isPreferred": true, "edit": {}},
            {"title": "off", "kind": "quickfix", "edit": {}, "disabled": {"reason": "no"}},
        ]))
        .unwrap();
        let titles = |resolves| -> Vec<String> {
            usable_actions(list.clone(), &["srv.fix".into()], resolves)
                .into_iter()
                .map(|a| a.title)
                .collect()
        };
        assert_eq!(
            titles(true),
            ["best fix", "fix", "extract", "server command"]
        );
        assert_eq!(titles(false), ["best fix", "extract", "server command"]);
    }

    #[test]
    fn reads_notifications() {
        let d = notification(
            "textDocument/publishDiagnostics",
            &json!({"uri": "file:///w/a.rs", "diagnostics": [{
                "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 4}},
                "severity": 1, "message": "bad"
            }]}),
        );
        match d {
            Some(ServerEvent::Diagnostics { path, diagnostics }) => {
                assert_eq!(path, PathBuf::from("/w/a.rs"));
                assert_eq!(diagnostics[0].message, "bad");
            }
            other => panic!("{other:?}"),
        }
        let p = notification(
            "$/progress",
            &json!({"token": 3, "value": {"kind": "begin", "title": "Indexing"}}),
        );
        assert_eq!(
            p,
            Some(ServerEvent::Progress {
                token: "3".into(),
                title: Some("Indexing".into()),
                done: false
            })
        );
        assert!(notification("window/showMessage", &json!({"type": 3, "message": "hi"})).is_none());
        assert!(notification("unknown", &json!({})).is_none());
    }
}
