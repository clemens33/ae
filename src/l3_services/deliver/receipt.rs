//! The look at a seat that a paste's receipt rests on, and the receipt a
//! delivery leaves when it pasted and did not see the submit.
//!
//! A receipt is the only thing `resubmit` acts on. It is written by the
//! delivery that pasted, while that delivery still holds the target send lock,
//! so a later delivery's rows come after it. A later delivery may write its
//! confirmed row only after it let the lock go, so the receipt also names the
//! pane's paste mark, which every later paste replaces under that lock.

use std::io::{self, Write};
use std::path::Path;
use std::time::SystemTime;

use crate::events::PasteReceipt;
use crate::inventory::ServerId;
use crate::meta::Rows;
use crate::store::SourceRead;
use crate::tmux::OptionReading;
use crate::tool::ToolKind;
use crate::transport;

use super::{Request, Shape, notice, pane_file, target_meta_dir};

/// The kind of file a pane's paste mark is, beside its send lock.
const MARK: &str = "paste-mark";

/// A mark is a pid and a clock reading; nothing longer is one.
const MARK_MAX: u64 = 128;

/// Replace the paste mark of `pane`, under its send lock, before the last reads
/// of the pane that a paste follows. The old mark goes first, so a publish that
/// then fails leaves none, and no receipt matches none.
///
/// # Errors
///
/// The old mark may still stand, neither removed nor replaced: then nothing may
/// be pasted, or a receipt would outlive the paste.
pub(crate) fn mark(dir: &Path, pane: &str) -> io::Result<()> {
    let (root, name) =
        pane_file(dir, MARK, pane).ok_or_else(|| io::Error::other("no lock directory"))?;
    let path = root.join(name);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let fresh = format!("{}.{nanos}", std::process::id());
    let gone = match std::fs::remove_file(&path) {
        Ok(()) => true,
        Err(why) => why.kind() == io::ErrorKind::NotFound,
    };
    let published = crate::store::publish_private(&path, fresh.as_bytes());
    if gone { Ok(()) } else { published }
}

/// The paste mark `pane` carries now, or `None` where none can be read.
pub(crate) fn marked(dir: &Path, pane: &str) -> Option<String> {
    let (root, name) = pane_file(dir, MARK, pane)?;
    match crate::store::read_capped_in(&root, &name, MARK_MAX) {
        Ok(SourceRead::Ready(bytes)) => String::from_utf8(bytes).ok(),
        _ => None,
    }
}

/// One look at a pane as a seat: the server's own socket, the session
/// incarnation the pane is stamped with, the one recorded tool start under it
/// with its `ps` start identity, and that tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeatStart {
    pub(crate) server: String,
    pub(crate) session_uuid: String,
    /// `<slot>:<launch_id>:<pid>`, the seat's `launched.<slot>` row.
    pub(crate) start: String,
    /// The letters and digits of `ps -o lstart=` for that pid.
    pub(crate) identity: String,
    pub(crate) tool: ToolKind,
}

/// Why a look names no seat start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unseen {
    /// The pane's own stamps do not name this seat of this session.
    Seat(&'static str),
    /// The seat's recorded tool start is not the one process live under the
    /// pane.
    Start(String),
}

/// A pane, and the seat of the session in `dir` it is expected to be.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Seat<'a> {
    pub(crate) server: &'a ServerId,
    pub(crate) pane: &'a str,
    pub(crate) dir: &'a Path,
    pub(crate) session: &'a str,
    pub(crate) slot: &'a str,
}

impl<'a> Seat<'a> {
    /// The pane of `request` as the seat of the session in `dir`.
    pub(super) fn of(request: &'a Request<'_>, dir: &'a Path) -> Self {
        Self {
            server: request.server,
            pane: request.pane,
            dir,
            session: session_of(request),
            slot: request.pane_slot,
        }
    }
}

/// The tool start the seat's meta records now.
struct Recorded {
    session_uuid: String,
    start: String,
    pid: u32,
    binary: String,
    tool: ToolKind,
}

/// The recorded start of `slot` in the meta of `dir`, read through the
/// classified no-follow door: the `launched.<slot>` row of the seat's CURRENT
/// launch, with the session's id and the seat's recorded tool.
fn recorded(dir: &Path, slot: &str) -> Result<Recorded, &'static str> {
    let Ok(SourceRead::Ready(bytes)) =
        crate::store::read_capped_in(dir, crate::store::META, u64::MAX)
    else {
        return Err("the session meta cannot be read");
    };
    let sole = |key: &str| {
        crate::meta::sole_value(&bytes, key).and_then(|row| std::str::from_utf8(row).ok())
    };
    let Rows::Valid(launched) = crate::meta::launched(&bytes, slot) else {
        return Err("the seat records no whole tool start");
    };
    let (launch, pid) = launched
        .start
        .strip_prefix(slot)
        .and_then(|rest| rest.strip_prefix(':')?.rsplit_once(':'))
        .ok_or("the seat's recorded start is damaged")?;
    if sole(&format!("launch_id.{slot}")) != Some(launch) {
        return Err("the recorded start is not of the seat's current launch");
    }
    let pid = pid
        .parse::<u32>()
        .map_err(|_| "the seat's recorded start is damaged")?;
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let binary = meta
        .roster()
        .iter()
        .find(|entry| entry.slot == slot)
        .and_then(|entry| entry.binary.clone())
        .ok_or("the seat records no tool")?;
    let tool = ToolKind::from_known_binary_name(&binary).ok_or("the seat records no known tool")?;
    let session_uuid = sole("session_id")
        .filter(|id| crate::archive::is_canonical_uuid(id))
        .ok_or("the session records no id")?
        .to_owned();
    Ok(Recorded {
        session_uuid,
        start: launched.start,
        pid,
        binary,
        tool,
    })
}

/// The `ps` start identity of `pid`, or `None` when it cannot be read.
pub(crate) fn identity_of(pid: u32) -> Option<String> {
    match transport::run_ps_observed(&crate::procs::PsArgv::lstart_of(pid)) {
        Some((true, printed)) => crate::procs::start_identity(&printed),
        _ => None,
    }
}

/// The pane's own stamps naming this seat: its socket and session incarnation.
fn stamped(seat: Seat<'_>) -> Result<(String, String), Unseen> {
    let viewer = transport::observe_viewer(seat.server, seat.pane)
        .ok_or(Unseen::Seat("the pane cannot be read"))?;
    if seat.slot.is_empty() || viewer.slot.as_deref() != Some(seat.slot) {
        return Err(Unseen::Seat("the pane is not stamped with this slot"));
    }
    if viewer.session.as_deref() != Some(seat.session) {
        return Err(Unseen::Seat("the pane is not in this session"));
    }
    let OptionReading::Set(uuid) = viewer.session_uuid else {
        return Err(Unseen::Seat("the pane carries no session id"));
    };
    let socket = viewer
        .socket_path
        .filter(|path| !path.is_empty())
        .ok_or(Unseen::Seat("the pane's server socket cannot be read"))?;
    Ok((socket, uuid))
}

/// The whole look: the pane is stamped as this seat of this session
/// incarnation, the meta records a tool start of the seat's current launch, and
/// that process is the one outermost process of the recorded tool under the
/// pane, with its start identity read from `ps`.
///
/// NAMED RESIDUAL: a start identity is `ps` local time to the second; two
/// starts of one pid in one second under one pane are not told apart.
pub(crate) fn look(seat: Seat<'_>) -> Result<SeatStart, Unseen> {
    let (server, session_uuid) = stamped(seat)?;
    let record = recorded(seat.dir, seat.slot).map_err(|why| Unseen::Start(why.to_owned()))?;
    if record.session_uuid != session_uuid {
        return Err(Unseen::Seat(
            "the pane is stamped with another session incarnation",
        ));
    }
    let pane_pid = transport::observe_pane_probe(seat.server, seat.pane)
        .and_then(|probe| probe.pid)
        .ok_or(Unseen::Seat("the pane's process cannot be read"))?;
    let table = crate::procs::snapshot()
        .ok_or_else(|| Unseen::Start("the process table cannot be read".to_owned()))?;
    let live = crate::procs::outer_tool(&table, pane_pid, &record.binary).map_err(Unseen::Start)?;
    if live != record.pid {
        return Err(Unseen::Start(format!(
            "the recorded start is pid {}, the tool under the pane is pid {live}",
            record.pid
        )));
    }
    let identity = identity_of(record.pid)
        .ok_or_else(|| Unseen::Start("the tool's start time cannot be read".to_owned()))?;
    Ok(SeatStart {
        server,
        session_uuid,
        start: record.start,
        identity,
        tool: record.tool,
    })
}

/// The seat of `request`'s target, when its delivery may leave a receipt: a
/// send or a watchdog update into a seat with a modelled composer.
fn eligible<'a>(request: &'a Request<'_>, dir: &'a Path, modelled: bool) -> Option<Seat<'a>> {
    let allowed = request.shape == Shape::Send
        || (request.shape == Shape::Context && crate::watchdog::context_update(request.action));
    (allowed && modelled && !request.pane_slot.is_empty()).then(|| Seat::of(request, dir))
}

/// The session the target seat belongs to.
fn session_of<'a>(request: &'a Request<'_>) -> &'a str {
    if request.target_session.is_empty() {
        request.own_session
    } else {
        request.target_session
    }
}

/// What one delivery saw of its seat right before its paste: `None` where it
/// can leave no receipt. A seat that records no whole tool start costs one meta
/// read and nothing else.
pub(super) fn before(request: &Request<'_>, modelled: bool) -> Option<SeatStart> {
    let dir = target_meta_dir(request);
    let seat = eligible(request, &dir, modelled)?;
    let record = recorded(seat.dir, seat.slot).ok()?;
    let (server, session_uuid) = stamped(seat).ok()?;
    (record.session_uuid == session_uuid).then_some(())?;
    Some(SeatStart {
        server,
        session_uuid,
        identity: identity_of(record.pid)?,
        start: record.start,
        tool: record.tool,
    })
}

/// Leave the receipt of an unconfirmed paste in the SEAT's journal, when the
/// whole look now reads what [`before`] read: the same process in the same seat
/// of the same session took the paste. The digest and the pointer are of the
/// bytes this delivery held when it pasted, never of a file read back.
///
/// # Errors
///
/// Only a failure to write `err`: an append that fails is said there and leaves
/// no receipt.
pub(super) fn leave(
    request: &Request<'_>,
    seen: Option<&SeatStart>,
    mode: &notice::Mode,
    (body_file, framed): (&str, &str),
    err: &mut impl Write,
) -> io::Result<()> {
    let Some(seen) = seen else { return Ok(()) };
    let dir = target_meta_dir(request);
    let Some(seat) = eligible(request, &dir, true) else {
        return Ok(());
    };
    if look(seat).as_ref() != Ok(seen) {
        return Ok(());
    }
    let Some(body) = Path::new(body_file)
        .file_name()
        .and_then(|name| name.to_str())
    else {
        return Ok(());
    };
    // This delivery's own mark: it still holds the lock it made it under.
    let Some(mark) = marked(request.dir, request.pane) else {
        return Ok(());
    };
    let pointer = match mode {
        notice::Mode::Direct => None,
        notice::Mode::Notice(pointer) => Some(pointer.clone()),
    };
    let receipt = PasteReceipt {
        pane: request.pane.to_owned(),
        server: seen.server.clone(),
        session_uuid: seen.session_uuid.clone(),
        start: seen.start.clone(),
        identity: seen.identity.clone(),
        body: body.to_owned(),
        sha256: crate::install::sha256_hex(framed.as_bytes()),
        action: request.action.to_owned(),
        pointer_sha256: pointer
            .as_deref()
            .map(|text| crate::install::sha256_hex(text.as_bytes())),
        pointer,
        mark,
    };
    if !receipt.well_formed() {
        return Ok(());
    }
    let line = crate::tracked::paste_receipt_line(
        &crate::tracked::EventFields::new(
            crate::time::Timestamp::now(),
            super::envelope_actor(request),
            crate::tracked::RECEIPT_ACTION,
            request.logged_target,
            request.reference,
            "",
            request.own_session,
            request.pane_slot,
            seat.session,
            "",
            body_file,
        ),
        &receipt,
    );
    if let Err(why) = crate::store::open(&dir).append_event(&line) {
        writeln!(
            err,
            "ae: the paste receipt for {} was not recorded ({why}); resubmit will refuse this paste.",
            request.logged_target
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::events::{Event, PasteReceipt};
    use crate::time::Timestamp;
    use crate::tracked::{self, EventFields};

    const UUID: &str = "0199c0de-3333-4890-abcd-ef0123456789";

    /// One way to spoil a receipt member.
    type Spoil = fn(&mut PasteReceipt);

    fn receipt() -> PasteReceipt {
        PasteReceipt {
            pane: "%7".to_owned(),
            server: "/tmp/tmux-1/ae".to_owned(),
            session_uuid: UUID.to_owned(),
            start: format!("main:{UUID}:4242"),
            identity: "SatDec51200002026".to_owned(),
            body: "msg-1.send.00abcd.txt".to_owned(),
            sha256: "0123456789abcdef".repeat(4),
            action: "send".to_owned(),
            pointer: Some("⟦ae:msg from lead⟧[-] LONG BODY ⟧-⟧".to_owned()),
            pointer_sha256: Some("fedcba9876543210".repeat(4)),
            mark: "42.1791201600000000000".to_owned(),
        }
    }

    fn line(action: &str, receipt: &PasteReceipt) -> String {
        let fields = EventFields::new(
            Timestamp::now(),
            "lead",
            action,
            "tui",
            "",
            "",
            "s",
            "main",
            "s",
            "",
            "/s/messages/msg-1.send.00abcd.txt",
        );
        tracked::paste_receipt_line(&fields, receipt)
    }

    fn read(line: &str) -> Option<PasteReceipt> {
        Event::parse_line(line.trim_end())
            .expect("a journal row")
            .paste
    }

    #[test]
    fn a_receipt_reads_back_whole_from_its_own_row_only() {
        let whole = receipt();
        let row = line(tracked::RECEIPT_ACTION, &whole);
        assert_eq!(read(&row), Some(whole.clone()));
        assert_eq!(read(&line("send", &whole)), None, "another action");
        let direct = PasteReceipt {
            pointer: None,
            pointer_sha256: None,
            ..whole.clone()
        };
        assert_eq!(read(&line(tracked::RECEIPT_ACTION, &direct)), Some(direct));
    }

    #[test]
    fn a_receipt_missing_repeating_or_misspelling_a_member_reads_as_none() {
        let whole = receipt();
        let row = line(tracked::RECEIPT_ACTION, &whole);
        for (name, value) in whole.members() {
            let spelled = format!(",\"{name}\":{}", crate::json::Value::str(value).render());
            assert!(row.contains(&spelled), "{name}: {row}");
            // The pointer and its digest are each required beside the other.
            assert_eq!(read(&row.replace(&spelled, "")), None, "no {name}");
            let twice = row.replace(&spelled, &spelled.repeat(2));
            assert_eq!(read(&twice), None, "{name} twice");
            let number = row.replace(&spelled, &format!(",\"{name}\":7"));
            assert_eq!(read(&number), None, "{name} as a number");
        }
        let spoiled: [Spoil; 15] = [
            |r| r.pane = String::from("7"),
            |r| r.pane = String::from("%"),
            |r| r.server = String::new(),
            |r| r.session_uuid = String::from("x"),
            |r| r.start = String::from("main:4242"),
            |r| r.identity = String::from("has space"),
            |r| r.body = String::from("../msg.txt"),
            |r| r.body = String::from("msg.log"),
            |r| r.sha256 = "0123456789ABCDEF".repeat(4),
            |r| r.sha256 = "0".repeat(63),
            |r| r.action = String::new(),
            |r| r.pointer = Some(String::new()),
            |r| r.pointer = Some("x".repeat(1025)),
            |r| r.pointer_sha256 = Some("0".repeat(63)),
            |r| r.mark = String::from("has space"),
        ];
        for (number, spoil) in spoiled.into_iter().enumerate() {
            let mut bad = receipt();
            spoil(&mut bad);
            assert!(!bad.well_formed(), "case {number}");
            assert_eq!(
                read(&line(tracked::RECEIPT_ACTION, &bad)),
                None,
                "case {number}"
            );
        }
    }

    #[test]
    fn only_the_receipt_and_the_resubmit_rows_are_paste_diagnostics() {
        assert!(tracked::is_paste_diagnostic(tracked::RECEIPT_ACTION));
        assert!(tracked::is_paste_diagnostic(tracked::RESUBMIT_ACTION));
        for other in ["send", "ask", "reply", "delivery-abandoned", ""] {
            assert!(!tracked::is_paste_diagnostic(other), "{other}");
        }
    }

    /// The fields of one `action` row about the seat, as a delivery fills them.
    fn fields(action: &'static str) -> EventFields<'static> {
        EventFields::new(
            Timestamp::now(),
            "lead",
            action,
            "tui",
            "ae-1",
            "",
            "s",
            "main",
            "s",
            "the words",
            "",
        )
    }

    #[test]
    fn a_resubmit_row_names_its_outcome_and_the_body_it_spends() {
        let row = tracked::resubmit_line(&fields("resubmit"), "attempt", "msg.txt");
        let event = Event::parse_line(row.trim_end()).expect("a journal row");
        assert_eq!(event.action, tracked::RESUBMIT_ACTION);
        assert_eq!(event.reference.as_deref(), Some("ae-1"));
        assert!(
            row.contains(",\"outcome\":\"attempt\",\"paste_body\":\"msg.txt\""),
            "{row}"
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn an_unproven_notices_own_record_names_the_stored_body() {
        let dir = std::env::temp_dir().join(format!("ae-receipt-unproven-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("an isolated state directory");
        let body = "/s/messages/a.txt";
        let failed = Err(crate::deliver::Failure::Unconfirmed {
            body_file: body.to_owned(),
            framed: "framed".to_owned(),
            notice: true,
        });
        let mut err = Vec::new();
        let tracked_code =
            tracked::record_tracked_delivery(&dir, &fields("ask"), failed, None, &mut err)
                .expect("the refusal is recorded");
        let named = EventFields {
            body_file: body,
            ..fields("send")
        };
        let code = tracked::record_unproven_notice(&dir, &named, &mut err)
            .expect("the refusal is recorded");
        assert_eq!(
            (tracked_code, code),
            (crate::state::EXIT_FAILED, crate::state::EXIT_FAILED)
        );
        let journal = std::fs::read_to_string(dir.join("events.jsonl")).expect("the ledger");
        let _ = std::fs::remove_dir_all(&dir);
        let rows: Vec<Event> = journal
            .lines()
            .map(|line| Event::parse_line(line).expect("a journal row"))
            .collect();
        let [ask, send] = rows.as_slice() else {
            panic!("one row each: {journal}");
        };
        assert!(tracked::records_paste(ask, body, "ask", true), "{journal}");
        assert!(
            tracked::records_paste(send, body, "send", true),
            "{journal}"
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test builds and locks its isolated lock directory"
    )]
    fn a_paste_mark_that_can_neither_be_replaced_nor_removed_is_an_error() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = std::env::temp_dir().join(format!("ae-receipt-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, locks) = (root.join("s"), root.join(".locks"));
        std::fs::create_dir_all(&dir).expect("a session directory");
        std::fs::create_dir_all(&locks).expect("a lock directory");
        super::mark(&dir, "%7").expect("a first mark");
        let first = super::marked(&dir, "%7").expect("the first mark");
        super::mark(&dir, "%7").expect("a second mark");
        let second = super::marked(&dir, "%7").expect("the second mark");
        assert_ne!(first, second);
        let mode = |bits| {
            std::fs::set_permissions(&locks, std::fs::Permissions::from_mode(bits))
                .expect("a mode");
        };
        mode(0o500);
        let refused = super::mark(&dir, "%7");
        mode(0o700);
        assert!(refused.is_err(), "the old mark stands");
        assert_eq!(super::marked(&dir, "%7"), Some(second));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `ps -o lstart=` ends in the year; a constant would tell no two starts of
    /// a pid apart.
    #[test]
    fn a_start_identity_is_the_ps_start_of_a_live_process_or_nothing() {
        let own = super::identity_of(std::process::id()).expect("this process has a start");
        assert!(own.chars().all(|c| c.is_ascii_alphanumeric()), "{own}");
        let year = own.len().checked_sub(4).and_then(|at| own.get(at..));
        assert!(
            year.is_some_and(
                |year| year.starts_with("20") && year.chars().all(|c| c.is_ascii_digit())
            ),
            "{own}"
        );
        assert_eq!(super::identity_of(u32::MAX), None);
    }

    #[test]
    fn only_a_send_or_a_context_turn_into_a_modelled_seat_may_leave_a_receipt() {
        use std::path::Path;
        use std::time::Duration;

        use crate::deliver::{Composed, Request, Shape};
        let server = crate::inventory::ServerId::Ambient;
        let of = |(shape, action): (Shape, &str),
                  pane_slot: &str,
                  target_session: &str,
                  modelled: bool| {
            let request = Request {
                dir: Path::new("/s"),
                server: &server,
                pane: "%7",
                logged_target: "tui",
                target_session,
                pane_slot,
                own_session: "own",
                action,
                reference: "",
                actor: "lead",
                body: "words",
                shape,
                defer: Duration::ZERO,
                composed: Composed::NONE,
            };
            super::eligible(&request, Path::new("/s"), modelled)
                .map(|seat| (seat.slot.to_owned(), seat.session.to_owned()))
        };
        let seat = |session: &str| Some(("main".to_owned(), session.to_owned()));
        for turn in [
            (Shape::Send, "send"),
            (Shape::Context, crate::watchdog::CHARTER_UPDATE_ACTION),
            (Shape::Context, crate::watchdog::INSTRUCTIONS_UPDATE_ACTION),
            (Shape::Context, crate::watchdog::RULES_UPDATE_ACTION),
        ] {
            assert_eq!(of(turn, "main", "", true), seat("own"), "{turn:?}");
            assert_eq!(of(turn, "main", "other", true), seat("other"), "{turn:?}");
            assert_eq!(of(turn, "main", "", false), None, "no composer model");
            assert_eq!(of(turn, "", "", true), None, "no seat");
        }
        // Other turns of ae's own shape are no context turn of the watchdog.
        for turn in [
            (Shape::Interrupt, "send"),
            (Shape::Launch, "send"),
            (Shape::Context, "send"),
            (Shape::Context, "session-notice"),
            (Shape::Context, "effort-notice"),
        ] {
            assert_eq!(of(turn, "main", "", true), None, "{turn:?}");
        }
    }

    #[test]
    fn a_receipt_start_reads_only_as_a_slot_a_launch_and_a_pid() {
        let read = |start: &str| {
            let mut one = receipt();
            one.start = start.to_owned();
            one.started().map(|(_, _, pid)| pid)
        };
        assert_eq!(read(&format!("main:{UUID}:4242")), Some(4242));
        let not = [
            "main:launch:4242:more",
            ":launch:4242",
            "main::4242",
            "main:launch:",
            "main:launch:+4242",
            "main:launch:99999999999",
        ];
        for start in not {
            assert_eq!(read(start), None, "{start}");
        }
    }

    #[test]
    fn a_deliverys_own_record_is_its_unconfirmed_row_or_the_unproven_notices_refusal() {
        let row = |action: &str, summary: &str| {
            format!(
                r#"{{"ts":"2026-12-05T00:00:00Z","actor":"lead","action":"{action}","target":"tui","summary":"{summary}","body_file":"/s/messages/a.txt"}}"#
            )
        };
        let unproven = "refused: notice not proven on screen, nothing submitted (pointer may remain staged in the pane); the words";
        let records = |line: &str, action: &str, notice: bool| {
            let event = Event::parse_line(line).expect("a journal row");
            tracked::records_paste(&event, "/s/messages/a.txt", action, notice)
        };
        let sent = row("send", "[unconfirmed] x");
        assert!(records(&sent, "send", false));
        assert!(!records(&sent, "ask", false), "another action");
        assert!(!records(&row("send", "x"), "send", false), "confirmed");
        let refused = row("delivery-abandoned", unproven);
        assert!(records(&refused, "send", true));
        assert!(!records(&refused, "send", false), "no notice was pasted");
        assert!(
            !records(
                &row("delivery-abandoned", "refused: composer occupied; x"),
                "send",
                true
            ),
            "a refusal before any paste"
        );
        let other = sent.replace("a.txt", "b.txt");
        assert!(!records(&other, "send", false), "another body");

        let when = Timestamp::parse("2026-12-05T09:00:00Z").expect("a time");
        let written = tracked::submitted_notice_line(&refused, "send", when, false)
            .expect("the notice's record");
        assert_eq!(
            written,
            "{\"ts\":\"2026-12-05T09:00:00Z\",\"actor\":\"lead\",\"action\":\"send\",\"target\":\"tui\",\"summary\":\"the words\",\"body_file\":\"/s/messages/a.txt\"}\n"
        );
        let crossed = tracked::submitted_notice_line(&refused, "ask", when, true)
            .expect("the notice's record");
        assert!(crossed.ends_with(",\"cross_session\":true}\n"), "{crossed}");
        let bare = row("delivery-abandoned", unproven.trim_end_matches("the words"));
        let bare = tracked::submitted_notice_line(&bare, "send", when, false)
            .expect("the notice's record");
        assert!(!bare.contains("summary"), "{bare}");
        let unpasted = row("delivery-abandoned", "refused: composer occupied; x");
        for not in [sent.as_str(), unpasted.as_str(), "{}", "x"] {
            assert_eq!(
                tracked::submitted_notice_line(not, "send", when, false),
                None,
                "{not}"
            );
        }
    }
}
