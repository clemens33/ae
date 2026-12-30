//! Frozen acceptance for appneeds: at every size the app says that an agent
//! needs the human and which key goes there, how a dead agent comes back, since
//! when a session is stopped, and which clock it shows once tmux is gone.
//!
//! Every test drives the app through its answers, its keys and its frames, and
//! none names an API the slice adds, so each compiles before and after it. The
//! expected words and numbers are those of the contract. The fleet comes from
//! the production fold ([`Reader::fold`]); only the needs, which the fold reads
//! from journals, are set by hand, as the other app specs set them.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "frozen acceptance owns scratch state roots and terminal buffers"
)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::orchhead_spec::{self, Mix, bytes, paint, row_text};
use super::*;
use crate::console::needs::{Cause, Row as Need, SeatRef, Section, Source, Verdict};
use crate::theme::{FleetOrder, Look};

const ORCH: &str = crate::orchestrator::ORCHESTRATOR_SESSION;
/// What the watchdog writes for a tool that is gone from its pane.
const GONE: &str = "agent process dead — dropped to shell";
/// Three agents need the human, and `!` goes to one of them.
const SIGN: &str = "⚠ 3 need you · ! goes there";

/// One needs row of `seat`.
fn need(seat: &str, verdict: Verdict, source: Source, detail: &str) -> Need {
    Need {
        seat: SeatRef {
            slot: format!("slot-{seat}"),
            name: seat.to_owned(),
        },
        lead_pair: false,
        verdict,
        source,
        stale: None,
        since_micros: None,
        detail: detail.to_owned(),
        record: None,
    }
}

fn asks(seat: &str) -> Need {
    let verdict = Verdict::Reason(Reason::WaitingUser);
    need(seat, verdict, Source::Declaration, "Which licence?")
}

/// `seat`, whose tool died in a pane that still stands.
fn dead(seat: &str) -> Need {
    let source = Source::Alert {
        action: "alert".to_owned(),
    };
    need(seat, Verdict::Reason(Reason::Dead), source, GONE)
}

/// `seat`, whose pane is gone.
fn paneless(seat: &str) -> Need {
    need(seat, Verdict::Reason(Reason::Dead), Source::NoPane, "")
}

/// `seat`, which ae cannot judge.
fn unjudged(seat: &str) -> Need {
    let verdict = Verdict::Unknown(Cause::WatchdogOff);
    need(seat, verdict, Source::Unverified, "")
}

/// Hand the app what one read says of each session's needs.
fn needs(app: &mut App, said: &[(&str, &[Need])]) {
    app.needs = said
        .iter()
        .map(|(name, rows)| {
            let rows = rows.to_vec();
            ((*name).to_owned(), Section { rows })
        })
        .collect::<BTreeMap<_, _>>();
    for row in &mut app.fleet.rows {
        row.needy = !row.is_stopped()
            && app.needs.get(&row.name).is_some_and(|section| {
                (section.rows.iter()).any(|row| matches!(row.verdict, Verdict::Reason(_)))
            });
    }
    app.show();
}

/// Tell the app how `api` looks and which zone its viewer is in.
fn dressed(app: &mut App, look: Option<&Look>, zone: Option<&str>) {
    app.answer(Answer::Look {
        name: "api".to_owned(),
        look: look.copied(),
        zone: zone.map(str::to_owned),
    });
}

/// `api` selected, `beta` and `gamma` running and `old` stopped, in a look
/// with icons and a viewer whose zone is UTC.
fn fleet_of_four(tag: &str) -> (Root, App, Reader) {
    let root = Root::new(tag);
    for (name, id) in [
        ("beta", "0199c0de-1111-4890-abcd-ef0123456789"),
        ("gamma", "0199c0de-3333-4890-abcd-ef0123456789"),
        ("old", "0199c0de-4444-4890-abcd-ef0123456789"),
    ] {
        session_of(&root, (name, id), "");
    }
    let (mut app, reader) = housed(&root);
    let live = [
        ("api", Status::Running),
        ("beta", Status::Running),
        ("gamma", Status::Running),
        ("old", Status::Stopped),
    ];
    refold(&mut app, &reader, &root, &live);
    assert_eq!(app.model.selected(), Some("api"), "SETUP: the home session");
    dressed(&mut app, Some(&Look::DEFAULT), Some("+0000"));
    (root, app, reader)
}

/// Three agents that need the human, in two sessions, beside one that ae
/// cannot judge and one of a stopped session.
fn three(app: &mut App) {
    let said: [(&str, &[Need]); 3] = [
        ("api", &[asks("lead")]),
        ("beta", &[asks("lead"), dead("w1"), unjudged("w2")]),
        ("old", &[asks("lead")]),
    ];
    needs(app, &said);
}

/// The second row of a frame without its rule: the words that stand on it.
fn second_row(app: &mut App, (width, height): (u16, u16)) -> String {
    let row = row_text(&paint(app, width, height), 1);
    row.trim_matches(['─', ' ']).to_owned()
}

fn frame_text(app: &mut App, (width, height): (u16, u16)) -> String {
    text(&paint(app, width, height))
}

fn noticed(app: &App, word: &str) -> bool {
    app.notices.iter().any(|(_, item)| item.body.contains(word))
}

// ---- the sign ----------------------------------------------------------------

#[test]
fn every_frame_without_a_sidebar_says_how_many_agents_need_you_and_the_key() {
    let (_root, mut app, _reader) = fleet_of_four("needs-sizes");
    three(&mut app);
    for size in [(40, 8), (49, 20), (80, 24), (89, 30), (200, 19)] {
        let row = second_row(&mut app, size);
        assert!(row.starts_with(SIGN), "{size:?}: {row:?}");
    }
}

#[test]
fn the_size_note_follows_the_sign_only_where_it_fits_whole() {
    let (_root, mut app, _reader) = fleet_of_four("needs-note");
    three(&mut app);
    let wide = second_row(&mut app, (89, 30));
    assert!(wide.starts_with(SIGN), "{wide:?}");
    assert!(wide.contains("sidebar needs 90x20 (now 89x30)"), "{wide:?}");
    let narrow = second_row(&mut app, (49, 20));
    assert!(narrow.starts_with(SIGN), "{narrow:?}");
    assert!(!narrow.contains("sidebar"), "cut to a part: {narrow:?}");
}

#[test]
fn a_zoomed_column_shows_the_sign_in_a_large_frame() {
    let (_root, mut app, _reader) = fleet_of_four("needs-zoom");
    three(&mut app);
    assert!(app.flip_zoom(), "SETUP: zoom the main column");
    let row = second_row(&mut app, (160, 45));
    assert!(row.starts_with(SIGN), "{row:?}");
}

#[test]
fn a_panel_over_the_whole_frame_shows_the_sign_with_the_orchestrator_counted() {
    let (_root, mut app) = orchhead_spec::rig("needs-panel", Mix::Exact);
    let said: [(&str, &[Need]); 3] = [
        (ORCH, &[asks("olead")]),
        ("api", &[asks("lead"), asks("colead")]),
        ("gamma", &[unjudged("lead")]),
    ];
    needs(&mut app, &said);
    bytes(&mut app, b"F");
    for size in [(80, 24), (160, 35)] {
        let row = second_row(&mut app, size);
        assert!(row.contains(SIGN), "{size:?}: {row:?}");
    }
}

#[test]
fn while_the_keys_write_the_sign_names_esc_first() {
    let (_root, mut app, _reader) = fleet_of_four("needs-writing");
    three(&mut app);
    writing(&mut app);
    let row = second_row(&mut app, (80, 24));
    assert!(
        row.starts_with("⚠ 3 need you · Esc ! goes there"),
        "{row:?}"
    );
}

#[test]
fn agents_of_the_shown_session_alone_need_no_key() {
    let (_root, mut app, _reader) = fleet_of_four("needs-here");
    needs(&mut app, &[("api", &[asks("lead")])]);
    let one = second_row(&mut app, (80, 24));
    assert!(one.starts_with("⚠ 1 needs you here"), "{one:?}");
    assert!(!one.contains('!'), "a key that goes nowhere: {one:?}");
    needs(&mut app, &[("api", &[asks("lead"), asks("colead")])]);
    let two = second_row(&mut app, (80, 24));
    assert!(two.starts_with("⚠ 2 need you here"), "{two:?}");
}

#[test]
fn one_agent_elsewhere_reads_in_the_singular() {
    let (_root, mut app, _reader) = fleet_of_four("needs-one");
    needs(&mut app, &[("beta", &[asks("lead")])]);
    let row = second_row(&mut app, (80, 24));
    assert!(row.starts_with("⚠ 1 needs you · ! goes there"), "{row:?}");
}

#[test]
fn the_sign_without_icons_is_plain_ascii() {
    let (_root, mut app, _reader) = fleet_of_four("needs-ascii");
    let plain = Look::read("off", "darcula", "on", "off");
    dressed(&mut app, Some(&plain), Some("+0000"));
    three(&mut app);
    let row = second_row(&mut app, (80, 24));
    assert!(row.starts_with("! 3 need you - ! goes there"), "{row:?}");
}

/// Control: nobody needs the human, or only agents that `!` never reaches.
#[test]
fn nobody_to_go_to_leaves_the_second_row_as_it_is() {
    let (_root, mut app, _reader) = fleet_of_four("needs-none");
    let note = "sidebar needs 90x20 (now 80x24)";
    assert_eq!(second_row(&mut app, (80, 24)), note);
    let said: [(&str, &[Need]); 2] = [("beta", &[unjudged("lead")]), ("old", &[asks("lead")])];
    needs(&mut app, &said);
    assert_eq!(second_row(&mut app, (80, 24)), note);
}

/// Control: a frame with a sidebar keeps its second row.
#[test]
fn a_frame_with_a_sidebar_shows_no_sign() {
    let (_root, mut app, _reader) = fleet_of_four("needs-sidebar");
    three(&mut app);
    for size in [(90, 20), (160, 45)] {
        let shown = frame_text(&mut app, size);
        assert!(!shown.contains("goes there"), "{size:?}:\n{shown}");
        assert!(!shown.contains("need you ·"), "{size:?}:\n{shown}");
    }
}

// ---- a dead agent --------------------------------------------------------------

/// Every job the app detached: its argv and whether it is the owner's own act.
type Jobs = Rc<RefCell<Vec<(Vec<String>, bool)>>>;

/// Record the jobs the app detaches; none of them starts a process.
fn jobs(app: &mut App) -> Jobs {
    let seen = Jobs::default();
    let keep = Rc::clone(&seen);
    app.detach = Box::new(move |argv| {
        let job = (argv.as_args().to_vec(), argv.ownerless());
        keep.borrow_mut().push(job);
        true
    });
    seen
}

/// Open the menu of the selection and answer the frame that shows it.
fn menu(app: &mut App) -> String {
    let _ = framed(app);
    app.frame_shown(Instant::now());
    bytes(app, b"m");
    let shown = framed(app);
    app.frame_shown(Instant::now());
    assert!(shown.contains("a  Activity"), "SETUP: the menu:\n{shown}");
    shown
}

fn row_of(shown: &str, needle: &str) -> Option<usize> {
    shown.lines().position(|row| row.contains(needle))
}

/// The cause of the death stays beside the way back. A row too narrow for both cuts the cause, and
/// under twelve cells of it says `dead`; the way back stays whole.
///
/// Kills: a hint that hides why the agent died, and a long cause that pushes the key out of the row.
#[test]
fn the_header_names_the_key_that_brings_a_dead_agent_back() {
    let (_root, mut app, _reader) = fleet_of_four("dead-header");
    needs(&mut app, &[("api", &[dead("lead")])]);
    for (width, cause) in [
        (160, GONE),
        (89, "agent process dead…"),
        (82, "agent proce…"),
        (81, "dead"),
        (64, "dead"),
    ] {
        let head = row_text(&paint(&mut app, width, 30), 0);
        let want = format!("⚠ lead: {cause} · m relaunches it");
        assert!(head.contains(&want), "{width}: {head:?}");
    }
    let mut long = dead("lead");
    long.detail = format!("{GONE}: ERROR: the settings of the tool cannot be read");
    needs(&mut app, &[("api", &[long])]);
    let head = row_text(&paint(&mut app, 160, 45), 0);
    let want = format!("⚠ lead: {GONE}: ERROR… · m relaunches it");
    assert!(head.contains(&want), "{head:?}");
    assert!(head.contains("active -"), "the activity stays: {head:?}");
    needs(&mut app, &[("api", &[dead("lead")])]);
    writing(&mut app);
    let head = row_text(&paint(&mut app, 160, 45), 0);
    let want = format!("⚠ lead: {GONE} · Esc m relaunches it");
    assert!(head.contains(&want), "{head:?}");
}

#[test]
fn the_header_names_the_command_where_the_menu_cannot_act() {
    let (_root, mut app, _reader) = fleet_of_four("dead-command");
    needs(&mut app, &[("api", &[dead("lead")])]);
    app.sole.remove("api");
    let head = row_text(&paint(&mut app, 160, 45), 0);
    let want = format!("⚠ lead: {GONE} · ae @api relaunch lead");
    assert!(head.contains(&want), "{head:?}");
}

/// Control: a relaunch needs the pane, so nothing promises one without it.
#[test]
fn a_dead_agent_without_a_pane_is_offered_no_relaunch() {
    let (_root, mut app, _reader) = fleet_of_four("dead-paneless");
    needs(&mut app, &[("api", &[paneless("lead")])]);
    let head = row_text(&paint(&mut app, 160, 45), 0);
    assert!(head.contains("⚠ lead: "), "the need stays: {head:?}");
    assert!(!head.contains("relaunch"), "{head:?}");
    let shown = menu(&mut app);
    assert!(!shown.contains("Relaunch"), "{shown}");
}

/// Control: an agent that lives is offered none either.
#[test]
fn a_living_agent_is_offered_no_relaunch() {
    let (_root, mut app, _reader) = fleet_of_four("alive-menu");
    needs(&mut app, &[("api", &[asks("lead")])]);
    let started = jobs(&mut app);
    let shown = menu(&mut app);
    assert!(!shown.contains("Relaunch"), "{shown}");
    bytes(&mut app, b"r");
    assert!(started.borrow().is_empty(), "r did something");
}

#[test]
fn the_menu_relaunches_the_dead_agent_at_once_as_the_owners_act() {
    let (_root, mut app, _reader) = fleet_of_four("dead-relaunch");
    needs(&mut app, &[("api", &[asks("lead"), dead("colead")])]);
    let started = jobs(&mut app);
    let shown = menu(&mut app);
    let entry = row_of(&shown, "r  Relaunch colead");
    assert!(entry.is_some(), "{shown}");
    assert!(entry < row_of(&shown, "a  Activity"), "not first:\n{shown}");
    bytes(&mut app, b"r");
    let own = crate::lifecycle::resume_argv("any").expect("own executable");
    let mut want = vec![own.as_args()[0].clone()];
    want.extend(["@api", "relaunch", "colead"].map(str::to_owned));
    assert_eq!(*started.borrow(), [(want, true)]);
    assert!(app.modal.is_none(), "it asks nothing");
    let line = "Relaunching colead of api. Still dead? ae @api relaunch colead says why";
    assert!(noticed(&app, line), "{:?}", app.notices);
}

#[test]
fn the_menu_offers_the_highlighted_agent_if_that_one_is_dead() {
    let (_root, mut app, _reader) = fleet_of_four("dead-highlight");
    let both = [dead("lead"), dead("colead"), asks("scout")];
    needs(&mut app, &[("api", &both)]);
    app.focus_seat(Some("colead".to_owned()));
    let shown = menu(&mut app);
    assert!(shown.contains("r  Relaunch colead"), "{shown}");
    bytes(&mut app, b"q");
    app.focus_seat(Some("scout".to_owned()));
    let shown = menu(&mut app);
    assert!(shown.contains("r  Relaunch lead"), "{shown}");
}

#[test]
fn a_session_replaced_since_the_menu_was_drawn_is_not_relaunched() {
    let (root, mut app, _reader) = fleet_of_four("dead-replaced");
    needs(&mut app, &[("api", &[dead("lead")])]);
    let started = jobs(&mut app);
    let shown = menu(&mut app);
    assert!(shown.contains("r  Relaunch lead"), "{shown}");
    meta(&root, &ID.replace("1234", "bbbb"), "colead");
    bytes(&mut app, b"r");
    assert!(
        started.borrow().is_empty(),
        "a replaced session was touched"
    );
    assert!(
        noticed(&app, "refused: Relaunch lead of api: "),
        "{:?}",
        app.notices
    );
}

/// Control: the row a line waits in is readable in the narrowest frame. The
/// words themselves are pinned where the queue makes them.
#[test]
fn a_line_that_waits_for_a_relaunch_reads_whole_at_forty_columns() {
    let (_root, mut app, _reader) = fleet_of_four("dead-queue");
    let words = "queued (0 ahead, waiting: not-running) — waits for relaunch";
    app.rows = vec![crate::console::waiting::RowView {
        id: "ae-1".to_owned(),
        seat: "lead".to_owned(),
        words: words.to_owned(),
    }];
    app.row_sessions = BTreeMap::from([("ae-1".to_owned(), "api".to_owned())]);
    app.noticed = app.noticed.wrapping_add(1);
    app.show();
    let squashed = |text: &str| text.split_whitespace().collect::<String>();
    let shown = frame_text(&mut app, (40, 16));
    assert!(squashed(&shown).contains(&squashed(words)), "{shown}");
}

// ---- a stopped session -----------------------------------------------------------

const NOW: i64 = 1_791_456_000;
const VERIFIED: &str = "stopped: verified gone on its recorded server";
const ALREADY: &str = "already stopped";
const RESULT: &str = "stop-result";

/// A session, its journal and how long ago its stop is, if one is proven.
type Case<'a> = (&'a str, &'a [(i64, &'a str, &'a str)], Option<i64>);

/// `name` as a session last started `started` seconds before `now`, whose
/// journal holds `events`: how long ago, the action, the words.
fn journaled(root: &Root, name: &str, now: i64, started: i64, events: &[(i64, &str, &str)]) {
    let launched = format!("launch_time.main={}\n", now - started);
    let dir = session(root, name, &launched);
    let mut journal = String::new();
    for (ago, action, words) in events {
        let at = Timestamp::from_epoch(now - ago);
        writeln!(
            journal,
            "{{\"ts\":\"{at}\",\"actor\":\"human\",\"action\":\"{action}\",\"summary\":\"{words}\"}}"
        )
        .expect("a journal row");
    }
    std::fs::write(dir.join("events.jsonl"), journal).expect("fixture journal");
}

/// The rows of stopped `names` as one read at [`NOW`] folds them.
fn stopped_rows(root: &Root, names: &[&str]) -> Vec<Row> {
    let dirs = (names.iter())
        .map(|name| ((*name).to_owned(), root.0.join("sessions").join(name)))
        .collect();
    let now = Timestamp::from_epoch(NOW);
    let sessions = names.iter().map(|name| entry(name, Status::Stopped, None));
    let world = World::new(now, sessions.collect());
    let reader = Reader::new(root.0.clone(), None, None);
    let read = reader.fold(dirs, world, None, &FleetOrder::EMPTY, now);
    read.fleet.rows
}

fn age_of(rows: &[Row], name: &str) -> Option<i64> {
    let row = rows.iter().find(|row| row.name == name).expect("its row");
    match row.line2 {
        fleet::Line2::NotRunning { stopped_secs, .. } => stopped_secs,
        _ => panic!("{name} is not drawn as stopped"),
    }
}

#[test]
fn a_stop_is_dated_by_its_newest_verified_result_since_the_last_start() {
    let root = Root::new("stop-dated");
    let cases: [Case<'_>; 9] = [
        ("clean", &[(100, RESULT, VERIFIED)], Some(100)),
        (
            "twice",
            &[(300, RESULT, VERIFIED), (100, RESULT, VERIFIED)],
            Some(100),
        ),
        (
            "again",
            &[(100, RESULT, VERIFIED), (50, RESULT, ALREADY)],
            Some(100),
        ),
        (
            "noted",
            &[(100, RESULT, VERIFIED), (20, "memo", "kept")],
            Some(100),
        ),
        ("at-start", &[(1000, RESULT, VERIFIED)], Some(1000)),
        ("crashed", &[(2000, RESULT, VERIFIED)], None),
        ("never", &[(400, "memo", "kept")], None),
        ("failed", &[(100, RESULT, "FAILED: no answer")], None),
        (
            "asked",
            &[(100, "stop-request", "stop"), (90, RESULT, ALREADY)],
            None,
        ),
    ];
    for (name, events, _) in &cases {
        journaled(&root, name, NOW, 1000, events);
    }
    let names: Vec<&str> = cases.iter().map(|(name, _, _)| *name).collect();
    let rows = stopped_rows(&root, &names);
    for (name, _, want) in &cases {
        assert_eq!(age_of(&rows, name), *want, "{name}");
    }
}

#[test]
fn a_journal_ae_cannot_read_dates_no_stop() {
    let root = Root::new("stop-unread");
    let dir = session(&root, "torn", &format!("launch_time.main={}\n", NOW - 1000));
    std::fs::create_dir(dir.join("events.jsonl")).expect("no file at the journal's place");
    assert_eq!(age_of(&stopped_rows(&root, &["torn"]), "torn"), None);
}

#[test]
fn stopped_rows_stand_by_their_stop_and_without_one_by_their_last_start() {
    let root = Root::new("stop-order");
    journaled(&root, "zeta", NOW, 5000, &[(100, RESULT, VERIFIED)]);
    journaled(&root, "crash", NOW, 300, &[]);
    journaled(&root, "alpha", NOW, 1000, &[(500, RESULT, VERIFIED)]);
    let rows = stopped_rows(&root, &["alpha", "crash", "zeta"]);
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["zeta", "crash", "alpha"]);
}

/// `api` stopped, with `events` in its journal and its last activity `active`
/// seconds ago, dressed in `look`.
fn stopped_api(
    tag: &str,
    events: &[(i64, &str, &str)],
    active: i64,
    look: &Look,
) -> (Root, App, Reader) {
    let root = Root::new(tag);
    let now = Timestamp::now().epoch();
    journaled(&root, "api", now, 300_000, events);
    let (mut app, reader) = housed(&root);
    refold(&mut app, &reader, &root, &[("api", Status::Stopped)]);
    app.world.sessions[0].last_active_epoch = Some(now - active);
    dressed(&mut app, Some(look), Some("+0000"));
    (root, app, reader)
}

/// The sidebar's row of `api` in a 160x45 frame, 44 cells wide.
fn side_row(shown: &str) -> String {
    shown
        .lines()
        .skip(1)
        .map(|row| row.chars().take(44).collect::<String>())
        .find(|row| row.split_whitespace().any(|word| word == "api"))
        .unwrap_or_else(|| panic!("no row of api:\n{shown}"))
}

#[test]
fn header_and_sidebar_count_a_stop_from_the_same_moment() {
    let events = [(130, RESULT, VERIFIED), (20, "memo", "kept")];
    let (_root, mut app, _reader) = stopped_api("stop-same", &events, 20, &Look::DEFAULT);
    let shown = framed(&mut app);
    let head = shown.lines().next().unwrap_or_default();
    assert!(head.contains("stopped 2m"), "{head:?}");
    assert!(!head.contains("active"), "{head:?}");
    let side = side_row(&shown);
    assert!(side.trim_end().ends_with("stopped 2m"), "{side:?}");
}

#[test]
fn a_session_that_no_stop_ended_claims_no_time_of_one() {
    let (_root, mut app, _reader) = stopped_api("stop-crash", &[], 260_000, &Look::DEFAULT);
    let shown = framed(&mut app);
    let head = shown.lines().next().unwrap_or_default();
    assert!(head.contains("stopped · active 3d"), "{head:?}");
    let side = side_row(&shown);
    assert!(side.trim_end().ends_with("stopped"), "{side:?}");
}

#[test]
fn a_stopped_session_wears_its_own_mark() {
    for (icons, own, dead) in [("on", "■", "✖"), ("off", "#", "x")] {
        let look = Look::read(icons, "darcula", "on", "off");
        let tag = format!("stop-mark-{icons}");
        let (_root, mut app, _reader) = stopped_api(&tag, &[], 20, &look);
        let side = side_row(&framed(&mut app));
        let marks: Vec<&str> = side.split_whitespace().collect();
        assert!(marks.contains(&own), "{side:?}");
        assert!(!marks.contains(&dead), "{side:?}");
    }
}

#[test]
fn a_stopped_session_names_the_key_that_starts_it() {
    let (_root, mut app, _reader) = stopped_api("stop-key", &[], 20, &Look::DEFAULT);
    let line = "read-only · api is stopped; s starts it";
    let shown = framed(&mut app);
    assert!(shown.contains(line), "{shown}");
    let pasted = vec![(Key::Pasted(b"x".to_vec()), Instant::now())];
    assert_eq!(take_keys(&mut app, pasted), Some(true));
    let refused = format!("paste not taken: {line}");
    assert_eq!(app.note().as_deref(), Some(refused.as_str()));
}

// ---- the tmux server is gone -------------------------------------------------------

/// A view of `api` read at `seq`: one turn at 14:00 UTC, and its needs.
fn viewed(app: &mut App, seq: u64, needs: Option<Section>) {
    let Answer::View(mut read) = view("api", ID, seq, "TURN") else {
        panic!("the fixture answers a lane");
    };
    read.needs = needs;
    app.answer(Answer::View(read));
}

#[test]
fn a_zone_once_read_stays_when_tmux_stops_answering() {
    let (_root, mut app, _reader) = fleet_of_four("zone-kept");
    dressed(&mut app, Some(&Look::DEFAULT), Some("+0200"));
    viewed(&mut app, 1, None);
    assert!(framed(&mut app).contains("16:00"), "SETUP: local time");
    dressed(&mut app, None, None);
    let shown = framed(&mut app);
    assert!(shown.contains("16:00"), "{shown}");
    assert!(!shown.contains("14:00"), "{shown}");
    assert!(!shown.contains("UTC"), "{shown}");
    // Control: a zone that tmux does answer replaces the kept one.
    dressed(&mut app, Some(&Look::DEFAULT), Some("+0100"));
    assert!(framed(&mut app).contains("15:00"));
}

#[test]
fn times_without_a_known_zone_say_that_they_are_utc() {
    for status in [Status::Running, Status::Stopped] {
        let (root, mut app, reader) = fleet_of_four("zone-utc");
        refold(&mut app, &reader, &root, &[("api", status)]);
        viewed(&mut app, 1, None);
        for zone in [None, Some("bogus")] {
            app.looks.clear();
            dressed(&mut app, Some(&Look::DEFAULT), zone);
            let wide = row_text(&paint(&mut app, 160, 45), 1);
            assert!(wide.contains(" times in UTC "), "{status:?}: {wide:?}");
            let narrow = row_text(&paint(&mut app, 40, 8), 1);
            assert!(narrow.contains(" UTC "), "{status:?}: {narrow:?}");
        }
    }
}

/// Both words of the second row at the smallest width: the sign gives up its
/// long form before the clock loses its name.
#[test]
fn the_sign_and_the_clock_share_the_second_row_at_forty_columns() {
    let (_root, mut app, _reader) = fleet_of_four("zone-sign");
    app.looks.clear();
    dressed(&mut app, Some(&Look::DEFAULT), None);
    viewed(&mut app, 1, None);
    three(&mut app);
    let browsing = row_text(&paint(&mut app, 40, 12), 1);
    assert!(browsing.contains(SIGN), "{browsing:?}");
    assert!(browsing.contains(" UTC "), "{browsing:?}");
    writing(&mut app);
    let written = row_text(&paint(&mut app, 40, 12), 1);
    assert!(written.contains("⚠ 3 · Esc !"), "{written:?}");
    assert!(written.contains(" UTC "), "{written:?}");
}

/// Control: a zone that is known, a look not read yet and a chat without a
/// turn say nothing of a clock.
#[test]
fn a_known_zone_an_unread_look_and_an_empty_chat_name_no_clock() {
    let (_root, mut app, _reader) = fleet_of_four("zone-quiet");
    viewed(&mut app, 1, None);
    assert!(!framed(&mut app).contains("UTC"), "a known zone");
    app.looks.clear();
    assert!(!framed(&mut app).contains("UTC"), "a look not read yet");
    let (_root, mut app, _reader) = fleet_of_four("zone-empty");
    app.looks.clear();
    dressed(&mut app, Some(&Look::DEFAULT), None);
    assert!(!framed(&mut app).contains("UTC"), "a chat without a turn");
}

#[test]
fn a_stopped_session_asks_nothing_whichever_read_comes_last() {
    let (root, mut app, reader) = fleet_of_four("blink");
    let section = |rows: &[Need]| {
        let rows = rows.to_vec();
        Some(Section { rows })
    };
    viewed(&mut app, 1, section(&[asks("lead")]));
    let head = row_text(&paint(&mut app, 160, 45), 0);
    assert!(head.contains("⚠ lead: Which licence?"), "SETUP: {head:?}");
    let stopped = [("api", Status::Stopped)];
    refold(&mut app, &reader, &root, &stopped);
    let still = row_text(&paint(&mut app, 160, 45), 0);
    assert!(!still.contains('⚠'), "SETUP: {still:?}");
    for seq in 2..5 {
        viewed(&mut app, seq, section(&[asks("lead")]));
        let head = row_text(&paint(&mut app, 160, 45), 0);
        assert_eq!(head, still, "after view {seq}");
        refold(&mut app, &reader, &root, &stopped);
        let head = row_text(&paint(&mut app, 160, 45), 0);
        assert_eq!(head, still, "after the fleet read behind view {seq}");
    }
    // Control: the next start brings the question back.
    refold(&mut app, &reader, &root, &[("api", Status::Running)]);
    viewed(&mut app, 5, section(&[asks("lead")]));
    let head = row_text(&paint(&mut app, 160, 45), 0);
    assert!(head.contains("⚠ lead: Which licence?"), "{head:?}");
}
