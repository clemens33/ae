//! The orchestrator's backlog: decisions and items parked on purpose.
//!
//! The backlog is a record of its own, `desk-backlog`, beside `desk-record`.
//! The board's record keeps the grammar and the limits every older core reads:
//! such a core refuses a `B` line or a 17th item and then replaces the record,
//! so a backlog inside it would be erased by a rollback. A core that does not
//! know this file never opens it, locks it or removes it. This module is the
//! pure part: the input grammar, the stored text, the parked date, the diff.
//!
//! INPUT, written by `desk backlog set`, one item per line, empty lines
//! ignored:
//!
//! ```text
//! BACKLOG
//! B4 | (was D17) Ship the release after the audit | https://example.test/pull/12
//! ```
//!
//! The one heading `BACKLOG` opens the list. An item is `ID | text` with up to
//! three ` | link` parts, as on the board. The ID is `B` and a number 1 to 99
//! without a leading zero, at most 30 items in at most 8192 bytes as written.
//! `desk backlog show` prints every line with a line break and leaves out the
//! last one only when that break alone would put the text over 8192 bytes, so
//! what `show` prints always sets back. The heading alone is the empty backlog. The orchestrator owns the ids: an item that
//! stays keeps its id, and a different item takes an id the backlog does not
//! hold. The origin of a moved item is a convention in its text, `(was D17)`:
//! the core does not read it.
//!
//! STORED, the one canonical spelling the core writes:
//!
//! ```text
//! ae-desk-backlog 1
//! B4<TAB>2026-11-20T08:40:12Z<TAB>text<TAB>link
//! ```
//!
//! The stamp is when the id first appeared in the backlog, by the core's
//! clock: [`stamp`] keeps the stamp of an id that stays and gives `now` to an
//! id the previous record did not hold. A stamp is never input and never shown
//! by `desk backlog show`, so show then set keeps every stamp.
//! `encode(parse(b)) == b` for every `b` that parses: the fuzz target
//! `desk_backlog` holds that.

use std::collections::BTreeMap;
use std::fmt;

use super::{BACKLOG_HEADING, ParseError, check_links, check_text, fail, input_body, parse_number};
use crate::time::Timestamp;

/// The most items a backlog holds. A ceiling, not a promise: a fat item meets
/// [`INPUT_CAP`] first.
pub const MAX_ITEMS: usize = 30;
/// The most bytes a set may carry, and the most the items may show as.
pub const INPUT_CAP: usize = 8192;
/// The most bytes a stored backlog may hold: the input cap and room for the
/// magic line and a stamp on each item. A stored item is at most 19 bytes
/// longer than its input line.
pub const STORED_CAP: usize = INPUT_CAP + 1024;
/// The record's file name in a session directory.
pub const RECORD_FILE: &str = "desk-backlog";

const MAGIC: &str = "ae-desk-backlog 1";
const OVER_COUNT: &str = "BACKLOG holds more than 30 items";
const OVER_INPUT: &str = "the input is longer than 8192 bytes";
/// What separates the parts of an input item line.
const ITEM_SEPARATOR: &str = " | ";
/// The separator without its closing space: a link that another follows must
/// not end in it.
const SEPARATOR_HEAD: &str = " |";

const _: () = assert!(MAGIC.len() + 1 + MAX_ITEMS * 22 < STORED_CAP - INPUT_CAP);

/// An item's id: `B` and a number from 1 to 99. Displays as `B4`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id {
    /// The number, 1 to 99.
    pub number: u8,
}

impl fmt::Display for Id {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "B{}", self.number)
    }
}

/// One item as the orchestrator writes it: no stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// The orchestrator's id for it.
    pub id: Id,
    /// What it says, 1 to 160 characters without control characters or `|`.
    pub text: String,
    /// Its links: `http(s)` URLs and absolute paths, at most three.
    pub links: Vec<String>,
}

/// One stored item: a [`Draft`] and when its id first appeared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The orchestrator's id for it.
    pub id: Id,
    /// The core's clock when the id first appeared in the backlog.
    pub since: Timestamp,
    /// What it says.
    pub text: String,
    /// Its links.
    pub links: Vec<String>,
}

/// The whole record: its items in ascending id order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlog {
    /// Ascending number.
    pub items: Vec<Item>,
}

/// What changed between two item lists, each in id order. A stamp alone is no
/// change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Delta {
    /// Ids only in the new list.
    pub added: Vec<Id>,
    /// Ids only in the old list.
    pub removed: Vec<Id>,
    /// Ids in both whose text or links differ.
    pub changed: Vec<Id>,
}

impl Delta {
    /// Whether nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// `B4` read as an id: `B` and a number 1 to 99 without a leading zero.
fn parse_id(token: &str) -> Option<Id> {
    let number = parse_number(token.strip_prefix('B')?)?;
    Some(Id { number })
}

/// A backlog input read as the drafts it holds, in id order.
///
/// # Errors
///
/// The first line that breaks the grammar, with its reason: nothing is
/// partially applied.
pub fn parse_input(bytes: &[u8]) -> Result<Vec<Draft>, ParseError> {
    if bytes.len() > INPUT_CAP {
        return Err(fail(0, OVER_INPUT));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| fail(0, "the input is not UTF-8"))?;
    if text.trim().is_empty() {
        return Err(fail(0, "the input is empty"));
    }
    let mut drafts: Vec<Draft> = Vec::new();
    let mut opened = false;
    for (index, line) in text.split('\n').enumerate() {
        let number = index + 1;
        if line.is_empty() {
            continue;
        }
        if line == BACKLOG_HEADING {
            if opened {
                return Err(fail(number, "the heading is repeated"));
            }
            opened = true;
            continue;
        }
        let mut parts = line.split(ITEM_SEPARATOR);
        let Some(id) = parts.next().and_then(parse_id) else {
            return Err(fail(number, "neither a heading nor an item id"));
        };
        if !opened {
            return Err(fail(number, "an item stands before its heading"));
        }
        let (text, links) = input_body(number, parts)?;
        if drafts.iter().any(|draft| draft.id == id) {
            return Err(fail(number, "the id is used twice"));
        }
        if drafts.len() == MAX_ITEMS {
            return Err(fail(number, OVER_COUNT));
        }
        drafts.push(Draft { id, text, links });
    }
    drafts.sort_by_key(|draft| draft.id);
    // No check of the shown size is needed: the spelling only drops bytes (a
    // blank line, a trim) and adds the last line break, which [`render_input`]
    // leaves out when it alone would pass the cap. The fuzz target holds that.
    Ok(drafts)
}

/// `drafts` in the INPUT spelling: the heading, then one
/// `<id> | <text> | <link>` line per item, so the text parses back to the same
/// drafts. No items print the heading alone, which is the empty backlog. The
/// drafts stand in id order, as [`parse_input`] returns them. Every line ends
/// in a line break, except that the last one is left out when it alone would
/// put the text one byte over [`INPUT_CAP`]. So the text of the drafts of an
/// accepted input or of a readable record is never longer than the cap an
/// input may have; arbitrary drafts can still be.
#[must_use]
pub fn render_input(drafts: &[Draft]) -> String {
    let mut out = format!("{BACKLOG_HEADING}\n");
    for draft in drafts {
        out.push_str(&draft.id.to_string());
        out.push_str(ITEM_SEPARATOR);
        out.push_str(&draft.text);
        for link in &draft.links {
            out.push_str(ITEM_SEPARATOR);
            out.push_str(link);
        }
        out.push('\n');
    }
    if out.len() == INPUT_CAP + 1 {
        out.pop();
    }
    out
}

/// The drafts of stored `items`: what `desk backlog show` prints and
/// `desk backlog set` reads back, without the stamps.
#[must_use]
pub fn drafts(items: &[Item]) -> Vec<Draft> {
    items
        .iter()
        .map(|item| Draft {
            id: item.id,
            text: item.text.clone(),
            links: item.links.clone(),
        })
        .collect()
}

/// `drafts` as stored items at `now`: an id that `previous` holds keeps its
/// stamp whatever its text, and any other id gets `now`, an id that was
/// removed and comes back included. A missing `previous` stamps every item.
#[must_use]
pub fn stamp(previous: Option<&Backlog>, drafts: &[Draft], now: Timestamp) -> Vec<Item> {
    stamp_owned(previous, drafts.to_vec(), now)
}

/// [`stamp`] for drafts the caller gives up: the same items without copying
/// their text and links.
#[must_use]
pub(crate) fn stamp_owned(
    previous: Option<&Backlog>,
    drafts: Vec<Draft>,
    now: Timestamp,
) -> Vec<Item> {
    let kept: BTreeMap<Id, Timestamp> = previous
        .map(|record| {
            record
                .items
                .iter()
                .map(|item| (item.id, item.since))
                .collect()
        })
        .unwrap_or_default();
    drafts
        .into_iter()
        .map(|draft| Item {
            id: draft.id,
            since: kept.get(&draft.id).copied().unwrap_or(now),
            text: draft.text,
            links: draft.links,
        })
        .collect()
}

/// A stamp read back as canonical text only.
fn parse_stamp(text: &str) -> Option<Timestamp> {
    Timestamp::parse(text).filter(|at| at.to_string() == text)
}

fn parse_stored_item(line: &str) -> Result<Item, &'static str> {
    let mut fields = line.split('\t');
    let Some(id) = fields.next().and_then(parse_id) else {
        return Err("not an item id");
    };
    let Some(since) = fields.next().and_then(parse_stamp) else {
        return Err("the parked date is missing or malformed");
    };
    let Some(text) = fields.next() else {
        return Err("an item needs a text");
    };
    check_text(text)?;
    if text.trim() != text {
        return Err("the text has surrounding whitespace");
    }
    let links: Vec<String> = fields.map(str::to_owned).collect();
    check_links(&links)?;
    // A path may hold the separator of the input spelling, which no input can
    // write: shown, it would split into two links.
    if links.iter().any(|link| link.contains(ITEM_SEPARATOR)) {
        return Err("a link holds the item separator");
    }
    // Nor can one that another follows end in the separator's first two bytes:
    // the join `plan | | next` splits after `plan`, leaving `| next`.
    if links
        .iter()
        .rev()
        .skip(1)
        .any(|link| link.ends_with(SEPARATOR_HEAD))
    {
        return Err("a link that another follows ends with the separator's pipe");
    }
    Ok(Item {
        id,
        since,
        text: text.to_owned(),
        links,
    })
}

/// A stored backlog read back whole.
///
/// # Errors
///
/// The first line that is not the canonical spelling, with its reason.
pub fn parse(bytes: &[u8]) -> Result<Backlog, ParseError> {
    if bytes.len() > STORED_CAP {
        return Err(fail(0, "the record is longer than the stored cap"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| fail(0, "the record is not UTF-8"))?;
    let Some(body) = text.strip_suffix('\n') else {
        return Err(fail(0, "the record ends in a torn line"));
    };
    let mut lines = body.split('\n');
    if lines.next() != Some(MAGIC) {
        return Err(fail(1, "not an ae-desk-backlog 1 record"));
    }
    let mut items: Vec<Item> = Vec::new();
    for (index, line) in lines.enumerate() {
        let number = index + 2;
        let item = parse_stored_item(line).map_err(|why| fail(number, why))?;
        if items.last().is_some_and(|last| last.id >= item.id) {
            return Err(fail(number, "the ids are repeated or out of order"));
        }
        if items.len() == MAX_ITEMS {
            return Err(fail(number, OVER_COUNT));
        }
        items.push(item);
    }
    // Every readable record is a settable view: what `desk backlog show` prints
    // for it is an input within the cap.
    if render_input(&drafts(&items)).len() > INPUT_CAP {
        return Err(fail(0, "the record shows as more than 8192 input bytes"));
    }
    Ok(Backlog { items })
}

/// The canonical stored spelling of `record`. Its items stand in id order, as
/// [`stamp`] and [`parse`] return them.
#[must_use]
pub fn encode(record: &Backlog) -> Vec<u8> {
    let mut out = format!("{MAGIC}\n");
    for item in &record.items {
        out.push_str(&item.id.to_string());
        out.push('\t');
        out.push_str(&item.since.to_string());
        out.push('\t');
        out.push_str(&item.text);
        for link in &item.links {
            out.push('\t');
            out.push_str(link);
        }
        out.push('\n');
    }
    out.into_bytes()
}

/// What changed from `old` to `new`, by id. A stamp is not compared.
#[must_use]
pub fn diff(old: &[Item], new: &[Item]) -> Delta {
    let old: BTreeMap<Id, &Item> = old.iter().map(|item| (item.id, item)).collect();
    let new: BTreeMap<Id, &Item> = new.iter().map(|item| (item.id, item)).collect();
    let mut delta = Delta::default();
    for (id, item) in &new {
        match old.get(id) {
            None => delta.added.push(*id),
            Some(before) if before.text != item.text || before.links != item.links => {
                delta.changed.push(*id);
            }
            Some(_) => {}
        }
    }
    delta.removed = old
        .keys()
        .filter(|id| !new.contains_key(id))
        .copied()
        .collect();
    delta
}

/// The ids a change touched, never an item's text or a stamp, as
/// `+B4 -B2 ~B1`.
#[must_use]
pub fn change_ids(delta: &Delta) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(delta.added.iter().map(|id| format!("+{id}")));
    parts.extend(delta.removed.iter().map(|id| format!("-{id}")));
    parts.extend(delta.changed.iter().map(|id| format!("~{id}")));
    parts.join(" ")
}

/// The audit words of a change from `old` to `new`: the word `backlog`, its
/// ids and the new item count, as `backlog +B4 -B2 ~B1 (2 items)`.
#[must_use]
pub fn summary(old: &[Item], new: &[Item]) -> String {
    let noun = if new.len() == 1 { "item" } else { "items" };
    let count = format!("({} {noun})", new.len());
    let ids = change_ids(&diff(old, new));
    if ids.is_empty() {
        format!("backlog {count}")
    } else {
        format!("backlog {ids} {count}")
    }
}

/// The UTC date of `at`, `2026-11-02`: how a parked date is shown.
#[must_use]
pub fn day(at: Timestamp) -> String {
    let stamp = at.to_string();
    stamp.get(..10).unwrap_or("----------").to_owned()
}
