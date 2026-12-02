//! The whole-tree census guard: what counts as a census, and that `just guards` runs every one.
//!
//! The derivation (`census.rs`) is exercised on small synthetic trees, red and green, then on
//! the real tree against the justfile: each census test is a member of a guard module or of
//! `GUARD_TESTS`, so a frozen spec or a new product file that breaks a whole-tree scan turns the
//! advisory guard run red before a whole lane does (trains 1128z and 1129b, 2026-12-01).

use super::census::{self, Census};
use super::modtree::Files;
use crate::support::source_view;

/// A synthetic tree: the integration root registers `mods`, and `extra` are the module files.
fn tree(mods: &str, extra: &[(&str, &str)]) -> Files {
    let mut files = Files::from([
        ("src/lib.rs".into(), String::new()),
        ("src/main.rs".into(), "fn main() {}".into()),
        ("tests/it/main.rs".into(), mods.into()),
    ]);
    for (path, text) in extra {
        files.insert((*path).into(), (*text).into());
    }
    files
}

fn names(files: &Files) -> Vec<String> {
    census::census_tests(files)
        .unwrap_or_else(|why| panic!("the synthetic tree resolves: {why:?}"))
        .into_iter()
        .map(|found| found.test)
        .collect()
}

#[test]
fn a_test_that_reads_the_shared_source_view_is_a_census() {
    let files = tree(
        "mod scan;",
        &[(
            "tests/it/scan.rs",
            "use crate::support::source_view;\n\
             #[test] fn reads_every_product_file() { let _ = source_view::product(); }\n\
             #[test] fn reads_every_test_file() { let _ = source_view::tree(); }\n\
             #[test] fn counts() { assert_eq!(1 + 1, 2); }\n",
        )],
    );
    assert_eq!(
        names(&files),
        [
            "scan::reads_every_product_file",
            "scan::reads_every_test_file"
        ]
    );
}

#[test]
fn a_test_reaches_a_census_through_the_helpers_of_its_file() {
    let files = tree(
        "mod scan;",
        &[(
            "tests/it/scan.rs",
            "fn count_sources() -> usize {\n\
                 std::fs::read_dir(std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"src\"))\n\
                     .map_or(0, Iterator::count)\n\
             }\n\
             fn deeper() -> usize { count_sources() }\n\
             #[test] fn two_calls_away() { assert!(deeper() > 0); }\n\
             #[test] fn inner_fn() {\n\
                 fn walk() -> usize { source_view::tree().len() }\n\
                 assert!(walk() > 0);\n\
             }\n\
             #[test] fn unrelated() { assert_eq!(1, 1); }\n",
        )],
    );
    assert_eq!(names(&files), ["scan::inner_fn", "scan::two_calls_away"]);
}

#[test]
fn a_read_of_one_named_file_or_of_a_scratch_directory_is_not_a_census() {
    let files = tree(
        "mod scan;",
        &[(
            "tests/it/scan.rs",
            "#[test] fn one_file() { let _ = std::fs::read_to_string(\"src/lib.rs\"); }\n\
             #[test] fn scratch() {\n\
                 let dir = std::env::temp_dir();\n\
                 let _ = std::fs::read_dir(dir);\n\
             }\n",
        )],
    );
    assert_eq!(names(&files), Vec::<String>::new());
}

#[test]
fn a_directory_below_src_or_tests_is_a_census_and_an_unplaced_path_too() {
    let files = tree(
        "mod scan;",
        &[(
            "tests/it/scan.rs",
            "#[test] fn a_directory() { let _ = std::fs::read_dir(\"src/l3_services\"); }\n\
             #[test] fn the_fixtures() { let _ = std::fs::read_dir(\"tests/fixtures\"); }\n\
             #[test] fn one_fixture() { let _ = std::fs::read_to_string(\"tests/fixtures/x.txt\"); }\n\
             #[test] fn a_named_fixture_directory() {\n\
                 let _ = std::path::Path::new(\"tests/fixtures/sessions\");\n\
             }\n\
             #[test] fn computed() {\n\
                 let root = \"x\";\n\
                 let _ = std::fs::read_dir(format!(\"{root}/src/x\"));\n\
             }\n",
        )],
    );
    assert_eq!(
        names(&files),
        ["scan::a_directory", "scan::computed", "scan::the_fixtures"]
    );
}

#[test]
fn a_directory_of_the_fuzz_seeds_is_a_census_and_one_embedded_seed_is_not() {
    let files = tree(
        "mod scan;",
        &[(
            "tests/it/scan.rs",
            "#[test] fn the_seeds() {\n\
                 let root = std::path::Path::new(\"x\").join(\"fuzz/seeds/board\");\n\
                 let _ = std::fs::read_dir(root);\n\
             }\n\
             #[test] fn a_helper_reads() { seeds(); }\n\
             fn seeds() { let _ = std::fs::read_dir(\"y\"); let _ = \"fuzz/seeds/a\"; }\n\
             #[test] fn one_seed() { let _ = include_str!(\"../../fuzz/seeds/a/b\"); }\n\
             #[test] fn names_the_corpus_without_reading_it() { let _ = \"fuzz/seeds/a\"; }\n\
             #[test] fn a_fuzz_file() { let _ = std::fs::read_dir(\"fuzz/fuzz_targets/x.rs\"); }\n\
             #[test] fn a_message_called_fuzz() { let _ = std::fs::read_dir(\"y\").expect(\"fuzz\"); }\n",
        )],
    );
    assert_eq!(names(&files), ["scan::a_helper_reads", "scan::the_seeds"]);
}

#[test]
fn a_local_variable_called_like_a_view_fn_is_no_read_and_an_alias_call_is() {
    let files = tree(
        "mod scan;",
        &[(
            "tests/it/scan.rs",
            "use crate::support::source_view::{product, tree as every_file};\n\
             #[test] fn local() { let (files, product) = (1, 2); assert!(files < product); }\n\
             #[test] fn call() { let _ = product(); }\n\
             #[test] fn alias() { let _ = every_file(); }\n",
        )],
    );
    assert_eq!(names(&files), ["scan::alias", "scan::call"]);
}

#[test]
fn a_path_call_reaches_the_census_of_the_module_it_names() {
    let files = tree(
        "mod helpers;\nmod user;\nmod other;",
        &[
            (
                "tests/it/helpers.rs",
                "pub(crate) fn scan() { let _ = source_view::tree(); }\n",
            ),
            ("tests/it/other.rs", "pub(crate) fn scan() { let _ = 1; }\n"),
            (
                "tests/it/user.rs",
                "#[test] fn by_path() { crate::helpers::scan(); }\n\
                 #[test] fn by_the_other_module() { crate::other::scan(); }\n",
            ),
        ],
    );
    assert_eq!(names(&files), ["user::by_path"]);
}

#[test]
fn an_inline_module_is_part_of_the_name_and_a_file_with_two_owners_names_both() {
    let files = tree(
        "mod scan;\n#[path = \"scan.rs\"]\nmod copy;",
        &[(
            "tests/it/scan.rs",
            "mod inner { #[test] fn deep() { let _ = source_view::tree(); } }\n",
        )],
    );
    assert_eq!(names(&files), ["copy::inner::deep", "scan::inner::deep"]);
}

fn real_census() -> Vec<Census> {
    let files: Files = source_view::tree().iter().cloned().collect();
    census::census_tests(&files).unwrap_or_else(|why| panic!("the real tree resolves: {why:?}"))
}

#[test]
fn the_derivation_finds_the_censuses_that_reddened_the_trains() {
    let found: Vec<String> = real_census().into_iter().map(|found| found.test).collect();
    for known in [
        // 1129b: a frozen spec that rolled its own scratch root failed this scan.
        "cli::no_test_file_rolls_its_own_scratch_root",
        // 1128z: a product file that read `Meta` directly failed this one.
        "phase2::criterion_14_the_named_read_functions_appear_only_where_they_should",
        // Tracked seed corpora under `fuzz/`, which the selector does not place. One new seed
        // reddens board_stream_spec (it asserts exactly 116); redact_spec replays every seed, so
        // only a seed of a new shape can redden it.
        "board_stream_spec::record_or_verify_seed_goldens",
        "redact_spec::tracked_redactor_seeds_replay_with_valid_spans_and_preserved_outside_text",
    ] {
        assert!(
            found.iter().any(|name| name == known),
            "the derivation no longer finds {known}: {found:#?}"
        );
    }
}

/// The compiler censuses: tests that run clippy over the product and read no source file, so no
/// read marks them. `GUARD_TESTS` names each by hand, and only these may be hand-named.
const COMPILER_CENSUSES: [&str; 1] =
    ["phase3::criterion_3_the_places_this_crate_can_read_the_world_are_the_inventoried_ones"];

/// Every census test of the real tree is in a guard module or in `GUARD_TESTS`, and every entry of
/// `GUARD_TESTS` is a census test outside the guard modules or a named compiler census, sorted:
/// nothing stale, nothing extra, so `just guards` stays as short as the censuses make it.
#[test]
fn every_census_test_runs_in_just_guards() {
    let justfile = super::read(&super::root().join("justfile"));
    let modules = super::justfile_words(&justfile, "GUARD_MODULES");
    let listed = super::justfile_words(&justfile, "GUARD_TESTS");
    let in_module = |test: &str| {
        modules
            .iter()
            .any(|module| test.starts_with(&format!("{module}::")))
    };
    let found = real_census();
    // The inventory, shown by `--success-output immediate`: every census test and its read.
    for entry in &found {
        println!("census {} {}:{}", entry.test, entry.file, entry.line);
    }

    let outside: Vec<String> = found
        .iter()
        .filter(|entry| !in_module(entry.test.as_str()) && !listed.contains(&entry.test))
        .map(|entry| format!("{} (scans at {}:{})", entry.test, entry.file, entry.line))
        .collect();
    assert!(
        outside.is_empty(),
        "these tests read a whole tree of source files and run in no `just guards` term, so a \
         change that breaks them is first seen in a whole lane. Add each name to GUARD_TESTS in \
         the justfile, in sorted order, or move the test into a guard module \
         ({modules:?}):\n{}",
        outside.join("\n")
    );

    let stale: Vec<&String> = listed
        .iter()
        .filter(|name| {
            in_module(name.as_str())
                || !(COMPILER_CENSUSES.contains(&name.as_str())
                    || found.iter().any(|entry| &entry.test == *name))
        })
        .collect();
    assert!(
        stale.is_empty(),
        "GUARD_TESTS names tests that are no census, or that a guard module already runs: \
         drop {stale:?}, or name a compiler census in COMPILER_CENSUSES"
    );
    let unlisted: Vec<&str> = COMPILER_CENSUSES
        .into_iter()
        .filter(|name| !listed.iter().any(|entry| entry == name))
        .collect();
    assert!(
        unlisted.is_empty(),
        "COMPILER_CENSUSES names tests that GUARD_TESTS does not list, so `just guards` never \
         runs them: add {unlisted:?} to GUARD_TESTS"
    );
    let mut sorted = listed.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(
        listed, sorted,
        "GUARD_TESTS is sorted, one space apart, no repeats"
    );
}
