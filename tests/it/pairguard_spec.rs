//! Independent acceptance for #305 part 2, brief + lead R1-R7 as oracle.
//! Authored before implementation; only the existing CLI and private Rig are driven.
//! Candidate/Move literals are deliberately absent: no new API is needed for base RED.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixtures inspect only their existing private Rig stores and server"
)]

use std::fmt::Write as _;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use ae::autoreseat::{ATTEMPT_ACTION, DONE_ACTION, HELD_ACTION, REFUSED_ACTION};
use ae::events::Event;
use ae::time::Timestamp;

use super::seat_relaunch::Rig;

const SLOT: &str = "spawned.0";
const NAME: &str = "slice-nav";

fn row(rig: &Rig, key: &str, value: &str) {
    let before = rig.meta();
    let prefix = format!("{key}=");
    let mut after = String::new();
    let mut seen = false;
    for line in before.lines() {
        if line.starts_with(&prefix) {
            assert!(!seen, "fixture never rewrites duplicate rows");
            seen = true;
            writeln!(after, "{key}={value}").expect("string");
        } else {
            writeln!(after, "{line}").expect("string");
        }
    }
    if !seen {
        writeln!(after, "{key}={value}").expect("string");
    }
    std::fs::write(rig.dir.join("meta"), after).expect("private meta");
}

fn command(rig: &Rig, tool: &str, account: &str, extra: &str) -> String {
    let account = if tool == "claude" {
        format!("CLAUDE_CONFIG_DIR={} ", rig.scratch.join(account).display())
    } else {
        String::new()
    };
    format!(
        "{account}{} {} {extra}",
        rig.scratch.join("tools").join(tool).display(),
        rig.scratch.join(format!("{tool}.pl")).display()
    )
}

fn configure(rig: &Rig, profiles: &[(&str, String)], candidates: &str, knobs: &str) {
    let path = rig.scratch.join("config");
    let base = std::fs::read_to_string(&path).expect("Rig config");
    let mut text = base
        .split("[workspace]")
        .next()
        .expect("profiles")
        .to_owned();
    for (name, command) in profiles {
        writeln!(text, "{name} = \"{command}\"").expect("string");
    }
    writeln!(
        text,
        "[workspace]\nmain = lead\nlayout = vertical\nauto_reseat = all\nauto_reseat_grace_secs = 0\n{knobs}\n[auto_reseat]\nsource = {candidates}"
    )
    .expect("string");
    std::fs::write(path, text).expect("private config");
}

fn profiles(rig: &Rig, peer_tool: &str, first_tool: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "source",
            command(rig, "claude", "home-source", "--pg source"),
        ),
        ("peer", command(rig, peer_tool, "home-peer", "--pg peer")),
        (
            "first",
            command(rig, first_tool, "home-first", "--pg first"),
        ),
        ("good", command(rig, "claude", "home-good", "--pg good")),
    ]
}

fn seat(rig: &Rig, slot: &str, name: &str, profile: &str, tool: &str, running: bool) -> String {
    for (key, value) in [("seat", name), ("profile", profile), ("agent_bin", tool)] {
        row(rig, &format!("{key}.{slot}"), value);
    }
    let pane = rig.new_pane(slot, name);
    assert!(
        rig.tmux(&[
            "respawn-pane",
            "-k",
            "-t",
            &pane,
            "env",
            "-u",
            "CLAUDE_CONFIG_DIR",
            "-u",
            "CODEX_HOME",
            &format!("HOME={}", rig.scratch.join("home").display()),
            &format!("AE_HOME={}", rig.scratch.display()),
            &format!("CONFIG_FILE={}", rig.scratch.join("config").display()),
            "/bin/sh",
        ])
        .0,
        "scratch shell environment before any harness starts"
    );
    if running {
        rig.start(&pane, slot, tool);
    }
    pane
}

fn peer(rig: &Rig, tool: &str) {
    seat(rig, "spawned.1", "slice", "peer", tool, false);
}

fn pressure(rig: &Rig, account: &str, used: f64) {
    let now = Timestamp::now();
    let dir = rig.scratch.join(account);
    std::fs::create_dir_all(&dir).expect("private quota dir");
    std::fs::write(
        dir.join(".claude.json"),
        format!(
            "{{\"cachedUsageUtilization\":{{\"fetchedAtMs\":{},\"utilization\":{{\"limits\":[{{\"kind\":\"weekly_all\",\"group\":\"weekly_all\",\"percent\":{used},\"resets_at\":\"{}\",\"scope\":null}}]}}}}}}",
            now.epoch() * 1000,
            Timestamp::from_epoch(now.epoch() + 86400)
        ),
    )
    .expect("private quota reading");
}

fn append(
    rig: &Rig,
    slot: &str,
    name: &str,
    action: &str,
    ts: Timestamp,
    reference: &str,
    summary: &str,
) {
    let mut text = rig.events();
    let reference = if reference.is_empty() {
        String::new()
    } else {
        format!(",\"ref\":\"{reference}\"")
    };
    let summary = if summary.is_empty() {
        String::new()
    } else {
        format!(",\"summary\":\"{summary}\"")
    };
    writeln!(
        text,
        "{{\"ts\":\"{ts}\",\"actor\":\"watchdog\",\"action\":\"{action}\",\"target\":\"{name}\",\"target_slot\":\"{slot}\",\"target_session\":\"{}\"{reference}{summary}}}",
        rig.session
    ).expect("string");
    std::fs::write(rig.dir.join("events.jsonl"), text).expect("private journal");
}

fn episode(rig: &Rig, slot: &str, name: &str, headroom: bool, attempt: bool) -> Timestamp {
    let key = Timestamp::from_epoch(Timestamp::now().epoch() - 60);
    append(
        rig,
        slot,
        name,
        if headroom {
            "auto-reseat-headroom"
        } else {
            "limit"
        },
        key,
        "",
        if headroom {
            "headroom 95% weekly_all 7d"
        } else {
            ""
        },
    );
    if attempt {
        append(
            rig,
            slot,
            name,
            ATTEMPT_ACTION,
            Timestamp::now(),
            &key.to_string(),
            "",
        );
    }
    key
}

fn core(rig: &Rig) -> super::cli::Runner {
    let mut cmd = super::cli::ae();
    cmd.env("HOME", rig.scratch.join("home"))
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("AE_SENDER_OVERRIDE");
    cmd
}

fn leg_command(rig: &Rig, slot: &str, key: Timestamp) -> super::cli::Runner {
    let mut cmd = core(rig);
    cmd.arg("_auto-reseat")
        .arg(&rig.dir)
        .args([slot, &key.to_string()]);
    cmd
}

fn leg(rig: &Rig, slot: &str, key: Timestamp) -> Output {
    leg_command(rig, slot, key)
        .output()
        .expect("real leg entry")
}

// Reject a published wrong choice immediately; a fake adapter that has no
// composer must not turn a wrong-choice assertion into a readiness timeout.
fn moved(rig: &Rig, slot: &str, key: Timestamp, expected: &str) -> Output {
    let mut child = leg_command(rig, slot, key)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("real leg child");
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let published = rig.meta_row(&format!("profile.{slot}"));
        if published != "source" {
            assert_eq!(
                published,
                expected,
                "published destination: {}",
                rig.events()
            );
            break;
        }
        if child.try_wait().expect("child status").is_some() {
            break;
        }
        assert!(
            Instant::now() < until,
            "destination not published: {}",
            rig.events()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let output = child.wait_with_output().expect("leg ending");
    assert_eq!(
        rig.meta_row(&format!("profile.{slot}")),
        expected,
        "{}",
        rig.events()
    );
    output
}

fn records(rig: &Rig) -> Vec<Event> {
    rig.complete_events()
        .lines()
        .map(|line| Event::parse_line(line).expect("valid event"))
        .collect()
}

fn of(rig: &Rig, action: &str) -> Vec<Event> {
    records(rig)
        .into_iter()
        .filter(|e| e.action == action)
        .collect()
}

fn chats(rig: &Rig) -> Vec<String> {
    of(rig, "chat")
        .into_iter()
        .filter_map(|e| e.summary)
        .collect()
}

fn pair_refusal(rig: &Rig, before: &str, seat_name: &str, peer_name: &str, unproven: bool) {
    assert_eq!(rig.meta(), before, "a held pair publishes no seat change");
    assert!(of(rig, DONE_ACTION).is_empty());
    assert!(
        of(rig, "reseat").is_empty(),
        "hold must precede any stop or move record"
    );
    let refusal = of(rig, REFUSED_ACTION);
    assert_eq!(refusal.len(), 1, "{}", rig.events());
    let why = refusal[0].summary.as_deref().expect("refusal reason");
    assert!(why.starts_with("pair-provider:"), "{why}");
    let said = chats(rig);
    assert_eq!(said.len(), 1, "one told/chat line per outcome: {said:?}");
    assert!(
        said[0].contains(seat_name) && said[0].contains(peer_name),
        "{said:?}"
    );
    assert!(
        said[0].contains("Anthropic"),
        "seat provider must be named: {said:?}"
    );
    if unproven {
        assert!(
            said[0].contains("unproven") || said[0].contains("ambiguous"),
            "{said:?}"
        );
    }
    assert!(said[0].chars().count() <= ae::autoreseat::NOTICE_CHARS);
}

#[test]
fn headroom_skips_the_partners_provider_for_a_usable_diverse_destination() {
    let rig = Rig::new("pgprefer");
    configure(&rig, &profiles(&rig, "codex", "codex"), "first, good", "");
    pressure(&rig, "home-source", 95.0);
    seat(&rig, SLOT, NAME, "source", "claude", true);
    peer(&rig, "codex");
    let key = episode(&rig, SLOT, NAME, true, true);
    let result = moved(&rig, SLOT, key, "good");
    assert_eq!(
        rig.meta_row("profile.spawned.0"),
        "good",
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(of(&rig, DONE_ACTION).len(), 1, "{}", rig.events());
}

#[test]
fn headroom_holds_the_running_seat_and_names_both_providers() {
    let rig = Rig::new("pghold");
    configure(&rig, &profiles(&rig, "codex", "codex"), "first", "");
    pressure(&rig, "home-source", 95.0);
    let pane = seat(&rig, SLOT, NAME, "source", "claude", true);
    peer(&rig, "codex");
    let key = episode(&rig, SLOT, NAME, true, true);
    let before = rig.meta();
    let pid = rig.tool_pid(&pane, "claude").expect("running source");
    leg(&rig, SLOT, key);
    pair_refusal(&rig, &before, NAME, "slice", false);
    assert_eq!(
        rig.tool_pid(&pane, "claude"),
        Some(pid),
        "same running process survives hold"
    );
}

#[test]
fn drawn_vendor_limit_does_not_waive_pair_diversity() {
    let rig = Rig::new("pglimit");
    configure(&rig, &profiles(&rig, "codex", "codex"), "first", "");
    let pane = seat(&rig, SLOT, NAME, "source", "claude", true);
    peer(&rig, "codex");
    rig.mark_limited(&pane);
    let key = episode(&rig, SLOT, NAME, false, true);
    let before = rig.meta();
    leg(&rig, SLOT, key);
    pair_refusal(&rig, &before, NAME, "slice", false);
    let prior = rig.events();
    leg(&rig, SLOT, key);
    assert_eq!(
        rig.events(),
        prior,
        "closed attempt cannot retell or reclose"
    );
    // Backdate the REAL completed round, preserving ordering and reference identity.
    let mut old = String::new();
    for line in prior.lines() {
        let event = Event::parse_line(line).expect("first-round event");
        writeln!(
            old,
            "{}",
            line.replace(
                &format!("\"ts\":\"{}\"", event.ts),
                &format!(
                    "\"ts\":\"{}\"",
                    Timestamp::from_epoch(event.ts.epoch() - 2000)
                ),
            )
        )
        .expect("string");
    }
    old = old.replace(
        &key.to_string(),
        &Timestamp::from_epoch(key.epoch() - 2000).to_string(),
    );
    std::fs::write(rig.dir.join("events.jsonl"), old).expect("prior completed round");
    core(&rig)
        .args([&format!("@{}", rig.session), "send", NAME, "auto reseat"])
        .env("AE_SENDER_OVERRIDE", "watchdog")
        .env("_AE_EVENT_ACTION", ATTEMPT_ACTION)
        .output()
        .expect("retry trigger after the cooldown");
    assert_eq!(
        of(&rig, REFUSED_ACTION).len(),
        2,
        "one later refusal round: {}",
        rig.events()
    );
    assert_eq!(
        chats(&rig).len(),
        1,
        "same key and reason must not be told twice: {}",
        rig.events()
    );
}

#[test]
fn urgent_exhausted_resume_does_not_waive_pair_diversity() {
    let rig = Rig::new("pgurgent");
    configure(
        &rig,
        &profiles(&rig, "codex", "codex"),
        "first",
        "auto_reseat_at = off",
    );
    pressure(&rig, "home-source", 100.0);
    seat(&rig, SLOT, NAME, "source", "claude", true);
    peer(&rig, "codex");
    let key = episode(&rig, SLOT, NAME, true, true);
    row(&rig, "started", &(key.epoch() - 1).to_string());
    row(&rig, "launch_settled", &(key.epoch() - 1).to_string());
    let before = rig.meta();
    leg(&rig, SLOT, key);
    pair_refusal(&rig, &before, NAME, "slice", false);
}

#[test]
fn mutable_unknown_or_adapter_disagreeing_partners_never_prove_diversity() {
    for (tag, profile_tool, recorded_tool) in [
        ("pgoc", "opencode", "opencode"),
        ("pgagy", "agy", "agy"),
        ("pgdrift", "codex", "claude"),
    ] {
        let rig = Rig::new(tag);
        let mut entries = profiles(&rig, profile_tool, "claude");
        if profile_tool == "agy" {
            entries[1].1.push_str(" --model gemini-4-argon");
        }
        configure(&rig, &entries, "first", "");
        seat(&rig, SLOT, NAME, "source", "claude", false);
        peer(&rig, profile_tool);
        row(&rig, "agent_bin.spawned.1", recorded_tool);
        let key = episode(&rig, SLOT, NAME, false, true);
        let before = rig.meta();
        leg(&rig, SLOT, key);
        pair_refusal(&rig, &before, NAME, "slice", true);
    }
}

#[test]
fn an_unknown_destination_is_skipped_even_before_a_declared_known_destination() {
    for (tag, unknown) in [("pgdestoc", "opencode"), ("pgdestagy", "agy")] {
        let rig = Rig::new(tag);
        configure(&rig, &profiles(&rig, "codex", unknown), "first, good", "");
        seat(&rig, SLOT, NAME, "source", "claude", false);
        peer(&rig, "codex");
        let key = episode(&rig, SLOT, NAME, false, true);
        moved(&rig, SLOT, key, "good");
        assert_eq!(
            rig.meta_row("profile.spawned.0"),
            "good",
            "{}",
            rig.events()
        );
    }
}

#[test]
fn all_three_members_of_a_suffix_chain_hold_as_ambiguous() {
    for moving in 0..3 {
        let rig = Rig::new(&format!("pgchain{moving}"));
        configure(&rig, &profiles(&rig, "codex", "claude"), "first", "");
        let names = ["x", "x-nav", "x-nav-nav"];
        for (index, name) in names.iter().enumerate() {
            seat(
                &rig,
                &format!("spawned.{index}"),
                name,
                "source",
                "claude",
                false,
            );
        }
        let slot = format!("spawned.{moving}");
        let key = episode(&rig, &slot, names[moving], false, true);
        let before = rig.meta();
        leg(&rig, &slot, key);
        pair_refusal(&rig, &before, names[moving], "ambiguous", true);
    }
}

#[test]
fn lead_pair_slots_override_a_name_that_would_suggest_another_partner() {
    let rig = Rig::new("pglead");
    configure(&rig, &profiles(&rig, "codex", "codex"), "first", "");
    row(&rig, "layout", "lead-pair");
    row(&rig, "profile.main", "peer");
    row(&rig, "agent_bin.main", "codex");
    seat(&rig, "worker.0", NAME, "source", "claude", false);
    seat(&rig, "spawned.1", "slice", "fake-codex", "codex", false);
    let key = episode(&rig, "worker.0", NAME, false, true);
    let before = rig.meta();
    leg(&rig, "worker.0", key);
    pair_refusal(&rig, &before, NAME, "lead", false);
}

#[test]
fn current_partner_profile_and_recorded_client_control_the_guard() {
    for (tag, override_client) in [("pgcurrent", false), ("pgclient", true)] {
        let rig = Rig::new(tag);
        configure(&rig, &profiles(&rig, "claude", "codex"), "first", "");
        seat(&rig, SLOT, NAME, "source", "claude", false);
        peer(&rig, "claude");
        if override_client {
            let path = rig.scratch.join("config");
            let mut text = std::fs::read_to_string(&path).expect("config");
            writeln!(
                text,
                "[clients]\nother = \"{}\"",
                rig.scratch.join("tools/codex").display()
            )
            .expect("string");
            std::fs::write(path, text).expect("client override");
            row(&rig, "client.spawned.1", "other");
        } else {
            row(&rig, "profile.spawned.1", "first");
        }
        row(&rig, "agent_bin.spawned.1", "codex");
        let key = episode(&rig, SLOT, NAME, false, true);
        let before = rig.meta();
        leg(&rig, SLOT, key);
        pair_refusal(&rig, &before, NAME, "slice", false);
    }
}

fn barrier(rig: &Rig, key: &str) -> std::path::PathBuf {
    let dir = rig.scratch.join("read-gate");
    std::fs::create_dir_all(&dir).expect("private barrier");
    std::fs::write(dir.join(key), "").expect("arm existing read door");
    dir
}

fn wait_barrier(rig: &Rig, dir: &std::path::Path, key: &str, child: &mut super::cli::OwnedChild) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if std::fs::read_to_string(dir.join("trace"))
            .unwrap_or_default()
            .lines()
            .any(|line| line == format!("held {key}"))
        {
            return;
        }
        assert!(
            child.try_wait().expect("child status").is_none(),
            "required deterministic barrier was never reached: {}",
            rig.events()
        );
        assert!(
            Instant::now() < until,
            "barrier {key} not reached: {}",
            rig.events()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn partner_change_after_choice_is_refused_before_any_running_tool_is_stopped() {
    let rig = Rig::new("pgrace");
    // R7 lets this initially collapsed pair choose a diverse destination.
    // The peer follows onto that destination before the lifecycle proof.
    configure(&rig, &profiles(&rig, "claude", "codex"), "first", "");
    let pane = seat(&rig, SLOT, NAME, "source", "claude", true);
    peer(&rig, "claude");
    let key = episode(&rig, SLOT, NAME, false, true);
    let gate = barrier(&rig, "@auto-reseat-pair");
    let mut child = leg_command(&rig, SLOT, key)
        .env("AE_TEST_APP_READ_GATE", &gate)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("real leg child");
    wait_barrier(&rig, &gate, "@auto-reseat-pair", &mut child);
    let pid = rig.tool_pid(&pane, "claude").expect("running old source");
    row(&rig, "profile.spawned.1", "first");
    row(&rig, "agent_bin.spawned.1", "codex");
    let before = rig.meta();
    std::fs::remove_file(gate.join("@auto-reseat-pair")).expect("release choice barrier");
    child.wait_with_output().expect("leg ending");
    assert_eq!(rig.meta(), before);
    assert_eq!(rig.tool_pid(&pane, "claude"), Some(pid));
    assert!(of(&rig, "reseat").is_empty());
    assert!(of(&rig, DONE_ACTION).is_empty());
    assert!(
        of(&rig, HELD_ACTION).iter().any(|e| e
            .summary
            .as_deref()
            .is_some_and(|s| s.starts_with("pair-changed:"))),
        "{}",
        rig.events()
    );
}

#[test]
fn a_post_move_provider_collapse_is_named_once_on_the_human_channel() {
    let rig = Rig::new("pgpost");
    configure(&rig, &profiles(&rig, "codex", "claude"), "first", "");
    seat(&rig, SLOT, NAME, "source", "claude", false);
    peer(&rig, "codex");
    let key = episode(&rig, SLOT, NAME, false, true);
    let gate = barrier(&rig, "@auto-reseat-after");
    let mut child = leg_command(&rig, SLOT, key)
        .env("AE_TEST_APP_READ_GATE", &gate)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("real leg child");
    wait_barrier(&rig, &gate, "@auto-reseat-after", &mut child);
    assert_eq!(
        rig.meta_row("profile.spawned.0"),
        "first",
        "move must already be published"
    );
    row(&rig, "profile.spawned.1", "good");
    row(&rig, "agent_bin.spawned.1", "claude");
    std::fs::remove_file(gate.join("@auto-reseat-after")).expect("release post-move barrier");
    child.wait_with_output().expect("leg ending");
    let said: Vec<_> = chats(&rig)
        .into_iter()
        .filter(|s| s.starts_with("auto reseat: pair-provider collapse:"))
        .collect();
    assert_eq!(said.len(), 1, "{}", rig.events());
    assert!(
        said[0].contains(NAME) && said[0].contains("slice") && said[0].contains("Anthropic"),
        "{said:?}"
    );
    assert!(said[0].chars().count() <= ae::autoreseat::NOTICE_CHARS);
}

#[test]
fn trigger_observes_the_partners_in_flight_attempt_without_writing_another() {
    let rig = Rig::new("pgflight");
    configure(&rig, &profiles(&rig, "codex", "claude"), "first", "");
    let pane = seat(&rig, SLOT, NAME, "source", "claude", true);
    peer(&rig, "codex");
    rig.mark_limited(&pane);
    episode(&rig, SLOT, NAME, false, false);
    episode(&rig, "spawned.1", "slice", false, true);
    let before = rig.events();
    core(&rig)
        .args([&format!("@{}", rig.session), "send", NAME, "auto reseat"])
        .env("AE_SENDER_OVERRIDE", "watchdog")
        .env("_AE_EVENT_ACTION", ATTEMPT_ACTION)
        .output()
        .expect("real trigger");
    assert_eq!(
        rig.events(),
        before,
        "partner in flight declines before journaling"
    );
}

#[test]
fn unpaired_refusal_retains_exact_base_journal_and_notice_bytes() {
    let rig = Rig::new("pgbase");
    configure(
        &rig,
        &profiles(&rig, "codex", "claude"),
        "missing, first",
        "",
    );
    pressure(&rig, "home-first", 100.0);
    seat(&rig, SLOT, "solo", "source", "claude", false);
    let key = episode(&rig, SLOT, "solo", false, true);
    leg(&rig, SLOT, key);
    let result = of(&rig, REFUSED_ACTION);
    assert_eq!(result.len(), 1, "{}", rig.events());
    assert_eq!(
        result[0].reference.as_deref(),
        Some(key.to_string().as_str())
    );
    assert_eq!(
        result[0].summary.as_deref(),
        Some(
            "no-candidate: refused: no usable candidate: missing (not configured here), first (exhausted)"
        )
    );
    assert_eq!(
        chats(&rig),
        vec![format!(
            "auto reseat: no-candidate: solo not moved — refused: no usable candidate: missing (not configured here), first (exhausted). Next: move it by hand (ae reseat {} solo --using <profile>) or wait for the reset.",
            rig.session
        )]
    );
    // Base-captured wire bytes: normalize only nondeterministic time and session
    // identity. Keep field order, schema, routing, punctuation and notice bytes.
    // The chat row names the ending that it tells, so that the owner hears of it
    // once: seat and episode stay literal, only its time and text hash vary.
    let mut wire = String::new();
    for line in rig.events().lines() {
        let event = Event::parse_line(line).expect("base journal event");
        if event.action == REFUSED_ACTION || event.action == "chat" {
            let mut line = line.replace(&format!("\"ts\":\"{}\"", event.ts), "\"ts\":\"$TIME\"");
            let about = event.reference.as_deref().unwrap_or_default();
            if let Some((_, end)) = about.split_once(&format!(":{key}:")) {
                let (time, hash) = end.rsplit_once(':').expect("a time and a hash");
                assert!(Timestamp::parse(time).is_some(), "the time: {line}");
                let is_number = hash.bytes().all(|byte| byte.is_ascii_digit());
                assert!(is_number && !hash.is_empty(), "the hash: {line}");
                line = line.replace(end, "$TIME:$HASH");
            }
            let line = line
                .replace(&key.to_string(), "$KEY")
                .replace(&rig.session, "$SESSION");
            writeln!(wire, "{line}").expect("string");
        }
    }
    assert_eq!(wire, include_str!("pairguard-unpaired.golden"));
}

#[test]
fn unpaired_declared_tiers_ties_and_exclusions_keep_base_expected_picks() {
    for (tag, first, second, expected) in [
        ("pgbasefresh", Some(20.0), None, "first"),
        ("pgbasebetter", Some(95.0), Some(20.0), "good"),
        ("pgbasetie", Some(20.0), Some(20.0), "first"),
        ("pgbasespent", Some(100.0), Some(20.0), "good"),
    ] {
        let rig = Rig::new(tag);
        configure(
            &rig,
            &profiles(&rig, "codex", "claude"),
            "missing, first, good",
            "",
        );
        if let Some(used) = first {
            pressure(&rig, "home-first", used);
        }
        if let Some(used) = second {
            pressure(&rig, "home-good", used);
        }
        seat(&rig, SLOT, "solo", "source", "claude", false);
        let key = episode(&rig, SLOT, "solo", false, true);
        leg(&rig, SLOT, key);
        assert_eq!(
            rig.meta_row("profile.spawned.0"),
            expected,
            "{tag}: {}",
            rig.events()
        );
        let done = of(&rig, DONE_ACTION);
        assert_eq!(done.len(), 1, "{}", rig.events());
        assert_eq!(done[0].reference.as_deref(), Some("source"));
        assert_eq!(
            done[0].summary.as_deref(),
            Some(format!("to {expected}, seeded").as_str())
        );
    }
}

#[test]
fn an_unrelated_duplicate_name_does_not_turn_a_solo_seat_into_a_pair() {
    let rig = Rig::new("pgdupneutral");
    configure(&rig, &profiles(&rig, "codex", "claude"), "first", "");
    seat(&rig, SLOT, "solo", "source", "claude", false);
    seat(&rig, "spawned.1", "other", "peer", "codex", false);
    seat(&rig, "spawned.2", "other", "peer", "codex", false);
    let key = episode(&rig, SLOT, "solo", false, true);
    leg(&rig, SLOT, key);
    assert_eq!(
        rig.meta_row("profile.spawned.0"),
        "first",
        "{}",
        rig.events()
    );
}

#[test]
fn manual_reseat_remains_available_when_it_collapses_a_pair() {
    let rig = Rig::new("pgmanual");
    configure(&rig, &profiles(&rig, "claude", "claude"), "first", "");
    seat(&rig, SLOT, NAME, "source", "claude", false);
    peer(&rig, "claude");
    let out = core(&rig)
        .args(["reseat", &rig.session, NAME, "--using", "first"])
        .output()
        .expect("manual reseat");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), "first");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("pair-provider"));
}

#[test]
fn paired_quota_only_failures_keep_the_existing_no_candidate_class() {
    let rig = Rig::new("pgquotaonly");
    configure(&rig, &profiles(&rig, "codex", "claude"), "first, good", "");
    pressure(&rig, "home-first", 100.0);
    pressure(&rig, "home-good", 100.0);
    seat(&rig, SLOT, NAME, "source", "claude", false);
    peer(&rig, "codex");
    let key = episode(&rig, SLOT, NAME, false, true);
    leg(&rig, SLOT, key);
    assert_eq!(
        of(&rig, REFUSED_ACTION)[0].summary.as_deref(),
        Some("no-candidate: refused: no usable candidate: first (exhausted), good (exhausted)")
    );
    assert!(of(&rig, DONE_ACTION).is_empty());
}

#[test]
fn diverse_candidates_still_obey_history_and_peer_account_latches() {
    for (tag, history) in [
        ("pghistory", "limit"),
        ("pgheadhistory", "headroom"),
        ("pglatched", "latched"),
    ] {
        let rig = Rig::new(tag);
        configure(&rig, &profiles(&rig, "codex", "claude"), "first, good", "");
        seat(&rig, SLOT, NAME, "source", "claude", false);
        peer(&rig, "codex");
        if history == "latched" {
            seat(&rig, "spawned.2", "blocked", "first", "claude", true);
            episode(&rig, "spawned.2", "blocked", false, false);
        } else {
            if history == "headroom" {
                let prior = Timestamp::from_epoch(Timestamp::now().epoch() - 150);
                append(
                    &rig,
                    SLOT,
                    NAME,
                    "auto-reseat-headroom",
                    prior,
                    "",
                    "headroom 95% weekly_all 7d",
                );
                append(
                    &rig,
                    SLOT,
                    NAME,
                    ATTEMPT_ACTION,
                    Timestamp::from_epoch(prior.epoch() + 1),
                    &prior.to_string(),
                    "",
                );
            }
            append(
                &rig,
                SLOT,
                NAME,
                DONE_ACTION,
                Timestamp::from_epoch(Timestamp::now().epoch() - 120),
                "first",
                "to source, seeded",
            );
        }
        let key = episode(&rig, SLOT, NAME, false, true);
        leg(&rig, SLOT, key);
        assert_eq!(
            rig.meta_row("profile.spawned.0"),
            "good",
            "{tag}: {}",
            rig.events()
        );
    }
}

#[test]
fn headroom_cannot_resurrect_a_diverse_candidate_without_headroom() {
    let rig = Rig::new("pgnoroom");
    configure(&rig, &profiles(&rig, "codex", "claude"), "first, good", "");
    pressure(&rig, "home-source", 95.0);
    pressure(&rig, "home-first", 96.0);
    seat(&rig, SLOT, NAME, "source", "claude", true);
    peer(&rig, "codex");
    let key = episode(&rig, SLOT, NAME, true, true);
    leg(&rig, SLOT, key);
    assert_eq!(
        rig.meta_row("profile.spawned.0"),
        "good",
        "{}",
        rig.events()
    );
}

#[test]
fn base_declared_priority_and_derived_provenance_remain_explicit_contracts() {
    for (tag, declared, expected, provenance) in [
        ("pgdeclared", "first", "first", ""),
        ("pgderived", "missing", "twin", ", derived twin"),
    ] {
        let rig = Rig::new(tag);
        let entries = vec![
            (
                "source",
                command(&rig, "claude", "home-source", "--pg family --model opus"),
            ),
            (
                "first",
                command(&rig, "claude", "home-first", "--pg declared --model opus"),
            ),
            (
                "twin",
                command(&rig, "claude", "home-twin", "--pg family --model opus"),
            ),
        ];
        configure(&rig, &entries, declared, "");
        pressure(&rig, "home-first", 95.0);
        pressure(&rig, "home-twin", 10.0);
        seat(&rig, SLOT, "solo", "source", "claude", true);
        row(&rig, "harness_session.spawned.0", "pending");
        let key = episode(&rig, SLOT, "solo", false, true);
        leg(&rig, SLOT, key);
        assert_eq!(
            rig.meta_row("profile.spawned.0"),
            expected,
            "{}",
            rig.events()
        );
        let done = of(&rig, DONE_ACTION);
        assert_eq!(done.len(), 1, "{}", rig.events());
        assert_eq!(
            done[0].summary.as_deref(),
            Some(format!("to {expected}{provenance}, seeded").as_str())
        );
    }
}

#[test]
fn a_diverse_derived_candidate_beats_a_collapsing_declared_candidate() {
    let rig = Rig::new("pgderivedpair");
    let entries = vec![
        (
            "source",
            command(&rig, "claude", "home-source", "--pg family --model opus"),
        ),
        ("first", command(&rig, "codex", "", "--pg declared")),
        (
            "twin",
            command(&rig, "claude", "home-twin", "--pg family --model opus"),
        ),
        ("peer", command(&rig, "codex", "", "--pg peer")),
    ];
    configure(&rig, &entries, "first", "");
    seat(&rig, SLOT, NAME, "source", "claude", true);
    row(&rig, "harness_session.spawned.0", "pending");
    peer(&rig, "codex");
    let key = episode(&rig, SLOT, NAME, false, true);
    moved(&rig, SLOT, key, "twin");
    assert_eq!(
        rig.meta_row("profile.spawned.0"),
        "twin",
        "{}",
        rig.events()
    );
    assert_eq!(
        of(&rig, DONE_ACTION)[0].summary.as_deref(),
        Some("to twin, derived twin, seeded")
    );
}

#[test]
fn long_pair_names_keep_the_class_both_identities_and_the_notice_bound() {
    let rig = Rig::new("pglong");
    configure(&rig, &profiles(&rig, "codex", "codex"), "first", "");
    let driver = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz";
    let nav = format!("{driver}-nav");
    seat(&rig, SLOT, &nav, "source", "claude", false);
    seat(&rig, "spawned.1", driver, "peer", "codex", false);
    let key = episode(&rig, SLOT, &nav, false, true);
    leg(&rig, SLOT, key);
    let said = chats(&rig);
    assert_eq!(said.len(), 1, "{}", rig.events());
    assert!(
        said[0].starts_with("auto reseat: pair-provider:"),
        "{said:?}"
    );
    assert!(
        said[0].contains(driver) && said[0].contains(&nav),
        "{said:?}"
    );
    assert!(said[0].chars().count() <= ae::autoreseat::NOTICE_CHARS);
}

#[test]
fn an_already_collapsed_proven_pair_may_move_and_names_that_it_stays_collapsed() {
    let rig = Rig::new("pgstays");
    configure(&rig, &profiles(&rig, "claude", "claude"), "first", "");
    seat(&rig, SLOT, NAME, "source", "claude", false);
    peer(&rig, "claude");
    let key = episode(&rig, SLOT, NAME, false, true);
    moved(&rig, SLOT, key, "first");
    let done = of(&rig, DONE_ACTION);
    assert_eq!(done.len(), 1, "{}", rig.events());
    assert!(
        done[0]
            .summary
            .as_deref()
            .is_some_and(|why| why.contains("pair-provider: pair stays on Anthropic")),
        "{}",
        rig.events()
    );
    let said = chats(&rig);
    assert_eq!(said.len(), 1, "no extra newly-collapsed notice: {said:?}");
    assert!(
        said[0].contains("pair-provider: pair stays on Anthropic"),
        "{said:?}"
    );
    assert!(!said[0].contains("pair-provider collapse"), "{said:?}");
    assert!(said[0].chars().count() <= ae::autoreseat::NOTICE_CHARS);
}

#[test]
fn an_unproven_source_never_gets_the_already_collapsed_exemption() {
    let rig = Rig::new("pgunprovensource");
    let mut entries = profiles(&rig, "claude", "claude");
    entries[0].1 = command(&rig, "opencode", "", "--pg source");
    configure(&rig, &entries, "first", "");
    seat(&rig, SLOT, NAME, "source", "opencode", false);
    peer(&rig, "claude");
    let key = episode(&rig, SLOT, NAME, false, true);
    let before = rig.meta();
    leg(&rig, SLOT, key);
    pair_refusal(&rig, &before, NAME, "slice", true);
}

const CHOICE_GATE: &str = "@auto-reseat-pair";

/// A running claude seat with no partner. `source` and `good` press the
/// threshold and may both move to `first`, which has room: neither pair, room
/// nor pressure can refuse the stale choice.
fn stale_rig(tag: &str) -> (Rig, String) {
    let rig = Rig::new(tag);
    let entries = profiles(&rig, "codex", "claude");
    configure(&rig, &entries, "first\ngood = first", "");
    pressure(&rig, "home-source", 95.0);
    pressure(&rig, "home-good", 95.0);
    pressure(&rig, "home-first", 10.0);
    row(&rig, "launch_id.spawned.0", "tok-source");
    let pane = seat(&rig, SLOT, NAME, "source", "claude", true);
    (rig, pane)
}

/// The seat's tool once the pane shows its idle frame, so no refusal can come
/// from a frame that is not drawn yet.
fn idle_pid(rig: &Rig, pane: &str) -> u32 {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(pid) = rig.tool_pid(pane, "claude")
            && rig.scratch.join(format!("drawn.{pid}")).exists()
            && rig.capture(pane).contains("done (0s)")
        {
            return pid;
        }
        assert!(Instant::now() < until, "no idle tool: {}", rig.events());
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The real manual command. The fake stores no conversation, so its file is
/// supplied: without it the next move is refused for a missing transcript.
fn choose(rig: &Rig, pane: &str, profile: &str) {
    let out = core(rig)
        .args(["reseat", &rig.session, NAME, "--using", profile])
        .output()
        .expect("manual reseat");
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "manual {profile}: {said}");
    assert_eq!(rig.meta_row("profile.spawned.0"), profile);
    idle_pid(rig, pane);
    let recorded = rig.meta_row("harness_session.spawned.0");
    let id = recorded.strip_prefix("claude:").unwrap_or(&recorded);
    if !id.is_empty() && id != "pending" {
        let store = std::path::PathBuf::from(rig.meta_row("config_home.spawned.0"))
            .join("projects")
            .join(ae::carry::project_key(&rig.scratch.join("work")));
        std::fs::create_dir_all(&store).expect("private store");
        std::fs::write(store.join(format!("{id}.jsonl")), "{\"type\":\"user\"}\n")
            .expect("private transcript");
    }
}

/// Let a real leg choose `first` for `source`, make the manual `hops` before
/// it takes the lifecycle lock, note the seat, and release the leg.
fn race(rig: &Rig, pane: &str, hops: &[&str]) -> (Timestamp, Vec<String>) {
    let key = episode(rig, SLOT, NAME, true, true);
    let gate = barrier(rig, CHOICE_GATE);
    let mut child = leg_command(rig, SLOT, key)
        .env("AE_TEST_APP_READ_GATE", &gate)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("real leg child");
    wait_barrier(rig, &gate, CHOICE_GATE, &mut child);
    for profile in hops {
        choose(rig, pane, profile);
    }
    let before = standing(rig, pane);
    std::fs::remove_file(gate.join(CHOICE_GATE)).expect("release choice barrier");
    child.wait_with_output().expect("leg ending");
    (key, before)
}

/// Every row of the seat, then its process, every tool start and every move.
fn standing(rig: &Rig, pane: &str) -> Vec<String> {
    let meta = rig.meta();
    let rows = meta.lines().filter(|line| line.contains(".spawned.0="));
    let mut all: Vec<String> = rows.map(ToOwned::to_owned).collect();
    all.push(format!("pid={}", idle_pid(rig, pane)));
    all.push(rig.launched());
    all.push(format!("moves={}", of(rig, "reseat").len()));
    all
}

fn stale_choice_leaves_the_winner_alone(tag: &str, hops: &[&str]) {
    let (rig, pane) = stale_rig(tag);
    let (key, winner) = race(&rig, &pane, hops);
    assert!(
        !winner.contains(&"launch_id.spawned.0=tok-source".to_owned()),
        "fixture: the winner is another launch: {winner:?}"
    );
    let events = rig.events();
    assert_eq!(
        rig.meta_row("profile.spawned.0"),
        hops[hops.len() - 1],
        "a choice made for the old launch moved the new one: {events}"
    );
    assert_eq!(standing(&rig, &pane), winner, "{events}");
    assert!(of(&rig, DONE_ACTION).is_empty(), "{events}");
    let mut ended = of(&rig, HELD_ACTION);
    ended.extend(of(&rig, REFUSED_ACTION));
    ended.retain(|e| e.reference == Some(key.to_string()));
    assert_eq!(ended.len(), 1, "one ending of the stale try: {events}");
}

#[test]
fn a_held_choice_moves_its_seat_when_nothing_changed() {
    let (rig, pane) = stale_rig("pgstill");
    race(&rig, &pane, &[]);
    let events = rig.events();
    assert_eq!(rig.meta_row("profile.spawned.0"), "first", "{events}");
    assert_eq!(of(&rig, DONE_ACTION).len(), 1, "{events}");
    assert!(rig.launched().contains("--pg first"), "{events}");
}

#[test]
fn the_seat_that_wins_the_race_may_itself_move_to_the_same_target() {
    let (rig, pane) = stale_rig("pgwinner");
    choose(&rig, &pane, "good");
    let key = Timestamp::now();
    let why = "headroom 95% weekly_all 7d";
    append(&rig, SLOT, NAME, "auto-reseat-headroom", key, "", why);
    let tried = key.to_string();
    append(&rig, SLOT, NAME, ATTEMPT_ACTION, key, &tried, "");
    leg(&rig, SLOT, key);
    let events = rig.events();
    assert_eq!(rig.meta_row("profile.spawned.0"), "first", "{events}");
    assert_eq!(of(&rig, DONE_ACTION).len(), 1, "{events}");
}

#[test]
fn a_choice_for_the_old_source_never_moves_a_seat_that_changed_profile() {
    stale_choice_leaves_the_winner_alone("pgstale", &["good"]);
}

#[test]
fn a_choice_for_an_old_launch_never_moves_a_seat_back_on_the_same_profile() {
    stale_choice_leaves_the_winner_alone("pgstaleback", &["good", "source"]);
}

/// One journal row as another writer appends it; `tail` is raw JSON members.
fn stray(rig: &Rig, actor: &str, action: &str, at: (&str, &str, &str), tail: &str) {
    let ts = Timestamp::now();
    let mut text = rig.events();
    write!(text, "{{\"ts\":\"{ts}\",\"actor\":\"{actor}\"").expect("string");
    for (key, value) in [
        ("action", action),
        ("target", at.0),
        ("target_slot", at.1),
        ("target_session", at.2),
    ] {
        if !value.is_empty() {
            write!(text, ",\"{key}\":\"{value}\"").expect("string");
        }
    }
    writeln!(text, "{tail}}}").expect("string");
    std::fs::write(rig.dir.join("events.jsonl"), text).expect("private journal");
}

fn headroom(rig: &Rig, events: &[Event]) -> ae::autoreseat::Episode {
    ae::autoreseat::headroom_episode(events, &rig.session, SLOT, NAME).expect("a standing episode")
}

/// Another attempt under `key`, in the very second of the newest seat launch:
/// only its place in the file says that it came later.
fn again(rig: &Rig, key: Timestamp) {
    let launches = of(rig, "seat-launch");
    let ts = launches.last().map_or_else(Timestamp::now, |e| e.ts);
    append(rig, SLOT, NAME, ATTEMPT_ACTION, ts, &key.to_string(), "");
}

/// A late leg of a changed seat stops, starts and carries nothing, its `count`th
/// hold gives the attempt back, and a replay of the same leg writes nothing.
fn spared(rig: &Rig, pane: &str, key: Timestamp, count: usize) {
    let (profile, winner) = (rig.meta_row("profile.spawned.0"), standing(rig, pane));
    leg(rig, SLOT, key);
    let events = rig.events();
    assert_eq!(rig.meta_row("profile.spawned.0"), profile, "{events}");
    assert_eq!(standing(rig, pane), winner, "{events}");
    assert!(!rig.scratch.join("home-first/projects").exists(), "carried");
    for action in [DONE_ACTION, REFUSED_ACTION, ae::autoreseat::FAILED_ACTION] {
        assert!(of(rig, action).is_empty(), "{action}: {events}");
    }
    let ended = of(rig, HELD_ACTION);
    assert_eq!(ended.len(), count, "one hold for each late leg: {events}");
    for hold in &ended {
        assert_eq!(hold.reference, Some(key.to_string()), "{events}");
        let why = hold.summary.as_deref().unwrap_or_default();
        let told = why.strip_prefix("seat-changed: ").unwrap_or_default();
        assert!(told.contains("seat changed after the finding"), "{why}");
    }
    let found = headroom(rig, &records(rig));
    assert_eq!((found.attempts, found.rounds), (0, 0), "refund: {events}");
    assert!(found.open.is_none() && found.terminal.is_none(), "{events}");
    leg(rig, SLOT, key);
    assert_eq!(rig.events(), events, "a replay writes nothing");
    assert_eq!(standing(rig, pane), winner, "{events}");
}

/// The leg moves the seat to `first`: the state itself is fit for a move.
fn admitted(rig: &Rig, key: Timestamp, holds: usize) {
    leg(rig, SLOT, key);
    let events = rig.events();
    assert_eq!(rig.meta_row("profile.spawned.0"), "first", "{events}");
    assert_eq!(of(rig, DONE_ACTION).len(), 1, "{events}");
    assert_eq!(of(rig, HELD_ACTION).len(), holds, "{events}");
}

fn late_leg_spares_the_winner(tag: &str, hops: &[&str]) {
    let (rig, pane) = stale_rig(tag);
    let key = episode(&rig, SLOT, NAME, true, true);
    for profile in hops {
        choose(&rig, &pane, profile);
    }
    assert_eq!(of(&rig, "seat-launch").len(), hops.len(), "fixture");
    spared(&rig, &pane, key, 1);
    again(&rig, key);
    admitted(&rig, key, 1);
}

#[test]
fn a_leg_that_starts_after_a_manual_move_never_moves_the_winner() {
    late_leg_spares_the_winner("pglate", &["good"]);
}

#[test]
fn a_leg_that_starts_after_a_move_and_a_return_never_moves_the_fresh_launch() {
    late_leg_spares_the_winner("pglateback", &["good", "source"]);
}

#[test]
fn two_late_legs_spend_no_attempt_and_leave_the_limit_episode_alone() {
    let (rig, pane) = stale_rig("pglatetwo");
    let key = episode(&rig, SLOT, NAME, true, true);
    let limit = Timestamp::from_epoch(key.epoch() - 1);
    append(&rig, SLOT, NAME, "limit", limit, "", "");
    for (hop, profile) in ["good", "source"].into_iter().enumerate() {
        if hop > 0 {
            again(&rig, key);
        }
        choose(&rig, &pane, profile);
        spared(&rig, &pane, key, hop + 1);
    }
    let mut events = records(&rig);
    let beside = ae::autoreseat::episode(&events, &rig.session, SLOT, NAME).expect("limit");
    assert_eq!((beside.key, beside.terminal), (limit, None));
    // The same journal with two ordinary holds has spent its attempts.
    for hold in events.iter_mut().filter(|e| e.action == HELD_ACTION) {
        hold.summary = Some("busy: held".to_owned());
    }
    let spent = headroom(&rig, &events).attempts;
    assert_eq!(spent, ae::autoreseat::MAX_ATTEMPTS);
    again(&rig, key);
    admitted(&rig, key, 2);
}

#[test]
fn only_the_watchdogs_own_attempt_for_this_seat_and_key_outdates_a_change() {
    let (rig, pane) = stale_rig("pglatefalse");
    let key = episode(&rig, SLOT, NAME, true, true);
    choose(&rig, &pane, "good");
    let own = rig.session.as_str();
    let older = Timestamp::from_epoch(key.epoch() - 1);
    for (actor, slot, session, reference) in [
        ("human", SLOT, own, key),
        ("watchdog", "spawned.9", own, key),
        ("watchdog", SLOT, "elsewhere", key),
        ("watchdog", SLOT, own, older),
    ] {
        let tail = format!(",\"ref\":\"{reference}\"");
        stray(&rig, actor, ATTEMPT_ACTION, (NAME, slot, session), &tail);
    }
    spared(&rig, &pane, key, 1);
}

#[test]
fn each_row_of_a_seat_change_alone_holds_a_late_leg() {
    let (rig, pane) = stale_rig("pglaterow");
    let key = episode(&rig, SLOT, NAME, true, false);
    let own = rig.session.as_str();
    let fact = ",\"seat_v\":1,\"seat_launch\":\"tok-0\",\"seat_prior_launch\":\"tok-source\",\"seat_tool\":\"claude\",\"seat_profile\":\"source\"";
    // A retire names the seat's former agent: only its slot ties it to the seat.
    for (turn, (actor, action, at, tail)) in [
        ("watchdog", "seat-launch", (NAME, SLOT, own), fact),
        ("lead", "reseat", (NAME, SLOT, ""), ""),
        ("human", "retire", ("earlier", SLOT, ""), ""),
    ]
    .into_iter()
    .enumerate()
    {
        again(&rig, key);
        stray(&rig, actor, action, at, tail);
        row(&rig, "launch_id.spawned.0", &format!("tok-{turn}"));
        spared(&rig, &pane, key, turn + 1);
    }
}

#[test]
fn rows_before_the_newest_attempt_or_of_other_seats_hold_no_leg() {
    let (rig, _pane) = stale_rig("pglateother");
    let key = episode(&rig, SLOT, NAME, true, true);
    let own = rig.session.as_str();
    stray(&rig, "human", "seat-launch", (NAME, SLOT, own), "");
    stray(&rig, "human", "reseat", (NAME, SLOT, ""), "");
    let (now, tried) = (Timestamp::now(), key.to_string());
    append(&rig, SLOT, NAME, HELD_ACTION, now, &tried, "busy: held");
    again(&rig, key);
    for (action, at) in [
        ("seat-launch", (NAME, "spawned.9", own)),
        ("seat-launch", (NAME, SLOT, "elsewhere")),
        ("reseat", (NAME, "spawned.9", "")),
        ("retire", (NAME, "spawned.9", "")),
        ("spawn", ("slice", "", "")),
    ] {
        stray(&rig, "human", action, at, "");
    }
    admitted(&rig, key, 1);
}

#[test]
fn a_late_leg_of_a_replaced_agent_leaves_the_new_agents_attempt_open() {
    let (rig, pane) = stale_rig("pglatespawn");
    let key = episode(&rig, SLOT, NAME, true, true);
    stray(&rig, "human", "spawn", (NAME, "", ""), "");
    let (now, why) = (Timestamp::now(), "headroom 95% weekly_all 7d");
    append(&rig, SLOT, NAME, "auto-reseat-headroom", now, "", why);
    again(&rig, now);
    let winner = standing(&rig, &pane);
    leg(&rig, SLOT, key);
    let events = rig.events();
    assert_eq!(standing(&rig, &pane), winner, "{events}");
    assert!(of(&rig, HELD_ACTION).is_empty(), "{events}");
    let found = headroom(&rig, &records(&rig));
    assert_eq!((found.key, found.terminal), (now, None), "{events}");
    assert!(found.open.is_some(), "{events}");
}
