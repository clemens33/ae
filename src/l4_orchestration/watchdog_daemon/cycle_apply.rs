//! The cycle's applying steps: what the daemon does with a pane's booked effects, the auto reseat, the trust answers and the notices.

use super::{
    ACTOR, AUTO_PLACEHOLDER, Acting, AutoAct, AutoSeat, Carry, Cycle, DoneProgress, Effect, Event,
    HarnessState, Journal, OVERDUE_SUMMARY, Observation, PaneState, QuietKind, QuietQuery,
    QuietResolution, QuotaCarry, RETRY_PLACEHOLDER, SeatVerdict, SweepAlert, Timestamp, UNIX_EPOCH,
    Verdict, WaitCheck, WaitEnded, Write, age_secs, announced, auto_acts_with, declared_clause,
    done_challenge_text, entry_mut, epoch_second, latest_relevant_event, launch_id_for,
    limit_wake_text, naming, nudge_words, quiet_reason, read_events, record_nudge, record_sweep,
    slot_latched, stale_display, store, sweep_effects, system_time_from_epoch, target_moved_text,
    tmux, tracked, transport, wait_challenge_text,
};
use super::{DeathEpisode, deadnotice, left_overview};
use crate::{tool::ToolKind, vendorblock};

fn paste_spent(sent: &transport::Delivery) -> bool {
    sent.code == Some(0) || sent.stdout.trim() == crate::send::PASTE_HELD_MARKER
}

// These are the child's existing proofs. An arbitrary nonzero exit
// or a signal after Enter proves no particular input boundary.
fn delivery_evidence(sent: &transport::Delivery) -> &'static str {
    let says = |marker: &str| sent.stdout.lines().any(|line| line == marker);
    if says(crate::send::STAGED_MARKER) {
        "the helper could not confirm submission and text may remain in the composer"
    } else if says(crate::send::PASTE_HELD_MARKER) {
        "the helper pasted text and stopped before Enter"
    } else if sent.code == Some(0) {
        "the helper reported success"
    } else if says(crate::send::RECOVERY_HELD_MARKER) {
        "recovery pressed nothing"
    } else if says(crate::send::RETRYABLE_MARKER) {
        "the helper refused before input"
    } else {
        "delivery is unconfirmed"
    }
}

/// A wrapped cell can include hints, a prompt or the rule above the dialog.
/// The display projection turns that rule into a row of question marks.
fn limit_quote(summary: &str) -> &str {
    let summary = summary.trim();
    let quote = summary
        .strip_prefix(crate::events::LIMIT_USAGE)
        .and_then(|tail| tail.split_once(": "))
        .map_or(summary, |(_, cell)| cell);
    // The projected prompt follows the closing parenthesis of the time
    // zone. A lone question mark inside the notice can precede the reset.
    let quote = quote.find(") ? ").map_or(quote, |at| &quote[..=at]);
    [
        "─",
        "▔",
        " ???",
        "❯",
        "Use your limit reset",
        "/usage-credits",
    ]
    .into_iter()
    .fold(quote, |text, stop| {
        text.split_once(stop).map_or(text, |(head, _)| head)
    })
    .trim()
}

/// The display column can cut the notice short or leave just the start
/// of a hint after it. In either case the common prefix is all we know.
/// A row of v2026.12.156 spells the vendor's `·` and `’` as the cut's `?`.
fn same_limit_notice(saved: &str, live: &str) -> bool {
    let (old, new) = (limit_quote(saved), limit_quote(live));
    let cut = old.ends_with('…') || new.ends_with('…');
    let (old, new) = (old.trim_end_matches('…'), new.trim_end_matches('…'));
    let same = |(was, is): (char, char)| was == is || (was == '?' && matches!(is, '-' | '\''));
    old.chars().zip(new.chars()).all(same) && (cut || old.chars().count() == new.chars().count())
}

impl Cycle<'_> {
    /// The RESOLVED quiet suppression for one pane: `done` while its episode
    /// is live, a wait until the human's own input in the pane ends it. A wait
    /// that ended THIS cycle is returned with the suppression's absence, so
    /// the nudge that follows can name it.
    pub(super) fn resolve_quiet(
        &self,
        query: &QuietQuery<'_>,
        done_progress: DoneProgress,
    ) -> QuietResolution {
        let Some(relevant) =
            latest_relevant_event(query.events, self.session, query.slot, query.agent)
        else {
            return QuietResolution::NONE;
        };
        let Some(kind) = quiet_reason(&relevant) else {
            return QuietResolution::NONE;
        };
        if kind == QuietKind::Done {
            return QuietResolution {
                quiet: (!matches!(
                    done_progress,
                    DoneProgress::None | DoneProgress::Lapsed { .. }
                ))
                .then_some(kind),
                ended: None,
            };
        }
        let delivered = crate::watchdog::last_watchdog_delivery(
            query.events,
            self.session,
            query.slot,
            query.agent,
        );
        if crate::watchdog::human_input_ends_wait(query.activity, relevant.event.ts, delivered) {
            let input_age_secs = query
                .activity
                .and_then(|epoch| i64::try_from(epoch).ok())
                .map_or(0, |epoch| age_secs(query.now, epoch));
            return QuietResolution {
                quiet: None,
                ended: Some(WaitEnded {
                    kind,
                    input_age_secs,
                }),
            };
        }
        QuietResolution {
            quiet: Some(kind),
            ended: None,
        }
    }

    /// Journal that this session's seat drew the block standing on `drawn`:
    /// the session's own lead hears of it whatever its config reaches. The
    /// event names the record that stands, a new one or the one this seat hit
    /// again.
    fn journal_drawn(
        &self,
        root: &std::path::Path,
        drawn: &crate::vendorblock::Scope,
        on: &Acting<'_>,
        err: &mut impl Write,
    ) {
        if let Some(standing) = crate::vendorblock::block(root, drawn, on.seen.now_epoch) {
            let _ = super::Journal {
                meta_dir: self.meta_dir,
                session: self.session,
            }
            .record_referring(
                crate::vendorblock::WRITTEN_ACTION,
                on.agent,
                &standing.identity(),
                &format!("vendor block drawn: {}", standing.stem()),
                err,
            );
        }
    }

    fn drawn_scope(&self, slot: &str, tool: ToolKind) -> Option<vendorblock::Scope> {
        let root = self.meta_dir.parent()?.parent()?;
        let global = crate::doors::config_file(crate::shape::current(), root);
        let cfg =
            crate::config::read_identity(Some(global.as_path()), self.local_config.as_deref()).ok();
        let entry = self.roster.iter().find(|entry| entry.slot == slot);
        let client = match entry {
            Some(entry) => Some(super::seat_client_label(entry, cfg.as_ref())),
            None => cfg.as_ref().and_then(|cfg| sole_client_of(cfg, tool)),
        }?;
        // An `OpenCode` client serves several upstream providers: the scope is
        // the provider the seat's profile model id names, else the client's.
        let provider = entry.and_then(|entry| {
            crate::vendorblock::profile_provider(cfg.as_ref()?, entry.profile.as_deref()?)
        });
        Some(vendorblock::Scope::new(&client, tool, provider))
    }

    /// Write the block record of this seat's scope under the session's own state
    /// root (`<root>/sessions/<name>`'s grandparent) and tell the human which
    /// word clears it. The scope is the seat's `[clients]` label, or for an
    /// `OpenCode` seat whose profile model id is `provider/model` that upstream
    /// provider, so a block on one provider leaves the other providers of the
    /// same client usable. A seat the roster no longer names falls back to the ONE
    /// configured client of the harness that drew the line, and a harness with
    /// several is never guessed at. A write that fails is said on the watchdog's
    /// stderr and stops nothing: the journal's `limit` record already says what
    /// happened.
    fn block_scope(
        &self,
        on: &Acting<'_>,
        block: (crate::vendorblock::Kind, crate::tool::ToolKind, &str),
        err: &mut impl Write,
    ) {
        let (kind, tool, reason) = block;
        let reason = match crate::vendorblock::clean(reason) {
            clean if clean.is_empty() => kind.word().to_owned(),
            clean => clean,
        };
        let head = format!("hit a vendor {} block: {reason}", kind.word());
        let Some(root) = self.meta_dir.parent().and_then(std::path::Path::parent) else {
            self.notify(
                on.agent,
                &format!("{head} — it is not recorded: no state root"),
            );
            return;
        };
        let Some(scope) = self.drawn_scope(on.slot, tool) else {
            let _ = writeln!(
                err,
                "ae: watchdog: {}: no single client scope of {} to block ({}); the limit record stands",
                on.agent,
                tool.as_str(),
                kind.word()
            );
            self.notify(
                on.agent,
                &format!("{head} — no single client scope to block; the limit record stands"),
            );
            return;
        };
        let drawn = scope.clone();
        let record = crate::vendorblock::Record {
            tool: scope.tool,
            client: scope.client,
            since: on.seen.now_epoch,
            kind,
            seat: on.agent.to_owned(),
            reason,
            provider: scope.provider,
        };
        if crate::vendorblock::parse(crate::vendorblock::render(&record).as_bytes()).is_err() {
            let _ = writeln!(
                err,
                "ae: watchdog: {}: a vendor block record for {:?} would be unreadable; not written",
                on.agent,
                record.scope()
            );
            self.notify(
                on.agent,
                &format!("{head} — the record would be unreadable; the limit record stands"),
            );
            return;
        }
        match crate::vendorblock::record_first(root, &record) {
            Ok(first) => {
                self.journal_drawn(root, &drawn, on, err);
                if first {
                    let _ = writeln!(
                        err,
                        "ae: watchdog: {}: scope {} is blocked ({}): {}",
                        on.agent,
                        record.scope(),
                        kind.word(),
                        record.reason
                    );
                }
                self.notify(
                    on.agent,
                    &format!(
                        "{head} — its scope is refused for every spawn until `{}`",
                        record.clear_command()
                    ),
                );
            }
            Err(why) => {
                let _ = writeln!(
                    err,
                    "ae: watchdog: {}: could not record the {} block of {}: {why}",
                    on.agent,
                    kind.word(),
                    record.scope()
                );
                self.notify(
                    on.agent,
                    &format!("{head} — it could not be recorded; the limit record stands"),
                );
            }
        }
    }

    /// The seat's limits and completed moves, newest first in journal order.
    /// A move and the next limit can share a timestamp.
    fn limit_history<'a>(
        &self,
        events: &'a [Event],
        slot: &str,
        agent: &str,
    ) -> impl Iterator<Item = &'a Event> {
        events.iter().rev().filter(move |event| {
            event.actor == ACTOR
                && matches!(
                    event.action.as_str(),
                    "limit" | crate::autoreseat::DONE_ACTION
                )
                && crate::watchdog::event_is_addressed_to(event, self.session, slot, agent)
        })
    }

    /// What start this sight can name and whether a move warrants a fresh
    /// booking. Check both before accounting and under the journal lock.
    fn limit_sight<'a>(
        &self,
        events: &[Event],
        (slot, agent): (&str, &str),
        start: Option<&'a str>,
        confirmed: bool,
        summary: impl FnOnce() -> String,
    ) -> (Option<&'a str>, bool) {
        let mut history = self.limit_history(events, slot, agent).peekable();
        let moved = history
            .peek()
            .is_some_and(|event| event.action == crate::autoreseat::DONE_ACTION);
        let last = history.find(|event| event.action == "limit");
        let start = crate::autoreseat::limit_start(slot, start).filter(|_| {
            confirmed
                || last
                    .and_then(|event| event.summary.as_deref())
                    .is_none_or(|old| !same_limit_notice(old, &summary()))
        });
        // A redraw leaves the old episode Done. A clear, a spawn or the
        // first proven limit of the new start ends this exception.
        let replaces = start.is_some()
            && last.is_some_and(|event| event.reference.as_deref().is_none_or(str::is_empty))
            && crate::autoreseat::episode(events, self.session, slot, agent)
                .is_some_and(|open| open.terminal == Some(crate::autoreseat::Outcome::Done));
        (start, moved || replaces)
    }

    /// A limit drawn after a move gets its own first sight without a release.
    /// A failed write already spent that sight and owes just the retry.
    pub(super) fn clear_moved_limit(
        &self,
        state: &mut PaneState,
        seen: &Observation,
        confirmed: bool,
        events: &[Event],
        slot: &str,
        agent: &str,
    ) {
        if state.limit_since.is_none() || state.limit_unwritten.is_some() {
            return;
        }
        let cell = seen.limit_notice.as_deref();
        let (_, fresh) = self.limit_sight(
            events,
            (slot, agent),
            cell.and(seen.start.as_deref()),
            confirmed,
            || crate::state::summary_for("limit", &super::accounting::limit_summary(cell)),
        );
        if fresh {
            super::accounting::clear_limit(state);
        }
    }

    /// A move, a return from death or a new session allows a new limit row.
    pub(super) fn recorded_limit(
        &self,
        (slot, agent): (&str, &str),
        events: &[Event],
    ) -> Option<i64> {
        let session = self.session;
        let mut after = events.rsplit(|event| {
            event.actor == ACTOR
                && (matches!(
                    event.action.as_str(),
                    crate::autoreseat::DONE_ACTION | "dead-cleared" | deadnotice::BACK_ACTION
                ) || (event.action == "limit"
                    && self.started.is_some_and(|at| event.ts.epoch() < at)))
                && crate::watchdog::event_is_addressed_to(event, session, slot, agent)
        });
        let current = after.next().unwrap_or_default();
        let open = crate::autoreseat::episode(current, session, slot, agent)?;
        // This suffix omits the done, so its first row can be the redraw.
        // Restore the actual first sight when the next row named a start.
        let named = self
            .limit_history(current, slot, agent)
            .next()
            .filter(|row| crate::autoreseat::limit_start(slot, row.reference.as_deref()).is_some());
        Some(named.map_or(open.key, |row| row.ts).epoch())
    }

    /// A restarted watchdog can read a clean pane before it ever saw the
    /// limit. Release the journal episode unless accounting already did.
    pub(super) fn missed_limit_release(
        &self,
        on: &Acting<'_>,
        state: &PaneState,
        effects: &[Effect],
    ) -> bool {
        let seen = on.seen;
        let prompt_holds =
            seen.sweep.is_some() && self.knobs.sweep.enabled() && seen.human_prompt.is_some();
        state.limit_since.is_none()
            && !effects.contains(&Effect::QuotaRefresh)
            && !state.dead_latched
            && !seen.is_dead
            && seen.capture_ok
            && !super::accounting::at_limit(state, seen)
            && !prompt_holds
            // Match latched_identities even after a move or a death.
            && crate::autoreseat::episode(on.events, self.session, on.slot, on.agent).is_some()
    }

    /// Whether to deliver the adjacent notice or scope block. A failed journal
    /// write owes only the row on retry, never a second delivery.
    pub(super) fn record_limit(
        &self,
        on: &Acting<'_>,
        state: &mut PaneState,
        summary: &str,
        adjacent: Option<&Effect>,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let agent = on.agent;
        let journal = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        };
        let scope = match adjacent {
            Some(Effect::BlockScope { tool, .. }) => self.drawn_scope(on.slot, *tool),
            _ => None,
        };
        let mut retry_block = false;
        let decided = store::open(self.meta_dir).append_event_decided(|source| {
            let events = crate::watchdog::login::ledger(source).map_err(Some)?;
            let (start, fresh) = self.limit_sight(
                &events,
                (on.slot, agent),
                state.limit_start.as_deref(),
                state.limit_menu,
                || crate::state::summary_for("limit", summary),
            );
            if !fresh && let Some(since) = self.recorded_limit((on.slot, agent), &events) {
                state.limit_since = Some(since);
                if summary.starts_with(crate::events::LIMIT_USAGE) {
                    return Err(None);
                }
                // Match the newest receipt after this seat's limit to its current scope.
                let live = crate::state::summary_for("limit", summary);
                let mut written = None;
                for row in events.iter().rev().filter(|row| {
                    row.actor == ACTOR
                        && crate::watchdog::event_is_addressed_to(row, self.session, on.slot, agent)
                }) {
                    if row.action == vendorblock::WRITTEN_ACTION && written.is_none() {
                        let key = row.reference.as_deref().unwrap_or_default();
                        let target = vendorblock::notice_target(key);
                        written =
                            Some(matches!((target, &scope), (Some((_, t)), Some(s)) if t.names(s)));
                    } else if row.action == "limit" {
                        if let Some(old) = row.summary.as_deref()
                            && !same_limit_notice(old, &live)
                        {
                            // Book changed words so the next restart compares with them.
                            break;
                        }
                        retry_block = row.summary.is_none() || written != Some(true);
                        return Err(None);
                    }
                }
            }
            Ok(journal.referring_line("limit", (agent, ""), start.unwrap_or_default(), summary))
        });
        let why = match decided {
            Ok(Ok(())) => return Ok(true),
            Ok(Err(None)) => return Ok(retry_block),
            Ok(Err(Some(why))) => why,
            Err(why) => why.to_string(),
        };
        state.limit_unwritten = Some(summary.to_owned());
        writeln!(err, "ae: watchdog: limit for {agent} not recorded: {why}")?;
        Ok(true)
    }

    /// Perform one effect.
    #[allow(
        clippy::too_many_lines,
        reason = "one arm per effect, each the effect's whole delivery and record"
    )]
    pub(super) fn apply(
        &self,
        effect: &Effect,
        on: &Acting<'_>,
        state: &mut PaneState,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let agent = on.agent;
        if let Effect::Emit {
            action: "human-prompt",
            summary,
        } = effect
            && on.seen.sweep.is_some()
            && let Some(prompt) = &on.seen.human_prompt
            && !self.held_copy_notice(on)
        {
            self.tell_held_prompt(on, super::accounting::prompt_identity(prompt), summary, err)?;
        }
        // The account-consent dialog is told to its lead and orchestrator
        // once per episode, after the sweep's own line.
        if matches!(
            effect,
            Effect::Emit {
                action: "human-prompt",
                ..
            }
        ) {
            self.tell_consent(on, err);
        }
        match effect {
            // A panel's naming and an unreachable failure are keyed to their
            // tool start: what the quiet gate ages from, what a new start ends.
            Effect::Emit { action, summary }
                if crate::autotrust::panel_named(summary)
                    || (*action == "alert" && summary.starts_with(crate::events::UNREACHABLE)) =>
            {
                Journal {
                    meta_dir: self.meta_dir,
                    session: self.session,
                }
                .record_referring(
                    action,
                    agent,
                    on.seen.start.as_deref().unwrap_or_default(),
                    summary,
                    err,
                )
            }
            // The dead latch's records are routed to the seat's slot.
            Effect::Emit { action, summary } if deadnotice::routes_to_slot(action, summary) => {
                self.emit_at(action, (agent, on.slot), summary, err)
            }
            Effect::Emit { action, summary } => self.emit(action, agent, summary, err),
            Effect::Notify(text) => {
                self.notify(agent, text);
                Ok(())
            }
            Effect::Note(text) => {
                writeln!(err, "ae: watchdog: {agent}: {text}")?;
                Ok(())
            }
            Effect::BlockScope { kind, tool, reason } => {
                self.block_scope(on, (*kind, *tool, reason), err);
                Ok(())
            }
            Effect::AnswerTrust { name } => self.answer_trust(*name, on, state, err),
            Effect::SweepNudge => self.sweep_nudge(on, state, err),
            Effect::ReseatContinuation {
                owed,
                overview,
                requested,
            } => self.reseat_continuation(owed, *overview, *requested, on, state, err),
            Effect::SelfReseatClaim => self.self_reseat_claim(on, err),
            Effect::SelfReseatNotice { reference, text } => {
                self.self_reseat_notice(on, (reference, text), err)
            }
            // Cycle-level by design: `run` collects it and performs the ONE
            // pass after the sweep, outside every per-pane path.
            Effect::QuotaRefresh => Ok(()),
            Effect::ReconcileWedge => {
                // The DURABLE half of the wedge clear.
                if crate::session::alert_reason_in(on.events, self.session, on.slot, agent)
                    .is_some()
                {
                    let alert = on
                        .seen
                        .sweep
                        .zip(state.sweep.last_delivered)
                        .and_then(|(seen, last)| seen.clearance(last))
                        .unwrap_or(SweepAlert::ClearWedge);
                    self.emit(alert.action(), agent, &alert.summary(), err)?;
                }
                Ok(())
            }
            Effect::Nudge => {
                let idle_age = (on.seen.harness.frame == HarnessState::Idle)
                    .then(|| {
                        state
                            .idle_since_epoch
                            .map(|at| age_secs(on.seen.now_epoch, at))
                    })
                    .flatten();
                let display = stale_display(idle_age.unwrap_or(on.seen.last_actor_event_age_secs));
                let waiting = on.seen.own_work.reason(on.seen.now_epoch);
                let (text, summary) = nudge_words(
                    self.goal.as_deref(),
                    self.meta_dir,
                    idle_age,
                    &display,
                    waiting.as_deref(),
                    declared_clause(on.events, self.session, on.slot, agent).as_deref(),
                    on.seen.ended_wait,
                );
                let code = self
                    .deliver(agent, &text, "nudge", &summary, None, Some(on.slot))
                    .code;
                self.reachable_again(on, "nudge", code, err)?;
                let delivered = code == Some(0);
                for effect in record_nudge(state, delivered, &self.knobs, &display) {
                    self.apply(&effect, on, state, err)?;
                }
                Ok(())
            }
            Effect::LimitProbe => {
                let action = crate::watchdog::LIMIT_PROBE_ACTION;
                let start = on.seen.start.as_deref();
                let (sent, proof_lost) = self.deliver_observed(
                    agent,
                    crate::watchdog::LIMIT_PROBE_TEXT,
                    (action, "check the overview under a usage limit"),
                    (start, None),
                    Some(on.slot),
                    &[("AE_SEND_DEFER_SEC", "0")],
                );
                // Spend the turn in carry before any fallible publication.
                // Even a failed child can have left the text in the composer.
                let staged = sent
                    .stdout
                    .lines()
                    .any(|line| line == crate::send::STAGED_MARKER);
                let now = on.seen.now_epoch;
                let start = start.unwrap_or_default();
                let journal = Journal {
                    meta_dir: self.meta_dir,
                    session: self.session,
                };
                // Missing status can mean a signal after Enter. If we also lost
                // the proof, suppress another paste even if the name recovers.
                if paste_spent(&sent) || staged || (proof_lost && sent.code.is_none()) {
                    state.probe_sent = Some(now);
                } else {
                    state.probe_refusals.push(now);
                    let line = journal.referring_line_at(
                        Timestamp::from_epoch(now),
                        action,
                        (agent, on.slot),
                        start,
                        "usage limit probe refused",
                        &[("outcome", "refused")],
                    );
                    if let Err(why) = store::open(self.meta_dir).append_event(&line) {
                        writeln!(
                            err,
                            "ae: watchdog: {action} for {agent} not recorded: {why}"
                        )?;
                    }
                }
                if staged {
                    let reference = format!("{action}-unconfirmed:{start}:{now}");
                    let message = format!(
                        "The limit probe for {agent} is unconfirmed. Pane {} may still hold its text, alone or with other text. Check the box. Edit the text and press Enter to send it, or clear it with Ctrl-U.",
                        on.pane
                    );
                    journal.tell_once(&reference, &message, err)?;
                }
                self.reachable_again(on, action, sent.code, err)
            }
            Effect::LimitWake { reset } => {
                let text = limit_wake_text(self.goal.as_deref(), self.meta_dir, *reset);
                let summary = format!(
                    "usage limit reset at {} — continuation turn",
                    Timestamp::from_epoch(*reset)
                );
                let reference = reset.to_string();
                let sent = self.deliver(
                    agent,
                    &text,
                    crate::watchdog::LIMIT_WAKE_ACTION,
                    &summary,
                    Some(&reference),
                    Some(on.slot),
                );
                self.reachable_again(on, crate::watchdog::LIMIT_WAKE_ACTION, sent.code, err)?;
                // Each paste spends its reset, even before Enter.
                if paste_spent(&sent) {
                    state.limit_woken = Some(*reset);
                } else {
                    state.limit_wake_attempts = state.limit_wake_attempts.saturating_add(1);
                }
                Ok(())
            }
            Effect::DoneChallenge {
                confirmations,
                required,
                done_age_secs,
            } => {
                let text = done_challenge_text(
                    self.goal.as_deref(),
                    self.meta_dir,
                    *done_age_secs,
                    *confirmations,
                    *required,
                );
                let summary = crate::watchdog::challenge_summary(
                    crate::watchdog::Challenge::Done,
                    confirmations.saturating_add(1),
                    *required,
                );
                let launch = launch_id_for(&self.launch_ids, on.slot);
                let code = self
                    .deliver(
                        agent,
                        &text,
                        "done-challenge",
                        &summary,
                        launch,
                        Some(on.slot),
                    )
                    .code;
                self.reachable_again(on, "done-challenge", code, err)
            }
            Effect::DoneHeld {
                confirmations,
                required,
            } => {
                // Journal only: the record IS the credit the fold admits, so
                // it carries the launch witness exactly as a challenge does.
                let summary = crate::watchdog::challenge_summary(
                    crate::watchdog::Challenge::Done,
                    confirmations.saturating_add(1),
                    *required,
                );
                Journal {
                    meta_dir: self.meta_dir,
                    session: self.session,
                }
                .record_referring(
                    crate::watchdog::DONE_HELD_ACTION,
                    agent,
                    launch_id_for(&self.launch_ids, on.slot).unwrap_or_default(),
                    &summary,
                    err,
                )
            }
            Effect::WaitHeld { reason, on: target } => {
                // Journal only, keyed to the launch witness as a challenge
                // is; the wait fold reads it back through
                // `Event::wait_held` (#225).
                let held = match on.seen.quiet {
                    Some(QuietKind::Blocked) => crate::watchdog::WaitState::Blocked,
                    _ => crate::watchdog::WaitState::WaitingAgent,
                };
                let summary = crate::watchdog::wait_held_summary(held, *reason, target.as_deref());
                Journal {
                    meta_dir: self.meta_dir,
                    session: self.session,
                }
                .record_referring(
                    crate::watchdog::WAIT_HELD_ACTION,
                    agent,
                    launch_id_for(&self.launch_ids, on.slot).unwrap_or_default(),
                    &summary,
                    err,
                )
            }
            Effect::TargetMoved { moved, age_secs } => {
                let target =
                    crate::session::declaration_of(on.events, self.session, on.slot, agent)
                        .and_then(|(declared, _)| declared.wait_on.as_deref())
                        .unwrap_or("its target");
                let (text, summary) = target_moved_text(
                    self.goal.as_deref(),
                    self.meta_dir,
                    *age_secs,
                    target,
                    moved,
                );
                let action = crate::watchdog::TARGET_MOVED_ACTION;
                let number = moved.ordinal.to_string();
                let code = self
                    .deliver(agent, &text, action, &summary, Some(&number), Some(on.slot))
                    .code;
                self.reachable_again(on, action, code, err)
            }
            Effect::WaitChallenge {
                confirmations,
                required,
                wait_age_secs,
                state,
                escalated,
            } => {
                let launch = launch_id_for(&self.launch_ids, on.slot);
                let owed = crate::watchdog::wait_goal_owed(
                    on.events,
                    self.session,
                    on.slot,
                    agent,
                    launch,
                );
                let target =
                    crate::session::declaration_of(on.events, self.session, on.slot, agent)
                        .and_then(|(declared, _)| declared.wait_on.as_deref());
                let text = wait_challenge_text(
                    self.goal.as_deref().filter(|_| owed),
                    self.meta_dir,
                    &WaitCheck {
                        age: *wait_age_secs,
                        confirmations: *confirmations,
                        required: *required,
                        state: *state,
                        escalated: *escalated,
                        target,
                    },
                );
                let num = confirmations.saturating_add(1);
                let summary = crate::watchdog::challenge_summary(
                    crate::watchdog::Challenge::Wait(*state),
                    num,
                    *required,
                );
                let code = self
                    .deliver(
                        agent,
                        &text,
                        "wait-challenge",
                        &summary,
                        launch,
                        Some(on.slot),
                    )
                    .code;
                self.reachable_again(on, "wait-challenge", code, err)
            }
        }
    }

    /// The reference prefix of the owner line for a dialog on `on`'s seat in
    /// its current launch and start, and the whole reference for `dialog`.
    pub(super) fn held_prompt_reference(&self, on: &Acting<'_>, dialog: u64) -> (String, String) {
        let launch = launch_id_for(&self.launch_ids, on.slot);
        let start = on.seen.start.as_deref().unwrap_or_default();
        let prefix = format!(
            "human-prompt:{}:{}:{start}:",
            on.slot,
            launch.unwrap_or_default()
        );
        let reference = format!("{prefix}{dialog:016x}");
        (prefix, reference)
    }

    /// Tell the owner once for the standing dialog, through the shared chat.
    /// The newest notice or clear also witnesses the episode across a restart.
    fn tell_held_prompt(
        &self,
        on: &Acting<'_>,
        dialog: u64,
        summary: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let (prefix, reference) = self.held_prompt_reference(on, dialog);
        let notice = format!("{} is waiting for you: {summary}", on.agent);
        let owed = |rows: &[Event]| {
            let standing = rows.iter().rev().find(|event| {
                event.actor == ACTOR
                    && (super::told_of(event).is_some_and(|value| value.starts_with(&prefix))
                        || (event.action == "human-prompt-cleared"
                            && event.target.as_deref() == Some(on.agent)))
            });
            standing.is_none_or(|event| event.reference.as_deref() != Some(&reference))
        };
        if !owed(on.events) {
            return Ok(());
        }
        self.journal().tell_if(&reference, &notice, err, owed)
    }

    /// After a delivery to a seat whose unreachable failure stands: ONE
    /// `alert-cleared` once the helper's own record of `action` says it landed.
    fn reachable_again(
        &self,
        on: &Acting<'_>,
        action: &str,
        code: Option<i32>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if !on.seen.unreachable || code != Some(0) {
            return Ok(());
        }
        let Some(events) = self.delivery_events() else {
            return Ok(());
        };
        let landed = events.iter().rev().find(|event| {
            event.action == action
                && crate::watchdog::event_is_addressed_to(event, self.session, on.slot, on.agent)
        });
        if landed.is_some_and(crate::events::landed) {
            let summary = format!("{} — {action} landed", crate::events::REACHABLE_AGAIN);
            self.emit("alert-cleared", on.agent, &summary, err)?;
        }
        Ok(())
    }

    /// Deliver one sweep prompt and book what happened.
    pub(super) fn sweep_nudge(
        &self,
        on: &Acting<'_>,
        state: &mut PaneState,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let Some(observed) = on.seen.sweep.as_ref() else {
            // Unreachable by construction: only the sweep branch emits this
            // effect, and it runs only where the observation exists.
            writeln!(
                err,
                "ae: watchdog: sweep prompt for {} had no sweep reading — skipped",
                on.agent
            )?;
            return Ok(());
        };
        let Some(overview) = on.overview else {
            // A failed fleet read suppresses the change gate, so this is also
            // unreachable by construction. Keep the refusal loud if those two
            // paths ever drift.
            writeln!(
                err,
                "ae: watchdog: sweep nudge for {} had no fleet overview — skipped",
                on.agent
            )?;
            return Ok(());
        };
        let booking = state.desk.take();
        let pulse = state.pulse.take();
        if !observed.overview_changed {
            // Unreachable by construction: only a changed overview is due. A
            // desk edge alone waits for one, unclaimed.
            return Ok(());
        }
        // The turn is booked under the hash of what its body reflects: with
        // the pulse read, the set read now, which a told set equals.
        let turn = pulse
            .as_ref()
            .map(|pulse| overview.rehashed(pulse.pulse_hash(&overview.hash)));
        // Pasted before and left to the human, with or without the change
        // block, and the booking did not follow: it is booked now, never
        // resent, and a pending pulse waits for the human's composer.
        if let Some(left) = overview.left_form(on.events, pulse.as_ref()) {
            state.sweep.wake = crate::watchdog::SweepWake::Ordinary;
            return self.record_overview(on, state, &left, true, err);
        }
        let overview = turn.as_ref().unwrap_or(overview);
        // A stale desk is told only under a stored claim: the observation's
        // booking, claimed over exactly what that observation read. A tick or
        // overview delivered since then holds this turn whole.
        let desk = match booking {
            Some(booking) if observed.desk_stale => {
                match self.claim_desk(booking, on.slot, err)? {
                    DeskClaim::Held => return Ok(()),
                    DeskClaim::Skipped => None,
                    DeskClaim::Claimed(previous, claim, line) => Some((previous, claim, line)),
                }
            }
            _ => None,
        };
        if desk.is_none() && !self.spacing_unmoved(on, err)? {
            return Ok(());
        }
        // A changed pulse is told only under its stored claim, taken over
        // exactly the set and delivery stamp the observation read. A claim
        // that cannot be stored holds the whole turn, desk line included.
        let told = match pulse.filter(crate::pulse::Sighting::pending) {
            Some(pulse) => match self.claim_pulse(pulse, overview, on.slot, err)? {
                PulseClaim::Claimed(pulse) => Some(pulse),
                PulseClaim::Unproven => None,
                PulseClaim::Held => {
                    if let Some((previous, claim, _)) = &desk {
                        self.unclaim_desk(previous, claim, err)?;
                    }
                    return Ok(());
                }
            },
            None => None,
        };
        // Delivery is CHECKED.
        let body = if let Some((_, _, line)) = &desk {
            overview.body_with(line)
        } else {
            overview.body()
        };
        // The change block leads the turn, its marker directly after the
        // envelope line, so no fleet text can stand in its place.
        let body = match told.as_ref().and_then(crate::pulse::Sighting::block) {
            Some(block) => format!("{block}\n\n{body}"),
            None => body,
        };
        let key = left_overview::mint(overview);
        // A pulse turn never waits for a busy composer: a refusal comes back
        // at once, the claim is restored and the next cycle reads the fleet
        // again, so a body never lands after the change it names is gone.
        let defer: &[(&'static str, &str)] = if told.is_some() {
            &[("AE_SEND_DEFER_SEC", "0")]
        } else {
            &[]
        };
        let delivery = self.deliver_with(
            on.agent,
            &body,
            (
                crate::watchdog::SWEEP_NUDGE_ACTION,
                "fleet overview changed",
            ),
            (None, Some(&key)),
            Some(on.slot),
            defer,
        );
        if let Some((previous, claim, _)) = desk {
            self.settle_desk(&previous, &claim, &delivery, err)?;
        }
        if let Some(pulse) = &told {
            self.settle_pulse(pulse, &delivery, err)?;
        }
        let staged = |line: &str| line == crate::send::STAGED_MARKER;
        if delivery.stdout.lines().any(staged) {
            self.tell_left_overview(on, &key, err)?;
        }
        self.record_overview(on, state, overview, paste_spent(&delivery), err)
    }

    /// Whether an overview turn that carries no desk claim may still paste:
    /// the spacing stamps its observation read are still the stored ones. A
    /// desk tick claimed or an overview delivered since then, by any writer,
    /// holds it under the same shared spacing; a claimed desk line proves the
    /// same under the checkpoint lock instead.
    pub(super) fn spacing_unmoved(
        &self,
        on: &Acting<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let seen = crate::watchdog_state::Stamps {
            overview_last: on
                .overview
                .and_then(|overview| overview.checkpoint.last_delivered_at),
            desk_last: on
                .seen
                .sweep
                .as_ref()
                .and_then(|sweep| sweep.persisted_desk_tick)
                .map(epoch_second),
        };
        if crate::watchdog_state::stamps(self.meta_dir) == seen {
            return Ok(true);
        }
        writeln!(
            err,
            "ae: watchdog: overview for {} held — a delivery landed since this cycle's observation",
            on.agent
        )?;
        Ok(false)
    }

    /// Store the booked desk-stale claim before the submit. It claims
    /// nothing and is [`DeskClaim::Skipped`] when the seat's incarnation is
    /// unproven (the send refuses before running anything), when the desk
    /// record changed or grew young since the observation, or when the
    /// checkpoint cannot be written: an overview due beside it still goes. It
    /// is [`DeskClaim::Held`] when the stored claim or the latest overview
    /// delivery moved since the observation read them, compared under the
    /// checkpoint lock: that delivery's spacing holds the whole turn.
    pub(super) fn claim_desk(
        &self,
        booking: crate::desktick::Booking,
        slot: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<DeskClaim> {
        if tracked::expected_members(slot, self.launch_row(slot)).is_err() {
            return Ok(DeskClaim::Skipped);
        }
        let now = Timestamp::now().epoch();
        let desk = crate::deskstore::read(self.meta_dir).ok().flatten();
        if !booking.stale.desk_unchanged(desk.as_ref(), now) {
            writeln!(
                err,
                "ae: watchdog: desk record changed since this cycle's reading — no desk-stale line"
            )?;
            return Ok(DeskClaim::Skipped);
        }
        let claim = booking.stale.claim(now);
        match crate::watchdog_state::claim_desk_tick(
            self.meta_dir,
            &booking.prior,
            booking.overview_last,
            &claim,
        ) {
            Ok(true) => Ok(DeskClaim::Claimed(booking.prior, claim, booking.line)),
            Ok(false) => {
                writeln!(
                    err,
                    "ae: watchdog: a tick or overview landed since this cycle's reading — turn held"
                )?;
                Ok(DeskClaim::Held)
            }
            Err(why) => {
                writeln!(
                    err,
                    "ae: watchdog: desk-stale claim failed — no desk-stale line: {why}"
                )?;
                Ok(DeskClaim::Skipped)
            }
        }
    }

    /// Store the pulse read now as told before the submit, over exactly the
    /// set and the overview delivery stamp the observation read. It claims
    /// nothing and is [`PulseClaim::Unproven`] when the seat's incarnation is
    /// unproven: the send then refuses before running anything. Any other
    /// claim that cannot be stored is [`PulseClaim::Held`]: the turn waits for
    /// a later cycle, so a pulse is never pasted without its claim.
    pub(super) fn claim_pulse(
        &self,
        pulse: crate::pulse::Sighting,
        overview: &super::OverviewReading,
        slot: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<PulseClaim> {
        if tracked::expected_members(slot, self.launch_row(slot)).is_err() {
            return Ok(PulseClaim::Unproven);
        }
        match crate::watchdog_state::claim_pulse(
            self.meta_dir,
            pulse.told.as_ref(),
            overview.checkpoint.last_delivered_at,
            &pulse.claim(),
        ) {
            Ok(true) => Ok(PulseClaim::Claimed(pulse)),
            Ok(false) => {
                writeln!(
                    err,
                    "ae: watchdog: a pulse or overview landed since this cycle's reading — turn held"
                )?;
                Ok(PulseClaim::Held)
            }
            Err(why) => {
                writeln!(
                    err,
                    "ae: watchdog: change-pulse claim failed — turn held: {why}"
                )?;
                Ok(PulseClaim::Held)
            }
        }
    }

    /// Fold the send helper's answer into the pulse claim: only a proven
    /// pre-paste refusal puts the set told before back, and only over this
    /// claim itself. Any other outcome keeps it: a turn that may have landed
    /// is never told twice.
    pub(super) fn settle_pulse(
        &self,
        pulse: &crate::pulse::Sighting,
        delivery: &transport::Delivery,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if crate::desktick::settle(delivery.code, &delivery.stdout) == crate::desktick::Settle::Keep
        {
            return Ok(());
        }
        match crate::watchdog_state::restore_pulse(
            self.meta_dir,
            &pulse.claim(),
            pulse.told.as_ref(),
        ) {
            Ok(true) => Ok(()),
            Ok(false) => Ok(writeln!(
                err,
                "ae: watchdog: change pulse refused; a newer claim stays"
            )?),
            Err(why) => Ok(writeln!(
                err,
                "ae: watchdog: change pulse refused but its claim stayed: {why}"
            )?),
        }
    }

    /// Put a desk claim back whose turn a held pulse stopped before any send.
    pub(super) fn unclaim_desk(
        &self,
        previous: &crate::watchdog_state::DeskTick,
        claim: &crate::watchdog_state::DeskTick,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        match crate::watchdog_state::restore_desk_tick(self.meta_dir, claim, previous) {
            Ok(true) => Ok(()),
            Ok(false) => Ok(writeln!(
                err,
                "ae: watchdog: desk-stale claim kept; a newer claim stays"
            )?),
            Err(why) => Ok(writeln!(
                err,
                "ae: watchdog: desk-stale claim could not be put back: {why}"
            )?),
        }
    }

    /// Fold the send helper's answer into the stored claim: only a proven
    /// pre-paste refusal puts `previous` back, and only over `claim` itself.
    pub(super) fn settle_desk(
        &self,
        previous: &crate::watchdog_state::DeskTick,
        claim: &crate::watchdog_state::DeskTick,
        delivery: &transport::Delivery,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if crate::desktick::settle(delivery.code, &delivery.stdout) == crate::desktick::Settle::Keep
        {
            return Ok(());
        }
        match crate::watchdog_state::restore_desk_tick(self.meta_dir, claim, previous) {
            Ok(true) => Ok(()),
            Ok(false) => Ok(writeln!(
                err,
                "ae: watchdog: desk-stale tick refused; a newer claim stays"
            )?),
            Err(why) => Ok(writeln!(
                err,
                "ae: watchdog: desk-stale tick refused but its claim stayed: {why}"
            )?),
        }
    }

    /// Spend this overview hash once per paste, including held drafts.
    pub(super) fn record_overview(
        &self,
        on: &Acting<'_>,
        state: &mut PaneState,
        overview: &super::OverviewReading,
        spent: bool,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        // This is intentionally AFTER the checked delivery. A deferred submit
        // cannot be acknowledged by a `done` event that preceded the paste,
        // and the minimum spacing begins when the paste actually landed.
        let settled_epoch = Timestamp::now().epoch();
        let settled_now = system_time_from_epoch(settled_epoch).unwrap_or(UNIX_EPOCH);
        let booked = record_sweep(&mut state.sweep, spent, settled_now, &self.knobs.sweep);
        if spent {
            let outstanding_since = state
                .sweep
                .outstanding_since
                .map_or_else(|| epoch_second(settled_now), epoch_second);
            if let Err(why) = crate::watchdog_state::record_overview_delivery(
                self.meta_dir,
                &overview.hash,
                outstanding_since,
                settled_epoch,
                state.sweep.wake == crate::watchdog::SweepWake::EarlyReply,
            ) {
                writeln!(
                    err,
                    "ae: watchdog: pasted fleet overview but could not persist its hash: {why}"
                )?;
            }
        }
        for effect in sweep_effects(booked) {
            self.apply(&effect, on, state, err)?;
        }
        Ok(())
    }

    /// THE ONE PLACE THIS DAEMON EXECUTES ANYTHING, and the reason both nudges
    /// route through it rather than each spawning for itself: a second delivery
    /// site is a second thing to audit, and a unit guard in this file holds the
    /// count at one.
    /// The orchestrator seat's charter turn ([`super::charter`]) spawns
    /// nothing: it types in process as ae's own leg, admitted against the
    /// launch it claimed, because its receipt decides that claim.
    ///
    /// `seat` is the slot the delivery was decided for: the helper then proves
    /// the incarnation this cycle's snapshot read there (#218 2c), and a row
    /// that snapshot could not prove is refused here, before anything runs.
    /// `None` is a leg that binds its own incarnation (the brief retry) or
    /// types nothing (the auto reseat trigger).
    pub(super) fn deliver(
        &self,
        agent: &str,
        text: &str,
        action: &str,
        summary: &str,
        reference: Option<&str>,
        seat: Option<&str>,
    ) -> transport::Delivery {
        self.deliver_keyed(agent, text, (action, summary), (reference, None), seat)
    }

    /// [`Self::deliver`] of a turn that may carry the fleet overview a key
    /// names ([`left_overview::mint`]).
    pub(super) fn deliver_keyed(
        &self,
        agent: &str,
        text: &str,
        (action, summary): (&str, &str),
        (reference, overview): (Option<&str>, Option<&str>),
        seat: Option<&str>,
    ) -> transport::Delivery {
        self.deliver_with(
            agent,
            text,
            (action, summary),
            (reference, overview),
            seat,
            &[],
        )
    }

    /// [`Self::deliver_keyed`] with `extra` environment for the send helper:
    /// the quiet wake passes a zero defer budget, so a pane that turned busy
    /// after its capture refuses at once rather than holding the cycle.
    pub(super) fn deliver_with(
        &self,
        agent: &str,
        text: &str,
        action_summary: (&str, &str),
        keys: (Option<&str>, Option<&str>),
        seat: Option<&str>,
        extra: &[(&'static str, &str)],
    ) -> transport::Delivery {
        self.deliver_observed(agent, text, action_summary, keys, seat, extra)
            .0
    }

    // Only the probe needs the immediate loss of proof alongside the
    // raw child status. A refusal before spawn is always safe to retry.
    fn deliver_observed(
        &self,
        agent: &str,
        text: &str,
        (action, summary): (&str, &str),
        (reference, overview): (Option<&str>, Option<&str>),
        seat: Option<&str>,
        extra: &[(&'static str, &str)],
    ) -> (transport::Delivery, bool) {
        let mut vars = vec![
            ("AE_SENDER_OVERRIDE", ACTOR),
            ("_AE_EVENT_ACTION", action),
            ("_AE_EVENT_SUMMARY", summary),
        ];
        vars.extend(reference.map(|value| ("_AE_EVENT_REF", value)));
        vars.extend(overview.map(|key| ("_AE_EVENT_OVERVIEW", key)));
        vars.extend(extra.iter().copied());
        let stamp = crate::store::binding::outgoing();
        vars.push((crate::store::binding::MEMBER, stamp.as_str()));
        if let Some(slot) = seat {
            match tracked::expected_members(slot, self.launch_row(slot)) {
                Ok(members) => vars.extend(members),
                Err(why) => {
                    if crate::watchdog::retryable_target(action) {
                        // No launch proof, so the helper never ran.
                        // The caller owns the retry budget and its final row.
                        return (
                            transport::Delivery {
                                code: Some(1),
                                stdout: format!("{}\n", crate::send::RETRYABLE_MARKER),
                            },
                            false,
                        );
                    }
                    let seat = (agent, slot);
                    let mut err = std::io::stderr();
                    let _ =
                        tracked::refuse_unproven_seat(self.meta_dir, ACTOR, seat, why, &mut err);
                    return (
                        transport::Delivery {
                            code: Some(1),
                            stdout: String::new(),
                        },
                        false,
                    );
                }
            }
        }
        // The helper is a child in this pane. The daemon owns the lock
        // until the child returns, even if the helper predates the lock.
        let Ok(_delivery) = self.hold_delivery(agent) else {
            return (
                transport::Delivery {
                    code: Some(1),
                    stdout: format!("{}\n", crate::send::RETRYABLE_MARKER),
                },
                false,
            );
        };
        if let Err(why) = crate::store::binding::check() {
            let _ = writeln!(
                std::io::stderr(),
                "ae: watchdog: {action} for {agent} refused before input because {why}, so nothing was typed"
            );
            return (
                transport::Delivery {
                    code: Some(1),
                    stdout: format!("{}\n", crate::send::RETRYABLE_MARKER),
                },
                false,
            );
        }
        let result = transport::deliver(self.helper.path(), agent, text, false, &vars);
        let proof = crate::store::binding::check();
        if let Err(why) = &proof {
            let outcome = delivery_evidence(&result);
            let _ = writeln!(
                std::io::stderr(),
                "ae: watchdog: {action} for {agent}: {outcome}, but the watchdog could not verify the original session immediately afterward ({why})"
            );
        }
        (result, proof.is_err())
    }

    /// Also used by the notices and updates that type in the daemon itself.
    pub(super) fn hold_delivery(&self, agent: &str) -> Result<Option<std::fs::File>, ()> {
        crate::watchdog_lifecycle::hold_delivery(self.meta_dir, self.session, agent)
    }

    /// The launch row this cycle's snapshot read for `slot`: what the send
    /// helper is asked to prove before anything runs.
    pub(super) fn launch_row(&self, slot: &str) -> tracked::LaunchRow<'_> {
        super::launch_row(&self.launch_ids, slot)
    }

    /// The auto reseat step: journal each hold and overdue failure the pure
    /// core decides, then hand its ONE due seat to the trigger through the one
    /// exec site.
    pub(super) fn auto_reseat(
        &self,
        named: &mut Vec<(String, Timestamp, crate::autoreseat::HoldReason)>,
        seats: (&[AutoSeat], &[(String, crate::autoreseat::leg::HomeRead)]),
        events: &[Event],
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let context = (self.session, self.meta_agent, self.lead_pair);
        for act in auto_acts_with(&self.auto, seats, events, context, now, named) {
            let AutoAct::Trigger { agent } = &act else {
                self.auto_record(&act, now, err)?;
                continue;
            };
            let attempt = crate::autoreseat::ATTEMPT_ACTION;
            let delivery = self.deliver(agent, AUTO_PLACEHOLDER, attempt, "", None, None);
            if delivery.code != Some(0) {
                writeln!(
                    err,
                    "ae: watchdog: auto reseat of {agent} not started this cycle"
                )?;
            }
        }
        Ok(())
    }

    /// Journal one hold, overdue failure, headroom opening, re-arm or give-up
    /// under the seat's lock, and only while the journal as it reads NOW still
    /// owes it: a trigger may have opened an attempt, or the leg ended one,
    /// since this cycle's read.
    #[allow(
        clippy::too_many_lines,
        reason = "one ordered writer per act, each re-reading the journal under the lock"
    )]
    pub(super) fn auto_record(
        &self,
        act: &AutoAct,
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        use crate::autoreseat::Trigger;
        let (slot, agent) = match act {
            AutoAct::Held { slot, agent, .. }
            | AutoAct::Overdue { slot, agent, .. }
            | AutoAct::Open { slot, agent, .. }
            | AutoAct::Rearm { slot, agent, .. }
            | AutoAct::GaveUp { slot, agent, .. }
            | AutoAct::OpenReturn { slot, agent, .. }
            | AutoAct::Flapped { slot, agent, .. }
            | AutoAct::Stays { slot, agent, .. }
            | AutoAct::Unmapped { slot, agent, .. } => (slot, agent),
            AutoAct::Trigger { .. } => return Ok(()),
        };
        let lock = crate::autoreseat::lock_path(self.meta_dir, slot);
        let Ok(_held) = store::binding::watch_lock(&lock, std::time::Duration::ZERO) else {
            return Ok(());
        };
        let events = read_events(self.meta_dir);
        let journal = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        };
        let headroom = crate::autoreseat::headroom_episode(&events, self.session, slot, agent);
        match act {
            AutoAct::Open { cause, .. } => {
                if headroom.is_none() {
                    journal.record(crate::autoreseat::HEADROOM_ACTION, agent, cause, err)?;
                }
                return Ok(());
            }
            AutoAct::Rearm { key, summary, .. } => {
                if headroom.is_some_and(|open| open.key == *key && open.open.is_none()) {
                    let action = crate::autoreseat::REARMED_ACTION;
                    journal.record_referring(action, agent, &key.to_string(), summary, err)?;
                }
                return Ok(());
            }
            AutoAct::OpenReturn { cause, .. } => {
                let back = crate::autoreseat::return_episode(&events, self.session, slot, agent);
                let chain = crate::autoreseat::chain(&events, self.session, slot, agent);
                if back.is_none() && chain.is_some() {
                    journal.record(crate::autoreseat::RETURN_ACTION, agent, cause, err)?;
                }
                return Ok(());
            }
            AutoAct::Flapped { key, origin, .. } => {
                let said = crate::autoreseat::flapped_summary(self.session, agent, origin);
                let reference = key.to_string();
                let held = events.iter().any(|event| {
                    event.action == crate::autoreseat::HELD_ACTION
                        && event.actor == crate::watchdog::WATCHDOG_ACTOR
                        && event.reference.as_deref() == Some(reference.as_str())
                        && event.summary.as_deref() == Some(said.as_str())
                        && crate::watchdog::event_is_addressed_to(event, self.session, slot, agent)
                });
                if !held {
                    let action = crate::autoreseat::HELD_ACTION;
                    journal.record_referring(action, agent, &reference, &said, err)?;
                    crate::autoreseat::leg::tell_held(
                        self.meta_dir,
                        (self.session, slot, agent),
                        *key,
                        Timestamp::from_epoch(now),
                        &said,
                    );
                }
                return Ok(());
            }
            AutoAct::GaveUp { key, .. } => {
                let said = crate::autoreseat::GAVE_UP_SUMMARY;
                let found = crate::autoreseat::episode(&events, self.session, slot, agent)
                    .filter(|open| open.key == *key)
                    .or_else(|| {
                        crate::autoreseat::return_episode(&events, self.session, slot, agent)
                    });
                if found.is_some_and(|open| {
                    open.key == *key && open.gave_up() && !open.holds_with(said)
                }) {
                    let action = crate::autoreseat::HELD_ACTION;
                    journal.record_referring(action, agent, &key.to_string(), said, err)?;
                    crate::autoreseat::leg::tell_gave_up(
                        self.meta_dir,
                        (self.session, slot, agent),
                        *key,
                        Timestamp::from_epoch(now),
                    );
                }
                return Ok(());
            }
            AutoAct::Unmapped { key, profile, .. } => {
                let summary = crate::autoreseat::leg::ineligible_record(
                    crate::autoreseat::Ineligible::Unmapped,
                );
                let found = crate::autoreseat::episode(&events, self.session, slot, agent);
                if crate::autoreseat::owed(found.as_ref(), *key, false, now)
                    && !found.as_ref().is_some_and(|open| open.holds_with(&summary))
                {
                    journal.record_referring(
                        crate::autoreseat::HELD_ACTION,
                        agent,
                        &key.to_string(),
                        &summary,
                        err,
                    )?;
                    crate::autoreseat::leg::tell_unmapped(
                        self.meta_dir,
                        (self.session, slot, agent),
                        profile,
                        *key,
                        Timestamp::from_epoch(now),
                    );
                }
                return Ok(());
            }
            // ORCHESTRATOR MODEL GUARD: the one owner notice of the episode; the
            // journal's own notice is its receipt, so a restart repeats nothing.
            AutoAct::Stays { key, body, .. } => {
                // A standing observed choice keeps its `observed-choice` diagnosis
                // in the journal, once per key, as the leg's own hold would write it.
                if let Some(said) = crate::autoreseat::leg::observed_ending(self.meta_dir, slot) {
                    let reference = key.to_string();
                    let held = events.iter().any(|event| {
                        event.action == crate::autoreseat::HELD_ACTION
                            && event.actor == crate::watchdog::WATCHDOG_ACTOR
                            && event.reference.as_deref() == Some(reference.as_str())
                            && event.summary.as_deref() == Some(said.as_str())
                            && crate::watchdog::event_is_addressed_to(
                                event,
                                self.session,
                                slot,
                                agent,
                            )
                    });
                    if !held {
                        let action = crate::autoreseat::HELD_ACTION;
                        journal.record_referring(action, agent, &reference, &said, err)?;
                    }
                }
                crate::autoreseat::leg::tell_stays(
                    self.meta_dir,
                    (self.session, slot, agent),
                    *key,
                    Timestamp::from_epoch(now),
                    body,
                );
                return Ok(());
            }
            AutoAct::Held { .. } | AutoAct::Overdue { .. } | AutoAct::Trigger { .. } => {}
        }
        let (key, overdue, action, summary, trigger) = match act {
            AutoAct::Held {
                key,
                reason,
                trigger,
                ..
            } => (
                *key,
                false,
                crate::autoreseat::HELD_ACTION,
                reason.record(),
                *trigger,
            ),
            AutoAct::Overdue { key, trigger, .. } => (
                *key,
                true,
                crate::autoreseat::FAILED_ACTION,
                crate::autoreseat::CauseClass::Other.lead(OVERDUE_SUMMARY),
                *trigger,
            ),
            _ => return Ok(()),
        };
        let found = match trigger {
            Trigger::Limit => crate::autoreseat::episode(&events, self.session, slot, agent),
            Trigger::Headroom => headroom,
            Trigger::Return => {
                crate::autoreseat::return_episode(&events, self.session, slot, agent)
            }
        };
        let cause = found
            .as_ref()
            .map(|open| open.cause().to_owned())
            .unwrap_or_default();
        let summary = crate::autoreseat::leg::tagged(&summary, &cause);
        let said = trigger != Trigger::Limit
            && !overdue
            && found.as_ref().is_some_and(|open| open.holds_with(&summary));
        if !said && crate::autoreseat::owed(found.as_ref(), key, overdue, now) {
            journal.record_referring(action, agent, &key.to_string(), &summary, err)?;
        }
        Ok(())
    }

    /// Journal the note an unusable `auto_reseat_at`, `auto_reseat_lead_at` or
    /// `auto_reseat_lead_floor` left, target-less, once per daemon start and
    /// note: the operator sees the threshold ae fell back to, or the floor that
    /// holds every lead seat, without a move having to say it.
    pub(super) fn auto_note(
        &self,
        noted: &mut Vec<String>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let journal = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        };
        for note in [
            &self.auto.headroom_note,
            &self.auto.lead.note,
            &self.auto.floor_note,
            &self.auto.orchestrator.note,
        ]
        .into_iter()
        .flatten()
        {
            if noted.contains(note) {
                continue;
            }
            noted.push(note.clone());
            journal.record(crate::autoreseat::NOTICE_ACTION, "", note, err)?;
        }
        Ok(())
    }

    /// Name an unusable `auto_trust` value once per daemon start: it answers
    /// nothing, exactly like `off`.
    pub(super) fn trust_note(
        &self,
        noted: &mut Vec<String>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let crate::config::AutoTrust::Unusable(note) = &self.auto_trust else {
            return Ok(());
        };
        if noted.contains(note) {
            return Ok(());
        }
        noted.push(note.clone());
        writeln!(err, "ae: watchdog: auto_trust {note}; it answers nothing")?;
        Ok(())
    }

    /// Whether this cycle's prompt is a trust block that is this seat's to
    /// answer — asked only with `auto_trust` on and a measured block drawn.
    pub(super) fn trust_due(
        &self,
        seen: &Observation,
        (slot, pane): (&str, &str),
        tool: Option<&str>,
        input: Option<i64>,
    ) -> Option<crate::autotrust::Due> {
        let prompt = seen
            .human_prompt
            .as_ref()
            .filter(|_| self.auto_trust.answers())?;
        let seat = self.trust_seat(slot, pane, tool?);
        if prompt.dismiss {
            return Some(crate::autotrust::dismiss_due(&seat, input));
        }
        Some(crate::autotrust::due(&seat, prompt.trust.as_ref()?))
    }

    pub(super) fn trust_seat<'s>(
        &'s self,
        slot: &'s str,
        pane: &'s str,
        tool: &'s str,
    ) -> crate::autotrust::Seat<'s> {
        crate::autotrust::Seat {
            dir: self.meta_dir,
            server: self.server,
            session: self.session,
            slot,
            pane,
            tool,
        }
    }

    /// Answer the trust block on `on`'s pane; an answer that does not land
    /// names the prompt exactly as today when it is still to be named.
    fn answer_trust(
        &self,
        name: bool,
        on: &Acting<'_>,
        state: &mut PaneState,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let tool = self.agent_bin(on.slot).unwrap_or_default();
        let seat = self.trust_seat(on.slot, on.pane, &tool);
        // A panel is named at the bound already (`name` is false): the clear
        // that follows a landed Escape is 5c's, so the streak is left to it.
        let (ask, word) = if on.seen.human_prompt.as_ref().is_some_and(|it| it.dismiss) {
            let input = state
                .client_activity
                .and_then(|(_, at)| i64::try_from(at).ok());
            (crate::deliver::Ask::Panel(input), "auto-dismiss")
        } else {
            (crate::deliver::Ask::Trust, "auto-trust")
        };
        let answer = self
            .hold_delivery(on.agent)
            .map(|_held| crate::deliver::answer_trust(&seat, ask, err));
        let declined = match answer {
            Ok(crate::deliver::TrustAnswer::Trusted(summary)) => {
                self.notify(on.agent, &format!("{word}: {summary}"));
                // Never named, so nothing is to clear: a modal still drawn is
                // counted again and, its start now spent, named at the bound.
                if name {
                    state.human_prompt_streak = 0;
                }
                return Ok(());
            }
            Ok(crate::deliver::TrustAnswer::Declined(why)) if name => {
                writeln!(
                    err,
                    "ae: watchdog: {}: auto_trust did not answer the trust prompt: {why}",
                    on.agent
                )?;
                Some(why)
            }
            _ => None,
        };
        if let Some(prompt) = on.seen.human_prompt.as_ref().filter(|_| name) {
            let effects = match &declined {
                Some(why) if !prompt.dismiss => super::accounting::naming_declined(prompt, why),
                _ => naming(prompt),
            };
            for effect in effects {
                self.apply(&effect, on, state, err)?;
            }
        }
        Ok(())
    }

    /// The seat at `slot`'s own binding reset, from the held quota
    /// observation; `None` when no roster row or reading names one.
    pub(super) fn own_reset(
        &self,
        quota: &QuotaCarry,
        slot: &str,
        pin: Option<&str>,
        now: i64,
    ) -> Option<crate::autoreseat::LimitReset> {
        let entry = self.roster.iter().find(|entry| entry.slot == slot)?;
        crate::autoreseat::leg::own_reset(quota.last_observation.as_ref(), entry, pin, now)
    }

    /// The return the seat at `slot` may make this cycle, from the held quota
    /// observation: none while auto reseat is off or the seat is latched.
    pub(super) fn home(
        &self,
        events: &[Event],
        slot: &str,
        quota: &QuotaCarry,
        unlatched: bool,
        now: i64,
    ) -> Option<crate::autoreseat::leg::HomeRead> {
        if !self.auto.switch.explicitly_enabled() || !unlatched {
            return None;
        }
        let row = self.roster.iter().find(|entry| entry.slot == slot)?;
        let latched =
            crate::autoreseat::latched_identities(&self.roster, events, self.session, slot);
        let read = (quota.last_observation.as_ref(), latched.as_slice());
        let auto = self.auto.policy_view(self.lead_pair, self.meta_agent, slot);
        crate::autoreseat::leg::home(self.meta_dir, events, (self.session, row), &auto, read, now)
    }

    /// The seat at `slot`'s own account against the headroom threshold, from
    /// the held quota observation; unread whenever headroom may not act.
    pub(super) fn own_room(
        &self,
        quota: &QuotaCarry,
        slot: &str,
        pin: Option<&str>,
        now: i64,
    ) -> crate::autoreseat::Room {
        let observed = quota.last_observation.as_ref();
        let on = self.auto.switch.explicitly_enabled();
        let auto = self.auto.policy_view(self.lead_pair, self.meta_agent, slot);
        match (on, self.roster.iter().find(|entry| entry.slot == slot)) {
            (true, Some(entry)) => match auto.headroom_at {
                Some(at) => crate::autoreseat::leg::own_room(observed, entry, pin, at, now),
                None => crate::autoreseat::leg::own_relief(observed, entry, pin, now),
            },
            _ => crate::autoreseat::Room::Unread,
        }
    }

    /// One brief-retry pass: set aside what is permanently damaged, then spend
    /// this cycle's ONE delivery attempt on the next record in the rotation.
    ///
    /// Records are found by NAMING each roster slot's own path — never by
    /// listing the directory — so a legacy `undelivered.*.txt`, which carries
    /// no record, stays inert forever, and a file planted at any other name is
    /// never read.
    ///
    /// Damage classification is deliberately OUTSIDE the one-per-cycle budget.
    /// A single unreadable record that happens to be the oldest would otherwise
    /// eat the cycle's only attempt every cycle and starve every deliverable
    /// brief behind it for the whole half hour.
    ///
    /// THE ROTATION, and why oldest-first alone is not enough. Oldest-created
    /// goes first, because the brief that has waited longest should. But the
    /// leg answers `Skip` for a seat that is not ready, and a Skip mutates
    /// NOTHING — no attempt, no mark, no timestamp — so a stuck oldest record
    /// would be recomputed and re-picked every cycle, and every newer
    /// deliverable brief behind it would wait out the whole 30-minute bound.
    /// One stuck seat in a batch spawn is enough to do it. So `cursor` holds
    /// the SLOT tried last and the scan starts after it, wrapping: still one
    /// delivery per cycle, and every record gets its turn within roster-size
    /// cycles. The slot rather than an index, because the roster grows and
    /// shrinks between cycles; a slot that is gone starts the scan at the
    /// front.
    pub(super) fn retry_briefs(
        &self,
        cursor: &mut Option<String>,
        verdicts: &[(String, SeatVerdict)],
        events: &[Event],
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let mut ready: Vec<(i64, String, String)> = Vec::new();
        let record = crate::meta::read_bytes(self.meta_dir).ok();
        for entry in &self.roster {
            if entry.profile.as_deref().is_some_and(|p| p.contains(':'))
                && record
                    .as_deref()
                    .is_none_or(|bytes| crate::meta::composed_held(bytes, &entry.slot))
            {
                continue;
            }
            let Some(reading) = crate::brief_retry::read(self.meta_dir, &entry.slot) else {
                continue;
            };
            // CHANNEL TWO of two. A human-only latch forbids even starting
            // the delivery helper. Expiry spends no delivery or cursor turn.
            if slot_latched(verdicts, &entry.slot) {
                if let Ok(record) = reading {
                    crate::brief_retry::expire_latched(
                        self.meta_dir,
                        self.session,
                        &entry.name,
                        &record,
                        Timestamp::from_epoch(now),
                        err,
                    )?;
                }
                continue;
            }
            match reading {
                // A held seat keeps its brief and takes no turn of the rotation.
                Ok(_) if self.helper.holds_work(&entry.slot) => {}
                Ok(record) => ready.push((record.created, entry.slot.clone(), entry.name.clone())),
                Err(damaged) => {
                    self.set_damaged_aside(&entry.name, &entry.slot, damaged, events, now, err)?;
                }
            }
        }
        // The slot breaks a tie, so the order is TOTAL: two records written in
        // the same second must not swap places between cycles, or the rotation
        // could step over one of them forever.
        ready.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        if ready.is_empty() {
            return Ok(());
        }
        let after = cursor
            .as_deref()
            .and_then(|slot| ready.iter().position(|(_, at, _)| at == slot))
            .map_or(0, |at| at + 1);
        let (_, slot, name) = &ready[after % ready.len()];
        *cursor = Some(slot.clone());
        // The argv carries nothing that reaches the pane: the helper reads the
        // text AND the actor from the record. It is here only because the
        // helper's own grammar needs a message word.
        let delivery = self.deliver(
            name,
            RETRY_PLACEHOLDER,
            crate::brief_retry::RETRY_ACTION,
            "",
            None,
            None,
        );
        if delivery.code != Some(0) {
            // Every outcome the helper acts on, it has already recorded and
            // said out loud. A non-zero exit is the ordinary skip.
            writeln!(
                err,
                "ae: watchdog: brief retry for {name} did not deliver this cycle"
            )?;
        }
        Ok(())
    }

    /// The session-notice step: trigger the leg for every live, unlatched seat
    /// the fold finds a notice due for. The leg folds again under the target
    /// lock and journals every outcome, so a skip costs nothing here.
    pub(super) fn tell_seats(
        &self,
        verdicts: &[(String, SeatVerdict)],
        events: &[Event],
        now: i64,
    ) {
        let bytes = crate::meta::read_bytes(self.meta_dir).unwrap_or_default();
        let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
        let interval = self.knobs.interval_secs;
        let bound = i64::try_from(interval).map_or(i64::MAX, |secs| secs.saturating_mul(2));
        for entry in &self.roster {
            let live = verdicts.iter().any(|(slot, seat)| {
                *slot == entry.slot && !matches!(seat.verdict, Verdict::Dead | Verdict::HumanPrompt)
            }) && !self.helper.asks(&entry.slot);
            let seat = crate::session_notice::Seat::read(&meta, &bytes, &entry.slot, self.session);
            let dir = Some(self.meta_dir);
            if live && crate::session_notice::due_in(dir, events, &seat, now, bound).is_some() {
                let action = crate::session_notice::TRIGGER_ACTION;
                let interval = interval.to_string();
                let seat = Some(entry.slot.as_str());
                let _ = self.deliver(&entry.name, action, action, &interval, None, seat);
            }
        }
    }

    /// Move a record ae will never read aside, once, and say so in the ledger.
    ///
    /// Only PERMANENT damage is destroyed. A read that merely failed may be a
    /// passing `EMFILE`, and the next cycle may read it perfectly well, so it
    /// is left exactly where it is until its own mtime proves it was never
    /// going to be read.
    ///
    /// THE ORDER IS THE PROOF: the give-up is durable BEFORE the rename. A
    /// daemon killed between the two leaves the record in place WITH its
    /// event — the next cycle's dedupe finds the ref, skips the append and
    /// only renames, so nothing is silent and nothing is repeated. A failed
    /// append likewise leaves the record where it is, said on stderr, for the
    /// next cycle to retry.
    fn set_damaged_aside(
        &self,
        name: &str,
        slot: &str,
        damaged: crate::brief_retry::Damaged,
        events: &[Event],
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if !crate::brief_retry::should_destroy(&damaged, now) {
            writeln!(
                err,
                "ae: watchdog: {name}'s brief record could not be read ({}) — left alone, it may read next cycle",
                damaged.kind
            )?;
            return Ok(());
        }
        // THE DESTINATION IS STABLE: the record's own mtime dates the fallback
        // name, so the ref the event carries names a destination every later
        // cycle recomputes exactly — the dedupe below cannot drift into a
        // second event. No usable stamp fails closed to plain-only.
        let destination =
            match crate::brief_retry::destination(self.meta_dir, slot, damaged.modified) {
                Ok(destination) => destination,
                // Never a loop: it says so once per cycle and changes nothing.
                Err(why) => {
                    writeln!(err, "ae: watchdog: {why}")?;
                    return Ok(());
                }
            };
        let destination_ref = destination.display().to_string();
        if !announced(events, &destination_ref) {
            // THE REF IS THE IDEMPOTENCE KEY: it names the destination, is
            // written uncapped, and the next cycle matches it exactly.
            let appended = Journal {
                meta_dir: self.meta_dir,
                session: self.session,
            }
            .append_referring(
                crate::brief_retry::GAVE_UP_ACTION,
                (name, ""),
                &destination_ref,
                &format!(
                    "brief record damaged ({}) — given up; the record goes to {}; the brief is \
                     preserved at undelivered.{name}.txt",
                    damaged.kind, destination_ref
                ),
            );
            if let Err(why) = appended {
                writeln!(
                    err,
                    "ae: watchdog: brief-gave-up for {name} not recorded: {why} — the record \
                     stays in place",
                )?;
                return Ok(());
            }
        }
        if let Err(why) = crate::store::binding::local(self.meta_dir)
            .map_err(|why| why.to_string())
            .and_then(|(real, _publication)| {
                let name = destination.file_name().ok_or("missing brief destination")?;
                crate::brief_retry::move_aside(&real, slot, &real.join(name))
            })
        {
            writeln!(err, "ae: watchdog: {why}")?;
        }
        Ok(())
    }

    /// Append one watchdog event for `agent`.
    pub(super) fn emit(
        &self,
        action: &str,
        agent: &str,
        summary: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        }
        .record(action, agent, summary, err)
    }

    /// Append one watchdog event for the seat at `slot`, routed by slot and
    /// session: the dead latch's own records, so a display name that another
    /// slot takes over later (a rename) never inherits this seat's death.
    pub(super) fn emit_at(
        &self,
        action: &str,
        seat: (&str, &str),
        summary: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        }
        .record_routed(action, seat, "", summary, err)
    }

    /// Roster agents with no live pane. The carry holds each seat's one
    /// spawner-notice standing (#211), shared with the per-pane step, and the
    /// wake settle that holds the paste.
    pub(super) fn sweep_missing(
        &self,
        live: &[String],
        carry: &mut Carry,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let settling = carry.settle > 0;
        let Carry {
            missing, notices, ..
        } = carry;
        // Read only when a seat is missing, and again after an alert this
        // sweep wrote, so every later fold holds it.
        let mut journal: Option<Vec<Event>> = None;
        let mut session_id: Option<String> = None;
        for entry in &self.roster {
            let reference = entry.reference();
            if live.contains(&reference) {
                if let Some((_, state)) = missing.iter_mut().find(|(key, _)| *key == entry.slot) {
                    state.streak = 0;
                }
                continue;
            }
            // The GLYPH debounce and the ALERT are both keyed by SLOT: the alert
            // routes by slot and session, and only an older keyless alert falls
            // back to the display name.
            let state = entry_mut(missing, &entry.slot);
            state.streak = state.streak.saturating_add(1);
            // One human alert per death episode, whichever leg it showed
            // first, and the journal says whether it was raised: a restart
            // never repeats it, and a closer since then makes a new death.
            let alerted = {
                let events = journal.get_or_insert_with(|| read_events(self.meta_dir));
                let id =
                    session_id.get_or_insert_with(|| crate::meta::session_id_in(self.meta_dir));
                let key = crate::events::SessionKey::new(self.session, id);
                let seat = (entry.slot.as_str(), entry.name.as_str());
                matches!(
                    deadnotice::death_episode(events, key, seat),
                    DeathEpisode::Open(_)
                )
            };
            if !alerted {
                let seat = (reference.as_str(), entry.slot.as_str());
                self.emit_at("alert", seat, deadnotice::MISSING_ALERT, err)?;
                self.notify(&reference, "pane is MISSING");
                journal = None;
            }
            // The spawner's notice is a paste: the wake settle holds it, and
            // the standing keeps it owed for the first free cycle (#238).
            if !settling {
                let events = journal.get_or_insert_with(|| read_events(self.meta_dir));
                self.tell_missing(entry, entry_mut(notices, &entry.slot), events, err)?;
            }
        }
        Ok(())
    }

    /// The transient alert shown beside every watchdog event
    /// (`display-message -d 10000`).
    pub(super) fn notify(&self, agent: &str, text: &str) {
        let Some(session_id) = transport::observe_session_id(self.server, self.session) else {
            return;
        };
        let message = tmux::format_literal(&format!("[ae watchdog] {agent} {text}"));
        if crate::store::binding::check().is_ok() {
            let _ = transport::display_message(self.server, &session_id, &message);
        }
    }
}

/// What the desk-stale claim decided for the turn that would carry it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeskClaim {
    /// Stored: the replaced and new claims, and the line the turn carries.
    Claimed(
        crate::watchdog_state::DeskTick,
        crate::watchdog_state::DeskTick,
        String,
    ),
    /// No desk-stale line, and an overview due beside it still goes.
    Skipped,
    /// A tick or overview landed since the observation: its spacing holds
    /// the overview and the line alike.
    Held,
}

/// What storing a change-pulse claim before a submit came to.
#[derive(Debug)]
pub(super) enum PulseClaim {
    /// Stored: the pulse the turn tells.
    Claimed(crate::pulse::Sighting),
    /// The seat is unproven, so the send refuses before running anything.
    Unproven,
    /// Not stored: the turn waits for a later cycle.
    Held,
}

/// The one `[clients]` label of `tool` the config defines, or `None` when it
/// defines none or several: a block never lands on a guessed scope.
fn sole_client_of(
    cfg: &crate::config::IdentityConfig,
    tool: crate::tool::ToolKind,
) -> Option<String> {
    let mut of_tool = cfg
        .clients
        .iter()
        .filter(|(_, client)| client.tool == tool)
        .map(|(label, _)| label);
    let first = of_tool.next()?;
    of_tool.next().is_none().then(|| first.clone())
}

#[test]
fn the_held_marker_spends_a_turn_even_on_failure() {
    for (marker, spent) in [
        (crate::send::PASTE_HELD_MARKER, true),
        (crate::send::RETRYABLE_MARKER, false),
    ] {
        let sent = transport::Delivery {
            code: Some(1),
            stdout: format!("{marker}\n"),
        };
        assert_eq!(paste_spent(&sent), spent);
    }
}
