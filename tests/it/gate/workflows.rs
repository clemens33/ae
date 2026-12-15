//! No hosted workflow. ae is gated locally, so the repository carries no GitHub
//! workflow and no local composite action: `.github/workflows` and
//! `.github/actions` are absent or empty. Any entry in either folder fails the
//! inventory by name, whatever it contains.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// Folders under `.github` that must hold nothing: GitHub runs a file in the
/// first, and a local action in the second lets a workflow of another name run.
const FORBIDDEN_FOLDERS: [&str; 2] = ["workflows", "actions"];

/// Every path under `github` that would run automation from this repository,
/// sorted. A missing folder and an empty folder are clean.
fn stray_entries(github: &Path) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for folder in FORBIDDEN_FOLDERS {
        let path = github.join(folder);
        match fs::symlink_metadata(&path) {
            Err(why) if why.kind() == ErrorKind::NotFound => {}
            Err(why) => return Err(format!("{}: {why}", path.display())),
            Ok(meta) if meta.is_dir() => {
                let listing =
                    fs::read_dir(&path).map_err(|why| format!("{}: {why}", path.display()))?;
                for entry in listing {
                    let entry = entry.map_err(|why| format!("{}: {why}", path.display()))?;
                    found.push(format!(
                        ".github/{folder}/{}",
                        entry.file_name().to_string_lossy()
                    ));
                }
            }
            Ok(_) => found.push(format!(".github/{folder} exists and is not a directory")),
        }
    }
    found.sort_unstable();
    Ok(found)
}

#[test]
fn the_repository_carries_no_github_workflow() {
    let found = stray_entries(&super::root().join(".github")).expect("read the .github folder");
    assert!(
        found.is_empty(),
        "hosted CI workflows are removed because ae is gated locally; remove {found:#?}"
    );
}

#[test]
fn a_workflow_or_local_action_added_back_is_named() {
    let scratch = super::super::cli::OwnedScratch::root("gate", "workflow-inventory");
    let github = scratch.path().join(".github");

    // No `.github` at all is clean, and so is a `.github` without the two folders.
    assert_eq!(stray_entries(&github), Ok(Vec::new()));
    fs::create_dir_all(github.join("ISSUE_TEMPLATE")).expect("fixture issue template folder");
    fs::write(github.join("ISSUE_TEMPLATE/bug_report.yml"), "name: bug\n")
        .expect("fixture issue template");
    assert_eq!(stray_entries(&github), Ok(Vec::new()));

    // An empty folder is clean: git does not track one.
    let workflows = github.join("workflows");
    fs::create_dir(&workflows).expect("fixture empty workflows folder");
    assert_eq!(stray_entries(&github), Ok(Vec::new()));

    // A file of any name or extension is named, and so is each further one.
    fs::write(workflows.join("ci.yml"), "on: push\n").expect("fixture workflow");
    assert_eq!(
        stray_entries(&github),
        Ok(vec![".github/workflows/ci.yml".to_owned()])
    );
    fs::write(workflows.join("notes.txt"), "not yaml\n").expect("fixture second file");
    assert_eq!(
        stray_entries(&github),
        Ok(vec![
            ".github/workflows/ci.yml".to_owned(),
            ".github/workflows/notes.txt".to_owned()
        ])
    );
    fs::remove_file(workflows.join("ci.yml")).expect("remove fixture workflow");
    fs::remove_file(workflows.join("notes.txt")).expect("remove fixture second file");

    // A directory and a symlink are named like a file.
    fs::create_dir(workflows.join("nested")).expect("fixture directory");
    assert_eq!(
        stray_entries(&github),
        Ok(vec![".github/workflows/nested".to_owned()])
    );
    fs::remove_dir(workflows.join("nested")).expect("remove fixture directory");
    std::os::unix::fs::symlink("/nonexistent", workflows.join("linked.yml")).expect("fixture link");
    assert_eq!(
        stray_entries(&github),
        Ok(vec![".github/workflows/linked.yml".to_owned()])
    );
    fs::remove_file(workflows.join("linked.yml")).expect("remove fixture symlink");
    assert_eq!(stray_entries(&github), Ok(Vec::new()));

    // A local composite action is named too.
    let action = github.join("actions/setup");
    fs::create_dir_all(&action).expect("fixture local action");
    fs::write(action.join("action.yml"), "runs: {}\n").expect("fixture action file");
    assert_eq!(
        stray_entries(&github),
        Ok(vec![".github/actions/setup".to_owned()])
    );
    fs::remove_dir_all(github.join("actions")).expect("remove fixture local action");

    // A file in place of either folder is named.
    fs::remove_dir(&workflows).expect("remove fixture empty workflows folder");
    fs::write(&workflows, "not a folder\n").expect("fixture workflows file");
    assert_eq!(
        stray_entries(&github),
        Ok(vec![
            ".github/workflows exists and is not a directory".to_owned()
        ])
    );
}
