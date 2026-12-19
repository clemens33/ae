//! Frozen stalebrief acceptance: stale topic detection in the maintenance turn
//! (roadmap item 4, brief-stalebrief.md, lead rulings ae-20261219T142712Z-87ecfe7c).
//!
//! Black-box via private tmux, real `ae _watchdog-run`, real `send` and real
//! `memo.tsv` / `desk-record` / `events.jsonl` files.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private tmux fixtures, journals, memos and boards"
)]

use super::app_writer_spec::Rig;
use super::cli::{OwnedChild, ae, byte_tree};
use super::o2guard_p2_spec::{Seat, World, uuid_of};
use super::support::{PANE_WAIT, pane_command};
use super::watchdog_step::Stepper;
use ae::json::{self, Value};
use ae::time::Timestamp;
use ae::watchdog::OVERVIEW_TRAILER;
use std::fs;
use std::io::Write as _;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Instant;

const PEER: &str = "stale-peer";
const CURRENT_OVERLAY: &str = include_str!("../../contrib/aeorchestrator/orchestrator.config");
const HOUR: i64 = 3_600;

struct Fixture {
    rig: Rig,
    leaf: Seat,
    now: i64,
    watcher: String,
    uuid: String,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let rig = Rig::new(tag);
        super::orchrename_charter_spec::turn_fixture(&rig);
        let global = rig.root.join("config");
        let overlay = rig.root.join("current-orchestrator.config");
        fs::write(&global, "[workspace]\nquota = off\nauto_upgrade = off\n")
            .expect("isolate external tools");
        fs::write(&overlay, CURRENT_OVERLAY).expect("current orchestrator overlay");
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
        fs::write(
            meta,
            format!(
                "{solo}\nmeta_agent=true\nmain_pane={}\nlocal_config={}\nconfig={}\n\
                 charter.main=999\ncharter_launch.main=tok-rig\nsweep_sec=900\n",
                rig.tool.pane,
                overlay.display(),
                global.display()
            ),
        )
        .expect("running current charter");
        let leaf = Self::add_peer(&rig, PEER);
        let now = Timestamp::now().epoch();
        for dir in [&leaf.dir, &rig.tool.dir] {
            fs::write(dir.join(".launch-attempt"), (now - 1_800).to_string())
                .expect("launch predates scripted events");
        }
        Self::set_env(&rig, &rig.home);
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
                "120",
            ])
            .trim()
            .to_owned();
        rig.tmux(&["set-option", "-p", "-t", &watcher, "@ae_agent", "_watchdog"]);
        let send = rig.tool.dir.join("send");
        if !send.exists() {
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), send)
                .expect("real private session send helper");
        }
        Self {
            rig,
            leaf,
            now,
            watcher,
            uuid,
        }
    }

    fn add_peer(rig: &Rig, name: &str) -> Seat {
        let world = ManuallyDrop::new(World {
            root: rig.root.clone(),
            sock: rig.socket.clone(),
        });
        let seat = world.session(name, "worker", "mode=local\nlayout=vertical\n");
        Self::set_env(rig, name);
        seat
    }

    fn set_env(rig: &Rig, session: &str) {
        for (key, val) in [
            ("AE_SESSION", session),
            ("AE_HOME", rig.root.to_str().expect("UTF-8 scratch path")),
        ] {
            rig.tmux(&["set-environment", "-t", session, key, val]);
        }
    }

    fn add_worker(&self, agent: &str) -> String {
        let world = ManuallyDrop::new(World {
            root: self.rig.root.clone(),
            sock: self.rig.socket.clone(),
        });
        let receipt = self.rig.tool.dir.join(format!("worker-{agent}.receipt"));
        fs::write(&receipt, "").expect("empty worker receipt");
        let shell = format!(
            "printf '> '; stty raw -echo; exec cat -u > {}",
            receipt.display()
        );
        let pane = self
            .rig
            .tmux(&[
                "new-window",
                "-d",
                "-t",
                &self.rig.home,
                "-P",
                "-F",
                "#{pane_id}",
                &shell,
            ])
            .trim()
            .to_owned();
        pane_command(
            |args| world.tmux_args(args),
            &pane,
            Instant::now() + PANE_WAIT,
            |command| command == "cat",
        );
        world.stamp(&pane, "worker.0", agent);
        let meta = self.rig.tool.dir.join("meta");
        let updated = fs::read_to_string(&meta)
            .expect("meta")
            .replace("layout=vertical", "layout=lead-pair");
        fs::write(
            &meta,
            format!(
                "{updated}seat.worker.0={agent}\nagent_bin.worker.0=gemini\n\
                 launch_id.worker.0=tok-peer\n"
            ),
        )
        .expect("append worker seat");
        pane
    }

    fn rename_main_agent(&self, agent: &str) {
        let meta = self.rig.tool.dir.join("meta");
        let updated = fs::read_to_string(&meta)
            .expect("meta")
            .replace("seat.main=lead", &format!("seat.main={agent}"));
        fs::write(&meta, updated).expect("rename main seat");
        self.rig.tmux(&[
            "set-option",
            "-p",
            "-t",
            &self.rig.tool.pane,
            "@ae_agent",
            agent,
        ]);
    }

    fn clear_meta_agent(&self) {
        let meta = self.rig.tool.dir.join("meta");
        let updated = fs::read_to_string(&meta)
            .expect("meta")
            .lines()
            .filter(|line| *line != "meta_agent=true")
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&meta, format!("{updated}\n")).expect("ordinary session meta");
    }

    fn peer_state(&self, seat: &Seat, peer: &str, relative: i64, state: &str, summary: &str) {
        let ts = Timestamp::from_epoch(self.now + relative).to_string();
        let uuid = uuid_of(peer);
        let mut journal = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(seat.dir.join("events.jsonl"))
            .expect("peer journal");
        writeln!(
            journal,
            r#"{{"ts":"{ts}","actor":"worker","action":"state","actor_slot":"main","actor_session":"{peer}","actor_session_id":"{uuid}","actor_launch_id":"tok-{peer}","ref":"{state}","summary":"{summary}"}}"#
        )
        .expect("append peer event");
    }

    fn own_state(&self, relative: i64, slot: &str, agent: &str, launch: &str, state: &str) {
        let ts = Timestamp::from_epoch(self.now + relative).to_string();
        let mut journal = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.rig.tool.dir.join("events.jsonl"))
            .expect("own journal");
        writeln!(
            journal,
            r#"{{"ts":"{ts}","actor":"{agent}","action":"state","actor_slot":"{slot}","actor_session":"{}","actor_session_id":"{}","actor_launch_id":"{launch}","ref":"{state}","summary":"fixture state"}}"#,
            self.rig.home, self.uuid
        )
        .expect("append own event");
    }

    fn raw_memo_row(&self, stamp: &str, topic: &str, text: &str) {
        let mut memo = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.rig.tool.dir.join("memo.tsv"))
            .expect("own memo");
        writeln!(memo, "{stamp}\tlead\t{topic}\t{text}").expect("append memo row");
    }

    fn memo_row(&self, relative: i64, topic: &str, text: &str) {
        let ts = Timestamp::from_epoch(self.now + relative).to_string();
        self.raw_memo_row(&ts, topic, text);
    }

    fn topic_row(&self, relative: i64, slug: &str, text: &str) {
        self.memo_row(relative, &format!("topic-{slug}"), text);
    }

    fn board(&self, relative: i64, body: &str) {
        let stamp = Timestamp::from_epoch(self.now + relative).to_string();
        let text = format!("ae-desk 1\nupdated {stamp}\n{body}");
        fs::write(self.rig.tool.dir.join("desk-record"), text).expect("manual desk record");
    }

    fn start(&self, channel: &str) -> (OwnedChild, Stepper) {
        let rig = &self.rig;
        let mut runner = ae();
        runner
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
            .env_remove("AE_WATCHDOG_SWEEP_SEC");
        let watchdog = runner
            .stdout(Stdio::null())
            .stderr(
                fs::File::create(rig.root.join(format!("{channel}.err")))
                    .expect("watchdog diagnostics"),
            )
            .spawn()
            .expect("start watchdog");
        let mut stepper = Stepper::new(&rig.socket, channel);
        stepper.ready();
        (watchdog, stepper)
    }

    fn receipt(&self) -> String {
        fs::read_to_string(self.rig.root.join("received")).expect("submitted pane turns")
    }

    fn checkpoint(&self) -> Value {
        let raw = fs::read_to_string(self.rig.tool.dir.join(ae::monitor::STATE_NAME))
            .expect("watchdog checkpoint");
        json::parse(&raw).expect("checkpoint object")
    }

    fn age_overview_spacing(&self) {
        let Value::Obj(mut fields) = self.checkpoint() else {
            panic!("watchdog checkpoint should be an object");
        };
        let (_, last) = fields
            .iter_mut()
            .find(|(key, _)| key == "overview_last_delivered_at")
            .expect("overview_last_delivered_at recorded");
        *last = Value::Num(self.now - 1_000);
        fs::write(
            self.rig.tool.dir.join(ae::monitor::STATE_NAME),
            Value::Obj(fields).render(),
        )
        .expect("age overview spacing");
    }

    fn peer_memo_path(&self) -> PathBuf {
        self.leaf.dir.join("memo.tsv")
    }
}

fn body_before_trailer(turn: &str) -> &str {
    assert_eq!(
        turn.matches(OVERVIEW_TRAILER).count(),
        1,
        "expected one overview turn:\n{turn}"
    );
    turn.split(OVERVIEW_TRAILER)
        .next()
        .expect("trailer splits turn")
}

fn has_token(line: &str, token: &str) -> bool {
    line.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
        .any(|part| part == token)
}

fn topic_line<'a>(turn: &'a str, slug: &str, age: &str) -> &'a str {
    let body = body_before_trailer(turn);
    let matches: Vec<&str> = body.lines().filter(|line| has_token(line, slug)).collect();
    assert_eq!(
        matches.len(),
        1,
        "expected one stale-topic line for {slug} in:\n{turn}"
    );
    let line = matches[0];
    assert!(
        has_token(line, age),
        "expected age {age} for {slug} on line {line:?}"
    );
    line
}

fn unknown_lines(turn: &str) -> Vec<&str> {
    body_before_trailer(turn)
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("topics: unknown ("))
        .collect()
}

fn assert_one_unknown(turn: &str) -> &str {
    let lines = unknown_lines(turn);
    assert_eq!(
        lines.len(),
        1,
        "expected one 'topics: unknown (<reason>)' line in:\n{turn}"
    );
    let line = lines[0];
    assert!(line.ends_with(')'), "expected closing paren: {line:?}");
    let reason = line
        .strip_prefix("topics: unknown (")
        .and_then(|rest| rest.strip_suffix(')'))
        .expect("wrapped reason");
    assert!(!reason.trim().is_empty(), "empty reason in {line:?}");
    reason
}

fn rule_signature(line: &str, slug: &str, age: &str) -> String {
    let lower = line.trim().to_ascii_lowercase();
    let trimmed = lower
        .strip_prefix("stale topics:")
        .or_else(|| lower.strip_prefix("topics:"))
        .unwrap_or(&lower);
    let parts: Vec<&str> = trimmed
        .split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '>' | '<'))
        .filter(|part| !part.is_empty() && *part != "-" && *part != slug && *part != age)
        .collect();
    parts.join(" ")
}

#[test]
fn moving_over_six_hours_fires_and_uses_last_topic_update() {
    let fixture = Fixture::new("sb-age");
    fixture.own_state(-1_000, "main", "lead", "tok-rig", "working");
    fixture.memo_row(-48 * HOUR, "decision", "old non-topic memo");
    fixture.topic_row(-7 * HOUR - 60, "stale-old", "state: moving | title: Old");
    fixture.topic_row(-6 * HOUR - 120, "stale-edge", "state: moving | title: Edge");
    fixture.topic_row(-6 * HOUR, "exact-six", "state: moving | title: Exact 6h");
    fixture.topic_row(HOUR, "future-stamp", "state: moving | title: Future");
    fixture.topic_row(
        -6 * HOUR + 120,
        "fresh-edge",
        "state: moving | title: Fresh",
    );
    fixture.topic_row(-10 * HOUR, "bumped-move", "state: moving | title: Bumped");
    fixture.topic_row(-1_805, "bumped-move", "progress: 60%");
    fixture.raw_memo_row("not-a-timestamp", "topic-bad-stamp", "state: moving");
    fixture.peer_state(&fixture.leaf, PEER, -30, "blocked", "peer needs owner");

    let memo_before = fs::read(fixture.rig.tool.dir.join("memo.tsv")).expect("own memo");
    let peer_before = byte_tree(&fixture.leaf.dir);

    let (_watchdog, _steps) = fixture.start("sb-age");
    let turn = fixture.receipt();
    topic_line(&turn, "stale-old", "7h");
    topic_line(&turn, "stale-edge", "6h");
    let bad = body_before_trailer(&turn)
        .lines()
        .find(|line| has_token(line, "bad-stamp"))
        .expect("unparsable stamp counts as stale");
    assert!(bad.to_ascii_lowercase().contains("age unknown"), "{bad}");
    for hidden in [
        "exact-six",
        "future-stamp",
        "fresh-edge",
        "bumped-move",
        "decision",
    ] {
        assert!(!turn.contains(hidden), "unexpected {hidden} in:\n{turn}");
    }
    assert!(!turn.to_ascii_lowercase().contains("more"), "{turn}");
    assert_eq!(
        fs::read(fixture.rig.tool.dir.join("memo.tsv")).expect("own memo after"),
        memo_before
    );
    assert!(!fixture.rig.tool.dir.join("desk-record").exists());
    assert_eq!(byte_tree(&fixture.leaf.dir), peer_before);
}

#[test]
fn moving_all_done_judges_non_main_seats_only() {
    let fixture = Fixture::new("sb-done");
    fixture.own_state(-120, "main", "lead", "tok-rig", "done");
    fixture.topic_row(-605, "pair-active", "state: moving | title: Active pair");
    fixture.peer_state(&fixture.leaf, PEER, -120, "working", "peer working");

    let (watchdog, steps) = fixture.start("sb-done-solo");
    let solo = fixture.receipt();
    assert_eq!(solo.matches(OVERVIEW_TRAILER).count(), 1, "{solo}");
    assert!(!solo.contains("pair-active"), "{solo}");
    drop(watchdog);
    drop(steps);

    let _worker = fixture.add_worker("colead");
    fixture.age_overview_spacing();
    fixture.own_state(-120, "worker.0", "colead", "tok-peer", "working");
    fixture.peer_state(&fixture.leaf, PEER, -60, "blocked", "peer blocked");
    let (watchdog, steps) = fixture.start("sb-done-working");
    let working = fixture
        .receipt()
        .strip_prefix(&solo)
        .expect("append-only receipt")
        .to_owned();
    assert_eq!(working.matches(OVERVIEW_TRAILER).count(), 1, "{working}");
    assert!(!working.contains("pair-active"), "{working}");
    drop(watchdog);
    drop(steps);

    fixture.age_overview_spacing();
    fixture.own_state(-30, "worker.0", "colead", "tok-peer", "done");
    fixture.peer_state(&fixture.leaf, PEER, -10, "waiting-user", "peer needs input");
    let (_watchdog, _steps) = fixture.start("sb-done-all");
    let after_working = format!("{solo}{working}");
    let all_done = fixture
        .receipt()
        .strip_prefix(&after_working)
        .expect("append-only receipt")
        .to_owned();
    topic_line(&all_done, "pair-active", "10m");
}

#[test]
fn non_exact_seat_states_do_not_fire_all_done_rule() {
    let fixture = Fixture::new("sb-nonexact");
    let _worker = fixture.add_worker("colead");
    fixture.own_state(-120, "main", "lead", "tok-rig", "done");
    fixture.own_state(-120, "worker.0", "colead", "tok-peer", "done");
    let mut journal = fs::OpenOptions::new()
        .append(true)
        .open(fixture.rig.tool.dir.join("events.jsonl"))
        .expect("own journal");
    writeln!(journal, "{{").expect("torn trailing record");
    fixture.topic_row(-605, "pair-active", "state: moving");
    fixture.peer_state(&fixture.leaf, PEER, -30, "blocked", "peer blocked");

    let (_watchdog, _steps) = fixture.start("sb-nonexact");
    let turn = fixture.receipt();
    assert_eq!(turn.matches(OVERVIEW_TRAILER).count(), 1, "{turn}");
    assert!(!turn.contains("pair-active"), "{turn}");
}

#[test]
fn needs_without_decide_item_fires_and_non_decide_sections_do_not_satisfy() {
    let fixture = Fixture::new("sb-needs");
    fixture.rename_main_agent("orchestrator");
    fixture.own_state(-1_000, "main", "orchestrator", "tok-rig", "working");
    fixture.topic_row(-1_805, "covered-item", "state: needs | title: Covered");
    fixture.topic_row(-2_405, "missing-decide", "state: needs | title: Uncovered");
    fixture.topic_row(-3_005, "running-item", "state: needs | title: Running only");
    fixture.board(
        -300,
        "DECIDE\nD1\tApprove #covered-item?\nRUNNING\nR1\tTrack #running-item\n",
    );
    fixture.peer_state(&fixture.leaf, PEER, -30, "blocked", "peer blocked");

    let desk_before = fs::read(fixture.rig.tool.dir.join("desk-record")).expect("desk");
    let (_watchdog, _steps) = fixture.start("sb-needs");
    let turn = fixture.receipt();
    assert!(
        !body_before_trailer(&turn)
            .lines()
            .any(|line| has_token(line, "covered-item")),
        "covered-item must not appear:\n{turn}"
    );
    topic_line(&turn, "missing-decide", "40m");
    topic_line(&turn, "running-item", "50m");
    assert_eq!(
        fs::read(fixture.rig.tool.dir.join("desk-record")).expect("desk after"),
        desk_before
    );
}

#[test]
fn all_three_rules_show_distinct_rule_labels_and_deduplicate_moving() {
    let fixture = Fixture::new("sb-rules");
    fixture.own_state(-1_000, "main", "lead", "tok-rig", "working");
    fixture.topic_row(-8 * HOUR - 60, "rule-age", "state: moving");
    fixture.topic_row(-1_805, "rule-needs", "state: needs");
    fixture.peer_state(&fixture.leaf, PEER, -120, "working", "peer working");

    let (watchdog, steps) = fixture.start("sb-rules-1");
    let first = fixture.receipt();
    let age_sig = rule_signature(topic_line(&first, "rule-age", "8h"), "rule-age", "8h");
    let needs_sig = rule_signature(topic_line(&first, "rule-needs", "30m"), "rule-needs", "30m");
    assert!(!age_sig.is_empty(), "missing rule text for moving >6h");
    assert!(!needs_sig.is_empty(), "missing rule text for needs");
    assert_ne!(age_sig, needs_sig);
    drop(watchdog);
    drop(steps);

    let _worker = fixture.add_worker("colead");
    fixture.age_overview_spacing();
    fs::write(fixture.rig.tool.dir.join("memo.tsv"), "").expect("reset own memo");
    fixture.topic_row(-605, "rule-done", "state: moving");
    fixture.topic_row(-8 * HOUR - 60, "rule-both", "state: moving");
    fixture.own_state(-30, "main", "lead", "tok-rig", "done");
    fixture.own_state(-30, "worker.0", "colead", "tok-peer", "done");
    fixture.peer_state(&fixture.leaf, PEER, -10, "blocked", "peer blocked");

    let (_watchdog, _steps) = fixture.start("sb-rules-2");
    let second = fixture
        .receipt()
        .strip_prefix(&first)
        .expect("append-only receipt")
        .to_owned();
    let done_sig = rule_signature(topic_line(&second, "rule-done", "10m"), "rule-done", "10m");
    let both_sig = rule_signature(topic_line(&second, "rule-both", "8h"), "rule-both", "8h");
    assert!(!done_sig.is_empty(), "missing rule text for all-done");
    assert_ne!(done_sig, age_sig);
    assert_ne!(done_sig, needs_sig);
    assert_eq!(
        both_sig, age_sig,
        "6h rule wins when both Moving rules fire"
    );
}

#[test]
fn section_bounds_five_oldest_plus_more_and_excludes_parked_quiet_closed() {
    let fixture = Fixture::new("sb-bound");
    fixture.own_state(-1_000, "main", "lead", "tok-rig", "working");
    fixture.topic_row(-48 * HOUR, "parked-old", "state: parked");
    fixture.topic_row(-48 * HOUR, "quiet-old", "state: quiet");
    fixture.topic_row(-48 * HOUR, "closed-old", "state: closed | close: done");
    fixture.topic_row(-10 * HOUR, "moved-then-closed", "state: moving");
    fixture.topic_row(-605, "moved-then-closed", "state: closed | close: resolved");
    fixture.topic_row(-10 * HOUR, "unreadable-state", "state: bogus");
    let slugs = [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel",
    ];
    for (idx, slug) in slugs.iter().enumerate() {
        let offset = -((8 + i64::try_from(idx).expect("small index")) * HOUR + 60);
        fixture.topic_row(offset, slug, "state: moving");
    }
    fixture.peer_state(&fixture.leaf, PEER, -30, "blocked", "peer blocked");

    let (_watchdog, _steps) = fixture.start("sb-bound");
    let turn = fixture.receipt();
    let body = body_before_trailer(&turn);
    for hidden in [
        "parked-old",
        "quiet-old",
        "closed-old",
        "moved-then-closed",
        "unreadable-state",
    ] {
        assert!(
            !turn.contains(hidden),
            "excluded topic {hidden} in:\n{turn}"
        );
    }
    assert_one_unknown(&turn);
    let shown: Vec<usize> = ["hotel", "golf", "foxtrot", "echo", "delta"]
        .iter()
        .map(|slug| {
            body.find(slug)
                .unwrap_or_else(|| panic!("missing {slug} in:\n{turn}"))
        })
        .collect();
    assert!(
        shown.windows(2).all(|pair| pair[0] < pair[1]),
        "oldest first:\n{turn}"
    );
    for omitted in ["charlie", "bravo", "alpha"] {
        assert!(
            !body.contains(omitted),
            "expected {omitted} omitted in:\n{turn}"
        );
    }
    assert!(body.to_ascii_lowercase().contains("and 3 more"), "{turn}");
}

#[test]
fn stale_topic_alone_never_triggers_overview_and_age_tick_never_retriggers() {
    let fixture = Fixture::new("sb-idle");
    fixture.own_state(-1_000, "main", "lead", "tok-rig", "working");
    fixture.peer_state(&fixture.leaf, PEER, -120, "working", "peer working");

    let (_watchdog, mut steps) = fixture.start("sb-idle");
    let baseline = fixture.receipt();
    assert_eq!(baseline.matches(OVERVIEW_TRAILER).count(), 1, "{baseline}");
    let baseline_hash = fixture.checkpoint().get("overview_hash").cloned();
    assert!(baseline_hash.is_some(), "baseline overview_hash recorded");

    fixture.age_overview_spacing();
    fixture.topic_row(-9 * HOUR - 60, "alone-stale", "state: moving");
    steps.steps(2);
    assert_eq!(
        fixture.receipt(),
        baseline,
        "stale topic alone must not trigger an overview"
    );
    assert_eq!(
        fixture.checkpoint().get("overview_hash").cloned(),
        baseline_hash
    );

    fixture.peer_state(&fixture.leaf, PEER, -10, "blocked", "peer blocked");
    steps.step();
    let after = fixture.receipt();
    let riding = after.strip_prefix(&baseline).expect("append-only receipt");
    topic_line(riding, "alone-stale", "9h");

    let hash_after = fixture.checkpoint().get("overview_hash").cloned();
    assert!(hash_after.is_some(), "overview_hash recorded");
    fixture.age_overview_spacing();
    steps.steps(2);
    assert_eq!(fixture.receipt(), after, "age tick must not retrigger");
    assert_eq!(
        fixture.checkpoint().get("overview_hash").cloned(),
        hash_after
    );
}

#[test]
fn unreadable_memo_and_damaged_desk_show_topics_unknown_never_silent() {
    let fixture = Fixture::new("sb-unreadable");
    fixture.own_state(-1_000, "main", "lead", "tok-rig", "working");
    fs::create_dir(fixture.rig.tool.dir.join("memo.tsv")).expect("memo path is a directory");
    fixture.peer_state(&fixture.leaf, PEER, -120, "working", "peer working");

    let (watchdog, steps) = fixture.start("sb-unread-memo");
    let first = fixture.receipt();
    assert_one_unknown(&first);
    drop(watchdog);
    drop(steps);

    fixture.age_overview_spacing();
    fs::remove_dir(fixture.rig.tool.dir.join("memo.tsv")).expect("remove memo dir");
    fixture.topic_row(-7 * HOUR - 60, "still-moving", "state: moving");
    fixture.topic_row(-1_805, "unknown-need", "state: needs");
    fs::write(fixture.rig.tool.dir.join("desk-record"), "corrupt desk\n").expect("damaged desk");
    fixture.peer_state(&fixture.leaf, PEER, -10, "blocked", "peer blocked");

    let (_watchdog, _steps) = fixture.start("sb-unread-desk");
    let second = fixture
        .receipt()
        .strip_prefix(&first)
        .expect("append-only receipt")
        .to_owned();
    topic_line(&second, "still-moving", "7h");
    assert!(!second.contains("unknown-need"), "{second}");
    let reason = assert_one_unknown(&second);
    assert!(reason.to_ascii_lowercase().contains("board"), "{reason}");
}

#[test]
fn other_sessions_topics_and_non_orchestrator_sessions_are_not_included() {
    let fixture = Fixture::new("sb-scope");
    fixture.own_state(-1_000, "main", "lead", "tok-rig", "working");
    let peer2 = Fixture::add_peer(&fixture.rig, "stale-peer-two");
    fs::write(
        fixture.peer_memo_path(),
        format!(
            "{}\tlead\ttopic-peer-old\tstate: moving\n",
            Timestamp::from_epoch(fixture.now - 12 * HOUR)
        ),
    )
    .expect("peer 1 memo");
    fs::create_dir(peer2.dir.join("memo.tsv")).expect("peer 2 unreadable memo");
    fixture.peer_state(&fixture.leaf, PEER, -30, "blocked", "peer one blocked");
    fixture.peer_state(&peer2, "stale-peer-two", -30, "blocked", "peer two blocked");

    let p1_before = byte_tree(&fixture.leaf.dir);
    let p2_before = byte_tree(&peer2.dir);

    let (watchdog, steps) = fixture.start("sb-scope");
    let turn = fixture.receipt();
    assert_eq!(turn.matches(OVERVIEW_TRAILER).count(), 1, "{turn}");
    assert!(turn.contains(PEER), "{turn}");
    assert!(!turn.contains("peer-old"), "{turn}");
    assert!(!turn.contains("topics: unknown"), "{turn}");
    assert_eq!(byte_tree(&fixture.leaf.dir), p1_before);
    assert_eq!(byte_tree(&peer2.dir), p2_before);
    drop(watchdog);
    drop(steps);

    let non_orch = Fixture::new("sb-nonorch");
    non_orch.clear_meta_agent();
    non_orch.own_state(-1_000, "main", "lead", "tok-rig", "working");
    non_orch.topic_row(-10 * HOUR, "ignored-topic", "state: moving");
    non_orch.peer_state(&non_orch.leaf, PEER, -10, "blocked", "peer blocked");
    let (_watchdog, mut steps) = non_orch.start("sb-nonorch");
    steps.steps(2);
    assert!(
        non_orch.receipt().is_empty(),
        "non-orchestrator gets no overview"
    );
}
