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

/// The loop's two independent due times, in epoch seconds.
///
/// Inbound runs the worker cycle and is next due after the larger of the poll
/// and the cycle's own retry; outbound runs the outbound pass and is next due
/// after the smaller of the poll and the pass's own due time. A clock that
/// went back holds neither schedule past its last bound from now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Timers {
    pub(crate) inbound_due: i64,
    pub(crate) outbound_due: i64,
    pub(crate) poll: Duration,
    /// The inbound wait the last cycle set: the bound a backwards clock keeps.
    inbound_wait: i64,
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
        }
    }

    /// Run whatever is due at `now` — the worker cycle first, then the
    /// outbound pass — and return when to wake next.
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
        if now >= self.inbound_due {
            let cycle = worker.cycle(now, world, effects);
            self.inbound_wait = poll.max(secs(cycle.retry_after));
            self.inbound_due = now.saturating_add(self.inbound_wait);
        }
        if now >= self.outbound_due {
            let next = outbound(worker, now).map_or(poll, |due| secs(due).min(poll));
            self.outbound_due = now.saturating_add(next);
        }
        self.inbound_due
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
    match enabled(&args.paths.config) {
        Ok(true) => {}
        Ok(false) => return Ok(0),
        Err(()) => {
            writeln!(err, "teams: cannot read the [teams] intent")?;
            return Ok(EXIT_FAILED);
        }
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
    // Re-read under the lock: a stop between the spawn and here wins.
    match enabled(&args.paths.config) {
        Ok(true) => {}
        Ok(false) => return Ok(0),
        Err(()) => {
            writeln!(err, "teams: cannot read the [teams] intent")?;
            return Ok(EXIT_FAILED);
        }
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
    // enabled = false while the state opened wins, and no record is written.
    match enabled(&args.paths.config) {
        Ok(true) => {}
        Ok(false) => return Ok(0),
        Err(()) => {
            writeln!(err, "teams: cannot read the [teams] intent")?;
            return Ok(EXIT_FAILED);
        }
    }
    if let Err(why) = owner::write(&state, &record) {
        writeln!(err, "teams: cannot write the owner record ({why})")?;
        return Ok(EXIT_FAILED);
    }
    let world = Machine::under(args.paths.roots()).with_census(census);
    let effects = Live::new(
        args.paths.ae_home.clone(),
        args.paths.home.clone(),
        args.paths.config.clone(),
    );
    let timers = Timers::new(now, poll);
    serve(
        timers,
        (&mut worker, &mut pumps),
        (&world, &effects, &args.paths.config),
        err,
    )
}

/// The poll loop: a turn, then a sleep until the earlier due time, until the
/// process is killed.
fn serve(
    mut timers: Timers,
    (worker, pumps): (&mut Worker, &mut Pumps),
    (world, effects, config): (&dyn World, &dyn Effects, &Path),
    err: &mut impl Write,
) -> ! {
    loop {
        let now = crate::time::Timestamp::now().epoch();
        let wake = turn(
            &mut timers,
            (&mut *worker, &mut *pumps),
            now,
            (world, effects, config),
            err,
        );
        sleep_until(
            wake,
            now,
            &mut || crate::time::Timestamp::now().epoch(),
            &mut || std::thread::sleep(SLICE),
        );
    }
}

/// One turn of the loop: what is due runs at `now`, the worker cycle first and
/// then the outbound pass on the same worker. Returns when to wake next.
pub(super) fn turn(
    timers: &mut Timers,
    (worker, pumps): (&mut Worker, &mut Pumps),
    now: i64,
    (world, effects, config): (&dyn World, &dyn Effects, &Path),
    err: &mut impl Write,
) -> i64 {
    timers.step(worker, now, world, effects, &mut |worker, now| {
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

/// Whether the config enables the bridge; `Err` when it cannot be read.
fn enabled(config: &Path) -> Result<bool, ()> {
    match intent::read(config) {
        Ok(Intent::Section { enabled }) => Ok(enabled),
        Ok(Intent::NoConfig | Intent::NoSection) => Ok(false),
        Err(_) => Err(()),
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
            OWNER_LOCK, OwnerLock, TMUX_SESSION, configured, identity_of, one_pane_is, owner,
            probe_owner, prove, run, start_with, stop, write_halts,
        };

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
            let code = stop(&paths, &mut out, &mut err).expect("stop");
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
            let code = stop(&paths, &mut out, &mut err).expect("stop");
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
            let code = stop(&paths, &mut out, &mut err).expect("stop");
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
            let code = stop(&paths, &mut out, &mut err).expect("stop");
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
    }
}
