//! Which commit a new managed session starts from (#62), and why git made no worktree (#16).
//!
//! ORACLE: the two issues and their rulings. A child of an archive starts from HEAD of the
//! project, which can lack the commits of its parent. The child still starts, and one loud line
//! names both commits. When git makes no worktree, git's own reason stands in front of ae's error,
//! because ae's line alone does not say what to do. The words around those facts are free.
//! Each session is a real one in a real repository, on the rig's own tmux server.

use super::*;

/// Why the checkout hook of the fixture refuses.
const HOOK_SAYS: &str = "this checkout is closed today";

/// A project repository with one commit.
fn repository(rig: &Rig) {
    git_in(&rig.project, &["init", "-q"]);
    commit(&rig.project, "base");
}

/// One more commit in `tree`, and its id.
fn commit(tree: &Path, name: &str) -> String {
    let file = tree.join(name);
    std::fs::write(&file, format!("{name}\n"))
        .unwrap_or_else(|why| panic!("the file {name}: {why}"));
    git_in(tree, &["add", "-A"]);
    git_in(tree, &["commit", "-q", "-m", name]);
    git_in(tree, &["rev-parse", "HEAD"])
}

/// Start the managed session `name` with `flag`, from the archive `parent` if there is one, and
/// return what the launch says on stderr.
fn started(rig: &Rig, flag: &str, name: &str, parent: Option<&str>) -> String {
    let mut tail = vec![flag, name];
    if let Some(uuid) = parent {
        tail.extend(["--from", uuid]);
    }
    let (code, stdout, stderr) = rig.launch(&tail);
    assert_eq!(code, Some(0), "{tail:?}: {stdout}{stderr}");
    stderr
}

/// Run a managed session that makes one commit, end it, and return the id of its archive with the
/// id of that commit.
fn archived(rig: &Rig, flag: &str, name: &str) -> (String, String) {
    started(rig, flag, name, None);
    let tip = commit(&rig.home.join("worktrees").join(name), name);
    let uuid = rig
        .meta(name)
        .lines()
        .find_map(|line| line.strip_prefix("session_id="))
        .unwrap_or_else(|| panic!("a recorded uuid of {name}"))
        .to_owned();
    let (code, stdout, stderr) = public(rig, &["end", name, "-f", "--keep-history"]);
    assert_eq!(code, Some(0), "end {name}: {stdout}{stderr}");
    let kept = std::fs::read_to_string(archive_meta(rig, &uuid)).unwrap_or_default();
    assert!(
        kept.lines()
            .any(|line| line == format!("git_final_commit={tip}")),
        "the premise, the archive names the final commit {tip}: {kept}"
    );
    (uuid, tip)
}

fn archive_meta(rig: &Rig, uuid: &str) -> PathBuf {
    rig.home.join("archive").join(uuid).join("meta")
}

/// The warnings of a launch that name the commit `tip`, whole or abbreviated.
fn warnings<'a>(stderr: &'a str, tip: &str) -> Vec<&'a str> {
    stderr
        .lines()
        .filter(|line| line.starts_with("Warning: ") && line.contains(&tip[..7]))
        .collect()
}

/// The commits of the parent are not in HEAD, so the child starts without them (#62). It says so
/// once, with both commits, and starts all the same. A copy starts from HEAD as a worktree does. A
/// parent that worked in a copy left its commit in another repository, so git does not know it here
/// and the child says the same.
#[test]
fn a_managed_child_that_starts_without_the_final_commit_says_so_once() {
    if skip() {
        return;
    }
    for (tag, parent, child) in [
        ("lb-tree", "--worktree", "--worktree"),
        ("lb-copy", "--worktree", "--copy"),
        ("lb-far", "--copy", "--worktree"),
    ] {
        let rig = Rig::idle(tag);
        repository(&rig);
        let (uuid, tip) = archived(&rig, parent, "lbParent");
        let head = commit(&rig.project, "elsewhere");
        let stderr = started(&rig, child, "lbChild", Some(&uuid));
        let told = warnings(&stderr, &tip);
        assert_eq!(told.len(), 1, "{tag}, one line for {tip}: {stderr:?}");
        assert!(
            told[0].contains(&head[..7]),
            "{tag}, the line names HEAD {head}: {told:?}"
        );
        assert_eq!(
            git_in(
                &rig.home.join("worktrees").join("lbChild"),
                &["rev-parse", "HEAD"]
            ),
            head,
            "{tag}, the child still starts from HEAD"
        );
    }
}

/// The quiet half: HEAD is the final commit, or HEAD holds it, or the parent had no managed work.
#[test]
fn a_managed_child_that_misses_nothing_says_nothing_of_a_final_commit() {
    if skip() {
        return;
    }
    let rig = Rig::idle("lb-quiet");
    repository(&rig);
    let (uuid, tip) = archived(&rig, "--worktree", "lbParent");
    git_in(&rig.project, &["merge", "-q", "--ff-only", &tip]);
    let stderr = started(&rig, "--worktree", "lbSame", Some(&uuid));
    assert!(!stderr.contains("Warning: "), "HEAD is {tip}: {stderr:?}");

    commit(&rig.project, "later");
    let stderr = started(&rig, "--worktree", "lbAhead", Some(&uuid));
    assert!(
        !stderr.contains("Warning: "),
        "HEAD holds {tip}: {stderr:?}"
    );

    let meta = archive_meta(&rig, &uuid);
    let kept = std::fs::read_to_string(&meta).unwrap_or_default();
    let row = format!("git_final_commit={tip}");
    let none = kept.replace(&row, "git_final_commit=-");
    std::fs::write(&meta, none).expect("an archive without managed work");
    let stderr = started(&rig, "--worktree", "lbNone", Some(&uuid));
    assert!(!stderr.contains("Warning: "), "no commit: {stderr:?}");

    // The archive is a file that anybody can edit: no byte of a damaged row reaches the terminal.
    let damaged = kept.replace(&row, "git_final_commit=\u{1b}[31mdeadbeef");
    std::fs::write(&meta, damaged).expect("an archive with a damaged row");
    let stderr = started(&rig, "--worktree", "lbDamaged", Some(&uuid));
    assert!(!stderr.contains('\u{1b}'), "a damaged row: {stderr:?}");
}

/// git says why it made no worktree. The reason stands in front of ae's own line (#16).
#[test]
fn a_worktree_that_git_refuses_keeps_the_reason_of_git() {
    if skip() {
        return;
    }
    let rig = Rig::idle("lb-unborn");
    // No commit exists, so git has nothing to check out.
    git_in(&rig.project, &["init", "-q"]);
    let (code, stdout, stderr) = rig.launch(&["--worktree", "lbUnborn"]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    let (reason, _) = stderr
        .split_once("Error: could not create a git worktree at ")
        .unwrap_or_else(|| panic!("no error of ae: {stderr:?}"));
    // The words behind `fatal:` differ between the releases of git.
    assert!(
        reason.lines().any(|line| line.contains("fatal: ")),
        "the reason of git: {stderr:?}"
    );
}

/// ae asks git twice. After a hook that fails, the second answer is only that the directory exists,
/// so the reason is in the first one. A person repairs something and starts the same name again.
/// Then the project can still hold the registration of the first launch, and that is no reason
/// either: the words of the hook are there each time. They come from the repository, so they are
/// shown inert.
#[test]
fn a_checkout_hook_that_fails_is_named_with_its_own_words() {
    if skip() {
        return;
    }
    let rig = Rig::idle("lb-hook");
    repository(&rig);
    let hooks = rig.project.join(".git/hooks");
    std::fs::create_dir_all(&hooks).expect("the hooks of the project");
    let hook = hooks.join("post-checkout");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\nprintf '\\033[31m{HOOK_SAYS}\\n' >&2\nexit 2\n"),
    )
    .expect("a hook");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
        .expect("an executable hook");
    let session = "lbHook";
    let work = rig.home.join("worktrees").join(session);
    let last = format!(
        "Error: could not create a git worktree at {}\n",
        work.display()
    );
    for turn in ["first", "second"] {
        let (code, stdout, stderr) = rig.launch(&["--worktree", session]);
        assert_eq!(code, Some(1), "{turn}: {stdout}{stderr}");
        let reason = stderr
            .strip_suffix(&last)
            .unwrap_or_else(|| panic!("{turn}, ae's own line stands last: {stderr:?}"));
        assert!(
            reason.contains(HOOK_SAYS),
            "{turn}, the words of the hook: {stderr:?}"
        );
        assert!(
            !stderr.contains('\u{1b}'),
            "{turn}, a raw escape byte: {stderr:?}"
        );
        assert!(
            !work.exists() && !rig.dir(session).exists(),
            "{turn}, a failed launch leaves nothing"
        );
    }
}
