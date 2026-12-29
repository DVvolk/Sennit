//! Which buttons the left bar has and in what order, and what the status bar shows. Without
//! views; `workbench/bars_view.rs` draws the choices.

pub struct Item {
    pub id: &'static str,
    pub title: &'static str,
    /// A single word, for the left bar when it shows names.
    pub short: &'static str,
    /// Where it is until the user moves it: 0 is the top of the left bar, 1 the bottom.
    part: u8,
    /// Can be hidden. Settings cannot: it is where hidden things are brought back.
    pub optional: bool,
}

const fn item(id: &'static str, title: &'static str, short: &'static str, part: u8) -> Item {
    Item {
        id,
        title,
        short,
        part,
        optional: true,
    }
}

pub static RAIL: &[Item] = &[
    item("files", "Explorer", "Explorer", 0),
    item("search", "Search", "Search", 0),
    item("git", "Source Control", "Git", 0),
    item("chats", "Chats", "Chats", 0),
    item("attempts", "Attempts", "Attempts", 0),
    item("assistant", "Assistant on your screen", "Assistant", 0),
    item("hosts", "Remote hosts", "Hosts", 1),
    item("skills", "Skills", "Skills", 1),
    item("extensions", "Extensions", "Extensions", 1),
    Item {
        id: "settings",
        title: "Settings",
        short: "Settings",
        part: 1,
        optional: false,
    },
    item("accounts", "Accounts", "Accounts", 1),
];

/// What the status bar can go without. Things that need attention (an update, an odd
/// encoding) always show, and so does what has a setting of its own (Git blame).
pub static STATUS: &[Item] = &[
    item("accounts", "Accounts that are ready", "", 0),
    item("usage", "Limits of the chosen account", "", 0),
    item("git", "Git branch and changes", "", 0),
    item("problems", "Errors and warnings", "", 0),
    item("lsp", "Language server", "", 0),
    item("indent", "Indentation", "", 0),
    item("file", "Name of the file", "", 0),
];

/// Stands between the top and the bottom of the left bar in the saved text.
const SPLIT: &str = "|";

#[derive(Clone)]
pub struct Slot {
    pub item: &'static Item,
    pub on: bool,
    part: u8,
}

/// A bar as the user set it up: every item once, and whether it shows.
#[derive(Clone)]
pub struct Bar {
    /// The top part first.
    slots: Vec<Slot>,
    /// Whether it has a bottom part at all.
    split: bool,
}

impl Bar {
    /// Reads `files,-search,|,settings,...` (`-` is hidden, `|` starts the bottom part).
    /// Without a `|`, as saved up to 0.1.30, items are in their usual part. Unknown names are
    /// skipped; items that are not in it, for example because they are newer, come last in
    /// their usual part.
    pub fn parse(all: &'static [Item], saved: &str) -> Self {
        let words = || saved.split(',').map(str::trim);
        let placed = words().any(|w| w == SPLIT);
        let mut slots: Vec<Slot> = Vec::new();
        let mut part = 0;
        for word in words() {
            if word == SPLIT {
                part = 1;
                continue;
            }
            let (id, on) = match word.strip_prefix('-') {
                Some(id) => (id, false),
                None => (word, true),
            };
            if let Some(item) = all.iter().find(|i| i.id == id) {
                if !slots.iter().any(|s| s.item.id == id) {
                    slots.push(Slot {
                        item,
                        on: on || !item.optional,
                        part: if placed { part } else { item.part },
                    });
                }
            }
        }
        for item in all {
            if !slots.iter().any(|s| s.item.id == item.id) {
                slots.push(Slot {
                    item,
                    on: true,
                    part: item.part,
                });
            }
        }
        slots.sort_by_key(|s| s.part);
        Self {
            slots,
            split: all.iter().any(|i| i.part == 1),
        }
    }

    pub fn to_value(&self) -> String {
        let words = |part: u8| {
            let slots = self.slots.iter().filter(move |s| s.part == part);
            slots.map(|s| format!("{}{}", if s.on { "" } else { "-" }, s.item.id))
        };
        let split = self.split.then(|| SPLIT.to_string());
        let all: Vec<String> = words(0).chain(split).chain(words(1)).collect();
        all.join(",")
    }

    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }

    pub fn shows(&self, id: &str) -> bool {
        self.slots.iter().any(|s| s.item.id == id && s.on)
    }

    /// The items that show in the top or bottom part, in order.
    pub fn shown(&self, part: u8) -> Vec<&'static Item> {
        let shown = self.slots.iter().filter(|s| s.part == part && s.on);
        shown.map(|s| s.item).collect()
    }

    pub fn toggle(&mut self, id: &str) {
        let mut slots = self.slots.iter_mut();
        if let Some(s) = slots.find(|s| s.item.id == id && s.item.optional) {
            s.on = !s.on;
        }
    }

    pub fn at_bottom(&self, id: &str) -> bool {
        self.slots.iter().any(|s| s.item.id == id && s.part == 1)
    }

    pub fn can_move(&self, id: &str, by: isize) -> bool {
        self.step(id, by).is_some()
    }

    /// One place up (-1) or down (1). From the end of the top it goes to the start of the
    /// bottom, and back.
    pub fn move_by(&mut self, id: &str, by: isize) {
        match self.step(id, by) {
            Some(Step::Swap(a, b)) => self.slots.swap(a, b),
            Some(Step::Cross(at, part)) => self.slots[at].part = part,
            None => {}
        }
    }

    fn step(&self, id: &str, by: isize) -> Option<Step> {
        let at = self.slots.iter().position(|s| s.item.id == id)?;
        let part = self.slots[at].part;
        let to = at.checked_add_signed(by).filter(|i| *i < self.slots.len());
        if let Some(to) = to.filter(|i| self.slots[*i].part == part) {
            return Some(Step::Swap(at, to));
        }
        let other = u8::from(by > 0);
        (self.split && other != part).then_some(Step::Cross(at, other))
    }

    /// Puts a dragged item in the place of `onto`, like tabs: the ones in between move up.
    pub fn move_onto(&mut self, id: &str, onto: &str) {
        let at = |id: &str| self.slots.iter().position(|s| s.item.id == id);
        if let (Some(from), Some(to)) = (at(id), at(onto)) {
            let part = self.slots[to].part;
            // Coming from the other part it goes before `onto`, which moves up by one when
            // the item is taken from above it.
            let to = if self.slots[from].part == part || from > to {
                to
            } else {
                to - 1
            };
            let mut slot = self.slots.remove(from);
            slot.part = part;
            self.slots.insert(to, slot);
        }
    }

    /// Puts an item at the end of the top (0) or the start of the bottom (1), next to the gap.
    pub fn move_to_gap(&mut self, id: &str, part: u8) {
        if let Some(from) = self.slots.iter().position(|s| s.item.id == id) {
            let mut slot = self.slots.remove(from);
            slot.part = part;
            let to = self.slots.iter().filter(|s| s.part == 0).count();
            self.slots.insert(to, slot);
        }
    }
}

/// The left bar before anyone changed it.
pub fn original_rail() -> Bar {
    Bar::parse(RAIL, "")
}

enum Step {
    Swap(usize, usize),
    Cross(usize, u8),
}

/// How the left bar names its buttons.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Names {
    Hidden,
    Below,
    Beside,
}

/// The measures of the left bar, in pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RailShape {
    pub names: Names,
    pub width: f32,
    pub button_width: f32,
    pub button_height: f32,
    pub icon: f32,
}

impl RailShape {
    /// From the settings `rail_names`, `rail_size` and the size of interface text, which the
    /// names have to fit.
    pub fn new(names: &str, size: &str, text: f32) -> Self {
        let (button, icon) = match size {
            "small" => (28., 18.),
            "large" => (40., 28.),
            _ => (32., 24.),
        };
        let scale = text / 14.;
        let (names, button_width, button_height) = match names {
            "below" => (Names::Below, (button + 30. * scale).max(62. * scale), {
                icon + 10. + 16. * scale
            }),
            "beside" => (
                Names::Beside,
                icon + 26. + 84. * scale,
                f32::max(button, 24. * scale),
            ),
            _ => (Names::Hidden, button, button),
        };
        let edge = if names == Names::Hidden { 20. } else { 12. };
        Self {
            names,
            width: button_width + edge,
            button_width,
            button_height,
            icon,
        }
    }
}

/// The number on a button. More than two digits do not fit.
pub fn badge(count: usize) -> String {
    match count {
        0..=99 => count.to_string(),
        _ => "99+".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(bar: &Bar, part: u8) -> Vec<&'static str> {
        bar.shown(part).iter().map(|i| i.id).collect()
    }

    #[test]
    fn nothing_saved_shows_everything_in_its_usual_order() {
        let bar = Bar::parse(RAIL, "");
        assert_eq!(bar.slots().len(), RAIL.len());
        assert_eq!(ids(&bar, 0)[0], "files");
        assert_eq!(ids(&bar, 1).last(), Some(&"accounts"));
    }

    #[test]
    fn order_and_hidden_items_survive_saving() {
        let mut bar = Bar::parse(RAIL, "");
        bar.move_by("chats", -1);
        bar.toggle("search");
        let bar = Bar::parse(RAIL, &bar.to_value());
        assert_eq!(
            ids(&bar, 0),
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
        assert_eq!(bar.slots().len(), RAIL.len());
    }

    #[test]
    fn a_bar_saved_by_an_older_version_keeps_its_parts() {
        let bar = Bar::parse(RAIL, "chats,files,-git,accounts,settings");
        assert_eq!(
            ids(&bar, 0),
            ["chats", "files", "search", "attempts", "assistant"]
        );
        assert_eq!(
            ids(&bar, 1),
            ["accounts", "settings", "hosts", "skills", "extensions"]
        );
    }

    #[test]
    fn moving_step_by_step_crosses_the_gap() {
        let mut bar = Bar::parse(RAIL, "");
        assert!(!bar.can_move("files", -1));
        assert!(!bar.can_move("accounts", 1));
        bar.move_by("assistant", 1);
        assert_eq!(ids(&bar, 1)[..2], ["assistant", "hosts"]);
        assert!(bar.at_bottom("assistant"));
        bar.move_by("assistant", -1);
        assert_eq!(bar.to_value(), Bar::parse(RAIL, "").to_value());
    }

    #[test]
    fn dropping_on_a_button_takes_its_place() {
        let mut bar = Bar::parse(RAIL, "");
        bar.move_onto("files", "git");
        assert_eq!(ids(&bar, 0)[..3], ["search", "git", "files"]);
        bar.move_onto("files", "search");
        assert_eq!(ids(&bar, 0)[..3], ["files", "search", "git"]);
        bar.move_onto("files", "files");
        assert_eq!(bar.to_value(), Bar::parse(RAIL, "").to_value());
    }

    #[test]
    fn dropping_in_the_other_part_goes_before_that_button() {
        let mut bar = Bar::parse(RAIL, "");
        bar.move_onto("search", "skills");
        assert_eq!(ids(&bar, 1)[..3], ["hosts", "search", "skills"]);
        bar.move_onto("accounts", "git");
        assert_eq!(ids(&bar, 0)[..3], ["files", "accounts", "git"]);
        let again = Bar::parse(RAIL, &bar.to_value());
        assert_eq!(
            (ids(&again, 0), ids(&again, 1)),
            (ids(&bar, 0), ids(&bar, 1))
        );
    }

    #[test]
    fn a_part_can_be_empty() {
        let mut bar = Bar::parse(RAIL, "");
        for i in RAIL {
            bar.move_to_gap(i.id, 0);
        }
        let mut bar = Bar::parse(RAIL, &bar.to_value());
        assert_eq!(ids(&bar, 0).len(), RAIL.len());
        assert!(ids(&bar, 1).is_empty());
        bar.move_to_gap("files", 1);
        assert_eq!(ids(&bar, 1), ["files"]);
    }

    #[test]
    fn the_status_bar_has_one_part() {
        let mut bar = Bar::parse(STATUS, "");
        assert!(!bar.to_value().contains(SPLIT));
        assert!(!bar.can_move("file", 1));
        bar.move_by("file", 1);
        assert_eq!(ids(&bar, 0).len(), STATUS.len());
    }

    #[test]
    fn names_get_room_that_grows_with_the_text() {
        let icons = RailShape::new("hidden", "normal", 14.);
        assert_eq!((icons.width, icons.button_width), (52., 32.));
        for names in ["below", "beside"] {
            let normal = RailShape::new(names, "small", 14.);
            assert!(normal.width > icons.width);
            assert!(RailShape::new(names, "small", 20.).button_width > normal.button_width);
        }
    }
}
