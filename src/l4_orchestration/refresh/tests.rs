//! The words of the verb and the strict record it stages.

use super::*;

const UUID: &str = "11111111-1111-4111-8111-111111111111";

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn ask(session: &str, agent: Option<&str>, expect: Option<&str>) -> Option<Ask> {
    Some(Ask {
        session: session.to_owned(),
        agent: agent.map(str::to_owned),
        expect: expect.map(str::to_owned),
    })
}

#[test]
fn the_verb_takes_one_session_one_seat_and_one_uuid() {
    for (tail, asked) in [
        (&["s"][..], ask("s", None, None)),
        (&["s", "lead"], ask("s", Some("lead"), None)),
        (&["s", "--expect-uuid", UUID], ask("s", None, Some(UUID))),
        (
            &["--expect-uuid", UUID, "s", "w"],
            ask("s", Some("w"), Some(UUID)),
        ),
    ] {
        assert_eq!(parse(&words(tail)), asked, "{tail:?}");
    }
    for tail in [
        &[][..],
        &[""],
        &["s", "a", "b"],
        &["s", "--force"],
        &["-f", "s"],
        &["s", "--expect-uuid"],
        &["s", "--expect-uuid", "no-uuid"],
        &["s", "--expect-uuid", UUID, "--expect-uuid", UUID],
        &["--expect-uuid", UUID],
    ] {
        assert_eq!(parse(&words(tail)), None, "{tail:?}");
    }
}
