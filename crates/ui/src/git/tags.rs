//! Tags: list, create, delete and push them one at a time.
use super::*;

/// Most tags shown; the newest come first.
pub const TAGS_MAX: usize = 100;

#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    pub name: String,
    /// The commit it marks.
    pub hash: String,
    /// The tag's own message, or the commit's subject when it has none.
    pub subject: String,
    pub when: String,
}

/// The newest `TAGS_MAX` tags.
pub fn tags(root: &Path) -> Vec<Tag> {
    // `*objectname` is the commit behind a tag with a message; empty for a plain one.
    let fmt = "--format=%(refname:strip=2)\u{1f}%(objectname)\u{1f}%(*objectname)\u{1f}%(creatordate:relative)\u{1f}%(contents:subject)";
    run(
        root,
        &[
            "for-each-ref",
            "--sort=-creatordate",
            &format!("--count={TAGS_MAX}"),
            fmt,
            "refs/tags",
        ],
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|l| {
        let mut p = l.split('\u{1f}');
        let (name, own, behind) = (p.next()?, p.next()?, p.next()?);
        Some(Tag {
            name: name.to_string(),
            hash: if behind.is_empty() { own } else { behind }.to_string(),
            when: p.next()?.to_string(),
            subject: p.next()?.to_string(),
        })
    })
    .collect()
}

fn valid_tag_name(root: &Path, name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Enter a name for the tag, for example v1.0.".into());
    }
    if name.starts_with('-') {
        return Err("A tag name cannot start with -".into());
    }
    run(root, &["check-ref-format", &format!("refs/tags/{name}")])
        .map(|_| ())
        .map_err(|_| {
            "That is not a valid tag name (no spaces, no .., no ~ ^ : ? * [ or \\).".to_string()
        })
}

/// Tags the current commit. With a message git also stores who made the tag and when.
pub fn create_tag(root: &Path, name: &str, message: &str) -> Result<String, String> {
    valid_tag_name(root, name)?;
    if !has_commits(root) {
        return Err("There is no commit to tag yet.".into());
    }
    match message.trim() {
        "" => run(root, &["tag", name]),
        m => run(root, &["tag", "-a", "-m", m, name]),
    }
}

/// Deletes a tag here. A copy on a remote stays.
pub fn delete_tag(root: &Path, name: &str) -> Result<String, String> {
    valid_tag_name(root, name)?;
    run(root, &["tag", "-d", name])
}

/// Pushes one tag to the remote the current branch uses, else the default one.
pub fn push_tag(root: &Path, name: &str) -> Result<String, GitFailure> {
    valid_tag_name(root, name)?;
    let remote = match upstream_parts(root) {
        Some((_, remote, _)) => remote,
        None => default_remote(root)?,
    };
    let args: Vec<String> = vec!["push".into(), remote.clone(), format!("refs/tags/{name}")];
    run_owned(root, &args)
        .map(|_| format!("“{name}” to {remote}."))
        .map_err(|e| {
            let e = if e.contains("already exists") {
                format!(
                    "{remote} already has a tag “{name}” that marks something else. Nothing was \
                     changed there."
                )
            } else {
                e
            };
            with_login_hint(e, args)
        })
}
