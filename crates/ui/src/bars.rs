//! Which buttons the left bar has and in what order, and what the status bar shows. Without
//! views; `workbench/bars_view.rs` draws the choices.

pub struct Item {
    pub id: &'static str,
    pub title: &'static str,
    /// 0 is the top of the left bar, 1 the bottom. Items only move within their own part.
    part: u8,
    /// Can be hidden. Settings cannot: it is where hidden things are brought back.
    pub optional: bool,
}

const fn item(id: &'static str, title: &'static str, part: u8) -> Item {
    Item {
        id,
        title,
        part,
        optional: true,
    }
}

pub static RAIL: &[Item] = &[
    item("files", "Explorer", 0),
    item("search", "Search", 0),
    item("git", "Source Control", 0),
    item("chats", "Chats", 0),
    item("attempts", "Attempts", 0),
    item("assistant", "Assistant on your screen", 0),
    item("hosts", "Remote hosts", 1),
    item("skills", "Skills", 1),
    item("extensions", "Extensions", 1),
    Item {
        id: "settings",
        title: "Settings",
        part: 1,
        optional: false,
    },
    item("accounts", "Accounts", 1),
];

/// What the status bar can go without. Things that need attention (an update, an odd
/// encoding) always show, and so does what has a setting of its own (Git blame).
pub static STATUS: &[Item] = &[
    item("accounts", "Accounts that are ready", 0),
    item("usage", "Limits of the chosen account", 0),
    item("git", "Git branch and changes", 0),
    item("problems", "Errors and warnings", 0),
    item("lsp", "Language server", 0),
    item("indent", "Indentation", 0),
    item("file", "Name of the file", 0),
];

/// A bar as the user set it up: every item once, and whether it shows.
#[derive(Clone)]
pub struct Bar {
    items: Vec<(&'static Item, bool)>,
}

impl Bar {
    /// Reads `files,-search,...` (`-` is hidden). Unknown names are skipped; items that are
    /// not in it, for example because they are newer, come last in their part.
    pub fn parse(all: &'static [Item], saved: &str) -> Self {
        let mut items: Vec<(&'static Item, bool)> = Vec::new();
        for word in saved.split(',').map(str::trim) {
            let (id, on) = match word.strip_prefix('-') {
                Some(id) => (id, false),
                None => (word, true),
            };
            if let Some(it) = all.iter().find(|i| i.id == id) {
                if !items.iter().any(|(i, _)| i.id == id) {
                    items.push((it, on || !it.optional));
                }
            }
        }
        for it in all {
            if !items.iter().any(|(i, _)| i.id == it.id) {
                items.push((it, true));
            }
        }
        items.sort_by_key(|(i, _)| i.part);
        Self { items }
    }

    pub fn to_value(&self) -> String {
        let words: Vec<String> = self
            .items
            .iter()
            .map(|(i, on)| format!("{}{}", if *on { "" } else { "-" }, i.id))
            .collect();
        words.join(",")
    }

    pub fn items(&self) -> &[(&'static Item, bool)] {
        &self.items
    }

    pub fn shows(&self, id: &str) -> bool {
        self.items.iter().any(|(i, on)| i.id == id && *on)
    }

    /// The ids that show in the top or bottom part, in order.
    pub fn shown(&self, part: u8) -> Vec<&'static str> {
        let shown = self.items.iter().filter(|(i, on)| i.part == part && *on);
        shown.map(|(i, _)| i.id).collect()
    }

    pub fn toggle(&mut self, id: &str) {
        if let Some((_, on)) = self
            .items
            .iter_mut()
            .find(|(i, _)| i.id == id && i.optional)
        {
            *on = !*on;
        }
    }

    pub fn can_move(&self, id: &str, by: isize) -> bool {
        self.neighbour(id, by).is_some()
    }

    /// Changes places with the item before (-1) or after (1) it.
    pub fn move_by(&mut self, id: &str, by: isize) {
        if let Some((a, b)) = self.neighbour(id, by) {
            self.items.swap(a, b);
        }
    }

    fn neighbour(&self, id: &str, by: isize) -> Option<(usize, usize)> {
        let at = self.items.iter().position(|(i, _)| i.id == id)?;
        let to = at.checked_add_signed(by)?;
        (self.items.get(to)?.0.part == self.items[at].0.part).then_some((at, to))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_saved_shows_everything_in_its_usual_order() {
        let bar = Bar::parse(RAIL, "");
        assert_eq!(bar.items().len(), RAIL.len());
        assert_eq!(bar.shown(0)[0], "files");
        assert_eq!(bar.shown(1).last(), Some(&"accounts"));
    }

    #[test]
    fn order_and_hidden_items_survive_saving() {
        let mut bar = Bar::parse(RAIL, "");
        bar.move_by("chats", -1);
        bar.toggle("search");
        let bar = Bar::parse(RAIL, &bar.to_value());
        assert_eq!(
            bar.shown(0),
            ["files", "chats", "git", "attempts", "assistant"]
        );
        assert!(!bar.shows("search"));
    }

    #[test]
    fn settings_stays_whatever_is_saved() {
        let mut bar = Bar::parse(RAIL, "-settings,nonsense,files,files");
        assert!(bar.shows("settings"));
        bar.toggle("settings");
        assert!(bar.shows("settings"));
        assert_eq!(bar.items().len(), RAIL.len());
    }

    #[test]
    fn items_stay_in_their_own_part() {
        let mut bar = Bar::parse(RAIL, "");
        assert!(!bar.can_move("files", -1));
        assert!(!bar.can_move("assistant", 1));
        assert!(!bar.can_move("hosts", -1));
        assert!(!bar.can_move("accounts", 1));
        let before = bar.to_value();
        bar.move_by("assistant", 1);
        assert_eq!(bar.to_value(), before);
    }
}
