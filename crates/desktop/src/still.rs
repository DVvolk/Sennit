//! Notices when a screen has stopped changing, from the pictures of a live feed.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]
use std::time::{Duration, Instant};

/// Every so many pixels, across and down, one is compared.
const APART: usize = 8;
/// Colours closer than this are the same.
const ALIKE: u8 = 12;
/// One pixel in this many has to differ. A blinking cursor or a small spinner stays below it.
const FEW: usize = 600;
/// Changes closer together than this belong to one movement.
const GAP: Duration = Duration::from_millis(400);
/// What moves this long goes on by itself, like a video: waiting for it to end is no use.
const RESTLESS: Duration = Duration::from_secs(1);

/// The last movement on a screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub since: Instant,
    pub last: Instant,
}

impl Motion {
    /// It was moving by itself at this moment, already for a while.
    pub fn restless(&self, at: Instant) -> bool {
        at.saturating_duration_since(self.last) < GAP
            && at.saturating_duration_since(self.since) >= RESTLESS
    }
}

#[derive(Default)]
pub struct Watch {
    size: (usize, usize),
    seen: Vec<[u8; 3]>,
    pub motion: Option<Motion>,
}

impl Watch {
    /// Takes in a picture of `width` x `height`, of which `pixel` gives the colours.
    pub fn picture(
        &mut self,
        now: Instant,
        (width, height): (usize, usize),
        pixel: impl Fn(usize, usize) -> [u8; 3],
    ) {
        let places = (APART / 2..height)
            .step_by(APART)
            .flat_map(|y| (APART / 2..width).step_by(APART).map(move |x| (x, y)));
        let now_seen: Vec<_> = places.map(|(x, y)| pixel(x, y)).collect();
        let first = self.seen.is_empty();
        let differ = |(a, b): &(&[u8; 3], &[u8; 3])| {
            a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > ALIKE)
        };
        let changed = self.size != (width, height)
            || self.seen.iter().zip(&now_seen).filter(differ).count() * FEW > now_seen.len();
        self.size = (width, height);
        if !changed {
            // Small changes add up: they are compared with what was there before them.
            return;
        }
        self.seen = now_seen;
        if first {
            return;
        }
        let since = match self.motion {
            Some(m) if now.saturating_duration_since(m.last) < GAP => m.since,
            _ => now,
        };
        self.motion = Some(Motion { since, last: now });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64, start: Instant) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_blinking_cursor_is_not_movement() {
        let start = Instant::now();
        let mut watch = Watch::default();
        let size = (1600, 1000);
        watch.picture(start, size, |_, _| [0; 3]);
        assert_eq!(watch.motion, None, "the first picture is no change");
        let cursor = |x, y| [if x < 40 && y < 40 { 255 } else { 0 }; 3];
        watch.picture(at(100, start), size, cursor);
        assert_eq!(watch.motion, None);
        let menu = |x, y| [if x < 300 && y < 200 { 255 } else { 0 }; 3];
        watch.picture(at(200, start), size, menu);
        assert_eq!(watch.motion.map(|m| m.last), Some(at(200, start)));
        watch.picture(at(300, start), size, menu);
        assert_eq!(watch.motion.map(|m| m.last), Some(at(200, start)));
    }

    #[test]
    fn a_slow_fade_is_movement() {
        let start = Instant::now();
        let mut watch = Watch::default();
        for i in 0..10 {
            watch.picture(at(i * 50, start), (800, 600), |_, _| [i as u8 * 5; 3]);
        }
        assert!(watch.motion.is_some());
    }

    #[test]
    fn a_video_is_told_from_a_page_that_loads() {
        let start = Instant::now();
        let mut watch = Watch::default();
        for i in 0..30 {
            watch.picture(at(i * 50, start), (80, 60), |_, _| [(i % 2) as u8 * 200; 3]);
        }
        let motion = watch.motion.unwrap();
        assert!(!motion.restless(at(600, start)));
        assert!(motion.restless(at(1500, start)));
        assert!(!motion.restless(at(3000, start)), "it has ended");
    }
}
