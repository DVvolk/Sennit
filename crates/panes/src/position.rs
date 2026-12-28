//! Where a picture is drawn and which of its pixels is at a point.
//!
//! Any unit will do for the pane, logical or real pixels, as long as all values use the same one.

/// A picture as it is drawn: its top left corner and size, in the pane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Fits a picture into the middle of an area, then zooms and moves it. `None` when one of them
/// has no size.
///
/// `largest` is how many units a picture pixel may take at most before zooming: 1 never
/// enlarges, `f32::INFINITY` always fills the area. `zoom` 1 is fitted, and it grows from the
/// middle of the area; `pan` is added afterwards.
pub fn place(
    area: (f32, f32),
    picture: (u32, u32),
    largest: f32,
    zoom: f32,
    pan: (f32, f32),
) -> Option<Placed> {
    let (w, h) = (picture.0 as f32, picture.1 as f32);
    let scale = (area.0 / w).min(area.1 / h).min(largest) * zoom;
    let (width, height) = (w * scale, h * scale);
    let placed = Placed {
        x: (area.0 - width) / 2. + pan.0,
        y: (area.1 - height) / 2. + pan.1,
        width,
        height,
    };
    let usable = width > 0.
        && height > 0.
        && [placed.x, placed.y, width, height]
            .iter()
            .all(|v| v.is_finite());
    usable.then_some(placed)
}

impl Placed {
    /// The pixel of the picture at a point, or `None` in the empty border. The point is in the
    /// same area as `x` and `y`; whether it is inside that area is up to the caller.
    pub fn pixel(&self, at: (f32, f32), picture: (u32, u32)) -> Option<(u32, u32)> {
        let along = |at: f32, start: f32, length: f32, pixels: u32| {
            let part = (f64::from(at) - f64::from(start)) / f64::from(length);
            // Just below 1 can still round up to the pixel after the last.
            ((0. ..1.).contains(&part) && pixels > 0)
                .then(|| ((part * f64::from(pixels)) as u32).min(pixels - 1))
        };
        Some((
            along(at.0, self.x, self.width, picture.0)?,
            along(at.1, self.y, self.height, picture.1)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIT: (f32, (f32, f32)) = (1., (0., 0.));

    fn pixel(
        area: (f32, f32),
        picture: (u32, u32),
        (zoom, pan): (f32, (f32, f32)),
        at: (f32, f32),
    ) -> Option<(u32, u32)> {
        place(area, picture, 1., zoom, pan)?.pixel(at, picture)
    }

    #[test]
    fn a_small_picture_keeps_its_size_in_the_middle() {
        let at = |x, y| pixel((300., 200.), (100, 50), FIT, (x, y));
        assert_eq!(at(100., 75.), Some((0, 0)));
        assert_eq!(at(199.9, 124.9), Some((99, 49)));
        for border in [(99.9, 100.), (200., 100.), (150., 74.9), (150., 125.)] {
            assert_eq!(at(border.0, border.1), None, "{border:?}");
        }
    }

    #[test]
    fn a_large_picture_is_made_smaller() {
        // Half its size, with 50 empty above and below.
        let at = |x, y| pixel((400., 300.), (800, 400), FIT, (x, y));
        assert_eq!(at(0., 50.), Some((0, 0)));
        assert_eq!(at(200., 150.), Some((400, 200)));
        assert_eq!(at(399.9, 249.9), Some((799, 399)));
        assert_eq!(at(200., 49.), None);
    }

    #[test]
    fn the_scale_of_the_screen_does_not_matter() {
        for scale in [1., 1.5, 2.] {
            let p = place(
                (400. * scale, 300. * scale),
                (800, 400),
                scale,
                2.,
                (10. * scale, 0.),
            )
            .unwrap();
            assert_eq!(
                p.pixel((210.5 * scale, 150.5 * scale), (800, 400)),
                Some((400, 200)),
                "{scale}"
            );
        }
    }

    #[test]
    fn a_picture_can_fill_the_area() {
        let p = place((400., 300.), (4, 2), f32::INFINITY, 1., (0., 0.)).unwrap();
        assert_eq!((p.x, p.y, p.width, p.height), (0., 50., 400., 200.));
        assert_eq!(p.pixel((399., 249.), (4, 2)), Some((3, 1)));
    }

    #[test]
    fn zoom_and_pan_move_the_pixels() {
        // Zoomed 4 times: 400 x 400 around the middle of 100 x 100.
        let at = |pan, x, y| pixel((100., 100.), (100, 100), (4., pan), (x, y));
        assert_eq!(at((0., 0.), 50., 50.), Some((50, 50)));
        assert_eq!(at((0., 0.), 0., 0.), Some((37, 37)));
        assert_eq!(at((150., 150.), 0., 0.), Some((0, 0)));
        assert_eq!(at((160., 0.), 5., 50.), None);
    }

    #[test]
    fn nothing_without_a_size() {
        for (area, picture, zoom) in [
            ((0., 100.), (10, 10), 1.),
            ((100., 100.), (0, 10), 1.),
            ((100., 100.), (10, 0), 1.),
            ((100., 100.), (0, 0), 1.),
            ((100., 100.), (10, 10), 0.),
            ((100., 100.), (10, 10), -1.),
            ((100., 100.), (10, 10), f32::NAN),
            ((100., 100.), (10, 10), f32::INFINITY),
            ((-5., 100.), (10, 10), 1.),
            ((f32::NAN, 100.), (10, 10), 0.),
        ] {
            assert_eq!(place(area, picture, 1., zoom, (0., 0.)), None);
        }
        let p = place((9., 9.), (3, 3), 1., 1., (0., 0.)).unwrap();
        assert_eq!(p.pixel((f32::NAN, 4.), (3, 3)), None);
    }
}
