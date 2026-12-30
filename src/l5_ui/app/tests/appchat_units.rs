//! The topic chat past the frozen acceptance: the way out, what the keys of
//! one read may act on, what a refresh keeps, the floor frame, and what a
//! topic's chat shows beyond its tagged turns.

#![allow(
    clippy::expect_used,
    reason = "unit cases own their fixture app and frames"
)]

use super::o7app_units::orchestrated;
use super::orchhead_spec::{paint, row_text};
use super::*;
use crate::app::topics::{Shelf, TopicRead};
use crate::orchestrator::ORCHESTRATOR_SESSION as ORCH;
use crate::topic::{Card, Group};
use crate::web::topics::Column;

const BODIES: [&str; 3] = [
    "Tagged older #release",
    "Untagged middle",
    "Tagged newer #release",
];

/// A read of the panel's own seat that lists the moving topics `slugs`.
fn listing(slugs: &[&str]) -> TopicRead {
    let mut column = Column {
        groups: (Group::ALL.iter())
            .map(|group| (*group, Vec::new()))
            .collect(),
        ..Column::default()
    };
    if let Some((_, cards)) = (column.groups.iter_mut()).find(|(group, _)| *group == Group::Moving)
    {
        cards.extend(slugs.iter().map(|slug| Card::bare(slug)));
    }
    TopicRead {
        column,
        seat: Some(ID.to_owned()),
    }
}

fn turns(bodies: &[&str]) -> Vec<Item> {
    (0_i64..)
        .zip(bodies)
        .map(|(at, body)| said(body, at))
        .collect()
}

/// The panel's chat read as `bodies`, oldest first.
fn chat(app: &mut App, seq: u64, bodies: &[&str]) {
    let Answer::View(mut read) = view(ORCH, ID, seq, "seed") else {
        panic!("the fixture answers a lane");
    };
    read.lane.items = turns(bodies);
    app.answer(Answer::View(read));
}

fn shown(app: &mut App) -> String {
    text(&paint(app, 160, 32))
}

/// An orchestrator panel over the whole frame that holds the keys, with the
/// topics `slugs` listed and `bodies` in its chat, drawn at 160 by 32.
fn rig(tag: &str, slugs: &[&str], bodies: &[&str]) -> (Root, App) {
    let root = Root::new(tag);
    let (mut app, _) = orchestrated(&root, true);
    chat(&mut app, 100, bodies);
    app.focus();
    let _ = shown(&mut app);
    app.answer(Answer::Topics(Box::new(listing(slugs))));
    let _ = shown(&mut app);
    (root, app)
}

/// One read of keys.
fn read(app: &mut App, keys: Vec<Key>) -> Option<bool> {
    let now = Instant::now();
    take_keys(app, keys.into_iter().map(|key| (key, now)).collect())
}

fn typed(app: &mut App, text: &str) -> Option<bool> {
    read(app, vec![Key::Text(text.as_bytes().to_vec())])
}

/// Select the first topic from the list and give the keys back to the chat.
fn pick_first(app: &mut App) {
    read(app, vec![Key::Tab, Key::Down, Key::Escape]);
}

fn marked(app: &mut App) -> Option<u64> {
    app.in_panel(|app| app.model.turn())
        .expect("the panel is open")
}

/// The first cell of `columns` whose row reads `word` from there.
fn cell(frame: &Buffer, word: &str, columns: std::ops::Range<u16>) -> (u16, u16) {
    (0..frame.area.height)
        .flat_map(|y| columns.clone().map(move |x| (x, y)))
        .find(|&(x, y)| {
            (x..frame.area.width)
                .map(|at| frame[(at, y)].symbol())
                .collect::<String>()
                .starts_with(word)
        })
        .unwrap_or_else(|| panic!("missing {word:?} in frame:\n{}", text(frame)))
}

/// A click and its release on `(column, row)`.
fn click((column, row): (u16, u16)) -> [Key; 2] {
    [MouseKind::Click, MouseKind::Release].map(|kind| Key::Mouse(Mouse { kind, column, row }))
}

/// A cell of the panel's drawn fold row.
fn fold_row(app: &mut App) -> (u16, u16) {
    app.in_panel(|app| {
        (0..32_u16)
            .flat_map(|row| (32..116_u16).map(move |column| (column, row)))
            .find(|&(column, row)| {
                let on = Mouse {
                    kind: MouseKind::Click,
                    column,
                    row,
                };
                matches!(app.layout.hit(on), Some(draw::Hit::Fold(_)))
            })
    })
    .flatten()
    .expect("the panel draws a fold row")
}

#[test]
fn a_delayed_topic_click_leaves_no_turn_of_a_later_frame_to_mark() {
    let (_root, mut app) = rig(
        "appchat-delayed",
        &["release"],
        &["Tagged #release", "Newest untagged"],
    );
    let first = paint(&mut app, 160, 32);
    let origin = Instant::now();
    let _ = shown(&mut app);
    let mut keys: Vec<(Key, Instant)> = click(cell(&first, "release", 0..32))
        .map(|key| (key, origin))
        .into();
    keys.push((Key::Text(b"[".to_vec()), Instant::now()));
    take_keys(&mut app, keys);
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    assert_eq!(marked(&mut app), None);

    let _ = shown(&mut app);
    typed(&mut app, "[");
    assert!(marked(&mut app).is_some(), "control: the drawn chat marks");
}

#[test]
fn a_click_read_after_a_key_changed_the_topic_marks_no_turn_of_the_old_frame() {
    let (_root, mut app) = rig(
        "appchat-stale-click",
        &["release"],
        &["Tagged #release", "Newest untagged"],
    );
    let frame = paint(&mut app, 160, 32);
    let old = cell(&frame, "Newest untagged", 32..116);
    read(&mut app, click(old).into());
    assert!(marked(&mut app).is_some(), "control: the click marks");
    read(&mut app, click(old).into());
    assert_eq!(marked(&mut app), None);

    let mut keys = vec![Key::Tab, Key::Down];
    keys.extend(click(old));
    read(&mut app, keys);
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    assert_eq!(marked(&mut app), None);

    let under = paint(&mut app, 160, 32);
    read(
        &mut app,
        click(cell(&under, "Tagged #release", 32..116)).into(),
    );
    assert!(marked(&mut app).is_some(), "a turn of the drawn chat marks");
}

#[test]
fn a_fold_row_of_a_frame_drawn_before_the_topic_changed_folds_nothing() {
    let long = format!("Untagged long{}", "\nline".repeat(60));
    let (_root, mut app) = rig(
        "appchat-stale-fold",
        &["release"],
        &["Tagged #release", &long],
    );
    let row = fold_row(&mut app);
    read(&mut app, click(row).into());
    assert_eq!(app.expanded.len(), 1, "control: the fold row unfolds");
    let _ = shown(&mut app);
    let row = fold_row(&mut app);
    read(&mut app, click(row).into());
    assert!(app.expanded.is_empty());
    let _ = shown(&mut app);

    let row = fold_row(&mut app);
    let mut keys = vec![Key::Tab, Key::Down];
    keys.extend(click(row));
    read(&mut app, keys);
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    assert!(app.expanded.is_empty());
}

/// The chat with a file path in its newest turn, which tags no topic, and the
/// cell that opens it.
fn linked(tag: &str) -> (Root, App, (u16, u16)) {
    let (root, mut app) = rig(
        tag,
        &["release"],
        &["Tagged #release", "Untagged /w/src/a.rs"],
    );
    let frame = paint(&mut app, 160, 32);
    let (column, row) = cell(&frame, "/w/src/a.rs", 32..116);
    let on = Mouse {
        kind: MouseKind::Click,
        column,
        row,
    };
    assert_eq!(
        app.in_panel(|app| app.layout.file(on).is_some()),
        Some(true),
        "the fixture draws a file target:\n{}",
        text(&frame)
    );
    (root, app, (column, row))
}

#[test]
fn a_file_link_of_a_frame_drawn_before_the_topic_changed_opens_nothing() {
    let (_root, mut app, link) = linked("appchat-file");
    read(&mut app, click(link).into());
    assert_eq!(app.reader.path, "/w/src/a.rs", "control: the link opens");

    let (_root, mut app, link) = linked("appchat-stale-file");
    let mut keys = vec![Key::Tab, Key::Down];
    keys.extend(click(link));
    read(&mut app, keys);
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    assert_eq!(app.reader.path, "");
}

#[test]
fn the_composer_of_a_frame_drawn_before_the_topic_changed_still_takes_a_press() {
    let (_root, mut app) = rig("appchat-stale-compose", &["release"], &BODIES);
    let frame = paint(&mut app, 160, 32);
    let compose = app
        .in_panel(|app| {
            (0..32_u16)
                .flat_map(|row| (32..116_u16).map(move |column| (column, row)))
                .find(|&(column, row)| {
                    let on = Mouse {
                        kind: MouseKind::Click,
                        column,
                        row,
                    };
                    matches!(app.layout.hit(on), Some(draw::Hit::Compose))
                })
        })
        .flatten()
        .unwrap_or_else(|| panic!("no composer:\n{}", text(&frame)));
    let mut keys = vec![Key::Tab, Key::Down];
    keys.extend(click(compose));
    read(&mut app, keys);
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    assert_eq!(app.writer_name(), Some(ORCH));
}

#[test]
fn a_topic_over_a_chat_not_read_yet_says_loading_and_not_that_nothing_is_tagged() {
    let root = Root::new("appchat-loading");
    let (mut app, _) = orchestrated(&root, true);
    app.focus();
    let _ = shown(&mut app);
    app.answer(Answer::Topics(Box::new(listing(&["release"]))));
    let _ = shown(&mut app);
    pick_first(&mut app);
    let unread = text(&paint(&mut app, 40, 8));
    assert!(unread.contains("only #release"), "{unread}");
    assert!(unread.contains("loading"), "{unread}");
    assert!(!unread.contains("no turns tagged"), "{unread}");

    chat(&mut app, 100, &["Nothing tagged here"]);
    let read = text(&paint(&mut app, 40, 8));
    assert!(read.contains("no turns tagged"), "{read}");
    assert!(!read.contains("loading"), "{read}");
}

#[test]
fn a_shows_the_whole_chat_again_and_asks_for_the_frame() {
    let (_root, mut app) = rig("appchat-clear", &["release"], &BODIES);
    typed(&mut app, "a");
    assert!(!shown(&mut app).contains("a shows all"));

    pick_first(&mut app);
    let under = shown(&mut app);
    assert!(under.contains("only #release · a shows all"), "{under}");
    assert!(!under.contains("Untagged middle"), "{under}");
    assert!(!under.contains("no turns tagged"), "{under}");

    assert_eq!(typed(&mut app, "a"), Some(true));
    assert_eq!(app.orch.topics.selected, None);
    let all = shown(&mut app);
    assert!(all.contains("Untagged middle"), "{all}");
    assert!(!all.contains("a shows all"), "{all}");
}

#[test]
fn a_key_of_the_same_read_marks_no_turn_the_new_chat_hides() {
    let (_root, mut app) = rig(
        "appchat-batch",
        &["release"],
        &["Tagged #release", "Newest untagged"],
    );
    read(
        &mut app,
        vec![Key::Tab, Key::Down, Key::Escape, Key::Text(b"[".to_vec())],
    );
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    assert_eq!(marked(&mut app), None);
}

#[test]
fn a_new_topic_drops_the_mark_and_a_refresh_of_the_same_one_keeps_it() {
    let (_root, mut app) = rig("appchat-refresh", &["release"], &BODIES);
    typed(&mut app, "[");
    assert!(marked(&mut app).is_some(), "control: the chat marks a turn");
    pick_first(&mut app);
    assert_eq!(marked(&mut app), None);

    let _ = shown(&mut app);
    typed(&mut app, "[");
    let mark = marked(&mut app);
    let item = app
        .in_panel(App::marked_item)
        .expect("the panel is open")
        .expect("a turn is marked");
    assert_eq!(item.body, "Tagged newer #release");

    app.answer(Answer::Topics(Box::new(listing(&["release", "other"]))));
    let mut more = BODIES.to_vec();
    more.push("Tagged latest #release");
    chat(&mut app, 101, &more);
    let _ = shown(&mut app);
    assert!(mark.is_some());
    assert_eq!(marked(&mut app), mark);

    app.answer(Answer::Topics(Box::new(listing(&["other"]))));
    assert_eq!(marked(&mut app), None);
    assert!(shown(&mut app).contains("Untagged middle"));
}

#[test]
fn a_side_panel_shows_the_whole_chat_and_the_full_one_cuts_it_again() {
    let (_root, mut app) = rig("appchat-side", &["release"], &BODIES);
    pick_first(&mut app);
    typed(&mut app, "F");
    let side = shown(&mut app);
    assert!(side.contains("Untagged middle"), "{side}");
    assert!(!side.contains("a shows all"), "{side}");
    typed(&mut app, "a");
    assert_eq!(
        app.orch.topics.selected.as_deref(),
        Some("release"),
        "a side panel reads no `a`"
    );
    typed(&mut app, "F");
    let full = shown(&mut app);
    assert!(!full.contains("Untagged middle"), "{full}");
    assert!(full.contains("only #release · a shows all"), "{full}");
}

#[test]
fn the_floor_frame_names_the_topic_and_the_way_out() {
    let slug = "a-topic-with-a-slug-longer-than-forty-cells";
    let (_root, mut app) = rig("appchat-floor", &[slug], &["Nothing tagged here"]);
    pick_first(&mut app);
    let small = paint(&mut app, 40, 8);
    let rule = row_text(&small, 1);
    assert!(rule.contains("only #a-topic"), "{rule}");
    assert!(rule.contains("… · a shows all"), "{rule}");
    assert!(text(&small).contains("no turns tagged"), "{}", text(&small));
}

/// The topic keeps its way out beside the sign of an agent that needs the
/// human in another session: the sign gives up its long form where both do not
/// fit.
#[test]
fn the_topic_and_the_sign_of_a_needy_agent_share_the_rule() {
    use crate::console::needs::{Row as Need, Section, Source, Verdict};
    let (_root, mut app) = rig("appchat-needy", &["release"], &BODIES);
    pick_first(&mut app);
    let need = Need {
        seat: seat_ref("main", "lead"),
        lead_pair: true,
        verdict: Verdict::Reason(Reason::WaitingUser),
        source: Source::Declaration,
        stale: None,
        since_micros: None,
        detail: "Which licence?".to_owned(),
        record: None,
    };
    app.needs
        .insert("api".to_owned(), Section { rows: vec![need] });
    let row = app.fleet.rows.iter_mut().find(|row| row.name == "api");
    row.expect("the home row").needy = true;
    let small = row_text(&paint(&mut app, 40, 8), 1);
    assert!(small.contains("⚠ 1 · !"), "{small}");
    assert!(small.contains("· a shows all"), "{small}");
    let large = shown(&mut app);
    assert!(large.contains("⚠ 1 needs you · ! goes there"), "{large}");
    assert!(large.contains("only #release · a shows all"), "{large}");
}

#[test]
fn while_a_draft_is_written_the_rule_names_esc_first_and_a_is_text() {
    let (_root, mut app) = rig("appchat-writing", &["release"], &BODIES);
    pick_first(&mut app);
    read(&mut app, vec![Key::Enter]);
    typed(&mut app, "a");
    let writing = shown(&mut app);
    assert!(
        writing.contains("only #release · Esc, then a shows all"),
        "{writing}"
    );
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    assert_eq!(app.writer_input().map(Input::draft).as_deref(), Some("a"));
}

#[test]
fn aes_own_lines_stay_and_the_outcome_of_the_panels_ask_is_said() {
    let (_root, mut app) = rig("appchat-own", &["release"], &BODIES);
    pick_first(&mut app);
    app.notice(ORCH, "OWN_LINE about this app".to_owned());
    let under = shown(&mut app);
    assert!(under.contains("OWN_LINE"), "{under}");
    assert!(!under.contains("Untagged middle"), "{under}");

    assert_eq!(
        app.model.selected(),
        Some("api"),
        "control: the main column"
    );
    let settling = |about: &str| crate::app::Settling {
        at: Instant::now(),
        id: "ae-1".to_owned(),
        word: "sent".to_owned(),
        about: about.to_owned(),
    };
    app.flash = None;
    app.settling = Some(settling(ORCH));
    assert_eq!(app.note().as_deref(), Some("sent"));
    app.settling = Some(settling("web"));
    assert_eq!(app.note(), None);
    app.settling = Some(settling(ORCH));
    typed(&mut app, "a");
    assert_eq!(app.note(), None, "the whole chat shows the ask itself");
}

#[test]
fn a_cut_is_built_once_for_a_lane_and_a_topic_and_reserved_is_an_ordinary_topic() {
    let lane = |bodies: &[&str]| {
        Rc::new(Lane {
            items: turns(bodies),
            coverage: vec!["gap".to_owned()],
        })
    };
    let bodies =
        |lane: &Lane| -> Vec<String> { lane.items.iter().map(|item| item.body.clone()).collect() };
    let three = ["#release one", "#review two", "#reserved three"];
    let base = lane(&three);
    let mut shelf = Shelf::default();
    let first = shelf.sift(&base, "release", &[]);
    assert_eq!(bodies(&first.lane), ["#release one"]);
    assert_eq!(first.lane.coverage, base.coverage);
    assert!(Rc::ptr_eq(
        &first.lane,
        &shelf.sift(&base, "release", &[]).lane
    ));
    let other = shelf.sift(&base, "review", &[]);
    assert_eq!(bodies(&other.lane), ["#review two"]);
    let longer = lane(&["#review two", "#review four"]);
    let grown = shelf.sift(&longer, "review", &[]);
    assert_eq!(bodies(&grown.lane), ["#review two", "#review four"]);
    let reserved = shelf.sift(&base, "reserved", &[]);
    assert_eq!(bodies(&reserved.lane), ["#reserved three"]);
    assert!(!reserved.empty);
}

/// The owner's 2026-12-06 screen: a topic picked, then his asks and their
/// answers arrived untagged. A turn newer than the pick shows under the topic;
/// an untagged turn from before it stays cut, and the rule keeps its words.
#[test]
fn a_turn_newer_than_the_topic_pick_shows_under_it_and_older_untagged_ones_stay_cut() {
    let (_root, mut app) = rig("appchat-live", &["release"], &BODIES);
    pick_first(&mut app);
    let under = shown(&mut app);
    assert!(under.contains("only #release"), "{under}");
    assert!(!under.contains("Untagged middle"), "{under}");

    let later = Timestamp::now().epoch().saturating_add(60) * 1_000_000;
    let mut items = turns(&BODIES);
    items.push(Item {
        micros: later,
        ..said("LIVE untagged answer", 0)
    });
    let Answer::View(mut read) = view(ORCH, ID, 101, "seed") else {
        panic!("the fixture answers a lane");
    };
    read.lane.items = items;
    app.answer(Answer::View(read));
    let grown = shown(&mut app);
    assert!(grown.contains("LIVE untagged answer"), "{grown}");
    assert!(!grown.contains("Untagged middle"), "{grown}");
    assert!(grown.contains("Tagged newer #release"), "{grown}");
    assert!(grown.contains("only #release"), "{grown}");
}

#[test]
fn a_cut_shows_every_turn_from_its_start_on_and_is_built_again_for_another_start() {
    let base = Rc::new(Lane {
        items: turns(&[
            "#release old",
            "untagged old",
            "untagged at the start",
            "untagged after",
        ]),
        coverage: Vec::new(),
    });
    let bodies =
        |lane: &Lane| -> Vec<String> { lane.items.iter().map(|item| item.body.clone()).collect() };
    let mut shelf = Shelf::default();
    shelf.since = Some(base.items[2].micros);
    let live = shelf.sift(&base, "release", &[]);
    assert_eq!(
        bodies(&live.lane),
        ["#release old", "untagged at the start", "untagged after"]
    );
    assert!(!live.empty, "a tagged turn is held");
    shelf.since = None;
    assert_eq!(
        bodies(&shelf.sift(&base, "release", &[]).lane),
        ["#release old"],
        "the same lane under the whole history is cut again"
    );
}

/// The moment a topic was picked stays with the pick: a side panel and back
/// keep the turns that arrived under it, also once the clock has moved on.
#[test]
fn a_side_panel_and_back_keeps_the_turns_that_arrived_under_the_topic() {
    let (_root, mut app) = rig("appchat-since", &["release"], &BODIES);
    pick_first(&mut app);
    let picked = app
        .orch
        .topics
        .since
        .expect("a pick starts the topic's moment");
    // Two minutes ago, so a moment taken again on the way back is later than
    // the turn.
    let picked = picked - 120 * 1_000_000;
    app.orch.topics.since = Some(picked);
    let mut items = turns(&BODIES);
    items.push(Item {
        micros: picked + 1_000_000,
        ..said("LIVE untagged answer", 0)
    });
    let Answer::View(mut read) = view(ORCH, ID, 101, "seed") else {
        panic!("the fixture answers a lane");
    };
    read.lane.items = items;
    app.answer(Answer::View(read));
    assert!(shown(&mut app).contains("LIVE untagged answer"));
    typed(&mut app, "F");
    let _ = shown(&mut app);
    typed(&mut app, "F");
    let full = shown(&mut app);
    assert!(full.contains("only #release"), "{full}");
    assert!(full.contains("LIVE untagged answer"), "{full}");
    assert!(!full.contains("Untagged middle"), "{full}");
    assert_eq!(app.orch.topics.since, Some(picked));
}
