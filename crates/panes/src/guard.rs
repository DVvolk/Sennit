//! The process between the app and a pane program, which ends the program and everything it
//! started once the app is gone.

/// The app started with this first argument is the guard.
pub const GUARD_ARG: &str = "--pane-guard";

/// Runs the guard until its program ends. `args` is what follows [`GUARD_ARG`].
pub fn run(_args: impl Iterator<Item = std::ffi::OsString>) -> i32 {
    eprintln!("the guard of pane programs is not there yet");
    2
}
