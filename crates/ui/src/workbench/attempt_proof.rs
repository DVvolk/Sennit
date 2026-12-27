//! Proof view for a whole attempt: how many parts of everything it changed the check notices,
//! so that attempts can be compared by more than "the check passed".
use super::proof_view::{score, Tally};
use super::Workbench;
use crate::proof::{self, Job, Mark, Part};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub(crate) struct AttemptProof {
    parts: Vec<(Part, Mark)>,
    /// Set while it runs or waits for its turn; setting the flag ends it.
    stop: Option<Arc<AtomicBool>>,
    /// Its turn has come: attempts are judged one after the other, or they would slow each
    /// other down until checks run out of time.
    begun: bool,
    error: Option<String>,
}

impl Drop for AttemptProof {
    fn drop(&mut self) {
        if let Some(s) = &self.stop {
            s.store(true, Ordering::Relaxed);
        }
    }
}

impl AttemptProof {
    pub(super) fn running(&self) -> bool {
        self.stop.is_some()
    }

    fn tally(&self) -> Tally {
        Tally::of(self.parts.iter().map(|(_, m)| (m, false)))
    }

    /// Which files have parts that nothing notices, each once.
    fn loose_files(&self, folder: &std::path::Path) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (part, mark) in &self.parts {
            if matches!(mark, Mark::Loose | Mark::Unread) {
                let rel = part.path.strip_prefix(folder).unwrap_or(&part.path);
                let rel = rel.display().to_string();
                if !out.contains(&rel) {
                    out.push(rel);
                }
            }
        }
        out
    }
}

enum Step {
    Begun,
    Mark(usize, Mark),
    Failed(String),
}

impl Workbench {
    /// Judges every part of what an attempt changed.
    pub(super) fn prove_attempt(&mut self, group: i64, attempt: i64, cx: &mut Context<Self>) {
        let data = self.root.clone();
        let turn = self.attempts.proof_turn.clone();
        let Some((g, i)) = self.find_attempt(group, attempt) else {
            return;
        };
        let (command, prefix) = (g.row.check.clone(), g.prefix());
        let e = &mut g.entries[i];
        let Some(Ok(changes)) = &e.changes else {
            return;
        };
        let dir = PathBuf::from(&e.row.dir);
        let parts = proof::parts_of_patch(&changes.patch, &dir);
        let stop = Arc::new(AtomicBool::new(false));
        e.proof = Some(AttemptProof {
            parts: parts.iter().map(|p| (p.clone(), Mark::Waiting)).collect(),
            stop: Some(stop.clone()),
            begun: false,
            error: None,
        });
        let job = Job {
            data,
            folder: dir.join(prefix),
            command,
            parts,
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let flag = stop.clone();
        std::thread::spawn(move || {
            let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
            if flag.load(Ordering::Relaxed) {
                return;
            }
            let _ = tx.send(Step::Begun);
            let r = proof::run(&job, &flag, |i, m| {
                let _ = tx.send(Step::Mark(i, m));
            });
            if let Err(e) = r {
                let _ = tx.send(Step::Failed(e));
            }
        });
        cx.spawn(async move |this, cx| loop {
            let step = rx.recv().await;
            let going = this.update(cx, |this, cx| {
                // It may be stopped, started again, or gone with its attempt.
                let Some(p) = this
                    .find_attempt(group, attempt)
                    .and_then(|(g, i)| g.entries[i].proof.as_mut())
                    .filter(|p| p.stop.as_ref().is_some_and(|s| Arc::ptr_eq(s, &stop)))
                else {
                    return false;
                };
                let going = step.is_some();
                match step {
                    Some(Step::Begun) => p.begun = true,
                    Some(Step::Mark(i, mark)) => p.parts[i].1 = mark,
                    Some(Step::Failed(e)) => p.error = Some(e),
                    None => p.stop = None,
                }
                cx.notify();
                going
            });
            if !going.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    fn forget_attempt_proof(&mut self, group: i64, attempt: i64, cx: &mut Context<Self>) {
        if let Some((g, i)) = self.find_attempt(group, attempt) {
            g.entries[i].proof = None;
        }
        cx.notify();
    }

    /// The result, the progress, or nothing if it was not asked for.
    pub(super) fn attempt_proof_line(
        &self,
        p: &AttemptProof,
        folder: &std::path::Path,
        (group, attempt): (i64, i64),
        key: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let line = |color: Hsla, text: String| {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .text_sm()
                .text_color(color)
                .child(crate::widgets::dot(color))
                .child(div().min_w_0().child(text))
        };
        if p.stop.is_some() {
            let todo = |m: &Mark| matches!(m, Mark::Waiting | Mark::Checking);
            let left = p.parts.iter().filter(|(_, m)| todo(m)).count();
            let text = if p.begun {
                format!("Taking out each change, {left} to go")
            } else {
                "Waiting for another attempt's turn".into()
            };
            return line(theme.info, text)
                .child(div().flex_1())
                .child(
                    Button::new(("attempt-proof-stop", key))
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::X))
                        .tooltip("Stop")
                        .on_click(cx.listener(move |this, _, _w, cx| {
                            this.forget_attempt_proof(group, attempt, cx)
                        })),
                )
                .into_any_element();
        }
        if let Some(e) = &p.error {
            return crate::widgets::banner(e.clone(), theme.warning)
                .text_xs()
                .into_any_element();
        }
        let t = p.tally();
        let (text, rest) = score(&t);
        let color = if t.loose + t.unread > 0 {
            theme.warning
        } else if t.proven > 0 {
            theme.success
        } else {
            theme.muted_foreground
        };
        let loose = p.loose_files(folder);
        let tip = match loose.len() {
            0 => "Proven: the check fails when that change is taken out.".to_string(),
            _ => format!(
                "Proven: the check fails when that change is taken out.\nNothing notices changes in:\n{}",
                loose.join("\n")
            ),
        };
        div()
            .id(("attempt-proof", key))
            .child(line(color, text))
            .when(!rest.is_empty(), |d| {
                d.child(
                    div()
                        .pl_3()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(rest),
                )
            })
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .into_any_element()
    }
}

/// Lets one attempt at a time have its parts judged.
pub(crate) type Turn = Arc<Mutex<()>>;
