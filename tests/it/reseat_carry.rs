//! `ae reseat` between two ACCOUNTS of one tool: the conversation TRAVELS.
//!
//! The whole operation runs on [`super::seat_relaunch::Rig`], the fixture the
//! relaunch and reseat pins already share, with two profiles that differ in
//! nothing but the `CLAUDE_CONFIG_DIR` they name. A conversation is planted in
//! the source account by hand — SYNTHETIC bytes, never a real transcript — and
//! what the move did is read out of the target account, the meta, the pane's
//! own launch argv and the session's event log.
//!
//! What every pin here is ultimately about: after the move the seat must
//! RESUME, not restart. `run::clear_slot` deletes the start marker that decides
//! that, so the copy alone would still hand the successor a brand new
//! conversation beside the one ae just carried.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::seat_relaunch::Rig;

/// The conversation that travels.
const ID: &str = "22222222-2222-4222-8222-222222222222";

/// The transcript's bytes. Synthetic: a carry copies opaquely and never parses,
/// so the pins need bytes that are RECOGNISABLE, not bytes that are valid.
const TRANSCRIPT: &[u8] = b"{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n";

/// One account of the rig's scratch, canonical — the spelling ae records and
/// compares, and the one a copy must land under.
fn account(rig: &Rig, name: &str) -> PathBuf {
    canonical_scratch(rig).join(format!("home-{name}"))
}

/// The seat's working copy, in the spelling the pane's own `getcwd` returns, so
/// the meta row and `run::resumable`'s probe agree on one project key.
fn work_dir(rig: &Rig) -> PathBuf {
    canonical_scratch(rig).join("work")
}

/// The scratch root as `getcwd` answers it. On macOS `/tmp` IS a link, so the
/// rig's own spelling and the pane's differ — and the whole carry turns on the
/// two agreeing about one project key.
fn canonical_scratch(rig: &Rig) -> PathBuf {
    std::fs::canonicalize(&rig.scratch)
        .unwrap_or_else(|why| panic!("the scratch dir should canonicalize: {why}"))
}

fn write(path: &Path, bytes: &[u8]) {
    let parent = path
        .parent()
        .unwrap_or_else(|| panic!("{} should have a parent", path.display()));
    assert!(
        std::fs::create_dir_all(parent).is_ok(),
        "{}",
        parent.display()
    );
    assert!(std::fs::write(path, bytes).is_ok(), "{}", path.display());
}

/// The conversation's whole file set, in `home`, under project key `key`.
fn plant_store_at(home: &Path, key: &str) {
    let project = home.join("projects").join(key);
    write(&project.join(format!("{ID}.jsonl")), TRANSCRIPT);
    write(
        &project.join(ID).join("tool-results").join("t1.txt"),
        b"tool",
    );
    write(&project.join("memory").join("notes.md"), b"remembered");
    write(&home.join("file-history").join(ID).join("h@v1"), b"check");
    write(&home.join("tasks").join(ID).join("1.json"), b"{}");
    assert!(
        std::fs::create_dir_all(home.join("session-env").join(ID)).is_ok(),
        "the empty sidecar dir shape ae measured"
    );
}

/// A dead claude seat on account `a`, holding [`ID`], with its store planted.
///
/// The rows are written AFTER the tool has run and been killed, so what the
/// pins read is the state this verb is handed rather than whatever `_run`'s
/// own create path happened to record.
fn dead_seat(rig: &Rig) -> String {
    planted_seat(rig, Liveness::Dead)
}

/// The same seat with its tool STILL RUNNING, so the move has to stop it first
/// and writes the stop's own record on the way. That record is the one a carry
/// must not let speak about the conversation.
fn running_seat(rig: &Rig) -> String {
    planted_seat(rig, Liveness::Running)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Liveness {
    Dead,
    Running,
}

fn planted_seat(rig: &Rig, liveness: Liveness) -> String {
    let work = work_dir(rig);
    planted_seat_in(rig, liveness, &work, &ae::carry::project_key(&work))
}

/// The same seat for working copy `work`, whose store sits under `key` in account `a`.
fn planted_seat_in(rig: &Rig, liveness: Liveness, work: &Path, key: &str) -> String {
    rig.seat_rows("spawned.0", "scout", "claude-a", "claude");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "claude");
    if liveness == Liveness::Dead {
        rig.kill_tools(&pane);
    }
    let meta = rig.dir.join("meta");
    let text = std::fs::read_to_string(&meta).unwrap_or_default();
    // REPLACED, never appended. `_run` records rows of its own at a first
    // start, and ae reads a key that appears TWICE as no value at all — a
    // fixture that appended would silently hand the verb an empty conversation.
    // The working copy goes in the canonical spelling for the same reason the
    // carry needs it: the pane is respawned into it and `getcwd` answers with
    // it, so the copy's project key and the resume probe's cannot disagree.
    let mut text = text
        .lines()
        .filter(|line| {
            ![
                "work_dir=",
                "harness_session.spawned.0=",
                "capture_floor.spawned.0=",
                "launch_time.spawned.0=",
                "observed_model.spawned.0=",
                "config_home.spawned.0=",
                "config_home_base.spawned.0=",
            ]
            .iter()
            .any(|key| line.starts_with(key))
        })
        .fold(String::new(), |mut kept, line| {
            let _ = writeln!(kept, "{line}");
            kept
        });
    let _ = writeln!(
        text,
        "work_dir={}\nharness_session.spawned.0={ID}\ncapture_floor.spawned.0=100\n\
         launch_time.spawned.0=111\n\
         config_home.spawned.0={}",
        work.display(),
        account(rig, "a").display()
    );
    assert!(std::fs::write(&meta, text).is_ok(), "the seat's history");
    plant_store_at(&account(rig, "a"), key);
    pane
}

fn reseat(rig: &Rig, profile: &str) -> (Option<i32>, String, String) {
    rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "scout", "--using", profile],
    )
}

#[test]
fn a_running_seats_stop_record_says_nothing_about_the_conversation_it_carries() {
    // THE OTHER RECORD. A seat whose tool is still running is STOPPED first,
    // and that stop is audited the moment the pane is back at its shell —
    // BEFORE the carry verdict exists. It therefore cannot name the
    // conversation truthfully, so it names none at all: `prior` there would
    // call a conversation abandoned while ae was in the middle of carrying it.
    let rig = Rig::new("carrystop");
    let pane = running_seat(&rig);

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(
        code,
        Some(0),
        "out={out} err={err}\nframe was:\n{}",
        rig.capture(&pane)
    );
    assert!(
        out.contains("copied the files of conversation"),
        "it carried: {out}"
    );
    let events = rig.events();
    // THE STOP HAPPENED, and is on the record — this pin is worth nothing if
    // the seat was never running in the first place.
    let stop = events
        .lines()
        .find(|line| line.contains("stopped claude in place"))
        .unwrap_or_else(|| panic!("the running tool was stopped and audited:\n{events}"));
    assert!(
        !stop.contains(ID),
        "the stop record names no conversation at all: {stop}"
    );
    // NOWHERE, on any record: the conversation this move carried is live.
    assert!(
        !events.contains(&format!("prior {ID}")),
        "nothing calls the carried conversation prior:\n{events}"
    );
    // And the MOVE record still says what became of it.
    assert!(
        events
            .lines()
            .any(|row| row.contains(&format!("conversation {ID}, carried]"))
                && row.contains("carried, ae could not check which conversation it opened")),
        "the move record names the conversation it carried:\n{events}"
    );
}

#[test]
fn a_move_between_two_accounts_of_one_tool_carries_the_whole_conversation() {
    let rig = Rig::new("carry");
    let pane = dead_seat(&rig);
    let (from, to) = (account(&rig, "a"), account(&rig, "b"));
    let key = ae::carry::project_key(&work_dir(&rig));

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(!err.contains("starts a fresh"), "no note: {err}");
    // RULING 1: the crossing is named exactly once, and it names both accounts.
    let crossings: Vec<&str> = out
        .lines()
        .filter(|line| line.contains("copied the files of conversation"))
        .collect();
    assert_eq!(crossings.len(), 1, "one crossing line, got {out}");
    assert!(
        crossings[0].contains(ID)
            && crossings[0].contains(&from.display().to_string())
            && crossings[0].contains(&to.display().to_string()),
        "the line names the conversation and both accounts: {out}"
    );

    // THE FILE SET, one file of each kind ae measured.
    let project = to.join("projects").join(&key);
    assert_eq!(
        std::fs::read(project.join(format!("{ID}.jsonl"))).ok(),
        Some(TRANSCRIPT.to_vec()),
        "the transcript is in the target account, byte for byte"
    );
    for (what, path) in [
        ("tool results", project.join(ID).join("tool-results/t1.txt")),
        ("project memory", project.join("memory/notes.md")),
        ("checkpoints", to.join("file-history").join(ID).join("h@v1")),
        ("tasks", to.join("tasks").join(ID).join("1.json")),
    ] {
        assert!(path.exists(), "{what} did not travel: {}", path.display());
    }
    assert!(
        to.join("session-env").join(ID).is_dir(),
        "an empty sidecar directory is still part of the set"
    );
    // COPIED, NEVER MOVED: the source account is the rollback.
    assert_eq!(
        std::fs::read(from.join("projects").join(&key).join(format!("{ID}.jsonl"))).ok(),
        Some(TRANSCRIPT.to_vec()),
        "the source conversation is untouched"
    );

    // THE META: the seat moved, the conversation did NOT.
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-b");
    assert_eq!(
        rig.meta_row("harness_session.spawned.0"),
        ID,
        "the conversation is kept, not replaced"
    );
    assert_eq!(
        rig.meta_row("capture_floor.spawned.0"),
        "100",
        "a retained exact conversation keeps the floor it was born under"
    );
    assert!(
        !rig.meta().contains("harness_session_prior.spawned.0="),
        "nothing was abandoned, so nothing becomes a predecessor:\n{}",
        rig.meta()
    );
    // The store rows name the TARGET, published in the same replacement.
    assert_eq!(
        rig.meta_row("config_home.spawned.0"),
        to.display().to_string(),
        "the account rows follow the conversation"
    );
    // Nothing for a human to re-send by hand: the conversation itself arrived.
    assert!(
        !rig.dir.join("seed.scout.md").exists(),
        "a carried seat is handed no seed pack"
    );
    assert!(
        out.contains("carried, ae could not check which conversation it opened")
            && !out.contains("seed ok"),
        "the closing line says what happened instead of a seed verdict: {out}"
    );
    // THE AUDIT: one word, on the reseat record — and the id filed under what
    // it IS. A carried conversation continues in the other account, so a record
    // calling it `prior` would send a later reader after a live conversation
    // believing it dead.
    assert!(
        rig.events()
            .contains(&format!("conversation {ID}, carried]")),
        "the record names the conversation it carried, not one left behind:\n{}",
        rig.events()
    );
    assert!(
        !rig.events().contains(&format!("prior {ID}")),
        "nothing calls the carried conversation prior:\n{}",
        rig.events()
    );
    assert!(rig.tool_pid(&pane, "claude").is_some(), "the seat is up");
}

/// Claude's own project-folder rule, spelled from the requirement and not from
/// `carry::project_key`: claude 2.1.299 keys a cwd with
/// `path.replace(/[^a-zA-Z0-9]/g, "-")`, so every non-ASCII-alphanumeric UTF-16
/// unit becomes one `-` and a dot keeps its own dash.
fn claude_project_key(cwd: &Path) -> String {
    cwd.display()
        .to_string()
        .encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte),
            _ => '-',
        })
        .collect()
}

#[test]
fn a_work_dir_with_dots_carries_its_conversation_at_the_key_claude_spells() {
    // A seat under `~/.ae/worktrees/...` keeps its transcript in a folder where
    // the dot became a dash too. The carry computes both ends from the work
    // dir, so a key that kept the dot would not find the SOURCE transcript and
    // refuse the move — and, if it found one, would land the copy where the
    // resume probe never looks.
    let rig = Rig::new("carrydots");
    let work = canonical_scratch(&rig).join("my.work_dir");
    assert!(std::fs::create_dir_all(&work).is_ok(), "a dotted work dir");
    let key = claude_project_key(&work);
    assert!(
        key.ends_with("-my-work-dir"),
        "the oracle flattens the dot and the underscore: {key}"
    );
    planted_seat_in(&rig, Liveness::Dead, &work, &key);

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        out.contains("copied the files of conversation"),
        "it carried: {out}"
    );
    let landed = account(&rig, "b")
        .join("projects")
        .join(&key)
        .join(format!("{ID}.jsonl"));
    assert_eq!(
        std::fs::read(&landed).ok(),
        Some(TRANSCRIPT.to_vec()),
        "the transcript lands at claude's own key: {}",
        landed.display()
    );
    assert_eq!(
        rig.meta_row("harness_session.spawned.0"),
        ID,
        "the conversation is kept"
    );
}

#[test]
fn the_carried_seat_resumes_its_conversation_instead_of_creating_a_second_one() {
    // THE BLOCKER THIS SLICE TURNS ON. `run::clear_slot` deletes
    // `launch.<slot>.started`, and `_run` reads exactly that file to choose
    // between creating a conversation and resuming one. A carry that did not
    // put it back would copy the entire store and then open a NEW conversation
    // beside it — every other pin above would still pass.
    let rig = Rig::new("resume");
    let pane = dead_seat(&rig);

    let (code, out, err) = reseat(&rig, "fake-claude-b");
    assert_eq!(code, Some(0), "out={out} err={err}");

    assert!(
        rig.dir.join("launch.spawned.0.started").exists(),
        "the slot is marked as already launched, or the next re-run creates again"
    );
    // THE WHOLE LOG, with no parsing: the fake APPENDS each launch, so two
    // launches racing to write one file is a fixture race and not a fact about
    // the product. Both claims hold over the text as a whole.
    let launched = rig.launched();
    assert!(
        launched.contains(&format!("--resume {ID}")),
        "the successor resumes the carried conversation — that id exists only in \
         the meta this move carried, so nothing else could have asked for it:\n{launched}"
    );
    assert!(
        !launched.contains("--session-id"),
        "no launch minted a conversation: a carried seat that fell back to CREATE \
         would be handed the fresh uuid the move would then have recorded:\n{launched}"
    );
    assert!(rig.tool_pid(&pane, "claude").is_some(), "the seat is up");
}

#[test]
fn a_target_account_already_holding_another_conversation_is_refused_before_the_move() {
    let rig = Rig::new("clash");
    dead_seat(&rig);
    let (from, to) = (account(&rig, "a"), account(&rig, "b"));
    let key = ae::carry::project_key(&work_dir(&rig));
    let clash = to.join("projects").join(&key).join(format!("{ID}.jsonl"));
    write(&clash, b"someone else's conversation\n");
    let meta = rig.meta();

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(1), "refused first: out={out} err={err}");
    assert!(
        err.contains("could not carry") && err.contains(ID),
        "the refusal is LOUD and names the conversation: {err}"
    );
    assert_eq!(
        std::fs::read(&clash).ok(),
        Some(b"someone else's conversation\n".to_vec()),
        "nothing in the target was overwritten"
    );
    assert_eq!(
        std::fs::read(from.join("projects").join(&key).join(format!("{ID}.jsonl"))).ok(),
        Some(TRANSCRIPT.to_vec()),
        "and the source is untouched"
    );
    assert_eq!(rig.meta(), meta, "the seat is exactly what it was");
    assert!(!rig.dir.join("seed.scout.md").exists(), "no seed: no move");
}

#[test]
fn a_running_seat_whose_carry_would_fail_is_refused_before_it_is_stopped() {
    // THE PRE-STOP CHECK reads and compares the whole set under the lock BEFORE
    // the running tool is ended, so a target holding a linked sidecar costs
    // a refusal — not a stopped tool and a fresh conversation.
    let rig = Rig::new("prestop");
    let pane = running_seat(&rig);
    let linked = account(&rig, "b")
        .join("file-history")
        .join(ID)
        .join("h@v1");
    let outside = canonical_scratch(&rig).join("outside-checkpoint");
    write(&outside, b"another checkpoint");
    assert!(std::fs::create_dir_all(linked.parent().expect("sidecar parent")).is_ok());
    assert!(std::os::unix::fs::symlink(&outside, &linked).is_ok());
    let pid = rig.tool_pid(&pane, "claude");
    let (meta, events) = (rig.meta(), rig.events());

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("could not carry") && err.contains("nothing was stopped"),
        "{err}"
    );
    assert!(
        pid.is_some() && rig.tool_pid(&pane, "claude") == pid,
        "never stopped"
    );
    assert_eq!(
        (rig.meta(), rig.events()),
        (meta, events),
        "nothing written"
    );
    assert_eq!(
        std::fs::read(&outside).ok(),
        Some(b"another checkpoint".to_vec())
    );
    assert_eq!(std::fs::read_link(&linked).ok(), Some(outside));
}

#[test]
fn a_carry_that_fails_only_once_it_writes_falls_back_loudly() {
    // The pre-stop Check writes nothing, so a target ae may not WRITE into
    // passes it and fails only the copy, past the stop: the seeded fallback.
    use std::os::unix::fs::PermissionsExt as _;

    let rig = Rig::new("rofall");
    dead_seat(&rig);
    let to = account(&rig, "b");
    assert!(std::fs::create_dir_all(&to).is_ok(), "the target account");
    assert!(std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o500)).is_ok());

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o700));
    assert_eq!(code, Some(0), "the seat still moves: out={out} err={err}");
    assert!(
        err.contains("could not carry") && err.contains(ID),
        "the fallback is LOUD and names the conversation: {err}"
    );
    // TODAY'S PATH, in full: a fresh conversation, a predecessor, a seed pack.
    assert_ne!(rig.meta_row("harness_session.spawned.0"), ID);
    assert!(
        rig.meta_row("harness_session_prior.spawned.0").contains(ID),
        "the conversation ae could not carry is left addressable:\n{}",
        rig.meta()
    );
    assert!(rig.dir.join("seed.scout.md").exists(), "the seed is back");
    assert!(
        rig.events().contains(&format!("prior {ID}, seeded (")),
        "the record says the carry was tried, why it did not happen, and that \
         this conversation really was left behind:\n{}",
        rig.events()
    );
}

#[test]
fn an_interrupted_carry_converges_instead_of_refusing_forever() {
    // The crash window: a re-run finds ITS OWN files in the target. They are
    // proven byte-identical, so nothing is written and nothing is touched —
    // the alternative would be a seat that can never be carried again.
    let rig = Rig::new("again");
    dead_seat(&rig);
    let to = account(&rig, "b");
    let key = ae::carry::project_key(&work_dir(&rig));
    let landed = to.join("projects").join(&key).join(format!("{ID}.jsonl"));
    write(&landed, TRANSCRIPT);
    let before = std::fs::metadata(&landed).and_then(|meta| meta.modified());

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(out.contains("carried"), "it converges on a carry: {out}");
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    assert_eq!(
        std::fs::metadata(&landed)
            .and_then(|meta| meta.modified())
            .ok(),
        before.ok(),
        "an identical file is left exactly as it is, mtime included"
    );
}

#[test]
fn a_linked_conversation_file_is_refused_rather_than_followed() {
    let rig = Rig::new("link");
    dead_seat(&rig);
    let from = account(&rig, "a");
    let key = ae::carry::project_key(&work_dir(&rig));
    // A sidecar reached through a link could copy bytes out of any directory
    // on the machine into the other account.
    let linked = from.join("file-history").join(ID).join("h@v1");
    assert!(std::fs::remove_file(&linked).is_ok());
    assert!(
        std::os::unix::fs::symlink(rig.dir.join("meta"), &linked).is_ok(),
        "a link in the source store"
    );

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(1), "refused first: out={out} err={err}");
    assert!(
        err.contains("could not carry") && err.contains("symbolic link"),
        "the link is named, not followed: {err}"
    );
    assert!(
        !account(&rig, "b")
            .join("projects")
            .join(&key)
            .join(format!("{ID}.jsonl"))
            .exists(),
        "the copy set is binding: no transcript lands when part of it cannot"
    );
    assert!(!rig.dir.join("seed.scout.md").exists(), "no seed: no move");
}

#[test]
fn a_project_memory_the_target_already_has_is_kept_and_said() {
    let rig = Rig::new("memory");
    dead_seat(&rig);
    let to = account(&rig, "b");
    let key = ae::carry::project_key(&work_dir(&rig));
    let theirs = to.join("projects").join(&key).join("memory").join("own.md");
    write(&theirs, b"the target account's own memory");

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        out.contains("memory") && out.contains("kept"),
        "the human is told which memory the successor reads: {out}"
    );
    assert_eq!(
        std::fs::read(&theirs).ok(),
        Some(b"the target account's own memory".to_vec()),
        "it is untouched"
    );
    assert!(
        !theirs.with_file_name("notes.md").exists(),
        "and never merged with the one that was left behind"
    );
}

#[test]
fn a_conversation_ae_cannot_name_takes_todays_path_without_a_word() {
    // `pending` is the word for a conversation that never resolved. There is
    // nothing to copy, and the move must be BYTE-IDENTICAL to what it was
    // before carrying existed — no crossing line, no carry word in the record.
    let rig = Rig::new("pending");
    dead_seat(&rig);
    let meta = rig.dir.join("meta");
    let text = std::fs::read_to_string(&meta).unwrap_or_default().replace(
        &format!("harness_session.spawned.0={ID}"),
        "harness_session.spawned.0=pending",
    );
    assert!(std::fs::write(&meta, text).is_ok());

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(!out.contains("carried"), "nothing is claimed: {out}");
    assert!(
        !err.contains("could not carry"),
        "and nothing is blamed: {err}"
    );
    assert!(rig.dir.join("seed.scout.md").exists(), "today's path");
    let events = rig.events();
    assert!(
        !events.contains(", carried]") && !events.contains(", seeded ("),
        "a move that was never a carry question records what it always did:\n{events}"
    );
}

#[test]
fn a_move_to_another_tool_is_never_a_carry() {
    // The existing `tests/it/reseat.rs` pins prove the tool-change path whole;
    // this one pins the BOUNDARY: the same account rows and a good id, and the
    // carry still does not fire, because the successor cannot read those files.
    let rig = Rig::new("other");
    dead_seat(&rig);

    let (code, out, err) = reseat(&rig, "fake-opencode");

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        !out.contains("carried"),
        "a tool change carries nothing: {out}"
    );
    assert_eq!(rig.meta_row("harness_session.spawned.0"), "pending");
    assert!(
        rig.meta_row("harness_session_prior.spawned.0").contains(ID),
        "the conversation it left is a predecessor, as it always was"
    );
}

#[test]
fn a_store_reached_through_a_linked_ancestor_is_refused_rather_than_followed() {
    // The LEAF lstat is not the whole rule: a read or a listing re-opens the
    // entire pathname, so a sidecar ROOT that is a link would file another
    // directory's bytes under this conversation's name in the other account.
    let rig = Rig::new("ances");
    dead_seat(&rig);
    let (from, to) = (account(&rig, "a"), account(&rig, "b"));
    let key = ae::carry::project_key(&work_dir(&rig));
    let decoy = canonical_scratch(&rig).join("decoy");
    write(&decoy.join(ID).join("h@v1"), b"elsewhere");
    let root = from.join("file-history");
    assert!(std::fs::remove_dir_all(&root).is_ok(), "the real root goes");
    assert!(
        std::os::unix::fs::symlink(&decoy, &root).is_ok(),
        "and a link takes its place"
    );

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(1), "refused first: out={out} err={err}");
    assert!(
        err.contains("could not carry") && err.contains("is a symbolic link"),
        "the refusal is loud and says what it refused: {err}"
    );
    assert!(
        !to.join("file-history").join(ID).exists(),
        "nothing was read through the link"
    );
    assert!(
        !to.join("projects")
            .join(&key)
            .join(format!("{ID}.jsonl"))
            .exists(),
        "and the conversation never became findable"
    );
    assert!(!rig.dir.join("seed.scout.md").exists(), "no seed: no move");
}

#[test]
fn a_sidecar_ae_cannot_even_stat_is_never_silently_left_behind() {
    // The copy set is BINDING. An `lstat` that fails for any reason but absence
    // is a node ae cannot promise it copied, so it abandons the carry instead
    // of reporting one that is quietly short. (Run as root this fails loudly
    // rather than passing: the mode below stops being a refusal.)
    use std::os::unix::fs::PermissionsExt as _;

    let rig = Rig::new("eacces");
    dead_seat(&rig);
    let to = account(&rig, "b");
    let key = ae::carry::project_key(&work_dir(&rig));
    let closed = account(&rig, "a").join("tasks");
    assert!(
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).is_ok(),
        "the sidecar root closes"
    );

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    let _ = std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700));
    assert_eq!(code, Some(1), "refused first: out={out} err={err}");
    assert!(
        err.contains("could not carry"),
        "the refusal is loud: {err}"
    );
    assert!(
        !to.join("tasks").join(ID).exists()
            && !to
                .join("projects")
                .join(&key)
                .join(format!("{ID}.jsonl"))
                .exists(),
        "a carry that cannot read its whole set delivers none of it"
    );
    assert!(!rig.dir.join("seed.scout.md").exists(), "no seed: no move");
}

#[test]
fn a_target_project_memory_that_is_not_a_directory_is_never_called_kept() {
    // Only a real directory is the target account's own memory. Anything else
    // there is a target ae cannot explain — and calling it "kept" would tell a
    // human their successor is reading a memory that does not exist.
    let rig = Rig::new("memfil");
    dead_seat(&rig);
    let to = account(&rig, "b");
    let key = ae::carry::project_key(&work_dir(&rig));
    let memory = to.join("projects").join(&key).join("memory");
    write(&memory, b"not a directory\n");

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(1), "refused first: out={out} err={err}");
    assert!(
        err.contains("could not carry") && err.contains("memory"),
        "the refusal names what it found: {err}"
    );
    assert!(
        !out.contains("kept, never merged"),
        "a file is not another account's memory: {out}"
    );
    assert_eq!(
        std::fs::read(&memory).ok(),
        Some(b"not a directory\n".to_vec()),
        "and it was not written through"
    );
    assert!(!rig.dir.join("seed.scout.md").exists(), "no seed: no move");
}

#[test]
fn a_seat_whose_resume_marker_cannot_be_written_moves_nothing_at_all() {
    // `clear_slot` removes the marker `_run` reads to choose resume over
    // create, and a carried seat has to have it back. The two files cannot be
    // one write, so the failure is taken BEFORE anything moves: the alternative
    // is a copied store beside a successor that starts a new conversation.
    let rig = Rig::new("marker");
    dead_seat(&rig);
    let to = account(&rig, "b");
    let key = ae::carry::project_key(&work_dir(&rig));
    let marker = rig.dir.join("launch.spawned.0.started");
    assert!(
        std::fs::remove_file(&marker).is_ok(),
        "the seat was started, so the marker was there"
    );
    assert!(
        std::fs::create_dir(&marker).is_ok(),
        "and a directory takes its name"
    );

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_ne!(code, Some(0), "the move refuses: out={out} err={err}");
    assert!(
        !to.join("projects")
            .join(&key)
            .join(format!("{ID}.jsonl"))
            .exists(),
        "and nothing was copied: the refusal comes before the move"
    );
    assert_eq!(
        rig.meta_row("harness_session.spawned.0"),
        ID,
        "the seat is exactly what it was"
    );
    assert_eq!(
        rig.meta_row("config_home.spawned.0"),
        account(&rig, "a").display().to_string(),
        "on the account it was on"
    );
}

#[test]
fn a_clear_that_fails_after_the_marker_leaves_the_seat_able_to_resume() {
    // `clear_slot` removes the start marker FIRST and can fail on a later file.
    // The meta has not moved, so the seat is still its old self — and its old
    // self had that marker. Without it the next start would open a NEW
    // conversation on the account the seat still records.
    let rig = Rig::new("clrfail");
    dead_seat(&rig);
    let marker = rig.dir.join("launch.spawned.0.started");
    let prompt = rig.dir.join("launch.spawned.0.prompt");
    let _ = std::fs::remove_file(&prompt);
    assert!(
        std::fs::create_dir(&prompt).is_ok(),
        "a launch file `clear_slot` cannot remove, AFTER the marker in its order"
    );

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_ne!(code, Some(0), "the move refuses: out={out} err={err}");
    assert!(
        err.contains("could not be cleared") && !err.contains("could not be put back"),
        "it says what failed, and the marker was not one of them: {err}"
    );
    assert!(
        marker.is_file(),
        "the seat can still resume the conversation it records"
    );
    assert_eq!(
        rig.meta_row("harness_session.spawned.0"),
        ID,
        "and nothing about the seat moved"
    );
}
// Frozen NAV acceptance. Append byte-identically to tests/it/reseat_carry.rs.
// Existing helpers run a real private tmux server with external harness fakes.
const AUTO_KEY: &str = "2026-09-25T10:00:00Z";

fn automatic_carry(rig: &Rig, to: &str) -> String {
    use std::io::Write as _;
    let pane = running_seat(rig);
    rig.mark_limited(&pane);
    let config = rig.scratch.join("config");
    let text = std::fs::read_to_string(&config).unwrap_or_else(|why| panic!("config: {why}"));
    std::fs::write(
        config,
        format!("{text}auto_reseat = on\n[auto_reseat]\nfake-claude-a = {to}\n"),
    )
    .unwrap_or_else(|why| panic!("candidate: {why}"));
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), rig.dir.join("send"))
        .unwrap_or_else(|why| panic!("helper: {why}"));
    for (action, reference) in [("limit", ""), (ae::autoreseat::ATTEMPT_ACTION, AUTO_KEY)] {
        let line = format!(
            "{{\"ts\":\"{AUTO_KEY}\",\"actor\":\"watchdog\",\"action\":\"{action}\",\"target\":\"scout\",\"target_slot\":\"spawned.0\",\"target_session\":\"{}\",\"ref\":\"{reference}\"}}\n",
            rig.session
        );
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(rig.dir.join("events.jsonl"))
            .unwrap_or_else(|why| panic!("journal: {why}"))
            .write_all(line.as_bytes())
            .unwrap_or_else(|why| panic!("episode: {why}"));
    }
    pane
}

fn automatic_leg(rig: &Rig) -> (Option<i32>, String) {
    let out = super::cli::ae()
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env("HOME", rig.scratch.join("home"))
        .env("AE_SEND_DEFER_SEC", "0")
        .env_remove("AE_SENDER_OVERRIDE")
        .arg("_auto-reseat")
        .arg(&rig.dir)
        .args(["spawned.0", AUTO_KEY])
        .output()
        .unwrap_or_else(|why| panic!("leg: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn automatic_carried_reseat_gets_one_authorized_continuation_and_keeps_its_conversation() {
    use std::io::Write as _;
    let rig = Rig::new("autokick");
    let pane = automatic_carry(&rig, "fake-claude-b");
    let pending = "PENDING-BODY-MUST-NOT-BE-RESENT";
    write(
        &rig.dir.join("memo.tsv"),
        b"2026-09-25T10:00:00Z\tscout\tparking\tparked scope stays parked\n",
    );
    let memo_before = std::fs::read(rig.dir.join("memo.tsv")).expect("memo");
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .open(rig.dir.join("events.jsonl"))
        .expect("journal");
    writeln!(log, "{{\"ts\":\"{AUTO_KEY}\",\"actor\":\"scout\",\"actor_slot\":\"spawned.0\",\"actor_session\":\"{}\",\"action\":\"ask\",\"target\":\"lead\",\"target_slot\":\"main\",\"target_session\":\"{}\",\"ref\":\"ae-20260925T100000Z-00000001\",\"summary\":\"{pending}\"}}", rig.session, rig.session).expect("pending request");
    let (code, err) = automatic_leg(&rig);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        rig.tool_pid(&pane, "claude").is_some(),
        "replacement observed"
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    let transcript = account(&rig, "b")
        .join("projects")
        .join(ae::carry::project_key(&work_dir(&rig)))
        .join(format!("{ID}.jsonl"));
    assert_eq!(
        std::fs::read(transcript).expect("carried bytes"),
        TRANSCRIPT
    );
    assert!(
        rig.launched().contains(&format!("--resume {ID}")),
        "{}",
        rig.launched()
    );
    let received = rig.received();
    assert_eq!(
        received.matches("⟦ae:").count(),
        1,
        "one continuation: {received}"
    );
    let words = received.to_lowercase();
    for part in [
        "reseat",
        "auto",
        "state",
        "pending",
        "request",
        "memo",
        "brief",
        "authorized",
        "wait",
        "park",
    ] {
        assert!(
            words.contains(part),
            "continuation missing {part}: {received}"
        );
    }
    assert!(
        !received.contains(pending),
        "never replay pending request bodies"
    );
    assert!(
        !received.contains("seed pack"),
        "carried history needs no second seed"
    );
    assert_eq!(
        std::fs::read(rig.dir.join("memo.tsv")).expect("memo"),
        memo_before
    );
    let events = rig.events();
    assert_eq!(
        events.matches(pending).count(),
        1,
        "pending ledger preserved"
    );
    assert!(!events.contains("\"action\":\"reply\""), "no forged answer");
    let launches = rig.launched();
    let _ = automatic_leg(&rig);
    assert_eq!(rig.received(), received, "closed episode cannot kick twice");
    assert_eq!(rig.launched(), launches, "no second move");
}

#[test]
fn fresh_automatic_and_manual_carried_reseats_do_not_get_a_second_continuation() {
    let manual = Rig::new("manualnokick");
    dead_seat(&manual);
    let (code, out, err) = reseat(&manual, "fake-claude-b");
    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        manual.received().is_empty(),
        "manual carried reseat unchanged"
    );
    let fresh = Rig::new("freshnokick");
    automatic_carry(&fresh, "fake-opencode");
    let (code, err) = automatic_leg(&fresh);
    assert_eq!(code, Some(0), "{err}");
    let received = fresh.received();
    assert_eq!(
        received.matches("⟦ae:").count(),
        1,
        "one seed only: {received}"
    );
    assert_eq!(received.matches("## 10. successor instructions").count(), 1);
}

#[test]
fn a_blocked_auto_continuation_leaves_the_move_intact_and_reports_an_explicit_next_step() {
    for (tag, draft) in [("kickdraft", true), ("kickunreadable", false)] {
        let rig = Rig::new(tag);
        let pane = automatic_carry(&rig, "fake-claude-b");
        // Only the resumed external fake opens a draft/unreadable composer. The old
        // seat remains eligible for reseat; delivery must respect the new one.
        let script = rig.scratch.join("claude.pl");
        let fake = std::fs::read_to_string(&script).expect("fake");
        let changed = if draft {
            let on_resume = format!(
                "use strict;\nif (grep {{ $_ eq '--resume' }} @ARGV) {{ open(my $f, '>', '{}') or die; close($f); }}",
                rig.scratch.join("__DRAFT__").display()
            );
            fake.replacen("use strict;", &on_resume, 1)
        } else {
            assert!(fake.contains("my $frame = 1;"));
            fake.replacen(
                "my $frame = 1;",
                "my $frame = (grep { $_ eq '--resume' } @ARGV) ? 0 : 1;",
                1,
            )
        };
        std::fs::write(script, changed).expect("resumed fake");
        let (_, err) = automatic_leg(&rig);
        assert_eq!(
            rig.meta_row("profile.spawned.0"),
            "fake-claude-b",
            "move intact: {err}"
        );
        assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
        assert!(
            rig.tool_pid(&pane, "claude").is_some(),
            "replacement stays up"
        );
        assert!(
            rig.received().is_empty(),
            "draft/unreadable gets no paste: {}",
            rig.received()
        );
        let events = rig.events();
        let chat: Vec<_> = events
            .lines()
            .filter_map(|line| ae::events::Event::parse_line(line).ok())
            .filter(|event| event.action == "chat")
            .collect();
        assert_eq!(chat.len(), 1, "one truthful notice: {events}");
        let notice = chat[0]
            .summary
            .as_deref()
            .unwrap_or_default()
            .to_lowercase();
        assert!(
            notice.contains("moved") && notice.contains("nudge"),
            "{notice}"
        );
        assert!(
            notice.contains("unconfirmed")
                || notice.contains("refused")
                || notice.contains("undelivered"),
            "{notice}"
        );
        assert!(
            notice.contains("next:") && !notice.contains("next: nothing"),
            "explicit recovery: {notice}"
        );
        assert!(
            !notice.contains("move failed")
                && !notice.contains("relaunch")
                && !notice.contains("reseat it"),
            "never suggest another move: {notice}"
        );
        let launches = rig.launched();
        let _ = automatic_leg(&rig);
        assert_eq!(rig.launched(), launches, "no automatic retry move");
        assert_eq!(
            rig.events(),
            events,
            "failure already observable; no duplicate retry"
        );
    }
}
#[test]
fn a_failed_continuation_keeps_status_and_safe_recovery_with_maximum_agent_names() {
    use ae::autoreseat::{Ending, Fate, Move, NOTICE_CHARS, Nudge, notice};
    let agent = "n".repeat(64);
    assert!(ae::config::is_agent_name(&agent));
    let profile = "p".repeat(64);
    let model = "m".repeat(100);
    for (nudge, status, guard) in [
        (
            Nudge::Unconfirmed,
            "unconfirmed",
            "only if the nudge still sits in its input box",
        ),
        (
            Nudge::Refused,
            "refused or unrecorded",
            "only if no nudge reached its pane",
        ),
    ] {
        let moved = Move {
            from: &profile,
            to: &profile,
            tool: ("claude", "claude"),
            model: (&model, &model),
            fate: Fate::Carried,
            nudge: Some(nudge),
            critical: true,
            dirty: true,
            cause: "",
        };
        let shown = notice("aedev", &agent, &Ending::Moved(moved));
        assert!(shown.chars().count() <= NOTICE_CHARS);
        assert!(
            shown.contains("continuation nudge") && shown.contains(status),
            "{shown}"
        );
        assert!(shown.contains("Next:") && shown.contains("peek"), "{shown}");
        assert!(
            shown.contains(guard),
            "safe resend condition clipped: {shown}"
        );
    }
}
#[test]
fn runparsed_a_clear_failure_says_the_carried_copy_is_inert_and_the_marker_is_back() {
    let rig = Rig::new("rpcarryclear");
    dead_seat(&rig);
    let marker = rig.dir.join("launch.spawned.0.started");
    let prompt = rig.dir.join("launch.spawned.0.prompt");
    assert!(std::fs::create_dir(&prompt).is_ok());
    let meta = rig.meta();
    let events = rig.events();

    let (code, out, err) = reseat(&rig, "fake-claude-b");

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        out.starts_with(&format!("copied the files of conversation {ID} from ")),
        "{out}"
    );
    assert!(err.ends_with("— the seat was not moved and 'scout' still records profile 'fake-claude-a'. Its start marker is back; the copy already in the other account is inert, since no record names it.\n"), "{err}");
    assert!(marker.is_file());
    assert!(prompt.is_dir());
    assert_eq!(rig.meta(), meta);
    assert_eq!(rig.events(), events);
    let copied = account(&rig, "b")
        .join("projects")
        .join(ae::carry::project_key(&work_dir(&rig)))
        .join(format!("{ID}.jsonl"));
    assert_eq!(std::fs::read(copied).unwrap_or_default(), TRANSCRIPT);
    assert!(!rig.dir.join("seed.scout.md").exists());
    assert!(rig.received().is_empty());
}
include!("seatinc_move_spec.rs");

const CONSENT2354: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-team-80x24.txt");
const CONSENT_STOP: &str = "stopped at the account-consent dialog";

// A vendor playback starts only on an exact resume. The measured dialog is
// its initial frame. The test fake changes the glyph alone on Down. Its
// successful transition replays a separately measured ready composer; this
// is not evidence of the vendor's actual post-copy transition.
const CONSENT_PLAYBACK: &str = r#"use strict;
use warnings;
my $root = '__ROOT__';
my $mode = '__MODE__';
my $journal = '__JOURNAL__';
my $meta = '__META__';
my $glyph = "\xe2\x9d\xaf";
sub read_raw { open(my $f, '<:raw', $_[0]) or die; local $/; return <$f>; }
sub paint_consent {
    my ($frame, $witness) = @_;
    $frame =~ s/\r?\n/\r\n/g;
    print "\e[H\e[2J", $frame;
    $witness = 'This session belongs to another organization'
        if $frame =~ /^  This session belongs to another organization\r?$/m;
    drawn($witness);
}
# The external tool reports its own birth. Never consult a login or a vendor home.
require Cwd;
my ($resume) = map { $ARGV[$_+1] } grep { $ARGV[$_] eq '--resume' } 0..$#ARGV;
die 'resume id' unless defined $resume && $resume =~ /^[a-f0-9-]{36}$/;
my $scenario = -e "$root/fork-scenario" ? read_raw("$root/fork-scenario") : 'move';
my $home = $scenario eq 'other-ready' ? "$root/home-keep" : "$root/home-b";
$home = "$root/home-a" if $mode eq 'relaunch';
die 'private store' unless -d $home;
my $project = "$home/projects/__KEY__";
my $child_id = '__CHILD__';
my $record = "$home/sessions/$$.json";
my ($domain, $born);
if ($^O eq 'linux') {
    my $stat = read_raw("/proc/$$/stat");
    $stat =~ s/^.*\) // or die 'stat comm';
    $born = (split / /, $stat)[19];
    $domain = 'linux::' . (readlink("/proc/$$/ns/pid") or die 'pid namespace');
    $born++ if $scenario eq 'wrong-start';
} else {
    local $ENV{TZ} = 'UTC0';
    local $ENV{LC_ALL} = 'C';
    $domain = 'darwin';
    $born = `/bin/ps -p $$ -o lstart=`;
    $born =~ s/^\s+|\s+$//g;
    die 'birth' unless length $born;
    $born = 'Sat Jan  1 00:00:00 2000' if $scenario eq 'wrong-start';
}
my $cwd = Cwd::getcwd();
$cwd =~ s/(["\\])/\\$1/g;
sub fork_publish {
    my ($id) = @_;
    open(my $tmp, '>:raw', "$record.tmp") or die 'scratch process';
    print $tmp qq|{"pid":$$,"procStart":"$born","pidDomain":"$domain","kind":"interactive","cwd":"$cwd","sessionId":"$id"}\n|;
    close($tmp) or die 'finish record';
    rename("$record.tmp", $record) or die 'publish record';
}
# Drift before drawing the next selection. The seat, launch, pane, cwd,
# process birth, dialog text and roster are unchanged.
sub fork_drift {
    my ($step) = @_;
    if ($scenario eq "missing-$step") { unlink $record or die 'remove witness'; }
    if ($scenario eq "foreign-$step") { fork_publish('bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'); }
}
sub fork_finish {
    return unless $scenario eq 'move' || $scenario eq 'lost' || $scenario eq 'human' || $scenario eq 'watch-first';
    open(my $new, '>:raw', "$project/$child_id.jsonl") or die 'scratch leaf';
    print $new qq|{"type":"user","sessionId":"$child_id","forkedFrom":{"sessionId":"$resume","messageUuid":"eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"}}\n|;
    close($new) or die 'finish leaf';
    if ($scenario eq 'lost') { unlink $record or die 'lost record'; }
    else { fork_publish($child_id); }
}
mkdir "$home/sessions" unless -d "$home/sessions";
if ($scenario eq 'other-ready') {
    open(my $leaf, '>:raw', "$project/$child_id.jsonl") or die 'unrelated root';
    print $leaf qq|{"type":"user","sessionId":"$child_id"}\n|;
    close($leaf) or die 'finish unrelated root';
    fork_publish($child_id);
} else {
    fork_publish($scenario eq 'foreign' ? 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb' : $resume)
        unless $scenario eq 'missing';
}
my @rows = split(/\n/, read_raw("$root/consent-frame"), -1);
my @options = grep { $rows[$_] =~ /^(?:    |  $glyph )(?:Exit Claude Code|Change login|Copy to |Continue, and don't ask again for )/ } 0..$#rows;
my ($selection) = grep { $rows[$options[$_]] =~ /^  $glyph / } 0..$#options;
# An unapproved resume can open directly on the second question.
my $back = !@options && (grep { /^    Continue$/ } @rows) && (grep { /^  $glyph Go Back$/ } @rows);
die 'fixture options' unless $back || @options == 3 || @options == 4;
$selection = -1 unless defined $selection;
my $receipt = "$root/consent-received";
open(my $input, '>', $receipt) or die;
close($input);
open(my $start, '>', "$root/consent-start") or die; print $start "$$\n"; close($start);
open(my $startmeta, '>:raw', "$root/consent-meta-start") or die; print $startmeta read_raw($meta); close($startmeta);
sub paint_start_frame {
    my ($stage) = @_;
    if ($stage eq 'splash') {
        paint_consent('fixture startup splash', 'fixture startup splash');
    } elsif ($stage eq 'dialog') {
        paint_consent(join("\n", @rows), $back ? 'Copy this session to ' : 'This session belongs to another account');
    } elsif ($stage eq 'idle-a' || $stage eq 'idle-b') {
        my $frame = read_raw("$root/consent-idle");
        $frame =~ s/\[redacted live transcript\]/fixture $stage/ or die 'startup fixture idle marker';
        paint_consent($frame, "fixture $stage");
    } else {
        die 'startup fixture stage';
    }
}
my $initial = $mode eq 'read-window' ? 'splash' : $mode eq 'steady-idle' ? 'idle-a' : 'dialog';
paint_start_frame($initial);
my $phase = $back ? 1 : 0;
my $pending = '';
my $answered = 0;
while (1) {
    last if -e "$root/__EXIT__";
    my $ready = ''; vec($ready, fileno(STDIN), 1) = 1;
    if (select($ready, undef, undef, 0.05) > 0) {
        last unless sysread(STDIN, my $chunk, 4096);
        if (!-e "$root/consent-pre-key") {
            open(my $pre, '>:raw', "$root/consent-pre-key") or die; print $pre read_raw($journal); close($pre);
        }
        my $wire_path = $answered ? "$root/consent-continued" : $receipt;
        open(my $wire, '>>:raw', $wire_path) or die;
        print $wire $chunk; close($wire);
        $pending .= $chunk;
        while (length $pending) {
            # The live second question consumes its own keys. Even a wrong
            # Enter stays on the receipt and can never produce a ready frame.
            if ($phase) {
                if ($pending =~ s/^\e(?:\[|O)A//) {
                    if ($phase == 1) {
                        my $next = read_raw("$root/second-up");
                        $phase = $next =~ /^  $glyph Continue\r?$/m ? 2 : 3;
                        if (-e "$root/copy-replace-after-up") {
                            my $changed = read_raw($meta);
                            $changed =~ s/^launch_id\.spawned\.0=.*$/launch_id.spawned.0=changed-after-up/m or die 'initial launch';
                            open(my $newmeta, '>:raw', $meta) or die;
                            print $newmeta $changed; close($newmeta) or die;
                        }
                        fork_drift('up');
                        paint_consent($next, 'after Up');
                    }
                    next;
                }
                last if $pending =~ /^\e(?:\[|O)?$/;
                if ($pending =~ s/^[\r\n]//) {
                    if ($phase == 2 && $mode eq 'org-second') {
                        $phase = 0;
                        $answered = 1;
                        fork_finish();
                        if ($scenario eq 'watch-first') {
                            # The daemon must win while ae still sees the second question.
                            require Time::HiRes;
                            my $clock = Time::HiRes::CLOCK_MONOTONIC();
                            my $start = Time::HiRes::clock_gettime($clock);
                            open(my $flag, '>', "$root/fork-published") or die;
                            close($flag) or die;
                            my $until = time + 60;
                            until (-e "$root/fork-release") {
                                die 'no release after watchdog' if time >= $until;
                                select(undef, undef, undef, 0.01);
                            }
                            my $elapsed = Time::HiRes::clock_gettime($clock) - $start;
                            open(my $timing, '>', "$root/fork-time") or die;
                            printf $timing "%.3f s", $elapsed;
                            close($timing) or die;
                        }
                        paint_consent(read_raw("$root/consent-idle"), 'done');
                    }
                    next;
                }
                substr($pending, 0, 1, '');
                next;
            }
            if ($pending =~ s/^\e(?:\[|O)B//) {
                next if $answered || $mode eq 'stay';
                $rows[$options[$selection]] =~ s/^  $glyph /    /;
                $selection = ($selection + 1) % scalar(@options);
                $selection = 3 if $mode eq 'org-jump' && $selection == 1;
                if ($mode eq 'org-edit' && $selection == 1) {
                    $rows[$options[3]] =~ s/don't ask again/do not ask again/ or die 'fourth option';
                }
                $rows[$options[$selection]] =~ s/^    /  $glyph /;
                if ($mode eq 'restart-tool' && $selection == 1) {
                    # Keep the pane and the exact dialog state. The original process
                    # becomes a non-tool waiter; only its child paints Change login.
                    pipe(my $ready, my $writer) or die 'restart pipe';
                    my $child = fork();
                    die 'restart fork' unless defined $child;
                    if ($child) {
                        exec '/usr/bin/perl', '-e', 'waitpid($ARGV[0], 0)', $child;
                        die 'restart supervisor';
                    }
                    close($writer);
                    # The other writer closes on exec, before we draw the next frame.
                    die 'restart handoff' unless (sysread($ready, my $byte, 1) // -1) == 0;
                    close($ready);
                    my $pidfile = "$root/consent-restarted";
                    open(my $pid, '>', "$pidfile.tmp") or die 'restart pid';
                    print $pid "$$\n";
                    close($pid) or die 'restart pid write';
                    rename("$pidfile.tmp", $pidfile) or die 'restart pid publish';
                }
                if ($mode eq 'login-change' && $selection == 1) {
                    # The login and the Copy destination change together. Keep the
                    # measured widths, wrapping, option order and selection.
                    for my $row (@rows) {
                        $row =~ s/a-very-long-user-name\@example\.com/b-very-long-user-name\@example.com/g;
                    }
                }
                if ($mode eq 'drift' && $selection == 2) {
                    $rows[$options[$selection]] =~ s/Copy to /Copy elsewhere /;
                }
                fork_drift('down');
                paint_consent(join("\n", @rows), 'This session belongs to another account');
                next;
            }
            last if $pending =~ /^\e(?:\[|O)?$/;
            if ($pending =~ s/^[\r\n]//) {
                next if $answered;
                if ($selection != 2 || $mode eq 'drift') { exit 44; }
                if ($mode eq 'vanish') { paint_consent('initializing', 'initializing'); next; }
                next if $mode eq 'remain';
                if (-e "$root/second-back") {
                    $phase = 1;
                    fork_drift('first');
                    paint_consent(read_raw("$root/second-back"), 'second question');
                    next;
                }
                $answered = 1;
                if ($mode eq 'replace-start' || $mode eq 'replace-conversation') {
                    my $changed = read_raw($meta);
                    if ($mode eq 'replace-start') {
                        $changed =~ s/^launch_id\.spawned\.0=.*$/launch_id.spawned.0=changed-after-key/m;
                    } else {
                        $changed =~ s/^harness_session\.spawned\.0=.*$/harness_session.spawned.0=33333333-3333-4333-8333-333333333333/m;
                    }
                    open(my $newmeta, '>:raw', $meta) or die; print $newmeta $changed; close($newmeta);
                }
                fork_finish();
                paint_consent(read_raw("$root/consent-idle"), 'done');
                next;
            }
            substr($pending, 0, 1, '');
        }
    }
    # A key press by the owner is external to ae. It changes no fake stdin log.
    if ($scenario eq 'human' && -e "$root/human-enter") {
        unlink "$root/human-enter" or die 'manual Enter';
        fork_finish();
        $answered = 1;
        paint_consent(read_raw("$root/consent-idle"), 'done');
    }
    if (-e "$root/consent-start-frame") {
        my $stage = read_raw("$root/consent-start-frame");
        unlink "$root/consent-start-frame" or die 'startup fixture request';
        paint_start_frame($stage);
    }
    if (-e "$root/consent-repaint-exit") {
        unlink "$root/consent-repaint-exit";
        @rows = split(/\n/, read_raw("$root/consent-frame"), -1);
        $selection = 0;
        paint_consent(join("\n", @rows), 'This session belongs to another account');
        open(my $ack, '>', "$root/consent-repainted") or die; close($ack);
    }
    if (-e "$root/consent-received.drain") {
        unlink "$root/consent-received.drain";
        open(my $done, '>', "$root/consent-received.drained") or die; close($done);
    }
}
bye();
"#;

pub(super) fn consent_on_resume(rig: &Rig) -> PathBuf {
    consent_on_resume_frame(rig, CONSENT2354, "normal")
}

#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn consent_on_resume_frame(rig: &Rig, frame: &str, mode: &str) -> PathBuf {
    write(&rig.scratch.join("consent-frame"), frame.as_bytes());
    write(
        &rig.scratch.join("consent-idle"),
        include_bytes!("../fixtures/harness-state/claude-idle-167x40.txt"),
    );
    let playback = rig.scratch.join("consent-playback.pl");
    write(
        &playback,
        CONSENT_PLAYBACK
            .replace("__ROOT__", &rig.scratch.display().to_string())
            .replace("__MODE__", mode)
            .replace("__CHILD__", FORK_CHILD)
            .replace("__KEY__", &ae::carry::project_key(&work_dir(rig)))
            .replace(
                "__JOURNAL__",
                &rig.dir.join("events.jsonl").display().to_string(),
            )
            .replace("__META__", &rig.dir.join("meta").display().to_string())
            .as_bytes(),
    );
    let script = rig.scratch.join("claude.pl");
    let fake = std::fs::read_to_string(&script).expect("external fake");
    let exec = format!(
        "if (grep {{ $_ eq '--resume' }} @ARGV) {{ do '{}'; die $@ || $!; }}",
        playback.display()
    );
    let changed = fake.replacen(
        "my $shown = busy_now();",
        &format!("{exec}\nmy $shown = busy_now();"),
        1,
    );
    assert_ne!(changed, fake, "the external fake was changed");
    write(&script, changed.as_bytes());
    rig.scratch.join("consent-received")
}

fn assert_consent_successor(rig: &Rig, pane: &str, profile: &str, receipt: &Path) {
    crate::support::observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", pane],
        std::time::Instant::now() + crate::support::SETUP_WAIT,
        |frame| frame.contains("This session belongs to another account"),
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), profile);
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    assert!(rig.launched().contains(&format!("--resume {ID}")));
    assert!(
        rig.tool_pid(pane, "claude").is_some(),
        "successor remains live"
    );
    assert!(rig.capture(pane).contains("❯ Exit Claude Code"));
    assert_consent_receipt_empty(receipt);
}

#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn consent_wire(receipt: &Path) -> Vec<u8> {
    let drained = receipt.with_extension("drained");
    let _ = std::fs::remove_file(&drained);
    write(&receipt.with_extension("drain"), b"yes");
    let deadline = std::time::Instant::now() + crate::support::SETUP_WAIT;
    while !drained.is_file() {
        assert!(
            std::time::Instant::now() < deadline,
            "stdin drain not acknowledged"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::fs::read(receipt).expect("successor receipt")
}

pub(super) fn assert_consent_receipt_empty(receipt: &Path) {
    assert_eq!(consent_wire(receipt), b"", "zero bytes into the dialog");
}

fn assert_consent_report(rig: &Rig, code: Option<i32>, output: &str, target: &str) {
    assert_eq!(code, Some(3), "{output}");
    for part in [CONSENT_STOP, "scout", target, "answer", "pane", "undo"] {
        assert!(output.contains(part), "missing {part:?}: {output}");
    }
    let old_home = account(rig, "a");
    assert!(
        if target == "fake-claude-a" {
            output.contains(&*old_home.to_string_lossy())
        } else {
            output.contains("fake-claude-a") || output.contains(&*old_home.to_string_lossy())
        },
        "known origin: {output}"
    );
    assert!(!output.contains("a-very-long-user-name@example.com"));
    let journal = rig.events();
    assert!(!journal.contains("@example.com"));
    assert!(
        journal.contains(CONSENT_STOP),
        "durable stopped report: {journal}"
    );
    assert!(
        !journal.contains("\"action\":\"auto-reseat-done\""),
        "no successful auto move: {journal}"
    );
}

#[test]
fn consent2354_reseat_reports_a_committed_move_held_for_the_human() {
    let rig = Rig::new("consentmove");
    let pane = dead_seat(&rig);
    let receipt = consent_on_resume(&rig);
    let (code, out, err) = reseat(&rig, "fake-claude-b");
    assert_consent_successor(&rig, &pane, "fake-claude-b", &receipt);
    assert_consent_report(&rig, code, &format!("{out}\n{err}"), "fake-claude-b");
    assert!(
        !out.lines().any(|line| line.starts_with("reseated ")),
        "no success line: {out}"
    );
    assert_eq!(
        std::fs::read(
            account(&rig, "b")
                .join("projects")
                .join(ae::carry::project_key(&work_dir(&rig)))
                .join(format!("{ID}.jsonl"))
        )
        .expect("carried file"),
        TRANSCRIPT
    );
}

#[test]
fn consent2354_relaunch_reports_the_held_exact_resume() {
    let rig = Rig::new("consentrelaunch");
    let pane = dead_seat(&rig);
    let receipt = consent_on_resume_frame(&rig, CONSENT2354, "relaunch");
    let (code, out, err) = rig.run("_relaunch", &["scout"]);
    assert_consent_successor(&rig, &pane, "fake-claude-a", &receipt);
    assert_consent_report(&rig, code, &format!("{out}\n{err}"), "fake-claude-a");
}

#[test]
fn consent2354_automatic_move_closes_the_attempt_without_success_or_retry() {
    let rig = Rig::new("consentauto");
    let pane = automatic_carry(&rig, "fake-claude-b");
    let receipt = consent_on_resume(&rig);
    let (code, err) = automatic_leg(&rig);
    assert_consent_successor(&rig, &pane, "fake-claude-b", &receipt);
    assert_consent_report(&rig, code, &err, "fake-claude-b");
    let events: Vec<_> = rig
        .events()
        .lines()
        .filter_map(|line| ae::events::Event::parse_line(line).ok())
        .collect();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.action == ae::autoreseat::ATTEMPT_ACTION)
            .count(),
        1
    );
    assert!(
        !events
            .iter()
            .any(|event| event.action == "auto-reseat-notice"
                && event.target.as_deref() == Some("scout")),
        "no continuation"
    );
    let episode = ae::autoreseat::episode(&events, &rig.session, "spawned.0", "scout");
    let clear = ae::autoreseat::Pane {
        frame: ae::autoreseat::Frame::Clear,
        human_prompt: false,
        client_input: None,
        login: false,
    };
    let future = ae::time::Timestamp::now().epoch() + 86_400;
    assert_eq!(
        ae::autoreseat::decide(episode.as_ref(), 0, &clear, future),
        ae::autoreseat::Decision::Rest,
        "even after the human clears the dialog, this committed move is terminal"
    );
    let launched = rig.launched();
    let _ = automatic_leg(&rig);
    assert_eq!(rig.launched(), launched, "no second move");
    assert_consent_receipt_empty(&receipt);
}

const COPY_SOURCE: &str = "copy-source";
const COPY_TARGET: &str = "copy-target";
const COPY_PAIR: &str = "copy-source, copy-target";
const COPY_WIDE: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-team-120x40.txt");
const COPY_MAX: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-max-120x40.txt");
const COPY_OLD: &str = include_str!(
    "../fixtures/claude-copy-session/claude-copy-session-account-2026-12-21-80col.txt"
);

// Client labels deliberately differ from both profile names and store names.
// The successor resolves its client through a real [clients] config row.
#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn stamp_session(rig: &Rig) {
    // A real launch publishes the session incarnation and stamps its private
    // tmux session. The generic reseat rig predates that proof; the dispatcher
    // and orchestrator rigs already supply their own incarnation.
    if rig.meta_row("session_id").is_empty() {
        let session_id = "55555555-5555-4555-8555-555555555555";
        let mut meta = rig.meta();
        assert!(!meta.lines().any(|line| line.starts_with("session_id=")));
        writeln!(meta, "session_id={session_id}").expect("fixture session id");
        write(&rig.dir.join("meta"), meta.as_bytes());
        assert!(
            rig.tmux(&[
                "set-option",
                "-t",
                &rig.session,
                "@ae_session_uuid",
                session_id,
            ])
            .0,
            "the session's incarnation stamp"
        );
    }
    assert_eq!(
        rig.pane_fact(&rig.main_pane, "#{@ae_session_uuid}"),
        rig.meta_row("session_id"),
        "the fixture session and its meta agree"
    );
}

#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
pub(super) fn consent_clients(rig: &Rig, allow: &str, ambiguous: bool) {
    stamp_session(rig);
    let config = rig.scratch.join("config");
    let mut body = std::fs::read_to_string(&config).expect("fixture config");
    let binary = rig.scratch.join("tools/claude");
    let script = rig.scratch.join("claude.pl");
    for (name, client) in [("a", COPY_SOURCE), ("b", COPY_TARGET)] {
        let prefix = format!("fake-claude-{name} = ");
        let row = body
            .lines()
            .find(|line| line.starts_with(&prefix))
            .expect("fixture profile")
            .to_owned();
        let suffix = row
            .split_once("claude.pl")
            .expect("fake script in profile")
            .1;
        body = body.replacen(
            &row,
            &format!("{prefix}\"{client} {}{suffix}", script.display()),
            1,
        );
        assert!(std::fs::create_dir_all(account(rig, name)).is_ok());
    }
    body = body.replace(
        "[workspace]\n",
        &format!("[workspace]\naccount_copy = {allow}\n"),
    );
    let _ = write!(
        body,
        "\n[clients]\n{COPY_SOURCE} = {} config_home={}\n{COPY_TARGET} = {} config_home={}\n",
        binary.display(),
        account(rig, "a").display(),
        binary.display(),
        account(rig, "b").display()
    );
    if ambiguous {
        let _ = writeln!(
            body,
            "copy-alias = {} config_home={}",
            binary.display(),
            account(rig, "a").display()
        );
    }
    write(&config, body.as_bytes());
}

fn copy_selection(frame: &str, choice: &str) -> String {
    frame
        .replace("❯ Exit Claude Code", "  Exit Claude Code")
        .replace(&format!("  {choice}"), &format!("❯ {choice}"))
}

#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
pub(super) fn assert_authorized_copy(
    rig: &Rig,
    (pane, slot, seat, id): (&str, &str, &str, &str),
    receipt: &Path,
    wire: &[u8],
    prior_pid: Option<u32>,
) {
    let shown = crate::support::observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", pane],
        std::time::Instant::now() + crate::support::SETUP_WAIT,
        |frame| frame.contains("cache warm") || frame.contains(" ready (Branch) "),
    );
    assert!(!shown.contains("This session belongs to another account"));
    assert_eq!(rig.meta_row(&format!("profile.{slot}")), "fake-claude-b");
    assert_eq!(rig.meta_row(&format!("harness_session.{slot}")), FORK_CHILD);
    assert_eq!(
        rig.meta_row(&format!("harness_session_prior.{slot}"))
            .split(',')
            .next_back(),
        Some(format!("claude:{id}").as_str())
    );
    assert_eq!(
        rig.meta_row(&format!("config_home.{slot}")),
        account(rig, "b").display().to_string(),
        "the successor records the globally declared target store"
    );
    let override_prefix = format!("client.{slot}=");
    assert!(
        !rig.meta()
            .lines()
            .any(|row| row.starts_with(&override_prefix)),
        "a bare-profile move records no explicit client override"
    );
    assert!(rig.launched().contains(&format!("--resume {id}")));
    let pid = rig
        .tool_pid(pane, "claude")
        .expect("successor remains live");
    let drawn_pid =
        std::fs::read_to_string(rig.scratch.join("consent-start")).expect("first drawing PID");
    assert_eq!(drawn_pid.trim().parse::<u32>().expect("PID"), pid);
    let start_meta = std::fs::read_to_string(rig.scratch.join("consent-meta-start"))
        .expect("first drawing launch");
    let prefix = format!("launch_id.{slot}=");
    let launch = start_meta
        .lines()
        .find_map(|row| row.strip_prefix(&prefix))
        .expect("the launch generation");
    assert_eq!(rig.meta_row(&format!("launch_id.{slot}")), launch);
    if let Some(old) = prior_pid {
        assert_ne!(pid, old, "move replaced the predecessor");
    }
    assert_eq!(consent_wire(receipt), wire, "only the measured keys");
    let journal = rig.events();
    let events: Vec<_> = journal
        .lines()
        .filter_map(|row| ae::events::Event::parse_line(row).ok())
        .collect();
    let reservations: Vec<_> = events
        .iter()
        .filter(|row| row.action == "account-copy-reserved")
        .collect();
    assert_eq!(reservations.len(), 1, "one reservation: {journal}");
    let success: Vec<_> = events
        .iter()
        .filter(|row| row.action == "account-copy")
        .collect();
    let [success] = success.as_slice() else {
        panic!("one successful copy: {journal}");
    };
    assert_eq!(success.target.as_deref(), Some(seat));
    let summary = success.summary.as_deref().unwrap_or_default();
    for part in [COPY_SOURCE, COPY_TARGET, "copy and continue"] {
        assert!(summary.contains(part), "missing {part}: {summary}");
    }
    assert!(
        !journal.contains("@example.com"),
        "account identity stays out of the journal"
    );
    assert!(!events.iter().any(|row| row.action == "account-copy-failed"));
    let key_events: Vec<_> = events
        .iter()
        .filter(|row| row.action == "account-copy-key")
        .collect();
    let expected_keys = wire
        .iter()
        .filter(|&&byte| matches!(byte, b'A' | b'B' | b'\r'))
        .count();
    assert_eq!(
        key_events.len(),
        expected_keys,
        "one row per actual key: {journal}"
    );
    let before_key = std::fs::read_to_string(rig.scratch.join("consent-pre-key"))
        .expect("first-key journal receipt");
    assert!(
        before_key.contains("account-copy-reserved"),
        "reserve before any key: {before_key}"
    );
    assert!(!before_key.contains("\"action\":\"account-copy\""));
}

#[test]
fn consent2354_allowed_distinct_clients_copy_only_the_measured_option() {
    // Each selection gives a different independent key oracle. Never Enter
    // from Exit or Change login. The 2.1.353 fixture remains measured too.
    for (tag, frame, selected, wire) in [
        (
            "copy-exit",
            CONSENT2354,
            "Exit Claude Code",
            &b"\x1b[B\x1b[B\r"[..],
        ),
        ("copy-change", COPY_WIDE, "Change login", &b"\x1b[B\r"[..]),
        ("copy-ready", COPY_MAX, "Copy to ", &b"\r"[..]),
        (
            "copy-old",
            COPY_OLD,
            "Exit Claude Code",
            &b"\x1b[B\x1b[B\r"[..],
        ),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        consent_clients(&rig, "copy-source, missing-client, copy-target", false);
        let receipt = consent_on_resume_frame(&rig, &copy_selection(frame, selected), "normal");
        let (code, out, err) = reseat(&rig, "fake-claude-b");
        assert_eq!(code, Some(0), "{tag}: {out}\n{err}");
        assert!(
            out.contains("conversation copied")
                && out.contains(COPY_SOURCE)
                && out.contains(COPY_TARGET),
            "{out}"
        );
        assert!(!out.contains("@example.com") && !err.contains("@example.com"));
        assert_authorized_copy(
            &rig,
            (&pane, "spawned.0", "scout", ID),
            &receipt,
            wire,
            None,
        );
    }
}

fn assert_copy_held(
    rig: &Rig,
    pane: &str,
    receipt: &Path,
    result: &(Option<i32>, String, String),
) -> String {
    let (code, out, err) = result;
    let report = format!("{out}\n{err}");
    assert_eq!(*code, Some(3), "{report}");
    assert!(report.contains(CONSENT_STOP), "{report}");
    assert!(report.contains("answer") && report.contains("pane") && report.contains("undo"));
    assert!(!report.contains("@example.com"));
    assert!(
        rig.tool_pid(pane, "claude").is_some(),
        "successor remains live"
    );
    let journal = rig.events();
    assert!(
        !journal.contains("\"action\":\"account-copy\""),
        "no successful copy: {journal}"
    );
    assert!(!journal.contains("@example.com"));
    assert!(receipt.is_file(), "the successor drew its dialog");
    report
}

#[test]
fn orgform_two_listed_clients_cannot_authorize_an_unlisted_endpoint() {
    // The move is always source -> target. The third client has a real,
    // distinct store so neither refusal depends on an invalid config.
    for (tag, allow) in [
        ("copy-no-target", "copy-source, copy-other"),
        ("copy-no-source", "copy-other, copy-target"),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        consent_clients(&rig, allow, false);
        let config = rig.scratch.join("config");
        let body = std::fs::read_to_string(&config).unwrap_or_else(|why| panic!("config: {why}"));
        let other = account(&rig, "c");
        assert!(std::fs::create_dir_all(&other).is_ok());
        write(
            &config,
            format!(
                "{body}copy-other = {} config_home={}\n",
                rig.scratch.join("tools/claude").display(),
                other.display()
            )
            .as_bytes(),
        );
        let receipt = consent_on_resume(&rig);
        let result = reseat(&rig, "fake-claude-b");
        assert_copy_held(&rig, &pane, &receipt, &result);
        assert_consent_receipt_empty(&receipt);
        let journal = rig.events();
        assert!(
            !journal.contains("account-copy-reserved"),
            "{tag}: {journal}"
        );
        assert!(!journal.contains("account-copy-key"), "{tag}: {journal}");
    }
}

#[test]
fn consent2354_account_copy_requires_both_global_clients_and_unambiguous_origin() {
    for (tag, allow, ambiguous, overlay) in [
        ("copy-source-only", COPY_SOURCE, false, false),
        ("copy-target-only", COPY_TARGET, false, false),
        ("copy-empty", "", false, false),
        ("copy-overlay", COPY_SOURCE, false, true),
        ("copy-ambiguous", COPY_PAIR, true, false),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        consent_clients(&rig, allow, ambiguous);
        if overlay {
            write(
                &rig.scratch.join(".ae/config"),
                format!("[workspace]\naccount_copy = {COPY_PAIR}\n").as_bytes(),
            );
        }
        let receipt = consent_on_resume(&rig);
        let report = assert_copy_held(&rig, &pane, &receipt, &reseat(&rig, "fake-claude-b"));
        if ambiguous {
            assert!(
                report.contains("unknown"),
                "ambiguous recorded store: {report}"
            );
        }
        assert_consent_receipt_empty(&receipt);
        assert!(
            !rig.events().contains("account-copy-reserved"),
            "unapproved move spends no reservation"
        );
    }
}

#[test]
fn consent2354_an_unmapped_recorded_source_store_is_unknown_even_with_both_labels_listed() {
    let rig = Rig::new("copy-unknown-source");
    let pane = dead_seat(&rig);
    consent_clients(&rig, COPY_PAIR, false);
    let config = rig.scratch.join("config");
    let body = std::fs::read_to_string(&config).expect("global config");
    let old = account(&rig, "a");
    let other = canonical_scratch(&rig).join("unrelated-source-home");
    assert!(std::fs::create_dir_all(&other).is_ok());
    let changed = body.replace(
        &format!("config_home={}", old.display()),
        &format!("config_home={}", other.display()),
    );
    assert_ne!(changed, body);
    write(&config, changed.as_bytes());
    let receipt = consent_on_resume(&rig);
    let report = assert_copy_held(&rig, &pane, &receipt, &reseat(&rig, "fake-claude-b"));
    assert!(
        report.contains("unknown"),
        "unmapped recorded source: {report}"
    );
    assert_consent_receipt_empty(&receipt);
    assert!(!rig.events().contains("account-copy-reserved"));
}

#[test]
fn consent2354_an_allowed_unchanged_client_still_needs_the_owner() {
    let rig = Rig::new("copy-same");
    let pane = dead_seat(&rig);
    consent_clients(&rig, COPY_PAIR, false);
    let receipt = consent_on_resume(&rig);
    let result = rig.run("_relaunch", &["scout"]);
    assert_copy_held(&rig, &pane, &receipt, &result);
    assert_consent_receipt_empty(&receipt);
    assert!(!rig.events().contains("account-copy-reserved"));
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
}

#[test]
fn consent2354_live_drift_and_the_unmeasured_org_shape_hold_even_when_listed() {
    // Synthetic negative using the owner-described four-option shape. No
    // vendor capture of the organization variant exists.
    let org = COPY_WIDE
        .replace("another account", "another organization")
        .replace(
            "    Change login",
            "    Change login\n    Continue, and don't ask again for Example Data Processing Co",
        );
    for (tag, frame) in [
        ("copy-org", org),
        (
            "copy-drift",
            CONSENT2354.replace("    continue", "    review later"),
        ),
        (
            "copy-no-selection",
            CONSENT2354.replace("❯ Exit Claude Code", "  Exit Claude Code"),
        ),
        (
            "copy-wrap-selection",
            CONSENT2354
                .replace("❯ Exit Claude Code", "  Exit Claude Code")
                .replace("    continue", "  ❯ continue"),
        ),
        (
            "copy-extra-option",
            CONSENT2354.replace("    Change login", "    Change login\n    Don't ask again"),
        ),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        consent_clients(&rig, COPY_PAIR, false);
        let receipt = consent_on_resume_frame(&rig, &frame, "normal");
        assert_copy_held(&rig, &pane, &receipt, &reseat(&rig, "fake-claude-b"));
        assert_consent_receipt_empty(&receipt);
        assert!(!rig.events().contains("account-copy-reserved"));
    }
}

const ORG_TO_TEAM: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-claude-to-mic-80col.txt");
const ORG_TO_MAX: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-mic-to-claude-80col.txt");
const ORG_NEVER: &str = "Continue, and don't ask again for ";

#[test]
#[allow(
    clippy::expect_used,
    reason = "the measured resume must contain the dialog rule"
)]
fn orgform_an_authorized_move_confirms_only_copy_from_the_first_three_options() {
    // Replay the dialog alone in the rig. The refresh reader gets the entire resume.
    let resume = include_str!("../fixtures/claude-copy-session/claude-2.1.358-resume-99col.txt");
    let wide = &resume[resume.find("────").expect("dialog rule")..];
    for (tag, frame, selected, wire) in [
        (
            "org-exit",
            ORG_TO_TEAM,
            "Exit Claude Code",
            &b"\x1b[B\x1b[B\r"[..],
        ),
        ("org-login", ORG_TO_MAX, "Change login", &b"\x1b[B\r"[..]),
        ("org-copy", wide, "Copy to ", &b"\r"[..]),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        consent_clients(&rig, COPY_PAIR, false);
        let receipt = consent_on_resume_frame(&rig, &copy_selection(frame, selected), "normal");
        let (code, out, err) = reseat(&rig, "fake-claude-b");
        assert_eq!(code, Some(0), "{tag}: {out}\n{err}");
        assert!(out.contains("conversation copied"));
        assert!(!format!("{out}\n{err}").contains("@example.com"));
        assert_authorized_copy(
            &rig,
            (&pane, "spawned.0", "scout", ID),
            &receipt,
            wire,
            None,
        );
    }
}

#[test]
fn orgform_the_permanent_choice_and_unproven_moves_get_no_reservation_or_key() {
    for (tag, frame, allowed) in [
        (
            "org-fourth",
            copy_selection(ORG_TO_TEAM, ORG_NEVER),
            COPY_PAIR,
        ),
        ("org-unlisted", ORG_TO_MAX.to_owned(), COPY_TARGET),
        (
            "org-reword",
            ORG_TO_TEAM.replace("don't ask again", "do not ask again"),
            COPY_PAIR,
        ),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        consent_clients(&rig, allowed, false);
        let receipt = consent_on_resume_frame(&rig, &frame, "normal");
        assert_copy_held(&rig, &pane, &receipt, &reseat(&rig, "fake-claude-b"));
        assert_consent_receipt_empty(&receipt);
        assert!(!rig.events().contains("account-copy-reserved"));
    }
}

#[test]
fn orgform_a_jump_to_four_or_a_changed_fourth_option_stops_the_keys() {
    for (tag, mode, shown) in [
        (
            "org-jump",
            "org-jump",
            "❯ Continue, and don't ask again for ",
        ),
        (
            "org-edit",
            "org-edit",
            "Continue, and do not ask again for ",
        ),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        consent_clients(&rig, COPY_PAIR, false);
        let receipt = consent_on_resume_frame(&rig, ORG_TO_MAX, mode);
        assert_copy_held(&rig, &pane, &receipt, &reseat(&rig, "fake-claude-b"));
        assert_eq!(consent_wire(&receipt), b"\x1b[B", "only the first Down");
        let frame = rig.capture(&pane);
        assert!(frame.contains(shown), "{frame}");
        assert!(rig.events().contains("account-copy-failed"));
    }
}

// Start on the measured third option so the receipt isolates exactly what
// follows its Enter. The older playback still exercises the no-question path.
const SECOND_ACCOUNT: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-120col-copy.txt");
const SECOND_ORG: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-80col-copy.txt");
const BACK_ACCOUNT: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-120col-back.txt");
const BACK_ORG: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-80col-back.txt");
const CONTINUE_ACCOUNT: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-120col-continue.txt");
const CONTINUE_ORG: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-80col-continue.txt");
const READY_ACCOUNT: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-120col-ready.txt");
const READY_ORG: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-80col-ready.txt");

fn orgform_resume(rig: &Rig, first: &str, back: &str, after_up: &str, ready: &str) -> PathBuf {
    consent_clients(rig, COPY_PAIR, false);
    let receipt = consent_on_resume_frame(rig, first, "org-second");
    if !back.is_empty() {
        write(&rig.scratch.join("second-back"), back.as_bytes());
        write(&rig.scratch.join("second-up"), after_up.as_bytes());
    }
    write(&rig.scratch.join("consent-idle"), ready.as_bytes());
    receipt
}

#[test]
#[allow(
    clippy::expect_used,
    reason = "a missing capture trace must fail the test"
)]
fn orgform_one_up_from_go_back_then_confirm_the_same_login_and_observe_ready() {
    for (tag, first, back, yes, ready) in [
        (
            "org-confirm-a",
            SECOND_ACCOUNT,
            BACK_ACCOUNT,
            CONTINUE_ACCOUNT,
            READY_ACCOUNT,
        ),
        (
            "org-confirm-b",
            SECOND_ORG,
            BACK_ORG,
            CONTINUE_ORG,
            READY_ORG,
        ),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        let receipt = orgform_resume(&rig, first, back, yes, ready);
        let result = copy_trace_reseat(&rig, &pane, "normal");
        let trace =
            std::fs::read_to_string(rig.scratch.join("copy-trace")).expect("confirmation captures");
        assert_eq!(result.0, Some(0), "{result:?}\n{trace}");
        assert_authorized_copy(
            &rig,
            (&pane, "spawned.0", "scout", ID),
            &receipt,
            b"\r\x1b[A\r",
            None,
        );
        for sequence in [
            "read Copy\nread Copy\nkey Enter reserved=1 prior=0",
            "read Back\nread Back\nkey Up reserved=1 prior=1",
            "read Continue\nread Continue\nkey Enter reserved=1 prior=2",
            "key Enter reserved=1 prior=2\nread Branch\nread Branch",
        ] {
            assert!(trace.contains(sequence), "{sequence} missing in {trace}");
        }
        let journal = rig.events();
        let keys: Vec<_> = journal
            .lines()
            .filter_map(|row| ae::events::Event::parse_line(row).ok())
            .filter(|row| row.action == "account-copy-key")
            .filter_map(|row| row.summary)
            .collect();
        assert_eq!(keys, ["Enter sent", "Up sent", "Enter sent"]);
    }
}

#[test]
fn orgform_a_direct_measured_ready_composer_needs_only_the_first_enter() {
    let rig = Rig::new("org-direct");
    let pane = dead_seat(&rig);
    let receipt = orgform_resume(&rig, SECOND_ACCOUNT, "", "", READY_ACCOUNT);
    let result = reseat(&rig, "fake-claude-b");
    assert_eq!(result.0, Some(0), "{result:?}");
    assert_authorized_copy(
        &rig,
        (&pane, "spawned.0", "scout", ID),
        &receipt,
        b"\r",
        None,
    );
}

fn orgform_stop_at_confirmation(tag: &str, back: &str, after_up: &str, mode: &str, wire: &[u8]) {
    let rig = Rig::new(tag);
    let pane = dead_seat(&rig);
    let receipt = orgform_resume(&rig, SECOND_ORG, back, after_up, READY_ORG);
    let result = copy_trace_reseat(&rig, &pane, mode);
    if mode == "replace-after-up" {
        assert_eq!(rig.meta_row("launch_id.spawned.0"), "changed-after-up");
    }
    assert_copy_held(&rig, &pane, &receipt, &result);
    assert_eq!(consent_wire(&receipt), wire, "{tag}: no further key");
    if let Some(choice) = mode.strip_prefix("flicker-") {
        let trace = std::fs::read_to_string(rig.scratch.join("copy-trace")).unwrap_or_default();
        let marker = format!("read {choice}\n");
        assert!(
            trace.matches(marker.as_str()).count() >= 2,
            "{tag}: fixture must alternate: {trace}"
        );
    }
    let shown = rig.capture(&pane);
    let expected = if wire == b"\r" { back } else { after_up };
    assert!(
        shown.trim_end().ends_with(expected.trim_end()),
        "{tag}: {shown}"
    );
    let journal = rig.events();
    assert!(journal.contains("account-copy-failed"), "{journal}");
    assert_eq!(
        journal.matches("account-copy-reserved").count(),
        1,
        "{journal}"
    );
    assert!(!journal.contains("Example Data Services Firm"));
}

#[test]
fn orgform_a_different_login_organization_or_first_selection_receives_no_up() {
    let wrong = BACK_ORG.replace("@example.com", "@example.net");
    let other = BACK_ORG.replace("Services Firm", "Services Team");
    assert_ne!(wrong, BACK_ORG);
    assert_ne!(other, BACK_ORG);
    for (tag, frame) in [
        ("org-dest", &wrong[..]),
        ("org-company", &other[..]),
        ("org-initial", CONTINUE_ORG),
    ] {
        orgform_stop_at_confirmation(tag, frame, CONTINUE_ORG, "normal", b"\r");
    }
}

#[test]
fn orgform_no_enter_on_go_back_changed_login_or_changed_warning_after_up() {
    let login = CONTINUE_ORG.replace("@example.com", "@example.net");
    let changed = CONTINUE_ORG.replace("admins may", "admins can");
    assert_ne!(changed, CONTINUE_ORG);
    // Each paragraph is independently measured. Switching between them
    // under the same login is still a different question.
    let account_text =
        CONTINUE_ORG.replace(" Its organization's admins may\n  be able to read it.", "");
    assert_ne!(account_text, CONTINUE_ORG);
    for (tag, frame) in [
        ("org-stuck", BACK_ORG),
        ("org-new-login", &login[..]),
        ("org-warning", &changed[..]),
        ("org-rewrite", &account_text[..]),
    ] {
        orgform_stop_at_confirmation(tag, BACK_ORG, frame, "normal", b"\r\x1b[A");
    }
}

#[test]
fn orgform_each_confirmation_selection_needs_two_equal_captures() {
    for (tag, mode, wire) in [
        ("org-back-reads", "flicker-Back", &b"\r"[..]),
        ("org-up-reads", "flicker-Continue", &b"\r\x1b[A"[..]),
    ] {
        orgform_stop_at_confirmation(tag, BACK_ORG, CONTINUE_ORG, mode, wire);
    }
}

#[test]
fn orgform_the_second_enter_rechecks_the_start_after_up() {
    orgform_stop_at_confirmation(
        "org-start",
        BACK_ORG,
        CONTINUE_ORG,
        "replace-after-up",
        b"\r\x1b[A",
    );
}

#[test]
fn orgform_copy_proves_the_live_session_from_meta_after_a_rename() {
    let rig = Rig::new("org-name");
    let pane = dead_seat(&rig);
    let receipt = orgform_resume(&rig, SECOND_ACCOUNT, "", "", READY_ACCOUNT);
    let result = copy_trace_reseat(&rig, &pane, "rename-session");
    assert_eq!(
        rig.dir.file_name().and_then(|leaf| leaf.to_str()),
        Some(rig.session.as_str())
    );
    assert_ne!(rig.session, "fixture-renamed");
    assert_eq!(rig.meta_row("session"), "fixture-renamed");
    assert_eq!(rig.pane_fact(&pane, "#{session_name}"), "fixture-renamed");
    assert_eq!(result.0, Some(0), "{result:?}");
    assert_authorized_copy(
        &rig,
        (&pane, "spawned.0", "scout", ID),
        &receipt,
        b"\r",
        None,
    );
}

fn copy_navigation_fails_closed(tag: &str, mode: &str, wire: &[u8]) {
    let rig = Rig::new(tag);
    let pane = dead_seat(&rig);
    consent_clients(&rig, COPY_PAIR, false);
    let receipt = consent_on_resume_frame(&rig, CONSENT2354, mode);
    assert_copy_held(&rig, &pane, &receipt, &reseat(&rig, "fake-claude-b"));
    let entered = consent_wire(&receipt);
    // A fail-closed implementation may stop after the first unsuccessful
    // Down. It may never press Enter on the wrong or drifted option.
    if mode == "stay" {
        assert!(entered == b"\x1b[B" || entered == wire, "{entered:?}");
    } else {
        assert_eq!(entered, wire, "{tag}");
    }
    let journal = rig.events();
    assert!(
        journal.contains("\"action\":\"account-copy-failed\""),
        "{journal}"
    );
    assert_eq!(
        journal
            .matches("\"action\":\"account-copy-reserved\"")
            .count(),
        1
    );
}

#[test]
fn consent2354_navigation_stay_never_reports_success() {
    copy_navigation_fails_closed("copy-stay", "stay", &b"\x1b[B\x1b[B"[..]);
}

#[test]
fn consent2354_navigation_drift_never_reports_success() {
    copy_navigation_fails_closed("copy-changes", "drift", &b"\x1b[B\x1b[B"[..]);
}

#[test]
fn consent2354_navigation_remain_never_reports_success() {
    copy_navigation_fails_closed("copy-remains", "remain", &b"\x1b[B\x1b[B\r"[..]);
}

#[test]
fn consent2354_navigation_vanish_never_reports_success() {
    copy_navigation_fails_closed("copy-vanishes", "vanish", &b"\x1b[B\x1b[B\r"[..]);
}

#[test]
fn consent2354_navigation_start_change_never_reports_success() {
    copy_navigation_fails_closed("copy-start-change", "replace-start", &b"\x1b[B\x1b[B\r"[..]);
}

#[test]
fn consent2354_navigation_conversation_change_never_reports_success() {
    copy_navigation_fails_closed(
        "copy-conversation-change",
        "replace-conversation",
        &b"\x1b[B\x1b[B\r"[..],
    );
}

#[test]
#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn consent2354_navigation_tool_restart_never_reports_success() {
    let rig = Rig::new("copy-restart-tool");
    let pane = dead_seat(&rig);
    consent_clients(&rig, COPY_PAIR, false);
    let receipt = consent_on_resume_frame(&rig, CONSENT2354, "restart-tool");
    let (code, out, err) = reseat(&rig, "fake-claude-b");

    // A missing tool or a vanished dialog must not make this test pass.
    let first = std::fs::read_to_string(rig.scratch.join("consent-start"))
        .expect("first tool")
        .trim()
        .parse::<u32>()
        .expect("first pid");
    let next = std::fs::read_to_string(rig.scratch.join("consent-restarted"))
        .expect("the replacement tool after the handoff")
        .trim()
        .parse::<u32>()
        .expect("replacement pid");
    assert_ne!(first, next);
    let drawn = std::fs::read_to_string(rig.scratch.join(format!("drawn.{next}")))
        .expect("the replacement tool drew the dialog");
    assert_eq!(drawn, "This session belongs to another account");
    assert!(rig.capture(&pane).contains("❯ Change login"));
    let meta = std::fs::read_to_string(rig.scratch.join("consent-meta-start")).expect("start meta");
    let launch = meta
        .lines()
        .find_map(|row| row.strip_prefix("launch_id.spawned.0="))
        .expect("move launch");
    assert_eq!(rig.meta_row("launch_id.spawned.0"), launch);
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);

    assert_eq!(consent_wire(&receipt), b"\x1b[B", "only the first Down");
    assert_eq!(code, Some(3), "{out}\n{err}");
    assert!(format!("{out}\n{err}").contains(CONSENT_STOP));
    let journal = rig.events();
    assert!(
        !journal.contains("\"action\":\"account-copy\""),
        "{journal}"
    );
    let failed = journal
        .lines()
        .find(|line| line.contains("\"action\":\"account-copy-failed\""))
        .expect("a failed copy");
    assert!(
        failed.contains("the start or the conversation changed"),
        "{failed}"
    );
    assert!(
        failed.contains(&format!("spawned.0:{launch}:{first}")),
        "{failed}"
    );
}

#[test]
fn consent2354_navigation_login_change_never_reports_success() {
    let changed = copy_selection(CONSENT2354, "Change login").replace(
        "a-very-long-user-name@example.com",
        "b-very-long-user-name@example.com",
    );
    assert_eq!(
        changed.matches("b-very-long-user-name@example.com").count(),
        2
    );

    // Positive control: this exact redraw as the initial form must admit a
    // copy from Change login. An unrecognizable form would hold on its own.
    {
        let rig = Rig::new("copy-login-control");
        let pane = dead_seat(&rig);
        consent_clients(&rig, COPY_PAIR, false);
        let receipt = consent_on_resume_frame(&rig, &changed, "normal");
        let (code, out, err) = reseat(&rig, "fake-claude-b");
        assert_eq!(code, Some(0), "{out}\n{err}");
        assert!(out.contains("conversation copied"), "{out}");
        assert_authorized_copy(
            &rig,
            (&pane, "spawned.0", "scout", ID),
            &receipt,
            b"\x1b[B\r",
            None,
        );
    }

    let rig = Rig::new("copy-login-change");
    let pane = dead_seat(&rig);
    consent_clients(&rig, COPY_PAIR, false);
    let receipt = consent_on_resume_frame(&rig, CONSENT2354, "login-change");
    let result = reseat(&rig, "fake-claude-b");
    assert_copy_held(&rig, &pane, &receipt, &result);
    assert_eq!(consent_wire(&receipt), b"\x1b[B", "only the first Down");
    let shown = rig.capture(&pane);
    assert!(shown.trim_end().ends_with(changed.trim_end()), "{shown}");
    let journal = rig.events();
    let rows: Vec<_> = journal
        .lines()
        .filter_map(|line| ae::events::Event::parse_line(line).ok())
        .filter(|row| {
            matches!(
                row.action.as_str(),
                "account-copy-key" | "account-copy-failed"
            )
        })
        .map(|row| (row.action, row.summary.unwrap_or_default()))
        .collect();
    assert_eq!(
        rows,
        [
            ("account-copy-key".to_owned(), "Down sent".to_owned()),
            (
                "account-copy-failed".to_owned(),
                "the account-consent dialog changed".to_owned(),
            ),
        ],
        "{journal}"
    );
}

// Journal and capture witnesses at the external tmux boundary. All other
// operations pass through verbatim on this test's private socket. In the
// moved-selection case the vendor fake repaints between Copy's two reads.
const COPY_TRACE_TMUX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(CLOCK_MONOTONIC clock_gettime time);
my $root = '__ROOT__'; my $pane = '__PANE__'; my $real = '__TMUX__';
my $glyph = "\xe2\x9d\xaf";
sub read_raw { open(my $f, '<:raw', $_[0]) or return ''; local $/; return <$f> // ''; }
sub append { open(my $f, '>>', "$root/copy-trace") or die; print $f $_[0], "\n"; close($f); }
sub capture {
    open(my $p, '-|', $real, @ARGV) or die;
    binmode($p, ':raw'); local $/; my $got = <$p> // '';
    close($p) or exit 1; return $got;
}
# Only the dialog has a time gate. The other frames follow the reads, so
# a slow runner cannot skip the splash or either of the two idle composers.
sub startup_capture {
    my @seen = read_raw("$root/copy-trace") =~ /^startup read ([-a-z]+)$/mg;
    # After the fake receives Enter, the report reads the real pane below.
    # Waiting for the old question here would stall each report capture.
    return if -e "$root/copy-late" && @seen && $seen[-1] eq 'dialog'
        && read_raw("$root/consent-received") =~ /[\r\n]/;
    my $first = "$root/consent-first-read";
    my $stage = 'idle-a';
    if (-e "$root/copy-read-window") {
        my $elapsed = @seen ? clock_gettime(CLOCK_MONOTONIC) - read_raw($first) : 0;
        # Twelve gaps of 250 ms on an unloaded host. Count captures so
        # that a long pause cannot put the question inside eight looks.
        $stage = -e "$root/copy-late" ? (@seen < 12 ? 'splash' : 'dialog')
            : @seen < 2 ? 'splash'
            : @seen == 2 ? 'idle-a'
            : @seen == 3 || $elapsed < 0.5 ? 'idle-b'
            : 'dialog';
        if (@seen && $stage ne $seen[-1]) {
            my $request = "$root/consent-start-frame";
            open(my $next, '>', "$request.tmp") or die 'startup fixture stage request';
            print $next $stage;
            close($next) or die 'startup fixture stage request';
            rename("$request.tmp", $request) or die 'startup fixture publish stage';
        }
    }
    my %witness = (
        'splash' => 'fixture startup splash',
        'idle-a' => 'fixture idle-a',
        'idle-b' => 'fixture idle-b',
        'dialog' => 'This session belongs to another account',
    );
    my $deadline = clock_gettime(CLOCK_MONOTONIC) + 10;
    my $frame = capture();
    while (index($frame, $witness{$stage}) < 0 && clock_gettime(CLOCK_MONOTONIC) < $deadline) {
        select undef, undef, undef, 0.01;
        $frame = capture();
    }
    if (index($frame, $witness{$stage}) < 0) {
        append("startup fixture: $stage was not drawn");
        die "startup fixture: $stage was not drawn";
    }
    if (!@seen) {
        open(my $stamp, '>', $first) or die 'startup fixture first read';
        print $stamp clock_gettime(CLOCK_MONOTONIC);
        close($stamp) or die 'startup fixture first read';
    }
    append("startup read $stage");
    print $frame;
    exit 0;
}
my $owned = grep { $_ eq "$root/sock" } @ARGV;
my $ours = $owned && (grep { $_ eq $pane } @ARGV);
if ($owned && -e "$root/consent-received" && -e "$root/copy-client-input" && (grep { $_ eq 'list-clients' } @ARGV)) {
    append('recent human input');
    print '/dev/fixture-input | __SESSION__ | ', $pane, ' | ', int(time()), "\n";
    exit 0;
}
if ($ours && (-e "$root/copy-read-window" || -e "$root/copy-steady-idle")
    && (grep { $_ eq 'capture-pane' } @ARGV) && (grep { $_ eq '-e' } @ARGV)
    && !(grep { $_ eq '-40' } @ARGV)) {
    startup_capture();
}
if ($ours && -e "$root/consent-received" && (grep { $_ eq 'capture-pane' } @ARGV) && !(grep { $_ eq '-40' } @ARGV)) {
    my $frame = capture();
    # Let the move resolve its original directory. At the first sight of
    # Copy, rename the private live session and its meta row together. Keep
    # the pane, generation, UUID and directory. All observations are real.
    if ($frame =~ /$glyph Copy to / && -e "$root/copy-rename-session") {
        unlink "$root/copy-rename-session" or die 'consume session rename';
        my $path = "$root/sessions/__SESSION__/meta";
        my $meta = read_raw($path);
        $meta =~ s/^session=__SESSION__$/session=fixture-renamed/m or die 'recorded session';
        system($real, '-S', "$root/sock", 'rename-session', '-t', '=__SESSION__', 'fixture-renamed') == 0
            or die 'rename private tmux session';
        open(my $file, '>:raw', "$path.renamed") or die;
        print $file $meta;
        close($file) or die;
        rename("$path.renamed", $path) or die 'publish renamed session';
    }
    if ($frame =~ /$glyph Exit Claude Code/ && -e "$root/copy-reserve-fail" && !-e "$root/copy-lock-created") {
        my $lock = '__JOURNAL__.lock';
        if (-f $lock && !-l $lock) {
            rename($lock, "$root/copy-lock-original") or die 'save private fixture lock';
        } elsif (-e $lock || -l $lock) {
            die 'unexpected reservation failure fixture lock';
        }
        mkdir $lock or die 'reservation failure fixture';
        open(my $created, '>', "$root/copy-lock-created") or die; close($created);
    }
    if ($frame =~ /$glyph Copy to / && -e "$root/copy-move-selection" && read_raw("$root/copy-trace") =~ /^read Copy$/m) {
        open(my $move, '>', "$root/consent-repaint-exit") or die; close($move);
        for (1..200) { last if -e "$root/consent-repainted"; select undef, undef, undef, 0.01; }
        die 'fixture redraw not acknowledged' unless -e "$root/consent-repainted";
        $frame = capture();
    }
    if ($frame =~ /$glyph (Go Back|Continue)\r?$/m) {
        my $choice = $1 eq 'Continue' ? 'Continue' : 'Back';
        append("read $choice");
        # Change only the second capture of each pair. The block itself
        # stays valid. A proof that compares only the marker is insufficient.
        if (-e "$root/copy-flicker-$choice") {
            my $reads = () = read_raw("$root/copy-trace") =~ /^read $choice$/mg;
            $frame = "fixture redraw\n$frame" if $reads % 2 == 0;
        }
    }
    if ($frame =~ / ready \(Branch\) /) { append('read Branch'); }
    if ($frame =~ /$glyph Exit Claude Code/) { append('read Exit'); }
    elsif ($frame =~ /$glyph Change login/) { append('read Change'); }
    elsif ($frame =~ /$glyph Copy to /) { append('read Copy'); }
    elsif ($frame =~ /cache warm/) { append('read Idle'); }
    print $frame; exit 0;
}
if ($ours && -e "$root/consent-received" && (grep { $_ eq 'send-keys' } @ARGV)) {
    for my $key (grep { $_ eq 'Down' || $_ eq 'Up' || $_ eq 'Enter' } @ARGV) {
        my $journal = read_raw('__JOURNAL__');
        my $reserved = () = $journal =~ /"action":"account-copy-reserved"/g;
        my $prior_keys = () = $journal =~ /"action":"account-copy-key"/g;
        append("key $key reserved=$reserved prior=$prior_keys");
    }
}
exec {$real} $real, @ARGV; die 'tmux exec';
"#;

#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn copy_trace_reseat(rig: &Rig, pane: &str, mode: &str) -> (Option<i32>, String, String) {
    use std::os::unix::fs::PermissionsExt as _;
    let seam = rig.scratch.join("copy-seam/tmux");
    let path = super::cli::shadowed_path();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("real tmux");
    write(
        &seam,
        COPY_TRACE_TMUX
            .replace("__ROOT__", &rig.scratch.display().to_string())
            .replace("__PANE__", pane)
            .replace("__SESSION__", &rig.session)
            .replace("__TMUX__", &real.display().to_string())
            .replace(
                "__JOURNAL__",
                &rig.dir.join("events.jsonl").display().to_string(),
            )
            .as_bytes(),
    );
    std::fs::set_permissions(&seam, std::fs::Permissions::from_mode(0o755))
        .expect("tmux seam executable");
    crate::warm::script(&seam);
    if mode != "normal" {
        write(&rig.scratch.join(format!("copy-{mode}")), b"yes");
    }
    let output = super::cli::ae()
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env(
            "PATH",
            format!("{}:{path}", seam.parent().expect("seam dir").display()),
        )
        .env_remove("AE_SENDER_OVERRIDE")
        .args(["reseat", &rig.session, "scout", "--using", "fake-claude-b"])
        .output()
        .expect("actual move with external capture witness");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn consent2354_waits_for_a_dialog_until_the_composer_is_steady() {
    for mode in ["read-window", "steady-idle"] {
        let rig = Rig::new(mode);
        let pane = dead_seat(&rig);
        consent_clients(&rig, "", false);
        let receipt = consent_on_resume_frame(&rig, CONSENT2354, mode);
        let result = copy_trace_reseat(&rig, &pane, mode);
        let trace = std::fs::read_to_string(rig.scratch.join("copy-trace"))
            .unwrap_or_else(|why| panic!("startup fixture capture trace: {why}; {result:?}"));
        assert!(!trace.contains("startup fixture:"), "{trace}");
        let frames: Vec<_> = trace
            .lines()
            .filter_map(|row| row.strip_prefix("startup read "))
            .collect();
        if mode == "read-window" {
            assert_copy_held(&rig, &pane, &receipt, &result);
            assert_consent_receipt_empty(&receipt);
            assert_eq!(frames, ["splash", "splash", "idle-a", "idle-b", "dialog"]);
        } else {
            assert_eq!(result.0, Some(0), "{result:?}");
            assert!(
                result.1.contains("copied the files of conversation"),
                "{result:?}"
            );
            // The playback publishes --resume before painting the first frame.
            let pid = rig
                .tool_pid(&pane, "claude")
                .unwrap_or_else(|| panic!("no live Claude: {result:?}"));
            let record = account(&rig, "b")
                .join("sessions")
                .join(format!("{pid}.json"));
            let proof = std::fs::read_to_string(record)
                .unwrap_or_else(|why| panic!("resume record: {why}"));
            assert!(proof.contains(&format!(r#""sessionId":"{ID}""#)), "{proof}");
            assert_eq!(
                frames,
                ["idle-a", "idle-a", "idle-a"],
                "two reads by consent_drawn and one by seat_relaunch::opened"
            );
        }
    }
}

#[test]
fn consent2354_proves_each_equal_read_pair_before_advancing_or_confirming() {
    for moved in [false, true] {
        let rig = Rig::new(if moved {
            "copy-second-read"
        } else {
            "copy-read-pairs"
        });
        let pane = dead_seat(&rig);
        consent_clients(&rig, COPY_PAIR, false);
        let receipt = consent_on_resume(&rig);
        let result =
            copy_trace_reseat(&rig, &pane, if moved { "move-selection" } else { "normal" });
        let trace_path = rig.scratch.join("copy-trace");
        assert!(
            trace_path.is_file(),
            "the move must read the live successor dialog before answering: {result:?}"
        );
        let trace = std::fs::read_to_string(trace_path).expect("capture and key trace");
        let lines: Vec<_> = trace.lines().collect();
        let keys: Vec<_> = lines
            .iter()
            .enumerate()
            .filter(|(_, row)| row.starts_with("key "))
            .collect();
        let first = keys.first().expect("the first Down").0;
        assert!(
            lines[..first]
                .iter()
                .filter(|&&row| row == "read Exit")
                .count()
                >= 2,
            "{trace}"
        );
        for (index, (_, key)) in keys.iter().enumerate() {
            assert!(
                key.ends_with(&format!("reserved=1 prior={index}")),
                "{trace}"
            );
        }
        if moved {
            assert_copy_held(&rig, &pane, &receipt, &result);
            assert_eq!(consent_wire(&receipt), b"\x1b[B\x1b[B");
            assert!(
                lines.contains(&"read Copy") && rig.scratch.join("consent-repainted").is_file(),
                "{trace}"
            );
            assert_eq!(
                keys.len(),
                2,
                "no Enter after the second read changes: {trace}"
            );
        } else {
            assert_eq!(result.0, Some(0), "{result:?}");
            assert_authorized_copy(
                &rig,
                (&pane, "spawned.0", "scout", ID),
                &receipt,
                b"\x1b[B\x1b[B\r",
                None,
            );
            let [_, second, enter] = keys.as_slice() else {
                panic!("two Down keys then Enter: {trace}");
            };
            assert!(
                lines[second.0 + 1..enter.0]
                    .iter()
                    .filter(|&&row| row == "read Copy")
                    .count()
                    >= 2,
                "{trace}"
            );
            assert!(
                lines[enter.0 + 1..]
                    .iter()
                    .filter(|&&row| row == "read Idle")
                    .count()
                    >= 2,
                "{trace}"
            );
        }
    }
}

#[test]
fn consent2354_automatic_allowed_move_answers_then_continues_the_carried_turn() {
    let rig = Rig::new("copy-auto-allowed");
    let pane = automatic_carry(&rig, "fake-claude-b");
    let old = rig.tool_pid(&pane, "claude").expect("limited predecessor");
    consent_clients(&rig, COPY_PAIR, false);
    let receipt = consent_on_resume(&rig);
    let (code, err) = automatic_leg(&rig);
    assert_eq!(code, Some(0), "{err}");
    assert_authorized_copy(
        &rig,
        (&pane, "spawned.0", "scout", ID),
        &receipt,
        b"\x1b[B\x1b[B\r",
        Some(old),
    );
    let continuation = std::fs::read_to_string(rig.scratch.join("consent-continued"))
        .expect("post-copy continuation receipt");
    assert!(
        continuation.contains("conversation came with you"),
        "{continuation}"
    );
    assert_eq!(
        continuation.matches("Restore your state first").count(),
        1,
        "one continuation after a proven copy: {continuation}"
    );
    let journal = rig.events();
    assert!(
        journal.contains("\"action\":\"auto-reseat-done\""),
        "{journal}"
    );
}

#[test]
fn consent2354_overlay_cannot_rebind_an_allowed_client_to_another_store() {
    let rig = Rig::new("copy-overlay-rebind");
    let pane = dead_seat(&rig);
    consent_clients(&rig, COPY_PAIR, false);
    let redirected = canonical_scratch(&rig).join("other-home");
    assert!(std::fs::create_dir_all(&redirected).is_ok());
    write(
        &rig.scratch.join(".ae/config"),
        format!(
            "[clients]\n{COPY_TARGET} = {} config_home={}\n",
            rig.scratch.join("tools/claude").display(),
            redirected.display()
        )
        .as_bytes(),
    );
    let receipt = consent_on_resume(&rig);
    assert_copy_held(&rig, &pane, &receipt, &reseat(&rig, "fake-claude-b"));
    assert_eq!(
        rig.meta_row("config_home.spawned.0"),
        redirected.display().to_string(),
        "the overlay actually selected a different store"
    );
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    assert_consent_receipt_empty(&receipt);
    assert!(!rig.events().contains("account-copy-reserved"));
}

#[test]
fn consent2354_doctor_names_an_unknown_allow_list_client() {
    let rig = Rig::new("copy-doctor");
    consent_clients(&rig, "copy-source, missing-copy-client, copy-target", false);
    let (_code, out, err) = rig.run_top(&rig.main_pane, &["doctor"]);
    let report = format!("{out}\n{err}");
    assert!(
        report
            .lines()
            .any(|line| line.contains("account_copy") && line.contains("missing-copy-client")),
        "{report}"
    );
}

#[test]
fn consent2354_unsafe_input_or_reservation_failure_sends_no_key() {
    for mode in ["client-input", "reserve-fail"] {
        let rig = Rig::new(mode);
        let pane = dead_seat(&rig);
        consent_clients(&rig, COPY_PAIR, false);
        let receipt = consent_on_resume(&rig);
        let (code, out, err) = copy_trace_reseat(&rig, &pane, mode);
        // If the journal is unavailable, the move may be unable to persist
        // its normal hold report. It must still refuse any automatic answer.
        assert_ne!(code, Some(0), "{mode}: {out}\n{err}");
        let trace =
            std::fs::read_to_string(rig.scratch.join("copy-trace")).expect("capture seam ran");
        if mode == "reserve-fail" {
            assert!(rig.scratch.join("copy-lock-created").is_file());
            let lock = rig.dir.join("events.jsonl.lock");
            std::fs::remove_dir(&lock).expect("remove fixture lock");
            let original = rig.scratch.join("copy-lock-original");
            if original.is_file() {
                std::fs::rename(original, lock).expect("restore private fixture lock");
            }
        } else {
            assert!(trace.contains("recent human input"), "{trace}");
        }
        assert!(
            !trace.lines().any(|line| line.starts_with("key ")),
            "{trace}"
        );
        assert_consent_receipt_empty(&receipt);
        assert!(rig.capture(&pane).contains("❯ Exit Claude Code"));
    }
}

const FORK_CHILD: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

fn fork_dialog(rig: &Rig, mode: &str) -> PathBuf {
    write(&rig.scratch.join("fork-scenario"), mode.as_bytes());
    orgform_resume(
        rig,
        SECOND_ACCOUNT,
        BACK_ACCOUNT,
        CONTINUE_ACCOUNT,
        READY_ACCOUNT,
    )
}

#[test]
fn forkid_a_missing_reused_or_foreign_process_record_gets_no_reservation_and_no_key() {
    for mode in ["missing", "wrong-start", "foreign"] {
        let rig = Rig::new(mode);
        let pane = dead_seat(&rig);
        let receipt = fork_dialog(&rig, mode);
        let result = reseat(&rig, "fake-claude-b");
        let text = assert_copy_held(&rig, &pane, &receipt, &result);
        assert!(
            text.contains("ae cannot read which conversation the tool works in"),
            "{text}"
        );
        assert_consent_receipt_empty(&receipt);
        assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
        let events = rig.events();
        for action in [
            "account-copy-reserved",
            "account-copy-key",
            "account-copy",
            "session-id-replaced",
        ] {
            assert!(
                !events.contains(&format!(r#""action":"{action}""#)),
                "{mode}: {events}"
            );
        }
    }
}

fn assert_fork_recorded(rig: &Rig, launch: &str) {
    assert_eq!(rig.meta_row("harness_session.spawned.0"), FORK_CHILD);
    assert_eq!(
        rig.meta_row("harness_session_prior.spawned.0"),
        format!("claude:{ID}")
    );
    let held = std::fs::read_to_string(rig.dir.join("must_resume.spawned.0")).unwrap_or_default();
    let line = format!("{FORK_CHILD} {launch}");
    assert!(held.lines().any(|row| row == line), "{held}");
    let log = rig.events();
    let rows: Vec<_> = log
        .lines()
        .filter(|row| row.contains(r#""action":"session-id-replaced""#))
        .collect();
    assert_eq!(rows.len(), 1, "{log}");
    assert!(
        rows[0].contains(ID) && rows[0].contains(FORK_CHILD),
        "{log}"
    );
}

fn assert_next_resume(rig: &Rig, pane: &str, original: &str) {
    assert!(rig.launched().contains(&format!("--resume {ID}")));
    rig.kill_tools(pane);
    write(&rig.scratch.join("claude.pl"), original.as_bytes());
    write(&rig.scratch.join("launched"), b"");
    let result = rig.run("_relaunch", &["scout"]);
    let argv = rig.launched();
    assert_eq!(result.0, Some(0), "{result:?} {argv}");
    assert_child_argv(&argv);
    assert_eq!(rig.meta_row("harness_session.spawned.0"), FORK_CHILD);
    let exact = ": exact, ae could not check which conversation it opened";
    assert!(
        result.1.lines().any(|line| line.contains(exact)),
        "{result:?}"
    );
    let log = rig.events();
    assert!(
        log.lines()
            .any(|line| line.contains("relaunched scout") && line.contains(exact)),
        "{log}"
    );
}

#[test]
#[allow(
    clippy::expect_used,
    reason = "a missing private fake is a fixture failure"
)]
fn forkid_after_both_answers_the_next_launch_resumes_the_recorded_copy() {
    let rig = Rig::new("forkboth");
    let pane = dead_seat(&rig);
    let original = std::fs::read_to_string(rig.scratch.join("claude.pl")).expect("private fake");
    let receipt = fork_dialog(&rig, "move");
    let result = reseat(&rig, "fake-claude-b");
    assert_eq!(result.0, Some(0), "{result:?}");
    assert_eq!(consent_wire(&receipt), b"\r\x1b[A\r");
    assert_fork_recorded(&rig, &rig.meta_row("launch_id.spawned.0"));
    let report = format!("{}\n{}", result.1, result.2);
    assert!(
        report.contains("conversation copied")
            && report.contains(&format!("goes on as its copy {FORK_CHILD}")),
        "{report}"
    );
    let journal = rig.events();
    assert!(
        journal
            .lines()
            .any(|row| row.contains(r#""action":"account-copy""#) && row.contains(FORK_CHILD)),
        "{journal}"
    );
    assert_eq!(
        journal
            .matches(r#""action":"account-copy-reserved""#)
            .count(),
        1
    );
    assert_eq!(journal.matches(r#""action":"account-copy""#).count(), 1);
    assert!(!journal.contains("account-copy-failed"));
    assert_next_resume(&rig, &pane, &original);
}

#[test]
fn forkid_a_ready_composer_without_a_readable_result_is_not_a_success() {
    let rig = Rig::new("forklost");
    let pane = dead_seat(&rig);
    let receipt = fork_dialog(&rig, "lost");
    let result = reseat(&rig, "fake-claude-b");
    assert_eq!(consent_wire(&receipt), b"\r\x1b[A\r");
    assert_eq!(result.0, Some(3), "{result:?}");
    assert!(rig.tool_pid(&pane, "claude").is_some());
    let report = format!("{}\n{}", result.1, result.2);
    assert!(
        report.contains("ae could not record which conversation it opened"),
        "{report}"
    );
    assert!(!report.contains("conversation copied"));
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    let events = rig.events();
    assert!(
        events.contains("account-copy-reserved") && events.contains("account-copy-failed"),
        "{events}"
    );
    assert!(!events.contains(r#""action":"account-copy""#));
    assert!(!events.contains("session-id-replaced"));
}

#[test]
#[allow(
    clippy::expect_used,
    reason = "the private playback and real daemon must both start"
)]
fn forkid_a_human_copy_reaches_the_next_launch_through_the_watchdog() {
    let rig = Rig::new("forkhuman");
    let (pane, original, receipt) = human_copy(&rig);
    let (daemon, mut steps) = fork_watch(&rig, "fork-human");
    assert_fork_recorded(&rig, &rig.meta_row("launch_id.spawned.0"));
    steps.step();
    assert_fork_recorded(&rig, &rig.meta_row("launch_id.spawned.0"));
    assert!(!rig.events().contains("account-copy"));
    assert_consent_receipt_empty(&receipt);
    drop(steps);
    drop(daemon);
    assert_next_resume(&rig, &pane, &original);
}

fn assert_child_argv(argv: &str) {
    let words: Vec<_> = argv.split_whitespace().collect();
    assert!(
        words
            .windows(2)
            .any(|pair| pair == ["--resume", FORK_CHILD]),
        "{argv}"
    );
    assert!(!words.contains(&ID), "{argv}");
}

#[allow(clippy::expect_used, reason = "the private playback must exist")]
fn human_copy(rig: &Rig) -> (String, String, PathBuf) {
    let pane = dead_seat(rig);
    let original = std::fs::read_to_string(rig.scratch.join("claude.pl")).expect("private fake");
    consent_clients(rig, "", false);
    write(&rig.scratch.join("fork-scenario"), b"human");
    let receipt = consent_on_resume_frame(rig, SECOND_ACCOUNT, "normal");
    let result = reseat(rig, "fake-claude-b");
    assert_copy_held(rig, &pane, &receipt, &result);
    assert_consent_receipt_empty(&receipt);
    write(&rig.scratch.join("human-enter"), b"human chose Continue");
    let screen = crate::support::observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", &pane],
        std::time::Instant::now() + crate::support::SETUP_WAIT,
        |screen| screen.contains("cache warm") || screen.contains(" ready (Branch) "),
    );
    assert!(
        screen.contains("cache warm") || screen.contains(" ready (Branch) "),
        "{screen}"
    );
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    (pane, original, receipt)
}

// Run from outside the session. The bound stop and end each take their
// own last look at the live pane. No watchdog has seen the human's copy.
fn finish_copy(rig: &Rig, args: &[&str]) {
    let result = super::cli::ae()
        .env("AE_HOME", &rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args(args)
        .output()
        .unwrap_or_else(|why| panic!("run {args:?}: {why}"));
    assert!(result.status.success(), "{args:?}: {result:?}");
    assert!(!rig.tmux(&["has-session", "-t", &rig.session]).0);
}

#[test]
fn forkid_a_bound_stop_keeps_the_human_copy_for_the_next_start() {
    let rig = Rig::new("forkbound");
    let (pane, _, _) = human_copy(&rig);
    assert!(rig.tool_pid(&pane, "claude").is_some());
    let launch = rig.meta_row("launch_id.spawned.0");
    finish_copy(
        &rig,
        &[
            "stop",
            &rig.session,
            "--expect-uuid",
            &rig.meta_row("session_id"),
        ],
    );
    assert!(!launch.is_empty());
    assert_fork_recorded(&rig, &launch);
}

#[test]
#[allow(
    clippy::expect_used,
    reason = "the ended session must leave its conversation record"
)]
fn forkid_end_archives_the_human_copy_with_its_predecessor() {
    let rig = Rig::new("forkend");
    let (pane, _, _) = human_copy(&rig);
    assert!(rig.tool_pid(&pane, "claude").is_some());
    let uuid = rig.meta_row("session_id");
    finish_copy(&rig, &["end", "-f", "--keep-history", &rig.session]);
    // End removes the session and strips conversation ids from archive meta.
    let path = rig
        .scratch
        .join("archive")
        .join(&uuid)
        .join(ae::archive::harness::FILE);
    let bytes = std::fs::read(path).expect("archived conversations");
    let record = ae::archive::harness::parse(&bytes, &uuid).expect("valid archive");
    let seat = record
        .slots
        .iter()
        .find(|row| row.slot == "spawned.0")
        .expect("scout");
    let conversation = |id: &str| ae::archive::harness::Conversation {
        tool: "claude".to_owned(),
        id: id.to_owned(),
    };
    assert_eq!(seat.current, Some(conversation(FORK_CHILD)));
    assert_eq!(seat.priors.last(), Some(&conversation(ID)));
}

#[test]
#[allow(
    clippy::expect_used,
    reason = "the journal rows and final receipt are required"
)]
fn forkid_without_a_watchdog_the_first_live_reseat_records_the_copy_before_the_stop() {
    let rig = Rig::new("forkstop");
    let (pane, original, receipt) = human_copy(&rig);
    let launch = rig.meta_row("launch_id.spawned.0");
    assert!(!launch.is_empty());
    assert!(rig.tool_pid(&pane, "claude").is_some());
    write(&rig.scratch.join("launched"), b"");
    // Only the successor uses the plain playback. The running process
    // keeps its dialog script, its pid and its published conversation.
    write(&rig.scratch.join("claude.pl"), original.as_bytes());
    let result = reseat(&rig, "fake-claude-a");
    assert_eq!(result.0, Some(0), "{result:?}");
    assert_child_argv(&rig.launched());
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-a");
    assert_ne!(rig.meta_row("launch_id.spawned.0"), launch);
    assert!(
        std::fs::read(rig.scratch.join("consent-continued"))
            .unwrap_or_default()
            .is_empty(),
        "no input after the final Enter"
    );
    assert_fork_recorded(&rig, &launch);
    let log = rig.events();
    let replaced = log
        .lines()
        .position(|row| row.contains(r#""action":"session-id-replaced""#))
        .expect("replacement row");
    let stopped = log
        .lines()
        .position(|row| row.contains("stopped claude in place"))
        .expect("stop row");
    assert!(replaced < stopped, "{log}");
    // The old tool is gone. Its receipt is final and cannot answer a drain.
    assert!(
        std::fs::read(receipt)
            .expect("final key receipt")
            .is_empty()
    );
}

fn assert_witness_loss(tag: &str, when: &str, wire: &[u8]) {
    let rig = Rig::new(tag);
    let pane = dead_seat(&rig);
    let receipt = if when.ends_with("-down") {
        consent_clients(&rig, COPY_PAIR, false);
        write(&rig.scratch.join("fork-scenario"), when.as_bytes());
        consent_on_resume_frame(&rig, &copy_selection(COPY_WIDE, "Change login"), "normal")
    } else {
        fork_dialog(&rig, when)
    };
    let result = reseat(&rig, "fake-claude-b");
    assert_eq!(
        consent_wire(&receipt),
        wire,
        "{when}: key after loss of proof"
    );
    let report = assert_copy_held(&rig, &pane, &receipt, &result);
    let log = rig.events();
    assert!(
        format!("{report}\n{log}").contains("ae cannot read which conversation the tool works in"),
        "{report} {log}"
    );
    assert_eq!(
        log.matches(r#""action":"account-copy-reserved""#).count(),
        1
    );
    assert_eq!(log.matches(r#""action":"account-copy-failed""#).count(), 1);
    assert!(!log.contains("session-id-replaced"), "{log}");
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
}

#[test]
fn forkid_a_lost_or_foreign_witness_after_down_forbids_the_first_enter() {
    assert_witness_loss("forkdownmiss", "missing-down", b"\x1b[B");
    assert_witness_loss("forkdownother", "foreign-down", b"\x1b[B");
}

#[test]
fn forkid_a_lost_or_foreign_witness_between_questions_forbids_up() {
    assert_witness_loss("forkaskmiss", "missing-first", b"\r");
    assert_witness_loss("forkaskother", "foreign-first", b"\r");
}

#[test]
fn forkid_a_lost_or_foreign_witness_after_up_forbids_the_second_enter() {
    assert_witness_loss("forkupmiss", "missing-up", b"\r\x1b[A");
    assert_witness_loss("forkupother", "foreign-up", b"\r\x1b[A");
}

#[test]
fn forkid_a_different_live_conversation_is_never_reported_as_kept_or_exact() {
    let rig = Rig::new("forkother");
    let pane = super::keepconv_spec::configured(
        &rig,
        "--model opus --effort high",
        "--model sonnet --effort low",
    );
    stamp_session(&rig);
    write(&rig.scratch.join("fork-scenario"), b"other-ready");
    let receipt = consent_on_resume_frame(&rig, CONSENT2354, "steady-idle");
    let result = reseat(&rig, "fake-keep-target");
    assert_eq!(result.0, Some(0), "{result:?}");
    assert!(rig.launched().contains(&format!("--resume {ID}")));
    assert_consent_receipt_empty(&receipt);
    assert_elsewhere(&rig, &result.1, "reseated scout");
    rig.kill_tools(&pane);
    write(&rig.scratch.join("launched"), b"");
    let again = rig.run("_relaunch", &["scout"]);
    assert_eq!(again.0, Some(0), "{again:?}");
    assert!(rig.launched().contains(&format!("--resume {ID}")));
    assert_elsewhere(&rig, &again.1, "relaunched scout");
}

fn assert_elsewhere(rig: &Rig, out: &str, verb: &str) {
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    let journal = rig.events();
    for text in [out, journal.as_str()] {
        assert!(
            text.lines().any(|row| row.contains(verb)
                && row.contains("not resumed")
                && row.contains(FORK_CHILD)),
            "{text}"
        );
        assert!(
            !text.contains("kept conversation")
                && !text.contains(", kept")
                && !text.contains(": exact"),
            "{text}"
        );
    }
}

#[allow(clippy::expect_used, reason = "the real private daemon must start")]
fn fork_watch(rig: &Rig, channel: &str) -> (super::cli::OwnedChild, super::watchdog_step::Stepper) {
    let daemon = super::cli::ae()
        .arg(ae::cli::WATCHDOG_RUN)
        .arg(&rig.dir)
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
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(rig.scratch.join("watch.err")).expect("daemon log"))
        .spawn()
        .expect("private stepped watchdog");
    let mut steps = super::watchdog_step::Stepper::new(&rig.sock, channel);
    steps.ready();
    (daemon, steps)
}

#[allow(
    clippy::expect_used,
    reason = "the private fixture must publish its start change"
)]
fn watchdog_before_ready(tag: &str, change: bool) -> (Option<i32>, String, String, String) {
    let rig = Rig::new(tag);
    let _pane = dead_seat(&rig);
    let receipt = fork_dialog(&rig, "watch-first");
    let (_daemon, mut steps) = fork_watch(&rig, "fork-first");
    let (result, launch) = std::thread::scope(|scope| {
        let moving = scope.spawn(|| reseat(&rig, "fake-claude-b"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
        while !rig.scratch.join("fork-published").is_file() {
            assert!(
                std::time::Instant::now() < deadline && !moving.is_finished(),
                "no second Enter: {}",
                rig.events()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let launch = rig.meta_row("launch_id.spawned.0");
        assert!(!launch.is_empty());
        assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
        let observed = std::time::Instant::now();
        steps.step();
        assert_fork_recorded(&rig, &launch);
        assert!(!rig.events().contains(r#""action":"account-copy""#));
        if change {
            let key = "launch_id.spawned.0";
            let changed = rig.meta().replace(
                &format!("{key}={launch}\n"),
                &format!("{key}=changed-after-copy\n"),
            );
            let temp = rig.dir.join("meta.changed");
            write(&temp, changed.as_bytes());
            std::fs::rename(temp, rig.dir.join("meta")).expect("replace only the launch");
            assert_eq!(rig.meta_row(key), "changed-after-copy");
        }
        write(&rig.scratch.join("fork-release"), b"ready");
        eprintln!(
            "observed fork-published to fork-release: {:?}",
            observed.elapsed()
        );
        (moving.join().expect("reseat returned"), launch)
    });
    let elapsed =
        std::fs::read_to_string(rig.scratch.join("fork-time")).expect("ready frame released");
    eprintln!("fork-published to fork-release: {elapsed}");
    assert_eq!(consent_wire(&receipt), b"\r\x1b[A\r");
    assert!(
        std::fs::read(rig.scratch.join("consent-continued"))
            .unwrap_or_default()
            .is_empty(),
        "no input after the final Enter"
    );
    assert_fork_recorded(&rig, &launch);
    let log = rig.events();
    assert_eq!(
        log.matches(r#""action":"account-copy-reserved""#).count(),
        1,
        "{log}"
    );
    let (code, out, err) = result;
    (code, out, err, log)
}

#[test]
fn forkid_the_watchdog_can_record_the_answer_before_the_ready_frame() {
    let (code, out, err, log) = watchdog_before_ready("forkwin", false);
    assert_eq!(code, Some(0), "{out} {err} {log}");
    let report = format!("{out}\n{err}");
    assert!(
        report.contains("conversation copied")
            && report.contains(&format!("goes on as its copy {FORK_CHILD}")),
        "{report}"
    );
    assert_eq!(
        log.matches(r#""action":"account-copy""#).count(),
        1,
        "{log}"
    );
    assert!(
        log.lines()
            .any(|row| row.contains(r#""action":"account-copy""#) && row.contains(FORK_CHILD)),
        "{log}"
    );
    assert!(!log.contains("account-copy-failed"), "{log}");
}

#[test]
fn forkid_a_changed_launch_after_publication_keeps_the_copy_and_fails_the_answer() {
    let (code, out, err, log) = watchdog_before_ready("forklate", true);
    assert_eq!(code, Some(3), "{out} {err} {log}");
    let report = format!("{out}\n{err}");
    let reason = format!(
        "after the Enter: the copy is recorded as {FORK_CHILD}, keep it; the seat runs another launch than the move's"
    );
    assert!(report.contains(&reason), "{report}");
    assert!(!report.contains("conversation copied"), "{report}");
    assert_eq!(
        log.matches(r#""action":"account-copy-failed""#).count(),
        1,
        "{log}"
    );
    assert!(
        log.lines()
            .any(|row| row.contains(r#""action":"account-copy-failed""#) && row.contains(&reason)),
        "{log}"
    );
    assert!(!log.contains(r#""action":"account-copy""#), "{log}");
}

// A wide pane can put the rule's reset on the last line of the rule.
// Colour the mark itself so tmux -e starts the composer with SGR at any width.
fn copytitle_coloured(frame: &str) -> String {
    frame.replace("\n❯", "\n\x1b[38;5;246m❯\x1b[39m")
}

fn copytitle_assert_coloured(rig: &Rig, pane: &str) {
    let (ok, frame) = rig.tmux(&["capture-pane", "-e", "-p", "-t", pane]);
    assert!(
        ok && frame
            .lines()
            .any(|row| row.starts_with('\x1b') && row.contains("m❯")),
        "{frame:?}"
    );
}

#[test]
fn copytitle_a_coloured_ready_pane_reports_the_copy_that_it_opened() {
    let rig = Rig::new("colourcopy");
    let pane = dead_seat(&rig);
    let receipt = fork_dialog(&rig, "move");
    let ready = copytitle_coloured(READY_ACCOUNT);
    write(&rig.scratch.join("consent-idle"), ready.as_bytes());
    let result = reseat(&rig, "fake-claude-b");
    assert_eq!(result.0, Some(0), "{result:?}");
    assert_authorized_copy(
        &rig,
        (&pane, "spawned.0", "scout", ID),
        &receipt,
        b"\r\x1b[A\r",
        None,
    );
    assert_fork_recorded(&rig, &rig.meta_row("launch_id.spawned.0"));
    copytitle_assert_coloured(&rig, &pane);
    let proof = format!(
        "carried, goes on as its copy {FORK_CHILD}, conversation copied ({COPY_SOURCE} -> {COPY_TARGET})"
    );
    assert!(
        result.1.lines().any(|line| line.ends_with(&proof)),
        "{result:?}"
    );
    assert!(!result.1.contains("could not check"), "{result:?}");
}

// Claude Code 2.1.358. The organization rows are masked captures. The account
// with this login showed a flat cap, so its titled variant is a shape test.
fn copytitle_account(frame: &str, question: &str) -> String {
    let title = question.trim_end().lines().next_back().unwrap_or_default();
    let body = frame.trim_end().replace('▔', "─");
    format!("{body}\n{title}\n")
}

#[test]
fn copytitle_both_questions_with_their_own_title_are_answered_in_both_forms() {
    for (tag, first, back, yes, idle) in [
        (
            "ctcut",
            include_str!("../fixtures/claude-copy-session/copytitle-org-cut-80-first-copy.txt"),
            include_str!("../fixtures/claude-copy-session/copytitle-org-cut-80-second.txt"),
            include_str!(
                "../fixtures/claude-copy-session/copytitle-org-cut-80-second-continue.txt"
            ),
            READY_ORG,
        ),
        (
            "ctshort",
            include_str!("../fixtures/claude-copy-session/copytitle-org-short-120-first-copy.txt"),
            include_str!("../fixtures/claude-copy-session/copytitle-org-short-120-second.txt"),
            include_str!(
                "../fixtures/claude-copy-session/copytitle-org-short-120-second-continue.txt"
            ),
            READY_ORG,
        ),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        let receipt = orgform_resume(&rig, first, back, yes, idle);
        let result = reseat(&rig, "fake-claude-b");
        assert_eq!(result.0, Some(0), "{tag}: {result:?}");
        assert_authorized_copy(
            &rig,
            (&pane, "spawned.0", "scout", ID),
            &receipt,
            b"\r\x1b[A\r",
            None,
        );
    }
    let rig = Rig::new("ctacct");
    let pane = dead_seat(&rig);
    let titled = |frame| {
        copytitle_account(
            frame,
            include_str!("../fixtures/claude-copy-session/copytitle-org-short-120-first-copy.txt"),
        )
    };
    let receipt = orgform_resume(
        &rig,
        &titled(SECOND_ACCOUNT),
        &titled(BACK_ACCOUNT),
        &titled(CONTINUE_ACCOUNT),
        READY_ACCOUNT,
    );
    let result = reseat(&rig, "fake-claude-b");
    assert_eq!(result.0, Some(0), "{result:?}");
    assert_authorized_copy(
        &rig,
        (&pane, "spawned.0", "scout", ID),
        &receipt,
        b"\r\x1b[A\r",
        None,
    );
}

#[test]
fn copytitle_without_authority_each_titled_question_holds_with_no_input() {
    for (tag, frame) in [
        (
            "ctfirst",
            include_str!("../fixtures/claude-copy-session/copytitle-org-cut-80-first-copy.txt"),
        ),
        (
            "ctback",
            include_str!("../fixtures/claude-copy-session/copytitle-org-short-120-second.txt"),
        ),
    ] {
        let rig = Rig::new(tag);
        let pane = dead_seat(&rig);
        let receipt = consent_on_resume_frame(&rig, frame, "normal");
        let result = reseat(&rig, "fake-claude-b");
        assert_copy_held(&rig, &pane, &receipt, &result);
        assert_consent_receipt_empty(&receipt);
        assert!(!rig.events().contains("account-copy-reserved"));
    }
}

const COPYTITLE_WIDE: &str =
    include_str!("../fixtures/claude-copy-session/copytitle-org-138-first.txt");

#[test]
fn copytitle_the_permanent_fourth_choice_gets_no_reservation_and_no_key() {
    let rig = Rig::new("ctnever");
    let pane = dead_seat(&rig);
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "138", "-y", "40"])
            .0
    );
    consent_clients(&rig, COPY_PAIR, false);
    let frame = copy_selection(COPYTITLE_WIDE, ORG_NEVER);
    assert!(frame.contains("❯ Continue, and don't ask again for "));
    let receipt = consent_on_resume_frame(&rig, &frame, "normal");
    let result = reseat(&rig, "fake-claude-b");
    assert_copy_held(&rig, &pane, &receipt, &result);
    assert_consent_receipt_empty(&receipt);
    assert!(!rig.events().contains("account-copy-reserved"));
}

#[test]
fn copytitle_a_whole_fourth_choice_still_takes_only_two_downs_to_copy() {
    let rig = Rig::new("ctwhole");
    let pane = dead_seat(&rig);
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "138", "-y", "40"])
            .0
    );
    let receipt = orgform_resume(
        &rig,
        COPYTITLE_WIDE,
        include_str!("../fixtures/claude-copy-session/copytitle-org-short-120-second.txt"),
        include_str!("../fixtures/claude-copy-session/copytitle-org-short-120-second-continue.txt"),
        READY_ORG,
    );
    let result = reseat(&rig, "fake-claude-b");
    assert_eq!(result.0, Some(0), "{result:?}");
    assert_authorized_copy(
        &rig,
        (&pane, "spawned.0", "scout", ID),
        &receipt,
        b"\x1b[B\x1b[B\r\x1b[A\r",
        None,
    );
}

#[test]
fn copytitle_the_thirteenth_read_catches_the_question() {
    copytitle_startup("read-window");
}

#[test]
fn copytitle_two_equal_coloured_composers_end_early() {
    copytitle_startup("steady-idle");
}

fn copytitle_startup(mode: &str) {
    let rig = Rig::new(mode);
    let pane = dead_seat(&rig);
    let late = mode == "read-window";
    consent_clients(&rig, if late { COPY_PAIR } else { "" }, false);
    let receipt = consent_on_resume_frame(&rig, CONSENT2354, mode);
    if late {
        write(&rig.scratch.join("copy-late"), b"yes");
    } else {
        let frame = include_str!("../fixtures/harness-state/claude-idle-167x40.txt");
        let styled = copytitle_coloured(frame);
        write(&rig.scratch.join("consent-idle"), styled.as_bytes());
    }
    let result = copy_trace_reseat(&rig, &pane, mode);
    let trace = std::fs::read_to_string(rig.scratch.join("copy-trace")).unwrap_or_default();
    let frames: Vec<_> = trace
        .lines()
        .filter_map(|line| line.strip_prefix("startup read "))
        .collect();
    assert_eq!(result.0, Some(0), "{mode}: {result:?}\n{trace}");
    if late {
        assert_authorized_copy(
            &rig,
            (&pane, "spawned.0", "scout", ID),
            &receipt,
            b"\x1b[B\x1b[B\r",
            None,
        );
        assert!(frames.starts_with(&["splash"; 12]), "{trace}");
        assert_eq!(frames.get(12), Some(&"dialog"), "{trace}");
        assert!(!trace.contains("startup fixture:"), "{trace}");
        assert!(trace.lines().any(|line| line == "read Idle"), "{trace}");
    } else {
        copytitle_assert_coloured(&rig, &pane);
        assert_consent_receipt_empty(&receipt);
        assert_eq!(
            frames,
            ["idle-a", "idle-a", "idle-a"],
            "two consent reads and one report: {trace}"
        );
        assert!(!result.1.contains("could not check"), "{result:?}");
    }
}

// Synthetic family only. The same 201 old message ids and times travel to
// both copies. No automatic selection by parent, owner or apparent recency.
const SIBLING: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const WANTED: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const STRANGER: &str = "99999999-9999-4999-8999-999999999999";

fn transcript(rig: &Rig, home: &str, id: &str) -> PathBuf {
    account(rig, home)
        .join("projects")
        .join(ae::carry::project_key(&work_dir(rig)))
        .join(format!("{id}.jsonl"))
}

fn copy_rows(id: &str, day: u8) -> String {
    let owner = format!(
        r#"{{"type":"session-owner","sessionId":"{id}","accountUuid":"77777777-7777-4777-8777-777777777777"}}"#
    );
    let mut rows = format!("{owner}\n{{\"type\":\"api-request-route\",\"sessionId\":\"{id}\"}}\n");
    let origin = if id == ID {
        String::new()
    } else {
        format!(
            r#","forkedFrom":{{"sessionId":"{ID}","messageUuid":"11111111-1111-4111-8111-111111111111"}}"#
        )
    };
    for n in 0..201 {
        let _ = writeln!(
            rows,
            r#"{{"type":"user","uuid":"11111111-1111-4111-8111-{n:012}","sessionId":"{id}"{origin},"timestamp":"2026-12-01T10:{:02}:{:02}.000Z"}}"#,
            n / 60,
            n % 60
        );
    }
    for n in 204..228 {
        let (via, source) = match n {
            208 => ("branch", ID),
            215 => ("fork", ID),
            220 => ("compact", id),
            _ => {
                let _ = writeln!(rows, "{owner}");
                continue;
            }
        };
        let _ = writeln!(
            rows,
            r#"{{"type":"derived-from","sessionId":"{id}","sourceSessionId":"{source}","via":"{via}"}}"#
        );
    }
    for hour in [10, 11] {
        let _ = writeln!(
            rows,
            r#"{{"type":"assistant","sessionId":"{id}","timestamp":"2026-12-{day:02}T{hour}:00:00.000Z"}}"#
        );
    }
    rows
}

fn siblings(rig: &Rig) {
    for home in ["a", "b"] {
        write(&transcript(rig, home, ID), copy_rows(ID, 1).as_bytes());
    }
    write(
        &transcript(rig, "a", WANTED),
        copy_rows(WANTED, 21).as_bytes(),
    );
    write(
        &transcript(rig, "a", SIBLING),
        copy_rows(SIBLING, 22).as_bytes(),
    );
}

fn outside(rig: &Rig, args: &[&str]) -> (Option<i32>, String, String) {
    let out = super::cli::ae()
        .env("AE_HOME", &rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .env_remove("CLAUDE_CONFIG_DIR")
        .args(args)
        .output()
        .unwrap_or_else(|why| panic!("run {args:?}: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

// The first process already loaded its playback. Keep its input log
// separate from that of the successor, which proves the exact resume.
fn successor(rig: &Rig, home: &str, dialog: bool) {
    let script = rig.scratch.join("consent-playback.pl");
    let body = std::fs::read_to_string(&script).unwrap_or_else(|why| panic!("{why}"));
    write(&rig.scratch.join("fork-scenario"), b"chosen");
    let mode = if dialog { "normal" } else { "steady-idle" };
    let home_check = format!(
        r#"die 'wrong store' unless Cwd::realpath($ENV{{CLAUDE_CONFIG_DIR}}) eq Cwd::realpath("$root/home-{home}");
$home = "$root/home-{home}";
my $project ="#
    );
    let next = body
        .replace("my $mode = 'normal';", &format!("my $mode = '{mode}';"))
        .replace("my $project =", &home_check)
        .replace("consent-received", "choice-received");
    assert!(next.contains(&format!("$home = \"$root/home-{home}\";")));
    write(&script, next.as_bytes());
    write(&rig.scratch.join("launched"), b"");
}

fn chosen(rig: &Rig, old: &str, home: &str, result: &(Option<i32>, String, String)) {
    let report = &result.1;
    assert!(report.contains(&format!("'scout' records conversation {WANTED} now and leaves {old}, kept as prior. ae did not check how the two are related.")),"{report}");
    let launched = rig.launched();
    let args: Vec<_> = launched.split_whitespace().collect();
    assert_eq!(
        args.iter().filter(|word| **word == "--resume").count(),
        1,
        "{launched}"
    );
    assert!(
        args.windows(2).any(|p| p == ["--resume", WANTED]),
        "{launched}"
    );
    assert!(
        !args.contains(&"--session-id")
            && [ID, SIBLING, FORK_CHILD]
                .iter()
                .all(|other| !args.contains(other)),
        "{launched}"
    );
    assert_eq!(rig.meta_row("harness_session.spawned.0"), WANTED);
    let prior = rig.meta_row("harness_session_prior.spawned.0");
    let previous = format!("claude:{old}");
    assert_eq!(prior.split(',').next_back(), Some(previous.as_str()));
    assert_eq!(
        rig.meta_row("config_home.spawned.0"),
        account(rig, home).display().to_string()
    );
    let marker = std::fs::read_to_string(rig.dir.join("must_resume.spawned.0")).unwrap_or_default();
    let launch = rig.meta_row("launch_id.spawned.0");
    assert!(
        !launch.is_empty()
            && marker
                .lines()
                .any(|row| row == format!("{WANTED} {launch}")),
        "{marker}"
    );
    let log = rig.events();
    assert!(
        log.lines()
            .any(|row| row.contains(&format!("conversation {WANTED}, chosen"))),
        "{log}"
    );
}

fn at_question(rig: &Rig) -> (String, PathBuf) {
    let pane = dead_seat(rig);
    consent_clients(rig, "", false);
    write(&rig.scratch.join("fork-scenario"), b"human");
    let receipt = consent_on_resume_frame(rig, SECOND_ACCOUNT, "normal");
    let result = reseat(rig, "fake-claude-b");
    assert_copy_held(rig, &pane, &receipt, &result);
    assert_consent_receipt_empty(&receipt);
    (pane, receipt)
}

#[test]
fn the_older_sibling_in_another_login_starts_from_the_question_and_after_a_human_copy() {
    for (tag, old) in [("choosex", ID), ("choosed", FORK_CHILD)] {
        let rig = Rig::new(tag);
        let (pane, receipt) = if old == ID {
            at_question(&rig)
        } else {
            let (pane, _, receipt) = human_copy(&rig);
            let (daemon, mut steps) = fork_watch(&rig, "watch-choice");
            steps.step();
            assert_fork_recorded(&rig, &rig.meta_row("launch_id.spawned.0"));
            drop(steps);
            drop(daemon);
            (pane, receipt)
        };
        siblings(&rig);
        assert!(rig.tool_pid(&pane, "claude").is_some());
        assert_consent_receipt_empty(&receipt);
        let before = [("a", ID), ("a", SIBLING), ("a", WANTED), ("b", ID)]
            .map(|(home, id)| transcript(&rig, home, id));
        let bytes = before
            .each_ref()
            .map(|p| std::fs::read(p).unwrap_or_else(|why| panic!("{}: {why}", p.display())));
        let also = transcript(&rig, "b", FORK_CHILD);
        let child = std::fs::read(&also).ok();
        assert_eq!(child.is_some(), old == FORK_CHILD);
        successor(&rig, "a", false);
        let result = rig.run_top(
            &rig.main_pane,
            &[
                "reseat",
                &rig.session,
                "scout",
                "--conversation",
                &format!("{WANTED}@{COPY_SOURCE}"),
                "--using",
                "fake-claude-a",
                "--stop-unknown",
            ],
        );
        assert_eq!(result.0, Some(0), "{result:?}");
        chosen(&rig, old, "a", &result);
        assert!(
            result
                .1
                .contains(&format!("to fake-claude-a, conversation {WANTED} chosen")),
            "{result:?}"
        );
        assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-a");
        assert!(!transcript(&rig, "b", WANTED).exists());
        assert!(
            std::fs::read(&receipt)
                .unwrap_or_else(|why| panic!("{why}"))
                .is_empty()
        );
        assert_consent_receipt_empty(&rig.scratch.join("choice-received"));
        assert_eq!(std::fs::read(also).ok(), child);
        for (path, was) in before.iter().zip(bytes) {
            assert_eq!(
                std::fs::read(path).unwrap_or_default(),
                was,
                "{}",
                path.display()
            );
        }
    }
}

#[test]
fn a_plain_stop_remembers_the_human_copy_without_a_watchdog() {
    let rig = Rig::new("plainfork");
    let (pane, _, _) = human_copy(&rig);
    let launch = rig.meta_row("launch_id.spawned.0");
    assert!(rig.tool_pid(&pane, "claude").is_some() && !launch.is_empty());
    finish_copy(&rig, &["stop", &rig.session]);
    assert_fork_recorded(&rig, &launch);
}

fn pick(rig: &Rig, word: &str) -> (Option<i32>, String, String) {
    outside(
        rig,
        &[
            "reseat",
            &rig.session,
            "scout",
            "--conversation",
            word,
            "--stop-unknown",
        ],
    )
}

fn untouched(
    rig: &Rig,
    pane: &str,
    reason: &str,
    attempt: impl FnOnce() -> (Option<i32>, String, String),
) {
    let pid = rig.tool_pid(pane, "claude");
    assert!(pid.is_some());
    let before = (rig.meta(), rig.launched());
    let (code, out, err) = attempt();
    assert_eq!(code, Some(1), "{out} {err}");
    assert!(
        err.to_ascii_lowercase().contains("nothing was stopped") && err.contains(reason),
        "{reason}: {out} {err}"
    );
    assert_eq!(rig.tool_pid(pane, "claude"), pid);
    assert_eq!(before, (rig.meta(), rig.launched()));
}

#[test]
fn the_answer_is_a_named_file_and_never_a_guess_or_a_path_to_open() {
    let rig = Rig::new("choiceno");
    let (pane, receipt) = at_question(&rig);
    siblings(&rig);
    bad_words(&rig);
    unreadable_answers(&rig, &pane);
    assert_consent_receipt_empty(&receipt);
    let other = transcript(&rig, "b", WANTED);
    let source = transcript(&rig, "a", WANTED);
    let bytes = std::fs::read(&source).unwrap_or_default();
    assert!(bytes.len() > 100);
    let row = bytes.iter().rposition(|b| *b == b'\n').unwrap_or_default();
    let short = bytes[..row]
        .iter()
        .rposition(|b| *b == b'\n')
        .unwrap_or_default()
        + 1;
    let more = [bytes.as_slice(), b"{\"type\":\"info\"}\n"].concat();
    let word = format!("{WANTED}@{COPY_SOURCE}");
    for data in [&bytes[..short], more.as_slice()] {
        write(&other, data);
        untouched(&rig, &pane, &format!("{WANTED} lies in 2 logins"), || {
            let result = pick(&rig, WANTED);
            for name in [COPY_SOURCE, COPY_TARGET] {
                let command = format!(
                    "ae reseat {} scout --conversation {WANTED}@{name}",
                    rig.session
                );
                assert!(
                    result.2.lines().any(|line| line.trim_start() == command),
                    "{result:?}"
                );
            }
            result
        });
        untouched(
            &rig,
            &pane,
            &format!("login {COPY_TARGET} holds another file of {WANTED}"),
            || pick(&rig, &word),
        );
        assert_eq!(std::fs::read(&other).unwrap_or_default(), data);
        assert_eq!(std::fs::read(&source).unwrap_or_default(), bytes);
        assert_consent_receipt_empty(&receipt);
    }
    write(&other, &bytes);
    untouched(&rig, &pane, "frame not proven", || {
        let result = outside(
            &rig,
            &["reseat", &rig.session, "scout", "--conversation", &word],
        );
        assert!(
            result.2.contains(&format!("--conversation {word}"))
                && result.2.contains("--stop-unknown"),
            "{result:?}"
        );
        result
    });
    assert_consent_receipt_empty(&receipt);
    successor(&rig, "b", true);
    let result = pick(&rig, &word);
    assert_eq!(result.0, Some(3), "{result:?}");
    chosen(&rig, ID, "b", &result);
    assert!(rig.tool_pid(&pane, "claude").is_some());
    assert!(
        result.1.contains(CONSENT_STOP) || result.2.contains(CONSENT_STOP),
        "{result:?}"
    );
    assert_consent_receipt_empty(&rig.scratch.join("choice-received"));
    assert_eq!(std::fs::read(&other).unwrap_or_default(), bytes);
}

#[test]
fn only_the_current_id_is_claimed_and_a_broken_record_cannot_release_it() {
    let rig = Rig::new("choiceowner");
    let (pane, receipt) = at_question(&rig);
    siblings(&rig);
    let third = rig.scratch.join("sessions/neighbor/meta");
    write(
        &third,
        b"schema=2\nseat.main=neighbor\nharness_session.main=",
    );
    untouched(
        &rig,
        &pane,
        &format!("cannot prove that no other seat records {WANTED}"),
        || pick(&rig, WANTED),
    );
    write(
        &third,
        format!("schema=2\nsession=neighbor\nseat.main=neighbor\nharness_session.main={WANTED}\n")
            .as_bytes(),
    );
    untouched(
        &rig,
        &pane,
        &format!("neighbor:main records {WANTED}"),
        || pick(&rig, WANTED),
    );
    write(&third,format!("schema=2\nsession=neighbor\nseat.main=neighbor\nharness_session.main={STRANGER}\nharness_session_prior.main=claude:{WANTED}\n").as_bytes());
    let saved = rig.meta();
    write(
        &rig.dir.join("meta"),
        format!("{saved}seat.worker.1=other\nharness_session.worker.1={WANTED}\n").as_bytes(),
    );
    untouched(
        &rig,
        &pane,
        &format!("{}:worker.1 records {WANTED}", rig.session),
        || pick(&rig, WANTED),
    );
    write(&rig.dir.join("meta"), saved.as_bytes());
    let lock = ae::store::lock(
        &rig.scratch.join("sessions/.conversation-choice.lock"),
        std::time::Duration::ZERO,
    )
    .unwrap_or_else(|why| panic!("choice lock: {why}"));
    untouched(&rig, &pane, "another choice of a conversation runs", || {
        pick(&rig, WANTED)
    });
    drop(lock);
    assert_consent_receipt_empty(&receipt);
    let original = std::fs::read(transcript(&rig, "a", WANTED)).unwrap_or_default();
    assert!(!original.is_empty() && !transcript(&rig, "b", WANTED).exists());
    successor(&rig, "b", true);
    let result = pick(&rig, WANTED);
    assert_eq!(result.0, Some(3), "{result:?}");
    chosen(&rig, ID, "b", &result);
    assert!(rig.tool_pid(&pane, "claude").is_some());
    assert!(
        result.1.contains(CONSENT_STOP) || result.2.contains(CONSENT_STOP),
        "{result:?}"
    );
    assert_consent_receipt_empty(&rig.scratch.join("choice-received"));
    for home in ["a", "b"] {
        assert_eq!(
            std::fs::read(transcript(&rig, home, WANTED)).unwrap_or_default(),
            original
        );
    }
}

#[test]
fn a_worker_cannot_choose_and_a_human_copy_during_the_question_requires_a_new_command() {
    let rig = Rig::new("choiceactor");
    let (pane, _, receipt) = human_copy(&rig);
    siblings(&rig);
    let worker = rig.seat("worker.0", "peer", "opencode");
    let args = [
        "reseat",
        &rig.session,
        "scout",
        "--conversation",
        WANTED,
        "--stop-unknown",
    ];
    untouched(
        &rig,
        &pane,
        "only the lead, the colead or a shell outside ae",
        || rig.run_top(&worker, &args),
    );
    let launch = rig.meta_row("launch_id.spawned.0");
    let pid = rig.tool_pid(&pane, "claude");
    let result = outside(&rig, &args);
    assert_eq!(result.0, Some(1), "{result:?}");
    assert!(
        result.2.contains(FORK_CHILD)
            && result
                .2
                .to_ascii_lowercase()
                .contains("nothing was stopped")
            && result.2.contains("again"),
        "{result:?}"
    );
    assert_fork_recorded(&rig, &launch);
    assert_eq!(rig.tool_pid(&pane, "claude"), pid);
    assert_consent_receipt_empty(&receipt);
    assert!(!transcript(&rig, "b", WANTED).exists());
}

#[test]
fn a_human_copy_without_provable_origin_is_never_an_unknown_frame_override() {
    let rig = Rig::new("choicegap");
    let (pane, _, receipt) = human_copy(&rig);
    siblings(&rig);
    write(&transcript(&rig, "b", FORK_CHILD), b"{\"type\":\"info\"}\n");
    untouched(&rig, &pane, "could not prove or record", || {
        pick(&rig, WANTED)
    });
    assert_consent_receipt_empty(&receipt);
    assert!(!transcript(&rig, "b", WANTED).exists());
}

#[test]
fn a_stopped_session_requires_an_idle_resume_and_the_choice_still_works_after_it() {
    let rig = Rig::new("choiceres");
    let config = rig.scratch.join("config");
    let (_pane, _receipt) = at_question(&rig);
    siblings(&rig);
    let cfg = std::fs::read_to_string(&config).unwrap_or_default();
    write(
        &config,
        cfg.replace(
            "[workspace]\n",
            "[roster]\nlead = fake-opencode\n[workspace]\nwatchdog = false\nchat = off\n",
        )
        .as_bytes(),
    );
    finish_copy(&rig, &["stop", &rig.session]);
    let line = format!(
        "The session is stopped: run ae {} first, then the command.",
        rig.session
    );
    let result = pick(&rig, WANTED);
    assert_eq!(result.0, Some(1), "{result:?}");
    assert!(result.2.contains(&line), "{result:?}");
    assert!(!rig.tmux(&["has-session", "-t", &rig.session]).0);
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    successor(&rig, "b", false);
    let result = outside(
        &rig,
        &[
            ae::cli::LAUNCH,
            "--home",
            &rig.scratch.display().to_string(),
            "--cwd",
            &work_dir(&rig).display().to_string(),
            "--global",
            &rig.scratch.join("config").display().to_string(),
            "--server-kind",
            "socket",
            "--server",
            &rig.sock.display().to_string(),
            "--no-attach",
            "--no-autostart",
            "--",
            "--local",
            &rig.session,
        ],
    );
    assert_eq!(result.0, Some(0), "{result:?}");
    let panes = crate::support::observe(
        |args| rig.tmux(args),
        &[
            "list-panes",
            "-s",
            "-t",
            &rig.session,
            "-F",
            "#{@ae_agent} #{pane_id}",
        ],
        std::time::Instant::now() + crate::support::SETUP_WAIT,
        |text| text.lines().any(|row| row.starts_with("scout ")),
    );
    let pane = panes
        .lines()
        .find_map(|row| row.strip_prefix("scout "))
        .unwrap_or_else(|| panic!("{panes}"));
    let frame = crate::support::observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", pane],
        std::time::Instant::now() + crate::support::SETUP_WAIT,
        |text| text.contains("cache warm") || text.contains(" ready (Branch) "),
    );
    assert!(
        frame.contains("cache warm") || frame.contains(" ready (Branch) "),
        "{frame}"
    );
    assert!(rig.launched().contains(&format!("--resume {ID}")));
    assert_consent_receipt_empty(&rig.scratch.join("choice-received"));
    successor(&rig, "b", false);
    let result = pick(&rig, WANTED);
    assert_eq!(result.0, Some(0), "{result:?}");
    chosen(&rig, ID, "b", &result);
}

// The old tool swaps the source exactly when its pane is respawned.
// The exit hook must consume the replacement on either signal or EOF.
fn replacing_on_exit(rig: &Rig) -> String {
    let pane = dead_seat(rig);
    consent_clients(rig, "", false);
    let receipt = consent_on_resume_frame(rig, SECOND_ACCOUNT, "normal");
    let file = rig.scratch.join("consent-playback.pl");
    let script = std::fs::read_to_string(&file).unwrap_or_default();
    let hook = r#"
$SIG{HUP} = $SIG{TERM} = sub { exit 0; };
END {
    $SIG{HUP} = $SIG{TERM} = 'IGNORE';
    if (-e "$root/link-on-exit") {
        my $project = read_raw("$root/swap-path");
        rename($project, "$root/aside") or die 'move project';
        symlink("$root/aside", $project) or die 'link project';
    }
    if (-e "$root/swap-in") {
        my $target = read_raw("$root/swap-path");
        rename("$root/swap-in", $target) or die 'swap';
    }
}
my $mode ="#;
    let with_hook = script.replacen("my $mode =", hook, 1);
    assert_ne!(script, with_hook);
    write(&file, with_hook.as_bytes());
    let result = reseat(rig, "fake-claude-b");
    assert_copy_held(rig, &pane, &receipt, &result);
    pane
}

#[test]
fn the_dead_proof_does_not_authorize_a_different_file_or_a_fresh_launch() {
    for (tag, local) in [("pinlocal", true), ("pincarry", false)] {
        let rig = Rig::new(tag);
        let pane = replacing_on_exit(&rig);
        siblings(&rig);
        let source = transcript(&rig, "a", WANTED);
        let swap = rig.scratch.join("swap-in");
        let replacement = copy_rows(WANTED, 23);
        write(&swap, replacement.as_bytes());
        write(
            &rig.scratch.join("swap-path"),
            source.as_os_str().as_encoded_bytes(),
        );
        let meta = std::fs::metadata(&source).unwrap_or_else(|why| panic!("{why}"));
        let time = meta.modified().unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(meta.len(), replacement.len() as u64);
        assert!(
            std::fs::File::options()
                .write(true)
                .open(&swap)
                .and_then(|f| f.set_modified(time))
                .is_ok()
        );
        let word = format!("{WANTED}@{COPY_SOURCE}");
        let mut args = vec![
            "reseat",
            rig.session.as_str(),
            "scout",
            "--conversation",
            word.as_str(),
            "--stop-unknown",
        ];
        if local {
            args.extend(["--using", "fake-claude-a"]);
        }
        successor(&rig, if local { "a" } else { "b" }, false);
        let result = outside(&rig, &args);
        assert!(!swap.exists(), "the fixture must swap on exit: {result:?}");
        assert_eq!(
            std::fs::read(source).unwrap_or_default(),
            replacement.as_bytes()
        );
        assert_eq!(result.0, Some(1), "{result:?}");
        assert!(
            result.2.contains(
                "'scout' was stopped and does not run. Nothing else was started. Run again:"
            ) && result.2.contains(&format!("--conversation {word}")),
            "{result:?}"
        );
        assert!(rig.tool_pid(&pane, "claude").is_none());
        assert!(rig.launched().is_empty(), "{}", rig.launched());
        assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
        assert!(!transcript(&rig, "b", WANTED).exists());
        assert!(
            !rig.events()
                .contains(&format!("conversation {WANTED}, chosen"))
        );
    }
}

#[test]
fn a_person_can_name_an_unrelated_id_even_if_it_has_a_child() {
    let rig = Rig::new("choicename");
    let (_pane, _receipt) = at_question(&rig);
    let row = format!("{{\"type\":\"user\",\"sessionId\":\"{WANTED}\"}}\n");
    write(&transcript(&rig, "a", WANTED), row.as_bytes());
    write(
        &transcript(&rig, "a", SIBLING),
        copy_rows(SIBLING, 22).replace(ID, WANTED).as_bytes(),
    );
    successor(&rig, "b", false);
    let answer = outside(
        &rig,
        &[
            "reseat",
            &rig.session,
            "scout",
            &format!("--conversation={WANTED}"),
            "--stop-unknown",
        ],
    );
    assert_eq!(answer.0, Some(0), "{answer:?}");
    chosen(&rig, ID, "b", &answer);
    for login in ["a", "b"] {
        assert_eq!(
            std::fs::read(transcript(&rig, login, WANTED)).unwrap_or_default(),
            row.as_bytes()
        );
    }
}

#[test]
fn a_colead_can_choose_exactly_the_store_that_the_command_names() {
    let rig = Rig::new("choicepair");
    let (_pane, _receipt) = at_question(&rig);
    siblings(&rig);
    let partner = rig.seat("worker.0", "colead", "opencode");
    write(
        &rig.dir.join("meta"),
        rig.meta()
            .replace("layout=vertical\n", "layout=lead-pair\n")
            .as_bytes(),
    );
    successor(&rig, "b", false);
    let answer = rig.run_top(
        &partner,
        &[
            "reseat",
            &rig.session,
            "scout",
            "--conversation",
            WANTED,
            "--stop-unknown",
        ],
    );
    assert_eq!(answer.0, Some(0), "{answer:?}");
    chosen(&rig, ID, "b", &answer);
}

#[test]
fn two_sessions_choosing_the_same_id_publish_it_once() {
    one_publication(["firsta", "firstb"], Some(0));
    one_publication(["seconda", "secondb"], Some(1));
    one_publication(["winnera", "winnerb"], None);
}

fn one_publication(tags: [&str; 2], ahead: Option<usize>) {
    let first = Rig::new(tags[0]);
    let mut second = Rig::new(tags[1]);
    for rig in [&first, &second] {
        let _pane = dead_seat(rig);
        consent_clients(rig, "", false);
        write(
            &transcript(rig, "a", WANTED),
            copy_rows(WANTED, 21).as_bytes(),
        );
        write(&rig.scratch.join("launched"), b"");
    }
    // A single census and choice lock. Each fake keeps its own socket,
    // cwd, private store and argv log. No process runs in the dead seats.
    let other_id = "66666666-6666-4666-8666-666666666666";
    write(
        &second.dir.join("meta"),
        second
            .meta()
            .replace(&second.meta_row("session_id"), other_id)
            .as_bytes(),
    );
    assert!(
        second
            .tmux(&[
                "set-option",
                "-t",
                &second.session,
                "@ae_session_uuid",
                other_id
            ])
            .0
    );
    let moved = first.scratch.join("sessions").join(&second.session);
    assert!(std::fs::rename(&second.dir, &moved).is_ok());
    second.dir = moved;
    // Both commands discover logins through the first AE_HOME. The second
    // profile still launches its own fake, in its own project and store.
    let config = first.scratch.join("config");
    let mut body = std::fs::read_to_string(&config).unwrap_or_else(|why| panic!("{why}"));
    writeln!(
        body,
        "second-source = {} config_home={}",
        second.scratch.join("tools/claude").display(),
        account(&second, "a").display()
    )
    .unwrap_or_else(|why| panic!("{why}"));
    write(&config, body.as_bytes());
    let run = |rig: &Rig| {
        super::cli::ae()
            .env("AE_HOME", &first.scratch)
            .env("HOME", &first.scratch)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_SENDER_OVERRIDE")
            .args(["reseat", &rig.session, "scout", "--conversation", WANTED])
            .output()
            .unwrap_or_else(|why| panic!("{why}"))
    };
    // Each contender must win alone and exclude the other by its published
    // claim. Keep the simultaneous case too, where the lock can refuse one.
    let cases = if let Some(index) = ahead {
        let seats = [&first, &second];
        let winner = seats[index];
        let loser = seats[1 - index];
        let one = run(winner);
        assert!(one.status.success(), "{}: {one:?}", winner.session);
        let two = run(loser);
        let why = String::from_utf8_lossy(&two.stderr);
        assert!(
            why.contains(&format!("{}:spawned.0 records {WANTED}", winner.session)),
            "{two:?}"
        );
        [(winner, one), (loser, two)]
    } else {
        let gate = std::sync::Barrier::new(2);
        let race = |rig: &Rig| {
            let _ = gate.wait();
            run(rig)
        };
        std::thread::scope(|scope| {
            let one = scope.spawn(|| race(&first));
            let two = race(&second);
            [
                (
                    &first,
                    one.join().unwrap_or_else(|_| panic!("first choice")),
                ),
                (&second, two),
            ]
        })
    };
    one_winner(cases);
}

fn one_winner(cases: [(&Rig, std::process::Output); 2]) {
    assert_eq!(
        cases.iter().filter(|(_, r)| r.status.success()).count(),
        1,
        "{:?}",
        [&cases[0].1, &cases[1].1]
    );
    for (rig, out) in cases {
        if out.status.success() {
            assert_eq!(rig.meta_row("harness_session.spawned.0"), WANTED);
            let launched = rig.launched();
            // The prompt spans many lines. The fake writes one cwd per launch.
            let starts = launched
                .lines()
                .filter(|line| line.starts_with("cwd="))
                .count();
            assert_eq!(starts, 1, "{launched}");
            assert!(
                launched.contains(&format!("--resume {WANTED}")),
                "{launched}"
            );
        } else {
            let why = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{why}");
            assert!(
                why.contains("another choice of a conversation runs")
                    || why.contains(&format!(":spawned.0 records {WANTED}")),
                "{why}"
            );
            assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
            assert!(rig.launched().is_empty());
        }
    }
}

fn bad_words(rig: &Rig) {
    let empty = format!("{WANTED}@");
    for tail in [
        vec![],
        vec!["x"],
        vec!["AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA"],
        vec![empty.as_str()],
        vec![WANTED, "--fast"],
        vec![WANTED, "--no-fast"],
    ] {
        let mut args = vec!["reseat", rig.session.as_str(), "scout", "--conversation"];
        args.extend(tail);
        let result = outside(rig, &args);
        assert_eq!(result.0, Some(2), "{args:?} {result:?}");
    }
}

fn unreadable_answers(rig: &Rig, pane: &str) {
    untouched(
        rig,
        pane,
        &format!("{ID} is the recorded conversation"),
        || pick(rig, &format!("{ID}@{COPY_TARGET}")),
    );
    untouched(rig, pane, &format!("no login holds {STRANGER}"), || {
        pick(rig, STRANGER)
    });
    let login = account(rig, "a").join("not-listed");
    write(
        &login
            .join("projects")
            .join(ae::carry::project_key(&work_dir(rig)))
            .join(format!("{WANTED}.jsonl")),
        copy_rows(WANTED, 1).as_bytes(),
    );
    untouched(
        rig,
        pane,
        &format!("login {} does not hold {WANTED}", login.display()),
        || {
            let result = pick(rig, &format!("{WANTED}@{}", login.display()));
            assert!(
                result.2.contains(&format!(
                    "ae reseat {} scout --conversation {WANTED}@{COPY_SOURCE}",
                    rig.session
                )),
                "{result:?}"
            );
            result
        },
    );
    let bad = transcript(rig, "a", STRANGER);
    let valid = copy_rows(STRANGER, 15);
    for invalid in [
        String::new(),
        "{\"type\":\"info\"}\n".to_owned(),
        format!("{{bad json}}\n{valid}"),
        format!("{}{valid}", copy_rows(SIBLING, 15)),
    ] {
        write(&bad, invalid.as_bytes());
        untouched(rig, pane, &format!("ae could not read {STRANGER}"), || {
            pick(rig, STRANGER)
        });
    }
    let link = bad.with_extension("hidden");
    write(&link, valid.as_bytes());
    assert!(std::fs::remove_file(&bad).is_ok());
    assert!(std::os::unix::fs::symlink(&link, &bad).is_ok());
    untouched(rig, pane, &format!("ae could not read {STRANGER}"), || {
        pick(rig, STRANGER)
    });
    assert!(std::fs::remove_file(&bad).is_ok());
    assert!(std::fs::create_dir(&bad).is_ok());
    untouched(rig, pane, &format!("ae could not read {STRANGER}"), || {
        pick(rig, STRANGER)
    });
}

#[test]
fn an_opencode_agent_has_no_claude_conversation_to_replace() {
    let rig = Rig::new("picktool");
    let pane = rig.seat("worker.0", "peer", "opencode");
    stamp_session(&rig);
    let pid = rig.tool_pid(&pane, "opencode");
    assert!(pid.is_some());
    let before = (rig.meta(), rig.launched(), rig.received());
    let result = outside(
        &rig,
        &[
            "reseat",
            &rig.session,
            "peer",
            "--conversation",
            WANTED,
            "--stop-unknown",
        ],
    );
    assert_eq!(result.0, Some(1), "{result:?}");
    assert!(
        result.2.contains("records no conversation of Claude")
            && result.2.contains("Nothing was stopped"),
        "{result:?}"
    );
    assert_eq!(pid, rig.tool_pid(&pane, "opencode"));
    assert_eq!(before, (rig.meta(), rig.launched(), rig.received()));
}

fn broken_choice_caller(tag: &str, stamp: &str) {
    let rig = Rig::new(tag);
    let (pane, receipt) = at_question(&rig);
    siblings(&rig);
    let worker = rig.seat("worker.0", "peer", "opencode");
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &worker, "@ae_agent", stamp])
            .0
    );
    assert_eq!(rig.pane_fact(&worker, "#{@ae_slot}"), "worker.0");
    assert_eq!(rig.pane_fact(&worker, "#{@ae_agent}"), stamp);
    untouched(
        &rig,
        &pane,
        if stamp.is_empty() {
            "Error: this pane carries the ae slot worker.0 but no agent name, so ae cannot tell who asks. Run it from a shell outside ae. Nothing was changed."
        } else {
            "only the lead, the colead or a shell outside ae"
        },
        || {
            rig.run_top(
                &worker,
                &[
                    "reseat",
                    &rig.session,
                    "scout",
                    "--conversation",
                    WANTED,
                    "--stop-unknown",
                ],
            )
        },
    );
    assert_consent_receipt_empty(&receipt);
}

#[test]
fn a_worker_slot_without_a_name_is_no_shell_outside_ae() {
    broken_choice_caller("nosign", "");
}

#[test]
fn the_name_of_the_lead_on_a_worker_slot_gives_no_choice() {
    broken_choice_caller("badpair", "lead");
}

#[test]
fn a_login_that_cannot_be_checked_cannot_make_another_answer_unique() {
    run_blind_login("loopstore", true);
}

#[test]
fn a_login_with_an_unreadable_project_tree_still_counts() {
    run_blind_login("blindstore", false);
}

fn run_blind_login(tag: &str, unnamed: bool) {
    let rig = Rig::new(tag);
    let (pane, receipt) = at_question(&rig);
    siblings(&rig);
    let blind = account(&rig, "blind");
    if unnamed {
        assert!(std::os::unix::fs::symlink(&blind, &blind).is_ok());
    } else {
        write(&blind.join("projects"), b"not a directory");
    }
    let config = rig.scratch.join("config");
    let body = std::fs::read_to_string(&config).unwrap_or_default();
    let body = format!(
        "{body}\nblind = {} config_home={}\n",
        rig.scratch.join("tools/claude").display(),
        blind.display()
    );
    write(&config, body.as_bytes());
    successor(&rig, "a", false);
    let word = format!("{WANTED}@{COPY_SOURCE}");
    untouched(&rig, &pane, "cannot look into login blind", || {
        let result = pick(&rig, WANTED);
        for name in [COPY_SOURCE, "blind"] {
            assert!(
                result
                    .2
                    .contains(&format!("--conversation {WANTED}@{name}")),
                "{result:?}"
            );
        }
        result
    });
    assert_consent_receipt_empty(&receipt);
    let result = local_pick(&rig, &word);
    assert_eq!(result.0, Some(0), "{result:?}");
    chosen(&rig, ID, "a", &result);
}

fn local_pick(rig: &Rig, word: &str) -> (Option<i32>, String, String) {
    outside(
        rig,
        &[
            "reseat",
            &rig.session,
            "scout",
            "--conversation",
            word,
            "--using",
            "fake-claude-a",
            "--stop-unknown",
        ],
    )
}

#[test]
fn the_project_of_the_chosen_file_must_not_be_a_link_before_the_stop() {
    let rig = Rig::new("linkearly");
    let (pane, receipt) = at_question(&rig);
    siblings(&rig);
    let source = transcript(&rig, "a", WANTED);
    let project = source.parent().unwrap_or_else(|| panic!("project"));
    let aside = rig.scratch.join("aside");
    assert!(std::fs::rename(project, &aside).is_ok());
    assert!(std::os::unix::fs::symlink(&aside, project).is_ok());
    assert!(source.is_file());
    successor(&rig, "a", false);
    untouched(&rig, &pane, "is a symbolic link", || {
        local_pick(&rig, WANTED)
    });
    assert_consent_receipt_empty(&receipt);
}

#[test]
fn a_link_to_the_very_same_project_after_the_stop_invalidates_the_choice() {
    use std::os::unix::fs::MetadataExt as _;
    let rig = Rig::new("linklate");
    let pane = replacing_on_exit(&rig);
    siblings(&rig);
    let source = transcript(&rig, "a", WANTED);
    let project = source.parent().unwrap_or_else(|| panic!("project"));
    let inode = || std::fs::metadata(&source).map(|m| m.ino()).ok();
    let before = inode();
    assert!(before.is_some());
    write(
        &rig.scratch.join("swap-path"),
        project.as_os_str().as_encoded_bytes(),
    );
    write(&rig.scratch.join("link-on-exit"), b"yes");
    successor(&rig, "a", false);
    let word = format!("{WANTED}@{COPY_SOURCE}");
    let result = local_pick(&rig, &word);
    assert_eq!(
        std::fs::read_link(project).ok(),
        Some(rig.scratch.join("aside")),
        "{result:?}"
    );
    assert_eq!(inode(), before);
    assert_eq!(result.0, Some(1), "{result:?}");
    assert!(
        result
            .2
            .contains("'scout' was stopped and does not run. Nothing else was started. Run again:")
            && result.2.contains(&format!("--conversation {word}")),
        "{result:?}"
    );
    assert!(rig.tool_pid(&pane, "claude").is_none());
    assert!(rig.launched().is_empty(), "{}", rig.launched());
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    assert!(
        !rig.events()
            .contains(&format!("conversation {WANTED}, chosen"))
    );
}

#[test]
fn no_spelling_of_the_second_choice_can_replace_the_first() {
    let rig = Rig::new("twopicks");
    let (pane, receipt) = at_question(&rig);
    siblings(&rig);
    let before = (rig.meta(), rig.launched(), rig.tool_pid(&pane, "claude"));
    assert!(before.2.is_some());
    let joined = format!("--conversation={WANTED}");
    for id in [SIBLING, WANTED] {
        let earlier = format!("--conversation={id}");
        for first in [vec!["--conversation", id], vec![earlier.as_str()]] {
            for second in [vec!["--conversation", WANTED], vec![joined.as_str()]] {
                let mut args = vec!["reseat", rig.session.as_str(), "scout", "--stop-unknown"];
                args.extend_from_slice(&first);
                args.extend_from_slice(&second);
                let result = outside(&rig, &args);
                assert_eq!(result.0, Some(2), "{args:?}: {result:?}");
                assert!(result.2.contains("--conversation"), "{args:?}: {result:?}");
                assert_eq!(
                    before,
                    (rig.meta(), rig.launched(), rig.tool_pid(&pane, "claude"))
                );
                assert_consent_receipt_empty(&receipt);
            }
        }
    }
}

fn pick_with_private_home(rig: &Rig) -> (Option<i32>, String, String) {
    let out = super::cli::ae()
        .env("HOME", canonical_scratch(rig))
        .env("AE_HOME", &rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .env_remove("CLAUDE_CONFIG_DIR")
        .args([
            "reseat",
            &rig.session,
            "scout",
            "--conversation",
            WANTED,
            "--stop-unknown",
        ])
        .output()
        .unwrap_or_else(|why| panic!("pick from the private home: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn default_copy(rig: &Rig) -> PathBuf {
    let store = canonical_scratch(rig).join(".claude");
    let file = store
        .join("projects")
        .join(ae::carry::project_key(&work_dir(rig)))
        .join(format!("{WANTED}.jsonl"));
    write(&file, copy_rows(WANTED, 21).as_bytes());
    store
}

#[test]
fn the_default_login_alone_can_supply_the_named_conversation() {
    let rig = Rig::new("pickhome");
    let (_pane, _receipt) = at_question(&rig);
    default_copy(&rig);
    resume_default(&rig);
}

#[test]
fn a_default_login_also_named_by_a_client_counts_once() {
    let rig = Rig::new("pickalias");
    let (_pane, _receipt) = at_question(&rig);
    default_copy(&rig);
    let config = rig.scratch.join("config");
    let body = std::fs::read_to_string(&config).expect("fixture config");
    let body = format!(
        "{body}\nlocal-store = {}\n",
        rig.scratch.join("tools/claude").display()
    );
    write(&config, body.as_bytes());
    resume_default(&rig);
}

fn resume_default(rig: &Rig) {
    successor(rig, "b", false);
    let result = pick_with_private_home(rig);
    assert_eq!(result.0, Some(0), "{result:?}");
    chosen(rig, ID, "b", &result);
    assert_eq!(
        std::fs::read_to_string(transcript(rig, "b", WANTED))
            .unwrap_or_else(|why| panic!("the carried file: {why}")),
        copy_rows(WANTED, 21)
    );
    assert_consent_receipt_empty(&rig.scratch.join("choice-received"));
}

#[test]
fn a_client_and_the_default_login_each_get_a_command_before_any_stop() {
    let rig = Rig::new("pickboth");
    let (pane, receipt) = at_question(&rig);
    let store = default_copy(&rig);
    write(
        &transcript(&rig, "a", WANTED),
        copy_rows(WANTED, 22).as_bytes(),
    );
    successor(&rig, "b", false);
    untouched(&rig, &pane, &format!("{WANTED} lies in 2 logins"), || {
        let result = pick_with_private_home(&rig);
        for word in [
            format!("{WANTED}@{COPY_SOURCE}"),
            format!("'{WANTED}@{}'", store.display()),
        ] {
            let command = format!("ae reseat {} scout --conversation {word}", rig.session);
            assert!(
                result.2.lines().any(|line| line.trim_start() == command),
                "{result:?}"
            );
        }
        result
    });
    assert_consent_receipt_empty(&receipt);
}

#[test]
fn the_only_login_may_itself_be_unreadable() {
    let rig = Rig::new("pickblind");
    let (pane, receipt) = at_question(&rig);
    let blind = account(&rig, "blind");
    write(&blind.join("projects"), b"not a directory");
    let config = rig.scratch.join("config");
    let body = std::fs::read_to_string(&config).expect("fixture config");
    let body = format!(
        "{body}\nblind = {} config_home={}\n",
        rig.scratch.join("tools/claude").display(),
        blind.display()
    );
    write(&config, body.as_bytes());
    untouched(&rig, &pane, "cannot look into login blind", || {
        let result = pick(&rig, WANTED);
        let line = format!(
            "ae reseat {} scout --conversation {WANTED}@blind",
            rig.session
        );
        assert!(
            result.2.lines().any(|row| row.trim_start() == line),
            "{result:?}"
        );
        result
    });
    assert_consent_receipt_empty(&receipt);
}

#[test]
fn a_claude_seat_with_a_pending_id_has_no_conversation_to_replace() {
    let rig = Rig::new("pickpending");
    let (pane, receipt) = at_question(&rig);
    siblings(&rig);
    let meta = rig.dir.join("meta");
    let key = "harness_session.spawned.0";
    let text = rig
        .meta()
        .replace(&format!("{key}={ID}"), &format!("{key}=pending"));
    write(&meta, text.as_bytes());
    assert_eq!(rig.meta_row(key), "pending");
    untouched(&rig, &pane, "records no conversation of Claude", || {
        local_pick(&rig, WANTED)
    });
    assert_consent_receipt_empty(&receipt);
}

#[test]
fn a_codex_uuid_does_not_become_a_claude_conversation_on_a_profile_change() {
    let rig = Rig::new("pickcodex");
    let pane = rig.seat("spawned.0", "scout", "codex");
    stamp_session(&rig);
    siblings(&rig);
    let key = "harness_session.spawned.0";
    let mut body = String::new();
    for row in rig
        .meta()
        .lines()
        .filter(|row| !row.starts_with("harness_session.spawned.0="))
    {
        let _ = writeln!(body, "{row}");
    }
    let _ = writeln!(body, "{key}={ID}");
    write(&rig.dir.join("meta"), body.as_bytes());
    assert_eq!(rig.meta_row(key), ID);
    let pid = rig.tool_pid(&pane, "codex");
    assert!(pid.is_some());
    let before = (rig.meta(), rig.launched(), rig.received());
    let result = local_pick(&rig, WANTED);
    assert_eq!(result.0, Some(1), "{result:?}");
    assert!(
        result.2.contains("records no conversation of Claude")
            && result.2.contains("Nothing was stopped"),
        "{result:?}"
    );
    assert_eq!(rig.tool_pid(&pane, "codex"), pid);
    assert_eq!(before, (rig.meta(), rig.launched(), rig.received()));
}

#[test]
fn an_unreadable_sidecar_is_no_proof_of_a_different_target() {
    use std::os::unix::fs::PermissionsExt as _;

    let rig = Rig::new("pickclosed");
    let (pane, receipt) = at_question(&rig);
    siblings(&rig);
    let closed = account(&rig, "a").join("tasks").join(WANTED);
    write(&closed.join("task"), b"fixture");
    let saved = std::fs::metadata(&closed).expect("tasks").permissions();
    assert!(std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).is_ok());
    untouched(&rig, &pane, &format!("ae could not read {WANTED}"), || {
        let result = pick(&rig, WANTED);
        assert!(std::fs::set_permissions(&closed, saved).is_ok());
        assert!(!result.2.contains("holds another file"), "{result:?}");
        result
    });
    assert_consent_receipt_empty(&receipt);
}

// The family list is a reading. Its oracle is the printed sheet, never a choice.
const LIST_LAST: &str = "The times are information. ae chooses none.\n";
const LIST_MOVE: &str = "A command keeps the recorded profile. Add --using <profile[@client]> to start in another login.\n";
const LIST_STOP: &str = "The session is stopped: resume it first, then list again.\n";

fn list_setup(tag: &str, live: bool) -> (Rig, String) {
    let rig = Rig::new(tag);
    let pane = if live {
        running_seat(&rig)
    } else {
        dead_seat(&rig)
    };
    consent_clients(&rig, "", false);
    assert!(std::fs::create_dir_all(canonical_scratch(&rig).join(".claude")).is_ok());
    write(&transcript(&rig, "a", ID), copy_rows(ID, 1).as_bytes());
    (rig, pane)
}

fn list_run(rig: &Rig, args: &[&str], pane: Option<&str>) -> (Option<i32>, String, String) {
    let mut cmd = super::cli::ae();
    if let Some(at) = pane {
        cmd.env("TMUX", format!("{},0,0", rig.sock.display()))
            .env("TMUX_PANE", at);
    } else {
        cmd.env_remove("TMUX").env_remove("TMUX_PANE");
    }
    let out = cmd
        .env("HOME", canonical_scratch(rig))
        .env("AE_HOME", &rig.scratch)
        .env_remove("AE_SENDER_OVERRIDE")
        .env_remove("CLAUDE_CONFIG_DIR")
        .args(args)
        .output()
        .unwrap_or_else(|why| panic!("list {args:?}: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn list_sheet(rig: &Rig) -> String {
    let result = list_run(
        rig,
        &["reseat", &rig.session, "scout", "--conversation", "list"],
        None,
    );
    assert_eq!(result.0, Some(0), "{result:?}");
    assert!(result.2.is_empty(), "{result:?}");
    result.1
}

fn list_head(rig: &Rig) -> String {
    format!(
        "{}:scout records {ID} (login {COPY_SOURCE}). Its family, by last own turn, oldest first, UTC:\n",
        rig.session
    )
}

fn list_recorded() -> String {
    format!(
        "  {ID}  login {COPY_SOURCE}, own turns 2026-12-01T10:00Z to 2026-12-01T11:00Z, recorded\n"
    )
}

fn list_entry(rig: &Rig, id: &str, login: &str, facts: &str) -> String {
    format!(
        "  {id}  login {login}, {facts}\n      ae reseat {} scout --conversation {id}@{login}\n",
        rig.session
    )
}

fn inherited_rows(id: &str) -> String {
    let rows = copy_rows(id, 21);
    let end = rows
        .find(r#"{"type":"assistant""#)
        .unwrap_or_else(|| panic!("fixture assistant"));
    let system = format!(
        r#"{{"type":"system","subtype":"local_command","sessionId":"{id}","timestamp":"2026-12-24T11:00:00.000Z"}}"#
    );
    format!("{}{system}\n{system}\n", &rows[..end])
}

#[test]
fn conversation_list_never_names_a_file_beyond_either_linked_directory() {
    for (tag, outer) in [("lroot", true), ("lproj", false)] {
        let (rig, _pane) = list_setup(tag, false);
        let child = transcript(&rig, "b", WANTED);
        write(&child, inherited_rows(WANTED).as_bytes());
        write(&transcript(&rig, "b", STRANGER), b"bad\n");
        let mut dir = account(&rig, "b").join("projects");
        if !outer {
            dir.push(ae::carry::project_key(&work_dir(&rig)));
        }
        let aside = rig.scratch.join("outside");
        assert!(std::fs::rename(&dir, &aside).is_ok());
        assert!(std::os::unix::fs::symlink(&aside, &dir).is_ok());
        assert!(child.is_file());
        let expected = format!(
            "{}{}  incomplete: login {COPY_TARGET} cannot be listed\n{LIST_LAST}",
            list_head(&rig),
            list_recorded()
        );
        assert_eq!(list_sheet(&rig), expected, "{tag}");
    }
}

#[test]
fn conversation_list_reads_both_siblings_and_their_direct_children_without_a_move() {
    let (rig, pane) = list_setup("lfam", true);
    let session = rig.session.as_str();
    let pid = rig.tool_pid(&pane, "claude");
    assert!(pid.is_some());
    let before = (rig.meta(), rig.events(), rig.launched(), rig.received());
    let source = transcript(&rig, "a", ID);
    let inherited = inherited_rows(WANTED);
    write(&transcript(&rig, "b", WANTED), inherited.as_bytes());
    write(
        &transcript(&rig, "b", SIBLING),
        copy_rows(SIBLING, 22).as_bytes(),
    );
    let grandchild = copy_rows(STRANGER, 23).replace(ID, WANTED);
    write(&transcript(&rig, "a", STRANGER), grandchild.as_bytes());
    // Touch the old file last. Its mtime cannot turn the two siblings into a chain.
    let original = copy_rows(ID, 1);
    write(&source, original.as_bytes());
    let lock = rig
        .scratch
        .join("sessions")
        .join(format!(".lifecycle.{session}.lock"));
    let _held = ae::store::lock(&lock, std::time::Duration::ZERO)
        .unwrap_or_else(|why| panic!("lifecycle free: {why}"));
    let _choice = ae::store::lock(
        &rig.scratch.join("sessions/.conversation-choice.lock"),
        std::time::Duration::ZERO,
    )
    .unwrap_or_else(|why| panic!("choice free: {why}"));
    let expected = format!(
        "{}  {WANTED}  login {COPY_TARGET}, copy of {ID}, no own turn seen\n\
        \x20     ae reseat {session} scout --conversation {WANTED}@{COPY_TARGET}\n\
        {}  {SIBLING}  login {COPY_TARGET}, copy of {ID}, own turns 2026-12-22T10:00Z to 2026-12-22T11:00Z\n\
        \x20     ae reseat {session} scout --conversation {SIBLING}@{COPY_TARGET}\n\
        \x20 {STRANGER}  login {COPY_SOURCE}, copy of {WANTED}, own turns 2026-12-23T10:00Z to 2026-12-23T11:00Z\n\
        \x20     ae reseat {session} scout --conversation {STRANGER}@{COPY_SOURCE}\n\
        {LIST_MOVE}{LIST_LAST}",
        list_head(&rig),
        list_recorded()
    );
    assert_eq!(list_sheet(&rig), expected);
    assert_eq!(rig.tool_pid(&pane, "claude"), pid);
    assert_eq!(
        before,
        (rig.meta(), rig.events(), rig.launched(), rig.received())
    );
    assert_eq!(
        std::fs::read(source).unwrap_or_else(|why| panic!("original: {why}")),
        original.as_bytes()
    );
}

#[test]
fn conversation_list_walks_up_then_down_and_keeps_each_login_of_the_same_id() {
    let (rig, _pane) = list_setup("lup", false);
    let login = canonical_scratch(&rig).join(".claude");
    let other = login
        .join("projects")
        .join(ae::carry::project_key(&work_dir(&rig)))
        .join(format!("{ID}.jsonl"));
    // Both stores of the recorded id name the same parent.
    let child = copy_rows(WANTED, 21)
        .replace(ID, STRANGER)
        .replace(WANTED, ID);
    for path in [other, transcript(&rig, "a", ID)] {
        write(&path, child.as_bytes());
    }
    write(
        &transcript(&rig, "b", STRANGER),
        copy_rows(ID, 1).replace(ID, STRANGER).as_bytes(),
    );
    write(
        &transcript(&rig, "b", SIBLING),
        copy_rows(SIBLING, 22).replace(ID, STRANGER).as_bytes(),
    );
    let store = login.display();
    let expected = format!(
        "{}{}  {ID}  login {store}, copy of {STRANGER}, own turns 2026-12-21T10:00Z to 2026-12-21T11:00Z\n      ae reseat {} scout --conversation '{ID}@{store}'\n  {ID}  login {COPY_SOURCE}, copy of {STRANGER}, own turns 2026-12-21T10:00Z to 2026-12-21T11:00Z, recorded\n{}{LIST_MOVE}{LIST_LAST}",
        list_head(&rig),
        list_entry(
            &rig,
            STRANGER,
            COPY_TARGET,
            "own turns 2026-12-01T10:00Z to 2026-12-01T11:00Z"
        ),
        rig.session,
        list_entry(
            &rig,
            SIBLING,
            COPY_TARGET,
            &format!("copy of {STRANGER}, own turns 2026-12-22T10:00Z to 2026-12-22T11:00Z")
        )
    );
    assert_eq!(list_sheet(&rig), expected);
}

#[test]
fn conversation_list_reads_the_edges_only_and_orders_before_rounding() {
    let (rig, _pane) = list_setup("ledge", false);
    let mut rows = inherited_rows(WANTED);
    let _ = writeln!(
        rows,
        r#"{{"type":"user","sessionId":"{WANTED}","timestamp":"bad"}}"#
    );
    let _ = writeln!(
        rows,
        r#"{{"type":"user","sessionId":"{WANTED}","timestamp":"2026-12-19T10:12:07.000Z"}}"#
    );
    let _ = writeln!(
        rows,
        r#"{{"type":"assistant","sessionId":"{WANTED}","timestamp":"2026-12-19T11:00:04.900Z"}}"#
    );
    let _ = write!(
        rows,
        r#"{{"type":"user","sessionId":"{WANTED}","timestamp":"2026-12-25T10:12:07.000Z"}}"#
    );
    write(&transcript(&rig, "b", WANTED), rows.as_bytes());
    let mut sooner = inherited_rows(SIBLING);
    let _ = writeln!(
        sooner,
        r#"{{"type":"assistant","sessionId":"{SIBLING}","timestamp":"2026-12-19T11:00:04.100Z"}}"#
    );
    write(&transcript(&rig, "a", SIBLING), sooner.as_bytes());
    let mut hidden = String::new();
    let _ = writeln!(
        hidden,
        r#"{{"type":"assistant","sessionId":"{STRANGER}","timestamp":"2026-12-24T11:21:02.000Z"}}"#
    );
    let padded = format!(
        "{}\n{}\n{}\n{}\n{}",
        inherited_rows(STRANGER),
        " ".repeat(8 * 1024 * 1024),
        hidden,
        " ".repeat(8 * 1024 * 1024),
        inherited_rows(STRANGER)
    );
    write(&transcript(&rig, "a", STRANGER), padded.as_bytes());
    let copy = format!("copy of {ID}, ");
    let expected = format!(
        "{}{}{}{}{}{LIST_MOVE}{LIST_LAST}",
        list_head(&rig),
        list_entry(
            &rig,
            STRANGER,
            COPY_SOURCE,
            &format!("{copy}no own turn seen")
        ),
        list_recorded(),
        list_entry(
            &rig,
            SIBLING,
            COPY_SOURCE,
            &format!("{copy}own turns 2026-12-19T11:00Z to 2026-12-19T11:00Z")
        ),
        list_entry(
            &rig,
            WANTED,
            COPY_TARGET,
            &format!("{copy}own turns 2026-12-19T10:12Z to 2026-12-19T11:00Z")
        )
    );
    assert_eq!(list_sheet(&rig), expected);
}

#[test]
fn conversation_list_keeps_the_missing_record_and_refuses_to_guess_its_store() {
    let (rig, _pane) = list_setup("labs", false);
    assert!(std::fs::remove_file(transcript(&rig, "a", ID)).is_ok());
    let bare = format!(
        "{}  {ID}  login {COPY_SOURCE}, recorded, no file found\n",
        list_head(&rig)
    );
    assert_eq!(list_sheet(&rig), format!("{bare}{LIST_LAST}"));
    write(
        &transcript(&rig, "b", WANTED),
        inherited_rows(WANTED).as_bytes(),
    );
    let child = list_entry(
        &rig,
        WANTED,
        COPY_TARGET,
        &format!("copy of {ID}, no own turn seen"),
    );
    assert_eq!(
        list_sheet(&rig),
        format!("{bare}{child}{LIST_MOVE}{LIST_LAST}")
    );
    let cfg = rig.scratch.join("config");
    let body = std::fs::read_to_string(&cfg).unwrap_or_default();
    let mut kept = String::new();
    for row in body.lines() {
        if !row.starts_with(&format!("{COPY_SOURCE} = ")) {
            let _ = writeln!(kept, "{row}");
        }
    }
    write(&cfg, kept.as_bytes());
    write(&transcript(&rig, "a", ID), copy_rows(ID, 1).as_bytes());
    let head = list_head(&rig).replace(
        &format!("login {COPY_SOURCE}"),
        "a login that no global client names, not searched",
    );
    assert_eq!(
        list_sheet(&rig),
        format!("{head}{child}{LIST_MOVE}{LIST_LAST}")
    );
    assert!(std::fs::remove_file(transcript(&rig, "b", WANTED)).is_ok());
    assert_eq!(list_sheet(&rig), format!("{head}{LIST_LAST}"));
}

#[test]
fn conversation_list_shows_unread_ids_in_order_but_never_a_foreign_name() {
    let (rig, _pane) = list_setup("lbad", false);
    let cfg = rig.scratch.join("config");
    let body = std::fs::read_to_string(&cfg).unwrap_or_default();
    let extra = account(&rig, "unseen");
    let blind = account(&rig, "blind");
    assert!(std::os::unix::fs::symlink(&extra, &extra).is_ok());
    write(&blind.join("projects"), b"file");
    let tool = rig.scratch.join("tools/claude");
    let tool = tool.display();
    let body = format!(
        "{body}\nz-unknown = {tool} config_home={}\na-blind = {tool} config_home={}\nz-alias = {tool} config_home={}\n",
        extra.display(),
        blind.display(),
        account(&rig, "a").display()
    );
    write(&cfg, body.as_bytes());
    let folder = transcript(&rig, "a", ID);
    let project = folder.parent().unwrap_or_else(|| panic!("project"));
    write(&project.join("private\u{1b}name.jsonl"), b"bad");
    write(&project.join(format!("{WANTED}.txt")), b"other");
    write(
        &account(&rig, "a")
            .join("projects/another")
            .join(format!("{WANTED}.jsonl")),
        copy_rows(WANTED, 21).as_bytes(),
    );
    assert!(std::os::unix::fs::symlink(&folder, transcript(&rig, "a", WANTED)).is_ok());
    write(
        &transcript(&rig, "a", SIBLING),
        copy_rows(STRANGER, 21).as_bytes(),
    );
    write(&transcript(&rig, "b", SIBLING), b"bad\n");
    write(
        &transcript(&rig, "a", STRANGER),
        b"{\"type\":\"session-owner\"}\n",
    );
    let expected = format!(
        "{}{}  not read: {STRANGER} in login {COPY_SOURCE}\n  not read: {SIBLING} in login {COPY_SOURCE}\n  not read: {SIBLING} in login {COPY_TARGET}\n  incomplete: login z-unknown has no store that ae can name\n  incomplete: login a-blind cannot be listed\n{LIST_LAST}",
        list_head(&rig),
        list_recorded()
    );
    assert_eq!(list_sheet(&rig), expected);
}

#[test]
fn conversation_list_names_twenty_unread_files_and_counts_the_rest() {
    let (rig, _pane) = list_setup("lcap", false);
    let mut expected = list_head(&rig) + &list_recorded();
    for n in (1..=23).rev() {
        let id = format!("88888888-8888-4888-8888-{n:012}");
        write(&transcript(&rig, "a", &id), b"{\n");
    }
    for n in 1..=20 {
        let _ = writeln!(
            expected,
            "  not read: 88888888-8888-4888-8888-{n:012} in login {COPY_SOURCE}"
        );
    }
    assert_eq!(
        list_sheet(&rig),
        expected + "  not read: 3 more files\n" + LIST_LAST
    );
}

#[test]
fn conversation_list_conflicting_origins_do_not_turn_a_stranger_into_family() {
    let (rig, _pane) = list_setup("ldiff", false);
    write(
        &transcript(&rig, "a", WANTED),
        copy_rows(WANTED, 21).as_bytes(),
    );
    write(
        &transcript(&rig, "b", WANTED),
        copy_rows(WANTED, 22).replace(ID, STRANGER).as_bytes(),
    );
    write(
        &transcript(&rig, "b", STRANGER),
        copy_rows(ID, 1).replace(ID, STRANGER).as_bytes(),
    );
    assert_eq!(
        list_sheet(&rig),
        format!(
            "{}{}  not read: {WANTED} in login {COPY_SOURCE}\n  not read: {WANTED} in login {COPY_TARGET}\n{LIST_LAST}",
            list_head(&rig),
            list_recorded()
        )
    );
}

#[test]
fn conversation_list_is_available_to_a_peer_but_not_to_a_half_or_foreign_stamp() {
    let (rig, _pane) = list_setup("lwho", false);
    let peer = rig.new_pane("worker.0", "peer");
    let args = ["reseat", &rig.session, "scout", "--conversation=list"];
    let result = list_run(&rig, &args, Some(&peer));
    assert_eq!(
        result,
        (
            Some(0),
            format!("{}{}{LIST_LAST}", list_head(&rig), list_recorded()),
            String::new()
        )
    );
    for (option, value, reason) in [
        ("@ae_agent", "", "no agent name"),
        ("@ae_agent", "peer", ""),
        ("@ae_slot", "", "no ae slot"),
    ] {
        assert!(
            rig.tmux(&["set-option", "-p", "-t", &peer, option, value])
                .0
        );
        if !reason.is_empty() {
            let (code, out, err) = list_run(&rig, &args, Some(&peer));
            assert_eq!(code, Some(1), "{out} {err}");
            assert!(
                out.is_empty() && err.contains(reason) && !err.contains(ID),
                "{out} {err}"
            );
        }
    }
    let (ok, foreign) = rig.tmux(&[
        "new-session",
        "-d",
        "-s",
        "rlforeign",
        "-P",
        "-F",
        "#{pane_id}",
        "exec /bin/sh",
    ]);
    assert!(ok, "{foreign}");
    let foreign = foreign.trim();
    for (key, value) in [
        ("@ae_agent", "other"),
        ("@ae_slot", "worker.1"),
        ("@ae_session", "rlforeign"),
    ] {
        assert!(rig.tmux(&["set-option", "-p", "-t", foreign, key, value]).0);
    }
    let (code, out, err) = list_run(&rig, &args, Some(foreign));
    assert_eq!(code, Some(1), "{out} {err}");
    assert!(
        out.is_empty() && err.contains("session only") && !err.contains(ID),
        "{out} {err}"
    );
}

#[test]
fn conversation_list_survives_a_stop_and_prints_no_resume_in_place_of_the_list() {
    let (rig, _pane) = list_setup("lstop", false);
    let config = rig.scratch.join("config");
    let cfg = std::fs::read_to_string(&config).unwrap_or_else(|why| panic!("config: {why}"));
    write(
        &config,
        cfg.replace(
            "[workspace]\n",
            "[roster]\nlead = fake-opencode\n[workspace]\nwatchdog = false\nchat = off\n",
        )
        .as_bytes(),
    );
    finish_copy(&rig, &["stop", &rig.session]);
    let before = (rig.meta(), rig.events(), rig.launched());
    assert_eq!(
        list_sheet(&rig),
        format!(
            "{}{}{LIST_STOP}{LIST_LAST}",
            list_head(&rig),
            list_recorded()
        )
    );
    assert!(!rig.tmux(&["has-session", "-t", &rig.session]).0);
    assert_eq!(before, (rig.meta(), rig.events(), rig.launched()));
}

#[test]
fn conversation_list_rejects_move_flags_in_either_order() {
    list_flags(&[
        &["--using", "fake-claude-b"],
        &["--using=fake-claude-b"],
        &["--stop-unknown"],
        &["--fast"],
        &["--no-fast"],
        &["--conversation", ID],
        &["--conversation=list"],
    ]);
}

#[test]
fn conversation_list_leaves_cancel_on_its_own_route() {
    list_flags(&[&["--cancel"]]);
}

fn list_flags(cases: &[&[&str]]) {
    let (rig, _pane) = list_setup("lflags", false);
    for &extras in cases {
        let why = match extras[0] {
            "--cancel" => {
                "Error: --cancel takes no other flag. Usage: ae reseat <session> <agent> --cancel"
            }
            "--conversation" | "--conversation=list" => {
                "Error: --conversation names one conversation, once."
            }
            _ => "Error: --conversation list takes no other flag.",
        };
        for reverse in [false, true] {
            let mut args = vec!["reseat", rig.session.as_str(), "scout"];
            if reverse {
                args.extend_from_slice(extras);
            }
            args.extend(["--conversation", "list"]);
            if !reverse {
                args.extend_from_slice(extras);
            }
            let (status, out, err) = list_run(&rig, &args, None);
            assert_eq!(status, Some(2), "{args:?} {err}");
            assert!(out.is_empty(), "{out}");
            let mut lines = err.lines();
            assert_eq!(lines.next(), Some(why), "{args:?} {err}");
            if extras[0] != "--cancel" {
                assert!(
                    lines
                        .next()
                        .is_some_and(|s| s.starts_with("Usage: ae reseat ")),
                    "{err}"
                );
            }
        }
    }
}

#[test]
fn conversation_list_names_each_missing_input_on_stderr() {
    let (rig, _pane) = list_setup("lerr", false);
    let session = rig.session.as_str();
    let refuses = |name: &str, agent: &str, why: String| {
        let got = list_run(
            &rig,
            &["reseat", name, agent, "--conversation", "list"],
            None,
        );
        assert_eq!(got, (Some(1), String::new(), format!("Error: {why}\n")));
    };
    refuses(
        "absent",
        "scout",
        "no session named 'absent' that ae could read.".to_owned(),
    );
    refuses(
        session,
        "ghost",
        format!("'ghost' is no seat of '{session}'."),
    );
    refuses(
        session,
        "lead",
        "'lead' records no conversation of Claude, so --conversation cannot name one for it."
            .to_owned(),
    );
    let saved = rig.meta();
    write(
        &rig.dir.join("meta"),
        saved
            .replace(
                &format!("harness_session.spawned.0={ID}"),
                "harness_session.spawned.0=pending",
            )
            .as_bytes(),
    );
    refuses(
        session,
        "scout",
        "'scout' records no conversation of Claude, so --conversation cannot name one for it."
            .to_owned(),
    );
    let work = work_dir(&rig);
    let gone = canonical_scratch(&rig).join("gone");
    write(
        &rig.dir.join("meta"),
        saved
            .replace(
                &format!("work_dir={}", work.display()),
                &format!("work_dir={}", gone.display()),
            )
            .as_bytes(),
    );
    refuses(
        session,
        "scout",
        format!(
            "'{session}' records its working copy at {} but it is gone — restore it, or end the session.",
            gone.display()
        ),
    );
}

#[test]
fn conversation_list_stops_at_sixteen_links_and_prints_each_member_of_a_loop_once() {
    let (rig, _pane) = list_setup("llinks", false);
    let mut parent = ID.to_owned();
    let mut expected = String::new();
    for hop in 1..=17 {
        let id = format!("55555555-5555-4555-8555-{hop:012}");
        write(
            &transcript(&rig, "a", &id),
            inherited_rows(&id).replace(ID, &parent).as_bytes(),
        );
        if hop <= 16 {
            expected += &list_entry(
                &rig,
                &id,
                COPY_SOURCE,
                &format!("copy of {parent}, no own turn seen"),
            );
        }
        parent = id;
    }
    assert_eq!(
        list_sheet(&rig),
        list_head(&rig) + &expected + &list_recorded() + LIST_MOVE + LIST_LAST
    );
    let first = "55555555-5555-4555-8555-000000000001";
    let recorded = inherited_rows(WANTED)
        .replace(ID, first)
        .replace(WANTED, ID);
    write(&transcript(&rig, "a", ID), recorded.as_bytes());
    // Hop 17 reaches the common parent (hop 1) in sixteen links.
    expected += &list_entry(
        &rig,
        &parent,
        COPY_SOURCE,
        "copy of 55555555-5555-4555-8555-000000000016, no own turn seen",
    );
    assert_eq!(
        list_sheet(&rig),
        format!(
            "{}  {ID}  login {COPY_SOURCE}, copy of {first}, no own turn seen, recorded\n{expected}{LIST_MOVE}{LIST_LAST}",
            list_head(&rig)
        )
    );
}
