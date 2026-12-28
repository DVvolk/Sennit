//! The user's list of pane programs. The app stores it as text; nothing is read or written here.
use crate::manifest::{check_name, ManifestError};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where a program comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A folder with a `pane.toml`, which names the command.
    Folder(PathBuf),
    /// A command the user typed: the program and its arguments.
    Command(Vec<String>),
}

/// A program in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub name: String,
    pub title: String,
    pub source: Source,
    pub on: bool,
    /// The command the user agreed to, as it was shown.
    #[serde(default)]
    pub approved: Option<Vec<String>>,
}

impl Saved {
    /// Whether this command may run without asking. `command` is what would run now: for a
    /// folder, what [`crate::Manifest::command`] gives.
    pub fn is_approved(&self, command: &[String]) -> bool {
        self.approved.as_deref() == Some(command)
    }
}

/// Adds a program at the end of the list.
pub fn add(list: &mut Vec<Saved>, new: Saved) -> Result<(), ManifestError> {
    check_name(&new.name)?;
    // Their data folders would be the same on Windows and macOS.
    if list.iter().any(|s| s.name.eq_ignore_ascii_case(&new.name)) {
        return Err(ManifestError::NameTaken(new.name));
    }
    list.push(new);
    Ok(())
}

pub fn from_json(text: &str) -> Result<Vec<Saved>, serde_json::Error> {
    serde_json::from_str(text)
}

/// Fails for a folder whose name is not Unicode.
pub fn to_json(list: &[Saved]) -> Result<String, serde_json::Error> {
    serde_json::to_string(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str, source: Source) -> Saved {
        Saved {
            name: name.into(),
            title: "ML tutor".into(),
            source,
            on: true,
            approved: None,
        }
    }

    #[test]
    fn the_list_survives_being_stored() {
        let mut list = vec![];
        let mut tutor = saved("tutor", Source::Folder("panes/tutor".into()));
        tutor.approved = Some(vec!["tutor".into()]);
        add(&mut list, tutor).unwrap();
        add(
            &mut list,
            saved("map", Source::Command(vec!["python".into(), "a b".into()])),
        )
        .unwrap();
        let text = to_json(&list).unwrap();
        assert!(
            text.contains(r#""source":{"folder":"panes/tutor"}"#),
            "{text}"
        );
        assert_eq!(from_json(&text).unwrap(), list);
    }

    #[test]
    fn a_changed_command_is_noticed() {
        let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let mut s = saved("tutor", Source::Folder("tutor".into()));
        assert!(!s.is_approved(&[]));
        assert!(!s.is_approved(&words("python tutor.py")));
        s.approved = Some(words("python tutor.py"));
        assert!(s.is_approved(&words("python tutor.py")));
        assert!(!s.is_approved(&words("python tutor.py --all")));
        assert!(!s.is_approved(&["python tutor.py".into()]));
    }

    #[test]
    fn names_are_used_once() {
        let new = |name| saved(name, Source::Command(vec!["a".into()]));
        let mut list = vec![new("tutor")];
        assert_eq!(
            add(&mut list, new("Tutor")),
            Err(ManifestError::NameTaken("Tutor".into()))
        );
        assert!(add(&mut list, new("a__b")).is_err());
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn broken_text_is_an_error() {
        for bad in ["", "{}", "[1]", r#"[{"name":"a"}]"#, "[["] {
            assert!(from_json(bad).is_err(), "{bad}");
        }
        assert_eq!(from_json("[]").unwrap(), vec![]);
    }
}
