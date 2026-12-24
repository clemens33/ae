//! The words of the verb and the strict record it stages.

use super::*;

const UUID: &str = "11111111-1111-4111-8111-111111111111";

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn ask(session: &str, agent: Option<&str>, expect: Option<&str>) -> Ask {
    Ask {
        session: session.to_owned(),
        agent: agent.map(str::to_owned),
        expect: expect.map(str::to_owned),
    }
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
        assert_eq!(parse(&words(tail)), Some(asked), "{tail:?}");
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

#[test]
fn a_seat_is_refused_and_every_pane_that_is_no_seat_is_the_human() {
    let root = std::env::temp_dir().join("ae-refresh-no-such-root");
    let actor = |seen: Seen| match caller(&root, seen) {
        Ok(caller) => Ok(caller.actor()),
        Err(refused) => Err(refused.why),
    };
    let pane = |slot: Option<&str>| {
        let viewer = ObservedViewer {
            slot: slot.map(str::to_owned),
            ..ObservedViewer::default()
        };
        actor(Ok(Some((viewer, ServerId::Ambient))))
    };
    assert_eq!(actor(Ok(None)), Ok("human"), "outside tmux");
    assert_eq!(pane(None), Ok("human"));
    assert_eq!(pane(Some("")), Ok("human"));
    assert_eq!(pane(Some("main")), Err(Refusal::Caller));
    assert_eq!(actor(Err("no answer")), Err(Refusal::Caller));
}
