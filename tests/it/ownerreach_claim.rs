// Frozen ownerreach addendum. Include at EOF of tests/it/honestwords_spec.rs.
//
// Oracle: ruling A2 of 28 December 2026. A seat of a lead pair, or the orchestrator, that no message
// reaches claims the owner in the brief and in the overview. A spawned worker does not: it claims
// the seat that started it. A question that only the owner can answer (trust, permission, limit)
// wins over an older alert about reachability. The claim ends when the seat is reachable again.
//
// The tests read what the owner reads: the needs of the public card, the rendered brief, the
// rendered overview and the table of `ae list`. They do not pin the reason word of the claim.
//
// RED on `59d56f319`, which hides both the seat and the newer question behind `stale`:
// `an_unreachable_lead_or_colead_claims_the_owner`, `a_newer_question_for_the_owner_wins`,
// `an_answered_question_gives_the_claim_back` and `the_claim_ends_when_the_seat_is_reachable_again`.
// GREEN there, as guards on the change: the two others.
#[cfg(test)]
mod ownerreach_claim {
    use super::*;
    use ae::attention::Reason;
    use ae::brief::{Card, Need};

    const LEAD: (&str, &str) = ("main", "lead");
    const COLEAD: (&str, &str) = ("worker.0", "colead");
    const KID: (&str, &str) = ("spawned.0", "kid");

    const UNREACHABLE: &str = "nudge unreachable/occupied — 3 undelivered attempts (idle 5m)";
    const TRUST: &str = "Quick safety check: Is this a project you created or one you trust? — press: Enter to confirm · Esc to cancel — folder trust — attach to review and answer it";
    const PERMISSION: &str =
        "Do you want to proceed? — press: Esc to cancel — attach to answer it in the pane";
    const LIMIT: &str = "You've hit your session limit · resets 3pm";

    fn row(age: i64, members: &[(&str, &str)]) -> Event {
        let ts = Timestamp::from_epoch(NOW - age).to_string();
        let mut fields = vec![("ts".to_owned(), Value::str(ts))];
        for (name, text) in members {
            fields.push(((*name).to_owned(), Value::str(*text)));
        }
        Event::parse_line(&Value::Obj(fields).render()).expect("SETUP: a journal row")
    }

    /// A row of `actor` that is addressed to the seat `(slot, name)`.
    fn to((slot, name): (&str, &str), actor: &str, action: &str, text: &str, age: i64) -> Event {
        let members = [
            ("actor", actor),
            ("action", action),
            ("target", name),
            ("target_slot", slot),
            ("target_session", "one"),
            ("target_session_id", UUID),
            ("summary", text),
        ];
        row(age, &members)
    }

    /// The seat `(slot, name)` itself declares `state`.
    fn says((slot, name): (&str, &str), state: &str, age: i64) -> Event {
        let members = [
            ("actor", name),
            ("actor_slot", slot),
            ("actor_session", "one"),
            ("actor_session_id", UUID),
            ("action", "state"),
            ("ref", state),
            ("summary", "the plan is written"),
        ];
        row(age, &members)
    }

    /// The seat said `done`, and two minutes later no message reached it. That was ten minutes ago.
    fn unreachable(seat: (&str, &str)) -> Vec<Event> {
        vec![
            says(seat, "done", 720),
            to(seat, "watchdog", "alert", UNREACHABLE, 600),
        ]
    }

    /// The running session `one` with its lead pair and a spawned worker, each alive in its pane.
    fn session(events: Vec<Event>) -> SessionEntry {
        let meta = format!(
            "schema=2\nsession_id={UUID}\nlayout=lead-pair\nseat.main=lead\nprofile.main=demo\n\
             seat.worker.0=colead\nprofile.worker.0=demo\nseat.spawned.0=kid\n\
             profile.spawned.0=demo\n"
        );
        let drain = Drain {
            events,
            cursor: Cursor::default(),
            skipped: Vec::new(),
            drained: true,
        };
        let key = SessionKey::new("one", UUID);
        let snapshot = RecordSnapshot {
            meta: Some(Meta::parse(&meta)),
            meta_read: MetaRead::Parsed,
            events: Some(SessionRead::from_drain_in(&drain, key)),
            legacy_created_epoch: None,
        };
        let agents = [LEAD, COLEAD, KID].map(|(slot, _)| AgentRuntime {
            pane_id: None,
            slot: slot.to_owned(),
            alive: Some(true),
            alert: None,
            observed: HarnessState::Idle,
        });
        let runtime = SessionRuntime {
            status: Status::Running,
            branch: None,
            agents: Vec::from(agents),
        };
        ae::session::entry_from(&snapshot, "one", &runtime, now(), 1800)
    }

    fn card(entry: &SessionEntry) -> Card {
        let no_files = std::path::Path::new("/nonexistent/ae-ownerreach");
        ae::brief::card_for(entry, no_files, None, false, now(), None)
    }

    /// What the seat `name` needs from the owner: the reason, its age and its words.
    fn claim(card: &Card, name: &str) -> Option<(Reason, Option<i64>, String)> {
        card.human_needs().find_map(|need| match need {
            Need::Seat {
                owner,
                reason,
                age_secs,
                detail,
            } if owner == name => Some((*reason, *age_secs, detail.clone())),
            _ => None,
        })
    }

    /// The words of the rendered brief below "needs you:".
    fn brief_needs(card: &Card) -> String {
        let brief = ae::brief::render(std::slice::from_ref(card));
        let (_, needs) = brief.split_once("  needs you:").expect("the needs");
        let rows = needs.lines().skip(1);
        let rows = rows.take_while(|row| row.starts_with("    "));
        words(rows)
    }

    /// The words of the rendered overview below "NEEDS YOU".
    fn overview_needs(card: &Card) -> String {
        let view = ae::overview::render(std::slice::from_ref(card), "orchestrator");
        let rows = view.lines().skip_while(|row| *row != "NEEDS YOU").skip(1);
        words(rows.take_while(|row| !["WORKING", "INSTRUCTIONS", "QUIET"].contains(row)))
    }

    /// Rendered rows as one line, because a renderer wraps long words.
    fn words<'a>(rows: impl Iterator<Item = &'a str>) -> String {
        rows.flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Kills: an unreachable lead that both surfaces show as `needs you: none recorded`, a rule for
    /// the main seat only, and a claim without the time or without a word of why.
    #[test]
    fn an_unreachable_lead_or_colead_claims_the_owner() {
        for seat in [LEAD, COLEAD] {
            let name = seat.1;
            let card = card(&session(unreachable(seat)));
            let Some((_, age, detail)) = claim(&card, name) else {
                panic!("{name} needs the owner: {:?}", card.needs);
            };
            assert_eq!(age, Some(600), "{name}: since the alert");
            assert!(!detail.trim().is_empty(), "{name}: it says why");
            assert_eq!(card.human_needs().count(), 1, "{name}: only this seat");
            for shown in [brief_needs(&card), overview_needs(&card)] {
                let mut named = shown.split(' ');
                assert!(named.any(|word| word == name), "{name}: {shown}");
            }
        }
    }

    /// Kills: a claim of every unreachable seat. The owner cannot tell a worker what to do next.
    #[test]
    fn an_unreachable_worker_claims_no_human() {
        let entry = session(unreachable(KID));
        let card = card(&entry);
        assert_eq!(claim(&card, "kid"), None);
        assert_eq!(overview_needs(&card), "");
        let table = ae::listing::table_at(&[&entry], now());
        assert!(table.contains("unreachable"), "the list says it: {table}");
    }

    /// Kills: a claim of every `stale` lead. One that is only quiet for long can be reached.
    #[test]
    fn a_lead_that_is_only_quiet_claims_no_human() {
        for quiet in [
            "max nudges reached (idle 30m), needs attention",
            "not sweeping — stale overview",
        ] {
            let rows = vec![
                says(LEAD, "done", 720),
                to(LEAD, "watchdog", "alert", quiet, 600),
            ];
            let card = card(&session(rows));
            assert_eq!(claim(&card, "lead"), None, "{quiet}");
            assert_eq!(overview_needs(&card), "", "{quiet}");
        }
    }

    /// Kills: an alert of ten minutes ago that hides what the owner must answer now, for a lead and
    /// for a worker, and a brief that names the seat but not the question.
    #[test]
    fn a_newer_question_for_the_owner_wins() {
        for seat in [LEAD, COLEAD, KID] {
            for (action, question, reason) in [
                ("human-prompt", TRUST, Reason::Blocked),
                ("human-prompt", PERMISSION, Reason::Blocked),
                ("limit", LIMIT, Reason::Limit),
            ] {
                let mut rows = unreachable(seat);
                rows.push(to(seat, "watchdog", action, question, 60));
                let entry = session(rows);
                let card = card(&entry);
                let why = format!("{}: {question}: {:?}", seat.1, card.needs);
                let Some((shown, age, detail)) = claim(&card, seat.1) else {
                    panic!("the question needs the owner: {why}");
                };
                assert_eq!((shown, age), (reason, Some(60)), "{why}");
                assert!(detail.contains(question), "{why}");
                let begin: String = question.chars().take(20).collect();
                assert!(overview_needs(&card).contains(&begin), "{why}");
                let table = ae::listing::table_at(&[&entry], now());
                let mark = format!("attn:{}", reason.as_str());
                assert!(table.contains(&mark), "{why}: {table}");
            }
        }
    }

    /// Kills: a question that takes the alert away for good. The lead is still unreachable.
    #[test]
    fn an_answered_question_gives_the_claim_back() {
        let mut rows = unreachable(LEAD);
        rows.push(to(LEAD, "watchdog", "human-prompt", TRUST, 60));
        let gone = "the human-only prompt is gone from the pane";
        rows.push(to(LEAD, "watchdog", "human-prompt-cleared", gone, 30));
        let card = card(&session(rows));
        let Some((_, age, detail)) = claim(&card, "lead") else {
            panic!("the lead is still unreachable: {:?}", card.needs);
        };
        assert_eq!(age, Some(600), "since the alert");
        assert!(!detail.contains("Quick safety check"), "{detail}");
    }

    /// Kills: a claim that outlives the block, whichever proof of its end comes first.
    #[test]
    fn the_claim_ends_when_the_seat_is_reachable_again() {
        for seat in [LEAD, COLEAD] {
            for (why, end) in [
                (
                    "the watchdog says so",
                    to(seat, "watchdog", "alert-cleared", "reachable again", 30),
                ),
                (
                    "a message landed",
                    to(seat, "kid", "send", "please look at the build", 30),
                ),
                ("the seat wrote a row", says(seat, "working", 30)),
            ] {
                let mut rows = unreachable(seat);
                let before = card(&session(rows.clone()));
                assert!(claim(&before, seat.1).is_some(), "{}: it stands", seat.1);
                rows.push(end);
                let after = card(&session(rows));
                assert_eq!(claim(&after, seat.1), None, "{}: {why}", seat.1);
                assert_eq!(overview_needs(&after), "", "{}: {why}", seat.1);
            }
        }
    }
}
