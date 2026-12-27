//! Git blame: the status bar says who last changed the line the cursor is on. Off until the
//! user switches it on.
use super::Workbench;
use crate::bridge;
use crate::git::{self, ago, Blame, LineOrigin};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::*;
use std::time::Duration;

actions!(blame, [ToggleBlame]);

const SETTING: &str = "git_blame";
/// The cursor and the text rest this long before git is asked.
const REST: Duration = Duration::from_millis(400);

/// The text a blame belongs to: the tab's editor, its edit count, and the last commit.
type Key = (EntityId, u64, String);

#[derive(Default)]
pub(crate) struct BlameState {
    /// The newest answer; `None` in it when git knows nothing about the file.
    done: Option<(Key, Option<Blame>)>,
    /// Git is asked, or about to be. Only once at a time: it can take seconds.
    running: bool,
    row: usize,
}

impl Workbench {
    fn blame_key(&self) -> Option<Key> {
        if self.remote.is_some() || !self.settings.bool(SETTING) {
            return None;
        }
        let t = self.tabs.get(self.active).filter(|t| t.image.is_none())?;
        if crate::untitled::is_untitled(&t.path) {
            return None;
        }
        let head = self.git.as_ref().map(|g| g.head.clone());
        Some((t.editor.entity_id(), t.edit_gen, head.unwrap_or_default()))
    }

    /// Something about the open file or the cursor may have changed. Cheap when nothing did.
    pub(crate) fn follow_blame(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.blame_key() else {
            self.blame.done = None;
            return;
        };
        let row = self.blame_row(cx);
        if self.blame.row != row {
            self.blame.row = row;
            cx.notify();
        }
        let known = self.blame.done.as_ref().is_some_and(|d| d.0 == key);
        if known || self.blame.running {
            return;
        }
        self.blame.running = true;
        cx.spawn(async move |this, cx| {
            loop {
                let before = this
                    .read_with(cx, |this, _| this.blame_key())
                    .ok()
                    .flatten();
                cx.background_executor().timer(REST).await;
                let next = this.update(cx, |this, cx| {
                    let key = this.blame_key();
                    let known = this.blame.done.as_ref().map(|d| &d.0) == key.as_ref();
                    if key.is_none() || known {
                        this.blame.running = false;
                        return None;
                    }
                    // Typing goes on: wait again.
                    let job = this.tabs.get(this.active).filter(|_| key == before);
                    let job = job.map(|t| {
                        let text = t.editor.read(cx).value().to_string();
                        (t.path.clone(), text, t.encoding)
                    });
                    Some((key, job))
                });
                let (key, (path, text, encoding)) = match next {
                    Ok(Some((Some(key), Some(job)))) => (key, job),
                    Ok(Some(_)) => continue,
                    _ => return,
                };
                let found = bridge::run(async move {
                    tokio::task::spawn_blocking(move || {
                        git::blame(&path, &crate::encoding::encode(&text, encoding).ok()?)
                    })
                    .await
                    .ok()
                    .flatten()
                })
                .await
                .ok()
                .flatten();
                let shown = this.update(cx, |this, cx| {
                    this.blame.done = Some((key, found));
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn blame_row(&self, cx: &App) -> usize {
        self.tabs
            .get(self.active)
            .map_or(0, |t| t.in_use().read(cx).cursor_position().line as usize)
    }

    fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        let on = !self.settings.bool(SETTING);
        self.settings
            .set(&self.db, SETTING, if on { "on" } else { "off" });
        self.info_notice = match (on, self.remote.is_some()) {
            (false, _) => "Git blame is off.",
            (true, false) => {
                "Git blame is on: the status bar shows who last changed the line you are on."
            }
            (true, true) => {
                "Git blame is on, but only works for files on this computer, not on a server."
            }
        }
        .into();
        self.follow_blame(cx);
        cx.notify();
    }

    /// The status bar item. Nothing while the answer for the text on screen is not there.
    pub(crate) fn view_blame(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.blame_key().filter(|_| !self.agent_view.active)?;
        let (_, found) = self.blame.done.as_ref().filter(|d| d.0 == key)?;
        let blame = found.as_ref()?;
        let theme = cx.theme().clone();
        let item = div()
            .id("status-blame")
            .px_2()
            .max_w(px(420.))
            .min_w_0()
            .truncate();
        let c = match blame.line(self.blame_row(cx))? {
            LineOrigin::NotCommitted => {
                return Some(item.child("Not committed yet").into_any_element())
            }
            LineOrigin::Commit(c) => c.clone(),
        };
        let when = ago(crate::usage::now() - c.time);
        let short = c.hash.get(..8).unwrap_or(&c.hash).to_string();
        let tip = SharedString::from(format!(
            "{}\n{}, {when}  ·  {short}\nClick to see the commit.",
            c.summary, c.author
        ));
        let (dir, title) = (blame.dir.clone(), format!("{short}  {}", c.summary));
        Some(
            item.h_full()
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover).text_color(theme.foreground))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_commit_of(dir.clone(), c.hash.clone(), title.clone(), window, cx)
                }))
                .child(
                    div()
                        .truncate()
                        .child(format!("{}, {when}  ·  {}", c.author, c.summary)),
                )
                .into_any_element(),
        )
    }
}

/// Adds the handler to the workbench root.
pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &ToggleBlame, _w, cx| this.toggle_blame(cx)))
}
