//! The plan limits of an OpenAI account, asked from the CLI's own `codex app-server` (JSON
//! Lines over stdio, `account/rateLimits/read`). It sends no prompt, so it uses no tokens.
use super::{command, Error};
use crate::usage::{ModelWeek, UsageReport};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout, Command};

const TIMEOUT: Duration = Duration::from_secs(30);
/// How long the server gets to end by itself once its input is closed.
const END_WAIT: Duration = Duration::from_secs(2);

/// Asks the CLI for the account's current limits.
pub async fn fetch_usage(dir: &Path) -> Result<UsageReport, Error> {
    let mut cmd = command(dir);
    // Its own folder, so no project's settings apply.
    cmd.arg("app-server").current_dir(dir);
    ask(cmd).await
}

fn failed(message: impl Into<String>) -> Error {
    Error::Usage(message.into())
}

async fn ask(mut cmd: Command) -> Result<UsageReport, Error> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(failed("could not talk to the CLI"));
    };
    let mut lines = BufReader::new(stdout).lines();
    let answer = tokio::time::timeout(TIMEOUT, talk(&mut stdin, &mut lines))
        .await
        .unwrap_or_else(|_| Err(failed("timed out")));
    // The end of its input ends the server. Killing it would only hit the npm wrapper.
    drop(stdin);
    let _ = tokio::time::timeout(END_WAIT, child.wait()).await;
    let report = parse(&answer?);
    if report.is_empty() {
        return Err(failed("the CLI did not report any limits for this account"));
    }
    Ok(report)
}

async fn talk(
    stdin: &mut ChildStdin,
    lines: &mut Lines<BufReader<ChildStdout>>,
) -> Result<Value, Error> {
    let hello = json!({"method": "initialize", "id": 0, "params": {"clientInfo": {
        "name": "sennit", "title": "Sennit", "version": env!("CARGO_PKG_VERSION"),
    }}});
    send(stdin, &hello).await?;
    answer(lines, 0).await?;
    send(stdin, &json!({"method": "initialized", "params": {}})).await?;
    send(
        stdin,
        &json!({"method": "account/rateLimits/read", "id": 1}),
    )
    .await?;
    answer(lines, 1).await
}

async fn send(stdin: &mut ChildStdin, message: &Value) -> Result<(), Error> {
    stdin.write_all(format!("{message}\n").as_bytes()).await?;
    stdin.flush().await?;
    Ok(())
}

/// The result of request `id`; notifications and anything unknown are skipped.
async fn answer(lines: &mut Lines<BufReader<ChildStdout>>, id: i64) -> Result<Value, Error> {
    while let Some(line) = lines.next_line().await? {
        let Ok(mut v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // A request of the server has an id of its own, and a method.
        if v["id"].as_i64() != Some(id) || v.get("method").is_some() {
            continue;
        }
        if let Some(e) = v.get("error") {
            return Err(failed(super::message_or(
                &e["message"],
                "the CLI refused to report usage",
            )));
        }
        return Ok(v["result"].take());
    }
    Err(failed(
        "the CLI ended without reporting usage (is it up to date?)",
    ))
}

struct Limit {
    percent: f64,
    minutes: Option<i64>,
    resets_at: Option<i64>,
}

const HOUR: i64 = 60;
const DAY: i64 = 24 * HOUR;

impl Limit {
    fn read(v: &Value) -> Option<Self> {
        Some(Self {
            percent: v["usedPercent"].as_f64()?.clamp(0.0, 100.0),
            minutes: v["windowDurationMins"].as_i64().filter(|m| *m > 0),
            resets_at: v["resetsAt"].as_i64(),
        })
    }

    fn is_session(&self) -> bool {
        self.minutes
            .is_some_and(|m| (4 * HOUR..=6 * HOUR).contains(&m))
    }

    fn is_week(&self) -> bool {
        self.minutes
            .is_some_and(|m| (6 * DAY..=8 * DAY).contains(&m))
    }

    /// "5-hour", "30-day".
    fn length(&self) -> Option<String> {
        self.minutes.map(|m| match m {
            m if m >= DAY => format!("{}-day", (m + DAY / 2) / DAY),
            m if m >= HOUR => format!("{}-hour", (m + HOUR / 2) / HOUR),
            m => format!("{m}-minute"),
        })
    }

    fn named(self, name: String) -> ModelWeek {
        ModelWeek {
            name,
            percent: self.percent,
            resets: None,
            resets_at: self.resets_at,
        }
    }
}

/// Reads the answer to `account/rateLimits/read`. Which windows there are depends on the plan,
/// so each is placed by its length, not by being `primary` or `secondary`.
fn parse(v: &Value) -> UsageReport {
    let main = &v["rateLimits"];
    let mut r = UsageReport {
        refused: v["ordinaryUsageAllowed"].as_bool() == Some(false)
            || main["rateLimitReachedType"].is_string(),
        ..Default::default()
    };
    for key in ["primary", "secondary"] {
        let Some(l) = Limit::read(&main[key]) else {
            continue;
        };
        if l.is_session() && r.session_percent.is_none() {
            (r.session_percent, r.session_resets_at) = (Some(l.percent), l.resets_at);
        } else if l.is_week() && r.week_percent.is_none() {
            (r.week_percent, r.week_resets_at) = (Some(l.percent), l.resets_at);
        } else {
            let name = l.length().unwrap_or_else(|| "Plan limit".into());
            r.model_weeks.push(l.named(name));
        }
    }
    // Limits of their own for some models; the main one is listed here again.
    let main_id = main["limitId"].as_str().unwrap_or("codex");
    for (id, bucket) in v["rateLimitsByLimitId"].as_object().into_iter().flatten() {
        if id == main_id {
            continue;
        }
        let name = bucket["limitName"].as_str().unwrap_or(id);
        for key in ["primary", "secondary"] {
            if let Some(l) = Limit::read(&bucket[key]) {
                let name = match l.length() {
                    Some(length) => format!("{name} ({length})"),
                    None => name.to_owned(),
                };
                r.model_weeks.push(l.named(name));
            }
        }
    }
    r
}

// The answers here follow the app-server's documentation and schema; they were not recorded
// from a signed-in CLI (see `reads_usage` in `tests/codex_live.rs`).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_windows_and_the_limits_of_some_models() {
        let r = parse(&json!({
            "rateLimits": {"limitId": "codex", "limitName": null,
                "primary": {"usedPercent": 25, "windowDurationMins": 300, "resetsAt": 1000},
                "secondary": {"usedPercent": 60, "windowDurationMins": 10080, "resetsAt": 2000},
                "rateLimitReachedType": null},
            "rateLimitsByLimitId": {
                "codex": {"limitId": "codex",
                    "primary": {"usedPercent": 25, "windowDurationMins": 300, "resetsAt": 1000}},
                "codex_other": {"limitId": "codex_other", "limitName": "Other",
                    "primary": {"usedPercent": 42, "windowDurationMins": 10080, "resetsAt": 3000},
                    "secondary": null}},
        }));
        assert_eq!(
            (r.session_percent, r.session_resets_at),
            (Some(25.0), Some(1000))
        );
        assert_eq!((r.week_percent, r.week_resets_at), (Some(60.0), Some(2000)));
        assert!(!r.refused);
        assert_eq!(r.model_weeks.len(), 1);
        assert_eq!(r.model_weeks[0].name, "Other (7-day)");
        assert_eq!(r.model_weeks[0].resets_at, Some(3000));
    }

    #[test]
    fn a_weekly_limit_alone_is_not_taken_for_the_session() {
        let r = parse(&json!({"rateLimits": {
            "primary": {"usedPercent": 100, "windowDurationMins": 10080, "resetsAt": 2000},
            "secondary": null, "rateLimitReachedType": "rate_limit_reached"}}));
        assert_eq!((r.session_percent, r.week_percent), (None, Some(100.0)));
        assert!(r.refused);
    }

    #[test]
    fn other_windows_are_named_by_their_length() {
        let r = parse(&json!({"rateLimits": {
            "primary": {"usedPercent": 7, "windowDurationMins": 43200, "resetsAt": null},
            "secondary": {"usedPercent": 9}}}));
        assert_eq!((r.session_percent, r.week_percent), (None, None));
        let names: Vec<_> = r.model_weeks.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["30-day", "Plan limit"]);
        assert!(!r.is_empty());
    }

    #[test]
    fn unknown_answers_give_nothing() {
        for v in [
            json!(null),
            json!({"rateLimits": null}),
            json!({"rateLimits": {"primary": 3}}),
        ] {
            assert!(parse(&v).is_empty());
        }
    }

    #[cfg(unix)]
    fn script(text: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", text]);
        cmd
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shakes_hands_first_and_skips_notifications() {
        let r = ask(script(
            r#"read a; case $a in *'"initialize"'*) echo '{"id":0,"result":{}}';; esac
            read b; case $b in *'"initialized"'*) echo '{"method":"account/updated","params":{}}';; esac
            read c; case $c in *rateLimits/read*) echo 'not json'
            echo '{"id":1,"result":{"rateLimits":{"primary":{"usedPercent":12,"windowDurationMins":300}}}}';; esac
            read d"#,
        ))
        .await
        .unwrap();
        assert_eq!(r.session_percent, Some(12.0));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn says_why_there_is_no_answer() {
        let refused = ask(script(
            r#"read a; echo '{"id":0,"result":{}}'; read b; read c
            echo '{"id":1,"error":{"code":-32600,"message":"chatgpt authentication required"}}'"#,
        ))
        .await;
        assert_eq!(
            refused.unwrap_err().to_string(),
            "chatgpt authentication required"
        );
        let ended = ask(script("read a; exit 1")).await;
        assert!(ended.unwrap_err().to_string().contains("up to date"));
    }
}
