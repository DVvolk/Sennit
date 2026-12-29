//! Claude opens a program in the pane during its reply. The user is asked in the chat, unless they
//! agreed to the command before and nothing else has to make room. Claude waits until the program is
//! ready and then has its tools.
use super::super::chat::Approval;
use super::super::Workbench;
use super::card::changed_elsewhere;
use super::command::command_now;
use super::servers::{other_servers, server_rule};
use super::Spec;
use crate::widgets::banner;
use ::panes::manifest::server_name;
use ::panes::Saved;
use agents::mcp::McpServer;
use agents::{Answer, PaneCall, PaneProgram, Question, RunRequest, PANES_SERVER};
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::HashMap;
use std::time::Duration;
use store::Provider;

/// How much of its output Claude gets when a program ended.
const LAST_LINES: usize = 20;
/// How often to look whether a program is ready.
const LOOK: Duration = Duration::from_millis(100);

/// A program Claude wants to open, for the question to the user.
struct Wish {
    program: Saved,
    /// Exactly this command is saved and started.
    command: Vec<String>,
    /// The title of the program that ends for it.
    ends: Option<String>,
}

impl Wish {
    fn is_new(&self) -> bool {
        !self.program.is_approved(&self.command)
    }
}

/// What is going on in one run of Claude.
#[derive(Default)]
pub(crate) struct Openings {
    /// The names of the programs it was told about.
    offered: Vec<String>,
    /// Questions that nobody has seen yet, by their ids.
    looking: Vec<String>,
    /// What the questions are about, by their ids.
    wishes: HashMap<String, Wish>,
    /// By name: the command that may start now, or why it may not.
    agreed: HashMap<String, Result<Vec<String>, String>>,
    /// Calls for which the CLI is being given the tools, by their ids.
    giving: HashMap<String, (PaneCall, McpServer)>,
    tasks: Vec<Task<()>>,
}

impl Openings {
    /// A question needs no answer any more.
    pub(crate) fn forget(&mut self, question: &str) {
        self.looking.retain(|id| id != question);
        self.wishes.remove(question);
    }
}

/// How far a program is that was started for Claude.
enum State {
    Starting,
    /// With its server, if it has tools.
    Ready(Option<McpServer>),
    Gone(String),
}

/// The programs that can be offered. A server that is there already must not be taken for one of
/// ours: Claude goes by the names.
fn offered(list: &[Saved], servers: &[String]) -> Vec<PaneProgram> {
    let taken = |name: &str| servers.iter().any(|s| s.eq_ignore_ascii_case(name));
    if taken(PANES_SERVER) {
        return Vec::new();
    }
    list.iter()
        .filter(|s| !taken(&server_name(&s.name)))
        .map(|s| PaneProgram {
            name: s.name.clone(),
            title: s.title.clone(),
        })
        .collect()
}

/// Why a program ended, with the end of its output: often Claude can fix what is wrong.
fn with_output<'a>(why: &str, log: impl ExactSizeIterator<Item = &'a String>) -> String {
    if log.len() == 0 {
        return why.to_owned();
    }
    let skip = log.len().saturating_sub(LAST_LINES);
    let lines: Vec<&str> = log.skip(skip).map(String::as_str).collect();
    format!("{why}\nThe end of its output:\n{}", lines.join("\n"))
}

impl Workbench {
    /// Tells a run that is about to start which programs it can open.
    pub(crate) async fn offer_panes(
        this: &WeakEntity<Self>,
        chat_id: i64,
        provider: Provider,
        req: &mut RunRequest,
        cx: &mut AsyncWindowContext,
    ) {
        let Some(cwd) = req.cwd.clone() else {
            return;
        };
        let found = this.update(cx, |this, _| {
            if !this.panes_fit(chat_id, provider, &cwd) {
                return None;
            }
            this.panes.programs.read(&this.db).ok()?;
            let own = this.mcp.servers.iter().map(|s| s.name.clone());
            Some((this.panes.programs.list.clone(), own.collect::<Vec<_>>()))
        });
        let Some((list, mut servers)) = found.ok().flatten().filter(|(l, _)| !l.is_empty()) else {
            return;
        };
        let args = req.extra_args.clone();
        servers.extend(
            cx.background_spawn(async move { other_servers(&cwd, &args) })
                .await,
        );
        req.panes = offered(&list, &servers);
        let names = req.panes.iter().map(|p| p.name.clone()).collect();
        this.update(cx, |this, _| {
            if let Some(run) = this.runs.get_mut(&chat_id) {
                run.panes.offered = names;
            }
        })
        .ok();
    }

    /// Claude asks whether it may open a program: looks what that would run now.
    pub(crate) fn claude_wants_pane(
        &mut self,
        chat_id: i64,
        q: Question,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = q.pane().unwrap_or_default().to_owned();
        let read = self.panes.programs.read(&self.db);
        let program = self.panes.programs.find(&name).cloned();
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        let program = program.filter(|_| run.panes.offered.contains(&name));
        let program = read.and(program.ok_or("There is no program of that name.".to_string()));
        run.panes.looking.push(q.id.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            let wish = match program {
                Ok(program) => {
                    let source = program.source.clone();
                    let command = cx.background_spawn(async move { command_now(&source) });
                    command.await.map(|command| Wish {
                        program,
                        command,
                        ends: None,
                    })
                }
                Err(e) => Err(e),
            };
            this.update_in(cx, |this, window, cx| {
                this.pane_wish(chat_id, name, q, wish, window, cx)
            })
            .ok();
        });
        run.panes.tasks.push(task);
    }

    /// Asks the user, if that is needed.
    fn pane_wish(
        &mut self,
        chat_id: i64,
        name: String,
        q: Question,
        wish: Result<Wish, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let other = self.panes.running.as_ref();
        let other = other.filter(|r| r.spec.name != name && !r.ended() && !r.stopping);
        let ends = other.map(|r| r.spec.title.clone());
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        let Some(at) = run.panes.looking.iter().position(|id| *id == q.id) else {
            return;
        };
        run.panes.looking.remove(at);
        let agreed = match wish {
            Ok(wish) if wish.is_new() || ends.is_some() => {
                run.panes.wishes.insert(q.id.clone(), Wish { ends, ..wish });
                if let Some(news) = self.ask_user(chat_id, q, window, cx) {
                    self.notify_away(chat_id, news, window, cx);
                }
                cx.notify();
                return;
            }
            Ok(wish) => Ok(wish.command),
            // The call goes through, so that Claude hears why nothing opened.
            Err(e) => Err(e),
        };
        self.let_claude_open(chat_id, &q, name, agreed);
    }

    /// Lets the call go on, with what the user allowed for the tools of the program.
    fn let_claude_open(
        &mut self,
        chat_id: i64,
        q: &Question,
        name: String,
        agreed: Result<Vec<String>, String>,
    ) -> bool {
        let rules = agreed.as_ref().map_or_else(
            |_| Vec::new(),
            |command| self.pane_rules_of(&name, command.clone()),
        );
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return false;
        };
        run.panes.agreed.insert(name, agreed);
        let input = run.input.as_ref();
        input.is_some_and(|i| i.answer(q, &Answer::Allow { rules }))
    }

    /// The user said yes in the chat. False if this was no question about a pane.
    pub(crate) fn agree_to_pane(&mut self, chat_id: i64, q: &Question) -> Option<bool> {
        let run = self.runs.get_mut(&chat_id)?;
        let wish = run.panes.wishes.remove(&q.id)?;
        let account = run.account.clone();
        let name = wish.program.name.clone();
        // The user may have agreed in the pane or another window meanwhile.
        let _ = self.panes.programs.read(&self.db);
        let now = self.panes.programs.find(&name);
        let saved = if !now.is_some_and(|s| s.is_approved(&wish.command)) {
            let mut program = wish.program.clone();
            program.approved = Some(wish.command.clone());
            self.keep_program(program, Some(&wish.program))
        } else {
            Ok(())
        };
        let sent = self.let_claude_open(chat_id, q, name, saved.map(|()| wish.command));
        // The new permission is no reason to start a run of its own for the next message.
        let setup = self.run_setup(chat_id, &account);
        if let Some(run) = self.runs.get_mut(&chat_id) {
            run.setup = setup;
        }
        Some(sent)
    }

    /// Claude calls the tool: starts the program and waits for it.
    pub(crate) fn claude_opens_pane(
        &mut self,
        chat_id: i64,
        call: PaneCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        // A rule of the project can let the call through without a question.
        let agreed = run.panes.agreed.remove(&call.name);
        let agreed = agreed.unwrap_or_else(|| Err("The user was not asked about this.".into()));
        let opened =
            agreed.and_then(|command| self.open_for_claude(chat_id, &call, command, window, cx));
        if let Err(why) = opened {
            self.answer_opening(chat_id, &call, Err(&format!("Nothing was opened. {why}")));
            return;
        }
        let task = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(LOOK).await;
            let state = this.update(cx, |this, _| this.opening_state(chat_id, &call.name));
            let Ok(state) = state else {
                return;
            };
            if matches!(state, State::Starting) {
                continue;
            }
            this.update(cx, |this, _| this.opening_ended(chat_id, call, state))
                .ok();
            return;
        });
        if let Some(run) = self.runs.get_mut(&chat_id) {
            run.panes.tasks.push(task);
        }
    }

    fn open_for_claude(
        &mut self,
        chat_id: i64,
        call: &PaneCall,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let name = call.name.as_str();
        let run = self.runs.get(&chat_id).ok_or("The reply is over.")?;
        if !self.panes_fit(chat_id, run.account.provider, &run.cwd) {
            return Err("The project of this chat is not open any more.".into());
        }
        self.panes.programs.read(&self.db)?;
        let program = self.panes.programs.find(name).cloned();
        let program = program.filter(|s| s.is_approved(&command));
        let program = program.ok_or_else(|| changed_elsewhere(name))?;
        let running = self.panes.running.as_ref();
        // An old chat does not know `restart`: Claude keeps the tools as they were when it began.
        let same = running.is_some_and(|r| r.spec.command == command && r.reload.is_none());
        self.panes.shown = true;
        if call.restart || !(same && self.program_runs(name)) {
            // A narrow window has room for one of the two, and the user is in the chat.
            let over = self.panes.area.over;
            self.panes.programs.forget_start();
            self.start_program(&program, command, window, cx);
            self.panes.area.over = over;
        }
        cx.notify();
        Ok(())
    }

    fn opening_state(&self, chat_id: i64, name: &str) -> State {
        let waits = self.panes.next.as_ref().is_some_and(|s| s.name == name);
        if waits {
            return State::Starting;
        }
        let gone = |why: &str| State::Gone(why.to_owned());
        let (Some(r), Some(run)) = (&self.panes.running, self.runs.get(&chat_id)) else {
            return gone(
                self.panes
                    .programs
                    .problem()
                    .unwrap_or("The pane was closed."),
            );
        };
        if r.spec.name != name {
            return gone("Another program was opened in the pane.");
        }
        if r.stopping || r.ended() {
            return State::Gone(with_output(&r.note, r.log.iter()));
        }
        if !r.ready || r.program.is_none() {
            return State::Starting;
        }
        State::Ready(self.pane_server_for(chat_id, run.account.provider, &run.cwd))
    }

    fn opening_ended(&mut self, chat_id: i64, call: PaneCall, state: State) {
        match state {
            State::Starting => {}
            State::Ready(Some(server)) => {
                let Some(run) = self.runs.get_mut(&chat_id) else {
                    return;
                };
                let input = run.input.as_ref();
                if input.is_some_and(|i| i.give_servers(&call, std::slice::from_ref(&server))) {
                    run.panes.giving.insert(call.id.clone(), (call, server));
                }
            }
            State::Ready(None) => {
                let text = "It is open, but it has no tools for you.";
                self.answer_opening(chat_id, &call, Ok(text));
            }
            State::Gone(why) => {
                let text = format!("The program is not open. {why}");
                self.answer_opening(chat_id, &call, Err(&text));
            }
        }
    }

    /// The CLI has the tools now, or says why not.
    pub(crate) fn claude_got_servers(&mut self, chat_id: i64, id: &str, problem: Option<String>) {
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        let Some((call, server)) = run.panes.giving.remove(id) else {
            return;
        };
        let (provider, cwd) = (run.account.provider, run.cwd.clone());
        let problem = problem.or_else(|| {
            // It may have been stopped meanwhile.
            let now = self.pane_server_for(chat_id, provider, &cwd);
            (now.as_ref() != Some(&server)).then(|| "It was closed.".into())
        });
        if let Some(why) = problem {
            let text = format!("You do not have the tools of the program. {why}");
            self.answer_opening(chat_id, &call, Err(&text));
            return;
        }
        let text = format!(
            "It is open beside the chat. Its tools are the ones that start with {}__, and you can use them now.",
            server_rule(&call.name)
        );
        self.panes.given.insert(chat_id, server);
        self.answer_opening(chat_id, &call, Ok(&text));
    }

    fn answer_opening(&self, chat_id: i64, call: &PaneCall, result: Result<&str, &str>) {
        let run = self.runs.get(&chat_id);
        if let Some(input) = run.and_then(|r| r.input.as_ref()) {
            input.answer_pane(call, result);
        }
    }

    /// What was allowed for the tools of a program with this command.
    fn pane_rules_of(&self, name: &str, command: Vec<String>) -> Vec<String> {
        let spec = Spec {
            name: name.into(),
            title: String::new(),
            command,
        };
        self.saved_pane_rules(&spec)
    }

    /// The question in the chat, if this one is about a pane.
    pub(crate) fn pane_question_bar(
        &self,
        q: &Question,
        openings: &Openings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let wish = openings.wishes.get(&q.id)?;
        let theme = cx.theme().clone();
        let title = format!("Claude wants to open “{}”. Allow it?", wish.program.title);
        let ends = wish.ends.as_ref();
        let ends = ends.map(|t| format!("This ends “{t}”, which is in the pane now."));
        let details = wish.is_new().then(|| {
            let before = wish.program.approved.as_ref();
            self.command_details(&wish.command, before, &theme)
        });
        let answer = |id: &'static str, label: &'static str, choice, cx: &mut Context<Self>| {
            Button::new(id)
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |this, _, w, cx| this.answer_question(choice, w, cx)))
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap_1p5()
            .child(answer("pane-open", "Allow and open", Approval::Once, cx).primary())
            .child(answer("pane-no", "No", Approval::Deny, cx).danger());
        Some(
            banner(title, theme.warning)
                .flex()
                .flex_col()
                .gap_1p5()
                .children(details)
                .children(ends)
                .child(buttons)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::panes::Source;

    #[core::prelude::v1::test]
    fn a_program_is_not_offered_when_its_name_is_taken() {
        let program = |name: &str| Saved {
            name: name.into(),
            title: name.to_uppercase(),
            source: Source::Command(vec![name.into()]),
            on: false,
            approved: None,
        };
        let list = [program("lab"), program("tutor")];
        let names = |servers: &[&str]| {
            let servers: Vec<_> = servers.iter().map(|s| s.to_string()).collect();
            let got = offered(&list, &servers).into_iter().map(|p| p.name);
            got.collect::<Vec<_>>()
        };
        assert_eq!(names(&["other"]), ["lab", "tutor"]);
        assert_eq!(names(&["Pane-Lab"]), ["tutor"]);
        // A server with the name of ours would get the calls.
        assert!(names(&["sennit-panes"]).is_empty());
    }

    #[core::prelude::v1::test]
    fn claude_sees_the_end_of_the_output() {
        let log: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        let text = with_output("It ended.", log.iter());
        assert!(text.starts_with("It ended.\n"));
        assert!(text.contains("line 10\n") && text.ends_with("line 29"));
        assert!(!text.contains("line 9\n"));
        assert_eq!(with_output("It ended.", [].iter()), "It ended.");
    }

    #[core::prelude::v1::test]
    fn another_command_is_asked_about_again() {
        let mut wish = Wish {
            program: Saved {
                name: "lab".into(),
                title: "Lab".into(),
                source: Source::Command(vec!["lab".into()]),
                on: false,
                approved: None,
            },
            command: vec!["lab".into()],
            ends: None,
        };
        assert!(wish.is_new());
        wish.program.approved = Some(vec!["lab".into()]);
        assert!(!wish.is_new());
        wish.command.push("--other".into());
        assert!(wish.is_new());
    }
}
