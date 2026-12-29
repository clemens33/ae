//! FROZEN ACCEPTANCE (sidesplit): ae delivers into the main box of Codex beside an open side chat.
//!
//! The rules of the parent module hold here too: ae pastes into a box that it saw empty, and presses
//! Enter only while that box shows its own paste. Beside a side chat they hold for the main half
//! alone, and only while it has the focus. An Enter with the focus in the side chat would send the
//! message, or the words of a person, into the wrong conversation.
//!
//! `tests/it/sidesplit_spec.rs` pins the readings of these screens. The payloads are those of
//! `tests/fixtures/own-enter/`, pasted into a real Codex beside a side chat.
//!
//! RED on `05f459ae9`, which pastes nothing beside a side chat: every test but the guards. In a pane
//! of 80 columns the side chat stands alone, and there that commit presses Enter on a paste that
//! landed in it. GREEN there, as guards: `lands_at_80_columns`, the two `..._gets_no_paste` tests and
//! `a_message_that_quotes_*`.

use crate::sidesplit_spec::filled;

use super::{
    DEFER, Scene, UNCONFIRMED, every_shape_lands, lands, reached, seat, send, stops, through,
    told_sent,
};

macro_rules! screen {
    ($name:literal, $columns:literal) => {
        include_str!(concat!(
            "../../../fixtures/sidesplit/codex-",
            $name,
            "-0.180.0-",
            $columns,
            "x30.esc"
        ))
    };
}

/// One recorded exchange: the pane before the paste, with it, and after the Enter.
macro_rules! beside {
    ($columns:literal, $payload:literal: $clear:literal, $pasted:literal, $after:literal) => {
        Scene {
            name: concat!("side-", $pasted, "-", $columns),
            tool: "codex",
            size: [$columns, "30"],
            payload: include_str!(concat!("../../../fixtures/own-enter/", $payload, ".txt")),
            clear: screen!($clear, $columns),
            pasted: screen!($pasted, $columns),
            after: screen!($after, $columns),
        }
    };
}

/// The main thread takes 63 of the 100 columns.
const PLAIN: Scene = beside!("100", "plain": "main", "own-plain", "own-sent");
/// Below 100 columns Codex shows one conversation at a time.
const NARROW: Scene = beside!("80", "plain": "main", "own-plain", "own-sent");

/// No side chat is open, and the message quotes the tab bar of one.
const QUOTE: Scene = Scene {
    name: "side-quote-100",
    tool: "codex",
    size: ["100", "30"],
    payload: include_str!("../../../fixtures/sidesplit/quote.txt"),
    clear: screen!("quote-clear", "100"),
    pasted: screen!("quote-own", "100"),
    after: screen!("quote-sent", "100"),
};

// ---- the main box takes messages again ------------------------------------------------------------

#[test]
fn a_message_that_quotes_the_tab_bar_lands_in_a_pane_without_a_side_chat() {
    lands(&QUOTE);
}

/// The side chat shows a table or a directory tree. Its bars stand close behind the divider, also beside
/// the line that ae writes above a message.
#[test]
fn a_table_in_the_side_chat_holds_no_message_back() {
    for (name, words) in [
        ("side-table-100", "  │ a │ b │"),
        ("side-tree-100", "  │   ├── src"),
    ] {
        let drawn = |screen: &str| -> &'static str { filled(screen, words).leak() };
        lands(&Scene {
            name,
            clear: drawn(PLAIN.clear),
            pasted: drawn(PLAIN.pasted),
            after: drawn(PLAIN.after),
            ..PLAIN
        });
    }
}

/// The letters of Hindi fill fewer cells than a count of their characters says, also beside the divider.
#[test]
fn a_message_in_hindi_lands_beside_a_side_chat() {
    lands(&beside!("100", "hindi": "own-flags-sent", "own-hindi", "own-hindi-sent"));
}

#[test]
fn a_message_lands_beside_a_side_chat_at_every_width() {
    for scene in [
        PLAIN,
        beside!("120", "plain": "main", "own-plain", "own-sent"),
        beside!("200", "plain": "main", "own-plain", "own-sent"),
        beside!("200", "wrapped": "main", "own-wrapped", "own-sent"),
    ] {
        lands(&scene);
    }
}

/// A wrapped text, a chip, emoji, a table, and a tall text whose first rows are out of sight. Each
/// row ends at the divider and not at the edge of the pane.
#[test]
fn every_shape_lands_beside_a_side_chat() {
    let shapes = [
        beside!("100", "wrapped": "main", "own-wrapped", "own-sent"),
        beside!("100", "long": "main", "own-long", "own-sent"),
        beside!("100", "emoji": "main", "own-emoji", "own-sent"),
        beside!("100", "emoji": "rich-main", "rich-own-emoji", "rich-own-emoji-sent"),
        beside!("100", "table": "main", "own-table", "own-sent"),
        beside!("100", "rows": "main", "own-rows", "own-sent"),
    ];
    every_shape_lands("side-shapes", &shapes);
}

/// The side chat holds words of a person or runs a turn, or the main thread runs one.
#[test]
fn a_message_lands_whatever_the_other_conversation_does() {
    let shapes = [
        beside!("100", "plain": "side-draft", "side-draft-own", "side-draft-own-sent"),
        beside!("100", "plain": "side-busy", "side-busy-own", "side-busy"),
        beside!("100", "plain": "main-busy", "main-busy-own", "main-busy"),
    ];
    every_shape_lands("side-others", &shapes);
}

/// The client swallowed the first Enter, and the own paste still stands in the main box.
#[test]
fn a_swallowed_enter_is_pressed_again_beside_a_side_chat() {
    let rig = seat("side-again", &PLAIN);
    let steps = [("paste", PLAIN.pasted), ("enter-2", PLAIN.after)];
    let said = send(&rig, &PLAIN, &steps);
    assert_eq!(reached(&rig), "PEE", "{}", said.2);
    told_sent(&rig, &said);
}

/// Guard: the main thread alone takes messages today.
#[test]
fn lands_at_80_columns() {
    lands(&NARROW);
}

// ---- no paste without a free main box that has the focus ------------------------------------------

/// The send refuses `frame` before it pastes, and says so.
fn takes_no_paste(tag: &'static str, frame: &'static str) {
    let scene = Scene {
        clear: frame,
        ..PLAIN
    };
    let rig = seat(tag, &scene);
    let (code, _, stderr) = through(&rig, (ae::cli::SEND, &["tui", scene.body()]), &[], &[DEFER]);
    assert_eq!(
        reached(&rig),
        "",
        "{tag}: nothing reached the pane: {stderr}"
    );
    assert_eq!(code, Some(1), "{tag}: {stderr}");
    assert!(stderr.contains("Nothing pasted."), "{tag}: {stderr}");
}

#[test]
fn a_side_chat_with_the_focus_gets_no_paste() {
    takes_no_paste("side-focus", screen!("focus", "100"));
    takes_no_paste("side-words", screen!("focus-draft", "100"));
}

#[test]
fn a_draft_in_the_main_box_gets_no_paste() {
    takes_no_paste("side-draft", screen!("main-draft", "100"));
}

// ---- no Enter once the main box is not proven any more ----------------------------------------------

#[test]
fn a_paste_without_the_focus_in_the_main_box_gets_no_enter() {
    // The person went on to the side chat. An Enter would send what stands there.
    let _ = stops("side-moved", &PLAIN, screen!("focus-own-plain", "100"));
    // They were there already when the paste came, so the side chat took it.
    let _ = stops("side-took", &PLAIN, screen!("focus-side-own", "100"));
    // The same in a narrow pane. The side chat stands alone and says `Side from main thread`.
    let _ = stops("side-alone", &NARROW, screen!("focus-side-own", "80"));
}

/// Codex draws the question of either thread over the main box, and it takes an Enter for a yes.
#[test]
fn a_dialog_of_either_thread_gets_no_enter() {
    let _ = stops("side-asked", &PLAIN, screen!("main-dialog", "100"));
    let _ = stops("side-asks", &PLAIN, screen!("side-dialog", "100"));
}

/// The history search took the paste, and the main box above it stays empty.
#[test]
fn a_history_search_beside_a_side_chat_gets_no_enter() {
    let _ = stops("side-search", &PLAIN, screen!("search-own", "100"));
}

#[test]
fn words_of_a_person_beside_the_paste_get_no_enter() {
    let (before, after) = PLAIN
        .pasted
        .rsplit_once("own paste canary          ")
        .expect("setup: the last row of the paste");
    let drawn = format!("{before}own paste canary and mine {after}");
    let _ = stops("side-mine", &PLAIN, &drawn);
}

// ---- the turn that proves a send stands in the main thread ----------------------------------------

/// Words of a person stand in the main box after the Enter. The new turn above them proves the send.
#[test]
fn a_new_turn_of_the_main_thread_counts_as_sent() {
    // One session: after the Enter the person cleared the side box and typed into the main box.
    lands(&beside!("100", "plain": "side-draft", "side-draft-own", "main-draft"));
}

/// The same words stand as a turn in the side chat, and the main thread shows only the older one that
/// it showed before the paste. That proves nothing.
#[test]
fn an_equal_turn_of_the_side_chat_proves_no_send() {
    let mut rows: Vec<String> = screen!("main-draft", "100")
        .split('\n')
        .map(str::to_owned)
        .collect();
    let turn = PLAIN.payload.replace('\n', "\n  ");
    for (row, words) in rows[2..].iter_mut().zip(format!("› {turn}").lines()) {
        let (main, _) = row.rsplit_once('│').expect("setup: the divider");
        *row = format!("{main}│\u{1b}[0m{words}");
    }
    let after = rows.join("\n");
    let rig = seat("side-equal", &PLAIN);
    let steps = [("paste", PLAIN.pasted), ("enter-1", after.as_str())];
    let (code, stdout, stderr) = send(&rig, &PLAIN, &steps);
    assert_eq!(reached(&rig), "PE", "{stderr}");
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        stdout.ends_with("outcome: uncertain\n"),
        "{stdout} {stderr}"
    );
    assert_eq!(stderr.matches(UNCONFIRMED).count(), 1, "{stderr}");
}
