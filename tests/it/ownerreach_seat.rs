// Frozen ownerreach addendum. Include at EOF of tests/it/autotrust_spec.rs.
//
// Oracle: rulings A1, A2 and A3 of 28 December 2026. The session of this rig is `s` and its seat is
// `lead`. A prompt that has waited for the owner for five minutes, and a lead that no message
// reaches, are each told to the owner once: through the proven and running orchestrator, else in the
// own session. The message names the session, the seat, since when, what blocks and what helps.
//
// RED on `59d56f319`: all three. The base writes the line about a held prompt into the own session,
// and it never tells the owner about an unreachable lead: neither in a row nor in `ae brief`.
// The line about a held prompt without an orchestrator is pinned by `heldprompt_a_named_prompt_at_
// three_hundred_seconds_writes_one_chat_line` above.
#[cfg(test)]
mod ownerreach_seat {
    use super::*;

    include!("ownerreach_phone.rs");

    const ROLE_UUID: &str = "0199c0de-bbbb-4890-abcd-ef0123456789";
    /// A screen of the tool that is no dialog and shows no box.
    const BLIND: &str = "synthetic output\nstill at work\n";

    fn role_dir(rig: &Rig) -> PathBuf {
        rig.root.join("sessions/orchestrator")
    }

    /// The proven orchestrator runs beside the session `s`.
    fn starts_the_role(rig: &Rig) {
        let dir = role_dir(rig);
        fs::create_dir_all(&dir).expect("SETUP: the session of the orchestrator");
        let start = "exec sleep 600";
        rig.tmux(&["new-session", "-d", "-s", "orchestrator", start]);
        let option = "@ae_session_uuid";
        rig.tmux(&["set-option", "-t", "orchestrator", option, ROLE_UUID]);
        let root = rig.root.display();
        let role = role_rows(&rig.root);
        write(
            dir.join("meta"),
            format!(
                "schema=2\nsession=orchestrator\nsession_id={ROLE_UUID}\nmode=local\n\
                 layout=vertical\ntmux_server_kind=socket\ntmux_server={root}/sock\n\
                 seat.main=chief\nprofile.main=fake\nagent_bin.main=claude\n\
                 launch_id.main=start-role\nwork_dir={root}\nconfig={root}/config\n{role}"
            ),
        );
        write(dir.join("events.jsonl"), "");
    }

    /// How many rows in the journal of `dir` tell the owner something.
    fn owner_rows(dir: &Path) -> usize {
        text(dir.join("events.jsonl"))
            .lines()
            .filter_map(|line| Event::parse_line(line).ok())
            .filter(|row| row.action == "chat" && row.target.is_none())
            .count()
    }

    /// The phone heard of the lead once, through the journal in `heard`, and `silent` has nothing
    /// for it. The message is about something that began at `from` or later.
    #[track_caller]
    fn phone_heard_once(heard: &Path, silent: &Path, from: i64) -> String {
        let told = phone_gets(heard, "");
        assert_eq!(told.len(), 1, "one message: {told:?}");
        let twice = phone_gets(silent, "");
        assert!(twice.is_empty(), "in both journals: {twice:?}");
        let said = told[0].clone();
        // A possessive `'s` is not the name of the session.
        let words: Vec<&str> = said
            .split(|at: char| !at.is_alphanumeric() && at != '\'' && at != '’')
            .collect();
        for name in ["s", "lead"] {
            assert!(words.contains(&name), "it names {name}: {said}");
        }
        let minutes = from / 60..=Timestamp::now().epoch() / 60;
        let times: Vec<String> = minutes
            .map(|at| format!("{:02}:{:02}", at / 60 % 24, at % 60))
            .collect();
        let since = said
            .split("since ")
            .skip(1)
            .any(|rest| times.iter().any(|time| rest.contains(time)));
        assert!(since, "since when, in UTC: {said}");
        let lower = said.to_lowercase();
        let helps = ["attach", "answer", "check", "look", "clear", "send"];
        assert!(
            helps.iter().any(|word| lower.contains(word)),
            "what helps: {said}"
        );
        said
    }

    /// Kills: a line that stays in a session which the bridge does not cover, one in both journals,
    /// and one for each cycle or each watchdog because the memory of it went away with the row.
    #[test]
    fn a_held_prompt_of_any_session_reaches_the_phone_once() {
        let mut rig = heldprompt_rig("reach-prompt");
        starts_the_role(&rig);
        let role = role_dir(&rig);
        let from = Timestamp::now().epoch() - 301;
        heldprompt_seed(&rig, 301, "human-prompt", HELDPROMPT_SUMMARY);
        rig.start_stepped();
        rig.until_within("a line for the phone", Duration::from_secs(10), || {
            owner_rows(&role) > 0
        });
        rig.wait_five_cycles();
        rig.stop();
        rig.start_stepped();
        rig.wait_five_cycles();
        rig.stop();
        let said = phone_heard_once(&role, &rig.dir, from);
        assert!(said.contains("Quick safety check"), "what blocks: {said}");
    }

    /// Five minutes ago the lead said `done`. Since then three messages of the watchdog were
    /// refused, so its next cycle books the seat as unreachable.
    fn seeds_three_refusals(rig: &Rig) -> i64 {
        write(
            rig.root.join("config"),
            "[workspace]\nauto_trust = off\nquota = off\nauto_upgrade = off\ntheme = off\nmotion = off\n",
        );
        rig.replace_meta("idle_nudge_secs", "1");
        rig.replace_meta("done_confirmations", "2");
        rig.repaint(BLIND);
        let from = Timestamp::now().epoch() - 300;
        let journal = rig.dir.join("events.jsonl");
        let mut rows = text(&journal);
        let ts = Timestamp::from_epoch(from);
        writeln!(
            rows,
            r#"{{"ts":"{ts}","actor":"lead","actor_slot":"main","actor_session":"s","actor_session_id":"{UUID}","action":"state","ref":"done","summary":"the plan is written"}}"#
        )
        .expect("SETUP: the row of the lead");
        for later in [60, 120, 180] {
            let ts = Timestamp::from_epoch(from + later);
            writeln!(
                rows,
                r#"{{"ts":"{ts}","actor":"watchdog","action":"done-challenge","target":"lead","target_slot":"main","target_session":"s","target_session_id":"{UUID}","ref":"start-one","summary":"[unconfirmed] confirmation 1/2; refused pre-paste: composer unreadable"}}"#
            )
            .expect("SETUP: a refused message");
        }
        write(&journal, rows);
        from
    }

    /// The watchdog of `s` books the unreachable lead, runs on, and starts again.
    fn books_an_unreachable_lead(rig: &mut Rig) {
        let is_booked = |row: &Event| {
            let why = row.summary.as_deref().unwrap_or_default();
            row.action == "alert" && why.starts_with("nudge unreachable/occupied")
        };
        for _ in 0..2 {
            let command = rig.watchdog("1").arg("--interval").arg("60");
            rig.spawn_stepped(command);
            rig.until("SETUP: the unreachable lead is booked", || {
                rig.events().iter().any(is_booked)
            });
            rig.wait_five_cycles();
            rig.stop();
        }
        let booked = rig.events().iter().filter(|row| is_booked(row)).count();
        assert_eq!(booked, 1, "SETUP: one episode");
        assert!(rig.wire().is_empty(), "SETUP: nothing reached the tool");
    }

    /// Kills: silence toward the owner, a second message from each cycle or each watchdog, one in
    /// both journals, and one that needs an orchestrator.
    #[test]
    fn an_unreachable_lead_is_told_to_the_owner_once() {
        for has_a_role in [true, false] {
            let mut rig = Rig::new(&format!("reach-seat-{has_a_role}"), "codex", "normal");
            if has_a_role {
                starts_the_role(&rig);
            }
            let from = seeds_three_refusals(&rig);
            books_an_unreachable_lead(&mut rig);
            let role = role_dir(&rig);
            if has_a_role {
                phone_heard_once(&role, &rig.dir, from);
            } else {
                phone_heard_once(&rig.dir, &role, from);
            }
        }
    }

    /// Kills: a claim that only a row makes, while `ae brief` still says that nobody is needed, and
    /// one that takes the word `unreachable` out of `ae list`.
    #[test]
    fn ae_brief_names_an_unreachable_lead_as_a_need_of_the_owner() {
        let mut rig = Rig::new("reach-brief", "codex", "normal");
        seeds_three_refusals(&rig);
        books_an_unreachable_lead(&mut rig);
        let (code, out, err) = rig.invoke(rig.environment().arg("brief").arg("s"), "reach-brief");
        assert_eq!(code, 0, "{err}");
        let (_, needs) = out.split_once("  needs you:").expect("the needs");
        let is_claimed = needs
            .lines()
            .skip(1)
            .take_while(|row| row.starts_with("    "))
            .any(|row| row.trim_start().starts_with("lead "));
        assert!(is_claimed, "the lead needs the owner: {out}");
        let (code, out, err) = rig.invoke(rig.environment().arg("list"), "reach-list");
        assert_eq!(code, 0, "{err}");
        assert!(out.contains("unreachable"), "{out}");
    }
}
