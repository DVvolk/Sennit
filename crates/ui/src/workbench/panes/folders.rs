//! The folders a program in the pane can use: its own, the open project, and those the user picked for
//! it. Where the system does not limit files, picking one only tells the program where it is.
use super::super::Workbench;
use super::{from_ext, Spec};
use ::panes::{lock, manifest, Saved, Source, Start, ToProgram};
use gpui_kit::*;
use std::path::{Path, PathBuf};

/// The most folders a program can ask for.
const MOST: usize = 10;
const MAX_NAME: usize = 60;

/// Where a program itself is.
pub(super) fn own(spec: &Spec) -> Vec<PathBuf> {
    let source = match &spec.source {
        Source::Folder(folder) => Some(folder.clone()),
        // Its programs can share files.
        Source::Extension { id, .. } => Some(from_ext::place_of(id)),
        Source::Command(_) => None,
    };
    source.into_iter().chain(named(&spec.command)).collect()
}

/// The folders of the files a command names, such as a script.
fn named(command: &[String]) -> impl Iterator<Item = PathBuf> + '_ {
    let paths = command.iter().skip(1).map(Path::new);
    paths.filter(|p| p.is_absolute()).filter_map(|p| {
        let folder = if p.is_dir() { p } else { p.parent()? };
        Some(folder.to_path_buf())
    })
}

/// Opens the project to the program, which works there. If that would be too much, it works in the
/// folder for its files. Looks at folders: for worker threads.
pub(super) fn prepare(start: &mut Start, data: PathBuf) {
    let Some(lock) = start.lock.as_mut().filter(|_| lock::LIMITS_FILES) else {
        return;
    };
    if lock::can_open(&start.folder) {
        lock.read.push(start.folder.clone());
    } else {
        start.folder.clone_from(&data);
    }
    // Otherwise matplotlib looks for its fonts at every start.
    let place = data.join(".matplotlib").into_os_string();
    start.env.push(("MPLCONFIGDIR".into(), place));
}

/// Whether a program may give a folder this name, which the user reads in the settings.
fn check_name(program: &Saved, id: &str) -> Result<(), String> {
    let fits = !id.trim().is_empty() && id.chars().count() <= MAX_NAME;
    if !fits || id.chars().any(manifest::hidden) {
        return Err(format!(
            "A folder needs a name of at most {MAX_NAME} characters."
        ));
    }
    if program.folders.len() >= MOST && !program.folders.contains_key(id) {
        return Err(format!("A program can have at most {MOST} folders."));
    }
    Ok(())
}

impl Workbench {
    /// The program asks for a folder: the user picks one, or none.
    pub(super) fn pick_pane_folder(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.panes.running.as_ref().map(|r| r.spec.name.clone()) else {
            return;
        };
        let program = self.panes.programs.find(&name);
        let program = program.ok_or("Only a program in the list can have folders.".to_string());
        if let Err(text) = program.and_then(|p| check_name(p, &id)) {
            self.panes.send(ToProgram::Error { text });
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(format!("Choose a folder it may read: {id}").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await.ok().and_then(Result::ok).flatten();
            let Some(folder) = picked.and_then(|l| l.into_iter().next()) else {
                return;
            };
            let asked = folder.clone();
            let fits = cx.background_spawn(async move { lock::can_open(&asked) });
            let fits = fits.await;
            this.update_in(cx, |this, window, cx| {
                if fits {
                    this.set_pane_folder(&name, id, Some(folder), window, cx);
                } else {
                    let text =
                        "This folder has too much in it, such as a whole drive. Pick one inside.";
                    this.panes.send(ToProgram::Error { text: text.into() });
                }
            })
            .ok();
        })
        .detach();
    }

    /// Gives a program a folder or takes it away. What a program can read is settled when it starts,
    /// so one that runs is started again.
    pub(super) fn set_pane_folder(
        &mut self,
        name: &str,
        id: String,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let done = self.change_programs(|list| {
            if let Some(s) = list.iter_mut().find(|s| s.name == name) {
                match folder {
                    Some(folder) => s.folders.insert(id, folder),
                    None => s.folders.remove(&id),
                };
            }
            Ok(())
        });
        let worked = done.is_ok();
        self.panes.programs.notice = done.err().unwrap_or_default();
        if worked && self.program_runs(name) {
            self.restart_pane(window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_script_brings_its_folder() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let command = |args: &[&str]| -> Vec<String> {
            let args = args.iter().map(|a| a.to_string());
            std::iter::once("/bin/python".to_string())
                .chain(args)
                .collect()
        };
        let file = here.join("Cargo.toml");
        let (file, dir) = (file.to_str().unwrap(), here.join("src"));
        let given = command(&["-B", file, "x.py", dir.to_str().unwrap()]);
        assert_eq!(named(&given).collect::<Vec<_>>(), [here, &dir]);
    }

    #[core::prelude::v1::test]
    fn names_of_folders_can_be_read() {
        let mut program = Saved {
            name: "lab".into(),
            title: "Lab".into(),
            source: Source::Command(Vec::new()),
            on: false,
            approved: None,
            project: None,
            folders: Default::default(),
        };
        assert!(check_name(&program, "Market data").is_ok());
        for bad in ["", " ", "a\u{202e}b", "a\nb", &"x".repeat(MAX_NAME + 1)] {
            assert!(check_name(&program, bad).is_err(), "{bad:?}");
        }
        for i in 0..MOST {
            program.folders.insert(i.to_string(), "/x".into());
        }
        assert!(check_name(&program, "one more").is_err());
        assert!(check_name(&program, "3").is_ok());
    }
}
