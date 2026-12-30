//! Frozen acceptance of the slice seatwt: `spawn <name> --worktree <branch> [--base <ref>]`.
//!
//! ORACLE: the eleven rulings of 28 December 2026 for this slice, real git, and a seat that gets
//! its directory with `--dir`. Never the output of a release. The session, the spawn, the retire
//! and the cleanup listing are real, on a private tmux server and in a process-owned scratch root.
//! Only the harnesses are stubs. A stub records its directory and its argv, and nothing else.
//!
//! A table of bad values first asks real git whether the value is bad. A refusal then proves that
//! nothing was created, and at the end the same request without the defect is accepted.
//!
//! [`GIT_SHIM`] is the one external fixture. Every call reaches real git, and one mode changes one
//! thing in front of `git worktree add`. No cell waits for a race by sleeping.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use ae::json::{Value, parse};

use super::{OwnedChild, Rig, Runner, ae, git_in, helper, skip};
use crate::cli::{bounded, shadowed_path};
use crate::support::{PANE_WAIT, edit_once, pane_command};

#[path = "wtwords_spec.rs"]
mod wtwords_spec;

/// Every rig has its own server and state root, so one session name serves all.
const SESSION: &str = "treework";
const WORKER: &str = "worker";
const BRANCH: &str = "feat/one";
const TASK: &str = "synthetic tree task";
/// The one row that this slice is behind.
const SWITCH: &str = "worktree = on\n";
/// The way out that a refusal names while the switch is not on.
const WAY_OUT: &str = "ae features worktree on";
/// How long a step of another process may take.
const LIMIT: Duration = Duration::from_secs(30);

/// One appended row per start: tool, side, and then directory and argv in hex. After that the
/// stub shows the screen of the launch suite's own fake agent. It reports no conversation id, so
/// ae's background capture writes nothing, and a session can be compared before and after.
const STUB: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
{
    my ($side, $tool) = $0 =~ m{/([ab])/([a-z]+)\z} or die "an unknown name: $0";
    my $cwd = `/bin/pwd -P`;
    chomp $cwd;
    my $row = join(' ', $tool, $side, map {; '.' . unpack('H*', $_) } $cwd, @ARGV) . "\n";
    open(my $starts, '>>', '__STARTS__') or die "the start log: $!";
    syswrite($starts, $row) == length($row) or die "the start log: $!";
    close($starts);
}
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
my $codex = $0 =~ /codex\z/;
my $ornament = $codex ? "\xe2\x80\xba" : "\xe2\x9d\xaf";
my $border = $codex ? '' : "\xe2\x94\x80" x 400;
print "\e[?2004h\e[H\e[2Jfake agent transcript\r\n"; print "$border\r\n" if $0 =~ /claude\z/;
print "\e[1m$ornament\e[0m\xc2\xa0\r\n$border\r\n  fake-model  ~/x\r\n";
while (1) { sleep 1; }
"#;

/// Notes every call in hex and passes it to real git. In front of `git worktree add`, a mode does
/// what somebody else could do at that moment: `hold` waits until the test lets go or its scratch
/// is gone, `branch` makes the requested branch, `fill` puts a file into the reserved directory,
/// and `move` moves the branch `side`. `pass` does nothing.
const GIT_SHIM: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($git, $mode, $notes, $repo) = map {; $ENV{"SWT_$_"} // die "no SWT_$_" } qw(GIT MODE NOTES REPO);
sub note {
    my ($name, $text) = @_;
    open(my $file, '>>', "$notes/$name") or die "$name: $!";
    syswrite($file, "$text\n") or die "$name: $!";
    close($file);
}
sub git { system($git, '-C', $repo, @_) == 0 or die "git @_"; }
note('calls', join(' ', map {; '.' . unpack('H*', $_) } @ARGV));
my ($at) = grep { $ARGV[$_] eq 'worktree' && ($ARGV[$_ + 1] // '') eq 'add' } 0 .. $#ARGV;
if (defined $at && $mode ne 'pass') {
    note('reached', $mode);
    if ($mode eq 'hold') {
        for (1 .. 3000) {
            last if -e "$notes/go" || !-d $notes;
            select(undef, undef, undef, 0.02);
        }
        -e "$notes/go" or die "nobody lets go";
    } elsif ($mode eq 'branch') {
        git('branch', 'feat/one', 'HEAD~1');
    } elsif ($mode eq 'fill') {
        my ($tree) = grep { m{-wt/[^/]+\z} } @ARGV[$at .. $#ARGV];
        open(my $file, '>', "$tree/foreign.txt") or die "$tree: $!";
        print $file "foreign\n";
        close($file);
    } elsif ($mode eq 'move') {
        git('update-ref', 'refs/heads/side', 'refs/heads/main');
    } else {
        die "an unknown mode: $mode";
    }
}
exec { $git } $git, @ARGV or die "real git: $!";
"#;

// ---- files and git ---------------------------------------------------------------------------

fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))
}

fn text(path: &Path) -> &str {
    path.to_str()
        .unwrap_or_else(|| panic!("not UTF-8: {}", path.display()))
}

fn make_dir(path: &Path) {
    fs::create_dir_all(path).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

fn write(path: &Path, body: &str) {
    fs::write(path, body).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))
}

fn remove(path: &Path) {
    fs::remove_file(path).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

/// Put a symbolic link to `target` at `path`.
fn link(target: &Path, path: &Path) {
    symlink(target, path).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

/// Write a script, and run it once with its early exit, so that no cell pays for the first start.
fn script(path: &Path, body: &str) {
    write(path, body);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|why| panic!("{}: {why}", path.display()));
    crate::warm::script(path);
}

/// Every name below `dir` with its kind, but nothing from inside a `.git` directory.
fn names(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(at) = open.pop() {
        let entries = fs::read_dir(&at).unwrap_or_else(|why| panic!("{}: {why}", at.display()));
        for entry in entries.flatten() {
            let path = entry.path();
            let kind = if path.is_symlink() {
                "link"
            } else if path.is_dir() {
                "dir"
            } else {
                "file"
            };
            found.push(format!("{kind} {}", path.display()));
            if kind == "dir" && entry.file_name() != ".git" {
                open.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Write `file` in the work tree `at` and commit it alone.
fn commit(at: &Path, file: &str, body: &str) {
    write(&at.join(file), body);
    git_in(at, &["add", file]);
    git_in(at, &["commit", "-q", "-m", file]);
}

/// A repository on `main` with two commits.
fn repository(at: &Path) {
    make_dir(at);
    git_in(at, &["init", "-q", "-b", "main"]);
    commit(at, "a.txt", "one\n");
    commit(at, "a.txt", "two\n");
}

/// Whether git accepts these arguments.
fn git_can(repo: &Path, args: &[&str]) -> bool {
    let alias = "alias.can=!f() { git \"$@\" >/dev/null 2>&1 && echo yes || echo no; }; f";
    git_in(repo, &[&["-c", alias, "can"][..], args].concat()) == "yes"
}

/// Git's own reason for refusing these arguments.
#[track_caller]
fn git_refuses(repo: &Path, args: &[&str]) -> String {
    let alias = "alias.says=!f() { git \"$@\" 2>&1 || :; }; f";
    let answer = git_in(repo, &[&["-c", alias, "says"][..], args].concat());
    let reason = answer.lines().find_map(|line| line.strip_prefix("fatal: "));
    reason
        .unwrap_or_else(|| panic!("SETUP: git refuses {args:?}: {answer}"))
        .to_owned()
}

// ---- stubs and configuration -----------------------------------------------------------------

fn install_stub(rig: &Rig, side: &str, tool: &str) {
    let dir = rig.bin.join(side);
    make_dir(&dir);
    let body = STUB.replace("__STARTS__", text(&rig.launched));
    script(&dir.join(tool), &body);
}

fn config(rig: &Rig) -> String {
    let bin = rig.bin.display();
    format!(
        "[clients]\n\
         claude = {bin}/a/claude\n\
         cc-work = {bin}/b/claude config_home=$HOME/.claude-work\n\
         codex = {bin}/a/codex\n\
         cx-work = {bin}/b/codex config_home=$HOME/.codex-work\n\
         grok = {bin}/a/grok\n\
         agy = {bin}/a/agy\n\n\
         [profiles]\nidle = \"sleep 600\"\nfablex = \"claude --model fable\"\n\
         solx = \"codex -m sol\"\ngrokx = \"grok -m g\"\nagyx = \"agy --model a\"\n\n\
         [client_pairs]\nfablex = cc-work\nsolx = cx-work\n\n\
         [features]\ncompose = on\n{SWITCH}\n\
         [roster]\nlead = idle\n\n\
         [workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\n\
         auto_upgrade = off\nauto_reseat = off\n"
    )
}

/// What one command answered.
#[derive(Debug)]
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Said {
    fn of(output: &Output) -> Self {
        Self {
            code: output.status.code(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    fn text(&self) -> String {
        format!("{}\n{}", self.out, self.err)
    }

    #[track_caller]
    fn accepted(&self, what: &str) {
        assert_eq!(self.code, Some(0), "{what}: {self:?}");
    }

    /// The command fails, and no name brings a raw control byte to the terminal (ruling 8). All that
    /// it says stands on stderr: stdout has no success line and no receipt of a tree.
    #[track_caller]
    fn failed(&self, what: &str) {
        assert!(matches!(self.code, Some(1 | 2)), "{what} refuses: {self:?}");
        assert_eq!(self.out, "", "{what}: nothing on stdout: {self:?}");
        let raw = |c: &char| c.is_control() && !matches!(c, '\n' | '\t');
        assert_eq!(self.text().chars().find(raw), None, "{what}: {self:?}");
    }

    /// The message names `words`. A path may stand there as it is or in shell quotes.
    #[track_caller]
    fn names(&self, words: &[&str]) {
        let text = self.text();
        for word in words {
            let quoted = word.replace('\'', "'\\''");
            assert!(
                text.contains(word) || text.contains(&quoted),
                "the message names {word}: {self:?}"
            );
        }
    }
}

fn run(command: &mut Runner) -> Said {
    let output = command
        .output()
        .unwrap_or_else(|why| panic!("the command should run: {why}"));
    Said::of(&output)
}

/// Complete a spawn: `options` stand between the profile and the task.
fn request(mut command: Runner, name: &str, word: &str, options: &[&str]) -> Runner {
    command
        .args([name, "--using", word])
        .args(options)
        .args(["--", TASK]);
    command
}

fn unhex(cell: &str) -> String {
    let hex = cell.strip_prefix('.').unwrap_or(cell).as_bytes();
    let bytes: Vec<u8> = hex
        .chunks(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).unwrap_or_default();
            u8::from_str_radix(pair, 16).unwrap_or_else(|why| panic!("SETUP: a hex row: {why}"))
        })
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// One start of a harness stub.
#[derive(Clone, Debug)]
struct Start {
    tool: String,
    side: String,
    cwd: String,
    argv: Vec<String>,
}

impl Start {
    fn read(row: &str) -> Self {
        let cells: Vec<&str> = row.split(' ').collect();
        let [tool, side, cwd, argv @ ..] = &cells[..] else {
            panic!("SETUP: a start row: {row}");
        };
        Self {
            tool: (*tool).to_owned(),
            side: (*side).to_owned(),
            cwd: unhex(cwd),
            argv: argv.iter().map(|word| unhex(word)).collect(),
        }
    }

    /// Whether this start belongs to the seat `name`, by the context that every client gets.
    fn is_of(&self, name: &str) -> bool {
        let known = format!("You are agent {name} (slot ");
        self.argv.iter().any(|word| word.contains(&known))
    }
}

// ---- one session in one repository -----------------------------------------------------------

/// What git and the file system hold.
#[derive(Debug, PartialEq, Eq)]
struct Disk {
    refs: Vec<String>,
    trees: String,
    names: Vec<String>,
}

/// What ae and tmux hold.
#[derive(Debug, PartialEq, Eq)]
struct Seats {
    meta: String,
    journal: String,
    panes: Vec<(String, String, String)>,
    starts: usize,
}

#[derive(Debug)]
struct Facts {
    disk: Disk,
    seats: Seats,
}

/// One live session. Its lead only sleeps, and the test acts in the lead's name.
struct Bench {
    rig: Rig,
    /// The main worktree. The trees of ae go beside it.
    repo: PathBuf,
}

impl Bench {
    fn new(tag: &str) -> Self {
        Self::named(tag, "project")
    }

    /// The session runs in the main worktree of a repository that is called `project`.
    fn named(tag: &str, project: &str) -> Self {
        Self::prepared(tag, "--local", |work| {
            let repo = work.join(project);
            repository(&repo);
            (repo.clone(), repo)
        })
    }

    /// `prepare` fills an empty directory. It answers the main worktree and the directory in
    /// which the session starts.
    fn prepared(tag: &str, mode: &str, prepare: impl FnOnce(&Path) -> (PathBuf, PathBuf)) -> Self {
        let mut rig = Rig::new(tag, &[], None);
        let work = real(&rig.scratch).join("work");
        make_dir(&work);
        for dir in [".claude-work", ".codex-work", "notes"] {
            make_dir(&rig.scratch.join(dir));
        }
        let (repo, directory) = prepare(&work);
        rig.project = directory;
        write(&rig.config, &config(&rig));
        install_stub(&rig, "a", "codex");
        script(&rig.scratch.join("git-bin-git"), GIT_SHIM);
        let bench = Self { rig, repo };
        let socket = bench.rig.sock.display().to_string();
        run(&mut bench
            .rig
            .launch_command_with_server("socket", &socket, &[mode, SESSION]))
        .accepted("SETUP: the session starts");
        // Once the lead's own command runs, nothing else writes to the fresh session.
        pane_command(
            |args| bench.rig.tmux(args),
            &bench.pane("lead"),
            Instant::now() + PANE_WAIT,
            |command| command == "sleep",
        );
        bench
    }

    // ---- places ----

    fn dir(&self) -> PathBuf {
        self.rig.dir(SESSION)
    }

    /// The directory that holds the repository, and nothing that the rig itself needs.
    fn work(&self) -> PathBuf {
        real(&self.rig.scratch).join("work")
    }

    /// Ruling 2: `<parent of the main worktree>/<name of the main worktree>-wt`.
    fn beside(&self) -> PathBuf {
        let mut leaf = self.repo.file_name().unwrap_or_default().to_os_string();
        leaf.push("-wt");
        self.repo.with_file_name(leaf)
    }

    fn tree(&self, name: &str) -> PathBuf {
        self.beside().join(name)
    }

    /// What the git shim noted under `name`.
    fn note(&self, name: &str) -> PathBuf {
        self.rig.scratch.join("notes").join(name)
    }

    // ---- git ----

    fn sha(&self, name: &str) -> String {
        git_in(&self.repo, &["rev-parse", "--verify", name])
    }

    fn refs(&self) -> Vec<String> {
        let format = "--format=%(refname) %(objectname)";
        git_in(&self.repo, &["for-each-ref", format])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn trees(&self) -> String {
        git_in(&self.repo, &["worktree", "list", "--porcelain"])
    }

    /// A linked tree that the user makes, on a new branch of the same name.
    fn hand_made(&self, name: &str) -> PathBuf {
        let tree = self.work().join(name);
        git_in(
            &self.repo,
            &["worktree", "add", "-q", "-b", name, text(&tree), "HEAD"],
        );
        tree
    }

    /// Give the user's repository a `post-checkout` hook.
    fn hook(&self, body: &str) {
        let hooks = self.repo.join(".git/hooks");
        make_dir(&hooks);
        script(
            &hooks.join("post-checkout"),
            &format!("#!/bin/sh\n{body}\n"),
        );
    }

    // ---- commands ----

    /// The environment of a shell outside ae that uses this state root.
    fn at_home(&self, command: &mut Runner) {
        command
            .env("HOME", &self.rig.scratch)
            .env("AE_HOME", &self.rig.home)
            .env("CONFIG_FILE", &self.rig.config)
            .env("TMUX_TMPDIR", &self.rig.scratch)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_SENDER_OVERRIDE");
    }

    /// The environment of the lead's pane.
    fn as_lead(&self, command: &mut Runner) {
        self.at_home(command);
        command
            .env("TMUX", format!("{},0,0", self.rig.sock.display()))
            .env("TMUX_PANE", self.pane("lead"));
    }

    fn lead(&self, name: &str) -> Runner {
        let mut command = helper(&self.dir().join(name));
        self.as_lead(&mut command);
        command
    }

    fn shell(&self, name: &str) -> Runner {
        let mut command = helper(&self.dir().join(name));
        self.at_home(&mut command);
        command
    }

    fn public(&self, args: &[&str]) -> Runner {
        let mut command = ae();
        self.at_home(&mut command);
        command.args(args);
        command
    }

    /// The lead asks for a Codex worker.
    fn spawn(&self, name: &str, options: &[&str]) -> Said {
        run(&mut request(self.lead("spawn"), name, "solx", options))
    }

    /// The same request from a shell outside ae. It opens no assignment, so a retire needs no
    /// answer of the worker.
    fn spawn_from_shell(&self, name: &str, options: &[&str]) -> Said {
        run(&mut request(self.shell("spawn"), name, "solx", options))
    }

    /// The lead's request with [`GIT_SHIM`] in front of real git.
    fn shimmed(&self, mode: &str, name: &str, options: &[&str]) -> Runner {
        let bin = self.rig.scratch.join("git-bin");
        if !bin.exists() {
            make_dir(&bin);
            link(&self.rig.scratch.join("git-bin-git"), &bin.join("git"));
        }
        let git = ae::doctor::resolve_on_path("git").unwrap_or_else(|| panic!("SETUP: real git"));
        let mut command = request(self.lead("spawn"), name, "solx", options);
        command
            .env("PATH", format!("{}:{}", bin.display(), shadowed_path()))
            .env("SWT_GIT", git)
            .env("SWT_MODE", mode)
            .env("SWT_NOTES", self.rig.scratch.join("notes"))
            .env("SWT_REPO", &self.repo);
        command
    }

    /// Start a spawn and hold it in front of `git worktree add`: ae has reserved the directory,
    /// and git has not run yet.
    #[track_caller]
    fn held(&self, name: &str, branch: &str) -> OwnedChild {
        let mut child = self
            .shimmed("hold", name, &["--worktree", branch])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|why| panic!("the spawn helper should start: {why}"));
        let deadline = Instant::now() + LIMIT;
        while !self.note("reached").is_file() {
            let ended = matches!(child.try_wait(), Ok(Some(_)));
            assert!(!ended, "{name} ended before it reached git worktree add");
            assert!(Instant::now() < deadline, "{name} reaches git worktree add");
            std::thread::sleep(Duration::from_millis(20));
        }
        child
    }

    /// Let the held spawn go on, and take its answer.
    fn let_go(&self, held: OwnedChild) -> Said {
        write(&self.note("go"), "");
        let output = bounded(held, LIMIT).unwrap_or_else(|| panic!("the held spawn ends"));
        Said::of(&output)
    }

    /// The argv of every git call of a shimmed spawn, in order.
    fn calls(&self) -> Vec<Vec<String>> {
        read(&self.note("calls"))
            .lines()
            .map(|row| row.split(' ').map(unhex).collect())
            .collect()
    }

    /// The command that a message prints for `--dir`, literally: from its first word to the end of
    /// the line. It starts with the path of the helper or with `ae @<session>`, because ae refuses
    /// a helper that is called by its bare name.
    #[track_caller]
    fn printed_command(&self, said: &Said) -> String {
        let own = self.dir().join("spawn").display().to_string();
        let heads = [
            format!("\"{own}\" "),
            format!("'{own}' "),
            format!("{own} "),
            format!("ae @{SESSION} spawn "),
        ];
        let message = said.text();
        message
            .lines()
            .filter(|line| line.contains("--dir"))
            .find_map(|line| {
                let at = heads.iter().find_map(|head| line.find(head.as_str()))?;
                Some(line[at..].to_owned())
            })
            .unwrap_or_else(|| panic!("a command with --dir: {said:?}"))
    }

    /// The lead types `line` into a shell that finds `ae`.
    fn typed(&self, line: &str) -> Said {
        let bin = self.rig.scratch.join("typed-bin");
        make_dir(&bin);
        link(&real(&self.dir().join("spawn")), &bin.join("ae"));
        let mut shell = helper(Path::new("/bin/sh"));
        self.as_lead(&mut shell);
        let path = format!("{}:{}", bin.display(), shadowed_path());
        run(shell.args(["-c", line]).env("PATH", path))
    }

    // ---- facts ----

    fn journal(&self) -> String {
        fs::read_to_string(self.dir().join("events.jsonl")).unwrap_or_default()
    }

    fn facts(&self) -> Facts {
        let is_repository = self.repo.join(".git").exists() || self.repo.join("HEAD").is_file();
        let (refs, trees) = if is_repository {
            (self.refs(), self.trees())
        } else {
            (Vec::new(), String::new())
        };
        Facts {
            disk: Disk {
                refs,
                trees,
                names: names(&self.work()),
            },
            seats: Seats {
                meta: self.rig.meta(SESSION),
                journal: self.journal(),
                panes: self.rig.panes(SESSION),
                starts: self.starts().len(),
            },
        }
    }

    #[track_caller]
    fn pane(&self, name: &str) -> String {
        let panes = self.rig.panes(SESSION);
        let Some((pane, _, _)) = panes.iter().find(|(_, _, agent)| agent == name) else {
            panic!("{name} has a pane: {panes:?}");
        };
        pane.clone()
    }

    fn slot(&self, name: &str) -> Option<String> {
        self.rig.meta(SESSION).lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            let slot = key.strip_prefix("seat.")?;
            (value == name).then(|| slot.to_owned())
        })
    }

    /// The recorded value of `key` for the seat `name`.
    fn row(&self, key: &str, name: &str) -> Option<String> {
        let start = format!("{key}.{}=", self.slot(name)?);
        let meta = self.rig.meta(SESSION);
        meta.lines()
            .find_map(|line| line.strip_prefix(&start))
            .map(str::to_owned)
    }

    /// Every recorded row of a seat. What differs between two starts of one seat is blank.
    fn rows(&self, name: &str) -> BTreeMap<String, String> {
        let slot = self.slot(name).unwrap_or_default();
        let launch = self.row("launch_id", name).unwrap_or_default();
        assert!(!launch.is_empty(), "SETUP: {name} has a launch id");
        let ending = format!(".{slot}");
        let mut found = BTreeMap::new();
        for line in self.rig.meta(SESSION).lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Some(key) = key.strip_suffix(&ending) else {
                continue;
            };
            let value = match key {
                "launched" | "launch_time" | "capture_floor" => String::new(),
                _ => value.replace(&launch, "<launch>"),
            };
            found.insert(key.to_owned(), value);
        }
        found
    }

    fn starts(&self) -> Vec<Start> {
        fs::read_to_string(&self.rig.launched)
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter_map(|row| row.strip_suffix('\n'))
            .map(Start::read)
            .collect()
    }

    /// Start number `count` of the client of `name`, once it has happened.
    #[track_caller]
    fn start(&self, name: &str, count: usize) -> Start {
        let deadline = Instant::now() + LIMIT;
        loop {
            let mut seen = self.starts();
            seen.retain(|start| start.is_of(name));
            if let Some(start) = seen.get(count - 1) {
                return start.clone();
            }
            assert!(
                Instant::now() < deadline,
                "start {count} of {name}: {seen:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The journal rows that open an assignment of `name`, in order.
    fn openings(&self, name: &str) -> Vec<Value> {
        self.journal()
            .lines()
            .filter_map(|line| parse(line).ok())
            .filter(|row| {
                row.get_str("action") == Some("assign") && row.get_str("target") == Some(name)
            })
            .collect()
    }

    /// The journal row that opens the assignment of `name`.
    #[track_caller]
    fn opening(&self, name: &str) -> Value {
        let Some(first) = self.openings(name).into_iter().next() else {
            panic!("{name} has an assignment: {}", self.journal());
        };
        first
    }

    /// The first turn that ae keeps for `name`, whatever way the client gets it.
    #[track_caller]
    fn kept_turn(&self, name: &str) -> String {
        let start = format!("spawn-{}.", self.slot(name).unwrap_or_default());
        let messages = self.dir().join("messages");
        let entries = fs::read_dir(&messages).unwrap_or_else(|why| panic!("{name}: {why}"));
        let found: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&start))
            .map(|entry| entry.path())
            .collect();
        let [file] = &found[..] else {
            panic!("one first turn of {name}: {}", found.len());
        };
        read(file)
    }

    /// `text` without what differs between two seats or two rigs: ids, slot, name and root.
    fn blank(&self, name: &str, text: &str) -> String {
        let opening = self.opening(name);
        let session = self.rig.meta(SESSION);
        let session = session.lines().find_map(|l| l.strip_prefix("session_id="));
        let root = real(&self.rig.scratch);
        let mut blank = text.to_owned();
        for (value, sign) in [
            (opening.get_str("ref").map(str::to_owned), "<request>"),
            (self.row("launch_id", name), "<launch>"),
            (self.row("harness_session", name), "<conversation>"),
            (session.map(str::to_owned), "<session>"),
            (self.slot(name), "<slot>"),
            (Some(format!("\"{name}\"")), "<name>"),
            (Some(root.display().to_string()), "<root>"),
            (Some(self.rig.scratch.display().to_string()), "<root>"),
        ] {
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                blank = blank.replace(&value, sign);
            }
        }
        blank
    }

    // ---- assertions ----

    /// Git lists `tree` on `branch` at `base`, and the checkout is complete.
    #[track_caller]
    fn assert_tree(&self, tree: &Path, branch: &str, base: &str) {
        let path = tree.display();
        let wanted = format!("worktree {path}\nHEAD {base}\nbranch refs/heads/{branch}");
        let listed = self.trees();
        assert!(
            listed.split("\n\n").any(|entry| entry == wanted),
            "git lists\n{wanted}\nin\n{listed}"
        );
        assert_eq!(git_in(tree, &["status", "--porcelain"]), "", "{path}");
    }

    /// `name` sits in its new tree: git, the roster, the pane and the client agree.
    #[track_caller]
    fn assert_seated(&self, name: &str, branch: &str, base: &str) {
        let tree = self.tree(name);
        self.assert_tree(&tree, branch, base);
        let recorded = self.row("work_dir", name);
        assert_eq!(recorded.as_deref(), Some(text(&tree)), "{name}");
        let pane = self.pane(name);
        let format = "#{pane_start_path}";
        let (_, shown) = self
            .rig
            .tmux(&["display-message", "-p", "-t", &pane, format]);
        assert_eq!(shown.trim_end(), text(&tree), "the pane of {name}");
        let start = self.start(name, 1);
        assert_eq!(start.cwd, text(&tree), "the client of {name}");
    }

    /// The whole stdout of a spawn that worked: the known line with the live pane, then `receipt`.
    #[track_caller]
    fn assert_stdout(&self, said: &Said, name: &str, receipt: &str) {
        let known = format!("Spawned {name} in pane {}\n", self.pane(name));
        assert_eq!(said.out, known + receipt, "the stdout for {name}");
    }

    /// The spawn refuses, and neither ae nor tmux holds a trace of a seat.
    #[track_caller]
    fn assert_no_seat(&self, what: &str, said: &Said, before: &Facts) {
        said.failed(what);
        assert_eq!(self.facts().seats, before.seats, "{what}: {said:?}");
    }

    /// The spawn refuses before any effect: nothing at all was created.
    #[track_caller]
    fn assert_refused(&self, what: &str, said: &Said, before: &Facts) {
        self.assert_no_seat(what, said, before);
        assert_eq!(self.facts().disk, before.disk, "{what}: {said:?}");
    }

    /// Ruling 6a: what stays is named, the cleanup command only judges it, and nobody is told to
    /// put a worker there.
    #[track_caller]
    fn assert_left_behind(&self, said: &Said) {
        said.names(&[text(&self.tree(WORKER)), BRANCH, "ae worktree gc"]);
        assert!(!said.text().contains("--dir"), "no advice: {said:?}");
    }
}

// ---- a: success ------------------------------------------------------------------------------

/// Rulings 1 to 3: without a base, the new branch starts at the commit of the session. The second
/// worker finds the `-wt` directory, and it spells both options with an equals sign.
#[test]
fn a_new_branch_and_tree_start_the_worker_at_the_session_head() {
    if skip() {
        return;
    }
    let bench = Bench::new("swfresh");
    let (head, older) = (bench.sha("HEAD"), bench.sha("HEAD~1"));
    let mut expected = bench.refs();
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("a tree of its own");
    bench.assert_seated(WORKER, BRANCH, &head);
    bench
        .spawn("second", &["--worktree=second", "--base=HEAD~1"])
        .accepted("the other spelling");
    bench.assert_seated("second", "second", &older);
    expected.push(format!("refs/heads/{BRANCH} {head}"));
    expected.push(format!("refs/heads/second {older}"));
    expected.sort();
    assert_eq!(bench.refs(), expected, "two new branches, nothing else");
}

/// Ruling 3: a base is what git peels it to. It is resolved once: a branch that moves before git
/// makes the tree changes neither the tree nor the commit that the worker and the caller are told.
#[test]
fn a_base_is_resolved_once_to_its_commit() {
    if skip() {
        return;
    }
    let bench = Bench::new("swbase");
    let older = bench.sha("HEAD~1");
    git_in(&bench.repo, &["branch", "side", "HEAD~1"]);
    let tag = ["tag", "-a", "-m", "one", "v1", "HEAD~1"];
    git_in(&bench.repo, &tag);
    let short = git_in(&bench.repo, &["rev-parse", "--short", "HEAD~1"]);
    for (at, given) in ["side", "v1", "HEAD~1", &short].into_iter().enumerate() {
        let name = format!("from{at}");
        bench
            .spawn(&name, &["--worktree", &name, "--base", given])
            .accepted(given);
        bench.assert_seated(&name, &name, &older);
    }
    let options = ["--worktree", BRANCH, "--base", "side"];
    let said = run(&mut bench.shimmed("move", WORKER, &options));
    said.accepted("a base that moves");
    assert_eq!(bench.sha("side"), bench.sha("main"), "SETUP: it moved");
    bench.assert_seated(WORKER, BRANCH, &older);
    let turn = bench.kept_turn(WORKER);
    assert!(turn.contains(&older), "the commit of the tree: {turn}");
    let path = bench.tree(WORKER).display().to_string();
    let receipt = format!("Worktree {path} on branch {BRANCH} at {older}\n");
    bench.assert_stdout(&said, WORKER, &receipt);
}

/// Rulings 2 and 3: the session runs in a subdirectory of a linked tree with a detached HEAD. The
/// place comes from the main worktree, whose name has a space, and the base from the session. The
/// caller gets the path as it is, without quotes.
#[test]
fn the_place_comes_from_the_main_worktree_and_the_base_from_the_session() {
    if skip() {
        return;
    }
    let bench = Bench::prepared("swlinked", "--local", |work| {
        let repo = work.join("my project");
        repository(&repo);
        let linked = work.join("elsewhere/linked");
        let add = ["worktree", "add", "-q", "--detach", text(&linked), "HEAD~1"];
        git_in(&repo, &add);
        commit(&linked, "only-here.txt", "here\n");
        let inside = linked.join("sub");
        make_dir(&inside);
        (repo, inside)
    });
    let base = git_in(&bench.rig.project, &["rev-parse", "HEAD"]);
    assert_ne!(base, bench.sha("HEAD"), "SETUP: another commit");
    let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
    said.accepted("a tree beside the main worktree");
    assert_eq!(
        bench.tree(WORKER),
        bench.work().join("my project-wt/worker"),
        "SETUP: the place of ruling 2"
    );
    bench.assert_seated(WORKER, BRANCH, &base);
    let path = bench.work().join("my project-wt/worker");
    let receipt = format!("Worktree {} on branch {BRANCH} at {base}\n", path.display());
    bench.assert_stdout(&said, WORKER, &receipt);
}

/// Ruling 1: the record of the seat is the one that `--dir` makes for the same directory.
#[test]
fn the_rows_of_the_seat_are_those_of_a_dir_seat() {
    if skip() {
        return;
    }
    let bench = Bench::new("swrows");
    let head = bench.sha("HEAD");
    bench
        .spawn_from_shell(WORKER, &["--worktree", BRANCH])
        .accepted("a tree of its own");
    bench.assert_seated(WORKER, BRANCH, &head);
    let made = bench.rows(WORKER);
    run(bench.shell("retire").arg(WORKER)).accepted("SETUP: the seat is free again");
    let tree = bench.tree(WORKER);
    bench
        .spawn_from_shell(WORKER, &["--dir", text(&tree)])
        .accepted("the same directory by hand");
    bench.start(WORKER, 2);
    assert_eq!(made, bench.rows(WORKER));
}

/// Ruling 8: below the marker and in front of the task, the brief gets one line of ae with path,
/// branch and commit. Everything else, and the shape of the journal row, is as with `--dir`.
#[test]
fn the_brief_gets_one_line_and_the_assignment_no_new_member() {
    if skip() {
        return;
    }
    let bench = Bench::new("swbrief");
    let head = bench.sha("HEAD");
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("a tree of its own");
    bench.assert_seated(WORKER, BRANCH, &head);
    let given = bench.hand_made("given");
    bench
        .spawn("twin", &["--dir", text(&given)])
        .accepted("a given directory");
    let [own, twin] = [WORKER, "twin"].map(|name| {
        let argv = bench.start(name, 1).argv;
        bench.blank(name, argv.last().map_or("", String::as_str))
    });
    let mut own: Vec<&str> = own.lines().collect();
    let twin: Vec<&str> = twin.lines().collect();
    let is_about = |line: &&str| line.contains(BRANCH) && line.contains(&head);
    let Some(at) = own.iter().position(is_about) else {
        panic!("a line about the tree: {own:?}");
    };
    let line = own.remove(at);
    let path = bench.blank(WORKER, text(&bench.tree(WORKER)));
    assert!(line.contains(&path), "the whole path {path}: {line}");
    assert_eq!(own, twin, "one more line, and nothing else");
    assert_eq!(own.first(), Some(&"⟦ae:brief from lead⟧"));
    let task = own.iter().position(|line| line.contains(TASK));
    assert!(at > 0 && Some(at) <= task, "line {at}, task {task:?}");
    let [own, twin] = [WORKER, "twin"].map(|name| bench.opening(name));
    assert_eq!(members(&own), members(&twin), "the assignment");
    assert_eq!(own.get_str("summary"), Some(TASK), "the task as typed");
}

fn members(row: &Value) -> Vec<&str> {
    match row {
        Value::Obj(fields) => fields.iter().map(|(key, _)| key.as_str()).collect(),
        other => panic!("a journal row is an object: {other:?}"),
    }
}

/// Ruling 10: it only sets the directory, so it works for every client and for a composed seat.
#[test]
fn every_client_and_a_composed_seat_start_in_their_own_tree() {
    if skip() {
        return;
    }
    let bench = Bench::new("swclients");
    let head = bench.sha("HEAD");
    for (name, word, side, tool) in [
        ("one", "fablex", "a", "claude"),
        ("two", "solx", "a", "codex"),
        ("three", "grokx", "a", "grok"),
        ("four", "agyx", "a", "agy"),
        ("five", "cc-work:fable-5-2:high", "b", "claude"),
    ] {
        install_stub(&bench.rig, side, tool);
        let branch = format!("of-{name}");
        let options = ["--worktree", branch.as_str()];
        run(&mut request(bench.lead("spawn"), name, word, &options)).accepted(word);
        bench.assert_seated(name, &branch, &head);
        let start = bench.start(name, 1);
        assert_eq!((start.side.as_str(), start.tool.as_str()), (side, tool));
        let turn = bench.kept_turn(name);
        let told = |line: &&str| line.contains(&branch) && line.contains(&head);
        assert_eq!(turn.lines().filter(told).count(), 1, "{word}: {turn}");
    }
}

/// Ruling 5: one `git worktree add` by commit id, and none of the forbidden words. Ruling 6: one
/// listing after it. The filters and hooks of the repository run as in a tree made by hand.
#[test]
fn git_adds_once_and_the_repository_decides_what_a_checkout_does() {
    if skip() {
        return;
    }
    let bench = Bench::new("swgit");
    let repo = &bench.repo;
    git_in(repo, &["config", "filter.loud.smudge", "tr a-z A-Z"]);
    git_in(repo, &["config", "filter.loud.clean", "tr A-Z a-z"]);
    commit(repo, ".gitattributes", "*.loud filter=loud\n");
    commit(repo, "word.loud", "word\n");
    bench.hook("echo \"$1 $2 $3\" >\"$(git rev-parse --absolute-git-dir)/hook-ran\"");
    let head = bench.sha("HEAD");
    run(&mut bench.shimmed("pass", WORKER, &["--worktree", BRANCH])).accepted("a spawn");
    bench.assert_seated(WORKER, BRANCH, &head);
    let own = bench.tree(WORKER);
    let [ours, theirs] = [own.clone(), bench.hand_made("by-hand")].map(|tree| {
        let git_dir = PathBuf::from(git_in(&tree, &["rev-parse", "--absolute-git-dir"]));
        (
            read(&tree.join("word.loud")),
            read(&git_dir.join("hook-ran")),
        )
    });
    assert_eq!(theirs.0, "WORD\n", "SETUP: the filter runs");
    assert_eq!(ours, theirs, "the filter and the hook");

    let calls = bench.calls();
    let place = |call: &Vec<String>, verb: &str| {
        call.windows(2)
            .position(|pair| pair[0] == "worktree" && pair[1] == verb)
    };
    let adds: Vec<usize> = (0..calls.len())
        .filter(|&at| place(&calls[at], "add").is_some())
        .collect();
    let [add] = adds[..] else {
        panic!("one git worktree add: {calls:?}");
    };
    let from = place(&calls[add], "add").unwrap_or_default() + 2;
    let mut words = calls[add][from..].to_vec();
    words.retain(|word| !matches!(word.as_str(), "-q" | "--quiet" | "--"));
    assert_eq!(words, ["-b", BRANCH, text(&own), &head]);
    let listings = calls[add..]
        .iter()
        .filter(|call| place(call, "list").is_some());
    assert_eq!(listings.count(), 1, "one listing after it: {calls:?}");
    for forbidden in ["-f", "--force", "-B", "fetch", "push", "prune"] {
        let used = calls.iter().flatten().any(|word| word == forbidden);
        assert!(!used, "{forbidden}: {calls:?}");
    }
}

// ---- b: refusals before any effect -----------------------------------------------------------

/// Ruling 4: contradicting options, and an option without its value.
#[test]
fn options_that_do_not_fit_together_refuse() {
    if skip() {
        return;
    }
    let bench = Bench::new("swoptions");
    let given = bench.hand_made("given");
    let given = text(&given);
    let before = bench.facts();
    let both: [&[&str]; 2] = [
        &["--dir", given, "--worktree", BRANCH],
        &["--worktree", BRANCH, "--dir", given],
    ];
    for options in both {
        let said = bench.spawn(WORKER, options);
        bench.assert_refused("two directories", &said, &before);
        said.names(&["--dir", "--worktree"]);
    }
    let said = bench.spawn(WORKER, &["--base", "main"]);
    bench.assert_refused("a base alone", &said, &before);
    said.names(&["--base", "--worktree"]);
    // In `spawn` the next word is `--`. In the second call the line ends.
    let unfinished: [&[&str]; 2] = [&["--worktree"], &["--worktree", BRANCH, "--base"]];
    for options in unfinished {
        let said = bench.spawn(WORKER, options);
        bench.assert_refused("no value before the task", &said, &before);
        let start = [WORKER, "--using", "solx"];
        let said = run(bench.lead("spawn").args(start).args(options));
        bench.assert_refused("no value at the end", &said, &before);
    }
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("the option alone");
    bench.assert_seated(WORKER, BRANCH, &bench.sha("HEAD"));
}

/// A repeated option takes its last value, as `--dir` does. The twin shows the existing rule.
#[test]
fn a_repeated_option_takes_the_last_value_like_dir() {
    if skip() {
        return;
    }
    let bench = Bench::new("swrepeat");
    let (first, last) = (bench.hand_made("first"), bench.hand_made("last"));
    bench
        .spawn("twin", &["--dir", text(&first), "--dir", text(&last)])
        .accepted("SETUP: two directories");
    let recorded = bench.row("work_dir", "twin");
    assert_eq!(recorded.as_deref(), Some(text(&last)), "SETUP: the rule");
    let mut expected = bench.refs();
    let branches = ["--worktree", "unused", "--worktree", BRANCH];
    let bases = ["--base", "main", "--base", "HEAD~1"];
    bench
        .spawn(WORKER, &[branches, bases].concat())
        .accepted("two branches and two bases");
    let older = bench.sha("HEAD~1");
    bench.assert_seated(WORKER, BRANCH, &older);
    expected.push(format!("refs/heads/{BRANCH} {older}"));
    expected.sort();
    assert_eq!(bench.refs(), expected, "one new branch");
}

/// Ruling 4: a name that git rejects, a name that starts with a dash, and a shorthand, which is
/// never expanded. Ruling 8: a control byte of a name never reaches the terminal raw.
#[test]
fn a_branch_name_that_git_rejects_or_expands_refuses() {
    if skip() {
        return;
    }
    let bench = Bench::new("swnames");
    git_in(&bench.repo, &["checkout", "-q", "-b", "gone"]);
    git_in(&bench.repo, &["checkout", "-q", "main"]);
    git_in(&bench.repo, &["branch", "-q", "-D", "gone"]);
    let expanded = git_in(&bench.repo, &["check-ref-format", "--branch", "@{-1}"]);
    assert_eq!(expanded, "gone", "SETUP: git would expand the shorthand");
    let before = bench.facts();
    for name in ["-", "-x", "--force", "--detach"] {
        let said = bench.spawn(WORKER, &["--worktree", name]);
        bench.assert_refused(name, &said, &before);
    }
    for name in [
        "",
        "@{-1}",
        "a..b",
        "a b",
        "a~1",
        "a^",
        "a:b",
        "a*",
        "a\\b",
        "feat/",
        "/feat",
        "a//b",
        "feat.lock",
        ".feat",
        "bell\u{7}",
        "\u{1b}[31mred",
    ] {
        let full = format!("refs/heads/{name}");
        let valid = git_can(&bench.repo, &["check-ref-format", &full]);
        assert!(!valid, "SETUP: git rejects {name:?}");
        let said = bench.spawn(WORKER, &["--worktree", name]);
        bench.assert_refused(&format!("{name:?}"), &said, &before);
        let expanded = name == "@{-1}" && said.text().contains("gone");
        assert!(!expanded, "a shorthand is never expanded: {said:?}");
    }
    let unusual = "feat.x/y-1";
    bench
        .spawn(WORKER, &["--worktree", unusual])
        .accepted("an unusual name that git accepts");
    bench.assert_seated(WORKER, unusual, &bench.sha("HEAD"));
}

/// Rulings 2, 4 and 5: a branch that exists, a path that exists as anything at all, and a link or
/// a file where the `-wt` directory belongs.
#[test]
fn a_branch_or_a_place_that_is_taken_refuses() {
    if skip() {
        return;
    }
    let bench = Bench::new("swplaces");
    let (beside, elsewhere) = (bench.beside(), bench.work().join("elsewhere"));
    make_dir(&elsewhere);
    let nowhere = bench.work().join("nowhere");
    for kind in ["a link", "a dangling link", "a file"] {
        match kind {
            "a link" => link(&elsewhere, &beside),
            "a dangling link" => link(&nowhere, &beside),
            _ => write(&beside, "own"),
        }
        let before = bench.facts();
        let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
        bench.assert_refused(kind, &said, &before);
        said.names(&[text(&beside)]);
        remove(&beside);
    }
    git_in(&bench.repo, &["branch", "taken", "HEAD~1"]);
    make_dir(&beside.join("empty"));
    make_dir(&beside.join("full"));
    write(&beside.join("full/own.txt"), "own");
    write(&beside.join("file"), "own");
    link(&nowhere, &beside.join("dangling"));
    link(&elsewhere, &beside.join("linked"));
    let before = bench.facts();
    for branch in ["taken", "main"] {
        let said = bench.spawn(WORKER, &["--worktree", branch]);
        bench.assert_refused(branch, &said, &before);
        said.names(&[branch]);
    }
    for name in ["empty", "full", "file", "dangling", "linked"] {
        let said = bench.spawn(name, &["--worktree", BRANCH]);
        bench.assert_refused(name, &said, &before);
        said.names(&[text(&bench.tree(name))]);
    }
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("a free branch and a free place");
    bench.assert_seated(WORKER, BRANCH, &bench.sha("HEAD"));
}

/// Rulings 3 and 4: a base that is no commit.
#[test]
fn a_base_that_is_no_commit_refuses() {
    if skip() {
        return;
    }
    let bench = Bench::new("swnobase");
    let before = bench.facts();
    for given in [
        "nosuch",
        "HEAD:a.txt",
        "HEAD^{tree}",
        "HEAD~1..HEAD",
        "--all",
        "",
        "1234567890123456789012345678901234567890",
        "\u{1b}]0;title\u{7}",
    ] {
        let peeled = format!("{given}^{{commit}}");
        let ask = ["rev-parse", "--verify", "--end-of-options", &peeled];
        assert!(!git_can(&bench.repo, &ask), "SETUP: no commit: {given:?}");
        let said = bench.spawn(WORKER, &["--worktree", BRANCH, "--base", given]);
        bench.assert_refused(&format!("{given:?}"), &said, &before);
    }
    bench
        .spawn(WORKER, &["--worktree", BRANCH, "--base", "main"])
        .accepted("a base that is a commit");
    bench.assert_seated(WORKER, BRANCH, &bench.sha("main"));
}

/// Ruling 4: no repository, and a repository without a commit, which has no base to offer. The
/// same request is accepted as soon as there is one.
#[test]
fn a_directory_without_a_commit_refuses_until_it_has_one() {
    if skip() {
        return;
    }
    for tag in ["swplain", "swunborn"] {
        let bench = Bench::prepared(tag, "--local", |work| {
            let repo = work.join("project");
            make_dir(&repo);
            if tag == "swunborn" {
                git_in(&repo, &["init", "-q", "-b", "main"]);
            }
            (repo.clone(), repo)
        });
        let before = bench.facts();
        let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
        bench.assert_refused(tag, &said, &before);
        repository(&bench.repo);
        bench
            .spawn(WORKER, &["--worktree", BRANCH])
            .accepted("a repository with a commit");
        bench.assert_seated(WORKER, BRANCH, &bench.sha("HEAD"));
    }
}

/// Ruling 4: a bare repository, also when the session runs in a linked tree of it, has no main
/// worktree. Ruling 1: a session that cannot record a `--dir` seat, because it is not local, cannot
/// have this one either. It says so before git has made anything, and it does not advise `--dir`.
#[test]
fn a_bare_repository_or_a_session_without_dir_seats_refuses() {
    if skip() {
        return;
    }
    for (tag, mode) in [
        ("swbare", "--local"),
        ("swbarelink", "--local"),
        ("swmode", "--worktree"),
    ] {
        let bench = Bench::prepared(tag, mode, |work| {
            let repo = work.join("project");
            repository(&repo);
            if tag == "swmode" {
                return (repo.clone(), repo);
            }
            let (bare, linked) = (work.join("bare.git"), work.join("linked"));
            git_in(&repo, &["clone", "-q", "--bare", ".", text(&bare)]);
            let add = ["worktree", "add", "-q", "-b", "linked", text(&linked)];
            git_in(&bare, &add);
            let directory = if tag == "swbare" {
                bare.clone()
            } else {
                linked
            };
            (bare, directory)
        });
        let before = bench.facts();
        let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
        bench.assert_refused(tag, &said, &before);
        if tag == "swmode" {
            said.names(&["local"]);
            assert!(!said.text().contains("--dir"), "no advice: {said:?}");
        }
    }
}

/// Ruling 4, the existing rule: a taken worker name is refused, and it is refused first. The
/// branch and the path exist here, too, but the answer is the one that a spawn without the option
/// gets. CONTROL: green before and after the slice.
#[test]
fn a_taken_worker_name_is_refused_first() {
    if skip() {
        return;
    }
    let bench = Bench::new("swtaken");
    make_dir(&bench.tree("lead"));
    let before = bench.facts();
    let plain = bench.spawn("lead", &[]);
    bench.assert_refused("the name of the lead", &plain, &before);
    let said = bench.spawn("lead", &["--worktree", "main"]);
    bench.assert_refused("the same name with a tree", &said, &before);
    assert_eq!(said.text(), plain.text(), "the existing rule decides");
}

// ---- c: the switch ---------------------------------------------------------------------------

/// Rulings 4 and 9: only an exact `on` in the global configuration opens the option. The refusal
/// names the command that does it, and that command works.
#[test]
fn the_switch_must_be_on_in_the_global_configuration() {
    if skip() {
        return;
    }
    let bench = Bench::new("swswitch");
    let open = read(&bench.rig.config);
    let own = bench.repo.join(".ae");
    for (state, row) in [
        ("no row", ""),
        ("off", "worktree = off\n"),
        ("not exactly on", "worktree = ON\n"),
        ("on in the project only", "worktree = off\n"),
    ] {
        write(&bench.rig.config, &edit_once(&open, SWITCH, row));
        if state == "on in the project only" {
            make_dir(&own);
            write(&own.join("config"), &format!("[features]\n{SWITCH}"));
        }
        let before = bench.facts();
        let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
        bench.assert_refused(state, &said, &before);
        said.names(&[WAY_OUT]);
    }
    fs::remove_dir_all(&own).unwrap_or_else(|why| panic!("{}: {why}", own.display()));
    let words: Vec<&str> = WAY_OUT.split(' ').skip(1).collect();
    run(&mut bench.public(&words)).accepted(WAY_OUT);
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("the switch is on");
    bench.assert_seated(WORKER, BRANCH, &bench.sha("HEAD"));
}

/// Ruling 9: every other spawn has the same argv and the same brief, byte for byte. CONTROL: green
/// before and after the slice.
#[test]
fn a_spawn_without_the_option_does_not_see_the_switch() {
    if skip() {
        return;
    }
    let [off, on] = [("swoff", "worktree = off\n"), ("swon", SWITCH)].map(|(tag, row)| {
        let bench = Bench::new(tag);
        let open = read(&bench.rig.config);
        write(&bench.rig.config, &edit_once(&open, SWITCH, row));
        install_stub(&bench.rig, "a", "claude");
        let given = bench.hand_made("given");
        let table: [(&str, &str, &[&str]); 3] = [
            ("one", "solx", &[]),
            ("two", "fablex", &[]),
            ("three", "solx", &["--dir", text(&given)]),
        ];
        table.map(|(name, word, options)| {
            run(&mut request(bench.lead("spawn"), name, word, options)).accepted(name);
            let start = bench.start(name, 1);
            let mut seen = vec![start.cwd];
            seen.extend(start.argv);
            seen.push(bench.kept_turn(name));
            seen.iter()
                .map(|part| bench.blank(name, part))
                .collect::<Vec<_>>()
        })
    });
    let tasked = |seen: &Vec<String>| seen.iter().any(|part| part.contains(TASK));
    assert!(
        off.iter().all(tasked),
        "SETUP: the tasks are there: {off:?}"
    );
    assert_eq!(off, on);
}

/// Behind `--`, the words belong to the task. CONTROL: green before and after the slice.
#[test]
fn the_options_behind_two_dashes_stay_part_of_the_task() {
    if skip() {
        return;
    }
    let bench = Bench::new("swtask");
    let before = bench.facts();
    let words = ["--", "--worktree", BRANCH, "--base", "main"];
    run(bench
        .lead("spawn")
        .args([WORKER, "--using", "solx"])
        .args(words))
    .accepted("a task that talks about the options");
    let start = bench.start(WORKER, 1);
    assert_eq!(start.cwd, text(&bench.repo), "the session's own directory");
    let turn = start.argv.last().map_or("", String::as_str);
    assert!(turn.contains(&words[1..].join(" ")), "{turn}");
    assert_eq!(bench.facts().disk, before.disk, "no tree and no branch");
}

// ---- d: uncommitted changes ------------------------------------------------------------------

/// Ruling 3: a change in the session's directory that no commit holds is not taken over, and one
/// line says so. A clean directory gets the same answer without that line.
#[test]
fn uncommitted_changes_stay_behind_and_one_line_says_so() {
    if skip() {
        return;
    }
    let bench = Bench::new("swdirty");
    let head = bench.sha("HEAD");
    let (edited, fresh) = (bench.repo.join("a.txt"), bench.repo.join("fresh.txt"));
    let mut answers = Vec::new();
    // The names of the workers are no words that a message could use for something else.
    for (state, name, changes) in [("edited", "w1", 1), ("staged", "w2", 1), ("clean", "w3", 0)] {
        match state {
            "edited" => write(&edited, "an edit\n"),
            "staged" => {
                write(&edited, "two\n");
                write(&fresh, "fresh\n");
                git_in(&bench.repo, &["add", "fresh.txt"]);
            }
            _ => {
                git_in(&bench.repo, &["rm", "-q", "--cached", "fresh.txt"]);
                remove(&fresh);
            }
        }
        let status = git_in(&bench.repo, &["status", "--porcelain"]);
        assert_eq!(status.lines().count(), changes, "SETUP: {state}: {status}");
        let said = bench.spawn(name, &["--worktree", name]);
        said.accepted(state);
        bench.assert_seated(name, name, &head);
        let tree = bench.tree(name);
        assert_eq!(read(&tree.join("a.txt")), "two\n", "the committed text");
        assert!(!tree.join("fresh.txt").exists(), "{state}: a staged file");
        let after = git_in(&bench.repo, &["status", "--porcelain"]);
        assert_eq!(after, status, "{state}: the changes stay where they are");
        let answer = bench.blank(name, &said.text()).replace(name, "<name>");
        answers.push(answer.replace(&bench.pane(name), "<pane>"));
    }
    let [edited, staged, clean] = &answers[..] else {
        panic!("three answers: {answers:?}");
    };
    let known: Vec<&str> = clean.lines().collect();
    for answer in [edited, staged] {
        let more = answer
            .lines()
            .filter(|line| !line.is_empty() && !known.contains(line));
        assert_eq!(more.count(), 1, "one line more than {clean:?}: {answer:?}");
    }
}

// ---- e: git fails, or the proof does ---------------------------------------------------------

/// Rulings 5 and 6a: git makes the tree and then fails, because a hook of the repository does. The
/// output is shown. The tree and the branch stay, and both are named.
#[test]
fn a_checkout_hook_that_fails_refuses_and_the_tree_stays() {
    if skip() {
        return;
    }
    let bench = Bench::new("swhook");
    let head = bench.sha("HEAD");
    bench.hook("echo the hook says no >&2\nexit 1");
    let before = bench.facts();
    let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
    bench.assert_no_seat("a hook that fails", &said, &before);
    bench.assert_tree(&bench.tree(WORKER), BRANCH, &head);
    bench.assert_left_behind(&said);
    said.names(&["the hook says no"]);
}

/// Rulings 5 and 6a: the branch appears between the check and git. ae removes its own empty
/// directory, and the branch of somebody else keeps its commit.
#[test]
fn a_branch_that_appears_in_between_leaves_no_directory() {
    if skip() {
        return;
    }
    let bench = Bench::new("swappears");
    let before = bench.facts();
    let options = ["--worktree", BRANCH];
    let said = run(&mut bench.shimmed("branch", WORKER, &options));
    bench.assert_no_seat("a branch in between", &said, &before);
    assert!(bench.note("reached").is_file(), "SETUP: it was in between");
    assert!(!bench.tree(WORKER).exists(), "the own directory is gone");
    let theirs = format!("refs/heads/{BRANCH} {}", bench.sha("HEAD~1"));
    assert!(bench.refs().contains(&theirs), "the other branch stays");
    assert_eq!(bench.trees(), before.disk.trees, "no tree");
    let spare = bench.work().join("spare");
    let add = ["worktree", "add", "-b", BRANCH, text(&spare), "HEAD"];
    let reason = git_refuses(&bench.repo, &add);
    said.names(&[BRANCH, &reason]);
    assert!(!said.text().contains("--dir"), "no advice: {said:?}");
}

/// Ruling 6a: ae removes its directory only while it is empty. Here somebody has put a file into
/// it, so git fails, and the file, the directory and what git made of the branch stay.
#[test]
fn a_reserved_directory_that_is_not_empty_stays() {
    if skip() {
        return;
    }
    let bench = Bench::new("swfilled");
    let full = bench.work().join("full");
    make_dir(&full);
    write(&full.join("own.txt"), "own");
    let add = ["worktree", "add", "-b", "probe", text(&full), "HEAD"];
    let reason = git_refuses(&bench.repo, &add).replace(text(&full), "");
    let exists = |branch: &str| {
        let full = format!("refs/heads/{branch}");
        git_can(&bench.repo, &["show-ref", "--verify", &full])
    };
    let before = bench.facts();
    let said = run(&mut bench.shimmed("fill", WORKER, &["--worktree", BRANCH]));
    bench.assert_no_seat("a file in the directory", &said, &before);
    let tree = bench.tree(WORKER);
    assert_eq!(read(&tree.join("foreign.txt")), "foreign\n", "it stays");
    assert_eq!(names(&tree).len(), 1, "and nothing joined it");
    assert_eq!(
        exists(BRANCH),
        exists("probe"),
        "the branch is as git left it"
    );
    said.names(&[text(&tree), BRANCH]);
    assert!(!said.text().contains("--dir"), "no advice: {said:?}");
    let shown = said.text().replace(text(&tree), "");
    assert!(shown.contains(&reason), "git's reason {reason}: {said:?}");
}

/// Ruling 6a: ae removes its directory only while git has not registered it. Here a hook empties
/// the new tree and fails. The directory is empty, but git still lists it, so it stays.
#[test]
fn an_empty_directory_that_git_has_registered_stays() {
    if skip() {
        return;
    }
    let bench = Bench::new("swemptied");
    let head = bench.sha("HEAD");
    bench.hook("rm .git a.txt\nexit 1");
    let before = bench.facts();
    let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
    bench.assert_no_seat("a hook that empties the tree", &said, &before);
    let tree = bench.tree(WORKER);
    let entry = format!("worktree {}\n", text(&tree));
    assert!(bench.trees().contains(&entry), "git still lists it");
    assert!(tree.is_dir(), "the directory stays: {said:?}");
    assert_eq!(names(&tree).len(), 0, "SETUP: it is empty");
    assert_eq!(bench.sha(BRANCH), head, "the branch stays");
    bench.assert_left_behind(&said);
}

/// Ruling 6: git succeeds, but the tree is not the one that was asked for. A hook has made a
/// commit, or it has put the tree on another branch. The seat does not start, and the tree stays.
#[test]
fn a_tree_that_fails_the_proof_refuses_and_stays() {
    if skip() {
        return;
    }
    let commits = "git -c user.name=t -c user.email=t@t commit -q --allow-empty -m late";
    let switches = "git update-ref refs/heads/other HEAD\ngit symbolic-ref HEAD refs/heads/other";
    for (tag, hook) in [("swlate", commits), ("swother", switches)] {
        let bench = Bench::new(tag);
        let head = bench.sha("HEAD");
        bench.hook(hook);
        let before = bench.facts();
        let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
        bench.assert_no_seat(tag, &said, &before);
        let tree = bench.tree(WORKER);
        assert_eq!(read(&tree.join("a.txt")), "two\n", "the tree stays");
        let now = git_in(&tree, &["symbolic-ref", "HEAD"]);
        let moved = bench.sha(BRANCH) != head || now != format!("refs/heads/{BRANCH}");
        assert!(moved, "SETUP: the hook changed the tree");
        bench.assert_left_behind(&said);
    }
}

/// Ruling 6: the proof includes the path. A hook has moved the new tree aside, with its branch and
/// its commit, and an ordinary directory stands at the requested path. The seat does not start
/// there. Both directories stay. The ordinary one holds a file, so no rmdir could take it.
#[test]
fn a_tree_in_another_place_is_no_proof() {
    if skip() {
        return;
    }
    let bench = Bench::new("swaside");
    let head = bench.sha("HEAD");
    let (tree, aside) = (bench.tree(WORKER), bench.work().join("aside"));
    let path = text(&tree);
    bench.hook(&format!(
        "git worktree move '{path}' '{}' && mkdir '{path}' && echo own >'{path}/own.txt'",
        text(&aside)
    ));
    let before = bench.facts();
    let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
    bench.assert_no_seat("a tree in another place", &said, &before);
    bench.assert_tree(&aside, BRANCH, &head);
    let own = read(&tree.join("own.txt"));
    assert_eq!(own, "own\n", "the ordinary directory stays");
    said.names(&[path, BRANCH]);
    assert!(!said.text().contains("--dir"), "no advice: {said:?}");
}

// ---- f: a failure after the proof ------------------------------------------------------------

/// Rulings 6b, 6c, 8 and 11: the launch fails and the seat is proven gone. ae removes nothing and
/// names path and branch. It prints a command that runs as it stands there, although the path has
/// a space and a quote. That command starts the client and the profile that were asked for.
#[test]
fn a_launch_that_fails_after_the_proof_prints_a_command_that_works() {
    if skip() {
        return;
    }
    let bench = Bench::named("swfails", "it's my project");
    let head = bench.sha("HEAD");
    install_stub(&bench.rig, "b", "codex");
    let blocker = bench.dir().join("messages");
    write(&blocker, "a file where the task belongs");
    let before = bench.facts();
    let (word, options) = ("solx@cx-work", ["--worktree", BRANCH]);
    let said = run(&mut request(bench.lead("spawn"), WORKER, word, &options));
    said.failed("a task that cannot be stored");
    let tree = bench.tree(WORKER);
    bench.assert_tree(&tree, BRANCH, &head);
    assert_eq!(bench.slot(WORKER), None, "the seat is gone");
    assert_eq!(bench.facts().seats.panes, before.seats.panes, "no pane");
    said.names(&[text(&tree), BRANCH, "ae worktree gc"]);
    let command = bench.printed_command(&said);
    remove(&blocker);
    bench.typed(&command).accepted(&command);
    bench.assert_seated(WORKER, BRANCH, &head);
    let start = bench.start(WORKER, 1);
    let client = (start.side.as_str(), start.tool.as_str());
    assert_eq!(client, ("b", "codex"), "the client of {word}");
    let profile = bench.row("profile", WORKER);
    assert_eq!(profile.as_deref(), Some("solx"), "the profile of {word}");
    // Words behind the command on its line would be a task of their own.
    for opening in bench.openings(WORKER) {
        assert_eq!(opening.get_str("summary"), Some(TASK), "{command}");
    }
}

/// Ruling 6b: the launch fails and the pane cannot be removed, so the seat is kept. The existing
/// text for that case applies. A second worker for the same tree would be wrong advice.
#[test]
fn a_kept_seat_gets_no_dir_command() {
    if skip() {
        return;
    }
    let bench = Bench::new("swkept");
    let head = bench.sha("HEAD");
    write(
        &bench.dir().join("messages"),
        "a file where the task belongs",
    );
    crate::refusal_rig::refuse_kill_pane(&|args: &[&str]| bench.rig.tmux(args));
    let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
    said.failed("a pane that stays");
    let tree = bench.tree(WORKER);
    bench.assert_tree(&tree, BRANCH, &head);
    let recorded = bench.row("work_dir", WORKER);
    assert_eq!(recorded.as_deref(), Some(text(&tree)), "the kept seat");
    said.names(&[text(&tree), BRANCH, "The seat is kept"]);
    assert!(!said.text().contains("--dir"), "no advice: {said:?}");
}

// ---- g: two spawns at the same time ----------------------------------------------------------

/// Ruling 7: one worker name, two branches. The first spawn holds the reserved directory, so the
/// second refuses and touches nothing. It answers while the first still waits in git, so no lock
/// of the session covers git. Then the first goes on as if it had been alone.
#[test]
fn of_two_spawns_with_one_name_the_directory_decides() {
    if skip() {
        return;
    }
    let bench = Bench::new("swonename");
    let head = bench.sha("HEAD");
    let first = bench.held(WORKER, "first");
    let tree = bench.tree(WORKER);
    assert!(tree.is_dir(), "the directory is reserved in front of git");
    let before = bench.facts();
    let said = bench.spawn(WORKER, &["--worktree", "second"]);
    bench.assert_refused("the second spawn", &said, &before);
    said.names(&[text(&tree)]);
    bench.let_go(first).accepted("the first spawn");
    bench.assert_seated(WORKER, "first", &head);
}

/// Ruling 7: two worker names, one branch. Both spawns have passed the checks when git decides. The
/// loser removes its own empty directory, and nothing of the winner changes.
#[test]
fn of_two_spawns_with_one_branch_git_decides() {
    if skip() {
        return;
    }
    let bench = Bench::new("swonebranch");
    let head = bench.sha("HEAD");
    let late = bench.held("late", BRANCH);
    let place = bench.tree("late");
    assert!(place.is_dir(), "the directory is reserved in front of git");
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("the spawn that reaches git first");
    bench.assert_seated(WORKER, BRANCH, &head);
    let mut before = bench.facts();
    let said = bench.let_go(late);
    bench.assert_no_seat("the late spawn", &said, &before);
    before
        .disk
        .names
        .retain(|name| !name.ends_with("/project-wt/late"));
    assert_eq!(bench.facts().disk, before.disk, "only its own directory");
    said.names(&[BRANCH]);
    assert!(!said.text().contains("--dir"), "no advice: {said:?}");
}

// ---- h: afterwards ---------------------------------------------------------------------------

/// Ruling 1: retire and `ae worktree gc` treat the tree like one that the user made and gave to
/// the worker with `--dir`, before its work is merged and after it.
#[test]
fn retire_and_the_cleanup_listing_treat_the_tree_like_a_given_one() {
    if skip() {
        return;
    }
    let bench = Bench::new("swretire");
    let head = bench.sha("HEAD");
    let both = ["alpha", "gamma"];
    bench
        .spawn_from_shell("alpha", &["--worktree", "alpha"])
        .accepted("a tree of its own");
    bench.assert_seated("alpha", "alpha", &head);
    let given = bench.tree("gamma");
    let add = ["worktree", "add", "-q", "-b", "gamma", text(&given)];
    git_in(&bench.repo, &add);
    bench
        .spawn_from_shell("gamma", &["--dir", text(&given)])
        .accepted("a given tree");
    // The listing row of the tree, and then the answer to a retire of its worker.
    let judged = |name: &str| {
        let listed = run(bench.public(&["worktree", "gc"]).current_dir(&bench.repo));
        listed.accepted("the cleanup listing");
        let tree = bench.tree(name);
        let row = listed.out.lines().find(|line| line.ends_with(text(&tree)));
        let row: Vec<&str> = row.unwrap_or_default().split_whitespace().collect();
        let pane = bench.pane(name);
        let said = run(bench.shell("retire").arg(name));
        let answer = format!("{}\n{:?}\n{}", row.join(" "), said.code, said.text());
        answer.replace(name, "<name>").replace(&pane, "<pane>")
    };
    for name in both {
        commit(&bench.tree(name), &format!("{name}.txt"), name);
    }
    let [own, twin] = both.map(judged);
    assert!(twin.contains("still owns worktree"), "SETUP: {twin}");
    assert_eq!(own, twin, "work that is not merged");
    for name in both {
        git_in(&bench.repo, &["merge", "-q", "--no-edit", name]);
    }
    let [own, twin] = both.map(judged);
    assert!(twin.contains("Some(0)"), "SETUP: it retires: {twin}");
    assert_eq!(own, twin, "merged work");
    assert_eq!(bench.slot("alpha"), None, "the seat is free");
    assert!(bench.tree("alpha").is_dir(), "a retire removes no tree");
}

/// A retire that is refused for owed replies leaves the seat where it is, so it says nothing about
/// a tree that was left. The retire that goes ahead still says it, before everything else.
#[test]
fn only_a_retire_that_goes_ahead_reports_the_tree_it_leaves() {
    if skip() {
        return;
    }
    let bench = Bench::new("swowed");
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("a worker that owes the lead a reply");
    let retire = |tail: &[&str]| run(bench.lead("retire").arg(WORKER).args(tail));
    let refused = retire(&[]);
    refused.failed("a retire with an owed reply");
    let owes = format!("Error: '{WORKER}' owes tracked replies; nothing was retired.");
    assert!(refused.err.contains(&owes), "the refusal: {refused:?}");
    let left = format!(
        "note: '{WORKER}' left worktree {} ",
        text(&bench.tree(WORKER))
    );
    let done = retire(&["--drop-owed", "not needed"]);
    done.accepted("a retire that drops the owed reply");
    assert!(done.err.starts_with(&left), "the note: {done:?}");
    assert_eq!(refused.err.lines().next(), Some(owes.as_str()), "no note");
}

/// The tree of a retired worker stays, so its name is not free for a new tree. The refusal says
/// which two ways lead on.
#[test]
fn a_tree_that_git_lists_already_names_the_ways_on() {
    if skip() {
        return;
    }
    let bench = Bench::new("swlisted");
    bench
        .spawn_from_shell(WORKER, &["--worktree", BRANCH])
        .accepted("the first tree");
    run(bench.shell("retire").arg(WORKER)).accepted("SETUP: the seat is free again");
    let before = bench.facts();
    let said = bench.spawn_from_shell(WORKER, &["--worktree", "feat/two"]);
    bench.assert_refused("a tree that git lists already", &said, &before);
    let listed = format!("Git already lists {}.", text(&bench.tree(WORKER)));
    said.names(&[&listed]);
    said.names(&["another name", "ae worktree gc"]);
}

// ---- i: added after the review of the product ------------------------------------------------
// The oracle of these four tests is rulings 1 to 4 on that review, also of 28 December 2026.

/// Review ruling 1: what ae refuses to every spawn, it refuses to this one before any effect, too.
/// Each row is asked without the option first, and both answers name the same reason.
#[test]
fn a_refusal_that_every_spawn_gets_comes_before_the_tree() {
    if skip() {
        return;
    }
    let trees: [&[&str]; 2] = [&[], &["--worktree", BRANCH]];
    let bench = Bench::new("swalways");
    let blocks = bench.rig.home.join("vendorblock");
    make_dir(&blocks);
    let blocked = "version=1\ntool=codex\nclient=cx-work\nsince=1\nkind=account\nseat=fixture\n\
                   reason=synthetic quota\n";
    write(&blocks.join("client-cx-work.rec"), blocked);
    let before = bench.facts();
    let table: [(&str, &[&str], &str); 5] = [
        ("nosuch", &[], "not defined"),
        ("solx@cc-work", &[], "not an approved pair"),
        ("nosuch:fable-5-2:high", &[], "unknown client"),
        ("fablex", &["--fast"], "sets a service tier"),
        ("solx@cx-work", &[], "synthetic quota"),
    ];
    for (word, tier, reason) in table {
        for tree in trees {
            let options = [tier, tree].concat();
            let said = run(&mut request(bench.lead("spawn"), WORKER, word, &options));
            bench.assert_refused(&format!("{word} {options:?}"), &said, &before);
            said.names(&[reason]);
        }
    }
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("the same request with a profile that can start");
    bench.assert_seated(WORKER, BRANCH, &bench.sha("HEAD"));

    let bench = Bench::new("swstopped");
    let ended = bench.rig.tmux(&["kill-session", "-t", SESSION]).0;
    assert!(ended, "SETUP: the session has ended");
    let before = bench.facts();
    for tree in trees {
        let said = bench.spawn_from_shell(WORKER, tree);
        bench.assert_refused("a session that does not run", &said, &before);
        said.names(&["not running"]);
    }
}

/// Review ruling 2: the printed command belongs to the core that prints it. The shell here finds
/// another `ae`, as next to an installed release, and the command still works.
#[test]
fn the_printed_command_works_where_ae_is_another_core() {
    if skip() {
        return;
    }
    let bench = Bench::new("swanother");
    let head = bench.sha("HEAD");
    let blocker = bench.dir().join("messages");
    write(&blocker, "a file where the task belongs");
    let said = bench.spawn(WORKER, &["--worktree", BRANCH]);
    said.failed("a task that cannot be stored");
    bench.assert_tree(&bench.tree(WORKER), BRANCH, &head);
    remove(&blocker);
    let command = bench.printed_command(&said);
    let bin = bench.rig.scratch.join("another-bin");
    make_dir(&bin);
    let another = "#!/bin/sh\necho \"another ae: $*\" >&2\nexit 1\n";
    script(&bin.join("ae"), another);
    let mut shell = helper(Path::new("/bin/sh"));
    bench.as_lead(&mut shell);
    let path = format!("{}:{}", bin.display(), shadowed_path());
    run(shell.args(["-c", &command]).env("PATH", path)).accepted(&command);
    bench.assert_seated(WORKER, BRANCH, &head);
}

/// Review ruling 3: of a long output of git the end is shown, because the reason stands there. At
/// most ten lines are shown, and one of them says that there was a cut. Its words are free.
#[test]
fn a_long_output_of_git_keeps_its_end_and_marks_the_cut() {
    if skip() {
        return;
    }
    let bench = Bench::new("swloud");
    let root = real(&bench.rig.scratch);
    let reason = "the reason is last";
    let mut answers = Vec::new();
    for (name, steps) in [("w1", 3), ("w2", 30)] {
        bench.hook(&format!(
            "i=0\nwhile [ $i -lt {steps} ]; do i=$((i + 1)); echo \"step $i\" >&2; done\n\
             echo {reason} >&2\nexit 1"
        ));
        let before = bench.facts();
        let said = bench.spawn(name, &["--worktree", name]);
        bench.assert_no_seat(name, &said, &before);
        said.names(&[reason]);
        let answer = said.text().replace(text(&root), "<root>");
        answers.push(answer.replace(name, "<name>"));
    }
    let [short, long] = &answers[..] else {
        panic!("two answers: {answers:?}");
    };
    let steps = short.lines().filter(|line| line.contains("step ")).count();
    assert_eq!(steps, 3, "a short output is shown whole: {short}");
    let words = ["Preparing worktree", "step ", reason];
    let is_git = |line: &str| words.iter().any(|word| line.contains(*word));
    // What ae says itself is the same in both answers. The rest of the long one is git's part.
    let own: Vec<&str> = short.lines().filter(|line| !is_git(line)).collect();
    let shown: Vec<&str> = long.lines().filter(|line| !own.contains(line)).collect();
    assert!(shown.len() <= 10, "at most ten lines: {shown:?}");
    let has = |end: &str| shown.iter().any(|line| line.ends_with(end));
    assert!(has("step 30") && !has("step 1"), "the end: {shown:?}");
    let last = shown.last().is_some_and(|line| line.ends_with(reason));
    assert!(last, "the reason is the last line: {shown:?}");
    let marks = shown.iter().filter(|line| !is_git(line)).count();
    assert_eq!(marks, 1, "one line marks the cut: {shown:?}");
}

/// After a failure, ae writes one line about the directory, which starts with the path, and one
/// line about the branch. No line of git starts like that. Both lines agree with the disk and with
/// git: `left` says whether the directory and the branch are still there. Git lists no tree at the
/// path, so nobody is sent to the cleanup listing.
#[track_caller]
fn assert_report(bench: &Bench, said: &Said, name: &str, branch: &str, left: (bool, bool)) {
    let tree = bench.tree(name);
    let full = format!("refs/heads/{branch}");
    let exists = git_can(&bench.repo, &["show-ref", "--verify", &full]);
    assert_eq!((tree.is_dir(), exists), left, "what is left of {name}");
    let entry = format!("worktree {}\n", text(&tree));
    assert!(!bench.trees().contains(&entry), "no tree of {name}");
    let message = said.text();
    let rests = |start: String| {
        let lines = message.lines();
        let rests = lines.filter_map(|line| line.strip_prefix(start.as_str()));
        rests.collect::<Vec<&str>>()
    };
    let places = rests(format!("{}: ", text(&tree)));
    let states = rests(format!("Branch {branch}: "));
    let ([place], [state]) = (&places[..], &states[..]) else {
        panic!("one line about the directory, one about the branch: {said:?}");
    };
    let directory = if left.0 { "remains" } else { "absent" };
    let wanted = format!("directory {directory}, unregistered");
    assert_eq!(place.trim_end_matches('.'), wanted, "{name}: {said:?}");
    if left.1 {
        assert!(state.starts_with("The branch exists."), "{name}: {said:?}");
    } else {
        assert_eq!(*state, "Git did not find the branch.", "{name}: {said:?}");
    }
    if left == (false, true) {
        let ways = ["another branch name", "remove this branch"];
        let both = ways.iter().all(|way| state.contains(*way));
        assert!(both, "{name}: both ways out {ways:?}: {said:?}");
    }
    let listing = message.contains("ae worktree gc");
    assert!(!listing, "{name}: there is no tree to judge: {said:?}");
}

/// Review ruling 4: the text says what is left. A required filter is not installed, so git removes
/// the directory and keeps the new branch. The name of the branch is in conflict with another one,
/// so nothing is left. The same with a file in the reserved directory leaves the directory. With a
/// free name, git makes the branch before it refuses the directory, so both are left.
#[test]
fn a_failure_that_leaves_no_tree_says_what_is_left() {
    if skip() {
        return;
    }
    let bench = Bench::new("swfilter");
    let repo = &bench.repo;
    git_in(repo, &["config", "filter.gone.clean", "cat"]);
    commit(repo, ".gitattributes", "*.bin filter=gone\n");
    commit(repo, "data.bin", "data\n");
    git_in(repo, &["config", "filter.gone.smudge", "no-such-filter"]);
    git_in(repo, &["config", "filter.gone.required", "true"]);
    git_in(repo, &["branch", "wide"]);
    for (name, branch, mode, left) in [
        (WORKER, BRANCH, "pass", (false, true)),
        ("second", "wide/one", "pass", (false, false)),
        ("third", "wide/two", "fill", (true, false)),
        ("fourth", "free", "fill", (true, true)),
    ] {
        let before = bench.facts();
        let said = run(&mut bench.shimmed(mode, name, &["--worktree", branch]));
        bench.assert_no_seat(name, &said, &before);
        assert_report(&bench, &said, name, branch, left);
    }
    git_in(repo, &["config", "filter.gone.smudge", "cat"]);
    git_in(repo, &["branch", "-d", BRANCH]);
    bench
        .spawn(WORKER, &["--worktree", BRANCH])
        .accepted("the first request after the repair");
    bench.assert_seated(WORKER, BRANCH, &bench.sha("HEAD"));
}

// ---- j: a stale remote default is no silent base ---------------------------------------------
// The oracle of these tests is rules 1 to 5 for the base of a new tree, 28 December 2026, and real
// git. The words of the refusal are free. Its facts and its two options are not.

/// Run git calls that are written as one text.
fn git_steps(at: &Path, steps: &str) {
    for step in steps.split("; ").filter(|step| !step.is_empty()) {
        git_in(at, &step.split(' ').collect::<Vec<_>>());
    }
}

/// A clone whose `main` is 0 ahead and 2 behind: it has fetched two later commits of the server,
/// which are on `main` and on `other`.
fn late_clone(work: &Path) -> PathBuf {
    let (server, repo) = (work.join("server"), work.join("project"));
    repository(&server);
    git_in(work, &["clone", "-q", text(&server), text(&repo)]);
    commit(&server, "a.txt", "three\n");
    commit(&server, "a.txt", "four\n");
    git_steps(&server, "branch other");
    git_steps(&repo, "fetch -q");
    repo
}

fn late_session(tag: &str) -> Bench {
    Bench::prepared(tag, "--local", |work| {
        let repo = late_clone(work);
        (repo.clone(), repo)
    })
}

/// The spawn refuses before any effect. The message has `names`, both commits and both counts, and
/// not the task. It offers two bases: `HEAD` and the one that this returns.
#[track_caller]
fn assert_stale(bench: &Bench, said: &Said, before: &Facts, names: &[&str], late: &str) -> String {
    bench.assert_refused("a stale default", said, before);
    said.names(names);
    let message = said.text();
    for side in ["HEAD", "@{upstream}"] {
        let id = git_in(&bench.rig.project, &["rev-parse", side]);
        assert!(message.contains(&id[..7]), "{side} is {id}: {said:?}");
    }
    let words: Vec<&str> = message.split(|c: char| !c.is_alphanumeric()).collect();
    for word in ["0", "ahead", late, "behind"] {
        assert!(words.contains(&word), "the message counts {word}: {said:?}");
    }
    assert!(!message.contains(TASK), "the task is not shown: {said:?}");
    let offers = message.split("--base ").skip(1);
    let offers: Vec<&str> = offers.filter_map(|o| o.split_whitespace().next()).collect();
    match offers[..] {
        ["HEAD", other] | [other, "HEAD"] => other.to_owned(),
        _ => panic!("two bases, and one is HEAD: {offers:?} in {said:?}"),
    }
}

/// In a real shell, the lead puts a printed option in front of the task. It works.
#[track_caller]
fn retry(bench: &Bench, name: &str, offer: &str, base: &str) {
    let own = bench.dir().join("spawn").display().to_string();
    let words = format!("{name} --using solx --worktree {name} --base {offer} -- '{TASK}'");
    let mut shell = helper(Path::new("/bin/sh"));
    bench.as_lead(&mut shell);
    run(shell.args(["-c", &format!("exec '{own}' {words}")])).accepted(offer);
    bench.assert_seated(name, name, base);
}

/// Rules 1 to 3: the upstream decides, not the name of a branch or a remote. The default is offered
/// by its short name. While another ref has that name, its full id is offered, and that line says
/// why. A shell reads an unusual name back, and one that could act on a terminal is not shown raw.
#[test]
fn a_stale_default_refuses_before_any_effect_and_both_ways_out_work() {
    if skip() {
        return;
    }
    let bench = late_session("swstale");
    let (own, default) = (bench.sha("HEAD"), bench.sha("origin/main"));
    let odd = ["it's;$HOME&x", "\u{9b}31mred\u{202e}"].map(|name| {
        let track = format!("branch -m {name}; branch -qu hub/{name}");
        format!("update-ref refs/remotes/hub/{name} {default}; remote set-head hub {name}; {track}")
    });
    let topic = "checkout -qb topic; branch -qu origin/main; tag topic HEAD~1";
    let hub = "remote rename origin hub";
    let branch = "tag -d hub/main; branch -q --no-track hub/main HEAD~1";
    let mut usual = String::new();
    for (name, kind, names, steps) in [
        ("w0", "short", ["main", "origin/main"], ""),
        ("w1", "short", ["topic", "origin/main"], topic),
        ("w2", "short", ["topic", "hub/main"], hub),
        ("w3", "shadow", ["topic", "hub/main"], "tag hub/main HEAD~1"),
        ("w4", "shadow", ["topic", "hub/main"], branch),
        ("w5", "quoted", ["0", "2"], odd[0].as_str()),
        ("w6", "hidden", ["0", "2"], odd[1].as_str()),
    ] {
        git_steps(&bench.repo, steps);
        let before = bench.facts();
        let said = bench.spawn(name, &["--worktree", name]);
        let offer = assert_stale(&bench, &said, &before, &names, "2");
        let (message, option) = (said.text(), format!("--base {offer}"));
        assert!(!message.contains('\u{202e}'), "raw: {said:?}");
        let line = message.lines().find(|line| line.contains(&option));
        let line = line.unwrap_or_default().replace(&offer, "<default>");
        if kind == "short" {
            assert_eq!(offer, names[1], "{said:?}");
            usual = line;
        } else if kind == "hidden" {
            assert_eq!(offer, default, "the full id: {said:?}");
        } else if kind == "shadow" {
            assert_eq!(offer, default, "the full id: {said:?}");
            let mut more = line.split(' ').filter(|word| !usual.contains(word));
            let why = more.any(|word| word.contains("ref") || word.contains("name"));
            assert!(why, "the line says that another ref has the name: {said:?}");
        }
        retry(&bench, name, &offer, &default);
    }
    retry(&bench, "w7", "HEAD", &own);
}

/// Rule 2: the session's directory decides, here a subdirectory of a linked tree. The main worktree
/// is up to date, and later it is the stale one. Rule 1: no place is looked at before the refusal.
#[test]
fn the_checkout_of_the_session_decides_whether_the_default_is_stale() {
    if skip() {
        return;
    }
    let bench = Bench::prepared("swlate", "--local", |work| {
        let (repo, linked) = (late_clone(work), work.join("elsewhere/linked"));
        git_steps(&repo, "merge -q --ff-only origin/main; branch topic HEAD~3");
        git_in(&repo, &["worktree", "add", "-q", text(&linked), "topic"]);
        git_steps(&linked, "branch -qu origin/main");
        make_dir(&linked.join("sub"));
        (repo, linked.join("sub"))
    });
    let oldest = bench.sha("topic");
    write(&bench.beside(), "own");
    let before = bench.facts();
    let said = bench.spawn("w0", &["--worktree", "w0"]);
    assert_stale(&bench, &said, &before, &["topic", "origin/main"], "3");
    remove(&bench.beside());
    retry(&bench, "w0", "HEAD", &oldest);
    git_steps(&bench.repo, "reset -q --hard HEAD~2");
    git_steps(&bench.rig.project, "branch --unset-upstream");
    let said = bench.spawn("w1", &["--worktree", "w1"]);
    said.accepted("only the main worktree is stale");
    bench.assert_seated("w1", "w1", &oldest);
}

/// Rule 4: a base without the whole proof is taken as before, and nothing is said about it. Each
/// row has git's own summary of the branch. CONTROL: green before and after the change.
#[test]
fn a_base_that_is_not_proven_stale_is_taken_in_silence() {
    if skip() {
        return;
    }
    let bench = late_session("swquiet");
    let own = bench.sha("HEAD");
    let table = "local|checkout -qb local
        other...origin/other [behind 2]|checkout -qb other; branch -qu origin/other
        equal...origin/main|checkout -qb equal origin/main
        more...origin/main [ahead 1]|checkout -qb more origin/main; commit -qm own --allow-empty
        fork...origin/main [ahead 1, behind 2]|checkout -qb fork; branch -qu origin/main; commit -qm own --allow-empty
        HEAD (no branch)|
        near...newer [behind 2]|branch -q newer origin/main; checkout -qb near; branch -qu newer
        blind...origin/main [behind 2]|checkout -qb blind; branch -qu origin/main; remote set-head origin -d
        lost...origin/main [gone]|remote set-head origin main; checkout -qb lost; branch -qu origin/main; update-ref -d refs/remotes/origin/main";
    let mut answers = Vec::new();
    for (at, row) in table.lines().enumerate() {
        let (state, steps) = row.trim().split_once('|').unwrap_or_default();
        git_steps(&bench.repo, &format!("checkout -q --detach {own}; {steps}"));
        let status = git_in(&bench.repo, &["status", "--porcelain", "--branch"]);
        assert_eq!(status, format!("## {state}"), "SETUP");
        let (name, head) = (format!("w{at}"), bench.sha("HEAD"));
        let said = bench.spawn(&name, &["--worktree", &name]);
        said.accepted(state);
        bench.assert_seated(&name, &name, &head);
        let answer = bench.blank(&name, &said.text()).replace(&name, "<name>");
        let answer = answer.replace(&bench.pane(&name), "<pane>");
        answers.push(answer.replace(&head, "<commit>"));
        assert_eq!(answers.last(), answers.first(), "silent: {state}");
    }
}

/// Rule 1: in a stale session the earlier refusals keep their place, and a spawn that names its
/// base or its directory, or has no tree, works. The caller gets no receipt without `--worktree`,
/// also for a linked tree. CONTROL: green before and after the change.
#[test]
fn a_stale_session_changes_no_other_answer() {
    if skip() {
        return;
    }
    let bench = late_session("swothers");
    let (own, listed) = (bench.sha("HEAD"), bench.tree("listed"));
    let listed = text(&listed);
    git_steps(&bench.repo, "branch taken HEAD~1; branch by-hand");
    git_in(&bench.repo, &["worktree", "add", "-q", listed, "by-hand"]);
    let before = bench.facts();
    let open = read(&bench.rig.config);
    for (name, branch, reason) in [
        (WORKER, "taken", "taken"),
        ("listed", BRANCH, listed),
        (WORKER, BRANCH, WAY_OUT),
    ] {
        if reason == WAY_OUT {
            write(&bench.rig.config, &edit_once(&open, SWITCH, ""));
        }
        let said = bench.spawn(name, &["--worktree", branch]);
        bench.assert_refused(reason, &said, &before);
        said.names(&[reason]);
        assert!(!said.text().contains("--base"), "{reason}: {said:?}");
    }
    write(&bench.rig.config, &open);
    let said = bench.spawn("plain", &[]);
    said.accepted("no tree");
    bench.assert_stdout(&said, "plain", "");
    assert_eq!(bench.start("plain", 1).cwd, text(&bench.repo));
    let said = bench.spawn("given", &["--dir", listed]);
    said.accepted("--dir");
    bench.assert_stdout(&said, "given", "");
    assert_eq!(bench.start("given", 1).cwd, listed);
    retry(&bench, WORKER, "main", &own);
}

/// Rules 2 and 4: one answer of git at a time is no proof: a call that fails although it printed
/// its answer, a count that is no positive number, and a branch that moves behind the pinned
/// commit. The refusal itself fetches nothing, not even lazily, and compares no patches.
#[test]
fn evidence_that_git_does_not_confirm_refuses_nobody() {
    if skip() {
        return;
    }
    let bench = late_session("swdoubt");
    let (own, default) = (bench.sha("HEAD"), bench.sha("origin/main"));
    let spawn = |name: &str, verbs: &str, act: &str| {
        let last = "exec { $git } $git, @ARGV";
        let step = format!("if (grep {{ /\\A(?:{verbs})\\z/ }} @ARGV) {{ {act} }}\n{last}");
        let shim = bench.rig.scratch.join("git-bin-git");
        script(&shim, &edit_once(GIT_SHIM, last, &step));
        run(&mut bench.shimmed("pass", name, &["--worktree", name]))
    };
    let before = bench.facts();
    let lazy = "note('lazy', $ENV{GIT_NO_LAZY_FETCH} // 'unset');";
    let said = spawn(WORKER, "rev-list|merge-base", lazy);
    assert_stale(&bench, &said, &before, &["main", "origin/main"], "2");
    let noted = read(&bench.note("lazy"));
    assert!(noted.lines().all(|value| value == "1"), "lazy: {noted}");
    let calls = bench.calls().concat();
    for forbidden in ["fetch", "pull", "ls-remote", "cherry"] {
        assert!(!calls.iter().any(|word| word == forbidden), "{calls:?}");
    }
    let fails = "system($git, @ARGV); exit 1;";
    let moves = "system($git, '-C', $repo, 'update-ref', 'refs/heads/main', 'origin/main');";
    for (name, verb, act) in [
        ("w0", "rev-list", fails),
        ("w1", "rev-list", r#"print "0\n"; exit 0;"#),
        ("w2", "rev-list", r#"print "2x\n"; exit 0;"#),
        ("w3", "merge-base", "exit 128;"),
        ("w4", "for-each-ref", fails),
        ("w5", "symbolic-ref", fails),
        ("w6", "for-each-ref", moves),
    ] {
        let said = spawn(name, verb, act);
        said.accepted(&format!("{verb}: {act}"));
        assert!(!said.text().contains("--base"), "{verb}: {act}: {said:?}");
        bench.assert_seated(name, name, &own);
    }
    assert_eq!(bench.sha("main"), default, "SETUP: the branch moved");
}
