//! Frozen P1 oracle from the design, with T1–T5. Each row crosses five screen observations.
//! The first letter names the state, the second the source. ! means conflict and > the second verdict.
use super::{
    Class, FileFact, Memory, Phase, Record, Screen, Source, State, Turn, Verdict, decide, parse,
};

const SESSION: &str = "87654320-aaaa-4111-8aaa-aaaaaaaaaaaa";
const TURN: &str = "11111111-bbbb-4222-8bbb-bbbbbbbbbbbb";
const OTHER: &str = "22222222-cccc-4333-8ccc-cccccccccccc";
const START: &str = "33333333-dddd-4444-8ddd-dddddddddddd";
const AT: u64 = 1_800_000_000_000;

fn record(phase: Phase, class: Class) -> Record {
    Record {
        n: 9,
        pid: 321,
        session: SESSION.into(),
        prompt: TURN.into(),
        phase,
        class,
        at: AT,
    }
}

fn file(turn: Turn) -> FileFact {
    FileFact {
        turn,
        prompt: TURN.into(),
        row_at: AT + 1,
        grown_at: AT + 2,
        class: Class::None,
    }
}

fn verdict(code: &str, conflict: bool, counted: bool) -> Verdict {
    let (state, source, class) = match code {
        "Rh" => (State::Running, Source::Hook, Class::None),
        "Eh" => (State::Ended, Source::Hook, Class::None),
        "Fh" => (State::Failed, Source::Hook, Class::Limit),
        "Ah" => (State::Asks, Source::Hook, Class::Question),
        "Rf" => (State::Running, Source::File, Class::None),
        "Ef" => (State::Ended, Source::File, Class::None),
        "Ff" => (State::Failed, Source::File, Class::None),
        "Rs" => (State::Running, Source::Screen, Class::None),
        "Es" => (State::Ended, Source::Screen, Class::None),
        "Fs" => (State::Failed, Source::Screen, Class::None),
        "As" => (State::Asks, Source::Screen, Class::None),
        "?" => (State::Unknown, Source::None, Class::None),
        _ => panic!("missing verdict {code}"),
    };
    Verdict {
        state,
        source,
        class,
        conflict,
        counted,
    }
}

#[test]
fn hookstate165_every_cell_of_the_three_sources() {
    use Screen::{Asks, Busy, Failed, Idle, Unknown};
    let running = Some(record(Phase::Running, Class::None));
    let ended = Some(record(Phase::Ended, Class::None));
    let failed = Some(record(Phase::Failed, Class::Limit));
    let asks = Some(record(Phase::Asks, Class::Question));
    let cases = [
        (&running, "-", "Rh Rh!>Es Rh!>Fs As Rh"),
        (&running, "R", "Rh Rh! Rh! As Rh"),
        (&running, "E", "Rh Ef! Ef! As Rh!>Ef"),
        (&running, "F", "Rh Ff! Ff! As Rh!>Ff"),
        (&ended, "-RE", "Eh!>Rs Eh Eh! As Eh"),
        (&ended, "F", "Eh!>Rs Eh! Eh! As Eh!"),
        (&failed, "-RF", "Fh!>Rs Fh Fh As Fh"),
        (&failed, "E", "Fh!>Rs Fh! Fh! As Fh!"),
        (&asks, "-R", "Ah!>Rs Ah!>Es Ah!>Fs Ah Ah"),
        (&asks, "EF", "Ah!>Rs Ah!>Es Ah!>Fs Ah Ah!"),
        (&None, "-", "Rs Es Fs As ?"),
        (&None, "R", "Rf Rf!>Es Rf!>Fs As Rf"),
        (&None, "E", "Ef!>Rs Ef Ef! As Ef"),
        (&None, "F", "Ff!>Rs Ff Ff As Ff"),
    ];
    let screens = [Busy, Idle, Failed, Asks, Unknown];
    let mut total = 0;
    for (hook, turns, row) in cases {
        for word in turns.chars() {
            let fact = match word {
                'R' => Some(file(Turn::Running)),
                'E' => Some(file(Turn::Ended)),
                'F' => Some(file(Turn::Failed)),
                '-' => None,
                _ => panic!("bad file {word}"),
            };
            for (screen, cell) in screens.into_iter().zip(row.split_whitespace()) {
                let mut memory = Memory::default();
                let (h, f) = (hook.as_ref(), fact.as_ref());
                let mut see = || decide(START, h, f, screen, AT + 3000, &mut memory);
                let (first, next) = cell.split_once('>').unwrap_or((cell, cell));
                let conflict = first.ends_with('!');
                let first = first.trim_end_matches('!');
                let next = next.trim_end_matches('!');
                let tag = format!("{hook:?} {word} {screen:?}");
                assert_eq!(see(), verdict(first, conflict, true), "{tag}: first");
                let changed = first != next;
                assert_eq!(see(), verdict(next, conflict, changed), "{tag}: second");
                assert_eq!(see(), verdict(next, conflict, false), "{tag}: settled");
                total += 1;
            }
        }
    }
    assert_eq!(total, 100);
    for (phase, code) in [
        (Phase::Compacting, "Rh"),
        (Phase::Interrupted, "Eh"),
        (Phase::Refused, "Eh"),
        (Phase::Gone, "Es"),
    ] {
        let hook = record(phase, Class::None);
        let mut memory = Memory::default();
        let got = decide(START, Some(&hook), None, Idle, AT + 3000, &mut memory);
        assert_eq!(got, verdict(code, phase == Phase::Compacting, true));
    }
}

#[test]
fn hookstate165_a_change_of_any_key_starts_a_new_pair() {
    use Phase::{Asks, Ended};
    use Screen::{Busy, Idle};
    use Turn::{Ended as End, Failed as Fail};
    let mut memory = Memory::default();
    let end = &record(Ended, Class::None);
    let ask = &record(Asks, Class::Question);
    let mut see = |launch: &str, prompt: &str, hook: &Record, turn, screen| {
        let mut h = hook.clone();
        h.prompt = prompt.into();
        let mut f = file(turn);
        f.prompt = prompt.into();
        decide(launch, Some(&h), Some(&f), screen, AT + 3000, &mut memory)
    };
    for (launch, prompt, phase, turn, screen, first, second) in [
        (START, TURN, end, End, Busy, "Eh", "Rs"),
        (OTHER, TURN, end, End, Busy, "Eh", "Rs"),
        (OTHER, SESSION, end, End, Busy, "Eh", "Rs"),
        (OTHER, SESSION, ask, End, Busy, "Ah", "Rs"),
        (OTHER, SESSION, ask, Fail, Busy, "Ah", "Rs"),
        (OTHER, SESSION, ask, Fail, Idle, "Ah", "Es"),
    ] {
        let mut next = || see(launch, prompt, phase, turn, screen);
        assert_eq!(next(), verdict(first, true, true));
        assert_eq!(next(), verdict(second, true, true));
    }
}

#[test]
fn hookstate165_file_time_only_supersedes_a_different_turn() {
    let hook = record(Phase::Ended, Class::None);
    let mut row = file(Turn::Running);
    row.prompt = OTHER.into();
    let mut memory = Memory::default();
    let h = Some(&hook);
    let s = Screen::Busy;
    let mut see = |row: &FileFact| decide(START, h, Some(row), s, AT + 3000, &mut memory);
    row.row_at = AT - 1;
    assert_eq!(see(&row), verdict("Eh", true, true));
    row.row_at = AT + 1;
    assert_eq!(see(&row), verdict("Rf", true, true));
    assert_eq!(see(&row), verdict("Rf", true, false));
}

#[test]
fn hookstate165_a_question_and_a_stalled_file_have_different_clocks() {
    use Screen::{Asks, Busy, Idle, Unknown};
    let ask = record(Phase::Asks, Class::Question);
    let mut last = file(Turn::Ended);
    let mut memory = Memory::default();
    let mut see = |h: &Record, f: Option<&FileFact>, s, age: u64| {
        decide(START, Some(h), f, s, AT + age, &mut memory)
    };
    assert_eq!(see(&ask, None, Busy, 1999), verdict("Rs", false, true));
    assert_eq!(see(&ask, None, Asks, 0), verdict("Ah", false, true));
    assert_eq!(see(&ask, None, Busy, 2000), verdict("Ah", true, true));
    for row in [None, Some(&last)] {
        assert_eq!(
            see(&ask, row, Unknown, 599_999),
            verdict("Ah", row.is_some(), true)
        );
        assert_eq!(see(&ask, row, Unknown, 600_000), verdict("?", true, true));
    }
    let busy = record(Phase::Running, Class::None);
    last.turn = Turn::Running;
    last.grown_at = AT + 40_000;
    let row = Some(&last);
    assert_eq!(see(&busy, row, Idle, 639_999), verdict("Rh", true, true));
    assert_eq!(see(&busy, row, Idle, 640_000), verdict("Es", true, true));
}

#[test]
fn hookstate165_only_the_closed_record_vocabulary_crosses_the_boundary() {
    let json = format!(
        r#"{{"v":1,"n":9,"pid":321,"session":"{SESSION}","prompt":"{TURN}","phase":"running","class":"","at":{AT}}}"#
    );
    for (phase, word, kind, label) in [
        (Phase::Running, "running", Class::None, ""),
        (Phase::Compacting, "compacting", Class::None, ""),
        (Phase::Ended, "ended", Class::None, ""),
        (Phase::Interrupted, "interrupted", Class::None, ""),
        (Phase::Refused, "refused", Class::None, ""),
        (Phase::Failed, "failed", Class::Limit, "limit"),
        (Phase::Failed, "failed", Class::Login, "login"),
        (Phase::Failed, "failed", Class::Api, "api"),
        (Phase::Asks, "asks", Class::Permission, "permission"),
        (Phase::Asks, "asks", Class::Question, "question"),
        (Phase::Gone, "gone", Class::None, ""),
    ] {
        let bytes = json
            .replace("running", word)
            .replace(r#""class":"""#, &format!(r#""class":"{label}""#));
        let expected = Some(record(phase, kind));
        assert_eq!(parse(bytes.as_bytes()), expected, "{bytes}");
    }
    assert!(parse(json.replace(TURN, "").as_bytes()).is_some());
    let mut padded = json.as_bytes().to_vec();
    padded.resize(512, b' ');
    assert!(parse(&padded).is_some());
    padded.push(b' ');
    assert!(parse(&padded).is_none());
    padded[1] = 0xff;
    assert!(parse(&padded[..json.len()]).is_none());
    for (from, to) in [
        (r#""v":1"#, r#""v":2"#),
        (r#""n":9,"#, ""),
        ("321", "0"),
        ("321", "4294967296"),
        ("321", "321.1"),
        ("321", r#""321""#),
        ("321", r#"321,"pid":321"#),
        ("321", r#"321,"tool_input":"secret""#),
        (TURN, "not-an-id"),
        (SESSION, ""),
        ("running", "arbitrary text"),
        ("running", "failed"),
        ("running", "asks"),
        (r#""class":"""#, r#""class":"login""#),
        ("1800000000000", "-1"),
        ("}", "}{}"),
    ] {
        let bad = json.replace(from, to);
        assert!(parse(bad.as_bytes()).is_none(), "{bad}");
    }
}

#[test]
fn hookstate165_codex_only_a_failed_file_verdict_carries_its_class() {
    for class in [Class::Limit, Class::Login, Class::Api] {
        let mut fact = file(Turn::Failed);
        fact.class = class;
        let mut memory = Memory::default();
        for (screen, state, source, expected) in [
            (Screen::Idle, State::Failed, Source::File, class),
            (Screen::Asks, State::Asks, Source::Screen, Class::None),
            (Screen::Busy, State::Failed, Source::File, class),
            (Screen::Busy, State::Running, Source::Screen, Class::None),
        ] {
            let got = decide(START, None, Some(&fact), screen, AT + 9, &mut memory);
            assert_eq!(
                (got.state, got.source, got.class),
                (state, source, expected)
            );
        }
    }
}
