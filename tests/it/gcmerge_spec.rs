//! Frozen acceptance of the slice gcmerge: `ae worktree gc` and the retire guard see work that is
//! integrated under another commit id, or that so far only the upstream holds.
//!
//! ORACLE: the seven rulings of 28 December 2026 for this slice, never the output of a release.
//! Real git makes every repository, remote, rebase and stopped operation in a private scratch
//! root. A cell first asks git for the facts that it rests on, and only then asks `ae`.
//!
//! The wording of the new keep reason is the product's choice. A cell only requires that it is
//! none of the reasons that `docs/reference/commands.md` gives to other causes.
//!
//! [`GIT_SHIM`] is the one external fixture. Every call reaches real git, and one mode changes one
//! answer or one ref at one named point. Its marker proves that the change happened.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and read real repositories in process-owned scratch roots"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::cli::{OwnedScratch, Runner, ae, bounded, git_in, shadowed_path};
use super::renametell_routing_spec::Rig;

/// Exit code, stdout, stderr.
type Answer = (Option<i32>, String, String);

/// The columns of the listing, as documented.
const COLUMNS: &[&str] = &[
    "VERDICT", "MERGED", "IDLE", "STATE", "BRANCH", "OWNER", "PATH",
];

/// Every keep reason that the documentation gives to another cause. `ignored-data` also names a
/// path, so [`is_new`] compares its first word.
const DOCUMENTED: &[&str] = &[
    "bare",
    "missing",
    "locked",
    "unknown",
    "not a real dir",
    "current dir",
    "caller unknown",
    "owner",
    "owners unknown",
    "no target",
    "unmerged",
    "idle unknown",
    "recent",
    "dirty",
    "dirty (bytes)",
    "index-flags",
    "unsupported mode",
    "untracked",
    "clean unknown",
];

// ---- files and git -----------------------------------------------------------

fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn text(path: &Path) -> &str {
    path.to_str()
        .unwrap_or_else(|| panic!("not UTF-8: {}", path.display()))
}

fn make_dir(path: &Path) {
    fs::create_dir_all(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
}

fn write(path: &Path, body: &str) {
    fs::write(path, body).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Write `file` in the work tree `at` and commit it alone.
fn commit(at: &Path, file: &str, body: &str) {
    write(&at.join(file), body);
    git_in(at, &["add", file]);
    git_in(at, &["commit", "-q", "-m", file]);
}

/// Run several git commands in one work tree.
fn git_all(at: &Path, calls: &[&[&str]]) {
    for args in calls {
        git_in(at, args);
    }
}

/// Let every entry in the tree's own HEAD reflog be `days` days old.
fn age(tree: &Path, days: u64) {
    let own = PathBuf::from(git_in(tree, &["rev-parse", "--absolute-git-dir"]));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let epoch = now.saturating_sub(days * 86_400 + 60);
    let log = own.join("logs/HEAD");
    let mut aged = String::new();
    for line in read(&log).lines() {
        let Some((who, stamp)) = line.split_once("> ") else {
            panic!("a reflog row without an identity: {line}");
        };
        let Some((_, rest)) = stamp.split_once(' ') else {
            panic!("a reflog row without a time: {line}");
        };
        let _ = writeln!(aged, "{who}> {epoch} {rest}");
    }
    write(&log, &aged);
}

/// Run a git command that stops on purpose: it fails, and its operation stays in progress.
fn stops(tree: &Path, command: &str) {
    let alias = format!("alias.stops=!git {command} || :");
    git_in(tree, &["-c", &alias, "stops"]);
}

/// `git rebase -i main` with a `break` before the first step. The tree is clean on the tip of
/// `main` with a detached HEAD, and only its branch holds its commits.
fn stop_in_rebase(tree: &Path) {
    let editor = "sequence.editor=perl -pi -e 'print qq(break\\n) if $. == 1'";
    git_in(tree, &["-c", editor, "rebase", "-q", "-i", "main"]);
}

/// Whether the tree's OWN git dir holds the operation marker `name` while git sees no change.
fn holds(tree: &Path, name: &str) -> bool {
    let own = PathBuf::from(git_in(tree, &["rev-parse", "--absolute-git-dir"]));
    own.join(name).exists() && git_in(tree, &["status", "--porcelain"]).is_empty()
}

// ---- one repository ----------------------------------------------------------

/// A repository on `main`, and the linked trees that a cell puts beside it.
struct World {
    root: PathBuf,
    repo: PathBuf,
    _owned: Option<OwnedScratch>,
}

impl World {
    /// A repository with an empty state root of its own.
    fn new(tag: &str) -> Self {
        let scratch = OwnedScratch::root("gcm", tag);
        let base = Self::under(&scratch);
        make_dir(&base.root.join("state/sessions"));
        write(
            &base.root.join("config"),
            "[workspace]\nquota = off\nchat = off\n",
        );
        Self {
            _owned: Some(scratch),
            ..base
        }
    }

    /// A repository below a scratch root that another fixture owns.
    fn under(root: &Path) -> Self {
        let root = real(root);
        let repo = root.join("repo");
        make_dir(&repo);
        git_in(&repo, &["init", "-q", "-b", "main"]);
        write(&repo.join(".gitignore"), "target/\n.local/\n");
        git_in(&repo, &["add", ".gitignore"]);
        commit(&repo, "a.txt", "constant");
        Self {
            root,
            repo,
            _owned: None,
        }
    }

    /// A linked tree on the new branch `name`, which starts at `from`.
    fn tree(&self, name: &str, from: &str) -> PathBuf {
        let tree = self.root.join(name);
        git_in(
            &self.repo,
            &["worktree", "add", "-q", "-b", name, text(&tree), from],
        );
        tree
    }

    /// A linked tree with a detached HEAD at `from`.
    fn loose_tree(&self, name: &str, from: &str) -> PathBuf {
        let tree = self.root.join(name);
        git_in(
            &self.repo,
            &["worktree", "add", "-q", "--detach", text(&tree), from],
        );
        tree
    }

    /// Copy commits to `main`. `main` moves first, so every copy has another parent and id.
    fn land(&self, picked: &[&str]) {
        commit(&self.repo, "moved.txt", "moved");
        for &commits in picked {
            git_in(&self.repo, &["cherry-pick", commits]);
        }
    }

    fn sha(&self, name: &str) -> String {
        git_in(&self.repo, &["rev-parse", name])
    }

    /// What git says about `head` against `target`: the count of commits that the target does not
    /// have, merges included, and then the sign of every line of `git cherry`.
    fn signs(&self, target: &str, head: &str) -> String {
        let range = format!("{target}..{head}");
        let count = git_in(&self.repo, &["rev-list", "--count", &range]);
        let signs: String = git_in(&self.repo, &["cherry", target, head])
            .lines()
            .filter_map(|line| line.chars().next())
            .collect();
        format!("{count} {signs}").trim_end().to_owned()
    }

    /// Every local branch with its commit.
    fn branches(&self) -> String {
        let format = "--format=%(refname) %(objectname)";
        git_in(&self.repo, &["for-each-ref", format, "refs/heads"])
    }

    /// Give the repository a remote with the default branch `main`, which the local `main` tracks.
    fn publish(&self) {
        let remote = self.root.join("remote.git");
        git_all(
            &self.repo,
            &[
                &["clone", "-q", "--bare", ".", text(&remote)],
                &["remote", "add", "origin", text(&remote)],
                &["fetch", "-q", "origin"],
                &["branch", "-q", "--set-upstream-to=origin/main", "main"],
                &["remote", "set-head", "origin", "main"],
            ],
        );
    }

    /// A colleague's clone of the remote.
    fn peer(&self) -> PathBuf {
        let peer = self.root.join("peer");
        let remote = self.root.join("remote.git");
        git_in(&self.repo, &["clone", "-q", text(&remote), text(&peer)]);
        peer
    }

    /// The colleague takes the commits of `branch` as they are.
    fn peer_merges(&self, peer: &Path, branch: &str) {
        git_in(peer, &["fetch", "-q", text(&self.repo), branch]);
        git_in(peer, &["merge", "-q", "--ff-only", "FETCH_HEAD"]);
    }

    /// The colleague pushes and this repository fetches. Returns the new upstream commit.
    fn share(&self, peer: &Path) -> String {
        git_in(peer, &["push", "-q", "origin", "HEAD:main"]);
        git_in(&self.repo, &["fetch", "-q", "origin"]);
        self.sha("origin/main")
    }

    /// A stopped session whose spawned seat records `tree` as its work dir.
    fn owner(&self, tree: &Path) {
        let dir = self.root.join("state/sessions/owner");
        make_dir(&dir);
        let rows = format!(
            "schema=2\nsession=owner\nsession_id=27500000-1111-2222-3333-444455557777\nmode=local\nwork_dir={repo}\norigin={repo}\nseat.main=lead\nprofile.main=fake\nagent_bin.main=claude\nseat.spawned.0=worker\nprofile.spawned.0=fake\nagent_bin.spawned.0=claude\nwork_dir.spawned.0={}\n",
            tree.display(),
            repo = self.repo.display()
        );
        write(&dir.join("meta"), &rows);
    }

    /// `ae worktree gc <args>` from `cwd`, not yet run.
    fn command(&self, cwd: &Path, args: &[&str]) -> Runner {
        let mut command = ae();
        command
            .current_dir(cwd)
            .env("PWD", cwd)
            .env("HOME", &self.root)
            .env("AE_HOME", self.root.join("state"))
            .env("CONFIG_FILE", self.root.join("config"))
            .args(["worktree", "gc"])
            .args(args);
        command
    }

    fn gc(&self, cwd: &Path, args: &[&str]) -> Answer {
        run(self.command(cwd, args))
    }

    /// The dry run from the main tree.
    #[track_caller]
    fn list(&self) -> String {
        let answer = self.gc(&self.repo, &[]);
        assert_eq!(answer.0, Some(0), "{answer:?}");
        answer.1
    }

    /// Confirm `listing`: every removal must succeed, and no branch may change.
    #[track_caller]
    fn confirm(&self, listing: &str) -> Answer {
        let before = self.branches();
        let answer = self.gc(&self.repo, &["--remove", &token(listing)]);
        assert_eq!(answer.0, Some(0), "{answer:?}");
        assert_eq!(self.branches(), before, "a branch changed: {answer:?}");
        answer
    }

    /// Confirm `listing` after a change: `ae` must refuse and remove nothing.
    #[track_caller]
    fn refuses(&self, listing: &str, tree: &Path, change: &str) {
        let before = self.branches();
        let answer = self.gc(&self.repo, &["--remove", &token(listing)]);
        assert_eq!(answer.0, Some(1), "{change}: {answer:?}");
        assert!(tree.join("a.txt").exists(), "{change}: {answer:?}");
        assert_eq!(self.branches(), before, "{change}: {answer:?}");
        assert!(
            format!("{}{}", answer.1, answer.2).contains("nothing was removed"),
            "{change}: {answer:?}"
        );
    }
}

fn run(mut command: Runner) -> Answer {
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("ae did not start: {error}"));
    let Some(output) = bounded(child, Duration::from_secs(45)) else {
        panic!("ae did not return within 45 s");
    };
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

// ---- the listing -------------------------------------------------------------

/// The line that names the repository and the target.
#[track_caller]
fn target_line(listing: &str) -> &str {
    listing
        .lines()
        .find(|line| line.starts_with("Worktrees of "))
        .unwrap_or_else(|| panic!("no target line: {listing}"))
}

/// The cell of `tree` in `column`, cut where the header puts that column.
#[track_caller]
fn cell<'a>(listing: &'a str, tree: &Path, column: &str) -> &'a str {
    let path = tree.display().to_string();
    let header = listing.lines().find(|line| line.starts_with("VERDICT"));
    let row = listing.lines().find(|line| line.ends_with(&path));
    let (Some(header), Some(row)) = (header, row) else {
        panic!("no row for {path}: {listing}");
    };
    let start = header.find(column).unwrap_or(row.len());
    let end = COLUMNS
        .iter()
        .filter_map(|name| header.find(name))
        .filter(|at| *at > start)
        .min()
        .unwrap_or(row.len());
    row.get(start..end)
        .unwrap_or_else(|| panic!("no {column} for {path}: {listing}"))
        .trim()
}

/// The VERDICT and MERGED cells of `tree`.
#[track_caller]
fn judged<'a>(listing: &'a str, tree: &Path) -> (&'a str, &'a str) {
    (
        cell(listing, tree, "VERDICT"),
        cell(listing, tree, "MERGED"),
    )
}

/// Whether `reason` belongs to no cause that is documented today.
fn is_new(reason: &str) -> bool {
    !reason.is_empty() && !reason.starts_with("ignored-data") && !DOCUMENTED.contains(&reason)
}

/// Whether the listing keeps `tree` for a reason that no other cause has.
#[track_caller]
fn has_own_reason(listing: &str, tree: &Path) -> bool {
    cell(listing, tree, "VERDICT")
        .strip_prefix("keep: ")
        .is_some_and(is_new)
}

/// The confirmation token that a dry run prints.
#[track_caller]
fn token(listing: &str) -> String {
    listing
        .lines()
        .find_map(|line| line.split_once("--remove "))
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no confirmation token: {listing}"))
        .to_owned()
}

// ---- git with one change -----------------------------------------------------

/// Every call reaches real git. The modes:
///
/// * `next`: the event runs before the first `worktree remove`;
/// * `last`: the event runs in the final clean proof of one confirmed tree. The second listing
///   opens that check, and the proof reads the commit of HEAD in the tree, in any spelling of
///   `rev-parse`;
/// * `ancestry`: every `merge-base` fails;
/// * `cherry-<how>`: the event runs before the first `git cherry`, and then its answer is given
///   `whole`, `short` by one line, `long` by one line, `garbled` in one line, or whole from a call
///   that `failed`.
///
/// The event is one git call in the main tree. A call that could force, prune, delete a branch or
/// reach a remote leaves a second mark.
const GIT_SHIM: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($git, $mode, $marker) = @ENV{qw(GCM_GIT GCM_MODE GCM_MARKER)};
my $args = join(' ', @ARGV);
sub mark {
    my ($file) = @_;
    open(my $out, '>>', $file) or die "$file: $!";
    print $out "$args\n";
    close($out);
}
sub event {
    return if -e $marker;
    mark($marker);
    my @call = split(/ /, $ENV{GCM_EVENT});
    return if !@call;
    system($git, '-C', $ENV{GCM_REPO}, @call) == 0 or die 'the event failed';
}
if (grep { /\A(?:--force|-f|-D|-d|--delete|prune|fetch|pull|push)\z/ } @ARGV) {
    mark("$marker.forbidden");
}
if ($mode eq 'next' && $args =~ /\bworktree remove\b/) {
    event();
}
if ($mode eq 'last') {
    my $listed = "$marker.listed";
    mark($listed) if $args =~ /\bworktree list\b/;
    my $count = 0;
    if (open(my $in, '<', $listed)) {
        $count = () = <$in>;
        close($in);
    }
    my $head = qr/rev-parse(?: (?:--verify|--quiet|-q|--end-of-options))* HEAD(?:\^\{commit\})?/;
    event() if $count >= 2 && $args =~ /(?:\A| )-C \Q$ENV{GCM_SUBJECT}\E (?:.* )?$head\z/;
}
if ($mode eq 'ancestry' && grep { $_ eq 'merge-base' } @ARGV) {
    event();
    exit 128;
}
if ($mode =~ /\Acherry-/ && grep { $_ eq 'cherry' } @ARGV) {
    event();
    open(my $pipe, '-|', $git, @ARGV) or die $!;
    my @lines = <$pipe>;
    close($pipe) or die 'the real git cherry failed';
    pop(@lines) if $mode eq 'cherry-short';
    push(@lines, $lines[-1]) if $mode eq 'cherry-long';
    $lines[-1] = "- not-a-commit\n" if $mode eq 'cherry-garbled';
    print @lines;
    exit($mode eq 'cherry-failed' ? 128 : 0);
}
exec($git, @ARGV) or die $!;
"#;

/// Put the shim before git for `command` and return its marker. `event` is a git call, or empty.
fn shim(command: &mut Runner, world: &World, mode: &str, subject: &Path, event: &str) -> PathBuf {
    let bin = world.root.join("git-bin");
    let fake = bin.join("git");
    make_dir(&bin);
    write(&fake, GIT_SHIM);
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|error| panic!("the git shim: {error}"));
    let Some(installed) = ae::doctor::resolve_on_path("git") else {
        panic!("no git on PATH");
    };
    let marker = world.root.join(format!("applied-{mode}"));
    command
        .env("PATH", format!("{}:{}", bin.display(), shadowed_path()))
        .env("GCM_GIT", installed)
        .env("GCM_MODE", mode)
        .env("GCM_MARKER", &marker)
        .env("GCM_REPO", &world.repo)
        .env("GCM_SUBJECT", subject)
        .env("GCM_EVENT", event);
    marker
}

/// Whether the shim saw a call that `ae` must never make.
fn saw_forbidden(marker: &Path) -> bool {
    marker.with_extension("forbidden").exists()
}

// ---- rulings 2, 3 and 5: what counts as merged -------------------------------

/// The open commit of `open` is its last one, and that of `mixed` its first one.
#[test]
fn a_rebased_branch_can_go_and_one_more_commit_keeps_it() {
    let world = World::new("rebased");
    let landed = world.tree("landed", "main");
    commit(&landed, "one.txt", "one");
    commit(&landed, "two.txt", "two");
    let open = world.tree("open", "landed");
    commit(&open, "three.txt", "three");
    let mixed = world.tree("mixed", "main");
    commit(&mixed, "early.txt", "early");
    commit(&mixed, "late.txt", "late");
    let plain = world.tree("plain", "main");
    world.land(&["main..landed", "mixed"]);
    assert_eq!(world.signs("main", "landed"), "2 --");
    assert_eq!(world.signs("main", "open"), "3 --+");
    assert_eq!(world.signs("main", "mixed"), "2 +-");
    assert_eq!(world.signs("main", "plain"), "0");
    for tree in [&landed, &open, &mixed, &plain] {
        age(tree, 3);
    }
    let listing = world.list();
    assert_eq!(judged(&listing, &plain), ("remove", "yes"), "{listing}");
    for tree in [&open, &mixed] {
        assert_eq!(
            judged(&listing, tree),
            ("keep: unmerged", "no"),
            "{listing}"
        );
    }
    assert_eq!(judged(&listing, &landed), ("remove", "patch"), "{listing}");
    world.confirm(&listing);
    assert!(
        !landed.exists() && !plain.exists(),
        "a confirmed tree stayed"
    );
    assert!(
        open.join("three.txt").exists() && mixed.join("early.txt").exists(),
        "an unconfirmed tree went"
    );
}

/// Control, green before the slice too. Every line that git prints for the merge is a match: only
/// the count shows the commit without a line.
#[test]
fn a_merge_commit_and_an_unmatched_empty_commit_keep_the_tree() {
    let world = World::new("merges");
    let side = world.tree("side", "main");
    commit(&side, "side.txt", "side");
    let joined = world.tree("joined", "main");
    commit(&joined, "one.txt", "one");
    git_in(&joined, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    let hollow = world.tree("hollow", "main");
    commit(&hollow, "two.txt", "two");
    git_in(&hollow, &["commit", "-q", "--allow-empty", "-m", "empty"]);
    world.land(&["side", "joined^1", "hollow^1"]);
    assert_eq!(world.signs("main", "joined"), "3 --");
    assert_eq!(world.signs("main", "hollow"), "2 -+");
    for tree in [&joined, &hollow] {
        age(tree, 3);
    }
    let listing = world.list();
    for tree in [&joined, &hollow] {
        assert_eq!(
            judged(&listing, tree),
            ("keep: unmerged", "no"),
            "{listing}"
        );
    }
}

/// git ignores whitespace in a patch id: here the commits match and the files differ.
#[test]
fn no_word_claims_that_a_matched_patch_is_the_same_content() {
    let world = World::new("spaces");
    let spaced = world.tree("spaced", "main");
    commit(&spaced, "set.txt", "x = 1\n");
    commit(&world.repo, "moved.txt", "moved");
    commit(&world.repo, "set.txt", "x   =   1\n");
    assert_eq!(world.signs("main", "spaced"), "1 -");
    age(&spaced, 3);
    let listing = world.list();
    assert_eq!(judged(&listing, &spaced), ("remove", "patch"), "{listing}");
    let removal = world.confirm(&listing);
    let words = format!("{listing}{}{}", removal.1, removal.2).to_lowercase();
    for claim in ["same content", "equal content", "identical content"] {
        assert!(!words.contains(claim), "{claim}: {words}");
    }
}

/// `named` and `loose` stand on the same commit. Only the branch differs.
#[test]
fn a_detached_head_needs_ancestry() {
    let world = World::new("detached");
    let named = world.tree("named", "main");
    commit(&named, "one.txt", "one");
    let loose = world.loose_tree("loose", "named");
    let resting = world.loose_tree("resting", "main");
    world.land(&["named"]);
    assert_eq!(world.signs("main", "named"), "1 -");
    for tree in [&named, &loose, &resting] {
        age(tree, 3);
    }
    let listing = world.list();
    assert_eq!(
        judged(&listing, &loose),
        ("keep: unmerged", "no"),
        "{listing}"
    );
    assert_eq!(judged(&listing, &resting), ("remove", "yes"), "{listing}");
    assert_eq!(judged(&listing, &named), ("remove", "patch"), "{listing}");
}

#[test]
fn only_a_whole_answer_of_git_cherry_is_a_proof() {
    let world = World::new("cherry");
    let subject = world.tree("subject", "main");
    commit(&subject, "one.txt", "one");
    commit(&subject, "two.txt", "two");
    world.land(&["main..subject"]);
    assert_eq!(world.signs("main", "subject"), "2 --");
    age(&subject, 3);
    for (mode, wanted) in [
        ("cherry-whole", ("remove", "patch")),
        ("cherry-failed", ("keep: unmerged", "no")),
        ("cherry-short", ("keep: unmerged", "no")),
        ("cherry-long", ("keep: unmerged", "no")),
        ("cherry-garbled", ("keep: unmerged", "no")),
    ] {
        let mut command = world.command(&world.repo, &[]);
        let marker = shim(&mut command, &world, mode, &subject, "");
        let answer = run(command);
        assert_eq!(answer.0, Some(0), "{mode}: {answer:?}");
        assert_eq!(judged(&answer.1, &subject), wanted, "{mode}: {}", answer.1);
        assert!(marker.exists(), "{mode}: git cherry was not asked");
    }
}

/// `main` moves to a commit that holds the patch while `ae` asks. The listed target lacks it.
#[test]
fn the_probe_asks_about_the_listed_commits_and_not_about_names() {
    let world = World::new("pinned");
    let subject = world.tree("subject", "main");
    commit(&subject, "one.txt", "one");
    age(&subject, 3);
    let later = world.tree("later", "main");
    commit(&later, "moved.txt", "moved");
    git_in(&later, &["cherry-pick", "subject"]);
    assert_eq!(world.signs("main", "subject"), "1 +");
    assert_eq!(world.signs("later", "subject"), "1 -");
    let event = format!("update-ref refs/heads/main {}", world.sha("later"));
    let mut command = world.command(&world.repo, &[]);
    let marker = shim(&mut command, &world, "cherry-whole", &subject, &event);
    let answer = run(command);
    assert_eq!(answer.0, Some(0), "{answer:?}");
    assert_eq!(
        judged(&answer.1, &subject),
        ("keep: unmerged", "no"),
        "{}",
        answer.1
    );
    assert!(marker.exists(), "git cherry was not asked: {}", answer.1);
}

/// Control, green before the slice too. No commit is left to compare, so an empty answer of
/// `git cherry` must not stand in for the ancestry that git could not confirm.
#[test]
fn a_failed_ancestry_query_with_nothing_to_compare_proves_nothing() {
    let world = World::new("no-answer");
    let subject = world.tree("subject", "main");
    age(&subject, 3);
    let mut command = world.command(&world.repo, &[]);
    let marker = shim(&mut command, &world, "ancestry", &subject, "");
    let answer = run(command);
    assert!(marker.exists(), "no ancestry query failed: {answer:?}");
    assert_eq!(answer.0, Some(0), "{answer:?}");
    let (verdict, _) = judged(&answer.1, &subject);
    assert!(verdict.starts_with("keep: "), "{}", answer.1);
}

// ---- ruling 1: the target ----------------------------------------------------

/// The calling tree has a branch with an upstream of its own. The main tree decides anyway.
#[test]
fn the_upstream_is_the_target_from_every_tree_and_gc_never_fetches() {
    let world = World::new("upstream");
    world.publish();
    let picked = world.tree("picked", "main");
    commit(&picked, "one.txt", "one");
    let merged = world.tree("merged", "main");
    commit(&merged, "two.txt", "two");
    let caller = world.tree("caller", "main");
    git_in(&caller, &["push", "-q", "-u", "origin", "caller"]);
    let peer = world.peer();
    world.peer_merges(&peer, "merged");
    git_in(&peer, &["fetch", "-q", text(&world.repo), "picked"]);
    git_in(&peer, &["cherry-pick", "FETCH_HEAD"]);
    let ahead = world.share(&peer);
    assert_eq!(world.signs("origin/main", "picked"), "1 -");
    assert_eq!(world.signs("origin/main", "merged"), "0");
    assert_eq!(world.signs("main", "merged"), "1 +");
    // One more commit reaches the remote, and nobody here fetches it.
    commit(&peer, "later.txt", "later");
    git_in(&peer, &["push", "-q", "origin", "HEAD:main"]);
    for tree in [&picked, &merged] {
        age(tree, 3);
    }
    for cwd in [&caller, &world.repo] {
        let answer = world.gc(cwd, &[]);
        assert_eq!(answer.0, Some(0), "{answer:?}");
        let listing = &answer.1;
        let target = target_line(listing);
        assert!(
            target.contains("origin/main") && target.contains(&ahead[..8]),
            "{listing}"
        );
        assert_eq!(judged(listing, &picked), ("remove", "patch"), "{listing}");
        assert_eq!(judged(listing, &merged), ("remove", "yes"), "{listing}");
    }
    assert_eq!(world.sha("origin/main"), ahead, "gc fetched");
}

/// Neither the remote nor its default branch needs the usual name.
#[test]
fn any_default_branch_of_any_remote_can_be_the_target() {
    let world = World::new("names");
    let subject = world.tree("subject", "main");
    commit(&subject, "one.txt", "one");
    git_all(
        &world.repo,
        &[
            &["checkout", "-q", "-b", "release/next"],
            &["remote", "add", "hub", "."],
            &["update-ref", "refs/remotes/hub/release/next", "subject"],
            &["remote", "set-head", "hub", "release/next"],
            &["branch", "-q", "--set-upstream-to=hub/release/next"],
        ],
    );
    age(&subject, 3);
    let ahead = world.sha("subject");
    let listing = world.list();
    let target = target_line(&listing);
    assert!(
        target.contains("hub/release/next") && target.contains(&ahead[..8]),
        "{listing}"
    );
    assert_eq!(judged(&listing, &subject), ("remove", "yes"), "{listing}");
}

/// Break the one condition `kind` and return the branch that the main tree then has.
fn break_condition(world: &World, kind: &str) -> &'static str {
    let calls: &[&[&str]] = match kind {
        "topic" => &[
            &["push", "-q", "origin", "origin/main:refs/heads/topic"],
            &["checkout", "-q", "-b", "topic"],
            &["branch", "-q", "--set-upstream-to=origin/topic"],
        ],
        "local-commit" => &[&["commit", "-q", "--allow-empty", "-m", "local"]],
        "no-default" => &[&["remote", "set-head", "origin", "-d"]],
        "other-default" => &[
            &["update-ref", "refs/remotes/origin/other", "origin/main"],
            &["remote", "set-head", "origin", "other"],
        ],
        "plain-default" => &[
            &["remote", "set-head", "origin", "-d"],
            &["update-ref", "refs/remotes/origin/HEAD", "origin/main"],
        ],
        "no-upstream" => &[&["branch", "-q", "--unset-upstream"]],
        "local-upstream" => &[
            &["branch", "-q", "--no-track", "ahead", "origin/main"],
            &["branch", "-q", "--set-upstream-to=ahead"],
        ],
        "lost-upstream" => &[&["update-ref", "-d", "refs/remotes/origin/main"]],
        other => panic!("unknown kind {other}"),
    };
    git_all(&world.repo, calls);
    if kind == "topic" { "topic" } else { "main" }
}

/// Control, green before the slice too. The upstream holds the work of `subject` in every row, so
/// a target that is promoted without the condition would show it as merged.
#[test]
fn the_local_branch_stays_the_target_when_one_condition_fails() {
    for kind in [
        "topic",
        "local-commit",
        "no-default",
        "other-default",
        "plain-default",
        "no-upstream",
        "local-upstream",
        "lost-upstream",
    ] {
        let world = World::new(kind);
        world.publish();
        let subject = world.tree("subject", "main");
        commit(&subject, "one.txt", "one");
        let peer = world.peer();
        world.peer_merges(&peer, "subject");
        let ahead = world.share(&peer);
        let branch = break_condition(&world, kind);
        let local = world.sha(branch);
        assert_ne!(local, ahead, "{kind}");
        assert_eq!(world.signs(&ahead, "subject"), "0", "{kind}");
        age(&subject, 3);
        let listing = world.list();
        let wanted = format!("target {branch} @ {}", &local[..8]);
        assert!(target_line(&listing).contains(&wanted), "{kind}: {listing}");
        assert_eq!(
            judged(&listing, &subject),
            ("keep: unmerged", "no"),
            "{kind}: {listing}"
        );
    }
}

/// Control, green before the slice too.
#[test]
fn without_a_remote_the_local_branch_is_the_target() {
    let world = World::new("no-remote");
    let subject = world.tree("subject", "main");
    age(&subject, 3);
    let listing = world.list();
    let wanted = format!("target main @ {}", &world.sha("main")[..8]);
    assert!(target_line(&listing).contains(&wanted), "{listing}");
    assert_eq!(judged(&listing, &subject), ("remove", "yes"), "{listing}");
}

// ---- ruling 4: an operation in progress --------------------------------------

/// Each operation with the marker that it leaves in the git dir of its tree.
const OPERATIONS: [(&str, &str); 6] = [
    ("am", "rebase-apply"),
    ("bisect", "BISECT_LOG"),
    ("merge", "MERGE_HEAD"),
    ("pick", "CHERRY_PICK_HEAD"),
    ("rebase", "rebase-merge"),
    ("revert", "REVERT_HEAD"),
];

/// Stop `operation` in `tree` with nothing to commit. The last commit of `main` reverts the one
/// before it, so a second revert, a pick of `main~2` and a second deletion change nothing.
fn stop_in(world: &World, tree: &Path, operation: &str) {
    match operation {
        "am" => {
            let patch = world.root.join("stop.patch");
            let body = git_in(&world.repo, &["format-patch", "-1", "--stdout", "main"]);
            write(&patch, &body);
            stops(tree, &format!("am {}", patch.display()));
        }
        "bisect" => {
            git_in(tree, &["bisect", "start"]);
        }
        "merge" => merge_without_commit(world, tree, "main~1"),
        "pick" => stops(tree, "cherry-pick main~2"),
        "rebase" => stop_in_rebase(tree),
        "revert" => {
            git_in(tree, &["revert", "--no-commit", "main~1"]);
        }
        other => panic!("unknown operation {other}"),
    }
}

/// Merge a new child of `parent` into `tree`, keep the tree's own content and do not commit.
fn merge_without_commit(world: &World, tree: &Path, parent: &str) {
    let content = format!("{parent}:");
    let side = git_in(
        &world.repo,
        &["commit-tree", "-p", parent, "-m", "side", &content],
    );
    git_in(
        tree,
        &["merge", "-q", "--no-ff", "--no-commit", "-s", "ours", &side],
    );
}

#[test]
fn an_operation_in_progress_keeps_a_tree_that_could_go() {
    let world = World::new("stopped");
    commit(&world.repo, "one.txt", "one");
    commit(&world.repo, "two.txt", "two");
    git_in(&world.repo, &["revert", "--no-edit", "HEAD"]);
    for (name, _) in OPERATIONS {
        age(&world.tree(name, "main"), 3);
    }
    let before = world.list();
    for (name, marker) in OPERATIONS {
        let tree = world.root.join(name);
        assert_eq!(
            judged(&before, &tree),
            ("remove", "yes"),
            "{name}: {before}"
        );
        stop_in(&world, &tree, name);
        assert!(
            holds(&tree, marker),
            "{name} left no {marker} on a clean tree"
        );
        let ahead = git_in(&tree, &["rev-list", "--count", "main..HEAD"]);
        assert_eq!(ahead, "0", "{name} moved HEAD off main");
        age(&tree, 3);
    }
    let listing = world.list();
    let wrong: Vec<&str> = OPERATIONS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !has_own_reason(&listing, &world.root.join(name)))
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}: {listing}");
}

/// Only the operation changes between the three listings.
#[test]
fn an_operation_in_progress_keeps_a_patch_equal_tree_until_it_ends() {
    let world = World::new("busy-patch");
    let subject = world.tree("subject", "main");
    commit(&subject, "one.txt", "one");
    world.land(&["subject"]);
    age(&subject, 3);
    let before = world.list();
    assert_eq!(judged(&before, &subject), ("remove", "patch"), "{before}");
    git_in(&subject, &["bisect", "start"]);
    assert!(holds(&subject, "BISECT_LOG"));
    age(&subject, 3);
    let during = world.list();
    assert!(has_own_reason(&during, &subject), "{during}");
    git_in(&subject, &["bisect", "reset"]);
    age(&subject, 3);
    let after = world.list();
    assert_eq!(judged(&after, &subject), ("remove", "patch"), "{after}");
}

/// Control, green before the slice too. The main tree's git dir is the common dir of every tree.
#[test]
fn an_operation_in_another_tree_does_not_keep_this_one() {
    let world = World::new("elsewhere");
    let quiet = world.tree("quiet", "main");
    let busy = world.tree("busy", "main");
    age(&quiet, 3);
    git_in(&busy, &["bisect", "start"]);
    git_in(&world.repo, &["bisect", "start"]);
    merge_without_commit(&world, &world.repo, "main");
    assert!(holds(&busy, "BISECT_LOG"));
    assert!(holds(&world.repo, "BISECT_LOG") && holds(&world.repo, "MERGE_HEAD"));
    let listing = world.list();
    assert_eq!(judged(&listing, &quiet), ("remove", "yes"), "{listing}");
}

// ---- ruling 7: what does not change ------------------------------------------

#[test]
fn every_other_veto_still_keeps_a_patch_equal_tree() {
    let world = World::new("vetoes");
    // A clean filter that hides changed bytes from every diff of git.
    let filter = ["config", "filter.hide.clean", "printf constant"];
    git_in(&world.repo, &filter);
    write(&world.repo.join(".gitattributes"), "*.raw filter=hide\n");
    git_in(&world.repo, &["add", ".gitattributes"]);
    commit(&world.repo, "b.raw", "constant");
    let free = world.tree("free", "main");
    commit(&free, "one.txt", "one");
    let vetoes = [
        ("caller", "keep: current dir"),
        ("dirty", "keep: dirty"),
        ("filtered", "keep: dirty (bytes)"),
        ("ignored", "keep: ignored-data .local/"),
        ("owned", "keep: owner"),
        ("recent", "keep: recent"),
    ];
    for (name, _) in vetoes {
        age(&world.tree(name, "free"), 3);
    }
    age(&free, 3);
    world.land(&["free"]);
    assert_eq!(world.signs("main", "free"), "1 -");
    let at = |name: &str| world.root.join(name);
    write(&at("dirty/a.txt"), "an edit");
    write(&at("filtered/b.raw"), "bytes that the filter hides");
    make_dir(&at("ignored/.local"));
    write(&at("ignored/.local/evidence"), "evidence");
    world.owner(&at("owned"));
    age(&at("recent"), 0);
    let (code, listing, stderr) = world.gc(&at("caller"), &[]);
    assert_eq!(code, Some(0), "{listing}{stderr}");
    let seen = vetoes.map(|(name, _)| judged(&listing, &at(name)));
    let wanted = vetoes.map(|(_, verdict)| (verdict, "patch"));
    assert_eq!(seen, wanted, "{listing}");
    assert_eq!(judged(&listing, &free), ("remove", "patch"), "{listing}");
    let branches = world.branches();
    let removal = world.gc(&at("caller"), &["--remove", &token(&listing)]);
    assert_eq!(removal.0, Some(0), "{removal:?}");
    assert_eq!(world.branches(), branches, "{removal:?}");
    assert!(!free.exists(), "{removal:?}");
    for (name, _) in vetoes {
        assert!(at(name).join("a.txt").exists(), "{name} went: {removal:?}");
    }
}

// ---- ruling 6: what a token binds --------------------------------------------

/// `subject` can go before and after each change, so only the changed target can refuse it.
#[test]
fn a_token_ends_with_the_target_that_it_was_made_for() {
    for change in ["fetched", "demoted", "switched"] {
        let world = World::new(&format!("token-{change}"));
        world.publish();
        let subject = world.tree("subject", "main");
        age(&subject, 3);
        let listing = world.list();
        match change {
            "fetched" => {
                let peer = world.peer();
                commit(&peer, "upstream.txt", "upstream");
                world.share(&peer);
            }
            "demoted" => {
                git_in(&world.repo, &["remote", "set-head", "origin", "-d"]);
            }
            _ => {
                let other = ["checkout", "-q", "-b", "other", "--track", "origin/main"];
                git_in(&world.repo, &other);
            }
        }
        world.refuses(&listing, &subject, change);
        world.confirm(&world.list());
        assert!(!subject.exists(), "{change}: a fresh token removed nothing");
    }
}

/// A graft makes the branch a parent of the target. No commit id and no ref changes, only the
/// kind of proof: `patch` becomes `yes`.
#[test]
fn a_token_ends_with_the_kind_of_proof_that_it_was_made_for() {
    let world = World::new("token-proof");
    let subject = world.tree("subject", "main");
    commit(&subject, "one.txt", "one");
    world.land(&["subject"]);
    age(&subject, 3);
    let target = world.sha("main");
    let listing = world.list();
    assert_eq!(judged(&listing, &subject), ("remove", "patch"), "{listing}");
    git_in(
        &world.repo,
        &["replace", "--graft", "main", "main^", "subject"],
    );
    assert_eq!(world.sha("main"), target);
    assert_eq!(world.signs("main", "subject"), "0");
    let grafted = world.list();
    assert_eq!(judged(&grafted, &subject), ("remove", "yes"), "{grafted}");
    world.refuses(&listing, &subject, "another kind of proof");
    world.confirm(&grafted);
    assert!(!subject.exists(), "a fresh token removed nothing");
}

#[test]
fn an_upstream_that_moves_during_the_removal_saves_the_next_tree() {
    let world = World::new("token-next");
    world.publish();
    let first = world.tree("a-first", "main");
    let second = world.tree("b-second", "main");
    for tree in [&first, &second] {
        age(tree, 3);
    }
    let listing = world.list();
    let branches = world.branches();
    let later = git_in(
        &world.repo,
        &["commit-tree", "-p", "main", "-m", "later", "main:"],
    );
    let event = format!("update-ref refs/remotes/origin/main {later}");
    let mut command = world.command(&world.repo, &["--remove", &token(&listing)]);
    let marker = shim(&mut command, &world, "next", &second, &event);
    let answer = run(command);
    assert!(marker.exists(), "no removal started: {answer:?}");
    assert!(!first.exists(), "{answer:?}");
    assert!(second.join("a.txt").exists(), "{answer:?}");
    assert_eq!(answer.0, Some(1), "{answer:?}");
    assert_eq!(world.branches(), branches, "{answer:?}");
    assert!(!saw_forbidden(&marker), "{answer:?}");
    let after = world.list();
    let (verdict, _) = judged(&after, &second);
    assert_eq!(verdict, "remove", "another veto saved the tree");
}

/// The change comes after the fresh verdict of the tree and before the last read.
#[test]
fn the_last_read_before_a_removal_sees_a_changed_target() {
    for change in ["upstream", "default", "local"] {
        let world = World::new(&format!("last-{change}"));
        world.publish();
        git_all(
            &world.repo,
            &[
                &["update-ref", "refs/remotes/origin/other", "main"],
                &["branch", "-q", "other", "main"],
                &["branch", "-q", "--set-upstream-to=origin/main", "other"],
            ],
        );
        let subject = world.tree("subject", "main");
        age(&subject, 3);
        let listing = world.list();
        let later = git_in(
            &world.repo,
            &["commit-tree", "-p", "main", "-m", "later", "main:"],
        );
        let event = match change {
            "upstream" => format!("update-ref refs/remotes/origin/main {later}"),
            "default" => "remote set-head origin other".to_owned(),
            _ => "symbolic-ref HEAD refs/heads/other".to_owned(),
        };
        let mut command = world.command(&world.repo, &["--remove", &token(&listing)]);
        let marker = shim(&mut command, &world, "last", &subject, &event);
        let answer = run(command);
        assert!(marker.exists(), "{change}: no final proof: {answer:?}");
        assert!(subject.join("a.txt").exists(), "{change}: {answer:?}");
        assert_eq!(answer.0, Some(1), "{change}: {answer:?}");
        assert!(!saw_forbidden(&marker), "{change}: {answer:?}");
        let after = world.list();
        let (verdict, _) = judged(&after, &subject);
        assert_eq!(verdict, "remove", "{change}: another veto saved the tree");
    }
}

/// The graft comes after the fresh verdict of the tree. Every ref and every commit id is still the
/// listed one, so only another look at the kind of proof can stop the removal.
#[test]
fn the_last_read_before_a_removal_sees_another_kind_of_proof() {
    let world = World::new("last-proof");
    let subject = world.tree("subject", "main");
    commit(&subject, "one.txt", "one");
    world.land(&["subject"]);
    age(&subject, 3);
    let listing = world.list();
    assert_eq!(judged(&listing, &subject), ("remove", "patch"), "{listing}");
    let branches = world.branches();
    let mut command = world.command(&world.repo, &["--remove", &token(&listing)]);
    let event = "replace --graft main main^ subject";
    let marker = shim(&mut command, &world, "last", &subject, event);
    let answer = run(command);
    assert!(marker.exists(), "no final proof: {answer:?}");
    assert!(subject.join("one.txt").exists(), "{answer:?}");
    assert_eq!(answer.0, Some(1), "{answer:?}");
    assert_eq!(world.branches(), branches, "{answer:?}");
    assert!(!saw_forbidden(&marker), "{answer:?}");
    let grafted = world.list();
    assert_eq!(judged(&grafted, &subject), ("remove", "yes"), "{grafted}");
    world.confirm(&grafted);
    assert!(!subject.exists(), "a fresh token removed nothing");
}

// ---- the retire guard uses the same classifier -------------------------------

const SESSION: &str = "gcmsession";
const SESSION_ID: &str = "27500000-aaaa-bbbb-cccc-000000000003";

/// A live session whose lead can retire the one spawned seat, `worker`.
struct Team {
    world: World,
    rig: Rig,
    lead: String,
}

impl Team {
    fn new(tag: &str) -> Self {
        let rig = Rig::new(tag);
        let world = World::under(&rig.scratch);
        let [lead, _] = rig.create(SESSION, SESSION_ID);
        let team = Self { world, rig, lead };
        let mut rows = String::new();
        for line in read(&team.meta()).lines() {
            let _ = match line.split_once('=') {
                Some((key @ ("work_dir" | "origin"), _)) => {
                    writeln!(rows, "{key}={}", team.world.repo.display())
                }
                _ => writeln!(rows, "{line}"),
            };
        }
        write(&team.meta(), &rows);
        team
    }

    fn meta(&self) -> PathBuf {
        self.rig.dir(SESSION).join("meta")
    }

    /// Seat `worker` with `tree` as its work dir, in the shape that a spawn records.
    fn seat(&self, tree: &Path) {
        let window = format!("{SESSION}:");
        let made = self.rig.tmux(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &window,
            "-n",
            "worker",
            "-c",
            text(&self.world.repo),
            "exec sleep 120",
        ]);
        let pane = made.trim();
        for (option, value) in [("@ae_slot", "spawned.0"), ("@ae_agent", "worker")] {
            self.rig
                .tmux(&["set-option", "-p", "-t", pane, option, value]);
        }
        let rows = format!(
            "{}seat.spawned.0=worker\nprofile.spawned.0=fake\nagent_bin.spawned.0=claude\nharness_session.spawned.0=pending\nlaunch_id.spawned.0=gcm-0\npane.spawned.0={pane}\nwork_dir.spawned.0={}\n",
            read(&self.meta()),
            tree.display()
        );
        write(&self.meta(), &rows);
    }

    fn seated(&self) -> bool {
        read(&self.meta()).contains("seat.spawned.0=worker")
    }

    fn retire(&self, words: &[&str]) -> Answer {
        self.rig.helper(SESSION, "retire", words, Some(&self.lead))
    }

    /// `retire worker` must refuse because of `tree` and keep the seat. Returns what the refusal
    /// says about the tree: its branch and then every reason.
    #[track_caller]
    fn refusal(&self, tree: &Path) -> String {
        let answer = self.retire(&["worker"]);
        assert_eq!(answer.0, Some(1), "{answer:?}");
        assert!(self.seated(), "{answer:?}");
        let opening = format!("still owns worktree {} (", tree.display());
        let Some((_, rest)) = answer.2.split_once(&opening) else {
            panic!("the refusal does not name the tree: {answer:?}");
        };
        let words = rest.split(';').next().unwrap_or_default();
        words.strip_suffix(')').unwrap_or(words).to_owned()
    }
}

#[test]
fn a_worker_whose_rebased_branch_is_integrated_retires_without_the_override() {
    let team = Team::new("gcm-rebased");
    let tree = team.world.tree("work", "main");
    commit(&tree, "one.txt", "one");
    commit(&tree, "two.txt", "two");
    team.world.land(&["main..work"]);
    assert_eq!(team.world.signs("main", "work"), "2 --");
    let branches = team.world.branches();
    team.seat(&tree);
    let answer = team.retire(&["worker"]);
    assert_eq!(answer.0, Some(0), "{answer:?}");
    assert!(!team.seated(), "{answer:?}");
    assert!(tree.join("two.txt").exists(), "retire removed the tree");
    assert_eq!(team.world.branches(), branches, "{answer:?}");
    assert!(
        answer.2.contains("note:") && answer.2.contains(text(&tree)),
        "{answer:?}"
    );
}

/// The worker's commit is in the upstream as it is, and the local `main` is behind.
#[test]
fn a_worker_whose_commit_only_the_upstream_holds_retires_without_the_override() {
    let team = Team::new("gcm-upstream");
    team.world.publish();
    let tree = team.world.tree("work", "main");
    commit(&tree, "one.txt", "one");
    let peer = team.world.peer();
    team.world.peer_merges(&peer, "work");
    team.world.share(&peer);
    assert_eq!(team.world.signs("origin/main", "work"), "0");
    assert_eq!(team.world.signs("main", "work"), "1 +");
    team.seat(&tree);
    let answer = team.retire(&["worker"]);
    assert_eq!(answer.0, Some(0), "{answer:?}");
    assert!(!team.seated(), "{answer:?}");
    assert!(tree.join("one.txt").exists(), "retire removed the tree");
}

/// Control, green before the slice too.
#[test]
fn a_detached_match_and_an_unmatched_commit_still_refuse_the_retire() {
    let team = Team::new("gcm-open");
    let tree = team.world.tree("work", "main");
    commit(&tree, "one.txt", "one");
    team.world.land(&["work"]);
    assert_eq!(team.world.signs("main", "work"), "1 -");
    team.seat(&tree);
    git_in(&tree, &["checkout", "-q", "--detach"]);
    let detached = team.refusal(&tree);
    assert!(detached.contains("unmerged"), "{detached}");
    git_in(&tree, &["checkout", "-q", "work"]);
    commit(&tree, "two.txt", "two");
    assert_eq!(team.world.signs("main", "work"), "2 -+");
    let unmatched = team.refusal(&tree);
    assert!(unmatched.contains("unmerged"), "{unmatched}");
    // The open commit now stands between two matched ones.
    commit(&tree, "three.txt", "three");
    git_in(&team.world.repo, &["cherry-pick", "work"]);
    assert_eq!(team.world.signs("main", "work"), "3 -+-");
    let between = team.refusal(&tree);
    assert!(between.contains("unmerged"), "{between}");
}

/// The branch is not an ancestor, and git cannot answer the second question.
#[test]
fn a_failed_probe_leaves_the_retire_refused() {
    let team = Team::new("gcm-probe");
    let tree = team.world.tree("work", "main");
    commit(&tree, "one.txt", "one");
    team.world.land(&["work"]);
    team.seat(&tree);
    let address = format!("@{SESSION}");
    let mut command = team.rig.command(Some(&team.lead));
    command.args([address.as_str(), "retire", "worker"]);
    let marker = shim(&mut command, &team.world, "cherry-failed", &tree, "");
    let answer = run(command);
    assert_eq!(answer.0, Some(1), "{answer:?}");
    assert!(
        answer.2.contains("still owns worktree") && answer.2.contains("unmerged"),
        "{answer:?}"
    );
    assert!(team.seated(), "{answer:?}");
    assert!(marker.exists(), "git cherry was not asked: {answer:?}");
}

/// HEAD is the clean tip of the target, so only the operation shows that work is open.
#[test]
fn a_stopped_rebase_refuses_the_retire_until_the_lead_takes_the_tree_over() {
    let team = Team::new("gcm-stopped");
    let tree = team.world.tree("work", "main");
    commit(&tree, "one.txt", "one");
    commit(&team.world.repo, "moved.txt", "moved");
    stop_in_rebase(&tree);
    assert!(holds(&tree, "rebase-merge"));
    assert_eq!(
        git_in(&tree, &["rev-parse", "HEAD"]),
        team.world.sha("main")
    );
    assert_eq!(team.world.signs("main", "work"), "1 +");
    team.seat(&tree);
    let refusal = team.refusal(&tree);
    assert!(refusal.split(", ").skip(1).any(is_new), "{refusal}");
    let answer = team.retire(&["worker", "--keep-worktree"]);
    assert_eq!(answer.0, Some(0), "{answer:?}");
    assert!(!team.seated(), "{answer:?}");
    let journal = read(&team.rig.dir(SESSION).join("events.jsonl"));
    assert!(
        journal
            .lines()
            .any(|line| line.contains("\"kept_worktree\":") && line.contains(text(&tree))),
        "{journal}"
    );
    assert!(holds(&tree, "rebase-merge"), "retire touched the rebase");
}
