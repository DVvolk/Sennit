//! Which messages of a long chat are really drawn. Only those near the visible part are; an
//! empty space of the same height stands in for the others, so scrolling stays as it was
//! while the cost of a frame no longer grows with the chat.
use super::chat_log::{ChatLog, Style};
use gpui_kit::component::text::TextViewState;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// A piece of the log, from top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Part {
    /// The message at this index.
    Row(usize),
    /// Room for messages that are not drawn.
    Space(f32),
}

/// Everything but the width that decides how high a message is. A change measures them again.
#[derive(Clone, PartialEq)]
pub(super) struct Look {
    pub chat: Option<i64>,
    pub show_tools: bool,
    pub previews: bool,
    pub times: bool,
    pub style: Style,
    pub font: Pixels,
    pub theme_font: Pixels,
    pub families: (SharedString, SharedString),
}

/// What is remembered about the messages between frames.
#[derive(Default)]
pub(super) struct Rows {
    look: Option<Look>,
    width: Pixels,
    heights: HashMap<i64, f32>,
    /// Where each measured message starts, from the top of the log.
    tops: HashMap<i64, f32>,
    /// Text that changed after it was measured (a long reply is parsed in the background).
    changed: HashSet<i64>,
    /// The parsed text of each message. Kept here, as gpui forgets what is not drawn.
    texts: HashMap<i64, (Entity<TextViewState>, Subscription)>,
}

impl Rows {
    /// Forgets what no longer applies, before drawing the messages `ids`.
    pub(super) fn prepare(&mut self, look: Look, ids: &[i64]) {
        if self.look.as_ref().map(|l| l.chat) != Some(look.chat) {
            self.texts.clear();
        }
        if self.look.as_ref() != Some(&look) {
            self.heights.clear();
            self.look = Some(look);
        }
        if self.texts.len() > ids.len() || self.heights.len() > ids.len() {
            let ids: HashSet<i64> = ids.iter().copied().collect();
            self.texts.retain(|id, _| ids.contains(id));
            self.heights.retain(|id, _| ids.contains(id));
            self.changed.retain(|id| ids.contains(id));
        }
    }

    /// The parts to draw, for the visible piece `view` of the log. `gap` is the space between
    /// messages, and above the first one.
    pub(super) fn parts(
        &self,
        ids: &[i64],
        view: Range<f32>,
        gap: f32,
        window: &Window,
        cx: &App,
    ) -> Vec<Part> {
        let heights: Vec<Option<f32>> =
            ids.iter().map(|id| self.heights.get(id).copied()).collect();
        plan(&heights, view, gap, |i| {
            // What is selected can still be copied after scrolling on.
            self.changed.contains(&ids[i])
                || self.texts.get(&ids[i]).is_some_and(|(text, _)| {
                    let text = text.read(cx);
                    text.focus_handle().is_focused(window) || !text.selected_text().is_empty()
                })
        })
    }

    /// Works out where the messages `ids` start; the first one is `head` below the top.
    pub(super) fn place(&mut self, ids: &[i64], head: f32, gap: f32) {
        self.tops.clear();
        let mut top = head;
        for id in ids {
            self.tops.insert(*id, top);
            // What comes after one that is not measured is not known.
            let Some(height) = self.heights.get(id) else {
                break;
            };
            top += height + gap;
        }
    }

    /// Where a message starts, once everything above it is measured.
    pub(super) fn top_of(&self, id: i64) -> Option<f32> {
        self.tops.get(&id).copied()
    }

    pub(super) fn height_of(&self, id: i64) -> Option<f32> {
        self.heights.get(&id).copied()
    }

    /// How many messages have their text here.
    pub(super) fn text_count(&self) -> usize {
        self.texts.len()
    }

    /// The text of a message as it is shown, unless it is still being parsed.
    pub(super) fn parsed(&self, id: i64, cx: &App) -> Option<Entity<TextViewState>> {
        let (text, _) = self.texts.get(&id)?;
        (!text.read(cx).is_parsing()).then(|| text.clone())
    }

    pub(super) fn all_parsed(&self, cx: &App) -> Vec<(i64, Entity<TextViewState>)> {
        let ids = self.texts.keys();
        ids.filter_map(|id| Some((*id, self.parsed(*id, cx)?)))
            .collect()
    }

    /// The text the user has selected, once they let go of the mouse.
    pub(super) fn selection(&self, cx: &App) -> Option<String> {
        self.texts.values().find_map(|(text, _)| {
            let text = text.read(cx);
            let selected = (!text.is_selecting()).then(|| text.selected_text())?;
            (!selected.trim().is_empty()).then_some(selected)
        })
    }

    pub(super) fn clear_selection(&self, cx: &mut Context<ChatLog>) {
        for (text, _) in self.texts.values() {
            if !text.read(cx).selected_text().is_empty() {
                text.update(cx, |text, cx| text.clear_selection(cx));
            }
        }
    }

    /// The parsed text of a message.
    pub(super) fn text(
        &mut self,
        id: i64,
        markdown: &str,
        cx: &mut Context<ChatLog>,
    ) -> Entity<TextViewState> {
        if let Some((text, _)) = self.texts.get(&id) {
            let text = text.clone();
            text.update(cx, |text, cx| text.set_text(markdown, cx));
            return text;
        }
        let text = cx.new(|cx| TextViewState::markdown(markdown, cx));
        let watch = cx.observe(&text, move |log, _, cx| {
            log.rows.changed.insert(id);
            log.finder.stale = true;
            cx.notify();
        });
        self.texts.insert(id, (text.clone(), watch));
        text
    }

    /// Takes over the heights of the drawn messages. Returns whether the log has to be drawn
    /// again: it became wider or narrower, so the space kept for the others is wrong.
    pub(super) fn measured(&mut self, width: Pixels, drawn: &[(i64, f32)], all: bool) -> bool {
        let resized = self.width != width;
        if resized {
            self.width = width;
            self.heights.clear();
        }
        for (id, height) in drawn {
            // Less is only rounding, and would move everything below by a pixel.
            let known = self.heights.entry(*id).or_insert(*height);
            if (*known - height).abs() > 1. {
                *known = *height;
            }
            self.changed.remove(id);
        }
        resized && !all
    }
}

/// The heights of parts that start at `tops`, `gap` apart; `last` is that of the last one.
///
/// gpui reports whole pixels, while the layout adds up fractions. Hundreds of rounded heights
/// would be off by a visible amount together; from one top to the next the error stays below
/// a pixel however many there are.
pub(super) fn heights_between(tops: &[f32], gap: f32, last: f32) -> Vec<f32> {
    let mut heights: Vec<f32> = tops.windows(2).map(|t| t[1] - t[0] - gap).collect();
    if !tops.is_empty() {
        heights.push(last);
    }
    heights
}

/// Draws what is within a screen of `view`, and leaves room for the rest. `keep` tells which
/// other messages have to be drawn anyway.
fn plan(
    heights: &[Option<f32>],
    view: Range<f32>,
    gap: f32,
    keep: impl Fn(usize) -> bool,
) -> Vec<Part> {
    let screen = view.end - view.start;
    // The newest messages are not measured yet, which moves nothing. One further up would.
    let measured = heights.iter().rposition(|h| h.is_some());
    let holes = measured.is_some_and(|last| heights[..last].iter().any(|h| h.is_none()));
    if screen <= 0. || holes {
        return (0..heights.len()).map(Part::Row).collect();
    }
    // The end is always drawn: scrolling to it takes effect after this was decided.
    let mut below = 0.;
    let mut tail = heights.len();
    while tail > 0 && below < 2. * screen {
        tail -= 1;
        below += heights[tail].unwrap_or(0.) + gap;
    }
    let near = view.start - screen..view.end + screen;
    let mut parts = Vec::new();
    let mut top = gap;
    for (i, height) in heights.iter().enumerate() {
        let h = height.unwrap_or(0.);
        let visible = top + h >= near.start && top <= near.end;
        if height.is_none() || i >= tail || visible || keep(i) {
            parts.push(Part::Row(i));
        } else if let Some(Part::Space(space)) = parts.last_mut() {
            *space += gap + h;
        } else {
            parts.push(Part::Space(h));
        }
        top += h + gap;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAP: f32 = 20.;

    /// The height of the log as drawn, which must not depend on what is left out.
    fn total(parts: &[Part], heights: &[Option<f32>]) -> f32 {
        parts
            .iter()
            .map(|p| match p {
                Part::Row(i) => heights[*i].unwrap_or(0.) + GAP,
                Part::Space(h) => h + GAP,
            })
            .sum()
    }

    fn rows(parts: &[Part]) -> Vec<usize> {
        parts
            .iter()
            .filter_map(|p| match p {
                Part::Row(i) => Some(*i),
                Part::Space(_) => None,
            })
            .collect()
    }

    #[core::prelude::v1::test]
    fn only_messages_near_the_visible_part_and_the_end_are_drawn() {
        // Each takes 100 with its gap; the screen shows 40 to 42.
        let heights = vec![Some(80.); 100];
        let parts = plan(&heights, 4020. ..4220., GAP, |_| false);
        let drawn = rows(&parts);
        assert_eq!(drawn.first(), Some(&38));
        assert!((38..=44).all(|i| drawn.contains(&i)));
        assert!(!drawn.contains(&60));
        assert!((96..100).all(|i| drawn.contains(&i)));
        assert_eq!(parts.len(), drawn.len() + 2);
        assert_eq!(total(&parts, &heights), total(&[], &[]) + 100. * 100.);
    }

    #[core::prelude::v1::test]
    fn a_kept_message_splits_the_space_and_moves_nothing() {
        let heights = vec![Some(80.); 100];
        let parts = plan(&heights, 9000. ..9200., GAP, |i| i == 10);
        assert_eq!(
            parts[..3],
            [Part::Space(980.), Part::Row(10), Part::Space(7580.)]
        );
        assert_eq!(total(&parts, &heights), 100. * 100.);
    }

    #[core::prelude::v1::test]
    fn rounding_does_not_add_up() {
        // 600 messages of 22.7, whose positions and heights are reported in whole pixels.
        let tops: Vec<f32> = (0..600).map(|i| (i as f32 * 42.7).round()).collect();
        let heights = heights_between(&tops, GAP, 23.);
        assert_eq!(heights.len(), 600);
        let total: f32 = heights.iter().map(|h| h + GAP).sum();
        assert!((total - 600. * 42.7).abs() < 1.5, "{total}");
        assert!(heights_between(&[], GAP, 0.).is_empty());
    }

    #[core::prelude::v1::test]
    fn everything_is_drawn_until_it_is_measured() {
        let all: Vec<usize> = (0..50).collect();
        assert_eq!(rows(&plan(&[None; 50], 0. ..200., GAP, |_| false)), all);
        // Earlier messages were added above measured ones.
        let mut heights = vec![Some(80.); 50];
        heights[3] = None;
        assert_eq!(rows(&plan(&heights, 0. ..200., GAP, |_| false)), all);
        // The log itself was never on screen.
        assert_eq!(rows(&plan(&[Some(80.); 50], 0. ..0., GAP, |_| false)), all);
        // Only the newest is new: the rest can stay out.
        let mut heights = vec![Some(80.); 50];
        heights[49] = None;
        let drawn = rows(&plan(&heights, 0. ..200., GAP, |_| false));
        assert!(drawn.contains(&49) && !drawn.contains(&20));
    }
}
