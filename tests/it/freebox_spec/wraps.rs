//! A narrow Claude pane hides the blank after a full row, but that blank uses a cell of the next
//! row. ae must know this before it presses Enter on a text whose Enter was lost: the whole text may
//! go, and a text with one changed line break may not. Claude Code 2.1.358 drew each of these rows.

use super::{Boxed, drawn_box, pair};

const MARK: &str = "⟦ae:msg from lead⟧";

/// The rows of one text below its mark, in a pane of these columns.
struct Case {
    columns: usize,
    rows: [&'static str; 3],
    /// The rows with a line break in place of the blank after the first row.
    edited: &'static [&'static str],
}

const CASES: [Case; 2] = [
    Case {
        columns: 39,
        rows: [
            "The watchdog uses the same delivery",
            "conditions as for earlier",
            "charters.",
        ],
        edited: &[
            "The watchdog uses the same delivery",
            "conditions as for earlier charters.",
        ],
    },
    Case {
        columns: 40,
        rows: [
            "It checks the launch and the journal",
            "under the seat lock, including",
            "after a restart.",
        ],
        edited: &[
            "It checks the launch and the journal",
            "under the seat lock, including after",
            "a restart.",
        ],
    },
];

impl Case {
    fn text(&self) -> String {
        format!("{MARK}\n{}", self.rows.join(" "))
    }

    fn edited_text(&self) -> String {
        let [first, rest @ ..] = &self.rows;
        format!("{MARK}\n{first}\n{}", rest.join(" "))
    }

    /// The seat of `colead` after the Enter of this text was lost. Its next Enter arrives.
    fn lost(&self, tag: &str) -> Boxed {
        let seat = pair(&format!("{tag}{}", self.columns), self.columns);
        seat.lose_enters();
        let (_, said, why) = seat.helper(&["send", seat.agent, &self.rows.join(" ")]);
        assert!(seat.enters() > 0, "the send presses Enter: {said}{why}");
        shows(&seat, &self.rows);
        seat.take_enters();
        seat
    }
}

/// Wait until the box holds the mark and exactly these rows.
fn shows(seat: &Boxed, rows: &[&str]) {
    seat.drawn("the rows of the recorded client", |screen| {
        let (hidden, drawn) = drawn_box(screen);
        hidden == 0
            && drawn
                .split_first()
                .is_some_and(|(mark, text)| mark == MARK && text == rows)
    });
}

/// `resubmit` presses one Enter, and the seat receives the text whole.
fn assert_taken(seat: &Boxed, case: &Case) {
    let lost = seat.enters();
    let (code, said, why) = seat.helper(&["resubmit", seat.agent]);
    assert_eq!(code, Some(0), "{said}{why}\n{}", seat.screen());
    assert_eq!(seat.enters(), lost + 1, "one more Enter");
    assert_eq!(seat.received(), case.text());
}

#[test]
fn resubmit_accepts_a_whole_text_after_a_full_row() {
    for case in &CASES {
        assert_taken(&case.lost("fbwrap"), case);
    }
}

/// Then the same box with ae's own text goes, so the line break was the only reason.
#[test]
fn resubmit_refuses_a_text_with_one_changed_line_break() {
    for case in &CASES {
        let seat = case.lost("fbbreak");
        let lost = seat.enters();
        seat.redraw(&case.edited_text(), MARK);
        shows(&seat, case.edited);
        let (code, said, why) = seat.helper(&["resubmit", seat.agent]);
        assert_eq!(seat.enters(), lost, "no Enter: {code:?} {said}{why}");
        assert_ne!(code, Some(0), "{said}{why}");
        seat.redraw(&case.text(), MARK);
        shows(&seat, &case.rows);
        assert_taken(&seat, case);
    }
}
