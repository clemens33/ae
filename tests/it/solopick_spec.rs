//! Frozen acceptance of slice `solopick`: one tap on a decision, stored as `D<n> <k>`, is the
//! owner's word for the drop of a colead when the text of the tapped option says that act in full.
//! The outcomes come from the contract and its rulings R1 to R9, never from a run.

use ae::time::Timestamp;

use super::*;

const NEAR: &str = "alpha";
const FAR: &str = "beta";
/// A session whose name begins with the whole name of another one.
const LONGER: &str = "alpha-two";
/// What a refusal shows the orchestrator as the words an option needs.
const EXAMPLE: &str = "end the coleads of portfolio and homeserver";
const ACT: &str = "D7 | Save tokens? 1) end the colead of alpha 2) keep it";
/// The mark of a board audit in the journal.
const DESK_ROW: &str = r#""action":"desk""#;
const BARE: &str = "D7 | End the colead of alpha? 1) yes 2) no";

/// The orchestrator writes its board with its own helper.
fn board(rig: &Rig, seat: &str, items: &[&str]) {
    let file = rig.scratch.join("board.txt");
    fs::write(&file, format!("DECIDE\n{}\n", items.join("\n"))).expect("the input of the board");
    let file = file.display().to_string();
    succeeds(&rig.helper(DISPATCHER, "desk", &["set", &file], Some(seat)));
}

/// The owner taps in a later second than the last change of the board.
fn tap(rig: &Rig, words: &str, update: i64) -> String {
    let record = fs::read_to_string(rig.dir(DISPATCHER).join("desk-record")).expect("the board");
    let stamp = record.lines().find_map(|row| row.strip_prefix("updated "));
    let changed = stamp.and_then(Timestamp::parse).expect("its time").epoch();
    while Timestamp::now().epoch() <= changed {
        std::thread::sleep(Duration::from_millis(25));
    }
    owner_input(rig, words, update)
}

/// Change one piece in the newest row of the orchestrator's journal that holds `mark`.
fn edit_row(rig: &Rig, mark: &str, piece: &str, new: &str) {
    let path = rig.dir(DISPATCHER).join("events.jsonl");
    let journal = fs::read_to_string(&path).expect("the journal");
    let mut rows: Vec<String> = journal.lines().map(str::to_owned).collect();
    let row = rows.iter_mut().rfind(|row| row.contains(mark));
    let row = row.expect("SETUP: the row to change");
    *row = edit_once(row, piece, new);
    fs::write(&path, rows.join("\n") + "\n").expect("the changed journal");
}

/// The tapped option names two sessions: each loses its colead once, and a third session whose
/// name only begins alike keeps its own, though the question names it. A second drop in a session
/// where the tap was used refuses, even when a colead is back.
#[test]
fn one_tap_drops_the_colead_of_each_session_its_option_names_once() {
    let rig = Rig::new("spick-good");
    let seat = dispatcher(&rig);
    let near = pair(&rig, NEAR);
    let far = pair(&rig, FAR);
    let longer = pair(&rig, LONGER);
    let item = "D50 | Save tokens for alpha-two? 1) keep them 2) End the coleads of alpha and beta (recommend 1) #tokens";
    // As in a real journal, no audit of the older items is left: the first one names one new item.
    let old = "D8 | Ship it? 1) ship 2) hold";
    board(&rig, &seat, &[old]);
    let path = rig.dir(DISPATCHER).join("events.jsonl");
    let journal = fs::read_to_string(&path).expect("the journal");
    let rows = journal.lines();
    let rest: Vec<_> = rows.filter(|row| !row.contains(DESK_ROW)).collect();
    fs::write(&path, rest.join("\n") + "\n").expect("the journal without that audit");
    board(&rig, &seat, &[old, item]);
    let input = tap(&rig, "D50 2", 1001);
    for named in [&near, &far] {
        dropped(&rig, named, &solo(&rig, named, Some(&seat), &input));
        assert_eq!(audit(&rig, named, &input).len(), 2);
    }
    kept(&rig, &longer, &solo(&rig, &longer, Some(&seat), &input));

    rig.tmux(&["kill-session", "-t", &format!("={NEAR}")]);
    fs::remove_dir_all(rig.dir(NEAR)).expect("the first record of the session");
    let back = pair(&rig, NEAR);
    let replay = solo(&rig, &back, Some(&seat), &input);
    kept(&rig, &back, &replay);
    assert!(words(&replay).contains(&input), "{}", words(&replay));
}

/// Only the closed form in the tapped option counts. The colead owes a reply here, so an accepted
/// option reaches today's refusal that lists the request, and any other stops before it, with the
/// example of the words an option needs.
#[test]
fn only_an_option_that_says_the_whole_act_and_nothing_else_counts() {
    let rig = Rig::new("spick-form");
    let seat = dispatcher(&rig);
    let near = pair(&rig, NEAR);
    let longer = pair(&rig, LONGER);
    let owed = owed_reply(&rig, &near);
    let items = [
        "D1 | Which act? 1) end the colead of alpha 2) keep it 3) end the colead of beta (recommend 1)",
        "D2 | Which? 1) keep the colead of beta and end the colead of alpha 2) do not end the colead of alpha 3) end the colead of alpha (but not today)",
        "D3 | End the colead of alpha? 1) yes 2) end the colead 3) solo alpha 4) remove the colead of alpha 5) end the colead of Alpha 6) end the colead of alpha-two",
        "D4 | Which? 1) Drop The CoLead Of alpha. 2) disable the colead of alpha (recommended) 3) close the coleads of beta and alpha",
        "D5 | Which? 1) stop the coleads of alpha-two, beta and alpha 2) end alpha",
        "D6 | end the colead of alpha",
    ];
    board(&rig, &seat, &items);
    let approved = ["D1 1", "D4 1", "D4 2", "D4 3", "D5 1"];
    let unsaid = [
        "D1 2", "D1 3", "D2 1", "D2 2", "D2 3", "D3 1", "D3 2", "D3 3", "D3 4", "D3 5", "D3 6",
        "D5 2",
    ];
    // No such option, no option at all, and no such item.
    let absent = ["D1 4", "D6 1", "D40 1"];
    let cells = approved.iter().chain(&unsaid).chain(&absent);
    for (update, words_of_tap) in (1011..).zip(cells) {
        let input = tap(&rig, words_of_tap, update);
        let out = solo(&rig, &near, Some(&seat), &input);
        kept(&rig, &near, &out);
        let said = words(&out);
        let counts = approved.contains(words_of_tap);
        assert_eq!(said.contains(&owed), counts, "{words_of_tap}: {said}");
        if unsaid.contains(words_of_tap) {
            assert!(said.contains(EXAMPLE), "{words_of_tap}: {said}");
        }
        if absent.contains(words_of_tap) {
            let item = words_of_tap.split(' ').next().expect("the item");
            assert!(said.contains(item), "{words_of_tap}: {said}");
        }
        close(&rig, &input);
    }
    let input = tap(&rig, "D1 1", 1041);
    kept(&rig, &longer, &solo(&rig, &longer, Some(&seat), &input));
    // A period ends the option, unless a session has the dotted name.
    fs::create_dir(rig.dir("alpha.")).expect("a session with an old dotted name");
    let input = tap(&rig, "D4 1", 1042);
    let out = solo(&rig, &near, Some(&seat), &input);
    kept(&rig, &near, &out);
    assert!(!words(&out).contains(&owed), "{}", words(&out));
}

/// The owner answered the bytes that stood before the tap. After any later change of the board the
/// tap counts for nothing, and the refusal names both ways out: the tapped item now says the act,
/// it was removed and its id came back with the same text, or only another item changed. An edit in
/// the second of the tap whose audit row was never written refuses as well.
#[test]
fn a_board_that_is_not_older_than_the_tap_refuses() {
    let rig = Rig::new("spick-stale");
    let seat = dispatcher(&rig);
    let near = pair(&rig, NEAR);
    let other = "D8 | Ship it? 1) ship 2) hold";
    let refused = |input: &str| {
        let out = solo(&rig, &near, Some(&seat), input);
        kept(&rig, &near, &out);
        let said = words(&out);
        for way in ["before you change the board", "ask again"] {
            assert!(said.contains(way), "{way}: {said}");
        }
    };
    let histories: [(&str, &[&[&str]]); 3] = [
        (BARE, &[&[ACT]]),
        (ACT, &[&[other], &[ACT]]),
        (ACT, &[&[ACT, other]]),
    ];
    for (update, (tapped, changes)) in (1051..).zip(histories) {
        board(&rig, &seat, &[tapped]);
        let input = tap(&rig, "D7 1", update);
        for items in changes {
            board(&rig, &seat, items);
        }
        refused(&input);
    }

    board(&rig, &seat, &[BARE]);
    let input = tap(&rig, "D7 1", 1061);
    let journal = events(&rig.dir(DISPATCHER));
    let newest = |action: &str| journal.iter().rfind(|row| row.action == action);
    let old = newest("desk").expect("the audit of the board").ts;
    let at = newest("ask").expect("the tap").ts;
    edit_row(&rig, DESK_ROW, &old.to_string(), &at.to_string());
    let text = ACT.replace(" | ", "\t");
    let record = format!("ae-desk 1\nupdated {at}\n{text}\n");
    fs::write(rig.dir(DISPATCHER).join("desk-record"), record).expect("the interrupted edit");
    refused(&input);

    // The remedy works, also after a damaged board: its repair opens every item again.
    fs::write(rig.dir(DISPATCHER).join("desk-record"), "no board\n").expect("a damaged board");
    board(&rig, &seat, &[ACT, other]);
    let input = tap(&rig, "D7 1", 1062);
    dropped(&rig, &near, &solo(&rig, &near, Some(&seat), &input));
}

/// Ruling R8: what the tap once approved for a session stays approved for it. The colead runs a turn
/// at the first try and is at rest at the second, and the board changed in between: it is dropped,
/// once. For the other session that the option names the journal took no row, so nothing was approved
/// there: its first try refuses for that reason, and after the change the tap is stale.
#[test]
fn an_accepted_tap_outlives_a_busy_colead_and_a_changed_board() {
    let rig = Rig::new("spick-retry");
    let seat = dispatcher(&rig);
    let near = pair(&rig, NEAR);
    let far = pair(&rig, FAR);
    board(
        &rig,
        &seat,
        &["D7 | Save tokens? 1) end the coleads of alpha and beta 2) keep"],
    );
    let input = tap(&rig, "D7 1", 1091);
    show(&rig, &near, TURN, OFFER);
    let busy = solo(&rig, &near, Some(&seat), &input);
    kept(&rig, &near, &busy);
    assert!(words(&busy).contains("running turn"), "{}", words(&busy));
    show(&rig, &far, TURN, OFFER);
    let journal = ae::store::open(&rig.dir(DISPATCHER)).events_path();
    let closed = ae::store::lock(&ae::store::lock_path(&journal), Duration::ZERO)
        .expect("hold the orchestrator's journal");
    let unwritten = solo(&rig, &far, Some(&seat), &input);
    drop(closed);
    kept(&rig, &far, &unwritten);
    let said = words(&unwritten);
    assert!(!said.contains("running turn"), "{said}");
    board(&rig, &seat, &["D8 | Ship it? 1) ship 2) hold"]);
    let late = solo(&rig, &far, Some(&seat), &input);
    kept(&rig, &far, &late);
    assert!(words(&late).contains("ask again"), "{}", words(&late));
    let still = solo(&rig, &near, Some(&seat), &input);
    kept(&rig, &near, &still);
    assert!(words(&still).contains("running turn"), "{}", words(&still));
    show(&rig, &near, REST, MODE);
    dropped(&rig, &near, &solo(&rig, &near, Some(&seat), &input));
    assert_eq!(audit(&rig, &near, &input).len(), 2);
}

/// Ruling R9: a change of mind wins. Once the owner taps the same decision again, the earlier tap
/// refuses and names the newer one, where it was approved before and where it was never tried. The
/// newest tap counts, and a tap on another decision takes nothing from it. A newer tap whose stored
/// words are lost may be a change of mind, so the earlier one refuses then as well.
#[test]
fn a_newer_tap_on_the_same_decision_ends_the_earlier_one() {
    let rig = Rig::new("spick-mind");
    let seat = dispatcher(&rig);
    let near = pair(&rig, NEAR);
    let far = pair(&rig, FAR);
    let item = "D7 | Save tokens? 1) end the coleads of alpha and beta 2) keep them";
    board(&rig, &seat, &[item, "D8 | Ship it? 1) ship 2) hold"]);
    let first = tap(&rig, "D7 1", 1101);
    show(&rig, &near, TURN, OFFER);
    let busy = solo(&rig, &near, Some(&seat), &first);
    kept(&rig, &near, &busy);
    assert!(words(&busy).contains("running turn"), "{}", words(&busy));
    show(&rig, &near, REST, MODE);
    let second = tap(&rig, "D7 2", 1102);
    let rows = events(&rig.dir(DISPATCHER));
    let asked = rows.iter().rfind(|row| row.action == "ask");
    let stored = asked
        .and_then(|row| row.body_file.clone())
        .expect("its words");
    let away = rig.scratch.join("away");
    fs::rename(&stored, &away).expect("lose the words");
    kept(&rig, &near, &solo(&rig, &near, Some(&seat), &first));
    fs::rename(&away, &stored).expect("find the words");
    for named in [&near, &far] {
        let out = solo(&rig, named, Some(&seat), &first);
        kept(&rig, named, &out);
        assert!(words(&out).contains(&second), "{}", words(&out));
        kept(&rig, named, &solo(&rig, named, Some(&seat), &second));
    }
    let third = tap(&rig, "D7 1", 1103);
    tap(&rig, "D8 1", 1104);
    kept(&rig, &near, &solo(&rig, &near, Some(&seat), &first));
    for named in [&near, &far] {
        dropped(&rig, named, &solo(&rig, named, Some(&seat), &third));
    }
}

/// A doubtful tap or record refuses: a forwarded tap, a tap that stands in another session, a board
/// that no audit explains, a board that another writer holds, a damaged board and a damaged audit
/// row. Typed words need no board: they drop the colead while it is damaged and held.
#[test]
fn a_doubtful_tap_or_board_refuses_and_typed_words_need_no_board() {
    let rig = Rig::new("spick-doubt");
    let seat = dispatcher(&rig);
    let near = pair(&rig, NEAR);
    let record = rig.dir(DISPATCHER).join("desk-record");
    let lock = rig.dir(DISPATCHER).join("desk-record.lock");
    let hold = || ae::store::lock(&lock, Duration::from_secs(5)).expect("hold the board");
    let refused = |update: i64, damage: &dyn Fn(&str)| {
        board(&rig, &seat, &[ACT, &format!("D8 | Round {update}")]);
        let input = tap(&rig, "D7 1", update);
        damage(&input);
        let out = solo(&rig, &near, Some(&seat), &input);
        kept(&rig, &near, &out);
        assert!(audit(&rig, &near, &input).is_empty(), "{}", words(&out));
        words(&out)
    };
    let opening = r#""action":"ask""#;
    let marked = format!(r#"{opening},"forwarded":"telegram""#);
    let said = refused(1071, &|_| edit_row(&rig, opening, opening, &marked));
    assert!(said.contains("forwarded"), "{said}");
    refused(1072, &|input| {
        let path = rig.dir(DISPATCHER).join("events.jsonl");
        let journal = fs::read_to_string(&path).expect("the journal");
        let (moved, rest): (Vec<_>, Vec<_>) = journal.lines().partition(|row| row.contains(input));
        fs::write(&path, rest.join("\n") + "\n").expect("the journal without the tap");
        let path = rig.dir(NEAR).join("events.jsonl");
        let journal = fs::read_to_string(&path).unwrap_or_default();
        fs::write(&path, journal + &moved.join("\n") + "\n").expect("the tap elsewhere");
    });
    refused(1073, &|_| {
        let text = fs::read_to_string(&record).expect("the board");
        let row = text.lines().nth(1).expect("its time");
        let old = edit_once(&text, row, "updated 2026-01-01T00:00:00Z");
        fs::write(&record, old).expect("a board no audit explains");
    });
    let writer = std::cell::RefCell::new(None);
    refused(1074, &|_| *writer.borrow_mut() = Some(hold()));
    drop(writer.take());
    refused(1075, &|_| {
        let text = fs::read_to_string(&record).expect("the board");
        fs::write(&record, text + "no item\n").expect("a damaged board");
    });
    // The last cell: a damaged audit row stays in the journal.
    refused(1076, &|_| {
        edit_row(&rig, DESK_ROW, "D8 ", "D8x ");
    });
    fs::write(&record, "no board\n").expect("a damaged board");
    let _writer = hold();
    let input = approval(&rig, &near, 1077);
    dropped(&rig, &near, &solo(&rig, &near, Some(&seat), &input));
}

/// A tap approves no stop and no end of a session, also when the option says exactly that.
#[test]
fn a_tap_approves_no_stop_and_no_end() {
    let rig = Rig::new("spick-verbs");
    let seat = dispatcher(&rig);
    let near = pair(&rig, NEAR);
    board(&rig, &seat, &["D7 | Which? 1) stop alpha 2) end alpha"]);
    for (update, (words_of_tap, verb)) in (1081..).zip([("D7 1", "stop"), ("D7 2", "end")]) {
        let input = tap(&rig, words_of_tap, update);
        let mut args = vec![verb, NEAR, "--expect-uuid", &near.id];
        args.extend(["--owner-input", &input]);
        let out = rig.run(&args, Some(&seat));
        refuses(&out);
        stands(&rig, &near, &out);
    }
}

/// One tap is enough only when the orchestrator writes the act into the option, and runs the command
/// for every session that the option names before it changes the board. The rule stands in one line.
#[test]
fn the_orchestrators_instructions_teach_the_option_and_the_order() {
    for text in [
        include_str!("../../contrib/aeorchestrator/orchestrator.config"),
        include_str!("../../contrib/aeorchestrator/CHARTER.md"),
    ] {
        let rule = text.lines().find(|line| line.contains(FORM));
        let rule = rule.expect("the rule of the drop");
        for taught in [EXAMPLE, "every session", "before the next board change"] {
            assert!(rule.contains(taught), "not taught: {taught}");
        }
    }
}
