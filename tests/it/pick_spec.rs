//! `spawn` without `--using`: ae picks one profile and the worker runs exactly that one.
//! Oracle: the rules locked for the automatic choice, never the product's own output.
//! Black box: the real binary, a private tmux server, synthetic accounts and stored readings.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private fixtures and stops on setup errors"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ae::cli::SPAWN;
use ae::time::Timestamp;

use super::o2guard_p2_spec::{Seat, World, ledger};
use super::support::{PANE_WAIT, is_shell};

/// The one line of a choice: `NAME[@CLIENT] tier=T left=L runner-up=R because REASON`.
const PICK: &str = "spawn choice: ";
const ALL: &str = "roles=build,review,navigate,chore,research,judge";
const AUTO: &[&str] = &["--role", "build", "--size", "S", "do the task"];
const OPUS: &str = "--model claude-opus-5-5 --effort high";
const SONNET: &str = "--model claude-sonnet-5-5 --effort high";
const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;
const CREDIT: &str = r#","credits":{"has_credits":true,"unlimited":false,"balance":"12"}"#;
const UNLIMITED: &str = r#","credits":{"has_credits":true,"unlimited":true,"balance":"0"}"#;
const CAP: &str = r#","spend_control_reached":true"#;
const CODEX_FRAME: &str =
    include_str!("../fixtures/harness-state/codex-idle-hint-wrap-0.172-44w.txt");

/// A harness that signs its start with its binary, the account variable, HOME, the owner it
/// reads inside the store it really uses, and its words. It draws an input box as Claude does
/// and keeps every text that is pasted and sent: Claude gets its task that way, not as a word.
const FAKE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
system("stty raw -echo 2>/dev/null");
binmode($_, ':raw') for (*STDIN, *STDOUT);
$| = 1;
my $who = '-';
if (open(my $in, '<', ($ENV{CLAUDE_CONFIG_DIR} // "$ENV{HOME}/.claude") . "/who")) {
    chomp($who = <$in>);
}
open(my $log, '>>', "@R/started") or die;
print $log join("\t", map { my $w = $_; $w =~ s/\s+/ /g; $w }
    ($0, $ENV{CLAUDE_CONFIG_DIR} // '-', $ENV{HOME} // '-', $who, @ARGV)), "\n";
close($log);
my ($buf, $pasting, $ch) = ('', 0, '');
sub draw {
    (my $shown = $buf) =~ s/[\r\n]/ /g;
    print "\e[H\e[2Jfake transcript\r\n\e[1m\xe2\x9d\xaf\e[0m\xc2\xa0$shown\r\n",
        "\xe2\x94\x80" x 400, "\r\n  fake-model  ~/x\r\n";
}
print "\e[?2004h";
draw();
while (sysread(STDIN, $ch, 1)) {
    $buf .= $ch;
    if ($buf =~ s/\e\[200~\z//) { $pasting = 1; }
    elsif ($buf =~ s/\e\[201~\z//) { $pasting = 0; draw(); }
    elsif ($pasting) { $buf =~ s/\r\z/\n/; }
    elsif ($buf =~ s/[\r\n]\z//) {
        open(my $got, '>>', "@R/received") or die;
        print $got "$buf\n";
        close($got);
        $buf = '';
        draw();
    }
    else { draw(); }
}
"#;

type Out = (Option<i32>, String, String);
/// Bucket, percent used, seconds until the reset.
type Window<'a> = (&'a str, &'a str, i64);

struct Bench {
    world: World,
    lab: Seat,
    root: PathBuf,
    now: i64,
}

/// `[clients]`, `[profiles]` and `[admission]` for `(name, tool, tier)`, one account per name.
fn rows(profiles: &[(&str, &str, &str)]) -> String {
    let (mut clients, mut commands, mut policy) = (String::new(), String::new(), String::new());
    for (name, tool, tier) in profiles {
        let (home, words) = match *tool {
            "claude" => (format!(" config_home=@R/acct/{name}"), OPUS),
            "codex" => (
                format!(" config_home=@R/acct/{name}"),
                "--model gpt-6.2-sol -c model_reasoning_effort=high",
            ),
            _ => (String::new(), ""),
        };
        writeln!(clients, "{name} = @R/bin/{tool}{home}").expect("client row");
        writeln!(commands, "{name} = {name} {words}").expect("profile row");
        writeln!(policy, "{name} = tier={tier} {ALL}").expect("policy row");
    }
    format!("[clients]\n{clients}[profiles]\n{commands}[admission]\n{policy}")
}

/// Profile `p` on account a, then `others`, each on a client of its own name. The account stands
/// in the row of client `b`, or `p` pins it and `b` requests the default: then `p@b`, the
/// approved pair, contradicts itself. Model, account and reading of `p@b` stay the same.
fn paired(contrary: bool, others: &[&str]) -> String {
    let (pin, home) = if contrary {
        ("CLAUDE_CONFIG_DIR=@R/acct/a ", "")
    } else {
        ("", " config_home=@R/acct/a")
    };
    let mut text = format!(
        "[clients]\na = @R/bin/claude\nb = @R/bin/claude{home}\n\
         q = @R/bin/claude config_home=@R/acct/a\nr = @R/bin/claude config_home=@R/acct/c\n\
         [client_pairs]\np = b\n[roles]\nbuild = p, q, r\n[profiles]\np = {pin}a {OPUS}\n"
    );
    let mut policy = format!("[admission]\np = tier=build {ALL}\n");
    for name in others {
        writeln!(text, "{name} = {name} {OPUS}").expect("profile row");
        writeln!(policy, "{name} = tier=build {ALL}").expect("policy row");
    }
    text + &policy
}

/// What stands before the reason, which has to say something.
#[track_caller]
fn head(line: &str) -> &str {
    let (head, reason) = line.split_once(" because ").expect("a reason");
    assert!(!reason.trim().is_empty(), "{line}");
    head
}

/// The choice a successful call prints, in exactly one line.
#[track_caller]
fn choice(out: &Out) -> String {
    assert_eq!(out.0, Some(0), "{out:?}");
    let mut lines = out.1.lines().filter_map(|line| line.strip_prefix(PICK));
    let line = lines.next().expect("a choice line");
    assert!(lines.next().is_none(), "one choice: {out:?}");
    line.to_owned()
}

impl Bench {
    fn new(tag: &str, extra: &str) -> Self {
        let world = World::new(tag);
        let root = fs::canonicalize(&world.root).expect("fixture root");
        let dirs = "home/.claude proj/.ae bin alt maker acct/a acct/b acct/c acct/z acct/onyx \
                    acct/tulip acct/chore acct/build acct/top";
        for dir in dirs.split_whitespace() {
            fs::create_dir_all(root.join(dir)).expect("fixture directory");
            fs::write(root.join(dir).join("who"), format!("{dir}\n")).expect("a store's owner");
        }
        let shown = root.display();
        for tool in ["bin/claude", "alt/claude", "bin/codex", "bin/grok"] {
            let bin = root.join(tool);
            fs::write(&bin, FAKE.replace("@R", &shown.to_string())).expect("fake harness");
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("executable");
            crate::warm::script(&bin);
        }
        let meta = format!(
            "schema=2\nmeta_version=4\nmode=local\nlayout=vertical\nwork_dir={shown}/proj\n\
             origin={shown}/proj\nconfig={shown}/global.ini\n{extra}"
        );
        let lab = world.session("lab", "boss", &meta);
        let home = root.join("home").display().to_string();
        for (words, tail) in [
            ("set-option -t lab", ["default-shell", "/bin/sh"]),
            ("set-option -t lab", ["default-size", "400x40"]),
            ("set-environment -t lab", ["HOME", home.as_str()]),
        ] {
            assert!(world.tmux(words, &tail).0, "setup: {words}");
        }
        let now = Timestamp::now().epoch();
        Self {
            world,
            lab,
            root,
            now,
        }
    }

    /// The recorded global config, and the same text where the caller reads its own.
    fn write(&self, text: &str) {
        for name in ["global.ini", "config"] {
            self.file(name, text);
        }
    }

    fn file(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("fixture directory");
        let text = text.replace("@R", &self.root.display().to_string());
        fs::write(path, text).expect("fixture file");
    }

    /// A stored Claude reading of the account at `dir`, taken `age` seconds ago.
    fn read(&self, dir: &str, age: i64, windows: &[Window<'_>]) {
        let limits: Vec<String> = windows
            .iter()
            .map(|(kind, percent, reset)| {
                let reset = Timestamp::from_epoch(self.now + reset);
                format!(
                    r#"{{"kind":"{kind}","percent":{percent},"resets_at":"{reset}","scope":null}}"#
                )
            })
            .collect();
        let (at, limits) = ((self.now - age) * 1_000, limits.join(","));
        self.file(
            &format!("{dir}/.claude.json"),
            &format!(
                r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{at},"utilization":{{"limits":[{limits}]}}}}}}"#
            ),
        );
    }

    /// The weekly window alone, fresh.
    fn week(&self, dir: &str, percent: &str) {
        self.read(dir, 5, &[("weekly_all", percent, 2 * DAY)]);
    }

    /// One recorded Codex reading of account `name`.
    fn rollout(&self, name: &str, index: u32, age: i64, (short, week, extra): (&str, &str, &str)) {
        let born = self.now - 600;
        let stamp = format!("{:012x}", born * 1_000);
        let (high, low) = stamp.split_at(8);
        let id = format!("{high}-{low}-7352-ade3-{index:012x}");
        self.file(
            &format!("sessions/rollout-{index}/meta"),
            &format!(
                "schema=2\nsession=rollout-{index}\nseat.main=old\nprofile.main={name}\n\
                 harness_session.main={id}\nagent_bin.main=codex\nconfig_home.main=@R/acct/{name}\n"
            ),
        );
        let day = Timestamp::from_epoch(born).to_string();
        let day = day.split('T').next().expect("a day").replace('-', "/");
        let at = Timestamp::from_epoch(self.now - age);
        let (soon, later) = (self.now + HOUR, self.now + 2 * DAY);
        self.file(
            &format!("acct/{name}/sessions/{day}/rollout-test-{id}.jsonl"),
            &format!(
                r#"{{"timestamp":"{at}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","plan_type":"pro","primary":{{"used_percent":{short},"window_minutes":300,"resets_at":{soon}}},"secondary":{{"used_percent":{week},"window_minutes":10080,"resets_at":{later}}}{extra}}}}}}}
"#
            ),
        );
    }

    fn block(&self, client: &str, tool: &str) {
        let since = self.now - 60;
        self.file(
            &format!("vendorblock/client-{client}.rec"),
            &format!(
                "version=1\ntool={tool}\nclient={client}\nsince={since}\nkind=account\n\
                 seat=fixture\nreason=monthly quota exhausted\n"
            ),
        );
    }

    fn ae(&self, pane: &str, argv: &[&str]) -> Out {
        let home = self.root.join("home").display().to_string();
        // No choice may read WORK: ae cannot know what the pane of the worker will have there.
        let envs = [("HOME", home.as_str()), ("WORK", "blue")];
        self.world.run(Some(pane), argv, &envs)
    }

    fn from(&self, pane: &str, name: &str, words: &[&str]) -> Out {
        let dir = self.lab.dir.display().to_string();
        self.ae(pane, &[&[SPAWN, dir.as_str(), name], words].concat())
    }

    fn pick(&self, words: &[&str]) -> Out {
        self.from(&self.lab.pane, "w", words)
    }

    /// Every file, link and pane of the fixture; the tmux door's own output files are not state.
    fn state(&self) -> (Vec<(PathBuf, Vec<u8>)>, String) {
        let format = "#{pane_id} #{@ae_slot} #{pane_current_command}";
        let panes = self.world.tmux("list-panes -a -F", &[format]).1;
        let mut files = Vec::new();
        walk(&self.root, &mut files);
        let door = ["stdout", "stderr"].map(|name| self.root.join(name));
        files.retain(|(path, _)| !door.contains(path));
        files.sort_unstable();
        (files, panes)
    }

    /// A dry run: one line on standard output and no trace. Its name is free also after a start.
    #[track_caller]
    fn dry(&self, role: &str, size: &str, more: &[&str]) -> String {
        let before = self.state();
        let class = ["--role", role, "--size", size, "--dry-run"];
        let words = [&class[..], more, &["probe"]].concat();
        let out = self.from(&self.lab.pane, "scan", &words);
        let line = choice(&out);
        assert_eq!(out.1.lines().count(), 1, "{out:?}");
        assert!(self.state() == before, "a dry run left a trace: {out:?}");
        line
    }

    #[track_caller]
    fn expect(&self, want: &str) {
        assert_eq!(head(&self.dry("build", "S", &[])), want);
    }

    /// A refusal that names every word of `needles` and leaves no trace.
    #[track_caller]
    fn refuses(&self, words: &[&str], needles: &[&str]) {
        let before = self.state();
        let out = self.pick(words);
        assert_eq!(out.0, Some(1), "{words:?}: {out:?}");
        for needle in needles {
            assert!(out.2.contains(needle), "{words:?} names {needle}: {out:?}");
        }
        assert!(!out.1.contains(PICK), "{words:?}: {out:?}");
        assert!(self.state() == before, "{words:?} left a trace: {out:?}");
    }

    fn log(&self) -> Vec<Vec<String>> {
        let text = fs::read_to_string(self.root.join("started")).unwrap_or_default();
        text.lines()
            .map(|line| line.split('\t').map(str::to_owned).collect())
            .collect()
    }

    /// The signed starts, once there are `count` of them.
    #[track_caller]
    fn started(&self, count: usize) -> Vec<Vec<String>> {
        let until = Instant::now() + PANE_WAIT;
        while self.log().len() < count && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(25));
        }
        let log = self.log();
        assert_eq!(log.len(), count, "{log:?}");
        log
    }

    /// Wait until a started harness was sent a text with `task` in it.
    #[track_caller]
    fn sent(&self, task: &str) {
        let read = || fs::read_to_string(self.root.join("received")).unwrap_or_default();
        let until = Instant::now() + PANE_WAIT;
        while !read().contains(task) {
            assert!(Instant::now() < until, "{task} is not in: {}", read());
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// The one value of a session row, `None` without the row.
    #[track_caller]
    fn row(&self, key: &str) -> Option<String> {
        let meta = fs::read_to_string(self.lab.dir.join("meta")).expect("meta");
        let key = format!("{key}=");
        let mut held = meta.lines().filter_map(|line| line.strip_prefix(&key));
        let value = held.next().map(str::to_owned);
        assert!(held.next().is_none(), "one {key} row: {meta}");
        value
    }

    fn at(&self, path: &str) -> String {
        self.root.join(path).display().to_string()
    }

    fn fact(&self, pane: &str, format: &str) -> String {
        let (_, text) = self.world.tmux("display-message -p -t", &[pane, format]);
        text.trim().to_owned()
    }

    /// Wait until the pane of the first worker shows ae's refusal, which names `proof`, and is
    /// back at its shell. No harness ran; the pane is returned.
    #[track_caller]
    fn start_refused(&self, proof: &str) -> String {
        let until = Instant::now() + PANE_WAIT;
        loop {
            let format = "#{@ae_slot} #{pane_id}";
            let panes = self.world.tmux("list-panes -a -F", &[format]).1;
            let pane = panes
                .lines()
                .find_map(|line| line.strip_prefix("spawned.0 "))
                .expect("the pane of the worker");
            let shown = self.world.tmux("capture-pane -p -J -t", &[pane]).1;
            let told = |line: &str| {
                line.trim_start_matches("$ ").starts_with("ae: ") && line.contains(proof)
            };
            if shown.lines().any(told) && is_shell(&self.fact(pane, "#{pane_current_command}")) {
                assert!(self.log().is_empty(), "{:?}", self.log());
                return pane.to_owned();
            }
            let stuck = self.root.join("stuck").exists();
            assert!(
                Instant::now() < until && self.log().is_empty() && !stuck,
                "no refusal, no birth line: {stuck}, starts {:?}: {shown}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Start the refused worker again by hand, in its pane, without the automatic start's word.
    #[track_caller]
    fn by_hand(&self, pane: &str) {
        let (core, dir) = (env!("CARGO_BIN_EXE_ae"), self.lab.dir.display());
        let again = format!("exec '{core}' _run '{dir}' spawned.0");
        assert!(self.world.tmux("respawn-pane -k -t", &[pane, &again]).0);
        assert_eq!(self.started(1)[0][3], "acct/a");
        assert_eq!(self.row("config_home.spawned.0"), Some(self.at("acct/a")));
    }

    /// A live Codex producer `maker`, proved by its pane, its frame and its process.
    fn maker(&self) {
        let codex = self.root.join("maker/codex");
        self.file("maker/frame", CODEX_FRAME);
        fs::copy("/usr/bin/perl", &codex).expect("a harness by its process name");
        let draw = "set -m\n/bin/cat '@R/maker/frame'\n'@R/maker/codex' -e 'sleep 120'\nexit $?\n";
        self.file("maker/draw", draw);
        let run = format!("exec /bin/sh '{}'", self.at("maker/draw"));
        let words = "new-window -d -P -F #{pane_id} -t lab:";
        let (made, pane) = self.world.tmux(words, &[&run]);
        assert!(made, "a pane for the producer");
        let pane = pane.trim();
        self.world.stamp(pane, "worker.0", "maker");
        let meta = self.lab.dir.join("meta");
        let text = fs::read_to_string(&meta).expect("meta");
        let rows = "seat.worker.0=maker\nprofile.worker.0=onyx\nagent_bin.worker.0=codex\n\
                    launch_id.worker.0=live-maker\n";
        fs::write(&meta, text + rows).expect("the producer's seat");
        let until = Instant::now() + PANE_WAIT;
        loop {
            let pid = self.fact(pane, "#{pane_pid}");
            let table = ae::procs::snapshot().unwrap_or_default();
            let runs = table.iter().any(|proc| {
                proc.ppid.to_string() == pid && proc.comm.rsplit('/').next() == Some("codex")
            });
            let shown = self.world.tmux("capture-pane -p -J -t", &[pane]).1;
            let word = self.fact(pane, "#{pane_current_command}");
            if runs && word == "codex" && shown.contains("← for agents") {
                return;
            }
            assert!(Instant::now() < until, "producer: {word}: {shown}");
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

fn walk(dir: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in fs::read_dir(dir).expect("fixture directory") {
        let entry = entry.expect("fixture entry");
        let (path, kind) = (entry.path(), entry.file_type().expect("file type"));
        if kind.is_symlink() {
            let target = fs::read_link(&path).expect("link");
            files.push((path, target.display().to_string().into_bytes()));
        } else if kind.is_dir() {
            files.push((path.clone(), Vec::new()));
            walk(&path, files);
        } else if kind.is_file() {
            files.push((path.clone(), fs::read(&path).expect("file")));
        }
    }
}

// Kills: the first listed profile, a printed choice the pane does not run, a dry run that
// differs from the start, composed-only rows on an ordinary worker.
#[test]
fn the_profile_with_more_quota_left_is_printed_and_really_started() {
    let bench = Bench::new("pkstart", "");
    let config = rows(&[("a", "claude", "build"), ("b", "claude", "build")]);
    bench.write(&format!("{config}[roles]\nbuild = a, b\n"));
    bench.week("acct/a", "90");
    bench.week("acct/b", "10");
    let want = "b tier=build left=90% runner-up=a";
    bench.expect(want);
    let out = bench.pick(AUTO);
    assert_eq!(head(&choice(&out)), want);
    let start = &bench.started(1)[0];
    assert_eq!(start[..2], [bench.at("bin/claude"), bench.at("acct/b")]);
    bench.sent("do the task");
    assert_eq!(bench.row("seat.spawned.0").as_deref(), Some("w"));
    assert_eq!(bench.row("profile.spawned.0").as_deref(), Some("b"));
    assert_eq!(bench.row("config_home.spawned.0"), Some(bench.at("acct/b")));
    for key in ["client", "capture_floor", "compose"] {
        assert_eq!(bench.row(&format!("{key}.spawned.0")), None, "{key}");
    }
}

// Kills: the per-hour rate or the advice order as the measure, a weekly window read alone,
// unknown quota before measured quota, unknown quota as an exclusion.
#[test]
fn percent_left_decides_and_the_hourly_rate_stays_with_the_advice() {
    let bench = Bench::new("pkleft", "");
    let config = rows(&[("a", "claude", "build"), ("b", "claude", "build")]);
    let listed = |order: &str| bench.write(&format!("{config}[roles]\nbuild = {order}\n"));
    bench.read("acct/a", 5, &[("weekly_all", "60", 2 * HOUR)]);
    bench.read("acct/b", 5, &[("weekly_all", "50", 6 * DAY)]);
    listed("b, a");
    let ask = ["profiles", "--for", "build", "--session", "lab"];
    let (code, advice, err) = bench.ae(&bench.lab.pane, &ask);
    assert_eq!(code, Some(0), "{err}");
    let first = advice.find("candidate 1 a ").expect("a moves up");
    assert!(advice.find("candidate 2 b ") > Some(first), "{advice}");
    assert!(advice.contains("Moved by"), "{advice}");
    listed("a, b");
    bench.expect("b tier=build left=50% runner-up=a");

    let both = |week, short| [("weekly_all", week, 2 * DAY), ("session", short, HOUR)];
    bench.read("acct/a", 5, &both("10", "98"));
    bench.read("acct/b", 5, &both("60", "70"));
    bench.expect("b tier=build left=30% runner-up=a");

    // A full reading of 17 minutes ago proves nothing, and nothing proves less than 6 %.
    bench.read("acct/a", 1_000, &[("weekly_all", "100", 2 * DAY)]);
    bench.week("acct/b", "94");
    bench.expect("b tier=build left=6% runner-up=a");
    bench.write(&rows(&[("a", "claude", "build")]));
    bench.expect("a tier=build left=unknown runner-up=none");
}

// Kills: one pool of all tiers, next tier first, cheaper tier before percent, list order
// before tier, a lower tier as a way out.
#[test]
fn only_a_missing_fit_opens_the_higher_tiers_and_never_a_lower_one() {
    let bench = Bench::new("pktiers", "");
    let config = rows(&[
        ("b", "claude", "build"),
        ("tulip", "claude", "top"),
        ("c", "claude", "chore"),
    ]);
    let listed = |order: &str| {
        bench.write(&format!(
            "{config}[roles]\nchore = {order}\njudge = c, b, tulip\n"
        ));
    };
    let expect = |want: &str| assert_eq!(head(&bench.dry("chore", "S", &[])), want);
    listed("b, tulip, c");
    bench.week("acct/b", "50");
    bench.week("acct/tulip", "10");
    let line = bench.dry("chore", "S", &[]);
    assert!(line.starts_with("c tier=chore left=unknown "), "{line}");
    bench.week("acct/c", "96");
    expect("tulip tier=top left=90% runner-up=b");
    listed("tulip, b, c");
    bench.week("acct/b", "40");
    bench.week("acct/tulip", "40");
    expect("b tier=build left=60% runner-up=tulip");
    for dir in ["acct/b", "acct/tulip"] {
        fs::remove_file(bench.root.join(dir).join(".claude.json")).expect("forget a reading");
    }
    expect("b tier=build left=unknown runner-up=tulip");
    bench.week("acct/tulip", "96");
    bench.week("acct/c", "1");
    bench.refuses(
        &["--role", "judge", "--size", "S", "probe"],
        &["no candidate", "tulip", "park", "--using"],
    );
}

// Kills: any wrong cell, size read as a spending class, a guessed or partly used override, a
// project file with authority. The three review cells are in the review test.
#[test]
fn role_and_size_read_the_built_in_table_and_global_overrides_only() {
    let bench = Bench::new("pktable", "");
    let config = rows(&[
        ("chore", "claude", "chore"),
        ("build", "claude", "build"),
        ("top", "claude", "top"),
    ]);
    bench.write(&config);
    let cell = |role: &str, size: &str, tier: &str| {
        let line = bench.dry(role, size, &[]);
        let want = format!("{tier} tier={tier} ");
        assert!(line.starts_with(&want), "{role}/{size}: {line}");
    };
    for (role, tiers) in [
        ("build", ["build", "build", "top"]),
        ("navigate", ["chore", "build", "build"]),
        ("chore", ["chore", "chore", "build"]),
        ("research", ["build", "build", "top"]),
        ("judge", ["top", "top", "top"]),
    ] {
        for (size, tier) in ["S", "M", "L"].into_iter().zip(tiers) {
            cell(role, size, tier);
        }
    }
    let table = |rows: &str| format!("[spawn_tiers]\n{rows}\n");
    bench.file("proj/.ae/config", &table("build = top/top/top"));
    cell("build", "S", "build");
    bench.write(&format!("{config}{}", table("build = top/chore/build")));
    for (size, tier) in [("S", "top"), ("M", "chore"), ("L", "build")] {
        cell("build", size, tier);
    }
    cell("research", "S", "build");
    for (rows, key) in [
        ("build = build/build", "build"),
        ("build = build/build/top/top", "build"),
        ("build = build/big/top", "build"),
        ("biuld = build/build/top", "biuld"),
        ("build = build/build/top\nbuild = build/build/top", "build"),
    ] {
        bench.write(&format!("{config}{}", table(rows)));
        let words = ["--role", "chore", "--size", "S", "probe"];
        bench.refuses(&words, &["[spawn_tiers]", key]);
    }
    // The broken table is no business of a manual choice.
    let out = bench.pick(&["--using", "nosuch", "probe"]);
    assert!(out.2.contains("nosuch"), "{out:?}");
    assert!(!out.2.contains("spawn_tiers"), "{out:?}");
}

// Kills: a moved limit, a veto that only lowers the rank, resets ignored. `a` is listed first
// and has more left whenever it may run at all, except beside the limits themselves.
#[test]
fn a_parked_or_full_account_is_out_and_its_neighbour_is_not() {
    let bench = Bench::new("pkveto", "");
    let config = rows(&[("a", "claude", "build"), ("b", "claude", "build")]);
    bench.write(&config);
    bench.week("acct/b", "80");
    for (week, short, second) in [
        ("95", "1", "none"),
        ("94.9", "1", "a"),
        ("1", "100", "none"),
        ("1", "99", "a"),
    ] {
        let windows = [("weekly_all", week, 2 * DAY), ("session", short, HOUR)];
        bench.read("acct/a", 5, &windows);
        bench.expect(&format!("b tier=build left=20% runner-up={second}"));
    }
    bench.write(&config.replacen("acct/a\n", "acct/a manual_resets=1\n", 1));
    bench.week("acct/a", "96");
    bench.expect("a tier=build left=52% runner-up=b");
}

// Kills: a healthy twin of the same second as an answer, a spend cap read with quota off, a
// cap ignored with quota on, a vendor block that follows the quota switch.
#[test]
fn ties_caps_and_vendor_blocks_keep_their_own_rules() {
    let bench = Bench::new("pkcap", "");
    let config = rows(&[("a", "codex", "build"), ("b", "claude", "build")]);
    // One account, one 5 h window, one second, a healthy week: only the tie can refuse.
    bench.write(&rows(&[("a", "codex", "build")]));
    bench.rollout("a", 1, 60, ("100", "20", ""));
    bench.rollout("a", 2, 60, ("20", "20", ""));
    bench.refuses(AUTO, &["no candidate", "exhausted", "100%"]);
    bench.rollout("a", 2, 59, ("20", "20", ""));
    bench.expect("a tier=build left=80% runner-up=none");

    bench.write(&config);
    bench.week("acct/b", "80");
    for index in [1, 2] {
        bench.rollout("a", index, 60, ("10", "20", CAP));
    }
    // Only the switch of the session counts, never the one in the caller's own file.
    let off = format!("{config}[workspace]\nquota = off\n");
    bench.file("config", &off);
    bench.expect("b tier=build left=20% runner-up=none");
    bench.write(&config);
    bench.file("global.ini", &off);
    bench.expect("a tier=build left=unknown runner-up=b");
    bench.block("a", "codex");
    bench.expect("b tier=build left=unknown runner-up=none");
}

// Kills: a balance that hides real headroom, a balance that counts as 100 % left, unlimited
// credits that cover a newer window or print a made-up percentage.
#[test]
fn credits_count_only_where_they_carry_a_window() {
    let bench = Bench::new("pkcredit", "");
    let config = rows(&[("a", "codex", "build"), ("b", "claude", "build")]);
    bench.write(&config);
    bench.week("acct/b", "40");
    for (week, extra, want) in [
        ("20", CREDIT, "a tier=build left=80% runner-up=b"),
        ("99", CREDIT, "b tier=build left=60% runner-up=a"),
        ("100", UNLIMITED, "a tier=build left=unlimited runner-up=b"),
    ] {
        bench.rollout("a", 1, 60, ("10", week, extra));
        bench.expect(want);
    }
    bench.rollout("a", 2, 30, ("100", "20", ""));
    bench.expect("b tier=build left=60% runner-up=none");
    fs::remove_dir_all(bench.root.join("sessions/rollout-2")).expect("forget a reading");
    bench.rollout("a", 1, 60, ("10", "99", CREDIT));
    bench.week("acct/b", "96");
    bench.expect("a tier=build left=unknown runner-up=none");
}

// Kills: a pair judged or started on the profile's own account, an unapproved pair, an alias
// as runner-up, two models as one choice, resets counted per label.
#[test]
fn an_approved_pair_runs_on_its_own_account_and_one_account_counts_once() {
    let bench = Bench::new("pkpair", "");
    let text = |b: &str, more: &str| {
        format!(
            "[clients]\na = @R/bin/claude config_home=@R/acct/a manual_resets=0\nb = {b}\n\
             c = @R/bin/claude config_home=@R/acct/c\n[profiles]\np = a {OPUS}\n{more}"
        )
    };
    let policy = format!("[admission]\np = tier=build {ALL}\n");
    let pair = "[client_pairs]\np = b\n";
    bench.week("acct/a", "96");
    bench.week("acct/b", "31");
    bench.week("acct/c", "1");
    let own = "@R/alt/claude config_home=@R/acct/b";
    bench.write(&text(own, &format!("{policy}{pair}")));
    let want = "p@b tier=build left=69% runner-up=none";
    bench.expect(want);
    let out = bench.pick(AUTO);
    assert_eq!(head(&choice(&out)), want);
    let start = &bench.started(1)[0];
    assert_eq!(start[..2], [bench.at("alt/claude"), bench.at("acct/b")]);
    assert_eq!(bench.row("profile.spawned.0").as_deref(), Some("p"));
    assert_eq!(bench.row("client.spawned.0").as_deref(), Some("b"));
    assert_eq!(bench.row("config_home.spawned.0"), Some(bench.at("acct/b")));
    // The worker writes its task down. After that nothing changes the state under a dry run.
    bench.sent("do the task");

    symlink(bench.at("acct/a"), bench.at("same")).expect("a second name of account a");
    let alias = "@R/bin/claude config_home=@R/same";
    bench.week("acct/a", "31");
    bench.write(&text(alias, &format!("{policy}{pair}")));
    bench.expect("p tier=build left=69% runner-up=none");
    let models = format!("q = a {SONNET}\n{policy}q = tier=build {ALL}\n");
    bench.write(&text(alias, &models));
    bench.expect("p tier=build left=69% runner-up=q");
    // One reset by the first name and three by the second are one reset of one account.
    let models = models.replacen("q = a", "q = b", 1);
    let resets = text(&format!("{alias} manual_resets=3"), &models);
    bench.week("acct/a", "80");
    bench.write(&resets.replacen("manual_resets=0", "manual_resets=1", 1));
    bench.expect("p tier=build left=60% runner-up=q");
}

// Kills: a contradictory pair that wins and ends the call, that stays the runner-up, that takes
// its healthy alias `q` away, that passes with quota off; a pinned profile out on its own client;
// a preview that differs from the start.
#[test]
fn a_pair_that_contradicts_its_account_is_out_before_the_ranking() {
    let bench = Bench::new("pkclash", "");
    bench.week("acct/a", "10");
    bench.week("acct/c", "40");
    let off = |text: String| text + "[workspace]\nquota = off\n";
    bench.write(&paired(true, &["r"]));
    bench.expect("p tier=build left=90% runner-up=r");
    // From here only the pair can run `p`. While it is healthy, it wins every time.
    bench.block("a", "claude");
    for others in [&["r"][..], &["q", "r"]] {
        bench.write(&paired(false, others));
        bench.expect("p@b tier=build left=90% runner-up=r");
    }
    bench.write(&off(paired(false, &["r"])));
    bench.expect("p@b tier=build left=unknown runner-up=r");

    let want = "r tier=build left=60% runner-up=none";
    bench.write(&paired(true, &["r"]));
    bench.expect(want);
    bench.write(&off(paired(true, &["r"])));
    bench.expect("r tier=build left=unknown runner-up=none");
    bench.write(&paired(true, &["q", "r"]));
    bench.expect("q tier=build left=90% runner-up=r");
    bench.write(&paired(true, &["r"]));
    let out = bench.pick(AUTO);
    assert_eq!(head(&choice(&out)), want);
    let start = &bench.started(1)[0];
    assert_eq!(start[..2], [bench.at("bin/claude"), bench.at("acct/c")]);
    assert_eq!(bench.row("profile.spawned.0").as_deref(), Some("r"));
    assert_eq!(bench.row("client.spawned.0"), None);
}

// Kills: an exclusion without its pair or its reason, a reason that prints the command, a changed
// refusal of a manual choice, a report that loses the pair.
#[test]
fn a_contradictory_pair_alone_is_named_and_a_manual_choice_keeps_its_refusal() {
    let bench = Bench::new("pkalone", "");
    bench.week("acct/a", "10");
    bench.block("a", "claude");
    let keep = |text: String| text.replacen("[profiles]\np = ", "[profiles]\np = KEEP=hush-91 ", 1);
    bench.write(&keep(paired(false, &[])));
    bench.expect("p@b tier=build left=90% runner-up=none");
    bench.write(&keep(paired(true, &[])));
    let ask = ["profiles", "--for", "build", "--session", "lab"];
    let (code, report, err) = bench.ae(&bench.lab.pane, &ask);
    assert_eq!(code, Some(0), "{err}");
    assert!(report.contains("candidate 1 p@b "), "{report}");
    let manual: &[&str] = &["--using", "p@b", "probe"];
    let named = ["default", "CLAUDE_CONFIG_DIR", "Nothing was spawned"];
    bench.refuses(manual, &named);
    let named = ["no candidate", "p@b", "CLAUDE_CONFIG_DIR", "--using"];
    bench.refuses(AUTO, &named);
    // Neither stream shows the command. The account's folder stands in the manual refusal alone.
    for (words, hidden) in [
        (manual, &["hush-91"][..]),
        (AUTO, &["hush-91", "acct/a"][..]),
    ] {
        let said = format!("{:?}", bench.pick(words));
        for word in hidden {
            assert!(!said.contains(word), "{words:?} shows {word}: {said}");
        }
    }
}

// Kills: a flag checked only after the choice, a dry run that becomes a task, a flag that
// swallows the next one, literal text read as a flag.
#[test]
fn flags_filter_first_and_only_whole_option_words_count() {
    let bench = Bench::new("pkflags", "");
    let profiles = [
        ("g", "grok", "build"),
        ("a", "claude", "build"),
        ("onyx", "codex", "build"),
    ];
    let config = rows(&profiles);
    bench.write(&format!("{config}[features]\ncompose = on\nslim = on\n"));
    bench.file("slim-rules.md", "Hard limits.\n");
    let forms: [(&[&str], &str); 3] = [(&[], "g "), (&["--fast"], "onyx "), (&["--slim"], "a ")];
    for (flags, want) in forms {
        let line = bench.dry("build", "S", flags);
        assert!(line.starts_with(want), "{flags:?}: {line}");
    }
    for (words, needles) in [
        ("--using a --dry-run go", "--dry-run --using"),
        ("go --using a --dry-run", "--dry-run --using"),
        ("--using a --for boss go", "--for --using"),
        ("--role build go", "--size"),
        ("--size S go", "--role"),
        ("--role review --size S go", "--for"),
        ("--role build --size S --dry-run=yes go", "--dry-run"),
        ("--role build --size S --dry-run= go", "--dry-run"),
        ("--role build --size S --for --dry-run go", "--for"),
        ("--role build --size S --for= go", "--for"),
        ("--role build --size S go --for", "--for"),
    ] {
        let split = |text: &'static str| text.split(' ').collect::<Vec<_>>();
        bench.refuses(&split(words), &split(needles));
    }
    bench.write(&config);
    let out = bench.pick(&["--using", "a", "explain --dry-run", "--", "--for", "x"]);
    assert_eq!(out.0, Some(0), "{out:?}");
    assert_eq!(bench.started(1)[0][3], "acct/a");
    bench.sent("explain --dry-run -- --for x");
}

// Kills: an account learned from the window, a `--using` start that changes with it.
#[test]
fn the_worker_runs_on_the_judged_account_whatever_the_window_inherits() {
    let bench = Bench::new("pkenv", "");
    let policy = format!("[admission]\nown = tier=build {ALL}\n");
    bench.write(&format!(
        "[clients]\nown = @R/bin/claude\n[profiles]\nown = own {OPUS}\n{policy}"
    ));
    bench.week("home", "10");
    let other = bench.at("acct/b");
    let set = ["CLAUDE_CONFIG_DIR", other.as_str()];
    assert!(bench.world.tmux("set-environment -t lab", &set).0);
    let out = bench.pick(AUTO);
    let want = "own tier=build left=90% runner-up=none";
    assert_eq!(head(&choice(&out)), want);
    let home = bench.at("home");
    let start = &bench.started(1)[0];
    assert_eq!(start[1..4], ["-", home.as_str(), "home/.claude"]);
    let store = format!("implicit:{home}/.claude");
    assert_eq!(bench.row("config_home.spawned.0"), Some(store));
    assert_eq!(bench.row("config_home_base.spawned.0"), Some(home));

    let out = bench.from(&bench.lab.pane, "hand", &["--using", "own", "go"]);
    assert_eq!(out.0, Some(0), "{out:?}");
    assert_eq!(bench.started(2)[1][3], "acct/b");
    assert_eq!(bench.row("config_home.spawned.1"), Some(other));
}

/// Take the account row of the picked seat away once `spawn` has written its last row: the
/// birth line follows the dispatch. Exactly one row leaves, and a store without a base has one.
/// Without a birth line in about 30 s the file `stuck` says so.
const CUT: &str = "cd sessions/lab && n=0 && until grep -qs worker-birth events.jsonl; do \
    n=$((n+1)); if [ $n -gt 300 ]; then echo 'no worker-birth' >@R/stuck; exit 1; fi; \
    sleep 0.1; done \
    && [ \"$(grep -c '^config_home\\.spawned\\.0=' meta)\" = 1 ] \
    && [ \"$(grep -c '^config_home_base\\.spawned\\.0=' meta)\" = 0 ] \
    && { grep -v '^config_home\\.spawned\\.0=' meta >@R/cut; mv @R/cut meta; } && cd @R";

// The window's login shell reads its profile after the seat is written and before `_run`, so
// the change lands in between; `spawn` may have reported the worker by then. Kills: an unchecked
// explicit path, a check of the alias instead of the recorded path, a check that also stops
// `--using` or a retry by hand, an unchecked default store, a lost row adopted in silence.
#[test]
fn a_store_that_moves_before_the_first_start_stops_only_an_automatic_worker() {
    let manual: &[&str] = &["--using", "a", "do the task"];
    let swap = "mv acct/a acct/old && ln -s c acct/a";
    let link = "rm link && ln -s acct/c link";
    let base = "mv home/.claude home/old && ln -s ../acct/c home/.claude";
    for (tag, home, hook, words, want) in [
        ("pkpath", "acct/a", swap, AUTO, Err("acct/a")),
        ("pklink", "link", link, AUTO, Ok("acct/a")),
        ("pkhand", "acct/a", swap, manual, Ok("acct/c")),
        ("pkbase", "", base, AUTO, Err("home/.claude")),
        ("pkcut", "acct/a", CUT, AUTO, Err("config_home")),
    ] {
        let bench = Bench::new(tag, "");
        symlink("acct/a", bench.root.join("link")).expect("a name of account a");
        let account = if home.is_empty() {
            String::new()
        } else {
            format!(" config_home=@R/{home}")
        };
        bench.write(&format!(
            "[clients]\na = @R/bin/claude{account}\n[profiles]\na = a {OPUS}\n\
             [admission]\na = tier=build {ALL}\n"
        ));
        let hook = format!("if [ -e @R/move ]; then (cd @R && {hook} && mv move moved); fi\n");
        bench.file("home/.profile", &hook);
        bench.file("move", "");
        let out = bench.pick(words);
        match want {
            Ok(store) => assert_eq!(bench.started(1)[0][3], store, "{tag}: {out:?}"),
            Err(proof) => {
                let seat = bench.row("seat.spawned.0");
                assert_eq!(seat.as_deref(), Some("w"), "{tag}: {out:?}");
                let pane = bench.start_refused(proof);
                if tag == "pkcut" {
                    bench.by_hand(&pane);
                }
            }
        }
        assert!(bench.root.join("moved").exists(), "{tag}: no change landed");
    }
}

// Kills: a tool without an account variable refused, an account ae cannot name kept as
// "unknown quota", a guessed tier, a policy hold passed over, a silent empty policy.
#[test]
fn unusable_rows_are_named_and_a_tool_without_an_account_variable_still_starts() {
    let bench = Bench::new("pkrows", "");
    let full = format!("tier=build {ALL}");
    let work = format!("CLAUDE_CONFIG_DIR=$WORK @R/bin/claude {OPUS}");
    let plain = format!("z {OPUS}");
    for (name, command, policy, why) in [
        ("quince", &work, full.clone(), "CLAUDE_CONFIG_DIR"),
        ("larch", &plain, ALL.to_owned(), "tier"),
        ("hazel", &plain, format!("{full} hold=paused"), "hold"),
        ("maple", &plain, format!("{full} use=explicit"), "explicit"),
        ("rowan", &plain, format!("{full} use=sparing"), "sparing"),
    ] {
        let text = |other: &str, grant: &str| {
            format!(
                "[clients]\nz = @R/bin/claude config_home=@R/acct/z\n\
                 b = @R/bin/claude config_home=@R/acct/b\n[profiles]\n{name} = {command}\n\
                 {other}[admission]\n{name} = {policy}\n{grant}"
            )
        };
        bench.write(&text(&format!("b = b {OPUS}\n"), &format!("b = {full}\n")));
        bench.expect("b tier=build left=unknown runner-up=none");
        bench.write(&text("", ""));
        bench.refuses(AUTO, &["no candidate", name, why, "--using"]);
    }
    let config = rows(&[("g", "grok", "build")]);
    let (bare, _) = config.split_once("[admission]").expect("a policy section");
    bench.write(bare);
    bench.refuses(AUTO, &["[admission]", "--using"]);
    bench.write(&config);
    bench.expect("g tier=build left=unknown runner-up=none");
    let out = bench.pick(AUTO);
    let start = &bench.started(1)[0];
    assert_eq!(start[0], bench.at("bin/grok"), "{out:?}");
    let store = bench.row("config_home.spawned.0");
    assert!(store.is_none_or(|store| store == "absent"), "{out:?}");
}

// Kills: an unset variable read as nothing, which leaves the path of another account, a value
// taken from the caller, a refusal of HOME too. Only the last part of the two paths differs.
#[test]
fn an_account_behind_an_unknown_variable_is_out_with_quota_on_and_off() {
    let bench = Bench::new("pkunset", "");
    bench.week("home/blue", "10");
    bench.week("acct/b", "40");
    for (quota, blue, other) in [("on", "90%", "60%"), ("off", "unknown", "unknown")] {
        let write = |path: &str, names: &[&str]| {
            let all: Vec<_> = names.iter().map(|n| (*n, "claude", "build")).collect();
            let own = format!("slate = CLAUDE_CONFIG_DIR={path} @R/bin/claude ");
            let config = rows(&all).replacen("slate = slate ", &own, 1);
            bench.write(&format!("{config}[workspace]\nquota = {quota}\n"));
        };
        write("$HOME/blue", &["slate", "b"]);
        bench.expect(&format!("slate tier=build left={blue} runner-up=b"));
        write("@R/home/$WORK", &["slate", "b"]);
        bench.expect(&format!("b tier=build left={other} runner-up=none"));
        write("@R/home/$WORK", &["slate"]);
        let needles = ["no candidate", "slate", "CLAUDE_CONFIG_DIR", "--using"];
        bench.refuses(AUTO, &needles);
    }
}

// Kills: a preview of a start that the taken name forbids.
#[test]
fn a_dry_run_refuses_a_name_that_already_holds_a_seat() {
    let seat = "seat.worker.0=w\nprofile.worker.0=a\nagent_bin.worker.0=claude\n\
                launch_id.worker.0=old\n";
    let bench = Bench::new("pktaken", seat);
    bench.write(&rows(&[("a", "claude", "build")]));
    let dry = [AUTO, &["--dry-run"]].concat();
    let free = choice(&bench.from(&bench.lab.pane, "x", &dry));
    assert_eq!(head(&free), "a tier=build left=unknown runner-up=none");
    let taken = "'w' already holds a seat";
    bench.refuses(&dry, &[taken]);
    let live = bench.pick(AUTO);
    assert!(live.0 == Some(1) && live.2.contains(taken), "{live:?}");
}

// Kills: the name of the worker printed as its profile, a CLIENT:MODEL word printed with its
// client a second time, which `spawn` refuses. A lock that nobody can take stops the seat right
// after its worktree exists; the manual starts prove that.
#[test]
fn the_recovery_command_of_a_kept_worktree_names_the_chosen_profile() {
    let bench = Bench::new("pkkept", "");
    let git = |args: &[&str]| super::cli::git_in(&bench.root.join("proj"), args);
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    let config = rows(&[("b", "claude", "build")]);
    // Profile `b` runs on client `b`, and that approves the client for a model of its own.
    bench.write(&format!(
        "{config}[features]\nworktree = on\ncompose = on\n"
    ));
    fs::create_dir(bench.lab.dir.join("meta.lock")).expect("a lock nobody can take");
    let model = "b:claude-opus-5-5:high";
    for (name, how, using) in [
        ("hand", &["--using", "b"][..], "b"),
        ("direct", &["--using", model][..], model),
        ("w", &AUTO[..4], "b"),
    ] {
        let words = [how, &["--worktree", name, "go"]].concat();
        let out = bench.from(&bench.lab.pane, name, &words);
        assert_eq!(out.0, Some(1), "{name}: {out:?}");
        let said = out.2.replace('\'', "");
        for needle in ["meta lock", &format!("{name} --using {using} --dir ")] {
            assert!(said.contains(needle), "{name}, {needle}: {out:?}");
        }
    }
}

// Kills: a second choice after a refusal at admission. The caller's own config puts `a` on a
// blocked client, the recorded one does not, so only the admission can see the block.
#[test]
fn a_refusal_after_the_choice_ends_the_spawn() {
    let bench = Bench::new("pkonce", "");
    let config = rows(&[("a", "claude", "build"), ("b", "claude", "build")]);
    bench.write(&config);
    bench.week("acct/a", "10");
    bench.week("acct/b", "20");
    bench.expect("a tier=build left=90% runner-up=b");
    let shut = config
        .replacen("a = @R/bin", "shut = @R/bin", 1)
        .replacen("a = a ", "a = shut ", 1);
    bench.file("config", &shut);
    bench.block("shut", "claude");
    let before = bench.state();
    let out = bench.pick(AUTO);
    assert_eq!(out.0, Some(1), "{out:?}");
    assert!(out.2.contains("ae quota clear client-shut"), "{out:?}");
    assert!(!out.1.contains("spawn choice: b"), "{out:?}");
    assert!(bench.state() == before, "a refused spawn left a trace");
}

// Kills: a review by the producer's provider, an unproved producer passed as "different", the
// proof kept for reviews only, a wrong review cell, a dry run that writes the denial or an
// ordinary run that writes it twice. Both refusals share the rig of the start that succeeds.
#[test]
fn a_review_starts_at_another_provider_through_the_real_role_entry() {
    let bench = Bench::new("pkreview", "meta_agent=true\n");
    let outside = bench.world.session("wrk", "wkr", "");
    let config = rows(&[("onyx", "codex", "build"), ("a", "claude", "build")]);
    bench.write(&config);
    bench.rollout("onyx", 1, 30, ("10", "10", ""));
    bench.week("acct/a", "60");
    bench.maker();
    let ask = ["profiles", "--for", "review", "--session", "lab"];
    let ask = [&ask[..], &["--against", "maker"]].concat();
    let (code, proof, err) = bench.ae(&bench.lab.pane, &ask);
    assert_eq!(code, Some(0), "{err}");
    let proven = "producer maker runs gpt-6.2-sol, lab OpenAI";
    assert!(proof.contains(proven), "{proof}");

    let class = |role| ["--role", role, "--size", "S", "--for", "maker"];
    let want = "a tier=build left=40% runner-up=none";
    for role in ["review", "build"] {
        assert_eq!(head(&bench.dry(role, "S", &["--for", "maker"])), want);
    }
    let review = [&class("review")[..], &["check it"]].concat();
    for other in ["nobody", "boss"] {
        let words = ["--role", "review", "--size", "S", "--for", other, "go"];
        bench.refuses(&words, &[other]);
    }

    // The gate in front of the grammar: same words and exit, one audit line for the real run.
    let books = || (ledger(&outside.dir), ledger(&bench.lab.dir));
    let before = books();
    let dry = [&review[..], &["--dry-run"]].concat();
    let quiet = bench.from(&outside.pane, "w", &dry);
    assert_ne!(quiet.0, Some(0), "{quiet:?}");
    assert!(quiet.2.contains("orchestrator role"), "{quiet:?}");
    assert_eq!(books(), before, "a dry run is not journaled");
    let loud = bench.from(&outside.pane, "w", &review);
    assert_eq!((loud.0, &loud.2), (quiet.0, &quiet.2));
    let after = books();
    let added = after.0.strip_prefix(&before.0).expect("an appended line");
    assert_eq!(added.lines().count(), 1, "{added}");
    for fact in ["\"action\":\"refused\"", "\"actor\":\"wkr\""] {
        assert!(added.contains(fact), "{fact}: {added}");
    }
    assert_eq!(after.1, before.1);
    assert_eq!(bench.row("seat.spawned.0"), None);

    bench.write(&rows(&[("onyx", "codex", "build")]));
    bench.refuses(&review, &["no candidate", "onyx", "provider", "--using"]);
    // A Claude command proves its provider; the same command with a foreign variable does not.
    for (reroute, fits) in [
        ("", true),
        ("ANTHROPIC_BASE_URL=http://127.0.0.1:9 ", false),
    ] {
        bench.write(&format!(
            "[profiles]\nbirch = {reroute}CLAUDE_CONFIG_DIR=@R/acct/a @R/bin/claude {OPUS}\n\
             [admission]\nbirch = tier=build {ALL}\n"
        ));
        let line = bench.dry("build", "S", &[]);
        assert!(line.starts_with("birch tier=build "), "{line}");
        for role in ["review", "build"] {
            if fits {
                let line = bench.dry(role, "S", &["--for", "maker"]);
                assert!(line.starts_with("birch tier=build "), "{line}");
            } else {
                let words = [&class(role)[..], &["go"]].concat();
                bench.refuses(&words, &["no candidate", "birch", "provider", "--using"]);
            }
        }
    }
    let tiers = ["chore", "build", "top"].map(|tier| (tier, "claude", tier));
    bench.write(&rows(&tiers));
    for (size, tier) in [("S", "build"), ("M", "build"), ("L", "top")] {
        let line = bench.dry("review", size, &["--for", "maker"]);
        assert!(line.starts_with(&format!("{tier} tier={tier} ")), "{line}");
    }

    bench.write(&config);
    let out = bench.pick(&review);
    assert_eq!(head(&choice(&out)), want);
    let start = &bench.started(1)[0];
    assert_eq!(start[..2], [bench.at("bin/claude"), bench.at("acct/a")]);
    assert_eq!(bench.row("profile.spawned.0").as_deref(), Some("a"));
}
