//! Somewhere for the keyboard focus to be when no text field or terminal has it.
//!
//! gpui sends shortcuts and dispatched actions to the focused element and its parents. With
//! nothing focused they go to the window's outermost element, which is above the workbench, so
//! none of its handlers would run: not at startup, and not after the focused field disappears.
use super::{Screen, TogglePalette, Workbench};
use gpui_kit::*;

/// What decides which fields are on screen.
type Shown = (Screen, bool, bool, bool);

pub(crate) struct Fallback {
    handle: FocusHandle,
    /// What had the focus when it went off screen, latest last, to give it back when that is
    /// shown again. Several, as the palette used in Settings comes after the editor.
    lost: Vec<WeakFocusHandle>,
    shown: Option<Shown>,
}

impl Fallback {
    /// Takes the focus right away, so that shortcuts work before anything is clicked.
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        cx.on_focus_lost(window, |this, window, cx| {
            if let Some(handle) = window.focused(cx) {
                let lost = &mut this.fallback.lost;
                lost.retain(|h| *h != handle && h.upgrade().is_some());
                lost.push(handle.downgrade());
            }
            window.focus(&this.fallback.handle, cx);
        })
        .detach();
        Self {
            handle,
            lost: Vec::new(),
            shown: None,
        }
    }

    /// An element of its own and without a size: were the workbench itself focusable, a click on
    /// any button would take the focus away from the text field in use.
    pub(crate) fn element(&self) -> impl IntoElement {
        div().absolute().size_0().track_focus(&self.handle)
    }
}

impl Workbench {
    /// Called on every render: back from Settings, or with a hidden panel shown again, the
    /// cursor returns to where it was.
    pub(crate) fn return_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = (
            self.screen,
            self.chat_visible(),
            self.show_terminal,
            self.agent_view.active,
        );
        if self.fallback.shown.replace(shown) == Some(shown) {
            return;
        }
        // Decided here and not in the deferred part: a field that this very frame takes off
        // screen is only reported lost after drawing, and must not get the focus right back.
        if !self.fallback.handle.is_focused(window) {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            let lost = &mut this.fallback.lost;
            // By now the frame is drawn. An action of the workbench can be reached from
            // everything that is in it, and from nothing else.
            let back = lost.iter().enumerate().rev().find_map(|(i, h)| {
                let handle = h.upgrade()?;
                window
                    .is_action_available_in(&TogglePalette, &handle, cx)
                    .then_some((i, handle))
            });
            if let Some((i, handle)) = back {
                lost.remove(i);
                if this.fallback.handle.is_focused(window) {
                    window.focus(&handle, cx);
                }
            }
        });
    }
}
