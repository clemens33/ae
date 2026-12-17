//! TEMPORARY, never merged: runs the catalog projection of `catalog_gen.rs` over one pinned
//! reduced input and prints the generated snapshot, then fails so that the lane keeps the output.
//! The header names the date and SHA-256 of the capture the input was reduced from.

#[path = "catalog_gen.rs"]
mod project;

use ae::json;

/// The reduced input: the capture's listed namespaces and the fields the projection reads.
const INPUT_SHA256: &str = "558ff9c455dc76403f0f8fb96a75a3a87eb3dd70fe7a721480d9d4983d940ff3";
/// The capture as fetched.
const CAPTURE_SHA256: &str = "12f6a93d8822893e2f34e05947b74984b0389be59db1964745774446ea5de697";

#[test]
fn print_the_snapshot_of_the_capture() {
    let bytes: &[u8] = include_bytes!("../fixtures/zz-projection-input.json");
    assert_eq!(ae::install::sha256_hex(bytes), INPUT_SHA256);
    let input = std::str::from_utf8(bytes).expect("utf-8 input");
    let value = json::parse(input).expect("json input");
    let rows = project::project(&value, project::NATIVE, project::ROUTE).expect("projection");
    for listed in project::NATIVE.iter().chain(project::ROUTE) {
        assert!(
            rows.iter().any(|row| row.namespace == *listed),
            "{listed}: no row in the input"
        );
    }
    let header = project::Header {
        url: "https://models.dev/api.json".to_owned(),
        date: "2026-12-17".to_owned(),
        sha256: CAPTURE_SHA256.to_owned(),
        licence_url: "https://raw.githubusercontent.com/anomalyco/models.dev/dev/LICENSE"
            .to_owned(),
        licence: include_str!("../../examples/catalog_gen.models.dev-LICENSE").to_owned(),
    };
    println!(
        "BEGIN-SNAPSHOT\n{}END-SNAPSHOT",
        project::render(&rows, &header)
    );
    panic!("snapshot printed");
}
