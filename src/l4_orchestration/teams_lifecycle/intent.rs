//! The `[teams] enabled` intent: read and rewritten through the T2 config
//! grammar, so the lifecycle and the bridge's settings never disagree on what
//! the section says.

use std::path::Path;
use std::time::Duration;

use crate::config::{self, ConfigLine};

/// What the config says about the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    /// No config file at all.
    NoConfig,
    /// A config without a `[teams]` section.
    NoSection,
    /// A `[teams]` section; only `enabled = true` enables.
    Section {
        /// Whether the section enables the bridge.
        enabled: bool,
    },
}

/// Why the intent could not be read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentError {
    /// The config exists and could not be read.
    Unreadable,
    /// A `"""` block the config grammar refuses.
    Block,
    /// Two `[teams]` sections.
    DuplicateSection,
    /// Two `enabled` keys in `[teams]`.
    DuplicateKey,
    /// The rewrite did not read back as the value written, or could not be
    /// published.
    Unplaceable,
    /// Another writer holds the shared config-write lock.
    Busy,
}

/// One `[teams]` section as the grammar found it.
struct Found {
    /// The byte offset right after the header's own line.
    after_header: usize,
    /// The whole `enabled` line's raw text and its start offset.
    enabled: Option<(usize, String)>,
    /// Whether the section enables the bridge.
    on: bool,
}

/// The intent the config at `config` records.
///
/// # Errors
///
/// [`IntentError::Unreadable`] for a config that exists and cannot be read,
/// and every grammar error [`read_text`] reports.
pub fn read(config: &Path) -> Result<Intent, IntentError> {
    match config::read_present(config) {
        Ok(None) => Ok(Intent::NoConfig),
        Ok(Some(text)) => read_text(&text),
        Err(_) => Err(IntentError::Unreadable),
    }
}

/// The intent this config text records.
///
/// # Errors
///
/// A block the grammar refuses, a second `[teams]` section or a second
/// `enabled` key.
pub fn read_text(text: &str) -> Result<Intent, IntentError> {
    Ok(
        scan(text)?.map_or(Intent::NoSection, |found| Intent::Section {
            enabled: found.on,
        }),
    )
}

/// The config text with `[teams] enabled = <value>`, or `None` when there is
/// no `[teams]` section to place it in: a section is never added.
///
/// # Errors
///
/// Every error [`read_text`] reports, and [`IntentError::Unplaceable`] when
/// the result does not read back as `value`.
pub fn rewritten(text: &str, value: bool) -> Result<Option<String>, IntentError> {
    let Some(found) = scan(text)? else {
        return Ok(None);
    };
    let word = if value { "true" } else { "false" };
    let next = if let Some((start, raw)) = &found.enabled {
        let (from, to) = value_span(raw).ok_or(IntentError::Unplaceable)?;
        let mut next = String::with_capacity(text.len() + 8);
        next.push_str(&text[..start + from]);
        next.push_str(word);
        if from == to && text[start + to..].starts_with('#') {
            next.push(' ');
        }
        next.push_str(&text[start + to..]);
        next
    } else {
        let head = &text[..found.after_header];
        let separator = if head.ends_with('\n') { "" } else { "\n" };
        format!(
            "{head}{separator}enabled = {word}\n{}",
            &text[found.after_header..]
        )
    };
    if read_text(&next)? != (Intent::Section { enabled: value }) {
        return Err(IntentError::Unplaceable);
    }
    Ok(Some(next))
}

/// Record `enabled = <value>` in the config at `config`, under the shared
/// config-write lock, waiting at most `wait` for it. A config without a
/// `[teams]` section is left as it is.
///
/// # Errors
///
/// [`IntentError::Busy`] when the lock stayed held, every error [`read`] and
/// [`rewritten`] report, and [`IntentError::Unplaceable`] when the publish
/// failed.
pub fn persist(config: &Path, value: bool, wait: Duration) -> Result<Intent, IntentError> {
    let Ok(_held) = crate::telegram_lifecycle::config_write_lock(config, wait) else {
        return Err(IntentError::Busy);
    };
    let text = match config::read_present(config) {
        Ok(None) => return Ok(Intent::NoConfig),
        Ok(Some(text)) => text,
        Err(_) => return Err(IntentError::Unreadable),
    };
    let Some(next) = rewritten(&text, value)? else {
        return Ok(Intent::NoSection);
    };
    if next != text {
        crate::telegram_lifecycle::publish_config(config, next.as_bytes())
            .map_err(|_| IntentError::Unplaceable)?;
    }
    Ok(Intent::Section { enabled: value })
}

/// The one `[teams]` section, by the T2 grammar.
fn scan(text: &str) -> Result<Option<Found>, IntentError> {
    let mut found: Option<Found> = None;
    let mut in_teams = false;
    for item in config::config_spans(Path::new("config"), text) {
        let (line, span) = item.map_err(|_| IntentError::Block)?;
        let ConfigLine::Plain(_, raw) = line else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = config::section_header(trimmed) {
            in_teams = name == "teams";
            if in_teams {
                if found.is_some() {
                    return Err(IntentError::DuplicateSection);
                }
                found = Some(Found {
                    after_header: span.end,
                    enabled: None,
                    on: false,
                });
            }
            continue;
        }
        let Some(section) = found.as_mut().filter(|_| in_teams) else {
            continue;
        };
        if let Some(value) = enabled_value(trimmed) {
            if section.enabled.is_some() {
                return Err(IntentError::DuplicateKey);
            }
            section.enabled = Some((span.start, raw.to_owned()));
            section.on = value == "true";
        }
    }
    Ok(found)
}

/// The value of an `enabled` row, as the T2 settings reader takes it: an
/// entry the config grammar parses, or an empty value (`enabled =`,
/// `enabled = # note`) the settings reader also claims as a row.
fn enabled_value(line: &str) -> Option<String> {
    if let Some((key, value)) = config::parse_entry(line) {
        return (key == "enabled").then_some(value);
    }
    let (key, rhs) = line.split_once('=')?;
    let rhs = rhs.trim_start();
    (key.trim_end() == "enabled" && (rhs.is_empty() || rhs.starts_with('#'))).then(String::new)
}

/// The byte range of the value in one `enabled = <value>` line, by the config
/// grammar: a value that is quoted to the line's last byte with its quotes,
/// otherwise the text before any `#` comment, trimmed. An empty value is the
/// empty range where it belongs.
fn value_span(raw: &str) -> Option<(usize, usize)> {
    let eq = raw.find('=')?;
    let rest = &raw[eq + 1..];
    let from = eq + 1 + (rest.len() - rest.trim_start().len());
    let value = raw[from..].trim_end();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        return Some((from, from + value.len()));
    }
    let bare = value.split('#').next().unwrap_or_default().trim_end();
    Some((from, from + bare.len()))
}

#[cfg(test)]
mod tests {
    use super::{Intent, IntentError, read_text, rewritten};

    fn rewrite(text: &str) -> String {
        rewritten(text, true)
            .expect("rewrite")
            .expect("a teams section")
    }

    #[test]
    fn a_bare_value_is_replaced_where_it_stands() {
        assert_eq!(
            rewrite("[teams]\nenabled = false\n"),
            "[teams]\nenabled = true\n"
        );
        assert_eq!(
            rewrite("[teams]\nenabled =  false\n"),
            "[teams]\nenabled =  true\n"
        );
        assert_eq!(
            rewrite("[teams]\nenabled = false#x\n"),
            "[teams]\nenabled = true#x\n"
        );
    }

    #[test]
    fn an_empty_value_is_filled_in_place() {
        assert_eq!(rewrite("[teams]\nenabled =\n"), "[teams]\nenabled =true\n");
        assert_eq!(
            rewrite("[teams]\nenabled = # note\n"),
            "[teams]\nenabled = true # note\n"
        );
    }

    #[test]
    fn only_a_value_quoted_to_its_end_is_replaced_whole() {
        assert_eq!(
            rewrite("[teams]\nenabled = \"fa#lse\"\n"),
            "[teams]\nenabled = true\n"
        );
        assert_eq!(
            rewrite("[teams]\nenabled = \"a#b\n"),
            "[teams]\nenabled = true#b\n"
        );
    }

    #[test]
    fn only_an_empty_enabled_row_is_claimed_beside_the_grammar() {
        assert_eq!(
            read_text("[teams]\nother =\nenabled = true\n"),
            Ok(Intent::Section { enabled: true })
        );
        assert_eq!(
            read_text("[teams]\nenabled =\nenabled = true\n"),
            Err(IntentError::DuplicateKey)
        );
    }
}
