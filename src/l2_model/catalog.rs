//! The shipped model catalog (#257 S2): a compiled snapshot of models.dev `api.json`, model FACTS
//! only (ids, effort words, base rates, limits, the lab a row's provider names). It grants no
//! permission, describes no harness grammar and proves no entitlement.
//!
//! Joins are exact: a bare id joins the NATIVE rows, a named provider's id that provider's NATIVE
//! row, a routed word its exact ROUTE row and then that row's canonical native row. Several matches are refused, never ordered. A catalog
//! claim never satisfies a cross-provider review (rule 11).

mod snapshot;

/// Native rows for a provider, including every candidate for a short seat name.
pub(crate) fn native(namespace: &str) -> impl Iterator<Item = &'static Model> {
    snapshot::MODELS
        .iter()
        .filter(move |row| row.kind == Kind::Native && row.namespace == namespace)
}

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
    /// A native row's provider name; a route row's canonical target's. This is the source's
    /// spelling: read it through [`Model::lab`].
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

/// A [`Request`] that owns its words: what the profile picture asks for one profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Key {
    Native(String),
    Provider { namespace: String, id: String },
    Route { namespace: String, id: String },
}

impl Key {
    /// `request` with its words copied.
    pub(crate) fn of(request: Request<'_>) -> Self {
        match request {
            Request::Native(id) => Self::Native(id.to_owned()),
            Request::Provider { namespace, id } => Self::Provider {
                namespace: namespace.to_owned(),
                id: id.to_owned(),
            },
            Request::Route { namespace, id } => Self::Route {
                namespace: namespace.to_owned(),
                id: id.to_owned(),
            },
        }
    }

    /// The request these words make.
    pub(crate) fn request(&self) -> Request<'_> {
        match self {
            Self::Native(id) => Request::Native(id),
            Self::Provider { namespace, id } => Request::Provider { namespace, id },
            Self::Route { namespace, id } => Request::Route { namespace, id },
        }
    }
}

/// The ONE row whose price and limits the profile picture shows; two rows are never mixed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Listing<'a> {
    /// A native row: a bare id's, a named provider's, or the canonical row a route selects.
    List(&'a Model),
    /// A route row whose canonical selects no native row, or that names none: its own facts.
    RoutePrice(&'a Model),
    /// No row.
    None,
    /// Several rows, none picked: a bare id under several providers, a route keyed twice, or a
    /// canonical that selects several native rows.
    Several(Vec<&'a Model>),
}

/// `request` over the shipped snapshot, for the profile picture.
pub(crate) fn listing(request: Request<'_>) -> Listing<'static> {
    listing_in(snapshot::MODELS, request)
}

/// `request` over `rows`, for the profile picture: [`join_in`]'s exact keys, and a route row
/// stands for itself only when its canonical selects no native row. A missing route row is no
/// row, never a bare-id fallback.
pub(crate) fn listing_in<'a>(rows: &'a [Model], request: Request<'_>) -> Listing<'a> {
    let native = |namespace: Option<&str>, id: &str| match native_in(rows, namespace, id) {
        Join::One(row) => Listing::List(row),
        Join::None => Listing::None,
        Join::Several(found) => Listing::Several(found),
    };
    match request {
        Request::Native(id) => native(None, id),
        Request::Provider { namespace, id } => native(Some(namespace), id),
        Request::Route { namespace, id } => {
            let route: Vec<&Model> = rows
                .iter()
                .filter(|row| row.kind == Kind::Route && row.namespace == namespace && row.id == id)
                .collect();
            match route.as_slice() {
                [row] => match row
                    .canonical
                    .map(|(space, target)| native(Some(space), target))
                {
                    None | Some(Listing::None) => Listing::RoutePrice(row),
                    Some(found) => found,
                },
                [] => Listing::None,
                _ => Listing::Several(route),
            }
        }
    }
}

/// Lab names the source spells another way than ae: its `xai` provider reads `SpaceXSI`, and
/// declarations and the review rule say `xAI`.
const LAB_ALIASES: &[(&str, &str)] = &[("SpaceXSI", "xAI")];

impl Model {
    /// ae's word for the lab this row names.
    pub(crate) fn lab(&self) -> Option<&'static str> {
        self.lab.map(|lab| alias(LAB_ALIASES, lab))
    }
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

/// ae's word for the lab `word` names, under either spelling and in any ASCII case.
pub(crate) fn lab_named(word: &str) -> Option<&'static str> {
    let word = LAB_ALIASES
        .iter()
        .find(|(from, _)| from.eq_ignore_ascii_case(word))
        .map_or(word, |(_, to)| *to);
    snapshot::MODELS
        .iter()
        .filter_map(Model::lab)
        .find(|lab| lab.eq_ignore_ascii_case(word))
}

#[cfg(test)]
#[path = "catalog_spec.rs"]
mod spec;
