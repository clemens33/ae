//! Acceptance cases: `^V` holds back the line behind it in the same terminal
//! read (h42b).
//!
//! A surface starts the clipboard read only after the input took every key of
//! one terminal read. So the input itself must see that `^V` came before the
//! Enter. The cases with a running read are end to end, in
//! `tests/it/imgpaste_spec/pastesend_spec.rs`.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::input::{Effect, Input, Reading};
use super::target::Target;

/// The owner's input of a lead pair. `quota` is another running session, and an
/// orchestrator is proven, so words about `quota` can be redirected.
fn owner() -> Input {
    let mut input = Input::new(vec!["lead".to_owned(), "colead".to_owned()]);
    input.set_target(Target::Session("superset".to_owned()));
    input.set_running(Some(vec!["superset".to_owned(), "quota".to_owned()]));
    input.set_redirect(true);
    let _ = input.tick(Reading::Owner, Instant::now());
    input
}

/// One terminal read, later than every read before it.
fn read(input: &mut Input, bytes: &[u8]) -> Vec<Effect> {
    sleep(Duration::from_millis(2));
    input.chunk(bytes, Instant::now())
}

/// The clipboard is read, one line says why nothing else happened, and the
/// draft is still `draft`.
fn held(input: &Input, effects: &[Effect], draft: &str) {
    let [Effect::ImagePaste, Effect::Print(said)] = effects else {
        panic!("{draft}: {effects:?}");
    };
    assert!(
        said.contains("the clipboard image is still being read"),
        "{draft}: {said}"
    );
    assert_eq!(input.draft(), draft, "the draft stays");
}

/// Red at `console/input.rs:2178`: the composer gives up its line for each Enter.
#[test]
fn a_line_behind_the_paste_in_one_read_stays_in_the_draft() {
    for line in ["look here", "@colead look", "/board", "/more 1", "!ls"] {
        let mut input = owner();
        let effects = read(&mut input, format!("{line}\x16\r").as_bytes());
        held(&input, &effects, line);
    }
}

/// Red at `console/input.rs:1830`: the redirect takes the line on its own way.
#[test]
fn an_armed_redirect_behind_the_paste_in_one_read_stays_in_the_draft() {
    let mut input = owner();
    let line = "ask quota now";
    let warned = read(&mut input, format!("{line}\r").as_bytes());
    assert!(
        matches!(warned.as_slice(), [Effect::Print(said)] if said.contains("quota")),
        "SETUP: the redirect is armed: {warned:?}"
    );
    let effects = read(&mut input, b"\x16\x1bo");
    held(&input, &effects, line);
}

/// Green before the repair: an Enter before `^V` sends its line, because that
/// image belongs to the next draft.
#[test]
fn a_line_before_the_paste_in_one_read_is_sent() {
    let mut input = owner();
    let effects = read(&mut input, b"look here\r\x16");
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::Ask { body, .. }, Effect::ImagePaste] if body == "look here"
        ),
        "{effects:?}"
    );
    assert_eq!(input.draft(), "");
}
