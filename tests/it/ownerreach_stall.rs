// Frozen ownerreach addendum. Include at EOF of tests/it/apistall_spec.rs.
//
// Oracle: ruling A1 of 28 December 2026. A notice of ae for the owner reaches the owner from EVERY
// session, through the proven and running orchestrator, and once for each event. Here: a turn that a
// connection error ended and that nothing could start again.
//
// RED on `59d56f319`, which writes the notice into the own session, where the default scope of the
// bridge drops it: `a_stalled_lead_or_colead_of_any_session_reaches_the_phone_once`.
// GREEN there, as a guard on the change: `a_stalled_worker_stays_off_the_phone`. The sessions
// without a proven orchestrator are pinned by `a_held_lead_is_told_to_the_colead_the_orchestrator_
// and_the_owner` and its neighbours above.
#[cfg(test)]
mod ownerreach_stall {
    use super::*;

    include!("ownerreach_phone.rs");

    /// The proven orchestrator runs beside the session of `rig`. Returns its session directory.
    fn with_a_role(rig: &Rig) -> PathBuf {
        beside(rig, ROLE, "chief", &role_rows(&rig.root));
        rig.root.join("sessions").join(ROLE)
    }

    /// Kills: a notice that stays in a session which the bridge does not cover, one in both
    /// journals, one more from a new watchdog because the receipt went away with the row, and one
    /// that names only the session of the orchestrator.
    #[test]
    fn a_stalled_lead_or_colead_of_any_session_reaches_the_phone_once() {
        for (tag, slot, name, kind) in [
            ("reach-lead", "main", "lead", "claude"),
            ("reach-colead", "worker.0", "colead", "codex"),
        ] {
            let (rig, seats) = session(tag, &[(slot, name, kind)]);
            let (own, seat) = (&rig.tool.dir, &seats[0]);
            let role = with_a_role(&rig);
            let watch = is_held(&rig, own, seat);
            let told = held(seat, &watch);
            drop(watch);
            let mut again = watchdog(&rig, own, TEN_MINUTES);
            again.steps(4);

            told.is_booked(&rig, own);
            told.reaches_the_owner(&role);
            let heard = phone_gets(&role, " tries");
            assert_eq!(heard.len(), 1, "{name}: one message: {heard:?}");
            told.reads(&heard[0]);
            assert!(!heard[0].contains(DRAFT), "{name}: the draft: {heard:?}");
            let twice = phone_gets(own, " tries");
            assert!(twice.is_empty(), "{name}: twice with `also`: {twice:?}");
        }
    }

    /// Kills: a way to the phone for every seat. A worker is a matter of the seat that started it,
    /// or of the lead.
    #[test]
    fn a_stalled_worker_stays_off_the_phone() {
        let (rig, seat) = worker("reach-worker");
        let role = with_a_role(&rig);
        let watch = is_held(&rig, &rig.tool.dir, &seat);
        held(&seat, &watch).reaches_the_lead(&rig);
        for dir in [&rig.tool.dir, &role] {
            let heard = phone_gets(dir, " tries");
            assert!(heard.is_empty(), "nothing for the owner: {heard:?}");
        }
    }
}
