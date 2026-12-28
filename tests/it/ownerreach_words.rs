// Frozen ownerreach addendum. Include it inside `mod desklive_nudge` of
// tests/it/orchexec_charter_spec.rs, because that module owns the fixture.
//
// Oracle: ruling A3 of 28 December 2026: "question of the owner, unanswered since ...". One question
// of the owner stayed open for five days, because the orchestrator read only its id, in a line that
// ends "when it suits you".
//
// The test reads the whole submitted turn and does not pin the line that carries the words. The
// tests of this module pin the exact "Desk stale:" line, so a line of its own leaves them as they are.
//
// RED on `59d56f319`: the turn holds the id and none of these words.

/// Kills: a question of the owner that is only an id in a list, words without the time, and words
/// that count a question the seat has answered.
#[test]
fn desklive_nudge_says_since_when_a_question_of_the_owner_is_unanswered() {
    let answered = "ae-20261121T084012Z-00000002";
    let fixture = Fixture::new("desk-owner-words");
    fixture.board(-700);
    fixture.owner_ask(-600, answered);
    let reply = format!(r#","ref":"{answered}","target":"console:local""#);
    fixture.event(-500, "reply", &reply);
    fixture.owner_ask(-400, REF);
    let line = fixture.stale_receipt("desk-owner-words");
    assert!(line.contains(REF), "SETUP: one question is open: {line}");
    assert!(!line.contains(answered), "SETUP: one is answered: {line}");

    let turn = fixture.receipt().to_ascii_lowercase();
    assert_eq!(turn.matches("question of the owner").count(), 1, "{turn}");
    let Some((_, since)) = turn.split_once("unanswered since ") else {
        panic!("it says since when: {turn}");
    };
    let mut time = since.chars().take(24);
    assert!(time.any(|c| c.is_ascii_digit()), "a time follows: {turn}");
}
