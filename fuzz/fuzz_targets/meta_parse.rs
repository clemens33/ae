#![no_main]

use libfuzzer_sys::fuzz_target;

// Session meta: hand-editable persisted state, parsed infallibly into a
// document plus a list of anomalies. Every byte reaches the key/value split.
// The stopped-rename intent is the same hostile class (a crashed write or a
// hand edit plants it): the same target drives its typed validator, so the
// transaction's recovery carrier has parser coverage before cutover.
fuzz_target!(|data: &[u8]| {
    let mut claim = b"slim.spawned.1=on+".to_vec();
    claim.extend_from_slice(data);
    if let Ok(Some(seat)) = ae::meta::raw_seat_slim(&claim, "spawned.1") {
        let row = format!("slim.spawned.1={}", seat.word());
        assert_eq!(
            ae::meta::raw_seat_slim(row.as_bytes(), "spawned.1"),
            Ok(Some(seat))
        );
    }
    let text = String::from_utf8_lossy(data);
    let _ = std::hint::black_box(ae::meta::Meta::parse(&text));
    let _ = std::hint::black_box(ae::meta::meta_agent_role(data));
    let _ = std::hint::black_box(ae::meta::reseat_continuation(data));
    // The launch-bound origin row a requested move publishes beside it.
    if let Some(owed) = ae::meta::reseat_continuation(data) {
        let _ = std::hint::black_box(ae::meta::requested_continuation(data, &owed.launch));
    }
    let _ = std::hint::black_box(ae::rename::parse_intent(data));
    // The PREDECESSOR row is a second grammar on top of the meta parse: each
    // element says which tool owns the conversation, and a hand edit or a
    // crashed write reaches that split directly. The tool a writer would tag
    // with comes off the same hostile document, so it is driven from it here.
    let parsed = ae::meta::Meta::parse(&text);
    let _ = std::hint::black_box(ae::meta::check_composed_roster(data, &parsed));
    if let Ok(Some(word)) = ae::meta::raw_composed_seat(data, "spawned.1") {
        for prefix in ["profile", "compose_word"] {
            let key = format!("{prefix}.spawned.1");
            assert_eq!(ae::meta::sole_value(data, &key), Some(word.as_bytes()));
        }
        let mut duplicate = data.to_vec();
        duplicate.extend_from_slice(b"\nclient.spawned.1\n");
        assert!(ae::meta::raw_composed_seat(&duplicate, "spawned.1").is_err());
    }
    // The resume's settled mark decides whether a seat waits out its grace.
    let _ = std::hint::black_box(ae::autoreseat::start_fact(
        parsed.started_epoch(),
        parsed.launch_settled_epoch(),
        1_800_000_000,
    ));
    for slot in ["main", "worker.0", "spawned.1"] {
        // The observed record and the launch baseline are judged per row
        // family from the RAW bytes: presence, duplication, partial families
        // and value grammar, through both readers and the parsed accessors.
        let _ = std::hint::black_box(ae::meta::observed_pair(data, slot));
        let _ = std::hint::black_box(ae::meta::launched(data, slot));
        // The measured release row: absent, one valid, duplicate, bare, damaged.
        let _ = std::hint::black_box(ae::meta::tool_version(data, slot));
        let _ = std::hint::black_box(parsed.tool_version(slot));
        // The release with its start: both rows, partial, duplicate, bad start.
        let _ = std::hint::black_box(ae::meta::version_proof(data, slot));
        let _ = std::hint::black_box(parsed.version_proof(slot));
        // The chat style proof row: absent, whole, duplicate, bare, bad start.
        let _ = std::hint::black_box(ae::meta::chat_style_proof(data, slot));
        // The busy-steer start row: absent, whole, duplicate, bare, bad start.
        let _ = std::hint::black_box(ae::meta::steer_start(data, slot));
        let _ = std::hint::black_box(ae::meta::steer_off(data, slot));
        // The service tier row: absent, fast, standard, duplicate, bare, damaged.
        let _ = std::hint::black_box(ae::meta::raw_seat_tier(data, slot));
        let _ = std::hint::black_box(parsed.tier(slot));
        let _ = std::hint::black_box(ae::meta::tier_claims(data, slot));
        let _ = std::hint::black_box(ae::meta::slim_claims(data, slot));
        let _ = std::hint::black_box(ae::meta::raw_seat_slim(data, slot));
        let _ = std::hint::black_box(parsed.slim(slot));
        let _ = std::hint::black_box(parsed.observed_record(slot));
        let _ = std::hint::black_box(parsed.launch_baseline(slot));
        let _ = std::hint::black_box(parsed.launch_id(slot));
        // The relay's compatibility gate reads this one row per roster slot:
        // repeated, empty, zero, signed, overflowing and unknown-slot rows.
        let _ = std::hint::black_box(parsed.context_stamp(slot));
        // The launch fingerprint row `ae list` judges a seat's instructions by:
        // another launch, repeated, bare and malformed rows, against a fixed
        // launch and the one the document itself records.
        let _ = std::hint::black_box(ae::meta::instructions_held(data, slot, "tok"));
        // The uncertain record of the watchdog's update turns beside it:
        // another launch, repeated, bare, CR-ended and malformed rows.
        pending(data, slot, "tok");
        if let Some(launch) = ae::meta::sole_value(data, &format!("launch_id.{slot}"))
            .and_then(|launch| std::str::from_utf8(launch).ok())
        {
            let _ = std::hint::black_box(ae::meta::instructions_held(data, slot, launch));
            pending(data, slot, launch);
        }
        let _ = std::hint::black_box(parsed.effort(slot));
        let _ = std::hint::black_box(parsed.done_confirmations_pin());
        let raw = parsed.harness_session_prior(slot);
        for element in &raw {
            let _ = std::hint::black_box(ae::meta::prior_parts(element));
        }
        let _ = std::hint::black_box(ae::meta::priors_tagged(&raw, &text));
    }
    // The conversation rows are read RAW too, for the purge's guard against
    // another session naming an id: an orphan slot, a doubled key and an element
    // in any case or tag reach it straight from the hostile document.
    let _ = std::hint::black_box(ae::meta::named_conversations(data));
    // The seat-dir row is judged from RAW bytes before any parse trusts it:
    // presence, duplication, bareness and UTF-8 are byte-level verdicts the
    // resume enlistment refuses on. Same fixed slots as the roster reads.
    for slot in ["main", "worker.0", "spawned.1"] {
        let _ = std::hint::black_box(ae::meta::raw_seat_work_dir(data, slot));
    }
    // A seat's incarnation is judged from these same RAW bytes before and
    // after every sample `ae compact` reads: presence, bareness, duplication
    // and the required/optional split are byte-level verdicts of its own.
    for slot in ["main", "worker.0", "spawned.1"] {
        let _ = std::hint::black_box(ae::seatcompact::incarnation(data, slot));
    }
    // The seat-dir resolvers and the selection/containment policy run over the
    // PARSED document: the string resolve, the typed resolve against a FIXED
    // synthetic session canonical, and containment of any resolved place
    // against FIXED synthetic roots. Pure entrypoints only — no filesystem
    // call here, and never a fuzz-selected host path.
    let roots = [
        std::path::PathBuf::from("/state"),
        std::path::PathBuf::from("/origin/.ae"),
    ];
    for slot in ["main", "worker.0", "spawned.1"] {
        let _ = std::hint::black_box(ae::meta::resolve_seat_dir(&parsed, slot));
        // Explicit rows refuse Missing where the typed resolve inherits.
        let _ = std::hint::black_box(ae::meta::explicit_seat_row(&parsed, slot));
        let typed =
            ae::meta::resolve_seat_target(&parsed, slot, std::path::PathBuf::from("/session"));
        let _ = std::hint::black_box(&typed);
        if let Ok(target) = typed {
            for root in &roots {
                let _ = std::hint::black_box(ae::meta::contained_in(&target.canonical, root));
            }
        }
        let effective = std::hint::black_box(ae::meta::effective_seat_dir(data, slot));
        if let Ok((_, provenance)) = effective {
            let _ = std::hint::black_box(ae::meta::explicit_token_only(provenance));
        }
    }
});

/// The three readers of the watchdog's uncertain update record for `launch`
/// of `slot`, against one fixed render fingerprint.
fn pending(data: &[u8], slot: &str, launch: &str) {
    const WANTED: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let _ = std::hint::black_box(ae::meta::instructions_owed(data, slot, launch, WANTED));
    let _ = std::hint::black_box(ae::meta::instructions_unsettled(data, slot, launch, WANTED));
    let _ = std::hint::black_box(ae::meta::instructions_uncertain(data, slot, launch));
}
