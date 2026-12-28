//! Where the pane is: a column to the right of the editor or the Agent view.
use super::super::{Screen, Workbench};
use crate::widgets::{empty_state, icon_button, section_label};
use gpui_kit::assets::IconName;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::*;
use gpui_kit::*;

impl Workbench {
    /// The main view, with the pane next to it when that is shown.
    pub(crate) fn beside_pane(
        &mut self,
        main: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.panes.shown || self.screen != Screen::Workbench || self.zen_shown() {
            return main;
        }
        let pane = self.view_pane(window, cx);
        h_resizable("pane-area")
            .with_state(&self.panes.layout)
            .child(
                resizable_panel()
                    .size_range(px(400.)..px(6000.))
                    .child(main),
            )
            .child(
                resizable_panel()
                    .size(px(420.))
                    .size_range(px(240.)..px(4000.))
                    .child(pane),
            )
            .into_any_element()
    }

    fn view_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let title = self
            .panes
            .running
            .as_ref()
            .map_or("Pane".to_string(), |r| r.title.clone());
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(40.))
            .pl_4()
            .pr_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(section_label(title, &theme)),
            )
            .child(
                icon_button("pane-hide", IconName::PanelRightClose, "Hide the pane")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pane(cx))),
            );
        let body = match &self.panes.running {
            Some(r) if r.view.is_some() => self.view_pane_widgets(window, cx),
            Some(r) => empty_state(IconName::Frame, r.title.clone(), r.note.clone(), &theme)
                .into_any_element(),
            None => empty_state(
                IconName::Frame,
                "No program yet",
                "Programs you add can show their own content here.",
                &theme,
            )
            .into_any_element(),
        };
        div()
            .id("pane")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .border_l_1()
            .border_color(theme.border)
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
