//! A file edit in the chat log as a small piece of the changed code, when the setting
//! `code_previews` is on. The lines are in `crate::edit_preview`.
use super::chat_log::ChatLog;
use super::tool_view::Key;
use crate::edit_preview::{colors, name_and_folder, EditPreview, Mark};
use crate::reply_links::Place;
use crate::shape::Corners as _;
use crate::widgets::{file_icon, file_icon_color, icon_button};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;
use std::sync::Arc;

impl ChatLog {
    /// Works out the colors of the edits that have none yet, or those of another theme. Until
    /// they are there the code shows without, at the same height.
    pub(super) fn color_edits(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        let wanted = &theme.highlight_theme;
        let mut work = Vec::new();
        for edit in self.opened.edits.values_mut().flatten() {
            if !edit.theme.as_ref().is_some_and(|t| Arc::ptr_eq(t, wanted)) {
                edit.theme = Some(wanted.clone());
                work.push((edit.path.clone(), edit.lines.clone()));
            }
        }
        if work.is_empty() {
            return;
        }
        let wanted = wanted.clone();
        cx.spawn(async move |this, cx| {
            let theme = wanted.clone();
            let done = cx
                .background_spawn(async move {
                    let of = |(path, lines): (String, Arc<Vec<_>>)| {
                        let colors = colors(&path, &lines, &theme);
                        (lines, colors)
                    };
                    work.into_iter().map(of).collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                for (lines, colors) in done {
                    // By its lines: the reply may have ended, which gives the call another key.
                    let mut edits = this.opened.edits.values_mut().flatten();
                    let edit = edits.find(|e| Arc::ptr_eq(&e.lines, &lines));
                    // The theme may have changed again.
                    let same = |t: &Arc<_>| Arc::ptr_eq(t, &wanted);
                    if let Some(edit) = edit.filter(|e| e.theme.as_ref().is_some_and(same)) {
                        edit.colors = colors;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn edit_card(
        &self,
        key: &Key,
        edit: &EditPreview,
        folder: &Path,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.opened.calls.contains(key);
        let (name, dir) = name_and_folder(&edit.path, folder);
        let path = edit.path.clone();
        let file = div()
            .id(key.element("edit-file"))
            .flex()
            .items_center()
            .gap_1p5()
            .min_w_0()
            .cursor_pointer()
            .child(
                Icon::new(file_icon(&name))
                    .with_size(Size::XSmall)
                    .flex_none()
                    .text_color(file_icon_color(&name, theme).unwrap_or(theme.muted_foreground)),
            )
            .child(
                div()
                    .flex_none()
                    .max_w_full()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|d| d.underline())
                    .child(name),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(dir),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                let place = Place {
                    path: path.clone(),
                    line: None,
                };
                this.wb
                    .update(cx, |wb, cx| wb.open_place(place, window, cx))
                    .ok();
            }));
        let count = |n: usize, sign: &str, color| {
            (n > 0).then(|| div().text_color(color).child(format!("{sign}{n}")))
        };
        let (fold, tip) = if open {
            (IconName::ChevronDown, "Show less")
        } else {
            (IconName::ChevronRight, "Show the whole change")
        };
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .pl_2p5()
            .pr_1()
            .py_0p5()
            .bg(theme.muted)
            .child(div().flex_1().min_w_0().flex().child(file))
            .children(edit.counts.map(|(added, removed)| {
                div()
                    .flex()
                    .flex_none()
                    .gap_1p5()
                    .children(count(added, "+", theme.success))
                    .children(count(removed, "−", theme.danger))
            }))
            .child(
                icon_button(key.element("edit-fold"), fold, tip)
                    .xsmall()
                    .on_click(toggle(key, cx)),
            );

        let shown = edit.shown(open);
        let left = edit.lines.len() - shown.len();
        let mut code = div()
            .id(key.element("edit-code"))
            .flex()
            .flex_col()
            .py_1()
            .font_family(theme.mono_font_family.clone());
        for i in shown {
            code = code.child(line_view(edit, i, open, theme));
        }
        let body = if open {
            self.scroll_box(key, code.max_h(px(420.)).overflow_y_scroll(), window, cx)
        } else {
            code.cursor_pointer()
                .on_click(toggle(key, cx))
                .into_any_element()
        };

        let foot = div()
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .py_0p5()
            .border_t_1()
            .border_color(theme.border)
            .text_color(theme.muted_foreground);
        let lines = |n: usize| format!("{n} more line{}", if n == 1 { "" } else { "s" });
        let foot = if open {
            let diff = edit.diff.clone();
            Some(
                foot.child(
                    Button::new(key.element("edit-copy"))
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::Copy))
                        .label("Changes")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(diff.clone()));
                        }),
                )
                .when(left > 0, |d| d.child(lines(left))),
            )
        } else {
            (left > 0).then(|| {
                foot.child(
                    Button::new(key.element("edit-more"))
                        .xsmall()
                        .ghost()
                        .label(format!("Show {}", lines(left)))
                        .on_click(toggle(key, cx)),
                )
            })
        };
        div()
            .w_full()
            .min_w_0()
            .corners_md()
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_xs()
            .child(head)
            .child(body)
            .children(foot)
            .into_any_element()
    }
}

/// Opens or folds an edit.
fn toggle(key: &Key, cx: &Context<ChatLog>) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    let (key, log) = (key.clone(), cx.weak_entity());
    move |_, _, cx| {
        log.update(cx, |log, cx| log.toggle_call(key.clone(), cx))
            .ok();
    }
}

/// A line of the change. Folded it is cut off at the side, open it goes on below.
fn line_view(edit: &EditPreview, i: usize, open: bool, theme: &Theme) -> Div {
    let line = &edit.lines[i];
    let (sign, color) = match line.mark {
        Mark::Added => ("+", Some(theme.success)),
        Mark::Removed => ("−", Some(theme.danger)),
        Mark::Same | Mark::Gap => ("", None),
    };
    let pieces = edit.colors.get(i).cloned().unwrap_or_default();
    let text = StyledText::new(line.text.clone()).with_highlights(pieces);
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap_2()
        .px_2p5()
        .min_h(px(18.))
        .line_height(px(18.))
        .when_some(color, |d, color| d.bg(color.opacity(0.1)))
        .child(
            div()
                .flex_none()
                .w(px(8.))
                .text_color(color.unwrap_or(theme.muted_foreground))
                .child(sign),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(!open, |d| d.whitespace_nowrap().overflow_hidden())
                .when(line.mark == Mark::Gap, |d| {
                    d.text_color(theme.muted_foreground)
                })
                .child(text),
        )
}
