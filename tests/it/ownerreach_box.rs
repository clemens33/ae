// Frozen ownerreach addendum. Include at EOF of tests/it/boxalert_spec.rs.
//
// Oracle: rulings A1 and A3 of 28 December 2026. The alert about unsent text in the box of a lead
// takes the same way as every notice of ae for the owner: into the journal of the proven and running
// orchestrator, which the bridge always covers, and else into the own session. It is one alert for
// each blockage over both journals. It names the session, because the phone shows the label
// `orchestrator`, and the seat, since when, why and what helps. It never quotes the draft.
//
// RED on `59d56f319`, which writes it into the own session: `the_box_alert_of_any_session_reaches_
// the_phone_once` and `a_new_blockage_reaches_the_phone_again`. RED there too, because it tells the
// owner about no unreachable seat: `an_alert_that_already_stands_is_told_to_the_owner_once`, which
// has its oracle in ruling A2 and in the ruling of the same day that a standing alert is told once.
// GREEN there, as guards on the change: the two others.
#[cfg(test)]
mod ownerreach_box {
    use super::super::renametell_routing_spec::B;
    use super::*;

    include!("ownerreach_phone.rs");

    const ROLE: &str = "orchestrator";

    /// The session `orchestrator` runs beside the session of `world`, without the role.
    fn with_a_namesake(world: &World) -> PathBuf {
        world.rig.create(ROLE, B);
        world.rig.dir(ROLE)
    }

    /// The same with the role, so it is the proven orchestrator.
    fn with_a_role(world: &World) -> PathBuf {
        let dir = with_a_namesake(world);
        let meta = dir.join("meta");
        let text = fs::read_to_string(&meta).expect("SETUP: the meta of the orchestrator");
        fs::write(&meta, text + &role_rows(&world.rig.root)).expect("SETUP: its role");
        dir
    }

    /// The draft `text` holds up a delivery, and the watchdog had its two cycles for it.
    fn holds_up_a_delivery(world: &World, watch: &mut Watch<'_>, text: &str) {
        world.types(text);
        watch.cycles(2);
        world.refuses_a_message(OCCUPIED);
        watch.cycles(1);
    }

    /// Kills: an alert that stays in a session which the bridge does not cover, one in both
    /// journals, and one for each cycle or each watchdog because the receipt went away with the
    /// row. Also one without the session, the seat, the time or a help, and one with the draft.
    #[test]
    fn the_box_alert_of_any_session_reaches_the_phone_once() {
        let world = World::new("box-reach");
        let role = with_a_role(&world);
        let from = now();
        let mut watch = Watch::start(&world, "box-reach-1");
        holds_up_a_delivery(&world, &mut watch, DRAFT);
        let told = phone_gets(&role, "");
        assert_eq!(told.len(), 1, "one alert: {told:?}\n{}", world.journal());
        world.is_named_in(&told[0], from);
        let helps = ["check", "send", "clear"];
        let is_help = helps.iter().any(|word| told[0].contains(word));
        assert!(is_help, "what helps: {}", told[0]);
        assert!(!told[0].contains(SECRET), "the draft: {}", told[0]);
        world.refuses_a_message(OCCUPIED);
        watch.cycles(3);
        watch.stop();

        let mut watch = Watch::start(&world, "box-reach-2");
        world.refuses_a_message(OCCUPIED);
        watch.cycles(3);
        watch.stop();
        let again = phone_gets(&role, "");
        assert!(again.is_empty(), "the same blockage goes on: {again:?}");
        let twice = phone_gets(&world.rig.dir(SESSION), "");
        assert!(twice.is_empty(), "twice with `also`: {twice:?}");
        world.is_untouched(DRAFT);
    }

    /// Kills: a receipt that outlives its blockage, so that the second one is never told.
    #[test]
    fn a_new_blockage_reaches_the_phone_again() {
        let world = World::new("box-renew");
        let role = with_a_role(&world);
        let mut watch = Watch::start(&world, "box-renew");
        holds_up_a_delivery(&world, &mut watch, DRAFT);
        world.clears();
        watch.cycles(1);
        // The journal counts in seconds, so the new draft starts in a later one.
        let freed = now();
        world.until("SETUP: a later second", || now() > freed);
        holds_up_a_delivery(&world, &mut watch, SECOND);
        watch.cycles(2);
        watch.stop();
        let told = phone_gets(&role, "");
        assert_eq!(told.len(), 2, "one alert for each blockage: {told:?}");
        world.is_named_in(&told[1], freed);
        world.told_nobody();
        world.is_untouched(SECOND);
    }

    /// Kills: an alert for an orchestrator that does not run, where nobody forwards it, and one for
    /// a session that has only the name.
    #[test]
    fn without_a_proven_orchestrator_the_alert_stays_in_its_own_session() {
        for case in ["namesake", "stopped"] {
            let world = World::new(&format!("box-{case}"));
            let role = if case == "stopped" {
                let role = with_a_role(&world);
                let name = format!("={ROLE}");
                world.rig.tmux(&["kill-session", "-t", &name]);
                role
            } else {
                with_a_namesake(&world)
            };
            let from = now();
            let mut watch = Watch::start(&world, &format!("box-{case}"));
            holds_up_a_delivery(&world, &mut watch, DRAFT);
            watch.cycles(2);
            watch.stop();
            world.told_once(from);
            let elsewhere = phone_gets(&role, "");
            assert!(elsewhere.is_empty(), "{case}: {elsewhere:?}");
            world.is_untouched(DRAFT);
        }
    }

    /// Kills: a receipt for an alert that nobody could write. Either journal may hold it at last.
    #[test]
    fn an_alert_that_could_not_be_written_is_not_lost() {
        let world = World::new("box-lost");
        let role = with_a_role(&world);
        let journal = role.join("events.jsonl");
        let _ = fs::remove_file(&journal);
        fs::create_dir(&journal).expect("SETUP: a journal that takes no row");
        let mut watch = Watch::start(&world, "box-lost");
        holds_up_a_delivery(&world, &mut watch, DRAFT);
        fs::remove_dir(&journal).expect("SETUP: the end of that");
        fs::write(&journal, "").expect("SETUP: a journal that takes rows");
        world.refuses_a_message(OCCUPIED);
        watch.cycles(3);
        watch.stop();
        let mut told = phone_gets(&role, "");
        told.extend(phone_gets(&world.rig.dir(SESSION), ""));
        assert_eq!(told.len(), 1, "the owner hears of it once: {told:?}");
        world.is_untouched(DRAFT);
    }

    /// Twice no message reached the seat of `world`. After the first alert it came back. The second
    /// one stands since `since`, and no row says that the owner was told. The alerts have the form
    /// that 2026.12.97 writes: with the start of the tool and without a slot.
    fn stands_since(world: &World, since: i64) {
        let seat = world.seat;
        let (slot, launch) = if seat == LEAD {
            ("main", "tok-main")
        } else {
            ("worker.0", "tok-peer")
        };
        let ask = ["display-message", "-p", "-t", &world.pane, "#{pane_pid}"];
        let start = format!("{slot}:{launch}:{}", world.rig.tmux(&ask).trim());
        let alert = |at: i64| {
            let ts = Timestamp::from_epoch(at);
            format!(
                r#"{{"ts":"{ts}","actor":"watchdog","actor_session":"{SESSION}","action":"alert","target":"{seat}","ref":"{start}","summary":"nudge unreachable/occupied — 3 undelivered attempts (idle 10m)"}}"#
            )
        };
        let ts = Timestamp::from_epoch(since - 600);
        let back = format!(
            r#"{{"ts":"{ts}","actor":"{seat}","actor_slot":"{slot}","actor_session":"{SESSION}","actor_session_id":"{A}","action":"state","ref":"working","summary":"the next part of the plan"}}"#
        );
        let rows = [alert(since - 1200), back, alert(since)].join("\n") + "\n";
        let journal = world.rig.dir(SESSION).join("events.jsonl");
        fs::write(journal, rows).expect("SETUP: the journal of an older ae");
    }

    /// Kills: a notice only for an alert that this watchdog books itself, so that a seat which is
    /// unreachable since an older ae stays untold. Also a rule for the main seat only, a message for
    /// each old alert of the journal, one without the day or since the start of this watchdog, and
    /// one more from the next watchdog.
    #[test]
    fn an_alert_that_already_stands_is_told_to_the_owner_once() {
        for name in [LEAD, COLEAD] {
            let lead = World::new(&format!("old-{name}"));
            let colead = lead.colead();
            let world = if name == LEAD { &lead } else { &colead };
            let role = with_a_role(world);
            // Five days and two hours, so that neither the day nor the time of day is that of now.
            let since = now() - 122 * 3_600;
            stands_since(world, since);
            world.types(DRAFT);
            for run in ["a", "b"] {
                let mut watch = Watch::start(world, &format!("old-{name}-{run}"));
                watch.cycles(3);
                watch.stop();
            }

            let told = phone_gets(&role, "");
            assert_eq!(told.len(), 1, "one message: {told:?}\n{}", world.journal());
            let said = &told[0];
            world.is_named_in(said, since);
            let stamp = Timestamp::from_epoch(since).to_string();
            let (day, clock) = (stamp[8..10].trim_start_matches('0'), &stamp[11..16]);
            let (_, when) = said.split_once("since ").expect("it says since when");
            assert!(when.contains(clock), "since the alert, {stamp}: {said}");
            let mut numbers = when.split(|at: char| !at.is_ascii_digit());
            let is_dated = numbers.any(|part| part.trim_start_matches('0') == day);
            assert!(is_dated, "with the day, {stamp}: {said}");
            let lower = said.to_lowercase();
            let helps = ["check", "send", "clear", "attach"];
            let is_help = helps.iter().any(|word| lower.contains(word));
            assert!(is_help, "what helps: {said}");
            assert!(!said.contains(SECRET), "the draft: {said}");
            let twice = phone_gets(&world.rig.dir(SESSION), "");
            assert!(twice.is_empty(), "twice with `also`: {twice:?}");
            world.is_untouched(DRAFT);
        }
    }
}
