//! Language servers in the workbench: one server per language family for the open local
//! folder, started when a file of that language is opened (if there is one, see `market.rs`). Feeds the
//! editors' hooks, keeps the server's copy of open files current, and collects problems.
use super::edit_ops;
use super::files::file_name;
use super::Workbench;
use crate::bridge;
use crate::ext_info::ExtSource;
use crate::lsp_providers::{Doc, EditorDefinition, EditorHover, LspCodeActions, LspCompletion};
use crate::shape::Corners as _;
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, RopeExt};
use gpui_kit::*;
use lsp::catalog::Entry;
use lsp_types::{Diagnostic, DiagnosticSeverity, DocumentChanges, TextEdit, WorkspaceEdit};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

actions!(
    lsp_cmds,
    [FindReferences, QuickFix, RenameSymbol, ShowProblems]
);

/// One server's state, by server key (`lsp::servers::server_key`).
pub(crate) enum Slot {
    Starting,
    Ready(Arc<lsp::Server>),
    /// There is no server for this language on this computer.
    Missing,
    /// Failed to start, or stopped; the text says which.
    Failed(String),
}

#[derive(Default)]
pub(crate) struct LspState {
    /// The folder the servers were started for.
    root: Option<PathBuf>,
    servers: HashMap<String, Slot>,
    /// Current problems per file, as the servers last reported them.
    pub(crate) diagnostics: BTreeMap<PathBuf, Vec<Diagnostic>>,
    /// Running background work per server key: token -> title.
    progress: HashMap<String, BTreeMap<String, String>>,
    /// Editors whose hooks point at a running server.
    attached: HashSet<EntityId>,
    /// The open files when quick fixes were last offered.
    offer_gens: EditGens,
    /// The open files when the user last ran a server's command, for the edits it asks for.
    command_gens: EditGens,
    _events: Vec<Task<()>>,
}

/// The rename box: its input, and the file and place being renamed.
pub(crate) struct RenameBox {
    pub input: Entity<InputState>,
    pub path: PathBuf,
    pub offset: usize,
    _sub: Subscription,
}

fn lang_of(path: &Path) -> &'static str {
    crate::workspace::language_name(path)
}

fn key_of(path: &Path) -> Option<String> {
    let lang = lang_of(path);
    (!lsp::servers::candidates(lang).is_empty()).then(|| lsp::servers::server_key(lang).to_string())
}

impl Workbench {
    fn lsp_enabled(&self) -> bool {
        self.remote.is_none() && self.settings.bool("lsp_enabled")
    }

    /// The running server for a file, if any.
    pub(crate) fn server_for(&self, path: &Path) -> Option<Arc<lsp::Server>> {
        match self.lsp.servers.get(&key_of(path)?) {
            Some(Slot::Ready(s)) => Some(s.clone()),
            _ => None,
        }
    }

    /// Stops every server and forgets their problems.
    fn lsp_reset(&mut self, cx: &mut Context<Self>) {
        let old: Vec<Arc<lsp::Server>> = self
            .lsp
            .servers
            .drain()
            .filter_map(|(_, s)| match s {
                Slot::Ready(s) => Some(s),
                _ => None,
            })
            .collect();
        for t in &self.tabs {
            if self.lsp.attached.remove(&t.editor.entity_id()) {
                for editor in t.editors() {
                    editor.update(cx, |e, cx| {
                        let l = e.lsp_mut();
                        l.code_action_providers.clear();
                        if let Some(d) = e.diagnostics_mut() {
                            d.clear();
                        }
                        cx.notify();
                    });
                }
            }
        }
        self.lsp = LspState::default();
        // Leaves only what the extensions answer.
        for i in 0..self.tabs.len() {
            let path = self.tabs[i].path.clone();
            for editor in self.editors_of(&path) {
                self.install_completions(&editor, &path, cx);
            }
        }
        if !old.is_empty() {
            cx.background_spawn(async move {
                let _ = bridge::run(async move {
                    for s in old {
                        s.shutdown().await;
                    }
                })
                .await;
            })
            .detach();
        }
        cx.notify();
    }

    /// Makes sure every open file has its server (starting it if needed) and that the
    /// servers belong to the open folder. Call after tabs open or the folder changes.
    pub(crate) fn lsp_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.lsp_enabled() {
            if !self.lsp.servers.is_empty() || !self.lsp.diagnostics.is_empty() {
                self.lsp_reset(cx);
            }
            return;
        }
        if self.lsp.root != self.workspace {
            self.lsp_reset(cx);
            self.lsp.root = self.workspace.clone();
        }
        for i in 0..self.tabs.len() {
            let path = self.tabs[i].path.clone();
            let Some(key) = key_of(&path) else { continue };
            match self.lsp.servers.get(&key) {
                None => self.start_server(key, &path, window, cx),
                Some(Slot::Ready(server)) => {
                    let server = server.clone();
                    if !self.lsp.attached.contains(&self.tabs[i].editor.entity_id()) {
                        self.attach(i, server, cx);
                    }
                }
                _ => {}
            }
        }
    }

    /// The keys of the running (or failed) servers for the languages of a catalog entry.
    fn keys_of<'a>(&'a self, entry: &'a Entry) -> impl Iterator<Item = (&'a String, &'a Slot)> {
        self.lsp
            .servers
            .iter()
            .filter(|(key, _)| lsp::catalog::for_language(key).is_some_and(|e| e.id == entry.id))
    }

    /// Why the server for an entry's languages does not run, if it failed.
    pub(crate) fn server_failure(&self, entry: &Entry) -> Option<String> {
        self.keys_of(entry).find_map(|(_, slot)| match slot {
            Slot::Failed(why) => Some(why.clone()),
            _ => None,
        })
    }

    /// Stops the servers if one of them is this entry's.
    pub(crate) fn stop_servers_of(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        if self
            .keys_of(entry)
            .any(|(_, slot)| matches!(slot, Slot::Ready(_)))
        {
            self.lsp_reset(cx);
        }
    }

    /// Looks for an entry's server again and starts it if a file needs it.
    pub(crate) fn restart_servers_of(
        &mut self,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stop_servers_of(entry, cx);
        let failed: Vec<String> = self
            .keys_of(entry)
            .filter(|(_, slot)| !matches!(slot, Slot::Starting))
            .map(|(key, _)| key.clone())
            .collect();
        for key in failed {
            self.lsp.servers.remove(&key);
        }
        self.lsp_sync(window, cx);
    }

    fn start_server(
        &mut self,
        key: String,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lang = lang_of(path);
        let root = self
            .lsp
            .root
            .clone()
            .or_else(|| path.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        self.lsp.servers.insert(key.clone(), Slot::Starting);
        let want_root = self.lsp.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let started = bridge::run(async move {
                let at = root.clone();
                let spec = tokio::task::spawn_blocking(move || {
                    lsp::servers::find_for(lang, &super::market::servers_dir(), &at)
                })
                .await
                .map_err(|e| Slot::Failed(e.to_string()))?
                .ok_or(Slot::Missing)?;
                let name = spec.name;
                lsp::Server::start(&spec, &root)
                    .await
                    .map_err(|e| Slot::Failed(format!("{name}: {e}")))
            })
            .await
            .unwrap_or_else(|e| Err(Slot::Failed(e)));
            this.update_in(cx, |this, window, cx| {
                // The folder changed meanwhile: this server is for the old one.
                if this.lsp.root != want_root || !this.lsp_enabled() {
                    return;
                }
                match started {
                    Ok((server, mut events)) => {
                        this.lsp.servers.insert(key.clone(), Slot::Ready(server));
                        let k = key.clone();
                        let task = cx.spawn_in(window, async move |this, cx| {
                            while let Some(ev) = events.recv().await {
                                let alive = this
                                    .update_in(cx, |this, window, cx| {
                                        this.on_lsp_event(&k, ev, window, cx)
                                    })
                                    .is_ok();
                                if !alive {
                                    break;
                                }
                            }
                        });
                        this.lsp._events.push(task);
                        this.lsp_sync(window, cx);
                    }
                    Err(slot) => {
                        this.lsp.servers.insert(key, slot);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens tab `i`'s file on the server and points its editor's hooks there.
    fn attach(&mut self, i: usize, server: Arc<lsp::Server>, cx: &mut Context<Self>) {
        let (editor, path) = (self.tabs[i].editor.clone(), self.tabs[i].path.clone());
        let text = editor.read(cx).value().to_string();
        server.open(&path, lsp::servers::language_id(lang_of(&path)), &text);
        self.lsp.attached.insert(editor.entity_id());
        self.hook_fixes(i, cx);
        for editor in self.editors_of(&path) {
            self.install_completions(&editor, &path, cx);
        }
        self.show_diagnostics(&path, cx);
    }

    /// Points the quick fix menu of tab `i`'s editors at its server, if one runs.
    pub(crate) fn hook_fixes(&self, i: usize, cx: &mut Context<Self>) {
        let t = &self.tabs[i];
        let Some(server) = self
            .server_for(&t.path)
            .filter(|s| self.lsp_enabled() && s.supports("codeActionProvider"))
        else {
            return;
        };
        for editor in t.editors() {
            let doc = Doc {
                server: server.clone(),
                path: t.path.clone(),
            };
            let wb = cx.entity().downgrade();
            editor.update(cx, |e, _| {
                e.lsp_mut().code_action_providers = vec![Rc::new(LspCodeActions { doc, wb })];
            });
        }
    }

    /// Points an editor's hover and "Go to definition" at the server (if running) and the
    /// extensions that answer for this file.
    pub(crate) fn install_code_info(
        &self,
        editor: &Entity<EditorState>,
        path: &Path,
        hover: Option<ExtSource>,
        definition: Option<ExtSource>,
        cx: &mut Context<Self>,
    ) {
        let server = |what: &str| {
            let server = self.server_for(path).filter(|_| self.lsp_enabled())?;
            server.supports(what).then(|| Doc {
                server,
                path: path.to_path_buf(),
            })
        };
        let hover = EditorHover {
            server: server("hoverProvider"),
            extensions: hover,
        };
        let definition = EditorDefinition {
            server: server("definitionProvider"),
            extensions: definition,
        };
        let (wb, me) = (cx.entity().downgrade(), path.to_path_buf());
        editor.update(cx, |e, _| {
            let l = e.lsp_mut();
            l.hover_provider =
                (hover.server.is_some() || hover.extensions.is_some()).then(|| Rc::new(hover) as _);
            l.definition_provider = (definition.server.is_some()
                || definition.extensions.is_some())
            .then(|| Rc::new(definition) as _);
            // Definitions in other files open them; the editor jumps within its own file.
            l.show_document = Some(Rc::new(move |params, window, cx| {
                let Some(target) = lsp::uri::uri_to_path(&params.uri.to_string()) else {
                    return false;
                };
                if target == me {
                    return false;
                }
                let line = params.selection.map(|r| r.start.line as usize);
                let wb = wb.clone();
                window.defer(cx, move |window, cx| {
                    wb.update(cx, |wb, cx| wb.open_file_at(target, line, window, cx))
                        .ok();
                });
                true
            }));
        });
    }

    /// The completion hook for a file: the server's (if running) with the extensions'
    /// merged in, else only the extensions'.
    pub(crate) fn completion_hook(
        &self,
        path: &Path,
        extensions: Option<Rc<dyn gpui_kit::component::input::CompletionProvider>>,
    ) -> Option<Rc<dyn gpui_kit::component::input::CompletionProvider>> {
        match self
            .server_for(path)
            .filter(|s| s.supports("completionProvider"))
        {
            Some(server) if self.lsp_enabled() => Some(Rc::new(LspCompletion {
                doc: Doc {
                    server,
                    path: path.to_path_buf(),
                },
                extensions,
            })),
            _ => extensions,
        }
    }

    fn on_lsp_event(
        &mut self,
        key: &str,
        ev: lsp::ServerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            lsp::ServerEvent::ApplyEdit { id, edit } => {
                let Some(Slot::Ready(server)) = self.lsp.servers.get(key) else {
                    return;
                };
                let (server, gens) = (server.clone(), self.lsp.command_gens.clone());
                cx.spawn_in(window, async move |this, cx| {
                    let done = apply_workspace_edit(&this, edit, gens, true, cx).await;
                    server.answer_edit(id, done.complete());
                    this.update(cx, |this, cx| {
                        // A command may ask for several edits, one after the other.
                        this.lsp.command_gens = this.edit_gens();
                        this.fix_done(&done, cx);
                    })
                    .ok();
                })
                .detach();
            }
            lsp::ServerEvent::Diagnostics { path, diagnostics } => {
                if diagnostics.is_empty() {
                    self.lsp.diagnostics.remove(&path);
                } else {
                    self.lsp.diagnostics.insert(path.clone(), diagnostics);
                }
                self.show_diagnostics(&path, cx);
            }
            lsp::ServerEvent::Progress { token, title, done } => {
                let p = self.lsp.progress.entry(key.to_string()).or_default();
                if done {
                    p.remove(&token);
                } else if let Some(t) = title {
                    p.insert(token, t);
                }
            }
            lsp::ServerEvent::Message { text, .. } => {
                let name = self.server_name(key);
                self.info_notice = format!("{name}: {text}");
            }
            lsp::ServerEvent::Exited(why) => {
                let name = self.server_name(key);
                let msg = if why.is_empty() {
                    format!("{name} stopped")
                } else {
                    format!("{name} stopped: {why}")
                };
                self.lsp.servers.insert(key.to_string(), Slot::Failed(msg));
                self.lsp.progress.remove(key);
                let gone: Vec<PathBuf> = self
                    .lsp
                    .diagnostics
                    .keys()
                    .filter(|p| key_of(p).as_deref() == Some(key))
                    .cloned()
                    .collect();
                for p in gone {
                    self.lsp.diagnostics.remove(&p);
                    self.show_diagnostics(&p, cx);
                }
            }
        }
        cx.notify();
    }

    fn server_name(&self, key: &str) -> String {
        match self.lsp.servers.get(key) {
            Some(Slot::Ready(s)) => s.name.to_string(),
            _ => "The language server".into(),
        }
    }

    /// Puts a file's current problems into its editor (squiggles and hover text).
    pub(crate) fn show_diagnostics(&mut self, path: &Path, cx: &mut Context<Self>) {
        let list = self.lsp.diagnostics.get(path).cloned().unwrap_or_default();
        for editor in self.editors_of(path) {
            let list = list.clone();
            editor.update(cx, |e, cx| {
                let rope = e.text().clone();
                if let Some(set) = e.diagnostics_mut() {
                    set.reset(&rope);
                    set.extend(list);
                }
                cx.notify();
            });
        }
    }

    /// After an edit: sends the new text a moment later (requests send it themselves too).
    pub(crate) fn lsp_edited(
        &mut self,
        editor_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.tabs.iter().find(|t| t.editor.entity_id() == editor_id) else {
            return;
        };
        if !self.lsp.attached.contains(&editor_id) {
            return;
        }
        let (path, gen) = (t.path.clone(), t.edit_gen);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(300))
                .await;
            this.update(cx, |this, cx| {
                let Some(t) = this.tabs.iter().find(|t| t.path == path) else {
                    return;
                };
                if t.edit_gen != gen {
                    return;
                }
                if let Some(s) = this.server_for(&path) {
                    s.change(&path, &t.editor.read(cx).value());
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn lsp_saved(&self, path: &Path) {
        if let Some(s) = self.server_for(path) {
            s.saved(path);
        }
    }

    pub(crate) fn lsp_closed(&mut self, path: &Path, editor_id: EntityId) {
        self.lsp.attached.remove(&editor_id);
        if let Some(s) = self.server_for(path) {
            s.close(path);
        }
    }

    /// Status bar text for the active file's server, and whether it is a problem.
    pub(crate) fn lsp_status(&self) -> Option<(String, bool)> {
        if !self.lsp_enabled() {
            return None;
        }
        let path = &self.tabs.get(self.active)?.path;
        let key = key_of(path)?;
        Some(match self.lsp.servers.get(&key)? {
            Slot::Starting => ("Starting language server…".into(), false),
            Slot::Ready(s) => match self.lsp.progress.get(&key).and_then(|p| p.values().next()) {
                Some(t) => (format!("{}: {t}…", s.name), false),
                None => (s.name.to_string(), false),
            },
            Slot::Missing => ("No language server · Get one…".into(), true),
            Slot::Failed(e) => (e.clone(), true),
        })
    }

    /// Errors and warnings over all files.
    pub(crate) fn problem_counts(&self) -> (usize, usize) {
        let all = self.lsp.diagnostics.values().flatten();
        all.fold((0, 0), |(e, w), d| match d.severity {
            Some(DiagnosticSeverity::ERROR) | None => (e + 1, w),
            Some(DiagnosticSeverity::WARNING) => (e, w + 1),
            _ => (e, w),
        })
    }

    /// The running servers that can search the project for a name.
    pub(crate) fn symbol_servers(&self) -> Vec<Arc<lsp::Server>> {
        let ready = self.lsp.servers.values().filter_map(|s| match s {
            Slot::Ready(s) if s.supports("workspaceSymbolProvider") => Some(s.clone()),
            _ => None,
        });
        ready.collect()
    }

    pub(crate) fn relative(&self, p: &Path) -> String {
        self.workspace
            .as_deref()
            .and_then(|w| p.strip_prefix(w).ok())
            .unwrap_or(p)
            .display()
            .to_string()
    }

    /// The problems list (in the palette): errors first, then warnings, by file and line.
    pub(crate) fn show_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut rows: Vec<(u8, PathBuf, usize, String)> = Vec::new();
        for (path, list) in &self.lsp.diagnostics {
            for d in list {
                let (rank, mark) = match d.severity {
                    Some(DiagnosticSeverity::ERROR) | None => (0, "error"),
                    Some(DiagnosticSeverity::WARNING) => (1, "warning"),
                    _ => (2, "info"),
                };
                let line = d.range.start.line as usize;
                let msg = d.message.lines().next().unwrap_or("").to_string();
                let label = format!("{mark}  {}:{}  {msg}", self.relative(path), line + 1);
                rows.push((rank, path.clone(), line, label));
            }
        }
        if rows.is_empty() {
            self.info_notice = "No problems reported.".into();
            cx.notify();
            return;
        }
        rows.sort_by(|a, b| (a.0, &a.1, a.2).cmp(&(b.0, &b.1, b.2)));
        let list = rows.into_iter().map(|(_, p, l, s)| (p, l, s)).collect();
        self.open_location_list(list, "Problems", window, cx);
    }

    /// Shift+F12: every use of the symbol under the cursor, in the palette.
    pub(crate) fn find_references(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.focused_tab(window, cx) else {
            return;
        };
        let (path, editor) = (self.tabs[i].path.clone(), self.tabs[i].in_use().clone());
        let Some(server) = self.server_for(&path) else {
            self.info_notice = "Find references needs a language server for this file.".into();
            cx.notify();
            return;
        };
        let (text, pos) = {
            let e = editor.read(cx);
            (
                e.value().to_string(),
                e.text().offset_to_position(e.cursor()),
            )
        };
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move {
                server.change(&path, &text);
                server.references(&path, pos).await
            })
            .await
            .and_then(|r| r.map_err(|e| e.to_string()));
            this.update_in(cx, |this, window, cx| match res {
                Ok(locs) if !locs.is_empty() => {
                    let list = locs
                        .into_iter()
                        .filter_map(|l| {
                            let p = lsp::uri::uri_to_path(&l.uri.to_string())?;
                            let line = l.range.start.line as usize;
                            let label = format!("{}:{}", this.relative(&p), line + 1);
                            Some((p, line, label))
                        })
                        .collect();
                    this.open_location_list(list, "References", window, cx);
                }
                Ok(_) => {
                    this.info_notice = "No references found.".into();
                    cx.notify();
                }
                Err(e) => {
                    this.info_notice = format!("Find references: {e}");
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn edit_gens(&self) -> EditGens {
        self.tabs
            .iter()
            .map(|t| (t.path.clone(), t.edit_gen))
            .collect()
    }

    /// The Quick fix command: opens the editor's own menu (Ctrl+. does that directly).
    fn show_quick_fixes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.focused_text_tab(window, cx).map(|i| &self.tabs[i]);
        let able = tab
            .and_then(|t| self.server_for(&t.path))
            .is_some_and(|s| s.supports("codeActionProvider"));
        let Some(editor) = tab.filter(|_| able).map(|t| t.in_use().clone()) else {
            self.info_notice = "Quick fixes need a language server for this file.".into();
            cx.notify();
            return;
        };
        editor.update(cx, |e, cx| e.focus(window, cx));
        window.defer(cx, |window, cx| {
            window.dispatch_action(Box::new(gpui_kit::component::input::ToggleCodeActions), cx)
        });
    }

    /// Called when the quick fix menu is asked for: the file's problems. Remembers the state
    /// of the open files the offered fixes belong to.
    pub(crate) fn offered_fixes(&mut self, path: &Path) -> Option<&Vec<Diagnostic>> {
        self.lsp.offer_gens = self.edit_gens();
        self.lsp.diagnostics.get(path)
    }

    pub(crate) fn say(&mut self, text: &str, cx: &mut Context<Self>) {
        self.info_notice = text.into();
        cx.notify();
    }

    /// Does what the user picked in the quick fix menu.
    pub(crate) fn run_code_action(
        &mut self,
        server: Arc<lsp::Server>,
        action: lsp_types::CodeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gens = self.lsp.offer_gens.clone();
        cx.spawn_in(window, async move |this, cx| {
            let s = server.clone();
            let resolved = bridge::run(async move { s.resolve_action(action).await })
                .await
                .and_then(|r| r.map_err(|e| e.to_string()));
            let action = match resolved {
                Ok(a) => a,
                Err(e) => return fix_failed(&this, e, cx),
            };
            if let Some(edit) = action.edit {
                let done = apply_workspace_edit(&this, edit, gens.clone(), true, cx).await;
                let complete = done.complete();
                this.update(cx, |this, cx| this.fix_done(&done, cx)).ok();
                if !complete {
                    return;
                }
                // Its edit is in: the command starts from here.
                this.update(cx, |this, _| this.lsp.command_gens = this.edit_gens())
                    .ok();
            } else {
                this.update(cx, |this, _| this.lsp.command_gens = gens).ok();
            }
            if let Some(command) = action.command {
                let ran = bridge::run(async move { server.run_command(&command).await })
                    .await
                    .and_then(|r| r.map_err(|e| e.to_string()));
                if let Err(e) = ran {
                    fix_failed(&this, e, cx);
                }
            }
        })
        .detach();
    }

    fn fix_done(&mut self, done: &Applied, cx: &mut Context<Self>) {
        if done.needs_notice() {
            self.info_notice = done.notice("Changed", "Quick fix");
        }
        cx.notify();
    }

    /// The tab whose editor really has the keyboard focus (no fallback to the active tab).
    pub(crate) fn editor_with_focus(&self, window: &Window, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|t| t.has_focus(window, cx))
    }

    /// F2 in a code editor with a server, or the Rename symbol command: asks for the new
    /// name in a small box.
    pub(crate) fn begin_rename_symbol(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(i) = self.focused_tab(window, cx) else {
            return false;
        };
        let (path, editor) = (self.tabs[i].path.clone(), self.tabs[i].in_use().clone());
        if self.server_for(&path).is_none() {
            return false;
        }
        let (offset, word) = {
            let e = editor.read(cx);
            let text = e.value().to_string();
            let at = e.cursor();
            let w = edit_ops::word_at(&text, at).map(|r| text[r].to_string());
            (at, w.unwrap_or_default())
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(word));
        input.update(cx, |s, cx| {
            s.select_all(window, cx);
            s.focus(window, cx);
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let name = input.read(cx).value().trim().to_string();
                    if let Some(b) = this.rename_box.take() {
                        if !name.is_empty() {
                            this.rename_symbol(b.path, b.offset, name, window, cx);
                        }
                    }
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.rename_box = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        self.rename_box = Some(RenameBox {
            input,
            path,
            offset,
            _sub: sub,
        });
        cx.notify();
        true
    }

    fn rename_symbol(
        &mut self,
        path: PathBuf,
        offset: usize,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(server), Some(t)) = (
            self.server_for(&path),
            self.tabs.iter().find(|t| t.path == path),
        ) else {
            return;
        };
        let (text, pos) = {
            let e = t.editor.read(cx);
            (e.value().to_string(), e.text().offset_to_position(offset))
        };
        let gens = self.edit_gens();
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move {
                server.change(&p, &text);
                server.rename(&p, pos, &new_name).await
            })
            .await
            .and_then(|r| r.map_err(|e| e.to_string()));
            let edit = match res {
                Ok(Some(edit)) => edit,
                Ok(None) => {
                    this.update(cx, |this, cx| {
                        this.info_notice = "Nothing to rename here.".into();
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(e) => {
                    this.update(cx, |this, cx| {
                        this.info_notice = format!("Rename: {e}");
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let done = apply_workspace_edit(&this, edit, gens, false, cx).await;
            this.update(cx, |this, cx| {
                this.info_notice = done.notice("Renamed", "Rename");
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn view_rename_box(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = self.rename_box.as_ref()?;
        let theme = cx.theme().clone();
        Some(
            div()
                .absolute()
                .top(px(60.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(360.))
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .corners_lg()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .shadow_lg()
                        .capture_action(cx.listener(
                            |this, _: &gpui_kit::component::input::Escape, _w, cx| {
                                this.rename_box = None;
                                cx.notify();
                            },
                        ))
                        .child(gpui_kit::component::input::Input::new(&b.input))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "Rename the symbol in {} and wherever it is used. Enter to rename, Esc to cancel.",
                                    file_name(&b.path)
                                )),
                        ),
                )
                .into_any_element(),
        )
    }
}

fn fix_failed(this: &WeakEntity<Workbench>, why: String, cx: &mut AsyncWindowContext) {
    this.update(cx, |this, cx| {
        this.info_notice = format!("Quick fix: {why}");
        cx.notify();
    })
    .ok();
}

/// The edit count of every open file, to notice typing while a server works on an edit.
pub(crate) type EditGens = HashMap<PathBuf, u64>;

/// What became of a workspace edit.
#[derive(Default)]
pub(crate) struct Applied {
    places: usize,
    files: usize,
    /// A file other than the one in front was changed.
    elsewhere: bool,
    /// Auto save is off, so the user has to save the changes.
    unsaved: bool,
    /// It also asked to create, rename or delete files (not done).
    skipped: bool,
    /// A file changed meanwhile, so nothing was applied.
    stale: bool,
    /// Only part of it was possible and that would do harm, so nothing was applied.
    refused: bool,
    /// Files that could not be read, or where the edits do not fit.
    failed: usize,
}

impl Applied {
    /// The line for the user, with the verb for what was done and the name of the command.
    fn notice(&self, verb: &str, command: &str) -> String {
        if self.stale {
            return format!("{command}: a file changed meanwhile, so nothing was done. Try again.");
        }
        if self.refused {
            return format!(
                "{command}: nothing was done. {}",
                if self.skipped {
                    "It creates, renames or deletes files, which Sennit cannot do for a language server yet."
                } else {
                    "Not every file it changes could be read and edited."
                }
            );
        }
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let mut out = format!(
            "{verb} {} place{} in {} file{}.",
            self.places,
            s(self.places),
            self.files,
            s(self.files)
        );
        if self.unsaved {
            out += " Changed files are not saved yet.";
        }
        if self.failed > 0 {
            out += &format!(
                " {} file{} could not be changed.",
                self.failed,
                s(self.failed)
            );
        }
        if self.skipped {
            out += " (Creating, renaming or deleting files, which the server suggested, was left out.)";
        }
        out
    }

    /// Whether there is more to tell than what can be seen in the editor.
    fn needs_notice(&self) -> bool {
        !self.complete() || self.skipped || self.elsewhere
    }

    fn complete(&self) -> bool {
        !self.stale && !self.refused && self.failed == 0
    }
}

/// Makes a server's edit in the editors. Files that are not open yet are read and opened as
/// tabs, so the change can be reviewed and saved (or undone) like any other edit. `gens` is
/// from when the server was asked: its positions are wrong for a file edited since. With
/// `whole`, an edit that cannot be made completely is not made at all: a refactoring that
/// moves code to a new file would otherwise only remove it here.
async fn apply_workspace_edit(
    this: &WeakEntity<Workbench>,
    edit: WorkspaceEdit,
    gens: EditGens,
    whole: bool,
    cx: &mut AsyncWindowContext,
) -> Applied {
    let (files, skipped) = edits_by_file(edit);
    let closed: Vec<PathBuf> = this
        .update(cx, |this, _| {
            files
                .iter()
                .map(|(p, _)| p.clone())
                .filter(|p| !this.tabs.iter().any(|t| &t.path == p))
                .collect()
        })
        .unwrap_or_default();
    let mut read = Vec::new();
    for p in closed {
        let q = p.clone();
        if let Ok(Ok(text)) = bridge::run(async move { tokio::fs::read_to_string(&q).await }).await
        {
            read.push((p, text));
        }
    }
    this.update_in(cx, |this, window, cx| {
        let mut done = Applied {
            skipped,
            unsaved: this.settings.text("auto_save") == "off",
            ..Default::default()
        };
        let now = this.edit_gens();
        done.stale = files
            .iter()
            .any(|(p, _)| gens.get(p).is_some_and(|g| now.get(p) != Some(g)));
        if done.stale {
            return done;
        }
        done.refused = whole
            && (skipped
                || files.iter().any(|(p, edits)| {
                    let open = this.tabs.iter().find(|t| &t.path == p);
                    let text = match open {
                        Some(t) => Some(t.editor.read(cx).value().to_string()),
                        None => read.iter().find(|(q, _)| q == p).map(|(_, t)| t.clone()),
                    };
                    text.and_then(|t| apply_text_edits(&t, edits)).is_none()
                }));
        if done.refused {
            return done;
        }
        let shown = this.tabs.get(this.active).map(|t| t.path.clone());
        for (p, text) in read {
            let style = crate::indent::detect(&text);
            this.add_tab(
                p,
                super::files::Opened::Text(text, crate::encoding::Encoding::Utf8, style),
                None,
                false,
                window,
                cx,
            );
        }
        // The file the user was in stays in front.
        if let Some(i) = this
            .tabs
            .iter()
            .position(|t| Some(&t.path) == shown.as_ref())
        {
            this.active = i;
        }
        for (p, edits) in &files {
            let editor = this.tabs.iter().find(|t| &t.path == p);
            let Some(editor) = editor.map(|t| t.editor.clone()) else {
                done.failed += 1;
                continue;
            };
            let old = editor.read(cx).value().to_string();
            let Some(new) = apply_text_edits(&old, edits) else {
                done.failed += 1;
                continue;
            };
            done.places += edits.len();
            done.elsewhere |= Some(p) != shown.as_ref();
            done.files += 1;
            if new == old {
                continue;
            }
            let e = edit_ops::diff_edit(&old, &new, Vec::new());
            editor.update(cx, |s, cx| {
                let cursor = moved_cursor(s.cursor(), &e.range, e.text.len());
                s.set_selected_range(e.range.clone(), cx);
                s.replace(e.text.clone(), window, cx);
                s.set_selected_range(cursor..cursor, cx);
            });
            // At once, so what the server says next fits the new text.
            if let Some(server) = this.server_for(p) {
                server.change(p, &new);
            }
        }
        cx.notify();
        done
    })
    .unwrap_or_default()
}

/// Where the cursor belongs after `old` was replaced by `new_len` bytes: with the text it
/// was at.
fn moved_cursor(cursor: usize, old: &std::ops::Range<usize>, new_len: usize) -> usize {
    if cursor >= old.end {
        cursor - old.len() + new_len
    } else {
        cursor.min(old.start)
    }
}

/// A workspace edit as text edits per local file. The flag is set when it also asked to
/// create, rename or delete files (not done).
pub(crate) fn edits_by_file(edit: WorkspaceEdit) -> (Vec<(PathBuf, Vec<TextEdit>)>, bool) {
    let mut out: BTreeMap<PathBuf, Vec<TextEdit>> = BTreeMap::new();
    let mut skipped = false;
    for (uri, edits) in edit.changes.unwrap_or_default() {
        if let Some(p) = lsp::uri::uri_to_path(&uri.to_string()) {
            out.entry(p).or_default().extend(edits);
        }
    }
    let docs = match edit.document_changes {
        Some(DocumentChanges::Edits(e)) => e,
        Some(DocumentChanges::Operations(ops)) => ops
            .into_iter()
            .filter_map(|op| match op {
                lsp_types::DocumentChangeOperation::Edit(e) => Some(e),
                lsp_types::DocumentChangeOperation::Op(_) => {
                    skipped = true;
                    None
                }
            })
            .collect(),
        None => Vec::new(),
    };
    for d in docs {
        if let Some(p) = lsp::uri::uri_to_path(&d.text_document.uri.to_string()) {
            out.entry(p)
                .or_default()
                .extend(d.edits.into_iter().map(|e| match e {
                    lsp_types::OneOf::Left(t) => t,
                    lsp_types::OneOf::Right(a) => a.text_edit,
                }));
        }
    }
    (out.into_iter().collect(), skipped)
}

/// Byte offset of an LSP position (line, UTF-16 column) in `text`; `None` past the end.
fn offset_of(text: &str, pos: lsp_types::Position) -> Option<usize> {
    let mut start = 0;
    for _ in 0..pos.line {
        start += text[start..].find('\n')? + 1;
    }
    let line_end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let mut units = 0u32;
    for (i, c) in text[start..line_end].char_indices() {
        if units >= pos.character {
            return Some(start + i);
        }
        units += c.len_utf16() as u32;
    }
    Some(line_end)
}

/// Applies text edits (all against the same original text). `None` if any is out of range
/// or they overlap.
pub(crate) fn apply_text_edits(text: &str, edits: &[TextEdit]) -> Option<String> {
    let mut spans: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|e| {
            let a = offset_of(text, e.range.start)?;
            let b = offset_of(text, e.range.end)?;
            (a <= b).then_some((a, b, e.new_text.as_str()))
        })
        .collect::<Option<_>>()?;
    spans.sort_by_key(|s| (s.0, s.1));
    if spans.windows(2).any(|w| w[0].1 > w[1].0) {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (a, b, t) in spans {
        out.push_str(&text[at..a]);
        out.push_str(t);
        at = b;
    }
    out.push_str(&text[at..]);
    Some(out)
}

/// Adds the language-server command handlers to the workbench root.
pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(
        cx.listener(|this, _: &FindReferences, window, cx| this.find_references(window, cx)),
    )
    .on_action(cx.listener(|this, _: &RenameSymbol, window, cx| {
        if !this.begin_rename_symbol(window, cx) {
            this.info_notice = "Rename symbol needs a language server for this file.".into();
            cx.notify();
        }
    }))
    .on_action(cx.listener(|this, _: &QuickFix, window, cx| this.show_quick_fixes(window, cx)))
    .on_action(cx.listener(|this, _: &ShowProblems, window, cx| this.show_problems(window, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{Position, Range};

    fn te(l1: u32, c1: u32, l2: u32, c2: u32, t: &str) -> TextEdit {
        TextEdit {
            range: Range::new(Position::new(l1, c1), Position::new(l2, c2)),
            new_text: t.into(),
        }
    }

    #[core::prelude::v1::test]
    fn applies_edits_with_utf16_columns() {
        let text = "let 😀x = 1;\nx + x\n";
        // `x` after the emoji is UTF-16 column 6 (the emoji is two units).
        let edits = [
            te(0, 6, 0, 7, "y"),
            te(1, 0, 1, 1, "y"),
            te(1, 4, 1, 5, "y"),
        ];
        assert_eq!(
            apply_text_edits(text, &edits).unwrap(),
            "let 😀y = 1;\ny + y\n"
        );
        assert!(apply_text_edits(text, &[te(9, 0, 9, 1, "")]).is_none());
        assert!(apply_text_edits(text, &[te(0, 0, 0, 3, "a"), te(0, 2, 0, 4, "b")]).is_none());
    }

    #[core::prelude::v1::test]
    fn the_cursor_stays_with_its_text() {
        // An import added above moves it down, a change below does not touch it.
        assert_eq!(moved_cursor(10, &(0..0), 5), 15);
        assert_eq!(moved_cursor(10, &(12..14), 5), 10);
        // Inside the replaced text: to its start.
        assert_eq!(moved_cursor(13, &(12..14), 5), 12);
        assert_eq!(moved_cursor(14, &(12..14), 0), 12);
    }

    #[core::prelude::v1::test]
    fn tells_what_became_of_an_edit() {
        let one = Applied {
            places: 1,
            files: 1,
            ..Default::default()
        };
        assert!(!one.needs_notice());
        assert_eq!(
            one.notice("Renamed", "Rename"),
            "Renamed 1 place in 1 file."
        );
        let half = Applied {
            skipped: true,
            refused: true,
            ..Default::default()
        };
        assert!(half.needs_notice() && !half.complete());
        assert!(half.notice("Changed", "Quick fix").contains("creates"));
        let stale = Applied {
            stale: true,
            ..Default::default()
        };
        assert!(stale.needs_notice());
        assert!(stale
            .notice("Renamed", "Rename")
            .contains("nothing was done"));
    }

    #[core::prelude::v1::test]
    // `lsp_types::Uri` caches its parse internally; it is only a map key here.
    #[allow(clippy::mutable_key_type)]
    fn groups_workspace_edits_by_file() {
        let mut changes = HashMap::new();
        changes.insert("file:///w/a.rs".parse().unwrap(), vec![te(0, 0, 0, 1, "b")]);
        let edit = WorkspaceEdit {
            changes: Some(changes),
            ..Default::default()
        };
        let (files, skipped) = edits_by_file(edit);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, PathBuf::from("/w/a.rs"));
        assert!(!skipped);
    }
}
