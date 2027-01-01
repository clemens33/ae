//! Pure parser for Codex rollout usage records.

use crate::json;
use crate::usage::{Tokens, hourly::counter};
use std::collections::HashSet;

/// One rollout's last cumulative token event and last turn model.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Parsed {
    /// Every distinct model named by turn contexts, in first-seen order.
    pub models: Vec<String>,
    /// Last cumulative total; cached input is split from billable input.
    pub tokens: Tokens,
    /// A later cumulative total decreased and is therefore approximate.
    pub approximate: bool,
    /// Last model named by a turn context in chronological segment order.
    pub last_model: Option<String>,
    /// At least two observed turn contexts named different models.
    pub model_changed: bool,
    /// A read part of the rollout applied the priority service tier (codex
    /// Fast mode): its turns bill at a rate the price book does not carry.
    pub priority: bool,
    counter_state: CounterState,
    inherited: Option<[u64; 4]>,
    latest: [u64; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum CounterState {
    #[default]
    Missing,
    Valid,
    Malformed,
    ValidThenMalformed,
}

impl Parsed {
    pub(super) fn growth(&self) -> Option<Tokens> {
        inherited(self.latest, self.inherited).map(tokens)
    }

    /// Whether at least one valid cumulative token counter was observed.
    #[must_use]
    pub const fn has_token_count(&self) -> bool {
        matches!(
            self.counter_state,
            CounterState::Valid | CounterState::ValidThenMalformed
        )
    }

    /// Whether the last token-count event had no valid cumulative counter object.
    #[must_use]
    pub const fn malformed_token_count(&self) -> bool {
        matches!(
            self.counter_state,
            CounterState::Malformed | CounterState::ValidThenMalformed
        )
    }
}

/// Parse a bounded Codex rollout tail.
#[must_use]
pub fn parse(bytes: &[u8], starts_at_boundary: bool) -> Parsed {
    parse_with_head(&[], bytes, starts_at_boundary)
}

/// Parse model context from a bounded rollout head and counters/models from its tail.
#[must_use]
pub fn parse_with_head(head: &[u8], tail: &[u8], tail_starts_at_boundary: bool) -> Parsed {
    let mut parsed = parse_tail(tail, tail_starts_at_boundary);
    if head.is_empty() {
        return parsed;
    }
    let head = parse_tail(head, true);
    parsed.inherited = head.inherited;
    let tail_first_model = parsed.models.first().cloned();
    let mut models = head.models;
    for model in parsed.models.drain(..) {
        if !models.contains(&model) {
            models.push(model);
        }
    }
    parsed.model_changed |= head.model_changed
        || head
            .last_model
            .as_ref()
            .zip(tail_first_model.as_ref())
            .is_some_and(|(a, b)| a != b);
    parsed.priority |= head.priority;
    if parsed.last_model.is_none() {
        parsed.last_model = head.last_model;
    }
    parsed.models = models;
    parsed
}

fn parse_tail(bytes: &[u8], starts_at_boundary: bool) -> Parsed {
    let text = String::from_utf8_lossy(bytes);
    let mut parsed = Parsed::default();
    let mut models = HashSet::new();
    for (index, line) in text.lines().enumerate() {
        if index == 0 && !starts_at_boundary {
            continue;
        }
        let Ok(value) = json::parse(line) else {
            continue;
        };
        match value.get_str("type") {
            Some("turn_context") => {
                if let Some(model) = value.get("payload").and_then(|p| p.get_str("model"))
                    && super::is_model_id(model)
                {
                    parsed.model_changed |= parsed
                        .last_model
                        .as_deref()
                        .is_some_and(|previous| previous != model);
                    parsed.last_model = Some(model.to_owned());
                    if models.insert(model.to_owned()) {
                        parsed.models.push(model.to_owned());
                    }
                }
            }
            Some("event_msg") => {
                let Some(payload) = value.get("payload") else {
                    continue;
                };
                if payload.get_str("type") == Some("thread_settings_applied") {
                    parsed.priority |= payload
                        .get("thread_settings")
                        .and_then(|settings| settings.get_str("service_tier"))
                        .is_some_and(|tier| matches!(tier, "priority" | "fast"));
                    continue;
                }
                if payload.get_str("type") != Some("token_count") {
                    continue;
                }
                let info = payload.get("info");
                let Some(total) = counter(info.and_then(|v| v.get("total_token_usage"))) else {
                    parsed.counter_state = if parsed.has_token_count() {
                        CounterState::ValidThenMalformed
                    } else {
                        CounterState::Malformed
                    };
                    continue;
                };
                if parsed.counter_state == CounterState::Missing {
                    let last = counter(info.and_then(|v| v.get("last_token_usage")));
                    parsed.inherited = inherited(total, last);
                }
                parsed.counter_state = CounterState::Valid;
                let next = tokens(total);
                if next.total() < parsed.tokens.total() {
                    parsed.approximate = true;
                }
                parsed.tokens = next;
                parsed.latest = total;
            }
            _ => {}
        }
    }
    parsed.approximate |= matches!(parsed.counter_state, CounterState::ValidThenMalformed);
    parsed
}

/// A rewind inherits the history it kept, excluding its own first request.
pub(super) fn inherited(total: [u64; 4], last: Option<[u64; 4]>) -> Option<[u64; 4]> {
    let last = last?;
    total
        .iter()
        .zip(last)
        .all(|(a, b)| *a >= b)
        .then(|| std::array::from_fn(|i| total[i] - last[i]))
}

fn tokens([raw, output, cached, writes]: [u64; 4]) -> Tokens {
    let cache_read = cached.min(raw);
    let cache_write = writes.min(raw - cache_read);
    Tokens {
        input: raw - cache_read - cache_write,
        cache_read,
        cache_write,
        output,
        ..Tokens::default()
    }
}

/// The first completed request includes cached tokens in its input count.
pub(crate) fn first_input(prefix: &[u8]) -> Option<u64> {
    prefix
        .split_inclusive(|byte| *byte == b'\n')
        .find_map(|line| {
            let row = json::parse(std::str::from_utf8(line.strip_suffix(b"\n")?).ok()?).ok()?;
            if row.get_str("type") != Some("event_msg") {
                return None;
            }
            let payload = row.get("payload")?;
            if payload.get_str("type") != Some("token_count") {
                return None;
            }
            let usage = payload.get("info")?.get("last_token_usage")?;
            valid_count(usage.get("input_tokens"))
        })
}

pub(super) fn valid_count(value: Option<&json::Value>) -> Option<u64> {
    match value? {
        json::Value::Num(number) => u64::try_from(*number).ok(),
        json::Value::Raw(raw) => raw.parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{parse, parse_with_head};

    fn settings(tier: &str) -> String {
        format!(
            "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"thread_settings_applied\",\"thread_settings\":{{\"service_tier\":\"{tier}\"}}}}}}\n"
        )
    }

    const COUNT: &str = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"total_token_usage\":{\"input_tokens\":100,\"output_tokens\":10}}}}\n";

    /// A priority (or `fast`) tier applied anywhere in the read bytes marks
    /// the rollout, head or tail, and the token count still reads; the
    /// default tier, a settings event without a tier and a skipped first
    /// line do not.
    #[test]
    fn a_priority_tier_event_marks_the_rollout_and_keeps_the_count() {
        for (tier, priority) in [
            ("priority", true),
            ("fast", true),
            ("default", false),
            ("flex", false),
        ] {
            let parsed = parse(format!("{}{COUNT}", settings(tier)).as_bytes(), true);
            assert_eq!(parsed.priority, priority, "{tier}");
            assert!(parsed.has_token_count(), "{tier}");
            assert_eq!(parsed.tokens.input, 100, "{tier}");
        }
        let untiered = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"thread_settings_applied\",\"thread_settings\":{}}}\n";
        assert!(!parse(format!("{untiered}{COUNT}").as_bytes(), true).priority);
        let cut = parse(format!("{}{COUNT}", settings("priority")).as_bytes(), false);
        assert!(!cut.priority, "a tail's partial first line is never read");
        let headed = parse_with_head(settings("priority").as_bytes(), COUNT.as_bytes(), true);
        assert!(headed.priority, "the head's tier reaches the merged parse");
        let plain = parse_with_head(COUNT.as_bytes(), COUNT.as_bytes(), true);
        assert!(!plain.priority);
    }
}
