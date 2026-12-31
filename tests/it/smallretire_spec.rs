//! Acceptance of a part of the slice smalls152: `retire` says why it keeps a tree that ae can never
//! prove clean, and names the repository when the tree is not of the session.
//!
//! ORACLE: the contract of the slice, and real git. A tracked symbolic link and a submodule stop the
//! proof, whoever owns the repository. Nobody can merge or clean them away, so the way out is the
//! printed takeover. The word of `ae worktree gc` for such a tree stays (`gcspeed_spec`).

use std::path::{Path, PathBuf};

use super::{Bench, Said, commit, git_in, link, outside, printed, repository, retire, skip, text};

const FOREIGN: &str = "another repository";
const CLEAN_IT: &str = "merge or clean it";

/// A repository of somebody else beside the project, and a tree of it for the seat `name`.
fn foreign(bench: &Bench, name: &str, prepare: impl FnOnce(&Path)) -> (PathBuf, PathBuf) {
    let repo = bench.work().join(format!("other-{name}"));
    repository(&repo);
    prepare(&repo);
    let tree = bench.work().join(format!("tree-of-{name}"));
    let branch = format!("branch-of-{name}");
    git_in(
        &repo,
        &["worktree", "add", "-q", "-b", &branch, text(&tree)],
    );
    bench
        .spawn_from_shell(name, &["--dir", text(&tree)])
        .accepted("SETUP: a seat in the other repository");
    (repo, tree)
}

/// The refusal has all of `said` and nothing of `never`. Its own command then frees the seat, and
/// the tree stays.
#[track_caller]
fn refused(bench: &Bench, (name, tree): (&str, &Path), said: &[&str], never: &[&str]) {
    let refusal: Said = retire(bench, &[name]);
    refusal.failed(name);
    refusal.names(&[text(tree)]);
    refusal.names(said);
    for wrong in never.iter().chain(&["unsupported mode"]) {
        assert!(!refusal.err.contains(wrong), "{name}: {wrong}: {refusal:?}");
    }
    assert!(bench.slot(name).is_some(), "{name}: nothing was retired");
    let takeover = printed(bench, &refusal, "retire", " [reason]");
    outside(bench, &takeover).accepted(&takeover);
    assert_eq!(bench.slot(name), None, "{name}: the way out works");
    assert!(tree.join("a.txt").is_file(), "{name}: the tree stays");
}

/// RED on 9fbbc56e4: `(branch linked, unsupported mode)` and the advice to merge or clean it.
///
/// Kills: one sentence for both causes, and another repository named where there is none.
#[test]
fn smalls_retire_names_the_link_or_the_submodule_that_stops_the_proof() {
    if skip() {
        return;
    }
    let bench = Bench::new("smcause");
    link(Path::new("a.txt"), &bench.repo.join("alias"));
    git_in(&bench.repo, &["add", "alias"]);
    git_in(&bench.repo, &["commit", "-q", "-m", "a link"]);
    super::worker(&bench, "linked", "linked");
    let own = bench.tree("linked");
    let never = [CLEAN_IT, FOREIGN, "submodule"];
    refused(&bench, ("linked", &own), &["symbolic link"], &never);

    let (repo, tree) = foreign(&bench, "nested", |repo| {
        let head = git_in(repo, &["rev-parse", "HEAD"]);
        let entry = format!("160000,{head},part");
        git_in(repo, &["update-index", "--add", "--cacheinfo", &entry]);
        git_in(repo, &["commit", "-q", "-m", "a submodule"]);
    });
    let said = ["submodule", FOREIGN, text(&repo)];
    refused(
        &bench,
        ("nested", &tree),
        &said,
        &[CLEAN_IT, "symbolic link"],
    );
}

/// RED on 9fbbc56e4: `(branch branch-of-ahead, unmerged)` without a word about the repository.
///
/// Kills: another repository as a reason of its own. Open work there still stops the seat for its
/// own reason, and a clean, merged tree there stops nobody, as today.
#[test]
fn smalls_retire_names_another_repository_only_where_it_refuses() {
    if skip() {
        return;
    }
    let bench = Bench::new("smother");
    let (repo, tree) = foreign(&bench, "ahead", |_| {});
    commit(&tree, "b.txt", "work\n");
    let said = ["unmerged", CLEAN_IT, FOREIGN, text(&repo)];
    refused(&bench, ("ahead", &tree), &said, &[]);

    let (_, tree) = foreign(&bench, "merged", |_| {});
    let done = retire(&bench, &["merged"]);
    done.accepted("a clean, merged tree of another repository");
    assert!(done.err.contains("(clean, merged)"), "{done:?}");
    assert!(tree.is_dir(), "the tree stays: {done:?}");
}
