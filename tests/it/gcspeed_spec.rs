//! Frozen acceptance of the slice gcspeed: `ae worktree gc` judges several trees at the same time
//! and hashes the files of a tree with one `git hash-object`. What it prints, what it removes and
//! every reason that it gives stay the same.
//!
//! ORACLE: the rulings of 28 December 2026 for this slice and the rules of `ae worktree gc` in
//! `docs/reference/commands.md`, never the output of a release. Real git makes every repository in
//! a private scratch root. A cell first proves its fixture, and only then asks `ae`.
//!
//! [`GIT_SHIM`] is the one external fixture. Every call reaches real git. The shim writes down
//! when a call starts and ends, and one mode holds calls, damages one answer or changes one file.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and read real repositories in process-owned scratch roots"
)]

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::cli::{OwnedScratch, Runner, ae, bounded, git_in, shadowed_path};
use super::renametell_routing_spec::Rig;

/// Exit code, stdout, stderr.
type Answer = (Option<i32>, String, String);

/// The ruling: never more trees at once than this, and never more than the machine has cores.
const WIDEST: usize = 6;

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

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
}

/// Commit everything that the work tree `at` holds.
fn commit_all(at: &Path, message: &str) {
    git_in(at, &["add", "-A"]);
    git_in(at, &["commit", "-q", "-m", message]);
}

/// The git dir of the tree itself.
fn own_dir(tree: &Path) -> PathBuf {
    PathBuf::from(git_in(tree, &["rev-parse", "--absolute-git-dir"]))
}

/// Let every entry in the tree's own HEAD reflog be `days` days old.
fn age(tree: &Path, days: u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let epoch = now.saturating_sub(days * 86_400 + 60);
    let log = own_dir(tree).join("logs/HEAD");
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

/// Directories that nobody can search. They open again when this value goes, also on a panic, so
/// that the scratch root can go too.
#[derive(Default)]
struct Closed(Vec<PathBuf>);

impl Closed {
    fn close(&mut self, dir: PathBuf) {
        set_mode(&dir, 0o000);
        self.0.push(dir);
    }
}

impl Drop for Closed {
    fn drop(&mut self) {
        for dir in &self.0 {
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));
        }
    }
}

// ---- one repository ----------------------------------------------------------

/// A repository on `main`, and the linked trees that a cell puts beside it.
///
/// Its first commit is empty. The second one tracks `.gitattributes`, `.gitignore`, `a.txt` and
/// `b.txt`. A clean filter turns `a.txt` into `constant`, so git's own diff never sees another
/// content of that file.
struct World {
    root: PathBuf,
    repo: PathBuf,
    _owned: Option<OwnedScratch>,
}

impl World {
    /// A repository with an empty state root of its own.
    fn new(tag: &str) -> Self {
        let scratch = OwnedScratch::root("gcs", tag);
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
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "empty"]);
        git_in(&repo, &["config", "filter.hide.clean", "printf constant"]);
        write(&repo.join(".gitattributes"), "a.txt filter=hide\n");
        write(&repo.join(".gitignore"), "target/\n.local/\n");
        write(&repo.join("a.txt"), "constant");
        write(&repo.join("b.txt"), "plain");
        commit_all(&repo, "base");
        Self {
            root,
            repo,
            _owned: None,
        }
    }

    /// A linked tree on the new branch `name`, which starts at `from` and is three days old.
    fn tree(&self, name: &str, from: &str) -> PathBuf {
        let tree = self.root.join(name);
        git_in(
            &self.repo,
            &["worktree", "add", "-q", "-b", name, text(&tree), from],
        );
        age(&tree, 3);
        tree
    }

    fn sha(&self, name: &str) -> String {
        git_in(&self.repo, &["rev-parse", name])
    }

    /// Every local branch with its commit.
    fn branches(&self) -> String {
        let format = "--format=%(refname) %(objectname)";
        git_in(&self.repo, &["for-each-ref", format, "refs/heads"])
    }

    /// A stopped session `desk` whose spawned seat `worker` records `tree` as its work dir.
    fn owner(&self, tree: &Path) {
        let dir = self.root.join("state/sessions/desk");
        make_dir(&dir);
        let rows = format!(
            "schema=2\nsession=desk\nsession_id=27500000-1111-2222-3333-444455558888\nmode=local\nwork_dir={repo}\norigin={repo}\nseat.main=lead\nprofile.main=fake\nagent_bin.main=claude\nseat.spawned.0=worker\nprofile.spawned.0=fake\nagent_bin.spawned.0=claude\nwork_dir.spawned.0={}\n",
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

    /// Run `ae worktree gc <args>` from `cwd`. In stdout, `@` stands for the scratch root.
    fn gc(&self, cwd: &Path, args: &[&str]) -> Answer {
        self.shorten(run(self.command(cwd, args)))
    }

    fn shorten(&self, answer: Answer) -> Answer {
        let (code, stdout, stderr) = answer;
        (code, stdout.replace(text(&self.root), "@"), stderr)
    }

    /// The dry run from the main tree. It must succeed and say nothing on stderr.
    #[track_caller]
    fn list(&self) -> String {
        let answer = self.gc(&self.repo, &[]);
        assert_eq!((answer.0, answer.2.as_str()), (Some(0), ""), "{answer:?}");
        answer.1
    }

    /// Run `ae worktree gc <args>` from the main tree with [`GIT_SHIM`] before git.
    fn watch(&self, args: &[&str], mode: &str, subject: &Path, count: usize) -> Watched {
        let bin = self.root.join("git-bin");
        let seen = self.root.join("seen");
        let _ = fs::remove_dir_all(&seen);
        make_dir(&bin);
        make_dir(&seen.join("started"));
        let fake = bin.join("git");
        write(&fake, GIT_SHIM);
        set_mode(&fake, 0o755);
        let Some(installed) = ae::doctor::resolve_on_path("git") else {
            panic!("no git on PATH");
        };
        let mut command = self.command(&self.repo, args);
        command
            .env("PATH", format!("{}:{}", bin.display(), shadowed_path()))
            .env("GCS_GIT", installed)
            .env("GCS_SEEN", &seen)
            .env("GCS_MODE", mode)
            .env("GCS_REPO", &self.repo)
            .env("GCS_SUBJECT", subject)
            .env("GCS_COUNT", count.to_string());
        let answer = self.shorten(run(command));
        let log = calls(&seen);
        Watched { answer, seen, log }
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

/// The VERDICT and STATE cells of the tree `name`. No cell is empty and none holds two spaces.
#[track_caller]
fn judged<'a>(listing: &'a str, name: &str) -> (&'a str, &'a str) {
    let path = format!("  @/{name}");
    let Some(row) = listing.lines().find(|line| line.ends_with(&path)) else {
        panic!("no row for {name}: {listing}");
    };
    let cells: Vec<&str> = row
        .split("  ")
        .map(str::trim)
        .filter(|cell| !cell.is_empty())
        .collect();
    let [verdict, _, _, state, _, _, _] = cells.as_slice() else {
        panic!("not seven cells: {row}");
    };
    (*verdict, *state)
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

/// The token of the documented payload: `FNV-1a` with 64 bits over a tag and every field with its
/// length in front.
fn expected_token(fields: &[&str]) -> String {
    let mut payload = String::from("ae-worktree-gc-v2");
    for field in fields {
        let _ = write!(payload, "{}:{field}", field.len());
    }
    let hash = payload
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    format!("{hash:016x}")
}

// ---- git with a witness ------------------------------------------------------

/// Every call reaches real git, and `calls` gets one row when it starts and one when it ends. There
/// `hash-list` is a `hash-object` that reads its paths from stdin. The modes, where the subject is
/// one linked tree:
///
/// * `watch`: nothing else;
/// * `pair`: the first call of every tree waits until `count` trees have started, at most 20 s.
///   After that every call of the subject takes longer;
/// * `proof`: the same for the first hash call of every tree;
/// * `crowd`: as `pair`, at most 3 s and without a slow tree;
/// * `short`, `long`, `other`, `turned`, `empty`, `failed`: from listing number `count` on, every
///   hash call of the subject misses its last line, repeats it, has another hash there, has its
///   lines in reverse, says nothing, or is whole and fails;
/// * `list-short`, `list-long`, `list-failed`, `list-refused`: only `hash-list` has the fault, and
///   the calls with arguments stay healthy. `refused` fails before it reads a path;
/// * `change`: the first `worktree remove` first writes other bytes to `a.txt` of the subject.
const GIT_SHIM: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Fcntl;
$| = 1;
my ($git, $seen, $mode, $repo, $subject, $count) =
    @ENV{qw(GCS_GIT GCS_SEEN GCS_MODE GCS_REPO GCS_SUBJECT GCS_COUNT)};
my @words = @ARGV;
my $at = '';
while (@words && $words[0] =~ /\A-/) {
    my $option = shift(@words);
    my $value = $option =~ /\A-[cC]\z/ ? shift(@words) : '';
    $at = $value if $option eq '-C';
}
my $verb = shift(@words) // '';
$verb .= '-' . shift(@words) if $verb eq 'worktree';
$verb = 'hash-list' if $verb eq 'hash-object' && grep { $_ eq '--stdin-paths' } @words;
$at = $words[-1] if $verb eq 'worktree-remove';
my $tree = $at eq '' || $at eq $repo ? '-' : (split(m{/}, $at))[-1];
sub add {
    my ($file, $row) = @_;
    sysopen(my $out, "$seen/$file", O_WRONLY | O_APPEND | O_CREAT) or die "$file: $!";
    syswrite($out, "$row\n");
    close($out);
}
sub leave {
    my ($code) = @_;
    add('calls', "end $$ $tree $verb");
    exit($code);
}
sub started {
    opendir(my $room, "$seen/started") or die "started: $!";
    return scalar(grep { !/\A\./ } readdir($room));
}
sub hold {
    my ($polls) = @_;
    return if -e "$seen/started/$tree";
    add("started/$tree", $$);
    for (1 .. $polls) {
        return if -e "$seen/gate";
        last if started() >= $count;
        select(undef, undef, undef, 0.02);
    }
    my $arrived = started();
    sysopen(my $gate, "$seen/gate", O_WRONLY | O_CREAT | O_EXCL) or return;
    syswrite($gate, $arrived);
}
sub listings {
    open(my $log, '<', "$seen/calls") or die "calls: $!";
    return scalar(grep { /\Astart .* worktree-list$/ } <$log>);
}
add('calls', "start $$ $tree $verb");
my %polls = (pair => 1000, proof => 1000, crowd => 150);
if ($polls{$mode} && $tree ne '-') {
    hold($polls{$mode}) if $mode ne 'proof' || $verb =~ /\Ahash-/;
    select(undef, undef, undef, 0.2) if $mode ne 'crowd' && $at eq $subject;
}
my ($only, $fault) = $mode =~ /\A(list-)?(short|long|other|turned|empty|failed|refused)\z/;
my $hit = $verb eq 'hash-list' || $verb eq 'hash-object' && !$only;
if ($fault && $hit && $at eq $subject && listings() >= $count) {
    my @lines;
    if ($fault ne 'refused') {
        open(my $pipe, '-|', $git, @ARGV) or die "git: $!";
        @lines = <$pipe>;
        close($pipe) or die 'the real hash-object failed';
    }
    add('applied', $verb);
    pop(@lines) if $fault eq 'short';
    push(@lines, $lines[-1]) if $fault eq 'long';
    $lines[-1] = 'e69de29bb2d1d6434b8b29ae775ad8c2e48c5391' . "\n" if $fault eq 'other';
    @lines = reverse(@lines) if $fault eq 'turned';
    @lines = () if $fault eq 'empty';
    print @lines;
    leave(0) if $fault !~ /\A(?:failed|refused)\z/;
    print STDERR "fatal: stopped by the fixture\n";
    leave(128);
}
if ($mode eq 'change' && $verb eq 'worktree-remove' && !-e "$seen/applied") {
    open(my $file, '>', "$subject/a.txt") or die "a.txt: $!";
    print $file 'late bytes';
    close($file);
    add('applied', $mode);
}
leave(system($git, @ARGV) >> 8);
"#;

/// One row of the shim's log.
#[derive(Debug)]
struct Call {
    starts: bool,
    id: String,
    /// The linked tree that the call is about, or `-` for the main tree.
    tree: String,
    verb: String,
}

/// A run with the shim: what `ae` answered and which git calls it made.
struct Watched {
    answer: Answer,
    seen: PathBuf,
    log: Vec<Call>,
}

impl Watched {
    /// How many trees had started when the shim stopped holding them.
    fn arrived(&self) -> usize {
        let gate = read(&self.seen.join("gate"));
        gate.parse()
            .unwrap_or_else(|error| panic!("the gate says {gate:?}: {error}"))
    }

    /// Whether the shim really did what its mode says.
    fn applied(&self) -> bool {
        self.seen.join("applied").exists()
    }
}

fn calls(seen: &Path) -> Vec<Call> {
    let log = read(&seen.join("calls"));
    let row = |line: &str| {
        let words: Vec<&str> = line.split(' ').collect();
        let [what, id, tree, verb] = words.as_slice() else {
            panic!("a damaged row in the log of the shim: {line}");
        };
        Call {
            starts: *what == "start",
            id: (*id).to_owned(),
            tree: (*tree).to_owned(),
            verb: (*verb).to_owned(),
        }
    };
    log.lines().map(row).collect()
}

/// How many calls of `verb` started for `tree`.
fn count(log: &[Call], tree: &str, verb: &str) -> usize {
    log.iter()
        .filter(|call| call.starts && call.tree == tree && call.verb == verb)
        .count()
}

/// How many hash calls started for `tree`: with the paths on stdin, and with the paths as
/// arguments.
fn hash_calls(log: &[Call], tree: &str) -> [usize; 2] {
    ["hash-list", "hash-object"].map(|verb| count(log, tree, verb))
}

/// The largest number of linked trees that had a git call open at the same time.
fn widest(log: &[Call]) -> usize {
    let mut open: Vec<&Call> = Vec::new();
    let mut most = 0;
    for call in log {
        if call.starts {
            open.push(call);
        } else {
            open.retain(|other| other.id != call.id);
        }
        let trees: BTreeSet<&str> = open
            .iter()
            .map(|other| other.tree.as_str())
            .filter(|tree| *tree != "-")
            .collect();
        most = most.max(trees.len());
    }
    most
}

/// The most trees that this machine may judge at the same time.
fn allowed() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(WIDEST)
}

// ---- a: every verdict in one run ---------------------------------------------

/// The rows of [`every_tree`], seen from inside `caller`, in the order of git's own list. A state
/// is `clean` only after the full proof, and `clean?` where another reason keeps the tree.
const ROWS: &str = "\
VERDICT                     MERGED  IDLE  STATE                 BRANCH    OWNER        PATH
keep: unmerged              no      3d    clean?                ahead     -            @/ahead
keep: git operation         yes     3d    clean?                bisected  -            @/bisected
keep: dirty (bytes)         yes     3d    dirty (bytes)         bytes     -            @/bytes
keep: current dir           yes     3d    clean?                caller    -            @/caller
keep: operation unknown     yes     ?     clean unknown         cut       -            @/cut
keep: dirty                 yes     3d    dirty                 edited    -            @/edited
remove                      yes     3d    clean                 empty     -            @/empty
keep: index-flags           yes     3d    index-flags           flagged   -            @/flagged
keep: missing               -       -     -                     gone      -            @/gone
keep: locked                yes     3d    clean?                held      -            @/held
keep: not a real dir        -       -     -                     linked    -            @/linked
remove                      yes     3d    clean                 detached  -            @/loose
keep: ignored-data .local/  yes     3d    ignored-data .local/  notes     -            @/notes
remove                      yes     3d    clean                 old       -            @/old
keep: owner                 yes     3d    clean?                owned     desk:worker  @/owned
keep: unsupported mode      yes     3d    unsupported mode      pointer   -            @/pointer
remove                      patch   3d    clean                 rebased   -            @/rebased
keep: clean unknown         yes     3d    clean unknown         ruined    -            @/ruined
keep: idle unknown          yes     ?     clean?                silent    -            @/silent
keep: untracked             yes     3d    untracked             stray     -            @/stray
keep: unknown               -       -     -                     unread    -            @/unread
keep: recent                yes     0d    clean?                young     -            @/young
";

/// The line below the rows when a tree is missing.
const MISSING: &str =
    "A missing worktree stays registered until 'git worktree prune'; ae never runs it.\n";

/// The line below it when a row says `clean?`.
const QUICK: &str = "clean?: only the quick checks ran, because another reason keeps the tree.\n";

/// A repository with one tree for every verdict that real git can put into one run. The rest are
/// vetoes on the whole repository, see [`a_veto_on_the_whole_repository_keeps_every_tree`].
fn every_tree() -> World {
    let world = World::new("verdicts");
    let (root, repo) = (&world.root, &world.repo);
    let rebased = world.tree("rebased", "main");
    write(&rebased.join("one.txt"), "one");
    commit_all(&rebased, "one");
    age(&rebased, 3);
    // Only `pointer` still tracks the link. Then `main` takes the commit of `rebased` under
    // another id.
    symlink("b.txt", repo.join("link")).unwrap_or_else(|error| panic!("the link: {error}"));
    commit_all(repo, "link");
    world.tree("pointer", "main");
    git_in(repo, &["rm", "-q", "link"]);
    commit_all(repo, "no link");
    git_in(repo, &["cherry-pick", "rebased"]);
    world.tree("empty", "main~4");
    for name in ["caller", "gone", "held", "linked", "old", "owned", "young"] {
        world.tree(name, "main");
    }
    let ahead = world.tree("ahead", "main");
    write(&ahead.join("open.txt"), "open");
    commit_all(&ahead, "open");
    age(&ahead, 3);
    git_in(&world.tree("bisected", "main"), &["bisect", "start"]);
    write(&world.tree("bytes", "main").join("a.txt"), "valuable");
    write(&world.tree("cut", "main").join(".git"), "no git dir");
    write(&world.tree("edited", "main").join("b.txt"), "valuable");
    let flag = ["update-index", "--assume-unchanged", "b.txt"];
    git_in(&world.tree("flagged", "main"), &flag);
    let loose = root.join("loose");
    let detach = ["worktree", "add", "-q", "--detach", text(&loose), "main"];
    git_in(repo, &detach);
    age(&loose, 3);
    let notes = world.tree("notes", "main").join(".local");
    make_dir(&notes);
    write(&notes.join("report"), "valuable");
    write(&own_dir(&world.tree("ruined", "main")).join("index"), "?");
    let silent = own_dir(&world.tree("silent", "main")).join("logs/HEAD");
    fs::remove_file(silent).unwrap_or_else(|error| panic!("the reflog: {error}"));
    write(&world.tree("stray", "main").join("new.txt"), "valuable");
    // Git ends a path at a newline, so its list seems to name the directory `unread`.
    let unread = root.join("unread\nable");
    let split = [
        "worktree",
        "add",
        "-q",
        "-b",
        "unread",
        text(&unread),
        "main",
    ];
    git_in(repo, &split);
    make_dir(&root.join("unread"));

    fs::remove_dir_all(root.join("gone")).unwrap_or_else(|error| panic!("gone: {error}"));
    git_in(repo, &["worktree", "lock", text(&root.join("held"))]);
    fs::rename(root.join("linked"), root.join("moved"))
        .and_then(|()| symlink("moved", root.join("linked")))
        .unwrap_or_else(|error| panic!("linked: {error}"));
    make_dir(&root.join("old/target"));
    write(&root.join("old/target/cache"), "cache");
    world.owner(&root.join("owned"));
    age(&root.join("young"), 0);
    world
}

#[test]
fn every_verdict_of_one_run_is_printed_and_confirmed_as_the_rules_say() {
    let world = every_tree();
    let caller = world.root.join("caller");
    let target = world.sha("main");
    let head = format!(
        "Worktrees of @/repo: target main @ {}, removable after 2 idle days.\n",
        &target[..8]
    );
    let (repo, main) = (text(&world.repo), "refs/heads/main");
    let paths = ["empty", "loose", "old", "rebased"].map(|name| world.root.join(name));
    let (first, moved) = (world.sha("empty"), world.sha("rebased"));
    let token = expected_token(&[
        repo,
        main,
        main,
        &target,
        "2",
        text(&paths[0]),
        &first,
        "refs/heads/empty",
        "yes",
        text(&paths[1]),
        &target,
        "-",
        "yes",
        text(&paths[2]),
        &target,
        "refs/heads/old",
        "yes",
        text(&paths[3]),
        &moved,
        "refs/heads/rebased",
        "patch",
    ]);
    let can_go = format!(
        "4 of 22 can go. To remove exactly these: ae worktree gc --idle 2 --remove {token}\n"
    );
    let whole = format!("{head}{ROWS}{MISSING}{QUICK}{can_go}");
    for _ in 0..2 {
        let listing = world.gc(&caller, &[]);
        assert_eq!(listing.1, whole);
        assert_eq!((listing.0, listing.2.as_str()), (Some(0), ""));
    }

    // While git's list holds an entry that ae cannot read, ae never calls a removed tree gone. Git
    // itself takes this one away, and the token does not cover it.
    let unread = world.root.join("unread\nable");
    git_in(&world.repo, &["worktree", "remove", text(&unread)]);
    let branches = world.branches();
    let confirmed = world.gc(&caller, &["--remove", &token]);
    let removed = "\
removed @/empty (branch empty kept)
removed @/loose (detached HEAD, no branch)
removed @/old (branch old kept)
removed @/rebased (branch rebased kept)
";
    assert_eq!(confirmed, (Some(0), removed.to_owned(), String::new()));
    assert!(paths.iter().all(|path| !path.exists()), "{confirmed:?}");
    assert_eq!(world.branches(), branches, "a branch changed");

    // The same token again: its set is gone, so nothing goes and the fresh listing follows.
    let kept: String = ROWS
        .split_inclusive('\n')
        .filter(|row| !row.starts_with("remove ") && !row.ends_with("/unread\n"))
        .collect();
    let stale = world.gc(&caller, &["--remove", &token]);
    let refusal = "Error: the removable set changed since that listing; nothing was removed.\n";
    assert_eq!(
        stale.1,
        format!("{head}{kept}{MISSING}{QUICK}0 of 17 can go.\n")
    );
    assert_eq!((stale.0, stale.2.as_str()), (Some(1), refusal));
}

/// Each of the two vetoes holds for all trees, so it has a run of its own. The filtered change of
/// `bytes` stays unseen here, because no tree gets the full proof.
#[test]
fn a_veto_on_the_whole_repository_keeps_every_tree() {
    let world = World::new("vetoes");
    write(&world.tree("bytes", "main").join("a.txt"), "valuable");
    world.tree("gone", "main");
    world.tree("old", "main");
    fs::remove_dir_all(world.root.join("gone")).unwrap_or_else(|error| panic!("gone: {error}"));
    let damaged = world.root.join("state/sessions/damaged");
    make_dir(&damaged);
    let head = format!(
        "Worktrees of @/repo: target main @ {}, removable after 2 idle days.\n",
        &world.sha("main")[..8]
    );
    let rows = "\
VERDICT               MERGED  IDLE  STATE   BRANCH  OWNER  PATH
keep: owners unknown  yes     3d    clean?  bytes   ?      @/bytes
keep: missing         -       -     -       gone    ?      @/gone
keep: owners unknown  yes     3d    clean?  old     ?      @/old
Owners unknown: session 'damaged': its meta is missing; every worktree is kept until that record is repaired.
";
    assert_eq!(
        world.list(),
        format!("{head}{rows}{MISSING}{QUICK}0 of 3 can go.\n")
    );

    fs::remove_dir(&damaged).unwrap_or_else(|error| panic!("damaged: {error}"));
    git_in(&world.repo, &["checkout", "-q", "--detach"]);
    let rows = "\
Worktrees of @/repo: no target (the main worktree is detached, bare or unreadable), so nothing can go.
VERDICT          MERGED  IDLE  STATE   BRANCH  OWNER  PATH
keep: no target  -       3d    clean?  bytes   -      @/bytes
keep: missing    -       -     -       gone    -      @/gone
keep: no target  -       3d    clean?  old     -      @/old
";
    assert_eq!(
        world.list(),
        format!("{rows}{MISSING}{QUICK}0 of 3 can go.\n")
    );
}

// ---- b: odd names ------------------------------------------------------------

/// Names that `git hash-object --stdin-paths` reads as something else when they stand on a line of
/// their own, and names that only an argument list or a careless reader can damage. The list of
/// [`NEIGHBOURS`] holds the files that git reads instead.
const ODD: [&str; 10] = [
    "new\nline",
    "\"quoted\"",
    "\"open",
    "back\\new",
    "\"back\\\\slash\"",
    "return\r",
    "-dash",
    "--stdin\nand a line",
    " space ",
    "tab\tand gr\u{fc}n",
];
const NEIGHBOURS: [&str; 5] = ["new", "line", "quoted", "back\\slash", "return"];

/// Commit files with these names. Every file holds the same bytes, so the hash of a neighbour hides
/// a change. Git's own diff does not see any change either, because of the clean filter.
fn commit_names(repo: &Path, names: &[&str]) {
    write(
        &repo.join(".gitattributes"),
        "* filter=hide\n.git* -filter\nb.txt -filter\n",
    );
    for name in names {
        write(&repo.join(name), "constant");
    }
    commit_all(repo, "odd names");
}

/// Git reads each name as its neighbour, without an error and with the right number of answers. No
/// other odd name is in the index: a call that fails would lead to the groups and hide the mistake.
#[test]
fn a_name_that_git_takes_for_its_neighbour_is_hashed_itself() {
    for (tag, name, neighbour) in [
        ("return", "return\r", "return"),
        ("quoted", "\"quoted\"", "quoted"),
    ] {
        let world = World::new(tag);
        commit_names(&world.repo, &[name, neighbour]);
        world.tree("whole", "main");
        let tree = world.tree("changed", "main");
        write(&tree.join(name), "valuable");
        assert_eq!(git_in(&tree, &["diff", "--name-only"]), "", "{name:?}");
        // With every name on a line of its own, git gives exactly the hashes of the index.
        let lines = "alias.lines=!git ls-files -z | tr '\\0' '\\n' | git hash-object --no-filters --stdin-paths";
        let index = git_in(&tree, &["ls-files", "-s"]);
        let recorded: Vec<&str> = index
            .lines()
            .filter_map(|row| row.split(' ').nth(1))
            .collect();
        let misread = git_in(&tree, &["-c", lines, "lines"]);
        assert_eq!(misread, recorded.join("\n"), "setup: no trap: {name:?}");
        let listing = world.list();
        assert_eq!(judged(&listing, "whole"), ("remove", "clean"), "{listing}");
        let changed = ("keep: dirty (bytes)", "dirty (bytes)");
        assert_eq!(judged(&listing, "changed"), changed, "{name:?}: {listing}");
    }
}

/// All odd names in one index. Some of them stop a call that reads its paths from stdin.
#[test]
fn a_file_with_an_odd_name_is_hashed_itself() {
    let world = World::new("odd");
    commit_names(&world.repo, &[&ODD[..], &NEIGHBOURS[..]].concat());
    world.tree("whole", "main");
    let trees: Vec<PathBuf> = (0..ODD.len())
        .map(|at| world.tree(&format!("odd-{at}"), "main"))
        .collect();
    for (tree, name) in trees.iter().zip(ODD) {
        write(&tree.join(name), "valuable");
        assert_eq!(git_in(tree, &["diff", "--name-only"]), "", "{name:?}");
    }
    let listing = world.list();
    assert_eq!(judged(&listing, "whole"), ("remove", "clean"), "{listing}");
    for (at, name) in ODD.iter().enumerate() {
        let seen = judged(&listing, &format!("odd-{at}"));
        let changed = ("keep: dirty (bytes)", "dirty (bytes)");
        assert_eq!(seen, changed, "{name:?}: {listing}");
    }
    let answer = world.gc(&world.repo, &["--remove", &token(&listing)]);
    let removed = "removed @/whole (branch whole kept)\n".to_owned();
    assert_eq!(answer, (Some(0), removed, String::new()));
    for (tree, name) in trees.iter().zip(ODD) {
        assert_eq!(read(&tree.join(name)), "valuable", "{name:?}");
    }
}

/// `ae` reads git's answers as text, so it cannot name such a file. Where the file system refuses
/// the name too, only the index holds it.
#[test]
fn a_name_that_is_not_text_keeps_its_tree() {
    let world = World::new("not-text");
    world.tree("plain", "main");
    let raw = world.tree("raw", "main");
    if fs::write(raw.join(OsStr::from_bytes(b"raw\xff")), "raw").is_ok() {
        commit_all(&raw, "raw");
        git_in(&world.repo, &["merge", "-q", "--ff-only", "raw"]);
        age(&raw, 3);
    } else {
        let enter = "alias.enter=!printf \"100644 $(git rev-parse :b.txt)\\traw\\377\\0\" | git update-index -z --index-info";
        git_in(&raw, &["-c", enter, "enter"]);
    }
    let tracked = git_in(&raw, &["ls-files", "-z"]);
    assert!(tracked.contains("raw\u{fffd}"), "setup: {tracked:?}");
    let listing = world.list();
    assert_eq!(judged(&listing, "plain"), ("remove", "clean"), "{listing}");
    let unknown = ("keep: clean unknown", "clean unknown");
    assert_eq!(judged(&listing, "raw"), unknown, "{listing}");
}

// ---- c: a long list ----------------------------------------------------------

/// 4,000 paths of 150 bytes and 4,000 hashes of 40 bytes: each direction is more than twice as
/// large as a pipe of 65,536 bytes. `ae` must serve both at the same time, or neither side can go
/// on.
#[test]
fn a_list_and_an_answer_beyond_a_pipe_are_proven_to_the_last_file() {
    let world = World::new("long");
    for index in 0..4_000 {
        write(
            &world.repo.join(format!("{index:0150}")),
            &index.to_string(),
        );
    }
    write(&world.repo.join("z.txt"), "constant");
    write(&world.repo.join(".gitattributes"), "z.txt filter=hide\n");
    commit_all(&world.repo, "a long list");
    let long = world.tree("long", "main");
    let tracked = git_in(&long, &["ls-files"]);
    assert!(
        tracked.lines().count() * 41 > 2 * 65_536,
        "setup: the answer"
    );
    assert!(tracked.len() > 4 * 65_536, "setup: the list");
    assert_eq!(
        tracked.lines().next_back(),
        Some("z.txt"),
        "setup: the last"
    );
    let run = world.watch(&[], "watch", &long, 0);
    let (exit, listing, stderr) = &run.answer;
    assert_eq!((*exit, stderr.as_str()), (Some(0), ""), "{listing}");
    assert_eq!(judged(listing, "long"), ("remove", "clean"), "{listing}");
    write(&long.join("z.txt"), "valuable");
    assert_eq!(git_in(&long, &["diff", "--name-only"]), "");
    let listing = world.list();
    let changed = ("keep: dirty (bytes)", "dirty (bytes)");
    assert_eq!(judged(&listing, "long"), changed, "{listing}");
    // A call that hangs, is stopped and is repeated in groups would also give the right verdict.
    let processes: usize = hash_calls(&run.log, "long").iter().sum();
    assert_eq!(processes, 1, "hash-object processes for the long list");
}

// ---- d: an answer that is no proof -------------------------------------------

/// The damage of the answer, and the state that the rules give it: a list of hashes that is not
/// the expected one means other bytes, and a call that fails means nothing.
const DAMAGE: [(&str, &str); 6] = [
    ("short", "dirty (bytes)"),
    ("long", "dirty (bytes)"),
    ("other", "dirty (bytes)"),
    ("turned", "dirty (bytes)"),
    ("empty", "dirty (bytes)"),
    ("failed", "clean unknown"),
];

#[test]
fn a_damaged_answer_of_hash_object_never_proves_a_tree_clean() {
    let world = World::new("damage");
    let apple = world.tree("apple", "main");
    world.tree("pear", "main");
    for (mode, state) in DAMAGE {
        let run = world.watch(&[], mode, &apple, 1);
        assert!(run.applied(), "{mode}: no hash-object: {:?}", run.answer);
        let (exit, listing, stderr) = &run.answer;
        assert_eq!((*exit, stderr.as_str()), (Some(0), ""), "{mode}");
        let kept = format!("keep: {state}");
        let seen = judged(listing, "apple");
        assert_eq!(seen, (kept.as_str(), state), "{mode}: {listing}");
        assert_eq!(judged(listing, "pear"), ("remove", "clean"), "{mode}");
    }
}

/// The listing sees whole answers, and the damage comes in the fresh proof before the removal.
#[test]
fn a_damaged_answer_in_the_fresh_proof_saves_the_tree() {
    let world = World::new("fresh");
    let apple = world.tree("apple", "main");
    for (mode, state) in DAMAGE {
        let pear = world.tree(&format!("pear-{mode}"), "main");
        let confirm = token(&world.list());
        let run = world.watch(&["--remove", &confirm], mode, &apple, 2);
        assert!(run.applied(), "{mode}: no hash-object: {:?}", run.answer);
        let said = format!(
            "skipped @/apple: keep: {state}\nremoved @/pear-{mode} (branch pear-{mode} kept)\n"
        );
        assert_eq!(run.answer, (Some(1), said, String::new()), "{mode}");
        assert_eq!(read(&apple.join("b.txt")), "plain", "{mode}");
        assert!(!pear.exists(), "{mode}: the control stayed");
    }
}

/// Only the call for all files has the fault. The three groups for the 304 files are healthy, so
/// they decide, and the tree stays clean. A tree without a fault gets no groups.
#[test]
fn a_single_process_without_a_whole_answer_is_repeated_in_groups() {
    let world = World::new("repeat");
    fill(&world.repo);
    let apple = world.tree("apple", "main");
    world.tree("pear", "main");
    let plain = world.list();
    for name in ["apple", "pear"] {
        assert_eq!(judged(&plain, name), ("remove", "clean"), "{plain}");
    }
    for mode in ["list-refused", "list-short", "list-long", "list-failed"] {
        let run = world.watch(&[], mode, &apple, 1);
        assert!(run.applied(), "{mode}: no call has its paths on stdin");
        assert_eq!(
            run.answer,
            (Some(0), plain.clone(), String::new()),
            "{mode}"
        );
        assert_eq!(hash_calls(&run.log, "apple"), [1, 3], "{mode}: no repeat");
        assert_eq!(hash_calls(&run.log, "pear"), [1, 0], "{mode}");
    }
}

// ---- the order of two faults -------------------------------------------------

/// Commit 300 files, each in a directory of its own. Git runs the filter for every such file of a
/// fresh tree, so only the files that a cell changes have it.
fn fill(repo: &Path) {
    write(
        &repo.join(".gitattributes"),
        "n12[2-6]/x filter=hide\nn195/x filter=hide\n",
    );
    for index in 0..300 {
        let dir = repo.join(format!("n{index:03}"));
        make_dir(&dir);
        write(&dir.join("x"), "constant");
    }
    commit_all(repo, "300 files");
}

/// Change the bytes of the tracked file number `wrong` and close the directory of number `shut`,
/// both counted from 0. Git's own diff must see neither.
fn break_two(tree: &Path, wrong: Option<usize>, shut: usize, closed: &mut Closed) {
    let tracked = git_in(tree, &["ls-files", "-z"]);
    let name = |at: usize| tracked.split('\0').nth(at).unwrap_or_default();
    if let Some(at) = wrong {
        write(&tree.join(name(at)), "valuable");
    }
    let Some((dir, "x")) = name(shut).split_once('/') else {
        panic!("setup: number {shut} is {:?}", name(shut));
    };
    closed.close(tree.join(dir));
    let denied = fs::read(tree.join(name(shut))).is_err();
    assert!(denied, "setup: this account can read a closed directory");
    assert_eq!(git_in(tree, &["diff", "--name-only"]), "", "setup");
}

/// Today one call hashes 128 files, and the first call with a fault gives the reason: a call that
/// fails means `clean unknown`, whatever else is wrong in it. One call for all files meets both
/// faults, and still the reason must be the same.
#[test]
fn the_first_group_with_a_fault_gives_the_reason() {
    let world = World::new("faults");
    fill(&world.repo);
    let mut closed = Closed::default();
    world.tree("whole", "main");
    let (bytes, unknown) = ("dirty (bytes)", "clean unknown");
    let cases = [
        ("border", Some(127), 128, bytes),
        ("far", Some(130), 299, bytes),
        ("one-group", Some(126), 127, unknown),
        ("reverse", Some(128), 127, unknown),
        ("shut", None, 128, unknown),
    ];
    for (name, wrong, shut, _) in cases {
        let tree = world.tree(name, "main");
        break_two(&tree, wrong, shut, &mut closed);
    }
    // One call for all files ends at the closed one, and most of this list still waits in `ae`.
    for index in 0..2_000 {
        write(&world.repo.join(format!("z{index:0149}")), "constant");
    }
    commit_all(&world.repo, "a long rest");
    let long = world.tree("long-rest", "main");
    break_two(&long, Some(127), 128, &mut closed);
    // The closed file has an odd name, and it is the first or the last of the list. The order of
    // the index decides, not the way in which `ae` hands over a name.
    for odd in ["\"open", "zz\nodd"] {
        let dir = world.repo.join(odd);
        make_dir(&dir);
        write(&dir.join("x"), "constant");
    }
    commit_all(&world.repo, "odd names");
    let first = world.tree("odd-first", "main");
    break_two(&first, Some(200), 0, &mut closed);
    let last = world.tree("odd-last", "main");
    break_two(&last, Some(127), 2_305, &mut closed);
    let listing = world.list();
    assert_eq!(judged(&listing, "whole"), ("remove", "clean"), "{listing}");
    let more = [
        ("long-rest", None, 0, bytes),
        ("odd-first", None, 0, unknown),
        ("odd-last", None, 0, bytes),
    ];
    for (name, _, _, state) in cases.into_iter().chain(more) {
        let kept = format!("keep: {state}");
        let seen = judged(&listing, name);
        assert_eq!(seen, (kept.as_str(), state), "{name}: {listing}");
    }
}

const SESSION: &str = "gcssession";
const SESSION_ID: &str = "27500000-aaaa-bbbb-cccc-000000000004";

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
            "{}seat.spawned.0=worker\nprofile.spawned.0=fake\nagent_bin.spawned.0=claude\nharness_session.spawned.0=pending\nlaunch_id.spawned.0=gcs-0\npane.spawned.0={pane}\nwork_dir.spawned.0={}\n",
            read(&self.meta()),
            tree.display()
        );
        write(&self.meta(), &rows);
    }

    fn seated(&self) -> bool {
        read(&self.meta()).contains("seat.spawned.0=worker")
    }

    fn retire(&self) -> Answer {
        self.rig
            .helper(SESSION, "retire", &["worker"], Some(&self.lead))
    }
}

/// `dirty (bytes)` stops a retire and `clean unknown` does not, so a wrong reason loses the work.
#[test]
fn a_closed_file_does_not_hide_changed_bytes_from_the_retire_guard() {
    let team = Team::new("gcs-retire");
    fill(&team.world.repo);
    let tree = team.world.tree("work", "main");
    let mut closed = Closed::default();
    break_two(&tree, Some(127), 128, &mut closed);
    team.seat(&tree);
    let refused = team.retire();
    let reason = format!(
        "still owns worktree {} (branch work, dirty (bytes)); nothing was retired.",
        tree.display()
    );
    assert!(refused.2.contains(&reason), "{refused:?}");
    assert_eq!(refused.0, Some(1), "{refused:?}");
    assert!(team.seated(), "{refused:?}");
    // The same tree without the changed bytes: git cannot prove it clean, and that is only a note.
    let tracked = git_in(&tree, &["ls-files"]);
    write(
        &tree.join(tracked.lines().nth(127).unwrap_or_default()),
        "constant",
    );
    let retired = team.retire();
    let note = format!("git could not prove {} clean", tree.display());
    assert!(retired.2.contains(&note), "{retired:?}");
    assert_eq!(retired.0, Some(0), "{retired:?}");
    assert!(!team.seated(), "{retired:?}");
}

// ---- e: one process for a tree -----------------------------------------------

#[test]
fn one_process_hashes_the_1000_ordinary_files_of_a_tree() {
    let world = World::new("count");
    world.tree("narrow", "main");
    make_dir(&world.repo.join("many"));
    for index in 0..1_000 {
        let name = format!("many/file-{index:04}");
        write(&world.repo.join(name), &index.to_string());
    }
    commit_all(&world.repo, "1000 files");
    world.tree("wide", "main");
    let run = world.watch(&[], "watch", &world.repo, 0);
    for name in ["narrow", "wide"] {
        let seen = judged(&run.answer.1, name);
        assert_eq!(seen, ("remove", "clean"), "{:?}", run.answer);
        let processes: usize = hash_calls(&run.log, name).iter().sum();
        assert_eq!(processes, 1, "hash-object processes for {name}");
    }
}

// ---- f: several trees at once ------------------------------------------------

/// Nine clean trees, `t1` to `t9`. Every third one holds an untracked file.
fn nine_trees(tag: &str) -> World {
    let world = World::new(tag);
    for number in 1..=9 {
        let tree = world.tree(&format!("t{number}"), "main");
        if number % 3 == 0 {
            write(&tree.join("new.txt"), "valuable");
        }
    }
    world
}

/// In `pair` the trees start together. In `proof` the full proofs, the longest part, also overlap.
/// The first tree is slow, so another one is ready before it, and still the rows keep their order.
#[test]
fn two_trees_are_judged_at_the_same_time_and_printed_in_the_order_of_the_list() {
    let world = nine_trees("pair");
    let slow = world.root.join("t1");
    let plain = world.list();
    let least = allowed().min(2);
    for mode in ["pair", "proof"] {
        let run = world.watch(&[], mode, &slow, 2);
        assert_eq!(run.answer, (Some(0), plain.clone(), String::new()));
        let arrived = run.arrived();
        assert!(
            arrived >= least,
            "{mode}: {arrived} tree(s) at the same time, not {least}"
        );
        let ready = |tree: &str| run.log.iter().rposition(|call| call.tree == tree);
        let overtaken = (2..=9).any(|number| ready(&format!("t{number}")) < ready("t1"));
        assert_eq!(overtaken, least > 1, "{mode}: the slow tree was not slow");
    }
}

/// The shim holds every tree at its first call and waits for one tree more than allowed.
#[test]
fn never_more_than_six_trees_are_judged_at_the_same_time() {
    let world = nine_trees("crowd");
    let plain = world.list();
    let most = allowed();
    let run = world.watch(&[], "crowd", &world.repo, most + 1);
    assert_eq!(run.answer, (Some(0), plain, String::new()));
    let arrived = run.arrived();
    assert!(arrived <= most, "{arrived} trees started, not {most}");
    let open = widest(&run.log);
    assert!(open <= most, "{open} trees at the same time, not {most}");
}

// ---- g: removals one by one --------------------------------------------------

/// After the listing, `ae` lists again, proves one tree and removes it before it looks at the next.
#[test]
fn every_tree_goes_alone_and_right_after_its_own_fresh_proof() {
    let world = World::new("serial");
    let names = ["apple", "fig", "pear"];
    for name in names {
        world.tree(name, "main");
    }
    write(&world.tree("kept", "main").join("new.txt"), "valuable");
    let confirm = token(&world.list());
    let run = world.watch(&["--remove", &confirm], "watch", &world.repo, 0);
    let said = names
        .map(|name| format!("removed @/{name} (branch {name} kept)\n"))
        .concat();
    assert_eq!(run.answer, (Some(0), said, String::new()));
    let lists = |call: &Call| call.starts && call.verb == "worktree-list";
    let second = run
        .log
        .iter()
        .enumerate()
        .filter(|(_, call)| lists(call))
        .nth(1)
        .map_or(run.log.len(), |(at, _)| at);
    let mut rest = &run.log[second..];
    assert_eq!(widest(rest), 1, "two trees at the same time: {rest:?}");
    for name in names {
        let at = rest
            .iter()
            .position(|call| call.verb == "worktree-remove")
            .unwrap_or_else(|| panic!("{name} was not removed: {rest:?}"));
        let (proof, removal) = rest.split_at(at);
        assert_eq!(removal[0].tree, name, "the order of the removals");
        assert_eq!(removal[0].id, removal[1].id, "a call beside the removal");
        let open = proof.iter().filter(|call| call.starts).count() * 2;
        assert_eq!(open, proof.len(), "{name} went during a call: {proof:?}");
        let foreign = proof
            .iter()
            .find(|call| call.tree != "-" && call.tree != name);
        assert!(foreign.is_none(), "{foreign:?} before {name} went");
        assert!(proof.iter().any(lists), "no fresh list before {name} went");
        let hashed: usize = hash_calls(proof, name).iter().sum();
        assert!(hashed >= 1, "no fresh proof before {name} went: {proof:?}");
        rest = &removal[2..];
    }
}

/// The bytes change after the listing and behind the filter, so only another full proof can see it.
#[test]
fn bytes_that_change_during_a_removal_save_the_next_tree() {
    let world = World::new("late");
    let [apple, fig, pear] = ["apple", "fig", "pear"].map(|name| world.tree(name, "main"));
    let confirm = token(&world.list());
    let run = world.watch(&["--remove", &confirm], "change", &fig, 0);
    assert!(run.applied(), "no removal: {:?}", run.answer);
    let said = "\
removed @/apple (branch apple kept)
skipped @/fig: keep: dirty (bytes)
removed @/pear (branch pear kept)
";
    assert_eq!(run.answer, (Some(1), said.to_owned(), String::new()));
    assert_eq!(read(&fig.join("a.txt")), "late bytes");
    assert!(!apple.exists() && !pear.exists(), "{:?}", run.answer);
}
