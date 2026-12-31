//! Automatic spawn ranks the same ordinary options as profiles. A refusal at staging
//! ends this attempt, even if a different option would now win.
use super::{Parsed, Path, Timestamp};
use crate::admission::Tier;
use crate::advice::{Fit, Pool, Witness};
use crate::config::ResolvedCommand;
use crate::launch_cmd::SimpleCommand;
use crate::run::composed::Account;

fn pool(dir: &Path, parsed: &Parsed, now: Timestamp) -> Result<Pool, String> {
    let home = crate::doors::home();
    let inputs = crate::quota::Inputs {
        home: home.as_deref(),
        global: None,
        local: None,
        sessions: dir.parent(),
        now: now.epoch(),
    };
    let ask = crate::advice::Ask {
        session: Some(super::session_name(dir).to_owned()),
        role: parsed.role.word().to_owned(),
        against: parsed.against.clone(),
        class: crate::admission::Class::Ordinary,
        burn: false,
        strong: false,
        pair: None,
    };
    crate::advice::pool(&inputs, &ask, parsed.size.word())
}

fn price(tier: Tier) -> u8 {
    match tier {
        Tier::Chore => 0,
        Tier::Build => 1,
        Tier::Top => 2,
    }
}

struct Candidate {
    fit: Fit,
    lexed: SimpleCommand,
    store: Option<Account>,
}

impl Candidate {
    fn check(parsed: Option<&Parsed>, fit: Fit) -> Result<Self, String> {
        let lexed = crate::launch_cmd::lex_simple_command(fit.command.as_str())
            .map_err(|why| why.to_string())?;
        let tool = lexed.tool();
        if let Some((_, flag)) = parsed.and_then(|args| args.tier)
            && let Some(why) = super::tier_tool_refusal(flag, &fit.name, tool)
        {
            return Err(why);
        }
        if parsed.is_some_and(|args| args.slim.is_some()) {
            crate::run::slim::check(&lexed)?;
        }
        let store = account(&fit.command, &lexed)?;
        Ok(Self { fit, lexed, store })
    }

    fn same(&self, other: &Self) -> bool {
        let variable = self.lexed.tool().adapter().config_home_env;
        let environment = |cmd: &SimpleCommand| {
            cmd.assignments
                .iter()
                .filter(|word| word.split_once('=').map(|(key, _)| key) != variable)
                .cloned()
                .collect::<Vec<_>>()
        };
        self.store == other.store
            && self.lexed.words == other.lexed.words
            && environment(&self.lexed) == environment(&other.lexed)
    }

    fn order(&self, other: &Self, requested: Tier) -> std::cmp::Ordering {
        let a = &self.fit;
        let b = &other.fit;
        let left = |fit: &Fit| fit.left.unwrap_or(-1.0).min(100.0);
        (b.tier == requested)
            .cmp(&(a.tier == requested))
            .then_with(|| left(b).total_cmp(&left(a)))
            .then_with(|| price(a.tier).cmp(&price(b.tier)))
            .then_with(|| a.rank.cmp(&b.rank))
    }
}

pub(super) struct Choice {
    pub(super) line: String,
    pub(super) store: Option<Account>,
    fit: Fit,
    witness: Option<Witness>,
}

pub(super) fn choose(dir: &Path, parsed: &Parsed, now: Timestamp) -> Result<Choice, String> {
    let Pool {
        requested,
        fits,
        mut reasons,
        witness,
    } = pool(dir, parsed, now)?;
    let mut choices = rank(Some(parsed), requested, fits, &mut reasons).into_iter();
    finish(requested, &reasons, witness, &mut choices)
}

fn rank(
    parsed: Option<&Parsed>,
    requested: Tier,
    fits: Vec<Fit>,
    reasons: &mut Vec<String>,
) -> Vec<Candidate> {
    let mut ranked = Vec::new();
    for fit in fits {
        if price(fit.tier) < price(requested) {
            reasons.push(format!("{}: tier below {}", fit.name, requested.word()));
            continue;
        }
        let name = fit.name.clone();
        match Candidate::check(parsed, fit) {
            Ok(candidate) => ranked.push(candidate),
            Err(_) if parsed.is_none() => {
                reasons.push(format!("{name}: command or account not proved"));
            }
            Err(why) => reasons.push(format!("{name}: {why}")),
        }
    }
    ranked.sort_by(|a, b| a.order(b, requested));
    let mut distinct: Vec<Candidate> = Vec::new();
    for candidate in ranked {
        if let Some(alias) = distinct.iter_mut().find(|old| old.same(&candidate)) {
            if alias.fit.name.contains('@')
                && !candidate.fit.name.contains('@')
                && alias.order(&candidate, requested).is_eq()
            {
                *alias = candidate;
            }
        } else {
            distinct.push(candidate);
        }
    }
    distinct
}

pub(super) fn preview(mut pool: Pool) -> Result<Vec<Fit>, String> {
    let seats = rank(None, pool.requested, pool.fits, &mut pool.reasons);
    if seats.is_empty() {
        return Err(pool.reasons.join("; "));
    }
    Ok(seats.into_iter().map(|seat| seat.fit).collect())
}

fn finish(
    requested: Tier,
    reasons: &[String],
    witness: Option<Witness>,
    choices: &mut impl Iterator<Item = Candidate>,
) -> Result<Choice, String> {
    let Some(winner) = choices.next() else {
        return Err(format!(
            "no candidate for tier {}: {}. Check [admission] or use --using",
            requested.word(),
            reasons.join("; ")
        ));
    };
    let fit = &winner.fit;
    let left = match fit.left {
        Some(n) if n.is_infinite() => "unlimited".to_owned(),
        Some(n) => crate::quota::advise::percent(n),
        None => "unknown".to_owned(),
    };
    let runner = choices
        .next()
        .map_or_else(|| "none".to_owned(), |next| next.fit.name);
    let pool = if fit.tier == requested {
        "requested tier"
    } else {
        "higher tier fallback"
    };
    let line = format!(
        "spawn choice: {} tier={} left={left} runner-up={runner} because {pool}, then quota, cost and role order",
        fit.name,
        fit.tier.word()
    );
    Ok(Choice {
        line,
        store: winner.store,
        fit: winner.fit,
        witness,
    })
}

impl Choice {
    pub(super) fn bind(
        &self,
        profile: &mut String,
        client: &mut Option<String>,
    ) -> Result<(), String> {
        (*profile, *client) = crate::session_launch::split_profile_client(&self.fit.name)
            .ok_or("invalid automatic profile")?;
        Ok(())
    }

    pub(super) fn confirm(
        &self,
        dir: &Path,
        parsed: &Parsed,
        command: &ResolvedCommand,
        lexed: &SimpleCommand,
        now: Timestamp,
    ) -> Result<(), String> {
        let staged = pool(dir, parsed, now)?;
        let first = &self.fit;
        let fit = staged
            .fits
            .into_iter()
            .find(|f| f.name == first.name)
            .ok_or("choice no longer admitted")?;
        if staged.witness != self.witness
            || fit.tier != first.tier
            || price(staged.requested) > price(fit.tier)
            || &fit.command != command
            || first.command != fit.command
            || self.store != account(command, lexed)?
        {
            return Err("automatic choice changed before admission".to_owned());
        }
        Ok(())
    }
}

pub(super) fn lookup(automatic: bool) -> impl Fn(&str) -> Option<String> {
    move |key| (!automatic || key == "HOME").then(|| crate::run::env_lookup(key))?
}

fn account(command: &ResolvedCommand, lexed: &SimpleCommand) -> Result<Option<Account>, String> {
    let Some(variable) = lexed.tool().adapter().config_home_env else {
        return Ok(None);
    };
    let home = lookup(true);
    let end = crate::launch_cmd::launch_binary(lexed).span.1;
    let unknown = std::cell::Cell::new(false);
    let words = crate::words::split_words(&command.as_str()[..end], &|key| {
        let value = home(key);
        unknown.set(unknown.get() || value.is_none());
        value
    })?;
    let (env, _) = crate::run::peel_env(words.clone())?;
    for key in ["HOME", variable] {
        let mut writes = words.iter().filter_map(|word| word.value.split_once('='));
        let chosen = writes.rfind(|(k, _)| *k == key);
        let live = env.assign.iter().rfind(|(k, _)| k == key);
        let actual = live.map(|(k, v)| (k.as_str(), v.as_str()));
        if unknown.get() || chosen != actual {
            return Err(format!("{variable} account not proved"));
        }
    }
    let store = crate::run::composed::account(command, lexed.tool(), &home)
        .filter(|a| a.path.to_str().is_some() && !a.row.contains(['\n', '\r']))
        .ok_or_else(|| format!("{variable} account not proved"))?;
    Ok(Some(store))
}
