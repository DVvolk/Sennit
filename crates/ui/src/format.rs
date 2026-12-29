//! Format document: runs the usual command-line formatter for the file's language, if it is
//! installed. Nothing is downloaded or installed; the text goes in on stdin and the
//! formatted text comes back on stdout.
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A formatter invocation: program, arguments, and its name for messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Formatter {
    pub name: &'static str,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Where to run it, if not in the file's own folder.
    pub cwd: Option<PathBuf>,
}

/// How long a formatter may run.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The candidates for a language, in order of preference: (program, args). `{path}` in an
/// argument is replaced by the file's path (formatters use it to pick rules and parsers).
fn candidates(lang: &str, path: &Path) -> Vec<(&'static str, Vec<String>)> {
    let p = path.to_string_lossy().into_owned();
    let v = |a: &[&str]| -> Vec<String> { a.iter().map(|s| s.replace("{path}", &p)).collect() };
    match lang {
        "rust" => vec![("rustfmt", v(&["--edition", &rust_edition(path)]))],
        "python" => vec![
            ("ruff", v(&["format", "--stdin-filename", "{path}", "-"])),
            ("black", v(&["-q", "--stdin-filename", "{path}", "-"])),
        ],
        "javascript" | "typescript" | "tsx" | "css" | "html" | "json" | "yaml" | "markdown" => {
            vec![("prettier", v(&["--stdin-filepath", "{path}"]))]
        }
        "go" => vec![("gofmt", vec![])],
        "c" | "cpp" | "java" | "csharp" => {
            vec![("clang-format", v(&["--assume-filename={path}"]))]
        }
        "bash" => vec![("shfmt", v(&["-filename", "{path}"]))],
        "toml" => vec![("taplo", v(&["format", "-"]))],
        "php" => vec![
            ("pint", v(&["--stdin-filename={path}", "-"])),
            ("mago", v(&["format", "--stdin-input"])),
        ],
        _ => vec![],
    }
}

/// Every formatter this language could use, for the "not installed" message.
pub fn known_names(lang: &str) -> Vec<&'static str> {
    candidates(lang, Path::new("x"))
        .into_iter()
        .map(|(n, _)| n)
        .collect()
}

/// The formatter for `path`: one the project brings itself (it has the project's version and
/// plugins), else the first one installed on this computer.
pub fn find(path: &Path, project: Option<&Path>) -> Option<Formatter> {
    let lang = crate::workspace::language_name(path);
    let cwd = (lang == "php").then(|| php_root(path, project?)).flatten();
    let local = |name: &str| match name {
        "prettier" => Some(project?.join("node_modules").join(".bin").join(name)),
        "pint" | "mago" => {
            // Composer writes a `.bat` next to each script on Windows.
            let file = format!("{name}{}", if cfg!(windows) { ".bat" } else { "" });
            Some(cwd.as_ref()?.join("vendor").join("bin").join(file))
        }
        _ => None,
    };
    let all = candidates(lang, path);
    let (name, args, program) = all
        .iter()
        .find_map(|(n, a)| Some((n, a, local(n).filter(|p| p.is_file())?)))
        .or_else(|| {
            all.iter()
                .find_map(|(n, a)| Some((n, a, agents::find_program(n)?)))
        })?;
    Some(Formatter {
        name,
        program,
        args: args.clone(),
        cwd,
    })
}

/// The nearest folder above `path`, inside the project, that is the root of a PHP package.
/// The PHP formatters look for their settings only in the folder they run in.
fn php_root(path: &Path, project: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .take_while(|d| d.starts_with(project))
        .find(|d| {
            ["composer.json", "pint.json", "mago.toml"]
                .iter()
                .any(|f| d.join(f).is_file())
        })
        .map(Path::to_path_buf)
}

/// The `edition` from the nearest `Cargo.toml` above `path` (rustfmt reading stdin does not
/// look for it), else 2021. A workspace-inherited edition also falls back to 2021.
fn rust_edition(path: &Path) -> String {
    let found = path.ancestors().skip(1).find_map(|dir| {
        let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
        Some(edition_in(&text))
    });
    found.flatten().unwrap_or_else(|| "2021".into())
}

fn edition_in(cargo_toml: &str) -> Option<String> {
    cargo_toml.lines().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix("edition")?.trim_start().strip_prefix('=')?;
        let v = rest.trim().trim_matches('"');
        (v.len() == 4 && v.bytes().all(|b| b.is_ascii_digit())).then(|| v.to_string())
    })
}

/// Runs `f` on `text` with `cwd` as working directory (so it finds the project's config),
/// unless the formatter has its own.
/// Returns the formatted text, or the formatter's error output. Must run inside tokio.
pub async fn run(f: Formatter, text: String, cwd: Option<PathBuf>) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut cmd = tokio::process::Command::new(&f.program);
    cmd.args(&f.args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = f.cwd.clone().or(cwd).filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    agents::quiet(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", f.name))?;
    let mut stdin = child.stdin.take();
    let write = async move {
        if let Some(s) = stdin.as_mut() {
            let _ = s.write_all(text.as_bytes()).await;
        }
        drop(stdin);
    };
    let out = async {
        let (_, out) = tokio::join!(write, child.wait_with_output());
        out
    };
    let out = tokio::time::timeout(TIMEOUT, out)
        .await
        .map_err(|_| format!("{} took too long and was stopped.", f.name))?
        .map_err(|e| format!("{} failed: {e}", f.name))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(format!("{} could not format the file. {first}", f.name)
            .trim()
            .to_string());
    }
    String::from_utf8(out.stdout)
        .map_err(|_| format!("{} returned text that is not UTF-8.", f.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn reads_the_crate_edition() {
        assert_eq!(
            edition_in("[package]\nedition = \"2018\"\n"),
            Some("2018".into())
        );
        assert_eq!(edition_in("edition.workspace = true"), None);
        assert_eq!(edition_in("name = \"x\""), None);
    }

    #[core::prelude::v1::test]
    fn knows_formatters_by_language() {
        assert_eq!(known_names("python"), ["ruff", "black"]);
        assert!(known_names("text").is_empty());
        let c = candidates("cpp", Path::new("/a/b.cc"));
        assert_eq!(c[0].1, ["--assume-filename=/a/b.cc"]);
    }

    #[core::prelude::v1::test]
    fn php_uses_the_projects_formatter_and_settings() {
        let dir = std::env::temp_dir().join(format!("sennit-php-format-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (bin, src) = (
            dir.join("vendor").join("bin"),
            dir.join("app").join("Models"),
        );
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(dir.join("composer.json"), "{}").unwrap();
        let mago = bin.join(if cfg!(windows) { "mago.bat" } else { "mago" });
        std::fs::write(&mago, "").unwrap();

        // The project's own comes before anything installed, and runs in the project's root.
        let f = find(&src.join("User.php"), Some(&dir)).unwrap();
        assert_eq!((f.name, &f.program), ("mago", &mago));
        assert_eq!(f.cwd.as_ref(), Some(&dir));
        // Nothing above the open folder is looked at.
        assert_eq!(php_root(&src.join("User.php"), &src), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn runs_a_formatter_over_stdin() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tr = |args: &[&str]| Formatter {
            name: "tr",
            program: "tr".into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            cwd: None,
        };
        let out = rt.block_on(run(tr(&["a-z", "A-Z"]), "hi\n".into(), None));
        assert_eq!(out.unwrap(), "HI\n");
        let bad = rt.block_on(run(tr(&["--no-such-flag"]), "x".into(), None));
        assert!(bad
            .unwrap_err()
            .starts_with("tr could not format the file."));
    }
}
