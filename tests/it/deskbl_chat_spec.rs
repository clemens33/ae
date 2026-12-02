//! `/board` and `/board backlog` through the real console, with a sidecar on disk.
//!
//! Plan v3 spells the listing command `/board backlog`. The screen is the proof.

use std::fs;

use super::Rig;

fn write_board(rig: &Rig) {
    fs::write(
        rig.tool.dir.join("desk-record"),
        "ae-desk 1\nupdated 2026-11-20T08:40:12Z\nD1\turgent\n",
    )
    .expect("main record");
    fs::write(
        rig.tool.dir.join("desk-backlog"),
        "ae-desk-backlog 1\n\
B4\t2026-11-02T01:00:00Z\t(was D17) parked-origin\n\
B5\t2026-12-01T00:00:00Z\tsecond-parked\n",
    )
    .expect("sidecar");
}

#[test]
fn board_collapses_to_one_line_with_the_count_and_the_oldest_date() {
    let rig = Rig::new("deskbl-line", 130, 40);
    write_board(&rig);
    rig.paste("/board");
    rig.key("Enter");
    let screen = rig.wait("collapsed board", |screen| {
        screen.contains("urgent") && screen.contains("2 parked") && screen.contains("2026-11-02")
    });
    let line = screen
        .lines()
        .find(|line| line.contains("2 parked"))
        .expect("count line");
    assert!(line.contains("BACKLOG"), "{line}");
    assert!(line.contains("2026-11-02"), "{line}");
    assert!(!line.contains("parked-origin"), "{line}");
    assert!(!line.contains("second-parked"), "{line}");
    assert!(!screen.contains("parked-origin"), "{screen}");
    assert!(!screen.contains("second-parked"), "{screen}");
    assert!(screen.contains("urgent"), "{screen}");
}

#[test]
fn board_backlog_lists_the_items() {
    let rig = Rig::new("deskbl-list", 130, 40);
    write_board(&rig);
    let before = rig.screen();
    rig.paste("/board backlog");
    rig.key("Enter");
    let listed = rig.wait("backlog listing", |screen| {
        screen.contains("second-parked") && screen.contains("B5")
    });
    let added: Vec<&str> = listed
        .lines()
        .filter(|line| !before.lines().any(|kept| kept == *line))
        .collect();
    let body = added.join("\n");
    assert!(body.contains("B4"), "{body}");
    assert!(body.contains("(was D17) parked-origin"), "{body}");
    assert!(body.contains("2026-11-02"), "{body}");
    assert!(body.contains("B5"), "{body}");
    assert!(body.contains("second-parked"), "{body}");
    assert!(body.contains("2026-12-01"), "{body}");
    assert!(!body.contains("LIVE"), "{body}");
    rig.paste("/board more");
    rig.key("Enter");
    let refused = rig.wait("other operand", |screen| {
        screen.contains("/board takes no argument")
    });
    assert!(refused.contains("/board takes no argument"), "{refused}");
}
