//! The trash on the server: what is deleted there is moved aside and can be put back.
//!
//! It is the trash of the freedesktop.org specification (`files/` and `info/*.trashinfo`), so a
//! desktop or `trash-cli` on the server shows the same items. Only a rename ever puts something
//! in it: a disk other than the home folder's uses `.Trash-<uid>` at its own top, and where that
//! is not possible the answer is `RemoteError::NoTrash`, never a quiet permanent delete.
use crate::files::{posix, sq, RemoteError, Result, Session};

/// Something in the trash on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashEntry {
    /// The trash folder it is in.
    trash: String,
    /// Its name in there (not always the original name).
    name: String,
    /// Where it was.
    pub path: String,
    /// When it was deleted, in the server's time (`2026-12-27T14:05:09`; may be empty).
    pub deleted: String,
    pub is_dir: bool,
}

/// Longest name kept in the trash, in bytes: it still gets a suffix and `.trashinfo`.
const MAX_NAME: usize = 200;

/// `home_trash` prints the trash of the home folder, `top_trash <path>` that of the disk `path`
/// is on. `dev` does not follow a symlink: the link itself is what gets moved.
const TRASH_FNS: &str = r#"
umask 077
dev() { stat -c %d -- "$1" 2>/dev/null || stat -f %d -- "$1" 2>/dev/null; }
home_trash() { case "$XDG_DATA_HOME" in /*) printf %s "$XDG_DATA_HOME/Trash";; *) printf %s "$HOME/.local/share/Trash";; esac; }
top_trash() {
  top=$1; d0=$(dev "$1")
  while [ "$top" != / ]; do
    up=${top%/*}; [ -n "$up" ] || up=/
    [ "$(dev "$up")" = "$d0" ] || break
    top=$up
  done
  printf %s "${top%/}/.Trash-$(id -u)"
}
"#;

fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b if b.is_ascii_alphanumeric() => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `None` for a name that is not UTF-8 or badly encoded: it could not be put back right.
fn decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = (bytes.next()? as char).to_digit(16)?;
            let lo = (bytes.next()? as char).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// The start of `name` that fits in `MAX_NAME` bytes.
fn short_name(name: &str) -> &str {
    let mut end = name.len().min(MAX_NAME);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// Parses `<trash>\0<name>\0<path>\0<date>\0<d|f>\0` records, keeping what was under `root`.
fn parse(out: &[u8], root: &str) -> Vec<TrashEntry> {
    let fields: Vec<&[u8]> = out.split(|b| *b == 0).collect();
    let text = |b: &[u8]| std::str::from_utf8(b).ok().map(str::to_string);
    let root = root.trim_end_matches('/');
    let mut list: Vec<TrashEntry> = fields
        .as_chunks::<5>()
        .0
        .iter()
        .filter_map(|[trash, name, path, date, kind]| {
            let trash = text(trash)?;
            let mut path = decode(&text(path)?)?;
            if !path.starts_with('/') {
                // Relative to the top of the disk the trash is on.
                path = format!("{}/{path}", trash.rsplit_once('/')?.0);
            }
            let inside = path.strip_prefix(root)?.strip_prefix('/')?;
            if inside.split('/').any(|c| matches!(c, "" | "." | "..")) {
                return None;
            }
            Some(TrashEntry {
                trash,
                name: text(name)?,
                deleted: text(date)?,
                is_dir: *kind == b"d",
                path,
            })
        })
        .collect();
    list.sort_by(|a, b| b.deleted.cmp(&a.deleted).then(a.path.cmp(&b.path)));
    list
}

impl Session {
    /// Moves a file or folder to the trash on the server. `NoTrash` (nothing was touched) if it
    /// has none for this place.
    pub async fn trash(&self, path: &str) -> Result<()> {
        let path = posix(path);
        let name = path.rsplit('/').next().unwrap_or("");
        if !path.starts_with('/') || matches!(name, "" | "." | "..") {
            return Err(RemoteError::Failed("refusing".into()));
        }
        let script = format!(
            r#"{TRASH_FNS}
p={p}
n={n}
[ -e "$p" ] || [ -L "$p" ] || {{ echo 'it no longer exists' >&2; exit 2; }}
d=$(dev "$p"); [ -n "$d" ] || exit 9
usable() {{
  # Not what is in the trash already, nor a folder that holds the trash.
  case "$1/" in "$p"/*) exit 9;; esac
  case "$p" in "$1"/*) exit 9;; esac
  mkdir -p -- "$1/files" "$1/info" 2>/dev/null
  [ -d "$1/files" ] && [ -w "$1/files" ] && [ -w "$1/info" ] && [ "$(dev "$1/files")" = "$d" ]
}}
T=$(home_trash)
if ! usable "$T"; then
  T=$(top_trash "$p")
  # Anyone may have made this one in a shared folder: it has to be ours.
  [ ! -L "$T" ] && usable "$T" && [ -O "$T" ] && [ ! -L "$T/files" ] && [ ! -L "$T/info" ] || exit 9
fi
b=$n; i=0
while :; do
  if [ ! -e "$T/files/$b" ] && [ ! -L "$T/files/$b" ] && (set -C; : > "$T/info/$b.trashinfo") 2>/dev/null; then break; fi
  i=$((i+1)); [ "$i" -le 50 ] || {{ echo 'the trash on the server cannot be written' >&2; exit 5; }}
  b="$n.$(date +%s).$$.$i"
done
info="$T/info/$b.trashinfo"
printf '[Trash Info]\nPath=%s\nDeletionDate=%s\n' {enc} "$(date +%Y-%m-%dT%H:%M:%S)" > "$info" || {{ rm -f -- "$info"; exit 5; }}
mv -- "$p" "$T/files/$b" || {{ rm -f -- "$info"; exit 6; }}"#,
            p = sq(&path),
            n = sq(short_name(name)),
            enc = sq(&encode(&path)),
        );
        self.run(&script).await.map(|_| ())
    }

    /// What was deleted from inside `root`, newest first.
    pub async fn trash_list(&self, root: &str) -> Result<Vec<TrashEntry>> {
        let root = posix(root);
        // Only shell builtins in the loop, so a full trash is still quick to read.
        let script = format!(
            r#"{TRASH_FNS}
list() {{
  cd -- "$1/info" 2>/dev/null || return 0
  for f in .[!.]*.trashinfo ..?*.trashinfo *.trashinfo; do
    [ -f "$f" ] || continue
    n=${{f%.trashinfo}}; path=; date=
    [ -e "../files/$n" ] || [ -L "../files/$n" ] || continue
    while IFS= read -r l; do
      case "$l" in
        Path=*) [ -n "$path" ] || path=${{l#Path=}};;
        DeletionDate=*) [ -n "$date" ] || date=${{l#DeletionDate=}};;
      esac
    done < "$f"
    k=f; [ -d "../files/$n" ] && [ ! -L "../files/$n" ] && k=d
    printf '%s\0%s\0%s\0%s\0%s\0' "$1" "$n" "$path" "$date" "$k"
  done
}}
h=$(home_trash); t=$(top_trash {root})
list "$h"
[ "$t" = "$h" ] || [ -L "$t" ] || list "$t""#,
            root = sq(&root),
        );
        Ok(parse(&self.run(&script).await?, &root))
    }

    /// Puts something back where it was, making its folder again if that is gone. `Exists`
    /// rather than overwrite.
    pub async fn trash_restore(&self, e: &TrashEntry) -> Result<()> {
        // The folder is made with the user's own umask, unlike the trash.
        let script = format!(
            r#"{vars}
to={to}
{{ [ -e "$to" ] || [ -L "$to" ]; }} && exit 7
mkdir -p -- "${{to%/*}}/" || exit 5
mv -- "$T/files/$n" "$to" || exit 6
rm -f -- "$T/info/$n.trashinfo""#,
            vars = entry_vars(e)?,
            to = sq(&e.path),
        );
        self.run(&script).await.map(|_| ())
    }

    /// Deletes something in the trash for good.
    pub async fn trash_purge(&self, e: &TrashEntry) -> Result<()> {
        let script = format!(
            "{}\nrm -rf -- \"$T/files/$n\" && rm -f -- \"$T/info/$n.trashinfo\"",
            entry_vars(e)?
        );
        self.run(&script).await.map(|_| ())
    }
}

/// Sets `$T` and `$n` for an entry and stops unless it is still in the trash.
fn entry_vars(e: &TrashEntry) -> Result<String> {
    if e.name.contains('/') || matches!(e.name.as_str(), "" | "." | "..") {
        return Err(RemoteError::Failed("refusing".into()));
    }
    Ok(format!(
        "T={}\nn={}\n[ -f \"$T/info/$n.trashinfo\" ] && {{ [ -e \"$T/files/$n\" ] || [ -L \"$T/files/$n\" ]; }} || {{ echo 'it is no longer in the trash' >&2; exit 2; }}",
        sq(&e.trash),
        sq(&e.name)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_survive_encoding() {
        for p in ["/a/b.txt", "/it's 100% é\nx", "/=;&/~-_."] {
            assert_eq!(decode(&encode(p)).as_deref(), Some(p));
            assert!(encode(p).is_ascii() && !encode(p).contains('\n'));
        }
        assert_eq!(decode("/%FF"), None);
        assert_eq!(decode("/%4"), None);
        assert_eq!(decode("/%é1"), None);
        assert_eq!(short_name(&"é".repeat(150)).len(), 200);
        assert_eq!(short_name(&format!("a{}", "é".repeat(150))).len(), 199);
    }

    #[test]
    fn lists_only_what_was_inside_the_folder() {
        let rec = |path: &str, date: &str| format!("/m/.Trash-1\0n\0{path}\0{date}\0f\0");
        let out = [
            rec("/m/w/old", "2026-01-01T00:00:00"),
            rec("w/relative", "2026-01-03T00:00:00"),
            rec("/m/w2/other", ""),
            rec("/m/w", ""),
            rec("/m/w/../../etc/x", ""),
            rec("/m/w/new%20one", "2026-01-02T00:00:00"),
        ]
        .concat();
        let got = parse(out.as_bytes(), "/m/w");
        let paths: Vec<_> = got.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["/m/w/relative", "/m/w/new one", "/m/w/old"]);
        assert_eq!(parse(out.as_bytes(), "/").len(), 5);
        assert!(parse(b"", "/m").is_empty());
    }

    #[cfg(unix)]
    fn setup(name: &str) -> (std::path::PathBuf, Session, impl Fn(&str) -> String) {
        let d = std::env::temp_dir().join(format!("sennit-trash-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("w")).unwrap();
        let s = Session::local_with_data_home(&d.join("data"));
        let w = d.join("w");
        (d, s, move |n: &str| {
            w.join(n).to_string_lossy().into_owned()
        })
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn deleted_things_can_be_put_back() {
        use std::fs;
        let (d, s, p) = setup("back");
        let root = p("");
        let root = root.trim_end_matches('/');
        assert_eq!(s.trash_list(root).await.unwrap(), []);
        for n in ["-it's 100% é\nx.txt", ".env", "..odd"] {
            fs::write(p(n), n).unwrap();
            s.trash(&p(n)).await.unwrap();
            assert!(!fs::exists(p(n)).unwrap());
        }
        fs::create_dir_all(p("dir/sub")).unwrap();
        fs::write(p("dir/sub/f"), "deep").unwrap();
        std::os::unix::fs::symlink(p("nowhere"), p("link")).unwrap();
        s.trash(&p("dir/sub")).await.unwrap();
        s.trash(&p("dir")).await.unwrap();
        s.trash(&p("link")).await.unwrap();

        let list = s.trash_list(root).await.unwrap();
        assert_eq!(list.len(), 6, "{list:?}");
        assert!(list.iter().all(|e| e.deleted.len() == 19));
        let find = |n: &str| list.iter().find(|e| e.path == p(n)).unwrap();
        assert!(find("dir").is_dir && !find("link").is_dir);
        // The folder it was in is gone too: it is made again.
        s.trash_restore(find("dir/sub")).await.unwrap();
        assert_eq!(fs::read_to_string(p("dir/sub/f")).unwrap(), "deep");
        assert_eq!(s.trash_restore(find("dir")).await, Err(RemoteError::Exists));
        for n in ["-it's 100% é\nx.txt", ".env", "..odd"] {
            s.trash_restore(find(n)).await.unwrap();
            assert_eq!(fs::read_to_string(p(n)).unwrap(), n);
        }
        s.trash_restore(find("link")).await.unwrap();
        assert!(fs::symlink_metadata(p("link")).unwrap().is_symlink());
        assert!(s.trash_restore(find("link")).await.is_err(), "only once");

        s.trash_purge(find("dir")).await.unwrap();
        assert_eq!(s.trash_list(root).await.unwrap(), []);
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_same_name_twice_keeps_both() {
        let (d, s, p) = setup("twice");
        let long = "n".repeat(250);
        for text in ["one", "two", "three"] {
            for n in ["a.txt", &long] {
                std::fs::write(p(n), text).unwrap();
                s.trash(&p(n)).await.unwrap();
            }
        }
        let list = s.trash_list(&p("")).await.unwrap();
        assert_eq!(list.len(), 6);
        let mut seen = Vec::new();
        for e in list.iter().filter(|e| e.path == p("a.txt")) {
            s.trash_restore(e).await.unwrap();
            seen.push(std::fs::read_to_string(p("a.txt")).unwrap());
            std::fs::remove_file(p("a.txt")).unwrap();
        }
        seen.sort();
        assert_eq!(seen, ["one", "three", "two"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_lost_where_there_is_no_trash() {
        let (d, s, p) = setup("none");
        std::fs::write(p("a"), "x").unwrap();
        s.trash(&p("a")).await.unwrap();
        let data = d.join("data").to_string_lossy().into_owned();
        let kept = format!("{data}/Trash/files/a");
        // Something already in the trash, and the folder that holds the trash.
        for inside in [&kept, &data] {
            assert_eq!(s.trash(inside).await, Err(RemoteError::NoTrash));
            assert!(std::fs::exists(inside).unwrap());
        }
        assert!(s.trash("/").await.is_err());
        assert!(s.trash("relative").await.is_err());
        assert!(s.trash(&p("missing")).await.is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
