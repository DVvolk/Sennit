//! Files that were never saved, and where Save As puts a file. An untitled file has a name
//! instead of a path (`Untitled-1`), so everything that asks for a path can tell. UI-free so
//! it can be tested.

use std::path::{Component, Path, PathBuf};

const PREFIX: &str = "Untitled-";

pub fn is_untitled(path: &Path) -> bool {
    !path.has_root() && path.to_str().is_some_and(|p| p.starts_with(PREFIX))
}

/// The first name that is not `taken`.
pub fn free_name(taken: impl Fn(&Path) -> bool) -> PathBuf {
    let mut n = 1;
    loop {
        let name = PathBuf::from(format!("{PREFIX}{n}"));
        if !taken(&name) {
            return name;
        }
        n += 1;
    }
}

/// The file the user means by `typed`: a full path, one from the home folder (`~/`), or one
/// from `base`. `.` and `..` are resolved, so that one file has one path.
pub fn save_path(typed: &str, base: &Path, home: &Path) -> Result<PathBuf, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Enter a file name.".into());
    }
    let folder = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    if typed.ends_with(folder) || typed == "~" || matches!(last_part(typed), "." | "..") {
        return Err("That is a folder. Add a file name.".into());
    }
    let full = match typed.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => base.join(typed),
    };
    let mut out = PathBuf::new();
    for part in full.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    if out.has_root() {
        Ok(out)
    } else {
        Err("Enter a full path.".into())
    }
}

fn last_part(typed: &str) -> &str {
    typed.rsplit('/').next().unwrap_or(typed)
}

/// Which tab to call the active one in the saved session, where the untitled ones are left
/// out: the same tab, or the nearest one before it that is kept.
pub fn active_among(kept: &[bool], active: usize) -> usize {
    let before = kept.iter().take(active + 1).filter(|k| **k).count();
    before.saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untitled_files_are_told_from_real_ones() {
        assert!(is_untitled(Path::new("Untitled-1")));
        assert!(!is_untitled(Path::new("/w/Untitled-1")));
        assert!(!is_untitled(Path::new("notes")));
        let open = [Path::new("Untitled-1"), Path::new("Untitled-3")];
        assert_eq!(free_name(|p| open.contains(&p)), Path::new("Untitled-2"));
    }

    #[cfg(unix)]
    #[test]
    fn finds_the_file_that_is_meant() {
        let to = |t: &str| save_path(t, Path::new("/w/src"), Path::new("/home/me"));
        assert_eq!(to(" a.rs ").unwrap(), Path::new("/w/src/a.rs"));
        assert_eq!(to("../b/./c").unwrap(), Path::new("/w/b/c"));
        assert_eq!(to("/tmp/x").unwrap(), Path::new("/tmp/x"));
        assert_eq!(to("~/x").unwrap(), Path::new("/home/me/x"));
        assert_eq!(to("/../../x").unwrap(), Path::new("/x"));
        for bad in ["", "  ", "/tmp/", "~", "~/", "..", "a/.."] {
            assert!(to(bad).is_err(), "{bad:?}");
        }
        assert!(save_path("a", Path::new(""), Path::new("")).is_err());
    }

    #[test]
    fn the_saved_active_tab_skips_untitled_ones() {
        assert_eq!(active_among(&[true, false, true], 2), 1);
        assert_eq!(active_among(&[true, true, false], 2), 1);
        assert_eq!(active_among(&[false, true], 0), 0);
        assert_eq!(active_among(&[], 0), 0);
    }
}
