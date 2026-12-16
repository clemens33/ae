//! The cluster proof verifier: whether five Kubernetes API replies prove one
//! whole green Linux gate run of an expected tree.
//!
//! `just release-proof cluster=<job>:<uid>` reads the Job, the Pods its
//! controller owns, the container log, the Pod and the Job again, and hands the
//! five replies here through `examples/cluster_proof.rs`. The recipe only
//! fetches; this module decides. It checks, cheapest first: the byte caps, the
//! JSON, the Job controller and its terminal state, the one owned Pod, the
//! workload the Job template and the Pod carry, the placement, the image, the
//! times, the termination message and the receipt it carries, the log digest,
//! the log's leg framing, and the test identities the log names. The first
//! failing check refuses with a token that names its step.
//!
//! The executed tests are judged by identity, never by count. The proof script
//! lists the nextest and doctest inventories before it runs `just test`; the
//! identities the run reports as passed and ignored must equal them.

use crate::json::{self, Value};
use crate::store::{self, SourcePresence, SourceRead};
use crate::time::Timestamp;
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

/// The most bytes one Job, Pod or Pod list reply may hold.
pub const JSON_CAP: usize = 262_144;
/// The most bytes the container log may hold.
pub const LOG_CAP: usize = 33_554_432;
/// The most bytes a termination message may hold, as Kubernetes keeps it; a
/// longer one refuses, and a cut one fails its receipt digest.
pub const MESSAGE_CAP: usize = 4096;

/// What an absent object reads as.
static NULL: Value = Value::Null;

/// The clock skew and reporting slack allowed between two observed instants.
const SKEW: i64 = 300;
/// How old a finish, a completion or a receipt may be.
const WINDOW: i64 = 86_400;

/// SHA-256 of the reviewed proof template's wrapper script (`args[0]`). Empty
/// until the template is reviewed and its digest recorded in a tracked commit:
/// until then every production verdict refuses.
const WRAPPER_PIN: &str = "";
/// SHA-256 of the reviewed proof template's build script (`args[2]`), recorded
/// with [`WRAPPER_PIN`].
const BUILD_PIN: &str = "";
/// SHA-256 of `args[1]`, the script name `sh -c` gives the wrapper. Pinned by
/// digest like the two scripts, so the local template's naming stays out of
/// the source.
const SCRIPT_NAME_PIN: &str = "dacad53ea7d64ffe1a1b2e80a26e8fe1e0a45ef07c89881035f449f268939013";

/// The `imageID` the kubelet reports for the pinned container image.
const IMAGE_ID: &str = "docker.io/library/rust@sha256:408fe88047cef61a2087653b0c5255fa51c0f2d6d94ddedd7a2562a9b91a46f6";
/// The status `image` the kubelet reports for the pinned container image.
const STATUS_IMAGE: &str =
    "sha256:897e260d0a1a5a5146433bdb73f62bd84f5f47e846d3485e5f70f63912b5917d";

/// The Pod spec fields the Job template and the admitted Pod both pin exactly.
const SHARED_SPEC: &str = r#"{"automountServiceAccountToken":false,"dnsPolicy":"ClusterFirst","restartPolicy":"Never","schedulerName":"default-scheduler","securityContext":{"fsGroup":10001,"runAsGroup":10001,"runAsNonRoot":true,"runAsUser":10001,"seccompProfile":{"type":"RuntimeDefault"}},"terminationGracePeriodSeconds":30,"volumes":[{"emptyDir":{},"name":"work"},{"emptyDir":{},"name":"login-bin"},{"emptyDir":{"medium":"Memory","sizeLimit":"1Gi"},"name":"shm"},{"emptyDir":{},"name":"en-us-locale"}]}"#;
/// The fields API admission adds to the Pod, besides `nodeName` and the
/// tolerations in [`ADDED_TOLERATIONS`].
const ADMITTED_SPEC: &str = r#"{"enableServiceLinks":true,"preemptionPolicy":"PreemptLowerPriority","priority":0,"serviceAccount":"default","serviceAccountName":"default"}"#;
/// The one container, every field but `args`; `image` is the pinned reference.
const CONTAINER: &str = r#"{"command":["/bin/sh","-ec"],"env":[{"name":"AE_NODE_NAME","valueFrom":{"fieldRef":{"apiVersion":"v1","fieldPath":"spec.nodeName"}}},{"name":"HOME","value":"/work/home"},{"name":"CARGO_HOME","value":"/work/cargo"},{"name":"CARGO_TARGET_DIR","value":"/work/target"},{"name":"RUSTUP_HOME","value":"/work/rustup"},{"name":"CARGO_BUILD_JOBS","value":"6"},{"name":"AE_TEST_THREADS","value":"6"}],"image":"docker.io/library/rust:1.97.1-bookworm@sha256:408fe88047cef61a2087653b0c5255fa51c0f2d6d94ddedd7a2562a9b91a46f6","imagePullPolicy":"IfNotPresent","name":"just","resources":{"limits":{"cpu":"7","memory":"16Gi"},"requests":{"cpu":"7","memory":"16Gi"}},"securityContext":{"allowPrivilegeEscalation":false,"capabilities":{"drop":["ALL"]}},"terminationMessagePath":"/dev/termination-log","terminationMessagePolicy":"File","volumeMounts":[{"mountPath":"/work","name":"work"},{"mountPath":"/usr/local/bin","name":"login-bin"},{"mountPath":"/dev/shm","name":"shm"},{"mountPath":"/usr/lib/locale/en_US.utf8","name":"en-us-locale"}]}"#;
/// The tolerations API admission appends to the template's, in this order.
const ADDED_TOLERATIONS: &str = r#"[{"effect":"NoExecute","key":"node.kubernetes.io/not-ready","operator":"Exists","tolerationSeconds":300},{"effect":"NoExecute","key":"node.kubernetes.io/unreachable","operator":"Exists","tolerationSeconds":300},{"effect":"NoSchedule","key":"node.kubernetes.io/memory-pressure","operator":"Exists"}]"#;

/// The Job `spec` keys the proof Job may carry.
const JOB_SPEC_KEYS: [&str; 12] = [
    "activeDeadlineSeconds",
    "backoffLimit",
    "completionMode",
    "completions",
    "managedBy",
    "manualSelector",
    "parallelism",
    "podReplacementPolicy",
    "selector",
    "suspend",
    "template",
    "ttlSecondsAfterFinished",
];

/// The fourteen receipt keys, in order (the justfile's `receipt_keys`).
const RECEIPT_KEYS: [&str; 14] = [
    "version",
    "tree",
    "head",
    "lock_hash",
    "toolchain_pin",
    "rustc",
    "nextest",
    "tmux",
    "harness",
    "inventory",
    "inventory_count",
    "scratch",
    "host",
    "time",
];

/// The five log legs, each framed once by `ae-proof-leg <name> begin` and
/// `ae-proof-leg <name> end`, in this order.
const LEGS: [&str; 5] = [
    "nextest-all",
    "nextest-ignored",
    "doctest-all",
    "doctest-ignored",
    "exec",
];

/// The first words of cargo's progress lines, which an inventory leg may carry.
const CARGO_PROGRESS: [&str; 10] = [
    "Blocking",
    "Checking",
    "Compiling",
    "Doc-tests",
    "Downloaded",
    "Downloading",
    "Finished",
    "Locking",
    "Running",
    "Updating",
];

/// Reporter status words that never belong to a green run.
const BAD_RECORDS: [&str; 13] = [
    "ABORT",
    "Canceling",
    "Cancelling",
    "FAIL",
    "FLAKY",
    "LEAK",
    "LEAK-FAIL",
    "RETRY",
    "SETUP",
    "SKIP",
    "START",
    "TERMINATING",
    "TIMEOUT",
];

/// What the verifier is asked to judge: the expected identity and the five raw
/// API replies.
#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    /// The expected HEAD commit, 40 lowercase hex.
    pub head: &'a str,
    /// The expected tree, 40 lowercase hex.
    pub tree: &'a str,
    /// The Job name the release named.
    pub job: &'a str,
    /// The Job UID the release named.
    pub uid: &'a str,
    /// The namespace the owner pinned.
    pub namespace: &'a str,
    /// The owner-pinned SHA-256 of the template's canonical placement.
    pub placement: &'a str,
    /// This host's clock, epoch seconds.
    pub now: i64,
    /// The first Job read.
    pub job1: &'a [u8],
    /// The list of Pods the Job's controller UID selects.
    pub pods: &'a [u8],
    /// The container log.
    pub log: &'a [u8],
    /// The Pod read.
    pub pod2: &'a [u8],
    /// The second Job read.
    pub job2: &'a [u8],
}

/// A proof the verifier accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// The receipt bytes the termination message carried.
    pub receipt: Vec<u8>,
    /// The fixed `key=value` lines that describe the proved run.
    pub facts: String,
}

/// Why the verifier refused, shown as `<token>: <text>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The step that refused: `input`, `json`, `job`, `pods`, `pod`,
    /// `workload`, `placement`, `image`, `time`, `message`, `receipt`, `log`,
    /// `frame`, `nextest` or `doctest`.
    pub token: &'static str,
    /// What that step found.
    pub text: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.token, self.text)
    }
}

/// Judge the five replies with the script pins of the reviewed template.
///
/// # Errors
///
/// Returns the first [`Refusal`]; until the template's digests are recorded,
/// every input refuses, at `workload` at the latest.
pub fn verify(inputs: &Inputs<'_>) -> Result<Accepted, Refusal> {
    verify_with_pins(inputs, WRAPPER_PIN, BUILD_PIN)
}

/// [`verify`] with the two script digests given: the seam of the acceptance
/// tests and the fuzz target. No argument, variable or file of the product
/// reaches it.
///
/// # Errors
///
/// Returns the first [`Refusal`].
#[doc(hidden)]
pub fn verify_with_pins(
    inputs: &Inputs<'_>,
    wrapper_pin: &str,
    build_pin: &str,
) -> Result<Accepted, Refusal> {
    for (name, bytes) in [
        ("job1", inputs.job1),
        ("pods", inputs.pods),
        ("pod2", inputs.pod2),
        ("job2", inputs.job2),
    ] {
        check(
            bytes.len() <= JSON_CAP,
            "input",
            format!("{name} is larger than {JSON_CAP} bytes"),
        )?;
    }
    check(
        inputs.log.len() <= LOG_CAP,
        "input",
        format!("the log is larger than {LOG_CAP} bytes"),
    )?;
    let shapes = Shapes::new()?;
    let pins = Pins {
        wrapper: wrapper_pin,
        build: build_pin,
    };
    let job1 = document("job1", inputs.job1)?;
    let pod_list = document("pods", inputs.pods)?;
    let pod_doc = document("pod2", inputs.pod2)?;
    let job2 = document("job2", inputs.job2)?;

    let first = job_read(&job1, "the first Job read", inputs, &shapes, &pins)?;
    let listed = owned_pod(&pod_list, &pod_doc)?;
    let listed = pod_read(
        listed,
        "the listed Pod",
        inputs,
        &shapes,
        &pins,
        first.template,
    )?;
    let pod = pod_read(
        &pod_doc,
        "the Pod read",
        inputs,
        &shapes,
        &pins,
        first.template,
    )?;
    check(
        same(listed.terminated, pod.terminated),
        "pods",
        "the two Pod reads report different terminated states",
    )?;
    check(
        pod.image_id == IMAGE_ID && pod.image == STATUS_IMAGE,
        "image",
        format!(
            "the Pod ran image {} ({}), not the pinned {IMAGE_ID} ({STATUS_IMAGE})",
            shown(pod.image_id),
            shown(pod.image)
        ),
    )?;
    times(&first, &pod, inputs.now)?;
    let message = termination(pod.message)?;
    receipt(message.receipt, inputs, &pod)?;
    check(
        sha256_hex(inputs.log) == message.log_sha256,
        "log",
        "the log's SHA-256 differs from the one the run recorded: the log is cut, rotated or another",
    )?;
    let counts = run_log(inputs.log)?;
    let second = job_read(&job2, "the second Job read", inputs, &shapes, &pins)?;
    check(
        second.start == first.start && second.completion == first.completion,
        "job",
        "the two Job reads report different start or completion times",
    )?;
    let facts = format!(
        "verdict=pass\npod={}\npod_uid={}\nimage_id={}\nnode_name={}\nstarted_at={}\n\
         finished_at={}\ncompletion_time={}\nnextest={}\ndoctest_ok={}\ndoctest_ignored={}\n",
        pod.name,
        pod.uid,
        pod.image_id,
        pod.node,
        pod.started_text,
        pod.finished_text,
        second.completion_text,
        counts.nextest,
        counts.doctest_ok,
        counts.doctest_ignored
    );
    Ok(Accepted {
        receipt: message.receipt.as_bytes().to_vec(),
        facts,
    })
}

/// The two script digests one verdict compares against.
struct Pins<'p> {
    wrapper: &'p str,
    build: &'p str,
}

/// The pinned shapes, parsed once per verdict.
struct Shapes {
    template_spec: Vec<(String, Value)>,
    pod_spec: Vec<(String, Value)>,
    container: Vec<(String, Value)>,
    added_tolerations: Vec<Value>,
}

impl Shapes {
    fn new() -> Result<Self, Refusal> {
        let unparsed = || refusal("input", "the verifier's own pinned shape does not parse");
        let object = |text: &str| match json::parse(text) {
            Ok(Value::Obj(fields)) => Ok(fields),
            _ => Err(unparsed()),
        };
        let template_spec = object(SHARED_SPEC)?;
        let mut pod_spec = template_spec.clone();
        pod_spec.extend(object(ADMITTED_SPEC)?);
        let Ok(Value::Arr(added_tolerations)) = json::parse(ADDED_TOLERATIONS) else {
            return Err(unparsed());
        };
        Ok(Self {
            template_spec,
            pod_spec,
            container: object(CONTAINER)?,
            added_tolerations,
        })
    }
}

fn refusal(token: &'static str, text: impl Into<String>) -> Refusal {
    Refusal {
        token,
        text: text.into(),
    }
}

fn fail<T>(token: &'static str, text: impl Into<String>) -> Result<T, Refusal> {
    Err(refusal(token, text))
}

fn check(ok: bool, token: &'static str, text: impl Into<String>) -> Result<(), Refusal> {
    if ok { Ok(()) } else { fail(token, text) }
}

/// At most 120 characters of `text`, control characters shown as `?`, so a
/// refusal stays one printable line.
fn shown(text: &str) -> String {
    text.chars()
        .take(120)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Lowercase hex SHA-256.
fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A decimal count without sign or leading zero.
fn count(text: &str) -> Option<usize> {
    let plain = !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if plain { text.parse().ok() } else { None }
}

/// One API reply: UTF-8, JSON within the parser's depth, no repeated key in
/// any object.
fn document(name: &str, bytes: &[u8]) -> Result<Value, Refusal> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return fail("json", format!("{name} is not UTF-8"));
    };
    let value = json::parse(text).map_err(|why| refusal("json", format!("{name}: {why}")))?;
    if let Some(key) = repeated_key(&value) {
        return fail("json", format!("{name} repeats the key {}", shown(key)));
    }
    Ok(value)
}

fn repeated_key(value: &Value) -> Option<&str> {
    match value {
        Value::Obj(fields) => {
            let mut seen = BTreeSet::new();
            for (key, inner) in fields {
                if !seen.insert(key.as_str()) {
                    return Some(key);
                }
                if let Some(found) = repeated_key(inner) {
                    return Some(found);
                }
            }
            None
        }
        Value::Arr(items) => items.iter().find_map(repeated_key),
        _ => None,
    }
}

/// Structural equality: objects as key sets, arrays in order.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Obj(left), Value::Obj(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, value)| find(right, key).is_some_and(|other| same(value, other)))
        }
        (Value::Arr(left), Value::Arr(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(p, q)| same(p, q))
        }
        _ => a == b,
    }
}

fn same_option(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(left), Some(right)) => same(left, right),
        (None, None) => true,
        _ => false,
    }
}

fn find<'f>(fields: &'f [(String, Value)], key: &str) -> Option<&'f Value> {
    fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

/// The first key where `fields`, without the keys in `skip`, differs from the
/// pinned object `expected`.
fn differs<'f>(
    fields: &'f [(String, Value)],
    expected: &'f [(String, Value)],
    skip: &[&str],
) -> Option<&'f str> {
    let mut matched = 0;
    for (key, value) in fields
        .iter()
        .filter(|(key, _)| !skip.contains(&key.as_str()))
    {
        if !find(expected, key).is_some_and(|want| same(value, want)) {
            return Some(key.as_str());
        }
        matched += 1;
    }
    if matched == expected.len() {
        return None;
    }
    Some(
        expected
            .iter()
            .find(|(want, _)| find(fields, want).is_none())
            .map_or("a pinned key", |(want, _)| want.as_str()),
    )
}

fn at<'v>(value: &'v Value, path: &[&str]) -> Option<&'v Value> {
    path.iter().try_fold(value, |current, key| current.get(key))
}

fn text<'v>(value: &'v Value, path: &[&str]) -> Option<&'v str> {
    at(value, path).and_then(Value::as_str)
}

fn fields(value: Option<&Value>) -> Option<&[(String, Value)]> {
    match value {
        Some(Value::Obj(fields)) => Some(fields),
        _ => None,
    }
}

fn instant(raw: Option<&str>, token: &'static str, what: &str) -> Result<Timestamp, Refusal> {
    raw.and_then(Timestamp::parse)
        .ok_or_else(|| refusal(token, format!("{what} is not a YYYY-MM-DDTHH:MM:SSZ time")))
}

/// What one Job read contributes.
struct JobRead<'v> {
    start: Timestamp,
    completion: Timestamp,
    completion_text: &'v str,
    template: &'v [(String, Value)],
}

fn job_read<'v>(
    doc: &'v Value,
    which: &str,
    inputs: &Inputs<'_>,
    shapes: &Shapes,
    pins: &Pins<'_>,
) -> Result<JobRead<'v>, Refusal> {
    let field = |path: &[&str]| text(doc, path);
    check(
        field(&["apiVersion"]) == Some("batch/v1") && field(&["kind"]) == Some("Job"),
        "job",
        format!("{which} is not a batch/v1 Job"),
    )?;
    for (path, want) in [
        (&["metadata", "name"][..], inputs.job),
        (&["metadata", "namespace"], inputs.namespace),
        (&["metadata", "uid"], inputs.uid),
        (&["metadata", "labels", "ae.dev/tree"], inputs.tree),
        (&["metadata", "annotations", "ae.dev/head"], inputs.head),
        (&["metadata", "annotations", "ae.dev/tree"], inputs.tree),
    ] {
        check(
            field(path) == Some(want),
            "job",
            format!("{which}: {} is not {want}", path.join(".")),
        )?;
    }
    let spec = doc.get("spec").unwrap_or(&NULL);
    job_spec(spec, which, inputs)?;
    let Some(template) = fields(at(spec, &["template", "spec"])) else {
        return fail("job", format!("{which} has no Pod template spec"));
    };
    workload(template, false, which, inputs, shapes, pins)?;
    placement_pin(template, inputs.placement, which)?;
    job_status(doc, which)?;
    let completion_text = field(&["status", "completionTime"]).unwrap_or_default();
    Ok(JobRead {
        start: instant(field(&["status", "startTime"]), "job", "the Job start")?,
        completion: instant(Some(completion_text), "job", "the Job completion")?,
        completion_text,
        template,
    })
}

/// The Job controller's settings: one Pod, no retry, not suspended, the
/// built-in controller, the selector of its own UID, a template labeled with it.
fn job_spec(spec: &Value, which: &str, inputs: &Inputs<'_>) -> Result<(), Refusal> {
    let Some(keys) = fields(Some(spec)) else {
        return fail("job", format!("{which} has no spec object"));
    };
    if let Some((key, _)) = keys
        .iter()
        .find(|(key, _)| !JOB_SPEC_KEYS.contains(&key.as_str()))
    {
        return fail(
            "job",
            format!("{which} carries the spec key {}", shown(key)),
        );
    }
    for (key, want) in [
        ("completions", Value::Num(1)),
        ("parallelism", Value::Num(1)),
        ("completionMode", Value::str("NonIndexed")),
        ("backoffLimit", Value::Num(0)),
        ("suspend", Value::Bool(false)),
        ("manualSelector", Value::Bool(false)),
    ] {
        check(
            spec.get(key) == Some(&want),
            "job",
            format!("{which}: spec.{key} is not {}", want.render()),
        )?;
    }
    check(
        spec.get("managedBy")
            .is_none_or(|by| by.as_str() == Some("kubernetes.io/job-controller")),
        "job",
        format!("{which} is managed by another controller than the built-in Job controller"),
    )?;
    let selector = Value::obj([(
        "matchLabels",
        Value::obj([("batch.kubernetes.io/controller-uid", Value::str(inputs.uid))]),
    )]);
    check(
        spec.get("selector")
            .is_some_and(|found| same(found, &selector)),
        "job",
        format!("{which} selects other Pods than its own controller UID's"),
    )?;
    check(
        labels_name_the_job(at(spec, &["template", "metadata", "labels"]), inputs),
        "job",
        format!("{which}: the Pod template is not labeled with this Job"),
    )
}

fn labels_name_the_job(labels: Option<&Value>, inputs: &Inputs<'_>) -> bool {
    let Some(labels) = labels else { return false };
    let named = |key: &str, want: &str| labels.get_str(key) == Some(want);
    let legacy = |key: &str, want: &str| labels.get(key).is_none() || named(key, want);
    named("batch.kubernetes.io/controller-uid", inputs.uid)
        && named("batch.kubernetes.io/job-name", inputs.job)
        && legacy("controller-uid", inputs.uid)
        && legacy("job-name", inputs.job)
}

/// The Job's terminal state: succeeded once, nothing failed, active or
/// uncounted, `Complete=True` once and no other true condition but
/// `SuccessCriteriaMet`.
fn job_status(doc: &Value, which: &str) -> Result<(), Refusal> {
    let status = doc.get("status").unwrap_or(&NULL);
    check(
        status.get("succeeded") == Some(&Value::Num(1)),
        "job",
        format!("{which}: the Job did not succeed exactly once"),
    )?;
    for key in ["failed", "active", "terminating", "ready"] {
        check(
            status.get(key).is_none_or(|n| *n == Value::Num(0)),
            "job",
            format!("{which}: status.{key} is not 0"),
        )?;
    }
    let uncounted = match status.get("uncountedTerminatedPods") {
        None => true,
        Some(Value::Obj(lists)) => lists
            .iter()
            .all(|(_, list)| matches!(list, Value::Arr(items) if items.is_empty())),
        Some(_) => false,
    };
    check(
        uncounted,
        "job",
        format!("{which}: the controller has not counted every terminated Pod"),
    )?;
    let Some(Value::Arr(conditions)) = status.get("conditions") else {
        return fail("job", format!("{which} has no conditions"));
    };
    let mut complete = 0;
    for condition in conditions {
        if condition.get_str("status") != Some("True") {
            continue;
        }
        match condition.get_str("type") {
            Some("Complete") => complete += 1,
            Some("SuccessCriteriaMet") => {}
            other => {
                return fail(
                    "job",
                    format!(
                        "{which} holds the condition {}=True",
                        shown(other.unwrap_or("?"))
                    ),
                );
            }
        }
    }
    check(
        complete == 1,
        "job",
        format!("{which} holds {complete} Complete=True conditions, not one"),
    )
}

/// The one Pod the controller UID selects, which must be the Pod read too.
fn owned_pod<'v>(list: &'v Value, pod2: &Value) -> Result<&'v Value, Refusal> {
    check(
        text(list, &["kind"]) == Some("List") && text(list, &["apiVersion"]) == Some("v1"),
        "pods",
        "the Pod list is not a v1 List",
    )?;
    let Some(Value::Arr(items)) = list.get("items") else {
        return fail("pods", "the Pod list has no items");
    };
    let [only] = items.as_slice() else {
        return fail(
            "pods",
            format!("the Job's controller owns {} Pods, not one", items.len()),
        );
    };
    for key in ["name", "namespace", "uid"] {
        let listed = text(only, &["metadata", key]);
        check(
            listed.is_some() && listed == text(pod2, &["metadata", key]),
            "pods",
            format!("the Pod read and the listed Pod differ in metadata.{key}"),
        )?;
    }
    Ok(only)
}

/// What one Pod read contributes.
struct PodRead<'v> {
    name: &'v str,
    uid: &'v str,
    node: &'v str,
    image: &'v str,
    image_id: &'v str,
    started: Timestamp,
    started_text: &'v str,
    finished: Timestamp,
    finished_text: &'v str,
    message: &'v str,
    terminated: &'v Value,
}

fn pod_read<'v>(
    pod: &'v Value,
    which: &str,
    inputs: &Inputs<'_>,
    shapes: &Shapes,
    pins: &Pins<'_>,
    template: &[(String, Value)],
) -> Result<PodRead<'v>, Refusal> {
    let field = |path: &[&str]| text(pod, path);
    check(
        field(&["apiVersion"]) == Some("v1") && field(&["kind"]) == Some("Pod"),
        "pod",
        format!("{which} is not a v1 Pod"),
    )?;
    check(
        field(&["metadata", "namespace"]) == Some(inputs.namespace),
        "pod",
        format!(
            "{which} lives in another namespace than {}",
            inputs.namespace
        ),
    )?;
    let name = field(&["metadata", "name"]).unwrap_or_default();
    let uid = field(&["metadata", "uid"]).unwrap_or_default();
    check(
        plain(name) && plain(uid),
        "pod",
        format!("{which} has no printable name or UID"),
    )?;
    let controller = Value::obj([
        ("apiVersion", Value::str("batch/v1")),
        ("kind", Value::str("Job")),
        ("name", Value::str(inputs.job)),
        ("uid", Value::str(inputs.uid)),
        ("controller", Value::Bool(true)),
        ("blockOwnerDeletion", Value::Bool(true)),
    ]);
    let by_this_job = match at(pod, &["metadata", "ownerReferences"]) {
        Some(Value::Arr(owners)) => matches!(owners.as_slice(), [only] if same(only, &controller)),
        _ => false,
    };
    check(
        by_this_job,
        "pod",
        format!("{which} is not owned by exactly this Job's controller"),
    )?;
    check(
        labels_name_the_job(at(pod, &["metadata", "labels"]), inputs),
        "pod",
        format!("{which} is not labeled with this Job"),
    )?;
    let Some(spec) = fields(pod.get("spec")) else {
        return fail("pod", format!("{which} has no spec object"));
    };
    workload(spec, true, which, inputs, shapes, pins)?;
    let node = placement(template, spec, &shapes.added_tolerations, which)?;
    let (container, terminated) = container_status(pod, which)?;
    let started_text = terminated.get_str("startedAt").unwrap_or_default();
    let finished_text = terminated.get_str("finishedAt").unwrap_or_default();
    Ok(PodRead {
        name,
        uid,
        node,
        image: container.get_str("image").unwrap_or_default(),
        image_id: container.get_str("imageID").unwrap_or_default(),
        started: instant(Some(started_text), "time", "the container start")?,
        started_text,
        finished: instant(Some(finished_text), "time", "the container finish")?,
        finished_text,
        message: terminated.get_str("message").unwrap_or_default(),
        terminated,
    })
}

/// The Pod's terminal state: phase `Succeeded`, one container `just` that
/// started once and exited 0 with reason `Completed`; its status and its
/// `terminated` state.
fn container_status<'v>(pod: &'v Value, which: &str) -> Result<(&'v Value, &'v Value), Refusal> {
    let status = pod.get("status").unwrap_or(&NULL);
    check(
        status.get_str("phase") == Some("Succeeded"),
        "pod",
        format!("{which} is not in phase Succeeded"),
    )?;
    for key in ["initContainerStatuses", "ephemeralContainerStatuses"] {
        check(
            status
                .get(key)
                .is_none_or(|list| matches!(list, Value::Arr(items) if items.is_empty())),
            "pod",
            format!("{which} reports {key}"),
        )?;
    }
    let container = match status.get("containerStatuses") {
        Some(Value::Arr(list)) => match list.as_slice() {
            [only] => only,
            _ => {
                return fail(
                    "pod",
                    format!("{which} does not report exactly one container"),
                );
            }
        },
        _ => return fail("pod", format!("{which} reports no container")),
    };
    check(
        container.get_str("name") == Some("just")
            && container.get("restartCount") == Some(&Value::Num(0)),
        "pod",
        format!("{which}: the container is not `just`, started once"),
    )?;
    let terminated = match container.get("state") {
        Some(Value::Obj(state)) => match state.as_slice() {
            [(key, terminated)] if key == "terminated" => terminated,
            _ => return fail("pod", format!("{which}: the container has not terminated")),
        },
        _ => return fail("pod", format!("{which}: the container has no state")),
    };
    check(
        terminated.get("exitCode") == Some(&Value::Num(0))
            && terminated.get_str("reason") == Some("Completed"),
        "pod",
        format!("{which}: the container did not exit 0 with reason Completed"),
    )?;
    Ok((container, terminated))
}

/// The Pod spec a template or an admitted Pod carries: the pinned shared
/// fields, the admission fields on the Pod only, the one container. The
/// placement keys are judged by [`placement_pin`] and [`placement`].
fn workload(
    spec: &[(String, Value)],
    admitted: bool,
    which: &str,
    inputs: &Inputs<'_>,
    shapes: &Shapes,
    pins: &Pins<'_>,
) -> Result<(), Refusal> {
    let (skip, expected): (&[&str], _) = if admitted {
        (
            &[
                "containers",
                "nodeSelector",
                "tolerations",
                "affinity",
                "nodeName",
            ],
            &shapes.pod_spec,
        )
    } else {
        (
            &["containers", "nodeSelector", "tolerations", "affinity"],
            &shapes.template_spec,
        )
    };
    if let Some(key) = differs(spec, expected, skip) {
        return fail(
            "workload",
            format!(
                "{which}: the Pod spec differs from the pinned one at {}",
                shown(key)
            ),
        );
    }
    let container = match find(spec, "containers") {
        Some(Value::Arr(list)) => match list.as_slice() {
            [Value::Obj(only)] => only,
            _ => {
                return fail(
                    "workload",
                    format!("{which} does not run exactly one container"),
                );
            }
        },
        _ => return fail("workload", format!("{which} names no containers")),
    };
    if let Some(key) = differs(container, &shapes.container, &["args"]) {
        return fail(
            "workload",
            format!(
                "{which}: the container differs from the pinned one at {}",
                shown(key)
            ),
        );
    }
    let args = match find(container, "args") {
        Some(Value::Arr(args)) => args.iter().map(Value::as_str).collect::<Option<Vec<_>>>(),
        _ => None,
    };
    let Some([wrapper, name, build, head, tree, recipe]) = args.as_deref() else {
        return fail(
            "workload",
            format!("{which}: the container does not take six string arguments"),
        );
    };
    check(
        lower_hex(pins.wrapper, 64) && sha256_hex(wrapper.as_bytes()) == pins.wrapper,
        "workload",
        format!("{which}: the wrapper script is not the reviewed one"),
    )?;
    check(
        lower_hex(pins.build, 64) && sha256_hex(build.as_bytes()) == pins.build,
        "workload",
        format!("{which}: the build script is not the reviewed one"),
    )?;
    check(
        sha256_hex(name.as_bytes()) == SCRIPT_NAME_PIN,
        "workload",
        format!("{which}: the wrapper runs under another script name"),
    )?;
    check(
        *head == inputs.head && *tree == inputs.tree && *recipe == "test",
        "workload",
        format!(
            "{which} does not run `just test` on HEAD {} and tree {}",
            inputs.head, inputs.tree
        ),
    )
}

/// The template's placement keys, present ones only, with object keys sorted
/// at every level, rendered compact with no final LF (what `jq -cS` prints),
/// must hash to the owner's pin.
fn placement_pin(template: &[(String, Value)], pin: &str, which: &str) -> Result<(), Refusal> {
    let present: Vec<(String, Value)> = ["affinity", "nodeSelector", "tolerations"]
        .into_iter()
        .filter_map(|key| find(template, key).map(|value| (key.to_owned(), value.clone())))
        .collect();
    let mut canonical = String::new();
    canonical_into(&Value::Obj(present), &mut canonical).map_err(|why| {
        refusal(
            "placement",
            format!("{which}: the placement holds {why}, which has no canonical form"),
        )
    })?;
    check(
        sha256_hex(canonical.as_bytes()) == pin,
        "placement",
        format!("{which}: the template's placement is not the pinned one"),
    )
}

fn canonical_into(value: &Value, out: &mut String) -> Result<(), &'static str> {
    match value {
        Value::Str(text) => canonical_string(text, out)?,
        Value::Num(n) => out.push_str(&n.to_string()),
        Value::Raw(_) => return Err("a number that is not an integer"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Null => out.push_str("null"),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical_into(item, out)?;
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            let mut sorted: Vec<_> = fields.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            out.push('{');
            for (index, (key, item)) in sorted.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical_string(key, out)?;
                out.push(':');
                canonical_into(item, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// A string as `jq` writes it. A control character, which `jq` escapes in a
/// form this writer does not reproduce, refuses.
fn canonical_string(text: &str, out: &mut String) -> Result<(), &'static str> {
    if text.chars().any(char::is_control) {
        return Err("a control character");
    }
    out.push('"');
    for c in text.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    Ok(())
}

/// The admitted Pod's placement against its template's: the same node
/// selector and affinity, the template's tolerations plus exactly the three
/// admission adds, and a scheduled node of any name.
fn placement<'v>(
    template: &[(String, Value)],
    pod: &'v [(String, Value)],
    added: &[Value],
    which: &str,
) -> Result<&'v str, Refusal> {
    for key in ["nodeSelector", "affinity"] {
        check(
            same_option(find(template, key), find(pod, key)),
            "placement",
            format!("{which}: {key} differs from the template's"),
        )?;
    }
    let base: &[Value] = match find(template, "tolerations") {
        None => &[],
        Some(Value::Arr(items)) => items,
        Some(_) => return fail("placement", "the template's tolerations are not a list"),
    };
    let tolerated = match find(pod, "tolerations") {
        Some(Value::Arr(items)) => {
            items.len() == base.len() + added.len()
                && items
                    .iter()
                    .zip(base.iter().chain(added))
                    .all(|(p, q)| same(p, q))
        }
        _ => false,
    };
    check(
        tolerated,
        "placement",
        format!("{which}: the tolerations are not the template's plus the three admission adds"),
    )?;
    match find(pod, "nodeName") {
        Some(Value::Str(node)) if plain(node) => Ok(node),
        _ => fail("placement", format!("{which} names no scheduled node")),
    }
}

/// A name the facts can carry on one line: non-empty, printable ASCII, no blank.
fn plain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic())
}

/// The run's instants: in order, each with [`SKEW`] slack, and the finish and
/// the completion recent against `now`.
fn times(job: &JobRead<'_>, pod: &PodRead<'_>, now: i64) -> Result<(), Refusal> {
    for (earlier, later, what) in [
        (
            job.start,
            pod.started,
            "the container started before the Job",
        ),
        (
            pod.started,
            pod.finished,
            "the container finished before it started",
        ),
        (
            pod.finished,
            job.completion,
            "the Job completed before its container finished",
        ),
    ] {
        check(
            earlier.epoch().saturating_sub(SKEW) <= later.epoch(),
            "time",
            what,
        )?;
    }
    for (instant, what) in [
        (pod.finished, "the container finish"),
        (job.completion, "the Job completion"),
    ] {
        check(
            recent(instant, now),
            "time",
            format!("{what} is not within 24 h before now"),
        )?;
    }
    Ok(())
}

fn recent(instant: Timestamp, now: i64) -> bool {
    let seconds = instant.epoch();
    now.saturating_sub(WINDOW) <= seconds && seconds <= now.saturating_add(SKEW)
}

/// The parts of a v1 termination message.
struct Message<'m> {
    log_sha256: &'m str,
    receipt: &'m str,
}

fn termination(message: &str) -> Result<Message<'_>, Refusal> {
    check(
        message.len() <= MESSAGE_CAP,
        "message",
        format!("the termination message is longer than {MESSAGE_CAP} bytes"),
    )?;
    check(
        message
            .bytes()
            .all(|b| b == b'\n' || (b' '..=b'~').contains(&b)),
        "message",
        "the termination message holds bytes outside printable ASCII and LF",
    )?;
    let mut rest = message
        .strip_prefix("ae-cluster-proof v1\n")
        .ok_or_else(|| {
            refusal(
                "message",
                "the termination message is not ae-cluster-proof v1",
            )
        })?;
    let exit = message_line(&mut rest, "exit=")?;
    check(
        exit == "0",
        "message",
        format!("the run exited {}", shown(exit)),
    )?;
    let log_sha256 = message_line(&mut rest, "log_sha256=")?;
    check(
        lower_hex(log_sha256, 64),
        "message",
        "log_sha256 is not 64 lowercase hex",
    )?;
    let receipt_sha256 = message_line(&mut rest, "receipt_sha256=")?;
    check(
        receipt_sha256 != "absent",
        "message",
        "the run wrote no receipt",
    )?;
    check(
        lower_hex(receipt_sha256, 64) && sha256_hex(rest.as_bytes()) == receipt_sha256,
        "message",
        "the receipt differs from the SHA-256 the run recorded",
    )?;
    Ok(Message {
        log_sha256,
        receipt: rest,
    })
}

/// The value of the `<key>` line that starts `rest`, which moves past it.
fn message_line<'m>(rest: &mut &'m str, key: &str) -> Result<&'m str, Refusal> {
    let (value, tail) = rest
        .strip_prefix(key)
        .and_then(|tail| tail.split_once('\n'))
        .ok_or_else(|| {
            refusal(
                "message",
                format!("the termination message has no {key} line"),
            )
        })?;
    *rest = tail;
    Ok(value)
}

/// The receipt's decision keys this verifier owns: its shape, version, tree,
/// HEAD, writer (the Pod) and time. The keys measured against the local host
/// stay with the recipe.
fn receipt(text: &str, inputs: &Inputs<'_>, pod: &PodRead<'_>) -> Result<(), Refusal> {
    let Some(body) = text.strip_suffix('\n') else {
        return fail("receipt", "the receipt does not end with LF");
    };
    let lines: Vec<&str> = body.split('\n').collect();
    check(
        lines.len() == RECEIPT_KEYS.len(),
        "receipt",
        format!(
            "the receipt has {} lines, not {}",
            lines.len(),
            RECEIPT_KEYS.len()
        ),
    )?;
    let mut values = Vec::with_capacity(RECEIPT_KEYS.len());
    for (line, key) in lines.iter().zip(RECEIPT_KEYS) {
        match line
            .strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('='))
        {
            Some(value) if !value.is_empty() => values.push((key, value)),
            _ => {
                return fail(
                    "receipt",
                    format!("the receipt line for {key} is not {key}=<value>"),
                );
            }
        }
    }
    let value = |key: &str| {
        values
            .iter()
            .find(|(name, _)| *name == key)
            .map_or("", |(_, value)| value)
    };
    for (key, want) in [
        ("version", "1"),
        ("tree", inputs.tree),
        ("head", inputs.head),
        ("host", pod.name),
    ] {
        check(
            value(key) == want,
            "receipt",
            format!("the receipt's {key} is {}, not {want}", shown(value(key))),
        )?;
    }
    let written = instant(Some(value("time")), "receipt", "the receipt time")?;
    check(
        recent(written, inputs.now),
        "receipt",
        "the receipt time is not within 24 h before now",
    )?;
    let seconds = written.epoch();
    check(
        pod.started.epoch().saturating_sub(SKEW) <= seconds
            && seconds <= pod.finished.epoch().saturating_add(SKEW),
        "receipt",
        "the receipt was written outside the container's run",
    )
}

/// The test counts a verified log yields.
struct Counts {
    nextest: usize,
    doctest_ok: usize,
    doctest_ignored: usize,
}

fn run_log(log: &[u8]) -> Result<Counts, Refusal> {
    let Ok(log) = std::str::from_utf8(log) else {
        return fail("frame", "the log is not UTF-8");
    };
    let [
        nextest_all,
        nextest_ignored,
        doctest_all,
        doctest_ignored,
        exec,
    ] = legs(log)?;
    let nextest_all = nextest_inventory(&nextest_all, LEGS[0])?;
    let nextest_ignored = nextest_inventory(&nextest_ignored, LEGS[1])?;
    let doctest_all = doctest_inventory(&doctest_all, LEGS[2])?;
    let doctest_ignored = doctest_inventory(&doctest_ignored, LEGS[3])?;
    for (all, ignored, what) in [
        (&nextest_all, &nextest_ignored, "nextest"),
        (&doctest_all, &doctest_ignored, "doctest"),
    ] {
        check(
            !all.is_empty(),
            "frame",
            format!("the {what} inventory is empty"),
        )?;
        if let Some(stray) = ignored.difference(all).next() {
            return fail(
                "frame",
                format!(
                    "the ignored {what} {} is missing from the whole inventory",
                    shown(stray)
                ),
            );
        }
    }
    let expected: BTreeSet<&str> = nextest_all.difference(&nextest_ignored).copied().collect();
    let nextest = nextest_exec(&exec, &expected)?;
    let (doctest_ok, doctest_ignored) = doctest_exec(&exec, &doctest_all, &doctest_ignored)?;
    Ok(Counts {
        nextest,
        doctest_ok,
        doctest_ignored,
    })
}

/// The lines of each leg, between its two markers. Every marker appears once,
/// in order; lines outside the legs are not read.
fn legs(log: &str) -> Result<[Vec<&str>; 5], Refusal> {
    let mut legs: [Vec<&str>; 5] = Default::default();
    let mut seen = 0;
    for line in log.split('\n') {
        if let Some(marker) = line.strip_prefix("ae-proof-leg ") {
            let due = LEGS
                .get(seen / 2)
                .map(|leg| format!("{leg} {}", if seen % 2 == 0 { "begin" } else { "end" }));
            check(
                due.as_deref() == Some(marker),
                "frame",
                format!(
                    "leg marker {} is {}, not {}",
                    seen + 1,
                    shown(marker),
                    due.as_deref().unwrap_or("none")
                ),
            )?;
            seen += 1;
        } else if let Some(leg) = legs.get_mut(seen / 2).filter(|_| seen % 2 == 1) {
            leg.push(line);
        }
    }
    check(
        seen == 2 * LEGS.len(),
        "frame",
        format!("the log holds {seen} of the {} leg markers", 2 * LEGS.len()),
    )?;
    Ok(legs)
}

fn cargo_progress(line: &str) -> bool {
    let body = line.trim_start_matches(' ');
    body.len() < line.len()
        && CARGO_PROGRESS.iter().any(|word| {
            body.strip_prefix(word)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        })
}

/// `<binary-id> <test>` as `cargo nextest list --message-format oneline` prints it.
fn nextest_identity(line: &str) -> bool {
    line.split_once(' ').is_some_and(|(binary, test)| {
        !binary.is_empty()
            && binary
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_:/.-".contains(&b))
            && !test.is_empty()
            && test.bytes().all(|b| b.is_ascii_graphic())
    })
}

/// A rustdoc test name: `<file> - <item> (line N)`.
fn doctest_identity(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(' ')
        && name.contains(" - ")
        && !name.chars().any(char::is_control)
}

fn nextest_inventory<'l>(lines: &[&'l str], leg: &str) -> Result<BTreeSet<&'l str>, Refusal> {
    let mut listed = BTreeSet::new();
    for line in lines {
        if line.is_empty() || cargo_progress(line) {
            continue;
        }
        check(
            nextest_identity(line),
            "frame",
            format!(
                "the {leg} leg holds a line that is neither a test nor cargo progress: {}",
                shown(line)
            ),
        )?;
        check(
            listed.insert(*line),
            "frame",
            format!("the {leg} leg lists {} twice", shown(line)),
        )?;
    }
    Ok(listed)
}

fn doctest_inventory<'l>(lines: &[&'l str], leg: &str) -> Result<BTreeSet<&'l str>, Refusal> {
    let mut listed = BTreeSet::new();
    let mut total = None;
    for line in lines {
        if line.is_empty() || cargo_progress(line) {
            continue;
        }
        if let Some(name) = line
            .strip_suffix(": test")
            .filter(|name| doctest_identity(name))
        {
            check(
                listed.insert(name),
                "frame",
                format!("the {leg} leg lists {} twice", shown(name)),
            )?;
        } else if let Some(n) = list_total(line) {
            check(
                total.replace(n).is_none(),
                "frame",
                format!("the {leg} leg holds two count lines"),
            )?;
        } else {
            return fail(
                "frame",
                format!(
                    "the {leg} leg holds a line that is neither a doctest nor its count: {}",
                    shown(line)
                ),
            );
        }
    }
    check(
        total == Some(listed.len()),
        "frame",
        format!(
            "the {leg} leg lists {} doctests under the count {total:?}",
            listed.len()
        ),
    )?;
    Ok(listed)
}

/// `N tests, 0 benchmarks` (`1 test, …`): the count line of `--list`.
fn list_total(line: &str) -> Option<usize> {
    let (number, rest) = line.split_once(' ')?;
    let n = count(number)?;
    let noun = if n == 1 {
        "test, 0 benchmarks"
    } else {
        "tests, 0 benchmarks"
    };
    (rest == noun).then_some(n)
}

/// One nextest reporter record of the exec leg.
enum Record<'l> {
    /// A terminal success, `PASS` or `TRY n PASS`, with its counter.
    Pass {
        at: usize,
        total: usize,
        identity: &'l str,
    },
    /// An attempt that failed and is retried: `TRY n FAIL` with no counter.
    Retried(&'l str),
    /// `SLOW`, which carries no outcome.
    Slow,
    /// `Summary`: the tests run and the tests passed.
    Summary(usize, usize),
}

/// The counter of a record: `(i/N)` on a terminal record, `(───)` before.
enum Counter {
    Running,
    Step(usize, usize),
}

/// The reporter record `line` is, `None` for a line that is no record, or why
/// it is a record no green run prints.
fn record(line: &str) -> Result<Option<Record<'_>>, String> {
    let body = line.trim_start_matches(' ');
    let (word, rest) = body.split_once(' ').unwrap_or((body, ""));
    let malformed = || format!("a malformed {word} record: {}", shown(line));
    match word {
        "PASS" => match record_tail(rest) {
            Some((Counter::Step(at, total), identity)) => Ok(Some(Record::Pass {
                at,
                total,
                identity,
            })),
            _ => Err(malformed()),
        },
        "TRY" => {
            let tail = rest
                .split_once(' ')
                .filter(|(attempt, _)| count(attempt).is_some())
                .and_then(|(_, tail)| tail.split_once(' '));
            match tail.map(|(status, tail)| (status, record_tail(tail))) {
                Some(("PASS", Some((Counter::Step(at, total), identity)))) => {
                    Ok(Some(Record::Pass {
                        at,
                        total,
                        identity,
                    }))
                }
                Some(("FAIL", Some((Counter::Running, identity)))) => {
                    Ok(Some(Record::Retried(identity)))
                }
                _ => Err(format!(
                    "a TRY record that is neither a counted pass nor a retried failure: {}",
                    shown(line)
                )),
            }
        }
        "SLOW" => match record_tail(rest) {
            Some((Counter::Running, _)) => Ok(Some(Record::Slow)),
            _ => Err(malformed()),
        },
        "Summary" => summary(rest)
            .map(|(run, passed)| Some(Record::Summary(run, passed)))
            .ok_or_else(malformed),
        _ if BAD_RECORDS.contains(&word) || signal(word) => {
            Err(format!("a {word} record: {}", shown(line)))
        }
        _ => Ok(None),
    }
}

/// `SIGSEGV`, `SIGABRT` and the other signal records.
fn signal(word: &str) -> bool {
    word.strip_prefix("SIG")
        .is_some_and(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase()))
}

/// `[<time>] (<counter>) <binary-id> <test>` after a status word.
fn record_tail(rest: &str) -> Option<(Counter, &str)> {
    let (time, rest) = rest.strip_prefix('[')?.split_once("] ")?;
    if !duration(time) {
        return None;
    }
    let (counter, identity) = rest.strip_prefix('(')?.split_once(") ")?;
    let counter = if counter == "───" {
        Counter::Running
    } else {
        let (at, total) = counter.trim_start_matches(' ').split_once('/')?;
        Counter::Step(count(at)?, count(total)?)
    };
    nextest_identity(identity).then_some((counter, identity))
}

/// A reporter duration: `   0.006s`, `> 60.000s`, `>120.000s`.
fn duration(text: &str) -> bool {
    text.strip_prefix('>')
        .unwrap_or(text)
        .trim_start_matches(' ')
        .strip_suffix('s')
        .and_then(|number| number.split_once('.'))
        .is_some_and(|(whole, fraction)| {
            !whole.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && fraction.len() == 3
                && fraction.bytes().all(|b| b.is_ascii_digit())
        })
}

/// `[<time>] N tests run: P passed[ (<notes>)][, 0 failed][, S skipped]`: the
/// tests run and passed of a run with no failure.
fn summary(rest: &str) -> Option<(usize, usize)> {
    let (time, rest) = rest.strip_prefix('[')?.split_once("] ")?;
    if !duration(time) {
        return None;
    }
    let (run, rest) = rest.split_once(' ')?;
    let run = count(run)?;
    let rest = rest.strip_prefix(if run == 1 {
        "test run: "
    } else {
        "tests run: "
    })?;
    let (passed, mut rest) = rest.split_once(" passed")?;
    let passed = count(passed)?;
    if let Some(notes) = rest.strip_prefix(" (") {
        let (notes, tail) = notes.split_once(')')?;
        let plain = notes
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ' || b == b',');
        if !plain {
            return None;
        }
        rest = tail;
    }
    rest = rest.strip_prefix(", 0 failed").unwrap_or(rest);
    if let Some(skipped) = rest.strip_prefix(", ") {
        let (number, word) = skipped.split_once(' ')?;
        count(number)?;
        if word != "skipped" {
            return None;
        }
        rest = "";
    }
    rest.is_empty().then_some((run, passed))
}

/// The nextest identities the exec leg credits: terminal passes only, counted
/// `1..N` without gap or repeat, each once, every retried failure passed in
/// the end, one Summary of no failure, equal to the inventory's non-ignored set.
fn nextest_exec(lines: &[&str], expected: &BTreeSet<&str>) -> Result<usize, Refusal> {
    let mut passed = BTreeSet::new();
    let mut retried = BTreeSet::new();
    let mut total = None;
    let mut summaries = Vec::new();
    for line in lines {
        match record(line).map_err(|why| refusal("nextest", why))? {
            None | Some(Record::Slow) => {}
            Some(Record::Pass {
                at,
                total: of,
                identity,
            }) => {
                check(
                    *total.get_or_insert(of) == of,
                    "nextest",
                    format!("the reporter's total changes to {of}: {}", shown(line)),
                )?;
                check(
                    at == passed.len() + 1,
                    "nextest",
                    format!(
                        "the reporter counts {at}/{of} where {} was due",
                        passed.len() + 1
                    ),
                )?;
                check(
                    passed.insert(identity),
                    "nextest",
                    format!("{} passed twice", shown(identity)),
                )?;
                retried.remove(identity);
            }
            Some(Record::Retried(identity)) => {
                retried.insert(identity);
            }
            Some(Record::Summary(run, ok)) => summaries.push((run, ok)),
        }
    }
    if let Some(identity) = retried.first() {
        return fail(
            "nextest",
            format!("{} failed a try and never passed", shown(identity)),
        );
    }
    let [(run, ok)] = summaries.as_slice() else {
        return fail(
            "nextest",
            format!(
                "the exec leg holds {} Summary records, not one",
                summaries.len()
            ),
        );
    };
    let credited = passed.len();
    check(
        *run == credited && *ok == credited && total.is_none_or(|of| of == credited),
        "nextest",
        format!("the Summary counts {run} run and {ok} passed; the reporter credited {credited}"),
    )?;
    if let Some(missing) = expected.difference(&passed).next() {
        return fail(
            "nextest",
            format!("{} was listed but did not pass", shown(missing)),
        );
    }
    if let Some(extra) = passed.difference(expected).next() {
        return fail(
            "nextest",
            format!(
                "{} passed but is not a listed, non-ignored test",
                shown(extra)
            ),
        );
    }
    Ok(credited)
}

/// The doctest outcomes of the exec leg: `ok` exactly for the listed
/// non-ignored doctests, `ignored` exactly for the listed ignored ones, and one
/// unfiltered `test result: ok.` that agrees.
fn doctest_exec(
    lines: &[&str],
    all: &BTreeSet<&str>,
    ignored: &BTreeSet<&str>,
) -> Result<(usize, usize), Refusal> {
    let mut ok = BTreeSet::new();
    let mut skipped = BTreeSet::new();
    let mut results = Vec::new();
    for line in lines {
        if let Some(rest) = line.strip_prefix("test result: ") {
            let counts = doctest_result(rest).ok_or_else(|| {
                refusal(
                    "doctest",
                    format!("a test result that is not a whole pass: {}", shown(line)),
                )
            })?;
            results.push(counts);
        } else if let Some(rest) = line.strip_prefix("test ") {
            let Some((name, outcome)) = rest.rsplit_once(" ... ") else {
                return fail(
                    "doctest",
                    format!("a test line without an outcome: {}", shown(line)),
                );
            };
            let into = match outcome {
                "ok" => &mut ok,
                "ignored" => &mut skipped,
                _ => {
                    return fail(
                        "doctest",
                        format!("{} ended {}", shown(name), shown(outcome)),
                    );
                }
            };
            check(
                into.insert(name),
                "doctest",
                format!("{} ran twice", shown(name)),
            )?;
        }
    }
    let [(passed, ignored_count)] = results.as_slice() else {
        return fail(
            "doctest",
            format!(
                "the exec leg holds {} doctest results, not one",
                results.len()
            ),
        );
    };
    let expected: BTreeSet<&str> = all.difference(ignored).copied().collect();
    check(
        ok == expected,
        "doctest",
        "the doctests that passed are not the listed non-ignored ones",
    )?;
    check(
        skipped == *ignored,
        "doctest",
        "the doctests reported ignored are not the listed ignored ones",
    )?;
    check(
        *passed == ok.len() && *ignored_count == skipped.len(),
        "doctest",
        format!("the doctest result counts {passed} passed and {ignored_count} ignored"),
    )?;
    Ok((ok.len(), skipped.len()))
}

/// `ok. P passed; 0 failed; I ignored; 0 measured; 0 filtered out; finished in <t>s`.
fn doctest_result(rest: &str) -> Option<(usize, usize)> {
    let (passed, rest) = rest
        .strip_prefix("ok. ")?
        .split_once(" passed; 0 failed; ")?;
    let (ignored, time) = rest.split_once(" ignored; 0 measured; 0 filtered out; finished in ")?;
    let (whole, fraction) = time.strip_suffix('s')?.split_once('.')?;
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    (numeric(whole) && numeric(fraction)).then_some((count(passed)?, count(ignored)?))
}

/// What one `cluster_proof` command prints and how it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// 0 accepted, 1 refused, 2 a usage error.
    pub code: u8,
    /// The facts, on acceptance.
    pub stdout: String,
    /// The refusal or usage line.
    pub stderr: String,
}

/// The command line, without the program name.
const USAGE: &str = "usage: cluster_proof verify head=<40hex> tree=<40hex> job=<name> uid=<uuid> \
     ns=<label> placement=<64hex> now=<epoch> job1=<path> pods=<path> log=<path> pod2=<path> \
     job2=<path> receipt=<path>";

/// The keys of `verify`, each given once.
const ARGUMENTS: [&str; 13] = [
    "head",
    "tree",
    "job",
    "uid",
    "ns",
    "placement",
    "now",
    "job1",
    "pods",
    "log",
    "pod2",
    "job2",
    "receipt",
];

/// Run `cluster_proof verify …` with the production verdict: read the five
/// staged replies (regular files only, each within its cap), judge them, and
/// on acceptance publish the receipt (0600) at `receipt=`, which must not
/// exist yet, and print the facts.
#[must_use]
pub fn command(args: &[String]) -> Outcome {
    command_with(args, verify)
}

/// [`command`] with the verdict given: the seam its unit tests use.
fn command_with(
    args: &[String],
    decide: impl Fn(&Inputs<'_>) -> Result<Accepted, Refusal>,
) -> Outcome {
    let (values, now) = match arguments(args) {
        Ok(parsed) => parsed,
        Err(why) => {
            return Outcome {
                code: 2,
                stdout: String::new(),
                stderr: format!("cluster_proof: {why}\n{USAGE}\n"),
            };
        }
    };
    let [
        head,
        tree,
        job,
        uid,
        namespace,
        placement,
        _,
        job1_path,
        list_path,
        log_path,
        pod_path,
        job2_path,
        receipt,
    ] = values;
    let refused = |text: String| Outcome {
        code: 1,
        stdout: String::new(),
        stderr: format!("cluster-proof: refused: {text}\n"),
    };
    let mut read: [Vec<u8>; 5] = Default::default();
    for (slot, (name, path, cap)) in [
        ("job1", job1_path, JSON_CAP),
        ("pods", list_path, JSON_CAP),
        ("log", log_path, LOG_CAP),
        ("pod2", pod_path, JSON_CAP),
        ("job2", job2_path, JSON_CAP),
    ]
    .into_iter()
    .enumerate()
    {
        match read_input(path, cap) {
            Ok(bytes) => read[slot] = bytes,
            Err(why) => return refused(format!("input: {name}: {why}")),
        }
    }
    let [job1, pod_list, log, pod_doc, job2] = &read;
    let inputs = Inputs {
        head,
        tree,
        job,
        uid,
        namespace,
        placement,
        now,
        job1,
        pods: pod_list,
        log,
        pod2: pod_doc,
        job2,
    };
    match decide(&inputs) {
        Ok(accepted) => match store::publish_private(Path::new(receipt), &accepted.receipt) {
            Ok(()) => Outcome {
                code: 0,
                stdout: accepted.facts,
                stderr: String::new(),
            },
            Err(why) => refused(format!(
                "input: the receipt cannot be written to {receipt}: {why}"
            )),
        },
        Err(refusal) => refused(refusal.to_string()),
    }
}

/// The thirteen values in [`ARGUMENTS`] order and the epoch, or why the
/// command line is not `verify` with each key once.
fn arguments(args: &[String]) -> Result<([&str; 13], i64), String> {
    let [verb, rest @ ..] = args else {
        return Err("no verb".to_owned());
    };
    if verb != "verify" {
        return Err(format!("unknown verb {}", shown(verb)));
    }
    let mut found: [Option<&str>; 13] = [None; 13];
    for arg in rest {
        let Some((key, value)) = arg.split_once('=') else {
            return Err(format!("{} is not key=value", shown(arg)));
        };
        let Some(slot) = ARGUMENTS.iter().position(|name| *name == key) else {
            return Err(format!("unknown key {}", shown(key)));
        };
        if found[slot].replace(value).is_some() {
            return Err(format!("{key} is given twice"));
        }
    }
    let mut values = [""; 13];
    for (slot, name) in ARGUMENTS.iter().enumerate() {
        values[slot] = found[slot]
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("{name} is missing"))?;
    }
    let [head, tree, _, _, _, placement, now, .., receipt] = values;
    if !lower_hex(head, 40) || !lower_hex(tree, 40) || !lower_hex(placement, 64) {
        return Err("head and tree take 40, placement 64 lowercase hex digits".to_owned());
    }
    let Some(now) = count(now).and_then(|n| i64::try_from(n).ok()) else {
        return Err("now takes epoch seconds".to_owned());
    };
    if !matches!(
        store::source_presence(Path::new(receipt)),
        SourcePresence::Absent
    ) {
        return Err(format!("receipt={receipt} already exists"));
    }
    Ok((values, now))
}

fn read_input(path: &str, cap: usize) -> Result<Vec<u8>, String> {
    let limit = u64::try_from(cap).unwrap_or(u64::MAX);
    match store::read_capped(Path::new(path), limit) {
        Ok(SourceRead::Ready(bytes)) => Ok(bytes),
        Ok(SourceRead::Absent) => Err(format!("{path} does not exist")),
        Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => Err(why),
        Err(_) => Err(format!("larger than {cap} bytes")),
    }
}

#[cfg(test)]
mod tests;
