//! Installing servers from the [catalog](crate::catalog) into the app's own folder, and removing
//! them again. Everything here blocks: run it on a thread of its own.
use crate::catalog::{Entry, File, Source};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Written last, with the version: a folder without it is not an installed server.
const MARKER: &str = "sennit-version";

/// The installed version, if it is there.
pub fn installed(entry: &Entry, servers: &Path) -> Option<String> {
    let v = std::fs::read_to_string(entry.dir(servers).join(MARKER)).ok()?;
    Some(v.trim().to_string())
}

/// The path of an installed server's program.
pub fn program(entry: &Entry, servers: &Path, name: &str) -> Option<PathBuf> {
    installed(entry, servers)?;
    entry.program_in(&entry.dir(servers), name)
}

/// Installs a server, or replaces the installed version. `progress` gets the bytes downloaded so
/// far (direct downloads only); setting `cancel` stops it.
pub fn install(
    entry: &Entry,
    servers: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), String> {
    // Built next to its place, so that a half finished one is never used.
    let stage = servers.join(format!(".{}-{}", entry.id, std::process::id()));
    remove_dir(&stage)?;
    std::fs::create_dir_all(&stage)
        .map_err(|e| format!("could not make {}: {e}", stage.display()))?;
    let result = fill(entry, &stage, cancel, progress).and_then(|()| {
        if let Some(name) = entry
            .programs
            .iter()
            .find(|n| entry.program_in(&stage, n).is_none())
        {
            return Err(format!("{name} is missing from what was installed"));
        }
        std::fs::write(stage.join(MARKER), entry.version)
            .map_err(|e| format!("could not finish: {e}"))?;
        let dir = entry.dir(servers);
        remove_dir(&dir)?;
        std::fs::rename(&stage, &dir).map_err(|e| format!("could not store it: {e}"))
    });
    if result.is_err() {
        let _ = remove_dir(&stage);
    }
    result
}

/// Removes what [`install`] put there.
pub fn remove(entry: &Entry, servers: &Path) -> Result<(), String> {
    remove_dir(&entry.dir(servers))
}

/// Windows cannot delete a program that runs, and one that was told to stop needs a moment.
fn remove_dir(dir: &Path) -> Result<(), String> {
    let mut tries = 0;
    loop {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if tries < 15 => tries += 1,
            Err(e) => {
                return Err(format!(
                    "could not remove {} ({e}); is it still in use in another window?",
                    dir.display()
                ))
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn fill(
    entry: &Entry,
    stage: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), String> {
    match &entry.source {
        Source::Download(_) => {
            let file = entry
                .file()
                .ok_or("there is no download for this kind of computer")?;
            download(file, stage, cancel, progress)
        }
        Source::Npm(packages) => {
            let mut cmd = tool("npm", "Node.js")?;
            // No scripts: packages only put files there. A Node.js that is too old is an error.
            cmd.args(["install", "--ignore-scripts", "--engine-strict"])
                .args(["--no-audit", "--no-fund", "--no-update-notifier"])
                .args(["--save-exact", "--loglevel=error", "--prefix"])
                .arg(stage)
                .args(*packages)
                .current_dir(stage);
            run(cmd, cancel, || ())
        }
        Source::Go(module) => {
            let mut cmd = tool("go", "Go")?;
            cmd.args(["install", module])
                .env("GOBIN", stage.join("bin"))
                .current_dir(stage);
            run(cmd, cancel, || ())
        }
        Source::Manual(how) => Err((*how).into()),
    }
}

fn tool(name: &str, known_as: &str) -> Result<Command, String> {
    agents::find_program(name)
        .map(Command::new)
        .ok_or_else(|| {
            format!("{known_as} was not found (looked for {name}). Install it, restart Sennit and try again.")
        })
}

fn download(
    file: &File,
    stage: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), String> {
    let part = stage.join("download.part");
    let mut cmd = Command::new(agents::program("curl"));
    cmd.args([
        "-fsSL",
        "--proto",
        if cfg!(test) { "=https,file" } else { "=https" },
        "--proto-redir",
        "=https",
    ])
    .args(["--connect-timeout", "20", "--speed-time", "60"])
    .args(["--speed-limit", "1000", "--max-filesize"])
    .arg(file.size.to_string())
    .arg("-o")
    .arg(&part)
    .arg(file.url);
    run(cmd, cancel, || {
        progress(std::fs::metadata(&part).map_or(0, |m| m.len()))
    })?;
    let sum = hash(&part).map_err(|e| format!("could not check the download: {e}"))?;
    if sum != file.sha256 {
        return Err("the downloaded file is not the expected one, so it was deleted".into());
    }
    unpack(file, &part, stage).map_err(|e| format!("could not unpack it: {e}"))?;
    let _ = std::fs::remove_file(&part);
    Ok(())
}

fn unpack(file: &File, from: &Path, stage: &Path) -> std::io::Result<()> {
    let open = || std::fs::File::open(from);
    let program = stage.join(file.program);
    if file.url.ends_with(".zip") {
        // Entries that point outside the folder are refused by `extract`.
        zip::ZipArchive::new(open()?)?.extract(stage)?;
    } else if file.url.ends_with(".gz") {
        let mut out = std::fs::File::create(&program)?;
        std::io::copy(&mut flate2::read::GzDecoder::new(open()?), &mut out)?;
    } else {
        std::fs::rename(from, &program)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn hash(file: &Path) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut std::fs::File::open(file)?, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Runs a program to its end; `tick` is called a few times a second meanwhile.
fn run(mut cmd: Command, cancel: &AtomicBool, tick: impl Fn()) -> Result<(), String> {
    let name = Path::new(cmd.get_program())
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut child = agents::quiet_std(&mut cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run {name}: {e}"))?;
    // Read all the time: a program that says a lot would wait for us otherwise.
    let mut stderr = child.stderr.take();
    let said = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(e) = &mut stderr {
            let _ = e.read_to_end(&mut text);
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        tick();
        std::thread::sleep(Duration::from_millis(200));
    };
    if status.success() {
        return Ok(());
    }
    let said = said.join().unwrap_or_default();
    Err(format!("{name} failed: {}", reason(&said)))
}

/// The lines of an error output that say what went wrong.
fn reason(said: &str) -> String {
    let lines: Vec<&str> = said
        .lines()
        .map(|l| l.trim().trim_start_matches("npm error").trim())
        .filter(|l| {
            !l.is_empty() && !l.contains("complete log of this run") && !l.contains("_logs")
        })
        .collect();
    if lines.is_empty() {
        return "no reason given".into();
    }
    // npm starts with the reason, others end with it.
    let few = if said.contains("npm error") {
        &lines[..lines.len().min(4)]
    } else {
        &lines[lines.len().saturating_sub(2)..]
    };
    few.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn says_why_npm_failed() {
        let said = "npm error code EBADENGINE\nnpm error engine Unsupported engine\n\
                    npm error A complete log of this run can be found in: /x\n";
        assert_eq!(reason(said), "code EBADENGINE · engine Unsupported engine");
        assert_eq!(reason("curl: (22) 404\n"), "curl: (22) 404");
        assert_eq!(reason(""), "no reason given");
    }

    /// An entry for this computer whose one file is `source`.
    #[cfg(unix)]
    fn entry_for(source: &Path, sha256: String, program: &'static str) -> Entry {
        let file = File {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            url: Box::leak(format!("file://{}", source.display()).into_boxed_str()),
            sha256: Box::leak(sha256.into_boxed_str()),
            size: 1_000_000,
            program,
        };
        Entry {
            id: "tool",
            name: "Tool",
            languages: "",
            about: "",
            version: "2",
            license: "",
            website: "",
            programs: &["tool"],
            source: Source::Download(Box::leak(Box::new([file]))),
        }
    }

    #[cfg(unix)]
    #[test]
    fn installs_replaces_and_removes() {
        use std::io::Write;
        let (dir, go) = (temp("install"), AtomicBool::new(false));
        let servers = dir.join("servers");
        let source = dir.join("tool.gz");
        let mut gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&source).unwrap(),
            Default::default(),
        );
        gz.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
        gz.finish().unwrap();

        let good = entry_for(&source, hash(&source).unwrap(), "tool");
        install(&good, &servers, &go, |_| ()).unwrap();
        assert_eq!(installed(&good, &servers).as_deref(), Some("2"));
        let tool = program(&good, &servers, "tool").unwrap();
        assert!(Command::new(tool).status().unwrap().success());
        // Again, over the old one.
        install(&good, &servers, &go, |_| ()).unwrap();

        // A wrong file, or a cancelled download, leaves the installed one alone.
        let bad = entry_for(&source, "0".repeat(64), "tool");
        assert!(install(&bad, &servers, &go, |_| ()).is_err());
        assert!(install(&good, &servers, &AtomicBool::new(true), |_| ()).is_err());
        assert!(program(&good, &servers, "tool").is_some());
        assert_eq!(std::fs::read_dir(&servers).unwrap().count(), 1);

        remove(&good, &servers).unwrap();
        assert!(installed(&good, &servers).is_none());
        remove(&good, &servers).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_zip_cannot_write_outside_its_folder() {
        use std::io::Write;
        let dir = temp("zip");
        let source = dir.join("tool.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&source).unwrap());
        let plain = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for name in ["bin/tool", "../../escaped"] {
            zip.start_file(name, plain).unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
        let entry = entry_for(&source, hash(&source).unwrap(), "bin/tool");
        let servers = dir.join("a").join("servers");
        let _ = install(&entry, &servers, &AtomicBool::new(false), |_| ());
        assert!(!dir.join("a").join("escaped").exists() && !dir.join("escaped").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
