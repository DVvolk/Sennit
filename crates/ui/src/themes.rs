//! The themes to choose from in Settings > Appearance, next to the app's own (`assets/theme.json`).
//! Each is a short list of colors in `assets/themes.json`: one for every `colors::ENTRIES`, plus
//! `cyan`. Everything else that has a color follows from those here.
use crate::colors::{self, Colors, ENTRIES};
use gpui_kit::{Hsla, Rgba};
use serde_json::Value;
use std::sync::OnceLock;

const JSON: &str = include_str!("../assets/themes.json");
const CODE_JSON: &str = include_str!("../assets/code_themes.json");

/// What a chosen theme is saved as starts with this; one of an extension has `::` in it.
const SAVED: &str = "preset:";

pub struct Preset {
    pub id: String,
    pub name: String,
    pub colors: Colors,
}

impl Preset {
    pub fn choice(&self) -> String {
        format!("{SAVED}{}", self.id)
    }

    pub fn color(&self, id: &str) -> Hsla {
        let c = self.colors.get(id).and_then(|c| colors::parse(c));
        c.unwrap_or_default()
    }

    /// The whole theme.
    pub fn theme(&self) -> Value {
        colors::apply(&crate::theme::built_in(), &self.every_color())
    }

    fn every_color(&self) -> Colors {
        let get = |id: &str| self.color(id);
        let light = get("window").l > 0.5;
        // Towards the text, away from the background.
        let stronger = |c: Hsla, by: f32| Hsla {
            l: (if light { c.l - by } else { c.l + by }).clamp(0., 1.),
            ..c
        };
        let clear = |id: &str, a: f32| Hsla { a, ..get(id) };
        let line = stronger(get("border"), 0.1);
        let mut all = vec![
            ("c/group_box.background", get("popover")),
            ("c/chart.grid", clear("border", 0.6)),
            ("c/chart.bullish", get("success")),
            ("c/chart.bearish", get("danger")),
            ("c/description_list.label.background", get("controls")),
            ("c/description_list.label.foreground", get("text")),
            ("c/list.active.border", clear("accent", 0.)),
            ("c/progress.bar.background", get("accent")),
            ("c/scrollbar.background", clear("window", 0.)),
            ("c/scrollbar.thumb.background", Hsla { a: 0.9, ..line }),
            ("c/scrollbar.thumb.hover.background", stronger(line, 0.08)),
            ("c/skeleton.background", get("controls")),
            ("c/slider.background", get("accent")),
            ("c/slider.thumb.background", get("window")),
            ("c/switch.background", line),
            ("c/tab.background", clear("window", 0.)),
            ("c/table.head.foreground", get("muted")),
            ("h/editor.active_line_number", get("muted")),
            ("h/editor.invisible", clear("muted", 0.4)),
            ("h/conflict", get("warning")),
            ("h/hidden", get("muted")),
            ("h/hint", get("keyword")),
            ("h/hint.background", clear("keyword", 0.15)),
            ("h/hint.border", clear("keyword", 0.5)),
            ("h/predictive", get("comment")),
            ("h/success.background", clear("success", 0.2)),
            ("s/embedded", get("code")),
            ("s/link_text", get("link")),
            ("s/link_uri", get("link")),
            ("s/string.escape", get("cyan")),
            ("s/string.regex", get("cyan")),
            ("s/text.literal", get("string")),
            ("s/text.code.span", get("string")),
            ("s/title", get("type")),
            (
                "t/selection",
                mix(
                    get("terminal"),
                    get("accent"),
                    if light { 0.25 } else { 0.35 },
                ),
            ),
        ];
        for (kind, id) in [
            ("error", "danger"),
            ("warning", "warning"),
            ("info", "info"),
        ] {
            let key = |part: &str| -> &'static str {
                match (kind, part) {
                    ("error", "background") => "h/error.background",
                    ("error", _) => "h/error.border",
                    ("warning", "background") => "h/warning.background",
                    ("warning", _) => "h/warning.border",
                    (_, "background") => "h/info.background",
                    _ => "h/info.border",
                }
            };
            all.push((key("background"), clear(id, 0.2)));
            all.push((key("border"), get(id)));
        }
        let mut out: Colors = ENTRIES
            .iter()
            .filter_map(|e| Some((e.id.to_string(), self.colors.get(e.id)?.clone())))
            .collect();
        let mut set = |key: String, c: Hsla| drop(out.insert(key, colors::hex(c)));
        for (key, c) in all {
            set(key.to_string(), c);
        }
        for i in 1..=5u8 {
            let c = stronger(get("accent"), f32::from(i - 1) * -0.08);
            set(format!("c/chart.{i}"), c);
        }
        for (name, id) in [
            ("red", "danger"),
            ("green", "success"),
            ("yellow", "warning"),
            ("blue", "function"),
            ("magenta", "keyword"),
            ("cyan", "cyan"),
        ] {
            let bright = stronger(get(id), 0.07);
            // On a light background these have to be dark, but prompts also write black on them.
            let own = if light {
                between(get(id), get("terminal"), BLACK)
            } else {
                get(id)
            };
            set(format!("t/{name}"), own);
            set(
                format!("t/bright_{name}"),
                if light { get(id) } else { bright },
            );
            set(format!("c/base.{name}"), get(id));
            set(format!("c/base.{name}.light"), bright);
        }
        // Programs write in "white" and "black" without knowing the background: both stay readable
        // on a light one, and "black" stays dark on a dark one.
        let text = get("terminal_text");
        let (black, white) = if light {
            (BLACK, between(get("muted"), get("terminal"), BLACK))
        } else {
            (get("controls"), mix(text, get("muted"), 0.2))
        };
        set("t/black".into(), black);
        set("t/bright_black".into(), get("comment"));
        set("t/white".into(), white);
        set("t/bright_white".into(), stronger(text, 0.1));
        out
    }
}

const BLACK: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 0.02,
    a: 1.,
};

/// WCAG contrast, 1 to 21; from 4.5 on normal text reads well.
fn contrast(a: Hsla, b: Hsla) -> f32 {
    let light = |c: Hsla| {
        let c = Rgba::from(c);
        let f = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `c` made as light as it takes to stand out from `light` and from `dark` equally well.
fn between(c: Hsla, light: Hsla, dark: Hsla) -> Hsla {
    let (mut low, mut high) = (0., 1.);
    for _ in 0..16 {
        let l = (low + high) / 2.;
        let it = Hsla { l, ..c };
        if contrast(it, light) > contrast(it, dark) {
            low = l;
        } else {
            high = l;
        }
    }
    Hsla { l: low, ..c }
}

/// `part` of `b` in `a`.
fn mix(a: Hsla, b: Hsla, part: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let m = |a: f32, b: f32| a + (b - a) * part;
    Rgba {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: 1.,
    }
    .into()
}

fn read(json: &str) -> Vec<Preset> {
    let list: Vec<Value> = serde_json::from_str(json).unwrap_or_default();
    list.into_iter()
        .filter_map(|v| {
            Some(Preset {
                id: v["id"].as_str()?.into(),
                name: v["name"].as_str()?.into(),
                colors: serde_json::from_value(v["colors"].clone()).ok()?,
            })
        })
        .collect()
}

pub fn all() -> &'static [Preset] {
    static ALL: OnceLock<Vec<Preset>> = OnceLock::new();
    ALL.get_or_init(|| read(JSON))
}

/// Colors for code only, to go with any theme. Written for a dark background; `code_color` makes
/// them fit the one there is.
pub fn all_code() -> &'static [Preset] {
    static ALL: OnceLock<Vec<Preset>> = OnceLock::new();
    ALL.get_or_init(|| read(CODE_JSON))
}

/// The color `id` of a code theme on the background `on`: on a light one light and dark
/// grays change places, and what would be hard to read moves away from the background.
pub fn code_color(code: &Preset, id: &str, on: Hsla) -> Hsla {
    let mut c = code.color(id);
    let light = contrast(on, BLACK) > contrast(on, gpui_kit::white());
    // Flipping a real color would leave it nearly black; a gray has only its lightness to differ by.
    let colorful = c.s * (1. - (2. * c.l - 1.).abs()) > 0.15;
    if light && !colorful {
        c.l = 1. - c.l;
    }
    readable(c, on, if id == "comment" { 4. } else { 4.5 })
}

/// `c`, moved away from the background `on` until the contrast is at least `least`.
pub fn readable(mut c: Hsla, on: Hsla, least: f32) -> Hsla {
    let light = contrast(on, BLACK) > contrast(on, gpui_kit::white());
    while contrast(c, on) < least && c.l > 0. && c.l < 1. {
        c.l = (c.l + if light { -0.01 } else { 0.01 }).clamp(0., 1.);
    }
    c
}

/// Puts the code theme called `id` into a theme; empty or unknown leaves it as it is.
pub fn with_code(theme: Value, id: &str) -> Value {
    let Some(code) = all_code().iter().find(|c| c.id == id) else {
        return theme;
    };
    let on = colors::current(&theme, "editor").unwrap_or_default();
    let mut set = Colors::new();
    for id in code.colors.keys() {
        let keys: &[&str] = match id.as_str() {
            "cyan" => &["s/string.escape", "s/string.regex"],
            "string" => &["string", "s/text.literal", "s/text.code.span"],
            "type" => &["type", "s/title"],
            id => &[id],
        };
        let color = colors::hex(code_color(code, id, on));
        set.extend(keys.iter().map(|k| (k.to_string(), color.clone())));
    }
    colors::apply(&theme, &set)
}

/// A color of the app's own theme, for its preview.
pub fn default_color(id: &str) -> Hsla {
    static THEME: OnceLock<Value> = OnceLock::new();
    let theme = THEME.get_or_init(crate::theme::built_in);
    colors::current(theme, id).unwrap_or_default()
}

/// Whether a saved choice is one of the light themes here. Themes of extensions count as dark.
pub fn is_light(choice: &str) -> bool {
    chosen(choice).is_some_and(|p| p.color("window").l > 0.5)
}

/// The theme for the system's light or dark mode while the user has not picked one for it:
/// what they use now if that fits, or else the plainest.
pub fn default_for(light: bool, now: &str) -> String {
    match (light, is_light(now)) {
        (true, true) | (false, false) => now.into(),
        (true, false) => format!("{SAVED}light"),
        (false, true) => String::new(),
    }
}

/// The theme that was saved as `choice`, if it is one of these.
pub fn chosen(choice: &str) -> Option<&'static Preset> {
    let id = choice.strip_prefix(SAVED)?;
    all().iter().find(|p| p.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::ThemeConfig;

    #[core::prelude::v1::test]
    fn every_theme_sets_every_color() {
        assert_eq!(all().len(), 9);
        let base = crate::theme::built_in();
        // Set by what they are, not by the theme.
        let same = ["c/overlay"];
        for p in all() {
            for e in ENTRIES {
                assert!(p.colors.contains_key(e.id), "{}: {}", p.id, e.id);
            }
            assert_eq!(p.colors.len(), ENTRIES.len() + 1, "{}", p.id);
            for c in p.colors.values() {
                assert!(colors::parse(c).is_some(), "{}: {c}", p.id);
            }
            let set = p.every_color();
            let theme = p.theme();
            for key in colors::all_keys(&base) {
                let by_entry = colors::entry_places().any(|k| k == key);
                assert!(
                    by_entry || set.contains_key(&key) || same.contains(&key.as_str()),
                    "{}: {key} keeps the color of the default theme",
                    p.id
                );
            }
            // And nothing the default does not have.
            assert_eq!(colors::all_keys(&theme), colors::all_keys(&base));
            assert!(serde_json::from_value::<ThemeConfig>(theme).is_ok());
            assert_eq!(chosen(&p.choice()).map(|c| &c.id), Some(&p.id));
        }
        assert!(chosen("").is_none() && chosen("ocean::light").is_none());
    }

    #[core::prelude::v1::test]
    fn code_themes_can_be_read_on_every_theme() {
        assert_eq!(all_code().len(), 8);
        let mut themes: Vec<_> = all().iter().map(Preset::theme).collect();
        themes.push(crate::theme::built_in());
        for (theme, code) in themes
            .iter()
            .flat_map(|t| all_code().iter().map(move |c| (t, c)))
        {
            let t = with_code(theme.clone(), &code.id);
            let at = format!("{} on {}", code.id, theme["name"]);
            assert_eq!(code.colors.len(), 8, "{at}");
            let on = colors::current(&t, "editor").unwrap();
            let mut seen = std::collections::HashSet::new();
            for id in code.colors.keys() {
                let key = if id == "cyan" { "s/string.regex" } else { id };
                let c = colors::current(&t, key).unwrap();
                let least = if id == "comment" { 3.9 } else { 4.4 };
                assert!(contrast(c, on) > least, "{at}: {id}");
                seen.insert(colors::hex(c));
                let was = colors::parse(&code.colors[id]).unwrap();
                let chroma = |c: Hsla| c.s * (1. - (2. * c.l - 1.).abs());
                assert!(
                    chroma(was) < 0.4 || chroma(c) > 0.25,
                    "{at}: {id} lost its color"
                );
            }
            assert!(seen.len() >= 7, "{at}: too much looks the same");
            // The rest is the theme's.
            for key in ["window", "editor", "code", "link", "terminal", "t/red"] {
                let of = |t| colors::current(t, key).map(colors::hex);
                assert_eq!(of(&t), of(theme), "{at}: {key}");
            }
            assert!(serde_json::from_value::<ThemeConfig>(t).is_ok());
        }
        let plain = crate::theme::built_in();
        assert_eq!(with_code(plain.clone(), ""), plain);
        assert_eq!(with_code(plain.clone(), "nope"), plain);
    }

    #[core::prelude::v1::test]
    fn every_theme_can_be_read() {
        let mut bad = Vec::new();
        for p in all() {
            let t = p.theme();
            let mut check = |text: &str, on: &str, least: f32| {
                let c = |k| colors::current(&t, k).unwrap();
                let got = contrast(c(text), c(on));
                if got < least {
                    bad.push(format!("{}: {text} on {on} {got:.1} < {least}", p.id));
                }
            };
            for on in ["window", "sidebar", "bars", "popover", "controls"] {
                check("text", on, 7.);
                check("muted", on, 4.5);
            }
            for text in ["link", "danger", "success", "warning", "info", "accent"] {
                check(text, "window", 4.5);
            }
            for text in [
                "code",
                "keyword",
                "function",
                "type",
                "string",
                "number",
                "tag",
                "s/string.regex",
            ] {
                check(text, "editor", 4.5);
            }
            check("comment", "editor", 4.);
            check("line_number", "editor", 2.);
            for part in ["primary", "danger", "success", "warning", "info"] {
                check(
                    &format!("c/{part}.foreground"),
                    &format!("c/{part}.background"),
                    4.5,
                );
            }
            check("terminal_text", "terminal", 7.);
            check("terminal_text", "t/selection", 4.5);
            for name in ["red", "green", "yellow", "blue", "magenta", "cyan", "white"] {
                check(&format!("t/{name}"), "terminal", 4.);
                // Prompts write black on them.
                check("t/black", &format!("t/{name}"), 4.);
                check(&format!("t/bright_{name}"), "terminal", 4.5);
            }
        }
        assert!(bad.is_empty(), "\n{}", bad.join("\n"));
    }

    #[core::prelude::v1::test]
    fn each_mode_of_the_system_starts_with_a_theme_that_fits() {
        assert_eq!(default_for(true, "preset:plum"), "preset:light");
        assert_eq!(default_for(false, "preset:plum"), "preset:plum");
        assert_eq!(default_for(true, "preset:sand"), "preset:sand");
        assert_eq!(default_for(false, "preset:sand"), "");
        assert!(is_light(&default_for(true, "")));
    }

    #[core::prelude::v1::test]
    fn readable_moves_a_color_only_as_far_as_needed() {
        let (dark, light) = (BLACK, gpui_kit::white());
        let c = colors::parse("#808080").unwrap();
        assert_eq!(readable(c, dark, 3.), c);
        assert!(readable(c, light, 7.).l < c.l);
        assert!(contrast(readable(c, light, 7.), light) >= 7.);
    }
}
