//! `ae profiles picture` (#257 P1): every profile of the GLOBAL `[profiles]` section with its
//! configured model, effort and client, the shipped catalog's list price and limits, and the
//! human's own `[profile_notes]` rows ([`crate::profile_notes`]). With the global opt-in
//! `[workspace] profile_sources = models.dev` (P2a) it also shows the measurements the evidence
//! store holds for a profile's exact model and effort; `ae profiles refresh` fills that store.
//!
//! ADVICE ONLY. The picture reads the selected global config file, the compiled catalog and, for
//! an enabled source, the evidence store; nothing else: no project config, session, caller pane,
//! tmux server or vendor. It starts no process and writes nothing, and no launch, spawn, reseat,
//! admission, rule 11 or spend decision reads its answer. `[admission]` and `[roles]` are read
//! only to say whether `--for` names a declared role; they make no statement here. `--for`
//! annotates: a matching manual avoid leads that profile's lines, and nothing is filtered or
//! reordered. A measurement makes no statement either.
//!
//! The refresh is the one leg that reaches a vendor: [`store`] owns its transaction, [`fetch`] its
//! one GET, [`modelsdev`] the body.
//!
//! Every config, catalog, vendor and note text is hostile on the way out: ONE boundary, [`inert`],
//! turns each control, bidi, separator and invisible format character into a visible `\u{…}`
//! escape on every stdout and stderr line, so one value stays on one terminal line.

mod fetch;
pub mod modelsdev;
pub mod store;

use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use crate::catalog::{Key, Limit, Listing, Rates, Request};
use crate::config::IdentityConfig;
use crate::profile::{Fact, Facts};
use crate::profile_notes::{Field, Notes, Origin, Row};

use modelsdev::Cell;

/// The usage line of every argument refusal.
pub const USAGE: &str = "usage: ae profiles picture [--for <role>]";

/// What `ae profiles picture --help` prints.
pub const HELP: &str = "usage: ae profiles picture [--for <role>]

Show every profile of the global [profiles] section: its configured model, effort and
client, the shipped catalog's list price and limits, and your own [profile_notes] rows.
With --for <role>, a profile whose manual avoid= names the role leads with that caution;
nothing is filtered or reordered.

With [workspace] profile_sources = models.dev, measurements of a profile's exact model
and effort that ae profiles refresh stored are shown too, under their source's conditions.

Advice only: it reads the global config and the evidence store, asks no vendor, starts no
process and writes nothing; no launch, spawn or reseat reads it.
";

/// The usage line of every refresh refusal.
pub const REFRESH_USAGE: &str = "usage: ae profiles refresh [models.dev]";

/// What `ae profiles refresh --help` prints.
pub const REFRESH_HELP: &str = "usage: ae profiles refresh [models.dev]

Ask the sources that the global [workspace] profile_sources names (models.dev) for their
measurements and store them under the state root for ae profiles picture. A source that is
not named is off and is never asked.

The next request is 24 h after a 200 or a valid 304 and at least 6 h after a failure, after a
429 as long as it asks for, 48 h at most; there is no force flag. A source or store failure
is reported, keeps the last result and exits 0.
";

/// The one source, and the key that opts in.
const MODELS_DEV: &str = "models.dev";
const SOURCES_KEY: &str = "profile_sources";

const ADVICE: &str = "Advice only: no launch, spawn, reseat or config reads it.";
const MEASURED: &str =
    "Benchmark lines are measurements under their source's own conditions, never a role statement.";
const NO_STATEMENT: &str = "good for: no statement";
const NO_ROW: &str = "no exact catalog row";
const EXIT_FAILED: u8 = 1;

/// What the words after `profiles picture` ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    /// `-h` or `--help` anywhere.
    Help,
    /// The picture.
    Ask(Ask),
}

/// The picture's one option.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ask {
    /// The role `--for` annotates.
    pub role: Option<String>,
}

/// Read the words after `profiles picture`, before any file is named.
///
/// # Errors
///
/// The refusal to print: an unknown or repeated argument, a missing value or a value that is no
/// role word.
pub fn parse_args(words: &[String]) -> Result<Parsed, String> {
    if words.iter().any(|word| word == "-h" || word == "--help") {
        return Ok(Parsed::Help);
    }
    let mut role = None;
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        if word != "--for" {
            return Err(format!("unknown argument: {word}"));
        }
        let Some(value) = rest.next() else {
            return Err("--for needs a value".to_owned());
        };
        if !crate::admission::is_role(value) {
            return Err(format!("{value:?} is not a role word"));
        }
        if role.replace(value.clone()).is_some() {
            return Err("--for is given twice".to_owned());
        }
    }
    Ok(Parsed::Ask(Ask { role }))
}

/// The argument refusal, both lines, through the output boundary.
#[must_use]
pub fn refusal(why: &str) -> String {
    format!(
        "{}\n{USAGE}\n",
        inert(&format!("ae profiles picture: {why}"))
    )
}

/// What the words after `profiles refresh` ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshParsed {
    /// `-h` or `--help` anywhere.
    Help,
    /// Every enabled source; models.dev is the one there is.
    Ask,
}

/// Read the words after `profiles refresh`, before any file is named.
///
/// # Errors
///
/// The refusal to print: an unknown source or argument, or a second operand.
pub fn parse_refresh_args(words: &[String]) -> Result<RefreshParsed, String> {
    if words.iter().any(|word| word == "-h" || word == "--help") {
        return Ok(RefreshParsed::Help);
    }
    match words {
        [] => Ok(RefreshParsed::Ask),
        [source] if source == MODELS_DEV => Ok(RefreshParsed::Ask),
        [word] => Err(format!("unknown source or argument: {word}")),
        _ => Err("one source at most".to_owned()),
    }
}

/// The refresh's argument refusal, both lines, through the output boundary.
#[must_use]
pub fn refresh_refusal(why: &str) -> String {
    format!(
        "{}\n{REFRESH_USAGE}\n",
        inert(&format!("ae profiles refresh: {why}"))
    )
}

/// Refresh the enabled source into the store under `root` and say what happened.
///
/// # Errors
///
/// Returns an I/O error only when an output stream cannot be written.
pub fn run_refresh(
    shape: &crate::shape::Shape,
    root: &Path,
    global: &Path,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let enabled = crate::config::read_present(global)
        .map_err(|why| why.to_string())
        .and_then(|text| {
            let text = text.unwrap_or_default();
            crate::config::parse_identity_layers(&[(global, &text)])
                .map_err(|why| why.to_string())?;
            opted_in(global, &text)
        });
    let told = match enabled {
        Ok(true) => refreshed(shape, root),
        Ok(false) => format!("off ({NOT_NAMED})"),
        Err(why) => {
            writeln!(err, "{}", inert(&format!("ae profiles refresh: {why}")))?;
            return Ok(EXIT_FAILED);
        }
    };
    writeln!(out, "{}", inert(&format!("{MODELS_DEV}: {told}")))?;
    Ok(0)
}

/// One refresh over the real endpoint, disk and clock, in words.
fn refreshed(shape: &crate::shape::Shape, root: &Path) -> String {
    let endpoint = match fetch::endpoint(shape) {
        Ok(endpoint) => endpoint,
        Err(why) => return format!("refused: {why}"),
    };
    let began = std::time::Instant::now();
    let clock = store::Clock {
        wall: &|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
        },
        steady: &|| began.elapsed(),
    };
    told(&store::refresh_with(
        root,
        &endpoint,
        &store::Disk,
        &clock,
        |etag| fetch::get(&endpoint, etag),
    ))
}

fn told(done: &store::Refresh) -> String {
    let until = |at: i64| crate::time::Timestamp::from_epoch(at);
    match done {
        store::Refresh::Refused(why) => format!("refused: {why}"),
        store::Refresh::Busy => "skipped: another refresh holds the evidence lock".to_owned(),
        store::Refresh::NotDue(at) => format!("not due until {}", until(*at)),
        store::Refresh::Late(at) => format!(
            "not sent: the reservation took too long, its attempt is spent; next not before {}",
            until(*at)
        ),
        store::Refresh::Asked { kept: false, .. } => {
            "the result could not be written; the attempt stays spent and the last result held"
                .to_owned()
        }
        store::Refresh::Asked {
            outcome,
            cells,
            dropped: [malformed, uncited, excluded],
            next_due,
            kept: true,
        } => {
            let outcome_word = outcome.slug();
            let next = until(*next_due);
            match outcome {
                store::Outcome::Ok => format!(
                    "{outcome_word}: {cells} cells ({malformed} malformed, {uncited} uncited and \
                     {excluded} Artificial Analysis rows dropped); next not before {next}"
                ),
                store::Outcome::NotModified => {
                    format!("{outcome_word}: {cells} cells; next not before {next}")
                }
                store::Outcome::Reserved | store::Outcome::Failed(_) => {
                    format!("{outcome_word}; the last result is kept; next not before {next}")
                }
            }
        }
    }
}

const NOT_NAMED: &str = "the global [workspace] profile_sources does not name it";

/// Whether the global config `text` read from `file` names models.dev as a source.
fn opted_in(file: &Path, text: &str) -> Result<bool, String> {
    let named = crate::config::workspace_key_in(file, text, SOURCES_KEY)?;
    Ok(named.is_some_and(|words| words.split(',').any(|word| word.trim() == MODELS_DEV)))
}

/// What the picture may show of models.dev.
enum Source {
    /// Not named, and why that is not more.
    Off(&'static str),
    /// No record, or none for this endpoint and no attempt either.
    Unfetched,
    /// The store or the endpoint is refused, and why.
    Refused(&'static str),
    /// A record, read for `endpoint` at `now`.
    Held {
        record: Box<store::Record>,
        endpoint: String,
        now: i64,
    },
}

impl Source {
    /// The source of the global config `text` over the store under `root`.
    fn of(file: &Path, text: &str, read: impl FnOnce() -> Self) -> Self {
        match opted_in(file, text) {
            Ok(true) => read(),
            Ok(false) => Self::Off(NOT_NAMED),
            Err(_) => Self::Off("its profile_sources entry is unreadable"),
        }
    }

    fn stored(endpoint: Result<String, &'static str>, root: &Path, now: i64) -> Self {
        let endpoint = match endpoint {
            Ok(endpoint) => endpoint,
            Err(why) => return Self::Refused(why),
        };
        match store::read(root) {
            store::Held::Absent => Self::Unfetched,
            store::Held::Refused(why) => Self::Refused(why),
            store::Held::Record(record) => Self::Held {
                record,
                endpoint,
                now,
            },
        }
    }

    /// The header line's words.
    fn header(&self) -> String {
        match self {
            Self::Off(why) => format!("off ({why})"),
            Self::Unfetched => "not fetched yet (ae profiles refresh)".to_owned(),
            Self::Refused(why) => format!("refused: {why}"),
            Self::Held {
                record,
                endpoint,
                now,
            } => {
                let outcome = record.outcome.slug();
                match record.good_of(endpoint) {
                    Some(good) => format!("{outcome}, fetched {}", aged(good.fetched_at, *now)),
                    None => format!("{outcome}, no result of this endpoint"),
                }
            }
        }
    }

    /// The cells the picture may match.
    fn good(&self) -> Option<&store::Good> {
        match self {
            Self::Held {
                record, endpoint, ..
            } => record.good_of(endpoint),
            Self::Off(_) | Self::Unfetched | Self::Refused(_) => None,
        }
    }
}

/// How long ago `at` was, stale past [`store::STALE_AFTER`] or in the future.
fn aged(at: i64, now: i64) -> String {
    let age = now.saturating_sub(at);
    let words = match age {
        ..0 => return "in the future by this clock; stale".to_owned(),
        0..3600 => format!("{}m ago", age / 60),
        3600..172_800 => format!("{}h ago", age / 3600),
        _ => format!("{}d ago", age / 86_400),
    };
    if age > store::STALE_AFTER {
        format!("{words}; stale")
    } else {
        words
    }
}

/// Print the picture of the global config at `global`, with the evidence under `root`. An absent
/// config file is an empty config.
///
/// # Errors
///
/// Returns an I/O error only when an output stream cannot be written.
pub fn run(
    shape: &crate::shape::Shape,
    root: &Path,
    global: &Path,
    home: Option<&Path>,
    ask: &Ask,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let picture = crate::config::read_present(global)
        .map_err(|why| why.to_string())
        .and_then(|text| {
            let text = text.unwrap_or_default();
            let source = Source::of(global, &text, || {
                let now = crate::time::Timestamp::now().epoch();
                Source::stored(fetch::endpoint(shape), root, now)
            });
            drawn(global, &text, ask.role.as_deref(), home, &source)
        });
    match picture {
        Ok(picture) => {
            write!(out, "{picture}")?;
            Ok(0)
        }
        Err(why) => {
            writeln!(err, "{}", inert(&format!("ae profiles picture: {why}")))?;
            Ok(EXIT_FAILED)
        }
    }
}

/// The picture of the global config `text` read from `file`, with no evidence store, every line
/// already through [`inert`]. `home` is the `HOME` a `$HOME`-rooted client path expands under.
///
/// # Errors
///
/// The identity config is invalid, or the text is not config text.
pub fn picture_in(
    file: &Path,
    text: &str,
    role: Option<&str>,
    home: Option<&Path>,
) -> Result<String, String> {
    let source = Source::of(file, text, || Source::Unfetched);
    drawn(file, text, role, home, &source)
}

fn drawn(
    file: &Path,
    text: &str,
    role: Option<&str>,
    home: Option<&Path>,
    source: &Source,
) -> Result<String, String> {
    let cfg =
        crate::config::parse_identity_layers(&[(file, text)]).map_err(|why| why.to_string())?;
    let policy = crate::admission::parse_in(file, text, &[])?;
    let notes = crate::profile_notes::parse_in(file, text)?;
    let mut picture = Text::default();
    match role {
        Some(role) => picture.line(&format!("Profile picture: role={role}. {ADVICE}")),
        None => picture.line(&format!("Profile picture. {ADVICE}")),
    }
    picture.line(&format!(
        "Catalog snapshot {} gives list price and limits; manual rows come from the global [profile_notes].",
        crate::catalog::SNAPSHOT_DATE
    ));
    picture.line(&format!("Sources: {MODELS_DEV} {}", source.header()));
    if source.good().is_some() {
        picture.line(MEASURED);
    }
    if let Some(role) = role
        && !policy.known_roles().contains(role)
    {
        picture.line(&format!(
            "Role {role} is not declared: no [roles] key and no usable [admission] roles= names it."
        ));
    }
    if cfg.profiles.is_empty() {
        picture.line("no configured profiles");
    }
    for (name, _) in &cfg.profiles {
        let row = notes.row(name).and_then(|row| row.as_ref().ok());
        block(&mut picture, &cfg, name, row, role, home, source);
    }
    diagnostics(&mut picture, &cfg, &notes);
    Ok(picture.0)
}

/// Text whose every line passed [`inert`].
#[derive(Default)]
struct Text(String);

impl Text {
    fn line(&mut self, text: &str) {
        let _ = writeln!(self.0, "{}", inert(text));
    }
}

/// One profile: its header, the manual statements, the catalog facts, cost and speed.
fn block(
    picture: &mut Text,
    cfg: &IdentityConfig,
    name: &str,
    row: Option<&Row>,
    role: Option<&str>,
    home: Option<&Path>,
    source: &Source,
) {
    let (facts, key) = crate::profile::pictured(cfg, name, home);
    let client = facts.client.known().map_or_else(
        || "client unknown".to_owned(),
        |label| format!("client={label}"),
    );
    picture.line(&format!(
        "{name}  {} {}  {client}",
        stated(&facts.model, "model"),
        stated(&facts.effort, "effort")
    ));
    for line in statements(row, role) {
        picture.line(&format!("  {line}"));
    }
    picture.line(&format!(
        "  {}",
        catalog_line(&key, crate::catalog::listing)
    ));
    picture.line(&format!("  {}", cost_and_speed(row)));
    if let Some(good) = source.good() {
        for line in cells(&good.cells, &facts, &key, crate::catalog::listing) {
            picture.line(&format!("  {line}"));
        }
    }
}

/// The cells of one profile's exact catalog pair and known effort, one line each, or why there
/// is none. `lookup` is the catalog.
fn cells<'a>(
    held: &[Cell],
    facts: &Facts,
    key: &Result<Key, &'static str>,
    lookup: impl Fn(Request<'_>) -> Listing<'a>,
) -> Vec<String> {
    let unmatched = |why: &str| vec![format!("{MODELS_DEV}: unmatched ({why})")];
    let key = match key {
        Ok(key) => key,
        Err(why) => return unmatched(why),
    };
    let pair = match lookup(key.request()) {
        Listing::List(row) => (row.namespace, row.id),
        Listing::RoutePrice(row) => match row.canonical {
            Some(pair) => pair,
            None => return unmatched("the route names no canonical model"),
        },
        Listing::None => return unmatched(NO_ROW),
        Listing::Several(_) => return unmatched("ambiguous catalog rows"),
    };
    let Some(effort) = facts.effort.known() else {
        return unmatched("effort unknown");
    };
    let model: Vec<&Cell> = held
        .iter()
        .filter(|cell| cell.is_about(pair.0, pair.1))
        .collect();
    let lines: Vec<String> = model
        .iter()
        .filter(|cell| cell.effort.as_ref() == Some(effort))
        .map(|cell| cell_line(cell))
        .collect();
    if !lines.is_empty() {
        return lines;
    }
    match model.len() {
        0 => unmatched(&format!("no cell of {}/{}", pair.0, pair.1)),
        count => unmatched(&format!("{count} cells of other or unstated efforts")),
    }
}

fn cell_line(cell: &Cell) -> String {
    let mut line = cell.name.clone();
    if let Some(version) = &cell.version {
        let _ = write!(line, " {version}");
    }
    if let Some(dataset) = &cell.dataset {
        let _ = write!(line, " [{dataset}]");
    }
    let _ = write!(line, "  {}", cell.value);
    if let Some(unit) = &cell.unit {
        let _ = write!(line, " {unit}");
    }
    let harness = cell.harness.as_deref().unwrap_or("unstated");
    let cited = modelsdev::citation(cell.source())
        .map_or_else(|| "no citation".to_owned(), |shown| shown.to_string());
    let measured = cell.measured.as_deref().unwrap_or("undated");
    line.push_str("  [");
    for condition in &cell.conditions {
        let _ = write!(line, "{condition}; ");
    }
    let _ = write!(
        line,
        "harness {harness}]  {MODELS_DEV} <- {cited} {measured}"
    );
    line
}

/// A fact as the header shows it.
fn stated(fact: &Fact<String>, what: &str) -> String {
    match fact {
        Fact::Known(value, _) => value.clone(),
        Fact::Unknown(_) => format!("{what} unknown"),
        Fact::Ambiguous(values) => format!("{what} ambiguous ({})", values.join(", ")),
    }
}

/// Who wrote a field.
fn source(origin: &Origin) -> String {
    match origin {
        Origin::Own => "manual".to_owned(),
        Origin::Like(base) => format!("manual via like={base}"),
    }
}

/// Who wrote a role field, and when it was checked.
fn dated<T>(field: &Field<T>) -> String {
    match &field.checked {
        Some(day) => format!("{}, checked {day}", source(&field.origin)),
        None => format!("{}, undated", source(&field.origin)),
    }
}

/// Who wrote a free-text field: an own one is `manual`; an inherited one names its base and
/// keeps the base's date, as every inherited field does.
fn free(field: &Field<String>) -> String {
    match field.origin {
        Origin::Own => source(&field.origin),
        Origin::Like(_) => dated(field),
    }
}

fn roles(field: &Field<std::collections::BTreeSet<String>>) -> String {
    field
        .value
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The manual statements of one profile, in their fixed order: the `--for` caution, good,
/// avoid, then a note no role line carries. A note rides on the first role line of its own
/// origin, so its source and date stay its own.
fn statements(row: Option<&Row>, role: Option<&str>) -> Vec<String> {
    let mut lines = Vec::new();
    let avoid = row.and_then(|row| row.avoid.as_ref());
    if let (Some(role), Some(avoid)) = (role, avoid)
        && avoid.value.contains(role)
    {
        lines.push(format!("avoid for {role} ({})", source(&avoid.origin)));
    }
    let Some(row) = row else {
        lines.push(NO_STATEMENT.to_owned());
        return lines;
    };
    let mut note = row.note.as_ref();
    let mut carried = |origin: &Origin| {
        note.take_if(|field| field.origin == *origin)
            .map_or_else(String::new, |field| format!(": \"{}\"", field.value))
    };
    if let Some(good) = &row.good {
        let note = carried(&good.origin);
        lines.push(format!("good for: {} ({}{note})", roles(good), dated(good)));
    }
    if let Some(avoid) = &row.avoid {
        let note = carried(&avoid.origin);
        lines.push(format!(
            "avoid for: {} ({}{note})",
            roles(avoid),
            dated(avoid)
        ));
    }
    if row.good.is_none() && row.avoid.is_none() {
        lines.push(NO_STATEMENT.to_owned());
    }
    if let Some(note) = note {
        lines.push(format!("note ({}): \"{}\"", free(note), note.value));
    }
    lines
}

/// The manual cost, if any, and the manual speed or that no source states one.
fn cost_and_speed(row: Option<&Row>) -> String {
    let mut facts = Vec::new();
    if let Some(cost) = row.and_then(|row| row.cost.as_ref()) {
        facts.push(format!("cost: \"{}\" ({})", cost.value, free(cost)));
    }
    match row.and_then(|row| row.speed.as_ref()) {
        Some(speed) => facts.push(format!("speed: \"{}\" ({})", speed.value, free(speed))),
        None => facts.push("speed: no source".to_owned()),
    }
    facts.join("; ")
}

/// Price and limits of ONE catalog row, named, or why there is none. `lookup` is the catalog.
fn catalog_line<'a>(
    key: &Result<Key, &'static str>,
    lookup: impl Fn(Request<'_>) -> Listing<'a>,
) -> String {
    let key = match key {
        Ok(key) => key,
        Err(why) => return format!("price unknown ({why}); limit unknown"),
    };
    match lookup(key.request()) {
        Listing::List(row) => {
            let named = match key {
                Key::Route { namespace, id } => {
                    format!(
                        "native {}/{} for route {namespace}/{id}",
                        row.namespace, row.id
                    )
                }
                Key::Native(_) | Key::Provider { .. } => format!("{}/{}", row.namespace, row.id),
            };
            format!(
                "list price {} ({named}); {}",
                rates(row.rates),
                limits(row.limit)
            )
        }
        Listing::RoutePrice(row) => format!(
            "route price {} (route {}/{}); {}",
            rates(row.rates),
            row.namespace,
            row.id,
            limits(row.limit)
        ),
        Listing::None => format!("price unknown ({NO_ROW}); limit unknown"),
        Listing::Several(rows) => {
            let named: Vec<String> = rows
                .iter()
                .map(|row| format!("{}/{}", row.namespace, row.id))
                .collect();
            format!(
                "price unknown (ambiguous: {}); limit unknown",
                named.join(", ")
            )
        }
    }
}

fn rates(rates: Rates) -> String {
    format!("{} in / {} out per 1M", usd(rates.input), usd(rates.output))
}

/// A micro-USD rate per million tokens as USD; a listed zero is `$0`, an unlisted one unknown.
fn usd(micros: Option<u64>) -> String {
    let Some(micros) = micros else {
        return "unknown".to_owned();
    };
    let (whole, part) = (micros / 1_000_000, micros % 1_000_000);
    if part == 0 {
        format!("${whole}")
    } else {
        let part = format!("{part:06}");
        format!("${whole}.{}", part.trim_end_matches('0'))
    }
}

fn limits(limit: Limit) -> String {
    let count = |value: Option<u64>| value.map_or_else(|| "unknown".to_owned(), |n| n.to_string());
    format!(
        "limit {} ctx / {} in / {} out",
        count(limit.context),
        count(limit.input),
        count(limit.output)
    )
}

/// The most characters of a profile key a diagnostic shows; its config line keeps it apart.
const KEY_SHOWN: usize = 64;

/// A `[profile_notes]` key as a diagnostic names it: clipped, with its config line.
fn keyed(key: &str, line: usize) -> String {
    let mut shown: String = key.chars().take(KEY_SHOWN).collect();
    if shown.len() < key.len() {
        shown.push('…');
    }
    format!("{shown} (line {line})")
}

/// One line per void row, per row of an unconfigured profile and per stray key.
fn diagnostics(picture: &mut Text, cfg: &IdentityConfig, notes: &Notes) {
    for (name, line, row) in notes.rows() {
        let named = keyed(name, line);
        match row {
            Err(why) => picture.line(&format!("note: [profile_notes] {named}: {why}")),
            Ok(_) if cfg.profile(name).is_none() => picture.line(&format!(
                "note: [profile_notes] {named} names no profile in [profiles]"
            )),
            Ok(_) => {}
        }
    }
    for stray in notes.strays() {
        picture.line(&format!("note: {stray}"));
    }
}

/// `text` with every character that could hide, reorder or break a terminal line as a visible
/// `\u{…}` escape: each control (C0, DEL, C1, newline and tab included), the soft hyphen, the
/// bidi controls, the zero-width and invisible format characters, the line and paragraph
/// separators, the interlinear annotation and shorthand format controls, and the tag characters.
/// A backslash stays as written.
pub(crate) fn inert(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if hidden(ch) {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(ch));
        } else {
            out.push(ch);
        }
    }
    out
}

fn hidden(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{00ad}'
                | '\u{061c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{catalog_line, inert, usd};
    use crate::catalog::{Kind, Limit, Listing, Model, Rates, listing, listing_in};
    use crate::profile::pictured;

    /// UAX #9's `Bidi_Control` set, the zero-width and invisible format points, the line and
    /// paragraph separators and the shorthand format controls, typed from the Unicode
    /// character database, not from [`super::hidden`]; plus C0, DEL and C1 samples.
    const ORACLE: &[char] = &[
        '\u{0}',
        '\u{7}',
        '\u{9}',
        '\u{a}',
        '\u{d}',
        '\u{1b}',
        '\u{7f}',
        '\u{85}',
        '\u{9b}',
        '\u{061c}',
        '\u{200e}',
        '\u{200f}',
        '\u{202a}',
        '\u{202b}',
        '\u{202c}',
        '\u{202d}',
        '\u{202e}',
        '\u{2066}',
        '\u{2067}',
        '\u{2068}',
        '\u{2069}',
        '\u{200b}',
        '\u{200c}',
        '\u{200d}',
        '\u{2060}',
        '\u{feff}',
        '\u{00ad}',
        '\u{2028}',
        '\u{2029}',
        '\u{1bca0}',
        '\u{1bca1}',
        '\u{1bca2}',
        '\u{1bca3}',
        '\u{e0001}',
        '\u{e0041}',
    ];

    #[test]
    fn the_boundary_escapes_every_oracle_point_and_keeps_plain_text() {
        for ch in ORACLE {
            let shown = inert(&format!("a{ch}b"));
            assert!(!shown.contains(*ch), "{ch:?} survived: {shown:?}");
            assert_eq!(shown, format!("a\\u{{{:x}}}b", u32::from(*ch)), "{ch:?}");
        }
        for plain in [
            "für Größe 中文 ✓",
            r"before\n[admission] after",
            "$0.15 in / $0.6 out",
        ] {
            assert_eq!(inert(plain), plain);
        }
    }

    #[test]
    fn usd_keeps_zero_apart_from_unknown_and_cuts_trailing_zeros() {
        for (micros, shown) in [
            (None, "unknown"),
            (Some(0), "$0"),
            (Some(150_000), "$0.15"),
            (Some(600_000), "$0.6"),
            (Some(1_250_000), "$1.25"),
            (Some(4_000_000), "$4"),
            (Some(1), "$0.000001"),
        ] {
            assert_eq!(usd(micros), shown);
        }
    }

    fn native(namespace: &'static str, rates: u64, context: u64) -> Model {
        Model {
            kind: Kind::Native,
            namespace,
            id: "dup-x",
            lab: None,
            canonical: None,
            efforts: &[],
            rates: Rates {
                input: Some(rates),
                cache_write: None,
                cache_read: None,
                output: Some(rates * 5),
            },
            limit: Limit {
                context: Some(context),
                input: None,
                output: Some(context / 8),
            },
        }
    }

    fn line_of(config: &str, profile: &str, rows: &[Model]) -> String {
        let cfg =
            crate::config::parse_identity_layers(&[(Path::new("config"), config)]).expect("config");
        let (_, key) = pictured(&cfg, profile, None);
        catalog_line(&key, |request| listing_in(rows, request))
    }

    /// Driver requirement 1: a bare id under two native rows is ambiguous in either row order,
    /// with no price and no limits; an exact provider request still selects its one row.
    #[test]
    fn a_bare_id_under_two_native_rows_is_ambiguous_in_either_order() {
        let config =
            "[profiles]\nbare = codex -m dup-x\nnamed = muse --provider beta --model dup-x\n";
        let forward = [
            native("alpha", 2_000_000, 400_000),
            native("beta", 7_000_000, 900_000),
        ];
        let reverse = [forward[1], forward[0]];
        for rows in [&forward, &reverse] {
            let bare = line_of(config, "bare", rows);
            assert!(bare.starts_with("price unknown (ambiguous: "), "{bare}");
            assert!(
                bare.contains("alpha/dup-x") && bare.contains("beta/dup-x"),
                "{bare}"
            );
            assert!(
                bare.ends_with("; limit unknown") && !bare.contains('$'),
                "{bare}"
            );
            assert_eq!(
                line_of(config, "named", rows),
                "list price $7 in / $35 out per 1M (beta/dup-x); limit 900000 ctx / unknown in / 112500 out"
            );
        }
    }

    /// Driver requirement 2: an explicit provider keeps its exact native row; another or an
    /// unknown provider prices nothing, though the bare id alone matches one row.
    #[test]
    fn a_named_provider_selects_only_its_own_native_row() {
        let config = "[profiles]\n\
                      meta = muse --provider meta --model muse-spark-1.3\n\
                      google = muse --provider google --model muse-spark-1.3\n\
                      fixture = muse --provider fixture --model muse-spark-1.3\n\
                      bare = muse --model muse-spark-1.3\n";
        let cfg =
            crate::config::parse_identity_layers(&[(Path::new("config"), config)]).expect("config");
        let line = |profile| catalog_line(&pictured(&cfg, profile, None).1, listing);
        let priced = "list price $1.25 in / $4.25 out per 1M (meta/muse-spark-1.3); \
                      limit 1048576 ctx / unknown in / 131072 out";
        assert_eq!(line("meta"), priced);
        assert_eq!(line("bare"), priced, "the bare id is one native row");
        for other in ["google", "fixture"] {
            assert_eq!(
                line(other),
                "price unknown (no exact catalog row); limit unknown",
                "{other}"
            );
        }
        assert!(matches!(
            listing(crate::catalog::Request::Native("muse-spark-1.3")),
            Listing::List(_)
        ));
    }

    /// Commands reference "Catalog": a route word whose exact route row is missing has no row,
    /// shown as `price unknown (no exact catalog row)`, never as ambiguous and never as the
    /// native row of its bare id, though one exists.
    #[test]
    fn a_route_word_without_its_route_row_is_no_row() {
        let config = "[profiles]\nmissing = opencode --model opencode-go/dup-x#high\n";
        let elsewhere = Model {
            kind: Kind::Route,
            namespace: "other-go",
            canonical: Some(("alpha", "dup-x")),
            ..native("alpha", 2_000_000, 400_000)
        };
        let rows = [native("alpha", 2_000_000, 400_000), elsewhere];
        assert_eq!(
            line_of(config, "missing", &rows),
            "price unknown (no exact catalog row); limit unknown"
        );
    }

    /// Commands reference "Statements": only `good=` and `avoid=` make a statement, and the
    /// line says `good for: no statement` only for a row with neither list.
    #[test]
    fn no_statement_shows_only_for_a_row_with_neither_list() {
        let config = "[profiles]\n\
                      keen = codex -m dup-x\n\
                      wary = codex -m dup-x\n\
                      mute = codex -m dup-x\n\
                      [profile_notes]\n\
                      keen = good=build\n\
                      wary = avoid=build\n\
                      mute = cost=\"flat\"\n";
        let picture = drawn(config);
        let silent = "  good for: no statement";
        for name in ["keen", "wary"] {
            assert!(
                !block(&picture, name).contains(&silent),
                "{name}: {picture}"
            );
        }
        assert!(block(&picture, "mute").contains(&silent), "{picture}");
    }

    /// The picture of the global config `text`, with no role and no `HOME`.
    fn drawn(text: &str) -> String {
        super::picture_in(Path::new("config"), text, None, None).expect("picture")
    }

    /// The indented lines of profile `name`'s block; the block must exist.
    #[track_caller]
    fn block<'p>(picture: &'p str, name: &str) -> Vec<&'p str> {
        let header = format!("{name}  ");
        let mut lines = picture.lines();
        assert!(
            lines.by_ref().any(|line| line.starts_with(&header)),
            "no {name} block: {picture}"
        );
        lines.take_while(|line| line.starts_with("  ")).collect()
    }

    /// spec.md "Manual rows": an inherited field shows its source and the base date, cost, speed
    /// and a lone note included; the base's own free text stays `(manual)`, and a base without a
    /// date hands down `undated`.
    #[test]
    fn inherited_free_text_keeps_the_base_source_and_date() {
        let config = "[profiles]\n\
                      base = codex -m dup-x\n\
                      heir = codex -m dup-x\n\
                      plain = codex -m dup-x\n\
                      kin = codex -m dup-x\n\
                      [profile_notes]\n\
                      base = cost=\"plan\" speed=\"slow\" note=\"n\" checked=2026-09-10\n\
                      heir = like=base\n\
                      plain = cost=\"flat\"\n\
                      kin = like=plain\n";
        let picture = drawn(config);
        assert_eq!(
            block(&picture, "base"),
            [
                "  good for: no statement",
                "  note (manual): \"n\"",
                "  price unknown (no exact catalog row); limit unknown",
                "  cost: \"plan\" (manual); speed: \"slow\" (manual)",
            ],
            "{picture}"
        );
        assert_eq!(
            block(&picture, "heir"),
            [
                "  good for: no statement",
                "  note (manual via like=base, checked 2026-09-10): \"n\"",
                "  price unknown (no exact catalog row); limit unknown",
                "  cost: \"plan\" (manual via like=base, checked 2026-09-10); \
                 speed: \"slow\" (manual via like=base, checked 2026-09-10)",
            ],
            "{picture}"
        );
        assert!(
            block(&picture, "kin")
                .contains(&"  cost: \"flat\" (manual via like=plain, undated); speed: no source"),
            "{picture}"
        );
    }

    /// Review NIT: a notes diagnostic names its key clipped to 64 characters, with its config
    /// line, so a long key cannot fill the terminal and two clipped keys stay apart.
    #[test]
    fn a_long_notes_key_is_clipped_and_named_by_its_line() {
        let long = "k".repeat(300);
        let config = format!("[profiles]\nplain = codex\n[profile_notes]\n{long} = good=build\n");
        let picture = drawn(&config);
        let expected = format!(
            "note: [profile_notes] {}… (line 4) names no profile in [profiles]",
            "k".repeat(64)
        );
        assert!(picture.lines().any(|line| line == expected), "{picture}");
        assert!(!picture.contains(&long), "{picture}");
    }

    /// spec.md "Manual rows": only a row whose profile is not configured gets the "names no
    /// profile" note, and a key that fits the 64 characters shows whole, with no clip mark.
    #[test]
    fn only_an_unconfigured_row_is_noted_and_a_fitting_key_shows_whole() {
        let config = "[profiles]\n\
                      plain = codex\n\
                      [profile_notes]\n\
                      plain = good=build\n\
                      gone = good=build\n";
        let picture = drawn(config);
        let notes: Vec<&str> = picture
            .lines()
            .filter(|line| line.starts_with("note:"))
            .collect();
        assert_eq!(
            notes,
            ["note: [profile_notes] gone (line 5) names no profile in [profiles]"],
            "{picture}"
        );
    }

    /// Lead ruling on review IMPORTANT 1: a `[profile_notes]` value that opens a `"""` block is
    /// the shared grammar's error for the whole file, so the picture refuses it (exit 1).
    #[test]
    fn a_block_opener_in_profile_notes_is_a_global_grammar_error() {
        let config = "[profiles]\nplain = codex\n[profile_notes]\nplain = \"\"\"\n";
        let refused = super::picture_in(Path::new("config"), config, None, None)
            .expect_err("a block opener outside the prompt keys");
        assert!(refused.contains("'profile_notes.plain'"), "{refused}");
        assert!(refused.contains("\"\"\" block"), "{refused}");
    }

    const BODY: &str = r#"{"alpha/dup-x":{"benchmarks":[
        {"name":"Bench","score":17.250,"metric":"accuracy","variant":"high effort; no fallback",
         "version":"7.1","dataset":"amber","harness":"rig","source":"https://e.test/p","date":"2026-10-15"},
        {"name":"Plain","score":-0,"variant":"high","source":"https://[2001:db8::1]:8443/q?x=1"},
        {"name":"Bare","score":3,"source":"https://e.test/p"}]},
        "beta/dup-x":{"benchmarks":[{"name":"Beta","score":1,"variant":"high","source":"https://e.test/b"}]}}"#;

    /// The evidence lines of `profile` over [`BODY`] and the catalog `rows`.
    fn evidence_of(profile: &str, rows: &[Model]) -> Vec<String> {
        let config = "[profiles]\n\
                      high = codex -m dup-x -c model_reasoning_effort=high\n\
                      low = codex -m dup-x -c model_reasoning_effort=low\n\
                      open = codex -m dup-x\n\
                      named = muse --provider beta --model dup-x --reasoning-effort high\n\
                      none = codex -m dup-xy -c model_reasoning_effort=high\n\
                      route = \"opencode --model some-go/dup-x#high\"\n\
                      shell = bash -c true\n";
        let cfg =
            crate::config::parse_identity_layers(&[(Path::new("config"), config)]).expect("config");
        let (facts, key) = pictured(&cfg, profile, None);
        let held = super::modelsdev::parse(BODY.as_bytes())
            .expect("body")
            .cells;
        super::cells(&held, &facts, &key, |request| listing_in(rows, request))
    }

    #[test]
    fn p2a_cells_join_the_exact_pair_at_the_known_effort_alone() {
        let alpha = [native("alpha", 1, 8)];
        assert_eq!(
            evidence_of("high", &alpha),
            [
                "Bench 7.1 [amber]  17.250 accuracy  [no fallback; harness rig]  \
                 models.dev <- e.test/p 2026-10-15",
                "Plain  -0  [harness unstated]  models.dev <- [2001:db8::1]:8443/q undated",
            ]
        );
        for (profile, why) in [
            ("low", "3 cells of other or unstated efforts"),
            ("open", "effort unknown"),
            ("none", super::NO_ROW),
        ] {
            assert_eq!(
                evidence_of(profile, &alpha),
                [format!("models.dev: unmatched ({why})")],
                "{profile}"
            );
        }
        assert!(evidence_of("shell", &alpha)[0].starts_with("models.dev: unmatched ("));
        assert_eq!(
            evidence_of("high", &[native("gamma", 1, 8)]),
            ["models.dev: unmatched (no cell of gamma/dup-x)"]
        );
    }

    #[test]
    fn p2a_an_ambiguous_catalog_matches_nothing_in_either_order() {
        let (alpha, beta) = (native("alpha", 1, 8), native("beta", 1, 8));
        for rows in [[alpha, beta], [beta, alpha]] {
            assert_eq!(
                evidence_of("high", &rows),
                ["models.dev: unmatched (ambiguous catalog rows)"]
            );
        }
        let beta_only = evidence_of("named", &[alpha, beta]);
        assert!(beta_only[0].starts_with("Beta  1  ["), "{beta_only:?}");
    }

    #[test]
    fn p2a_a_route_matches_its_canonical_pair_and_never_its_own_name() {
        let route = |canonical| Model {
            kind: Kind::Route,
            namespace: "some-go",
            canonical,
            ..native("some-go", 1, 8)
        };
        let alpha = route(Some(("alpha", "dup-x")));
        for rows in [&[alpha, native("alpha", 1, 8)][..], &[alpha][..]] {
            let lines = evidence_of("route", rows);
            assert!(lines[0].starts_with("Bench 7.1 "), "{lines:?}");
        }
        assert_eq!(
            evidence_of("route", &[route(None)]),
            ["models.dev: unmatched (the route names no canonical model)"]
        );
    }

    #[test]
    fn p2a_an_age_is_worded_and_marked_stale_past_72_hours_or_in_the_future() {
        for (age, words) in [
            (-1, "in the future by this clock; stale"),
            (0, "0m ago"),
            (3_599, "59m ago"),
            (3_600, "1h ago"),
            (172_799, "47h ago"),
            (172_800, "2d ago"),
            (259_200, "3d ago"),
            (259_201, "3d ago; stale"),
        ] {
            assert_eq!(super::aged(1_000_000, 1_000_000 + age), words);
        }
    }

    #[test]
    fn p2a_the_source_is_off_until_the_global_workspace_names_it() {
        let said = |text: &str| {
            let picture = drawn(&format!("{text}[profiles]\nplain = codex\n"));
            let line = picture
                .lines()
                .find(|line| line.starts_with("Sources: "))
                .expect("a sources line");
            line.to_owned()
        };
        for off in [
            "",
            "[workspace]\nprofile_sources =\n",
            "[workspace]\nprofile_sources = Models.dev\n",
            "[workspace]\nprofile_sources = models.dev.example\n",
            "[workspace]\nprofile_sources = models\n",
        ] {
            assert!(said(off).starts_with("Sources: models.dev off ("), "{off}");
        }
        for on in [
            "[workspace]\nprofile_sources = models.dev\n",
            "[workspace]\nprofile_sources = aa , models.dev\n",
        ] {
            assert!(
                said(on).starts_with("Sources: models.dev not fetched yet"),
                "{on}"
            );
        }
    }

    #[test]
    fn p2a_the_refresh_words_are_read_before_anything_else() {
        use super::{RefreshParsed, parse_refresh_args, refresh_refusal};
        let parse = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            parse_refresh_args(&words)
        };
        assert_eq!(parse(&[]), Ok(RefreshParsed::Ask));
        assert_eq!(parse(&["models.dev"]), Ok(RefreshParsed::Ask));
        for help in [&["-h"][..], &["--help"], &["nope", "--help"]] {
            assert_eq!(parse(help), Ok(RefreshParsed::Help));
        }
        for bad in [
            &["aa"][..],
            &["--force"],
            &[""],
            &["models.dev", "models.dev"],
        ] {
            let refused = refresh_refusal(&parse(bad).expect_err("a refusal"));
            assert!(refused.contains(super::REFRESH_USAGE), "{refused}");
        }
        let shown = refresh_refusal(&parse(&["a\u{1b}]0;x"]).expect_err("a refusal"));
        assert!(!shown.contains('\u{1b}'), "{shown:?}");
    }

    #[test]
    fn p2a_every_refresh_end_has_its_line() {
        use super::fetch::Failure;
        use super::store::{Outcome, Refresh};
        let asked = |outcome, kept| Refresh::Asked {
            outcome,
            cells: 6,
            dropped: [1, 2, 3],
            next_due: 1_792_454_400,
            kept,
        };
        for (done, line) in [
            (Refresh::Refused("why"), "refused: why"),
            (
                Refresh::Busy,
                "skipped: another refresh holds the evidence lock",
            ),
            (
                Refresh::NotDue(1_792_454_400),
                "not due until 2026-10-20T00:00:00Z",
            ),
            (
                Refresh::Late(1_792_454_400),
                "not sent: the reservation took too long, its attempt is spent; next not before \
                 2026-10-20T00:00:00Z",
            ),
            (
                asked(Outcome::Ok, true),
                "ok: 6 cells (1 malformed, 2 uncited and 3 Artificial Analysis rows dropped); \
                 next not before 2026-10-20T00:00:00Z",
            ),
            (
                asked(Outcome::NotModified, true),
                "not-modified: 6 cells; next not before 2026-10-20T00:00:00Z",
            ),
            (
                asked(Outcome::Failed(Failure::Throttled), true),
                "throttled; the last result is kept; next not before 2026-10-20T00:00:00Z",
            ),
            (
                asked(Outcome::Ok, false),
                "the result could not be written; the attempt stays spent and the last result held",
            ),
        ] {
            assert_eq!(super::told(&done), line);
        }
    }
}
