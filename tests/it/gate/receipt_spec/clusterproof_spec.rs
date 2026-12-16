//! Release-proof acceptance at the real recipe entry point. The kube recorder
//! serves explicit bytes. The cargo recorder forwards the verifier input to
//! the production verifier, with test pins supplied by the separate oracle.
#![allow(
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::unwrap_used,
    reason = "test setup and fixture input errors must fail loudly"
)]
use super::super::cluster_proof::Inputs;
use super::super::cluster_proof_spec::fixture::{
    Fixture, JOB, JOB_UID, NS, PLACEMENT, POD, digest, verify_wire,
};
use super::*;
use std::collections::BTreeMap;

const LOG: &str = include_str!("../cluster_proof_fixtures/cluster_proof_run.txt");
const CONFIG: [&str; 7] = [
    "proof-context",
    "https://proof.example.invalid:6443",
    "Zml4dHVyZS1jYQ==",
    "",
    "",
    "",
    "",
];
const PIN_KEYS: [&str; 7] = [
    "AE_RELEASE_KUBE",
    "AE_RELEASE_KUBECONFIG",
    "AE_RELEASE_KUBE_CONTEXT",
    "AE_RELEASE_KUBE_SERVER",
    "AE_RELEASE_KUBE_CA_SHA256",
    "AE_RELEASE_KUBE_NS",
    "AE_RELEASE_KUBE_PLACEMENT_SHA256",
];

const KUBE: &str = r#"#!/bin/sh
set -eu
d="$AE_CP_DIR"
printf 'CALL' >>"$d/kube-trace"
printf '\t%s' "$@" >>"$d/kube-trace"
printf '\n' >>"$d/kube-trace"
for name in KUBECONFIG HTTPS_PROXY HTTP_PROXY NO_PROXY https_proxy http_proxy no_proxy; do
    if printenv "$name" >/dev/null; then echo "leaked $name" >>"$d/kube-env"; exit 91; fi
done
bad() { echo "unexpected kube arguments: $*" >&2; exit 92; }
[ "$1" = --kubeconfig ] && [ "$2" = "$AE_CP_CONFIG" ] || bad "$@"
[ "$3" = --context ] && [ "$4" = proof-context ] || bad "$@"
[ "$5" = --request-timeout=20s ] && [ "$6" = -n ] && [ "$7" = proof-fixture ] || bad "$@"
shift 7
if [ "$1:$2" = config:view ]; then
    case "$*" in *users*|*token*|*client-key*) bad "$@" ;; esac
    cat "$d/authority"
    exit 0
fi
if [ "$AE_CP_KUBE_ERROR" != 0 ]; then
    cat "$d/job1"
    exit "$AE_CP_KUBE_ERROR"
fi
case "$1:$2" in
    get:job| get:jobs)
        [ "$3" = ae-0123456789abcdef-1 ] || bad "$@"
        if [ -e "$d/first-job-read" ]; then
            cat "$d/job2"
            if [ "$AE_CP_KUBE_CHANGE" = config ]; then printf '\nchanged\n' >>"$AE_CP_CONFIG"; fi
        else
            : >"$d/first-job-read"
            cat "$d/job1"
        fi
        ;;
    get:pods)
        case "$*" in *batch.kubernetes.io/controller-uid=01234567-89ab-4cde-8123-456789abcdef*) ;; *) bad "$@" ;; esac
        cat "$d/pods"
        ;;
    get:pod)
        [ "$3" = ae-0123456789abcdef-1-abcde ] || bad "$@"
        cat "$d/pod2"
        ;;
    logs:ae-0123456789abcdef-1-abcde)
        case " $* " in *" -c just "*) ;; *) bad "$@" ;; esac
        case "$*" in *--limit-bytes*) ;; *) bad "$@" ;; esac
        cat "$d/log"
        ;;
    *) bad "$@" ;;
esac
"#;

const CARGO: &str = r#"#!/bin/sh
set -eu
d="$AE_CP_DIR"
if [ "$1:${2:-}" = nextest:--version ]; then
    printf 'cargo-nextest 0.9.151\n'
    exit 0
fi
if [ "$1:${2:-}" = nextest:list ]; then
    echo nextest-list >>"$AE_SPEC_REC"
fi
if [ "$1:${2:-}" = nextest:run ]; then
    printf '%s\n' "$@" >>"$d/nextest-args"
    if [ "$AE_CP_MOVE" = mac ]; then "$AE_CP_REAL_GIT" commit --allow-empty -qm moved-during-mac; fi
fi
case "$1:${2:-}" in
    nextest:list|nextest:run)
        if [ -x "$d/repeating-nextest" ]; then exec "$d/repeating-nextest" "$@"; fi
        ;;
esac
if [ "$1" = run ]; then
    case " $* " in
        *' --example cluster_proof '*) ;;
        *) echo "unexpected cargo run: $*" >&2; exit 93 ;;
    esac
    printf '%s\n' "$@" >"$d/cargo-args"
    printf '%s\n' "${CARGO_BUILD_JOBS:-}" >"$d/cargo-jobs"
    while [ "$#" -gt 0 ] && [ "$1" != -- ]; do shift; done
    shift
    printf '%s\n' "$@" >"$d/verifier-args"
    AE_CP_BRIDGE=1 "$AE_CP_TEST_BINARY" --exact "$AE_CP_TEST_NAME" --nocapture >"$d/bridge-harness" 2>&1 ||
        { cat "$d/bridge-harness" >&2; exit 93; }
    if [ "$AE_CP_MOVE" = verifier ]; then "$AE_CP_REAL_GIT" commit --allow-empty -qm moved-during-verifier; fi
    if [ -f "$d/bridge-ok" ]; then cat "$d/bridge-ok"; exit 0; fi
    cat "$d/bridge-err" >&2
    exit 1
fi
exec "$d/cargo-original" "$@"
"#;

struct RecipeFixture {
    old: ReceiptFixture,
    output: PathBuf,
    dir: PathBuf,
    env: Vec<(String, String)>,
    proof: Fixture,
    head: String,
    tree: String,
}

impl RecipeFixture {
    fn new(tag: &str, on: bool) -> Self {
        let old = ReceiptFixture::new(tag, false);
        let dir = old.base.join("cluster-proof");
        std::fs::create_dir(&dir).expect("private fixture directory");
        let text = read(&old.tree.join("justfile"));
        if on && text.contains("CLUSTER_PROOF := \"off\"") {
            spec_put(
                &old.tree.join("justfile"),
                &text.replacen("CLUSTER_PROOF := \"off\"", "CLUSTER_PROOF := \"on\"", 1),
            );
        }
        spec_put(
            &old.tree.join("tests/it/main.rs"),
            "mod boundary; mod gate;\n",
        );
        spec_put(
            &old.tree.join("tests/it/boundary.rs"),
            "#[test] fn mac() { let _ = cfg!(target_os = \"macos\"); }\n",
        );
        spec_put(&old.tree.join("tests/it/gate.rs"), "");
        spec_put(
            &old.tree.join(".config/nextest.toml"),
            "[profile.default]\ntest-threads = 4\n[profile.default.junit]\npath = \"junit.xml\"\n",
        );
        spec_put(
            &old.tree.join(".config/macos-subset"),
            "unit\nmodule boundary\n",
        );
        for args in [&["add", "-A"][..], &["commit", "-qm", "cluster fixture"]] {
            let (code, out, err) = old.git(args);
            assert_eq!(code, 0, "{out}{err}");
        }
        let (head, tree) = old.tree_head();
        let cargo = old.bin().join("cargo");
        std::fs::rename(&cargo, dir.join("cargo-original")).expect("stock cargo fake");
        spec_install(&cargo, CARGO);
        spec_install(
            &old.bin().join("ssh"),
            r#"#!/bin/sh
printf '%s\n' "$@" >>"$AE_CP_DIR/ssh-trace"
if [ -f "$AE_CP_DIR/hp-reply" ]; then cat "$AE_CP_DIR/hp-reply"; exit 0; fi
exit 255
"#,
        );
        spec_install(
            &old.bin().join("pmset"),
            "#!/bin/sh\nprintf '%s\\n' ' -InternalBattery-0 (id=12345678)'\n",
        );
        spec_install(&old.bin().join("jobs-budget"), "#!/bin/sh\necho 3\n");
        spec_install(
            &old.bin().join("nice"),
            r#"#!/bin/sh
printf '%s\n' "$*" >>"$AE_CP_DIR/nice-trace"
exec /usr/bin/nice "$@"
"#,
        );
        spec_install(
            &old.bin().join("uname"),
            r#"#!/bin/sh
case "$1" in -s) echo Darwin ;; -m) echo arm64 ;; *) command -p uname "$@" ;; esac
"#,
        );
        let kube = dir.join("kube");
        spec_install(&kube, KUBE);
        let config_path = dir.join("kubeconfig");
        spec_put(&config_path, "# local fixture configuration\n");
        let real_git = std::fs::read_link(old.bin().join("git")).expect("real git link");
        let output = dir.join("published");
        let binary = std::env::current_exe().expect("current test executable");
        let module = module_path!()
            .split_once("::")
            .expect("test module prefix")
            .1;
        let mut env = [
            ("AE_CP_DIR", dir.as_path()),
            ("AE_CP_CONFIG", config_path.as_path()),
            ("AE_CP_REAL_GIT", real_git.as_path()),
            ("AE_CP_TEST_BINARY", binary.as_path()),
            ("AE_RELEASE_KUBE", kube.as_path()),
            ("AE_RELEASE_KUBECONFIG", config_path.as_path()),
        ]
        .map(|(key, path)| {
            (
                key.to_owned(),
                path.to_str().expect("fixture path").to_owned(),
            )
        })
        .to_vec();
        let ca = digest(CONFIG[2].as_bytes());
        let bridge = format!("{module}::disk_verifier_adapter");
        env.extend(
            [
                ("AE_CP_TEST_NAME", bridge.as_str()),
                ("AE_CP_KUBE_ERROR", "0"),
                ("AE_CP_KUBE_CHANGE", ""),
                ("AE_CP_MOVE", ""),
                ("AE_RELEASE_KUBE_CONTEXT", CONFIG[0]),
                ("AE_RELEASE_KUBE_SERVER", CONFIG[1]),
                ("AE_RELEASE_KUBE_CA_SHA256", &ca),
                ("AE_RELEASE_KUBE_NS", NS),
                ("AE_RELEASE_KUBE_PLACEMENT_SHA256", PLACEMENT),
                ("AE_RELEASE_HP", "fixture@hp.invalid"),
                ("AE_RELEASE_HP_ROOT", "/tmp/fixture-ae"),
            ]
            .map(|(key, val)| (key.to_owned(), val.to_owned())),
        );

        let refs: Vec<_> = env
            .iter()
            .map(|(key, val)| (key.as_str(), val.as_str()))
            .collect();
        green_gate(&old, &refs);
        let receipt = replace_receipt_field(
            &old.receipt(&tree).expect("real receipt writer"),
            "host",
            POD,
        );
        // Keep the receipt valid while its reported inventory size differs from the fixture.
        let mut proof = Fixture::new(LOG);
        proof.retarget(&head, &tree, receipt);
        let result = Self {
            old,
            output,
            dir,
            env,
            proof,
            head,
            tree,
        };
        result.authority(&CONFIG);
        result.serve(&result.proof);
        result.reset();
        result
    }

    fn trace(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    fn reset(&self) {
        for name in [
            "kube-trace",
            "kube-env",
            "ssh-trace",
            "first-job-read",
            "verifier-args",
            "bridge-ok",
            "bridge-err",
            "nextest-args",
            "cargo-args",
            "cargo-jobs",
            "nice-trace",
        ] {
            let _ = std::fs::remove_file(self.dir.join(name));
        }
        self.old.clear_record();
    }

    fn authority(&self, values: &[&str; 7]) {
        spec_put(&self.dir.join("authority"), &(values.join("\n") + "\n"));
    }

    fn serve(&self, proof: &Fixture) {
        for (name, value) in [
            ("job1", &proof.job1),
            ("job2", &proof.job2),
            ("pod2", &proof.pod2),
            ("pods", &proof.list),
        ] {
            spec_put(&self.dir.join(name), &value.render());
        }
        std::fs::write(self.dir.join("log"), &proof.log).unwrap();
    }

    fn run(&self, recipe: &str, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
        let env: Vec<_> = self
            .env
            .iter()
            .map(|(key, val)| (key.as_str(), val.as_str()))
            .chain(extra.iter().copied())
            .collect();
        self.old.just_in(&self.old.tree, recipe, args, &env)
    }

    fn selection(which: &str) -> String {
        format!("{which}={JOB}:{JOB_UID}")
    }

    fn check(&self, extra: &[(&str, &str)]) -> (i32, String, String) {
        self.run("release-proof", &[&Self::selection("cluster-check")], extra)
    }

    fn record_arg(&self) -> String {
        format!("record={}", self.output.display())
    }

    fn gate_receipts(&self) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(self.old.receipts_dir())
            .expect("receipts baseline")
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().into_string().unwrap(),
                    std::fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }
}

fn replace_receipt_field(receipt: &str, key: &str, data: &str) -> String {
    let prefix = format!("{key}=");
    assert_eq!(
        receipt
            .lines()
            .filter(|line| line.starts_with(&prefix))
            .count(),
        1
    );
    let mut answer = String::new();
    for line in receipt.lines() {
        if line.starts_with(&prefix) {
            answer.push_str(&prefix);
            answer.push_str(data);
        } else {
            answer.push_str(line);
        }
        answer.push('\n');
    }
    answer
}

#[test]
fn disk_verifier_adapter() {
    if std::env::var("AE_CP_BRIDGE").as_deref() != Ok("1") {
        return;
    }
    let dir = PathBuf::from(std::env::var_os("AE_CP_DIR").expect("bridge directory"));
    let stream = read(&dir.join("verifier-args"));
    let mut lines = stream.lines();
    assert_eq!(lines.next(), Some("verify"));
    let args: BTreeMap<_, _> = lines
        .map(|line| line.split_once('=').expect("key=value"))
        .collect();
    assert_eq!(args.len(), 13, "{stream}");
    let file = |name| std::fs::read(args[name]).unwrap_or_else(|err| panic!("{name}: {err}"));
    let job1 = file("job1");
    let pod_list = file("pods");
    let log = file("log");
    let pod_doc = file("pod2");
    let job2 = file("job2");
    let now = args["now"].parse().expect("epoch seconds");
    let inputs = Inputs {
        head: args["head"],
        tree: args["tree"],
        job: args["job"],
        uid: args["uid"],
        namespace: args["ns"],
        placement: args["placement"],
        now,
        job1: &job1,
        pods: &pod_list,
        log: &log,
        pod2: &pod_doc,
        job2: &job2,
    };
    match verify_wire(&inputs) {
        Ok((receipt, facts)) => {
            std::fs::write(args["receipt"], receipt).expect("recipe receipt path");
            spec_put(&dir.join("bridge-ok"), &facts);
        }
        Err(reason) => spec_put(
            &dir.join("bridge-err"),
            &format!("cluster-proof: refused: {reason}\n"),
        ),
    }
}

fn success((code, out, err): (i32, String, String)) -> String {
    assert_eq!(code, 0, "{out}{err}");
    out
}

fn failure((code, out, err): (i32, String, String)) -> String {
    assert_ne!(code, 0, "{out}{err}");
    format!("{out}{err}")
}

#[test]
fn off_refuses_proof_and_evidence_leaves_no_record_or_audit_file() {
    let spec = RecipeFixture::new("cluster-off", false);
    let cluster = RecipeFixture::selection("cluster");
    let before = spec.gate_receipts();
    for args in [&[cluster.as_str()][..], &[&cluster, &spec.record_arg()]] {
        failure(spec.run("release-proof", args, &[]));
        assert!(spec.trace("kube-trace").is_empty());
    }
    assert!(spec.trace("ssh-trace").is_empty());
    let out = success(spec.check(&[]));
    assert!(out.lines().any(|line| line
        == format!(
            "release-proof: evidence only, not a release proof: cluster job {JOB} for tree {}",
            spec.tree
        )));
    assert_eq!(spec.gate_receipts(), before);
    assert!(!spec.output.exists());
    assert!(!spec.old.recorded().iter().any(|entry| entry == "nextest"));
    assert!(
        spec.trace("verifier-args")
            .contains(&format!("head={}\n", spec.head))
    );
    spec.reset();
    failure(spec.run(
        "release-proof",
        &[
            &RecipeFixture::selection("cluster-check"),
            &spec.record_arg(),
        ],
        &[],
    ));
    assert!(spec.trace("kube-trace").is_empty());
    assert!(!spec.output.exists());
    assert_eq!(spec.gate_receipts(), before);
}

#[test]
fn explicit_proof_works_with_hp_offline_and_runs_or_reuses_the_mac_subset() {
    let spec = RecipeFixture::new("cluster-explicit", true);
    failure(spec.run("release-proof", &[], &[]));
    assert!(!spec.trace("ssh-trace").is_empty());
    assert!(spec.trace("kube-trace").is_empty());
    spec.reset();
    let cluster = RecipeFixture::selection("cluster");
    let expectation = format!("expect={}:{}", spec.head, spec.tree);
    let args = [&cluster[..], &expectation, &spec.record_arg()];
    success(spec.run(
        "release-proof",
        &args,
        &[("AE_RELEASE_HP", ""), ("AE_RELEASE_HP_ROOT", "")],
    ));
    assert_eq!(
        read(&spec.output),
        format!(
            "Release proof: cluster whole receipt of {}, job {JOB}\n",
            spec.tree
        )
    );
    assert!(
        spec.old
            .receipts_dir()
            .join(format!("cluster-{}", spec.tree))
            .is_file()
    );
    assert!(spec.trace("ssh-trace").is_empty());
    assert!(spec.trace("nextest-args").lines().any(|line| line == "-E"));

    spec.reset();
    assert!(
        spec.old
            .receipts_dir()
            .join(format!("macos-{}", spec.tree))
            .is_file()
    );
    success(spec.run("release-proof", &args, &[]));
    assert!(
        spec.trace("nextest-args").is_empty(),
        "reused Darwin receipt"
    );
}

#[test]
fn conflicts_and_invalid_selection_refuse_before_remote_calls() {
    let spec = RecipeFixture::new("cluster-selection", true);
    let cluster = RecipeFixture::selection("cluster");
    let check = RecipeFixture::selection("cluster-check");
    for which in [&cluster, &check] {
        failure(spec.run("release-proof", &[which, "hp=run"], &[]));
        failure(spec.run("release-proof", &[which], &[("AE_RELEASE_HP", "local")]));
    }
    failure(spec.run("release-proof", &[&cluster, &check], &[]));
    let wrong = format!("expect={}:{}", spec.tree, spec.head);
    failure(spec.run("release-proof", &[&cluster, &wrong], &[]));
    for malformed in [
        "cluster=ae-0123456789ABCDEF-1:01234567-89ab-4cde-8123-456789abcdef",
        "cluster=ae-0123456789abcdef-4:01234567-89ab-4cde-8123-456789abcdef",
        "cluster=ae-0123456789abcdef-1:invalid",
    ] {
        failure(spec.run("release-proof", &[malformed], &[]));
    }
    assert!(spec.trace("kube-trace").is_empty());
    assert!(spec.trace("ssh-trace").is_empty());
    assert!(!spec.output.exists());
}

#[test]
fn live_origin_overrules_all_local_files_and_binds_the_config() {
    let spec = RecipeFixture::new("cluster-authority", false);
    let proxy = [
        "KUBECONFIG",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
        "https_proxy",
        "http_proxy",
        "no_proxy",
    ]
    .map(|name| (name, "https://example.invalid"));
    success(spec.check(&proxy));
    assert!(
        !spec.trace("kube-trace").is_empty(),
        "the real recipe called the recorder"
    );
    assert!(
        spec.trace("kube-env").is_empty(),
        "all kube calls scrub the inherited settings"
    );
    assert!(
        !spec.trace("cargo-args").is_empty(),
        "verified staged files"
    );

    for (field, invalid) in [
        (0, "other-context"),
        (1, "https://other.invalid"),
        (2, "b3RoZXI="),
        (3, "/tmp/ca.pem"),
        (4, "true"),
        (5, "other.invalid"),
        (6, "https://proxy.invalid"),
    ] {
        spec.reset();
        let mut authority = CONFIG;
        authority[field] = invalid;
        spec.authority(&authority);
        failure(spec.check(&[]));
        assert!(!spec.trace("kube-trace").contains("\tget\t"), "{invalid}");
        assert!(spec.trace("cargo-args").is_empty(), "{invalid}");
    }
    spec.authority(&CONFIG);
    let wrong_client = spec.dir.join("other-kube");
    spec_install(
        &wrong_client,
        &KUBE.replace(
            "cat \"$d/authority\"",
            "printf '%s\\n' proof-context https://other.invalid wrong '' '' '' ''",
        ),
    );
    spec.reset();
    failure(spec.check(&[("AE_RELEASE_KUBE", wrong_client.to_str().unwrap())]));
    assert!(!spec.trace("kube-trace").contains("\tget\t"));

    for pin in PIN_KEYS {
        for bad in ["", "not a valid pin"] {
            spec.reset();
            failure(spec.check(&[(pin, bad)]));
            assert!(!spec.trace("kube-trace").contains("\tget\t"), "{pin}={bad}");
        }
    }

    for name in [
        spec.tree.clone(),
        format!("cluster-{}", spec.tree),
        format!("macos-{}", spec.tree),
    ] {
        spec_put(&spec.old.receipts_dir().join(name), &spec.proof.receipt);
    }
    for rc in ["1", "124"] {
        spec.reset();
        failure(spec.check(&[("AE_CP_KUBE_ERROR", rc)]));
        assert!(spec.trace("cargo-args").is_empty());
    }
    spec.reset();
    failure(spec.check(&[("AE_CP_KUBE_CHANGE", "config")]));
    assert!(spec.trace("cargo-args").is_empty());
}

#[test]
fn refuses_cap_hits_and_receipt_decision_field_mismatches() {
    let spec = RecipeFixture::new("cluster-facts", false);
    success(spec.check(&[]));
    for (name, cap) in [("job1", 262_144), ("log", 33_554_432)] {
        spec.reset();
        std::fs::File::create(spec.dir.join(name))
            .unwrap()
            .set_len(cap + 1)
            .unwrap();
        failure(spec.check(&[]));
        assert!(spec.trace("cargo-args").is_empty(), "{name} cap");
        spec.serve(&spec.proof);
    }
    let hp_reply = spec.dir.join("hp-reply");
    let hp_receipt = replace_receipt_field(&spec.proof.receipt, "host", "hp-fixture");
    spec_put(&hp_reply, &format!("hp-fixture\n{hp_receipt}"));
    success(spec.run("release-proof", &[], &[]));
    for (key, wrong) in [
        ("tree", "1111111111111111111111111111111111111111"),
        ("head", "2222222222222222222222222222222222222222"),
        (
            "lock_hash",
            "0000000000000000000000000000000000000000000000000000000000000000",
        ),
        (
            "toolchain_pin",
            "0000000000000000000000000000000000000000000000000000000000000000",
        ),
        ("rustc", "rustc 1.99.0"),
        ("nextest", "cargo-nextest 0.9.150"),
        ("host", "another-pod"),
        ("host", "spec-host"),
        ("time", "2020-01-01T00:00:00Z"),
        ("time", "2099-01-01T00:00:00Z"),
    ] {
        spec.reset();
        let mut proof = spec.proof.clone();
        proof.receipt = replace_receipt_field(&proof.receipt, key, wrong);
        proof.bind_receipt();
        spec.serve(&proof);
        let hp_banner = if key == "host" && wrong == "spec-host" {
            "spec-host"
        } else {
            "hp-fixture"
        };
        spec_put(
            &hp_reply,
            &format!(
                "{hp_banner}\n{}",
                replace_receipt_field(&hp_receipt, key, wrong)
            ),
        );
        let refusal = failure(spec.check(&[]));
        assert!(!spec.trace("verifier-args").is_empty(), "{key}: {refusal}");
        assert!(spec.trace("ssh-trace").is_empty());
        failure(spec.run("release-proof", &[], &[]));
        assert!(!spec.trace("ssh-trace").is_empty());
        assert!(
            spec.trace("nextest-args").is_empty(),
            "{key}: no Darwin test after a refused Linux receipt"
        );
    }
    spec.reset();
    spec.serve(&spec.proof);
    failure(spec.check(&[("AE_SPEC_HOST", POD)]));
    assert!(
        !spec.trace("verifier-args").is_empty(),
        "the matching Pod happened to have the local host name"
    );
}

#[test]
fn moved_head_refuses_after_verifier_and_after_mac_before_record() {
    for where_to_move in ["verifier", "mac"] {
        let spec = RecipeFixture::new("cluster-head-window", true);
        let before = spec.old.tree_head();
        failure(spec.run(
            "release-proof",
            &[&RecipeFixture::selection("cluster"), &spec.record_arg()],
            &[("AE_CP_MOVE", where_to_move)],
        ));
        let after = spec.old.tree_head();
        assert_ne!(
            before.0, after.0,
            "the control changed HEAD at {where_to_move}"
        );
        assert_eq!(before.1, after.1, "the control moved only HEAD");
        assert!(!spec.output.exists());
    }
}

#[test]
fn marked_macbook_allows_only_the_committed_subset_and_filter_preview() {
    let spec = RecipeFixture::new("cluster-marked-mac", false);
    spec_put(
        &spec.old.tree.join(".local/build-host-refuse"),
        "fixture opt-in\n",
    );
    let preview = success(spec.run("test-macos", &["print=yes"], &[]));
    let filter = preview.lines().last().expect("filterset");
    assert_eq!(
        filter,
        concat!(
            "kind(lib) | kind(bin) | (binary_id(ae::it) & (test(/^(boundary)::/)))",
            " | (binary_id(ae::it) & test(/^gate::macos_subset/))"
        )
    );
    assert!(
        !spec
            .old
            .recorded()
            .iter()
            .any(|entry| entry == "nextest" || entry == "nextest-list")
    );
    success(spec.run("test-macos", &[], &[]));
    assert!(
        spec.trace("nextest-args")
            .lines()
            .any(|line| line == filter)
    );
    spec.reset();
    success(spec.run("_tmux-isolated", &["test", "-E", filter], &[]));
    assert!(
        spec.trace("nextest-args")
            .lines()
            .any(|line| line == filter)
    );
    spec.reset();
    for args in [
        &["test", "-E", "all()"][..],
        &["pre", "-E", filter],
        &["test", "-E", filter, "extra"],
    ] {
        failure(spec.run("_tmux-isolated", args, &[]));
    }
    for recipe in [
        "test",
        "test-affected",
        "rust-test",
        "pre",
        "guards",
        "rust-mutants",
        "release-proof",
        "release",
    ] {
        failure(spec.run(recipe, &[], &[]));
    }
    assert!(
        spec.old.recorded().is_empty(),
        "no heavy entry reached cargo"
    );
    spec_put(&spec.old.tree.join(".config/macos-subset"), "unit\n");
    failure(spec.run("test-macos", &[], &[]));
    failure(spec.run("test-macos", &["print=yes"], &[]));
    failure(spec.run(
        "_tmux-isolated",
        &[
            "test",
            "-E",
            "kind(lib) | kind(bin) | (binary_id(ae::it) & test(/^gate::macos_subset/))",
        ],
        &[],
    ));
    assert!(
        spec.old.recorded().is_empty(),
        "dirty manifest refused before cargo"
    );
}

#[test]
fn owner_decision_1_requires_a_live_lane_claim_and_sized_verifier() {
    let spec = RecipeFixture::new("cluster-marked-lane", true);
    spec_put(
        &spec.old.tree.join(".local/build-host-refuse"),
        "fixture opt-in\n",
    );
    for which in ["cluster", "cluster-check"] {
        for env in [&[][..], &[("AE_LANE_CLAIM", "wrong")]] {
            failure(spec.run("release-proof", &[&RecipeFixture::selection(which)], env));
            assert!(spec.trace("cargo-args").is_empty());
        }
    }
    success(spec.run("lane-lock", &["claim", "spec-owned"], &[]));
    failure(spec.check(&[("AE_LANE_CLAIM", "wrong")]));
    assert!(
        spec.trace("cargo-args").is_empty(),
        "another holder never admits a verifier build"
    );
    let owned = [("AE_LANE_CLAIM", "spec-owned")];
    success(spec.check(&owned));
    assert_eq!(spec.trace("cargo-jobs").trim(), "3");
    assert!(
        spec.trace("nice-trace").lines().any(
            |line| line.starts_with("-n 10 cargo ") && line.contains("--example cluster_proof")
        )
    );
    spec.reset();
    success(spec.run(
        "release-proof",
        &[&RecipeFixture::selection("cluster")],
        &owned,
    ));
    assert_eq!(spec.trace("cargo-jobs").trim(), "3");
    assert!(
        spec.trace("nice-trace").lines().any(
            |line| line.starts_with("-n 10 cargo ") && line.contains("--example cluster_proof")
        )
    );
    success(spec.run("lane-lock", &["release", "spec-owned"], &[]));
}

const REPEATED_MAC_TEST: &str = "ae::it boundary::mac";

const REPEATING_NEXTEST: &str = r#"#!/bin/sh
set -eu
sub=$2
shift 2
config= filter= list_type=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --config-file) config=$2; shift ;;
        -E) filter=$2; shift ;;
        --list-type) list_type=$2; shift ;;
    esac
    shift
done
if [ "$sub" = list ]; then
    if [ "$list_type" = binaries-only ]; then
        printf '%s\n' '{"rust-binaries":{"ae::it":{"binary-id":"ae::it","binary-path":"target/debug/deps/it"}},"rust-build-meta":{"target-directory":"target","non-test-binaries":{"fixture":[{"kind":"bin-exe","name":"ae","path":"debug/ae"}]}}}'
    else
        printf '%s\n' 'ae::it boundary::mac'
    fi
    exit 0
fi
[ "$sub" = run ] && [ -n "$config" ]
report=$(awk -F '"' '/^path = / { print $2 }' "$config")
[ -n "$report" ]
case "$filter" in
    'binary_id(=ae::it) & test(=boundary::mac)')
        failures=0; outcome=; status=0 ;;
    *'test(/^(boundary)::/)'*)
        failures=1; outcome='<failure type="test failure with exit code 101"/>'; status=100 ;;
    *) printf 'unexpected nextest filter: %s\n' "$filter" >&2; exit 97 ;;
esac
printf '%s\n' "$filter" >>"$AE_CP_DIR/repeat-filters"
cat >"$report" <<XML
<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="1" failures="$failures" errors="0">
  <testsuite name="ae::it" tests="1" failures="$failures" errors="0">
    <testcase name="boundary::mac" classname="ae::it">$outcome</testcase>
  </testsuite>
</testsuites>
XML
exit "$status"
"#;

fn script_a_repeatable_mac_failure(spec: &RecipeFixture) {
    spec_install(&spec.dir.join("repeating-nextest"), REPEATING_NEXTEST);
    for binary in ["target/debug/ae", "target/debug/deps/it"] {
        spec_put(&spec.old.tree.join(binary), "unchanged fixture binary\n");
    }
}

fn assert_mac_repeated_one_test(spec: &RecipeFixture) {
    let runs = spec.trace("repeat-filters");
    let filters: Vec<_> = runs.lines().collect();
    assert_eq!(filters.len(), 4, "one initial run and three repeats: {runs}");
    assert!(filters[0].contains("test(/^(boundary)::/)"), "{runs}");
    assert_eq!(
        filters[1..],
        ["binary_id(=ae::it) & test(=boundary::mac)"; 3],
    );
    let receipt = read(&spec.old.receipts_dir().join(format!("macos-{}", spec.tree)));
    assert!(receipt.lines().any(|line| line == "version=2"), "{receipt}");
    assert!(
        receipt.ends_with(&format!("repeated=1\nrepeated_tests={REPEATED_MAC_TEST}\n")),
        "{receipt}"
    );
}

fn assert_cluster_refuses_mac_repeats(spec: &RecipeFixture) {
    let (code, out, err) = spec.run(
        "release-proof",
        &[&RecipeFixture::selection("cluster"), &spec.record_arg()],
        &[],
    );
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        err.contains(&format!(
            "release-proof: refused: a cluster proof needs a Mac subset without repeated tests, and this one repeated {REPEATED_MAC_TEST}"
        )),
        "{out}{err}"
    );
    assert!(
        !out.lines()
            .any(|line| line.starts_with("release-proof: Release proof:")),
        "a refusal cannot emit a canonical proof line: {out}{err}"
    );
    assert!(!spec.output.exists(), "a refusal cannot publish record=");
    assert!(
        !spec.old.receipts_dir().join(format!("cluster-{}", spec.tree)).exists(),
        "a refusal cannot publish the cluster audit record"
    );
}

#[test]
fn cluster_proof_refuses_a_reused_mac_receipt_with_repeats() {
    let spec = RecipeFixture::new("cluster-mac-reused", true);
    script_a_repeatable_mac_failure(&spec);
    success(spec.run("test-macos", &[], &[]));
    assert_mac_repeated_one_test(&spec);

    spec.reset();
    let before = spec.gate_receipts();
    assert_cluster_refuses_mac_repeats(&spec);
    assert!(spec.trace("nextest-args").is_empty(), "the cache hit needs no run");
    assert_eq!(spec.gate_receipts(), before);
}

#[test]
fn cluster_proof_refuses_repeats_from_the_fresh_mac_subset() {
    let spec = RecipeFixture::new("cluster-mac-fresh", true);
    assert!(
        !spec.old.receipts_dir().join(format!("macos-{}", spec.tree)).exists(),
        "the release proof must run the Mac subset"
    );
    script_a_repeatable_mac_failure(&spec);
    assert_cluster_refuses_mac_repeats(&spec);
    assert_mac_repeated_one_test(&spec);
}
