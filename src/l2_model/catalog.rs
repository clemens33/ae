//! The shipped model catalog (#257 S2): a compiled snapshot of models.dev `api.json`, model FACTS
//! only (ids, effort words, base rates, limits, the lab a row's provider names). It grants no
//! permission, describes no harness grammar and proves no entitlement.
//!
//! Joins are exact: a bare id joins the NATIVE rows, a named provider's id that provider's NATIVE
//! row, a routed word its exact ROUTE row and then that row's canonical native row. Several matches are refused, never ordered. A catalog
//! claim never satisfies a cross-provider review (rule 11).

mod snapshot;

/// Whether a row prices and names a lab itself, or only routes to a native row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Native,
    Route,
}

/// Base rates in micro-USD per million tokens; `None` where the source lists none, `Some(0)`
/// where it lists zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rates {
    pub(crate) input: Option<u64>,
    pub(crate) cache_write: Option<u64>,
    pub(crate) cache_read: Option<u64>,
    pub(crate) output: Option<u64>,
}

/// Token limits, each optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limit {
    pub(crate) context: Option<u64>,
    pub(crate) input: Option<u64>,
    pub(crate) output: Option<u64>,
}

/// One catalog row, keyed by exact `(namespace, id)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Model {
    pub(crate) kind: Kind,
    pub(crate) namespace: &'static str,
    pub(crate) id: &'static str,
    /// A native row's provider name; a route row's canonical target's.
    pub(crate) lab: Option<&'static str>,
    /// A route row's canonical `(namespace, id)`.
    pub(crate) canonical: Option<(&'static str, &'static str)>,
    pub(crate) efforts: &'static [&'static str],
    pub(crate) rates: Rates,
    pub(crate) limit: Limit,
}

/// What a caller asks the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request<'s> {
    /// A bare id among the native rows.
    Native(&'s str),
    /// An exact native row of a named provider; a bare id never stands in for it.
    Provider { namespace: &'s str, id: &'s str },
    /// An exact route row, then its canonical native row.
    Route { namespace: &'s str, id: &'s str },
}

/// The rows a request names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Join<'a> {
    One(&'a Model),
    None,
    Several(Vec<&'a Model>),
}

/// The snapshot's source day, `YYYY-MM-DD`.
pub(crate) const SNAPSHOT_DATE: &str = snapshot::DATE;

/// Recorded transcript ids that name a catalog row under another exact id, by owner ruling
/// (accounting and observed attribution only).
const TRANSCRIPT_ALIASES: &[(&str, &str)] = &[
    // Lead ruling ae-20261128T150158Z-eee22346: the one dated Fable id existing transcripts record.
    ("claude-fable-5-1-20260901", "claude-fable-5-1"),
];

/// The catalog id a recorded transcript id stands for.
pub(crate) fn transcript_id(recorded: &str) -> &str {
    alias(TRANSCRIPT_ALIASES, recorded)
}

fn alias<'w>(table: &'static [(&'static str, &'static str)], word: &'w str) -> &'w str {
    table
        .iter()
        .find(|(from, _)| *from == word)
        .map_or(word, |(_, to)| to)
}

/// `request` over the shipped snapshot.
pub(crate) fn join(request: Request<'_>) -> Join<'static> {
    join_in(snapshot::MODELS, request)
}

/// `request` over `rows`.
pub(crate) fn join_in<'a>(rows: &'a [Model], request: Request<'_>) -> Join<'a> {
    match request {
        Request::Native(id) => native_in(rows, None, id),
        Request::Provider { namespace, id } => native_in(rows, Some(namespace), id),
        Request::Route { namespace, id } => {
            let route: Vec<&Model> = rows
                .iter()
                .filter(|row| row.kind == Kind::Route && row.namespace == namespace && row.id == id)
                .collect();
            match route.as_slice() {
                [row] => row.canonical.map_or(Join::None, |(space, target)| {
                    native_in(rows, Some(space), target)
                }),
                [] => Join::None,
                _ => Join::Several(route),
            }
        }
    }
}

fn native_in<'a>(rows: &'a [Model], namespace: Option<&str>, id: &str) -> Join<'a> {
    let mut found: Vec<&Model> = rows
        .iter()
        .filter(|row| {
            row.kind == Kind::Native
                && row.id == id
                && namespace.is_none_or(|space| row.namespace == space)
        })
        .collect();
    match found.len() {
        0 => Join::None,
        1 => found.pop().map_or(Join::None, Join::One),
        _ => Join::Several(found),
    }
}

#[cfg(test)]
#[path = "catalog_spec.rs"]
mod spec;
