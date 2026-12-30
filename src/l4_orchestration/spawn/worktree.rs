//! Layer 4: prove a new checkout before the ordinary explicit-directory seat write.
use super::{Meta, Parsed, Path, Write, session_name, store, tracked};
use crate::git::{self, WorktreeEntry};
use crate::run::has_installed_pane_head;
use crate::terminal::inert;
use crate::words::{shell_quote, shell_word};
use std::fmt::Write as _;
use std::fs;

pub(super) fn value(flag: &str, value: Option<&str>) -> Result<String, String> {
    value
        .filter(|v| !v.is_empty() && *v != "--")
        .map(str::to_owned)
        .ok_or_else(|| format!("{flag} requires a value."))
}

pub(super) fn check(
    dir: Option<&str>,
    worktree: Option<&str>,
    base: Option<&str>,
) -> Result<(), String> {
    if worktree.is_some() && dir.is_some() {
        return Err("Choose --dir or --worktree.".into());
    }
    if base.is_some() && worktree.is_none() {
        return Err("--base requires --worktree.".into());
    }
    Ok(())
}

pub(super) struct Tree {
    pub path: String,
    pub line: String,
}

fn list(origin: &str, local_only: bool) -> Result<Vec<WorktreeEntry>, String> {
    git::checkout_list(origin.as_bytes(), local_only)
        .map(|text| git::parse_worktree_porcelain(&text))
        .ok_or_else(|| "Cannot list the repository's worktrees.".to_owned())
}

/// Suggest only a checkout that can hold this branch outside the session's own tree.
fn existing_branch(origin: &str, branch: &str, trees: &[WorktreeEntry], path: &str) -> String {
    use crate::teardown::{DirKind, classify_dir};

    let main = &trees[0].path;
    let reference = format!("refs/heads/{branch}");
    let mut message = format!("Branch '{}' already exists", inert(branch));
    let safe = inert(branch) == branch && trees.iter().all(|tree| !tree.unknown);
    let place = if let Some(tree) = trees
        .iter()
        .find(|tree| tree.branch.as_ref() == Some(&reference))
    {
        let folder = Path::new(&tree.path);
        let session = crate::doors::canonical_strict_dir(Path::new(origin));
        let _ = write!(message, ", checked out in {}.", inert(&tree.path));
        (safe
            && tree.path != *main
            && !tree.prunable
            && inert(&tree.path) == tree.path
            && crate::doors::canonical_strict_dir(folder).is_ok_and(|dir| dir == folder)
            && session.is_ok_and(|dir| !dir.starts_with(folder)))
        .then(|| (shell_word(&tree.path), ""))
    } else {
        message.push('.');
        let target = Path::new(path);
        let free = target.parent().is_some_and(|parent| {
            matches!(classify_dir(parent), DirKind::Absent | DirKind::RealDir)
                && matches!(classify_dir(target), DirKind::Absent)
        });
        if safe && inert(path) == path && free && !trees.iter().any(|tree| tree.path == path) {
            let path = shell_word(path);
            let root = shell_word(main);
            let name = shell_quote(branch);
            let _ = write!(message, "\n  git -C {root} worktree add {path} {name}");
            Some((path, "run this and "))
        } else {
            None
        }
    };
    if let Some((folder, step)) = place {
        let _ = write!(
            message,
            "\nTo go on with its work, {step}use --dir {folder} instead of --worktree."
        );
    }
    message.push_str("\nFor new work, choose another branch name.");
    message
}

pub(super) struct Plan<'a> {
    origin: &'a str,
    branch: &'a str,
    pub main: String,
    pub path: String,
    pub commit: String,
}

pub(super) fn plan<'a>(
    snapshot: Option<&'a Meta>,
    parsed: &'a Parsed,
    root: Option<&Path>,
    local_only: bool,
) -> Result<Option<Plan<'a>>, String> {
    let (Some(meta), Some(branch)) = (snapshot, &parsed.worktree) else {
        return Ok(None);
    };
    let name = &parsed.name;
    if meta.schema() != Some("2") || meta.anomalies().iter().any(crate::roster::roster_doubting) {
        return Err("Cannot prove the session roster.".into());
    }
    let root = root.ok_or("Missing state root")?;
    let global = crate::doors::config_file(crate::shape::current(), root);
    crate::features::require(&global, crate::features::Feature::Worktree)?;
    if meta.mode() != Some("local") {
        return Err("--worktree requires a local session.".into());
    }
    let origin = meta
        .work_dir()
        .filter(|s| Path::new(s).is_absolute())
        .ok_or("Missing session directory")?;
    let trees = list(origin, local_only)?;
    let main = trees.first().ok_or("Missing main worktree")?;
    if main.bare || main.unknown || main.prunable {
        return Err("Git reports no usable main worktree.".into());
    }
    let parent = format!("{}-wt", main.path);
    let path = format!("{parent}/{name}");
    let Some(commit) = git::new_branch_base(origin, branch, parsed.base.as_deref(), local_only)?
    else {
        return Err(existing_branch(origin, branch, &trees, &path));
    };
    if inert(&path) != path || inert(branch) != *branch {
        return Err("Unsafe worktree path or branch.".into());
    }
    if trees.iter().any(|entry| entry.path == path) {
        return Err(format!(
            "Git already lists {path}. Choose another name or check 'ae worktree gc'."
        ));
    }
    if parsed.base.is_none()
        && let Some(message) = git::stale_base(origin, &commit, local_only)
    {
        return Err(message);
    }
    Ok(Some(Plan {
        origin,
        branch,
        main: main.path.clone(),
        path,
        commit,
    }))
}

pub(super) fn create(plan: Plan<'_>, err: &mut impl Write) -> Result<Tree, String> {
    let Plan {
        origin,
        branch,
        path,
        commit,
        ..
    } = plan;
    let target = Path::new(&path);
    let parent = target.parent().ok_or("Missing worktree parent")?;
    if fs::create_dir(parent).is_err() && store::prove_real_directory(parent).is_err() {
        return Err(format!("Cannot use worktree parent {}", parent.display()));
    }
    fs::create_dir(&path).map_err(|why| format!("Cannot reserve {path}: {why}"))?;
    let reserved =
        store::node_id(target).ok_or_else(|| format!("Cannot identify {path} for {branch}"))?;
    if git::has_pending_work(origin.as_bytes()) {
        let _ = writeln!(err, "Uncommitted changes stay in the session directory.");
    }
    let (ok, diagnostic) = git::add_branch(origin, branch, &path, &commit);
    let line = format!("Worktree {path} on branch {branch} at {commit}");
    let listing = list(origin, false).unwrap_or_default();
    let entry = listing.iter().find(|tree| tree.path == path);
    let reference = format!("refs/heads/{branch}");
    if ok
        && entry.is_some_and(|tree| {
            !tree.bare
                && !tree.unknown
                && !tree.prunable
                && tree.head.as_ref() == Some(&commit)
                && tree.branch.as_ref() == Some(&reference)
        })
        && store::prove_real_directory(parent).is_ok()
        && store::prove_real_directory(target).is_ok()
    {
        return Ok(Tree { path, line });
    }
    let known = !listing.is_empty() && listing.iter().all(|row| !row.unknown);
    if known && entry.is_none() && store::node_id(target) == Some(reserved) {
        let _ = fs::remove_dir(target);
    }
    let directory = match store::node_meta(target) {
        Ok(info) if info.is_dir() => "directory remains",
        Ok(_) => "another object occupies the path",
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => "directory absent",
        Err(_) => "directory status unknown",
    };
    let registration = if entry.is_some() {
        "registered. Inspect with ae worktree gc"
    } else if !known {
        "registration unknown"
    } else {
        "unregistered"
    };
    let status = match (git::branch_exists(origin, &reference), entry.is_some()) {
        (false, _) => "Git did not find the branch.",
        (true, true) => "The branch exists.",
        (true, false) => {
            "The branch exists. Use another branch name or ask the lead or owner to remove this branch."
        }
    };
    Err(format!(
        "Could not verify {line}.\n{diagnostic}\n{path}: {directory}, {registration}.\nBranch {branch}: {status}"
    ))
}

impl Tree {
    pub(super) fn report(&self, dir: &Path, parsed: &Parsed, removed: bool, err: &mut impl Write) {
        let _ = writeln!(
            err,
            "{} remains. Run ae worktree gc to check eligibility.",
            self.line
        );
        if removed
            || crate::session::read_meta(dir).is_ok_and(|m| {
                m.anomalies().is_empty() && m.roster().iter().all(|row| row.name != parsed.name)
            })
        {
            let helper =
                tracked::helper_command(dir, session_name(dir), "spawn", has_installed_pane_head());
            let using = parsed.client.as_ref().map_or_else(
                || parsed.profile.clone(),
                |client| format!("{}@{client}", parsed.profile),
            );
            if inert(&helper) != helper || inert(&using) != using {
                return;
            }
            let _ = writeln!(
                err,
                "This command starts the worker without its task.\n{helper} {} --using {} --dir {}",
                parsed.name,
                shell_quote(&using),
                shell_quote(&self.path)
            );
        }
    }
}
