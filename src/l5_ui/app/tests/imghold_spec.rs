//! Acceptance case: a send held back for the image of its draft says why, also
//! in a chat that is scrolled back (h42b).
//!
//! The person reads older turns, writes, presses `^V` and at once Enter. The
//! line about the send that came too early is the newest row of the chat. A
//! chat that stays scrolled back hides it, and the Enter seems to do nothing.

use super::*;

#[test]
fn a_send_held_back_in_a_scrolled_chat_shows_its_reason() {
    let root = Root::new("image-hold-scrolled");
    let (mut app, _reader) = housed(&root);
    let Answer::View(mut read) = view("api", ID, 1, "") else {
        unreachable!()
    };
    read.lane.items = (0..60)
        .map(|at| said(&format!("entry{at:03}"), at))
        .collect();
    app.answer(Answer::View(read));
    let at = writing(&mut app);
    assert_eq!(app.compose(Key::Text(b"look".to_vec()), at), Some(()));
    // Nothing answers this read: it runs until the end of the test.
    let writer = app.writer.as_ref().unwrap();
    let (_answer, pending) = std::sync::mpsc::channel();
    app.clipboard = Some(((writer.key(), writer.entry), pending));
    let drawn = framed(&mut app);
    assert!(drawn.contains("entry059"), "setup: at the end:\n{drawn}");
    let press = |app: &mut App, key: Key| {
        let open = take_keys(app, vec![(key, Instant::now())]);
        assert!(open.is_some(), "the app stays open");
    };
    press(&mut app, Key::PageUp);
    let drawn = framed(&mut app);
    assert!(!drawn.contains("entry059"), "setup: scrolled:\n{drawn}");

    press(&mut app, Key::Enter);
    assert!(app.queued.is_empty(), "nothing is sent");
    assert_eq!(drafted(&app), "look", "the draft stays");
    let drawn = framed(&mut app);
    assert!(
        drawn.contains("the clipboard image is still being read"),
        "the reason shows:\n{drawn}"
    );
}
