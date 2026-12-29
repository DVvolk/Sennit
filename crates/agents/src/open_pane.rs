//! Tools of the app's own for the pane: they open a program there during a reply, also one the agent
//! just wrote. The CLI reaches it over
//! its stdin and stdout, as it does for permission questions, so there is no port and no process.
use crate::event::AgentEvent;
use crate::mcp::{claude_config, McpServer, Transport};
use serde_json::{json, Value};

/// The name of the server, which no other may have for the tool to be offered.
pub const SERVER: &str = "sennit-panes";
/// The tool as the CLI calls it.
pub(crate) const TOOL: &str = "mcp__sennit-panes__open";
pub(crate) const CREATE_TOOL: &str = "mcp__sennit-panes__create";
pub(crate) const GUIDE_TOOL: &str = "mcp__sennit-panes__guide";
/// How to write a good program for the pane.
const GUIDE: &str = include_str!("pane_guide.md");
/// For programs that do more than a script can.
const DRAWING: &str = include_str!("pane_drawing.md");
/// What the ids of our own requests to the CLI start with.
const OURS: &str = "pane:";

/// A program the agent can open.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneProgram {
    pub name: String,
    pub title: String,
    /// The file with its code, if the agent wrote it.
    pub code: Option<String>,
}

/// A program the agent wrote for the pane.
#[derive(Debug, Clone, PartialEq)]
pub struct NewPane {
    pub title: String,
    /// What it is for, for the user.
    pub purpose: String,
    /// One Python file.
    pub code: String,
}

impl NewPane {
    pub(crate) fn read(input: &Value) -> Self {
        Self {
            title: text(input, "title"),
            purpose: text(input, "purpose"),
            code: text(input, "code"),
        }
    }
}

/// What the agent asks the user for.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneWish {
    /// The program with this name.
    Open(String),
    Create(NewPane),
}

pub(crate) fn text(input: &Value, field: &str) -> String {
    input[field].as_str().unwrap_or_default().to_owned()
}

/// The agent called the tool and waits. Answer with `RunInput::answer_pane`.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneCall {
    /// The CLI's id for the call, which `RunInput::give_servers` takes too.
    pub id: String,
    /// The program it wants. Empty for a new one, which has no name yet.
    pub name: String,
    /// It wrote this one.
    pub new: Option<NewPane>,
    /// It is to be started again if it runs, to load what changed.
    pub restart: bool,
    rpc: Value,
}

/// The server as the CLI is told about it, here and again with every change of the servers.
fn servers(more: &[McpServer]) -> Value {
    let config: Value = serde_json::from_str(&claude_config(more)).unwrap_or_default();
    let mut map = config["mcpServers"].clone();
    map[SERVER] = json!({ "type": "sdk", "name": SERVER });
    map
}

/// For `--mcp-config`.
pub(crate) fn config() -> String {
    json!({ "mcpServers": servers(&[]) }).to_string()
}

/// Told to the agent with a turn that has the tools. A resumed chat keeps what it was told when it began.
pub(crate) fn guidance(programs: &[PaneProgram]) -> String {
    let when = format!(
        "Beside this chat is a pane that the user sees while you work. A small program fills it: one the user has, or one you write. They will rarely ask for it, so noticing when it helps is part of your job.\n\nUnderstand the task first. Then ask yourself what the user would otherwise have to take your word for. \"It all passes\", \"it holds up\" or \"it looks right\" each stand for many things they did not see and that you may have judged too kindly. Where there is that much behind the answer, show it. Put it in the pane before you change anything, so that both of you can watch it go from wrong to right, and work with it: you can look at it too, and it is your check as much as theirs. That you would be done sooner without it does not count against it, as it stays useful while the work goes on. Where the whole answer is one fact the user can check at a glance, such as a new name, a changed setting or what a line means, just answer. If the user does not want a pane, leave it for the rest of the chat.\n\nBefore you write a program for the pane, call `{GUIDE_TOOL}`. `{CREATE_TOOL}` puts it there."
    );
    if programs.is_empty() {
        return when;
    }
    let list: Vec<String> = programs
        .iter()
        .map(|p| match &p.code {
            Some(file) => format!("“{}” ({}, written by you: {file})", p.title, p.name),
            None => format!("“{}” ({})", p.title, p.name),
        })
        .collect();
    format!(
        "{when}\n\nThe user has programs that show in a pane beside this chat: {}. When a request is about what one of them is for, use the tools of that program if you have them, and otherwise open it with `{TOOL}`, which gives you its tools. Work in it rather than doing the same another way, so that the user sees it. Such a program loads its code only when it starts: right after you changed its files, or when the user wants it updated, call `{TOOL}` with `restart` and check the result in it. Never ask the user to close and open it. The user may be asked before it opens.",
        list.join(", ")
    )
}

fn line(v: Value) -> String {
    format!("{v}\n")
}

/// The stdin line that answers a message of the CLI to the server.
fn reply(id: &str, message: Value) -> String {
    line(json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": id,
            "response": { "mcp_response": message },
        },
    }))
}

/// What to do about a `control_request` line, if it is for the server.
pub(crate) fn parse_request(v: &Value) -> Option<AgentEvent> {
    let r = &v["request"];
    if r["subtype"] != "mcp_message" || r["server_name"] != SERVER {
        return None;
    }
    let id = v["request_id"].as_str()?;
    let message = &r["message"];
    let rpc = message["id"].clone();
    let method = message["method"].as_str().unwrap_or_default();
    let tool = message["params"]["name"].as_str().unwrap_or_default();
    let result = match method {
        "tools/call" if tool == "open" || tool == "create" => {
            let arguments = &message["params"]["arguments"];
            let new = tool == "create";
            return Some(AgentEvent::OpensPane(PaneCall {
                id: id.to_owned(),
                name: text(arguments, "name"),
                new: new.then(|| NewPane::read(arguments)),
                restart: arguments["restart"] == true,
                rpc,
            }));
        }
        "tools/call" if tool == "guide" => {
            let drawing = message["params"]["arguments"]["drawing"] == true;
            let text = if drawing { DRAWING } else { GUIDE };
            json!({ "content": [{ "type": "text", "text": text }] })
        }
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": { "tools": {} },
            "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
        }),
        "tools/list" => json!({ "tools": [{
            "name": "open",
            "description": "Opens one of the user's programs in the pane beside the chat and gives you its tools. With `restart` it also loads its changed code, and you get its changed tools. The user sees the program and what you do in it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "The name of the program, such as backtest-lab" },
                    "restart": { "type": "boolean", "description": "Starts it again if it is open. For after its files were changed. What it shows and has not saved is lost." },
                },
                "required": ["name"],
            },
            // Not only after a search for tools.
            "_meta": { "anthropic/alwaysLoad": true },
        }, {
            "name": "create",
            "description": "Puts a program you wrote in the pane beside the chat and gives you its tools. The user sees the pane while you work and will rarely ask for it. It is for what they would otherwise have to take your word for: where much is behind an answer such as \"it all passes\" or \"it looks right\", show it, best before you change anything; not when the whole answer is one fact they can check at a glance. Read `guide` first. The user is shown the code and asked once. To change the program later, edit its file; do not create it again.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "A few words for the user" },
                    "purpose": { "type": "string", "description": "What the user gets from it, in one sentence" },
                    "code": { "type": "string", "description": "The Python file, as `guide` explains" },
                },
                "required": ["title", "purpose", "code"],
            },
            "_meta": { "anthropic/alwaysLoad": true },
        }, {
            "name": "guide",
            "description": "How to decide what a program for the pane shows, and how to write one. Read it once before your first `create`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "drawing": { "type": "boolean", "description": "The second part, only for programs that move, play or are drawn in with the mouse" },
                },
            },
            "_meta": { "anthropic/alwaysLoad": true },
        }] }),
        // Notifications want no answer, but the CLI waits for one to its own request.
        _ if rpc.is_null() || method == "ping" => json!({}),
        _ => {
            let error = json!({ "code": -32601, "message": "There is no such method." });
            let message = json!({ "jsonrpc": "2.0", "id": rpc, "error": error });
            return Some(AgentEvent::Reply(reply(id, message)));
        }
    };
    let message = json!({ "jsonrpc": "2.0", "id": rpc, "result": result });
    Some(AgentEvent::Reply(reply(id, message)))
}

/// What a `control_response` line says about servers given with `give_line`.
pub(crate) fn parse_response(v: &Value) -> Option<AgentEvent> {
    let r = &v["response"];
    let id = r["request_id"].as_str()?.strip_prefix(OURS)?.to_owned();
    let errors = r["response"]["errors"].as_object();
    let problem = if r["subtype"] == "success" {
        errors.and_then(|e| e.values().next()).map(Value::to_string)
    } else {
        Some(r["error"].as_str().unwrap_or("unknown error").to_owned())
    };
    Some(AgentEvent::ServersGiven { id, problem })
}

/// The stdin line that gives the CLI servers during a turn. Those it was started with stay.
pub(crate) fn give_line(call: &PaneCall, more: &[McpServer]) -> String {
    let mut more = more.to_vec();
    for server in &mut more {
        // The CLI stays connected to a server it knows, and would not see that its tools changed.
        if let Transport::Http { headers, .. } = &mut server.transport {
            headers.push(("Sennit-Call".into(), call.id.clone()));
        }
    }
    line(json!({
        "type": "control_request",
        "request_id": format!("{OURS}{}", call.id),
        "request": { "subtype": "mcp_set_servers", "servers": servers(&more) },
    }))
}

/// The stdin line with the result of the tool.
pub(crate) fn answer_line(call: &PaneCall, result: Result<&str, &str>) -> String {
    let text = result.unwrap_or_else(|e| e);
    let result = json!({
        "content": [{ "type": "text", "text": text }],
        "isError": result.is_err(),
    });
    let message = json!({ "jsonrpc": "2.0", "id": call.rpc, "result": result });
    reply(&call.id, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::Transport;

    fn request(message: Value) -> Value {
        json!({
            "type": "control_request",
            "request_id": "r1",
            "request": { "subtype": "mcp_message", "server_name": SERVER, "message": message },
        })
    }

    fn sent(event: Option<AgentEvent>) -> Value {
        match event {
            Some(AgentEvent::Reply(line)) => {
                assert!(line.ends_with('\n') && line.lines().count() == 1);
                serde_json::from_str(&line).unwrap()
            }
            e => panic!("{e:?}"),
        }
    }

    fn call() -> PaneCall {
        let params = json!({ "name": "open", "arguments": { "name": "lab", "restart": true } });
        let v = request(json!({ "id": 7, "method": "tools/call", "params": params }));
        match parse_request(&v) {
            Some(AgentEvent::OpensPane(call)) => call,
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn the_server_is_introduced_without_the_app() {
        let start =
            json!({ "id": 0, "method": "initialize", "params": { "protocolVersion": "x" } });
        let v = sent(parse_request(&request(start)));
        assert_eq!(v["response"]["request_id"], "r1");
        let message = &v["response"]["response"]["mcp_response"];
        assert_eq!(
            (&message["id"], &message["result"]["protocolVersion"]),
            (&json!(0), &json!("x"))
        );
        let list = sent(parse_request(&request(
            json!({ "id": 1, "method": "tools/list" }),
        )));
        let tools = &list["response"]["response"]["mcp_response"]["result"]["tools"];
        assert_eq!(
            format!("mcp__{SERVER}__{}", tools[0]["name"].as_str().unwrap()),
            TOOL
        );
        assert_eq!(tools[1]["name"], "create");
        let guide = sent(parse_request(&request(json!({
            "id": 3, "method": "tools/call", "params": { "name": "guide" },
        }))));
        let content = &guide["response"]["response"]["mcp_response"]["result"]["content"];
        assert_eq!(content[0]["text"], GUIDE);
        let drawing = sent(parse_request(&request(json!({
            "id": 4, "method": "tools/call", "params": { "name": "guide", "arguments": { "drawing": true } },
        }))));
        let content = &drawing["response"]["response"]["mcp_response"]["result"]["content"];
        assert_eq!(content[0]["text"], DRAWING);
        // Every request of the CLI is answered, or it would wait.
        sent(parse_request(&request(
            json!({ "method": "notifications/initialized" }),
        )));
        let other = sent(parse_request(&request(
            json!({ "id": 2, "method": "prompts/list" }),
        )));
        assert!(other["response"]["response"]["mcp_response"]["error"].is_object());
    }

    #[test]
    fn only_requests_for_this_server_are_taken() {
        let mut v = request(json!({ "id": 1, "method": "tools/list" }));
        v["request"]["server_name"] = json!("other");
        assert_eq!(parse_request(&v), None);
        v["request"]["subtype"] = json!("can_use_tool");
        assert_eq!(parse_request(&v), None);
    }

    #[test]
    fn a_call_is_answered_by_its_ids() {
        let call = call();
        assert_eq!((call.id.as_str(), call.name.as_str()), ("r1", "lab"));
        assert!(call.restart && call.new.is_none());
        let arguments = json!({ "title": "Cases", "purpose": "p", "code": "x = 1" });
        let params = json!({ "name": "create", "arguments": arguments });
        let v = request(json!({ "id": 8, "method": "tools/call", "params": params }));
        let Some(AgentEvent::OpensPane(made)) = parse_request(&v) else {
            panic!("no call");
        };
        // The question before the call has the same input, which is how the two are matched.
        assert_eq!(
            (made.new, made.name.as_str()),
            (Some(NewPane::read(&arguments)), "")
        );
        let v: Value = serde_json::from_str(&answer_line(&call, Err("no"))).unwrap();
        let message = &v["response"]["response"]["mcp_response"];
        assert_eq!(
            (&v["response"]["request_id"], &message["id"]),
            (&json!("r1"), &json!(7))
        );
        assert_eq!(message["result"]["isError"], true);
        assert_eq!(message["result"]["content"][0]["text"], "no");
    }

    #[test]
    fn servers_are_given_beside_the_own_one() {
        let lab = McpServer {
            name: "pane-lab".into(),
            transport: Transport::Http {
                url: "http://127.0.0.1:1/mcp".into(),
                sse: false,
                headers: vec![],
            },
            enabled: true,
            trusted: false,
        };
        let v: Value = serde_json::from_str(&give_line(&call(), &[lab])).unwrap();
        let servers = v["request"]["servers"].as_object().unwrap();
        // The CLI drops what is not in the list.
        assert_eq!(servers[SERVER]["type"], "sdk");
        assert_eq!(servers["pane-lab"]["type"], "http");
        // Another one with every call, or changed tools would not be noticed.
        assert_eq!(servers["pane-lab"]["headers"]["Sennit-Call"], "r1");

        let response = |response: Value| {
            let id = &v["request_id"];
            let mut r = json!({ "type": "control_response", "response": response });
            r["response"]["request_id"] = id.clone();
            parse_response(&r)
        };
        let given = |problem: Option<&str>| {
            let problem = problem.map(str::to_owned);
            Some(AgentEvent::ServersGiven {
                id: "r1".into(),
                problem,
            })
        };
        let ok = json!({ "added": ["pane-lab"], "removed": [], "errors": {} });
        assert_eq!(
            response(json!({ "subtype": "success", "response": ok })),
            given(None)
        );
        let bad = json!({ "errors": { "pane-lab": "refused" } });
        let bad = response(json!({ "subtype": "success", "response": bad }));
        assert_eq!(bad, given(Some("\"refused\"")));
        let old = response(json!({ "subtype": "error", "error": "unknown" }));
        assert_eq!(old, given(Some("unknown")));
        let other = json!({ "response": { "request_id": "x", "subtype": "success" } });
        assert_eq!(parse_response(&other), None);
    }
}
