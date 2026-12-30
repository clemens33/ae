//! Acceptance of `ae fleet run` and `ae fleet status`, written before the product from the
//! rulings 1 to 26 of the slice. Grok and Antigravity follow the rulings of 28 December 2026 for
//! the slice with four providers.
//!
//! Black box: a cell calls the built `ae` in a private HOME with an environment of its own, and
//! four fake clients named `claude`, `codex`, `grok` and `agy` stand in for the real ones. A fake
//! logs its start and its end, keeps the prompt that it was given and does what the cell planned
//! for the first word of that prompt. No cell reaches a model, a login, a network or a tmux server.
//!
//! Every call also proves that nothing outlives it. Descriptor 9 of a run is the write end of a
//! FIFO that every descendant inherits, so the reader sees the end of file only when the runner,
//! its guard and all children are gone.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance fixtures own their private HOME, config and fake clients"
)]

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use super::cli::{OwnedChild, OwnedScratch, byte_tree, helper, mkfifo, shadowed_path};

const AE: &str = env!("CARGO_BIN_EXE_ae");
/// The longest a call may take before its cell gives up.
const LIMIT: Duration = Duration::from_secs(50);
/// Ruling 18: what may pass until a child that ignores TERM is gone.
const STUBBORN: Duration = Duration::from_secs(12);
const MIB: usize = 1_048_576;
/// The statuses in the order of the summary line.
const STATUSES: [&str; 5] = ["ok", "failed", "timeout", "limit", "skipped"];

/// All fake clients. A plan is a directory with `out`, `err` and `code`, or with `run`, a piece
/// of shell. It belongs to an account (`block/`), to the nth start for a word (`plan/WORD/N`) or
/// to a word (`plan/WORD`); without one the fake answers. Every wait is bounded.
///
/// Grok and Antigravity take a prompt from stdin only in the form that was measured with grok
/// 1.0.116 and agy 1.6.4: Grok behind a bare `-p` as its last word, Antigravity without a `-p` and
/// with a server of its own.
const FAKE: &str = r#"#!/bin/sh
root='@ROOT@'
ae='@AE@'
tool=${0##*/}
job=${PWD##*/}
case $tool in
claude) account=${CLAUDE_CONFIG_DIR-} ;;
codex) account=${CODEX_HOME-} ;;
*) account= ;;
esac
nth=1
while [ -e "$root/seen/$job.$nth" ]; do nth=$((nth + 1)); done
prompt=$root/seen/$job.$nth
: >"$prompt"
printf 'S\t%s\t%s\t%s\t%s\n' "$job" "$tool" "${account##*/}" "$*" >>"$root/log"
stop=
last=
own=
for word in "$@"; do
    last=$word
    case $tool:$word in
    agy:-p | agy:--print | agy:--print=* | agy:--prompt | agy:--prompt=*) stop="$word reads no stdin" ;;
    agy:--no-server) own=yes ;;
    esac
done
[ "$tool:$own" != agy: ] || stop='joined a shared server'
[ "$tool" != grok ] || [ "$last" = -p ] || stop='no prompt'
if [ -n "$stop" ]; then
    printf '%s\n' "$stop" >&2
    printf 'E\t%s\n' "$job" >>"$root/log"
    exit 2
fi
store=${account##*/}
act=$root/block/$tool-${store:-default}
[ -e "$act/deaf" ] || cat >"$prompt"
first=
IFS= read -r first <"$prompt"
key=${first%% *}
[ -d "$act" ] || act=$root/plan/$key/$nth
[ -d "$act" ] || act=$root/plan/$key
[ -e "$root/gate" ] && . "$root/gate"
[ -e "$act/run" ] && . "$act/run"
if [ -e "$act/code" ]; then
    cat "$act/err" >&2
    cat "$act/out"
    read -r code <"$act/code"
    printf 'E\t%s\n' "$job" >>"$root/log"
    exit "$code"
fi
case $first in '' | *[!A-Za-z0-9\ _-]*) first=odd ;; esac
if [ "$tool" = claude ]; then
    printf '{"type":"result","subtype":"success","is_error":false,"result":"%s"}\n' "$tool answers $first"
else
    printf '%s\n' "$tool answers $first"
fi
printf 'E\t%s\n' "$job" >>"$root/log"
"#;

/// The first `@WIDTH@` jobs wait for each other, so real overlap is proven, and stay a moment
/// longer, so one job too many shows up. Item 1 then waits until `@REST@` jobs have ended.
const GATE: &str = r#"
n=${job%%-*}
if [ "$n" -le @WIDTH@ ]; then
    i=0
    while [ "$(grep -c '^S' "$root/log")" -lt @WIDTH@ ] && [ $i -lt 200 ]; do
        sleep 0.05
        i=$((i + 1))
    done
    sleep 0.3
fi
if [ "$n" -eq 1 ]; then
    i=0
    while [ "$(grep -c '^E' "$root/log")" -lt @REST@ ] && [ $i -lt 400 ]; do
        sleep 0.05
        i=$((i + 1))
    done
fi
"#;

/// A grandchild that ticks for at most 30 s and dies on TERM. The client waits for a first tick.
const TICKS: &str = r#"
( i=0; while [ $i -lt 300 ]; do printf . >>"$root/ticks"; sleep 0.1; i=$((i + 1)); done ) &
i=0
while [ ! -s "$root/ticks" ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i + 1)); done
"#;
/// A client that hangs beside [`TICKS`].
const HANGS: &str = r#"
( i=0; while [ $i -lt 300 ]; do printf . >>"$root/ticks"; sleep 0.1; i=$((i + 1)); done ) &
sleep 30
"#;
/// The same with a grandchild that ignores TERM; the client itself notes the TERM and ends. A
/// first tick shows that its trap is set.
const IGNORES: &str = r#"
trap 'printf t >>"$root/termed"; exit 0' TERM
( trap '' TERM; i=0; while [ $i -lt 300 ]; do printf . >>"$root/ticks"; sleep 0.1; i=$((i + 1)); done ) &
sleep 30
"#;

const CLAUDE_LIMIT: &str = "You've hit your session limit · resets 3:45pm";
const CODEX_LIMIT: &str = "ERROR: You’ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again at 8:17 PM.\n";
const FLEET_ON: &str = "[features]\nfleet = on\n";

/// The JSON object that `claude -p --output-format json` prints; `result` is JSON text already.
fn claude(is_error: bool, result: &str) -> String {
    format!(r#"{{"type":"result","subtype":"success","is_error":{is_error},"result":"{result}"}}"#)
}

fn nap(millis: u64) {
    std::thread::sleep(Duration::from_millis(millis));
}

fn read(path: &Path) -> String {
    fs::read(path).map_or_else(
        |_| String::new(),
        |bytes| String::from_utf8_lossy(&bytes).into_owned(),
    )
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |found| found.flatten().map(|entry| entry.path()).collect(),
    )
}

/// The one file `<item>-*.<kind>` of a DIR, if it is there.
fn result(dir: &str, item: usize, kind: &str) -> Option<String> {
    let prefix = format!("{item}-");
    let mut found = entries(Path::new(dir));
    found.retain(|path| {
        path.extension().is_some_and(|extension| extension == kind)
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
    });
    assert!(found.len() < 2, "item {item} has {found:?}");
    found.pop().map(|path| read(&path))
}

/// The answer of an item without the line end after it.
fn answer(dir: &str, item: usize) -> Option<String> {
    result(dir, item, "md").map(|text| text.trim_end_matches('\n').to_owned())
}

#[derive(Debug)]
struct Row {
    item: usize,
    seat: String,
    status: String,
    client: String,
}

/// `index.tsv` in the order of the items. A header line is allowed.
fn rows(dir: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    for line in read(&Path::new(dir).join("index.tsv")).lines() {
        let cells: Vec<&str> = line.split('\t').collect();
        let [item, seat, status, seconds, client] = cells[..] else {
            panic!("a row has five fields: {line}");
        };
        let Ok(item) = item.parse::<usize>() else {
            assert!(
                rows.is_empty(),
                "only the first line may be a header: {line}"
            );
            continue;
        };
        let timed = status == "skipped" || seconds.parse::<f64>().is_ok();
        assert!(timed, "seconds: {line}");
        rows.push(Row {
            item,
            seat: seat.to_owned(),
            status: status.to_owned(),
            client: client.to_owned(),
        });
    }
    rows.sort_by_key(|row| row.item);
    rows
}

/// Whether the `ok` row of an item is complete in `index.tsv` while the run goes on.
fn recorded(dir: &str, item: usize) -> bool {
    let text = read(&Path::new(dir).join("index.tsv"));
    let whole = text.rsplit_once('\n').map_or("", |(whole, _)| whole);
    let item = item.to_string();
    whole.lines().any(|line| {
        let cells: Vec<&str> = line.split('\t').collect();
        cells.len() == 5 && cells[0] == item && cells[2] == "ok"
    })
}

fn statuses(dir: &str) -> Vec<String> {
    rows(dir).into_iter().map(|row| row.status).collect()
}

/// One start in the log of the fakes. `account` is the base name of the config directory.
struct Start {
    item: usize,
    tool: String,
    account: String,
    argv: String,
}

struct Rig {
    _scratch: OwnedScratch,
    root: PathBuf,
    calls: Cell<usize>,
}

impl Rig {
    /// A private HOME with all fakes, the seats of this file and the flag on.
    fn new(tag: &str) -> Self {
        let scratch = OwnedScratch::root("fleet", tag);
        let Ok(root) = fs::canonicalize(scratch.path()) else {
            panic!("the private root");
        };
        let rig = Self {
            _scratch: scratch,
            root,
            calls: Cell::new(0),
        };
        for dir in ["seen", "home2", "codex2", "project"] {
            assert!(fs::create_dir_all(rig.root.join(dir)).is_ok(), "{dir}");
        }
        let script = FAKE
            .replace("@ROOT@", &rig.root.display().to_string())
            .replace("@AE@", AE);
        for tool in ["claude", "codex", "grok", "agy"] {
            let name = format!("bin/{tool}");
            rig.write(&name, &script);
            let mode = fs::Permissions::from_mode(0o755);
            assert!(fs::set_permissions(rig.root.join(name), mode).is_ok());
        }
        rig.configure(FLEET_ON);
        rig
    }

    /// The global config: `features` and the seats. `opus`, `sonnet` and `sol` name no client
    /// label; `other` and `solb` name one with a config directory of its own. The profiles of Grok
    /// and Antigravity are approved for a second label. The last four run no job.
    fn configure(&self, features: &str) {
        let root = self.root.display();
        self.write(
            ".ae/config",
            &format!(
                "{features}\n[clients]\n\
                 second = {root}/bin/claude config_home={root}/home2\n\
                 cx2 = {root}/bin/codex config_home={root}/codex2\n\
                 gk2 = {root}/bin/grok\nag2 = {root}/bin/agy\n\
                 cc = claude\ncx = codex\n\n[profiles]\n\
                 opus = \"claude --model claude-opus-5-6 --effort low\"\n\
                 sonnet = \"claude --model claude-sonnet-5-6 --effort low\"\n\
                 plain = \"claude --model claude-opus-5-6\"\n\
                 high = \"CLAUDE_CODE_EFFORT_LEVEL=high claude --model claude-opus-5-6\"\n\
                 sol = \"codex -m gpt-6.2-sol -c model_reasoning_effort=low\"\n\
                 other = \"second --model claude-opus-5-6 --effort low\"\n\
                 solb = \"cx2 -m gpt-6.2-sol -c model_reasoning_effort=low\"\n\
                 grokseat = \"grok --always-approve -m grok-4.7 --effort high\"\n\
                 agyseat = \"agy --dangerously-skip-permissions --model gemini-helium-medium\"\n\
                 spark = \"muse --model muse-spark-2\"\n\
                 router = \"opencode --model opencode-go/glm-5.4\"\n\
                 pilot = \"opencode --model github-copilot/gpt-6.2-sol\"\n\
                 pro = \"gemini --model gemini-4-pro\"\n\n\
                 [client_pairs]\ngrokseat = gk2\nagyseat = ag2\n\n\
                 [roster]\nlead = opus\n\n[workspace]\nmain = lead\n"
            ),
        );
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        let parent = path.parent().map_or(Ok(()), fs::create_dir_all);
        assert!(
            parent.is_ok() && fs::write(&path, text).is_ok(),
            "write {}",
            path.display()
        );
    }

    fn path(&self, name: &str) -> String {
        self.root.join(name).display().to_string()
    }

    /// The DIR of [`Rig::start`].
    fn out(&self) -> String {
        self.path("out")
    }

    /// A file with one item per line.
    fn list(&self, name: &str, lines: &[&str]) -> String {
        self.write(name, &format!("{}\n", lines.join("\n")));
        self.path(name)
    }

    /// What a fake prints and its exit code, for `plan/WORD`, `plan/WORD/N` or `block/ACCOUNT`.
    fn act(&self, place: &str, out: &str, err: &str, code: u8) {
        self.write(&format!("{place}/out"), out);
        self.write(&format!("{place}/err"), err);
        self.write(&format!("{place}/code"), &format!("{code}\n"));
    }

    fn forget(&self, place: &str) {
        assert!(fs::remove_dir_all(self.root.join(place)).is_ok(), "{place}");
    }

    fn call(&self, words: &[&str], env: &[(&str, &str)]) -> Running {
        self.spawn(AE, words, env)
    }

    /// Start a program with these words, this environment and nothing else of the caller's. It
    /// leads a process group, as the background job of a harness does.
    fn spawn(&self, program: &str, words: &[&str], env: &[(&str, &str)]) -> Running {
        let nth = self.calls.get() + 1;
        self.calls.set(nth);
        let fifo = self.root.join(format!("alive.{nth}"));
        mkfifo(&fifo);
        let (sender, gone) = channel();
        let reader = fifo.clone();
        std::thread::spawn(move || {
            // The open waits for the run; the read ends with the last holder.
            if let Ok(mut file) = fs::File::open(reader) {
                let _ = std::io::copy(&mut file, &mut std::io::sink());
                let _ = sender.send(());
            }
        });
        let out = self.root.join(format!("stdout.{nth}"));
        let err = self.root.join(format!("stderr.{nth}"));
        let (Ok(to_out), Ok(to_err)) = (fs::File::create(&out), fs::File::create(&err)) else {
            panic!("the output files of call {nth}");
        };
        let mut command = helper(Path::new("/bin/sh"));
        command.env_clear().process_group(0);
        command
            .args(["-c", "exec 9>\"$1\"; shift; exec \"$@\"", "sh"])
            .arg(&fifo)
            .arg(program)
            .args(words)
            .env("HOME", &self.root)
            .env("AE_HOME", self.root.join(".ae"))
            .env("TMUX_TMPDIR", &self.root)
            .env("SHELL", "/bin/sh")
            .env("PATH", format!("{}:{}", self.path("bin"), shadowed_path()))
            .current_dir(self.root.join("project"))
            .stdin(Stdio::null())
            .stdout(to_out)
            .stderr(to_err);
        for (name, value) in env {
            command.env(name, value);
        }
        let Ok(child) = command.spawn() else {
            panic!("{program} starts");
        };
        Running {
            child,
            gone,
            out,
            err,
            began: Instant::now(),
        }
    }

    /// `ae fleet run` over a list with these seats into [`Rig::out`].
    fn start(&self, items: &str, using: &str, more: &[&str], env: &[(&str, &str)]) -> Running {
        let dir = self.out();
        let mut words = vec![
            "fleet", "run", "--items", items, "--using", using, "--out", &dir,
        ];
        words.extend(more);
        self.call(&words, env)
    }

    fn fleet(&self, items: &str, using: &str, more: &[&str]) -> Ended {
        self.start(items, using, more, &[]).end()
    }

    fn log(&self) -> Vec<String> {
        read(&self.root.join("log"))
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn starts(&self) -> Vec<Start> {
        let log = self.log();
        let lines = log.iter().filter_map(|line| line.strip_prefix("S\t"));
        lines
            .map(|line| {
                let cells: Vec<&str> = line.split('\t').collect();
                let [job, tool, account, argv] = cells[..] else {
                    panic!("a start has four fields: {line}");
                };
                let item = job.split('-').next().map(str::parse::<usize>);
                let Some(Ok(item)) = item else {
                    panic!("a job runs in work/<n>-<k>: {line}");
                };
                Start {
                    item,
                    tool: tool.to_owned(),
                    account: account.to_owned(),
                    argv: argv.to_owned(),
                }
            })
            .collect()
    }

    /// How often a client was started for an item.
    fn started(&self, item: usize) -> usize {
        let starts = self.starts();
        starts.iter().filter(|start| start.item == item).count()
    }

    /// How often a client was started on an account.
    fn started_on(&self, tool: &str, account: &str) -> usize {
        let starts = self.starts();
        let on = |start: &&Start| start.tool == tool && start.account == account;
        starts.iter().filter(on).count()
    }

    /// The greatest number of clients that ran at the same time.
    fn overlap(&self) -> usize {
        let (mut running, mut most) = (0_usize, 0_usize);
        for line in self.log() {
            if line.starts_with('S') {
                running += 1;
                most = most.max(running);
            } else {
                running -= 1;
            }
        }
        most
    }

    /// The prompt that the first client of an item got.
    fn prompt(&self, item: usize) -> String {
        let prefix = format!("{item}-");
        let mut found = entries(&self.root.join("seen"));
        found.retain(|path| {
            path.extension().is_some_and(|nth| nth == "1")
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        });
        let text = found.pop().map(|path| read(&path)).unwrap_or_default();
        text.strip_suffix('\n').unwrap_or(&text).to_owned()
    }

    /// Let every client note these variables, its directory and what lies in it.
    fn watch_env(&self, names: &[&str]) {
        let names = names.join(" ");
        self.write(
            "gate",
            &format!(
                "for name in {names}; do\n\
                 eval \"value=\\${{$name-UNSET}}\"\n\
                 printf '%s=%s\\n' \"$name\" \"$value\"\n\
                 done >\"$root/env.${{job%%-*}}\"\n\
                 printf 'CWD=%s\\nFILES=%s\\n' \"$PWD\" \"$(ls -A)\" >>\"$root/env.${{job%%-*}}\"\n"
            ),
        );
    }

    /// One noted value of the client of an item.
    fn noted(&self, item: usize, name: &str) -> Option<String> {
        let prefix = format!("{name}=");
        let text = read(&self.root.join(format!("env.{item}")));
        text.lines()
            .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
    }

    fn ticks(&self) -> u64 {
        fs::metadata(self.root.join("ticks")).map_or(0, |meta| meta.len())
    }

    /// The grandchild that ignores TERM lived for 5 s after the TERM that its client noted, and
    /// not much longer. Its last tick stands for the KILL, whoever sent it.
    #[track_caller]
    fn killed_after_the_grace(&self) {
        let written = |name: &str| {
            let meta = fs::metadata(self.root.join(name)).ok();
            meta.and_then(|meta| meta.modified().ok())
        };
        let (Some(term), Some(tick)) = (written("termed"), written("ticks")) else {
            panic!("the client noted no TERM");
        };
        let lived = tick.duration_since(term).unwrap_or_default();
        let grace = Duration::from_millis(4500)..Duration::from_millis(7500);
        assert!(grace.contains(&lived), "KILL came {lived:?} after TERM");
    }

    /// The grandchild was there and is gone. This also holds when it lost descriptor 9.
    #[track_caller]
    fn quiet(&self) {
        let before = self.ticks();
        assert!(before > 0, "the grandchild never ran");
        nap(400);
        assert_eq!(self.ticks(), before, "the grandchild still runs");
    }
}

struct Running {
    child: OwnedChild,
    gone: Receiver<()>,
    out: PathBuf,
    err: PathBuf,
    began: Instant,
}

impl Running {
    /// Wait until `probe` holds. The run must still be there.
    #[track_caller]
    fn until(&mut self, what: &str, probe: impl Fn() -> bool) {
        while !probe() {
            let early = self.child.try_wait().ok().flatten();
            let said = read(&self.err);
            assert!(early.is_none(), "{what}: the run ended first: {said}");
            assert!(self.began.elapsed() < LIMIT, "{what}: never: {said}");
            nap(20);
        }
    }

    /// Signal the whole group of the runner, as a terminal and a harness do. The guard and the
    /// clients have groups of their own, so they only see what the runner and its guard do.
    fn signal(&self, name: &str) {
        let group = format!("-{}", self.child.id());
        let sent = helper(Path::new("/bin/kill"))
            .args([name, "--", &group])
            .status();
        assert!(sent.is_ok_and(|status| status.success()), "kill {name}");
    }

    /// The end of the run, and then of everything that it started.
    #[track_caller]
    fn end(mut self) -> Ended {
        let code = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) if self.began.elapsed() < LIMIT => nap(20),
                _ => panic!("the run did not end: {}", read(&self.err)),
            }
        };
        let seconds = self.began.elapsed();
        let gone = self.gone.recv_timeout(STUBBORN).is_ok();
        // The guard of a stopped run speaks after the run, so its words are read last.
        let ended = Ended {
            code,
            out: read(&self.out),
            err: read(&self.err),
            seconds,
        };
        assert!(gone, "something outlived the run: {ended:?}");
        ended
    }
}

#[derive(Debug)]
struct Ended {
    code: Option<i32>,
    out: String,
    err: String,
    seconds: Duration,
}

impl Ended {
    /// The one line on stdout has these counts in the order of [`STATUSES`], each number on the
    /// same side of its word, one more number for the seconds, and DIR. Exit 0 stands for
    /// nothing but `ok`.
    #[track_caller]
    fn counts(&self, dir: &str, want: [usize; 5]) {
        assert_eq!(self.out.lines().count(), 1, "one summary line: {self:?}");
        assert!(self.out.contains(dir), "the summary names DIR: {self:?}");
        assert!(counted(&self.out, want), "the counts {want:?}: {self:?}");
        let line = self.out.replace(dir, "");
        let words = line.split(|part: char| !part.is_ascii_alphanumeric());
        let numbers = words.filter(|word| word.starts_with(|first: char| first.is_ascii_digit()));
        assert!(numbers.count() > 5, "the seconds: {self:?}");
        let clean = want[1..].iter().all(|count| *count == 0);
        assert_eq!(self.code == Some(0), clean, "the exit code: {self:?}");
    }

    /// A call that continued an earlier one: exit 0, and `index.tsv` has only `ok`. Whether its
    /// summary counts the kept items is not fixed.
    #[track_caller]
    fn completed(&self, dir: &str, jobs: usize) {
        assert_eq!(self.code, Some(0), "everything is ok: {self:?}");
        assert_eq!(statuses(dir), vec!["ok"; jobs], "{self:?}");
    }

    /// A refusal: a failing exit and a reason that holds every needle.
    #[track_caller]
    fn refused(&self, needles: &[&str]) {
        let failed = self.code.is_some_and(|code| code != 0);
        assert!(failed && !self.err.is_empty(), "refused: {self:?}");
        for needle in needles {
            assert!(self.err.contains(needle), "names {needle}: {self:?}");
        }
    }
}

/// Whether a text gives these five counts, as `ok 3` throughout or as `3 ok` throughout.
fn counted(text: &str, want: [usize; 5]) -> bool {
    let words: Vec<&str> = text
        .split(|part: char| !part.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let beside = |after: bool| {
        STATUSES.iter().zip(want).all(|(status, count)| {
            let at = words.iter().position(|word| word == status);
            let at = at.and_then(|at| {
                if after {
                    Some(at + 1)
                } else {
                    at.checked_sub(1)
                }
            });
            at.and_then(|at| words.get(at))
                .and_then(|word| word.parse::<usize>().ok())
                == Some(count)
        })
    };
    beside(true) || beside(false)
}

/// The control, green without the product: a fake logs and answers, its survivor holds the FIFO
/// and ticks on, and a signal to the group ends it.
#[test]
fn the_rig_sees_a_survivor() {
    let rig = Rig::new("f0");
    rig.write("plan/leaves/run", TICKS);
    let work = rig.path("1-1");
    let script = "mkdir \"$1\" && cd \"$1\" && printf leaves | claude -p";
    let mut run = rig.spawn("/bin/sh", &["-c", script, "sh", &work], &[]);
    let code = run.child.wait().ok().and_then(|status| status.code());
    assert_eq!(code, Some(0), "{}", read(&run.err));
    assert_eq!(
        read(&run.out).trim(),
        claude(false, "claude answers leaves")
    );
    assert_eq!((rig.started_on("claude", ""), rig.overlap()), (1, 1));
    assert_eq!(rig.prompt(1), "leaves");
    let early = run.gone.recv_timeout(Duration::from_millis(500));
    assert!(early.is_err(), "a survivor holds the FIFO");
    run.signal("-TERM");
    assert!(run.gone.recv_timeout(STUBBORN).is_ok(), "nobody is left");
    rig.quiet();
}

// ---- the call -------------------------------------------------------------------------------

#[test]
fn the_flag_is_off_by_default_and_the_refusal_names_the_switch() {
    let rig = Rig::new("f1");
    let items = rig.list("items", &["topic-1"]);
    // The flag is global: a project cannot switch it on.
    rig.write("project/.ae/config", FLEET_ON);
    for features in ["", "[features]\nfleet = off\n"] {
        rig.configure(features);
        let ended = rig.fleet(&items, "opus", &[]);
        ended.refused(&["ae features fleet on"]);
        assert!(!Path::new(&rig.out()).exists(), "no DIR: {ended:?}");
    }
    assert_eq!(rig.starts().len(), 0, "no client started");
    rig.configure(FLEET_ON);
    let ended = rig.fleet(&items, "opus", &[]);
    ended.counts(&rig.out(), [1, 0, 0, 0, 0]);
    assert!(
        ae::entry::name_is_routed_verb("fleet"),
        "no session can take the name of the command"
    );
}

#[test]
fn a_bad_call_starts_nothing_and_says_why() {
    let rig = Rig::new("f2");
    let dir = rig.out();
    let good = rig.list("good", &["topic-1", "topic-2"]);
    let single = rig.list("single", &["topic-1"]);
    let full = rig.list("full", &vec!["topic"; 4096]);
    let long = rig.list("long", &vec!["topic"; 4097]);
    let blank = rig.list("blank", &["", ""]);
    let missing = rig.path("no-such-list");

    let over = rig.fleet(&long, "opus", &[]);
    over.refused(&[]);
    assert!(over.err.replace(',', "").contains("4096"), "{over:?}");
    // 4,096 lines are allowed: here the seat is the reason.
    rig.fleet(&full, "opus,nosuch", &[]).refused(&["nosuch"]);
    // Every seat is checked, also one that no item would reach.
    rig.fleet(&single, "opus,nosuch", &[]).refused(&["nosuch"]);
    // Muse, OpenCode with any provider behind it, and the client of Gemini run no job.
    for (seat, harness) in [
        ("spark", "muse"),
        ("router", "opencode"),
        ("pilot", "opencode"),
        ("pro", "gemini"),
    ] {
        rig.fleet(&good, &format!("opus,{seat}"), &[])
            .refused(&[harness]);
    }
    let composed = "opus,cc:claude-opus-5-6:low";
    let refused = rig.fleet(&good, composed, &[]);
    refused.refused(&["ae features compose on"]);
    rig.fleet(&blank, "opus", &[]).refused(&[]);
    rig.fleet(&missing, "opus", &[]).refused(&["no-such-list"]);
    let template = rig.path("no-such-prompt");
    rig.fleet(&good, "opus", &["--prompt", &template])
        .refused(&["no-such-prompt"]);
    for jobs in ["0", "101", "many"] {
        rig.fleet(&good, "opus", &["--jobs", jobs])
            .refused(&["--jobs"]);
    }
    let whole = [["--items", &good], ["--using", "opus"], ["--out", &dir]];
    for (left_out, [flag, _]) in whole.iter().enumerate() {
        let mut words = vec!["fleet", "run"];
        for (at, pair) in whole.iter().enumerate() {
            if at != left_out {
                words.extend(pair);
            }
        }
        rig.call(&words, &[]).end().refused(&[flag]);
    }
    assert_eq!(rig.starts().len(), 0, "no client started");

    // Nothing that a refusal left behind stands in the way.
    rig.fleet(&good, "opus", &[]).counts(&dir, [2, 0, 0, 0, 0]);
}

#[test]
fn a_prompt_that_claude_would_read_as_a_command_is_refused() {
    let rig = Rig::new("f3");
    let slash = rig.list("slash", &["topic-1", "  /config verbose=true"]);
    let bare = rig.list("bare", &["{item}"]);
    let templated = ["--prompt", bare.as_str()];
    for more in [&templated[..0], &templated[..]] {
        let ended = rig.fleet(&slash, "opus", more);
        ended.refused(&["--prompt"]);
        let named = ended.err.contains("/config") || ended.err.contains('2');
        assert!(named, "names the item: {ended:?}");
    }
    assert_eq!(rig.starts().len(), 0, "no client started");

    // Words before the item are the way out, and Codex has no such commands.
    rig.write("words", "Explain this: {item}\n");
    let words = rig.path("words");
    let ended = rig.fleet(&slash, "opus", &["--prompt", &words]);
    ended.counts(&rig.out(), [2, 0, 0, 0, 0]);
    assert_eq!(rig.prompt(2), "Explain this:   /config verbose=true");
    let dir = rig.path("codex");
    let call = [
        "fleet", "run", "--items", &slash, "--using", "sol", "--out", &dir,
    ];
    rig.call(&call, &[]).end().counts(&dir, [2, 0, 0, 0, 0]);
}

#[test]
fn more_jobs_than_cores_give_one_warning_with_the_memory_per_agent() {
    let rig = Rig::new("f4");
    let items = rig.list("items", &["topic-1", "topic-2"]);
    let warnings = |ended: &Ended| {
        let lines = ended.err.lines();
        lines.filter(|line| line.contains("250 MiB")).count()
    };
    let calm = rig.fleet(&items, "opus", &["--jobs", "1"]);
    calm.counts(&rig.out(), [2, 0, 0, 0, 0]);
    assert_eq!(warnings(&calm), 0, "{calm:?}");
    let dir = rig.path("wide");
    let argv = [
        "fleet", "run", "--items", &items, "--using", "opus", "--jobs", "100", "--out", &dir,
    ];
    let wide = rig.call(&argv, &[]).end();
    wide.counts(&dir, [2, 0, 0, 0, 0]);
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    assert_eq!(warnings(&wide), usize::from(cores < 100), "{wide:?}");
}

// ---- the pool -------------------------------------------------------------------------------

/// 100 items for two seats: 100 different answers, real overlap and never more than `width`.
fn hundred(tag: &str, width: usize) {
    let rig = Rig::new(tag);
    let dir = rig.out();
    let topics: Vec<String> = (1..=100).map(|n| format!("topic-{n}")).collect();
    let lines: Vec<&str> = topics.iter().map(String::as_str).collect();
    let items = rig.list("items", &lines);
    let (jobs, rest) = (width.to_string(), if width == 1 { "0" } else { "99" });
    rig.write(
        "gate",
        &GATE.replace("@WIDTH@", &jobs).replace("@REST@", rest),
    );

    let ended = rig.fleet(&items, "opus,sol", &["--jobs", &jobs]);
    ended.counts(&dir, [100, 0, 0, 0, 0]);
    let index = rows(&dir);
    assert_eq!(index.len(), 100, "one row per item");
    let mut answers = BTreeSet::new();
    for (n, row) in (1..).zip(&index) {
        // The items go round over the seats.
        let odd = n % 2 == 1;
        let (seat, tool) = if odd {
            ("opus", "claude")
        } else {
            ("sol", "codex")
        };
        assert_eq!((row.item, row.seat.as_str()), (n, seat), "{row:?}");
        assert_eq!(row.status, "ok", "{row:?}");
        let text = answer(&dir, n).unwrap_or_default();
        assert_eq!(text, format!("{tool} answers topic-{n}"));
        assert_eq!(result(&dir, n, "err"), None, "item {n} did not fail");
        answers.insert(text);
    }
    assert_eq!(answers.len(), 100, "100 different answers");
    assert_eq!(rig.starts().len(), 100, "one start per item");
    assert_eq!(rig.overlap(), width, "the clients that ran at once");
    if width == 1 {
        assert_eq!(
            ended.err.lines().count(),
            101,
            "the start and one line per job: {ended:?}"
        );
    } else {
        // Item 1 held its slot while the other slots took all the rest.
        let log = rig.log();
        let last = log.last().map_or("", String::as_str);
        assert!(
            last.starts_with("E\t1-"),
            "a free slot takes the next item: {last}"
        );
    }
    let sessions = entries(&rig.root.join(".ae/sessions"));
    assert!(sessions.is_empty(), "a fleet is no session: {sessions:?}");
}

#[test]
fn a_hundred_items_one_at_a_time() {
    hundred("f5", 1);
}

#[test]
fn a_hundred_items_four_at_a_time() {
    hundred("f6", 4);
}

#[test]
fn a_hundred_items_six_at_a_time() {
    hundred("f7", 6);
}

#[test]
fn the_prompt_reaches_the_client_unchanged() {
    let rig = Rig::new("f8");
    let lines = [
        "plain words",
        "",
        "  $HOME `id` \"$(touch pwned)\" 'q' \\ ; & | * ~  ",
        "",
        "keeps {item} and {other}",
        "Zürich → 東京",
    ];
    let items: Vec<&str> = lines.into_iter().filter(|line| !line.is_empty()).collect();
    // The last line has no line end.
    rig.write("items", &lines.join("\n"));
    let list = rig.path("items");
    rig.fleet(&list, "opus,sol", &[])
        .counts(&rig.out(), [4, 0, 0, 0, 0]);
    for (n, item) in (1..).zip(&items) {
        assert_eq!(
            rig.prompt(n),
            *item,
            "without a template the line is the prompt"
        );
    }

    let rig = Rig::new("f9");
    rig.write("items", &lines.join("\n"));
    let list = rig.path("items");
    let text = "Look at {item}.\n\nSay \"$(touch pwned)\" for {item} & {other} \\ $HOME\n";
    rig.write("template", text);
    let template = rig.path("template");
    rig.fleet(&list, "opus,sol", &["--prompt", &template])
        .counts(&rig.out(), [4, 0, 0, 0, 0]);
    for (n, item) in (1..).zip(&items) {
        let want =
            format!("Look at {item}.\n\nSay \"$(touch pwned)\" for {item} & {{other}} \\ $HOME");
        assert_eq!(
            rig.prompt(n),
            want,
            "every {{item}} is the line, and only that"
        );
    }
}

#[test]
fn each_gives_every_item_to_every_seat() {
    let rig = Rig::new("f10");
    let dir = rig.out();
    rig.configure("[features]\nfleet = on\ncompose = on\n");
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3"]);
    let seats = ["cc:claude-opus-5-6:low", "cx:gpt-6.2-sol:low", "other"];
    let ended = rig.fleet(&items, &seats.join(","), &["--each"]);
    ended.counts(&dir, [9, 0, 0, 0, 0]);

    let index = rows(&dir);
    let done: BTreeSet<_> = index
        .iter()
        .map(|row| (row.item, row.seat.as_str(), row.client.as_str()))
        .collect();
    let mut want = BTreeSet::new();
    for item in 1..=3 {
        for (seat, client) in seats.into_iter().zip(["cc", "cx", "second"]) {
            want.insert((item, seat, client));
        }
        for (k, tool) in (1..).zip(["claude", "codex", "claude"]) {
            let text = read(&Path::new(&dir).join(format!("{item}-{k}.md")));
            assert_eq!(text.trim_end(), format!("{tool} answers topic-{item}"));
        }
    }
    assert_eq!((index.len(), done), (9, want));
    assert_eq!(rig.started_on("claude", ""), 3);
    assert_eq!(rig.started_on("codex", ""), 3);
    assert_eq!(rig.started_on("claude", "home2"), 3);
    for start in rig.starts() {
        let model = if start.tool == "claude" {
            "claude-opus-5-6"
        } else {
            "gpt-6.2-sol"
        };
        assert!(
            start.argv.contains(model),
            "the named model: {}",
            start.argv
        );
    }
}

// ---- four providers -------------------------------------------------------------------------

/// One question for four providers at once: each client answers in its own way, and the prompt of
/// none of them is an argument that every process list shows.
#[test]
fn one_question_goes_to_four_providers() {
    let rig = Rig::new("f38");
    let dir = rig.out();
    let items = rig.list("items", &["topic-1", "topic-2"]);
    let seats = ["opus", "sol", "grokseat@gk2", "agyseat@ag2"];
    let ended = rig.fleet(&items, &seats.join(","), &["--each"]);
    ended.counts(&dir, [8, 0, 0, 0, 0]);

    let index = rows(&dir);
    let done: BTreeSet<_> = index
        .iter()
        .map(|row| (row.item, row.seat.as_str(), row.client.as_str()))
        .collect();
    let mut want = BTreeSet::new();
    for item in 1..=2 {
        for (seat, client) in seats.into_iter().zip(["default", "default", "gk2", "ag2"]) {
            want.insert((item, seat, client));
        }
        for (k, tool) in (1..).zip(["claude", "codex", "grok", "agy"]) {
            let text = read(&Path::new(&dir).join(format!("{item}-{k}.md")));
            assert_eq!(text.trim_end(), format!("{tool} answers topic-{item}"));
        }
    }
    assert_eq!((index.len(), done), (8, want));
    let starts = rig.starts();
    assert_eq!(starts.len(), 8, "one start per answer");
    for start in starts {
        let shown = start.argv.contains("topic");
        assert!(!shown, "{} shows its prompt: {}", start.tool, start.argv);
    }
}

/// What Grok and Antigravity print is kept as what Codex prints, and stderr is no part of it.
#[test]
fn an_answer_of_grok_or_antigravity_is_kept_like_one_of_codex() {
    let rig = Rig::new("f39");
    let dir = rig.out();
    let words = "\n  Two lines,\nand blank ones around them.  \n\n";
    rig.act("plan/padded", words, "a line about the progress\n", 0);
    let items = rig.list("items", &["padded"]);
    let ended = rig.fleet(&items, "sol,grokseat,agyseat", &["--each"]);
    ended.counts(&dir, [3, 0, 0, 0, 0]);
    let kept = [1, 2, 3].map(|k| read(&Path::new(&dir).join(format!("1-{k}.md"))));
    let whole = "Two lines,\nand blank ones around them.";
    assert!(kept[0].contains(whole), "the text of Codex: {:?}", kept[0]);
    assert!(!kept[0].contains("progress"), "{:?}", kept[0]);
    assert_eq!(kept[1], kept[0], "Grok");
    assert_eq!(kept[2], kept[0], "Antigravity");
}

/// A failed exit counts even beside a text, and so does an exit 0 without one. A limit message that
/// ae does not know is such a failure: it costs its own item and parks nobody.
#[test]
fn a_failed_try_of_grok_or_antigravity_keeps_its_stderr_and_parks_nobody() {
    let failures = [
        ("badmodel", "", "error: unknown model grok-0\n", 1),
        ("halfway", "half an answer\n", "error: connection lost\n", 1),
        ("silent", "", "warning: the response has no text\n", 0),
        ("capped", "", "Weekly limit reached. Resets in 4 days.\n", 1),
    ];
    for (tag, seat, tool) in [("f40", "grokseat", "grok"), ("f41", "agyseat", "agy")] {
        let rig = Rig::new(tag);
        let dir = rig.out();
        for (word, out, err, code) in failures {
            rig.act(&format!("plan/{word}"), out, err, code);
        }
        let lines = ["badmodel", "halfway", "silent", "capped", "topic-5"];
        let items = rig.list("items", &lines);
        let ended = rig.fleet(&items, seat, &["--jobs", "1"]);
        ended.counts(&dir, [1, 4, 0, 0, 0]);
        for (n, (word, _, err, _)) in (1..).zip(failures) {
            assert_eq!(rig.started(n), 2, "{tool}: one more try for {word}");
            assert_eq!(answer(&dir, n), None, "{tool}: {word} is no answer");
            let why = result(&dir, n, "err").unwrap_or_default();
            assert!(why.contains(err.trim_end()), "{tool}: {word}: {why}");
        }
        let last = answer(&dir, 5);
        assert_eq!(last, Some(format!("{tool} answers topic-5")), "{tool}");
        assert_eq!(rig.started(5), 1, "{tool} was not parked");
    }
}

// ---- what a job sees ------------------------------------------------------------------------

#[test]
fn a_job_does_not_see_who_called_the_fleet() {
    const IDENTITY: [&str; 11] = [
        "TMUX",
        "TMUX_PANE",
        "AE_SESSION",
        "AE_ORIGIN",
        "AE_DIR",
        "AE_MODE",
        "CLAUDECODE",
        "CLAUDE_CODE_SESSION",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_CODE_MESSAGING_SOCKET",
        "CLAUDE_CODE_MESSAGING_TOKEN",
    ];
    let rig = Rig::new("f11");
    let items = rig.list("items", &["topic-1", "topic-2"]);
    let mut names = IDENTITY.to_vec();
    names.push("ORDINARY");
    rig.watch_env(&names);
    let socket = rig.path("no-server,1,0");
    let mut env: Vec<(&str, &str)> = IDENTITY.iter().map(|name| (*name, "caller")).collect();
    env[0].1 = &socket;
    env[1].1 = "%9";
    env.push(("ORDINARY", "kept"));
    let run = rig.start(&items, "opus,sol", &[], &env);
    run.end().counts(&rig.out(), [2, 0, 0, 0, 0]);
    for item in [1, 2] {
        for name in IDENTITY {
            let value = rig.noted(item, name);
            assert_eq!(value.as_deref(), Some("UNSET"), "{name} of item {item}");
        }
        assert_eq!(rig.noted(item, "ORDINARY").as_deref(), Some("kept"));
        assert_eq!(
            rig.noted(item, "FILES").as_deref(),
            Some(""),
            "a new directory"
        );
        let cwd = rig.noted(item, "CWD").unwrap_or_default();
        let work = format!("{}/work/{item}-", rig.out());
        assert!(cwd.starts_with(&work), "a directory of its own: {cwd}");
    }
}

#[test]
fn a_fleet_never_starts_a_fleet() {
    let rig = Rig::new("f12");
    let good = rig.list("good", &["topic-1"]);
    let items = rig.list("items", &["nest"]);
    rig.write(
        "plan/nest/run",
        "\"$ae\" fleet run --items \"$root/good\" --using sol --out \"$root/inner\" \
         >\"$root/inner.out\" 2>\"$root/inner.err\" </dev/null\n\
         printf '%s\\n' \"$?\" >\"$root/inner.code\"\n",
    );
    rig.fleet(&items, "opus", &[])
        .counts(&rig.out(), [1, 0, 0, 0, 0]);
    let code = read(&rig.root.join("inner.code"));
    assert!(!["", "0\n"].contains(&code.as_str()), "refused: {code:?}");
    assert!(
        !read(&rig.root.join("inner.err")).is_empty(),
        "with a reason"
    );
    assert_eq!(rig.starts().len(), 1, "the inner fleet started nothing");

    // The control: the same words work outside a job.
    let dir = rig.path("inner");
    let call = [
        "fleet", "run", "--items", &good, "--using", "sol", "--out", &dir,
    ];
    rig.call(&call, &[]).end().counts(&dir, [1, 0, 0, 0, 0]);
}

#[test]
fn a_job_uses_the_account_of_its_seat_and_not_of_the_caller() {
    let rig = Rig::new("f13");
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3", "topic-4"]);
    let (home2, codex2) = (rig.path("home2"), rig.path("codex2"));
    // The caller is itself a seat on the second account of both clients.
    let env = [("CLAUDE_CONFIG_DIR", &*home2), ("CODEX_HOME", &*codex2)];
    let run = rig.start(&items, "opus,other,sol,solb", &["--jobs", "1"], &env);
    run.end().counts(&rig.out(), [4, 0, 0, 0, 0]);
    let used: Vec<_> = rig
        .starts()
        .into_iter()
        .map(|start| (start.tool, start.account))
        .collect();
    let want = [
        ("claude", ""),
        ("claude", "home2"),
        ("codex", ""),
        ("codex", "codex2"),
    ]
    .map(|(tool, account)| (tool.to_owned(), account.to_owned()));
    assert_eq!(used, want, "an empty account is the default store");
    let clients: Vec<String> = rows(&rig.out()).into_iter().map(|row| row.client).collect();
    assert_eq!(clients, ["default", "second", "default", "cx2"]);

    // A directory that no [clients] label names is the user's own choice and stays.
    let rig = Rig::new("f14");
    let items = rig.list("items", &["topic-1", "topic-2"]);
    let (mine, own) = (rig.path("mine"), rig.path("own"));
    let env = [("CLAUDE_CONFIG_DIR", &*mine), ("CODEX_HOME", &*own)];
    let run = rig.start(&items, "opus,sol", &["--jobs", "1"], &env);
    run.end().counts(&rig.out(), [2, 0, 0, 0, 0]);
    assert_eq!(rig.started_on("claude", "mine"), 1);
    assert_eq!(rig.started_on("codex", "own"), 1);
}

#[test]
fn the_effort_of_the_seat_wins_and_no_login_is_removed() {
    const EFFORT: &str = "CLAUDE_CODE_EFFORT_LEVEL";
    const LOGINS: [&str; 4] = [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "OPENAI_API_KEY",
    ];
    let rig = Rig::new("f15");
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3", "topic-4"]);
    let mut names = LOGINS.to_vec();
    names.push(EFFORT);
    rig.watch_env(&names);
    let mut env = vec![(EFFORT, "max")];
    env.extend(LOGINS.map(|name| (name, "dummy")));
    let run = rig.start(&items, "opus,high,plain,sol", &["--jobs", "1"], &env);
    run.end().counts(&rig.out(), [4, 0, 0, 0, 0]);
    // `opus` asks with --effort, `high` with its own assignment and `plain` not at all.
    for (item, want) in [(1, "UNSET"), (2, "high"), (3, "max")] {
        assert_eq!(
            rig.noted(item, EFFORT).as_deref(),
            Some(want),
            "item {item}"
        );
    }
    for item in 1..=4 {
        for name in LOGINS {
            let value = rig.noted(item, name);
            assert_eq!(value.as_deref(), Some("dummy"), "{name} of item {item}");
        }
    }
}

// ---- answers and failures -------------------------------------------------------------------

#[test]
fn a_failed_exit_or_an_invalid_answer_gets_one_more_try() {
    let rig = Rig::new("f16");
    let dir = rig.out();
    // Odd items go to Claude and even ones to Codex.
    let items = [
        "exits one",
        "exits two",
        "prose",
        "nothing",
        "hollow",
        "topic-6",
        "flagged",
        "topic-8",
        "cutoff",
        "topic-10",
        "noresult",
        "topic-12",
        "dead",
        "dead",
    ];
    rig.act("plan/exits/1", "", "a first problem\n", 3);
    rig.act("plan/prose/1", "Here is my answer.\n", "", 0);
    rig.act("plan/nothing/1", "", "", 0);
    rig.act("plan/hollow/1", &claude(false, ""), "", 0);
    let overloaded = claude(true, "API Error: 529 Overloaded");
    rig.act("plan/flagged/1", &overloaded, "", 0);
    let whole = claude(false, "cut off");
    rig.act("plan/cutoff/1", &whole[..whole.len() - 4], "", 0);
    let bare = r#"{"type":"result","subtype":"success","is_error":false}"#;
    rig.act("plan/noresult/1", bare, "", 0);
    rig.act("plan/dead", "", "the reason of a dead client\n", 4);
    let list = rig.list("items", &items);

    let ended = rig.fleet(&list, "opus,sol", &[]);
    ended.counts(&dir, [12, 2, 0, 0, 0]);
    let status = statuses(&dir);
    for (n, item) in (1..).zip(items) {
        let dead = item == "dead";
        let tries = if item.starts_with("topic") { 1 } else { 2 };
        assert_eq!(rig.started(n), tries, "the starts for {item}");
        assert_eq!(status[n - 1], if dead { "failed" } else { "ok" }, "{item}");
        assert_eq!(answer(&dir, n).is_some(), !dead, "the answer of {item}");
        let why = result(&dir, n, "err");
        assert_eq!(why.is_some(), dead, "only a failure has .err: {item}");
        let said = why.is_none_or(|why| why.contains("the reason of a dead client"));
        assert!(said, "the .err of {item}");
    }
}

#[test]
fn earlier_answers_come_before_the_last_one() {
    let rig = Rig::new("f17");
    let dir = rig.out();
    let last = r#""is_error":false,"result":"Third \"quoted\" line\nwith a \\ break""#;
    let several = format!(
        r#"{{"type":"result","subtype":"success",{last},"earlier_results":["First\nanswer","Second \u00fc \ud83d\ude80"]}}"#
    );
    rig.act("plan/several", &several, "", 0);
    let single = format!(r#"{{"earlier_results":[],"type":"result","subtype":"success",{last}}}"#);
    rig.act("plan/single", &single, "", 0);
    let items = rig.list("items", &["several", "single"]);
    rig.fleet(&items, "opus", &[]).counts(&dir, [2, 0, 0, 0, 0]);
    let third = "Third \"quoted\" line\nwith a \\ break";
    let want = format!("First\nanswer\n\nSecond ü 🚀\n\n{third}");
    assert_eq!(answer(&dir, 1), Some(want));
    assert_eq!(answer(&dir, 2).as_deref(), Some(third));
}

#[test]
fn an_answer_with_work_still_running_is_a_failure_and_keeps_its_text() {
    let rig = Rig::new("f18");
    let dir = rig.out();
    let notice = "a harmless line\nBackground tasks still running after 600s; terminating.\n";
    rig.act("plan/partial", &claude(false, "only half of it"), notice, 0);
    rig.act("plan/noise", "a whole answer\n", notice, 0);
    let quoting = claude(false, "Background tasks still running is a line of Claude.");
    rig.act("plan/quoting", &quoting, "", 0);
    let items = rig.list("items", &["partial", "noise", "quoting"]);
    let ended = rig.fleet(&items, "opus,sol", &["--jobs", "1"]);
    ended.counts(&dir, [2, 1, 0, 0, 0]);
    // Item 2 is Codex, whose stderr shows what its tools print; item 3 only quotes the line.
    assert_eq!(statuses(&dir), ["failed", "ok", "ok"]);
    assert_eq!(rig.started(1), 1, "no second try");
    assert_eq!(answer(&dir, 1), None, "half an answer is no result");
    let why = result(&dir, 1, "err").unwrap_or_default();
    assert!(why.contains("only half of it"), "the text is kept: {why}");
    assert!(why.contains("Background tasks still running"), "{why}");
}

#[test]
fn a_missing_login_is_not_tried_again() {
    let rig = Rig::new("f19");
    let dir = rig.out();
    let told = "Not logged in · Please run /login";
    rig.act("block/claude-default", &claude(true, told), "", 1);
    let told = "Error: Not logged in. Run `codex login` or set CODEX_API_KEY.\n";
    rig.act("block/codex-default", "", told, 1);
    // Both end without reading a prompt that is larger than a pipe.
    rig.write("block/claude-default/deaf", "");
    rig.write("block/codex-default/deaf", "");
    rig.write(
        "template",
        &format!("{}\n{{item}}\n", "word ".repeat(40_000)),
    );
    let template = rig.path("template");
    let items = rig.list("items", &["topic-1", "topic-2"]);
    let ended = rig.fleet(&items, "opus,sol", &["--prompt", &template]);
    ended.counts(&dir, [0, 2, 0, 0, 0]);
    assert_eq!((rig.started(1), rig.started(2)), (1, 1), "{ended:?}");
    assert_eq!((answer(&dir, 1), answer(&dir, 2)), (None, None));
    let why = result(&dir, 2, "err").unwrap_or_default();
    assert!(why.contains("Not logged in"), "{why}");
}

#[test]
fn a_usage_limit_parks_that_client_and_the_others_take_its_items() {
    let rig = Rig::new("f20");
    let dir = rig.out();
    rig.act("block/claude-default", &claude(true, CLAUDE_LIMIT), "", 1);
    rig.act("block/codex-default", "", CODEX_LIMIT, 1);
    let topics: Vec<String> = (1..=12).map(|n| format!("topic-{n}")).collect();
    let lines: Vec<&str> = topics.iter().map(String::as_str).collect();
    let items = rig.list("items", &lines);
    // Two seats on the first account of Claude, then the first of Codex, then both second ones.
    let ended = rig.fleet(&items, "opus,sonnet,sol,other,solb", &["--jobs", "1"]);
    ended.counts(&dir, [10, 0, 0, 2, 0]);
    assert_eq!(rig.started_on("claude", ""), 1, "sonnet shares the account");
    assert_eq!(rig.started_on("codex", ""), 1);
    assert!(
        rig.started_on("claude", "home2") > 0,
        "another account goes on"
    );
    assert!(
        rig.started_on("codex", "codex2") > 0,
        "another account goes on"
    );
    assert_eq!(rig.starts().len(), 12, "no second try after a limit");
    for row in rows(&dir) {
        let parked = ["opus", "sonnet", "sol"].contains(&row.seat.as_str());
        assert_eq!(row.status == "limit", parked, "{row:?}");
        assert_eq!(answer(&dir, row.item).is_some(), !parked, "{row:?}");
    }
}

#[test]
fn without_a_seat_left_the_rest_is_skipped_until_the_next_call() {
    let rig = Rig::new("f21");
    let dir = rig.out();
    rig.act("block/claude-default", &claude(true, CLAUDE_LIMIT), "", 1);
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3", "topic-4"]);
    let ended = rig.fleet(&items, "opus,sonnet", &["--jobs", "1"]);
    ended.counts(&dir, [0, 0, 0, 1, 3]);
    assert_eq!(statuses(&dir), ["limit", "skipped", "skipped", "skipped"]);
    assert_eq!(rig.starts().len(), 1);
    rig.forget("block/claude-default");
    let ended = rig.fleet(&items, "opus,sonnet", &["--jobs", "1"]);
    ended.completed(&dir, 4);
    assert_eq!(rig.starts().len(), 5);
}

#[test]
fn with_each_the_items_of_a_parked_client_are_skipped() {
    let rig = Rig::new("f22");
    let dir = rig.out();
    rig.act("block/claude-default", &claude(true, CLAUDE_LIMIT), "", 1);
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3"]);
    let ended = rig.fleet(&items, "opus,sol", &["--each", "--jobs", "1"]);
    // `opus` and `sol` both use a default account, but of two clients.
    ended.counts(&dir, [3, 0, 0, 1, 2]);
    for row in rows(&dir) {
        assert_eq!(row.status == "ok", row.seat == "sol", "{row:?}");
    }
    assert_eq!(rig.started_on("claude", ""), 1);
    assert_eq!(rig.started_on("codex", ""), 3, "no seat does an item twice");
}

#[test]
fn an_answer_about_limits_and_logins_is_an_answer() {
    let rig = Rig::new("f23");
    let dir = rig.out();
    let words = format!("{CLAUDE_LIMIT}\\nNot logged in · Please run /login");
    rig.act("plan/claudes", &claude(false, &words), "", 0);
    let shown = format!("{CODEX_LIMIT}Not logged in. Run `codex login`\n");
    rig.act("plan/codexs", &shown, &shown, 0);
    let items = rig.list("items", &["claudes", "codexs", "topic-3", "topic-4"]);
    let ended = rig.fleet(&items, "opus,sol", &["--jobs", "1"]);
    ended.counts(&dir, [4, 0, 0, 0, 0]);
    assert_eq!(rig.starts().len(), 4, "nobody was parked or tried again");
    let seats: Vec<String> = rows(&dir).into_iter().map(|row| row.seat).collect();
    assert_eq!(seats, ["opus", "sol", "opus", "sol"]);
    assert_eq!(answer(&dir, 1), Some(words.replace("\\n", "\n")));
    assert_eq!(answer(&dir, 2).as_deref(), Some(shown.trim_end()));
}

#[test]
fn a_stream_of_more_than_one_mebibyte_is_a_failure_that_says_so() {
    let rig = Rig::new("f24");
    let dir = rig.out();
    rig.act("plan/exact", &"x".repeat(MIB), "", 0);
    rig.act("plan/over", &"x".repeat(MIB + 1), "", 0);
    // The answer comes after the noise, so both streams have to be read at once.
    rig.act("plan/noisy", "short\n", &"x".repeat(MIB + 1), 0);
    let items = rig.list("items", &["exact", "over", "noisy", "topic-4"]);
    let ended = rig.fleet(&items, "sol", &[]);
    ended.counts(&dir, [2, 2, 0, 0, 0]);
    assert_eq!(statuses(&dir), ["ok", "failed", "failed", "ok"]);
    assert_eq!(answer(&dir, 1).map(|text| text.len()), Some(MIB));
    for item in [2, 3] {
        assert!(answer(&dir, item).is_none(), "item {item} has no answer");
        let why = result(&dir, item, "err").unwrap_or_default();
        let said = why.contains("1 MiB") || ended.err.contains("1 MiB");
        assert!(said, "item {item} says so: {}", ended.err);
    }
}

// ---- time, signals and what is left behind --------------------------------------------------

#[test]
fn a_timeout_ends_the_client_and_its_grandchild() {
    let rig = Rig::new("f25");
    let dir = rig.out();
    rig.write("plan/hang/run", HANGS);
    let items = rig.list("items", &["hang", "topic-2"]);
    let ended = rig.fleet(&items, "opus", &["--timeout", "2", "--jobs", "2"]);
    ended.counts(&dir, [1, 0, 1, 0, 0]);
    assert_eq!(statuses(&dir), ["timeout", "ok"]);
    assert_eq!(rig.started(1), 1, "a timeout is not tried again");
    assert_eq!(answer(&dir, 1), None);
    // A group that obeys TERM is gone at once: nobody waits 5 s after the 2 s.
    assert!(ended.seconds < Duration::from_secs(6), "{ended:?}");
    rig.quiet();
}

#[test]
fn a_grandchild_that_ignores_term_is_killed_after_five_seconds() {
    let rig = Rig::new("f26");
    rig.write("plan/hang/run", IGNORES);
    let items = rig.list("items", &["hang"]);
    let ended = rig.fleet(&items, "sol", &["--timeout", "1"]);
    ended.counts(&rig.out(), [0, 0, 1, 0, 0]);
    assert!(ended.seconds < STUBBORN, "{ended:?}");
    rig.quiet();
    rig.killed_after_the_grace();
}

#[test]
fn what_a_finished_client_left_running_is_ended_and_its_answer_counts() {
    let rig = Rig::new("f27");
    rig.write("plan/leaves/run", TICKS);
    let items = rig.list("items", &["leaves", "leaves"]);
    let ended = rig.fleet(&items, "opus,sol", &["--timeout", "20"]);
    ended.counts(&rig.out(), [2, 0, 0, 0, 0]);
    // The leftover holds the output open, and nobody waits for it.
    assert!(ended.seconds < Duration::from_secs(5), "{ended:?}");
    assert_eq!(
        answer(&rig.out(), 1).as_deref(),
        Some("claude answers leaves")
    );
    assert_eq!(
        answer(&rig.out(), 2).as_deref(),
        Some("codex answers leaves")
    );
    rig.quiet();
}

/// Stop a run while one item is finished and two hang. Nothing survives, and the same call then
/// does the two.
fn interrupted(tag: &str, signal: &str, script: &str) -> Rig {
    let rig = Rig::new(tag);
    let dir = rig.out();
    let items = rig.list("items", &["topic-1", "hang", "hang"]);
    rig.write("plan/hang/run", script);
    let mut run = rig.start(&items, "opus", &["--jobs", "2"], &[]);
    run.until("one item finished and two running", || {
        let hanging = rig.started(2) == 1 && rig.started(3) == 1 && rig.ticks() > 0;
        hanging && answer(&dir, 1).is_some() && recorded(&dir, 1)
    });
    run.signal(signal);
    let ended = run.end();
    assert_ne!(ended.code, Some(0), "{ended:?}");
    rig.quiet();
    assert_eq!((answer(&dir, 2), answer(&dir, 3)), (None, None));

    rig.forget("plan/hang");
    rig.fleet(&items, "opus", &["--jobs", "2"])
        .completed(&dir, 3);
    let starts = [1, 2, 3].map(|item| rig.started(item));
    assert_eq!(starts, [1, 2, 2], "only what was not finished runs again");
    rig
}

#[test]
fn term_ends_the_run_with_everything_that_it_started() {
    interrupted("f28", "-TERM", HANGS);
}

#[test]
fn ctrl_c_ends_the_run_with_everything_that_it_started() {
    interrupted("f29", "-INT", HANGS);
}

#[test]
fn a_killed_runner_leaves_nothing_behind() {
    interrupted("f30", "-KILL", IGNORES).killed_after_the_grace();
}

// ---- the directory --------------------------------------------------------------------------

#[test]
fn the_same_call_again_does_only_the_rest() {
    let rig = Rig::new("f31");
    let dir = rig.out();
    let items = rig.list("items", &["topic-1", "broken", "topic-3"]);
    rig.act("plan/broken", "", "not today\n", 1);
    let ended = rig.fleet(&items, "opus,sol", &[]);
    ended.counts(&dir, [2, 1, 0, 0, 0]);
    let kept = (answer(&dir, 1), answer(&dir, 3));

    rig.forget("plan/broken");
    // How many run at once and how long they may take is no part of the work.
    let ended = rig.fleet(&items, "opus,sol", &["--jobs", "1", "--timeout", "30"]);
    ended.completed(&dir, 3);
    let starts = [1, 2, 3].map(|item| rig.started(item));
    assert_eq!(starts, [1, 3, 1], "two tries, then one more");
    assert_eq!((answer(&dir, 1), answer(&dir, 3)), kept);
    assert_eq!(answer(&dir, 2).as_deref(), Some("codex answers broken"));
    assert_eq!(result(&dir, 2, "err"), None, "the old reason is gone");

    rig.fleet(&items, "opus,sol", &[]).completed(&dir, 3);
    assert_eq!(rig.starts().len(), 5, "nothing was left to do");
}

#[test]
fn a_directory_of_other_work_is_refused_and_stays_as_it_is() {
    let rig = Rig::new("f32");
    let dir = rig.out();
    let items = rig.list("items", &["topic-1", "topic-2"]);
    let template = rig.list("template", &["Look at {item}."]);
    let ended = rig.fleet(&items, "opus,sol", &["--prompt", &template]);
    ended.counts(&dir, [2, 0, 0, 0, 0]);
    let before = byte_tree(Path::new(&dir));

    let prompted: &[&str] = &["--prompt", &template];
    let changed = rig.list("changed", &["topic-1", "topic-3"]);
    let swapped = rig.list("swapped", &["topic-2", "topic-1"]);
    let longer = rig.list("longer", &["topic-1", "topic-2", "topic-3"]);
    for list in [&changed, &swapped, &longer] {
        rig.fleet(list, "opus,sol", prompted).refused(&[]);
    }
    for seats in ["opus", "sol,opus", "sonnet,sol", "opus,solb"] {
        rig.fleet(&items, seats, prompted).refused(&[]);
    }
    rig.fleet(&items, "opus,sol", &[]).refused(&[]);
    // The same path with other words in it.
    rig.list("template", &["Read {item}."]);
    rig.fleet(&items, "opus,sol", prompted).refused(&[]);
    assert_eq!(rig.starts().len(), 2, "no client started");
    assert_eq!(byte_tree(Path::new(&dir)), before, "the directory changed");

    // Files that no fleet wrote.
    rig.write("foreign/notes.txt", "mine\n");
    let foreign = rig.path("foreign");
    let call = [
        "fleet", "run", "--items", &items, "--using", "opus", "--out", &foreign,
    ];
    rig.call(&call, &[]).end().refused(&[&foreign]);
    let files = byte_tree(Path::new(&foreign));
    assert_eq!(files, [("notes.txt".to_owned(), Some(b"mine\n".to_vec()))]);
}

#[test]
fn a_second_run_on_a_busy_directory_is_refused() {
    let rig = Rig::new("f33");
    let dir = rig.out();
    let items = rig.list("items", &["wait", "topic-2"]);
    rig.write(
        "plan/wait/run",
        "i=0; while [ ! -e \"$root/go\" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done\n",
    );
    let mut first = rig.start(&items, "opus", &[], &[]);
    first.until("both items started", || rig.starts().len() == 2);
    rig.fleet(&items, "opus", &[]).refused(&[&dir]);
    assert_eq!(rig.starts().len(), 2, "the second run started nothing");
    rig.write("go", "");
    first.end().counts(&dir, [2, 0, 0, 0, 0]);
    assert_eq!(rig.starts().len(), 2);
}

#[test]
fn everything_in_the_directory_is_private() {
    fn visit(path: &Path, seen: &mut usize) {
        let Ok(meta) = fs::symlink_metadata(path) else {
            panic!("the mode of {}", path.display());
        };
        let want = if meta.is_dir() { 0o700 } else { 0o600 };
        let mode = meta.permissions().mode() & 0o777;
        assert_eq!(mode, want, "{} has {mode:o}", path.display());
        *seen += 1;
        if meta.is_dir() {
            for entry in entries(path) {
                visit(&entry, seen);
            }
        }
    }
    let rig = Rig::new("f34");
    let dir = rig.out();
    // An empty directory is taken, whatever its mode was.
    assert!(fs::create_dir(&dir).is_ok(), "an empty DIR");
    let mode = fs::Permissions::from_mode(0o755);
    assert!(fs::set_permissions(&dir, mode).is_ok(), "an open DIR");
    rig.act("plan/broken", "", "not today\n", 1);
    let items = rig.list("items", &["topic-1", "broken"]);
    rig.fleet(&items, "opus,sol", &[])
        .counts(&dir, [1, 1, 0, 0, 0]);
    let mut seen = 0;
    visit(Path::new(&dir), &mut seen);
    assert!(seen > 3, "DIR, index, answer and reason: {seen}");
}

#[test]
fn status_prints_the_counts_and_the_unfinished_items() {
    let rig = Rig::new("f35");
    let dir = rig.out();
    rig.act("plan/broken", "", "not today\n", 1);
    let items = rig.list("items", &["topic-1", "broken", "topic-3"]);
    rig.fleet(&items, "opus", &[]).counts(&dir, [2, 1, 0, 0, 0]);
    let before = byte_tree(Path::new(&dir));
    let status = rig.call(&["fleet", "status", &dir], &[]).end();
    assert!(counted(&status.out, [2, 1, 0, 0, 0]), "{status:?}");
    assert!(
        status.out.contains("broken"),
        "the unfinished item: {status:?}"
    );
    assert!(
        !status.out.contains("topic-"),
        "no finished item: {status:?}"
    );
    assert_eq!(byte_tree(Path::new(&dir)), before, "status only reads");
    assert_eq!(rig.starts().len(), 4, "status starts nothing");
}

// ---- one job or one seat in the way (ruling 28) ---------------------------------------------

/// Makes the directory `closed` of every job writable again, also after a failed check, so that
/// the scratch tree can be removed. Declared after the [`Rig`], it is dropped before it.
struct Reopen(PathBuf);

impl Drop for Reopen {
    fn drop(&mut self) {
        for job in entries(&self.0) {
            let _ = fs::set_permissions(job.join("closed"), fs::Permissions::from_mode(0o700));
        }
    }
}

/// The first client of item 2 fails and leaves a read-only directory with a file in it, which
/// stands in the way of a second try. That may cost item 2 and nothing else.
#[test]
fn a_directory_that_cannot_be_removed_stops_no_other_item() {
    let rig = Rig::new("f36");
    let dir = rig.out();
    let _reopen = Reopen(Path::new(&dir).join("work"));
    rig.write(
        "plan/locks/1/run",
        "mkdir closed && : >closed/file && chmod 555 closed && : >\"$root/left\"\n",
    );
    rig.act("plan/locks/1", "", "a first problem\n", 1);
    let items = rig.list("items", &["topic-1", "locks", "topic-3", "topic-4"]);
    let ended = rig.fleet(&items, "opus", &["--jobs", "1"]);
    let left = rig.root.join("left").exists();
    assert!(left, "the client closed its directory: {ended:?}");
    // A runner that gets the directory out of the way may also succeed with the second try.
    let failed = usize::from(answer(&dir, 2).is_none());
    ended.counts(&dir, [4 - failed, failed, 0, 0, 0]);
    let own = if failed == 1 { "failed" } else { "ok" };
    assert_eq!(statuses(&dir), ["ok", own, "ok", "ok"]);
    let why = result(&dir, 2, "err").unwrap_or_default();
    assert_eq!(why.is_empty(), failed == 0, "a failure has a reason: {why}");
    assert!(
        failed == 0 || why.contains("a first problem"),
        "the last stderr: {why}"
    );
    for item in [1, 3, 4] {
        let want = format!("claude answers topic-{item}");
        assert_eq!(answer(&dir, item), Some(want));
    }
}

/// The same seat twice is one seat with more turns, whatever place each answer got.
#[test]
fn a_seat_named_twice_never_repeats_a_good_answer() {
    let rig = Rig::new("f37");
    let dir = rig.out();
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3", "topic-4"]);
    let want = [1, 2, 3, 4].map(|item| Some(format!("claude answers topic-{item}")));
    let answers = || [1, 2, 3, 4].map(|item| answer(&dir, item));
    let ended = rig.fleet(&items, "opus,opus", &[]);
    ended.counts(&dir, [4, 0, 0, 0, 0]);
    assert_eq!(answers(), want);

    rig.fleet(&items, "opus,opus", &[]).completed(&dir, 4);
    assert_eq!(rig.starts().len(), 4, "the second call started no client");
    assert_eq!(answers(), want);
}

// ---- the caller's names and a line with a slash (four providers, rulings 12 and 13) ---------

/// Grok runs a prompt that starts with `/` as a command of its own and exits 0, so its message
/// would count as the answer. Antigravity and Codex take the same lines as text.
#[test]
fn a_prompt_that_grok_would_read_as_a_command_is_refused() {
    const LINES: [&str; 2] = ["/workflow list", " /workflow list"];
    let rig = Rig::new("f42");
    for line in LINES {
        let items = rig.list("items", &["topic-1", line]);
        // Alone, and as the second seat behind one that could already start.
        for seats in ["grokseat", "sol,grokseat"] {
            let ended = rig.fleet(&items, seats, &[]);
            ended.refused(&["--prompt"]);
            let named = ended.err.contains("/workflow") || ended.err.contains("item 2");
            assert!(named, "names the item: {ended:?}");
        }
    }
    // The finished prompt counts: here the slash comes from the template.
    let items = rig.list("items", &["list"]);
    let template = rig.list("template", &[" /workflow {item}"]);
    rig.fleet(&items, "grokseat", &["--prompt", &template])
        .refused(&["--prompt"]);
    assert_eq!(rig.starts().len(), 0, "no client started");

    let [bare, spaced] = LINES;
    let items = rig.list("items", &[bare, bare, spaced, spaced]);
    let ended = rig.fleet(&items, "agyseat,sol", &[]);
    ended.counts(&rig.out(), [4, 0, 0, 0, 0]);
    let want = [
        ("agy", bare),
        ("codex", bare),
        ("agy", spaced),
        ("codex", spaced),
    ];
    for (n, (tool, line)) in (1..).zip(want) {
        assert_eq!(rig.prompt(n), line, "{tool} gets the line as it is");
        let text = answer(&rig.out(), n);
        assert_eq!(text, Some(format!("{tool} answers odd")), "item {n}");
    }
}

/// The server, the token and the conversations of an Antigravity that calls the fleet reach no job,
/// whatever its client is. `GROK_AGENT` stays, because Grok answers normally with it.
#[test]
fn a_job_does_not_see_the_antigravity_that_called_the_fleet() {
    const CALLER: [&str; 4] = [
        "ANTIGRAVITY_LS_ADDRESS",
        "ANTIGRAVITY_CSRF_TOKEN",
        "ANTIGRAVITY_CONVERSATION_ID",
        "ANTIGRAVITY_ROOT_CONVERSATION_ID",
    ];
    let rig = Rig::new("f43");
    let items = rig.list("items", &["topic-1"]);
    let mut names = CALLER.to_vec();
    names.push("GROK_AGENT");
    rig.watch_env(&names);
    let mut env = CALLER.map(|name| (name, "caller")).to_vec();
    env.push(("GROK_AGENT", "kept"));
    for seat in ["opus", "sol", "grokseat", "agyseat"] {
        let dir = rig.path(seat);
        let call = [
            "fleet", "run", "--items", &items, "--using", seat, "--out", &dir,
        ];
        rig.call(&call, &env).end().counts(&dir, [1, 0, 0, 0, 0]);
        for name in CALLER {
            let value = rig.noted(1, name);
            assert_eq!(value.as_deref(), Some("UNSET"), "{name} reaches {seat}");
        }
        let value = rig.noted(1, "GROK_AGENT");
        assert_eq!(value.as_deref(), Some("kept"), "GROK_AGENT for {seat}");
    }
}

mod fleetsay_spec;
