//! S1 acceptance through the actual app frames, inputs, and reader loop.
//! The fleet proof and journal lane in the frame cases are independent
//! fixture inputs. The topic memo, desk, and waits go through the real
//! collector except where a test deliberately holds the external read.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private state roots and terminal buffers"
)]

#[path = "tuipanel_detail_spec.rs"]
mod detail;

#[path = "appchat_spec.rs"]
mod appchat;

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use super::o7app_units::orchestrated;
use super::orchhead_spec::{self, Mix, bytes, paint, row_text};
use super::*;
use crate::json::{self, Value};
use crate::orchestrator::ORCHESTRATOR_SESSION as ORCH;
use crate::topic::Group;
use crate::web::{clock::ManualClock, server, state::LiveSource, topics};

const WIDTH: u16 = 160;
const HEIGHT: u16 = 32;
const LIST: u16 = 32;
const WAIT: Duration = Duration::from_secs(8);
const AT: &str = "2026-10-04T10:00:00Z";
const OTHER_ID: &str = "0199c0de-3333-4890-abcd-ef0123456789";
const CHAT: &str = "PANEL_CHAT_ONLY";

struct Rig {
    app: App,
    root: Root,
    wakes: Option<mpsc::Receiver<loader::Wake>>,
    reader: Option<JoinHandle<()>>,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let root = Root::new(tag);
        let (mut app, _) = orchestrated(&root, true);
        app.answer(view(ORCH, ID, 100, CHAT));
        Self::with_app(root, app)
    }

    fn with_app(root: Root, app: App) -> Self {
        Self {
            app,
            root,
            wakes: None,
            reader: None,
        }
    }

    fn dir(&self) -> PathBuf {
        self.root.0.join("sessions").join(ORCH)
    }

    fn memo(&self, rows: &[(&str, &str, &str)]) {
        let mut records = String::new();
        for (slug, title, state) in rows {
            use std::fmt::Write as _;
            writeln!(
                records,
                "{AT}\tlead\ttopic-{slug}\tstate: {state} | title: {title}"
            )
            .expect("memo row");
        }
        std::fs::write(self.dir().join("memo.tsv"), records).expect("scratch memo");
    }

    fn start(&mut self, reader: Reader) {
        let (wake, wakes) = mpsc::channel();
        let (ask, handle) = loader::spawn(reader, wake).expect("reader starts");
        self.app.ask = Some(ask);
        self.wakes = Some(wakes);
        self.reader = Some(handle);
        self.app.orch.told = None;
        self.app.focus();
    }

    fn live_reader(&self) -> Reader {
        Reader::new(self.root.0.clone(), None, None)
    }

    fn receive(&self, remaining: Duration) -> Option<Answer> {
        match self.wakes.as_ref()?.recv_timeout(remaining).ok()? {
            loader::Wake::Answer(answer) => Some(*answer),
            _ => panic!("the reader sends answers"),
        }
    }

    // The scratch root's real topic read is independent of the panel's already
    // established liveness and chat. Hold those two fixture inputs fixed.
    fn read_topics(&mut self) {
        self.read_topics_at(WIDTH, HEIGHT);
    }

    fn read_topics_at(&mut self, width: u16, height: u16) {
        self.start(self.live_reader());
        self.frame(width, height);
        let deadline = Instant::now() + WAIT;
        loop {
            let answer = self
                .receive(deadline.saturating_duration_since(Instant::now()))
                .expect("a requested topic snapshot reaches the app");
            match answer {
                Answer::Fleet(_)
                | Answer::Look { .. }
                | Answer::Core(_)
                | Answer::View(_)
                | Answer::Pressure { .. }
                | Answer::Voice { .. }
                | Answer::ComposerRole { .. }
                | Answer::Orchestrator(_)
                | Answer::Handover { .. }
                | Answer::Saved(_) => {}
                snapshot => {
                    self.app.answer(snapshot);
                    return;
                }
            }
        }
    }

    fn frame(&mut self, width: u16, height: u16) -> Buffer {
        paint(&mut self.app, width, height)
    }

    fn key(&mut self, value: Key) {
        assert!(take_keys(&mut self.app, vec![(value, Instant::now())]).is_some());
    }

    fn press(&mut self, kind: MouseKind, (column, row): (u16, u16), origin: Instant) {
        let key = Key::Mouse(Mouse { kind, column, row });
        assert!(take_keys(&mut self.app, vec![(key, origin)]).is_some());
    }

    fn click(&mut self, cell: (u16, u16)) {
        for kind in [MouseKind::Click, MouseKind::Release] {
            self.press(kind, cell, Instant::now());
        }
    }

    fn chat_width(&self) -> u16 {
        self.app
            .orch
            .panel
            .as_ref()
            .expect("open panel")
            .column
            .layout
            .lane_width
    }

    fn turned(&mut self) {
        let Answer::View(mut lane) = view(ORCH, ID, 101, CHAT) else {
            panic!("fixture returns a lane");
        };
        lane.lane.items = (0..70)
            .map(|age| said(&format!("{CHAT}-{age}"), age))
            .collect();
        self.app.answer(Answer::View(lane));
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.app.ask = None;
        if let Some(reader) = self.reader.take() {
            reader
                .join()
                .expect("reader exits when its request channel closes");
        }
    }
}

fn cell(frame: &Buffer, word: &str) -> (u16, u16) {
    for y in 0..frame.area.height {
        for x in 0..frame.area.width {
            let tail: String = (x..frame.area.width)
                .map(|at| frame[(at, y)].symbol())
                .collect();
            if tail.starts_with(word) {
                return (x, y);
            }
        }
    }
    panic!("missing {word:?} in frame:\n{}", text(frame));
}

fn same_cells(first: &Buffer, second: &Buffer, left: u16, why: &str) {
    assert_eq!(first.area, second.area);
    for y in 0..first.area.height {
        for x in left..first.area.width {
            assert_eq!(first[(x, y)], second[(x, y)], "{why}: cell ({x}, {y})");
        }
    }
}

fn no_list(frame: &Buffer) {
    assert!(
        !row_text(frame, 0).starts_with("Topics "),
        "{}",
        text(frame)
    );
}

fn opened(tag: &str) -> Rig {
    let mut rig = Rig::new(tag);
    rig.memo(&[("release", "Release controls", "moving")]);
    rig.read_topics();
    rig
}

#[test]
fn full_gives_the_list_exactly_thirty_two_cells_and_keeps_the_chat() {
    let mut rig = Rig::new("tp-width");
    rig.memo(&[("release", "Release controls", "moving")]);
    let unread = rig.frame(WIDTH, HEIGHT);
    no_list(&unread);
    let uncut = rig.chat_width();
    bytes(&mut rig.app, b"D");
    rig.read_topics();
    let open = rig.frame(WIDTH, HEIGHT);
    assert_eq!(cell(&open, "Topics 1"), (0, 0));
    assert!(cell(&open, "Release controls").0 < LIST);
    assert_eq!(rig.chat_width() + LIST, uncut);
    assert_eq!(cell(&open, CHAT).0, cell(&unread, CHAT).0 + LIST);
    assert_eq!(open[(LIST - 1, 0)].symbol(), "│");
    assert_eq!(rig.app.layout.panel, Some(open.area));
}

#[test]
fn the_chat_header_shortens_the_fleet_segment_by_whole_steps() {
    let (root, mut app) = orchhead_spec::rig("tp-fleet-steps", Mix::Exact);
    for name in ["beta", "gamma", "farm", "old"] {
        session(&root, name, "");
    }
    bytes(&mut app, b"F");
    app.answer(view(ORCH, orchhead_spec::OID, 100, CHAT));
    app.answer(Answer::Voice {
        id: orchhead_spec::OID.to_owned(),
        mic: draw::Mic::Recording,
    });
    let mut rig = Rig::with_app(root, app);
    let steps = [
        "fleet ● 5 working · ⚠ 2 wait you · ≡ 5 sessions",
        "● 5 working · ⚠ 2 wait you · ≡ 5 sessions",
        "● 5 · ⚠ 2 · ≡ 5",
        "● 5 · ⚠ 2",
    ];
    let baseline: Vec<_> = (136..=180)
        .filter(|&width| row_text(&rig.frame(width, HEIGHT), 0).contains(steps[0]))
        .collect();
    assert!(!baseline.is_empty(), "control: the whole segment fits");
    bytes(&mut rig.app, b"D");
    rig.memo(&[("release", "Release controls", "moving")]);
    rig.read_topics();
    let wide = rig.frame(200, HEIGHT);
    assert!(row_text(&wide, 0).contains(steps[0]));

    let mut shortened = false;
    for width in baseline {
        let frame = rig.frame(width, HEIGHT);
        assert_eq!(cell(&frame, "Topics 1"), (0, 0));
        let header = row_text(&frame, 0);
        let work = header
            .split("  ")
            .map(str::trim)
            .find(|field| field.contains('●'))
            .expect("a fleet segment still fits at this width");
        assert!(steps.contains(&work), "cut segment at {width}: {header}");
        shortened |= work != steps[0];
    }
    assert!(shortened, "the topic column changes which fleet step fits");
}

fn other_modes(rig: &mut Rig) -> [Buffer; 4] {
    bytes(&mut rig.app, b"F");
    let side = rig.frame(WIDTH, HEIGHT);
    assert!(text(&side).contains("F full") && text(&side).contains(CHAT));
    let fallback = rig.frame(90, 20);
    assert!(text(&fallback).contains("side needs"));
    bytes(&mut rig.app, b"O");
    let closed = rig.frame(WIDTH, HEIGHT);
    assert!(rig.app.orch.panel.is_none());
    bytes(&mut rig.app, b"X");
    let main_zoom = rig.frame(WIDTH, HEIGHT);
    assert!(text(&main_zoom).contains("X unzoom") && rig.app.orch.panel.is_none());
    [side, fallback, closed, main_zoom]
}

#[test]
fn other_modes_keep_every_cell_when_the_app_has_a_topic_read() {
    let mut empty = Rig::new("tp-other-empty");
    let mut ready = opened("tp-other-topics");
    assert!(text(&ready.frame(WIDTH, HEIGHT)).contains("Release controls"));
    for (baseline, with_topics) in other_modes(&mut empty).iter().zip(other_modes(&mut ready)) {
        no_list(&with_topics);
        same_cells(baseline, &with_topics, 0, "inactive mode");
    }
}

#[test]
fn key_and_header_controls_restore_width_and_keep_the_fold_across_modes() {
    let mut rig = opened("tp-fold");
    let open = rig.frame(WIDTH, HEIGHT);
    let narrow = rig.chat_width();
    cell(&open, "T hide");
    bytes(&mut rig.app, b"T");
    let folded = rig.frame(WIDTH, HEIGHT);
    no_list(&folded);
    assert_eq!(rig.chat_width(), narrow + LIST);

    bytes(&mut rig.app, b"F");
    let side = rig.frame(WIDTH, HEIGHT);
    bytes(&mut rig.app, b"T");
    same_cells(&side, &rig.frame(WIDTH, HEIGHT), 0, "T on a side panel");
    bytes(&mut rig.app, b"F");
    let back = rig.frame(WIDTH, HEIGHT);
    no_list(&back);

    rig.click(cell(&back, "T topics"));
    let unfolded = rig.frame(WIDTH, HEIGHT);
    cell(&unfolded, "Release controls");
    assert_eq!(rig.chat_width(), narrow);
    rig.click(cell(&unfolded, "T hide"));
    let refolded = rig.frame(WIDTH, HEIGHT);
    no_list(&refolded);
    assert_eq!(rig.chat_width(), narrow + LIST);
    bytes(&mut rig.app, b"T");
    cell(&rig.frame(WIDTH, HEIGHT), "Release controls");
    assert_eq!(rig.chat_width(), narrow);
}

#[test]
fn t_is_draft_text_while_the_orchestrator_composer_writes() {
    let mut rig = opened("tp-writer");
    cell(&rig.frame(WIDTH, HEIGHT), "Release controls");
    rig.key(Key::Enter);
    assert_eq!(rig.app.writer_name(), Some(ORCH));
    bytes(&mut rig.app, b"literal-T-text");
    let frame = rig.frame(WIDTH, HEIGHT);
    assert!(cell(&frame, "literal-T-text").0 >= LIST);
    assert!(cell(&frame, "Release controls").0 < LIST);
}

#[test]
fn no_snapshot_no_rows_and_a_foreign_snapshot_keep_the_chat_full_width() {
    let mut rig = Rig::new("tp-empty");
    let unread = rig.frame(WIDTH, HEIGHT);
    no_list(&unread);
    assert_eq!(rig.chat_width(), WIDTH - 4);
    rig.read_topics();
    same_cells(&unread, &rig.frame(WIDTH, HEIGHT), 0, "read with no topics");

    let mut foreign = Rig::new("tp-foreign");
    foreign.memo(&[("wrong", "Foreign incarnation topic", "moving")]);
    let path = foreign.dir().join("meta");
    let meta = std::fs::read_to_string(&path).expect("seat proof");
    assert!(meta.contains(ID));
    std::fs::write(path, meta.replace(ID, OTHER_ID)).expect("replacement durable incarnation");
    assert!(
        topics::collect(&foreign.root.0, &mut topics::Sticky::default())
            .groups
            .iter()
            .flat_map(|(_, cards)| cards)
            .any(|card| card.slug == "wrong"),
        "control: the collector can read the foreign topic"
    );
    assert_eq!(
        foreign
            .app
            .orch
            .panel
            .as_ref()
            .and_then(|panel| panel.pin()),
        Some(ID)
    );
    assert!(foreign.app.panel_line().is_none());
    let before = foreign.frame(WIDTH, HEIGHT);
    assert!(text(&before).contains(CHAT));
    foreign.read_topics();
    let after = foreign.frame(WIDTH, HEIGHT);
    same_cells(&before, &after, 0, "the read belongs to another uuid");
    assert_eq!(foreign.chat_width(), WIDTH - 4);
}

#[test]
fn list_fits_at_exactly_ninety_two_by_twenty_but_neither_smaller_dimension() {
    let mut rig = Rig::new("tp-limit");
    rig.memo(&[("release", "Release controls", "moving")]);
    let before = rig.frame(91, 20);
    no_list(&before);
    assert!(!text(&before).contains("topics need"));
    rig.read_topics_at(91, 20);
    for (width, height, note) in [
        (91, 20, "topics need 92"),
        (91, 19, "topics need 92"),
        (92, 19, "topics need 20 rows"),
        (160, 19, "topics need 20 rows"),
    ] {
        let frame = rig.frame(width, height);
        no_list(&frame);
        cell(&frame, note);
        assert_eq!(rig.chat_width(), width - 4);
    }
    let frame = rig.frame(92, 20);
    cell(&frame, "Release controls");
    cell(&frame, "T hide");
    assert_eq!(rig.chat_width(), 60 - 4);
}

fn turn_state(app: &mut App) -> (Option<u64>, usize) {
    app.in_panel(|app| {
        (
            app.model.turn(),
            app.model.scroll_rows(app.layout.page_rows),
        )
    })
    .expect("open panel")
}

#[test]
fn topic_mouse_input_stays_out_of_chat_and_a_delayed_click_keeps_its_frame() {
    let mut rig = opened("tp-mouse");
    rig.turned();
    let open = rig.frame(WIDTH, HEIGHT);
    let list = cell(&open, "Release controls");
    let newest = turn_state(&mut rig.app);
    rig.click(list);
    assert_eq!(turn_state(&mut rig.app), newest);
    rig.press(MouseKind::WheelUp, list, Instant::now());
    assert_eq!(turn_state(&mut rig.app), newest);
    rig.click(cell(&open, "Topics 1"));
    let _ = rig.frame(WIDTH, HEIGHT);
    rig.press(MouseKind::WheelUp, (LIST + 5, list.1), Instant::now());
    assert!(
        turn_state(&mut rig.app).1 > newest.1,
        "control: a wheel in the chat scrolls the chat"
    );

    let _ = rig.frame(WIDTH, HEIGHT);
    let made = Instant::now();
    bytes(&mut rig.app, b"T");
    let folded = rig.frame(WIDTH, HEIGHT);
    no_list(&folded);
    let under_list = rig
        .app
        .in_panel(|app| {
            (2..HEIGHT)
                .flat_map(|y| (2..LIST - 1).map(move |x| (x, y)))
                .find(|&(column, row)| {
                    matches!(
                        app.layout.hit(Mouse {
                            kind: MouseKind::Click,
                            column,
                            row,
                        }),
                        Some(draw::Hit::Turn(_))
                    )
                })
        })
        .flatten()
        .expect("control: a chat turn now lies under the old topic column");
    let before = turn_state(&mut rig.app);
    rig.press(MouseKind::Click, under_list, made);
    assert_eq!(turn_state(&mut rig.app), before);
    rig.click(under_list);
    assert_ne!(
        turn_state(&mut rig.app).0,
        before.0,
        "control: a fresh click in those cells reaches the chat"
    );
}

#[test]
fn a_hostile_title_stays_on_one_list_row_and_out_of_every_chat_cell() {
    let mut good = Rig::new("tp-clean");
    good.memo(&[("item", "BOUNDARY CLEAN", "moving")]);
    good.read_topics();
    let clean = good.frame(WIDTH, HEIGHT);

    let mut bad = Rig::new("tp-hostile");
    let title = format!(
        "BOUNDARY 界\x1b[2J\r\x07{}\nINJECTED_PHYSICAL_LINE",
        "界".repeat(10_000)
    );
    bad.memo(&[("item", &title, "moving")]);
    bad.read_topics();
    let frame = bad.frame(WIDTH, HEIGHT);
    let (x, y) = cell(&frame, "BOUNDARY");
    assert!(x < LIST && text(&frame).contains("界"));
    assert!(!text(&frame).contains("INJECTED_PHYSICAL_LINE"));
    assert!(
        frame
            .content
            .iter()
            .all(|cell| { !cell.symbol().chars().any(char::is_control) })
    );
    for row in 0..HEIGHT {
        for col in 0..LIST {
            if row != y {
                assert_eq!(clean[(col, row)], frame[(col, row)], "title left its row");
            }
        }
    }
    same_cells(&clean, &frame, LIST, "title left its column");
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match value.get(key) {
        Some(Value::Arr(items)) => items,
        _ => panic!("missing wire array {key}: {value:?}"),
    }
}

struct Listener(Option<server::Running>);

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(running) = self.0.take() {
            running.shutdown();
        }
    }
}

fn exchange(host: SocketAddr, request: &str) -> Value {
    let mut socket = TcpStream::connect_timeout(&host, WAIT).expect("connect to fixture listener");
    socket.set_read_timeout(Some(WAIT)).expect("read deadline");
    socket
        .set_write_timeout(Some(WAIT))
        .expect("write deadline");
    socket
        .write_all(request.as_bytes())
        .expect("send fixture request");
    let mut response = String::new();
    socket.read_to_string(&mut response).expect("read response");
    let (head, body) = response.split_once("\r\n\r\n").expect("HTTP framing");
    assert_eq!(head.split_ascii_whitespace().nth(1), Some("200"), "{body}");
    json::parse(body).expect("valid wire JSON")
}

fn web_state(root: &Path) -> Value {
    let listener = Listener(Some(
        server::start(server::Options {
            port: 0,
            clock: Arc::new(ManualClock::new(1_795_000_000)),
            source: Arc::new(LiveSource::new(root.to_owned(), root.join("config"))),
            probe: Arc::new(server::NoProbe),
            links: Arc::new(|_| {}),
            version: "tuipanel-spec".into(),
        })
        .expect("private web listener"),
    ));
    let running = listener.0.as_ref().expect("listener running");
    let host = running.addr();
    let link = running.link();
    let (_, code) = link.split_once("#c=").expect("fresh one-time link");
    let session = format!(r#"{{"code":"{code}"}}"#);
    let auth = exchange(
        host,
        &format!(
            "POST /api/session HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{session}",
            session.len()
        ),
    );
    let bearer = auth.get_str("session").expect("session bearer");
    exchange(
        host,
        &format!(
            "GET /api/state HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {bearer}\r\n\r\n"
        ),
    )
}

fn append_event(dir: &Path, fields: &[(&str, &str)]) {
    let event = Value::obj(fields.iter().map(|(key, value)| (*key, Value::str(*value))));
    crate::store::open(dir)
        .append_event(&format!("{}\n", event.render()))
        .expect("append fixture journal event");
}

const ASK_ID: &str = "ae-20261004T100000Z-00000001";

fn parity_fixture(rig: &Rig) {
    rig.memo(&[
        ("release", "Release controls", "closed"),
        ("review", "Review checkpoint", "parked"),
        ("export", "Export migrations", "moving"),
        ("unreadable", "Unreadable sample", "invalid"),
        ("quiet", "Quiet sample", "quiet"),
        ("parked", "Parked sample", "parked"),
        ("closed", "Closed sample", "closed"),
    ]);
    let dir = rig.dir();
    let board = crate::desk::parse_input(
        b"DECIDE\nD4 | Confirm #release\nD10 | Untagged decision\nD82 | Check #release\n",
    )
    .expect("board grammar");
    crate::deskstore::set(&dir, board, Timestamp::from_epoch(1_795_000_000), "lead")
        .expect("publish fixture board");
    append_event(
        &dir,
        &[
            ("ts", AT),
            ("actor", crate::tracked::CONSOLE_SINK),
            ("action", "ask"),
            ("target", "lead"),
            ("target_slot", "main"),
            ("target_session", ORCH),
            ("ref", ASK_ID),
            ("summary", "#review open owner question"),
        ],
    );
}

fn assert_wire_parity(column: &topics::Column, wire: &Value) {
    let desk = wire.get("desk").expect("wire desk");
    // The page and the app ask the person only for what is theirs: their own open line
    // on `#review` waits on the lead, so that topic stays in its state's group.
    let expected = [
        (Group::NeedsYou, &["release"][..]),
        (Group::Moving, &["export"][..]),
        (Group::Quiet, &["quiet"][..]),
        (Group::Parked, &["parked", "review"][..]),
        (Group::Closed, &["closed"][..]),
        (Group::Unreadable, &["unreadable"][..]),
    ];
    let wire_groups = array(desk, "groups");
    assert_eq!(column.groups.len(), expected.len());
    assert_eq!(wire_groups.len(), expected.len());
    for (((group, cards), wire_group), (want_group, slugs)) in
        column.groups.iter().zip(wire_groups).zip(expected)
    {
        assert_eq!(*group, want_group);
        assert_eq!(wire_group.get_str("group"), Some(want_group.word()));
        let collect_slugs: Vec<_> = cards.iter().map(|card| card.slug.as_str()).collect();
        assert_eq!(collect_slugs, slugs);
        let wire_rows = array(wire_group, "rows");
        assert_eq!(wire_rows.len(), slugs.len());
        for (card, row) in cards.iter().zip(wire_rows) {
            assert_eq!(row.get_str("slug"), Some(card.slug.as_str()));
            assert_eq!(
                row.get_str("title"),
                card.title.as_ref().map(|title| title.value.as_str())
            );
            let wire_decisions: Vec<_> = array(row, "waits")
                .iter()
                .filter_map(|wait| wait.get_str("item"))
                .collect();
            let decisions: Vec<_> = column
                .waits
                .get(&card.slug)
                .into_iter()
                .flatten()
                .filter_map(|wait| wait.item.map(|id| id.to_string()))
                .collect();
            assert_eq!(wire_decisions, decisions);
            if card.slug == "release" {
                assert_eq!(decisions, ["D4", "D82"]);
            } else {
                assert!(decisions.is_empty());
            }
        }
    }
    let collect_ids: Vec<_> = column
        .decide
        .iter()
        .map(|item| item.item.to_string())
        .collect();
    let wire_ids: Vec<_> = array(desk, "decide")
        .iter()
        .map(|item| item.get_str("item").expect("wire decision id"))
        .collect();
    assert_eq!(collect_ids, ["D4", "D10", "D82"]);
    assert_eq!(wire_ids, collect_ids);
    assert_eq!(
        column.waits.get("review").expect("ask joined")[0]
            .id
            .as_deref(),
        Some(ASK_ID)
    );
}

#[test]
fn rendered_groups_and_decision_counts_agree_with_the_shared_collector_and_http_state() {
    let mut rig = Rig::new("tp-parity");
    parity_fixture(&rig);
    let column = topics::collect(&rig.root.0, &mut topics::Sticky::default());
    assert_wire_parity(&column, &web_state(&rig.root.0));
    let app = topics::collect_seated(&rig.root.0, &mut topics::Sticky::default()).0;
    assert_eq!(app.groups, column.groups, "the app reads by the same rule");

    rig.read_topics();
    let folded_quiet = rig.frame(WIDTH, HEIGHT);
    assert_eq!(cell(&folded_quiet, "Topics 6"), (0, 0));
    let quiet = cell(&folded_quiet, "Quiet, parked (3)");
    for title in ["Quiet sample", "Parked sample", "Closed sample"] {
        assert!(!text(&folded_quiet).contains(title), "{title} was drawn");
    }
    rig.click(quiet);
    let frame = rig.frame(WIDTH, HEIGHT);
    let list_text = |y| {
        (0..LIST - 1)
            .map(|x| frame[(x, y)].symbol())
            .collect::<String>()
    };
    let needs = cell(&frame, "Needs you").1;
    let moving = cell(&frame, "Moving").1;
    let unreadable = cell(&frame, "Unreadable").1;
    let quiet = cell(&frame, "Quiet, parked (3)").1;
    let card_rows: Vec<_> = (2..HEIGHT)
        .filter(|row| ![needs, moving, unreadable, quiet].contains(row))
        .map(list_text)
        .filter(|line| !line.trim().is_empty())
        .collect();
    // Six topics and, under Needs you, the row of the decision that tags none.
    assert_eq!(card_rows.len(), 7, "{card_rows:?}");
    let (x, row) = cell(&frame, "1 decision without a topic");
    assert!(x < LIST && needs < row && row < moving, "{}", text(&frame));
    for ((slug, title), (above, below)) in [
        (("release", "Release controls"), (needs, moving)),
        (("review", "Review checkpoint"), (quiet, HEIGHT)),
        (("export", "Export migrations"), (moving, unreadable)),
        (("unreadable", "Unreadable sample"), (unreadable, quiet)),
        (("quiet", "Quiet sample"), (quiet, HEIGHT)),
        (("parked", "Parked sample"), (quiet, HEIGHT)),
    ] {
        let (x, row) = cell(&frame, title);
        assert_eq!(
            card_rows.iter().filter(|line| line.contains(title)).count(),
            1,
            "{title}: {card_rows:?}"
        );
        assert!(
            x < LIST && above < row && row < below,
            "{title}: {}",
            text(&frame)
        );
        let decisions = (column.decide.iter())
            .filter(|item| item.needs_you && item.tags.iter().any(|tag| tag == slug))
            .count();
        let line = list_text(row);
        if decisions == 0 {
            assert!(!line.contains("decision"), "{line}");
        } else {
            assert!(line.contains(&format!("{decisions} decisions")), "{line}");
        }
    }
    assert!(!text(&frame).contains("Closed sample"));
}

type HeldRead = fn(&Path, &mut topics::Sticky) -> (topics::Column, Option<String>);

/// The release base has no collector injection. Its inert fixture adapter
/// keeps the frozen tests compilable, so the missing read fails at the same
/// behavior assertion used on the candidate. The candidate's inherent
/// test-only builder takes priority at method lookup.
#[allow(
    dead_code,
    reason = "inherent collector injection shadows the base adapter"
)]
trait WithoutTopicReader {
    fn with_topics_read(self, read: HeldRead) -> Self;
}

impl WithoutTopicReader for Reader {
    fn with_topics_read(self, _read: HeldRead) -> Self {
        self
    }
}

struct Probe {
    entered: mpsc::Sender<Instant>,
    release: Mutex<Option<mpsc::Receiver<()>>>,
}

static HELD: Mutex<Option<(PathBuf, Arc<Probe>)>> = Mutex::new(None);

fn held_topics(root: &Path, sticky: &mut topics::Sticky) -> (topics::Column, Option<String>) {
    let probe = {
        let registered = HELD.lock().expect("fixture probe");
        let (path, probe) = registered.as_ref().expect("registered root");
        assert_eq!(path, root);
        Arc::clone(probe)
    };
    probe
        .entered
        .send(Instant::now())
        .expect("record topic read");
    let release = probe.release.lock().expect("release mutex").take();
    if let Some(release) = release {
        let _ = release.recv();
    }
    (topics::collect(root, sticky), Some(ID.to_owned()))
}

struct HeldRegistration;

impl Drop for HeldRegistration {
    fn drop(&mut self) {
        let _ = HELD.lock().expect("fixture probe").take();
    }
}

fn no_start(entries: &mpsc::Receiver<Instant>, wait: Duration, why: &str) {
    assert_eq!(
        entries.recv_timeout(wait),
        Err(mpsc::RecvTimeoutError::Timeout),
        "{why}"
    );
}

fn reread_with_marker(rig: &Rig, marker: &str) {
    append_event(
        &rig.root.0.join("sessions/api"),
        &[
            ("ts", AT),
            ("actor", "telegram:42"),
            ("action", "send"),
            ("target", "lead"),
            ("summary", marker),
        ],
    );
    rig.app
        .ask
        .as_ref()
        .expect("reader connected")
        .send(loader::Request::Reread("api".into()))
        .expect("request a real lane reread");
}

fn assert_lane_and_fleet_answer(rig: &Rig, marker: &str, fleet_needed: bool) {
    let deadline = Instant::now() + WAIT;
    let (mut viewed, mut fleeted) = (false, !fleet_needed);
    while !(viewed && fleeted) {
        let answer = rig
            .receive(deadline.saturating_duration_since(Instant::now()))
            .expect("lane and fleet can finish before the topic read releases");
        match answer {
            Answer::View(view) if view.name == "api" => {
                viewed |= view.lane.items.iter().any(|item| item.body == marker);
            }
            Answer::Fleet(_) if viewed => fleeted = true,
            _ => {}
        }
    }
}

#[test]
fn a_held_read_leaves_keys_and_lane_reads_live_and_runs_single_flight_only_when_wanted() {
    let _registered = HeldRegistration;
    let mut rig = Rig::new("tp-slow");
    rig.memo(&[("release", "Release controls", "moving")]);
    rig.turned();
    let (entered, entries) = mpsc::channel();
    let (release, released) = mpsc::channel();
    *HELD.lock().expect("register probe") = Some((
        rig.root.0.clone(),
        Arc::new(Probe {
            entered,
            release: Mutex::new(Some(released)),
        }),
    ));
    bytes(&mut rig.app, b"D");
    rig.start(rig.live_reader().with_topics_read(held_topics));
    let still_loading = rig.frame(WIDTH, HEIGHT);
    let first_at = entries
        .recv_timeout(WAIT)
        .expect("full panel starts a read");

    no_list(&still_loading);
    rig.key(Key::PageUp);
    let scrolled = rig.frame(WIDTH, HEIGHT);
    assert_ne!(text(&still_loading), text(&scrolled));
    assert!(turn_state(&mut rig.app).1 > 0);

    let marker = "LANE UPDATED DURING TOPIC READ";
    reread_with_marker(&rig, marker);
    assert_lane_and_fleet_answer(&rig, marker, true);

    no_start(
        &entries,
        (first_at + Duration::from_secs(11)).saturating_duration_since(Instant::now()),
        "a second collector started while the first was held",
    );
    bytes(&mut rig.app, b"T");
    rig.frame(WIDTH, HEIGHT);
    let folded_marker = "LANE UPDATED AFTER TOPICS FOLDED";
    reread_with_marker(&rig, folded_marker);
    assert_lane_and_fleet_answer(&rig, folded_marker, false);
    release.send(()).expect("release the held collector");
    let cycle = Duration::from_secs(6);
    no_start(&entries, cycle, "the folded list scheduled a read");
    bytes(&mut rig.app, b"T");
    rig.frame(WIDTH, HEIGHT);
    entries.recv_timeout(WAIT).expect("reopening resumes reads");

    bytes(&mut rig.app, b"F");
    rig.frame(WIDTH, HEIGHT);
    no_start(&entries, cycle, "side mode scheduled a read");
    bytes(&mut rig.app, b"F");
    rig.frame(WIDTH, HEIGHT);
    entries
        .recv_timeout(WAIT)
        .expect("returning to full resumes reads");
}
