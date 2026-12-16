//! A cluster marker proves that release's parent identity. The hp itself still
//! needs a whole-green ancestor for every merge-gate proof.
use super::*;

const JOB: &str = "ae-0123456789abcdef-1";

fn line(tree: &str) -> String {
    format!("Release proof: cluster whole receipt of {tree}, job {JOB}")
}

#[test]
fn cluster_marker_has_one_canonical_spelling() {
    let fixture = FastFixture::new("cg");
    let old = &fixture.proof.old;
    let proof =
        super::super::super::super::justfile_variable(&read(&old.tree.join("justfile")), "PROOF");
    assert!(!proof.is_empty());
    let command = format!(
        "{proof}\nproof_line_kind \"$1\" || exit 1\nprintf '%s %s\\n' \"$proof_kind\" \"$proof_line_tree\""
    );
    let marker = line(&fixture.base_tree);
    let canonical = spec_run(
        &old.base,
        &old.tree,
        "bash",
        &["-c", &command, "proof", &marker],
    );
    assert_eq!(canonical.0, 0, "{}", canonical.2);
    assert_eq!(canonical.1, format!("cluster {}\n", fixture.base_tree));
    for wrong in [
        line(&"A".repeat(40)),
        line(&"a".repeat(39)),
        marker.replacen("-1", "-4", 1),
        format!("{marker} "),
    ] {
        let rejected = spec_run(
            &old.base,
            &old.tree,
            "bash",
            &["-c", &command, "proof", &wrong],
        );
        assert_eq!(rejected.0, 1, "{wrong:?}: {}{}", rejected.1, rejected.2);
    }
}

#[test]
fn cluster_bump_with_wrong_parent_tree_refuses_hp_merge_proof() {
    let fixture = FastFixture::new("cp");
    let wrong = line(&"a".repeat(40));
    let _ = fixture.bump(101, Some(&wrong), false);
    let (head, tree) = fixture.change("after wrong cluster bump");
    fixture.matching(&head, &tree);
    fixture.refused("names another tree than its parent's");
}

#[test]
fn cluster_bump_does_not_inherit_the_hp_whole_receipt() {
    let fixture = FastFixture::new("ci");
    let marker = line(&fixture.base_tree);
    let (bump, bump_tree) = fixture.bump(101, Some(&marker), false);
    let (head, tree) = fixture.change("after cluster bump");
    let from_bump = fixture.merge_receipt(&head, &tree, &bump, &bump_tree);
    fixture.put_affected(&tree, &from_bump);
    fixture.refused("no commit from HEAD^ to the merge base");
}

#[test]
fn correct_cluster_marker_is_allowed_as_the_one_bump_after_whole_base() {
    let fixture = FastFixture::new("ca");
    let marker = line(&fixture.base_tree);
    let _ = fixture.bump(101, Some(&marker), false);
    let (head, tree) = fixture.change("after one valid cluster bump");
    fixture.matching(&head, &tree);
    fixture.accepted(&fixture.base_head);
}
