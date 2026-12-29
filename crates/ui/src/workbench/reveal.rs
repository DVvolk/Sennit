//! What makes a running reply move smoothly: text that arrives in bursts is shown at an even
//! pace, and the end of the chat stays in view until the user scrolls away from it.
use std::time::{Duration, Instant};

/// How often more text is shown.
pub(super) const TICK: Duration = Duration::from_millis(33);
/// About how long shown text runs behind what arrived.
const BEHIND: f32 = 0.25;
/// Bytes a second when little is left.
const SLOWEST: f32 = 60.;
/// How far back to look for the start of a word.
const WORD: usize = 48;

/// How much of the running reply is on screen.
#[derive(Default)]
pub(super) struct Reveal {
    /// The chat, and since when its reply runs.
    run: Option<(i64, Instant)>,
    shown: f32,
    cut: usize,
    at: Option<Instant>,
}

impl Reveal {
    /// How many bytes of `buf` to show now. All of it with `at_once`, or when the chat was
    /// only just opened.
    pub(super) fn advance(
        &mut self,
        chat: i64,
        started: Instant,
        buf: &str,
        now: Instant,
        at_once: bool,
    ) -> usize {
        let opened = self.run.map(|r| r.0) != Some(chat);
        // Another reply, or the same run began a new one.
        if self.run != Some((chat, started)) || self.cut > buf.len() {
            self.shown = 0.;
            self.cut = 0;
        }
        self.run = Some((chat, started));
        // After a pause the next text does not count as late.
        let passed = self.at.map_or(TICK, |at| now - at).min(2 * TICK);
        self.at = Some(now);
        let left = buf.len() as f32 - self.shown;
        self.shown += (left / BEHIND).max(SLOWEST) * passed.as_secs_f32();
        if at_once || opened || self.shown >= buf.len() as f32 {
            self.shown = buf.len() as f32;
            self.cut = buf.len();
        } else {
            self.cut = self.cut.max(word_end(buf, self.shown as usize));
        }
        self.cut
    }
}

/// The last place at or before `at` where a word ends, so no half word (or half a path, which
/// becomes a link once it is whole) is shown. Inside a very long one, just a character.
fn word_end(buf: &str, at: usize) -> usize {
    let at = buf.floor_char_boundary(at);
    let from = buf.floor_char_boundary(at.saturating_sub(WORD));
    let space = buf[from..at].rfind(char::is_whitespace);
    // Whitespace can take more than a byte; the cut goes before it.
    space.map_or(if from == 0 { 0 } else { at }, |i| from + i)
}

/// Whether the end of the chat is kept in view.
pub(super) struct Follow {
    pub on: bool,
    /// How far down the chat was after its last layout.
    top: f32,
}

impl Default for Follow {
    fn default() -> Self {
        Self { on: true, top: 0. }
    }
}

impl Follow {
    /// Whether the user scrolled since the last layout.
    pub(super) fn is_moved(&self, top: f32) -> bool {
        (top - self.top).abs() > 0.5
    }

    /// Before a layout: the chat is at `top` of at most `max`. What moved it since the last one
    /// was the user: up lets go of the end, and reaching the end takes hold of it again.
    pub(super) fn moved(&mut self, top: f32, max: f32) -> bool {
        if top < self.top - 0.5 {
            self.on = false;
        } else if top > self.top + 0.5 && top >= max - 4. {
            self.on = true;
        }
        self.top = top;
        self.on
    }

    /// After a layout, which moves the chat as well.
    pub(super) fn laid_out(&mut self, top: f32) {
        self.top = top;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_is_spread_over_several_frames() {
        let (mut r, t) = (Reveal::default(), Instant::now());
        let text = "some words of a reply ".repeat(20);
        assert_eq!(r.advance(1, t, "", t, false), 0);
        let mut cuts = Vec::new();
        for i in 1..200 {
            cuts.push(r.advance(1, t, &text, t + TICK * i, false));
        }
        assert!(cuts[0] < text.len() / 4, "{}", cuts[0]);
        assert!(cuts.windows(2).all(|c| c[0] <= c[1]));
        let whole = cuts.iter().position(|c| *c == text.len()).unwrap();
        // Well within a second and a half.
        assert!((5..45).contains(&whole), "{whole}");
        // Never in the middle of a word.
        assert!(cuts[..whole]
            .iter()
            .all(|c| text[*c..].starts_with(' ') || *c == 0));
    }

    #[test]
    fn a_long_pause_does_not_show_the_next_burst_at_once() {
        let (mut r, t) = (Reveal::default(), Instant::now());
        r.advance(1, t, "", t, false);
        let text = "word ".repeat(100);
        let cut = r.advance(1, t, &text, t + Duration::from_secs(9), false);
        assert!(cut < text.len() / 2);
    }

    #[test]
    fn an_opened_chat_shows_all_and_the_next_reply_starts_over() {
        let (mut r, t) = (Reveal::default(), Instant::now());
        let text = "word ".repeat(100);
        assert_eq!(r.advance(1, t, &text, t, false), text.len());
        // A message was sent into the turn: the rest is a reply of its own.
        assert!(r.advance(1, t, "a new one", t + TICK, false) < 9);
        // Another run in the same chat.
        let later = t + TICK;
        assert!(r.advance(1, later, &text, later + TICK, false) < text.len());
        assert_eq!(r.advance(1, later, &text, later, true), text.len());
    }

    #[test]
    fn cuts_long_words_and_wide_characters_safely() {
        let text = "é".repeat(200);
        for at in 0..text.len() {
            assert!(text.is_char_boundary(word_end(&text, at)));
        }
        assert_eq!(word_end("see src/main.rs", 10), 3);
        assert_eq!(word_end("halfway", 4), 0);
        assert!(word_end(&text, 200) > 0);
    }

    #[test]
    fn scrolling_up_lets_go_and_the_end_takes_hold_again() {
        let mut f = Follow::default();
        assert!(f.moved(0., 0.));
        f.laid_out(500.);
        // The reply grew: nobody scrolled.
        assert!(f.moved(500., 500.));
        f.laid_out(540.);
        // A little up is enough, however fast the reply grows.
        assert!(!f.moved(530., 540.));
        f.laid_out(530.);
        assert!(!f.moved(530., 900.));
        assert!(!f.moved(700., 900.));
        assert!(f.moved(900., 900.));
        // Something above the end was closed, which moved the chat up.
        f.laid_out(300.);
        assert!(f.moved(300., 300.));
    }
}
