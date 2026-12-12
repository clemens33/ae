//! The launch context a seat reads, frozen as bytes before the leadership block
//! is extracted (apppolish 2a). Oracle: goldens recorded from base 4aad1af0 by
//! `ae _context <dir> s /w <slot>`; the session dir is normalised to `<DIR>`.
//! The pair is the two corners of quota-aware x peer that a swapped argument
//! cannot survive: solo + aware, lead-pair + unaware. The worker card is the
//! third. The remaining corners are pinned by the render owner's own tests.
//! The goldens were regenerated when the reserved-item category was dropped: only
//! rule (8c) and the relay clauses of the chat turns changed, and the retired
//! `[workspace]` reserved rows change no byte of either.

use ae::render::context_document;

const SOLO: &str = "mode=local\nseat.main=lead\n";
const PAIR: &str = "mode=local\nlayout=lead-pair\nschema=2\nseat.main=lead\nseat.worker.0=colead\n";

/// The document for `slot` of a session whose meta is `meta`, with the
/// scratch dir spelled `<DIR>` and `quota = off` when `unaware`.
fn rendered(tag: &str, meta: &str, slot: &str, unaware: bool) -> String {
    let scratch = super::cli::OwnedScratch::root("lctx", tag);
    let dir = scratch.path();
    assert!(std::fs::write(dir.join("meta"), meta).is_ok(), "meta");
    let config = dir.join("off");
    assert!(
        std::fs::write(&config, "[workspace]\nquota = off\n").is_ok(),
        "config"
    );
    let files = if unaware { vec![config] } else { Vec::new() };
    context_document(dir, "s", "/w", slot, &files).replace(&dir.display().to_string(), "<DIR>")
}

#[test]
fn a_solo_main_seat_reads_the_aware_leadership_context_byte_for_byte() {
    assert_eq!(
        rendered("solo", SOLO, "main", false),
        include_str!("../fixtures/launch-context-solo-main-aware.golden")
    );
}

#[test]
fn a_lead_pair_main_seat_reads_the_unaware_peer_context_byte_for_byte() {
    assert_eq!(
        rendered("pair", PAIR, "main", true),
        include_str!("../fixtures/launch-context-pair-main-unaware.golden")
    );
}

#[test]
fn a_spawned_worker_reads_the_worker_card_context_byte_for_byte() {
    let meta = format!("{SOLO}seat.spawned.4=builder\n");
    assert_eq!(
        rendered("worker", &meta, "spawned.4", false),
        include_str!("../fixtures/launch-context-spawned-worker.golden")
    );
}

// #247 policy ruling: expected text is frozen independently of the renderer.
#[test]
fn pacewords_forecast_steers_new_work_without_banning_a_scope() {
    const PACE: &str = r"Read PACE beside EFFECTIVE: `!` or an ETA before RESETS is a forecast, never a stop. It steers NEW work toward lower effort, more EFFECTIVE headroom and sensible concurrency, task quality kept. A short window near its reset returns soon; weekly headroom is the scarce one: at 80% EFFECTIVE weekly step effort down, at 95% park the scope (no NEW work). Only exhausted, blocked, spend-cap or a vendor usage-limit line removes a scope now; parking one never stops the others. Report a forecast with its adjustment and uncertainty. `unknown` or `-` neither blocks nor proves headroom; PACE never replaces EFFECTIVE.";
    const LOW: &str = r"At low or critical WEEKLY headroom, or when a seat's spend (`<DIR>/usage`) is out of proportion to its task class, step DOWN before switching provider: effort xhigh → high for bounded work, a cheaper chore-tier profile for chores; xhigh stays for judgment seats only.";
    let document = rendered("pacewords", SOLO, "main", false);
    assert!(document.contains(PACE), "{document}");
    assert!(document.contains(LOW), "{document}");
    assert!(
        !document.contains("choose another profile now"),
        "{document}"
    );
    assert!(
        !document.contains("At low or critical headroom"),
        "{document}"
    );
    let unaware = rendered("pacewords-off", SOLO, "main", true);
    assert!(
        !unaware.contains(PACE),
        "quota off keeps the guidance absent"
    );
}

/// The retired `[workspace]` rows an old config may still carry.
fn retired_rows(systems: &str, organisation: &str) -> String {
    format!("[workspace]\nreserved_systems = {systems}\nreserved_organisation = {organisation}\n")
}

#[allow(clippy::expect_used, reason = "private context-rendering fixture")]
fn relay_context(tag: &str, global: Option<&str>, local: Option<&str>) -> String {
    let scratch = super::cli::OwnedScratch::root("lctx", tag);
    let dir = scratch.path();
    let mut meta = SOLO.to_owned();
    let mut command = super::cli::ae();
    command.arg("_context").arg(dir).args(["s", "/w", "main"]);
    for (flag, text) in [("--global", global), ("--local", local)] {
        if let Some(text) = text {
            let file = dir.join(&flag[2..]);
            std::fs::write(&file, text).expect("fixture config");
            command.arg(flag).arg(&file);
            if flag == "--global" {
                use std::fmt::Write as _;
                writeln!(meta, "config={}", file.display()).expect("write meta row");
            }
        }
    }
    std::fs::write(dir.join("meta"), meta).expect("session meta");
    let output = command.output().expect("context renderer runs");
    assert!(
        output.status.success(),
        "{tag}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("context is UTF-8")
        .replace(&dir.display().to_string(), "<DIR>")
}

#[test]
fn retired_reserved_rows_change_no_byte_of_the_launch_context() {
    let golden = include_str!("../fixtures/launch-context-solo-main-aware.golden");
    let overlong = "A".repeat(65);
    let configured = retired_rows("Payments, Billing", "Example Corp");
    let alternative = retired_rows("Warehouse", "Another Company");
    let gap = retired_rows("Payments, , Billing", "Example [Corp]");
    let control = retired_rows("Pay\tments", &overlong);
    let mut duplicate = retired_rows("Payments", "Example Corp");
    duplicate.push_str("reserved_systems = Warehouse\n");
    for (tag, global, local) in [
        ("none", None, None),
        ("names", Some(configured.as_str()), None),
        (
            "overlay",
            Some(configured.as_str()),
            Some(alternative.as_str()),
        ),
        ("only-local", None, Some(alternative.as_str())),
        ("empty", Some("[workspace]\nreserved_systems =\n"), None),
        ("gap", Some(gap.as_str()), None),
        ("control", Some(control.as_str()), None),
        ("duplicate", Some(duplicate.as_str()), None),
    ] {
        let context = relay_context(tag, global, local);
        assert!(
            context == golden,
            "{tag}: a retired reserved row changed the launch context"
        );
    }
}
