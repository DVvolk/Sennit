//! The multiple-choice questions Claude asks during a reply (`AskUserQuestion`): one at a time
//! above the composer, with a box for an answer of your own.
use super::chat::UNREAD;
use super::chat_marks::first_words;
use super::palette::Pick;
use super::{ActiveRun, Workbench};
use crate::shape::Corners as _;
use crate::widgets::banner;
use agents::{Answer, Choice};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Instant;

/// How the stored tool line of an answered question starts.
const ANSWERED: &str = "You answered: ";

/// How the tool line of a question the user skipped starts.
const SKIPPED: &str = "Skipped: ";

/// Whether a tool line is about a skipped question, which is no failure.
pub(crate) fn is_skipped(line: &str) -> bool {
    line.starts_with(SKIPPED)
}

/// Whether a stored tool line holds the user's answers, which count as part of the conversation.
pub(crate) fn is_answer(line: &str) -> bool {
    line.starts_with(ANSWERED)
}

/// The answers as kept in the history, one line per question.
fn answer_text(choices: &[Choice], answers: &[Vec<String>]) -> String {
    let lines: Vec<String> = choices
        .iter()
        .zip(answers)
        .map(|(c, a)| format!("{} → {}", c.question, a.join(", ")))
        .collect();
    format!("{ANSWERED}{}", lines.join("\n"))
}

/// What the user picked and typed so far.
#[derive(Debug, Default)]
struct Picks {
    /// The question on screen.
    step: usize,
    /// Per question, the options picked.
    picked: Vec<Vec<usize>>,
    /// Per question, the user's own answer.
    typed: Vec<String>,
}

impl Picks {
    fn new(questions: usize) -> Self {
        Self {
            step: 0,
            picked: vec![Vec::new(); questions],
            typed: vec![String::new(); questions],
        }
    }

    /// Picks option `i`, or drops it again where several can be picked.
    fn pick(&mut self, i: usize, multi: bool) {
        let picked = &mut self.picked[self.step];
        if !multi {
            *picked = vec![i];
            self.typed[self.step].clear();
        } else if picked.contains(&i) {
            picked.retain(|p| *p != i);
        } else {
            picked.push(i);
            picked.sort_unstable();
        }
    }

    /// Takes the user's own answer. It replaces the picked option where only one can be given.
    fn write(&mut self, text: &str, multi: bool) {
        self.typed[self.step] = text.trim().to_owned();
        if !multi && !self.typed[self.step].is_empty() {
            self.picked[self.step].clear();
        }
    }

    fn answered(&self) -> bool {
        !self.picked[self.step].is_empty() || !self.typed[self.step].is_empty()
    }

    /// Goes to the next question; false after the last one.
    fn next(&mut self) -> bool {
        let more = self.step + 1 < self.picked.len();
        self.step += usize::from(more);
        more
    }

    fn answers(&self, choices: &[Choice]) -> Vec<Vec<String>> {
        let one = |(i, c): (usize, &Choice)| {
            let labels = self.picked[i].iter().filter_map(|o| c.options.get(*o));
            let mut all: Vec<String> = labels.map(|o| o.label.clone()).collect();
            all.extend(Some(self.typed[i].clone()).filter(|t| !t.is_empty()));
            all
        };
        choices.iter().enumerate().map(one).collect()
    }
}

/// The answers being given to one `agents::Question`.
pub struct ChoiceForm {
    picks: Picks,
    input: Entity<InputState>,
    _events: Subscription,
}

impl ChoiceForm {
    pub(super) fn new(questions: usize, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Or your own answer"));
        let events = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::PressEnter { .. } => this.answer_choice(Step::Next, window, cx),
                // The button beside it depends on there being text.
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        });
        Self {
            picks: Picks::new(questions),
            input,
            _events: events,
        }
    }
}

/// What the user pressed.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    Pick(usize),
    Next,
    Back,
    Skip,
}

impl Workbench {
    fn answer_choice(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current else {
            return;
        };
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        // A double click on the question before must not answer this one unread.
        if run.question_since.is_some_and(|t| t.elapsed() < UNREAD) {
            return;
        }
        let Some(q) = run.questions.first() else {
            return;
        };
        let Some(form) = run.forms.get_mut(&q.id) else {
            return;
        };
        let multi = q.choices[form.picks.step].multi;
        let text = form.input.read(cx).value().to_string();
        form.picks.write(&text, multi);
        let done = match step {
            Step::Skip => true,
            Step::Back => {
                form.picks.step = form.picks.step.saturating_sub(1);
                false
            }
            Step::Pick(i) => {
                form.picks.pick(i, multi);
                if multi {
                    cx.notify();
                    return;
                }
                !form.picks.next()
            }
            Step::Next if !form.picks.answered() => return,
            Step::Next => !form.picks.next(),
        };
        run.question_since = Some(Instant::now());
        cx.notify();
        if !done {
            let text = form.picks.typed[form.picks.step].clone();
            form.input.update(cx, |s, cx| s.set_value(text, window, cx));
            return;
        }
        let answers = form.picks.answers(&q.choices);
        let q = run.questions.remove(0);
        run.forms.remove(&q.id);
        let (line, answer) = if step == Step::Skip {
            run.said_no.push(q.call.tool_use_id.clone());
            let line = format!("{SKIPPED}{}", q.choices[0].question);
            (line, Answer::Deny)
        } else {
            let line = answer_text(&q.choices, &answers);
            (line, Answer::Choices(answers))
        };
        let mut cards = run.tools.iter_mut();
        if let Some(card) = cards.find(|t| t.id == q.call.tool_use_id) {
            card.summary = line;
        }
        if !run.input.as_ref().is_some_and(|i| i.answer(&q, &answer)) {
            self.chat_notice(chat_id, "The reply was already over.".into());
        }
    }

    /// The options of the question at the top of `run`, as a list for the keyboard.
    pub(super) fn choice_picks(&self, run: &ActiveRun) -> Option<(String, Vec<Pick>)> {
        let q = run.questions.first()?;
        let form = run.forms.get(&q.id)?;
        let step = form.picks.step;
        let choice = q.choices.get(step)?;
        let pick = |icon, label: &str, press: Step| {
            let asked = q.id.clone();
            Pick::new(icon, label, move |this, window, cx| {
                // The list belongs to one of the questions of one call.
                let form = this.run_here().and_then(|r| r.forms.get(&asked));
                if form.is_some_and(|f| f.picks.step != step) || !this.is_asked(&asked, cx) {
                    return;
                }
                this.answer_choice(press, window, cx);
                let run = this.run_here();
                let same = run.and_then(|r| r.questions.first());
                if same.is_some_and(|q| q.id == asked) {
                    if let Some((title, rows)) = run.and_then(|r| this.choice_picks(r)) {
                        this.open_picks(title, rows, window, cx);
                    }
                }
            })
        };
        let mut rows = Vec::new();
        for (i, o) in choice.options.iter().enumerate() {
            let label = if o.description.is_empty() {
                o.label.clone()
            } else {
                format!("{} · {}", o.label, first_words(&o.description, 60))
            };
            let on = form.picks.picked[step].contains(&i);
            rows.push(pick(IconName::Circle, &label, Step::Pick(i)).checked(on));
        }
        if choice.multi && !form.picks.picked[step].is_empty() {
            let last = step + 1 == q.choices.len();
            let label = if last { "Send these" } else { "Next question" };
            rows.push(pick(IconName::ArrowUp, label, Step::Next));
        }
        let input = form.input.clone();
        rows.push(Pick::new(
            IconName::Pencil,
            "Type an answer of your own…",
            move |_, window, cx| input.update(cx, |s, cx| s.focus(window, cx)),
        ));
        if step > 0 {
            rows.push(pick(IconName::ArrowLeft, "Back", Step::Back));
        }
        let skip = "Skip: Claude decides by itself";
        rows.push(pick(IconName::X, skip, Step::Skip));
        Some((choice.question.clone(), rows))
    }

    /// The question at the top of `run`, if it is one with options.
    pub(super) fn choice_bar(&self, run: &ActiveRun, cx: &mut Context<Self>) -> Option<AnyElement> {
        let q = run.questions.first()?;
        let form = run.forms.get(&q.id)?;
        let (step, count) = (form.picks.step, q.choices.len());
        let choice = q.choices.get(step)?;
        let theme = cx.theme().clone();
        let press = |step| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                this.answer_choice(step, window, cx)
            })
        };

        let mut options = div()
            .id("choice-options")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(300.))
            .overflow_y_scroll();
        for (i, o) in choice.options.iter().enumerate() {
            let picked = form.picks.picked[step].contains(&i);
            let mark = if picked {
                IconName::CircleCheck
            } else {
                IconName::Circle
            };
            options = options.child(
                div()
                    .id(("choice", i))
                    .flex()
                    .flex_none()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .corners_md()
                    .border_1()
                    .border_color(if picked { theme.primary } else { theme.border })
                    .bg(theme.background)
                    .hover(|s| s.border_color(theme.primary))
                    .cursor_pointer()
                    .on_click(press(Step::Pick(i)))
                    .when(choice.multi || picked, |d| {
                        d.child(Icon::new(mark).small().flex_none().mt_0p5())
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_color(theme.foreground).child(o.label.clone()))
                            .when(!o.description.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(o.description.clone()),
                                )
                            })
                            .when(!o.preview.is_empty(), |d| {
                                d.child(
                                    div()
                                        .mt_1()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(o.preview.clone()),
                                )
                            }),
                    ),
            );
        }

        let mut title = String::from("Claude asks");
        if !choice.header.is_empty() {
            title.push_str(&format!(" · {}", choice.header));
        }
        if count > 1 {
            title.push_str(&format!(" ({} of {count})", step + 1));
        }
        let typed = !form.input.read(cx).value().trim().is_empty();
        let ready = typed || !form.picks.picked[step].is_empty();
        let last = step + 1 == count;
        let own = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&form.input).small()),
            )
            .child(
                Button::new("choice-next")
                    .small()
                    .primary()
                    .label(if last { "Send" } else { "Next" })
                    .disabled(!ready)
                    .on_click(press(Step::Next)),
            );
        let more = run.questions.len() - 1;
        let foot = div()
            .flex()
            .items_center()
            .gap_1p5()
            .when(step > 0, |d| {
                d.child(
                    Button::new("choice-back")
                        .xsmall()
                        .label("Back")
                        .on_click(press(Step::Back)),
                )
            })
            .child(
                Button::new("choice-skip")
                    .xsmall()
                    .ghost()
                    .label(if count > 1 { "Skip all" } else { "Skip" })
                    .tooltip("Claude decides by itself")
                    .on_click(press(Step::Skip)),
            )
            .when(choice.multi, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Pick one or more"),
                )
            })
            .when(more > 0, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("{more} more after this")),
                )
            });
        Some(
            banner(title, theme.primary)
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .min_w_0()
                        .text_color(theme.foreground)
                        .child(choice.question.clone()),
                )
                .child(options)
                .child(own)
                .child(foot)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(question: &str, multi: bool) -> Choice {
        let option = |label: &str| agents::ChoiceOption {
            label: label.into(),
            ..Default::default()
        };
        Choice {
            question: question.into(),
            multi,
            options: vec![option("Red"), option("Blue")],
            ..Default::default()
        }
    }

    #[core::prelude::v1::test]
    fn collects_an_answer_per_question() {
        let choices = [choice("One?", false), choice("Many?", true)];
        let mut p = Picks::new(2);
        assert!(!p.answered());
        p.pick(0, false);
        p.pick(1, false);
        assert!(p.answered() && p.next());
        assert!(!p.answered(), "the second one is still open");
        p.pick(1, true);
        p.pick(0, true);
        p.write(" Green ", true);
        assert!(!p.next(), "that was the last one");
        let answers = p.answers(&choices);
        assert_eq!(answers, [vec!["Blue"], vec!["Red", "Blue", "Green"]]);
        let line = answer_text(&choices, &answers);
        assert_eq!(line, "You answered: One? → Blue\nMany? → Red, Blue, Green");
        assert!(is_answer(&line));
    }

    #[core::prelude::v1::test]
    fn picking_again_drops_an_option_where_several_can_be_picked() {
        let mut p = Picks::new(1);
        p.pick(1, true);
        p.pick(1, true);
        assert!(!p.answered());
    }

    #[core::prelude::v1::test]
    fn the_last_thing_done_counts_where_one_answer_is_wanted() {
        let choices = [choice("One?", false)];
        let mut p = Picks::new(1);
        p.pick(0, false);
        p.write("Green", false);
        assert_eq!(p.answers(&choices), [vec!["Green"]]);
        p.pick(1, false);
        assert_eq!(p.answers(&choices), [vec!["Blue"]]);
    }
}
