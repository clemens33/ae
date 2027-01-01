//! Acceptance of the instance cards: each instance keeps its card as the body of its own issue in
//! one private repository, reads the others and lists them.
//!
//! Oracle: the rulings of 1 January 2027, never the code. The clock is a value of each pass.

#![allow(
    clippy::disallowed_methods,
    reason = "the tests own their scratch root"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::time::{Duration, Instant};

use super::fake_gh::{ALPHA, BETA, GAMMA, MINUTE, NOW, REPO, Rig, peer};
use super::{Bridge, Card, Told, board_lines, doctor_line, parse};
use crate::json;

const LOGIN: &str = "no access with the active gh login";
const AWAY: &str = "GitHub is not reachable since 12:05Z";
const TWICE: &str = "another machine uses the name alpha";
const TAKEN: &str = "issue 12 holds another text";
const OLD: &str = "issue 12 already holds a card of alpha; see Several machines, Recover the state";
const MOVED: &str = "The repository, name or own issue in [cards] differs from cards/state. \
                     See Several machines, Changing the identity.";
const DAMAGED: &str = "the file cards/state is damaged; cards stop until you move it away";
const SILENT: &str = "no new card from gamma since 12:00Z";
const AGAIN: &str = "new card from gamma again";

/// A value with the form of a token, built here so that no file holds one.
fn token() -> String {
    format!("ghp_{}", "A1b2".repeat(9))
}

fn board(rig: &Rig, minute: i64) -> String {
    board_lines(&rig.paths(), rig.at(minute)).join("\n")
}

fn doctor(rig: &Rig, minute: i64) -> String {
    doctor_line(&rig.paths(), rig.at(minute)).unwrap_or_default()
}

/// Whether the board and the doctor both say `text`.
fn both(rig: &Rig, minute: i64, text: &str) -> bool {
    board(rig, minute).contains(text) && doctor(rig, minute).contains(text)
}

fn neither(rig: &Rig, minute: i64, text: &str) -> bool {
    !(board(rig, minute) + &doctor(rig, minute)).contains(text)
}

/// The line of `name` on the board.
fn line(rig: &Rig, minute: i64, name: &str) -> String {
    let board = board(rig, minute);
    let lines: Vec<&str> = board.lines().filter(|line| line.contains(name)).collect();
    assert_eq!(lines.len(), 1, "one line for {name}: {board}");
    lines[0].to_owned()
}

fn own(rig: &Rig) -> Card {
    parse(rig.gh.own().as_bytes()).expect("a readable card on its own issue")
}

/// A rig whose neighbour wrote revision 5 at minute 0.
fn watching() -> Rig {
    let rig = Rig::new();
    rig.gh.put(GAMMA, peer(GAMMA, 5, NOW));
    rig
}

/// Whether the folder of the feature holds the lock and the state alone.
fn tidy(rig: &Rig) -> bool {
    let folder = fs::read_dir(rig.paths().ae_home.join("cards")).expect("the folder");
    let mut names: Vec<_> = folder.flatten().map(|file| file.file_name()).collect();
    names.sort();
    names == ["lock", "state"]
}

/// Kills a product that keeps the stub of these tests, or has other ways under test.
#[test]
fn cards_list_the_product_is_compiled_without_the_test_seed() {
    let read = |path: &str| {
        let text = fs::read_to_string(path).unwrap_or_default();
        text.split_whitespace().collect::<String>()
    };
    let product = read("src/l3_services/cards.rs") + &read("src/l3_services/cards/github.rs");
    let hooks = read("src/l3_services/telegram/bridge.rs")
        + &read("src/l4_orchestration/teams_lifecycle/daemon.rs");
    // Only modules and the one call of the fake are for tests.
    let mut gates: Vec<&str> = product.split("#[cfg(test)]").skip(1).collect();
    gates.retain(|gate| !gate.starts_with("mod") && !gate.starts_with("pub(crate)mod"));
    let fake = |gate: &&str| gate.starts_with("ifletSome(answer)=fake_gh::answer(");
    assert!(gates.len() == 1 && gates.iter().all(fake), "{gates:?}");
    for other in ["not(test", "cfg!(", "cfg_attr", "any(test", "all(test"] {
        let used = product.contains(other) || hooks.contains(other);
        assert!(!used, "{other}");
    }
    for call in ["cards::", "crate::cards::"] {
        assert!(!hooks.contains(&format!("#[cfg(test)]{call}")), "{call}");
    }
    for (registry, line) in [
        (include_str!("../../l3_services.rs"), "pub mod cards;"),
        (include_str!("../../lib.rs"), "pub use l3_services::cards;"),
    ] {
        let (before, _) = registry.split_once(line).expect("the registration");
        let seed = before.trim_end().ends_with("#[cfg(test)]");
        assert!(!seed, "{line} is for tests only");
    }
}

#[test]
fn cards_list_the_text_has_one_form_and_a_damaged_one_is_no_card() {
    let mut card = Card {
        name: "gamma".to_owned(),
        rev: 7,
        at: NOW,
        version: "2027.1.6".to_owned(),
        awake: "08:00-20:00".to_owned(),
        decisions: 2,
        needs: 1,
        text: Vec::new(),
    };
    let text = peer(GAMMA, 7, NOW);
    assert_eq!(card.render().trim_end(), text.trim_end());
    card.text = vec![("D3".to_owned(), "Choose the name".to_owned())];
    let full = format!("{text}decision: D3 Choose the name\n");
    assert_eq!(card.render().trim_end(), full.trim_end());

    let (first, rest) = full.split_once('\n').expect("lines");
    let turned: Vec<&str> = rest.lines().rev().collect();
    let turned = format!("{first}\nmood: unknown key\n{}\n", turned.join("\n"));
    for good in [&full, &turned] {
        let read = parse(good.as_bytes()).expect("a good card");
        assert_eq!(read.render(), card.render(), "{good}");
    }
    for bad in [
        full.replace("card v1", "card v2"),
        full.replace("rev: 7\n", ""),
        full.replace("rev: 7", "rev: 0"),
        full.replace("rev: 7", "rev: 7\nrev: 8"),
        full.replace("name: gamma\n", ""),
        full.replace("2027-01-01T12:00:00Z", "noon"),
        format!("{full}mood: {}\n", "x".repeat(1 << 20)),
    ] {
        assert!(
            parse(bad.as_bytes()).is_none(),
            "{}",
            &bad[..bad.len().min(300)]
        );
    }
    assert!(parse(b"card v1\nname: \xff\n").is_none());

    card.text = vec![("D3".to_owned(), "Choose\nrev: 99\r\nname: other".to_owned())];
    let read = parse(card.render().as_bytes()).expect("a text cannot break its card");
    assert_eq!((read.rev, read.name.as_str()), (7, "gamma"));
}

/// Kills a default that is on, and a target that `gh` would fill in or read as an option.
#[test]
fn cards_list_off_or_damaged_settings_start_nothing_and_leave_nothing() {
    let mut wrong = Vec::new();
    for (from, to) in [
        ("cards = on", "cards = off"),
        ("name = alpha\n", ""),
        ("name = alpha", "name = delta"),
        (REPO, "{owner}/{repo}"),
        (REPO, "example-owner/../example-cards"),
        (REPO, "-example-owner/example-cards"),
        (REPO, "https://github.com/example-owner/example-cards"),
        ("alpha:12", "alpha:0"),
        ("alpha:12", "alpha:12/comments"),
        ("beta:13", "beta:12"),
        ("beta:13", "alpha:13"),
        ("awake = 08:00-20:00", "awake = 08:00-08:00"),
        ("awake = 08:00-20:00\n", ""),
        ("[cards]\n", "[cards]\ntext = maybe\n"),
        ("\ngh = /", "\ngh = "),
        ("[features]\ncards = on\n", ""),
    ] {
        let rig = watching();
        rig.edit(from, to);
        rig.run(0, 10);
        let calls = rig.gh.take("").len();
        let left = rig.paths().ae_home.join("cards").exists();
        let off = to.contains("off") || from.contains("[features]");
        let said = (board(&rig, 10).is_empty(), doctor(&rig, 10).is_empty());
        if (calls, left, said) != (0, false, (true, off)) {
            wrong.push(format!(
                "{to:?}: {calls} calls, folder {left}, silent {said:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let rig = watching();
    rig.run(0, 0);
    assert_eq!(own(&rig).name, "alpha", "the control writes a card");
}

#[test]
fn cards_list_one_issue_text_is_replaced_every_five_minutes() {
    let rig = watching();
    rig.run(0, 0);
    let calls = rig.gh.take("");
    let place = |method: &str, end: &str| {
        let mut calls = calls.iter();
        calls.position(|call| call.method == method && call.path.ends_with(end))
    };
    let private = place("GET", "/example-cards").expect("the repository is read");
    let read = place("GET", "/issues/12").expect("its own issue is read");
    let write = place("PATCH", "/issues/12").expect("a write");
    assert!(private.max(read) < write, "{calls:?}");
    let first = own(&rig);
    assert!(first.rev > 0 && !first.version.is_empty() && first.at == NOW);
    let counts = (first.decisions, first.needs, first.text.len());
    assert_eq!((first.awake.as_str(), counts), ("08:00-20:00", (0, 0, 0)));
    assert!(tidy(&rig));

    rig.run(1, 1);
    rig.pass(Bridge::Teams, 2, &mut |_| Told::Sent);
    assert!(rig.gh.take("").is_empty(), "one turn in five minutes");
    rig.pass(Bridge::Teams, 5, &mut |_| Told::Sent);
    let second = own(&rig);
    assert!(second.rev > first.rev && second.at == NOW + 5 * MINUTE);
    rig.run(14_400, 14_400);
    rig.run(15, 15);
    assert_eq!(own(&rig).at, rig.at(15), "the clock went back");
    let mut writes = rig.gh.take("PATCH").into_iter();
    assert!(writes.all(|call| call.path.ends_with("/issues/12")));
}

/// Kills a card that says more than the owner chose, and a secret that leaves the machine.
#[test]
fn cards_list_numbers_by_default_and_short_decisions_on_request() {
    let (rig, secret) = (Rig::new(), token());
    let base = rig.base.display().to_string();
    for (name, digit, role, state) in [
        ("review-desk", 1, "meta_agent=true\n", "working"),
        ("review-work", 2, "", "waiting-user"),
    ] {
        let dir = rig.paths().ae_home.join("sessions").join(name);
        fs::create_dir_all(&dir).expect("a session");
        let meta = format!(
            "schema=2\nsession_id=0199c0de-{digit}111-4890-abcd-ef0123456789\nlayout=lead-pair\n\
             seat.main=lead\nseat.worker.0=colead\ntmux_server_kind=socket\ntmux_server={base}/s\n\
             local_config={base}/ae/orchestrator.config\n{role}"
        );
        fs::write(dir.join("meta"), meta).expect("its meta");
        let rows = ["waiting-user", state].map(|state| {
            format!(
                r#"{{"ts":"2027-01-01T11:00:00Z","actor":"lead","action":"state","ref":"{state}","summary":"private reason"}}"#
            )
        });
        fs::write(dir.join(crate::store::EVENTS), rows.join("\n") + "\n").expect("its journal");
    }
    let desk = format!(
        "ae-desk 1\nupdated 2027-01-01T11:00:00Z\nD3\tChoose the name\nD4\tUse {secret} or not\n\
         L7\tNo decision\n"
    );
    let record = rig.paths().ae_home.join("sessions/review-desk/desk-record");
    fs::write(record, desk).expect("its board");

    rig.run(0, 0);
    let card = own(&rig);
    assert_eq!((card.decisions, card.needs, card.text.len()), (2, 1, 0));
    assert!(!rig.gh.own().contains("Choose"), "numbers only");
    rig.edit("[cards]\n", "[cards]\ntext = on\n");
    rig.run(5, 5);
    let card = own(&rig);
    let chosen = vec![("D3".to_owned(), "Choose the name".to_owned())];
    assert_eq!((card.decisions, card.needs, card.text), (2, 1, chosen));
    let calls = rig.gh.take("");
    for hidden in [
        secret.as_str(),
        &base,
        "review-",
        "private reason",
        "No decision",
    ] {
        let left = calls.iter().any(|call| call.body.contains(hidden));
        assert!(!left, "{hidden} left the machine");
    }
}

/// Kills a check at enrolment only, and a redirect that leads to another repository.
#[test]
fn cards_list_nothing_is_written_while_privacy_is_unknown() {
    for (private, name, text) in [
        (false, REPO, None),
        (true, "example-owner/other", None),
        (true, REPO, Some("{}")),
    ] {
        let rig = watching();
        let set = |private: bool, name: &'static str, text: Option<&str>| {
            (rig.gh.world().private, rig.gh.world().full_name) = (private, name);
            rig.gh.heal();
            if let Some(text) = text {
                rig.gh
                    .fault(("GET", "/example-cards"), Some(0), text, false);
            }
        };
        set(private, name, text);
        rig.run(0, 10);
        assert!(rig.gh.take("PATCH").is_empty(), "{private} {name} {text:?}");
        assert!(!doctor(&rig, 10).is_empty(), "the doctor names a cause");
        set(true, REPO, None);
        rig.run(15, 15);
        let rev = own(&rig).rev;
        set(private, name, text);
        rig.run(20, 30);
        assert_eq!(own(&rig).rev, rev, "the check stands before every write");
    }
}

/// Kills a write over the text of somebody else. Only a blank issue or its own card is its place.
#[test]
fn cards_list_only_a_blank_issue_or_its_own_card_is_written() {
    let card = peer(GAMMA, 3, NOW);
    for (body, home, pull, cause) in [
        ("", REPO, false, None),
        (" \n\r\n", REPO, false, None),
        ("A note of the owner", REPO, false, Some(TAKEN)),
        (card.as_str(), REPO, false, Some(TAKEN)),
        ("card v1\nname: alpha\n", REPO, false, Some("")),
        ("", REPO, true, Some(TAKEN)),
        ("", "example-owner/other", false, Some("")),
    ] {
        let rig = Rig::new();
        rig.gh.put(ALPHA, body.to_owned());
        (rig.gh.world().home, rig.gh.world().pull) = (home, pull);
        rig.run(0, 0);
        let writes = rig.gh.take("PATCH").len();
        assert_eq!(writes, usize::from(cause.is_none()), "{body:?} {home}");
        if let Some(cause) = cause {
            assert_eq!(rig.gh.own(), body);
            let named = both(&rig, 0, cause) && !doctor(&rig, 0).is_empty();
            assert!(named, "{body:?} {home}: {}", doctor(&rig, 0));
        }
    }
    // Another issue of the same repository answers.
    for (number, address) in [(99, 99), (99, ALPHA), (ALPHA, 99)] {
        let rig = Rig::new();
        let url = format!("https://api.github.com/repos/{REPO}/issues/{address}");
        let text = format!(r#"{{"number":{number},"url":"{url}","body":""}}"#);
        rig.gh.fault(("GET", "/issues/12"), Some(0), &text, false);
        rig.run(0, 0);
        let named = !doctor(&rig, 0).is_empty();
        assert!(named && rig.gh.take("PATCH").is_empty(), "{text}");
    }
}

/// A lost reply is no second writer. A higher revision is one. Without the own state nobody knows
/// who wrote the card, so ae stops as well and blames no other machine.
/// After the owner blanks the issue, a new start stands above every number that others remember.
#[test]
fn cards_list_a_second_writer_stops_the_card_and_a_lost_reply_does_not() {
    for lands in [true, false] {
        let rig = Rig::new();
        rig.run(0, 0);
        let first = own(&rig).rev;
        rig.gh.take("");
        rig.gh.fault(("PATCH", ""), None, "", lands);
        rig.run(5, 5);
        rig.gh.heal();
        assert_eq!(rig.gh.take("PATCH").len(), 1, "one try each turn");
        rig.run(6, 6);
        assert!(rig.gh.take("").is_empty(), "no new try before its turn");
        rig.run(10, 10);
        let card = own(&rig);
        assert!(card.rev > first + 1 && card.at == rig.at(10), "{card:?}");
        assert!(neither(&rig, 10, TWICE), "landed {lands}");

        let high = card.rev + 40;
        let other = rig
            .gh
            .own()
            .replace(&card.rev.to_string(), &high.to_string());
        rig.gh.put(ALPHA, other.clone());
        rig.gh.take("");
        for (minute, cause, never) in [(15, TWICE, OLD), (20, OLD, TWICE)] {
            rig.run(minute, minute);
            assert!(rig.gh.take("PATCH").is_empty(), "minute {minute}");
            assert_eq!(rig.gh.own(), other, "the card of the other machine");
            assert!(both(&rig, minute, cause), "minute {minute}");
            assert!(neither(&rig, minute, never), "minute {minute}");
            // The next turn starts without a state.
            let folder = rig.paths().ae_home.join("cards");
            fs::remove_dir_all(folder).expect("the folder");
        }
        rig.gh.put(ALPHA, String::new());
        rig.run(25, 25);
        assert!(own(&rig).rev > high, "the others see a new card");
    }
}

#[test]
fn cards_list_a_missing_login_and_an_unreachable_github_have_their_own_words() {
    for (code, text, cause) in [
        (Some(1), r#"{"message":"Raw","status":"401"}"#, LOGIN),
        (Some(1), r#"{"message":"Raw","status":"403"}"#, LOGIN),
        (Some(1), r#"{"message":"Raw","status":"404"}"#, LOGIN),
        (Some(4), "", LOGIN),
        (Some(1), "", AWAY),
        (None, "", AWAY),
        (Some(1), r#"{"message":"Raw","status":"502"}"#, AWAY),
        (Some(0), r#"{"private":tr"#, AWAY),
    ] {
        let rig = watching();
        rig.run(0, 0);
        let first = own(&rig).rev;
        rig.gh.fail(code, text);
        rig.gh.take("");
        rig.run(5, 10);
        assert_eq!(rig.gh.take("").len(), 2, "{text:?}: one call each turn");
        let other = if cause == AWAY {
            LOGIN
        } else {
            "not reachable"
        };
        assert!(both(&rig, 10, cause), "{code:?} {text:?}");
        assert!(neither(&rig, 10, other) && neither(&rig, 10, "Raw"));
        rig.gh.heal();
        rig.run(15, 15);
        assert!(own(&rig).rev > first, "{text:?}: the same issue goes on");
        assert!(neither(&rig, 15, cause), "{code:?} {text:?}");
    }
}

#[test]
fn cards_list_a_held_lock_stops_the_other_bridge_at_once() {
    let rig = watching();
    rig.run(0, 0);
    let (first, lock) = (own(&rig).rev, rig.paths().ae_home.join("cards/lock"));
    rig.gh.take("");
    let held = crate::store::lock(&lock, Duration::ZERO).expect("the lock is free after a pass");
    let began = Instant::now();
    rig.pass(Bridge::Teams, 5, &mut |_| Told::Sent);
    assert!(began.elapsed() < Duration::from_secs(5) && rig.gh.take("").is_empty());
    drop(held);
    rig.pass(Bridge::Teams, 5, &mut |_| Told::Sent);
    assert!(own(&rig).rev > first, "the other bridge goes on");
}

#[test]
fn cards_list_a_damaged_state_stays_and_stops_every_call() {
    let rig = watching();
    rig.run(0, 0);
    let state = rig.paths().ae_home.join("cards/state");
    let rights = fs::metadata(&state).expect("the state").permissions();
    assert_eq!(rights.mode() & 0o777, 0o600);
    fs::write(&state, b"\xffbroken").expect("a damaged state");
    rig.gh.take("");
    rig.run(5, 15);
    assert!(rig.gh.take("").is_empty(), "no call with a damaged state");
    assert_eq!(fs::read(&state).expect("the state"), b"\xffbroken");
    assert!(both(&rig, 15, DAMAGED));
}

/// The board reads the saved state only, its ages grow, and a card of a peer stays plain data.
#[test]
fn cards_list_the_board_shows_saved_ages_and_no_active_text() {
    let rig = Rig::new();
    let hostile = "decision: D1 @everyone [go](https://example.invalid) /stop\n";
    rig.gh.put(GAMMA, peer(GAMMA, 5, NOW) + hostile);
    rig.run(0, 0);
    rig.gh.take("");
    line(&rig, 0, "alpha");
    assert!(line(&rig, 0, "beta").contains("no card from beta yet"));
    assert_ne!(line(&rig, 0, "gamma"), line(&rig, 120, "gamma"), "an age");
    for active in ["@", "](", "https:", "/stop"] {
        assert!(!board(&rig, 0).contains(active), "{active}");
    }
    assert!(rig.gh.take("").is_empty(), "a reader asks nobody");
    let broken = peer(BETA, 5, NOW).replace("rev: 5", "rev: many");
    for damaged in [broken, peer(GAMMA, 5, NOW)] {
        let rig = Rig::new();
        rig.gh.put(BETA, damaged);
        rig.run(0, 0);
        assert!(!line(&rig, 0, "beta").contains("no card from beta yet"));
    }
}

/// Kills "the last read wins": an old revision that comes back never looks new.
#[test]
fn cards_list_an_older_or_equal_revision_never_looks_newer() {
    let shown = |rig: Rig, later: Option<i64>| {
        rig.run(0, 0);
        if let Some(rev) = later {
            rig.gh.put(GAMMA, peer(GAMMA, rev, rig.at(60)));
        }
        rig.run(60, 60);
        line(&rig, 60, "gamma")
    };
    // The same two cards are news for an instance that saw none before.
    let news = [4, 5].map(|rev| shown(Rig::new(), Some(rev)));
    for later in [None, Some(4), Some(5)] {
        let old = shown(watching(), later);
        assert!(!news.contains(&old), "{later:?} after revision 5: {old}");
    }
}

/// The real start of the configured program, on a thread without the fake.
fn started(rig: &Rig) -> Duration {
    let (paths, began) = (rig.paths(), Instant::now());
    let run = move || super::pass(&paths, Bridge::Telegram, NOW, &mut |_| Told::Sent);
    std::thread::spawn(run).join().expect("the pass ends");
    began.elapsed()
}

#[test]
fn cards_list_the_program_gets_exact_words_a_private_file_and_no_override() {
    let rig = Rig::new();
    rig.recorder();
    started(&rig);
    let sent = json::parse(&rig.noted("sent")).expect("the body arrives whole");
    let card = parse(sent.get_str("body").expect("a text").as_bytes()).expect("a card");
    assert_eq!(card.name, "alpha");
    let (calls, start) = (rig.noted("calls"), "api --hostname github.com --method ");
    assert!(calls.lines().all(|call| call.starts_with(start)), "{calls}");
    assert!(!calls.contains("card v1"), "{calls}");
    assert!(rig.noted("rights").starts_with("-rw-------"), "private");
    assert!(tidy(&rig), "the file is gone");
    let here = std::env::current_dir().expect("a folder");
    let folder = rig.noted("folder");
    let foreign = |line: &str| here != std::path::Path::new(line);
    assert!(folder.lines().all(foreign), "{folder}");

    // The runner of the tests sets CARGO_MANIFEST_DIR, so an environment that is handed on shows.
    let env = rig.noted("env");
    let has = |start: &str| env.lines().any(|name| name.starts_with(start));
    let handed = std::env::var_os("CARGO_MANIFEST_DIR").is_some();
    assert!(handed && has("PATH"), "the control: {env}");
    let home = rig.noted("home");
    let absolute = home.lines().all(|answer| answer == "yes");
    assert!(!home.is_empty() && absolute, "{home:?}");
    for name in ["CARGO", "GH_", "GITHUB_"] {
        assert!(!has(name), "{name} reached the program: {env}");
    }
}

/// Kills a wait without an end, an answer without a bound, and a raw text of the program.
#[test]
fn cards_list_a_hanging_flooding_or_talking_program_ends_as_a_plain_cause() {
    let secret = token();
    let talk = format!("echo {secret}; echo {secret} >&2; exit 1");
    let flood = "/usr/bin/head -c 50000000 /dev/zero; exec /bin/sleep 300";
    for end in ["exec /bin/sleep 300", flood, talk.as_str()] {
        let rig = Rig::new();
        rig.program(end);
        let took = started(&rig);
        assert!(took < Duration::from_secs(40), "{end}: {took:?}");
        let cause = "GitHub is not reachable since 12:00Z";
        assert!(both(&rig, 0, cause) && neither(&rig, 0, &secret), "{end}");
        let state = fs::read(rig.paths().ae_home.join("cards/state")).unwrap_or_default();
        assert!(!String::from_utf8_lossy(&state).contains(&secret), "kept");
    }
    let rig = Rig::new();
    rig.recorder();
    let script = rig.noted("gh");
    rig.program(&script.replace("*PATCH*)", "*PATCH*) exit 1 ;;\n*NEVER*)"));
    started(&rig);
    assert!(rig.noted("calls").contains("PATCH"), "the write was tried");
    assert!(tidy(&rig), "the file of a failed write is gone");
}

/// One orchestrator whose board holds a decision for each line, with the numbers D1, D2 and so on.
fn decide(rig: &Rig, texts: &str) {
    let dir = rig.paths().ae_home.join("sessions/review-desk");
    fs::create_dir_all(&dir).expect("a session");
    let base = rig.base.display();
    let meta = format!(
        "schema=2\nsession_id=0199c0de-1111-4890-abcd-ef0123456789\nlayout=lead-pair\n\
         seat.main=lead\nseat.worker.0=colead\ntmux_server_kind=socket\ntmux_server={base}/s\n\
         local_config={base}/ae/orchestrator.config\nmeta_agent=true\n"
    );
    fs::write(dir.join("meta"), meta).expect("its meta");
    let rows = (1..).zip(texts.lines());
    let rows = rows.map(|(id, text)| format!("D{id}\t{text}\n"));
    let desk = "ae-desk 1\nupdated 2027-01-01T11:00:00Z\n".to_owned() + &rows.collect::<String>();
    fs::write(dir.join("desk-record"), desk).expect("its board");
}

/// Kills an open text on GitHub, a fence that a text can close, and a path that leaves the machine.
#[test]
fn cards_text_goes_out_in_one_fence_and_without_a_path() {
    let (rig, link) = (Rig::new(), "Use A, B (or C): https://example.invalid?");
    rig.edit("[cards]\n", "[cards]\ntext = on\n");
    let held = "Read /srv/plan\nRead ~/plan\nSet at=/srv/plan\nRead \"/srv/plan\" now\n\
                Read „/srv/plan“ now\nAsk (/srv/plan)\nUse `plan` now";
    decide(&rig, &format!("{link}\nDo 3/4 and/or wait\n{held}"));
    rig.run(0, 0);
    let (body, card) = (rig.gh.own(), own(&rig));
    let fenced = body.starts_with("```") && body.trim_end().ends_with("\n```");
    assert!(fenced && body.matches('`').count() == 6, "{body}");
    assert!(!body.contains("plan"), "{body}");
    let sent: Vec<&str> = card.text.iter().map(|(_, text)| text.as_str()).collect();
    let right = (9, vec![link, "Do 3/4 and/or wait"]);
    assert_eq!((card.decisions, sent), right);
    // GitHub keeps the old bodies, so no later one may say the text again.
    rig.edit("text = on", "text = off");
    rig.gh.take("");
    rig.run(5, 10);
    let later = rig.gh.take("PATCH");
    let said: String = later.iter().map(|call| call.body.as_str()).collect();
    assert!(later.len() == 2 && !said.contains(link), "{said}");
}

/// Kills a fourth decision, an endless one, an active one, and a text that its owner took back.
#[test]
fn cards_text_shows_three_passive_decisions_of_a_peer() {
    let rig = Rig::new();
    let texts = format!(
        "decision: D1 Choose the name {}\ndecision: D2 Ping @all [go](https://example.invalid) \
         /stop\ndecision: D3 Ring\u{7} now\ndecision: D4 Fourth\n",
        "é".repeat(400)
    );
    let card = peer(GAMMA, 5, NOW).replace("decisions: 2", "decisions: 4");
    rig.gh.put(GAMMA, format!("```\n{card}{texts}```\n"));
    // A card without a fence counts, but its text stays hidden.
    rig.gh
        .put(BETA, peer(BETA, 5, NOW) + "decision: D1 Open text\n");
    rig.run(0, 0);
    line(&rig, 0, "gamma");
    assert!(line(&rig, 0, "beta").contains("2 decisions"));
    let shown = board(&rig, 0);
    for there in ["Choose the name", "D2", "D3"] {
        assert!(shown.contains(there), "{there}: {shown}");
    }
    for hidden in ["Open", "Ping", "Ring", "/stop", "@", "`", "Fourth", "D4"] {
        assert!(!shown.contains(hidden), "{hidden}: {shown}");
    }
    let letters = shown.matches('é').count();
    assert!((100..=160).contains(&letters), "{letters}");
    let (cache, text) = (rig.base.join("ae/cards/state"), rig.noted("ae/cards/state"));
    fs::write(&cache, text.replace("Choose the name", "Ask @all")).expect("a changed cache");
    assert!(text.contains("Choose the name") && !board(&rig, 0).contains("@all"));
    fs::write(&cache, &text).expect("the cache again");
    rig.gh.put(GAMMA, peer(GAMMA, 6, rig.at(5)));
    // The shape of a real decision: it has no unsafe part, so all of it is shown.
    let real = "Publish v2027.1.8 from box2? 1) yes, aedev:lead starts 2) wait 3/4 h \
                (recommend 1) #shop";
    let card = peer(BETA, 6, rig.at(5)) + "decision: D1 " + real;
    rig.gh.put(BETA, format!("```\n{card}\n```\n"));
    rig.run(5, 5);
    assert!(board(&rig, 5).contains(real), "{}", board(&rig, 5));
    let state = rig.noted("ae/cards/state");
    let left = (state.clone() + &board(&rig, 5)).contains("Choose the name");
    assert!(!state.is_empty() && !left, "{state}");
}

/// Kills an age that stands still, a limit that is off by one, and "1 decisions".
#[test]
fn cards_text_the_doctor_ages_the_own_card_and_one_decision_is_singular() {
    let rig = Rig::new();
    for (issue, count) in [(BETA, "1"), (GAMMA, "2")] {
        let card = peer(issue, 5, NOW).replace("decisions: 2", &format!("decisions: {count}"));
        rig.gh.put(issue, card);
    }
    let never = doctor(&rig, 0);
    rig.run(0, 0);
    assert_ne!(never, doctor(&rig, 0), "no own card yet");
    let (one, two) = (line(&rig, 0, "beta"), line(&rig, 0, "gamma"));
    let right = one.contains("1 decision") && !one.contains("decisions");
    assert!(right && two.contains("2 decisions"), "{one} {two}");
    let after = |seconds: i64| doctor_line(&rig.paths(), NOW + seconds).unwrap_or_default();
    let late = "no new own card since 12:00Z";
    assert_ne!(after(60), after(900), "an age");
    assert!(!after(900).contains(late) && after(901).contains(late));
}

/// Kills a file that stays after a killed bridge, and a cleaning that does not hold the lock.
#[test]
fn cards_text_a_left_input_file_goes_under_the_lock_alone() {
    let rig = Rig::new();
    rig.run(0, 0);
    let (cards, leaf) = (rig.base.join("ae/cards"), rig.base.join("ae/cards/input"));
    std::os::unix::fs::symlink(rig.base.join("token"), &leaf).expect("a link at its place");
    let held = crate::store::lock(&cards.join("lock"), Duration::ZERO).expect("a free lock");
    rig.gh.fail(None, ""); // Only the cleaning can touch the file.
    rig.run(5, 5);
    assert!(leaf.is_symlink(), "cleaned without the lock");
    drop(held);
    rig.run(5, 5);
    assert!(tidy(&rig) && rig.noted("token") == "000:example\n");
    fs::copy(cards.join("state"), &leaf).expect("a private plain file");
    rig.run(10, 10);
    assert!(tidy(&rig), "a plain file stays");
}

/// Exactly one line came, at `minute`, and it says `text`.
fn once(told: &[(i64, String)], minute: i64, text: &str) -> bool {
    matches!(told, [(at, line)] if *at == minute && line.contains(text))
}

#[test]
fn cards_alert_half_an_hour_makes_one_alert_and_one_return() {
    let rig = watching();
    rig.gh.put(BETA, peer(BETA, 5, NOW));
    assert_eq!(rig.run(0, 25), []);
    assert!(once(&rig.run(30, 60), 30, SILENT), "one observer each");
    rig.gh.put(GAMMA, peer(GAMMA, 6, rig.at(65)));
    assert!(once(&rig.run(65, 90), 65, AGAIN));
    assert!(once(&rig.run(95, 120), 95, "gamma since 13:05Z"));
}

/// Kills "higher means alive", "last read wins" and a return by a card of another name.
#[test]
fn cards_alert_a_stale_or_damaged_card_is_no_sign_of_life() {
    let rig = watching();
    assert!(once(&rig.run(0, 30), 30, SILENT));
    let cards = [(20, -6), (15, 0), (20, 0), (21, -3), (22, 2)];
    for (minute, (rev, hours)) in (35..).step_by(5).zip(cards) {
        let card = peer(GAMMA, rev, rig.at(minute + hours * 60));
        rig.gh.put(GAMMA, card);
        assert_eq!(rig.run(minute, minute), [], "revision {rev}");
    }
    for (minute, body) in [(60, peer(BETA, 30, rig.at(60))), (65, String::new())] {
        rig.gh.put(GAMMA, body);
        assert_eq!(rig.run(minute, minute), [], "minute {minute}");
    }
    rig.gh.put(GAMMA, peer(GAMMA, 40, rig.at(70)));
    assert!(once(&rig.run(70, 95), 70, AGAIN));
}

/// Kills a silence that counts the sleep or the outage of the observer, and an alert that never
/// comes after one.
#[test]
fn cards_alert_half_an_hour_of_good_reads_stands_before_the_alert() {
    for (first, last, code, text) in [
        (200, 0, None, ""),
        (36, 0, None, ""),
        (25, 195, None, ""),
        (25, 195, Some(1), r#"{"status":"404"}"#),
        (10, 10, None, ""),
    ] {
        let rig = watching();
        let good = if last > 0 { first - 5 } else { 20 };
        assert_eq!(rig.run(0, good), []);
        rig.gh.fail(code, text);
        assert_eq!(rig.run(first, last), [], "{text:?}");
        rig.gh.heal();
        let back = if last > 0 { last + 5 } else { first };
        assert_eq!(rig.run(back, back + 25), [], "the gap does not count");
        let told = rig.run(back + 30, back + 60);
        assert!(
            once(&told, back + 30, SILENT),
            "{first} to {last}: {told:?}"
        );
    }
    let rig = watching();
    rig.run(0, 20);
    let told = rig.run(35, 60);
    assert!(once(&told, 35, SILENT), "a pause of 15 minutes counts");
}

#[test]
fn cards_alert_silence_counts_only_inside_the_awake_hours_of_the_card() {
    for (awake, written, alert) in [("08:00-20:00", 470, 1230), ("22:00-06:00", 710, 740)] {
        let rig = Rig::new();
        let card = peer(GAMMA, 5, rig.at(written));
        rig.gh.put(GAMMA, card.replace("08:00-20:00", awake));
        assert_eq!(rig.run(written, alert - 5), [], "{awake}");
        assert_eq!(rig.run(alert, alert).len(), 1, "{awake}");
    }
}

#[test]
fn cards_alert_each_instance_watches_the_one_before_it() {
    for (ring, watched) in [
        ("gamma:14, alpha:12, beta:13", "gamma"),
        ("beta:13, alpha:12, gamma:14", "beta"),
        ("alpha:12, gamma:14, beta:13", "beta"),
        ("alpha:12", "nobody"),
    ] {
        let rig = watching();
        rig.gh.put(BETA, peer(BETA, 5, NOW));
        rig.edit("alpha:12, beta:13, gamma:14", ring);
        let told = rig.run(0, 60);
        let alert = once(&told, 30, &format!("from {watched} since"));
        assert!(alert || told.is_empty() && watched == "nobody", "{told:?}");
        assert_eq!(own(&rig).name, "alpha", "{ring}");
    }
}

/// Kills "the bridge with the lock tells", a lost line, a doubled one, and one that came too late.
#[test]
fn cards_alert_an_owed_line_goes_out_once_by_the_right_bridge() {
    for (case, offers) in [
        ("refused", (3, 0)),
        ("unknown", (1, 0)),
        ("both", (1, 0)),
        ("teams", (0, 1)),
        ("late", (1, 0)),
        ("outage", (1, 0)),
    ] {
        let rig = watching();
        if case == "teams" {
            rig.edit("enabled = true", "enabled = false");
            rig.edit("[features]", "[teams]\nenabled = true\n\n[features]");
        }
        let (mut telegram, mut teams) = (0, 0);
        for minute in (0..=60).step_by(5) {
            if case == "late" && minute == 35 {
                rig.gh.put(GAMMA, peer(GAMMA, 6, rig.at(35)));
            }
            if case == "outage" && minute == 35 {
                rig.gh.fail(None, "");
            }
            if matches!(case, "both" | "teams") {
                rig.pass(Bridge::Teams, minute, &mut |_| {
                    assert_eq!(minute, 30, "{case}");
                    teams += 1;
                    Told::Sent
                });
            }
            if case != "teams" {
                rig.pass(Bridge::Telegram, minute, &mut |_| {
                    assert_eq!(minute, 30 + 5 * telegram, "{case}");
                    telegram += 1;
                    match case {
                        "unknown" => Told::Unknown,
                        "refused" if telegram == 3 => Told::Sent,
                        "refused" | "late" | "outage" => Told::Refused,
                        _ => Told::Sent,
                    }
                });
            }
        }
        assert_eq!((telegram, teams), offers, "{case}");
    }
}

const SECOND: &str = "example-owner/second";

fn state(rig: &Rig) -> Vec<u8> {
    fs::read(rig.paths().ae_home.join("cards/state")).expect("the saved state")
}

/// A turn of both bridges. No line may go out.
fn quiet(rig: &Rig, minute: i64) {
    for bridge in [Bridge::Telegram, Bridge::Teams] {
        rig.pass(bridge, minute, &mut |line| panic!("{minute}: {line}"));
    }
}

/// The edits that give this installation another identity, and whether GitHub answers there.
const CHANGES: [(&[(&str, &str)], bool); 6] = [
    (&[(REPO, "example-owner/typo")], false),
    (&[(REPO, "other-owner/example-cards")], false),
    (&[(REPO, SECOND)], true),
    (&[("name = alpha", "name = beta")], true),
    (&[("alpha:12", "alpha:22")], true),
    (
        &[("name = alpha", "name = delta"), ("alpha:12", "delta:12")],
        true,
    ),
];

/// Kills a typing error that forgets the own revision, a card that goes to a place which answers
/// by chance, and a pin that one failed turn takes away.
#[test]
fn cards_repo_a_changed_identity_asks_nobody_and_the_correction_goes_on() {
    let all = [false, true].map(|failed| CHANGES.map(|(edits, answers)| (edits, answers, failed)));
    for (edits, answers, failed) in all.concat() {
        let rig = watching();
        rig.run(0, 0);
        let first = own(&rig);
        if failed {
            rig.gh.fail(None, "");
        }
        rig.run(5, 5);
        rig.gh.heal();
        let (last, saved) = (own(&rig), state(&rig));
        assert_eq!(last.rev == first.rev, failed, "the control");
        let bodies = rig.gh.world().bodies.clone();
        rig.gh.take("");
        for (from, to) in edits {
            rig.edit(from, to);
        }
        if !answers {
            rig.gh.fail(Some(1), r#"{"status":"404"}"#);
        } else if edits[0].1 == SECOND {
            rig.gh.turn_to(SECOND);
        }
        for minute in [10, 15] {
            quiet(&rig, minute);
            assert_eq!(rig.gh.take("").len(), 0, "{edits:?}: a call");
            assert!(state(&rig) == saved && tidy(&rig), "{edits:?}: the state");
            assert!(both(&rig, minute, MOVED), "{}", doctor(&rig, minute));
            for hidden in ["owner", "second", "beta", "gamma", "delta", "confirmed"] {
                assert!(neither(&rig, minute, hidden), "{edits:?}: {hidden}");
            }
        }

        for (from, to) in edits {
            rig.edit(to, from);
        }
        rig.gh.heal();
        rig.gh.turn_to(REPO);
        rig.gh.world().bodies = bodies;
        rig.run(20, 20);
        let card = own(&rig);
        let next = (last.rev + 1, rig.at(20));
        assert_eq!((card.rev, card.at), next, "{edits:?}");
        assert!(line(&rig, 20, "gamma").contains("20 min"), "its old age");
        assert!(neither(&rig, 20, MOVED) && neither(&rig, 20, TWICE));
        assert!(doctor(&rig, 20).starts_with("own card confirmed"));

        // A second writer is still one.
        let high = (card.rev + 40).to_string();
        let other = rig.gh.own().replace(&card.rev.to_string(), &high);
        rig.gh.put(ALPHA, other.clone());
        rig.run(25, 25);
        assert!(both(&rig, 25, TWICE) && rig.gh.own() == other, "{edits:?}");
    }
}

/// Kills a pin that a change of a neighbour sets off.
#[test]
fn cards_repo_a_changed_neighbour_is_no_changed_identity() {
    let rig = watching();
    rig.run(0, 0);
    let first = own(&rig).rev;
    rig.edit("beta:13", "beta:23");
    rig.run(5, 5);
    assert_eq!(own(&rig).rev, first + 1);
    assert!(neither(&rig, 5, MOVED), "{}", doctor(&rig, 5));
    assert!(line(&rig, 5, "gamma").contains("5 min"), "its old age");
}

/// Kills an alert from a repository that nobody reads, a lost one, and a watch that starts again.
#[test]
fn cards_repo_the_watch_and_an_owed_line_wait_for_the_correction() {
    for owed in [false, true] {
        let rig = watching();
        assert_eq!(rig.run(0, 25), []);
        if owed {
            let mut offers = 0;
            rig.pass(Bridge::Telegram, 30, &mut |_| {
                offers += 1;
                Told::Refused
            });
            assert_eq!(offers, 1, "the control offers the line");
        }
        rig.edit(REPO, "example-owner/typo");
        rig.gh.fail(Some(1), r#"{"status":"404"}"#);
        quiet(&rig, 35);
        rig.edit("example-owner/typo", REPO);
        rig.gh.heal();
        let told = rig.run(40, 60);
        assert!(once(&told, 40, SILENT), "owed {owed}: {told:?}");
    }
}

/// Only a confirmed own card holds the identity. Kills a pin by the first failed turn, by a
/// reserved revision and by the card of a neighbour. A planned change starts without a state.
#[test]
fn cards_repo_a_first_setup_and_a_planned_change_stay_possible() {
    for case in ["typing error", "foreign issue", "no reply", "planned"] {
        let rig = watching();
        match case {
            "typing error" => rig.gh.fail(Some(1), r#"{"status":"404"}"#),
            "foreign issue" => rig.gh.put(ALPHA, "A note of the owner".to_owned()),
            "no reply" => rig.gh.fault(("PATCH", ""), None, "", false),
            _ => {}
        }
        rig.run(0, 5);
        rig.gh.heal();
        rig.gh.turn_to(SECOND);
        rig.edit(REPO, SECOND);
        if case == "planned" {
            let file = rig.paths().ae_home.join("cards/state");
            fs::remove_file(file).expect("the owner moves the state away");
        }
        rig.run(10, 10);
        assert_eq!(own(&rig).at, rig.at(10), "{case}");
        assert!(neither(&rig, 10, MOVED), "{case}");
        let peer = line(&rig, 10, "gamma");
        assert!(peer.contains("no card from gamma yet"), "{case}: {peer}");
    }
}

/// The saved name can be any text. It stops the calls and never reaches a person.
#[test]
fn cards_repo_a_hostile_saved_name_is_never_shown() {
    for name in ["@everyone", "https://example.invalid/stop", "a/b\u{202e}c"] {
        let rig = watching();
        rig.run(0, 0);
        let text = String::from_utf8(state(&rig)).expect("a text");
        let planted = text.replace(REPO, name);
        assert_ne!(planted, text, "the control plants a name");
        let file = rig.paths().ae_home.join("cards/state");
        fs::write(file, &planted).expect("the planted state");
        rig.gh.take("");
        quiet(&rig, 5);
        assert!(rig.gh.take("").is_empty(), "{name:?}: a call");
        assert_eq!(state(&rig), planted.as_bytes(), "{name:?}");
        let stopped = both(&rig, 5, MOVED) || both(&rig, 5, DAMAGED);
        assert!(stopped && neither(&rig, 5, name), "{}", doctor(&rig, 5));
    }
    // A hostile own name belongs to no confirmed card. Any refusal is right, a write is not.
    for name in ["@everyone", "a\u{202e}c"] {
        let rig = watching();
        rig.run(0, 0);
        let text = String::from_utf8(state(&rig)).expect("a text");
        let planted = text.replace("name: alpha:12", &format!("name: {name}:12"));
        assert_ne!(planted, text, "the control plants a name");
        let file = rig.paths().ae_home.join("cards/state");
        fs::write(file, planted).expect("the planted state");
        rig.gh.take("");
        quiet(&rig, 5);
        assert!(rig.gh.take("PATCH").is_empty(), "{name:?}: a write");
        let said = doctor(&rig, 5);
        assert!(
            !said.starts_with("own card") && neither(&rig, 5, name),
            "{said}"
        );
    }
}

/// The sentences name places on this page.
#[test]
fn cards_repo_the_named_sections_exist() {
    let page = include_str!("../../../docs/reference/cards.md");
    let named = |title: &str| {
        let mut lines = page.lines().filter(|line| line.starts_with('#'));
        lines.any(|line| line.trim_start_matches('#').trim() == title)
    };
    for title in [
        "Several machines",
        "Changing the identity",
        "Recover the state",
    ] {
        assert!(named(title), "{title}");
    }
}
