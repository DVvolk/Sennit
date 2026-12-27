//! Rewriting a branch: rebase, and the force push that a rebased or amended branch needs.
use super::*;

// ---- rebase --------------------------------------------------------------------------

/// A rebase that waits for the user.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rebase {
    /// The branch being rebased (HEAD is detached meanwhile).
    pub branch: String,
    /// Which commit it stopped at, and out of how many.
    pub step: u32,
    pub total: u32,
}

/// The rebase in progress, if any (also one started in a terminal).
pub fn rebase_in_progress(dir: &Path) -> Option<Rebase> {
    let paths = git(
        dir,
        &[
            "rev-parse",
            "--git-path",
            "rebase-merge",
            "--git-path",
            "rebase-apply",
        ],
    )?;
    let mut paths = paths.lines().map(|p| dir.join(p));
    let (merge, apply) = (paths.next()?, paths.next()?);
    let (state, step, total) = if merge.is_dir() {
        (merge, "msgnum", "end")
    } else if apply.is_dir() && !apply.join("applying").exists() {
        (apply, "next", "last")
    } else {
        return None;
    };
    let read = |name: &str| std::fs::read_to_string(state.join(name)).unwrap_or_default();
    let number = |name: &str| read(name).trim().parse().unwrap_or(0);
    Some(Rebase {
        branch: read("head-name")
            .trim()
            .trim_start_matches("refs/heads/")
            .to_string(),
        step: number(step),
        total: number(total),
    })
}

fn has_conflicts(root: &Path) -> bool {
    run(root, &["ls-files", "--unmerged"]).is_ok_and(|o| !o.is_empty())
}

/// What a rebase step led to: finished, stopped on the next conflict, or refused by git.
fn rebase_outcome(root: &Path, result: Result<String, String>) -> Result<String, String> {
    if rebase_in_progress(root).is_some() {
        if has_conflicts(root) {
            return Ok(
                "stopped on a conflict. Resolve it in Source Control, then continue.".into(),
            );
        }
        return Err(result
            .err()
            .unwrap_or_else(|| "the rebase is not finished yet.".into()));
    }
    result?;
    let diverged = read_status(root).is_some_and(|s| s.ahead > 0 && s.behind > 0);
    Ok(if diverged {
        "done. The remote still has the old commits: use Force push… in the ⋯ menu.".into()
    } else {
        "done.".into()
    })
}

/// Replays the current branch's own commits on top of `onto` (a local or remote-tracking
/// branch). Stopping on a conflict is not an error: the rebase stays open.
pub fn rebase_onto(root: &Path, onto: &str) -> Result<String, String> {
    if !branches(root).iter().any(|b| b.name == onto) {
        return Err("That is not a branch.".into());
    }
    if rebase_in_progress(root).is_some() || merge_in_progress(root) {
        return Err("A merge or rebase is already in progress. Finish or abort it first.".into());
    }
    if current_branch(root).is_none() {
        return Err(
            "You are not on a branch (detached HEAD), so there is nothing to rebase.".into(),
        );
    }
    let result = run(root, &["rebase", onto]).map_err(|e| {
        if e.contains("unstaged changes") || e.contains("uncommitted changes") {
            "You have changes that are not committed. Commit or stash them, then rebase.".into()
        } else {
            e
        }
    });
    rebase_outcome(root, result)
}

/// Goes on after the conflicts were resolved, keeping the commit's message.
pub fn rebase_continue(root: &Path) -> Result<String, String> {
    if has_conflicts(root) {
        return Err("Some files still have conflicts. Resolve them first.".into());
    }
    let result = run(root, &["rebase", "--continue"]);
    rebase_outcome(root, result)
}

/// Leaves out the commit the rebase stopped at.
pub fn rebase_skip(root: &Path) -> Result<String, String> {
    let result = run(root, &["rebase", "--skip"]);
    rebase_outcome(root, result)
}

/// Gives up the rebase: the branch and files go back to how they were.
pub fn rebase_abort(root: &Path) -> Result<String, String> {
    run(root, &["rebase", "--abort"])
}

// ---- force push ----------------------------------------------------------------------

/// The current branch, the remote it follows and the branch's name there.
pub(super) fn upstream_parts(root: &Path) -> Option<(String, String, String)> {
    let branch = current_branch(root)?;
    let get = |key: &str| {
        run(
            root,
            &["config", "--get", &format!("branch.{branch}.{key}")],
        )
        .ok()
    };
    let remote = get("remote").filter(|r| valid_remote_name(r).is_ok() && r != ".")?;
    let there = get("merge")?.strip_prefix("refs/heads/")?.to_string();
    Some((branch, remote, there))
}

/// A force push as it was shown to the user. It only goes through while the remote branch is
/// still at `expected`, so a fetch in between cannot widen what they agreed to.
#[derive(Debug, Clone, PartialEq)]
pub struct ForcePush {
    pub branch: String,
    pub remote: String,
    /// The remote branch's commit, as last fetched.
    pub expected: String,
    /// Subjects of the commits there that have no identical change here.
    pub lost: Vec<String>,
}

/// Works out what a force push of the current branch would replace. Changes nothing.
pub fn plan_force_push(root: &Path) -> Result<ForcePush, String> {
    let (branch, remote, there) = upstream_parts(root).ok_or(
        "Force push works on a branch that was pushed before. Switch to one, or use Push.",
    )?;
    if branch != there {
        return Err(format!(
            "“{branch}” follows “{remote}/{there}”, a branch with another name. Overwriting that \
             one from here is not possible."
        ));
    }
    let expected = run(root, &["rev-parse", "-q", "--verify", "@{u}^{commit}"])
        .map_err(|_| format!("“{branch}” is not on {remote} any more. Use Push."))?;
    let behind = run(root, &["rev-list", "--count", "HEAD..@{u}"])?;
    if behind == "0" {
        return Err(
            "The remote has nothing that would be overwritten. A normal push works.".into(),
        );
    }
    let lost = run(
        root,
        &[
            "log",
            "--cherry-pick",
            "--right-only",
            "--no-merges",
            "--pretty=format:%s",
            "HEAD...@{u}",
        ],
    )?;
    Ok(ForcePush {
        branch,
        remote,
        expected,
        lost: lost.lines().map(str::to_string).collect(),
    })
}

/// Overwrites the remote branch, unless it changed since `plan_force_push`.
pub fn force_push(root: &Path, plan: &ForcePush) -> Result<String, GitFailure> {
    let refname = format!("refs/heads/{}", plan.branch);
    let args: Vec<String> = vec![
        "push".into(),
        format!("--force-with-lease={refname}:{}", plan.expected),
        plan.remote.clone(),
        format!("{refname}:{refname}"),
    ];
    run_owned(root, &args)
        .map(|_| format!("to {}/{}.", plan.remote, plan.branch))
        .map_err(|e| {
            let e = if e.contains("stale info") {
                format!(
                    "Nothing was overwritten: “{}/{}” changed since you last fetched. Fetch and \
                     look at the new commits first.",
                    plan.remote, plan.branch
                )
            } else {
                e
            };
            with_login_hint(e, args)
        })
}
