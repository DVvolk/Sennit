//! Routes per-account actions to the right CLI adapter.
use agents::claude::{self, ClaudeBackend};
use agents::codex::{self, CodexBackend};
use agents::cursor::{self, CursorBackend};
use agents::{AgentBackend, Run, RunRequest, UsageReport};
use std::path::Path;
use store::Provider;

/// Runs the provider's browser login, then reports whether the account is signed in.
pub async fn login(provider: Provider, dir: &Path) -> Result<bool, String> {
    match provider {
        Provider::Claude => {
            claude::login(dir).await.map_err(|e| e.to_string())?;
            claude::is_logged_in(dir).await.map_err(|e| e.to_string())
        }
        Provider::Cursor => {
            cursor::login(dir).await.map_err(|e| e.to_string())?;
            cursor::is_logged_in(dir).await.map_err(|e| e.to_string())
        }
        Provider::Codex => {
            codex::login(dir).await.map_err(|e| e.to_string())?;
            codex::is_logged_in(dir).await.map_err(|e| e.to_string())
        }
    }
}

/// Whether the account is currently signed in; any failure counts as signed out.
pub async fn is_logged_in(provider: Provider, dir: &Path) -> bool {
    match provider {
        Provider::Claude => claude::is_logged_in(dir).await.unwrap_or(false),
        Provider::Cursor => cursor::is_logged_in(dir).await.unwrap_or(false),
        Provider::Codex => codex::is_logged_in(dir).await.unwrap_or(false),
    }
}

/// Whether the provider's CLI can say how much of the plan's limits is used.
pub fn reports_usage(provider: Provider) -> bool {
    provider != Provider::Cursor
}

/// Asks the account's CLI for its current limits; uses no tokens.
pub async fn fetch_usage(provider: Provider, dir: &Path) -> Result<UsageReport, String> {
    match provider {
        Provider::Claude => claude::fetch_usage(dir).await.map_err(|e| e.to_string()),
        Provider::Codex => codex::fetch_usage(dir).await.map_err(|e| e.to_string()),
        Provider::Cursor => Err("its CLI does not report limits".into()),
    }
}

/// Starts a turn. Must be called inside the tokio runtime (`bridge::enter`).
pub fn start(provider: Provider, req: RunRequest) -> std::io::Result<Run> {
    match provider {
        Provider::Claude => ClaudeBackend.start(req),
        Provider::Cursor => CursorBackend.start(req),
        Provider::Codex => CodexBackend.start(req),
    }
}

/// Cursor keeps its login machine-wide (system keyring), so only one account can exist.
/// Codex keys its login by `CODEX_HOME`, so it can have several, like Claude.
pub fn single_account_only(provider: Provider) -> bool {
    provider == Provider::Cursor
}
