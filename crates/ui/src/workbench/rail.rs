//! The left bar (which can also be on the right): a strip of buttons for the side bar's views
//! and the pages. Drag a button to move it, right-click for everything about how it looks.
//! What is in it and its measures are in `bars.rs`.
use super::bars_view::Which;
use super::chat_tabs::ChatState;
use super::tab_drag::TabGhost;
use super::{Screen, SidebarMode, Workbench};
use crate::bars::{badge, Item, Names, RailShape};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;

actions!(rail, [ToggleRail]);

const NOTE: &str = "The left bar is hidden.";

/// A button of the left bar being dragged.
#[derive(Clone)]
struct DraggedButton(&'static Item);

/// What a button shows on top of its icon.
struct Badge {
    count: usize,
    color: Hsla,
    /// For the tooltip.
    text: String,
}

impl Workbench {
    pub(super) fn rail_on_right(&self) -> bool {
        self.settings.text("rail_side") == "right"
    }

    fn rail_shape(&self) -> RailShape {
        let s = &self.settings;
        RailShape::new(
            &s.text("rail_names"),
            &s.text("rail_size"),
            s.int("ui_font_size") as f32,
        )
    }

    pub(super) fn view_rail(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let shape = self.rail_shape();
        let right = self.rail_on_right();
        let mut buttons = |part: u8| -> Vec<AnyElement> {
            let items = self.bars.rail.shown(part);
            let buttons = items.into_iter().map(|i| self.rail_button(i, shape, cx));
            buttons.collect()
        };
        let (top, bottom) = (buttons(0), buttons(1));
        // In a low window the buttons scroll, so none is out of reach.
        let strip = div()
            .id("rail")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_3()
            .children(top)
            .child(self.rail_gap(0, cx))
            .child(self.rail_gap(1, cx))
            .children(bottom);
        div()
            .id("rail-area")
            .w(px(shape.width))
            .h_full()
            .flex_none()
            .bg(theme.title_bar)
            .map(|d| {
                if right {
                    d.border_l_1()
                } else {
                    d.border_r_1()
                }
            })
            .border_color(theme.sidebar_border)
            .child(strip)
            .context_menu(self.rail_menu(None, cx))
    }

    /// Half of the empty space in the middle: a button dropped there goes to the end of the
    /// top or the start of the bottom.
    fn rail_gap(&self, part: u8, cx: &mut Context<Self>) -> impl IntoElement {
        let tint = cx.theme().primary.opacity(0.12);
        div()
            .id(("rail-gap", usize::from(part)))
            .w_full()
            .flex_1()
            .min_h(px(8.))
            .drag_over::<DraggedButton>(move |s, _, _, _| s.bg(tint))
            .on_drop(cx.listener(move |this, d: &DraggedButton, _, cx| {
                this.change_bar(Which::Rail, |b| b.move_to_gap(d.0.id, part), cx)
            }))
    }

    fn rail_button(
        &self,
        item: &'static Item,
        shape: RailShape,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = item.id;
        let right = self.rail_on_right();
        let (icon, active) = self.rail_look(id);
        let badge = self.rail_badge(id, &theme);
        let tint = theme.primary.opacity(0.22);

        let icon = div()
            .relative()
            .flex_none()
            .child(Icon::new(icon).with_size(px(shape.icon)))
            .children(badge.as_ref().map(|b| badge_view(b, &theme)));
        let name = || div().min_w_0().truncate().text_xs().child(item.short);
        let content = match shape.names {
            Names::Hidden => icon.into_any_element(),
            Names::Below => v_flex()
                .w_full()
                .items_center()
                .gap_0p5()
                .child(icon)
                .child(name())
                .into_any_element(),
            Names::Beside => h_flex()
                .w_full()
                .px_2()
                .gap_3()
                .child(icon)
                .child(name())
                .into_any_element(),
        };
        let button = Button::new(SharedString::from(format!("rail-{id}")))
            .ghost()
            .w(px(shape.button_width))
            .h(px(shape.button_height))
            .px_0()
            .selected(active)
            .accessibility_label(item.title)
            .tooltip(self.rail_tip(item, badge.as_ref()))
            .tooltip_placement(if right {
                Placement::Left
            } else {
                Placement::Right
            })
            .on_click(cx.listener(move |this, _, window, cx| this.rail_click(id, window, cx)))
            .child(content);

        div()
            .id(SharedString::from(format!("rail-slot-{id}")))
            .relative()
            .w_full()
            .flex_none()
            .flex()
            .justify_center()
            .child(button)
            .when(active, |d| {
                let mark = div()
                    .absolute()
                    .top(px(shape.button_height / 2. - 10.))
                    .w(px(2.))
                    .h(px(20.))
                    .bg(theme.primary);
                d.child(if right {
                    mark.right_0().rounded_l_md()
                } else {
                    mark.left_0().rounded_r_md()
                })
            })
            // Drag a button onto another one to put it in that place, like tabs.
            .on_drag(DraggedButton(item), |d, grab, _, cx| {
                cx.new(|_| TabGhost(d.0.title.into(), grab))
            })
            .drag_over::<DraggedButton>(move |s, d, _, _| if d.0.id == id { s } else { s.bg(tint) })
            .on_drop(cx.listener(move |this, d: &DraggedButton, _, cx| {
                this.change_bar(Which::Rail, |b| b.move_onto(d.0.id, id), cx)
            }))
            .context_menu(self.rail_menu(Some(item), cx))
            .into_any_element()
    }

    /// The icon of a button, and whether what it opens is on screen.
    fn rail_look(&self, id: &str) -> (IconName, bool) {
        let mode = |m| self.screen == Screen::Workbench && self.rail_shows(m);
        let page = |s| self.screen == s;
        match id {
            "files" => (IconName::Files, mode(SidebarMode::Files)),
            "search" => (IconName::Search, mode(SidebarMode::Search)),
            "git" => (IconName::GitBranch, mode(SidebarMode::Git)),
            "chats" => (IconName::MessageSquare, mode(SidebarMode::Chats)),
            "attempts" => (IconName::Columns2, page(Screen::Attempts)),
            "assistant" => (IconName::Bot, self.assistant.shown()),
            "hosts" => (IconName::Globe, page(Screen::Hosts)),
            "skills" => (IconName::Wand, page(Screen::Skills)),
            "extensions" => (IconName::Puzzle, page(Screen::Extensions)),
            "accounts" => (IconName::CircleUser, page(Screen::Accounts)),
            _ => (IconName::Settings, page(Screen::Settings)),
        }
    }

    /// Opens what the button is for, or closes it when it is on screen already.
    fn rail_click(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (_, active) = self.rail_look(id);
        let page = match id {
            "files" => return self.rail_sidebar(SidebarMode::Files, cx),
            "search" => return self.rail_sidebar(SidebarMode::Search, cx),
            "chats" => return self.rail_sidebar(SidebarMode::Chats, cx),
            "git" if self.rail_hides(SidebarMode::Git) => return self.close_sidebar(cx),
            "git" => return self.show_source_control(window, cx),
            "assistant" => return self.toggle_assistant(window, cx),
            _ if active => Screen::Workbench,
            "attempts" => return self.open_attempts(window, cx),
            "skills" => return self.open_skills(window, cx),
            "extensions" => return self.show_extensions(cx),
            "hosts" => Screen::Hosts,
            "accounts" => Screen::Accounts,
            _ => Screen::Settings,
        };
        self.screen = page;
        cx.notify();
    }

    fn rail_badge(&self, id: &str, theme: &Theme) -> Option<Badge> {
        if !self.settings.bool("rail_badges") {
            return None;
        }
        match id {
            "git" => {
                let changes = &self.git.as_ref()?.changes;
                let conflicts = changes.iter().filter(|c| c.is_conflict()).count();
                let files = |n: usize| if n == 1 { "file" } else { "files" };
                let (count, color, what) = match conflicts {
                    0 => (changes.len(), theme.primary, "changed"),
                    n => (n, theme.danger, "with conflicts"),
                };
                (count > 0).then(|| Badge {
                    count,
                    color,
                    text: format!("{count} {} {what}", files(count)),
                })
            }
            "chats" => {
                // Only these can have something to say; the list of chats can be long.
                let ids: HashSet<i64> = (self.runs.keys())
                    .chain(self.approvals.keys())
                    .chain(self.unread.iter())
                    .copied()
                    .collect();
                let count = |state| ids.iter().filter(|i| self.chat_state(**i) == state).count();
                let (asking, unread) = (count(ChatState::Asking), count(ChatState::Unread));
                let mut text = Vec::new();
                if asking > 0 {
                    text.push(format!("{asking} waiting for your OK"));
                }
                if unread > 0 {
                    text.push(format!("{unread} with a new reply"));
                }
                (asking + unread > 0).then(|| Badge {
                    count: asking + unread,
                    color: if asking > 0 {
                        theme.warning
                    } else {
                        theme.success
                    },
                    text: text.join(", "),
                })
            }
            _ => None,
        }
    }

    /// The full name, the shortcut if there is one, and what the badge counts.
    fn rail_tip(&self, item: &Item, badge: Option<&Badge>) -> String {
        let name = match item.id {
            "attempts" => "Attempts: one task, several accounts",
            "assistant" => "Assistant on your screen: talk to it, it does the work",
            _ => item.title,
        };
        let command = match item.id {
            "files" => "show_files",
            "search" => "find_in_files",
            "chats" => "show_chats",
            id => id,
        };
        let keys = crate::keymap::display(&self.keymap.get(command));
        let mut tip = name.to_string();
        if !keys.is_empty() {
            tip.push_str(&format!(" ({keys})"));
        }
        if let Some(b) = badge {
            tip.push_str(&format!("\n{}", b.text));
        }
        tip
    }

    /// The right-click menu of the bar; on a button it starts with what to do with that one.
    fn rail_menu(
        &self,
        on: Option<&'static Item>,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let me = cx.entity().downgrade();
        let shown = self.bar_menu(Which::Rail, cx);
        let at_bottom = on.is_some_and(|i| self.bars.rail.at_bottom(i.id));
        let badges = self.settings.bool("rail_badges");
        let choices = ["rail_names", "rail_size", "rail_side"].map(|k| (k, self.settings.text(k)));
        move |mut menu, window, cx| {
            let act = |title: SharedString, f: fn(&mut Self, &'static str, &mut Context<Self>)| {
                let me = me.clone();
                let id = on.map_or("", |i| i.id);
                PopupMenuItem::new(title).on_click(move |_, _, cx| {
                    me.update(cx, |this, cx| f(this, id, cx)).ok();
                })
            };
            if let Some(item) = on {
                if item.optional {
                    menu = menu.item(act(
                        format!("Hide “{}”", item.title).into(),
                        |this, id, cx| this.change_bar(Which::Rail, |b| b.toggle(id), cx),
                    ));
                }
                menu = menu
                    .item(if at_bottom {
                        act("Move to the top".into(), |this, id, cx| {
                            this.change_bar(Which::Rail, |b| b.move_to_gap(id, 0), cx)
                        })
                    } else {
                        act("Move to the bottom".into(), |this, id, cx| {
                            this.change_bar(Which::Rail, |b| b.move_to_gap(id, 1), cx)
                        })
                    })
                    .separator();
            }
            let shown = shown.clone();
            menu = menu.submenu("Buttons", window, cx, move |m, w, cx| shown(m, w, cx));
            for (key, now) in choices.clone() {
                let title = match key {
                    "rail_names" => "Names",
                    "rail_size" => "Size",
                    _ => "Position",
                };
                let me = me.clone();
                menu = menu.submenu(title, window, cx, move |menu, _, _| {
                    choices_of(key).iter().fold(menu, |menu, (value, label)| {
                        let me = me.clone();
                        let item = PopupMenuItem::new(*label).checked(*value == now);
                        menu.item(item.on_click(move |_, window, cx| {
                            me.update(cx, |this, cx| this.set_setting(key, value, window, cx))
                                .ok();
                        }))
                    })
                });
            }
            let me = me.clone();
            menu.item(PopupMenuItem::new("Counts").checked(badges).on_click(
                move |_, window, cx| {
                    let value = if badges { "off" } else { "on" };
                    me.update(cx, |this, cx| {
                        this.set_setting("rail_badges", value, window, cx)
                    })
                    .ok();
                },
            ))
            .separator()
            .item(act("Hide the bar".into(), |this, _, cx| {
                this.toggle_rail(cx)
            }))
            .item(act("Back to the original bar".into(), |this, _, cx| {
                this.reset_rail(cx)
            }))
        }
    }

    fn toggle_rail(&mut self, cx: &mut Context<Self>) {
        // In Zen mode nobody sees whether it is on: only bring it back.
        let hide = self.settings.bool("show_rail") && !self.end_zen();
        self.settings
            .set(&self.db, "show_rail", if hide { "off" } else { "on" });
        if hide {
            let keys = crate::keymap::display(&self.keymap.get("toggle_rail"));
            self.info_notice = if keys.is_empty() {
                format!("{NOTE} Run “Show or hide the left bar” in the command palette to bring it back.")
            } else {
                format!("{NOTE} Press {keys} to bring it back.")
            };
        } else if self.info_notice.starts_with(NOTE) {
            self.dismiss_toast(super::toast::ToastKind::Info, cx);
        }
        cx.notify();
    }

    /// Everything about the bar as it was after installing.
    fn reset_rail(&mut self, cx: &mut Context<Self>) {
        for key in ["rail_names", "rail_size", "rail_side", "rail_badges"] {
            self.settings.reset(&self.db, key);
        }
        self.change_bar(Which::Rail, |b| *b = crate::bars::original_rail(), cx);
    }
}

fn choices_of(key: &str) -> &'static [(&'static str, &'static str)] {
    match crate::settings::def(key).map(|d| d.kind) {
        Some(crate::settings::Kind::Choice { options, .. }) => options,
        _ => &[],
    }
}

/// The number at the top right corner of an icon.
fn badge_view(b: &Badge, theme: &Theme) -> Div {
    div()
        .absolute()
        .top(px(-5.))
        .left(relative(0.55))
        .min_w(px(15.))
        .h(px(15.))
        .px(px(3.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(theme.title_bar)
        .bg(b.color)
        .text_color(crate::colors::text_on(b.color))
        .text_size(px(9.))
        .line_height(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(badge(b.count))
}

pub(super) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &ToggleRail, _, cx| this.toggle_rail(cx)))
}
