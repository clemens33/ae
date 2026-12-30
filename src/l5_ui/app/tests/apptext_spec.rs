//! Frozen acceptance for apptext: the input works like people know it, and an
//! unknown key, a command and a narrow pane say what helps.
//! Oracle: `.local/journey/apptext.md` rows 6, 7 and 9 to 13 (lead ruling
//! 2026-12-30). Every check reads the draft, the notices or the drawn frame.

use super::*;
use crate::console::lane::Via;

const UNKNOWN: &str = "that key does nothing here · ? lists the keys";

fn typed(text: &str) -> Key {
    Key::Text(text.as_bytes().to_vec())
}

/// Write `text` into `app`'s composer, a line break as its own key.
fn write(app: &mut App, at: Instant, text: &str) {
    for (row, line) in text.split('\n').enumerate() {
        if row > 0 {
            assert_eq!(app.compose(Key::Newline, at), Some(()));
        }
        assert_eq!(app.compose(typed(line), at), Some(()));
    }
}

/// The text in the composer, each of its lines on a row of its own:
/// [`drafted`] shows a line break as a space.
fn lines_of(app: &App) -> String {
    let size = crate::console::input::Size {
        width: 120,
        height: 20,
    };
    app.shown_input()
        .map(|input| input.bare_view(size).rows.join("\n"))
        .unwrap_or_default()
}

/// The draft after `keys` over `text`, each key behind a drawn frame.
fn edited(text: &str, keys: &[Key]) -> String {
    let root = Root::new("apptext-edit");
    let (mut app, _reader) = housed(&root);
    let at = writing(&mut app);
    write(&mut app, at, text);
    for key in keys {
        let _ = framed(&mut app);
        assert_eq!(app.compose(key.clone(), at), Some(()));
    }
    lines_of(&app)
}

/// The human's ask of `body` to `to`, the `at`th of its lane.
fn ask(to: &str, body: &str, at: i64) -> Item {
    Item {
        kind: Kind::Asked {
            to: to.to_owned(),
            id: format!("ae-{at}"),
            uncertain: false,
            gap: None,
            via: None,
        },
        ..said(body, at)
    }
}

/// A home whose lane holds `items`, writing with an empty composer.
fn recalling(root: &Root, items: Vec<Item>) -> (App, Instant) {
    let (mut app, _reader) = housed(root);
    let Answer::View(mut read) = view("api", ID, 1, "") else {
        unreachable!("a view answers a view")
    };
    read.lane.items = items;
    app.answer(Answer::View(read));
    let at = writing(&mut app);
    let _ = framed(&mut app);
    (app, at)
}

/// The draft after one `key`.
fn step(app: &mut App, at: Instant, key: Key) -> String {
    let _ = framed(app);
    assert_eq!(app.compose(key, at), Some(()));
    lines_of(app)
}

/// The newest notice of ae in the chat.
fn told(app: &App) -> &str {
    app.notices
        .last()
        .map_or("", |(_, item)| item.body.as_str())
}

#[test]
fn up_and_down_move_the_cursor_between_the_lines_of_the_text() {
    let text = "first\nsecond\nthird";
    assert_eq!(
        edited(text, &[Key::Up, typed("X")]),
        "first\nseconXd\nthird",
        "one line up, in the same column"
    );
    assert_eq!(
        edited(text, &[Key::Up, Key::Up, typed("X")]),
        "firstX\nsecond\nthird"
    );
    assert_eq!(
        edited(text, &[Key::Up, typed("X"), Key::Down, typed("Y")]),
        "first\nseconXd\nthirdY",
        "a shorter line takes the cursor at its end"
    );
    assert_eq!(
        edited("\u{e9}\nab", &[Key::Up, typed("X")]),
        "\u{e9}X\nab",
        "a letter of two bytes: after it, never inside it"
    );
}

#[test]
fn up_on_the_first_line_and_down_on_the_last_move_nothing() {
    assert_eq!(edited("abc", &[Key::Left, Key::Up, typed("X")]), "abXc");
    assert_eq!(edited("abc", &[Key::Left, Key::Down, typed("X")]), "abXc");
}

#[test]
fn home_and_end_go_to_the_ends_of_the_cursors_own_line() {
    let text = "first\nsecond\nthird";
    assert_eq!(
        edited(text, &[Key::Home, typed("X")]),
        "first\nsecond\nXthird"
    );
    assert_eq!(
        edited(
            text,
            &[Key::Up, Key::Home, typed("X"), Key::End, typed("Y")]
        ),
        "first\nXsecondY\nthird"
    );
}

#[test]
fn up_in_an_empty_input_brings_back_the_sent_texts_and_down_goes_forward() {
    let root = Root::new("apptext-recall");
    let items = (0..25)
        .map(|at| ask("lead", &format!("text {at:02}"), at))
        .collect();
    let (mut app, at) = recalling(&root, items);
    for back in 0..20 {
        assert_eq!(
            step(&mut app, at, Key::Up),
            format!("text {:02}", 24 - back),
            "{back} steps back"
        );
    }
    for forward in 6..25 {
        assert_eq!(step(&mut app, at, Key::Down), format!("text {forward:02}"));
    }
    assert_eq!(step(&mut app, at, Key::Down), "", "then the empty input");
    assert_eq!(step(&mut app, at, Key::Down), "", "and nothing after it");
    assert!(app.queued.is_empty(), "no step sends");
}

#[test]
fn a_changed_recalled_text_stays_and_the_arrows_move_in_it() {
    let root = Root::new("apptext-recall-edit");
    let items = vec![
        ask("lead", "older", 0),
        ask("lead", "top\nbottom", 1),
        ask("lead", "newest", 2),
    ];
    let (mut app, at) = recalling(&root, items);
    assert_eq!(step(&mut app, at, Key::Up), "newest");
    assert_eq!(step(&mut app, at, Key::Up), "top\nbottom");
    assert_eq!(
        step(&mut app, at, Key::Up),
        "older",
        "an untouched text of two lines steps on"
    );
    assert_eq!(step(&mut app, at, Key::Down), "top\nbottom");
    assert_eq!(step(&mut app, at, typed("!")), "top\nbottom!");
    assert_eq!(step(&mut app, at, Key::Up), "top\nbottom!");
    assert_eq!(
        step(&mut app, at, typed("X")),
        "topX\nbottom!",
        "after an edit the arrow moves in the text"
    );
}

/// A refused line comes back in front of what stands in the composer. The
/// next arrow must not take it away.
#[test]
fn an_arrow_never_removes_a_line_that_came_back_during_the_stepping() {
    let root = Root::new("apptext-recall-back");
    let items = vec![ask("lead", "older", 0), ask("lead", "newest", 1)];
    let (mut app, at) = recalling(&root, items);
    assert_eq!(step(&mut app, at, Key::Up), "newest");
    let input = app.inputs.values_mut().next().expect("the written input");
    input.put_back(b"refused ");
    for key in [Key::Up, Key::Down] {
        assert_eq!(step(&mut app, at, key), "refused newest");
    }
}

#[test]
fn a_recalled_text_keeps_its_seat_and_never_turns_into_a_command() {
    let root = Root::new("apptext-recall-seat");
    let items = vec![
        ask("lead", "/quit is a word here", 0),
        ask("lead", "!ls is a word here", 1),
        ask("gone", "for a seat that left", 2),
        ask("colead", "(routed to you: lead busy)\nrouted words", 3),
        ask("colead", "named words", 4),
        ask("lead", "plain words", 5),
    ];
    let (mut app, at) = recalling(&root, items);
    for want in [
        "plain words",
        "@colead named words",
        "routed words",
        "for a seat that left",
        "@lead !ls is a word here",
        "@lead /quit is a word here",
    ] {
        assert_eq!(step(&mut app, at, Key::Up), want);
    }
}

#[test]
fn only_whole_texts_of_the_human_come_back() {
    let root = Root::new("apptext-recall-whole");
    let mut cut = ask("lead", "a summary that was cut", 1);
    if let Kind::Asked { gap, .. } = &mut cut.kind {
        *gap = Some("the text cannot be read".to_owned());
    }
    let mut relayed = ask("lead", "the words of a relay", 2);
    if let Kind::Asked { via, .. } = &mut relayed.kind {
        *via = Some(Via::Named("dispatch".to_owned()));
    }
    let items = vec![
        ask("lead", "my own words", 0),
        cut,
        relayed,
        ask("lead", "look at [Image #1]", 3),
        said("the words of a seat", 4),
    ];
    let (mut app, at) = recalling(&root, items);
    assert_eq!(step(&mut app, at, Key::Up), "my own words");
    assert_eq!(step(&mut app, at, Key::Up), "my own words", "the oldest");
}

#[test]
fn an_arrow_over_a_typed_text_never_replaces_it() {
    let root = Root::new("apptext-recall-typed");
    let (mut app, at) = recalling(&root, vec![ask("lead", "sent before", 0)]);
    write(&mut app, at, "being typed");
    assert_eq!(step(&mut app, at, Key::Up), "being typed");
    assert_eq!(step(&mut app, at, Key::Down), "being typed");
}

/// The frame after one browse key.
fn pressed(app: &mut App, key: &str) -> String {
    assert!(take_keys(app, vec![(typed(key), Instant::now())]).is_some());
    framed(app)
}

#[test]
fn an_unknown_key_names_the_key_list_once() {
    for key in ["x", "7"] {
        let root = Root::new("apptext-unknown");
        let (mut app, _reader) = housed(&root);
        let first = pressed(&mut app, key);
        assert!(first.contains(UNKNOWN), "{key}: {first}");
        app.flash = None;
        for again in [key, "x", "b"] {
            let shown = pressed(&mut app, again);
            assert!(!shown.contains(UNKNOWN), "once per app: {shown}");
        }
    }
}

/// The keys of the key list, then those that only another view takes: `c` and
/// `e` in a menu, `b` and `B` of the board.
const KNOWN: [&str; 33] = [
    "1", "j", "k", "W", "!", "o", "O", "F", "X", "T", "D", "a", "z", "Z", "v", "r", "n", "p", "<",
    ">", "[", "]", "y", "g", "G", "m", ",", "?", "q", "c", "e", "b", "B",
];

#[test]
fn a_listed_key_never_counts_as_unknown() {
    for key in KNOWN {
        let root = Root::new("apptext-listed");
        let (mut app, _reader) = housed(&root);
        let shown = pressed(&mut app, key);
        assert!(!shown.contains(UNKNOWN), "{key}: {shown}");
    }
}

/// The same with the orchestrator panel open and holding the keys. An unknown
/// key still names the list there.
#[test]
fn a_listed_key_never_counts_as_unknown_in_the_orchestrator_panel() {
    use super::orchhead_spec::{Mix, bytes, rig};
    for key in KNOWN {
        let (_root, mut app) = rig("apptext-listed-panel", Mix::Exact);
        assert!(app.panel_focused(), "the panel holds the keys");
        bytes(&mut app, key.as_bytes());
        assert!(!app.key_hint_shown, "{key} counted as unknown");
    }
    let (_root, mut app) = rig("apptext-unknown-panel", Mix::Exact);
    bytes(&mut app, b"x");
    assert!(app.key_hint_shown, "x is unknown there too");
}

#[test]
fn help_opens_the_key_list_and_the_writing_stays() {
    let root = Root::new("apptext-help");
    let (mut app, _reader) = housed(&root);
    let at = writing(&mut app);
    write(&mut app, at, "/help");
    assert_eq!(app.compose(Key::Enter, at), Some(()));
    assert!(app.model.settings_open(), "{}", told(&app));
    let shown = framed(&mut app);
    assert!(shown.contains("select the Nth session"), "{shown}");
    app.close_settings();
    assert!(app.composing(), "the writing stays");
    assert_eq!(drafted(&app), "");
}

#[test]
fn a_line_to_a_worker_says_how_to_reach_it() {
    let root = Root::new("apptext-worker");
    let (mut app, _reader) = housed(&root);
    let at = writing(&mut app);
    write(&mut app, at, "@scout hi");
    assert_eq!(app.compose(Key::Enter, at), Some(()));
    assert_eq!(
        told(&app),
        "refused: @scout is not a lead-pair seat; /open scout opens a worker's pane"
    );
    assert_eq!(drafted(&app), "@scout hi", "the line stays");
}

/// The live twin holds the reads apart; here both keys share one read.
#[test]
fn an_enter_in_the_read_that_starts_writing_sends_no_returned_text() {
    let root = Root::new("apptext-same-read");
    let left = "sessions/api/console.draft.0199c0de-eeee-4890-abcd-ef0123456789";
    std::fs::write(root.0.join(left), "not sent yet").expect("record of an ended app");
    let (mut app, _reader) = housed(&root);
    app.take(Reading::Owner, Instant::now());
    let read = Instant::now();
    let keys = vec![(typed("i"), read), (Key::Enter, read)];
    assert_eq!(take_keys(&mut app, keys), Some(true));
    assert!(app.composing(), "GUARD writing started");
    assert_eq!(drafted(&app), "not sent yet");
    let _ = framed(&mut app);
    assert!(app.queued.is_empty() && app.recovery.queued().is_none());
}

/// The restore waits for the guard of the records. Words read meanwhile were
/// typed after the start of the writing, so they count.
#[test]
fn words_typed_while_the_text_comes_back_stand_behind_it() {
    let root = Root::new("apptext-typed-meanwhile");
    let dir = root.0.join("sessions/api");
    let left = "console.draft.0199c0de-eeee-4890-abcd-ef0123456789";
    std::fs::write(dir.join(left), "not sent yet").expect("record of an ended app");
    let (mut app, _reader) = housed(&root);
    app.take(Reading::Owner, Instant::now());
    let guard = std::fs::File::options()
        .append(true)
        .create(true)
        .open(dir.join(".console-draft-mutation.lock"))
        .expect("the guard of the records");
    guard.lock().expect("hold the guard");
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        drop(guard);
    });
    let read = Instant::now();
    let keys = vec![
        (typed("i"), read),
        (typed(" and more"), read + Duration::from_secs(1)),
    ];
    assert_eq!(take_keys(&mut app, keys), Some(true));
    release.join().expect("the guard is free again");
    assert!(app.composing(), "GUARD writing started");
    assert_eq!(drafted(&app), "not sent yet and more");
}

/// Every row of the key list, from its first frame to its last.
fn key_list(app: &mut App) -> Vec<String> {
    app.open_settings();
    app.model.show_settings_tab(SettingsTab::Keys);
    let mut rows: Vec<String> = Vec::new();
    for _ in 0..200 {
        for row in framed(app).lines() {
            let row = row.trim().trim_matches('│').trim().to_owned();
            if !rows.contains(&row) {
                rows.push(row);
            }
        }
        app.model.settings_wheel(1);
    }
    rows
}

#[test]
fn the_key_list_names_the_newest_turn_the_long_turn_and_the_arrows() {
    let root = Root::new("apptext-keys");
    let (mut app, _reader) = housed(&root);
    let rows = key_list(&mut app);
    for (key, does) in [
        ("G End", "newest"),
        ("Enter", "long turn"),
        ("Up Down", "line"),
        ("/help", "keys"),
        ("!command", "outside, its output here"),
    ] {
        assert!(
            rows.iter()
                .any(|row| row.contains(key) && row.contains(does)),
            "no row for {key:?} with {does:?}: {rows:#?}"
        );
    }
    assert!(rows.iter().any(|row| row.contains("quit: twice within")));
}

#[test]
fn a_narrow_pane_keeps_the_writing_keys_before_the_version() {
    let root = Root::new("apptext-narrow");
    let (mut app, _reader) = housed(&root);
    let at = writing(&mut app);
    write(&mut app, at, "words");
    let version = crate::shape::version_line();
    for width in 40..=110 {
        let shown = framed_at(&mut app, width);
        let row = shown.lines().last().unwrap_or_default().trim_end();
        assert!(row.contains("Enter sends"), "{width}: {row:?}");
        assert!(row.contains("Esc browses"), "{width}: {row:?}");
        assert!(row.ends_with(['\u{2699}', '*']), "{width}: {row:?}");
    }
    let wide = framed_at(&mut app, 160);
    let row = wide.lines().last().unwrap_or_default();
    assert!(
        row.contains("Enter sends · Alt+Enter ^J newline · Esc browses") && row.contains(&version),
        "wide as before: {row:?}"
    );
}
