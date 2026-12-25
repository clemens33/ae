//! The orchestrator's restart on an owner order, a lead's reason or a
//! watchdog's observation. Peers and watchdogs share the same journal claim.
//! Every path stops only the exact start observed and uses the same
//! unattended resume of the stopped role.

use std::fmt::{self, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::idle;
use crate::conversation::{Record, Start};
use crate::events::{Cursor, Event, EventLog};
use crate::inventory::ServerId;
use crate::lifecycle::{self, bound};
use crate::meta::{self, ServerSelector};
use crate::store::{self, SourceRead};
use crate::telegram::bridge::Census;
use crate::telegram::inbound::{Recover, Restart, Restarted};
use crate::time::Timestamp;
use crate::tmux::{SessionStamp, StopProbe};
use crate::tool::ToolKind;
use crate::{autotrust, harness_state, procs, reseat, tracked, transport, watchdog};

/// The opening row of one order, in the seat's own journal.
pub(super) const ORDERED_ACTION: &str = "orchestrator-restart";

/// What the order came to, in the same journal.
pub(super) const RESULT_ACTION: &str = "orchestrator-restart-result";

/// A new start and a peer's claim are each protected for three minutes.
const PROTECTION: i64 = 180;

/// What an order allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    /// Stop a running seat and start it; start a stopped one.
    Restart,
    /// Start a stopped seat; a running one is refused.
    Start,
}

/// How a stopped orchestrator is started. The shell holds the launch inputs.
pub(crate) trait Launcher: Send + Sync {
    /// What a start needs and can be read before anything is stopped.
    fn ready(&self) -> Result<(), String>;

    /// Start the stopped session `name`, proven to be `uuid` under its
    /// lifecycle lock, with the order's reference.
    fn start(
        &self,
        name: &str,
        uuid: &str,
        input: &str,
        retire: Option<(String, String)>,
    ) -> Result<(), String>;
}

/// The whole owner words that order a restart, and the one act each names.
const ORDERS: [(&str, Act); 6] = [
    ("restart orchestrator", Act::Restart),
    ("restart the orchestrator", Act::Restart),
    ("orchestrator neu starten", Act::Restart),
    ("start orchestrator", Act::Start),
    ("start the orchestrator", Act::Start),
    ("starte orchestrator", Act::Start),
];

/// The act the owner words `words` order: the whole of them is one order, in
/// any letter case, with at most one closing `.` or `!`. Words that only
/// mention a restart order nothing.
fn ordered(words: &str) -> Option<Act> {
    let words = words.trim();
    let words = words.strip_suffix(['.', '!']).unwrap_or(words);
    ORDERS
        .iter()
        .find(|(order, _)| words.eq_ignore_ascii_case(order))
        .map(|(_, act)| *act)
}

/// The act the proven owner words `words` of input `id` order a seat to carry
/// out.
///
/// # Errors
///
/// Why they order nothing.
pub(crate) fn seat_act(id: &str, words: &str) -> Result<Act, String> {
    ordered(words).ok_or_else(|| {
        let orders = ORDERS.map(|(order, _)| format!("'{order}'")).join(", ");
        format!("owner input {id} orders no restart: its whole words must be one of {orders}")
    })
}

#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Owner {
        input: &'a str,
        request: &'a str,
    },
    Peer {
        caller: &'a str,
        reason: &'a str,
        interrupt: bool,
        allow_new: bool,
    },
    Watchdog(&'a idle::Leg<'a>),
}

/// One order and who gave it.
pub(crate) struct Order<'a> {
    pub(crate) act: Act,
    pub(crate) source: Source<'a>,
    /// Who asked, as one observation placed the caller.
    pub(crate) asker: &'a bound::Seen,
    /// The asking seat's session uuid; an order never restarts its asker's
    /// own session.
    pub(crate) own: Option<&'a str>,
}

/// Carry out `order` on the one session the role census proves. `spend` records
/// the order as used, after every proof and before the first effect.
pub(crate) fn run(
    root: &Path,
    census: Census,
    launcher: &dyn Launcher,
    order: &Order<'_>,
    spend: impl FnOnce() -> Result<(), String>,
) -> Restarted {
    let proved = Target::prove(root, census, order)
        .and_then(|target| launcher.ready().and_then(|()| spend()).map(|()| target));
    match proved {
        Ok(target) => target.carry_out(root, launcher, order),
        Err(why) => refused(&why),
    }
}

/// The reply to an order nothing was done for.
pub(crate) fn refused(why: &str) -> Restarted {
    Restarted {
        done: false,
        text: format!("ae: restart REFUSED — {why}. Nothing was changed."),
    }
}

/// The orchestrator's session, as proved before anything acts.
pub(super) struct Target {
    pub(super) name: String,
    pub(super) uuid: String,
    pub(super) dir: PathBuf,
    pub(super) live: Option<SessionStamp>,
}

/// A lost strict id permits a later retry. An uncertain resume never does.
enum ResumeFailure {
    Lost(String),
    Unproven,
}

/// One result row. A refusal before a peer's stop needs no owner alert.
struct ResultRow {
    reply: Restarted,
    outcome: String,
    /// The proven resume, or the strict id a refused start could not resume.
    conversation: String,
    tell: bool,
}

impl ResultRow {
    fn failed(text: String, tell: bool) -> Self {
        Self {
            reply: Restarted { done: false, text },
            outcome: String::new(),
            conversation: String::new(),
            tell,
        }
    }
}

/// The launch id survives a resume. The live tmux stamp does not.
fn claim_prefix(stamp: &SessionStamp) -> String {
    format!(
        "peer:{}:{}:{}:{}:{}:",
        stamp.uuid, stamp.server.pid, stamp.server.start, stamp.session.id, stamp.session.created
    )
}

/// Only a gap that could hide a fresh order makes the journal unusable.
/// A later row or the file's last write bounds its age from below.
fn current_claim(
    dir: &Path,
    source: SourceRead,
    prefix: &str,
    now: Timestamp,
    mine: Option<&str>,
) -> Result<(Option<Event>, Option<String>), String> {
    let bytes = match source {
        SourceRead::Absent => return Ok((None, None)),
        SourceRead::Ready(bytes) => bytes,
        SourceRead::Invalid(why) | SourceRead::Unreadable(why) => {
            return Err(format!(
                "ae cannot read the journal ({why}). Repair the journal and retry"
            ));
        }
    };
    let mut claim: Option<Event> = None;
    let failed = format!("no-tool:{prefix}");
    let mut unstarted = None;
    let mut gap = false;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        if line.trim_ascii().is_empty() {
            continue;
        }
        let Some(row) = line
            .strip_suffix(b"\n")
            .and_then(|line| std::str::from_utf8(line).ok())
            .and_then(|line| Event::parse_line(line).ok())
        else {
            gap = true;
            continue;
        };
        let age = row.ts.seconds_until(now);
        if age > PROTECTION {
            gap = false;
        }
        if row.action == RESULT_ACTION && row.outcome.as_deref() == Some(failed.as_str()) {
            unstarted.clone_from(&row.reference);
        }
        if row.action == ORDERED_ACTION
            && row
                .reference
                .as_deref()
                .is_some_and(|id| id.starts_with(prefix))
        {
            // We checked all earlier gaps under the journal lock before
            // appending this order. That append changed the file's mtime.
            if row.reference.as_deref() == mine {
                gap = false;
            }
            claim = (0..PROTECTION).contains(&age).then_some(row);
        } else if row.action == RESULT_ACTION
            && claim
                .as_ref()
                .is_some_and(|order| order.reference == row.reference)
        {
            // A refused stop releases its own order, never a later peer's.
            claim = None;
        }
    }
    if gap
        && store::node_meta(&store::open(dir).events_path())
            .is_ok_and(|meta| !(0..=PROTECTION).contains(&now.epoch().saturating_sub(meta.mtime())))
    {
        gap = false;
    }
    if gap {
        return Err("a damaged or incomplete journal row could hide a restart order. Retry after three minutes or repair the journal".to_owned());
    }
    Ok((claim, unstarted))
}

/// Admission requires no fresh claim. A stop requires our own fresh claim.
fn check_claim(
    target: &Target,
    stamp: &SessionStamp,
    source: SourceRead,
    mine: Option<&str>,
) -> Result<(), String> {
    let now = Timestamp::now();
    let (current, unstarted) = current_claim(&target.dir, source, &claim_prefix(stamp), now, mine)?;
    let claim = current.as_ref();
    if claim.and_then(|row| row.reference.as_deref()) != mine {
        if let Some(row) = claim {
            let who = row
                .summary
                .as_deref()
                .and_then(|text| text.split_whitespace().next())
                .unwrap_or(&row.actor);
            return Err(format!(
                "{} ordered this restart at {}",
                crate::fleetfeed::clean(who, crate::fleetfeed::TEXT_CAP),
                row.ts
            ));
        }
        return Err("this order no longer owns the restart".to_owned());
    }
    let created = stamp
        .session
        .created
        .parse::<i64>()
        .map_err(|_| "ae cannot prove the age of this start".to_owned())?;
    let age = now.epoch().saturating_sub(created);
    // A tool can appear after the proof timed out. Repeat the check for
    // that exact order, including under both locks just before the stop.
    if (0..PROTECTION).contains(&age)
        && unstarted
            .as_deref()
            .is_none_or(|reference| target.tool_start(reference).is_some())
    {
        let left = PROTECTION.saturating_sub(age);
        return Err(format!(
            "the orchestrator just started, retry in {left} seconds"
        ));
    }
    Ok(())
}

/// A frozen counter excuses a busy frame only for the same live tool start
/// and the same two strict captures that a manual reseat requires.
fn frozen(
    server: &ServerId,
    pane: &str,
    bytes: &[u8],
    bin: &str,
    before: (u32, Option<&[procs::Proc]>),
    frame: &str,
) -> bool {
    let tool = ToolKind::from_binary_name(bin);
    if !harness_state::counted_busy(frame, tool) {
        return false;
    }
    let tracked::LaunchRow::Token(launch) = tracked::launch_row(bytes, "main") else {
        return false;
    };
    let start = |pid, table: Option<&[procs::Proc]>| {
        autotrust::start_of(table?, pid, ("main", launch), bin)
    };
    let Some(first) = start(before.0, before.1) else {
        return false;
    };
    let Some(witness) = transport::observe_pane_frozen(server, pane) else {
        return false;
    };
    std::thread::sleep(crate::deliver::FRAME_GAP);
    let Some((second, true)) = transport::capture_pane_checked(server, pane) else {
        return false;
    };
    let after = transport::observe_pane_probe(server, pane)
        .and_then(|probe| probe.pid)
        .and_then(|pid| start(pid, procs::snapshot().as_deref()));
    let seat = reseat::FrozenSeat {
        pane,
        start: after.as_deref(),
        now: Timestamp::now().epoch(),
    };
    let reads = [Some((frame, true)), Some((second.as_str(), true))];
    seat.start == Some(first.as_str()) && reseat::frozen_stop(&witness, seat, reads, tool).is_ok()
}

/// A notice in the transcript can outlive the limit. Require the current
/// Codex row or the tool's own proof that the limit still stands.
pub(crate) fn standing_limit(capture: &str, agent_bin: &str) -> bool {
    let tool = ToolKind::from_binary_name(agent_bin);
    if tool == ToolKind::Codex {
        // The live terminal status sits between the latest turn and the box.
        // Omit just that row when asking which turn is current.
        let without_status = harness_state::background_work(capture, tool).and_then(|cell| {
            let prompt = harness_state::codex_prompt_line(capture)?;
            let mut rows: Vec<_> = capture.lines().collect();
            let at = rows
                .get(..prompt)?
                .iter()
                .rposition(|row| row.trim_start().starts_with(&cell))?;
            rows.remove(at);
            Some(rows.join("\n"))
        });
        let frame = without_status.as_deref().unwrap_or(capture);
        let Some(current) = harness_state::read_frame(frame, tool).and_then(|frame| frame.current)
        else {
            return false;
        };
        return watchdog::limit_rows(capture, agent_bin).is_some_and(|rows| {
            rows.iter()
                .any(|row| row.trim().replace('\u{a0}', " ") == current)
        });
    }
    watchdog::limit_menu_idle(capture, agent_bin)
        || watchdog::limit_footer_idle(capture, agent_bin)
        || watchdog::limit_standing(capture, agent_bin) == watchdog::LimitStanding::Stands
}

/// The first input row and the closing rule of Claude's drawn box. A wrapped
/// draft can quote a rule and a mode row. Only the rows below the last rule
/// belong to the footer.
pub(super) fn claude_box(rows: &[&str]) -> Option<(usize, usize)> {
    let lower = rows.iter().rposition(|row| {
        harness_state::claude_border(row.trim())
            || harness_state::claude_scroll_border(row.trim(), '↓')
    })?;
    let upper = rows[..lower].iter().rposition(|row| {
        harness_state::claude_border(row.trim_end())
            || harness_state::claude_scroll_border(row.trim_end(), '↑')
    })?;
    (rows[upper + 1].starts_with('❯')
        || harness_state::claude_scroll_border(rows[upper].trim_end(), '↑'))
    .then_some((upper + 1, lower))
}

/// A queued message or draft can hide the empty prompt that the ordinary
/// frame reader needs. Only the tool's own rows outside the box count.
pub(crate) fn running_turn(capture: &str, agent_bin: &str) -> bool {
    let tool = ToolKind::from_binary_name(agent_bin);
    if harness_state::classify(capture, tool).is_busy() {
        return true;
    }
    match tool {
        ToolKind::Claude => {
            let rows = harness_state::claude_rows(capture);
            let Some((_, lower)) = claude_box(&rows) else {
                return false;
            };
            rows[lower + 1..].iter().any(|row| {
                row.trim_start().starts_with(['⏵', '⏸']) && row.contains("esc to interrupt")
            })
        }
        ToolKind::Codex => {
            let Some(prompt) = harness_state::codex_prompt_line(capture) else {
                return false;
            };
            let rows: Vec<_> = capture.lines().map(str::to_owned).collect();
            let Some(input) = rows.get(prompt) else {
                return false;
            };
            let lower = harness_state::ruled_end(&rows, prompt);
            // A matched pair of rules puts the upper one just before the prompt.
            let top = prompt - usize::from(lower.is_some());
            // Read past queued previews and status details as for an empty
            // box. A clipped Working row directly over the box also counts.
            let over = &rows[..top];
            let working = harness_state::codex_ruled_turn(over, None)
                .is_some_and(|frame| frame.state.is_busy())
                || over
                    .iter()
                    .rfind(|row| !row.trim().is_empty())
                    .is_some_and(|row| row.starts_with("• Working ("));
            if !working {
                return false;
            }
            if harness_state::has_human_draft(capture, tool) {
                return true;
            }
            // The model footer can be clipped at the lower rule or replaced
            // by a queue hint on older Codex. A dialog choice alone is no box.
            input.trim() != "›"
                && match lower {
                    Some(end) => rows[end + 1..].iter().all(|row| row.trim().is_empty()),
                    None => rows[prompt + 1..]
                        .iter()
                        .rfind(|row| !row.trim().is_empty())
                        .is_some_and(|row| row.trim_start().starts_with("tab to queue message")),
                }
        }
        _ => false,
    }
}

/// Read under the stop locks. A declaration or the last screen of a dead
/// tool cannot prove work. A usage limit still allows recovery with a shell.
fn main_work(dir: &Path) -> Option<&'static str> {
    let bytes = meta::read_bytes(dir).ok()?;
    let ServerSelector::Positive(selector) = lifecycle::server_of(&bytes) else {
        return None;
    };
    let server = ServerId::Selected(selector);
    let pane = lifecycle::meta_value(&bytes, "main_pane");
    let bin = lifecycle::meta_value(&bytes, "agent_bin.main");
    if pane.is_empty() || transport::observe_pane_dead(&server, &pane)? {
        return None;
    }
    let probe = transport::observe_pane_probe(&server, &pane)?;
    let pid = probe.pid?;
    let table = procs::snapshot();
    let before = (pid, table.as_deref());
    let walk = procs::descendancy(table.as_deref(), pid, &bin);
    if !crate::seat_relaunch::identity_proven(&probe.command, &bin, walk) {
        return None;
    }
    let (frame, true) = transport::capture_pane_checked(&server, &pane)? else {
        return None;
    };
    if standing_limit(&frame, &bin) {
        return None;
    }
    if running_turn(&frame, &bin) && !frozen(&server, &pane, &bytes, &bin, before, &frame) {
        return Some("a turn is running");
    }
    harness_state::background_work(&frame, ToolKind::from_binary_name(&bin))
        .is_some()
        .then_some("background work is running")
}

/// A peer accepts losing the live conversation. The launcher can still
/// resume the recorded one. A stopped seat enforces only a strict resume.
fn conversation_loss(
    plan: &crate::run::RestartPlan,
    live: bool,
    other: Option<&str>,
) -> Option<String> {
    let id = &plan.conversation;
    if live {
        if id.is_empty() || id == crate::launch::PENDING {
            return Some("the conversation id is missing or pending".to_owned());
        }
        if let Some(other) = other {
            return Some(format!(
                "the live conversation {other} differs from the recorded {id}"
            ));
        }
    }
    if (live || plan.strict.is_some())
        && let Some(gap) = &plan.gap
    {
        return Some(format!("ae cannot resume conversation {id} because {gap}"));
    }
    None
}

impl Target {
    /// The session the census proves, its identity as its record names it, and
    /// whether it runs. Every doubt is a refusal.
    pub(super) fn locate(root: &Path, name: String, own: Option<&str>) -> Result<Self, String> {
        let dir = lifecycle::sessions_dir(root).join(&name);
        let bytes = meta::read_bytes(&dir)
            .map_err(|_| format!("ae cannot read the metadata of '{name}'"))?;
        let uuid = meta::sole_value(&bytes, "session_id")
            .map(|value| crate::archive::canonical_uuid(&String::from_utf8_lossy(value)))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("'{name}' records no single session uuid"))?;
        if own == Some(uuid.as_str()) {
            return Err("the orchestrator seat never restarts its own session".to_owned());
        }
        let ServerSelector::Positive(selector) = lifecycle::server_of(&bytes) else {
            return Err(format!(
                "'{name}' has no positive server record, so ae cannot tell which tmux server owns it"
            ));
        };
        let server = ServerId::Selected(selector);
        // The resume's own absence proof, which also reads a seat a host reboot
        // stopped; anything short of it must prove the live session whole.
        let live = match crate::session_launch::resume_absence(&server, &name, &dir).0 {
            StopProbe::Absent => None,
            StopProbe::Present | StopProbe::Unknown => {
                match bound::prove(&dir, &name, &uuid, "restart") {
                    bound::Proof::Proven { stamp, .. } => Some(stamp),
                    bound::Proof::Absent { .. } => None,
                    bound::Proof::Refused(why) => return Err(why),
                }
            }
        };
        Ok(Self {
            name,
            uuid,
            dir,
            live,
        })
    }

    fn prove(root: &Path, census: Census, order: &Order<'_>) -> Result<Self, String> {
        let name = census(root)
            .map_err(|why| format!("the orchestrator seat cannot be proven ({why})"))?
            .ok_or_else(|| "no session records the orchestrator role".to_owned())?;
        let target = Self::locate(root, name, order.own)?;
        if target.live.is_some() && order.act == Act::Start {
            return Err(
                "the orchestrator is running, and these words only start a stopped one".to_owned(),
            );
        }
        if let (Some(stamp), Source::Peer { .. } | Source::Watchdog(_)) =
            (&target.live, order.source)
        {
            // A second lead must see the order even while the first holds
            // the journal through the kill. The locked decision follows.
            check_claim(
                &target,
                stamp,
                store::open(&target.dir).events_source().complete(),
                None,
            )?;
        }
        Ok(target)
    }

    /// Record the order under the same journal lock that decides the claim.
    fn book(&self, order: &Order<'_>) -> Result<String, String> {
        let how = if self.live.is_some() {
            "stop then start"
        } else {
            "start"
        };
        let claimed = |caller: &str, reason: &str| {
            let stopped = if matches!(order.source, Source::Watchdog(_)) {
                "watchdog:stopped:"
            } else {
                "peer:stopped:"
            };
            let prefix = self
                .live
                .as_ref()
                .map_or_else(|| stopped.to_owned(), claim_prefix);
            (
                prefix + &crate::launch::generate_uuid(),
                format!("{caller} ordered {how} because {reason}"),
            )
        };
        let (reference, summary) = match order.source {
            Source::Owner { input, request } => (
                input.to_owned(),
                format!("request {request}: {how} ordered by the owner"),
            ),
            Source::Peer { caller, reason, .. } => claimed(caller, reason),
            Source::Watchdog(leg) => claimed(leg.watcher, &leg.reason),
        };
        store::open(&self.dir)
            .append_event_decided(|source| {
                let separate = source.unterminated();
                let mut outcome = "";
                if let Source::Watchdog(leg) = order.source {
                    leg.verify(self, &source, None)?;
                    if leg.fresh() {
                        outcome = idle::NEW_CONVERSATION;
                    }
                }
                if let (Some(stamp), Source::Peer { .. } | Source::Watchdog(_)) =
                    (&self.live, order.source)
                {
                    check_claim(self, stamp, source, None)?;
                }
                let mut row = order.asker.row(
                    (&self.name, &self.uuid),
                    ORDERED_ACTION,
                    &reference,
                    &summary,
                    outcome,
                    match order.source {
                        Source::Watchdog(leg) => leg.cause(),
                        _ => "",
                    },
                );
                if separate {
                    row.insert(0, '\n');
                }
                Ok::<_, String>(row)
            })
            .map_err(|why| format!("the order could not be journaled ({why})"))??;
        Ok(reference)
    }

    /// Journal the result and the one notice together. Only proven restarts
    /// of live seats count. A journal trim can lower this informational count.
    fn carry_out(&self, root: &Path, launcher: &dyn Launcher, order: &Order<'_>) -> Restarted {
        let reference = match self.book(order) {
            Ok(id) => id,
            Err(why) => return refused(&why),
        };
        let ResultRow {
            mut reply,
            outcome,
            conversation,
            tell,
        } = self.act(root, launcher, order, &reference);
        let store = store::open(&self.dir);
        let summary = match order.source {
            Source::Owner { request, .. } => format!("request {request}: {}", reply.text),
            Source::Peer { .. } => reply.text.clone(),
            Source::Watchdog(leg) => format!("{}. {}", leg.reason, reply.text),
        };
        let mut result = order.asker.row(
            (&self.name, &self.uuid),
            RESULT_ACTION,
            &reference,
            &summary,
            &outcome,
            &conversation,
        );
        let quiet = matches!(order.source, Source::Watchdog(leg) if leg.quiet && !leg.fresh());
        if tell && !quiet {
            let now = Timestamp::now();
            let mut text = match order.source {
                Source::Owner { .. } | Source::Watchdog(_) => summary,
                Source::Peer { caller, reason, .. } => {
                    format!("{caller} ordered a restart because {reason}. {summary}")
                }
            };
            if matches!(order.source, Source::Peer { .. }) {
                let count = self
                    .rows()
                    .iter()
                    .filter(|row| {
                        row.action == RESULT_ACTION
                            && row.actor != idle::ACTOR
                            && row.outcome.as_deref() == Some("restarted")
                            && (0..3600).contains(&row.ts.seconds_until(now))
                    })
                    .count()
                    + usize::from(outcome == "restarted");
                if count >= 2 {
                    let _ = write!(text, " {count} peer restarts in the last 60 minutes.");
                }
            }
            result.push_str(&crate::tracked::chat_line_for(
                now,
                "ae:restart",
                "",
                &reference,
                &text,
            ));
        }
        if let Err(why) = store.append_event(&result) {
            let _ = write!(
                reply.text,
                "\nWarning: ae could not record the result ({why})."
            );
        }
        reply
    }

    fn rows(&self) -> Vec<Event> {
        EventLog::parse_bytes(
            &store::open(&self.dir).complete_records(),
            Cursor::default(),
        )
        .events
    }

    /// The pane command journals its choice before exec and keeps its pid
    /// through exec. Require that pid under the recorded main pane, past ae
    /// itself. This works for scripts as well as native tools, at any dialog.
    fn tool_start(&self, reference: &str) -> Option<Record> {
        let rows = self.rows();
        let ordered = rows.iter().rposition(|row| {
            row.action == ORDERED_ACTION && row.reference.as_deref() == Some(reference)
        })?;
        let choice = rows[ordered + 1..]
            .iter()
            .rev()
            .filter(|row| row.target_slot.value() == Some("main"))
            .find_map(crate::conversation::decode)?
            .ok()?;
        let bytes = meta::read_bytes(&self.dir).ok()?;
        let launch = lifecycle::meta_value(&bytes, "launch_id.main");
        let pane = lifecycle::meta_value(&bytes, "main_pane");
        let ServerSelector::Positive(selector) = lifecycle::server_of(&bytes) else {
            return None;
        };
        let root = transport::observe_pane_probe(&ServerId::Selected(selector), &pane)?.pid?;
        let pid = choice
            .start_key
            .strip_prefix(&format!("main:{launch}:"))?
            .parse::<u32>()
            .ok()?;
        let running = procs::stat_snapshot()?;
        let (process, state) = running.iter().find(|(row, _)| row.pid == pid)?;
        let name = Path::new(&process.comm).file_name()?.to_str()?;
        if state.is_empty()
            || state.starts_with(['Z', 'X'])
            || matches!(name, "ae" | "ae-dev" | crate::shape::CORE)
            || (pid != root
                && procs::lineage(&procs::plain_table(Some(&running))?, root, pid)
                    != procs::Lineage::Under)
        {
            return None;
        }
        Some(choice)
    }

    /// Check the launch itself before advising either flag. A peer needs
    /// one repeatable command even when one loss was already accepted.
    fn prepare(
        &self,
        source: Source<'_>,
        live: bool,
        other: Option<&str>,
        no_resume: &mut Option<String>,
    ) -> Result<crate::run::RestartPlan, String> {
        let mut plan = crate::run::prepare_restart(&self.dir)?;
        if let Source::Watchdog(leg) = source {
            if leg.fresh() {
                leg.authorize_new(&plan, other)?;
                return Ok(plan);
            }
            // The watchdog proves the fault under the stop locks. It first
            // tries to keep a known conversation, without any peer flags.
            let recorded =
                !plan.conversation.is_empty() && plan.conversation != crate::launch::PENDING;
            // Without a strict line, the launcher can use its normal choice
            // for a proven miss or a tool that takes the recorded id as is.
            if plan.strict.is_none() && other.is_none() && (plan.lost || plan.unprobed) {
                return Ok(plan);
            }
            if (recorded || plan.strict.is_some())
                && let Some(loss) = conversation_loss(&plan, live, other)
            {
                if (!live || plan.lost) && plan.strict.is_some() && other.is_none() {
                    *no_resume = Some(plan.conversation);
                }
                return Err(loss);
            }
        } else if let Source::Peer {
            reason,
            interrupt,
            allow_new,
            ..
        } = source
        {
            let work = if live { main_work(&self.dir) } else { None };
            let loss = conversation_loss(&plan, live, other);
            if (work.is_some() && !interrupt) || (loss.is_some() && !allow_new) {
                let mut command = format!(
                    "ae orchestrator --restart --reason {}",
                    crate::words::shell_quote(reason)
                );
                if work.is_some() {
                    command.push_str(" --interrupt");
                }
                if loss.is_some() {
                    command.push_str(" --new-conversation");
                }
                let risks = [work, loss.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" and ");
                return Err(format!("{risks}. To accept the loss, run `{command}`"));
            }
            if allow_new {
                return Ok(plan);
            }
        } else if plan.strict.is_some()
            && let Some(gap) = &plan.gap
        {
            let id = &plan.conversation;
            let untouched = if live {
                " The running turn was not touched."
            } else {
                ""
            };
            return Err(format!(
                "ae cannot resume conversation {id} because {gap}.{untouched} Any lead can run ae orchestrator --restart --reason <why> --new-conversation"
            ));
        }
        plan.strict = None;
        Ok(plan)
    }

    /// The lifecycle lock covers settlement, the proof of the settled id,
    /// the final claim check and the kill. The owner may find the seat gone.
    fn stop(
        &self,
        root: &Path,
        order: &Order<'_>,
        reference: &str,
        refusal: &mut Option<ResumeFailure>,
    ) -> Result<(crate::run::RestartPlan, Option<String>), bound::Unstopped> {
        let owner = matches!(order.source, Source::Owner { .. });
        let mut prepared = None;
        if let Some(stamp) = &self.live {
            let reason = match order.source {
                Source::Peer { reason, .. } => reason,
                Source::Owner { .. } => "the owner ordered a restart",
                Source::Watchdog(leg) => leg.reason.as_str(),
            };
            bound::owner_stop(
                root,
                &self.name,
                stamp,
                order.asker,
                (reference, reason),
                owner,
                |hold, other| {
                    let mut gap = None;
                    let plan = self.prepare(order.source, true, other.as_deref(), &mut gap);
                    if !owner {
                        // A late tool can restore the three-minute protection.
                        // Check it last and report it before any loss flags.
                        check_claim(self, stamp, hold.read(), Some(reference))?;
                    }
                    if let Source::Watchdog(leg) = order.source {
                        leg.verify(self, &hold.read(), Some(reference))?;
                        if plan.is_err() {
                            *refusal =
                                Some(gap.map_or(ResumeFailure::Unproven, ResumeFailure::Lost));
                        }
                    }
                    prepared = Some((plan?, other));
                    Ok(())
                },
            )?;
        }
        if let Some(ready) = prepared {
            return Ok(ready);
        }
        let mut gap = None;
        let ready = self.prepare(order.source, false, None, &mut gap);
        *refusal = gap.map(ResumeFailure::Lost);
        ready
            .map(|plan| (plan, None))
            .map_err(bound::Unstopped::Refused)
    }

    fn act(
        &self,
        root: &Path,
        launcher: &dyn Launcher,
        order: &Order<'_>,
        reference: &str,
    ) -> ResultRow {
        let owner = matches!(order.source, Source::Owner { .. });
        let mut no_resume = None;
        let (plan, other) = match self.stop(root, order, reference, &mut no_resume) {
            Ok(ready) => ready,
            Err(bound::Unstopped::Refused(why)) => {
                let mut row = ResultRow::failed(format!("ae: restart REFUSED — {why}."), owner);
                match no_resume {
                    Some(ResumeFailure::Lost(id)) => {
                        idle::NO_RESUME.clone_into(&mut row.outcome);
                        row.conversation = id;
                        // The next successful crash repair names the old id.
                        row.tell = self.live.is_some();
                    }
                    Some(ResumeFailure::Unproven) => {
                        "resume-unproven".clone_into(&mut row.outcome);
                        row.tell = self.first_notice(&row.outcome);
                    }
                    None => {}
                }
                return row;
            }
            Err(bound::Unstopped::Unproven(why)) => {
                let mut row = ResultRow::failed(
                    format!(
                        "ae: restart FAILED — the stop ran and ae cannot prove the orchestrator stopped, so nothing was started: {why}"
                    ),
                    true,
                );
                if matches!(order.source, Source::Watchdog(_))
                    && let Some(stamp) = &self.live
                {
                    let prefix = claim_prefix(stamp);
                    let now = Timestamp::now();
                    row.tell = !self.rows().iter().any(|previous| {
                        previous.action == RESULT_ACTION
                            && previous.actor == idle::ACTOR
                            && previous.outcome.as_deref() == Some("stop-unproven")
                            && previous
                                .reference
                                .as_deref()
                                .is_some_and(|id| id.starts_with(&prefix))
                            && (0..3 * 3600).contains(&previous.ts.seconds_until(now))
                    });
                    if row.tell {
                        "stop-unproven".clone_into(&mut row.outcome);
                    }
                }
                return row;
            }
        };
        let attempt = launcher.start(&self.name, &self.uuid, reference, plan.strict);
        let mut result = self.finish(order.source, reference, attempt, &plan.conversation);
        if self.live.is_some() {
            if let Source::Watchdog(leg) = order.source {
                if !result.reply.done && crate::launch::id_probeable(&plan.conversation) {
                    let _ = write!(
                        result.reply.text,
                        " Previous conversation: {}.",
                        plan.conversation
                    );
                }
                result.reply.text.push_str(leg.loss());
            } else if !owner {
                result
                    .reply
                    .text
                    .push_str(" Any running turn, background work and unsent draft are lost.");
            } else if result.reply.done {
                result
                    .reply
                    .text
                    .push_str(" Any unsent draft in its composer is lost.");
            }
        }
        if let Some(live) = other {
            let _ = write!(
                result.reply.text,
                " The live conversation {live} could not be kept."
            );
            result.tell = true;
        }
        result
    }

    fn success(&self, source: Source<'_>, old: &str, choice: &Record) -> ResultRow {
        let (request, peer) = match source {
            Source::Owner { request, .. } => (request, false),
            Source::Peer { caller, .. } => (caller, true),
            Source::Watchdog(leg) => (leg.watcher, true),
        };
        let verb = if self.live.is_some() {
            "restarted"
        } else {
            "started"
        };
        let mut text = format!(
            "Orchestrator {verb} ({request}). Session '{}' runs again.",
            self.name
        );
        let mut tell = peer;
        if old.is_empty() || old == crate::launch::PENDING {
            text.push_str(" A new conversation started.");
        } else if matches!(choice.start, Start::New | Start::Lost(_)) {
            let _ = write!(text, " A new conversation started instead of {old}.");
            if matches!(source, Source::Watchdog(_)) {
                text.push_str(" ae did not delete the old conversation. You can resume it later if it is available.");
            }
            tell = true;
        } else if choice.start == Start::Unproven || choice.id != old {
            let _ = write!(text, " ae cannot confirm that conversation {old} resumed.");
        } else if matches!(source, Source::Watchdog(_)) {
            let _ = write!(text, " ae resumed conversation {old}.");
        }
        let outcome = if self.live.is_some() && peer {
            "restarted"
        } else {
            ""
        };
        ResultRow {
            reply: Restarted { done: true, text },
            outcome: outcome.to_owned(),
            conversation: if matches!(choice.start, Start::Resumed | Start::Unproven) {
                choice.id.clone()
            } else {
                String::new()
            },
            tell,
        }
    }

    /// The claim remains exclusive until the result and notice are written.
    fn first_notice(&self, outcome: &str) -> bool {
        let Some(stamp) = &self.live else {
            return false;
        };
        let prefix = claim_prefix(stamp);
        !self.rows().iter().any(|row| {
            row.action == RESULT_ACTION
                && row.actor == idle::ACTOR
                && row.outcome.as_deref() == Some(outcome)
                && row
                    .reference
                    .as_deref()
                    .is_some_and(|id| id.starts_with(&prefix))
        })
    }

    /// A vendor question can give a nonzero launch status even though the
    /// tool runs. Conversely, a started tmux session alone is no success.
    fn finish(
        &self,
        source: Source<'_>,
        reference: &str,
        launched: Result<(), String>,
        old: &str,
    ) -> ResultRow {
        let proof = bound::prove(&self.dir, &self.name, &self.uuid, "restart");
        let reason = launched
            .err()
            .unwrap_or_else(|| "the start could not be verified".to_owned());
        let (server, stamp) = match proof {
            bound::Proof::Proven { server, stamp } => (server, stamp),
            bound::Proof::Absent { .. } => {
                return ResultRow::failed(
                    format!(
                        "ae: restart FAILED — the orchestrator is stopped. A second call can start it at once. The start failed because {reason}."
                    ),
                    true,
                );
            }
            bound::Proof::Refused(why) => {
                return ResultRow::failed(
                    format!("ae: restart FAILED — ae cannot verify the session ({why}). {reason}"),
                    true,
                );
            }
        };
        let rows = self.rows();
        let start = rows.iter().rev().find(|row| row.action == "session-start");
        if start.and_then(|row| row.reference.as_deref()) != Some(reference) {
            return ResultRow::failed("ae: the orchestrator already runs.".to_owned(), false);
        }
        if matches!(source, Source::Watchdog(_))
            && crate::watchdog_lifecycle::await_running(&server, &self.name, &self.dir).is_none()
        {
            return ResultRow::failed(
                "ae: the orchestrator session started, but ae cannot verify its new watchdog."
                    .to_owned(),
                true,
            );
        }
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            if let Some(choice) = self.tool_start(reference) {
                return self.success(source, old, &choice);
            }
            std::thread::sleep(
                Duration::from_millis(100).min(until.saturating_duration_since(Instant::now())),
            );
        }
        ResultRow {
            reply: Restarted { done: false, text: "ae: restart FAILED — the session stands without a running tool that ae can verify. Any lead can retry at once with ae orchestrator --restart --reason <why>.".to_owned() },
            outcome: format!("no-tool:{}", claim_prefix(&stamp)),
            conversation: String::new(),
            tell: true,
        }
    }
}

/// The owner's order from the phone. The bridge claims it before asking.
pub(crate) struct Phone {
    root: PathBuf,
    census: Census,
    launcher: Arc<dyn Launcher>,
}

impl Phone {
    pub(crate) fn new(root: PathBuf, census: Census, launcher: Arc<dyn Launcher>) -> Self {
        Self {
            root,
            census,
            launcher,
        }
    }
}

impl fmt::Debug for Phone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Phone")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Recover for Phone {
    fn restart(&self, order: &Restart) -> Restarted {
        // The owner, outside every pane.
        let asker = bound::observe(&self.root, &bound::Caller::Outside);
        let order = Order {
            act: Act::Restart,
            source: Source::Owner {
                input: &order.input_id,
                request: &order.input_id,
            },
            asker: &asker,
            own: None,
        };
        run(
            &self.root,
            self.census,
            self.launcher.as_ref(),
            &order,
            || Ok(()),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::{Act, Launcher, Phone, ordered, seat_act};
    use crate::telegram::inbound::{Recover, Restart};

    struct NeverStarts;

    impl Launcher for NeverStarts {
        fn ready(&self) -> Result<(), String> {
            panic!("an unproven seat was readied")
        }

        fn start(
            &self,
            _name: &str,
            _uuid: &str,
            _input: &str,
            _retire: Option<(String, String)>,
        ) -> Result<(), String> {
            panic!("an unproven seat was started")
        }
    }

    fn two_claims(_root: &Path) -> Result<Option<String>, String> {
        Err("two sessions claim the role".to_owned())
    }

    #[test]
    fn a_phone_order_for_an_unproven_seat_is_refused_with_the_census_reason() {
        let phone = Phone::new("/no-such-ae-home".into(), two_claims, Arc::new(NeverStarts));
        let came_to = phone.restart(&Restart {
            input_id: "tg:7".to_owned(),
        });
        assert!(!came_to.done);
        assert!(
            came_to.text.contains("REFUSED")
                && came_to.text.contains("two sessions claim the role")
                && came_to.text.ends_with("Nothing was changed."),
            "{}",
            came_to.text
        );
        assert!(format!("{phone:?}").contains("/no-such-ae-home"));
    }

    #[test]
    fn only_a_whole_order_orders_and_a_start_word_never_restarts() {
        for (words, act) in [
            ("restart orchestrator", Act::Restart),
            (" Restart The Orchestrator. ", Act::Restart),
            ("ORCHESTRATOR NEU STARTEN!", Act::Restart),
            ("start orchestrator", Act::Start),
            ("start the orchestrator.", Act::Start),
            ("Starte orchestrator!", Act::Start),
        ] {
            assert_eq!(ordered(words), Some(act), "{words:?}");
        }
        for words in [
            "",
            "restart",
            "orchestrator",
            "do not restart orchestrator",
            "restart orchestrator?",
            "restart orchestrator!!",
            "restart orchestrator now",
            "please restart the orchestrator",
            "restart  orchestrator",
            "restart orchestrator\nand more",
        ] {
            assert_eq!(ordered(words), None, "{words:?}");
        }
    }

    #[test]
    fn words_that_order_nothing_are_refused_with_the_orders() {
        assert_eq!(seat_act("id", "starte orchestrator"), Ok(Act::Start));
        let other = seat_act("id", "restart").expect_err("no order");
        assert!(other.contains("input id orders no restart"), "{other}");
        assert!(other.contains("'restart orchestrator'"), "{other}");
    }
}

#[cfg(test)]
mod standing_limit_tests {
    use super::standing_limit;
    use crate::harness_state::background_work;
    use crate::sgr::plain_text;
    use crate::tool::ToolKind;
    use crate::watchdog::limit_rows;

    /// A real frame: one finished turn and a background terminal that still runs.
    const TERMINAL: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-background-terminal-0.180.0-80x30.esc"
    );
    /// The limit cell of Codex 0.156.1, wrapped here for 80 columns.
    const LIMIT: [&str; 2] = [
        "■ You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to",
        "purchase more credits or try again at Sep 26th, 2026 10:11 AM.",
    ];

    /// [`TERMINAL`] with `block` as the last rows of its transcript, one blank row
    /// over the row of the background terminal.
    fn frame(block: &[&str]) -> String {
        let plain = plain_text(TERMINAL);
        let mut rows: Vec<&str> = plain.lines().collect();
        let terminal = rows
            .iter()
            .position(|row| row.contains("1 background terminal running"))
            .expect("SETUP: the row of the background terminal");
        let first = terminal - 1 - block.len();
        assert!(
            rows[first..terminal]
                .iter()
                .all(|row| row.trim().is_empty()),
            "SETUP: only blank rows are replaced: {plain}"
        );
        rows[first..terminal - 1].copy_from_slice(block);
        let frame = rows.join("\n");
        assert_eq!(
            background_work(&frame, ToolKind::Codex).as_deref(),
            Some("1 background terminal running"),
            "SETUP: the terminal runs: {frame}"
        );
        assert!(
            limit_rows(&frame, "codex").is_some(),
            "SETUP: a limit is in view: {frame}"
        );
        frame
    }

    #[test]
    fn a_codex_limit_that_stands_wins_over_a_background_terminal() {
        let frame = frame(&LIMIT);
        assert!(standing_limit(&frame, "codex"), "{frame}");
    }

    #[test]
    fn an_old_codex_limit_row_does_not_hide_a_background_terminal() {
        let [head, tail] = LIMIT;
        let frame = frame(&[
            head,
            tail,
            "",
            "› RUNBG1",
            "",
            "• Synthetic reply from the local stub.",
        ]);
        assert!(!standing_limit(&frame, "codex"), "{frame}");
    }
}
