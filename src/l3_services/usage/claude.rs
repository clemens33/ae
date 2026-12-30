//! Pure parse and reduction of Claude Code assistant transcript JSONL.
//!
//! A parse keeps one slot per distinct `(message id, request id)` pair, the key
//! text stored once and compared exactly: the hash only finds a chain. Every
//! parser of one seat shares one [`Retained`] allowance, so the memory a seat
//! holds is bounded by that allowance and never by the transcript length. A
//! record the allowance cannot hold is counted in [`Parsed::dropped`], never
//! half kept, and a refused record leaves no state behind. A parent that
//! dropped a record can no longer prove which sidechain records replay it, so
//! [`reduce`] leaves the sidechain records that carry an id out and
//! [`unproven_replays`] counts them.

use crate::json::{self, Value};
use crate::usage::Tokens;
use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::rc::Rc;

/// The most bytes the parsers of one seat retain between them.
pub const RETAINED_MAX_BYTES: usize = 128 * 1024 * 1024;
/// What one kept record costs beyond its key text: its slot, its chain entry
/// and its place in the reduction, counted high on purpose.
const SLOT_OVERHEAD: usize = 224;
/// What one kept model name costs beyond its text: its place in the list and
/// in the lookup, and the row the reduction builds for it.
const MODEL_OVERHEAD: usize = 256;
/// The end of a chain.
const NONE: u32 = u32::MAX;

/// A seat-wide allowance of retained bytes, shared by every parser of one seat.
#[derive(Debug, Clone)]
pub struct Retained(Rc<Cell<usize>>);

impl Retained {
    /// An allowance of `bytes`.
    #[must_use]
    pub fn new(bytes: usize) -> Self {
        Self(Rc::new(Cell::new(bytes)))
    }

    /// What is left of the allowance.
    #[must_use]
    pub fn left(&self) -> usize {
        self.0.get()
    }

    fn take(&self, bytes: usize) -> bool {
        let left = self.0.get();
        if bytes > left {
            return false;
        }
        self.0.set(left - bytes);
        true
    }
}

impl Retained {
    /// No allowance: for a reader whose own byte budget already bounds what it
    /// reads, the quota audit.
    #[must_use]
    pub fn unbounded() -> Self {
        Self::new(usize::MAX)
    }
}

impl Default for Retained {
    fn default() -> Self {
        Self::new(RETAINED_MAX_BYTES)
    }
}

/// Parsed records from one parent or sidechain transcript.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Parsed {
    slots: Vec<Slot>,
    models: Vec<Box<str>>,
    dropped: u64,
}

impl Parsed {
    /// How many usage records the retained-memory allowance could not hold.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    message: Box<str>,
    request: Option<Box<str>>,
}

impl Key {
    fn matches(&self, message: &str, request: Option<&str>) -> bool {
        &*self.message == message && self.request.as_deref() == request
    }
}

/// One kept record. A record without a message id never deduplicates, so the
/// ones of one model fold into one slot (the first one's place).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Slot {
    key: Option<Key>,
    model: u32,
    tokens: Tokens,
}

/// The chains that find a slot by its exact key.
#[derive(Debug)]
struct Index {
    hasher: RandomState,
    heads: HashMap<u64, u32>,
    next: Vec<u32>,
}

impl Index {
    fn new() -> Self {
        Self {
            hasher: RandomState::new(),
            heads: HashMap::new(),
            next: Vec::new(),
        }
    }

    fn hash(&self, message: &str, request: Option<&str>) -> u64 {
        self.hasher.hash_one((message, request))
    }

    /// The slot holding exactly this key, if any.
    fn find(&self, slots: &[Slot], message: &str, request: Option<&str>) -> Option<usize> {
        let mut at = *self.heads.get(&self.hash(message, request))?;
        while at != NONE {
            let slot = usize::try_from(at).ok()?;
            if slots
                .get(slot)?
                .key
                .as_ref()
                .is_some_and(|key| key.matches(message, request))
            {
                return Some(slot);
            }
            at = *self.next.get(slot)?;
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    message_id: Option<String>,
    request_id: Option<String>,
    model: String,
    tokens: Tokens,
}

/// One model's reduced usage within a seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelUsage {
    pub model: String,
    pub tokens: Tokens,
}

/// Incremental transcript parser used by the bounded file reader.
#[derive(Debug)]
pub struct Parser {
    parsed: Parsed,
    retained: Retained,
    index: Index,
    /// The model names kept so far, by their place in `parsed.models`.
    models: HashMap<Box<str>, u32>,
    unkeyed: HashMap<u32, usize>,
}

impl Default for Parser {
    fn default() -> Self {
        Self::with_retained(&Retained::default())
    }
}

/// Parse one transcript and keep the greater streaming snapshot per message/request pair.
#[must_use]
pub fn parse(bytes: &[u8]) -> Parsed {
    let mut parser = Parser::default();
    for line in bytes.split(|byte| *byte == b'\n') {
        parser.push(line);
    }
    parser.finish()
}

/// What keeping a model name costs: its text twice (the list and the lookup)
/// and the reduction's row for it.
const fn model_cost(model: &str) -> usize {
    2 * model.len() + MODEL_OVERHEAD
}

impl Parser {
    /// A parser that draws on `retained`, which its siblings share.
    #[must_use]
    pub fn with_retained(retained: &Retained) -> Self {
        Self {
            parsed: Parsed::default(),
            retained: retained.clone(),
            index: Index::new(),
            models: HashMap::new(),
            unkeyed: HashMap::new(),
        }
    }

    /// Parse one complete JSONL record, ignoring malformed or irrelevant input.
    pub fn push(&mut self, line: &[u8]) {
        let text = String::from_utf8_lossy(line);
        let Ok(value) = json::parse(&text) else {
            return;
        };
        let Some(entry) = entry(&value) else {
            return;
        };
        if self.admit(&entry).is_none() {
            self.parsed.dropped = self.parsed.dropped.saturating_add(1);
        }
    }

    /// Finish the stream and return its deduplicated entries.
    #[must_use]
    pub fn finish(self) -> Parsed {
        self.parsed
    }

    /// Keep `entry`, or `None` when the allowance cannot hold what it needs.
    /// A snapshot that loses to the one held costs nothing, and a record that
    /// is refused leaves no state behind: the whole cost is taken before
    /// anything is published.
    fn admit(&mut self, entry: &Entry) -> Option<()> {
        let known = self.models.get(entry.model.as_str()).copied();
        let Some(message) = entry.message_id.as_deref() else {
            return self.admit_unkeyed(entry, known);
        };
        let request = entry.request_id.as_deref();
        if let Some(at) = self.index.find(&self.parsed.slots, message, request) {
            if entry.tokens.total() <= self.parsed.slots.get(at)?.tokens.total() {
                return Some(());
            }
            let model = self.model_for(&entry.model, known)?;
            let slot = self.parsed.slots.get_mut(at)?;
            slot.model = model;
            slot.tokens = entry.tokens;
            return Some(());
        }
        let at = self.next_slot()?;
        let record = SLOT_OVERHEAD + message.len() + request.map_or(0, str::len);
        let cost = record + known.map_or_else(|| model_cost(&entry.model), |_| 0);
        if !self.retained.take(cost) {
            return None;
        }
        let model = known.unwrap_or_else(|| self.publish_model(&entry.model));
        let hash = self.index.hash(message, request);
        self.parsed.slots.push(Slot {
            key: Some(Key {
                message: message.into(),
                request: request.map(Into::into),
            }),
            model,
            tokens: entry.tokens,
        });
        let head = self.index.heads.insert(hash, at);
        self.index.next.push(head.unwrap_or(NONE));
        Some(())
    }

    /// A record with no message id never deduplicates: the ones of one model
    /// fold into one slot, at the first one's place.
    fn admit_unkeyed(&mut self, entry: &Entry, known: Option<u32>) -> Option<()> {
        if let Some(model) = known
            && let Some(at) = self.unkeyed.get(&model).copied()
        {
            let slot = self.parsed.slots.get_mut(at)?;
            slot.tokens = slot.tokens.saturating_add(entry.tokens);
            return Some(());
        }
        let at = self.next_slot()?;
        let place = usize::try_from(at).ok()?;
        let cost = SLOT_OVERHEAD + known.map_or_else(|| model_cost(&entry.model), |_| 0);
        if !self.retained.take(cost) {
            return None;
        }
        let model = known.unwrap_or_else(|| self.publish_model(&entry.model));
        self.parsed.slots.push(Slot {
            key: None,
            model,
            tokens: entry.tokens,
        });
        self.index.next.push(NONE);
        self.unkeyed.insert(model, place);
        Some(())
    }

    /// The place the next slot takes, or `None` when the list is full.
    fn next_slot(&self) -> Option<u32> {
        u32::try_from(self.parsed.slots.len())
            .ok()
            .filter(|at| *at != NONE)
    }

    /// The place of `name` in the model list: the one it has, or a new one
    /// whose cost is taken first.
    fn model_for(&mut self, name: &str, known: Option<u32>) -> Option<u32> {
        if let Some(at) = known {
            return Some(at);
        }
        if !self.retained.take(model_cost(name)) {
            return None;
        }
        Some(self.publish_model(name))
    }

    /// Add `name`, whose cost is already taken.
    fn publish_model(&mut self, name: &str) -> u32 {
        let at = u32::try_from(self.parsed.models.len()).unwrap_or(NONE);
        self.parsed.models.push(name.into());
        self.models.insert(name.into(), at);
        at
    }
}

/// One record of the combined view a reduction walks.
struct Merged<'a> {
    key: Option<&'a Key>,
    model: &'a str,
    tokens: Tokens,
    next: u32,
}

/// How many sidechain records [`reduce`] leaves out because the parent could
/// not rule them out as replays: a parent that dropped a record lost that
/// record's message id, so no sidechain record with an id can be proven new.
/// Zero whenever the parent kept every record.
#[must_use]
pub fn unproven_replays(parent: &Parsed, sidechains: &[Parsed]) -> u64 {
    if parent.dropped == 0 {
        return 0;
    }
    let keyed = sidechains
        .iter()
        .flat_map(|parsed| &parsed.slots)
        .filter(|slot| slot.key.is_some())
        .count();
    u64::try_from(keyed).unwrap_or(u64::MAX)
}

/// Reduce a parent transcript and its sidechains, skipping parent-message
/// replays. When the parent dropped records its replay proof is incomplete, so
/// the sidechain records that carry a message id are left out and counted by
/// [`unproven_replays`]; the parent's own usage always stays.
#[must_use]
pub fn reduce(parent: &Parsed, sidechains: &[Parsed]) -> Vec<ModelUsage> {
    let replays_provable = parent.dropped == 0;
    let parent_ids = parent
        .slots
        .iter()
        .filter_map(|slot| slot.key.as_ref().map(|key| &*key.message))
        .collect::<HashSet<_>>();
    let hasher = RandomState::new();
    let mut heads: HashMap<u64, u32> = HashMap::new();
    let mut combined: Vec<Merged<'_>> = Vec::new();
    for (from_parent, parsed) in
        std::iter::once((true, parent)).chain(sidechains.iter().map(|parsed| (false, parsed)))
    {
        for slot in &parsed.slots {
            let Some(model) = parsed
                .models
                .get(usize::try_from(slot.model).unwrap_or(usize::MAX))
            else {
                continue;
            };
            let Some(key) = slot.key.as_ref() else {
                combined.push(Merged {
                    key: None,
                    model,
                    tokens: slot.tokens,
                    next: NONE,
                });
                continue;
            };
            if !from_parent && (!replays_provable || parent_ids.contains(&*key.message)) {
                continue;
            }
            let hash = hasher.hash_one((&*key.message, key.request.as_deref()));
            let mut found = None;
            let mut at = heads.get(&hash).copied().unwrap_or(NONE);
            while at != NONE {
                let Some(candidate) = usize::try_from(at).ok().and_then(|i| combined.get(i)) else {
                    break;
                };
                if candidate.key == Some(key) {
                    found = usize::try_from(at).ok();
                    break;
                }
                at = candidate.next;
            }
            if let Some(at) = found {
                if let Some(held) = combined.get_mut(at)
                    && slot.tokens.total() > held.tokens.total()
                {
                    held.model = model;
                    held.tokens = slot.tokens;
                }
                continue;
            }
            let Ok(at) = u32::try_from(combined.len()) else {
                continue;
            };
            combined.push(Merged {
                key: Some(key),
                model,
                tokens: slot.tokens,
                next: heads.insert(hash, at).unwrap_or(NONE),
            });
        }
    }
    let mut models: Vec<ModelUsage> = Vec::new();
    let mut model_indices: HashMap<&str, usize> = HashMap::new();
    for entry in &combined {
        if let Some(index) = model_indices.get(entry.model).copied()
            && let Some(usage) = models.get_mut(index)
        {
            usage.tokens = usage.tokens.saturating_add(entry.tokens);
        } else {
            model_indices.insert(entry.model, models.len());
            models.push(ModelUsage {
                model: entry.model.to_owned(),
                tokens: entry.tokens,
            });
        }
    }
    models
}

/// Only the first main-thread request matters at startup. Never add the
/// repeated usage of its other response blocks or a later request.
pub(crate) fn first_input(prefix: &[u8]) -> Option<u64> {
    for line in prefix.split_inclusive(|byte| *byte == b'\n') {
        let row = json::parse(std::str::from_utf8(line.strip_suffix(b"\n")?).ok()?).ok()?;
        if row.get_str("type") == Some("assistant")
            && row.get("isSidechain") != Some(&Value::Bool(true))
        {
            let Some(found) = entry(&row) else { continue };
            let tokens = found.tokens;
            return Some(
                tokens
                    .input
                    .saturating_add(tokens.cache_write)
                    .saturating_add(tokens.cache_read),
            );
        }
    }
    None
}

fn entry(value: &Value) -> Option<Entry> {
    if value.get_str("type") != Some("assistant") {
        return None;
    }
    let message = value.get("message")?;
    let model = message.get_str("model")?;
    if model == "<synthetic>" || !super::is_model_id(model) {
        return None;
    }
    let usage = message.get("usage")?;
    let cache_write = count(usage.get("cache_creation_input_tokens"));
    let creation = usage.get("cache_creation");
    let five = count(creation.and_then(|parts| parts.get("ephemeral_5m_input_tokens")));
    let hour = count(creation.and_then(|parts| parts.get("ephemeral_1h_input_tokens")));
    Some(Entry {
        message_id: message
            .get_str("id")
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
        request_id: value
            .get_str("requestId")
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
        model: model.to_owned(),
        tokens: Tokens {
            input: count(usage.get("input_tokens")),
            cache_write,
            cache_write_1h: hour.min(cache_write),
            estimated_write_price: five.checked_add(hour) != Some(cache_write),
            cache_read: count(usage.get("cache_read_input_tokens")),
            output: count(usage.get("output_tokens")),
        },
    })
}

pub(crate) fn count(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Num(number)) => u64::try_from(*number).unwrap_or(0),
        Some(Value::Raw(raw)) => raw.parse().unwrap_or(0),
        _ => 0,
    }
}

#[test]
fn first_input_skips_a_failed_request_and_counts_the_first_real_one_once() {
    let rows = concat!(
        r#"{"type":"assistant","message":{"model":"<synthetic>","usage":{}}}"#,
        "\n",
        r#"{"type":"assistant","message":{"model":"claude-opus-4-6","usage":{"input_tokens":3,"cache_creation_input_tokens":18000,"cache_read_input_tokens":12500}}}"#,
        "\n"
    );
    assert_eq!(first_input(rows.as_bytes()), Some(30_503));
}

#[cfg(test)]
#[path = "claude_retained_spec.rs"]
mod retained_spec;
