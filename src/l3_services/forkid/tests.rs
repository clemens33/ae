//! Forkid F1. The files are real. Only the tool, pane and process table are scripted.
//! The identifiers in the two measured copies and the process record are masked.

use super::{Opened, Parent, Process, Seat, Verdict, World, judge, named, opened, parent, settle};
use crate::policy::{Handed, Proof, files};
use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

const OLD: &str = "11111111-1111-4111-8111-111111111111";
const NEW: &str = "22222222-2222-4222-8222-222222222222";
const NEXT: &str = "33333333-3333-4333-8333-333333333333";
const UUID: &str = "44444444-4444-4444-8444-444444444444";
const LAUNCH: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const TOOL: Process = Process {
    pid: 32_865,
    born: 1_798_122_408,
};
const MASK: &str = "/Users/example/projects/someuser9/ae-wt/forkid";
const SAMPLE: &str = r#"{
  "pid": 32865,
  "procStart": "Thu Dec 24 14:26:48 2026",
  "startedAt": 1798122408533,
  "cwd": "/Users/example/projects/someuser9/ae-wt/forkid",
  "version": "2.1.358",
  "kind": "interactive",
  "entrypoint": "cli",
  "pidDomain": "darwin",
  "status": "idle",
  "sessionId": "22222222-2222-4222-8222-222222222222"
}"#;

// The first three rows in each masked trace, before any work in the new conversation.
const ACCOUNT: &str = r#"{"type":"session-owner","sessionId":"22222222-2222-4222-8222-222222222222","accountUuid":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","organizationUuid":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb","via":"login"}
{"type":"api-request-route","sessionId":"22222222-2222-4222-8222-222222222222"}
{"type":"user","sessionId":"22222222-2222-4222-8222-222222222222","forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"33333333-3333-4333-8333-333333333333"},"timestamp":"2026-12-24T14:18:35.364Z"}
"#;
const ORGANIZATION: &str = r#"{"type":"session-owner","sessionId":"22222222-2222-4222-8222-222222222222","accountUuid":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","organizationUuid":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb","via":"login"}
{"type":"api-request-route","sessionId":"22222222-2222-4222-8222-222222222222"}
{"type":"user","sessionId":"22222222-2222-4222-8222-222222222222","forkedFrom":{"sessionId":"11111111-1111-4111-8111-111111111111","messageUuid":"33333333-3333-4333-8333-333333333333"},"timestamp":"2026-12-24T14:18:35.652Z"}
"#;
const ORIGINAL: &str = r#"{"type":"mode","sessionId":"11111111-1111-4111-8111-111111111111"}
{"type":"permission-mode","sessionId":"11111111-1111-4111-8111-111111111111"}
{"type":"session-owner","sessionId":"11111111-1111-4111-8111-111111111111","accountUuid":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","organizationUuid":"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb","via":"login"}
{"type":"atis-latch","sessionId":"11111111-1111-4111-8111-111111111111"}
{"type":"api-request-route","sessionId":"11111111-1111-4111-8111-111111111111"}
{"type":"file-history-snapshot"}
{"type":"file-history-snapshot"}
{"type":"user","sessionId":"11111111-1111-4111-8111-111111111111","timestamp":"2026-12-24T14:18:35.364Z"}
"#;

#[test]
fn the_measured_record_names_only_its_own_interactive_process() {
    let rig = Rig::new();
    let sample = SAMPLE.replace(MASK, rig.dir.to_str().expect("work dir"));
    let read = |s: &str| named(s.as_bytes(), TOOL, &rig.dir);
    assert_eq!(read(&sample).as_deref(), Some(NEW));
    assert_eq!(
        read(&sample.replace("idle", "waiting")).as_deref(),
        Some(NEW)
    );
    for (from, to) in [
        ("32865", "32866"),
        ("32865", r#""32865""#),
        ("darwin", "linux"),
        ("interactive", "background"),
        ("ae-forkid", "ae-other"),
        ("14:26:48", "14:26:49"),
        ("14:26:48", "14:26:88"),
        ("Thu Dec", "Thu Foo"),
        (NEW, "../untrusted"),
        (NEW, "AAAA2222-2222-4222-8222-222222222222"),
        (NEW, "22222222222242228222222222222222"),
        ("sessionId", "other"),
        ("procStart", "other"),
        ("pidDomain", "other"),
        ("kind", "other"),
        ("cwd", "other"),
    ] {
        let changed = sample.replace(from, to);
        assert_ne!(changed, sample);
        assert_eq!(read(&changed), None, "changed {from} to {to}");
    }
    for key in ["pid", "procStart", "cwd", "kind", "pidDomain", "sessionId"] {
        let field = sample
            .lines()
            .find(|line| line.contains(&format!("\"{key}\"")))
            .expect("field");
        assert_eq!(
            read(&sample.replace(&format!("\"{key}\""), "\"unused\"")),
            None,
            "missing {key}"
        );
        let twice = sample.replacen('{', &format!("{{{},", field.trim_end_matches(',')), 1);
        assert_eq!(read(&twice), None, "repeated {key}");
    }
    for bad in [
        "",
        "{",
        "[]",
        &format!("{sample}{{}}"),
        sample.trim_end_matches(['\n', '}']),
    ] {
        assert_eq!(read(bad), None);
    }
    assert_eq!(named(&[0xff], TOOL, &rig.dir), None);
}

#[test]
fn the_linux_record_counts_ticks_and_the_darwin_record_names_a_utc_date() {
    // Measured Linux field 22 and pid namespace, with the scratch seat and id substituted.
    let rig = Rig::new();
    let process = Process {
        pid: 194,
        born: 24_857_997,
    };
    let data = format!(
        r#"{{"pid":194,"sessionId":"{NEW}","cwd":"{}","procStart":"24857997","kind":"interactive","pidDomain":"linux::pid:[4026532380]"}}"#,
        rig.dir.display()
    );
    let read = |s: &str| named(s.as_bytes(), process, &rig.dir);
    assert_eq!(read(&data.replace("linux:", "foreign:")), None);
    assert_eq!(read(&data).as_deref(), Some(NEW));
    assert_eq!(read(&data.replace("24857997", "24857998")), None);
    assert_eq!(
        read(&data.replace("linux::pid:[4026532380]", "darwin")),
        None
    );
    assert_eq!(read(&data.replace("24857997", "024857997")), None);
    let date = data.replace("24857997", "Thu Dec 24 14:26:48 2026");
    assert_eq!(
        named(date.as_bytes(), Process { pid: 194, ..TOOL }, &rig.dir),
        None
    );
}

#[test]
fn both_measured_copies_name_the_source_before_the_first_new_turn() {
    assert_eq!(parent(OLD, ORIGINAL.as_bytes()), Parent::None);
    for copy in [ACCOUNT, ORGANIZATION] {
        assert_eq!(parent(NEW, copy.as_bytes()), Parent::Of(OLD.to_owned()));
        assert_eq!(parent(NEXT, copy.as_bytes()), Parent::Unclear);
    }
    for kind in ["assistant", "attachment", "system"] {
        let rows = ACCOUNT.replace("\"user\"", &format!("\"{kind}\""));
        assert_ne!(rows, ACCOUNT);
        assert_eq!(parent(NEW, rows.as_bytes()), Parent::Of(OLD.to_owned()));
    }
}

fn edge(id: &str, from: &str) -> String {
    format!(
        "{{\"type\":\"user\",\"sessionId\":\"{id}\",\"forkedFrom\":{{\"sessionId\":\"{from}\"}}}}\n"
    )
}

#[test]
fn a_later_parent_or_a_parent_in_message_text_cannot_supply_a_missing_edge() {
    let bare = format!(
        r#"{{"type":"user","sessionId":"{NEW}","message":{{"forkedFrom":{{"sessionId":"{OLD}"}}}}}}"#
    );
    let copied = edge(NEW, OLD);
    assert_eq!(
        parent(NEW, format!("{bare}\n{copied}").as_bytes()),
        Parent::None
    );
    let derived =
        format!(r#"{{"type":"derived-from","sessionId":"{NEW}","sessions":[{{"id":"{OLD}"}}]}}"#);
    assert_eq!(
        parent(NEW, format!("{derived}\n").as_bytes()),
        Parent::Unclear
    );
    assert_eq!(
        parent(NEW, format!("{derived}\n{copied}").as_bytes()),
        Parent::Of(OLD.to_owned())
    );
    for broken in [
        copied.replace(OLD, "../../not-an-id"),
        copied.replace(NEW, NEXT),
        copied.replace("sessionId", "other"),
        copied.replace("\"user\"", "\"user\",\"type\":\"user\""),
        copied.replace("\"forkedFrom\"", r#""forkedFrom":{},"forkedFrom""#),
        copied.replace(OLD, &format!("{OLD}\",\"sessionId\":\"{OLD}")),
        copied.replace(NEW, &format!("{NEW}\",\"sessionId\":\"{NEW}")),
        copied.replace(&format!("{{\"sessionId\":\"{OLD}\"}}"), "null"),
        format!("{{\n{copied}"),
        format!("{}{copied}", edge(NEXT, OLD)),
    ] {
        assert_ne!(broken, copied);
        assert_eq!(parent(NEW, broken.as_bytes()), Parent::Unclear, "{broken}");
    }
    assert_eq!(parent(NEW, b""), Parent::Unclear);
    assert_eq!(parent(NEW, &[0xff, b'\n']), Parent::Unclear);
    assert_eq!(parent(NEW, copied.trim_end().as_bytes()), Parent::Unclear);
}

#[test]
fn only_a_path_to_the_recorded_id_proves_a_move_and_it_names_the_leaf() {
    assert_eq!(
        judge(OLD, OLD, |_| panic!("Same needs no file")),
        Verdict::Same
    );
    assert_eq!(
        judge(OLD, NEW, |_| Parent::None),
        Verdict::Other(NEW.to_owned())
    );
    assert_eq!(judge(OLD, NEW, |_| Parent::Unclear), Verdict::Unknown);
    assert_eq!(
        judge(OLD, NEXT, |id| match id {
            NEXT => Parent::Of(NEW.to_owned()),
            NEW => Parent::Of(OLD.to_owned()),
            _ => panic!("past the recorded conversation"),
        }),
        Verdict::Moved(NEXT.to_owned())
    );
    assert_eq!(
        judge(OLD, NEXT, |id| if id == NEXT {
            Parent::Of(NEW.to_owned())
        } else {
            Parent::None
        }),
        Verdict::Other(NEXT.to_owned())
    );
    assert_eq!(
        judge(OLD, NEXT, |id| if id == NEXT {
            Parent::Of(NEW.to_owned())
        } else {
            Parent::Unclear
        }),
        Verdict::Unknown
    );
    assert_eq!(
        judge(OLD, NEXT, |id| Parent::Of(
            if id == NEXT { NEW } else { NEXT }.to_owned()
        )),
        Verdict::Unknown
    );
}

#[test]
fn the_sixteenth_edge_is_the_last_one_that_can_prove_the_move() {
    let chain: Vec<_> = (0..=17)
        .map(|i| format!("aca00000-aaaa-4aaa-8aaa-{i:012}"))
        .collect();
    for depth in [1, 16, 17] {
        let mut reads = 0;
        let result = judge(&chain[0], &chain[depth], |id| {
            reads += 1;
            assert!(reads <= 16);
            let at = chain.iter().position(|name| name == id).expect("a link");
            Parent::Of(chain[at - 1].clone())
        });
        if depth == 17 {
            assert_eq!(result, Verdict::Unknown);
        } else {
            assert_eq!(result, Verdict::Moved(chain[depth].clone()));
        }
    }
}

#[test]
fn only_a_settled_verified_continuation_can_be_reported() {
    let copied = Verdict::Moved(NEW.to_owned());
    assert_eq!(opened(true, &Verdict::Same), Opened::Expected);
    assert_eq!(opened(true, &copied), Opened::Copied(NEW.to_owned()));
    for seen in [
        Verdict::Same,
        copied,
        Verdict::Unknown,
        Verdict::Other(NEXT.to_owned()),
    ] {
        assert_eq!(opened(false, &seen), Opened::Unchecked, "{seen:?}");
    }
    for seen in [Verdict::Other(NEW.to_owned()), Verdict::Unknown] {
        assert_eq!(opened(true, &seen), Opened::Unchecked);
    }
}

/// A private session with one main seat. A script can replace the tool or its
/// live id on any look, including the look under the meta lock.
struct Rig {
    dir: PathBuf,
    reads: Cell<usize>,
    looks: Cell<usize>,
    born: i64,
    fail_at: usize,
    race: bool,
    next: &'static str,
    first: &'static str,
    ancestor: &'static str,
    started: &'static str,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
        let scratch = std::env::temp_dir().join(format!("ae-forkid-{}-{seq}", std::process::id()));
        fs::create_dir(&scratch).expect("a new scratch directory");
        let dir = scratch.canonicalize().expect("a physical path");
        let rig = Self {
            dir,
            reads: Cell::new(0),
            looks: Cell::new(0),
            born: TOOL.born,
            fail_at: usize::MAX,
            race: false,
            next: NEW,
            first: NEW,
            ancestor: OLD,
            started: "Thu Dec 24 14:26:48 2026",
        };
        fs::write(rig.dir.join("meta"),format!(
        "schema=2\nsession=s\nsession_id={UUID}\nwork_dir={0}\nseat.main=lead\nagent_bin.main=claude\n\
         config_home.main={0}\nlaunch_id.main={LAUNCH}\nharness_session.main={OLD}\n\
         harness_session_prior.main=codex:{NEXT}\nseat.peer=peer\nharness_session.peer={UUID}\n",
        rig.dir.display())).expect("write scratch roster");
        rig
    }

    fn seat(&self) -> Seat<'_> {
        Seat {
            dir: &self.dir,
            session_id: UUID,
            slot: "main",
            agent: "lead",
            launch: LAUNCH,
            binary: "claude",
            store: self.dir.to_str().expect("test path"),
            work_dir: &self.dir,
            conversation: OLD,
        }
    }

    fn meta(&self) -> String {
        fs::read_to_string(self.dir.join("meta")).expect("read roster")
    }

    fn guard(&self) -> PathBuf {
        crate::run::must_resume_marker(&self.dir, "main")
    }

    fn events(&self) -> String {
        String::from_utf8(crate::store::open(&self.dir).complete_records()).expect("read journal")
    }

    fn unchanged(&self, seat: &Seat<'_>, want: &Verdict) {
        let before = self.meta();
        let held = fs::read(self.guard()).ok();
        assert_eq!(&settle(seat, self), want);
        assert_eq!(self.meta(), before);
        assert_eq!(fs::read(self.guard()).ok(), held);
        assert!(!self.events().contains("session-id-replaced"));
    }

    fn proof(&self, process: &str) -> Proof {
        let text = self.meta();
        let binding = files::binding_of(text.as_bytes(), "main", process).expect("binding");
        let proof = Proof::fresh(
            binding,
            Handed {
                render: Some(crate::run::instructions_fingerprint("before the fork")),
                spend: None,
            },
        );
        files::write_proof(&self.dir, "main", &proof).expect("save proof");
        proof
    }
}

impl World for Rig {
    fn process(&self) -> Option<Process> {
        let look = self.looks.get() + 1;
        self.looks.set(look);
        (look != self.fail_at).then_some(Process {
            born: self.born,
            ..TOOL
        })
    }

    fn record(&self, pid: u32) -> Option<Vec<u8>> {
        assert_eq!(pid, TOOL.pid);
        let n = self.reads.get();
        if n == 0 && self.race {
            let winner = self.meta().replace(OLD, UUID);
            fs::write(self.dir.join("meta"), winner).expect("another publisher won");
        }
        self.reads.set(n + 1);
        let id = if n == 0 { self.first } else { self.next };
        Some(
            SAMPLE
                .replace(MASK, self.dir.to_str().expect("test path"))
                .replace(NEW, id)
                .replace("Thu Dec 24 14:26:48 2026", self.started)
                .into_bytes(),
        )
    }

    fn head(&self, id: &str) -> Option<Vec<u8>> {
        match id {
            NEW => Some(ACCOUNT.replace(OLD, self.ancestor).into_bytes()),
            UUID => Some(ORIGINAL.replace(OLD, UUID).into_bytes()),
            NEXT => Some(edge(NEXT, NEW).into_bytes()),
            _ => None,
        }
    }
}

#[test]
fn the_birth_is_an_instant_even_when_local_summer_time_changes() {
    // Measured winter: 15:26:48 CET. Summer: 16:26:48 CEST. The input
    // provided by the process door is already in unix seconds, on both hosts.
    for (utc, instant, offset) in [
        ("Thu Dec 24 14:26:48 2026", 1_798_122_408, 3600),
        ("Wed Jun 24 14:26:48 2026", 1_782_311_208, 7200),
    ] {
        let mut rig = Rig::new();
        rig.first = OLD;
        rig.next = OLD;
        rig.started = utc;
        rig.born = instant;
        rig.unchanged(&rig.seat(), &Verdict::Same);
        rig.born = instant - offset;
        rig.unchanged(&rig.seat(), &Verdict::Unknown);
    }
}

#[test]
fn an_idle_record_left_after_a_kill_is_not_a_live_process() {
    let mut rig = Rig::new();
    rig.fail_at = 1;
    rig.unchanged(&rig.seat(), &Verdict::Unknown);
    rig.fail_at = usize::MAX;
    rig.born += 1;
    rig.unchanged(&rig.seat(), &Verdict::Unknown);
    rig.born = TOOL.born;
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
}

#[test]
fn the_process_has_to_survive_both_reads_and_the_conversation_must_stay_put() {
    for gap in 1..=4 {
        let mut rig = Rig::new();
        rig.fail_at = gap;
        rig.unchanged(&rig.seat(), &Verdict::Unknown);
    }
    for later in [NEXT, OLD] {
        let mut rig = Rig::new();
        rig.next = later;
        rig.unchanged(&rig.seat(), &Verdict::Unknown);
        assert!(rig.reads.get() >= 2);
    }
}

#[test]
fn no_live_seat_is_reassigned_on_a_foreign_conversation_or_a_missing_link() {
    let mut rig = Rig::new();
    rig.first = UUID;
    rig.next = UUID;
    rig.unchanged(&rig.seat(), &Verdict::Other(UUID.to_owned()));
    rig.reads.set(0);
    rig.first = NEW;
    rig.next = NEW;
    rig.ancestor = LAUNCH;
    rig.unchanged(&rig.seat(), &Verdict::Unknown);
    rig.ancestor = OLD;
    rig.reads.set(0);
    rig.first = LAUNCH;
    rig.next = LAUNCH;
    // The file itself is missing, distinct from a file proving a different root.
    rig.unchanged(&rig.seat(), &Verdict::Unknown);
}

#[test]
fn a_conversation_moved_twice_records_the_tip_and_only_the_replaced_id_is_added() {
    let mut rig = Rig::new();
    rig.first = NEXT;
    rig.next = NEXT;
    // No fabricated intermediate prior: the roster still names OLD.
    let before = rig
        .meta()
        .replace(&format!("codex:{NEXT}"), &format!("codex:{UUID}"));
    fs::write(rig.dir.join("meta"), before).expect("prior from an earlier tool");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEXT.to_owned()));
    let after = rig.meta();
    assert!(
        after
            .lines()
            .any(|line| line == format!("harness_session.main={NEXT}"))
    );
    assert!(
        after
            .lines()
            .any(|line| line == format!("harness_session_prior.main=codex:{UUID},claude:{OLD}"))
    );
    assert!(
        after
            .lines()
            .any(|line| line == format!("harness_session.peer={UUID}"))
    );
    let guard = fs::read_to_string(rig.guard()).expect("durable strict resume");
    assert!(guard.lines().any(|line| line == format!("{NEXT} {LAUNCH}")));
}

#[test]
fn a_move_keeps_every_guard_and_a_retry_does_not_repeat_the_move() {
    let rig = Rig::new();
    let seat = rig.seat();
    let before = format!("{OLD} {LAUNCH}\n{UUID} {UUID}\n");
    fs::write(rig.guard(), &before).expect("old strict resume");
    assert_eq!(settle(&seat, &rig), Verdict::Moved(NEW.to_owned()));
    let after = rig.meta();
    assert!(after.contains(&format!("harness_session.main={NEW}\n")));
    assert!(after.contains(&format!(
        "harness_session_prior.main=codex:{NEXT},claude:{OLD}\n"
    )));
    let guard = fs::read_to_string(rig.guard()).expect("strict resume");
    for line in before.lines() {
        assert!(guard.lines().any(|held| held == line));
    }
    let line = format!("{NEW} {LAUNCH}");
    assert_eq!(guard.lines().filter(|held| *held == line).count(), 1);
    let events = rig.events();
    let moved: Vec<_> = events
        .lines()
        .filter(|event| event.contains("session-id-replaced"))
        .collect();
    assert_eq!(moved.len(), 1);
    assert!(moved[0].contains(OLD) && moved[0].contains(NEW));
    assert!(!events.contains("accountUuid") && !events.contains("messageUuid"));
    assert_eq!(settle(&seat, &rig), Verdict::Same);
    assert_eq!(
        settle(
            &Seat {
                conversation: NEW,
                ..seat
            },
            &rig
        ),
        Verdict::Same
    );
    assert_eq!(rig.meta(), after);
    assert_eq!(fs::read_to_string(rig.guard()).expect("held marker"), guard);
    assert_eq!(rig.events(), events);
}

#[test]
fn a_failed_strict_write_cannot_move_the_record_and_a_staged_line_is_retryable() {
    let rig = Rig::new();
    fs::create_dir(rig.guard()).expect("block the marker");
    rig.unchanged(&rig.seat(), &Verdict::Unknown);
    fs::remove_dir(rig.guard()).expect("remove the obstruction");
    let line = format!("{NEW} {LAUNCH}\n");
    fs::write(rig.guard(), &line).expect("crash after staging, before publication");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    assert_eq!(fs::read_to_string(rig.guard()).expect("guard"), line);
}

#[test]
fn the_live_proof_follows_the_local_start_but_the_old_origin_does_not_follow_the_copy() {
    let rig = Rig::new();
    let process = "32865:ThuDec241526482026";
    let mut wanted = rig.proof(process);
    assert!(wanted.captured(&format!("main:{LAUNCH}:{process}"), NEW));
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    assert_eq!(
        files::read_proof(&rig.dir, "main"),
        files::OnDisk::Proof(wanted)
    );
}

#[test]
fn the_proof_of_a_different_process_is_never_rebound() {
    let rig = Rig::new();
    let original = rig.proof("328650:ThuDec241526482026");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    assert_eq!(
        files::read_proof(&rig.dir, "main"),
        files::OnDisk::Proof(original)
    );
}

#[test]
fn a_crash_after_meta_cannot_give_the_copy_the_old_origin() {
    let rig = Rig::new();
    let process = "32865:ThuDec241526482026";
    let held = rig.proof(process);
    let disk = rig.meta();
    let moved = disk.replace(
        &format!("harness_session.main={OLD}"),
        &format!("harness_session.main={NEW}"),
    );
    let binding = files::binding_of(moved.as_bytes(), "main", process).expect("new binding");
    assert!(
        held.continues(&files::binding_of(disk.as_bytes(), "main", process).expect("old binding"))
    );
    assert!(!held.continues(&binding));
}

#[test]
fn a_missing_journal_row_does_not_undo_a_durable_move() {
    let rig = Rig::new();
    let path = crate::store::open(&rig.dir).events_path();
    fs::create_dir(&path).expect("the journal cannot be opened");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    assert!(
        rig.meta()
            .contains(&format!("harness_session.main={NEW}\n"))
    );
    assert!(
        fs::read_to_string(rig.guard())
            .expect("strict record")
            .contains(&format!("{NEW} {LAUNCH}\n"))
    );
    fs::remove_dir(path).expect("repair journal");
    rig.unchanged(
        &Seat {
            conversation: NEW,
            ..rig.seat()
        },
        &Verdict::Same,
    );
}

#[test]
fn no_stale_snapshot_can_overwrite_a_different_seat_or_another_decision() {
    let rig = Rig::new();
    let seat = rig.seat();
    for stale in [
        Seat {
            session_id: OLD,
            ..seat
        },
        Seat {
            slot: "lost",
            ..seat
        },
        Seat {
            agent: "substitute",
            ..seat
        },
        Seat {
            launch: UUID,
            ..seat
        },
        Seat {
            binary: "codex",
            ..seat
        },
        Seat {
            store: "/a/different/home",
            ..seat
        },
        Seat {
            work_dir: Path::new("/"),
            ..seat
        },
        Seat {
            conversation: UUID,
            ..seat
        },
    ] {
        rig.unchanged(&stale, &Verdict::Unknown);
    }
    assert_eq!(settle(&seat, &rig), Verdict::Moved(NEW.to_owned()));
}

#[test]
fn a_slot_work_directory_takes_precedence_over_the_session_directory() {
    let rig = Rig::new();
    let text = rig.meta().replace("work_dir=", "work_dir.main=");
    fs::write(rig.dir.join("meta"), format!("{text}work_dir=/\n")).expect("two work dirs");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
}

#[test]
fn repeated_guards_for_the_replaced_id_do_not_exhaust_the_launch() {
    let rig = Rig::new();
    let line = format!("{OLD} {LAUNCH}\n");
    fs::write(rig.guard(), line.repeat(6)).expect("six copies");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    let disk = fs::read_to_string(rig.guard()).expect("two distinct guards");
    assert_eq!(disk.lines().count(), 2);
    assert!(disk.lines().any(|row| row == line.trim_end()));
    assert!(disk.lines().any(|row| row == format!("{NEW} {LAUNCH}")));
}

#[test]
fn a_full_marker_has_room_for_the_new_copy_by_retiring_only_this_starts_obsolete_lines() {
    let rig = Rig::new();
    let mut staged = format!("{OLD} {LAUNCH}\n{UUID} {UUID}\n");
    for i in 0..4 {
        use std::fmt::Write as _;
        writeln!(staged, "eeeeeeee-eeee-4eee-8eee-{i:012} {LAUNCH}").expect("stage old copy");
    }
    fs::write(rig.guard(), staged).expect("six held lines");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    let disk = fs::read_to_string(rig.guard()).expect("strict resume");
    assert!(disk.len() <= 512);
    for line in [
        format!("{OLD} {LAUNCH}"),
        format!("{NEW} {LAUNCH}"),
        format!("{UUID} {UUID}"),
    ] {
        assert!(
            disk.lines().any(|row| row == line),
            "{line} missing from {disk}"
        );
    }
    assert!(
        rig.meta()
            .contains(&format!("harness_session.main={NEW}\n"))
    );
}

#[test]
fn a_full_marker_of_other_launches_never_loses_a_line() {
    let rig = Rig::new();
    let mut staged = String::new();
    for i in 0..6 {
        use std::fmt::Write as _;
        writeln!(staged, "{OLD} eeeeeeee-eeee-4eee-8eee-{i:012}").expect("other launch");
    }
    fs::write(rig.guard(), staged).expect("a full marker");
    rig.unchanged(&rig.seat(), &Verdict::Unknown);
}

#[test]
fn a_full_prior_list_loses_only_the_oldest_and_keeps_the_replaced_id_last() {
    let rig = Rig::new();
    let prior = format!(
        "codex:{NEXT},claude:{UUID},codex:{LAUNCH},claude:dddddddd-dddd-4ddd-8ddd-dddddddddddd"
    );
    let text = rig.meta().replace(&format!("codex:{NEXT}"), &prior);
    fs::write(rig.dir.join("meta"), text).expect("four priors");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    let expected = format!(
        "harness_session_prior.main=claude:{UUID},codex:{LAUNCH},claude:dddddddd-dddd-4ddd-8ddd-dddddddddddd,claude:{OLD}"
    );
    assert!(rig.meta().lines().any(|row| row == expected));
    assert!(
        rig.meta()
            .contains(&format!("harness_session.main={NEW}\n"))
    );
}

#[test]
fn a_removed_work_directory_does_not_authorize_publication() {
    let rig = Rig::new();
    let gone = rig.dir.join("gone");
    let text = rig.meta().replace(
        &format!("work_dir={}", rig.dir.display()),
        &format!("work_dir={}", gone.display()),
    );
    fs::write(rig.dir.join("meta"), text).expect("missing directory");
    rig.unchanged(
        &Seat {
            work_dir: &gone,
            ..rig.seat()
        },
        &Verdict::Unknown,
    );
}

#[test]
fn a_proof_of_another_launch_cannot_be_taken_even_with_the_same_pid() {
    let rig = Rig::new();
    let disk = rig.meta();
    let path = rig.dir.join("meta");
    fs::write(&path, disk.replace(LAUNCH, UUID)).expect("other launch");
    let held = rig.proof("32865:ThuDec241526482026");
    fs::write(path, disk).expect("restore launch");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    assert_eq!(
        files::read_proof(&rig.dir, "main"),
        files::OnDisk::Proof(held)
    );
}

#[test]
fn a_different_publisher_winning_during_discovery_keeps_its_choice() {
    let mut rig = Rig::new();
    rig.race = true;
    let winner = rig.meta().replace(OLD, UUID);
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Unknown);
    assert_eq!(rig.meta(), winner);
    assert!(!rig.guard().exists());
    assert!(!rig.events().contains("session-id-replaced"));
}

#[test]
fn the_two_read_budgets_are_in_bytes() {
    assert_eq!(super::RECORD_CAP, 65_536);
    assert_eq!(super::HEAD, 8_388_608);
}

#[test]
fn neither_an_unknown_domain_nor_tick_zero_proves_a_birth() {
    let rig = Rig::new();
    let sample = SAMPLE.replace(MASK, rig.dir.to_str().expect("work dir"));
    assert_eq!(
        named(sample.as_bytes(), TOOL, &rig.dir).as_deref(),
        Some(NEW)
    );
    assert_eq!(
        named(
            sample.replace("darwin", "foreign").as_bytes(),
            TOOL,
            &rig.dir
        ),
        None
    );
    assert_eq!(super::ticks("1"), Some(1));
    assert_eq!(super::ticks("0"), None);
}

#[test]
fn a_valid_leaf_cannot_make_a_pending_source_an_id() {
    assert_eq!(judge("pending", NEW, |_| Parent::None), Verdict::Unknown);
}

#[test]
fn the_expected_id_alone_does_not_prove_a_resume_when_publication_failed() {
    let rig = Rig::new();
    fs::create_dir(rig.guard()).expect("no file can be staged here");
    assert_eq!(
        super::observed(&rig.seat(), &rig, NEW),
        Some(Opened::Unchecked)
    );
    assert!(
        rig.meta()
            .contains(&format!("harness_session.main={OLD}\n"))
    );
}

#[test]
fn the_last_byte_fits_without_retiring_an_earlier_copy() {
    let rig = Rig::new();
    let line = format!("{NEW} {LAUNCH}\n");
    let mut before = format!("{OLD} {LAUNCH}\n{NEXT} {LAUNCH}\n");
    before.push_str(&"x".repeat(512 - before.len() - line.len() - 1));
    before.push('\n');
    fs::write(rig.guard(), &before).expect("one line free");
    assert_eq!(settle(&rig.seat(), &rig), Verdict::Moved(NEW.to_owned()));
    before.push_str(&line);
    assert_eq!(fs::read_to_string(rig.guard()).expect("all lines"), before);
}
