//! Frozen #218 slice 2a acceptance: a historical reply never crosses a retired seat — neither to
//! the seat that replaced a retired asker nor from the seat that replaced a retired target. Real
//! `ask`, `retire` and `reply` helpers, private tmux, fixture-only agents.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixture setup reads scratch state and fails on setup errors"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::time::{Duration, Instant};

use super::renametell_routing_spec::{A, B, CEILING, Rig};

// The lowest free spawned slot, which a successor reuses.
const SLOT: &str = "spawned.0";
// Every spawned seat's receipt lives under this tag, whatever its session is called now.
const TAG: &str = "spawned";

/// The one refusal a reply prints when the request's `end` (`asker` or `target`) retired.
fn refused(id: &str, end: &str) -> String {
    format!("ae: reply {id} REFUSED — the request's {end} retired; NOTHING was typed.")
}

/// A spawned seat in its own window of `session`: the fake composer, the pane stamps and the
/// roster rows `run_retire` proves. Its receipt is `<agent>-<launch>` under [`TAG`], so a
/// same-name successor keeps its own.
fn seat(rig: &Rig, session: &str, agent: &str, launch: &str) -> String {
    seat_at(rig, session, SLOT, agent, launch)
}

/// [`seat`] at another spawned `slot`.
fn seat_at(rig: &Rig, session: &str, slot: &str, agent: &str, launch: &str) -> String {
    let command = composer_command(rig, &format!("{agent}-{launch}"));
    let target = format!("{session}:");
    let pane = rig
        .tmux(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &target,
            "-n",
            agent,
            &command,
        ])
        .trim()
        .to_owned();
    rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", slot]);
    rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", agent]);
    let meta = rig.dir(session).join("meta");
    let text = format!(
        "{}seat.{slot}={agent}\nprofile.{slot}=fake\nagent_bin.{slot}=claude\nharness_session.{slot}=pending\nlaunch_id.{slot}={launch}\npane.{slot}={pane}\n",
        fs::read_to_string(&meta).expect("session meta")
    );
    fs::write(&meta, text).expect("seat rows");
    composer(rig, &pane);
    pane
}

/// The fake composer's command line, writing its receipt `label` under [`TAG`].
fn composer_command(rig: &Rig, label: &str) -> String {
    let receipt = rig.receipt(TAG, label);
    let claude = rig.scratch.join("claude");
    format!("exec perl {} {}", claude.display(), receipt.display())
}

/// What a reseat does to the pane: the same pane and stamps, a new tool process (receipt `label`).
fn respawn(rig: &Rig, pane: &str, label: &str) {
    rig.tmux(&[
        "respawn-pane",
        "-k",
        "-t",
        pane,
        &composer_command(rig, label),
    ]);
    composer(rig, pane);
}

/// Wait until the fake composer in `pane` has drawn.
fn composer(rig: &Rig, pane: &str) {
    let deadline = Instant::now() + CEILING;
    while !rig
        .tmux(&["capture-pane", "-p", "-t", pane])
        .contains("fake-model")
    {
        assert!(Instant::now() < deadline, "fixture composer did not start");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// A real tracked `ask` from `pane` to `target`; the printed request id.
fn ask(rig: &Rig, session: &str, pane: &str, target: &str) -> String {
    let mut words = vec!["--cross-session", target, "question"];
    if !target.starts_with('@') {
        words.remove(0);
    }
    let (code, out, err) = rig.helper(session, "ask", &words, Some(pane));
    assert_eq!(code, Some(0), "ask setup: {out}{err}");
    out.trim().to_owned()
}

/// The real `retire` helper, run from the session's main pane.
fn retire(rig: &Rig, session: &str, main: &str, agent: &str) {
    let result = rig.helper(session, "retire", &[agent], Some(main));
    assert_eq!(result.0, Some(0), "retire setup: {result:?}");
}

/// The `reply` events carrying `id` in `session`'s ledger.
fn replies(rig: &Rig, session: &str, id: &str) -> usize {
    fs::read_to_string(rig.dir(session).join("events.jsonl"))
        .expect("session ledger")
        .lines()
        .filter(|line| {
            line.contains(r#""action":"reply""#) && line.contains(&format!(r#""ref":"{id}""#))
        })
        .count()
}

/// The pane's screen as tmux draws it now.
fn screen(rig: &Rig, pane: &str) -> String {
    rig.tmux(&["capture-pane", "-p", "-t", pane])
}

/// Nothing typed: no receipt file `<tag>`/`<label>` at all (not even an empty Enter) and the
/// pane's screen byte-equal to `before`, captured just ahead of the reply.
fn untouched(rig: &Rig, tag: &str, label: &str, pane: &str, before: &str) -> bool {
    !rig.receipt(tag, label).exists() && screen(rig, pane) == before
}

/// Delivered exactly once to the receipt `<tag>`/`<label>`, and recorded once in `session`'s ledger.
fn delivered(
    rig: &Rig,
    session: &str,
    (tag, label): (&str, &str),
    id: &str,
    reply: &(Option<i32>, String, String),
) {
    assert_eq!(reply.0, Some(0), "reply refused live seats: {reply:?}");
    let want = format!("[{id}] answer");
    let got = rig.received(tag, label);
    assert_eq!(
        got.iter().filter(|text| text.contains(&want)).count(),
        1,
        "the asker {label} did not receive the reply once: {got:?}"
    );
    assert_eq!(
        replies(rig, session, id),
        1,
        "reply event not recorded once"
    );
}

/// Exit 1 with the one `end`-retired refusal, nothing typed into any of `seats`
/// (`(tag, label, pane, screen before)`), no reply event in `ledgers`.
fn refused_retired(
    rig: &Rig,
    reply: &(Option<i32>, String, String),
    (id, end): (&str, &str),
    seats: &[(&str, &str, &str, &str)],
    ledgers: &[&str],
) {
    assert_eq!(
        reply.0,
        Some(1),
        "reply across a retired {end} was not refused: {reply:?}"
    );
    assert!(
        reply.2.lines().any(|line| line == refused(id, end)),
        "missing the {end}-retired refusal line: {reply:?}"
    );
    for (tag, label, pane, before) in seats {
        assert!(
            untouched(rig, tag, label, pane, before),
            "the historical reply reached {label}: {:?}",
            rig.received(tag, label)
        );
    }
    for ledger in ledgers {
        assert_eq!(
            replies(rig, ledger, id),
            0,
            "a reply-success record landed in {ledger}"
        );
    }
}

#[test]
fn a_reply_to_a_retired_asker_never_reaches_a_differently_named_successor() {
    let rig = Rig::new("rdnew");
    let panes = rig.create("s", A);
    let old = seat(&rig, "s", "old-worker", "tok-old");
    let id = ask(&rig, "s", &old, "lead");
    retire(&rig, "s", &panes[0], "old-worker");
    let new = seat(&rig, "s", "new-worker", "tok-new");
    let before = screen(&rig, &new);
    let reply = rig.helper("s", "reply", &[&id, "answer"], Some(&panes[0]));
    refused_retired(
        &rig,
        &reply,
        (&id, "asker"),
        &[(TAG, "new-worker-tok-new", &new, &before)],
        &["s"],
    );
}

#[test]
fn a_cross_session_reply_never_reaches_a_same_named_successor_retired_only_in_the_askers_ledger() {
    let rig = Rig::new("rdcross");
    let req = rig.create("req", A);
    let resp = rig.create("resp", B);
    let old = seat(&rig, "req", "worker", "tok-old");
    let id = ask(&rig, "req", &old, "@resp:lead");
    retire(&rig, "req", &req[0], "worker");
    let new = seat(&rig, "req", "worker", "tok-new");
    let theirs = fs::read_to_string(rig.dir("resp").join("events.jsonl")).expect("resp ledger");
    assert!(
        theirs.contains(&id) && !theirs.contains(r#""action":"retire""#),
        "fixture: the retire must live in the asker's ledger only"
    );
    let before = screen(&rig, &new);
    let reply = rig.helper("resp", "reply", &[&id, "answer"], Some(&resp[0]));
    refused_retired(
        &rig,
        &reply,
        (&id, "asker"),
        &[(TAG, "worker-tok-new", &new, &before)],
        &["req", "resp"],
    );
}

#[test]
fn a_retire_after_a_rename_still_refuses_the_reply() {
    let rig = Rig::new("rdrename");
    let panes = rig.create("old", A);
    let old = seat(&rig, "old", "worker", "tok-old");
    let id = ask(&rig, "old", &old, "lead");
    let renamed = rig.run(&["rename", "old", "new"], None);
    assert_eq!(renamed.0, Some(0), "live rename setup: {renamed:?}");
    retire(&rig, "new", &panes[0], "worker");
    let new = seat(&rig, "new", "worker", "tok-new");
    let before = screen(&rig, &new);
    let reply = rig.helper("new", "reply", &[&id, "answer"], Some(&panes[0]));
    refused_retired(
        &rig,
        &reply,
        (&id, "asker"),
        &[(TAG, "worker-tok-new", &new, &before)],
        &["new"],
    );
}

#[test]
fn retire_refuses_owed_reviews_and_records_each_reasoned_drop() {
    let rig = Rig::new("rdowed");
    let [lead, ..] = rig.create("s", A);
    let worker = seat(&rig, "s", "worker", "tok-owed");
    let review = rig.helper("s", "review", &["worker", "review this"], Some(&lead));
    assert_eq!(review.0, Some(0), "review setup: {review:?}");
    let review = review.1.trim();
    assert!(review.starts_with("review-"), "{review}");
    let ask = ask(&rig, "s", &lead, "worker");
    let accepted = rig.helper("s", "accept", &[review, "I will review it"], Some(&worker));
    assert_eq!(accepted.0, Some(0), "accept setup: {accepted:?}");
    std::thread::sleep(Duration::from_secs(1));

    let dir = rig.dir("s");
    let journal = dir.join("events.jsonl");
    let before = fs::read(&journal).expect("session ledger");
    let meta = fs::read(dir.join("meta")).expect("session meta");
    let refused = rig.helper("s", "retire", &["worker"], Some(&lead));
    assert_eq!(
        refused.0,
        Some(1),
        "owed replies must block retire: {refused:?}"
    );
    for (id, kind) in [(review, "review"), (&ask, "ask")] {
        let label = format!("  {id} {kind} from lead (");
        let age = refused.2.lines().find_map(|line| {
            line.strip_prefix(&label)?
                .strip_suffix("s ago)")?
                .parse::<u64>()
                .ok()
        });
        assert!(
            age.is_some_and(|seconds| seconds > 0),
            "retire must list the request, kind, asker and age: {refused:?}"
        );
    }
    let blank = rig.helper("s", "retire", &["worker", "--drop-owed", "  "], Some(&lead));
    assert_eq!(blank.0, Some(2), "drop must require a reason: {blank:?}");
    let literal = rig.helper(
        "s",
        "retire",
        &["worker", "cleanup", "--drop-owed"],
        Some(&lead),
    );
    assert_eq!(
        literal.0,
        Some(1),
        "a flag in the reason is literal: {literal:?}"
    );
    assert_eq!(fs::read(&journal).expect("session ledger"), before);
    assert_eq!(fs::read(dir.join("meta")).expect("session meta"), meta);
    composer(&rig, &worker);

    let reason = "Reviewer assignment superseded";
    let retired = rig.helper(
        "s",
        "retire",
        &[&worker, "--keep-worktree", "--drop-owed", reason],
        Some(&lead),
    );
    assert_eq!(
        retired.0,
        Some(0),
        "explicit drop must allow retire: {retired:?}"
    );
    let panes = rig.tmux(&["list-panes", "-s", "-t", "s", "-F", "#{pane_id}"]);
    assert!(!panes.lines().any(|pane| pane == worker), "{panes}");
    let listed = rig.helper("s", "requests", &["mine"], Some(&lead));
    assert_eq!(listed.0, Some(0), "requests mine: {listed:?}");
    let journal = fs::read_to_string(&journal).expect("session ledger");
    for id in [review, &ask] {
        assert_eq!(
            journal
                .lines()
                .filter(|line| line.contains(id) && line.contains(reason))
                .count(),
            1,
            "one closure record for {id}: {journal}"
        );
        assert!(
            listed
                .1
                .lines()
                .any(|line| line.contains(id) && line.contains("retired") && line.contains(reason)),
            "the asker sees why {id} closed: {listed:?}"
        );
    }
}

#[test]
fn replied_and_withdrawn_requests_allow_ordinary_retirement() {
    let rig = Rig::new("rdclosed");
    let [lead, ..] = rig.create("s", A);
    let worker = seat(&rig, "s", "worker", "tok-closed");
    let answered = ask(&rig, "s", &lead, "worker");
    let result = rig.helper("s", "reply", &[&answered, "answer"], Some(&worker));
    assert_eq!(result.0, Some(0), "reply setup: {result:?}");
    let withdrawn = ask(&rig, "s", &lead, "worker");
    let result = rig.helper(
        "s",
        "withdraw",
        &[&withdrawn, "answered elsewhere"],
        Some(&lead),
    );
    assert_eq!(result.0, Some(0), "withdraw setup: {result:?}");

    retire(&rig, "s", &lead, "worker");
    let view = rig.helper("s", "requests", &["mine"], Some(&lead));
    for (id, state) in [(&answered, "replied "), (&withdrawn, "cancelled ")] {
        assert!(
            view.1
                .lines()
                .any(|line| line.starts_with(state) && line.contains(id)),
            "{view:?}"
        );
    }
}

#[test]
fn a_cross_session_drop_keeps_the_reason_after_both_sessions_rename() {
    let rig = Rig::new("rdowedcross");
    let [lead, ..] = rig.create("req", A);
    let [retirer, ..] = rig.create("resp", B);
    seat(&rig, "resp", "worker", "tok-mirror");
    let id = ask(&rig, "req", &lead, "@resp:worker");
    for (old, new) in [("req", "renamed-asker"), ("resp", "renamed-target")] {
        let rename = rig.run(&["rename", old, new], None);
        assert_eq!(rename.0, Some(0), "rename setup: {rename:?}");
    }
    let refused = rig.helper("renamed-target", "retire", &["worker"], Some(&retirer));
    assert_eq!(refused.0, Some(1), "cross-session ask blocks: {refused:?}");
    assert!(refused.2.contains(&id), "{refused:?}");

    let reason = "Own the follow-up in the requester session";
    let result = rig.helper(
        "renamed-target",
        "retire",
        &["worker", "--drop-owed", reason],
        Some(&retirer),
    );
    assert_eq!(result.0, Some(0), "cross-session drop: {result:?}");
    for session in ["renamed-target", "renamed-asker"] {
        let ledger = ae::session::SessionRead::open(&rig.dir(session)).expect("session ledger");
        assert!(ledger.pending.is_empty(), "{session} still owes {id}");
        let listed = rig.helper(session, "requests", &["all"], None);
        assert!(
            listed.1.lines().any(|line| line.contains(&id)
                && line.contains("retired")
                && line.contains(reason)),
            "{session} must show who closed the request and why: {listed:?}"
        );
    }
}

#[test]
fn drop_records_the_local_closure_when_the_asker_session_is_ambiguous() {
    let rig = Rig::new("rdambiguous");
    let [lead, ..] = rig.create("req", A);
    let [retirer, ..] = rig.create("resp", B);
    seat(&rig, "resp", "worker", "tok-drop");
    let id = ask(&rig, "req", &lead, "@resp:worker");
    rig.create("duplicate", A);
    let ask_log = rig.dir("req").join("events.jsonl");
    let before = fs::read(&ask_log).expect("asker's ledger");
    let reason = "Retirer owns the local close";
    let result = rig.helper(
        "resp",
        "retire",
        &["worker", "--drop-owed", reason],
        Some(&retirer),
    );
    assert_eq!(result.0, Some(0), "the override still retires: {result:?}");
    assert!(
        result.2.contains(&id) && result.2.contains("recorded here only"),
        "{result:?}"
    );
    assert_eq!(fs::read(&ask_log).expect("asker's ledger"), before);
    let view = rig.helper("resp", "requests", &["all"], None);
    assert!(
        view.1.lines().any(|line| line.starts_with("retired ")
            && line.contains(&id)
            && line.contains(reason)),
        "{view:?}"
    );
}

#[test]
fn a_reasoned_retire_leaves_a_closed_asker_copy_byte_identical() {
    let rig = Rig::new("rdaskerclosed");
    let [lead, ..] = rig.create("req", A);
    let [retirer, ..] = rig.create("resp", B);
    seat(&rig, "resp", "worker", "tok-askerclosed");
    let id = ask(&rig, "req", &lead, "@resp:worker");
    let target_log = rig.dir("resp").join("events.jsonl");
    let open_copy = fs::read(&target_log).expect("target ledger before withdrawal");
    let withdrawn = rig.helper("req", "withdraw", &[&id, "no answer needed"], Some(&lead));
    assert_eq!(withdrawn.0, Some(0), "withdraw setup: {withdrawn:?}");
    // Keep the valid withdrawal on the asker side only, as if its mirror failed.
    fs::write(&target_log, open_copy).expect("restore open target copy");
    let asker_log = rig.dir("req").join("events.jsonl");
    let closed_copy = fs::read(&asker_log).expect("asker ledger after withdrawal");

    let dropped = rig.helper(
        "resp",
        "retire",
        &["worker", "--drop-owed", "close the remaining target copy"],
        Some(&retirer),
    );
    assert_eq!(dropped.0, Some(0), "local drop: {dropped:?}");
    assert_eq!(fs::read(&asker_log).expect("asker ledger"), closed_copy);
}

#[test]
fn a_reasoned_retire_does_not_close_a_different_opening_in_the_asker_ledger() {
    let rig = Rig::new("rdaskerreopen");
    let [lead, ..] = rig.create("req", A);
    let [retirer, ..] = rig.create("resp", B);
    seat(&rig, "resp", "worker", "tok-askerreopen");
    let id = ask(&rig, "req", &lead, "@resp:worker");
    let asker_log = rig.dir("req").join("events.jsonl");
    let journal = fs::read_to_string(&asker_log).expect("asker ledger");
    let reference = format!(r#""ref":"{id}""#);
    let line = journal
        .lines()
        .find(|line| line.contains(&reference))
        .expect("the real opening");
    let opening = ae::events::Event::parse_line(line).expect("valid opening");
    let newer = ae::time::Timestamp::from_epoch(opening.ts.epoch() + 1);
    let reopened = line.replacen(
        &format!(r#""ts":"{}""#, opening.ts),
        &format!(r#""ts":"{newer}""#),
        1,
    );
    assert_ne!(reopened, line, "the newest opening has a different stamp");
    rig.append("req", &reopened);
    let changed_copy = fs::read(&asker_log).expect("asker ledger with new opening");

    let dropped = rig.helper(
        "resp",
        "retire",
        &["worker", "--drop-owed", "close the original target copy"],
        Some(&retirer),
    );
    assert_eq!(
        dropped.0,
        Some(1),
        "the mirror must name its gap: {dropped:?}"
    );
    assert!(
        dropped.2.contains(&id) && dropped.2.contains("the opening changed"),
        "{dropped:?}"
    );
    assert_eq!(fs::read(&asker_log).expect("asker ledger"), changed_copy);
}

#[test]
fn a_successor_at_a_retired_targets_slot_cannot_answer_its_predecessors_request() {
    let rig = Rig::new("rdtarget");
    let panes = rig.create("s", A);
    seat(&rig, "s", "old-worker", "tok-old");
    let id = ask(&rig, "s", &panes[0], "old-worker");
    let retired = rig.helper(
        "s",
        "retire",
        &["old-worker", "--drop-owed", "fixture retires target"],
        Some(&panes[0]),
    );
    assert_eq!(retired.0, Some(0), "retire setup: {retired:?}");
    let new = seat(&rig, "s", "new-worker", "tok-new");
    let before = screen(&rig, &panes[0]);
    let reply = rig.helper("s", "reply", &[&id, "answer"], Some(&new));
    refused_retired(
        &rig,
        &reply,
        (&id, "target"),
        &[(A, "lead", &panes[0], &before)],
        &["s"],
    );
}

#[test]
fn an_unreadable_asker_ledger_refuses_as_unproven_never_as_retired() {
    let rig = Rig::new("rdunread");
    rig.create("req", A);
    let resp = rig.create("resp", B);
    let old = seat(&rig, "req", "worker", "tok-old");
    let id = ask(&rig, "req", &old, "@resp:lead");
    let before = screen(&rig, &old);
    let ledger = rig.dir("req").join("events.jsonl");
    fs::set_permissions(&ledger, fs::Permissions::from_mode(0o000)).expect("hide asker ledger");
    let reply = rig.helper("resp", "reply", &[&id, "answer"], Some(&resp[0]));
    fs::set_permissions(&ledger, fs::Permissions::from_mode(0o600)).expect("restore asker ledger");
    assert!(
        untouched(&rig, TAG, "worker-tok-old", &old, &before),
        "an unproven asker received the reply: {reply:?}"
    );
    assert_eq!(
        reply.0,
        Some(1),
        "unprovable asker was not refused: {reply:?}"
    );
    let head = format!("ae: reply {id} REFUSED — ");
    assert!(
        reply.2.lines().any(|line| line.starts_with(&head)
            && line.contains("could not be re-proven")
            && line.contains("NOTHING was typed")
            && !line.contains("retired")),
        "missing the unproven refusal line: {reply:?}"
    );
    assert_eq!(
        replies(&rig, "resp", &id),
        0,
        "a reply-success record landed"
    );
}

#[test]
fn an_ordinary_reply_to_a_live_spawned_asker_still_lands() {
    let rig = Rig::new("rdlive");
    let panes = rig.create("s", A);
    let old = seat(&rig, "s", "worker", "tok-old");
    let id = ask(&rig, "s", &old, "lead");
    let reply = rig.helper("s", "reply", &[&id, "answer"], Some(&panes[0]));
    delivered(&rig, "s", (TAG, "worker-tok-old"), &id, &reply);
}

#[test]
fn a_reseated_asker_keeps_receiving_its_reply() {
    const KEPT: &str = "0199c0de-4444-4890-abcd-ef0123456789";
    const FRESH: &str = "0199c0de-5555-4890-abcd-ef0123456789";
    // A kept move resumes the same conversation; a seeded one starts a new conversation and
    // records the old one as its predecessor. Both are the same seat.
    for (arm, conversation, prior) in [
        ("kept", KEPT, String::new()),
        (
            "seeded",
            FRESH,
            format!("harness_session_prior.{SLOT}=claude:{KEPT}\n"),
        ),
    ] {
        let rig = Rig::new(&format!("rdreseat{arm}"));
        let panes = rig.create("s", A);
        let pane = seat(&rig, "s", "worker", "tok-old");
        let meta = rig.dir("s").join("meta");
        let from = format!("harness_session.{SLOT}=pending\n");
        let text = fs::read_to_string(&meta).expect("session meta");
        assert!(text.contains(&from), "fixture: no pending conversation row");
        let text = text.replace(&from, &format!("harness_session.{SLOT}={KEPT}\n"));
        fs::write(&meta, text).expect("conversation row");
        let id = ask(&rig, "s", &pane, "lead");
        // What a reseat leaves: the same pane and stamps, a new tool process, new launch token,
        // profile and conversation rows, and its own `reseat` record naming the slot.
        respawn(&rig, &pane, "worker-tok-new");
        let text = fs::read_to_string(&meta)
            .expect("session meta")
            .replace(
                &format!("launch_id.{SLOT}=tok-old"),
                &format!("launch_id.{SLOT}=tok-new"),
            )
            .replace(
                &format!("profile.{SLOT}=fake\n"),
                &format!("profile.{SLOT}=fake-other\n"),
            )
            .replace(
                &format!("harness_session.{SLOT}={KEPT}\n"),
                &format!("harness_session.{SLOT}={conversation}\n{prior}"),
            );
        assert!(
            text.contains(&format!("launch_id.{SLOT}=tok-new\n"))
                && text.contains(&format!("profile.{SLOT}=fake-other\n"))
                && text.contains(&format!("harness_session.{SLOT}={conversation}\n{prior}")),
            "fixture: the reseat rows did not land"
        );
        fs::write(&meta, text).expect("reseated rows");
        rig.append("s", &format!(r#"{{"ts":"2026-10-24T10:01:00Z","actor":"lead","action":"reseat","target":"worker","target_slot":"{SLOT}","summary":"stopped claude in place (pane {pane}); fake -> fake-other, {arm}"}}"#));
        let reply = rig.helper("s", "reply", &[&id, "answer"], Some(&panes[0]));
        delivered(&rig, "s", (TAG, "worker-tok-new"), &id, &reply);
    }
}

#[test]
fn a_renamed_session_still_delivers_to_its_spawned_asker() {
    let rig = Rig::new("rdmoved");
    let panes = rig.create("old", A);
    let old = seat(&rig, "old", "worker", "tok-old");
    let id = ask(&rig, "old", &old, "lead");
    let renamed = rig.run(&["rename", "old", "new"], None);
    assert_eq!(renamed.0, Some(0), "live rename setup: {renamed:?}");
    let reply = rig.helper("new", "reply", &[&id, "answer"], Some(&panes[0]));
    delivered(&rig, "new", (TAG, "worker-tok-old"), &id, &reply);
}

#[test]
fn an_earlier_occupants_retire_never_blocks_the_current_askers_reply() {
    let rig = Rig::new("rdearly");
    let panes = rig.create("s", A);
    seat(&rig, "s", "first", "tok-first");
    retire(&rig, "s", &panes[0], "first");
    let now = seat(&rig, "s", "second", "tok-second");
    let id = ask(&rig, "s", &now, "lead");
    let reply = rig.helper("s", "reply", &[&id, "answer"], Some(&panes[0]));
    delivered(&rig, "s", (TAG, "second-tok-second"), &id, &reply);
}

#[test]
fn an_unrelated_seat_retired_after_the_ask_never_blocks_the_askers_reply() {
    let rig = Rig::new("rdother");
    let panes = rig.create("s", A);
    let asker = seat(&rig, "s", "worker", "tok-old");
    seat_at(&rig, "s", "spawned.1", "other", "tok-other");
    let id = ask(&rig, "s", &asker, "lead");
    retire(&rig, "s", &panes[0], "other");
    let reply = rig.helper("s", "reply", &[&id, "answer"], Some(&panes[0]));
    delivered(&rig, "s", (TAG, "worker-tok-old"), &id, &reply);
}

#[test]
fn a_reseated_target_whose_slot_had_an_earlier_retire_still_answers() {
    let rig = Rig::new("rdtargetok");
    let panes = rig.create("s", A);
    seat(&rig, "s", "first", "tok-first");
    retire(&rig, "s", &panes[0], "first");
    let target = seat(&rig, "s", "worker", "tok-old");
    let id = ask(&rig, "s", &panes[0], "worker");
    // The target's own reseat after the ask: same pane and stamps, new process, launch and profile.
    respawn(&rig, &target, "worker-tok-new");
    let meta = rig.dir("s").join("meta");
    let text = fs::read_to_string(&meta).expect("session meta");
    let text = text
        .replace(
            &format!("launch_id.{SLOT}=tok-old\n"),
            &format!("launch_id.{SLOT}=tok-new\n"),
        )
        .replace(
            &format!("profile.{SLOT}=fake\n"),
            &format!("profile.{SLOT}=fake-other\n"),
        );
    assert!(
        text.contains(&format!("launch_id.{SLOT}=tok-new\n"))
            && text.contains(&format!("profile.{SLOT}=fake-other\n")),
        "fixture: the reseat rows did not land"
    );
    fs::write(&meta, text).expect("reseated rows");
    rig.append("s", &format!(r#"{{"ts":"2026-10-24T10:01:00Z","actor":"lead","action":"reseat","target":"worker","target_slot":"{SLOT}","summary":"stopped claude in place (pane {target}); fake -> fake-other, kept"}}"#));
    let reply = rig.helper("s", "reply", &[&id, "answer"], Some(&target));
    delivered(&rig, "s", (A, "lead"), &id, &reply);
}

/// `accept` of `id` from `resp`'s main `pane`: the exit code, the accept records of `id` in the
/// ledgers of `req` and `resp`, and stderr.
fn accept(rig: &Rig, pane: &str, id: &str) -> (Option<i32>, [usize; 2], String) {
    let (code, _, err) = rig.helper("resp", "accept", &[id, "on it"], Some(pane));
    let accepted = ["req", "resp"].map(|session| {
        fs::read_to_string(rig.dir(session).join("events.jsonl"))
            .expect("session ledger")
            .lines()
            .filter(|line| line.contains(r#""action":"accept""#) && line.contains(id))
            .count()
    });
    (code, accepted, err)
}

#[test]
fn a_cross_session_accept_after_the_askers_retire_is_recorded_in_neither_ledger() {
    let rig = Rig::new("rdacceptgone");
    let [lead, ..] = rig.create("req", A);
    let [target, ..] = rig.create("resp", B);
    let old = seat(&rig, "req", "worker", "tok-old");
    let id = ask(&rig, "req", &old, "@resp:lead");
    retire(&rig, "req", &lead, "worker");
    // The same name lives at the same slot again; only the retire record tells the two apart.
    seat(&rig, "req", "worker", "tok-new");
    let (code, accepted, err) = accept(&rig, &target, &id);
    assert_eq!(
        (code, accepted),
        (Some(1), [0, 0]),
        "accept promised a reply that its retired asker can never get: {err}"
    );
    assert!(
        err.lines()
            .any(|line| line.contains(&id) && line.contains("retired")),
        "the refusal must name the request and the retirement: {err}"
    );
}

#[test]
fn a_cross_session_accept_for_a_live_asker_ignores_its_reseat_and_retired_namesakes() {
    let rig = Rig::new("rdacceptlive");
    let [lead, ..] = rig.create("req", A);
    let [target, ..] = rig.create("resp", B);
    let first = seat(&rig, "req", "worker", "tok-first");
    let id = ask(&rig, "req", &first, "@resp:lead");
    // A reseat after the ask leaves the same live seat with a new launch token.
    let meta = rig.dir("req").join("meta");
    let rows = fs::read_to_string(&meta).expect("session meta");
    assert!(rows.contains("launch_id.spawned.0=tok-first\n"), "{rows}");
    fs::write(&meta, rows.replace("=tok-first\n", "=tok-moved\n")).expect("reseated launch row");
    rig.append("req", r#"{"ts":"2026-10-24T10:01:00Z","actor":"lead","action":"reseat","target":"worker","target_slot":"spawned.0","summary":"fake -> fake-other, kept"}"#);
    let (code, accepted, err) = accept(&rig, &target, &id);
    assert_eq!((code, accepted), (Some(0), [1, 1]), "reseated asker: {err}");
    // Two retired seats share the next asker's name and slot: its predecessor, retired before
    // the ask, and a seat of the target's session, retired after it.
    retire(&rig, "req", &lead, "worker");
    let second = seat(&rig, "req", "worker", "tok-second");
    seat(&rig, "resp", "worker", "tok-namesake");
    let id = ask(&rig, "req", &second, "@resp:lead");
    retire(&rig, "resp", &target, "worker");
    let (code, accepted, err) = accept(&rig, &target, &id);
    assert_eq!((code, accepted), (Some(0), [1, 1]), "live namesake: {err}");
}

/// The accept records of `id` in the ledgers of `req` and `resp`.
fn accepts(rig: &Rig, id: &str) -> [usize; 2] {
    let accepted = |line: &&str| line.contains(r#""action":"accept""#) && line.contains(id);
    ["req", "resp"].map(|session| {
        let log = fs::read_to_string(rig.dir(session).join("events.jsonl")).expect("ledger");
        log.lines().filter(accepted).count()
    })
}

#[test]
fn a_cross_session_accept_through_the_askers_helper_follows_the_same_lifetime() {
    let rig = Rig::new("rdacceptside");
    let [lead, ..] = rig.create("req", A);
    let [target, ..] = rig.create("resp", B);
    let old = seat(&rig, "req", "worker", "tok-old");
    let [kept, open] = [&old, &old].map(|pane| ask(&rig, "req", pane, "@resp:lead"));
    // The reply footer names the asker's session, so a target can accept by its helper too.
    let by_asker = |id: &str| rig.helper("req", "accept", &[id, "on it"], Some(&target));
    let out = by_asker(&kept);
    assert_eq!((out.0, accepts(&rig, &kept)), (Some(0), [1, 1]), "{out:?}");
    retire(&rig, "req", &lead, "worker");
    let out = by_asker(&open);
    assert_eq!((out.0, accepts(&rig, &open)), (Some(1), [0, 0]), "{out:?}");
    // An acceptance older than the retirement stays a fact, and its repeat writes nothing.
    let out = by_asker(&kept);
    assert_eq!((out.0, accepts(&rig, &kept)), (Some(0), [1, 1]), "{out:?}");
    let (code, accepted, err) = accept(&rig, &target, &kept);
    assert_eq!((code, accepted), (Some(0), [1, 1]), "own helper: {err}");
}

#[test]
fn a_cross_session_accept_without_a_readable_asker_ledger_leaves_nothing_to_repair() {
    let rig = Rig::new("rdacceptblind");
    let [lead, ..] = rig.create("req", A);
    let [target, ..] = rig.create("resp", B);
    let old = seat(&rig, "req", "worker", "tok-old");
    let [gone, lost, live] = [&old, &old, &lead].map(|pane| ask(&rig, "req", pane, "@resp:lead"));
    retire(&rig, "req", &lead, "worker");
    let by_target = |id: &str| rig.helper("resp", "accept", &[id, "on it"], Some(&target));
    // First a directory in its place, which no user can read, root included. Then nothing at all.
    let (ledger, aside) = (rig.dir("req").join("events.jsonl"), rig.scratch.join("log"));
    let bytes = fs::read(&ledger).expect("asker ledger");
    fs::rename(&ledger, &aside).expect("ledger moved aside");
    fs::create_dir(&ledger).expect("stand-in directory");
    let unread = by_target(&gone);
    fs::remove_dir(&ledger).expect("stand-in removed");
    let absent = by_target(&lost);
    fs::rename(&aside, &ledger).expect("ledger restored");
    assert_eq!(fs::read(&ledger).expect("asker ledger"), bytes);
    let (code, accepted, err) = accept(&rig, &target, &live);
    assert_eq!((code, accepted), (Some(0), [1, 1]), "live, restored: {err}");
    // Separate requests in one assertion, so neither failure hides the other. The last field:
    // a refusal without proof of the retirement may not claim one.
    let got = [(&unread, &gone), (&absent, &lost)]
        .map(|(out, id)| (out.0, accepts(&rig, id), out.2.contains("retired")));
    assert_eq!(got, [(Some(1), [0, 0], false); 2], "{unread:?} {absent:?}");
    for id in [&gone, &lost] {
        let (code, accepted, err) = accept(&rig, &target, id);
        assert_eq!((code, accepted), (Some(1), [0, 0]), "retired asker: {err}");
    }
}
