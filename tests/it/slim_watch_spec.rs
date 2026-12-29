//! The start size check. A slim start that still reads the big files shows it in its first request.
//! The watchdog adds up that request from the transcript of the client and tells the lead once when
//! it is above 30,000 tokens.
//!
//! The session is a private tmux server with fake clients, the test writes the transcripts, and the
//! real watchdog runs one cycle for each signal of the test. All seats stand in one session: two
//! starts are too big, and every other seat must stay unnamed in the same cycles that tell those
//! two. How the notice is worded, and how many cycles it takes, stays open.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the fixture builds a private session, its transcripts and its watchdog"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use ae::harness_state::{HarnessState, classify};
use ae::tool::ToolKind;

use super::cli::OwnedChild;
use super::codexfake::{self, AT_80, Plan};
use super::renametell_routing_spec::{A, CEILING, Rig};
use super::support::edit_once;
use super::watchdog_step::Stepper;

const SESSION: &str = "almanac";

/// What the fake client draws over and under its box, and the box of the real client.
const FRAME: [[&str; 2]; 2] = [
    [
        r"fake transcript\r\n",
        r"\xe2\x9c\xbb Crunched for 1s \xc2\xb7 done 4:01 PM\r\n$border\r\n",
    ],
    [
        r"  fake-model ~/x\r\n",
        r"  \xf0\x9f\xa7\xa0 fake-model\r\n  \xe2\x8f\xb5\xe2\x8f\xb5 bypass permissions on\r\n",
    ],
];

/// The tokens of one request: new input, written to the cache, read from the cache.
type Size = [u64; 3];

/// 30,503 and 41,250 tokens. No single part of them is above the limit.
const BIG: Size = [3, 18_000, 12_500];
const BIGGER: Size = [1_250, 20_000, 20_000];
/// 30,000 tokens: the limit itself is allowed.
const LIMIT: Size = [5_000, 10_000, 15_000];
/// 16,000 tokens: below the limit, and above it when somebody counts the request twice.
const HALF: Size = [0, 10_000, 6_000];
/// 90,000 tokens: a conversation that has grown.
const GROWN: Size = [0, 30_000, 60_000];

/// Request `number` of a conversation. The client writes one row for each block of an answer, and
/// each row repeats the tokens of the whole request.
fn request(number: usize, [input, written, read]: Size) -> String {
    let row = format!(
        r#"{{"type":"assistant","isSidechain":false,"timestamp":"2026-12-01T08:00:0{number}.000Z","requestId":"req-{number}","message":{{"id":"msg-{number}","type":"message","role":"assistant","model":"claude-opus-5-6","content":[{{"type":"text","text":"ok"}}],"usage":{{"input_tokens":{input},"cache_creation_input_tokens":{written},"cache_read_input_tokens":{read},"output_tokens":7}}}}}}"#
    );
    format!("{row}\n{row}\n")
}

/// A transcript: the first words of the user, then `requests`.
fn talk(requests: &[Size]) -> String {
    let mut text = String::from(
        "{\"type\":\"user\",\"isSidechain\":false,\"timestamp\":\"2026-12-01T08:00:00.000Z\",\
         \"message\":{\"role\":\"user\",\"content\":\"Read the brief.\"}}\n",
    );
    for (at, size) in requests.iter().enumerate() {
        text.push_str(&request(at + 1, *size));
    }
    text
}

/// A worker of the session.
struct Worker {
    name: &'static str,
    client: &'static str,
    /// The value of its slim row.
    form: Option<&'static str>,
    /// Its transcript, if the client wrote one.
    talk: Option<String>,
}

const fn worker(name: &'static str, form: Option<&'static str>, talk: Option<String>) -> Worker {
    Worker {
        name,
        client: "claude",
        form,
        talk,
    }
}

/// Conversation `number` of the worker on slot `spawned.<at>`. An id of Codex holds the time when
/// the conversation began, here in the evening of 7 October 2025.
fn conversation(client: &str, at: usize, number: usize) -> String {
    let version = if client == "codex" { 7 } else { 4 };
    format!("0199c0de-7777-{version}890-abcd-0000000000{number}{at}")
}

struct World {
    rig: Rig,
    /// Where Claude keeps the transcripts of this work folder.
    store: PathBuf,
    /// Where Codex keeps the rollouts of the day of [`conversation`].
    day: PathBuf,
}

impl World {
    fn new(tag: &str, workers: &[Worker]) -> Self {
        let rig = Rig::new(tag);
        let agent = rig.scratch.join("claude");
        let mut fake = fs::read_to_string(&agent).expect("SETUP: the fake client");
        for [from, to] in FRAME {
            fake = edit_once(&fake, from, to);
        }
        fs::write(&agent, fake).expect("SETUP: the fake client with its frame");
        let [lead, _] = rig.create(SESSION, A);
        let here = fs::canonicalize(&rig.scratch).expect("SETUP: the work folder");
        let account = here.join("account");
        let key = ae::carry::project_key(&here);
        let store = account.join("projects").join(key);
        let day = account.join("sessions/2025/10/07");
        for folder in [&store, &day] {
            fs::create_dir_all(folder).expect("SETUP: the account");
        }
        fs::write(rig.root.join("slim-rules.md"), "Hard limits.\n").expect("SETUP: the core text");
        let config = fs::read_to_string(&rig.config).expect("SETUP: the config");
        let both = edit_once(&config, "fake = claude\n", "fake = claude\nsol = codex\n");
        fs::write(&rig.config, both).expect("SETUP: a profile for each client");
        let world = Self { rig, store, day };

        let mut rows = format!("work_dir={}\n", here.display());
        for (at, worker) in workers.iter().enumerate() {
            let (name, client) = (worker.name, worker.client);
            let profile = if client == "codex" { "sol" } else { "fake" };
            let id = conversation(client, at, 0);
            let pane = world.pane(at, worker);
            writeln!(
                rows,
                "seat.spawned.{at}={name}\nprofile.spawned.{at}={profile}\n\
                 agent_bin.spawned.{at}={client}\nharness_session.spawned.{at}={id}\n\
                 launch_id.spawned.{at}=tok-{name}\nconfig_home.spawned.{at}={}\n\
                 pane.spawned.{at}={pane}",
                account.display()
            )
            .expect("SETUP: the rows of a worker");
            if let Some(form) = worker.form {
                writeln!(rows, "slim.spawned.{at}={form}").expect("SETUP: the slim row");
            }
            if let Some(talk) = &worker.talk {
                world.writes(client, &id, talk);
            }
        }
        let meta = world.meta();
        let kept = meta.lines().filter(|row| !row.starts_with("work_dir="));
        let kept: Vec<&str> = kept.collect();
        world.write_meta(&format!("{}\n{rows}", kept.join("\n")));
        world.until("SETUP: the lead is free", || {
            let screen = world.rig.tmux(&["capture-pane", "-p", "-t", &lead]);
            classify(&screen, ToolKind::Claude) == HarnessState::Idle
        });
        world
    }

    /// Install the suite's Codex for the worker `name`. Each one has a folder of its own, because it
    /// writes its state there.
    fn codex(&self, name: &str) -> PathBuf {
        let folder = self.rig.scratch.join(format!("codex-{name}"));
        fs::create_dir(&folder).expect("SETUP: a folder for one Codex");
        let plan = Plan {
            frames: AT_80,
            starting: Duration::ZERO,
            ..Plan::KNOWN
        };
        codexfake::install(&folder.join("codex"), &folder, plan);
        folder
    }

    /// The pane of the worker on slot `spawned.<at>`, in a window of its own.
    fn pane(&self, at: usize, worker: &Worker) -> String {
        let name = worker.name;
        let codex = (worker.client == "codex").then(|| self.codex(name));
        let run = if let Some(folder) = &codex {
            format!("exec perl {}", folder.join("codex").display())
        } else {
            let agent = self.rig.scratch.join("claude");
            let receipt = self.rig.receipt(A, name);
            format!("exec perl {} {}", agent.display(), receipt.display())
        };
        let made = ["new-window", "-d", "-t", SESSION, "-n", name, "-P"];
        let made = [&made[..], &["-F", "#{pane_id}", &run]].concat();
        let pane = self.rig.tmux(&made).trim().to_owned();
        let slot = format!("spawned.{at}");
        for (option, value) in [("@ae_slot", slot.as_str()), ("@ae_agent", name)] {
            let words = ["set-option", "-p", "-t", &pane, option, value];
            self.rig.tmux(&words);
        }
        if let Some(folder) = codex {
            let state = folder.join("codex.state");
            self.until("SETUP: an idle Codex", || {
                fs::read_to_string(&state).is_ok_and(|state| state == "ready")
            });
        }
        pane
    }

    fn meta(&self) -> String {
        fs::read_to_string(self.rig.dir(SESSION).join("meta")).expect("SETUP: the meta")
    }

    fn write_meta(&self, text: &str) {
        fs::write(self.rig.dir(SESSION).join("meta"), text).expect("SETUP: the edited meta");
    }

    /// The client writes the transcript of conversation `id`.
    fn writes(&self, client: &str, id: &str, talk: &str) {
        let file = if client == "codex" {
            self.day
                .join(format!("rollout-2025-10-07T22-50-29-{id}.jsonl"))
        } else {
            self.store.join(format!("{id}.jsonl"))
        };
        fs::write(file, talk).expect("SETUP: a transcript");
    }

    #[track_caller]
    fn until(&self, what: &str, met: impl Fn() -> bool) {
        let deadline = Instant::now() + CEILING;
        while !met() {
            assert!(Instant::now() < deadline, "{what}: {}", self.said());
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Each text that the lead got and that names `seat`.
    fn told(&self, seat: &str) -> Vec<String> {
        let texts = self.rig.received(A, "lead").into_iter();
        let names = |text: &String| {
            let mut words = text.split(|at: char| !at.is_alphanumeric());
            words.any(|word| word == seat)
        };
        texts.filter(names).collect()
    }

    /// What there is to read when a wait ends without its notice.
    fn said(&self) -> String {
        let read = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
        format!(
            "the lead got {:?}\njournal: {}\nwatchdog: {}",
            self.rig.received(A, "lead"),
            read(self.rig.dir(SESSION).join("events.jsonl")),
            read(self.rig.scratch.join("watch.err"))
        )
    }

    /// The real watchdog of the session after its first cycle. Dropped, it is gone.
    fn watchdog(&self, channel: &str) -> Watchdog {
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.rig.scratch.join("watch.err"))
            .expect("SETUP: the log of the watchdog");
        let daemon = self
            .rig
            .command(None)
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(self.rig.dir(SESSION))
            .args(["--interval", "1", "--step-channel", channel])
            .args(["--stale-secs", "999999", "--idle-nudge-secs", "0"])
            .args(["--tg-supervise-secs", "0"])
            .env("AE_SEND_DEFER_SEC", "1")
            .env_remove("AE_SENDER_OVERRIDE")
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("SETUP: the real watchdog");
        let mut stepper = Stepper::new(&self.rig.socket, channel);
        stepper.ready();
        Watchdog {
            _daemon: daemon,
            stepper,
        }
    }
}

/// It runs one cycle for each signal of the test.
struct Watchdog {
    _daemon: OwnedChild,
    stepper: Stepper,
}

/// The whole numbers in `text`, which may write 30503 or 30,503.
fn numbers(text: &str) -> Vec<String> {
    let words = text.split(|at: char| !at.is_ascii_digit() && at != ',');
    words.map(|word| word.replace(',', "")).collect()
}

/// The lead got one text about `seat` for each of `starts`, in this order and with its tokens.
#[track_caller]
fn assert_told(world: &World, seat: &str, starts: &[Size]) {
    let told = world.told(seat);
    assert_eq!(told.len(), starts.len(), "{seat}: {}", world.said());
    for (text, start) in told.iter().zip(starts) {
        let tokens = start.iter().sum::<u64>().to_string();
        assert!(numbers(text).contains(&tokens), "{tokens}: {text}");
    }
}

/// S16. Kills: silence, a check of the normal seats, a check that adds up the wrong rows or parts,
/// a notice in each cycle, and a watchdog that forgets at its restart what it told.
#[test]
fn a_slim_start_above_30000_tokens_is_told_to_the_lead_once() {
    let cut = request(1, GROWN);
    let world = World::new(
        "thin-size",
        &[
            worker("quill", Some("on"), Some(talk(&[BIG, HALF]))),
            worker("inkpot", Some("bare"), Some(talk(&[BIGGER]))),
            worker("blotter", Some("on"), Some(talk(&[LIMIT]))),
            worker("ledger", Some("on"), Some(talk(&[HALF, GROWN]))),
            worker("folio", None, Some(talk(&[GROWN]))),
            worker("binder", Some("on"), None),
            // The client died while it wrote its first answer.
            worker("stapler", Some("on"), Some(cut[..cut.len() / 4].to_owned())),
        ],
    );
    let assert_all = |quill: &[Size]| {
        assert_told(&world, "quill", quill);
        assert_told(&world, "inkpot", &[BIGGER]);
        for seat in ["blotter", "ledger", "folio", "binder", "stapler"] {
            assert_told(&world, seat, &[]);
        }
    };

    let mut watch = world.watchdog("thin-size-a");
    let both = || !world.told("quill").is_empty() && !world.told("inkpot").is_empty();
    let heard = watch.stepper.step_until(both);
    assert!(heard.is_some(), "the lead hears of both: {}", world.said());
    watch.stepper.steps(3);
    assert_all(&[BIG]);
    drop(watch);

    let mut watch = world.watchdog("thin-size-b");
    watch.stepper.steps(3);
    assert_all(&[BIG]);
    drop(watch);

    // The same seat opens another conversation, which is too big as well.
    let [old, new] = [0, 1].map(|number| conversation("claude", 0, number));
    world.writes("claude", &new, &talk(&[BIGGER]));
    let row = |id: &str| format!("harness_session.spawned.0={id}\n");
    world.write_meta(&edit_once(&world.meta(), &row(&old), &row(&new)));
    let mut watch = world.watchdog("thin-size-c");
    let heard = watch.stepper.step_until(|| world.told("quill").len() > 1);
    assert!(heard.is_some(), "a new conversation: {}", world.said());
    watch.stepper.steps(3);
    assert_all(&[BIG, BIGGER]);
}

#[path = "slim_codex_watch_spec.rs"]
mod slim_codex_watch_spec;
