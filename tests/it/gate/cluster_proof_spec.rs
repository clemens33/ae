//! Independent verifier acceptance. The production verifier decides every arm.
#![allow(
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::unwrap_used,
    reason = "the fixture tables and their readers fail loudly on broken test data"
)]
use ae::json::{Value, parse};

#[path = "cluster_proof_spec_inputs.rs"]
pub(crate) mod fixture;
use fixture::{Fixture, HEAD, JOB_UID, POD, POD_UID, TREE, ValuePath, update};

const LOG: &str = include_str!("cluster_proof_fixtures/cluster_proof_run.txt");
const PASS_A: &str = "        PASS [   0.006s] (1/2) ae tests::same_name\n";
const PASS_B: &str = "        PASS [   0.007s] (2/2) ae::it tests::same_name\n";
const DOC_OK: &str = "test src/l0_base/json.rs - l0_base::json::Value::obj (line 47) ... ok\n";
const DOC_IGNORED: &str = "test src/l2_model/meta/parse.rs - l2_model::meta::parse::is_prior_tool (line 1468) ... ignored\n";

fn accepted(fixture: &Fixture) {
    let (receipt, facts) = fixture.verify().unwrap_or_else(|reason| panic!("{reason}"));
    assert_eq!(receipt, fixture.receipt.as_bytes());
    assert_eq!(
        facts,
        format!(
            "verdict=pass\npod={POD}\npod_uid={POD_UID}\nimage_id={}\nnode_name={}\n\
             started_at=2026-12-15T12:01:00Z\nfinished_at=2026-12-15T12:30:00Z\n\
             completion_time=2026-12-15T12:30:10Z\nnextest=2\ndoctest_ok=1\ndoctest_ignored=1\n",
            fixture::IMAGE_ID,
            fixture.node_name()
        )
    );
}

fn refused(fixture: &Fixture, check: &str, case: &str) {
    match fixture.verify() {
        Ok((_, facts)) => panic!("{case} accepted: {facts}"),
        Err(reason) => {
            if !check.is_empty() {
                assert!(
                    reason
                        .split_once(':')
                        .is_some_and(|(token, _)| token == check),
                    "{case}: expected {check}, got {reason}"
                );
            }
        }
    }
}

#[test]
fn accepts_full_receipt_on_each_scheduler_assigned_node() {
    let first = Fixture::new(LOG);
    accepted(&first);
    let mut second = first.clone();
    second.pods(&["spec", "nodeName"], Some(Value::str("runner-fixture-b")));
    assert_eq!(first.placement, second.placement);
    accepted(&second);
}

#[test]
fn accepts_reporter_order_and_final_passing_retry() {
    accepted(&Fixture::new(LOG));
    let report = concat!(
        "        SLOW [> 60.000s] (───) ae tests::same_name\n",
        "        PASS [   0.007s] (1/2) ae::it tests::same_name\n",
        "  TRY 1 FAIL [   0.001s] (───) ae tests::same_name\n",
        "  TRY 2 PASS [   0.006s] (2/2) ae tests::same_name\n",
    );
    let log = LOG
        .replacen(&format!("{PASS_A}{PASS_B}"), report, 1)
        .replacen("2 passed, 0 failed", "2 passed (1 flaky), 0 failed", 1);
    accepted(&Fixture::new(&log));
}

#[test]
fn nextest_requires_completed_identities_in_the_exec_leg() {
    accepted(&Fixture::new(LOG));
    let missing = LOG.replacen(PASS_A, "", 1);
    let wrong_leg = missing.replacen(
        "ae-proof-leg nextest-all end\n",
        &format!("{PASS_A}ae-proof-leg nextest-all end\n"),
        1,
    );
    assert!(
        !wrong_leg
            .split("ae-proof-leg exec begin")
            .nth(1)
            .unwrap()
            .contains(PASS_A)
    );
    let extra = LOG
        .replacen("(1/2)", "(1/3)", 1)
        .replacen(
            PASS_B,
            &format!(
                "{}{}",
                PASS_B.replace("(2/2)", "(2/3)"),
                PASS_B
                    .replace("(2/2)", "(3/3)")
                    .replace("same_name", "unlisted")
            ),
            1,
        )
        .replacen("2 tests run: 2 passed", "3 tests run: 3 passed", 1);
    let cases = [
        ("missing", missing.replacen("(2/2)", "(1/1)", 1).replacen("2 tests run: 2 passed", "1 test run: 1 passed", 1)),
        ("extra", extra),
        ("duplicate identity", LOG.replacen(PASS_B, &PASS_B.replace("ae::it", "ae"), 1)),
        ("equal-count substitution", LOG.replacen(PASS_B, &PASS_B.replace("same_name", "wrong_name"), 1)),
        ("wrong leg", wrong_leg),
        ("gap", LOG.replacen("(2/2)", "(3/2)", 1)),
        ("repeated count", LOG.replacen("(2/2)", "(1/2)", 1)),
        ("different total", LOG.replacen("(2/2)", "(2/3)", 1)),
        ("ignored ran", LOG.replacen(PASS_B, &PASS_B.replace("same_name", "ignored"), 1)),
        ("failed status", LOG.replacen(PASS_B, &PASS_B.replace("PASS", "FAIL"), 1)),
        ("malformed status", LOG.replacen(PASS_B, "PASS\n", 1)),
        ("second summary", LOG.replacen("   Doc-tests ae\n", "     Summary [   0.013s] 2 tests run: 2 passed, 0 failed, 1 skipped\n   Doc-tests ae\n", 1)),
    ];
    for (case, log) in cases {
        assert_ne!(log, LOG, "{case} control applied");
        let probe = Fixture::new(&log);
        refused(
            &probe,
            if case == "wrong leg" { "" } else { "nextest" },
            case,
        );
    }
}

#[test]
fn verifies_leg_framing_and_accepts_empty_ignored_sets() {
    accepted(&Fixture::new(LOG));
    let end = "ae-proof-leg exec end\n";
    for (case, log) in [
        ("missing end", LOG.replacen(end, "", 1)),
        ("doubled end", LOG.replacen(end, &format!("{end}{end}"), 1)),
        (
            "out of order",
            LOG.replacen("nextest-all begin", "exec begin", 1),
        ),
        (
            "empty required leg",
            LOG.replace(
                "ae tests::same_name\nae::it tests::same_name\nae::it tests::ignored\n",
                "",
            ),
        ),
    ] {
        assert_ne!(LOG, log, "{case} control applied");
        refused(&Fixture::new(&log), "", case);
    }
    let no_skips = LOG
        .replace("ae::it tests::ignored\n", "")
        .replace("1 skipped", "0 skipped")
        .replace(
            "src/l2_model/meta/parse.rs - l2_model::meta::parse::is_prior_tool (line 1468): test\n",
            "",
        )
        .replace(DOC_IGNORED, "")
        .replacen("2 tests, 0 benchmarks", "1 test, 0 benchmarks", 1)
        .replace(
            "1 test, 0 benchmarks\nae-proof-leg doctest-ignored end",
            "0 tests, 0 benchmarks\nae-proof-leg doctest-ignored end",
        )
        .replace("running 2 tests", "running 1 test")
        .replace("1 ignored", "0 ignored");
    let (receipt, facts) = Fixture::new(&no_skips)
        .verify()
        .expect("empty ignored legs");
    assert!(!receipt.is_empty());
    assert!(facts.lines().any(|line| line == "doctest_ignored=0"));
}

#[test]
fn doctest_verdict_depends_on_identity_sets_and_unfiltered_summary() {
    accepted(&Fixture::new(LOG));
    for (case, log) in [
        ("missing ok", LOG.replacen(DOC_OK, "", 1)),
        (
            "extra ok",
            LOG.replacen(
                DOC_OK,
                &format!("{DOC_OK}{}", DOC_OK.replace("line 47", "line 49")),
                1,
            ),
        ),
        (
            "equal-count",
            LOG.replacen(DOC_OK, &DOC_OK.replace("line 47", "line 49"), 1),
        ),
        (
            "ignored reported as ok",
            LOG.replacen(DOC_IGNORED, &DOC_IGNORED.replace("ignored", "ok"), 1),
        ),
        (
            "ok reported as ignored",
            LOG.replacen(DOC_OK, &DOC_OK.replace("ok", "ignored"), 1),
        ),
        (
            "filtered out despite passing sets",
            LOG.replacen("0 filtered out", "1 filtered out", 1),
        ),
        (
            "failed with an otherwise admissible receipt",
            LOG.replacen(DOC_OK, &DOC_OK.replace("ok", "FAILED"), 1),
        ),
    ] {
        assert_ne!(LOG, log, "{case} control applied");
        // The changed log has a valid digest and retains the green receipt.
        refused(&Fixture::new(&log), "doctest", case);
    }

    let red_log = LOG
        .replacen(DOC_OK, &DOC_OK.replace("ok", "FAILED"), 1)
        .replacen(
            "test result: ok. 1 passed; 0 failed",
            "test result: FAILED. 0 passed; 1 failed",
            1,
        );
    let mut red = Fixture::new(&red_log);
    red.no_receipt(101);
    red.jobs(
        &["status", "conditions", "0", "type"],
        Some(Value::str("Failed")),
    );
    red.jobs(
        &["status", "conditions", "1", "type"],
        Some(Value::str("FailureTarget")),
    );
    red.pods(&["status", "phase"], Some(Value::str("Failed")));
    red.pods(&fixture::terminated("exitCode"), Some(Value::Num(101)));
    refused(&red, "", "red doctests, exit 101 and no receipt");
}

#[test]
fn refuses_job_identity_controller_and_terminal_state_changes() {
    let base = Fixture::new(LOG);
    accepted(&base);
    let cases = [
        (
            "name",
            &["metadata", "name"][..],
            Some(Value::str("ae-1123456789abcdef-1")),
        ),
        ("UID", &["metadata", "uid"], Some(Value::str(POD_UID))),
        (
            "namespace",
            &["metadata", "namespace"],
            Some(Value::str("wrong")),
        ),
        (
            "label tree",
            &["metadata", "labels", "ae.dev/tree"],
            Some(Value::str(HEAD)),
        ),
        (
            "annotated HEAD",
            &["metadata", "annotations", "ae.dev/head"],
            Some(Value::str(TREE)),
        ),
        ("completions", &["spec", "completions"], Some(Value::Num(2))),
        ("parallelism", &["spec", "parallelism"], Some(Value::Num(2))),
        (
            "completionMode",
            &["spec", "completionMode"],
            Some(Value::str("Indexed")),
        ),
        (
            "backoffLimit",
            &["spec", "backoffLimit"],
            Some(Value::Num(1)),
        ),
        ("suspend", &["spec", "suspend"], Some(Value::Bool(true))),
        (
            "manualSelector",
            &["spec", "manualSelector"],
            Some(Value::Bool(true)),
        ),
        (
            "managedBy",
            &["spec", "managedBy"],
            Some(Value::str("example.invalid/controller")),
        ),
        (
            "selector",
            &[
                "spec",
                "selector",
                "matchLabels",
                "batch.kubernetes.io/controller-uid",
            ],
            Some(Value::str(POD_UID)),
        ),
        ("Complete absent", &["status", "conditions", "1"], None),
        (
            "Failed=True",
            &["status", "conditions", "0", "type"],
            Some(Value::str("Failed")),
        ),
        ("succeeded", &["status", "succeeded"], Some(Value::Num(2))),
        ("failed", &["status", "failed"], Some(Value::Num(1))),
        ("active", &["status", "active"], Some(Value::Num(1))),
        (
            "uncounted",
            &["status", "uncountedTerminatedPods", "succeeded"],
            Some(Value::Arr(vec![Value::str(POD_UID)])),
        ),
    ];
    for (case, path, value) in cases {
        for first in [false, true] {
            let mut probe = base.clone();
            let job = if first {
                &mut probe.job1
            } else {
                &mut probe.job2
            };
            update(job, path, value.clone());
            refused(&probe, "", case);
        }
    }
    let mut absent = base;
    absent.job1 = Value::Null;
    refused(&absent, "", "missing Job");
}

#[test]
fn refuses_pod_identity_owner_and_status_changes() {
    let base = Fixture::new(LOG);
    accepted(&base);
    for count in [0, 2] {
        let mut probe = base.clone();
        let other_pods = if count == 0 {
            Vec::new()
        } else {
            let mut other = probe.pod2.clone();
            update(
                &mut other,
                &["metadata", "name"],
                Some(Value::str(format!("{}-fghij", fixture::JOB))),
            );
            update(
                &mut other,
                &["metadata", "uid"],
                Some(Value::str("12345678-9abc-4def-8123-456789abcdef")),
            );
            vec![probe.pod2.clone(), other]
        };
        update(&mut probe.list, &["items"], Some(Value::Arr(other_pods)));
        refused(&probe, "", &format!("{count} owned Pods"));
    }
    for (case, path, value) in [
        (
            "owner apiVersion",
            &["metadata", "ownerReferences", "0", "apiVersion"][..],
            Some(Value::str("v1")),
        ),
        (
            "owner kind",
            &["metadata", "ownerReferences", "0", "kind"],
            Some(Value::str("Pod")),
        ),
        (
            "owner name",
            &["metadata", "ownerReferences", "0", "name"],
            Some(Value::str(POD)),
        ),
        (
            "owner UID",
            &["metadata", "ownerReferences", "0", "uid"],
            Some(Value::str(POD_UID)),
        ),
        (
            "owner controller",
            &["metadata", "ownerReferences", "0", "controller"],
            Some(Value::Bool(false)),
        ),
        (
            "owner deletion",
            &["metadata", "ownerReferences", "0", "blockOwnerDeletion"],
            Some(Value::Bool(false)),
        ),
        (
            "label controller UID",
            &["metadata", "labels", "batch.kubernetes.io/controller-uid"],
            Some(Value::str(POD_UID)),
        ),
        ("phase", &["status", "phase"], Some(Value::str("Running"))),
        (
            "container name",
            &["status", "containerStatuses", "0", "name"],
            Some(Value::str("else")),
        ),
        (
            "restartCount",
            &["status", "containerStatuses", "0", "restartCount"],
            Some(Value::Num(1)),
        ),
        (
            "exit code",
            &fixture::terminated("exitCode"),
            Some(Value::Num(100)),
        ),
        (
            "reason",
            &fixture::terminated("reason"),
            Some(Value::str("Error")),
        ),
    ] {
        let mut probe = base.clone();
        probe.pods(path, value);
        refused(&probe, "", case);
    }
    for (field, changed) in [
        ("name", "replacement-pod"),
        ("namespace", "elsewhere"),
        ("uid", JOB_UID),
    ] {
        let mut probe = base.clone();
        update(
            &mut probe.pod2,
            &["metadata", field],
            Some(Value::str(changed)),
        );
        refused(&probe, "", field);
    }
    let mut second = base;
    let status = second
        .pod2
        .at(&["status", "containerStatuses", "0"])
        .clone();
    second.pods(&["status", "containerStatuses", "1"], Some(status));
    refused(&second, "", "two container statuses");
}

#[test]
fn refuses_workload_drift_even_when_job_and_pod_agree() {
    let base = Fixture::new(LOG);
    accepted(&base);
    let mut rogue_volume = base.pod2.at(&["spec", "volumes", "0"]).clone();
    update(&mut rogue_volume, &["emptyDir"], None);
    update(
        &mut rogue_volume,
        &["hostPath"],
        Some(parse(r#"{"path":"/tmp"}"#).unwrap()),
    );

    for (case, path, value) in [
        (
            "workingDir",
            &["containers", "0", "workingDir"][..],
            Some(Value::str("/work")),
        ),
        ("hostPath", &["volumes", "0"], Some(rogue_volume)),
        (
            "subPath",
            &["containers", "0", "volumeMounts", "0", "subPath"],
            Some(Value::str("shadow")),
        ),
        (
            "root",
            &["securityContext", "runAsUser"],
            Some(Value::Num(0)),
        ),
        (
            "privilege",
            &["containers", "0", "securityContext", "privileged"],
            Some(Value::Bool(true)),
        ),
        (
            "termination path",
            &["containers", "0", "terminationMessagePath"],
            Some(Value::str("/tmp/other")),
        ),
        (
            "fallback termination",
            &["containers", "0", "terminationMessagePolicy"],
            Some(Value::str("FallbackToLogsOnError")),
        ),
        (
            "init",
            &["initContainers"],
            Some(parse(r#"[{"name":"init","image":"fixture"}]"#).unwrap()),
        ),
        (
            "ephemeral",
            &["ephemeralContainers"],
            Some(parse(r#"[{"name":"debug","image":"fixture"}]"#).unwrap()),
        ),
        ("hostname", &["hostname"], Some(Value::str("different"))),
        (
            "envFrom",
            &["containers", "0", "envFrom"],
            Some(parse(r#"[{"configMapRef":{"name":"external"}}]"#).unwrap()),
        ),
        ("missing env", &["containers", "0", "env", "6"], None),
        (
            "wrapper",
            &["containers", "0", "args", "0"],
            Some(Value::str("fixture wrapper")),
        ),
        (
            "build",
            &["containers", "0", "args", "2"],
            Some(Value::str("fixture build")),
        ),
        (
            "recipe",
            &["containers", "0", "args", "5"],
            Some(Value::str("test-affected")),
        ),
        (
            "extra argument",
            &["containers", "0", "args", "6"],
            Some(Value::str("print=yes")),
        ),
        (
            "image reference",
            &["containers", "0", "image"],
            Some(Value::str(fixture::IMAGE_ID)),
        ),
        (
            "unknown Pod spec field",
            &["unknownField"],
            Some(Value::Bool(true)),
        ),
        (
            "unknown container field",
            &["containers", "0", "unknownField"],
            Some(Value::Bool(true)),
        ),
        (
            "unknown mount field",
            &["containers", "0", "volumeMounts", "0", "unknownField"],
            Some(Value::Bool(true)),
        ),
        (
            "unknown volume field",
            &["volumes", "0", "unknownField"],
            Some(Value::Bool(true)),
        ),
        (
            "unknown security field",
            &["securityContext", "unknownField"],
            Some(Value::Bool(true)),
        ),
    ] {
        let mut probe = base.clone();
        probe.workload(path, value);
        refused(&probe, "", case);
    }

    for name in [
        "NEXTEST_PROFILE",
        "AE_CLUSTER_BASE_COMPARE",
        "AE_RED6_APP_SHA256",
        "NEXTEST_RETRIES",
        "NEXTEST_STATUS_LEVEL",
    ] {
        let mut probe = base.clone();
        probe.workload(
            &["containers", "0", "env", "7"],
            Some(Value::obj([
                ("name", Value::str(name)),
                ("value", Value::str("wrong")),
            ])),
        );
        refused(&probe, "", name);
    }
}

#[test]
fn refuses_bad_pod_only_fields_image_identity_and_placement() {
    let base = Fixture::new(LOG);
    accepted(&base);
    let mut bad_pin = base.clone();
    bad_pin.placement = "0".repeat(64);
    refused(&bad_pin, "", "wrong placement digest");

    let extra_toleration =
        parse(r#"{"key":"example.invalid/extra","operator":"Exists","effect":"NoSchedule"}"#)
            .unwrap();
    let affinity = parse(r#"{"nodeAffinity":{"preferredDuringSchedulingIgnoredDuringExecution":[{"weight":1,"preference":{"matchExpressions":[{"key":"example.invalid/class","operator":"In","values":["large"]}]}}]}}"#).unwrap();
    let mut both = base.clone();
    both.workload(&["affinity"], Some(affinity.clone()));
    both.placement = "26bb0e8a71e3a356b276d02121ec5aebf75e7612a2bd0588a41c5f8cc87b4159".into();
    accepted(&both);
    let mut unequal = affinity.clone();
    update(
        &mut unequal,
        &[
            "nodeAffinity",
            "preferredDuringSchedulingIgnoredDuringExecution",
            "0",
            "weight",
        ],
        Some(Value::Num(2)),
    );
    both.pods(&["spec", "affinity"], Some(unequal));
    refused(
        &both,
        "",
        "admitted affinity differs with the same template pin",
    );
    both.pods(&["spec", "affinity"], None);
    refused(&both, "", "template affinity missing on the Pod");
    for (case, path, value) in [
        (
            "extra Pod toleration",
            &["spec", "tolerations", "5"][..],
            Some(extra_toleration),
        ),
        (
            "Pod affinity without template",
            &["spec", "affinity"],
            Some(affinity),
        ),
        ("missing node", &["spec", "nodeName"], None),
        ("empty node", &["spec", "nodeName"], Some(Value::str(""))),
        (
            "unknown admitted key",
            &["spec", "newAdmissionKey"],
            Some(Value::Bool(true)),
        ),
        (
            "different imageID spelling",
            &["status", "containerStatuses", "0", "imageID"],
            Some(Value::str(
                fixture::IMAGE_ID.trim_start_matches("docker.io/"),
            )),
        ),
        (
            "different status image",
            &["status", "containerStatuses", "0", "image"],
            Some(Value::str(fixture::IMAGE_ID)),
        ),
    ] {
        let mut probe = base.clone();
        probe.pods(path, value);
        refused(&probe, "", case);
    }
    let mut template_only = base;
    template_only.jobs(
        &["spec", "template", "spec", "enableServiceLinks"],
        Some(Value::Bool(true)),
    );
    refused(&template_only, "", "admission-only key on the template");
}

#[test]
fn refuses_stale_future_or_out_of_order_times() {
    let base = Fixture::new(LOG);
    accepted(&base);
    for (field, stamp) in [
        ("startedAt", "2026-12-15T11:54:59Z"),
        ("finishedAt", "2026-12-15T11:55:59Z"),
        ("finishedAt", "2026-12-14T12:30:59Z"),
        ("finishedAt", "2026-12-15T12:36:01Z"),
    ] {
        let mut probe = base.clone();
        probe.pods(&fixture::terminated(field), Some(Value::str(stamp)));
        refused(&probe, "", stamp);
    }
    for stamp in [
        "2026-12-14T12:30:59Z",
        "2026-12-15T12:36:01Z",
        "2026-12-15T12:24:59Z",
    ] {
        let mut probe = base.clone();
        probe.jobs(&["status", "completionTime"], Some(Value::str(stamp)));
        refused(&probe, "", stamp);
    }
    for stamp in [
        "2026-12-14T12:30:59Z",
        "2026-12-15T12:36:01Z",
        "2026-12-15T11:55:59Z",
    ] {
        let mut probe = base.clone();
        probe.set_receipt_time(stamp);
        refused(&probe, "", stamp);
    }
}

#[test]
fn refuses_bad_message_digest_log_and_bounded_json() {
    let base = Fixture::new(LOG);
    accepted(&base);
    let message = base.message();
    for (case, bad) in [
        ("wrong version", message.replacen(" v1", " v2", 1)),
        (
            "truncated",
            format!(
                "{}{}",
                &message[..message.len() - 3],
                "x".repeat(4096 - message.len() + 3)
            ),
        ),
        ("nonascii", message.replacen(" v1", " v１", 1)),
        ("CR", message.replacen('\n', "\r\n", 1)),
        (
            "receipt digest",
            message.replacen(
                &format!(
                    "receipt_sha256={}",
                    fixture::digest(base.receipt.as_bytes())
                ),
                &format!("receipt_sha256={}", "0".repeat(64)),
                1,
            ),
        ),
    ] {
        let mut probe = base.clone();
        probe.set_message(&bad);
        refused(&probe, "", case);
    }
    let mut absent = base.clone();
    absent.no_receipt(0);
    refused(&absent, "", "exit zero but no receipt");

    let mut changed_log = base.clone();
    changed_log.log.pop();
    refused(&changed_log, "", "log digest");
    let mut over_log = base.clone();
    over_log.log.resize(33_554_433, b'x');
    over_log.bind_receipt();
    refused(&over_log, "", "log cap including a matching digest");

    let job = base.job1.render();
    let duplicate = job.replacen(
        r#""completions":1"#,
        r#""completions":1,"completions":2"#,
        1,
    );
    assert_ne!(duplicate, job);
    let over_json = format!("{job}{}", " ".repeat(262_145 - job.len()));
    let over_depth = format!("{}0{}", "[".repeat(67), "]".repeat(67));
    for malformed in [duplicate, over_json, over_depth] {
        let issue = base
            .verify_first_job(malformed.as_bytes())
            .expect_err("invalid JSON must refuse");
        assert!(!issue.is_empty());
    }
}
