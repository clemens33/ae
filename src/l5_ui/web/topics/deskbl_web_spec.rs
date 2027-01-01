//! The web column reads `desk-record` only. A sidecar cannot become a decision.

#![allow(
    clippy::expect_used,
    reason = "failed acceptance fixtures need a label"
)]

use std::path::PathBuf;

use super::{Column, Seat, decide_waits};
use crate::desk::RECORD_FILE;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from(format!("/tmp/ae-deskbl-{}-web-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create scratch");
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn column_for(scratch: &Scratch) -> Column {
    let seat = Seat {
        name: "orchestrator".to_owned(),
        dir: scratch.0.clone(),
        uuid: "deskbl-fixture".to_owned(),
    };
    let mut column = Column::default();
    decide_waits(&seat, (&[], true), &mut column);
    column
}

#[test]
fn the_web_column_lists_decide_items_and_ignores_the_backlog_file() {
    let scratch = Scratch::new();
    std::fs::write(
        scratch.0.join(RECORD_FILE),
        "ae-desk 1\nupdated 2026-11-20T08:40:12Z\nD1\turgent\n",
    )
    .expect("write record");
    std::fs::write(
        scratch.0.join("desk-backlog"),
        "ae-desk-backlog 1\nB4\t2026-11-20T08:40:12Z\t(was D17) secret parked\n",
    )
    .expect("write sidecar");
    let column = column_for(&scratch);
    assert!(column.gaps.is_empty(), "{:?}", column.gaps);
    assert_eq!(column.decide.len(), 1);
    assert_eq!(column.decide[0].text, "urgent");
    let leaked = |text: &str| text.contains("secret parked") || text.contains("was D17");
    assert!(column.decide.iter().all(|item| !leaked(&item.text)));
    assert!(column.untagged.iter().all(|wait| !leaked(&wait.text)));
    assert!(
        column
            .waits
            .values()
            .flatten()
            .all(|wait| !leaked(&wait.text))
    );
}

#[test]
fn a_b_line_in_desk_record_does_not_become_a_decide_item() {
    let scratch = Scratch::new();
    std::fs::write(
        scratch.0.join(RECORD_FILE),
        "ae-desk 1\nupdated 2026-11-20T08:40:12Z\nB4\tsecret parked\n",
    )
    .expect("write hostile record");
    let column = column_for(&scratch);
    assert!(
        column
            .decide
            .iter()
            .all(|item| item.text != "secret parked")
    );
    assert!(
        !column.gaps.is_empty(),
        "a B line is not a readable desk-record"
    );
}
