//! A copy that a human confirms after the reseat read where the seat works and
//! before the kill: the stop records it and stops nothing.
use super::{CauseClass, Parsed, Route, Stop, StopPolicy, Target, stop_running_tool};
use crate::forkid::pane_spec::{NEW, OLD, Seat};

#[test]
fn a_copy_that_appears_right_before_the_kill_refuses_once_with_nothing_stopped() {
    let seat = Seat::new("forkrace");
    let dir = seat.tmux.path("state");
    let target = Target {
        agent: "lead".to_owned(),
        slot: "main".to_owned(),
        pane: seat.tmux.pane.clone(),
        server: seat.tmux.server.clone(),
    };
    // The empty pane proves no idle box, so the hand's flag carries the frame:
    // the flag never carries a conversation.
    let parsed = Parsed {
        session: "current".to_owned(),
        agent: "lead".to_owned(),
        profile: "other".to_owned(),
        client: None,
        tier: None,
        implicit: false,
        stop: StopPolicy::Unknown,
        route: Route::Manual,
        bound: None,
        long_limit: None,
        expect: None,
        ended: std::cell::RefCell::default(),
    };
    // The records as the reseat read them, then the copy.
    let mut locked = crate::meta::read_bytes(&dir).expect("the meta");
    seat.works_in(NEW);
    assert!(seat.records(OLD));
    let mut asked = 0;
    let mut stop = |locked: &[u8]| {
        let mut err = Vec::new();
        let mut last_word = || {
            asked += 1;
            false
        };
        let ended = stop_running_tool(&dir, &target, locked, &parsed, &mut last_word, &mut err)
            .expect("a stream");
        assert!(matches!(ended, Stop::Refused(CauseClass::Other)));
        (String::from_utf8(err).expect("words"), asked)
    };

    // A strict record full of other launches has no room for the copy: the
    // running tool is the one proof of it, so nothing is stopped.
    let marker = crate::run::must_resume_marker(&dir, "main");
    let full: String = (0..6)
        .map(|at| format!("{OLD} eeeeeeee-eeee-4eee-8eee-{at:012}\n"))
        .collect();
    crate::store::publish_private(&marker, full.as_bytes()).expect("a full record");
    let (said, asked) = stop(&locked);
    assert!(
        said.contains(NEW) && said.contains("could not record") && asked == 0,
        "{said}"
    );
    assert!(seat.records(OLD) && seat.lives());
    std::fs::remove_file(&marker).expect("room again");

    let (said, asked) = stop(&locked);
    assert!(
        said.contains(NEW) && said.contains("nothing was stopped"),
        "{said}"
    );
    assert_eq!(asked, 0, "before the caller spends its last word");
    assert!(seat.records(NEW));
    assert!(seat.lives());

    // The same records once more, as if the watchdog had won the copy: the live
    // id is the recorded one now, and the caller still prepared the old one.
    let (said, asked) = stop(&locked);
    assert!(
        said.contains(NEW) && said.contains("nothing was stopped") && asked == 0,
        "{said}"
    );
    assert!(seat.lives());

    // The next call reads the records again and reaches the caller's last
    // word, which refuses here.
    locked = crate::meta::read_bytes(&dir).expect("the meta");
    let (said, asked) = stop(&locked);
    assert_eq!((said.as_str(), asked), ("", 1));
    assert!(seat.lives());
}
