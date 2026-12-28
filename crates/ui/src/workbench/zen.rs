//! Zen mode: only the code, or only the chat in the Agent view, filling the screen. The panels
//! are not closed, only left out while it lasts, so they come back as they were.
use super::toast::ToastKind;
use super::{Screen, Workbench};
use crate::session::SavedWindow;
use gpui_kit::*;

actions!(zen, [ToggleZen]);

const NOTE: &str = "Zen mode.";

pub(crate) struct Zen {
    /// The window as it was, which is also how the next start should open it.
    pub window: SavedWindow,
    /// It was not filling the screen yet, so it should not when this ends.
    fullscreen: bool,
    /// A panel was asked for: ends with the next frame.
    ending: bool,
}

pub(super) fn window_now(window: &Window) -> SavedWindow {
    let (b, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(b) => (b, false),
        WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
    };
    SavedWindow {
        width: f32::from(b.size.width),
        height: f32::from(b.size.height),
        maximized,
    }
}

impl Workbench {
    /// Whether only the code or the chat is on screen. Pages such as Settings show as usual.
    pub(crate) fn zen_shown(&self) -> bool {
        self.zen.as_ref().is_some_and(|z| !z.ending) && self.screen == Screen::Workbench
    }

    pub(crate) fn toggle_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.zen_shown() {
            self.end_zen();
            return;
        }
        self.screen = Screen::Workbench;
        if self.zen.is_some() {
            return;
        }
        let fullscreen = !window.is_fullscreen();
        self.zen = Some(Zen {
            window: window_now(window),
            fullscreen,
            ending: false,
        });
        if fullscreen {
            window.toggle_fullscreen();
        }
        // Never leave the keyboard in a panel that is no longer on screen.
        if self.agent_view.active {
            self.chat_input.update(cx, |s, cx| s.focus(window, cx));
        } else if let Some(t) = self.tabs.get(self.active) {
            let editor = t.in_use().clone();
            editor.update(cx, |e, cx| e.focus(window, cx));
        }
        let keys = crate::keymap::display(&self.keymap.get("toggle_zen"));
        self.info_notice = if keys.is_empty() {
            format!("{NOTE} Run “Toggle Zen mode” in the command palette to bring everything back.")
        } else {
            format!("{NOTE} Press {keys} to bring everything back.")
        };
    }

    /// Ends Zen mode, also because a panel was asked for. True if it was on: a panel that is
    /// open already then only has to come back, not to be toggled.
    pub(crate) fn end_zen(&mut self) -> bool {
        let on = self.zen_shown();
        if let Some(z) = &mut self.zen {
            z.ending = true;
        }
        on
    }

    /// Gives the window its size back once Zen mode has ended. Called with every frame.
    pub(super) fn settle_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(z) = self.zen.take_if(|z| z.ending) else {
            return;
        };
        if self.info_notice.starts_with(NOTE) {
            self.dismiss_toast(ToastKind::Info, cx);
        }
        if z.fullscreen && window.is_fullscreen() {
            window.defer(cx, |window, _| window.toggle_fullscreen());
        }
    }
}

pub(super) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &ToggleZen, window, cx| this.toggle_zen(window, cx)))
}
