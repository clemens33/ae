#![no_main]

use libfuzzer_sys::fuzz_target;

// The cluster proof verifier judges five Kubernetes API replies that
// `release-proof cluster=` fetched live: hostile bytes from a remote API, and
// the release decision rests on them. The input splits at its first four 0xff
// bytes, which no UTF-8 reply holds, into the first Job read, the Pod list, the
// container log, the Pod read and the second Job read. The identities, the
// placement digest and the two script pins are the acceptance fixture's, so the
// replies-fixture seed passes every step (gate::cluster_proof proves it) and a
// mutation of it can reach each one. A refusal names one of the verifier's
// tokens; an acceptance carries an LF-ended receipt and the eleven fact lines.
// The production entry, whose pins are not recorded yet, judges the same bytes
// without panicking.
fuzz_target!(|data: &[u8]| {
    use ae::cluster_proof::{Inputs, verify, verify_with_pins};
    const WRAPPER: &str = "74384475d33369e7a8a486f65d50b27999449b5b165805c1e9f27791847c59be";
    const BUILD: &str = "c23c231ffcc998adc3e9ddce21acc2ac0a49acfdbf6653aa6fbff623825d5eb1";
    const TOKENS: [&str; 15] = [
        "input",
        "json",
        "job",
        "pods",
        "pod",
        "workload",
        "placement",
        "image",
        "time",
        "message",
        "receipt",
        "log",
        "frame",
        "nextest",
        "doctest",
    ];
    let mut parts = data.splitn(5, |byte| *byte == 0xff);
    let mut next = || parts.next().unwrap_or_default();
    let (job1, pods, log, pod2, job2) = (next(), next(), next(), next(), next());
    let inputs = Inputs {
        head: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        tree: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        job: "ae-0123456789abcdef-1",
        uid: "01234567-89ab-4cde-8123-456789abcdef",
        namespace: "proof-fixture",
        placement: "ed2e4ce60d63e81619b7a466685c840d514c68dc22f24821b33ab6aa52afcd88",
        now: 1_797_337_860,
        job1,
        pods,
        log,
        pod2,
        job2,
    };
    match verify_with_pins(&inputs, WRAPPER, BUILD) {
        Ok(accepted) => {
            assert!(accepted.facts.starts_with("verdict=pass\n"));
            assert_eq!(accepted.facts.lines().count(), 11);
            assert!(accepted.receipt.ends_with(b"\n"));
        }
        Err(refusal) => assert!(TOKENS.contains(&refusal.token), "{refusal}"),
    }
    let _ = std::hint::black_box(verify(&inputs));
});
