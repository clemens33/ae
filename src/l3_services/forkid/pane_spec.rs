//! The real world behind [`super::settle_pane`]: a tool in a tmux pane, its
//! birth from the process table, and Claude's files on disk.
#![allow(
    clippy::disallowed_methods,
    reason = "the fixture writes and reads its own scratch files"
)]

use super::{
    HEAD, Opened, Pane, RECORD_CAP, Verdict, World, differs, in_pane, observed, opened_in,
    settle_pane,
};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

type Tmux = crate::transport::quietwd_spec::Rig;

pub(crate) const OLD: &str = "11111111-1111-4111-8111-111111111111";
pub(crate) const NEW: &str = "22222222-2222-4222-8222-222222222222";
const LATER: &str = "33333333-3333-4333-8333-333333333333";
const UUID: &str = "44444444-4444-4444-8444-444444444444";
const LAUNCH: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

pub(crate) struct Seat {
    pub(crate) tmux: Tmux,
    home: PathBuf,
    work: PathBuf,
    process: super::Process,
}

impl Seat {
    /// A pane that runs a copy of this test binary under the name claude, in a
    /// session whose record names `OLD`.
    pub(crate) fn new(tag: &str) -> Self {
        let tmux = Tmux::new(tag);
        let claude = tmux.path("claude");
        let own = crate::shape::resolved_exe().expect("the test binary itself");
        std::fs::copy(own, &claude).expect("the fixture tool");
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).expect("a mode");
        let run = format!(
            "exec '{}' --ignored fixture_sleeper >/dev/null 2>&1",
            claude.display()
        );
        tmux.must(&["respawn-pane", "-k", "-t", &tmux.pane, &run]);
        let work = tmux.path("work");
        std::fs::create_dir(&work).expect("a work directory");
        let work = work.canonicalize().expect("its physical path");
        let home = tmux.path("home");
        std::fs::create_dir_all(home.join("sessions")).expect("a store");
        let home = home.canonicalize().expect("its physical path");
        std::fs::create_dir_all(tmux.path("state")).expect("a session");
        std::fs::write(
            tmux.path("state").join("meta"),
            format!(
                "schema=2\nsession=current\nsession_id={UUID}\nwork_dir={}\nseat.main=lead\n\
                 agent_bin.main=claude\nconfig_home.main={}\nlaunch_id.main={LAUNCH}\n\
                 harness_session.main={OLD}\n",
                work.display(),
                home.display()
            ),
        )
        .expect("a meta");
        let until = Instant::now() + Duration::from_secs(10);
        let process = loop {
            let world = pane(&tmux, &home, &work);
            if let Some(process) = world.process() {
                break process;
            }
            assert!(Instant::now() < until, "the pane never ran the tool");
            std::thread::sleep(Duration::from_millis(20));
        };
        let seat = Self {
            tmux,
            home,
            work,
            process,
        };
        seat.conversation(OLD, None);
        seat.conversation(NEW, Some(OLD));
        seat
    }

    pub(crate) fn file(&self, id: &str) -> PathBuf {
        let key = crate::carry::project_key(&self.work);
        self.home
            .join("projects")
            .join(key)
            .join(format!("{id}.jsonl"))
    }

    fn conversation(&self, id: &str, from: Option<&str>) {
        let from = from.map_or_else(String::new, |from| {
            format!(r#","forkedFrom":{{"sessionId":"{from}"}}"#)
        });
        let file = self.file(id);
        std::fs::create_dir_all(file.parent().expect("a project")).expect("a project");
        std::fs::write(
            file,
            format!("{{\"type\":\"user\",\"sessionId\":\"{id}\"{from}}}\n"),
        )
        .expect("a conversation");
    }

    fn record(&self) -> PathBuf {
        let pid = self.process.pid;
        self.home.join("sessions").join(format!("{pid}.json"))
    }

    /// Claude's record of the running tool, which works in `id`.
    pub(crate) fn works_in(&self, id: &str) {
        let pid = self.process.pid;
        let (domain, born) = if cfg!(target_os = "linux") {
            let space = super::pid_namespace(pid).expect("a namespace");
            (format!("linux::{space}"), self.process.born.to_string())
        } else {
            let argv = crate::procs::PsArgv::lstart_of(pid);
            let (true, born) = crate::transport::run_ps_utc(&argv).expect("ps ran") else {
                panic!("the tool is gone");
            };
            ("darwin".to_owned(), born.trim().to_owned())
        };
        let text = format!(
            r#"{{"pid":{pid},"procStart":"{born}","pidDomain":"{domain}","kind":"interactive","cwd":"{}","sessionId":"{id}"}}"#,
            self.work.display()
        );
        std::fs::write(self.record(), text).expect("a record");
    }

    /// Whether the very process the seat started with still runs in its pane.
    pub(crate) fn lives(&self) -> bool {
        pane(&self.tmux, &self.home, &self.work).process() == Some(self.process)
    }

    fn settle(&self) -> Verdict {
        let tmux = &self.tmux;
        settle_pane(&tmux.path("state"), &tmux.server, &tmux.pane, "main")
    }

    fn opened(&self) -> Opened {
        let tmux = &self.tmux;
        let at = (tmux.pane.as_str(), "main");
        opened_in(&tmux.path("state"), &tmux.server, at, OLD)
    }

    pub(crate) fn records(&self, id: &str) -> bool {
        std::fs::read_to_string(self.tmux.path("state").join("meta"))
            .expect("the meta")
            .contains(&format!("harness_session.main={id}\n"))
    }
}

fn pane<'a>(tmux: &'a Tmux, home: &std::path::Path, work: &std::path::Path) -> Pane<'a> {
    Pane {
        server: &tmux.server,
        at: &tmux.pane,
        owner: ("current", "lead"),
        binary: "claude",
        store: home.to_owned(),
        work_dir: work.to_owned(),
    }
}

#[test]
fn a_live_pane_moves_to_the_copy_its_own_tool_names() {
    let seat = Seat::new("forkmove");
    assert_eq!(seat.settle(), Verdict::Unknown, "no record proves nothing");
    seat.works_in(OLD);
    assert_eq!(
        (seat.settle(), seat.opened()),
        (Verdict::Same, Opened::Expected)
    );
    assert_eq!(differs(&seat.home, seat.process.pid, OLD), None);
    seat.works_in(NEW);
    let other = differs(&seat.home, seat.process.pid, OLD);
    assert_eq!(other.as_deref(), Some(NEW));
    assert!(seat.records(OLD));
    assert_eq!(seat.opened(), Opened::Copied(NEW.to_owned()));
    assert!(seat.records(NEW));
    // Another reader recorded it first: the line back to the old one decides.
    assert_eq!(seat.settle(), Verdict::Same);
    assert_eq!(seat.opened(), Opened::Copied(NEW.to_owned()));
    assert!(super::copy_recorded(&seat.tmux.path("state"), "main"));
    // A pane that no longer says it is this seat's proves nothing.
    let name = |name: &str| {
        let pane = &seat.tmux.pane;
        seat.tmux
            .must(&["set-option", "-p", "-t", pane, "@ae_agent", name]);
    };
    name("other");
    assert_eq!(seat.settle(), Verdict::Unknown);
    name("lead");
    assert_eq!(seat.settle(), Verdict::Same);
    // A conversation that began on its own is no copy, though it is recorded.
    seat.conversation(NEW, None);
    assert_eq!(seat.opened(), Opened::Elsewhere(NEW.to_owned()));
}

/// The real pane, whose tool goes on in `LATER` after the first look.
struct Turning<'a> {
    seat: &'a Seat,
    pane: Pane<'a>,
    looks: std::cell::Cell<u32>,
}

impl World for Turning<'_> {
    fn process(&self) -> Option<super::Process> {
        self.pane.process()
    }

    fn record(&self, pid: u32) -> Option<Vec<u8>> {
        let bytes = self.pane.record(pid);
        self.looks.set(self.looks.get() + 1);
        self.seat.works_in(LATER);
        bytes
    }

    fn head(&self, id: &str) -> Option<Vec<u8>> {
        self.pane.head(id)
    }
}

#[test]
fn a_report_names_the_conversation_it_recorded_when_the_tool_goes_on_meanwhile() {
    let seat = Seat::new("forkturn");
    seat.conversation(LATER, Some(NEW));
    seat.works_in(NEW);
    let (state, at) = (seat.tmux.path("state"), &seat.tmux);
    let mut looks = 0;
    let said = in_pane(&state, &at.server, (&at.pane, "main"), |row, _| {
        let world = Turning {
            seat: &seat,
            pane: pane(at, &seat.home, &seat.work),
            looks: std::cell::Cell::new(0),
        };
        let said = observed(row, &world, OLD);
        looks = world.looks.get();
        said
    });
    assert!(looks > 0, "the tool went on during the look");
    match said {
        Some(Opened::Copied(id)) => assert!(id == NEW && seat.records(NEW), "{id}"),
        // The one it saw, which it could not record: nothing was written.
        Some(Opened::Elsewhere(id)) => assert!(id == NEW && seat.records(OLD), "{id}"),
        other => panic!("{other:?}"),
    }
    // The next look finds the later one and follows it from the first.
    assert_eq!(seat.settle(), Verdict::Moved(LATER.to_owned()));
    assert!(seat.records(LATER));
}

#[test]
fn only_plain_bounded_files_are_read() {
    let seat = Seat::new("forkfiles");
    let world = pane(&seat.tmux, &seat.home, &seat.work);
    let pid = seat.process.pid;
    seat.works_in(NEW);
    assert!(world.record(pid).is_some() && world.head(NEW).is_some());

    let aside = seat.home.join("aside");
    std::fs::rename(seat.record(), &aside).expect("aside");
    std::os::unix::fs::symlink(&aside, seat.record()).expect("a link");
    assert_eq!(world.record(pid), None, "a linked record");
    assert_eq!(differs(&seat.home, pid, OLD), None);
    std::fs::remove_file(seat.record()).expect("the link");
    let cap = usize::try_from(RECORD_CAP).expect("a size");
    std::fs::write(seat.record(), vec![b' '; cap]).expect("at the cap");
    let read = || super::process_record(&seat.home, pid).map(|bytes| bytes.len());
    assert_eq!(read(), Some(cap));
    std::fs::write(seat.record(), vec![b' '; cap + 1]).expect("past the cap");
    assert_eq!(read(), None, "an oversized record");

    std::fs::rename(seat.file(NEW), &aside).expect("aside");
    std::os::unix::fs::symlink(&aside, seat.file(NEW)).expect("a link");
    assert_eq!(world.head(NEW), None, "a linked conversation");
    std::fs::remove_file(seat.file(NEW)).expect("the link");
    let long = std::fs::File::create(seat.file(NEW)).expect("a long conversation");
    long.set_len(HEAD + 1).expect("its length");
    let read = world.head(NEW).map(|bytes| bytes.len());
    assert_eq!(read, usize::try_from(HEAD).ok(), "the first bytes only");
}

#[test]
#[cfg(target_os = "linux")]
fn a_record_of_another_pid_namespace_proves_nothing() {
    let seat = Seat::new("forkspace");
    seat.works_in(OLD);
    assert_eq!(seat.settle(), Verdict::Same);
    let text = std::fs::read_to_string(seat.record()).expect("the record");
    let space = super::pid_namespace(seat.process.pid).expect("a namespace");
    std::fs::write(seat.record(), text.replace(&space, "pid:[1]")).expect("another one");
    assert_eq!(seat.settle(), Verdict::Unknown);
}
