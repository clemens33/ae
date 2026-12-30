//! Frozen acceptance: two seats never record or resume one conversation.
//!
//! A seat records or resumes a conversation only if no other seat of the state
//! root records it now, and the seat that starts yields. Every test runs the
//! public binary: `_run` execs a fake tool that writes down its argv, and
//! `_capture-sid` looks into a prepared tool store. The oracle is the ruling,
//! the meta rows and that argv, never a verdict of ae about itself.
//!
//! `sessions/.conversation-claim.lock` makes the check and the change of the
//! own row one step. Some tests hold it. The hold is a fixed time on purpose:
//! a start that is slow to arrive finds the same records as a waiting one, so
//! load can only weaken such a test and never turn it red.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private state root, tool stores and fake tools"
)]

use super::cli::{OwnedChild, OwnedScratch, Runner, ae, core_word, helper};
use ae::conversation::{Record, Verdict, decode};
use ae::events::Event;
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

const ID: &str = "abcd1234-abcd-4123-8123-123456789abc";
const OLDER: &str = "0199c0de-1234-4890-abcd-ef0123456789";
const PARKED: &str = "7e57c0de-1234-4890-abcd-ef0123456789";
/// `OpenCode` names its conversations in a grammar of its own.
const SES: &str = "ses_0123456789abcdefghijABCDEF";
/// Gemini hands over whatever its chat file says, so an id need not be a UUID.
const GEM: &str = "gem-42";
const PENDING: &str = "pending";
/// What a seat reads whose conversation [`ID`] the seat `holder` of `peer` records.
const TAKEN: &str = "CONVERSATION: your previous conversation abcd1234 was not resumed: the seat peer/holder records it now. This start opened a fresh one.";
/// Long enough for a start or a capture to reach the lock on a quiet machine,
/// and well below the time that ae waits for a lock.
const HOLD: Duration = Duration::from_secs(1);
const TOOLS: [&str; 7] = [
    "claude", "codex", "opencode", "muse", "agy", "grok", "gemini",
];

/// `(slot, agent, tool, recorded conversation)`.
type Row<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The word in front of the id with which `tool` goes on in a conversation, as its
/// own command line has it.
fn resume_word(tool: &str) -> &'static str {
    match tool {
        "codex" | "muse" => "resume",
        "opencode" => "--session",
        "agy" => "--conversation",
        "claude" | "grok" | "gemini" => "--resume",
        other => panic!("no resume word for {other}"),
    }
}

/// The conversation id that `tool` could have given.
fn id_of(tool: &str) -> &'static str {
    if tool == "opencode" { SES } else { ID }
}

/// The launch id of the seat in `slot` of `session`: a lowercase UUID, as ae mints
/// it, because the journal takes no other form. Its last group is a hash (FNV-1a)
/// of both names, so every seat has its own.
fn token(session: &str, slot: &str) -> String {
    let hash = format!("{session}:{slot}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("70ce0000-0000-4000-8000-{:012x}", hash >> 16)
}

struct World {
    scratch: OwnedScratch,
    root: PathBuf,
    project: PathBuf,
    home: PathBuf,
}

impl World {
    fn new(tag: &str) -> Self {
        let scratch = OwnedScratch::root("dup", tag);
        for dir in ["state/sessions", "project", "home", "bin"] {
            std::fs::create_dir_all(scratch.join(dir)).expect("a private directory");
        }
        let base = std::fs::canonicalize(scratch.path()).expect("the canonical scratch");
        let world = Self {
            root: base.join("state"),
            project: base.join("project"),
            home: base.join("home"),
            scratch,
        };
        for store in [".codex", ".claude"] {
            std::fs::create_dir_all(world.home.join(store)).expect("a private store");
        }
        let mut profiles = "[profiles]\n".to_owned();
        for tool in TOOLS {
            let fake = base.join("bin").join(tool);
            world.executable(
                &fake,
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$AE_DUP_ARGV\"\n",
            );
            writeln!(profiles, "{tool} = \"{}\"", fake.display()).expect("a profile");
        }
        std::fs::write(base.join("config"), profiles).expect("the config");
        world
    }

    fn executable(&self, path: &Path, body: &str) {
        assert!(
            path.starts_with(self.root.parent().expect("scratch")),
            "own file"
        );
        std::fs::write(path, body).expect("a fake tool");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("an executable fake tool");
    }

    fn dir(&self, session: &str) -> PathBuf {
        self.root.join("sessions").join(session)
    }

    /// Write `session` with `rows`; every seat has been started before.
    fn session(&self, session: &str, rows: &[Row<'_>]) {
        let dir = self.dir(session);
        std::fs::create_dir_all(&dir).expect("a session directory");
        let digit = session.bytes().map(u32::from).sum::<u32>() % 10_000;
        let config = self.root.parent().expect("scratch").join("config");
        let mut meta = format!(
            "schema=2\nmode=local\nlayout=vertical\nsession={session}\n\
             session_id=11111111-1111-4111-8111-11111111{digit:04}\norigin={work}\nwork_dir={work}\nconfig={}\n",
            config.display(),
            work = self.project.display(),
        );
        for (slot, agent, tool, id) in rows {
            writeln!(
                meta,
                "seat.{slot}={agent}\nprofile.{slot}={tool}\nagent_bin.{slot}={tool}\n\
                 harness_session.{slot}={id}\nlaunch_time.{slot}=1\ncapture_floor.{slot}=1\n\
                 launch_id.{slot}={}",
                token(session, slot)
            )
            .expect("seat rows");
            std::fs::write(dir.join(format!("launch.{slot}.started")), "").expect("start marker");
        }
        std::fs::write(dir.join("meta"), meta).expect("a session meta");
    }

    /// Leave the alias `old` of `session`, as a live rename does (`create_alias` in
    /// `lifecycle/aliases.rs`): a symlink beside the directory, with the whole path
    /// under an absolute state root and the bare name under a relative one.
    fn alias(&self, old: &str, session: &str, whole: bool) {
        let target = if whole {
            self.dir(session)
        } else {
            PathBuf::from(session)
        };
        std::os::unix::fs::symlink(target, self.dir(old)).expect("the alias of a rename");
    }

    fn append(&self, session: &str, row: &str) {
        let path = self.dir(session).join("meta");
        let meta = std::fs::read_to_string(&path).expect("meta");
        std::fs::write(path, format!("{meta}{row}\n")).expect("one more row");
    }

    /// The raw meta of `session`.
    fn meta(&self, session: &str) -> Vec<u8> {
        std::fs::read(self.dir(session).join("meta")).expect("meta")
    }

    /// The value of `key`, empty when there is none.
    fn row(&self, session: &str, key: &str) -> String {
        String::from_utf8_lossy(&self.meta(session))
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")).map(str::to_owned))
            .unwrap_or_default()
    }

    fn id(&self, session: &str, slot: &str) -> String {
        self.row(session, &format!("harness_session.{slot}"))
    }

    fn prior(&self, session: &str, slot: &str) -> String {
        self.row(session, &format!("harness_session_prior.{slot}"))
    }

    fn events(&self, session: &str) -> Vec<Event> {
        std::fs::read_to_string(self.dir(session).join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| Event::parse_line(line).expect("a journal row"))
            .collect()
    }

    /// The conversation choices that the starts of `session` journaled.
    fn choices(&self, session: &str) -> Vec<(String, Record)> {
        self.events(session)
            .into_iter()
            .filter(|event| event.action.starts_with("conversation-"))
            .map(|event| {
                let record = decode(&event)
                    .unwrap_or_else(|| panic!("no choice ae can read: {event:?}"))
                    .unwrap_or_else(|_| panic!("a damaged choice: {event:?}"));
                (event.action, record)
            })
            .collect()
    }

    fn lock_path(&self) -> PathBuf {
        self.root.join("sessions/.conversation-claim.lock")
    }

    fn hold(&self) -> std::fs::File {
        ae::store::lock(&self.lock_path(), Duration::ZERO).expect("the free claim lock")
    }

    fn private(&self, command: &mut Runner) {
        let path = std::env::var("PATH").unwrap_or_default();
        let bin = self.root.parent().expect("scratch").join("bin");
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("HOME", &self.home)
            .env("CODEX_HOME", self.home.join(".codex"))
            .env("CLAUDE_CONFIG_DIR", self.home.join(".claude"))
            .env("AE_HOME", &self.root)
            .env("TMUX_TMPDIR", self.scratch.path())
            .env("PATH", format!("{}:{path}", bin.display()))
            .current_dir(&self.project)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }

    fn argv_path(&self, session: &str, slot: &str) -> PathBuf {
        self.scratch.join(format!("argv.{session}.{slot}"))
    }

    /// Start the seat as its pane does, with `tail` behind the slot.
    fn start(&self, session: &str, slot: &str, tail: &[&str]) -> OwnedChild {
        let mut command = ae();
        self.private(&mut command);
        command
            .env("AE_DUP_ARGV", self.argv_path(session, slot))
            .arg(ae::cli::RUN)
            .arg(self.dir(session))
            .arg(slot)
            .args(tail)
            .spawn()
            .expect("the real _run")
    }

    /// Start the seat, wait for its tool and return what the pane showed.
    fn run(&self, session: &str, slot: &str) -> String {
        let (code, said) = ended(self.start(session, slot, &[]));
        assert_eq!(code, Some(0), "{session}:{slot} starts: {said}");
        assert!(self.tool_ran(session, slot), "the tool runs: {said}");
        said
    }

    fn tool_ran(&self, session: &str, slot: &str) -> bool {
        self.argv_path(session, slot).is_file()
    }

    fn argv(&self, session: &str, slot: &str) -> Vec<String> {
        std::fs::read_to_string(self.argv_path(session, slot))
            .expect("the argv of the tool")
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Whether the argv of the last start holds `word` with `id` right behind it.
    fn pair(&self, session: &str, slot: &str, word: &str, id: &str) -> bool {
        self.argv(session, slot)
            .windows(2)
            .any(|pair| pair[0] == word && pair[1] == id)
    }

    /// Put the conversation `id` of `tool` into its store. `quotes` is the launch
    /// token that its text carries.
    fn plant(&self, tool: &str, id: &str, quotes: &str) {
        let now = ae::time::Timestamp::now().to_string();
        let day = now[..10].replace('-', "/");
        let marker = format!("AE_{}_LAUNCH_ID={quotes}", tool.to_uppercase());
        let project = self.project.display();
        let (path, body) = match tool {
            "claude" => (
                self.home
                    .join(".claude/projects")
                    .join(ae::carry::project_key(&self.project))
                    .join(format!("{id}.jsonl")),
                "{}\n".to_owned(),
            ),
            "codex" => (
                self.home
                    .join(".codex/sessions")
                    .join(day)
                    .join(format!("rollout-{id}.jsonl")),
                format!(
                    "{{\"timestamp\":\"{now}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{project}\"}}}}\n\
                     {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"{marker}\"}}]}}}}\n"
                ),
            ),
            "muse" => (
                self.home
                    .join(".local/share/muse/sessions")
                    .join(day)
                    .join(id)
                    .join("session.jsonl"),
                format!("{{\"record_json\":\"{marker}\"}}\n"),
            ),
            "agy" => (
                self.home
                    .join(".gemini/antigravity-cli/conversations")
                    .join(format!("{id}.db")),
                format!("SQLite format 3\0{marker}\0"),
            ),
            "gemini" => {
                let chats = self.home.join(".gemini/tmp/digest");
                std::fs::create_dir_all(&chats).expect("a gemini project");
                std::fs::write(chats.join(".project_root"), project.to_string())
                    .expect("the root of the gemini project");
                (
                    chats.join("chats").join(format!("session-{id}.json")),
                    format!("{{\"sessionId\":\"{id}\",\"history\":[\"{marker}\"]}}"),
                )
            }
            // ae does not look into the stores of Grok and OpenCode.
            _ => return,
        };
        std::fs::create_dir_all(path.parent().expect("a store")).expect("a store directory");
        std::fs::write(path, body).expect("a conversation");
    }

    /// Answer `opencode session list` with `(id, birth in ms)` of this project.
    fn opencode_lists(&self, sessions: &[(&str, i64)]) {
        let rows: Vec<String> = sessions
            .iter()
            .map(|(id, born)| {
                format!(
                    "{{\"id\":\"{id}\",\"directory\":\"{}\",\"created\":{born},\"updated\":{born}}}",
                    self.project.display()
                )
            })
            .collect();
        let bin = self.root.parent().expect("scratch").join("bin/opencode");
        self.executable(
            &bin,
            &format!("#!/bin/sh\ncat <<'JSON'\n[{}]\nJSON\n", rows.join(",")),
        );
    }

    fn capture(&self, session: &str, slot: &str) -> OwnedChild {
        let mut command = ae();
        self.private(&mut command);
        command
            .arg(ae::cli::CAPTURE_SID)
            .arg(self.dir(session))
            .args([slot, "%0"])
            .spawn()
            .expect("the real _capture-sid")
    }

    fn captured(&self, session: &str, slot: &str) {
        let (code, said) = ended(self.capture(session, slot));
        assert_eq!(code, Some(0), "a capture never fails loudly: {said}");
    }
}

/// The exit code and stderr of `child`.
fn ended(child: OwnedChild) -> (Option<i32>, String) {
    let out = child.wait_with_output().expect("the child ends");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The shape of an id that ae mints: 36 characters, hexadecimal in five groups.
fn is_uuid(id: &str) -> bool {
    id.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && id
            .bytes()
            .all(|byte| byte == b'-' || byte.is_ascii_hexdigit())
}

/// The seat of `session` yielded `id`: its tool opened another conversation, its
/// row no longer names `id`, and `id` is its newest predecessor.
fn assert_yielded(world: &World, session: &str, slot: &str, tool: &str, id: &str, why: &str) {
    assert!(
        !world.argv(session, slot).iter().any(|word| word == id),
        "{why}: {session}:{slot} did not open {id}: {:?}",
        world.argv(session, slot)
    );
    let now = world.id(session, slot);
    assert_ne!(now, id, "{why}: the row of {session}:{slot}");
    if matches!(tool, "claude" | "grok") {
        assert!(is_uuid(&now), "{why}: a fresh id: {now}");
        assert!(
            world.pair(session, slot, "--session-id", &now),
            "{why}: the tool opened the recorded fresh id {now}"
        );
    } else {
        assert_eq!(now, PENDING, "{why}: a fresh start waits for its capture");
    }
    assert_eq!(
        world.prior(session, slot).rsplit(',').next(),
        Some(format!("{tool}:{id}").as_str()),
        "{why}: the predecessor of {session}:{slot}"
    );
}

/// The seat of `session` goes on in `id` and records it.
fn assert_kept(world: &World, session: &str, slot: &str, tool: &str, id: &str, why: &str) {
    assert!(
        world.pair(session, slot, resume_word(tool), id)
            && !world.pair(session, slot, "--session-id", id),
        "{why}: {session}:{slot} opened {id}: {:?}",
        world.argv(session, slot)
    );
    assert_eq!(world.id(session, slot), id, "{why}: {session}:{slot}");
}

// ---------------------------------------------------------------------------
// a start that finds its conversation recorded by another seat
// ---------------------------------------------------------------------------

#[test]
fn a_start_yields_the_conversation_that_a_seat_of_another_session_records() {
    for tool in TOOLS {
        let id = id_of(tool);
        let world = World::new(&format!("other-{tool}"));
        world.session("mine", &[("main", "lead", tool, id)]);
        world.session("peer", &[("spawned.3", "holder", tool, id)]);
        world.plant(tool, id, "tok-any");
        let holder = world.meta("peer");

        let said = world.run("mine", "main");

        assert_yielded(&world, "mine", "main", tool, id, tool);
        assert_eq!(
            world.meta("peer"),
            holder,
            "{tool}: the holder is left alone"
        );
        assert!(!said.contains(ae::run::RESUMING), "{tool}: {said}");
        let choices = world.choices("mine");
        let [(action, choice)] = choices.as_slice() else {
            panic!("{tool}: one choice per start: {choices:?}");
        };
        assert_eq!(action, "conversation-lost-taken", "{tool}");
        assert_eq!(choice.prior.as_deref(), Some(id), "{tool}");
        assert_eq!(choice.id, world.id("mine", "main"), "{tool}");
        assert_eq!(
            Verdict::Current(choice.clone()).cell().as_deref(),
            Some(" · conv:lost(taken)"),
            "{tool}: the cell of ae list"
        );
    }
}

#[test]
fn a_start_yields_the_conversation_that_another_slot_of_its_own_session_records() {
    for tool in ["codex", "opencode", "claude"] {
        let id = id_of(tool);
        let world = World::new(&format!("own-{tool}"));
        world.session(
            "mine",
            &[("main", "lead", tool, id), ("worker.0", "holder", tool, id)],
        );
        world.plant(tool, id, "tok-any");

        world.run("mine", "worker.0");
        assert_yielded(&world, "mine", "worker.0", tool, id, tool);
        assert_eq!(world.id("mine", "main"), id, "{tool}: the other slot");

        // The first one left, so the second one is the only seat with the id.
        world.run("mine", "main");
        assert_kept(&world, "mine", "main", tool, id, tool);
    }
}

#[test]
fn the_pane_and_the_seat_are_told_who_has_the_conversation_and_what_can_be_done() {
    for tool in TOOLS {
        let id = id_of(tool);
        let world = World::new(&format!("told-{tool}"));
        world.session("mine", &[("main", "lead", tool, id)]);
        world.session("peer", &[("spawned.3", "holder", tool, id)]);
        world.plant(tool, id, "tok-any");

        let said = world.run("mine", "main");

        for piece in ["peer/holder", id, "the conversation is kept"] {
            assert!(said.contains(piece), "{tool}: {piece:?} in {said}");
        }
        let back = format!("ae reseat mine lead --conversation {id}");
        let none = "ae has no command to give it back to this seat";
        if tool == "claude" {
            assert!(said.contains(&back) && !said.contains(none), "{said}");
            assert!(
                said.contains("When peer/holder is retired or its session is ended"),
                "the command has its condition: {said}"
            );
        } else {
            assert!(said.contains(none), "{tool}: {said}");
            assert!(!said.contains("--conversation"), "{tool}: {said}");
        }
        // A command of the vendor would put a second tool into the conversation.
        for vendor in [
            format!("resume {id}"),
            format!("--resume {id}"),
            format!("--session {id}"),
        ] {
            assert!(!said.contains(&vendor), "{tool}: {said}");
        }
        if matches!(tool, "claude" | "codex") {
            let context = world.argv("mine", "main").join("\n");
            let core = core_word();
            let told = format!(
                "{TAKEN} Before any other work run: {core} brief 'mine' --seat 'lead' — it holds your notes and your open requests; do not repeat what it shows as done."
            );
            assert_eq!(context.matches("CONVERSATION:").count(), 1, "{context}");
            assert!(
                context.contains(&told),
                "{tool}: the seat itself is told {told:?}: {context}"
            );
        }
    }
}

/// An ordinary start of the orchestrator yields like every seat, because one with
/// a fresh conversation is better than none. It is loud.
#[test]
fn an_orchestrator_that_yields_is_told_to_inform_the_owner() {
    let world = World::new("role");
    world.session("mine", &[("main", "lead", "codex", ID)]);
    world.append("mine", "meta_agent=true");
    world.session("peer", &[("main", "holder", "codex", ID)]);
    world.plant("codex", ID, "tok-any");

    let said = world.run("mine", "main");

    assert_yielded(&world, "mine", "main", "codex", ID, "orchestrator");
    assert!(said.contains("peer/holder"), "{said}");
    let context = world.argv("mine", "main").join("\n");
    let core = core_word();
    let told = format!(
        "{TAKEN} Before any other work re-read the fleet state ({core} list, {core} brief --all) and tell the owner."
    );
    assert!(context.contains(&told), "expected {told:?} in {context}");
    assert_eq!(world.choices("mine")[0].0, "conversation-lost-taken");
}

#[test]
fn only_a_present_record_of_another_seat_takes_a_conversation() {
    let world = World::new("free");
    world.plant("codex", ID, "tok-any");
    // None of these is a positive record: a predecessor, a row without an id, an
    // id in another row, and metas that are damaged, no text, empty or missing.
    world.session("prior", &[("main", "a", "codex", PENDING)]);
    world.append("prior", &format!("harness_session_prior.main=codex:{ID}"));
    world.session("empty", &[("main", "a", "codex", "")]);
    world.append("empty", &format!("goal=revive {ID}"));
    for (name, meta) in [
        ("damaged", &b"broken row\nschema=2\nseat.main="[..]),
        ("bytes", &b"schema=2\nseat.main=a\n\xff\xfe\n"[..]),
        ("blank", &b""[..]),
    ] {
        std::fs::create_dir_all(world.dir(name)).expect("a session directory");
        std::fs::write(world.dir(name).join("meta"), meta).expect("a damaged meta");
    }
    std::fs::create_dir_all(world.dir("bare")).expect("a session without a meta");

    world.session("mine", &[("main", "lead", "codex", ID)]);
    let said = world.run("mine", "main");
    assert_kept(&world, "mine", "main", "codex", ID, "no positive record");
    assert!(said.contains(ae::run::RESUMING), "{said}");
    assert_eq!(world.choices("mine")[0].0, "conversation-resumed");

    // Two seats without an id share no conversation.
    world.session(
        "mine",
        &[
            ("main", "lead", "codex", PENDING),
            ("worker.0", "b", "codex", PENDING),
        ],
    );
    world.run("mine", "main");
    let last = world.choices("mine").pop().expect("a choice").0;
    assert_eq!(last, "conversation-lost-no-id");
}

#[test]
fn a_printed_plan_changes_no_record() {
    let world = World::new("print");
    world.session("mine", &[("main", "lead", "codex", ID)]);
    world.session("peer", &[("main", "holder", "codex", ID)]);
    world.plant("codex", ID, "tok-any");
    let before = (world.meta("mine"), world.meta("peer"));

    let (code, said) = ended(world.start("mine", "main", &["--print"]));

    assert_eq!(code, Some(0), "{said}");
    assert_eq!((world.meta("mine"), world.meta("peer")), before);
    assert!(!world.tool_ran("mine", "main") && world.events("mine").is_empty());
}

/// A move kept this conversation for this seat, so no fresh one may replace it.
#[test]
fn a_strict_resume_refuses_and_its_record_still_counts() {
    let world = World::new("strict");
    world.session("mine", &[("main", "lead", "codex", ID)]);
    world.session("peer", &[("main", "holder", "codex", ID)]);
    world.plant("codex", ID, "tok-any");
    std::fs::write(
        ae::run::must_resume_marker(&world.dir("mine"), "main"),
        format!("{ID} {}\n", token("mine", "main")),
    )
    .expect("the strict line");

    let (code, said) = ended(world.start("mine", "main", &[]));

    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("peer/holder"), "the holder is named: {said}");
    assert!(!world.tool_ran("mine", "main"), "no tool runs: {said}");
    assert_eq!(world.id("mine", "main"), ID, "the row stays");
    assert_eq!(world.prior("mine", "main"), "");

    // The refused seat still records it, so the other one yields. Then it is free.
    world.run("peer", "main");
    assert_yielded(&world, "peer", "main", "codex", ID, "the other seat");
    world.run("mine", "main");
    assert_kept(&world, "mine", "main", "codex", ID, "the strict seat");
}

// ---------------------------------------------------------------------------
// starts at the same moment, and a lock that is not free
// ---------------------------------------------------------------------------

/// The seats that record `id`; each opened it, and every other one yielded it.
fn keepers(world: &World, seats: &[(&str, &str)], tool: &str, id: &str, why: &str) -> usize {
    seats
        .iter()
        .filter(|(session, slot)| {
            let keeps = world.id(session, slot) == id;
            if keeps {
                assert_kept(world, session, slot, tool, id, why);
            } else {
                assert_yielded(world, session, slot, tool, id, why);
            }
            keeps
        })
        .count()
}

/// A login starts all sessions at once. Exactly one seat keeps the conversation:
/// two would share it, and none would lose it.
#[test]
fn seats_that_start_together_leave_the_conversation_to_exactly_one() {
    let sessions = [("one", "main"), ("two", "main"), ("three", "main")];
    let slots = [("solo", "main"), ("solo", "worker.0")];
    for (round, tool) in ["codex", "opencode", "claude", "codex", "codex", "codex"]
        .into_iter()
        .enumerate()
    {
        let id = id_of(tool);
        for seats in [&sessions[..], &slots[..]] {
            let why = format!("round {round}, {tool}, {} seats", seats.len());
            let world = World::new(&format!("race-{round}-{}", seats.len()));
            world.plant(tool, id, "tok-any");
            if seats.len() == sessions.len() {
                for (session, slot) in seats {
                    world.session(session, &[(*slot, "lead", tool, id)]);
                }
            } else {
                world.session(
                    "solo",
                    &[("main", "lead", tool, id), ("worker.0", "peer", tool, id)],
                );
            }
            // The first rounds let every start arrive before the first may decide.
            let held = (round < 3).then(|| world.hold());
            let starts: Vec<OwnedChild> = seats
                .iter()
                .map(|(session, slot)| world.start(session, slot, &[]))
                .collect();
            if let Some(held) = held {
                std::thread::sleep(HOLD);
                drop(held);
            }
            for start in starts {
                let (code, said) = ended(start);
                assert_eq!(code, Some(0), "{why}: every seat starts: {said}");
            }
            assert_eq!(keepers(&world, seats, tool, id, &why), 1, "{why}");
        }
    }
}

/// A lock that never gets free stops no seat. A seat with its own conversation
/// keeps it, and a conversation that another seat records is never opened: its
/// row names the id for as long as it may open it, so one of two sees the other.
/// A seat that does not start holds its conversation too.
#[test]
fn a_start_goes_on_without_the_lock_and_never_into_a_recorded_conversation() {
    for busy in [true, false] {
        let world = World::new(if busy { "busy" } else { "nolock" });
        let held = busy.then(|| world.hold());
        if !busy {
            std::fs::create_dir(world.lock_path()).expect("a lock path that is no file");
        }
        world.plant("codex", ID, "tok-any");
        world.plant("codex", OLDER, "tok-any");
        world.session("alone", &[("main", "lead", "codex", OLDER)]);
        world.session("one", &[("main", "lead", "codex", ID)]);
        world.session("two", &[("main", "lead", "codex", ID)]);
        world.plant("codex", PARKED, "tok-any");
        world.session("parked", &[("main", "holder", "codex", PARKED)]);
        world.session("late", &[("main", "lead", "codex", PARKED)]);

        let starts =
            ["alone", "one", "two", "late"].map(|session| world.start(session, "main", &[]));
        for start in starts {
            let (code, said) = ended(start);
            assert_eq!(code, Some(0), "busy {busy}: the seat starts: {said}");
        }
        assert_kept(&world, "alone", "main", "codex", OLDER, "its own");
        assert_yielded(&world, "late", "main", "codex", PARKED, "a parked holder");
        assert_eq!(world.id("parked", "main"), PARKED, "the parked holder");
        let seats = [("one", "main"), ("two", "main")];
        let kept = keepers(&world, &seats, "codex", ID, "without the lock");
        assert!(kept <= 1, "busy {busy}: {kept} seats keep it");
        drop(held);
    }
}

// ---------------------------------------------------------------------------
// a capture that finds a conversation another seat records
// ---------------------------------------------------------------------------

#[test]
fn a_capture_never_records_the_conversation_of_another_seat() {
    for (tool, id) in [("codex", ID), ("gemini", GEM), ("agy", ID), ("muse", ID)] {
        for own in [false, true] {
            let why = format!("{tool}, own session {own}");
            let world = World::new(&format!("cap-{tool}-{own}"));
            let mine = ("main", "lead", tool, PENDING);
            let holder = ("worker.0", "holder", tool, id);
            let owner = if own { "mine" } else { "peer" };
            if own {
                world.session("mine", &[mine, holder]);
            } else {
                world.session("mine", &[mine]);
                world.session("peer", &[holder]);
            }
            // Gemini falls back to the newest chat of the directory; the other
            // stores prove a seat by its token, which this text quotes.
            let quotes = if tool == "gemini" {
                token(owner, "worker.0")
            } else {
                token("mine", "main")
            };
            world.plant(tool, id, &quotes);

            // The watchdog looks again at every tick, so a second look comes. It
            // may not add a row, or the journal grows for as long as both live.
            world.captured("mine", "main");
            world.captured("mine", "main");

            assert_eq!(world.id("mine", "main"), PENDING, "{why}");
            assert_eq!(world.id(owner, "worker.0"), id, "{why}: the holder");
            let refused: Vec<String> = world
                .events("mine")
                .into_iter()
                .filter(|event| event.action == "capture-refused")
                .map(|event| event.summary.unwrap_or_default())
                .collect();
            assert_eq!(refused.len(), 1, "{why}: one row: {refused:?}");
            let holder = format!("{owner}/holder");
            assert!(
                refused[0].contains(&holder) && refused[0].contains(id),
                "{why}: {refused:?}"
            );
        }
    }
}

/// One row for each launch: a later launch of the seat is told again.
#[test]
fn a_refused_capture_is_journaled_again_for_the_next_launch() {
    let world = World::new("cap-again");
    world.session("mine", &[("main", "lead", "gemini", PENDING)]);
    world.session("peer", &[("main", "holder", "gemini", GEM)]);
    world.plant("gemini", GEM, "tok-any");
    for launches in 1..=2 {
        world.captured("mine", "main");
        world.captured("mine", "main");
        let refused = world
            .events("mine")
            .iter()
            .filter(|event| event.action == "capture-refused")
            .count();
        assert_eq!(refused, launches, "one row for each launch");
        let meta = String::from_utf8(world.meta("mine")).expect("text");
        let next = meta.replace(&token("mine", "main"), &token("mine", "next"));
        std::fs::write(world.dir("mine").join("meta"), next).expect("the next launch");
    }
}

/// A conversation that another session records is no candidate, so the seat still
/// finds the older one that nobody records.
#[test]
fn an_opencode_seat_looks_past_the_conversation_of_another_session() {
    let own = "ses_ownownownownownownownownow";
    let world = World::new("cap-oc");
    world.session("mine", &[("main", "lead", "opencode", PENDING)]);
    world.session("peer", &[("main", "holder", "opencode", SES)]);
    world.opencode_lists(&[(SES, 9_000), (own, 5_000)]);

    world.captured("mine", "main");

    assert_eq!(world.id("mine", "main"), own);
    assert_eq!(world.id("peer", "main"), SES);
}

/// Ruled: a pending `OpenCode` seat of ANOTHER session does not count. One stale
/// row would block a directory for ever.
#[test]
fn a_pending_opencode_seat_of_another_session_blocks_no_capture() {
    let world = World::new("cap-ocpend");
    world.session("mine", &[("main", "lead", "opencode", PENDING)]);
    world.session("peer", &[("main", "holder", "opencode", PENDING)]);
    world.opencode_lists(&[(SES, 9_000)]);

    world.captured("mine", "main");

    assert_eq!(world.id("mine", "main"), SES);
}

#[test]
fn a_capture_is_refused_by_a_positive_record_only() {
    let world = World::new("cap-free");
    world.session("mine", &[("main", "lead", "gemini", PENDING)]);
    world.session("prior", &[("main", "a", "gemini", PENDING)]);
    world.append("prior", &format!("harness_session_prior.main=gemini:{ID}"));
    std::fs::create_dir_all(world.dir("bare")).expect("a session without a meta");
    std::fs::create_dir_all(world.dir("damaged")).expect("a session directory");
    std::fs::write(world.dir("damaged").join("meta"), b"broken row\n\xff").expect("damage");
    world.plant("gemini", ID, &token("mine", "main"));

    world.captured("mine", "main");

    assert_eq!(world.id("mine", "main"), ID);
}

/// The look at the other records and the write are one step under the claim lock:
/// a record that lands while a capture waits for the lock refuses it.
#[test]
fn a_capture_looks_at_the_other_records_under_the_lock() {
    let world = World::new("cap-late");
    world.session("mine", &[("main", "lead", "gemini", PENDING)]);
    world.session("peer", &[("main", "holder", "gemini", PENDING)]);
    world.plant("gemini", GEM, &token("mine", "main"));

    let held = world.hold();
    let capture = world.capture("mine", "main");
    std::thread::sleep(HOLD);
    world.session("peer", &[("main", "holder", "gemini", GEM)]);
    drop(held);
    let (code, said) = ended(capture);

    assert_eq!(code, Some(0), "{said}");
    assert_eq!(world.id("mine", "main"), PENDING);
}

#[test]
fn a_capture_without_the_lock_stays_pending_and_the_next_one_records() {
    let world = World::new("cap-busy");
    world.session("mine", &[("main", "lead", "gemini", PENDING)]);
    world.plant("gemini", GEM, &token("mine", "main"));

    let held = world.hold();
    world.captured("mine", "main");
    assert_eq!(world.id("mine", "main"), PENDING, "the lock is not free");
    drop(held);

    world.captured("mine", "main");
    assert_eq!(world.id("mine", "main"), GEM, "the lock is free again");
}

#[test]
fn two_captures_at_once_record_one_conversation_once() {
    let world = World::new("cap-race");
    for session in ["one", "two"] {
        world.session(session, &[("main", "lead", "gemini", PENDING)]);
    }
    world.plant("gemini", GEM, "tok-any");

    let held = world.hold();
    let captures = ["one", "two"].map(|session| world.capture(session, "main"));
    std::thread::sleep(HOLD);
    drop(held);
    for capture in captures {
        let (code, said) = ended(capture);
        assert_eq!(code, Some(0), "{said}");
    }

    let mut ids = [world.id("one", "main"), world.id("two", "main")];
    ids.sort();
    assert_eq!(ids, [GEM, PENDING]);
}

/// The handshake may replace a recorded id, but not with one of another seat.
#[test]
fn a_codex_handshake_is_refused_and_names_the_holder() {
    let world = World::new("regsid");
    world.session("mine", &[("main", "lead", "codex", OLDER)]);
    world.session("peer", &[("main", "holder", "codex", ID)]);
    world.plant("codex", ID, &token("mine", "main"));
    let rendered = ae()
        .env("AE_HOME", &world.root)
        .arg(ae::cli::SHIMS_RENDER)
        .arg(world.dir("mine"))
        .output()
        .expect("the helpers of the session");
    assert!(rendered.status.success(), "SETUP: {rendered:?}");

    let register = |id: &str| {
        let mut command = helper(&world.dir("mine").join("_register-sid"));
        world.private(&mut command);
        ended(command.args(["main", id]).spawn().expect("the handshake"))
    };
    let (code, said) = register(ID);

    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("peer/holder") && said.contains(ID), "{said}");
    assert_eq!(world.id("mine", "main"), OLDER, "the row stays");

    // The same handshake is taken once nobody else records the conversation.
    world.session("peer", &[("main", "holder", "codex", PENDING)]);
    let (code, said) = register(ID);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(world.id("mine", "main"), ID);
}

// ---------------------------------------------------------------------------
// a renamed session, whose old directory name stays as an alias
// ---------------------------------------------------------------------------

/// One directory with two names holds one seat, so that seat is no other holder.
#[test]
fn a_seat_of_a_renamed_session_resumes_its_own_conversation_under_both_paths() {
    for tool in ["codex", "claude", "opencode"] {
        for whole in [true, false] {
            for path in ["fresh", "old"] {
                let id = id_of(tool);
                let why = format!("{tool}, whole target {whole}, started through {path}");
                let world = World::new(&format!("ren-{tool}-{whole}-{path}"));
                world.session("fresh", &[("main", "lead", tool, id)]);
                world.alias("old", "fresh", whole);
                world.plant(tool, id, "tok-any");

                world.run(path, "main");

                assert_kept(&world, path, "main", tool, id, &why);
                assert_eq!(world.prior("fresh", "main"), "", "{why}: no predecessor");
                let choices = world.choices("fresh");
                assert!(
                    choices.len() == 1 && !choices[0].0.starts_with("conversation-lost"),
                    "{why}: {choices:?}"
                );
            }
        }
    }
}

/// A resumed Codex seat registers the id that its own row already has.
#[test]
fn a_seat_of_a_renamed_session_records_its_own_conversation_under_both_paths() {
    for path in ["fresh", "old"] {
        let world = World::new(&format!("rencap-{path}"));
        world.session(
            "fresh",
            &[
                ("main", "lead", "codex", PENDING),
                ("worker.0", "peer", "gemini", PENDING),
            ],
        );
        world.alias("old", "fresh", true);
        world.plant("codex", ID, &token("fresh", "main"));
        world.plant("gemini", GEM, &token("fresh", "worker.0"));
        let rendered = ae()
            .env("AE_HOME", &world.root)
            .arg(ae::cli::SHIMS_RENDER)
            .arg(world.dir("fresh"))
            .output()
            .expect("the helpers of the session");
        assert!(rendered.status.success(), "SETUP: {rendered:?}");

        for look in ["first", "second"] {
            let mut command = helper(&world.dir(path).join("_register-sid"));
            world.private(&mut command);
            let child = command.args(["main", ID]).spawn().expect("the handshake");
            let (code, said) = ended(child);
            assert_eq!(code, Some(0), "{path}, {look} handshake: {said}");
            assert_eq!(world.id("fresh", "main"), ID, "{path}, {look}");

            world.captured(path, "worker.0");
            assert_eq!(world.id("fresh", "worker.0"), GEM, "{path}, {look}");
        }
        let refused = world
            .events("fresh")
            .iter()
            .any(|event| event.action == "capture-refused");
        assert!(!refused, "{path}: no capture is refused");
    }
}

/// An alias hides no real holder. The notice has the name of its session now,
/// because ae takes no command for the old one.
#[test]
fn another_holder_still_counts_when_the_sessions_have_aliases() {
    for path in ["fresh", "old"] {
        let world = World::new(&format!("renheld-{path}"));
        world.session("fresh", &[("main", "lead", "codex", ID)]);
        world.session("peer", &[("spawned.3", "holder", "codex", ID)]);
        world.alias("old", "fresh", true);
        world.alias("a-was", "peer", true);
        world.alias("z-was", "peer", true);
        world.plant("codex", ID, "tok-any");
        let holder = world.meta("peer");

        let said = world.run(path, "main");

        assert_yielded(&world, path, "main", "codex", ID, path);
        assert!(said.contains("peer/holder"), "{path}: {said}");
        assert!(!said.contains("-was/holder"), "{path}: {said}");
        assert_eq!(world.meta("peer"), holder, "{path}: the holder");
    }
}

/// The same for a capture: the old path of its own session skips no check.
#[test]
fn a_capture_under_both_paths_is_refused_by_a_holder_behind_aliases() {
    for path in ["fresh", "old"] {
        let world = World::new(&format!("rencapheld-{path}"));
        world.session("fresh", &[("main", "lead", "gemini", PENDING)]);
        world.session("peer", &[("spawned.3", "holder", "gemini", GEM)]);
        world.alias("old", "fresh", true);
        world.alias("a-was", "peer", true);
        world.alias("z-was", "peer", true);
        world.plant("gemini", GEM, &token("fresh", "main"));

        world.captured(path, "main");

        assert_eq!(world.id("fresh", "main"), PENDING, "{path}");
        assert_eq!(world.id("peer", "spawned.3"), GEM, "{path}: the holder");
        let refused: Vec<String> = world
            .events("fresh")
            .into_iter()
            .filter(|event| event.action == "capture-refused")
            .map(|event| event.summary.unwrap_or_default())
            .collect();
        assert_eq!(refused.len(), 1, "{path}: one row: {refused:?}");
        assert!(
            refused[0].contains("peer/holder")
                && refused[0].contains(GEM)
                && !refused[0].contains("-was/holder"),
            "{path}: {refused:?}"
        );
    }
}
