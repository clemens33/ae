use super::*;

#[test]
fn a_carried_orchestrator_reseat_reads_rules_written_after_the_old_launch() {
    let seat = SeatRig::new("rulesreseat", true, "fake-claude-b");
    let rig = &seat.rig;
    let rules = rig.scratch.join("orchestrator-rules.md");
    let body = "Fixture owner rule written after the source seat started.";
    let prior = rig.launched();

    fs::write(&rules, body).expect("the owner writes the state-root file");
    let receipt = seat.attempt();
    assert_eq!(receipt.0, Some(0), "{receipt:?}\n{}", rig.events());
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert_ne!(rig.tool_pid(&rig.main_pane, "claude"), Some(seat.pid));

    let launched = rig.launched();
    let successor = launched
        .strip_prefix(&prior)
        .expect("the tool records its new argv after the original launch");
    assert!(successor.contains(&format!("--resume {CARRIED}")));
    let heading = format!("OWNER STANDING RULES (from {})", rules.display());
    assert_eq!(successor.matches(&heading).count(), 1);
    assert_eq!(successor.matches(body).count(), 1);
    assert_eq!(fs::read_to_string(rules).expect("owner file"), body);
}
