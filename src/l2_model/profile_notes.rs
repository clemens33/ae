//! `[profile_notes]` (#257 P1): the human's own words about each profile, for the advice
//! `ae profiles picture` prints ([`crate::evidence`]) and for nothing else.
//!
//! ```text
//! [profile_notes]
//! opus55x = good=design,judge avoid=chore cost="subscription" speed="slow" checked=2026-11-30 note="…"
//! opus55h = like=opus55x avoid=research
//! ```
//!
//! GLOBAL config only: no project `.ae/config` is read for it. ADVICE ONLY: no launch, spawn,
//! reseat, admission, rule 11 or spend decision reads a row, and nothing sorts, converts or
//! compares cost, speed, good or avoid. The row grammar is `[admission]`'s
//! ([`crate::admission`]): `key=value` tokens apart by whitespace, a value bare or in one `"…"`.
//! A `#` ends a row before its tokens are read, so a `#` inside quotes leaves the quote open and
//! voids the row.
//!
//! Every doubt voids one whole row and names it; the other rows stay usable:
//! - a profile keyed twice, a token given twice, an unknown token or an unusable value;
//! - a row longer than [`ROW_MAX`] bytes, or a RAW line that carries a control character other
//!   than tab. The check reads the line before any trim, so no Unicode space can hide one;
//! - one role in both `good=` and `avoid=`, after `like=` combined;
//! - a `like=` that names its own row, no row, an heir or a void row (one hop, as `[admission]`).
//!
//! Each field keeps where it came from: the row's own token with that row's `checked=` date, or
//! the `like=` base row with the base's date. The heir's own token replaces the inherited one,
//! field by field; a date on the heir dates only the heir's own fields.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::admission::{echo, is_role, text_of, tokens, words};
use crate::config::{self, ConfigLine};

const SECTION: &str = "profile_notes";
/// The longest row value, in bytes.
pub const ROW_MAX: usize = 1024;
const TWICE: &str = "the profile is keyed twice";

/// Where a field was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The profile's own row.
    Own,
    /// The row its `like=` names.
    Like(String),
}

/// One field's value with its origin and the `checked=` date of the row it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field<T> {
    /// The value as written.
    pub value: T,
    /// Where it was written.
    pub origin: Origin,
    /// The `checked=` date of that row, `YYYY-MM-DD`.
    pub checked: Option<String>,
}

/// One usable row, combined with the row its `like=` names.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    /// The roles the human calls the profile good for.
    pub good: Option<Field<BTreeSet<String>>>,
    /// The roles the human says to avoid it for.
    pub avoid: Option<Field<BTreeSet<String>>>,
    /// Free cost text.
    pub cost: Option<Field<String>>,
    /// Free speed text.
    pub speed: Option<Field<String>>,
    /// Free note text.
    pub note: Option<Field<String>>,
    like: Option<String>,
}

impl Row {
    /// This row as the heir of `base`, the row named `like`: each own field stays, each missing
    /// one comes from the base with the base's date.
    fn over(self, like: &str, base: &Self) -> Self {
        fn inherit<T: Clone>(
            own: Option<Field<T>>,
            base: Option<&Field<T>>,
            like: &str,
        ) -> Option<Field<T>> {
            own.or_else(|| {
                base.map(|field| Field {
                    origin: Origin::Like(like.to_owned()),
                    ..field.clone()
                })
            })
        }
        Self {
            good: inherit(self.good, base.good.as_ref(), like),
            avoid: inherit(self.avoid, base.avoid.as_ref(), like),
            cost: inherit(self.cost, base.cost.as_ref(), like),
            speed: inherit(self.speed, base.speed.as_ref(), like),
            note: inherit(self.note, base.note.as_ref(), like),
            like: self.like,
        }
    }

    /// The row, unless one role is both good and avoided.
    fn consistent(self) -> Result<Self, String> {
        let both = self.good.as_ref().and_then(|good| {
            self.avoid
                .as_ref()
                .and_then(|avoid| good.value.intersection(&avoid.value).next().cloned())
        });
        match both {
            Some(role) => Err(format!("role {role} is in both good= and avoid=")),
            None => Ok(self),
        }
    }
}

/// The `[profile_notes]` rows of one global config, in file order, each with its config line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Notes {
    rows: Vec<(String, usize, Result<Row, String>)>,
    strays: Vec<String>,
}

impl Notes {
    /// The row of `profile`: usable, or why it is void.
    #[must_use]
    pub fn row(&self, profile: &str) -> Option<&Result<Row, String>> {
        self.rows
            .iter()
            .find(|(key, _, _)| key == profile)
            .map(|(_, _, row)| row)
    }

    /// Every keyed row, in file order, with the config line of its first key.
    pub fn rows(&self) -> impl Iterator<Item = (&str, usize, &Result<Row, String>)> {
        self.rows
            .iter()
            .map(|(key, line, row)| (key.as_str(), *line, row))
    }

    /// The keys no profile can carry.
    #[must_use]
    pub fn strays(&self) -> &[String] {
        &self.strays
    }
}

/// Whether `word` is a calendar day written `YYYY-MM-DD`.
fn is_day(word: &str) -> bool {
    word.len() == 10 && crate::time::Timestamp::parse(&format!("{word}T00:00:00Z")).is_some()
}

/// One row from its RAW config line, before its `like=` combines.
fn row_of(raw: &str) -> Result<Row, String> {
    if raw.contains(|ch: char| ch.is_control() && ch != '\t') {
        return Err("the row carries a control character".to_owned());
    }
    let value = raw.split_once('=').map_or("", |(_, value)| value);
    let value = value
        .split_once('#')
        .map_or(value, |(value, _)| value)
        .trim_matches([' ', '\t']);
    if value.len() > ROW_MAX {
        return Err(format!("the row is longer than {ROW_MAX} bytes"));
    }
    let tokens = tokens(value)?;
    if tokens.is_empty() {
        return Err("the row is empty".to_owned());
    }
    let (mut good, mut avoid, mut cost, mut speed, mut note) = (None, None, None, None, None);
    let (mut checked, mut like) = (None, None);
    let mut seen = HashSet::new();
    for (key, word) in tokens {
        if !seen.insert(key) {
            return Err(format!("{} is given twice", echo(key)));
        }
        match key {
            "good" => good = Some(words(key, word, is_role)?),
            "avoid" => avoid = Some(words(key, word, is_role)?),
            "cost" => cost = Some(text_of(key, word)?),
            "speed" => speed = Some(text_of(key, word)?),
            "note" => note = Some(text_of(key, word)?),
            "checked" if is_day(word) => checked = Some(word.to_owned()),
            "checked" => {
                return Err(format!(
                    "checked= takes a YYYY-MM-DD date, not {}",
                    echo(word)
                ));
            }
            "like" if config::is_config_key(word) => like = Some(word.to_owned()),
            "like" => return Err(format!("like= does not take {}", echo(word))),
            _ => return Err(format!("{} is not a token", echo(key))),
        }
    }
    let checked = checked.as_deref();
    Row {
        good: good.map(|value| own(value, checked)),
        avoid: avoid.map(|value| own(value, checked)),
        cost: cost.map(|value| own(value, checked)),
        speed: speed.map(|value| own(value, checked)),
        note: note.map(|value| own(value, checked)),
        like,
    }
    .consistent()
}

/// A field of the row's own token, dated by the row's own `checked=`.
fn own<T>(value: T, checked: Option<&str>) -> Field<T> {
    Field {
        value,
        origin: Origin::Own,
        checked: checked.map(str::to_owned),
    }
}

/// The row `profile`'s `like=` names: another row, usable, and no heir itself.
fn base_of<'a>(
    written: &'a [(String, Result<Row, String>)],
    profile: &str,
    base: &str,
) -> Result<&'a Row, String> {
    if base == profile {
        return Err("like= names its own row".to_owned());
    }
    match written
        .iter()
        .find(|(key, _)| key == base)
        .map(|(_, row)| row)
    {
        None => Err(format!("like={base} names no row")),
        Some(Ok(row)) if row.like.is_some() => Err(format!("like={base} is itself an heir")),
        Some(Ok(row)) => Ok(row),
        Some(Err(_)) => Err(format!("like={base} names an unusable row")),
    }
}

/// The raw text of each line `entries` names: the line as written, before any trim.
fn raw_lines<'t>(
    file: &'t Path,
    text: &'t str,
    entries: &[config::SectionEntry],
) -> HashMap<usize, &'t str> {
    let wanted: HashSet<usize> = entries.iter().map(|entry| entry.line).collect();
    config::config_lines(file, text)
        .filter_map(|item| match item {
            Ok(ConfigLine::Plain(line, raw)) if wanted.contains(&line) => Some((line, raw)),
            _ => None,
        })
        .collect()
}

/// Parse the `[profile_notes]` rows of the GLOBAL config text already read. `file` names the
/// text in a refusal.
///
/// # Errors
///
/// A text that is not config text.
pub fn parse_in(file: &Path, text: &str) -> Result<Notes, String> {
    let entries = config::section_entries(file, text, SECTION)?;
    let raw = raw_lines(file, text, &entries);
    let mut written: Vec<(String, Result<Row, String>)> = Vec::new();
    let mut lines = Vec::new();
    let mut strays = Vec::new();
    for entry in entries {
        if !config::is_config_key(&entry.key) {
            strays.push(format!(
                "[profile_notes] line {}: key {} is not a profile name",
                entry.line,
                echo(&entry.key)
            ));
            continue;
        }
        let row = row_of(raw.get(&entry.line).copied().unwrap_or_default());
        if let Some((_, held)) = written.iter_mut().find(|(key, _)| *key == entry.key) {
            *held = Err(TWICE.to_owned());
        } else {
            written.push((entry.key, row));
            lines.push(entry.line);
        }
    }
    let rows = written
        .iter()
        .zip(lines)
        .map(|((profile, row), line)| {
            let combined = match row {
                Ok(own) => match own.like.as_deref() {
                    None => Ok(own.clone()),
                    Some(like) => base_of(&written, profile, like)
                        .and_then(|base| own.clone().over(like, base).consistent()),
                },
                Err(why) => Err(why.clone()),
            };
            (profile.clone(), line, combined)
        })
        .collect();
    Ok(Notes { rows, strays })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Notes, Origin, ROW_MAX, parse_in};

    fn notes(rows: &str) -> Notes {
        parse_in(Path::new("config"), &format!("[profile_notes]\n{rows}")).expect("config text")
    }

    fn why(notes: &Notes, profile: &str) -> String {
        match notes.row(profile) {
            Some(Err(why)) => why.clone(),
            other => panic!("{profile} is not void: {other:?}"),
        }
    }

    #[test]
    fn a_raw_control_voids_the_row_even_where_a_trim_would_drop_it() {
        // U+0085 and U+2028 are Unicode spaces: a trimmed value would lose the U+0085 and keep
        // good=build as a valid statement.
        for line in [
            "a = good=build\u{85}",
            "a = good=build \u{1b}",
            "\u{85}a = good=build",
            "a = good=build # \u{7}",
        ] {
            assert_eq!(
                why(&notes(&format!("{line}\n")), "a"),
                "the row carries a control character",
                "{line:?}"
            );
        }
        let kept = notes("a = good=build\t\r\nb = good=judge\tnote=\"x\u{2028}y\"\n");
        for profile in ["a", "b"] {
            assert!(
                matches!(kept.row(profile), Some(Ok(_))),
                "{profile}: {kept:?}"
            );
        }
    }

    #[test]
    fn the_row_cap_counts_the_value_bytes() {
        let at = format!("note=\"{}\"", "x".repeat(ROW_MAX - 7));
        assert_eq!(at.len(), ROW_MAX);
        let parsed = notes(&format!("a = {at}\nb = {at}x\n"));
        assert!(matches!(parsed.row("a"), Some(Ok(_))), "{parsed:?}");
        assert_eq!(
            why(&parsed, "b"),
            format!("the row is longer than {ROW_MAX} bytes")
        );
    }

    #[test]
    fn checked_is_a_calendar_day() {
        for day in ["2026-11-30", "2024-02-29"] {
            assert!(
                matches!(notes(&format!("a = checked={day}\n")).row("a"), Some(Ok(_))),
                "{day}"
            );
        }
        for word in [
            "2026-02-30",
            "2025-02-29",
            "2026-13-01",
            "26-11-30",
            "2026-11-30Z",
            "２026-11-30",
        ] {
            let parsed = notes(&format!("a = good=build checked={word}\n"));
            assert!(
                why(&parsed, "a").starts_with("checked= takes a YYYY-MM-DD date"),
                "{word}"
            );
        }
    }

    #[test]
    fn an_heir_takes_each_missing_field_with_its_base_date() {
        let parsed = notes(
            "base = good=design cost=\"plan\" note=\"n\" checked=2026-09-10\n\
             heir = like=base good=judge checked=2026-11-29\n",
        );
        let Some(Ok(heir)) = parsed.row("heir") else {
            panic!("{parsed:?}");
        };
        let good = heir.good.as_ref().expect("own good");
        assert_eq!(
            (good.origin.clone(), good.checked.as_deref()),
            (Origin::Own, Some("2026-11-29"))
        );
        for field in [heir.cost.as_ref(), heir.note.as_ref()] {
            let field = field.expect("inherited");
            assert_eq!(field.origin, Origin::Like("base".to_owned()));
            assert_eq!(field.checked.as_deref(), Some("2026-09-10"));
        }
        assert!(heir.avoid.is_none() && heir.speed.is_none());
    }

    #[test]
    fn a_bad_key_is_a_stray_and_the_good_rows_stay() {
        let parsed = notes("9a = good=build\nok = good=build\n");
        assert_eq!(
            parsed.strays(),
            ["[profile_notes] line 2: key \"9a\" is not a profile name"]
        );
        assert!(matches!(parsed.row("ok"), Some(Ok(_))));
    }
}
