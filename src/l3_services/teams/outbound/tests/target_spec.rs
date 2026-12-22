//! The durable state of one outbound target answered directly: the generation
//! is written only into a real directory of the target, never through a link,
//! and the durable count of ambiguous rows is what a new pump starts from.
//!
//! Oracle: the outbound design (the target directory is a real directory, the
//! ambiguous-row counter is durable and an absent counter is zero). All names
//! and identifiers are synthetic.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::teams::Pumps;

use super::super::Target;
use super::super::state::{EnsureError, STATUS_FILE, write_ambiguous};
use super::fixture::{BASE_TIME, FAKE_ACCOUNT, FakeGateway, Scratch, reply_profile};

const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A target whose directory is a link to a real directory that holds nothing.
fn linked_target(scratch: &Scratch) -> (Target, PathBuf) {
    let real = scratch.root.join("real-target");
    fs::create_dir_all(&real).expect("real directory");
    let targets = scratch.state.join("targets");
    fs::create_dir_all(&targets).expect("targets directory");
    symlink(&real, targets.join(DIGEST)).expect("link");
    (Target::new(&scratch.state, DIGEST), real)
}

fn entries(dir: &Path) -> usize {
    fs::read_dir(dir).expect("read directory").count()
}

#[test]
fn a_target_directory_that_is_a_link_is_not_a_target() {
    let scratch = Scratch::new("target-linked");
    let (target, real) = linked_target(&scratch);

    assert!(!target.exists(), "a link to a directory is not a directory");
    assert_eq!(target.set_generation(1), Err(EnsureError::Io));
    assert_eq!(entries(&real), 0, "nothing was written through the link");
}

#[test]
fn a_generation_is_never_made_through_a_linked_target() {
    let scratch = Scratch::new("target-linked-ensure");
    let (target, real) = linked_target(&scratch);

    assert_eq!(target.ensure(false), Err(EnsureError::Io));
    assert_eq!(entries(&real), 0, "nothing was written through the link");
}

#[test]
fn a_new_pump_starts_from_the_durable_count_of_ambiguous_rows() {
    let scratch = Scratch::new("target-ambiguous");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    let settings = scratch.settings_outbound_all(&gw.endpoint);

    let fresh = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    assert_eq!(
        fresh.status().ambiguous_rows,
        0,
        "an absent counter is zero"
    );
    assert!(
        !scratch.state.join(STATUS_FILE).exists(),
        "nothing was made"
    );

    fs::create_dir_all(&scratch.state).expect("state directory");
    write_ambiguous(&scratch.state, 7).expect("write the count");
    let again = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    assert_eq!(
        again.status().ambiguous_rows,
        7,
        "the durable count is read"
    );
}
