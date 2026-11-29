//! The models.dev catalog projection `just catalog-refresh` runs at dev time (#257 S2).
//!
//! `examples/catalog_gen.rs` mounts this file and owns only stdin, stdout and argv; the acceptance
//! test `catalog_gen_spec.rs` mounts it too. The projection
//! keeps ids, effort words, the four base rates and the limits of the listed namespaces, and nothing
//! else: no benchmark field, no tier, no provider field but `name`. A rate is the JSON decimal text
//! times 10^6, exact; a value that would need rounding refuses the whole generation.

use ae::json::Value;

/// The namespaces whose rows price a model and name its lab from a bare id.
pub const NATIVE: &[&str] = &[
    "anthropic",
    "openai",
    "xai",
    "google",
    "deepseek",
    "meta",
    "zhipuai",
];

/// The route namespaces whose rows join a routed model word to its canonical native row.
pub const ROUTE: &[&str] = &["opencode-go"];

/// Whether a row prices and names a lab itself, or only routes to a native row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Native,
    Route,
}

/// One projected catalog row, keyed by exact `(namespace, id)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row {
    pub namespace: String,
    pub id: String,
    pub kind: Kind,
    /// A native row's provider `name`; a route row's canonical target's.
    pub lab: Option<String>,
    /// A route row's `canonical_model_id`, split at its first `/`.
    pub canonical: Option<(String, String)>,
    /// The `values` of every `reasoning_options` entry of type `effort`, in order.
    pub efforts: Vec<String>,
    /// Micro-USD per million tokens: input, cache write, cache read, output.
    pub rates: [Option<u64>; 4],
    /// Tokens: context, input, output.
    pub limit: [Option<u64>; 3],
}

/// What the generated file says about its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub url: String,
    /// The source day, `YYYY-MM-DD`.
    pub date: String,
    pub sha256: String,
    pub licence_url: String,
    /// The notice text, verbatim.
    pub licence: String,
}

const RATES: [&str; 4] = ["input", "cache_write", "cache_read", "output"];
const LIMITS: [&str; 3] = ["context", "input", "output"];

/// Project `input` (models.dev `api.json`) onto the rows of `native` and `route` namespaces,
/// sorted by `(namespace, id)`.
///
/// # Errors
///
/// An input with no row of a listed namespace, a listed namespace named twice or whose entry
/// or model is not an object, a model without a string `id`, two rows with one `(namespace, id)`,
/// or a rate or limit that is negative, not a number, or not exact in micro units, names what
/// it refuses.
pub fn project(input: &Value, native: &[&str], route: &[&str]) -> Result<Vec<Row>, String> {
    let Value::Obj(providers) = input else {
        return Err("the input is not an object".to_owned());
    };
    let mut rows = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for (key, provider) in providers {
        let kind = if native.contains(&key.as_str()) {
            Kind::Native
        } else if route.contains(&key.as_str()) {
            Kind::Route
        } else {
            continue;
        };
        if seen.contains(&key.as_str()) {
            return Err(format!("{key}: named twice"));
        }
        seen.push(key);
        let Some(Value::Obj(models)) = provider.get("models") else {
            return Err(format!("{key}: no models object"));
        };
        let name = provider.get_str("name").map(str::to_owned);
        for (_, model) in models {
            rows.push(row(key, kind, name.as_deref(), model)?);
        }
    }
    if rows.is_empty() {
        return Err("no row of a listed namespace".to_owned());
    }
    let mut keys: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.namespace.as_str(), row.id.as_str()))
        .collect();
    keys.sort_unstable();
    if let Some(pair) = keys.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("{}/{}: named twice", pair[0].0, pair[0].1));
    }
    let labs: Vec<((String, String), Option<String>)> = rows
        .iter()
        .filter(|row| row.kind == Kind::Native)
        .map(|row| ((row.namespace.clone(), row.id.clone()), row.lab.clone()))
        .collect();
    for row in rows.iter_mut().filter(|row| row.kind == Kind::Route) {
        row.lab = row.canonical.as_ref().and_then(|target| {
            labs.iter()
                .find(|(key, _)| key == target)
                .and_then(|(_, lab)| lab.clone())
        });
    }
    rows.sort();
    Ok(rows)
}

fn row(namespace: &str, kind: Kind, name: Option<&str>, model: &Value) -> Result<Row, String> {
    let Some(id) = model.get_str("id") else {
        return Err(format!("{namespace}: a model without a string id"));
    };
    let at = |field: &str| format!("{namespace}/{id}/{field}");
    let canonical = match kind {
        Kind::Native => None,
        Kind::Route => model
            .get_str("canonical_model_id")
            .and_then(|text| text.split_once('/'))
            .filter(|(space, target)| !space.is_empty() && !target.is_empty())
            .map(|(space, target)| (space.to_owned(), target.to_owned())),
    };
    let mut efforts = Vec::new();
    if let Some(Value::Arr(options)) = model.get("reasoning_options") {
        for option in options {
            if option.get_str("type") == Some("effort")
                && let Some(Value::Arr(values)) = option.get("values")
            {
                for value in values {
                    let word = value.as_str().ok_or_else(|| at("reasoning_options"))?;
                    efforts.push(word.to_owned());
                }
            }
        }
    }
    let cost = model.get("cost");
    let mut rates = [None; 4];
    for (slot, field) in rates.iter_mut().zip(RATES) {
        if let Some(value) = cost.and_then(|cost| cost.get(field)) {
            *slot = Some(micro(value).ok_or_else(|| at(&format!("cost.{field}")))?);
        }
    }
    let limits = model.get("limit");
    let mut limit = [None; 3];
    for (slot, field) in limit.iter_mut().zip(LIMITS) {
        if let Some(value) = limits.and_then(|limits| limits.get(field)) {
            *slot = Some(whole(value).ok_or_else(|| at(&format!("limit.{field}")))?);
        }
    }
    Ok(Row {
        namespace: namespace.to_owned(),
        id: id.to_owned(),
        kind,
        lab: match kind {
            Kind::Native => name.map(str::to_owned),
            Kind::Route => None,
        },
        canonical,
        efforts,
        rates,
        limit,
    })
}

/// A non-negative JSON number times 10^6, when that is a whole `u64`.
fn micro(value: &Value) -> Option<u64> {
    scaled(value, 6)
}

/// A non-negative whole JSON number.
fn whole(value: &Value) -> Option<u64> {
    scaled(value, 0)
}

/// `value * 10^shift` when that is a whole `u64`: exact decimal text, never a float. A value that
/// is not zero must lose nothing.
fn scaled(value: &Value, shift: i64) -> Option<u64> {
    let text = match value {
        Value::Num(number) => {
            let unit = 10u64.checked_pow(u32::try_from(shift).ok()?)?;
            return u64::try_from(*number).ok()?.checked_mul(unit);
        }
        Value::Raw(text) => text.as_str(),
        _ => return None,
    };
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (text, None),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if int.is_empty()
        || !int
            .bytes()
            .chain(frac.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{int}{frac}");
    let core = digits.trim_start_matches('0').trim_end_matches('0');
    if core.is_empty() {
        return Some(0);
    }
    let exponent: i64 = match exponent {
        Some(text) => text.parse().ok()?,
        None => 0,
    };
    let stripped = digits.len() - digits.trim_end_matches('0').len();
    let power = shift
        .checked_add(exponent)?
        .checked_sub(i64::try_from(frac.len()).ok()?)?
        .checked_add(i64::try_from(stripped).ok()?)?;
    let unit = 10u64.checked_pow(u32::try_from(power).ok()?)?;
    core.parse::<u64>().ok()?.checked_mul(unit)
}

/// The generated Rust source: the header as comments and the source day, then `MODELS`, one row
/// per line in the order given.
#[must_use]
pub fn render(rows: &[Row], header: &Header) -> String {
    let mut out = String::new();
    let mut line = |text: &str| {
        out.push_str(text);
        out.push('\n');
    };
    line("//! GENERATED by `just catalog-refresh`: do not edit by hand.");
    line("//!");
    line(&format!("//! Source: <{}>", header.url));
    line(&format!("//! Date: {}", header.date));
    line(&format!("//! SHA-256: {}", header.sha256));
    line("//!");
    line(&format!(
        "//! Licence of the source data: <{}>",
        header.licence_url
    ));
    line("//!");
    line("//! ```text");
    for notice in header.licence.lines() {
        line(format!("//! {notice}").trim_end());
    }
    line("//! ```");
    line("");
    line("use super::{Kind, Limit, Model, Rates};");
    line("");
    line(&format!("pub(super) const DATE: &str = {:?};", header.date));
    line("");
    line("#[rustfmt::skip]");
    line("pub(super) static MODELS: &[Model] = &[");
    for row in rows {
        line(&rendered(row));
    }
    line("];");
    out
}

fn rendered(row: &Row) -> String {
    let [input, cache_write, cache_read, output] = row.rates.map(number);
    let [context, limit_input, limit_output] = row.limit.map(number);
    let words: Vec<String> = row.efforts.iter().map(|word| format!("{word:?}")).collect();
    format!(
        "    Model {{ kind: Kind::{:?}, namespace: {:?}, id: {:?}, lab: {}, canonical: {}, \
         efforts: &[{}], rates: Rates {{ input: {input}, cache_write: {cache_write}, \
         cache_read: {cache_read}, output: {output} }}, limit: Limit {{ context: {context}, \
         input: {limit_input}, output: {limit_output} }} }},",
        row.kind,
        row.namespace,
        row.id,
        option(row.lab.as_ref().map(|lab| format!("{lab:?}"))),
        option(
            row.canonical
                .as_ref()
                .map(|(space, id)| format!("({space:?}, {id:?})"))
        ),
        words.join(", "),
    )
}

/// An optional number as Rust source, its digits grouped by three.
fn number(value: Option<u64>) -> String {
    option(value.map(|value| {
        let digits = value.to_string();
        let mut out = String::new();
        for (at, digit) in digits.chars().enumerate() {
            if at > 0 && (digits.len() - at).is_multiple_of(3) {
                out.push('_');
            }
            out.push(digit);
        }
        out
    }))
}

fn option(value: Option<String>) -> String {
    value.map_or_else(|| "None".to_owned(), |value| format!("Some({value})"))
}
