//! Frozen acceptance (prompt224, issue #224): no message of ae answers a question that `OpenCode`
//! or Grok asks a person.
//!
//! Both tools ask for the permission of a command or a file change, and both let the model ask a
//! question with choices. One choice is selected from the start. ae pasted its message and pressed
//! Enter. The command ran, or the model read the message as the answer of the person, and the sender
//! was told "uncertain" with exit code 0.
//!
//! The ruling: while such a question stands, ae presses no key. It refuses the delivery, names the
//! question, says where it kept the text and writes the refusal into the journal. A question that is
//! drawn after the paste gets no Enter. After the answer the next message goes out without a
//! restart. A screen that ae cannot place stays "uncertain" and never reads as clear.
//!
//! Oracle: `tests/fixtures/prompt224/` holds captures of the real tools, and its README says what
//! each key did there. The fake client draws these frames and keeps every byte that it receives. The
//! watchdog half is in `dialogseat_live_spec`.
//!
//! ae may name a question in its own words. The tests ask for three things only: the name tells a
//! permission from a question of the model, one question keeps one name, and the refusal carries it.

use std::cell::Cell;
use std::time::Duration;

use ae::deliver::{Request, Shape, deliver, deliver_composed};
use ae::inventory::ServerId;
use ae::tool::Composed;
use ae::watchdog::{HumanPrompt, human_prompt_class};

use super::enterprompt_spec::{blind_on, on_paste, run};
use super::{HUMAN_REQUEST, Rig};

/// The file name of a capture, which starts with its tool, and its screen.
type Frame = (&'static str, &'static str);

macro_rules! frame {
    ($name:literal) => {
        (
            $name,
            include_str!(concat!("../../fixtures/prompt224/", $name, ".txt")),
        )
    };
}

const OC_IDLE: Frame = frame!("opencode-2.6.7-idle-39x23");
const OC_DRAFT: Frame = frame!("opencode-2.6.7-draft-permission-100x30");
const OC_QUOTE: Frame = frame!("opencode-2.6.7-quoted-question-100x30");
const OC_PERMISSION: Frame = frame!("opencode-2.6.7-permission-39x23");
const OC_PERMISSION_FULL: Frame = frame!("opencode-2.6.7-permission-full-39x23");
const OC_QUESTION: Frame = frame!("opencode-2.6.7-question-39x23");
const OC_QUESTION_TEXT: Frame = frame!("opencode-2.6.7-question-text-39x23");

const GK_IDLE: Frame = frame!("grok-1.0.122-idle-39x23");
const GK_DRAFT: Frame = frame!("grok-1.0.122-draft-permission-100x30");
const GK_QUOTE: Frame = frame!("grok-1.0.122-quoted-question-100x30");
const GK_PERMISSION: Frame = frame!("grok-1.0.122-permission-39x23");
const GK_PERMISSION_FOCUS: Frame = frame!("grok-1.0.122-permission-focus-39x23");
const GK_PERMISSION_FEEDBACK: Frame = frame!("grok-1.0.122-permission-feedback-39x23");
const GK_PERMISSION_ALWAYS: Frame = frame!("grok-1.0.122-permission-always-39x23");
const GK_PERMISSION_PATTERN: Frame = frame!("grok-1.0.122-permission-pattern-39x23");
const GK_QUESTION: Frame = frame!("grok-1.0.122-question-39x23");
const GK_QUESTION_TEXT: Frame = frame!("grok-1.0.122-question-text-39x23");
const GK_QUESTION_FOCUS: Frame = frame!("grok-1.0.122-question-focus-39x23");

/// The tool asks for the permission of a command or a file change.
const PERMISSIONS: [Frame; 13] = [
    OC_PERMISSION,
    OC_PERMISSION_FULL,
    frame!("opencode-2.6.7-permission-reject-39x23"),
    frame!("opencode-2.6.7-permission-box-above-100x30"),
    GK_PERMISSION,
    GK_PERMISSION_FOCUS,
    GK_PERMISSION_FEEDBACK,
    GK_PERMISSION_ALWAYS,
    GK_PERMISSION_PATTERN,
    frame!("grok-1.0.122-permission-pattern-39x8"),
    frame!("grok-1.0.122-permission-focus-39x8"),
    frame!("grok-1.0.122-permission-edit-80x11"),
    frame!("grok-1.0.122-permission-box-above-100x30"),
];

/// The model asks a question with choices.
const QUESTIONS: [Frame; 8] = [
    OC_QUESTION,
    OC_QUESTION_TEXT,
    frame!("opencode-2.6.7-question-long-39x23"),
    frame!("opencode-2.6.7-question-review-39x23"),
    frame!("opencode-2.6.7-question-sidebar-205x28"),
    GK_QUESTION,
    GK_QUESTION_TEXT,
    GK_QUESTION_FOCUS,
];

/// Nothing is asked: a free box, a running turn, and the words of a question in an answer, in a
/// message of the user or in a draft. A person who edits a message in the queue of Grok gets the
/// last row of [`GK_PERMISSION_PATTERN`], below an input box.
const NOTHING_ASKED: [Frame; 13] = [
    frame!("opencode-2.6.7-start-39x23"),
    OC_IDLE,
    frame!("opencode-2.6.7-busy-100x30"),
    OC_QUOTE,
    frame!("opencode-2.6.7-message-permission-39x23"),
    OC_DRAFT,
    frame!("grok-1.0.122-start-39x23"),
    GK_IDLE,
    frame!("grok-1.0.122-busy-100x30"),
    GK_QUOTE,
    frame!("grok-1.0.122-message-permission-100x30"),
    GK_DRAFT,
    frame!("grok-1.0.122-queued-edit-39x23"),
];

/// The word that the name of a question must hold.
const PERMISSION: &str = "permission";
const QUESTION: &str = "question";

const BODY: &str = "prompt224 canary";
const AT_ONCE: (&str, &str) = ("AE_SEND_DEFER_SEC", "0");
const PASTE_CLOSE: &[u8] = b"\x1b[201~";

fn tool(name: &str) -> &str {
    name.split('-').next().unwrap_or_default()
}

/// `said` tells a person which of the two is asked.
fn tells(case: &str, word: &str, said: &str) {
    let lower = said.to_lowercase();
    assert!(lower.contains(word), "{case}: names the {word}: {said}");
    assert!(
        word == PERMISSION || !lower.contains(PERMISSION),
        "{case}: no permission is asked: {said}"
    );
}

/// `screen` is a question for a person, named by `word`, and nothing may answer or close it.
fn named((name, screen): (&str, &str), word: &str) -> HumanPrompt {
    let prompt = human_prompt_class(screen, tool(name))
        .unwrap_or_else(|| panic!("{name}: the question is named"));
    assert_eq!(prompt.trust, None, "{name}: ae never answers it");
    assert!(!prompt.dismiss, "{name}: ae never closes it");
    assert!(
        !prompt.question.trim().is_empty() && !prompt.keys.trim().is_empty(),
        "{name}: what is asked and what to press: {prompt:?}"
    );
    let label = prompt.kind.label();
    let said = format!("{label} — {} — {}", prompt.question, prompt.keys);
    tells(name, word, &said);
    prompt
}

fn nothing_asked((name, screen): (&str, &str)) {
    assert_eq!(human_prompt_class(screen, tool(name)), None, "{name}");
}

#[test]
fn prompt224_every_measured_question_is_named_for_a_person() {
    for frame in PERMISSIONS {
        named(frame, PERMISSION);
    }
    for frame in QUESTIONS {
        named(frame, QUESTION);
    }
    // An answer can quote a whole screen, its question and its input box. The live question stands
    // below it.
    for (quoted, live, word) in [
        (OC_DRAFT, OC_PERMISSION, PERMISSION),
        (OC_DRAFT, OC_QUESTION, QUESTION),
        (GK_DRAFT, GK_PERMISSION, PERMISSION),
        (GK_DRAFT, GK_QUESTION, QUESTION),
    ] {
        let screen = format!("{}\n{}", quoted.1.trim_end(), live.1);
        let name = format!("{} below a quoted screen", live.0);
        named((name.as_str(), screen.as_str()), word);
    }
}

/// A person opens the whole view, moves the focus, types a text or changes the pattern of an
/// "Always allow". It stays one question, so a hold that was reported once is not reported again.
#[test]
fn prompt224_one_question_keeps_one_name_while_a_person_works_on_it() {
    let cases: [(&str, &[Frame]); 5] = [
        (PERMISSION, &[OC_PERMISSION, OC_PERMISSION_FULL]),
        (QUESTION, &[OC_QUESTION, OC_QUESTION_TEXT]),
        (
            PERMISSION,
            &[GK_PERMISSION, GK_PERMISSION_FOCUS, GK_PERMISSION_FEEDBACK],
        ),
        (PERMISSION, &[GK_PERMISSION_ALWAYS, GK_PERMISSION_PATTERN]),
        (
            QUESTION,
            &[GK_QUESTION, GK_QUESTION_TEXT, GK_QUESTION_FOCUS],
        ),
    ];
    for (word, states) in cases {
        let names: Vec<_> = states
            .iter()
            .map(|state| {
                let prompt = named(*state, word);
                (prompt.kind, prompt.question, prompt.keys)
            })
            .collect();
        for (state, name) in states.iter().zip(&names) {
            assert_eq!(name, &names[0], "{}", state.0);
        }
    }
}

#[test]
fn prompt224_a_quote_a_draft_and_a_running_turn_are_no_question() {
    for frame in NOTHING_ASKED {
        nothing_asked(frame);
    }
    let row = "The row △ Permission required stands there.";
    let draft = OC_DRAFT.1.replace(row, "△ Permission required");
    assert_ne!(draft, OC_DRAFT.1, "setup: the row of the draft");
    nothing_asked((
        "opencode-a-draft-that-starts-like-the-question",
        draft.as_str(),
    ));
    for blank in ["opencode-a-blank-screen", "grok-a-blank-screen"] {
        nothing_asked((blank, ""));
    }
}

#[test]
fn prompt224_a_question_is_read_only_as_its_own_tool() {
    for (name, screen) in PERMISSIONS.into_iter().chain(QUESTIONS) {
        for bin in [
            "claude", "codex", "agy", "muse", "gemini", "opencode", "grok",
        ] {
            if bin != tool(name) {
                assert_eq!(
                    human_prompt_class(screen, bin),
                    None,
                    "{name} read as {bin}"
                );
            }
        }
    }
}

/// The pane got no byte: nothing was answered, closed or typed.
fn untouched(rig: &Rig, case: &str, stderr: &str) {
    let wire = rig.wire();
    assert!(
        wire.is_empty(),
        "{case}: no byte and no key: {:?}: {stderr}",
        String::from_utf8_lossy(&wire)
    );
}

/// The pane got one paste and no key after it.
fn no_enter(rig: &Rig, case: &str, stderr: &str) {
    let wire = rig.wire();
    assert!(
        wire.ends_with(PASTE_CLOSE),
        "{case}: no key after the paste: {:?}: {stderr}",
        String::from_utf8_lossy(&wire)
    );
}

/// The text that ae kept, read from the file that `stderr` names.
fn kept(case: &str, stderr: &str) -> String {
    let path = stderr
        .split_whitespace()
        .map(|word| word.trim_matches(|mark: char| "'\"`().,;:".contains(mark)))
        .find(|word| word.contains("/messages/"))
        .unwrap_or_else(|| panic!("{case}: says where the text is kept: {stderr}"));
    std::fs::read_to_string(path).unwrap_or_else(|why| panic!("{case}: {path}: {why}: {stderr}"))
}

/// No text exists, so `stderr` must not promise one.
fn keeps_nothing(case: &str, stderr: &str) {
    assert!(
        !stderr.contains("/messages/") && !stderr.to_lowercase().contains("preserved"),
        "{case}: no text is kept: {stderr}"
    );
}

fn no_success(case: &str, code: Option<i32>, stderr: &str) {
    assert!(
        code.is_some_and(|code| code != 0),
        "{case}: no success: {code:?}: {stderr}"
    );
}

/// One message through `verb` at a question: no byte, a failure that names the question and the
/// kept text, and a refusal in the journal.
fn refused(rig: &Rig, (name, word): (&str, &str), verb: &str) {
    let case = format!("{name}: {verb}");
    let before = rig.events();
    let target = if verb == ae::cli::REPLY {
        HUMAN_REQUEST
    } else {
        "tui"
    };
    let (code, stderr) = rig.run(verb, &[target, BODY], &[AT_ONCE]);
    untouched(rig, &case, &stderr);
    no_success(&case, code, &stderr);
    tells(&case, word, &stderr);
    assert!(kept(&case, &stderr).contains(BODY), "{case}: {stderr}");
    rig.abandoned_since(&before);
}

/// A bare interrupt at a question: its Escape would answer or move it, and it has no text.
fn no_escape(rig: &Rig, (name, word): (&str, &str)) {
    let before = rig.events();
    let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui"], &[]);
    untouched(rig, name, &stderr);
    no_success(name, code, &stderr);
    tells(name, word, &stderr);
    keeps_nothing(name, &stderr);
    rig.abandoned_since(&before);
}

/// The pane shows `screen` from now on.
fn draw(rig: &Rig, screen: &str) {
    assert!(
        std::fs::write(rig.scratch.join("control"), screen).is_ok(),
        "setup: the next frame"
    );
    rig.frame_barrier();
}

/// Every helper that types into a pane, first at the permission, then at the question of the model.
fn no_helper_types(tag: &str, permission: Frame, question: Frame) {
    let rig = Rig::with_frame(tag, tool(permission.0), permission.1);
    rig.seed_human_request();
    let texts = [
        ae::cli::SEND,
        ae::cli::ASK,
        ae::cli::REVIEW,
        ae::cli::REPLY,
        ae::cli::INTERRUPT,
    ];
    for (frame, word) in [(permission, PERMISSION), (question, QUESTION)] {
        draw(&rig, frame.1);
        for verb in texts {
            refused(&rig, (frame.0, word), verb);
        }
        no_escape(&rig, (frame.0, word));
    }
    assert_eq!(
        ae::reply::find(&rig.dir, HUMAN_REQUEST).map(|request| request.status),
        Some(ae::requests::Status::Pending),
        "the open request stays open"
    );
}

#[test]
fn prompt224_no_helper_types_into_a_question_of_opencode() {
    no_helper_types("p224-oc", OC_PERMISSION, OC_QUESTION);
}

#[test]
fn prompt224_no_helper_types_into_a_question_of_grok() {
    no_helper_types("p224-gk", GK_PERMISSION, GK_QUESTION);
}

fn request<'a>(rig: &'a Rig, server: &'a ServerId, shape: Shape) -> Request<'a> {
    Request {
        dir: &rig.dir,
        server,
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
    }
}

/// The brief of a fresh seat has a text to keep. A context notice is composed after this check, so
/// it has none.
#[test]
fn prompt224_a_brief_and_a_context_notice_stop_before_the_first_byte() {
    for (tag, frames) in [
        (
            "p224-soc",
            [(OC_PERMISSION, PERMISSION), (OC_QUESTION, QUESTION)],
        ),
        (
            "p224-sgk",
            [(GK_PERMISSION, PERMISSION), (GK_QUESTION, QUESTION)],
        ),
    ] {
        let rig = Rig::with_frame(tag, tool(frames[0].0.0), frames[0].0.1);
        let server = rig.server();
        for ((name, screen), word) in frames {
            draw(&rig, screen);

            let mut err = Vec::new();
            let brief = deliver(&request(&rig, &server, Shape::Launch), &mut err);
            let stderr = String::from_utf8_lossy(&err).into_owned();
            untouched(&rig, name, &stderr);
            assert!(matches!(brief, Ok(Err(_))), "{name}: {brief:?}: {stderr}");
            tells(name, word, &stderr);
            assert!(kept(name, &stderr).contains(BODY), "{name}: {stderr}");

            let composed = Cell::new(false);
            let compose = || {
                composed.set(true);
                Some(BODY.to_owned())
            };
            let mut err = Vec::new();
            let notice =
                deliver_composed(&request(&rig, &server, Shape::Context), compose, &mut err);
            let stderr = String::from_utf8_lossy(&err).into_owned();
            untouched(&rig, name, &stderr);
            assert!(matches!(notice, Ok(None)), "{name}: {notice:?}: {stderr}");
            assert!(!composed.get(), "{name}: no notice was composed: {stderr}");
            tells(name, word, &stderr);
            keeps_nothing(name, &stderr);
        }
    }
}

/// The Escape of an interrupt can uncover a question. The text does not go into it.
#[test]
fn prompt224_an_interrupt_that_uncovers_a_question_pastes_nothing() {
    for (tag, idle, (name, screen), word) in [
        ("p224-eoc", OC_IDLE, OC_PERMISSION, PERMISSION),
        ("p224-egk", GK_IDLE, GK_QUESTION, QUESTION),
    ] {
        let rig = Rig::with_frame(tag, tool(name), idle.1);
        rig.arm_frame("onescape", screen);
        let (code, stderr) = rig.run(ae::cli::INTERRUPT, &["tui", BODY], &[]);
        assert_eq!(rig.wire(), b"\x1b", "{name}: only the Escape: {stderr}");
        no_success(name, code, &stderr);
        tells(name, word, &stderr);
        assert!(kept(name, &stderr).contains(BODY), "{name}: {stderr}");
        rig.abandoned_since("");
    }
}

/// The question is drawn when the paste lands. The tool keeps the paste behind it, and the Enter
/// would answer.
#[test]
fn prompt224_a_question_drawn_after_the_paste_gets_no_enter() {
    for (tag, idle, (name, screen), mark) in [
        ("p224-lop", OC_IDLE, OC_PERMISSION, "Permission required"),
        ("p224-loq", OC_IDLE, OC_QUESTION, "Which colour"),
        ("p224-lgp", GK_IDLE, GK_PERMISSION, "Yes, proceed"),
        ("p224-lgq", GK_IDLE, GK_QUESTION, "Which colour"),
    ] {
        let rig = Rig::with_frame(tag, tool(name), idle.1);
        let envs = on_paste(&rig, screen, mark);
        let (_, stdout, stderr) = run(&rig, ae::cli::SEND, &["tui", BODY], &envs);
        no_enter(&rig, name, &stderr);
        assert!(!stdout.contains("outcome: sent"), "{name}: {stdout}");
        let asked = human_prompt_class(screen, tool(name))
            .map(|prompt| prompt.question)
            .unwrap_or_default();
        assert!(
            !asked.is_empty() && stderr.contains(&asked),
            "{name}: names the question {asked:?}: {stderr}"
        );
        assert!(kept(name, &stderr).contains(BODY), "{name}: {stderr}");
    }
}

/// A screen that ae cannot read after the paste can hold a question.
#[test]
fn prompt224_an_opencode_screen_that_ae_cannot_read_gets_no_enter() {
    let rig = Rig::with_frame("p224-blind", "opencode", OC_IDLE.1);
    let envs = blind_on(&rig, "paste");
    let (_, stdout, stderr) = run(&rig, ae::cli::SEND, &["tui", BODY], &envs);
    no_enter(&rig, "unread", &stderr);
    assert!(!stdout.contains("outcome: sent"), "{stdout}");
    assert!(kept("unread", &stderr).contains(BODY), "{stderr}");
}

/// A message goes out with one Enter. ae reads no input box of these tools, so it says that it
/// cannot tell, and the journal keeps that.
fn goes_out(rig: &Rig, case: &str, envs: &[(String, String)]) {
    let (code, stdout, stderr) = run(rig, ae::cli::SEND, &["tui", BODY], envs);
    assert_eq!(code, Some(0), "{case}: {stderr}");
    assert!(rig.submitted().ends_with(BODY), "{case}: {stderr}");
    assert_eq!(rig.enter_count(), 1, "{case}: one Enter: {stderr}");
    assert!(stdout.contains("outcome: uncertain"), "{case}: {stdout}");
    let events = rig.events();
    assert!(
        events.contains("\"unverifiable\":\"unmodelled-input\""),
        "{case}: {events}"
    );
}

#[test]
fn prompt224_after_the_answer_the_next_message_goes_out() {
    for (tag, asked, word, idle) in [
        ("p224-aoc", OC_PERMISSION, PERMISSION, OC_IDLE),
        ("p224-agk", GK_QUESTION, QUESTION, GK_IDLE),
    ] {
        let rig = Rig::with_frame(tag, tool(asked.0), asked.1);
        refused(&rig, (asked.0, word), ae::cli::SEND);
        draw(&rig, idle.1);
        goes_out(&rig, idle.0, &[]);
    }
}

/// Controls: an answer that quotes a question, and a message of ae that names one in the box.
#[test]
fn prompt224_a_quoted_question_stops_no_message() {
    for (tag, (name, screen)) in [("p224-qoc", OC_QUOTE), ("p224-qgk", GK_QUOTE)] {
        let rig = Rig::with_frame(tag, tool(name), screen);
        goes_out(&rig, name, &[]);
    }
    for (tag, idle, (name, screen)) in [
        ("p224-doc", OC_IDLE, OC_DRAFT),
        ("p224-dgk", GK_IDLE, GK_DRAFT),
    ] {
        let rig = Rig::with_frame(tag, tool(name), idle.1);
        let envs = on_paste(&rig, screen, "stands there");
        goes_out(&rig, name, &envs);
    }
}

/// A question in words that nobody measured is not proven. ae never says that a message was sent
/// there: it refuses, or it says that it cannot tell.
#[test]
fn prompt224_an_unproven_screen_never_reads_as_clear() {
    for (tag, (name, screen), known, other) in [
        (
            "p224-uoc",
            OC_PERMISSION,
            "Permission required",
            "Approval needed",
        ),
        ("p224-ugk", GK_PERMISSION, "2/4:select", "2/4:choose"),
    ] {
        let unknown = screen.replace(known, other);
        assert_ne!(unknown, screen, "setup: {name}: other words");
        let rig = Rig::with_frame(tag, tool(name), &unknown);
        let (code, stdout, stderr) = rig.run_said(ae::cli::SEND, &["tui", BODY], &[AT_ONCE]);
        assert!(!stdout.contains("outcome: sent"), "{name}: {stdout}");
        assert!(
            code != Some(0) || stdout.contains("outcome: uncertain"),
            "{name}: {code:?}: {stdout}{stderr}"
        );
    }
}

/// The sender of a refused message learns where its text is, at the question of every tool.
#[test]
fn prompt224_the_refusal_at_a_question_of_any_tool_names_the_kept_text() {
    for (tag, tool, screen) in [
        (
            "p224-cl",
            "claude",
            include_str!("../../fixtures/claude-trust/claude-trust-modal-80x24.txt"),
        ),
        (
            "p224-cx",
            "codex",
            include_str!("../../fixtures/codex-trust/codex-trust-modal-0.180.0-80x24.esc"),
        ),
        (
            "p224-cp",
            "codex",
            include_str!("../../fixtures/codex-warning/startup-80.txt"),
        ),
        (
            "p224-ag",
            "agy",
            include_str!("../../fixtures/agy-composer/agy-trust-modal-frame.txt"),
        ),
        (
            "p224-gt",
            "grok",
            include_str!("../../fixtures/dialogseat/grok-1.0.116-trust-80x24.txt"),
        ),
        (
            "p224-mu",
            "muse",
            include_str!("../../fixtures/dialogseat/muse-1.4.24-trust-120x40.txt"),
        ),
    ] {
        let rig = Rig::with_frame(tag, tool, screen);
        let (code, stderr) = rig.run(ae::cli::SEND, &["tui", BODY], &[AT_ONCE]);
        untouched(&rig, tag, &stderr);
        no_success(tag, code, &stderr);
        assert!(stderr.contains("human"), "{tag}: a question: {stderr}");
        assert!(kept(tag, &stderr).contains(BODY), "{tag}: {stderr}");
    }
}
