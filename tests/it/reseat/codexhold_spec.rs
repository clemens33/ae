//! The first message to a Codex that ae has just started: it waits until codex
//! is ready, never meets a trust question, and is never pasted twice.
//!
//! The measured facts are in `tests/fixtures/codex-start/README.md`.

#![allow(
    clippy::expect_used,
    reason = "fixture setup failures name the missing fact"
)]

use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use super::Rig;
use crate::codexfake::{
    self, AT_39, AT_39_NOVA, AT_39_SHADED_NOVA, AT_80, AT_80_DEFAULT, AT_80_FOLDER, AT_80_PROBE,
    AT_200, AT_200_NOVA, AT_200_PLAIN, AT_200_SHADED, AT_200_SHADED_FOLDER, AT_200_SHADED_PLAIN,
    Frames, Person, Plan, Question,
};

const UUID: &str = "44444444-4444-4444-8444-444444444444";
const QUESTION: &str = "Trust this folder?";

/// A seat whose tool is gone, about to be moved to the fake codex of `plan`.
struct Move {
    rig: Rig,
    pane: String,
}

/// What `ae reseat` answered, when it was called and how long it took.
struct Moved {
    called: SystemTime,
    took: Duration,
    code: Option<i32>,
    out: String,
    err: String,
}

impl Move {
    fn new(tag: &str, auto_trust: &str, plan: Plan<'_>) -> Self {
        let rig = Rig::new(tag);
        // auto_trust proves the seat by its session id, on record and on tmux.
        rig.seat_rows("spawned.0", "scout", "grok", "grok");
        let meta = format!("{}session_id={UUID}\n", rig.meta());
        std::fs::write(rig.dir.join("meta"), meta).expect("the session's id");
        assert!(
            rig.tmux(&["set-option", "-t", &rig.session, "@ae_session_uuid", UUID])
                .0
        );
        let config = rig.scratch.join("config");
        let mut text = std::fs::read_to_string(&config).expect("the rig's config");
        let _ = writeln!(text, "auto_trust = {auto_trust}");
        std::fs::write(&config, text).expect("the auto_trust row");
        let pane = rig.new_pane("spawned.0", "scout");
        rig.start(&pane, "spawned.0", "grok");
        rig.kill_tools(&pane);
        let (columns, rows) = (
            plan.frames.columns.to_string(),
            plan.frames.rows.to_string(),
        );
        assert!(
            rig.tmux(&["resize-window", "-t", &pane, "-x", &columns, "-y", &rows])
                .0
        );
        let folder = std::fs::canonicalize(rig.scratch.join("work")).expect("the seat's folder");
        let folder = folder.display().to_string();
        codexfake::install(
            &rig.scratch.join("codex.pl"),
            &rig.scratch,
            Plan {
                folder: if plan.folder.is_empty() {
                    &folder
                } else {
                    plan.folder
                },
                ..plan
            },
        );
        Self { rig, pane }
    }

    fn run(&self, wrapper: Option<&Path>) -> Moved {
        let mut command = crate::cli::ae();
        if let Some(bin) = wrapper {
            let path = std::env::var("PATH").expect("fixture PATH");
            command.env("PATH", format!("{}:{path}", bin.display()));
        }
        let called = SystemTime::now();
        let began = Instant::now();
        let out = command
            .env("TMUX", format!("{},0,0", self.rig.sock.display()))
            .env("TMUX_PANE", &self.rig.main_pane)
            .env("AE_HOME", &self.rig.scratch)
            .env_remove("AE_SENDER_OVERRIDE")
            .args([
                "reseat",
                &self.rig.session,
                "scout",
                "--using",
                "fake-codex",
            ])
            .output()
            .expect("the ae binary runs");
        let moved = Moved {
            called,
            took: began.elapsed(),
            code: out.status.code(),
            out: String::from_utf8_lossy(&out.stdout).into_owned(),
            err: String::from_utf8_lossy(&out.stderr).into_owned(),
        };
        assert!(
            self.rig.tool_pid(&self.pane, "codex").is_some(),
            "the seat is up: {}{}",
            moved.out,
            moved.err
        );
        moved
    }

    fn taken(&self) -> Vec<String> {
        codexfake::taken(&self.rig.scratch)
    }

    /// The answers `auto_trust` reserved: the only key ae may put on a question.
    fn answers(&self) -> usize {
        self.rig
            .events()
            .matches("\"action\":\"auto-trust-reserved\"")
            .count()
    }

    fn sent(&self, moved: &Moved) {
        assert_eq!(moved.code, Some(0), "{}{}", moved.out, moved.err);
        assert!(
            moved.out.contains("reseated scout") && moved.out.contains("seed submitted"),
            "{}",
            moved.out
        );
        self.whole_seed();
    }

    fn seed(&self) -> String {
        let seed =
            std::fs::read_to_string(self.rig.dir.join("seed.scout.md")).expect("the seed is kept");
        assert!(seed.contains("## 10. successor instructions"), "{seed}");
        seed
    }

    /// The turn codex took is the retained seed, whole. A paste sends each line
    /// feed as a carriage return, so both are one line break here.
    fn whole_seed(&self) {
        let turn = codexfake::turn(&self.rig.scratch);
        assert_eq!(turn, self.seed().replace('\r', "\n"));
    }

    /// Nothing was sent, and the seed is kept for its owner.
    fn undelivered(&self, moved: &Moved) {
        assert_eq!(moved.code, Some(1), "{}{}", moved.out, moved.err);
        assert!(
            moved.err.contains("scout") && moved.err.contains("seed undelivered"),
            "{}",
            moved.err
        );
        self.seed();
        assert!(!self.rig.scratch.join("codex.turn").exists(), "no turn");
    }

    fn blocked(&self, moved: &Moved) {
        assert_eq!(moved.code, Some(1), "{}{}", moved.out, moved.err);
        assert!(
            moved.err.contains("scout") && moved.err.contains("seed blocked"),
            "{}",
            moved.err
        );
        assert!(moved.err.contains(QUESTION), "{}", moved.err);
        self.seed();
        assert_eq!(self.answers(), 0, "nothing answered the question");
        waited_the_limit(moved);
    }
}

/// The wait has a limit of 30 s; the move around it takes a little more.
const LIMIT: std::ops::RangeInclusive<Duration> = Duration::from_secs(29)..=Duration::from_secs(45);

fn waited_the_limit(moved: &Moved) {
    assert!(
        LIMIT.contains(&moved.took),
        "the caller waited {:?}: {}{}",
        moved.took,
        moved.out,
        moved.err
    );
}

/// The seed goes in once and whole, behind the starting frame, and ae calls it submitted.
fn one_turn_once_ready(tag: &str, frames: Frames) {
    let seat = Move::new(
        tag,
        "on",
        Plan {
            frames,
            ..Plan::KNOWN
        },
    );
    let moved = seat.run(None);
    seat.sent(&moved);
    assert_eq!(
        seat.taken(),
        ["paste ready", "enter ready draft", "turn sent"],
        "{tag}"
    );
}

/// The starting frame has an empty box too, but no footer. At 39 columns the
/// footer wraps; without a pinned effort it reads `default`.
#[test]
fn codexhold_the_seed_waits_for_the_model_footer() {
    one_turn_once_ready("ch200", AT_200);
    one_turn_once_ready("ch80", AT_80);
    one_turn_once_ready("ch80d", AT_80_DEFAULT);
    one_turn_once_ready("ch39", AT_39);
}

/// ae cannot know every model. Its name says nothing about whether codex is ready.
#[test]
fn codexhold_a_model_that_ae_does_not_know_is_ready_too() {
    one_turn_once_ready("chnova", AT_200_NOVA);
    one_turn_once_ready("chnova39", AT_39_NOVA);
    one_turn_once_ready("chprobe", AT_80_PROBE);
}

#[test]
fn codexhold_a_status_line_that_names_only_the_folder_is_ready_too() {
    one_turn_once_ready("chfolder", AT_80_FOLDER);
}

/// The hint row is all that is left under the box. It says more than `? for shortcuts` then.
#[test]
fn codexhold_an_empty_status_line_is_ready_too() {
    one_turn_once_ready("chplain", AT_200_PLAIN);
}

/// Codex draws the box without rules as soon as somebody looks at the session. A blank row stands
/// between that box and the row that tells whether codex is ready.
#[test]
fn codexhold_a_box_without_rules_is_ready_too() {
    one_turn_once_ready("chshade", AT_200_SHADED);
    one_turn_once_ready("chshade39", AT_39_SHADED_NOVA);
    one_turn_once_ready("chshadef", AT_200_SHADED_FOLDER);
    one_turn_once_ready("chshadep", AT_200_SHADED_PLAIN);
}

/// The box was empty while codex started. The footer comes under the draft of a
/// person: an empty box seen earlier counts for nothing.
#[test]
fn codexhold_a_footer_under_the_draft_of_a_person_gets_no_input() {
    let seat = Move::new(
        "chdraft",
        "on",
        Plan {
            person: Person::WhileStarting,
            ..Plan::KNOWN
        },
    );
    let moved = seat.run(None);
    seat.undelivered(&moved);
    assert!(seat.taken().is_empty(), "{:?}", seat.taken());
}

/// After the answer the starting frame stands again: the wait begins anew.
#[test]
fn codexhold_an_answered_question_is_followed_by_a_new_wait_for_the_footer() {
    let seat = Move::new(
        "chown",
        "on",
        Plan {
            question: Question::AfterStart,
            ..Plan::KNOWN
        },
    );
    let moved = seat.run(None);
    seat.sent(&moved);
    assert_eq!(
        seat.taken(),
        [
            "enter question",
            "trusted",
            "paste ready",
            "enter ready draft",
            "turn sent"
        ]
    );
    assert_eq!(seat.answers(), 1, "auto_trust gave that Enter");
}

/// The question of a folder that `auto_trust` does not answer.
fn unanswered(tag: &str, auto_trust: &str, folder: &str) {
    let seat = Move::new(
        tag,
        auto_trust,
        Plan {
            question: Question::AfterStart,
            folder,
            ..Plan::KNOWN
        },
    );
    let moved = seat.run(None);
    seat.blocked(&moved);
    assert!(seat.taken().is_empty(), "{:?}", seat.taken());
}

#[test]
fn codexhold_with_auto_trust_off_the_question_blocks_the_seed_at_the_limit() {
    unanswered("choff", "off", "");
}

#[test]
fn codexhold_the_question_of_another_folder_blocks_the_seed_at_the_limit() {
    unanswered("chother", "on", "/usr");
}

/// The ready read is older than the paste: the read right before the paste has
/// to see the question, or the text is lost and the Enter trusts the folder.
const ASK_BEFORE_PASTE: Plan<'static> = Plan {
    question: Question::OnAsk,
    ..Plan::KNOWN
};

#[test]
fn codexhold_a_question_right_before_the_paste_gets_no_paste() {
    let seat = Move::new("chaskoff", "off", ASK_BEFORE_PASTE);
    let moved = seat.run(Some(&codexfake::ask_before_paste(&seat.rig.scratch)));
    seat.blocked(&moved);
    assert!(seat.taken().is_empty(), "{:?}", seat.taken());
}

#[test]
fn codexhold_an_answered_question_right_before_the_paste_is_followed_by_one_paste() {
    let seat = Move::new("chaskon", "on", ASK_BEFORE_PASTE);
    let moved = seat.run(Some(&codexfake::ask_before_paste(&seat.rig.scratch)));
    seat.sent(&moved);
    assert_eq!(
        seat.taken(),
        [
            "enter question",
            "trusted",
            "paste ready",
            "enter ready draft",
            "turn sent"
        ]
    );
    assert_eq!(seat.answers(), 1, "auto_trust gave the first Enter");
}

/// The text stands in the box behind the question. No Enter of the seed may
/// fall on the question, and the text is not pasted again.
const ASK_AFTER_PASTE: Plan<'static> = Plan {
    question: Question::AfterPaste,
    ..Plan::KNOWN
};

#[test]
fn codexhold_a_question_between_the_paste_and_the_enter_gets_no_enter() {
    let seat = Move::new("chlateoff", "off", ASK_AFTER_PASTE);
    let moved = seat.run(None);
    seat.blocked(&moved);
    assert_eq!(seat.taken(), ["paste ready"]);
}

#[test]
fn codexhold_an_answered_question_behind_the_paste_is_followed_by_one_turn() {
    one_turn_behind_the_answer("chlateon", ASK_AFTER_PASTE);
}

/// While codex starts again, our text stands in the box and nothing stands under it. An Enter there
/// is too early, whatever the status line will show.
#[test]
fn codexhold_an_unknown_model_gets_no_enter_before_codex_is_ready_again() {
    let plan = Plan {
        frames: AT_200_NOVA,
        late: Duration::ZERO,
        ..ASK_AFTER_PASTE
    };
    one_turn_behind_the_answer("chnovaask", plan);
}

#[test]
fn codexhold_an_empty_status_line_gets_no_enter_before_codex_is_ready_again() {
    let plan = Plan {
        frames: AT_200_PLAIN,
        late: Duration::ZERO,
        ..ASK_AFTER_PASTE
    };
    one_turn_behind_the_answer("chplainask", plan);
}

#[test]
fn codexhold_a_box_without_rules_gets_no_enter_before_codex_is_ready_again() {
    let plan = Plan {
        frames: AT_200_SHADED_PLAIN,
        late: Duration::ZERO,
        ..ASK_AFTER_PASTE
    };
    one_turn_behind_the_answer("chshadeask", plan);
}

fn one_turn_behind_the_answer(tag: &str, plan: Plan<'_>) {
    let seat = Move::new(tag, "on", plan);
    let moved = seat.run(None);
    seat.sent(&moved);
    let taken = seat.taken();
    let count = |what: &str| taken.iter().filter(|input| input.starts_with(what)).count();
    assert_eq!(count("paste"), 1, "never a second paste: {taken:?}");
    assert_eq!(count("enter question"), 1, "{taken:?}");
    assert_eq!(seat.answers(), 1, "auto_trust gave that Enter");
    assert_eq!(count("turn"), 1, "{taken:?}");
    assert_eq!(count("key"), 0, "{taken:?}");
    assert!(
        !taken.iter().any(|input| input.ends_with("unseen")),
        "each Enter had the text on the screen: {taken:?}"
    );
    assert_eq!(count("enter start"), 0, "codex was ready: {taken:?}");
}

/// The box is not what it was before the question: only a read right before the
/// Enter can say so.
#[test]
fn codexhold_a_draft_that_changed_at_the_answer_gets_no_enter_of_the_seed() {
    let seat = Move::new(
        "chchanged",
        "on",
        Plan {
            person: Person::AtTheAnswer,
            ..ASK_AFTER_PASTE
        },
    );
    let moved = seat.run(None);
    seat.undelivered(&moved);
    assert_eq!(seat.taken(), ["paste ready", "enter question", "trusted"]);
    assert_eq!(seat.answers(), 1, "auto_trust gave that Enter");
}

/// The Enter needs the box to show the seed and nothing else.
#[test]
fn codexhold_a_box_that_shows_more_than_the_seed_gets_no_enter() {
    let seat = Move::new(
        "chtyped",
        "on",
        Plan {
            person: Person::BehindThePaste,
            ..Plan::KNOWN
        },
    );
    let moved = seat.run(None);
    seat.undelivered(&moved);
    assert_eq!(seat.taken(), ["paste ready"]);
}

/// A codex that never draws the footer still gets its seed, once, after 30 s,
/// and ae does not call it submitted.
#[test]
fn codexhold_without_a_footer_the_seed_goes_once_after_the_limit_and_is_unconfirmed() {
    let seat = Move::new(
        "chnofoot",
        "on",
        Plan {
            footerless: true,
            ..Plan::KNOWN
        },
    );
    let moved = seat.run(None);
    let said = format!("{}{}", moved.out, moved.err);
    let inputs = codexfake::inputs(&seat.rig.scratch);
    assert_eq!(
        seat.taken(),
        ["paste start", "enter start draft", "turn sent"],
        "{said}"
    );
    waited_the_limit(&moved);
    let pasted = (SystemTime::UNIX_EPOCH + Duration::from_millis(inputs[0].at))
        .duration_since(moved.called)
        .expect("the paste follows the call");
    assert!(
        LIMIT.contains(&pasted),
        "the paste came {pasted:?} after the call: {inputs:?}"
    );
    seat.whole_seed();
    assert_eq!(moved.code, Some(0), "{said}");
    assert!(said.contains("scout"), "names the seat: {said}");
    assert!(said.contains("seed unconfirmed"), "{said}");
    assert!(!said.contains("seed submitted"), "{said}");
    assert!(
        [
            "model footer did not appear",
            "model footer never appeared",
            "model footer has not appeared",
            "model footer did not come",
            "model footer never came",
            "no model footer",
        ]
        .iter()
        .any(|words| said.contains(words)),
        "says in plain words what was missing: {said}"
    );
}

/// The other caller of a pasted first message: a seat started again.
#[test]
fn codexhold_a_relaunched_seat_waits_for_the_footer_too() {
    let rig = Rig::new("chrelaunch");
    rig.seat_rows("worker.1", "w1", "codex", "codex");
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "codex");
    rig.kill_tools(&pane);
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "200", "-y", "50"])
            .0
    );
    codexfake::install(
        &rig.scratch.join("codex.pl"),
        &rig.scratch,
        Plan {
            starting: Duration::from_secs(2),
            ..Plan::KNOWN
        },
    );
    let (code, out, err) = rig.run("_relaunch", &["w1"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(
        codexfake::turn(&rig.scratch).contains("ae: this is your workspace context"),
        "the launch turn"
    );
    assert_eq!(
        codexfake::taken(&rig.scratch),
        ["paste ready", "enter ready draft", "turn sent"]
    );
}
