//! What a tool call was given and returned, as text, and the agent's to-do list.
use crate::event::{tool_text, Todo, TodoChange, TodoState};
use serde_json::Value;

/// What a call was given: the command, path or question alone where that says it all, otherwise
/// every argument on a line of its own.
pub(super) fn input(name: &str, input: &Value) -> String {
    // What the agent does on the screen, and types there, stays out of the history.
    if name.starts_with("mcp__sennit-computer__") {
        return String::new();
    }
    let telling = match name {
        "Bash" => "command",
        // The change itself is shown as a difference.
        "Read" | "Edit" | "Write" | "MultiEdit" => "file_path",
        "NotebookEdit" => "new_source",
        "Agent" | "Task" => "prompt",
        _ => "",
    };
    if let Some(text) = input[telling].as_str() {
        return tool_text(text);
    }
    let lines: Vec<String> = input
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| match v.as_str() {
            Some(text) => format!("{k}: {text}"),
            None => format!("{k}: {v}"),
        })
        .collect();
    tool_text(&lines.join("\n"))
}

/// The text of a tool result, which is a string or a list of blocks. Pictures are left out.
pub(super) fn output(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        let text = text.trim();
        let inner = text
            .strip_prefix("<tool_use_error>")
            .and_then(|t| t.strip_suffix("</tool_use_error>"));
        return tool_text(inner.unwrap_or(text));
    }
    let blocks = content.as_array().into_iter().flatten();
    let texts: Vec<&str> = blocks
        .filter_map(|b| match b["type"].as_str() {
            Some("text") => b["text"].as_str(),
            Some("image") => Some("(picture)"),
            _ => None,
        })
        .collect();
    tool_text(&texts.join("\n"))
}

fn state(v: &Value) -> Option<TodoState> {
    match v.as_str()? {
        "pending" => Some(TodoState::Open),
        "in_progress" => Some(TodoState::Doing),
        "completed" => Some(TodoState::Done),
        _ => None,
    }
}

/// What a to-do tool did, from its structured result (recorded from claude 2.1.357).
pub(super) fn todo_change(r: &Value) -> Option<TodoChange> {
    let text = |v: &Value| v.as_str().map(str::to_owned);
    let todo = |v: &Value, title: &str| {
        Some(Todo {
            id: text(&v["id"])?,
            title: text(&v[title])?,
            state: state(&v["status"]).unwrap_or(TodoState::Open),
        })
    };
    // TaskCreate, and TaskGet, which also says the state.
    if let Some(new) = todo(&r["task"], "subject") {
        return Some(TodoChange::Add(new));
    }
    // TaskList
    if let Some(all) = r["tasks"].as_array() {
        let all: Option<Vec<Todo>> = all.iter().map(|t| todo(t, "subject")).collect();
        return all.map(TodoChange::All);
    }
    // TodoWrite, whose steps have no id.
    if let Some(all) = r["newTodos"].as_array() {
        let all = all.iter().enumerate().filter_map(|(i, t)| {
            Some(Todo {
                id: i.to_string(),
                title: text(&t["content"])?,
                state: state(&t["status"])?,
            })
        });
        return Some(TodoChange::All(all.collect()));
    }
    // TaskUpdate
    let id = text(&r["taskId"])?;
    let to = &r["statusChange"]["to"];
    if to == "deleted" {
        return Some(TodoChange::Remove(id));
    }
    Some(TodoChange::State(id, state(to)?))
}

/// New names for steps. Only the call says them, not its result.
pub(super) fn renamed_todos(v: &Value) -> impl Iterator<Item = TodoChange> + '_ {
    let blocks = v["message"]["content"].as_array().into_iter().flatten();
    blocks
        .filter(|b| b["type"] == "tool_use" && b["name"] == "TaskUpdate")
        .filter_map(|b| {
            let of = |k: &str| b["input"][k].as_str().map(str::to_owned);
            Some(TodoChange::Rename(of("taskId")?, of("subject")?))
        })
}

#[cfg(test)]
mod tests {
    use super::super::parse_line;
    use super::*;
    use crate::event::AgentEvent;
    use serde_json::json;

    #[test]
    fn a_call_is_shown_by_what_matters() {
        let of = |name, v: Value| input(name, &v);
        assert_eq!(
            of("Bash", json!({"command": "a\nb", "description": "x"})),
            "a\nb"
        );
        let edit = json!({"file_path": "/w/a", "old_string": "x", "new_string": "y"});
        assert_eq!(of("Edit", edit), "/w/a");
        let other = json!({"limit": 3, "query": "tea"});
        assert_eq!(of("mcp__shop__find", other), "limit: 3\nquery: tea");
        assert_eq!(
            of("mcp__sennit-computer__type_text", json!({"text": "secret"})),
            ""
        );
        assert_eq!(of("Odd", Value::Null), "");
    }

    #[test]
    fn output_is_text_only() {
        assert_eq!(output(&json!("one\ntwo\n")), "one\ntwo");
        assert_eq!(
            output(&json!("<tool_use_error>No such file</tool_use_error>")),
            "No such file"
        );
        let blocks = json!([{"type": "text", "text": "a"}, {"type": "image", "source": {"data": "xyz"}}, {"type": "new"}]);
        assert_eq!(output(&blocks), "a\n(picture)");
        assert_eq!(output(&Value::Null), "");
    }

    #[test]
    fn follows_thinking_and_the_to_do_list() {
        let raw = include_str!("../../tests/fixtures/claude_todos.jsonl");
        let events: Vec<AgentEvent> = raw.lines().flat_map(parse_line).collect();
        let thought: String = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Thinking(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(thought.starts_with("Let me look."), "{thought}");
        let mut list = Vec::new();
        let mut seen = Vec::new();
        for e in events {
            if let AgentEvent::Todo(change) = e {
                change.apply(&mut list);
                let now: Vec<String> = list
                    .iter()
                    .map(|t| format!("{} {:?}", t.title, t.state))
                    .collect();
                seen.push(now.join(", "));
            }
        }
        assert_eq!(seen, ["Fix it Open", "Fix it Doing", "Renamed Doing", ""]);
    }

    #[test]
    fn a_whole_list_replaces_the_old_one() {
        let whole = json!({"oldTodos": [], "newTodos": [
            {"content": "Do a", "status": "in_progress", "activeForm": "Doing a"},
            {"content": "Do b", "status": "pending", "activeForm": "Doing b"}]});
        let Some(TodoChange::All(list)) = todo_change(&whole) else {
            panic!();
        };
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].state, TodoState::Doing);
        assert_eq!(todo_change(&json!({"stdout": "x"})), None);
        assert_eq!(todo_change(&json!("Error: no")), None);
        let refused = json!({"success": false, "taskId": "9", "updatedFields": []});
        assert_eq!(todo_change(&refused), None);
    }
}
