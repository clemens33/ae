//! Shared data for the independent verifier and recipe acceptance tests.
use ae::json::{Value, parse};

const JOB_JSON: &str = include_str!("cluster_proof_fixtures/job.json");
const POD_JSON: &str = include_str!("cluster_proof_fixtures/pod.json");

pub(crate) const JOB: &str = "ae-0123456789abcdef-1";
pub(crate) const POD: &str = "ae-0123456789abcdef-1-abcde";
pub(crate) const JOB_UID: &str = "01234567-89ab-4cde-8123-456789abcdef";
pub(crate) const POD_UID: &str = "fedcba98-7654-4abc-8765-43210fedcba9";
pub(crate) const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(crate) const TREE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(crate) const NS: &str = "proof-fixture";
pub(crate) const IMAGE_ID: &str = "docker.io/library/rust@sha256:408fe88047cef61a2087653b0c5255fa51c0f2d6d94ddedd7a2562a9b91a46f6";
pub(crate) const PLACEMENT: &str =
    "ed2e4ce60d63e81619b7a466685c840d514c68dc22f24821b33ab6aa52afcd88";
const WRAPPER_PIN: &str = "74384475d33369e7a8a486f65d50b27999449b5b165805c1e9f27791847c59be";
const BUILD_PIN: &str = "c23c231ffcc998adc3e9ddce21acc2ac0a49acfdbf6653aa6fbff623825d5eb1";
const NOW: i64 = 1_797_337_860;

pub(crate) fn digest(bytes: &[u8]) -> String {
    ae::install::sha256_hex(bytes)
}

pub(crate) trait ValuePath {
    fn at(&self, path: &[&str]) -> &Value;
}

impl ValuePath for Value {
    fn at(&self, path: &[&str]) -> &Value {
        let mut current = self;
        for key in path {
            current = match current {
                Value::Arr(values) => &values[key.parse::<usize>().expect("array index")],
                _ => current
                    .get(key)
                    .unwrap_or_else(|| panic!("missing fixture key {key}")),
            };
        }
        current
    }
}

pub(crate) fn update(current: &mut Value, path: &[&str], value: Option<Value>) {
    let (key, tail) = path.split_first().expect("nonempty fixture path");
    match current {
        Value::Arr(items) => {
            let at = key.parse::<usize>().expect("array index");
            if tail.is_empty() {
                match value {
                    Some(new) if at == items.len() => items.push(new),
                    Some(new) => items[at] = new,
                    None => {
                        items.remove(at);
                    }
                }
            } else {
                update(&mut items[at], tail, value);
            }
        }
        Value::Obj(fields) => {
            let position = fields.iter().position(|(name, _)| name.as_str() == *key);
            if tail.is_empty() {
                match (position, value) {
                    (Some(at), Some(new)) => fields[at].1 = new,
                    (None, Some(new)) => fields.push(((*key).into(), new)),
                    (Some(at), None) => {
                        fields.remove(at);
                    }
                    (None, None) => panic!("missing fixture key {key}"),
                }
            } else {
                update(
                    &mut fields[position.expect("fixture object key")].1,
                    tail,
                    value,
                );
            }
        }
        _ => panic!("fixture path traverses a scalar: {path:?}"),
    }
}

pub(crate) fn terminated(key: &str) -> [&str; 6] {
    [
        "status",
        "containerStatuses",
        "0",
        "state",
        "terminated",
        key,
    ]
}

#[derive(Clone)]
pub(crate) struct Fixture {
    pub(crate) job1: Value,
    pub(crate) job2: Value,
    pub(crate) list: Value,
    pub(crate) pod2: Value,
    pub(crate) log: Vec<u8>,
    pub(crate) placement: String,
    pub(crate) receipt: String,
}

impl Fixture {
    pub(crate) fn new(log: &str) -> Self {
        let job1 = parse(JOB_JSON).expect("sanitized Job fixture");
        let pod2 = parse(POD_JSON).expect("sanitized Pod fixture");
        let list = Value::obj([
            ("apiVersion", Value::str("v1")),
            ("items", Value::Arr(vec![pod2.clone()])),
            ("kind", Value::str("List")),
            (
                "metadata",
                Value::obj([("resourceVersion", Value::str(""))]),
            ),
        ]);
        let receipt = format!(
            "version=1\ntree={TREE}\nhead={HEAD}\nlock_hash={}\ntoolchain_pin={}\n\
             rustc=rustc 1.97.1\nnextest=cargo-nextest 0.9.151\ntmux=tmux 3.7b\n\
             harness=claude=1;codex=1;gemini=1;agy=1;grok=1;muse=1;opencode=1\n\
             inventory={}\ninventory_count=33\nscratch=/tmp/proof-fixture\n\
             host={POD}\ntime=2026-12-15T12:29:59Z\n",
            "1".repeat(64),
            "2".repeat(64),
            "3".repeat(64)
        );
        let mut fixture = Self {
            job2: job1.clone(),
            job1,
            list,
            pod2,
            log: log.as_bytes().to_vec(),
            placement: PLACEMENT.into(),
            receipt,
        };
        fixture.bind_receipt();
        fixture
    }

    pub(crate) fn verify(&self) -> Result<(Vec<u8>, String), String> {
        self.verify_first_job(self.job1.render().as_bytes())
    }

    pub(crate) fn verify_first_job(&self, job1: &[u8]) -> Result<(Vec<u8>, String), String> {
        use super::super::cluster_proof::Inputs;
        let pod_list = self.list.render();
        let pod_doc = self.pod2.render();
        let job2 = self.job2.render();
        let inputs = Inputs {
            head: HEAD,
            tree: TREE,
            job: JOB,
            uid: JOB_UID,
            namespace: NS,
            placement: &self.placement,
            now: NOW,
            job1,
            pods: pod_list.as_bytes(),
            log: &self.log,
            pod2: pod_doc.as_bytes(),
            job2: job2.as_bytes(),
        };
        verify_wire(&inputs)
    }

    pub(crate) fn retarget(&mut self, head: &str, tree: &str, receipt: String) {
        self.jobs(
            &["metadata", "annotations", "ae.dev/head"],
            Some(Value::str(head)),
        );
        self.jobs(
            &["metadata", "annotations", "ae.dev/tree"],
            Some(Value::str(tree)),
        );
        self.jobs(
            &["metadata", "labels", "ae.dev/tree"],
            Some(Value::str(tree)),
        );
        self.workload(&["containers", "0", "args", "3"], Some(Value::str(head)));
        self.workload(&["containers", "0", "args", "4"], Some(Value::str(tree)));
        let stamp = receipt
            .lines()
            .find_map(|line| line.strip_prefix("time="))
            .expect("receipt time");
        self.jobs(&["status", "startTime"], Some(Value::str(stamp)));
        self.pods(&terminated("startedAt"), Some(Value::str(stamp)));
        self.pods(&terminated("finishedAt"), Some(Value::str(stamp)));
        self.jobs(&["status", "completionTime"], Some(Value::str(stamp)));
        self.receipt = receipt;
        self.bind_receipt();
    }

    pub(crate) fn jobs(&mut self, path: &[&str], value: Option<Value>) {
        update(&mut self.job1, path, value.clone());
        update(&mut self.job2, path, value);
    }

    pub(crate) fn pods(&mut self, path: &[&str], value: Option<Value>) {
        update(&mut self.pod2, path, value.clone());
        let mut listed = vec!["items", "0"];
        listed.extend_from_slice(path);
        update(&mut self.list, &listed, value);
    }

    pub(crate) fn workload(&mut self, path: &[&str], value: Option<Value>) {
        let mut job_path = vec!["spec", "template", "spec"];
        job_path.extend_from_slice(path);
        let mut pod_path = vec!["spec"];
        pod_path.extend_from_slice(path);
        self.jobs(&job_path, value.clone());
        self.pods(&pod_path, value);
    }

    pub(crate) fn set_message(&mut self, message: &str) {
        self.pods(&terminated("message"), Some(Value::str(message)));
    }

    pub(crate) fn message(&self) -> &str {
        self.pod2
            .at(&terminated("message"))
            .as_str()
            .expect("message")
    }

    pub(crate) fn node_name(&self) -> &str {
        self.pod2
            .at(&["spec", "nodeName"])
            .as_str()
            .expect("node name")
    }

    pub(crate) fn no_receipt(&mut self, status: u8) {
        self.set_message(&format!(
            "ae-cluster-proof v1\nexit={status}\nlog_sha256={}\nreceipt_sha256=absent\n",
            digest(&self.log)
        ));
    }

    pub(crate) fn bind_receipt(&mut self) {
        self.set_message(&format!(
            "ae-cluster-proof v1\nexit=0\nlog_sha256={}\nreceipt_sha256={}\n{}",
            digest(&self.log),
            digest(self.receipt.as_bytes()),
            self.receipt
        ));
    }

    pub(crate) fn set_receipt_time(&mut self, timestamp: &str) {
        self.receipt = self.receipt.replacen("2026-12-15T12:29:59Z", timestamp, 1);
        self.bind_receipt();
    }
}

pub(crate) fn verify_wire(
    inputs: &super::super::cluster_proof::Inputs<'_>,
) -> Result<(Vec<u8>, String), String> {
    super::super::cluster_proof::verify_with_script_digests(inputs, WRAPPER_PIN, BUILD_PIN)
}
