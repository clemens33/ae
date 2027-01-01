//! S2 acceptance at the panel's input, rendered cells, and reader boundary.

use super::*;

const DETAIL: u16 = 44;

fn column_text(frame: &Buffer, from: u16, to: u16) -> String {
    (0..frame.area.height)
        .map(|y| {
            (from..to)
                .map(|x| frame[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn detail_text(frame: &Buffer) -> String {
    let width = frame.area.width;
    column_text(frame, width - DETAIL, width)
}

fn list_cell(frame: &Buffer, label: &str) -> (u16, u16) {
    for y in 0..frame.area.height {
        let mut row = String::new();
        for x in 0..LIST - 1 {
            row.push_str(frame[(x, y)].symbol());
        }
        if row.contains(label) {
            return (2, y);
        }
    }
    panic!(
        "missing {label:?} in list:\n{}",
        column_text(frame, 0, LIST)
    );
}

fn panel_draft(app: &mut App) -> String {
    app.in_panel(|app| app.shown_input().map(Input::draft).unwrap_or_default())
        .expect("open panel")
}

fn add_second_main_row(rig: &mut Rig) {
    session(&rig.root, "beta", "");
    let reader = rig.live_reader();
    let running = ["api", "beta", ORCH].map(|name| (name, Status::Running));
    refold(&mut rig.app, &reader, &rig.root, &running);
}

fn board(rig: &Rig, text: &[u8]) {
    let items = crate::desk::parse_input(text).expect("fixture board grammar");
    crate::deskstore::set(
        &rig.dir(),
        items,
        Timestamp::from_epoch(1_795_000_000),
        "lead",
    )
    .expect("publish fixture board");
}

fn memo_records(rig: &Rig, rows: &[(&str, &str)]) {
    use std::fmt::Write as _;
    let mut text = String::new();
    for (slug, record) in rows {
        writeln!(text, "{AT}\tlead\ttopic-{slug}\t{record}").expect("fixture memo row");
    }
    std::fs::write(rig.dir().join("memo.tsv"), text).expect("publish fixture memo");
}

fn decision_ids(rendered: &str) -> Vec<&str> {
    rendered
        .lines()
        .flat_map(str::split_whitespace)
        .map(|word| word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric()))
        .filter(|word| {
            word.strip_prefix('D')
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .collect()
}

#[test]
fn all_and_topic_detail_render_the_shared_board_and_checkpoint_fields() {
    let mut rig = Rig::new("tp2-fields");
    parity_fixture(&rig);
    memo_records(
        &rig,
        &[
            (
                "release",
                "state: moving | title: Previous title | what: Previous checkpoint",
            ),
            (
                "release",
                "state: closed | title: Release controls | what: Migration policy | last: Staging passed | next: Run canary | src: issue-42",
            ),
            ("review", "state: moving | title: Review checkpoint"),
        ],
    );
    board(
        &rig,
        b"DECIDE\nD82 | Confirm again #release\nD4 | Ship canary? 1) Yes 2) Wait (recommend 2) #release\nD10 | Untagged question #reserved\nD11 | Review only #review\nD19 | Hold choice? 1) Go 2) Hold #reserved\n",
    );
    let shared = topics::collect(&rig.root.0, &mut topics::Sticky::default());
    let collector_ids: Vec<_> = shared
        .decide
        .iter()
        .map(|item| item.item.to_string())
        .collect();
    let wire = web_state(&rig.root.0);
    let wire_ids: Vec<_> = array(wire.get("desk").expect("wire desk"), "decide")
        .iter()
        .map(|item| item.get_str("item").expect("wire decision id"))
        .collect();

    rig.read_topics();
    let frame = rig.frame(WIDTH, 60);
    let left = column_text(&frame, 0, LIST);
    let all = detail_text(&frame);
    assert!(left.starts_with("Topics 2 · All"), "{left}");
    assert!(all.contains("Decisions 5"), "{all}");
    assert_eq!(decision_ids(&all), ["D4", "D10", "D11", "D19", "D82"]);
    assert_eq!(decision_ids(&all), collector_ids);
    assert_eq!(decision_ids(&all), wire_ids);
    for token in [
        "D10 Untagged question",
        "D19 Hold choice?",
        "1) Go",
        "2) Hold",
    ] {
        assert!(all.contains(token), "missing {token:?}:\n{all}");
    }
    assert!(!all.contains("reserved"), "{all}");
    assert!(!all.contains("DECIDE"), "{all}");

    rig.click(cell(&frame, "Release controls"));
    let selected = detail_text(&rig.frame(WIDTH, 60));
    assert_eq!(decision_ids(&selected), ["D4", "D82"], "{selected}");
    for token in [
        "Release controls",
        "#release",
        "Needs you",
        "Ship canary?",
        "1) Yes",
        "What",
        "Migration policy",
        "Last",
        "Staging passed",
        "Next",
        "Run canary",
        "Sources",
        "issue-42",
        "Earlier records",
        "Previous checkpoint",
    ] {
        assert!(selected.contains(token), "missing {token:?}:\n{selected}");
    }
    assert!(
        selected.lines().any(|row| row
            .split_once("reviewed ")
            .is_some_and(|(_, age)| !age.trim().is_empty())),
        "missing review age:\n{selected}"
    );
    assert!(
        selected
            .lines()
            .any(|row| row.contains("2) Wait") && row.contains("recommended")),
        "{selected}"
    );
    assert!(
        !selected.contains("Untagged question") && !selected.contains("Review only"),
        "{selected}"
    );

    let frame = rig.frame(WIDTH, 60);
    rig.click(cell(&frame, "Review checkpoint"));
    let review = detail_text(&rig.frame(WIDTH, 60));
    assert_eq!(decision_ids(&review), ["D11"], "{review}");
    for token in ["Asks", "open owner question", ASK_ID] {
        assert!(review.contains(token), "missing {token:?}:\n{review}");
    }

    let frame = rig.frame(WIDTH, 60);
    rig.click(cell(&frame, "Topics 2"));
    assert_eq!(detail_text(&rig.frame(WIDTH, 60)), all);
}

#[test]
fn the_row_of_untagged_decisions_opens_all_also_from_a_folded_or_hidden_detail() {
    let mut rig = Rig::new("tp2-untagged");
    rig.memo(&[("release", "Release controls", "moving")]);
    board(&rig, b"DECIDE\nD10 | Untagged question\n");
    rig.read_topics();

    // A selected topic's card has no such decision, and D folds the detail.
    let wide = rig.frame(WIDTH, HEIGHT);
    rig.click(list_cell(&wide, "Release controls"));
    bytes(&mut rig.app, b"D");
    let folded = rig.frame(WIDTH, HEIGHT);
    rig.click(list_cell(&folded, "1 decision without a topic"));
    let all = detail_text(&rig.frame(WIDTH, HEIGHT));
    assert_eq!(decision_ids(&all), ["D10"], "{all}");

    // One slot: the list holds it, and the row hands it to the detail.
    rig.key(Key::Escape);
    let _ = rig.frame(120, HEIGHT);
    rig.key(Key::Tab);
    let narrow = rig.frame(120, HEIGHT);
    rig.click(list_cell(&narrow, "Release controls"));
    let narrow = rig.frame(120, HEIGHT);
    rig.click(list_cell(&narrow, "1 decision without a topic"));
    let slot = rig.frame(120, HEIGHT);
    no_list(&slot);
    assert_eq!(decision_ids(&column_text(&slot, 0, LIST)), ["D10"]);
}

#[test]
fn a_seat_matched_board_with_no_topics_still_shows_all_decisions() {
    let mut rig = Rig::new("tp2-board-only");
    board(&rig, b"DECIDE\nD28 | Untagged board-only question\n");
    rig.read_topics();
    let frame = rig.frame(WIDTH, HEIGHT);
    no_list(&frame);
    assert_eq!(rig.chat_width(), WIDTH - DETAIL - 4);
    let detail = detail_text(&frame);
    assert_eq!(decision_ids(&detail), ["D28"], "{detail}");
    assert!(detail.contains("Untagged board-only question"), "{detail}");
    assert!(cell(&frame, CHAT).0 < LIST);
}

#[test]
fn default_columns_fit_exactly_and_the_shared_slot_keeps_the_chat_floor() {
    let mut rig = opened("tp2-widths");
    let both = rig.frame(136, HEIGHT);
    assert_eq!(cell(&both, "Topics 1"), (0, 0));
    assert_eq!(both[(LIST - 1, 0)].symbol(), "│");
    assert_eq!(both[(136 - DETAIL, 0)].symbol(), "│");
    assert!(cell(&both, "Decisions").0 > 136 - DETAIL);
    assert_eq!(rig.chat_width(), 60 - 4);

    bytes(&mut rig.app, b"D");
    let list_only = rig.frame(136, HEIGHT);
    assert!(!text(&list_only).contains("No decisions"));
    assert_eq!(rig.chat_width(), 136 - LIST - 4);
    rig.click(cell(&list_only, "D decisions"));
    let restored = rig.frame(136, HEIGHT);
    assert!(cell(&restored, "Decisions").0 > 136 - DETAIL);
    assert_eq!(rig.chat_width(), 60 - 4);

    for (width, height) in [(135, HEIGHT), (92, 20)] {
        let list = rig.frame(width, height);
        assert_eq!(cell(&list, "Topics 1"), (0, 0));
        assert!(!text(&list).contains("No decisions"));
        assert_eq!(rig.chat_width(), width - LIST - 4);
        rig.key(Key::Tab);
        rig.key(Key::Tab);
        let detail = rig.frame(width, height);
        no_list(&detail);
        assert!(cell(&detail, "Decisions").0 < LIST - 1);
        assert_eq!(detail[(LIST - 1, 0)].symbol(), "│");
        assert_eq!(rig.chat_width(), width - LIST - 4);
        rig.key(Key::Tab);
        let chat = rig.frame(width, height);
        assert!(
            cell(&chat, "Decisions").0 < LIST - 1,
            "chat keeps the last slot view"
        );
        rig.key(Key::Tab);
        rig.key(Key::Escape);
    }
    for (width, height, note) in [(91, 20, "topics need 92"), (136, 19, "topics need 20 rows")] {
        let frame = rig.frame(width, height);
        no_list(&frame);
        assert!(!text(&frame).contains("No decisions"));
        cell(&frame, note);
        assert_eq!(rig.chat_width(), width - 4);
    }
}

fn real_refresh(rig: &mut Rig) {
    let deadline = Instant::now() + WAIT;
    loop {
        let answer = rig
            .receive(deadline.saturating_duration_since(Instant::now()))
            .expect("the next scheduled collector snapshot");
        if let Answer::Topics(read) = answer {
            rig.app.answer(Answer::Topics(read));
            return;
        }
    }
}

#[test]
fn refresh_keeps_the_slug_across_a_group_change_and_drops_a_vanished_selection() {
    let mut rig = Rig::new("tp2-refresh");
    rig.memo(&[
        ("alpha", "Alpha row", "moving"),
        ("target", "Target row", "moving"),
    ]);
    rig.read_topics();
    let old = rig.frame(WIDTH, HEIGHT);
    let old_target = list_cell(&old, "Target row");
    rig.click(old_target);
    let selected = detail_text(&rig.frame(WIDTH, HEIGHT));
    assert!(
        selected.contains("#target") && selected.contains("Moving"),
        "{selected}"
    );

    rig.memo(&[
        ("alpha", "Alpha row", "moving"),
        ("target", "Target revised", "needs"),
    ]);
    real_refresh(&mut rig);
    let new = rig.frame(WIDTH, HEIGHT);
    assert_ne!(
        list_cell(&new, "Target revised").1,
        old_target.1,
        "control: the row moved"
    );
    let current = detail_text(&new);
    for token in ["#target", "Target revised", "Needs you"] {
        assert!(current.contains(token), "missing {token:?}:\n{current}");
    }

    rig.memo(&[("alpha", "Alpha row", "moving")]);
    real_refresh(&mut rig);
    let all = detail_text(&rig.frame(WIDTH, HEIGHT));
    assert!(
        all.contains("No decisions") && !all.contains("#target"),
        "{all}"
    );
}

#[test]
fn a_delayed_click_selects_the_slug_drawn_before_a_reordering_refresh() {
    let mut rig = Rig::new("tp2-stale-click");
    rig.memo(&[
        ("alpha", "Alpha row", "moving"),
        ("beta", "Beta row", "moving"),
        ("gamma", "Gamma row", "moving"),
        ("sigma", "Sigma row", "moving"),
        ("target", "Target row", "moving"),
    ]);
    rig.read_topics();
    let old = rig.frame(WIDTH, HEIGHT);
    let target = list_cell(&old, "Target row");
    let made = Instant::now();

    rig.memo(&[
        ("alpha", "Alpha row", "moving"),
        ("beta", "Beta row", "moving"),
        ("gamma", "Gamma row", "moving"),
        ("sigma", "Sigma row", "moving"),
        ("target", "Target row", "needs"),
    ]);
    real_refresh(&mut rig);
    let fresh = rig.frame(WIDTH, HEIGHT);
    assert_ne!(
        list_cell(&fresh, "Target row").1,
        target.1,
        "control: the row moved"
    );
    assert!(
        ["Alpha row", "Beta row", "Gamma row", "Sigma row"]
            .into_iter()
            .any(|label| list_cell(&fresh, label).1 == target.1),
        "control: a different card now occupies the old row"
    );
    rig.press(MouseKind::Click, target, made);
    rig.press(MouseKind::Release, target, Instant::now());
    let current = detail_text(&rig.frame(WIDTH, HEIGHT));
    assert!(current.contains("#target"), "{current}");

    let old = rig.frame(WIDTH, HEIGHT);
    let target = list_cell(&old, "Target row");
    let made = Instant::now();
    rig.memo(&[("alpha", "Alpha row", "needs")]);
    real_refresh(&mut rig);
    let fresh = rig.frame(WIDTH, HEIGHT);
    assert_eq!(list_cell(&fresh, "Alpha row").1, target.1);
    rig.press(MouseKind::Click, target, made);
    rig.press(MouseKind::Release, target, Instant::now());
    let current = detail_text(&rig.frame(WIDTH, HEIGHT));
    assert!(
        current.contains("No decisions") && !current.contains("#alpha"),
        "{current}"
    );
}

#[test]
fn list_focus_previews_on_cursor_steps_and_enter_transfers_the_keys() {
    let mut rig = Rig::new("tp2-list-keys");
    add_second_main_row(&mut rig);
    let topics: Vec<_> = (0..35)
        .map(|number| (format!("topic-{number:02}"), format!("Item {number:02}")))
        .collect();
    let rows: Vec<_> = topics
        .iter()
        .map(|(slug, title)| (slug.as_str(), title.as_str(), "moving"))
        .collect();
    rig.memo(&rows);
    rig.turned();
    rig.read_topics();
    let _ = rig.frame(WIDTH, 20);
    rig.key(Key::Enter);
    bytes(&mut rig.app, b"keep this unfinished draft");
    rig.key(Key::Escape);
    assert!(!rig.app.composing());
    let _ = rig.frame(WIDTH, 20);
    let draft = panel_draft(&mut rig.app);
    assert_eq!(draft, "keep this unfinished draft");
    let journal = crate::store::open(&rig.dir()).container();
    rig.key(Key::PageUp);
    let _ = rig.frame(WIDTH, 20);
    let chat = turn_state(&mut rig.app);
    assert!(
        chat.1 > 0,
        "the chat was scrolled before the topic cursor moved"
    );

    rig.key(Key::Tab);
    for (key, token) in [
        (Key::Text(b"j".to_vec()), "#topic-00"),
        (Key::Down, "#topic-01"),
        (Key::Up, "#topic-00"),
        (Key::Text(b"k".to_vec()), "No decisions"),
    ] {
        rig.key(key);
        let frame = rig.frame(WIDTH, 20);
        let detail = detail_text(&frame);
        assert!(detail.contains(token), "missing {token:?}:\n{detail}");
        assert_eq!(
            cell(&frame, "Topics 35"),
            (0, 0),
            "the full panel stays in place"
        );
        assert_eq!(panel_draft(&mut rig.app), draft);
        assert!(!rig.app.composing());
        assert!(rig.app.queued.is_empty());
    }

    rig.key(Key::PageDown);
    let page = rig.frame(WIDTH, 20);
    let preview = detail_text(&page);
    assert!(
        preview.contains("#topic-") && !preview.contains("#topic-00"),
        "{preview}"
    );
    let shown = column_text(&page, 0, LIST);
    let (_, title) = topics
        .iter()
        .find(|(slug, _)| preview.contains(&format!("#{slug}")))
        .expect("a topic in the fixture is previewed");
    assert!(
        shown.contains(title.as_str()),
        "the selected topic stays in sight: {shown}"
    );
    rig.key(Key::PageUp);
    let first = rig.frame(WIDTH, 20);
    assert!(detail_text(&first).contains("No decisions"));
    assert_eq!(panel_draft(&mut rig.app), draft);
    assert_eq!(crate::store::open(&rig.dir()).container(), journal);

    rig.key(Key::Down);
    let preview = detail_text(&rig.frame(WIDTH, 20));
    assert!(preview.contains("#topic-00"));
    rig.key(Key::Enter);
    assert!(!rig.app.composing());
    rig.key(Key::Down);
    let detail = detail_text(&rig.frame(WIDTH, 20));
    assert!(
        detail.contains("#topic-00") && !detail.contains("#topic-01"),
        "{detail}"
    );
    rig.key(Key::Escape);
    assert!(
        rig.app.orch.panel.is_some(),
        "first Esc gives the keys back to chat"
    );
    rig.key(Key::Escape);
    assert!(rig.app.orch.panel.is_none(), "second Esc closes the panel");

    bytes(&mut rig.app, b"O");
    let reopened = rig.frame(WIDTH, 20);
    if !row_text(&reopened, 0).contains("F side") {
        bytes(&mut rig.app, b"F");
    }
    cell(&rig.frame(WIDTH, 20), "F side");
    rig.key(Key::Down);
    cell(&rig.frame(WIDTH, 20), "F full");
}

#[test]
fn detail_scroll_is_clamped_inside_its_cells_and_tab_skips_a_folded_list() {
    let mut rig = Rig::new("tp2-scroll");
    let words = (0..240)
        .map(|number| format!("part-{number:03}"))
        .collect::<Vec<_>>()
        .join(" ");
    memo_records(
        &rig,
        &[(
            "long",
            &format!("state: moving | title: Long checkpoint | what: {words}"),
        )],
    );
    rig.turned();
    rig.read_topics();
    let first = rig.frame(WIDTH, 20);
    rig.click(cell(&first, "Long checkpoint"));
    bytes(&mut rig.app, b"T");
    let before = rig.frame(WIDTH, 20);
    no_list(&before);
    let first = detail_text(&before);
    assert!(
        first.contains("part-000") && !first.contains("part-239"),
        "{first}"
    );
    let chat = turn_state(&mut rig.app);

    rig.key(Key::Tab);
    rig.key(Key::PageDown);
    let page = rig.frame(WIDTH, 20);
    let middle = detail_text(&page);
    assert_ne!(middle, first);
    assert!(!middle.contains("part-000"), "{middle}");
    rig.press(MouseKind::WheelDown, (WIDTH - 10, 10), Instant::now());
    let wheel = rig.frame(WIDTH, 20);
    assert_ne!(detail_text(&wheel), middle);
    for _ in 0..12 {
        rig.key(Key::PageDown);
    }
    let bottom = rig.frame(WIDTH, 20);
    assert!(detail_text(&bottom).contains("part-239"));
    rig.key(Key::PageDown);
    let clamped = rig.frame(WIDTH, 20);
    assert_eq!(detail_text(&clamped), detail_text(&bottom));
    assert_eq!(turn_state(&mut rig.app), chat);

    for y in 1..20 {
        for x in 0..WIDTH - DETAIL {
            assert_eq!(
                before[(x, y)],
                clamped[(x, y)],
                "chat cell ({x}, {y}) changed"
            );
        }
    }
}

#[test]
fn composing_keeps_its_draft_and_writer_through_column_clicks_and_tab() {
    let mut rig = opened("tp2-compose");
    let frame = rig.frame(WIDTH, HEIGHT);
    let topic = cell(&frame, "Release controls");
    assert!(cell(&frame, "Decisions").0 >= WIDTH - DETAIL);
    rig.key(Key::Enter);
    bytes(&mut rig.app, b"unfinished");
    let journal = crate::store::open(&rig.dir()).container();

    rig.key(Key::Tab);
    bytes(&mut rig.app, b"DT");
    let expected = "unfinishedDT";
    let _ = rig.frame(WIDTH, HEIGHT);
    assert_eq!(
        rig.app.writer_input().map(Input::draft).as_deref(),
        Some(expected)
    );
    rig.click(topic);
    let selected = rig.frame(WIDTH, HEIGHT);
    assert!(detail_text(&selected).contains("#release"));
    let title = cell(&selected, "#release");
    rig.click(title);
    let after = rig.frame(WIDTH, HEIGHT);

    assert!(text(&after).contains(expected));
    assert!(rig.app.composing());
    assert_eq!(rig.app.writer_name(), Some(ORCH));
    assert_eq!(
        rig.app.writer_input().map(Input::draft).as_deref(),
        Some(expected)
    );
    assert!(rig.app.queued.is_empty());
    assert_eq!(crate::store::open(&rig.dir()).container(), journal);
}

#[test]
fn an_unreadable_checkpoint_draws_its_raw_text_in_clean_cells() {
    let mut rig = Rig::new("tp2-unreadable");
    memo_records(
        &rig,
        &[(
            "broken",
            "title: Broken checkpoint | state: invalid | RAWSTART\x1b[0m\u{202e}\x07 界 RAWEND",
        )],
    );
    rig.read_topics();
    let frame = rig.frame(WIDTH, HEIGHT);
    rig.click(cell(&frame, "Broken checkpoint"));
    let shown = rig.frame(WIDTH, HEIGHT);
    let detail = detail_text(&shown);
    assert!(detail.contains("Unreadable checkpoint"), "{detail}");
    for token in ["RAWSTART", "RAWEND", "界"] {
        assert!(detail.contains(token), "missing {token:?}:\n{detail}");
    }
    assert!(
        !detail
            .chars()
            .any(|ch| (ch.is_control() && ch != '\n') || ch == '\u{202e}'),
        "{detail:?}"
    );
    assert!(!column_text(&shown, LIST, WIDTH - DETAIL).contains("RAWSTART"));
}

#[test]
fn early_tab_replays_once_through_the_fleet_and_only_focuses_a_standing_column() {
    for have_topics in [false, true] {
        let mut rig = Rig::new("tp2-early-tab");
        rig.memo(&[("release", "Release controls", "moving")]);
        if have_topics {
            rig.read_topics();
        } else {
            let _ = rig.frame(WIDTH, HEIGHT);
        }
        let fleet = read_of(&rig.app, &[("api", ID), (ORCH, ID)]);
        rig.app.fleeted = false;
        bytes(&mut rig.app, b"\t");
        assert!(matches!(rig.app.early.as_slice(), [(Key::Tab, _)]));
        rig.app.answer(Answer::Fleet(fleet));
        assert!(rig.app.early.is_empty());

        if !have_topics {
            rig.read_topics();
        }
        let before = detail_text(&rig.frame(WIDTH, HEIGHT));
        assert!(before.contains("No decisions"), "{before}");
        rig.key(Key::Enter);
        let after = detail_text(&rig.frame(WIDTH, HEIGHT));
        assert_eq!(after, before);
        assert_eq!(
            rig.app.composing(),
            !have_topics,
            "Enter acts on the focus set by replay"
        );
    }
}

#[test]
fn detail_only_keeps_polling_and_folding_both_columns_idles_the_reader() {
    let mut rig = opened("tp2-polling");
    let _ = rig.frame(WIDTH, HEIGHT);
    bytes(&mut rig.app, b"T");
    let only_detail = rig.frame(WIDTH, HEIGHT);
    no_list(&only_detail);
    assert!(detail_text(&only_detail).contains("No decisions"));
    assert_eq!(rig.chat_width(), WIDTH - DETAIL - 4);
    board(&rig, b"DECIDE\nD29 | Refreshed while the list was folded\n");
    real_refresh(&mut rig);
    let after = detail_text(&rig.frame(WIDTH, HEIGHT));
    assert_eq!(decision_ids(&after), ["D29"], "{after}");

    bytes(&mut rig.app, b"D");
    let both_folded = rig.frame(WIDTH, HEIGHT);
    no_list(&both_folded);
    assert_eq!(rig.chat_width(), WIDTH - 4);
    assert!(!detail_text(&both_folded).contains("D29"));
    let until = Instant::now() + Duration::from_secs(6);
    while Instant::now() < until {
        let answer = rig.receive(until.saturating_duration_since(Instant::now()));
        assert!(
            !matches!(answer, Some(Answer::Topics(_))),
            "the reader scheduled another topic read with both columns folded"
        );
    }

    bytes(&mut rig.app, b"D");
    let _ = rig.frame(WIDTH, HEIGHT);
    real_refresh(&mut rig);
    assert_eq!(
        decision_ids(&detail_text(&rig.frame(WIDTH, HEIGHT))),
        ["D29"]
    );
}
