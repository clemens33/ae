//! The Claude transcript parse under a retained-memory allowance: the same
//! answers as the unbounded reference whenever the allowance holds the stream,
//! and a counted, never silent, loss when it does not.
#![allow(
    clippy::expect_used,
    reason = "synthetic streams built and read back in one test"
)]

use super::{
    Index, Key, ModelUsage, NONE, Parser, RETAINED_MAX_BYTES, Retained, SLOT_OVERHEAD, Slot, entry,
    model_cost, parse, reduce, unproven_replays,
};
use crate::json;
use crate::usage::Tokens;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

/// The pre-bound algorithm, kept whole as the oracle: one growing list of
/// entries, one map from the key strings to a position, clones everywhere.
mod reference {
    use super::{Entry, HashMap, HashSet, ModelUsage, entry, json};

    pub(super) fn parse(text: &str) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::new();
        let mut keyed: HashMap<(String, Option<String>), usize> = HashMap::new();
        for line in text.split('\n') {
            let Ok(value) = json::parse(line) else {
                continue;
            };
            let Some(next) = entry(&value) else {
                continue;
            };
            let key = next
                .message_id
                .as_ref()
                .map(|message_id| (message_id.clone(), next.request_id.clone()));
            if let Some(at) = key.as_ref().and_then(|key| keyed.get(key).copied()) {
                if next.tokens.total() > entries[at].tokens.total() {
                    entries[at] = next;
                }
            } else {
                if let Some(key) = key {
                    keyed.insert(key, entries.len());
                }
                entries.push(next);
            }
        }
        entries
    }

    pub(super) fn reduce(parent: &[Entry], sidechains: &[Vec<Entry>]) -> Vec<ModelUsage> {
        let parent_ids = parent
            .iter()
            .filter_map(|entry| entry.message_id.as_deref())
            .collect::<HashSet<_>>();
        let mut combined = parent.to_vec();
        let mut keyed = combined
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                entry
                    .message_id
                    .as_ref()
                    .map(|message_id| ((message_id.clone(), entry.request_id.clone()), index))
            })
            .collect::<HashMap<_, _>>();
        for entry in sidechains.iter().flatten() {
            if entry
                .message_id
                .as_deref()
                .is_some_and(|id| parent_ids.contains(&id))
            {
                continue;
            }
            let key = entry
                .message_id
                .as_ref()
                .map(|message_id| (message_id.clone(), entry.request_id.clone()));
            if let Some(at) = key.as_ref().and_then(|key| keyed.get(key).copied()) {
                if entry.tokens.total() > combined[at].tokens.total() {
                    combined[at] = entry.clone();
                }
            } else {
                if let Some(key) = key {
                    keyed.insert(key, combined.len());
                }
                combined.push(entry.clone());
            }
        }
        let mut models: Vec<ModelUsage> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        for entry in combined {
            if let Some(index) = at.get(&entry.model).copied() {
                models[index].tokens = models[index].tokens.saturating_add(entry.tokens);
            } else {
                at.insert(entry.model.clone(), models.len());
                models.push(ModelUsage {
                    model: entry.model,
                    tokens: entry.tokens,
                });
            }
        }
        models
    }
}

use super::Entry;

/// A small deterministic generator (xorshift): no clock, no randomness.
struct Rng(u64);

impl Rng {
    fn pick(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }
}

fn line(
    message: Option<&str>,
    request: Option<&str>,
    model: &str,
    input: u64,
    output: u64,
) -> String {
    let id = message.map_or_else(String::new, |id| format!(r#""id":"{id}","#));
    let request = request.map_or_else(String::new, |id| format!(r#""requestId":"{id}","#));
    format!(
        r#"{{"type":"assistant",{request}"message":{{{id}"model":"{model}","usage":{{"input_tokens":{input},"output_tokens":{output}}}}}}}"#
    )
}

fn stream(rng: &mut Rng, lines: u64) -> String {
    let mut out = Vec::new();
    for _ in 0..lines {
        let pick = rng.pick(20);
        if pick == 0 {
            out.push("not json".to_owned());
            continue;
        }
        let message = (rng.pick(5) != 0).then(|| format!("m{}", rng.pick(12)));
        let request = (rng.pick(3) != 0).then(|| format!("r{}", rng.pick(3)));
        let model = format!("model-{}", rng.pick(4));
        out.push(line(
            message.as_deref(),
            request.as_deref(),
            &model,
            rng.pick(50),
            rng.pick(50),
        ));
    }
    out.join("\n")
}

#[test]
fn an_unbounded_allowance_answers_exactly_as_the_reference() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for round in 0..400 {
        let count = 3 + rng.pick(30);
        let parent = stream(&mut rng, count);
        let (first, second) = (rng.pick(20), rng.pick(20));
        let sides = [stream(&mut rng, first), stream(&mut rng, second)];
        let parsed = parse(parent.as_bytes());
        let side_parsed = [parse(sides[0].as_bytes()), parse(sides[1].as_bytes())];
        assert_eq!(parsed.dropped(), 0, "round {round}");
        let expected = reference::reduce(
            &reference::parse(&parent),
            &[reference::parse(&sides[0]), reference::parse(&sides[1])],
        );
        assert_eq!(
            reduce(&parsed, &side_parsed),
            expected,
            "round {round}: parent {parent:?}"
        );
    }
}

#[test]
fn chunked_pushes_equal_one_parse() {
    let mut rng = Rng(7);
    let text = stream(&mut rng, 200);
    let mut parser = Parser::default();
    for line in text.split('\n') {
        parser.push(line.as_bytes());
    }
    assert_eq!(parser.finish(), parse(text.as_bytes()));
}

#[test]
fn an_exhausted_allowance_keeps_admitted_keys_exact_and_counts_the_rest() {
    // Room for the model and exactly three keyed records of 2-byte keys.
    let model = "m";
    let slot = SLOT_OVERHEAD + 2 + 2;
    let retained = Retained::new(model_cost(model) + 3 * slot);
    let mut parser = Parser::with_retained(&retained);
    for (id, input) in [("aa", 1), ("bb", 2), ("cc", 3), ("dd", 4), ("ee", 5)] {
        parser.push(line(Some(id), Some("rq"), model, input, 0).as_bytes());
    }
    // A later, greater snapshot of an admitted key still wins; a later
    // snapshot of a dropped key is dropped again.
    parser.push(line(Some("aa"), Some("rq"), model, 10, 0).as_bytes());
    parser.push(line(Some("ee"), Some("rq"), model, 50, 0).as_bytes());
    let parsed = parser.finish();
    assert_eq!(parsed.dropped(), 3, "dd, ee, and ee's second snapshot");
    assert_eq!(retained.left(), 0);
    assert_eq!(
        reduce(&parsed, &[]),
        vec![ModelUsage {
            model: model.to_owned(),
            tokens: Tokens {
                input: 10 + 2 + 3,
                ..Tokens::default()
            },
        }]
    );
}

#[test]
fn parsers_of_one_seat_share_one_allowance() {
    let slot = SLOT_OVERHEAD + 2 + 2;
    let retained = Retained::new(2 * model_cost("m") + 2 * slot);
    let mut parent = Parser::with_retained(&retained);
    parent.push(line(Some("aa"), Some("rq"), "m", 1, 0).as_bytes());
    let parent = parent.finish();
    let mut side = Parser::with_retained(&retained);
    for id in ["bb", "cc", "dd"] {
        side.push(line(Some(id), Some("rq"), "m", 1, 0).as_bytes());
    }
    let side = side.finish();
    assert_eq!(parent.dropped(), 0);
    assert_eq!(side.dropped(), 2, "the sibling spent the allowance first");
}

#[test]
fn distinct_models_are_bounded_by_the_allowance_alone() {
    // Room for five records of five different models, no more.
    let each = SLOT_OVERHEAD + model_cost("model-00");
    let retained = Retained::new(5 * each);
    let mut parser = Parser::with_retained(&retained);
    for n in 0..50 {
        parser.push(line(None, None, &format!("model-{n:02}"), 1, 0).as_bytes());
    }
    let parsed = parser.finish();
    assert_eq!(parsed.dropped(), 45);
    assert_eq!(retained.left(), 0);
    let names: Vec<String> = reduce(&parsed, &[])
        .into_iter()
        .map(|usage| usage.model)
        .collect();
    assert_eq!(
        names,
        ["model-00", "model-01", "model-02", "model-03", "model-04"]
    );
}

#[test]
fn a_losing_snapshot_costs_nothing_and_a_refused_record_leaves_nothing() {
    let slot = SLOT_OVERHEAD + 2 + 2;
    let retained = Retained::new(model_cost("a") + slot);
    let mut parser = Parser::with_retained(&retained);
    parser.push(line(Some("aa"), Some("rq"), "a", 9, 0).as_bytes());
    assert_eq!(retained.left(), 0);
    // Smaller snapshots under new model names lose to the held one and
    // charge no model; the held record stays.
    for n in 0..20 {
        parser.push(line(Some("aa"), Some("rq"), &format!("loser-{n}"), 1, 0).as_bytes());
    }
    // A greater snapshot whose model the allowance cannot hold is refused,
    // counted once, and the held snapshot stays.
    parser.push(line(Some("aa"), Some("rq"), "winner", 50, 0).as_bytes());
    // A new key under a new model is refused whole: no slot, no model.
    parser.push(line(Some("bb"), Some("rq"), "other", 5, 0).as_bytes());
    let parsed = parser.finish();
    assert_eq!(parsed.dropped(), 2);
    assert_eq!(retained.left(), 0);
    let reduced = reduce(&parsed, &[]);
    assert_eq!(reduced.len(), 1);
    assert_eq!(reduced[0].model, "a");
    assert_eq!(reduced[0].tokens.input, 9);
}

#[test]
fn a_refused_new_key_charges_no_model() {
    let need = SLOT_OVERHEAD + 2 + 2 + model_cost("fresh");
    let retained = Retained::new(need - 1);
    let mut parser = Parser::with_retained(&retained);
    parser.push(line(Some("aa"), Some("rq"), "fresh", 3, 0).as_bytes());
    assert_eq!(retained.left(), need - 1, "nothing was taken");
    assert_eq!(parser.finish().dropped(), 1);
}

#[test]
fn a_parent_that_dropped_a_record_cannot_prove_its_replays_so_sidechain_ids_are_left_out() {
    // The parent holds one record; its second is dropped for want of room.
    let tight = Retained::new(model_cost("m") + SLOT_OVERHEAD + 2 + "long-request".len());
    let mut parent = Parser::with_retained(&tight);
    parent.push(line(Some("aa"), Some("long-request"), "m", 7, 0).as_bytes());
    parent.push(line(Some("bb"), Some("long-request"), "m", 11, 0).as_bytes());
    let parent = parent.finish();
    assert_eq!(parent.dropped(), 1);
    // The sidechain replays the dropped record under a shorter request id,
    // adds a record of its own, and has one record with no message id.
    let mut side = Parser::default();
    side.push(line(Some("bb"), Some("rq"), "m", 11, 0).as_bytes());
    side.push(line(Some("cc"), Some("rq"), "m", 13, 0).as_bytes());
    side.push(line(None, None, "m", 17, 0).as_bytes());
    let side = side.finish();
    assert_eq!(unproven_replays(&parent, std::slice::from_ref(&side)), 2);
    let reduced = reduce(&parent, std::slice::from_ref(&side));
    // Only the parent's kept record and the unkeyed sidechain record count.
    assert_eq!(reduced.len(), 1);
    assert_eq!(reduced[0].tokens.input, 7 + 17);
    // The control: a parent that kept everything proves the replay and
    // keeps the sidechain's new record.
    let mut whole = Parser::default();
    whole.push(line(Some("aa"), Some("long-request"), "m", 7, 0).as_bytes());
    whole.push(line(Some("bb"), Some("long-request"), "m", 11, 0).as_bytes());
    let whole = whole.finish();
    assert_eq!(unproven_replays(&whole, std::slice::from_ref(&side)), 0);
    let reduced = reduce(&whole, std::slice::from_ref(&side));
    assert_eq!(reduced[0].tokens.input, 7 + 11 + 13 + 17);
}

#[test]
fn records_without_a_message_id_fold_into_the_first_place_of_their_model() {
    let text = [
        line(None, None, "b", 1, 0),
        line(Some("k"), None, "a", 2, 0),
        line(None, None, "b", 4, 0),
        line(None, None, "c", 8, 0),
    ]
    .join("\n");
    let reduced = reduce(&parse(text.as_bytes()), &[]);
    let names: Vec<&str> = reduced.iter().map(|usage| usage.model.as_str()).collect();
    assert_eq!(names, ["b", "a", "c"]);
    assert_eq!(reduced[0].tokens.input, 5);
}

#[test]
fn the_same_message_id_with_and_without_a_request_id_are_two_keys() {
    let text = [
        line(Some("m"), None, "x", 1, 0),
        line(Some("m"), Some("r"), "x", 2, 0),
    ]
    .join("\n");
    assert_eq!(reduce(&parse(text.as_bytes()), &[])[0].tokens.input, 3);
}

#[test]
fn the_seat_allowance_is_128_mebibytes_and_an_unbounded_one_has_no_limit() {
    // The literal byte count, not an expression of the constant.
    assert_eq!(RETAINED_MAX_BYTES, 134_217_728);
    assert_eq!(Retained::default().left(), 134_217_728);
    assert_eq!(Retained::unbounded().left(), usize::MAX);
}

fn slot_of(message: &str, request: Option<&str>) -> Slot {
    Slot {
        key: Some(Key {
            message: message.into(),
            request: request.map(Into::into),
        }),
        model: 0,
        tokens: Tokens::default(),
    }
}

/// Two keys on one chain, as a hash collision builds it: the lookup walks past
/// the slot of the other key, whichever half of the key differs.
#[test]
fn a_chain_lookup_skips_a_slot_of_another_key() {
    let cases = [
        // Same message, other request.
        (("m", Some("r1")), ("m", Some("r2"))),
        // Other message, same request.
        (("m1", Some("r")), ("m2", Some("r"))),
        // Same message, one key without a request.
        (("m", None), ("m", Some("r"))),
    ];
    for (other, wanted) in cases {
        let slots = [slot_of(other.0, other.1), slot_of(wanted.0, wanted.1)];
        let mut index = Index::new();
        let hash = index.hash(wanted.0, wanted.1);
        index.heads.insert(hash, 0);
        index.next = vec![1, NONE];
        assert_eq!(
            index.find(&slots, wanted.0, wanted.1),
            Some(1),
            "{wanted:?}"
        );
        // A chain holding only the other key does not answer for this one.
        index.next = vec![NONE, NONE];
        assert_eq!(index.find(&slots, wanted.0, wanted.1), None, "{wanted:?}");
    }
}

/// The chains are the buckets of the index's own hasher, one per distinct
/// hash of a key: a hash that sent every key to one chain would give the same
/// answers and make the index quadratic. The expected buckets come from the
/// same hasher, so a legitimate collision is accepted.
#[test]
fn keys_land_on_the_chains_of_their_hashes() {
    let retained = Retained::unbounded();
    let mut parser = Parser::with_retained(&retained);
    let mut expected: HashSet<u64> = HashSet::new();
    for n in 0..1000 {
        let id = format!("id-{n}");
        parser.push(line(Some(&id), Some("rq"), "m", 1, 0).as_bytes());
        expected.insert(parser.index.hasher.hash_one((id.as_str(), Some("rq"))));
    }
    let chains: HashSet<u64> = parser.index.heads.keys().copied().collect();
    assert_eq!(chains, expected);
    assert!(chains.len() > 900, "{} chains for 1000 keys", chains.len());
    assert_eq!(parser.finish().dropped(), 0);
}

/// A kept model name is charged twice its length, for its two stored copies:
/// two otherwise identical streams that differ by eight bytes of model name
/// leave sixteen bytes less of the same allowance.
#[test]
fn a_kept_model_name_is_charged_for_its_two_copies() {
    let left_after = |model: &str| {
        let retained = Retained::new(1 << 20);
        let mut parser = Parser::with_retained(&retained);
        parser.push(line(Some("id"), Some("rq"), model, 1, 0).as_bytes());
        assert_eq!(parser.finish().dropped(), 0);
        retained.left()
    };
    assert_eq!(left_after("a") - left_after("aaaaaaaaa"), 16);
}

/// Two sidechains that carry the same key with the same total size, under an
/// empty parent (a parent record of the key would drop both): the first
/// snapshot stays, the later one does not replace its model or its split.
#[test]
fn a_later_snapshot_of_equal_size_does_not_replace_the_one_held() {
    let parent = parse(b"");
    let first = parse(line(Some("s"), Some("rq"), "model-a", 3, 2).as_bytes());
    let second = parse(line(Some("s"), Some("rq"), "model-b", 2, 3).as_bytes());
    let usage = reduce(&parent, &[first, second]);
    let models: Vec<&str> = usage.iter().map(|row| row.model.as_str()).collect();
    assert_eq!(models, ["model-a"]);
    assert_eq!((usage[0].tokens.input, usage[0].tokens.output), (3, 2));
}
