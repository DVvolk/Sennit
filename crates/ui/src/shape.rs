//! Shapes the user chose for the whole app: how round corners are and how tall list rows are.
//! Kept outside the views because nearly every one of them needs it.
use gpui_kit::{px, rems, Pixels, Rems, Styled};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

static CORNERS: AtomicU8 = AtomicU8::new(2);
static ROWS: AtomicU8 = AtomicU8::new(1);

/// Takes over the values of the settings `corners` and `density`.
pub fn set(corners: &str, density: &str) {
    let c = match corners {
        "square" => 0,
        "slight" => 1,
        _ => 2,
    };
    let r = match density {
        "compact" => 0,
        "roomy" => 2,
        _ => 1,
    };
    CORNERS.store(c, Relaxed);
    ROWS.store(r, Relaxed);
}

/// How much is left of a corner that is `full` when round.
fn part(corners: u8) -> f32 {
    f32::from(corners.min(2)) / 2.
}

fn corner(full: f32) -> Rems {
    rems(full * part(CORNERS.load(Relaxed)))
}

/// The same for the widgets of gpui-component, which take pixels.
pub fn radius(full: f32) -> Pixels {
    px(full * part(CORNERS.load(Relaxed)))
}

fn row_of(normal: f32, rows: u8) -> f32 {
    match rows {
        0 => normal - 4.,
        2 => normal + 6.,
        _ => normal,
    }
}

/// The height of a list row that is `normal` pixels high by default.
pub fn row(normal: f32) -> Pixels {
    px(row_of(normal, ROWS.load(Relaxed)))
}

/// `rounded_md` and the like, following the setting. Dots and pictures of people stay round
/// with gpui's own `rounded_full`.
pub trait Corners: Styled + Sized {
    fn corners_sm(self) -> Self {
        self.rounded(corner(0.25))
    }
    fn corners_md(self) -> Self {
        self.rounded(corner(0.375))
    }
    fn corners_lg(self) -> Self {
        self.rounded(corner(0.5))
    }
    fn corners_xl(self) -> Self {
        self.rounded(corner(0.75))
    }
    /// A pill: round ends, or corners like the buttons next to it.
    fn corners_pill(self) -> Self {
        if CORNERS.load(Relaxed) == 2 {
            self.rounded_full()
        } else {
            self.corners_lg()
        }
    }
}

impl<T: Styled> Corners for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn corners_and_rows_go_both_ways_from_the_default() {
        assert_eq!([0, 1, 2].map(part), [0., 0.5, 1.]);
        assert_eq!([0, 1, 2].map(|r| row_of(26., r)), [22., 26., 32.]);
    }
}
