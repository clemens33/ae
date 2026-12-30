//! Acceptance of the slice fleetgrow: a run goes on in its folder when items were only appended.
//!
//! ORACLE: the contract of the slice. The answers and the call counts come from the fake clients,
//! and the manifest of a grown folder from a fresh run of the longer list.

use std::path::Path;

use super::fleetsay_spec::{into, openings, status};
use super::{HANGS, Rig, answer, byte_tree, read, recorded, rows, statuses};

/// The end of the start line of a run that goes on.
fn left(kept: usize, todo: usize) -> String {
    format!("; {kept} finished answers kept, {todo} to do")
}

/// Kills: a second payment for a finished answer, a failed job that is forgotten, a new item with
/// the seat of another place, and a manifest that a fresh run would not write.
#[test]
fn appended_items_go_on_in_the_same_folder() {
    let rig = Rig::new("fg1");
    let dir = rig.path("project/o");
    rig.act("plan/broken", "", "not today\n", 1);
    let items = rig.list("items", &["topic-1", "broken", "topic-3"]);
    into(&rig, "o", &items, "opus,sol", &[]);
    assert_eq!(statuses(&dir), ["ok", "failed", "ok"], "SETUP");
    let kept = (answer(&dir, 1), answer(&dir, 3));

    rig.forget("plan/broken");
    let mut words = vec!["topic-1", "broken", "topic-3", "topic-4", "topic-5"];
    let items = rig.list("items", &words);
    let ended = into(&rig, "o", &items, "opus,sol", &[]);
    assert_eq!(ended.code, Some(0), "{ended:?}");
    let opening = openings(&ended.err);
    let told = opening.len() == 1
        && opening[0].starts_with("ae fleet: 5 items = 5 jobs, shared by 2 seats, ")
        && opening[0].ends_with(&left(2, 3));
    assert!(told, "the start line: {ended:?}");
    let starts = [1, 2, 3, 4, 5].map(|item| rig.started(item));
    assert_eq!(
        starts,
        [1, 3, 1, 1, 1],
        "two tries of item 2, then one more"
    );
    assert_eq!((answer(&dir, 1), answer(&dir, 3)), kept, "answers stay");
    let seats: Vec<String> = rows(&dir).into_iter().map(|row| row.seat).collect();
    assert_eq!(seats, ["opus", "sol", "opus", "sol", "opus"]);
    let want = "ok 5 failed 0 timeout 0 limit 0 skipped 0 o\n";
    assert_eq!(status(&rig, "o").out, want);

    let fresh = into(&rig, "fresh", &items, "opus,sol", &[]);
    assert_eq!(fresh.code, Some(0), "{fresh:?}");
    let manifest = |name: &str| read(&rig.root.join("project").join(name).join("manifest"));
    assert_eq!(manifest("o"), manifest("fresh"));

    // It grows again, and then it is a finished folder like any other.
    words.push("topic-6");
    let items = rig.list("items", &words);
    let before = rig.starts().len();
    for todo in [1, 0] {
        let ended = into(&rig, "o", &items, "opus,sol", &[]);
        assert_eq!(ended.code, Some(0), "{ended:?}");
        let tail = left(6 - todo, todo);
        assert!(openings(&ended.err)[0].ends_with(&tail), "{ended:?}");
    }
    assert_eq!(rig.starts().len(), before + 1, "only item 6 ran");
}

#[test]
fn with_each_every_seat_gets_only_the_appended_item() {
    let rig = Rig::new("fg2");
    let dir = rig.path("project/o");
    let more = ["--each"];
    let items = rig.list("items", &["topic-1", "topic-2"]);
    let first = into(&rig, "o", &items, "opus,sol", &more);
    assert_eq!(first.code, Some(0), "SETUP: {first:?}");
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3"]);
    let ended = into(&rig, "o", &items, "opus,sol", &more);
    assert_eq!(ended.code, Some(0), "{ended:?}");
    assert!(openings(&ended.err)[0].ends_with(&left(4, 2)), "{ended:?}");
    let starts = [1, 2, 3].map(|item| rig.started(item));
    assert_eq!(starts, [2, 2, 2], "two starts per item");
    let mut seats: Vec<String> = rows(&dir)
        .into_iter()
        .filter(|row| row.item == 3)
        .map(|row| row.seat)
        .collect();
    seats.sort();
    assert_eq!(seats, ["opus", "sol"], "each seat once");
}

/// Kills: a folder that no list fits after a stop, because only one of its files has grown.
#[test]
fn a_grown_run_that_was_stopped_goes_on() {
    let rig = Rig::new("fg3");
    let dir = rig.path("project/o");
    let items = rig.list("items", &["topic-1"]);
    let first = into(&rig, "o", &items, "opus", &[]);
    assert_eq!(first.code, Some(0), "SETUP: {first:?}");
    rig.write("plan/hang/run", HANGS);
    let items = rig.list("items", &["topic-1", "hang", "topic-3"]);
    let call = [
        "fleet", "run", "--items", &items, "--using", "opus", "--jobs", "1", "--out", "o",
    ];
    let mut run = rig.call(&call, &[]);
    run.until("the appended item runs", || rig.ticks() > 0);
    run.signal("-INT");
    run.end();
    let want = "ok 1 failed 0 timeout 0 limit 0 skipped 0 o\n2 hang\n  no result yet\n3 topic-3\n  no result yet\n";
    assert_eq!(status(&rig, "o").out, want);
    rig.forget("plan/hang");
    into(&rig, "o", &items, "opus", &[]).completed(&dir, 3);
    let starts = [1, 2, 3].map(|item| rig.started(item));
    assert_eq!(starts, [1, 2, 1], "the first answer was never paid again");
}

/// Kills: a manifest that grows before the folder is locked.
#[test]
fn a_busy_folder_does_not_grow() {
    let rig = Rig::new("fg4");
    let dir = rig.path("project/o");
    rig.write(
        "plan/wait/run",
        "i=0; while [ ! -e \"$root/go\" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done\n",
    );
    let short = rig.list("short", &["topic-1", "wait"]);
    let longer = rig.list("longer", &["topic-1", "wait", "topic-3"]);
    let call = [
        "fleet", "run", "--items", &short, "--using", "opus", "--out", "o",
    ];
    let mut first = rig.call(&call, &[]);
    first.until("one item finished and one running", || {
        rig.started(2) == 1 && recorded(&dir, 1)
    });
    let manifest = Path::new(&dir).join("manifest");
    let before = read(&manifest);
    let second = into(&rig, "o", &longer, "opus", &[]);
    let after = read(&manifest);
    rig.write("go", "");
    assert_eq!(first.end().code, Some(0));
    let want = "ae fleet: o: a run is still active in this folder. See ae fleet status o\n";
    assert_eq!((second.code, second.err.as_str()), (Some(1), want));
    assert_eq!(after, before, "the manifest of the active run");
    into(&rig, "o", &longer, "opus", &[]).completed(&dir, 3);
    assert_eq!(rig.starts().len(), 3, "one start per item");
}

/// The control, green before and after: a list that is not the old one with new lines behind it.
/// Kills: a comparison of the lengths, of the set of items, or of the joined text.
#[test]
fn a_list_that_only_looks_longer_is_refused() {
    let rig = Rig::new("fg5");
    let items = rig.list("items", &["topic-1", "topic-2", "topic-3"]);
    let first = into(&rig, "o", &items, "opus,sol", &[]);
    assert_eq!(first.code, Some(0), "SETUP: {first:?}");
    let project = rig.root.join("project/o");
    let before = byte_tree(&project);
    let cases: [(&[&str], usize); 5] = [
        (&["topic-0", "topic-1", "topic-2", "topic-3"], 1),
        (&["topic-1", "topic-3", "topic-2", "topic-4"], 2),
        (&["topic-1", "topic-9", "topic-3", "topic-4"], 2),
        (&["topic-1", "topic-2", "topic-3topic-4"], 3),
        (&["topic-1", "topic-2", "topic-31", "topic-4"], 3),
    ];
    for (words, at) in cases {
        let list = rig.list("items", words);
        let ended = into(&rig, "o", &list, "opus,sol", &[]);
        let want = format!(
            "ae fleet: o: the items changed from item {at} on (3 before, {} now). Take a new --out, or a file with only the new items\n",
            words.len()
        );
        assert_eq!((ended.code, ended.err), (Some(1), want), "{words:?}");
    }
    let longer = rig.list("items", &["topic-1", "topic-2", "topic-3", "topic-4"]);
    for (using, more) in [
        ("sol,opus", &[][..]),
        ("opus", &[][..]),
        ("opus,sol", &["--each"][..]),
    ] {
        let ended = into(&rig, "o", &longer, using, more);
        let want = "ae fleet: o: the items changed from item 4 on (3 before, 4 now) and the prompt or the seats changed. Take a new --out\n";
        assert_eq!((ended.code, ended.err.as_str()), (Some(1), want));
    }
    assert_eq!(rig.starts().len(), 3, "no client started");
    assert_eq!(byte_tree(&project), before, "the folder stays as it is");
}

/// The list that a folder has outgrown is a changed list.
#[test]
fn the_old_list_of_a_grown_folder_is_refused() {
    let rig = Rig::new("fg6");
    let short = rig.list("short", &["topic-1"]);
    let longer = rig.list("longer", &["topic-1", "topic-2"]);
    into(&rig, "o", &short, "opus", &[]);
    let grown = into(&rig, "o", &longer, "opus", &[]);
    assert_eq!(grown.code, Some(0), "{grown:?}");
    let project = rig.root.join("project/o");
    let before = byte_tree(&project);
    let ended = into(&rig, "o", &short, "opus", &[]);
    let want = "ae fleet: o: the items changed from item 2 on (2 before, 1 now). Take a new --out, or a file with only the new items\n";
    assert_eq!((ended.code, ended.err.as_str()), (Some(1), want));
    assert_eq!(byte_tree(&project), before, "the folder stays as it is");
}
