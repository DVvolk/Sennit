//! A running pane program: its process and the messages from and to it.
use crate::io::{line, read};
use crate::messages::{FromProgram, ToProgram};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the program has no command")]
    NoCommand,
    #[error("could not start {0}: {1}")]
    Start(String, std::io::Error),
}

/// What to start.
pub struct Start {
    /// The program and its arguments.
    pub command: Vec<String>,
    /// The folder it works in.
    pub folder: PathBuf,
    /// Its first message.
    pub hello: ToProgram,
}

/// What comes from the program.
#[derive(Debug)]
pub enum Event {
    Message(FromProgram, Vec<u8>),
    /// A line it wrote to stderr.
    Log(String),
    /// It ended, or was stopped for the reason given.
    Exited(String),
}

/// A started program. Dropping it ends the program.
pub struct Program {
    out: mpsc::Sender<Vec<u8>>,
    _stop: tokio::sync::oneshot::Sender<()>,
}

impl Program {
    /// Whether there was room for the message.
    pub fn send(&self, message: &ToProgram) -> bool {
        self.out.try_send(line(message)).is_ok()
    }
}

/// Starts a program. Must be called inside a tokio runtime. When the receiver is not read, the
/// program has to wait.
pub fn start(start: Start) -> Result<(Program, mpsc::Receiver<Event>), Error> {
    let (name, args) = start.command.split_first().ok_or(Error::NoCommand)?;
    let mut cmd = Command::new(agents::program(name));
    cmd.args(args)
        .current_dir(&start.folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    agents::quiet(&mut cmd);
    let failed = |e| Error::Start(name.clone(), e);
    let mut child = cmd.spawn().map_err(failed)?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(failed(std::io::Error::other("no pipes")));
    };

    let (out, mut out_rx) = mpsc::channel::<Vec<u8>>(256);
    // Small, as each may carry a picture.
    let (events, events_rx) = mpsc::channel(2);
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let _ = out.try_send(line(&start.hello));
    tokio::spawn(async move {
        while let Some(line) = out_rx.recv().await {
            if stdin.write_all(&line).await.is_err() {
                break;
            }
        }
    });
    let log = events.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if log.send(Event::Log(line)).await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let mut from = BufReader::with_capacity(256 * 1024, stdout);
        let why = loop {
            let next = tokio::select! {
                next = read(&mut from) => next,
                _ = &mut stopped => return,
            };
            match next {
                Ok(Some((message, bytes))) => {
                    if events.send(Event::Message(message, bytes)).await.is_err() {
                        return;
                    }
                }
                Ok(None) => break "The program ended.".to_string(),
                Err(e) => break format!("The program was stopped: {e}"),
            }
        };
        drop(child);
        let _ = events.send(Event::Exited(why)).await;
    });
    Ok((Program { out, _stop: stop }, events_rx))
}

/// Ends all programs, for when the app quits.
pub fn end_all() {}
