//! The user's pane programs: the list in Settings > Panes, the question before one runs, and what
//! the pane offers when nothing runs. A command runs only after the user saw it as it is.
use super::super::settings_view::PANES_TAB;
use super::super::{Screen, Workbench};
use super::Spec;
use crate::shape::Corners as _;
use crate::widgets::{banner, card, empty_state, icon_button, section_label};
use ::panes::{manifest, saved, Manifest, Saved, Source};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Where the list is stored.
const LIST_KEY: &str = "pane_programs";
const MAX_TITLE: usize = 80;

/// A command that waits for the user's yes. Exactly this command is saved and started.
struct Ask {
    program: Saved,
    command: Vec<String>,
    /// It is in the list already.
    known: bool,
    /// Asked in the pane, because it is about to start. Otherwise in the settings.
    start: bool,
}

/// The boxes to add a program by hand or to change one.
struct Form {
    title: Entity<InputState>,
    command: Entity<InputState>,
    /// The name of the program that is changed.
    editing: Option<String>,
}

#[derive(Default)]
pub(super) struct Programs {
    list: Vec<Saved>,
    /// Entries that could not be read. They are kept as they are.
    unread: Vec<Value>,
    /// The folder that was open when this last looked. `None`: it has not looked yet.
    project: Option<Option<PathBuf>>,
    ask: Option<Ask>,
    form: Option<Form>,
    /// Said in the settings.
    notice: String,
    /// Why a program could not be started, said in the pane.
    problem: Option<String>,
    /// The pane shows the log instead of the program.
    pub(super) log: bool,
    log_scroll: ScrollHandle,
    /// Reads a `pane.toml`. A new one ends the one before.
    reading: Option<Task<()>>,
}

/// The list as it is stored, and what of it cannot be used.
fn read_list(text: &str) -> (Vec<Saved>, Vec<Value>) {
    let entries = match serde_json::from_str(text) {
        Ok(Value::Array(entries)) => entries,
        _ if text.trim().is_empty() => vec![],
        _ => return (vec![], vec![Value::String(text.into())]),
    };
    let (mut list, mut unread) = (vec![], vec![]);
    for entry in entries {
        let read = serde_json::from_value::<Saved>(entry.clone()).ok();
        if read.and_then(|s| saved::add(&mut list, s).ok()).is_none() {
            unread.push(entry);
        }
    }
    (list, unread)
}

fn write_list(list: &[Saved], unread: &[Value]) -> Result<String, String> {
    let mut entries = vec![];
    for s in list {
        let entry = serde_json::to_value(s)
            .map_err(|_| "The path of the folder has characters that cannot be used.")?;
        entries.push(entry);
    }
    entries.extend_from_slice(unread);
    Ok(Value::Array(entries).to_string())
}

/// A free name for a program that has only a title.
fn name_for(title: &str, list: &[Saved]) -> String {
    let words: Vec<_> = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    // Room for a number, see `manifest::check_name`.
    let mut name: String = words.join("-").to_lowercase().chars().take(36).collect();
    if name.is_empty() {
        name = "program".into();
    }
    let free = |n: &String| !list.iter().any(|s| s.name.eq_ignore_ascii_case(n));
    if free(&name) {
        return name;
    }
    (2..)
        .map(|i| format!("{name}-{i}"))
        .find(free)
        .unwrap_or(name)
}

/// Splits a typed command into words. On Windows a backslash is part of a path.
fn split_command(line: &str) -> Result<Vec<String>, String> {
    if !cfg!(windows) {
        return agents::mcp::split_command(line).map_err(str::to_owned);
    }
    let (mut words, mut word, mut quote) = (vec![], None::<String>, None);
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("A quote is not closed.".into());
    }
    words.extend(word);
    Ok(words)
}

/// A command as one line that `split_command` reads back.
fn join_command(command: &[String]) -> String {
    let quote = |w: &String| {
        let special =
            |c: char| c.is_whitespace() || "'\"".contains(c) || (c == '\\' && !cfg!(windows));
        if w.is_empty() || w.contains(special) {
            format!("'{}'", w.replace('\'', "'\"'\"'"))
        } else {
            w.clone()
        }
    };
    command.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// A command for the user to check: characters that cannot be seen are written out.
fn shown_command(command: &[String]) -> String {
    let mut shown = String::new();
    for c in join_command(command).chars() {
        let code = c.escape_debug();
        if c.is_control() || code.clone().any(|c| c == '{') && c != '{' {
            shown.extend(code);
        } else {
            shown.push(c);
        }
    }
    shown
}

/// The command a program has now. Reads files: for worker threads.
fn command_now(source: &Source) -> Result<Vec<String>, String> {
    match source {
        Source::Command(command) => Ok(command.clone()),
        Source::Folder(folder) => read_manifest(folder).map(|(_, command)| command),
    }
}

fn read_manifest(folder: &Path) -> Result<(Manifest, Vec<String>), String> {
    use std::io::Read;
    let path = folder.join(manifest::FILE);
    let file = std::fs::File::open(&path)
        .map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let mut text = String::new();
    file.take(manifest::MAX_FILE as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let manifest = Manifest::parse(&text).map_err(|e| e.to_string())?;
    let command = manifest.command(folder).map_err(|e| e.to_string())?;
    Ok((manifest, command))
}

/// Checks what was typed for a program.
fn typed(title: &str, command: &str) -> Result<(String, Vec<String>), String> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE {
        return Err(format!("Enter a title of at most {MAX_TITLE} characters."));
    }
    let command = split_command(command)?;
    let program = command.first().map(String::as_str).unwrap_or_default();
    if program.trim().is_empty() {
        return Err("Enter the command that starts the program.".into());
    }
    let path = Path::new(program);
    if !path.is_absolute() && path.components().count() > 1 {
        return Err("Enter the full path of the program, or only its name.".into());
    }
    Ok((title.into(), command))
}

/// Which program was open in a project.
fn open_key(project: Option<&str>) -> String {
    format!("pane_open:{}", project.unwrap_or_default())
}

/// Puts a program in the list, or in the place it has there if it is `known`. Returns whether what
/// the user allowed for its tools is no longer valid: that was for another command.
fn put(list: &mut Vec<Saved>, program: Saved, known: bool) -> Result<bool, String> {
    if !known {
        // Something of an earlier program with this name may be left.
        return saved::add(list, program)
            .map(|()| true)
            .map_err(|e| e.to_string());
    }
    let old = list
        .iter_mut()
        .find(|s| s.name == program.name)
        .ok_or("The program is no longer in the list.")?;
    let changed = old.approved != program.approved;
    // The switch may have been used while a question was open.
    let on = old.on;
    *old = Saved { on, ..program };
    Ok(changed)
}

/// The Flatpak sandbox has none of the user's programs.
fn unavailable() -> bool {
    cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists()
}

impl Programs {
    fn find(&self, name: &str) -> Option<&Saved> {
        self.list.iter().find(|s| s.name == name)
    }
}

impl Workbench {
    fn save_programs(&mut self) -> Result<(), String> {
        let text = write_list(&self.panes.programs.list, &self.panes.programs.unread)?;
        self.db
            .set_setting(LIST_KEY, &text)
            .map_err(|e| format!("Could not save the list: {e}"))
    }

    /// Called on every render: a program works for one project. Opening a project starts nothing
    /// but the program the user left open there, if they switched that on for it.
    pub(super) fn follow_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.programs.project.as_ref() != Some(&self.workspace) {
            cx.defer_in(window, Self::pane_project_changed);
        }
    }

    fn pane_project_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let programs = &mut self.panes.programs;
        if programs.project.as_ref() == Some(&self.workspace) {
            return;
        }
        if programs.project.is_none() {
            let text = self.db.get_setting(LIST_KEY).ok().flatten();
            (programs.list, programs.unread) = read_list(&text.unwrap_or_default());
        }
        programs.project = Some(self.workspace.clone());
        programs.reading = None;
        programs.problem = None;
        programs.ask.take_if(|a| a.start);
        self.end_other_project();
        if self.workspace.is_some() && self.remote.is_none() {
            if let Some(name) = self.last_program().filter(|s| s.on).map(|s| s.name.clone()) {
                // A narrow window has room for one of the two, and the user did not ask.
                let over = self.panes.area.over;
                self.panes.shown = true;
                self.read_and_start(name, over, window, cx);
            }
        }
        cx.notify();
    }

    /// Ends the program of the project that was open before.
    fn end_other_project(&mut self) {
        self.panes.next = None;
        let Some(r) = self.panes.running.as_ref() else {
            return;
        };
        if r.folder == self.workspace {
            return;
        }
        if r.ended() {
            self.panes.running = None;
        } else if r.program.is_some() {
            // `SENNIT_PANE` is no program of the list, and follows the project.
            let own = self.panes.programs.find(&r.spec.name).is_some();
            let next = (!own && r.visible).then(|| r.spec.clone());
            self.end_pane("Another project was opened.".into());
            self.panes.next = next;
        }
    }

    /// The program that was open in this project.
    fn last_program(&self) -> Option<&Saved> {
        let key = open_key(self.project().as_deref());
        let name = self.db.get_setting(&key).ok().flatten()?;
        self.panes.programs.find(&name)
    }

    /// The user opened the pane: what was in it in this project comes back.
    pub(super) fn pane_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let programs = &self.panes.programs;
        if self.panes.running.is_some() || programs.ask.as_ref().is_some_and(|a| a.start) {
            return;
        }
        if let Some(name) = self.last_program().map(|s| s.name.clone()) {
            self.open_program(name, window, cx);
        }
    }

    /// Whether this program is in the pane and runs.
    fn program_runs(&self, name: &str) -> bool {
        let running = self.panes.running.as_ref();
        running.is_some_and(|r| r.spec.name == name && r.program.is_some())
    }

    /// Shows a program of the list in the pane, and starts it when it does not run.
    fn open_program(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Workbench;
        self.panes.shown = true;
        self.panes.area.over = true;
        self.panes.programs.log = false;
        self.panes.programs.problem = None;
        self.panes.programs.ask.take_if(|a| a.start);
        self.panes.programs.reading = None;
        if !self.program_runs(&name) {
            self.read_and_start(name, true, window, cx);
        }
        cx.notify();
    }

    /// Starts the program in the pane again, with the command its `pane.toml` has now.
    pub(super) fn pane_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.panes.running.as_ref().map(|r| r.spec.name.clone());
        match name.filter(|n| self.panes.programs.find(n).is_some()) {
            Some(name) => {
                self.panes.programs.problem = None;
                self.read_and_start(name, true, window, cx);
            }
            None => self.restart_pane(window, cx),
        }
    }

    /// Starts a program if the user agreed to the command it has now, and asks otherwise.
    fn read_and_start(
        &mut self,
        name: String,
        over: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(program) = self.panes.programs.find(&name).cloned() else {
            return;
        };
        self.panes.programs.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let source = program.source.clone();
            let command = cx
                .background_spawn(async move { command_now(&source) })
                .await;
            this.update_in(cx, |this, window, cx| {
                match command {
                    // It may have been changed or removed since.
                    _ if this.panes.programs.find(&name) != Some(&program) => {}
                    Err(e) => {
                        this.panes.programs.problem =
                            Some(format!("“{}” was not started. {e}", program.title))
                    }
                    Ok(command) if program.is_approved(&command) => {
                        this.start_program(&program, command, window, cx);
                        this.panes.area.over = over;
                    }
                    Ok(command) => {
                        this.panes.programs.ask = Some(Ask {
                            program,
                            command,
                            known: true,
                            start: true,
                        })
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn start_program(
        &mut self,
        program: &Saved,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = open_key(self.project().as_deref());
        let _ = self.db.set_setting(&key, &program.name);
        let spec = Spec {
            name: program.name.clone(),
            title: program.title.clone(),
            command,
        };
        self.start_pane(spec, window, cx);
    }

    /// The user agreed to the command that was shown.
    fn agree(&mut self, start: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The button that was pressed belongs to the question it was drawn with.
        let Some(ask) = self.panes.programs.ask.take_if(|a| a.start == start) else {
            return;
        };
        let mut program = ask.program;
        program.approved = Some(ask.command.clone());
        match self.keep_program(program.clone(), ask.known) {
            Ok(()) if start => self.start_program(&program, ask.command, window, cx),
            Ok(()) => {
                self.panes.programs.form = None;
                let runs = self.program_runs(&program.name);
                self.panes.programs.notice = if runs {
                    "Saved. Start the program again to use the new command.".into()
                } else {
                    "Saved.".into()
                };
            }
            Err(e) if start => self.panes.programs.problem = Some(e),
            Err(e) => self.panes.programs.notice = e,
        }
        cx.notify();
    }

    /// Saves a program. With another command it is another program to Claude: nothing is allowed for
    /// good any more, and runs that began before cannot reach it.
    fn keep_program(&mut self, program: Saved, known: bool) -> Result<(), String> {
        let name = program.name.clone();
        let programs = &mut self.panes.programs;
        let before = programs.list.clone();
        if put(&mut programs.list, program, known)? {
            self.panes.access.remove(&name);
            self.forget_pane_permission(&name);
        }
        // A question in the pane was about what it was before.
        self.panes.programs.ask.take_if(|a| a.program.name == name);
        self.save_programs()
            .inspect_err(|_| self.panes.programs.list = before)
    }

    fn remove_program(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.program_runs(name) {
            self.stop_pane(cx);
        }
        self.panes.next.take_if(|s| s.name == name);
        self.panes.access.remove(name);
        let programs = &mut self.panes.programs;
        programs.list.retain(|s| s.name != name);
        programs.ask.take_if(|a| a.program.name == name);
        let editing = |f: &mut Form| f.editing.as_deref() == Some(name);
        programs.form.take_if(editing);
        self.forget_pane_permission(name);
        self.panes.programs.notice = self.save_programs().err().unwrap_or_default();
        cx.notify();
    }

    fn pick_program_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose the folder of the program (contains pane.toml)".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await.ok().and_then(Result::ok).flatten();
            let Some(folder) = picked.and_then(|l| l.into_iter().next()) else {
                return;
            };
            let from = folder.clone();
            let read = cx
                .background_spawn(async move { read_manifest(&from) })
                .await;
            this.update(cx, |this, cx| {
                this.panes.programs.form = None;
                this.offer_program(read.map(|(manifest, command)| {
                    let source = Source::Folder(folder);
                    let program = Saved {
                        name: manifest.name,
                        title: manifest.title,
                        source,
                        on: false,
                        approved: None,
                    };
                    (program, command, false)
                }));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks in the settings whether to save a program with this command.
    fn offer_program(&mut self, new: Result<(Saved, Vec<String>, bool), String>) {
        let programs = &mut self.panes.programs;
        let new = new.and_then(|(program, command, known)| {
            if !known {
                // Before the user reads a command that cannot be saved anyway.
                saved::add(&mut programs.list.clone(), program.clone())
                    .map_err(|e| e.to_string())?;
            }
            Ok((program, command, known))
        });
        match new {
            Ok((program, command, known)) => {
                programs.notice.clear();
                programs.ask = Some(Ask {
                    program,
                    command,
                    known,
                    start: false,
                });
            }
            Err(e) => programs.notice = e,
        }
    }

    fn open_form(&mut self, editing: Option<&Saved>, window: &mut Window, cx: &mut Context<Self>) {
        let (title, command) = editing.map_or_else(Default::default, |s| {
            let command = match &s.source {
                Source::Command(command) => join_command(command),
                Source::Folder(_) => String::new(),
            };
            (s.title.clone(), command)
        });
        let mut input = |hint: &'static str, value: String| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value, window, cx);
                state
            })
        };
        let programs = &mut self.panes.programs;
        programs.form = Some(Form {
            title: input("Title, e.g. Backtest", title),
            command: input("Command, e.g. python and the full path of a file", command),
            editing: editing.map(|s| s.name.clone()),
        });
        programs.ask.take_if(|a| !a.start);
        programs.notice.clear();
        cx.notify();
    }

    fn submit_form(&mut self, cx: &mut Context<Self>) {
        let programs = &self.panes.programs;
        let Some(form) = &programs.form else {
            return;
        };
        let title = form.title.read(cx).value().to_string();
        let old = form
            .editing
            .as_ref()
            .and_then(|n| programs.find(n))
            .cloned();
        let line = match &old {
            // Its command is in the `pane.toml`; only the title can be changed here.
            Some(Saved {
                source: Source::Folder(_),
                approved,
                ..
            }) => join_command(approved.as_deref().unwrap_or_default()),
            _ => form.command.read(cx).value().to_string(),
        };
        let from_folder = matches!(&old, Some(s) if matches!(s.source, Source::Folder(_)));
        let new = typed(&title, &line).map(|(title, command)| match old {
            Some(old) => {
                let source = if from_folder {
                    old.source.clone()
                } else {
                    Source::Command(command.clone())
                };
                (
                    Saved {
                        title,
                        source,
                        ..old
                    },
                    command,
                    true,
                )
            }
            None => {
                let program = Saved {
                    name: name_for(&title, &programs.list),
                    title,
                    source: Source::Command(command.clone()),
                    on: false,
                    approved: None,
                };
                (program, command, false)
            }
        });
        match new {
            // The command is the one the user agreed to before.
            Ok((program, command, true)) if program.is_approved(&command) => {
                self.panes.programs.notice = match self.keep_program(program, true) {
                    Ok(()) => {
                        self.panes.programs.form = None;
                        "Saved.".into()
                    }
                    Err(e) => e,
                };
            }
            new => self.offer_program(new),
        }
        cx.notify();
    }

    /// The question with the full command, for the settings or the pane.
    fn view_ask(&self, start: bool, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let programs = &self.panes.programs;
        let ask = programs.ask.as_ref().filter(|a| a.start == start)?;
        let title = &ask.program.title;
        let before = ask.program.approved.as_ref().filter(|_| ask.known);
        let heading = match (before.is_some(), start) {
            (true, _) => format!("The command of “{title}” changed"),
            (false, true) => format!("Start “{title}”?"),
            (false, false) => format!("Add “{title}”?"),
        };
        let code = |command: &[String]| {
            div()
                .px_3()
                .py_2()
                .corners_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .font_family(theme.mono_font_family.clone())
                .text_sm()
                .child(div().min_w_0().child(shown_command(command)))
        };
        let small = |text: String| {
            div()
                .min_w_0()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let yes = match (start, ask.known) {
            (true, _) => "Allow and start",
            (false, true) => "Allow and save",
            (false, false) => "Add",
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(heading),
                )
                .children(before.map(|old| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(small("Before:".into()))
                        .child(code(old))
                        .child(small("Now:".into()))
                }))
                .child(code(&ask.command))
                .child(banner(
                    "It runs with all your rights, outside the sandbox: it can read, change and \
                     delete your files and use the internet. Go on only if you trust it.",
                    theme.warning,
                ))
                .child(small(
                    "It works in the folder of the open project. If this command changes, you are \
                     asked again. Changes inside the program's own files are not noticed."
                        .into(),
                ))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new(("pane-agree", start as usize))
                                .small()
                                .primary()
                                .label(yes)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.agree(start, window, cx)
                                })),
                        )
                        .child(
                            Button::new(("pane-disagree", start as usize))
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.panes.programs.ask = None;
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    fn program_row(&self, i: usize, s: &Saved, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let act = |f: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
            let name = s.name.clone();
            cx.listener(move |this, _: &ClickEvent, window, cx| f(this, name.clone(), window, cx))
        };
        let from = match &s.source {
            Source::Folder(folder) => format!("From {}", folder.display()),
            Source::Command(_) => "Added by hand".into(),
        };
        let line = |text: String| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(text)
        };
        let name = s.name.clone();
        div()
            .flex()
            .items_center()
            .gap_3()
            .p_2()
            .corners_md()
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(s.title.clone()),
                    )
                    .child(line(shown_command(
                        s.approved.as_deref().unwrap_or_default(),
                    )))
                    .child(line(from)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Start with project")
                    .child(
                        Switch::new(("pane-on", i))
                            .checked(s.on)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                let programs = &mut this.panes.programs;
                                if let Some(s) = programs.list.iter_mut().find(|s| s.name == name) {
                                    s.on = *on;
                                }
                                let failed = this.save_programs().err();
                                this.panes.programs.notice = failed.unwrap_or_default();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                Button::new(("pane-start", i))
                    .small()
                    .label(if self.program_runs(&s.name) {
                        "Show"
                    } else {
                        "Start"
                    })
                    .on_click(act(Self::open_program)),
            )
            .child(
                icon_button(("pane-edit", i), IconName::Pencil, "Edit").on_click(act(
                    |this, name, window, cx| {
                        let program = this.panes.programs.find(&name).cloned();
                        this.open_form(program.as_ref(), window, cx)
                    },
                )),
            )
            .child(
                icon_button(("pane-rm", i), IconName::Trash, "Remove")
                    .on_click(act(|this, name, _, cx| this.remove_program(&name, cx))),
            )
    }

    fn view_form(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let programs = &self.panes.programs;
        let form = programs.form.as_ref()?;
        let old = form.editing.as_ref().and_then(|n| programs.find(n));
        let from_folder = old.is_some_and(|s| matches!(s.source, Source::Folder(_)));
        let heading = if old.is_some() {
            "Edit program"
        } else {
            "Add by hand"
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(section_label(heading, theme))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .when_else(from_folder, |d| d.flex_1(), |d| d.w(px(200.)))
                                .child(Input::new(&form.title)),
                        )
                        .when(!from_folder, |d| {
                            d.child(div().flex_1().child(Input::new(&form.command)))
                        }),
                )
                .when(from_folder, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("The command is in the pane.toml of its folder."),
                    )
                })
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("pane-form-ok")
                                .small()
                                .primary()
                                .label(if old.is_some() { "Save" } else { "Continue" })
                                .on_click(cx.listener(|this, _, _, cx| this.submit_form(cx))),
                        )
                        .child(
                            Button::new("pane-form-no")
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.panes.programs.form = None;
                                    this.panes.programs.notice.clear();
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    /// The card in Settings > Panes.
    pub(crate) fn panes_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let programs = &self.panes.programs;
        let small = |text: String| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let page = card(&theme)
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Programs for the pane"),
            )
            .child(small(
                "Your own programs can show their content in a pane beside the editor or the chat. \
                 They run with all your rights, outside the sandbox. A project never adds or starts \
                 one by itself. Start with project opens a program again in the projects where you \
                 used it last."
                    .into(),
            ));
        if unavailable() {
            return page
                .child(small("Not available in the Flatpak version.".into()))
                .into_any_element();
        }
        let rows: Vec<_> = programs
            .list
            .iter()
            .enumerate()
            .map(|(i, s)| self.program_row(i, s, &theme, cx))
            .collect();
        let lost = programs.unread.len();
        let notice = programs.notice.clone();
        // One thing at a time: the question takes the place of the boxes and buttons.
        let below = self
            .view_ask(false, &theme, cx)
            .or_else(|| self.view_form(&theme, cx))
            .unwrap_or_else(|| {
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("pane-add-folder")
                            .small()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label("Add from folder")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_program_folder(window, cx)
                            })),
                    )
                    .child(
                        Button::new("pane-add-hand")
                            .small()
                            .icon(Icon::new(IconName::Plus))
                            .label("Add by hand")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                            ),
                    )
            });
        page.when(rows.is_empty(), |d| {
            d.child(small(
                "No programs yet. A folder with a pane.toml says by itself how to start.".into(),
            ))
        })
        .children(rows)
        .when(lost > 0, |d| {
            d.child(small(format!(
                "{lost} saved program(s) could not be read and are left out."
            )))
        })
        .child(below)
        .when(!notice.is_empty(), |d| d.child(small(notice)))
        .into_any_element()
    }

    /// The title in the header: a menu to change the program and to see the log.
    pub(super) fn pane_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.panes.running.as_ref();
        let title = running.map_or("Pane".to_string(), |r| r.title.clone());
        // What the buttons next to it leave free.
        let width = running
            .and_then(|r| r.size)
            .map_or(280., |(width, _, scale)| width as f32 / scale);
        let current = running.map(|r| r.spec.name.clone());
        let programs: Vec<_> = self
            .panes
            .programs
            .list
            .iter()
            .map(|s| (s.name.clone(), s.title.clone()))
            .collect();
        let log = running.map(|_| self.panes.programs.log);
        let me = cx.entity().downgrade();
        Button::new("pane-menu")
            .ghost()
            .small()
            .max_w(px((width - 130.).max(120.)))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(section_label(title, theme)),
                    )
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .xsmall()
                            .text_color(theme.muted_foreground),
                    ),
            )
            .dropdown_menu(move |mut menu, _, _| {
                type Act = fn(&mut Workbench, String, &mut Window, &mut Context<Workbench>);
                let item = |label: &str, name: &str, act: Act| {
                    let (me, name) = (me.clone(), name.to_string());
                    PopupMenuItem::new(label.to_string()).on_click(move |_, window, cx| {
                        me.update(cx, |this, cx| act(this, name.clone(), window, cx))
                            .ok();
                    })
                };
                for (name, title) in &programs {
                    menu = menu.item(
                        item(title, name, Workbench::open_program)
                            .checked(current.as_ref() == Some(name)),
                    );
                }
                if !programs.is_empty() {
                    menu = menu.separator();
                }
                if let Some(shown) = log {
                    menu = menu.item(
                        item("Show the log", "", |this, _, _, cx| {
                            this.show_pane_log(!this.panes.programs.log, cx)
                        })
                        .checked(shown),
                    );
                }
                menu.item(item("Add or change programs…", "", |this, _, _, cx| {
                    this.show_pane_settings(cx)
                }))
            })
    }

    fn show_pane_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_tab = PANES_TAB;
        self.screen = Screen::Settings;
        cx.notify();
    }

    fn show_pane_log(&mut self, on: bool, cx: &mut Context<Self>) {
        self.panes.programs.log = on;
        self.panes.programs.log_scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn stop_pressed(&mut self, cx: &mut Context<Self>) {
        self.panes.programs.problem = None;
        // Nor may one that is just being read start after this.
        self.panes.programs.reading = None;
        self.stop_pane(cx);
    }

    /// Why the last start did not work.
    pub(super) fn pane_problem(&self) -> Option<String> {
        self.panes.programs.problem.clone()
    }

    /// Whether a question or the log is where the program would be.
    pub(super) fn pane_covered(&self) -> bool {
        let programs = &self.panes.programs;
        programs.log || programs.ask.as_ref().is_some_and(|a| a.start)
    }

    /// What is in the pane instead of the program: the question before a start, or the log.
    pub(super) fn view_instead(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(ask) = self.view_ask(true, theme, cx) {
            let ask = div()
                .id("pane-ask")
                .size_full()
                .overflow_y_scroll()
                .p_3()
                .child(ask);
            return Some(ask.into_any_element());
        }
        let programs = &self.panes.programs;
        let running = self.panes.running.as_ref().filter(|_| programs.log)?;
        let scroll = &programs.log_scroll;
        // New lines stay in view, unless the user scrolled up.
        if scroll.max_offset().y + scroll.offset().y < px(8.) {
            scroll.scroll_to_bottom();
        }
        let text = running
            .log
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .child(div().flex_1().text_sm().child("Log"))
            .child(
                Button::new("pane-log-copy")
                    .small()
                    .icon(Icon::new(IconName::Copy))
                    .label("Copy")
                    .disabled(text.is_empty())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                    }),
            )
            .child(
                Button::new("pane-log-close")
                    .small()
                    .label("Close")
                    .on_click(cx.listener(|this, _, _, cx| this.show_pane_log(false, cx))),
            );
        let lines = running
            .log
            .iter()
            .map(|l| div().min_w_0().child(l.clone()))
            .collect::<Vec<_>>();
        let quiet = lines.is_empty();
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(bar)
                .child(
                    div()
                        .id("pane-log")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .px_3()
                        .pb_3()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .when(quiet, |d| {
                            d.text_color(theme.muted_foreground)
                                .child("The program has not logged anything.")
                        })
                        .children(lines),
                )
                .into_any_element(),
        )
    }

    /// The pane without a program: what the user can open.
    pub(super) fn view_no_program(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let list = &self.panes.programs.list;
        let hint = if list.is_empty() {
            "Programs you add can show their own content here."
        } else {
            "Choose what to show here."
        };
        let rows = list.iter().enumerate().map(|(i, s)| {
            let name = s.name.clone();
            div()
                .id(("pane-pick", i))
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .corners_md()
                .border_1()
                .border_color(theme.border)
                .hover(|d| d.bg(theme.muted))
                .cursor_pointer()
                .text_sm()
                .child(
                    Icon::new(IconName::Play)
                        .small()
                        .text_color(theme.muted_foreground),
                )
                .child(div().flex_1().min_w_0().truncate().child(s.title.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_program(name.clone(), window, cx)
                }))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("pane-empty")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(
                empty_state(IconName::Frame, "No program open", hint, theme)
                    .flex_none()
                    .pb_4(),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(320.))
                    .px_4()
                    .pb_8()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .children(rows)
                    .child(
                        Button::new("pane-add")
                            .small()
                            .icon(Icon::new(IconName::Plus))
                            .label("Add a program")
                            .on_click(cx.listener(|this, _, _, cx| this.show_pane_settings(cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    fn by_hand(name: &str, command: &str) -> Saved {
        Saved {
            name: name.into(),
            title: name.to_uppercase(),
            source: Source::Command(words(command)),
            on: false,
            approved: Some(words(command)),
        }
    }

    #[core::prelude::v1::test]
    fn the_saved_form_reads_back() {
        let mut tutor = by_hand("tutor", "python tutor.py");
        tutor.source = Source::Folder("panes/tutor".into());
        tutor.on = true;
        let list = vec![tutor, by_hand("map", "map")];
        let text = write_list(&list, &[]).unwrap();
        assert_eq!(read_list(&text), (list, vec![]));
        assert_eq!(read_list(""), (vec![], vec![]));
    }

    #[core::prelude::v1::test]
    fn a_broken_entry_does_not_lose_the_rest() {
        let list = vec![by_hand("a", "a"), by_hand("b", "b")];
        let mut entries: Vec<Value> =
            serde_json::from_str(&write_list(&list, &[]).unwrap()).unwrap();
        let broken = serde_json::json!({"name": "new", "source": {"web": "x"}});
        entries.insert(1, broken.clone());
        // The same name twice would give one program the approval of another.
        entries.push(entries[0].clone());
        let (read, unread) = read_list(&Value::Array(entries).to_string());
        assert_eq!(read, list);
        assert_eq!(unread.len(), 2);
        // What could not be read is still there after the next change.
        let again = read_list(&write_list(&read[..1], &unread[..1]).unwrap());
        assert_eq!(again, (list[..1].to_vec(), vec![broken]));

        let (read, unread) = read_list("[{");
        assert!(read.is_empty());
        assert!(write_list(&read, &unread).unwrap().contains("[{"));
    }

    #[core::prelude::v1::test]
    fn a_changed_command_asks_again() {
        let folder = std::env::temp_dir().join(format!("sennit-test-card-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let write = |args: &str| {
            let command = format!("['python', '-u'{args}]");
            let text = format!(
                "name = 'tutor'\n[command]\nwindows = {command}\nlinux = {command}\nmacos = {command}"
            );
            std::fs::write(folder.join(manifest::FILE), text).unwrap();
        };
        write("");
        let (manifest, command) = read_manifest(&folder).unwrap();
        assert_eq!((manifest.name.as_str(), command.len()), ("tutor", 2));
        let mut program = by_hand("tutor", "x");
        program.source = Source::Folder(folder.clone());
        program.approved = None;
        assert!(!program.is_approved(&command));
        program.approved = Some(command);
        assert!(program.is_approved(&command_now(&program.source).unwrap()));
        write(", '--all'");
        assert!(!program.is_approved(&command_now(&program.source).unwrap()));
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(command_now(&program.source).is_err());
    }

    #[core::prelude::v1::test]
    fn a_command_survives_being_shown_and_typed() {
        for command in [
            vec!["python", "C:\\my panes\\a.py", "--name=it's"],
            vec!["a", "", "b\"c", "'"],
            vec!["C:\\x\\y.exe", "\\"],
        ] {
            let command: Vec<String> = command.into_iter().map(String::from).collect();
            assert_eq!(split_command(&join_command(&command)).unwrap(), command);
        }
        assert!(split_command("python 'a").is_err());
        if cfg!(windows) {
            assert_eq!(
                split_command(r#"python "C:\a b\c.py"  D:\x.py"#).unwrap(),
                ["python", r"C:\a b\c.py", r"D:\x.py"]
            );
        }
    }

    #[core::prelude::v1::test]
    fn nothing_in_a_shown_command_is_invisible() {
        let shown = |w: &str| shown_command(&[w.to_string()]);
        assert_eq!(shown("größe{1}\\x").replace('\'', ""), "größe{1}\\x");
        assert_eq!(shown("a\u{202e}b"), "a\\u{202e}b");
        assert_eq!(shown("a\u{200b}"), "a\\u{200b}");
        assert_eq!(shown("a\nb"), "'a\\nb'");
    }

    #[core::prelude::v1::test]
    fn typed_programs_are_checked() {
        assert!(typed("Tutor", "python tutor.py").is_ok());
        assert!(typed(" ", "python").is_err());
        assert!(typed("Tutor", "").is_err());
        assert!(typed("Tutor", "''").is_err());
        // It would be looked up in whatever project is open.
        assert!(typed("Tutor", "./tutor").is_err());
        assert!(typed("Tutor", "bin/tutor").is_err());
    }

    #[core::prelude::v1::test]
    fn names_from_titles_are_free_and_allowed() {
        let mut list = vec![];
        for (title, name) in [
            ("ML tutor!", "ml-tutor"),
            ("ml  Tutor", "ml-tutor-2"),
            ("数", "program"),
        ] {
            let got = name_for(title, &list);
            assert_eq!(got, name);
            saved::add(&mut list, by_hand(&got, "a")).unwrap();
        }
        let long = name_for(&"a".repeat(80), &list);
        assert!(manifest::check_name(&format!("{long}-10")).is_ok());
    }

    #[core::prelude::v1::test]
    fn a_permission_is_for_one_command() {
        let mut list = vec![];
        let first = by_hand("tutor", "python tutor.py");
        assert_eq!(put(&mut list, first.clone(), false), Ok(true));
        assert!(put(&mut list, first.clone(), false).is_err());

        let mut renamed = first.clone();
        renamed.title = "Teacher".into();
        assert_eq!(put(&mut list, renamed, true), Ok(false));

        list[0].on = true;
        let changed = by_hand("tutor", "python tutor.py --all");
        assert_eq!(put(&mut list, changed.clone(), true), Ok(true));
        assert_eq!(
            list,
            [Saved {
                on: true,
                ..changed
            }]
        );

        list.clear();
        assert!(put(&mut list, first, true).is_err());
        assert!(list.is_empty());
    }
}
