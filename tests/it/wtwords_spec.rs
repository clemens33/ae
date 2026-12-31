//! Acceptance of the slice wtwords: words of `retire`, `requests`, `spawn --worktree` and
//! `ae worktree gc` that a person can act on.
//!
//! ORACLE: the contract of the slice and real git. A printed command is not compared with a text
//! only: the test types it into a plain shell outside ae and looks at what it does.

use std::path::Path;

use super::{Bench, SESSION, Said, WORKER, commit, git_in, helper, link, make_dir, read};
use super::{remove, repository, run, shadowed_path, skip, text, write};

#[path = "smallretire_spec.rs"]
mod smallretire_spec;

/// The one line that explains `clean?`.
const QUICK: &str = "clean?: only the quick checks ran, because another reason keeps the tree.\n";
/// A project whose path needs shell quotes.
const QUOTED: &str = "it's my project";
/// A branch that a shell changes or refuses without quotes. Git accepts it.
const ODD: &str = "feat/it's-$HOME";

/// Type `line` into a shell outside ae.
fn outside(bench: &Bench, line: &str) -> Said {
    let mut shell = helper(Path::new("/bin/sh"));
    bench.at_home(&mut shell);
    run(shell.args(["-c", line]).env("PATH", shadowed_path()))
}

/// A worker in a new tree on a branch of its own.
#[track_caller]
fn worker(bench: &Bench, name: &str, branch: &str) {
    bench
        .spawn_from_shell(name, &["--worktree", branch])
        .accepted("SETUP: the worker");
}

fn retire(bench: &Bench, words: &[&str]) -> Said {
    run(bench.shell("retire").args(words))
}

/// The git commands of a message, each from its first word to the end of its line.
fn commands(said: &Said) -> Vec<&str> {
    let lines = said.err.lines();
    lines
        .filter_map(|line| Some(&line[line.find("git -C ")?..]))
        .collect()
}

/// The words that a shell makes of a printed git command, without `git` itself. An exact comparison
/// also proves that nothing in it forces git: files and commits can change before a person types it.
#[track_caller]
fn words(bench: &Bench, line: &str) -> Vec<String> {
    let echo = line.replacen("git ", "printf '%s\\n' ", 1);
    let said = outside(bench, &echo);
    said.accepted(&echo);
    said.out.lines().map(str::to_owned).collect()
}

/// The helper command at the end of a line, without the placeholder `tail` behind it.
#[track_caller]
fn printed(bench: &Bench, said: &Said, name: &str, tail: &str) -> String {
    let own = bench.dir().join(name).display().to_string();
    let heads = [
        format!("'{own}' "),
        format!("{own} "),
        format!("ae @{SESSION} {name} "),
    ];
    let ended = said.err.lines().filter_map(|line| line.strip_suffix(tail));
    let mut found = ended.filter_map(|line| {
        let at = heads.iter().find_map(|head| line.find(head.as_str()))?;
        Some(line[at..].to_owned())
    });
    found
        .next()
        .unwrap_or_else(|| panic!("a command for {name}: {said:?}"))
}

/// Let the last move of HEAD in `tree` be `hours` ago.
#[track_caller]
fn age(bench: &Bench, tree: &Path, hours: u64) {
    let line = format!(
        "at=$(( $(date +%s) - {} )) && GIT_COMMITTER_DATE=\"@$at +0000\" git -C '{}' -c user.name=t -c user.email=t@t reset -q --soft HEAD",
        hours * 3600,
        tree.display()
    );
    outside(bench, &line).accepted("SETUP: an older tree");
}

/// The cleanup listing, seen from the main checkout.
#[track_caller]
fn listing(bench: &Bench) -> String {
    let said = run(bench.public(&["worktree", "gc"]).current_dir(&bench.repo));
    said.accepted("the cleanup listing");
    said.out
}

/// Do what the refusal of an existing branch says: the option it names, and a new start with it.
#[track_caller]
fn go_on(bench: &Bench, said: &Said) {
    let option = said.err.split_once(" use --dir ");
    let option = option.and_then(|(_, rest)| rest.split_once(" instead of --worktree."));
    let Some((folder, _)) = option else {
        panic!("the option that goes on: {said:?}");
    };
    let spawn = bench.dir().join("spawn");
    let line = format!(
        "'{}' {WORKER} --using solx --dir {folder} -- go on",
        spawn.display()
    );
    outside(bench, &line).accepted(&line);
    let recorded = bench.row("work_dir", WORKER);
    assert_eq!(recorded.as_deref(), Some(text(&bench.tree(WORKER))));
}

// ---- retire ----------------------------------------------------------------------------------

/// Kills: a command that needs the right folder or breaks at a quote, and advice that leaves the
/// name of the worker taken.
#[test]
fn the_commands_after_a_merge_free_the_name_of_the_worker() {
    if skip() {
        return;
    }
    let bench = Bench::named("wwmerged", QUOTED);
    worker(&bench, WORKER, ODD);
    let tree = bench.tree(WORKER);
    commit(&tree, "b.txt", "done\n");
    git_in(&bench.repo, &["merge", "-q", "--no-edit", ODD]);
    let said = retire(&bench, &[WORKER]);
    said.accepted("a merged worker");
    let note = format!(
        "note: '{WORKER}' left worktree {} (clean, merged). 'ae worktree gc' can remove it in 2 days.\n",
        text(&tree)
    );
    assert!(said.err.starts_with(&note), "{said:?}");
    assert!(said.err.contains("if nobody else works there"), "{said:?}");
    assert!(listing(&bench).contains("keep: recent"), "not on this day");
    let lines = commands(&said);
    assert_eq!(lines.len(), 2, "{said:?}");
    let repo = text(&bench.repo);
    let wanted = [
        vec!["-C", repo, "worktree", "remove", text(&tree)],
        vec!["-C", repo, "branch", "-d", ODD],
    ];
    for (line, wanted) in lines.into_iter().zip(wanted) {
        assert_eq!(words(&bench, line), wanted, "{line}");
        outside(&bench, line).accepted(line);
    }
    assert!(!tree.exists(), "the tree is gone");
    let branch = format!("refs/heads/{ODD} ");
    let refs = bench.refs();
    assert!(!refs.iter().any(|row| row.starts_with(&branch)), "{refs:?}");
    worker(&bench, WORKER, ODD);
    bench.assert_seated(WORKER, ODD, &bench.sha("HEAD"));
}

/// Kills: a day that is rounded down, so that `gc` still refuses on it, and a promise for a tree
/// that `gc` never removes.
#[test]
fn the_note_says_when_the_cleanup_can_take_the_tree() {
    if skip() {
        return;
    }
    let bench = Bench::new("wwwhen");
    for (name, hours, when, verdict) in [
        ("late", 25, Some("in 1 day"), "keep: recent"),
        ("ripe", 49, Some("now"), "remove "),
        ("silent", 0, None, "keep: idle unknown"),
    ] {
        worker(&bench, name, name);
        let tree = bench.tree(name);
        age(&bench, &tree, hours);
        if when.is_none() {
            let log = git_in(&tree, &["rev-parse", "--git-path", "logs/HEAD"]);
            remove(&tree.join(log));
        }
        let said = retire(&bench, &[name]);
        said.accepted(name);
        let first = said.err.lines().next().unwrap_or_default();
        let ending = when.map_or_else(
            || "(clean, merged).".to_owned(),
            |when| format!("(clean, merged). 'ae worktree gc' can remove it {when}."),
        );
        assert!(first.ends_with(&ending), "{name}: {said:?}");
        assert_eq!(commands(&said).len(), 2, "{name}: {said:?}");
        let rows = listing(&bench);
        let row = rows.lines().find(|row| row.ends_with(text(&tree)));
        let row = row.unwrap_or_default();
        assert!(row.starts_with(verdict), "{name}: {rows}");
    }
}

/// Kills: `git branch -d` for a branch that git does not call merged, or for no branch.
#[test]
fn without_a_merged_branch_only_the_tree_gets_a_command() {
    if skip() {
        return;
    }
    let bench = Bench::new("wwpatch");
    for name in ["patched", "loose"] {
        worker(&bench, name, name);
    }
    let (patched, loose) = (bench.tree("patched"), bench.tree("loose"));
    commit(&patched, "p.txt", "patch\n");
    commit(&bench.repo, "m.txt", "main moves\n");
    git_in(&bench.repo, &["cherry-pick", "patched"]);
    git_in(&loose, &["checkout", "-q", "--detach"]);
    for (name, tree, proof) in [
        ("patched", &patched, "(clean, patch match)"),
        ("loose", &loose, "(clean, merged)"),
    ] {
        let said = retire(&bench, &[name]);
        said.accepted(name);
        assert!(said.err.contains(proof), "SETUP: {said:?}");
        let lines = commands(&said);
        assert_eq!(lines.len(), 1, "{name}: {said:?}");
        let wanted = ["-C", text(&bench.repo), "worktree", "remove", text(tree)];
        assert_eq!(words(&bench, lines[0]), wanted, "{name}");
        outside(&bench, lines[0]).accepted(lines[0]);
        assert!(!tree.exists(), "the tree of {name} is gone");
        assert!(!bench.sha(name).is_empty(), "the branch {name} stays");
    }
}

/// A tree whose path would ring the bell of a terminal. It belongs to the worker by its branch.
#[test]
fn a_path_with_a_control_character_gets_no_command() {
    if skip() {
        return;
    }
    let bench = Bench::new("wwbell");
    let tree = bench.work().join("be\u{7}ll");
    let add = ["worktree", "add", "-q", "-b", WORKER, text(&tree)];
    git_in(&bench.repo, &add);
    bench
        .spawn_from_shell(WORKER, &[])
        .accepted("SETUP: a seat");
    let said = retire(&bench, &[WORKER]);
    said.accepted("a clean tree");
    assert!(said.err.contains("(clean, merged)"), "SETUP: {said:?}");
    let before = bench.facts();
    let refused = bench.spawn_from_shell("other", &["--worktree", WORKER]);
    bench.assert_refused("a branch in that tree", &refused, &before);
    refused.names(&["Branch 'worker' already exists"]);
    for answer in [&said, &refused] {
        assert!(commands(answer).is_empty(), "{answer:?}");
        assert!(!answer.err.contains("--dir"), "{answer:?}");
        assert!(!answer.err.contains('\u{7}'), "{answer:?}");
    }
}

/// Kills: `retire bob` for a shell that has no such command, and a refusal or a takeover that
/// leaves a person to find the work alone. The main checkout is on `trunk`, and a branch `main`
/// already has the work, so a command that names `main` shows nothing.
#[test]
fn open_work_is_shown_by_a_command_and_the_takeover_works_outside() {
    if skip() {
        return;
    }
    let bench = Bench::named("wwopen", QUOTED);
    write(&bench.repo.join(".git/info/exclude"), "*.bak\n");
    git_in(&bench.repo, &["branch", "-m", "main", "trunk"]);
    let cases: [(&str, &[&str]); 3] = [
        ("ahead", &["ahead.txt"]),
        ("both", &["both.txt", "stray.txt"]),
        ("notes", &["notes.bak"]),
    ];
    for (name, work) in cases {
        worker(&bench, name, name);
        let tree = bench.tree(name);
        for file in work {
            if *file == format!("{name}.txt") {
                commit(&tree, file, "work\n");
            } else {
                write(&tree.join(file), "work\n");
            }
        }
        git_in(&bench.repo, &["branch", "-f", "main", name]);
        let refused = retire(&bench, &[name]);
        refused.failed(name);
        let shown = commands(&refused);
        assert_eq!(shown.len(), work.len(), "one command each: {refused:?}");
        for (line, file) in shown.iter().zip(work) {
            let said = outside(&bench, line);
            said.accepted(line);
            assert!(said.out.contains(file), "{line} shows {file}: {said:?}");
        }
        let takeover = printed(&bench, &refused, "retire", " [reason]");
        let kept = outside(&bench, &format!("{takeover} 'another plan'"));
        kept.accepted(&takeover);
        assert!(kept.err.contains(text(&tree)), "the path: {kept:?}");
        assert_eq!(commands(&kept), shown, "{name}");
        // The next output of a terminal must not stand behind a command.
        let whole = kept.err.ends_with('\n') && !kept.err.contains("\n\n");
        assert!(whole, "each line is whole: {kept:?}");
        assert_eq!(bench.slot(name), None, "the seat of {name} is free");
        assert_eq!(read(&tree.join(work[0])), "work\n", "the work stays");
    }
}

#[test]
fn a_worker_that_owes_a_reply_is_retired_by_the_printed_command() {
    if skip() {
        return;
    }
    let bench = Bench::new("wwowed");
    bench.spawn(WORKER, &[]).accepted("SETUP: a task");
    let refused = retire(&bench, &[WORKER]);
    refused.failed("an owed reply");
    let line = printed(&bench, &refused, "retire", " <reason>");
    outside(&bench, &format!("{line} 'not needed'")).accepted(&line);
    assert_eq!(bench.slot(WORKER), None, "the seat is free");
}

// ---- requests and gc -------------------------------------------------------------------------

#[test]
fn requests_from_a_shell_names_a_command_that_works_there() {
    if skip() {
        return;
    }
    let bench = Bench::new("wwrequests");
    for words in [&[][..], &["mine"], &["inbox"]] {
        let refused = run(bench.shell("requests").args(words));
        assert_eq!(refused.code, Some(1), "{words:?}: {refused:?}");
        let line = printed(&bench, &refused, "requests", "");
        outside(&bench, &line).accepted(&line);
    }
}

/// Kills: the line on every listing, and a line for each row.
#[test]
fn the_listing_explains_the_question_mark_only_where_one_stands() {
    if skip() {
        return;
    }
    let bench = Bench::new("wwquick");
    for name in ["one", "two"] {
        worker(&bench, name, name);
    }
    let owned = listing(&bench);
    assert_eq!(owned.matches("clean?  ").count(), 2, "SETUP: {owned}");
    assert_eq!(owned.matches(QUICK).count(), 1, "{owned}");
    assert!(owned.ends_with(&format!("{QUICK}0 of 2 can go.\n")));
    for name in ["one", "two"] {
        retire(&bench, &[name]).accepted(name);
        age(&bench, &bench.tree(name), 49);
    }
    let ripe = listing(&bench);
    assert!(ripe.contains("2 of 2 can go."), "SETUP: {ripe}");
    assert!(!ripe.contains("clean?"), "{ripe}");
}

// ---- spawn --worktree ------------------------------------------------------------------------

/// The way of a person who retired a worker too early.
#[test]
fn a_branch_in_a_tree_names_the_folder_to_go_on() {
    if skip() {
        return;
    }
    let bench = Bench::named("wwbranch", QUOTED);
    worker(&bench, WORKER, ODD);
    commit(&bench.tree(WORKER), "half.txt", "half\n");
    retire(&bench, &[WORKER, "--keep-worktree"]).accepted("SETUP: the seat is free");
    let before = bench.facts();
    let said = bench.spawn_from_shell(WORKER, &["--worktree", ODD]);
    bench.assert_refused("a branch in a tree", &said, &before);
    let place = format!(
        "Branch '{ODD}' already exists, checked out in {}.",
        text(&bench.tree(WORKER))
    );
    said.names(&[&place, "another branch name"]);
    go_on(&bench, &said);
}

#[test]
fn a_branch_without_a_tree_names_the_command_that_makes_one() {
    if skip() {
        return;
    }
    let bench = Bench::named("wwparked", QUOTED);
    git_in(&bench.repo, &["branch", ODD, "HEAD~1"]);
    let before = bench.facts();
    let said = bench.spawn_from_shell(WORKER, &["--worktree", ODD]);
    bench.assert_refused("a branch without a tree", &said, &before);
    let exists = format!("Branch '{ODD}' already exists.");
    said.names(&[&exists, "another branch name"]);
    let lines = commands(&said);
    assert_eq!(lines.len(), 1, "{said:?}");
    let tree = bench.tree(WORKER);
    let (repo, place) = (text(&bench.repo), text(&tree));
    let wanted = ["-C", repo, "worktree", "add", place, ODD];
    assert_eq!(words(&bench, lines[0]), wanted);
    outside(&bench, lines[0]).accepted(lines[0]);
    bench.assert_tree(&tree, ODD, &bench.sha(ODD));
    go_on(&bench, &said);
}

/// Kills: a folder with other work in it as the way to go on, and a link that moves the new tree.
#[test]
fn a_branch_without_a_tree_names_no_place_that_is_taken() {
    if skip() {
        return;
    }
    let bench = Bench::new("wwtaken");
    git_in(&bench.repo, &["branch", "parked", "HEAD~1"]);
    let (beside, elsewhere) = (bench.beside(), bench.work().join("elsewhere"));
    make_dir(&elsewhere);
    let refused = |what: &str| {
        let before = bench.facts();
        let said = bench.spawn_from_shell(WORKER, &["--worktree", "parked"]);
        bench.assert_refused(what, &said, &before);
        said.names(&["Branch 'parked' already exists.", "another branch name"]);
        assert!(commands(&said).is_empty(), "{what}: {said:?}");
        assert!(!said.err.contains("--dir"), "{what}: {said:?}");
    };
    link(&elsewhere, &beside);
    refused("a link as the parent");
    remove(&beside);
    make_dir(&beside);
    link(&bench.work().join("nowhere"), &bench.tree(WORKER));
    refused("a dangling link at the place");
    remove(&bench.tree(WORKER));
    let place = bench.tree(WORKER);
    let add = ["worktree", "add", "-q", "-b", "another", text(&place)];
    git_in(&bench.repo, &add);
    refused("a tree with other work");
}

/// The session runs below a linked tree, so the main checkout and the tree of the session differ.
/// Kills: a second worker in either of them, a folder that is gone, and one message for two faults.
#[test]
fn a_bad_name_and_a_branch_without_a_free_folder_get_no_folder() {
    if skip() {
        return;
    }
    let bench = Bench::prepared("wwnofolder", "--local", |work| {
        let (repo, linked) = (work.join("project"), work.join("linked"));
        repository(&repo);
        git_in(
            &repo,
            &["worktree", "add", "-q", "-b", "side", text(&linked)],
        );
        let inside = linked.join("sub");
        make_dir(&inside);
        (repo, inside)
    });
    let gone = bench.hand_made("gone");
    std::fs::remove_dir_all(&gone).unwrap_or_else(|why| panic!("{}: {why}", gone.display()));
    let before = bench.facts();
    for (branch, first) in [
        ("a..b", "Invalid branch name 'a..b'."),
        ("main", "Branch 'main' already exists"),
        ("side", "Branch 'side' already exists"),
        ("gone", "Branch 'gone' already exists"),
    ] {
        let said = bench.spawn_from_shell(WORKER, &["--worktree", branch]);
        bench.assert_refused(branch, &said, &before);
        said.names(&[first]);
        let exists = said.err.contains("already exists");
        assert_eq!(said.err.contains("another branch name"), exists, "{said:?}");
        assert!(!said.err.contains("--dir"), "{said:?}");
        assert!(commands(&said).is_empty(), "{said:?}");
    }
}
