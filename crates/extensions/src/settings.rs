//! Settings an extension declares in its manifest, and which stored values count as valid.
//! Values are kept and passed on as text: `true`/`false`, a whole number, the text itself,
//! or the value of the chosen option.
use crate::manifest::{plain_text, text_ok};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_SETTINGS: usize = 30;
const MAX_OPTIONS: usize = 20;
/// Longest text value, in characters.
pub const MAX_SETTING_TEXT: usize = 1000;
/// Numbers stay far away from the limits of `i64`, so a step can never overflow.
const MAX_NUMBER: i64 = 1_000_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingType {
    /// A switch.
    Boolean,
    /// One line of text.
    Text,
    /// A whole number.
    Number,
    /// One of the listed options.
    Choice,
}

/// The default as written in the manifest; its form must match the setting's type.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    untagged,
    expecting = "a setting's default must be true, false, a whole number or text"
)]
pub enum SettingDefault {
    Bool(bool),
    Number(i64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SettingOption {
    /// What the extension's code gets.
    pub value: String,
    /// What the user sees.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SettingContribution {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: SettingType,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub default: SettingDefault,
    /// The options of a `choice`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SettingOption>,
    /// Limits of a `number`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
}

impl SettingContribution {
    /// The default in its stored form.
    pub fn default_value(&self) -> String {
        match &self.default {
            SettingDefault::Bool(b) => b.to_string(),
            SettingDefault::Number(n) => n.to_string(),
            SettingDefault::Text(t) => t.clone(),
        }
    }

    /// The smallest and largest number allowed.
    pub fn range(&self) -> (i64, i64) {
        (
            self.min.unwrap_or(-MAX_NUMBER),
            self.max.unwrap_or(MAX_NUMBER),
        )
    }

    /// Whether `raw` is a valid stored value for this setting.
    pub fn accepts(&self, raw: &str) -> bool {
        match self.kind {
            SettingType::Boolean => matches!(raw, "true" | "false"),
            SettingType::Text => {
                raw.chars().count() <= MAX_SETTING_TEXT && !raw.chars().any(char::is_control)
            }
            SettingType::Number => {
                let (min, max) = self.range();
                raw.parse::<i64>()
                    .is_ok_and(|n| n >= min && n <= max && n.to_string() == raw)
            }
            SettingType::Choice => self.options.iter().any(|o| o.value == raw),
        }
    }

    /// The value in effect: the stored one if it is (still) valid, else the default.
    pub fn resolve(&self, stored: Option<&str>) -> String {
        stored
            .filter(|s| self.accepts(s))
            .map(str::to_string)
            .unwrap_or_else(|| self.default_value())
    }

    fn check(&self, e: &mut Vec<String>) {
        let key = &self.key;
        if !valid_key(key) {
            e.push(format!(
                "setting key “{key}” must be 1 to 40 lowercase letters, digits, hyphens or underscores, starting with a letter"
            ));
        }
        if !text_ok(&self.title, 1, 80) || !plain_text(&self.title) {
            e.push(format!(
                "setting “{key}” needs a title of 1 to 80 plain characters"
            ));
        }
        if self.description.chars().count() > 300 || !plain_text(&self.description) {
            e.push(format!(
                "setting “{key}”: the description must be at most 300 plain characters on one line"
            ));
        }
        if self.kind != SettingType::Choice && !self.options.is_empty() {
            e.push(format!("setting “{key}”: only a choice has options"));
        }
        if self.kind != SettingType::Number && (self.min.is_some() || self.max.is_some()) {
            e.push(format!("setting “{key}”: only a number has min and max"));
        }
        if self.kind == SettingType::Number {
            let (min, max) = self.range();
            if min > max || min < -MAX_NUMBER || max > MAX_NUMBER {
                e.push(format!(
                    "setting “{key}”: min and max are not a valid range"
                ));
            }
        }
        if self.kind == SettingType::Choice {
            if self.options.len() < 2 || self.options.len() > MAX_OPTIONS {
                e.push(format!(
                    "setting “{key}”: a choice needs 2 to {MAX_OPTIONS} options"
                ));
            }
            let mut seen = std::collections::HashSet::new();
            for o in &self.options {
                if !text_ok(&o.value, 1, 60) || !plain_text(&o.value) || !seen.insert(&o.value) {
                    e.push(format!(
                        "setting “{key}”: every option needs its own value of 1 to 60 plain characters"
                    ));
                }
                if !text_ok(&o.label, 1, 60) || !plain_text(&o.label) {
                    e.push(format!(
                        "setting “{key}”: every option needs a label of 1 to 60 plain characters"
                    ));
                }
            }
        }
        let right_form = matches!(
            (self.kind, &self.default),
            (SettingType::Boolean, SettingDefault::Bool(_))
                | (SettingType::Number, SettingDefault::Number(_))
                | (
                    SettingType::Text | SettingType::Choice,
                    SettingDefault::Text(_)
                )
        );
        let default = self.default_value();
        if !right_form || !self.accepts(&default) || !plain_text(&default) {
            e.push(format!(
                "setting “{key}”: the default is not a valid value for this setting"
            ));
        }
    }
}

/// The values in effect for all of an extension's settings. Stored values that no longer fit
/// and keys that are not declared (any more) are left out.
pub fn resolve_settings(
    declared: &[SettingContribution],
    stored: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    declared
        .iter()
        .map(|s| {
            let v = s.resolve(stored.get(&s.key).map(String::as_str));
            (s.key.clone(), v)
        })
        .collect()
}

/// Everything wrong with the declared settings.
pub(crate) fn validate(settings: &[SettingContribution]) -> Vec<String> {
    let mut e = Vec::new();
    if settings.len() > MAX_SETTINGS {
        e.push(format!("too many settings (max {MAX_SETTINGS})"));
        return e;
    }
    let mut seen = std::collections::HashSet::new();
    for s in settings {
        s.check(&mut e);
        if !seen.insert(&s.key) {
            e.push(format!("setting key “{}” is used twice", s.key));
        }
    }
    e
}

fn valid_key(k: &str) -> bool {
    k.len() <= 40
        && k.starts_with(|c: char| c.is_ascii_lowercase())
        && k.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<SettingContribution, String> {
        #[derive(Deserialize)]
        struct T {
            s: SettingContribution,
        }
        let s = toml::from_str::<T>(&format!("s = {line}"))
            .map_err(|e| e.to_string())?
            .s;
        let problems = validate(std::slice::from_ref(&s));
        if problems.is_empty() {
            Ok(s)
        } else {
            Err(problems.join("; "))
        }
    }

    #[test]
    fn each_type_parses_and_falls_back_to_its_default() {
        let b = parse(r#"{ key = "loud", type = "boolean", title = "Loud", default = true }"#);
        let b = b.unwrap();
        assert_eq!(b.resolve(None), "true");
        assert_eq!(b.resolve(Some("false")), "false");
        assert_eq!(b.resolve(Some("maybe")), "true");

        let n = parse(
            r#"{ key = "times", type = "number", title = "Times", default = 2, min = 1, max = 5 }"#,
        )
        .unwrap();
        assert_eq!(n.resolve(Some("5")), "5");
        for bad in ["0", "6", "x", "", "2.5", "+3", "03", "99999999999999999999"] {
            assert_eq!(n.resolve(Some(bad)), "2", "{bad}");
        }

        let t = parse(r#"{ key = "name", type = "text", title = "Name", default = "" }"#).unwrap();
        assert_eq!(t.resolve(Some("Zoë 👋")), "Zoë 👋");
        assert_eq!(t.resolve(Some("two\nlines")), "");
        assert_eq!(t.resolve(Some(&"x".repeat(MAX_SETTING_TEXT + 1))), "");

        let c = parse(
            r#"{ key = "style", type = "choice", title = "Style", default = "a", options = [{ value = "a", label = "A" }, { value = "b", label = "B" }] }"#,
        )
        .unwrap();
        assert_eq!(c.resolve(Some("b")), "b");
        assert_eq!(c.resolve(Some("removed")), "a");
    }

    #[test]
    fn bad_declarations_are_refused() {
        for (line, why) in [
            (
                r#"{ key = "a", type = "color", title = "A", default = "x" }"#,
                "unknown variant",
            ),
            (
                r#"{ key = "a", type = "boolean", title = "A", default = true, secret = 1 }"#,
                "unknown field",
            ),
            (r#"{ key = "a", type = "boolean", title = "A" }"#, "default"),
            (
                r#"{ key = "a", type = "number", title = "A", default = 1.5 }"#,
                "whole number",
            ),
            (
                r#"{ key = "a", type = "boolean", title = "A", default = "true" }"#,
                "default",
            ),
            (
                r#"{ key = "a", type = "text", title = "A", default = "a\nb" }"#,
                "default",
            ),
            (
                r#"{ key = "a", type = "number", title = "A", default = 9, max = 5 }"#,
                "default",
            ),
            (
                r#"{ key = "a", type = "number", title = "A", default = 1, min = 5, max = 0 }"#,
                "range",
            ),
            (
                r#"{ key = "a", type = "number", title = "A", default = 1, max = 9223372036854775807 }"#,
                "range",
            ),
            (
                r#"{ key = "a", type = "text", title = "A", default = "", min = 1 }"#,
                "only a number",
            ),
            (
                r#"{ key = "a", type = "text", title = "A", default = "", options = [{ value = "a", label = "A" }] }"#,
                "only a choice",
            ),
            (
                r#"{ key = "a", type = "choice", title = "A", default = "a", options = [{ value = "a", label = "A" }] }"#,
                "2 to",
            ),
            (
                r#"{ key = "a", type = "choice", title = "A", default = "a", options = [{ value = "a", label = "A" }, { value = "a", label = "B" }] }"#,
                "own value",
            ),
            (
                r#"{ key = "a", type = "choice", title = "A", default = "c", options = [{ value = "a", label = "A" }, { value = "b", label = "B" }] }"#,
                "default",
            ),
            (
                r#"{ key = "A b", type = "boolean", title = "A", default = true }"#,
                "setting key",
            ),
            (
                r#"{ key = "", type = "boolean", title = "A", default = true }"#,
                "setting key",
            ),
            (
                r#"{ key = "a", type = "boolean", title = "", default = true }"#,
                "title",
            ),
            // Text that shows as something else than it is (right-to-left override).
            (
                r#"{ key = "a", type = "boolean", title = "a\u202Eb", default = true }"#,
                "title",
            ),
        ] {
            let e = parse(line).unwrap_err();
            assert!(e.contains(why), "{line}: {e}");
        }
        let long = format!(
            r#"{{ key = "a", type = "boolean", title = "A", description = "{}", default = true }}"#,
            "d".repeat(301)
        );
        assert!(parse(&long).unwrap_err().contains("300"));
    }

    #[test]
    fn count_and_duplicates_are_limited() {
        let one = parse(r#"{ key = "a", type = "boolean", title = "A", default = true }"#).unwrap();
        let twice = [one.clone(), one.clone()];
        assert!(validate(&twice)[0].contains("used twice"));
        let many = vec![one; MAX_SETTINGS + 1];
        assert!(validate(&many)[0].contains("too many"));
    }

    #[test]
    fn only_declared_keys_get_through() {
        let s = parse(r#"{ key = "a", type = "number", title = "A", default = 3 }"#).unwrap();
        let stored = BTreeMap::from([
            ("a".to_string(), "oops".to_string()),
            ("gone".to_string(), "1".to_string()),
        ]);
        let got = resolve_settings(&[s], &stored);
        assert_eq!(got, BTreeMap::from([("a".to_string(), "3".to_string())]));
    }
}
