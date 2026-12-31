//! `ae setups`: which seats each setup would get now, and why. It starts and writes nothing.
//! Oracle: the locked rules of the command, never the product's own output.
//! Black box: the real binary, a private state root and server, synthetic accounts, fake harnesses.
//! A core without this command refuses `--json`, the first word of nearly every report here, as an
//! unknown launch flag. The one test that starts with the bare word gives it a sleeping fake.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private fixtures and stops on setup errors"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use ae::json::Value;
use ae::time::Timestamp;

use super::o2guard_p2_spec::World;
use super::support::{PANE_WAIT, seat_recorded};

const ALL: &str = "roles=build,review,navigate,chore,research,judge";
const OPUS: &str = "--model claude-opus-5-5 --effort high";
const SOL: &str = "--model gpt-6.2-sol -c model_reasoning_effort=high";
/// A session that can really start: its one seat sleeps in a pane of the private server.
const IDLE: &str = "[profiles]\nidle = @R/bin/idle\n[roster]\nlead = idle\n[workspace]\n\
                    main = lead\nlayout = vertical\nchat = off\nwatchdog = false\n";
/// Signs its start and stays.
const FAKE: &str = "#!/bin/sh\necho \"$0 $*\" >>@R/started\nexec sleep 600\n";

type Out = (Option<i32>, String, String);
/// Each path of a fixture: what stands there itself, and its bytes or, for a link, its target.
type State = BTreeMap<PathBuf, (fs::FileType, Vec<u8>)>;

/// One setup as both reports show it. Without seats it is not available.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    name: String,
    /// `lead=PROFILE[@CLIENT]`, then the same for a colead.
    seats: String,
    purpose: Option<String>,
    worktree: bool,
    reason: String,
}

struct Bench {
    world: World,
    root: PathBuf,
    /// Where the caller stands: a folder of the root, and a pane or none.
    cwd: &'static str,
    pane: Option<String>,
}

/// Config rows for `NAME TOOL POLICY; …`, one account per name. A tier alone allows every role.
fn accounts(list: &str) -> String {
    let (mut clients, mut commands, mut policy) = (String::new(), String::new(), String::new());
    for item in list.split("; ") {
        let mut words = item.splitn(3, ' ');
        let mut word = || words.next().expect("NAME TOOL POLICY");
        let (name, tool, row) = (word(), word(), word());
        let command = if tool == "claude" { OPUS } else { SOL };
        writeln!(clients, "{name} = @R/bin/{tool} config_home=@R/acct/{name}").expect("client");
        writeln!(commands, "{name} = {name} {command}").expect("profile");
        let whole = format!("tier={row} {ALL}");
        let row: &str = if row.contains('=') { row } else { &whole };
        writeln!(policy, "{name} = {row}").expect("policy");
    }
    format!("[clients]\n{clients}[profiles]\n{commands}[admission]\n{policy}")
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One JSON row: every key of the contract, and no seat on a refusal.
#[track_caller]
fn read(value: &Value) -> Row {
    let text = |value: &Value, key: &str| match value.get(key) {
        Some(Value::Str(text)) => Some(text.clone()),
        Some(Value::Null) => None,
        other => panic!("{key} is text or null: {other:?}"),
    };
    let flag = |key: &str| match value.get(key) {
        Some(Value::Bool(flag)) => *flag,
        other => panic!("{key} is a boolean: {other:?}"),
    };
    let seat = |seat: &Value| {
        let client = text(seat, "client").map_or_else(String::new, |label| format!("@{label}"));
        let word = |key| text(seat, key).expect("a seat has a name and a profile");
        let (name, profile) = (word("seat"), word("profile"));
        assert!(
            !profile.contains('@'),
            "the client has its own key: {seat:?}"
        );
        format!("{name}={profile}{client}")
    };
    let seats: Vec<String> = list(value, "seats").iter().map(seat).collect();
    let row = Row {
        name: text(value, "name").expect("a name"),
        seats: seats.join(" "),
        purpose: text(value, "purpose"),
        worktree: flag("worktree"),
        reason: text(value, "reason").expect("a reason"),
    };
    assert_eq!(flag("available"), !row.seats.is_empty(), "{row:?}");
    assert!(!row.reason.trim().is_empty(), "{row:?}");
    row
}

#[track_caller]
fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match value.get(key) {
        Some(Value::Arr(items)) => items,
        other => panic!("{key} is an array: {other:?}"),
    }
}

/// What a line of the text report says after `name`, if it is the line of that name.
fn after(line: &str, name: &str) -> Option<String> {
    let rest = line.strip_prefix(name)?;
    rest.starts_with([' ', '\t', ':']).then(|| flat(rest))
}

/// `line` without `part`, once for each place where it stands.
fn without(line: &str, part: &str) -> Vec<String> {
    if part.is_empty() {
        return vec![line.to_owned()];
    }
    let places = line.match_indices(part);
    let cut = places.map(|(at, _)| format!("{} {}", &line[..at], &line[at + part.len()..]));
    cut.collect()
}

/// Whether `line` is the text of `row`: its purpose, its reason, and beside them exactly its
/// seats, its state and its worktree word. A reason may start with the state word itself.
fn told(line: &str, row: &Row) -> bool {
    let Some(line) = after(line, &row.name) else {
        return false;
    };
    let purpose = flat(row.purpose.as_deref().unwrap_or(""));
    let reason = flat(&row.reason);
    let edge = |ch: char| !ch.is_alphanumeric();
    let bare = |rest: &String| {
        let words = rest.split_whitespace().map(|word| word.trim_matches(edge));
        let (seats, words): (Vec<&str>, Vec<&str>) = words.partition(|word| word.contains("lead="));
        let closed = words.contains(&"unavailable")
            || row.seats.is_empty() && reason.starts_with("unavailable");
        seats.join(" ") == row.seats
            && closed == row.seats.is_empty()
            && words.contains(&"worktree") == row.worktree
    };
    let mut lines = without(&line, &purpose).into_iter();
    lines.any(|line| without(&line, &reason).iter().any(bare))
}

#[track_caller]
fn row<'a>(rows: &'a [Row], name: &str) -> &'a Row {
    let found: Vec<&Row> = rows.iter().filter(|row| row.name == name).collect();
    assert_eq!(found.len(), 1, "one {name}: {rows:?}");
    found[0]
}

/// `NAME: SEATS; …`, or `NAME: !WORD, ONE|OTHER` for no seat and a reason with these words.
#[track_caller]
fn expect(rows: &[Row], want: &str) {
    for item in want.split("; ") {
        let (name, want) = item.split_once(": ").expect("NAME: …");
        let row = row(rows, name);
        let Some(words) = want.strip_prefix('!') else {
            assert_eq!(row.seats, want, "{row:?}");
            continue;
        };
        assert!(row.seats.is_empty(), "{row:?}");
        for word in words.split(", ") {
            let said = word.split('|').any(|word| row.reason.contains(word));
            assert!(said, "{word} is missing: {row:?}");
        }
    }
}

impl Bench {
    fn new(tag: &str, config: &str) -> Self {
        let world = World::new(tag);
        let bench = Self {
            root: world.root.clone(),
            world,
            cwd: "q",
            pane: None,
        };
        for dir in ["home", "p", "q"] {
            fs::create_dir_all(bench.root.join(dir)).expect("fixture directory");
        }
        for tool in ["bin/claude", "bin/codex", "bin/idle"] {
            bench.file(tool, FAKE);
            let path = bench.root.join(tool);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("executable");
            crate::warm::script(&path);
        }
        bench.config(config);
        bench
    }

    fn full(&self, text: &str) -> String {
        text.replace("@R", &self.root.display().to_string())
    }

    fn file(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("fixture directory");
        fs::write(path, self.full(text)).expect("fixture file");
    }

    fn config(&self, text: &str) {
        self.file("config", text);
    }

    /// The real binary with the words of `line`, where the caller stands.
    fn run(&self, line: &str) -> Out {
        let mut command = super::cli::ae();
        command
            .env("HOME", self.root.join("home"))
            .env("AE_HOME", &self.root)
            .env("TMUX_TMPDIR", &self.root)
            .env("AE_TMUX_SERVER", &self.world.sock)
            .env("AE_NO_AUTOSTART", "1")
            .env_remove("AE_SENDER_OVERRIDE")
            .current_dir(self.root.join(self.cwd))
            .args(self.full(line).split_whitespace());
        if let Some(pane) = &self.pane {
            let server = format!("{},0,0", self.world.sock.display());
            command.env("TMUX", server).env("TMUX_PANE", pane);
        }
        let out = command.output().expect("ae runs");
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    }

    /// The rows of the JSON report with `options`; the text report has to say the same,
    /// row by row in the same order.
    #[track_caller]
    fn seen(&self, options: &str) -> Vec<Row> {
        let out = self.run(&format!("setups --json {options}"));
        assert_eq!(out.0, Some(0), "{options}: {out:?}");
        let value = ae::json::parse(&out.1).expect("one JSON document");
        assert_eq!(value.get("schema_version"), Some(&Value::Num(1)));
        let rows: Vec<Row> = list(&value, "setups").iter().map(read).collect();
        let out = self.run(&format!("setups {options}"));
        assert_eq!(out.0, Some(0), "{options}: {out:?}");
        let named = |line: &&str| rows.iter().any(|row| after(line, &row.name).is_some());
        let lines: Vec<&str> = out.1.lines().filter(named).collect();
        assert_eq!(lines.len(), rows.len(), "one line for each row: {out:?}");
        for (line, row) in lines.into_iter().zip(&rows) {
            assert!(told(line, row), "{row:?} is not: {line}");
        }
        rows
    }

    #[track_caller]
    fn shows(&self, options: &str, want: &str) {
        expect(&self.seen(options), want);
    }

    /// Every file of the fixture; the tmux door's own output files are no state.
    fn state(&self) -> State {
        let mut files = BTreeMap::new();
        walk(&self.root, &mut files);
        files.retain(|path, _| !path.ends_with("stdout") && !path.ends_with("stderr"));
        files
    }

    /// The files that differ from `before`.
    fn changes(&self, before: &State) -> Vec<PathBuf> {
        let now = self.state();
        let paths: BTreeSet<&PathBuf> = before.keys().chain(now.keys()).collect();
        let differs = |path: &&PathBuf| before.get(*path) != now.get(*path);
        paths.into_iter().filter(differs).cloned().collect()
    }

    #[track_caller]
    fn unchanged(&self, before: &State, after: &str) {
        let changes = self.changes(before);
        assert!(changes.is_empty(), "{after} changed {changes:?}");
    }

    fn block(&self, client: &str, tool: &str) {
        let since = Timestamp::now().epoch() - 60;
        let text = format!(
            "version=1\ntool={tool}\nclient={client}\nsince={since}\nkind=account\n\
             seat=fixture\nreason=monthly quota exhausted\n"
        );
        self.file(&format!("vendorblock/client-{client}.rec"), &text);
    }

    /// A fresh weekly reading of the Claude account `name`.
    fn used(&self, name: &str, percent: u8) {
        let now = Timestamp::now().epoch();
        let (at, reset) = ((now - 5) * 1_000, Timestamp::from_epoch(now + 172_800));
        let text = format!(
            r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{at},"utilization":{{"limits":[{{"kind":"weekly_all","percent":{percent},"resets_at":"{reset}","scope":null}}]}}}}}}"#
        );
        self.file(&format!("acct/{name}/.claude.json"), &text);
    }

    fn runs(&self, session: &str) -> bool {
        let name = format!("={session}");
        self.world.tmux("has-session -t", &[&name]).0
    }

    fn meta(&self, session: &str) -> String {
        let path = format!("sessions/{session}/meta");
        fs::read_to_string(self.root.join(path)).expect("a record")
    }

    /// Start `session` on the private server and wait until its seat is recorded.
    #[track_caller]
    fn start(&self, session: &str) {
        let out = self.run(&format!("--local {session} --no-attach"));
        assert_eq!(out.0, Some(0), "setup: {out:?}");
        let dir = self.root.join("sessions").join(session);
        let file = |name: &str| fs::read_to_string(dir.join(name));
        let until = Instant::now() + PANE_WAIT;
        seat_recorded(file, until);
        // The seat signs its start after ae wrote its last row: from here on nothing changes.
        while !self.root.join("started").exists() {
            assert!(Instant::now() < until, "setup: {session} did not start");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Another session keeps the private server alive.
    fn keep(&self) {
        let keeper = "-f /dev/null new-session -d -s keeper";
        assert!(self.world.tmux(keeper, &[]).0, "setup: the server");
    }

    /// Kill `session` and wait until the first process of each pane is gone. The shell of the seat
    /// still writes while it dies: on macOS its history, into its HOME, the root.
    #[track_caller]
    fn stop(&self, session: &str) {
        let (target, world) = (format!("={session}:"), &self.world);
        let (ok, pids) = world.tmux("list-panes -s -F #{pane_pid} -t", &[&target]);
        assert!(ok && !pids.trim().is_empty(), "setup: panes of {session}");
        let kill = world.tmux("kill-session -t", &[&format!("={session}")]);
        assert!(kill.0, "setup: {session} is not stopped: {kill:?}");
        let wait = format!(
            "n=0; for p in {}; do while kill -0 $p 2>/dev/null; do [ $n -lt 400 ] || exit 1; \
             sleep 0.05; n=$((n+1)); done; done",
            flat(&pids)
        );
        let gone = world.tmux("run-shell", &[&wait]);
        assert!(gone.0, "setup: a pane of {session} outlives it: {gone:?}");
    }

    /// A stopped session `word` as an older ae left it: really started under a free name, killed,
    /// and moved with its recorded name.
    #[track_caller]
    fn stopped(tag: &str, word: &str) -> Self {
        let bench = Self::new(tag, IDLE);
        bench.keep();
        bench.start("old");
        bench.stop("old");
        let sessions = bench.root.join("sessions");
        fs::rename(sessions.join("old"), sessions.join(word)).expect("move the record");
        let (meta, name) = (bench.meta(word), format!("session={word}\n"));
        let meta = meta.replace("session=old\n", &name);
        bench.file(&format!("sessions/{word}/meta"), &meta);
        bench
    }

    /// `line` ends with a failure that says `word`, and no session `setups` runs.
    #[track_caller]
    fn fails(&self, line: &str, word: &str) {
        let out = self.run(line);
        assert!(out.0.is_some_and(|code| code != 0), "{line}: {out:?}");
        assert!(out.2.contains(&self.full(word)), "{line}: {out:?}");
        assert!(!self.runs("setups"), "{line} started it: {out:?}");
    }

    /// `line` starts the stopped `session`.
    #[track_caller]
    fn resumes(&self, line: &str, session: &str) {
        let out = self.run(line);
        assert!(out.0 == Some(0) && self.runs(session), "{line}: {out:?}");
    }
}

/// No link is followed: each helper of a session is one to the whole ae binary.
fn walk(dir: &Path, files: &mut State) {
    for entry in fs::read_dir(dir).expect("fixture directory") {
        let entry = entry.expect("fixture entry");
        let (path, kind) = (entry.path(), entry.file_type().expect("entry type"));
        let bytes = if kind.is_symlink() {
            fs::read_link(&path).map(|target| target.into_os_string().into_encoded_bytes())
        } else {
            fs::read(&path)
        };
        // A folder or a socket has no bytes; that it is there is state.
        files.insert(path.clone(), (kind, bytes.unwrap_or_default()));
        if kind.is_dir() {
            walk(&path, files);
        }
    }
}

// T1. Kills: a wrong role, size or tier, a tier table of its own, one purpose for all.
#[test]
fn the_five_built_in_setups_follow_the_one_tier_table() {
    let list = "ch claude chore; bu claude build; cb codex build; tp claude top; ox codex top";
    let config =
        accounts(list) + "[roles]\nbuild = bu, cb\nresearch = bu, cb\njudge = tp, ox, bu, cb\n";
    let bench = Bench::new("sufive", &config);
    let rows = bench.seen("");
    assert_eq!(rows.len(), 5, "{rows:?}");
    expect(&rows, "small: lead=bu; build: lead=bu; research: lead=bu");
    expect(&rows, "large: lead=tp colead=ox; explore: lead=bu");
    for row in &rows {
        assert_eq!(row.worktree, row.name == "explore", "{row:?}");
    }
    let said = rows.iter().filter_map(|row| row.purpose.as_deref());
    let purposes: BTreeSet<&str> = said.filter(|why| !why.trim().is_empty()).collect();
    assert_eq!(purposes.len(), 5, "one purpose each: {rows:?}");
    // Each cell that a built-in row reads now differs from its neighbours in role and size.
    let cells = "build = chore/build/top\nresearch = top/chore/build\njudge = top/top/build\n";
    bench.config(&format!("{config}[spawn_tiers]\n{cells}"));
    bench.shows("", "small: lead=ch; explore: lead=ch; build: lead=bu");
    bench.shows("", "research: lead=ch; large: lead=bu colead=cb");
}

// T2. Kills: the caller's folder or session used instead of the named one, a skipped rule.
#[test]
fn the_named_directory_and_the_named_session_decide() {
    let config = accounts("opal claude tier=build roles=build sessions=X,Z data=private")
        + "[session_data]\nX = private\nY = private\nZ = customer\n";
    let mut bench = Bench::new("sudir", &config);
    bench.file("p/.ae/config", "[admission]\nopal = hold=\"paused here\"\n");
    for cwd in ["q", "p"] {
        bench.cwd = cwd;
        bench.shows("--dir @R/q --session X", "small: lead=opal");
        bench.shows("--dir @R/p --session X", "small: !opal, paused here");
        bench.shows("--session Y --dir @R/q", "small: !opal, sessions=, Y");
        bench.shows("--dir @R/q --session Z", "small: !data=private, customer");
        bench.shows("--dir @R/q", "small: !opal, session");
    }
    bench.shows("--session X", "small: !opal, paused here");
    bench.cwd = "q";
    bench.shows("--session X", "small: lead=opal");
    // The caller sits in session X, which may use `opal`: an unnamed report gets nothing from it.
    let record = bench.full("mode=local\norigin=@R/q\nconfig=@R/config\n");
    bench.pane = Some(bench.world.session("X", "main", &record).pane);
    bench.shows("", "small: !opal, session");
    bench.shows("--session X", "small: lead=opal");
    bench.shows("--session X --dir @R/p", "small: !opal, paused here");
}

// T2. Kills: a project that adds or changes a setup, moves a tier or swaps a command.
#[test]
fn a_project_can_only_take_away() {
    let list = "low claude chore; held claude tier=build roles=build hold=\"no\"; a claude build";
    let order = "[roles]\nbuild = low, held, a, t\n";
    let config = accounts(&format!("{list}; t claude top")) + order;
    let bench = Bench::new("suproj", &config);
    let before = bench.seen("");
    expect(&before, "small: lead=a");
    let project = "[setups]\nsmall = lead=t worktree\nextra = lead=t\n[spawn_tiers]\n\
                   build = top/top/top\n[admission]\na = tier=chore roles=chore\n\
                   low = tier=build roles=build\nheld = tier=build roles=build\n";
    bench.file("p/.ae/config", project);
    let rows = bench.seen("--dir @R/p");
    expect(&rows, "small: lead=a");
    assert!(rows.len() == 5 && !row(&rows, "small").worktree, "{rows:?}");
    for change in [
        "[profiles]\na = a --model claude-opus-5-5 --effort max\n",
        "[clients]\na = @R/bin/claude config_home=@R/acct/other\n",
        "[clients]\na = @R/bin/codex\n",
    ] {
        bench.file("p/.ae/config", change);
        // `a` is out; the next tier of the same policy takes over.
        bench.shows("--dir @R/p", "small: lead=t");
        assert_eq!(bench.seen("--dir @R/q"), before, "{change}");
    }
}

// L4. Kills: a wrong word or place that is ignored, defaulted, or that writes.
#[test]
fn a_wrong_call_fails_and_names_the_wrong_word() {
    let bench = Bench::new("sucall", &accounts("a claude build"));
    bench.file("plain", "no directory");
    let before = bench.state();
    for (options, word) in [
        ("--dir @R/absent", "@R/absent"),
        ("--dir @R/plain", "@R/plain"),
        ("--session a/b", "a/b"),
        ("--bogus", "--bogus"),
        ("surplus", "surplus"),
        ("--dir", "--dir"),
        ("--session", "--session"),
    ] {
        bench.fails(&format!("setups --json {options}"), word);
        bench.unchanged(&before, options);
    }
    let config = bench.root.join("config");
    fs::remove_file(&config).expect("fixture config");
    fs::create_dir(&config).expect("a config nobody can read");
    bench.fails("setups --json", "@R/config");
}

// T3. Kills: a lead fixed before the pair, an unproven provider, a forgotten quota.
#[test]
fn a_pair_is_the_first_one_with_two_proven_providers() {
    let own = "[setups]\nduo = lead=build/L colead=judge/L\n[roles]\nbuild = a, x\njudge = b, x\n";
    let pair = |roles: &str| {
        let list = "a claude tier=top roles=build; b claude tier=top roles=judge; x codex tier=top";
        accounts(&format!("{list} roles={roles}")) + own
    };
    let bench = Bench::new("supair", &pair("build"));
    bench.shows("", "duo: lead=x colead=b");
    bench.config(&pair("build,judge"));
    bench.shows("", "duo: lead=a colead=x");
    let clean = accounts("r claude top; a claude top; x codex top") + "[roles]\njudge = r, a, x\n";
    bench.config(&clean);
    bench.shows("", "large: lead=r colead=x");
    // `r` still ranks first, but its command sends the harness to a server nobody proved.
    let foreign = clean.replacen("r = r ", "r = ANTHROPIC_BASE_URL=http://127.0.0.1:9 r ", 1);
    assert_ne!(clean, foreign, "setup");
    bench.config(&foreign);
    bench.shows("", "large: lead=a colead=x");
    bench.config(&clean);
    bench.used("r", 80);
    bench.used("a", 20);
    bench.shows("", "large: lead=a colead=x");
}

// T4. Kills: two seats of one provider, a rerouted peer, a search that ends too early.
#[test]
fn without_a_second_provider_the_pair_is_refused_and_the_rest_stays() {
    let bench = Bench::new("suone", &accounts("a claude top; b claude top"));
    bench.shows("", "large: !provider| labs");
    assert!(!row(&bench.seen(""), "small").seats.is_empty());
    let order = "[roles]\njudge = a, x, y\n";
    let config = accounts("a claude top; x codex top; y codex top") + order;
    bench.config(&config.replace(SOL, &format!("{SOL} -c model_provider=corp")));
    bench.shows("", "large: !provider| labs");
    bench.config(&config);
    bench.shows("", "large: lead=a colead=x");
    bench.block("x", "codex");
    bench.shows("", "large: lead=a colead=y");
    bench.block("y", "codex");
    bench.shows("", "large: !");
}

// T5. Kills: a setup as its own approval, a role or tier test here, any other skipped rule.
#[test]
fn an_exact_profile_skips_only_the_role_and_the_tier() {
    let bench = Bench::new("suexact", "");
    let write = |policy: &str| {
        let config = accounts(&format!("bu claude build; opusx claude {policy}"));
        // `=` alone stands for no row at all.
        let config = config.replace("opusx = =\n", "");
        bench.config(&format!("{config}[setups]\nmine = lead=opusx\n"));
    };
    for policy in ["", " tier=chore", " sessions=X"] {
        write(&format!("roles=chore{policy}"));
        bench.shows("--session X", "mine: lead=opusx");
    }
    for (policy, words) in [
        ("=", "[admission]"),
        ("use=explicit", "use=explicit"),
        ("explicit_efforts=high", "effort, explicit"),
        ("efforts=low", "efforts="),
        ("hold=\"on hold\"", "on hold"),
        ("data=private", "data=private"),
        ("sessions=other", "sessions="),
        ("clients=bu", "clients="),
        ("model=claude-sonnet-5-5", "model="),
        ("use=sparing", "use=sparing"),
        ("nonsense=1", "nonsense"),
    ] {
        let roles = if policy == "=" { "" } else { "roles=build " };
        write(&format!("{roles}{policy}"));
        bench.shows("--session X", &format!("mine: !opusx, {words}"));
        bench.shows("--session X", "small: lead=bu");
    }
    write("roles=build");
    let hold = "[admission]\nopusx = hold=\"paused here\"\n";
    bench.file("p/.ae/config", hold);
    bench.shows("--dir @R/p", "mine: !opusx, paused here");
    bench.shows("--dir @R/q", "mine: lead=opusx");
    bench.block("opusx", "claude");
    bench.shows("", "mine: !opusx, vendor block");
}

// L3, D49. Kills: an approved client that no start can run, or the profile lost with it.
#[test]
fn a_client_that_contradicts_the_fixed_account_is_out_before_the_choice() {
    let bench = Bench::new("sud49", "");
    let write = |account: &str, quota: &str| {
        bench.config(&format!(
            "[clients]\nown = @R/bin/claude\nplain = @R/bin/claude\n\
             low = @R/bin/claude config_home=@R/acct/low\n\
             [profiles]\npinned = {account}own {OPUS}\nlow = low {OPUS}\n\
             [client_pairs]\npinned = plain\n[admission]\npinned = tier=build {ALL}\n\
             low = tier=build {ALL}\n[roles]\nbuild = pinned, low\n[workspace]\nquota = {quota}\n"
        ));
    };
    let fixed = "CLAUDE_CONFIG_DIR=$HOME/blue ";
    write(fixed, "on");
    bench.shows("", "small: lead=pinned");
    bench.block("own", "claude");
    for quota in ["on", "off"] {
        write("", quota);
        bench.shows("", "small: lead=pinned@plain");
        write(fixed, quota);
        bench.shows("", "small: lead=low");
    }
}

// T5, T6. Kills: a kept purpose, a built-in row that returns, a bad row that hurts others.
#[test]
fn own_rows_replace_whole_and_a_bad_row_fails_alone() {
    let config = accounts("a claude build; b claude build; x codex build")
        + "[client_pairs]\na = b\n[roles]\nbuild = a, x\nresearch = a, x\n[setups]\nzeta = lead=x\n\
           explore = lead=x\nalpha = lead=build/S worktree\ntwo = lead=x colead=b\n";
    let bench = Bench::new("surows", &config);
    let clean = bench.seen("");
    expect(&clean, "zeta: lead=x; explore: lead=x; alpha: lead=a");
    expect(&clean, "two: lead=x colead=b");
    for name in ["zeta", "explore", "alpha"] {
        let row = row(&clean, name);
        assert_eq!((&row.purpose, row.worktree), (&None, name == "alpha"));
    }
    assert_eq!(bench.seen(""), clean, "a stable order");
    let bad = "small = lead=build/XL\nrole = lead=boss/S\nnolead = colead=x\n\
               twice = lead=a lead=x\nother = lead=a critic=x\nword = lead=a copy\n\
               work = lead=a@b\nghost = lead=nobody\nhalf = lead=x colead=nobody\n\
               peer = lead=a colead=b\nprose = a quick fix\nshell = lead=$(id)\n\
               home = lead=$HOME\nempty =\n";
    let same = "same = lead=a\nsame = lead=x\n";
    bench.config(&format!("{config}{bad}{same}"));
    let rows = bench.seen("");
    expect(&rows, "small: !XL|size; role: !boss|role; nolead: !lead");
    expect(&rows, "twice: !lead; other: !critic|seat; word: !copy|word");
    expect(
        &rows,
        "prose: !; shell: !; home: !; empty: !; work: !a@b|client",
    );
    expect(
        &rows,
        "ghost: !nobody; half: !nobody; peer: !provider| labs",
    );
    let mut same = rows.iter().filter(|row| row.name == "same").peekable();
    assert!(same.peek().is_some() && same.all(|row| row.seats.is_empty()));
    for name in ["build", "research", "explore", "zeta", "alpha", "two"] {
        assert_eq!(row(&rows, name), row(&clean, name));
    }
}

// T6. Kills: built-in or repeated names that count, a limit that refuses the whole table.
#[test]
fn the_first_thirty_two_own_names_fit() {
    let mut text = accounts("a claude build") + "[setups]\n";
    for n in 1..=31 {
        writeln!(text, "n{n:02} = lead=a").expect("setup row");
    }
    // A repeated name is broken, and still one name.
    text += "n01 = lead=a\nbuild = lead=a worktree\nextra = lead=a\nsmall = lead=a\n";
    let rows = Bench::new("sulimit", &text).seen("");
    for n in 2..=31 {
        expect(&rows, &format!("n{n:02}: lead=a"));
    }
    assert!(row(&rows, "build").worktree, "the 32nd name counts");
    expect(&rows, "build: lead=a; extra: !32; small: !32");
    expect(&rows, "research: lead=a");
}

// T7. Kills: a hidden broken row, a changed exit code, a lost check, a noted good row.
#[test]
fn doctor_names_the_broken_row_and_keeps_every_other_check() {
    let config = IDLE.replace("@R/bin/idle", "/bin/sh -c :");
    let bench = Bench::new("sudoc", &config);
    let (code, before, err) = bench.run("doctor --global @R/config");
    assert!(before.starts_with("ae doctor\n"), "{before}{err}");
    assert!(!before.contains("setups"), "{before}");
    let rows = "[setups]\nhealthy-row = lead=build/S\nbroken-row = lead=build/XL\n";
    bench.config(&format!("{config}{rows}"));
    let (after_code, after, err) = bench.run("doctor --global @R/config");
    let named = |line: &str| line.contains("setups") && line.contains("broken-row");
    assert!(after.lines().any(named), "{after}{err}");
    assert!(!after.contains("healthy-row"), "{after}");
    assert_eq!(after_code, code);
    let label = |line: &str| flat(line).split(' ').take(2).collect::<Vec<_>>().join(" ");
    let kept: BTreeSet<String> = after.lines().map(label).collect();
    let lost = before.lines().find(|line| !kept.contains(&label(line)));
    assert_eq!(lost, None, "{after}");
}

// T8. Kills: a file, folder, lock, server or start, a record `setups` that is resumed.
#[test]
fn the_report_leaves_no_trace() {
    let mut bench = Bench::new("sutrace", &accounts("a claude top; x codex top"));
    fs::remove_dir(bench.root.join("sessions")).expect("a first use has no sessions");
    let before = bench.state();
    let first = bench.seen("");
    bench.cwd = "p";
    bench.seen("--session new --dir @R/q");
    bench.unchanged(&before, "the report");
    bench.file("sessions/setups/meta", "session=setups\nmode=local\n");
    assert_eq!(bench.seen(""), first, "a stale record changes nothing");
    assert!(!bench.world.sock.exists() && !bench.root.join("started").exists());
}

// T8. Kills: the bare word that still starts the stopped session of that name. An old core does
// that here: one sleeping fake on the private server.
#[test]
fn the_bare_word_reports_beside_a_stopped_session_of_that_name() {
    let bench = Bench::stopped("subare", "setups");
    let before = bench.state();
    let out = bench.run("setups");
    assert!(!bench.runs("setups"), "it started: {out:?}");
    assert_eq!(out.0, Some(0), "{out:?}");
    bench.unchanged(&before, "the bare word");
    assert_eq!(bench.seen("").len(), 5);
}

// T9. Kills: a silent empty table, a guessed tier, a config that the report writes.
#[test]
fn without_a_policy_or_a_config_the_report_says_what_to_do() {
    let full = accounts("opusx claude build; solx codex build");
    let (config, _) = full.split_once("[admission]").expect("policy");
    let bench = Bench::new("supolicy", config);
    let all = |word: &str| {
        let rows = bench.seen("");
        assert_eq!(rows.len(), 5, "{rows:?}");
        for row in &rows {
            expect(&rows, &format!("{}: !{word}", row.name));
        }
    };
    all("[admission]");
    for line in ["setups --json", "setups"] {
        let said = bench.run(line).1;
        let models = ["opusx", "claude-opus-5-5", "solx", "gpt-6.2-sol"];
        for word in models.into_iter().chain(["[admission]", "tier"]) {
            assert!(said.contains(word), "{word} is missing: {said}");
        }
        // Where a part of the text names one profile, it names no model of the other.
        for part in said.split(['\n', ';']) {
            let (opus, sol) = (part.contains("opusx"), part.contains("solx"));
            let swapped = opus && !sol && part.contains("gpt-6.2-sol")
                || sol && !opus && part.contains("claude-opus-5-5");
            assert!(!swapped, "the model of the other profile: {part}");
        }
        let who = ["owner", "you ", "You "]
            .iter()
            .any(|who| said.contains(who));
        assert!(who, "a human picks the tier: {said}");
        for word in ["tier=top", "tier=build", "tier=chore"] {
            assert!(!said.contains(word), "{word} is a guess: {said}");
        }
    }
    fs::remove_file(bench.root.join("config")).expect("fixture config");
    let before = bench.state();
    all("ae init");
    bench.unchanged(&before, "the report without a config");
}

// T10, green before and after. Kills: a legacy session that no typed form or restore reaches.
#[test]
fn a_recorded_session_named_setups_still_resumes_and_is_restored() {
    let bench = Bench::stopped("suresume", "setups");
    let meta = bench.meta("setups");
    let (_, id) = meta.split_once("\nsession_id=").expect("an id");
    let bound = "--resume --no-attach setups --expect-uuid";
    let wrong = "0b7d5c1e-6f0a-4c38-9a55-2f4e8c0d9b11";
    bench.fails(&format!("{bound} {wrong}"), wrong);
    assert_eq!(bench.meta("setups"), meta);
    bench.fails("--local list --no-attach", "'list' is an ae command");
    let id = id.lines().next().expect("the id");
    bench.resumes(&format!("{bound} {id}"), "setups");
    let bench = Bench::stopped("suresume2", "setups");
    bench.resumes("--resume --no-attach setups", "setups");
    // A crash ten minutes after the start, one minute after the last beat of the watchdog.
    let bench = Bench::stopped("surestore", "setups");
    let start = Timestamp::now().epoch() - 600;
    bench.file("sessions/setups/.launch-attempt", &format!("{start}\n"));
    let beat = bench.root.join("sessions/setups/.watchdog-beat");
    let beat = fs::File::create(beat).expect("watchdog beat");
    let last = SystemTime::now() - Duration::from_mins(1);
    beat.set_modified(last).expect("beat time");
    bench.resumes("--no-attach", "setups");
}

// T10. Kills: a new session or name `setups`, a resume without a matching record or the word.
#[test]
fn only_a_matching_record_and_resume_reach_a_session_named_setups() {
    let bench = Bench::stopped("suwords", "legacy");
    let dir = bench.root.join("sessions/setups");
    let (launch, resume) = ("--local setups --no-attach", "--resume --no-attach setups");
    for line in [launch, resume] {
        bench.fails(line, "setups");
        assert!(!dir.exists(), "{line} made a record");
    }
    bench.fails("rename legacy setups", "setups");
    assert!(bench.meta("legacy").contains("session=legacy\n"));
    fs::create_dir(&dir).expect("an empty folder");
    for line in [launch, resume] {
        bench.fails(line, "setups");
        assert_eq!(fs::read_dir(&dir).expect("folder").count(), 0, "{line}");
    }
    let bench = Bench::stopped("surecord", "setups");
    let meta = bench.meta("setups");
    bench.fails("--no-attach setups", "--resume");
    let foreign = meta.replace("session=setups\n", "session=other\n");
    bench.file("sessions/setups/meta", &foreign);
    bench.fails(resume, "setups");
    assert_eq!(bench.meta("setups"), foreign, "a refusal wrote the record");
    bench.file("sessions/setups/meta", &meta);
    let out = bench.run("rename setups kept");
    assert_eq!(out.0, Some(0), "the way out works: {out:?}");
    assert!(bench.meta("kept").contains("session=kept\n"));
    // The plural of a command word is a near miss: a stopped one needs the word `--resume`.
    let bench = Bench::stopped("sunear", "setupss");
    bench.fails("setupss --no-attach", "ae setupss --resume");
    assert!(!bench.runs("setupss"));
    bench.resumes("setupss --resume --no-attach", "setupss");
}

// T10. Kills: a reboot that ends the session and then cannot start its name again.
#[test]
fn a_reboot_of_a_session_named_setups_refuses_before_any_loss() {
    let bench = Bench::stopped("sureboot", "setups");
    bench.resumes("--resume --no-attach setups", "setups");
    let format = "#{session_name} #{pane_id} #{pane_pid}";
    let panes = || bench.world.tmux("list-panes -a -F", &[format]).1;
    let before = panes();
    let out = bench.run("reboot -f --digest-only setups");
    assert!(out.0.is_some_and(|code| code != 0), "{out:?}");
    assert!(out.2.contains("ae rename setups"), "the way out: {out:?}");
    assert_eq!(panes(), before, "the session still runs");
    assert!(bench.meta("setups").contains("session=setups\n"));
    let archive = fs::read_dir(bench.root.join("archive"));
    assert_eq!(archive.map_or(0, Iterator::count), 0, "an archive");
}

// T11. Kills: a setup that resumes, joins or ends an existing session, a trace of an unknown one.
#[test]
fn a_setup_refuses_beside_an_existing_session_and_an_unknown_name() {
    let rows = accounts("a claude build");
    let rows = rows.replacen("[profiles]\n", "[profiles]\nidle = @R/bin/idle\n", 1);
    let (_, rest) = IDLE.split_once("[roster]").expect("a roster");
    let bench = Bench::new("sulaunch", &format!("{rows}[roster]{rest}"));
    let refuse = |name: &str, setup: &str, word: &str| {
        for option in ["--setup ", "--setup="] {
            let line = format!("{name} --no-attach {option}{setup}");
            let out = bench.run(&line);
            assert!(out.0.is_some_and(|code| code != 0), "{line}: {out:?}");
            let own = out.2.contains(word) && !out.2.contains("unknown flag");
            assert!(own, "{line} names {word}: {out:?}");
        }
    };
    let before = bench.state();
    refuse("fresh", "nosuch", "nosuch");
    bench.untouched(&before, "fresh");
    assert!(!bench.world.sock.exists() && !bench.root.join("started").exists());
    bench.keep();
    bench.start("live");
    let before = bench.state();
    refuse("live", "small", "live");
    assert!(bench.runs("live"), "a refusal stopped the session");
    bench.unchanged(&before, "the refusal beside a live session");
    bench.stop("live");
    // Between the two states stands only what the dying shell of the seat saved.
    let mut changes = bench.changes(&before);
    changes.retain(|path| *path != bench.root.join(".bash_history"));
    assert!(changes.is_empty(), "the stop itself changed {changes:?}");
    let before = bench.state();
    refuse("live", "small", "live");
    assert!(!bench.runs("live"), "a refusal started the session");
    bench.unchanged(&before, "the refusal beside a stopped session");
}

// T12. Kills: a command, an account path, a secret or a raw control byte in either report.
#[test]
fn neither_report_shows_a_command_an_account_path_or_a_raw_byte() {
    let config = accounts("a claude build; b claude roles=build hold=\"later\"")
        .replace("@R/acct/", "@R/acct/HIDDENPATH-")
        .replace(OPUS, &format!("{OPUS} --add-dir /HIDDENARG"))
        .replace("b = b ", "b = API_KEY=HIDDENKEY b ");
    let rows = "[setups]\nheld = lead=b\nring = lead=\u{1b}]0;x\u{7}\n\
                na\u{1b}[2Jme = lead=a\ngood = lead=a\n";
    let bench = Bench::new("suleak", &format!("{config}{rows}"));
    let rows = bench.seen("");
    expect(&rows, "good: lead=a; small: lead=a; held: !later; ring: !");
    assert_eq!(rows.len(), 9, "the unsafe name keeps its row: {rows:?}");
    for line in ["setups --json", "setups"] {
        let (_, out, err) = bench.run(line);
        let said = out + &err;
        assert!(!said.contains("HIDDEN"), "{said}");
        let raw = |ch: char| ch.is_control() && ch != '\n' && ch != '\t';
        assert!(!said.contains(raw), "{said:?}");
    }
    let out = bench.run("setups --json").1;
    let mut open = vec![ae::json::parse(&out).expect("one JSON document")];
    while let Some(value) = open.pop() {
        match value {
            Value::Str(text) => assert!(!text.contains(char::is_control), "{text:?}"),
            Value::Arr(items) => open.extend(items),
            Value::Obj(items) => open.extend(items.into_iter().map(|(_, value)| value)),
            _ => {}
        }
    }
}

#[path = "setup_launch_spec.rs"]
mod setup_launch_spec;
