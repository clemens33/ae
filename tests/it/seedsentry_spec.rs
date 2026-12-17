//! Acceptance, issue 369 phase A: the first start never touches a config that exists.
//! The seeding of a missing config is pinned by
//! `the_first_run_seeds_the_config_only_after_the_dependency_check`.

use super::{IDLE_CONFIG, Rig, skip};

#[test]
fn a_launch_leaves_an_existing_config_byte_for_byte() {
    if skip() {
        return;
    }
    let rig = Rig::new("seedskeep");
    std::fs::create_dir_all(&rig.home).expect("an ae home");
    let mine = format!("# my own notes survive\n{IDLE_CONFIG}");
    std::fs::write(rig.config(), &mine).expect("existing config");
    let (code, stdout, stderr) = rig.run_on(Some(&rig.sock), &["keepme", "--no-attach"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(
        !stderr.contains("Created default config"),
        "an existing config was reported as created: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(rig.config()).expect("kept"), mine);
}
