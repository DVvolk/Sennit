//! The app's look: a theme (the default in `assets/theme.json`, one of `themes.rs`, or an extension's) with
//! the user's own colors worked in (`colors.rs`), plus fonts, sizes and shapes.
use crate::colors::{self, Colors, TermColors};
use gpui_kit::component::{Theme, ThemeConfig, ThemeMode};
use gpui_kit::*;
use serde_json::Value;
use std::rc::Rc;
use std::sync::OnceLock;

const THEME_JSON: &str = include_str!("../assets/theme.json");

/// Everything that decides how the app looks.
#[derive(Clone, PartialEq, Default)]
pub struct Look {
    /// One of `themes::all`, as it is saved; empty or unknown is the app's own.
    pub preset: String,
    /// The id of one of `themes::all_code`; empty is the theme's own code colors.
    pub code: String,
    /// An extension's theme file and the name of the theme in it.
    pub extension: Option<(String, String)>,
    pub colors: Colors,
    pub font_size: f32,
    /// Font names; empty or not installed uses the default.
    pub ui_font: String,
    pub code_font: String,
    /// A background picture is shown behind the panels.
    pub picture: bool,
    /// The setting `corners`; `crate::shape` holds what it means.
    pub corners: String,
}

/// The fonts before the user chose any.
struct DefaultFonts {
    ui: SharedString,
    code: SharedString,
}
impl Global for DefaultFonts {}

/// The app's own theme.
pub fn built_in() -> Value {
    static THEME: OnceLock<Value> = OnceLock::new();
    THEME
        .get_or_init(|| {
            serde_json::from_str::<Value>(THEME_JSON)
                .ok()
                .and_then(|mut v| Some(v.get_mut("themes")?.get_mut(0)?.take()))
                .unwrap_or_default()
        })
        .clone()
}

/// The theme called `name` in an extension's theme file. Terminal colors it does not have
/// come from the built-in theme.
fn from_extension(json: &str, name: &str) -> Result<Value, String> {
    let mut file: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut theme = file
        .get_mut("themes")
        .and_then(Value::as_array_mut)
        .and_then(|l| l.iter_mut().find(|t| t["name"] == name))
        .map(Value::take)
        .ok_or_else(|| format!("theme “{name}” was not found in its file"))?;
    let mut terminal = built_in()["terminal"].take();
    if let (Some(all), Some(own)) = (terminal.as_object_mut(), theme["terminal"].as_object()) {
        all.extend(own.clone());
    }
    theme["terminal"] = terminal;
    Ok(theme)
}

pub fn install(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let theme = Theme::global(cx);
    let fonts = DefaultFonts {
        ui: theme.font_family.clone(),
        code: theme.mono_font_family.clone(),
    };
    cx.set_global(fonts);
    let look = Look {
        font_size: 14.,
        ..Default::default()
    };
    if let Err(e) = apply(cx, &look) {
        eprintln!("could not load the app theme, using the default: {e}");
    }
}

/// The chosen theme, without anything the user changed in it.
pub fn base(look: &Look) -> Result<Value, String> {
    match &look.extension {
        Some((json, name)) => from_extension(json, name),
        None => Ok(crate::themes::chosen(&look.preset).map_or_else(built_in, |p| p.theme())),
    }
}

/// Applies a look. Returns the theme with the user's colors in it, to show what they are.
pub fn apply(cx: &mut App, look: &Look) -> Result<Value, String> {
    let base = crate::themes::with_code(base(look)?, &look.code);
    let theme = colors::apply(&base, &look.colors);
    let mut drawn = theme.clone();
    if look.picture {
        colors::see_through(&mut drawn);
    }
    let config: ThemeConfig =
        serde_json::from_value(drawn).map_err(|e| format!("could not load the theme: {e}"))?;
    cx.set_global(TermColors::of(&theme, look.picture));

    let installed = |name: &str| {
        let name = name.trim();
        let all = (!name.is_empty()).then(|| cx.text_system().all_font_names());
        all.and_then(|all| all.into_iter().find(|f| f.eq_ignore_ascii_case(name)))
            .map(SharedString::from)
    };
    let (ui, code) = (installed(&look.ui_font), installed(&look.code_font));
    let fonts = cx.try_global::<DefaultFonts>();
    let ui = ui.or_else(|| fonts.map(|f| f.ui.clone()));
    let code = code.or_else(|| fonts.map(|f| f.code.clone()));

    let theme_now = Theme::global_mut(cx);
    theme_now.apply_config(&Rc::new(config));
    // Sizes, shapes and fonts belong to the app, not to a theme.
    if let Some(f) = ui {
        theme_now.font_family = f;
    }
    if let Some(f) = code {
        theme_now.mono_font_family = f;
    }
    theme_now.font_size = px(look.font_size);
    theme_now.mono_font_size = px(13.);
    theme_now.radius = crate::shape::radius(8.);
    theme_now.radius_lg = crate::shape::radius(12.);
    theme_now.shadow = false;
    Ok(theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn the_built_in_theme_loads_and_there_is_only_one() {
        let v: Value = serde_json::from_str(THEME_JSON).unwrap();
        assert_eq!(v["themes"].as_array().unwrap().len(), 1);
        assert_eq!(built_in()["name"], "Sennit Dark");
        assert!(serde_json::from_value::<ThemeConfig>(built_in()).is_ok());
    }

    #[core::prelude::v1::test]
    fn an_extension_theme_keeps_its_colors_and_gets_a_terminal() {
        let json = r##"{"themes":[{"name":"A","colors":{}},{"name":"B","mode":"dark",
            "colors":{"background":"#010101"},"terminal":{"red":"#ff0000"}}]}"##;
        let t = from_extension(json, "B").unwrap();
        assert_eq!(t["colors"]["background"], "#010101");
        assert_eq!(t["terminal"]["red"], "#ff0000");
        assert_eq!(t["terminal"]["green"], built_in()["terminal"]["green"]);
        assert!(from_extension(json, "C").is_err());
        assert!(from_extension("nope", "A").is_err());
    }
}
