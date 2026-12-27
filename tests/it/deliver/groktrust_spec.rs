//! Frozen acceptance (groktrust, issue #224): while Grok draws its folder trust
//! question, ae types nothing into the pane, refuses every delivery and names the
//! question for a person. Once the question is gone, delivery works as before.
//!
//! Oracle: the `grok-1.0.116-*` frames of `tests/fixtures/dialogseat/` are
//! private-tmux captures of the real tool (README there). In a narrow pane Grok
//! CUTS the question row at the pane edge and does not wrap it, so the row is a
//! prefix of the whole question at 39 columns and below. The live half runs the
//! real `ae` against the fake TUI, whose wire receipt witnesses every byte.
//!
//! The watchdog half is in `dialogseat_live_spec`.

use std::time::Duration;

use ae::deliver;
use ae::tool::Composed;
use ae::watchdog::{DialogKind, human_prompt_class};

use super::enterprompt_spec::{on_paste, run};
use super::{HUMAN_REQUEST, Rig};

macro_rules! frame {
    ($name:literal) => {
        include_str!(concat!("../../fixtures/dialogseat/", $name, ".txt"))
    };
}

const TRUST_80: &str = frame!("grok-1.0.116-trust-80x24");
const TRUST_39: &str = frame!("grok-1.0.116-trust-39x23");
const READY_80: &str = frame!("grok-1.0.116-ready-80x24");
const READY_39: &str = frame!("grok-1.0.116-ready-39x23");
const QUOTED_80: &str = frame!("grok-1.0.116-quoted-80x24");
const QUOTED_200: &str = frame!("grok-1.0.116-quoted-200x50");
const GROK_LOGIN: &str = frame!("grok-1.0.92-login-120x40");

/// Every measured size of the question.
const TRUST: [(&str, &str); 5] = [
    ("80x24", TRUST_80),
    ("200x50", frame!("grok-1.0.116-trust-200x50")),
    ("39x23", TRUST_39),
    ("30x20", frame!("grok-1.0.116-trust-30x20")),
    ("26x23", frame!("grok-1.0.116-trust-26x23")),
];

/// The part of the question row that every measured size draws.
const QUESTION: &str = "Do you trust the contents";
const YES: &str = "Yes, proceed";
const NO: &str = "No, quit";
const BODY: &str = "groktrust canary";
const AT_ONCE: (&str, &str) = ("AE_SEND_DEFER_SEC", "0");
const PASTE_CLOSE: &[u8] = b"\x1b[201~";

/// `frame` is named as the folder trust question, and nothing may answer it.
fn named(case: &str, frame: &str) {
    let prompt = human_prompt_class(frame, "grok")
        .unwrap_or_else(|| panic!("{case}: the folder trust question is named"));
    assert_eq!(prompt.kind, DialogKind::FolderTrust, "{case}");
    assert!(prompt.question.contains(QUESTION), "{case}: {prompt:?}");
    assert!(!prompt.keys.trim().is_empty(), "{case}: {prompt:?}");
    assert_eq!(prompt.trust, None, "{case}: ae never answers it");
    assert!(!prompt.dismiss, "{case}: ae never dismisses it");
}

fn no_question(case: &str, frame: &str) {
    assert_eq!(human_prompt_class(frame, "grok"), None, "{case}");
}

/// `frame` without its one row that holds `text`.
fn without(frame: &str, text: &str) -> String {
    let (cut, kept): (Vec<_>, Vec<_>) = frame.lines().partition(|row| row.contains(text));
    assert_eq!(cut.len(), 1, "setup: one row holds {text:?}");
    kept.join("\n")
}

/// The question frame as an answer above the input box of `ready`.
fn above_the_box(question: &str, ready: &str) -> String {
    let tail: Vec<_> = ready
        .lines()
        .skip_while(|row| !row.trim_start().starts_with('╭'))
        .collect();
    assert!(tail.len() >= 3, "setup: a drawn input box: {ready}");
    format!("{}\n\n{}", question.trim_end(), tail.join("\n"))
}

#[test]
fn groktrust_the_question_is_named_at_every_measured_size() {
    for (size, frame) in TRUST {
        named(size, frame);
    }
}

#[test]
fn groktrust_the_name_depends_on_no_version_and_no_folder() {
    let next = TRUST_80.replacen("1.0.116", "2.7.3", 1);
    assert_ne!(next, TRUST_80, "setup: the version row");
    named("another version", &next);
    named("no version row", &without(TRUST_80, "1.0.116"));
    let folder = TRUST_80.replacen("/private/tmp/aeprob/asked", "/srv/work", 1);
    assert_ne!(folder, TRUST_80, "setup: the folder row");
    named("another folder", &folder);
}

#[test]
fn groktrust_the_question_is_read_only_as_grok() {
    for (size, frame) in TRUST {
        for bin in [
            "claude", "codex", "gemini", "agy", "muse", "opencode", "unknown",
        ] {
            assert_eq!(human_prompt_class(frame, bin), None, "{size} read as {bin}");
        }
    }
}

#[test]
fn groktrust_quoted_answered_and_incomplete_frames_are_no_question() {
    for (case, frame) in [
        ("quoted whole at 200x50", QUOTED_200),
        ("quoted at 80x24", QUOTED_80),
        ("after the answer at 80x24", READY_80),
        ("after the answer at 39x23", READY_39),
        (
            "after the answer at 200x50",
            frame!("grok-1.0.116-ready-200x50"),
        ),
    ] {
        no_question(case, frame);
    }
    assert!(QUOTED_200.contains(QUESTION), "setup: the quote is whole");
    for (size, frame) in TRUST {
        for ready in [READY_80, READY_39] {
            no_question(size, &above_the_box(frame, ready));
        }
    }
    for part in [QUESTION, YES, NO] {
        no_question(part, &without(TRUST_80, part));
    }
    let rows: Vec<_> = TRUST_80.lines().rev().collect();
    no_question("the choices above the question", &rows.join("\n"));
}

#[test]
fn groktrust_the_other_grok_frames_read_as_before() {
    let login = human_prompt_class(GROK_LOGIN, "grok").map(|prompt| prompt.kind);
    assert_eq!(login, Some(DialogKind::Login), "the sign-in wait");
    for (case, frame) in [
        (
            "boot",
            include_str!("../../fixtures/grok-composer/grok-boot-frame.txt"),
        ),
        (
            "composed",
            include_str!("../../fixtures/grok-composer/grok-composed-frame.txt"),
        ),
        (
            "composed at 80x24",
            include_str!("../../fixtures/grok-composer/grok-composed-frame-80x24.txt"),
        ),
        (
            "draft",
            include_str!("../../fixtures/grok-composer/grok-draft-frame-80x24.txt"),
        ),
        (
            "wrapped draft",
            include_str!("../../fixtures/grok-composer/grok-wrapped-draft-frame-80x24.txt"),
        ),
    ] {
        no_question(case, frame);
    }
}

/// The folder trust of the other tools keeps its name and is no question of
/// Grok.
#[test]
fn groktrust_the_folder_trust_of_the_other_tools_is_unchanged() {
    for (tool, frame) in [
        (
            "claude",
            include_str!("../../fixtures/claude-trust/claude-trust-modal-80x24.txt"),
        ),
        (
            "agy",
            include_str!("../../fixtures/agy-composer/agy-trust-modal-frame.txt"),
        ),
        (
            "codex",
            include_str!("../../fixtures/codex-trust/codex-trust-modal-80x24.txt"),
        ),
        (
            "codex",
            include_str!("../../fixtures/codex-trust/codex-trust-modal-0.180.0-80x24.txt"),
        ),
        ("muse", frame!("muse-1.4.24-trust-120x40")),
    ] {
        let kind = human_prompt_class(frame, tool).map(|prompt| prompt.kind);
        assert_eq!(kind, Some(DialogKind::FolderTrust), "{tool}");
        no_question(tool, frame);
    }
}

/// One delivery through `verb`, refused before any byte and on record.
fn refused(rig: &Rig, case: &str, verb: &str) {
    let before = rig.events();
    let target = if verb == ae::cli::REPLY {
        HUMAN_REQUEST
    } else {
        "tui"
    };
    let (code, stderr) = rig.run(verb, &[target, BODY], &[AT_ONCE]);
    let wire = rig.wire();
    assert!(
        wire.is_empty(),
        "{case}: no byte and no key: {:?}: {stderr}",
        String::from_utf8_lossy(&wire)
    );
    assert_eq!(code, Some(1), "{case}: refused: {stderr}");
    Rig::human_refusal(&stderr, QUESTION);
    assert_eq!(rig.enter_count(), 0, "{case}: nothing was answered");
    rig.abandoned_since(&before);
}

#[test]
fn groktrust_every_helper_is_refused_without_a_byte() {
    for verb in [
        ae::cli::SEND,
        ae::cli::ASK,
        ae::cli::REVIEW,
        ae::cli::REPLY,
        ae::cli::INTERRUPT,
    ] {
        let rig = Rig::with_frame(&format!("gt-{verb}"), "grok", TRUST_80);
        rig.seed_human_request();
        refused(&rig, verb, verb);
        let request = ae::reply::find(&rig.dir, HUMAN_REQUEST).map(|request| request.status);
        assert_eq!(
            request,
            Some(ae::requests::Status::Pending),
            "{verb}: the open request stays open"
        );
    }
}

#[test]
fn groktrust_a_send_is_refused_at_every_measured_size() {
    for (size, frame) in TRUST {
        let rig = Rig::with_frame(&format!("gt-{size}"), "grok", frame);
        refused(&rig, size, ae::cli::SEND);
    }
}

/// `Launch` is the shape of a fresh seat's brief when it is pasted.
#[test]
fn groktrust_every_paste_shape_and_a_fresh_brief_stop_before_the_first_byte() {
    for (size, frame) in [("80x24", TRUST_80), ("39x23", TRUST_39)] {
        for (tag, shape) in [
            ("l", deliver::Shape::Launch),
            ("s", deliver::Shape::Send),
            ("i", deliver::Shape::Interrupt),
        ] {
            let case = format!("{size}/{shape:?}");
            let rig = Rig::with_frame(&format!("gt-{size}-{tag}"), "grok", frame);
            let server = rig.server();
            let request = deliver::Request {
                dir: &rig.dir,
                server: &server,
                pane: &rig.pane,
                logged_target: "tui",
                target_session: &rig.session,
                pane_slot: "main",
                own_session: &rig.session,
                action: "acceptance",
                reference: "",
                actor: "tui",
                body: BODY,
                shape,
                defer: Duration::ZERO,
                composed: Composed::NONE,
            };
            let mut err = Vec::new();
            let result = deliver::deliver(&request, &mut err)
                .unwrap_or_else(|why| panic!("{case}: delivery io: {why}"));
            let stderr = String::from_utf8_lossy(&err).into_owned();
            assert!(rig.wire().is_empty(), "{case}: no byte: {stderr}");
            assert!(result.is_err(), "{case}: not delivered: {stderr}");
            Rig::human_refusal(&stderr, QUESTION);
        }
    }
}

/// The question is drawn when the paste lands: the Enter would answer it.
#[test]
fn groktrust_a_question_drawn_after_the_paste_gets_no_enter() {
    let rig = Rig::with_frame("gt-late", "grok", READY_80);
    let envs = on_paste(&rig, TRUST_80, QUESTION);
    let (_, _, stderr) = run(&rig, ae::cli::SEND, &["tui", BODY], &envs);
    let wire = rig.wire();
    assert!(
        wire.ends_with(PASTE_CLOSE),
        "no key after the paste: {:?}: {stderr}",
        String::from_utf8_lossy(&wire)
    );
    assert_eq!(rig.enter_count(), 0, "nothing was answered: {stderr}");
}

/// A send that is typed and submitted once, as before this slice.
fn delivered(rig: &Rig, case: &str) {
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", BODY], &[AT_ONCE]);
    assert_eq!(code, Some(0), "{case}: {stderr}");
    assert!(rig.submitted().ends_with(BODY), "{case}: the body arrived");
    assert_eq!(rig.enter_count(), 1, "{case}: one submit");
}

#[test]
fn groktrust_a_ready_box_and_a_quoted_question_still_take_a_send() {
    let whole = above_the_box(TRUST_80, READY_80);
    for (case, frame) in [
        ("ready", READY_80),
        ("quoted", QUOTED_80),
        ("whole", whole.as_str()),
    ] {
        let rig = Rig::with_frame(&format!("gt-ok-{case}"), "grok", frame);
        delivered(&rig, case);
    }
}

#[test]
fn groktrust_delivery_works_again_when_the_question_is_gone() {
    let rig = Rig::with_frame("gt-gone", "grok", TRUST_80);
    refused(&rig, "the question stands", ae::cli::SEND);
    assert!(
        std::fs::write(rig.scratch.join("control"), READY_80).is_ok(),
        "setup: a person answered"
    );
    rig.frame_barrier();
    delivered(&rig, "the question is gone");
}
