//! What worked: the steps of requests the model called repeatable, so the same request can be done
//! again without it. Only steps that go by name are kept, never places on the screen.
use super::lines::{self, Command, Target};
use serde_json::{json, Value};
use std::path::Path;

/// Requests that are kept; the one not used for longest makes room.
const MOST: usize = 200;
/// A longer way is not one to walk without looking.
const MOST_STEPS: usize = 30;

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub command: Command,
    /// The program in front that it was meant for.
    pub program: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    /// As `instant::tidy` leaves the request.
    pub request: String,
    pub steps: Vec<Step>,
    /// What the assistant said at the end.
    pub reply: String,
    /// The window in front at the end, when that was seen.
    pub end: Option<String>,
}

/// The steps of the request that is being done, until something in it cannot be repeated.
#[derive(Debug)]
pub struct Record {
    steps: Option<Vec<Step>>,
    /// The model said that the same steps will do next time.
    pub repeatable: bool,
}

impl Record {
    pub fn new(wanted: bool) -> Self {
        Self {
            steps: wanted.then(Vec::new),
            repeatable: false,
        }
    }

    /// This was not done by known steps alone.
    pub fn spoil(&mut self) {
        self.steps = None;
    }

    /// `name`: what the thing it is about is really called.
    pub fn add(&mut self, command: &Command, name: Option<&str>, program: Option<&str>) {
        let step = step(command, name, program);
        match (&mut self.steps, step) {
            (Some(steps), Some(step)) if steps.len() < MOST_STEPS => steps.push(step),
            _ => self.steps = None,
        }
    }

    pub fn finish(self, request: String, reply: &str, end: Option<String>) -> Option<Task> {
        let steps = self.steps.filter(|_| self.repeatable)?;
        let does = |s: &Step| !matches!(s.command, Command::Wait(_) | Command::Until(_));
        // One or two words ("again", "next one") mean something else each time.
        let whole = request.split_whitespace().count() >= 3;
        (whole && steps.iter().any(does)).then(|| Task {
            request,
            steps,
            reply: reply.to_string(),
            end,
        })
    }
}

fn step(command: &Command, name: Option<&str>, program: Option<&str>) -> Option<Step> {
    let named = || {
        let name = name.filter(|n| !n.trim().is_empty())?;
        Some(Target {
            name: name.to_string(),
            number: None,
        })
    };
    let command = match command {
        // What sends, deletes or pays is always decided anew.
        Command::Press(_) if name.is_some_and(lines::is_risky) => return None,
        Command::Key(keys) if lines::is_risky_key(keys) => return None,
        Command::Press(_) => Command::Press(named()?),
        Command::Fill(_, text) => Command::Fill(named()?, text.clone()),
        Command::Type(_)
        | Command::Key(_)
        | Command::Open(_)
        | Command::Raise(_)
        | Command::Wait(_)
        | Command::Until(_) => command.clone(),
        _ => return None,
    };
    let program = program.map(str::to_string);
    if goes_to_the_front(&command) && program.is_none() {
        return None;
    }
    Some(Step { command, program })
}

/// It works in the window in front, whichever that is.
pub fn goes_to_the_front(command: &Command) -> bool {
    use Command::*;
    matches!(command, Press(_) | Fill(..) | Type(_) | Key(_))
}

/// A title without its numbers: those count mails and minutes.
pub fn plain_title(title: &str) -> String {
    let letters: String = title.chars().filter(|c| !c.is_numeric()).collect();
    letters.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn write_step(step: &Step) -> Value {
    let (does, name, text) = match &step.command {
        Command::Press(t) => ("press", t.name.as_str(), ""),
        Command::Fill(t, text) => ("fill", t.name.as_str(), text.as_str()),
        Command::Type(text) => ("type", "", text.as_str()),
        Command::Key(keys) => ("key", keys.as_str(), ""),
        Command::Open(name) => ("open", name.as_str(), ""),
        Command::Raise(name) => ("raise", name.as_str(), ""),
        Command::Until(name) => ("until", name.as_str(), ""),
        Command::Wait(seconds) => {
            return json!({ "do": "wait", "seconds": seconds, "program": step.program })
        }
        _ => return Value::Null,
    };
    json!({ "do": does, "name": name, "text": text, "program": step.program })
}

fn read_step(v: &Value) -> Option<Step> {
    let text = |key: &str| v[key].as_str().map(str::to_string);
    let target = || {
        Some(Target {
            name: text("name")?,
            number: None,
        })
    };
    let command = match v["do"].as_str()? {
        "press" => Command::Press(target()?),
        "fill" => Command::Fill(target()?, text("text")?),
        "type" => Command::Type(text("text")?),
        "key" => Command::Key(text("name")?),
        "open" => Command::Open(text("name")?),
        "raise" => Command::Raise(text("name")?),
        "until" => Command::Until(text("name")?),
        "wait" => Command::Wait(v["seconds"].as_f64()?.clamp(0.0, 20.0)),
        _ => return None,
    };
    // Through the same checks as when it was kept: the file may have been changed.
    let name = command.target().map(|t| t.name.clone());
    step(&command, name.as_deref(), v["program"].as_str())
}

fn read_task(v: &Value) -> Option<Task> {
    Some(Task {
        request: v["request"].as_str()?.to_string(),
        steps: v["steps"]
            .as_array()?
            .iter()
            .map(read_step)
            .collect::<Option<_>>()?,
        reply: v["reply"].as_str()?.to_string(),
        end: v["end"].as_str().map(str::to_string),
    })
}

fn read(file: &Path) -> Vec<Task> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let all: Value = serde_json::from_str(&text).unwrap_or_default();
    let all = all.as_array().into_iter().flatten();
    all.filter_map(read_task).collect()
}

/// Failing to write only means that it is not remembered.
fn write(file: &Path, tasks: &[Task]) {
    let all: Vec<Value> = tasks
        .iter()
        .map(|t| {
            let steps: Vec<Value> = t.steps.iter().map(write_step).collect();
            json!({ "request": t.request, "steps": steps, "reply": t.reply, "end": t.end })
        })
        .collect();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let new = file.with_extension("new");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&new).and_then(|mut f| {
        std::io::Write::write_all(&mut f, Value::from(all).to_string().as_bytes())
    });
    if written.is_ok() {
        let _ = std::fs::rename(&new, file);
    }
}

/// Takes the way of doing `request` out: whoever does it that way puts it back when it went well.
pub fn take(file: &Path, request: &str) -> Option<Task> {
    let mut tasks = read(file);
    let i = tasks.iter().position(|t| t.request == request)?;
    let task = tasks.remove(i);
    write(file, &tasks);
    Some(task)
}

pub fn keep(file: &Path, task: Task) {
    let mut tasks = read(file);
    tasks.retain(|t| t.request != task.request);
    tasks.push(task);
    let over = tasks.len().saturating_sub(MOST);
    tasks.drain(..over);
    write(file, &tasks);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Command {
        lines::parse(line).unwrap().unwrap()
    }

    fn record(all: &[(&str, Option<&str>)]) -> Record {
        let mut record = Record::new(true);
        record.repeatable = true;
        for (line, name) in all {
            record.add(&parse(line), *name, Some("firefox"));
        }
        record
    }

    fn finish(record: Record) -> Option<Task> {
        record.finish("open my mail".into(), "It is open.", Some("Inbox".into()))
    }

    #[test]
    fn keeps_what_goes_by_name() {
        let steps = [
            ("open \"firefox\"", None),
            ("press \"Mail\" #4", Some("Mail (all)")),
            ("fill \"To\" \"a \\\"b\\\"\\nc\"", Some("To")),
            ("type \"x\"", None),
            ("key Enter", None),
            ("until \"Inbox\"", None),
            ("wait 500", None),
        ];
        let task = finish(record(&steps)).unwrap();
        let Command::Press(target) = &task.steps[1].command else {
            panic!()
        };
        assert_eq!((target.name.as_str(), target.number), ("Mail (all)", None));

        let dir = std::env::temp_dir().join(format!("sennit-recall-{}", std::process::id()));
        let file = dir.join("steps.json");
        keep(&file, task.clone());
        keep(&file, task.clone());
        assert_eq!(read(&file).len(), 1);
        assert_eq!(take(&file, "open my mail").as_ref(), Some(&task));
        assert_eq!(take(&file, "open my mail"), None);
        for i in 0..MOST + 5 {
            let request = format!("request number {i}");
            keep(
                &file,
                Task {
                    request,
                    ..task.clone()
                },
            );
        }
        assert_eq!(read(&file).len(), MOST);
        assert_eq!(read(&file)[0].request, "request number 5");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn leaves_out_what_is_not_the_same_next_time() {
        let fine = ("press \"Save\"", Some("Save"));
        assert!(finish(record(&[fine])).is_some());
        for bad in [
            ("click 5 5", None),
            ("press #3", None),
            ("press \"Send\"", Some("Send")),
            ("key ctrl+Enter", None),
            ("show 5 5 \"here\"", None),
            ("window \"Mail\"", None),
        ] {
            assert!(finish(record(&[fine, bad, fine])).is_none(), "{bad:?}");
        }
        // Not called repeatable, nothing done, or not a whole request.
        let mut one = record(&[fine]);
        one.repeatable = false;
        assert!(finish(one).is_none());
        assert!(finish(record(&[("wait 100", None)])).is_none());
        assert!(record(&[fine]).finish("again".into(), "", None).is_none());
        let mut spoiled = record(&[fine]);
        spoiled.spoil();
        spoiled.add(&parse("key Enter"), None, Some("a"));
        assert!(finish(spoiled).is_none());
        // Keys need to know where they go.
        let mut blind = Record::new(true);
        blind.repeatable = true;
        blind.add(&parse("key Enter"), None, None);
        assert!(finish(blind).is_none());
    }

    #[test]
    fn a_changed_file_does_not_get_around_the_question() {
        let step = |v: Value| read_step(&v);
        let press = json!({ "do": "press", "name": "Delete", "program": "a" });
        assert_eq!(step(press), None);
        assert_eq!(step(json!({ "do": "agent", "text": "rm" })), None);
        assert!(step(json!({ "do": "press", "name": "Save", "program": "a" })).is_some());
    }

    #[test]
    fn titles_are_compared_without_numbers() {
        assert_eq!(
            plain_title("(12) Inbox - Mail"),
            plain_title("(3) Inbox - Mail")
        );
        assert_ne!(plain_title("Inbox - Mail"), plain_title("Drafts - Mail"));
    }
}
