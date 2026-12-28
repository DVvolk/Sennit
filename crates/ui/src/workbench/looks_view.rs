//! Settings > Appearance: saved looks (`crate::looks`), and a look of its own for one project.
use super::appearance::{self, heading, quiet};
use super::Workbench;
use crate::colors;
use crate::looks::{self, SavedLook};
use crate::shape::Corners as _;
use crate::themes;
use crate::widgets;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use store::Db;

const KEY: &str = "looks";

#[derive(Default)]
pub(crate) struct Looks {
    list: Vec<SavedLook>,
    name: Option<Entity<InputState>>,
    /// How it was before a look was applied, to go back to.
    before: Option<Box<SavedLook>>,
    notice: String,
}

impl Looks {
    pub(crate) fn load(db: &Db) -> Self {
        let saved = db.get_setting(KEY).ok().flatten().unwrap_or_default();
        Self {
            list: looks::load(&saved),
            ..Default::default()
        }
    }
}

/// What one project looks like next to the others.
#[derive(Default, Clone, PartialEq, Debug)]
pub(crate) struct ProjectLook {
    /// A theme as it is saved in the setting `theme`; `None` is the one of the app.
    pub theme: Option<String>,
    /// Which color of the theme is the accent (`ACCENTS`).
    pub accent: Option<String>,
}

/// Every theme has these, so they fit whichever is on.
const ACCENTS: &[&str] = &[
    "function", "info", "string", "success", "warning", "number", "danger", "keyword",
];

impl ProjectLook {
    pub(crate) fn parse(saved: &str) -> Self {
        let v: Value = serde_json::from_str(saved).unwrap_or_default();
        let text = |key: &str| v[key].as_str().map(str::to_owned);
        Self {
            theme: text("theme"),
            accent: text("accent").filter(|a| ACCENTS.contains(&a.as_str())),
        }
    }

    fn to_json(&self) -> String {
        if *self == Self::default() {
            return String::new();
        }
        json!({"theme": self.theme, "accent": self.accent}).to_string()
    }
}

fn project_key(project: &str) -> String {
    format!("project_look:{project}")
}

/// Puts the picture of an imported look into `dir`, named after its contents.
fn keep_picture(dir: &Path, bytes: Vec<u8>) -> Result<PathBuf, String> {
    let hash = Sha256::digest(&bytes);
    let name: String = hash.iter().take(12).map(|b| format!("{b:02x}")).collect();
    let file = appearance::usable_picture(bytes)?;
    let path = dir.join(format!("{name}.{}", file.image.format.extension()));
    std::fs::create_dir_all(dir)
        .and_then(|_| std::fs::write(&path, &file.image.bytes))
        .map_err(|e| format!("Could not store the picture: {e}"))?;
    Ok(path)
}

fn read_look(path: &Path, pictures: &Path) -> Result<SavedLook, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > looks::FILE_BYTES {
        return Err("The file is too large.".into());
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let (mut look, picture) = SavedLook::from_file(&text)?;
    if let Some(bytes) = picture {
        let kept = keep_picture(pictures, bytes)?;
        look.picture = Some(kept.to_string_lossy().into_owned());
    }
    Ok(look)
}

impl Workbench {
    fn save_looks(&mut self, cx: &mut Context<Self>) {
        let _ = self.db.set_setting(KEY, &looks::save(&self.looks.list));
        cx.notify();
    }

    fn save_look_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.looks.name.clone() else {
            return;
        };
        let typed = looks::clean_name(&input.read(cx).value());
        let name = if typed.is_empty() { "My look" } else { &typed };
        let name = looks::free_name(&self.looks.list, name);
        let look = self.capture_look(name);
        self.looks.list.push(look);
        self.looks.notice.clear();
        input.update(cx, |s, cx| s.set_value("", window, cx));
        self.save_looks(cx);
    }

    fn use_look(&mut self, look: SavedLook, window: &mut Window, cx: &mut Context<Self>) {
        self.looks.before = Some(Box::new(self.capture_look("Before".into())));
        self.apply_saved_look(&look, window, cx);
    }

    fn undo_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(look) = self.looks.before.take() {
            self.apply_saved_look(&look, window, cx);
        }
    }

    fn apply_saved_look(&mut self, look: &SavedLook, window: &mut Window, cx: &mut Context<Self>) {
        for (key, value) in &look.settings {
            self.settings.set(&self.db, key, value);
            // Made again with the new text when the page is drawn.
            self.settings_inputs.remove(key.as_str());
        }
        let missing = [&look.theme, &look.theme_light, &look.theme_dark]
            .into_iter()
            .any(|t| t.contains("::") && !self.theme_exists(t));
        self.looks.notice = if missing {
            "This look uses a theme from an extension that is not installed here.".into()
        } else {
            String::new()
        };
        self.take_look(look, cx);
        self.apply_settings(window, cx);
    }

    fn delete_look(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.looks.list.len() {
            return;
        }
        let gone = self.looks.list.remove(i);
        self.save_looks(cx);
        // A picture that came with an imported look goes with the last one that uses it.
        let Some(path) = gone.picture else { return };
        let used = |l: &SavedLook| l.picture.as_ref() == Some(&path);
        let in_use = self.looks.list.iter().any(used)
            || self.looks.before.as_deref().is_some_and(used)
            || used(&self.capture_look(String::new()));
        let path = PathBuf::from(path);
        if !in_use && path.starts_with(self.pictures_dir()) {
            cx.background_spawn(async move { std::fs::remove_file(path).ok() })
                .detach();
        }
    }

    fn pictures_dir(&self) -> PathBuf {
        self.root.join("backgrounds")
    }

    fn export_look(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(look) = self.looks.list.get(i).cloned() else {
            return;
        };
        let dir = std::env::home_dir().unwrap_or_else(|| self.root.clone());
        let rx = cx.prompt_for_new_path(&dir, Some(&looks::file_name(&look.name)));
        cx.spawn(async move |this, cx| {
            let notice = match rx.await {
                Ok(Ok(Some(path))) => {
                    let to = path.clone();
                    let written = cx
                        .background_spawn(async move {
                            let picture = match &look.picture {
                                Some(p) => Some(
                                    std::fs::read(p)
                                        .map_err(|e| format!("its picture cannot be read: {e}"))?,
                                ),
                                None => None,
                            };
                            std::fs::write(&to, look.to_file(picture.as_deref()))
                                .map_err(|e| e.to_string())
                        })
                        .await;
                    match written {
                        Ok(()) => format!("Saved as {}.", path.display()),
                        Err(e) => format!("Could not export the look: {e}"),
                    }
                }
                Ok(Err(_)) => "The system's file dialog is not available.".into(),
                _ => return,
            };
            this.update(cx, |this, cx| {
                this.looks.notice = notice;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn pick_look_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = rx.await.ok().and_then(Result::ok).flatten();
            if let Some(path) = picked.and_then(|l| l.into_iter().next()) {
                this.update(cx, |this, cx| this.import_look(path, cx)).ok();
            }
        })
        .detach();
    }

    /// Adds the look in a file to the list. It is not applied until the user does so.
    pub(crate) fn import_look(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let pictures = self.pictures_dir();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move { read_look(&path, &pictures) })
                .await;
            this.update(cx, |this, cx| match read {
                Ok(mut look) => {
                    look.name = looks::free_name(&this.looks.list, &look.name);
                    this.looks.notice = format!("Added “{}”. Press Use to see it.", look.name);
                    this.looks.list.push(look);
                    this.save_looks(cx);
                }
                Err(e) => {
                    this.looks.notice = format!("Could not import the look: {e}");
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn looks_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let input = self
            .looks
            .name
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    InputState::new(window, cx).placeholder("Name for the look you have now")
                })
            })
            .clone();
        let theme = cx.theme().clone();
        let mut card = widgets::card(&theme)
            .gap_2()
            .child(div().child(heading("Your looks")).child(quiet(
                "A look is the theme, your own colors, fonts, shapes and the background picture together. Export one to use it on another computer.",
                &theme,
            )));
        for (i, l) in self.looks.list.iter().enumerate() {
            let use_it = l.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(30.))
                    .child(self.look_swatches(l, &theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(l.name.clone()),
                    )
                    .child(Button::new(("look-use", i)).xsmall().label("Use").on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.use_look(use_it.clone(), window, cx)
                        }),
                    ))
                    .child(
                        Button::new(("look-export", i))
                            .xsmall()
                            .ghost()
                            .label("Export…")
                            .on_click(cx.listener(move |this, _, _, cx| this.export_look(i, cx))),
                    )
                    .child(
                        widgets::icon_button(
                            ("look-delete", i),
                            IconName::Trash,
                            "Delete this look",
                        )
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| this.delete_look(i, cx))),
                    ),
            );
        }
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&input).small()))
                .child(
                    Button::new("look-save")
                        .small()
                        .label("Save look")
                        .on_click(cx.listener(|this, _, window, cx| this.save_look_as(window, cx))),
                )
                .child(
                    Button::new("look-import")
                        .small()
                        .label("Import…")
                        .on_click(cx.listener(|this, _, _, cx| this.pick_look_file(cx))),
                )
                .when(self.looks.before.is_some(), |d| {
                    d.child(
                        Button::new("look-undo")
                            .small()
                            .label("Back to how it was")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.undo_look(window, cx)),
                            ),
                    )
                }),
        );
        if !self.looks.notice.is_empty() {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.looks.notice.clone()),
            );
        }
        card.into_any_element()
    }

    /// The main colors of a look, to tell them apart.
    fn look_swatches(&self, look: &SavedLook, theme: &Theme) -> AnyElement {
        let base = self
            .theme_json(&look.theme)
            .map(|t| colors::apply(&t, &look.colors))
            .unwrap_or_default();
        let part = |id: &str| {
            div()
                .w(px(10.))
                .h_full()
                .bg(colors::current(&base, id).unwrap_or(theme.muted))
        };
        div()
            .flex()
            .flex_none()
            .h(px(18.))
            .overflow_hidden()
            .corners_sm()
            .border_1()
            .border_color(theme.border)
            .children(["window", "sidebar", "text", "accent"].map(part))
            .into_any_element()
    }

    // ---- the look of one project ----

    /// Reads the look of the project that is open now. Called whenever that changes.
    pub(crate) fn load_project_look(&mut self, cx: &mut Context<Self>) {
        let saved = self
            .project()
            .and_then(|p| self.db.get_setting(&project_key(&p)).ok().flatten())
            .unwrap_or_default();
        self.project_look = ProjectLook::parse(&saved);
        self.refresh_look(cx);
    }

    fn change_project_look(&mut self, new: ProjectLook, cx: &mut Context<Self>) {
        let Some(project) = self.project() else {
            return;
        };
        let _ = self.db.set_setting(&project_key(&project), &new.to_json());
        self.project_look = new;
        self.refresh_look(cx);
        cx.notify();
    }

    /// Nothing without an open project.
    pub(super) fn project_look_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let project = self.project()?;
        let theme = cx.theme().clone();
        let now = self.project_look.clone();
        let mut themes: Vec<(Option<String>, String)> = vec![
            (None, "Same as everywhere".into()),
            (Some(String::new()), "Sennit Dark".into()),
        ];
        themes.extend(
            themes::all()
                .iter()
                .map(|p| (Some(p.choice()), p.name.clone())),
        );
        themes.extend(self.ext.themes.iter().map(|t| {
            let choice = format!("{}::{}", t.ext_id, t.name);
            (Some(choice), format!("{} · {}", t.name, t.ext_name))
        }));
        let label = themes
            .iter()
            .find(|(c, _)| *c == now.theme)
            .map_or_else(|| "Theme that is not installed".into(), |(_, n)| n.clone());
        let me = cx.entity().downgrade();
        let menu_now = now.clone();
        let pick = Button::new("project-theme")
            .small()
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                themes.iter().fold(menu, |menu, (choice, name)| {
                    let (me, choice, now) = (me.clone(), choice.clone(), menu_now.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(choice == now.theme)
                            .on_click(move |_, _, cx| {
                                let new = ProjectLook {
                                    theme: choice.clone(),
                                    ..now.clone()
                                };
                                me.update(cx, |this, cx| this.change_project_look(new, cx))
                                    .ok();
                            }),
                    )
                })
            });
        let base = self.theme_json(&self.theme_in_use()).unwrap_or_default();
        let mut row = div().flex().items_center().gap_2().child(widgets::chip(
            "project-accent-none",
            "Same as everywhere",
            now.accent.is_none(),
            &theme,
            {
                let new = ProjectLook {
                    accent: None,
                    ..now.clone()
                };
                cx.listener(move |this, _, _, cx| this.change_project_look(new.clone(), cx))
            },
        ));
        for id in ACCENTS {
            let new = ProjectLook {
                accent: Some(id.to_string()),
                ..now.clone()
            };
            row = row.child(
                appearance::swatch(
                    SharedString::from(format!("project-accent-{id}")),
                    colors::current(&base, id).unwrap_or_default(),
                    now.accent.as_deref() == Some(id),
                    &theme,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.change_project_look(new.clone(), cx)),
                ),
            );
        }
        let line = |title: &'static str| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().w(px(60.)).text_sm().child(title))
        };
        Some(
            widgets::card(&theme)
                .gap_2()
                .child(
                    div()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("Only for {}", super::project::label(&project))),
                        )
                        .child(quiet(
                            "Give this project its own theme or accent color, to tell its window from the others.",
                            &theme,
                        )),
                )
                .child(line("Theme").child(pick))
                .child(line("Accent").child(row))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_project_look_survives_saving_and_nothing_is_saved_for_none() {
        let look = ProjectLook {
            theme: Some(String::new()),
            accent: Some("warning".into()),
        };
        assert_eq!(ProjectLook::parse(&look.to_json()), look);
        assert_eq!(ProjectLook::default().to_json(), "");
        assert_eq!(ProjectLook::parse(""), ProjectLook::default());
        assert_eq!(ProjectLook::parse(r#"{"accent":"window"}"#).accent, None);
    }

    #[core::prelude::v1::test]
    fn every_theme_has_the_accents() {
        for p in themes::all() {
            for id in ACCENTS {
                assert!(colors::current(&p.theme(), id).is_some(), "{} {id}", p.id);
            }
        }
        for id in ACCENTS {
            assert!(
                colors::current(&crate::theme::built_in(), id).is_some(),
                "{id}"
            );
        }
    }

    #[core::prelude::v1::test]
    fn only_real_pictures_are_kept() {
        let dir = std::env::temp_dir().join(format!("sennit-look-{}", std::process::id()));
        assert!(keep_picture(&dir, b"#!/bin/sh".to_vec()).is_err());
        assert!(!dir.exists());
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let path = keep_picture(&dir, png.into_inner()).unwrap();
        assert_eq!(path.parent(), Some(dir.as_path()));
        assert_eq!(path.extension().unwrap(), "png");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
