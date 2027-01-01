// Frozen deadalert acceptance: when nobody of the lead pair lives any more, the owner gets ONE
// chat row where the phone reads it. Included at the end of `deadnotify_impl.rs`, so it is a
// module of `watchdog_daemon::tests`.
//
// The real cycle runs over a private tmux server on a synthetic clock (`run_with_clock`): no cell
// waits for the 15 minutes. The only stand-in is the external send helper, which books what the
// real one books. Each fixture has a state root of its own, `<rig>/home/sessions/<name>`: the
// product must find the orchestrator beside the watched session, never through the environment.

mod deadalert {
    #![allow(
        clippy::disallowed_methods,
        reason = "the fixtures write only below their own private state root"
    )]

    use super::super::{Carry, Cycle, SendHelper, read_events};
    use super::demo_cycle;
    use crate::events::Event;
    use crate::inventory::ServerId;
    use crate::meta::{Meta, Selector};
    use crate::time::Timestamp;
    use crate::watchdog::CycleClock;
    use std::cell::Cell;
    use std::fmt::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// Who writes the owner's row, and the receipt in the session's own journal.
    const ROW_ACTOR: &str = "ae:dead-lead";
    const RECEIPT: &str = "dead-owner-notice";
    /// The watched session, which the private server is born with, and the orchestrator's.
    const WATCHED: &str = "current";
    const ORCHESTRATOR: &str = "orchestrator";
    /// The bridge's label, which names no session, so that a row must do it.
    const LABEL: &str = "label";
    /// Awake seconds after the first sight of the death, all inside the grace of 900.
    const INSIDE: [u32; 5] = [0, 240, 480, 720, 840];
    /// The first cycle past the grace.
    const PAST: u32 = 960;
    const LIVE: [&str; 3] = ["/bin/sh", "-c", "sleep 600; :"];
    /// `Fleet::told`: messages from the orchestrator's journal and from the watched one, receipts.
    const NOTHING: [usize; 3] = [0, 0, 0];
    const ONE_ON_THE_PHONE: [usize; 3] = [1, 0, 1];

    /// What stands at the name of the orchestrator's session.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Phone {
        /// The proven role, and its session runs.
        Runs,
        /// The proven role, and its session does not run.
        Stopped,
        /// A running session of that name that has no role.
        Unproven,
    }

    /// How one cycle reads the world.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Sight {
        Clear,
        /// The pane enumeration fails.
        NoServer,
        /// No recorded binary, so the process reading is unknown.
        NoBinary,
    }

    struct Seat {
        session: &'static str,
        slot: &'static str,
        name: &'static str,
        pane: String,
    }

    struct Fleet {
        rig: crate::transport::quietwd_spec::Rig,
        home: PathBuf,
        watched: PathBuf,
        phone: PathBuf,
        helper: SendHelper,
        no_server: ServerId,
        seats: Vec<Seat>,
        auto: crate::autoreseat::Settings,
        wall: i64,
        mono: Instant,
        /// Seconds the host slept: the wall clock has them, the awake clock has not.
        slept: Cell<i64>,
    }

    fn must<T, E: std::fmt::Debug>(result: Result<T, E>, what: &str) -> T {
        result.unwrap_or_else(|why| panic!("fixture: {what}: {why:?}"))
    }

    /// The external helper: it books the delivery as the real one does, and succeeds.
    fn stand_in(path: &Path) {
        let text = concat!(
            "#!/bin/sh\n",
            "printf '{\"ts\":\"%s\",\"actor\":\"watchdog\",\"action\":\"%s\",\"target\":\"%s\",\"ref\":\"%s\",\"summary\":\"%s\"}\\n' ",
            "\"$(date -u +%Y-%m-%dT%H:%M:%SZ)\" \"$_AE_EVENT_ACTION\" \"$1\" \"$_AE_EVENT_REF\" \"$_AE_EVENT_SUMMARY\" >> \"$(dirname \"$0\")/events.jsonl\"\n"
        );
        must(std::fs::write(path, text), "the external helper");
        let mode = std::fs::Permissions::from_mode(0o755);
        must(std::fs::set_permissions(path, mode), "the helper mode");
    }

    /// A file that refuses every append until this is dropped, also when the cell fails.
    struct ReadOnly(PathBuf);

    impl ReadOnly {
        fn new(path: &Path) -> Self {
            let mode = std::fs::Permissions::from_mode(0o444);
            must(std::fs::set_permissions(path, mode), "the read-only mode");
            Self(path.to_owned())
        }
    }

    impl Drop for ReadOnly {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644));
        }
    }

    /// The bridge over the journal in `dir`, as it reads the orchestrator's session.
    fn bridge(dir: &Path) -> crate::telegram::Outbound {
        let watch = crate::telegram::Watch {
            pair: vec!["chief".to_owned()],
            since: 0,
            echoes: crate::telegram::Echoes::default(),
        };
        crate::telegram::Outbound::watching(dir, LABEL, watch)
    }

    impl Fleet {
        /// A watched session whose seats all live: `captain`, and what `others` names.
        fn new(tag: &str, others: &[(&'static str, &'static str)], phone: Phone) -> Self {
            let rig = crate::transport::quietwd_spec::Rig::new(tag);
            let home = rig.path("home");
            let watched = home.join("sessions").join(WATCHED);
            let orchestrator = home.join("sessions").join(ORCHESTRATOR);
            for dir in [&watched, &orchestrator] {
                must(std::fs::create_dir_all(dir), "a session directory");
            }
            stand_in(&watched.join("send"));
            let mut fleet = Self {
                no_server: ServerId::Selected(Selector::Socket(rig.path("no-server"))),
                seats: Vec::new(),
                auto: crate::autoreseat::settings(None),
                wall: Timestamp::now().epoch(),
                mono: Instant::now(),
                slept: Cell::new(0),
                helper: SendHelper::for_session(&watched),
                phone: orchestrator,
                watched,
                home,
                rig,
            };
            // A window without an agent keeps the session when its last agent pane goes.
            fleet.window();
            let main = fleet.rig.pane.clone();
            fleet.seat(WATCHED, ("main", "captain"), main);
            for seat in others {
                let pane = fleet.window();
                fleet.seat(WATCHED, *seat, pane);
            }
            fleet.record();
            if phone != Phone::Stopped {
                let (_, _, pane) = fleet.rig.add_session(ORCHESTRATOR);
                fleet.seat(ORCHESTRATOR, ("main", "chief"), pane);
            }
            fleet.orchestrator(phone);
            fleet
        }

        fn window(&self) -> String {
            let mut words = vec![
                "new-window",
                "-d",
                "-t",
                "=current:",
                "-P",
                "-F",
                "#{pane_id}",
            ];
            words.extend(LIVE);
            self.rig.must(&words).trim().to_owned()
        }

        fn seat(
            &mut self,
            session: &'static str,
            (slot, name): (&'static str, &'static str),
            pane: String,
        ) {
            for (option, value) in [("@ae_agent", name), ("@ae_slot", slot)] {
                self.rig
                    .must(&["set-option", "-p", "-t", &pane, option, value]);
            }
            self.seats.push(Seat {
                session,
                slot,
                name,
                pane,
            });
            self.revive(name);
        }

        fn server_rows(&self) -> String {
            let ServerId::Selected(Selector::Socket(socket)) = &self.rig.server else {
                panic!("fixture: the private server is a socket");
            };
            format!(
                "tmux_server_kind=socket\ntmux_server={}\n",
                socket.display()
            )
        }

        fn has_pair(&self) -> bool {
            self.seats.iter().any(|seat| seat.slot == "worker.0")
        }

        /// The watched session's meta, from the seats it has now.
        fn record(&self) {
            let layout = if self.has_pair() {
                "lead-pair"
            } else {
                "lead-solo"
            };
            let mut rows = format!(
                "schema=2\nsession={WATCHED}\nmode=local\nlayout={layout}\n\
                 session_id=11111111-1111-4111-8111-1111111111d1\n{}",
                self.server_rows()
            );
            for seat in self.seats.iter().filter(|seat| seat.session == WATCHED) {
                let (slot, name) = (seat.slot, seat.name);
                let _ = writeln!(
                    rows,
                    "seat.{slot}={name}\nagent_bin.{slot}=sleep\nlaunch_id.{slot}={name}-1"
                );
            }
            let meta = crate::store::open(&self.watched).meta_path();
            must(std::fs::write(meta, rows), "the watched meta");
        }

        /// The orchestrator's meta, and the proof that the fixture is what `phone` says.
        fn orchestrator(&self, phone: Phone) {
            let role = if phone == Phone::Unproven {
                String::new()
            } else {
                let overlay = self.home.join(crate::meta::SEAT_CONFIG_FILE);
                format!("meta_agent=true\nlocal_config={}\n", overlay.display())
            };
            let rows = format!(
                "schema=2\nsession={ORCHESTRATOR}\nmode=local\nlayout=lead-solo\n\
                 session_id=22222222-2222-4222-8222-2222222222d2\n{}{role}\
                 seat.main=chief\nagent_bin.main=sleep\nlaunch_id.main=chief-1\n",
                self.server_rows()
            );
            let meta = crate::store::open(&self.phone).meta_path();
            must(std::fs::write(meta, &rows), "the orchestrator's meta");
            assert_eq!(
                (
                    crate::meta::is_seat(rows.as_bytes(), &self.home),
                    crate::transport::session_exists(&self.rig.server, ORCHESTRATOR)
                ),
                (phone != Phone::Unproven, phone != Phone::Stopped),
                "fixture: {phone:?}"
            );
        }

        fn pane(&self, name: &str) -> &str {
            let Some(seat) = self.seats.iter().find(|seat| seat.name == name) else {
                panic!("fixture: no seat {name}");
            };
            &seat.pane
        }

        fn show(&self, pane: &str, format: &str) -> String {
            self.rig
                .must(&["display-message", "-p", "-t", pane, format])
                .trim()
                .to_owned()
        }

        /// Respawn the seat's pane and wait until the process table shows what it became.
        fn respawn(&self, name: &str, command: &[&str], lives: bool) {
            let pane = self.pane(name);
            let before = self.show(pane, "#{pane_pid}");
            let mut words = vec!["respawn-pane", "-k", "-t", pane];
            words.extend_from_slice(command);
            self.rig.must(&words);
            let end = Instant::now() + Duration::from_mins(1);
            loop {
                let shown = self.show(pane, "#{pane_pid}");
                let front = self.show(pane, "#{pane_current_command}");
                if shown != before
                    && let Ok(pid) = shown.parse::<u32>()
                    && let Some(table) = crate::procs::snapshot()
                    && table.iter().any(|row| row.pid == pid)
                    && crate::procs::has_descendant_named(&table, pid, "sleep") == lives
                    && (lives || crate::watchdog::command_is_shell(&front))
                {
                    return;
                }
                assert!(
                    Instant::now() < end,
                    "fixture: {name} never settled (lives: {lives}): {front}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        /// The seat's tool ends and its pane falls back to the shell.
        fn die(&self, name: &str) {
            self.respawn(name, &["/bin/sh"], false);
        }

        fn revive(&self, name: &str) {
            self.respawn(name, &LIVE, true);
        }

        fn lose_pane(&self, name: &str) {
            self.rig.must(&["kill-pane", "-t", self.pane(name)]);
        }

        fn cycle_of(&self, session: &'static str, sight: Sight) -> Cycle<'_> {
            let own = session == ORCHESTRATOR;
            let dir = if own { &self.phone } else { &self.watched };
            let server = if sight == Sight::NoServer {
                &self.no_server
            } else {
                &self.rig.server
            };
            let mut cycle = demo_cycle(dir, &self.helper, server);
            cycle.session = session;
            cycle.meta_agent = own;
            cycle.lead_pair = !own && self.has_pair();
            cycle.auto = self.auto.clone();
            cycle.knobs.quota_aware = false;
            cycle.knobs.quota_every_secs = 0;
            cycle.knobs.idle_nudge_secs = 0;
            cycle.knobs.stale_secs = 1_000_000;
            cycle.knobs.sweep.sweep_secs = 0;
            let bytes = must(crate::meta::read_bytes(dir), "the meta");
            let meta = Meta::parse(&String::from_utf8_lossy(&bytes));
            cycle.roster = meta.roster().to_vec();
            for entry in &mut cycle.roster {
                let launch = format!("{}-1", entry.name);
                cycle
                    .launch_ids
                    .push((entry.slot.clone(), launch.as_str().into()));
                if sight == Sight::NoBinary {
                    entry.binary = None;
                }
            }
            cycle
        }

        /// One cycle of `session`'s watchdog, `at` awake seconds after the fixture's start.
        fn pass_as(&self, carry: &mut Carry, at: u32, session: &'static str, sight: Sight) {
            let clock = CycleClock {
                wall: self.wall + self.slept.get() + i64::from(at),
                mono: self.mono + Duration::from_secs(u64::from(at)),
            };
            let mut err = Vec::new();
            let ran = self
                .cycle_of(session, sight)
                .run_with_clock(carry, clock, || {}, &mut err);
            assert!(
                ran.is_ok(),
                "the cycle at {at}: {ran:?}, {}",
                String::from_utf8_lossy(&err)
            );
        }

        fn pass(&self, carry: &mut Carry, at: u32) {
            self.pass_as(carry, at, WATCHED, Sight::Clear);
        }

        /// The cycles inside a grace that starts at `from`: none of them tells the owner anything.
        fn inside(&self, carry: &mut Carry, from: u32) {
            let before = self.told();
            for at in INSIDE {
                self.pass(carry, from + at);
                assert_eq!(self.told(), before, "{at} s into the grace from {from}");
            }
        }

        fn past(&self, carry: &mut Carry, from: u32) {
            self.inside(carry, from);
            self.pass(carry, from + PAST);
        }

        /// Every message the bridge itself makes of the journal in `dir`, whoever wrote it.
        fn rows(dir: &Path) -> Vec<String> {
            let bridge = bridge(dir);
            let journal = crate::store::open(dir).container();
            crate::event_text::read_lines(&journal)
                .into_iter()
                .filter_map(|line| match bridge.wanted(line) {
                    crate::telegram::Wanted::Send(message) => Some(message),
                    crate::telegram::Wanted::Skip | crate::telegram::Wanted::Stale => None,
                })
                .collect()
        }

        fn told(&self) -> [usize; 3] {
            [
                Self::rows(&self.phone).len(),
                Self::rows(&self.watched).len(),
                self.records(RECEIPT).len(),
            ]
        }

        fn records(&self, action: &str) -> Vec<Event> {
            let mut events = read_events(&self.watched);
            events.retain(|event| event.action == action);
            events
        }

        /// The proof that the watchdog itself read `name` as dead.
        fn assert_alerted(&self, name: &str) {
            assert!(
                self.records("alert")
                    .iter()
                    .any(|event| event.target.as_deref() == Some(name)),
                "fixture: the watchdog has booked the death of {name}"
            );
        }
    }

    /// The text of the one row in the journal in `dir`, proven to be of this kind.
    fn only_row(dir: &Path) -> String {
        let rows = Fleet::rows(dir);
        assert_eq!(rows.len(), 1, "one row: {rows:?}");
        let Some((head, body)) = rows[0].split_once('\n') else {
            panic!("a row without a body: {rows:?}");
        };
        assert_eq!(head, format!("[{LABEL}] {ROW_ACTOR}"));
        body.to_owned()
    }

    /// What the row says before the command: the session, who died and how.
    fn before<'a>(row: &'a str, command: &str) -> &'a str {
        let Some((said, _)) = row.split_once(command) else {
            panic!("no command {command}: {row}");
        };
        said
    }

    fn assert_shell_row(row: &str, dead: &[&str]) {
        let said = before(row, "ae @current relaunch captain");
        for word in dead.iter().chain(&[WATCHED, "shell"]) {
            assert!(said.contains(word), "{word} before the command: {row}");
        }
    }

    /// The end of a row on the phone. An answer that repeats its words is what the
    /// orchestrator's bound stop accepts as the owner's words for this session.
    fn assert_answer_sentence(row: &str) {
        let Some((_, answer)) = row.split_once("answer here: ") else {
            panic!("no answer sentence: {row}");
        };
        assert!(answer.contains("resume"), "{row}");
        let accepted = crate::relay::words_name(answer, "stop", WATCHED).is_ok();
        assert!(accepted, "{row}");
    }

    #[test]
    fn a1_the_only_lead_at_its_shell_past_the_grace_is_one_row_on_the_phone() {
        let fleet = Fleet::new("da-a1", &[], Phone::Runs);
        let mut carry = Carry::new();
        fleet.die("captain");
        fleet.inside(&mut carry, 0);
        fleet.assert_alerted("captain");
        // Fifteen awake minutes, not a cycle more.
        for at in [900, PAST] {
            fleet.pass(&mut carry, at);
            assert_eq!(fleet.told(), ONE_ON_THE_PHONE, "at {at}");
        }
        let row = only_row(&fleet.phone);
        assert_shell_row(&row, &["captain"]);
        assert_answer_sentence(&row);
    }

    #[test]
    fn a2_a_living_worker_does_not_keep_the_owner_uninformed() {
        // Wrong implementation caught: the wait ends while any agent of the session lives.
        let fleet = Fleet::new("da-a2", &[("spawned.0", "builder")], Phone::Runs);
        fleet.die("captain");
        fleet.past(&mut Carry::new(), 0);
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE);
        assert_shell_row(&only_row(&fleet.phone), &["captain"]);
        let notices = fleet.records("dead-notice");
        assert!(notices.is_empty(), "a worker is not told: {notices:?}");
    }

    #[test]
    fn a3_both_of_a_pair_are_one_row_and_the_grace_starts_with_the_second_death() {
        let fleet = Fleet::new("da-a3", &[("worker.0", "mate")], Phone::Runs);
        let mut carry = Carry::new();
        fleet.die("captain");
        for at in [0, 240, 480] {
            fleet.pass(&mut carry, at);
        }
        fleet.die("mate");
        fleet.past(&mut carry, 540);
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE);
        let row = only_row(&fleet.phone);
        assert_shell_row(&row, &["captain", "mate"]);
        assert_answer_sentence(&row);
    }

    #[test]
    fn a4_a_lost_pane_names_stop_and_start_and_never_relaunch() {
        // `relaunch` refuses a seat without a pane, so the row must not send the owner there.
        let fleet = Fleet::new("da-a4", &[], Phone::Runs);
        fleet.lose_pane("captain");
        fleet.past(&mut Carry::new(), 0);
        fleet.assert_alerted("captain");
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE);
        let row = only_row(&fleet.phone);
        let said = before(&row, "ae stop current");
        for word in ["captain", WATCHED, "pane"] {
            assert!(said.contains(word), "{word} before the command: {row}");
        }
        assert!(!said.contains("shell"), "its pane is gone: {row}");
        assert!(!row.contains("relaunch"), "{row}");
        let after = &row[said.len() + "ae stop current".len()..];
        assert!(after.contains("ae current"), "stop, then start: {row}");
        assert_answer_sentence(&row);
    }

    #[test]
    fn a5_without_a_running_proven_orchestrator_the_row_stays_in_the_session() {
        for phone in [Phone::Stopped, Phone::Unproven] {
            let fleet = Fleet::new("da-a5", &[], phone);
            fleet.die("captain");
            fleet.past(&mut Carry::new(), 0);
            assert_eq!(fleet.told(), [0, 1, 1], "{phone:?}");
            let row = only_row(&fleet.watched);
            assert_shell_row(&row, &["captain"]);
            // Nobody in that session could act on an answer.
            let offer = row.to_lowercase().contains("answer here");
            assert!(!offer, "{phone:?}: {row}");
        }
    }

    #[test]
    fn a6_a_living_partner_is_told_once_and_the_owner_is_not() {
        for (dead, partner) in [("captain", "mate"), ("mate", "captain")] {
            let fleet = Fleet::new("da-a6", &[("worker.0", "mate")], Phone::Runs);
            fleet.die(dead);
            fleet.past(&mut Carry::new(), 0);
            fleet.assert_alerted(dead);
            assert_eq!(fleet.told(), NOTHING, "{partner} can act");
            let notices: Vec<_> = fleet
                .records("dead-notice")
                .into_iter()
                .map(|event| (event.target, event.reference))
                .collect();
            assert_eq!(
                notices,
                [(Some(partner.to_owned()), Some(dead.to_owned()))],
                "one notice, to the partner"
            );
        }
    }

    #[test]
    fn a7_a_row_that_could_not_be_written_is_written_later_and_once() {
        let fleet = Fleet::new("da-a7", &[], Phone::Runs);
        let mut carry = Carry::new();
        // A directory at the journal's name refuses every append.
        let journal = crate::store::open(&fleet.phone).events_path();
        must(std::fs::create_dir(&journal), "the refused journal");
        fleet.die("captain");
        fleet.past(&mut carry, 0);
        fleet.pass(&mut carry, 1020);
        assert_eq!(fleet.told(), NOTHING, "no row, so no receipt");
        must(std::fs::remove_dir(&journal), "the journal is free");
        for at in [1080, 1140, 1380] {
            fleet.pass(&mut carry, at);
            assert_eq!(fleet.told(), ONE_ON_THE_PHONE, "at {at}");
        }
    }

    #[test]
    fn b1_neither_more_cycles_nor_a_new_watchdog_repeat_the_row() {
        let fleet = Fleet::new("da-b1", &[], Phone::Runs);
        let mut carry = Carry::new();
        fleet.die("captain");
        fleet.past(&mut carry, 0);
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE);
        for at in [1020, 1980, 2940] {
            fleet.pass(&mut carry, at);
        }
        fleet.past(&mut Carry::new(), 3000);
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE);
    }

    #[test]
    fn b2_a_lead_that_came_back_and_died_again_is_a_second_row() {
        let fleet = Fleet::new("da-b2", &[], Phone::Runs);
        let mut carry = Carry::new();
        fleet.die("captain");
        fleet.past(&mut carry, 0);
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE);
        fleet.revive("captain");
        fleet.pass(&mut carry, 1020);
        fleet.die("captain");
        fleet.past(&mut carry, 1080);
        assert_eq!(fleet.told(), [2, 0, 2]);
    }

    #[test]
    fn b3_a_receipt_that_could_not_be_written_repeats_no_row_and_is_written_later() {
        // Wrong implementation caught: the missing receipt alone decides that the owner is untold.
        let fleet = Fleet::new("da-b3", &[], Phone::Runs);
        let mut carry = Carry::new();
        fleet.die("captain");
        fleet.inside(&mut carry, 0);
        // The watched journal can be read and refuses every append. The phone's takes the row.
        let journal = crate::store::open(&fleet.watched).events_path();
        let refusing = ReadOnly::new(&journal);
        let refused = std::fs::OpenOptions::new().append(true).open(&journal);
        assert!(refused.is_err(), "fixture: the journal refuses an append");
        for at in [900, 960, 1860] {
            fleet.pass(&mut carry, at);
            assert_eq!(fleet.told(), [1, 0, 0], "a row without a receipt, {at}");
        }
        drop(refusing);
        fleet.pass(&mut carry, 1920);
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE, "the first writable cycle");
        fleet.past(&mut Carry::new(), 1980);
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE, "a new watchdog reads it");
    }

    #[test]
    fn c1_a_dead_worker_is_no_row_for_the_owner() {
        let fleet = Fleet::new("da-c1", &[("spawned.0", "builder")], Phone::Runs);
        fleet.die("builder");
        fleet.past(&mut Carry::new(), 0);
        fleet.assert_alerted("builder");
        assert_eq!(fleet.told(), NOTHING);
    }

    #[test]
    fn c2_a_lead_that_is_back_within_the_grace_starts_it_again() {
        let fleet = Fleet::new("da-c2", &[], Phone::Runs);
        let mut carry = Carry::new();
        fleet.die("captain");
        for at in [0, 240, 480, 720] {
            fleet.pass(&mut carry, at);
        }
        fleet.assert_alerted("captain");
        fleet.revive("captain");
        fleet.pass(&mut carry, 840);
        assert_eq!(fleet.records("dead-cleared").len(), 1, "fixture: it lives");
        fleet.die("captain");
        fleet.inside(&mut carry, 900);
        assert_eq!(fleet.told(), NOTHING);
    }

    #[test]
    fn c3_a_new_watchdog_waits_the_whole_grace_again_and_then_tells() {
        let fleet = Fleet::new("da-c3", &[], Phone::Runs);
        fleet.die("captain");
        fleet.inside(&mut Carry::new(), 0);
        fleet.past(&mut Carry::new(), 900);
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE, "late, never lost");
    }

    #[test]
    fn c4_an_unknown_reading_and_a_failed_enumeration_tell_nothing() {
        let fleet = Fleet::new("da-c4", &[], Phone::Runs);
        fleet.die("captain");
        let mut unknown = Carry::new();
        for at in INSIDE.into_iter().chain([PAST, 1200]) {
            fleet.pass_as(&mut unknown, at, WATCHED, Sight::NoBinary);
            assert_eq!(fleet.told(), NOTHING, "never proven dead, {at}");
        }
        // Read as dead through the grace, and not read in the cycle that would tell.
        for (from, sight) in [(1260, Sight::NoServer), (3000, Sight::NoBinary)] {
            let mut carry = Carry::new();
            fleet.inside(&mut carry, from);
            fleet.assert_alerted("captain");
            fleet.pass_as(&mut carry, from + PAST, WATCHED, sight);
            assert_eq!(fleet.told(), NOTHING, "not read as dead in this cycle");
        }
    }

    #[test]
    fn c5_an_automatic_move_in_flight_is_no_death() {
        let mut fleet = Fleet::new("da-c5", &[], Phone::Runs);
        fleet.auto = crate::autoreseat::settings_in(
            &fleet.home.join("config"),
            "[workspace]\nauto_reseat = all\n",
        );
        let key = Timestamp::from_epoch(fleet.wall - 60);
        let book = |at: i64, action: &str, rest: &str| {
            let ts = Timestamp::from_epoch(at);
            let line = format!(
                "{{\"ts\":\"{ts}\",\"actor\":\"watchdog\",\"action\":\"{action}\",\"target\":\"captain\"{rest}}}\n"
            );
            let booked = crate::store::open(&fleet.watched).append_event(&line);
            must(booked, "a watchdog record");
        };
        book(key.epoch(), "limit", "");
        fleet.die("captain");
        let mut carry = Carry::new();
        for at in INSIDE.into_iter().chain([PAST, 1200]) {
            // Each cycle finds the move started five seconds ago, inside its own bound.
            let now = fleet.wall + i64::from(at);
            let attempt = crate::autoreseat::ATTEMPT_ACTION;
            book(now - 5, attempt, &format!(",\"ref\":\"{key}\""));
            let events = read_events(&fleet.watched);
            let seat = (WATCHED, "main", "captain");
            assert!(
                crate::autoreseat::in_flight(&fleet.auto, &events, seat, now),
                "fixture: the move is in flight at {at}"
            );
            fleet.pass(&mut carry, at);
            assert_eq!(fleet.told(), NOTHING, "at {at}");
        }
    }

    #[test]
    fn c6_a_stopped_session_and_a_retired_worker_tell_nothing() {
        let mut fleet = Fleet::new("da-c6", &[("spawned.0", "builder")], Phone::Runs);
        fleet.lose_pane("builder");
        fleet.seats.retain(|seat| seat.name != "builder");
        fleet.record();
        let mut carry = Carry::new();
        fleet.past(&mut carry, 0);
        assert_eq!(
            fleet.told(),
            NOTHING,
            "the lead lives, the worker is retired"
        );

        fleet.die("captain");
        fleet.inside(&mut carry, 1020);
        fleet.assert_alerted("captain");
        fleet.rig.must(&["kill-session", "-t", "=current"]);
        for at in [1980, 2220] {
            fleet.pass(&mut carry, at);
            assert_eq!(fleet.told(), NOTHING, "the session is stopped, {at}");
        }
    }

    #[test]
    fn c7_the_orchestrators_own_death_is_no_row_of_this_kind() {
        // Its recovery by the other watchdogs and the bridge guard own that case.
        let fleet = Fleet::new("da-c7", &[], Phone::Runs);
        fleet.die("chief");
        let mut carry = Carry::new();
        for at in INSIDE.into_iter().chain([PAST, 1200]) {
            fleet.pass_as(&mut carry, at, ORCHESTRATOR, Sight::Clear);
        }
        let own = read_events(&fleet.phone);
        assert!(
            own.iter()
                .any(|event| event.action == "alert" && event.target.as_deref() == Some("chief")),
            "fixture: the watchdog has booked the death: {own:?}"
        );
        assert_eq!(fleet.told(), NOTHING);
        assert!(!own.iter().any(|event| event.action == RECEIPT), "{own:?}");
    }

    #[test]
    fn c8_the_sleep_of_the_host_is_no_part_of_the_grace() {
        let fleet = Fleet::new("da-c8", &[], Phone::Runs);
        let mut carry = Carry::new();
        fleet.die("captain");
        for at in [0, 240, 480] {
            fleet.pass(&mut carry, at);
        }
        // Two hours of sleep between two cycles that are one awake minute apart.
        fleet.slept.set(7200);
        for at in [540, 600, 720, 840] {
            fleet.pass(&mut carry, at);
            assert_eq!(fleet.told(), NOTHING, "{at} awake seconds");
        }
        let slept = fleet.records(crate::watchdog::HOST_SUSPENDED_ACTION);
        assert_eq!(slept.len(), 1, "fixture: the cycle saw the sleep");
        // Whether the wait goes on after the wake or starts again is left open: by a whole grace
        // after the wake the row is there.
        for at in [1080, 1320, 1500] {
            fleet.pass(&mut carry, at);
        }
        assert_eq!(fleet.told(), ONE_ON_THE_PHONE);
    }

    #[test]
    fn c9_the_bridge_forwards_the_row_and_not_the_alert() {
        let bridge = bridge(Path::new("no-session"));
        let now = Timestamp::now();
        let row = crate::tracked::chat_line_for(now, ROW_ACTOR, "", "", "no working lead");
        let crate::telegram::Wanted::Send(message) = bridge.wanted(row.as_bytes()) else {
            panic!("the row is forwarded: {row}");
        };
        assert!(message.contains("no working lead"), "{message}");
        let alert = format!(
            "{{\"ts\":\"{now}\",\"actor\":\"watchdog\",\"action\":\"alert\",\"target\":\"captain\",\"summary\":\"agent process dead\"}}"
        );
        assert!(
            matches!(
                bridge.wanted(alert.as_bytes()),
                crate::telegram::Wanted::Skip
            ),
            "the alert alone never reaches the phone"
        );
    }
}
