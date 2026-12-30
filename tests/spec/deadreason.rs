// A dead alert can carry what the tool said (slice bdead): a start writes it, and the watchdog finds
// it later. Included after alertlatch_slots.rs, whose passes and counts this uses.
// Expected counts come from the one-alert-per-death ruling, not from the fold.

/// The first text is the control: every earlier alert, and each one of the watchdog itself.
///
/// RED on join147 for the second text: the watchdog writes one more alert for the same death.
#[test]
fn deadreason_an_alert_latches_its_death_with_and_without_a_reason() {
    for summary in [
        "agent process dead — dropped to shell",
        "agent process dead — dropped to shell: error: unexpected argument '--nope-flag' found",
    ] {
        let rig = DnRig::new("human", true);
        rig.shell();
        let line = format!(
            "{{\"ts\":\"2026-11-15T00:00:01Z\",\"actor\":\"watchdog\",\"action\":\"alert\",\
             \"target\":\"worker\",\"target_slot\":\"spawned.0\",\"target_session\":\"current\",\
             \"summary\":\"{summary}\"}}\n"
        );
        crate::store::open(&rig.dir)
            .append_event(&line)
            .expect("the alert of a start");
        al_assert_open(&rig);
        for look in ["first", "after a restart"] {
            let told = als_pass(&rig, &mut Carry::new());
            assert_eq!(told, 0, "{look}, {summary}: the death is told already");
        }
        assert_eq!(als_alerts(&rig, "spawned.0"), 1, "{summary}");

        rig.revive();
        assert_eq!(als_pass(&rig, &mut Carry::new()), 0, "{summary}");
        assert_eq!(al_actions(&rig, "dead-cleared"), 1, "{summary}: it ends");
        rig.shell();
        let told = als_pass(&rig, &mut Carry::new());
        assert_eq!(told, 1, "{summary}: the next death is told");
        assert_eq!(als_alerts(&rig, "spawned.0"), 2, "{summary}");
    }
}
