#![allow(
    clippy::expect_used,
    reason = "fixture failures identify the missing prerequisite"
)]

use super::*;
use std::fs;
use std::path::{Path, PathBuf};

const SESSION: &str = "d04bc042-f51e-4fea-a814-b8bcac07557e";
const OTHER: &str = "b72543cb-c102-45c6-a4f6-81950a066560";
const OWNER_ASK: &str = "ae-20260925T100000Z-deadbeef";
const RELAY: &str = "ae-20260925T100001Z-cafebabe";
const ON: &str = "all\nauto_reseat_at = 95\nauto_reseat_grace_secs = 0";
const FACT: &str = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"The compass word is olive.\"}}\n";
const CHARTER: &str = include_str!("../../../contrib/aeorchestrator/orchestrator.config");

struct SeatRig {
    rig: Rig,
    name: &'static str,
    transcript: PathBuf,
    other_store: PathBuf,
    pid: u32,
}

impl SeatRig {
    fn new(tag: &str, orchestrator: bool, candidates: &str) -> Self {
        let rig = Rig::new(tag);
        pin_profile(&rig, "fake-claude-a", "claude-opus-5");
        pin_profile(&rig, "fake-claude-b", "claude-opus-5");
        Self::with_rig(rig, orchestrator, candidates)
    }

    fn with_rig(rig: Rig, orchestrator: bool, candidates: &str) -> Self {
        configure_from(&rig, ON, "fake-claude-a", candidates);
        let scratch = fs::canonicalize(&rig.scratch).expect("canonical scratch");
        let work = scratch.join("work");
        let from = scratch.join("home-a");
        let to = scratch.join("home-b");
        let home = scratch.join("home");
        for path in [&from, &to, &home] {
            fs::create_dir_all(path).expect("account directory");
        }
        let project = ae::carry::project_key(&work);
        let transcript = from
            .join("projects")
            .join(&project)
            .join(format!("{CARRIED}.jsonl"));
        let other_store = to
            .join("projects")
            .join(&project)
            .join(format!("{CARRIED}.jsonl"));
        fs::create_dir_all(transcript.parent().expect("project directory"))
            .expect("source Claude project");
        fs::write(&transcript, FACT).expect("source transcript");
        quota(&from, 96);
        quota(&to, 2);

        let name = if orchestrator { "orchestrator" } else { "lead" };
        rebind(&rig, "seat.main", name);
        rebind(&rig, "profile.main", "fake-claude-a");
        rebind(&rig, "agent_bin.main", "claude");
        rebind(&rig, "work_dir", work.to_str().expect("plain fixture path"));
        let mut rows = format!(
            "session_id={SESSION}\nlaunch_id.main={CARRIED}\nharness_session.main={CARRIED}\n"
        );
        if orchestrator {
            let overlay = rig.scratch.join("orchestrator.config");
            fs::write(&overlay, CHARTER).expect("seat charter");
            writeln!(rows, "meta_agent=true\nlocal_config={}", overlay.display())
                .expect("role and overlay");
        }
        fs::write(rig.dir.join("meta"), rig.meta() + &rows).expect("main seat metadata");
        assert!(
            rig.tmux(&[
                "set-option",
                "-t",
                &rig.session,
                "@ae_session_uuid",
                SESSION
            ])
            .0
        );
        // A production launch starts its shell in work_dir with this state root.
        // Rig's generic initial shell is elsewhere and has no AE_HOME.
        let shell = format!(
            "exec env AE_HOME={} HOME={} /bin/sh",
            rig.scratch.display(),
            home.display()
        );
        assert!(
            rig.tmux(&[
                "respawn-pane",
                "-k",
                "-t",
                &rig.main_pane,
                "-c",
                work.to_str().expect("plain fixture path"),
                &shell,
            ])
            .0
        );
        assert!(
            rig.tmux(&["set-option", "-p", "-t", &rig.main_pane, "@ae_agent", name])
                .0
        );
        rig.start(&rig.main_pane, "main", "claude");
        let pid = rig
            .tool_pid(&rig.main_pane, "claude")
            .expect("the initial tool");
        assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
        assert!(
            rig.capture(&rig.main_pane).contains("done (0s)"),
            "the source shows a proven idle frame"
        );
        Self {
            rig,
            name,
            transcript,
            other_store,
            pid,
        }
    }

    fn append(&self, line: &str) {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.rig.dir.join("events.jsonl"))
            .and_then(|mut f| writeln!(f, "{line}"))
            .expect("append fixture journal row");
    }

    fn records(&self, action: &str) -> Vec<Event> {
        records(&self.rig)
            .into_iter()
            .filter(|event| {
                event.action == action
                    && ae::watchdog::event_is_addressed_to(
                        event,
                        &self.rig.session,
                        "main",
                        self.name,
                    )
            })
            .collect()
    }

    // The daemon leaves these records when it dispatches a leg. Supplying
    // them lets the refusal cases isolate the leg's last admission check.
    fn attempt(&self) -> (Option<i32>, String, String) {
        self.attempt_with_summary("headroom 96% weekly_all 7d")
    }

    fn attempt_with_summary(&self, summary: &str) -> (Option<i32>, String, String) {
        self.attempt_for("auto-reseat-headroom", summary)
    }

    fn attempt_for(&self, trigger: &str, summary: &str) -> (Option<i32>, String, String) {
        let key = self.open_attempt(trigger, summary);
        self.run_attempt(key)
    }

    fn run_attempt(&self, key: Timestamp) -> (Option<i32>, String, String) {
        self.attempt_command(key)
            .output()
            .map(|out| {
                (
                    out.status.code(),
                    String::from_utf8_lossy(&out.stdout).into_owned(),
                    String::from_utf8_lossy(&out.stderr).into_owned(),
                )
            })
            .expect("the detached leg runs")
    }

    fn open_attempt(&self, trigger: &str, summary: &str) -> Timestamp {
        let key = self.open_episode(trigger, summary, 1);
        self.append_attempt(key);
        key
    }

    /// The record that opens an episode, written as `age` seconds old.
    fn open_episode(&self, trigger: &str, summary: &str, age: i64) -> Timestamp {
        let key = Timestamp::from_epoch(Timestamp::now().epoch() - age);
        self.append(&format!(
            r#"{{"ts":"{key}","actor":"watchdog","action":"{trigger}","target":"{}","target_slot":"main","target_session":"{}","summary":"{summary}"}}"#,
            self.name, self.rig.session,
        ));
        key
    }

    /// The attempt of the episode `key`, started one second ago.
    fn append_attempt(&self, key: Timestamp) {
        let started = Timestamp::from_epoch(Timestamp::now().epoch() - 1);
        self.append(&format!(
            r#"{{"ts":"{started}","actor":"watchdog","action":"{ATTEMPT_ACTION}","target":"{}","target_slot":"main","target_session":"{}","ref":"{key}"}}"#,
            self.name, self.rig.session,
        ));
    }

    fn attempt_command(&self, key: Timestamp) -> super::super::cli::Runner {
        let mut command = super::super::cli::ae();
        command
            .env("TMUX", format!("{},0,0", self.rig.sock.display()))
            .env_remove("TMUX_PANE")
            .env("AE_HOME", &self.rig.scratch)
            .env("HOME", self.rig.scratch.join("home"))
            .env("CONFIG_FILE", self.rig.scratch.join("config"))
            .arg("_auto-reseat")
            .arg(&self.rig.dir)
            .args(["main", &key.to_string()]);
        command
    }

    fn held(&self, reason: &str) {
        self.assert_held(&self.attempt(), reason);
    }

    fn assert_held(&self, receipt: &(Option<i32>, String, String), reason: &str) {
        assert_ne!(receipt.0, Some(0), "{receipt:?}");
        self.assert_reason(&[HELD_ACTION], reason);
        self.assert_unmoved();
    }

    fn assert_denied(&self, receipt: &(Option<i32>, String, String), reason: &str) {
        assert_ne!(receipt.0, Some(0), "{receipt:?}");
        self.assert_reason(&[HELD_ACTION, REFUSED_ACTION], reason);
        self.assert_unmoved();
    }

    fn assert_reason(&self, actions: &[&str], reason: &str) {
        assert!(
            actions
                .iter()
                .any(|action| self.records(action).iter().any(|event| {
                    event
                        .summary
                        .as_deref()
                        .is_some_and(|text| text.contains(reason))
                })),
            "expected {reason:?} in {actions:?}:\n{}",
            self.rig.events()
        );
    }

    fn assert_unmoved(&self) {
        assert_eq!(
            self.rig.tool_pid(&self.rig.main_pane, "claude"),
            Some(self.pid)
        );
        assert_eq!(self.rig.meta_row("profile.main"), "fake-claude-a");
        assert_eq!(self.rig.meta_row("harness_session.main"), CARRIED);
        assert!(self.records("reseat").is_empty(), "no stop recorded");
        assert!(!self.other_store.exists(), "no carry published");
    }
}

fn pin_profile(rig: &Rig, profile: &str, model: &str) {
    let path = rig.scratch.join("config");
    let text = fs::read_to_string(&path).expect("fixture config");
    let row = text
        .lines()
        .find(|line| line.starts_with(&format!("{profile} = \"")))
        .expect("fixture profile row");
    let command = row.strip_suffix('"').expect("quoted command");
    let command = command
        .split_once(" --model ")
        .map_or(command, |(base, _)| base);
    fs::write(
        &path,
        text.replacen(row, &format!("{command} --model {model}\""), 1),
    )
    .expect("fixture profile pin");
}

fn model_seat(tag: &str, model: Option<&str>, orchestrator: bool) -> SeatRig {
    let rig = Rig::new(tag);
    pin_profile(&rig, "fake-claude-a", "claude-opus-5");
    if let Some(model) = model {
        pin_profile(&rig, "fake-claude-b", model);
    }
    let seat = SeatRig::with_rig(rig, orchestrator, "fake-claude-b");
    remove_unused_profiles(&seat.rig, &["fake-claude"]);
    seat
}

fn set_policy(seat: &SeatRig, policy: &str) {
    configure_from(
        &seat.rig,
        &format!("{ON}\nauto_reseat_orchestrator = {policy}"),
        "fake-claude-a",
        "fake-claude-b",
    );
}

#[test]
fn orchpin_headroom_applies_the_global_policy_only_to_the_orchestrator() {
    for (tag, role, policy, model, moves) in [
        ("opdefaultok", true, None, "claude-opus-5", true),
        ("opon", true, Some("on"), "claude-sonnet-5", true),
        ("opordinary", false, Some("off"), "claude-sonnet-5", true),
        ("opdefault", true, None, "claude-sonnet-5", false),
        (
            "opexplicit",
            true,
            Some("same-model"),
            "claude-sonnet-5",
            false,
        ),
        ("opoff", true, Some("off"), "claude-opus-5", false),
        ("opbad", true, Some("wrong"), "claude-sonnet-5", false),
    ] {
        let seat = model_seat(tag, Some(model), role);
        let rig = &seat.rig;
        if let Some(policy) = policy {
            set_policy(&seat, policy);
        }
        let receipt = seat.attempt();
        if moves {
            assert_eq!(receipt.0, Some(0), "{tag}: {receipt:?}\n{}", rig.events());
            assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
            assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
            assert_ne!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
        } else {
            let expected = if policy == Some("off") { "off" } else { model };
            seat.assert_denied(&receipt, expected);
        }
    }
}

#[test]
fn orchpin_skips_a_declared_different_model_and_takes_the_matching_login() {
    let seat = model_seat("opchoice", Some("claude-opus-5"), true);
    let rig = &seat.rig;
    let path = rig.scratch.join("config");
    let config = fs::read_to_string(&path).expect("fixture config");
    let matching = config
        .lines()
        .find(|line| line.starts_with("fake-claude-b = "))
        .expect("matching login profile");
    let other = matching
        .replacen("fake-claude-b =", "fake-claude-other =", 1)
        .replace("claude-opus-5", "claude-sonnet-5");
    fs::write(
        &path,
        config.replacen(matching, &format!("{matching}\n{other}"), 1),
    )
    .expect("a different model on the other login");
    configure_from(rig, ON, "fake-claude-a", "fake-claude-other, fake-claude-b");
    let receipt = seat.attempt();
    assert_eq!(receipt.0, Some(0), "{receipt:?}\n{}", rig.events());
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
}

#[test]
fn orchpin_unknown_or_family_only_candidate_does_not_prove_the_exact_model() {
    for (tag, model) in [("opunknown", None), ("opalias", Some("opus"))] {
        let seat = model_seat(tag, model, true);
        seat.assert_denied(&seat.attempt(), "fake-claude-b");
    }
}

#[test]
fn orchpin_a_profile_edit_does_not_change_the_running_model() {
    let seat = model_seat("oplive", Some("claude-sonnet-5"), true);
    let rig = &seat.rig;
    pin_profile(rig, "fake-claude-a", "claude-sonnet-5");
    let frame = rig.capture(&rig.main_pane);
    assert!(frame.contains("Opus 5"), "{frame}");
    seat.assert_denied(&seat.attempt(), "claude-sonnet-5");
}

#[test]
fn orchpin_a_live_model_contradiction_blocks_a_matching_candidate() {
    let model = "claude-sonnet-5";
    let rig = Rig::new("opcontradiction");
    // Draw the vendor's model and working-directory footer.
    let script = rig.scratch.join("claude.pl");
    assert!(
        fs::symlink_metadata(&script)
            .expect("private Claude fixture")
            .is_file()
    );
    let body = fs::read_to_string(&script).expect("Claude fixture");
    fs::write(
        &script,
        body.replacen("Opus 5 $dot fake", "Opus 5  📁 fake", 1),
    )
    .expect("draw the model footer");
    pin_profile(&rig, "fake-claude-a", model);
    pin_profile(&rig, "fake-claude-b", model);
    let seat = SeatRig::with_rig(rig, true, "fake-claude-b");
    remove_unused_profiles(&seat.rig, &["fake-claude"]);
    assert_eq!(seat.rig.meta_row("launched_model.main"), model);
    let frame = seat.rig.capture(&seat.rig.main_pane);
    assert!(frame.contains("🧠 Opus 5  📁"), "{frame}");
    seat.assert_held(&seat.attempt(), "orchestrator-stays");
    seat.assert_reason(&[HELD_ACTION], model);

    let reset = quota(&seat.rig.scratch.join("home-a"), 96);
    wait_for_quota_notice(&seat, reset, true);
    let notices = owner_quota_notices(&seat);
    assert!(notices[0].contains("Opus 5"), "{notices:?}");
    assert!(notices[0].contains(model), "{notices:?}");
}

#[test]
fn orchpin_vendor_limit_can_only_take_the_same_model() {
    for (tag, model, moves) in [
        ("oplimitsame", "claude-opus-5", true),
        ("oplimitwrong", "claude-sonnet-5", false),
    ] {
        let seat = model_seat(tag, Some(model), true);
        let rig = &seat.rig;
        // The vendor frame is the authority for this trigger. Keep the quota
        // cache below the headroom bar so only the limit can cause a move.
        quota(&rig.scratch.join("home-a"), 2);
        rig.mark_limited(&rig.main_pane);
        let receipt = seat.attempt_for("limit", "usage limit");
        if moves {
            assert_eq!(receipt.0, Some(0), "{tag}: {receipt:?}\n{}", rig.events());
            assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
            assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
            assert_ne!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
        } else {
            seat.assert_denied(&receipt, model);
        }
    }
}

#[test]
fn orchpin_global_on_still_excludes_main_even_with_the_policy_on() {
    let seat = model_seat("opmainon", Some("claude-opus-5"), true);
    configure_from(
        &seat.rig,
        "on\nauto_reseat_at = 95\nauto_reseat_grace_secs = 0\nauto_reseat_orchestrator = on",
        "fake-claude-a",
        "fake-claude-b",
    );
    seat.held("main");
}

#[test]
fn orchpin_return_must_keep_the_running_model() {
    for (tag, origin, moves) in [
        ("opreturnsame", "claude-opus-5", true),
        ("opreturnwrong", "claude-sonnet-5", false),
    ] {
        let seat = model_seat(tag, Some(origin), true);
        let rig = &seat.rig;
        // A pre-policy automatic carry from B left the running conversation
        // on A. The origin's fresh room is newer than that historical hop.
        let away = Timestamp::now().epoch() - 20;
        let first = Timestamp::from_epoch(away - 3);
        for (at, action, extra) in [
            (first, "auto-reseat-headroom", r#","summary":"headroom 96% weekly_all 7d""#.to_owned()),
            (Timestamp::from_epoch(away - 2), ATTEMPT_ACTION, format!(r#","ref":"{first}""#)),
            (Timestamp::from_epoch(away - 1), "reseat", r#","summary":"reseated orchestrator (pane %1, slot main) to fake-claude-a, resumed""#.to_owned()),
            (Timestamp::from_epoch(away), DONE_ACTION, r#","ref":"fake-claude-b","summary":"to fake-claude-a, carried (headroom 96% weekly_all 7d)""#.to_owned()),
        ] {
            seat.append(&format!(
                r#"{{"ts":"{at}","actor":"watchdog","action":"{action}","target":"{}","target_slot":"main","target_session":"{}"{extra}}}"#,
                seat.name, rig.session
            ));
        }
        let chain = ae::autoreseat::chain(&records(rig), &rig.session, "main", seat.name)
            .expect("a returnable pre-policy automatic chain");
        assert_eq!(chain.origin, "fake-claude-b");
        assert!(Timestamp::now().epoch() > chain.away_at.epoch());
        quota(&rig.scratch.join("home-a"), 2);
        let receipt = seat.attempt_for("auto-reseat-return", "return to origin: 2% weekly_all 7d");
        if moves {
            assert_eq!(receipt.0, Some(0), "{tag}: {receipt:?}\n{}", rig.events());
            assert_eq!(seat.records(DONE_ACTION).len(), 2, "{}", rig.events());
            assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
        } else {
            assert_ne!(receipt.0, Some(0), "{receipt:?}");
            seat.assert_reason(&[HELD_ACTION, REFUSED_ACTION], origin);
            assert_eq!(seat.records(DONE_ACTION).len(), 1, "{}", rig.events());
            assert_eq!(seat.records("reseat").len(), 1, "{}", rig.events());
            assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
            assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
        }
        assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    }
}

#[test]
fn orchpin_late_policy_recheck_precedes_the_stop() {
    const BARRIER: &str = "@auto-reseat-pair";
    for (tag, policy, model) in [
        ("oplatesame", "same-model", "claude-sonnet-5"),
        ("oplateoff", "off", "claude-opus-5"),
    ] {
        let seat = model_seat(tag, Some(model), true);
        let rig = &seat.rig;
        set_policy(&seat, "on");
        let gate = rig.scratch.join("orchpin-read-gate");
        fs::create_dir(&gate).expect("private read gate");
        fs::write(gate.join(BARRIER), "").expect("arm the existing before-move seam");
        let key = seat.open_attempt("auto-reseat-headroom", "headroom 96% weekly_all 7d");
        let mut child = seat
            .attempt_command(key)
            .env("AE_TEST_APP_READ_GATE", &gate)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("start the real detached leg");
        let deadline = Instant::now() + BUDGET;
        let arrived = || {
            fs::read_to_string(gate.join("trace"))
                .is_ok_and(|trace| trace.lines().any(|line| line == "held @auto-reseat-pair"))
        };
        while !arrived() && Instant::now() < deadline {
            assert!(
                child.try_wait().expect("leg status").is_none(),
                "{}",
                rig.events()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            arrived(),
            "the leg chose its candidate before the config flip"
        );
        set_policy(&seat, policy);
        fs::remove_file(gate.join(BARRIER)).expect("release the existing seam");
        let out = child.wait_with_output().expect("late gate receipt");
        assert!(!out.status.success(), "{tag}: {out:?}\n{}", rig.events());
        assert!(seat.records(DONE_ACTION).is_empty(), "{}", rig.events());
        seat.assert_reason(&[HELD_ACTION, REFUSED_ACTION], "orchestrator-changed");
        seat.assert_unmoved();
    }
}

fn owner_quota_notices(seat: &SeatRig) -> Vec<String> {
    records(&seat.rig)
        .into_iter()
        .filter(|event| {
            event.action == "chat" && event.actor == "watchdog" && event.target.is_none()
        })
        .filter_map(|event| event.summary)
        .filter(|summary| summary.contains("weekly_all"))
        .collect()
}

fn wait_for_quota_notice(seat: &SeatRig, reset: Timestamp, manual: bool) {
    let rig = &seat.rig;
    assert!(
        watch_until(rig, || {
            !owner_quota_notices(seat).is_empty() || !seat.records(DONE_ACTION).is_empty()
        }),
        "{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
    let notices = owner_quota_notices(seat);
    assert_eq!(notices.len(), 1, "{}\n{}", rig.events(), daemon_err(rig));
    let notice = &notices[0];
    assert!(notice.contains("reset"), "{notice}");
    assert!(notice.contains(&reset.to_string()[11..16]), "{notice}");
    if manual {
        let command = format!(
            "ae reseat {} {} --using fake-claude-b",
            rig.session, seat.name
        );
        assert!(notice.contains(&command), "{notice}");
    } else {
        assert!(
            notice.to_ascii_lowercase().contains("no candidate") && notice.contains("configured"),
            "{notice}"
        );
        assert!(!notice.contains("ae reseat"), "{notice}");
    }
    seat.assert_unmoved();
}

#[test]
fn orchpin_quota_notice_dedupes_across_restart_and_does_not_prevent_recovery() {
    let seat = model_seat("opnotice", Some("claude-opus-5"), true);
    let rig = &seat.rig;
    let reset = quota(&rig.scratch.join("home-a"), 96);
    // The candidate is below hard exhaustion but past the headroom bar.
    quota(&rig.scratch.join("home-b"), 96);
    wait_for_quota_notice(&seat, reset, true);

    let restart = Instant::now();
    assert!(watch_until(rig, || restart.elapsed() >= Duration::from_secs(4)));
    assert_eq!(owner_quota_notices(&seat).len(), 1, "{}", rig.events());

    quota(&rig.scratch.join("home-b"), 2);
    assert!(
        watch_until(rig, || !seat.records(DONE_ACTION).is_empty()),
        "candidate recovery did not move:\n{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
}

#[test]
fn orchpin_quota_notice_also_reaches_the_owner_with_policy_off() {
    let seat = model_seat("opnoticeoff", Some("claude-opus-5"), true);
    let reset = quota(&seat.rig.scratch.join("home-a"), 96);
    set_policy(&seat, "off");
    wait_for_quota_notice(&seat, reset, true);

    // Execute the owner's printed command against the isolated session.
    let rig = &seat.rig;
    let notices = owner_quota_notices(&seat);
    let (_, command) = notices[0]
        .split_once("Move it by hand: ")
        .expect("the owner notice has a manual command");
    let output = super::super::cli::ae()
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env_remove("TMUX_PANE")
        .env("AE_HOME", &rig.scratch)
        .env("HOME", rig.scratch.join("home"))
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .args(command.split_ascii_whitespace().skip(1))
        .output()
        .expect("the printed command runs through ae");
    assert!(
        output.status.success(),
        "{command}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
}

#[test]
fn orchpin_quota_notice_reaches_the_owner_without_a_configured_candidate() {
    let seat = model_seat("opnoticeempty", None, true);
    let rig = &seat.rig;
    let reset = quota(&rig.scratch.join("home-a"), 96);
    remove_unused_profiles(
        rig,
        &[
            "fake-claude-b",
            "fake-opencode",
            "fake-grok",
            "fake-codex",
            "fake-agy",
        ],
    );
    configure_from(rig, ON, "unrelated", "fake-claude-a");
    wait_for_quota_notice(&seat, reset, false);
}

#[test]
fn orchpin_unusable_policy_has_one_note_per_watchdog_start() {
    let seat = model_seat("opinvalid", Some("claude-sonnet-5"), true);
    let rig = &seat.rig;
    set_policy(&seat, "bad-setting");
    quota(&rig.scratch.join("home-a"), 2);
    let notes = || {
        records(rig)
            .into_iter()
            .filter(|event| {
                event.actor == "watchdog"
                    && event.target.is_none()
                    && event.summary.as_deref().is_some_and(|text| {
                        text.contains("auto_reseat_orchestrator")
                            && text.contains("bad-setting")
                            && text.contains("same-model")
                    })
            })
            .count()
    };
    for expected in 1..=2 {
        let start = Instant::now();
        assert!(
            watch_until(rig, || {
                notes() >= expected && start.elapsed() >= Duration::from_secs(4)
            }),
            "{}\n{}",
            rig.events(),
            daemon_err(rig)
        );
        assert_eq!(notes(), expected, "{}", rig.events());
    }
}

fn quota(home: &Path, percent: u8) -> Timestamp {
    let now = Timestamp::now().epoch();
    let reset = Timestamp::from_epoch(now + 86_400);
    fs::write(
        home.join(".claude.json"),
        format!(
            r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{},"utilization":{{"limits":[{{"kind":"weekly_all","group":"weekly_all","percent":{percent},"resets_at":"{}","scope":null}}]}}}}}}"#,
            now * 1_000,
            reset,
        ),
    )
    .expect("fresh fixture weekly quota");
    reset
}

/// Put a measured Claude paste chip in this rig's idle composer until Enter.
/// The underlying fake continues to log every input and exercise the real
/// reseat, and other rigs continue to use its original frame.
fn show_carried_continuation_pastes(rig: &Rig) {
    const BEFORE_DRAW: &str = "my $shown = busy_now();";
    const EMPTY_COMPOSER: &str = r#"print $draft ? "$caret half a sentence\r\n" : "$caret \r\n";"#;
    const END_OF_INPUT: &str = "        close($fh);\n    }\n}\n";
    const PASTE_STATE: &str = r#"my $paste_chip = '';
my $paste_number = 0;
my $pending = '';
my $paste_start = "\e[200~";
my $paste_end = "\e[201~";
"#;
    const SHOW_INPUT: &str = r#"        close($fh);
        $pending .= $chunk;
        while (length($pending)) {
            if (index($pending, $paste_start) == 0) {
                my $prefix = length($paste_start);
                my $end = index($pending, $paste_end, $prefix);
                last if $end < 0;
                my $payload = substr($pending, $prefix, $end - $prefix);
                substr($pending, 0, $end + length($paste_end), '');
                my $breaks = () = $payload =~ /[\r\n]/g;
                my $lines = $breaks ? " +$breaks lines" : '';
                $paste_chip = "[Pasted text #" . ++$paste_number . "$lines]";
                draw($shown);
            } elsif (index($paste_start, $pending) == 0) {
                last;
            } else {
                my $byte = substr($pending, 0, 1, '');
                if ($byte eq "\r" && $paste_chip ne '') {
                    $paste_chip = '';
                    draw($shown);
                }
            }
        }
    }
}
"#;

    let path = rig.scratch.join("claude.pl");
    let script = fs::read_to_string(&path).expect("private Claude fixture");
    for anchor in ["sub draw {", BEFORE_DRAW, EMPTY_COMPOSER, END_OF_INPUT] {
        assert_eq!(script.matches(anchor).count(), 1, "fixture anchor {anchor}");
    }
    let script = script
        .replace("sub draw {", &format!("{PASTE_STATE}sub draw {{"))
        .replace(
            BEFORE_DRAW,
            &format!("print \"\\e[?2004h\";\n{BEFORE_DRAW}"),
        )
        .replace(
            EMPTY_COMPOSER,
            r#"print $draft ? "$caret half a sentence\r\n" : "$caret $paste_chip\r\n";"#,
        )
        .replace(END_OF_INPUT, SHOW_INPUT);
    fs::write(path, script).expect("draw the staged chip in this fixture");
}

fn await_carried_continuation(seat: &SeatRig) {
    let rig = &seat.rig;
    let (created, pane) = rig.tmux(&[
        "new-window",
        "-d",
        "-t",
        &rig.session,
        "-P",
        "-F",
        "#{pane_id}",
        "sleep",
        "60",
    ]);
    assert!(created, "{pane}");
    let pane = pane.trim();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", pane, "@ae_agent", "_watchdog"])
            .0
    );
    assert!(
        watch_until_from(rig, Some(pane), || {
            !seat.records(DONE_ACTION).is_empty()
                && !seat.records(ae::autoreseat::NOTICE_ACTION).is_empty()
                && rig.meta_row("reseat_continuation.main").is_empty()
        }),
        "no move:\n{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
    let continuation = seat.records(ae::autoreseat::NOTICE_ACTION);
    assert_eq!(continuation.len(), 1, "the leg and daemon share one turn");
    assert_eq!(
        continuation[0].reference.as_deref(),
        Some(rig.meta_row("launch_id.main").as_str()),
        "the daemon's checked continuation names the carried launch"
    );
    assert_eq!(
        continuation[0].summary.as_deref(),
        Some("continuation turn after an automatic unchecked reseat")
    );
}

#[test]
fn orchreseat_watchdog_skips_a_fresh_candidate_and_carries_the_main_conversation() {
    let rig = Rig::new("orcarry");
    pin_profile(&rig, "fake-claude-a", "claude-opus-5");
    pin_profile(&rig, "fake-claude-b", "claude-opus-5");
    show_carried_continuation_pastes(&rig);
    let seat = SeatRig::with_rig(rig, true, "fake-opencode, fake-claude-b");
    let rig = &seat.rig;
    let desk = ae::desk::parse_input(b"DECIDE\nD7 | first draft\n").expect("fixture desk");
    ae::deskstore::set(&rig.dir, desk, Timestamp::now(), seat.name).expect("saved desk");
    let memo = format!(
        "{}\torchestrator\tgeneral\tKeep the decision.\n",
        Timestamp::now()
    );
    fs::write(rig.dir.join("memo.tsv"), &memo).expect("fixture memo");
    let board = fs::read(rig.dir.join("desk-record")).expect("desk bytes");
    let initial_launch = rig.meta_row("launch_id.main");
    let charter = rig.meta_row("charter.main");
    assert!(
        !charter.is_empty(),
        "the original start stamped its charter"
    );

    await_carried_continuation(&seat);
    let turn = continuation_turn(&seat);
    for group in [OWNER_GROUP, AGENT_GROUP, OPENED_GROUP, RELAY_GROUP] {
        assert_eq!(group_line(&turn, group), None, "nothing is open: {turn}");
    }
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert_ne!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    assert!(rig.tool_pid(&rig.main_pane, "claude").is_some());
    assert!(
        rig.launched().contains(&format!("--resume {CARRIED}")),
        "{}",
        rig.launched()
    );
    assert_eq!(
        fs::read_to_string(&seat.transcript).expect("source transcript intact"),
        FACT
    );
    assert_eq!(
        fs::read_to_string(&seat.other_store).expect("destination transcript"),
        FACT
    );
    assert!(
        !rig.dir.join("seed.orchestrator.md").exists(),
        "no fresh seed"
    );
    assert_eq!(rig.meta_row("meta_agent"), "true");
    assert_eq!(rig.meta_row("session_id"), SESSION);
    assert_eq!(rig.meta_row("main_pane"), rig.main_pane);
    assert_ne!(rig.meta_row("launch_id.main"), initial_launch);
    assert!(!rig.meta_row("launch_id.main").is_empty());
    assert_eq!(rig.meta_row("charter.main"), charter);
    assert_eq!(
        rig.meta_row("charter_launch.main"),
        rig.meta_row("launch_id.main")
    );
    assert!(
        rig.meta_row("context.main")
            .parse::<u32>()
            .is_ok_and(|stamp| stamp > 0)
    );
    assert_eq!(
        fs::read(rig.dir.join("desk-record")).expect("desk bytes"),
        board
    );
    assert_eq!(
        fs::read_to_string(rig.dir.join("memo.tsv")).expect("memo bytes"),
        memo
    );
    assert_eq!(
        fs::read_to_string(rig.meta_row("local_config")).expect("charter overlay"),
        CHARTER
    );

    // Exercise the guard left by the move itself. The separate _run refusal
    // fixture supplies a record and cannot catch a move that never writes it.
    rig.kill_tools(&rig.main_pane);
    fs::remove_file(&seat.other_store).expect("lose the destination transcript before restart");
    let restart = super::super::cli::ae()
        .env("AE_HOME", &rig.scratch)
        .env("HOME", rig.scratch.join("home"))
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .current_dir(rig.meta_row("work_dir"))
        .args([ae::cli::RUN, "--print"])
        .arg(&rig.dir)
        .arg("main")
        .output()
        .expect("check the successor's restart plan");
    assert!(!restart.status.success(), "{restart:?}");
    let refusal = String::from_utf8_lossy(&restart.stderr);
    assert!(
        refusal.contains("refusing a fresh start") && refusal.contains(CARRIED),
        "{refusal}"
    );
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
}

#[test]
fn orchreseat_same_account_move_requires_the_recorded_conversation() {
    for (tag, present) in [("orkeep", true), ("orkeepgap", false)] {
        let rig = Rig::new(tag);
        let path = rig.scratch.join("config");
        let config = fs::read_to_string(&path).expect("fixture config");
        let source = config
            .lines()
            .find(|line| line.starts_with("fake-claude-a = "))
            .expect("source profile");
        let command = source
            .strip_prefix("fake-claude-a = \"")
            .and_then(|text| text.strip_suffix('"'))
            .expect("quoted source command");
        let profiles = format!(
            "fake-claude-a = \"{command} --model opus\"\nfake-claude-keep = \"{command} --model sonnet\""
        );
        fs::write(&path, config.replacen(source, &profiles, 1)).expect("same-account profiles");
        let seat = SeatRig::with_rig(rig, true, "fake-claude-keep");
        let rig = &seat.rig;
        remove_unused_profiles(rig, &["fake-claude", "fake-claude-b"]);
        configure_from(
            rig,
            &format!("{ON}\nauto_reseat_orchestrator = on"),
            "fake-claude-a",
            "fake-claude-keep",
        );

        // The source hits the Opus window. Sonnet uses the same account but
        // only the account-wide window applies to that model.
        let now = Timestamp::now().epoch();
        let reset = Timestamp::from_epoch(now + 86_400);
        fs::write(
            rig.scratch.join("home-a/.claude.json"),
            format!(
                r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{},"utilization":{{"limits":[{{"kind":"weekly_scoped","group":"weekly_scoped","percent":96,"resets_at":"{reset}","scope":{{"model":{{"display_name":"Opus"}}}}}},{{"kind":"weekly_all","group":"weekly_all","percent":10,"resets_at":"{reset}","scope":null}}]}}}}}}"#,
                now * 1_000
            ),
        )
        .expect("model-scoped quota");
        if !present {
            fs::remove_file(&seat.transcript).expect("remove the recorded conversation");
        }
        let home = rig.meta_row("config_home.main");
        assert!(!home.is_empty(), "the initial launch recorded its account");
        let receipt = seat.attempt_with_summary("headroom 96% weekly_scoped 7d");
        if present {
            assert_eq!(receipt.0, Some(0), "{receipt:?}\n{}", rig.events());
            assert!(
                seat.records(DONE_ACTION)
                    .iter()
                    .any(|done| done.summary.as_deref().is_some_and(
                        |summary| summary.starts_with("to fake-claude-keep, unchecked")
                    )),
                "{}",
                rig.events()
            );
            assert_eq!(rig.meta_row("profile.main"), "fake-claude-keep");
            assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
            assert_eq!(rig.meta_row("config_home.main"), home);
            assert!(
                rig.launched().lines().any(|line| {
                    line.contains("--model sonnet") && line.contains(&format!("--resume {CARRIED}"))
                }),
                "{}",
                rig.launched()
            );
            assert_eq!(
                fs::read_to_string(&seat.transcript).expect("retained transcript"),
                FACT
            );
        } else {
            seat.assert_held(
                &receipt,
                "no candidate keeps the orchestrator's conversation",
            );
            assert!(seat.records(REFUSED_ACTION).is_empty(), "{}", rig.events());
        }
    }
}

fn record_pending_owner_request(seat: &SeatRig) {
    let rig = &seat.rig;
    seat.append(&format!(
        r#"{{"ts":"{}","actor":"console:local","action":"ask","target":"{}","target_slot":"main","target_session":"{}","target_session_id":"{SESSION}","target_session_uuid":"{SESSION}","target_server":"{}","target_pane":"{}","ref":"{OWNER_ASK}","summary":"Wait for this answer"}}"#,
        Timestamp::now(), seat.name, rig.session, rig.sock.display(), rig.main_pane,
    ));
    assert!(
        ae::requests::states(rig.events().as_bytes())
            .iter()
            .any(|request| {
                request.id == OWNER_ASK.as_bytes()
                    && request.status == ae::requests::Status::Pending
            }),
        "fixture is a pending request"
    );
}

fn record_relay_claim(seat: &SeatRig) {
    seat.append(&format!(
        r#"{{"ts":"{}","actor":"orchestrator","actor_slot":"main","actor_session":"{}","actor_session_id":"{SESSION}","actor_launch_id":"{CARRIED}","action":"relay-attempt","target":"project","target_slot":"main","target_session":"project","target_session_id":"{OTHER}","target_session_uuid":"{OTHER}","ref":"{RELAY}","relay_mode":"interim","summary":"Relay the owner's request"}}"#,
        Timestamp::now(), seat.rig.session,
    ));
}

#[test]
fn orchreseat_moves_after_a_claimed_relay_has_a_result() {
    let seat = SeatRig::new("orrelaydone", true, "fake-claude-b");
    record_relay_claim(&seat);
    seat.append(&format!(
        r#"{{"ts":"{}","actor":"orchestrator","actor_slot":"main","actor_session":"{}","actor_session_id":"{SESSION}","actor_launch_id":"{CARRIED}","action":"relay-result","target":"project","target_slot":"main","target_session":"project","target_session_id":"{OTHER}","target_session_uuid":"{OTHER}","ref":"{RELAY}","outcome":"sent"}}"#,
        Timestamp::now(), seat.rig.session,
    ));
    let rig = &seat.rig;
    assert_eq!(
        ae::relay::claimed(&records(rig), RELAY, SESSION)
            .expect("fixture relay claim")
            .outcome,
        Some("sent")
    );
    let receipt = seat.attempt();
    assert_eq!(receipt.0, Some(0), "{receipt:?}\n{}", rig.events());
    assert_eq!(seat.records(DONE_ACTION).len(), 1, "{}", rig.events());
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
}

#[test]
fn orchreseat_holds_while_the_console_has_admitted_a_send() {
    let seat = SeatRig::new("orcompose", true, "fake-claude-b");
    let _admission = ae::store::open(&seat.rig.dir)
        .console_admission_now()
        .expect("console owns admission");
    seat.held("in flight");
}

#[test]
fn orchreseat_holds_if_every_candidate_would_start_a_new_conversation() {
    let seat = SeatRig::new("orfresh", true, "fake-opencode");
    remove_unused_profiles(&seat.rig, &["fake-claude", "fake-claude-b"]);
    seat.held("conversation");
}

#[test]
fn orchreseat_holds_an_open_attempt_when_switched_off() {
    let seat = SeatRig::new("oroff", true, "fake-claude-b");
    configure_from(&seat.rig, "off", "fake-claude-a", "fake-claude-b");
    seat.held("auto reseat is off");
}

#[test]
fn orchreseat_does_not_change_the_normal_main_seats_fresh_move() {
    let seat = SeatRig::new("orordinary", false, "fake-opencode");
    record_pending_owner_request(&seat);
    let receipt = seat.attempt();
    assert_eq!(receipt.0, Some(0), "{receipt:?}\n{}", seat.rig.events());
    assert_eq!(seat.rig.meta_row("profile.main"), "fake-opencode");
    assert!(seat.rig.tool_pid(&seat.rig.main_pane, "opencode").is_some());
    assert_eq!(seat.records(DONE_ACTION).len(), 1, "{}", seat.rig.events());
}

#[test]
fn orchreseat_refuses_a_move_without_a_launch_to_guard() {
    let seat = SeatRig::new("ornolaunch", true, "fake-claude-b");
    let rig = &seat.rig;
    rebind(rig, "launch_id.main", "");
    let receipt = seat.attempt();
    assert_ne!(receipt.0, Some(0), "{receipt:?}");
    assert!(
        receipt
            .2
            .contains("records no launch or conversation to guard"),
        "{receipt:?}\n{}",
        rig.events()
    );
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert!(seat.records("reseat").is_empty(), "no stop recorded");
    assert!(!seat.other_store.exists(), "no carry published");
}

#[test]
fn orchreseat_a_copy_write_failure_after_the_stop_cannot_seed() {
    use std::os::unix::fs::PermissionsExt as _;

    let seat = SeatRig::new("orcopyfail", true, "fake-claude-b");
    let rig = &seat.rig;
    let project = seat.other_store.parent().expect("destination project");
    fs::create_dir_all(project).expect("destination account has its project");
    fs::write(&seat.other_store, FACT).expect("the target already has the transcript");
    let source_sidecar = seat
        .transcript
        .parent()
        .expect("source project")
        .join(CARRIED);
    fs::create_dir(&source_sidecar).expect("source conversation sidecar");
    fs::write(source_sidecar.join("note"), "a sidecar the carry must copy")
        .expect("source sidecar content");
    // The survey can read the matching transcript and the missing sidecar.
    // Copy cannot create the sidecar even though the resume probe finds the
    // target transcript. A failed carry still requires the original profile.
    fs::set_permissions(project, fs::Permissions::from_mode(0o500))
        .expect("deny publication to the target");
    let receipt = seat.attempt();
    fs::set_permissions(project, fs::Permissions::from_mode(0o700))
        .expect("allow the fixture cleanup");
    let events = records(rig);
    assert!(
        with_action(&events, "reseat").iter().any(|event| {
            event
                .summary
                .as_deref()
                .is_some_and(|summary| summary.starts_with("stopped claude"))
        }),
        "the failure is past the stop: {receipt:?}\n{}",
        rig.events()
    );
    assert_ne!(receipt.0, Some(0), "{receipt:?}");
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert_eq!(
        fs::read_to_string(&seat.transcript).expect("source transcript"),
        FACT
    );
    assert_eq!(
        fs::read_to_string(&seat.other_store).expect("target transcript still present"),
        FACT
    );
    assert!(
        !project.join(CARRIED).exists(),
        "the sidecar was not copied"
    );
    assert!(
        !rig.dir.join("seed.orchestrator.md").exists(),
        "no seeded successor"
    );
    assert!(seat.records(DONE_ACTION).is_empty(), "no successful move");
    assert_eq!(
        rig.launched().matches("--session-id ").count(),
        1,
        "{}",
        rig.launched()
    );
}

#[test]
fn orchreseat_strict_resume_cannot_exec_a_fresh_tool_after_a_store_gap() {
    for (tag, started) in [("orstrictresume", true), ("orstrictstart", false)] {
        let seat = SeatRig::new(tag, true, "fake-claude-b");
        let rig = &seat.rig;
        rig.kill_tools(&rig.main_pane);
        let launch = rig.meta_row("launch_id.main");
        fs::write(
            rig.dir.join("must_resume.main"),
            format!("{CARRIED} {launch}\n"),
        )
        .expect("the record a strict move leaves");
        fs::remove_file(&seat.transcript).expect("lose the conversation before _run");
        if !started {
            fs::remove_file(ae::run::started_marker(&rig.dir, "main"))
                .expect("model an interrupted start-marker write");
        }

        // If _run falls back, the fake records the exec and returns without
        // needing a terminal. A failure from the fake cannot pass this check.
        let executed = rig.scratch.join("unexpected-exec");
        fs::write(
            rig.scratch.join("claude.pl"),
            format!(
                "open my $f, '>', '{}' or die; exit 0;\n",
                executed.display()
            ),
        )
        .expect("record a forbidden exec");
        let out = super::super::cli::ae()
            .env("AE_HOME", &rig.scratch)
            .env("HOME", rig.scratch.join("home"))
            .env("CONFIG_FILE", rig.scratch.join("config"))
            .current_dir(rig.meta_row("work_dir"))
            .arg("_run")
            .arg(&rig.dir)
            .arg("main")
            .output()
            .expect("_run returns");
        assert!(!out.status.success(), "{tag}: {out:?}");
        assert!(!executed.exists(), "{tag}: _run entered the harness");
        assert_eq!(rig.meta_row("harness_session.main"), CARRIED, "{tag}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("resum") && stderr.contains(CARRIED),
            "{tag}: {stderr}"
        );
    }
}

// Slice moveowed, frozen. The orchestrator reaches a limit and nobody is there
// to answer for it, so no open exchange holds an AUTOMATIC move:
//
// 1. no pending request holds it, in neither direction, and there is no waiting
//    time. Everything stays open in the ledger; ae closes and repeats nothing;
// 2. a relay without a result does not hold it either. Only a held admission
//    lock, a send in progress, does. The hold is named with its age, counted from
//    the record that opened the episode, as `time::age` words it;
// 3. the continuation turn names every open id in the group that is true for it.
//    Each group is one line: its head below, the ids in journal order, and what
//    to do. An empty group is left out. Only the heads, the ids and their order
//    are fixed; the advice is judged by what it asks for, not by its phrasing;
// 4. an unreadable journal still holds, with one owner notice;
// 5. a move ordered by a person or by the seat itself keeps its own rule.
//
// What decides a group is `tracked::check_request_binding`: an EXTERNAL asker
// (the owner's chats) is never bound to a launch, so its request stays
// answerable. A request between the role and an agent is bound to both launches,
// and the move replaces one. An ask the role sent to an owner's chat records no
// target binding, so no answer is ever admitted under its id. A relay opens in
// the TARGET's ledger as the owner's own ask and stays answerable: once it has
// its result it is no open item of the orchestrator.
const OWNER_GROUP: &str = "Owner requests to answer under the same id: ";
const AGENT_GROUP: &str = "Agent requests you can no longer answer under their id: ";
const OPENED_GROUP: &str = "Requests you opened whose answer can no longer arrive: ";
const RELAY_GROUP: &str = "Relays with an unknown result: ";

const TELEGRAM_ASK: &str = "ae-20260925T100002Z-0000a001";
const ANSWERED_ASK: &str = "ae-20260925T100003Z-0000a002";
const WORKER_ASK: &str = "ae-20260925T100004Z-0000a003";
const WORKER_REVIEW: &str = "ae-20260925T100005Z-0000a004";
const LIVE_ASK: &str = "ae-20260925T100006Z-0000a005";
const GONE_REVIEW: &str = "ae-20260925T100007Z-0000a006";
const INNER_ASK: &str = "ae-20260925T100008Z-0000a007";
const DONE_RELAY: &str = "ae-20260925T100009Z-0000a008";
const GONE: &str = "22222222-2222-4222-8222-222222222222";
const WORKER_LAUNCH: &str = "33333333-3333-4333-8333-333333333333";
const OWNER_CHAT: &str = "telegram:42";

/// The words after `head` on its one line of `turn`, or `None` without it.
fn group_line<'t>(turn: &'t str, head: &str) -> Option<&'t str> {
    let mut lines = turn.lines().filter_map(|line| line.strip_prefix(head));
    let found = lines.next();
    assert_eq!(lines.next(), None, "one line for {head:?}: {turn}");
    found
}

/// Words that turn the verb after them around, in the same clause.
const TURNS: &[&str] = &[
    "not", "never", "no", "cannot", "without", "skip", "before", "until", "unless",
];

/// Whether one sentence of `text` holds a word of each set in `about` and, in
/// one of its clauses, a verb of `verbs` that is asked for (`asked`) or ruled
/// out. Two turns cancel out: "never act without checking" asks for the check.
/// Words count by their beginning, so "check" covers "checking".
fn says(text: &str, asked: bool, verbs: &[&str], about: &[&[&str]]) -> bool {
    let begins = |word: &str, any: &[&str]| any.iter().any(|start| word.starts_with(start));
    let text = text.to_lowercase().replace("n't", " not");
    text.split(['.', '!', ';', '\n']).any(|sentence| {
        let words = |part: &str| -> Vec<String> {
            part.split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let all = words(sentence);
        about
            .iter()
            .all(|any| all.iter().any(|word| begins(word, any)))
            && sentence.split([',', ':', '(', ')', '—']).any(|clause| {
                let mut plain = true;
                words(clause).iter().any(|word| {
                    if begins(word, verbs) {
                        return plain == asked;
                    }
                    plain ^= TURNS.contains(&word.as_str());
                    false
                })
            })
    })
}

const CHECK: &[&str] = &["check", "look", "verify", "confirm", "read"];
const TARGET: &[&str] = &["target", "destination", "recipient"];

fn asks_to_read_the_ledger_first(text: &str) -> bool {
    says(text, true, CHECK, &[&["ledger"], &["first", "before"]])
}

fn asks_to_check_for_a_past_act(text: &str) -> bool {
    says(text, true, CHECK, &[&["already"]])
}

/// `turn` names exactly `ids`, in this order, on the line of `head`: the advice.
fn assert_group<'t>(turn: &'t str, head: &str, ids: &[&str]) -> &'t str {
    let line = group_line(turn, head).unwrap_or_else(|| panic!("no {head:?} in: {turn}"));
    let named: Vec<&str> = line
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|word| word.starts_with("ae-2"))
        .collect();
    assert_eq!(named, ids, "{head:?}: {turn}");
    line
}

/// What each finished bracketed paste in `input` gives the tool to read: its own
/// text, or for a pointer the text of the one file in `dir` that it names. tmux
/// pastes a line feed as a carriage return.
fn pasted_texts(input: &str, dir: &Path) -> Vec<String> {
    input
        .split("\x1b[200~")
        .skip(1)
        .filter_map(|rest| rest.split_once("\x1b[201~"))
        .map(|(paste, _)| paste.replace('\r', "\n"))
        .map(|paste| {
            let named = paste
                .split_once(" LONG BODY ")
                .filter(|(envelope, _)| !envelope.contains('\n'))
                .and_then(|(_, rest)| rest.split_once(": "))
                .and_then(|(_, rest)| rest.split_once(" — "))
                .map(|(path, _)| dir.join(path));
            named.map_or(paste, |path| {
                fs::read_to_string(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))
            })
        })
        .collect()
}

/// The one continuation turn as the moved tool RECEIVED it: the whole text the
/// journal says ae sent, and not a generic or a cut one.
fn continuation_turn(seat: &SeatRig) -> String {
    let sent = seat.records(ae::autoreseat::NOTICE_ACTION);
    assert_eq!(sent.len(), 1, "one turn: {}", seat.rig.events());
    let path = sent[0].body_file.as_deref().expect("the stored turn");
    let stored = fs::read_to_string(path).expect("the stored turn is readable");
    let input = seat.rig.received();
    let mut turns = pasted_texts(&input, &seat.rig.dir);
    turns.retain(|text| text.trim_end() == stored.trim_end());
    assert_eq!(turns.len(), 1, "sent: {stored}\nreceived: {input:?}");
    turns.remove(0)
}

/// The checks above bite: this judges them, not the product.
#[test]
fn moveowed_the_receipt_checks_refuse_a_cut_paste_and_a_reversed_warning() {
    let scratch = super::super::cli::OwnedScratch::root("rl", "mochecks").keep();
    fs::create_dir_all(scratch.join("messages")).expect("message directory");
    let turn = format!("⟦ae:msg from watchdog⟧\nGo on.\n{OWNER_GROUP}{OWNER_ASK}.");
    fs::write(scratch.join("messages/a.txt"), &turn).expect("stored turn");
    let whole = format!("\x1b[200~{}\x1b[201~\r", turn.replace('\n', "\r"));
    let pointer = "\x1b[200~⟦ae:msg from watchdog⟧[-] LONG BODY 9000 B in your session dir: messages/a.txt — read it first ⟧-⟧\x1b[201~\r";
    for good in [whole.as_str(), pointer] {
        assert_eq!(pasted_texts(good, &scratch), [turn.as_str()], "{good:?}");
    }
    let unfinished = whole.replace("\x1b[201~", "");
    assert!(pasted_texts(&unfinished, &scratch).is_empty());
    let cut = whole.replace(OWNER_ASK, "");
    assert_ne!(pasted_texts(&cut, &scratch), [turn.as_str()]);
    fs::remove_dir_all(&scratch).expect("own scratch removed");

    for good in [
        "Check whether an act already happened before you do it.",
        "Never repeat an act without checking that it has not already happened.",
        "Before you act, verify that it was not already done.",
    ] {
        assert!(asks_to_check_for_a_past_act(good), "{good}");
    }
    for bad in [
        "Skip the check whether an act already happened.",
        "Do not check whether an act already happened.",
        "You don't need to check whether it already happened.",
        "Act without checking whether it already happened.",
        "An act may have already happened.",
    ] {
        assert!(!asks_to_check_for_a_past_act(bad), "{bad}");
    }
    assert!(asks_to_read_the_ledger_first("Read the ledger first."));
    assert!(!asks_to_read_the_ledger_first(
        "Do not read the ledger first."
    ));
}

/// A seat whose resumed tool shows a pasted turn, so the daemon can prove it.
fn continuing_seat(tag: &str) -> SeatRig {
    let rig = Rig::new(tag);
    pin_profile(&rig, "fake-claude-a", "claude-opus-5");
    pin_profile(&rig, "fake-claude-b", "claude-opus-5");
    show_carried_continuation_pastes(&rig);
    SeatRig::with_rig(rig, true, "fake-claude-b")
}

/// The seat's half of an exchange, bound to its launch before the move.
fn role_half(seat: &SeatRig, side: &str) -> String {
    format!(
        r#""{side}":"{}","{side}_slot":"main","{side}_session":"{}","{side}_session_id":"{SESSION}","{side}_launch_id":"{CARRIED}""#,
        seat.name, seat.rig.session,
    )
}

/// The half of the worker in the orchestrator's own session.
fn worker_half(seat: &SeatRig, side: &str) -> String {
    format!(
        r#""{side}":"scout","{side}_slot":"spawned.0","{side}_session":"{}","{side}_session_id":"{SESSION}","{side}_launch_id":"{WORKER_LAUNCH}""#,
        seat.rig.session,
    )
}

/// The recipient's half in another session.
fn peer_half(session: &str, uuid: &str) -> String {
    format!(
        r#""target":"worker","target_slot":"main","target_session":"{session}","target_session_id":"{uuid}","target_launch_id":"tok-{session}""#
    )
}

fn open_exchange(seat: &SeatRig, action: &str, id: &str, actor: &str, target: &str) {
    seat.append(&format!(
        r#"{{"ts":"{}",{actor},"action":"{action}",{target},"ref":"{id}","summary":"Open exchange"}}"#,
        Timestamp::now(),
    ));
    assert_pending(seat, id);
}

fn owner_asks(seat: &SeatRig, chat: &str, id: &str) {
    let actor = format!(r#""actor":"{chat}""#);
    open_exchange(seat, "ask", id, &actor, &role_half(seat, "target"));
}

fn worker_opens(seat: &SeatRig, action: &str, id: &str) {
    open_exchange(
        seat,
        action,
        id,
        &worker_half(seat, "actor"),
        &role_half(seat, "target"),
    );
}

fn seat_opens(seat: &SeatRig, action: &str, id: &str, target: &str) {
    open_exchange(seat, action, id, &role_half(seat, "actor"), target);
}

/// The session `live` that an open ask of the seat still reaches.
fn live_peer(seat: &SeatRig) {
    let dir = seat.rig.scratch.join("sessions/live");
    fs::create_dir_all(&dir).expect("live peer directory");
    fs::write(
        dir.join("meta"),
        format!("session=live\nsession_id={OTHER}\n"),
    )
    .expect("live peer metadata");
}

fn request_status(seat: &SeatRig, id: &str) -> Option<ae::requests::Status> {
    ae::requests::states(seat.rig.events().as_bytes())
        .into_iter()
        .find(|request| request.id == id.as_bytes())
        .map(|request| request.status)
}

fn assert_pending(seat: &SeatRig, id: &str) {
    assert_eq!(
        request_status(seat, id),
        Some(ae::requests::Status::Pending),
        "{id}: {}",
        seat.rig.events()
    );
}

/// The exchange `id` holds its opening and nothing else: not closed by ae, and
/// not repeated.
fn assert_only_opened(seat: &SeatRig, id: &str) {
    let rows: Vec<String> = records(&seat.rig)
        .into_iter()
        .filter(|event| {
            event.reference.as_deref() == Some(id)
                && matches!(
                    event.action.as_str(),
                    "ask"
                        | "review"
                        | "accept"
                        | "reply"
                        | "cancel"
                        | "relay-attempt"
                        | "relay-result"
                )
        })
        .map(|event| event.action)
        .collect();
    assert_eq!(rows.len(), 1, "{id} was touched: {rows:?}");
}

fn assert_carried(seat: &SeatRig) {
    let rig = &seat.rig;
    assert_eq!(seat.records(DONE_ACTION).len(), 1, "{}", rig.events());
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert_ne!(
        rig.meta_row("launch_id.main"),
        CARRIED,
        "the move minted a new launch, so the bindings really changed"
    );
    assert_ne!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
}

/// The leg, its gate under the locks and its last read before the stop.
#[test]
fn moveowed_no_open_exchange_holds_an_automatic_move_and_ae_touches_none() {
    for (tag, limit) in [("molimit", true), ("moheadroom", false)] {
        let seat = SeatRig::new(tag, true, "fake-claude-b");
        let rig = &seat.rig;
        live_peer(&seat);
        owner_asks(&seat, "console:local", OWNER_ASK);
        worker_opens(&seat, "ask", WORKER_ASK);
        seat_opens(&seat, "ask", LIVE_ASK, &peer_half("live", OTHER));
        seat_opens(&seat, "review", INNER_ASK, &worker_half(&seat, "target"));
        record_relay_claim(&seat);
        assert_eq!(
            ae::relay::claimed(&records(rig), RELAY, SESSION)
                .expect("fixture relay claim")
                .outcome,
            None
        );

        let receipt = if limit {
            quota(&rig.scratch.join("home-a"), 2);
            rig.mark_limited(&rig.main_pane);
            seat.attempt_for("limit", "usage limit")
        } else {
            seat.attempt()
        };
        assert_eq!(receipt.0, Some(0), "{tag}: {receipt:?}\n{}", rig.events());
        assert_carried(&seat);
        for id in [OWNER_ASK, WORKER_ASK, LIVE_ASK, INNER_ASK] {
            assert_pending(&seat, id);
            assert_only_opened(&seat, id);
        }
        assert_only_opened(&seat, RELAY);
    }
}

/// An agent's request gets its answer as a message, and its asker withdraws it.
fn assert_agent_advice(line: &str) {
    let send = ["send", "answer", "reply", "tell", "write"];
    assert!(says(line, true, &send, &[&["message"]]), "{line}");
    assert!(says(line, true, &["withdraw"], &[]), "{line}");
}

/// The target may have acted already, and only an open need is asked again.
fn assert_opened_advice(line: &str) {
    assert!(says(line, true, CHECK, &[TARGET]), "{line}");
    let words = line.to_lowercase();
    assert!(
        ["again", "repeat"].iter().any(|word| words.contains(word)) && words.contains("need"),
        "ask again only when it is still needed: {line}"
    );
}

fn assert_relay_advice(line: &str) {
    assert!(says(line, true, CHECK, &[TARGET]), "{line}");
    assert!(
        says(line, false, &["repeat", "send", "resend"], &[]),
        "no blind repeat: {line}"
    );
}

/// The two warnings stand for every act, so a group's own advice is not one.
fn assert_general_warnings(turn: &str) {
    let heads = [OWNER_GROUP, AGENT_GROUP, OPENED_GROUP, RELAY_GROUP];
    let general: Vec<&str> = turn
        .lines()
        .filter(|line| !heads.iter().any(|head| line.starts_with(head)))
        .collect();
    let general = general.join("\n");
    assert!(asks_to_read_the_ledger_first(&general), "{turn}");
    assert!(asks_to_check_for_a_past_act(&general), "{turn}");
}

/// The daemon judges the same rule before it opens an attempt, and its one
/// continuation turn names what the moved seat finds open.
#[test]
fn moveowed_the_continuation_turn_names_every_open_id_in_its_true_group() {
    let seat = continuing_seat("mogroups");
    let rig = &seat.rig;
    live_peer(&seat);
    owner_asks(&seat, "console:local", OWNER_ASK);
    worker_opens(&seat, "ask", WORKER_ASK);
    owner_asks(&seat, OWNER_CHAT, TELEGRAM_ASK);
    worker_opens(&seat, "review", WORKER_REVIEW);
    seat_opens(&seat, "ask", LIVE_ASK, &peer_half("live", OTHER));
    seat_opens(&seat, "review", GONE_REVIEW, &peer_half("gone", GONE));
    seat_opens(&seat, "ask", INNER_ASK, &worker_half(&seat, "target"));
    let asked = rig.run(ae::cli::ASK, &[OWNER_CHAT, "Please choose a direction."]);
    assert_eq!(asked.0, Some(0), "{asked:?}");
    let chat_ask = asked.1.trim().to_owned();
    assert_pending(&seat, &chat_ask);
    record_relay_claim(&seat);
    // Closed before the move: neither may be named as open.
    owner_asks(&seat, "console:local", ANSWERED_ASK);
    seat.append(&format!(
        r#"{{"ts":"{}",{},"action":"reply","target":"console:local","ref":"{ANSWERED_ASK}","summary":"Done"}}"#,
        Timestamp::now(),
        role_half(&seat, "actor"),
    ));
    assert_eq!(
        request_status(&seat, ANSWERED_ASK),
        Some(ae::requests::Status::Replied)
    );
    for (action, extra) in [
        ("relay-attempt", r#""relay_mode":"interim""#),
        ("relay-result", r#""outcome":"sent""#),
    ] {
        seat.append(&format!(
            r#"{{"ts":"{}",{},"action":"{action}",{},"ref":"{DONE_RELAY}",{extra}}}"#,
            Timestamp::now(),
            role_half(&seat, "actor"),
            peer_half("live", OTHER),
        ));
    }

    await_carried_continuation(&seat);
    assert_carried(&seat);
    let turn = continuation_turn(&seat);
    assert_group(&turn, OWNER_GROUP, &[OWNER_ASK, TELEGRAM_ASK]);
    assert_agent_advice(assert_group(
        &turn,
        AGENT_GROUP,
        &[WORKER_ASK, WORKER_REVIEW],
    ));
    assert_opened_advice(assert_group(
        &turn,
        OPENED_GROUP,
        &[LIVE_ASK, GONE_REVIEW, INNER_ASK, chat_ask.as_str()],
    ));
    assert_relay_advice(assert_group(&turn, RELAY_GROUP, &[RELAY]));
    for closed in [ANSWERED_ASK, DONE_RELAY] {
        assert!(!turn.contains(closed), "{closed} is not open: {turn}");
    }
    assert_general_warnings(&turn);
    assert!(
        !turn.to_lowercase().contains("send no request again"),
        "it contradicts the advice for the requests it opened: {turn}"
    );
    for id in [
        OWNER_ASK,
        TELEGRAM_ASK,
        WORKER_ASK,
        WORKER_REVIEW,
        LIVE_ASK,
        GONE_REVIEW,
        INNER_ASK,
        chat_ask.as_str(),
    ] {
        assert_pending(&seat, id);
        assert_only_opened(&seat, id);
    }
    assert_only_opened(&seat, RELAY);
}

/// The advice of the first two groups is true: the moved seat answers the owner
/// under the same id, cannot answer the agent under its id, and that agent can
/// withdraw its request itself.
#[test]
fn moveowed_the_moved_seat_answers_the_owner_once_and_the_agent_can_withdraw() {
    let seat = continuing_seat("moanswer");
    let rig = &seat.rig;
    owner_asks(&seat, "console:local", OWNER_ASK);
    worker_opens(&seat, "ask", WORKER_ASK);
    await_carried_continuation(&seat);
    assert_carried(&seat);
    let turn = continuation_turn(&seat);
    assert_group(&turn, OWNER_GROUP, &[OWNER_ASK]);
    assert_agent_advice(assert_group(&turn, AGENT_GROUP, &[WORKER_ASK]));
    for empty in [OPENED_GROUP, RELAY_GROUP] {
        assert_eq!(group_line(&turn, empty), None, "an empty group: {turn}");
    }

    let answered = rig.run(ae::cli::REPLY, &[OWNER_ASK, "The answer after the move."]);
    assert_eq!(answered.0, Some(0), "{answered:?}");
    assert_one_owner_answer(&seat);

    // The worker joins only now, so the daemon never judged its idle pane.
    rig.seat_rows("spawned.0", "scout", "claude", "claude");
    fs::write(
        rig.dir.join("meta"),
        format!("{}launch_id.spawned.0={WORKER_LAUNCH}\n", rig.meta()),
    )
    .expect("the worker's launch");
    let worker = rig.new_pane("spawned.0", "scout");
    let refused = rig.run(ae::cli::REPLY, &[WORKER_ASK, "Too late."]);
    assert_ne!(refused.0, Some(0), "{refused:?}");
    assert!(refused.2.contains("seat binding changed"), "{refused:?}");
    assert_pending(&seat, WORKER_ASK);

    let withdrawn = super::super::cli::ae()
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &worker)
        .env("AE_HOME", &rig.scratch)
        .env_remove("AE_SENDER_OVERRIDE")
        .arg(ae::cli::WITHDRAW)
        .arg(&rig.dir)
        .args([WORKER_ASK, "Answered by a plain message."])
        .output()
        .expect("the worker's withdraw runs");
    assert!(withdrawn.status.success(), "{withdrawn:?}");
    assert_eq!(
        request_status(&seat, WORKER_ASK),
        Some(ae::requests::Status::Cancelled)
    );
    // Nothing that followed opened the owner's request again.
    assert_one_owner_answer(&seat);
}

/// The owner's request is closed by one reply, to the chat that asked it.
fn assert_one_owner_answer(seat: &SeatRig) {
    let replies: Vec<Event> = records(&seat.rig)
        .into_iter()
        .filter(|event| event.action == "reply")
        .collect();
    let [reply] = replies.as_slice() else {
        panic!("one reply: {}", seat.rig.events());
    };
    assert_eq!(reply.reference.as_deref(), Some(OWNER_ASK));
    assert_eq!(reply.target.as_deref(), Some("console:local"));
    assert_eq!(
        request_status(seat, OWNER_ASK),
        Some(ae::requests::Status::Replied)
    );
}

/// Seconds since the episode opened: 6 minutes, with 55 s for a slow host.
const HELD_FOR: i64 = 365;

#[test]
fn moveowed_a_send_in_progress_holds_and_names_the_hold_with_its_age() {
    let seat = SeatRig::new("molockleg", true, "fake-claude-b");
    let rig = &seat.rig;
    quota(&rig.scratch.join("home-a"), 2);
    rig.mark_limited(&rig.main_pane);
    record_relay_claim(&seat);
    let _sending = ae::store::open(&rig.dir)
        .console_admission_now()
        .expect("a send in progress owns the admission");
    let key = seat.open_episode("limit", "usage limit", HELD_FOR);
    seat.append_attempt(key);
    let receipt = seat.run_attempt(key);
    seat.assert_held(&receipt, "the chat is admitting a send");
    seat.assert_reason(&[HELD_ACTION], "6m");
    assert_only_opened(&seat, RELAY);
}

/// The owner's chat lines about the due move that ae did not make.
fn not_moved_notices(seat: &SeatRig) -> Vec<String> {
    records(&seat.rig)
        .into_iter()
        .filter(|event| {
            event.action == "chat" && event.actor == "watchdog" && event.target.is_none()
        })
        .filter_map(|event| event.summary)
        .filter(|summary| summary.contains("not moved"))
        .collect()
}

#[test]
fn moveowed_the_daemon_moves_as_soon_as_the_send_in_progress_ends() {
    let seat = SeatRig::new("molockdog", true, "fake-claude-b");
    let rig = &seat.rig;
    record_relay_claim(&seat);
    seat.open_episode(
        "auto-reseat-headroom",
        "headroom 96% weekly_all 7d",
        HELD_FOR,
    );
    let sending = ae::store::open(&rig.dir)
        .console_admission_now()
        .expect("a send in progress owns the admission");
    assert!(
        watch_until(rig, || !not_moved_notices(&seat).is_empty()
            || !seat.records(DONE_ACTION).is_empty()),
        "{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
    seat.assert_unmoved();
    let notices = not_moved_notices(&seat);
    assert_eq!(notices.len(), 1, "{notices:?}");
    for part in ["the chat is admitting a send", "6m"] {
        assert!(notices[0].contains(part), "missing {part:?}: {notices:?}");
    }

    drop(sending);
    assert!(
        watch_until(rig, || !seat.records(DONE_ACTION).is_empty()),
        "the free lock did not release the move:\n{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
    assert_carried(&seat);
    assert_only_opened(&seat, RELAY);
}

#[test]
fn moveowed_an_unreadable_journal_still_holds_the_leg() {
    let seat = SeatRig::new("mobadleg", true, "fake-claude-b");
    seat.append("not one event");
    seat.held("journal line 1");
}

#[test]
fn moveowed_an_unreadable_journal_is_told_once_with_a_command_that_works() {
    let seat = SeatRig::new("mobaddog", true, "fake-claude-b");
    let rig = &seat.rig;
    seat.append("not one event");
    owner_asks(&seat, "console:local", OWNER_ASK);
    assert!(
        watch_until(rig, || !not_moved_notices(&seat).is_empty()
            || !seat.records(DONE_ACTION).is_empty()),
        "{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
    let restart = Instant::now();
    assert!(watch_until(rig, || {
        restart.elapsed() >= Duration::from_secs(4)
    }));
    seat.assert_unmoved();
    let notices = not_moved_notices(&seat);
    assert_eq!(notices.len(), 1, "one notice: {notices:?}");
    assert!(notices[0].contains("journal line 1"), "{notices:?}");
    let command = format!(
        "ae reseat {} {} --using fake-claude-b",
        rig.session, seat.name
    );
    assert!(notices[0].contains(&command), "{notices:?}");

    // A person's move never asked the journal, and still does not.
    let moved = super::super::cli::ae()
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env_remove("TMUX_PANE")
        .env("AE_HOME", &rig.scratch)
        .env("HOME", rig.scratch.join("home"))
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .args(command.split_ascii_whitespace().skip(1))
        .output()
        .expect("the printed command runs through ae");
    assert!(moved.status.success(), "{moved:?}");
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert_pending(&seat, OWNER_ASK);
}

/// The seat's own request keeps the strict rule. Its pending requests are
/// pinned by `orchself_spec` and `orphanask_leg_spec`; this is the relay.
#[test]
fn moveowed_the_seats_own_request_still_waits_for_a_relay_without_a_result() {
    let seat = SeatRig::new("moself", true, "fake-claude-b");
    let rig = &seat.rig;
    configure_from(rig, "off", "fake-claude-a", "fake-claude");
    let queued = rig.run_top(
        &rig.main_pane,
        &[
            "reseat",
            &rig.session,
            seat.name,
            "--using",
            "fake-claude-b",
        ],
    );
    assert_eq!(queued.0, Some(0), "{queued:?}");
    record_relay_claim(&seat);
    let (created, pane) = rig.tmux(&[
        "new-window",
        "-d",
        "-t",
        &rig.session,
        "-P",
        "-F",
        "#{pane_id}",
        "sleep",
        "180",
    ]);
    assert!(created, "{pane}");
    let pane = pane.trim();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", pane, "@ae_agent", "_watchdog"])
            .0
    );
    let start = Instant::now();
    assert!(watch_until_from(rig, Some(pane), || {
        start.elapsed() >= Duration::from_secs(5)
    }));
    seat.assert_unmoved();
    assert!(
        rig.dir.join("reseat-request").is_file(),
        "the request still waits: {}",
        rig.events()
    );

    // The control: the same daemon and request move once the relay ended.
    seat.append(&format!(
        r#"{{"ts":"{}",{},"action":"relay-result",{},"ref":"{RELAY}","outcome":"sent"}}"#,
        Timestamp::now(),
        role_half(&seat, "actor"),
        peer_half("project", OTHER),
    ));
    assert!(
        watch_until_from(rig, Some(pane), || {
            rig.meta_row("profile.main") == "fake-claude-b"
                && seat.records("self-reseat-done").len() == 1
        }),
        "{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
}

#[path = "orchself_spec.rs"]
mod orchself_spec;

#[path = "owner_rules_reseat_spec.rs"]
mod owner_rules_reseat_spec;

#[path = "limitmove_spec.rs"]
mod limitmove_spec;

#[path = "orphanask_spec.rs"]
mod orphanask_spec;
