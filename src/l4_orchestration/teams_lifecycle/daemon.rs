//! `_teams-run` — the daemon body: the owner lock, the pane proof, the owner
//! record, then the poll loop's two independent schedules.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::inventory::ServerId;
use crate::meta::Selector;
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::store;
use crate::teams::{Client, Effects, Live, Pumps, Worker, load_settings};
use crate::telegram::bridge::{Census, Machine, Paths};
use crate::telegram::routing::World;
use crate::transport;

use super::intent::{self, Intent};
use super::owner::{self, Owner};
use super::source::{self, SourceRead};
use super::{OWNER_LOCK, STAMP_OPTION, TEAMS, TMUX_SESSION, one_pane_is};

/// The daemon's usage line.
const RUN_USAGE: &str = "Usage: ae _teams-run <ae-home> [--config <file>] [--home <dir>] [--server-kind <kind>] [--server <value>] --stamp <uuid>";

/// How long the daemon waits for the owner lock before it refuses.
const OWNER_WAIT: Duration = Duration::from_secs(2);

/// The daemon's sleep slice: the clock is re-read at least this often.
const SLICE: Duration = Duration::from_secs(1);

/// How far back from the start a chat row still counts as new: the outbound
/// cutoff, as the Telegram bridge keeps it.
const OUTBOUND_BACKLOG_SECS: i64 = 600;

/// What `_teams-run` was handed.
struct Args {
    paths: Paths,
    server: ServerId,
    stamp: String,
}

impl Args {
    /// The daemon's argv after the subcommand, or `None` when it does not parse.
    fn parse(tail: &[String]) -> Option<Self> {
        let (ae_home, mut rest) = tail.split_first()?;
        let mut paths = Paths::under(ae_home);
        let (mut kind, mut value, mut stamp) = (String::new(), String::new(), String::new());
        while let [flag, given, after @ ..] = rest {
            match flag.as_str() {
                "--config" => paths.config = given.into(),
                "--home" => paths.home = given.into(),
                "--server-kind" => given.clone_into(&mut kind),
                "--server" => given.clone_into(&mut value),
                "--stamp" => given.clone_into(&mut stamp),
                _ => return None,
            }
            rest = after;
        }
        if !rest.is_empty() || stamp.is_empty() {
            return None;
        }
        let server = ServerId::from_typed_flags(&kind, &value).ok()?;
        Some(Self {
            paths,
            server,
            stamp,
        })
    }
}

/// The loop's two independent due times, in epoch seconds, and the proof of
/// an open connectivity episode.
///
/// Inbound runs the worker cycle and is next due after the larger of the poll
/// and the cycle's own retry; outbound runs the outbound pass and is next due
/// after the smaller of the poll and the pass's own due time. While an
/// episode is open, whichever schedule opened it, the proof cycle runs one
/// backoff step after the last call: it proves with the profile check and
/// never moves the inbound list's own due time. A clock that went back holds
/// no schedule past its last bound from now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Timers {
    pub(crate) inbound_due: i64,
    pub(crate) outbound_due: i64,
    pub(crate) poll: Duration,
    /// The inbound wait the last cycle set: the bound a backwards clock keeps.
    inbound_wait: i64,
    /// When the open episode's proof cycle is due; `None` while none is open.
    proof_due: Option<i64>,
}

/// Whole seconds as epoch arithmetic, saturating.
fn secs(duration: Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}

impl Timers {
    /// Both schedules due at `now`.
    pub(crate) fn new(now: i64, poll: Duration) -> Self {
        Self {
            inbound_due: now,
            outbound_due: now,
            poll,
            inbound_wait: secs(poll),
            proof_due: None,
        }
    }

    /// Run whatever is due at `now` — the worker cycle first, or else the
    /// proof cycle, then the outbound pass — and return when to wake next.
    pub(crate) fn step(
        &mut self,
        worker: &mut Worker,
        now: i64,
        world: &dyn World,
        effects: &dyn Effects,
        outbound: &mut dyn FnMut(&mut Worker, i64) -> Option<Duration>,
    ) -> i64 {
        let poll = secs(self.poll);
        self.inbound_due = self.inbound_due.min(now.saturating_add(self.inbound_wait));
        self.outbound_due = self.outbound_due.min(now.saturating_add(poll));
        self.proof_due = self.proof_due.map(|due| due.min(now.saturating_add(poll)));
        let mut cycled = false;
        if now >= self.inbound_due {
            let cycle = worker.cycle(now, world, effects);
            self.inbound_wait = poll.max(secs(cycle.retry_after));
            self.inbound_due = now.saturating_add(self.inbound_wait);
            cycled = true;
        } else if self.proof_due.is_some_and(|due| now >= due) {
            let _ = worker.proof_cycle(now, world, effects);
            cycled = true;
        }
        if now >= self.outbound_due {
            let next = outbound(worker, now).map_or(poll, |due| secs(due).min(poll));
            self.outbound_due = now.saturating_add(next);
        }
        // The next proof is one backoff step after a cycle, or after the
        // pass call that opened the episode. Any other step keeps the due
        // time: while an episode is open the pass is held and calls nothing.
        self.proof_due = match worker.reach_retry() {
            None => None,
            Some(retry) if cycled || self.proof_due.is_none() => {
                Some(now.saturating_add(secs(retry)))
            }
            Some(_) => self.proof_due,
        };
        self.proof_due
            .map_or(self.inbound_due, |due| due.min(self.inbound_due))
            .min(self.outbound_due)
            .min(now.saturating_add(poll))
    }
}

/// `_teams-run <ae-home> [flags] --stamp <uuid>`: run the bridge until killed.
///
/// A config that does not enable the bridge exits 0 and creates nothing; any
/// doubt about the owner lock or the daemon's own pane exits non-zero before
/// a single gateway call.
///
/// # Errors
///
/// Only writing to `err`.
pub fn daemon(tail: &[String], census: Census, err: &mut impl Write) -> crate::error::Result<u8> {
    let Some(args) = Args::parse(tail) else {
        writeln!(err, "{RUN_USAGE}")?;
        return Ok(EXIT_USAGE);
    };
    if let Some(code) = admitted(&args.paths, err)? {
        return Ok(code);
    }
    let state = args.paths.ae_home.join(TEAMS.state_dir);
    if let Err(why) = std::fs::create_dir_all(&state) {
        writeln!(err, "teams: cannot create {} ({why})", state.display())?;
        return Ok(EXIT_FAILED);
    }
    if store::prove_real_directory(&state).is_err() {
        writeln!(err, "teams: {} is not a real directory", state.display())?;
        return Ok(EXIT_FAILED);
    }
    // A short wait: a status or start probe holds a free lock for an instant.
    let _owner = match store::lock(&state.join(OWNER_LOCK), OWNER_WAIT) {
        Ok(file) => file,
        Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {
            writeln!(err, "teams: another bridge owns this state root")?;
            return Ok(EXIT_FAILED);
        }
        Err(why) => {
            writeln!(err, "teams: cannot take the owner lock ({why})")?;
            return Ok(EXIT_FAILED);
        }
    };
    // Re-read under the lock: a stop or a move between the spawn and here
    // wins, before any worker or gateway operation.
    if let Some(code) = admitted(&args.paths, err)? {
        return Ok(code);
    }
    let Some(record) = prove_self(&args.server, &args.stamp) else {
        writeln!(err, "teams: cannot prove own tmux pane")?;
        return Ok(EXIT_FAILED);
    };
    let settings = match load_settings(&args.paths.config, &args.paths.home) {
        Ok(Some(settings)) if settings.enabled() => settings,
        // A stop that ran since the intent read wins.
        Ok(_) => return Ok(0),
        Err(why) => {
            writeln!(err, "teams: {why}")?;
            return Ok(EXIT_FAILED);
        }
    };
    let poll = Duration::from_secs(settings.poll_secs());
    let now = crate::time::Timestamp::now().epoch();
    let mut worker = match Worker::open(Client::new(settings.clone()), &state, now) {
        Ok(worker) => worker,
        Err(why) => {
            writeln!(err, "teams: cannot open the bridge state ({why:?})")?;
            return Ok(EXIT_FAILED);
        }
    };
    let since = now.saturating_sub(OUTBOUND_BACKLOG_SECS);
    let Ok(mut pumps) = Pumps::new(&state, &settings, since) else {
        writeln!(err, "teams: the outbound state is damaged")?;
        return Ok(EXIT_FAILED);
    };
    // The last look before start can see us: a stop that recorded
    // enabled = false, or a move that recorded another source, while the
    // state opened wins, and no record is written.
    if let Some(code) = admitted(&args.paths, err)? {
        return Ok(code);
    }
    if let Err(why) = acknowledge(&state, &record) {
        writeln!(err, "teams: cannot write the owner record ({why})")?;
        return Ok(EXIT_FAILED);
    }
    // A stop or a move while the record was written wins: it saw the lock
    // held without a record and killed nothing.
    if let Some(code) = admitted(&args.paths, err)? {
        return Ok(code);
    }
    let world = Machine::under(args.paths.roots()).with_census(census);
    let effects = Live::new(
        args.paths.ae_home.clone(),
        args.paths.home.clone(),
        args.paths.config.clone(),
    );
    let timers = Timers::new(now, poll);
    Ok(serve(
        timers,
        (&mut worker, &mut pumps),
        (&world, &effects, &args.paths),
        err,
    ))
}

/// The poll loop: the admission, a turn, then a sleep until the earlier due
/// time. Before every turn the recorded intent and source are read again: a
/// disabled intent ends it with 0, an unreadable intent or another recorded
/// source with [`EXIT_FAILED`], and so does a dead worker. The sleep re-reads
/// them each slice, so a stop is seen within one.
fn serve(
    mut timers: Timers,
    (worker, pumps): (&mut Worker, &mut Pumps),
    (world, effects, paths): (&dyn World, &dyn Effects, &Paths),
    err: &mut impl Write,
) -> u8 {
    use crate::cards::{Bridge, Told};
    let stale = std::cell::Cell::new(false);
    let mut cards = crate::cards::Pump::default();
    loop {
        match admission(paths) {
            Admission::Go => {}
            Admission::Quit => return 0,
            Admission::Refuse(why) => {
                let _ = writeln!(err, "teams: {why}; exiting");
                return EXIT_FAILED;
            }
        }
        let now = crate::time::Timestamp::now().epoch();
        cards.tick(paths, Bridge::Teams, || {
            let settings = load_settings(&paths.config, &paths.home);
            let root = paths.ae_home.join(TEAMS.state_dir);
            let status = worker.status();
            let held = worker.is_dead()
                || worker.sends_held()
                || !status.halts.is_empty()
                || status.clock_held
                || status.not_before.is_some_and(|at| at > now);
            let allowed = settings
                .ok()
                .flatten()
                .filter(|s| !held && s.enabled() && worker.serves(&root, &s.binding_digest()));
            move |line: &str| match &allowed {
                Some(s) => match Client::new(s.clone()).send(&format!("[ae cards] {line}")) {
                    Ok(_) => Told::Sent,
                    Err(e) if e.is_not_sent() => Told::Refused,
                    Err(_) => Told::Unknown,
                },
                _ => Told::Refused,
            }
        });
        let wake = turn(
            &mut timers,
            (&mut *worker, &mut *pumps),
            now,
            (world, effects, &paths.config),
            err,
        );
        if worker.is_dead() {
            let _ = writeln!(err, "teams: the bridge state cannot be written; exiting");
            return EXIT_FAILED;
        }
        stale.set(false);
        sleep_until(
            wake,
            now,
            &mut || {
                if stale.get() {
                    i64::MAX
                } else {
                    crate::time::Timestamp::now().epoch()
                }
            },
            &mut || {
                std::thread::sleep(SLICE);
                stale.set(!matches!(admission(paths), Admission::Go));
            },
        );
    }
}

/// One turn of the loop: what is due runs at `now`, the worker cycle first and
/// then the outbound pass on the same worker. Returns when to wake next. A
/// worker the cycle left dead runs no outbound pass.
pub(super) fn turn(
    timers: &mut Timers,
    (worker, pumps): (&mut Worker, &mut Pumps),
    now: i64,
    (world, effects, config): (&dyn World, &dyn Effects, &Path),
    err: &mut impl Write,
) -> i64 {
    timers.step(worker, now, world, effects, &mut |worker, now| {
        // An open connectivity episode, or its owed recovery post, holds the
        // whole pass: the rows wait for the recovery post.
        if worker.is_dead() || worker.sends_held() {
            return None;
        }
        let pass = pumps.pass(worker, now, world, config);
        // Local only: the alerts file feeds status and doctor, the pane shows
        // what the pass could not do. A lasting condition is told once.
        for notice in pumps.fresh(&pass.notices) {
            worker.alert_outbound(now, &notice);
            let _ = writeln!(err, "teams: {notice:?}");
        }
        pass.next_due
    })
}

/// Void the spawn reservation, then write the owner record. This daemon holds
/// the owner lock, so the reservation has done its work. The void comes first:
/// a launch that saw the record may kill this daemon and must not wait the
/// reservation out. A failed void only keeps the short reservation, as before.
fn acknowledge(state: &Path, record: &Owner) -> std::io::Result<()> {
    let _ = source::void_spawning(state);
    owner::write(state, record)
}

/// Sleep in [`SLICE`]s (`nap`) until `clock` reaches `wake`, or until it
/// reads earlier than the last reading: a clock set back ends the sleep so the
/// schedules can re-bound themselves. Returns the reading that ended it.
fn sleep_until(wake: i64, from: i64, clock: &mut dyn FnMut() -> i64, nap: &mut dyn FnMut()) -> i64 {
    let mut last = from;
    loop {
        let now = clock();
        if now >= wake || now < last {
            return now;
        }
        last = now;
        nap();
    }
}

/// What the recorded intent and source say about this daemon running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admission {
    /// The intent is enabled, and the source is this daemon's or none.
    Go,
    /// The intent is off: a stop won.
    Quit,
    /// The intent cannot be read, or the recorded source is damaged or names
    /// other paths: a move won, or nothing proves which bridge should run.
    Refuse(&'static str),
}

/// Read the intent of `paths`' config and the source recorded under its state
/// root. A root with no source is a bridge started before sources were
/// recorded: only its intent counts.
fn admission(paths: &Paths) -> Admission {
    match intent::read(&paths.config) {
        Ok(Intent::Section { enabled: true }) => {}
        Ok(Intent::Section { enabled: false } | Intent::NoConfig | Intent::NoSection) => {
            return Admission::Quit;
        }
        Err(_) => return Admission::Refuse("cannot read the [teams] intent"),
    }
    match source::read(&paths.ae_home.join(TEAMS.state_dir)) {
        SourceRead::Absent => Admission::Go,
        SourceRead::Recorded(recorded)
            if recorded.config == paths.config && recorded.home == paths.home =>
        {
            Admission::Go
        }
        SourceRead::Recorded(_) => {
            Admission::Refuse("the recorded bridge source names another config or home")
        }
        SourceRead::Damaged => Admission::Refuse("the bridge source is unreadable"),
    }
}

/// `None` when the daemon may go on; else the exit code, the refusal written.
fn admitted(paths: &Paths, err: &mut impl Write) -> crate::error::Result<Option<u8>> {
    match admission(paths) {
        Admission::Go => Ok(None),
        Admission::Quit => Ok(Some(0)),
        Admission::Refuse(why) => {
            writeln!(err, "teams: {why}")?;
            Ok(Some(EXIT_FAILED))
        }
    }
}

/// Prove this process is the one pane of `ae-teams` on `server`, stamp that
/// session through the server-side guard, read the stamp back and build the
/// owner record. `None` on any doubt.
fn prove_self(given: &ServerId, stamp: &str) -> Option<Owner> {
    if !owner::stamp_ok(stamp) {
        return None;
    }
    let me = std::process::id();
    // Every later read and the guarded write address the PHYSICAL socket the
    // given server answered with, so the record names exactly what was proven.
    let socket = transport::observe_socket_path(given).filter(|socket| owner::socket_ok(socket))?;
    let physical = ServerId::Selected(Selector::Socket(PathBuf::from(&socket)));
    let server = &physical;
    let identity = transport::observe_server_identity(server)?;
    let session = transport::observe_session_identity(server, TMUX_SESSION)?;
    if !one_pane_is(server, me) {
        return None;
    }
    // The guard re-checks the server and session incarnations and that the
    // option is still unset, in the command that sets it: a reused session id
    // is never stamped.
    if !transport::publish_guarded_session_option(server, &identity, &session, STAMP_OPTION, stamp)
    {
        return None;
    }
    let read = transport::observe_session_stamp(server, TMUX_SESSION)?;
    if read.uuid != stamp || read.server != identity || read.session != session {
        return None;
    }
    if !one_pane_is(server, me) {
        return None;
    }
    let record = Owner {
        socket,
        server_pid: identity.pid.parse().ok()?,
        server_start: identity.start.parse().ok()?,
        pid: me,
        identity: super::identity_of(me)?,
        stamp: stamp.to_owned(),
        version: crate::shape::VERSION.to_owned(),
    };
    owner::render(&record).map(|_| record)
}

#[cfg(test)]
mod tests {
    use super::sleep_until;

    /// Run `sleep_until` over scripted clock readings; the naps taken and
    /// the reading that ended the sleep.
    fn slept(wake: i64, from: i64, readings: &[i64]) -> (usize, i64) {
        let mut readings = readings.iter().copied();
        let mut naps = 0;
        let ended = sleep_until(
            wake,
            from,
            &mut || readings.next().unwrap_or(i64::MAX),
            &mut || naps += 1,
        );
        (naps, ended)
    }

    #[test]
    fn a_due_wake_takes_no_nap() {
        assert_eq!(slept(100, 100, &[100]), (0, 100));
        assert_eq!(slept(100, 90, &[105]), (0, 105));
    }

    #[test]
    fn it_naps_one_slice_per_reading_until_the_wake() {
        // A reading equal to the last one is not a clock set back.
        assert_eq!(slept(103, 100, &[100, 101, 101, 102, 103]), (4, 103));
    }

    #[test]
    fn a_clock_set_back_ends_the_sleep_early() {
        assert_eq!(slept(200, 100, &[100, 150, 149, 160]), (2, 149));
        assert_eq!(slept(200, 100, &[99]), (0, 99));
    }

    mod cards_serve_spec;
    mod reach_step;

    /// Driver tests of the lifecycle itself, the parent module: its own test
    /// module is the frozen acceptance specification.
    mod lifecycle {
        use std::fs;
        use std::os::unix::fs::PermissionsExt as _;
        use std::path::Path;
        use std::time::Duration;

        use crate::inventory::ServerId;
        use crate::meta::Selector;
        use crate::session_tmux::{Op, argv};
        use crate::state::EXIT_USAGE;
        use crate::transport::{self, fixture_tmux};

        use super::super::super::tests::{ScratchDir, plant_settings_files};
        use super::super::super::{
            Autostart, OWNER_LOCK, OwnerLock, TEAMS, TMUX_SESSION, Typed, autostart_on, configured,
            doctor_verdict, identity_of, one_pane_is, owner, probe_owner, prove, restart_on, run,
            source, start_with, stop, write_halts,
        };
        use super::super::{Admission, acknowledge, admission, daemon};

        /// A private tmux server, ended on drop.
        struct Server(ServerId);

        impl Drop for Server {
            fn drop(&mut self) {
                let _ = fixture_tmux::end(&self.0);
            }
        }

        /// A private server under `root` with one sleeping `ae-teams` pane.
        fn sleeping_teams_session(root: &Path) -> Server {
            let server = Server(ServerId::Selected(Selector::Socket(root.join("s"))));
            let command = vec!["exec sleep 60".to_owned()];
            let (ok, _) = transport::run_tmux_op(&argv(
                &server.0,
                &Op::NewDaemonSession {
                    name: TMUX_SESSION,
                    work_dir: &root.display().to_string(),
                    command: &command,
                },
            ));
            assert!(ok, "start the ae-teams session");
            server
        }

        fn pane_pid(server: &ServerId) -> u32 {
            transport::observe_watch_panes(server, TMUX_SESSION).expect("panes")[0]
                .pane_pid
                .expect("pane pid")
        }

        fn words(words: &[&str]) -> Vec<String> {
            words.iter().map(|word| (*word).to_owned()).collect()
        }

        #[test]
        fn an_owner_lock_that_cannot_be_opened_is_unprobed_not_held() {
            let scratch = ScratchDir::new("drv-perm");
            let state = scratch.root.join("teams");
            fs::create_dir_all(&state).expect("state directory");
            let lock = state.join(OWNER_LOCK);
            fs::write(&lock, "").expect("owner lock file");
            fs::set_permissions(&lock, fs::Permissions::from_mode(0o000)).expect("chmod 000");
            assert!(matches!(probe_owner(&state), OwnerLock::Unprobed));
        }

        #[test]
        fn one_pane_is_names_only_the_session_pane_pid() {
            let scratch = ScratchDir::new("drv-pane");
            let server = sleeping_teams_session(&scratch.root);
            let pid = pane_pid(&server.0);
            assert!(one_pane_is(&server.0, pid));
            assert!(!one_pane_is(&server.0, pid.wrapping_add(1)));
        }

        #[test]
        fn a_record_of_another_server_pid_or_start_is_another_incarnation() {
            let scratch = ScratchDir::new("drv-inc");
            let server = sleeping_teams_session(&scratch.root);
            let identity = transport::observe_server_identity(&server.0).expect("identity");
            let server_pid: u32 = identity.pid.parse().expect("server pid");
            let server_start: u64 = identity.start.parse().expect("server start");
            let record = owner::Owner {
                socket: transport::observe_socket_path(&server.0).expect("socket"),
                server_pid,
                server_start: server_start + 1,
                pid: pane_pid(&server.0),
                identity: "x".to_owned(),
                stamp: "0199c0de-1111-4890-abcd-ef0123456789".to_owned(),
                version: "1".to_owned(),
            };
            let other = "the recorded tmux server is another incarnation";
            assert_eq!(prove(&record).err(), Some(other), "another start");
            let record = owner::Owner {
                server_pid: server_pid + 1,
                server_start,
                ..record
            };
            assert_eq!(prove(&record).err(), Some(other), "another pid");
        }

        #[test]
        fn a_state_directory_without_halts_says_none() {
            let scratch = ScratchDir::new("drv-halts");
            let mut out = Vec::new();
            write_halts(&scratch.root, &mut out).expect("write halts");
            assert_eq!(String::from_utf8(out).expect("utf8"), "  halts:   none\n");
        }

        #[test]
        fn run_takes_one_verb_and_reads_config_and_home_as_flags() {
            let scratch = ScratchDir::new("drv-run");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(
                &paths.ae_home,
                &words(&["status", "stop"]),
                &mut out,
                &mut err,
            );
            assert_eq!(code.expect("run"), EXIT_USAGE, "a second verb is usage");
            let config = paths.config.display().to_string();
            let home = paths.home.display().to_string();
            let tail = words(&["--config", &config, "--home", &home, "status"]);
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(&paths.ae_home, &tail, &mut out, &mut err);
            assert_eq!(code.expect("run"), 0, "{}", String::from_utf8_lossy(&err));
            let text = String::from_utf8(out).expect("utf8");
            assert!(text.contains(&format!("(in {config})")), "{text}");
        }

        #[test]
        fn run_reads_the_preamble_config_when_no_config_is_typed() {
            let scratch = ScratchDir::new("drv-preamble");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
            // Not the default config under the ae home: only the flag names it.
            let preamble = scratch.root.join("preamble-config");
            fs::rename(&paths.config, &preamble).expect("move the config aside");
            let config = preamble.display().to_string();
            let home = paths.home.display().to_string();
            let tail = words(&["--preamble-config", &config, "--home", &home, "status"]);
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(&paths.ae_home, &tail, &mut out, &mut err);
            assert_eq!(code.expect("run"), 0, "{}", String::from_utf8_lossy(&err));
            let text = String::from_utf8(out).expect("utf8");
            assert!(text.contains(&format!("(in {config})")), "{text}");
        }

        #[test]
        fn configured_refuses_a_config_without_a_teams_section() {
            let scratch = ScratchDir::new("drv-cfg");
            let mut paths = crate::telegram::bridge::Paths::under(scratch.root.join("ae"));
            paths.config = scratch.root.join("config");
            fs::write(&paths.config, "[workspace]\nmain = lead\n").expect("config");
            let mut err = Vec::new();
            assert!(!configured(&paths, &mut err).expect("configured"));
            let text = String::from_utf8(err).expect("utf8");
            assert!(text.contains("no [teams] section"), "{text}");
        }

        const STAMP: &str = "0199c0de-1111-4890-abcd-ef0123456789";

        /// A proven running daemon: the stamped `ae-teams` session under
        /// `root`, its owner record in `state` and the owner lock, held by a
        /// thread as a daemon would: until its session is gone when
        /// `dies_with_session`, else for a minute.
        fn running_daemon(root: &Path, state: &Path, dies_with_session: bool) -> Server {
            let server = sleeping_teams_session(root);
            let session = transport::observe_session_id(&server.0, TMUX_SESSION).expect("session");
            assert!(transport::publish_option(
                &server.0,
                crate::tmux::OptionScope::Session,
                &session,
                "@ae_session_uuid",
                STAMP
            ));
            let identity = transport::observe_server_identity(&server.0).expect("identity");
            let pid = pane_pid(&server.0);
            let record = owner::Owner {
                socket: transport::observe_socket_path(&server.0).expect("socket"),
                server_pid: identity.pid.parse().expect("server pid"),
                server_start: identity.start.parse().expect("server start"),
                pid,
                identity: identity_of(pid).expect("pane identity"),
                stamp: STAMP.to_owned(),
                version: "1".to_owned(),
            };
            fs::create_dir_all(state).expect("state directory");
            owner::write(state, &record).expect("owner record");
            let lock = crate::store::lock(&state.join(OWNER_LOCK), Duration::ZERO).expect("lock");
            let watched = server.0.clone();
            std::thread::spawn(move || {
                for _ in 0..1200 {
                    std::thread::sleep(Duration::from_millis(50));
                    if dies_with_session
                        && transport::observe_session_id(&watched, TMUX_SESSION).is_none()
                    {
                        break;
                    }
                }
                drop(lock);
            });
            server
        }

        #[test]
        fn stop_waits_for_the_owner_lock_to_come_free() {
            let scratch = ScratchDir::new("drv-stop");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let state = paths.ae_home.join("teams");
            let _server = running_daemon(&scratch.root, &state, true);
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code =
                stop(&paths.ae_home, &Typed::explicit(&paths), &mut out, &mut err).expect("stop");
            assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
            assert!(
                String::from_utf8(out)
                    .expect("utf8")
                    .contains("ae teams: stopped")
            );
        }

        #[test]
        fn stop_gives_up_on_a_lock_that_stays_held() {
            let scratch = ScratchDir::new("drv-stuck");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let state = paths.ae_home.join("teams");
            let _server = running_daemon(&scratch.root, &state, false);
            let started = std::time::Instant::now();
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code =
                stop(&paths.ae_home, &Typed::explicit(&paths), &mut out, &mut err).expect("stop");
            assert_eq!(code, crate::state::EXIT_FAILED);
            let text = String::from_utf8(err).expect("utf8");
            assert!(text.contains("still holds the owner lock"), "{text}");
            assert!(started.elapsed() >= super::super::super::STOP_WAIT);
        }

        #[test]
        fn stop_kills_a_proven_daemon_even_when_the_section_is_gone() {
            let scratch = ScratchDir::new("drv-nosect");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let state = paths.ae_home.join("teams");
            let _server = running_daemon(&scratch.root, &state, true);
            fs::write(&paths.config, "[workspace]\nmain = lead\n").expect("config");
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code =
                stop(&paths.ae_home, &Typed::explicit(&paths), &mut out, &mut err).expect("stop");
            assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
            assert!(
                String::from_utf8(out)
                    .expect("utf8")
                    .contains("ae teams: stopped")
            );
        }

        #[test]
        fn stop_of_a_configured_bridge_that_never_started_was_not_running() {
            let scratch = ScratchDir::new("drv-never");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code =
                stop(&paths.ae_home, &Typed::explicit(&paths), &mut out, &mut err).expect("stop");
            assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
            assert_eq!(
                String::from_utf8(out).expect("utf8"),
                "ae teams: was not running\n"
            );
        }

        #[test]
        fn a_fresh_start_with_no_halts_reports_no_release() {
            let scratch = ScratchDir::new("drv-fresh");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
            let server = Server(ServerId::Selected(Selector::Socket(scratch.root.join("s"))));
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let _ = start_with(
                &paths,
                &server.0,
                Path::new("/bin/false"),
                Duration::from_millis(200),
                &mut out,
                &mut err,
            )
            .expect("start");
            let text = String::from_utf8(out).expect("utf8");
            assert!(!text.contains("released halts"), "{text}");
            assert!(
                String::from_utf8(err)
                    .expect("utf8")
                    .contains("start not acknowledged"),
                "the start went as far as the spawn"
            );
        }

        /// Record `config` and `home` as the bridge source under `ae_home`.
        fn record(ae_home: &Path, config: &Path, home: &Path) -> std::path::PathBuf {
            let state = ae_home.join("teams");
            fs::create_dir_all(&state).expect("state dir");
            let recorded = source::Source {
                config: config.to_path_buf(),
                home: home.to_path_buf(),
            };
            source::write(&state, &recorded).expect("record source");
            state
        }

        /// A second config beside `config` with the same settings and the
        /// intent `enabled`.
        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        fn other_config(config: &Path, enabled: bool) -> std::path::PathBuf {
            let text = fs::read_to_string(config).expect("config");
            let other = config.with_file_name("other-config");
            let text = text
                .replace("enabled = true", "enabled = false")
                .replace("enabled = false", &format!("enabled = {enabled}"));
            fs::write(&other, text).expect("other config");
            other
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        fn enabled_in(config: &Path) -> bool {
            fs::read_to_string(config)
                .expect("config")
                .contains("enabled = true")
        }

        #[allow(
            clippy::unnecessary_wraps,
            reason = "the shape of the census the machine world takes"
        )]
        fn no_census(_root: &Path) -> Result<Option<String>, String> {
            Ok(None)
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn a_stop_waiting_on_the_control_lock_acts_on_the_move_that_won_it() {
            let scratch = ScratchDir::new("drv-stop-move");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let moved = other_config(&paths.config, true);
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            let control =
                crate::telegram_lifecycle::control_lock_for(&TEAMS, &paths.ae_home, Duration::ZERO)
                    .expect("hold control");
            let stopping = std::thread::spawn({
                let ae_home = paths.ae_home.clone();
                move || {
                    let (mut out, mut err) = (Vec::new(), Vec::new());
                    let code = stop(&ae_home, &Typed::default(), &mut out, &mut err);
                    (
                        code.expect("stop"),
                        String::from_utf8_lossy(&err).into_owned(),
                    )
                }
            });
            std::thread::sleep(Duration::from_millis(300));
            let _ = record(&paths.ae_home, &moved, &paths.home);
            drop(control);
            let (code, err) = stopping.join().expect("stop thread");
            assert_eq!(code, 0, "{err}");
            assert!(!enabled_in(&moved), "the moved bridge is disabled");
            assert!(enabled_in(&paths.config), "the old source is untouched");
            assert_eq!(
                source::read(&state),
                source::SourceRead::Recorded(source::Source {
                    config: moved,
                    home: paths.home.clone(),
                })
            );
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn an_implicit_start_waiting_on_the_control_lock_starts_the_move_that_won_it() {
            let scratch = ScratchDir::new("drv-start-move");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
            let moved = other_config(&paths.config, false);
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            let server = Server(ServerId::Selected(Selector::Socket(scratch.root.join("s"))));
            let control =
                crate::telegram_lifecycle::control_lock_for(&TEAMS, &paths.ae_home, Duration::ZERO)
                    .expect("hold control");
            let starting = std::thread::spawn({
                let (ae_home, server) = (paths.ae_home.clone(), server.0.clone());
                move || {
                    let (mut out, mut err) = (Vec::new(), Vec::new());
                    let code = super::super::super::start_typed(
                        &ae_home,
                        &Typed::default(),
                        &server,
                        Path::new("/bin/false"),
                        Duration::from_millis(200),
                        &mut out,
                        &mut err,
                    );
                    (
                        code.expect("start"),
                        String::from_utf8_lossy(&err).into_owned(),
                    )
                }
            });
            std::thread::sleep(Duration::from_millis(300));
            let _ = record(&paths.ae_home, &moved, &paths.home);
            drop(control);
            let (_, err) = starting.join().expect("start thread");
            assert!(err.contains("start not acknowledged"), "{err}");
            assert!(enabled_in(&moved), "the moved bridge is the one enabled");
            assert!(!enabled_in(&paths.config), "the old source stays off");
            assert_eq!(
                source::read(&state),
                source::SourceRead::Recorded(source::Source {
                    config: moved,
                    home: paths.home.clone(),
                })
            );
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn the_daemon_admits_only_its_own_recorded_source_and_an_enabled_intent() {
            let scratch = ScratchDir::new("drv-admission");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            assert_eq!(
                admission(&paths),
                Admission::Go,
                "no source: the intent counts"
            );
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            assert_eq!(admission(&paths), Admission::Go);
            let moved = other_config(&paths.config, true);
            let _ = record(&paths.ae_home, &moved, &paths.home);
            assert!(matches!(admission(&paths), Admission::Refuse(_)));
            fs::write(state.join("source"), "damaged\n").expect("damage source");
            assert!(matches!(admission(&paths), Admission::Refuse(_)));
            let _ = record(&paths.ae_home, &paths.config, &paths.home);
            let off = fs::read_to_string(&paths.config)
                .expect("config")
                .replace("enabled = true", "enabled = false");
            fs::write(&paths.config, off).expect("disable");
            assert_eq!(admission(&paths), Admission::Quit);
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn a_delayed_spawn_of_the_old_source_refuses_before_any_worker_operation() {
            let scratch = ScratchDir::new("drv-delayed");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let moved = other_config(&paths.config, true);
            let state = record(&paths.ae_home, &moved, &paths.home);
            let tail = words(&[
                &paths.ae_home.display().to_string(),
                "--config",
                &paths.config.display().to_string(),
                "--home",
                &paths.home.display().to_string(),
                "--stamp",
                STAMP,
            ]);
            let mut err = Vec::new();
            let code = daemon(&tail, no_census, &mut err).expect("daemon");
            let text = String::from_utf8(err).expect("utf8");
            assert_eq!(code, crate::state::EXIT_FAILED, "{text}");
            assert!(text.contains("another config or home"), "{text}");
            assert!(matches!(owner::read(&state), owner::Record::Absent));
            assert!(!state.join("owner.lock").exists());
            assert!(!state.join("halt").exists());
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn a_fresh_spawn_reservation_holds_the_next_revive_and_an_old_or_future_one_does_not() {
            let scratch = ScratchDir::new("drv-reserve");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let broken = fs::read_to_string(&paths.config)
                .expect("config")
                .replace("account_id =", "wrong_account_setting =");
            fs::write(&paths.config, broken).expect("break settings past the reservation");
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            let server = ServerId::Selected(Selector::Socket(scratch.root.join("s")));
            let now = crate::time::Timestamp::now().epoch();
            let revive = || autostart_on(&paths.ae_home, &server, Path::new("/bin/false"), false);
            source::write_spawning(&state, now).expect("reserve");
            assert_eq!(revive(), Autostart::Held);
            assert!(!state.join(source::REVIVE_TOLD_FILE).exists());
            for at in [now - 20, now + 100] {
                source::write_spawning(&state, at).expect("reserve");
                assert_eq!(revive(), Autostart::Refused(source::Told::Settings));
            }
            assert!(!scratch.root.join("s").exists());
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn an_acknowledged_daemon_voids_the_reservation_so_a_launch_after_its_death_goes_on() {
            let scratch = ScratchDir::new("drv-ack");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            // Settings that refuse past the reservation: the revive tells
            // whether the reservation held it, and spawns nothing.
            let broken = fs::read_to_string(&paths.config)
                .expect("config")
                .replace("account_id =", "wrong_account_setting =");
            fs::write(&paths.config, broken).expect("break settings past the reservation");
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            let server = ServerId::Selected(Selector::Socket(scratch.root.join("s")));
            let revive = || autostart_on(&paths.ae_home, &server, Path::new("/bin/false"), false);
            source::write_spawning(&state, crate::time::Timestamp::now().epoch()).expect("reserve");
            assert_eq!(revive(), Autostart::Held, "the daemon is not up yet");
            let daemon_record = owner::Owner {
                socket: scratch.root.join("s").display().to_string(),
                server_pid: 1,
                server_start: 1,
                pid: 2,
                identity: "x".to_owned(),
                stamp: STAMP.to_owned(),
                version: "1".to_owned(),
            };
            // The void comes before the record: a record that cannot be
            // published still finds the reservation void.
            let outside = owner::Owner {
                pid: 0,
                ..daemon_record.clone()
            };
            assert!(acknowledge(&state, &outside).is_err());
            assert_eq!(owner::read(&state), owner::Record::Absent);
            assert_eq!(
                source::read_spawning(&state),
                None,
                "void before the record"
            );
            source::write_spawning(&state, crate::time::Timestamp::now().epoch()).expect("reserve");
            assert_eq!(revive(), Autostart::Held, "reserved again");
            acknowledge(&state, &daemon_record).expect("acknowledge");
            assert_eq!(owner::read(&state), owner::Record::Parsed(daemon_record));
            assert_eq!(
                source::read_spawning(&state),
                None,
                "the reservation is void"
            );
            // The daemon died: its owner lock is free, and the next launch
            // is not held by the reservation of the spawn that started it.
            assert_eq!(revive(), Autostart::Refused(source::Told::Settings));
            assert!(!scratch.root.join("s").exists());
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn a_refusal_whose_alert_cannot_be_appended_is_not_marked_told() {
            let scratch = ScratchDir::new("drv-told");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let broken = fs::read_to_string(&paths.config)
                .expect("config")
                .replace("account_id =", "wrong_account_setting =");
            fs::write(&paths.config, broken).expect("break settings");
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            fs::create_dir(state.join("alerts")).expect("obstruct the alerts file");
            let server = ServerId::Selected(Selector::Socket(scratch.root.join("s")));
            let revive = || autostart_on(&paths.ae_home, &server, Path::new("/bin/false"), false);
            assert_eq!(revive(), Autostart::Refused(source::Told::Settings));
            assert!(!state.join(source::REVIVE_TOLD_FILE).exists());
            fs::remove_dir(state.join("alerts")).expect("clear the obstruction");
            assert_eq!(revive(), Autostart::Refused(source::Told::Settings));
            assert_eq!(source::read_told(&state), vec![source::Told::Settings]);
            let alerts = fs::read_to_string(state.join("alerts")).expect("alerts");
            assert_eq!(alerts.lines().count(), 1, "{alerts}");
        }

        /// A launch tells its human each lasting refusal in its own words and
        /// nothing for a verdict that needs none.
        #[test]
        fn a_launch_is_told_each_refusal_and_nothing_else() {
            let told = [
                (
                    Autostart::SourceDamaged,
                    "the bridge source is unreadable; see ae teams status",
                ),
                (
                    Autostart::IntentUnreadable,
                    "the recorded config's [teams] intent cannot be read",
                ),
                (
                    Autostart::Irregular,
                    "the teams state path is not a real directory",
                ),
                (Autostart::Unprobed, "the owner lock could not be probed"),
                (
                    Autostart::Refused(source::Told::Settings),
                    "the recorded settings do not load; see ae teams status",
                ),
                (
                    Autostart::SpawnFailed,
                    "the bridge session could not be started",
                ),
            ];
            for (verdict, words) in told {
                assert_eq!(verdict.problem(), Some(words), "{verdict:?}");
            }
            for quiet in [
                Autostart::Suppressed,
                Autostart::NoSource,
                Autostart::Off,
                Autostart::Busy,
                Autostart::Held,
                Autostart::Spawned,
            ] {
                assert_eq!(quiet.problem(), None, "{quiet:?}");
            }
        }

        /// A state path reached through a link is irregular before its source
        /// is read, not a damaged source.
        #[allow(
            clippy::disallowed_methods,
            reason = "test code plants its fixtures directly"
        )]
        #[test]
        fn a_linked_state_path_is_irregular_not_a_damaged_source() {
            let scratch = ScratchDir::new("drv-irregular");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            let real = scratch.root.join("real-teams");
            fs::rename(&state, &real).expect("move the state aside");
            std::os::unix::fs::symlink(&real, &state).expect("link the state path");
            let server = ServerId::Selected(Selector::Socket(scratch.root.join("s")));
            assert_eq!(
                autostart_on(&paths.ae_home, &server, Path::new("/bin/false"), false),
                Autostart::Irregular
            );
        }

        /// A held owner lock clears the told refusals only once a proven
        /// daemon runs; a lock nothing proves keeps them.
        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn a_held_lock_clears_the_told_refusals_only_for_a_proven_daemon() {
            let scratch = ScratchDir::new("drv-held-told");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            let server = ServerId::Selected(Selector::Socket(scratch.root.join("s")));
            let revive = || autostart_on(&paths.ae_home, &server, Path::new("/bin/false"), false);
            source::write_told(&state, &[source::Told::Settings]).expect("told");
            {
                let _lock = crate::store::lock(&state.join(OWNER_LOCK), Duration::ZERO)
                    .expect("hold the owner lock");
                assert_eq!(revive(), Autostart::Held);
                assert_eq!(
                    source::read_told(&state),
                    vec![source::Told::Settings],
                    "nothing proves who holds the lock"
                );
            }
            let _server = running_daemon(&scratch.root, &state, true);
            assert_eq!(revive(), Autostart::Held);
            assert!(source::read_told(&state).is_empty(), "a proven daemon runs");
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn status_refuses_a_conflicting_path_and_shows_a_damaged_source_intent_unknown() {
            let scratch = ScratchDir::new("drv-status");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let moved = other_config(&paths.config, true);
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            let tail = words(&["status", "--config", &moved.display().to_string()]);
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(&paths.ae_home, &tail, &mut out, &mut err).expect("status");
            assert_eq!(code, crate::state::EXIT_FAILED);
            assert!(out.is_empty());
            let text = String::from_utf8(err).expect("utf8");
            assert!(text.contains("names no bridge here"), "{text}");
            fs::write(state.join("source"), "damaged\n").expect("damage source");
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(&paths.ae_home, &words(&["status"]), &mut out, &mut err);
            assert_eq!(code.expect("status"), 0);
            let text = String::from_utf8(out).expect("utf8");
            assert!(text.contains("intent:  unknown"), "{text}");
            assert!(!text.contains("enabled="), "{text}");
            assert!(text.contains("source:  unreadable"), "{text}");
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn an_upgrade_keeps_a_running_bridge_whose_recorded_settings_do_not_load() {
            let scratch = ScratchDir::new("drv-upgrade-bad");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let state = paths.ae_home.join("teams");
            let server = running_daemon(&scratch.root, &state, true);
            let _ = record(&paths.ae_home, &paths.config, &paths.home);
            let broken = fs::read_to_string(&paths.config)
                .expect("config")
                .replace("account_id =", "wrong_account_setting =");
            fs::write(&paths.config, broken).expect("break settings");
            let session = transport::observe_session_id(&server.0, TMUX_SESSION);
            let note = restart_on(&paths.ae_home, Path::new("/bin/false")).expect("a note");
            assert!(note.contains("recorded settings do not load"), "{note}");
            assert_eq!(
                transport::observe_session_id(&server.0, TMUX_SESSION),
                session,
                "the running bridge was not killed"
            );
            // A running daemon does not hide an unreadable intent.
            fs::write(&paths.config, "[teams]\nenabled = true\nenabled = true\n")
                .expect("an intent the grammar refuses");
            let (warns, row) = doctor_verdict(&paths.ae_home);
            assert!(
                warns && row.contains("running") && row.contains("intent unreadable"),
                "{row}"
            );
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code plants its fixtures and permissions directly"
        )]
        #[test]
        fn an_upgrade_keeps_a_running_bridge_whose_source_cannot_be_synced() {
            let scratch = ScratchDir::new("drv-upgrade-unsynced");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", true);
            let state = paths.ae_home.join("teams");
            let server = running_daemon(&scratch.root, &state, true);
            let _ = record(&paths.ae_home, &paths.config, &paths.home);
            let session = transport::observe_session_id(&server.0, TMUX_SESSION);
            // Searchable but not readable: every file opens, the directory
            // itself does not, so its sync fails.
            fs::set_permissions(&state, fs::Permissions::from_mode(0o300)).expect("chmod state");
            let note = restart_on(&paths.ae_home, Path::new("/bin/false"));
            fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).expect("restore state");
            let note = note.expect("a note");
            assert!(
                note.contains("cannot be synced") && note.contains("the running bridge stays"),
                "{note}"
            );
            assert!(!note.contains("tmux"), "no spawn was tried: {note}");
            assert_eq!(
                transport::observe_session_id(&server.0, TMUX_SESSION),
                session,
                "the running bridge was not killed"
            );
        }

        #[allow(
            clippy::disallowed_methods,
            reason = "test code reads and probes its fixtures directly"
        )]
        #[test]
        fn the_doctor_level_comes_from_the_state_not_the_row_words() {
            let scratch = ScratchDir::new("drv-doctor");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
            let (warns, row) = doctor_verdict(&paths.ae_home);
            assert!(!warns, "{row}");
            assert_eq!(row, "teams: off (never started here)");
            // A config path that reads like a warning does not warn.
            let tricky = paths
                .config
                .with_file_name("unknown unreadable stopped while enabled source none");
            fs::copy(&paths.config, &tricky).expect("tricky config");
            let state = record(&paths.ae_home, &tricky, &paths.home);
            let (warns, row) = doctor_verdict(&paths.ae_home);
            assert!(!warns, "{row}");
            let on = fs::read_to_string(&tricky)
                .expect("config")
                .replace("enabled = false", "enabled = true");
            fs::write(&tricky, on).expect("enable");
            let (warns, row) = doctor_verdict(&paths.ae_home);
            assert!(warns && row.contains("stopped while enabled"), "{row}");
            fs::write(&tricky, "[teams]\nenabled = true\nenabled = true\n")
                .expect("an intent the grammar refuses");
            let (warns, row) = doctor_verdict(&paths.ae_home);
            assert!(warns && row.contains("intent unreadable"), "{row}");
            fs::remove_file(state.join("source")).expect("legacy root");
            let (warns, row) = doctor_verdict(&paths.ae_home);
            assert!(warns && row.contains("source none"), "{row}");
        }

        /// The doctor row says none for no halts and names a halt that stands.
        #[allow(
            clippy::disallowed_methods,
            reason = "test code plants its fixtures directly"
        )]
        #[test]
        fn the_doctor_row_names_the_halts_that_stand() {
            let scratch = ScratchDir::new("drv-doctor-halts");
            let paths = plant_settings_files(&scratch.root, "http://127.0.0.1:9/mcp", false);
            let state = record(&paths.ae_home, &paths.config, &paths.home);
            let (_, row) = doctor_verdict(&paths.ae_home);
            assert!(row.contains("; halts none;"), "{row}");
            let halt = state.join("halt");
            fs::write(
                &halt,
                "{\"halts\":[{\"kind\":\"send\",\"at\":1797768000,\"checked\":1797768000}],\
                 \"not_before\":null,\"streaks\":[],\"told\":[],\"episode_seq\":0,\
                 \"episodes\":[],\"growth_step\":0}\n",
            )
            .expect("plant a send halt");
            fs::set_permissions(&halt, fs::Permissions::from_mode(0o600)).expect("chmod halt");
            let (_, row) = doctor_verdict(&paths.ae_home);
            assert!(row.contains("; halts Send;"), "{row}");
        }

        /// The upgrade note for each verdict that stops a restart, and none
        /// for a root that never had a bridge or a verdict that needs none.
        #[test]
        fn an_upgrade_names_why_it_did_not_restart_the_bridge() {
            use super::super::super::{NO_RESTART, NO_SOURCE_NOTE, restart_refusal};
            assert_eq!(restart_refusal(&Autostart::NoSource, true), None);
            assert_eq!(
                restart_refusal(&Autostart::NoSource, false),
                Some(NO_SOURCE_NOTE.to_owned())
            );
            for (verdict, why) in [
                (Autostart::SourceDamaged, "the bridge source is unreadable"),
                (
                    Autostart::IntentUnreadable,
                    "the recorded config's [teams] intent cannot be read",
                ),
                (
                    Autostart::Irregular,
                    "the state path is not a real directory",
                ),
            ] {
                assert_eq!(
                    restart_refusal(&verdict, false),
                    Some(format!("{NO_RESTART}: {why}")),
                    "{verdict:?}"
                );
            }
            assert_eq!(restart_refusal(&Autostart::Off, false), None);
        }
    }
}
