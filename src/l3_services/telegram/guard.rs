//! Telegram's independent check of the promises of the orchestrator.
use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use super::bridge::Paths;
use super::routing::{Seat, World};
use super::{Api, Episode, durable_write, parse_blocked, read_regular_file, render_blocked};
use crate::events::{Event, SessionKey};
use crate::time::Timestamp;
use crate::{meta, relay, requests, store, tracked, watchdog_state};

const FILE: &str = "bridgeguard.json";
pub(super) const UNBOOKED: &str =
    "Your message arrived, but ae cannot watch for the orchestrator's reply. Ask again if needed.";
const LEAD: &str = "Ask a lead to inspect the records.";
const RESTART: &str = "Use /orchestrator restart to restart the seat.";
const LEDGER: &str = "ae cannot check the orchestrator guard records";
const JOURNAL: &str = "ae cannot check the orchestrator session records";
const DOWN: &str = "The automatic restart failed. The orchestrator has had no completed scan";
const PENDING: &str = "The orchestrator has not replied to your question";
const ACCEPTED: &str = "The orchestrator accepted your question but has sent no reply";
const UNKNOWN: &str = "ae cannot check the orchestrator reply record for your question";
type Clock = (i64, i64, i64); // wall, boot, process awake seconds

pub(super) fn clock() -> Clock {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    (
        Timestamp::now().epoch(),
        crate::doors::boot_time(crate::shape::current()).unwrap_or_default(),
        i64::try_from(START.elapsed().as_secs()).unwrap_or(i64::MAX),
    )
}

pub(crate) fn load(path: &Path) -> io::Result<Vec<Episode>> {
    match store::node_meta(path) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(node) if node.is_file() => {
            if let Ok((text, 0o600)) = read_regular_file(path) {
                let rows = parse_blocked(&text);
                if render_blocked(&rows) == text {
                    return Ok(rows);
                }
            }
        }
        _ => {}
    }
    Err(io::ErrorKind::InvalidData.into())
}

// An empty seat is the scan obligation. Otherwise it holds the original request id.
// session identifies the boot, reason dates the newest scan or the first submission.
// since counts awake seconds, last is the next eligible attempt on that same clock.
fn episode(uuid: &str, id: &str, (wall, boot, _): Clock) -> Episode {
    Episode {
        session: boot.to_string(),
        session_id: uuid.to_owned(),
        seat: id.to_owned(),
        reason: Timestamp::from_epoch(wall).to_string(),
        ..Episode::default()
    }
}

pub(super) fn book(state: &Path, uuid: &str, id: &str, now: Clock) -> io::Result<()> {
    if uuid.is_empty() || id.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = state.join(FILE);
    let _lock = store::lock(&store::lock_path(&path), store::LOCK_WAIT)?;
    let mut rows = load(&path)?;
    if !rows.iter().any(|e| e.session_id == uuid && e.seat == id) {
        rows.push(episode(uuid, id, now));
        durable_write(&path, &render_blocked(&rows))?;
    }
    Ok(())
}

#[derive(Default)]
struct Proof {
    uuid: String,
    supervised: bool,
    scanned: i64,
    failed: i64,
    journal: Option<Vec<Event>>,
    asks: Vec<requests::Request>,
}

impl Proof {
    fn read(role: &Seat, now: i64, asks: bool) -> Self {
        let mut proof = Self::default();
        let Seat::Held { name, dir } = role else {
            return proof;
        };
        let Ok(bytes) = meta::read_bytes(dir) else {
            return proof;
        };
        proof.uuid = meta::session_id_of(&bytes);
        let value = |key: &str| {
            meta::first_value(&bytes, key)
                .map(|v| String::from_utf8_lossy(v).into_owned())
                .unwrap_or_default()
        };
        proof.supervised = watchdog_state::watchdog_enabled(dir, value);
        if let tracked::LaunchRow::Token(launch) = tracked::launch_row(&bytes, "main")
            && !value("seat.main").is_empty()
            && let Some(scan) = watchdog_state::scan(dir)
            && scan.session_id == proof.uuid
            && scan.seat == launch
            && scan.since <= now
        {
            proof.scanned = scan.since;
        }
        if let Ok((raw, events)) = relay::strict_journal(dir) {
            if asks {
                proof.asks = requests::states_in(&raw, SessionKey::new(name, &proof.uuid));
            }
            proof.lifecycle(&events);
            proof.journal = Some(events);
        }
        proof
    }

    fn lifecycle(&mut self, events: &[Event]) {
        let mut restart = None;
        let mut stopped = false;
        for row in events {
            let target = row.target_session_id.value();
            if target.is_some_and(|id| id != self.uuid) {
                continue;
            }
            let reference = row.reference.as_deref().filter(|id| !id.is_empty());
            let outcome = row.outcome.as_deref().unwrap_or_default();
            let summary = row.summary.as_deref().unwrap_or_default();
            match row.action.as_str() {
                "session-start" => {
                    self.failed = 0;
                    stopped = false;
                    restart = None;
                }
                "orchestrator-restart" => restart = reference.map(|id| (id, &row.actor)),
                "orchestrator-restart-result" if row.actor == "watchdog" => {
                    let down =
                        summary.contains("ae: restart FAILED — the orchestrator is stopped.");
                    if outcome.starts_with("no-tool:") || outcome.is_empty() && down {
                        self.failed = row.ts.epoch();
                    }
                }
                _ if watchdog_state::is_clean_stop(row) => {
                    self.failed = 0;
                    stopped =
                        reference.is_none() || restart != reference.map(|id| (id, &row.actor));
                }
                _ => {}
            }
        }
        self.supervised &= !stopped;
    }

    fn answer(&self, ask: &Episode) -> &'static str {
        if self.uuid == ask.session_id
            && let Some(events) = &self.journal
        {
            let mut openings = events.iter().filter(|e| {
                crate::events::opens_request(&e.action)
                    && e.reference.as_deref() == Some(ask.seat.as_str())
            });
            if let Some(open) = openings.next()
                && openings.next().is_none()
                && crate::deskcheck::is_owner_opening(open, &self.uuid)
                && open.target_slot.value() == Some("main")
                && let Some(request) = self.asks.iter().find(|r| r.id == ask.seat.as_bytes())
            {
                return relay::request_status(request);
            }
        }
        "unknown"
    }
}

#[derive(Default)]
pub(super) struct Guard {
    previous: Option<Clock>,
    damage: Option<Episode>,
    attempts: u32,
}

struct Check<'a> {
    paths: &'a Paths,
    world: &'a dyn World,
    api: &'a Api,
    role: Seat,
    now: Clock,
    previous: Option<Clock>,
}

impl Guard {
    pub(super) fn tick(&mut self, paths: &Paths, world: &dyn World, api: &Api, now: Clock) {
        let check = Check {
            paths,
            world,
            api,
            role: world.seat(),
            now,
            previous: self.previous.replace(now),
        };
        if api.unbooked.load(Relaxed) > 0 && check.allowed() {
            self.attempts += 1;
            if api.send_message(UNBOOKED).is_ok()
                || self.attempts >= super::inbound::Knobs::default().retry_max
            {
                api.unbooked.fetch_sub(1, Relaxed);
                self.attempts = 0;
            }
        }
        if check.pass().is_ok() {
            self.damage = None;
        } else {
            // Do not replace a damaged file with an empty ledger.
            let fault = self.damage.get_or_insert_with(|| episode("", "", now));
            check.advance(fault);
            check.tell(fault, 1800, LEDGER, LEAD);
        }
    }
}

impl Check<'_> {
    fn advance(&self, row: &mut Episode) {
        let (wall, boot, awake) = self.now;
        if row.session != boot.to_string() || boot == 0 && self.previous.is_none() {
            row.session = boot.to_string();
            row.since = 0;
            row.last = 0;
        } else if let Some((_, _, prior)) = self.previous {
            let mut step = awake.saturating_sub(prior).max(0);
            if row.since == 0
                && !row.seat.is_empty()
                && let Some(sent) = Timestamp::parse(&row.reason)
                && sent.epoch() <= wall
            {
                step = step.min(wall.saturating_sub(sent.epoch()).max(0));
            }
            row.since = row.since.saturating_add(step);
        }
    }

    fn pass(&self) -> io::Result<()> {
        let path = self.paths.state().join(FILE);
        let _lock = store::lock(&store::lock_path(&path), store::LOCK_WAIT)?;
        let mut rows = load(&path)?;
        let before = rows.clone();
        let asks = rows.iter().any(|e| !e.seat.is_empty());
        let proof = Proof::read(&self.role, self.now.0, asks);
        let armed = proof.supervised && !proof.uuid.is_empty();
        rows.retain(|row| {
            if row.seat.is_empty() {
                !matches!(self.role, Seat::Vacant)
                    && (proof.uuid.is_empty() || armed && row.session_id == proof.uuid)
            } else {
                !matches!(proof.answer(row), "replied" | "cancelled")
            }
        });
        for row in &mut rows {
            self.advance(row);
        }
        if armed && !rows.iter().any(|e| e.seat.is_empty()) {
            rows.push(episode(&proof.uuid, "", (0, self.now.1, 0)));
        }
        for row in &mut rows {
            if row.seat.is_empty() && proof.scanned > stamp(row) {
                *row = episode(&proof.uuid, "", (proof.scanned, self.now.1, 0));
            }
        }
        if before != rows {
            durable_write(&path, &render_blocked(&rows))?;
        }
        for i in 0..rows.len() {
            let row = &mut rows[i];
            let (after, what, help) = if row.seat.is_empty() {
                if proof.uuid.is_empty() {
                    (600, "ae cannot check the orchestrator role", LEAD)
                } else if proof.journal.is_none() {
                    (600, JOURNAL, LEAD)
                } else if proof.failed > stamp(row) {
                    (0, DOWN, RESTART)
                } else {
                    (600, "The orchestrator has had no completed scan", RESTART)
                }
            } else {
                let again = "Ask again if you still need an answer.";
                match proof.answer(row) {
                    "pending" => (1800, PENDING, again),
                    "accepted" => (1800, ACCEPTED, again),
                    _ => (1800, UNKNOWN, LEAD),
                }
            };
            if self.tell(row, after, what, help) {
                durable_write(&path, &render_blocked(&rows))?;
            }
        }
        Ok(())
    }

    fn allowed(&self) -> bool {
        let Ok(current) = super::load_settings(&self.paths.config, &self.paths.home) else {
            return false;
        };
        if !current.enabled
            || current.credentials.chat_id() != self.api.chat()
            || current.credentials.token != self.api.credentials.token
            || self.world.seat() != self.role
        {
            return false;
        }
        let Seat::Held { dir, .. } = &self.role else {
            return true;
        };
        current
            .outbound
            .admitted_in(dir, &[])
            .is_none_or(|allowed| allowed.contains(dir))
    }

    fn tell(&self, row: &mut Episode, after: i64, what: &str, help: &str) -> bool {
        if row.told || row.since < after.max(row.last) || !self.allowed() {
            return false;
        }
        let elapsed = if row.since < 60 {
            "less than 1 min".to_owned()
        } else {
            format!("{} min", row.since / 60)
        };
        let text = format!("{what} for {elapsed}. ae checks again automatically. {help}");
        row.told = self.api.send_message(&text).is_ok();
        if !row.told {
            let delay = row.since.saturating_sub(after).saturating_add(60).min(3600);
            row.last = row.since.saturating_add(delay);
        }
        true
    }
}

fn stamp(row: &Episode) -> i64 {
    Timestamp::parse(&row.reason).map_or(0, Timestamp::epoch)
}

#[cfg(test)]
#[path = "../../../tests/it/bridgeguard_spec.rs"]
mod bridgeguard_spec;
