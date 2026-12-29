//! What a chat may do to the project: only answer, work out a plan, or change things.

/// The mode a turn runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Mode {
    /// Reads and answers.
    Ask,
    /// Reads and writes a plan, for the user to change and have carried out.
    Plan,
    /// Does what the user's permission settings allow.
    #[default]
    Edit,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Ask, Mode::Plan, Mode::Edit];

    /// The name it is stored under.
    pub fn id(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::Plan => "plan",
            Mode::Edit => "edit",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    /// Whether the turn may only read.
    pub fn only_reads(self) -> bool {
        self != Mode::Edit
    }

    /// What the agent is told about it. Empty for `Edit`.
    pub fn guidance(self) -> &'static str {
        match self {
            Mode::Ask => ASK,
            Mode::Plan => PLAN,
            Mode::Edit => "",
        }
    }

    /// `prompt` with the guidance in front, for CLIs without a system prompt of their own. It
    /// stays in their session, so it says that it is about one message.
    pub(crate) fn tell(self, prompt: &str) -> String {
        match self.guidance() {
            "" => prompt.to_owned(),
            guidance => {
                format!("Note from the app, about this message only: {guidance}\n\n{prompt}")
            }
        }
    }
}

const ASK: &str = "The user has set this chat to Ask mode: answer, explain and look things up. \
    Change nothing: file edits are switched off, and a command may only read. If something \
    should be changed, describe the change and say that the user can switch the chat to Edit mode.";

const PLAN: &str = "The user has set this chat to Plan mode: find out what is needed and write \
    a plan. Change nothing yet: file edits are switched off, and a command may only read. If \
    only the user can decide something the plan depends on, ask that first and leave the plan \
    out. Otherwise end your reply with the plan under a heading that is exactly `## Plan`, in \
    that spelling whatever language you write in: short numbered steps that name the files and \
    say how to check the result, and nothing after it. The user reads it, may change it, and \
    then has it carried out.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_are_found_by_their_id() {
        for m in Mode::ALL {
            assert_eq!(Mode::from_id(m.id()), Some(m));
        }
        assert_eq!(Mode::from_id("bypass"), None);
        assert!(!Mode::default().only_reads() && Mode::Plan.only_reads());
    }

    #[test]
    fn only_reading_modes_add_to_the_prompt() {
        assert_eq!(Mode::Edit.tell("hi"), "hi");
        let ask = Mode::Ask.tell("hi");
        assert!(ask.contains("Ask mode") && ask.ends_with("\n\nhi"));
    }
}
