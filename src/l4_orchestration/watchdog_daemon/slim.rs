//! Bound the startup probe to the first MiB. A delivered or held notice
//! or a record of three refusals reserves the current conversation id
//! across watchdog restarts. A refusal alone leaves the next try open.

use super::{Cycle, Event, QuotaDelivery};
use crate::meta::{Meta, RecordedConfigHome};
use crate::tool::{SlimSpec, ToolKind};
use std::io::Read;
use std::path::Path;

const ATTEMPTS: u8 = 3;

pub(super) struct Start {
    name: String,
    id: String,
    path: std::path::PathBuf,
    strategy: SlimSpec,
    attempts: u8,
}

pub(super) fn prepare(meta: &Meta, starts: &mut Vec<Start>) {
    starts.retain(|start| {
        meta.roster().iter().any(|row| {
            row.harness_session.as_deref() == Some(start.id.as_str())
                && row.name == start.name
                && matches!(meta.slim(&row.slot), Ok(Some(_)))
        })
    });
    for row in meta.roster() {
        if !matches!(meta.slim(&row.slot), Ok(Some(_))) {
            continue;
        }
        let Some(id) = crate::usage::valid_id(row.harness_session.as_deref()) else {
            continue;
        };
        if starts.iter().any(|start| start.id == id) {
            continue;
        }
        let (RecordedConfigHome::Path(home) | RecordedConfigHome::Implicit(home)) =
            &row.config_home
        else {
            continue;
        };
        let Some(binary) = row.binary.as_deref() else {
            continue;
        };
        let strategy = ToolKind::from_binary_name(binary).adapter().launch.slim;
        let path = match strategy {
            SlimSpec::Claude => {
                let Ok(dir) = crate::meta::resolve_seat_dir(meta, &row.slot) else {
                    continue;
                };
                crate::run::claude_transcript(home, Path::new(&dir), &id)
            }
            SlimSpec::Codex => home.join("sessions"),
            SlimSpec::None => continue,
        };
        starts.push(Start {
            name: row.name.clone(),
            path,
            strategy,
            id,
            attempts: 0,
        });
    }
}

fn prefix(path: &Path) -> Option<Vec<u8>> {
    let file = crate::store::open_regular(path).ok()?;
    let mut bytes = Vec::new();
    file.take(1 << 20).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn first_input(start: &Start) -> Option<u64> {
    match start.strategy {
        SlimSpec::Claude => crate::usage::claude::first_input(&prefix(&start.path)?),
        SlimSpec::Codex => {
            let crate::quota::Bounded::Ready(Some(file)) = crate::quota::find_codex_rollout(
                &start.path,
                &start.id,
                &mut crate::quota::Budget::new(),
            )
            .ok()?
            else {
                return None;
            };
            let original = file.earlier.first().unwrap_or(&file);
            crate::usage::codex::first_input(&prefix(original.path())?)
        }
        SlimSpec::None => None,
    }
}

impl Start {
    /// Return the undelivered text only on the last proven refusal.
    fn cycle(
        &mut self,
        events: &[Event],
        read: impl FnOnce(&Self) -> Option<u64>,
        send: impl FnOnce(&str, &str) -> QuotaDelivery,
    ) -> Option<String> {
        if self.attempts >= ATTEMPTS {
            return None;
        }
        if events.iter().any(|event| {
            event.actor == super::ACTOR
                && event.reference.as_deref() == Some(self.id.as_str())
                && event.outcome.as_deref() != Some("refused")
                && matches!(
                    crate::tracked::reserved_action(event).0,
                    "slim-notice" | "slim-notice-missed"
                )
        }) {
            self.attempts = ATTEMPTS;
            return None;
        }
        let size = read(self)?;
        let limit = match self.strategy {
            SlimSpec::Claude => 30_000,
            SlimSpec::Codex => 20_000,
            SlimSpec::None => return None,
        };
        if size > limit {
            self.attempts += 1;
            let text = format!(
                "Slim worker {} started with {size} input tokens. Check its global instructions and tools.",
                self.name
            );
            if send(&self.id, &text) == QuotaDelivery::Retryable {
                return (self.attempts == ATTEMPTS).then_some(text);
            }
        }
        self.attempts = ATTEMPTS;
        None
    }
}

impl Cycle<'_> {
    pub(super) fn check_slim(
        &self,
        starts: &mut [Start],
        events: &[Event],
        err: &mut impl std::io::Write,
    ) -> crate::error::Result<()> {
        let Some(lead) = self
            .roster
            .iter()
            .find(|row| row.slot == crate::watchdog::MAIN_SLOT && !self.helper.asks(&row.slot))
        else {
            return Ok(());
        };
        for start in starts {
            let missed = start.cycle(events, first_input, |id, text| {
                let result = self.deliver_with(
                    &lead.name,
                    text,
                    ("slim-notice", text),
                    (Some(id), None),
                    Some(&lead.slot),
                    &[("AE_SEND_DEFER_SEC", "0")],
                );
                super::quota_delivery(&result)
            });
            if let Some(text) = missed {
                self.journal().record_referring(
                    "slim-notice-missed",
                    &lead.name,
                    &start.id,
                    &format!("Three refusals. {text}"),
                    err,
                )?;
            }
        }
        Ok(())
    }
}

#[test]
fn a_held_slim_notice_prevents_a_second_send_after_restart() {
    let held = Event::parse_line(
        r#"{"ts":"2026-12-28T22:00:00Z","actor":"watchdog","action":"delivery-held","target":"lead","ref":"c1","summary":"[paste-held] slim-notice Slim worker scout started with 30503 input tokens.","unverifiable":"paste-held"}"#,
    )
    .expect("held slim notice");
    let mut start = Start {
        name: "scout".into(),
        id: "c1".into(),
        path: std::path::PathBuf::new(),
        strategy: SlimSpec::Claude,
        attempts: 0,
    };
    let missed = start.cycle(
        &[held],
        |_| Some(30_503),
        |_, _| panic!("the held notice already reserves this conversation"),
    );
    assert!(missed.is_none());
}

#[test]
fn a_draft_on_the_lead_stops_after_three_proven_refusals() {
    let mut start = Start {
        name: "scout".into(),
        id: "c1".into(),
        path: std::path::PathBuf::new(),
        strategy: SlimSpec::Claude,
        attempts: 0,
    };
    let mut sends = 0;
    for step in 1..=6 {
        let missed = start.cycle(
            &[],
            |_| Some(30_503),
            |_, _| {
                sends += 1;
                QuotaDelivery::Retryable
            },
        );
        assert_eq!(missed.is_some(), step == 3);
    }
    assert_eq!(sends, 3);
}

/// S7. The journal of a session holds rows of every kind, and only a row of the watchdog about this very
/// notice may end it.
#[test]
fn only_a_row_about_this_notice_reserves_the_conversation() {
    let row = |actor: &str, action: &str, id: &str, summary: &str, more: &str| {
        Event::parse_line(&format!(
            r#"{{"ts":"2026-12-28T22:00:00Z","actor":"{actor}","action":"{action}","target":"lead","ref":"{id}","summary":"{summary}"{more}}}"#
        ))
        .expect("a journal row")
    };
    let said = "Slim worker scout started with 30503 input tokens.";
    let (held, other) = (
        format!("[paste-held] slim-notice {said}"),
        "[paste-held] brief-notice worker scout",
    );
    let mark = r#","unverifiable":"paste-held""#;
    let busy = format!("refused: target stayed busy (composer occupied); {said}");
    let refused = r#","outcome":"refused""#;
    for (case, event, sends) in [
        ("landed", row("watchdog", "slim-notice", "c1", said, ""), 0),
        (
            "held",
            row("watchdog", "delivery-held", "c1", &held, mark),
            0,
        ),
        (
            "missed",
            row("watchdog", "slim-notice-missed", "c1", said, ""),
            0,
        ),
        (
            "another actor",
            row("lead", "delivery-held", "c1", &held, mark),
            1,
        ),
        (
            "another action",
            row("watchdog", "delivery-held", "c1", other, mark),
            1,
        ),
        (
            "another conversation",
            row("watchdog", "delivery-held", "c2", &held, mark),
            1,
        ),
        (
            "a refused try",
            row("watchdog", "delivery-abandoned", "c1", &busy, ""),
            1,
        ),
        (
            "a refused outcome",
            row("watchdog", "slim-notice", "c1", said, refused),
            1,
        ),
    ] {
        let mut start = Start {
            name: "scout".into(),
            id: "c1".into(),
            path: std::path::PathBuf::new(),
            strategy: SlimSpec::Claude,
            attempts: 0,
        };
        let mut sent = 0;
        let missed = start.cycle(
            &[event],
            |_| Some(30_503),
            |_, _| {
                sent += 1;
                QuotaDelivery::Delivered
            },
        );
        assert!(missed.is_none(), "{case}");
        assert_eq!(sent, sends, "{case}");
    }
}

#[cfg(test)]
#[path = "codexrewind171_slim_spec.rs"]
mod rewind171_spec;
