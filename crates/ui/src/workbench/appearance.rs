//! Settings > Appearance: the theme, the user's own colors and background picture.
use super::Workbench;
use crate::colors::{self, Colors, Entry, ENTRIES, GROUPS};
use crate::moving_picture::{self, Moving};
use crate::theme::Look;
use crate::themes::{self, Preset};
use crate::widgets;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::Db;

actions!(appearance, [ResetAppearance]);

const COLORS_KEY: &str = "custom_colors";
const CODE_KEY: &str = "code_theme";
const PICTURE_KEY: &str = "background_picture";
const STRENGTH_KEY: &str = "background_strength";
const MOVES_KEY: &str = "background_moves";
/// Limits for a background picture: file size, and pixels per side (what graphics cards take).
const PICTURE_BYTES: u64 = 40 * 1024 * 1024;
const PICTURE_SIDE: u32 = 8192;
const STRENGTH_STEP: i64 = 5;

#[derive(Default)]
pub(crate) struct Appearance {
    colors: Colors,
    /// The code theme's id, or empty.
    code: String,
    picture_path: Option<PathBuf>,
    picture: Option<Picture>,
    /// The file being read; a new one takes its place.
    reading: Option<Task<()>>,
    /// Whether an animated picture plays.
    moves: bool,
    /// Shows the next frame when it is due. Only there while an animation plays.
    player: Option<Task<()>>,
    window_active: bool,
    /// How strongly the picture shows, in percent.
    strength: i64,
    /// The look in use, and its theme with the user's colors in it.
    applied: Option<Look>,
    theme: Value,
    /// The color being picked.
    picking: Option<Picking>,
    show_all: bool,
    notice: String,
    save: Option<Task<()>>,
}

enum Picture {
    Still(Arc<Image>),
    Moving(Moving),
}

impl Picture {
    fn moving(&self) -> Option<&Moving> {
        match self {
            Picture::Moving(m) => Some(m),
            Picture::Still(_) => None,
        }
    }
}

impl Appearance {
    fn frame_wait(&self) -> Option<Duration> {
        self.picture.as_ref()?.moving()?.wait()
    }
}

struct Picking {
    id: String,
    state: Entity<ColorPickerState>,
    _sub: Subscription,
}

impl Appearance {
    pub(crate) fn load(db: &Db) -> Self {
        let get = |key| db.get_setting(key).ok().flatten().unwrap_or_default();
        let path = get(PICTURE_KEY);
        Self {
            colors: colors::load(&get(COLORS_KEY)),
            code: get(CODE_KEY),
            picture_path: (!path.is_empty()).then(|| path.into()),
            moves: get(MOVES_KEY) != "0",
            strength: get(STRENGTH_KEY).parse().unwrap_or(30).clamp(5, 100),
            ..Default::default()
        }
    }
}

/// Reads a background picture; without `play` only the first frame of an animation.
fn read_picture(path: &Path, play: bool) -> Result<Picture, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > PICTURE_BYTES {
        return Err("The file is larger than 40 MB.".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let file = super::image_tab::decode(bytes)?;
    if file.width.max(file.height) > PICTURE_SIDE {
        return Err(format!(
            "It is {} × {} pixels; at most {PICTURE_SIDE} per side works.",
            file.width, file.height
        ));
    }
    let (bytes, format) = (&file.image.bytes, file.image.format);
    if moving_picture::can_move(bytes, format) {
        return moving_picture::decode(bytes, format, play).map(Picture::Moving);
    }
    Ok(Picture::Still(file.image))
}

impl Workbench {
    fn look(&self) -> Look {
        let chosen = &self.theme_choice;
        let extension = self
            .ext
            .themes
            .iter()
            .find(|t| format!("{}::{}", t.ext_id, t.name) == *chosen)
            .map(|t| (t.json.to_string(), t.name.to_string()));
        Look {
            preset: chosen.clone(),
            code: self.appearance.code.clone(),
            extension,
            colors: self.appearance.colors.clone(),
            font_size: self.settings.int("ui_font_size") as f32,
            ui_font: self.settings.text("ui_font"),
            code_font: self.settings.text("code_font"),
            picture: self.appearance.picture.is_some(),
        }
    }

    /// Applies the look if something about it changed.
    pub(crate) fn refresh_look(&mut self, cx: &mut Context<Self>) {
        let look = self.look();
        if self.appearance.applied.as_ref() == Some(&look) {
            return;
        }
        match crate::theme::apply(cx, &look) {
            Ok(theme) => self.appearance.theme = theme,
            Err(e) => {
                self.ext_notice = format!("Theme: {e}");
                let plain = Look {
                    extension: None,
                    ..look.clone()
                };
                if let Ok(theme) = crate::theme::apply(cx, &plain) {
                    self.appearance.theme = theme;
                }
            }
        }
        self.appearance.applied = Some(look);
        cx.refresh_windows();
        cx.notify();
    }

    /// Loads the picture the user chose earlier. Called once at startup.
    pub(crate) fn load_background_picture(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.appearance.picture_path.clone() {
            self.read_background_picture(path, false, cx);
        }
    }

    /// Shows the picture at `path`; with `keep`, also from the next start on.
    fn read_background_picture(&mut self, path: PathBuf, keep: bool, cx: &mut Context<Self>) {
        let play = self.appearance.moves;
        self.appearance.reading = Some(cx.spawn(async move |this, cx| {
            let p = path.clone();
            let read = cx
                .background_spawn(async move { read_picture(&p, play) })
                .await;
            this.update(cx, |this, cx| {
                let a = &mut this.appearance;
                match read {
                    // Removed or replaced while it was being read.
                    Ok(_) if !keep && a.picture_path.as_ref() != Some(&path) => return,
                    Ok(image) => {
                        a.picture = Some(image);
                        a.player = None;
                        a.notice.clear();
                        if keep {
                            let _ = this.db.set_setting(PICTURE_KEY, &path.to_string_lossy());
                            a.picture_path = Some(path);
                        }
                    }
                    Err(e) => {
                        a.notice = format!("Could not use {}: {e}", super::files::file_name(&path))
                    }
                }
                this.play_background(cx);
                this.refresh_look(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// An animation rests while the user is in another window.
    pub(crate) fn background_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.appearance.window_active = active;
        self.play_background(cx);
    }

    /// Starts or stops the animation, whichever is right now.
    fn play_background(&mut self, cx: &mut Context<Self>) {
        let a = &mut self.appearance;
        if !a.window_active || cx.reduce_motion() || a.frame_wait().is_none() {
            a.player = None;
            return;
        }
        if a.player.is_some() {
            return;
        }
        a.player = Some(cx.spawn(async move |this, cx| {
            while let Ok(Some(wait)) = this.update(cx, |this, _| this.appearance.frame_wait()) {
                cx.background_executor().timer(wait).await;
                let shown = this.update(cx, |this, cx| {
                    if let Some(Picture::Moving(m)) = &mut this.appearance.picture {
                        m.advance();
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    break;
                }
            }
        }));
    }

    fn set_background_moves(&mut self, on: bool, cx: &mut Context<Self>) {
        self.appearance.moves = on;
        let _ = self.db.set_setting(MOVES_KEY, if on { "1" } else { "0" });
        // Read again: without playing, only the first frame is kept in memory.
        self.load_background_picture(cx);
        cx.notify();
    }

    fn pick_background_picture(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as background".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = rx.await.ok().and_then(Result::ok).flatten();
            if let Some(path) = picked.and_then(|l| l.into_iter().next()) {
                this.update(cx, |this, cx| this.read_background_picture(path, true, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn remove_background_picture(&mut self, cx: &mut Context<Self>) {
        let _ = self.db.set_setting(PICTURE_KEY, "");
        self.appearance.picture = None;
        self.appearance.reading = None;
        self.appearance.player = None;
        self.appearance.picture_path = None;
        self.appearance.notice.clear();
        self.refresh_look(cx);
        cx.notify();
    }

    fn step_strength(&mut self, by: i64, cx: &mut Context<Self>) {
        let a = &mut self.appearance;
        a.strength = (a.strength + by).clamp(5, 100);
        let _ = self.db.set_setting(STRENGTH_KEY, &a.strength.to_string());
        cx.notify();
    }

    pub(crate) fn view_background_picture(&self) -> Option<AnyElement> {
        let image: ImageSource = match self.appearance.picture.as_ref()? {
            Picture::Still(image) => image.clone().into(),
            Picture::Moving(m) => m.image().into(),
        };
        Some(
            img(image)
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Cover)
                .opacity(self.appearance.strength as f32 / 100.)
                .into_any_element(),
        )
    }

    // ---- colors ----

    /// Sets a color, or takes the user's change back with `None`.
    fn set_color(&mut self, id: &str, color: Option<Hsla>, cx: &mut Context<Self>) {
        let a = &mut self.appearance;
        let now = colors::current(&a.theme, id).map(colors::hex);
        if color.is_some() && color.map(colors::hex) == now {
            return;
        }
        match color {
            Some(c) => a.colors.insert(id.to_string(), colors::hex(c)),
            None => a.colors.remove(id),
        };
        // Dragging a slider changes it many times a second: saved once it rests.
        a.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            this.update(cx, |this, _| this.save_colors()).ok();
        }));
        self.refresh_look(cx);
    }

    /// Writes the colors if a change is still waiting for that (also when the app closes).
    pub(crate) fn save_colors(&mut self) {
        if self.appearance.save.take().is_some() {
            let json = serde_json::to_string(&self.appearance.colors).unwrap_or_default();
            let _ = self.db.set_setting(COLORS_KEY, &json);
        }
    }

    fn pick_color(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let now = colors::current(&self.appearance.theme, &id).unwrap_or_default();
        let state = cx.new(|cx| ColorPickerState::new(window, cx).default_value(now));
        state.update(cx, |s, cx| s.set_open(true, cx));
        let changed = id.clone();
        let sub = cx.subscribe(&state, move |this, _, ev: &ColorPickerEvent, cx| {
            let ColorPickerEvent::Change(color) = ev;
            if color.is_some() {
                this.set_color(&changed, *color, cx);
            }
        });
        self.appearance.picking = Some(Picking {
            id,
            state,
            _sub: sub,
        });
        cx.notify();
    }

    fn reset_color(&mut self, id: &str, cx: &mut Context<Self>) {
        self.appearance.picking = None;
        self.set_color(id, None, cx);
    }

    fn reset_colors(&mut self, cx: &mut Context<Self>) {
        self.appearance.picking = None;
        self.appearance.colors.clear();
        self.appearance.save = Some(Task::ready(()));
        self.save_colors();
        self.refresh_look(cx);
    }

    /// The theme chooser.
    pub(crate) fn theme_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let known = themes::chosen(&self.theme_choice).is_some()
            || self
                .appearance
                .applied
                .as_ref()
                .is_some_and(|l| l.extension.is_some());
        let mut tiles = div().flex().flex_wrap().gap_3().child(self.theme_tile(
            "theme-default".into(),
            "Sennit Dark",
            String::new(),
            !known,
            themes::default_color,
            cx,
        ));
        for p in themes::all() {
            let choice = p.choice();
            let selected = self.theme_choice == choice;
            let id = format!("theme-{}", p.id);
            let color = |id: &str| Preset::color(p, id);
            tiles = tiles.child(self.theme_tile(id.into(), &p.name, choice, selected, color, cx));
        }
        let mut card = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().child(heading("Theme")).child(quiet(
                    "Colors the whole app: windows, code and terminal. You can still change every color below.",
                    &theme,
                )),
            )
            .child(tiles);
        if !self.ext.themes.is_empty() {
            let mut row = div().flex().flex_wrap().gap_1p5();
            for (i, t) in self.ext.themes.iter().enumerate() {
                let key = format!("{}::{}", t.ext_id, t.name);
                row = row.child(widgets::chip(
                    ("theme-ext", i),
                    format!("{} · {}", t.name, t.ext_name),
                    self.theme_choice == key,
                    &theme,
                    cx.listener(move |this, _, _, cx| this.choose_theme(key.clone(), cx)),
                ));
            }
            card = card.child(quiet("From extensions", &theme)).child(row);
        }
        card = card.child(self.code_themes(cx));
        let own = self.appearance.colors.len();
        if own > 0 {
            let note = match own {
                1 => "You changed 1 color yourself. It stays on top of any theme.".to_string(),
                n => format!("You changed {n} colors yourself. They stay on top of any theme."),
            };
            card = card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(note))
                    .child(
                        Button::new("theme-pure")
                            .small()
                            .label("Remove my colors")
                            .on_click(cx.listener(|this, _, _, cx| this.reset_colors(cx))),
                    ),
            );
        }
        card.into_any_element()
    }

    fn choose_code_theme(&mut self, id: String, cx: &mut Context<Self>) {
        let _ = self.db.set_setting(CODE_KEY, &id);
        self.appearance.code = id;
        self.refresh_look(cx);
        cx.notify();
    }

    /// The chooser for the colors of code, which go with any theme.
    fn code_themes(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = self.look();
        let own = crate::theme::base(&look).unwrap_or_else(|_| crate::theme::built_in());
        let on = colors::current(&own, "editor").unwrap_or_default();
        let now = &self.appearance.code;
        let known = themes::all_code().iter().any(|c| c.id == *now);
        let of_theme = |id: &str| colors::current(&own, id).unwrap_or_default();
        let mut tiles = div().flex().flex_wrap().gap_3().child(self.code_tile(
            "",
            "Same as the theme",
            !known,
            on,
            of_theme,
            cx,
        ));
        for c in themes::all_code() {
            let color = |id: &str| match id {
                "code" => of_theme("code"),
                id => themes::code_color(c, id, on),
            };
            tiles = tiles.child(self.code_tile(&c.id, &c.name, *now == c.id, on, color, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().child(heading("Code colors")).child(quiet(
                "Only the colors of code, to go with any theme. They adjust to its background.",
                cx.theme(),
            )))
            .child(tiles)
            .into_any_element()
    }

    /// A few lines of code in a code theme's colors, with its name.
    fn code_tile(
        &self,
        id: &str,
        name: &str,
        selected: bool,
        on: Hsla,
        color: impl Fn(&str) -> Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let line = |parts: &[(&'static str, &str)]| {
            let parts: Vec<_> = parts
                .iter()
                .map(|(text, id)| div().text_color(color(id)).child(*text))
                .collect();
            div().flex().children(parts)
        };
        let picture = div()
            .w(px(128.))
            .h(px(72.))
            .flex()
            .flex_col()
            .justify_center()
            .px_2()
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(on)
            .font_family(theme.mono_font_family.clone())
            .text_size(px(10.))
            .line_height(px(15.))
            .whitespace_nowrap()
            .child(line(&[("// a price", "comment")]))
            .child(line(&[
                ("fn ", "keyword"),
                ("tea", "function"),
                ("() -> ", "code"),
                ("Cup", "type"),
            ]))
            .child(line(&[
                ("  add(", "code"),
                ("\"milk\"", "string"),
                (", ", "code"),
                ("2", "number"),
                (")", "code"),
            ]))
            .child(line(&[("  return ", "keyword"), ("self", "tag")]));
        let choice = id.to_string();
        tile(
            format!("code-theme-{id}").into(),
            picture,
            name,
            selected,
            theme,
        )
        .on_click(cx.listener(move |this, _, _, cx| this.choose_code_theme(choice.clone(), cx)))
        .into_any_element()
    }

    /// A small drawing of the app in a theme's colors, with its name.
    fn theme_tile(
        &self,
        id: SharedString,
        name: &str,
        choice: String,
        selected: bool,
        color: impl Fn(&str) -> Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let bar = |w: f32, c: Hsla| div().h(px(3.)).w(px(w)).rounded_full().bg(c);
        let line = |parts: &[(f32, &str)]| {
            let parts: Vec<_> = parts.iter().map(|(w, id)| bar(*w, color(id))).collect();
            div().flex().gap(px(3.)).children(parts)
        };
        let side = div()
            .w(px(34.))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p(px(6.))
            .bg(color("sidebar"))
            .border_r_1()
            .border_color(color("border"))
            .child(bar(20., color("text")))
            .child(bar(14., color("muted")))
            .child(bar(18., color("muted")))
            .child(bar(12., color("accent")));
        let code = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p(px(6.))
            .bg(color("editor"))
            .child(line(&[(14., "keyword"), (24., "function")]))
            .child(line(&[(8., "code"), (16., "type"), (18., "string")]))
            .child(line(&[(34., "comment")]))
            .child(line(&[(12., "keyword"), (10., "number"), (14., "code")]));
        let picture = div()
            .w(px(128.))
            .h(px(72.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(color("border"))
            .child(
                div()
                    .h(px(10.))
                    .flex()
                    .items_center()
                    .px(px(6.))
                    .bg(color("bars"))
                    .child(bar(16., color("muted"))),
            )
            .child(div().flex_1().min_h_0().flex().child(side).child(code))
            .child(
                div()
                    .h(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .px(px(6.))
                    .bg(color("terminal"))
                    .border_t_1()
                    .border_color(color("border"))
                    .child(bar(8., color("success")))
                    .child(bar(26., color("terminal_text"))),
            );
        tile(id, picture, name, selected, theme)
            .on_click(cx.listener(move |this, _, _, cx| this.choose_theme(choice.clone(), cx)))
            .into_any_element()
    }

    fn color_row(&self, id: &str, title: String, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let a = &self.appearance;
        let now = colors::current(&a.theme, id).unwrap_or_default();
        let picking = a.picking.as_ref().filter(|p| p.id == id);
        let swatch = match picking {
            Some(p) => ColorPicker::new(&p.state)
                .with_size(px(24.))
                .anchor(Anchor::TopRight)
                .into_any_element(),
            None => {
                let id = id.to_string();
                div()
                    .id(SharedString::from(format!("color-{id}")))
                    .size(px(24.))
                    .rounded_md()
                    .border_1()
                    .border_color(theme.input)
                    .bg(now)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_color(id.clone(), window, cx)
                    }))
                    .into_any_element()
            }
        };
        let reset = a.colors.contains_key(id).then(|| {
            let id = id.to_string();
            widgets::icon_button(
                SharedString::from(format!("color-reset-{id}")),
                IconName::RotateCcw,
                "Reset to the theme's color",
            )
            .xsmall()
            .on_click(cx.listener(move |this, _, _, cx| this.reset_color(&id, cx)))
        });
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(32.))
            .child(div().flex_1().min_w_0().truncate().text_sm().child(title))
            .children(reset)
            .child(
                div()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(colors::hex(now)),
            )
            .child(swatch)
            .into_any_element()
    }

    fn picture_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let a = &self.appearance;
        let name = a.picture_path.as_deref().map(super::files::file_name);
        let mut row = div().flex().flex_wrap().items_center().gap_2().child(
            Button::new("picture-pick")
                .small()
                .label(if name.is_some() {
                    "Change…"
                } else {
                    "Choose a picture…"
                })
                .on_click(cx.listener(|this, _, _, cx| this.pick_background_picture(cx))),
        );
        if let Some(name) = name {
            let step = |id: &'static str, icon, by: i64, able: bool| {
                Button::new(id)
                    .xsmall()
                    .icon(Icon::new(icon))
                    .disabled(!able)
                    .on_click(cx.listener(move |this, _, _, cx| this.step_strength(by, cx)))
            };
            row = row
                .child(
                    Button::new("picture-remove")
                        .small()
                        .label("Remove")
                        .on_click(cx.listener(|this, _, _, cx| this.remove_background_picture(cx))),
                )
                .child(div().flex_1().min_w_0().truncate().text_sm().child(name))
                .child(div().text_sm().child("Strength"))
                .child(step(
                    "picture-less",
                    IconName::Minus,
                    -STRENGTH_STEP,
                    a.strength > 5,
                ))
                .child(
                    div()
                        .w(px(44.))
                        .flex()
                        .justify_center()
                        .text_sm()
                        .child(format!("{}%", a.strength)),
                )
                .child(step(
                    "picture-more",
                    IconName::Plus,
                    STRENGTH_STEP,
                    a.strength < 100,
                ));
        }
        let mut card = widgets::card(&theme)
            .gap_2()
            .child(heading("Background picture"))
            .child(quiet(
                "Shown behind the whole window. GIF and animated WebP files move. The file stays where it is.",
                &theme,
            ))
            .child(row);
        let animated = |p: &Picture| p.moving().is_some_and(|m| m.animated);
        if a.picture.as_ref().is_some_and(animated) {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child("Play animation"))
                            .child(quiet(
                                "Uses more power than a still picture. Rests while you are in another window.",
                                &theme,
                            )),
                    )
                    .child(
                        Switch::new("picture-moves")
                            .checked(a.moves)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.set_background_moves(*on, cx)
                            })),
                    ),
            );
        }
        if !a.notice.is_empty() {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(a.notice.clone()),
            );
        }
        card.into_any_element()
    }

    /// The cards of the Appearance tab under its plain settings; with a filter, only the
    /// ones with a match.
    pub(crate) fn color_cards(
        &mut self,
        filter: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let f = filter.trim().to_lowercase();
        let hit = |text: &str| text.to_lowercase().contains(&f);
        let everything = f.is_empty() || hit("color theme appearance") || hit("colour");
        let mut out = Vec::new();
        if everything || hit("background picture image wallpaper gif animation") {
            out.push(self.picture_card(cx));
        }
        for group in GROUPS {
            let list: Vec<&Entry> = ENTRIES
                .iter()
                .filter(|e| e.group == *group && (everything || hit(e.title) || hit(group)))
                .collect();
            if list.is_empty() {
                continue;
            }
            let mut card = widgets::card(&theme).gap_1().child(heading(group));
            for e in list {
                card = card.child(self.color_row(e.id, e.title.to_string(), cx));
            }
            out.push(card.into_any_element());
        }
        if everything {
            out.push(self.all_colors_card(cx));
        }
        out
    }

    fn all_colors_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let a = &self.appearance;
        let mut card = widgets::card(&theme)
            .gap_1()
            .child(heading("Every single color"))
            .child(quiet(
                "For fine-tuning. A color set here wins over the ones above.",
                &theme,
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .py_1()
                    .child(
                        Button::new("colors-all")
                            .small()
                            .label(if a.show_all { "Hide" } else { "Show all" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.appearance.show_all = !this.appearance.show_all;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("colors-reset")
                            .small()
                            .label("Reset all colors")
                            .disabled(a.colors.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.reset_colors(cx))),
                    ),
            );
        if a.show_all {
            for key in colors::all_keys(&a.theme) {
                let title = colors::key_title(&key);
                card = card.child(self.color_row(&key, title, cx));
            }
        }
        card.into_any_element()
    }
}

/// A picture to choose, with its name below.
fn tile(
    id: SharedString,
    picture: Div,
    name: &str,
    selected: bool,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .p_1()
        .rounded_lg()
        .border_2()
        .cursor_pointer()
        .border_color(if selected {
            theme.primary
        } else {
            gpui_kit::transparent_black()
        })
        .hover(|d| d.bg(theme.list_hover))
        .child(picture)
        .child(
            div()
                .text_xs()
                .text_color(if selected {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .child(name.to_string()),
        )
}

fn heading(text: &'static str) -> Div {
    div().text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

fn quiet(text: &'static str, theme: &Theme) -> Div {
    div()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(text)
}

/// The palette command is the way back when the colors chosen cannot be read any more.
pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &ResetAppearance, _, cx| {
        this.reset_colors(cx);
        this.choose_theme(String::new(), cx);
        this.choose_code_theme(String::new(), cx);
        this.remove_background_picture(cx);
    }))
}
