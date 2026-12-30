//! The parts of the switches that no command line reaches: a switch against a config that changed
//! after it was read, the gate of a command whose feature is off, and the registry of names.
//!
//! This file compiles only with `ae::features`. The commit that adds that module also adds the
//! `mod features_api_spec;` line to `tests/it/main.rs`. The command line cells are in
//! `features_spec.rs`.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures write and inspect configs in process-owned scratch homes"
)]

use ae::config::read_config_seen;
use ae::features::{Feature, on, require, set};

use super::cli::OwnedScratch;

/// The config that a switch reads first.
const SHOWN: &str = "[features]\nfleet = off\n[workspace]\nmain = lead\n";

/// Another hand edits another row (at the same length), makes the same switch, or removes the
/// file. Each is a change, and what that hand left stays.
#[test]
fn a_switch_refuses_a_config_that_changed_after_it_was_read() {
    let scratch = OwnedScratch::root("switch", "stale");
    let path = scratch.join("config");
    let switched = SHOWN.replacen("fleet = off", "fleet = on", 1);
    let elsewhere = SHOWN.replacen("main = lead", "main = mate", 1);
    for changed in [Some(elsewhere), Some(switched.clone()), None] {
        std::fs::write(&path, SHOWN).expect("the config a switch reads");
        let seen = read_config_seen(&path).expect("a readable config");
        match &changed {
            Some(text) => std::fs::write(&path, text).expect("an edit by another hand"),
            None => std::fs::remove_file(&path).expect("a removal by another hand"),
        }
        let refused = set(&path, &seen, Feature::Fleet, true);
        assert!(refused.is_err(), "over {changed:?}");
        assert_eq!(std::fs::read_to_string(&path).ok(), changed);
    }

    // CONTROL: over the bytes it read, the same switch works.
    std::fs::write(&path, SHOWN).expect("the config a switch reads");
    let seen = read_config_seen(&path).expect("a readable config");
    assert_eq!(set(&path, &seen, Feature::Fleet, true), Ok(()));
    let text = std::fs::read_to_string(&path).expect("the switched config");
    assert_eq!(text, switched);

    // Neither a refusal nor a switch leaves a copy. The lock of the config writers may stay.
    let left: Vec<String> = std::fs::read_dir(&scratch)
        .expect("the folder of the config")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "config" && !name.contains(".lock"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

/// The config is read by each call. Off, the one line holds the exact command that switches on.
#[test]
fn the_gate_opens_on_exact_on_alone_and_else_names_the_command() {
    let scratch = OwnedScratch::root("switch", "gate");
    let path = scratch.join("config");
    for (config, open) in [
        (None, false),
        (Some("[features]\nfleet = on\n"), true),
        (Some("[features]\nfleet = off\n"), false),
        (Some("[features]\ncompose = on\n"), false),
        (Some("[features]\nfleet = ON\n"), false),
    ] {
        if let Some(text) = config {
            std::fs::write(&path, text).expect("a config");
        }
        assert_eq!(on(&path, Feature::Fleet), open, "{config:?}");
        match require(&path, Feature::Fleet) {
            Ok(()) => assert!(open, "the gate is open over {config:?}"),
            Err(line) => {
                assert!(!open, "{config:?}: {line}");
                assert_eq!(line.lines().count(), 1, "{line}");
                assert!(line.contains("ae features fleet on"), "{line}");
            }
        }
    }
    let Err(line) = require(&path, Feature::Compose) else {
        panic!("compose is off");
    };
    assert!(line.contains("ae features compose on"), "{line}");
}

#[test]
fn lean_alone_is_on_by_default_and_the_first_two_name_their_release() {
    for feature in Feature::ALL {
        let (name, summary) = (feature.name(), feature.summary());
        assert_eq!(feature.default_on(), name == "lean", "{name}");
        assert!(!summary.trim().is_empty(), "{name}");
        assert_eq!(summary.lines().count(), 1, "{name}: {summary:?}");
    }
    for (feature, name) in [(Feature::Compose, "compose"), (Feature::Fleet, "fleet")] {
        assert!(Feature::ALL.contains(&feature), "{name}");
        assert_eq!((feature.name(), feature.since()), (name, "2026.12.123"));
    }
}
