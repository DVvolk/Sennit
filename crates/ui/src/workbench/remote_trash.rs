//! The trash of a folder on a server: what was deleted from it, to put back or delete for good.
use super::files::file_name;
use super::{own_scroll, with_scrollbar, SidebarMode, Workbench};
use crate::bridge;
use crate::shape::Corners as _;
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use remote::TrashEntry;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The most rows the panel shows; the newest come first.
const MAX_ROWS: usize = 200;

/// The open panel. It belongs to one folder on one server.
pub(crate) struct RemoteTrash {
    session: Arc<remote::Session>,
    root: PathBuf,
    /// `None` while they are being read.
    entries: Option<Vec<TrashEntry>>,
    /// The one being asked about: delete it for good?
    purge: Option<TrashEntry>,
    /// Something is being put back or deleted.
    busy: bool,
}

/// An entry's name, then when it was deleted (to the minute) and from which folder inside the
/// open one. The name gets a line of its own: a long path would be cut off before it.
fn describe(path: &str, deleted: &str, root: &Path) -> (String, String) {
    let path = Path::new(path);
    let rel = path.strip_prefix(root).unwrap_or(path);
    let when: String = deleted.chars().take(16).collect();
    let when = when.replace('T', " ");
    let dir = rel.parent().map(remote::posix_path).unwrap_or_default();
    let place = match (when.is_empty(), dir.is_empty()) {
        (false, false) => format!("{when} · {dir}"),
        _ => when + &dir,
    };
    (file_name(path), place)
}

impl Workbench {
    pub(crate) fn show_remote_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(session), Some(root)) = (self.remote.clone(), self.workspace.clone()) else {
            self.info_notice =
                "This is for a folder on a server. Files deleted here are in your system's trash."
                    .into();
            cx.notify();
            return;
        };
        self.sidebar = SidebarMode::Files;
        self.reveal_agent_sidebar(cx);
        self.remote_trash = Some(RemoteTrash {
            session,
            root,
            entries: None,
            purge: None,
            busy: false,
        });
        self.load_remote_trash(window, cx);
        cx.notify();
    }

    /// Reads the list again if the panel is open.
    pub(crate) fn load_remote_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.remote_trash else {
            return;
        };
        let (session, root) = (t.session.clone(), t.root.clone());
        cx.spawn_in(window, async move |this, cx| {
            let (s, r) = (session.clone(), root.clone());
            let res = bridge::run(async move {
                s.trash_list(&r.to_string_lossy())
                    .await
                    .map_err(|e| format!("Could not read the trash on the server: {e}"))
            })
            .await
            .and_then(|r| r);
            this.update(cx, |this, cx| {
                let Some(t) = this
                    .remote_trash
                    .as_mut()
                    .filter(|t| Arc::ptr_eq(&t.session, &session) && t.root == root)
                else {
                    return;
                };
                match res {
                    Ok(list) => t.entries = Some(list),
                    Err(e) => {
                        this.remote_trash = None;
                        this.flag_if_lost(&e);
                        this.editor_notice = e;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Puts an entry back, or deletes it for good.
    fn act_on_trash(
        &mut self,
        entry: TrashEntry,
        purge: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.remote_trash.as_mut().filter(|t| !t.busy) else {
            return;
        };
        t.busy = true;
        t.purge = None;
        let session = t.session.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let (s, e) = (session.clone(), entry.clone());
            let name = file_name(Path::new(&entry.path));
            let res = bridge::run(async move {
                if purge {
                    s.trash_purge(&e).await
                } else {
                    s.trash_restore(&e).await
                }
                .map_err(|e| e.to_string())
            })
            .await
            .and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                if let Some(t) = &mut this.remote_trash {
                    t.busy = false;
                }
                match res {
                    Ok(()) if purge => {}
                    Ok(()) => {
                        this.info_notice = format!("Put “{name}” back.");
                        if this
                            .remote
                            .as_ref()
                            .is_some_and(|r| Arc::ptr_eq(r, &session))
                        {
                            this.refresh_tree(window, cx);
                        }
                    }
                    Err(e) => {
                        this.flag_if_lost(&e);
                        this.editor_notice = if purge {
                            format!("Could not delete “{name}”: {e}")
                        } else {
                            format!("Could not put “{name}” back: {e}")
                        };
                    }
                }
                this.load_remote_trash(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The panel above the tree. Nothing once another folder is open.
    pub(crate) fn view_remote_trash(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.remote_trash.as_ref()?;
        let same = self
            .remote
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(r, &t.session));
        if !same || self.workspace.as_ref() != Some(&t.root) {
            return None;
        }
        let theme = cx.theme().clone();
        let muted = |text: String| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let head = div()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Trash on the server"),
            )
            .child(
                icon_button("rt-refresh", IconName::RefreshCw, "Refresh")
                    .on_click(cx.listener(|this, _, w, cx| this.load_remote_trash(w, cx))),
            )
            .child(
                icon_button("rt-close", IconName::X, "Close").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.remote_trash = None;
                        cx.notify();
                    },
                )),
            );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .corners_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(head);
        let Some(entries) = &t.entries else {
            return Some(panel.child(muted("Reading…".into())).into_any_element());
        };
        if entries.is_empty() {
            let text = "Nothing deleted from this folder is in the trash.";
            return Some(panel.child(muted(text.into())).into_any_element());
        }
        let mut rows = div().flex().flex_col().gap_1();
        for (i, e) in entries.iter().take(MAX_ROWS).enumerate() {
            let (name, place) = describe(&e.path, &e.deleted, &t.root);
            let name = if e.is_dir { format!("{name}/") } else { name };
            let mut row = div().flex().flex_col().gap_1().pr_3().child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(name))
                            .child(muted(place).truncate()),
                    )
                    .child(
                        icon_button(("rt-back", i), IconName::Undo2, "Put back")
                            .disabled(t.busy)
                            .on_click(cx.listener({
                                let e = e.clone();
                                move |this, _, w, cx| this.act_on_trash(e.clone(), false, w, cx)
                            })),
                    )
                    .child(
                        icon_button(("rt-purge", i), IconName::Trash, "Delete for good")
                            .disabled(t.busy)
                            .on_click(cx.listener({
                                let e = e.clone();
                                move |this, _, _, cx| {
                                    if let Some(t) = &mut this.remote_trash {
                                        t.purge = Some(e.clone());
                                    }
                                    cx.notify();
                                }
                            })),
                    ),
            );
            if t.purge.as_ref() == Some(e) {
                let e = e.clone();
                row = row.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(muted("Delete it for good?".into()))
                        .child(
                            Button::new("rt-purge-yes")
                                .xsmall()
                                .danger()
                                .label("Delete")
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.act_on_trash(e.clone(), true, w, cx)
                                })),
                        )
                        .child(
                            Button::new("rt-purge-no")
                                .xsmall()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(t) = &mut this.remote_trash {
                                        t.purge = None;
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            }
            rows = rows.child(row);
        }
        if entries.len() > MAX_ROWS {
            rows = rows.child(muted(format!(
                "And {} older ones, not shown.",
                entries.len() - MAX_ROWS
            )));
        }
        let area = own_scroll("rt-list", rows)
            .max_h(px(280.))
            .overflow_y_scroll();
        panel = panel.child(with_scrollbar("rt-bar", area, window, cx));
        Some(panel.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn rows_say_where_and_when() {
        let row = |path: &str, when: &str| describe(path, when, Path::new("/srv/app"));
        let (name, place) = row("/srv/app/src/deep/é.rs", "2026-12-27T14:05:09");
        assert_eq!(name, "é.rs");
        assert_eq!(place, "2026-12-27 14:05 · src/deep");
        assert_eq!(
            row("/srv/app/a", "2026-12-27T14:05:09").1,
            "2026-12-27 14:05"
        );
        // Written by another program: anything can be in there.
        assert_eq!(row("/srv/app/a", &"é".repeat(20)).1, "é".repeat(16));
        assert_eq!(row("/srv/app/src/a", "").1, "src");
    }
}
