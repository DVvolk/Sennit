//! Pane programs: separate programs that fill a pane of the window. This crate starts them and
//! speaks their protocol (`docs/PANES.md`); drawing is up to `ui`.
pub mod guard;
pub mod io;
pub mod limits;
pub mod manifest;
pub mod messages;
pub mod process;
pub mod saved;
pub mod token;

pub use limits::Refused;
pub use manifest::{Manifest, ManifestError};
pub use messages::{Format, FromProgram, Mods, PointerKind, TextStyle, Theme, ToProgram, Widget};
pub use process::{end_all, start, Error, Event, Program, Start};
pub use saved::{Saved, Source};
