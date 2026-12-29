//! The public self-reseat request and the real watchdog that consumes it.

use super::*;

const REQUEST: &str = "reseat-request";
const DESTINATION: &str = "fake-claude-b";
const REFUSED: &str = "self-reseat-refused";

fn fixture(tag: &str, orchestrator: bool) -> SeatRig {
    fixture_on(Rig::new(tag), orchestrator)
}

fn fixture_on(rig: Rig, orchestrator: bool) -> SeatRig {
    let path = rig.scratch.join("config");
    let config = fs::read_to_string(&path).expect("fixture config");
    let mut profiles = String::new();
    for line in config.lines() {
        if let Some(command) = line.strip_prefix("fake-claude-a = ") {
            let command = command.trim_matches('"');
            writeln!(profiles, "fake-claude-a = \"{command} --model opus\"")
                .expect("source profile");
        } else if let Some(command) = line.strip_prefix("fake-claude-b = ") {
            let command = command.trim_matches('"');
            writeln!(profiles, "fake-claude-b = \"{command} --model sonnet\"")
                .expect("destination profile");
            writeln!(profiles, "fake-claude-alt = \"{command} --model haiku\"")
                .expect("alternate profile");
        } else {
            writeln!(profiles, "{line}").expect("fixture config line");
        }
    }
    fs::write(&path, profiles).expect("explicitly different model pins");
    let seat = SeatRig::with_rig(rig, orchestrator, DESTINATION);
    // An explicit request is independent of the automatic quota policy and map.
    configure_from(&seat.rig, "off", "fake-claude-a", "fake-claude");
    seat
}

fn command(seat: &SeatRig, tail: &[&str]) -> (Option<i32>, String, String) {
    let rig = &seat.rig;
    let mut words = vec!["reseat", &rig.session, seat.name];
    words.extend_from_slice(tail);
    rig.run_top(&rig.main_pane, &words)
}

fn queue(seat: &SeatRig, profile: &str) {
    let rig = &seat.rig;
    let before = (
        rig.capture(&rig.main_pane),
        rig.meta_row("launch_id.main"),
        rig.launched(),
    );
    let receipt = command(seat, &["--using", profile]);
    assert_eq!(receipt.0, Some(0), "{receipt:?}");
    assert_eq!(
        receipt.1.trim(),
        format!("reseat queued: {profile} after this turn")
    );
    assert!(
        fs::metadata(rig.dir.join(REQUEST)).is_ok_and(|meta| meta.is_file() && meta.len() > 0),
        "success must publish one durable request"
    );
    assert_eq!(rig.capture(&rig.main_pane), before.0);
    assert_eq!(rig.meta_row("launch_id.main"), before.1);
    assert_eq!(rig.launched(), before.2);
    still_source(seat);
}

fn still_source(seat: &SeatRig) {
    let rig = &seat.rig;
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-a");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert!(seat.records("reseat").is_empty(), "{}", rig.events());
    assert!(!seat.other_store.exists(), "no copy before a move");
}

fn watch(seat: &SeatRig, done: impl Fn() -> bool) {
    watch_with_env(seat, &[], done);
}

fn watch_with_env(seat: &SeatRig, extra_env: &[(&str, &str)], done: impl Fn() -> bool) {
    let rig = &seat.rig;
    let (ok, pane) = rig.tmux(&[
        "new-window",
        "-d",
        "-t",
        &rig.session,
        "-P",
        "-F",
        "#{pane_id}",
        "sleep",
        "120",
    ]);
    assert!(ok, "{pane}");
    let pane = pane.trim();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", pane, "@ae_agent", "_watchdog"])
            .0
    );
    assert!(
        watch_until_in_with_env(rig, &rig.scratch, Some(pane), extra_env, done),
        "watchdog did not produce the expected result\n{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
}

/// Observe advances in the live daemon heartbeat, including a completed cycle
/// between two writes. A test for absence must first prove the daemon ran.
fn cycles(rig: &Rig, count: usize) -> impl Fn() -> bool {
    let path = rig.dir.join(".watchdog-beat");
    let last = Cell::new(fs::metadata(&path).and_then(|meta| meta.modified()).ok());
    let seen = Cell::new(0);
    move || {
        let time = fs::metadata(&path).and_then(|meta| meta.modified()).ok();
        if time.is_some() && time != last.replace(time) {
            seen.set(seen.get() + 1);
        }
        seen.get() >= count
    }
}

#[test]
fn orchself_replaces_while_busy_and_carries_the_selected_model_after_the_turn() {
    let seat = fixture("osmove", true);
    let rig = &seat.rig;
    assert!(
        rig.launched().contains("--model opus"),
        "{}",
        rig.launched()
    );
    rig.mark_busy(&rig.main_pane);
    let before = rig.meta_row("launch_id.main");
    queue(&seat, "fake-claude-alt");
    queue(&seat, DESTINATION);

    let elapsed = cycles(rig, 2);
    let released = Cell::new(false);
    watch(&seat, || {
        if !released.get() && elapsed() {
            still_source(&seat);
            assert!(
                rig.dir.join(REQUEST).is_file(),
                "busy preserves the request"
            );
            assert!(seat.records(REFUSED).is_empty(), "busy is not a refusal");
            fs::remove_file(rig.scratch.join("__BUSY__")).expect("the turn ends");
            released.set(true);
        }
        rig.meta_row("profile.main") == DESTINATION
            && rig
                .tool_pid(&rig.main_pane, "claude")
                .is_some_and(|pid| pid != seat.pid)
            && rig.launched().lines().any(|line| {
                line.contains("--model sonnet") && line.contains(&format!("--resume {CARRIED}"))
            })
            && seat.records("self-reseat-done").len() == 1
    });
    assert!(
        seat.records("self-reseat-done").iter().any(|row| row
            .summary
            .as_deref()
            .is_some_and(|text| text.contains("(unchecked), launch "))),
        "{}",
        rig.events()
    );
    assert!(released.get(), "a move must wait until the turn ends");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert_ne!(rig.meta_row("launch_id.main"), before);
    assert!(
        !rig.launched().contains("--model haiku"),
        "the replaced request never executes"
    );
    assert_eq!(
        fs::read_to_string(&seat.other_store).expect("carried transcript"),
        FACT
    );
}

#[test]
fn orchself_refuses_cross_adapter_up_front() {
    let seat = fixture("oscross", true);
    let receipt = command(&seat, &["--using", "fake-opencode"]);
    assert_ne!(receipt.0, Some(0), "{receipt:?}");
    let reason = receipt.2.to_ascii_lowercase();
    assert!(
        reason.contains("conversation") || reason.contains("adapter") || reason.contains("binary"),
        "the refusal names the carry boundary: {receipt:?}"
    );
    assert!(!seat.rig.dir.join(REQUEST).exists());
    still_source(&seat);
}

#[test]
fn orchself_late_missing_transcript_refuses_once_and_reaches_the_seat() {
    let seat = fixture("oslate", true);
    let rig = &seat.rig;
    queue(&seat, DESTINATION);
    let launched = rig.launched();
    fs::remove_file(&seat.transcript).expect("the source transcript disappears after queueing");
    let after_notice = std::cell::OnceCell::new();
    watch(&seat, || {
        let refusals = seat.records(REFUSED);
        let Some(refusal) = refusals.first() else {
            return false;
        };
        let reason = refusal
            .summary
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        assert!(
            reason.contains("transcript") || reason.contains("conversation"),
            "the journal names the carry failure: {refusal:?}"
        );
        let delivered = rig.received().to_ascii_lowercase();
        let heard = delivered.contains("reseat")
            && delivered.contains("refus")
            && (delivered.contains("transcript") || delivered.contains("conversation"));
        heard && after_notice.get_or_init(|| cycles(rig, 2))()
    });
    assert_eq!(seat.records(REFUSED).len(), 1, "{}", rig.events());
    assert_eq!(rig.launched(), launched, "no fresh start");
    still_source(&seat);
}

#[test]
fn orchself_cancelled_request_does_not_move_an_idle_seat() {
    let seat = fixture("oscancel", true);
    queue(&seat, DESTINATION);
    let receipt = command(&seat, &["--cancel"]);
    assert_eq!(receipt.0, Some(0), "{receipt:?}");
    watch(&seat, cycles(&seat.rig, 3));
    assert!(
        seat.records("self-reseat-attempt").is_empty(),
        "{}",
        seat.rig.events()
    );
    still_source(&seat);
}

#[test]
fn orchself_damaged_request_does_not_move_an_idle_seat() {
    let seat = fixture("osdamage", true);
    queue(&seat, DESTINATION);
    let path = seat.rig.dir.join(REQUEST);
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("queued file");
    file.write_all(b"\x00unexpected\n")
        .expect("damage the genuine request");
    drop(file);
    watch(&seat, cycles(&seat.rig, 3));
    let refusals = seat.records(REFUSED);
    assert_eq!(refusals.len(), 1, "{}", seat.rig.events());
    let reason = refusals[0]
        .summary
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    assert!(
        reason.contains("damag") || reason.contains("malform") || reason.contains("invalid"),
        "{reason}"
    );
    assert!(
        seat.records("self-reseat-attempt").is_empty(),
        "{}",
        seat.rig.events()
    );
    still_source(&seat);
}

#[test]
fn orchself_ordinary_seat_cannot_queue_its_own_reseat() {
    let seat = fixture("osordinary", false);
    let receipt = command(&seat, &["--using", DESTINATION]);
    assert_ne!(receipt.0, Some(0), "{receipt:?}");
    assert!(receipt.2.contains("cannot reseat itself"), "{receipt:?}");
    assert!(!seat.rig.dir.join(REQUEST).exists());
    still_source(&seat);
}

#[test]
fn orchself_keeps_own_session_lifecycle_refusals() {
    let seat = fixture("oslifecycle", true);
    let rig = &seat.rig;
    for words in [
        vec!["stop", &rig.session],
        vec!["end", &rig.session, "--keep-history"],
        vec!["rename", &rig.session, "unwanted-name"],
    ] {
        let receipt = rig.run_top(&rig.main_pane, &words);
        assert_ne!(receipt.0, Some(0), "{words:?}: {receipt:?}");
        assert!(
            receipt.2.contains("own session") && receipt.2.contains("REFUSED"),
            "{words:?}: {receipt:?}"
        );
    }
    still_source(&seat);
    assert!(rig.dir.is_dir());
    assert!(
        rig.tmux(&["has-session", "-t", &format!("={}", rig.session)])
            .0
    );
}

#[test]
fn orchself_checks_argv_roster_profile_and_pair_before_writing() {
    let seat = fixture("ospreflight", true);
    let rig = &seat.rig;
    for (tail, reason) in [
        (
            vec!["--using", "fake-claude-b@"],
            "not <profile> or <profile>@<client>",
        ),
        (vec!["--using", "not-a-profile"], "not-a-profile"),
        (vec!["--using", "fake-claude-a"], "already runs"),
        (
            vec!["--using", "fake-claude-b@not-approved"],
            "not an approved pair",
        ),
    ] {
        let receipt = command(&seat, &tail);
        assert_ne!(receipt.0, Some(0), "{tail:?}: {receipt:?}");
        assert!(receipt.2.contains(reason), "{tail:?}: {receipt:?}");
        assert!(!rig.dir.join(REQUEST).exists(), "{tail:?}");
    }
    // This change grants the orchestrator authority over its own seat only.
    let other = rig.seat("worker.1", "w1", "opencode");
    let pid = rig
        .tool_pid(&other, "opencode")
        .expect("the other seat runs");
    let receipt = rig.run_top(
        &rig.main_pane,
        &["reseat", &rig.session, "w1", "--using", DESTINATION],
    );
    assert_ne!(receipt.0, Some(0), "{receipt:?}");
    assert!(!rig.dir.join(REQUEST).exists());
    assert_eq!(rig.tool_pid(&other, "opencode"), Some(pid));
    still_source(&seat);
}

#[test]
fn orchself_charter_explains_the_queued_self_reseat() {
    assert!(
        CHARTER.split("\n\n").any(|paragraph| {
            paragraph.contains("ae reseat ")
                && paragraph.contains("--using")
                && paragraph.contains("--cancel")
                && paragraph.contains("queu")
                && (paragraph.contains("turn") || paragraph.contains("idle"))
        }),
        "the shipped charter should explain both request forms and the deferred move"
    );
    assert!(
        !CHARTER.contains("retire, reseat, relaunch"),
        "the old blanket refusal conflicts with the self-reseat instruction"
    );
}

const NOTICE: &str = ae::reseat::request::NOTICE_ACTION;
const FAILED: &str = ae::reseat::request::FAILED_ACTION;
const SELF_ATTEMPT: &str = ae::reseat::request::ATTEMPT_ACTION;
const QUEUED: &str = ae::reseat::request::QUEUED_ACTION;

fn calm_fixture(tag: &str, orchestrator: bool) -> SeatRig {
    let seat = fixture(tag, orchestrator);
    quota(&seat.rig.scratch.join("home-a"), 2);
    seat
}

fn list_session(rig: &Rig) -> String {
    let out = super::super::super::cli::ae()
        .env("HOME", rig.scratch.join("home"))
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.sock)
        .env("AE_NO_AUTOSTART", "1")
        .args(["list"])
        .output()
        .expect("ae list should run");
    assert_eq!(
        out.status.code(),
        Some(0),
        "ae list failed: out={} err={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("UTF-8")
}

fn orchestrator_list_line(rig: &Rig, name: &str) -> String {
    let listed = list_session(rig);
    let prefix = format!("{name} ");
    listed
        .lines()
        .find(|line| line.trim_start().starts_with(&prefix))
        .map_or_else(
            || panic!("expected {name} line in ae list output:\n{listed}"),
            str::to_owned,
        )
}

fn assert_contains_any(text: &str, needles: &[&str], context: &str) {
    let lower = text.to_ascii_lowercase();
    assert!(
        needles.iter().any(|needle| lower.contains(needle)),
        "expected one of {needles:?} in {context}: {text:?}"
    );
}

fn assert_list_shows_pending(rig: &Rig, name: &str, target: &str) {
    let line = orchestrator_list_line(rig, name);
    assert!(
        line.contains(target),
        "expected pending target {target} in ae list line: {line}"
    );
    assert_contains_any(
        &line,
        &["pending", "queued", "reseat"],
        "pending ae list line",
    );
}

fn assert_list_clears_pending(rig: &Rig, name: &str) {
    let line = orchestrator_list_line(rig, name);
    let lower = line.to_ascii_lowercase();
    assert!(
        !lower.contains("pending") && !lower.contains("queued"),
        "settled request must not stay pending in ae list: {line}"
    );
}

fn age_request(rig: &Rig, age_secs: i64) -> String {
    let path = rig.dir.join(REQUEST);
    let raw = fs::read(&path).expect("queued request file");
    let mut req = ae::reseat::request::parse(&raw).expect("valid queued request");
    let target = Timestamp::from_epoch(Timestamp::now().epoch() - age_secs);
    req.at = target;
    let updated = ae::reseat::request::render(&req);
    assert_eq!(
        ae::reseat::request::parse(updated.as_bytes()),
        Ok(req.clone()),
        "aged request must parse back identically"
    );
    fs::write(&path, updated.as_bytes()).expect("write aged request");
    let events_path = rig.dir.join("events.jsonl");
    if let Ok(events_raw) = fs::read_to_string(&events_path) {
        let mut rewritten = String::new();
        for line in events_raw.lines() {
            if let Ok(event) = Event::parse_line(line)
                && event.action == QUEUED
                && event.reference.as_deref() == Some(req.id.as_str())
            {
                let old_ts = format!("\"ts\":\"{}\"", event.ts);
                let new_ts = format!("\"ts\":\"{target}\"");
                assert!(line.contains(&old_ts), "queued row ts: {line}");
                rewritten.push_str(&line.replacen(&old_ts, &new_ts, 1));
            } else {
                rewritten.push_str(line);
            }
            rewritten.push('\n');
        }
        fs::write(&events_path, rewritten).expect("rewrite aged queued row");
    }
    req.id
}

fn is_only_idle_overview(received: &str) -> bool {
    let trimmed = received.trim();
    if trimmed.is_empty() {
        return true;
    }
    let mut parts = trimmed.split("⟦ae:");
    let Some("") = parts.next() else {
        return false;
    };
    parts.all(|part| {
        let part = part.trim();
        part.starts_with("msg from watchdog⟧")
            && part.ends_with(ae::watchdog::OVERVIEW_TRAILER)
            && !part.to_ascii_lowercase().contains("reseat")
    })
}

fn assert_held_within_bound(seat: &SeatRig, allow_idle_overview: bool, extra_env: &[(&str, &str)]) {
    let rig = &seat.rig;
    watch_with_env(seat, extra_env, cycles(rig, 3));
    assert!(
        rig.dir.join(REQUEST).is_file(),
        "safety hold must preserve pending request within bound: {}",
        rig.events()
    );
    assert!(seat.records(SELF_ATTEMPT).is_empty(), "{}", rig.events());
    assert!(seat.records(REFUSED).is_empty(), "{}", rig.events());
    assert!(seat.records(NOTICE).is_empty(), "{}", rig.events());
    let received = rig.received();
    if allow_idle_overview {
        assert!(
            is_only_idle_overview(&received),
            "held request must not send notice: {received}"
        );
    } else {
        assert!(
            received.is_empty(),
            "held request must not send notice: {received}"
        );
    }
    still_source(seat);
}

fn watch_expired_with_notice(seat: &SeatRig, req_id: &str, hold_needles: &[&str]) {
    let rig = &seat.rig;
    let after_notice = std::cell::OnceCell::new();
    watch(seat, || {
        let settled = seat.records(REFUSED).len() == 1
            && !rig.dir.join(REQUEST).exists()
            && seat.records(NOTICE).len() == 1
            && !rig.received().is_empty();
        settled && after_notice.get_or_init(|| cycles(rig, 2))()
    });
    assert!(seat.records(SELF_ATTEMPT).is_empty(), "{}", rig.events());
    let refused = seat.records(REFUSED);
    assert_eq!(refused.len(), 1, "{}", rig.events());
    assert_eq!(refused[0].reference.as_deref(), Some(req_id), "{refused:?}");
    let summary = refused[0].summary.as_deref().unwrap_or_default();
    assert_contains_any(summary, hold_needles, "refusal summary");
    assert_eq!(seat.records(NOTICE).len(), 1, "{}", rig.events());
    let delivered = rig.received();
    assert_contains_any(&delivered, &["reseat"], "delivered notice");
    assert_contains_any(&delivered, hold_needles, "delivered notice hold");
    still_source(seat);
    assert_list_clears_pending(rig, seat.name);
}

fn watch_non_idle_expiration_then_notice(
    seat: &SeatRig,
    req_id: &str,
    hold_needles: &[&str],
    extra_env: &[(&str, &str)],
) {
    let rig = &seat.rig;
    let phase = Cell::new(0_u8);
    let while_held_after_refusal = std::cell::OnceCell::new();
    let after_notice = std::cell::OnceCell::new();
    watch_with_env(seat, extra_env, || {
        if phase.get() == 0 {
            let refused = seat.records(REFUSED).len() == 1 && !rig.dir.join(REQUEST).exists();
            if refused && while_held_after_refusal.get_or_init(|| cycles(rig, 2))() {
                assert!(
                    seat.records(NOTICE).is_empty(),
                    "non-idle seat must not receive notice yet: {}",
                    rig.events()
                );
                assert!(
                    rig.received().is_empty(),
                    "non-idle seat must not be pasted to: {}",
                    rig.received()
                );
                assert!(seat.records(SELF_ATTEMPT).is_empty(), "{}", rig.events());
                assert_list_clears_pending(rig, seat.name);
                let line = orchestrator_list_line(rig, seat.name);
                assert_contains_any(
                    &line,
                    &["refus", "fail", "expir", "notice", "ended"],
                    "ae list terminal outcome while non-idle",
                );
                fs::remove_file(rig.scratch.join("__BUSY__")).expect("clear non-idle marker");
                phase.set(1);
            }
            return false;
        }
        let settled = seat.records(NOTICE).len() == 1 && !rig.received().is_empty();
        settled && after_notice.get_or_init(|| cycles(rig, 2))()
    });
    assert_eq!(phase.get(), 1, "{}", rig.events());
    assert!(seat.records(SELF_ATTEMPT).is_empty(), "{}", rig.events());
    let refused = seat.records(REFUSED);
    assert_eq!(refused.len(), 1, "{}", rig.events());
    assert_eq!(refused[0].reference.as_deref(), Some(req_id), "{refused:?}");
    let summary = refused[0].summary.as_deref().unwrap_or_default();
    assert_contains_any(summary, hold_needles, "non-idle refusal summary");
    assert_eq!(seat.records(NOTICE).len(), 1, "{}", rig.events());
    let delivered = rig.received();
    assert_contains_any(&delivered, &["reseat"], "delivered notice after idle");
    assert_contains_any(&delivered, hold_needles, "delivered notice hold after idle");
    still_source(seat);
    assert_list_clears_pending(rig, seat.name);
}

#[test]
fn orchself_list_shows_pending_reseat_until_cancelled() {
    let seat = fixture("oslist", true);
    let rig = &seat.rig;
    let before = orchestrator_list_line(rig, seat.name);
    assert!(before.contains("fake-claude-a"), "{before}");
    assert!(!before.contains(DESTINATION), "{before}");

    queue(&seat, DESTINATION);
    let pending = orchestrator_list_line(rig, seat.name);
    assert!(pending.contains("fake-claude-a"), "{pending}");
    assert_list_shows_pending(rig, seat.name, DESTINATION);

    let receipt = command(&seat, &["--cancel"]);
    assert_eq!(receipt.0, Some(0), "{receipt:?}");
    let after = orchestrator_list_line(rig, seat.name);
    assert!(!after.contains(DESTINATION), "{after}");
    assert_list_clears_pending(rig, seat.name);
}

#[test]
fn orchself_open_exchange_holds_within_bound_then_expires_with_notice_naming_hold() {
    let seat = calm_fixture("osexchange", true);
    let rig = &seat.rig;
    queue(&seat, DESTINATION);
    seat.append(&format!(
        r#"{{"ts":"{}","actor":"console:local","action":"ask","target":"{}","target_slot":"main","target_session":"{}","target_session_id":"{SESSION}","target_session_uuid":"{SESSION}","target_server":"{}","target_pane":"{}","ref":"{OWNER_ASK}","summary":"Wait for this answer"}}"#,
        Timestamp::now(),
        seat.name,
        rig.session,
        rig.sock.display(),
        rig.main_pane,
    ));
    assert!(
        ae::requests::states(rig.events().as_bytes())
            .iter()
            .any(|request| {
                request.id == OWNER_ASK.as_bytes()
                    && request.status == ae::requests::Status::Pending
            }),
        "fixture must record a pending exchange"
    );

    let req_id = age_request(rig, 1700);
    assert_held_within_bound(&seat, true, &[]);
    assert_list_shows_pending(rig, seat.name, DESTINATION);

    age_request(rig, 1800);
    watch_expired_with_notice(
        &seat,
        &req_id,
        &[
            "request",
            "exchange",
            "in flight",
            "ask",
            "ae-20260925t100000z-deadbeef",
        ],
    );
}

#[test]
fn orchself_busy_seat_holds_within_bound_expires_quietly_while_busy_then_notifies_when_idle() {
    let seat = calm_fixture("osbusy", true);
    let rig = &seat.rig;
    rig.mark_busy(&rig.main_pane);
    queue(&seat, DESTINATION);

    let req_id = age_request(rig, 1700);
    assert_held_within_bound(&seat, false, &[]);
    assert_list_shows_pending(rig, seat.name, DESTINATION);

    age_request(rig, 1800);
    watch_non_idle_expiration_then_notice(&seat, &req_id, &["idle", "busy", "turn", "frame"], &[]);
}

#[test]
fn orchself_unknown_frame_holds_within_bound_expires_quietly_then_notifies_when_idle() {
    let rig = Rig::new("osunknown");
    let config_path = rig.scratch.join("config");
    let config = fs::read_to_string(&config_path).expect("fixture config");
    let mut profiles = String::new();
    for line in config.lines() {
        if let Some(command) = line.strip_prefix("fake-claude-a = ") {
            let command = command.trim_matches('"');
            writeln!(profiles, "fake-claude-a = \"{command} --model opus\"")
                .expect("source profile");
        } else if let Some(command) = line.strip_prefix("fake-claude-b = ") {
            let command = command.trim_matches('"');
            writeln!(profiles, "fake-claude-b = \"{command} --model sonnet\"")
                .expect("destination profile");
        } else {
            writeln!(profiles, "{line}").expect("fixture config line");
        }
    }
    fs::write(&config_path, profiles).expect("explicitly different model pins");
    let script = rig.scratch.join("claude.pl");
    let body = fs::read_to_string(&script).expect("Claude fixture");
    assert!(body.contains("if ($busy) {"), "{body}");
    fs::write(
        &script,
        body.replacen(
            "if ($busy) {",
            "if ($busy) { print \"initializing workspace...\\r\\n\"; drawn(\"initializing workspace\"); return; } if (0) {",
            1,
        ),
    )
    .expect("unknown frame fixture");
    let seat = SeatRig::with_rig(rig, true, DESTINATION);
    configure_from(&seat.rig, "off", "fake-claude-a", "fake-claude");
    quota(&seat.rig.scratch.join("home-a"), 2);
    let rig = &seat.rig;
    queue(&seat, DESTINATION);
    fs::write(rig.scratch.join("__BUSY__"), "").expect("set unknown-frame marker");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if rig
            .capture(&rig.main_pane)
            .contains("initializing workspace")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        rig.capture(&rig.main_pane)
            .contains("initializing workspace"),
        "pane did not draw unknown frame: {}",
        rig.capture(&rig.main_pane)
    );

    // Keep the fleet overview attempt on the unknown frame, but shorten its
    // send defer for both daemons.
    let extra_env = &[("AE_SEND_DEFER_SEC", "1")];
    let req_id = age_request(rig, 1700);
    assert_held_within_bound(&seat, false, extra_env);

    age_request(rig, 1800);
    watch_non_idle_expiration_then_notice(&seat, &req_id, &["idle", "unknown", "frame"], extra_env);
}

#[test]
fn orchself_input_grace_and_auto_move_hold_within_bound_and_expire_past_bound() {
    let grace_seat = calm_fixture("osgrace", true);
    attach_viewer(&grace_seat.rig);
    let (ok, clients) = grace_seat.rig.tmux(&[
        "list-clients",
        "-t",
        &format!("={}", grace_seat.rig.session),
        "-F",
        "#{pane_id}|#{client_activity}",
    ]);
    assert!(ok, "{clients}");
    let active = clients.lines().any(|row| {
        let Some((pane, ts)) = row.split_once('|') else {
            return false;
        };
        pane == grace_seat.rig.main_pane
            && ts
                .trim()
                .parse::<i64>()
                .is_ok_and(|epoch| (Timestamp::now().epoch() - epoch).abs() < 30)
    });
    assert!(
        active,
        "attached viewer must record fresh client_activity: {clients}"
    );
    queue(&grace_seat, DESTINATION);
    let grace_id = age_request(&grace_seat.rig, 1700);
    assert_held_within_bound(&grace_seat, true, &[]);
    age_request(&grace_seat.rig, 1800);
    watch_expired_with_notice(&grace_seat, &grace_id, &["grace", "input", "typed"]);

    let auto_seat = calm_fixture("osauto", true);
    queue(&auto_seat, DESTINATION);
    let auto_ts = Timestamp::from_epoch(Timestamp::now().epoch() - 1);
    for (action, extra) in [
        (
            "auto-reseat-headroom",
            r#","summary":"headroom 96% weekly_all 7d""#.to_owned(),
        ),
        (
            ae::autoreseat::ATTEMPT_ACTION,
            format!(r#","ref":"{auto_ts}""#),
        ),
    ] {
        auto_seat.append(&format!(
            r#"{{"ts":"{auto_ts}","actor":"watchdog","action":"{action}","target":"{}","target_slot":"main","target_session":"{}"{extra}}}"#,
            auto_seat.name, auto_seat.rig.session,
        ));
    }
    let auto_id = age_request(&auto_seat.rig, 1700);
    assert_held_within_bound(&auto_seat, true, &[]);
    age_request(&auto_seat.rig, 1800);
    watch_expired_with_notice(&auto_seat, &auto_id, &["auto", "in flight", "in-flight"]);
}

#[test]
fn orchself_claimed_attempt_still_recovers_at_180_seconds() {
    let seat = calm_fixture("osattempt180", true);
    let rig = &seat.rig;
    queue(&seat, DESTINATION);
    let raw = fs::read(rig.dir.join(REQUEST)).expect("queued request");
    let req = ae::reseat::request::parse(&raw).expect("valid queued request");
    fs::rename(
        rig.dir.join(REQUEST),
        rig.dir.join(ae::reseat::request::CLAIMED),
    )
    .expect("claim request");
    let opened = Timestamp::from_epoch(Timestamp::now().epoch() - 160);
    seat.append(&format!(
        r#"{{"ts":"{opened}","actor":"watchdog","action":"{SELF_ATTEMPT}","target":"{}","target_slot":"main","target_session":"{}","ref":"{}","summary":"from fake-claude-a to {DESTINATION}"}}"#,
        seat.name, rig.session, req.id,
    ));

    watch(&seat, cycles(rig, 3));
    assert!(
        rig.dir.join(ae::reseat::request::CLAIMED).is_file(),
        "open attempt below 180 s must remain claimed: {}",
        rig.events()
    );
    assert!(seat.records(FAILED).is_empty(), "{}", rig.events());
    assert!(seat.records(NOTICE).is_empty(), "{}", rig.events());
    still_source(&seat);

    let overdue = Timestamp::from_epoch(Timestamp::now().epoch() - 180);
    let events_path = rig.dir.join("events.jsonl");
    let events_raw = fs::read_to_string(&events_path).expect("journal");
    let old_ts = format!("\"ts\":\"{opened}\"");
    let new_ts = format!("\"ts\":\"{overdue}\"");
    let mut replaced = 0_usize;
    let mut rewritten = String::new();
    for line in events_raw.lines() {
        if let Ok(event) = Event::parse_line(line)
            && event.action == SELF_ATTEMPT
            && event.reference.as_deref() == Some(req.id.as_str())
        {
            assert!(line.contains(&old_ts), "{line}");
            rewritten.push_str(&line.replacen(&old_ts, &new_ts, 1));
            replaced += 1;
        } else {
            rewritten.push_str(line);
        }
        rewritten.push('\n');
    }
    assert_eq!(replaced, 1, "one attempt record rewritten");
    fs::write(&events_path, rewritten).expect("write overdue attempt");

    let after_notice = std::cell::OnceCell::new();
    watch(&seat, || {
        let settled = seat.records(FAILED).len() == 1
            && !rig.dir.join(ae::reseat::request::CLAIMED).exists()
            && seat.records(NOTICE).len() == 1
            && !rig.received().is_empty();
        settled && after_notice.get_or_init(|| cycles(rig, 2))()
    });
    let failed = seat.records(FAILED);
    assert_eq!(failed.len(), 1, "{}", rig.events());
    assert_eq!(failed[0].reference.as_deref(), Some(req.id.as_str()));
    assert!(
        rig.received().to_ascii_lowercase().contains("failed"),
        "{}",
        rig.received()
    );
    still_source(&seat);
}

fn seat_brief(rig: &Rig, name: &str) -> String {
    let out = super::super::super::cli::ae()
        .env("HOME", rig.scratch.join("home"))
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.sock)
        .env("AE_NO_AUTOSTART", "1")
        .args(["brief", &rig.session, "--seat", name])
        .output()
        .expect("ae brief --seat should run");
    assert_eq!(
        out.status.code(),
        Some(0),
        "ae brief --seat failed: out={} err={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("UTF-8")
}

#[test]
fn orchself_unknown_frame_expiration_surfaces_in_seat_brief_before_notice() {
    let rig = Rig::new("osunknownbrief");
    let config_path = rig.scratch.join("config");
    let config = fs::read_to_string(&config_path).expect("fixture config");
    let mut profiles = String::new();
    for line in config.lines() {
        if let Some(command) = line.strip_prefix("fake-claude-a = ") {
            let command = command.trim_matches('"');
            writeln!(profiles, "fake-claude-a = \"{command} --model opus\"")
                .expect("source profile");
        } else if let Some(command) = line.strip_prefix("fake-claude-b = ") {
            let command = command.trim_matches('"');
            writeln!(profiles, "fake-claude-b = \"{command} --model sonnet\"")
                .expect("destination profile");
        } else {
            writeln!(profiles, "{line}").expect("fixture config line");
        }
    }
    fs::write(&config_path, profiles).expect("explicitly different model pins");
    let script = rig.scratch.join("claude.pl");
    let body = fs::read_to_string(&script).expect("Claude fixture");
    assert!(body.contains("if ($busy) {"), "{body}");
    fs::write(
        &script,
        body.replacen(
            "if ($busy) {",
            "if ($busy) { print \"initializing workspace...\\r\\n\"; drawn(\"initializing workspace\"); return; } if (0) {",
            1,
        ),
    )
    .expect("unknown frame fixture");
    let seat = SeatRig::with_rig(rig, true, DESTINATION);
    configure_from(&seat.rig, "off", "fake-claude-a", "fake-claude");
    quota(&seat.rig.scratch.join("home-a"), 2);
    let rig = &seat.rig;

    let before_brief = seat_brief(rig, seat.name);
    let before_lower = before_brief.to_ascii_lowercase();
    assert!(
        !before_lower.contains("refus") && !before_lower.contains("expir"),
        "control brief must not mention a refused reseat before expiration:\n{before_brief}"
    );

    queue(&seat, DESTINATION);
    fs::write(rig.scratch.join("__BUSY__"), "").expect("set unknown-frame marker");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if rig
            .capture(&rig.main_pane)
            .contains("initializing workspace")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        rig.capture(&rig.main_pane)
            .contains("initializing workspace"),
        "pane did not draw unknown frame: {}",
        rig.capture(&rig.main_pane)
    );

    let req_id = age_request(rig, 1800);
    let settled_unknown = std::cell::OnceCell::new();
    watch_with_env(&seat, &[("AE_SEND_DEFER_SEC", "3")], || {
        let refused = seat.records(REFUSED).len() == 1 && !rig.dir.join(REQUEST).exists();
        refused && settled_unknown.get_or_init(|| cycles(rig, 2))()
    });
    assert!(
        seat.records(NOTICE).is_empty() && rig.received().is_empty(),
        "indefinitely unknown seat must not receive pane turn: {}",
        rig.events()
    );
    let refused = seat.records(REFUSED);
    assert_eq!(refused.len(), 1, "{}", rig.events());
    assert_eq!(refused[0].reference.as_deref(), Some(req_id.as_str()));
    still_source(&seat);

    let after_brief = seat_brief(rig, seat.name);
    assert_contains_any(&after_brief, &["reseat"], "seat brief self-reseat fallback");
    assert_contains_any(
        &after_brief,
        &["refus", "expir", "fail", "ended", "not run"],
        "seat brief terminal outcome",
    );
    assert_contains_any(
        &after_brief,
        &["idle", "unknown", "frame"],
        "seat brief hold reason",
    );
}

fn held_dialog_fixture(tag: &str) -> SeatRig {
    let rig = Rig::new(tag);
    let script = rig.scratch.join("claude.pl");
    let body = fs::read_to_string(&script).expect("external fake harness");
    let original = "    if ($frame) {\n        # The row directly";
    assert!(body.contains(original));
    let altered = body.replace(original, "    if ($frame && $busy) { print \"unrecognized self-reseat modal\\r\\n\"; drawn(\"unrecognized self-reseat modal\"); return; }\n    if ($frame) {\n        # The row directly");
    fs::write(script, altered).expect("the same tool draws an unknown modal on demand");
    fixture_on(rig, true)
}

fn held_dialog_unknown(seat: &SeatRig) {
    let rig = &seat.rig;
    fs::write(rig.scratch.join("__BUSY__"), "").expect("draw the modal");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if rig
            .capture(&rig.main_pane)
            .contains("unrecognized self-reseat modal")
        {
            break;
        }
        assert!(Instant::now() < deadline, "modal not drawn");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(rig.tmux(&["clear-history", "-t", &rig.main_pane]).0);
    assert_eq!(
        rig.capture(&rig.main_pane).trim(),
        "unrecognized self-reseat modal"
    );
    assert_eq!(
        ae::harness_state::classify(&rig.capture(&rig.main_pane), ae::tool::ToolKind::Claude),
        ae::harness_state::HarnessState::Unknown
    );
    still_source(seat);
}

fn held_dialog_watch(
    seat: &SeatRig,
) -> (
    super::super::super::cli::OwnedChild,
    super::super::super::watchdog_step::Stepper,
) {
    let rig = &seat.rig;
    link_send(rig);
    let (ok, pane) = rig.tmux(&[
        "new-window",
        "-d",
        "-t",
        &rig.session,
        "-P",
        "-F",
        "#{pane_id}",
        "exec sleep 120",
    ]);
    assert!(ok, "{pane}");
    let pane = pane.trim();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", pane, "@ae_agent", "_watchdog"])
            .0
    );
    let child = super::super::super::cli::ae()
        .arg(ae::cli::WATCHDOG_RUN)
        .arg(&rig.dir)
        .args([
            "--interval",
            "1",
            "--step-channel",
            "self-held-dialog",
            "--idle-nudge-secs",
            "0",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", rig.scratch.join("home"))
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", pane)
        .env_remove("AE_SENDER_OVERRIDE")
        .stdout(std::process::Stdio::null())
        .stderr(fs::File::create(rig.scratch.join("self-held.err")).expect("watchdog log"))
        .spawn()
        .expect("stepped self-reseat watchdog");
    let mut steps = super::super::super::watchdog_step::Stepper::new(&rig.sock, "self-held-dialog");
    steps.ready();
    steps.steps(3);
    (child, steps)
}

#[test]
fn dialoganswer_a_current_self_reseat_held_on_unknown_opens_on_the_first_reading() {
    let seat = held_dialog_fixture("selfhelddialog");
    let rig = &seat.rig;
    let (_wd, mut steps) = held_dialog_watch(&seat);
    queue(&seat, DESTINATION);
    let request = fs::read(rig.dir.join(REQUEST)).expect("the genuine queued request");
    held_dialog_unknown(&seat);
    assert!(seat.records("dialog-stuck").is_empty());
    steps.step();
    let rows = seat.records("dialog-stuck");
    assert_eq!(
        rows.len(),
        1,
        "first Unknown reading with a current self request"
    );
    // SHA256 of the single visible row "unrecognized self-reseat modal".
    let hash = "669af138930942055eaf1cfac1884bf5bb161b6415aa32ae24912b9520ed5989";
    let summary = rows[0].summary.as_deref().expect("opened episode metadata");
    assert!(summary.contains("cause=reseat-refused"), "{summary}");
    assert!(summary.contains(&format!("frame={hash}")), "{summary}");
    let episode = rows[0].reference.as_deref().expect("episode id");
    let owner = records(rig)
        .into_iter()
        .filter(|row| {
            row.action == "chat"
                && row.actor == "watchdog"
                && row.reference.as_deref() == Some(episode)
        })
        .collect::<Vec<_>>();
    assert_eq!(owner.len(), 1, "owner channel gets the early notice");
    assert_eq!(
        fs::read(rig.dir.join(REQUEST)).expect("request remains queued"),
        request
    );
    steps.steps(3);
    assert_eq!(
        seat.records("dialog-stuck").len(),
        1,
        "one episode despite continued hold"
    );
    assert_eq!(
        fs::read(rig.dir.join(REQUEST)).expect("still queued"),
        request
    );
    assert!(seat.records(REFUSED).is_empty());
    assert!(seat.records("self-reseat-attempt").is_empty());
    still_source(&seat);
}

#[test]
fn dialoganswer_an_unknown_hold_without_a_valid_current_self_request_cannot_open_early() {
    for tag in ["absent", "damaged", "stale", "claimed", "expired"] {
        let seat = held_dialog_fixture(&format!("selfheld-{tag}"));
        let rig = &seat.rig;
        let (_wd, mut steps) = held_dialog_watch(&seat);
        if tag != "absent" {
            queue(&seat, DESTINATION);
            let path = rig.dir.join(REQUEST);
            let body = fs::read_to_string(&path).expect("queued request");
            match tag {
                "damaged" => {
                    fs::write(path, format!("{body}\nunexpected\n")).expect("damaged request");
                }
                "stale" => fs::write(
                    path,
                    body.replace(
                        &format!("launch {CARRIED}"),
                        "launch d1410a01-2222-4222-8222-222222222222",
                    ),
                )
                .expect("other launch"),
                "claimed" => fs::rename(path, rig.dir.join("reseat-request.claimed"))
                    .expect("claimed request"),
                "expired" => {
                    age_request(rig, 1801);
                }
                _ => unreachable!(),
            }
        }
        held_dialog_unknown(&seat);
        steps.step();
        assert!(
            seat.records("dialog-stuck").is_empty(),
            "{tag}: one reading is not a typed current-request hold"
        );
    }
}

#[test]
fn neither_orchestrator_route_can_make_the_persons_choice() {
    let seat = fixture("orchpick", true);
    let rig = &seat.rig;
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let before = (rig.meta(), rig.launched());
    for name in [&*rig.session, "another"] {
        let out = rig.run_top(
            &rig.main_pane,
            &["reseat", name, seat.name, "--conversation", id],
        );
        assert_eq!(out.0, Some(2), "{out:?}");
        assert!(
            out.2.contains(&format!(
                "ae reseat {name} {} --conversation {id}",
                seat.name
            )),
            "{out:?}"
        );
        assert_eq!(before, (rig.meta(), rig.launched()));
        assert!(seat.records("reseat-request").is_empty());
    }
}

#[test]
fn a_slot_alone_cannot_cancel_the_queued_request() {
    let seat = fixture("oshalf", true);
    queue(&seat, DESTINATION);
    let rig = &seat.rig;
    let caller = rig.new_pane("worker.0", "");
    let path = rig.dir.join(REQUEST);
    let prior = fs::read(&path).unwrap_or_else(|why| panic!("queued request: {why}"));
    assert!(!prior.is_empty());
    let pid = rig.tool_pid(&rig.main_pane, "claude");
    assert!(pid.is_some());
    let before = (rig.meta(), rig.events(), rig.launched());
    let result = rig.run_top(&caller, &["reseat", &rig.session, seat.name, "--cancel"]);
    assert_eq!(result.0, Some(2), "{result:?}");
    assert!(
        result.2.contains("cannot prove it is the seat"),
        "{result:?}"
    );
    assert_eq!(
        fs::read(path).unwrap_or_else(|why| panic!("request still queued: {why}")),
        prior
    );
    assert_eq!(rig.tool_pid(&rig.main_pane, "claude"), pid);
    assert_eq!(before, (rig.meta(), rig.events(), rig.launched()));
}

#[path = "slim_queue_spec.rs"]
mod slim_queue_spec;

#[test]
fn orchself_requested_move_without_a_producer_witness_is_refused() {
    let seat = calm_fixture("osproof", true);
    let rig = &seat.rig;
    queue(&seat, DESTINATION);
    let request = fs::read(rig.dir.join(REQUEST)).expect("queued request");
    let id = ae::reseat::request::parse(&request).expect("request").id;
    let before = (rig.events(), rig.meta());
    let trigger = super::super::super::cli::ae()
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env("AE_SENDER_OVERRIDE", "watchdog")
        .env("_AE_EVENT_ACTION", SELF_ATTEMPT)
        .arg("_send")
        .arg(&rig.dir)
        .args([seat.name, "x"])
        .output()
        .expect("unwitnessed trigger");
    assert_eq!(trigger.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&trigger.stderr),
        "ae: send refused because the producer session could not be proved, so nothing was typed\n"
    );
    let leg = rig.run("_self-reseat", &["main", &id]);
    assert_eq!(leg.0, Some(1), "{leg:?}");
    assert_eq!(
        leg.2,
        "ae: self reseat refused because the session proof is missing\n"
    );
    assert_eq!((rig.events(), rig.meta()), before, "no seat work");
    assert_eq!(
        fs::read(rig.dir.join(REQUEST)).expect("still queued"),
        request
    );
    assert!(!rig.dir.join(ae::reseat::request::CLAIMED).is_file());
    still_source(&seat);
}
