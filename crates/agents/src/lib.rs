//! Provider adapters that drive the official CLIs. No UI code here.
mod backend;
pub mod claude;
pub mod codex;
pub mod cursor;
mod event;
mod exe;
pub mod images;
pub mod mcp;
pub mod models;
mod open_pane;
pub mod options;
mod permissions;
pub mod pilot;
mod process;
pub mod transcript;
mod usage;

pub use backend::{AgentBackend, Run, RunInput};
pub use event::{AgentEvent, FileChange, Hunk, RunRequest, Usage};
pub use exe::{find_program, program, quiet, quiet_std};
pub use open_pane::{NewPane, PaneCall, PaneProgram, PaneWish, SERVER as PANES_SERVER};
pub use permissions::{
    free_tools, is_removal, is_removal_rule, only_reads, removal_rules, removal_rules_except,
    Answer, Choice, ChoiceOption, Denial, Question, ASKING_GUIDANCE, DENIAL_GUIDANCE,
};
pub use process::end_all;
pub use usage::{ModelWeek, UsageReport};
