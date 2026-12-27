//! Frozen acceptance of the slice `quietreports`: a routine report on the phone makes no sound.
//!
//! Oracle: the rulings 1 to 7 of 27 Dec 2026 and the Bot API, which notifies the chat unless
//! `disable_notification` is true. Never the code. The plain `say` of a seat is the one silent
//! message. Every other message rings, and so does a row that does not prove what it is.
//!
//! The rows of a `say` and of ae itself come from the writers of the product. The pass over the
//! sessions, the board pass, the words of the inbound half and the guard are the real ones. Only
//! Telegram is a loopback server.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::super::{board_pass_with, forward, say};
use super::{Accepted, Paths, RunningSession, Seat, Word, relay};
use crate::json::{self, Value};
use crate::telegram::Outbound;
use crate::telegram::desk::Machine;
use crate::telegram::guard::Guard;
use crate::telegram::routing::World;
use crate::telegram::tests::{CHAT, FAKE_TOKEN, Fake, Reply};
use crate::time::Timestamp;

/// 2026-12-27T21:00:00Z.
const AT: i64 = 1_798_405_200;
const PAIR: [&str; 2] = ["lead", "colead"];
const REQUEST: &str = "ae-20261227T205500Z-0000abcd";

/// The journal row of a plain `say`.
fn report(seat: &str, slot: &str, text: &str) -> String {
    crate::chat_line(Timestamp::from_epoch(AT), seat, slot, text)
}

/// The journal row of a line that ae itself writes to the chat.
fn notice(actor: &str, reference: &str, text: &str) -> String {
    crate::tracked::chat_line_for(Timestamp::from_epoch(AT), actor, "", reference, text)
}

/// Any other journal row, with the members `more`.
fn row(actor: &str, action: &str, more: &str) -> String {
    let at = Timestamp::from_epoch(AT);
    format!(r#"{{"ts":"{at}","actor":"{actor}","action":"{action}"{more}}}"#) + "\n"
}

/// The journal row of an answer of the lead to `target`.
fn answer(target: &str, text: &str) -> String {
    let more =
        format!(r#","target":"{target}","ref":"{REQUEST}","actor_slot":"main","summary":"{text}""#);
    row("lead", "reply", &more)
}

/// What the phone does with each message, in order: `silent: <text>` or `rings: <text>`.
fn heard(fake: &Fake) -> Vec<String> {
    fake.requests()
        .iter()
        .filter(|seen| seen.path.ends_with("/sendMessage"))
        .map(|seen| {
            let body = json::parse(&seen.body).unwrap();
            let sound = match body.get("disable_notification") {
                None | Some(Value::Bool(false)) => "rings",
                Some(Value::Bool(true)) => "silent",
                Some(other) => panic!("the Bot API takes a boolean here: {other:?}"),
            };
            format!("{sound}: {}", body.get_str("text").unwrap_or_default())
        })
        .collect()
}

/// A bridge over the sessions of a directory of its own, and the phone.
struct Rig {
    root: PathBuf,
    sessions: Vec<RunningSession>,
    fake: Fake,
    bridges: BTreeMap<PathBuf, Outbound>,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let name = format!("ae-quietreports-{tag}-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        Self {
            root,
            sessions: Vec::new(),
            fake: Fake::start(vec![Reply::ok()]),
            bridges: BTreeMap::new(),
        }
    }

    /// The session `name` runs with the lead pair `pair` and the journal `rows`. The one named
    /// `orch` has the role of the orchestrator.
    fn runs(&mut self, name: &str, pair: [&str; 2], rows: &[String]) {
        let dir = self.root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::store::EVENTS), rows.concat()).unwrap();
        self.sessions.push(RunningSession {
            name: name.to_owned(),
            dir,
            session_id: format!("{name}-id"),
            meta_agent: name == "orch",
            main: Some(pair[0].to_owned()),
            agents: pair.map(str::to_owned).to_vec(),
            pair: pair.map(str::to_owned).to_vec(),
            last_active: None,
        });
    }

    /// One pass of the bridge over every session.
    fn pass(&mut self) {
        let mut err = Vec::new();
        forward(
            &self.fake.api(),
            &self.sessions,
            &relay(),
            &self.root,
            &mut self.bridges,
            &mut err,
        )
        .unwrap();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).ok();
    }
}

/// What the phone does with the journal row `line` when Telegram refuses the first try. The
/// second try comes from the same bridge, or from one that started again.
fn two_tries(tag: &str, line: String, starts_again: bool) -> Vec<String> {
    let mut rig = Rig::new(&format!("{tag}-{starts_again}"));
    rig.runs("orch", PAIR, &[line]);
    rig.fake.script(vec![Reply::json(500, r#"{"ok":false}"#)]);
    rig.pass();
    if starts_again {
        rig.bridges.clear();
    }
    rig.fake.script(vec![Reply::ok()]);
    rig.pass();
    heard(&rig.fake)
}

// ─── without a sound ─────────────────────────────────────────────────────

/// Ruling 2 and the invariant. The third row is the `say` of a pane that states no slot. Wrong
/// implementations caught: a report that rings, a report that is held back, and a rule for the
/// main seat, for the orchestrator or for a row with a slot alone.
#[test]
fn quietreports_a_plain_say_of_each_lead_seat_arrives_whole_and_without_a_sound() {
    let mut rig = Rig::new("say");
    let rows = [
        report("lead", "main", "The nightly build is green."),
        report("colead", "worker.0", "The review is done."),
        report("lead", "", "The tests are done."),
    ];
    rig.runs("orch", PAIR, &rows);
    rig.runs("work", PAIR, &[report("lead", "main", "The docs are out.")]);
    rig.pass();
    assert_eq!(
        heard(&rig.fake),
        [
            "silent: [orch] lead\nThe nightly build is green.",
            "silent: [orch] colead\nThe review is done.",
            "silent: [orch] lead\nThe tests are done.",
            "silent: [work] lead\nThe docs are out.",
        ]
    );
}

/// Rulings 2 and 3 in one pass. Wrong implementations caught: a sound that the first row, the
/// session or the pass decides, and a silent row that makes the next one silent.
#[test]
fn quietreports_each_row_decides_its_own_sound() {
    let mut rig = Rig::new("mixed");
    let rows = [
        report("lead", "main", "one"),
        answer("console:local", "two"),
        report("lead", "main", "three"),
        notice("watchdog", "", "four"),
        report("colead", "worker.0", "five"),
    ];
    rig.runs("orch", PAIR, &rows);
    rig.pass();
    assert_eq!(
        heard(&rig.fake),
        [
            "silent: [orch] lead\none",
            "rings: [orch] lead\ntwo",
            "silent: [orch] lead\nthree",
            "rings: [orch] watchdog\nfour",
            "silent: [orch] colead\nfive",
        ]
    );
}

/// Ruling 4: one `say` stays one row and one message under the present caps.
#[test]
fn quietreports_a_long_say_stays_one_capped_message_without_a_sound() {
    let mut rig = Rig::new("long");
    rig.runs("orch", PAIR, &[report("lead", "main", &"x".repeat(9_000))]);
    rig.pass();
    let messages = heard(&rig.fake);
    assert_eq!(messages.len(), 1, "one message for one row");
    let (sound, text) = messages[0].split_once(": ").unwrap();
    let kept = "x".repeat(crate::state::CHAT_SUMMARY_CAP);
    assert_eq!(text, format!("[orch] lead\n{kept}"));
    assert_eq!(sound, "silent");
}

/// Ruling 4: a retry of a report is silent like its first try, also after a restart of the bridge.
#[test]
fn quietreports_a_report_is_silent_on_every_try() {
    let line = || report("lead", "main", "The night was calm.");
    let tries = [false, true].map(|starts_again| two_tries("say", line(), starts_again));
    let silent = "silent: [orch] lead\nThe night was calm.";
    assert_eq!(tries, [[silent, silent], [silent, silent]]);
}

// ─── with a sound, as before the slice ───────────────────────────────────

/// Ruling 4 for the other class: a retry of an answer rings like its first try.
#[test]
fn quietreports_control_an_answer_rings_on_every_try() {
    let line = || answer("console:local", "Yes, it is out.");
    let tries = [false, true].map(|starts_again| two_tries("answer", line(), starts_again));
    let rings = "rings: [orch] lead\nYes, it is out.";
    assert_eq!(tries, [[rings, rings], [rings, rings]]);
}

/// Ruling 3: every kind of row beside a plain `say` that a session sends to the phone. The answers
/// come from the same seat as a report, so the name of a seat alone proves no report.
#[test]
fn quietreports_control_an_answer_a_question_and_a_line_of_ae_ring() {
    let mut rig = Rig::new("rings");
    let question = |more: &str| {
        let more = format!(r#","target":"lead","ref":"{REQUEST}","summary":"Is it out?"{more}"#);
        row("console:local", "ask", &more)
    };
    let relayed =
        r#","relay_origin":"0199c0de-aaaa-4890-abcd-ef0123456789","relay_mode":"attested""#;
    let receipt = format!("routed to home: Is it out? (uncertain), request {REQUEST}");
    let rows = [
        answer("console:local", "Yes, it is out."),
        answer("telegram:42", "Yes, since noon."),
        notice("ae:relay", REQUEST, "reply fd5bf0 from lead: It is out."),
        notice("ae:relay", REQUEST, &receipt),
        notice("watchdog", REQUEST, "lead waits at a prompt."),
        notice("ae:dead-lead", "", "home has no working lead."),
        question(""),
        question(relayed),
    ];
    rig.runs("work", PAIR, &rows);
    rig.pass();
    let receipt = format!("rings: [work] ae:relay\n{receipt}");
    assert_eq!(
        heard(&rig.fake),
        [
            "rings: [work] lead\nYes, it is out.",
            "rings: [work] lead\nYes, since noon.",
            "rings: [work] ae:relay\nreply fd5bf0 from lead: It is out.",
            receipt.as_str(),
            "rings: [work] watchdog\nlead waits at a prompt.",
            "rings: [work] ae:dead-lead\nhome has no working lead.",
            "rings: [work] human:chat\nIs it out?",
            "rings: [work] ae/orchestrator\nIs it out?",
        ]
    );
}

/// Ruling 5. A plain `say` names no request and no addressee. A row of a seat that names one can be
/// an answer. A seat from before ae reserved the name `watchdog` signs like an alarm of ae.
#[test]
fn quietreports_control_a_row_that_does_not_prove_a_plain_say_rings() {
    let mut rig = Rig::new("unproven");
    let request =
        format!(r#","ref":"{REQUEST}","actor_slot":"main","summary":"About your question.""#);
    let addressee = r#","target":"console:local","actor_slot":"main","summary":"For you.""#;
    let rows = [
        row("lead", "chat", &request),
        row("lead", "chat", addressee),
    ];
    rig.runs("work", PAIR, &rows);
    let alarm = [notice("watchdog", "", "colead is dead.")];
    rig.runs("old", ["watchdog", "colead"], &alarm);
    rig.pass();
    assert_eq!(
        heard(&rig.fake),
        [
            "rings: [work] lead\nAbout your question.",
            "rings: [work] lead\nFor you.",
            "rings: [old] watchdog\ncolead is dead.",
        ]
    );
}

/// The running sessions, of which the first is the proven orchestrator.
struct Proven(Vec<RunningSession>);

impl World for Proven {
    fn running(&self) -> Vec<RunningSession> {
        self.0.clone()
    }

    fn seat(&self) -> Seat {
        Seat::Held {
            name: self.0[0].name.clone(),
            dir: self.0[0].dir.clone(),
        }
    }
}

/// Ruling 3: a decision message. The new board message before it keeps its sound too, because a
/// report is the one silent message.
#[test]
fn quietreports_control_a_decision_message_and_a_new_board_ring() {
    let mut rig = Rig::new("decision");
    rig.runs("orch", PAIR, &[]);
    let board = "ae-desk 1\nupdated 2026-12-27T21:00:00Z\nD33\tDeploy now? 1) yes 2) no\n";
    std::fs::write(rig.sessions[0].dir.join("desk-record"), board).unwrap();
    let world = Proven(rig.sessions.clone());
    let mut machine = Machine::new(rig.root.clone());
    let mut err = Vec::new();
    board_pass_with(&rig.fake.api(), &world, None, &mut machine, AT, &mut err);
    let messages = heard(&rig.fake);
    assert_eq!(messages.len(), 2, "board, then decision: {messages:?}");
    assert!(messages[0].starts_with("rings: "), "{messages:?}");
    let decision = "rings: [orch] lead Decision D33\nDeploy now?";
    assert!(messages[1].starts_with(decision), "{messages:?}");
}

/// Ruling 3: a command answer is a plain word of the inbound half. The answer to a tap on a
/// decision command, a give-up and "was not passed on" are its confirmed word.
#[test]
fn quietreports_control_both_words_of_the_bridge_ring() {
    let fake = Fake::start(vec![Reply::ok()]);
    let api = fake.api();
    let (sender, accepted) = std::sync::mpsc::channel();
    let confirmed = Word::SayAndConfirm("Your message was not passed on.".to_owned(), sender);
    let mut err = Vec::new();
    for word in [Word::Say("Running sessions: 2".to_owned()), confirmed] {
        say(&api, word, &mut err).unwrap();
    }
    assert_eq!(accepted.recv(), Ok(Accepted::Yes));
    assert_eq!(
        heard(&fake),
        [
            "rings: Running sessions: 2",
            "rings: Your message was not passed on.",
        ]
    );
}

/// Ruling 3: the guard sends its outage notices by itself. Here it owes one for a question that it
/// could not book, and one for a record that nobody could read for half an hour.
#[test]
fn quietreports_control_the_outage_notices_of_the_guard_ring() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = Rig::new("guard");
    let paths = Paths::under(&rig.root);
    let token = rig.root.join("token");
    std::fs::write(&token, FAKE_TOKEN).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let config = format!(
        "[telegram]\nenabled = true\ntoken_file = \"{}\"\nchat_id = \"{CHAT}\"\n",
        token.display()
    );
    std::fs::write(&paths.config, config).unwrap();
    std::fs::create_dir_all(paths.state()).unwrap();
    std::fs::write(paths.state().join("bridgeguard.json"), "damaged").unwrap();

    let api = rig.fake.api();
    api.unbooked.store(1, std::sync::atomic::Ordering::Relaxed);
    let mut guard = Guard::default();
    for awake in [0, 1_860] {
        let clock = (AT + awake, AT - 3_600, awake);
        guard.tick(&paths, &rig.sessions, &api, clock);
    }
    let messages = heard(&rig.fake);
    assert_eq!(messages.len(), 2, "one notice of each kind: {messages:?}");
    let loud = messages.iter().all(|text| text.starts_with("rings: "));
    assert!(loud, "{messages:?}");
}
