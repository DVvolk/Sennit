//! The user's own colors: which ones can be changed, and how a change is worked into a theme.
//!
//! A theme is the JSON of `assets/theme.json`. A changed color is stored under the id of an
//! `Entry` (a plain name that stands for several places) or under the key of one single color,
//! such as `c/border`. Single ones win.
use gpui_kit::component::try_parse_color;
use gpui_kit::{App, Global, Hsla, Rgba};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Changed colors by id or key, as `#rrggbb` or `#rrggbbaa`.
pub type Colors = BTreeMap<String, String>;

/// How solid the panels are on top of a background picture.
pub const GLASS: f32 = 0.55;

/// How a place gets its color from the one the user picked.
#[derive(Clone, Copy)]
enum How {
    Same,
    /// A bit lighter on a dark color, a bit darker on a light one.
    Shift(f32),
    /// See-through.
    Alpha(f32),
    /// Dark or light, whichever can be read on it.
    Text,
}
use How::*;

pub struct Entry {
    pub id: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    /// The first place is the one whose color is shown.
    places: &'static [(&'static str, How)],
}

const fn e(
    group: &'static str,
    id: &'static str,
    title: &'static str,
    places: &'static [(&'static str, How)],
) -> Entry {
    Entry {
        id,
        group,
        title,
        places,
    }
}

pub const GROUPS: &[&str] = &["Backgrounds", "Text and lines", "Accents", "Code"];

pub static ENTRIES: &[Entry] = &[
    e(
        "Backgrounds",
        "window",
        "Window and chat",
        &[
            ("c/background", Same),
            ("c/accordion.background", Same),
            ("c/table.background", Same),
        ],
    ),
    e(
        "Backgrounds",
        "editor",
        "Code editor",
        &[
            ("h/editor.background", Same),
            ("c/tab.active.background", Same),
            ("h/editor.active_line.background", Shift(0.03)),
        ],
    ),
    e(
        "Backgrounds",
        "sidebar",
        "Side bar and tabs",
        &[
            ("c/sidebar.background", Same),
            ("c/list.background", Same),
            ("c/list.even.background", Same),
            ("c/list.head.background", Same),
            ("c/tab_bar.background", Same),
            ("c/tab_bar.segmented.background", Same),
        ],
    ),
    e(
        "Backgrounds",
        "bars",
        "Title bar and status bar",
        &[
            ("c/title_bar.background", Same),
            ("c/status_bar.background", Same),
        ],
    ),
    e(
        "Backgrounds",
        "popover",
        "Menus and pop-ups",
        &[("c/popover.background", Same)],
    ),
    e(
        "Backgrounds",
        "controls",
        "Buttons and highlights",
        &[
            ("c/secondary.background", Same),
            ("c/secondary.hover.background", Shift(0.03)),
            ("c/secondary.active.background", Shift(0.07)),
            ("c/muted.background", Shift(0.01)),
            ("c/list.hover.background", Same),
            ("c/sidebar.accent.background", Same),
            ("c/accent.background", Shift(0.06)),
        ],
    ),
    e(
        "Backgrounds",
        "terminal",
        "Terminal",
        &[("t/background", Same)],
    ),
    e(
        "Text and lines",
        "text",
        "Text",
        &[
            ("c/foreground", Same),
            ("c/accent.foreground", Same),
            ("c/popover.foreground", Same),
            ("c/secondary.foreground", Same),
            ("c/sidebar.foreground", Same),
            ("c/sidebar.accent.foreground", Same),
            ("c/tab.active.foreground", Same),
            ("c/group_box.foreground", Same),
            ("c/caret", Same),
        ],
    ),
    e(
        "Text and lines",
        "muted",
        "Quiet text",
        &[("c/muted.foreground", Same), ("c/tab.foreground", Same)],
    ),
    e(
        "Text and lines",
        "border",
        "Lines and borders",
        &[
            ("c/border", Same),
            ("c/sidebar.border", Same),
            ("c/title_bar.border", Same),
            ("c/status_bar.border", Same),
            ("c/window.border", Same),
            ("c/table.row.border", Same),
            ("c/input.border", Shift(0.04)),
        ],
    ),
    e(
        "Text and lines",
        "terminal_text",
        "Terminal text",
        &[("t/foreground", Same)],
    ),
    e(
        "Accents",
        "accent",
        "Main accent",
        &[
            ("c/primary.background", Same),
            ("c/primary.hover.background", Shift(0.05)),
            ("c/primary.active.background", Shift(0.1)),
            ("c/primary.foreground", Text),
            ("c/ring", Same),
            ("c/drag.border", Same),
            ("c/list.highlight.foreground", Same),
            ("c/sidebar.primary.background", Same),
            ("c/sidebar.primary.foreground", Text),
            ("c/list.active.background", Alpha(0.11)),
            ("c/drop_target.background", Alpha(0.15)),
            ("c/selection.background", Alpha(0.25)),
            ("t/cursor", Same),
        ],
    ),
    e(
        "Accents",
        "link",
        "Links",
        &[
            ("c/link", Same),
            ("c/link.hover", Shift(0.05)),
            ("c/link.active", Shift(0.1)),
        ],
    ),
    e(
        "Accents",
        "danger",
        "Errors and deleted",
        &[
            ("c/danger.background", Same),
            ("c/danger.foreground", Text),
            ("h/deleted", Same),
            ("h/deleted.background", Alpha(0.2)),
        ],
    ),
    e(
        "Accents",
        "success",
        "Done and added",
        &[
            ("c/success.background", Same),
            ("c/success.foreground", Text),
            ("h/created", Same),
            ("h/created.background", Alpha(0.2)),
        ],
    ),
    e(
        "Accents",
        "warning",
        "Warnings and changed",
        &[
            ("c/warning.background", Same),
            ("c/warning.foreground", Text),
            ("h/modified", Same),
            ("h/modified.background", Alpha(0.2)),
        ],
    ),
    e(
        "Accents",
        "info",
        "Information",
        &[("c/info.background", Same), ("c/info.foreground", Text)],
    ),
    e(
        "Code",
        "code",
        "Plain code",
        &[("h/editor.foreground", Same), ("s/property", Same)],
    ),
    e(
        "Code",
        "line_number",
        "Line numbers",
        &[("h/editor.line_number", Same)],
    ),
    e("Code", "keyword", "Keywords", &[("s/keyword", Same)]),
    e(
        "Code",
        "function",
        "Functions",
        &[("s/function", Same), ("s/attribute", Same)],
    ),
    e(
        "Code",
        "type",
        "Types",
        &[("s/type", Same), ("s/constructor", Same)],
    ),
    e(
        "Code",
        "string",
        "Text in quotes",
        &[
            ("s/string", Same),
            ("s/string.special", Same),
            ("s/string.special.symbol", Same),
        ],
    ),
    e(
        "Code",
        "number",
        "Numbers and constants",
        &[
            ("s/number", Same),
            ("s/boolean", Same),
            ("s/constant", Same),
        ],
    ),
    e(
        "Code",
        "comment",
        "Comments",
        &[("s/comment", Same), ("s/comment.doc", Shift(0.06))],
    ),
    e(
        "Code",
        "tag",
        "Tags and special names",
        &[("s/tag", Same), ("s/variable.special", Same)],
    ),
];

/// The keys that a named color sets.
#[cfg(test)]
pub fn entry_places() -> impl Iterator<Item = &'static str> {
    ENTRIES.iter().flat_map(|e| e.places).map(|(key, _)| *key)
}

/// The parts of a theme that get see-through on top of a background picture.
const PANELS: &[&str] = &[
    "h/editor.background",
    "h/editor.active_line.background",
    "c/tab.active.background",
    "c/tab_bar.background",
    "c/sidebar.background",
    "c/list.background",
    "c/list.even.background",
    "c/list.head.background",
    "c/title_bar.background",
    "c/status_bar.background",
    "c/table.background",
    "c/accordion.background",
];

pub fn parse(s: &str) -> Option<Hsla> {
    try_parse_color(s).ok()
}

pub fn hex(c: Hsla) -> String {
    let c = Rgba::from(c);
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    let rgb = format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b));
    match b(c.a) {
        255 => rgb,
        a => format!("{rgb}{a:02x}"),
    }
}

/// How light a color looks, 0 to 1.
fn brightness(c: Hsla) -> f32 {
    let c = Rgba::from(c);
    0.299 * c.r + 0.587 * c.g + 0.114 * c.b
}

/// Dark or light text, whichever can be read on `c`.
pub fn text_on(c: Hsla) -> Hsla {
    derive(c, Text)
}

fn derive(c: Hsla, how: How) -> Hsla {
    match how {
        Same => c,
        Shift(by) => {
            let l = if brightness(c) < 0.5 {
                c.l + by
            } else {
                c.l - by
            };
            Hsla {
                l: l.clamp(0., 1.),
                ..c
            }
        }
        Alpha(a) => Hsla { a, ..c },
        Text => {
            let l = if brightness(c) > 0.5 { 0.07 } else { 0.98 };
            Hsla {
                h: 0.,
                s: 0.,
                l,
                a: 1.,
            }
        }
    }
}

/// The JSON pieces a key leads to: `c/` colors, `h/` editor, `s/` code, `t/` terminal.
fn place(key: &str) -> Option<(Vec<&'static str>, &str)> {
    let (kind, name) = key.split_once('/')?;
    Some((
        match kind {
            "c" => vec!["colors"],
            "h" => vec!["highlight"],
            "s" => vec!["highlight", "syntax"],
            "t" => vec!["terminal"],
            _ => return None,
        },
        name,
    ))
}

fn raw<'a>(theme: &'a Value, key: &str) -> Option<&'a str> {
    let (path, name) = place(key)?;
    let v = path.iter().try_fold(theme, |v, p| v.get(p))?.get(name)?;
    if key.starts_with("s/") {
        v.get("color")?.as_str()
    } else {
        v.as_str()
    }
}

fn put(theme: &mut Value, key: &str, color: Hsla) {
    let Some((path, name)) = place(key) else {
        return;
    };
    let mut v = theme;
    for p in path {
        let Some(map) = v.as_object_mut() else { return };
        v = map.entry(p).or_insert_with(|| json!({}));
    }
    let Some(map) = v.as_object_mut() else { return };
    if key.starts_with("s/") {
        // Keeps bold and italic.
        let style = map.entry(name).or_insert_with(|| json!({}));
        if let Some(style) = style.as_object_mut() {
            style.insert("color".into(), json!(hex(color)));
        }
    } else {
        map.insert(name.into(), json!(hex(color)));
    }
}

/// The color a key or entry has in a finished theme.
pub fn current(theme: &Value, id: &str) -> Option<Hsla> {
    let key = match ENTRIES.iter().find(|e| e.id == id) {
        Some(e) => e.places[0].0,
        None => id,
    };
    parse(raw(theme, key)?)
}

/// `base` with the user's colors in it. Colors that cannot be read are skipped.
pub fn apply(base: &Value, colors: &Colors) -> Value {
    let mut out = base.clone();
    for e in ENTRIES {
        if let Some(c) = colors.get(e.id).and_then(|c| parse(c)) {
            for (key, how) in e.places {
                put(&mut out, key, derive(c, *how));
            }
        }
    }
    for (key, c) in colors.iter().filter(|(k, _)| k.contains('/')) {
        if let Some(c) = parse(c) {
            put(&mut out, key, c);
        }
    }
    // There is nothing behind the window to see through to.
    if let Some(c) = current(&out, "c/background") {
        put(&mut out, "c/background", Hsla { a: 1., ..c });
        // A few widgets pick their own shades by this.
        out["mode"] = json!(if brightness(c) > 0.5 { "light" } else { "dark" });
    }
    out
}

/// Lets a picture behind the panels show through them.
pub fn see_through(theme: &mut Value) {
    // Long lines scroll underneath the line numbers: that strip stays solid.
    let gutter = "h/editor.gutter.background";
    if let Some(c) = current(theme, gutter).or_else(|| current(theme, "h/editor.background")) {
        put(theme, gutter, Hsla { a: 1., ..c });
    }
    for key in PANELS {
        if let Some(c) = current(theme, key) {
            put(
                theme,
                key,
                Hsla {
                    a: c.a * GLASS,
                    ..c
                },
            );
        }
    }
}

/// Every single color of a theme by key, in the order of the file's sections.
pub fn all_keys(theme: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for kind in ["c", "h", "s", "t"] {
        let (path, _) = place(&format!("{kind}/")).map_or((vec![], ""), |(p, _)| (p, ""));
        let part = path.iter().try_fold(theme, |v, p| v.get(p));
        for name in part
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|m| m.keys())
        {
            let key = format!("{kind}/{name}");
            if current(theme, &key).is_some() {
                out.push(key);
            }
        }
    }
    out
}

/// "c/title_bar.background" as "Interface: title bar background".
pub fn key_title(key: &str) -> String {
    let (kind, name) = key.split_once('/').unwrap_or(("", key));
    let part = match kind {
        "c" => "Interface",
        "h" => "Editor",
        "s" => "Code",
        "t" => "Terminal",
        _ => "Other",
    };
    format!("{part}: {}", name.replace(['.', '_'], " "))
}

/// Reads the saved colors; anything that is not a known id or a readable color is dropped.
pub fn load(saved: &str) -> Colors {
    let all: Colors = serde_json::from_str(saved).unwrap_or_default();
    all.into_iter()
        .filter(|(id, c)| {
            let known = place(id).is_some() || ENTRIES.iter().any(|e| e.id == *id);
            known && parse(c).is_some()
        })
        .collect()
}

/// The terminal's colors as 0xRRGGBB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TermColors {
    pub fg: u32,
    pub bg: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: [u32; 16],
    /// A background picture is on.
    pub see_through: bool,
}

impl Global for TermColors {}

const ANSI: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

impl TermColors {
    pub fn of(theme: &Value, see_through: bool) -> Self {
        let get = |name: &str| {
            let c = current(theme, &format!("t/{name}")).map_or(Rgba::default(), Rgba::from);
            let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
            (b(c.r) << 16) | (b(c.g) << 8) | b(c.b)
        };
        Self {
            fg: get("foreground"),
            bg: get("background"),
            cursor: get("cursor"),
            selection: get("selection"),
            ansi: ANSI.map(get),
            see_through,
        }
    }

    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

impl Default for TermColors {
    fn default() -> Self {
        Self::of(&crate::theme::built_in(), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Value {
        crate::theme::built_in()
    }

    fn with(list: &[(&str, &str)]) -> Value {
        let colors = list
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        apply(&base(), &colors)
    }

    #[core::prelude::v1::test]
    fn every_place_exists_and_belongs_to_one_entry() {
        let theme = base();
        let mut seen = std::collections::HashSet::new();
        for e in ENTRIES {
            assert!(GROUPS.contains(&e.group), "{}", e.id);
            assert!(!e.id.contains('/'));
            for (key, _) in e.places {
                assert!(current(&theme, key).is_some(), "{key}");
                assert!(seen.insert(key), "{key} twice");
            }
        }
        for key in PANELS {
            assert!(current(&theme, key).is_some(), "{key}");
        }
    }

    #[core::prelude::v1::test]
    fn no_changes_keep_the_theme() {
        let theme = with(&[]);
        for key in all_keys(&base()) {
            let (a, b) = (current(&base(), &key), current(&theme, &key));
            assert_eq!(a.map(hex), b.map(hex), "{key}");
        }
        assert_eq!(theme["mode"], "dark");
    }

    #[core::prelude::v1::test]
    fn an_entry_colors_its_places_and_a_single_color_wins() {
        let t = with(&[
            ("accent", "#ff0000"),
            ("c/ring", "#00ff00"),
            ("keyword", "#123456"),
            ("comment", "#808080"),
        ]);
        assert_eq!(raw(&t, "c/primary.background"), Some("#ff0000"));
        assert_eq!(raw(&t, "c/selection.background"), Some("#ff000040"));
        assert_eq!(raw(&t, "c/ring"), Some("#00ff00"));
        assert_eq!(raw(&t, "s/keyword"), Some("#123456"));
        assert_eq!(t["highlight"]["syntax"]["comment"]["font_style"], "italic");
        assert_eq!(current(&t, "accent").map(hex).as_deref(), Some("#ff0000"));
    }

    #[core::prelude::v1::test]
    fn a_light_window_is_told_to_the_widgets_and_never_see_through() {
        let t = with(&[("window", "#ffffff80")]);
        assert_eq!(t["mode"], "light");
        assert_eq!(raw(&t, "c/background"), Some("#ffffff"));
    }

    #[core::prelude::v1::test]
    fn text_on_an_accent_can_be_read() {
        assert!(text_on(parse("#ffee00").unwrap()).l < 0.2);
        assert!(text_on(parse("#200060").unwrap()).l > 0.8);
        // Dark to the eye, though its HSL lightness is above the middle.
        assert!(text_on(parse("#4f55e0").unwrap()).l > 0.8);
    }

    #[core::prelude::v1::test]
    fn saved_colors_are_checked() {
        let c = load(
            r##"{"accent":"#ff0000","nope":"#ff0000","c/ring":"no color","t/red":"#010203"}"##,
        );
        assert_eq!(c.keys().collect::<Vec<_>>(), ["accent", "t/red"]);
        assert!(load("broken").is_empty());
    }

    #[core::prelude::v1::test]
    fn the_terminal_follows_the_theme() {
        let t = with(&[("terminal", "#010203"), ("t/bright_white", "#ffffff")]);
        let c = TermColors::of(&t, false);
        assert_eq!((c.bg, c.ansi[15]), (0x010203, 0xffffff));
        assert_eq!(c.fg, TermColors::default().fg);
    }

    #[core::prelude::v1::test]
    fn panels_let_the_picture_through() {
        let mut t = base();
        see_through(&mut t);
        assert!(current(&t, "c/sidebar.background").unwrap().a < 0.6);
        assert_eq!(current(&t, "c/popover.background").unwrap().a, 1.);
        assert_eq!(current(&t, "h/editor.gutter.background").unwrap().a, 1.);
    }
}
