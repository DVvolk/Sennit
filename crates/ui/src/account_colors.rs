//! A color per account, chosen by the user, so it is clear at a glance which one is in use. Saved
//! as names, which the theme turns into colors, so they can be read in dark and light ones.
use gpui_kit::component::Theme;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;

/// The settings key the colors are saved under, as JSON: account id to name.
const SETTING: &str = "account_colors";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccountColor {
    Red,
    Yellow,
    Green,
    Cyan,
    Blue,
    Purple,
}
use AccountColor::*;

impl AccountColor {
    pub const ALL: [AccountColor; 6] = [Red, Yellow, Green, Cyan, Blue, Purple];

    pub fn label(self) -> &'static str {
        match self {
            Red => "Red",
            Yellow => "Yellow",
            Green => "Green",
            Cyan => "Cyan",
            Blue => "Blue",
            Purple => "Purple",
        }
    }

    fn saved(self) -> String {
        self.label().to_lowercase()
    }

    fn from_saved(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.saved() == name)
    }

    pub fn of(self, theme: &Theme) -> Hsla {
        match self {
            Red => theme.red,
            Yellow => theme.yellow,
            Green => theme.green,
            Cyan => theme.cyan,
            Blue => theme.blue,
            Purple => theme.magenta,
        }
    }
}

/// The accounts that have a color.
#[derive(Debug, Clone, Default, PartialEq, Hash)]
pub struct AccountColors(BTreeMap<i64, AccountColor>);

impl AccountColors {
    pub fn load(db: &store::Db) -> Self {
        let json = db.get_setting(SETTING).ok().flatten().unwrap_or_default();
        Self::from_json(&json)
    }

    /// Anything that cannot be read is left out.
    fn from_json(json: &str) -> Self {
        let saved: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(json).unwrap_or_default();
        Self(
            saved
                .iter()
                .filter_map(|(id, name)| {
                    Some((id.parse().ok()?, AccountColor::from_saved(name.as_str()?)?))
                })
                .collect(),
        )
    }

    fn to_json(&self) -> String {
        let saved: BTreeMap<String, String> = self
            .0
            .iter()
            .map(|(id, c)| (id.to_string(), c.saved()))
            .collect();
        serde_json::to_string(&saved).unwrap_or_default()
    }

    /// Changes and saves one account's color; `None` takes it away.
    pub fn set(&mut self, db: &store::Db, account: i64, color: Option<AccountColor>) {
        // Another window may have saved one meanwhile.
        *self = Self::load(db);
        match color {
            Some(c) => self.0.insert(account, c),
            None => self.0.remove(&account),
        };
        let _ = db.set_setting(SETTING, &self.to_json());
    }

    pub fn get(&self, account: i64) -> Option<AccountColor> {
        self.0.get(&account).copied()
    }
}

/// The circle with an account's first letter.
pub fn avatar(name: &str, color: Hsla, size: Pixels) -> Div {
    let initial = name.chars().next().map(|c| c.to_uppercase().to_string());
    div()
        .flex_none()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(color.opacity(0.18))
        .when(size < px(30.), |d| d.text_xs())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(initial.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn colors_survive_a_restart_and_leave_with_the_account() {
        let db = store::Db::open_in_memory().unwrap();
        let mut colors = AccountColors::load(&db);
        assert!(colors.0.is_empty());
        for (id, c) in (1..).zip(AccountColor::ALL) {
            colors.set(&db, id, Some(c));
        }
        colors.set(&db, 2, None);
        let again = AccountColors::load(&db);
        assert_eq!(again, colors);
        assert_eq!(again.get(1), Some(Red));
        assert_eq!(again.get(2), None);
        assert_eq!(again.get(6), Some(Purple));
    }

    #[core::prelude::v1::test]
    fn two_windows_do_not_undo_each_other() {
        let db = store::Db::open_in_memory().unwrap();
        let (mut one, mut two) = (AccountColors::load(&db), AccountColors::load(&db));
        one.set(&db, 1, Some(Green));
        two.set(&db, 2, Some(Blue));
        assert_eq!(AccountColors::load(&db).get(1), Some(Green));
    }

    #[core::prelude::v1::test]
    fn what_cannot_be_read_is_left_out() {
        let c = AccountColors::from_json(r#"{"1":"red","2":"plaid","x":"blue","3":7}"#);
        assert_eq!(c.0.len(), 1);
        assert_eq!(c.get(1), Some(Red));
        assert!(AccountColors::from_json("nope").0.is_empty());
    }
}
