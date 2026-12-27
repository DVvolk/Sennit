//! Moving background pictures (GIF, animated WebP): decodes them into a bounded number of bytes
//! and knows which frame is next. Without views; `workbench/appearance.rs` plays them.
use gpui_kit::{ImageFormat, RenderImage};
use image::codecs::{gif::GifDecoder, webp::WebPDecoder};
use image::{imageops, AnimationDecoder, Frame};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

/// Each new frame redraws the whole window, so there are at most 20 a second.
const SHORTEST: Duration = Duration::from_millis(50);
/// All frames together, uncompressed. Bigger pictures are scaled down to this.
const TOTAL_BYTES: u64 = 256 * 1024 * 1024;
/// Scaled down below this many pixels (longer side) a picture is not worth showing.
const SMALLEST_SIDE: f64 = 480.;

struct Still {
    image: Arc<RenderImage>,
    /// How long it stays.
    lasts: Duration,
}

pub(crate) struct Moving {
    /// Never empty.
    frames: Vec<Still>,
    at: usize,
    /// The file holds more than one frame, also when only the first was kept.
    pub(crate) animated: bool,
}

impl Moving {
    pub(crate) fn image(&self) -> Arc<RenderImage> {
        self.frames[self.at].image.clone()
    }

    /// How long the current frame stays, or `None` when there is nothing to play.
    pub(crate) fn wait(&self) -> Option<Duration> {
        (self.frames.len() > 1).then(|| self.frames[self.at].lasts)
    }

    pub(crate) fn advance(&mut self) {
        self.at = (self.at + 1) % self.frames.len();
    }
}

/// Picks frames from a faster animation so that it keeps its speed.
#[derive(Default)]
struct Pace {
    now: Duration,
    next: Duration,
}

impl Pace {
    /// Whether to keep the frame that comes now and lasts this long.
    fn keep(&mut self, lasts: Duration) -> bool {
        let keep = self.now >= self.next;
        if keep {
            self.next += SHORTEST;
            if self.next <= self.now {
                self.next = self.now + SHORTEST;
            }
        }
        self.now += lasts;
        keep
    }
}

/// How long a frame lasts. Like browsers, takes "no delay" in a file as a tenth of a second.
fn lasts(frame: &Frame) -> Duration {
    let d = Duration::from(frame.delay());
    if d <= Duration::from_millis(10) {
        Duration::from_millis(100)
    } else {
        d
    }
}

/// The size at which `count` frames fit into `TOTAL_BYTES`, or `None` if that is too small.
fn fitting(count: usize, width: u32, height: u32) -> Option<(u32, u32)> {
    let bytes = count as f64 * width as f64 * height as f64 * 4.;
    let scale = (TOTAL_BYTES as f64 / bytes).sqrt();
    if scale >= 1. {
        return Some((width, height));
    }
    if width.max(height) as f64 * scale < SMALLEST_SIDE {
        return None;
    }
    let side = |s: u32| ((s as f64 * scale) as u32).max(1);
    Some((side(width), side(height)))
}

/// The frames of a file. A damaged end is left out.
fn frames(bytes: &[u8], format: ImageFormat) -> Result<impl Iterator<Item = Frame> + '_, String> {
    let data = Cursor::new(bytes);
    let frames = match format {
        ImageFormat::Gif => GifDecoder::new(data).map(|d| d.into_frames()),
        _ => WebPDecoder::new(data).map(|d| d.into_frames()),
    };
    Ok(frames.map_err(|e| e.to_string())?.map_while(Result::ok))
}

/// Whether a file of this format can hold an animation that `decode` reads.
pub(crate) fn can_move(bytes: &[u8], format: ImageFormat) -> bool {
    match format {
        ImageFormat::Gif => true,
        ImageFormat::Webp => WebPDecoder::new(Cursor::new(bytes)).is_ok_and(|d| d.has_animation()),
        _ => false,
    }
}

/// Reads an animation; without `play` only its first frame. Slow: for worker threads.
pub(crate) fn decode(bytes: &[u8], format: ImageFormat, play: bool) -> Result<Moving, String> {
    // First only count, so that no more is held in memory than what is shown later.
    let (mut seen, mut kept, mut full) = (0, 0, (0, 0));
    let mut pace = Pace::default();
    for frame in frames(bytes, format)? {
        seen += 1;
        full = frame.buffer().dimensions();
        if pace.keep(lasts(&frame)) {
            kept += 1;
        }
        if !play && seen == 2 {
            break;
        }
        if play && fitting(kept, full.0, full.1).is_none() {
            return Err("The animation is too long. Use a shorter one.".into());
        }
    }
    if seen == 0 {
        return Err("The picture is damaged.".into());
    }
    let count = if play { kept } else { 1 };
    let size = fitting(count, full.0, full.1).ok_or("The picture is too large.")?;

    let mut out: Vec<Still> = Vec::with_capacity(count);
    let mut pace = Pace::default();
    for frame in frames(bytes, format)? {
        let lasts = lasts(&frame);
        if !pace.keep(lasts) {
            if let Some(last) = out.last_mut() {
                last.lasts += lasts;
            }
            continue;
        }
        if out.len() == count {
            break;
        }
        let mut pixels = frame.into_buffer();
        if size != full {
            pixels = imageops::resize(&pixels, size.0, size.1, imageops::FilterType::Triangle);
        }
        // gpui takes BGRA.
        for p in pixels.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        out.push(Still {
            image: Arc::new(RenderImage::new(vec![Frame::new(pixels)])),
            lasts,
        });
    }
    if out.is_empty() {
        return Err("The picture is damaged.".into());
    }
    Ok(Moving {
        frames: out,
        at: 0,
        animated: seen > 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Rgba, RgbaImage};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A GIF whose frames last `delay` ms and get redder one by one.
    fn gif(count: u8, delay: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = GifEncoder::new(&mut out);
        for i in 0..count {
            let pixels = RgbaImage::from_pixel(4, 2, Rgba([i * 20, 0, 0, 255]));
            let delay = Delay::from_numer_denom_ms(delay, 1);
            encoder
                .encode_frame(Frame::from_parts(pixels, 0, 0, delay))
                .unwrap();
        }
        drop(encoder);
        out
    }

    #[test]
    fn plays_all_frames_and_starts_over() {
        let mut m = decode(&gif(3, 100), ImageFormat::Gif, true).unwrap();
        assert!(m.animated);
        assert_eq!(m.frames.len(), 3);
        assert_eq!(m.wait(), Some(ms(100)));
        let first = m.image().id;
        m.advance();
        assert_ne!(m.image().id, first);
        m.advance();
        // Blue, green, red, alpha.
        let red = m.image().as_bytes(0).unwrap()[..4].to_vec();
        assert!(red[0] < 5 && red[2] > 30, "{red:?}");
        m.advance();
        assert_eq!(m.image().id, first);
    }

    #[test]
    fn a_fast_animation_loses_frames_but_not_speed() {
        let m = decode(&gif(10, 20), ImageFormat::Gif, true).unwrap();
        assert_eq!(m.frames.len(), 4);
        assert_eq!(m.frames.iter().map(|f| f.lasts).sum::<Duration>(), ms(200));
    }

    #[test]
    fn no_delay_means_a_tenth_of_a_second() {
        let m = decode(&gif(2, 0), ImageFormat::Gif, true).unwrap();
        assert_eq!(m.wait(), Some(ms(100)));
    }

    #[test]
    fn switched_off_keeps_the_first_frame() {
        let m = decode(&gif(3, 100), ImageFormat::Gif, false).unwrap();
        assert!(m.animated);
        assert_eq!((m.frames.len(), m.wait()), (1, None));
        let one = decode(&gif(1, 100), ImageFormat::Gif, true).unwrap();
        assert!(!one.animated);
        assert_eq!(one.wait(), None);
    }

    #[test]
    fn a_cut_off_file_plays_what_is_there() {
        let whole = gif(3, 100);
        let m = decode(&whole[..whole.len() - 12], ImageFormat::Gif, true).unwrap();
        assert!(!m.frames.is_empty());
        assert!(decode(&whole[..8], ImageFormat::Gif, true).is_err());
    }

    #[test]
    fn many_frames_are_scaled_to_fit() {
        assert_eq!(fitting(10, 1920, 1080), Some((1920, 1080)));
        let (w, h) = fitting(100, 1920, 1080).unwrap();
        assert!(w < 1920 && 100 * w as u64 * h as u64 * 4 <= TOTAL_BYTES);
        assert_eq!(fitting(5000, 1920, 1080), None);
        // Small to begin with is fine as long as it fits.
        assert_eq!(fitting(100, 200, 100), Some((200, 100)));
    }
}
