//! A copy that a human confirms after the reseat read where the seat works and
//! before the kill: the stop records it and stops nothing.
#![allow(
    clippy::disallowed_methods,
    reason = "the tests look for their own scratch files"
)]

use super::{
    Caller, Carried, CauseClass, Parsed, Record, Route, Stop, StopPolicy, Target, resume_fell_back,
    seed_file, stop_running_tool,
};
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
        no_slim: false,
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
        let ended = stop_running_tool(
            &dir,
            &target,
            locked,
            &parsed,
            &mut last_word,
            &mut err,
            None,
        )
        .expect("a stream");
        assert!(matches!(ended, Stop::Refused(CauseClass::Other)));
        (String::from_utf8(err).expect("words"), asked)
    };

    // A strict record full of other launches has no room for the copy: the
    // running tool is the one proof of it, so nothing is stopped.
    let marker = crate::run::must_resume_marker(&dir, "main");
    let full = (0..6).fold(String::new(), |held, at| {
        held + &format!("{OLD} eeeeeeee-eeee-4eee-8eee-{at:012}\n")
    });
    crate::store::publish_private(&marker, full.as_bytes()).expect("a full record");
    let (said, asked) = stop(&locked);
    assert!(
        said.contains(NEW) && said.contains("could not prove or record it") && asked == 0,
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

#[test]
fn a_stop_of_the_session_records_the_copy_first_and_names_one_it_cannot_record() {
    let seat = Seat::new("forksettle");
    let dir = seat.tmux.path("state");
    let pane = &seat.tmux.pane;
    seat.tmux
        .must(&["set-option", "-p", "-t", pane, "@ae_slot", "main"]);
    let settle = || {
        let mut err = Vec::new();
        crate::lifecycle::settle_seats(&dir, &seat.tmux.server, "current", &mut err)
            .expect("a stream");
        String::from_utf8(err).expect("words")
    };
    seat.works_in(OLD);
    assert_eq!(settle(), "", "the recorded one needs no word");

    // No room for the copy: the stop goes on, and says what its next start opens.
    seat.works_in(NEW);
    let marker = crate::run::must_resume_marker(&dir, "main");
    let full = (0..6).fold(String::new(), |held, at| {
        held + &format!("{OLD} eeeeeeee-eeee-4eee-8eee-{at:012}\n")
    });
    crate::store::publish_private(&marker, full.as_bytes()).expect("a full record");
    let said = settle();
    assert!(
        said.contains(NEW) && said.contains("could not record") && seat.records(OLD),
        "{said}"
    );

    std::fs::remove_file(&marker).expect("room again");
    assert_eq!(settle(), "");
    assert!(seat.records(NEW) && seat.lives());
}

#[test]
fn a_copy_recorded_late_gets_no_seed_and_a_resume_that_fell_back_does() {
    const FRESH: &str = "55555555-5555-4555-8555-555555555555";
    let seat = Seat::new("forkseed");
    let dir = seat.tmux.path("state");
    let target = Target {
        agent: "lead".to_owned(),
        slot: "main".to_owned(),
        pane: seat.tmux.pane.clone(),
        server: seat.tmux.server.clone(),
    };
    let caller = Caller::default();
    let pack = seed_file(&dir, "lead");
    let ask = || {
        let mut at = Record {
            caller: &caller,
            now: crate::time::Timestamp::from_epoch(0),
            from: "old",
            to: "new",
            prior: OLD,
            carry: Carried::Kept,
            from_store: String::new(),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let kept = Some(" of the same tool");
        let fell = resume_fell_back(
            &dir,
            &target,
            Some("pack"),
            &mut at,
            kept,
            &mut out,
            &mut err,
        )
        .expect("a stream");
        (fell, String::from_utf8(out).expect("words"))
    };

    // The watchdog recorded the copy after the report had looked in vain.
    seat.works_in(NEW);
    crate::forkid::settle_pane(&dir, &target.server, &target.pane, "main");
    assert!(seat.records(NEW));
    let (fell, said) = ask();
    assert!(!fell && !said.contains("fell back"), "{said}");
    assert!(!pack.exists(), "a copy remembers it all");

    // The start itself gave the old one up: no strict line of the new one.
    let meta = crate::meta::read_bytes(&dir).expect("the meta");
    let meta = String::from_utf8(meta).expect("text").replace(NEW, FRESH);
    crate::store::publish_private(&dir.join("meta"), meta.as_bytes()).expect("a fallback");
    let (fell, said) = ask();
    assert!(fell && said.contains("resume fell back"), "{said}");
    assert!(pack.exists());
}

#[test]
fn a_reseat_waits_for_the_first_conversation_row_after_clear() {
    const FRESH: &str = "66666666-6666-4666-8666-666666666666";
    let seat = Seat::new("forkclear");
    let dir = seat.tmux.path("state");
    let target = Target {
        agent: "lead".to_owned(),
        slot: "main".to_owned(),
        pane: seat.tmux.pane.clone(),
        server: seat.tmux.server.clone(),
    };
    let parsed = Parsed {
        no_slim: false,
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
    let locked = crate::meta::read_bytes(&dir).expect("the meta");
    seat.works_in(FRESH);
    let attempt = || {
        let mut err = Vec::new();
        let mut asked = 0;
        let mut refuse_kill = || {
            asked += 1;
            false
        };
        let ended = stop_running_tool(
            &dir,
            &target,
            &locked,
            &parsed,
            &mut refuse_kill,
            &mut err,
            None,
        )
        .expect("a stream");
        assert!(matches!(ended, Stop::Refused(CauseClass::Other)));
        assert!(seat.records(OLD) && seat.lives());
        assert!(!crate::run::must_resume_marker(&dir, "main").exists());
        (String::from_utf8(err).expect("words"), asked)
    };
    let held = || {
        let (said, asked) = attempt();
        assert_eq!(asked, 0, "{said}");
        assert!(
            said.contains(FRESH)
                && said.contains("could not prove or record it")
                && said.contains("nothing was stopped")
                && said.contains("in a few seconds"),
            "{said}"
        );
        assert!(!said.contains("a copy of the one it recorded"), "{said}");
    };

    let file = seat.file(FRESH);
    assert!(!file.exists());
    held();
    // Bookkeeping alone says nothing, even when it names the predecessor.
    let prelude = format!(
        r#"{{"type":"derived-from","sessions":[{{"id":"{OLD}","via":"clear"}}]}}
"#
    );
    crate::store::publish_private(&file, prelude.as_bytes()).expect("metadata only");
    held();
    let ready = format!("{prelude}{{\"type\":\"user\",\"sessionId\":\"{FRESH}\"}}\n");
    crate::store::publish_private(&file, ready.as_bytes()).expect("first own row");
    let (said, asked) = attempt();
    assert_eq!(asked, 1, "the caller alone prevents the stop: {said}");
    assert!(
        said.contains(FRESH) && said.contains("no copy of the recorded one"),
        "{said}"
    );
    assert!(!said.contains("nothing was stopped"), "{said}");
}

#[test]
fn a_live_record_in_a_blank_pane_is_not_yet_a_report_of_a_resume() {
    let seat = Seat::new("forkblank");
    let dir = seat.tmux.path("state");
    let target = Target {
        agent: "lead".to_owned(),
        slot: "main".to_owned(),
        pane: seat.tmux.pane.clone(),
        server: seat.tmux.server.clone(),
    };
    seat.works_in(NEW);
    assert_eq!(
        crate::seat_relaunch::opened(&dir, &target, crate::tool::ToolKind::Claude, Some(OLD)),
        Some(crate::forkid::Opened::Unchecked)
    );
    assert!(seat.records(OLD));
    assert_eq!(
        crate::forkid::settle_pane(&dir, &target.server, &target.pane, "main"),
        crate::forkid::Verdict::Moved(NEW.to_owned())
    );
}
