//! A merge-gate proof and a cluster proof refuse a Mac subset that needed repeats of a test, and
//! the refusal names its reason in words also when the path of the Mac receipt is unknown.
//!
//! The path is unknown when no main checkout is found: `mac_receipt_path` returns before it sets
//! `mac_receipt_file`. The fixture is a checkout whose git directory lies elsewhere and is not
//! named `.git`, so the lookup finds no main checkout.
//!
//! The functions are the justfile's own `RECEIPT`, `PROOF` and `MAC_RECEIPT` text, run in bash in
//! the order `release-proof` runs them after a fresh Mac subset: `mac_receipt_reuse` finds no
//! receipt, the subset runs, and `mac_repeats_ok` judges its repeats. The cluster route cannot
//! reach this with no main checkout through the recipe, because `cluster_pins` refuses first with
//! `not inside a git checkout`; the shared function is the one the cluster refusal runs in.

use std::path::Path;

use super::{justfile_variable, read, root, run_in, run_in_env};
use crate::cli::OwnedScratch;

/// Two repeated tests, separated as a receipt separates them.
const REPEATED: &str = "ae::it boundary::alpha;ae::it boundary::mac";
const REPEATED_TEXT: &str = "ae::it boundary::alpha, ae::it boundary::mac";

/// The tail of `release-proof` after a fresh Mac subset, without the recipe around it.
const DRIVER: &str = r#"set -euo pipefail
blocks=$1 proof=$2 mac_repeated=$3
source "$blocks"
head="$(git rev-parse HEAD)"
tree="$(git rev-parse 'HEAD^{tree}')"
reply_dir="$(mktemp -d)"
trap 'rm -rf "$reply_dir"' EXIT
mac_reused=no
if mac_receipt_reuse; then
    echo "driver: a Mac receipt matched" >&2
    exit 90
fi
mac_repeats_ok
echo "driver: no refusal" >&2
exit 91
"#;

/// The blocks of the justfile in the order a recipe includes them.
fn blocks() -> String {
    let justfile = read(&root().join("justfile"));
    ["RECEIPT", "RECEIPT_INVENTORY", "PROOF", "MAC_RECEIPT"]
        .iter()
        .map(|name| {
            let text = justfile_variable(&justfile, name);
            assert!(!text.is_empty(), "the justfile defines {name}");
            text
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A checkout with one empty commit. `elsewhere` puts its git directory outside it under a name
/// that is not `.git`, so no main checkout can be found from it.
fn checkout(scratch: &OwnedScratch, elsewhere: bool) -> std::path::PathBuf {
    let repo = scratch.join("repo");
    assert!(std::fs::create_dir_all(&repo).is_ok(), "a checkout");
    assert!(
        std::fs::create_dir_all(scratch.join("io")).is_ok(),
        "captures"
    );
    let git_dir = scratch.join("git-elsewhere");
    let git_dir = git_dir.to_str().unwrap_or_default();
    let mut init = vec!["init", "-q", "-b", "main"];
    if elsewhere {
        init.extend(["--separate-git-dir", git_dir]);
    }
    init.push(".");
    for words in [
        init,
        vec![
            "-c",
            "user.email=macrepeat@example.invalid",
            "-c",
            "user.name=Macrepeat",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    ] {
        let (code, _, err) = run_in(scratch, &repo, "git", &words);
        assert_eq!(code, 0, "git {words:?} must succeed: {err}");
    }
    repo
}

/// `(code, stdout, stderr)` of the driver for `proof` in `repo`.
fn drive(scratch: &OwnedScratch, repo: &Path, proof: &str) -> (i32, String, String) {
    let file = scratch.join("blocks.sh");
    assert!(std::fs::write(&file, blocks()).is_ok(), "the blocks file");
    run_in_env(
        scratch,
        repo,
        "bash",
        &[
            "-c",
            DRIVER,
            "driver",
            file.to_str().unwrap_or_default(),
            proof,
            REPEATED,
        ],
        &[],
    )
}

/// The refusal line of `proof`, with the Mac receipt to remove when its path is known.
fn refusal(proof: &str, receipt: Option<&Path>) -> String {
    let (what, advice) = if proof == "merge" {
        (
            "a merge-gate proof",
            "run a whole just test on the hp for this commit, or the Mac subset again",
        )
    } else {
        ("a cluster proof", "run the Mac subset again")
    };
    let named = receipt.map_or_else(String::new, |path| {
        format!(" after removing {}", path.display())
    });
    format!(
        "release-proof: refused: {what} needs a Mac subset without repeated tests, and this one repeated {REPEATED_TEXT}: {advice}{named}"
    )
}

/// The proof refuses the repeats with exactly `line`, after the Mac receipt lookup said `missed`.
fn assert_refused((code, out, err): &(i32, String, String), missed: &str, line: &str) {
    assert_eq!(*code, 1, "{out}{err}");
    assert!(
        out.lines().any(|seen| seen
            == format!("release-proof: no Mac boundary subset receipt matches ({missed})")),
        "the lookup of the Mac receipt did not miss as the fixture means: {out}{err}"
    );
    assert!(
        !err.contains("unbound variable"),
        "a refusal is a sentence, not a shell error: {out}{err}"
    );
    assert!(
        err.lines().any(|seen| seen == line),
        "the refusal line is not there: {line}\n{out}{err}"
    );
}

#[test]
fn a_merge_proof_refuses_the_repeats_of_a_fresh_mac_subset_when_no_main_checkout_is_found() {
    let scratch = OwnedScratch::root("gate", "macrep.merge");
    let repo = checkout(&scratch, true);
    assert_refused(
        &drive(&scratch, &repo, "merge"),
        "cannot find the main checkout",
        &refusal("merge", None),
    );
}

#[test]
fn a_cluster_proof_refuses_the_repeats_of_a_fresh_mac_subset_when_no_main_checkout_is_found() {
    let scratch = OwnedScratch::root("gate", "macrep.cluster");
    let repo = checkout(&scratch, true);
    assert_refused(
        &drive(&scratch, &repo, "cluster"),
        "cannot find the main checkout",
        &refusal("cluster", None),
    );
}

#[test]
fn both_proofs_name_the_mac_receipt_to_remove_when_the_main_checkout_is_found() {
    let scratch = OwnedScratch::root("gate", "macrep.known");
    let repo = checkout(&scratch, false);
    let (code, tree, err) = run_in(&scratch, &repo, "git", &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(code, 0, "{err}");
    let top = std::fs::canonicalize(&repo).unwrap_or_else(|why| panic!("the checkout: {why}"));
    let receipt = top.join(format!(".local/gate-receipts/macos-{}", tree.trim()));
    for proof in ["merge", "cluster"] {
        assert_refused(
            &drive(&scratch, &repo, proof),
            "missing",
            &refusal(proof, Some(receipt.as_path())),
        );
    }
}
