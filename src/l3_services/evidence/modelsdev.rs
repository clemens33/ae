//! The models.dev adapter (#257 P2a): one `models.json` body into measurement cells, pure.
//!
//! The body is hostile. It is read all or nothing: one complete UTF-8 JSON document, no container
//! nested deeper than 64, no key written twice anywhere, no more than [`CELLS_MAX`] cells. A
//! malformed benchmark row is dropped and counted, and more than 5 % of them refuse the body.
//! Apart from that count, a row with no valid citation is dropped, and so is every row of
//! Artificial Analysis origin, by host or by name. A score stays the decimal text the source
//! wrote, and a name is never mapped to a role.

use std::collections::BTreeSet;
use std::net::Ipv6Addr;

use crate::json::Value;

/// The most body bytes the adapter reads.
pub const MAX_BODY: usize = 1024 * 1024;
/// The most cells one result holds.
pub const CELLS_MAX: usize = 20_000;
/// The longest text of one field, in bytes.
const TEXT_MAX: usize = 512;
/// The longest score, in bytes.
const SCORE_MAX: usize = 64;
/// The longest citation, in bytes.
const CITATION_MAX: usize = 300;
/// How deep containers may nest.
const DEPTH_MAX: usize = 64;

/// Why a whole body was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Not one strict JSON document of the expected shape, or too many malformed rows.
    Malformed,
    /// More than [`MAX_BODY`] bytes or [`CELLS_MAX`] cells.
    TooLarge,
}

/// One measurement: what the source wrote, normalised, nothing rescaled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// The exact `namespace/id` the source keys the model by.
    pub(crate) model: String,
    /// The one effort word the variant names, or none.
    pub(crate) effort: Option<String>,
    pub(crate) name: String,
    pub(crate) version: Option<String>,
    pub(crate) dataset: Option<String>,
    /// The score, as the decimal text of the source.
    pub(crate) value: String,
    pub(crate) unit: Option<String>,
    /// The variant's other segments, verbatim, in order.
    pub(crate) conditions: Vec<String>,
    pub(crate) harness: Option<String>,
    /// The cited page, valid by [`citation`].
    pub(crate) source: String,
    /// The source's date.
    pub(crate) measured: Option<String>,
}

/// One accepted body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub cells: Vec<Cell>,
    /// Malformed rows dropped.
    pub malformed: usize,
    /// Rows with no valid citation dropped.
    pub uncited: usize,
    /// Artificial Analysis rows dropped.
    pub excluded: usize,
}

/// Read one body.
///
/// # Errors
///
/// The whole body is refused; nothing of it is kept.
pub fn parse(body: &[u8]) -> Result<Parsed, Refusal> {
    if body.len() > MAX_BODY {
        return Err(Refusal::TooLarge);
    }
    let text = std::str::from_utf8(body).map_err(|_| Refusal::Malformed)?;
    let Some(Value::Obj(models)) = strict(text) else {
        return Err(Refusal::Malformed);
    };
    let mut parsed = Parsed {
        cells: Vec::new(),
        malformed: 0,
        uncited: 0,
        excluded: 0,
    };
    let mut rows = 0_usize;
    for (model, facts) in &models {
        if !matches!(facts, Value::Obj(_)) {
            return Err(Refusal::Malformed);
        }
        let benchmarks = match facts.get("benchmarks") {
            None => continue,
            Some(Value::Arr(benchmarks)) => benchmarks,
            Some(_) => return Err(Refusal::Malformed),
        };
        for benchmark in benchmarks {
            rows += 1;
            match row(model, benchmark) {
                Ok(cell) => parsed.cells.push(cell),
                Err(Dropped::Malformed) => parsed.malformed += 1,
                Err(Dropped::Uncited) => parsed.uncited += 1,
                Err(Dropped::Excluded) => parsed.excluded += 1,
            }
        }
    }
    if parsed.malformed * 20 > rows {
        return Err(Refusal::Malformed);
    }
    if parsed.cells.len() > CELLS_MAX {
        return Err(Refusal::TooLarge);
    }
    Ok(parsed)
}

/// `text` as one JSON document with every number kept as written, no container nested deeper
/// than [`DEPTH_MAX`] and no decoded key twice in one object; `None` for anything else.
pub(super) fn strict(text: &str) -> Option<Value> {
    let value = crate::json::parse_verbatim(text).ok()?;
    admitted(&value, 0).then_some(value)
}

fn admitted(value: &Value, outside: usize) -> bool {
    let depth = outside + 1;
    match value {
        Value::Obj(fields) => {
            let mut seen = BTreeSet::new();
            depth <= DEPTH_MAX
                && fields
                    .iter()
                    .all(|(key, value)| seen.insert(key.as_str()) && admitted(value, depth))
        }
        Value::Arr(items) => depth <= DEPTH_MAX && items.iter().all(|item| admitted(item, depth)),
        Value::Str(_) | Value::Num(_) | Value::Raw(_) | Value::Bool(_) | Value::Null => true,
    }
}

/// Why one row made no cell.
enum Dropped {
    Malformed,
    Uncited,
    Excluded,
}

fn row(model: &str, benchmark: &Value) -> Result<Cell, Dropped> {
    if !matches!(benchmark, Value::Obj(_)) || !is_model(model) {
        return Err(Dropped::Malformed);
    }
    let name = text(benchmark, "name")?.ok_or(Dropped::Malformed)?;
    // The source's schema has a number or a string: a string counts when it is a plain decimal.
    let value = match benchmark.get("score") {
        Some(Value::Raw(number)) => number,
        Some(Value::Str(text)) if is_plain_decimal(text) => text,
        _ => return Err(Dropped::Malformed),
    };
    let variant = text(benchmark, "variant")?;
    if variant.as_ref().is_some_and(|text| text.len() > TEXT_MAX) {
        return Err(Dropped::Malformed);
    }
    let source = text(benchmark, "source")?;
    let measured = text(benchmark, "date")?;
    let (effort, conditions) = variant.as_deref().map(split).unwrap_or_default();
    let cell = Cell {
        model: model.to_owned(),
        effort,
        name,
        version: text(benchmark, "version")?,
        dataset: text(benchmark, "dataset")?,
        value: value.clone(),
        unit: text(benchmark, "metric")?,
        conditions,
        harness: text(benchmark, "harness")?,
        source: source.unwrap_or_default(),
        measured,
    };
    if !cell.well_formed() {
        return Err(Dropped::Malformed);
    }
    if variant.is_some_and(|variant| names_aa(&variant)) || cell.is_excluded() {
        return Err(Dropped::Excluded);
    }
    if citation(&cell.source).is_none() {
        return Err(Dropped::Uncited);
    }
    Ok(cell)
}

/// A field's text: absent or blank is none, anything but a string is malformed.
fn text(benchmark: &Value, key: &str) -> Result<Option<String>, Dropped> {
    match benchmark.get(key) {
        None => Ok(None),
        Some(Value::Str(text)) => Ok((!text.trim().is_empty()).then(|| text.clone())),
        Some(_) => Err(Dropped::Malformed),
    }
}

/// `namespace/id`, both parts present.
fn is_model(model: &str) -> bool {
    model.len() <= TEXT_MAX
        && model
            .split_once('/')
            .is_some_and(|(space, id)| !space.is_empty() && !id.is_empty())
}

/// The variant's effort word, when exactly one whole segment is one, and its other segments.
fn split(variant: &str) -> (Option<String>, Vec<String>) {
    let segments: Vec<&str> = variant
        .split([',', ';'])
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect();
    let words: Vec<&str> = segments.iter().copied().filter_map(effort_of).collect();
    let [word] = words.as_slice() else {
        return (None, segments.into_iter().map(str::to_owned).collect());
    };
    let rest = segments
        .into_iter()
        .filter(|segment| effort_of(segment).is_none())
        .map(str::to_owned)
        .collect();
    (Some((*word).to_owned()), rest)
}

/// The effort word of one whole segment: `W`, `W effort` or `reasoning effort W`.
fn effort_of(segment: &str) -> Option<&str> {
    let word = segment
        .strip_prefix("reasoning effort ")
        .or_else(|| segment.strip_suffix(" effort"))
        .unwrap_or(segment);
    crate::harness_state::is_effort_word(word).then_some(word)
}

impl Cell {
    /// The citation as the source wrote it.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Whether every field keeps its grammar: what the adapter produces and the store admits.
    fn well_formed(&self) -> bool {
        let optional = [&self.version, &self.dataset, &self.unit, &self.harness];
        let present = |text: &str| !text.trim().is_empty() && text.len() <= TEXT_MAX;
        is_model(&self.model)
            && present(&self.name)
            && is_decimal(&self.value)
            && optional.into_iter().flatten().all(|text| present(text))
            && self.conditions.iter().all(|text| present(text))
            && self.source.len() <= TEXT_MAX
            && self
                .effort
                .as_deref()
                .is_none_or(crate::harness_state::is_effort_word)
            && self.measured.as_deref().is_none_or(is_date)
    }

    /// Whether the cell is of Artificial Analysis origin, by its citation's host or by a name.
    fn is_excluded(&self) -> bool {
        let named = [
            Some(&self.name),
            self.harness.as_ref(),
            self.dataset.as_ref(),
            self.version.as_ref(),
            self.unit.as_ref(),
        ];
        citation(&self.source).is_some_and(|shown| is_aa_host(&shown.host))
            || named.into_iter().flatten().any(|text| names_aa(text))
            || self.conditions.iter().any(|text| names_aa(text))
    }

    /// Whether the store may hold and show this cell: the adapter's own rules again.
    pub(super) fn admissible(&self) -> bool {
        self.well_formed() && citation(&self.source).is_some() && !self.is_excluded()
    }

    /// The exact `(namespace, id)` the cell is about.
    pub(super) fn is_about(&self, namespace: &str, id: &str) -> bool {
        self.model.split_once('/') == Some((namespace, id))
    }
}

/// A JSON number of at most [`SCORE_MAX`] bytes.
fn is_decimal(text: &str) -> bool {
    text.len() <= SCORE_MAX
        && matches!(crate::json::parse_verbatim(text), Ok(Value::Raw(number)) if number == text)
}

/// A JSON number of at most [`SCORE_MAX`] bytes without an exponent.
fn is_plain_decimal(text: &str) -> bool {
    is_decimal(text) && !text.contains(['e', 'E'])
}

/// `YYYY-MM-DD` or `YYYY-MM`, a real day or month.
fn is_date(text: &str) -> bool {
    let day = match text.len() {
        7 => format!("{text}-01"),
        10 => text.to_owned(),
        _ => return false,
    };
    crate::time::Timestamp::parse(&format!("{day}T00:00:00Z")).is_some()
}

/// Whether `text` says "Artificial Analysis" or holds the whole token `AA`, in any case.
fn names_aa(text: &str) -> bool {
    text.to_lowercase().contains("artificial analysis")
        || text
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|token| token.eq_ignore_ascii_case("aa"))
}

/// Whether `host`, lower-case, is artificialanalysis.ai or under it, a root dot aside.
fn is_aa_host(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    host == "artificialanalysis.ai" || host.ends_with(".artificialanalysis.ai")
}

/// What the picture shows of a citation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The host, lower-case.
    pub host: String,
    /// `:` and the port, when one is written.
    pub port: String,
    /// The path, without query or fragment.
    pub path: String,
}

impl std::fmt::Display for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}{}", self.host, self.port, self.path)
    }
}

/// The shown origin of an https citation, or `None` for one the adapter drops: not an https URI
/// of at most [`CITATION_MAX`] bytes, userinfo, no host, or a host outside the display policy
/// (a name of letters, digits, `-` and `.`, or a bracketed IPv6 address). A percent escape in a
/// host is refused: it would spell a name the origin rules could not see.
#[must_use]
pub fn citation(url: &str) -> Option<Shown> {
    let rest = url.strip_prefix("https://")?;
    if url.len() > CITATION_MAX || !is_uri(rest) {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let (name, after) = if let Some(inner) = authority.strip_prefix('[') {
        let (address, after) = inner.split_once(']')?;
        address.parse::<Ipv6Addr>().ok()?;
        (format!("[{address}]"), after)
    } else {
        let end = authority.find(':').unwrap_or(authority.len());
        let (name, after) = authority.split_at(end);
        if !is_host(name) {
            return None;
        }
        (name.to_owned(), after)
    };
    let port = match after.strip_prefix(':') {
        None if after.is_empty() => String::new(),
        Some(port) if port.parse::<u16>().is_ok() && port.bytes().all(|b| b.is_ascii_digit()) => {
            format!(":{port}")
        }
        _ => return None,
    };
    if tail.contains(['[', ']']) {
        return None;
    }
    let path = tail.split(['?', '#']).next().unwrap_or_default();
    Some(Shown {
        host: name.to_ascii_lowercase(),
        port,
        path: path.to_owned(),
    })
}

/// RFC 3986 characters only, every `%` followed by two hex digits, `#` at most once.
fn is_uri(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    let known =
        |byte: u8| byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&byte);
    let escaped = |at: usize| {
        let hex = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_hexdigit);
        hex(at + 1) && hex(at + 2)
    };
    rest.matches('#').count() <= 1
        && bytes
            .iter()
            .enumerate()
            .all(|(at, &byte)| known(byte) && (byte != b'%' || escaped(at)))
}

/// Labels of letters, digits and `-`, none empty, one root dot allowed.
fn is_host(name: &str) -> bool {
    let name = name.strip_suffix('.').unwrap_or(name);
    !name.is_empty()
        && name.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

#[cfg(test)]
mod driver_tests;
