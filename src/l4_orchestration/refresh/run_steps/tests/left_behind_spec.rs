//! What a failed refresh leaves behind, and what a person reads while ae waits for the seat.
//!
//! The journal, the requests in it and the locks are real. A case writes the rows that the delivery
//! of the checkpoint would write, and says how the wait for the answer ended.

use super::*;
use crate::requests::{self, Status};

/// Who asks for a checkpoint: `ae:seats:` and the id of the session.
const OWN: &str = "ae:seats:11111111-1111-4111-8111-111111111111";
const EARLIER: &str = "ae-20261229T120000Z-0000aaaa";
const THIS: &str = "ae-20261230T120000Z-0000bbbb";

const SILENT: &str =
    "checkpoint-timeout: the seat did not save its state and answer in time; nothing was compacted";
const HELD: &str = "not-dispatched: not dispatched (paste held)";

const RUNS: &str = "'lead' runs its conversation again, but ae does not count its instructions as current. Read ae brief s before you decide on another refresh.";
const BOX: &str = " Its input box may still hold unsent text of ae. Check and clear the box in its pane before you send to it or refresh it again.";
const STOPPED: &str = "ae refresh: 'lead' was stopped and runs its conversation again. It saves its state next (up to 5 minutes).\n";
const SAVED: &str = "ae refresh: 'lead' saved its state. It compacts next (up to 10 minutes).\n";

/// What the delivery found out about its paste, as the row of the request says it.
#[derive(Clone, Copy)]
enum Paste {
    Sent,
    /// The text went into the box, and no Enter followed.
    Held,
    /// Enter was pressed, and the box never read clear.
    Unconfirmed,
}

/// The row of the checkpoint `id` that ae asked of the seat in `slot`.
fn checkpoint(id: &str, slot: &str, paste: Paste) -> String {
    let (marker, words) = match paste {
        Paste::Sent => ("", ""),
        Paste::Held => (r#""unverifiable":"paste-held","#, "[paste-held] ask "),
        Paste::Unconfirmed => ("", "[unconfirmed] "),
    };
    let now = Timestamp::now();
    format!(
        r#"{{"ts":"{now}",{marker}"actor":"{OWN}","action":"ask","target":"lead","ref":"{id}","actor_session":"s","target_slot":"{slot}","target_session":"s","target_session_id":"{ID}","summary":"{words}SEATS CHECKPOINT {id}"}}"#
    ) + "\n"
}

/// The row with which the seat answers the checkpoint `id`.
fn answer(id: &str) -> String {
    let now = Timestamp::now();
    format!(
        r#"{{"ts":"{now}","actor":"lead","action":"reply","target":"{OWN}","ref":"{id}","actor_slot":"main","actor_session":"s","actor_session_id":"{ID}","summary":"saved"}}"#
    ) + "\n"
}

fn paste_held() -> OneSeat {
    OneSeat::NotDispatched("not dispatched (paste held)".to_owned())
}

fn busy() -> OneSeat {
    OneSeat::NotDispatched("skipped (busy)".to_owned())
}

/// A refresh whose delivery writes `rows`, and whose wait ends as `ended`.
fn unanswered(tag: &str, rows: Vec<String>, ended: OneSeat) -> Scripted {
    let mut site = Scripted::new(tag);
    site.unanswered = Some(ended);
    site.asked = Some(Box::new(move |site| {
        for row in &rows {
            site.journal(row);
        }
    }));
    site
}

impl Scripted {
    fn journal(&self, row: &str) {
        store::open(&self.seat.dir)
            .append_event(row)
            .expect("a journal row");
    }

    /// Every request of the session with its status, and the words that withdrew it.
    fn requests(&self) -> Vec<String> {
        requests::states(&store::open(&self.seat.dir).complete_records())
            .into_iter()
            .map(|request| {
                let id = String::from_utf8_lossy(&request.id);
                let words = String::from_utf8_lossy(&request.summary);
                match request.status {
                    Status::Cancelled => format!("{id} cancelled: {words}"),
                    status => format!("{id} {}", status.token()),
                }
            })
            .collect()
    }

    /// The reason in the end row of this run.
    fn reason(&self) -> String {
        let [.., reason] = self.rows().pop().expect("an end row");
        reason
    }

    /// Run into a failure, and return the line that a person reads at its end.
    fn failure_line(&self) -> String {
        let ended = self.run().1;
        assert!(matches!(ended, Err(End::Failed(..))), "SETUP: {ended:?}");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = report(&self.seat, ended, &mut out, &mut err).expect("a report");
        assert_eq!((code, out.is_empty()), (EXIT_FAILED, true));
        String::from_utf8(err).expect("text")
    }
}

/// ae closes the request of this run with the reason of the row `failed`, whatever became of its
/// paste. An earlier request of ae to the same seat belongs to another run.
///
/// RED on `e8612405a`: the request stays pending, so the seat owes an answer that nobody reads.
///
/// Kills: no withdrawal, one without the reason, and a sweep over all requests that ae opened.
#[test]
fn a_failed_refresh_withdraws_the_request_that_it_opened() {
    let (mut seen, mut wanted) = (Vec::new(), Vec::new());
    for (tag, paste, ended, reason) in [
        ("req-silent", Paste::Sent, OneSeat::NoCheckpoint, SILENT),
        (
            "req-unconfirmed",
            Paste::Unconfirmed,
            OneSeat::NoCheckpoint,
            SILENT,
        ),
        ("req-held", Paste::Held, paste_held(), HELD),
    ] {
        let site = unanswered(tag, vec![checkpoint(THIS, "main", paste)], ended);
        site.journal(&checkpoint(EARLIER, "main", Paste::Sent));
        failed(site.run().1);
        assert_eq!(site.reason(), reason, "{tag}: the row `failed`");
        seen.push(site.requests());
        wanted.push(vec![
            format!("{EARLIER} pending"),
            format!("{THIS} cancelled: withdrawn: ae refresh failed ({reason})"),
        ]);
    }
    assert_eq!(seen, wanted);
}

/// Control for the withdrawal: it touches no request that this run did not open, and none that has
/// its answer.
#[test]
fn a_failed_refresh_leaves_every_other_request_as_it_is() {
    // The delivery refused before its paste, so this run opened none.
    let site = unanswered("req-none", Vec::new(), busy());
    site.journal(&checkpoint(EARLIER, "main", Paste::Held));
    assert_eq!(failed(site.run().1).0, Fault::NotDispatched);
    assert_eq!(site.requests(), [format!("{EARLIER} pending")]);

    // While this run waits, a peer asks the seat, and ae asks another seat.
    let peers = checkpoint(EARLIER, "main", Paste::Sent).replace(OWN, "peer");
    let elsewhere = checkpoint(THIS, "spawned.0", Paste::Sent);
    let site = unanswered("req-others", vec![peers, elsewhere], busy());
    assert_eq!(failed(site.run().1).0, Fault::NotDispatched);
    assert_eq!(
        site.requests(),
        [EARLIER, THIS].map(|id| format!("{id} pending"))
    );

    // The seat answered, and the refresh fails after that.
    let mut site = Scripted::new("req-answered");
    site.records = false;
    site.asked = Some(Box::new(|site| {
        site.journal(&checkpoint(THIS, "main", Paste::Sent));
        site.journal(&answer(THIS));
    }));
    assert_eq!(failed(site.run().1).0, Fault::NoCompactionRecord);
    assert_eq!(site.requests(), [format!("{THIS} replied")]);
}

/// A journal that takes no row any more keeps the request open, and the failure line says so.
///
/// RED on `e8612405a`: the line names the lost row `failed` only.
///
/// Kills: a withdrawal that gets lost without a word.
#[test]
fn a_withdrawal_that_the_journal_refuses_is_named_in_the_failure_line() {
    use std::os::unix::fs::PermissionsExt as _;
    let read_only = |path: &Path| {
        let mode = std::fs::Permissions::from_mode(0o400);
        std::fs::set_permissions(path, mode).expect("a file that takes no row");
    };
    let mut site = Scripted::new("req-lost");
    let probe = site.root.join("probe");
    std::fs::write(&probe, "").expect("a probe");
    read_only(&probe);
    if std::fs::write(&probe, "x").is_ok() {
        eprintln!("SKIP: this user writes into every file, so no journal refuses a row");
        return;
    }
    site.unanswered = Some(OneSeat::NoCheckpoint);
    site.asked = Some(Box::new(move |site| {
        site.journal(&checkpoint(THIS, "main", Paste::Sent));
        read_only(&store::open(&site.seat.dir).events_path());
    }));

    let line = site.failure_line();

    let named =
        ["failed", "cancel"].map(|row| line.contains(&format!("its row '{row}' was not written")));
    assert_eq!(named, [true, true], "{line}");
    assert_eq!(site.requests(), [format!("{THIS} pending")], "SETUP");
}

/// ae pasted a request that nobody answered, and it cannot say that the text left the box. A person
/// has to look before the next paste.
///
/// RED on `e8612405a`: the line ends without a word about the box.
///
/// Kills: silence about the text, and advice for one of the two cases only.
#[test]
fn the_failure_line_names_a_box_that_may_still_hold_text_of_ae() {
    let (mut seen, mut wanted) = (Vec::new(), Vec::new());
    for (tag, paste, ended, reason) in [
        ("box-held", Paste::Held, paste_held(), HELD),
        (
            "box-unconfirmed",
            Paste::Unconfirmed,
            OneSeat::NoCheckpoint,
            SILENT,
        ),
    ] {
        let site = unanswered(tag, vec![checkpoint(THIS, "main", paste)], ended);
        seen.push(site.failure_line());
        wanted.push(format!("ae refresh: failed ({reason}). {RUNS}{BOX}\n"));
    }
    assert_eq!(seen, wanted);
}

/// Control for the box: without a sign of text in the box the line is the one of before.
#[test]
fn a_failure_that_leaves_no_text_in_the_box_says_nothing_about_it() {
    let sent = vec![checkpoint(THIS, "main", Paste::Sent)];
    let silent = unanswered("box-silent", sent, OneSeat::NoCheckpoint);
    let refused = unanswered("box-busy", Vec::new(), busy());
    let earlier = unanswered("box-earlier", Vec::new(), busy());
    earlier.journal(&checkpoint(EARLIER, "main", Paste::Held));
    let mut answered = Scripted::new("box-answered");
    answered.records = false;
    answered.asked = Some(Box::new(|site| {
        site.journal(&checkpoint(THIS, "main", Paste::Unconfirmed));
        site.journal(&answer(THIS));
    }));
    for site in [silent, refused, earlier, answered] {
        let line = site.failure_line();
        let reason = site.reason();
        assert_eq!(line, format!("ae refresh: failed ({reason}). {RUNS}\n"));
    }

    // The tool ended with the text in its box, so there is no box.
    let mut gone = Scripted::new("box-gone");
    gone.unanswered = Some(paste_held());
    gone.asked = Some(Box::new(|site| {
        site.journal(&checkpoint(THIS, "main", Paste::Held));
        site.live.replace(None);
    }));
    assert_eq!(
        gone.failure_line(),
        format!(
            "ae refresh: failed ({HELD}). 'lead' was stopped and does not run. Its conversation is kept; {}/relaunch lead starts it again.\n",
            gone.seat.dir.display()
        )
    );
}

/// The terminal of the person who asked for the refresh. It shows a text once that is flushed.
struct Terminal<'a> {
    site: &'a Scripted,
    unflushed: Vec<u8>,
}

impl Write for Terminal<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.unflushed.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let text = std::mem::take(&mut self.unflushed);
        if !text.is_empty() {
            let sessions = self.site.root.join("sessions");
            assert!(
                crate::lifecycle::lock_in(&sessions, "s", Duration::ZERO).is_ok()
                    && meta::lock(&self.site.seat.dir).is_ok(),
                "a terminal can stand still, so ae writes to it under no such lock"
            );
            self.site.act(&String::from_utf8_lossy(&text));
        }
        Ok(())
    }
}

/// Two waits take minutes: the checkpoint and the compaction. A person reads one line before each,
/// and none when nothing was stopped or nothing runs again.
///
/// RED on `e8612405a`: no line at all before the end.
///
/// Kills: a line that stays in a buffer until the end, a line under a lock, one for a compaction that
/// never comes, and one before a refusal.
#[test]
fn each_long_wait_is_told_before_it_begins() {
    let mut refused = Scripted::new("step-refused");
    refused.lost = vec![Phase::Stopping];
    let mut died = Scripted::new("step-died");
    died.restart = Restart::Dies;
    let sent = vec![checkpoint(THIS, "main", Paste::Sent)];
    let cases = [
        (
            Scripted::new("step-whole"),
            vec![
                "stopping",
                "respawn",
                "resumed",
                STOPPED,
                "ask",
                SAVED,
                "compacting",
                "/compact",
                "done",
            ],
        ),
        (
            unanswered("step-silent", sent, OneSeat::NoCheckpoint),
            vec!["stopping", "respawn", "resumed", STOPPED, "ask", "failed"],
        ),
        (refused, Vec::new()),
        (died, vec!["stopping", "respawn", "resume-failed"]),
    ];
    let (mut seen, mut wanted) = (Vec::new(), Vec::new());
    for (site, steps_and_lines) in cases {
        let mut terminal = Terminal {
            site: &site,
            unflushed: Vec::new(),
        };
        let run = site.seat.run("human");
        let _ = steps(&site.root, &site, &run, Timestamp::now(), &mut terminal);
        seen.push(site.did.take());
        wanted.push(steps_and_lines);
    }
    assert_eq!(seen, wanted);
}

/// The terminal went away.
struct Closed;

impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }
}

/// Control for the two lines: a lost line changes no step, no row and not the end.
#[test]
fn a_closed_stderr_changes_no_step_of_a_refresh() {
    let site = Scripted::new("step-closed");
    let run = site.seat.run("human");
    let ended = steps(&site.root, &site, &run, Timestamp::now(), &mut Closed);
    assert_eq!(ended, Ok(String::new()));
    assert_eq!(site.did.take(), WHOLE);
    let phases: Vec<String> = site.rows().into_iter().map(|[phase, ..]| phase).collect();
    assert_eq!(phases, ["stopping", "resumed", "compacting", "done"]);
}
