//! A seat whose screen the watchdog cannot read: the dialog-stuck episode
//! decision, its frame hash and its notice receipts.
//!
//! The seat's own session journal holds the episode: a `dialog-stuck` row
//! opens it, a `dialog-stuck-cleared` row of the same `ref` closes it. Both
//! carry the complete target route, so a rename keeps them by the session
//! uuid. The summary is a closed `key=value` grammar, read back here; the
//! journal is hostile input, so a row that breaks the grammar opens nothing.
//! Nothing here reads a clock, a file or a pane.

use crate::conversation;
use crate::events::{Event, Identity, SessionKey};
use crate::watchdog::quietbound::quiet_bound;
use crate::watchdog::{WATCHDOG_ACTOR, event_is_actor_in, event_is_addressed_to_in};

/// The row that opens an episode.
pub const OPEN_ACTION: &str = "dialog-stuck";
/// The row that closes an episode; `ref` = its id.
pub const CLEARED_ACTION: &str = "dialog-stuck-cleared";
/// A dispatched reseat refused because the judged frame reads unknown.
pub const DISPATCHED_ACTION: &str = "reseat-unknown-frame";
/// The receipt of one lead notice; `ref` = `<episode>#<slot>`.
pub const NOTICE_ACTION: &str = "dialog-stuck-notice";
/// The actor of a dispatched refusal row.
pub const DISPATCH_ACTOR: &str = "ae/orchestrator";
/// The fixed opening of the owner row's text.
pub const OWNER_MARK: &str = "dialog stuck: ";
/// The prefix of a minted episode id.
pub const EPISODE_PREFIX: &str = "dg";
/// Consecutive unknown readings that open an episode for a modelled tool.
pub const STREAK: u32 = 3;
/// The longest profile key a line names whole.
pub const MAX_PROFILE_BYTES: usize = 96;

/// The automatic reseat rows (`crate::autoreseat::HELD_ACTION` and
/// `REFUSED_ACTION`) whose class word can name an unknown frame.
const AUTO_ACTIONS: [&str; 2] = ["auto-reseat-held", "auto-reseat-refused"];
/// The class word an automatic reseat row writes for an unknown frame.
const AUTO_UNKNOWN: &str = "unknown-frame";
/// The retire writer's action.
const RETIRE_ACTION: &str = "retire";

/// Why an episode opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// Three consecutive modelled unknown readings.
    Unknown3,
    /// A reseat refused because the frame reads unknown.
    ReseatRefused,
    /// Silent past the seat's declared bound at an unknown frame.
    PastBound,
}

impl Cause {
    /// The word rows, items and lines carry.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Unknown3 => "unknown-3",
            Self::ReseatRefused => "reseat-refused",
            Self::PastBound => "past-bound",
        }
    }

    /// The cause `word` names, or `None`.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Unknown3, Self::ReseatRefused, Self::PastBound]
            .into_iter()
            .find(|cause| cause.word() == word)
    }
}

/// One tool start: `<slot>:<launch_id>:<pid>` and the process start time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// The start token.
    pub start: String,
    /// The process start time (`lstart`, letters and digits).
    pub start_at: String,
}

impl Start {
    /// The launch id of the start, when it is a start of `slot`.
    #[must_use]
    pub fn launch_of(&self, slot: &str) -> Option<&str> {
        let (rest, pid) = self.start.rsplit_once(':')?;
        let (own, launch) = rest.rsplit_once(':')?;
        (own == slot
            && !launch.is_empty()
            && !pid.is_empty()
            && pid.bytes().all(|b| b.is_ascii_digit()))
        .then_some(launch)
    }
}

/// One cycle's checked reading of the seat's screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sample {
    /// No checked screen this cycle, or the two captures disagree.
    Missing,
    /// A frame the model knows.
    Known(Start),
    /// A frame the model cannot read, with its hash.
    Unknown {
        /// The running start.
        start: Start,
        /// The frame hash.
        frame: String,
    },
}

/// The `profile` field of a row or an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Profile {
    /// A profile key a line names whole.
    Key(String),
    /// A profile key too long to show.
    Long,
    /// A value that is not a profile key.
    Unreadable,
    /// No profile recorded.
    None,
}

impl Profile {
    /// The field for a recorded profile, or for a field already encoded.
    #[must_use]
    pub fn of(raw: Option<&str>) -> Self {
        match raw.unwrap_or_default() {
            "" | "-" => Self::None,
            "<long>" => Self::Long,
            "<unreadable>" => Self::Unreadable,
            key if crate::config::is_config_key(key) => {
                if key.len() <= MAX_PROFILE_BYTES {
                    Self::Key(key.to_owned())
                } else {
                    Self::Long
                }
            }
            _ => Self::Unreadable,
        }
    }

    /// The field as a row or an item spells it.
    #[must_use]
    pub fn token(&self) -> &str {
        match self {
            Self::Key(key) => key,
            Self::Long => "<long>",
            Self::Unreadable => "<unreadable>",
            Self::None => "-",
        }
    }

    /// The field as a line spells it.
    #[must_use]
    pub fn words(&self) -> &str {
        match self {
            Self::Key(key) => key,
            Self::Long => "<long, see ae list>",
            Self::Unreadable => "<unreadable, see ae list>",
            Self::None => "none",
        }
    }

    /// The profile a token names, or `None` when the token is no field the
    /// writer builds.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        let profile = Self::of(Some(token));
        (profile.token() == token && !token.is_empty()).then_some(profile)
    }
}

/// One open episode, as its open row records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    /// The minted episode id.
    pub id: String,
    /// Why it opened.
    pub cause: Cause,
    /// The start it opened on.
    pub start: Start,
    /// The frame hash it opened on.
    pub frame: String,
    /// The position of its open row in the journal.
    pub at: usize,
    /// The target agent of the open row.
    pub agent: String,
    /// The target pane of the open row.
    pub pane: String,
    /// The profile the open row recorded.
    pub profile: Profile,
}

/// The proof that the seat's own queued reseat is current: the launch id
/// its request names, checked against the session's meta by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldProof {
    /// The launch id the request names.
    pub launch: String,
}

/// One cycle's decision for one seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Nothing to write.
    Hold,
    /// Open an episode.
    Open(Cause),
    /// Close the open episode.
    Close {
        /// The episode id.
        id: String,
        /// Why it closed: `recovered` or `boundary`.
        why: &'static str,
    },
}

/// The hash of the visible rows: SHA-256, lowercase hex, of the rows with
/// their trailing whitespace trimmed and the trailing blank rows dropped,
/// joined by LF.
#[must_use]
pub fn frame_hash(screen: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rows: Vec<&str> = screen.lines().map(str::trim_end).collect();
    while rows.last().is_some_and(|row| row.is_empty()) {
        rows.pop();
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, rows.join("\n").as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

/// Whether `text` is a frame hash: 64 lowercase hex digits.
#[must_use]
pub fn frame_ok(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `id` is a minted episode id: `dg-<YYYYMMDDTHHMMSSZ>-<8 hex>`.
#[must_use]
pub fn episode_ok(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("dg-") else {
        return false;
    };
    let Some((stamp, entropy)) = rest.split_once('-') else {
        return false;
    };
    let stamp = stamp.as_bytes();
    stamp.len() == 16
        && stamp[..8].iter().all(u8::is_ascii_digit)
        && stamp[8] == b'T'
        && stamp[9..15].iter().all(u8::is_ascii_digit)
        && stamp[15] == b'Z'
        && entropy.len() == 8
        && entropy
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `pane` is a tmux pane id: `%` and 1 to 15 digits.
#[must_use]
pub fn pane_ok(pane: &str) -> bool {
    pane.strip_prefix('%').is_some_and(|digits| {
        (1..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Whether `start_at` is a process start identity: letters and digits.
fn start_at_ok(start_at: &str) -> bool {
    !start_at.is_empty()
        && start_at.len() <= 64
        && start_at.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The summary of an open row.
#[must_use]
pub fn open_summary(cause: Cause, start: &Start, frame: &str, profile: &Profile) -> String {
    format!(
        "cause={} start={} start_at={} frame={frame} profile={}",
        cause.word(),
        start.start,
        start.start_at,
        profile.token()
    )
}

/// The summary of a dispatched refusal row; `frame` is `-` when none.
#[must_use]
pub fn dispatched_summary(start_at: &str, frame: Option<&str>) -> String {
    format!("start_at={start_at} frame={}", frame.unwrap_or("-"))
}

/// Whether the row carries the complete stable route of `slot` in `session`,
/// the route every dialog row is written with: an id-pinned route and a pane
/// id, read by a reader whose own session id is proved. A reader without one
/// would match by name alone, so it reads no episode at all.
fn routed_to(event: &Event, session: SessionKey<'_>, slot: &str) -> bool {
    session.id.is_some()
        && matches!(event.target_identity(), Some(Identity::Stable { .. }))
        && event.target_pane.as_deref().is_some_and(pane_ok)
        && event_is_addressed_to_in(event, session, slot, "")
}

/// Whether an older row of this journal addresses the seat in `slot`: the
/// stable route, or the slot-and-session route the automatic reseat and the
/// start records are written with. Never a display name or half a route.
fn seat_row(event: &Event, session: SessionKey<'_>, slot: &str) -> bool {
    matches!(
        event.target_identity(),
        Some(Identity::Routed { .. } | Identity::Stable { .. })
    ) && event_is_addressed_to_in(event, session, slot, "")
}

/// Whether `event` ends the seat's current incarnation in this journal: its
/// retirement (the retire writer routes it by slot alone, or by the seat's
/// route), or a start record of another tool start in that slot.
fn ends_start(event: &Event, session: SessionKey<'_>, slot: &str, start: &Start) -> bool {
    if event.action == RETIRE_ACTION {
        let bare =
            event.target_session.value().is_none() && event.target_session_id.value().is_none();
        return event.target_slot.value() == Some(slot) && (bare || seat_row(event, session, slot));
    }
    seat_row(event, session, slot)
        && matches!(conversation::decode(event), Some(Ok(record))
            if record.start_key != start.start
                && Start { start: record.start_key.clone(), start_at: String::new() }
                    .launch_of(slot)
                    .is_some())
}

/// Whether a close row names `id` with one of the two reasons it is written
/// with.
fn closes(event: &Event, id: &str) -> bool {
    event.reference.as_deref() == Some(id)
        && matches!(
            event.summary.as_deref(),
            Some("why=recovered" | "why=boundary")
        )
}

/// The fields of a closed `key=value` summary, in the order `keys` names.
fn fields<'a, const N: usize>(summary: &'a str, keys: [&str; N]) -> Option<[&'a str; N]> {
    let tokens: Vec<&str> = summary.split(' ').collect();
    if tokens.len() != N {
        return None;
    }
    let mut out = [""; N];
    for ((slot, token), key) in out.iter_mut().zip(&tokens).zip(keys) {
        *slot = token.strip_prefix(key)?.strip_prefix('=')?;
    }
    Some(out)
}

/// The episode an open row records, when every field is valid.
fn opened(event: &Event, at: usize, slot: &str) -> Option<Episode> {
    let id = event.reference.as_deref()?;
    let [cause, start, start_at, frame, profile] = fields(
        event.summary.as_deref()?,
        ["cause", "start", "start_at", "frame", "profile"],
    )?;
    let start = Start {
        start: start.to_owned(),
        start_at: start_at.to_owned(),
    };
    let agent = event.target.as_deref()?;
    let pane = event.target_pane.as_deref()?;
    let valid = episode_ok(id)
        && start.launch_of(slot).is_some()
        && start_at_ok(&start.start_at)
        && frame_ok(frame)
        && pane_ok(pane)
        && crate::config::is_agent_name(agent);
    if !valid {
        return None;
    }
    Some(Episode {
        id: id.to_owned(),
        cause: Cause::parse(cause)?,
        start,
        frame: frame.to_owned(),
        at,
        agent: agent.to_owned(),
        pane: pane.to_owned(),
        profile: Profile::parse(profile)?,
    })
}

/// The open episode of `slot` in `session`: the newest valid open row whose
/// id no later close of the watchdog names.
#[must_use]
pub fn open_episode(events: &[Event], session: SessionKey<'_>, slot: &str) -> Option<Episode> {
    let mut open: Option<Episode> = None;
    for (at, event) in events.iter().enumerate() {
        if open
            .as_ref()
            .is_some_and(|episode| ends_start(event, session, slot, &episode.start))
        {
            open = None;
            continue;
        }
        if event.actor != WATCHDOG_ACTOR || !routed_to(event, session, slot) {
            continue;
        }
        if event.action == OPEN_ACTION
            && let Some(episode) = opened(event, at, slot)
        {
            open = Some(episode);
        } else if event.action == CLEARED_ACTION
            && open
                .as_ref()
                .is_some_and(|episode| closes(event, &episode.id))
        {
            open = None;
        }
    }
    open
}

/// The position of the newest close of `slot`, any episode.
fn last_close(events: &[Event], session: SessionKey<'_>, slot: &str) -> Option<usize> {
    events.iter().rposition(|event| {
        event.action == CLEARED_ACTION
            && event.actor == WATCHDOG_ACTOR
            && routed_to(event, session, slot)
            && event
                .reference
                .as_deref()
                .is_some_and(|id| closes(event, id))
    })
}

/// Whether a dispatched refusal after the newest close names exactly this
/// start, its start time and the frame judged now.
fn dispatched(
    events: &[Event],
    session: SessionKey<'_>,
    slot: &str,
    start: &Start,
    frame: &str,
) -> bool {
    let from = last_close(events, session, slot).map_or(0, |at| at + 1);
    events.iter().skip(from).any(|event| {
        event.action == DISPATCHED_ACTION
            && event.actor == DISPATCH_ACTOR
            && routed_to(event, session, slot)
            && event.reference.as_deref() == Some(start.start.as_str())
            && event
                .summary
                .as_deref()
                .and_then(|summary| fields(summary, ["start_at", "frame"]))
                .is_some_and(|[start_at, row_frame]| {
                    start_at == start.start_at && row_frame == frame
                })
    })
}

/// Whether an automatic reseat row with the unknown-frame class follows the
/// current start's own start record and the newest close.
fn auto_refused(events: &[Event], session: SessionKey<'_>, slot: &str, start: &Start) -> bool {
    let Some(record) = events.iter().rposition(|event| {
        seat_row(event, session, slot)
            && matches!(conversation::decode(event), Some(Ok(record)) if record.start_key == start.start)
    }) else {
        return false;
    };
    let from = last_close(events, session, slot).map_or(record, |close| close.max(record)) + 1;
    events.iter().skip(from).any(|event| {
        AUTO_ACTIONS.contains(&event.action.as_str())
            && event.actor == WATCHDOG_ACTOR
            && seat_row(event, session, slot)
            && event
                .summary
                .as_deref()
                .and_then(|summary| summary.split_once(": "))
                .is_some_and(|(class, _)| class == AUTO_UNKNOWN)
    })
}

/// Whether the seat's current bound came due and it wrote nothing since.
fn past_bound(events: &[Event], session: SessionKey<'_>, slot: &str, agent: &str) -> bool {
    let Some(receipt) = quiet_bound(events, session, slot, agent).and_then(|bound| bound.receipt)
    else {
        return false;
    };
    !events
        .iter()
        .skip(receipt + 1)
        .any(|event| event_is_actor_in(event, session, slot, agent))
}

/// What one capture of a seat shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// No capture, or not valid UTF-8.
    Failed,
    /// No frame grammar and no recognized dialog reads it.
    Unknown,
    /// A dialog ae recognizes: a human prompt, a limit menu, footer or
    /// notice, a throttle, or the expired-login row its login watch reads.
    Dialog,
    /// A frame the grammar reads: idle, busy or a service wait.
    State,
}

/// Whether one of the recognized-dialog readers matches `text`. The expired
/// login is the login watch's own candidate (`watchdog::login::candidate`):
/// the row newest over an open, empty composer. A screen the login watch
/// already reports so never opens a second, dialog-stuck notice, and a login
/// row that has scrolled above another screen does not count.
#[must_use]
pub fn recognized(text: &str, bin: &str) -> bool {
    crate::watchdog::human_prompt_class(text, bin).is_some()
        || crate::watchdog::limit_menu_idle(text, bin)
        || crate::watchdog::limit_footer_idle(text, bin)
        || crate::watchdog::limit_notice(text, bin).is_some()
        || crate::watchdog::throttle_class(text, bin).is_some()
}

/// The reading of one capture: `text` is `None` when the capture failed or is
/// not valid UTF-8, and `frame` is the state the seat's frame reader gave it.
#[must_use]
pub fn reading(
    text: Option<&str>,
    frame: crate::harness_state::HarnessState,
    bin: &str,
) -> Reading {
    match text {
        None => Reading::Failed,
        Some(text) if recognized(text, bin) => Reading::Dialog,
        Some(_) if frame == crate::harness_state::HarnessState::Unknown => Reading::Unknown,
        Some(_) => Reading::State,
    }
}

/// One cycle's sample from the cycle's own capture `history` (read first)
/// and the checked visible `screen` (read second): unknown only when both
/// read unknown, known when both read known or the history alone shows a
/// recognized dialog (a modal taller than the pane), missing otherwise. A
/// seat with no proven start is missing.
#[must_use]
pub fn sample_of(history: Reading, screen: (Reading, &str), start: Option<Start>) -> Sample {
    let Some(start) = start else {
        return Sample::Missing;
    };
    match (history, screen.0) {
        (Reading::Unknown, Reading::Unknown) => Sample::Unknown {
            start,
            frame: frame_hash(screen.1),
        },
        (Reading::Dialog, Reading::Unknown | Reading::Dialog | Reading::State)
        | (Reading::State, Reading::Dialog | Reading::State) => Sample::Known(start),
        _ => Sample::Missing,
    }
}

/// Every slot of `session` with an open episode, each with its episode.
#[must_use]
pub fn open_episodes(events: &[Event], session: SessionKey<'_>) -> Vec<(String, Episode)> {
    let mut slots: Vec<&str> = events
        .iter()
        .filter(|event| event.action == OPEN_ACTION && event.actor == WATCHDOG_ACTOR)
        .filter_map(|event| event.target_slot.value())
        .collect();
    slots.sort_unstable();
    slots.dedup();
    slots
        .into_iter()
        .filter_map(|slot| {
            open_episode(events, session, slot).map(|episode| (slot.to_owned(), episode))
        })
        .collect()
}

/// The decision for this cycle. An open episode closes on a known frame of
/// its own start (`recovered`) or on any other start (`boundary`); missing
/// and unknown readings of its start keep it. With none open, an unknown
/// frame opens one when a cause holds.
#[must_use]
pub fn step(
    events: &[Event],
    session: SessionKey<'_>,
    slot: &str,
    agent: &str,
    sample: &Sample,
    streak: u32,
    modelled: bool,
) -> Step {
    if let Some(episode) = open_episode(events, session, slot) {
        let why = match sample {
            Sample::Missing => return Step::Hold,
            Sample::Known(start) if *start == episode.start => "recovered",
            Sample::Unknown { start, .. } if *start == episode.start => return Step::Hold,
            Sample::Known(_) | Sample::Unknown { .. } => "boundary",
        };
        return Step::Close {
            id: episode.id,
            why,
        };
    }
    let Sample::Unknown { start, frame } = sample else {
        return Step::Hold;
    };
    if start.launch_of(slot).is_none() || !frame_ok(frame) {
        return Step::Hold;
    }
    if modelled && streak >= STREAK {
        Step::Open(Cause::Unknown3)
    } else if dispatched(events, session, slot, start, frame)
        || auto_refused(events, session, slot, start)
    {
        Step::Open(Cause::ReseatRefused)
    } else if past_bound(events, session, slot, agent) {
        Step::Open(Cause::PastBound)
    } else {
        Step::Hold
    }
}

/// The early open of the seat's own held self-reseat: the caller passes the
/// proof only for a typed unknown-frame hold without a draft. It opens on the
/// first such reading of the request's own launch while no episode is open.
#[must_use]
pub fn held_open(
    events: &[Event],
    session: SessionKey<'_>,
    slot: &str,
    sample: &Sample,
    proof: Option<&HeldProof>,
) -> Option<Cause> {
    let proof = proof?;
    let Sample::Unknown { start, frame } = sample else {
        return None;
    };
    (start.launch_of(slot) == Some(proof.launch.as_str())
        && frame_ok(frame)
        && open_episode(events, session, slot).is_none())
    .then_some(Cause::ReseatRefused)
}

/// The episode's identifying fields, as both notices spell them.
fn named(name: &str, episode: &Episode, sep: &str) -> String {
    format!(
        "{name}{sep}{} pane {} profile {} cause {} frame {} episode {}",
        episode.agent,
        episode.pane,
        episode.profile.words(),
        episode.cause.word(),
        episode.frame,
        episode.id
    )
}

/// The owner row's text for the orchestrator's own stuck seat; `name` is the
/// session's current name.
#[must_use]
pub fn owner_text(name: &str, episode: &Episode) -> String {
    format!(
        "{OWNER_MARK}{} — no orchestrator can answer it; inspect: ae @{name} peek {}; never type in that pane",
        named(name, episode, " "),
        episode.agent
    )
}

/// The text a lead hears for the orchestrator's stuck seat. `unproved` names
/// why the census could not prove one orchestrator seat; the text then asks
/// the lead to relay it to the owner.
#[must_use]
pub fn lead_text(name: &str, episode: &Episode, unproved: Option<&str>) -> String {
    let line = format!(
        "dialog: {} — no orchestrator can answer it; inspect: ae @{name} peek {}; hand it to the owner; never type in that pane",
        named(name, episode, ":"),
        episode.agent
    );
    match unproved {
        None => line,
        Some(why) => {
            let why: String = why.chars().filter(|c| !c.is_control()).take(120).collect();
            format!(
                "{line} — the orchestrator seat is not proved ({why}), so the owner channel may miss it: relay it to the owner with say"
            )
        }
    }
}

/// Whether the owner row of `episode` is in the journal: a `chat` of the
/// watchdog whose `ref` is the episode id and whose text opens with the
/// owner mark. The current name plays no part, so a rename repeats nothing.
#[must_use]
pub fn owner_told(events: &[Event], episode: &str) -> bool {
    events.iter().any(|event| {
        event.action == "chat"
            && event.actor == WATCHDOG_ACTOR
            && event.reference.as_deref() == Some(episode)
            && event
                .summary
                .as_deref()
                .is_some_and(|text| text.starts_with(OWNER_MARK))
    })
}

/// The `ref` of the lead notice receipt for `episode` at `slot`.
#[must_use]
pub fn notice_ref(episode: &str, slot: &str) -> String {
    format!("{episode}#{slot}")
}

/// The summary of the lead notice receipt.
#[must_use]
pub fn notice_summary(source: &str, name: &str, agent: &str) -> String {
    format!("source={source} name={name} agent={agent}")
}

/// Whether the lead notice of `episode` reached `slot`.
#[must_use]
pub fn lead_told(events: &[Event], episode: &str, slot: &str) -> bool {
    let reference = notice_ref(episode, slot);
    events.iter().any(|event| {
        event.action == NOTICE_ACTION
            && event.actor == WATCHDOG_ACTOR
            && event.reference.as_deref() == Some(reference.as_str())
    })
}

/// The source session uuid and the episode id a lead notice receipt names,
/// or `None` for any other row and for a damaged receipt.
#[must_use]
pub fn receipt_source(event: &Event) -> Option<(&str, &str)> {
    if event.action != NOTICE_ACTION || event.actor != WATCHDOG_ACTOR {
        return None;
    }
    let (episode, slot) = event.reference.as_deref()?.split_once('#')?;
    let [source, _, _] = fields(event.summary.as_deref()?, ["source", "name", "agent"])?;
    (episode_ok(episode) && !slot.is_empty() && !source.is_empty()).then_some((source, episode))
}

#[cfg(test)]
#[path = "dialog_spec.rs"]
#[allow(
    clippy::cloned_ref_to_slice_refs,
    reason = "the frozen acceptance specs build one-row journals by clone"
)]
mod spec;

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "a fixture names its own setup")]

    use super::{Cause, Profile, Sample, Start, Step, ends_start, episode_ok, start_at_ok, step};
    use crate::events::{Event, SessionKey};

    fn start(token: &str) -> Start {
        Start {
            start: token.to_owned(),
            start_at: "TueDec220600002026".to_owned(),
        }
    }

    #[test]
    fn a_start_names_its_launch_only_for_its_own_slot_with_a_launch_and_a_numeric_pid() {
        assert_eq!(start("main:L1:123").launch_of("main"), Some("L1"));
        for (token, why) in [
            ("spawned.1:L1:123", "another slot"),
            ("main::123", "an empty launch"),
            ("main:L1:", "an empty pid"),
            ("main:L1:12x", "a pid that is not digits"),
            ("L1:123", "no slot"),
        ] {
            assert_eq!(start(token).launch_of("main"), None, "{why}: {token}");
        }
    }

    #[test]
    fn no_recorded_profile_and_its_dash_both_read_as_no_profile() {
        for raw in [None, Some(""), Some("-")] {
            assert_eq!(Profile::of(raw), Profile::None, "{raw:?}");
        }
        assert_eq!(Profile::of(Some("<long>")), Profile::Long);
        assert_eq!(Profile::of(Some("<unreadable>")), Profile::Unreadable);
        assert_eq!(Profile::of(Some("deep")), Profile::Key("deep".to_owned()));
    }

    #[test]
    fn an_episode_id_needs_both_the_stamp_and_eight_hex_digits() {
        assert!(episode_ok("dg-20261223T060000Z-0123abcd"));
        for id in [
            "dg-2026122XT060000Z-0123abcd",
            "dg-20261223X060000Z-0123abcd",
            "dg-20261223T060000Y-0123abcd",
            "dg-20261223T060000Z-0123abc",
            "dg-20261223T060000Z-0123abcde",
            "dg-20261223T060000Z-0123abcg",
        ] {
            assert!(!episode_ok(id), "{id}");
        }
    }

    #[test]
    fn a_start_identity_is_one_to_sixty_four_letters_and_digits() {
        assert!(start_at_ok("TueDec220600002026"));
        assert!(start_at_ok(&"a".repeat(64)));
        for start_at in ["", "Tue Dec", "Tue-Dec", "TueDec\u{e9}"] {
            assert!(!start_at_ok(start_at), "{start_at:?}");
        }
        assert!(!start_at_ok(&"a".repeat(65)));
    }

    /// A retirement ends the episode's start when it names the slot alone or
    /// the seat's own route, never when it routes to another session by half
    /// a key or by another name.
    #[test]
    fn only_a_bare_or_own_session_retire_of_the_slot_ends_the_start() {
        const UUID: &str = "d1410a00-1111-4111-8111-111111111111";
        let key = SessionKey::new("renamed", UUID);
        let start = Start {
            start: "spawned.0:L1:123".to_owned(),
            start_at: "TueDec220600002026".to_owned(),
        };
        let retire = |route: &str| {
            Event::parse_line(&format!(
                r#"{{"ts":"2026-12-23T06:00:00Z","actor":"lead","action":"retire","target":"scout"{route}}}"#
            ))
            .expect("SETUP: a retire row")
        };
        for (route, ends) in [
            (r#","target_slot":"spawned.0""#, true),
            (r#","target_slot":"spawned.1""#, false),
            (
                r#","target_slot":"spawned.0","target_session":"elsewhere""#,
                false,
            ),
            (
                r#","target_slot":"spawned.0","target_session_id":"d1410a00-2222-4222-8222-222222222222""#,
                false,
            ),
        ] {
            assert_eq!(
                ends_start(&retire(route), key, "spawned.0", &start),
                ends,
                "{route}"
            );
        }
    }

    /// Only the watchdog's own close of this seat ends the window a
    /// dispatched refusal opens in: a close of another slot, or a close row
    /// another actor wrote, leaves the refusal standing.
    #[test]
    fn only_the_watchdogs_own_close_of_the_seat_ends_the_refusal_window() {
        const UUID: &str = "d1410a00-1111-4111-8111-111111111111";
        const START: &str = "spawned.0:L1:123";
        const START_AT: &str = "TueDec220600002026";
        const FRAME: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let row = |action: &str, actor: &str, slot: &str, reference: &str, summary: &str| {
            Event::parse_line(&format!(
                r#"{{"ts":"2026-12-23T06:00:00Z","actor":"{actor}","action":"{action}","target":"scout","target_slot":"{slot}","target_pane":"%4","target_session":"renamed","target_session_id":"{UUID}","ref":"{reference}","summary":"{summary}"}}"#
            ))
            .expect("SETUP: a row")
        };
        let refused = row(
            super::DISPATCHED_ACTION,
            super::DISPATCH_ACTOR,
            "spawned.0",
            START,
            &format!("start_at={START_AT} frame={FRAME}"),
        );
        let close = |actor: &str, slot: &str| {
            row(
                super::CLEARED_ACTION,
                actor,
                slot,
                "dg-20261223T060000Z-0123abcd",
                "why=recovered",
            )
        };
        let sample = Sample::Unknown {
            start: Start {
                start: START.to_owned(),
                start_at: START_AT.to_owned(),
            },
            frame: FRAME.to_owned(),
        };
        let decide = |events: &[Event]| {
            step(
                events,
                SessionKey::new("renamed", UUID),
                "spawned.0",
                "scout",
                &sample,
                0,
                false,
            )
        };
        let open = Step::Open(Cause::ReseatRefused);
        assert_eq!(decide(std::slice::from_ref(&refused)), open);
        for (actor, slot) in [("watchdog", "spawned.1"), ("lead", "spawned.0")] {
            assert_eq!(
                decide(&[refused.clone(), close(actor, slot)]),
                open,
                "a close by {actor} of {slot}"
            );
        }
        assert_ne!(
            decide(&[refused, close("watchdog", "spawned.0")]),
            open,
            "the watchdog's own close ends the window"
        );
    }

    const UUID: &str = "d1410a00-1111-4111-8111-111111111111";
    const FRAME: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const EPISODE: &str = "dg-20261223T060000Z-0123abcd";

    fn key() -> SessionKey<'static> {
        SessionKey::new("renamed", UUID)
    }

    /// The watchdog's open row of an episode on `spawned.0:L1:123`, routed
    /// the way every dialog row is written.
    fn open_row() -> Event {
        Event::parse_line(&format!(
            r#"{{"ts":"2026-12-23T06:00:00Z","actor":"watchdog","action":"{}","target":"scout","target_slot":"spawned.0","target_pane":"%4","target_session":"renamed","target_session_id":"{UUID}","ref":"{EPISODE}","summary":"cause=unknown-3 start=spawned.0:L1:123 start_at=TueDec220600002026 frame={FRAME} profile=-"}}"#,
            super::OPEN_ACTION
        ))
        .expect("SETUP: an open row")
    }

    /// A human prompt alone makes a capture a recognized dialog: no other
    /// reader has to agree, and the same rows under another heading are none.
    #[test]
    fn a_human_prompt_alone_is_a_recognized_dialog() {
        let prompt = include_str!(
            "../../tests/fixtures/claude-copy-session/claude-copy-session-account-2026-12-21-80col.txt"
        );
        let heading = "  This session belongs to another account";
        assert!(prompt.contains(heading), "SETUP: the measured heading");
        assert!(super::recognized(prompt, "claude"));
        let other = prompt.replace(heading, "  This session needs a new login");
        assert!(!super::recognized(&other, "claude"));
    }

    /// A transient error row alone makes a capture a recognized dialog: the
    /// throttle reader needs no usage-limit notice beside it.
    #[test]
    fn a_transient_error_row_alone_is_a_recognized_dialog() {
        let row = "⏺ API Error: Overloaded · this may be a temporary capacity issue.";
        assert_eq!(
            crate::watchdog::limit_notice(row, "claude"),
            None,
            "SETUP: no usage-limit notice"
        );
        assert!(super::recognized(row, "claude"));
        assert!(!super::recognized(row, "codex"), "another tool's row");
    }

    /// The chrome a real claude seat draws around its open composer
    /// (`claude-voice-idle-2.1.332-120x40.txt`): the rules, the prompt, the
    /// status row and the mode row. The reconstructed login-expiry fixtures
    /// omit the status row, so the frame grammar reads none of their frames.
    const CLAUDE_BOX: &str = "────────────────────────────────────────\n❯ \n────────────────────────────────────────\n  🧠 Fable 5.2 (medium)  📁 cwd  $0.00\n  ⏵⏵ bypass permissions on (shift+tab to cycle) · ← for agents";
    /// The measured expired-login row.
    const LOGIN_ROW: &str = "⏺ Login reached its time limit · Please run /login";

    /// The frame grammar's state of a claude capture.
    fn claude_frame(text: &str) -> crate::harness_state::HarnessState {
        crate::harness_state::classify_seat(
            text,
            crate::tool::ToolKind::Claude,
            &crate::harness_state::Release::Unproven,
        )
    }

    /// A current expired-login screen, the login watch's own candidate, is a
    /// recognized dialog, so the watchdog never opens a dialog-stuck episode
    /// beside the login episode. The frame grammar alone reads it unknown.
    #[test]
    fn a_current_login_screen_is_a_recognized_dialog() {
        let empty = format!("{LOGIN_ROW}\n\n{CLAUDE_BOX}");
        let hint = empty.replace("❯ \n", "❯ Once fixed, resend your message\n");
        for screen in [&empty, &hint] {
            assert!(
                crate::watchdog::login::candidate(screen, "claude"),
                "SETUP: the login watch reads {screen:?}"
            );
            assert_eq!(
                claude_frame(screen),
                crate::harness_state::HarnessState::Unknown,
                "SETUP: the frame grammar does not"
            );
            assert!(super::recognized(screen, "claude"));
            assert_eq!(
                super::reading(Some(screen), claude_frame(screen), "claude"),
                super::Reading::Dialog
            );
            assert!(!super::recognized(screen, "codex"), "another tool's screen");
        }
    }

    /// A login row that is no longer the newest row over an open composer is
    /// not the login watch's candidate: above another unreadable dialog, or
    /// under newer output the grammar cannot place, the capture stays unknown.
    #[test]
    fn an_old_login_row_above_another_unreadable_screen_stays_unknown() {
        let dialog = format!(
            "{LOGIN_ROW}\n\n╭──────────────────────────────╮\n│ A panel ae has never seen    │\n╰──────────────────────────────╯"
        );
        let newer =
            format!("{LOGIN_ROW}\n\n⏺ Later output the grammar cannot place\n\n{CLAUDE_BOX}");
        for screen in [&dialog, &newer] {
            assert!(
                !crate::watchdog::login::candidate(screen, "claude"),
                "{screen:?}"
            );
            assert!(!super::recognized(screen, "claude"), "{screen:?}");
            assert_eq!(
                super::reading(Some(screen), claude_frame(screen), "claude"),
                super::Reading::Unknown,
                "{screen:?}"
            );
        }
    }

    /// A real seat's recovered screen, the login row and the human's echo
    /// above a finished turn over the whole chrome, reads as a state, so an
    /// episode of its start closes as recovered instead of opening again.
    #[test]
    fn a_recovered_login_screen_reads_as_a_state() {
        let screen =
            format!("{LOGIN_ROW}\n❯ Test recovery turn\n✻ Fake · done (0s)\n\n{CLAUDE_BOX}");
        assert!(!crate::watchdog::login::candidate(&screen, "claude"));
        assert_eq!(
            super::reading(Some(&screen), claude_frame(&screen), "claude"),
            super::Reading::State
        );
    }

    /// An open episode closes as recovered only on a known frame of its own
    /// start; a known frame of any other start is a boundary.
    #[test]
    fn a_known_frame_of_another_start_closes_the_episode_as_a_boundary() {
        let events = [open_row()];
        let decide = |token: &str| {
            step(
                &events,
                key(),
                "spawned.0",
                "scout",
                &Sample::Known(start(token)),
                0,
                false,
            )
        };
        let close = |why| Step::Close {
            id: EPISODE.to_owned(),
            why,
        };
        assert_eq!(decide("spawned.0:L1:123"), close("recovered"));
        assert_eq!(decide("spawned.0:L2:456"), close("boundary"));
    }

    /// With no episode open, an unknown reading opens one only when its start
    /// is a start of this slot AND its frame is a frame hash: either defect
    /// alone holds, even when three modelled readings would open.
    #[test]
    fn an_unknown_reading_opens_only_with_its_own_slot_start_and_a_frame_hash() {
        let decide = |token: &str, frame: &str| {
            step(
                &[],
                key(),
                "spawned.0",
                "scout",
                &Sample::Unknown {
                    start: start(token),
                    frame: frame.to_owned(),
                },
                super::STREAK,
                true,
            )
        };
        assert_eq!(
            decide("spawned.0:L1:123", FRAME),
            Step::Open(Cause::Unknown3)
        );
        assert_eq!(
            decide("spawned.1:L1:123", FRAME),
            Step::Hold,
            "another slot"
        );
        assert_eq!(
            decide("spawned.0:L1:123", "abc"),
            Step::Hold,
            "no frame hash"
        );
    }

    /// The seat is past its bound while it wrote nothing after the receipt
    /// that spent it. The receipt itself is the watchdog's record, never the
    /// seat's write, even when a hand-written receipt carries the seat's own
    /// actor keys.
    #[test]
    fn the_spending_receipt_itself_is_never_the_seats_write_after_its_bound() {
        let row = |text: &str| Event::parse_line(text).expect("SETUP: a row");
        let declared = row(&format!(
            r#"{{"ts":"2026-12-23T06:00:00Z","actor":"scout","actor_slot":"spawned.0","actor_session":"renamed","actor_session_id":"{UUID}","action":"state","ref":"working","quiet_until":"2026-12-23T06:01:00Z","summary":"test wait"}}"#
        ));
        let receipt = row(&format!(
            r#"{{"ts":"2026-12-23T06:01:01Z","actor":"watchdog","actor_slot":"spawned.0","actor_session":"renamed","actor_session_id":"{UUID}","action":"quiet-expired","target":"scout","target_slot":"spawned.0","target_session":"renamed","target_session_id":"{UUID}"}}"#
        ));
        let later = row(&format!(
            r#"{{"ts":"2026-12-23T06:02:00Z","actor":"scout","actor_slot":"spawned.0","actor_session":"renamed","actor_session_id":"{UUID}","action":"send","target":"lead","summary":"x"}}"#
        ));
        let past = |events: &[Event]| super::past_bound(events, key(), "spawned.0", "scout");
        assert!(past(&[declared.clone(), receipt.clone()]));
        assert!(
            !past(&[declared, receipt, later]),
            "a later write of the seat"
        );
    }

    /// The lead text quotes why the orchestrator seat is unproved without
    /// its control characters, so a census error cannot split the line.
    #[test]
    fn the_unproved_reason_reaches_the_lead_text_without_control_characters() {
        let episode = super::Episode {
            id: EPISODE.to_owned(),
            cause: Cause::Unknown3,
            start: start("main:L1:123"),
            frame: FRAME.to_owned(),
            at: 0,
            agent: "lead".to_owned(),
            pane: "%0".to_owned(),
            profile: Profile::None,
        };
        let text = super::lead_text("renamed", &episode, Some("census\nfailed\t"));
        assert!(text.contains("(censusfailed)"), "{text}");
        assert!(!text.chars().any(char::is_control), "{text:?}");
    }

    /// Only the watchdog's own notice receipt with a minted episode, a slot
    /// and a source names a source; any other actor, action or damaged field
    /// names none.
    #[test]
    fn only_a_whole_watchdog_notice_receipt_names_its_source() {
        let row = |actor: &str, action: &str, reference: &str, source: &str| {
            Event::parse_line(&format!(
                r#"{{"ts":"2026-12-23T06:00:00Z","actor":"{actor}","action":"{action}","target":"lead","ref":"{reference}","summary":"source={source} name=renamed agent=scout"}}"#
            ))
            .expect("SETUP: a receipt row")
        };
        let own = format!("{EPISODE}#main");
        let notice = super::NOTICE_ACTION;
        assert_eq!(
            super::receipt_source(&row("watchdog", notice, &own, UUID)),
            Some((UUID, EPISODE))
        );
        for (event, why) in [
            (row("lead", notice, &own, UUID), "another actor"),
            (row("watchdog", "chat", &own, UUID), "another action"),
            (
                row("watchdog", notice, "dg-bad#main", UUID),
                "no minted episode",
            ),
            (
                row("watchdog", notice, &format!("{EPISODE}#"), UUID),
                "no slot",
            ),
            (row("watchdog", notice, &own, ""), "no source"),
        ] {
            assert_eq!(super::receipt_source(&event), None, "{why}");
        }
    }

    /// A slot whose journal holds nothing but its open row still lists its
    /// episode.
    #[test]
    fn a_slot_with_only_its_open_row_lists_its_open_episode() {
        let open = super::open_episodes(&[open_row()], key());
        let listed: Vec<(&str, &str)> = open
            .iter()
            .map(|(slot, episode)| (slot.as_str(), episode.id.as_str()))
            .collect();
        assert_eq!(listed, [("spawned.0", EPISODE)]);
    }

    #[test]
    fn probe_login_frames() {
        use crate::harness_state::{Release, classify_seat};
        use crate::tool::ToolKind;
        const FRAME: &str = include_str!(
            "../../tests/fixtures/login-expiry/claude-login-expired-reconstructed.esc"
        );
        const DONE: &str = "\u{273b} Fake \u{b7} done (0s)";
        const ECHO: &str = "\x1b[48;5;237m\u{276f} \x1b[38;5;231mTest recovery turn\x1b[0m";
        let visible = |frame: &str| {
            let mut rows: Vec<String> = Vec::new();
            for segment in crate::sgr::parse(frame) {
                rows.resize_with(rows.len().max(segment.line + 1), String::new);
                rows[segment.line].push_str(&segment.text);
            }
            rows.join("\n")
        };
        let rest = FRAME.split_once('\n').map_or("", |(_, rest)| rest);
        let row = FRAME.lines().next().unwrap_or_default();
        let frames = [
            ("raw_frame(DONE)", format!("{DONE}\n{rest}")),
            ("FRAME", FRAME.to_owned()),
            (
                "recovered",
                format!("{DONE}\n{rest}").replacen(DONE, &format!("{row}\n{ECHO}\n{DONE}"), 1),
            ),
        ];
        let mut out = String::new();
        for (name, frame) in &frames {
            let text = visible(frame);
            let state = classify_seat(&text, ToolKind::Claude, &Release::Unproven);
            out.push_str(&format!("{name}: classify_seat={state:?} reading={:?} recognized={} login_candidate={}\n---\n{text}\n---\n", super::reading(Some(&text), state, "claude"), super::recognized(&text, "claude"), crate::watchdog::login::candidate(&text, "claude")));
        }
        panic!("PROBE\n{out}");
    }

    #[test]
    fn probe_recognized_fixtures() {
        use crate::harness_state::{Release, classify_seat};
        use crate::tool::ToolKind;
        let visible = |frame: &str| {
            let mut rows: Vec<String> = Vec::new();
            for segment in crate::sgr::parse(frame) {
                rows.resize_with(rows.len().max(segment.line + 1), String::new);
                rows[segment.line].push_str(&segment.text);
            }
            rows.join("\n")
        };
        let fixtures: &[(&str, &str, &str)] = &[
            (
                "login-expiry/claude-login-expired-reconstructed.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/login-expiry/claude-login-expired-reconstructed.esc"
                ),
            ),
            (
                "login-expiry/claude-login-expired-hint-reconstructed.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/login-expiry/claude-login-expired-hint-reconstructed.esc"
                ),
            ),
            (
                "claude-limit-menu/claude-limit-menu-39col.txt",
                "claude",
                include_str!("../../tests/fixtures/claude-limit-menu/claude-limit-menu-39col.txt"),
            ),
            (
                "claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt"
                ),
            ),
            (
                "harness-state/claude-limit-2.1.296-180x50.txt",
                "claude",
                include_str!("../../tests/fixtures/harness-state/claude-limit-2.1.296-180x50.txt"),
            ),
            (
                "harness-state/claude-limit-echo-2.1.317.txt",
                "claude",
                include_str!("../../tests/fixtures/harness-state/claude-limit-echo-2.1.317.txt"),
            ),
            (
                "harness-state/muse-limit-plain.txt",
                "muse",
                include_str!("../../tests/fixtures/harness-state/muse-limit-plain.txt"),
            ),
            (
                "opencode-limit/endpoint-unavailable.txt",
                "opencode",
                include_str!("../../tests/fixtures/opencode-limit/endpoint-unavailable.txt"),
            ),
            (
                "claude-composer/claude-resend-try-again-2.1.330.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/claude-composer/claude-resend-try-again-2.1.330.esc"
                ),
            ),
            (
                "harness-state/codex-service-wait-0.170.0-80w.txt",
                "codex",
                include_str!(
                    "../../tests/fixtures/harness-state/codex-service-wait-0.170.0-80w.txt"
                ),
            ),
            (
                "claude-trust/claude-home-trust-2.1.330-default-80x24.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/claude-trust/claude-home-trust-2.1.330-default-80x24.txt"
                ),
            ),
            (
                "codex-trust/codex-trust-modal-80x24.txt",
                "codex",
                include_str!("../../tests/fixtures/codex-trust/codex-trust-modal-80x24.txt"),
            ),
            (
                "trustcompact/claude-2.1.332-home-39x23.history.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/trustcompact/claude-2.1.332-home-39x23.history.txt"
                ),
            ),
            (
                "dialogseat/claude-2.1.330-hooks-80x24.history.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/dialogseat/claude-2.1.330-hooks-80x24.history.txt"
                ),
            ),
            (
                "dialogseat/claude-2.1.330-settings-80x24.txt",
                "claude",
                include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-settings-80x24.txt"),
            ),
            (
                "dialogseat/codex-0.171.0-login-120x40.txt",
                "codex",
                include_str!("../../tests/fixtures/dialogseat/codex-0.171.0-login-120x40.txt"),
            ),
            (
                "harness-state/claude-voice-startup-notices-2.1.332-120x41.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/claude-voice-startup-notices-2.1.332-120x41.txt"
                ),
            ),
            (
                "harness-state/claude-voice-startup-effort-2.1.332-120x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/claude-voice-startup-effort-2.1.332-120x40.txt"
                ),
            ),
            (
                "codex-warning/startup-80.txt",
                "codex",
                include_str!("../../tests/fixtures/codex-warning/startup-80.txt"),
            ),
            (
                "harness-state/codex-startup-mcp-blank-0.174.0-80w.txt",
                "codex",
                include_str!(
                    "../../tests/fixtures/harness-state/codex-startup-mcp-blank-0.174.0-80w.txt"
                ),
            ),
            (
                "claude-cloud-memory/claude-cloud-memory-80x24.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/claude-cloud-memory/claude-cloud-memory-80x24.txt"
                ),
            ),
            (
                "probe/shellmark--codex-background-ended-0.180.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--codex-background-ended-0.180.0-199x39.esc"
                ),
            ),
            (
                "probe/shellmark--codex-background-ended-0.180.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--codex-background-ended-0.180.0-80x30.esc"
                ),
            ),
            (
                "probe/shellmark--codex-background-terminal-0.180.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--codex-background-terminal-0.180.0-199x39.esc"
                ),
            ),
            (
                "probe/shellmark--codex-background-terminal-0.180.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--codex-background-terminal-0.180.0-80x30.esc"
                ),
            ),
            (
                "probe/shellmark--codex-background-terminals2-0.180.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--codex-background-terminals2-0.180.0-80x30.esc"
                ),
            ),
            (
                "probe/shellmark--shell-ended-classic-2.1.357-120x40.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--shell-ended-classic-2.1.357-120x40.esc"
                ),
            ),
            (
                "probe/shellmark--shell-ended-fullscreen-2.1.357-80x24.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--shell-ended-fullscreen-2.1.357-80x24.esc"
                ),
            ),
            (
                "probe/shellmark--shell1-classic-2.1.357-120x40.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--shell1-classic-2.1.357-120x40.esc"
                ),
            ),
            (
                "probe/shellmark--shell1-fullscreen-2.1.357-80x24.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--shell1-fullscreen-2.1.357-80x24.esc"
                ),
            ),
            (
                "probe/shellmark--shell1-hint-moderow-nostatusline-classic-2.1.357-120x40.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--shell1-hint-moderow-nostatusline-classic-2.1.357-120x40.esc"
                ),
            ),
            (
                "probe/shellmark--shell1-hint-statusrow-classic-2.1.357-120x40.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--shell1-hint-statusrow-classic-2.1.357-120x40.esc"
                ),
            ),
            (
                "probe/shellmark--shell2-fullscreen-2.1.357-80x24.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/shellmark--shell2-fullscreen-2.1.357-80x24.esc"
                ),
            ),
            (
                "probe/clearhint-above--above-draft-fullscreen-2.1.354-80x24.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/clearhint-above--above-draft-fullscreen-2.1.354-80x24.esc"
                ),
            ),
            (
                "probe/clearhint-above--above-idle-fullscreen-2.1.354-120x40.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/clearhint-above--above-idle-fullscreen-2.1.354-120x40.esc"
                ),
            ),
            (
                "probe/clearhint-above--above-idle-fullscreen-2.1.354-80x24.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/clearhint-above--above-idle-fullscreen-2.1.354-80x24.esc"
                ),
            ),
            (
                "probe/clearhint-above--above-idle-fullscreen-2.1.357-80x24.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/clearhint-above--above-idle-fullscreen-2.1.357-80x24.esc"
                ),
            ),
            (
                "probe/clearhint-above--above-shell-running-fullscreen-2.1.354-80x24.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/clearhint-above--above-shell-running-fullscreen-2.1.354-80x24.esc"
                ),
            ),
            (
                "probe/clearhint-above--above-shellmode-fullscreen-2.1.354-120x40.esc",
                "claude",
                include_str!(
                    "../../tests/fixtures/probe/clearhint-above--above-shellmode-fullscreen-2.1.354-120x40.esc"
                ),
            ),
            (
                "harness-state/clearhint/H-idle-classic-2.1.354-80cols.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/clearhint/H-idle-classic-2.1.354-80cols.txt"
                ),
            ),
            (
                "harness-state/claude-idle-167x40.txt",
                "claude",
                include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt"),
            ),
            (
                "harness-state/claude-busy-167x40.txt",
                "claude",
                include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt"),
            ),
            (
                "harness-state/claude-resumed-idle-149x37.txt",
                "claude",
                include_str!("../../tests/fixtures/harness-state/claude-resumed-idle-149x37.txt"),
            ),
            (
                "harness-state/claude-voice-idle-2.1.332-120x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/claude-voice-idle-2.1.332-120x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/A-B-busy-fullscreen-2.1.353-80x23.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/A-B-busy-fullscreen-2.1.353-80x23.txt"
                ),
            ),
            (
                "harness-state/unknownframe/A-B-draft-fullscreen-2.1.353-199x39.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/A-B-draft-fullscreen-2.1.353-199x39.txt"
                ),
            ),
            (
                "harness-state/unknownframe/A-B-idle-fullscreen-2.1.353-199x39.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/A-B-idle-fullscreen-2.1.353-199x39.txt"
                ),
            ),
            (
                "harness-state/unknownframe/A-B-idle-fullscreen-2.1.353-80x23.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/A-B-idle-fullscreen-2.1.353-80x23.txt"
                ),
            ),
            (
                "harness-state/unknownframe/A-idle-fullscreen-2.1.353-80x23.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/A-idle-fullscreen-2.1.353-80x23.txt"
                ),
            ),
            (
                "harness-state/unknownframe/Afoot-B-idle-classic-2.1.354-80x24.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/Afoot-B-idle-classic-2.1.354-80x24.txt"
                ),
            ),
            (
                "harness-state/unknownframe/Anext-B-idle-fullscreen-2.1.354-199x39.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/Anext-B-idle-fullscreen-2.1.354-199x39.txt"
                ),
            ),
            (
                "harness-state/unknownframe/Anext-Bcut-busy-fullscreen-2.1.354-80x23.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/Anext-Bcut-busy-fullscreen-2.1.354-80x23.txt"
                ),
            ),
            (
                "harness-state/unknownframe/Anext-Bcut-idle-fullscreen-2.1.354-80x23.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/Anext-Bcut-idle-fullscreen-2.1.354-80x23.txt"
                ),
            ),
            (
                "harness-state/unknownframe/Anext-idle-fullscreen-2.1.354-80x23.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/Anext-idle-fullscreen-2.1.354-80x23.txt"
                ),
            ),
            (
                "harness-state/unknownframe/Anextfoot-B-idle-classic-2.1.354-80x24.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/Anextfoot-B-idle-classic-2.1.354-80x24.txt"
                ),
            ),
            (
                "harness-state/unknownframe/Astatus-B-idle-classic-2.1.354-120x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/Astatus-B-idle-classic-2.1.354-120x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/B-busy-classic-2.1.353-120x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/B-busy-classic-2.1.353-120x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/B-draft-classic-2.1.353-120x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/B-draft-classic-2.1.353-120x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/B-idle-classic-2.1.353-120x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/B-idle-classic-2.1.353-120x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/B-scrolled-above-fullscreen-2.1.353-80x24.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/B-scrolled-above-fullscreen-2.1.353-80x24.txt"
                ),
            ),
            (
                "harness-state/unknownframe/B-scrolled-both-fullscreen-2.1.353-80x24.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/B-scrolled-both-fullscreen-2.1.353-80x24.txt"
                ),
            ),
            (
                "harness-state/unknownframe/B-wide-glyphs-classic-2.1.354-120x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/B-wide-glyphs-classic-2.1.354-120x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/Bcut-scrolled-above-fullscreen-2.1.353-80x24.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/Bcut-scrolled-above-fullscreen-2.1.353-80x24.txt"
                ),
            ),
            (
                "harness-state/unknownframe/C-idle-live-classic-2.1.353-80x23.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/C-idle-live-classic-2.1.353-80x23.txt"
                ),
            ),
            (
                "harness-state/unknownframe/C-idle-live-fullscreen-2.1.354-80x23.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/C-idle-live-fullscreen-2.1.354-80x23.txt"
                ),
            ),
            (
                "harness-state/unknownframe/narrow-pictographs-fullscreen-2.1.354-160x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/narrow-pictographs-fullscreen-2.1.354-160x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/text-symbols-fullscreen-2.1.354-160x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/text-symbols-fullscreen-2.1.354-160x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/vs16-warning-fullscreen-2.1.354-160x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/vs16-warning-fullscreen-2.1.354-160x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/wide-symbols-1of2-fullscreen-2.1.354-160x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/wide-symbols-1of2-fullscreen-2.1.354-160x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/wide-symbols-2of2-fullscreen-2.1.354-160x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/wide-symbols-2of2-fullscreen-2.1.354-160x40.txt"
                ),
            ),
            (
                "harness-state/unknownframe/zwj-sequence-fullscreen-2.1.354-160x40.txt",
                "claude",
                include_str!(
                    "../../tests/fixtures/harness-state/unknownframe/zwj-sequence-fullscreen-2.1.354-160x40.txt"
                ),
            ),
            (
                "harness-state/codex-idle-112x40.txt",
                "codex",
                include_str!("../../tests/fixtures/harness-state/codex-idle-112x40.txt"),
            ),
            (
                "harness-state/codex-busy-280x40.txt",
                "codex",
                include_str!("../../tests/fixtures/harness-state/codex-busy-280x40.txt"),
            ),
            (
                "harness-state/codex-modal-112x40.txt",
                "codex",
                include_str!("../../tests/fixtures/harness-state/codex-modal-112x40.txt"),
            ),
            (
                "codex-composer/codex-busy-0.180.0-199x39.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-busy-0.180.0-199x39.esc"),
            ),
            (
                "codex-composer/codex-busy-fast-0.177.4-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-busy-fast-0.177.4-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-busy-fast-wrapped-0.177.4-80x23.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-busy-fast-wrapped-0.177.4-80x23.esc"
                ),
            ),
            (
                "codex-composer/codex-busy-fast-wrapped-0.180.0-80x23.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-busy-fast-wrapped-0.180.0-80x23.esc"
                ),
            ),
            (
                "codex-composer/codex-busy-persistent-fast-0.177.4-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-busy-persistent-fast-0.177.4-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-busy-persistent-fast-0.180.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-busy-persistent-fast-0.180.0-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-busy-wrapped-0.180.0-80x23.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-busy-wrapped-0.180.0-80x23.esc"
                ),
            ),
            (
                "codex-composer/codex-held-startup-0.162.1-200x40.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-held-startup-0.162.1-200x40.esc"
                ),
            ),
            (
                "codex-composer/codex-held-startup-0.174.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-held-startup-0.174.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-held-startup-draft-0.174.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-held-startup-draft-0.174.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-0.155.1-200x40.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-idle-0.155.1-200x40.esc"),
            ),
            (
                "codex-composer/codex-idle-0.156.1-200x40.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-idle-0.156.1-200x40.esc"),
            ),
            (
                "codex-composer/codex-idle-0.174.0-30x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-idle-0.174.0-30x30.esc"),
            ),
            (
                "codex-composer/codex-idle-0.174.0-52x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-idle-0.174.0-52x30.esc"),
            ),
            (
                "codex-composer/codex-idle-0.174.0-80x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-idle-0.174.0-80x30.esc"),
            ),
            (
                "codex-composer/codex-idle-0.174.0-88x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-idle-0.174.0-88x30.esc"),
            ),
            (
                "codex-composer/codex-idle-0.180.0-199x39.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-idle-0.180.0-199x39.esc"),
            ),
            (
                "codex-composer/codex-idle-draft-framed-0.177.4-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-draft-framed-0.177.4-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-draft-framed-0.180.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-draft-framed-0.180.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-draft-framed-persistent-0.178.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-draft-framed-persistent-0.178.0-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-draft-framed-persistent-fast-0.180.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-draft-framed-persistent-fast-0.180.0-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-fast-0.177.4-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-fast-0.177.4-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-fast-wrapped-0.177.4-80x23.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-fast-wrapped-0.177.4-80x23.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-fast-wrapped-0.180.0-80x23.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-fast-wrapped-0.180.0-80x23.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-quoting-service-wait-0.156.1-200w.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-quoting-service-wait-0.156.1-200w.esc"
                ),
            ),
            (
                "codex-composer/codex-idle-wrapped-0.180.0-80x23.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-idle-wrapped-0.180.0-80x23.esc"
                ),
            ),
            (
                "codex-composer/codex-interrupted-0.174.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-interrupted-0.174.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-queued-0.174.0-30x40.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-queued-0.174.0-30x40.esc"),
            ),
            (
                "codex-composer/codex-queued-0.174.0-80x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-queued-0.174.0-80x30.esc"),
            ),
            (
                "codex-composer/codex-reasoning-0.174.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-reasoning-0.174.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-service-wait-0.152.1-80w.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-service-wait-0.152.1-80w.esc"
                ),
            ),
            (
                "codex-composer/codex-service-wait-0.170.0-80w.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-service-wait-0.170.0-80w.esc"
                ),
            ),
            (
                "codex-composer/codex-service-wait-noretry-0.170.0-80w.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-service-wait-noretry-0.170.0-80w.esc"
                ),
            ),
            (
                "codex-composer/codex-side-focused-0.177.4-100x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-side-focused-0.177.4-100x30.esc"
                ),
            ),
            (
                "codex-composer/codex-side-main-0.177.4-100x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-side-main-0.177.4-100x30.esc"
                ),
            ),
            (
                "codex-composer/codex-sleeping-draft-framed-persistent-0.178.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-sleeping-draft-framed-persistent-0.178.0-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-sleeping-persistent-0.178.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-sleeping-persistent-0.178.0-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-starfield-216.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-starfield-216.esc"),
            ),
            (
                "codex-composer/codex-steer-0.174.0-80x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-steer-0.174.0-80x30.esc"),
            ),
            (
                "codex-composer/codex-steered-0.177.4-80x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-steered-0.177.4-80x30.esc"),
            ),
            (
                "codex-composer/codex-typed-multiline-0.174.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-typed-multiline-0.174.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-typed-short-0.174.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-typed-wrapped-0.174.0-52x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-typed-wrapped-0.174.0-52x30.esc"
                ),
            ),
            (
                "codex-composer/codex-typed-wrapped-0.174.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-typed-wrapped-0.174.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-working-0.174.0-80x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-working-0.174.0-80x30.esc"),
            ),
            (
                "codex-composer/codex-working-0.177.4-80x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-working-0.177.4-80x30.esc"),
            ),
            (
                "codex-composer/codex-working-0.178.0-80x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-working-0.178.0-80x30.esc"),
            ),
            (
                "codex-composer/codex-working-0.180.0-80x30.esc",
                "codex",
                include_str!("../../tests/fixtures/codex-composer/codex-working-0.180.0-80x30.esc"),
            ),
            (
                "codex-composer/codex-working-background-0.177.4-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-background-0.177.4-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-0.162.1-200x40.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-0.162.1-200x40.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-0.174.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-0.174.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-clipped-0.177.4-52x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-clipped-0.177.4-52x30.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-clipped-0.177.4-80x20.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-clipped-0.177.4-80x20.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-framed-0.177.4-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-framed-0.177.4-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-framed-0.177.4-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-framed-0.177.4-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-framed-0.178.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-framed-0.178.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-framed-0.180.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-framed-0.180.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-framed-persistent-0.178.0-80x30.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-framed-persistent-0.178.0-80x30.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-framed-persistent-fast-0.177.4-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-framed-persistent-fast-0.177.4-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-framed-persistent-fast-0.178.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-framed-persistent-fast-0.178.0-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-working-draft-framed-persistent-fast-0.180.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-draft-framed-persistent-fast-0.180.0-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-working-goal-0.177.4-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-goal-0.177.4-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-working-persistent-fast-0.177.4-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-persistent-fast-0.177.4-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-working-persistent-fast-0.178.0-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-persistent-fast-0.178.0-199x39.esc"
                ),
            ),
            (
                "codex-composer/codex-working-plan-0.177.4-199x39.esc",
                "codex",
                include_str!(
                    "../../tests/fixtures/codex-composer/codex-working-plan-0.177.4-199x39.esc"
                ),
            ),
        ];
        let mut out = String::new();
        for (path, bin, raw) in fixtures {
            let styled = path.ends_with(".esc");
            let text = if styled {
                visible(raw)
            } else {
                (*raw).to_owned()
            };
            let tool = ToolKind::from_binary_name(bin);
            let input = tool.adapter().input;
            let version = path
                .split(['-', '/'])
                .find(|part| {
                    part.split('.').count() == 3
                        && part
                            .split('.')
                            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                })
                .unwrap_or("");
            let unproven = classify_seat(&text, tool, &Release::Unproven);
            let proven = classify_seat(&text, tool, &Release::Current(version.to_owned()));
            out.push_str(&format!(
                "FIX {path} [{bin}] v={version}: reading_unproven={:?} reading_proven={:?} frame_proven={proven:?} recognized={} login_candidate={} composer_plain={} composer_styled={}\n",
                super::reading(Some(&text), unproven, bin),
                super::reading(Some(&text), proven, bin),
                super::recognized(&text, bin),
                crate::watchdog::login::candidate(&text, bin),
                crate::deliver::region::composer_drawn(&text, input.model, input.composed),
                if styled { format!("{}", crate::deliver::region::composer_drawn(raw, input.model, input.composed)) } else { "-".to_owned() },
            ));
        }
        panic!("PROBE2\n{out}");
    }
}
