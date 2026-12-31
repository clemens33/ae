//! Frozen acceptance for composed workers:
//! `spawn <name> --using CLIENT:MODEL[:EFFORT][+mcp=none][+skill=none]`.
//!
//! The oracle is the signed seat contract, never the product's parser. Launch, spawn, stop,
//! resume, relaunch and reseat are real, on a private tmux server. Only the two harnesses are
//! stubs. A stub records its argv, its side and the few variables named in [`RECORD`], and it
//! prints nothing else of its environment. No cell pins the spelling of a persisted row: the
//! argv of the next start and the public roster prove what was recorded.
//!
//! Side `a` holds the executables of the default clients, side `b` those of `cc-work` and
//! `cx-work`. No ordinary seat of the base configuration uses side `b`, so a start there is a
//! start of the composed worker.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Output;
use std::time::{Duration, Instant};

use ae::json::{Value, parse};

use super::{Rig, ae, helper, plant_transcript, skip};
use crate::support::{PANE_WAIT, edit_once, is_shell, pane_command};

const WORKER: &str = "helper";
const BRIEF: &str = "synthetic composed task";
const CONVERSATION: &str = "0199c0de-7070-4890-abcd-ef0123456789";
const SWITCH: &str = "[features]\ncompose = on\n\n";
/// What lets a composed word reach the account of `cc-work`.
const GRANT: &str = "[client_pairs]\nfablex = cc-work\n\n";

/// Every variable a stub may record. The launches here never inherit one from the test's host.
const NAMED: [&str; 6] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "CLAUDE_CODE_EFFORT_LEVEL",
    "ANTHROPIC_MODEL",
    "ENABLE_CLAUDEAI_MCP_SERVERS",
    "CLAUDE_CODE_DISABLE_ARTIFACT",
];

/// One appended line per start: the tool, the side, the named variables and the argv in hex.
const RECORD: &str = r#"{
    my ($side, $tool) = $0 =~ m{/([ab])/(claude|codex)\z} or die "an unknown name: $0";
    my @facts = map {; "$_=" . (defined $ENV{$_} ? '.' . unpack('H*', $ENV{$_}) : '') } qw(__NAMED__);
    my $row = join(' ', $tool, $side, @facts, map {; '.' . unpack('H*', $_) } @ARGV) . "\n";
    open(my $starts, '>>', '__STARTS__') or die "the start log: $!";
    syswrite($starts, $row) == length($row) or die "the start log: $!";
    close($starts);
}
"#;

/// The screen of the launch suite's own fake agent.
const SCREEN: &str = r#"system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h";
my $border = "\xe2\x94\x80" x 400;
my $codex = $0 =~ /codex\z/;
my $ornament = $codex ? "\xe2\x80\xba" : "\xe2\x9d\xaf";
my $nbsp = "\xc2\xa0";
print "\e[H\e[2J";
print "fake agent transcript\r\n"; print "$border\r\n" unless $codex;
print "\e[1m$ornament\e[0m$nbsp\r\n";
if ($codex) { print "\r\n"; } else { print "$border\r\n"; }
print "  fake-model  ~/x\r\n";
while (1) { sleep 1; }
"#;

fn record(rig: &Rig) -> String {
    RECORD
        .replace("__NAMED__", &NAMED.join(" "))
        .replace("__STARTS__", &rig.launched.display().to_string())
}

/// The stubs of both sides. Each runs under an interpreter that carries the tool's own name,
/// so the process table shows a `claude` or a `codex` on macOS and on Linux.
fn install_stubs(rig: &Rig) {
    let tools = rig.scratch.join("tools");
    assert!(fs::create_dir_all(&tools).is_ok(), "SETUP: interpreters");
    for tool in ["claude", "codex"] {
        let native = tools.join(tool);
        assert!(
            fs::copy("/usr/bin/perl", &native).is_ok(),
            "SETUP: an interpreter named {tool}"
        );
        crate::warm::perl(&native);
        for side in ["a", "b"] {
            let dir = rig.bin.join(side);
            assert!(fs::create_dir_all(&dir).is_ok(), "SETUP: side {side}");
            let file = dir.join(tool);
            let body = format!(
                "#!{}\nuse strict;\nuse warnings;\n{}{SCREEN}",
                native.display(),
                record(rig)
            );
            assert!(fs::write(&file, body).is_ok(), "SETUP: {tool} of {side}");
            assert!(
                fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).is_ok(),
                "SETUP: an executable {tool} of {side}"
            );
            crate::warm::script(&file);
        }
    }
}

/// The global configuration. An approved pair grants the account of `cc-work`, and a profile that
/// names the client directly grants the one of `cx-work`.
fn base_config(rig: &Rig) -> String {
    let bin = rig.bin.display();
    format!(
        "[clients]\n\
         claude = {bin}/a/claude\n\
         cc-work = {bin}/b/claude config_home=$HOME/.claude-work\n\
         codex = {bin}/a/codex\n\
         cx-work = {bin}/b/codex config_home=$HOME/.codex-work\n\n\
         [profiles]\nfablex = \"claude --model fable\"\nsolx = \"codex -m sol\"\n\
         otherx = \"claude --model other\"\nsolwork = \"cx-work -m sol\"\n\n\
         {GRANT}{SWITCH}\
         [roster]\nlead = fablex\n\n\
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
}

fn unhex(hex: &str) -> String {
    let bytes: Vec<u8> = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).unwrap_or_default();
            u8::from_str_radix(pair, 16).unwrap_or_else(|why| panic!("SETUP: a start row: {why}"))
        })
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// One start of a harness stub.
#[derive(Clone, Debug)]
struct Start {
    tool: String,
    side: String,
    named: Vec<(String, String)>,
    argv: Vec<String>,
}

impl Start {
    fn read(row: &str) -> Self {
        let mut start = Self {
            tool: String::new(),
            side: String::new(),
            named: Vec::new(),
            argv: Vec::new(),
        };
        for (at, cell) in row.split(' ').enumerate() {
            match (at, cell.split_once('=')) {
                (0, _) => cell.clone_into(&mut start.tool),
                (1, _) => cell.clone_into(&mut start.side),
                // A variable that is not set has an empty cell, an empty one has a dot.
                (_, Some((_, ""))) => {}
                (_, Some((name, value))) => {
                    start.named.push((name.to_owned(), unhex(&value[1..])));
                }
                (_, None) => start.argv.push(unhex(&cell[1..])),
            }
        }
        start
    }

    fn var(&self, name: &str) -> Option<&str> {
        self.named
            .iter()
            .find_map(|(key, value)| (key == name).then_some(value.as_str()))
    }

    /// The lead's own start: the ordinary profile on the default client.
    fn is_ordinary(&self) -> bool {
        self.tool == "claude" && self.side == "a" && self.values(&["--model"]) == ["fable"]
    }

    fn has(&self, flag: &str) -> bool {
        self.argv.iter().any(|word| word == flag)
    }

    /// Every word a harness reads as a value of one of `flags`: the word behind an equals sign,
    /// or the words up to the next option, at most `most` of them.
    fn read_values(&self, flags: &[&str], most: usize) -> Vec<&str> {
        let mut found = Vec::new();
        for (at, word) in self.argv.iter().enumerate() {
            if flags.contains(&word.as_str()) {
                let rest = self.argv[at + 1..].iter().map(String::as_str);
                found.extend(rest.take_while(|next| !next.starts_with('-')).take(most));
            } else if let Some((flag, value)) = word.split_once('=')
                && flags.contains(&flag)
            {
                found.push(value);
            }
        }
        found
    }

    /// The values of an option that takes one.
    fn values(&self, flags: &[&str]) -> Vec<&str> {
        self.read_values(flags, 1)
    }

    /// The tool names this start denies, sorted.
    fn denied(&self) -> Vec<&str> {
        let flags = ["--disallowedTools", "--disallowed-tools"];
        let mut names: Vec<&str> = self
            .read_values(&flags, usize::MAX)
            .into_iter()
            .flat_map(|word| word.split([',', ' ']))
            .filter(|name| !name.is_empty())
            .collect();
        names.sort_unstable();
        names
    }

    /// The values of one Codex configuration key.
    fn settings(&self, key: &str) -> Vec<&str> {
        self.values(&["-c", "--config"])
            .into_iter()
            .filter_map(|word| word.split_once('='))
            .filter(|(name, _)| *name == key)
            .map(|(_, value)| value.trim_matches('"'))
            .collect()
    }
}

/// What a composed word asks for, read without the product's parser. The model compares without
/// its vendor prefix, because the contract leaves the preferred spelling of the word open.
#[derive(Debug, PartialEq, Eq)]
struct Asked {
    client: String,
    model: String,
    effort: Option<String>,
    limits: Vec<String>,
}

#[track_caller]
fn asked(word: &str) -> Asked {
    let mut parts = word.split('+');
    let head: Vec<&str> = parts.next().unwrap_or_default().split(':').collect();
    let (client, model, effort) = match head[..] {
        [client, model] => (client, model, None),
        [client, model, effort] => (client, model, Some(effort.to_owned())),
        _ => panic!("a composed word: {word}"),
    };
    let model = ["claude-", "gpt-"]
        .iter()
        .find_map(|vendor| model.strip_prefix(vendor))
        .unwrap_or(model);
    Asked {
        client: client.to_owned(),
        model: model.to_owned(),
        effort,
        limits: parts.map(str::to_owned).collect(),
    }
}

fn rows<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match value.get(key) {
        Some(Value::Arr(rows)) => rows,
        other => panic!("{key} is a list: {other:?}"),
    }
}

/// What a refusal must leave alone.
#[derive(Debug, PartialEq, Eq)]
struct Facts {
    meta: String,
    events: String,
    panes: Vec<(String, String, String)>,
    starts: usize,
}

/// One live session with an ordinary lead, and the stubs around it.
struct Bench {
    rig: Rig,
    session: &'static str,
}

impl Bench {
    fn new(session: &'static str) -> Self {
        let rig = Rig::new(session, &["claude", "codex"], None);
        for store in [
            ".claude-work",
            ".claude-moved",
            ".codex-work",
            "project/.ae",
        ] {
            assert!(
                fs::create_dir_all(rig.scratch.join(store)).is_ok(),
                "SETUP: {store}"
            );
        }
        install_stubs(&rig);
        let bench = Self { rig, session };
        bench.write_config(&base_config(&bench.rig));
        bench.launch().accepted("SETUP: the session starts");
        bench.start("claude", "a", 1);
        bench
    }

    fn config(&self) -> String {
        fs::read_to_string(&self.rig.config).unwrap_or_default()
    }

    fn write_config(&self, text: &str) {
        assert!(fs::write(&self.rig.config, text).is_ok(), "SETUP: a config");
    }

    /// Change one piece of the global configuration, and answer the text from before.
    #[track_caller]
    fn edit_config(&self, piece: &str, new: &str) -> String {
        let before = self.config();
        self.write_config(&edit_once(&before, piece, new));
        before
    }

    /// The project's own configuration file, which never decides about a composed seat.
    fn write_overlay(&self, text: &str) {
        assert!(
            fs::write(self.rig.project.join(".ae/config"), text).is_ok(),
            "SETUP: a project configuration"
        );
    }

    fn client_row(&self) -> String {
        format!(
            "cc-work = {}/b/claude config_home=$HOME/.claude-work\n",
            self.rig.bin.display()
        )
    }

    /// Start the session, or resume it after a stop.
    fn launch(&self) -> Said {
        let socket = self.rig.sock.display().to_string();
        let tail = ["--local", self.session];
        let mut command = self
            .rig
            .launch_command_with_server("socket", &socket, &tail);
        for name in NAMED {
            command.env_remove(name);
        }
        let output = command
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        Said::of(&output)
    }

    fn spawn(&self, name: &str, word: &str) -> Said {
        let output = helper(&self.rig.dir(self.session).join("spawn"))
            .args([name, "--using", word, "--", BRIEF])
            .env("HOME", &self.rig.scratch)
            .env("TMUX_TMPDIR", &self.rig.scratch)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_SENDER_OVERRIDE")
            .output()
            .unwrap_or_else(|why| panic!("the spawn helper should run: {why}"));
        Said::of(&output)
    }

    /// A public command from a shell outside ae.
    fn human(&self, args: &[&str]) -> Said {
        let output = ae()
            .env("HOME", &self.rig.scratch)
            .env("AE_HOME", &self.rig.home)
            .env("CONFIG_FILE", &self.rig.config)
            .env("TMUX_TMPDIR", &self.rig.scratch)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_SENDER_OVERRIDE")
            .args(args)
            .output()
            .unwrap_or_else(|why| panic!("the public command should run: {why}"));
        Said::of(&output)
    }

    #[track_caller]
    fn stop(&self) {
        self.human(&["stop", self.session])
            .accepted("the session stops");
    }

    fn relaunch(&self) -> Said {
        self.human(&[&format!("@{}", self.session), "relaunch", WORKER])
    }

    fn reseat(&self, choice: &[&str]) -> Said {
        self.human(&[&["reseat", self.session, WORKER][..], choice].concat())
    }

    /// Every start so far, of either harness on either side, in order.
    fn log(&self) -> Vec<Start> {
        fs::read_to_string(&self.rig.launched)
            .unwrap_or_default()
            .lines()
            .map(Start::read)
            .collect()
    }

    fn starts(&self, tool: &str, side: &str) -> Vec<Start> {
        let mut found = self.log();
        found.retain(|start| start.tool == tool && start.side == side);
        found
    }

    /// Start number `count` of `tool` on `side`, once it has happened.
    #[track_caller]
    fn start(&self, tool: &str, side: &str, count: usize) -> Start {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let seen = self.starts(tool, side);
            if let Some(start) = seen.get(count - 1) {
                return start.clone();
            }
            assert!(
                Instant::now() < deadline,
                "start {count} of {tool} on side {side}: {seen:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Everything that started after the first `known` starts, with time for a late one. It
    /// covers both harnesses on both sides, so no substitute of any kind goes unseen.
    fn starts_after(&self, known: usize) -> Vec<Start> {
        std::thread::sleep(Duration::from_secs(2));
        self.log().split_off(known)
    }

    fn pane(&self) -> String {
        let panes = self.rig.panes(self.session);
        let Some((pane, _, _)) = panes.iter().find(|(_, _, agent)| agent == WORKER) else {
            panic!("the worker has a pane: {panes:?}");
        };
        pane.clone()
    }

    /// The worker's harness has exited, and its pane is back at a shell.
    fn end_worker(&self) {
        let pane = self.pane();
        assert!(
            self.rig
                .tmux(&["respawn-pane", "-k", "-t", &pane, "exec /bin/sh"])
                .0,
            "SETUP: the harness exits"
        );
        pane_command(
            |args| self.rig.tmux(args),
            &pane,
            Instant::now() + PANE_WAIT,
            is_shell,
        );
    }

    /// The composed words that the public roster shows for `name`.
    #[track_caller]
    fn roster_words(&self, name: &str) -> Vec<Asked> {
        let said = self.human(&["list", "--json"]);
        said.accepted("the roster");
        let listing = parse(&said.out).unwrap_or_else(|why| panic!("list JSON: {why:?}"));
        let seat = rows(&listing, "sessions")
            .iter()
            .filter(|entry| entry.get_str("name") == Some(self.session))
            .flat_map(|entry| rows(entry, "agents"))
            .find(|seat| seat.get_str("name") == Some(name))
            .unwrap_or_else(|| panic!("{name} is on the roster: {said:?}"))
            .render();
        seat.split(['"', ' '])
            .filter(|token| token.starts_with("cc-work:") || token.starts_with("cx-work:"))
            .map(asked)
            .collect()
    }

    #[track_caller]
    fn assert_roster(&self, word: &str) {
        let seen = self.roster_words(WORKER);
        assert!(
            !seen.is_empty() && seen.iter().all(|shown| *shown == asked(word)),
            "the roster shows {word}: {seen:?}"
        );
    }

    fn store(&self, name: &str) -> String {
        let store = fs::canonicalize(self.rig.scratch.join(name))
            .unwrap_or_else(|why| panic!("SETUP: the store {name}: {why}"));
        store.display().to_string()
    }

    /// `start` runs the model that every Claude request here names, on the account of its
    /// client, with exactly this effort and exactly these categories switched off.
    #[track_caller]
    fn assert_claude(&self, start: &Start, effort: Option<&str>, off: &[&str]) {
        let store = self.store(".claude-work");
        assert_eq!(
            start.var("CLAUDE_CONFIG_DIR"),
            Some(store.as_str()),
            "the account of the client: {start:?}"
        );
        assert_eq!(
            start.values(&["--model"]),
            ["claude-fable-5-2"],
            "{start:?}"
        );
        let efforts = start.values(&["--effort"]);
        assert_eq!(efforts, effort.as_slice(), "{start:?}");
        assert!(
            !start.has("--disable-slash-commands"),
            "a pane keeps its interactive commands: {start:?}"
        );
        let mut denied = Vec::new();
        if off.contains(&"skill") {
            denied.push("Skill");
            denied.push("Workflow");
        }
        if off.contains(&"mcp") {
            denied.push("mcp__*");
        }
        assert_eq!(start.denied(), denied, "the denied tools: {start:?}");
        let servers: Vec<Option<Value>> = start
            .read_values(&["--mcp-config"], usize::MAX)
            .into_iter()
            .map(|text| parse(text).ok())
            .collect();
        let switches = (
            start.has("--strict-mcp-config"),
            start.has("--no-chrome"),
            start.var("ENABLE_CLAUDEAI_MCP_SERVERS"),
            start.var("CLAUDE_CODE_DISABLE_ARTIFACT"),
        );
        if off.contains(&"mcp") {
            let none = Value::obj([("mcpServers", Value::Obj(Vec::new()))]);
            assert_eq!(servers, [Some(none)], "no configured server: {start:?}");
            assert_eq!(
                switches,
                (true, true, Some("false"), Some("1")),
                "{start:?}"
            );
        } else {
            assert!(servers.is_empty(), "inherited servers: {start:?}");
            assert_eq!(switches, (false, false, None, None), "{start:?}");
        }
    }

    #[track_caller]
    fn assert_codex(&self, start: &Start, effort: Option<&str>) {
        let store = self.store(".codex-work");
        assert_eq!(start.var("CODEX_HOME"), Some(store.as_str()), "{start:?}");
        let models = start.values(&["-m", "--model"]);
        assert_eq!(models, ["gpt-6.2-sol"], "{start:?}");
        let efforts = start.settings("model_reasoning_effort");
        assert_eq!(efforts, effort.as_slice(), "{start:?}");
    }

    fn facts(&self) -> Facts {
        let events = self.rig.dir(self.session).join("events.jsonl");
        Facts {
            meta: self.rig.meta(self.session),
            events: fs::read_to_string(events).unwrap_or_default(),
            panes: self.rig.panes(self.session),
            starts: self.log().len(),
        }
    }

    /// `word` is refused, nothing is created, and the message says `reason` in its own words
    /// (an echo of the request does not count) and names `subject`. Answers the message.
    #[track_caller]
    fn assert_refused(&self, word: &str, reason: &str, subject: &str) -> String {
        let before = self.facts();
        let said = self.spawn(WORKER, word);
        assert!(matches!(said.code, Some(1 | 2)), "{word}: {said:?}");
        assert_eq!(self.facts(), before, "{word} creates nothing: {said:?}");
        let own_words = said.err.replace(word, "").to_lowercase();
        assert!(own_words.contains(reason), "{word}, {reason}: {said:?}");
        assert!(said.err.contains(subject), "{word}, {subject}: {said:?}");
        said.err
    }
}

#[test]
fn a_composed_claude_worker_starts_on_its_client_model_and_effort() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssclaude");
    let known = bench.log().len();
    bench
        .spawn(WORKER, "cc-work:fable-5-2:high")
        .accepted("a composed Claude worker");
    bench.assert_claude(&bench.start("claude", "b", 1), Some("high"), &[]);
    bench.assert_roster("cc-work:fable-5-2:high");
    let fresh = bench.starts_after(known);
    assert_eq!(fresh.len(), 1, "one worker, one start: {fresh:?}");
}

#[test]
fn a_composed_codex_worker_gets_its_request_and_its_brief() {
    if skip() {
        return;
    }
    let bench = Bench::new("sscodex");
    bench
        .spawn(WORKER, "cx-work:gpt-6.2-sol:xhigh")
        .accepted("a composed Codex worker");
    let start = bench.start("codex", "b", 1);
    bench.assert_codex(&start, Some("xhigh"));
    let last = start.argv.last().map(String::as_str).unwrap_or_default();
    assert!(last.contains(BRIEF), "the first turn comes last: {start:?}");
    bench.assert_roster("cx-work:gpt-6.2-sol:xhigh");
}

#[test]
fn an_omitted_effort_is_neither_guessed_nor_recorded() {
    if skip() {
        return;
    }
    for (session, tool, word) in [
        ("ssnoeffcc", "claude", "cc-work:fable-5-2"),
        ("ssnoeffcx", "codex", "cx-work:gpt-6.2-sol"),
    ] {
        let bench = Bench::new(session);
        bench.spawn(WORKER, word).accepted(word);
        let start = bench.start(tool, "b", 1);
        if tool == "claude" {
            bench.assert_claude(&start, None, &[]);
        } else {
            bench.assert_codex(&start, None);
        }
        bench.assert_roster(word);
    }
}

/// A short name is a way to ask, never what is kept: the roster and each later start show the
/// full model that it meant at admission.
#[test]
fn a_short_model_name_is_recorded_as_the_full_model() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssshort");
    let full = "cc-work:claude-haiku-5-5:high";
    bench
        .spawn(WORKER, "cc-work:haiku-5:high")
        .accepted("a unique short name");
    let first = bench.start("claude", "b", 1);
    bench.assert_roster(full);
    bench.end_worker();
    bench.relaunch().accepted("a relaunch from the record");
    for start in [first, bench.start("claude", "b", 2)] {
        let models = start.values(&["--model"]);
        assert_eq!(models, ["claude-haiku-5-5"], "{start:?}");
    }
    bench.assert_roster(full);
}

#[test]
fn switched_off_categories_reach_the_first_claude_start() {
    if skip() {
        return;
    }
    let bench = Bench::new("sslimits");
    // A pattern that reaches a shell without quotes would become this name.
    fs::write(bench.rig.project.join("mcp__decoy"), "").expect("SETUP: a file to match");
    bench
        .spawn(WORKER, "cc-work:fable-5-2:high+skill=none+mcp=none")
        .accepted("both categories off, in either order");
    bench.assert_claude(
        &bench.start("claude", "b", 1),
        Some("high"),
        &["mcp", "skill"],
    );
    bench.assert_roster("cc-work:fable-5-2:high+mcp=none+skill=none");
    bench
        .spawn("second", "cc-work:fable-5-2:high+skill=none")
        .accepted("one category off");
    bench.assert_claude(&bench.start("claude", "b", 2), Some("high"), &["skill"]);
}

/// The variable outranks `--effort` in Claude Code, so a child with an explicit effort must not
/// inherit it. Without one, the operator's own variable stays, as every other variable does.
#[test]
fn an_explicit_effort_wins_over_an_inherited_effort_variable() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssambient");
    for (name, value) in [
        ("CLAUDE_CODE_EFFORT_LEVEL", "low"),
        ("ANTHROPIC_MODEL", "inherited-model"),
    ] {
        assert!(
            bench
                .rig
                .tmux(&["set-environment", "-t", bench.session, name, value])
                .0,
            "SETUP: {name} in the panes"
        );
    }
    let inherited = |start: &Start| {
        ["CLAUDE_CODE_EFFORT_LEVEL", "ANTHROPIC_MODEL"]
            .map(|name| start.var(name).map(str::to_owned))
    };
    let model = Some("inherited-model".to_owned());
    bench
        .spawn(WORKER, "cc-work:fable-5-2:high")
        .accepted("an explicit effort");
    let first = bench.start("claude", "b", 1);
    assert_eq!(inherited(&first), [None, model.clone()], "{first:?}");
    bench
        .spawn("second", "cc-work:fable-5-2")
        .accepted("no effort");
    let second = bench.start("claude", "b", 2);
    let kept = [Some("low".to_owned()), model.clone()];
    assert_eq!(inherited(&second), kept, "{second:?}");
    bench.end_worker();
    bench.relaunch().accepted("the worker starts again");
    let third = bench.start("claude", "b", 3);
    assert_eq!(inherited(&third), [None, model], "{third:?}");
}

#[test]
fn a_stopped_composed_worker_resumes_as_the_same_seat() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssresume");
    let client = bench.rig.bin.join("b/claude");
    let script = fs::read_to_string(&client).expect("Claude stub");
    let probe = r#"if (@ARGV == 1 && $ARGV[0] eq '--version') { print "2.1.358 (Claude Code)\n"; exit 0; }"#;
    let body = edit_once(&script, "use strict;", &format!("use strict;\n{probe}"));
    fs::write(client, body).expect("version probe");
    let word = "cc-work:fable-5-2:high+mcp=none+skill=none";
    bench.spawn(WORKER, word).accepted("a composed worker");
    let first = bench.start("claude", "b", 1);
    let id = first.values(&["--session-id"]).concat();
    assert!(!id.is_empty(), "the first start opens one: {first:?}");
    // The conversation is only in the store of the client, so a resume of it proves the account
    // that ae itself reads, beside the one the harness is handed.
    let project = fs::canonicalize(&bench.rig.project).expect("SETUP: the project");
    plant_transcript(&bench.rig.scratch.join(".claude-work"), &project, &id);
    bench.edit_config(
        "[profiles]",
        "[prompt]\ninstructions = Count twice.\n[profiles]",
    );
    bench.stop();
    bench.launch().accepted("the session resumes");
    let again = bench.start("claude", "b", 2);
    bench.assert_claude(&again, Some("high"), &["mcp", "skill"]);
    assert_eq!(again.values(&["--system-prompt-snapshot"]), ["off"]);
    assert_eq!(again.values(&["--resume"]), [id.as_str()], "{again:?}");
    bench.assert_roster(word);
}

/// A relaunch has no launch snapshot: it reads the record and the configuration again. A product
/// that keeps the request only in the first launch fails here.
#[test]
fn relaunch_rebuilds_the_request_or_refuses_to_start() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssrelaunch");
    let word = "cc-work:fable-5-2:high+mcp=none+skill=none";
    bench.spawn(WORKER, word).accepted("a composed worker");
    bench.start("claude", "b", 1);
    bench.end_worker();
    bench.relaunch().accepted("a relaunch from the record");
    bench.assert_claude(
        &bench.start("claude", "b", 2),
        Some("high"),
        &["mcp", "skill"],
    );
    bench.end_worker();
    let client = bench.client_row();
    let moved = client.replace(".claude-work", ".claude-moved");
    for (piece, new, cause) in [
        ("compose = on\n", "compose = off\n", "compose"),
        (client.as_str(), "", "cc-work"),
        (client.as_str(), moved.as_str(), "cc-work"),
        (GRANT, "", "cc-work"),
    ] {
        let known = bench.log().len();
        let healthy = bench.edit_config(piece, new);
        let said = bench.relaunch();
        assert_ne!(said.code, Some(0), "{cause}: {said:?}");
        assert!(said.text().contains(cause), "{cause}: {said:?}");
        let fresh = bench.starts_after(known);
        assert!(fresh.is_empty(), "{cause}, nothing starts: {fresh:?}");
        bench.write_config(&healthy);
    }
    bench.relaunch().accepted("the restored configuration");
    bench.assert_claude(
        &bench.start("claude", "b", 3),
        Some("high"),
        &["mcp", "skill"],
    );
    bench.assert_roster(word);
}

/// A session comes back while its composed worker cannot: the lead runs, the worker stays on
/// the roster with its request and does not start, and the repaired configuration brings back
/// the identical seat.
#[track_caller]
fn held_until_repaired(session: &'static str, trouble: impl Fn(&Bench) -> String, causes: &[&str]) {
    let bench = Bench::new(session);
    let word = "cc-work:fable-5-2:high+mcp=none+skill=none";
    bench.spawn(WORKER, word).accepted("a composed worker");
    bench.start("claude", "b", 1);
    bench.stop();
    let known = bench.log().len();
    let healthy = trouble(&bench);
    let said = bench.launch();
    said.accepted("the session comes back with its lead");
    bench.start("claude", "a", 2);
    let text = said.text();
    assert!(
        text.contains(WORKER) && causes.iter().any(|cause| text.contains(cause)),
        "which seat is held, and why ({causes:?}): {said:?}"
    );
    let fresh = bench.starts_after(known);
    assert!(
        fresh.len() == 1 && fresh.iter().all(Start::is_ordinary),
        "only the lead starts, nothing in the worker's place: {fresh:?}"
    );
    bench.assert_roster(word);
    bench.stop();
    bench.write_config(&healthy);
    bench.launch().accepted("the repaired session");
    bench.assert_claude(
        &bench.start("claude", "b", 2),
        Some("high"),
        &["mcp", "skill"],
    );
    bench.assert_roster(word);
}

#[test]
fn a_resume_with_compose_off_holds_only_the_composed_worker() {
    if skip() {
        return;
    }
    held_until_repaired(
        "ssheldoff",
        |bench| bench.edit_config("compose = on\n", "compose = off\n"),
        &["compose"],
    );
}

#[test]
fn a_resume_without_the_client_holds_only_the_composed_worker() {
    if skip() {
        return;
    }
    held_until_repaired(
        "ssheldgone",
        |bench| bench.edit_config(&bench.client_row(), ""),
        &["cc-work"],
    );
}

#[test]
fn a_resume_after_the_account_moved_holds_only_the_composed_worker() {
    if skip() {
        return;
    }
    held_until_repaired(
        "ssheldmoved",
        |bench| bench.edit_config("/.claude-work\n", "/.claude-moved\n"),
        &["cc-work", ".claude-moved"],
    );
}

/// The grant is read again at every recovery. The label and its account are still there.
#[test]
fn a_resume_without_the_grant_holds_only_the_composed_worker() {
    if skip() {
        return;
    }
    held_until_repaired(
        "ssheldgrant",
        |bench| bench.edit_config(GRANT, ""),
        &["[client_pairs]", "[profiles]"],
    );
}

/// The account moves after the word is admitted and before the worker's first start. The tmux
/// server itself makes the edit, in the queue of the command that opens the worker's window.
/// The changed account is rejected: a start from the admitted snapshot is as wrong as one on the
/// new account.
#[test]
fn an_account_moved_before_the_first_start_starts_nothing() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssrace");
    let moved = edit_once(&bench.config(), "/.claude-work\n", "/.claude-moved\n");
    let staged = bench.rig.scratch.join("moved.config");
    fs::write(&staged, &moved).expect("SETUP: the later configuration");
    let edit = format!(
        "run-shell 'cp {} {}'",
        staged.display(),
        bench.rig.config.display()
    );
    let hook = "after-new-window[97]";
    assert!(
        bench
            .rig
            .tmux(&["set-option", "-t", bench.session, hook, &edit])
            .0,
        "SETUP: the edit"
    );
    let known = bench.log().len();
    let said = bench.spawn(WORKER, "cc-work:fable-5-2:high");
    assert_eq!(
        bench.config(),
        moved,
        "an admitted word opens a window, and then the account moves: {said:?}"
    );
    let fresh = bench.starts_after(known);
    assert!(
        fresh.is_empty(),
        "no harness starts, on either account: {fresh:?}"
    );
}

#[test]
fn a_word_that_cannot_be_honored_creates_no_seat() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssrefuse");
    for (word, reason, subject) in [
        ("ghost:fable-5-2", "client", "ghost"),
        ("cc-work:no-such-model", "model", "no-such-model"),
        ("cc-work:fable-5-2+mcp=files", "mcp", "cc-work"),
        ("cx-work:gpt-6.2-sol+mcp=none", "mcp", "cx-work"),
        ("cx-work:gpt-6.2-sol+skill=none", "skill", "cx-work"),
    ] {
        bench.assert_refused(word, reason, subject);
    }
}

/// A label with its own `config_home` is another account. A composed word reaches it only where
/// the operator's global file already lets a profile of the same harness run there.
#[test]
fn another_account_needs_a_grant_in_the_global_file() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssgrant");
    bench.write_overlay(GRANT);
    let granted = bench.config();
    let word = "cc-work:fable-5-2:high";
    for rows in [
        "",
        "[client_pairs]\nno-such-profile = cc-work\n\n",
        "[client_pairs]\nsolx = cc-work\n\n",
        "[client_pairs]\nfablex = cc-work\nfablex = cc-work\n\n",
    ] {
        bench.write_config(&edit_once(&granted, GRANT, rows));
        let message = bench.assert_refused(word, "cc-work", "config");
        assert!(
            message.contains("[client_pairs]") || message.contains("[profiles]"),
            "the line that would grant it, for {rows:?}: {message}"
        );
    }
    let direct = "[profiles]\ndirect = \"cc-work --model fable\"\n\n";
    bench.write_config(&edit_once(&granted, GRANT, direct));
    bench
        .spawn(WORKER, word)
        .accepted("a direct global profile");
    bench.assert_claude(&bench.start("claude", "b", 1), Some("high"), &[]);
    bench
        .spawn("second", "claude:fable-5-2:high")
        .accepted("the default account needs no grant");
    let own = bench.start("claude", "a", 2);
    assert_eq!(own.values(&["--model"]), ["claude-fable-5-2"], "{own:?}");
}

#[test]
fn only_the_global_switch_turns_composition_on() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssswitch");
    bench.write_overlay(SWITCH);
    let on = bench.config();
    for off in [
        "",
        "[features]\ncompose = off\n\n",
        "[features]\ncompose = On\n\n",
    ] {
        bench.write_config(&edit_once(&on, SWITCH, off));
        let word = "cc-work:fable-5-2:high";
        bench.assert_refused(word, "compose", "ae features compose on");
    }
}

#[test]
fn a_project_file_never_redefines_the_client() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssoverlay");
    bench.write_overlay(&format!(
        "[clients]\ncc-work = {}/a/claude config_home=$HOME/.claude-moved\n",
        bench.rig.bin.display()
    ));
    let known = bench.log().len();
    bench
        .spawn(WORKER, "cc-work:fable-5-2:high")
        .accepted("the global client");
    bench.assert_claude(&bench.start("claude", "b", 1), Some("high"), &[]);
    let fresh = bench.starts_after(known);
    assert_eq!(fresh.len(), 1, "never the project's executable: {fresh:?}");
}

/// The composed word as the session record spells it, whatever row holds it.
#[track_caller]
fn recorded_word(meta: &str) -> String {
    meta.lines()
        .find_map(|line| line.find("cc-work:").map(|at| &line[at..]))
        .and_then(|tail| tail.split([' ', '"', '\t']).next())
        .unwrap_or_else(|| panic!("the session record holds the composed word: {meta}"))
        .to_owned()
}

#[test]
fn a_damaged_request_starts_nothing_in_its_place() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssdamage");
    bench
        .spawn(WORKER, "cc-work:fable-5-2:high")
        .accepted("a composed worker");
    bench.start("claude", "b", 1);
    bench.stop();
    let path = bench.rig.dir(bench.session).join("meta");
    let sound = bench.rig.meta(bench.session);
    let word = recorded_word(&sound);
    for damage in ["cc-work::high".to_owned(), format!("{word}+tool=none")] {
        let known = bench.log().len();
        fs::write(&path, sound.replace(&word, &damage)).expect("SETUP: a damaged record");
        let said = bench.launch();
        // The whole session may refuse a damaged record, so the lead starts once or not at all.
        let fresh = bench.starts_after(known);
        assert!(
            fresh.len() <= 1 && fresh.iter().all(Start::is_ordinary),
            "{damage}, at most the lead starts: {fresh:?} {said:?}"
        );
        if bench
            .rig
            .sessions()
            .iter()
            .any(|name| name == bench.session)
        {
            bench.stop();
        }
    }
    // The control: the damage alone kept the worker from starting.
    fs::write(&path, &sound).expect("SETUP: the sound record");
    bench.launch().accepted("the sound record");
    bench.assert_claude(&bench.start("claude", "b", 2), Some("high"), &[]);
}

#[test]
fn a_reseat_takes_a_composed_word_and_keeps_it() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssmove");
    bench.spawn(WORKER, "fablex").accepted("an ordinary worker");
    bench.start("claude", "a", 2);
    bench.end_worker();
    // A Claude that had a turn keeps a transcript, and a move to another account copies it. The
    // stub writes none. ae looks for it under the work dir as the record spells it.
    let id = worker_row(&bench, "harness_session");
    plant_transcript(&bench.rig.scratch.join(".claude"), &bench.rig.project, &id);
    let word = "cc-work:fable-5-2:high+skill=none";
    bench
        .reseat(&["--using", word])
        .accepted("a composed destination");
    bench.assert_claude(&bench.start("claude", "b", 1), Some("high"), &["skill"]);
    bench.assert_roster(word);
    bench.stop();
    bench.launch().accepted("the moved session resumes");
    bench.assert_claude(&bench.start("claude", "b", 2), Some("high"), &["skill"]);
}

/// An ordinary profile is the way out, also when the composed source no longer resolves. It
/// clears the composition, so no later start brings it back.
#[test]
fn an_ordinary_profile_replaces_a_composed_worker_whose_client_is_gone() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssexit");
    bench
        .spawn(WORKER, "cc-work:fable-5-2:high+mcp=none+skill=none")
        .accepted("a composed worker");
    bench.start("claude", "b", 1);
    bench.end_worker();
    let healthy = bench.edit_config(&bench.client_row(), "");
    bench
        .reseat(&["--using", "fablex"])
        .accepted("an ordinary profile");
    bench.start("claude", "a", 2);
    // With the client back, a request that survived the move would show itself.
    bench.write_config(&healthy);
    let left = bench.roster_words(WORKER);
    assert!(left.is_empty(), "the request is cleared: {left:?}");
    bench.stop();
    let known = bench.log().len();
    bench.launch().accepted("the session resumes");
    bench.start("claude", "a", 4);
    let fresh = bench.starts_after(known);
    assert_eq!(fresh.len(), 2, "the lead and the worker: {fresh:?}");
    for start in bench.starts("claude", "a").iter().chain(&fresh) {
        assert!(start.is_ordinary(), "{start:?}");
        assert!(start.values(&["--effort"]).is_empty(), "{start:?}");
        assert!(start.denied().is_empty(), "{start:?}");
        assert!(!start.has("--strict-mcp-config"), "{start:?}");
    }
}

/// The Codex conversation of the worker, as Codex writes it and as its first turn registers it.
fn register_conversation(bench: &Bench) {
    let meta = bench.rig.meta(bench.session);
    let row = |key: &str| {
        meta.lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap_or_else(|| panic!("SETUP: {key} in {meta}"))
    };
    let floor = row("capture_floor.spawned.0=")
        .parse::<i64>()
        .unwrap_or_else(|why| panic!("SETUP: the capture floor: {why}"));
    let token = row("launch_id.spawned.0=");
    let born = ae::time::Timestamp::from_epoch(floor).to_string();
    let day = bench
        .rig
        .scratch
        .join(".codex-work/sessions")
        .join(born[..10].replace('-', "/"));
    assert!(fs::create_dir_all(&day).is_ok(), "SETUP: a rollout day");
    let cwd = Value::str(bench.rig.project.to_string_lossy()).render();
    let rollout = format!(
        "{{\"timestamp\":\"{born}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{CONVERSATION}\",\"cwd\":{cwd}}}}}\n\
         {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\
         \"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={token}\"}}]}}}}\n"
    );
    assert!(
        fs::write(day.join(format!("rollout-{CONVERSATION}.jsonl")), rollout).is_ok(),
        "SETUP: a rollout"
    );
    let output = helper(&bench.rig.dir(bench.session).join("_register-sid"))
        .args(["spawned.0", CONVERSATION])
        .env("HOME", &bench.rig.scratch)
        .output()
        .unwrap_or_else(|why| panic!("the registration should run: {why}"));
    Said::of(&output).accepted("SETUP: the registration");
}

/// The Codex of side `b` becomes the suite's realistic one, which draws a pasted turn: a
/// reseat proves its turn on the screen. It records its starts as the plain stub does.
fn draw_codex(rig: &Rig, file: &Path) {
    crate::codexfake::install(
        file,
        &rig.scratch,
        crate::codexfake::Plan {
            frames: crate::codexfake::AT_80,
            ..crate::codexfake::Plan::KNOWN
        },
    );
    let fake = fs::read_to_string(file).unwrap_or_default();
    let head = "#!/usr/bin/perl\nuse strict;\nuse warnings;\n";
    let own = format!(
        "#!{}\nuse strict;\nuse warnings;\n{}",
        rig.scratch.join("tools/codex").display(),
        record(rig)
    );
    assert!(
        fs::write(file, edit_once(&fake, head, &own)).is_ok(),
        "SETUP: a Codex that draws"
    );
    crate::warm::script(file);
}

#[test]
fn a_tier_edit_keeps_the_composed_request() {
    if skip() {
        return;
    }
    let bench = Bench::new("sstier");
    draw_codex(&bench.rig, &bench.rig.bin.join("b/codex"));
    let word = "cx-work:gpt-6.2-sol:xhigh";
    bench
        .spawn(WORKER, word)
        .accepted("a composed Codex worker");
    let first = bench.start("codex", "b", 1);
    assert!(first.settings("service_tier").is_empty(), "{first:?}");
    register_conversation(&bench);
    // The frames of the fake are 80 columns wide.
    let pane = bench.pane();
    assert!(
        bench
            .rig
            .tmux(&["resize-window", "-t", &pane, "-x", "80", "-y", "24"])
            .0,
        "SETUP: the width of the frames"
    );
    bench.end_worker();
    bench.reseat(&["--fast"]).accepted("a tier edit alone");
    let again = bench.start("codex", "b", 2);
    bench.assert_codex(&again, Some("xhigh"));
    assert_eq!(again.settings("service_tier"), ["priority"], "{again:?}");
    bench.assert_roster(word);
}

/// Control, green before and after: compose changes nothing for profiles and approved pairs.
#[test]
fn profiles_and_approved_pairs_ignore_the_compose_switch() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssplain");
    bench.spawn("plain", "fablex").accepted("a profile");
    bench.spawn("pair", "fablex@cc-work").accepted("a pair");
    bench.edit_config("compose = on\n", "compose = off\n");
    bench
        .spawn("late", "fablex@cc-work")
        .accepted("compose off");
    let account = bench.store(".claude-work");
    let pairs = [bench.start("claude", "b", 1), bench.start("claude", "b", 2)];
    for start in &pairs {
        assert_eq!(start.var("CLAUDE_CONFIG_DIR"), Some(account.as_str()));
    }
    for start in pairs.iter().chain([&bench.start("claude", "a", 2)]) {
        assert_eq!(start.values(&["--model"]), ["fable"], "{start:?}");
        assert!(start.values(&["--effort"]).is_empty(), "{start:?}");
        assert!(start.denied().is_empty(), "{start:?}");
    }
    for name in ["plain", "pair", "late"] {
        let shown = bench.roster_words(name);
        assert!(shown.is_empty(), "{name} is not composed: {shown:?}");
    }
}

/// Control, green before and after: the switch approves no pair that the operator did not.
#[test]
fn an_unapproved_pair_stays_refused_with_compose_on() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssroutes");
    let before = bench.facts();
    let said = bench.spawn(WORKER, "otherx@cc-work");
    assert_eq!(said.code, Some(1), "a pair without approval: {said:?}");
    assert_eq!(bench.facts(), before, "{said:?}");
}

/// A supplement to the frozen suite: a composed Codex worker survives a stop of its whole session
/// too. Its conversation is only in the store of its client, so the resume proves the account
/// that ae itself reads, beside the one the harness is handed.
#[test]
fn a_stopped_composed_codex_worker_resumes_as_the_same_seat() {
    if skip() {
        return;
    }
    let bench = Bench::new("sscodexres");
    let word = "cx-work:gpt-6.2-sol:xhigh";
    bench.spawn(WORKER, word).accepted("a composed worker");
    bench.start("codex", "b", 1);
    register_conversation(&bench);
    bench.stop();
    draw_codex(&bench.rig, &bench.rig.bin.join("b/codex"));
    bench.launch().accepted("the session resumes");
    let again = bench.start("codex", "b", 2);
    bench.assert_codex(&again, Some("xhigh"));
    assert_eq!(again.values(&["resume"]), [CONVERSATION], "{again:?}");
    bench.assert_roster(word);
}

/// A second supplement. One edited row of the record names a preset that the operator did approve
/// for the same account. Nothing is malformed then, yet the request is gone, so the worker stays
/// down. That also holds on the record that a first recovery has written again.
#[test]
fn an_approved_preset_in_a_composed_record_starts_no_worker() {
    if skip() {
        return;
    }
    let grants = "[client_pairs]\nfablex = cc-work\nsolx = cx-work\n\n";
    // The control: on these grants both presets do start on the two accounts.
    let control = Bench::new("sspreset");
    control.edit_config(GRANT, grants);
    for (tool, name, pair, account, store) in [
        (
            "claude",
            WORKER,
            "fablex@cc-work",
            "CLAUDE_CONFIG_DIR",
            ".claude-work",
        ),
        (
            "codex",
            "coder",
            "solx@cx-work",
            "CODEX_HOME",
            ".codex-work",
        ),
    ] {
        control.spawn(name, pair).accepted("an approved preset");
        let start = control.start(tool, "b", 1);
        let home = control.store(store);
        assert_eq!(start.var(account), Some(home.as_str()), "{start:?}");
    }
    let approved = control.rig.meta(control.session);
    drop(control);

    let bench = Bench::new("ssdowngrade");
    bench.edit_config(GRANT, grants);
    bench
        .spawn(WORKER, "cc-work:fable-5-2:high+mcp=none+skill=none")
        .accepted("a composed Claude worker");
    bench
        .spawn("coder", "cx-work:gpt-6.2-sol:xhigh")
        .accepted("a composed Codex worker");
    bench.start("claude", "b", 1);
    bench.start("codex", "b", 1);
    bench.stop();
    let path = bench.rig.dir(bench.session).join("meta");
    let sound = bench.rig.meta(bench.session);
    let mut rows: Vec<&str> = sound.lines().collect();
    for key in ["profile.spawned.0=", "profile.spawned.1="] {
        let preset = approved.lines().find(|row| row.starts_with(key));
        let place = rows.iter().position(|row| row.starts_with(key));
        let (Some(preset), Some(place)) = (preset, place) else {
            panic!("SETUP: {key} in both records: {approved}\n{sound}");
        };
        assert_ne!(rows[place], preset, "SETUP: a composed row");
        rows[place] = preset;
    }
    fs::write(&path, rows.join("\n") + "\n").expect("SETUP: a downgraded record");
    for recovery in ["the first recovery", "one more, on what the first left"] {
        let known = bench.log().len();
        let said = bench.launch();
        let seat = format!("@{}", bench.session);
        let tried = [WORKER, "coder"].map(|name| bench.human(&[&seat, "relaunch", name]));
        // As with any damaged record, the lead starts once or the whole session refuses.
        let fresh = bench.starts_after(known);
        assert!(
            fresh.len() <= 1 && fresh.iter().all(Start::is_ordinary),
            "{recovery}, no worker starts: {fresh:?} {said:?} {tried:?}"
        );
        if bench
            .rig
            .sessions()
            .iter()
            .any(|name| name == bench.session)
        {
            bench.stop();
        }
    }
    // The edit alone kept both workers down. The Codex that resumes draws its screen, because a
    // session launch pastes its turn and waits for the footer.
    fs::write(&path, &sound).expect("SETUP: the sound record");
    draw_codex(&bench.rig, &bench.rig.bin.join("b/codex"));
    bench.launch().accepted("the sound record");
    let again = bench.start("claude", "b", 2);
    bench.assert_claude(&again, Some("high"), &["mcp", "skill"]);
    bench.assert_codex(&bench.start("codex", "b", 2), Some("xhigh"));
}

/// The value of one row of the worker in the record.
#[track_caller]
fn worker_row(bench: &Bench, key: &str) -> String {
    let meta = bench.rig.meta(bench.session);
    let row = format!("{key}.spawned.0=");
    meta.lines()
        .find_map(|line| line.strip_prefix(&row))
        .unwrap_or_else(|| panic!("{row} in {meta}"))
        .to_owned()
}

/// A rollout as Codex writes it for the launch `token`, in the store of `cx-work`. The test sets
/// its birth and its file time in whole seconds, because ae compares both in whole seconds.
fn write_rollout(bench: &Bench, id: &str, token: &str, born: i64, written: i64) {
    let stamp = ae::time::Timestamp::from_epoch(born).to_string();
    let store = bench.rig.scratch.join(".codex-work/sessions");
    let day = store.join(stamp[..10].replace('-', "/"));
    assert!(fs::create_dir_all(&day).is_ok(), "SETUP: a rollout day");
    let cwd = Value::str(bench.rig.project.to_string_lossy()).render();
    let rollout = format!(
        "{{\"timestamp\":\"{stamp}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":{cwd}}}}}\n\
         {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\
         \"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={token}\"}}]}}}}\n"
    );
    let file = day.join(format!("rollout-{id}.jsonl"));
    let time = std::time::UNIX_EPOCH + Duration::from_secs(written.unsigned_abs());
    let dated = fs::write(&file, rollout)
        .and_then(|()| fs::File::options().write(true).open(&file))
        .and_then(|open| open.set_modified(time));
    assert!(dated.is_ok(), "SETUP: a rollout: {dated:?}");
}

/// The last supplement. A Codex worker can stop before ae knows its conversation, with its first
/// rollout already in the store. The resume opens a new conversation, so it takes a new token and
/// a new floor, and the old rollout never becomes the conversation of the worker.
#[test]
fn a_resumed_pending_codex_worker_never_takes_its_old_rollout() {
    if skip() {
        return;
    }
    let old_token = "0199c0de-0001-4890-abcd-ef0123456789";
    let next = "0199c0de-0002-4890-abcd-ef0123456789";
    let word = "cx-work:gpt-6.2-sol:xhigh";
    let bench = Bench::new("sspending");
    bench
        .spawn(WORKER, word)
        .accepted("a composed Codex worker");
    bench.start("codex", "b", 1);
    bench.stop();
    // The first life moves two minutes back, under a token of its own. The detached capture of the
    // real start reads the record again before each look, and it ends when the token differs. So
    // only the resume decides about the old rollout.
    let token = worker_row(&bench, "launch_id");
    let floor = worker_row(&bench, "capture_floor");
    let born = floor.parse::<i64>().expect("SETUP: a floor") - 120;
    let mut first = bench.rig.meta(bench.session);
    for (key, was, now) in [
        ("launch_id", token, old_token.to_owned()),
        ("capture_floor", floor, born.to_string()),
    ] {
        let line = |value: &str| format!("\n{key}.spawned.0={value}\n");
        first = edit_once(&first, &line(&was), &line(&now));
    }
    let path = bench.rig.dir(bench.session).join("meta");
    fs::write(&path, &first).expect("SETUP: an older first life");
    // Its file time lies ahead of every later rollout, so a scan that accepts both takes this one.
    write_rollout(&bench, CONVERSATION, old_token, born, born + 7200);

    // The control: ae's own scan takes the old rollout on a copy of this very record.
    let copy = bench.rig.scratch.join("control/copy");
    fs::create_dir_all(&copy).expect("SETUP: a place for the copy");
    fs::write(copy.join("meta"), &first).expect("SETUP: a copy");
    bench
        .human(&[ae::cli::REGISTER_SID, &copy.to_string_lossy(), "spawned.0"])
        .accepted("SETUP: the old rollout is eligible");
    let copied = fs::read_to_string(copy.join("meta")).expect("SETUP: the copy");
    let bound = format!("\nharness_session.spawned.0={CONVERSATION}\n");
    assert!(copied.contains(&bound), "SETUP: it is taken: {copied}");
    let known = worker_row(&bench, "harness_session");
    assert_eq!(known, "pending", "SETUP: the worker itself is pending");

    draw_codex(&bench.rig, &bench.rig.bin.join("b/codex"));
    let resumed = ae::time::Timestamp::now().epoch();
    bench.launch().accepted("the session resumes");
    let again = bench.start("codex", "b", 2);
    bench.assert_codex(&again, Some("xhigh"));
    assert!(again.values(&["resume"]).is_empty(), "{again:?}");
    let token = worker_row(&bench, "launch_id");
    let floor = worker_row(&bench, "capture_floor");
    assert!(
        token != old_token && floor.parse::<i64>().is_ok_and(|floor| floor >= resumed),
        "a new token, and a floor from {resumed} on: {token} {floor}"
    );
    // The new conversation is filed under the token that the harness was handed.
    let handed = again
        .argv
        .iter()
        .find_map(|word| word.rsplit_once("AE_CODEX_LAUNCH_ID="))
        .and_then(|(_, rest)| rest.get(..36))
        .expect("the harness is handed a token");
    let now = ae::time::Timestamp::now().epoch();
    write_rollout(&bench, next, handed, now, now);
    let deadline = Instant::now() + Duration::from_secs(30);
    while worker_row(&bench, "harness_session") == "pending" && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let known = worker_row(&bench, "harness_session");
    assert_eq!(known, next, "of both rollouts, ae takes the new one");
    bench.assert_roster(word);
}

/// The rows that say who a worker is. An older core keeps them all.
const IDENTITY: [&str; 8] = [
    "seat",
    "profile",
    "client",
    "agent_bin",
    "config_home",
    "config_home_base",
    "launch_id",
    "harness_session",
];

/// A composed worker, and what a resume by an older core takes from its record.
struct Composed {
    name: &'static str,
    slot: &'static str,
    word: &'static str,
    tool: &'static str,
    variable: &'static str,
    store: &'static str,
    model: &'static str,
    effort: &'static str,
    lost: &'static [&'static str],
}

const COMPOSED: [Composed; 2] = [
    Composed {
        name: "composed-claude",
        slot: "spawned.0",
        word: "cc-work:fable-5-2:high+mcp=none+skill=none",
        tool: "claude",
        variable: "CLAUDE_CONFIG_DIR",
        store: ".claude-work",
        model: "claude-fable-5-2",
        effort: "high",
        lost: &[
            "compose_word",
            "instructions",
            "launched",
            "launched_model",
            "launched_effort",
        ],
    },
    Composed {
        name: "composed-codex",
        slot: "spawned.1",
        word: "cx-work:gpt-6.2-sol:xhigh",
        tool: "codex",
        variable: "CODEX_HOME",
        store: ".codex-work",
        model: "gpt-6.2-sol",
        effort: "xhigh",
        lost: &[
            "compose_word",
            "instructions",
            "launched",
            "launched_model",
            "launched_effort",
            "capture_floor",
        ],
    },
];

impl Composed {
    /// Every row of the record that says who this worker is, what proves it or how it started.
    fn claims(&self, bench: &Bench) -> Vec<String> {
        let mut found: Vec<String> = bench
            .rig
            .meta(bench.session)
            .lines()
            .filter(|line| {
                let key = line.split('=').next().unwrap_or_default();
                key.strip_suffix(self.slot)
                    .and_then(|key| key.strip_suffix('.'))
                    .is_some_and(|key| IDENTITY.contains(&key) || self.lost.contains(&key))
            })
            .map(str::to_owned)
            .collect();
        found.sort();
        found
    }

    /// The first start is sound: the request is on record and reaches the harness, and so does
    /// the account. The record spells the account canonically. The harness must get an absolute
    /// path of a readable directory, and it must be the same one. The cells above judge its
    /// spelling.
    #[track_caller]
    fn start_sound(&self, bench: &Bench) {
        bench.spawn(self.name, self.word).accepted(self.name);
        let start = bench.start(self.tool, "b", 1);
        let claims = self.claims(bench);
        for key in ["profile", "compose_word"] {
            let row = format!("{key}.{}=", self.slot);
            let request = claims.iter().find_map(|line| line.strip_prefix(&row));
            let wanted = Some(asked(self.word));
            assert_eq!(request.map(asked), wanted, "SETUP: {row} in {claims:?}");
        }
        let models = start.values(&["-m", "--model"]);
        assert_eq!(models, [self.model], "SETUP: {start:?}");
        let efforts = [
            start.values(&["--effort"]),
            start.settings("model_reasoning_effort"),
        ];
        assert_eq!(efforts.concat(), [self.effort], "SETUP: {start:?}");
        let proven = bench.store(self.store);
        let account = format!("config_home.{}={proven}", self.slot);
        assert!(claims.contains(&account), "SETUP: {account} in {claims:?}");
        let same = |path: &Path| {
            path.is_absolute()
                && fs::read_dir(path).is_ok()
                && fs::canonicalize(path).is_ok_and(|real| real == Path::new(&proven))
        };
        assert!(
            start.var(self.variable).map(Path::new).is_some_and(same),
            "SETUP: {} is the directory {proven}: {start:?}",
            self.variable
        );
    }

    /// The record `meta` as an older core leaves it. Every row that goes was there.
    #[track_caller]
    fn lose(&self, meta: &str) -> String {
        let (gone, kept): (Vec<&str>, Vec<&str>) = meta.split_inclusive('\n').partition(|line| {
            let of = |key: &&str| line.starts_with(&format!("{key}.{}=", self.slot));
            self.lost.iter().any(of)
        });
        assert_eq!(gone.len(), self.lost.len(), "SETUP: {gone:?} of {meta}");
        kept.concat()
    }

    /// The lines that name this worker say why it stays down and what to do about it.
    #[track_caller]
    fn assert_advice(&self, said: &Said) {
        let text = said.text().to_lowercase();
        let named: Vec<&str> = text
            .lines()
            .filter(|line| line.contains(self.name))
            .collect();
        // The name of a slot is no advice to spawn.
        let advice = named.join("\n").replace("spawned", "");
        let reasons = [
            "record",
            "proof",
            "witness",
            "older",
            "missing",
            "lost",
            "gone",
            "absent",
            "incomplete",
            "damaged",
        ];
        assert!(
            reasons.iter().any(|reason| advice.contains(reason))
                && ["retire", "spawn"].iter().all(|verb| advice.contains(verb)),
            "why {} is down, and what to do: {said:?}",
            self.name
        );
    }
}

/// The last supplement. An older core knows no composed request. When it resumes a session, it
/// starts no composed worker and drops the row that proves the request. A newer core cannot get
/// that proof back. So it resumes the lead and the ordinary worker, keeps each composed worker
/// down as it is on record, and says how to replace it. A second resume changes nothing.
#[test]
fn a_record_from_an_older_core_keeps_its_composed_workers_down() {
    if skip() {
        return;
    }
    let bench = Bench::new("ssolder");
    for worker in &COMPOSED {
        worker.start_sound(&bench);
    }
    bench
        .spawn("ordinary-peer", "fablex@cc-work")
        .accepted("an approved pair");
    bench.start("claude", "b", 2);
    bench.stop();
    let intact = bench.rig.meta(bench.session);
    let older = COMPOSED
        .iter()
        .fold(intact, |meta, worker| worker.lose(&meta));
    let path = bench.rig.dir(bench.session).join("meta");
    fs::write(path, older).expect("SETUP: the record of an older core");
    let kept = COMPOSED.map(|worker| worker.claims(&bench));
    let pending = "harness_session.spawned.1=pending".to_owned();
    assert!(kept[1].contains(&pending), "SETUP: {pending} in {kept:?}");
    let config = bench.config();

    for round in 1..=2 {
        let known = bench.log().len();
        let said = bench.launch();
        said.accepted("the session comes back without its composed workers");
        bench.start("claude", "a", round + 1);
        bench.start("claude", "b", round + 2);
        let fresh = bench.starts_after(known);
        let peer = |start: &Start| start.side == "b" && start.values(&["--model"]) == ["fable"];
        assert!(
            fresh.len() == 2 && fresh.iter().any(Start::is_ordinary) && fresh.iter().any(peer),
            "round {round}, only the lead and the ordinary worker start: {fresh:?}"
        );
        let panes = bench.rig.panes(bench.session);
        for (worker, before) in COMPOSED.iter().zip(&kept) {
            let name = worker.name;
            assert!(
                panes
                    .iter()
                    .all(|(_, slot, agent)| slot != worker.slot && agent != name),
                "round {round}, {name} has a pane: {panes:?}"
            );
            let now = worker.claims(&bench);
            assert_eq!(now, *before, "round {round}, the record of {name}");
            worker.assert_advice(&said);
        }
        let blamed = |line: &str| line.contains("ordinary-peer") && line.contains("retire");
        assert!(!said.text().lines().any(blamed), "round {round}: {said:?}");
        assert_eq!(bench.config(), config, "round {round}, no new grant");
        if round == 1 {
            bench.stop();
        }
    }

    // The advice works: both workers can go, and the same request starts a new one.
    let session = format!("@{}", bench.session);
    for worker in &COMPOSED {
        let reason = "its request is lost";
        bench
            .human(&[&session, "retire", worker.name, "--drop-owed", reason])
            .accepted(worker.name);
        let left = worker.claims(&bench);
        assert!(left.is_empty(), "{} is retired: {left:?}", worker.name);
    }
    let [claude, _] = &COMPOSED;
    bench
        .spawn(claude.name, claude.word)
        .accepted("a new worker on the same request");
    bench.assert_claude(
        &bench.start("claude", "b", 5),
        Some("high"),
        &["mcp", "skill"],
    );
}

#[path = "slim_spawn_spec.rs"]
mod slim_spawn_spec;
