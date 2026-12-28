//! Accent colors that go with a background picture: the hues there is most of.
use gpui_kit::{Hsla, Rgba};

/// Hues are counted in steps of 15 degrees.
const STEPS: usize = 24;
/// Suggestions are at least this many steps apart, or they look the same.
const APART: usize = 2;
const MOST: usize = 5;

/// The main hues of a picture, the strongest first. A gray one has none.
pub fn accents(pixels: impl Iterator<Item = [u8; 4]>) -> Vec<Hsla> {
    // Per hue: weight, and the weighted sums of red, green and blue.
    let mut found = [[0f32; 4]; STEPS];
    let mut count = 0f32;
    for [r, g, b, a] in pixels {
        count += 1.;
        if a < 128 {
            continue;
        }
        let rgb = [r, g, b].map(|v| f32::from(v) / 255.);
        let c = Hsla::from(Rgba {
            r: rgb[0],
            g: rgb[1],
            b: rgb[2],
            a: 1.,
        });
        // How colorful it looks: black and white have a hue too, but nobody sees it.
        let colorful = c.s * (1. - (2. * c.l - 1.).abs());
        if colorful < 0.12 {
            continue;
        }
        let at = &mut found[((c.h * STEPS as f32) as usize).min(STEPS - 1)];
        at[0] += colorful;
        for (sum, v) in at[1..].iter_mut().zip(rgb) {
            *sum += v * colorful;
        }
    }
    let mut order: Vec<usize> = (0..STEPS)
        .filter(|i| found[*i][0] > count * 0.002)
        .collect();
    order.sort_by(|a, b| found[*b][0].total_cmp(&found[*a][0]));
    let mut taken: Vec<usize> = Vec::new();
    for i in order {
        let far = |t: &usize| {
            let d = i.abs_diff(*t);
            d.min(STEPS - d) >= APART
        };
        if taken.len() < MOST && taken.iter().all(far) {
            taken.push(i);
        }
    }
    taken
        .into_iter()
        .map(|i| {
            let [w, r, g, b] = found[i];
            let c = Hsla::from(Rgba {
                r: r / w,
                g: g / w,
                b: b / w,
                a: 1.,
            });
            // The average of many shades is duller than any of them.
            Hsla {
                s: c.s.max(0.45),
                ..c
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(parts: &[([u8; 3], usize)]) -> impl Iterator<Item = [u8; 4]> + '_ {
        parts
            .iter()
            .flat_map(|([r, g, b], n)| std::iter::repeat_n([*r, *g, *b, 255], *n))
    }

    #[core::prelude::v1::test]
    fn the_strongest_hue_comes_first() {
        let c = accents(picture(&[([30, 60, 200], 700), ([220, 60, 40], 300)]));
        assert_eq!(c.len(), 2);
        assert!((c[0].h - 0.637).abs() < 0.04, "{:?}", c[0]);
        assert!(c[1].h < 0.05, "{:?}", c[1]);
    }

    #[core::prelude::v1::test]
    fn gray_and_see_through_pictures_have_no_accents() {
        assert!(accents(picture(&[([20, 20, 20], 50), ([200, 200, 200], 50)])).is_empty());
        assert!(accents([[255, 0, 0, 0]; 50].into_iter()).is_empty());
        assert!(accents(std::iter::empty()).is_empty());
    }

    #[core::prelude::v1::test]
    fn neighbouring_hues_count_as_one() {
        // Three blues within 20 degrees.
        let c = accents(picture(&[
            ([30, 60, 200], 100),
            ([30, 80, 200], 100),
            ([30, 100, 200], 100),
        ]));
        assert_eq!(c.len(), 1);
    }
}
