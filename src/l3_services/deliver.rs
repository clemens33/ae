//! Pane DELIVERY, in the core.
//!
//! The dead-pane refusal, the provenance envelope, the recovery-body store, the
//! per-target lock, the busy/human-presence deferral, the bracketed paste, the
//! oversize notice with its on-screen proof, and the submit verification.

pub(crate) mod direct;
pub(crate) mod first_turn;
pub mod notice;
mod payload;
pub(crate) mod receipt;
pub mod region;
pub(crate) mod resubmit;
pub(crate) mod steer;
pub(crate) mod trust;

pub(crate) use trust::{Ask, FRAME_GAP, TrustAnswer, answer_trust};

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::harness_state::{CODEX_SERVICE_WAIT_REASON, Dictation, codex_service_wait};
use crate::inventory::ServerId;
use crate::tmux::{Key, OptionScope::Pane, Styling};
use crate::tool::{Composed, InputModel, PasteChip, ToolKind};
use crate::transport;
use crate::watchdog::{DialogKind, HumanPrompt};
use region::Occupancy;

/// How long a send waits for a busy target before abandoning —
/// `AE_SEND_DEFER_SEC`'s default.
pub const DEFAULT_DEFER: Duration = Duration::from_secs(30);

/// The first gap between two reads of a held target. A target that frees up
/// within a second or two is still met within about 0.4 s.
const DEFER_POLL: Duration = Duration::from_millis(400);

/// The longest gap between two reads of a held target.
/// A pane that stays
/// unreadable stays unreadable. A fixed [`DEFER_POLL`] made one refused
/// delivery read about 75 times in the default 30 s deferral, about 330 tmux
/// children measured in a sandbox. Doubling to this cap makes it 11 reads:
/// [`defer_gap`].
const DEFER_POLL_CAP: Duration = Duration::from_secs(4);

/// The gap after `reads` reads of a wait that starts at `first`: `first`,
/// doubled per read up to [`DEFER_POLL_CAP`], and never past `left`, the wait
/// still to run, so the last read lands on the deadline. The ONE backoff of
/// the deferral.
fn backoff(first: Duration, reads: u32, left: Duration) -> Duration {
    let doubled = 1u32.checked_shl(reads).unwrap_or(u32::MAX);
    first.saturating_mul(doubled).min(DEFER_POLL_CAP).min(left)
}

/// The gap after `reads` reads that found the target held: [`DEFER_POLL`]
/// backed off ([`backoff`]) within `left`, the deferral still to run.
fn defer_gap(reads: u32, left: Duration) -> Duration {
    backoff(DEFER_POLL, reads, left)
}

/// Delivery and request waits use a wall clock in production and a virtual
/// clock in tests.
pub(crate) trait Pace {
    /// Time spent waiting so far.
    fn waited(&self) -> Duration;
    /// Let `gap` pass.
    fn pause(&mut self, gap: Duration);
}

/// The production [`Pace`].
pub(crate) struct WallClock(pub(crate) Instant);

impl Pace for WallClock {
    fn waited(&self) -> Duration {
        self.0.elapsed()
    }

    fn pause(&mut self, gap: Duration) {
        std::thread::sleep(gap);
    }
}

/// A client's quiet period, past which it is no longer evidence of a human at
/// the pane.
pub(crate) const VIEW_GRACE: i64 = 4;

/// The pause between the paste and the Enter for a STYLE-delimited composer —
/// codex: no Enter-drop evidence there, and every send would pay the latency.
const SETTLE_STYLE_DELIMITED: Duration = Duration::from_millis(100);

/// The conservative pause: claude's border-delimited box (a 24-sample sweep
/// caught sends to IDLE panes losing the Enter) and EVERY unmodelled tool —
/// which takes the whole framed body at any size, the largest paste in the
/// product, and gets no input-box submit verification, so it takes the same
/// conservative pause.
const SETTLE_CONSERVATIVE: Duration = Duration::from_millis(300);

/// The pause between a shell line's paste and its Enter.
const SETTLE_SHELL_TEXT: Duration = Duration::from_millis(100);

/// The pause before each staged re-read after Enter.
const VERIFY_POLL: Duration = Duration::from_millis(300);

/// How many extra Enters the verification will send before giving up.
const VERIFY_RETRIES: usize = 2;

/// The pause before each notice proof attempt.
const NOTICE_POLL: Duration = Duration::from_millis(100);

/// The pause after an interrupt's cancel keys, before its message is pasted.
const INTERRUPT_SETTLE: Duration = Duration::from_millis(500);

/// How long the per-target lock is waited for.
const LOCK_WAIT: Duration = Duration::from_mins(2);

/// How a delivery may treat its target. [`Policy::DIRECT`] is every attended
/// path. [`Policy::QUEUED`] is an unattended queued attempt: it pastes only
/// into a modelled composer read empty, presses Enter once and waits
/// [`QUEUED_LOCK_WAIT`] for the target lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Whether this is an unattended queued attempt.
    pub queued: bool,
}

impl Policy {
    /// Every attended path.
    pub const DIRECT: Self = Self { queued: false };
    /// An unattended queued attempt.
    pub const QUEUED: Self = Self { queued: true };

    fn verification(self, action: &str) -> Self {
        Self {
            queued: self.queued || action == "withdraw",
        }
    }

    /// How long this policy waits for the target lock.
    const fn lock_wait(self) -> Duration {
        if self.queued {
            QUEUED_LOCK_WAIT
        } else {
            LOCK_WAIT
        }
    }
}

/// The quiet deferral a queued attempt asks for: the queue waits between
/// attempts, so one attempt waits briefly.
pub const QUEUED_DEFER: Duration = Duration::from_secs(5);

/// How long a queued attempt waits for the target lock.
pub const QUEUED_LOCK_WAIT: Duration = Duration::from_secs(5);

/// The most a submit sleeps under [`Policy::QUEUED`]: the longest settle, then
/// one [`VERIFY_POLL`] before each of its three composer reads.
pub const SUBMIT_SLEEP: Duration = SETTLE_CONSERVATIVE
    .saturating_add(VERIFY_POLL)
    .saturating_add(VERIFY_POLL)
    .saturating_add(VERIFY_POLL);
const _: () = assert!(VERIFY_RETRIES == 2, "SUBMIT_SLEEP counts three reads");

/// The stated margin of [`QUEUED_ATTEMPT_BOUND`] over the waits it sums.
pub const QUEUED_MARGIN: Duration = Duration::from_millis(3800);

/// The time a quit allows one queued attempt: the target lock, the quiet
/// deferral, the notice proof (its budget is the deferral), the submit's
/// sleeps and two journal appends, plus [`QUEUED_MARGIN`]. ae's own waits
/// only: a tmux or filesystem call has no deadline here.
pub const QUEUED_ATTEMPT_BOUND: Duration = QUEUED_LOCK_WAIT
    .saturating_add(QUEUED_DEFER)
    .saturating_add(QUEUED_DEFER)
    .saturating_add(SUBMIT_SLEEP)
    .saturating_add(crate::store::LOCK_WAIT.saturating_mul(2))
    .saturating_add(QUEUED_MARGIN);
const _: () = assert!(
    QUEUED_DEFER.as_millis() >= NOTICE_FLOOR.as_millis(),
    "the notice proof waits QUEUED_DEFER"
);

/// Which entry point is delivering, and therefore what its refusals say and
/// what it does to the pane before pasting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `send`, and the tracked requests behind it.
    Send,
    /// `interrupt`.
    Interrupt,
    /// A spawn's BRIEF, pasted into a freshly launched TUI.
    Launch,
    /// ae's own context notice ([`crate::session_notice`]), composed late
    /// through [`deliver_composed`] and marked `⟦ae:ctx⟧`.
    Context,
}

/// One delivery, fully specified.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    /// The session meta directory: where `messages/` and the reply helper live.
    pub dir: &'a Path,
    /// The server the TARGET is on, not the caller's ambient one.
    pub server: &'a ServerId,
    /// The target pane id.
    pub pane: &'a str,
    /// How the target is named in every diagnostic and in the event.
    pub logged_target: &'a str,
    /// The target's session — the notice's path grammar, and which session's
    /// meta the dead-pane guard reads.
    pub target_session: &'a str,
    /// The target pane's `@ae_slot`, or empty.
    pub pane_slot: &'a str,
    /// This session's name.
    pub own_session: &'a str,
    /// The event action the body store names the recovery file after.
    pub action: &'a str,
    /// The request id, or empty.
    pub reference: &'a str,
    /// The VERIFIED sender for the envelope.
    pub actor: &'a str,
    /// The message as composed, before framing.
    pub body: &'a str,
    /// Which entry point this is.
    pub shape: Shape,
    /// How long to wait for a busy target.
    pub defer: Duration,
    /// The COMPOSED-UI signal of the tool this delivery expects, read only by
    /// the Launch recheck under the target lock of an UNMODELLED pane.
    /// Callers of every other shape pass [`Composed::NONE`]; a modelled pane
    /// answers through its [`InputModel`] instead.
    pub composed: Composed,
}

/// A delivery that landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivered {
    /// The published recovery body — the event's `body_file`.
    pub body_file: String,
    /// Exactly what was framed and stored, which is what a pane send's event
    /// summary is of.
    pub framed: String,
    /// Whether ae verified the Enter reached the harness's input model.
    pub verification: DeliveryVerification,
}

/// How certain ae is that a pasted message submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryVerification {
    /// The input box was positively observed clear after Enter.
    Verified,
    /// Enter was sent, but ae could not prove what the pane did with it.
    Unverifiable(Unverifiable),
}

impl DeliveryVerification {
    /// The reason an auditable event record carries for an unverifiable submit.
    #[must_use]
    pub const fn unverifiable_marker(self) -> Option<&'static str> {
        match self {
            Self::Verified => None,
            Self::Unverifiable(reason) => Some(reason.event_marker()),
        }
    }
}

/// What observing a pasted message after Enter proved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitState {
    /// The input box was positively observed clear after Enter.
    Submitted,
    /// The input box was positively observed to still contain the paste.
    StillStaged,
    /// Enter was sent, but ae could not prove what the pane did with it.
    Unknown(Unverifiable),
}

/// Why a submit observation could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unverifiable {
    /// Codex accepted the submission but its rollout has no receipt yet.
    Queued,
    /// The Claude Code client of a seat in a running turn holds the message.
    /// The ledger calls it `queued` too: no transcript row names it yet.
    Held,
    /// ae has no grammar for this tool's input box.
    Unmodelled,
    /// tmux did not return a screen capture.
    CaptureUnreadable,
    /// A capture arrived, but it did not contain a readable live input box.
    PaneUnparseable,
    /// The box never cleared, but what it held was not POSITIVELY the paste —
    /// a redraw, an echo of the submitted text, or someone else's draft.
    Unconfirmed,
}

impl Unverifiable {
    pub(crate) const fn queued(self) -> bool {
        matches!(self, Self::Queued | Self::Held)
    }

    pub(crate) const fn held(self) -> bool {
        matches!(self, Self::Held)
    }

    /// Stable marker spelling for the event ledger.
    #[must_use]
    pub const fn event_marker(self) -> &'static str {
        match self {
            Self::Unmodelled => "unmodelled-input",
            Self::CaptureUnreadable => "unreadable-capture",
            Self::PaneUnparseable => "unparseable-input",
            Self::Queued | Self::Held => "queued",
            Self::Unconfirmed => "unconfirmed-input",
        }
    }
}

/// Why a delivery did not land.
#[derive(Clone, PartialEq, Eq)]
pub enum Failure {
    /// The target pane is a shell, not a running agent.
    DeadPane,
    /// The target pane's foreground is a process the process table does not
    /// show ([`PaneLiveness::Obscured`]): refused before anything was typed,
    /// and nothing proves the agent gone.
    Obscured,
    /// The under-lock pane probe could not prove a live agent (absent, or
    /// naming no pid), so NOTHING was pasted — fail closed.
    Unproven {
        /// The published recovery body, still readable.
        body_file: String,
    },
    /// The recovery body could not be published.
    Storage,
    /// The per-target lock was not acquired.
    Lock,
    /// The oversize notice could not be composed as a small pointer.
    NoticeRefused {
        /// The published recovery body, still readable.
        body_file: String,
    },
    /// The target stayed busy for the whole deferral. WHICH half held is
    /// carried, so the operator line and the audit event name it instead of
    /// guessing.
    Abandoned {
        /// What the quiet gate observed at timeout.
        held: DeferHeld,
    },
    /// The paste itself, or a message interrupt's Escape before it, failed.
    Paste {
        /// The published recovery body, still readable.
        body_file: String,
    },
    /// A [`Failure::Paste`] before `paste-buffer` ran: NOTHING was pasted.
    Unstaged { body_file: String },
    /// The pane left its composed input box between the readiness proof and the
    /// target lock; NOTHING was pasted. Death is a different failure
    /// ([`Failure::DeadPane`]) and is checked first.
    NotComposed {
        /// The published recovery body, still readable.
        body_file: String,
        /// The named dialog the refusing capture showed, if any: read from
        /// the SAME capture as the verdict, so a caller's recovery can name
        /// it without a second look.
        blocker: Option<&'static str>,
    },
    /// The paste reached the pane, but the last composer check stopped the first Enter.
    Held {
        /// Recovery body kept for the sender.
        body_file: String,
    },
    /// The submit was never confirmed.
    Unconfirmed {
        /// The published recovery body, still readable.
        body_file: String,
        /// Exactly what was framed before submit verification failed. For a
        /// notice arm, the pointer is the payload pasted on screen; this is
        /// the original framed body preserved by the recovery record.
        framed: String,
        /// Whether the failure was the notice's on-screen proof: nothing was
        /// submitted. The tracked and send recorders journal it as a
        /// `delivery-abandoned` diagnostic, an interrupt as `delivery-failed`.
        notice: bool,
    },
    /// The watchdog leaves the unproved paste in place and never resends it.
    Unproved {
        /// The published recovery body, still readable.
        body_file: String,
        /// Exactly what was framed and pasted.
        framed: String,
    },
    /// The seat was not the current one it was bound to: one `refused` audit, no key after `stage`.
    Refused { body_file: String, stage: Stage },
    /// The last liveness read before a key or a launch's result read found the
    /// agent gone ([`PaneLiveness::Dead`]), or for a spawn brief not provable
    /// ([`PaneLiveness::Unproven`]), AFTER the text reached the pane. A shell
    /// there may hold or have run part of it, so no further key was sent, no
    /// row is recorded and nothing is advised to be sent again.
    Gone {
        /// The published recovery body, still readable.
        body_file: String,
        /// What had reached the pane when the read refused: `Pasted` before the
        /// Enter, `Entered` after it.
        stage: Stage,
        /// What the read said, `Dead` or `Unproven`.
        liveness: PaneLiveness,
    },
    /// A busy steer's marker stands and its paste may have landed in the
    /// running turn: no key follows, nothing is resent, and the journal's
    /// marker, not this value, is what the line's read-back trusts.
    Steered { body_file: String },
}

/// How far a delivery got when its address was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    BeforeInput,
    Pasted,
    Entered,
}

impl Stage {
    /// The refusal line's account of the pane.
    pub(crate) const fn clause(self) -> &'static str {
        match self {
            Self::BeforeInput => "NOTHING further was typed",
            Self::Pasted => "the text was pasted but no Enter was sent",
            Self::Entered => "submission unconfirmed, no further input",
        }
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DeadPane => formatter.write_str("DeadPane"),
            Self::Obscured => formatter.write_str("Obscured"),
            Self::Unproven { body_file } => formatter
                .debug_struct("Unproven")
                .field("body_file", body_file)
                .finish(),
            Self::Storage => formatter.write_str("Storage"),
            Self::Lock => formatter.write_str("Lock"),
            Self::NoticeRefused { body_file } => formatter
                .debug_struct("NoticeRefused")
                .field("body_file", body_file)
                .finish(),
            Self::Abandoned { held } => formatter
                .debug_struct("Abandoned")
                .field("held", held)
                .finish(),
            Self::Paste { body_file } => formatter
                .debug_struct("Paste")
                .field("body_file", body_file)
                .finish(),
            Self::Unstaged { body_file } => formatter
                .debug_struct("Unstaged")
                .field("body_file", body_file)
                .finish(),
            Self::NotComposed { body_file, blocker } => formatter
                .debug_struct("NotComposed")
                .field("body_file", body_file)
                .field("blocker", blocker)
                .finish(),
            Self::Held { body_file } => formatter
                .debug_struct("Held")
                .field("body_file", body_file)
                .finish(),
            Self::Unconfirmed {
                body_file, notice, ..
            } => formatter
                .debug_struct("Unconfirmed")
                .field("body_file", body_file)
                .field("notice", notice)
                .finish(),
            Self::Unproved { body_file, .. } => formatter
                .debug_struct("Unproved")
                .field("body_file", body_file)
                .finish(),
            Self::Refused { body_file, stage } => formatter
                .debug_struct("Refused")
                .field("body_file", body_file)
                .field("stage", stage)
                .finish(),
            Self::Gone {
                body_file,
                stage,
                liveness,
            } => formatter
                .debug_struct("Gone")
                .field("body_file", body_file)
                .field("stage", stage)
                .field("liveness", liveness)
                .finish(),
            Self::Steered { body_file } => formatter
                .debug_struct("Steered")
                .field("body_file", body_file)
                .finish(),
        }
    }
}

impl Failure {
    pub(crate) fn withdrawal_cause(&self) -> String {
        match self {
            Self::Abandoned { held } => {
                let advice = match held.waitable() {
                    Some(crate::tracked::WaitClass::Draft | crate::tracked::WaitClass::Busy) => {
                        "; use interrupt if needed"
                    }
                    _ => "",
                };
                return format!("{}{}", held.halves(), advice);
            }
            Self::Lock => "target lock unavailable",
            Self::Storage => "body storage failed",
            Self::NoticeRefused { .. } => "notice too large",
            Self::DeadPane => "target stopped",
            Self::Obscured => "foreground obscured",
            Self::Unproven { .. } => "pane unreadable",
            Self::Unstaged { .. } => "buffer staging failed",
            Self::NotComposed { .. } => "composer unavailable",
            Self::Paste { .. } => "paste failed; text may remain in the composer",
            Self::Refused {
                stage: Stage::Pasted,
                ..
            }
            | Self::Held { .. }
            | Self::Gone {
                stage: Stage::Pasted,
                ..
            }
            | Self::Unconfirmed { notice: true, .. } => {
                "Enter withheld after paste; text may remain"
            }
            Self::Refused {
                stage: Stage::BeforeInput,
                ..
            } => "seat proof lost",
            _ => "submit unverified; text may remain in the composer",
        }
        .to_owned()
    }

    /// The recovery body, where one was published before the failure.
    #[must_use]
    pub fn body_file(&self) -> &str {
        match self {
            Self::DeadPane
            | Self::Obscured
            | Self::Storage
            | Self::Lock
            | Self::Abandoned { .. } => "",
            Self::NoticeRefused { body_file }
            | Self::Paste { body_file }
            | Self::Unstaged { body_file }
            | Self::NotComposed { body_file, .. }
            | Self::Unproven { body_file }
            | Self::Held { body_file }
            | Self::Unconfirmed { body_file, .. }
            | Self::Unproved { body_file, .. }
            | Self::Refused { body_file, .. }
            | Self::Gone { body_file, .. }
            | Self::Steered { body_file } => body_file,
        }
    }

    /// The named dialog a lock-time [`Failure::NotComposed`] saw in the
    /// capture that refused; `None` for every other failure.
    #[must_use]
    pub fn blocker(&self) -> Option<&'static str> {
        match self {
            Self::NotComposed { blocker, .. } => *blocker,
            _ => None,
        }
    }
}

impl crate::tracked::FailedFault for Failure {
    fn held_body(&self) -> Option<&str> {
        match self {
            Self::Held { body_file } => Some(body_file),
            _ => None,
        }
    }

    /// The relay reason this variant names: a variant whose text may have
    /// reached the input names none, so its outcome is never a refusal.
    fn fault(&self) -> crate::tracked::Fault {
        use crate::tracked::{Fault, ReasonClass};
        let class = match self {
            Self::Paste { .. }
            | Self::Unstaged { .. }
            | Self::Held { .. }
            | Self::Unproved { .. }
            | Self::Unconfirmed { notice: false, .. }
            | Self::Gone {
                stage: Stage::Entered,
                ..
            } => return Fault::Reached,
            Self::Steered { .. } => return Fault::Steered,
            Self::DeadPane => ReasonClass::TargetStopped,
            Self::Unproven { .. } | Self::Obscured => ReasonClass::PaneUnproven,
            Self::Abandoned { held } => held.class(),
            Self::Refused { .. } => ReasonClass::PaneBusy,
            Self::Storage
            | Self::Lock
            | Self::NoticeRefused { .. }
            | Self::NotComposed { .. }
            | Self::Unconfirmed { notice: true, .. }
            | Self::Gone {
                stage: Stage::BeforeInput | Stage::Pasted,
                ..
            } => ReasonClass::Delivery,
        };
        Fault::Class(class)
    }

    /// Only an outcome that typed nothing and names a state that can pass
    /// waits: a hold, a stopped agent, the target lock or a dialog.
    fn waitable(&self) -> Option<crate::tracked::WaitClass> {
        use crate::tracked::WaitClass;
        match self {
            Self::Abandoned { held } => held.waitable(),
            Self::DeadPane => Some(WaitClass::NotRunning),
            Self::Obscured => Some(WaitClass::Unreadable),
            Self::Lock => Some(WaitClass::Lock),
            Self::NotComposed { .. } => Some(WaitClass::Dialog),
            Self::Unproven { .. }
            | Self::Storage
            | Self::NoticeRefused { .. }
            | Self::Paste { .. }
            | Self::Unstaged { .. }
            | Self::Unconfirmed { .. }
            | Self::Held { .. }
            | Self::Unproved { .. }
            | Self::Refused { .. }
            | Self::Gone { .. }
            | Self::Steered { .. } => None,
        }
    }

    fn refused_at(&self) -> Option<Stage> {
        match self {
            Self::Refused { stage, .. } => Some(*stage),
            _ => None,
        }
    }

    fn may_have_reached(&self) -> Option<Stage> {
        match self {
            Self::Unconfirmed { .. } => Some(Stage::Entered),
            Self::Paste { .. } => Some(Stage::Pasted),
            Self::Storage
            | Self::Unstaged { .. }
            | Self::NoticeRefused { .. }
            | Self::Abandoned {
                held: DeferHeld::HumanPrompt,
            } => Some(Stage::BeforeInput),
            _ => None,
        }
    }
}

/// Deliver `request` to its pane.
///
/// # Errors
///
/// Only a failure to write `err`. A refused or unconfirmed delivery is the
/// `Ok(Err(_))` arm, because it is an outcome rather than an I/O fault.
pub fn deliver(
    request: &Request<'_>,
    err: &mut impl Write,
) -> io::Result<Result<Delivered, Failure>> {
    deliver_checked(request, None, false, err)
}

/// Deliver `request` as an unattended queued attempt ([`Policy::QUEUED`]),
/// with no address guard.
///
/// # Errors
///
/// Only a failure to write `err`, as [`deliver`].
pub fn deliver_queued(
    request: &Request<'_>,
    err: &mut impl Write,
) -> io::Result<Result<Delivered, Failure>> {
    deliver_with(request, None, false, Policy::QUEUED, err)
}

/// What one read of a queued attempt's seat saw before anything is stored,
/// locked or typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Readiness {
    /// The quiet gate passes now.
    Ready,
    /// The quiet gate holds.
    Held(DeferHeld),
    /// The agent is gone from its pane.
    Dead,
    /// The pane's foreground is a process the process table does not show:
    /// nothing is typed until ae can see what runs there.
    Obscured,
    /// ae cannot read this tool's input box: the delivery decides.
    Unmodelled,
}

/// Whether ae can read `request`'s target input box: a recorded or running
/// tool with a modelled composer.
pub(crate) fn modelled(request: &Request<'_>) -> bool {
    let probe = transport::observe_pane_probe(request.server, request.pane).unwrap_or_default();
    target_input(request, &probe.command).0.model.is_modelled()
}

/// One read of `request`'s pane as the quiet gate takes it: the pane's
/// liveness, then the human-only prompt, the voice and the composer halves.
pub(crate) fn ready_now(request: &Request<'_>) -> Readiness {
    let probe = transport::observe_pane_probe(request.server, request.pane).unwrap_or_default();
    let (input, tool) = target_input(request, &probe.command);
    match pre_input_refusal(pane_liveness_at(
        &target_meta_dir(request),
        request.pane_slot,
        &probe,
    )) {
        Some(LivenessRefusal::Dead) => return Readiness::Dead,
        Some(LivenessRefusal::Obscured | LivenessRefusal::Unproven) => {
            return Readiness::Obscured;
        }
        None => {}
    }
    if !input.model.is_modelled() {
        return Readiness::Unmodelled;
    }
    let gate = VoiceGate::of(&target_meta_dir(request), request.pane_slot, tool);
    if let Some(snapshot) = quiet_held(request, (input.model, tool), gate) {
        return Readiness::Held(snapshot.reported_hold());
    }
    // A running turn holds a waiting line too: a queued attempt never pastes
    // into one.
    let frame = transport::capture_screen(request.server, request.pane, Styling::Escapes);
    let running = tool.zip(frame).is_some_and(|(tool, frame)| {
        crate::harness_state::classify(&printed_rows(&frame), tool).is_busy()
    });
    if running {
        Readiness::Held(DeferHeld::TurnRunning)
    } else {
        Readiness::Ready
    }
}

/// One-shot notices consume their reservation on paste. Even a person
/// clearing a held draft cannot make the same notice due again.
pub(crate) fn notice_spent(result: &io::Result<Result<Delivered, Failure>>) -> bool {
    matches!(
        result,
        Ok(Ok(_) | Err(Failure::Unconfirmed { notice: false, .. } | Failure::Held { .. }))
    )
}

/// Admitted helper delivery; `locked` means reply owns the lock through its
/// journal close. Ordinary product/owner delivery retains the original entry.
/// A guard that proves a queued ask's bound seat runs the delivery under
/// [`Policy::QUEUED`], and one that carries a steering steers the running turn
/// of that seat ([`steer`]) once the ordinary queued gates passed.
pub(crate) fn deliver_checked(
    request: &Request<'_>,
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    locked: bool,
    err: &mut impl Write,
) -> io::Result<Result<Delivered, Failure>> {
    let policy = if guard.is_some_and(crate::tracked::AddressGuard::queued) {
        Policy::QUEUED
    } else {
        Policy::DIRECT
    };
    deliver_with(request, guard, locked, policy, err)
}

/// The refusals before anything is stored, locked or typed. A pane whose agent
/// has DIED and dropped to a shell always refuses: a stray Enter would EXECUTE
/// the message as a shell command. Under [`Policy::QUEUED`], so does every
/// shape but a message, since only a message passes both composer gates, and
/// a tool whose composer ae cannot read empty.
fn unstored_refusal(
    request: &Request<'_>,
    (probe, input): (&crate::tmux::ObservedPaneProbe, &TargetInput),
    policy: Policy,
    err: &mut impl Write,
) -> io::Result<Option<Failure>> {
    if policy.queued && request.shape != Shape::Send {
        writeln!(
            err,
            "ae: {} to {} REFUSED — a queued delivery carries only a message; nothing was pasted.",
            request.action, request.logged_target
        )?;
        return Ok(Some(refused("", Stage::BeforeInput)));
    }
    if let Some(refusal) = pre_input_refusal(pane_liveness_at(
        &target_meta_dir(request),
        request.pane_slot,
        probe,
    )) {
        return Ok(Some(pre_input_failure(request, refusal, "", err)?));
    }
    if policy.queued && !input.model.is_modelled() {
        writeln!(
            err,
            "ae: {} to {} ABANDONED — the target ({}) has no readable input box; a queued message is pasted only into a composer read empty.",
            request.action, request.logged_target, input.diagnostic
        )?;
        return Ok(Some(Failure::Abandoned {
            held: DeferHeld::Unmodelled,
        }));
    }
    Ok(None)
}

/// Publish the exact recoverable pane text BEFORE locking or submitting it,
/// then take the target lock for `policy`'s wait unless the caller holds it
/// (`locked`). Answers the body file and the lock taken here.
fn store_and_lock(
    request: &Request<'_>,
    framed: &str,
    locked: bool,
    policy: Policy,
    err: &mut impl Write,
) -> io::Result<Result<(String, Option<std::fs::File>), Failure>> {
    let body_file = match store_body(request.dir, request.reference, request.action, framed) {
        Ok(path) => path.display().to_string(),
        Err(why) => {
            writeln!(err, "ae: message body storage failed: {why}")?;
            return Ok(Err(Failure::Storage));
        }
    };
    if locked {
        return Ok(Ok((body_file, None)));
    }
    let wait = if request.action == "withdraw" {
        Duration::ZERO
    } else {
        policy.lock_wait()
    };
    Ok(target_lock_within(request, wait, err)?
        .map(|held| (body_file, Some(held)))
        .ok_or(Failure::Lock))
}

/// The target lock a delivery holds until it returns: `held`, unless its
/// guard's tracked opening keeps it ([`crate::tracked::AddressGuard::keep_lock`]).
fn held_until_return(
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    held: Option<std::fs::File>,
) -> Option<std::fs::File> {
    match guard {
        Some(guard) => guard.keep_lock(held),
        None => held,
    }
}

/// Only regular agent turns are eligible. Steers and unattended retries
/// already have their own delivery contract.
fn queue_candidate(
    request: &Request<'_>,
    policy: Policy,
    tool: Option<ToolKind>,
    mode: &notice::Mode,
    guard: Option<&crate::tracked::AddressGuard<'_>>,
) -> bool {
    !policy.queued
        && direct(request)
        && (tool == Some(ToolKind::queued()) || tool == Some(ToolKind::carrier()))
        && matches!(mode, notice::Mode::Direct)
        && guard
            .and_then(crate::tracked::AddressGuard::steering)
            .is_none()
}

/// A separate read of the composer could belong to the next, idle turn.
/// A service wait also counts as busy elsewhere, but cannot take input here.
fn running_codex(request: &Request<'_>, (model, tool): (InputModel, Option<ToolKind>)) -> bool {
    let codex = ToolKind::queued();
    if tool != Some(codex) || model != codex.input_model() {
        return false;
    }
    let Some(frame) = transport::capture_screen(request.server, request.pane, Styling::Escapes)
    else {
        return false;
    };
    !frame.contains(char::REPLACEMENT_CHARACTER)
        && !history_search(&frame, model)
        && matches!(
            single_frame_prompt(tool, Some(&frame)),
            PromptRead::NoKnownPrompt
        )
        && region::occupancy(&frame, model) == Occupancy::Idle
        && crate::harness_state::classify(&printed_rows(&frame), codex)
            == crate::harness_state::HarnessState::Busy
}

/// Whether the Claude seat runs a turn now, by the screen a person reads: a
/// spinner or the offer to interrupt, and no question that waits for the person.
/// A draft or a queued line in the box does not hide the turn. A dictation
/// reads as busy while no turn runs, so a screen with one proves nothing.
fn running_claude(request: &Request<'_>) -> bool {
    let tool = ToolKind::carrier();
    transport::capture_screen(request.server, request.pane, Styling::Escapes).is_some_and(|frame| {
        let rows = printed_rows(&frame);
        !frame.contains(char::REPLACEMENT_CHARACTER)
            && matches!(
                single_frame_prompt(Some(tool), Some(&frame)),
                PromptRead::NoKnownPrompt
            )
            && !crate::harness_state::dictation(&rows, tool).active()
            && crate::harness_state::running_turn(&rows, tool.as_str())
    })
}

fn queue_result(
    (request, began): (&Request<'_>, &receipt::SeatStart),
    result: Result<DeliveryVerification, &'static str>,
    body_file: String,
    framed: String,
    err: &mut impl Write,
) -> io::Result<Result<Delivered, Failure>> {
    match result {
        Ok(verification) => {
            if verification == DeliveryVerification::Unverifiable(Unverifiable::Queued) {
                name_what_waits(request, began, err);
            }
            Ok(Ok(Delivered {
                body_file,
                framed,
                verification,
            }))
        }
        Err(reason) => {
            writeln!(err, "ae: not delivered: {reason}")?;
            Ok(Err(refused(&body_file, Stage::BeforeInput)))
        }
    }
}

/// A queued message waits behind the target's screen. Only a dialog ae knows
/// is named, in ae's own words; anything else but the input box gets one line
/// with no pane text. The grammar is that of the start the message went to,
/// and that start must still hold. A write that fails changes nothing.
fn name_what_waits(request: &Request<'_>, began: &receipt::SeatStart, err: &mut impl Write) {
    let (server, pane, kind) = (request.server, request.pane, began.tool);
    let Some(capture) = transport::capture_screen(server, pane, Styling::Escapes) else {
        return;
    };
    let input = kind.adapter().input;
    let drawn = claude_composer_drawn(kind, &capture)
        || region::composer_drawn(&capture, input.model, input.composed);
    let what = match blocker_on(server, pane, kind, &capture) {
        Some(PaneBlocker::Named(dialog)) => {
            format!("{dialog} is open in the pane now. Close it in that pane.")
        }
        Some(blocker @ PaneBlocker::Human(_)) => format!("{}.", blocker.clause()),
        Some(PaneBlocker::Startup(dialog, _)) => {
            format!("{} — {}.", dialog.label(), dialog.action())
        }
        _ if drawn => return,
        _ => format!("ae does not see its input box. Look at pane {pane}."),
    };
    let dir = target_meta_dir(request);
    let now = receipt::look(receipt::Seat::of(request, &dir)).ok();
    if now.as_ref() != Some(began) {
        return;
    }
    let to = request.logged_target;
    let _ = writeln!(
        err,
        "ae: {to} (pane {pane}): delivery is not confirmed; {what}"
    );
}

/// [`deliver_checked`] under `policy`.
fn deliver_with(
    request: &Request<'_>,
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    locked: bool,
    policy: Policy,
    err: &mut impl Write,
) -> io::Result<Result<Delivered, Failure>> {
    let probe = transport::observe_pane_probe(request.server, request.pane).unwrap_or_default();
    let (input, tool) = policy_input(request, &probe.command, policy);
    if let Some(failure) = unstored_refusal(request, (&probe, &input), policy, err)? {
        return Ok(Err(failure));
    }
    let framed = frame(request);
    // The target lock, when taken here, is held until the delivery ends, or
    // by a tracked opening's fence from here on, whatever returns below.
    let (body_file, held) = match store_and_lock(request, &framed, locked, policy, err)? {
        Ok(stored) => stored,
        Err(failure) => return Ok(Err(failure)),
    };
    let _held_lock = held_until_return(guard, held);
    if !address_check(guard, err)? {
        return Ok(Err(refused(&body_file, Stage::BeforeInput)));
    }
    // The recording gate, read from the record under the send lock and after
    // the address re-proof: until the lock is held, a replacement start in
    // the same pane can change the voice proof a gate read earlier saw.
    let gate = VoiceGate::of(&target_meta_dir(request), request.pane_slot, tool);
    let mode = match notice_mode(request, input.model, &body_file, &framed, err)? {
        Ok(mode) => mode,
        Err(failure) => return Ok(Err(failure)),
    };
    if queue_candidate(request, policy, tool, &mode, guard)
        && let Some((result, began)) = direct::attempt(request, &framed, (input.model, tool))
    {
        return queue_result((request, &began), result, body_file, framed, err);
    }
    if let Err(failure) = quiet_or_abandoned(request, (input.model, tool), guard, &body_file, err)?
    {
        return Ok(Err(failure));
    }
    // Every other shape reads for a human-only prompt BEFORE its first key.
    if matches!(request.shape, Shape::Interrupt | Shape::Launch) {
        if let Some(held) = direct::child(request, tool) {
            writeln!(err, "ae: {} ABANDONED — {}.", request.action, held.halves())?;
            return Ok(Err(Failure::Abandoned { held }));
        }
        let (_, read) = prompt_hold(request.server, request.pane, InputModel::Unmodelled, tool);
        if let Some(held) = prompt_refusal(request, false, &read, &body_file, err)? {
            return Ok(Err(Failure::Abandoned { held }));
        }
    }
    if let Err(failure) = launch_recheck(request, input, &body_file, err)? {
        return Ok(Err(failure));
    }
    // The steer its guard carries forks after the read-only gates and before
    // any key.
    if let Some(steering) = guard.and_then(crate::tracked::AddressGuard::steering) {
        let guard = guard.filter(|_| matches!(mode, notice::Mode::Direct));
        return steer::submit(request, guard, steering, &body_file, &framed, gate, err);
    }
    // The seat as it stands before the paste, for the receipt an unconfirmed
    // submit leaves.
    let seen = receipt::before(request, input.model.is_modelled());
    if !address_check(guard, err)? {
        return Ok(Err(refused(&body_file, Stage::BeforeInput)));
    }
    // Safe now: cancel, then paste — all by `-t` target, never by selection.
    let _ = transport::send_key(request.server, request.pane, Key::CancelCopyMode);
    if request.shape == Shape::Interrupt
        && let Err(failure) =
            escape_then_reread(request, (tool, gate, input.model), &body_file, err)?
    {
        return Ok(Err(failure));
    }
    if !address_check(guard, err)? {
        return Ok(Err(refused(&body_file, Stage::BeforeInput)));
    }
    match submit(
        request,
        (input, tool),
        &mode,
        &body_file,
        &framed,
        guard,
        (gate, policy),
        err,
    )? {
        Ok(verification) => {
            if let Some(failure) = launch_result(request, guard, &body_file, err)? {
                return Ok(Err(failure));
            }
            Ok(Ok(Delivered {
                body_file,
                framed,
                verification,
            }))
        }
        // Held or dead before the paste, or gone after it: its own line says what.
        Err(
            failure @ (Failure::Abandoned { .. }
            | Failure::DeadPane
            | Failure::Obscured
            | Failure::Unproven { .. }
            | Failure::Held { .. }
            | Failure::Gone { .. }),
        ) => Ok(Err(failure)),
        Err(failure) => {
            // The submit's own line said WHICH step failed; this one names the
            // delivery and where its body is.
            writeln!(err, "{}", unconfirmed_line(request, &body_file))?;
            if matches!(failure, Failure::Unconfirmed { .. }) {
                receipt::leave(request, seen.as_ref(), &mode, (&body_file, &framed), err)?;
            }
            Ok(Err(failure))
        }
    }
}

/// The notice `request` goes in for `model`, its body stored at `body_file`:
/// one that cannot be composed refuses, the body kept.
fn notice_mode(
    request: &Request<'_>,
    model: InputModel,
    body_file: &str,
    framed: &str,
    err: &mut impl Write,
) -> io::Result<Result<notice::Mode, Failure>> {
    let prepared = notice::prepare(
        model,
        request.action,
        request.reference,
        envelope_actor(request),
        request.target_session,
        request.own_session,
        Path::new(body_file),
        framed.len() as u64,
        request.dir,
    );
    let Ok(mode) = prepared else {
        writeln!(
            err,
            "ae: oversized {} notice could not be composed; body preserved at {body_file}. Nothing was submitted.",
            request.action
        )?;
        return Ok(Err(Failure::NoticeRefused {
            body_file: body_file.to_owned(),
        }));
    };
    Ok(Ok(mode))
}

fn address_check(
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    err: &mut impl Write,
) -> io::Result<bool> {
    guard.map_or(Ok(true), |guard| guard.check(err))
}

/// The failure a refused address check leaves: its line and audit are written.
pub(crate) fn refused(body_file: &str, stage: Stage) -> Failure {
    Failure::Refused {
        body_file: body_file.to_owned(),
        stage,
    }
}

const UNCONFIRMED_INTERRUPT: &str =
    " Look at the pane first; re-send only if the text is not there.";

/// The line naming an unconfirmed delivery and where its body is.
fn unconfirmed_line(request: &Request<'_>, body_file: &str) -> String {
    let (what, next) = match request.shape {
        Shape::Send => ("send", ""),
        Shape::Interrupt => ("interrupt message", UNCONFIRMED_INTERRUPT),
        Shape::Launch => ("spawn brief", ""),
        Shape::Context => ("notice", ""),
    };
    format!(
        "ae: {what} to {} UNCONFIRMED — submit not verified; body preserved at {body_file}.{next}",
        request.logged_target
    )
}

/// How one attempt ended, from the delivery's own typed receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComposedReceipt {
    /// Submitted and the input box was seen clear after Enter.
    Landed,
    /// Refused before anything was pasted.
    BeforeSubmit,
    /// The paste may have reached the pane.
    Unconfirmed,
}

impl ComposedReceipt {
    pub(crate) fn of(delivery: Option<&Result<Delivered, Failure>>) -> Self {
        match delivery {
            Some(Ok(delivered)) if delivered.verification == DeliveryVerification::Verified => {
                Self::Landed
            }
            // The composed leg returns nothing when the pane was dead, its
            // lock was held or it stayed busy: nothing was pasted.
            None
            | Some(Err(
                Failure::DeadPane
                | Failure::Obscured
                | Failure::Unproven { .. }
                | Failure::Storage
                | Failure::Lock
                | Failure::NoticeRefused { .. }
                | Failure::Abandoned { .. }
                | Failure::NotComposed { .. }
                | Failure::Refused {
                    stage: Stage::BeforeInput,
                    ..
                },
            )) => Self::BeforeSubmit,
            // An unverifiable submit, a failed paste, a notice whose pointer
            // was pasted and a refusal after input all may have left text.
            Some(_) => Self::Unconfirmed,
        }
    }
}

/// Deliver a [`Shape::Context`] body composed LATE, under the target lock and
/// past the quiet gate's prompt read, so the text is the newest `compose` can
/// see. The lock is tried WITHOUT waiting. `None`: nothing composed or typed —
/// a refusal before `compose` ran (its line on `err`), or `compose` declined.
/// [`deliver`] keeps its own order (body stored before the lock).
///
/// # Errors
///
/// Only a failure to write `err`.
pub fn deliver_composed(
    request: &Request<'_>,
    compose: impl FnOnce() -> Option<String>,
    err: &mut impl Write,
) -> io::Result<Option<Result<Delivered, Failure>>> {
    deliver_composed_checked(request, None, compose, err)
}

/// [`deliver_composed`] bound to `guard`, the seat its caller judged, re-proven
/// at the quiet gate, the paste and every Enter.
pub(crate) fn deliver_composed_checked(
    request: &Request<'_>,
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    compose: impl FnOnce() -> Option<String>,
    err: &mut impl Write,
) -> io::Result<Option<Result<Delivered, Failure>>> {
    deliver_composed_waiting(request, guard, Duration::ZERO, compose, err)
}

/// As [`deliver_composed_checked`], with a bounded wait for the pane lock before any input.
pub(crate) fn deliver_composed_waiting(
    request: &Request<'_>,
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    lock_wait: Duration,
    compose: impl FnOnce() -> Option<String>,
    err: &mut impl Write,
) -> io::Result<Option<Result<Delivered, Failure>>> {
    let probe = transport::observe_pane_probe(request.server, request.pane).unwrap_or_default();
    let (input, tool) = target_input(request, &probe.command);
    match pre_input_refusal(pane_liveness_at(
        &target_meta_dir(request),
        request.pane_slot,
        &probe,
    )) {
        Some(LivenessRefusal::Dead) => {
            writeln!(err, "{}", dead_pane_line(request))?;
            return Ok(None);
        }
        Some(LivenessRefusal::Obscured | LivenessRefusal::Unproven) => {
            writeln!(err, "{}", obscured_pane_line(request))?;
            return Ok(None);
        }
        None => {}
    }
    let Some(_held) = lock_target(request.dir, request.pane, lock_wait) else {
        let target = request.logged_target;
        writeln!(
            err,
            "ae: notice to {target} skipped — the target lock is held."
        )?;
        return Ok(None);
    };
    // Read under the lock, as `deliver_checked` reads it.
    let gate = VoiceGate::of(&target_meta_dir(request), request.pane_slot, tool);
    if quiet_or_abandoned(request, (input.model, tool), guard, "", err)?.is_err() {
        return Ok(None);
    }
    let Some(body) = compose() else {
        return Ok(None);
    };
    let request = Request {
        body: &body,
        ..request.clone()
    };
    let framed = frame(&request);
    let body_file = match store_body(request.dir, request.reference, request.action, &framed) {
        Ok(path) => path.display().to_string(),
        Err(why) => {
            writeln!(err, "ae: message body storage failed: {why}")?;
            return Ok(Some(Err(Failure::Storage)));
        }
    };
    let Ok(mode) = notice::prepare(
        input.model,
        request.action,
        request.reference,
        envelope_actor(&request),
        request.target_session,
        request.own_session,
        Path::new(&body_file),
        framed.len() as u64,
        request.dir,
    ) else {
        return Ok(Some(Err(Failure::NoticeRefused { body_file })));
    };
    if !address_check(guard, err)? {
        return Ok(Some(Err(refused(&body_file, Stage::BeforeInput))));
    }
    let _ = transport::send_key(request.server, request.pane, Key::CancelCopyMode);
    let seen = receipt::before(&request, input.model.is_modelled());
    let submitted = submit(
        &request,
        (input, tool),
        &mode,
        &body_file,
        &framed,
        guard,
        (gate, Policy::DIRECT),
        err,
    )?;
    if matches!(submitted, Err(Failure::Unconfirmed { .. })) {
        receipt::leave(&request, seen.as_ref(), &mode, (&body_file, &framed), err)?;
    }
    if matches!(submitted, Err(Failure::Unconfirmed { notice: false, .. })) {
        writeln!(err, "{}", unconfirmed_line(&request, &body_file))?;
    }
    Ok(Some(submitted.map(|verification| Delivered {
        body_file,
        framed,
        verification,
    })))
}

/// A message interrupt's Escape, then the read it may uncover. A refused
/// Escape fails like a paste: nothing more is typed.
fn escape_then_reread(
    request: &Request<'_>,
    (tool, gate, model): (Option<ToolKind>, VoiceGate, InputModel),
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Result<(), Failure>> {
    // Escape would end a dictation: a fresh read holds it first.
    if let Some(state) = gate.holds(request.server, request.pane) {
        let held = DeferHeld::of_voice(state);
        writeln!(
            err,
            "ae: {} to {} ABANDONED — {}; no Escape was sent and nothing was pasted. Body preserved at {body_file}. Re-send.",
            request.action,
            request.logged_target,
            held.describe()
        )?;
        return Ok(Err(Failure::Abandoned { held }));
    }
    if !transport::send_key(request.server, request.pane, Key::Escape) {
        writeln!(
            err,
            "ae: {} to {} FAILED — tmux did not confirm the Escape; nothing was pasted. Body preserved at {body_file}. Re-send.",
            request.action, request.logged_target
        )?;
        return Ok(Err(Failure::Paste {
            body_file: body_file.to_owned(),
        }));
    }
    std::thread::sleep(INTERRUPT_SETTLE);
    // Read AGAIN: the Escape may have uncovered one. Nothing is pasted then.
    let (_, read) = prompt_hold(request.server, request.pane, InputModel::Unmodelled, tool);
    if let Some(held) = prompt_refusal(request, true, &read, body_file, err)? {
        return Ok(Err(Failure::Abandoned { held }));
    }
    chip_gate(request, (model, tool), body_file, err)
}

/// What an unbindable caller's envelope says.
pub const UNVERIFIED: &str = "unverified";

/// The message as it reaches the pane. Every ae-originated turn is marked on
/// its first line by [`crate::provenance`], with the verb that names its own
/// authority.
fn frame(request: &Request<'_>) -> String {
    let actor = envelope_actor(request);
    match request.shape {
        Shape::Send => framed_send(actor, request.body),
        Shape::Interrupt => {
            crate::provenance::first_line(&crate::provenance::interrupt(actor), request.body)
        }
        Shape::Launch => {
            crate::provenance::first_line(&crate::provenance::brief(actor), request.body)
        }
        Shape::Context => crate::provenance::first_line(&crate::provenance::ctx(), request.body),
    }
}

/// A [`Shape::Send`] turn from `actor` as it reaches the pane: what a caller
/// that must refuse rather than fall back to a recovery notice measures
/// against [`notice::LIMIT`] before it commits to anything.
pub(crate) fn framed_send(actor: &str, body: &str) -> String {
    crate::provenance::first_line(&crate::provenance::peer(actor), body)
}

/// The name the envelope and the notice head carry — the verified sender, or
/// [`UNVERIFIED`].
fn envelope_actor<'a>(request: &'a Request<'_>) -> &'a str {
    if request.actor.is_empty() {
        UNVERIFIED
    } else {
        request.actor
    }
}

/// The line a delivery refused before anything was typed prints for a pane
/// whose foreground the process table does not show.
pub(crate) fn obscured_pane_line(request: &Request<'_>) -> String {
    let what = match request.shape {
        Shape::Send => "send to",
        Shape::Interrupt => "interrupt of",
        Shape::Launch => "brief for",
        Shape::Context => "notice to",
    };
    format!(
        "ae: {what} {} REFUSED — the pane's foreground is a process the process table does not show, so it could not be proven a live agent. Nothing pasted; inspect the seat first.",
        request.logged_target
    )
}

/// The refusal line for this entry point.
pub(crate) fn dead_pane_line(request: &Request<'_>) -> String {
    let mut line = match request.shape {
        Shape::Send => format!(
            "ae: send to {} REFUSED — target pane is a shell, not a running agent (the agent process is gone). Nothing pasted; a stray Enter would EXECUTE the message as a shell command. Re-launch the agent, then re-send.",
            request.logged_target
        ),
        Shape::Interrupt => format!(
            "ae: interrupt of {} REFUSED — target pane is a shell, not a running agent; a stray Enter would EXECUTE the message as a shell command. Re-launch the agent, then re-send.",
            request.logged_target
        ),
        Shape::Launch => format!(
            "ae: brief for {} REFUSED — the pane is a shell, not a running agent (the launch did not take). Nothing pasted; a stray Enter would EXECUTE the brief as a shell command.",
            request.logged_target
        ),
        Shape::Context => format!(
            "ae: notice to {} skipped — target pane is a shell, not a running agent. Nothing pasted.",
            request.logged_target
        ),
    };
    if matches!(
        (request.shape, request.action),
        (Shape::Send, "send") | (Shape::Interrupt, "interrupt")
    ) && let Some(command) = crate::tracked::relaunch_hint(
        request.dir,
        request.target_session,
        request.server,
        request.pane,
        request.pane_slot,
        request.logged_target,
    ) {
        line.push_str(" Run ");
        line.push_str(&command);
    }
    line
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TargetInput {
    model: InputModel,
    diagnostic: &'static str,
    /// The tool whose running turn refuses this delivery at the last read
    /// before the paste of an overview, a limit probe or a queued attempt.
    turn: Option<ToolKind>,
    /// The chip the target folds a long paste into.
    chip: PasteChip,
}

/// [`target_input`] under `policy`: a queued attempt also reads for a
/// running turn at the last read before its paste.
fn policy_input(
    request: &Request<'_>,
    command: &str,
    policy: Policy,
) -> (TargetInput, Option<ToolKind>) {
    let (mut input, tool) = target_input(request, command);
    // A queued attempt never pastes into a running turn: its line waits for
    // the turn to end, read once more right before the paste.
    if policy.queued {
        input.turn = input.turn.or(tool);
    }
    (input, tool)
}

/// The input-box grammar this pane draws — `ae_target_tool` — and the tool
/// whose measured prompts [`prompt_hold`] reads: the RECORDED one whenever a
/// binary is recorded, row or none, so a live command never lends a seat
/// another tool's prompt policy; the live command only where none is.
fn target_input(request: &Request<'_>, command: &str) -> (TargetInput, Option<ToolKind>) {
    let recorded = recorded_binary(&target_meta_dir(request), request.pane_slot);
    let tool = tool_named(&recorded, command);
    let input = TargetInput {
        turn: tool.filter(|_| carries_overview(request.action, request.body)),
        ..choose_input(&recorded, command)
    };
    (input, tool)
}

/// A running turn blocks an overview, a prompt to read it with `ae brief` and the cap notice.
fn carries_overview(action: &str, body: &str) -> bool {
    action == crate::watchdog::SWEEP_NUDGE_ACTION
        || action == crate::watchdog::LIMIT_PROBE_ACTION
        || action == crate::watchdog::API_RETRY_ACTION
        || action == crate::session::chatasks::TOLD
        || (action == crate::watchdog::AUTO_RESEAT_NOTICE_ACTION
            && body.contains(crate::watchdog::OVERVIEW_TRAILER))
}

/// The request alone decides. Overviews, API retries, limit probes and the orchestrator's
/// reseat notice (identified by its launch token) need the whole payload
/// alone before each Enter. None drains a leftover chip.
fn proves_payload(request: &Request<'_>) -> bool {
    match request.action {
        crate::watchdog::SWEEP_NUDGE_ACTION
        | crate::watchdog::LIMIT_PROBE_ACTION
        | crate::watchdog::API_RETRY_ACTION => true,
        crate::watchdog::AUTO_RESEAT_NOTICE_ACTION => {
            crate::archive::is_canonical_uuid(request.reference)
        }
        _ => false,
    }
}

/// The tool a delivery names: the recorded binary, else the live command.
fn tool_named(recorded: &str, command: &str) -> Option<ToolKind> {
    match recorded {
        "" => ToolKind::from_known_binary_name(command),
        named => ToolKind::from_known_binary_name(named),
    }
}

/// The tool a delivery to `slot`'s `pane` in the session `meta_dir` records
/// would read, the pane probed now.
pub(crate) fn seat_tool(
    server: &ServerId,
    meta_dir: &Path,
    pane: &str,
    slot: &str,
) -> Option<ToolKind> {
    let probe = transport::observe_pane_probe(server, pane).unwrap_or_default();
    tool_named(&recorded_binary(meta_dir, slot), &probe.command)
}

/// The prompt tool of the pane `request` names, read fresh.
pub(crate) fn prompt_tool(request: &Request<'_>) -> Option<ToolKind> {
    let probe = transport::observe_pane_probe(request.server, request.pane).unwrap_or_default();
    target_input(request, &probe.command).1
}

/// The send lock a launch turn takes once its pane is ready, waiting as long
/// as [`target_lock`] does.
pub(crate) fn launch_lock(dir: &Path, pane: &str) -> Option<std::fs::File> {
    lock_target(dir, pane, LOCK_WAIT)
}

/// The recording gate of `request`'s target pane, run by `tool`.
pub(crate) fn voice_gate(request: &Request<'_>, tool: Option<ToolKind>) -> VoiceGate {
    VoiceGate::of(&target_meta_dir(request), request.pane_slot, tool)
}

fn choose_input(recorded: &str, command: &str) -> TargetInput {
    let recorded = ToolKind::from_binary_name(recorded).adapter();
    let adapter = if recorded.input.model.is_modelled() {
        recorded
    } else {
        ToolKind::from_binary_name(command).adapter()
    };
    TargetInput {
        model: adapter.input.model,
        diagnostic: if adapter.input.model.is_modelled() {
            adapter.name
        } else {
            "other"
        },
        turn: None,
        chip: adapter.input.paste_chip,
    }
}

/// `agent_bin.<slot>` out of the meta in `dir`, or empty.
pub(crate) fn recorded_binary(dir: &Path, slot: &str) -> String {
    if slot.is_empty() {
        return String::new();
    }
    let Ok(bytes) = crate::meta::read_bytes(dir) else {
        return String::new();
    };
    crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes))
        .roster()
        .iter()
        .find(|entry| entry.slot == slot)
        .and_then(|entry| entry.binary.clone())
        .unwrap_or_default()
}

fn native_leader(tool: ToolKind, name: &str, command: &str) -> bool {
    crate::procs::name_matches(name, tool.as_str())
        && (crate::procs::name_matches(command, tool.as_str())
            || (tool.foreground_may_be_version() && crate::toolversion::is_release(command)))
}

/// ps flattens argv. Reject a relative tail that could extend the script path,
/// except for the exact subcommand and session of a flagless Codex resume.
fn immediate_script(args: &str, name: &str, tool: ToolKind) -> bool {
    let mut words = args.split_ascii_whitespace();
    if words.next().and_then(|exe| exe.rsplit('/').next()) != Some(name) {
        return false;
    }
    let Some(script) = words.next() else {
        return false;
    };
    script.starts_with('/')
        && !script.contains(['\\', '"', '\''])
        && crate::procs::name_matches(script, tool.as_str())
        && match words.next() {
            Some(word) if !word.starts_with(['-', '/']) => {
                name == "node"
                    && matches!(tool.adapter().resume.form,
                        crate::tool::ResumeForm::Subcommand { command, .. } if command == word)
                    && words.next().is_some_and(|id| !id.starts_with(['-', '/']))
            }
            _ => true,
        }
}

/// Only a live foreground group leader can corroborate a seat. A child in
/// the background cannot lend its name to an editor holding the terminal.
pub(crate) fn seat_process(server: &ServerId, pane: &str, bin: &str) -> Option<(u32, u32)> {
    use crate::procs::{self, Lineage, Observed, PsArgv};
    let probe = transport::observe_pane_probe(server, pane)?;
    let root = probe.pid?;
    let ps = |args| transport::run_ps_observed(&args).and_then(|(ok, text)| ok.then_some(text));
    let group = ps(PsArgv::foreground_of(root))?;
    let front = procs::foreign_foreground(&group).unwrap_or(root);
    let terminal = ps(PsArgv::foreground_of(front))?;
    procs::foreground_tty(&terminal, front)?;
    let rows = procs::snapshot()?;
    let live = rows.iter().find(|row| row.pid == front)?;
    let name = live.comm.rsplit('/').next()?;
    let tool = ToolKind::from_known_binary_name(bin)?;
    if probe.command.is_empty()
        || procs::command_is_shell(&probe.command)
        || (front != root && procs::lineage(&rows, root, front) != Lineage::Under)
        || procs::harness_rows(&rows, root)
            .iter()
            .any(|(kind, _, place)| *place != Lineage::Under || *kind != tool)
    {
        return None;
    }
    let named = procs::name_matches(name, bin);
    if !named && tool.input_model().is_modelled() && matches!(name, "perl" | "node" | "python3") {
        let raw = ps(PsArgv::args_of(&[front]))?;
        let table = procs::parse_stat_table(&raw)?;
        let [(args, stat)] = table.as_slice() else {
            return None;
        };
        if (args.pid, args.ppid) != (front, live.ppid)
            || stat.starts_with(['Z', 'X', 'T'])
            || name != probe.command
            || args.comm.contains(char::is_control)
            || raw.contains('�')
            || raw.contains(|c: char| c.is_whitespace() && !c.is_ascii_whitespace())
            || !immediate_script(&args.comm, name, tool)
        {
            return None;
        }
    } else {
        let seen = procs::covered_reading(&probe.command, Some(root), Some(&rows));
        if !native_leader(tool, name, &probe.command)
            || !matches!(seen, Observed::Harness(tools) if tools == [tool])
        {
            return None;
        }
    }
    Some((root, front))
}

pub(crate) fn withdrawal_box(server: &ServerId, pane: &str, bin: &str) -> Result<(), &'static str> {
    let tool = ToolKind::from_known_binary_name(bin).ok_or("unknown tool")?;
    // The send gate checks for drafts and human prompts. At the Enter check
    // our own paste can occupy the composer, so require only readability here.
    let model = tool.input_model();
    if model.is_modelled() && read_occupancy(server, pane, model) == Occupancy::Unreadable {
        return Err(DeferHeld::ComposerUnreadable.halves());
    }
    Ok(())
}

/// The meta directory the TARGET pane's own session keeps — a sibling of this
/// one under the same sessions root.
fn target_meta_dir(request: &Request<'_>) -> PathBuf {
    if request.target_session.is_empty() || request.target_session == request.own_session {
        return request.dir.to_path_buf();
    }
    match request.dir.parent() {
        Some(root) => root.join(request.target_session),
        None => request.dir.to_path_buf(),
    }
}

/// What the pane-level liveness observation says.
///
/// FOUR states, because a boolean collapsed "cannot tell" into "alive": a
/// shell in the foreground with an unusable snapshot, an unreadable recorded
/// binary or no pid is UNPROVEN, and a shell whose terminal a process the
/// table hides holds is OBSCURED. Each caller decides policy explicitly
/// ([`pre_input_refusal`] for ordinary delivery, [`under_lock_refusal`] for the
/// unmodelled Launch re-proof).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneLiveness {
    /// A real process owns the foreground, or the agent is a proven
    /// descendant of the pane's pid.
    Alive,
    /// A shell owns the foreground and the recorded agent is PROVEN gone.
    Dead,
    /// A shell owns the foreground and no proof either way can be made.
    Unproven,
    /// tmux names a shell, but the pane's terminal is held by a process the
    /// process table does not show ([`crate::procs::Descendancy::Obscured`]):
    /// something runs there that is proven neither alive nor dead.
    Obscured,
}

/// What a refusal a liveness answer maps to, when it maps to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LivenessRefusal {
    Dead,
    Unproven,
    /// The foreground is a process the process table does not show.
    Obscured,
}

/// The liveness decision, PURE: a pid-less probe is UNPROVEN whatever the
/// foreground says — a probe ae cannot fully read proves nothing — and only a
/// NAMED pid lets a non-shell foreground count as Alive. A shell foreground is
/// then proven only by a usable recorded binary and a process walk that is not
/// Unknown.
pub(crate) const fn observed_liveness(
    shell_in_foreground: bool,
    binary_known: bool,
    pid: Option<u32>,
    walk: crate::procs::Descendancy,
) -> PaneLiveness {
    if pid.is_none() {
        return PaneLiveness::Unproven;
    }
    if !shell_in_foreground {
        return PaneLiveness::Alive;
    }
    if !binary_known {
        return PaneLiveness::Unproven;
    }
    match walk {
        crate::procs::Descendancy::Absent => PaneLiveness::Dead,
        crate::procs::Descendancy::Present => PaneLiveness::Alive,
        crate::procs::Descendancy::Obscured => PaneLiveness::Obscured,
        crate::procs::Descendancy::Unknown => PaneLiveness::Unproven,
    }
}

/// The pane-level liveness observation — the one owner `_pane_agent_is_dead`
/// grew three states out of. Computes the raw readings and hands them to the
/// pure [`observed_liveness`], so every branch of the decision is pinnable.
/// The recorded binary and the process table are read only where they can
/// change the answer: a named pid with a shell in the foreground, and the
/// table only for a recorded binary that is not a shell.
fn pane_liveness_at(
    meta_dir: &Path,
    slot: &str,
    probe: &crate::tmux::ObservedPaneProbe,
) -> PaneLiveness {
    let shell_in_foreground = crate::watchdog::command_is_shell(&probe.command);
    let Some(pid) = probe.pid.filter(|_| shell_in_foreground) else {
        // Neither the record nor the process table can change this answer.
        let unread = crate::procs::Descendancy::Unknown;
        return observed_liveness(shell_in_foreground, false, probe.pid, unread);
    };
    let binary = recorded_binary(meta_dir, slot);
    let binary_known = !binary.is_empty() && !crate::watchdog::command_is_shell(&binary);
    // An unknown binary is already Unproven: the process table is not read.
    let walk = if binary_known {
        crate::procs::observed_descendancy(
            crate::procs::snapshot().as_deref(),
            (pid, binary.as_str()),
            &probe.command,
        )
    } else {
        crate::procs::Descendancy::Unknown
    };
    observed_liveness(shell_in_foreground, binary_known, probe.pid, walk)
}

/// Observe a pane's liveness OUTSIDE a delivery, for a caller that must not
/// advise a send without proof (the spawn's failure recovery). An
/// unobservable pane is Unproven, never Alive.
pub(crate) fn observe_pane_liveness(
    server: &ServerId,
    meta_dir: &Path,
    pane: &str,
    slot: &str,
) -> PaneLiveness {
    match transport::observe_pane_probe(server, pane) {
        Some(probe) => pane_liveness_at(meta_dir, slot, &probe),
        None => PaneLiveness::Unproven,
    }
}

/// ORDINARY delivery's policy (the pre-lock check, Send, Interrupt): a
/// PROVEN dead pane refuses as dead, and an `Obscured` one as obscured,
/// because a shell may hold the terminal the next key reaches. `Unproven`
/// keeps the standing fail-open, because a transient process-snapshot failure
/// must not refuse every delivery.
const fn pre_input_refusal(liveness: PaneLiveness) -> Option<LivenessRefusal> {
    match liveness {
        PaneLiveness::Dead => Some(LivenessRefusal::Dead),
        PaneLiveness::Obscured => Some(LivenessRefusal::Obscured),
        PaneLiveness::Alive | PaneLiveness::Unproven => None,
    }
}

/// Whether [`pre_input_refusal`] refuses at all.
const fn pre_input_refuses(liveness: PaneLiveness) -> bool {
    pre_input_refusal(liveness).is_some()
}

/// Whether a staged recovery stops before it reads the composer: an
/// unmodelled composer cannot show that it holds the payload, and a pane that
/// [`pre_input_refusal`] refuses takes no key. `liveness` is read only for a
/// modelled composer.
fn recovery_refused(modelled: bool, liveness: impl FnOnce() -> PaneLiveness) -> bool {
    !modelled || pre_input_refuses(liveness())
}

/// The UNDER-LOCK unmodelled Launch policy: the pane must be PROVEN alive.
/// Each other reading refuses as itself; only `Alive` may take the paste.
const fn under_lock_refusal(liveness: PaneLiveness) -> Option<LivenessRefusal> {
    match liveness {
        PaneLiveness::Alive => None,
        PaneLiveness::Dead => Some(LivenessRefusal::Dead),
        PaneLiveness::Unproven => Some(LivenessRefusal::Unproven),
        PaneLiveness::Obscured => Some(LivenessRefusal::Obscured),
    }
}

/// What the LAST liveness read before a key refuses, per entry point. A spawn
/// brief or a first turn must be PROVEN alive; every other delivery keeps
/// [`pre_input_refusal`]'s policy.
pub(crate) const fn late_refusal(shape: Shape, liveness: PaneLiveness) -> Option<LivenessRefusal> {
    match shape {
        Shape::Launch => under_lock_refusal(liveness),
        Shape::Send | Shape::Interrupt | Shape::Context => pre_input_refusal(liveness),
    }
}

/// [`late_refusal`] for `request`'s pane as it is now. A pane that cannot be
/// observed is `Unproven`.
fn late_gone(request: &Request<'_>) -> Option<LivenessRefusal> {
    late_refusal(
        request.shape,
        observe_pane_liveness(
            request.server,
            &target_meta_dir(request),
            request.pane,
            request.pane_slot,
        ),
    )
}

impl LivenessRefusal {
    /// The liveness it was read from.
    const fn liveness(self) -> PaneLiveness {
        match self {
            Self::Dead => PaneLiveness::Dead,
            Self::Unproven => PaneLiveness::Unproven,
            Self::Obscured => PaneLiveness::Obscured,
        }
    }
}

/// The refusal a delivery ends with when a liveness read before its first key
/// refuses, nothing of it typed: a dead pane and an obscured one carry no
/// body, so each caller keeps the bounded retry it has for a refusal that
/// typed nothing. Only a spawn brief's re-proof reads `Unproven`, which keeps
/// its body.
fn pre_input_failure(
    request: &Request<'_>,
    refusal: LivenessRefusal,
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Failure> {
    match refusal {
        LivenessRefusal::Dead => {
            writeln!(err, "{}", dead_pane_line(request))?;
            Ok(Failure::DeadPane)
        }
        LivenessRefusal::Obscured => {
            writeln!(err, "{}", obscured_pane_line(request))?;
            Ok(Failure::Obscured)
        }
        LivenessRefusal::Unproven => unproven_refusal(request, body_file, err),
    }
}

/// The refusal a delivery that had already reached the pane ends with, and the
/// line its caller reads. It never advises a re-send: the pane's shell may
/// hold or have run part of the text.
pub(crate) fn gone(
    request: &Request<'_>,
    refusal: LivenessRefusal,
    stage: Stage,
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Failure> {
    let what = match request.shape {
        Shape::Send => "send",
        Shape::Interrupt => "interrupt",
        Shape::Launch => "brief",
        Shape::Context => "notice",
    };
    let (seen, advice) = match refusal {
        LivenessRefusal::Dead => (
            "target pane is a shell, not a running agent",
            "inspect the pane before retiring the seat",
        ),
        LivenessRefusal::Unproven => (
            "the target pane could not be proven a live agent",
            "inspect the seat first",
        ),
        LivenessRefusal::Obscured => (
            "the target pane could not be proven a live agent: its foreground is a process the process table does not show",
            "inspect the seat first",
        ),
    };
    let clause = stage.clause();
    let target = request.logged_target;
    writeln!(
        err,
        "ae: {what} to {target} STOPPED — {seen} at the last check; {clause}. A shell in that pane may hold or have run part of the text: do not press Enter there; {advice}. Body preserved at {body_file}."
    )?;
    Ok(Failure::Gone {
        body_file: body_file.to_owned(),
        stage,
        liveness: refusal.liveness(),
    })
}

/// A spawn brief's own result read, still under the send lock: a clear box or
/// an unreadable one says nothing about the agent. The address is proven first,
/// so the read is the bound seat's. `None` for every other shape.
fn launch_result(
    request: &Request<'_>,
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Option<Failure>> {
    if request.shape != Shape::Launch {
        return Ok(None);
    }
    let stage = Stage::Entered;
    if !guard.map_or(Ok(true), |guard| guard.check_at(stage, err))? {
        return Ok(Some(refused(body_file, stage)));
    }
    late_gone(request)
        .map(|refusal| gone(request, refusal, stage, body_file, err))
        .transpose()
}

/// Which half of the quiet gate held a delivery past its deferral — the
/// reason the wait observed instead of discarding.
///
/// Both halves true at once is a real state (a draft under an attached
/// client's eye), so it has its own variants rather than a forced choice.
/// An unreadable capture is NOT an occupied composer: it fails closed like
/// one, but the operator's next step differs — check the pane, not the draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferHeld {
    /// The composer positively read occupied.
    ComposerOccupied,
    /// No readable capture, so the box could not be proven safe.
    ComposerUnreadable,
    /// The composer read Idle, but an attached client sat on the pane with
    /// recent input.
    Viewed,
    /// An occupied composer under an attached client's eye.
    OccupiedAndViewed,
    /// An unreadable composer under an attached client's eye.
    UnreadableAndViewed,
    /// A measured prompt only the HUMAN may answer is drawn on the pane.
    HumanPrompt,
    /// Codex is waiting for the service, with no composer to receive input.
    CodexServiceWait,
    /// A message interrupt's Escape was SENT, then a measured human-only prompt
    /// was found: the message was withheld.
    EscapedPrompt,
    /// A message interrupt found the service wait after sending Escape.
    EscapedServiceWait,
    /// A message interrupt's Escape was SENT, then the pane could not be read:
    /// the message was withheld.
    EscapedUnreadable,
    /// Claude Code's voice dictation is warming, recording or transcribing in
    /// the pane ([`Dictation::active`]): no paste, Enter or Escape may land.
    Dictating,
    /// The pane is the voice-proved orchestrator seat and its voice footer
    /// could not be read, so a dictation cannot be ruled out.
    VoiceUnreadable,
    /// A running turn blocks this paste to keep it out of the input queue.
    TurnRunning,
    /// The pane would address a spawned thread.
    Subagent,
    /// A queued attempt found a tool whose input box ae cannot read: an
    /// unattended paste needs a modelled composer read empty, so nothing was
    /// stored, locked or pasted.
    Unmodelled,
}

impl DeferHeld {
    /// The gate's verdict over one snapshot: `None` is quiet (an Idle
    /// composer with no recent attention); everything else names what held.
    #[must_use]
    pub const fn of(occupancy: Occupancy, viewed: bool) -> Option<Self> {
        match (occupancy, viewed) {
            (Occupancy::Idle, false) => None,
            (Occupancy::Idle, true) => Some(Self::Viewed),
            (Occupancy::Occupied, false) => Some(Self::ComposerOccupied),
            (Occupancy::Occupied, true) => Some(Self::OccupiedAndViewed),
            (Occupancy::Unreadable, false) => Some(Self::ComposerUnreadable),
            (Occupancy::Unreadable, true) => Some(Self::UnreadableAndViewed),
        }
    }

    /// The composer half held, read or not — the evidence line's question.
    #[must_use]
    pub const fn composer_held(self) -> bool {
        match self {
            Self::ComposerOccupied
            | Self::ComposerUnreadable
            | Self::OccupiedAndViewed
            | Self::UnreadableAndViewed => true,
            Self::Viewed
            | Self::HumanPrompt
            | Self::CodexServiceWait
            | Self::EscapedPrompt
            | Self::EscapedServiceWait
            | Self::EscapedUnreadable
            | Self::Dictating
            | Self::VoiceUnreadable
            | Self::Subagent
            | Self::TurnRunning
            | Self::Unmodelled => false,
        }
    }

    /// The attention half held.
    #[must_use]
    pub const fn viewed(self) -> bool {
        match self {
            Self::Viewed | Self::OccupiedAndViewed | Self::UnreadableAndViewed => true,
            Self::ComposerOccupied
            | Self::ComposerUnreadable
            | Self::HumanPrompt
            | Self::CodexServiceWait
            | Self::EscapedPrompt
            | Self::EscapedServiceWait
            | Self::EscapedUnreadable
            | Self::Dictating
            | Self::VoiceUnreadable
            | Self::Subagent
            | Self::TurnRunning
            | Self::Unmodelled => false,
        }
    }

    /// The relay reason an abandon for this hold names: a prompt only a
    /// person may answer, a busy pane, or a box ae cannot read.
    pub(crate) const fn class(self) -> crate::tracked::ReasonClass {
        use crate::tracked::ReasonClass;
        match self {
            Self::HumanPrompt | Self::EscapedPrompt => ReasonClass::HumanPrompt,
            Self::ComposerOccupied
            | Self::ComposerUnreadable
            | Self::Viewed
            | Self::OccupiedAndViewed
            | Self::UnreadableAndViewed
            | Self::CodexServiceWait
            | Self::EscapedServiceWait
            | Self::EscapedUnreadable
            | Self::Dictating
            | Self::VoiceUnreadable
            | Self::Subagent
            | Self::TurnRunning => ReasonClass::PaneBusy,
            Self::Unmodelled => ReasonClass::Other,
        }
    }

    /// What a queued attempt that this hold abandoned waits for before it
    /// tries again. An interrupt's Escape already acted, and ae never reads an
    /// unmodelled tool's box, so those holds wait for nothing.
    pub(crate) const fn waitable(self) -> Option<crate::tracked::WaitClass> {
        use crate::tracked::WaitClass;
        match self {
            Self::ComposerOccupied | Self::OccupiedAndViewed => Some(WaitClass::Draft),
            Self::ComposerUnreadable | Self::UnreadableAndViewed => Some(WaitClass::Unreadable),
            Self::Viewed => Some(WaitClass::Attention),
            Self::HumanPrompt => Some(WaitClass::Prompt),
            Self::Subagent => Some(WaitClass::Subagent),
            Self::CodexServiceWait | Self::TurnRunning => Some(WaitClass::Busy),
            Self::Dictating | Self::VoiceUnreadable => Some(WaitClass::Voice),
            Self::EscapedPrompt
            | Self::EscapedServiceWait
            | Self::EscapedUnreadable
            | Self::Unmodelled => None,
        }
    }

    /// The held halves as one clause — the atom every surface composes.
    #[must_use]
    pub const fn halves(self) -> &'static str {
        match self {
            Self::ComposerOccupied => "composer occupied",
            Self::ComposerUnreadable | Self::EscapedUnreadable => "composer unreadable",
            Self::Viewed => "human input or attention on the pane",
            Self::OccupiedAndViewed => "composer occupied and human input or attention on the pane",
            Self::UnreadableAndViewed => {
                "composer unreadable and human input or attention on the pane"
            }
            Self::HumanPrompt | Self::EscapedPrompt => "human-only prompt on the pane",
            Self::CodexServiceWait | Self::EscapedServiceWait => CODEX_SERVICE_WAIT_REASON,
            Self::Dictating => "Claude dictation on the pane",
            Self::VoiceUnreadable => "dictation seat's voice footer unreadable",
            Self::Subagent => "the pane shows a sub-agent, return to the main chat first",
            Self::TurnRunning => "a model turn is running",
            Self::Unmodelled => "no readable input box",
        }
    }

    /// The hold a dictation reading names: an unread footer is the voice
    /// seat's unreadable one, every other state a dictation.
    #[must_use]
    pub const fn of_voice(state: Dictation) -> Self {
        match state {
            Dictation::Clear | Dictation::Unread => Self::VoiceUnreadable,
            Dictation::Warming
            | Dictation::Holding
            | Dictation::Tapping
            | Dictation::Transcribing => Self::Dictating,
        }
    }

    /// What the delivery had done when it stopped: nothing (`target stayed
    /// busy`, or `nothing pasted` for a box ae cannot read), or a message
    /// interrupt's Escape already sent.
    #[must_use]
    pub const fn head(self) -> &'static str {
        match self {
            Self::EscapedPrompt | Self::EscapedServiceWait | Self::EscapedUnreadable => {
                "Escape sent, message withheld"
            }
            Self::Unmodelled => "nothing pasted",
            _ => "target stayed busy",
        }
    }

    /// The operator/audit clause: what held, under its head.
    #[must_use]
    pub fn describe(self) -> String {
        format!("{} ({})", self.head(), self.halves())
    }
}

/// Which recorded holds positively prove a draft in the target composer.
pub(crate) fn draft_refusal(row: &crate::events::Event) -> bool {
    [DeferHeld::ComposerOccupied, DeferHeld::OccupiedAndViewed]
        .iter()
        .any(|held| crate::tracked::refused_for(row, &held.describe()))
}

/// One quiet-gate snapshot: what held, plus the evidence the operator's abandon
/// line names. The journal, the relay audit and the compact word keep
/// [`DeferHeld`]'s own words; only the stderr line carries the evidence, and
/// it never carries a cell of the box's text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    held: DeferHeld,
    /// A dialog whose selection marker also reads as an occupied composer.
    dialog: bool,
    /// The question in place of the box, for stderr alone.
    question: Option<String>,
    /// The composer read, or `None` when no capture came back.
    reading: Option<region::Reading>,
    /// Seconds since a viewing client's last input, inside [`VIEW_GRACE`].
    viewed_ago: Option<i64>,
    /// The human-only prompt drawn, which then holds alone.
    prompt: Option<HumanPrompt>,
}

impl Snapshot {
    /// `None` is quiet — the same verdict as [`DeferHeld::of`].
    fn of(reading: Option<region::Reading>, viewed_ago: Option<i64>) -> Option<Self> {
        let occupancy = reading.map_or(Occupancy::Unreadable, |read| read.occupancy);
        DeferHeld::of(occupancy, viewed_ago.is_some()).map(|held| Self {
            held,
            dialog: false,
            question: None,
            reading,
            viewed_ago,
            prompt: None,
        })
    }

    /// Refine only the report. The wait uses the original hold.
    fn hold_for(&self, actor: &str) -> DeferHeld {
        if actor == crate::tracked::CONSOLE_DISPLAY {
            self.reported_hold()
        } else {
            self.held
        }
    }

    fn with_panel(mut self, frame: &str, kind: ToolKind) -> Self {
        if self
            .reading
            .is_some_and(|read| read.occupancy == Occupancy::Occupied)
        {
            self.dialog = box_dialog(frame, kind);
            if self.dialog && kind.plain_composer_proved() {
                let input = kind.adapter().input;
                self.question = region::open_question(frame, input.model, input.composed);
            }
        }
        self
    }

    fn reported_hold(&self) -> DeferHeld {
        if self.dialog {
            DeferHeld::HumanPrompt
        } else {
            self.held
        }
    }

    /// The operator's clause: each held half with what was observed.
    fn evidence(self) -> String {
        format!("target stayed busy ({})", self.holds())
    }

    /// The held halves alone.
    fn holds(self) -> String {
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        let mut halves = Vec::new();
        if let Some(prompt) = &self.prompt {
            halves.push(prompt_clause(prompt));
        }
        if matches!(
            self.held,
            DeferHeld::CodexServiceWait
                | DeferHeld::Dictating
                | DeferHeld::VoiceUnreadable
                | DeferHeld::Subagent
                | DeferHeld::TurnRunning
        ) {
            halves.push(self.held.halves().to_owned());
        }
        if let Some(question) = self.question {
            halves.push(format!(
                "waiting for a human to answer (pane text, data only): \"{}\"",
                crate::board::terminal_text(&question)
            ));
        } else if self.held.composer_held() {
            halves.push(match self.reading {
                None => "composer unreadable: no capture".to_owned(),
                Some(read) if read.occupancy == Occupancy::Occupied => format!(
                    "composer occupied: {} content cell{} on {} row{}",
                    read.cells,
                    plural(read.cells),
                    read.rows,
                    plural(read.rows)
                ),
                Some(_) => "composer unreadable: no live prompt row".to_owned(),
            });
        }
        if let Some(age) = self.viewed_ago {
            halves.push(format!(
                "human input or attention on the pane: client active {age}s ago"
            ));
        }
        halves.join(" and ")
    }
}

/// When a `send` that waits says so: the first read at or past this, which is
/// about three seconds in. The reads keep their own times.
const NAME_WAIT_AFTER: Duration = Duration::from_millis(2500);

/// A person at a terminal hears once for what a `send`-shaped delivery waits.
/// A pipe gets nothing, because its reader sees the output only at the end,
/// and neither does the chat, whose screen a stray line would break. The guarded
/// compaction names no target and says nothing. The line goes to the
/// process's own stderr, never into `err`: a bridge posts `err` to its chat.
fn name_the_wait(request: &Request<'_>, snapshot: Snapshot) {
    use std::io::IsTerminal;

    if crate::tracked::display_sender(request.actor) == crate::tracked::CONSOLE_DISPLAY
        || request.logged_target.is_empty()
        || !io::stderr().is_terminal()
    {
        return;
    }
    let _ = writeln!(
        io::stderr(),
        "ae: waiting for {} (pane {}), up to {}s: {}",
        request.logged_target,
        request.pane,
        request.defer.as_secs(),
        snapshot.holds()
    );
}

/// Wait until the target's input box is safe to paste into, or give up.
///
/// A folded paste holds the gate like any other draft. A count does not prove its owner.
///
/// Returns what held at timeout — `None` cleared the gate. The report names
/// the observed halves so the operator can pick a workaround: a draft wants
/// waiting, while the attention half holds only while a client keeps the
/// pane active within its grace window.
///
/// The wait lasts the whole deferral, but its reads back off ([`defer_gap`]):
/// 11 in the default 30 s.
fn wait_for_quiet(
    request: &Request<'_>,
    model: InputModel,
    tool: Option<ToolKind>,
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    err: &mut impl Write,
) -> io::Result<Option<Snapshot>> {
    wait_for_quiet_paced(
        request,
        (model, tool),
        guard,
        &mut WallClock(Instant::now()),
        err,
    )
}

/// [`wait_for_quiet`] on an injected clock.
fn wait_for_quiet_paced(
    request: &Request<'_>,
    (model, tool): (InputModel, Option<ToolKind>),
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    pace: &mut impl Pace,
    err: &mut impl Write,
) -> io::Result<Option<Snapshot>> {
    let mut reads: u32 = 0;
    let mut named = request.shape != Shape::Send;
    let gate = VoiceGate::of(&target_meta_dir(request), request.pane_slot, tool);
    loop {
        if !address_check(guard, err)? {
            return Ok(None);
        }
        let Some(snapshot) = quiet_held(request, (model, tool), gate) else {
            return Ok(None);
        };
        if snapshot.held == DeferHeld::HumanPrompt {
            return Ok(Some(snapshot)); // only the human clears it
        }
        let waited = pace.waited();
        if waited >= request.defer {
            return Ok(Some(snapshot));
        }
        if !named && waited >= NAME_WAIT_AFTER {
            name_the_wait(request, snapshot);
            named = true;
        }
        pace.pause(defer_gap(reads, request.defer.saturating_sub(waited)));
        reads = reads.saturating_add(1);
    }
}

/// Printed rows of the focused thread, the same area the composer reads.
fn composer_text(screen: &str, model: InputModel) -> std::borrow::Cow<'_, str> {
    if model == InputModel::StyleDelimited {
        crate::harness_state::main_thread(screen)
    } else {
        std::borrow::Cow::Borrowed(screen)
    }
}

// Codex keeps the empty prompt above its active search field.
fn history_search(frame: &str, model: InputModel) -> bool {
    model == InputModel::StyleDelimited
        && composer_text(&printed_rows(frame), model)
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .is_some_and(|row| row.trim_start().starts_with("reverse-i-search:"))
}

/// One quiet-gate snapshot: the composer's occupancy plus the attention half,
/// answered together so a both-halves state is one observation rather than
/// two reads that can disagree. `None` is quiet. A drawn human-only prompt
/// or service wait ([`prompt_hold`]) holds before either half. An unmodelled tool has no
/// grammar to read, so its composer half never holds — exactly as
/// [`input_busy`] answers for it — unless the capture its prompt row needs
/// failed, which is unreadable.
fn quiet_held(
    request: &Request<'_>,
    (model, tool): (InputModel, Option<ToolKind>),
    gate: VoiceGate,
) -> Option<Snapshot> {
    let (server, pane) = (request.server, request.pane);
    let (capture, read) = prompt_hold(server, pane, model, tool);
    let panel_hold = match read {
        _ if direct::child(request, tool).is_some() => Some((DeferHeld::Subagent, None)),
        PromptRead::Drawn(prompt) => Some((DeferHeld::HumanPrompt, Some(prompt))),
        PromptRead::CodexServiceWait => Some((DeferHeld::CodexServiceWait, None)),
        // A dictation in the footer holds before either half: its box reads
        // empty while Claude records into it.
        _ => gate
            .held_by(capture.as_deref())
            .map(|state| (DeferHeld::of_voice(state), None)),
    };
    if let Some((held, prompt)) = panel_hold {
        return Some(Snapshot {
            held,
            dialog: false,
            question: None,
            reading: None,
            viewed_ago: None,
            prompt,
        });
    }
    let reading = match capture.as_deref() {
        Some(frame) if history_search(frame, model) => None,
        Some(region) if model.is_modelled() => Some(region::read(region, model)),
        None if model.is_modelled() || prompt_row(tool) => None,
        _ => Some(region::Reading {
            occupancy: Occupancy::Idle,
            cells: 0,
            rows: 0,
        }),
    };
    let snapshot = Snapshot::of(reading, recently_viewed(server, pane))?;
    Some(match (tool, capture.as_deref()) {
        (Some(kind), Some(frame)) => snapshot.with_panel(frame, kind),
        _ => snapshot,
    })
}

/// The live input box can be fenced or clipped by a long draft. Only a
/// harness whose grammar proves its composer without styles can use this.
pub(crate) fn claude_composer_drawn(kind: ToolKind, frame: &str) -> bool {
    let input = kind.adapter().input;
    kind.plain_composer_proved()
        && (region::composer_drawn(frame, input.model, input.composed)
            || region::clipped(&region::parse(frame)))
}

/// A selection arrow can look like a prompt. Require the live box itself
/// where measured. A service notice in the transcript can coexist with it.
fn box_dialog(frame: &str, kind: ToolKind) -> bool {
    (kind.plain_composer_proved() && !claude_composer_drawn(kind, frame))
        || crate::watchdog::human_prompt_class(&region::plain_text(frame), kind.as_str()).is_some()
}

/// Read the gate's visible, styled capture for a draft notice. A dialog
/// proves neither a draft nor an empty box, even when it draws a prompt.
pub(crate) fn box_occupancy(frame: &str, kind: ToolKind) -> Occupancy {
    if box_dialog(frame, kind) {
        Occupancy::Unreadable
    } else {
        region::occupancy(frame, kind.input_model())
    }
}

/// Whether `tool` has a MEASURED human-only prompt row to read for.
pub(crate) fn prompt_row(tool: Option<ToolKind>) -> bool {
    tool.is_some_and(|kind| {
        let adapter = kind.adapter();
        adapter.prompt.is_some()
            || adapter.panel.is_some()
            || adapter.startup.is_some()
            || kind.turn_dialog().is_some()
    })
}

/// What the ONE delivery-side read saw. Never "clear": coverage is the tool's
/// measured rows only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptRead {
    /// One of the tool's measured human-only prompts is drawn.
    Drawn(HumanPrompt),
    /// The Codex service is still processing its turn.
    CodexServiceWait,
    /// The tool's measured rows were read and none is drawn.
    NoKnownPrompt,
    /// No measured row: ae cannot see this tool's prompts, and refuses nothing.
    Unmodelled,
    /// A measured row, but no capture came back: fails closed, never "none".
    Unreadable,
}

/// The delivery-side read for a prompt or service wait starts with the
/// `Escapes` capture a modelled `model`'s composer read also takes, a `Plain`
/// one only for a measured row otherwise (a shape about to send keys reads no
/// composer and passes `InputModel::Unmodelled`). Only an unresolved dialog
/// footer can extend the prompt read into the watchdog's bounded history.
pub(crate) fn prompt_hold(
    server: &ServerId,
    pane: &str,
    model: InputModel,
    tool: Option<ToolKind>,
) -> (Option<String>, PromptRead) {
    let capture = if model.is_modelled() {
        transport::capture_screen(server, pane, Styling::Escapes)
    } else if prompt_row(tool) {
        transport::capture_screen(server, pane, Styling::Plain)
    } else {
        None
    };
    let read = prompt_on(server, pane, tool, capture.as_deref());
    (capture, read)
}

/// [`read_prompt`] of `capture` with the history fallback [`prompt_hold`] takes:
/// only an unresolved dialog footer extends the read into the bounded
/// history, and an unreadable history fails closed.
fn prompt_on(
    server: &ServerId,
    pane: &str,
    tool: Option<ToolKind>,
    capture: Option<&str>,
) -> PromptRead {
    read_prompt(tool, capture, |kind, plain| {
        if !crate::watchdog::startup::needs_history(plain, kind.adapter()) {
            return PromptRead::NoKnownPrompt;
        }
        match transport::capture_pane(server, pane) {
            Some(history) => prompt_read(Some(kind), Some(&history)),
            None => PromptRead::Unreadable,
        }
    })
}

/// The verdict [`prompt_hold`] gives `capture`: the shared frame model over
/// its printable rows, for a tool with a measured row.
pub(crate) fn prompt_read(tool: Option<ToolKind>, capture: Option<&str>) -> PromptRead {
    read_prompt(tool, capture, |_, _| PromptRead::NoKnownPrompt)
}

fn read_prompt(
    tool: Option<ToolKind>,
    capture: Option<&str>,
    on_unknown: impl FnOnce(ToolKind, &str) -> PromptRead,
) -> PromptRead {
    if !prompt_row(tool) {
        PromptRead::Unmodelled
    } else if let (Some(kind), Some(screen)) = (tool, capture) {
        let plain = region::plain_text(screen);
        let plain = composer_text(&plain, kind.input_model());
        if kind.input_model() == InputModel::StyleDelimited && codex_service_wait(&plain) {
            PromptRead::CodexServiceWait
        } else {
            crate::watchdog::human_prompt_class(&plain, kind.as_str())
                .map_or_else(|| on_unknown(kind, &plain), PromptRead::Drawn)
        }
    } else {
        PromptRead::Unreadable
    }
}

/// The held half naming the drawn question, neutralised for the terminal.
fn prompt_clause(prompt: &HumanPrompt) -> String {
    let question = crate::board::terminal_text(&prompt.question);
    format!("{}: {question}", DeferHeld::HumanPrompt.halves())
}

/// Refuse on what the read saw, before any further key: a drawn prompt,
/// a service wait, or an unreadable capture.
/// `escaped`: a message interrupt's Escape was already sent. `None` lets the
/// keys go; `Some` is the hold a [`Failure::Abandoned`] carries.
pub(crate) fn prompt_refusal(
    request: &Request<'_>,
    escaped: bool,
    read: &PromptRead,
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Option<DeferHeld>> {
    // A bare interrupt and a notice held before composition have no body.
    let saved = if matches!(read, PromptRead::Drawn(_)) && !body_file.is_empty() {
        format!(" Body preserved at {body_file}.")
    } else {
        String::new()
    };
    if let PromptRead::Drawn(prompt) = read
        && let Some(notice) = prompt.startup_notice()
    {
        let held = if escaped {
            DeferHeld::EscapedPrompt
        } else {
            DeferHeld::HumanPrompt
        };
        let status = if escaped {
            held.head()
        } else {
            "target needs a human"
        };
        let clause = prompt_clause(prompt);
        let notice = crate::board::terminal_text(&notice);
        let stop = if saved.is_empty() { "" } else { "." };
        writeln!(
            err,
            "ae: {} to {} REFUSED — {status} ({clause}) — {notice}{stop}{saved}",
            request.action, request.logged_target
        )?;
        return Ok(Some(held));
    }
    let (held, clause, next) = match read {
        PromptRead::Drawn(prompt) => (
            DeferHeld::HumanPrompt,
            prompt_clause(prompt),
            "answer it in the pane",
        ),
        PromptRead::CodexServiceWait => (
            DeferHeld::CodexServiceWait,
            CODEX_SERVICE_WAIT_REASON.to_owned(),
            "wait for Codex to continue",
        ),
        PromptRead::Unreadable => (
            DeferHeld::ComposerUnreadable,
            "composer unreadable: no capture".to_owned(),
            "check the pane",
        ),
        PromptRead::NoKnownPrompt | PromptRead::Unmodelled => return Ok(None),
    };
    let held = match (escaped, held) {
        (true, DeferHeld::HumanPrompt) => DeferHeld::EscapedPrompt,
        (true, DeferHeld::CodexServiceWait) => DeferHeld::EscapedServiceWait,
        (true, _) => DeferHeld::EscapedUnreadable,
        (false, held) => held,
    };
    writeln!(
        err,
        "ae: {} to {} ABANDONED — {} ({clause}); {next}, then re-send.{saved}",
        request.action,
        request.logged_target,
        held.head()
    )?;
    Ok(Some(held))
}

/// The target's send-lock for `request`, or its refusal line written: the ONE
/// acquisition `deliver()` and the bare `interrupt` share, so every caller —
/// any session, same state root — serializes on the same file. Waits up to
/// [`LOCK_WAIT`], which includes another delivery's whole quiet wait.
pub(crate) fn target_lock(
    request: &Request<'_>,
    err: &mut impl Write,
) -> io::Result<Option<std::fs::File>> {
    target_lock_within(request, LOCK_WAIT, err)
}

pub(crate) const AUTO_RETRY: &str = " ae will retry it by itself. Do not send it again.";

/// Whether `request` is a message, not a watchdog action, interrupt or launch.
fn direct(request: &Request<'_>) -> bool {
    request.shape == Shape::Send && matches!(request.action, "send" | "ask" | "review" | "reply")
}

/// [`retry_advice`] after words that leave open whether a message was pasted.
fn unpasted_advice(request: &Request<'_>, failure: &Failure) -> String {
    let advice = retry_advice(request, failure);
    if direct(request) {
        format!(" Nothing pasted.{advice}")
    } else {
        advice.to_owned()
    }
}

fn retry_advice(request: &Request<'_>, failure: &Failure) -> &'static str {
    use crate::tracked::FailedFault;

    match request.shape {
        Shape::Launch | Shape::Context => "", // The owner knows whether it armed a retry.
        Shape::Send if crate::send::retryable(request.action, failure) => AUTO_RETRY,
        Shape::Send
            if direct(request)
                && matches!(failure.waitable(), Some(crate::tracked::WaitClass::Draft)) =>
        {
            " ae queued nothing. Wait until the input box is empty before you re-send."
        }
        _ => " ae queued nothing. Re-send.",
    }
}

/// [`target_lock`], waiting at most `wait`.
fn target_lock_within(
    request: &Request<'_>,
    wait: Duration,
    err: &mut impl Write,
) -> io::Result<Option<std::fs::File>> {
    let held = lock_target(request.dir, request.pane, wait);
    if held.is_none() {
        writeln!(
            err,
            "ae: {} to {} ABANDONED — another delivery held the target lock for {}s.{}",
            request.action,
            request.logged_target,
            wait.as_secs(),
            unpasted_advice(request, &Failure::Lock)
        )?;
    }
    Ok(held)
}

/// Under the send lock: observed chip count and tool start. A dash proves no change.
const CHIP: &str = "@ae_refused_chip";

fn chip_start(request: &Request<'_>) -> Option<String> {
    let slot = request.pane_slot;
    let meta = crate::session::read_meta(&target_meta_dir(request)).ok()?;
    let crate::meta::Rows::Valid(tool) = meta.launch_baseline(slot) else {
        return None;
    };
    let launch = meta.launch_id(slot)?;
    (tool.start.rsplit_once(':')?.0 == format!("{slot}:{launch}")).then_some(tool.start)
}

fn chip_gate(
    request: &Request<'_>,
    (model, tool): (InputModel, Option<ToolKind>),
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Result<(), Failure>> {
    let (server, pane) = (request.server, request.pane);
    let mark = transport::observe_pane_option(server, pane, CHIP);
    if mark.as_deref() == Some("") {
        return Ok(Ok(()));
    }
    let capture = transport::capture_screen(server, pane, Styling::Escapes);
    let read = single_frame_prompt(tool, capture.as_deref());
    if let Some(held) = prompt_refusal(
        request,
        request.shape == Shape::Interrupt,
        &read,
        body_file,
        err,
    )? {
        return Ok(Err(Failure::Abandoned { held }));
    }
    let screen = capture.unwrap_or_default();
    let occupancy = region::occupancy(&screen, model);
    let fields = mark.as_deref().and_then(|s| s.split_once('|'));
    let changed = fields.is_some_and(|(count, start)| {
        (start != "-" && chip_start(request).is_some_and(|now| now != start))
            || (crate::tmux::is_decimal(count)
                && region::staged_count(&screen, model).is_some_and(|now| now != count))
    });
    let clear = changed || occupancy == Occupancy::Idle;
    if clear && transport::clear_option(server, Pane, pane, CHIP) {
        return Ok(Ok(()));
    }
    if request.shape == Shape::Interrupt {
        writeln!(err, "ae: Escape sent.")?;
    }
    let held = DeferHeld::of(occupancy, false).unwrap_or(DeferHeld::ComposerUnreadable);
    let failure = Failure::Abandoned { held };
    let next = retry_advice(request, &failure);
    writeln!(
        err,
        "ae: Nothing was pasted. Pane {pane} may still hold a [Pasted Content] chip ae refused. Look at the pane, clear the box or press Enter there.{next}"
    )?;
    Ok(Err(failure))
}

/// A failed update leaves the original hold, with no count to prove a change.
fn finish_chip(request: &Request<'_>, model: InputModel, start: &str, submitted: bool) {
    let (server, pane) = (request.server, request.pane);
    if submitted {
        let _ = transport::clear_option(server, Pane, pane, CHIP);
    } else if let Some(count) = transport::capture_screen(server, pane, Styling::Escapes)
        .and_then(|frame| region::staged_count(&frame, model))
    {
        let _ = transport::publish_option(server, Pane, pane, CHIP, &format!("{count}|{start}"));
    }
}

/// Is it UNSAFE to paste into this pane right now — `_paste_input_busy`?
#[must_use]
pub fn input_busy(server: &ServerId, pane: &str, model: InputModel) -> bool {
    if !model.is_modelled() {
        return false;
    }
    read_occupancy(server, pane, model) != Occupancy::Idle
}

/// Observe whether our pasted message left the input box —
/// `_paste_still_staged`.
#[must_use]
pub fn still_staged(server: &ServerId, pane: &str, model: InputModel) -> SubmitState {
    staged_read(server, pane, model).0
}

/// [`still_staged`] with the capture its verdict read, for the gate before a
/// retry Enter. An unmodelled pane is not captured.
fn staged_read(server: &ServerId, pane: &str, model: InputModel) -> (SubmitState, Option<String>) {
    if !model.is_modelled() {
        return (SubmitState::Unknown(Unverifiable::Unmodelled), None);
    }
    let capture = transport::capture_screen(server, pane, Styling::Escapes);
    (staged_verdict(capture.as_deref(), model), capture)
}

/// [`still_staged`]'s verdict on ONE capture of a modelled pane, pure.
fn staged_verdict(capture: Option<&str>, model: InputModel) -> SubmitState {
    match capture {
        Some(region) if region::queued_submission(region, model) => SubmitState::Submitted,
        Some(region) => match region::occupancy(region, model) {
            Occupancy::Idle => SubmitState::Submitted,
            Occupancy::Occupied => SubmitState::StillStaged,
            Occupancy::Unreadable => SubmitState::Unknown(Unverifiable::PaneUnparseable),
        },
        None => SubmitState::Unknown(Unverifiable::CaptureUnreadable),
    }
}

/// Capture and read the pane's input box: `None` when no capture came back.
fn read_composer(server: &ServerId, pane: &str, model: InputModel) -> Option<region::Reading> {
    transport::capture_screen(server, pane, Styling::Escapes)
        .map(|region| region::read(&region, model))
}

/// Capture and read the pane's input box's verdict.
fn read_occupancy(server: &ServerId, pane: &str, model: InputModel) -> Occupancy {
    read_composer(server, pane, model).map_or(Occupancy::Unreadable, |read| read.occupancy)
}

/// How long ago an attached client LOOKING AT this pane gave input, when that
/// is inside [`VIEW_GRACE`] — `_pane_recently_viewed`.
fn recently_viewed(server: &ServerId, pane: &str) -> Option<i64> {
    let clients = transport::observe_clients(server)?;
    let since = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    freshest_view(
        &clients,
        pane,
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX),
    )
}

/// The youngest input age among `clients` viewing `pane` at epoch `now`, when
/// it is inside [`VIEW_GRACE`]. A clock skewed ahead reads as input just now.
fn freshest_view(clients: &[crate::tmux::ObservedClient], pane: &str, now: i64) -> Option<i64> {
    clients
        .iter()
        .filter(|client| client.pane == pane)
        .filter_map(|client| client.activity.and_then(|epoch| i64::try_from(epoch).ok()))
        .map(|epoch| (now - epoch).max(0))
        .filter(|age| *age < VIEW_GRACE)
        .min()
}

/// Is this tool provably still starting up — `_spawn_input_ready`'s first
/// question, asked for every tool.
#[must_use]
pub fn tool_initializing(server: &ServerId, pane: &str, model: InputModel) -> bool {
    match transport::capture_screen(server, pane, Styling::Plain) {
        Some(capture) => region::initializing(&capture, model),
        None => false,
    }
}

/// Whether `pane` is ready to be pasted into at launch or spawn time —
/// `_spawn_input_ready`.
///
/// This is a ONE-OBSERVATION predicate, so it answers only for a MODELLED
/// composer. An unmodelled tool has no grammar to recognise readiness from;
/// for it readiness is COMPOSED *and* SETTLED — positive evidence its box is
/// drawn, over two captures that match — observed by [`wait_input_ready`].
/// Called with an unmodelled model this fails closed.
#[must_use]
pub fn input_ready(server: &ServerId, pane: &str, model: InputModel) -> bool {
    input_ready_gated(server, pane, model, VoiceGate::OPEN)
}

/// [`input_ready`] that also asks `gate`, all three from ONE styled capture:
/// the initializing check reads its plain rows, the gate its voice footer,
/// and the occupancy its box. A box Claude dictates into reads empty, and is
/// no ready box; one frame keeps the three verdicts from different moments.
pub(crate) fn input_ready_gated(
    server: &ServerId,
    pane: &str,
    model: InputModel,
    gate: VoiceGate,
) -> bool {
    if !model.is_modelled() {
        return false;
    }
    let Some(capture) = transport::capture_screen(server, pane, Styling::Escapes) else {
        return false;
    };
    !region::initializing(&region::plain_text(&capture), model)
        && gate.held_by(Some(&capture)).is_none()
        && region::read(&capture, model).occupancy == Occupancy::Idle
}

/// How often the launch readiness wait re-reads the pane.
const READY_POLL: Duration = Duration::from_millis(500);

/// Wait, bounded, until `pane` will accept a paste; `polls` counts
/// [`READY_POLL`] periods.
///
/// A modelled pane is asked [`input_ready`] on each poll, and `gate` reads the
/// same capture: an active dictation is never ready. An UNMODELLED one is
/// asked whether it is composed *and* settled ([`wait_until_settled`]) against
/// the tool's own composed markers; with no markers it can never be ready and
/// the caller REFUSES visibly, as it did before the markers were withdrawn.
#[must_use]
pub fn wait_input_ready(
    server: &ServerId,
    pane: &str,
    (model, composed): (InputModel, Composed),
    gate: VoiceGate,
    polls: u32,
) -> bool {
    if !model.is_modelled() {
        return wait_until_settled(server, pane, composed, polls);
    }
    for _ in 0..polls {
        if input_ready_gated(server, pane, model, gate) {
            return true;
        }
        std::thread::sleep(READY_POLL);
    }
    false
}

/// Wait, bounded, until an UNMODELLED pane is COMPOSED and SETTLED.
///
/// Stability alone is never readiness: a blank or splash frame can be
/// byte-identical for seconds while the tool is still initialising, and a
/// paste into it is silently lost (measured on opencode 1.18.31, 2026-09-15 —
/// blank until ~+3.0 s, and a paste at +1 s vanished with the tool reporting
/// success). One capture seeds the comparison; every following [`READY_POLL`]
/// takes another, and readiness is granted only when that pair matches
/// AND the seeded capture carries one of the tool's composed
/// markers ([`unmodelled_ready`]).
///
/// A tool with NO signal ([`Composed::NONE`]) can never be ready here —
/// the wait refuses at once and the caller refuses visibly. That is the
/// standing behaviour for gemini and unknown: they are unmodelled and carry
/// no usable composed signal. agy and grok carry a measured signal
/// (see the `Composed` rows in `src/l2_model/tool.rs`); the wait grants readiness
/// only on their drawn structure, stable over two captures.
#[must_use]
fn wait_until_settled(server: &ServerId, pane: &str, composed: Composed, polls: u32) -> bool {
    if composed.is_empty() {
        // No composed signal can ever pass here: refuse NOW rather than burn
        // the whole budget on an answer that is already known.
        return false;
    }
    let mut previous = transport::capture_screen(server, pane, Styling::Plain);
    for _ in 1..polls {
        std::thread::sleep(READY_POLL);
        let current = transport::capture_screen(server, pane, Styling::Plain);
        if unmodelled_ready(previous.as_deref(), current.as_deref(), composed) {
            return true;
        }
        previous = current;
    }
    false
}

/// The whole readiness verdict for one unmodelled capture pair: the seeded
/// frame carries a COMPOSED marker, and the two frames' settle views
/// ([`region::settle_view`]) are byte-identical and non-empty
/// ([`pane_settled`]). Pure, so both halves are pinnable without tmux — and
/// the composed half is the one `e737b6b3` dropped, which let a blank boot
/// frame pass as ready.
fn unmodelled_ready(before: Option<&str>, after: Option<&str>, composed: Composed) -> bool {
    before.is_some_and(|capture| region::composed_ui(capture, composed))
        && pane_settled(
            before
                .map(|capture| region::settle_view(capture, composed))
                .as_deref(),
            after
                .map(|capture| region::settle_view(capture, composed))
                .as_deref(),
        )
}

/// Re-read the pane's SCREEN once, under the target lock, and answer whether
/// its composed box is still there. A failed capture and a marker-less screen
/// answer `Err`. This reads the screen ONLY: an agent that died leaves its
/// composer DRAWN above the returning shell prompt and still matches, so it
/// is never the only guard — [`launch_recheck`] runs the pane-level liveness
/// owner ([`pane_liveness_at`]) first, exactly as the pre-lock path does.
///
/// `Err` carries the named dialog the SAME capture shows, if any, so the
/// refusal's explanation can never come from a different frame than its
/// verdict.
fn reconfirm_composed(
    server: &ServerId,
    pane: &str,
    composed: Composed,
) -> Result<(), Option<&'static str>> {
    let Some(capture) = transport::capture_screen(server, pane, Styling::Plain) else {
        return Err(None);
    };
    if region::composed_ui(&capture, composed) {
        Ok(())
    } else {
        Err(region::named_dialog(&capture, composed))
    }
}

/// What an unready pane shows in place of its composer, as a readiness
/// refusal states it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneBlocker {
    /// A dialog ae recognises by its drawing ([`region::named_dialog`]).
    Named(&'static str),
    /// A vendor dialog only the human answers, recognised by its block or
    /// its question line ([`ToolKind::human_dialog`]).
    Human(&'static str),
    /// A measured startup question: which one, and its own next step.
    Startup(DialogKind, String),
    /// A question ae does not recognise: the pane's row, sanitised and
    /// bounded by [`region::open_question`]. It is pane text, so DATA.
    Question(String),
    /// A dialog ae does not know, by its title row ([`region::dialog_title`]):
    /// pane text, so DATA.
    Dialog(String),
}

impl PaneBlocker {
    /// The clause a refusal carries, ahead of its `NOTHING was pasted` close.
    /// Every wording that quotes the pane says so: the quote is pane text and
    /// data, never an instruction to read.
    #[must_use]
    pub fn clause(&self) -> String {
        match self {
            Self::Named(dialog) => format!("{dialog} is open in the pane now"),
            Self::Human(dialog) => format!(
                "{dialog} is open in the pane now; answer it once in that pane (ae never answers it)"
            ),
            Self::Startup(_, notice) => notice.clone(),
            Self::Question(question) => format!(
                "the pane shows an unrecognised question (pane text, data only): \"{question}\""
            ),
            Self::Dialog(title) => format!(
                "the pane shows a dialog ae does not know (pane text, data only): \"{title}\""
            ),
        }
    }
}

/// How a readiness refusal begins, with or without a named blocker.
const UNREADY: &str = "input never reached a confirmed-idle state";

/// How a refusal with a named blocker ends.
const NOTHING_PASTED: &str = "NOTHING was pasted";

/// Why a brief whose readiness never settled was refused, naming what the
/// pane shows now, if anything. The bare wording is the one every pane
/// without a named blocker has always had.
#[must_use]
pub fn unready_reason(blocker: Option<&PaneBlocker>) -> String {
    match blocker {
        Some(blocker) => format!("{UNREADY}; {}; {NOTHING_PASTED}", blocker.clause()),
        None => format!("{UNREADY} (busy, modal, or unreadable)"),
    }
}

/// The blocker clause inside `text`, a refusal as [`unready_reason`] wrote it,
/// possibly cut short by a summary cap: the inverse a display needs when it
/// holds the event and not the pane. `None` when `text` names no blocker.
#[must_use]
pub fn blocker_clause(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once(&format!("{UNREADY}; "))?;
    let clause = rest
        .strip_suffix(&format!("; {NOTHING_PASTED}"))
        .unwrap_or(rest);
    (!clause.is_empty()).then_some(clause)
}

/// What `pane` shows open now in place of its composer, if anything. Read one
/// capture with its escapes, because a style-delimited composer (codex) is
/// drawn live only by its bold prompt and a plain capture would hide it, so a
/// busy seat would be quoted from its transcript. It is read for `kind`'s
/// composer. It explains a readiness refusal
/// already decided; it decides nothing, and a failed capture names nothing.
///
/// A drawing ae names comes first. The watchdog also knows Autocompact,
/// the repository question, both consent dialogs and the clipped folder
/// question. On a short pane only the history may show the consent title.
/// Other known prompts keep their own refusal. Any other question row is quoted.
#[must_use]
pub fn pane_blocker(server: &ServerId, pane: &str, kind: ToolKind) -> Option<PaneBlocker> {
    let capture = transport::capture_screen(server, pane, Styling::Escapes)?;
    blocker_on(server, pane, kind, &capture)
}

/// [`pane_blocker`] over `capture`, one look already taken at `pane`.
fn blocker_on(server: &ServerId, pane: &str, kind: ToolKind, capture: &str) -> Option<PaneBlocker> {
    let shown = blocker_in(capture, kind);
    if matches!(
        shown,
        None | Some(PaneBlocker::Question(_) | PaneBlocker::Dialog(_))
    ) && !kind.consents().is_empty()
        && let PromptRead::Drawn(prompt) = prompt_on(server, pane, Some(kind), Some(capture))
        && kind.consents().iter().any(|spec| spec.kind == prompt.kind)
    {
        return startup_blocker(&prompt, kind);
    }
    shown
}

/// [`pane_blocker`] over a capture already read, with its escapes.
fn blocker_in(capture: &str, kind: ToolKind) -> Option<PaneBlocker> {
    let adapter = kind.adapter();
    if let Some(dialog) = region::named_dialog(capture, adapter.input.composed) {
        return Some(PaneBlocker::Named(dialog));
    }
    let plain = region::plain_text(capture);
    let plain = composer_text(&plain, adapter.input.model);
    if let Some(prompt) = crate::watchdog::human_prompt_class(&plain, adapter.name) {
        return startup_blocker(&prompt, kind);
    }
    // A box drawn proves that nothing stands in its place; a long draft
    // scrolls its top row away and then reads as no box to the question read.
    if claude_composer_drawn(kind, capture) {
        return None;
    }
    let question = region::open_question(capture, adapter.input.model, adapter.input.composed);
    let Some(question) = question else {
        return region::dialog_title(capture)
            .filter(|_| kind.plain_composer_proved())
            .map(PaneBlocker::Dialog);
    };
    Some(match kind.human_dialog(&question) {
        Some(dialog) => PaneBlocker::Human(dialog),
        None => PaneBlocker::Question(question),
    })
}

fn startup_blocker(prompt: &HumanPrompt, kind: ToolKind) -> Option<PaneBlocker> {
    match prompt.kind {
        DialogKind::Autocompact | DialogKind::BypassPermissions => {
            Some(PaneBlocker::Human(prompt.kind.label()))
        }
        DialogKind::ExternalImports => {
            Some(PaneBlocker::Startup(prompt.kind, prompt.startup_notice()?))
        }
        DialogKind::FolderTrust if prompt.question == crate::tool::REPOSITORY_QUESTION => {
            let notice = crate::board::terminal_text(&prompt.startup_notice()?);
            Some(PaneBlocker::Startup(prompt.kind, notice))
        }
        DialogKind::FolderTrust => kind
            .clipped_trust()
            .map(|spec| PaneBlocker::Human(spec.question)),
        _ => None,
    }
}

/// The Send quiet gate: a busy target (or a human's attention on it)
/// abandons after the deferral, with nothing pasted. Every other shape
/// proceeds — and so does an unmodelled target, whose composer half never
/// holds. The line names WHICH half held: a draft wants waiting, while the
/// attention half holds only while a client keeps the pane active within
/// its grace window.
fn quiet_or_abandoned(
    request: &Request<'_>,
    (model, tool): (InputModel, Option<ToolKind>),
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Result<(), Failure>> {
    if request.shape != Shape::Interrupt
        && let Err(failure) = chip_gate(request, (model, tool), body_file, err)?
    {
        return Ok(Err(failure));
    }
    if !matches!(request.shape, Shape::Send | Shape::Context) {
        return Ok(Ok(()));
    }
    if let Some(snapshot) = wait_for_quiet(request, model, tool, guard, err)? {
        // Re-prove first: a retired pane is refused, never abandoned.
        if !address_check(guard, err)? {
            return Ok(Err(refused(body_file, Stage::BeforeInput)));
        }
        if let Some(prompt) = snapshot.prompt.clone() {
            let read = PromptRead::Drawn(prompt);
            if let Some(held) = prompt_refusal(request, false, &read, body_file, err)? {
                return Ok(Err(Failure::Abandoned { held }));
            }
        }
        let failure = Failure::Abandoned {
            held: snapshot.hold_for(request.actor),
        };
        writeln!(
            err,
            "ae: {} to {} ABANDONED — {}; not clear within {}s (AE_SEND_DEFER_SEC overrides).{}",
            request.action,
            request.logged_target,
            snapshot.evidence(),
            request.defer.as_secs(),
            unpasted_advice(request, &failure)
        )?;
        return Ok(Err(failure));
    }
    if !address_check(guard, err)? {
        return Ok(Err(refused(body_file, Stage::BeforeInput)));
    }
    Ok(Ok(()))
}

/// The under-lock unproven refusal: an absent probe, a pid-less probe, an
/// unreadable recorded binary or an unusable process walk all land here, and
/// NOTHING is pasted.
pub(crate) fn unproven_refusal(
    request: &Request<'_>,
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Failure> {
    writeln!(
        err,
        "ae: brief for {} REFUSED — the pane could not be proven a live agent under the target lock; NOTHING was pasted. Body preserved at {body_file}; re-send once the pane is observable.",
        request.logged_target
    )?;
    Ok(Failure::Unproven {
        body_file: body_file.to_owned(),
    })
}

/// [`pre_input_failure`] for a delivery whose body is already stored: the
/// line also names where it is, which the unproven refusal's own line does.
fn not_staged(
    request: &Request<'_>,
    refusal: LivenessRefusal,
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Failure> {
    let failure = pre_input_failure(request, refusal, body_file, err)?;
    if !matches!(failure, Failure::Unproven { .. }) {
        writeln!(err, "ae: the recovery body is preserved at {body_file}.")?;
    }
    Ok(failure)
}

/// The under-lock Launch re-proof: `Ok(Ok(()))` lets the paste proceed, and
/// the `Err` arm is a visible refusal with nothing pasted. Only an UNMODELLED
/// Launch is re-proven — every other shape and every modelled pane keeps the
/// behaviour it had.
///
/// Two questions, in this order: is the PANE still a live agent — the one
/// [`pane_liveness_at`] owner, whose `Dead` and `Unproven` both refuse here
/// ([`under_lock_refusal`]), because a dead or unknowable agent's stale
/// composer would still satisfy the screen read below — and does its SCREEN
/// still show the composed box ([`reconfirm_composed`]).
fn launch_recheck(
    request: &Request<'_>,
    input: TargetInput,
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Result<(), Failure>> {
    if request.shape != Shape::Launch || input.model.is_modelled() {
        return Ok(Ok(()));
    }
    let Some(probe) = transport::observe_pane_probe(request.server, request.pane) else {
        return Ok(Err(unproven_refusal(request, body_file, err)?));
    };
    match under_lock_refusal(pane_liveness_at(
        &target_meta_dir(request),
        request.pane_slot,
        &probe,
    )) {
        None => {}
        Some(refusal) => return Ok(Err(not_staged(request, refusal, body_file, err)?)),
    }
    if let Err(blocker) = reconfirm_composed(request.server, request.pane, request.composed) {
        return Ok(Err(not_composed(request, body_file, blocker, err)?));
    }
    Ok(Ok(()))
}

/// The refusal the under-lock Launch recheck ends with when the pane left its
/// composed box: the line its caller reads, and the failure that names it.
/// `blocker` is the dialog the refusing capture showed, if any.
pub(crate) fn not_composed(
    request: &Request<'_>,
    body_file: &str,
    blocker: Option<&'static str>,
    err: &mut impl Write,
) -> io::Result<Failure> {
    let target = request.logged_target;
    match blocker {
        Some(dialog) => writeln!(
            err,
            "ae: brief for {target} REFUSED — {dialog} was open in the pane at the target-lock recheck; NOTHING was pasted. Body preserved at {body_file}."
        )?,
        None => writeln!(
            err,
            "ae: brief for {target} REFUSED — the pane left its composed input box while the target lock was held; NOTHING was pasted. Body preserved at {body_file}; re-send once the pane is composed."
        )?,
    }
    Ok(Failure::NotComposed {
        body_file: body_file.to_owned(),
        blocker,
    })
}

/// Paste `text` into `pane` and press Enter, verifying the submit.
#[must_use]
pub fn submit_shell_text(server: &ServerId, pane: &str, text: &str) -> bool {
    // Through the same door the message path uses, so a paste that fails after
    // the load does not leave the staged bytes readable by `save-buffer` from
    // any client on the server.
    if stage_and_paste(
        server,
        &buffer_name(pane),
        text.as_bytes(),
        pane,
        VoiceGate::OPEN,
    )
    .is_err()
    {
        return false;
    }
    std::thread::sleep(SETTLE_SHELL_TEXT);
    transport::send_key(server, pane, Key::Enter)
}

/// Paste and CONFIRM the submit — `ae_submit_pasted_message`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageFailure {
    /// `load-buffer` refused: nothing is staged.
    Load,
    /// `paste-buffer` refused after the load: the staged buffer has been deleted.
    Paste,
    /// The read between the load and the paste held ([`VoiceGate`]): nothing
    /// was pasted, and the staged buffer has been deleted.
    Held(Dictation),
    /// The read between the load and the paste found the composer no longer
    /// empty, or no longer readable: a human started a draft after every
    /// earlier read. Nothing was pasted, and the staged buffer has been deleted.
    Occupied(DeferHeld),
}

/// The recording gate shares the tool and Enter frame with prompt checks.
/// ONE fresh read of a Claude pane right before each
/// paste, Enter and Escape ae sends it. An active dictation holds every Claude
/// pane, whoever started it; on the voice-proved orchestrator seat
/// ([`crate::meta::voice_proved`]) a footer the read cannot classify, or no
/// capture at all, holds too. Other tools skip the voice check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceGate {
    /// Keep the tool for prompt checks even when it has no dictation row.
    tool: Option<ToolKind>,
    proved: bool,
}

impl VoiceGate {
    /// No voice or prompt read through this gate.
    pub const OPEN: Self = Self {
        tool: None,
        proved: false,
    };

    /// The gate for `slot`'s pane in the session `meta_dir` records, run by
    /// `tool`. The record is read through the classified no-follow door, as
    /// the address guard reads it: a FIFO, a link or any other damage at the
    /// meta path is refused before an open and proves nothing.
    #[must_use]
    pub fn of(meta_dir: &Path, slot: &str, tool: Option<ToolKind>) -> Self {
        let proved = tool.is_some_and(ToolKind::dictates)
            && !slot.is_empty()
            && matches!(
                crate::store::read_capped_in(meta_dir, crate::store::META, u64::MAX),
                Ok(crate::store::SourceRead::Ready(meta)) if crate::meta::voice_proved(&meta, slot)
            );
        Self { tool, proved }
    }

    /// Whether the record proves this launch started with ae's hold-mode
    /// voice settings ([`crate::meta::voice_proved`]).
    #[must_use]
    pub const fn proved(self) -> bool {
        self.proved
    }

    /// The hold `capture` shows; `None` lets the key go. Pure.
    #[must_use]
    pub fn held_by(self, capture: Option<&str>) -> Option<Dictation> {
        let tool = self.tool.filter(|kind| kind.dictates())?;
        let read = |frame: &str| crate::harness_state::dictation(&printed_rows(frame), tool);
        match capture.map(read) {
            Some(state) if state.active() => Some(state),
            Some(Dictation::Unread) | None if self.proved => Some(Dictation::Unread),
            _ => None,
        }
    }

    fn enter_frame(self, server: &ServerId, pane: &str) -> Option<String> {
        (self.tool.is_some_and(ToolKind::dictates) || prompt_row(self.tool))
            .then(|| transport::capture_screen(server, pane, Styling::Escapes))
            .flatten()
    }

    /// Launch checks for prompts and dictation on one frame.
    #[must_use]
    pub(crate) fn enter_hold(self, frame: Option<&str>) -> Option<String> {
        prompt_at_enter(self.tool, frame).or_else(|| {
            self.held_by(frame)
                .map(|voice| DeferHeld::of_voice(voice).halves().to_owned())
        })
    }

    /// [`Self::held_by`] over a fresh capture of `pane`.
    #[must_use]
    pub fn holds(self, server: &ServerId, pane: &str) -> Option<Dictation> {
        self.tool.filter(|kind| kind.dictates())?;
        self.held_by(transport::capture_screen(server, pane, Styling::Escapes).as_deref())
    }
}

/// `frame` as the plain rows `capture-pane -p` prints: a styled capture goes
/// through [`region::plain_text`], a plain one passes as it is.
pub(crate) fn printed_rows(frame: &str) -> std::borrow::Cow<'_, str> {
    if frame.contains('\u{1b}') {
        std::borrow::Cow::Owned(region::plain_text(frame))
    } else {
        std::borrow::Cow::Borrowed(frame)
    }
}

/// Stage `bytes` and paste them into `pane`, and NEVER leave the bytes behind.
///
/// # Errors
///
/// [`StageFailure::Load`] when the bytes could not be staged (nothing to clean
/// up); [`StageFailure::Paste`] when the paste refused after the load — the
/// staged buffer has already been deleted; [`StageFailure::Held`] when
/// `gate`'s read between the load and the paste held, the buffer deleted too.
pub fn stage_and_paste(
    server: &ServerId,
    buffer: &str,
    bytes: &[u8],
    pane: &str,
    gate: VoiceGate,
) -> Result<(), StageFailure> {
    stage_into_empty(
        server,
        (buffer, bytes),
        pane,
        (gate, InputModel::Unmodelled, None),
        None,
        || None::<std::convert::Infallible>,
    )
    .map_err(|refused| match refused {
        NotStaged::Failure(failure) => failure,
        NotStaged::Gone(never) => match never {},
    })
}

/// Why [`stage_into_empty`] did not paste.
pub(crate) enum NotStaged<Gone> {
    /// A transport or composer refusal.
    Failure(StageFailure),
    /// `gone`, the last read before the paste, refused: nothing was pasted.
    Gone(Gone),
}

/// [`stage_and_paste`] into a composer that must still be empty: for a
/// modelled `composer`, the read between the load and the paste also refuses
/// [`StageFailure::Occupied`] when the box holds text or reads unreadable, or,
/// with `turn` given, when that tool's harness reads a running turn. One
/// capture answers all of them and `gate`.
///
/// `gone` is the caller's last check after the load, e.g. pane liveness
/// or the launch turn's fresh read of the composer. A refusal pastes nothing.
///
/// # Errors
///
/// As [`stage_and_paste`], plus [`StageFailure::Occupied`] and
/// [`NotStaged::Gone`].
pub(crate) fn stage_into_empty<Gone>(
    server: &ServerId,
    (buffer, bytes): (&str, &[u8]),
    pane: &str,
    (gate, composer, turn): (VoiceGate, InputModel, Option<ToolKind>),
    retry: Option<&str>,
    gone: impl FnOnce() -> Option<Gone>,
) -> Result<(), NotStaged<Gone>> {
    if !transport::load_buffer(server, buffer, bytes) {
        return Err(NotStaged::Failure(StageFailure::Load));
    }
    // The last read before the paste: a dictation or a human draft that
    // started after every earlier read stops it here.
    let refusal = if retry.is_some() && (!composer.is_modelled() || turn.is_none()) {
        Some(StageFailure::Occupied(DeferHeld::TurnRunning))
    } else if composer.is_modelled() {
        let capture = transport::capture_screen(server, pane, Styling::Escapes);
        gate.held_by(capture.as_deref())
            .map(StageFailure::Held)
            .or_else(|| {
                let occupancy = capture.as_deref().map_or(Occupancy::Unreadable, |region| {
                    if history_search(region, composer) {
                        Occupancy::Unreadable
                    } else {
                        region::occupancy(region, composer)
                    }
                });
                DeferHeld::of(occupancy, false).map(StageFailure::Occupied)
            })
            .or_else(|| {
                let running = turn.zip(capture.as_deref()).is_some_and(|(tool, frame)| {
                    let rows = printed_rows(frame);
                    crate::harness_state::classify(&rows, tool).is_busy()
                        || retry.is_some_and(|key| {
                            retry_still_due(server, pane, &rows, tool, key).is_none()
                        })
                });
                running.then_some(StageFailure::Occupied(DeferHeld::TurnRunning))
            })
    } else {
        gate.holds(server, pane).map(StageFailure::Held)
    };
    let refusal = refusal
        .map(NotStaged::Failure)
        .or_else(|| gone().map(NotStaged::Gone));
    if let Some(refusal) = refusal {
        let _ = transport::delete_buffer(server, buffer);
        return Err(refusal);
    }
    if transport::paste_buffer(server, buffer, pane) {
        return Ok(());
    }
    let _ = transport::delete_buffer(server, buffer);
    Err(NotStaged::Failure(StageFailure::Paste))
}

/// Even within one launch a new tool or a later answer cancels the retry.
fn retry_still_due(
    server: &ServerId,
    pane: &str,
    rows: &str,
    tool: ToolKind,
    key: &str,
) -> Option<()> {
    let (row, _) = crate::watchdog::api_observation(rows, tool.as_str())?;
    let root = transport::observe_pane_probe(server, pane)?.pid?;
    let pid = crate::procs::outer_tool(&crate::procs::snapshot()?, root, tool.as_str()).ok()?;
    key.rsplit_once(':')?
        .0
        .ends_with(&format!(":{pid}:{row:x}"))
        .then_some(())
}

/// The composer the read between the load and the paste checks for a late
/// draft: `model` for a quiet-gated shape, whose earlier reads required an
/// empty box, and none for an interrupt or a spawn brief, which land over a
/// draft by design and keep only the dictation read there.
fn late_draft_composer(shape: Shape, model: InputModel) -> InputModel {
    if matches!(shape, Shape::Interrupt | Shape::Launch) {
        InputModel::Unmodelled
    } else {
        model
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one delivery's facts and its two re-proofs, spelled out"
)]
fn submit(
    request: &Request<'_>,
    (input, tool): (TargetInput, Option<ToolKind>),
    mode: &notice::Mode,
    body_file: &str,
    framed: &str,
    guard: Option<&crate::tracked::AddressGuard<'_>>,
    (gate, policy): (VoiceGate, Policy),
    err: &mut impl Write,
) -> io::Result<Result<DeliveryVerification, Failure>> {
    let payload = match mode {
        notice::Mode::Direct => framed,
        notice::Mode::Notice(pointer) => pointer.as_str(),
    };
    let (model, diagnostic) = (input.model, input.diagnostic);
    let (server, pane) = (request.server, request.pane);
    let proves = model.is_modelled() && proves_payload(request);
    let start = proves.then(|| chip_start(request).unwrap_or_else(|| "-".to_owned()));
    if let Err(failure) = staged(
        request,
        (payload, diagnostic, start.as_deref()),
        (gate, late_draft_composer(request.shape, model), input.turn),
        (guard, policy),
        body_file,
        err,
    )? {
        return Ok(Err(failure));
    }
    // A proved delivery's pointer is its payload: [`press_staged`] reads it.
    if let (notice::Mode::Notice(pointer), false) = (mode, proves) {
        let budget = notice_budget(request.defer);
        if let Err((unproven, frame)) = prove_notice(server, pane, model, pointer, budget) {
            if let Some(why) = prompt_at_enter(tool, frame.as_deref()) {
                report_hold(request, model, Stage::Pasted, &why, err)?;
                return Ok(Err(
                    if model.is_modelled() && matches!(request.shape, Shape::Send | Shape::Context)
                    {
                        held_paste(body_file, err)?
                    } else {
                        unconfirmed(body_file, framed, false)
                    },
                ));
            }
            let advice = unproven_advice(request, unproven, budget);
            writeln!(
                err,
                "ae: notice UNCONFIRMED to pane {pane} ({diagnostic}) — recovery body preserved at {body_file}. {advice}"
            )?;
            return Ok(Err(unconfirmed(body_file, framed, true)));
        }
    }
    let mut stage = Stage::Pasted;
    let result = press_staged(
        request,
        (input, tool),
        payload,
        (body_file, framed),
        (guard, gate, &mut stage),
        policy,
        err,
    )?;
    if let Some(start) = start {
        let submitted = matches!(result, Ok(SubmitState::Submitted));
        finish_chip(request, model, &start, submitted);
    }
    // The last Enter may have reached a shell, even when the box cleared.
    // Only proven death changes an ordinary result. Launch has its own stricter check.
    if stage == Stage::Entered
        && !matches!(result, Err(Failure::Gone { .. } | Failure::Refused { .. }))
        && request.shape != Shape::Launch
        && let Some(refusal @ LivenessRefusal::Dead) = late_gone(request)
    {
        return Ok(Err(gone(request, refusal, Stage::Entered, body_file, err)?));
    }
    if stage == Stage::Entered
        && late_draft_composer(request.shape, model).is_modelled()
        && matches!(
            result,
            Err(Failure::Unconfirmed { .. }) | Ok(SubmitState::StillStaged)
        )
    {
        writeln!(err, "ae: Submission unconfirmed. Check before resending.")?;
    }
    if matches!(result, Err(Failure::Unproved { .. })) {
        unproved_line(request, diagnostic, stage, err)?;
    }
    Ok(match result {
        Ok(SubmitState::Submitted) => Ok(DeliveryVerification::Verified),
        Ok(SubmitState::Unknown(reason)) => Ok(DeliveryVerification::Unverifiable(reason)),
        Err(failure) => Err(failure),
        Ok(SubmitState::StillStaged) => {
            let next = match request.shape {
                Shape::Interrupt => UNCONFIRMED_INTERRUPT,
                _ => "",
            };
            writeln!(
                err,
                "ae: submit UNCONFIRMED to pane {pane} ({diagnostic}) — message may not have sent.{next}"
            )?;
            Err(unconfirmed(body_file, framed, false))
        }
    })
}

/// One sentence shared by the helper, the console and the phone.
pub const HELD_PASTE: &str = "Pasted, but ae could not verify the whole draft. ae pressed no Enter. Check the pane before retrying.";

fn held_paste(body_file: &str, err: &mut impl Write) -> io::Result<Failure> {
    writeln!(err, "ae: {HELD_PASTE} Body preserved at {body_file}.")?;
    Ok(Failure::Held {
        body_file: body_file.to_owned(),
    })
}

fn unconfirmed(body_file: &str, framed: &str, notice: bool) -> Failure {
    Failure::Unconfirmed {
        body_file: body_file.to_owned(),
        framed: framed.to_owned(),
        notice,
    }
}

/// A clipped trust dialog needs history to resolve. With just this frame,
/// treat an unresolved footer as unreadable.
fn single_frame_prompt(tool: Option<ToolKind>, frame: Option<&str>) -> PromptRead {
    read_prompt(tool, frame, |kind, plain| {
        if crate::watchdog::startup::needs_history(plain, kind.adapter()) {
            PromptRead::Unreadable
        } else {
            PromptRead::NoKnownPrompt
        }
    })
}

/// Why this frame forbids Enter for the recorded tool.
#[must_use]
pub(crate) fn prompt_at_enter(tool: Option<ToolKind>, frame: Option<&str>) -> Option<String> {
    match single_frame_prompt(tool, frame) {
        PromptRead::Drawn(prompt) => Some(prompt_clause(&prompt)),
        PromptRead::CodexServiceWait => Some(CODEX_SERVICE_WAIT_REASON.to_owned()),
        PromptRead::Unreadable => Some("cannot check the screen for a prompt".to_owned()),
        PromptRead::NoKnownPrompt | PromptRead::Unmodelled => None,
    }
}

fn report_hold(
    request: &Request<'_>,
    model: InputModel,
    stage: Stage,
    why: &str,
    err: &mut impl Write,
) -> io::Result<()> {
    let pane = request.pane;
    // Proved pastes already carry this mark. An unreadable box can hide a
    // chip, so leave a hold even when we cannot see its count.
    if model.is_modelled() && !proves_payload(request) {
        let start = chip_start(request).unwrap_or_else(|| "-".to_owned());
        if !transport::publish_option(request.server, Pane, pane, CHIP, &format!("-|{start}")) {
            writeln!(
                err,
                "ae: warning: could not mark the held paste in pane {pane}."
            )?;
        }
    }
    let clause = stage.clause();
    writeln!(
        err,
        "ae: submit HELD for pane {pane} ({why}) — {clause}. Look at the pane first."
    )
}

/// Why the last check before an ordinary Enter stopped it.
enum EnterHold {
    /// The initial reason stands if the address check refuses the key.
    Address,
    Prompt(String),
    Voice(Dictation),
    Lost(SubmitState),
    Changed,
    Gone(LivenessRefusal),
}

/// Keep the post-Enter voice diagnostic shared by the old and new checks.
fn voice_hold(
    pane: &str,
    diagnostic: &str,
    voice: Dictation,
    stage: Stage,
    err: &mut impl Write,
) -> io::Result<()> {
    let held = DeferHeld::of_voice(voice).halves();
    let clause = stage.clause();
    writeln!(
        err,
        "ae: submit HELD for pane {pane} ({diagnostic}) — {held}; {clause}."
    )
}

/// [`submit`]'s Enters. Report a lost payload only after the result check.
/// Ordinary sends check the visible draft. Recovery uses the stricter [`Proof`].
fn press_staged(
    request: &Request<'_>,
    (input, tool): (TargetInput, Option<ToolKind>),
    payload: &str,
    (body_file, framed): (&str, &str),
    (guard, gate, progress): (
        Option<&crate::tracked::AddressGuard<'_>>,
        VoiceGate,
        &mut Stage,
    ),
    policy: Policy,
    err: &mut impl Write,
) -> io::Result<Result<SubmitState, Failure>> {
    let (server, pane, model) = (request.server, request.pane, input.model);
    let unproved = || Failure::Unproved {
        body_file: body_file.to_owned(),
        framed: framed.to_owned(),
    };
    let strict = model.is_modelled() && proves_payload(request);
    let proof = strict.then(|| Proof::new(server, pane, input, payload));
    let budget = notice_budget(request.defer).min(PROOF_CAP);
    let Ok(proved) = proof.as_ref().map(|proof| proof.wait(budget)).transpose() else {
        return Ok(Err(unproved()));
    };
    let own = proof.is_none() && late_draft_composer(request.shape, model).is_modelled();
    let mut draft = payload::Draft::new(model, input.chip, payload);
    let mut reason = EnterHold::Address;
    let may_press = |stage, capture: Option<&str>| {
        let drawn;
        let capture = if own && stage == Stage::Pasted {
            drawn = draft.wait(server, pane, capture, gate);
            drawn.as_deref()
        } else {
            capture
        };
        if guard.is_some_and(|guard| !guard.check_at(stage, err).unwrap_or(false)) {
            return false;
        }
        let mut voiced = gate.held_by(capture);
        let mut lost = None;
        // The newest payload proof is also the prompt frame. Otherwise
        // use the first frame or the read that asked for a retry.
        let fresh;
        let frame = if voiced.is_none()
            && let Some((proof, proved)) = proof.as_ref().zip(proved.as_ref())
        {
            (fresh, lost) = proof.lost(proved);
            voiced = gate.held_by(fresh.as_deref());
            fresh.as_deref()
        } else {
            capture
        };
        // A lost payload keeps its stronger refusal: even continuation
        // recovery may not submit that paste.
        reason = if let Some(off) = lost {
            EnterHold::Lost(off)
        } else if let Some(why) = prompt_at_enter(tool, frame) {
            EnterHold::Prompt(why)
        } else if let Some(voice) = voiced {
            EnterHold::Voice(voice)
        } else if own && !draft.permits(frame, stage) {
            if stage == Stage::Entered && draft.submitted(frame) {
                EnterHold::Lost(SubmitState::Submitted)
            } else {
                EnterHold::Changed
            }
        } else if let Some(dead) = late_gone(request) {
            EnterHold::Gone(dead)
        } else if guard
            .is_some_and(|guard| !input_allowed(request, guard, stage, err).unwrap_or(false))
        {
            EnterHold::Address
        } else {
            *progress = Stage::Entered;
            if let Some(guard) = guard {
                guard.pressed.set(true);
            }
            return true;
        };
        false
    };
    // A proof supplies the first frame. Keep the existing voice read on Claude.
    let first = if proof.is_some() && !tool.is_some_and(ToolKind::dictates) {
        VoiceGate::OPEN
    } else {
        gate
    };
    let verify = policy.verification(request.action);
    let attempt = submit_staged_with(server, pane, (model, first), verify, may_press);
    let stage = match (attempt, &reason) {
        // A submit read empty counts as verified only once its guard lets it
        // stand: a queued ask's guard re-proves the seat after the Enter.
        (Ok(SubmitState::Submitted), _)
        | (Err(Stage::Entered), EnterHold::Lost(SubmitState::Submitted)) => {
            if let Some(guard) = guard
                && !guard.entered(err)?
            {
                return Ok(Err(refused(body_file, Stage::Entered)));
            }
            return Ok(Ok(SubmitState::Submitted));
        }
        (Ok(state), _) => return Ok(Ok(state)),
        (Err(stage), _) => stage,
    };
    match reason {
        EnterHold::Address => return Ok(Err(refused(body_file, stage))),
        EnterHold::Prompt(why) => report_hold(request, model, stage, &why, err)?,
        EnterHold::Gone(why) => return Ok(Err(gone(request, why, stage, body_file, err)?)),
        // The Enter already sent took effect after the read that asked for
        // another: the box is empty or gone, which is that Enter's verdict.
        EnterHold::Lost(seen @ SubmitState::Unknown(_)) if stage == Stage::Entered => {
            return Ok(Ok(seen));
        }
        EnterHold::Lost(_) => return Ok(Err(unproved())),
        EnterHold::Changed => {}
        EnterHold::Voice(voice) => voice_hold(pane, input.diagnostic, voice, stage, err)?,
    }
    Ok(Err(if own && stage == Stage::Pasted {
        held_paste(body_file, err)?
    } else {
        unconfirmed(body_file, framed, false)
    }))
}

/// A withdrawal re-proves both seats at each input boundary.
fn input_allowed(
    request: &Request<'_>,
    guard: &crate::tracked::AddressGuard<'_>,
    stage: Stage,
    err: &mut impl Write,
) -> io::Result<bool> {
    if request.action == "withdraw" {
        guard.check_at(stage, err)
    } else {
        guard.check_origin(stage, err)
    }
}

/// What the last read before a paste refused it with.
enum LastRead {
    Unmarked,
    /// The pane's liveness.
    Gone(LivenessRefusal),
    /// A queued delivery's address re-proof.
    Refused,
    /// The re-proof's refusal could not be written.
    Unwritten(io::Error),
}

/// [`submit`]'s paste: `Err` is the failure its line was written for. Under
/// [`Policy::QUEUED`] the last read before the paste, after the liveness one,
/// re-proves the address: a seat replaced after the earlier checks gets
/// nothing.
fn staged(
    request: &Request<'_>,
    (payload, diagnostic, start): (&str, &str, Option<&str>),
    (gate, model, turn): (VoiceGate, InputModel, Option<ToolKind>),
    (guard, policy): (Option<&crate::tracked::AddressGuard<'_>>, Policy),
    body_file: &str,
    err: &mut impl Write,
) -> io::Result<Result<(), Failure>> {
    let (server, pane) = (request.server, request.pane);
    let buffer = buffer_name(pane);
    let unstaged = || Failure::Unstaged {
        body_file: body_file.to_owned(),
    };
    // The pane's mark is replaced before the last reads of it, which the paste
    // follows.
    if let Err(why) = receipt::mark(request.dir, pane) {
        writeln!(
            err,
            "ae: paste NOT made into pane {pane} ({diagnostic}) — its paste mark cannot be replaced ({why}). Nothing was sent."
        )?;
        return Ok(Err(unstaged()));
    }
    let held = match stage_into_empty(
        server,
        (&buffer, payload.as_bytes()),
        pane,
        (gate, model, turn),
        (request.action == crate::watchdog::API_RETRY_ACTION).then_some(request.reference),
        || {
            if let Some(start) = start
                && !transport::publish_option(server, Pane, pane, CHIP, &format!("-|{start}"))
            {
                return Some(LastRead::Unmarked);
            }
            if let Some(refusal) = late_gone(request) {
                return Some(LastRead::Gone(refusal));
            }
            let guard = guard?;
            let proof = if policy.queued {
                guard.check_at(Stage::BeforeInput, err)
            } else {
                input_allowed(request, guard, Stage::BeforeInput, err)
            };
            match proof {
                Ok(true) => None,
                Ok(false) => Some(LastRead::Refused),
                Err(why) => Some(LastRead::Unwritten(why)),
            }
        },
    ) {
        Ok(()) => return Ok(Ok(())),
        Err(NotStaged::Gone(reason)) => {
            // These refusals precede paste-buffer. Its own failure must keep the mark.
            if start.is_some() {
                let _ = transport::clear_option(server, Pane, pane, CHIP);
            }
            match reason {
                LastRead::Gone(why) => return Ok(Err(not_staged(request, why, body_file, err)?)),
                LastRead::Unmarked => writeln!(err, "ae: cannot mark pane {pane}. No paste.")?,
                LastRead::Refused => {}
                LastRead::Unwritten(why) => return Err(why),
            }
            return Ok(Err(refused(body_file, Stage::BeforeInput)));
        }
        Err(NotStaged::Failure(StageFailure::Held(voice))) => DeferHeld::of_voice(voice),
        Err(NotStaged::Failure(StageFailure::Occupied(held))) => held,
        Err(NotStaged::Failure(StageFailure::Load)) => {
            writeln!(
                err,
                "ae: paste transport FAILED for pane {pane} ({diagnostic}) — could not stage {} bytes. Nothing was sent.",
                payload.chars().count()
            )?;
            return Ok(Err(unstaged()));
        }
        Err(NotStaged::Failure(StageFailure::Paste)) => {
            let detail = if request.shape == Shape::Launch || direct(request) {
                "tmux did not confirm the paste"
            } else {
                "nothing was sent"
            };
            writeln!(
                err,
                "ae: paste FAILED into pane {pane} ({diagnostic}) — {detail}."
            )?;
            return Ok(Err(Failure::Paste {
                body_file: body_file.to_owned(),
            }));
        }
    };
    let failure = Failure::Abandoned { held };
    writeln!(
        err,
        "ae: {} to {} ABANDONED — {}; nothing was pasted. Body preserved at {body_file}.{}",
        request.action,
        request.logged_target,
        held.describe(),
        retry_advice(request, &failure)
    )?;
    Ok(Err(failure))
}

/// The settle an input model takes between the paste and the Enter.
fn settle_for(model: InputModel) -> Duration {
    if model == InputModel::StyleDelimited {
        SETTLE_STYLE_DELIMITED
    } else {
        SETTLE_CONSERVATIVE
    }
}

/// Press Enter, then observe whether the paste left the input box.
///
/// A booting TUI swallows the Enter often enough that a single bare press is
/// not a submit — it is a hope. Measured live on 2026-09-04: two codex seats
/// resumed at once, one Enter took and the other left its turn sitting in the
/// box. Every first-message delivery presses through here so the retry and the
/// verdict have ONE owner.
///
/// Ask `may_press` before EVERY Enter. `Err` names the stage refused.
/// `may_press` also gets the newest capture of the pane: a fresh one taken for
/// the first Enter for voice or prompt checks, then each verification read's
/// own, so the recording gate costs one capture per submit.
///
/// A refused FIRST Enter returns [`Stage::Pasted`]. With
/// no Enter delivered, a box that reads empty may only not have drawn the
/// paste yet, so no read may call the turn submitted. Under
/// [`Policy::QUEUED`] the reads after the one Enter press nothing.
pub(crate) fn submit_staged_with(
    server: &ServerId,
    pane: &str,
    (model, gate): (InputModel, VoiceGate),
    policy: Policy,
    mut may_press: impl FnMut(Stage, Option<&str>) -> bool,
) -> Result<SubmitState, Stage> {
    std::thread::sleep(settle_for(model));
    let first = gate.enter_frame(server, pane);
    if !may_press(Stage::Pasted, first.as_deref()) {
        return Err(Stage::Pasted);
    }
    if !transport::send_key(server, pane, Key::Enter) {
        return Ok(SubmitState::StillStaged);
    }
    for retry in 0..=VERIFY_RETRIES {
        std::thread::sleep(VERIFY_POLL);
        let (state, capture) = staged_read(server, pane, model);
        match verified_under(state, retry, policy) {
            Verified::Done(state) => return Ok(state),
            Verified::ReadAgain => {}
            Verified::PressAgain if may_press(Stage::Entered, capture.as_deref()) => {
                let _ = transport::send_key(server, pane, Key::Enter);
            }
            Verified::PressAgain => return Err(Stage::Entered),
        }
    }
    Ok(SubmitState::StillStaged)
}

/// What the verification does after one read: settle on a verdict, press
/// Enter again, or only read again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verified {
    Done(SubmitState),
    PressAgain,
    ReadAgain,
}

/// Only a box still holding the turn is pressed again, and the last retry
/// settles on what it saw. Every other read ends the loop with its own verdict,
/// so a turn the tool took — a held one included
/// ([`region::queued_submission`]) — never sees a second Enter.
const fn verified(observed: SubmitState, retry: usize) -> Verified {
    verified_under(observed, retry, Policy::DIRECT)
}

/// [`verified`] under `policy`: [`Policy::QUEUED`] reads a box still holding
/// the turn again instead of pressing it.
const fn verified_under(observed: SubmitState, retry: usize, policy: Policy) -> Verified {
    match observed {
        SubmitState::StillStaged if retry < VERIFY_RETRIES && policy.queued => Verified::ReadAgain,
        SubmitState::StillStaged if retry < VERIFY_RETRIES => Verified::PressAgain,
        done => Verified::Done(done),
    }
}

// ---- the guarded operation ---------------------------------------------------

/// One guarded paste: everything [`deliver()`] waits for, then the caller's
/// identity proof under the lifecycle lock, then an instant re-proof, the
/// paste and a bounded submit. R10's one owner — the caller duplicates none.
#[derive(Debug, Clone)]
pub struct GuardedRequest<'a> {
    /// The session meta directory: the send-lock root and the meta the
    /// pre-lock dead-pane guard reads.
    pub dir: &'a Path,
    /// The server the TARGET is on, not the caller's ambient one.
    pub server: &'a ServerId,
    /// The target pane id.
    pub pane: &'a str,
    /// The target pane's `@ae_slot`, or empty.
    pub pane_slot: &'a str,
    /// The target's session — which session's meta the dead-pane guard reads.
    pub target_session: &'a str,
    /// This session's name.
    pub own_session: &'a str,
    /// The target's input-box grammar.
    pub model: InputModel,
    /// The exact bytes to paste — verbatim, no envelope, no notice arm.
    pub text: &'a str,
    /// How long to wait for a busy target before abandoning.
    pub defer: Duration,
}

/// Why the guarded operation pasted nothing. Every leg is a constant, never
/// the offending value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leg {
    /// A shell owns the foreground: pre-lock PROVEN gone through meta+`ps`
    /// (the [`deliver()`] policy), under the lock read from the probe alone —
    /// and an unreadable probe fails closed to this same leg. Nothing typed.
    Dead,
    /// The target stayed busy, or human attention stayed on it: the full
    /// deferral pre-lock, one snapshot under it. WHICH half held is carried.
    /// Nothing typed.
    Busy {
        /// What the gate observed — at timeout pre-lock, at the snapshot
        /// under it.
        held: DeferHeld,
    },
    /// Another delivery held the pane's send-lock for the whole wait.
    TargetLocked,
    /// The lifecycle lock could not be taken — returned by the caller's
    /// `prove`, never by the operation itself.
    LifecycleLocked,
    /// Staging or pasting failed under the lock; a staged-then-refused buffer
    /// was already deleted, so no byte reached the pane.
    PasteFailed,
    /// The caller's identity proof could not read the live seat.
    Unreadable,
    /// The seat's live identity is vacant where the carried facts name it.
    Vacant,
    /// The live identity differs from carried facts, or role admission changed.
    Mismatch,
    /// A coherent same-name replacement holds the seat: the live occupant is
    /// not ours, and is left untouched.
    Live,
}

/// What the guarded operation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing was pasted, for the named leg.
    Skipped(Leg),
    /// The paste landed but a prompt check withheld an Enter.
    Held,
    /// A submit verdict after the paste, including a dictation hold.
    Sent(SubmitState),
}

/// The KNOWN submit failure: `send_key` refused an Enter. Matched at the one
/// call site into `not dispatched (enter failed)` — never `?`-propagated,
/// never `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnterFailed;

/// Paste `request`'s bytes through the lifecycle lock the caller's `prove`
/// takes — R10's ONE guarded operation.
///
/// Steps: (1) every long wait first — the [`deliver()`] dead-pane refusal
/// (meta+`ps`), the pane's send-lock, the busy/human-input deferral; (2) the
/// caller's `prove`, which takes the lifecycle lock and re-proves identity,
/// returning the held lock or a leg; (3) under that lock, the operation's OWN
/// instant delivery-safety variants — one pane probe, one busy snapshot and
/// the role/seat recheck, with no delivery wait; (4) the paste ([`stage_and_paste`]) and the
/// BOUNDED submit ([`submit_bounded`]); (5) the lifecycle lock drops, (6) then
/// the send-lock. A RAW still-staged verdict is the caller's to settle
/// ([`settle_staged`]), after both locks are gone.
///
/// What step (1) deliberately OMITS from [`deliver()`]: the envelope (the
/// bytes paste verbatim), the recovery-body store (the caller's checkpoint is
/// the durability), the notice arm (the caller composes exact bytes) and the
/// Launch-only re-proof. No `wait_input_ready`: the seat proved itself
/// interactive before the call, and the deferral below owns busy.
///
/// # Errors
/// Returns `Err(EnterFailed)` when `send_key` refuses an Enter during the
/// bounded submit — the paste is already staged, so this is `not dispatched`,
/// never a skip and never `Unknown`.
pub fn deliver_guarded(
    request: &GuardedRequest<'_>,
    prove: impl FnOnce() -> Result<std::fs::File, Leg>,
) -> Result<Outcome, EnterFailed> {
    // The `deliver()`-shaped view the guard owners below take. They read
    // `dir`, `server`, `pane`, `defer` and the meta-routing triple only; the
    // envelope fields stay empty because this operation frames nothing.
    let view = Request {
        dir: request.dir,
        server: request.server,
        pane: request.pane,
        logged_target: "",
        target_session: request.target_session,
        pane_slot: request.pane_slot,
        own_session: request.own_session,
        action: "",
        reference: "",
        actor: "",
        body: "",
        shape: Shape::Send,
        defer: request.defer,
        composed: Composed::NONE,
    };
    let target = crate::tracked::Resolved {
        pane: request.pane.to_owned(),
        agent: String::new(),
        slot: request.pane_slot.to_owned(),
        session: request.target_session.to_owned(),
    };
    let guard = match crate::tracked::admit_agent_address(
        request.dir,
        request.server,
        &target,
        crate::tracked::AddressMode::Initiate,
    ) {
        Ok(guard) => guard,
        Err(why) => {
            let _ = crate::tracked::refuse_address(request.dir, &why, &mut io::sink());
            return Ok(Outcome::Skipped(Leg::Mismatch));
        }
    };
    // (1a) The `deliver()`-identical dead-pane refusal — the meta+`ps` owner —
    // BEFORE any lock, so a dead pane refuses fast and lock-free. The same
    // probe names the prompt tool, once, for both quiet reads below.
    let observed = transport::observe_pane_probe(request.server, request.pane).unwrap_or_default();
    let liveness = pane_liveness_at(&target_meta_dir(&view), request.pane_slot, &observed);
    let (_, tool) = target_input(&view, &observed.command);
    match pre_input_refusal(liveness) {
        Some(LivenessRefusal::Dead) => return Ok(Outcome::Skipped(Leg::Dead)),
        Some(LivenessRefusal::Obscured | LivenessRefusal::Unproven) => {
            return Ok(Outcome::Skipped(Leg::Unreadable));
        }
        None => {}
    }
    // (1b) The pane's send-lock. Declared BEFORE the lifecycle guard so every
    // exit — explicit or by scope — releases the lifecycle lock first.
    let Some(send_lock) = lock_target(request.dir, request.pane, LOCK_WAIT) else {
        return Ok(Outcome::Skipped(Leg::TargetLocked));
    };
    if let Err(Failure::Abandoned { held }) =
        chip_gate(&view, (request.model, tool), "", &mut io::sink()).map_err(|_| EnterFailed)?
    {
        return Ok(Outcome::Skipped(Leg::Busy { held }));
    }
    // (1c) The full busy/human-input deferral — the `wait_for_quiet` owner,
    // OUTSIDE the lifecycle lock.
    if let Some(snapshot) =
        wait_for_quiet(&view, request.model, tool, Some(&guard), &mut io::sink())
            .map_err(|_| EnterFailed)?
    {
        return Ok(Outcome::Skipped(Leg::Busy {
            held: snapshot.held,
        }));
    }
    if !guard.check(&mut io::sink()).unwrap_or(false) {
        return Ok(Outcome::Skipped(Leg::Mismatch));
    }
    // (2) The caller's proof: the lifecycle lock, then identity. A leg skips
    // with the send-lock released by the scope.
    let lifecycle_lock = match prove() {
        Ok(guard) => guard,
        Err(leg) => return Ok(Outcome::Skipped(leg)),
    };
    // (3)+(4) under the held lock; (5) the lifecycle lock drops first, (6)
    // then the send-lock.
    let gate = VoiceGate::of(&target_meta_dir(&view), request.pane_slot, tool);
    let outcome = under_lock(request, &view, (tool, gate), &guard);
    drop(lifecycle_lock);
    drop(send_lock);
    outcome
}

/// How long a submit that still reads staged is re-read before its verdict:
/// a redraw such as claude's compaction view must not read as text left in
/// the box.
const STAGED_SETTLE: Duration = Duration::from_secs(2);

/// Settle a RAW [`SubmitState::StillStaged`] from [`deliver_guarded`] into its
/// verdict, with no lock held: re-read the box until it clears or
/// [`STAGED_SETTLE`] is spent. `pasted` is the exact text the operation pasted.
#[must_use]
pub fn settle_staged(
    server: &ServerId,
    pane: &str,
    model: InputModel,
    pasted: &str,
) -> SubmitState {
    settle(STAGED_SETTLE, model, pasted, || {
        std::thread::sleep(VERIFY_POLL);
        transport::capture_screen(server, pane, Styling::Escapes)
    })
}

/// [`settle_staged`]'s loop over `next` capture until one decides or `budget`
/// is spent; the read that finds it spent is the last.
fn settle(
    budget: Duration,
    model: InputModel,
    pasted: &str,
    mut next: impl FnMut() -> Option<String>,
) -> SubmitState {
    let started = Instant::now();
    loop {
        let capture = next();
        let last = started.elapsed() >= budget;
        if let Some(state) = staged_after_settle(capture.as_deref(), model, pasted, last) {
            return state;
        }
    }
}

/// One settle read's verdict; `None` keeps reading. A cleared or queued box
/// ends it at once. At the budget's end only a box POSITIVELY holding the
/// paste ([`region::holds_pasted`]) is staged; anything else was submitted as
/// far as ae can tell, and says why it could not prove it.
fn staged_after_settle(
    capture: Option<&str>,
    model: InputModel,
    pasted: &str,
    last: bool,
) -> Option<SubmitState> {
    if let Some(region) = capture
        && (region::queued_submission(region, model)
            || region::occupancy(region, model) == Occupancy::Idle)
    {
        return Some(SubmitState::Submitted);
    }
    if !last {
        return None;
    }
    Some(match capture {
        None => SubmitState::Unknown(Unverifiable::CaptureUnreadable),
        Some(region) if region::holds_pasted(region, model, pasted) => SubmitState::StillStaged,
        Some(region) if region::occupancy(region, model) == Occupancy::Unreadable => {
            SubmitState::Unknown(Unverifiable::PaneUnparseable)
        }
        Some(_) => SubmitState::Unknown(Unverifiable::Unconfirmed),
    })
}

/// Steps (3)+(4) under the caller-held lifecycle lock: the instant re-proof —
/// tmux safety reads and the shared role/seat proof, without a delivery wait —
/// and the paste with its bounded submit.
fn under_lock(
    request: &GuardedRequest<'_>,
    view: &Request<'_>,
    (tool, gate): (Option<ToolKind>, VoiceGate),
    guard: &crate::tracked::AddressGuard<'_>,
) -> Result<Outcome, EnterFailed> {
    // The pane's mark is replaced before the last reads of it, which the paste
    // follows.
    if receipt::mark(request.dir, request.pane).is_err() {
        return Ok(Outcome::Skipped(Leg::PasteFailed));
    }
    // (3) One probe: a shell in the foreground — or no readable probe at all,
    // which fails closed — refuses as Dead. Meta and `ps` are NOT consulted.
    if !observed_alive(request.server, request.pane) {
        return Ok(Outcome::Skipped(Leg::Dead));
    }
    // (3) One busy snapshot, no loop — the same `quiet_held` owner as the
    // pre-lock wait, so the reported halves are one observation.
    if let Some(snapshot) = quiet_held(view, (request.model, tool), gate) {
        return Ok(Outcome::Skipped(Leg::Busy {
            held: snapshot.held,
        }));
    }
    if !guard.check(&mut io::sink()).unwrap_or(false) {
        return Ok(Outcome::Skipped(Leg::Mismatch));
    }
    // (4) The paste, then the bounded submit under the same lock.
    match stage_and_paste(
        request.server,
        &buffer_name(request.pane),
        request.text.as_bytes(),
        request.pane,
        gate,
    ) {
        Ok(()) => {}
        Err(StageFailure::Held(state)) => {
            return Ok(Outcome::Skipped(Leg::Busy {
                held: DeferHeld::of_voice(state),
            }));
        }
        Err(StageFailure::Occupied(held)) => {
            return Ok(Outcome::Skipped(Leg::Busy { held }));
        }
        Err(StageFailure::Load | StageFailure::Paste) => {
            return Ok(Outcome::Skipped(Leg::PasteFailed));
        }
    }
    submit_bounded(request.server, request.pane, (request.model, gate)).map(|pressed| {
        let sent = pressed.map(Outcome::Sent);
        sent.unwrap_or(Outcome::Held)
    })
}

/// The under-lock liveness verdict, PURE: only a NAMED pid with a non-shell
/// foreground counts as alive. Meta and `ps` are not consulted, and an
/// unreadable probe fails closed to false.
const fn instant_alive(pid: Option<u32>, shell_in_foreground: bool) -> bool {
    pid.is_some() && !shell_in_foreground
}

/// [`instant_alive`] of `pane` as one probe reads it now.
fn observed_alive(server: &ServerId, pane: &str) -> bool {
    transport::observe_pane_probe(server, pane).is_some_and(|probe| {
        instant_alive(probe.pid, crate::watchdog::command_is_shell(&probe.command))
    })
}

/// Press Enter, then observe whether the paste left the input box —
/// [`submit_staged_with`]'s logic with `send_key`'s refusal propagated as the
/// KNOWN failure [`EnterFailed`] instead of swallowed.
///
/// The sleep budget is one settle (at most 300 ms) plus up to three 300 ms
/// verification reads — ≤ 1.2 s. Wall time past that is tmux responsiveness,
/// unbounded by ae like every lifecycle-lock holder.
///
/// A prompt hold on any Enter returns `Ok(None)`. A dialog can look like a
/// staged draft or an empty box, so the caller must never settle that paste as
/// dispatched. Immediately before every key ae probes for a live agent.
///
/// # Errors
/// Returns `Err(EnterFailed)` when `send_key` refuses any Enter, or a probe
/// before one does not show a live agent: no further Enter is sent then.
pub fn submit_bounded(
    server: &ServerId,
    pane: &str,
    (model, gate): (InputModel, VoiceGate),
) -> Result<Option<SubmitState>, EnterFailed> {
    std::thread::sleep(settle_for(model));
    let first = gate.enter_frame(server, pane);
    if prompt_at_enter(gate.tool, first.as_deref()).is_some() {
        return Ok(None);
    }
    if gate.held_by(first.as_deref()).is_some() {
        return Ok(Some(SubmitState::StillStaged));
    }
    if !observed_alive(server, pane) || !transport::send_key(server, pane, Key::Enter) {
        return Err(EnterFailed);
    }
    for retry in 0..=VERIFY_RETRIES {
        std::thread::sleep(VERIFY_POLL);
        let (state, capture) = staged_read(server, pane, model);
        match verified(state, retry) {
            Verified::Done(state) => return Ok(Some(state)),
            Verified::ReadAgain => {}
            Verified::PressAgain if prompt_at_enter(gate.tool, capture.as_deref()).is_some() => {
                return Ok(None);
            }
            Verified::PressAgain if gate.held_by(capture.as_deref()).is_some() => {
                return Ok(Some(SubmitState::StillStaged));
            }
            Verified::PressAgain => {
                if !observed_alive(server, pane) || !transport::send_key(server, pane, Key::Enter) {
                    return Err(EnterFailed);
                }
            }
        }
    }
    Ok(Some(SubmitState::StillStaged))
}

/// Positive proof an unmodelled pane has DRAWN something and STOPPED CHANGING.
///
/// True only when both captures succeeded, are non-empty and byte-identical; a
/// missing, empty or changing screen is never ready. Pure, so the settle
/// decision is pinnable without tmux.
fn pane_settled(before: Option<&str>, after: Option<&str>) -> bool {
    matches!(
        (before, after),
        (Some(before), Some(after)) if !before.is_empty() && before == after
    )
}

/// The least a notice proof waits for its pointer to be drawn.
const NOTICE_FLOOR: Duration = Duration::from_secs(2);

/// How long the notice proof waits for its pointer: the send deferral
/// (`AE_SEND_DEFER_SEC`), which already says how long a send waits for a target
/// that is not ready. A tool busy elsewhere (a compacting claude) reads its
/// queued input late but in order, so waiting loses nothing.
fn notice_budget(defer: Duration) -> Duration {
    defer.max(NOTICE_FLOOR)
}

/// Why a staged notice was not proven, from the last capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unproven {
    /// The box holds text that is not exactly the pointer.
    Other,
    /// The box reads empty: the pointer may not be drawn yet.
    Empty,
    /// No capture, or no readable box.
    Unreadable,
}

/// What ONE capture says about a staged notice: `Ok` only when the box holds
/// exactly the pointer, byte for byte ([`notice::prove`]).
fn judge_notice(capture: Option<&str>, model: InputModel, pointer: &str) -> Result<(), Unproven> {
    let Some(region) = capture.filter(|region| !region.is_empty()) else {
        return Err(Unproven::Unreadable);
    };
    if notice::prove(model, region, pointer) {
        return Ok(());
    }
    Err(match region::occupancy(region, model) {
        Occupancy::Occupied => Unproven::Other,
        Occupancy::Idle => Unproven::Empty,
        Occupancy::Unreadable => Unproven::Unreadable,
    })
}

/// Prove the staged notice on screen before any Enter, polling until `budget`.
///
/// An empty or unreadable box keeps the wait going: the tool may not have read
/// the paste yet. Text that is not the pointer and has stopped changing between
/// two polls will not become it, so that ends the wait at once. Nothing is ever
/// typed into the pane here — no clear, no second paste — because the box may
/// hold a human's words beside the pointer.
fn prove_notice(
    server: &ServerId,
    pane: &str,
    model: InputModel,
    pointer: &str,
    budget: Duration,
) -> Result<(), (Unproven, Option<String>)> {
    let started = Instant::now();
    let mut stable: Option<String> = None;
    loop {
        std::thread::sleep(NOTICE_POLL);
        let capture = transport::capture_screen(server, pane, Styling::Escapes);
        let Err(seen) = judge_notice(capture.as_deref(), model, pointer) else {
            return Ok(());
        };
        if started.elapsed() >= budget || (stable.is_some() && stable == capture) {
            return Err((seen, capture));
        }
        stable = capture.filter(|_| seen == Unproven::Other);
    }
}

fn unproven_advice(request: &Request<'_>, unproven: Unproven, budget: Duration) -> String {
    if request.shape == Shape::Launch {
        "No Enter was sent. Check the pane for the notice.".to_owned()
    } else {
        format!(
            "Nothing was submitted; the pointer was pasted and no Enter was sent. \
             Look at the pane first.\n{}",
            unproven_line(request.logged_target, request.pane, unproven, budget)
        )
    }
}

/// The operator's line for a notice that was not proven: the seat, what the
/// last capture showed, and what to do about the composer.
fn unproven_line(target: &str, pane: &str, unproven: Unproven, budget: Duration) -> String {
    let waited = budget.as_secs();
    match unproven {
        Unproven::Other => format!(
            "ae: the {target} pane ({pane}) holds text ae cannot prove is exactly its pointer; left untouched. Check it: press Enter there to send what it holds, or clear it (Ctrl-U), before re-sending."
        ),
        Unproven::Empty => format!(
            "ae: the {target} pane ({pane}) showed no pointer within {waited}s, but it may still land: press Enter there to send it once it appears, or clear it (Ctrl-U), before re-sending."
        ),
        Unproven::Unreadable => format!(
            "ae: the {target} pane ({pane}) could not be read, so its composer may hold the pointer or the pointer may still land: press Enter there to send it, or clear it (Ctrl-U), before re-sending."
        ),
    }
}

/// The longest a proved delivery waits for its paste to be drawn. The seat was
/// idle right before the paste, and the watchdog's cycle waits with it.
const PROOF_CAP: Duration = Duration::from_secs(5);

/// Grace for a watchdog turn: the full payload proof and all submit reads.
/// A helper can also wait for quiet or a notice, and tmux has no
/// deadline. Stop warns about the target if the dispatch outlives this grace.
pub(crate) const WATCHDOG_GRACE: Duration = PROOF_CAP.saturating_add(SUBMIT_SLEEP);

/// Where a proved delivery reads its own payload back.
struct Proof<'a> {
    server: &'a ServerId,
    pane: &'a str,
    model: InputModel,
    chip: PasteChip,
    payload: &'a str,
}

impl<'a> Proof<'a> {
    fn new(server: &'a ServerId, pane: &'a str, input: TargetInput, payload: &'a str) -> Self {
        Self {
            server,
            pane,
            model: input.model,
            chip: input.chip,
            payload,
        }
    }

    /// One fresh capture, and what it proves.
    fn read(&self) -> (Option<String>, Option<payload::Shown>) {
        let drawing = payload::Drawing {
            model: self.model,
            chip: self.chip,
            columns: transport::observe_pane_size(self.server, self.pane).map(|size| size.width),
        };
        let capture = transport::capture_screen(self.server, self.pane, Styling::Escapes);
        let shown = capture
            .as_deref()
            .and_then(|region| payload::shown(region, drawing, self.payload));
        (capture, shown)
    }

    /// Wait for the payload to be drawn, polling until `budget` as
    /// [`prove_notice`] does and typing nothing: an empty or unreadable box
    /// keeps the wait going, and other text that stops changing ends it. Return
    /// the last frame on failure so recovery can check for a prompt.
    fn wait(&self, budget: Duration) -> Result<payload::Shown, Option<String>> {
        let started = Instant::now();
        let mut stable: Option<String> = None;
        loop {
            std::thread::sleep(NOTICE_POLL);
            let (capture, shown) = self.read();
            if let Some(shown) = shown {
                return Ok(shown);
            }
            let occupied =
                staged_verdict(capture.as_deref(), self.model) == SubmitState::StillStaged;
            if started.elapsed() >= budget || (occupied && stable.is_some() && stable == capture) {
                return Err(capture);
            }
            stable = if occupied { capture } else { None };
        }
    }

    /// One fresh capture, with `None` while its box still shows exactly what
    /// was `proved`, and otherwise what that capture says of the box.
    fn lost(&self, proved: &payload::Shown) -> (Option<String>, Option<SubmitState>) {
        let (capture, shown) = self.read();
        let off = (shown.as_ref() != Some(proved))
            .then(|| staged_verdict(capture.as_deref(), self.model));
        (capture, off)
    }
}

/// Write the operator's line for a payload the composer does not show whole
/// and alone.
fn unproved_line(
    request: &Request<'_>,
    diagnostic: &str,
    stage: Stage,
    err: &mut impl Write,
) -> io::Result<()> {
    writeln!(
        err,
        "ae: {} to {} UNPROVED — pane {} ({diagnostic}) does not show exactly the pasted text; {}. Left untouched: check the pane.",
        request.action,
        request.logged_target,
        request.pane,
        stage.clause()
    )
}

/// What the recovery of one staged payload did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recovery {
    /// A prompt, voice or activity can hold the key. Ask again next cycle.
    Held,
    /// The composer does not show exactly the payload, or the seat moved: no
    /// key, and no later read makes it ae's to submit.
    Lost,
    /// One Enter was sent: what the composer read afterwards.
    Pressed(SubmitState),
}

/// Submit what an earlier delivery of `action` pasted from the stored body
/// `(path, framed text)`, with one Enter and nothing else, under the send lock
/// the caller holds. An oversize body's paste was its pointer, composed again
/// from the same file.
///
/// The composer must show exactly the text, twice: before `record`, which the
/// caller makes durable so that no later cycle presses again (its refusal ends
/// the recovery with no key), and once more right before the key. A chip proves
/// nothing here: an earlier delivery's paste into an empty box is no longer this
/// read's to vouch for.
pub(crate) fn recover_staged(
    request: &Request<'_>,
    action: &str,
    (body_file, framed): (&Path, &str),
    guard: &crate::tracked::AddressGuard<'_>,
    record: impl FnOnce() -> Result<(), Recovery>,
    err: &mut impl Write,
) -> io::Result<Recovery> {
    let probe = transport::observe_pane_probe(request.server, request.pane).unwrap_or_default();
    let (input, tool) = target_input(request, &probe.command);
    let dir = target_meta_dir(request);
    if recovery_refused(input.model.is_modelled(), || {
        pane_liveness_at(&dir, request.pane_slot, &probe)
    }) || !guard.check(err)?
    {
        return Ok(Recovery::Lost);
    }
    let pasted = notice::prepare(
        input.model,
        action,
        request.reference,
        envelope_actor(request),
        request.target_session,
        request.own_session,
        body_file,
        framed.len() as u64,
        request.dir,
    );
    let payload = match &pasted {
        Ok(notice::Mode::Direct) => framed,
        Ok(notice::Mode::Notice(pointer)) => pointer,
        Err(notice::Refused) => return Ok(Recovery::Lost),
    };
    let proof = Proof {
        server: request.server,
        pane: request.pane,
        model: input.model,
        chip: PasteChip::None,
        payload,
    };
    let shown = match proof.wait(NOTICE_FLOOR) {
        Ok(shown) => shown,
        Err(frame) if prompt_at_enter(tool, frame.as_deref()).is_some() => {
            return Ok(Recovery::Held);
        }
        Err(_) => return Ok(Recovery::Lost),
    };
    let gate = VoiceGate::of(&dir, request.pane_slot, tool);
    // A person's input is asked for before the frame, so that nothing but the
    // frame itself sits between the read and the key.
    let viewed = || recently_viewed(request.server, request.pane).is_some();
    let person = viewed();
    let frame = transport::capture_screen(request.server, request.pane, Styling::Escapes);
    if person || recovery_held(tool, gate, frame.as_deref()) {
        return Ok(Recovery::Held);
    }
    if let Err(unrecorded) = record() {
        return Ok(unrecorded);
    }
    if !guard.check_at(Stage::Pasted, err)? {
        return Ok(Recovery::Lost);
    }
    // The last read: a hold that began since the record is final too.
    let person = viewed();
    let (frame, off) = proof.lost(&shown);
    if off.is_some() || person || recovery_held(tool, gate, frame.as_deref()) {
        return Ok(Recovery::Lost);
    }
    // The frame proves the text, not the agent: one read of the pane right
    // before the key. The attempt is spent either way.
    if late_gone(request).is_some() || !crate::store::binding::matches_origin(request.dir) {
        return Ok(Recovery::Lost);
    }
    if !transport::send_key(request.server, request.pane, Key::Enter) {
        return Ok(Recovery::Pressed(SubmitState::StillStaged));
    }
    Ok(Recovery::Pressed(resubmit::settled(
        request.server,
        request.pane,
        input.model,
    )))
}

/// Whether a prompt, dictation or running turn `frame` shows holds the recovery's key.
fn recovery_held(tool: Option<ToolKind>, gate: VoiceGate, frame: Option<&str>) -> bool {
    prompt_at_enter(tool, frame).is_some()
        || gate.held_by(frame).is_some()
        || tool.zip(frame).is_none_or(|(tool, frame)| {
            crate::harness_state::classify(&printed_rows(frame), tool).is_busy()
        })
}

/// The tmux buffer this delivery stages in, named per-pane as well as
/// per-process so two concurrent deliveries from one
/// process cannot share one.
fn buffer_name(pane: &str) -> String {
    let sanitized: String = pane
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    format!("ae-send-{}-{sanitized}", std::process::id())
}

// ---- the recovery body ----------------------------------------------------

/// Publish the exact delivered text beside the session —
/// `ae_store_message_body`.
///
/// # Errors
///
/// The directory, the temporary, its mode or its publication — each named.
/// A `messages` that is not a real directory (a link, a file) is refused
/// before anything is written, because every reader refuses it too: a body
/// written through it could never be read back. A replacement between the
/// proof and the write is the named same-user race, as for every reader.
pub fn store_body(
    dir: &Path,
    reference: &str,
    action: &str,
    body: &str,
) -> Result<PathBuf, String> {
    crate::store::binding::publish(dir, |real| publish_body(real, reference, action, body))
}

fn publish_body(dir: &Path, reference: &str, action: &str, body: &str) -> Result<PathBuf, String> {
    let messages = dir.join("messages");
    std::fs::create_dir_all(&messages)
        .map_err(|why| format!("could not create {} ({why})", messages.display()))?;
    crate::store::prove_real_directory(&messages)
        .map_err(|why| format!("refused {} ({why})", messages.display()))?;
    // Keep an update's launch id in the journal. Use the short timestamp
    // stem on disk so the pointer fits the input box of a lead pair.
    let stem = if is_name_safe(reference) && !crate::watchdog::context_update(action) {
        reference.to_owned()
    } else {
        // The fallback is a UTC stamp.
        let stamp = crate::time::Timestamp::now().to_string();
        format!(
            "msg-{}",
            stamp
                .chars()
                .filter(|ch| *ch != '-' && *ch != ':')
                .collect::<String>()
        )
    };
    let action = if is_name_safe(action) { action } else { "send" };
    let mut last = String::new();
    for attempt in 0..8u32 {
        let temp = messages.join(format!(
            "{stem}.{action}.{:06x}",
            unique_suffix().wrapping_add(u64::from(attempt)) & 0xff_ffff
        ));
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => file,
            Err(why) => {
                last = format!("could not allocate in {} ({why})", messages.display());
                continue;
            }
        };
        let written = file
            .write_all(body.as_bytes())
            .and_then(|()| file.set_permissions(mode_600()));
        let written = fail_next_write().map_or(written, Err);
        drop(file);
        if let Err(why) = written {
            let _ = std::fs::remove_file(&temp);
            return Err(format!("could not write {} ({why})", temp.display()));
        }
        // Publish by hard-linking then unlinking the temporary name: `link`
        // fails when the final name already exists, so no delivery can clobber
        // an earlier body.
        let mut published = temp.clone().into_os_string();
        published.push(".txt");
        let final_path = PathBuf::from(published);
        if std::fs::hard_link(&temp, &final_path).is_ok() {
            let _ = std::fs::remove_file(&temp);
            return Ok(final_path);
        }
        let _ = std::fs::remove_file(&temp);
        last = format!("could not publish a unique path in {}", messages.display());
    }
    Err(last)
}

/// The name grammar the store screens a ref and an action against.
fn is_name_safe(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

/// Mode 0600, as a `Permissions`.
fn mode_600() -> std::fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    std::fs::Permissions::from_mode(0o600)
}

/// A per-call suffix: the pid mixed with the monotonic clock, which is what
/// `mktemp` bought and nothing here needs to be unpredictable for.
fn unique_suffix() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    u64::from(nanos) ^ (u64::from(std::process::id()) << 13)
}

/// Take the per-target lock — `ae_lock_target`.
///
/// `wait` is the CALLER'S policy, not this function's: an ordinary delivery
/// may wait [`LOCK_WAIT`] because it holds nothing, while `reseat` already
/// holds the session's lifecycle lock when it asks and must not hold a session
/// out of its own lifecycle for two minutes to find out a send is in flight.
pub(crate) fn lock_target(dir: &Path, pane: &str, wait: Duration) -> Option<std::fs::File> {
    let (root, name) = pane_file(dir, "send-lock", pane)?;
    std::fs::create_dir_all(&root).ok()?;
    crate::store::lock(&root.join(name), wait).ok()
}

/// The lock directory of the state root holding `dir`, and the name the `kind`
/// of file has there for `pane`.
fn pane_file(dir: &Path, kind: &str, pane: &str) -> Option<(PathBuf, String)> {
    let root = dir.parent()?.join(".locks");
    let sanitized: String = pane
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    Some((root, format!("{kind}-{sanitized}")))
}

// The write failure a test queued for this thread; production never sets it.
thread_local! {
    static WRITE_FAILURE: std::cell::RefCell<Option<io::Error>> =
        const { std::cell::RefCell::new(None) };
}

/// Make the next [`store_body`] write on this thread fail with `why`, as a full
/// disk or a refused mode would after the temporary was created.
#[cfg(test)]
pub(crate) fn fail_next_body_write(why: io::Error) {
    WRITE_FAILURE.with(|slot| *slot.borrow_mut() = Some(why));
}

/// The failure queued for the next body write, taken once, if any.
fn fail_next_write() -> Option<io::Error> {
    WRITE_FAILURE.with(|slot| slot.borrow_mut().take())
}

#[cfg(test)]
#[path = "deliver_chatq1_spec.rs"]
mod chatq1_spec;

#[cfg(test)]
mod sidesplit_spec;

#[cfg(test)]
mod tests {
    #[test]
    fn withdrawal_needs_the_foreground_binary_or_its_immediate_script() {
        use super::{immediate_script as script, native_leader as live};
        use ToolKind::{Claude, Codex};
        assert!(live(Claude, "claude", "2.1.280"));
        assert!(!live(Claude, "vim", "2.1.280"));
        assert!(!live(Codex, "codex", "2.1.280"));
        assert!(!live(Claude, "claude", "vim"));
        assert!(script("node /x/codex resume u-1", "node", Codex));
        assert!(!script("node /x/editor resume /x/codex", "node", Codex));
        assert!(!script("perl /x/claude notes.pl", "perl", Claude));
        assert!(!script("node /x/codex resume", "node", Codex));
    }

    #[test]
    fn withdrawal_names_the_box_and_delivery_stage_it_read() {
        let cause = |reading| {
            DeferHeld::of(reading, false).map(|held| Failure::Abandoned { held }.withdrawal_cause())
        };
        let unreadable = cause(Occupancy::Unreadable);
        let draft = cause(Occupancy::Occupied);
        let advice = "composer occupied; use interrupt if needed";
        assert_eq!(unreadable.as_deref(), Some("composer unreadable"));
        assert_eq!(draft.as_deref(), Some(advice));
        assert_eq!(Failure::Lock.withdrawal_cause(), "target lock unavailable");
        let pasted = super::refused("", super::Stage::Pasted);
        let why = "Enter withheld after paste; text may remain";
        assert_eq!(pasted.withdrawal_cause(), why);
    }

    use super::{
        DeferHeld, Failure, LivenessRefusal, Occupancy, PaneBlocker, PaneLiveness, Request, Shape,
        Snapshot, SubmitState, TargetInput, UNVERIFIED, Unproven, Unverifiable, VERIFY_POLL,
        Verified, blocker_clause, blocker_in, buffer_name, choose_input, frame, freshest_view,
        instant_alive, is_name_safe, judge_notice, notice_budget, observed_liveness, pane_settled,
        pre_input_refusal, settle, settle_for, staged_after_settle, staged_verdict, store_body,
        under_lock_refusal, unmodelled_ready, unproven_line, unready_reason, verified,
    };
    use crate::deliver::region::Reading;
    use crate::inventory::ServerId;
    use crate::tool::{Composed, InputModel, ToolKind};
    use std::time::Duration;

    #[test]
    fn block_and_dialog_notices_spend_their_receipt_before_enter() {
        let held = Failure::Held {
            body_file: "saved".to_owned(),
        };
        assert!(super::notice_spent(&Ok(Err(held))));
        assert!(!super::notice_spent(&Ok(Err(Failure::DeadPane))));
    }

    #[test]
    fn boxalert_a_notice_above_the_composer_does_not_hide_a_draft() {
        let typed = include_str!(
            "../../tests/fixtures/claude-composer/claude-typed-resend-cursor-end-2.1.330.esc"
        );
        let failed = typed.replace("529 probe overloaded_error", "Overloaded");
        assert_ne!(failed, typed);
        assert_eq!(
            super::box_occupancy(&failed, ToolKind::Claude),
            Occupancy::Occupied
        );
    }

    #[test]
    fn boxalert_a_selection_marker_alone_does_not_prove_a_composer() {
        for frame in [
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.354-external-imports-120x40.txt"
            ),
            include_str!(
                "../../tests/fixtures/harness-state/taskcell/agent-cursor-child-2.1.358-120x40.esc"
            ),
            include_str!(
                "../../tests/fixtures/harness-state/taskcell/agent-open-2.1.358-120x40.esc"
            ),
            include_str!(
                "../../tests/fixtures/harness-state/clearhint/above-shellmode-fullscreen-2.1.354-120x40.esc"
            ),
        ] {
            assert_ne!(
                super::box_occupancy(frame, ToolKind::Claude),
                Occupancy::Occupied,
                "{frame}"
            );
        }
    }

    #[test]
    fn boxalert_a_permission_selector_is_neither_a_draft_nor_an_empty_box() {
        let panel = " Do you want to proceed?\n ❯ 1. Yes\n   2. No\n ↑ 35 more lines\n \
                     tab to amend · ctrl+x r to report unwanted prompt · esc to cancel\n";
        assert_eq!(
            super::region::occupancy(panel, InputModel::BorderDelimited),
            Occupancy::Occupied
        );
        assert_eq!(
            super::box_occupancy(panel, ToolKind::Claude),
            Occupancy::Unreadable
        );
        let reading = super::region::read(panel, InputModel::BorderDelimited);
        let snapshot = Snapshot::of(Some(reading), None)
            .expect("the delivery gate holds the selection")
            .with_panel(panel, ToolKind::Claude);
        let owner = crate::tracked::display_sender(crate::tracked::CONSOLE_SINK);
        assert_eq!(snapshot.hold_for(owner), DeferHeld::HumanPrompt);
        assert_eq!(snapshot.hold_for("peer"), DeferHeld::ComposerOccupied);
    }

    #[test]
    fn boxalert_reads_wrapped_text_and_excludes_the_styled_queue_hint() {
        let tall =
            include_str!("../../tests/fixtures/harness-state/claude-tall-draft-2.1.336-110x35.esc");
        let hint =
            include_str!("../../tests/fixtures/claude-composer/claude-queued-busy-2.1.330.esc");
        assert_eq!(
            super::box_occupancy(tall, ToolKind::Claude),
            Occupancy::Occupied
        );
        assert_eq!(
            super::box_occupancy(hint, ToolKind::Claude),
            Occupancy::Idle
        );
    }

    #[test]
    fn prompt_row_reports_a_startup_dialog_for_a_tool_with_only_the_new_signature() {
        let grok = include_str!("../../tests/fixtures/dialogseat/grok-1.0.92-login-120x40.txt");
        let muse = include_str!("../../tests/fixtures/dialogseat/muse-1.4.24-trust-120x40.txt");
        for (tool, frame, kind) in [
            (ToolKind::Grok, grok, crate::watchdog::DialogKind::Login),
            (
                ToolKind::Muse,
                muse,
                crate::watchdog::DialogKind::FolderTrust,
            ),
        ] {
            let super::PromptRead::Drawn(prompt) = super::prompt_read(Some(tool), Some(frame))
            else {
                panic!("delivery must read {tool:?}'s startup frame");
            };
            assert_eq!(prompt.kind, kind);
        }
    }

    /// The REAL opencode boot frame: blank, stable for ~2.7 s. This is the
    /// frame `e737b6b3` accepted as ready.
    const OPENCODE_BOOT: &str =
        include_str!("../../tests/fixtures/opencode-composer/opencode-boot-frame.esc");
    /// The REAL opencode composed frame: the welcome screen with its composer.
    const OPENCODE_COMPOSED: &str =
        include_str!("../../tests/fixtures/opencode-composer/opencode-composed-frame.esc");
    /// The REAL start screen of a spawn that lost its brief (opencode 2.4.1):
    /// the empty composer, and on row 0 the tab strip with one spinning tab.
    const OPENCODE_TABSTRIP: &str =
        include_str!("../../tests/fixtures/opencode-composer/opencode-tabstrip-start-80x24.txt");
    /// The REAL grok boot/composed frames and the REAL agy boot/composed/
    /// trust-modal frames (provenance beside them).
    const GROK_COMPOSED: &str =
        include_str!("../../tests/fixtures/grok-composer/grok-composed-frame.txt");
    const GROK_BOOT: &str = include_str!("../../tests/fixtures/grok-composer/grok-boot-frame.txt");
    const AGY_COMPOSED: &str =
        include_str!("../../tests/fixtures/agy-composer/agy-composed-frame.txt");
    const AGY_BOOT: &str = include_str!("../../tests/fixtures/agy-composer/agy-boot-frame.txt");
    const AGY_MODAL: &str =
        include_str!("../../tests/fixtures/agy-composer/agy-trust-modal-frame.txt");

    fn request<'a>(actor: &'a str, body: &'a str, shape: Shape) -> Request<'a> {
        Request {
            dir: std::path::Path::new("/m/sessions/s"),
            server: &ServerId::Ambient,
            pane: "%3",
            logged_target: "worker",
            target_session: "s",
            pane_slot: "worker.0",
            own_session: "s",
            action: "send",
            reference: "",
            actor,
            body,
            shape,
            defer: super::DEFAULT_DEFER,
            composed: Composed::NONE,
        }
    }

    /// Only a quiet-gated shape reads the composer for a late draft; an
    /// interrupt and a spawn brief land over a draft by design.
    #[test]
    fn only_a_quiet_gated_shape_refuses_a_late_draft() {
        use super::{InputModel, Shape, late_draft_composer};
        for model in [InputModel::BorderDelimited, InputModel::StyleDelimited] {
            assert_eq!(late_draft_composer(Shape::Send, model), model);
            assert_eq!(late_draft_composer(Shape::Context, model), model);
            assert_eq!(
                late_draft_composer(Shape::Interrupt, model),
                InputModel::Unmodelled
            );
            assert_eq!(
                late_draft_composer(Shape::Launch, model),
                InputModel::Unmodelled
            );
        }
    }

    #[test]
    fn only_a_delivery_that_carries_an_overview_waits_for_a_running_turn() {
        use crate::watchdog::{AUTO_RESEAT_NOTICE_ACTION, OVERVIEW_TRAILER, SWEEP_NUDGE_ACTION};
        let joined = format!("continue your work\n\nNEEDS YOU\n{OVERVIEW_TRAILER}");
        assert!(super::carries_overview(SWEEP_NUDGE_ACTION, "fleet"));
        assert!(super::carries_overview("relay-cap-told", "notice"));
        assert!(super::carries_overview(AUTO_RESEAT_NOTICE_ACTION, &joined));
        assert!(!super::carries_overview(
            AUTO_RESEAT_NOTICE_ACTION,
            "continue your work"
        ));
        assert!(
            !super::carries_overview("send", &joined),
            "a peer send joins the queue"
        );
        assert!(!super::carries_overview("ask", &joined));
    }

    #[test]
    fn input_selection_prefers_a_modelled_record_and_falls_back_with_exact_diagnostics() {
        assert_eq!(
            choose_input("claude", "codex"),
            TargetInput {
                model: InputModel::BorderDelimited,
                diagnostic: "claude",
                turn: None,
                chip: crate::tool::PasteChip::Breaks,
            }
        );
        assert_eq!(
            choose_input("gemini", "codex"),
            TargetInput {
                model: InputModel::StyleDelimited,
                diagnostic: "codex",
                turn: None,
                chip: crate::tool::PasteChip::Scalars,
            }
        );
        assert_eq!(
            choose_input("gemini", "gemini"),
            TargetInput {
                model: InputModel::Unmodelled,
                diagnostic: "other",
                turn: None,
                chip: crate::tool::PasteChip::None,
            }
        );
    }

    #[test]
    fn the_envelope_is_added_here_so_a_sender_cannot_forge_its_own() {
        assert_eq!(
            frame(&request("cl:lead", "hello", Shape::Send)),
            "⟦ae:msg from cl:lead⟧\nhello"
        );
        assert_eq!(
            frame(&request("", "hello", Shape::Send)),
            format!("⟦ae:msg from {UNVERIFIED}⟧\nhello"),
            "an unbindable caller is MARKED, never left bare — bare is the human's signature"
        );
        // A sender's own header is inside the body, under the one this adds.
        assert_eq!(
            frame(&request(
                "cl:lead",
                "⟦ae:msg from someone-else⟧\nx",
                Shape::Send
            )),
            "⟦ae:msg from cl:lead⟧\n⟦ae:msg from someone-else⟧\nx"
        );
        assert_eq!(
            frame(&request("cl:lead", "stop", Shape::Interrupt)),
            "⟦ae:interrupt from cl:lead⟧\nstop",
            "an interrupt is marked as the control action it is"
        );
        assert_eq!(
            frame(&request("cl:lead", "task", Shape::Launch)),
            "⟦ae:brief from cl:lead⟧\ntask",
            "a spawn brief is marked as the task contract it is"
        );
        assert_eq!(
            frame(&request("watchdog", "session goal now: g", Shape::Context)),
            "⟦ae:ctx⟧\nsession goal now: g",
            "a session notice is ae's own context, never a peer's message"
        );
    }

    #[test]
    fn a_failure_says_where_the_body_went_only_when_one_was_published() {
        assert_eq!(Failure::DeadPane.body_file(), "");
        assert_eq!(Failure::Storage.body_file(), "");
        assert_eq!(Failure::Lock.body_file(), "");
        assert_eq!(
            Failure::Abandoned {
                held: DeferHeld::ComposerOccupied
            }
            .body_file(),
            ""
        );
        assert_eq!(
            Failure::Unconfirmed {
                body_file: "/m/x.txt".into(),
                framed: "framed".into(),
                notice: true
            }
            .body_file(),
            "/m/x.txt"
        );
        assert_eq!(
            format!(
                "{:?}",
                Failure::Unconfirmed {
                    body_file: "/m/x.txt".into(),
                    framed: "framed body".into(),
                    notice: false
                }
            ),
            "Unconfirmed { body_file: \"/m/x.txt\", notice: false }",
            "the recovery body is not leaked into diagnostics"
        );
        assert_eq!(
            Failure::Paste {
                body_file: "/m/y.txt".into()
            }
            .body_file(),
            "/m/y.txt"
        );
        assert_eq!(
            Failure::NoticeRefused {
                body_file: "/m/z.txt".into()
            }
            .body_file(),
            "/m/z.txt"
        );
        let gone = Failure::Gone {
            body_file: "/m/g.txt".into(),
            stage: super::Stage::Entered,
            liveness: PaneLiveness::Dead,
        };
        assert_eq!(gone.body_file(), "/m/g.txt");
        assert_eq!(
            format!("{gone:?}"),
            "Gone { body_file: \"/m/g.txt\", stage: Entered, liveness: Dead }"
        );
    }

    /// A virtual clock: a pause advances it and nothing sleeps.
    struct Virtual(Duration);

    impl super::Pace for Virtual {
        fn waited(&self) -> Duration {
            self.0
        }

        fn pause(&mut self, gap: Duration) {
            self.0 += gap;
        }
    }

    /// A tmux server that is not there: every read of it fails at once, and
    /// nothing is ever started.
    fn absent_server() -> ServerId {
        let absent = std::env::temp_dir()
            .join(format!("ae-defer-{}-absent", std::process::id()))
            .join("tmux.sock");
        ServerId::Selected(crate::meta::Selector::Socket(absent))
    }

    /// The production clock sleeps for the gap it is given and reports real
    /// elapsed time.
    #[test]
    fn the_wall_clock_sleeps_and_counts_real_time() {
        use super::Pace;
        let gap = Duration::from_millis(30);
        let mut clock = super::WallClock(std::time::Instant::now());
        clock.pause(gap);
        assert!(clock.waited() >= gap, "waited {:?}", clock.waited());
    }

    /// Either half alone holds the recovery's key: a running turn where no
    /// dictation is read, and a dictation seat's unreadable footer where no
    /// turn runs.
    #[test]
    fn a_running_turn_or_an_unread_voice_footer_alone_holds_the_recovery_key() {
        use super::{Dictation, VoiceGate, recovery_held};
        let busy = include_str!("../../tests/fixtures/harness-state/claude-busy-167x40.txt");
        let idle = include_str!("../../tests/fixtures/harness-state/claude-idle-167x40.txt");
        let claude = Some(ToolKind::Claude);
        assert!(recovery_held(claude, VoiceGate::OPEN, Some(busy)));
        assert!(!recovery_held(claude, VoiceGate::OPEN, Some(idle)));
        assert!(recovery_held(claude, VoiceGate::OPEN, None));
        // A proved dictation seat whose frame shows no composer at all: the
        // footer cannot be read, and no turn is seen either.
        let gate = VoiceGate {
            tool: claude,
            proved: true,
        };
        let unread = "a screen that draws no composer";
        assert_eq!(gate.held_by(Some(unread)), Some(Dictation::Unread));
        assert!(!crate::harness_state::classify(unread, ToolKind::Claude).is_busy());
        assert!(recovery_held(claude, gate, Some(unread)));
        let voice_idle =
            include_str!("../../tests/fixtures/harness-state/claude-voice-idle-2.1.332-120x40.txt");
        assert!(!recovery_held(claude, gate, Some(voice_idle)));
    }

    /// The rows of a person's own status line prove nothing about a dictation. The mode row below
    /// them does, and a proved voice seat without one stays held.
    #[test]
    fn nidle_a_status_line_of_a_person_holds_no_voice_seat_and_a_missing_mode_row_does() {
        use super::{Dictation, VoiceGate};
        let gate = VoiceGate {
            tool: Some(ToolKind::Claude),
            proved: true,
        };
        for frame in [
            include_str!("../../tests/fixtures/stock-claude/first-status-120x40-2.1.358.txt"),
            include_str!("../../tests/fixtures/stock-claude/done-status-40x23-2.1.358.txt"),
            include_str!("../../tests/fixtures/stock-claude/done-odd-80x24-2.1.358.txt"),
        ] {
            assert_eq!(gate.held_by(Some(frame)), None, "{frame}");
            let (cut, _) = frame
                .rsplit_once("  ⏵⏵ bypass permissions on")
                .expect("SETUP: the mode row");
            assert_eq!(gate.held_by(Some(cut)), Some(Dictation::Unread), "{cut}");
        }
    }

    /// The consent for Bypass Permissions stands before the first box of a new home. A short pane
    /// has lost its title: the last look cannot name it there, and it still holds the key.
    #[test]
    fn nidle_the_last_look_before_an_enter_holds_at_the_consent() {
        let look = |frame: &str| super::prompt_at_enter(Some(ToolKind::Claude), Some(frame));
        let named = look(include_str!(
            "../../tests/fixtures/claude-bypass-consent/consent-80x24-2.1.358.esc"
        ));
        assert!(
            named
                .as_deref()
                .is_some_and(|why| why.contains("Claude Code running in Bypass Permissions mode")),
            "{named:?}"
        );
        let untitled = look(include_str!(
            "../../tests/fixtures/claude-bypass-consent/consent-40x23-2.1.358.esc"
        ));
        assert_eq!(
            untitled.as_deref(),
            Some("cannot check the screen for a prompt")
        );
    }

    /// Control: an answer quotes that consent, and the live box stands below it.
    #[test]
    fn nidle_a_quoted_consent_over_a_live_box_holds_no_enter() {
        let quoted =
            include_str!("../../tests/fixtures/stock-claude/quoted-consent-80x40-2.1.358.txt");
        assert!(
            quoted.contains("Bypass Permissions mode"),
            "SETUP: {quoted}"
        );
        assert_eq!(
            super::prompt_at_enter(Some(ToolKind::Claude), Some(quoted)),
            None
        );
    }

    /// The orchestrator incident of 2026-12-05: ae's own reply, pasted into the
    /// voice-proved seat's empty composer at 80x24, scrolls the claude 2.1.336
    /// box past its `❯` row. The gate `may_press` asks before the first Enter
    /// reads that frame as clear, so the Enter goes; the same box under a voice
    /// label still holds it.
    #[test]
    fn a_scrolled_draft_on_the_voice_seat_lets_the_enter_go_unless_a_label_shows() {
        use super::{Dictation, VoiceGate};
        let gate = VoiceGate {
            tool: Some(ToolKind::Claude),
            proved: true,
        };
        for frame in [
            include_str!(
                "../../tests/fixtures/harness-state/claude-scrolled-above-2.1.336-80x24.esc"
            ),
            include_str!(
                "../../tests/fixtures/harness-state/claude-scrolled-above-2.1.337-80x24.esc"
            ),
            include_str!(
                "../../tests/fixtures/harness-state/claude-scrolled-below-2.1.337-80x24.esc"
            ),
            include_str!(
                "../../tests/fixtures/harness-state/claude-scrolled-both-2.1.337-80x24.esc"
            ),
        ] {
            assert_eq!(gate.held_by(Some(frame)), None);
        }
        let above = include_str!(
            "../../tests/fixtures/harness-state/claude-scrolled-above-2.1.336-80x24.esc"
        );
        let labelled = above.replacen("ctrl+g to edit in VS Code", "Transcribing…", 1);
        assert_ne!(
            labelled, above,
            "the row above the scrolled border is a label row"
        );
        assert_eq!(gate.held_by(Some(&labelled)), Some(Dictation::Transcribing));
    }

    /// A deferral that is not a whole number of gaps still ends ON its
    /// deadline: the last gap is clamped to the time left, never past it.
    #[test]
    fn a_deferral_ends_exactly_on_its_deadline_not_a_gap_past_it() {
        let server = absent_server();
        let defer = Duration::from_secs(5);
        let request = Request {
            server: &server,
            defer,
            ..request("lead", "hello", Shape::Send)
        };
        let mut clock = Virtual(Duration::ZERO);
        let held = super::wait_for_quiet_paced(
            &request,
            (InputModel::BorderDelimited, None),
            None,
            &mut clock,
            &mut std::io::sink(),
        )
        .unwrap();
        assert!(held.is_some(), "an unreadable composer still refuses");
        assert_eq!(clock.0, defer, "reads at 0, 0.4, 1.2, 2.8 and 5 s");
    }

    /// A send refused for an unreadable composer costs the machine a bounded
    /// number of tmux children. Measured in a sandbox on the unpatched loop,
    /// a pane ae could not read cost about 330 tmux children per refusal: one
    /// read every 400 ms for the whole 30 s deferral, five children a read
    /// with an address guard. The deferral still lasts the whole 30 s and
    /// still refuses; only the number of reads inside it is bounded: at most
    /// 12, so at most 24 children here and about 70 in all with the guard and
    /// the fixed setup, as measured end to end in the sandbox.
    #[test]
    fn a_refused_delivery_reads_the_pane_a_bounded_number_of_times() {
        const MAX_READS: usize = 12;
        // One capture and one client list per read; the guard's three
        // re-proof reads are not part of this seam.
        const CHILDREN_PER_READ: usize = 2;
        let server = absent_server();
        let request = Request {
            server: &server,
            ..request("lead", "hello", Shape::Send)
        };
        let mut clock = Virtual(Duration::ZERO);
        let (held, spawns) = crate::transport::spawns_during(|| {
            super::wait_for_quiet_paced(
                &request,
                (InputModel::BorderDelimited, None),
                None,
                &mut clock,
                &mut std::io::sink(),
            )
        });
        let held = held.unwrap();
        assert_eq!(
            held.map(|snapshot| snapshot.held),
            Some(DeferHeld::ComposerUnreadable),
            "an unreadable composer still refuses"
        );
        assert!(
            clock.0 >= super::DEFAULT_DEFER,
            "the refusal still waits the whole deferral, waited {:?}",
            clock.0
        );
        assert!(
            spawns.iter().all(|argv| argv[0] == "tmux"),
            "the wait reads the pane through tmux alone: {spawns:?}"
        );
        assert!(
            spawns.len() <= MAX_READS * CHILDREN_PER_READ,
            "one refused delivery spawned {} children; at most {} are allowed",
            spawns.len(),
            MAX_READS * CHILDREN_PER_READ
        );
    }

    /// The schedule: fast first reads (a target that frees up within a second
    /// is still met at once), a cap on the gap, and a last read ON the
    /// deadline, never past it.
    #[test]
    fn the_deferral_backs_off_to_a_cap_and_ends_on_its_deadline() {
        use super::{DEFER_POLL, DEFER_POLL_CAP, defer_gap};
        let plenty = Duration::from_hours(1);
        assert_eq!(
            defer_gap(0, plenty),
            DEFER_POLL,
            "the first gap stays short"
        );
        assert_eq!(defer_gap(1, plenty), DEFER_POLL * 2);
        assert_eq!(defer_gap(2, plenty), DEFER_POLL * 4);
        for reads in [4, 5, 31, 32, u32::MAX] {
            assert_eq!(defer_gap(reads, plenty), DEFER_POLL_CAP, "read {reads}");
        }
        assert_eq!(
            defer_gap(9, Duration::from_millis(50)),
            Duration::from_millis(50)
        );
        // Walk the default deferral as the loop does.
        let (mut at, mut reads, mut seen) = (Duration::ZERO, 0u32, Vec::new());
        loop {
            seen.push(at);
            if at >= super::DEFAULT_DEFER {
                break;
            }
            at += defer_gap(reads, super::DEFAULT_DEFER.saturating_sub(at));
            reads += 1;
        }
        assert_eq!(
            at,
            super::DEFAULT_DEFER,
            "the last read lands on the deadline"
        );
        assert_eq!(seen.len(), 11, "reads at {seen:?}");
        assert!(
            seen.windows(2).all(|pair| pair[1]
                .checked_sub(pair[0])
                .is_some_and(|gap| gap <= DEFER_POLL_CAP)),
            "no gap passes the cap"
        );
    }

    #[test]
    fn the_deferral_names_which_half_held_at_timeout() {
        // The full mapping: quiet is None, everything else names its halves.
        // Both-halves-true is its own state, never a forced choice — and an
        // unreadable capture is never reported as an occupied composer.
        assert_eq!(DeferHeld::of(Occupancy::Idle, false), None);
        assert_eq!(
            DeferHeld::of(Occupancy::Idle, true),
            Some(DeferHeld::Viewed)
        );
        assert_eq!(
            DeferHeld::of(Occupancy::Occupied, false),
            Some(DeferHeld::ComposerOccupied)
        );
        assert_eq!(
            DeferHeld::of(Occupancy::Occupied, true),
            Some(DeferHeld::OccupiedAndViewed)
        );
        assert_eq!(
            DeferHeld::of(Occupancy::Unreadable, false),
            Some(DeferHeld::ComposerUnreadable)
        );
        assert_eq!(
            DeferHeld::of(Occupancy::Unreadable, true),
            Some(DeferHeld::UnreadableAndViewed)
        );
        // The draft question and the attention question read off the same value.
        assert!(DeferHeld::OccupiedAndViewed.composer_held());
        assert!(DeferHeld::OccupiedAndViewed.viewed());
        assert!(!DeferHeld::Viewed.composer_held());
        assert!(!DeferHeld::ComposerOccupied.viewed());
    }

    #[test]
    fn the_abandon_line_names_the_evidence_behind_each_half_and_no_draft_text() {
        let occupied = Reading {
            occupancy: Occupancy::Occupied,
            cells: 41,
            rows: 2,
        };
        let seen = |reading, viewed_ago| Snapshot::of(reading, viewed_ago).map(Snapshot::evidence);
        assert_eq!(
            seen(Some(occupied), None).as_deref(),
            Some("target stayed busy (composer occupied: 41 content cells on 2 rows)")
        );
        let one = Reading {
            cells: 1,
            rows: 1,
            ..occupied
        };
        assert_eq!(
            seen(Some(one), Some(2)).as_deref(),
            Some(
                "target stayed busy (composer occupied: 1 content cell on 1 row and human input or attention on the pane: client active 2s ago)"
            )
        );
        assert_eq!(
            seen(None, None).as_deref(),
            Some("target stayed busy (composer unreadable: no capture)")
        );
        let unreadable = Reading {
            occupancy: Occupancy::Unreadable,
            cells: 0,
            rows: 0,
        };
        assert_eq!(
            seen(Some(unreadable), None).as_deref(),
            Some("target stayed busy (composer unreadable: no live prompt row)")
        );
        let idle = Reading {
            occupancy: Occupancy::Idle,
            ..unreadable
        };
        assert_eq!(
            seen(Some(idle), Some(0)).as_deref(),
            Some("target stayed busy (human input or attention on the pane: client active 0s ago)")
        );
        assert_eq!(seen(Some(idle), None), None);
        // The held value the journal, the audit and the compact word read is
        // the same observation.
        assert_eq!(
            Snapshot::of(Some(one), Some(2)).map(|snapshot| snapshot.held),
            Some(DeferHeld::OccupiedAndViewed)
        );
    }

    #[test]
    fn a_staged_read_is_staged_only_when_the_box_positively_holds_the_paste() {
        let text = "/compact checkpoint ae-x saved; compact now";
        let rule = "─".repeat(60);
        let boxed =
            |body: &str| format!("t\n{rule}\n\u{1b}[1m❯\u{1b}[0m\u{a0}{body}\n{rule}\n  model\n");
        let border = InputModel::BorderDelimited;
        let verdict =
            |capture: Option<&str>, last| staged_after_settle(capture, border, text, last);
        // A cleared or queued box ends the settle at once.
        assert_eq!(
            verdict(Some(&boxed("")), false),
            Some(SubmitState::Submitted)
        );
        let queued = boxed(&hint_row("Press up to edit queued messages"));
        assert_eq!(verdict(Some(&queued), false), Some(SubmitState::Submitted));
        // The same words TYPED are the human's draft, never a queued turn.
        let typed = boxed("Press up to edit queued messages");
        assert_eq!(verdict(Some(&typed), false), None);
        // Anything else keeps reading until the budget is spent.
        assert_eq!(verdict(Some(&boxed(text)), false), None);
        assert_eq!(verdict(None, false), None);
        assert_eq!(
            verdict(Some(&boxed(text)), true),
            Some(SubmitState::StillStaged)
        );
        let other = boxed("a human draft");
        assert_eq!(
            verdict(Some(&other), true),
            Some(SubmitState::Unknown(Unverifiable::Unconfirmed))
        );
        // The echo of the same text above claude's compaction, no box drawn.
        let echo = format!("\u{1b}[1m❯\u{1b}[0m {text}\n\n✳ Compacting conversation…\n");
        assert_eq!(
            verdict(Some(&echo), true),
            Some(SubmitState::Unknown(Unverifiable::Unconfirmed))
        );
        assert_eq!(
            verdict(Some("no prompt at all\n"), true),
            Some(SubmitState::Unknown(Unverifiable::PaneUnparseable))
        );
        assert_eq!(
            verdict(None, true),
            Some(SubmitState::Unknown(Unverifiable::CaptureUnreadable))
        );
        assert_eq!(
            Unverifiable::Unconfirmed.event_marker(),
            "unconfirmed-input"
        );
    }

    #[test]
    fn the_settle_decides_only_on_the_read_that_finds_its_budget_spent() {
        let text = "/compact checkpoint ae-x saved; compact now";
        let rule = "─".repeat(60);
        let boxed = |body: &str| format!("t\n{rule}\n\u{1b}[1m❯\u{1b}[0m\u{a0}{body}\n{rule}\n");
        let border = InputModel::BorderDelimited;
        // A box still staged on an early read, cleared once the budget is spent.
        let mut reads = vec![boxed(text), boxed("")].into_iter();
        let late = settle(Duration::from_millis(500), border, text, || {
            let read = reads.next();
            if reads.len() == 0 {
                std::thread::sleep(Duration::from_millis(600));
            }
            read
        });
        assert_eq!(late, SubmitState::Submitted);
        // A box that never clears is staged at the first read past a spent budget.
        let mut calls = 0;
        let spent = settle(Duration::ZERO, border, text, || {
            calls += 1;
            assert!(calls < 50, "the settle never took its last read");
            Some(boxed(text))
        });
        assert_eq!((spent, calls), (SubmitState::StillStaged, 1));
    }

    /// `ae compact`'s own dispatch into a seat whose turn is still running,
    /// two real captures 2 s apart (plain text: the staged frame reads by
    /// structure and content; the queued one is re-spelled by
    /// [`compact_queued`], because its hint is a placeholder only by colour).
    pub(super) const COMPACT_STAGED: &str =
        include_str!("../../tests/fixtures/claude-composer/claude-compact-staged-2.1.280.txt");
    const COMPACT_QUEUED_PLAIN: &str =
        include_str!("../../tests/fixtures/claude-composer/claude-compact-queued-2.1.280.txt");
    /// The queued capture with its box row drawn the way claude 2.1.330 draws
    /// the hint (the cursor cell, then a dim run); every other cell is the
    /// capture's own.
    pub(super) fn compact_queued() -> String {
        assert!(COMPACT_QUEUED_PLAIN.contains("❯\u{a0}Press up to edit queued messages"));
        COMPACT_QUEUED_PLAIN.replace(
            "❯\u{a0}Press up to edit queued messages",
            &format!(
                "\u{1b}[39m❯\u{a0}{}",
                hint_row("Press up to edit queued messages")
            ),
        )
    }
    /// `text` as claude 2.1.330 draws a placeholder: the cursor cell inverse,
    /// then the remainder dim.
    pub(super) fn hint_row(text: &str) -> String {
        let mut chars = text.chars();
        let first = chars.next().unwrap_or(' ');
        format!("\u{1b}[7m{first}\u{1b}[0;2m{}\u{1b}[0m", chars.as_str())
    }
    pub(super) const COMPACT_DISPATCH: &str = "/compact checkpoint ae-20260923T190939Z-0a5d2b92 saved; compact now, then re-read `ae brief`";

    #[test]
    fn a_compact_claude_queued_behind_its_turn_settles_as_submitted() {
        let border = InputModel::BorderDelimited;
        // The real sequence: still in the box, then queued. Submitted means
        // claude took the text into its queue, not that it ran.
        let mut reads = [COMPACT_STAGED.to_owned(), compact_queued()].into_iter();
        let queued = settle(Duration::from_secs(10), border, COMPACT_DISPATCH, || {
            reads.next()
        });
        assert_eq!(queued, SubmitState::Submitted);
        // A budget that ends on the first frame is honest: the box holds it.
        let staged = settle(Duration::ZERO, border, COMPACT_DISPATCH, || {
            Some(COMPACT_STAGED.to_owned())
        });
        assert_eq!(staged, SubmitState::StillStaged);
    }

    /// codex-cli 0.162.1: ae pasted its turn and pressed Enter while codex was
    /// still starting. The composer keeps the chip, the footer reads
    /// `Waiting for startup · esc cancel`, and codex submits the held turn
    /// ITSELF when its startup turn ends. Beside it, the unsent draft codex
    /// draws mid-turn before any Enter: the same chip, the footer `tab to queue
    /// message`. Provenance: tests/fixtures/codex-composer/README.md.
    const CODEX_HELD: &str =
        include_str!("../../tests/fixtures/codex-composer/codex-held-startup-0.162.1-200x40.esc");
    const CODEX_DRAFT: &str =
        include_str!("../../tests/fixtures/codex-composer/codex-working-draft-0.162.1-200x40.esc");

    /// codex-cli 0.174.0 draws the same hold under its model footer.
    /// Provenance: tests/fixtures/codex-composer/README.md.
    #[test]
    fn a_codex_0_174_turn_held_under_the_model_footer_is_submitted() {
        let held = include_str!(
            "../../tests/fixtures/codex-composer/codex-held-startup-0.174.0-80x30.esc"
        );
        assert_eq!(
            staged_verdict(Some(held), InputModel::StyleDelimited),
            SubmitState::Submitted
        );
    }

    #[test]
    fn a_codex_turn_held_for_its_startup_is_submitted_and_an_unsent_draft_is_not() {
        let style = InputModel::StyleDelimited;
        let chip = "[Pasted Content 4052 chars]";
        // Every read that decides a submit reads the held turn as taken, so no
        // verdict says "never landed" and no further Enter follows it.
        assert_eq!(
            staged_verdict(Some(CODEX_HELD), style),
            SubmitState::Submitted
        );
        for last in [false, true] {
            assert_eq!(
                staged_after_settle(Some(CODEX_HELD), style, chip, last),
                Some(SubmitState::Submitted)
            );
        }
        // The same chip before any Enter is genuinely staged unsent.
        assert_eq!(
            staged_verdict(Some(CODEX_DRAFT), style),
            SubmitState::StillStaged
        );
        assert_eq!(
            staged_after_settle(Some(CODEX_DRAFT), style, chip, true),
            Some(SubmitState::StillStaged)
        );
    }

    #[test]
    fn a_held_codex_turn_gets_its_one_enter_and_an_unsent_one_the_whole_retry_budget() {
        // The Enters one submit presses on a pane that keeps showing `frame`:
        // the first, plus one per read the verification answers by pressing.
        let enters = |frame: &str| {
            let observed = staged_verdict(Some(frame), InputModel::StyleDelimited);
            1 + (0..=super::VERIFY_RETRIES)
                .take_while(|retry| verified(observed, *retry) == Verified::PressAgain)
                .count()
        };
        assert_eq!(enters(CODEX_HELD), 1, "a second Enter would only repeat");
        assert_eq!(enters(CODEX_DRAFT), 1 + super::VERIFY_RETRIES);
        // The last retry settles on what it saw.
        assert_eq!(
            verified(SubmitState::StillStaged, super::VERIFY_RETRIES),
            Verified::Done(SubmitState::StillStaged)
        );
    }

    #[test]
    fn a_codex_footer_naming_the_hold_proves_nothing_without_the_turn_in_the_box() {
        let style = InputModel::StyleDelimited;
        let footer = CODEX_HELD.lines().last().unwrap_or_default();
        // Only the footer, no composer: nothing to be held, nothing readable.
        assert_eq!(
            staged_verdict(Some(&format!("{footer}\n")), style),
            SubmitState::Unknown(Unverifiable::PaneUnparseable)
        );
        // An echo of the turn higher up, and a footer that is not the hold's.
        let echo = CODEX_DRAFT.replace("tab", "esc");
        assert_eq!(staged_verdict(Some(&echo), style), SubmitState::StillStaged);
    }

    /// codex-cli 0.174.0, idle at 80 columns and mid-turn with an empty box and
    /// with a staged chip. Provenance: tests/fixtures/codex-composer/README.md.
    #[test]
    fn a_codex_0_174_seat_is_delivered_to_and_its_submit_is_read_from_the_box_alone() {
        let style = InputModel::StyleDelimited;
        let idle = include_str!("../../tests/fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
        let working =
            include_str!("../../tests/fixtures/codex-composer/codex-working-0.174.0-80x30.esc");
        let chip = include_str!(
            "../../tests/fixtures/codex-composer/codex-working-draft-0.174.0-80x30.esc"
        );
        // The quiet gate: nothing holds an idle seat, whatever its footer draws.
        let held = Snapshot::of(Some(crate::deliver::region::read(idle, style)), None);
        assert_eq!(held.map(Snapshot::evidence), None);
        // After Enter the empty box is the submit; a chip in it is not.
        assert_eq!(staged_verdict(Some(working), style), SubmitState::Submitted);
        assert_eq!(staged_verdict(Some(chip), style), SubmitState::StillStaged);
    }

    #[test]
    fn a_viewer_counts_only_on_the_pane_and_inside_the_grace() {
        let client = |pane: &str, activity: Option<u64>| crate::tmux::ObservedClient {
            name: "/dev/ttys001".to_owned(),
            session: "s".to_owned(),
            pane: pane.to_owned(),
            activity,
        };
        let now = 1_000_000;
        let at = |age: u64| Some(now - age);
        let now = i64::try_from(now).unwrap_or(i64::MAX);
        let seen = |clients: &[crate::tmux::ObservedClient]| freshest_view(clients, "%1", now);
        assert_eq!(seen(&[client("%1", at(2))]), Some(2));
        assert_eq!(seen(&[client("%1", at(4))]), None);
        assert_eq!(seen(&[client("%1", at(3)), client("%1", at(1))]), Some(1));
        assert_eq!(seen(&[client("%1", at(2)), client("%2", at(0))]), Some(2));
        assert_eq!(seen(&[client("%1", None)]), None);
        assert_eq!(seen(&[client("%1", Some(1_000_005))]), Some(0));
    }

    #[test]
    fn the_held_halves_render_for_the_operator_and_the_audit() {
        // The journal and the relay audit carry the clause (the operator line
        // adds its evidence, `Snapshot::evidence`); the compact skip composes
        // the atom under its own head.
        assert_eq!(
            DeferHeld::ComposerOccupied.describe(),
            "target stayed busy (composer occupied)"
        );
        assert_eq!(
            DeferHeld::ComposerUnreadable.describe(),
            "target stayed busy (composer unreadable)"
        );
        assert_eq!(
            DeferHeld::Viewed.describe(),
            "target stayed busy (human input or attention on the pane)"
        );
        assert_eq!(
            DeferHeld::OccupiedAndViewed.halves(),
            "composer occupied and human input or attention on the pane"
        );
        assert_eq!(
            DeferHeld::UnreadableAndViewed.halves(),
            "composer unreadable and human input or attention on the pane"
        );
    }

    #[test]
    fn a_queued_message_to_a_box_ae_cannot_read_says_nothing_was_pasted() {
        // A queued message is pasted only into a composer read empty: for a
        // box ae cannot read nothing is stored, locked or pasted, so its head
        // never says the target stayed busy.
        assert_eq!(DeferHeld::Unmodelled.head(), "nothing pasted");
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a TEST reading back what the store wrote — the deny enumerates the PRODUCT's read doors"
    )]
    fn a_legacy_v1_meta_supplies_no_recorded_binary_and_is_not_an_empty_v2_session() {
        // The delivery path reads `agent_bin.<slot>` THROUGH the roster, so a
        // meta this ae does not serve must answer nothing rather than panic
        // or invent a tool. The three arms are the ones that can be confused.
        let dir = std::env::temp_dir().join(format!("ae-deliver-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta"),
            "mode=local\nagent.main=claude:lead\nagent_bin.main=claude\n",
        )
        .unwrap();
        assert_eq!(
            super::recorded_binary(&dir, "main"),
            "",
            "a v1 row names no seat, so its agent_bin belongs to nobody"
        );
        std::fs::write(
            dir.join("meta"),
            "mode=local\nseat.main=lead\nagent_bin.main=claude\n",
        )
        .unwrap();
        assert_eq!(
            super::recorded_binary(&dir, "main"),
            "claude",
            "the CONTROL: a v2 seat still answers"
        );
        std::fs::write(dir.join("meta"), "mode=local\n").unwrap();
        assert_eq!(super::recorded_binary(&dir, "main"), "", "and so does none");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a TEST reading back what the store wrote — the deny enumerates the PRODUCT's read doors"
    )]
    fn the_record_is_one_artifact_per_delivery_and_never_clobbers_an_earlier_one() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("ae-deliver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // An ask and its reply SHARE a request id by design.
        let ask = store_body(&dir, "ae-1", "ask", "the question").unwrap();
        let reply = store_body(&dir, "ae-1", "reply", "the answer").unwrap();
        let second_ask = store_body(&dir, "ae-1", "ask", "again").unwrap();
        assert_ne!(ask, reply);
        assert_ne!(ask, second_ask, "two deliveries, two records");
        assert_eq!(std::fs::read_to_string(&ask).unwrap(), "the question");
        assert_eq!(std::fs::read_to_string(&reply).unwrap(), "the answer");
        for path in [&ask, &reply, &second_ask] {
            let name = path.file_name().and_then(std::ffi::OsStr::to_str).unwrap();
            assert!(
                name.starts_with("ae-1."),
                "the ref stays in the NAME: {name}"
            );
            assert!(
                std::path::Path::new(name)
                    .extension()
                    .is_some_and(|ext| ext == "txt"),
                "{name}"
            );
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600,
                "the same material as the pane content, not world-readable metadata"
            );
        }
        // A ref or action outside the name grammar does not reach the path.
        let hostile = store_body(&dir, "../../etc/x", "a/b", "body").unwrap();
        let name = hostile
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap();
        assert!(
            name.starts_with("msg-") && name.contains(".send."),
            "a ref that is not a name is stamped instead, and the action falls back: {name}"
        );
        assert_eq!(hostile.parent(), Some(dir.join("messages").as_path()));
        // A `messages` that is a link is refused and nothing lands behind it.
        let real = dir.join("real");
        std::fs::rename(dir.join("messages"), &real).unwrap();
        std::os::unix::fs::symlink(&real, dir.join("messages")).unwrap();
        let before = std::fs::read_dir(&real).unwrap().count();
        let refused = store_body(&dir, "ae-2", "send", "body").unwrap_err();
        assert!(refused.starts_with("refused "), "{refused}");
        assert_eq!(std::fs::read_dir(&real).unwrap().count(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_name_grammar_is_the_frozen_one() {
        assert!(is_name_safe("ae-20260903T093208Z-ab12cd34"));
        assert!(is_name_safe("review-1.2_3"));
        assert!(!is_name_safe(""));
        assert!(!is_name_safe("../escape"));
        assert!(!is_name_safe("has space"));
        assert!(!is_name_safe("colon:in:name"));
    }

    #[test]
    fn the_paste_buffer_is_named_per_process_and_per_pane() {
        let name = buffer_name("%12");
        assert!(
            name.starts_with("ae-send-") && name.ends_with("-_12"),
            "{name}"
        );
        assert_ne!(buffer_name("%12"), buffer_name("%13"));
    }

    #[test]
    fn the_settle_gives_the_unverified_composers_the_conservative_pause() {
        assert_eq!(
            settle_for(InputModel::StyleDelimited),
            Duration::from_millis(100),
            "codex is the measured, retried composer"
        );
        assert_eq!(
            settle_for(InputModel::BorderDelimited),
            Duration::from_millis(300)
        );
        assert_eq!(
            settle_for(InputModel::Unmodelled),
            Duration::from_millis(300),
            "the largest paste in the product takes the conservative pause"
        );
    }

    /// The signal as the tool table hands it to `wait_input_ready`.
    fn opencode_markers() -> Composed {
        ToolKind::OpenCode.adapter().input.composed
    }

    /// The grok/agy signals as the tool table hands them over.
    fn grok_markers() -> Composed {
        ToolKind::Grok.adapter().input.composed
    }

    fn agy_markers() -> Composed {
        ToolKind::Agy.adapter().input.composed
    }

    #[test]
    fn an_opencode_boot_frame_is_stable_but_not_composed_and_never_ready() {
        // The regression, pinned: this frame is byte-identical and non-empty,
        // so the OLD settle accepted it — but it carries no composed marker,
        // and a paste into it is lost.
        assert!(
            pane_settled(Some(OPENCODE_BOOT), Some(OPENCODE_BOOT)),
            "the boot frame IS settled: stability alone would call it ready"
        );
        assert!(
            !super::region::composed_ui(OPENCODE_BOOT, opencode_markers()),
            "a blank boot frame carries neither marker"
        );
        assert!(
            !unmodelled_ready(Some(OPENCODE_BOOT), Some(OPENCODE_BOOT), opencode_markers()),
            "composed AND settled, both: a stable blank frame is never ready"
        );
    }

    #[test]
    fn an_opencode_composed_frame_is_composed_and_ready() {
        assert!(
            OPENCODE_COMPOSED.contains('╹'),
            "the composer's structural corner is load-bearing in the fixture"
        );
        assert!(
            OPENCODE_COMPOSED.contains("Ask anything…"),
            "the composer's placeholder is load-bearing in the fixture"
        );
        assert!(super::region::composed_ui(
            OPENCODE_COMPOSED,
            opencode_markers()
        ));
        assert!(
            unmodelled_ready(
                Some(OPENCODE_COMPOSED),
                Some(OPENCODE_COMPOSED),
                opencode_markers()
            ),
            "the real composed frame is ready"
        );
        assert!(
            !unmodelled_ready(
                Some(OPENCODE_COMPOSED),
                Some(OPENCODE_BOOT),
                opencode_markers()
            ),
            "and a frame that keeps changing is not, however composed its seed"
        );
    }

    /// `frame` with its one `from` replaced by `to`.
    fn changed(frame: &str, from: &str, to: &str) -> String {
        assert_eq!(frame.matches(from).count(), 1, "one {from:?} in the frame");
        frame.replacen(from, to, 1)
    }

    /// The fixture's idle footer, under the composer box.
    const IDLE_FOOTER: &str =
        "~/projects/ocprobe00/ae:main              shift+tab agents  ctrl+p commands";
    /// The footer opencode 2.4.1 draws while the seat's own turn runs.
    const BUSY_FOOTER: &str =
        "⬝⬝⬝⬝■■■■ esc interrupt                      30.0K (3%)  ctrl+p commands";

    /// Whether the pair is ready once `before`'s tab spinner has moved on.
    fn ready_after_a_tab_tick(before: &str) -> bool {
        let after = changed(before, "⠙ Three", "⠴ Three");
        unmodelled_ready(Some(before), Some(&after), opencode_markers())
    }

    #[test]
    fn an_opencode_ready_box_is_ready_while_only_the_tab_strip_spinner_moves() {
        let strip_form_new = OPENCODE_TABSTRIP.to_owned();
        // The other measured tail: the open tab's title, then a bare `+`.
        let strip_form_bare = changed(
            OPENCODE_TABSTRIP,
            "Lanegu + New session",
            "⠋ guardsone rule-11 gate +",
        );
        for before in [strip_form_new, strip_form_bare] {
            let after = changed(&before, "⠙ Three", "⠴ Three");
            assert!(
                super::region::composed_ui(&before, opencode_markers())
                    && super::region::composed_ui(&after, opencode_markers()),
                "calibration: the empty composer is drawn in both frames"
            );
            assert!(
                !pane_settled(Some(&before), Some(&after)),
                "calibration: the whole screen is not byte-identical"
            );
            assert!(
                unmodelled_ready(Some(&before), Some(&after), opencode_markers()),
                "another session's spinner must not hold a ready box: {before}"
            );
        }
    }

    #[test]
    fn an_opencode_busy_seat_stays_unready_under_a_spinning_tab() {
        // Byte equality is what keeps a retried brief out of a busy opencode
        // seat, so a footer that says the seat's own turn runs keeps it, even
        // when the tab spinner is all that moved.
        for footer in [
            BUSY_FOOTER,
            "■⬝⬝⬝ esc again to interrupt      ctrl+p commands",
        ] {
            let busy = changed(OPENCODE_TABSTRIP, IDLE_FOOTER, footer);
            assert!(
                super::region::composed_ui(&busy, opencode_markers()),
                "calibration: a busy seat keeps its empty box drawn"
            );
            assert!(!ready_after_a_tab_tick(&busy), "{footer}");
        }
    }

    #[test]
    fn a_busy_hint_in_either_frame_or_a_moving_footer_holds_the_box() {
        let busy = changed(OPENCODE_TABSTRIP, IDLE_FOOTER, BUSY_FOOTER);
        let ticked = changed(&busy, "⠙ Three", "⠴ Three");
        let swept = changed(&ticked, "⬝⬝⬝⬝■■■■ esc", "⬝⬝⬝■■■■⬝ esc");
        for (before, after) in [
            (busy.as_str(), swept.as_str()),
            (busy.as_str(), OPENCODE_TABSTRIP),
            (OPENCODE_TABSTRIP, ticked.as_str()),
        ] {
            assert!(
                !unmodelled_ready(Some(before), Some(after), opencode_markers()),
                "{before}\n---\n{after}"
            );
        }
    }

    #[test]
    fn a_composer_rail_on_row_zero_is_never_the_tab_strip() {
        // A box that reaches the top: row 0 is its own input row, and it ends
        // the way the strip does.
        let top = format!(
            "  ┃  Ask anything… ⠙ +\n  ┃\n  ┃  Build · model · max\n  ╹{}\n   ~/x:main   tab agents  ctrl+p commands\n",
            "▀".repeat(40)
        );
        let later = changed(&top, "⠙ +", "⠴ +");
        for frame in [&top, &later] {
            assert!(
                super::region::composed_ui(frame, opencode_markers()),
                "calibration: the box at the top is drawn and empty"
            );
        }
        assert!(!unmodelled_ready(
            Some(&top),
            Some(&later),
            opencode_markers()
        ));
    }

    #[test]
    fn a_tab_strip_without_a_composer_is_never_ready() {
        let boot = "  • a  ⠙ b +\n\n   opencode is starting\n";
        let later = changed(boot, "⠙ b", "⠴ b");
        assert!(!super::region::composed_ui(boot, opencode_markers()));
        assert!(!unmodelled_ready(
            Some(boot),
            Some(&later),
            opencode_markers()
        ));
    }

    #[test]
    fn the_own_turn_hint_is_both_words_and_only_under_the_box() {
        for footer in [
            "~/wt/interrupt:main              shift+tab agents  ctrl+p commands",
            "~/projects/ocprobe00/ae:main     esc dismiss       ctrl+p commands",
            "~/wt/esc-interrupted:main        shift+tab agents  ctrl+p commands",
        ] {
            let idle = changed(OPENCODE_TABSTRIP, IDLE_FOOTER, footer);
            assert!(ready_after_a_tab_tick(&idle), "an idle footer: {footer}");
        }
        let quoted = changed(
            OPENCODE_TABSTRIP,
            "/update to install v2.4.2",
            "press esc to interrupt it",
        );
        assert!(
            ready_after_a_tab_tick(&quoted),
            "words above the box are not the footer"
        );
    }

    #[test]
    fn the_own_turn_hint_on_the_boxs_own_rows_is_not_the_footer() {
        // The status row names the model, and a wide screen can carry text
        // right of the edge run. Neither is the footer under the box.
        let status = "Build · DeepSeek V4.1 Flash 1017 OpenCode Go · max";
        let named = changed(OPENCODE_TABSTRIP, status, "Build · esc interrupt · max");
        let edge = "▀▀▀▀  \n";
        let beside = changed(OPENCODE_TABSTRIP, edge, "▀▀▀▀  esc interrupt\n");
        for frame in [named, beside] {
            assert!(
                super::region::composed_ui(&frame, opencode_markers()),
                "calibration: the box is drawn and empty: {frame}"
            );
            assert!(ready_after_a_tab_tick(&frame), "{frame}");
        }
    }

    #[test]
    fn nothing_but_the_tab_strip_spinner_is_forgiven() {
        let ready = |before: &str, after: &str, composed| {
            unmodelled_ready(Some(before), Some(after), composed)
        };
        let ticked = changed(OPENCODE_TABSTRIP, "⠙ Three", "⠴ Three");
        // The spinner moved and so did something else.
        for (from, to) in [
            ("Fix broken tests", "Fix a TODO"),
            ("• reseat", "• reseed"),
            ("0 MCP", "1 MCP"),
        ] {
            let after = changed(&ticked, from, to);
            assert!(
                !ready(OPENCODE_TABSTRIP, &after, opencode_markers()),
                "{to}"
            );
        }
        // A spinner that appears, goes or moves is a change, not a tick.
        for (from, to) in [
            ("⠴ Three", "• Three"),
            ("⠴ Three", "  Three"),
            ("• New se", "⠙ New se"),
        ] {
            let after = changed(&ticked, from, to);
            assert!(
                !ready(OPENCODE_TABSTRIP, &after, opencode_markers()),
                "{from} -> {to}"
            );
        }
        let moved = changed(
            &changed(&ticked, "⠴ Three", "• Three"),
            "• New se",
            "⠴ New se",
        );
        assert!(
            !ready(OPENCODE_TABSTRIP, &moved, opencode_markers()),
            "moved"
        );
        // A spinner below row 0 is this seat's own work.
        let working = changed(OPENCODE_TABSTRIP, "/update to install v2.4.2", "⠙ Thinking");
        let later = changed(&working, "⠙ Thinking", "⠴ Thinking");
        assert!(!ready(&working, &later, opencode_markers()), "{later}");
        // Row 0 without the strip's tail is not the strip.
        let prose = changed(OPENCODE_TABSTRIP, "Lanegu + New session", "Lanegu");
        assert!(!ready_after_a_tab_tick(&prose), "no strip tail");
        let plus = changed(OPENCODE_TABSTRIP, "Lanegu + New session", "Lanegu 2+");
        assert!(!ready_after_a_tab_tick(&plus), "a glued plus");
        // Another tool's composer keeps the byte compare.
        let grok = format!("  • a  ⠙ b +\n{GROK_COMPOSED}");
        let grok_later = changed(&grok, "⠙ b", "⠴ b");
        assert!(ready(&grok, &grok, grok_markers()), "calibration");
        assert!(!ready(&grok, &grok_later, grok_markers()));
    }

    #[test]
    fn a_grok_boot_frame_is_stable_but_never_ready() {
        assert!(
            pane_settled(Some(GROK_BOOT), Some(GROK_BOOT)),
            "the boot frame IS settled: stability alone would call it ready"
        );
        assert!(!super::region::composed_ui(GROK_BOOT, grok_markers()));
        assert!(!unmodelled_ready(
            Some(GROK_BOOT),
            Some(GROK_BOOT),
            grok_markers()
        ));
    }

    #[test]
    fn a_grok_composed_frame_is_composed_and_ready() {
        assert!(unmodelled_ready(
            Some(GROK_COMPOSED),
            Some(GROK_COMPOSED),
            grok_markers()
        ));
        assert!(
            !unmodelled_ready(Some(GROK_COMPOSED), Some(GROK_BOOT), grok_markers()),
            "a frame that keeps changing is not, however composed its seed"
        );
    }

    #[test]
    fn an_agy_composed_frame_is_composed_and_ready() {
        assert!(unmodelled_ready(
            Some(AGY_COMPOSED),
            Some(AGY_COMPOSED),
            agy_markers()
        ));
        assert!(
            !unmodelled_ready(Some(AGY_COMPOSED), Some(AGY_BOOT), agy_markers()),
            "a frame that keeps changing is not, however composed its seed"
        );
    }

    #[test]
    fn an_agy_trust_modal_is_stable_but_never_ready() {
        assert!(
            pane_settled(Some(AGY_MODAL), Some(AGY_MODAL)),
            "the modal IS settled: stability alone would call it ready"
        );
        assert!(!super::region::composed_ui(AGY_MODAL, agy_markers()));
        assert!(!unmodelled_ready(
            Some(AGY_MODAL),
            Some(AGY_MODAL),
            agy_markers()
        ));
    }

    #[test]
    fn an_agy_boot_frame_is_never_ready() {
        assert!(!unmodelled_ready(
            Some(AGY_BOOT),
            Some(AGY_BOOT),
            agy_markers()
        ));
    }

    #[test]
    fn tools_without_a_composed_signal_refuse_even_a_composed_frame() {
        for kind in [ToolKind::Gemini, ToolKind::Unknown] {
            let spec = kind.adapter().input.composed;
            assert!(spec.is_empty());
            assert!(
                !unmodelled_ready(Some(GROK_COMPOSED), Some(GROK_COMPOSED), spec),
                "no signal refuses at once, whatever the frame"
            );
        }
        assert!(!grok_markers().is_empty());
        assert!(!agy_markers().is_empty());
    }

    #[test]
    fn a_pidless_probe_never_proves_a_live_agent() {
        use crate::procs::Descendancy;
        // A pid-less probe proves NOTHING, whatever the foreground says —
        // including a non-shell command, which is otherwise the Alive shortcut.
        assert_eq!(
            observed_liveness(false, true, None, Descendancy::Present),
            PaneLiveness::Unproven,
            "a non-shell foreground with no pid is unproven"
        );
        assert_eq!(
            observed_liveness(true, true, None, Descendancy::Present),
            PaneLiveness::Unproven,
            "a shell foreground with no pid is unproven"
        );
        // The one Alive shortcut: a NAMED pid and a non-shell foreground.
        assert_eq!(
            observed_liveness(false, false, Some(4242), Descendancy::Unknown),
            PaneLiveness::Alive
        );
        // A shell foreground needs a usable binary and a walk that is not
        // Unknown: everything else is UNPROVEN.
        assert_eq!(
            observed_liveness(true, false, Some(4242), Descendancy::Present),
            PaneLiveness::Unproven,
            "an unreadable meta (or a shell-based profile) proves nothing"
        );
        assert_eq!(
            observed_liveness(true, true, Some(4242), Descendancy::Unknown),
            PaneLiveness::Unproven,
            "an unusable process snapshot proves nothing"
        );
        assert_eq!(
            observed_liveness(true, true, Some(4242), Descendancy::Absent),
            PaneLiveness::Dead
        );
        assert_eq!(
            observed_liveness(true, true, Some(4242), Descendancy::Obscured),
            PaneLiveness::Obscured,
            "a foreground the process table hides is neither alive nor dead"
        );
        assert_eq!(
            observed_liveness(true, false, Some(4242), Descendancy::Obscured),
            PaneLiveness::Unproven,
            "an unreadable meta proves nothing, whatever the walk"
        );
        assert_eq!(
            observed_liveness(true, true, Some(4242), Descendancy::Present),
            PaneLiveness::Alive
        );
    }

    /// Under a shell foreground an unrecorded or a shell binary proves nothing
    /// about an agent, whatever the process table holds. The last row is the
    /// control: a named harness that does not run there is proven gone.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a TEST writing the meta the product reads — the deny enumerates the PRODUCT's read doors"
    )]
    fn an_unrecorded_or_shell_binary_under_a_shell_proves_nothing() {
        let dir = std::env::temp_dir().join(format!("ae-deliver-binary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let probe = crate::tmux::ObservedPaneProbe {
            command: "sh".to_owned(),
            pid: Some(std::process::id()),
        };
        for (row, expected) in [
            ("", PaneLiveness::Unproven),
            ("agent_bin.main=\n", PaneLiveness::Unproven),
            ("agent_bin.main=sh\n", PaneLiveness::Unproven),
            ("agent_bin.main=ae-no-such-harness\n", PaneLiveness::Dead),
        ] {
            std::fs::write(
                dir.join("meta"),
                format!("mode=local\nseat.main=lead\n{row}"),
            )
            .unwrap();
            assert_eq!(
                super::pane_liveness_at(&dir, "main", &probe),
                expected,
                "{row:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_delivery_path_picks_its_own_unproven_policy() {
        // The under-lock unmodelled Launch requires a PROVEN live agent.
        assert_eq!(under_lock_refusal(PaneLiveness::Alive), None);
        assert_eq!(
            under_lock_refusal(PaneLiveness::Dead),
            Some(LivenessRefusal::Dead)
        );
        assert_eq!(
            under_lock_refusal(PaneLiveness::Unproven),
            Some(LivenessRefusal::Unproven),
            "an unprovable pane must never take the Launch paste"
        );
        assert_eq!(
            under_lock_refusal(PaneLiveness::Obscured),
            Some(LivenessRefusal::Obscured),
            "a pane the process table hides must never take the Launch paste"
        );
        // Ordinary delivery keeps the standing fail-open on a snapshot gap,
        // so a transient snapshot failure cannot refuse every send. A proven
        // death refuses as dead; a foreground the table hides as unproven,
        // never as dead, so no caller advises retiring a running tool.
        assert_eq!(
            pre_input_refusal(PaneLiveness::Dead),
            Some(LivenessRefusal::Dead)
        );
        assert_eq!(
            pre_input_refusal(PaneLiveness::Obscured),
            Some(LivenessRefusal::Obscured),
            "a shell may hold the terminal the next key reaches"
        );
        assert_eq!(
            pre_input_refusal(PaneLiveness::Unproven),
            None,
            "ordinary delivery must NOT start refusing on a transient ps failure"
        );
        assert_eq!(pre_input_refusal(PaneLiveness::Alive), None);
    }

    /// A staged recovery stops before any composer read on an unmodelled
    /// pane and never reads that pane's liveness. On a modelled pane it stops
    /// exactly where ordinary delivery refuses before input: a proven death
    /// and a foreground the process table hides, not an unproven read.
    #[test]
    fn a_staged_recovery_stops_on_an_unmodelled_or_refused_pane() {
        use super::recovery_refused;
        use std::cell::Cell;
        let reads = Cell::new(0);
        let read = |liveness: PaneLiveness| {
            reads.set(reads.get() + 1);
            liveness
        };
        let every = [
            PaneLiveness::Alive,
            PaneLiveness::Dead,
            PaneLiveness::Unproven,
            PaneLiveness::Obscured,
        ];
        for liveness in every {
            assert!(recovery_refused(false, || read(liveness)), "{liveness:?}");
        }
        assert_eq!(
            reads.get(),
            0,
            "an unmodelled pane's liveness is never read"
        );
        for (liveness, refused) in every.into_iter().zip([false, true, false, true]) {
            assert_eq!(
                recovery_refused(true, || read(liveness)),
                refused,
                "{liveness:?}"
            );
        }
        assert_eq!(reads.get(), 4, "a modelled pane's liveness is read once");
    }

    /// Each row is the entry point, then what its last liveness read refuses
    /// for a pane that reads Alive, Dead, Unproven and Obscured. Only a spawn
    /// brief requires the proof; the others stop on a proven death and on a
    /// foreground the process table hides.
    #[test]
    fn the_last_liveness_read_refuses_by_entry_point() {
        use super::late_refusal;
        let dead = Some(LivenessRefusal::Dead);
        let unproven = Some(LivenessRefusal::Unproven);
        let obscured = Some(LivenessRefusal::Obscured);
        for (shape, refused) in [
            (Shape::Launch, [None, dead, unproven, obscured]),
            (Shape::Send, [None, dead, None, obscured]),
            (Shape::Interrupt, [None, dead, None, obscured]),
            (Shape::Context, [None, dead, None, obscured]),
        ] {
            let read = [
                PaneLiveness::Alive,
                PaneLiveness::Dead,
                PaneLiveness::Unproven,
                PaneLiveness::Obscured,
            ]
            .map(|liveness| late_refusal(shape, liveness));
            assert_eq!(read, refused, "{shape:?}");
        }
    }

    /// A pane read obscured before anything was typed refuses as itself, never
    /// as a dead pane: no body, a hold a later read can clear, and a line
    /// that names the hidden foreground and advises inspection. A dead pane
    /// keeps its own refusal.
    #[test]
    fn a_pre_input_refusal_names_an_obscured_pane_apart_from_a_dead_one() {
        use super::pre_input_failure;
        use crate::tracked::{FailedFault, Fault, ReasonClass, WaitClass};
        for shape in [Shape::Send, Shape::Interrupt, Shape::Launch, Shape::Context] {
            let request = request("lead", "body", shape);
            let mut err = Vec::new();
            let failure = pre_input_failure(&request, LivenessRefusal::Obscured, "/m/b", &mut err)
                .expect("the line");
            assert_eq!(failure, Failure::Obscured, "{shape:?}");
            let line = String::from_utf8(err).expect("text");
            assert!(line.contains("process table does not show"), "{line}");
            assert!(line.contains("inspect the seat"), "{line}");
            assert!(!line.contains("is a shell"), "{line}");
            let mut err = Vec::new();
            let dead = pre_input_failure(&request, LivenessRefusal::Dead, "/m/b", &mut err)
                .expect("the line");
            assert_eq!(dead, Failure::DeadPane, "{shape:?}");
        }
        assert_eq!(Failure::Obscured.body_file(), "");
        assert_eq!(Failure::Obscured.waitable(), Some(WaitClass::Unreadable));
        assert!(matches!(
            Failure::Obscured.fault(),
            Fault::Class(ReasonClass::PaneUnproven)
        ));
    }

    /// A refusal after the paste is never the pre-paste line: it names what
    /// reached the pane, warns about its shell, names the body and never
    /// advises a re-send, for every entry point and either reading.
    #[test]
    fn a_stopped_delivery_says_what_reached_the_pane_and_advises_no_re_send() {
        use super::{Stage, gone};
        for shape in [Shape::Send, Shape::Interrupt, Shape::Launch, Shape::Context] {
            for (refusal, liveness, seen) in [
                (LivenessRefusal::Dead, PaneLiveness::Dead, "is a shell"),
                (
                    LivenessRefusal::Unproven,
                    PaneLiveness::Unproven,
                    "not be proven",
                ),
                (
                    LivenessRefusal::Obscured,
                    PaneLiveness::Obscured,
                    "process table does not show",
                ),
            ] {
                let request = request("lead", "body", shape);
                let mut err = Vec::new();
                let stopped = gone(&request, refusal, Stage::Pasted, "/m/body.txt", &mut err)
                    .expect("the line");
                assert_eq!(
                    stopped,
                    Failure::Gone {
                        body_file: "/m/body.txt".into(),
                        stage: Stage::Pasted,
                        liveness,
                    }
                );
                let line = String::from_utf8(err).expect("text").to_lowercase();
                assert!(line.contains(seen), "{line}");
                assert!(
                    line.contains(&Stage::Pasted.clause().to_lowercase()),
                    "{line}"
                );
                assert!(line.contains("/m/body.txt"), "{line}");
                assert!(!line.contains("re-send"), "{line}");
                assert!(!line.contains("nothing"), "{line}");
            }
        }
    }

    #[test]
    fn a_tool_with_no_composed_signal_is_never_ready_however_settled() {
        // gemini and the unknown fallback carry NO composed signal: for
        // them readiness can only refuse, visibly, exactly as it did before
        // the settle arm was introduced.
        let stable = "a settled frame of some tool\n";
        assert!(pane_settled(Some(stable), Some(stable)));
        assert!(
            !unmodelled_ready(Some(stable), Some(stable), Composed::NONE),
            "an empty marker list is a refusal, not a fallback to settled-only"
        );
    }

    #[test]
    fn a_missing_or_empty_capture_is_never_settled() {
        assert!(!pane_settled(None, None));
        assert!(!pane_settled(None, Some("box")));
        assert!(!pane_settled(Some("box"), None));
        assert!(!pane_settled(Some(""), Some("")));
    }

    #[test]
    fn a_pane_that_keeps_changing_is_never_settled() {
        assert!(!pane_settled(Some("booting 1"), Some("booting 2")));
        assert!(!pane_settled(Some(""), Some("drawn")));
        assert!(!pane_settled(Some("drawn"), Some("")));
    }

    #[test]
    fn the_guarded_submit_sleep_budget_fits_1_2s_on_every_input_model() {
        // R10 pin: one settle (worst arm) plus up to three verification
        // reads. The retry bound itself is pinned by the counted tmux calls
        // in tests/it/deliver.rs — never by wall time.
        for model in [
            InputModel::BorderDelimited,
            InputModel::StyleDelimited,
            InputModel::Unmodelled,
        ] {
            let budget = settle_for(model) + VERIFY_POLL * 3;
            assert!(
                budget <= Duration::from_millis(1200),
                "{model:?}: {budget:?}"
            );
        }
    }

    #[test]
    fn the_under_lock_liveness_verdict_fails_closed() {
        // R10 pin: only a NAMED pid with a non-shell foreground is alive.
        assert!(instant_alive(Some(4242), false));
        assert!(!instant_alive(Some(4242), true));
        assert!(!instant_alive(None, false));
        assert!(!instant_alive(None, true));
    }

    /// The notice's unconfirmed line names its target and where its body is.
    #[test]
    fn the_notice_unconfirmed_line_names_its_target_and_body() {
        let line = super::unconfirmed_line(&request("a", "b", Shape::Context), "/m/b.txt");
        assert!(
            line.starts_with("ae: notice to worker UNCONFIRMED") && line.ends_with("/m/b.txt."),
            "{line}"
        );
    }

    /// Plumbing: the three remaining shapes that predate the notice keep their
    /// unconfirmed lines. Only an interrupt still allows a re-send, after a look
    /// at the pane: a spawn brief's paste may be staged in the seat (#360).
    #[test]
    fn the_three_older_shapes_keep_their_unconfirmed_lines() {
        let said = "UNCONFIRMED — submit not verified; body preserved at /m/b.txt.";
        let cases = [
            (Shape::Send, format!("ae: send to worker {said}")),
            (
                Shape::Interrupt,
                format!(
                    "ae: interrupt message to worker {said} Look at the pane first; \
                     re-send only if the text is not there."
                ),
            ),
            (Shape::Launch, format!("ae: spawn brief to worker {said}")),
        ];
        for (shape, line) in cases {
            assert_eq!(
                super::unconfirmed_line(&request("a", "b", shape), "/m/b.txt"),
                line
            );
        }
    }

    const POINTER: &str = "⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B in your session dir: messages/ae-1.ask.abc.txt — read it first ⟧ae-1⟧";

    /// A claude frame whose box holds `rows`: the first after the ornament,
    /// the rest as indented wrap rows.
    fn claude_box(rows: &[&str]) -> String {
        let rule = "─".repeat(60);
        let body: Vec<String> = rows
            .iter()
            .enumerate()
            .map(|(at, row)| {
                if at == 0 {
                    format!("❯\u{a0}{row}")
                } else {
                    format!("  {row}")
                }
            })
            .collect();
        format!(
            "transcript\n{rule}\n{}\n{rule}\n  footer\n",
            body.join("\n")
        )
    }

    fn judged(rows: &[&str]) -> Result<(), Unproven> {
        judge_notice(
            Some(&claude_box(rows)),
            InputModel::BorderDelimited,
            POINTER,
        )
    }

    #[test]
    fn only_a_box_holding_exactly_the_pointer_is_proven() {
        assert_eq!(judged(&[POINTER]), Ok(()));
        let (head, tail) = POINTER.split_at(60);
        assert_eq!(judged(&[head, tail]), Ok(()), "a wrap is rejoined");
    }

    #[test]
    fn a_box_holding_anything_else_is_other_text() {
        let human = format!("{POINTER} and more");
        assert_eq!(judged(&[human.as_str()]), Err(Unproven::Other));
        let widened = POINTER.replacen(" LONG", "  LONG", 1);
        assert_eq!(judged(&[widened.as_str()]), Err(Unproven::Other));
        assert_eq!(judged(&[&POINTER[..80]]), Err(Unproven::Other));
        assert_eq!(judged(&["something a human typed"]), Err(Unproven::Other));
    }

    #[test]
    fn an_empty_box_waits_and_a_missing_capture_is_unreadable() {
        assert_eq!(judged(&[""]), Err(Unproven::Empty));
        assert_eq!(
            judge_notice(None, InputModel::BorderDelimited, POINTER),
            Err(Unproven::Unreadable)
        );
        assert_eq!(
            judge_notice(Some(""), InputModel::BorderDelimited, POINTER),
            Err(Unproven::Unreadable)
        );
    }

    #[test]
    fn the_proof_waits_for_the_send_deferral_but_never_less_than_the_floor() {
        let secs = Duration::from_secs;
        assert_eq!(notice_budget(secs(30)), secs(30));
        assert_eq!(notice_budget(secs(1)), secs(2));
        assert_eq!(notice_budget(Duration::ZERO), secs(2));
    }

    #[test]
    fn every_unproven_line_names_the_seat_and_the_next_step() {
        for unproven in [Unproven::Other, Unproven::Empty, Unproven::Unreadable] {
            let line = unproven_line("lead", "%7", unproven, Duration::from_secs(30));
            assert!(
                line.contains("the lead pane (%7)")
                    && line.contains("press Enter there")
                    && line.contains("Ctrl-U"),
                "{unproven:?}: {line}"
            );
        }
        let other = unproven_line("lead", "%7", Unproven::Other, Duration::from_secs(30));
        assert!(other.contains("left untouched"), "{other}");
        let empty = unproven_line("lead", "%7", Unproven::Empty, Duration::from_secs(30));
        assert!(
            empty.contains("may still land") && empty.contains("within 30s"),
            "{empty}"
        );
    }

    const CLOUD_MEMORY: &str =
        include_str!("../../tests/fixtures/claude-cloud-memory/claude-cloud-memory-80x24.txt");
    const CLAUDE_TRUST: &str =
        include_str!("../../tests/fixtures/dialogseat/claude-2.1.330-plain-80x24.txt");
    const OPENCODE_HIGHLIGHTS: &str =
        include_str!("../../tests/fixtures/opencode-composer/opencode-highlights-home-80x24.txt");
    const CLOUD_NAME: &str = "Claude Code's \"Turn on cloud memory for local sessions?\" dialog";

    #[test]
    fn a_pane_blocker_is_the_named_drawing_first_then_the_vendor_question_then_a_quote() {
        assert_eq!(
            blocker_in(OPENCODE_HIGHLIGHTS, ToolKind::OpenCode),
            Some(PaneBlocker::Named(
                "OpenCode's \"What's new\" release-highlights dialog"
            ))
        );
        assert_eq!(
            blocker_in(CLOUD_MEMORY, ToolKind::Claude),
            Some(PaneBlocker::Human(CLOUD_NAME))
        );
        let asked = "Experimental setup\n\nEnable experimental tool sandboxing?\n\n❯ Yes\n  No\n";
        assert_eq!(
            blocker_in(asked, ToolKind::Claude),
            Some(PaneBlocker::Question(
                "Enable experimental tool sandboxing?".to_owned()
            ))
        );
        let marked = "? Turn on cloud memory for local sessions?\n\n❯ Yes\n  No\n";
        assert_eq!(
            blocker_in(marked, ToolKind::Claude),
            Some(PaneBlocker::Human(CLOUD_NAME)),
            "the question line alone names it, whatever marker leads it"
        );
    }

    #[test]
    fn a_busy_codex_seat_with_a_transcript_question_is_not_quoted() {
        let live = "Should I go on?\n\u{1b}[1;2m› \u{1b}[0man earlier, submitted line\n\u{1b}[1m›\u{1b}[0m \n\n  gpt  ~/x\n";
        assert_eq!(blocker_in(live, ToolKind::Codex), None);
        assert_eq!(
            blocker_in(&crate::deliver::region::plain_text(live), ToolKind::Codex),
            Some(PaneBlocker::Question("Should I go on?".to_owned())),
            "stripped of its bold prompt the same pane reads as no composer"
        );
    }

    #[test]
    fn the_cloud_memory_name_is_claudes_alone() {
        let question = "Turn on cloud memory for local sessions?";
        assert_eq!(ToolKind::Claude.human_dialog(question), Some(CLOUD_NAME));
        assert_eq!(ToolKind::Claude.human_dialog("Turn on cloud sync?"), None);
        assert_eq!(ToolKind::Claude.human_dialog(""), None);
        for other in [ToolKind::Codex, ToolKind::OpenCode, ToolKind::Unknown] {
            assert_eq!(other.human_dialog(question), None, "{other:?}");
        }
        assert_eq!(
            blocker_in(CLOUD_MEMORY, ToolKind::Unknown),
            Some(PaneBlocker::Question(question.to_owned())),
            "another tool quotes the same row without naming it"
        );
    }

    #[test]
    fn a_prompt_ae_recognises_and_a_pane_without_a_question_name_nothing() {
        assert_eq!(
            blocker_in(CLAUDE_TRUST, ToolKind::Claude),
            None,
            "the folder-trust dialog keeps the refusal text it has"
        );
        assert_eq!(
            blocker_in("fake transcript\nworking on it\n", ToolKind::Claude),
            None
        );
        assert_eq!(blocker_in("", ToolKind::Claude), None);
    }

    #[test]
    fn waitname_a_typed_option_is_not_the_dialog_question() {
        let frame = include_str!("../../tests/fixtures/stock-claude/question-40x23-2.1.358.txt");
        let draft = frame.replace("❯ 1.", "  1.").replace(
            "  4. Type something else",
            "❯ 4. PRIVATE transfer\n       PRIVATE tomorrow?",
        );
        let shown = blocker_in(&draft, ToolKind::Claude).map(|cause| cause.clause());
        assert!(!shown.is_some_and(|line| line.contains("PRIVATE")));
    }

    #[test]
    fn waitname_dialog_title_is_bounded_pane_data() {
        let frame = include_str!("../../tests/fixtures/claude-chrome-extension.txt");
        let title = format!("ab\u{7}cd{}PRIVATE", "é".repeat(170));
        let shown = frame.replace("Claude in Chrome extension detected", &title);
        let blocker = blocker_in(&shown, ToolKind::Claude).expect("the dialog is visible");
        let clause = blocker.clause();
        let safe = format!("abcd{}…", "é".repeat(155));
        assert!(clause.ends_with(&format!("\"{safe}\"")), "{clause:?}");
        assert!(!clause.contains("PRIVATE") && !clause.chars().any(char::is_control));
    }

    /// A spawn whose seat stands at Claude Code's Autocompact question says so. The
    /// bare refusal text left the owner without a hint.
    #[test]
    fn compactask_a_spawn_refusal_names_the_autocompact_question() {
        let frame = include_str!(
            "../../tests/fixtures/claude-autocompact-question/claude-autocompact-2.1.358-80col.esc"
        );
        let blocker = blocker_in(frame, ToolKind::Claude).expect("the question is named");
        assert!(
            !matches!(blocker, PaneBlocker::Question(_)),
            "ae knows it: {blocker:?}"
        );
        let reason = unready_reason(Some(&blocker));
        assert!(reason.contains("Claude Code"), "{reason}");
        assert!(reason.contains("Autocompact"), "{reason}");
        assert!(reason.ends_with("NOTHING was pasted"), "{reason}");
    }

    /// groktrust (issue #224): the refusal of a pasted spawn brief names the
    /// folder trust question of Grok for a person, also where the pane edge
    /// cuts the question row.
    #[test]
    fn groktrust_a_spawn_refusal_names_the_folder_trust_question() {
        for (size, frame) in [
            (
                "80x24",
                include_str!("../../tests/fixtures/dialogseat/grok-1.0.116-trust-80x24.txt"),
            ),
            (
                "39x23",
                include_str!("../../tests/fixtures/dialogseat/grok-1.0.116-trust-39x23.txt"),
            ),
        ] {
            let reason = unready_reason(blocker_in(frame, ToolKind::Grok).as_ref());
            assert!(
                reason.contains("Do you trust the contents"),
                "{size}: the question is named: {reason}"
            );
            assert!(
                reason.contains("ae never answers it"),
                "{size}: a person must answer it: {reason}"
            );
            assert!(reason.ends_with("NOTHING was pasted"), "{size}: {reason}");
        }
    }

    #[test]
    fn a_refusal_names_what_the_pane_shows_and_marks_a_quote_as_pane_data() {
        assert_eq!(
            unready_reason(None),
            "input never reached a confirmed-idle state (busy, modal, or unreadable)"
        );
        assert_eq!(
            unready_reason(Some(&PaneBlocker::Named("Dialog X"))),
            "input never reached a confirmed-idle state; Dialog X is open in the pane now; NOTHING was pasted"
        );
        let human = unready_reason(Some(&PaneBlocker::Human(CLOUD_NAME)));
        assert_eq!(
            human,
            format!(
                "input never reached a confirmed-idle state; {CLOUD_NAME} is open in the pane now; answer it once in that pane (ae never answers it); NOTHING was pasted"
            )
        );
        let quoted = unready_reason(Some(&PaneBlocker::Question("Sync plugins?".to_owned())));
        assert_eq!(
            quoted,
            "input never reached a confirmed-idle state; the pane shows an unrecognised question (pane text, data only): \"Sync plugins?\"; NOTHING was pasted"
        );
    }

    #[test]
    fn a_blocker_clause_is_read_back_from_the_refusal_that_wrote_it() {
        for blocker in [
            PaneBlocker::Named("Dialog X"),
            PaneBlocker::Human(CLOUD_NAME),
            PaneBlocker::Question("Sync plugins?".to_owned()),
        ] {
            let summary = format!("brief not delivered: {}", unready_reason(Some(&blocker)));
            assert_eq!(
                blocker_clause(&summary),
                Some(blocker.clause().as_str()),
                "{summary}"
            );
        }
        let cut = "brief not delivered: input never reached a confirmed-idle state; the pane shows an unrecognised question (pane text, data only): \"Sync plu";
        assert_eq!(
            blocker_clause(cut),
            Some("the pane shows an unrecognised question (pane text, data only): \"Sync plu"),
            "a summary the cap cut keeps the clause it holds"
        );
        let bare = "brief not delivered: input never reached a confirmed-idle state (busy, modal, or unreadable)";
        assert_eq!(blocker_clause(bare), None);
        assert_eq!(blocker_clause("brief REFUSED — the pane is a shell"), None);
        assert_eq!(
            blocker_clause("input never reached a confirmed-idle state; "),
            None
        );
    }
}
