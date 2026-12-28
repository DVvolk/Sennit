//! An account's plan limits as its own CLI reports them, the same for every provider.

/// The numbers the vendor shows for the account. Percentages are 0 to 100.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UsageReport {
    /// The current session (5-hour) window.
    pub session_percent: Option<f64>,
    /// The current week, all models.
    pub week_percent: Option<f64>,
    /// When each window resets, as the CLI prints it (a local-time sentence, not parsed).
    pub session_resets: Option<String>,
    pub week_resets: Option<String>,
    /// The same reset times as unix seconds, when known.
    pub session_resets_at: Option<i64>,
    pub week_resets_at: Option<i64>,
    /// The Claude CLI's lines about limit resets the account holds (used with `/limit-reset`), as
    /// printed, for example "/limit-reset · 2 resets · first expires Jan 5". Empty when the
    /// account has none or the CLI is too old to know them.
    pub limit_resets: Vec<String>,
    /// Limits besides those two, in the order reported: weekly ones that cover only some
    /// models, and for OpenAI also windows of another length. Empty on plans without them.
    pub model_weeks: Vec<ModelWeek>,
    /// The vendor said that it refuses requests now.
    pub refused: bool,
}

impl UsageReport {
    /// Whether no limit was reported at all.
    pub fn is_empty(&self) -> bool {
        self.session_percent.is_none() && self.week_percent.is_none() && self.model_weeks.is_empty()
    }
}

/// One further limit ("Current week (Sonnet only): 3% used").
#[derive(Debug, Clone, PartialEq)]
pub struct ModelWeek {
    /// What it covers, for example "Sonnet only".
    pub name: String,
    /// 0 to 100.
    pub percent: f64,
    /// When it resets, as printed and (when known) as unix seconds.
    pub resets: Option<String>,
    pub resets_at: Option<i64>,
}
