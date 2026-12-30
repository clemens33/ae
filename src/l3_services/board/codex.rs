//! The Codex board reader: rollout JSONL bytes in, human rows out.
//!
//! PURE: no I/O, no env, no clock. A row is a `type == "response_item"` record
//! with `payload.type == "message"`, `payload.role == "user"`, and text joined
//! from the `input_text` parts of the `payload.content` array (`input_image`
//! parts skip); trimmed, empties dropped. Newline-terminated lines only.
//!
//! With `--assistant` the reply twin is read the same way:
//! `payload.role == "assistant"` joining `output_text` parts, one record one
//! row. `payload.type == "reasoning"`, `function_call`, `custom_tool_call` and
//! every `event_msg` twin (`item_completed`/`AgentMessage`, the old
//! `agent_message`) are never read, exactly as the user side ignores its twin;
//! an empty body drops silently and an unstamped record counts into the same
//! `missing_ts` coverage.
//!
//! Verified 2026-09-16 over 773 rollouts / 15,159 turns (shapes only): `content`
//! always a list, timestamp top-level ISO, old CLIs twin turns as
//! `event_msg`/`user_message` (type gate reads ONLY the `response_item`). The
//! project-doc turn carries a structured twin, `content_item_kinds` =
//! `agents_md.instructions`; the other five plumbing prefixes are LOSSY, the
//! keyset otherwise UNIFORM. `<user_instructions>` unobserved, NOT filtered;
//! image-led turns KEPT (prose follows the refs); ae turns filter via
//! `is_ae_turn` on line 1.

use super::{Binding, Feed, LineBody, Splitter, Streamed};
use crate::board::{Coverage, Role, Row};
use crate::tool::ToolKind;

/// Read one Codex rollout from whole bytes: one feed through the ONE
/// splitter, then read the stream. A thin wrapper, so the fuzz target covers
/// the code the door runs.
#[must_use]
pub fn read(bytes: &[u8], actor: &str, file: &str, source: ToolKind) -> (Vec<Row>, Vec<Coverage>) {
    let mut splitter = Splitter::new();
    splitter.feed(bytes);
    read_stream(&splitter.finish(), actor, file, source)
}

/// Read one streamed Codex rollout: the door's lines in, human rows out.
#[must_use]
pub fn read_stream(
    streamed: &Streamed,
    actor: &str,
    file: &str,
    source: ToolKind,
) -> (Vec<Row>, Vec<Coverage>) {
    read_fed(
        &mut |each| streamed.replay(each),
        &streamed.binding,
        actor,
        file,
        source,
    )
}

/// [`read_stream`] as the door hands the lines over: each line lent once,
/// in file order, then the stream's ending.
#[must_use]
pub fn read_fed(
    feed: Feed<'_>,
    binding: &Binding,
    actor: &str,
    file: &str,
    source: ToolKind,
) -> (Vec<Row>, Vec<Coverage>) {
    let mut sink = Sink {
        actor,
        file,
        source,
        assistant: binding.assistant,
        windowed: binding.windowed,
        rows: Vec::new(),
        coverage: Vec::new(),
        missing_ts: 0,
    };
    let ending = feed(&mut |line| {
        match &line.body {
            LineBody::Full(bytes) => sink.push_line(bytes, line.offset),
            // Too long to be a record: it may have been a user turn.
            LineBody::Overlong(_) => sink.unkept(line.offset),
        }
    });
    if let Some(overlong) = ending.overlong_coverage(actor) {
        sink.coverage.push(overlong);
    }
    if ending.torn {
        sink.cover("torn last record");
    }
    if sink.missing_ts > 0 {
        let noun = if sink.missing_ts == 1 {
            "record"
        } else {
            "records"
        };
        sink.cover(&format!("{} {noun} without a timestamp", sink.missing_ts));
    }
    (sink.rows, sink.coverage)
}

/// One file's in-progress read.
struct Sink<'a> {
    actor: &'a str,
    file: &'a str,
    source: ToolKind,
    /// `--assistant`: the reply path is live. Off, an assistant record is
    /// classified and dropped exactly as before the flag existed.
    assistant: bool,
    /// `Replies::ToHuman`: a user turn the read does not keep leaves a
    /// [`Role::Boundary`], so the window of replies to a human line can close.
    windowed: bool,
    rows: Vec<Row>,
    coverage: Vec<Coverage>,
    missing_ts: u64,
}

impl Sink<'_> {
    fn cover(&mut self, reason: &str) {
        self.coverage.push(Coverage {
            actor: self.actor.to_owned(),
            reason: reason.to_owned(),
        });
    }

    /// Attempt one newline-terminated `Full` line at byte `offset`: the loop
    /// hands `Overlong` lines to `unkept`, so no cap check lives in this
    /// function.
    fn push_line(&mut self, line: &[u8], offset: u64) {
        // Not UTF-8 or not JSON is not a record — skipped silently, though a
        // windowed read marks it: it may have been a user turn.
        let Ok(text) = str::from_utf8(line) else {
            self.unkept(offset);
            return;
        };
        let Ok(value) = crate::json::parse(text) else {
            self.unkept(offset);
            return;
        };
        match value.get_str("type") {
            Some("response_item") => {}
            Some(_) => return,
            None => {
                self.unkept(offset);
                return;
            }
        }
        let Some(payload) = value.get("payload") else {
            self.unkept(offset);
            return;
        };
        match payload.get_str("type") {
            Some("message") => {}
            Some(_) => return,
            None => {
                self.unkept(offset);
                return;
            }
        }
        match payload.get_str("role") {
            Some("user") => {
                let before = self.rows.len();
                self.push_human(&value, payload, offset);
                if self.rows.len() == before {
                    self.unkept(offset);
                }
            }
            Some("assistant") if self.assistant => self.push_assistant(&value, payload, offset),
            None => self.unkept(offset),
            _ => {}
        }
    }

    /// A read for the replies to the human marks a user turn it does not keep,
    /// so the window closes there; every other read leaves no trace.
    fn unkept(&mut self, offset: u64) {
        if self.windowed {
            super::close_window(&mut self.rows, self.actor, self.file, self.source, offset);
        }
    }

    /// One `role == "user"` message: the human path, markers and plumbing
    /// filtered, empties dropped.
    fn push_human(
        &mut self,
        value: &crate::json::Value,
        payload: &crate::json::Value,
        offset: u64,
    ) {
        let Some(crate::json::Value::Arr(parts)) = payload.get("content") else {
            // Unobserved shape: fail silent, never guess.
            return;
        };
        let mut joined = String::new();
        for part in parts {
            if part.get_str("type") == Some("input_text")
                && let Some(text) = part.get_str("text")
            {
                joined.push_str(text);
            }
        }
        let first = joined.lines().next().unwrap_or_default();
        if super::drop_marker(first) {
            return;
        }
        if is_plumbing(payload, first) {
            return;
        }
        let Some(ts) = value
            .get_str("timestamp")
            .and_then(crate::time::Timestamp::parse_micros)
        else {
            self.missing_ts += 1;
            return;
        };
        let body = joined.trim().to_owned();
        if body.is_empty() {
            return;
        }
        self.rows.push(Row {
            ts,
            actor: self.actor.to_owned(),
            role: Role::Human,
            body,
            source: self.source,
            file: self.file.to_owned(),
            offset,
            generation: 0,
        });
    }

    /// One `role == "assistant"` message with `--assistant` on: join the
    /// `output_text` parts in order, one record one row. Reasoning, calls and
    /// every `event_msg` twin are never read, and the reply path classifies no
    /// markers — a model may legitimately quote one.
    fn push_assistant(
        &mut self,
        value: &crate::json::Value,
        payload: &crate::json::Value,
        offset: u64,
    ) {
        let Some(crate::json::Value::Arr(parts)) = payload.get("content") else {
            // Unobserved shape: fail silent, never guess.
            return;
        };
        let mut joined = String::new();
        for part in parts {
            if part.get_str("type") == Some("output_text")
                && let Some(text) = part.get_str("text")
            {
                joined.push_str(text);
            }
        }
        let Some(ts) = value
            .get_str("timestamp")
            .and_then(crate::time::Timestamp::parse_micros)
        else {
            self.missing_ts += 1;
            return;
        };
        let body = joined.trim();
        if body.is_empty() {
            return;
        }
        self.rows.push(Row {
            ts,
            actor: self.actor.to_owned(),
            role: Role::Assistant,
            body: body.to_owned(),
            source: self.source,
            file: self.file.to_owned(),
            offset,
            generation: 0,
        });
    }
}

/// Codex's own harness turns. The project-doc turn drops on its structured
/// twin first — `content_item_kinds` naming `agents_md.instructions` — exact
/// even where the doc's opening line varies, while an explicit `user.text`
/// claim keeps a human who quotes its prefix. The `# AGENTS.md instructions`
/// prefix itself remains the fallback where metadata is absent — LOSSY there,
/// as the other five are throughout. `<codex_internal_context` ends before
/// `>`: its opener carries a `source="…"` attribute.
fn is_plumbing(payload: &crate::json::Value, first: &str) -> bool {
    const DOC_PREFIX: &str = "# AGENTS.md instructions";
    const LOSSY: [&str; 5] = [
        "<environment_context>",
        "<user_shell_command>",
        "<recommended_plugins>",
        "<turn_aborted>",
        "<codex_internal_context",
    ];
    let kinds = payload
        .get("internal_chat_message_metadata_passthrough")
        .and_then(|meta| meta.get("content_item_kinds"));
    let named = |wanted: &str| match kinds {
        Some(crate::json::Value::Arr(items)) => {
            items.iter().any(|item| item.as_str() == Some(wanted))
        }
        _ => false,
    };
    if named("agents_md.instructions") {
        return true;
    }
    if first.starts_with(DOC_PREFIX) {
        return !named("user.text");
    }
    LOSSY.iter().any(|prefix| first.starts_with(prefix))
}

/// What a rollout's lines after a cursor say about one framed ask typed into
/// the composer: the steer receipt. Read from the RAW typed records, before
/// any `is_ae_turn` or plumbing filter, so an ae ask is a record like any
/// other. Only a `response_item` user message can be the ask: every
/// `event_msg` twin, an assistant quote and a tool call are never read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Receipt {
    /// Exactly one typed user record is the ask, byte for byte.
    Exact {
        /// Byte offset of the record's line in the rollout.
        offset: u64,
        /// The turn Codex filed the record under.
        turn_id: String,
    },
    /// No record is the ask and no typed user record holds its id.
    Absent,
    /// The last line has no newline yet: it may still become the ask, so
    /// the caller reads again inside its bound.
    Torn,
    /// A record may be the ask and cannot be proven to be: never `Sent`.
    Doubt(&'static str),
}

/// The receipt for the ask `payload`, request id `id`, over the lines `feed`
/// hands over: the lines after the caller's cursor, nothing before it.
///
/// The ask is a `response_item` whose payload is a `message` with role
/// `user`, exactly one `input_text` part equal to `payload` byte for byte,
/// `content_item_kinds` `["user.text"]`, one `content_item_metadata` entry
/// with provenance `user`, and a turn id — the shape measured on codex-cli
/// 0.177.4 (tests/fixtures/codex-composer/README.md). A typed user record
/// that holds `id` in any other shape, a line that is not UTF-8 JSON, a line
/// past the cap, a record that repeats a key this read takes and a second exact
/// record are doubts: each could be the ask, and none proves it. A `payload`
/// whose REQUEST line does not name `id` is a doubt before any line is read.
#[must_use]
pub fn user_receipt(feed: Feed<'_>, payload: &str, id: &str) -> Receipt {
    // The ask names its own id on its REQUEST line: a payload and an id that
    // disagree prove nothing, whatever the rollout holds.
    let names = payload
        .split('\n')
        .nth(1)
        .is_some_and(|line| line.starts_with(&format!("REQUEST {id} ")));
    if id.is_empty() || !names {
        return Receipt::Doubt("the ask does not name its request id");
    }
    let mut exact: Vec<(u64, String)> = Vec::new();
    let mut doubt: Option<&'static str> = None;
    let ending = feed(&mut |line| {
        if doubt.is_some() {
            return;
        }
        let LineBody::Full(bytes) = &line.body else {
            doubt = Some("a record after the cursor is past the 1 MiB cap");
            return;
        };
        match typed_record(bytes, payload, id) {
            Typed::Other => {}
            Typed::Ask(turn_id) => {
                if exact.len() < 2 {
                    exact.push((line.offset, turn_id));
                }
            }
            Typed::Doubt(why) => doubt = Some(why),
        }
    });
    if let Some(why) = doubt {
        return Receipt::Doubt(why);
    }
    if exact.len() > 1 {
        return Receipt::Doubt("two records after the cursor are the ask");
    }
    if ending.torn {
        return Receipt::Torn;
    }
    match exact.pop() {
        Some((offset, turn_id)) => Receipt::Exact { offset, turn_id },
        None => Receipt::Absent,
    }
}

/// The conversation id a rollout's first line names: `payload.id` of its
/// `session_meta` record. `None` for any other line, and for one that
/// repeats a key this read takes: two readers could disagree on it.
#[must_use]
pub fn conversation_id(line: &[u8]) -> Option<String> {
    let value = crate::json::parse(str::from_utf8(line).ok()?).ok()?;
    if text_of(&value, "type").ok()? != Some("session_meta") {
        return None;
    }
    let payload = sole(&value, "payload").ok()??;
    text_of(payload, "id")
        .ok()?
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// Where a rollout's newest turn stands, read from its turn boundaries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnState {
    /// The newest boundary starts a root turn that has not ended: its id.
    Open(String),
    /// The newest boundary ends a turn, or the rollout has none yet.
    Closed,
    /// The newest boundary cannot be read, starts a child turn, or lies
    /// past the read: nothing about the turn is proven.
    Unknown,
}

/// One turn boundary Codex writes into a rollout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Boundary {
    /// `task_started` (`turn_started` on older CLIs): the turn's id, and
    /// whether it is a root turn (no parent).
    Started {
        /// The turn's id.
        turn_id: String,
        /// No parent turn.
        root: bool,
    },
    /// `task_complete` (`turn_complete`) or `turn_aborted`: the turn it
    /// names, `None` when it names none (a `null`, empty or missing
    /// `turn_id`; 0.177.4's `turn_aborted` writes `null`).
    Ended {
        /// The ended turn's id.
        turn_id: Option<String>,
    },
    /// A line that names a boundary and cannot be read as one.
    Unreadable,
}

/// The turn boundary `line` is, `None` for every other readable record. A
/// line that is not UTF-8 JSON may have been a boundary and is
/// [`Boundary::Unreadable`], as is a boundary that repeats a key this read
/// takes, names no turn, or names two different ones. Decoded, so a type
/// spelled with JSON escapes is the same type.
#[must_use]
pub fn turn_boundary(line: &[u8]) -> Option<Boundary> {
    let Ok(text) = str::from_utf8(line) else {
        return Some(Boundary::Unreadable);
    };
    let Ok(value) = crate::json::parse(text) else {
        return Some(Boundary::Unreadable);
    };
    boundary_of(&value).unwrap_or(Some(Boundary::Unreadable))
}

/// Whether `line` may be a turn boundary in any spelling: it names one of
/// the boundary types plainly, or holds a JSON escape that could spell one.
/// A line this says no to is no boundary, read or not.
#[must_use]
pub fn may_be_boundary(line: &[u8]) -> bool {
    const NEEDLES: [&[u8]; 6] = [
        b"task_started",
        b"turn_started",
        b"task_complete",
        b"turn_complete",
        b"turn_aborted",
        b"\\u",
    ];
    NEEDLES
        .iter()
        .any(|needle| line.windows(needle.len()).any(|window| window == *needle))
}

pub(super) fn boundary_of(value: &crate::json::Value) -> Result<Option<Boundary>, Repeated> {
    use crate::json::Value;
    if text_of(value, "type")? != Some("event_msg") {
        return Ok(None);
    }
    let Some(event) = sole(value, "payload")? else {
        return Ok(None);
    };
    match text_of(event, "type")? {
        Some("task_started" | "turn_started") => {}
        Some("task_complete" | "turn_complete" | "turn_aborted") => {
            let turn_id = text_of(event, "turn_id")?
                .filter(|turn| !turn.is_empty())
                .map(str::to_owned);
            return Ok(Some(Boundary::Ended { turn_id }));
        }
        _ => return Ok(None),
    }
    let Some(turn) = text_of(event, "turn_id")?.filter(|turn| !turn.is_empty()) else {
        return Ok(Some(Boundary::Unreadable));
    };
    // The measured 0.177.4 root turn: an attribution object naming the same
    // turn as its own root, with an explicit null parent. Anything less is
    // no proof of a root turn.
    let root = match sole(event, "turn_attribution")? {
        Some(attribution @ Value::Obj(_)) => {
            let attributed = text_of(attribution, "turn_id")?;
            if attributed.is_some_and(|attributed| attributed != turn) {
                return Ok(Some(Boundary::Unreadable));
            }
            attributed == Some(turn)
                && text_of(attribution, "root_turn_id")? == Some(turn)
                && matches!(sole(attribution, "parent_turn_id")?, Some(Value::Null))
        }
        _ => false,
    };
    Ok(Some(Boundary::Started {
        turn_id: turn.to_owned(),
        root,
    }))
}

/// What one line after the cursor is to the receipt.
enum Typed {
    /// Not a typed user record, or one that neither is the ask nor holds
    /// its id.
    Other,
    /// The ask, with its turn id.
    Ask(String),
    /// A line that could be the ask and is not provably it.
    Doubt(&'static str),
}

/// A key the receipt reads occurs twice in one object: `json::Value::get`
/// takes the first, another reader may take the last, so the record proves
/// nothing.
pub(super) struct Repeated;

fn typed_record(bytes: &[u8], payload: &str, id: &str) -> Typed {
    let Ok(text) = str::from_utf8(bytes) else {
        return Typed::Doubt("a record after the cursor is not UTF-8");
    };
    let Ok(value) = crate::json::parse(text) else {
        return Typed::Doubt("a record after the cursor is not JSON");
    };
    classify(&value, payload, id)
        .unwrap_or(Typed::Doubt("a record repeats a key the receipt reads"))
}

fn classify(value: &crate::json::Value, payload: &str, id: &str) -> Result<Typed, Repeated> {
    let kind = text_of(value, "type")?;
    let Some(message) = sole(value, "payload")? else {
        return Ok(Typed::Other);
    };
    if kind != Some("response_item")
        || text_of(message, "type")? != Some("message")
        || text_of(message, "role")? != Some("user")
    {
        return Ok(Typed::Other);
    }
    if is_ask(message, payload)? {
        let turn = match sole(message, "internal_chat_message_metadata_passthrough")? {
            Some(passthrough) => text_of(passthrough, "turn_id")?,
            None => None,
        };
        return Ok(match turn.filter(|turn| !turn.is_empty()) {
            Some(turn) => Typed::Ask(turn.to_owned()),
            None => Typed::Doubt("the ask's record names no turn"),
        });
    }
    if holds(value, id) {
        return Ok(Typed::Doubt(
            "a typed record holds the request id but is not the ask",
        ));
    }
    Ok(Typed::Other)
}

/// The measured shape of a typed ask: one `input_text` part equal to
/// `payload`, typed by the user and claimed as user text.
fn is_ask(message: &crate::json::Value, payload: &str) -> Result<bool, Repeated> {
    use crate::json::Value;
    let Some(Value::Arr(parts)) = sole(message, "content")? else {
        return Ok(false);
    };
    let [part] = parts.as_slice() else {
        return Ok(false);
    };
    if text_of(part, "type")? != Some("input_text") || text_of(part, "text")? != Some(payload) {
        return Ok(false);
    }
    let Some(passthrough) = sole(message, "internal_chat_message_metadata_passthrough")? else {
        return Ok(false);
    };
    let (Some(Value::Arr(kinds)), Some(Value::Arr(items))) = (
        sole(passthrough, "content_item_kinds")?,
        sole(passthrough, "content_item_metadata")?,
    ) else {
        return Ok(false);
    };
    let ([kind], [item]) = (kinds.as_slice(), items.as_slice()) else {
        return Ok(false);
    };
    let provenance = match sole(item, "provenance")? {
        Some(provenance) => text_of(provenance, "type")?,
        None => None,
    };
    Ok(kind.as_str() == Some("user.text") && provenance == Some("user"))
}

/// `value`'s field `key` when the object holds it at most once.
fn sole<'v>(
    value: &'v crate::json::Value,
    key: &str,
) -> Result<Option<&'v crate::json::Value>, Repeated> {
    let crate::json::Value::Obj(fields) = value else {
        return Ok(None);
    };
    let mut found = fields
        .iter()
        .filter(|(name, _)| name == key)
        .map(|(_, field)| field);
    let first = found.next();
    if found.next().is_some() {
        return Err(Repeated);
    }
    Ok(first)
}

/// Whether any key or string anywhere in `value` holds `id`, as decoded:
/// an id spelled with JSON escapes is the same id.
fn holds(value: &crate::json::Value, id: &str) -> bool {
    use crate::json::Value;
    match value {
        Value::Str(text) => text.contains(id),
        Value::Arr(items) => items.iter().any(|item| holds(item, id)),
        Value::Obj(fields) => fields
            .iter()
            .any(|(key, field)| key.contains(id) || holds(field, id)),
        _ => false,
    }
}

/// [`sole`] as a string.
fn text_of<'v>(value: &'v crate::json::Value, key: &str) -> Result<Option<&'v str>, Repeated> {
    Ok(sole(value, key)?.and_then(crate::json::Value::as_str))
}

/// Whether one rollout line is a developer message whose content text carries
/// `marker`. Codex writes the launch context it was started with as exactly
/// that record, before any turn. The same bytes also appear in a tool output
/// that printed another seat's context, in a compaction that replays it, and
/// in a pasted user turn, and none of those say whose rollout this is — so the
/// line is read as JSON and the shape decides, never the substring.
#[must_use]
pub fn developer_record_carries(line: &str, marker: &str) -> bool {
    if marker.is_empty() || !line.contains(marker) {
        return false;
    }
    let Ok(record) = crate::json::parse(line) else {
        return false;
    };
    carries(&record, marker)
}

pub(super) fn carries(record: &crate::json::Value, marker: &str) -> bool {
    if record.get_str("type") != Some("response_item") {
        return false;
    }
    let Some(payload) = record.get("payload") else {
        return false;
    };
    payload.get_str("type") == Some("message")
        && payload.get_str("role") == Some("developer")
        && matches!(
            payload.get("content"),
            Some(crate::json::Value::Arr(items))
                if items
                    .iter()
                    .any(|item| item.get_str("text").is_some_and(|text| text.contains(marker)))
        )
}

/// The client id of a completed user item in this conversation.
pub(super) fn landed<'a>(event: &'a crate::json::Value, thread: &str) -> Option<&'a str> {
    use crate::refresh_facts::{only, only_str};

    let payload = only(event, "payload")?;
    let item = only(payload, "item")?;
    if only_str(event, "type")? == "event_msg"
        && only_str(payload, "type")? == "item_completed"
        && only_str(payload, "thread_id")? == thread
        && only_str(item, "type")? == "UserMessage"
    {
        only_str(item, "client_id")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::read;

    const ACTOR: &str = "s:seat";
    const FILE: &str = "rollout.jsonl";
    const TS: &str = "2026-09-16T09:00:00.500Z";

    fn user(content: &str) -> String {
        format!(
            r#"{{"timestamp":"{TS}","type":"response_item","payload":{{"type":"message","role":"user","content":{content}}}}}"#
        )
    }

    fn part(text: &str) -> String {
        let escaped = text
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n");
        format!(r#"{{"type":"input_text","text":"{escaped}"}}"#)
    }

    fn user_with_kinds(content: &str, kinds: &str) -> String {
        format!(
            r#"{{"timestamp":"{TS}","type":"response_item","payload":{{"type":"message","role":"user","internal_chat_message_metadata_passthrough":{{"content_item_kinds":{kinds},"turn_id":"t"}},"content":{content}}}}}"#
        )
    }

    fn read_lines(lines: &[&str]) -> (Vec<crate::board::Row>, Vec<crate::board::Coverage>) {
        let mut bytes = lines.join("\n").into_bytes();
        bytes.push(b'\n');
        read(&bytes, ACTOR, FILE, crate::tool::ToolKind::Codex)
    }

    fn assistant(content: &str) -> String {
        format!(
            r#"{{"timestamp":"{TS}","type":"response_item","payload":{{"type":"message","role":"assistant","content":{content}}}}}"#
        )
    }

    fn output(text: &str) -> String {
        let escaped = text
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n");
        format!(r#"{{"type":"output_text","text":"{escaped}"}}"#)
    }

    /// Read these lines through the flag: the one-shot `read` stays the
    /// off-path, so the reply tests bind [`super::read_stream`] directly.
    fn read_lines_with(
        lines: &[&str],
        assistant: bool,
    ) -> (Vec<crate::board::Row>, Vec<crate::board::Coverage>) {
        let mut bytes = lines.join("\n").into_bytes();
        bytes.push(b'\n');
        let mut splitter = super::Splitter::new();
        splitter.feed(&bytes);
        super::read_stream(
            &splitter.finish().with_assistant(assistant),
            ACTOR,
            FILE,
            crate::tool::ToolKind::Codex,
        )
    }

    #[test]
    fn the_event_msg_twin_yields_one_row_at_the_response_item_offset() {
        let twin = r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"event_msg","payload":{"type":"user_message","message":"same words"}}"#;
        let item = user(&format!("[{}]", part("same words")));
        let (rows, coverage) = read_lines(&[twin, &item]);
        assert!(coverage.is_empty());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "same words");
        assert_eq!(rows[0].ts, 1_789_549_200_500_000);
        assert_eq!(rows[0].actor, ACTOR);
        assert_eq!(rows[0].file, FILE);
        assert_eq!(rows[0].offset, (twin.len() + 1) as u64);
    }

    #[test]
    fn non_human_and_unshaped_lines_stay_silent() {
        for line in [
            r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"input_text","text":"hi"}]}}"#.to_owned(),
            r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"response_item","payload":{"type":"reasoning"}}"#.to_owned(),
            r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"response_item","payload":{"type":"custom_tool_call"}}"#.to_owned(),
            user(r#""not a list""#),
        ] {
            let (rows, coverage) = read_lines(&[&line]);
            assert!(rows.is_empty() && coverage.is_empty(), "{line}");
        }
    }

    #[test]
    fn ae_markers_filter_on_line_one_only() {
        for marker in [
            "⟦ae:msg from lead⟧",
            "⟦ae:ctx⟧",
            "⟦ae:brief from lead⟧",
            "⟦ae:interrupt from lead⟧",
        ] {
            let (rows, _) =
                read_lines(&[&user(&format!("[{}]", part(&format!("{marker}\nhello"))))]);
            assert!(rows.is_empty(), "{marker} must filter");
        }
        let (rows, _) = read_lines(&[&user(&format!(
            "[{}]",
            part("human words\n⟦ae:msg from impostor⟧")
        ))]);
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn input_text_joins_images_skip_and_image_led_turns_keep_prose() {
        let line = user(&format!(
            r#"[{{"type":"input_image","detail":"auto","image_url":"x"}},{},{}]"#,
            part("hello "),
            part("world"),
        ));
        let (rows, _) = read_lines(&[&line]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "hello world");
        // Refs concatenate inline with the prose: dropping eats human words.
        let line = user(&format!(
            "[{},{}]",
            part("<image ref>"),
            part("describe this")
        ));
        let (rows, _) = read_lines(&[&line]);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].body.ends_with("describe this"));
    }

    #[test]
    fn overlong_lines_aggregate_to_one_coverage_row() {
        // Raw past-cap lines: the splitter trips before any parse is attempted.
        let bytes = format!(
            "{}\n{}\n",
            "x".repeat(1024 * 1024 + 1),
            "y".repeat(1024 * 1024 + 7)
        );
        let (rows, coverage) = read(bytes.as_bytes(), ACTOR, FILE, crate::tool::ToolKind::Codex);
        assert!(rows.is_empty());
        assert_eq!(coverage.len(), 1);
        assert_eq!(
            coverage[0].reason,
            format!(
                "2 lines exceed the 1 MiB cap (largest {} bytes)",
                1024 * 1024 + 7
            )
        );
    }

    #[test]
    fn lossy_prefixes_drop_even_a_human_collision() {
        for prefix in [
            "# AGENTS.md instructions",
            "<environment_context>",
            "<user_shell_command>",
            "<recommended_plugins>",
            "<turn_aborted>",
            "<codex_internal_context source=\"x\">",
        ] {
            let (rows, _) = read_lines(&[&user(&format!(
                "[{}]",
                part(&format!("{prefix} typed by a human"))
            ))]);
            assert!(rows.is_empty(), "{prefix} collides");
        }
    }

    #[test]
    fn the_project_doc_turn_filters_on_its_structured_kind() {
        // A doc turn drops even where its first line is not the prefix.
        let doc = user_with_kinds(
            &format!("[{}]", part("# AGENTS.md instructions\nmade-up doc text")),
            r#"["agents_md.instructions"]"#,
        );
        let (rows, _) = read_lines(&[&doc]);
        assert!(rows.is_empty());
        // A human turn quoting the prefix keeps its row: the kind decides.
        let quoted = user_with_kinds(
            &format!(
                "[{}]",
                part("# AGENTS.md instructions for /tmp/x\nquoted by a human")
            ),
            r#"["user.text"]"#,
        );
        let (rows, _) = read_lines(&[&quoted]);
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn environment_context_filters_only_as_a_first_line() {
        // Mid-body env context on a human line is a row: a human can quote it.
        let human = user(&format!(
            "[{}]",
            part("read this\n<environment_context>\nnot a harness turn")
        ));
        let (rows, _) = read_lines(&[&human]);
        assert_eq!(rows.len(), 1);
        // Inside the doc turn it drops with the doc, never on its own.
        let doc = user_with_kinds(
            &format!(
                "[{}]",
                part("# AGENTS.md instructions for /tmp/x\n<environment_context>")
            ),
            r#"["agents_md.instructions","environments.environment_context"]"#,
        );
        let (rows, _) = read_lines(&[&doc]);
        assert!(rows.is_empty());
    }

    #[test]
    fn torn_and_unstamped_records_earn_coverage_never_rows() {
        let good = user(&format!("[{}]", part("kept")));
        let bytes = format!("{good}\n{}", user(&format!("[{}]", part("torn"))));
        let (rows, coverage) = read(bytes.as_bytes(), ACTOR, FILE, crate::tool::ToolKind::Codex);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "kept");
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "torn last record");
        let bytes = format!(
            "{}\n{}\n{}\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"no ts"}]}}"#,
            user(&format!("[{}]", part("has ts"))),
            r#"{"timestamp":"not-a-time","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"bad ts"}]}}"#,
        );
        let (rows, coverage) = read(bytes.as_bytes(), ACTOR, FILE, crate::tool::ToolKind::Codex);
        assert_eq!(rows.len(), 1);
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "2 records without a timestamp");
    }

    #[test]
    fn an_assistant_output_text_part_is_one_row_only_with_the_flag() {
        let human = user(&format!("[{}]", part("human words")));
        let reply = assistant(&format!("[{}]", output("synthetic reply")));
        let (rows, coverage) = read_lines_with(&[&human, &reply], false);
        assert_eq!(
            (rows, coverage),
            read_lines_with(&[&human], false),
            "flag off changes no row, no coverage"
        );
        let (rows, coverage) = read_lines_with(&[&human, &reply], true);
        assert!(coverage.is_empty());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].role, crate::board::Role::Assistant);
        assert_eq!(rows[1].body, "synthetic reply");
        assert_eq!(rows[1].ts, 1_789_549_200_500_000);
        assert_eq!(
            (
                rows[1].actor.as_str(),
                rows[1].file.as_str(),
                rows[1].offset
            ),
            (ACTOR, FILE, human.len() as u64 + 1)
        );
    }

    #[test]
    fn an_assistant_multipart_message_joins_output_text_parts_only() {
        let line = assistant(&format!(
            r#"[{},{{"type":"input_text","text":"never"}},{}]"#,
            output("first "),
            output("second"),
        ));
        let (rows, _) = read_lines_with(&[&line], true);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "first second");
    }

    #[test]
    fn records_that_are_not_a_stamped_text_message_never_become_rows() {
        let silent = [
            r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"response_item","payload":{"type":"reasoning","summary":[]}}"#.to_owned(),
            r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"response_item","payload":{"type":"function_call","name":"x"}}"#.to_owned(),
            r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"response_item","payload":{"type":"custom_tool_call","name":"x"}}"#.to_owned(),
        ];
        for line in silent {
            let (rows, coverage) = read_lines_with(&[&line], true);
            assert!(rows.is_empty() && coverage.is_empty(), "{line}");
        }
        // The current CLI's twin and the old one alike: the response_item is
        // the only assistant record that may become a row.
        for twin in [
            r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","text":"same words"}}}"#,
            r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"event_msg","payload":{"type":"agent_message","message":"same words"}}"#,
        ] {
            let item = assistant(&format!("[{}]", output("same words")));
            let (rows, _) = read_lines_with(&[twin, &item], true);
            assert_eq!(rows.len(), 1, "one row, at the response_item: {twin}");
            assert_eq!(rows[0].offset, (twin.len() + 1) as u64);
        }
        // An empty body drops silently; only the unstamped record covers.
        let empty = assistant(&format!("[{}]", output("   ")));
        let unstamped = r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"no ts"}]}}"#;
        let (rows, coverage) = read_lines_with(&[&empty, unstamped], true);
        assert!(rows.is_empty());
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "1 record without a timestamp");
    }

    /// One windowed read of these lines, run through the window.
    fn replies_to_human(lines: &[&str]) -> Vec<String> {
        let mut bytes = lines.join("\n").into_bytes();
        bytes.push(b'\n');
        replies_to_human_bytes(&bytes)
    }

    fn replies_to_human_bytes(bytes: &[u8]) -> Vec<String> {
        let (rows, _) = windowed_rows(bytes);
        crate::board::window_labels(rows)
    }

    fn windowed_rows(bytes: &[u8]) -> (Vec<crate::board::Row>, Vec<crate::board::Coverage>) {
        let mut splitter = super::Splitter::new();
        splitter.feed(bytes);
        let streamed = splitter
            .finish()
            .with_replies(crate::board::Replies::ToHuman);
        super::read_stream(&streamed, ACTOR, FILE, crate::tool::ToolKind::Codex)
    }

    fn typed(text: &str) -> String {
        user(&format!("[{}]", part(text)))
    }

    fn said(text: &str) -> String {
        assistant(&format!("[{}]", output(text)))
    }

    /// A response item that is no message: `kind` names its payload type.
    fn item(kind: &str) -> String {
        format!(
            r#"{{"timestamp":"{TS}","type":"response_item","payload":{{"type":"{kind}","summary":[]}}}}"#
        )
    }

    #[test]
    fn a_reply_shows_only_while_the_last_user_turn_is_a_human_line() {
        let lines = [
            typed("typed"),
            said("one"),
            typed("⟦ae:msg from lead⟧\nping"),
            said("to the agent"),
            typed("typed again"),
            said("two"),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(
            replies_to_human(&lines),
            ["H:typed", "A:one", "H:typed again", "A:two"]
        );
    }

    #[test]
    fn reasoning_calls_events_and_developer_text_are_no_turns() {
        let developer = r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"response_item","payload":{"type":"message","role":"developer","content":[]}}"#;
        let event = r#"{"timestamp":"2026-09-16T09:00:00.500Z","type":"event_msg","payload":{"type":"user_message","message":"echo"}}"#;
        let lines = [
            typed("typed"),
            item("reasoning"),
            item("function_call"),
            item("function_call_output"),
            developer.to_owned(),
            event.to_owned(),
            said("done"),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(replies_to_human(&lines), ["H:typed", "A:done"]);
    }

    #[test]
    fn every_user_message_the_human_path_drops_closes_the_window() {
        for dropped in [
            typed("<environment_context>cwd</environment_context>"),
            typed("# AGENTS.md instructions for /work"),
            typed("⟦ae:ctx⟧\nsetup"),
            user("[]"),
            user("7"),
            user(&format!("[{}]", r#"{"type":"input_image"}"#)),
            format!(
                r#"{{"type":"response_item","payload":{{"type":"message","role":"user","content":[{}]}}}}"#,
                part("no stamp")
            ),
        ] {
            let lines = [
                typed("typed"),
                said("kept"),
                dropped.clone(),
                said("dropped"),
            ];
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_eq!(replies_to_human(&lines), ["H:typed", "A:kept"], "{dropped}");
        }
    }

    #[test]
    fn a_record_that_cannot_be_classified_closes_the_window_once() {
        let mut bytes = Vec::new();
        for piece in [
            typed("typed"),
            said("kept"),
            "not json".to_owned(),
            r#"{"payload":{}}"#.to_owned(),
            r#"{"type":"response_item"}"#.to_owned(),
            r#"{"type":"response_item","payload":{"role":"user"}}"#.to_owned(),
            r#"{"type":"response_item","payload":{"type":"message"}}"#.to_owned(),
        ] {
            bytes.extend_from_slice(piece.as_bytes());
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(b"\xff\xfe broken\n");
        bytes.extend_from_slice(&vec![b'x'; crate::board::LINE_CAP + 1]);
        bytes.push(b'\n');
        bytes.extend_from_slice(said("dropped").as_bytes());
        bytes.push(b'\n');
        assert_eq!(replies_to_human_bytes(&bytes), ["H:typed", "A:kept"]);
        let (rows, _) = windowed_rows(&bytes);
        let boundaries = rows
            .iter()
            .filter(|row| row.role == crate::board::Role::Boundary)
            .count();
        assert_eq!(boundaries, 1, "unreadable records in a row cost one row");
    }

    #[test]
    fn off_and_all_reads_carry_no_boundary_and_keep_their_rows() {
        let lines = [
            typed("typed"),
            typed("⟦ae:msg from lead⟧\nping"),
            said("reply"),
            "not json".to_owned(),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let (all, _) = read_lines_with(&lines, true);
        let bodies: Vec<&str> = all.iter().map(|row| row.body.as_str()).collect();
        assert_eq!(bodies, ["typed", "reply"], "--all keeps today's rows");
        let (off, _) = read_lines_with(&lines, false);
        assert_eq!(off.len(), 1);
        for rows in [&all, &off] {
            assert!(
                rows.iter()
                    .all(|row| row.role != crate::board::Role::Boundary)
            );
        }
    }

    #[test]
    fn each_record_the_reader_cannot_classify_closes_the_window_by_itself() {
        let record = |payload: &str| {
            format!(r#"{{"timestamp":"{TS}","type":"response_item","payload":{payload}}}"#)
        };
        let shapes = [
            r#"{"timestamp":"2026-09-16T09:00:00.500Z"}"#.to_owned(),
            r#"{"type":7}"#.to_owned(),
            format!(r#"{{"timestamp":"{TS}","type":"response_item"}}"#),
            record("{}"),
            record(r#"{"type":"message"}"#),
            record(r#"{"type":"message","role":7}"#),
            record(r#"{"type":"message","role":null}"#),
        ];
        for shape in shapes {
            let lines = [typed("typed"), said("kept"), shape.clone(), said("dropped")];
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_eq!(replies_to_human(&lines), ["H:typed", "A:kept"], "{shape}");
            let (all, _) = read_lines_with(&lines, true);
            let bodies: Vec<&str> = all.iter().map(|row| row.body.as_str()).collect();
            assert_eq!(bodies, ["typed", "kept", "dropped"], "--all skips {shape}");
            assert!(
                all.iter()
                    .all(|row| row.role != crate::board::Role::Boundary)
            );
        }
    }

    // The steer receipt over the rollouts measured on codex-cli 0.177.4
    // (tests/fixtures/codex-composer/README.md): each cursor is the
    // before-Enter offset the README records; each expected row offset and
    // turn id was read off the fixture by an independent script, and the
    // turn is the last task_started before the row.
    const STEER: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-steer-rollout-0.177.4.jsonl");
    const STEER_EXEC: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-steer-exec-rollout-0.177.4.jsonl"
    );
    const IDLE_SUBMIT: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-idle-submit-rollout-0.177.4.jsonl"
    );
    const STEER_PERSISTENT: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-steer-persistent-rollout-0.177.4.jsonl"
    );
    const PAYLOAD: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-steer-payload-0.177.4.txt");
    const ASK_ID: &str = "ae-20261214T210000Z-0badc0de";
    const STEER_CURSOR: u64 = 12_119;
    const STEER_ROW: u64 = 12_438;
    const STEER_TURN: &str = "01a27634-54b5-7c40-865c-66a49d85ca61";

    fn receipt_of(bytes: &[u8], cursor: u64) -> super::Receipt {
        let mut splitter = super::Splitter::at(cursor);
        splitter.feed(&bytes[usize::try_from(cursor).expect("cursor fits")..]);
        let streamed = splitter.finish();
        super::user_receipt(&mut |each| streamed.replay(each), PAYLOAD, ASK_ID)
    }

    /// The steer fixture's lines from its cursor on, the receipt row first
    /// among those holding the request id.
    fn steer_tail() -> Vec<String> {
        let cursor = usize::try_from(STEER_CURSOR).expect("cursor fits");
        STEER[cursor..].lines().map(str::to_owned).collect()
    }

    fn receipt_row(tail: &[String]) -> usize {
        tail.iter()
            .position(|line| line.contains(ASK_ID))
            .expect("SETUP: the steer tail holds the ask")
    }

    fn stream(lines: &[String]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for line in lines {
            bytes.extend_from_slice(line.as_bytes());
            bytes.push(b'\n');
        }
        bytes
    }

    fn receipt_of_lines(lines: &[String]) -> super::Receipt {
        receipt_of(&stream(lines), 0)
    }

    /// The steer tail with its receipt row replaced by what `edit` makes of it.
    fn with_row(edit: impl FnOnce(&str) -> String) -> Vec<String> {
        let mut tail = steer_tail();
        let at = receipt_row(&tail);
        let edited = edit(&tail[at]);
        assert_ne!(edited, tail[at], "SETUP: the edit changed nothing");
        tail[at] = edited;
        tail
    }

    #[test]
    fn the_measured_steers_and_the_idle_submit_are_exact_receipts() {
        let cases = [
            ("steer", STEER, STEER_CURSOR, STEER_ROW, STEER_TURN),
            (
                "exec",
                STEER_EXEC,
                13_447,
                14_666,
                "01a27636-302c-7493-9e83-552add4103e8",
            ),
            (
                "persistent",
                STEER_PERSISTENT,
                13_705,
                14_024,
                "01a2764e-912d-79a2-8eee-4bc378060897",
            ),
            (
                "idle",
                IDLE_SUBMIT,
                12_117,
                18_414,
                "01a27636-cbf8-7122-b7a4-a7faa287ab6e",
            ),
        ];
        for (name, rollout, cursor, row, turn) in cases {
            assert_eq!(
                receipt_of(rollout.as_bytes(), cursor),
                super::Receipt::Exact {
                    offset: row,
                    turn_id: turn.to_owned(),
                },
                "{name}"
            );
        }
    }

    #[test]
    fn a_row_before_the_cursor_is_never_the_receipt() {
        let tail = steer_tail();
        let at = receipt_row(&tail);
        let after: u64 = tail[..=at].iter().map(|line| line.len() as u64 + 1).sum();
        assert_eq!(
            receipt_of(STEER.as_bytes(), STEER_CURSOR + after),
            super::Receipt::Absent
        );
    }

    #[test]
    fn the_item_completed_twin_and_an_assistant_quote_are_not_the_ask() {
        let mut twin_only = steer_tail();
        let at = receipt_row(&twin_only);
        let row = twin_only.remove(at);
        assert!(
            twin_only
                .iter()
                .any(|line| line.contains(ASK_ID) && line.contains("item_completed")),
            "SETUP: the twin holds the id"
        );
        assert_eq!(receipt_of_lines(&twin_only), super::Receipt::Absent);
        let mut quoted = twin_only;
        quoted.insert(
            at,
            row.replacen(r#""role":"user""#, r#""role":"assistant""#, 1),
        );
        assert_eq!(receipt_of_lines(&quoted), super::Receipt::Absent);
    }

    #[test]
    fn an_unrelated_typed_row_is_absent_not_doubt() {
        let tail = with_row(|_| {
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hello"}]}}"#
                .to_owned()
        });
        assert_eq!(receipt_of_lines(&tail), super::Receipt::Absent);
    }

    #[test]
    fn a_typed_row_that_holds_the_id_in_any_other_shape_is_a_doubt() {
        let doubt = super::Receipt::Doubt("a typed record holds the request id but is not the ask");
        let edits: [(&str, &str, &str); 6] = [
            ("prefix", r#""text":"⟦ae:"#, r#""text":"x⟦ae:"#),
            ("suffix", r#""}],"internal_chat"#, r#" "}],"internal_chat"#),
            (
                "extra part",
                r#""content":[{"type":"input_text""#,
                r#""content":[{"type":"input_image","image_url":"x"},{"type":"input_text""#,
            ),
            ("kinds", r#"["user.text"]"#, r#"["user.image"]"#),
            (
                "provenance",
                r#""provenance":{"type":"user"}"#,
                r#""provenance":{"type":"harness"}"#,
            ),
            (
                "output part",
                r#"[{"type":"input_text""#,
                r#"[{"type":"output_text""#,
            ),
        ];
        for (name, from, to) in edits {
            let tail = with_row(|row| row.replacen(from, to, 1));
            assert_eq!(receipt_of_lines(&tail), doubt, "{name}");
        }
    }

    #[test]
    fn the_ask_without_a_turn_is_a_doubt() {
        let tail = with_row(|row| row.replacen(&format!(r#""turn_id":"{STEER_TURN}","#), "", 1));
        assert_eq!(
            receipt_of_lines(&tail),
            super::Receipt::Doubt("the ask's record names no turn")
        );
    }

    #[test]
    fn two_exact_rows_are_a_doubt_even_with_a_torn_tail() {
        let mut tail = steer_tail();
        let at = receipt_row(&tail);
        tail.insert(at + 1, tail[at].clone());
        let two = super::Receipt::Doubt("two records after the cursor are the ask");
        assert_eq!(receipt_of_lines(&tail), two);
        let mut torn = stream(&tail);
        torn.extend_from_slice(br#"{"type":"event_msg""#);
        assert_eq!(receipt_of(&torn, 0), two);
    }

    #[test]
    fn a_torn_tail_is_read_again_even_after_an_exact_row() {
        let tail = steer_tail();
        let at = receipt_row(&tail);
        let mut bytes = stream(&tail[..=at]);
        bytes.extend_from_slice(&tail[at + 1].as_bytes()[..10]);
        assert_eq!(receipt_of(&bytes, 0), super::Receipt::Torn);
        let mut cut = stream(&tail[..at]);
        cut.extend_from_slice(&tail[at].as_bytes()[..tail[at].len() / 2]);
        assert_eq!(receipt_of(&cut, 0), super::Receipt::Torn);
    }

    #[test]
    fn an_unreadable_or_overlong_line_after_the_cursor_is_a_doubt() {
        let cases: [(&str, Vec<u8>, &str); 3] = [
            (
                "not json",
                b"{\"type\":".to_vec(),
                "a record after the cursor is not JSON",
            ),
            (
                "not utf-8",
                vec![b'{', 0xff, b'}'],
                "a record after the cursor is not UTF-8",
            ),
            (
                "overlong",
                vec![b'x'; super::super::LINE_CAP + 1],
                "a record after the cursor is past the 1 MiB cap",
            ),
        ];
        for (name, line, why) in cases {
            let mut bytes = stream(&steer_tail());
            bytes.extend_from_slice(&line);
            bytes.push(b'\n');
            assert_eq!(receipt_of(&bytes, 0), super::Receipt::Doubt(why), "{name}");
        }
    }

    #[test]
    fn the_first_line_names_the_conversation() {
        let first = STEER.lines().next().expect("SETUP: a first line");
        assert_eq!(
            super::conversation_id(first.as_bytes()).as_deref(),
            Some("01a27634-5489-75f0-8411-b5b83a9edbad")
        );
        for other in [
            r#"{"type":"response_item","payload":{"id":"x"}}"#,
            r#"{"type":"session_meta","payload":{"id":""}}"#,
            r#"{"type":"session_meta","payload":{}}"#,
            "not json",
        ] {
            assert_eq!(super::conversation_id(other.as_bytes()), None, "{other}");
        }
    }

    #[test]
    fn an_id_the_ask_does_not_name_is_a_doubt_before_any_line() {
        let streamed = {
            let mut splitter = super::Splitter::at(STEER_CURSOR);
            splitter.feed(&STEER.as_bytes()[usize::try_from(STEER_CURSOR).expect("fits")..]);
            splitter.finish()
        };
        let doubt = super::Receipt::Doubt("the ask does not name its request id");
        for id in ["", "ae-20261214T210000Z-0badc0df", "ae-20261214T210000Z"] {
            assert_eq!(
                super::user_receipt(&mut |each| streamed.replay(each), PAYLOAD, id),
                doubt,
                "{id:?}"
            );
        }
    }

    #[test]
    fn a_repeated_key_the_receipt_reads_is_a_doubt() {
        let doubt = super::Receipt::Doubt("a record repeats a key the receipt reads");
        let turn = format!(r#""turn_id":"{STEER_TURN}""#);
        let edits: [(&str, &str, String); 5] = [
            (
                "type",
                r#""type":"response_item""#,
                r#""type":"event_msg","type":"response_item""#.to_owned(),
            ),
            (
                "role",
                r#""role":"user""#,
                r#""role":"user","role":"assistant""#.to_owned(),
            ),
            (
                "text",
                r#""content":[{"type":"input_text","#,
                r#""content":[{"type":"input_text","text":"other","#.to_owned(),
            ),
            (
                "kinds",
                r#""content_item_kinds":["user.text"]"#,
                r#""content_item_kinds":["user.text"],"content_item_kinds":[]"#.to_owned(),
            ),
            ("turn", turn.as_str(), format!("{turn},{turn}")),
        ];
        for (name, from, to) in edits {
            let tail = with_row(|row| row.replacen(from, &to, 1));
            assert_eq!(receipt_of_lines(&tail), doubt, "{name}");
        }
        let first = STEER.lines().next().expect("SETUP: a first line");
        let twice = first.replacen(
            r#""type":"session_meta""#,
            r#""type":"session_meta","type":"x""#,
            1,
        );
        assert_ne!(twice, first, "SETUP: the edit changed the line");
        assert_eq!(super::conversation_id(twice.as_bytes()), None);
    }

    #[test]
    fn turn_boundaries_read_the_measured_start_and_end() {
        let lines: Vec<&str> = STEER.lines().collect();
        let started = lines
            .iter()
            .find(|line| line.contains(r#""type":"task_started""#))
            .expect("SETUP: a task_started row");
        let complete = lines
            .iter()
            .find(|line| line.contains(r#""type":"task_complete""#))
            .expect("SETUP: a task_complete row");
        assert_eq!(
            super::turn_boundary(started.as_bytes()),
            Some(super::Boundary::Started {
                turn_id: STEER_TURN.to_owned(),
                root: true,
            })
        );
        assert_eq!(
            super::turn_boundary(complete.as_bytes()),
            Some(super::Boundary::Ended {
                turn_id: Some(STEER_TURN.to_owned())
            })
        );
        let child = started.replacen(r#""parent_turn_id":null"#, r#""parent_turn_id":"p""#, 1);
        assert_eq!(
            super::turn_boundary(child.as_bytes()),
            Some(super::Boundary::Started {
                turn_id: STEER_TURN.to_owned(),
                root: false,
            })
        );
        let aborted = r#"{"type":"event_msg","payload":{"type":"turn_aborted","turn_id":null,"reason":"interrupted"}}"#;
        assert_eq!(
            super::turn_boundary(aborted.as_bytes()),
            Some(super::Boundary::Ended { turn_id: None })
        );
        let unreadable = [
            started.replacen(
                &format!(r#""turn_id":"{STEER_TURN}","root"#),
                r#""turn_id":"other","root"#,
                1,
            ),
            started.replacen(
                r#""type":"event_msg""#,
                r#""type":"event_msg","type":"event_msg""#,
                1,
            ),
            r#"{"type":"event_msg","payload":{"type":"task_started"}}"#.to_owned(),
            r#"{"type":"event_msg","payload":{"type":"task_started""#.to_owned(),
        ];
        for line in unreadable {
            assert_eq!(
                super::turn_boundary(line.as_bytes()),
                Some(super::Boundary::Unreadable),
                "{line}"
            );
        }
        let typed = lines
            .iter()
            .find(|line| line.contains(ASK_ID) && line.contains(r#""role":"user""#))
            .expect("SETUP: the typed ask");
        assert_eq!(super::turn_boundary(typed.as_bytes()), None);
    }

    /// `ASK_ID` with its first letter as a JSON escape: the same id, decoded.
    const ESCAPED_ID: &str = "\\u0061e-20261214T210000Z-0badc0de";

    #[test]
    fn an_escaped_id_is_the_same_id_in_a_mismatch_and_in_the_ask() {
        let mut tail = steer_tail();
        let at = receipt_row(&tail);
        let exact = tail[at].clone();
        assert!(
            exact.contains(ASK_ID),
            "SETUP: the ask spells its id plainly"
        );
        let mismatch = exact
            .replacen(r#""text":"⟦ae:"#, r#""text":"x⟦ae:"#, 1)
            .replace(ASK_ID, ESCAPED_ID);
        assert!(
            !mismatch.contains(ASK_ID),
            "SETUP: the mismatch spells the id escaped"
        );
        tail.insert(at, mismatch);
        assert_eq!(
            receipt_of_lines(&tail),
            super::Receipt::Doubt("a typed record holds the request id but is not the ask"),
            "an escaped id in a non-exact typed row beside the exact one"
        );
        let escaped_ask = with_row(|row| row.replace(ASK_ID, ESCAPED_ID));
        assert_eq!(
            receipt_of_lines(&escaped_ask),
            super::Receipt::Exact {
                offset: STEER_ROW - STEER_CURSOR,
                turn_id: STEER_TURN.to_owned(),
            },
            "the ask with its id escaped decodes to the payload"
        );
    }

    #[test]
    fn a_root_turn_needs_the_measured_attribution_and_an_escaped_end_is_an_end() {
        let started = STEER
            .lines()
            .find(|line| line.contains(r#""type":"task_started""#))
            .expect("SETUP: a task_started row");
        let not_root = [
            started.replacen(r#""parent_turn_id":null,"#, "", 1),
            started.replacen(
                &format!(r#""root_turn_id":"{STEER_TURN}"}}"#),
                r#""root_turn_id":"other"}"#,
                1,
            ),
            {
                let at = started
                    .find(r#""turn_attribution":"#)
                    .expect("SETUP: attribution");
                let close = at + started[at..].find('}').expect("SETUP: attribution ends") + 1;
                format!(
                    "{}{}",
                    &started[..at],
                    started[close + 1..].trim_start_matches(',')
                )
            },
        ];
        for line in &not_root {
            assert_ne!(line, started, "SETUP: the edit changed the row");
            assert_eq!(
                super::turn_boundary(line.as_bytes()),
                Some(super::Boundary::Started {
                    turn_id: STEER_TURN.to_owned(),
                    root: false,
                }),
                "{line}"
            );
        }
        let escaped_end =
            r#"{"type":"event_msg","payload":{"type":"t\u0061sk_complete","turn_id":"t"}}"#;
        assert!(super::may_be_boundary(escaped_end.as_bytes()));
        assert_eq!(
            super::turn_boundary(escaped_end.as_bytes()),
            Some(super::Boundary::Ended {
                turn_id: Some("t".to_owned())
            })
        );
        assert!(!super::may_be_boundary(
            br#"{"type":"event_msg","payload":{"type":"token_count"}}"#
        ));
        for (line, turn_id) in [
            (
                r#"{"type":"event_msg","payload":{"type":"turn_complete","turn_id":"u"}}"#,
                Some("u"),
            ),
            (
                r#"{"type":"event_msg","payload":{"type":"task_complete","turn_id":""}}"#,
                None,
            ),
            (
                r#"{"type":"event_msg","payload":{"type":"task_complete","turn_id":7}}"#,
                None,
            ),
            (
                r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#,
                None,
            ),
        ] {
            assert_eq!(
                super::turn_boundary(line.as_bytes()),
                Some(super::Boundary::Ended {
                    turn_id: turn_id.map(str::to_owned)
                }),
                "{line}"
            );
        }
        let twice = r#"{"type":"event_msg","payload":{"type":"task_complete","turn_id":"u","turn_id":"u"}}"#;
        assert_eq!(
            super::turn_boundary(twice.as_bytes()),
            Some(super::Boundary::Unreadable),
            "an end that names its turn twice"
        );
        assert_eq!(
            super::turn_boundary(b"not json"),
            Some(super::Boundary::Unreadable)
        );
    }
}
