//! What stored quota evidence says about one `ae profiles --for` candidate (#257 S3b1).
//!
//! Pure judgment over one [`super::stored`] observation: no vendor is asked, no process starts
//! and nothing is written. A fact counts for a candidate only when it is CORRELATED: the window
//! or account fact belongs to the proven `(tool, source)` the candidate's own command resolves
//! to, and a model-scoped window names the one model word that command states.
//!
//! An unknown fact never withholds, lifts or moves. Only a fresh one withholds. Only complete
//! evidence lifts or moves: every window not proven to bind another model has one newest, fresh,
//! orderable reading, and the scan behind it was whole.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use super::pace::{Pace, PaceTable};
use super::window::{Window, exhausted, superseded, usable, window};
use super::{
    Account, Credits, Derived, Effective, FRESH_SECS, Group, HeldConfig, HistoryCache, Inputs,
    Observation, OptIns, Row, Status, WindowKey,
};
use crate::config::IdentityConfig;
use crate::time::Timestamp;
use crate::tool::ToolKind;

const HOUR: i64 = 3_600;

/// A weekly window is exactly this long; a longer or shorter one parks nothing.
pub(super) const WEEKLY_MINUTES: u32 = 10_080;

/// No new work on a weekly at this judged percentage (2026-11-04).
const PARK: f64 = 95.0;

/// The effort step of a weekly (2026-11-04: the 80% step stays).
const STEP: f64 = 80.0;

/// The step is lifted when every stepping weekly resets within this (2026-10-19).
const NEAR_RESET_SECS: i64 = 12 * HOUR;

/// What is left of a weekly is used up this long before its reset, a judged percentage at most
/// this and at most this far from the reset (2026-10-19, 2026-11-17).
const USE_IT: [(f64, i64); 2] = [(50.0, 36 * HOUR), (70.0, 12 * HOUR)];

pub(super) fn inside_use_it(used: f64, left: i64) -> bool {
    let fits = |(most, within)| used <= most && left <= within;
    USE_IT.into_iter().any(fits)
}

/// The final stretch of a parked weekly that `--burn` may spend (2026-11-07, 2026-11-08).
const BURN_SECS: i64 = 2 * HOUR;

/// Where that stretch ends before the reset (2026-11-07).
const BURN_STOP_SECS: i64 = 15 * 60;

/// At most this many windows on one quota line.
const WINDOWS_MAX: usize = 8;

/// At most this many reasons for missing evidence on one line.
const GAPS_MAX: usize = 3;

/// The standing text on codex credits, in its own sense (2026-11-11).
const CREDIT_RULE: &str = "default credit rule: another scope with window headroom first; \
     codex credits (2026-11-11): complex navigation and gates, about one in three ordinary \
     reviews, chores elsewhere";

/// One proven account: the tool and the canonical source its readings come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccountKey {
    tool: ToolKind,
    source: PathBuf,
}

/// The stored evidence of every candidate, read once.
pub(crate) struct Evidence {
    observation: Observation,
    pace: PaceTable,
    accounts: HashMap<(String, Option<String>), AccountKey>,
}

/// One candidate as the rules read it.
pub(crate) struct Asked<'a> {
    pub(crate) profile: &'a str,
    /// The client of a `profile@client` pair.
    pub(crate) client: Option<&'a str>,
    pub(crate) tool: Option<ToolKind>,
    /// The one model word the command states; a declared one proves no window.
    pub(crate) model: Option<&'a str>,
    /// The caller attests queued useful work (`--burn`).
    pub(crate) burn: bool,
}

/// What quota says about one candidate.
#[derive(Debug, Default)]
pub(crate) struct Advice {
    /// Why quota withholds it.
    pub(crate) against: Vec<String>,
    /// What `--burn` would do, when nothing but the flag is missing here.
    pub(crate) burn: Option<String>,
    /// The lines under an admitted candidate: the readings, then each exception and note.
    pub(crate) lines: Vec<String>,
    /// What proved USE IT.
    pub(crate) use_it: Option<String>,
    /// Least binding headroom for spawn. Only unlimited relief can prove infinity.
    pub(crate) left: Option<f64>,
    /// The weekly rate SPREAD compares, in percent per hour.
    pub(crate) spread: Option<f64>,
    pub(crate) account: Option<AccountKey>,
}

impl Evidence {
    /// Read the stored evidence of `candidates`, each a profile and its pair client.
    pub(crate) fn read<'a>(
        inputs: &Inputs<'_>,
        held: HeldConfig<'_>,
        cfg: &IdentityConfig,
        candidates: impl Iterator<Item = (&'a str, Option<&'a str>)>,
    ) -> Self {
        let opt = OptIns::held(held, inputs.home);
        let mut scopes = super::configured_scopes_with(cfg, inputs.home, &opt);
        let mut accounts = HashMap::new();
        for (profile, client) in candidates {
            let resolved = crate::profile::option_command(cfg, profile, client, inputs.home);
            let Some(command) = resolved else { continue };
            let known = scopes.len();
            let at = super::absorb_resolved(&mut scopes, cfg, inputs.home, &opt, None, &command);
            let account = scopes.get(at).and_then(|scope| {
                Some(AccountKey {
                    tool: scope.tool,
                    source: scope.source_key.clone()?,
                })
            });
            match account {
                Some(account) => {
                    accounts.insert((profile.to_owned(), client.map(str::to_owned)), account);
                }
                // It proved no account, so its own scope would only be one more unknown row.
                None => scopes.truncate(known),
            }
        }
        let legs = super::agy_legs(&scopes);
        let (observation, pace) = super::stored(
            inputs,
            scopes,
            &legs,
            Some(super::unasked()),
            &mut HistoryCache::default(),
            Some(held),
        );
        Self {
            observation,
            pace,
            accounts,
        }
    }

    /// Judge one candidate.
    pub(crate) fn advise(&self, asked: &Asked<'_>, picking: bool) -> Advice {
        let at = (asked.profile.to_owned(), asked.client.map(str::to_owned));
        let Some(account) = self.accounts.get(&at) else {
            return Advice {
                lines: vec![unknown(no_account(asked.tool))],
                ..Advice::default()
            };
        };
        let groups: Vec<&Group> = groups_of(&self.observation.groups, account).collect();
        let case = Case::of(self, account, &groups, asked);
        let mut advice = Advice {
            account: Some(account.clone()),
            ..case.advice()
        };
        if picking {
            case.measure(&mut advice, &groups);
        }
        advice
    }
}

/// The vendor block that stands on a candidate's scope: the reader a spawn asks, whatever the
/// session's quota awareness.
pub(crate) fn vendor_block(
    inputs: &Inputs<'_>,
    cfg: &IdentityConfig,
    profile: &str,
    client: Option<&str>,
) -> Option<String> {
    use crate::vendorblock::{Scope, block};
    let scope = Scope::of_profile(cfg, profile, client)?;
    let record = block(inputs.state_root()?, &scope, inputs.now)?;
    Some(format!(
        "vendor block {} ({} since {}): the human runs {}",
        record.stem(),
        record.kind.word(),
        Timestamp::from_epoch(record.since),
        record.clear_command(),
    ))
}

fn groups_of<'a>(groups: &'a [Group], account: &'a AccountKey) -> impl Iterator<Item = &'a Group> {
    groups.iter().filter(move |group| {
        group.tool == account.tool && group.source.as_deref() == Some(account.source.as_path())
    })
}

/// Why a candidate has no account evidence here.
const fn no_account(tool: Option<ToolKind>) -> &'static str {
    match tool {
        Some(tool) if tool.quota_is_asked() => "ae quota shows it, this command cannot",
        _ => "no stored reading belongs to a proven account of it",
    }
}

fn unknown(why: &str) -> String {
    format!("quota unknown ({why}): usable, no reason to spend faster")
}

/// One row of a window that is not proven to bind another model.
#[derive(Clone, Copy)]
struct Stored<'a> {
    group: &'a Group,
    row: &'a Row,
    /// Proven to bind this candidate.
    here: bool,
}

impl Stored<'_> {
    /// Whether the row still stands at `now`, as [`window`] decides it.
    fn standing(&self, now: i64) -> Status {
        match self.row.status {
            Status::Fresh | Status::Stale => {
                super::freshness(self.row.observed_at, self.row.resets_at, now)
            }
            other => other,
        }
    }

    /// One reading twice, or two that disagree at one instant.
    fn same(&self, other: &Self) -> bool {
        self.row.used_percent == other.row.used_percent && self.row.resets_at == other.row.resets_at
    }
}

/// One proven window, judged under the gated policy.
struct Judged<'a> {
    key: WindowKey,
    row: &'a Row,
    window: Window,
    derived: Derived,
    before_credits: f64,
}

impl Judged<'_> {
    fn weekly(&self) -> bool {
        self.key.minutes == Some(WEEKLY_MINUTES)
    }

    fn fresh(&self) -> bool {
        self.window.status == Status::Fresh
    }

    fn left(&self, now: i64) -> i64 {
        self.window.resets_at.unwrap_or(now).saturating_sub(now)
    }

    /// Whether credits carry it, so it binds no threshold.
    const fn on_credits(&self) -> bool {
        matches!(
            self.derived.effective,
            Effective::Credits { .. } | Effective::Unlimited
        )
    }

    /// `weekly_all 96%`.
    fn named(&self) -> String {
        let judged = percent(self.window.judged);
        format!("{} {judged}", super::bucket_label(self.row))
    }

    /// `weekly_all 96% (7d, fresh 2m, resets in 1d 19h)`.
    fn evidence(&self, now: i64) -> String {
        let length = self.key.minutes.map_or_else(String::new, |minutes| {
            format!("{}, ", super::window_label(minutes))
        });
        format!(
            "{} ({length}{} {}, resets in {})",
            self.named(),
            self.window.status.as_str(),
            span(now.saturating_sub(self.window.observed_at)),
            span(self.left(now)),
        )
    }
}

/// One account fact: its newest claims, which may disagree.
struct Claims<T> {
    at: i64,
    newest: Vec<T>,
}

impl<T: PartialEq> Claims<T> {
    /// The claims of the newest stamp among `claims`.
    fn newest(claims: impl Iterator<Item = (T, Option<i64>)>) -> Option<Self> {
        claims.filter_map(|(claim, at)| Some((claim, at?))).fold(
            None,
            |held: Option<Self>, (claim, at)| match held {
                Some(mut held) if held.at == at => {
                    held.newest.push(claim);
                    Some(held)
                }
                Some(held) if held.at > at => Some(held),
                _ => Some(Self {
                    at,
                    newest: vec![claim],
                }),
            },
        )
    }

    /// The one claim nothing at its own stamp opposes.
    fn uncontested(&self) -> Option<&T> {
        let (first, rest) = self.newest.split_first()?;
        rest.iter().all(|other| other == first).then_some(first)
    }

    fn status(&self, now: i64) -> Status {
        super::freshness(Some(self.at), Some(i64::MAX), now)
    }
}

/// What one credit claim is worth, whatever balance it states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relief {
    None,
    Balance,
    Unlimited,
}

impl Relief {
    fn of(account: &Account) -> Self {
        match account.credits {
            Credits::Unlimited => Self::Unlimited,
            _ if account.credits_usable() => Self::Balance,
            _ => Self::None,
        }
    }
}

/// What the account's newest credit claim proves.
enum Proof<'a> {
    /// No usable claim.
    None,
    /// A usable claim that is not proof, and why.
    Unproven(String),
    /// The read whose claim relieves every window it is not older than.
    Proven(&'a Group),
}

/// The account's own spend control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cap {
    Open,
    /// Proven reached.
    Reached(i64),
    /// Reached when it was last reported, too long ago to apply.
    Stale(i64),
    /// Claimed and denied at one instant, or stamped where no age can be told.
    Unproven,
}

impl Cap {
    fn claims(groups: &[&Group]) -> Option<Claims<bool>> {
        Claims::newest(groups.iter().filter_map(|group| {
            let account = &group.policy.account;
            Some((account.spend_control_reached?, account.spend_observed_at))
        }))
    }

    fn of(groups: &[&Group], now: i64) -> Self {
        let Some(claims) = Self::claims(groups) else {
            return Self::Open;
        };
        match (claims.uncontested(), claims.status(now)) {
            (Some(false), _) => Self::Open,
            (Some(true), Status::Fresh) => Self::Reached(claims.at),
            (Some(true), Status::Stale) => Self::Stale(claims.at),
            _ => Self::Unproven,
        }
    }
}

/// One candidate with the evidence of its account.
struct Case<'a> {
    now: i64,
    burn: bool,
    scope: String,
    pace: &'a PaceTable,
    /// The canonical source the pace table keys by.
    source: &'a std::path::Path,
    /// The newest row of every window not proven to bind another model, one per window.
    shown: Vec<Stored<'a>>,
    judged: Vec<Judged<'a>>,
    cap: Cap,
    credits: Proof<'a>,
    /// Why the evidence is not complete; empty is complete.
    gaps: Vec<String>,
}

impl<'a> Case<'a> {
    fn of(
        evidence: &'a Evidence,
        account: &'a AccountKey,
        groups: &[&'a Group],
        asked: &Asked<'_>,
    ) -> Self {
        let now = evidence.observation.now;
        let summaries = groups_of(&evidence.observation.rendered, account);
        let mut gaps: Vec<String> = Vec::new();
        if !scanned(groups, summaries) {
            gaps.push("incomplete scan".to_owned());
        }
        let cap = Cap::of(groups, now);
        if matches!(cap, Cap::Stale(_) | Cap::Unproven) {
            gaps.push("spend cap unproven".to_owned());
        }
        let stored = stored_rows(groups, account.tool, asked.model);
        let mut windows: BTreeMap<WindowKey, Vec<Stored<'a>>> = BTreeMap::new();
        for held in stored {
            windows
                .entry(WindowKey::of(held.row))
                .or_default()
                .push(held);
        }
        let mut shown = Vec::new();
        for held in windows.values() {
            let newest = newest(held);
            gaps.extend(gap(held, &newest, now));
            shown.extend(newest.into_iter().max_by(|left, right| {
                let used = |held: &Stored<'_>| super::row_percent(held.row).unwrap_or(-1.0);
                used(left).total_cmp(&used(right))
            }));
        }
        let credits = credit_proof(groups, &gaps, now);
        let judged = windows
            .into_values()
            .flatten()
            .filter(|held| held.here)
            .filter_map(|held| judge(held, &credits, now))
            .collect();
        Self {
            now,
            burn: asked.burn,
            scope: groups.first().map_or_else(
                || account.tool.as_str().to_owned(),
                |group| {
                    let home = evidence.observation.home.as_deref();
                    format!(
                        "{} {}",
                        account.tool.as_str(),
                        super::scope_identity(group, home)
                    )
                },
            ),
            pace: &evidence.pace,
            source: &account.source,
            shown,
            judged,
            cap,
            credits,
            gaps,
        }
    }

    /// The readings that stand: per window the newest usable one, a tie keeps every reading.
    /// A newest reading that is not usable is a gap; it takes no older one's proof away.
    fn current(&self) -> Vec<&Judged<'a>> {
        let all = || self.judged.iter().map(|held| (&held.key, &held.window));
        self.judged
            .iter()
            .filter(|held| usable(&held.window) && !superseded(&held.key, &held.window, all()))
            .collect()
    }

    fn complete(&self) -> bool {
        self.gaps.is_empty()
    }

    // A conflicting reading cannot lift a veto at the same second for an actual start.
    fn measure(&self, advice: &mut Advice, groups: &[&Group]) {
        if let Some(cap) = Cap::claims(groups)
            && cap.status(self.now) == Status::Fresh
            && cap.newest.contains(&true)
        {
            advice.against.push("spend cap reached".to_owned());
        }
        let current = self.current();
        let mut known = self.complete() && !current.is_empty();
        let mut left = f64::INFINITY;
        for held in current {
            if !held.fresh() {
                known = false;
                continue;
            }
            if held.window.judged >= 100.0 {
                advice
                    .against
                    .push(format!("exhausted {}", held.evidence(self.now)));
            }
            match held.derived.effective {
                Effective::Unlimited => {}
                Effective::Credits { .. }
                    if held.before_credits >= 100.0
                        || (held.weekly() && held.before_credits >= PARK) =>
                {
                    known = false;
                }
                _ => left = left.min(100.0 - held.before_credits),
            }
        }
        advice.left = known.then_some(left);
    }

    /// Every rule, in its printed order.
    fn advice(&self) -> Advice {
        let current = self.current();
        let weekly: Vec<&Judged<'a>> = current
            .iter()
            .copied()
            .filter(|held| held.weekly())
            .collect();
        let stops = self.stops();
        let stopped = !stops.reasons.is_empty();
        let parking = worst_each(
            weekly
                .iter()
                .copied()
                .filter(|held| held.fresh() && held.window.judged >= PARK),
        );
        let deadline = self.burn_deadline(&parking).filter(|_| !stopped);
        let mut advice = Advice {
            against: stops.reasons,
            lines: self.readings().into_iter().collect(),
            ..Advice::default()
        };
        if self.burn
            && let Some(until) = deadline
        {
            advice.lines.push(format!(
                "exception BURN: {} lifted until {}; queued useful work only; stop on a usage-limit line",
                names(&parking),
                Timestamp::from_epoch(until),
            ));
        } else {
            advice
                .against
                .extend(self.parked(&parking, stops.exhausted));
            advice.burn = deadline.map(|until| {
                format!(
                    "--burn would lift it until {}",
                    Timestamp::from_epoch(until)
                )
            });
        }
        advice.lines.extend(self.stale_notes(&weekly));
        advice.lines.extend(credit_words(&weekly));
        let bound = stopped || !parking.is_empty();
        let paced = self.paced();
        advice
            .lines
            .extend(self.step_words(&weekly, paced && !bound));
        advice.lines.extend(self.forecasts());
        if paced && !bound {
            advice.use_it = self.use_it(&weekly);
        }
        if self.complete() && !bound {
            advice.spread = spread(&weekly, self.now);
        }
        advice.lines.extend(self.missing(&current));
        advice
    }

    /// What ends work on the account now.
    fn stops(&self) -> Stops<'_> {
        let mut reasons = Vec::new();
        if let Cap::Reached(at) = self.cap {
            let age = span(self.now.saturating_sub(at));
            reasons.push(format!("spend cap reached (fresh {age})"));
        }
        let windows: Vec<(WindowKey, Window)> = self
            .judged
            .iter()
            .map(|held| (held.key.clone(), held.window.clone()))
            .collect();
        let exhausted = exhausted(&windows, false)
            .and_then(|full| self.judged.iter().find(|held| held.window == full));
        if let Some(full) = exhausted {
            reasons.push(format!("exhausted {}", full.evidence(self.now)));
        }
        Stops {
            reasons,
            exhausted: exhausted.map(|full| &full.key),
        }
    }

    /// When a burn of every parking window must end, when nothing but the flag is missing.
    fn burn_deadline(&self, parking: &[&Judged<'_>]) -> Option<i64> {
        let in_band = |held: &&Judged<'_>| {
            let left = held.left(self.now);
            left > BURN_STOP_SECS && left <= BURN_SECS
        };
        if !self.complete() || !parking.iter().all(in_band) {
            return None;
        }
        let reset = parking
            .iter()
            .filter_map(|held| held.window.resets_at)
            .min()?;
        Some(reset.saturating_sub(BURN_STOP_SECS))
    }

    /// The parked reasons, and why credits lift none of them.
    fn parked(&self, parking: &[&Judged<'_>], exhausted: Option<&WindowKey>) -> Vec<String> {
        let mut reasons: Vec<String> = parking
            .iter()
            .filter(|held| Some(&held.key) != exhausted)
            .map(|held| format!("parked: {}", held.evidence(self.now)))
            .collect();
        if !parking.is_empty()
            && let Proof::Unproven(why) = &self.credits
        {
            reasons.push(format!("credit relief unproven: {why}"));
        }
        reasons
    }

    fn stale_notes(&self, weekly: &[&Judged<'_>]) -> Vec<String> {
        let mut notes: Vec<String> = worst_each(
            weekly
                .iter()
                .copied()
                .filter(|held| held.window.status == Status::Stale && held.window.judged >= PARK),
        )
        .into_iter()
        .map(|held| {
            format!(
                "stale {} ({} old, resets in {}): unknown, usable; ae quota refreshes it",
                held.named(),
                span(self.now.saturating_sub(held.window.observed_at)),
                span(held.left(self.now)),
            )
        })
        .collect();
        if let Cap::Stale(at) = self.cap {
            notes.push(format!(
                "spend cap seen {} ago, not applied: ae quota refreshes it",
                span(self.now.saturating_sub(at)),
            ));
        }
        notes
    }

    /// The effort step, or that a near reset lifts it.
    fn step_words(&self, weekly: &[&Judged<'_>], liftable: bool) -> Option<String> {
        let stepping = worst_each(weekly.iter().copied().filter(|held| {
            held.fresh() && held.window.judged >= STEP && held.window.judged < PARK
        }));
        let last = stepping.iter().map(|held| held.left(self.now)).max()?;
        let windows = names(&stepping);
        Some(if liftable && last <= NEAR_RESET_SECS {
            format!(
                "exception NEAR RESET: 80% step lifted, {windows}, resets in {}",
                span(last)
            )
        } else {
            format!(
                "80% step: lower effort first ({windows}, resets in {})",
                span(last)
            )
        })
    }

    /// The pace of the row a window is shown by.
    fn pace_of(&self, row: &Row) -> Option<Pace> {
        self.pace
            .verdict_for(self.source, row)
            .map(|verdict| verdict.pace)
    }

    fn forecasts(&self) -> Vec<String> {
        self.shown
            .iter()
            .filter_map(|held| {
                let pace = self.pace_of(held.row)?;
                matches!(
                    pace,
                    Pace::Rate {
                        before_reset: true,
                        ..
                    }
                )
                .then(|| {
                    format!(
                        "PACE forecast {} {}: a forecast, never a stop",
                        super::bucket_label(held.row),
                        pace.cell()
                    )
                })
            })
            .collect()
    }

    /// The PACE test: complete evidence, and every window is known to last to its reset. A
    /// window on credits has no pace.
    fn paced(&self) -> bool {
        let lasts = |held: &Stored<'_>| {
            matches!(
                self.pace_of(held.row),
                Some(
                    Pace::Bound { .. }
                        | Pace::Rate {
                            before_reset: false,
                            ..
                        }
                )
            )
        };
        self.complete()
            && !self.shown.is_empty()
            && self.shown.iter().all(lasts)
            && !self.judged.iter().any(Judged::on_credits)
    }

    fn use_it(&self, weekly: &[&Judged<'_>]) -> Option<String> {
        let spare = |held: &&Judged<'_>| {
            held.fresh() && inside_use_it(held.window.judged, held.left(self.now))
        };
        if weekly.is_empty() || !weekly.iter().all(spare) {
            return None;
        }
        let each = worst_each(weekly.iter().copied());
        let last = each.iter().map(|held| held.left(self.now)).max()?;
        Some(format!("{}, resets in {}", names(&each), span(last)))
    }

    /// The one quota line.
    fn readings(&self) -> Option<String> {
        let used = |held: &Stored<'_>| super::row_percent(held.row).unwrap_or(-1.0);
        let mut rows: Vec<&Stored<'a>> = self.shown.iter().collect();
        rows.sort_by(|left, right| used(right).total_cmp(&used(left)));
        let cut = rows.len().saturating_sub(WINDOWS_MAX);
        let mut cells: Vec<String> = rows
            .into_iter()
            .take(WINDOWS_MAX)
            .map(|held| self.reading(held))
            .collect();
        if cells.is_empty() {
            return None;
        }
        if cut > 0 {
            cells.push(format!("{cut} more windows not shown"));
        }
        Some(format!("quota {}: {}", self.scope, cells.join("; ")))
    }

    /// One window: the vendor's percentage, the judged one where it differs, its age, its reset
    /// and its pace.
    fn reading(&self, held: &Stored<'_>) -> String {
        let name = super::window_name(held.row);
        let used = super::row_percent(held.row);
        let status = held.standing(self.now);
        let (Some(used), Status::Fresh | Status::Stale) = (used, status) else {
            return format!("{name} unknown");
        };
        let judged = self
            .judged
            .iter()
            .find(|judged| std::ptr::eq(judged.row, held.row))
            .map(|judged| judged.window.judged)
            .filter(|judged| judged.total_cmp(&used).is_ne())
            .map_or_else(String::new, |judged| format!(" judged {}", percent(judged)));
        let age = self
            .now
            .saturating_sub(held.row.observed_at.unwrap_or(self.now));
        let left = held
            .row
            .resets_at
            .unwrap_or(self.now)
            .saturating_sub(self.now);
        let pace = self
            .pace_of(held.row)
            .map_or_else(|| "-".to_owned(), Pace::cell);
        let binds = if held.here { "" } else { " may bind" };
        format!(
            "{name} {}{judged}{binds} ({} {}, resets in {}, pace {pace})",
            percent(used),
            status.as_str(),
            span(age),
            span(left),
        )
    }

    /// What is missing: the whole reading, or the completeness a lift needs.
    fn missing(&self, current: &[&Judged<'_>]) -> Option<String> {
        let mut why = self.gaps.iter().take(GAPS_MAX).cloned().collect::<Vec<_>>();
        if self.gaps.len() > GAPS_MAX {
            why.push(format!("{} more", self.gaps.len() - GAPS_MAX));
        }
        let why = why.join("; ");
        if current.iter().any(|held| held.fresh()) {
            return (!why.is_empty())
                .then(|| format!("quota incomplete ({why}): nothing is lifted or moved"));
        }
        let told = current
            .iter()
            .any(|held| held.weekly() && held.window.judged >= PARK);
        // Nothing here is fresh, so a reading that high already has its own stale note.
        let why = if why.is_empty() {
            "no stored reading"
        } else {
            why.as_str()
        };
        (!told).then(|| unknown(why))
    }
}

/// What ends work, and the window that proves it.
struct Stops<'a> {
    reasons: Vec<String>,
    exhausted: Option<&'a WindowKey>,
}

/// Whether every source of an account was read whole.
fn scanned<'a>(groups: &[&Group], mut rendered: impl Iterator<Item = &'a Group>) -> bool {
    let broken = |status: Status| matches!(status, Status::ReadError | Status::Truncated);
    let whole = groups
        .iter()
        .flat_map(|group| &group.rows)
        .all(|row| !broken(row.status));
    whole
        && rendered.all(|group| {
            group
                .summary
                .as_ref()
                .is_none_or(|summary| summary.status.is_none() && !summary.not_read)
        })
}

/// Every row of `groups` that states a window and is not proven to bind another model.
fn stored_rows<'a>(groups: &[&'a Group], tool: ToolKind, model: Option<&str>) -> Vec<Stored<'a>> {
    let mut rows = Vec::new();
    for group in groups.iter().copied() {
        for row in &group.rows {
            // A placeholder states no window; a damaged source is the scan's own gap.
            let placeholder = row.observed_at.is_none() && row.used_percent.is_none();
            let qualifier = row.qualifier.as_deref();
            if (placeholder && row.bucket == "-") || super::scoped_elsewhere(tool, qualifier, model)
            {
                continue;
            }
            rows.push(Stored {
                group,
                row,
                here: super::scoped_here(tool, qualifier, model),
            });
        }
    }
    rows
}

/// The rows of one window at its newest stamp.
fn newest<'a>(held: &[Stored<'a>]) -> Vec<Stored<'a>> {
    let at = held.iter().filter_map(|held| held.row.observed_at).max();
    held.iter()
        .filter(|held| held.row.observed_at == at)
        .copied()
        .collect()
}

/// Why the evidence of one window is not complete.
fn gap(held: &[Stored<'_>], newest: &[Stored<'_>], now: i64) -> Option<String> {
    let first = newest.first().or_else(|| held.first())?;
    let name = super::window_name(first.row);
    let judgeable = |held: &Stored<'_>| {
        super::row_percent(held.row).is_some()
            && matches!(held.standing(now), Status::Fresh | Status::Stale)
    };
    if !first.here {
        let used = super::row_percent(first.row)
            .map_or_else(String::new, |used| format!(" {}", percent(used)));
        Some(format!("{name}{used} may bind"))
    } else if held.iter().any(|held| held.row.observed_at.is_none()) {
        Some(format!("{name} has a reading without a time"))
    } else if !newest.iter().all(judgeable) {
        Some(format!("{name} has no usable reading"))
    } else if newest
        .iter()
        .any(|held| held.standing(now) != Status::Fresh)
    {
        Some(format!("{name} is older than {}", span(FRESH_SECS)))
    } else if !newest.iter().all(|other| other.same(first)) {
        Some(format!("{name} has newest readings that disagree"))
    } else {
        None
    }
}

/// Whether the account's newest credit claim is proof: fresh, uncontested and usable, over
/// complete evidence.
fn credit_proof<'a>(groups: &[&'a Group], gaps: &[String], now: i64) -> Proof<'a> {
    let claims = Claims::newest(groups.iter().map(|group| {
        let account = &group.policy.account;
        (Relief::of(account), account.credits_observed_at)
    }));
    let Some(claims) = claims else {
        return Proof::None;
    };
    if claims.newest.iter().all(|claim| *claim == Relief::None) {
        return Proof::None;
    }
    if claims.uncontested().is_none() {
        return Proof::Unproven("claims at one instant disagree".to_owned());
    }
    if claims.status(now) != Status::Fresh {
        return Proof::Unproven(format!("the claim is older than {}", span(FRESH_SECS)));
    }
    if let Some(gap) = gaps.first() {
        return Proof::Unproven(gap.clone());
    }
    let stated = |group: &Group| group.policy.account.credits_observed_at == Some(claims.at);
    let held = groups.iter().copied().find(|group| stated(group));
    held.map_or(Proof::None, Proof::Proven)
}

/// Judge one proven row. The policy is gated BEFORE a percentage is derived: the spend cap is a
/// rule of its own, and an unproven credit claim leaves the declared resets standing.
fn judge<'a>(held: Stored<'a>, credits: &Proof<'_>, now: i64) -> Option<Judged<'a>> {
    let proof = match credits {
        Proof::Proven(group) => Some(*group),
        Proof::None | Proof::Unproven(_) => None,
    };
    let gated = held.group.relieved_by(proof);
    let derived = super::derived(&gated.policy, held.row)?;
    Some(Judged {
        key: WindowKey::of(held.row),
        before_credits: super::derived(&held.group.relieved_by(None).policy, held.row)?.judged(),
        row: held.row,
        window: window(&gated, held.row, now)?,
        derived,
    })
}

/// What credits carry: an exception, or that nothing binds.
fn credit_words(weekly: &[&Judged<'_>]) -> Option<String> {
    let carried = weekly.iter().filter(|held| held.on_credits());
    let worst = carried.max_by(|left, right| left.derived.used.total_cmp(&right.derived.used))?;
    if worst.derived.effective == Effective::Unlimited {
        return Some(format!(
            "credits unlimited: weekly {} binds nothing",
            percent(worst.derived.used)
        ));
    }
    (worst.derived.shown() >= PARK).then(|| {
        format!(
            "exception CREDITS: weekly {} runs on credits; {CREDIT_RULE}",
            percent(worst.derived.shown())
        )
    })
}

/// The lowest weekly rate of an account: what is left of a window over the hours it has left.
fn spread(weekly: &[&Judged<'_>], now: i64) -> Option<f64> {
    let rate = |held: &&Judged<'_>| {
        let plain = held.fresh() && !held.on_credits();
        let hours = f64::from(i32::try_from(held.left(now)).ok()?) / 3_600.0;
        (plain && hours > 0.0).then(|| (100.0 - held.window.judged) / hours)
    };
    let rates: Option<Vec<f64>> = weekly.iter().map(rate).collect();
    rates?.into_iter().reduce(f64::min)
}

/// Per window its worst reading, in the order given.
fn worst_each<'a, 'b>(readings: impl Iterator<Item = &'b Judged<'a>>) -> Vec<&'b Judged<'a>>
where
    'a: 'b,
{
    let mut held: Vec<&Judged<'a>> = Vec::new();
    for reading in readings {
        match held.iter_mut().find(|other| other.key == reading.key) {
            Some(other) if reading.window.judged > other.window.judged => *other = reading,
            Some(_) => {}
            None => held.push(reading),
        }
    }
    held
}

/// `weekly_all 96%, weekly_scoped Opus 97%`.
fn names(readings: &[&Judged<'_>]) -> String {
    let named: Vec<String> = readings.iter().map(|held| held.named()).collect();
    named.join(", ")
}

/// A percentage as a reason prints it: two digits, so a threshold never reads as crossed.
pub(crate) fn percent(value: f64) -> String {
    super::percent_label(&format!("{value:.2}"))
}

/// A span without an empty minutes part: `3h`, `7h06m`, `1d 19h`.
pub(super) fn span(seconds: i64) -> String {
    let label = super::span_label(seconds);
    label
        .strip_suffix("00m")
        .map_or_else(|| label.clone(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    use super::{
        Account, AccountKey, Asked, Cap, Case, Claims, Credits, Effective, Evidence, GAPS_MAX,
        Group, HOUR, HeldConfig, Inputs, Judged, Observation, OptIns, PaceTable, Proof, Relief,
        Row, Status, Stored, WEEKLY_MINUTES, WINDOWS_MAX, gap, judge, newest, no_account, percent,
        scanned, span, spread, stored_rows, unknown, worst_each,
    };
    use crate::quota::{Policy, RolloutSummary, copilot_group};
    use crate::tool::ToolKind;

    const AT: i64 = 1_000_000;

    /// One weekly row that resets in an hour, observed `age` seconds ago.
    fn row(bucket: &str, used: Option<&str>, age: i64) -> Row {
        Row {
            bucket: bucket.to_owned(),
            qualifier: None,
            window_minutes: Some(WEEKLY_MINUTES),
            used_percent: used.map(str::to_owned),
            resets_at: Some(AT + HOUR),
            observed_at: Some(AT - age),
            status: Status::Fresh,
        }
    }

    fn group(rows: Vec<Row>) -> Group {
        Group {
            profiles: Vec::new(),
            tool: ToolKind::Codex,
            home: None,
            source: None,
            clients: Vec::new(),
            rollout: None,
            owner: None,
            rows,
            hint: None,
            summary: None,
            policy: Policy::default(),
            notes: Vec::new(),
            plan: None,
        }
    }

    /// One candidate that every row of `group` binds.
    fn case<'a>(group: &'a Group, pace: &'a PaceTable) -> Case<'a> {
        let bound = |row| Stored {
            group,
            row,
            here: true,
        };
        let shown: Vec<Stored<'a>> = group.rows.iter().map(bound).collect();
        Case {
            now: AT,
            burn: false,
            scope: "codex x".to_owned(),
            pace,
            source: Path::new("/x"),
            judged: shown
                .iter()
                .filter_map(|held| judge(*held, &Proof::None, AT))
                .collect(),
            shown,
            cap: Cap::Open,
            credits: Proof::None,
            gaps: Vec::new(),
        }
    }

    #[test]
    fn a_quota_line_puts_the_fullest_window_first_and_counts_the_cut_ones() {
        let pace = PaceTable::default();
        let two = group(vec![row("a", None, 60), row("b", Some("0.5"), 60)]);
        assert_eq!(
            case(&two, &pace).readings().as_deref(),
            Some("quota codex x: b 7d 0.5% (fresh 1m, resets in 1h, pace -); a 7d unknown")
        );
        for (count, cut) in [
            (WINDOWS_MAX, ""),
            (WINDOWS_MAX + 1, "1 more windows not shown"),
        ] {
            let rows = (0..count).map(|at| row(&format!("w{at}"), Some("7"), 60));
            let many = group(rows.collect());
            let line = case(&many, &pace).readings().expect("a line");
            let cells: Vec<&str> = line.split("; ").collect();
            let named = cells
                .iter()
                .filter(|cell| cell.contains(" 7d 7% ("))
                .count();
            assert_eq!(named, WINDOWS_MAX, "{line}");
            assert_eq!(
                cells.get(WINDOWS_MAX).copied().unwrap_or_default(),
                cut,
                "{line}"
            );
        }
    }

    #[test]
    fn a_missing_reading_names_at_most_three_gaps_and_is_told_once() {
        let pace = PaceTable::default();
        let none = group(Vec::new());
        for (count, why) in [
            (GAPS_MAX, "g0; g1; g2"),
            (GAPS_MAX + 1, "g0; g1; g2; 1 more"),
        ] {
            let gaps = (0..count).map(|at| format!("g{at}")).collect();
            let case = Case {
                gaps,
                ..case(&none, &pace)
            };
            assert_eq!(case.missing(&[]), Some(unknown(why)));
        }
        for (used, minutes, told) in [
            ("95", WEEKLY_MINUTES, true),
            ("94", WEEKLY_MINUTES, false),
            ("97", 300, false),
        ] {
            let stale = group(vec![Row {
                window_minutes: Some(minutes),
                ..row("w", Some(used), 1_200)
            }]);
            let case = case(&stale, &pace);
            let missing = case.missing(&case.current());
            assert_eq!(missing.is_none(), told, "{used}% {minutes}");
        }
    }

    #[test]
    fn a_stale_note_needs_a_stale_weekly_that_would_park() {
        let pace = PaceTable::default();
        let note = "stale w 95% (20m old, resets in 1h): unknown, usable; ae quota refreshes it";
        for (used, age, notes) in [
            ("97", 60, &[][..]),
            ("94", 1_200, &[][..]),
            ("95", 1_200, &[note][..]),
        ] {
            let held = group(vec![row("w", Some(used), age)]);
            let case = case(&held, &pace);
            assert_eq!(case.stale_notes(&case.current()), notes);
        }
    }

    #[test]
    fn the_step_names_each_window_from_80_up_to_the_park() {
        let pace = PaceTable::default();
        for (used, words) in [
            ("79.99", None),
            (
                "80",
                Some("80% step: lower effort first (w 80%, resets in 1h)"),
            ),
            (
                "94.99",
                Some("80% step: lower effort first (w 94.99%, resets in 1h)"),
            ),
            ("95", None),
        ] {
            let held = group(vec![row("w", Some(used), 60)]);
            let case = case(&held, &pace);
            let said = case.step_words(&case.current(), false);
            assert_eq!(said.as_deref(), words);
        }
    }

    #[test]
    fn of_one_window_the_worst_reading_stands_and_a_tie_keeps_the_first() {
        let pace = PaceTable::default();
        let held = group(vec![
            row("w", Some("90"), 60),
            row("w", Some("90"), 61),
            row("w", Some("91"), 62),
        ]);
        let case = case(&held, &pace);
        let ages = |count| {
            let worst = worst_each(case.judged.iter().take(count));
            let age = |held: &&Judged<'_>| AT - held.window.observed_at;
            worst.iter().map(age).collect::<Vec<_>>()
        };
        assert_eq!(ages(2), [60]);
        assert_eq!(ages(3), [62]);
    }

    #[test]
    fn a_spread_rate_is_the_lowest_of_fresh_weeklies_that_have_hours_left() {
        let pace = PaceTable::default();
        let weekly = |bucket, used, age| Row {
            resets_at: Some(AT + 10 * HOUR),
            ..row(bucket, Some(used), age)
        };
        let rate = |rows: Vec<Row>, change: fn(&mut Judged<'_>)| {
            let held = group(rows);
            let mut case = case(&held, &pace);
            case.judged.iter_mut().for_each(change);
            spread(&case.judged.iter().collect::<Vec<_>>(), AT)
        };
        let one = || vec![weekly("w", "40", 60)];
        assert_eq!(rate(one(), |_| {}), Some(6.0));
        let two = vec![weekly("w", "40", 60), weekly("v", "80", 60)];
        assert_eq!(rate(two, |_| {}), Some(2.0));
        assert_eq!(rate(vec![weekly("w", "40", 1_200)], |_| {}), None);
        let credits = rate(one(), |held| held.derived.effective = Effective::Unlimited);
        assert_eq!(credits, None);
        assert_eq!(rate(one(), |held| held.window.resets_at = Some(AT)), None);
        assert_eq!(rate(Vec::new(), |_| {}), None);
    }

    #[test]
    fn a_burned_candidate_has_no_spread_rate() {
        let pace = PaceTable::default();
        for (used, line, rate) in [
            ("96", "exception BURN: w 96% lifted until ", None),
            ("40", "quota codex x: w 7d 40% (", Some(60.0)),
        ] {
            let held = group(vec![row("w", Some(used), 60)]);
            let case = Case {
                burn: true,
                ..case(&held, &pace)
            };
            let advice = case.advice();
            assert!(advice.against.is_empty(), "{advice:?}");
            assert!(
                advice.lines.iter().any(|said| said.starts_with(line)),
                "{advice:?}"
            );
            assert_eq!(advice.spread, rate);
        }
    }

    #[test]
    fn a_scan_is_whole_only_when_every_summary_says_so() {
        for (status, not_read, whole) in [
            (None, false, true),
            (None, true, false),
            (Some(Status::Truncated), false, false),
            (Some(Status::ReadError), true, false),
        ] {
            let summary = RolloutSummary {
                hidden: 0,
                unreadable: 0,
                oldest_observed: None,
                not_read,
                status,
            };
            let told = Group {
                summary: Some(summary),
                ..group(Vec::new())
            };
            assert_eq!(scanned(&[], std::iter::once(&told)), whole, "{told:?}");
        }
    }

    #[test]
    fn only_a_dash_row_that_states_nothing_is_no_window() {
        for (bucket, used, observed_at, kept) in [
            ("-", None, None, 0),
            ("-", None, Some(AT), 1),
            ("-", Some("1"), None, 1),
            ("-", Some("1"), Some(AT), 1),
            ("w", None, None, 1),
        ] {
            let held = group(vec![Row {
                observed_at,
                ..row(bucket, used, 0)
            }]);
            let rows = stored_rows(&[&held], ToolKind::Codex, None);
            assert_eq!(rows.len(), kept, "{held:?}");
        }
    }

    #[test]
    fn a_newest_reading_needs_a_percentage_and_a_standing() {
        let unusable = Some("w 7d has no usable reading");
        for (used, resets_at, why) in [
            (Some("40"), AT + HOUR, None),
            (None, AT + HOUR, unusable),
            (Some("40"), AT, unusable),
        ] {
            let held = group(vec![Row {
                resets_at: Some(resets_at),
                ..row("w", used, 60)
            }]);
            let rows = stored_rows(&[&held], ToolKind::Codex, None);
            assert_eq!(gap(&rows, &newest(&rows), AT).as_deref(), why);
        }
    }

    #[test]
    fn of_tied_newest_rows_the_one_with_a_percentage_is_shown() {
        let evidence = Evidence {
            observation: Observation {
                groups: Vec::new(),
                rendered: Vec::new(),
                home: None,
                now: AT,
            },
            pace: PaceTable::default(),
            accounts: HashMap::new(),
        };
        let account = AccountKey {
            tool: ToolKind::Codex,
            source: PathBuf::from("/x"),
        };
        let asked = Asked {
            profile: "p",
            client: None,
            tool: Some(ToolKind::Codex),
            model: None,
            burn: false,
        };
        for tied in [[None, Some("0.5")], [Some("0.5"), None]] {
            let held = group(tied.map(|used| row("w", used, 60)).to_vec());
            let case = Case::of(&evidence, &account, &[&held], &asked);
            let used = |held: &Stored<'_>| held.row.used_percent.clone();
            let shown: Vec<_> = case.shown.iter().map(used).collect();
            assert_eq!(shown, [Some("0.5".to_owned())]);
        }
    }

    #[test]
    fn unlimited_credits_are_a_claim_of_their_own() {
        for (credits, relief) in [
            (Credits::Unlimited, Relief::Unlimited),
            (Credits::Available("12".to_owned()), Relief::Balance),
            (Credits::Exhausted, Relief::None),
        ] {
            let account = Account {
                credits,
                ..Account::default()
            };
            assert_eq!(Relief::of(&account), relief);
        }
    }

    #[test]
    fn a_printed_percentage_never_reads_as_the_threshold_it_missed() {
        for (value, text) in [
            (94.96, "94.96%"),
            (79.9, "79.9%"),
            (95.0, "95%"),
            (0.0, "0%"),
            (100.0, "100%"),
        ] {
            assert_eq!(percent(value), text);
        }
    }

    #[test]
    fn only_a_tool_ae_asks_itself_is_sent_to_the_quota_table() {
        let asked = no_account(Some(ToolKind::Agy));
        let stored = no_account(None);
        assert_eq!(asked, "ae quota shows it, this command cannot");
        assert_ne!(stored, asked);
        for tool in [ToolKind::Claude, ToolKind::Codex, ToolKind::Grok] {
            assert_eq!(no_account(Some(tool)), stored);
        }
    }

    #[test]
    fn a_span_drops_only_an_empty_minutes_part() {
        for (seconds, text) in [
            (3 * 3_600, "3h"),
            (3 * 3_600 + 360, "3h06m"),
            (20 * 60, "20m"),
            (0, "0m"),
            (-60, "0m"),
            (43 * 3_600, "1d 19h"),
        ] {
            assert_eq!(span(seconds), text);
        }
    }

    #[test]
    fn only_the_newest_claims_count_and_a_dispute_among_them_proves_nothing() {
        let newest = |claims: &[(bool, Option<i64>)]| Claims::newest(claims.iter().copied());
        assert!(newest(&[]).is_none());
        assert!(newest(&[(true, None)]).is_none());
        for (claims, at, agreed) in [
            (&[(true, Some(10)), (false, Some(20))][..], 20, Some(&false)),
            (&[(false, Some(20)), (true, Some(10))][..], 20, Some(&false)),
            (&[(true, Some(20)), (true, Some(20))][..], 20, Some(&true)),
            (&[(true, Some(20)), (false, Some(20))][..], 20, None),
            (
                &[(true, Some(20)), (false, Some(20)), (true, Some(30))][..],
                30,
                Some(&true),
            ),
        ] {
            let held = newest(claims).expect("a stamped claim");
            assert_eq!((held.at, held.uncontested()), (at, agreed), "{claims:?}");
        }
        let held = newest(&[(true, Some(1_000))]).expect("a stamped claim");
        for (now, status) in [
            (1_000, Status::Fresh),
            (1_900, Status::Fresh),
            (1_901, Status::Stale),
            (701, Status::Fresh),
            (700, Status::Unknown),
        ] {
            assert_eq!(held.status(now), status, "{now}");
        }
    }

    /// The path names the held text and is never opened: there is no file behind it.
    #[test]
    fn the_held_text_decides_every_opt_in() {
        let inputs = Inputs {
            home: Some(Path::new("/home/nobody")),
            global: Some(Path::new("/nonexistent/config")),
            local: None,
            sessions: None,
            now: 0,
        };
        let held = |text: &'static str| HeldConfig {
            file: Path::new("/nonexistent/config"),
            text,
        };
        let on = "[workspace]\nmuse_quota = on\nopencode_go_key_file = ~/go\n\
                  copilot_token_file = ~/copilot\n";
        for text in ["", "[workspace]\nquota = on\n"] {
            let off = OptIns::held(held(text), inputs.home);
            assert_eq!(off, OptIns::of(&inputs), "{text:?}");
            assert!(copilot_group(&inputs, Some(held(text))).is_none());
        }
        assert_eq!(
            format!("{:?}", OptIns::held(held(on), inputs.home)),
            "OptIns { go: Key(\"/home/nobody/go\"), muse: On }"
        );
        assert!(copilot_group(&inputs, Some(held(on))).is_some());
        assert!(copilot_group(&inputs, None).is_none());
    }
}
