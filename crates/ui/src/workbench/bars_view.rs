//! Choosing what the left bar and the status bar show: by right-click on them, and in
//! Settings > General.
use super::Workbench;
use crate::bars::{Bar, RAIL, STATUS};
use crate::widgets;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::*;
use store::Db;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Which {
    Rail,
    Status,
}

impl Which {
    fn key(self) -> &'static str {
        match self {
            Which::Rail => "rail_items",
            Which::Status => "status_items",
        }
    }
}

pub(crate) struct Bars {
    pub rail: Bar,
    pub status: Bar,
}

impl Bars {
    pub(crate) fn load(db: &Db) -> Self {
        let get = |w: Which| db.get_setting(w.key()).ok().flatten().unwrap_or_default();
        Self {
            rail: Bar::parse(RAIL, &get(Which::Rail)),
            status: Bar::parse(STATUS, &get(Which::Status)),
        }
    }

    fn get(&self, which: Which) -> &Bar {
        match which {
            Which::Rail => &self.rail,
            Which::Status => &self.status,
        }
    }
}

impl Workbench {
    pub(super) fn change_bar(
        &mut self,
        which: Which,
        change: impl FnOnce(&mut Bar),
        cx: &mut Context<Self>,
    ) {
        let bar = match which {
            Which::Rail => &mut self.bars.rail,
            Which::Status => &mut self.bars.status,
        };
        change(bar);
        let _ = self.db.set_setting(which.key(), &bar.to_value());
        cx.notify();
    }

    /// A menu of what to show in a bar: the right-click menu of the status bar, and a part of
    /// the left bar's.
    pub(super) fn bar_menu(
        &self,
        which: Which,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + 'static
    {
        let me = cx.entity().downgrade();
        let items = self.bars.get(which).slots().to_vec();
        move |menu, _, _| {
            items
                .iter()
                .filter(|s| s.item.optional)
                .fold(menu, |menu, s| {
                    let (me, id) = (me.clone(), s.item.id);
                    menu.item(PopupMenuItem::new(s.item.title).checked(s.on).on_click(
                        move |_, _, cx| {
                            me.update(cx, |this, cx| this.change_bar(which, |b| b.toggle(id), cx))
                                .ok();
                        },
                    ))
                })
        }
    }

    fn bar_card(
        &self,
        which: Which,
        title: &'static str,
        desc: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let bar = self.bars.get(which);
        let mut card = widgets::card(&theme).gap_1().child(
            div()
                .pb_1()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(desc),
                ),
        );
        for slot in bar.slots() {
            let (it, on) = (slot.item, slot.on);
            let id = it.id;
            let name = |part: &str| SharedString::from(format!("{}-{id}-{part}", which.key()));
            let mut row = div().flex().items_center().gap_2().h(px(30.)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .child(it.title),
            );
            if which == Which::Rail {
                for (part, icon, tip, by) in [
                    ("up", IconName::ChevronUp, "Move up", -1),
                    ("down", IconName::ChevronDown, "Move down", 1),
                ] {
                    row = row.child(
                        widgets::icon_button(name(part), icon, tip)
                            .xsmall()
                            .disabled(!bar.can_move(id, by))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_bar(which, |b| b.move_by(id, by), cx)
                            })),
                    );
                }
            }
            card = card.child(
                row.child(
                    Switch::new(name("on"))
                        .checked(on)
                        .disabled(!it.optional)
                        .on_click(cx.listener(move |this, _: &bool, _, cx| {
                            this.change_bar(which, |b| b.toggle(id), cx)
                        })),
                ),
            );
        }
        card.into_any_element()
    }

    /// The cards under the General settings; with a filter, only the ones that match.
    pub(crate) fn bar_cards(&self, filter: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let f = filter.trim().to_lowercase();
        let mut out = Vec::new();
        if "left bar buttons icons activity bar hide order".contains(&f) {
            out.push(self.bar_card(
                Which::Rail,
                "Buttons in the left bar",
                "Hide what you do not use and put the rest in your order, at the top or the bottom. You can also drag the buttons in the bar itself, or right-click them. The command palette still opens everything.",
                cx,
            ));
        }
        if "status bar items hide show".contains(&f) {
            out.push(self.bar_card(
                Which::Status,
                "Items in the status bar",
                "Each one shows when there is something to say. Right-click the bar to do the same there.",
                cx,
            ));
        }
        out
    }
}
