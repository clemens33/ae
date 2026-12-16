//! The adapter the frozen cluster-proof acceptance modules call. The verifier
//! itself is `ae::cluster_proof`; this file only maps its verdict to the
//! frozen shape: the receipt and facts, or `<token>: <text>`.

pub(crate) use ae::cluster_proof::Inputs;

/// The production verifier with the test script pins.
pub(crate) fn verify_with_script_digests(
    inputs: &Inputs<'_>,
    wrapper_pin: &str,
    build_pin: &str,
) -> Result<(Vec<u8>, String), String> {
    ae::cluster_proof::verify_with_pins(inputs, wrapper_pin, build_pin)
        .map(|accepted| (accepted.receipt, accepted.facts))
        .map_err(|refusal| refusal.to_string())
}

/// The production entry carries no script digest until the reviewed template's
/// are recorded: it refuses the very replies the test pins accept, and it
/// refuses them at the scripts, not before.
#[test]
fn the_production_pins_refuse_until_the_template_digests_are_recorded() {
    use super::cluster_proof_spec::fixture::{Fixture, HEAD, JOB, JOB_UID, NS, TREE};
    let fixture = Fixture::new(include_str!("cluster_proof_fixtures/cluster_proof_run.txt"));
    assert!(fixture.verify().is_ok(), "the test pins accept the fixture");
    let (job1, pod_list, pod_doc, job2) = (
        fixture.job1.render(),
        fixture.list.render(),
        fixture.pod2.render(),
        fixture.job2.render(),
    );
    let inputs = Inputs {
        head: HEAD,
        tree: TREE,
        job: JOB,
        uid: JOB_UID,
        namespace: NS,
        placement: &fixture.placement,
        now: 1_797_337_860,
        job1: job1.as_bytes(),
        pods: pod_list.as_bytes(),
        log: &fixture.log,
        pod2: pod_doc.as_bytes(),
        job2: job2.as_bytes(),
    };
    match ae::cluster_proof::verify(&inputs) {
        Ok(accepted) => panic!("production pins accepted: {}", accepted.facts),
        Err(refusal) => {
            assert_eq!(refusal.token, "workload", "{refusal}");
            assert!(refusal.text.contains("wrapper script"), "{refusal}");
        }
    }
}

/// The fuzz target's replies seed passes every step of the verifier under the
/// identities, placement digest and script pins the target passes, so a
/// mutation of it can reach each step, the log parser included. The values
/// below are the ones in `fuzz/fuzz_targets/cluster_proof.rs`.
#[test]
fn the_fuzz_replies_seed_passes_every_step_of_the_verifier() {
    use super::cluster_proof_spec::fixture::{HEAD, JOB, JOB_UID, NS, PLACEMENT, TREE};
    const SEED: &[u8] = include_bytes!("../../../fuzz/seeds/cluster_proof/replies-fixture");
    const WRAPPER: &str = "74384475d33369e7a8a486f65d50b27999449b5b165805c1e9f27791847c59be";
    const BUILD: &str = "c23c231ffcc998adc3e9ddce21acc2ac0a49acfdbf6653aa6fbff623825d5eb1";
    let replies: Vec<&[u8]> = SEED.splitn(5, |byte| *byte == 0xff).collect();
    let [job1, pod_list, log, pod_doc, job2] = replies.as_slice() else {
        panic!("the seed holds {} replies, not five", replies.len());
    };
    let inputs = Inputs {
        head: HEAD,
        tree: TREE,
        job: JOB,
        uid: JOB_UID,
        namespace: NS,
        placement: PLACEMENT,
        now: 1_797_337_860,
        job1,
        pods: pod_list,
        log,
        pod2: pod_doc,
        job2,
    };
    match ae::cluster_proof::verify_with_pins(&inputs, WRAPPER, BUILD) {
        Ok(accepted) => assert!(
            accepted.facts.starts_with("verdict=pass\n"),
            "{}",
            accepted.facts
        ),
        Err(refusal) => panic!("the replies seed stops at {refusal}"),
    }
}
