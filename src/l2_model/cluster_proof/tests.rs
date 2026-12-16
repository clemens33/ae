//! The command edges and the log and placement grammars, each against
//! spellings taken from the pinned tools; the verdict itself is pinned by
//! `tests/it/gate/cluster_proof_spec.rs`.

use super::*;
use std::path::PathBuf;

/// A private scratch directory, removed when the guard drops.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("ae-cluster-proof-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).expect("scratch file");
        path.to_str().expect("UTF-8 scratch path").to_owned()
    }

    fn path(&self, name: &str) -> String {
        self.0
            .join(name)
            .to_str()
            .expect("UTF-8 scratch path")
            .to_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TREE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PLACEMENT: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

/// A complete, valid command line over five scratch inputs.
fn line(scratch: &Scratch) -> Vec<String> {
    let mut args = vec!["verify".to_owned()];
    for (key, value) in [
        ("head", HEAD.to_owned()),
        ("tree", TREE.to_owned()),
        ("job", "ae-0123456789abcdef-1".to_owned()),
        ("uid", "01234567-89ab-4cde-8123-456789abcdef".to_owned()),
        ("ns", "proof".to_owned()),
        ("placement", PLACEMENT.to_owned()),
        ("now", "1797337860".to_owned()),
        ("job1", scratch.file("job1", b"{\"job\":1}")),
        ("pods", scratch.file("pods", b"{\"pods\":1}")),
        ("log", scratch.file("log", b"log\n")),
        ("pod2", scratch.file("pod2", b"{\"pod\":2}")),
        ("job2", scratch.file("job2", b"{\"job\":2}")),
        ("receipt", scratch.path("receipt")),
    ] {
        args.push(format!("{key}={value}"));
    }
    args
}

/// The verdict of an accepting verifier, after it checked what the command read.
fn accept(inputs: &Inputs<'_>) -> Accepted {
    assert_eq!(
        (inputs.head, inputs.tree, inputs.now),
        (HEAD, TREE, 1_797_337_860)
    );
    assert_eq!(
        [
            inputs.job1,
            inputs.pods,
            inputs.log,
            inputs.pod2,
            inputs.job2
        ],
        [
            &b"{\"job\":1}"[..],
            b"{\"pods\":1}",
            b"log\n",
            b"{\"pod\":2}",
            b"{\"job\":2}"
        ]
    );
    Accepted {
        receipt: b"version=1\n".to_vec(),
        facts: "verdict=pass\n".to_owned(),
    }
}

fn receipt_bytes(path: &str) -> SourceRead {
    store::read_capped(Path::new(path), 1024).expect("small receipt")
}

#[test]
fn an_accepted_verdict_publishes_the_receipt_and_prints_the_facts() {
    let scratch = Scratch::new("accept");
    let args = line(&scratch);
    let outcome = command_with(&args, |inputs| Ok(accept(inputs)));
    assert_eq!(
        outcome,
        Outcome {
            code: 0,
            stdout: "verdict=pass\n".to_owned(),
            stderr: String::new(),
        }
    );
    assert_eq!(
        receipt_bytes(&scratch.path("receipt")),
        SourceRead::Ready(b"version=1\n".to_vec())
    );
    // The same receipt path a second time is a usage error: it never overwrites.
    let again = command_with(&args, |inputs| Ok(accept(inputs)));
    assert_eq!(again.code, 2, "{again:?}");
    assert!(again.stderr.contains("already exists"), "{again:?}");
}

#[test]
fn a_refused_verdict_prints_one_line_and_writes_no_receipt() {
    let scratch = Scratch::new("refuse");
    let outcome = command_with(&line(&scratch), |_| fail("nextest", "a FAIL record"));
    assert_eq!(
        outcome,
        Outcome {
            code: 1,
            stdout: String::new(),
            stderr: "cluster-proof: refused: nextest: a FAIL record\n".to_owned(),
        }
    );
    assert_eq!(receipt_bytes(&scratch.path("receipt")), SourceRead::Absent);
}

#[test]
fn the_production_verdict_refuses_without_recorded_pins() {
    let scratch = Scratch::new("production");
    let outcome = command(&line(&scratch));
    assert_eq!(outcome.code, 1, "{outcome:?}");
    assert!(
        outcome.stderr.starts_with("cluster-proof: refused: "),
        "{outcome:?}"
    );
    assert_eq!(receipt_bytes(&scratch.path("receipt")), SourceRead::Absent);
}

#[test]
fn usage_errors_exit_two_before_any_read() {
    let scratch = Scratch::new("usage");
    let good = line(&scratch);
    let with = |key: &str, value: &str| -> Vec<String> {
        good.iter()
            .map(|arg| {
                if arg.starts_with(&format!("{key}=")) {
                    format!("{key}={value}")
                } else {
                    arg.clone()
                }
            })
            .collect()
    };
    let mut cases = vec![
        ("no verb", Vec::new()),
        ("keys without a verb", good[1..].to_vec()),
        ("head", with("head", &HEAD.to_uppercase())),
        ("tree", with("tree", &TREE[1..])),
        ("placement", with("placement", &PLACEMENT[2..])),
        ("now", with("now", "-1")),
        ("now leading zero", with("now", "01")),
        ("empty value", with("job", "")),
    ];
    let mut twice = good.clone();
    twice.push(format!("head={HEAD}"));
    cases.push(("twice", twice));
    let mut unknown = good.clone();
    unknown.push("other=1".to_owned());
    cases.push(("unknown key", unknown));
    let mut bare = good.clone();
    bare.push("bare".to_owned());
    cases.push(("not key=value", bare));
    let mut missing = good.clone();
    missing.pop();
    cases.push(("missing receipt", missing));
    let mut verb = good.clone();
    verb[0] = "check".to_owned();
    cases.push(("unknown verb", verb));
    for (case, args) in cases {
        let outcome = command_with(&args, |_| panic!("{case}: decided"));
        assert_eq!(outcome.code, 2, "{case}: {outcome:?}");
        assert!(
            outcome.stderr.ends_with(&format!("{USAGE}\n")),
            "{case}: {outcome:?}"
        );
        assert!(outcome.stdout.is_empty(), "{case}");
    }
}

#[test]
fn an_input_that_is_missing_linked_or_oversized_refuses_before_the_verdict() {
    let scratch = Scratch::new("inputs");
    let good = line(&scratch);
    let replace = |key: &str, value: &str| -> Vec<String> {
        good.iter()
            .map(|arg| {
                if arg.starts_with(&format!("{key}=")) {
                    format!("{key}={value}")
                } else {
                    arg.clone()
                }
            })
            .collect()
    };
    let link = scratch.path("linked");
    std::os::unix::fs::symlink(scratch.path("job1"), &link).expect("fixture link");
    let big = scratch.path("big");
    std::fs::File::create(&big)
        .and_then(|file| file.set_len(u64::try_from(JSON_CAP).unwrap_or(u64::MAX) + 1))
        .expect("sparse oversized reply");
    let at_cap = scratch.path("at-cap");
    std::fs::File::create(&at_cap)
        .and_then(|file| file.set_len(u64::try_from(JSON_CAP).unwrap_or(u64::MAX)))
        .expect("sparse reply at the cap");
    for (case, key, path) in [
        ("missing", "pods", scratch.path("absent")),
        ("symlink", "job1", link),
        ("directory", "pod2", scratch.path("")),
        ("over the cap", "job2", big),
    ] {
        let outcome = command_with(&replace(key, &path), |_| panic!("{case}: decided"));
        assert_eq!(outcome.code, 1, "{case}: {outcome:?}");
        assert!(
            outcome
                .stderr
                .starts_with(&format!("cluster-proof: refused: input: {key}: ")),
            "{case}: {outcome:?}"
        );
        assert_eq!(receipt_bytes(&scratch.path("receipt")), SourceRead::Absent);
    }
    let outcome = command_with(&replace("job2", &at_cap), |inputs| {
        assert_eq!(inputs.job2.len(), JSON_CAP);
        fail("json", "zeros")
    });
    assert_eq!(outcome.code, 1, "a reply at the cap reaches the verdict");
}

#[test]
fn canonical_placement_is_what_jq_sorted_compact_prints() {
    let value = json::parse(r#"{"b":[2,{"d":"x\"y\\z","c":true}],"a":null,"é":"ü"}"#)
        .expect("fixture JSON");
    let mut out = String::new();
    canonical_into(&value, &mut out).expect("canonical");
    assert_eq!(
        out,
        r#"{"a":null,"b":[2,{"c":true,"d":"x\"y\\z"}],"é":"ü"}"#
    );
    for refused in [r#"{"a":1.5}"#, r#"{"a":"tab\there"}"#, r#"{"a\u0001":1}"#] {
        let value = json::parse(refused).expect("fixture JSON");
        assert!(
            canonical_into(&value, &mut String::new()).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn the_summary_reader_takes_the_pinned_green_spellings_only() {
    for (line, want) in [
        (
            "[   0.013s] 2 tests run: 2 passed, 0 failed, 1 skipped",
            Some((2, 2)),
        ),
        (
            "[1980.629s] 14921 tests run: 14921 passed (8 slow), 21 skipped",
            Some((14921, 14921)),
        ),
        ("[   0.010s] 1 test run: 1 passed", Some((1, 1))),
        (
            "[   0.010s] 2 tests run: 2 passed (1 flaky), 0 failed, 0 skipped",
            Some((2, 2)),
        ),
        (
            "[1980.629s] 14921 tests run: 14911 passed (8 slow), 10 failed, 21 skipped",
            None,
        ),
        ("[   0.010s] 1 tests run: 1 passed", None),
        ("[   0.010s] 2 tests run: 2 passed, 1 skipped, extra", None),
        ("[   0.010s] 2 tests run: 2 passed (UPPER), 1 skipped", None),
        ("[0.010] 2 tests run: 2 passed", None),
    ] {
        assert_eq!(summary(line), want, "{line}");
    }
}

#[test]
fn reporter_records_are_classified_by_their_pinned_status_words() {
    let pass = |line: &str| match record(line) {
        Ok(Some(Record::Pass {
            at,
            total,
            identity,
        })) => Some((at, total, identity.to_owned())),
        _ => None,
    };
    assert_eq!(
        pass("        PASS [   0.006s] ( 3984/14921) ae tests::one"),
        Some((3984, 14921, "ae tests::one".to_owned()))
    );
    assert_eq!(
        pass("  TRY 2 PASS [   0.006s] (2/2) ae::it tests::two"),
        Some((2, 2, "ae::it tests::two".to_owned()))
    );
    assert!(matches!(
        record("        SLOW [>120.000s] (───) ae::it slow::one"),
        Ok(Some(Record::Slow))
    ));
    assert!(matches!(
        record("  TRY 1 FAIL [   0.001s] (───) ae tests::flaky"),
        Ok(Some(Record::Retried("ae tests::flaky")))
    ));
    for ignored in [
        "    Starting 2 tests across 1 binary (1 test skipped)",
        " Nextest run ID 0 with nextest profile: default",
        "     DIAG cleanup start status=0",
        " INFO taplo:format_files: found",
        "   Doc-tests ae",
        "",
    ] {
        assert!(matches!(record(ignored), Ok(None)), "{ignored}");
    }
    for refused in [
        "        FAIL [   0.031s] (1/2) ae tests::one",
        "     TIMEOUT [  90.005s] (2/7) ae::it slow::one",
        "     SIGSEGV [   0.100s] (1/1) ae tests::one",
        "   LEAK-FAIL [   0.100s] (1/1) ae tests::one",
        "  Cancelling due to test failure",
        "  TRY 3 FAIL [   0.001s] (1/1) ae tests::one",
        "  TRY x PASS [   0.001s] (1/1) ae tests::one",
        "        PASS [   0.006s] (───) ae tests::one",
        "        PASS [0.006] (1/1) ae tests::one",
        "        PASS",
        "        SLOW [> 60.000s] (1/2) ae tests::one",
        "     Summary [   0.013s] 2 tests run: 1 passed, 1 failed",
    ] {
        assert!(record(refused).is_err(), "{refused}");
    }
}

#[test]
fn inventory_lines_are_identities_counts_or_cargo_progress() {
    assert!(cargo_progress("   Compiling ae v2026.12.64 (/work/source)"));
    assert!(cargo_progress(
        "    Finished `test` profile [unoptimized + debuginfo] target(s) in 1m 02s"
    ));
    assert!(!cargo_progress("Compiling ae"));
    assert!(!cargo_progress("   Compilingae"));
    assert!(!cargo_progress("   warning: unused"));
    assert!(nextest_identity("ae::it gate::cluster_proof_spec::one"));
    assert!(!nextest_identity("ae::it gate one"));
    assert!(!nextest_identity(" ae tests::one"));
    assert!(!nextest_identity("ae"));
    assert_eq!(list_total("2 tests, 0 benchmarks"), Some(2));
    assert_eq!(list_total("1 test, 0 benchmarks"), Some(1));
    assert_eq!(list_total("0 tests, 0 benchmarks"), Some(0));
    assert_eq!(list_total("1 tests, 0 benchmarks"), None);
    assert_eq!(list_total("2 tests, 1 benchmarks"), None);
    assert_eq!(count("0"), Some(0));
    assert_eq!(count("01"), None);
    assert_eq!(count("+1"), None);
    assert_eq!(count(""), None);
}

#[test]
fn doctest_results_must_be_whole_unfiltered_passes() {
    assert_eq!(
        doctest_result(
            "ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s"
        ),
        Some((1, 1))
    );
    for refused in [
        "FAILED. 0 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s",
        "ok. 1 passed; 0 failed; 1 ignored; 0 measured; 1 filtered out; finished in 0.01s",
        "ok. 1 passed; 0 failed; 1 ignored; 1 measured; 0 filtered out; finished in 0.01s",
        "ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01",
    ] {
        assert_eq!(doctest_result(refused), None, "{refused}");
    }
}
