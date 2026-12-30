//! The Claude Code board reader: transcript JSONL bytes in, human rows out.
//!
//! The board caller locates the file and hands over its bytes. The delivery
//! proof opens a bounded span through the same door. Behaviour is ported from the jq
//! reference (`.local/distill-probe.jq`), never its text:
//!
//! * only newline-terminated lines are records; a torn tail is reported, never
//!   trusted;
//! * a row is a `type == "user"` record whose first line is bare of any ae marker
//!   and is not Claude's own plumbing. Its `message.content` is a STRING, or an
//!   ARRAY with no `tool_result` part and no `isMeta` flag: the `text` parts and an
//!   `[image]` label per image part joined with a line feed, any other part
//!   counted (`<n> structured parts not read`);
//! * a turn whose WHOLE original content is the guided compaction dispatch ae
//!   pastes ([`crate::tool::ToolKind::is_guided_dispatch`]) is read as
//!   [`Role::Dispatch`], before any strip or trim, for the central filter to hide;
//! * `<system-reminder>` spans are stripped, the body trimmed (or, in
//!   [`TextMode::Raw`], left untrimmed), empties dropped;
//! * a complete line that is not UTF-8 or not JSON is skipped and counted
//!   (`<n> lines not JSON`) in every mode.
//!
//! With `--assistant` a second row kind is read: `type == "assistant"` records
//! with ARRAY `message.content`, joining the `text` of the parts whose
//! `type == "text"` in order — one record, one row. `thinking` and `tool_use`
//! parts are never read, `isApiErrorMessage == true` records are excluded, an
//! empty body drops silently, and an unstamped record counts into the same
//! `missing_ts` coverage. The reply path classifies NO markers: a model may
//! legitimately quote one.
//!
//! A line the human typed while a turn ran has no user record of its own: when
//! the running turn takes it in, a `queue-operation` `remove` with reason
//! `absorbed_mid_turn` carries its text and is read as the human row, through
//! the same filters. The `enqueue`/`dequeue` pair around an idle line is
//! followed by an ordinary user record and stays neutral, as does every
//! `attachment`.
//!
//! Plumbing filter, verified 2026-09-16 against a 15,435-line local transcript
//! (567 string user turns; shapes only, content never quoted):
//!
//! * `isCompactSummary == true` filters alone — 11/11 continuation summaries
//!   carry it, zero other string user turns do. EXACT.
//! * `<local-command-caveat>` requires the field AND the first-line prefix:
//!   all 28 caveat records carry `isMeta == true`, but 4 other `isMeta` records
//!   match no prefix and are KEPT — exclusion needs proof, so the field alone
//!   would over-drop. FIELD-CONFIRMED.
//! * `<task-notification>` requires `promptSource == "system"` AND the prefix:
//!   2/2 carry it, 4 other `promptSource == "system"` records match no prefix
//!   and are KEPT. FIELD-CONFIRMED. A queue record carries no such field, so
//!   there the prefix alone decides.
//! * usage-limit notes (`[Usage limit reached`, `[Earlier usage-limit`) require
//!   `isMeta == true` AND the prefix: 16/16 observed carry the flag.
//!   FIELD-CONFIRMED.
//! * `<command-name>`, `<local-command-stdout>` and `<bash-stdout>` have no
//!   structured twin in any observed record — first-line prefix only. LOSSY: a human turn opening
//!   with that exact prefix is dropped, pinned by a collision test below.
//! * `[Request interrupted` and `Your claude.ai usage limit has reset` appear
//!   in NO local transcript; both are TAKEN from the jq reference, first-line
//!   prefix only, LOSSY with collision tests.

use super::{Binding, Feed, LineBody, Splitter, Streamed};
use crate::board::{Coverage, Role, Row, TextMode};
use crate::tool::ToolKind;

/// What `push_text` is told about the text it reads.
#[derive(Clone, Copy)]
struct Text {
    /// It came from a queue record, which has none of the fields a user
    /// record's plumbing test confirms by.
    queued: bool,
    /// It is the record's WHOLE content, not a projection that left a part out:
    /// only then can it be the guided dispatch.
    complete: bool,
}

/// The label one image part of a structured turn reads as.
const IMAGE_LABEL: &str = "[image]";

/// Read one Claude transcript from whole bytes: one feed through the ONE
/// splitter, then read the stream. A thin wrapper, so the fuzz target covers
/// the code the door runs.
#[must_use]
pub fn read(bytes: &[u8], actor: &str, file: &str, source: ToolKind) -> (Vec<Row>, Vec<Coverage>) {
    let mut splitter = Splitter::new();
    splitter.feed(bytes);
    read_stream(&splitter.finish(), actor, file, source)
}

/// Read one streamed Claude transcript: the door's lines in, human rows out.
///
/// The caller supplies `source`: the reader translates bytes, it never decides
/// which tool it reads — production tool literals live in `src/l2_model/tool.rs` alone
/// (`per_tool_branches_live_only_in_the_adapter_rows`), and the locating glue
/// already classifies the seat before it calls here.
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

/// Before publication require a typed turn. Afterwards only the two observed
/// plugin forms in the same transcript, past that byte boundary, can prove entry.
pub(crate) fn proof(
    home: &std::path::Path,
    id: &str,
    door: &std::path::Path,
    offset: &mut u64,
    wanted: Option<&str>,
    drain: bool,
) -> Option<bool> {
    use crate::store::{self, SourceRead};
    const WINDOW: u64 = 4 << 20;
    let thread = crate::usage::valid_id(Some(id))?;
    let file =
        crate::usage::locate_claude_parent(home, &thread, &mut super::Budget::new()).ok()??;
    let size = file.metadata.len();
    let (dev, ino) = super::identity_of(&file.metadata);
    let stamp = format!("{thread}:{dev}:{ino}");
    if wanted.is_none() {
        *offset = size;
        if let Ok(SourceRead::Ready(bytes)) = store::read_capped_in(door, "typed", 512)
            && bytes == stamp.as_bytes()
        {
            return Some(true);
        }
    }
    let mut from = if wanted.is_some() {
        *offset
    } else {
        size.saturating_sub(WINDOW)
    };
    let mut found = false;
    let mut partial = wanted.is_none() && from != 0;
    loop {
        let end = size.min(from.saturating_add(WINDOW));
        let commit = super::stream_span(
            &file.path,
            &file.metadata,
            from,
            end,
            super::FNV_BASIS,
            &mut |line| {
                if (!partial || line.offset > from)
                    && let super::LineBody::Full(bytes) = line.body
                    && let Ok(text) = std::str::from_utf8(&bytes)
                    && let Ok(row) = crate::json::parse(text)
                    && direct_row(&row, id, wanted)
                {
                    found = true;
                }
            },
        )
        .ok()?;
        if wanted.is_some() {
            *offset = commit.committed;
        } else if found {
            let _ = store::publish_private_in(door, "typed", stamp.as_bytes());
        }
        if found || !drain || end == size {
            break;
        }
        // A window without a newline lies inside one overlong record.
        // Skip its suffix, even if it happens to start with valid JSON.
        partial = commit.committed == from;
        from = if partial { end } else { commit.committed };
    }
    Some(found)
}

fn direct_row(row: &crate::json::Value, id: &str, wanted: Option<&str>) -> bool {
    use crate::refresh_facts::{only, only_str};
    if only_str(row, "sessionId") != Some(id) {
        return false;
    }
    let kind = only_str(row, "type");
    let Some(text) = wanted else {
        return kind == Some("user")
            && row.get("pluginPrompt").is_none()
            && (only_str(row, "promptSource") == Some("typed")
                || only(row, "origin").and_then(|o| only_str(o, "kind")) == Some("human"))
            && only(row, "message").is_some_and(|msg| {
                only_str(msg, "role") == Some("user")
                    && only_str(msg, "content").is_some_and(|s| !s.is_empty())
            });
    };
    let own = |value| {
        only(value, "origin").is_some_and(|origin| {
            only_str(origin, "kind") == Some("plugin") && only_str(origin, "name") == Some("ae")
        })
    };
    match kind {
        Some("user") => {
            own(row)
                && only_str(row, "promptSource") == Some("system")
                && only(row, "message").and_then(|msg| only_str(msg, "role")) == Some("user")
                && only(row, "pluginPrompt").is_some_and(|prompt| {
                    only_str(prompt, "name") == Some("ae") && only_str(prompt, "text") == Some(text)
                })
        }
        Some("attachment") => only(row, "attachment").is_some_and(|part| {
            only_str(part, "type") == Some("queued_command")
                && only_str(part, "commandMode") == Some("prompt")
                && own(part)
                && only_str(part, "prompt") == Some(text)
        }),
        _ => false,
    }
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
        text: binding.text,
        rows: Vec::new(),
        coverage: Vec::new(),
        missing_ts: 0,
        not_json: 0,
        parts_unread: 0,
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
    if sink.not_json > 0 {
        let noun = if sink.not_json == 1 { "line" } else { "lines" };
        sink.cover(&format!("{} {noun} not JSON", sink.not_json));
    }
    if sink.parts_unread > 0 {
        let noun = if sink.parts_unread == 1 {
            "part"
        } else {
            "parts"
        };
        sink.cover(&format!("{} structured {noun} not read", sink.parts_unread));
    }
    (sink.rows, sink.coverage)
}

/// Whether a trimmed Claude human-turn body is a harness-wrapped ae turn:
/// exact `<pasted_content id="X">` first, the marker on the first inner line,
/// the exact same-id closer last, and no same-id closer before it. Closes
/// #171 (Claude 2.1.280 stores multi-line ae turns wrapped). The reader
/// preserves the bytes. The central filter hides a wrapped turn unless the
/// journal and stored body prove a direct ask.
#[must_use]
pub fn is_wrapped_ae_turn(body: &str) -> bool {
    const OPEN_PREFIX: &str = "<pasted_content id=\"";
    const CLOSE_PREFIX: &str = "</pasted_content id=\"";
    const TAG_SUFFIX: &str = "\">";
    /// The id a tag line carries, or None when the line is not exactly a
    /// prefix+id+suffix tag with a nonempty quoteless id.
    fn tag_id<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
        line.strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(TAG_SUFFIX))
            .filter(|id| !id.is_empty() && !id.contains('"'))
    }
    let lines: Vec<&str> = body.lines().collect();
    if lines.len() < 3 {
        return false;
    }
    let Some(id) = tag_id(lines[0], OPEN_PREFIX) else {
        return false;
    };
    if !crate::provenance::is_ae_turn(lines[1]) {
        return false;
    }
    if tag_id(lines[lines.len() - 1], CLOSE_PREFIX) != Some(id) {
        return false;
    }
    // A same-id closer before the final line means human prose follows an
    // already-closed block: the turn stays human (owner R2).
    !lines[2..lines.len() - 1]
        .iter()
        .any(|line| tag_id(line, CLOSE_PREFIX) == Some(id))
}

/// One file's in-progress read: the caller's naming plus the rows, coverage
/// and timestamp-miss count accumulated so far.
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
    /// How a kept row holds its text: trimmed, or raw (reminder spans stripped, nothing else).
    text: TextMode,
    rows: Vec<Row>,
    coverage: Vec<Coverage>,
    missing_ts: u64,
    /// Complete lines that were not UTF-8 or not JSON, in every read mode.
    not_json: u64,
    /// Parts of a KEPT structured turn that are neither text nor an image.
    parts_unread: u64,
}

impl Sink<'_> {
    fn cover(&mut self, reason: &str) {
        self.coverage.push(Coverage {
            actor: self.actor.to_owned(),
            reason: reason.to_owned(),
        });
    }

    /// Attempt one newline-terminated line at byte `offset`. Only `Full`
    /// lines arrive here — the splitter trips longer ones into `Overlong`,
    /// which the loop hands to `unkept` — so no cap check lives in this
    /// function.
    fn push_line(&mut self, line: &[u8], offset: u64) {
        // Not UTF-8 or not JSON is not a record, and the read says how many such
        // complete lines it skipped (`<n> lines not JSON`) — a count, not a
        // verdict on what they held. A windowed read also marks it: it may have
        // been a user turn. A record whose `type` is absent or foreign is valid
        // JSON and not counted here.
        let Ok(text) = str::from_utf8(line) else {
            self.not_json += 1;
            self.unkept(offset);
            return;
        };
        let Ok(value) = crate::json::parse(text) else {
            self.not_json += 1;
            self.unkept(offset);
            return;
        };
        match value.get_str("type") {
            Some("user") => self.push_user(&value, offset),
            Some("queue-operation") => self.push_queued(&value, offset),
            Some("assistant") if self.assistant => self.push_assistant(&value, offset),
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

    /// One `type == "user"` record: a tool result is no turn at all; any other
    /// that the human path does not keep closes the window.
    fn push_user(&mut self, value: &crate::json::Value, offset: u64) {
        if is_tool_result(value) {
            return;
        }
        let before = self.rows.len();
        self.push_human(value, offset);
        if self.rows.len() == before {
            self.unkept(offset);
        }
    }

    /// One `type == "queue-operation"` record. A line the human typed while a
    /// turn ran is journaled as an `enqueue` and a `dequeue` (answered by an
    /// ordinary user record, the one row) or, when the running turn takes it in,
    /// a `remove` with reason `absorbed_mid_turn`: that record alone is the
    /// human row. One that yields none closes the window like any unkept turn.
    /// Every other operation is Claude's own bookkeeping and leaves no trace.
    fn push_queued(&mut self, value: &crate::json::Value, offset: u64) {
        if value.get_str("operation") != Some("remove")
            || value.get_str("reason") != Some("absorbed_mid_turn")
        {
            return;
        }
        let before = self.rows.len();
        if let Some(crate::json::Value::Str(content)) = value.get("content") {
            self.push_text(
                value,
                content,
                offset,
                Text {
                    queued: true,
                    complete: true,
                },
            );
        }
        if self.rows.len() == before {
            self.unkept(offset);
        }
    }

    /// One `type == "user"` record: the human path, markers and plumbing
    /// filtered, reminders stripped, empties dropped.
    fn push_human(&mut self, value: &crate::json::Value, offset: u64) {
        if value.get("pluginPrompt").is_some()
            || value
                .get("origin")
                .and_then(|origin| origin.get_str("kind"))
                == Some("plugin")
        {
            return;
        }
        if value
            .get("isCompactSummary")
            .is_some_and(|flag| *flag == crate::json::Value::Bool(true))
        {
            return;
        }
        let Some(content) = value
            .get("message")
            .and_then(|message| message.get("content"))
        else {
            return;
        };
        match content {
            crate::json::Value::Str(content) => self.push_text(
                value,
                content,
                offset,
                Text {
                    queued: false,
                    complete: true,
                },
            ),
            crate::json::Value::Arr(parts) => self.push_structured(value, parts, offset),
            _ => {}
        }
    }

    /// A user record whose content is an array: the human's text with images, or
    /// a harness note. A tool result — any `tool_result` part — and a harness
    /// turn (`isMeta`) are no row. Otherwise the `text` parts and an `[image]`
    /// label per image part, in order, are joined with a line feed and read like
    /// a string turn, so a marker or a plumbing prefix still drops it. Any other
    /// part, or a `text` part without a string, is counted, whatever becomes of the
    /// turn, so a record the read cannot show is never silent; and the turn is then
    /// not the whole content, so it can never read as the guided dispatch.
    /// A read for the replies to the human also closes its window right after the row
    /// the turn leaves: an array turn is shown, and its reply is not.
    fn push_structured(
        &mut self,
        value: &crate::json::Value,
        parts: &[crate::json::Value],
        offset: u64,
    ) {
        let flagged = |key: &str| {
            value
                .get(key)
                .is_some_and(|flag| *flag == crate::json::Value::Bool(true))
        };
        if flagged("isMeta")
            || parts
                .iter()
                .any(|part| part.get_str("type") == Some("tool_result"))
        {
            return;
        }
        let mut pieces: Vec<&str> = Vec::new();
        let mut unread: u64 = 0;
        for part in parts {
            match part.get_str("type") {
                Some("text") => match part.get_str("text") {
                    Some(text) => pieces.push(text),
                    None => unread += 1,
                },
                Some("image") => pieces.push(IMAGE_LABEL),
                _ => unread += 1,
            }
        }
        self.parts_unread += unread;
        let before = self.rows.len();
        self.push_text(
            value,
            &pieces.join("\n"),
            offset,
            Text {
                queued: false,
                complete: unread == 0,
            },
        );
        // The row is read, and the console's reply window still closes after it: a Claude
        // turn that carries parts (an image, or any array) hides its reply, the contract of
        // docs/chat.md, which the board's reading of the row does not change.
        if self.rows.len() > before {
            self.unkept(offset);
        }
    }

    /// The text of one human line, wherever the record carries it: markers and
    /// plumbing filtered, reminders stripped, empties dropped. `queued` says it
    /// came from a queue record, which has none of the fields a user record's
    /// plumbing test confirms by; `complete` says `content` is the record's whole
    /// content, not a projection that left a part out.
    fn push_text(&mut self, value: &crate::json::Value, content: &str, offset: u64, text: Text) {
        let Text { queued, complete } = text;
        // The guided compaction dispatch is proved on the WHOLE original content,
        // before any strip or trim, and carried on as its own role: a near miss
        // (a space, a reminder, prose, a review id) is an ordinary human turn.
        let dispatch = complete && self.source.is_guided_dispatch(content);
        let first = content.lines().next().unwrap_or_default();
        if !dispatch {
            if super::drop_marker(first) {
                return;
            }
            if is_plumbing(value, first, queued) {
                return;
            }
        }
        let Some(ts) = value
            .get_str("timestamp")
            .and_then(crate::time::Timestamp::parse_micros)
        else {
            self.missing_ts += 1;
            return;
        };
        // Removing a reminder could turn a near miss into an exact stored ask.
        let stripped = if super::console_payload(content.trim_start()).is_some()
            || (content.trim_start().starts_with('<') && is_wrapped_ae_turn(content.trim()))
        {
            content.to_owned()
        } else {
            strip_reminders(content)
        };
        let body = match self.text {
            TextMode::Trimmed => stripped.trim().to_owned(),
            TextMode::Raw => stripped,
        };
        if body.trim().is_empty() {
            return;
        }
        self.rows.push(Row {
            ts,
            actor: self.actor.to_owned(),
            role: if dispatch {
                Role::Dispatch
            } else {
                Role::Human
            },
            body,
            source: self.source,
            file: self.file.to_owned(),
            offset,
            generation: 0,
        });
    }

    /// One `type == "assistant"` record with `--assistant` on: join the `text`
    /// parts in order, one record one row. `thinking` and `tool_use` parts are
    /// never read and an API-error record is excluded whole, before anything
    /// else; plumbing and marker classification stay the human path's alone.
    fn push_assistant(&mut self, value: &crate::json::Value, offset: u64) {
        if value
            .get("isApiErrorMessage")
            .is_some_and(|flag| *flag == crate::json::Value::Bool(true))
        {
            return;
        }
        let Some(crate::json::Value::Arr(parts)) = value
            .get("message")
            .and_then(|message| message.get("content"))
        else {
            // Unobserved shape: fail silent, never guess.
            return;
        };
        let mut joined = String::new();
        for part in parts {
            if part.get_str("type") == Some("text")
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

/// Whether a `user` record is a tool result, not a turn: array content whose
/// every part is a `tool_result`. Any other array — text, an image, nothing —
/// is a turn the human path cannot read, and the window closes on it.
pub(super) fn is_tool_result(value: &crate::json::Value) -> bool {
    let Some(crate::json::Value::Arr(parts)) = value
        .get("message")
        .and_then(|message| message.get("content"))
    else {
        return false;
    };
    !parts.is_empty()
        && parts
            .iter()
            .all(|part| part.get_str("type") == Some("tool_result"))
}

/// Claude's own harness turns, by structured field where one exists. A queue
/// record carries no field to confirm by, so its task notification goes by
/// the prefix alone.
pub(super) fn is_plumbing(value: &crate::json::Value, first: &str, queued: bool) -> bool {
    const CAVEAT: &str = "<local-command-caveat>";
    const TASK: &str = "<task-notification>";
    // The usage-limit notes: 16 of 16 observed records carry `isMeta`, so the
    // field AND the prefix decide, like the caveat. FIELD-CONFIRMED.
    const USAGE_NOTES: [&str; 2] = ["[Usage limit reached", "[Earlier usage-limit"];
    // LOSSY: no structured twin observed — a human turn opening with one of
    // these exact prefixes is dropped. Each carries a collision test.
    // `<bash-stdout>` is the output of Claude's `!` mode (6 of 6 observed carry
    // neither `isMeta` nor `promptSource`); `<bash-input>` stays, it is the
    // human's own command.
    const LOSSY: [&str; 5] = [
        "<command-name>",
        "<local-command-stdout>",
        "<bash-stdout>",
        "[Request interrupted",
        "Your claude.ai usage limit has reset",
    ];
    let flagged = |key: &str| {
        value
            .get(key)
            .is_some_and(|flag| *flag == crate::json::Value::Bool(true))
    };
    if flagged("isMeta")
        && (first.starts_with(CAVEAT) || USAGE_NOTES.iter().any(|prefix| first.starts_with(prefix)))
    {
        return true;
    }
    if (queued || value.get_str("promptSource") == Some("system")) && first.starts_with(TASK) {
        return true;
    }
    LOSSY.iter().any(|prefix| first.starts_with(prefix))
}

/// Strip every `<system-reminder>…</system-reminder>` span, innermost first so
/// nesting collapses correctly. An unclosed opener is left alone — eating the
/// rest of a human turn on a guess would be the worse error — and an orphan
/// closer is skipped past, so a proper span after it still strips.
fn strip_reminders(body: &str) -> String {
    const OPEN: &str = "<system-reminder>";
    const CLOSE: &str = "</system-reminder>";
    let mut out = body.to_owned();
    let mut cursor = 0;
    while let Some(relative) = out[cursor..].find(CLOSE) {
        let close_at = cursor + relative;
        if let Some(open_at) = out[..close_at].rfind(OPEN) {
            out.replace_range(open_at..close_at + CLOSE.len(), "");
            cursor = open_at;
        } else {
            cursor = close_at + CLOSE.len();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::read;

    const ACTOR: &str = "s:seat";
    const FILE: &str = "transcript.jsonl";

    fn user(content: &str) -> String {
        format!(
            r#"{{"type":"user","timestamp":"2026-09-16T09:00:00.500Z","message":{{"role":"user","content":{content}}}}}"#
        )
    }

    fn read_one(line: &str) -> (Vec<crate::board::Row>, Vec<crate::board::Coverage>) {
        let mut bytes = line.as_bytes().to_vec();
        bytes.push(b'\n');
        read(&bytes, ACTOR, FILE, crate::tool::ToolKind::Claude)
    }

    fn assistant(content: &str) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-09-16T09:00:00.500Z","message":{{"role":"assistant","content":{content}}}}}"#
        )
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
            crate::tool::ToolKind::Claude,
        )
    }

    #[test]
    fn a_bare_human_turn_is_a_row_with_its_byte_offset() {
        let head = user(r#""first turn""#) + "\n";
        let tail = user(r#""second turn""#);
        let bytes = format!("{head}{tail}\n");
        let (rows, coverage) = read(bytes.as_bytes(), ACTOR, FILE, crate::tool::ToolKind::Claude);
        assert!(coverage.is_empty());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].body, "first turn");
        assert_eq!(rows[0].offset, 0);
        assert_eq!(rows[1].body, "second turn");
        assert_eq!(rows[1].offset, head.len() as u64);
        assert_eq!(rows[0].ts, 1_789_549_200_500_000);
        assert_eq!(rows[0].actor, ACTOR);
        assert_eq!(rows[0].file, FILE);
    }

    #[test]
    fn every_ae_marker_on_line_one_filters_the_turn() {
        for marker in [
            "⟦ae:msg from lead⟧",
            "⟦ae:ctx⟧",
            "⟦ae:brief from lead⟧",
            "⟦ae:interrupt from lead⟧",
        ] {
            let (rows, _) = read_one(&user(&format!(r#""{marker}\nhello""#)));
            assert!(rows.is_empty(), "{marker} must filter");
        }
    }

    #[test]
    fn a_marker_past_line_one_is_prose_and_survives() {
        let (rows, _) = read_one(&user(r#""human words\n⟦ae:msg from impostor⟧""#));
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn a_torn_last_record_is_reported_and_never_trusted() {
        let good = user(r#""kept""#) + "\n";
        let bytes = format!("{good}{}", user(r#""torn""#));
        let (rows, coverage) = read(bytes.as_bytes(), ACTOR, FILE, crate::tool::ToolKind::Claude);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "kept");
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "torn last record");
    }

    #[test]
    fn an_empty_tail_after_the_last_newline_is_not_torn() {
        let (rows, coverage) = read_one(&user(r#""whole""#));
        assert_eq!(rows.len(), 1);
        assert!(coverage.is_empty());
        let (rows, coverage) = read(b"", ACTOR, FILE, crate::tool::ToolKind::Claude);
        assert!(rows.is_empty() && coverage.is_empty());
    }

    #[test]
    fn overlong_lines_aggregate_to_one_coverage_row() {
        let first = user(&format!(r#""{}""#, "x".repeat(1024 * 1024 + 1)));
        let second = user(&format!(r#""{}""#, "y".repeat(1024 * 1024 + 7)));
        let bytes = format!("{first}\n{second}\n");
        let (rows, coverage) = read(bytes.as_bytes(), ACTOR, FILE, crate::tool::ToolKind::Claude);
        assert!(rows.is_empty());
        assert_eq!(coverage.len(), 1);
        assert_eq!(
            coverage[0].reason,
            format!(
                "2 lines exceed the 1 MiB cap (largest {} bytes)",
                second.len()
            )
        );
    }

    #[test]
    fn array_content_is_a_tool_result_and_stays_silent() {
        let (rows, coverage) = read_one(&user(r#"[{"type":"tool_result"}]"#));
        assert!(rows.is_empty() && coverage.is_empty());
    }

    /// Read one line with the text mode bound, the way `observe_with` binds it.
    fn read_text(line: &str, text: crate::board::TextMode) -> Vec<crate::board::Row> {
        let mut splitter = super::Splitter::new();
        splitter.feed(format!("{line}\n").as_bytes());
        super::read_stream(
            &splitter.finish().with_text(text),
            ACTOR,
            FILE,
            crate::tool::ToolKind::Claude,
        )
        .0
    }

    const DISPATCH: &str = "/compact checkpoint ae-20260923T190939Z-0a5d2b92 saved; compact now, then re-read `ae brief`";

    #[test]
    fn the_whole_dispatch_is_a_dispatch_and_every_near_miss_is_a_human_turn() {
        let (rows, _) = read_one(&user(&format!("\"{DISPATCH}\"")));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].role, crate::board::Role::Dispatch);
        assert_eq!(rows[0].body, DISPATCH);
        let review = DISPATCH.replacen("ae-2026", "review-2026", 1);
        for near in [
            format!("{DISPATCH} "),
            format!(" {DISPATCH}"),
            format!("{DISPATCH}\\nthen more"),
            review,
            DISPATCH.replacen("0a5d2b92", "0a5d2b9X", 1),
            format!("{DISPATCH}<system-reminder>x</system-reminder>"),
            "/compact".to_owned(),
        ] {
            let (rows, _) = read_one(&user(&format!("\"{near}\"")));
            assert_eq!(rows.len(), 1, "{near}");
            assert_eq!(rows[0].role, crate::board::Role::Human, "{near}");
        }
    }

    #[test]
    fn a_dispatch_that_names_the_path_of_its_core_is_no_human_turn() {
        let told = DISPATCH.replacen("`ae ", "`/opt/builds/ae-core-144 ", 1);
        let (rows, _) = read_one(&user(&format!("\"{told}\"")));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, told);
        assert_eq!(rows[0].role, crate::board::Role::Dispatch);
    }

    #[test]
    fn a_dispatch_closes_the_window_and_is_not_a_boundary() {
        let lines = [
            user(r#""typed""#),
            said("kept"),
            user(&format!("\"{DISPATCH}\"")),
            said("dropped"),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(
            replies_to_human(&lines),
            [
                "H:typed",
                "A:kept",
                "D:/compact checkpoint ae-20260923T190939Z-0a5d2b92 saved; compact now, then re-read `ae brief`"
            ]
        );
    }

    #[test]
    fn raw_text_strips_reminders_and_trims_nothing() {
        use crate::board::TextMode::{Raw, Trimmed};
        let record = user(r#"" \tkeep<system-reminder>gone</system-reminder> this\n""#);
        assert_eq!(read_text(&record, Trimmed)[0].body, "keep this");
        assert_eq!(read_text(&record, Raw)[0].body, " \tkeep this\n");
        // A blank turn is no row in either mode, and a dispatch keeps its role.
        assert!(read_text(&user(r#""  \n\t""#), Raw).is_empty());
        let spaced = user(&format!("\"{DISPATCH} \""));
        let rows = read_text(&spaced, Raw);
        assert_eq!(rows[0].role, crate::board::Role::Human);
        assert_eq!(rows[0].body, format!("{DISPATCH} "));
    }

    #[test]
    fn a_usage_note_drops_only_with_its_meta_field_and_bash_stdout_always() {
        let stamped = r#""timestamp":"2026-09-16T09:00:00.500Z""#;
        let meta = |flag: bool, text: &str| {
            format!(
                r#"{{"type":"user","isMeta":{flag},{stamped},"message":{{"content":"{text}"}}}}"#
            )
        };
        for note in [
            "[Usage limit reached; grace]",
            "[Earlier usage-limit notes]",
        ] {
            assert!(read_one(&meta(true, note)).0.is_empty(), "{note}");
            assert_eq!(read_one(&meta(false, note)).0.len(), 1, "{note}");
        }
        assert_eq!(read_one(&meta(true, "[Usage whatever]")).0.len(), 1);
        assert!(
            read_one(&user(r#""<bash-stdout>out</bash-stdout>""#))
                .0
                .is_empty()
        );
        assert_eq!(
            read_one(&user(r#""<bash-input>ls</bash-input>""#)).0.len(),
            1
        );
        assert_eq!(read_one(&user(r#""see <bash-stdout>x""#)).0.len(), 1);
    }

    #[test]
    fn a_structured_turn_reads_text_and_images_and_counts_what_it_skips() {
        let record = user(
            r#"[{"type":"text","text":"a"},{"type":"image","source":{}},{"type":"text","text":"b"},{"type":"audio"},{"type":"text","text":7},{"type":"text"}]"#,
        );
        let (rows, coverage) = read_one(&record);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "a\n[image]\nb");
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "3 structured parts not read");
        let (rows, coverage) = read_one(&user(r#"[{"type":"image"},{"type":"audio"}]"#));
        assert_eq!(rows[0].body, "[image]");
        assert_eq!(coverage[0].reason, "1 structured part not read");
        // A record that is no tool result and no harness turn counts every part it
        // cannot show, whatever becomes of the turn: an unsupported-only record
        // leaves no row and still leaves a trace.
        let (rows, coverage) = read_one(&user(r#"[{"type":"document"}]"#));
        assert!(rows.is_empty());
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "1 structured part not read");
        for dropped in [
            user(r#"[{"type":"text","text":"⟦ae:msg from x⟧ hi"},{"type":"audio"}]"#),
            user(r#"[{"type":"text","text":"[Request interrupted by user]"},{"type":"audio"}]"#),
        ] {
            let (rows, coverage) = read_one(&dropped);
            assert!(rows.is_empty(), "{dropped}");
            assert_eq!(
                coverage[0].reason, "1 structured part not read",
                "{dropped}"
            );
        }
        // A tool result and a harness turn (`isMeta`) are no turns: nothing counts.
        for silent in [
            user(r#"[{"type":"text","text":"x"},{"type":"tool_result"},{"type":"audio"}]"#),
            r#"{"type":"user","isMeta":true,"timestamp":"2026-09-16T09:00:00.500Z","message":{"content":[{"type":"text","text":"x"},{"type":"audio"}]}}"#.to_owned(),
        ] {
            let (rows, coverage) = read_one(&silent);
            assert!(rows.is_empty() && coverage.is_empty(), "{silent}");
        }
    }

    #[test]
    fn a_structured_projection_is_never_the_whole_content_of_a_dispatch() {
        let whole = user(&format!(r#"[{{"type":"text","text":"{DISPATCH}"}}]"#));
        let (rows, coverage) = read_one(&whole);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].role, crate::board::Role::Dispatch);
        assert!(coverage.is_empty());
        // A part the projection left out means the text is not the whole content.
        for partial in [
            format!(r#"[{{"type":"text","text":"{DISPATCH}"}},{{"type":"audio"}}]"#),
            format!(r#"[{{"type":"text","text":"{DISPATCH}"}},{{"type":"text"}}]"#),
        ] {
            let (rows, coverage) = read_one(&user(&partial));
            assert_eq!(rows.len(), 1, "{partial}");
            assert_eq!(rows[0].role, crate::board::Role::Human, "{partial}");
            assert_eq!(rows[0].body, DISPATCH);
            assert_eq!(coverage[0].reason, "1 structured part not read");
        }
    }

    #[test]
    fn non_user_records_stay_silent_and_malformed_lines_are_counted() {
        let (rows, coverage) = read_one(
            r#"{"type":"assistant","timestamp":"2026-09-16T09:00:00.500Z","message":{"content":"hi"}}"#,
        );
        assert!(rows.is_empty() && coverage.is_empty());
        let (rows, coverage) = read_one(r#"{"type":"user",broken"#);
        assert!(rows.is_empty());
        assert_eq!(coverage[0].reason, "1 line not JSON");
        let (rows, coverage) = read(b"\xff\xfe\n", ACTOR, FILE, crate::tool::ToolKind::Claude);
        assert!(rows.is_empty());
        assert_eq!(coverage[0].reason, "1 line not JSON");
        let (rows, coverage) = read(
            b"\xff\n{x\n{\"type\":\"system\"}\n{}\n",
            ACTOR,
            FILE,
            crate::tool::ToolKind::Claude,
        );
        assert!(rows.is_empty());
        assert_eq!(
            coverage.len(),
            1,
            "valid JSON without a user type is not counted"
        );
        assert_eq!(coverage[0].reason, "2 lines not JSON");
    }

    #[test]
    fn turns_without_a_timestamp_count_into_one_coverage_row() {
        let bytes = format!(
            "{}\n{}\n{}\n",
            r#"{"type":"user","message":{"content":"no ts"}}"#,
            user(r#""has ts""#),
            r#"{"type":"user","timestamp":"not-a-time","message":{"content":"bad ts"}}"#,
        );
        let (rows, coverage) = read(bytes.as_bytes(), ACTOR, FILE, crate::tool::ToolKind::Claude);
        assert_eq!(rows.len(), 1);
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "2 records without a timestamp");
    }

    #[test]
    fn reminders_strip_including_nested_and_empties_drop() {
        let (rows, _) = read_one(&user(
            r#""before <system-reminder>outer <system-reminder>inner</system-reminder> still outer</system-reminder> after""#,
        ));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "before  after");
        let (rows, _) = read_one(&user(r#""<system-reminder>only</system-reminder>""#));
        assert!(rows.is_empty());
        // Unclosed: left alone rather than eating the turn.
        let (rows, _) = read_one(&user(r#""kept <system-reminder>oops""#));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].body.contains("<system-reminder>"));
    }

    #[test]
    fn an_orphan_closer_is_skipped_and_a_later_span_still_strips() {
        let (rows, _) = read_one(&user(
            r#""before </system-reminder> middle <system-reminder>gone</system-reminder> after""#,
        ));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "before </system-reminder> middle  after");
    }

    #[test]
    fn a_compact_summary_filters_on_its_field() {
        let (rows, _) = read_one(
            r#"{"type":"user","isCompactSummary":true,"timestamp":"2026-09-16T09:00:00.500Z","message":{"content":"This session is being continued from a previous conversation"}}"#,
        );
        assert!(rows.is_empty());
    }

    #[test]
    fn caveat_and_task_notification_need_field_and_prefix() {
        let (rows, _) = read_one(
            r#"{"type":"user","isMeta":true,"timestamp":"2026-09-16T09:00:00.500Z","message":{"content":"<local-command-caveat>noise"}}"#,
        );
        assert!(rows.is_empty());
        // The field alone keeps the turn: 4 such records exist locally.
        let (rows, _) = read_one(
            r#"{"type":"user","isMeta":true,"timestamp":"2026-09-16T09:00:00.500Z","message":{"content":"human words"}}"#,
        );
        assert_eq!(rows.len(), 1);
        let (rows, _) = read_one(
            r#"{"type":"user","promptSource":"system","timestamp":"2026-09-16T09:00:00.500Z","message":{"content":"<task-notification>noise"}}"#,
        );
        assert!(rows.is_empty());
        let (rows, _) = read_one(
            r#"{"type":"user","promptSource":"system","timestamp":"2026-09-16T09:00:00.500Z","message":{"content":"human words"}}"#,
        );
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn lossy_prefixes_drop_even_a_human_collision() {
        // The documented loss: no structured twin exists, so the prefix alone
        // decides. If a twin is ever found, this test names the fix.
        for prefix in [
            "<command-name>",
            "<local-command-stdout>",
            "[Request interrupted",
            "Your claude.ai usage limit has reset",
        ] {
            let (rows, _) = read_one(&user(&format!(r#""{prefix} typed by a human""#)));
            assert!(rows.is_empty(), "{prefix} collides");
        }
    }

    #[test]
    fn an_assistant_text_part_is_one_row_only_with_the_flag() {
        let human = user(r#""human words""#);
        let reply = assistant(r#"[{"type":"text","text":"synthetic reply"}]"#);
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
    fn assistant_text_parts_join_and_non_text_parts_stay_silent() {
        let line = assistant(
            r#"[{"type":"thinking","thinking":"hidden"},{"type":"text","text":"first "},{"type":"tool_use","id":"t","name":"Read","input":{}},{"type":"text","text":"second"}]"#,
        );
        let (rows, _) = read_lines_with(&[&line], true);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "first second");
        for content in [
            r#"[{"type":"thinking","thinking":"hidden"}]"#,
            r#"[{"type":"tool_use","id":"t","name":"Bash","input":{}}]"#,
        ] {
            let (rows, coverage) = read_lines_with(&[&assistant(content)], true);
            assert!(rows.is_empty() && coverage.is_empty(), "{content}");
        }
    }

    #[test]
    fn assistant_exclusions_drop_silently_or_into_the_timestamp_coverage() {
        // An API error is excluded whole and an empty body drops silently;
        // only the unstamped record earns the one coverage row.
        let api_error = r#"{"type":"assistant","isApiErrorMessage":true,"timestamp":"2026-09-16T09:00:00.500Z","message":{"role":"assistant","content":[{"type":"text","text":"synthetic api error"}]}}"#;
        let empty = assistant(r#"[{"type":"text","text":"   \n  "}]"#);
        let unstamped = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"no ts"}]}}"#;
        let (rows, coverage) = read_lines_with(&[api_error, &empty, unstamped], true);
        assert!(rows.is_empty());
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "1 record without a timestamp");
    }

    #[test]
    fn an_assistant_reply_may_quote_an_ae_marker() {
        // Markers classify HUMAN rows only: a reply that opens with one is
        // prose, not an injected turn.
        let line = assistant(r#"[{"type":"text","text":"⟦ae:msg from lead⟧\nsynthetic reply"}]"#);
        let (rows, _) = read_lines_with(&[&line], true);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].body.contains("synthetic reply"));
    }

    /// One windowed read of these lines, run through the window.
    fn replies_to_human(lines: &[&str]) -> Vec<String> {
        let mut bytes = lines.join("\n").into_bytes();
        bytes.push(b'\n');
        replies_to_human_bytes(&bytes)
    }

    fn replies_to_human_bytes(bytes: &[u8]) -> Vec<String> {
        let mut splitter = super::Splitter::new();
        splitter.feed(bytes);
        let streamed = splitter
            .finish()
            .with_replies(crate::board::Replies::ToHuman);
        let (rows, _) = super::read_stream(&streamed, ACTOR, FILE, crate::tool::ToolKind::Claude);
        crate::board::window_labels(rows)
    }

    fn said(body: &str) -> String {
        assistant(&format!(r#"[{{"type":"text","text":"{body}"}}]"#))
    }

    const TOOL_USE: &str = r#"[{"type":"tool_use","id":"t","name":"x","input":{}}]"#;
    const TOOL_RESULT: &str = r#"[{"type":"tool_result","tool_use_id":"t","content":"ok"}]"#;

    #[test]
    fn a_reply_shows_only_while_the_last_user_turn_is_a_human_line() {
        let lines = [
            user(r#""typed""#),
            said("one"),
            user(r#""⟦ae:msg from lead⟧\nping""#),
            said("to the agent"),
            user(r#""typed again""#),
            said("two"),
            said("three"),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(
            replies_to_human(&lines),
            ["H:typed", "A:one", "H:typed again", "A:two", "A:three"]
        );
    }

    #[test]
    fn a_reply_before_any_user_turn_is_not_an_answer() {
        assert!(replies_to_human(&[&said("unprompted")]).is_empty());
    }

    #[test]
    fn a_tool_result_is_no_turn_and_the_window_stays_open() {
        let lines = [
            user(r#""typed""#),
            assistant(TOOL_USE),
            user(TOOL_RESULT),
            said("done"),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(replies_to_human(&lines), ["H:typed", "A:done"]);
    }

    #[test]
    fn any_array_user_record_that_yields_no_row_closes_the_window() {
        let meta = r#"{"type":"user","isMeta":true,"timestamp":"2026-09-16T09:00:00.500Z","message":{"content":[{"type":"text","text":"meta"}]}}"#;
        for record in [
            user(r#"[{"type":"tool_result","tool_use_id":"t"},{"type":"text","text":"x"}]"#),
            meta.to_owned(),
            user(r#"[{"type":"unknown"}]"#),
            user("[]"),
        ] {
            let lines = [
                user(r#""typed""#),
                said("kept"),
                record.clone(),
                said("dropped"),
            ];
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_eq!(replies_to_human(&lines), ["H:typed", "A:kept"], "{record}");
        }
    }

    #[test]
    fn a_structured_turn_shows_its_row_and_still_closes_the_window() {
        for (content, body) in [
            (r#"[{"type":"text","text":"typed parts"}]"#, "typed parts"),
            (
                r#"[{"type":"text","text":"typed parts"},{"type":"image","source":{}}]"#,
                "typed parts\n[image]",
            ),
        ] {
            let lines = [
                user(r#""typed""#),
                said("kept"),
                user(content),
                said("withheld"),
            ];
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_eq!(
                replies_to_human(&lines),
                [
                    "H:typed".to_owned(),
                    "A:kept".to_owned(),
                    format!("H:{body}")
                ],
                "{content}"
            );
        }
    }

    #[test]
    fn every_user_turn_the_human_path_drops_closes_the_window() {
        let stamped = r#""timestamp":"2026-09-16T09:00:00.500Z""#;
        for dropped in [
            format!(
                r#"{{"type":"user","isCompactSummary":true,{stamped},"message":{{"content":"summary"}}}}"#
            ),
            format!(
                r#"{{"type":"user","isMeta":true,{stamped},"message":{{"content":"<local-command-caveat>x"}}}}"#
            ),
            format!(
                r#"{{"type":"user","promptSource":"system",{stamped},"message":{{"content":"<task-notification>x"}}}}"#
            ),
            user(r#""[Request interrupted by user]""#),
            user(r#""<system-reminder>only reminders</system-reminder>""#),
            user(r#""⟦ae:ctx⟧\nsetup""#),
            r#"{"type":"user","message":{"content":"no stamp"}}"#.to_owned(),
            format!(r#"{{"type":"user",{stamped},"message":{{"content":7}}}}"#),
            format!(r#"{{"type":"user",{stamped}}}"#),
        ] {
            let lines = [
                user(r#""typed""#),
                said("kept"),
                dropped.clone(),
                said("dropped"),
            ];
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_eq!(replies_to_human(&lines), ["H:typed", "A:kept"], "{dropped}");
        }
    }

    #[test]
    fn a_line_that_cannot_be_classified_closes_the_window_once() {
        let mut bytes = Vec::new();
        for piece in [
            user(r#""typed""#),
            said("kept"),
            "not json".to_owned(),
            "{".to_owned(),
            r#"{"typo":"user"}"#.to_owned(),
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
        let mut splitter = super::Splitter::new();
        splitter.feed(&bytes);
        let streamed = splitter
            .finish()
            .with_replies(crate::board::Replies::ToHuman);
        let (rows, _) = super::read_stream(&streamed, ACTOR, FILE, crate::tool::ToolKind::Claude);
        let boundaries = rows
            .iter()
            .filter(|row| row.role == crate::board::Role::Boundary)
            .count();
        assert_eq!(boundaries, 1, "five unreadable lines in a row cost one row");
    }

    #[test]
    fn a_boundary_between_two_replies_does_not_hide_the_second_human_answer() {
        let lines = [
            user(r#""first""#),
            user(r#""⟦ae:msg from lead⟧\nping""#),
            user(r#""second""#),
            said("answer"),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(
            replies_to_human(&lines),
            ["H:first", "H:second", "A:answer"]
        );
    }

    #[test]
    fn off_and_all_reads_carry_no_boundary_and_keep_their_rows() {
        let lines = [
            user(r#""typed""#),
            user(r#""⟦ae:msg from lead⟧\nping""#),
            said("reply"),
            "not json".to_owned(),
            user(TOOL_RESULT),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let (all, _) = read_lines_with(&lines, true);
        let bodies: Vec<&str> = all.iter().map(|row| row.body.as_str()).collect();
        assert_eq!(bodies, ["typed", "reply"], "--all keeps today's rows");
        let (off, _) = read_lines_with(&lines, false);
        let bodies: Vec<&str> = off.iter().map(|row| row.body.as_str()).collect();
        assert_eq!(bodies, ["typed"]);
        for rows in [&all, &off] {
            assert!(
                rows.iter()
                    .all(|row| row.role != crate::board::Role::Boundary)
            );
        }
    }

    /// A line the human typed while a turn ran, as the running turn took it in.
    fn absorbed(content: &str) -> String {
        format!(
            r#"{{"type":"queue-operation","operation":"remove","reason":"absorbed_mid_turn","content":{content},"timestamp":"2026-09-16T09:00:00.500Z"}}"#
        )
    }

    #[test]
    fn an_absorbed_queue_line_is_a_human_row_that_opens_the_window() {
        let line = absorbed(r#""typed mid-turn""#);
        let (rows, coverage) = read_one(&line);
        assert!(coverage.is_empty());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].role, crate::board::Role::Human);
        assert_eq!(rows[0].body, "typed mid-turn");
        assert_eq!(rows[0].ts, 1_789_549_200_500_000);
        let lines = [user(r#""earlier""#), said("one"), line, said("answer")];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(
            replies_to_human(&lines),
            ["H:earlier", "A:one", "H:typed mid-turn", "A:answer"]
        );
    }

    #[test]
    fn every_other_queue_record_and_attachment_is_neutral() {
        let stamped = r#""timestamp":"2026-09-16T09:00:00.500Z""#;
        let neutral = [
            format!(
                r#"{{"type":"queue-operation","operation":"enqueue","content":"queued",{stamped}}}"#
            ),
            format!(
                r#"{{"type":"queue-operation","operation":"dequeue","content":"queued",{stamped}}}"#
            ),
            format!(
                r#"{{"type":"queue-operation","operation":"remove","reason":"other","content":"queued",{stamped}}}"#
            ),
            format!(
                r#"{{"type":"queue-operation","operation":"enqueue","reason":"absorbed_mid_turn","content":"queued",{stamped}}}"#
            ),
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"queued"}}"#
                .to_owned(),
            r#"{"type":"attachment","attachment":{"type":"total_tokens_reminder","text":"x"}}"#
                .to_owned(),
        ];
        for record in neutral {
            let lines = [user(r#""typed""#), record.clone(), said("answer")];
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_eq!(
                replies_to_human(&lines),
                ["H:typed", "A:answer"],
                "{record}"
            );
            let (rows, coverage) = read_lines_with(&lines, false);
            assert!(coverage.is_empty(), "{record}");
            assert_eq!(rows.len(), 1, "{record} is no row");
        }
    }

    #[test]
    fn an_absorbed_line_the_human_path_drops_closes_the_window() {
        let marked = absorbed(r#""⟦ae:msg from lead⟧\nping""#);
        let task = absorbed(r#""<task-notification>done""#);
        let reminder = absorbed(r#""<system-reminder>only</system-reminder>""#);
        let lossy = absorbed(r#""[Request interrupted by user]""#);
        let blank = absorbed(r#""  ""#);
        let unstamped = r#"{"type":"queue-operation","operation":"remove","reason":"absorbed_mid_turn","content":"words"}"#;
        for dropped in [
            marked,
            task,
            reminder,
            lossy,
            blank,
            absorbed("null"),
            absorbed("[]"),
            r#"{"type":"queue-operation","operation":"remove","reason":"absorbed_mid_turn","timestamp":"2026-09-16T09:00:00.500Z"}"#.to_owned(),
            unstamped.to_owned(),
        ] {
            let lines = [
                user(r#""typed""#),
                said("kept"),
                dropped.clone(),
                said("dropped"),
            ];
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_eq!(replies_to_human(&lines), ["H:typed", "A:kept"], "{dropped}");
        }
        let (rows, coverage) = read_one(unstamped);
        assert!(rows.is_empty());
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].reason, "1 record without a timestamp");
    }

    #[test]
    fn a_task_notification_needs_its_field_on_a_user_record_and_not_on_a_queue_one() {
        // A queue record has no `promptSource` to confirm by: the prefix alone.
        let (rows, _) = read_one(&absorbed(r#""<task-notification>done""#));
        assert!(rows.is_empty());
        // A user record keeps the proof it always needed.
        let (rows, _) = read_one(&user(r#""<task-notification>typed by a human""#));
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn each_record_without_a_string_type_closes_the_window_by_itself() {
        for shape in [
            r#"{"typo":"user"}"#,
            r#"{"type":7}"#,
            r#"{"type":null}"#,
            "[]",
            "7",
            r#""user""#,
        ] {
            let lines = [
                user(r#""typed""#),
                said("kept"),
                shape.to_owned(),
                said("dropped"),
            ];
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
        let lines = [
            user(r#""typed""#),
            said("kept"),
            r#"{"type":"summary"}"#.to_owned(),
            said("still"),
        ];
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(
            replies_to_human(&lines),
            ["H:typed", "A:kept", "A:still"],
            "a record of another type is no turn"
        );
    }
}
