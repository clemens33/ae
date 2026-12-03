//! Topic selection at the panel's real key, mouse, frame and composer seams.

use super::*;

const DETAIL: u16 = 44;
const TALL: u16 = 60;

fn chat(frame: &Buffer) -> String {
    (0..frame.area.height)
        .map(|y| {
            (LIST..WIDTH - DETAIL)
                .map(|x| frame[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn load(rig: &mut Rig, seq: u64, rows: &[&str]) {
    let Answer::View(mut view) = view(ORCH, ID, seq, CHAT) else {
        panic!("fixture returns a lane");
    };
    view.lane.items = (0_i64..)
        .zip(rows.iter())
        .map(|(time, body)| said(body, time))
        .collect();
    rig.app.answer(Answer::View(view));
}

fn assert_in_order(shown: &str, markers: &[&str]) {
    let mut remaining = shown;
    for marker in markers {
        let (_, after) = remaining
            .split_once(marker)
            .unwrap_or_else(|| panic!("missing or out-of-order marker {marker:?}:\n{shown}"));
        remaining = after;
    }
}

fn assert_absent(shown: &str, markers: &[&str]) {
    for marker in markers {
        assert!(!shown.contains(marker), "unexpected {marker:?}:\n{shown}");
    }
}

fn has_filter_line(shown: &str, tag: &str) -> bool {
    shown.lines().any(|line| {
        let line = line.to_ascii_lowercase();
        line.contains(tag)
            && ["clear", "all", "esc"]
                .iter()
                .any(|hint| line.contains(hint))
    })
}

#[test]
fn the_topic_cursor_filters_the_chat_with_web_tag_membership_and_all_restores_it() {
    let mut rig = opened("appchat-membership");
    let late_tag = format!("Late token {}#release", "context ".repeat(70));
    let bodies = [
        "#release: First match",
        "Bare message",
        "Inline token x#release",
        "Longer token #release-next",
        "Wrong suffix #release_look",
        late_tag.as_str(),
        "Last match #review #release.",
    ];
    let markers = [
        "First match",
        "Bare message",
        "Inline token",
        "Longer token",
        "Wrong suffix",
        "Late token",
        "Last match",
    ];
    load(&mut rig, 101, &bodies);
    let all = rig.frame(WIDTH, TALL);
    let all_chat = chat(&all);
    assert_in_order(&all_chat, &markers);

    rig.key(Key::Tab);
    rig.key(Key::Down);
    let filtered = rig.frame(WIDTH, TALL);
    let filtered_chat = chat(&filtered);
    assert_in_order(&filtered_chat, &["First match", "Last match"]);
    assert_absent(&filtered_chat, &markers[1..6]);
    assert!(
        has_filter_line(&filtered_chat, "#release"),
        "{filtered_chat}"
    );

    rig.click(cell(&filtered, "Topics 1"));
    let restored = chat(&rig.frame(WIDTH, TALL));
    assert_in_order(&restored, &markers);
    assert!(!has_filter_line(&restored, "#release"), "{restored}");
}

#[test]
fn a_sparse_topic_finds_held_turns_and_follows_a_new_lane_read() {
    let mut rig = opened("appchat-sparse");
    let mut bodies = vec!["Common stream turn"; 100];
    bodies.insert(0, "Held matching turn #release");
    load(&mut rig, 101, &bodies);
    let all = rig.frame(WIDTH, HEIGHT);
    let all_chat = chat(&all);
    assert!(all_chat.contains("Common stream turn"), "{all_chat}");
    assert_absent(&all_chat, &["Held matching turn"]);

    rig.click(cell(&all, "Release controls"));
    let filtered = chat(&rig.frame(WIDTH, HEIGHT));
    assert_in_order(&filtered, &["Held matching turn"]);
    assert_absent(&filtered, &["Common stream turn"]);

    bodies.extend(["New ordinary turn", "Newest matching turn #release"]);
    load(&mut rig, 102, &bodies);
    let updated = chat(&rig.frame(WIDTH, HEIGHT));
    assert_in_order(&updated, &["Held matching turn", "Newest matching turn"]);
    assert_absent(&updated, &["Common stream turn", "New ordinary turn"]);
}

#[test]
fn an_empty_topic_explains_the_empty_chat_and_keeps_the_untagged_draft_and_send() {
    let mut rig = opened("appchat-composer");
    let all = rig.frame(WIDTH, HEIGHT);
    assert!(chat(&all).contains(CHAT));
    rig.key(Key::Enter);
    bytes(&mut rig.app, b"unchanged ");
    let writing = rig.frame(WIDTH, HEIGHT);
    rig.click(cell(&writing, "Release controls"));
    bytes(&mut rig.app, b"draft DT");
    let filtered = chat(&rig.frame(WIDTH, HEIGHT));

    let draft = "unchanged draft DT";
    assert!(filtered.contains(draft), "{filtered}");
    assert_eq!(rig.app.writer_name(), Some(ORCH));
    assert_eq!(
        rig.app.writer_input().map(Input::draft).as_deref(),
        Some(draft)
    );

    rig.key(Key::Enter);
    let [ask] = rig.app.queued.as_slice() else {
        panic!("Enter must queue exactly one panel ask");
    };
    assert_eq!(ask.about, ORCH);
    assert_eq!(ask.raw, draft.as_bytes());
    assert_eq!(ask.body, draft);

    assert_absent(&filtered, &[CHAT]);
    assert!(has_filter_line(&filtered, "#release"), "{filtered}");
    let empty_lines = filtered
        .lines()
        .map(str::to_ascii_lowercase)
        .filter(|line| {
            ["no ", "none", "empty"]
                .iter()
                .any(|word| line.contains(word))
                && ["turn", "match", "message", "tag"]
                    .iter()
                    .any(|word| line.contains(word))
        })
        .count();
    assert_eq!(empty_lines, 1, "{filtered}");
}
