//! Read-only setup recipes. Only the global file may supply a recipe.
mod report;

use crate::advice::{Fit, Read};
use crate::config;
use crate::quota::Inputs;
use crate::taskrec::{Role, Size};
use std::path::Path;

pub(crate) use report::report;

const DEFAULTS: [(&str, &str, &str); 5] = [
    ("small", "lead=build/S", "One quick fix."),
    ("build", "lead=build/M", "Build a feature."),
    ("research", "lead=research/M", "Compare options."),
    ("large", "lead=judge/L colead=judge/L", "Share a project."),
    ("explore", "lead=build/S worktree", "Try an idea."),
];

struct Setup<'a> {
    name: String,
    purpose: Option<&'static str>,
    worktree: bool,
    seats: Result<Seats<'a>, String>,
}

struct Seats<'a> {
    lead: &'a str,
    colead: Option<&'a str>,
}

fn check(word: &str) -> Result<(), String> {
    if let Some((role, size)) = word.split_once('/') {
        Role::parse(role).ok_or("unknown role")?;
        Size::parse(size).ok_or("unknown size")?;
    } else if !config::is_config_key(word) {
        return Err("name a profile without a client or expansion".into());
    }
    Ok(())
}

fn parse(line: &str) -> Result<Seats<'_>, String> {
    let (mut lead, mut colead, mut worktree) = (None, None, false);
    for word in line.split_whitespace() {
        let slot = match word.split_once('=') {
            Some(("lead", value)) if lead.is_none() => {
                lead = Some(value);
                value
            }
            Some(("colead", value)) if colead.is_none() => {
                colead = Some(value);
                value
            }
            None if word == "worktree" && !worktree => {
                worktree = true;
                continue;
            }
            _ => return Err("unknown word or duplicate seat (lead, colead or worktree)".into()),
        };
        check(slot)?;
    }
    Ok(Seats {
        lead: lead.ok_or("missing lead")?,
        colead,
    })
}

fn table<'a>(file: &'a Path, text: &'a str) -> Result<Vec<Setup<'a>>, String> {
    let mut rows: Vec<_> = DEFAULTS
        .into_iter()
        .map(|(name, spec, purpose)| Setup {
            name: name.to_owned(),
            purpose: Some(purpose),
            worktree: spec.contains("worktree"),
            seats: parse(spec),
        })
        .collect();
    let mut names = std::collections::HashSet::new();
    for (number, line) in config::section_lines(file, text, "setups")? {
        let name = config::key_claim(line).unwrap_or(line);
        if !config::is_config_key(name) {
            let key: String = name
                .chars()
                .take(24)
                .take_while(|c| c.is_ascii_alphanumeric() || "._-".contains(*c))
                .collect();
            rows.push(Setup {
                name: format!("!{number}-{key}"),
                purpose: None,
                worktree: false,
                seats: Err(format!("invalid setup name on line {number}")),
            });
            continue;
        }
        let value = config::entry_token(line).map_or("", |(value, _)| value);
        let seats = if !names.insert(name) {
            Err("duplicate setup".into())
        } else if names.len() > 32 {
            Err("only 32 setup names fit".into())
        } else {
            parse(value)
        };
        let row = Setup {
            name: name.to_owned(),
            purpose: None,
            worktree: value.split_whitespace().any(|w| w == "worktree"),
            seats,
        };
        if let Some(old) = rows.iter_mut().find(|r| r.name == name) {
            *old = row;
        } else {
            rows.push(row);
        }
    }
    Ok(rows)
}

pub(crate) fn warnings(file: &Path, text: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    for row in table(file, text).unwrap_or_default() {
        if let Err(why) = row.seats {
            warnings.push(format!("{}: {why}", row.name));
        }
    }
    warnings
}

fn clean(text: &str) -> String {
    crate::board::terminal_text(text).replace(['\n', '\t'], " ")
}

struct Context<'a> {
    read: &'a Read,
    inputs: &'a Inputs<'a>,
    session: Option<&'a str>,
    guidance: String,
}

impl Context<'_> {
    fn choices(&self, word: &str) -> Result<Vec<Fit>, String> {
        let (role, size) = word.split_once('/').unwrap_or((word, ""));
        let pool = self
            .read
            .setup(self.inputs, self.session, role, size)
            .map_err(|_| "check [spawn_tiers] and profile selection")?;
        super::pick::preview(pool).map_err(|why| {
            if !self.guidance.is_empty() {
                self.guidance.clone()
            } else if why.is_empty() {
                format!("No admitted profile for {word}. Check [profiles] and [admission].")
            } else {
                format!("{word}: {why}")
            }
        })
    }

    fn choose(&self, seats: &Seats<'_>) -> Result<Vec<String>, String> {
        let leads = self.choices(seats.lead)?;
        let Some(other) = seats.colead else {
            return Ok(leads.into_iter().take(1).map(|fit| fit.name).collect());
        };
        let peers = self.choices(other)?;
        for lead in leads {
            if let Some(key) = lead.provider
                && let Some(peer) = peers
                    .iter()
                    .find(|peer| peer.provider.is_some_and(|p| p != key))
            {
                return Ok(vec![lead.name, peer.name.clone()]);
            }
        }
        Err("Choose seats from two different proven providers or use one lead.".into())
    }
}
