//! The verdict on every tracked `compose-*` seed of the `meta_parse` fuzz target.
//! A clean fuzz run proves no panic and two invariants, never that a damaged seed is refused.

use super::{Meta, check_composed_roster, raw_composed_seat};

const SLOT: &str = "spawned.1";
const CLAUDE: &str = include_str!("../../../fuzz/seeds/meta_parse/compose-claude");
const CODEX: &str = include_str!("../../../fuzz/seeds/meta_parse/compose-codex");
const BARE: &str = include_str!("../../../fuzz/seeds/meta_parse/compose-bare");
const CLAUDE_WORD: &str = "cc-work:claude-fable-5-2:high+mcp=none+skill=none";
const CODEX_WORD: &str = "cx-work:gpt-6.2-sol:xhigh";

/// A damaged seed. `repair` in place of `fault` gives the `sound` seed, so nothing else is wrong.
struct Damaged {
    name: &'static str,
    seed: &'static str,
    fault: &'static str,
    repair: &'static str,
    sound: &'static str,
}

/// The seat reader and the roster check, called as the fuzz target calls them.
fn verdicts(record: &str) -> (Result<Option<String>, String>, Result<(), String>) {
    let bytes = record.as_bytes();
    let seat = raw_composed_seat(bytes, SLOT).map(|word| word.map(str::to_owned));
    (seat, check_composed_roster(bytes, &Meta::parse(record)))
}

#[test]
fn a_sound_seed_gives_its_exact_request() {
    for (record, word) in [(CLAUDE, CLAUDE_WORD), (CODEX, CODEX_WORD)] {
        assert_eq!(
            verdicts(record),
            (Ok(Some(word.to_owned())), Ok(())),
            "{record}"
        );
    }
}

#[test]
fn every_damaged_seed_is_refused_for_its_one_fault() {
    for case in [
        Damaged {
            name: "compose-bare",
            seed: BARE,
            fault: "\nseat.spawned.1\n",
            repair: "\n",
            sound: CLAUDE,
        },
        Damaged {
            name: "compose-client",
            seed: include_str!("../../../fuzz/seeds/meta_parse/compose-client"),
            fault: "client.spawned.1=cx-work\n",
            repair: "client.spawned.1=cc-work\n",
            sound: CLAUDE,
        },
        Damaged {
            name: "compose-downgrade",
            seed: include_str!("../../../fuzz/seeds/meta_parse/compose-downgrade"),
            fault: "=fablex\n",
            repair: "=cc-work:claude-fable-5-2:high+mcp=none+skill=none\n",
            sound: CLAUDE,
        },
        Damaged {
            name: "compose-duplicate",
            seed: include_str!("../../../fuzz/seeds/meta_parse/compose-duplicate"),
            fault: "config_home.spawned.1=/other\n",
            repair: "",
            sound: CODEX,
        },
        Damaged {
            name: "compose-partial",
            seed: include_str!("../../../fuzz/seeds/meta_parse/compose-partial"),
            fault: "/home/u/.codex\n",
            repair: "/home/u/.codex\nconfig_home_base.spawned.1=/home/u\n",
            sound: CODEX,
        },
        Damaged {
            name: "compose-suffix",
            seed: include_str!("../../../fuzz/seeds/meta_parse/compose-suffix"),
            fault: "+tool=none",
            repair: "+skill=none",
            sound: CLAUDE,
        },
    ] {
        let name = case.name;
        assert_eq!(
            case.seed.replace(case.fault, case.repair),
            case.sound,
            "SETUP: {name} has exactly its one fault"
        );
        let read = raw_composed_seat(case.seed.as_bytes(), SLOT);
        assert!(
            read.is_err(),
            "{name} is neither a request nor an ordinary seat: {read:?}"
        );
    }
}

/// The parser drops a seat that is claimed twice. Only the roster check still sees the claim, and
/// a rebuilt roster without the refusal would lose the worker in silence.
#[test]
fn a_worker_that_the_parser_dropped_still_stops_the_rebuild() {
    let parsed = Meta::parse(BARE);
    assert!(
        parsed.roster().is_empty(),
        "SETUP: the parser drops the worker"
    );
    let roster = check_composed_roster(BARE.as_bytes(), &parsed);
    assert!(roster.is_err(), "the damaged claim is lost: {roster:?}");
}

/// An upgrade can bring a catalog without a recorded model or level. The record is still intact,
/// so the missing authority holds this one worker and never the whole session.
#[test]
fn a_model_outside_todays_catalog_stays_readable() {
    let fable = "claude-fable-5-2:high";
    let mut refused = Vec::new();
    for (record, word, was, now, namespace) in [
        (
            CLAUDE,
            CLAUDE_WORD,
            fable,
            "claude-withdrawn-1:high",
            "anthropic",
        ),
        (
            CODEX,
            CODEX_WORD,
            "gpt-6.2-sol:xhigh",
            "gpt-withdrawn-1:xhigh",
            "openai",
        ),
        (
            CLAUDE,
            CLAUDE_WORD,
            fable,
            "claude-opus-4-5:max",
            "anthropic",
        ),
    ] {
        let (model, level) = now.split_once(':').expect("SETUP: a model and a level");
        assert!(
            !crate::catalog::native(namespace)
                .any(|row| row.id == model && row.efforts.contains(&level)),
            "SETUP: the catalog lists {now} now, choose a pair that it does not list"
        );
        let found = verdicts(&record.replace(was, now));
        if found != (Ok(Some(word.replace(was, now))), Ok(())) {
            refused.push(format!("{now}: {found:?}"));
        }
    }
    assert!(
        refused.is_empty(),
        "an intact record reads as damage:\n{}",
        refused.join("\n")
    );
}

/// The record holds the full id that admission resolved. A short form or a model of the other
/// harness was never written, with or without a catalog lookup.
#[test]
fn a_short_or_foreign_model_stays_damage() {
    for other in ["fable-5-2", "gpt-6.2-sol"] {
        let record = CLAUDE.replace("claude-fable-5-2", other);
        let read = raw_composed_seat(record.as_bytes(), SLOT);
        assert!(read.is_err(), "{other} is no full Claude model: {read:?}");
    }
}
