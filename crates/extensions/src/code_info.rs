//! Questions about one place in a document: what to show when the user points at it, and where
//! the name there is defined. What a module answers is untrusted and checked here.
use crate::manifest::plain_text;
use crate::runtime::safe_relative;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Most bytes of code, and of text, that a hover shows per extension.
const MAX_HOVER: usize = 4 * 1024;
/// Longest path a target may have.
const MAX_PATH: usize = 400;

/// The place in the document an extension is asked about.
#[derive(Debug, Clone, Serialize)]
pub struct PositionRequest {
    pub language: String,
    /// The identifier at the position (may be empty).
    pub word: String,
    /// The text of the line.
    pub line_text: String,
    /// Counted from 0.
    pub line: u32,
    /// In characters, counted from 0.
    pub column: u32,
    pub path: Option<String>,
}

/// What an extension shows about a place: some code and some text, both plain. There is no
/// formatting, so that it cannot contain links or pictures.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct HoverText {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub text: String,
}

impl HoverText {
    /// Cut to size and without invisible characters; `None` if nothing is left.
    pub(crate) fn checked(self) -> Option<Self> {
        let clean = |s: String| {
            let mut out: String = s
                .chars()
                .filter(|c| matches!(c, '\n' | '\t') || plain_text(c.encode_utf8(&mut [0; 4])))
                .collect();
            if out.len() > MAX_HOVER {
                out.truncate(out.floor_char_boundary(MAX_HOVER));
                out.push('…');
            }
            out.trim_end().trim_start_matches('\n').to_string()
        };
        let h = Self {
            code: clean(self.code),
            text: clean(self.text),
        };
        (!h.code.is_empty() || !h.text.is_empty()).then_some(h)
    }
}

/// Where a name is defined, as a module says it.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Target {
    /// Relative to the open folder; the document itself if missing.
    #[serde(default)]
    pub path: Option<String>,
    pub line: u32,
    #[serde(default)]
    pub column: u32,
}

/// Where a name is defined, checked: the document that was asked about, or an existing file
/// inside the open folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub path: PathBuf,
    /// Counted from 0; may be past the end of the file.
    pub line: u32,
    pub column: u32,
}

impl Target {
    pub(crate) fn resolve(self, root: Option<&Path>, doc: Option<&str>) -> Option<Definition> {
        let path = match &self.path {
            None => PathBuf::from(doc?),
            Some(rel) => file_inside(root?, rel)?,
        };
        Some(Definition {
            path,
            line: self.line,
            column: self.column,
        })
    }
}

/// The file `rel` stands for if it is really inside `root`, with symlinks followed.
fn file_inside(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.len() > MAX_PATH {
        return None;
    }
    let rel = safe_relative(rel)?;
    let real_root = root.canonicalize().ok()?;
    let real = real_root.join(rel).canonicalize().ok()?;
    // Under the folder's name as the user opened it, so that an open tab is recognized; the
    // rest is the real path, so no symlink is left to follow.
    let inside = real.strip_prefix(&real_root).ok()?;
    real.is_file().then(|| root.join(inside))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_text_is_cut_and_cleaned() {
        let h = |code: &str, text: &str| {
            HoverText {
                code: code.into(),
                text: text.into(),
            }
            .checked()
        };
        assert_eq!(h("", " \n"), None);
        let ok = h("\nfn a()\n", "one\n\ttwo\u{202E}\u{1b}[31m\u{200B}").unwrap();
        assert_eq!(ok.code, "fn a()");
        assert_eq!(ok.text, "one\n\ttwo[31m");
        let long = h(&"é".repeat(5000), "").unwrap();
        assert!(long.code.len() <= MAX_HOVER + '…'.len_utf8() && long.code.ends_with('…'));
    }

    fn target(path: Option<&str>) -> Target {
        Target {
            path: path.map(str::to_owned),
            line: 3,
            column: 1,
        }
    }

    #[test]
    fn a_target_without_a_path_is_the_document() {
        let d = target(None).resolve(None, Some("/x/doc.rs")).unwrap();
        assert_eq!(d.path, Path::new("/x/doc.rs"));
        assert_eq!((d.line, d.column), (3, 1));
        assert_eq!(target(None).resolve(None, None), None);
        // No folder open (or a remote one): no other file.
        assert_eq!(target(Some("a.rs")).resolve(None, Some("/x/doc.rs")), None);
    }

    #[test]
    fn a_target_is_a_file_inside_the_folder() {
        let base = std::env::temp_dir().join(format!("ext-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("open");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.rs"), "a").unwrap();
        std::fs::write(base.join("secret.rs"), "s").unwrap();
        let go = |p: &str| {
            target(Some(p))
                .resolve(Some(&root), Some("doc"))
                .map(|d| d.path)
        };
        assert_eq!(go("sub/a.rs"), Some(root.join("sub").join("a.rs")));
        let absolute = root.join("sub/a.rs");
        let long = format!("{}a.rs", "x/".repeat(300));
        for bad in [
            "../secret.rs",
            "sub/../../secret.rs",
            "sub/../sub/a.rs",
            absolute.to_str().unwrap(),
            "/etc/passwd",
            "sub",
            "",
            "missing.rs",
            "sub/a.rs\0",
            &long,
        ] {
            assert_eq!(go(bad), None, "{bad:?}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(base.join("secret.rs"), root.join("link.rs")).unwrap();
            symlink(&base, root.join("up")).unwrap();
            symlink(root.join("sub"), root.join("alias")).unwrap();
            symlink(&root, base.join("opened-by-link")).unwrap();
            assert_eq!(go("link.rs"), None);
            assert_eq!(go("up/secret.rs"), None);
            // A link that stays inside leads to the real file.
            assert_eq!(go("alias/a.rs"), Some(root.join("sub/a.rs")));
            let linked = base.join("opened-by-link");
            assert_eq!(
                file_inside(&linked, "sub/a.rs"),
                Some(linked.join("sub/a.rs"))
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
