//! Frozen staleack acceptance: an orchestrator that waits for its owner is not
//! "stuck" (lead ruling ae-20261227T033429Z-2ca97a98, base `9f79713f4`).
//!
//! Oracle: the ruling. An overview is acknowledged by `state done` as before, or
//! by a positively Idle frame that a LATER watchdog cycle reads after a delivery
//! whose submit was verified. Own events, other actors, a draft, a running turn,
//! a limit and a turn that ended on an error row are no sign.
//!
//! Black-box: the real `_watchdog-run`, stepped cycle by cycle on a private tmux
//! server, over a checkpoint, a journal and a drawn screen. The fixture sets no
//! ae verdict. It names one new contract and no new symbol, so it compiles on the
//! base: the checkpoint field [`PROOF`], the epoch second of the cycle that read
//! the proof. It proves only while it is after the latest delivery and not in
//! the future.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private tmux server, journal and checkpoint"
)]

use std::fs;
use std::io::Write as _;
use std::mem::ManuallyDrop;
use std::process::Stdio;
use std::time::Duration;

use ae::events::Event;
use ae::harness_state::{HarnessState, classify};
use ae::json::{self, Value};
use ae::monitor::{STATE_NAME, State};
use ae::time::Timestamp;
use ae::tool::ToolKind;

use super::app_writer_spec::Rig;
use super::cli::{OwnedChild, ae};
use super::o2guard_p2_spec::World;
use super::orchrename_charter_spec::turn_fixture;
use super::watchdog_step::Stepper;

/// The one new checkpoint field.
const PROOF: &str = "overview_turn_seen_at";
const OLDEST: &str = "overview_delivered_at";
const LATEST: &str = "overview_last_delivered_at";

const WEDGE: &str = "meta-agent not acknowledging overviews";
/// The summary of a verified overview send.
const SENT: &str = "fleet overview changed";
const CLEAR_TURN: &str = "meta-agent took a turn after the latest overview";
const CLEAR_DONE: &str = "meta-agent acknowledging overviews again (done received)";

const IDLE: &str = "• Fixture finished";
const BUSY: &str = "• Working (3s · esc to interrupt)";
/// The statement of the shared fixture that draws the row above the box.
const DRAWN: &str = r#"print (-e "$control.busy" ? "• Working (3s · esc to interrupt)\r\n" : "• Fixture finished\r\n");"#;
/// The same place, drawing the rows of `control.rows` when the test wrote it.
const REDRAWN: &str = r#"if (open(my $rows, '<:raw', "$control.rows")) {
        local $/;
        my $text = <$rows>;
        close($rows);
        $text =~ s/\n/\r\n/g;
        print $text;
    } else {
        print "• Fixture finished\r\n";
    }"#;

/// A fleet digest no fixture renders, then the digest of an empty `NEEDS YOU`:
/// the overview differs, but nothing makes it due before the spacing ends.
const SEED_HASH: &str = "1111111111111111cbf29ce484222325";

const CLAUDE_IDLE: &str =
    include_str!("../fixtures/harness-state/clearhint/H-idle-classic-2.1.354-80cols.txt");
const CLAUDE_LOGIN: &str =
    include_str!("../fixtures/claude-composer/claude-once-fixed-resend-2.1.330.esc");
const CLAUDE_TOO_LARGE: &str =
    include_str!("../fixtures/claude-composer/claude-rewind-hint-2.1.330.esc");

const OVERLAY: &str = include_str!("../../contrib/aeorchestrator/orchestrator.config");

/// Makes the raw JSON value of [`PROOF`] out of the latest delivery.
type RawProof = fn(i64) -> String;

struct Fixture {
    rig: Rig,
    watcher: String,
    uuid: String,
}

impl Fixture {
    /// A running orchestrator whose codex seat stands idle, sweep 300 s, so the
    /// acknowledgement window is 660 s.
    fn new(tag: &str) -> Self {
        let rig = Rig::new(tag);
        turn_fixture(&rig);
        let script = rig.root.join("faketui.pl");
        let source = fs::read_to_string(&script).expect("the measured fake terminal");
        assert_eq!(source.matches(DRAWN).count(), 1, "SETUP: one drawn row");
        fs::write(&script, source.replace(DRAWN, REDRAWN)).expect("rows under the test's control");
        let command = format!(
            "exec perl {} {} {} 600 codex 0 '' {}",
            script.display(),
            rig.root.join("received").display(),
            rig.root.join("enters").display(),
            rig.root.join("control").display(),
        );
        rig.tmux(&["respawn-pane", "-k", "-t", &rig.tool.pane, &command]);
        rig.wait(&rig.tool.pane, "SETUP: the idle codex frame", |screen| {
            screen.contains(IDLE) && classify(screen, ToolKind::Codex) == HarnessState::Idle
        });

        let config = rig.root.join("config");
        fs::write(
            &config,
            "[profiles]\nfixture = \"codex\"\n[workspace]\nquota = off\nauto_upgrade = off\n",
        )
        .expect("isolated config");
        let overlay = rig.root.join("orchestrator.config");
        fs::write(&overlay, OVERLAY).expect("the current orchestrator overlay");
        let meta = rig.tool.dir.join("meta");
        let current = fs::read_to_string(&meta).expect("fixture meta");
        let uuid = current
            .lines()
            .find_map(|line| line.strip_prefix("session_id="))
            .expect("session_id in meta")
            .to_owned();
        let solo = current
            .lines()
            .filter(|line| !line.contains(".worker.0="))
            .collect::<Vec<_>>()
            .join("\n")
            .replace("layout=lead-pair", "layout=vertical");
        let work = rig.root.canonicalize().expect("canonical scratch root");
        fs::write(
            &meta,
            format!(
                "{solo}\nmeta_agent=true\nmain_pane={}\nlocal_config={}\nconfig={}\n\
                 profile.main=fixture\nwork_dir={}\ncharter.main=999\ncharter_launch.main=tok-rig\nsweep_sec=300\n",
                rig.tool.pane,
                overlay.display(),
                config.display(),
                work.display(),
            ),
        )
        .expect("orchestrator meta");
        fs::write(
            rig.tool.dir.join(".launch-attempt"),
            (now() - 3_600).to_string(),
        )
        .expect("an old launch");
        set_env(&rig, &rig.home);
        let watcher = rig
            .tmux(&[
                "new-window",
                "-d",
                "-t",
                &rig.home,
                "-P",
                "-F",
                "#{pane_id}",
                "sleep",
                "600",
            ])
            .trim()
            .to_owned();
        rig.tmux(&["set-option", "-p", "-t", &watcher, "@ae_agent", "_watchdog"]);
        let send = rig.tool.dir.join("send");
        if !send.exists() {
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), send).expect("the send helper");
        }
        Self { rig, watcher, uuid }
    }

    fn pane(&self) -> &str {
        &self.rig.tool.pane
    }

    /// Draw `rows` above the empty box of the codex seat.
    fn show(&self, rows: &str, state: HarnessState) {
        fs::write(self.rig.root.join("control.rows"), format!("{rows}\n")).expect("rows");
        self.rig.key(self.pane(), "C-u");
        let last = rows.lines().last().expect("a row");
        self.rig
            .wait(self.pane(), "SETUP: the drawn rows", |screen| {
                screen.contains(last) && classify(screen, ToolKind::Codex) == state
            });
    }

    fn idle(&self) {
        self.show(IDLE, HarnessState::Idle);
    }

    fn busy(&self) {
        self.show(BUSY, HarnessState::Busy);
    }

    /// Make the seat a Claude seat that shows `frame` and reads no input.
    fn claude(&self, frame: &str, marker: &str, state: HarnessState) {
        let meta = self.rig.tool.dir.join("meta");
        let text = fs::read_to_string(&meta).expect("fixture meta");
        fs::write(
            &meta,
            text.replace("agent_bin.main=codex", "agent_bin.main=claude"),
        )
        .expect("a Claude seat");
        let shown = self.rig.root.join("claude-frame");
        fs::write(&shown, frame.trim_end()).expect("the frame");
        let command = format!("cat {}; exec sleep 600", shown.display());
        self.rig
            .tmux(&["respawn-pane", "-k", "-t", self.pane(), &command]);
        self.rig
            .wait(self.pane(), "SETUP: the Claude frame", |screen| {
                screen.contains(marker) && classify(screen, ToolKind::Claude) == state
            });
    }

    /// The checkpoint of a batch: the oldest overview landed 700 s ago, the latest
    /// 200 s ago. `proof` makes the raw JSON value of [`PROOF`] out of the latest
    /// delivery; `None` leaves the field out. Returns the latest delivery.
    fn checkpoint(&self, proof: Option<&dyn Fn(i64) -> String>) -> i64 {
        let latest = now() - 200;
        let field = proof.map_or_else(String::new, |raw| format!(r#""{PROOF}":{},"#, raw(latest)));
        fs::write(
            self.rig.tool.dir.join(STATE_NAME),
            format!(
                r#"{{"attention":{{}},"last_sweep_at":{latest},"monitor_initialized":false,"quiet":{{}},"quiet_sweeps":0,"{OLDEST}":{},"{LATEST}":{latest},{field}"overview_hash":"{SEED_HASH}","schema_version":1,"sessions":{{}}}}"#,
                latest - 500
            ),
        )
        .expect("seed the checkpoint");
        latest
    }

    /// The watchdog's row of a paste that carried the seeded overview. `extra`
    /// holds what the helper adds when it could not verify the submit.
    fn overview_row(&self, at: i64, action: &str, summary: &str, extra: &str) {
        self.journal(
            at,
            "watchdog",
            action,
            &format!(
                r#","target":"lead","target_slot":"main","target_session":"{}","ref":"tok-seed","summary":"{summary}","overview":"{SEED_HASH}:ov-{at}"{extra}"#,
                self.rig.home
            ),
        );
    }

    /// [`Fixture::checkpoint`] with the verified row of its latest delivery.
    fn deliveries(&self, proof: Option<&dyn Fn(i64) -> String>) -> i64 {
        let latest = self.checkpoint(proof);
        self.overview_row(latest, "sweep-nudge", SENT, "");
        latest
    }

    /// The overview sends whose submit the helper verified.
    fn verified(&self) -> usize {
        self.events()
            .iter()
            .filter(|row| row.action == "sweep-nudge" && row.unverifiable.is_none())
            .filter(|row| row.summary.as_deref() == Some(SENT))
            .count()
    }

    fn journal(&self, at: i64, actor: &str, action: &str, extra: &str) {
        let line = format!(
            r#"{{"ts":"{}","actor":"{actor}","action":"{action}"{extra}}}"#,
            Timestamp::from_epoch(at)
        );
        assert!(Event::parse_line(&line).is_ok(), "SETUP: a row: {line}");
        let mut journal = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.rig.tool.dir.join("events.jsonl"))
            .expect("the orchestrator's journal");
        writeln!(journal, "{line}").expect("append");
    }

    /// A row the seat itself writes now.
    fn own(&self, action: &str, extra: &str) {
        let who = format!(
            r#","actor_slot":"main","actor_session":"{}","actor_session_id":"{}","actor_launch_id":"tok-rig"{extra}"#,
            self.rig.home, self.uuid
        );
        self.journal(now(), "lead", action, &who);
    }

    fn declare(&self, state: &str) {
        self.own(
            "state",
            &format!(r#","ref":"{state}","summary":"D1 one | two""#),
        );
    }

    /// Start a watchdog. Its startup cycle has completed on return.
    fn start(&self, channel: &str) -> (OwnedChild, Stepper) {
        let rig = &self.rig;
        let child = ae()
            .arg(ae::cli::WATCHDOG_RUN)
            .arg(&rig.tool.dir)
            .args([
                "--interval",
                "1",
                "--step-channel",
                channel,
                "--idle-nudge-secs",
                "0",
                "--tg-supervise-secs",
                "0",
            ])
            .env("HOME", &rig.root)
            .env("AE_HOME", &rig.root)
            .env("CONFIG_FILE", rig.root.join("config"))
            .env("TMUX_TMPDIR", &rig.root)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &rig.socket)
            .env("TMUX", format!("{},0,0", rig.socket.display()))
            .env("TMUX_PANE", &self.watcher)
            .env_remove("AE_SENDER_OVERRIDE")
            .env_remove("AE_WATCHDOG_SWEEP_SEC")
            .stdout(Stdio::null())
            .stderr(fs::File::create(rig.root.join(format!("{channel}.err"))).expect("stderr"))
            .spawn()
            .expect("start the watchdog");
        let mut steps = Stepper::new(&rig.socket, channel);
        steps.ready();
        (child, steps)
    }

    fn events(&self) -> Vec<Event> {
        fs::read_to_string(self.rig.tool.dir.join("events.jsonl"))
            .expect("the orchestrator's journal")
            .lines()
            .filter_map(|line| Event::parse_line(line).ok())
            .collect()
    }

    /// The summaries of the watchdog's `action` rows that start with `head`.
    fn said(&self, action: &str, head: &str) -> Vec<String> {
        self.events()
            .into_iter()
            .filter(|row| row.actor == "watchdog" && row.action == action)
            .filter_map(|row| row.summary)
            .filter(|text| text.starts_with(head))
            .collect()
    }

    fn wedges(&self) -> Vec<String> {
        self.said("alert", WEDGE)
    }

    fn clears(&self) -> Vec<String> {
        self.said("alert-cleared", "meta-agent")
    }

    fn stamp(&self, key: &str) -> Option<i64> {
        let raw = fs::read_to_string(self.rig.tool.dir.join(STATE_NAME)).expect("a checkpoint");
        match json::parse(&raw).expect("checkpoint JSON").get(key) {
            Some(&Value::Num(at)) => Some(at),
            _ => None,
        }
    }

    /// Whether the stored proof covers the latest delivery.
    fn proven(&self) -> bool {
        let latest = self.stamp(LATEST).expect("a delivery");
        self.stamp(PROOF)
            .is_some_and(|at| at > latest && at <= now())
    }

    /// Move every overview stamp `secs` into the past, as if the time had passed.
    fn age(&self, secs: i64) {
        let path = self.rig.tool.dir.join(STATE_NAME);
        let raw = fs::read_to_string(&path).expect("a checkpoint");
        let Value::Obj(mut fields) = json::parse(&raw).expect("checkpoint JSON") else {
            panic!("a checkpoint object: {raw}");
        };
        for (key, value) in &mut fields {
            if let Value::Num(at) = value
                && key.starts_with("overview_")
            {
                *at -= secs;
            }
        }
        fs::write(path, Value::Obj(fields).render()).expect("the aged checkpoint");
    }
}

fn now() -> i64 {
    Timestamp::now().epoch()
}

/// Let the clock leave the second of a delivery, so that the next cycle is later
/// than it by any reading of the clock.
fn next_second() {
    std::thread::sleep(Duration::from_millis(1_200));
}

fn set_env(rig: &Rig, session: &str) {
    for (key, value) in [
        ("AE_SESSION", session),
        ("AE_HOME", rig.root.to_str().expect("UTF-8 scratch path")),
    ] {
        rig.tmux(&["set-environment", "-t", session, key, value]);
    }
}

// ---- the measured case ----

/// The night of the report: overviews land, each turn ends, the seat waits for
/// its owner and never says `done`.
#[test]
fn a_seat_that_waits_for_its_owner_and_stands_idle_is_not_stuck() {
    let fx = Fixture::new("sa-owner");
    let latest = fx.deliveries(None);
    fx.declare("waiting-user");
    let (_child, mut steps) = fx.start("sa-owner-a");
    steps.steps(2);
    assert_eq!(fx.wedges(), Vec::<String>::new(), "no alert");
    let proof = fx.stamp(PROOF).expect("the proof is stored");
    assert!(proof > latest && proof <= now(), "{proof} after {latest}");
}

/// Quiet hours: the seat writes nothing at all after the overview.
#[test]
fn an_idle_seat_without_any_event_is_not_stuck() {
    let fx = Fixture::new("sa-quiet");
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-quiet-a");
    steps.step();
    assert_eq!(fx.wedges(), Vec::<String>::new());
    assert!(fx.proven());
}

#[test]
fn an_idle_claude_seat_is_not_stuck() {
    let fx = Fixture::new("sa-claude");
    fx.claude(CLAUDE_IDLE, "Churned for 6s", HarnessState::Idle);
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-claude-a");
    steps.step();
    assert_eq!(fx.wedges(), Vec::<String>::new());
    assert!(fx.proven());
}

/// The checkpoint keeps the old delivery after an acknowledgement. The proof must
/// last as long: through the next owner turn and through a watchdog restart.
#[test]
fn the_proof_outlasts_a_later_turn_and_a_watchdog_restart() {
    let fx = Fixture::new("sa-keeps");
    fx.deliveries(None);
    let (child, mut steps) = fx.start("sa-keeps-a");
    fx.busy();
    steps.steps(2);
    assert_eq!(fx.wedges(), Vec::<String>::new(), "a later turn");
    drop(child);
    drop(steps);
    let (_child, mut steps) = fx.start("sa-keeps-b");
    steps.step();
    assert_eq!(fx.wedges(), Vec::<String>::new(), "a restart while busy");
    assert_eq!(fx.clears(), Vec::<String>::new(), "nothing was raised");
}

// ---- the alert that stays ----

/// A turn that hangs after the overview is found in the present window, once.
#[test]
fn a_turn_that_never_ends_is_still_reported_once() {
    let fx = Fixture::new("sa-hang");
    fx.busy();
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-hang-a");
    steps.steps(3);
    let wedges = fx.wedges();
    assert_eq!(wedges.len(), 1, "{wedges:?}");
    assert!(wedges[0].contains("(may be stuck)"), "{wedges:?}");
    assert!(!fx.proven());
}

/// No event is a sign, whoever wrote it, and the declared state is none either.
#[test]
fn no_event_but_done_is_a_sign() {
    let fx = Fixture::new("sa-events");
    fx.busy();
    fx.deliveries(None);
    let to = format!(
        r#","target":"lead","target_slot":"main","target_session":"{}""#,
        fx.rig.home
    );
    let peer = r#","actor_slot":"main","actor_session":"elsewhere""#;
    for (actor, action, extra) in [
        (
            "console:local",
            "ask",
            format!(r#"{to},"ref":"ae-1","summary":"status?""#),
        ),
        ("ae:relay", "chat", r#","summary":"routed""#.to_owned()),
        (
            "watchdog",
            "orchestrator-question",
            format!(r#"{to},"ref":"q-1""#),
        ),
        ("lead", "send", format!(r#"{peer}{to},"summary":"news""#)),
        (
            "lead",
            "state",
            format!(r#"{peer},"ref":"done","summary":"theirs""#),
        ),
    ] {
        fx.journal(now(), actor, action, &extra);
    }
    fx.own("chat", r#","summary":"still here""#);
    fx.declare("waiting-user");
    let (_child, mut steps) = fx.start("sa-events-a");
    steps.step();
    assert_eq!(fx.wedges().len(), 1, "{:?}", fx.wedges());
    assert_eq!(fx.clears(), Vec::<String>::new());
    assert!(!fx.proven());
}

#[test]
fn a_draft_in_the_box_is_no_sign() {
    let fx = Fixture::new("sa-draft");
    fx.rig.raw(fx.pane(), "my own words");
    let screen = fx.rig.wait(fx.pane(), "SETUP: the draft", |screen| {
        screen.contains("my own words")
    });
    assert_ne!(
        classify(&screen, ToolKind::Codex),
        HarnessState::Idle,
        "SETUP"
    );
    fx.deliveries(None);
    let (_child, _steps) = fx.start("sa-draft-a");
    assert_eq!(fx.wedges().len(), 1, "{:?}", fx.wedges());
    assert!(!fx.proven());
}

/// `apistall` watches only errors that a repeat cures. For every other error row
/// this alert is the only report, so the Idle frame under it is no sign.
#[test]
fn an_idle_codex_frame_under_an_unwatched_error_is_no_sign() {
    const ERROR: &str = "■ unexpected status 400 Bad Request: probe invalid_request";
    let fx = Fixture::new("sa-error");
    fx.show(ERROR, HarnessState::Idle);
    let screen = fx.rig.screen(fx.pane());
    assert_eq!(
        ae::watchdog::api_failure(&screen, "codex"),
        None,
        "SETUP: unwatched"
    );
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-error-a");
    steps.step();
    assert_eq!(fx.wedges().len(), 1, "{:?}", fx.wedges());
    assert!(!fx.proven());
}

/// A turn error of codex on a pane 44 columns wide. Composed, because no captured
/// frame ends on a wrapped error that ae does not watch: the shape is the
/// measured usage-limit cell of codex 0.156.1 (`CODEX_BANNER` in the unit tests
/// of `src/l2_model/watchdog.rs`), whose hard-wrapped rows start at column 0. The
/// words are synthetic.
const WRAPPED_ERROR: &str = "\
■ unexpected status 400 Bad Request: probe\n\
invalid_request: the value of one field is\n\
not supported by this model, request id:\n\
req_synthetic";

/// The same unwatched error, wrapped by a narrow window, is no sign either.
#[test]
fn a_wrapped_unwatched_codex_error_is_no_sign() {
    let fx = Fixture::new("sa-wrap");
    fx.show(WRAPPED_ERROR, HarnessState::Idle);
    let screen = fx.rig.screen(fx.pane());
    assert!(screen.contains(WRAPPED_ERROR), "SETUP: column 0: {screen}");
    assert_eq!(
        ae::watchdog::api_failure(&screen, "codex"),
        None,
        "SETUP: unwatched"
    );
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-wrap-a");
    steps.step();
    assert_eq!(fx.wedges().len(), 1, "{:?}", fx.wedges());
    assert!(!fx.proven());
}

/// The control beside it, composed at the same 44 columns: a good answer whose
/// rows also wrap to column 0 stands below the older wrapped error.
#[test]
fn a_wrapped_good_answer_below_an_older_codex_error_is_a_sign() {
    const ANSWER: &str = "\
• I read the overview. One session waits for\n\
a decision of its owner, and nothing else\n\
needs work now.";
    let fx = Fixture::new("sa-wrapok");
    let rows = format!("{WRAPPED_ERROR}\n\n› go on, please\n\n{ANSWER}");
    fx.show(&rows, HarnessState::Idle);
    let screen = fx.rig.screen(fx.pane());
    assert!(screen.contains(&rows), "SETUP: column 0: {screen}");
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-wrapok-a");
    steps.step();
    assert_eq!(fx.wedges(), Vec::<String>::new());
    assert!(fx.proven());
}

/// The two measured Claude frames read no Idle at all. The composed one puts the
/// finished row, which reads Idle, under an error row.
#[test]
fn a_claude_frame_that_ends_on_an_unwatched_error_is_no_sign() {
    const ERROR: &str = "⏺ API Error: 500 probe api_error";
    let composed = CLAUDE_IDLE.replace("⏺ [00:39] ok", ERROR);
    assert_ne!(composed, CLAUDE_IDLE, "SETUP: the answer became an error");
    for (tag, frame, marker, state) in [
        (
            "sa-login",
            CLAUDE_LOGIN,
            "Once fixed, resend",
            HarnessState::Unknown,
        ),
        (
            "sa-large",
            CLAUDE_TOO_LARGE,
            "Run /rewind",
            HarnessState::Unknown,
        ),
        (
            "sa-five",
            composed.as_str(),
            "API Error: 500",
            HarnessState::Idle,
        ),
    ] {
        let fx = Fixture::new(tag);
        fx.claude(frame, marker, state);
        assert_eq!(
            ae::watchdog::api_failure(&fx.rig.screen(fx.pane()), "claude"),
            None,
            "SETUP: unwatched: {tag}"
        );
        fx.deliveries(None);
        let (_child, mut steps) = fx.start(&format!("{tag}-a"));
        steps.step();
        assert_eq!(fx.wedges().len(), 1, "{tag}: {:?}", fx.wedges());
        assert!(!fx.proven(), "{tag}");
    }
}

/// Only the turn that ended last counts. An older error still on the screen above
/// a good answer does not hide it.
#[test]
fn an_older_error_above_a_good_answer_hides_no_sign() {
    let fx = Fixture::new("sa-old");
    let rows = format!("■ unexpected status 400 Bad Request: probe invalid_request\n\n{IDLE}");
    fx.show(&rows, HarnessState::Idle);
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-old-a");
    steps.step();
    assert_eq!(fx.wedges(), Vec::<String>::new());
    assert!(fx.proven());

    // An error that `apistall` watches, on the screen but over: the seat went on.
    let fx = Fixture::new("sa-oldw");
    let rows = format!("■ rate limit exceeded: try again later\n\n› go on, please\n\n{IDLE}");
    fx.show(&rows, HarnessState::Idle);
    let screen = fx.rig.screen(fx.pane());
    assert!(
        ae::watchdog::shows_throttle(&screen, "codex"),
        "SETUP: a watched phrase: {screen}"
    );
    assert_eq!(
        ae::watchdog::api_failure(&screen, "codex"),
        None,
        "SETUP: the last turn did not fail"
    );
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-oldw-a");
    steps.step();
    assert_eq!(fx.wedges(), Vec::<String>::new());
    assert!(fx.proven());

    let fx = Fixture::new("sa-oldc");
    let rows = "❯ An earlier message\n⏺ API Error: 500 probe api_error\n\n";
    let frame = format!("{rows}{CLAUDE_IDLE}");
    fx.claude(&frame, "API Error: 500", HarnessState::Idle);
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-oldc-a");
    steps.step();
    assert_eq!(fx.wedges(), Vec::<String>::new());
    assert!(fx.proven());
}

/// A limit is reported by its own row and returns before the sweep branch.
#[test]
fn a_limit_reports_itself_and_is_no_sign() {
    let fx = Fixture::new("sa-limit");
    fx.show(
        "■ You’ve hit your usage limit. Try again later.",
        HarnessState::Idle,
    );
    fx.deliveries(None);
    let (_child, _steps) = fx.start("sa-limit-a");
    assert_eq!(fx.said("limit", "").len(), 1, "{:?}", fx.events());
    assert_eq!(fx.wedges(), Vec::<String>::new());
    assert!(!fx.proven());
}

// ---- the clear ----

#[test]
fn a_turn_that_ends_clears_the_alert_once_in_its_own_words() {
    let fx = Fixture::new("sa-clear");
    fx.busy();
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-clear-a");
    assert_eq!(fx.wedges().len(), 1, "SETUP: raised");
    fx.idle();
    steps.steps(2);
    assert_eq!(fx.clears(), [CLEAR_TURN]);
    fx.busy();
    steps.steps(2);
    assert_eq!(fx.clears(), [CLEAR_TURN], "cleared once");
    assert_eq!(fx.wedges().len(), 1, "raised once");
}

/// A restarted watchdog lost its latch. The clear still names what it read.
#[test]
fn a_restarted_watchdog_clears_the_standing_alert_once_in_the_same_words() {
    let fx = Fixture::new("sa-latch");
    fx.busy();
    fx.deliveries(None);
    let (child, steps) = fx.start("sa-latch-a");
    assert_eq!(fx.wedges().len(), 1, "SETUP: raised");
    drop(child);
    drop(steps);
    fx.idle();
    let (_child, mut steps) = fx.start("sa-latch-b");
    steps.steps(2);
    assert_eq!(fx.clears(), [CLEAR_TURN]);
    assert_eq!(fx.wedges().len(), 1);
}

#[test]
fn done_still_acknowledges_a_busy_seat_in_its_own_words() {
    let fx = Fixture::new("sa-done");
    fx.busy();
    fx.deliveries(None);
    let (_child, mut steps) = fx.start("sa-done-a");
    assert_eq!(fx.wedges().len(), 1, "SETUP: raised");
    fx.declare("done");
    steps.steps(2);
    assert_eq!(fx.clears(), [CLEAR_DONE]);
    assert_eq!(fx.wedges().len(), 1);
}

// ---- the stored proof ----

#[test]
fn a_stored_proof_after_the_latest_delivery_holds_for_a_busy_seat() {
    let fx = Fixture::new("sa-valid");
    fx.busy();
    fx.deliveries(Some(&|latest| (latest + 100).to_string()));
    let (_child, mut steps) = fx.start("sa-valid-a");
    steps.step();
    assert_eq!(fx.wedges(), Vec::<String>::new());
}

#[test]
fn a_damaged_future_or_older_proof_proves_nothing() {
    let fx = Fixture::new("sa-damage");
    fx.busy();
    let cases: [(&str, RawProof); 9] = [
        ("a string", |_| "\"soon\"".to_owned()),
        ("a flag", |_| "true".to_owned()),
        ("null", |_| "null".to_owned()),
        ("a list", |latest| format!("[{}]", latest + 100)),
        ("negative", |_| "-5".to_owned()),
        ("a fraction", |latest| format!("{}.5", latest + 100)),
        ("the future", |latest| (latest + 3_800).to_string()),
        ("before the latest delivery", |latest| {
            (latest - 100).to_string()
        }),
        ("the second of the latest delivery", |latest| {
            latest.to_string()
        }),
    ];
    for (nth, (why, raw)) in cases.iter().enumerate() {
        fx.deliveries(Some(raw));
        let (child, steps) = fx.start(&format!("sa-damage-{nth}"));
        assert_eq!(fx.wedges().len(), nth + 1, "{why}: {:?}", fx.wedges());
        drop(child);
        drop(steps);
    }
}

/// `_monitor` and an older reader share the document. The schema stays 1, the
/// other fields read as before, and a rewrite by this ae keeps the proof.
#[test]
fn the_checkpoint_keeps_its_schema_and_every_rewrite_keeps_the_proof() {
    let text = format!(
        r#"{{"attention":{{}},"last_sweep_at":9,"monitor_initialized":false,"{OLDEST}":5,"{LATEST}":7,"overview_hash":"{SEED_HASH}","{PROOF}":8,"quiet":{{}},"quiet_sweeps":0,"schema_version":1,"sessions":{{}}}}"#
    );
    let state = State::parse(&text).expect("the known schema");
    assert_eq!(state.overview_delivered_at, Some(5));
    assert_eq!(state.overview_last_delivered_at, Some(7));
    let kept = json::parse(&state.render()).expect("rendered JSON");
    assert_eq!(kept.get("schema_version"), Some(&Value::Num(1)));
    assert_eq!(kept.get(PROOF), Some(&Value::Num(8)));
}

// ---- real deliveries ----

/// The cycle that delivers proves nothing, neither with the Idle frame it read
/// before the paste nor with the box the tool draws right after the Enter. The
/// next cycle proves it, and the next batch then starts a window of its own.
#[test]
fn only_a_later_cycle_proves_a_delivery_and_each_batch_has_its_own_window() {
    let fx = Fixture::new("sa-later");
    let world = ManuallyDrop::new(World {
        root: fx.rig.root.clone(),
        sock: fx.rig.socket.clone(),
    });
    let peer = world.session("sa-peer", "worker", "mode=local\nlayout=vertical\n");
    set_env(&fx.rig, "sa-peer");
    let declare = |state: &str| {
        fs::write(
            peer.dir.join("events.jsonl"),
            format!(
                "{{\"ts\":\"{}\",\"actor\":\"worker\",\"actor_slot\":\"main\",\"actor_session\":\"sa-peer\",\"action\":\"state\",\"ref\":\"{state}\",\"summary\":\"one | two\"}}\n",
                Timestamp::from_epoch(now() - 5)
            ),
        )
        .expect("the peer's journal");
    };
    declare("working");
    let (_child, mut steps) = fx.start("sa-later-a");
    assert_eq!(fx.verified(), 1, "SETUP: verified: {:?}", fx.events());
    let first = fx.stamp(LATEST).expect("the first delivery");
    assert!(!fx.proven(), "not in the cycle that delivered");

    next_second();
    steps.step();
    assert!(fx.proven(), "the next cycle reads the ended turn");

    // A changed NEEDS YOU set does not wait for the spacing.
    declare("waiting-user");
    next_second();
    steps
        .step_until(|| fx.verified() == 2)
        .expect("SETUP: the second overview");
    let second = fx.stamp(LATEST).expect("the second delivery");
    assert!(second > first, "SETUP: {second} after {first}");
    assert!(!fx.proven(), "the frame before the paste is no sign");
    assert_eq!(
        fx.stamp(OLDEST),
        Some(second),
        "the proven delivery no longer holds the window"
    );
}

/// The send helper exits 0 for a submit it could not verify, so the overview is
/// booked. A box somebody empties afterwards is then no ended turn.
#[test]
fn an_unverified_submit_is_never_proven_by_an_idle_frame() {
    let fx = Fixture::new("sa-unsure");
    let swallow = fx.rig.root.join("control.swallow");
    fs::write(&swallow, []).expect("the terminal ignores Enter");
    let (child, mut steps) = fx.start("sa-unsure-a");
    let sent = fx.said("sweep-nudge", "");
    assert!(
        sent.len() == 1 && sent[0].starts_with("[unconfirmed]"),
        "SETUP: {sent:?}"
    );
    assert!(
        fx.stamp(LATEST).is_some(),
        "SETUP: booked although unverified"
    );
    fs::remove_file(&swallow).expect("the terminal reads Enter again");
    fx.idle();
    next_second();
    steps.steps(2);
    assert!(!fx.proven(), "an emptied box is no turn");
    drop(child);
    drop(steps);

    fx.age(700);
    let (_child, _steps) = fx.start("sa-unsure-b");
    assert_eq!(fx.wedges().len(), 1, "{:?}", fx.wedges());
    assert!(!fx.proven());
}

/// Three more bookings without a verified submit, each under an Idle frame: a
/// submit the helper could not read (exit 0, plain summary, `unverifiable`), an
/// unconfirmed reseat continuation that carried the latest overview after an
/// older verified one, and a delivery the journal does not know.
#[test]
fn an_idle_frame_proves_only_the_verified_submit_of_the_latest_delivery() {
    let unread: fn(&Fixture, i64) = |fx, latest| {
        let why = r#","unverifiable":"unreadable-capture""#;
        fx.overview_row(latest, "sweep-nudge", SENT, why);
    };
    let joined: fn(&Fixture, i64) = |fx, latest| {
        fx.overview_row(latest - 500, "sweep-nudge", SENT, "");
        fx.overview_row(latest, "auto-reseat-notice", "[unconfirmed] moved", "");
    };
    let unknown: fn(&Fixture, i64) = |_, _| {};
    for (tag, rows) in [
        ("sa-unread", unread),
        ("sa-joined", joined),
        ("sa-unknown", unknown),
    ] {
        let fx = Fixture::new(tag);
        rows(&fx, fx.checkpoint(None));
        let (_child, mut steps) = fx.start(&format!("{tag}-a"));
        steps.step();
        assert_eq!(fx.wedges().len(), 1, "{tag}: {:?}", fx.wedges());
        assert!(!fx.proven(), "{tag}");
    }
}
