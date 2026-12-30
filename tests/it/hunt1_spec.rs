//! Four defects that a user can meet, each shown through the shipped binary.
//!
//! 1. `say` promises the Telegram queue only to a session that the bridge's own scope carries
//!    (docs/reference/telegram.md, `scope` and `also`). A session outside it reads in one line
//!    that the bridge does not carry it and what does; a scope ae cannot read is unknown.
//! 2. `ae brief --full` is the default card with nothing clipped, so both name the same needs.
//! 3. A full copy whose target lies inside its own source is refused before anything exists.
//! 4. A value typed to `ae telegram` wins over the one that ae adds by itself.
//!
//! The tmux servers are private. The bridge is a sleeper that carries the bridge's session name:
//! no cell starts a real one, and no cell reaches the network.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures write and read real files in process-owned scratch roots"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::cli::{OwnedScratch, Runner, ae, git_in};
use super::phase2::{run_tmux, tmux_present};

/// Exit code, stdout, stderr.
type Answer = (Option<i32>, String, String);

fn answer(command: &mut Runner) -> Answer {
    let out = command
        .output()
        .unwrap_or_else(|why| panic!("the ae binary runs: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Write `text` at `path`, with the folders above it.
fn put(path: &Path, text: &str) {
    let made = path.parent().map(fs::create_dir_all);
    assert!(matches!(made, Some(Ok(()))), "{}: {made:?}", path.display());
    let wrote = fs::write(path, text);
    assert!(wrote.is_ok(), "{}: {wrote:?}", path.display());
}

/// A bot token file that only its owner can read.
fn put_token(path: &Path) {
    put(path, "123456:TESTTOKEN\n");
    let private = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    assert!(private.is_ok(), "{private:?}");
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// tmux on the private server at `socket`.
fn tmux_at(socket: &Path, scratch: &Path, words: &[&str]) -> (bool, String) {
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(socket.into()));
    let mut argv = ae::tmux::server_args(&server);
    argv.extend(words.iter().map(|word| (*word).to_owned()));
    run_tmux(&argv, scratch)
}

/// Start a sleeping session called `name` on the private server at `socket`.
fn sleeper(socket: &Path, scratch: &Path, name: &str) {
    let words = ["new-session", "-d", "-s", name, "exec sleep 600"];
    assert!(tmux_at(socket, scratch, &words).0, "{name} runs");
}

// ---- 1. `say` and the scope of the bridge ------------------------------------------------

const DEMO_ID: &str = "0d3a5e00-1111-4111-8111-00000000000a";
const BOSS_ID: &str = "0d3a5e00-1111-4111-8111-00000000000b";
/// What the lead of an ordinary session reads about ae chat.
const COUNTED: &str = "Counted in ae chat; text not shown: hello\n";
const QUEUED: &str = "Queued for Telegram bridge (chat): hello\n";

/// The ordinary session `demo`, the proven orchestrator `boss` and the bridge, all running.
struct Bridged {
    scratch: OwnedScratch,
    socket: PathBuf,
}

impl Bridged {
    fn new(tag: &str) -> Self {
        let mut scratch = OwnedScratch::root("hunt1", tag);
        assert!(tmux_present(&scratch), "the scope cells need a real tmux");
        let socket = scratch.join("s.sock");
        scratch.add_tmux_server(socket.clone());
        let rig = Self { scratch, socket };
        put_token(&rig.scratch.join("bot.token"));
        for name in ["demo", "boss", "ae-telegram"] {
            sleeper(&rig.socket, &rig.scratch, name);
        }
        rig.record("demo", "lead", DEMO_ID, "");
        let overlay = rig.scratch.join("orchestrator.config");
        let role = format!("meta_agent=true\nlocal_config={}\n", overlay.display());
        rig.record("boss", "chief", BOSS_ID, &role);
        rig
    }

    /// The meta of session `name`: a lead pair on the private server, then the rows `more`.
    fn record(&self, name: &str, lead: &str, id: &str, more: &str) {
        let meta = format!(
            "session={name}\nsession_id={id}\ntmux_server_kind=socket\ntmux_server={}\n\
             schema=2\nlayout=lead-pair\nseat.main={lead}\nseat.worker.0=co{lead}\n{more}",
            self.socket.display()
        );
        put(
            &self.scratch.join("sessions").join(name).join("meta"),
            &meta,
        );
    }

    /// A complete, enabled `[telegram]` block that ends in `more`, as the config `file`.
    fn configure(&self, file: &str, more: &str) -> PathBuf {
        let config = self.scratch.join(file);
        let token = self.scratch.join("bot.token");
        let block = format!(
            "[telegram]\nenabled = true\ntoken_file = \"{}\"\nchat_id = 4242\n{more}",
            token.display()
        );
        put(&config, &block);
        config
    }

    fn stop(&self, name: &str) {
        let target = format!("={name}");
        let words = ["kill-session", "-t", target.as_str()];
        assert!(
            tmux_at(&self.socket, &self.scratch, &words).0,
            "{name} stops"
        );
    }

    /// `say hello` from the main seat of `session`, which is called `lead`.
    fn say(&self, session: &str, lead: &str) -> Answer {
        let target = format!("={session}:");
        let words = ["display-message", "-p", "-t", &target, "#{pane_id}"];
        let (seen, pane) = tmux_at(&self.socket, &self.scratch, &words);
        let pane = pane.trim();
        assert!(seen && pane.starts_with('%'), "{session}: {pane:?}");
        for (option, value) in [("@ae_slot", "main"), ("@ae_agent", lead)] {
            let words = ["set-option", "-p", "-t", pane, option, value];
            assert!(tmux_at(&self.socket, &self.scratch, &words).0, "{option}");
        }
        let marked = format!("@{session}");
        answer(
            ae().env("HOME", &self.scratch)
                .env("AE_HOME", &self.scratch)
                .env("TMUX", format!("{},0,0", self.socket.display()))
                .env("TMUX_PANE", pane)
                .args([marked.as_str(), "say", "hello"]),
        )
    }

    /// The one line about the bridge that `demo` reads below the line about ae chat.
    fn bridge_line(&self, what: &str) -> String {
        let (code, stdout, stderr) = self.say("demo", "lead");
        assert_eq!(code, Some(0), "{what}: {stdout}{stderr}");
        let line = stdout.strip_prefix(COUNTED).unwrap_or_default();
        assert!(
            line.ends_with('\n') && line.lines().count() == 1,
            "{what}: one line about the bridge: {stdout}{stderr}"
        );
        assert!(
            !line.to_lowercase().contains("queued"),
            "{what}: nothing is queued: {line}"
        );
        line.to_owned()
    }

    /// `demo` is outside the scope: the line says so and names both ways in.
    fn left_out(&self, what: &str) {
        let line = self.bridge_line(what);
        for part in ["does not carry", "also", "[telegram]", "orchestrator"] {
            assert!(line.contains(part), "{what}: {part}: {line}");
        }
    }

    /// The `say` rows in the journal of `demo`.
    fn rows(&self) -> usize {
        let journal = text(&self.scratch.join("sessions/demo/events.jsonl"));
        journal.matches("\"action\":\"chat\"").count()
    }
}

#[test]
fn a_say_outside_the_scope_names_the_way_in_and_never_a_queue() {
    let rig = Bridged::new("out");
    rig.configure("config", "");
    rig.left_out("the default scope");
    rig.configure("config", "scope = orchestrator\nalso = other\n");
    rig.left_out("`also` names another session");

    // The scope comes from the config that the intent comes from: the recorded one.
    let recorded = rig.configure("recorded.config", "");
    rig.configure("config", "scope = all\n");
    let row = format!("config={}\n", recorded.display());
    rig.record("demo", "lead", DEMO_ID, &row);
    rig.left_out("the recorded config");
    rig.record("demo", "lead", DEMO_ID, "");
    rig.configure("config", "");

    // To start the bridge would not help this session, so the line stays alone.
    rig.stop("ae-telegram");
    rig.left_out("a stopped bridge");
    // The record proves the seat, so the scope holds while the orchestrator is stopped.
    rig.stop("boss");
    rig.left_out("a stopped orchestrator");
    assert_eq!(rig.rows(), 5, "every say keeps its row");
}

#[test]
fn a_say_under_a_scope_ae_cannot_read_calls_it_unknown() {
    let rig = Bridged::new("unread");
    for more in ["scope = everyone\n", "also = not a name\n"] {
        rig.configure("config", more);
        let line = rig.bridge_line(more);
        assert!(line.to_lowercase().contains("unknown"), "{more}: {line}");
        assert!(!line.contains("does not carry"), "{more}: {line}");
    }
    assert_eq!(rig.rows(), 2, "every say keeps its row");
}

#[test]
fn a_say_inside_the_scope_keeps_the_queue_line() {
    let rig = Bridged::new("in");
    let carried = format!("{COUNTED}{QUEUED}");
    let by_id = format!("also = other, {}\n", DEMO_ID.to_uppercase());
    for more in ["scope = all\n", "also = demo\n", by_id.as_str()] {
        rig.configure("config", more);
        let (code, stdout, stderr) = rig.say("demo", "lead");
        assert_eq!((code, &stdout), (Some(0), &carried), "{more}: {stderr}");
    }

    let recorded = rig.configure("recorded.config", "scope = all\n");
    rig.configure("config", "");
    let row = format!("config={}\n", recorded.display());
    rig.record("demo", "lead", DEMO_ID, &row);
    let (code, stdout, stderr) = rig.say("demo", "lead");
    assert_eq!((code, &stdout), (Some(0), &carried), "recorded: {stderr}");
    rig.record("demo", "lead", DEMO_ID, "");

    let (code, stdout, stderr) = rig.say("boss", "chief");
    let own = format!("Recorded for ae web and ae chat: hello\n{QUEUED}");
    assert_eq!((code, stdout), (Some(0), own), "orchestrator: {stderr}");

    // A role claim without the seat overlay proves no orchestrator: every session is carried.
    rig.record("boss", "chief", BOSS_ID, "meta_agent=true\n");
    let (code, stdout, stderr) = rig.say("demo", "lead");
    assert_eq!((code, &stdout), (Some(0), &carried), "unproven: {stderr}");
}

// ---- 2. The needs of `ae brief` and `ae brief --full` ------------------------------------

const LAUNCH_ID: &str = "0d3a5e00-2222-4222-8222-00000000000b";
const EPISODE: &str = "dg-20261222T060000Z-0000000a";
const QUESTION: &str = "Which port: 1. 80 | 2. 8080 (recommend 2 because it needs no root)";

/// The session id of the card `session`.
fn id_of(session: &str) -> String {
    let sum: u32 = session.bytes().map(u32::from).sum();
    format!("0d3a5e00-2222-4222-8222-{sum:012x}")
}

/// A recorded session with a lead and a scribe on a server that does not answer.
fn card(root: &Path, name: &str, journal: &str) {
    let work = root.join("work");
    put(&work.join(".git/HEAD"), "ref: refs/heads/main\n");
    let dir = root.join("sessions").join(name);
    let meta = format!(
        "mode=local\nmeta_version=2\nsession={name}\nsession_id={}\nwork_dir={}\n\
         seat.main=lead\nprofile.main=cl\nlaunch_id.main={LAUNCH_ID}\n\
         seat.spawned.0=scribe\nprofile.spawned.0=cx\nlaunch_id.spawned.0={LAUNCH_ID}\n\
         tmux_server_kind=socket\ntmux_server={}\n",
        id_of(name),
        work.display(),
        root.join("no-server.sock").display()
    );
    put(&dir.join("meta"), &meta);
    put(&dir.join("events.jsonl"), journal);
}

fn ago(age: i64) -> ae::time::Timestamp {
    ae::time::Timestamp::from_epoch(ae::time::Timestamp::now().epoch() - age)
}

/// The watchdog's journal row that opens or closes the dialog episode of the scribe of `session`.
fn dialog(session: &str, action: &str, summary: &str, age: i64) -> String {
    let (at, id) = (ago(age), id_of(session));
    format!(
        "{{\"ts\":\"{at}\",\"actor\":\"watchdog\",\"action\":\"{action}\",\"target\":\"scribe\",\
         \"target_slot\":\"spawned.0\",\"target_session\":\"{session}\",\
         \"target_session_id\":\"{id}\",\"target_pane\":\"%7\",\"ref\":\"{EPISODE}\",\
         \"summary\":\"{summary}\"}}\n"
    )
}

fn opened(session: &str, age: i64) -> String {
    let frame = "c7".repeat(32);
    let summary = format!(
        "cause=unknown-3 start=spawned.0:{LAUNCH_ID}:123 start_at=TueDec220600002026 \
         frame={frame} profile=cx"
    );
    dialog(session, "dialog-stuck", &summary, age)
}

fn brief(root: &Path, words: &[&str]) -> String {
    let mut command = ae();
    command
        .env("HOME", root)
        .env("AE_HOME", root)
        .env_remove("TMUX_PANE")
        .arg("brief")
        .args(words);
    let (code, stdout, stderr) = answer(&mut command);
    assert_eq!(code, Some(0), "{words:?}: {stdout}{stderr}");
    stdout
}

/// The `needs you:` section of the one card in `shown`, with one space between its words: the
/// default card wraps a need and `--full` does not.
fn needs(shown: &str) -> String {
    const TITLE: &str = "  needs you:";
    let mut lines = shown.lines().skip_while(|line| !line.starts_with(TITLE));
    let first = lines.next().and_then(|line| line.strip_prefix(TITLE));
    let rest = lines.take_while(|line| line.starts_with("    "));
    let words = first.into_iter().chain(rest);
    let words: Vec<&str> = words.flat_map(str::split_whitespace).collect();
    words.join(" ")
}

/// The sessions of the cards in `shown`, in the order shown.
fn order(shown: &str) -> Vec<&str> {
    let heads = shown.lines().filter(|line| !line.starts_with(' '));
    heads
        .filter_map(|line| Some(line.split_once(" · ")?.0))
        .collect()
}

#[test]
fn the_full_brief_names_the_open_dialog_that_the_default_card_names() {
    let scratch = OwnedScratch::root("hunt1", "needs");
    let asked = ae::state::event_line(ago(750), "lead", "state", "waiting-user", QUESTION);
    let journal = format!("{asked}{}", opened("stuck", 330));
    card(&scratch, "stuck", &journal);

    let wanted = format!(
        "lead waiting-user 12m {QUESTION} \
         scribe blocked 5m may wait at a question on its screen; look at the pane %7"
    );
    let default = brief(&scratch, &["stuck"]);
    assert_eq!(needs(&default), wanted, "the default card:\n{default}");
    let full = brief(&scratch, &["stuck", "--full"]);
    assert_eq!(needs(&full), wanted, "the full card:\n{full}");
}

#[test]
fn the_full_brief_puts_the_session_with_the_open_dialog_first_too() {
    let scratch = OwnedScratch::root("hunt1", "order");
    card(&scratch, "alpha", "");
    card(&scratch, "zulu", &opened("zulu", 330));
    let default = brief(&scratch, &["--all"]);
    assert_eq!(order(&default), ["zulu", "alpha"], "{default}");
    let full = brief(&scratch, &["--all", "--full"]);
    assert_eq!(order(&full), ["zulu", "alpha"], "{full}");
}

#[test]
fn a_closed_dialog_is_no_need_in_either_brief() {
    let scratch = OwnedScratch::root("hunt1", "closed");
    let closed = dialog("calm", "dialog-stuck-cleared", "why=recovered", 90);
    card(
        &scratch,
        "calm",
        &format!("{}{closed}", opened("calm", 330)),
    );
    for words in [&["calm"][..], &["calm", "--full"]] {
        let shown = brief(&scratch, words);
        assert_eq!(needs(&shown), "none recorded", "{words:?}:\n{shown}");
    }
}

// ---- 3. A full copy that would reach itself ----------------------------------------------

/// A config that a launch accepts: one sleeping lead and no companion.
const IDLE: &str = "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\n\
    main = lead\nlayout = vertical\nwatchdog = false\nchat = off\nauto_upgrade = off\n";
const PAYLOAD: &str = "project bytes\n";

/// The project folder `src` with the state root `src/state` inside it.
struct Nested {
    scratch: OwnedScratch,
    socket: PathBuf,
}

impl Nested {
    fn new(tag: &str) -> Self {
        let mut scratch = OwnedScratch::root("hunt1", tag);
        assert!(tmux_present(&scratch), "the copy cells need a real tmux");
        let socket = scratch.join("s.sock");
        scratch.add_tmux_server(socket.clone());
        put(&scratch.join("config"), IDLE);
        put(&scratch.join("src/payload"), PAYLOAD);
        let made = fs::create_dir_all(scratch.join("src/state"));
        assert!(made.is_ok(), "{made:?}");
        Self { scratch, socket }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.scratch.join(path)
    }

    /// Launch the new session `copied` from the folder `source` with the state root `home`.
    fn launch(&self, flag: &str, source: &Path, home: &Path) -> Answer {
        let mut command = ae();
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("HOME", &self.scratch)
            .env("TMUX_TMPDIR", &self.scratch)
            .arg(ae::cli::LAUNCH)
            .arg("--home")
            .arg(home)
            .arg("--cwd")
            .arg(source)
            .arg("--global")
            .arg(self.at("config"))
            .args(["--server-kind", "socket", "--server"])
            .arg(&self.socket)
            .args(["--no-attach", "--", flag, "copied"]);
        answer(&mut command)
    }

    /// The launch refuses, names both folders and a way out, and creates nothing.
    fn refuses(&self, what: &str, flag: &str, source: &str, home: &str) {
        let (source, home) = (self.at(source), self.at(home));
        let (code, stdout, stderr) = self.launch(flag, &source, &home);
        let said = format!("{what}: {code:?}\n{stdout}{stderr}");
        assert!(names(&stderr, &source), "names the source folder: {said}");
        assert!(
            spellings(&home).iter().any(|root| stderr.contains(root)),
            "names the state root: {said}"
        );
        assert!(
            stderr.contains("--local") || stderr.contains("--dir"),
            "names a way out: {said}"
        );
        assert_eq!(code, Some(1), "{said}");
        assert!(!stdout.contains("Creating full copy"), "{said}");
        for left in ["worktrees/copied", "sessions/copied"] {
            assert!(!home.join(left).exists(), "{left} exists: {said}");
        }
    }

    /// The launch succeeds and its working copy holds the project.
    fn copies(&self, what: &str, flag: &str, home: &str) {
        let home = self.at(home);
        let (code, stdout, stderr) = self.launch(flag, &self.at("src"), &home);
        assert_eq!(code, Some(0), "{what}: {stdout}{stderr}");
        let copy = home.join("worktrees/copied/payload");
        assert_eq!(text(&copy), PAYLOAD, "{what}: {stdout}{stderr}");
    }
}

/// `path` as given and as the filesystem resolves it.
fn spellings(path: &Path) -> [String; 2] {
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    [path.display().to_string(), real.display().to_string()]
}

/// Whether `said` names `path` itself, and not only a path below it.
fn names(said: &str, path: &Path) -> bool {
    let ends = |rest: &str| !rest.starts_with(|next: char| next == '/' || next.is_alphanumeric());
    let given = spellings(path);
    given.iter().any(|one| said.split(one).skip(1).any(ends))
}

/// Make `link` point at `target`.
fn point(link: &Path, target: &Path) {
    let made = std::os::unix::fs::symlink(target, link);
    assert!(made.is_ok(), "{}: {made:?}", link.display());
}

#[test]
fn a_full_copy_into_its_own_source_is_refused_before_anything_exists() {
    let rig = Nested::new("nested");
    // Without the refusal a copy ends at the path limit of the system, after some hundred folders.
    rig.refuses("--copy", "--copy", "src", "src/state");
    rig.refuses("no git repository", "--worktree", "src", "src/state");
    point(&rig.at("alias"), &rig.at("src"));
    rig.refuses("the source through a link", "--copy", "alias", "src/state");
    point(&rig.at("door"), &rig.at("src/state"));
    rig.refuses("the state root through a link", "--copy", "src", "door");
    rig.refuses("the state root itself", "--copy", "src/state", "src/state");
    let made = rig.at("src/state/worktrees");
    assert!(!made.exists(), "the folder of the copies was created");

    // The folder of the copies does not hold the state root, and a copy of it still holds itself.
    put(&made.join("kept/payload"), PAYLOAD);
    let copies = "src/state/worktrees";
    rig.refuses("the folder of the copies", "--copy", copies, "src/state");
    assert_eq!(text(&rig.at("src/payload")), PAYLOAD, "the source is whole");
}

#[test]
fn a_copy_that_does_not_reach_itself_still_works() {
    // git writes the tracked files alone, so a state root in the repository is no loop.
    let rig = Nested::new("git");
    let source = rig.at("src");
    git_in(&source, &["init", "-q"]);
    git_in(&source, &["add", "payload"]);
    git_in(&source, &["commit", "-qm", "base"]);
    rig.copies("a git worktree", "--worktree", "src/state");

    // `src/state` only looks like a folder of the source: it is a link to a folder outside.
    let rig = Nested::new("outside");
    let inside = rig.at("src/state");
    let moved = fs::rename(&inside, rig.at("elsewhere"));
    assert!(moved.is_ok(), "{moved:?}");
    point(&inside, &rig.at("elsewhere"));
    rig.copies("a state root elsewhere", "--copy", "src/state");

    // The name of the source is only the beginning of the name of the state root.
    let rig = Nested::new("beside");
    rig.copies("a state root beside", "--copy", "src-state");
}

// ---- 4. What a human types to `ae telegram` ----------------------------------------------

const ENABLED: &str = "[telegram]\nenabled = true\n";
const DISABLED: &str = "[telegram]\nenabled = false\n";

/// `ae telegram <words>` over the state root `root`, whose own config is `root/config`.
fn telegram(root: &Path, words: &[&str]) -> Answer {
    answer(
        ae().env("HOME", root)
            .env("AE_HOME", root)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .arg("telegram")
            .args(words),
    )
}

#[test]
fn telegram_status_reads_the_typed_config() {
    let scratch = OwnedScratch::root("hunt1", "status");
    let (own, typed) = (scratch.join("config"), scratch.join("typed.config"));
    put(&own, DISABLED);
    put(&typed, ENABLED);
    let shown = |words: &[&str]| {
        let (code, stdout, stderr) = telegram(&scratch, words);
        assert_eq!(code, Some(0), "{words:?}: {stdout}{stderr}");
        stdout
    };
    let bare = shown(&["status"]);
    let wanted = format!("enabled=false (in {})", own.display());
    assert!(bare.contains(&wanted), "nothing typed: {bare}");

    let file = typed.display().to_string();
    let wanted = format!("enabled=true (in {file})");
    for words in [
        &["status", "--config", &file][..],
        &["--config", &file, "status"],
        &["--config", &file],
    ] {
        let status = shown(words);
        assert!(status.contains(&wanted), "{words:?}: {status}");
    }
}

#[test]
fn telegram_stop_and_start_touch_only_the_typed_config() {
    let scratch = OwnedScratch::root("hunt1", "intent");
    let (own, typed) = (scratch.join("config"), scratch.join("typed.config"));
    put(&own, ENABLED);
    put(&typed, ENABLED);
    let file = typed.display().to_string();
    let (_, stdout, stderr) = telegram(&scratch, &["stop", "--config", &file]);
    assert_eq!(text(&typed), DISABLED, "the typed one: {stdout}{stderr}");
    assert_eq!(text(&own), ENABLED, "the other one: {stdout}{stderr}");

    // A start that cannot work names the file it read. ae's own config holds no token either, so
    // no build can start a bridge here.
    let absent = scratch.join("absent.config").display().to_string();
    let (code, stdout, stderr) = telegram(&scratch, &["start", "--config", &absent]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stderr.contains(&absent), "{stdout}{stderr}");
    assert_eq!(text(&own), ENABLED, "the other one: {stdout}{stderr}");
}

#[test]
fn telegram_status_finds_the_token_under_the_typed_home() {
    let scratch = OwnedScratch::root("hunt1", "home");
    let block = format!("{ENABLED}token_file = \"~/bot.token\"\nchat_id = 4242\n");
    put(&scratch.join("config"), &block);
    let home = scratch.join("typed");
    put_token(&home.join("bot.token"));
    let typed = home.display().to_string();
    let (code, stdout, stderr) = telegram(&scratch, &["status", "--home", &typed]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    let token = stdout.lines().find(|line| line.starts_with("  token:"));
    assert!(token.is_some_and(|line| line.contains("OK")), "{stdout}");
}

#[test]
fn telegram_status_asks_the_typed_server_and_refuses_half_a_pair() {
    let mut scratch = OwnedScratch::root("hunt1", "server");
    assert!(tmux_present(&scratch), "the server cell needs a real tmux");
    let socket = scratch.join("s.sock");
    scratch.add_tmux_server(socket.clone());
    sleeper(&socket, &scratch, "ae-telegram");
    put(&scratch.join("config"), ENABLED);

    // The server that ae finds by itself does not answer, so it runs no bridge.
    let (code, stdout, stderr) = telegram(&scratch, &["status"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(!stdout.contains("daemon running"), "{stdout}");

    let server = socket.display().to_string();
    let words = ["status", "--server-kind", "socket", "--server", &server];
    let (code, stdout, stderr) = telegram(&scratch, &words);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("daemon running"), "{stdout}{stderr}");

    // As for `ae teams`: ae never completes a typed half with a half of its own.
    for half in [["--server", server.as_str()], ["--server-kind", "socket"]] {
        let words = ["status", half[0], half[1]];
        let (code, stdout, stderr) = telegram(&scratch, &words);
        assert_eq!(code, Some(2), "{half:?}: {stdout}{stderr}");
        assert!(stderr.contains("--server"), "{half:?}: {stdout}{stderr}");
    }
}

// ---- 5. The home that `~` in `token_file` means -----------------------------------------

#[test]
fn a_tilde_in_token_file_is_the_home_of_the_user_and_nothing_else_moves() {
    let mut scratch = OwnedScratch::root("hunt1", "tilde");
    assert!(tmux_present(&scratch), "the tilde cell needs a real tmux");
    let socket = scratch.join("s.sock");
    scratch.add_tmux_server(socket.clone());
    sleeper(&socket, &scratch, "ae-telegram");
    // The layout of a user: the state root is `.ae` in the home.
    let root = scratch.join(".ae");
    let block = format!("{ENABLED}token_file = \"~/bot.token\"\nchat_id = 4242\n");
    put(&root.join("config"), &block);
    let told = |verb: &str| {
        answer(
            ae().env("HOME", &scratch)
                .env("AE_HOME", &root)
                .env("AE_TMUX_SERVER", &socket)
                .env_remove("TMUX")
                .env_remove("TMUX_PANE")
                .args(["telegram", verb]),
        )
    };

    // No token exists yet, so no build can start a bridge here. The refusal names the file.
    let token = scratch.join("bot.token");
    let (code, stdout, stderr) = told("start");
    let said = format!("start: {code:?}\n{stdout}{stderr}");
    assert!(stderr.contains(&token.display().to_string()), "{said}");
    assert_eq!(code, Some(1), "{said}");

    put_token(&token);
    let (code, stdout, stderr) = told("status");
    let said = format!("status: {code:?}\n{stdout}{stderr}");
    let row = stdout.lines().find(|line| line.starts_with("  token:"));
    assert!(row.is_some_and(|line| line.contains("OK")), "{said}");

    // The state directory and the server stay the ones of the state root.
    let state = root.join("telegram");
    let kept = format!("(state in {})", state.display());
    assert!(stdout.contains(&kept), "{said}");
    assert!(stdout.contains("daemon running"), "{said}");
    let (code, stdout, stderr) = told("stop");
    let said = format!("stop: {code:?}\n{stdout}{stderr}");
    assert_eq!(code, Some(0), "{said}");
    assert!(stdout.contains("ae telegram: stopped"), "{said}");
    assert!(state.join("control.lock").exists(), "{said}");
}
