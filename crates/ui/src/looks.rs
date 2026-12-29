//! Saved looks: everything about how the app looks, under a name, and the files to share one.
//! Without views; `workbench/looks_view.rs` draws and applies them.
use crate::colors::{self, Colors};
use base64::prelude::{Engine as _, BASE64_STANDARD};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The settings that belong to a look.
pub const SETTINGS: &[&str] = &[
    "follow_system",
    "ui_font_size",
    "ui_font",
    "code_font",
    "corners",
    "density",
    "file_icon_colors",
    "rail_names",
    "rail_size",
    "line_height",
    "ligatures",
    "terminal_line_height",
    "chat_style",
    "chat_width",
];

/// What marks a file as a look, and the version of its format.
const MARK: &str = "sennit_look";
const NAME_CHARS: usize = 40;
/// Biggest file that is read: a picture of 40 MB takes a third more as text.
pub const FILE_BYTES: u64 = 60 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct SavedLook {
    pub name: String,
    /// The theme, and the two for when the app follows the system.
    pub theme: String,
    pub theme_light: String,
    pub theme_dark: String,
    pub code: String,
    pub colors: Colors,
    pub settings: BTreeMap<String, String>,
    /// Where the background picture is.
    pub picture: Option<String>,
    pub strength: i64,
    pub moves: bool,
}

/// A name without line breaks and not too long; empty when there is nothing in it.
pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    name.trim()
        .chars()
        .take(NAME_CHARS)
        .collect::<String>()
        .trim()
        .into()
}

/// `name`, or `name 2` and so on when there is one already.
pub fn free_name(looks: &[SavedLook], name: &str) -> String {
    let taken = |n: &str| looks.iter().any(|l| l.name == n);
    if !taken(name) {
        return name.into();
    }
    let mut i = 2;
    while taken(&format!("{name} {i}")) {
        i += 1;
    }
    format!("{name} {i}")
}

/// A file name for a look, on any system.
pub fn file_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let safe = safe.trim_matches('-');
    let safe = if safe.is_empty() { "look" } else { safe };
    format!("{safe}.sennit-look.json")
}

impl SavedLook {
    fn to_value(&self) -> Value {
        json!({
            MARK: 1,
            "name": self.name,
            "theme": self.theme,
            "theme_light": self.theme_light,
            "theme_dark": self.theme_dark,
            "code_theme": self.code,
            "colors": self.colors,
            "settings": self.settings,
            "strength": self.strength,
            "moves": self.moves,
        })
    }

    /// Reads what `to_value` wrote. Anything unknown or unreadable is left out, because the
    /// file may come from somebody else or from a newer version.
    fn from_value(v: &Value) -> Option<Self> {
        v.get(MARK)?.as_i64()?;
        let text = |key: &str| {
            let s = v[key].as_str().unwrap_or_default();
            s.chars().take(200).collect::<String>()
        };
        // Empty is a theme too, so a missing one needs an answer of its own.
        let mode = |key: &str, light: bool| match v[key].is_string() {
            true => text(key),
            false => crate::themes::default_for(light, &text("theme")),
        };
        let name = clean_name(v["name"].as_str().unwrap_or_default());
        let settings = v["settings"].as_object().into_iter().flatten();
        Some(Self {
            name: if name.is_empty() { "Look".into() } else { name },
            theme: text("theme"),
            theme_light: mode("theme_light", true),
            theme_dark: mode("theme_dark", false),
            code: text("code_theme"),
            colors: colors::load(&v["colors"].to_string()),
            settings: settings
                .filter(|(k, _)| SETTINGS.contains(&k.as_str()))
                .filter_map(|(k, v)| {
                    let def = crate::settings::def(k)?;
                    let v: String = v.as_str()?.chars().take(200).collect();
                    Some((k.clone(), crate::settings::normalize(def, &v)))
                })
                .collect(),
            picture: None,
            strength: v["strength"].as_i64().unwrap_or(30).clamp(5, 100),
            moves: v["moves"].as_bool().unwrap_or(true),
        })
    }

    /// The file to share, with the picture in it.
    pub fn to_file(&self, picture: Option<&[u8]>) -> String {
        let mut v = self.to_value();
        if let Some(bytes) = picture {
            v["picture"] = json!(BASE64_STANDARD.encode(bytes));
        }
        serde_json::to_string_pretty(&v).unwrap_or_default()
    }

    /// Reads a shared file: the look, and the contents of its picture.
    pub fn from_file(text: &str) -> Result<(Self, Option<Vec<u8>>), String> {
        let v: Value = serde_json::from_str(text).map_err(|_| "This is not a saved look.")?;
        let look = Self::from_value(&v).ok_or("This is not a saved look.")?;
        let picture = match v["picture"].as_str() {
            Some(data) => Some(
                BASE64_STANDARD
                    .decode(data)
                    .map_err(|_| "The picture in the file is damaged.")?,
            ),
            None => None,
        };
        Ok((look, picture))
    }
}

/// The user's looks, as they are kept in the database.
pub fn load(saved: &str) -> Vec<SavedLook> {
    let list: Vec<Value> = serde_json::from_str(saved).unwrap_or_default();
    list.iter()
        .filter_map(|v| {
            Some(SavedLook {
                picture: v["picture_path"].as_str().map(str::to_owned),
                ..SavedLook::from_value(v)?
            })
        })
        .collect()
}

pub fn save(looks: &[SavedLook]) -> String {
    let list = looks.iter().map(|l| {
        let mut v = l.to_value();
        if let Some(p) = &l.picture {
            v["picture_path"] = json!(p);
        }
        v
    });
    Value::Array(list.collect()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look() -> SavedLook {
        SavedLook {
            name: "Evening".into(),
            theme: "preset:plum".into(),
            theme_light: "preset:sand".into(),
            theme_dark: String::new(),
            code: "x".into(),
            colors: [("accent".to_string(), "#ff8800".to_string())].into(),
            settings: [("ui_font_size".to_string(), "16".to_string())].into(),
            picture: Some("/pictures/a.png".into()),
            strength: 45,
            moves: false,
        }
    }

    #[test]
    fn looks_survive_the_database() {
        let all = vec![
            look(),
            SavedLook {
                picture: None,
                ..look()
            },
        ];
        assert_eq!(load(&save(&all)), all);
        assert!(load("").is_empty());
        assert!(load("{}").is_empty());
    }

    #[test]
    fn a_file_holds_the_picture_but_not_where_it_was() {
        let text = look().to_file(Some(b"pixels"));
        assert!(!text.contains("/pictures"));
        let (back, picture) = SavedLook::from_file(&text).unwrap();
        assert_eq!(picture.as_deref(), Some(&b"pixels"[..]));
        assert_eq!(
            back,
            SavedLook {
                picture: None,
                ..look()
            }
        );
    }

    #[test]
    fn a_strange_file_changes_nothing_it_should_not() {
        assert!(SavedLook::from_file("nope").is_err());
        assert!(SavedLook::from_file("{\"name\":\"x\"}").is_err());
        let (l, _) = SavedLook::from_file(
            r##"{"sennit_look":9,"name":"  a\nb ","strength":900,"picture_path":"/etc/x",
                "colors":{"accent":"12px","window":"#101010","made_up":"#ffffff"},
                "settings":{"terminal_shell":"/bin/evil","allow_edits":"on","ui_font_size":"900"}}"##,
        )
        .unwrap();
        assert_eq!((l.name.as_str(), l.strength), ("ab", 100));
        assert_eq!(l.picture, None);
        assert_eq!(l.theme_light, "preset:light");
        assert_eq!(l.theme_dark, "");
        assert_eq!(l.colors.keys().collect::<Vec<_>>(), ["window"]);
        assert_eq!(l.settings, [("ui_font_size".into(), "20".into())].into());
        assert!(SavedLook::from_file(r#"{"sennit_look":1,"picture":"%%"}"#).is_err());
    }

    #[test]
    fn every_setting_of_a_look_exists() {
        for key in SETTINGS {
            assert!(crate::settings::def(key).is_some(), "{key}");
        }
    }

    #[test]
    fn names_are_tidy_and_never_taken_twice() {
        assert_eq!(clean_name("  \n "), "");
        assert_eq!(clean_name(&"é".repeat(90)).chars().count(), NAME_CHARS);
        let mut all = vec![look()];
        assert_eq!(free_name(&all, "Day"), "Day");
        assert_eq!(free_name(&all, "Evening"), "Evening 2");
        all.push(SavedLook {
            name: "Evening 2".into(),
            ..look()
        });
        assert_eq!(free_name(&all, "Evening"), "Evening 3");
        assert_eq!(file_name("My look: 1/2"), "My-look--1-2.sennit-look.json");
        assert_eq!(file_name("../"), "look.sennit-look.json");
    }
}
