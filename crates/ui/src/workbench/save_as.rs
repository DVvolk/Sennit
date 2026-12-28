//! Untitled files and Save As: a small box that asks for the path, for folders on this
//! computer and on a server. An existing file is replaced only after asking.
use super::files::file_name;
use super::{Screen, SidePane, Workbench};
use crate::bridge;
use crate::encoding::Encoding;
use crate::indent::FileStyle;
use crate::shape::Corners as _;
use crate::untitled;
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

actions!(save_as, [NewUntitledFile, SaveAs]);

/// The Save As box while it is open.
pub(crate) struct SaveBox {
    input: Entity<InputState>,
    /// The editor of the tab to save.
    tab: EntityId,
    /// Why it did not work.
    note: Option<String>,
    /// This file exists: waiting for the user to say that it may be replaced.
    replace: Option<PathBuf>,
    busy: bool,
    _sub: Subscription,
}

/// What became of writing the file.
enum Written {
    Done(Option<remote::FileStamp>, FileStyle),
    Exists,
}

async fn write(
    remote: Option<Arc<remote::Session>>,
    path: &Path,
    text: &str,
    bytes: &[u8],
    replace: bool,
) -> Result<Written, String> {
    if let Some(r) = remote {
        let p = path.to_string_lossy();
        let res = if replace {
            r.write_file(&p, bytes, None).await
        } else {
            r.write_new_file(&p, bytes).await
        };
        return match res {
            Ok(stamp) => Ok(Written::Done(Some(stamp), crate::indent::detect(text))),
            Err(remote::RemoteError::Exists) => Ok(Written::Exists),
            Err(e) => Err(e.to_string()),
        };
    }
    let res = if replace {
        crate::workspace::save_bytes(path, bytes).await
    } else {
        crate::workspace::create_with(path, bytes).await
    };
    match res {
        Ok(()) => Ok(Written::Done(None, FileStyle::of(path, text))),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && !path.is_dir() => {
            Ok(Written::Exists)
        }
        Err(_) if path.is_dir() => Err("That is a folder. Add a file name.".into()),
        Err(_) if path.parent().is_some_and(|d| !d.is_dir()) => {
            Err("There is no such folder.".into())
        }
        Err(e) => Err(e.to_string()),
    }
}

impl Workbench {
    pub(crate) fn new_untitled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Workbench;
        self.leave_agent_view(cx);
        let path = untitled::free_name(|n| self.tabs.iter().any(|t| t.path == n));
        let empty = super::files::Opened::Text(String::new(), Encoding::Utf8, FileStyle::default());
        self.add_tab(path, empty, None, false, window, cx);
        if let Some(t) = self.tabs.get(self.active) {
            t.editor.clone().update(cx, |e, cx| e.focus(window, cx));
        }
    }

    /// Asks where to save tab `i`.
    pub(crate) fn open_save_as(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(i) else { return };
        if t.image.is_some() {
            self.info_notice = "Images cannot be saved under another name here.".into();
            cx.notify();
            return;
        }
        let shown = if untitled::is_untitled(&t.path) {
            self.save_base().join(&t.path)
        } else {
            t.path.clone()
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Path of the new file"));
        fill(&input, &shown, window, cx);
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                // Not an answer to "replace it?": that would be one key press too easy.
                InputEvent::PressEnter { .. }
                    if this.save_as.as_ref().is_some_and(|b| b.replace.is_none()) =>
                {
                    this.confirm_save_as(false, window, cx)
                }
                InputEvent::Change => {
                    if let Some(b) = &mut this.save_as {
                        b.note = None;
                        b.replace = None;
                        cx.notify();
                    }
                }
                _ => {}
            },
        );
        self.save_as = Some(SaveBox {
            input,
            tab: t.editor.entity_id(),
            note: None,
            replace: None,
            busy: false,
            _sub: sub,
        });
        cx.notify();
    }

    fn save_base(&self) -> PathBuf {
        let home = || std::env::home_dir().unwrap_or_default();
        self.workspace.clone().unwrap_or_else(home)
    }

    fn host_label(&self) -> Option<String> {
        self.remote.as_ref().map(|r| r.label())
    }

    fn close_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.save_as.take() else { return };
        if let Some(t) = self.tabs.iter().find(|t| t.editor.entity_id() == b.tab) {
            t.in_use().clone().update(cx, |e, cx| e.focus(window, cx));
        }
        cx.notify();
    }

    fn save_as_failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.flag_if_lost(&why);
        match &mut self.save_as {
            Some(b) => {
                b.busy = false;
                b.replace = None;
                b.note = Some(why);
            }
            None => self.editor_notice = format!("Could not save: {why}"),
        }
        cx.notify();
    }

    /// The system's own dialog, to pick the place; the box then shows it.
    fn browse_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = &self.save_as else { return };
        let home = std::env::home_dir().unwrap_or_default();
        let typed = b.input.read(cx).value();
        let now = untitled::save_path(&typed, &self.save_base(), &home).ok();
        let dir = now.as_deref().and_then(Path::parent);
        let dir = dir.map_or_else(|| self.save_base(), Path::to_path_buf);
        let rx = cx.prompt_for_new_path(&dir, now.as_deref().map(file_name).as_deref());
        let input = b.input.clone();
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(path))) => fill(&input, &path, window, cx),
                Ok(Err(_)) => this.save_as_failed(
                    "The system's file dialog is not available. Type the path instead.".into(),
                    cx,
                ),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Saves to the path in the box. `replace`: the user agreed to replace the file there.
    fn confirm_save_as(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.save_base();
        let Some(b) = self.save_as.as_mut().filter(|b| !b.busy) else {
            return;
        };
        let (id, agreed) = (b.tab, b.replace.take().filter(|_| replace));
        if replace && agreed.is_none() {
            return;
        }
        b.busy = true;
        b.note = None;
        let typed = b.input.read(cx).value().to_string();
        let remote = self.remote.clone();
        cx.spawn_in(window, async move |this, cx| {
            // Only a server has to be asked for its home folder.
            let home = match remote.clone().filter(|_| typed.trim().starts_with("~/")) {
                Some(r) => bridge::run(async move { r.home().await.map_err(|e| e.to_string()) })
                    .await
                    .and_then(|r| r)
                    .map(PathBuf::from),
                None => Ok(std::env::home_dir().unwrap_or_default()),
            };
            let path = match agreed.clone() {
                Some(p) => Ok(p),
                None => home.and_then(|h| untitled::save_path(&typed, &base, &h)),
            };
            this.update_in(cx, |this, window, cx| match path {
                Ok(path) => this.write_save_as(id, path, agreed.is_some(), remote, window, cx),
                Err(e) => this.save_as_failed(e, cx),
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn write_save_as(
        &mut self,
        id: EntityId,
        path: PathBuf,
        replace: bool,
        remote: Option<Arc<remote::Session>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.tabs.iter().position(|t| t.editor.entity_id() == id) else {
            // Its tab was closed meanwhile.
            self.save_as = None;
            return;
        };
        let host = remote.as_ref().map(|r| r.label());
        if host != self.host_label() {
            return self.save_as_failed("Another folder was opened meanwhile.".into(), cx);
        }
        if self.tabs[i].path == path {
            self.close_save_as(window, cx);
            return self.save_tab(i, false, window, cx);
        }
        if self.tabs[i].saving {
            return self.save_as_failed("The file is still being saved. Try again.".into(), cx);
        }
        if self.tabs.iter().any(|t| t.path == path && t.dirty) {
            let why = "That file is open and has unsaved changes. Save or close it first.";
            return self.save_as_failed(why.into(), cx);
        }
        let t = &self.tabs[i];
        let text = self.tidied(&t.editor.read(cx).value(), &t.style);
        let t = &mut self.tabs[i];
        let bytes = match crate::encoding::encode(&text, t.encoding) {
            Ok(b) => b,
            Err(c) => {
                let why = format!("{} can't store the character “{c}”.", t.encoding.label());
                return self.save_as_failed(why, cx);
            }
        };
        t.saving = true;
        let gen = t.edit_gen;
        cx.spawn_in(window, async move |this, cx| {
            let (p, body) = (path.clone(), text.clone());
            let res = bridge::run(async move { write(remote, &p, &body, &bytes, replace).await })
                .await
                .and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                let at = this.tabs.iter().position(|t| t.editor.entity_id() == id);
                if let Some(i) = at {
                    this.tabs[i].saving = false;
                    this.tabs[i].save_after = false;
                }
                match (res, at) {
                    // Another folder was opened meanwhile: its tab is not that file.
                    (Ok(Written::Done(..)), _) if this.host_label() != host => this.save_as = None,
                    (Ok(Written::Done(stamp, style)), Some(_)) => {
                        this.saved_as(id, path, text, gen, stamp, style, window, cx)
                    }
                    (Ok(Written::Done(..)), None) => this.save_as = None,
                    (Ok(Written::Exists), _) => {
                        if let Some(b) = &mut this.save_as {
                            b.busy = false;
                            b.replace = Some(path);
                        }
                    }
                    (Err(e), _) => this.save_as_failed(e, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The tab's text is in `path` now: the tab becomes that file.
    #[allow(clippy::too_many_arguments)]
    fn saved_as(
        &mut self,
        id: EntityId,
        path: PathBuf,
        text: String,
        gen: u64,
        stamp: Option<remote::FileStamp>,
        style: FileStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // It was open too, without unsaved edits, and has just been replaced.
        if let Some(old) = self.tabs.iter().position(|t| t.path == path) {
            if self.tabs[old].dirty {
                // Edited while it was replaced: that text goes on as an untitled file.
                let name = untitled::free_name(|n| self.tabs.iter().any(|t| t.path == n));
                let e = self.tabs[old].editor.entity_id();
                self.lsp_closed(&path, e);
                self.tabs[old].path = name;
            } else {
                self.forget_tab(old, cx);
            }
        }
        let Some(i) = self.tabs.iter().position(|t| t.editor.entity_id() == id) else {
            return;
        };
        let old = std::mem::replace(&mut self.tabs[i].path, path.clone());
        self.lsp_closed(&old, id);
        self.lsp.diagnostics.remove(&old);
        match &mut self.side_pane {
            Some(SidePane::Tab(p) | SidePane::Preview(p)) if *p == old => *p = path.clone(),
            _ => {}
        }
        // Typed while it was being written: not saved yet.
        let unchanged = self.tabs[i].edit_gen == gen;
        if unchanged && self.tabs[i].editor.read(cx).value().as_ref() != text.as_str() {
            self.show_saved(i, text, window, cx);
        }
        let t = &mut self.tabs[i];
        t.dirty = !unchanged;
        t.preview = false;
        t.stamp = stamp;
        t.disk = None;
        t.disk_seen = false;
        t.style = style;
        t.gutter_key = None;
        t.marks.borrow_mut().clear();
        let lang = crate::workspace::language_name(&path);
        for e in self.editors_of(&path) {
            e.update(cx, |e, cx| {
                e.lsp_mut().code_action_providers.clear();
                e.set_highlighter(lang, cx);
            });
            self.install_completions(&e, &path, cx);
        }
        self.show_diagnostics(&path, cx);
        self.reconfigure_tab(i, window, cx);
        self.lsp_sync(window, cx);
        self.wrote_file(&path, None, cx);
        if let Some(dir) = path.parent().filter(|d| self.expanded.contains(*d)) {
            self.load_dir(dir.to_path_buf(), window, cx);
        }
        self.pending_close = None;
        self.quit_armed = false;
        self.editor_notice.clear();
        self.close_save_as(window, cx);
        if !unchanged && self.settings.text("auto_save") != "off" {
            self.save_tab(i, true, window, cx);
        }
    }

    pub(crate) fn view_save_as(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = self.save_as.as_ref()?;
        let theme = cx.theme().clone();
        let tab = self.tabs.iter().find(|t| t.editor.entity_id() == b.tab)?;
        let (line, color) = match (&b.replace, &b.note) {
            (Some(p), _) => (
                format!("“{}” already exists. Replace it?", file_name(p)),
                theme.warning,
            ),
            (None, Some(note)) => (note.clone(), theme.danger),
            _ => {
                let place = match &self.remote {
                    Some(r) => format!(" It is saved on {}.", r.label()),
                    None => String::new(),
                };
                (
                    format!("Enter to save, Esc to cancel.{place}"),
                    theme.muted_foreground,
                )
            }
        };
        let local = self.remote.is_none();
        let asking = b.replace.is_some();
        Some(
            div()
                .absolute()
                .top(px(60.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .occlude()
                        .w(px(560.))
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .corners_lg()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .shadow_lg()
                        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                            this.close_save_as(window, cx)
                        }))
                        .child(
                            div()
                                .text_sm()
                                .child(format!("Save “{}” as", file_name(&tab.path))),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().min_w_0().child(Input::new(&b.input)))
                                .when(local, |d| {
                                    d.child(
                                        icon_button(
                                            "save-as-browse",
                                            IconName::FolderOpen,
                                            "Browse…",
                                        )
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.browse_save_as(window, cx)
                                            }),
                                        ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(color)
                                        .child(line),
                                )
                                .child(
                                    Button::new("save-as-cancel")
                                        .small()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_save_as(window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("save-as-ok")
                                        .small()
                                        .loading(b.busy)
                                        .map(|d| match asking {
                                            true => d.danger().label("Replace"),
                                            false => d.primary().label("Save"),
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm_save_as(asking, window, cx)
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// Puts `path` into the box with the name selected, up to its extension.
fn fill(input: &Entity<InputState>, path: &Path, window: &mut Window, cx: &mut App) {
    let text = path.to_string_lossy().into_owned();
    let name = file_name(path);
    let start = text.len().saturating_sub(name.len());
    let stem = name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len());
    input.update(cx, |s, cx| {
        s.set_value(text, window, cx);
        s.focus(window, cx);
        s.set_selected_range(start..start + stem, cx);
    });
}

/// Adds the handlers to the workbench root.
pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(
        cx.listener(|this, _: &NewUntitledFile, window, cx| this.new_untitled(window, cx)),
    )
    .on_action(cx.listener(|this, _: &SaveAs, window, cx| {
        let i = this.focused_tab(window, cx).unwrap_or(this.active);
        this.open_save_as(i, window, cx);
    }))
}
