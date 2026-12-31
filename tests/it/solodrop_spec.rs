//! Frozen acceptance of slice `solodrop`: the proved orchestrator seat drops the colead of
//! another session on the owner's stored words, with the exact form
//! `ae <name> --solo --expect-uuid <uuid> --owner-input <ask-id>`.
//!
//! The screens are recorded frames of the real tool (`tests/fixtures`). What they show is pinned
//! by the reader's own tests. The expected outcomes come from the contract, never from a run.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures own the session records, the private tmux and the locks of the product"
)]

use std::fs;
use std::time::{Duration, Instant};

use ae::events::Event;

use super::o2guard_p2_spec::uuid_of;
use super::orchrename_rename_spec::{declare, dispatcher, live, owner_input, refuses, succeeds};
use super::relay_chat_spec::{Out, events, words};
use super::renametell_routing_spec::Rig;
use super::support::{SETUP_WAIT, edit_once};

#[path = "solopick_spec.rs"]
mod solopick_spec;

const DISPATCHER: &str = "orchestrator";
/// The name holds `solo` and `drop` inside one word: neither is said by naming the session.
const TARGET: &str = "solo-drop-target";
const OTHER: &str = "solo-drop-other";
/// The new form behind the session name, as the usage line and the instructions spell it.
const FORM: &str = "--solo --expect-uuid <uuid> --owner-input <ask-id>";
const NOTHING: &str = "Nothing was dropped.";
const NO_PANE: &str = "No pane of the colead was found in this session, so nothing was closed.";

/// A finished turn over an empty box.
const REST: &str = include_str!("../fixtures/stock-claude/done-80x24-2.1.358.txt");
/// Old text in the box of a seat at rest.
const DRAFT: &str = include_str!("../fixtures/stock-claude/draft-80x24-2.1.358.txt");
/// A running turn over an empty box, which offers the interrupt.
const TURN: &str = include_str!("../fixtures/stock-claude/turn-80x24-2.1.358.txt");
/// A running turn behind typed text, where the tool offers no interrupt.
const TURN_BEHIND_TEXT: &str = include_str!("../fixtures/draft-turn/text-80x24-2.1.358.txt");
/// A finished turn whose background shell still runs.
const SHELL: &str = include_str!("../fixtures/stock-claude/shell-80x24-2.1.358.txt");

/// A live lead pair the orchestrator does not own.
struct Pair {
    name: &'static str,
    id: String,
    lead: String,
    colead: String,
}

fn pair(rig: &Rig, name: &'static str) -> Pair {
    let id = uuid_of(name);
    let [lead, colead] = rig.create(name, &id);
    // No launch records the pane of a colead, so the fixture's row must not help the product.
    let meta = rig.dir(name).join("meta");
    let rows = fs::read_to_string(&meta).expect("the session record");
    let planted = format!("pane.worker.0={colead}\n");
    fs::write(&meta, edit_once(&rows, &planted, "")).expect("the rows of a real launch");
    Pair {
        name,
        id,
        lead,
        colead,
    }
}

/// The new form, run from `pane` or from a plain terminal.
fn solo(rig: &Rig, pair: &Pair, pane: Option<&str>, input: &str) -> Out {
    let args = [
        pair.name,
        "--solo",
        "--expect-uuid",
        &pair.id,
        "--owner-input",
        input,
    ];
    rig.run(&args, pane)
}

/// Owner words that approve the drop of `pair`.
fn approval(rig: &Rig, pair: &Pair, update: i64) -> String {
    owner_input(rig, &format!("end the colead of {}", pair.name), update)
}

/// The owner closes a question that has done its work: only ten may stay open.
fn close(rig: &Rig, input: &str) {
    ae::console::close(&rig.dir(DISPATCHER), DISPATCHER, Some(input)).expect("close the question");
}

fn runs(rig: &Rig, pane: &str) -> bool {
    rig.tmux(&["list-panes", "-a", "-F", "#{pane_id}"])
        .lines()
        .any(|row| row == pane)
}

fn recorded(rig: &Rig, pair: &Pair, row: &str) -> bool {
    fs::read_to_string(rig.dir(pair.name).join("meta"))
        .expect("the session record")
        .lines()
        .any(|line| line == row)
}

fn retirements(rig: &Rig, pair: &Pair) -> usize {
    events(&rig.dir(pair.name))
        .iter()
        .filter(|row| row.action == "retire" && row.target.as_deref() == Some("colead"))
        .count()
}

/// The colead still runs, keeps its seat and has no retirement on record.
#[track_caller]
fn stands(rig: &Rig, pair: &Pair, out: &Out) {
    let said = words(out);
    assert!(runs(rig, &pair.colead), "the colead was killed: {said}");
    assert!(runs(rig, &pair.lead), "the lead was killed: {said}");
    assert!(recorded(rig, pair, "seat.worker.0=colead"), "{said}");
    assert_eq!(retirements(rig, pair), 0, "{said}");
}

/// A refusal of the drop itself: it says that nothing was dropped, and that is so.
#[track_caller]
fn kept(rig: &Rig, pair: &Pair, out: &Out) {
    refuses(out);
    assert!(words(out).contains(NOTHING), "{}", words(out));
    stands(rig, pair, out);
}

/// The colead is gone from tmux and from the record, once, and the lead runs on.
#[track_caller]
fn dropped(rig: &Rig, pair: &Pair, out: &Out) {
    succeeds(out);
    let said = words(out);
    assert!(!runs(rig, &pair.colead), "the colead still runs: {said}");
    assert!(runs(rig, &pair.lead), "the lead was killed: {said}");
    assert!(live(rig, pair.name), "{said}");
    assert!(!recorded(rig, pair, "seat.worker.0=colead"), "{said}");
    assert!(recorded(rig, pair, "seat.main=lead"), "{said}");
    assert_eq!(retirements(rig, pair), 1, "{said}");
}

/// The rows of the orchestrator's journal that cite `input` for `pair`.
fn audit(rig: &Rig, pair: &Pair, input: &str) -> Vec<Event> {
    events(&rig.dir(DISPATCHER))
        .into_iter()
        .filter(|row| {
            row.action.starts_with("dispatch-")
                && row.owner_input.as_deref() == Some(input)
                && row.target_session.value() == Some(pair.name)
        })
        .collect()
}

/// Let the colead's pane show a recorded screen, in a window of the recorded size.
fn show(rig: &Rig, pair: &Pair, screen: &str, last: &str) {
    let pane = pair.colead.as_str();
    let window = rig.tmux(&["display-message", "-p", "-t", pane, "#{window_panes}"]);
    if window.trim() != "1" {
        // Without a destination tmux may put the window into another session.
        let home = format!("={}:", pair.name);
        rig.tmux(&["break-pane", "-d", "-s", pane, "-t", &home]);
        rig.tmux(&["resize-window", "-t", pane, "-x", "80", "-y", "24"]);
    }
    let file = rig.scratch.join(format!("screen-{}", pair.name));
    fs::write(&file, screen.trim_end_matches('\n')).expect("the recorded screen");
    let file = file.display().to_string();
    let draw = "cat \"$1\"; exec sleep 600";
    rig.tmux(&["respawnp", "-k", "-t", pane, "sh", "-c", draw, "sh", &file]);
    let until = Instant::now() + SETUP_WAIT;
    while !rig.tmux(&["capture-pane", "-p", "-t", pane]).contains(last) {
        assert!(Instant::now() < until, "SETUP: the screen shows no {last}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The sessions that the attached clients show.
fn shown_to_clients(rig: &Rig) -> String {
    let rows = rig.tmux(&["list-clients", "-F", "#{client_session}"]);
    rows.trim().to_owned()
}

/// The owner's terminal shows the orchestrator.
fn watch(rig: &Rig) {
    let socket = rig.socket.display();
    let attach = format!("exec env -u TMUX -u TMUX_PANE tmux -S {socket} attach -t ={DISPATCHER}");
    rig.tmux(&[
        "new", "-d", "-s", "terminal", "-x", "200", "-y", "50", &attach,
    ]);
    let until = Instant::now() + SETUP_WAIT;
    while shown_to_clients(rig) != DISPATCHER {
        assert!(Instant::now() < until, "SETUP: no client attached");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Words of the last row of a screen: once they stand, all of it is drawn.
const MODE: &str = "(shift+tab to cycle)";
const OFFER: &str = "esc to interrupt";
const ONE_SHELL: &str = "1 shell ·";

/// The owner is away and says it once. The colead never declared a state, so today's drop would
/// need a terminal or `-y`. The lead and a spawned seat run on, and the orchestrator's journal
/// holds one request and one result. While that journal takes no row, nothing is dropped. A
/// client that shows the orchestrator is neither asked nor moved to the other session.
#[test]
fn the_owners_stored_words_drop_the_colead_and_nothing_else() {
    let rig = Rig::new("sdrop-words");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let window = format!("{TARGET}:main");
    let kid = rig.tmux(&[
        "split-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &window,
        "exec sleep 600",
    ]);
    let kid = kid.trim();
    rig.tmux(&["set-option", "-p", "-t", kid, "@ae_slot", "spawned.0"]);
    rig.tmux(&["set-option", "-p", "-t", kid, "@ae_agent", "kid"]);
    let meta = rig.dir(TARGET).join("meta");
    let rows = fs::read_to_string(&meta).expect("the session record");
    let spawned = "seat.spawned.0=kid\nprofile.spawned.0=fake\nagent_bin.spawned.0=claude\nharness_session.spawned.0=pending\nlaunch_id.spawned.0=tok-kid\n";
    fs::write(&meta, format!("{rows}{spawned}")).expect("a spawned seat on record");
    let input = approval(&rig, &target, 811);
    watch(&rig);

    let journal = ae::store::open(&rig.dir(DISPATCHER)).events_path();
    let held = ae::store::lock(&ae::store::lock_path(&journal), Duration::ZERO)
        .expect("hold the orchestrator's journal");
    kept(&rig, &target, &solo(&rig, &target, Some(&seat), &input));
    drop(held);
    assert!(audit(&rig, &target, &input).is_empty());

    dropped(&rig, &target, &solo(&rig, &target, Some(&seat), &input));
    assert!(runs(&rig, kid), "the spawned seat was killed");
    assert!(recorded(&rig, &target, "seat.spawned.0=kid"));
    assert_eq!(shown_to_clients(&rig), DISPATCHER);

    let rows = audit(&rig, &target, &input);
    let actions: Vec<&str> = rows.iter().map(|row| row.action.as_str()).collect();
    assert_eq!(actions, ["dispatch-request", "dispatch-result"]);
    assert!(rows[0].reference.is_some());
    assert_eq!(rows[0].reference, rows[1].reference);
    for row in &rows {
        assert_eq!(row.actor, "ae/orchestrator");
        assert_eq!(row.caller_pane.as_deref(), Some(seat.as_str()));
        assert_eq!(row.target_session_uuid.as_deref(), Some(target.id.as_str()));
        let summary = row.summary.as_deref().unwrap_or_default();
        assert!(summary.contains(TARGET), "{summary}");
    }
    let result = rows[1].summary.as_deref().unwrap_or_default();
    assert!(result.ends_with(": ok"), "{result}");
}

/// Both options stand together and alone: a missing one or any other launch option refuses with
/// the usage line. A repeated option, a second name and a word that is no uuid refuse too, and the
/// orchestrator's plain `--solo` stays refused.
#[test]
fn only_the_exact_form_reaches_the_drop() {
    let rig = Rig::new("sdrop-grammar");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let input = approval(&rig, &target, 821);
    let uuid = ["--expect-uuid", target.id.as_str()];
    let cite = ["--owner-input", input.as_str()];
    let whole = [&uuid[..], &cite[..]].concat();
    let and = |more: &[&'static str]| [&whole[..], more].concat();
    for tail in [
        uuid.to_vec(),
        cite.to_vec(),
        and(&["-y"]),
        and(&["--no-attach"]),
        and(&["--resume"]),
        and(&["--local"]),
        and(&["--tmux"]),
    ] {
        let out = rig.run(&[&[TARGET, "--solo"][..], &tail[..]].concat(), Some(&seat));
        refuses(&out);
        assert!(words(&out).contains(FORM), "{tail:?}: {}", words(&out));
        stands(&rig, &target, &out);
    }
    for tail in [
        vec![],
        vec!["-y"],
        vec!["--no-attach"],
        [&whole[..], &uuid[..]].concat(),
        [&whole[..], &cite[..]].concat(),
        and(&[OTHER]),
        vec!["--expect-uuid", "no-uuid", "--owner-input", &input],
    ] {
        let out = rig.run(&[&[TARGET, "--solo"][..], &tail[..]].concat(), Some(&seat));
        refuses(&out);
        stands(&rig, &target, &out);
    }
    assert!(audit(&rig, &target, &input).is_empty());
    dropped(&rig, &target, &solo(&rig, &target, Some(&seat), &input));
}

/// The stored words are worth nothing in any other hand: a plain terminal, the target's own lead
/// and colead, an agent of another session, and the second seat of the orchestrator's session.
/// They still approve the drop once the proved seat cites them.
#[test]
fn only_the_proved_orchestrator_seat_may_cite_the_words() {
    let rig = Rig::new("sdrop-callers");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let other = pair(&rig, OTHER);
    let colead = "#{==:#{@ae_slot},worker.0}";
    let second = rig.tmux(&[
        "list-panes",
        "-s",
        "-t",
        DISPATCHER,
        "-f",
        colead,
        "-F",
        "#{pane_id}",
    ]);
    let second = second.trim().to_owned();
    assert!(runs(&rig, &second), "SETUP: the second seat: {second:?}");
    let input = approval(&rig, &target, 831);
    let rule = "--owner-input cites the owner's stored words, and only the proved orchestrator seat may cite them.";
    let terminal = solo(&rig, &target, None, &input);
    kept(&rig, &target, &terminal);
    assert!(words(&terminal).contains(rule), "{}", words(&terminal));
    for pane in [&target.lead, &target.colead, &other.lead, &second] {
        let out = solo(&rig, &target, Some(pane), &input);
        refuses(&out);
        stands(&rig, &target, &out);
    }
    assert!(audit(&rig, &target, &input).is_empty());
    dropped(&rig, &target, &solo(&rig, &target, Some(&seat), &input));
}

/// The words name the exact session and say `solo`, or a co-lead word with an ending word. The
/// colead owes a reply here, so approved words reach today's refusal that lists the request, and
/// other words stop before it. A period ends the sentence, unless a session has the dotted name.
#[test]
fn the_words_say_solo_or_a_colead_word_with_an_ending_word() {
    let rig = Rig::new("sdrop-says");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let owed = owed_reply(&rig, &target);
    let approved = [
        "solo {}",
        "end the colead of {}",
        "drop the co-lead of {}",
        "remove the coleads of {}",
        "retire the co-leads of {}",
        "disable the Co-Lead of {}",
        "stop the COLEAD of {}",
        "close the colead of {}.",
        "beende den Colead von {}",
        "Co-Leads von {} beenden",
        "entferne den Co-Lead von {}",
        "den Colead von {} entfernen",
        "end the co lead of {}",
        "beende den Co\u{2011}Lead von {}",
        "close the colead-seat of {}",
    ];
    let refused = [
        "end {}",
        "beende {}",
        "drop {}",
        "is the colead of {} idle",
        "end the coleader of {}",
        "end the colead",
        "solo {}-shadow",
        "end the colead of {}-shadow",
        "end the colead of {}..",
    ];
    let cells = approved
        .map(|text| (text, true))
        .into_iter()
        .chain(refused.map(|text| (text, false)));
    for (update, (text, approves)) in (841..).zip(cells) {
        let text = text.replace("{}", TARGET);
        let input = owner_input(&rig, &text, update);
        let out = solo(&rig, &target, Some(&seat), &input);
        kept(&rig, &target, &out);
        let said = words(&out);
        assert_eq!(said.contains(&owed), approves, "{text}: {said}");
        let denied = said.contains(&format!("owner input {input} does not approve"));
        assert_eq!(denied, !approves, "{text}: {said}");
        close(&rig, &input);
    }
    let dotted = format!("{TARGET}.");
    fs::create_dir(rig.dir(&dotted)).expect("a session with an old dotted name");
    let input = owner_input(&rig, &format!("end the colead of {dotted}"), 865);
    let out = solo(&rig, &target, Some(&seat), &input);
    kept(&rig, &target, &out);
    assert!(!words(&out).contains(&owed), "{}", words(&out));
}

/// Words about a co-lead approve no end, stop or rename of the whole session, in any spelling, in
/// English and in German, and the refusal names the form that drops the colead. Plain words still
/// approve an end and a stop.
#[test]
fn words_about_a_colead_approve_no_end_and_no_stop_of_the_session() {
    let rig = Rig::new("sdrop-verbs");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let run = |verb: &str, text: &str, update: i64| {
        let input = owner_input(&rig, &text.replace("{}", TARGET), update);
        let mut args = vec![verb, TARGET];
        match verb {
            "end" => args.push("--keep-history"),
            "rename" => args.push(OTHER),
            _ => {}
        }
        args.extend(["--expect-uuid", &target.id]);
        args.extend(["--owner-input", &input]);
        let out = rig.run(&args, Some(&seat));
        close(&rig, &input);
        out
    };
    for (update, (verb, text)) in (921..).zip([
        ("end", "end the colead of {}"),
        ("end", "End the CoLeads of {}."),
        ("end", "beende die Co-Leads von {}"),
        ("stop", "stop the COLEADS of {}"),
        ("stop", "restart the co-leads of {}"),
        ("stop", "stoppe den Co-Lead von {}"),
        ("rename", "rename the Coleads of {}"),
        ("end", "end the co lead of {}"),
        ("end", "beende den Co\u{2011}Lead von {}"),
        ("stop", "stop the colead-seat of {}"),
        ("end", "end {}\u{2013}colead"),
    ]) {
        let out = run(verb, text, update);
        refuses(&out);
        assert!(words(&out).contains("--solo"), "{text}: {}", words(&out));
        stands(&rig, &target, &out);
    }
    succeeds(&run("stop", "stop {}", 932));
    assert!(!live(&rig, TARGET));
    succeeds(&run("end", "beende {}", 933));
    assert!(!rig.dir(TARGET).exists());
}

/// The form drops the colead of a running session only. A stopped one refuses and says so: its
/// colead keeps the seat, and the session is not started.
#[test]
fn a_stopped_session_keeps_its_colead_and_stays_stopped() {
    let rig = Rig::new("sdrop-stopped");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let input = approval(&rig, &target, 931);
    succeeds(&rig.run(&["stop", TARGET], None));
    assert!(!live(&rig, TARGET));
    let out = solo(&rig, &target, Some(&seat), &input);
    refuses(&out);
    let said = words(&out);
    assert!(said.contains(NOTHING), "{said}");
    assert!(
        said.contains("not running") || said.contains("stopped"),
        "{said}"
    );
    assert!(!live(&rig, TARGET), "the session was started: {said}");
    assert!(recorded(&rig, &target, "seat.worker.0=colead"), "{said}");
    assert_eq!(retirements(&rig, &target), 0, "{said}");
}

/// A question of the lead that the colead has not answered.
fn owed_reply(rig: &Rig, pair: &Pair) -> String {
    let question = ["colead", "Which file holds the answer?"];
    let out = rig.helper(pair.name, "ask", &question, Some(&pair.lead));
    succeeds(&out);
    let id = out.1.lines().next().expect("the id of the request");
    assert!(id.starts_with("ae-"), "{}", words(&out));
    id.to_owned()
}

/// The approval stands in for the question about an idle colead, never for an owed reply: the
/// drop refuses with the ids until the request is closed.
#[test]
fn an_owed_reply_holds_the_drop_until_it_is_closed() {
    let rig = Rig::new("sdrop-owed");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    declare(&rig, TARGET, &target.colead, "done");
    let owed = owed_reply(&rig, &target);
    let out = solo(&rig, &target, Some(&seat), &approval(&rig, &target, 871));
    kept(&rig, &target, &out);
    let said = words(&out);
    assert!(said.contains("owes tracked replies"), "{said}");
    assert!(said.contains(&owed), "{said}");
    assert!(
        events(&rig.dir(TARGET))
            .iter()
            .all(|row| row.action != "retire-request"),
        "the refused drop closed the request"
    );
    let reason = "The lead found the file.";
    let args = [owed.as_str(), reason];
    let closed = rig.helper(TARGET, "withdraw", &args, Some(&target.lead));
    succeeds(&closed);
    let again = approval(&rig, &target, 872);
    dropped(&rig, &target, &solo(&rig, &target, Some(&seat), &again));
}

/// One message names two sessions and approves one drop in each, and none in a third. In a
/// session where it was used it approves no second drop, even when a colead is back.
#[test]
fn one_message_drops_the_colead_of_each_session_it_names_once() {
    let rig = Rig::new("sdrop-several");
    let seat = dispatcher(&rig);
    let near = pair(&rig, TARGET);
    let far = pair(&rig, OTHER);
    let third = pair(&rig, "third-pair");
    let text = format!("beende die Co-Leads von {TARGET}, {OTHER}");
    let input = owner_input(&rig, &text, 881);
    for named in [&near, &far] {
        dropped(&rig, named, &solo(&rig, named, Some(&seat), &input));
        assert_eq!(audit(&rig, named, &input).len(), 2);
    }
    kept(&rig, &third, &solo(&rig, &third, Some(&seat), &input));

    rig.tmux(&["kill-session", "-t", &format!("={TARGET}")]);
    fs::remove_dir_all(rig.dir(TARGET)).expect("the first record of the session");
    let back = pair(&rig, TARGET);
    assert_eq!(back.id, near.id);
    let replay = solo(&rig, &back, Some(&seat), &input);
    kept(&rig, &back, &replay);
    assert!(words(&replay).contains(&input), "{}", words(&replay));
    let fresh = approval(&rig, &back, 882);
    dropped(&rig, &back, &solo(&rig, &back, Some(&seat), &fresh));
}

/// Old text in the box, a screen without a box and a declared `working` on a quiet screen are no
/// proof of idleness, so today's drop would ask. The approval answers that question.
#[test]
fn the_words_answer_for_a_colead_that_is_not_proved_idle() {
    let rig = Rig::new("sdrop-covers");
    let seat = dispatcher(&rig);
    let cells = [
        (pair(&rig, TARGET), "done", DRAFT, MODE),
        (pair(&rig, OTHER), "done", "no box of the tool\n", "no box"),
        (pair(&rig, "third-pair"), "working", REST, MODE),
    ];
    for (update, (target, state, screen, last)) in (891..).zip(&cells) {
        declare(&rig, target.name, &target.colead, state);
        show(&rig, target, screen, last);
        let input = approval(&rig, target, update);
        dropped(&rig, target, &solo(&rig, target, Some(&seat), &input));
    }
}

/// The approval never covers work that still runs, and the refusal says which: a turn, also
/// behind typed text, and a background shell, also behind typed text. No seat here declared a
/// state, so a missing declaration does not hide the work either. A pane that stands in another
/// session, of ae or not, runs on there: the refusal names it. A pane that is gone is no hindrance.
#[test]
fn the_words_never_cover_a_running_turn_or_background_work() {
    let rig = Rig::new("sdrop-running");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let shell_behind_text = edit_once(SHELL, "\n❯\u{a0}\n", "\n❯\u{a0}a thought\n");
    for (update, (screen, last, named)) in (901..).zip([
        (TURN, OFFER, "turn"),
        (TURN_BEHIND_TEXT, MODE, "turn"),
        (SHELL, ONE_SHELL, "background"),
        (shell_behind_text.as_str(), ONE_SHELL, "background"),
    ]) {
        show(&rig, &target, screen, last);
        let input = approval(&rig, &target, update);
        let out = solo(&rig, &target, Some(&seat), &input);
        kept(&rig, &target, &out);
        let said = words(&out).to_lowercase();
        assert!(said.contains(named), "{named}: {said}");
    }
    let far = pair(&rig, OTHER);
    rig.tmux(&["new-session", "-d", "-s", "my-notes", "exec sleep 600"]);
    let moves = [(TURN, OFFER, OTHER), (REST, MODE, "my-notes")];
    for (update, (screen, last, there)) in (905..).zip(moves) {
        show(&rig, &target, screen, last);
        let window = format!("={there}:");
        rig.tmux(&["move-pane", "-d", "-s", &target.colead, "-t", &window]);
        let out = solo(&rig, &target, Some(&seat), &approval(&rig, &target, update));
        kept(&rig, &target, &out);
        assert!(words(&out).contains(there), "{}", words(&out));
        stands(&rig, &far, &out);
    }
    show(&rig, &target, REST, MODE);
    rig.tmux(&["kill-pane", "-t", &far.colead]);
    // A pane view of the app shows a healthy pair, and that session has no uuid of its own.
    let shown = format!("={TARGET}");
    rig.tmux(&["new", "-d", "-s", "_aeview-1-2", "-t", &shown]);
    let out = solo(&rig, &far, Some(&seat), &approval(&rig, &far, 907));
    dropped(&rig, &far, &out);
    assert!(words(&out).contains(NO_PANE), "{}", words(&out));
    rig.tmux(&["kill-session", "-t", "=_aeview-1-2"]);
    let out = solo(&rig, &target, Some(&seat), &approval(&rig, &target, 908));
    dropped(&rig, &target, &out);
    assert!(!words(&out).contains(NO_PANE), "{}", words(&out));
}

/// Run the drop while another operation holds the session, let `change` happen once the drop has
/// read the colead's screen, then let it go on. The private tmux server itself notes each read of
/// that screen, so the change falls between the first read and the lock. A product that reads only
/// under the lock never notes one here: the change then comes first, and it must refuse as well.
fn overtaken(rig: &Rig, pair: &Pair, seat: &str, input: &str, change: impl FnOnce()) -> Out {
    let name = format!(".lifecycle.{}.lock", pair.name);
    let held = ae::store::lock(&rig.root.join("sessions").join(name), Duration::ZERO)
        .expect("hold the session");
    rig.tmux(&["set-option", "-g", "@reads", ""]);
    let note = "set-option -gF @reads '#{@reads} #{pane_id}'";
    rig.tmux(&["set-hook", "-g", "after-capture-pane", note]);
    let reads = || {
        let noted = rig.tmux(&["show-options", "-gqv", "@reads"]);
        noted
            .split(' ')
            .filter(|pane| pane.trim() == pair.colead)
            .count()
    };
    std::thread::scope(|scope| {
        let drop_run = scope.spawn(|| solo(rig, pair, Some(seat), input));
        let until = Instant::now() + Duration::from_secs(8);
        let mut seen = 0;
        // One look may read the screen twice, so wait until the reads have come to rest.
        while Instant::now() < until && !drop_run.is_finished() {
            std::thread::sleep(Duration::from_millis(500));
            let now = reads();
            if now > 0 && now == seen {
                break;
            }
            seen = now;
        }
        rig.tmux(&["set-hook", "-gu", "after-capture-pane"]);
        change();
        drop(held);
        drop_run.join().expect("the drop returns")
    })
}

/// The uuid is proved before the kill, and again under the lock, and so is the running work: a
/// session that is another one by then keeps its colead, and so does a colead that took up a turn.
#[test]
fn the_session_and_its_rest_are_proved_again_under_the_lock() {
    let rig = Rig::new("sdrop-lock");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let other = pair(&rig, OTHER);
    let stale = Pair {
        id: other.id.clone(),
        lead: target.lead.clone(),
        colead: target.colead.clone(),
        ..target
    };
    let input = approval(&rig, &target, 911);
    kept(&rig, &target, &solo(&rig, &stale, Some(&seat), &input));

    show(&rig, &target, REST, MODE);
    let input = approval(&rig, &target, 912);
    let out = overtaken(&rig, &target, &seat, &input, || {
        show(&rig, &target, TURN, OFFER);
    });
    kept(&rig, &target, &out);

    let input = approval(&rig, &other, 913);
    let out = overtaken(&rig, &other, &seat, &input, || {
        let meta = rig.dir(OTHER).join("meta");
        let rows = fs::read_to_string(&meta).expect("the session record");
        let replaced = uuid_of("a-later-session");
        fs::write(&meta, rows.replace(&other.id, &replaced)).expect("another session's record");
        rig.tmux(&["set-option", "-t", OTHER, "@ae_session_uuid", &replaced]);
    });
    kept(&rig, &other, &out);

    show(&rig, &target, REST, MODE);
    let input = approval(&rig, &target, 914);
    dropped(&rig, &target, &solo(&rig, &target, Some(&seat), &input));
}

/// The orchestrator can only use a form that its instructions name, in one line and no more.
#[test]
fn the_orchestrators_instructions_name_the_form_in_one_line() {
    let form = format!("ae <name> {FORM}");
    for (file, text) in [
        (
            "orchestrator.config",
            include_str!("../../contrib/aeorchestrator/orchestrator.config"),
        ),
        (
            "CHARTER.md",
            include_str!("../../contrib/aeorchestrator/CHARTER.md"),
        ),
    ] {
        let lines: Vec<&str> = text.lines().filter(|line| line.contains(&form)).collect();
        assert_eq!(lines.len(), 1, "{file}: {lines:#?}");
    }
}

#[test]
fn goneserver156_the_dispatcher_keeps_the_colead_and_gets_only_a_usable_exit() {
    let rig = Rig::new("gonepeer");
    let seat = dispatcher(&rig);
    let target = pair(&rig, TARGET);
    let input = approval(&rig, &target, 936);
    let dir = rig.dir(TARGET);
    let missing = rig.root.join("gone");
    ae::meta::rewrite(&dir, "tmux_server", missing.to_str()).expect("socket");
    ae::meta::rewrite(&dir, "started", Some("1700000000")).expect("activity");
    let path = dir.join("meta");
    let before = fs::read(&path).expect("record");
    let proof = ["--expect-uuid", &target.id, "--owner-input", &input];
    for boot in ["1700000000", "1700000001"] {
        let mut cmd = rig.command(Some(&seat));
        cmd.env("AE_TEST_BOOT_TIME", boot);
        cmd.args([TARGET, "--solo"]).args(proof);
        let out = cmd.output().expect("bound solo");
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{said}");
        assert_eq!(fs::read(&path).expect("record retained"), before);
        assert!(live(&rig, TARGET) && runs(&rig, &target.colead), "{said}");
        if boot == "1700000000" {
            assert!(said.contains("socket missing"), "{said}");
            assert!(said.contains("must answer first"), "{said}");
            assert!(!said.contains("--assume-stopped"), "{said}");
        } else {
            let hint = format!("ae end {TARGET} --assume-stopped --keep-history");
            assert!(said.contains(&hint), "{said}");
        }
    }
}
