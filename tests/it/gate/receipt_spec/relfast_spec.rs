//! D37 acceptance. Run the real recipes, Git history, and receipt reads/writes.
//! The SSH substitute executes the product command against a private hp root.
//! The selector and cargo substitutes supply external results without compiling.
use super::*;
use std::fmt::Write as _;

#[path = "relfast_cluster_spec.rs"]
mod relfast_cluster_spec;

const SELECTOR: &str = "version 1\nverdict subset\nowner doors\nowner floor\nowner gate\ndoctests no\ncheck no\ncounter 4 7\nfilterset kind(lib) | kind(bin) | (binary_id(ae::it) & test(/^(doors|floor|gate)::/))\nend\n";
const WHOLE_SELECTOR: &str =
    "version 1\nverdict whole\nreason build-input Cargo.lock\ndoctests yes\ncheck no\nend\n";
const PATHS: [&str; 6] = [
    "CHANGELOG.md",
    "Cargo.lock",
    "Cargo.toml",
    "README.md",
    "docs/index.md",
    "fuzz/Cargo.lock",
];

struct FastFixture {
    proof: ProofFixture,
    base_head: String,
    base_tree: String,
    hp_receipts: PathBuf,
    whole: String,
}

fn set_version(root: &Path, prior: &str, version: &str) {
    for path in &PATHS[1..] {
        let file = root.join(path);
        let before = read(&file);
        let after = if matches!(*path, "README.md" | "docs/index.md") {
            let badge = before
                .lines()
                .find(|line| line.starts_with("[![Release: "))
                .expect("release badge");
            let badge_version = badge
                .strip_prefix("[![Release: ")
                .and_then(|value| value.split_once(']'))
                .expect("badge version")
                .0;
            before.replacen(badge, &badge.replace(badge_version, version), 1)
        } else {
            before.replace(prior, version)
        };
        assert_ne!(after, before, "{path} must carry the previous version");
        spec_put(&file, &after);
    }
}

impl FastFixture {
    fn new(tag: &str) -> Self {
        // The fixture path becomes part of the bounded macOS Unix socket path.
        let mut proof = ProofFixture::new(&format!("r{tag}"));
        let old = &proof.old;
        let hp = old.base.join("hp");
        let hp_receipts = hp.join(".local/gate-receipts");

        spec_install(
            &old.bin().join("ssh"),
            r#"#!/bin/sh
while [ "$#" -gt 0 ] && [ "$1" != -- ]; do shift; done
[ "$#" -gt 2 ] && [ "$2" = spec@hp.invalid ] || exit 95
shift 2
export AE_SPEC_HOST=hp-spec
if [ "$#" -eq 1 ]; then exec /bin/sh -c "$1"; fi
exec "$@"
"#,
        );
        let previous_cargo = old.bin().join("cargo-proof");
        std::fs::rename(old.bin().join("cargo"), &previous_cargo).expect("retain cargo fixture");
        spec_install(
            &old.bin().join("cargo"),
            r#"#!/bin/sh
case "$1:$2" in
run:*)
    cat >/dev/null
    cat "$HOME/selector"
    exit 0
    ;;
nextest:run)
    if [ "${AE_FAST_MOVE:-}" = yes ]; then
        git commit --allow-empty -qm 'move HEAD during test'
    fi
    ;;
esac
exec "$(dirname "$0")/cargo-proof" "$@"
"#,
        );
        spec_put(&old.base.join("selector"), SELECTOR);
        proof.env.retain(|(key, _)| key != "AE_RELEASE_HP_ROOT");
        proof.env.push((
            "AE_RELEASE_HP_ROOT".into(),
            hp.to_str().expect("private hp path").into(),
        ));
        let mut fixture = Self {
            proof,
            base_head: String::new(),
            base_tree: String::new(),
            hp_receipts,
            whole: String::new(),
        };
        set_version(&fixture.proof.old.tree, "0.0.0", "2026.11.100");
        (fixture.base_head, fixture.base_tree) = fixture.commit("fixture whole-green base");
        let old = &fixture.proof.old;
        let shared = fixture.proof.env_refs(&[("AE_SPEC_HOST", "hp-spec")]);
        green_gate(old, &shared);
        fixture.whole = old.receipt(&fixture.base_tree).expect("real whole writer");
        fixture.put_whole(&fixture.base_tree, fixture.base_whole());
        fixture
    }

    fn git(&self, args: &[&str]) -> String {
        let (code, out, err) = self.proof.old.git(args);
        assert_eq!(code, 0, "git {args:?}: {out}{err}");
        out.trim().to_owned()
    }

    fn commit(&self, message: &str) -> (String, String) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
        self.proof.old.tree_head()
    }

    fn change(&self, value: &str) -> (String, String) {
        spec_put(&self.proof.old.tree.join("fixture-change.md"), value);
        self.commit(value)
    }

    fn put_whole(&self, tree: &str, body: &str) {
        spec_put(&self.hp_receipts.join(tree), body);
    }

    fn base_whole(&self) -> &str {
        &self.whole
    }

    fn whole(&self, head: &str, tree: &str) {
        let whole = replace_field(self.base_whole(), "head", head);
        self.put_whole(tree, &replace_field(&whole, "tree", tree));
    }

    fn affected(&self, base: &str, extra: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        let base = format!("base={base}");
        let args: Vec<&str> = std::iter::once(base.as_str())
            .chain(extra.iter().copied())
            .collect();
        self.proof.run("test-affected", &args, env)
    }

    fn put_affected(&self, tree: &str, body: &str) {
        spec_put(&self.hp_receipts.join(format!("merge-{tree}")), body);
    }

    fn merge_receipt(&self, head: &str, tree: &str, base_head: &str, base_tree: &str) -> String {
        let mut body = format!(
            "kind=merge-gate\nversion=1\ntree={tree}\nhead={head}\nbase={base_head}\nbase_tree={base_tree}\nverdict=subset\nselected=3\nnot_selected=4\n"
        );
        let lock_hash = spec_sha256(&self.proof.old.tree.join("Cargo.lock"));
        writeln!(body, "lock_hash={lock_hash}").expect("String formatting");
        for key in ["toolchain_pin", "rustc", "nextest", "host", "time"] {
            let row = self
                .base_whole()
                .lines()
                .find(|line| {
                    line.split_once('=')
                        .is_some_and(|(actual, _)| actual == key)
                })
                .expect("whole receipt supplies the shared fact");
            body.push_str(row);
            body.push('\n');
        }
        body
    }

    fn matching(&self, head: &str, tree: &str) -> String {
        let body = self.merge_receipt(head, tree, &self.base_head, &self.base_tree);
        self.put_affected(tree, &body);
        body
    }

    fn matching_whole(&self, head: &str, tree: &str) {
        let body = self
            .merge_receipt(head, tree, &self.base_head, &self.base_tree)
            .replace(
                "verdict=subset\nselected=3\nnot_selected=4",
                "verdict=whole\nselected=all\nnot_selected=0",
            );
        self.put_affected(tree, &body);
    }

    fn prove(&self, args: &[&str]) -> (i32, String) {
        self.proof.clear_trace();
        let (code, out, err) = self.proof.run("release-proof", args, &[]);
        (code, format!("{out}{err}"))
    }

    fn accepted(&self, base: &str) -> String {
        self.accepted_gap(base, "not selected: 4 of 7")
    }

    fn accepted_gap(&self, base: &str, gap: &str) -> String {
        let (code, log) = self.prove(&[]);
        assert_eq!(code, 0, "{log}");
        assert_eq!(
            log.lines()
                .filter(|line| line.contains(base)
                    && line.contains("whole receipt age")
                    && line.contains(gap))
                .count(),
            1,
            "one gap line must identify the base, its receipt age and the test counts: {log}"
        );
        assert!(
            self.proof.trace("next-args").lines().any(|arg| arg == "-E")
                || log.contains("skipping just test-macos"),
            "B must still prove the Mac subset: {log}"
        );
        log
    }

    fn refused(&self, case: &str) {
        let (code, log) = self.prove(&[]);
        assert_ne!(code, 0, "{case}: {log}");
        assert!(log.contains("release-proof: refused:"), "{case}: {log}");
        assert!(
            self.proof.trace("next-args").is_empty(),
            "{case}: an invalid hp proof must not start the Mac subset: {log}"
        );
    }

    fn bump(&self, number: u16, marker: Option<&str>, extra_path: bool) -> (String, String) {
        let version = format!("2026.11.{number}");
        let old = &self.proof.old;
        let prior = read(&old.tree.join("Cargo.toml"))
            .lines()
            .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
            .expect("fixture manifest version")
            .to_owned();
        set_version(&old.tree, &prior, &version);
        let changelog = old.tree.join("CHANGELOG.md");
        let previous = std::fs::read_to_string(&changelog).unwrap_or_default();
        let marker = marker.map_or_else(String::new, |line| format!("{line}\n"));
        spec_put(
            &changelog,
            &format!("## [v{version}] - 2026-11-28\n{marker}- Fixture release.\n\n{previous}"),
        );
        if extra_path {
            spec_put(&old.tree.join("fixture-stray.md"), "outside the six paths");
        }
        self.commit(&format!("chore(release): v{version}"))
    }
}

#[test]
fn multiple_ordinary_commits_are_one_fast_release() {
    let fixture = FastFixture::new("or");
    fixture.change("frozen tests");
    let (head, tree) = fixture.change("implementation");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
}

#[test]
fn exact_whole_proof_wins_over_a_valid_merge_gate_receipt() {
    let fixture = FastFixture::new("wf");
    let (head, tree) = fixture.change("candidate");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    fixture.whole(&head, &tree);
    let (code, log) = fixture.prove(&[]);
    assert_eq!(code, 0, "{log}");
    assert!(log.contains("ran the whole suite green"), "{log}");
    assert!(!log.contains("not selected: 4 of 7"), "{log}");
    fixture.put_whole(&tree, "invalid whole receipt\n");
    fixture.refused("an extant malformed exact whole receipt cannot be bypassed");
}

#[test]
fn a_stale_whole_base_receipt_cannot_vouch_for_the_delta() {
    let fixture = FastFixture::new("sb");
    let (head, tree) = fixture.change("candidate");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    let stamp = fixture
        .base_whole()
        .lines()
        .find_map(|line| line.strip_prefix("time="))
        .expect("fresh whole receipt stamp");
    let stale = stamp_secs(stamp).expect("valid stamp") - MAX_AGE_SECS - 60;
    fixture.put_whole(
        &fixture.base_tree,
        &replace_field(fixture.base_whole(), "time", &secs_to_stamp(stale)),
    );
    fixture.refused("stale whole base");
}

#[test]
fn whole_proof_must_name_the_bases_committed_build_inputs() {
    let fixture = FastFixture::new("bi");
    let (head, tree) = fixture.change("candidate");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    for key in ["lock_hash", "toolchain_pin"] {
        fixture.put_whole(
            &fixture.base_tree,
            &replace_field(fixture.base_whole(), key, &"d".repeat(64)),
        );
        fixture.refused(key);
    }
}

#[test]
fn a_whole_receipt_from_a_sibling_branch_cannot_vouch_for_the_delta() {
    let fixture = FastFixture::new("si");
    let (head, tree) = fixture.change("candidate");
    let original = fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    fixture.git(&["checkout", "-qb", "side", &fixture.base_head]);
    let (side_head, side_tree) = fixture.change("sibling");
    fixture.whole(&side_head, &side_tree);
    fixture.git(&["checkout", "-q", "main"]);
    let forged_base = replace_field(&original, "base", &side_head);
    fixture.put_affected(&tree, &replace_field(&forged_base, "base_tree", &side_tree));
    fixture.refused("base is a real commit with a fresh whole receipt, on a sibling branch");
}

#[test]
fn a_valid_older_whole_base_cannot_displace_a_newer_valid_whole_base() {
    let fixture = FastFixture::new("ne");
    let (middle_head, middle_tree) = fixture.change("newer whole base");
    let (head, tree) = fixture.change("candidate");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    fixture.whole(&middle_head, &middle_tree);
    fixture.refused("a later ancestor already has valid whole proof");
    let newer = fixture.merge_receipt(&head, &tree, &middle_head, &middle_tree);
    fixture.put_affected(&tree, &newer);
    fixture.accepted(&middle_head);
    fixture.put_whole(&middle_tree, "invalid whole receipt\n");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
}

#[test]
fn the_merge_receipt_must_name_both_commit_and_tree() {
    let fixture = FastFixture::new("id");
    let (head, tree) = fixture.change("candidate");
    let body = fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    for (key, wrong) in [
        ("tree", fixture.base_tree.as_str()),
        ("head", fixture.base_head.as_str()),
        ("base_tree", tree.as_str()),
    ] {
        fixture.put_affected(&tree, &replace_field(&body, key, wrong));
        fixture.refused(key);
    }
}

#[test]
fn the_merge_receipt_must_match_the_candidate_build_facts_host_and_clock() {
    let fixture = FastFixture::new("mf");
    let (head, tree) = fixture.change("candidate");
    let body = fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    for (key, value) in [
        ("lock_hash", &"a".repeat(64)[..]),
        ("toolchain_pin", &"b".repeat(64)[..]),
        ("host", "another-hp"),
    ] {
        fixture.put_affected(&tree, &replace_field(&body, key, value));
        fixture.refused(key);
    }
    for (key, value) in [
        ("rustc", "rustc 0.0.0 (wrong)"),
        ("nextest", "cargo-nextest 0.0.0"),
    ] {
        // Keep the two hp receipts mutually consistent. Only the checks
        // against this checkout's compiler and pin can reject these cases.
        fixture.put_whole(
            &fixture.base_tree,
            &replace_field(fixture.base_whole(), key, value),
        );
        fixture.put_affected(&tree, &replace_field(&body, key, value));
        fixture.refused(key);
    }
    fixture.put_whole(&fixture.base_tree, fixture.base_whole());
    let stamp = body
        .lines()
        .find_map(|line| line.strip_prefix("time="))
        .and_then(stamp_secs)
        .expect("merge receipt time");
    for offset in [240, -MAX_AGE_SECS + 60] {
        fixture.put_affected(
            &tree,
            &replace_field(&body, "time", &secs_to_stamp(stamp + offset)),
        );
        fixture.accepted(&fixture.base_head);
    }
    for (case, offset) in [
        ("future skew", 360),
        ("stale merge receipt", -MAX_AGE_SECS - 60),
    ] {
        fixture.put_affected(
            &tree,
            &replace_field(&body, "time", &secs_to_stamp(stamp + offset)),
        );
        fixture.refused(case);
    }
}

#[test]
fn first_parent_bound_allows_63_commits_and_refuses_64() {
    let fixture = FastFixture::new("bd");
    fixture.change("one real change");
    for _ in 1..63 {
        fixture.git(&["commit", "-qm", "ordinary empty commit", "--allow-empty"]);
    }
    let count = format!("{}..HEAD", fixture.base_head);
    assert_eq!(
        fixture.git(&["rev-list", "--first-parent", "--count", &count]),
        "63"
    );
    let (head, tree) = fixture.proof.old.tree_head();
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    fixture.git(&["commit", "-qm", "64th ordinary commit", "--allow-empty"]);
    assert_eq!(
        fixture.git(&["rev-list", "--first-parent", "--count", &count]),
        "64"
    );
    let (head, tree) = fixture.proof.old.tree_head();
    fixture.matching(&head, &tree);
    fixture.refused("the base is 64 first-parent commits away");
}

#[test]
fn a_merge_on_the_first_parent_path_refuses_fast_proof() {
    let fixture = FastFixture::new("me");
    let (head, tree) = fixture.change("candidate");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    fixture.git(&["checkout", "-qb", "side", &fixture.base_head]);
    spec_put(
        &fixture.proof.old.tree.join("other-change.md"),
        "side branch",
    );
    fixture.commit("side change");
    fixture.git(&["checkout", "-q", "main"]);
    fixture.git(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
    let (head, tree) = fixture.proof.old.tree_head();
    fixture.matching(&head, &tree);
    fixture.refused("first-parent history contains a merge commit");
}

#[test]
fn a_verified_whole_release_bump_is_the_newest_effective_base() {
    for (tag, marker) in [("mk", true), ("lg", false)] {
        let fixture = FastFixture::new(tag);
        let marker =
            marker.then(|| format!("Release proof: hp whole receipt of {}", fixture.base_tree));
        let (bump, bump_tree) = fixture.bump(101, marker.as_deref(), false);
        let (head, tree) = fixture.change("implementation");
        let measured_from_bump = fixture.merge_receipt(&head, &tree, &bump, &bump_tree);
        fixture.put_affected(&tree, &measured_from_bump);
        fixture.accepted(&bump);
        fixture.matching_whole(&head, &tree);
        fixture.refused("the merge gate must name the newest effective whole-green ancestor");
        fixture.put_affected(&tree, &measured_from_bump);
        let stamp = fixture
            .base_whole()
            .lines()
            .find_map(|line| line.strip_prefix("time="))
            .and_then(stamp_secs)
            .expect("whole receipt time");
        fixture.put_whole(
            &fixture.base_tree,
            &replace_field(
                fixture.base_whole(),
                "time",
                &secs_to_stamp(stamp - MAX_AGE_SECS - 60),
            ),
        );
        fixture.refused("inherited proof ages from the underlying whole receipt");
    }
}

#[test]
fn a_release_bump_cannot_inherit_from_a_receipt_for_the_wrong_parent_tree() {
    let fixture = FastFixture::new("bp");
    let marker = format!("Release proof: hp whole receipt of {}", "c".repeat(40));
    let (bump, bump_tree) = fixture.bump(101, Some(&marker), false);
    let (head, tree) = fixture.change("candidate");
    let measured_from_bump = fixture.merge_receipt(&head, &tree, &bump, &bump_tree);
    fixture.put_affected(&tree, &measured_from_bump);
    fixture.refused("whole marker does not identify the actual parent tree");
}

#[test]
fn one_earlier_merge_gate_bump_spends_the_whole_base() {
    let fixture = FastFixture::new("sp");
    let (head, tree) = fixture.change("first candidate since the nightly receipt");
    fixture.matching(&head, &tree);
    let first = fixture.accepted(&fixture.base_head);
    let marker = first
        .lines()
        .find_map(|line| {
            let (_, marker) = line.split_once("Release proof: hp merge gate on base ")?;
            Some(format!("Release proof: hp merge gate on base {marker}"))
        })
        .expect("the actual successful B proof supplies the marker");
    let (bump, bump_tree) = fixture.bump(101, Some(&marker), false);
    let (head, tree) = fixture.change("second candidate since the same nightly receipt");
    fixture.matching_whole(&head, &tree);
    fixture.refused("a single earlier merge-gate bump already spent this base");
    let measured_from_bump = fixture.merge_receipt(&head, &tree, &bump, &bump_tree);
    fixture.put_affected(&tree, &measured_from_bump);
    fixture.refused("a release proved by B cannot inherit whole proof");
}

#[test]
fn two_whole_release_bumps_are_independently_refused() {
    let fixture = FastFixture::new("tb");
    // The first bump's parent has no surviving whole receipt. Inheritance cannot
    // make either bump a competing newer base in this two-bump test.
    fixture.change("unreceipted ordinary change");
    fixture.bump(101, None, false);
    let (head, tree) = fixture.change("one bump control");
    fixture.matching_whole(&head, &tree);
    fixture.accepted_gap(&fixture.base_head, "not selected: 0 of all");
    fixture.bump(102, None, false);
    let (head, tree) = fixture.change("two bumps");
    fixture.matching_whole(&head, &tree);
    fixture.refused("two canonical bumps with no B marker");
}

#[test]
fn a_release_subject_does_not_excuse_a_nonversion_change() {
    let outside = FastFixture::new("sx");
    let (head, tree) = outside.change("candidate control");
    outside.matching(&head, &tree);
    outside.accepted(&outside.base_head);
    let (head, tree) = outside.bump(101, None, true);
    outside.matching_whole(&head, &tree);
    outside.refused("canonical release subject with a seventh changed path");

    let inside = FastFixture::new("sr");
    let (head, tree) = inside.change("candidate control");
    inside.matching(&head, &tree);
    inside.accepted(&inside.base_head);
    inside.bump(101, None, false);
    let readme = inside.proof.old.tree.join("README.md");
    spec_put(&readme, &format!("{}\nunrelated prose\n", read(&readme)));
    inside.git(&["add", "README.md"]);
    inside.git(&["commit", "--amend", "--no-edit"]);
    let (head, tree) = inside.proof.old.tree_head();
    inside.matching_whole(&head, &tree);
    inside.refused("canonical release subject with unrelated README prose changed");
}

#[test]
fn a_nonversion_bump_cannot_inherit_its_parents_whole_proof() {
    let fixture = FastFixture::new("sh");
    let (bump, bump_tree) = fixture.bump(101, None, true);
    let (head, tree) = fixture.change("candidate");
    let measured_from_bump = fixture.merge_receipt(&head, &tree, &bump, &bump_tree);
    fixture.put_affected(&tree, &measured_from_bump);
    fixture.refused("the supposed bump has a seventh changed path");
}

#[test]
fn malformed_merge_receipts_refuse_with_a_good_whole_base() {
    let fixture = FastFixture::new("ma");
    let (head, tree) = fixture.change("candidate");
    let body = fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    let fields: Vec<&str> = body.lines().collect();
    assert_eq!(
        fields.len(),
        15,
        "fixture pins the independent reader contract"
    );
    let mut swapped = fields.clone();
    swapped.swap(2, 3);
    for (case, broken) in [
        ("NUL", body.replace("kind=merge", "kind=me\0rge")),
        ("CR", body.replace('\n', "\r\n")),
        ("non-ASCII", body.replace("host=hp-spec", "host=hp-spéc")),
        (
            "overlong line",
            replace_field(&body, "rustc", &"x".repeat(8192)),
        ),
        (
            "duplicate key",
            body.replacen("version=1\n", "version=1\nversion=1\n", 1),
        ),
        ("missing key", format!("{}\n", fields[..14].join("\n"))),
        ("wrong order", format!("{}\n", swapped.join("\n"))),
        ("unknown version", replace_field(&body, "version", "2")),
        ("missing final LF", body.trim_end_matches('\n').to_owned()),
        ("negative count", replace_field(&body, "selected", "-1")),
        ("padded count", replace_field(&body, "not_selected", "04")),
        (
            "out-of-range count",
            replace_field(&body, "selected", "1000000000"),
        ),
        (
            "out-of-range total",
            replace_field(&body, "selected", "999999999"),
        ),
        ("subset marked all", replace_field(&body, "selected", "all")),
        (
            "whole with subset counts",
            replace_field(&body, "verdict", "whole"),
        ),
    ] {
        assert_ne!(body, broken, "control must mutate the bytes for {case}");
        fixture.put_affected(&tree, &broken);
        fixture.refused(case);
    }
}

#[test]
fn affected_writes_only_after_a_steady_green_run_and_pins_resolved_base() {
    let fixture = FastFixture::new("wr");
    fixture.git(&["branch", "gate-base"]);
    let (head, tree) = fixture.change("writer candidate");
    let base = "gate-base";
    let path = fixture
        .proof
        .old
        .receipts_dir()
        .join(format!("merge-{tree}"));

    let dirt = fixture.proof.old.tree.join("untracked-before-gate");
    spec_put(&dirt, "untracked");
    let (code, out, err) = fixture.affected(base, &[], &[]);
    assert_ne!(code, 0, "{out}{err}");
    assert!(!path.exists(), "a dirty gate start must leave no receipt");
    std::fs::remove_file(dirt).expect("remove owned fixture dirt");

    let (code, out, err) = fixture.affected(base, &["print=yes"], &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!path.exists(), "preview must leave no merge-gate receipt");
    let (code, out, err) = fixture.affected(base, &[], &[("AE_SPEC_NEXT_EXIT", "87")]);
    assert_ne!(code, 0, "{out}{err}");
    assert!(!path.exists(), "a red run must leave no merge-gate receipt");

    let (code, out, err) = fixture.affected(base, &[], &[("AE_SPEC_HOST", "hp-spec")]);
    assert_eq!(code, 0, "{out}{err}");
    let written = std::fs::read_to_string(&path).expect("green merge gate must publish a receipt");
    let time = written
        .lines()
        .find_map(|line| line.strip_prefix("time="))
        .expect("receipt time");
    let oracle = fixture.merge_receipt(&head, &tree, &fixture.base_head, &fixture.base_tree);
    assert_eq!(
        written,
        replace_field(&oracle, "time", time),
        "writer binds the gate to the exact resolved base, HEAD, tree and counts"
    );
    fixture.put_affected(&tree, &written);
    fixture.accepted(&fixture.base_head);
    let (code, out, err) = fixture.affected(
        base,
        &[],
        &[("AE_FAST_MOVE", "yes"), ("AE_SPEC_HOST", "hp-spec")],
    );
    assert_ne!(code, 0, "{out}{err}");
    let moved = fixture.proof.old.tree_head();
    assert_ne!(moved.0, head, "the mutation must take effect");
    assert_eq!(moved.1, tree, "an empty commit keeps the old tree hash");
    assert_eq!(
        read(&path),
        written,
        "a moved HEAD must leave the prior receipt untouched"
    );
}

#[test]
fn an_affected_whole_verdict_records_its_zero_gap() {
    let fixture = FastFixture::new("ww");
    fixture.change("unreceipted ordinary change");
    fixture.bump(101, None, false);
    let (_, tree) = fixture.change("writer candidate after bump");
    spec_put(&fixture.proof.old.base.join("selector"), WHOLE_SELECTOR);
    let (code, out, err) =
        fixture.affected(&fixture.base_head, &[], &[("AE_SPEC_HOST", "hp-spec")]);
    assert_eq!(code, 0, "{out}{err}");
    let path = fixture
        .proof
        .old
        .receipts_dir()
        .join(format!("merge-{tree}"));
    let receipt = std::fs::read_to_string(path).expect("affected whole-verdict receipt");
    assert!(
        receipt.contains("verdict=whole\nselected=all\nnot_selected=0\n"),
        "{receipt}"
    );
    fixture.put_affected(&tree, &receipt);
    fixture.accepted_gap(&fixture.base_head, "not selected: 0 of all");
}

#[test]
fn release_records_fast_proof_in_the_new_changelog_entry_and_notes() {
    let fixture = FastFixture::new("re");
    let (head, tree) = fixture.change("ready to release");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
    let old = &fixture.proof.old;
    // The fixture already supplies both binaries. Give the real bundle
    // recipes their Apple Silicon host facts on Linux as well.
    spec_install(
        &old.bin().join("uname"),
        r#"#!/bin/sh
[ "$#" -eq 1 ] || exit 96
case "$1" in
    -s) value=Darwin ;;
    -m) value=arm64 ;;
    *) exit 96 ;;
esac
printf '%s\n' "$1" >> "$HOME/release-uname" || exit 96
printf '%s\n' "$value"
"#,
    );
    let (code, out, err) = fixture.proof.release(&[]);
    assert_eq!(code, 0, "{out}{err}");
    let host_probes = read(&old.base.join("release-uname"));
    for flag in ["-s", "-m"] {
        assert!(
            host_probes.lines().any(|probe| probe == flag),
            "the release must use the fixture uname {flag}: {host_probes}"
        );
    }
    let release_head = fixture.git(&["log", "-1", "--format=%s"]);
    let tag = release_head
        .strip_prefix("chore(release): ")
        .expect("real release commit");
    let version_change = fixture.git(&["diff", "--name-only", &head, "HEAD"]);
    assert_eq!(version_change.lines().collect::<Vec<_>>(), PATHS);
    let changelog = read(&fixture.proof.old.tree.join("CHANGELOG.md"));
    let entry = changelog
        .split_once(&format!("## [{tag}] - "))
        .expect("the changelog contains the bump heading")
        .1;
    let marker = entry
        .lines()
        .nth(1)
        .expect("proof appears in the new release entry");
    assert!(
        marker.starts_with(&format!(
            "Release proof: hp merge gate on base {}, whole receipt age ",
            fixture.base_head
        )) && marker.ends_with(", not selected: 4 of 7"),
        "{changelog}"
    );
    assert_eq!(entry.matches("Release proof:").count(), 1, "{entry}");
    let notes = read(&fixture.proof.old.tree.join("dist/RELEASE_NOTES.md"));
    assert!(notes.lines().any(|line| line == marker), "{notes}");
    let (next_head, next_tree) = fixture.change("another candidate");
    fixture.matching_whole(&next_head, &next_tree);
    fixture.refused("the actual release's changelog proof spends its whole base");
}
