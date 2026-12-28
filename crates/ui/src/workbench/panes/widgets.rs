//! Draws the widgets a program sent.
use super::super::Workbench;
use super::Running;
use ::panes::{TextStyle, ToProgram, Widget};
use gpui_kit::component::button::Button;
use gpui_kit::component::*;
use gpui_kit::*;

impl Workbench {
    pub(super) fn view_pane_widgets(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(r) = &self.panes.running else {
            return div().into_any_element();
        };
        let Some(root) = &r.view else {
            return div().into_any_element();
        };
        div()
            .id("pane-widgets")
            .size_full()
            .p_3()
            .overflow_y_scroll()
            .child(widget(root, r, cx))
            .into_any_element()
    }
}

fn widget(w: &Widget, r: &Running, cx: &Context<Workbench>) -> AnyElement {
    let theme = cx.theme();
    let all = |children: &[Widget]| -> Vec<AnyElement> {
        children.iter().map(|c| widget(c, r, cx)).collect()
    };
    match w {
        Widget::Column { children } | Widget::Scroll { children } => div()
            .flex()
            .flex_col()
            .gap_2()
            .children(all(children))
            .into_any_element(),
        Widget::Row { children } => div()
            .flex()
            .items_center()
            .gap_2()
            .children(all(children))
            .into_any_element(),
        Widget::Text { text, style } => {
            let d = div().child(text.clone());
            match style {
                TextStyle::Title => d.text_lg().font_semibold(),
                TextStyle::Muted => d.text_sm().text_color(theme.muted_foreground),
                TextStyle::Code => d.font_family(theme.mono_font_family.clone()),
                TextStyle::Body | TextStyle::Markdown => d,
            }
            .into_any_element()
        }
        Widget::Button {
            id,
            label,
            disabled,
        } => {
            let clicked = id.clone();
            Button::new(SharedString::from(format!("pane-{id}")))
                .label(label.clone())
                .disabled(*disabled)
                .on_click(cx.listener(move |this, _, _, _| {
                    this.panes.send(ToProgram::Click {
                        id: clicked.clone(),
                        row: None,
                    })
                }))
                .into_any_element()
        }
        Widget::Image { id, .. } => match r.pictures.get(id) {
            Some(p) => img(p.image.clone())
                .max_w_full()
                .object_fit(ObjectFit::ScaleDown)
                .into_any_element(),
            None => div().into_any_element(),
        },
        Widget::Divider => div().h(px(1.)).w_full().bg(theme.border).into_any_element(),
        // Not drawn yet.
        _ => div().into_any_element(),
    }
}
