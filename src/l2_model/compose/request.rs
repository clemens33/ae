//! Syntax only. No configuration or adapter lookup until resolution.

use crate::config;

/// A bounded seat word, including its original spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatRequest(String);

impl SeatRequest {
    /// # Errors
    /// Refuses malformed or oversized words and contradictory selections.
    pub fn parse(word: &str) -> Result<Self, String> {
        read(word)?;
        Ok(Self(word.to_owned()))
    }

    /// The word as supplied.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this request names a client and model directly.
    #[must_use]
    pub fn is_composed(&self) -> bool {
        self.0.contains(':')
    }
}

pub(super) enum Selection<'a> {
    Preset(&'a str, Option<&'a str>),
    Composed(Composition<'a>),
}

pub(super) struct Composition<'a> {
    pub label: &'a str,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub mcp: Vec<&'a str>,
    pub skill: Vec<&'a str>,
}

pub(super) fn model_token(text: &str) -> bool {
    text.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub(crate) fn distinct_name(id: &str, used: &[&str]) -> bool {
    config::is_agent_name(id) && !used.contains(&id)
}

pub(super) fn read(word: &str) -> Result<Selection<'_>, String> {
    if word.len() > 256 || !word.is_ascii() {
        return Err("a seat needs at most 256 ASCII bytes".into());
    }
    let Some((label, tail)) = word.split_once(':') else {
        let (name, client) = word
            .split_once('@')
            .map_or((word, None), |(p, c)| (p, Some(c)));
        if !config::is_config_key(name) || client.is_some_and(|id| !config::is_agent_name(id)) {
            return Err("use PROFILE or PROFILE@CLIENT".into());
        }
        return Ok(Selection::Preset(name, client));
    };
    let mut fields = tail.split('+');
    let mut parts = fields.next().unwrap_or_default().split(':');
    let model = parts.next().unwrap_or_default();
    let effort = parts.next();
    if !config::is_agent_name(label)
        || !model_token(model)
        || effort.is_some_and(|level| !config::is_agent_name(level))
        || parts.next().is_some()
    {
        return Err("use CLIENT:MODEL[:EFFORT]".into());
    }
    let mut choice = Composition {
        label,
        model,
        effort,
        mcp: Vec::new(),
        skill: Vec::new(),
    };
    for field in fields {
        let (set, id) = match field.split_once('=') {
            Some(("mcp", id)) => (&mut choice.mcp, id),
            Some(("skill", id)) => (&mut choice.skill, id),
            _ => return Err("use +mcp=ID or +skill=ID".into()),
        };
        if !distinct_name(id, set) || (!set.is_empty() && (id == "none" || set.contains(&"none"))) {
            return Err("each category takes distinct labels or none alone".into());
        }
        set.push(id);
    }
    Ok(Selection::Composed(choice))
}
