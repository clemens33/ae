// Frozen ownerreach addendum. Include at EOF of tests/it/boxalert_spec.rs.
//
// Oracle: rulings A1 and A3 of 28 December 2026. The alert about unsent text in the box of a lead
// takes the same way as every notice of ae for the owner: into the journal of the proven and running
// orchestrator, which the bridge always covers, and else into the own session. It is one alert for
// each blockage over both journals. It names the session, because the phone shows the label
// `orchestrator`, and the seat, since when, why and what helps. It never quotes the draft.
//
// Rulings A2, A5 and A7 add the notice about a lead that no message reaches. An alert that already
// stands is told once. While the same text blocks the box, a box alert with a receipt counts as that
// notice. Without a receipt, after a free box or for another cause the notice is sent.
//
// GREEN on `59d56f319`, as guards on the change: `without_a_proven_orchestrator_the_alert_stays_in_
// its_own_session` and `an_alert_that_could_not_be_written_is_not_lost`. RED there: all others. The
// base writes the box alert into the own session and tells the owner about no unreachable seat.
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

    /// The slot and the launch of the seat of `world`.
    fn place(world: &World) -> (&'static str, &'static str) {
        if world.seat == LEAD {
            ("main", "tok-main")
        } else {
            ("worker.0", "tok-peer")
        }
    }

    /// The alert of the watchdog at `at` that no message reaches the seat of `world`, in the form that
    /// 2026.12.134 writes: with the start of the tool and without a slot.
    fn alert(world: &World, at: i64) -> String {
        let (slot, launch) = place(world);
        let ask = ["display-message", "-p", "-t", &world.pane, "#{pane_pid}"];
        let start = format!("{slot}:{launch}:{}", world.rig.tmux(&ask).trim());
        let (ts, seat) = (Timestamp::from_epoch(at), world.seat);
        format!(
            r#"{{"ts":"{ts}","actor":"watchdog","actor_session":"{SESSION}","action":"alert","target":"{seat}","ref":"{start}","summary":"nudge unreachable/occupied — 3 undelivered attempts (idle 10m)"}}"#
        )
    }

    /// The three questions of the watchdog that were refused before an alert at `at`, because nobody
    /// could read the screen.
    fn unread(world: &World, at: i64) -> [String; 3] {
        let (ts, seat, (_, launch)) = (Timestamp::from_epoch(at), world.seat, place(world));
        [1, 2, 3].map(|_| {
            format!(
                r#"{{"ts":"{ts}","actor":"watchdog","action":"delivery-abandoned","target":"{seat}","ref":"{launch}","summary":"refused: target stayed busy ({UNREADABLE}); confirmation 1/2"}}"#
            )
        })
    }

    /// The seat of `world` itself declares `state` at `at`.
    fn says(world: &World, at: i64, state: &str) -> String {
        let (ts, seat, (slot, _)) = (Timestamp::from_epoch(at), world.seat, place(world));
        format!(
            r#"{{"ts":"{ts}","actor":"{seat}","actor_slot":"{slot}","actor_session":"{SESSION}","actor_session_id":"{A}","action":"state","ref":"{state}","summary":"the next part of the plan"}}"#
        )
    }

    /// The rows of 2026.12.135 about a draft that refused a message at `at`: the sight of it, the
    /// refusal and the box alert. That version writes the alert into the own session alone.
    fn box_alert_of_135(world: &World, at: i64) -> [String; 3] {
        let (ts, seat, (slot, _)) = (Timestamp::from_epoch(at), world.seat, place(world));
        let row = |rest: String| {
            format!(r#"{{"ts":"{ts}","actor":"watchdog","actor_session":"{SESSION}",{rest}}}"#)
        };
        [
            row(format!(
                r#""action":"box-occupied","target":"{seat}","target_slot":"{slot}","target_session":"{SESSION}","target_session_id":"{A}","ref":"box-1","summary":"input box occupied""#
            )),
            row(format!(
                r#""action":"delivery-abandoned","target":"{seat}","summary":"refused: target stayed busy ({OCCUPIED}); quota advisory""#
            )),
            row(format!(
                r#""action":"chat","ref":"box-1","summary":"@{SESSION}:{seat} — its input box {HOLDS} since {ts}. Check the pane and send or clear that text.""#
            )),
        ]
    }

    /// Adds `rows` to the journal of the session, between two cycles of the watchdog.
    fn adds(world: &World, rows: &[String]) {
        let journal = world.rig.dir(SESSION).join("events.jsonl");
        let text = world.journal() + &rows.join("\n") + "\n";
        fs::write(journal, text).expect("SETUP: the journal");
    }

    /// Twice no message reached the seat of `world`. After the first alert it came back. The second
    /// one stands since `since`, and no row says that the owner was told.
    fn stands_since(world: &World, since: i64) {
        let back = says(world, since - 600, "working");
        adds(
            world,
            &[alert(world, since - 1200), back, alert(world, since)],
        );
    }

    /// The seat of `world` needs the owner in the overview and in `ae brief`.
    #[track_caller]
    fn claims_the_owner(world: &World) {
        let (root, dir) = (&world.rig.root, world.rig.dir(SESSION));
        let (_, fleet) = ae::current_world(root);
        let entry = fleet.sessions.iter().find(|entry| entry.name == SESSION);
        let entry = entry.expect("SETUP: the session is in the fleet");
        let home = Some(root.as_path());
        let cards = [ae::brief::card_for(
            entry, &dir, home, false, fleet.now, None,
        )];
        let names_it = |row: &str| row.split_whitespace().next() == Some(world.seat);

        let view = ae::overview::render(&cards, ROLE);
        let rows = view.lines().skip_while(|row| *row != "NEEDS YOU");
        let others = ["WORKING", "INSTRUCTIONS", "QUIET"];
        let mut rows = rows.take_while(|row| !others.contains(row));
        assert!(rows.any(names_it), "the overview: {view}");
        let brief = ae::brief::render(&cards);
        let (_, needs) = brief.split_once("  needs you:").expect("the needs");
        let rows = needs.lines().skip(1);
        let mut rows = rows.take_while(|row| row.starts_with("    "));
        assert!(rows.any(names_it), "the brief: {brief}");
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

    /// The lead is done, so the watchdog asks it for a proof in each cycle, and the draft refuses each
    /// question. First the owner hears of the box, or the write of that fails. After three refusals
    /// the watchdog books the lead as unreachable. That is one blocked box.
    ///
    /// Kills: a second message, from the same watchdog or from the next one, no message at all when
    /// the first write failed, and a claim that ends because the owner was told.
    #[test]
    fn one_blocked_box_is_one_message() {
        for case in ["told", "lost"] {
            let world = World::new(&format!("one-{case}"));
            let role = with_a_role(&world);
            let from = now();
            adds(&world, &[says(&world, from - 7_200, "done")]);
            world.types(DRAFT);
            let journal = role.join("events.jsonl");
            if case == "lost" {
                let _ = fs::remove_file(&journal);
                fs::create_dir(&journal).expect("SETUP: a journal that takes no row");
            }
            let mut watch = Watch::start(&world, &format!("one-{case}-a"));
            watch.cycles(5);
            let alerts = world.events();
            let alerts = alerts.iter().filter(|row| row.action == "alert").count();
            assert_eq!(alerts, 1, "SETUP: unreachable: {}", world.journal());
            if case == "lost" {
                fs::remove_dir(&journal).expect("SETUP: the end of that");
                fs::write(&journal, "").expect("SETUP: a journal that takes rows");
            }
            watch.cycles(3);
            watch.stop();
            let mut watch = Watch::start(&world, &format!("one-{case}-b"));
            watch.cycles(3);
            watch.stop();

            let mut told = phone_gets(&role, "");
            let own = phone_gets(&world.rig.dir(SESSION), "");
            if case == "lost" {
                // Either journal may hold it at last, and either notice may be the one.
                told.extend(own);
            } else {
                assert!(own.is_empty(), "in the own session: {own:?}");
            }
            assert_eq!(told.len(), 1, "{case}: {told:?}\n{}", world.journal());
            world.is_named_in(&told[0], from);
            claims_the_owner(&world);
            world.is_untouched(DRAFT);
        }
    }

    /// The colead is unreachable for days, and 2026.12.135 told that its box is blocked, but only in a
    /// session that the bridge does not cover. The phone has heard nothing, so that is no receipt.
    ///
    /// Kills: a row in the own session that counts as told while a proven orchestrator runs.
    #[test]
    fn a_box_alert_that_stayed_in_its_own_session_is_no_receipt() {
        let world = World::new("one-own").colead();
        let role = with_a_role(&world);
        let since = now() - 122 * 3_600;
        stands_since(&world, since);
        adds(&world, &box_alert_of_135(&world, now() - 3_600));
        world.types(DRAFT);
        let own = world.rig.dir(SESSION);
        let before = phone_gets(&own, "");
        assert_eq!(before.len(), 1, "SETUP: the row of 2026.12.135: {before:?}");
        let mut watch = Watch::start(&world, "one-own");
        watch.cycles(3);
        watch.stop();
        let told = phone_gets(&role, "");
        assert_eq!(told.len(), 1, "one message: {told:?}\n{}", world.journal());
        world.is_named_in(&told[0], since);
        let twice = phone_gets(&own, "");
        assert!(twice.is_empty(), "in the own session: {twice:?}");
        claims_the_owner(&world);
        world.is_untouched(DRAFT);
    }

    /// The owner heard of the draft. Then the box is free and gets another text, or another thing
    /// blocks the messages: nobody can read the screen. The next alert is a new event.
    ///
    /// Kills: a receipt that silences each later alert of the seat, and a message that still blames the
    /// text while nobody can read the box.
    #[test]
    fn a_new_event_after_a_box_alert_is_a_new_message() {
        for (case, text) in [("free", SECOND), ("hidden", DRAFT)] {
            let world = World::new(&format!("new-{case}"));
            let role = with_a_role(&world);
            let mut watch = Watch::start(&world, &format!("new-{case}-a"));
            holds_up_a_delivery(&world, &mut watch, DRAFT);
            let first = phone_gets(&role, "");
            assert_eq!(first.len(), 1, "{case}: the box alert: {first:?}");
            // The journal counts in seconds, so the new event starts in a later one.
            let from = now();
            world.until("SETUP: a later second", || now() > from);
            if case == "free" {
                world.clears();
                watch.cycles(1);
                world.types(SECOND);
            } else {
                world.hides();
                world.refuses_a_message(UNREADABLE);
            }
            watch.cycles(2);
            // Nobody writes to the second text, so no alert about that box is due.
            if case == "hidden" {
                adds(&world, &unread(&world, now()));
            }
            adds(&world, &[alert(&world, now())]);
            watch.cycles(2);
            watch.stop();
            let mut watch = Watch::start(&world, &format!("new-{case}-b"));
            watch.cycles(2);
            watch.stop();

            let next = phone_gets(&role, "");
            assert_eq!(next.len(), 1, "{case}: {next:?}\n{}", world.journal());
            if case == "free" {
                world.is_named_in(&next[0], from);
            } else {
                let is_named = [SESSION, LEAD, "since "]
                    .iter()
                    .all(|word| next[0].contains(word));
                assert!(is_named, "it names the lead and the time: {next:?}");
                assert!(
                    !next[0].contains(HOLDS),
                    "nobody can read the box: {next:?}"
                );
                world.shows(DRAFT);
            }
            let twice = phone_gets(&world.rig.dir(SESSION), "");
            assert!(twice.is_empty(), "{case}: in the own session: {twice:?}");
            claims_the_owner(&world);
            world.is_untouched(text);
        }
    }

    /// An alert about a box stood when the watchdog ended days ago, and nobody was told. The next
    /// watchdog looks at the box before it speaks. `reach`: a seat that no message reaches, because of
    /// that text. `box`: the text alone.
    fn stood_untold(world: &World, case: &str, since: i64) {
        let rows = if case == "box" {
            box_alert_of_135(world, since)[..2].to_vec()
        } else {
            let asked = unread(world, since).map(|row| row.replace(UNREADABLE, OCCUPIED));
            [&asked[..], &[alert(world, since)]].concat()
        };
        adds(world, &rows);
    }

    /// RED on 34211a87b at the age: the two alerts of hunt180 row 3 were 5 days old and did not say so.
    ///
    /// Kills: an old finding that reads like a new one, an age since the start of this watchdog, and an
    /// alert that the look at the box drops although the text still stands there.
    #[test]
    fn fastback_an_old_alert_that_is_still_true_says_how_old_it_is() {
        for (case, hours, age) in [("reach", 122, "5d ago"), ("box", 50, "2d ago")] {
            let world = World::new(&format!("fb-age-{case}"));
            let role = with_a_role(&world);
            let since = now() - hours * 3_600;
            stood_untold(&world, case, since);
            world.types(DRAFT);
            let mut watch = Watch::start(&world, &format!("fb-age-{case}"));
            watch.cycles(3);
            watch.stop();
            let told = phone_gets(&role, "");
            assert_eq!(told.len(), 1, "{case}: {told:?}\n{}", world.journal());
            world.is_named_in(&told[0], since);
            assert!(told[0].contains(age), "{case}: {}", told[0]);
            world.is_untouched(DRAFT);
        }
    }

    /// GREEN on 34211a87b, a guard on the change.
    ///
    /// Kills: an old alert that goes to the owner without a look at the box, and one that stays open
    /// although the box is free.
    #[test]
    fn fastback_an_old_alert_about_a_box_that_is_free_now_ends_quietly() {
        for (case, end) in [("reach", "alert-cleared"), ("box", "box-free")] {
            let world = World::new(&format!("fb-gone-{case}"));
            let role = with_a_role(&world);
            holds_instructions(&world);
            stood_untold(&world, case, now() - 122 * 3_600);
            let mut watch = Watch::start(&world, &format!("fb-gone-{case}"));
            watch.cycles(3);
            watch.stop();
            let told = phone_gets(&role, "");
            assert!(told.is_empty(), "{case}: nobody is told: {told:?}");
            world.told_nobody();
            let ends = world.events();
            let ends = ends.iter().filter(|row| row.action == end).count();
            assert_eq!(ends, 1, "{case}: it ends once: {}", world.journal());
        }
    }
}
