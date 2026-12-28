//! The pane beside the editor or the Agent view that a program of the user's fills. The
//! `panes` crate runs the program; here its messages turn into what is on screen.
mod area;
mod canvas;
mod card;
mod widgets;

use super::Workbench;
use crate::bridge;
use ::panes::messages::{SavedBy, PROTOCOL};
use ::panes::{Event, Format, FromProgram, Program, Start, ToProgram, Widget};
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

actions!(panes, [TogglePane]);

/// A picture of the program, ready to draw.
pub(crate) struct Picture {
    image: Arc<RenderImage>,
}

/// The program in the pane.
struct Running {
    program: Option<Program>,
    title: String,
    view: Option<Widget>,
    pictures: HashMap<String, Picture>,
    /// Why there is nothing to see, or no more.
    note: String,
    _events: Task<()>,
}

pub(crate) struct Panes {
    shown: bool,
    layout: Entity<ResizableState>,
    running: Option<Running>,
}

impl Panes {
    pub(crate) fn new(cx: &mut Context<Workbench>) -> Self {
        Self {
            shown: false,
            layout: cx.new(|_| ResizableState::default()),
            running: None,
        }
    }

    fn send(&self, message: ToProgram) {
        if let Some(program) = self.running.as_ref().and_then(|r| r.program.as_ref()) {
            program.send(&message);
        }
    }
}

pub(super) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &TogglePane, _, cx| this.toggle_pane(cx)))
}

/// Decodes a picture. Slow: for worker threads.
fn decode(bytes: &[u8], format: Format) -> Result<Picture, String> {
    let format = match format {
        Format::Png => image::ImageFormat::Png,
        Format::Jpeg => image::ImageFormat::Jpeg,
        Format::Bgra | Format::Rgba => return Err("Send pictures as PNG or JPEG.".into()),
    };
    let mut pixels = image::load_from_memory_with_format(bytes, format)
        .map_err(|e| format!("Could not read the picture: {e}"))?
        .into_rgba8();
    // gpui takes BGRA.
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    Ok(Picture {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
    })
}

impl Workbench {
    fn toggle_pane(&mut self, cx: &mut Context<Self>) {
        self.panes.shown = !self.panes.shown;
        self.panes.send(if self.panes.shown {
            ToProgram::Shown
        } else {
            ToProgram::Hidden
        });
        cx.notify();
    }

    /// Starts a program in the pane, in place of the one that is there.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub(super) fn start_pane(
        &mut self,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = command.first().cloned().unwrap_or_default();
        let folder = self.agent_cwd();
        let start = Start {
            command,
            folder: folder.clone(),
            hello: ToProgram::Hello {
                protocol: PROTOCOL,
                app: format!("{} {}", crate::brand::APP_NAME, crate::update::CURRENT),
                os: std::env::consts::OS.into(),
                folder: self
                    .workspace
                    .as_ref()
                    .map(|f| f.to_string_lossy().into_owned()),
                data_dir: super::data_root()
                    .join("panes")
                    .to_string_lossy()
                    .into_owned(),
                theme: Default::default(),
                mcp_token: String::new(),
                mcp_port: None,
            },
        };
        let started = {
            let _guard = bridge::enter();
            ::panes::start(start)
        };
        let mut running = Running {
            program: None,
            title,
            view: None,
            pictures: HashMap::new(),
            note: "Starting…".into(),
            _events: Task::ready(()),
        };
        match started {
            Err(e) => running.note = e.to_string(),
            Ok((program, mut events)) => {
                running.program = Some(program);
                running._events = cx.spawn_in(window, async move |this, cx| {
                    while let Some(event) = events.recv().await {
                        // One after the other: a program that is too fast has to wait.
                        let event = match event {
                            Event::Message(FromProgram::Image { id, format }, bytes) => {
                                let picture = cx
                                    .background_spawn(async move { decode(&bytes, format) })
                                    .await;
                                this.update(cx, |this, cx| this.pane_picture(id, picture, cx))
                            }
                            event => this.update(cx, |this, cx| this.pane_event(event, cx)),
                        };
                        if event.is_err() {
                            break;
                        }
                    }
                });
            }
        }
        self.panes.running = Some(running);
        self.panes.shown = true;
        cx.notify();
    }

    fn pane_picture(
        &mut self,
        id: String,
        picture: Result<Picture, String>,
        cx: &mut Context<Self>,
    ) {
        match picture {
            Ok(picture) => {
                if let Some(r) = &mut self.panes.running {
                    r.pictures.insert(id, picture);
                    cx.notify();
                }
            }
            Err(text) => self.panes.send(ToProgram::Error { text }),
        }
    }

    fn pane_event(&mut self, event: Event, cx: &mut Context<Self>) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        match event {
            Event::Message(FromProgram::Title { title }, _) => r.title = title,
            Event::Message(FromProgram::View { root }, _) => r.view = Some(root),
            Event::Exited(why) => {
                r.program = None;
                r.note = why;
            }
            Event::Log(line) => {
                eprintln!("[pane] {line}");
                return;
            }
            _ => return,
        }
        cx.notify();
    }

    /// Tells the program about a file that was written, by a chat or the user.
    pub(super) fn pane_file_written(&self, path: &Path, by: Option<i64>) {
        if self
            .workspace
            .as_ref()
            .is_some_and(|folder| path.starts_with(folder))
        {
            self.panes.send(ToProgram::Saved {
                path: path.to_string_lossy().into_owned(),
                by: if by.is_some() {
                    SavedBy::Agent
                } else {
                    SavedBy::User
                },
            });
        }
    }
}
