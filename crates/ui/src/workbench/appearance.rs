//! Settings > Appearance: the user's own colors and background picture.
use super::Workbench;
use crate::colors::{self, Colors, Entry, ENTRIES, GROUPS};
use crate::theme::Look;
use crate::widgets;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::*;
use gpui_kit::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::Db;

actions!(appearance, [ResetAppearance]);

const COLORS_KEY: &str = "custom_colors";
const PICTURE_KEY: &str = "background_picture";
const STRENGTH_KEY: &str = "background_strength";
/// Limits for a background picture: file size, and pixels per side (what graphics cards take).
const PICTURE_BYTES: u64 = 40 * 1024 * 1024;
const PICTURE_SIDE: u32 = 8192;
const STRENGTH_STEP: i64 = 5;

#[derive(Default)]
pub(crate) struct Appearance {
    colors: Colors,
    picture_path: Option<PathBuf>,
    picture: Option<Arc<Image>>,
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
            picture_path: (!path.is_empty()).then(|| path.into()),
            strength: get(STRENGTH_KEY).parse().unwrap_or(30).clamp(5, 100),
            ..Default::default()
        }
    }
}

/// Reads a background picture.
fn read_picture(path: &Path) -> Result<Arc<Image>, String> {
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
    // An animation would redraw the whole window all the time.
    if file.image.format == ImageFormat::Gif {
        return Err("GIF files can't be used. Pick a PNG, JPEG or WebP picture.".into());
    }
    Ok(file.image)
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
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let read = cx.background_spawn(async move { read_picture(&p) }).await;
            this.update(cx, |this, cx| {
                let a = &mut this.appearance;
                match read {
                    // Removed or replaced while it was being read.
                    Ok(_) if !keep && a.picture_path.as_ref() != Some(&path) => return,
                    Ok(image) => {
                        a.picture = Some(image);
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
                this.refresh_look(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        let image = self.appearance.picture.clone()?;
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
                "Shown behind the whole window. The file stays where it is.",
                &theme,
            ))
            .child(row);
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
        if everything || hit("background picture image wallpaper") {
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
        this.remove_background_picture(cx);
    }))
}
