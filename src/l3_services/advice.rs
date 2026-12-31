//! `ae profiles --for <role>`: every profile the human's policy admits for a role, and every
//! exclusion with its reasons (#257 S3a), judged over the stored quota readings (S3b1).
//!
//! Automatic spawn shares the policy and quota checks through `pool`. The report itself
//! is read-only. It asks no vendor. The command asks tmux for the calling pane's session,
//! and `--against` asks tmux and `ps`. No other process starts.
//!
//! The policy binds to what the GLOBAL config says a profile runs. A project config that makes
//! the profile resolve to another command or client withholds it. A session reads two project
//! files, because a spawn layers `<origin>/.ae/config` and a later pane start the recorded
//! overlay. A `profile@client` pair runs the global text alone, as a spawn of it does.
//!
//! Filters run before the order, and the order is the human's `[roles]` list, then the
//! `[profiles]` order. Two quota rules may move a candidate inside it: SPREAD trades the places
//! of proven twins on other accounts, and USE IT puts a scope with spare capacity first. Both
//! name themselves and the old place.
//!
//! `--pair` prints the same report for a second role, over the same reads, and then the pairs of
//! the two ([`pair`], #257 S3b2). `--against` proves the lab of a seat from its pane
//! ([`producer`]) and excludes every candidate of that lab.

mod pair;
mod producer;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::admission::{
    Class, Data, Model, NOTES_MAX, Order, Policy, Query, Subject, Tier, Verdict,
};
use crate::config::IdentityConfig;
use crate::profile::{Fact, Facts};
use crate::quota::advise::{Advice, Asked, Evidence};
use crate::quota::{HeldConfig, Inputs};
use crate::time::Timestamp;
use crate::tool::ToolKind;
use producer::{Proven, Unproven};

/// The usage line of every argument refusal.
pub const USAGE: &str = "usage: ae profiles --for <role> [--class bounded|ordinary|reserved] \
                         [--session <name>] [--burn] [--pair <role> [--strong] | --against <seat>]";

const EXIT_FAILED: u8 = 1;
const EXIT_USAGE: u8 = 2;

/// What the caller asks advice for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// The role word.
    pub role: String,
    /// The work class.
    pub class: Class,
    /// The session the seat would join, when one is known.
    pub session: Option<String>,
    /// The caller attests queued useful work, so a parked weekly may be burned in its band.
    pub burn: bool,
    /// The role of the second report and of the pairs' navigators.
    pub pair: Option<String>,
    /// Two profiles of the strong lists may pair across tiers.
    pub strong: bool,
    /// The seat whose work a candidate would review: its proven lab is excluded.
    pub against: Option<String>,
}

/// Read the words after `profiles`.
///
/// # Errors
///
/// The refusal to print: an unknown or repeated argument, a missing value, or a value outside
/// its grammar.
pub fn parse_args(words: &[String]) -> Result<Ask, String> {
    let (mut role, mut class, mut session) = (None, None, None);
    let (mut pair, mut against) = (None, None);
    let (mut burn, mut strong) = (false, false);
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        let flag = match word.as_str() {
            "--burn" => Some(&mut burn),
            "--strong" => Some(&mut strong),
            _ => None,
        };
        if let Some(flag) = flag {
            if std::mem::replace(flag, true) {
                return Err(format!("{word} is given twice"));
            }
            continue;
        }
        let slot = match word.as_str() {
            "--for" => &mut role,
            "--class" => &mut class,
            "--session" => &mut session,
            "--pair" => &mut pair,
            "--against" => &mut against,
            _ => return Err(format!("unknown argument: {word}")),
        };
        let Some(value) = rest.next() else {
            return Err(format!("{word} needs a value"));
        };
        if slot.replace(value.clone()).is_some() {
            return Err(format!("{word} is given twice"));
        }
    }
    let role = role.ok_or_else(|| "--for <role> is required".to_owned())?;
    let class = match class {
        None => Class::default(),
        Some(word) => Class::parse(&word)
            .ok_or_else(|| format!("{word:?} is not bounded, ordinary or reserved"))?,
    };
    let ask = Ask {
        role,
        class,
        session,
        burn,
        pair,
        strong,
        against,
    };
    ask.checked()?;
    Ok(ask)
}

/// Print the advice.
///
/// # Errors
///
/// Returns an I/O error only when an output stream cannot be written.
pub fn run(
    inputs: &Inputs<'_>,
    ask: &Ask,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    if let Err(why) = ask.checked() {
        writeln!(err, "ae profiles: {why}")?;
        return Ok(EXIT_USAGE);
    }
    let against = match (&ask.against, &ask.session) {
        (None, _) => None,
        (Some(seat), Some(session)) => Some((seat.as_str(), session.as_str())),
        (Some(_), None) => {
            writeln!(
                err,
                "ae profiles: --against needs a session (--session <name>)"
            )?;
            return Ok(EXIT_USAGE);
        }
    };
    let opened = Files::of(inputs, ask.session.as_deref()).and_then(|files| {
        let read = Read::of(&files)?;
        Ok((read, files.record))
    });
    let (read, record) = match opened {
        Ok(opened) => opened,
        Err(why) => {
            writeln!(err, "ae profiles: {}", cell(&why))?;
            return Ok(EXIT_FAILED);
        }
    };
    let known = read.policy.known_roles();
    let unknown = |role: &&String| !known.contains(role.as_str());
    if let Some(role) = std::iter::once(&ask.role).chain(&ask.pair).find(unknown) {
        let known = if known.is_empty() {
            "the config declares none".to_owned()
        } else {
            format!(
                "known roles: {}",
                known.iter().copied().collect::<Vec<_>>().join(", ")
            )
        };
        writeln!(err, "ae profiles: no role '{role}' ({known})")?;
        return Ok(EXIT_USAGE);
    }
    let producer = match (against, &record) {
        (Some((seat, session)), Some(record)) => {
            if let Err(why) = record.names(session, seat) {
                writeln!(err, "ae profiles: {}", cell(&why))?;
                return Ok(EXIT_FAILED);
            }
            Some(producer::prove(record, seat))
        }
        _ => None,
    };
    write!(out, "{}", read.render(ask, inputs, producer.as_ref()))?;
    Ok(0)
}

/// One printed word or phrase: terminal-safe and on one line.
fn cell(text: &str) -> String {
    crate::board::terminal_text(text).replace(['\n', '\t'], " ")
}

/// The config files the advice reads.
struct Files {
    global: PathBuf,
    projects: Vec<Project>,
    /// The session's own quota pin, when its record states one.
    pin: Option<String>,
    /// The overlay the session's quota setting reads beside the global file.
    overlay: Option<PathBuf>,
    /// The session's own record, which named every file here.
    record: Option<producer::Record>,
}

/// One project file; only the one a spawn probes for may be absent.
struct Project {
    path: PathBuf,
    optional: bool,
}

impl Files {
    /// The files of `session`'s own record, or the caller's selected ones without a session.
    fn of(inputs: &Inputs<'_>, session: Option<&str>) -> Result<Self, String> {
        let Some(name) = session else {
            let global = inputs.global.ok_or("no global config is selected")?;
            let local = inputs.local.map(|path| (path.to_owned(), false));
            return Ok(Self {
                overlay: inputs.local.map(Path::to_owned),
                ..Self::layered(global.to_owned(), local)
            });
        };
        let unknown = || format!("no session record proves '{name}'");
        let sessions = inputs.sessions.ok_or_else(unknown)?;
        let dir = sessions.join(name);
        // The record is the sessions directory's own child: a link to a record elsewhere, or
        // to another session's, proves nothing about this name.
        let root = crate::doors::canonical_strict_dir(sessions).map_err(|_| unknown())?;
        if crate::doors::canonical_strict_dir(&dir).ok() != Some(root.join(name)) {
            return Err(unknown());
        }
        let bytes = crate::meta::read_bytes(&dir).map_err(|_| unknown())?;
        if row(&bytes, "session")? != Some(name) {
            return Err(unknown());
        }
        let recorded = |key: &str| {
            place(&bytes, key)?.ok_or_else(|| format!("session '{name}' records no {key}"))
        };
        let global = recorded("config")?;
        let origin = recorded("origin")?;
        // Read for its refusal: such an overlay row names no one file.
        place(&bytes, crate::config::LOCAL_CONFIG_KEY)?;
        let spawned = Some((Path::new(origin).join(".ae").join("config"), true));
        let overlay = crate::config::local_overlay_in(Some(&bytes), origin);
        let (_, started) = crate::run::identity_config_pair(&dir, overlay.as_deref(), global);
        let pin = crate::meta::first_value(&bytes, "quota")
            .map(|value| String::from_utf8_lossy(value).into_owned());
        let layered = Self::layered(
            PathBuf::from(global),
            started.map(|path| (path, false)).into_iter().chain(spawned),
        );
        Ok(Self {
            pin,
            overlay,
            record: Some(producer::Record {
                dir: root.join(name),
                bytes,
            }),
            ..layered
        })
    }

    /// `projects` without the global file itself and without a repeat.
    fn layered(global: PathBuf, projects: impl IntoIterator<Item = (PathBuf, bool)>) -> Self {
        let mut kept: Vec<Project> = Vec::new();
        for (path, optional) in projects {
            let same = |held: &Path| held == path || crate::doors::same_path(held, &path);
            if !same(&global) && !kept.iter().any(|held| same(&held.path)) {
                kept.push(Project { path, optional });
            }
        }
        Self {
            global,
            projects: kept,
            pin: None,
            overlay: None,
            record: None,
        }
    }

    /// Whether quota counts here, by the one precedence of every surface: the pin, then the
    /// overlay over the global file, then on. `texts` are the project texts already read.
    fn quota_aware(&self, global: &str, texts: &[(&Path, &str)]) -> bool {
        let mut layers = vec![(self.global.as_path(), global)];
        let same = |one: &Path, other: &Path| one == other || crate::doors::same_path(one, other);
        let overlay = self
            .overlay
            .as_deref()
            .filter(|overlay| !same(&self.global, overlay));
        let held = overlay
            .and_then(|overlay| texts.iter().find(|(path, _)| same(path, overlay)))
            .copied();
        // Only an overlay no project layer reads is read here; like every reader of this key,
        // an unreadable one states nothing.
        let own = overlay
            .filter(|_| held.is_none())
            .and_then(|path| Some((path, crate::config::read_present(path).ok()??)));
        layers.extend(held);
        layers.extend(own.as_ref().map(|(path, text)| (*path, text.as_str())));
        let configured = crate::config::workspace_keys_in(&layers, &["quota"]);
        let configured = configured.first().and_then(Option::as_deref);
        crate::config::resolve_quota_aware(self.pin.as_deref(), configured)
    }
}

/// The one value of `key` in a session meta; an empty value is no value.
fn row<'a>(bytes: &'a [u8], key: &str) -> Result<Option<&'a str>, String> {
    if crate::meta::first_value(bytes, key).is_none() {
        return Ok(None);
    }
    crate::meta::sole_value(bytes, key)
        .and_then(|value| std::str::from_utf8(value).ok())
        .map(|value| Some(value).filter(|value| !value.is_empty()))
        .ok_or_else(|| format!("the session record's {key} row is damaged"))
}

/// [`row`] as a path: a relative one names another file in every other directory.
fn place<'a>(bytes: &'a [u8], key: &str) -> Result<Option<&'a str>, String> {
    match row(bytes, key)? {
        Some(path) if !Path::new(path).is_absolute() => {
            Err(format!("the session record's {key} row is a relative path"))
        }
        path => Ok(path),
    }
}

pub(crate) use producer::Witness;

pub(crate) struct Fit {
    pub provider: Option<&'static str>,
    pub command: crate::config::ResolvedCommand,
    pub name: String,
    pub tier: Tier,
    pub left: Option<f64>,
    pub rank: usize,
}

pub(crate) struct Pool {
    pub requested: Tier,
    pub fits: Vec<Fit>,
    pub reasons: Vec<String>,
    pub witness: Option<Witness>,
}

pub(crate) fn pool(inputs: &Inputs<'_>, ask: &Ask, size: &str) -> Result<Pool, String> {
    let files = Files::of(inputs, ask.session.as_deref())?;
    let read = Read::of(&files)?;
    let requested = Tier::requested(&read.file, &read.text, &ask.role, size)?;
    let proof = ask
        .against
        .as_deref()
        .map(|name| {
            let record = files.record.as_ref().ok_or("missing producer session")?;
            record.names(ask.session.as_deref().ok_or("missing session")?, name)?;
            producer::pinned(record, name).map_err(|why| format!("producer {name}: {why}"))
        })
        .transpose()?;
    ranked_pool(&read, inputs, ask, requested, proof, None)
}

impl Read {
    pub(crate) fn preview(inputs: &Inputs<'_>) -> Result<(Self, bool), String> {
        let mut files = Files::of(inputs, None)?;
        for project in &mut files.projects {
            project.optional = true;
        }
        let text = crate::config::read_present(&files.global).map_err(|why| why.to_string())?;
        let missing = text.is_none();
        Ok((Self::from_text(&files, text.unwrap_or_default())?, missing))
    }

    pub(crate) fn setup(
        &self,
        inputs: &Inputs<'_>,
        session: Option<&str>,
        role: &str,
        size: &str,
        pin: Option<&str>,
    ) -> Result<Pool, String> {
        let ask = Ask {
            role: role.to_owned(),
            class: Class::Ordinary,
            session: session.map(str::to_owned),
            burn: false,
            pair: None,
            strong: false,
            against: None,
        };
        let requested = if size.is_empty() {
            Tier::Chore
        } else {
            Tier::requested(&self.file, &self.text, role, size)?
        };
        ranked_pool(self, inputs, &ask, requested, None, Some((size, pin)))
    }
}

fn ranked_pool(
    read: &Read,
    inputs: &Inputs<'_>,
    ask: &Ask,
    requested: Tier,
    proof: Option<(Proven, Witness)>,
    preview: Option<(&str, Option<&str>)>,
) -> Result<Pool, String> {
    // A setup specifies a size for an automatic role or an empty size for one bare profile.
    let exact = matches!(preview, Some(("", _)));
    let (producer, witness) =
        proof.map_or((None, None), |(proof, pin)| (Some(Ok(proof)), Some(pin)));
    let mut observed = read.observed(inputs, producer.as_ref());
    observed.picking = true;
    let mut fits = Vec::new();
    let mut reasons = Vec::new();
    let order = read.policy.order(&ask.role);
    for &(profile, client) in &observed.candidates {
        let name = client.map_or_else(|| profile.to_owned(), |label| format!("{profile}@{label}"));
        if let Some((size, pin)) = preview
            && pin
                .or_else(|| size.is_empty().then_some(ask.role.as_str()))
                .is_some_and(|wanted| wanted != name)
        {
            continue;
        }
        // Setup seats start through the layered launch config. Ordinary approved
        // spawns run the global pair alone, even when the project shadows it.
        if preview.is_some() && read.setup_shadowed(profile, client, inputs.home) {
            reasons.push(format!("{}: project config redefines it", cell(&name)));
            continue;
        }
        let refusal = match read.judged((profile, client), ask, &observed, inputs.home, exact) {
            Judged::NoPolicy => "missing [admission]".to_owned(),
            Judged::Excluded(why) if preview.is_some() => why
                .iter()
                .map(|note| preview_rule(note))
                .collect::<Vec<_>>()
                .join(", "),
            Judged::Excluded(why) => why.join(", "),
            Judged::Admitted(row) => {
                if let Some(tier) = row.shown.tier.or(exact.then_some(requested)) {
                    let rank = match order {
                        Order::Listed(names) => names.iter().position(|p| p == profile),
                        _ => None,
                    };
                    let command = match client {
                        Some(label) => {
                            let pair = read
                                .global
                                .command_with_client(profile, label, inputs.home)
                                .map_err(|_| "pair no longer resolves")?;
                            if let Some(why) = crate::run::pair_judge::automatic_account_refusal(
                                &read.global,
                                label,
                                &pair.command,
                                inputs.home,
                            ) {
                                reasons.push(format!("{}: {why}", cell(&name)));
                                continue;
                            }
                            pair.command
                        }
                        None => read
                            .global
                            .command(profile, inputs.home)
                            .map_err(|why| why.to_string())?
                            .ok_or("profile disappeared")?,
                    };
                    fits.push(Fit {
                        provider: pair::provider(&row.shown, command.as_str()),
                        command,
                        name,
                        tier,
                        left: row.quota.left,
                        rank: rank.unwrap_or(usize::MAX),
                    });
                    continue;
                }
                "missing tier".to_owned()
            }
        };
        reasons.push(format!("{}: {}", cell(&name), cell(&refusal)));
    }
    Ok(Pool {
        requested,
        fits,
        reasons,
        witness,
    })
}

/// For holds, show only a known status optionally followed by " here" or " there".
fn preview_rule(note: &str) -> &str {
    let (field, detail) = note.split_once(": ").unwrap_or((note, ""));
    let status = match detail.rsplit_once(' ') {
        Some((word, "here" | "there")) => word,
        _ => detail,
    };
    match field {
        "hold" | "project hold" => match status {
            "paused" | "suspended" | "pending" | "maintenance" | "on hold" | "later"
            | "unavailable" => note,
            _ => field,
        },
        _ if note.starts_with("vendor block ") => "vendor block",
        _ if note.starts_with("effort ") && note.ends_with("is explicit-only") => {
            "effort is explicit-only"
        }
        _ if note.starts_with("effort ") => "check efforts=",
        _ if note.starts_with("model=") => "check model=",
        _ if note.starts_with("does not resolve") => "profile command does not resolve",
        _ if note.starts_with("project config") => "project config redefines it",
        _ if note.starts_with("sessions=") || field == "data=private" => note,
        _ if note.starts_with("clients=") => "check clients=",
        _ if matches!(field, "use=explicit" | "use=sparing") => field,
        _ if note.starts_with("roles=") => "check roles=",
        _ if note.contains("row unusable") => note
            .split('"')
            .nth(1)
            .filter(|key| crate::config::is_config_key(key) && note.ends_with("is not a token)"))
            .unwrap_or("unusable [admission] row"),
        _ => "check admission or quota",
    }
}

/// Everything read from the files, each read once.
pub(crate) struct Read {
    policy: Policy,
    pairs: crate::pairs::ApprovedPairs,
    pub(crate) global: IdentityConfig,
    layered: Vec<IdentityConfig>,
    /// The global file, and the one version of its text that everything above came from.
    file: PathBuf,
    pub(crate) text: String,
    quota_aware: bool,
}

impl Read {
    fn of(files: &Files) -> Result<Self, String> {
        let text = crate::config::read_selected(&files.global).map_err(|why| why.to_string())?;
        Self::from_text(files, text)
    }

    fn from_text(files: &Files, text: String) -> Result<Self, String> {
        let mut projects = Vec::new();
        for Project { path, optional } in &files.projects {
            match crate::config::read_present(path).map_err(|why| why.to_string())? {
                Some(text) => projects.push((path.as_path(), text)),
                None if *optional => {}
                None => return Err(format!("no project config at {}", path.display())),
            }
        }
        let projects: Vec<(&Path, &str)> = projects
            .iter()
            .map(|(path, text)| (*path, text.as_str()))
            .collect();
        let global = (files.global.as_path(), text.as_str());
        let layered = projects
            .iter()
            .map(|project| crate::config::parse_identity_layers(&[global, *project]))
            .collect::<Result<_, _>>()
            .map_err(|why| why.to_string())?;
        Ok(Self {
            policy: crate::admission::parse_in(global.0, global.1, &projects)?,
            pairs: crate::pairs::parse_in(global.0, global.1),
            global: crate::config::parse_identity_layers(&[global])
                .map_err(|why| why.to_string())?,
            layered,
            quota_aware: files.quota_aware(&text, &projects),
            file: files.global.clone(),
            text,
        })
    }

    /// Every configured profile once: the global ones in order, then the projects' own.
    fn profiles(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        std::iter::once(&self.global)
            .chain(&self.layered)
            .flat_map(|cfg| &cfg.profiles)
            .map(|(name, _)| name.as_str())
            .filter(|name| seen.insert(*name))
            .collect()
    }

    /// The clients `[client_pairs]` approves for each profile it names: the configured ones
    /// in `[clients]` order, then the approved labels no row configures.
    fn approved(&self) -> Vec<(&str, Vec<&str>)> {
        let configured: HashMap<&str, usize> = self
            .global
            .clients
            .iter()
            .map(|(label, _)| label.as_str())
            .zip(0..)
            .collect();
        let place = |label: &&str| configured.get(label).copied().unwrap_or(usize::MAX);
        self.pairs
            .approved()
            .map(|(profile, clients)| {
                let mut clients: Vec<&str> = clients.iter().map(String::as_str).collect();
                clients.sort_by_key(place);
                (profile, clients)
            })
            .collect()
    }

    fn setup_shadowed(&self, profile: &str, client: Option<&str>, home: Option<&Path>) -> bool {
        let own = self.global.profile_client_label(profile);
        self.layered.iter().any(|cfg| {
            // The adapter check reads the profile's own tool even on a pair.
            let changed = |key: &str| cfg.client(key) != self.global.client(key);
            cfg.profile(profile) != self.global.profile(profile)
                || cfg.profile_client_label(profile) != own
                || own.as_deref().is_some_and(changed)
                || client.is_some_and(changed)
        }) || (client.is_none() && self.redefined(profile, home))
    }

    /// Whether some project layer makes `profile` resolve to another command or client.
    fn redefined(&self, profile: &str, home: Option<&Path>) -> bool {
        let command = |cfg: &IdentityConfig| cfg.command(profile, home).ok().flatten();
        let bound = command(&self.global);
        self.layered.iter().any(|cfg| command(cfg) != bound)
    }

    /// Every candidate, and what the stored records say about them, each record read once.
    fn observed<'a>(
        &'a self,
        inputs: &Inputs<'_>,
        producer: Option<&'a Result<Proven, Unproven>>,
    ) -> Observed<'a> {
        let profiles = self.profiles();
        let approved = self.approved();
        let clients: HashMap<&str, &[&str]> = approved
            .iter()
            .map(|(profile, clients)| (*profile, clients.as_slice()))
            .collect();
        // An approval outlives its profile row; it is judged and explained all the same.
        let stale = approved
            .iter()
            .map(|(profile, _)| profile)
            .filter(|profile| !profiles.contains(profile));
        let mut candidates: Vec<(&str, Option<&str>)> = Vec::new();
        for profile in profiles.iter().chain(stale) {
            if profiles.contains(profile) {
                candidates.push((*profile, None));
            }
            let clients = clients.get(profile).copied().unwrap_or_default();
            candidates.extend(clients.iter().map(|client| (*profile, Some(*client))));
        }
        let named: Vec<(&str, Option<&str>)> = candidates
            .iter()
            .copied()
            .filter(|(profile, _)| self.policy.names(profile))
            .collect();
        let held = HeldConfig {
            file: &self.file,
            text: &self.text,
        };
        Observed {
            picking: false,
            evidence: self
                .quota_aware
                .then(|| Evidence::read(inputs, held, &self.global, named.iter().copied())),
            blocks: named
                .iter()
                .filter_map(|&(profile, client)| {
                    let cfg = &self.global;
                    let block = crate::quota::advise::vendor_block(inputs, cfg, profile, client)?;
                    Some(((profile, client), block))
                })
                .collect(),
            configured: profiles.into_iter().collect(),
            candidates,
            producer,
        }
    }

    /// Judge `profile`, through `client` when it is a pair.
    fn judged(
        &self,
        (profile, client): (&str, Option<&str>),
        ask: &Ask,
        observed: &Observed<'_>,
        home: Option<&Path>,
        exact: bool,
    ) -> Judged {
        if !self.policy.names(profile) {
            return Judged::NoPolicy;
        }
        let facts = crate::profile::option_facts(&self.global, profile, client, home);
        // A pair runs the global text alone, so no project row reaches it.
        let project_only = client.is_none() && self.global.profile(profile).is_none();
        if !project_only && let Some(why) = unresolved(&facts) {
            return Judged::Excluded(vec![format!("does not resolve ({why})")]);
        }
        if project_only || (client.is_none() && self.redefined(profile, home)) {
            return Judged::Excluded(vec!["project config redefines it".to_owned()]);
        }
        let model = match facts.stated_model() {
            Model::Named(word) => Some(word),
            Model::Flagless | Model::Unreadable => None,
        };
        let mut quota = observed
            .evidence
            .as_ref()
            .map_or_else(Advice::default, |evidence| {
                evidence.advise(
                    &Asked {
                        profile,
                        client,
                        tool: facts.harness.known().copied(),
                        model,
                        burn: ask.burn,
                    },
                    observed.picking,
                )
            });
        if let Some(block) = observed.blocks.get(&(profile, client)) {
            quota.against.insert(0, block.clone());
            quota.burn = None;
            quota.use_it = None;
        }
        let subject = Subject {
            effort: facts.effort.known().map(String::as_str),
            client: facts.client.known().map(String::as_str),
            model: facts.stated_model(),
            use_it: quota.use_it.as_deref(),
        };
        let proven = observed.producer.and_then(|outcome| outcome.as_ref().ok());
        let verdict = if exact {
            self.policy
                .judge_seat(profile, &subject, &ask.query(), true)
        } else {
            self.policy.judge(profile, &subject, &ask.query())
        };
        match verdict {
            Verdict::NoPolicy => Judged::NoPolicy,
            Verdict::Unusable(why) => {
                Judged::Excluded(vec![format!("[admission] row unusable ({why})")])
            }
            Verdict::Withheld(mut reasons) => {
                reasons.append(&mut quota.against);
                if let (Some(proven), Some(row)) = (proven, self.policy.row(profile)) {
                    reasons.extend(proven.excludes(&Shown::of(row, facts)));
                }
                Judged::Excluded(reasons)
            }
            Verdict::Admitted(row, mut reasons) => {
                let twin = Twin::of(&facts);
                let shown = Shown::of(row, facts);
                let mut same = proven.map_or_else(Vec::new, |proven| proven.excludes(&shown));
                if observed.picking
                    && let Some(producer) = proven
                {
                    let command =
                        crate::profile::option_command(&self.global, profile, client, home);
                    if !same.is_empty() || producer.conflicts(&shown, command.as_ref()) {
                        same.push("a different provider is not proved".to_owned());
                    }
                }
                if !quota.against.is_empty() || !same.is_empty() {
                    // What the flag would do is said only where nothing else is missing.
                    quota.against.extend(quota.burn.filter(|_| same.is_empty()));
                    quota.against.extend(same);
                    return Judged::Excluded(quota.against);
                }
                reasons.extend(proven.map(|_| producer::CONFIRM.to_owned()));
                Judged::Admitted(Box::new(Admitted {
                    shown,
                    reasons,
                    quota,
                    twin,
                }))
            }
        }
    }

    /// The report, or both reports and their pairs.
    fn render(
        &self,
        ask: &Ask,
        inputs: &Inputs<'_>,
        producer: Option<&Result<Proven, Unproven>>,
    ) -> String {
        let observed = self.observed(inputs, producer);
        let (mut text, drivers) = self.report(ask, &observed, inputs);
        if let Some(role) = &ask.pair {
            let second = Ask {
                role: role.clone(),
                ..ask.clone()
            };
            let (other, navigators) = self.report(&second, &observed, inputs);
            text.push_str(&other);
            let asked = pair::Asked {
                driver: &ask.role,
                navigator: role,
                class: ask.class,
                strong: ask.strong,
            };
            text.push_str(&pair::joint(
                &self.policy,
                &asked,
                &observed.configured,
                &drivers.candidates,
                &navigators.candidates,
            ));
        }
        text
    }

    /// One role's report, as text and as ordered candidates.
    fn report(&self, ask: &Ask, observed: &Observed<'_>, inputs: &Inputs<'_>) -> (String, Report) {
        let mut report = Report::default();
        let order = self.policy.order(&ask.role);
        let ranks: HashMap<&str, usize> = match order {
            Order::Listed(names) => names.iter().map(String::as_str).zip(1..).collect(),
            Order::Unusable(_) | Order::Unlisted => HashMap::new(),
        };
        for &(profile, client) in &observed.candidates {
            let judged = self.judged((profile, client), ask, observed, inputs.home, false);
            report.take((profile, client), ranks.get(profile).copied(), judged);
        }
        self.notes(ask, order, &observed.configured, &mut report);
        let moved = report.arrange();
        let mut header = self.header(ask, order, &moved, inputs.now);
        if let Some(outcome) = observed.producer {
            let _ = writeln!(header, "{}", cell(&producer::line(outcome)));
        }
        (report.text(&header, order, &ask.role), report)
    }

    fn header(&self, ask: &Ask, order: Order<'_>, moved: &[&str], now: i64) -> String {
        let session = ask.session.as_deref();
        let data = session.map_or(Data::Unknown, |name| self.policy.data_of(name));
        let role = &ask.role;
        let order = match order {
            Order::Listed(_) => {
                format!("[roles] {role}, then other admitted profiles in [profiles] order.")
            }
            Order::Unusable(why) => {
                format!("[profiles] order ([roles] {role} is unusable: {why}).")
            }
            Order::Unlisted => format!("[profiles] order ([roles] names no {role} list)."),
        };
        let moved = if moved.is_empty() {
            String::new()
        } else {
            format!(" Moved by {}.", moved.join(" and "))
        };
        let quota = if self.quota_aware {
            format!(
                "Quota: stored readings at {}; no vendor is asked; a pane's usage-limit line is not read.",
                Timestamp::from_epoch(now)
            )
        } else {
            "Quota not applied (ae quota shows it).".to_owned()
        };
        format!(
            "Profile advice: role={role} class={} session={} data={}\n\
             ae profiles gives advice. Only automatic spawn uses that advice to choose. An explicit --using keeps its current checks.\n\
             {quota} A claimed or declared lab never gates rule 11.\n\
             Order: {}{moved}\n",
            ask.class.word(),
            session.unwrap_or("none"),
            data.word(),
            cell(&order),
        )
    }

    fn notes(&self, ask: &Ask, order: Order<'_>, configured: &HashSet<&str>, report: &mut Report) {
        let role = &ask.role;
        match order {
            Order::Listed(names) => {
                for name in names
                    .iter()
                    .filter(|name| !configured.contains(name.as_str()))
                {
                    report.note(&format!("[roles] {role} names no profile '{name}'"));
                }
            }
            Order::Unusable(why) => report.note(&format!("[roles] {role} is unusable ({why})")),
            Order::Unlisted => {}
        }
        for name in self
            .policy
            .profiles()
            .filter(|name| !configured.contains(name))
        {
            report.note(&format!("[admission] names no profile '{name}'"));
        }
        if let Some(name) = &ask.session
            && let Some(why) = self.policy.data_refusal(name)
        {
            report.note(&format!("[session_data] {name} is unusable ({why})"));
        }
        for note in self.policy.notes() {
            report.note(note);
        }
    }
}

impl Ask {
    /// The words inside their grammars and together, asked before any file is named.
    fn checked(&self) -> Result<(), String> {
        for role in std::iter::once(&self.role).chain(&self.pair) {
            if !crate::admission::is_role(role) {
                return Err(format!("{role:?} is not a role word"));
            }
        }
        if self.strong && self.pair.is_none() {
            return Err("--strong needs --pair".to_owned());
        }
        if self.against.is_some() && self.pair.is_some() {
            return Err("--against and --pair exclude each other".to_owned());
        }
        match &self.session {
            Some(name) if !crate::config::is_session_name(name) => {
                Err(format!("{name:?} is not a session name"))
            }
            _ => Ok(()),
        }
    }

    fn query(&self) -> Query<'_> {
        Query {
            role: &self.role,
            class: self.class,
            session: self.session.as_deref(),
        }
    }
}

/// Why the command of `facts` runs no harness a pane start would accept.
fn unresolved(facts: &Facts) -> Option<&str> {
    match &facts.launches {
        Fact::Unknown(why) => Some(why.as_str()),
        Fact::Ambiguous(_) => Some("more than one harness"),
        Fact::Known(..) => None,
    }
}

/// What every candidate of one command is judged over.
struct Observed<'a> {
    picking: bool,
    candidates: Vec<(&'a str, Option<&'a str>)>,
    configured: HashSet<&'a str>,
    /// The stored quota evidence, unless quota is off here.
    evidence: Option<Evidence>,
    /// The vendor block that stands on a candidate's scope.
    blocks: HashMap<(&'a str, Option<&'a str>), String>,
    /// What `--against` proved, when it was asked.
    producer: Option<&'a Result<Proven, Unproven>>,
}

/// The facts half of a candidate line; a pair is judged by the same values.
struct Shown {
    tier: Option<Tier>,
    client: Fact<String>,
    model: String,
    effort: Fact<String>,
    route: String,
    /// `None` when the model word is unreadable: the catalog claims a lab for a word.
    claimed: Option<Fact<String>>,
    declared: Option<String>,
}

impl Shown {
    fn of(row: &crate::admission::Row, facts: Facts) -> Self {
        let (model, named) = match (facts.stated_model(), row.model()) {
            (Model::Named(word), _) => (word.to_owned(), true),
            (Model::Flagless, Some(declared)) => (format!("{declared} (declared)"), false),
            _ if matches!(facts.model, Fact::Ambiguous(_)) => ("ambiguous".to_owned(), false),
            _ => ("unknown".to_owned(), false),
        };
        let unrouted = facts
            .harness
            .known()
            .is_some_and(|tool| tool.fact_spelling().route == crate::tool::FactRoute::None);
        let route = match &facts.route {
            Fact::Unknown(_) if unrouted => "none",
            route => word(route),
        };
        let identity = facts.identity.declaring(row.declared_lab());
        Self {
            tier: row.tier(),
            model,
            route: route.to_owned(),
            claimed: named.then_some(identity.claimed_lab),
            declared: identity.declared_lab.known().cloned(),
            client: facts.client,
            effort: facts.effort,
        }
    }
}

impl std::fmt::Display for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let claimed = self.claimed.as_ref().and_then(Fact::known);
        let labs: Vec<String> = [(claimed, "claimed"), (self.declared.as_ref(), "declared")]
            .into_iter()
            .filter_map(|(lab, source)| Some(format!("{} ({source})", lab?)))
            .collect();
        let labs = if labs.is_empty() {
            "unknown".to_owned()
        } else {
            labs.join(", ")
        };
        write!(
            f,
            "tier={} client={} model={} effort={} route={} lab={labs}",
            self.tier.map_or("none", Tier::word),
            word(&self.client),
            self.model,
            word(&self.effort),
            self.route,
        )
    }
}

/// A fact as a candidate line prints it.
fn word(fact: &Fact<String>) -> &str {
    match fact {
        Fact::Known(word, _) => word,
        Fact::Unknown(_) => "unknown",
        Fact::Ambiguous(_) => "ambiguous",
    }
}

/// One candidate's outcome.
enum Judged {
    NoPolicy,
    Excluded(Vec<String>),
    Admitted(Box<Admitted>),
}

/// What an admitted candidate prints and is ordered by.
struct Admitted {
    shown: Shown,
    reasons: Vec<String>,
    quota: Advice,
    twin: Option<Twin>,
}

/// The facts two candidates must share, all known, before SPREAD may trade their places.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Twin {
    tool: ToolKind,
    model: String,
    effort: String,
}

impl Twin {
    fn of(facts: &Facts) -> Option<Self> {
        let Model::Named(model) = facts.stated_model() else {
            return None;
        };
        Some(Self {
            tool: *facts.harness.known()?,
            model: model.to_owned(),
            effort: facts.effort.known()?.clone(),
        })
    }
}

/// The report before it is ordered.
#[derive(Default)]
struct Report {
    candidates: Vec<Candidate>,
    excluded: Vec<String>,
    no_policy: Vec<String>,
    notes: Vec<String>,
}

struct Candidate {
    name: String,
    profile: String,
    rank: Option<usize>,
    admitted: Admitted,
}

impl Candidate {
    /// The rate SPREAD compares, when nothing else with `account` may hold this slot.
    fn spreads(&self, among: &[&Self]) -> Option<f64> {
        let quota = &self.admitted.quota;
        let account = quota.account.as_ref()?;
        let same = |other: &&&Self| other.admitted.quota.account.as_ref() == Some(account);
        quota
            .spread
            .filter(|_| among.iter().filter(same).count() == 1)
    }
}

impl Report {
    fn take(
        &mut self,
        (profile, client): (&str, Option<&str>),
        rank: Option<usize>,
        judged: Judged,
    ) {
        let name = client.map_or_else(
            || profile.to_owned(),
            |client| format!("{profile}@{client}"),
        );
        match judged {
            Judged::NoPolicy => self.no_policy.push(name),
            Judged::Excluded(reasons) => {
                self.excluded
                    .push(format!("excluded {name}: {}", reasons.join("; ")));
            }
            Judged::Admitted(admitted) => self.candidates.push(Candidate {
                name,
                profile: profile.to_owned(),
                rank,
                admitted: *admitted,
            }),
        }
    }

    /// Put the candidates in their final order, and name the rules that moved one. Every sort
    /// is stable, so equal ranks keep the `[profiles]` order and a pair follows its profile.
    fn arrange(&mut self) -> Vec<&'static str> {
        self.candidates
            .sort_by_key(|candidate| candidate.rank.unwrap_or(usize::MAX));
        let spread = self.spread();
        let used = self.use_it();
        [("SPREAD", spread), ("USE IT", used)]
            .into_iter()
            .filter_map(|(rule, moved)| moved.then_some(rule))
            .collect()
    }

    /// SPREAD: proven twins on other accounts trade places, the one with more to spend per hour
    /// first, inside the listed block and inside the unlisted one. A row without a value and
    /// rows that share an account keep their slots.
    fn spread(&mut self) -> bool {
        let mut order: Vec<usize> = (0..self.candidates.len()).collect();
        let mut seen: Vec<(bool, &Twin)> = Vec::new();
        for candidate in &self.candidates {
            let Some(twin) = &candidate.admitted.twin else {
                continue;
            };
            let listed = candidate.rank.is_some();
            if seen.contains(&(listed, twin)) {
                continue;
            }
            seen.push((listed, twin));
            let twins: Vec<(usize, &Candidate)> = self
                .candidates
                .iter()
                .enumerate()
                .filter(|(_, other)| {
                    other.rank.is_some() == listed && other.admitted.twin.as_ref() == Some(twin)
                })
                .collect();
            let among: Vec<&Candidate> = twins.iter().map(|(_, other)| *other).collect();
            let mut ranked: Vec<(usize, f64)> = twins
                .iter()
                .filter_map(|(at, other)| Some((*at, other.spreads(&among)?)))
                .collect();
            let slots: Vec<usize> = ranked.iter().map(|(at, _)| *at).collect();
            ranked.sort_by(|left, right| right.1.total_cmp(&left.1));
            for (slot, (from, _)) in slots.into_iter().zip(ranked) {
                if let Some(place) = order.get_mut(slot) {
                    *place = from;
                }
            }
        }
        self.place(&order, |candidate, old| {
            let value = candidate.admitted.quota.spread.unwrap_or_default();
            let line = format!(
                "SPREAD: {value:.2}%/h to spend, moved from place {}",
                old + 1
            );
            candidate.admitted.quota.lines.push(line);
        })
    }

    /// USE IT: every scope with spare capacity first, in the order it had.
    fn use_it(&mut self) -> bool {
        let spare = |at: &usize| {
            self.candidates
                .get(*at)
                .is_some_and(|candidate| candidate.admitted.quota.use_it.is_some())
        };
        let (mut order, rest): (Vec<usize>, Vec<usize>) =
            (0..self.candidates.len()).partition(spare);
        order.extend(rest);
        for candidate in &mut self.candidates {
            let quota = &mut candidate.admitted.quota;
            quota
                .lines
                .extend(quota.use_it.as_ref().map(|why| format!("USE IT: {why}")));
        }
        self.place(&order, |candidate, old| {
            let quota = &mut candidate.admitted.quota;
            // The last line is the rule's own, printed above.
            if quota.use_it.is_some()
                && let Some(line) = quota.lines.last_mut()
            {
                let _ = write!(line, "; moved from place {}", old + 1);
            }
        })
    }

    /// Take `order` as the new places, tell every moved candidate its old one, and say whether
    /// any moved.
    fn place(&mut self, order: &[usize], told: impl Fn(&mut Candidate, usize)) -> bool {
        let mut held: Vec<Option<Candidate>> = std::mem::take(&mut self.candidates)
            .into_iter()
            .map(Some)
            .collect();
        let mut moved = false;
        for (new, old) in order.iter().copied().enumerate() {
            let Some(mut candidate) = held.get_mut(old).and_then(Option::take) else {
                continue;
            };
            if new != old {
                moved = true;
                told(&mut candidate, old);
            }
            self.candidates.push(candidate);
        }
        moved
    }

    fn note(&mut self, text: &str) {
        self.notes.push(format!("note: {text}"));
    }

    /// The whole text.
    fn text(&self, header: &str, order: Order<'_>, role: &str) -> String {
        let mut text = header.to_owned();
        let mut line = |words: &str| {
            let _ = writeln!(text, "{}", cell(words));
        };
        if self.candidates.is_empty() {
            line(&format!("no candidate for {role}"));
        }
        for (candidate, place) in self.candidates.iter().zip(1_usize..) {
            let mut reasons = candidate.admitted.reasons.clone();
            match (order, candidate.rank) {
                (Order::Listed(_), Some(rank)) => reasons.push(format!("[roles] {role} #{rank}")),
                (Order::Listed(_), None) => reasons.push(format!("not in [roles] {role}")),
                _ => {}
            }
            line(&format!(
                "candidate {place} {} {}",
                candidate.name, candidate.admitted.shown
            ));
            line(&format!("  because {}", reasons.join("; ")));
            for held in &candidate.admitted.quota.lines {
                line(&format!("  {held}"));
            }
        }
        for excluded in &self.excluded {
            line(excluded);
        }
        if !self.no_policy.is_empty() {
            line(&format!(
                "excluded (no policy; prose governs): {}",
                self.no_policy.join(", ")
            ));
        }
        for note in self.notes.iter().take(NOTES_MAX) {
            line(note);
        }
        if self.notes.len() > NOTES_MAX {
            line("note: more notes are not shown");
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Ask, Class, Files, parse_args, run};
    use crate::quota::Inputs;

    /// A global config, one session record and its project's own config.
    struct World(PathBuf);

    impl World {
        fn new(global: &str) -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static N: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "ae-advice-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let world = Self(root);
            for dir in ["sessions/home", "origin/.ae"] {
                std::fs::create_dir_all(world.0.join(dir)).expect("a fixture directory");
            }
            world.write("config", global);
            world.write(
                "sessions/home/meta",
                &format!(
                    "session=home\nconfig={0}/config\norigin={0}/origin\n",
                    world.0.display()
                ),
            );
            world
        }

        fn write(&self, file: &str, text: &str) {
            std::fs::write(self.0.join(file), text).expect("a fixture file");
        }

        /// The exit code and what was printed, for the role `build`.
        fn advise(&self, session: Option<&str>) -> (u8, String, String) {
            self.advise_at(session, 0, false)
        }

        fn advise_at(&self, session: Option<&str>, now: i64, burn: bool) -> (u8, String, String) {
            let (global, sessions) = (self.0.join("config"), self.0.join("sessions"));
            let inputs = Inputs {
                home: Some(&self.0),
                global: Some(&global),
                local: None,
                sessions: Some(&sessions),
                now,
            };
            let ask = Ask {
                role: "build".to_owned(),
                class: Class::Ordinary,
                session: session.map(str::to_owned),
                burn,
                pair: None,
                strong: false,
                against: None,
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(&inputs, &ask, &mut out, &mut err).expect("a byte buffer");
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            (code, text(&out), text(&err))
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const ONE: &str = "[clients]\nbase = claude\n[profiles]\nx = base --effort high\n\
                       [admission]\nx = roles=build\n";

    /// 2026-09-08T09:10:00Z, inside the day the rollout ids below name.
    const NOW: i64 = 1_788_858_600;

    const CODEX: &str = "[profiles]\np = cx --model gpt-6.2-sol -c model_reasoning_effort=high\n\
                         [admission]\np = roles=build";

    const CAP: &str = r#","spend_control_reached":true"#;
    const CLEAR: &str = r#","spend_control_reached":false"#;
    const CREDIT: &str = r#","credits":{"has_credits":true,"unlimited":false,"balance":"12"}"#;
    const EMPTY: &str = r#","credits":{"has_credits":false,"unlimited":false,"balance":"0"}"#;

    /// The report over one codex account with these rollouts, each its records.
    fn over(rollouts: &[&[String]], policy: &str, burn: bool) -> String {
        let world = codex(rollouts, policy);
        let (code, out, err) = world.advise_at(None, NOW, burn);
        assert_eq!((code, err.as_str()), (0, ""));
        out
    }

    fn codex(rollouts: &[&[String]], policy: &str) -> World {
        let world = World::new("");
        let root = world.0.display().to_string();
        let client = format!("[clients]\ncx = codex config_home={root}/cx\n{CODEX}{policy}\n");
        world.write("config", &client);
        let day = "cx/sessions/2026/09/08";
        std::fs::create_dir_all(world.0.join(day)).expect("a rollout day");
        for (index, records) in rollouts.iter().enumerate() {
            let id = format!("01a08046-200{index}-7abc-8abc-00000000000{index}");
            let session = format!("sessions/rollout-{index}");
            std::fs::create_dir_all(world.0.join(&session)).expect("a session record");
            world.write(
                &format!("{session}/meta"),
                &format!(
                    "schema=2\nseat.main=lead\nprofile.main=p\nharness_session.main={id}\n\
                     agent_bin.main=codex\nconfig_home.main={root}/cx\n"
                ),
            );
            world.write(
                &format!("{day}/rollout-test-{id}.jsonl"),
                &format!("{}\n", records.join("\n")),
            );
        }
        world
    }

    /// One record of a weekly window, `before` seconds before `NOW`; no percentage is no window.
    fn record(before: i64, week: Option<&str>, rest: &str) -> String {
        let at = crate::time::Timestamp::from_epoch(NOW - before);
        let window = week.map_or_else(
            || "null".to_owned(),
            |used| {
                format!(
                    r#"{{"used_percent":{used},"window_minutes":10080,"resets_at":{}}}"#,
                    NOW + 3_600
                )
            },
        );
        format!(
            r#"{{"timestamp":"{at}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","plan_type":"pro","primary":{window},"secondary":null{rest}}}}}}}"#
        )
    }

    #[test]
    fn a_route_is_none_only_where_the_harness_spells_no_route() {
        let world = World::new(
            "[profiles]\nrouted = muse --model m1\nplain = grok --model m2\n\
             [admission]\nrouted = roles=build\nplain = roles=build\n",
        );
        let (code, out, err) = world.advise(None);
        assert_eq!((code, err.as_str()), (0, ""));
        for line in [
            "model=m1 effort=unknown route=unknown",
            "model=m2 effort=unknown route=none",
        ] {
            assert!(out.contains(line), "{out}");
        }
    }

    #[test]
    fn of_two_tied_readings_of_a_window_the_worse_is_named_in_any_order() {
        let used = |used| [record(60, Some(used), "")];
        for tied in [[used("96"), used("97")], [used("97"), used("96")]] {
            let out = over(&[&tied[0], &tied[1]], "", false);
            let named = |text: &str| out.contains(text);
            assert!(named("excluded p: parked: "), "{out}");
            assert!(named(" 97% (") && !named(" 96% ("), "{out}");
        }
    }

    #[test]
    fn one_rollout_is_judged_by_its_stamps_and_never_by_its_record_order() {
        let short = |before, used| record(before, Some(used), "").replace("10080", "300");
        let (reset, later) = ((NOW + 3_600).to_string(), (NOW + 7_200).to_string());
        let cases: &[([String; 2], &[&str], &[&str])] = &[
            (
                [record(60, Some("100"), ""), record(60, Some("94"), "")],
                &["excluded p: parked: ", " 100% ("],
                &["exhausted", "--burn"],
            ),
            (
                [record(61, Some("97"), ""), record(60, Some("94"), "")],
                &["candidate 1 p ", " 94% (", "80% step"],
                &["parked", "incomplete"],
            ),
            (
                [record(60, Some("70"), CAP), record(60, Some("70"), CLEAR)],
                &["candidate 1 p ", "spend cap unproven"],
                &["spend cap reached"],
            ),
            (
                [record(60, Some("70"), CAP), record(61, Some("70"), CLEAR)],
                &["excluded p: spend cap reached (fresh 1m)"],
                &["candidate 1"],
            ),
            (
                [
                    record(60, Some("97"), CREDIT),
                    record(60, Some("97"), EMPTY),
                ],
                &[
                    "excluded p: parked: ",
                    "credit relief unproven: claims at one instant disagree",
                ],
                &["exception CREDITS"],
            ),
            (
                [
                    record(60, Some("97"), CREDIT),
                    record(61, Some("97"), EMPTY),
                ],
                &["candidate 1 p ", "exception CREDITS"],
                &["parked"],
            ),
            (
                [record(61, Some("97"), ""), record(60, None, CLEAR)],
                &["excluded p: parked: ", "; --burn would lift it until "],
                &["spend cap"],
            ),
            (
                [record(60, Some("97"), ""), record(61, None, CLEAR)],
                &["excluded p: parked: ", "; --burn would lift it until "],
                &["spend cap"],
            ),
            (
                [record(61, None, CLEAR), record(60, Some("97"), CREDIT)],
                &["candidate 1 p ", "exception CREDITS"],
                &["parked"],
            ),
            (
                [
                    record(61, Some("100"), ""),
                    record(60, Some("10"), "").replace(&reset, "null"),
                ],
                &["excluded p: exhausted "],
                &["--burn"],
            ),
            (
                [record(61, Some("100"), ""), short(60, "10")],
                &["excluded p: exhausted "],
                &["--burn"],
            ),
            (
                [record(60, Some("100"), ""), short(61, "10")],
                &["excluded p: exhausted "],
                &["--burn"],
            ),
            (
                [
                    record(60, Some("97"), ""),
                    record(60, Some("97"), "").replace(&reset, &later),
                ],
                &["excluded p: parked: "],
                &["--burn"],
            ),
        ];
        for (records, shown, hidden) in cases {
            let [one, other] = records;
            let forward = over(&[&[one.clone(), other.clone()]], "", false);
            let backward = over(&[&[other.clone(), one.clone()]], "", false);
            assert_eq!(forward, backward);
            for word in *shown {
                assert!(forward.contains(word), "{word}: {forward}");
            }
            for word in *hidden {
                assert!(!forward.contains(word), "{word}: {forward}");
            }
        }
    }

    #[test]
    fn a_record_without_a_window_still_states_its_account_facts() {
        let full = |rest: &str| [record(120, Some("97"), rest)];
        let bare = |rest: &str| [record(60, None, rest)];
        for (older, newer, shown) in [
            (None, CAP, "excluded p: spend cap reached (fresh 1m)"),
            (
                Some(CLEAR),
                CAP,
                "excluded p: spend cap reached (fresh 1m); parked: ",
            ),
            (Some(CAP), CLEAR, "excluded p: parked: "),
            (Some(CREDIT), EMPTY, "excluded p: parked: "),
            (Some(CREDIT), CLEAR, "exception CREDITS: "),
            (Some(""), CLEAR, "; --burn would lift it until "),
            (None, CLEAR, "quota unknown (no stored reading)"),
        ] {
            let out = match older {
                Some(older) => over(&[&full(older), &bare(newer)], "", false),
                None => over(&[&bare(newer)], "", false),
            };
            assert!(out.contains(shown), "{shown}: {out}");
        }
    }

    #[test]
    fn the_burn_hint_stands_only_where_the_flag_alone_is_missing() {
        let parked = [record(60, Some("96"), "")];
        let hint = "; --burn would lift it until 2026-09-08T09:55:00Z\n";
        let out = over(&[&parked], "", false);
        assert!(
            out.contains("excluded p: parked: ") && out.contains(hint),
            "{out}"
        );
        let out = over(&[&parked], "", true);
        assert!(out.contains("exception BURN: "), "{out}");

        let out = over(&[&parked], " hold=\"paused\"", false);
        assert!(out.contains("paused; parked: "), "{out}");
        assert!(!out.contains("--burn"), "{out}");

        let world = codex(&[&parked], "");
        std::fs::create_dir_all(world.0.join("vendorblock")).expect("a block directory");
        world.write(
            "vendorblock/client-cx.rec",
            &format!(
                "version=1\ntool=codex\nclient=cx\nsince={}\nkind=account\nseat=s\nreason=r\n",
                NOW - 60
            ),
        );
        for burn in [false, true] {
            let (_, out, _) = world.advise_at(None, NOW, burn);
            assert!(out.contains("excluded p: vendor block client-cx "), "{out}");
            assert_eq!(out.contains("; parked: "), !burn, "{out}");
            assert!(!out.contains("--burn would"), "{out}");
        }
    }

    #[test]
    fn a_statusline_feed_ae_cannot_read_is_missing_evidence_and_an_absent_one_is_not() {
        let world = World::new("");
        let root = std::fs::canonicalize(&world.0).expect("a canonical root");
        world.write(
            "config",
            &format!(
                "[clients]\ncc = claude config_home={}/cc\n\
                 [profiles]\np = cc --model claude-opus-5-5 --effort high\n\
                 [admission]\np = roles=build\n",
                root.display()
            ),
        );
        for dir in ["cc", "quota-feed"] {
            std::fs::create_dir_all(world.0.join(dir)).expect("a fixture directory");
        }
        world.write(
            "cc/.claude.json",
            &format!(
                r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{},"utilization":{{"limits":[{{"kind":"weekly_all","percent":96,"resets_at":"{}","scope":null}}]}}}}}}"#,
                (NOW - 60) * 1_000,
                crate::time::Timestamp::from_epoch(NOW + 3_600),
            ),
        );
        let source = root.join("cc/.claude.json");
        let name = crate::quota::feed::file_name(&source);
        let good = format!(
            "ae-quota-feed 1\nscope {}\nreceived {}\nwindow session 1 {}\n",
            source.display(),
            NOW - 60,
            NOW + 3_600
        );
        for (feed, whole) in [
            (None, true),
            (Some(good.as_str()), true),
            (Some("damaged"), false),
        ] {
            if let Some(text) = feed {
                world.write(&format!("quota-feed/{name}"), text);
            }
            let (_, out, _) = world.advise_at(None, NOW, false);
            assert!(out.contains("excluded p: parked: weekly_all 96%"), "{out}");
            assert_eq!(out.contains("--burn would lift it"), whole, "{out}");
        }
    }

    #[test]
    fn a_project_text_already_read_says_whether_quota_counts_under_any_spelling() {
        let world = World::new("");
        let (global, plain) = (world.0.join("config"), world.0.join("origin/.ae/config"));
        let held = [(plain.as_path(), "[workspace]\nquota = off\n")];
        for (local, text, texts, counts) in [
            (None, None, &held[..], true),
            (Some("origin/.ae/config"), None, &held[..], false),
            (Some("origin/.ae/config"), None, &[][..], true),
            (
                Some("origin/../origin/.ae/config"),
                Some("[workspace]\nquota = on\n"),
                &held[..],
                false,
            ),
            (
                Some("origin/.ae/config"),
                Some("[workspace]\nquota = off\n"),
                &[][..],
                false,
            ),
        ] {
            if let Some(text) = text {
                world.write("origin/.ae/config", text);
            }
            let local = local.map(|path| world.0.join(path));
            let inputs = Inputs {
                home: Some(&world.0),
                global: Some(&global),
                local: local.as_deref(),
                sessions: None,
                now: NOW,
            };
            let files = Files::of(&inputs, None).expect("the selected files");
            assert_eq!(files.quota_aware("", texts), counts, "{local:?} {text:?}");
        }
    }

    #[test]
    fn a_hold_in_either_project_file_of_a_session_withholds() {
        let world = World::new(ONE);
        let (code, out, _) = world.advise(Some("home"));
        assert_eq!(code, 0);
        assert!(out.contains("\ncandidate 1 x "), "{out}");
        let meta = format!(
            "session=home\nconfig={0}/config\norigin={0}/origin\nlocal_config={0}/other\n",
            world.0.display()
        );
        world.write("sessions/home/meta", &meta);
        world.write("other", "[workspace]\n");
        for (file, rest) in [
            ("origin/.ae/config", "other"),
            ("other", "origin/.ae/config"),
        ] {
            world.write(file, "[admission]\nx = hold=\"paused\"\n");
            world.write(rest, "[workspace]\n");
            let (code, out, _) = world.advise(Some("home"));
            assert_eq!(code, 0);
            assert!(
                out.contains("\nexcluded x: project hold: paused\n"),
                "{out}"
            );
        }
    }

    #[test]
    fn a_damaged_session_record_is_refused_and_never_read_as_absent() {
        let world = World::new(ONE);
        world.write("other", "[workspace]\n");
        let root = world.0.display().to_string();
        let named = format!("session=home\nconfig={root}/config\n");
        for (meta, why) in [
            (
                format!("{named}origin={root}/origin\norigin={root}\nlocal_config={root}/other\n"),
                "the session record's origin row is damaged",
            ),
            (named.clone(), "session 'home' records no origin"),
            (
                format!(
                    "{named}origin={root}/origin\nlocal_config={root}/other\nlocal_config=/a\n"
                ),
                "the session record's local_config row is damaged",
            ),
            (
                format!("{named}origin={root}/origin\nlocal_config={root}/absent\n"),
                "/absent",
            ),
            (
                format!("session=home\norigin={root}/origin\n"),
                "session 'home' records no config",
            ),
            (
                format!("session=home\nconfig=config\norigin={root}/origin\n"),
                "the session record's config row is a relative path",
            ),
            (
                format!("{named}origin=origin\n"),
                "the session record's origin row is a relative path",
            ),
            (
                format!("{named}origin={root}/origin\nlocal_config=.ae/config\n"),
                "the session record's local_config row is a relative path",
            ),
            (
                format!("session=home\n{named}origin={root}/origin\n"),
                "the session record's session row is damaged",
            ),
            (
                format!("session=away\nconfig={root}/config\norigin={root}/origin\n"),
                "no session record proves 'home'",
            ),
        ] {
            world.write("sessions/home/meta", &meta);
            let (code, out, err) = world.advise(Some("home"));
            assert_eq!((code, out.as_str()), (1, ""), "{why}");
            assert!(err.contains(why), "{err}");
        }
    }

    #[test]
    fn a_session_outside_the_sessions_directory_proves_nothing() {
        let world = World::new(ONE);
        let meta = format!(
            "session=linked\nconfig={0}/config\norigin={0}/origin\n",
            world.0.display()
        );
        std::fs::create_dir_all(world.0.join("outside")).expect("a fixture directory");
        world.write("outside/meta", &meta);
        std::os::unix::fs::symlink(world.0.join("outside"), world.0.join("sessions/linked"))
            .expect("a fixture link");
        for (session, code, why) in [
            ("linked", 1, "no session record proves 'linked'"),
            ("absent", 1, "no session record proves 'absent'"),
            ("../outside", 2, "\"../outside\" is not a session name"),
            ("", 2, "\"\" is not a session name"),
        ] {
            let (got, out, err) = world.advise(Some(session));
            assert_eq!((got, out.as_str()), (code, ""), "{session}");
            assert_eq!(err, format!("ae profiles: {why}\n"));
        }
    }

    #[test]
    fn an_effort_an_expansion_could_replace_passes_no_limit() {
        let world = World::new(
            "[clients]\nbase = claude\n[profiles]\nx = base --effort high $MORE\n\
             y = base --effort high -- $MORE\n\
             [admission]\nx = roles=build efforts=high\ny = like=x\n",
        );
        let (code, out, _) = world.advise(None);
        assert_eq!(code, 0);
        assert!(out.contains("\ncandidate 1 y "), "{out}");
        assert!(out.contains("\nexcluded x: "), "{out}");
    }

    #[test]
    fn every_approved_pair_has_one_outcome() {
        let world = World::new(
            "[clients]\nbase = claude\nlast = claude config_home=/l\nfirst = claude config_home=/f\n\
             [profiles]\nx = base --effort high\nplain = base\n\
             [client_pairs]\ngone = last\nx = missing, first, last\nplain = last\nloose = last\n\
             [admission]\nx = roles=build\ngone = roles=build\n",
        );
        let (code, out, _) = world.advise(None);
        assert_eq!(code, 0);
        let lines: Vec<&str> = out
            .lines()
            .filter(|line| line.starts_with("candidate") || line.starts_with("excluded"))
            .map(|line| line.split(" tier=").next().unwrap_or(line))
            .map(|line| line.split(" (").next().unwrap_or(line))
            .collect();
        assert_eq!(
            lines,
            [
                "candidate 1 x",
                "candidate 2 x@last",
                "candidate 3 x@first",
                "excluded x@missing: does not resolve",
                "excluded gone@last: does not resolve",
                "excluded",
            ],
            "{out}"
        );
        assert!(
            out.contains("\nexcluded (no policy; prose governs): plain, plain@last, loose@last\n"),
            "{out}"
        );
    }

    #[test]
    fn the_notes_are_bounded_and_a_cut_is_named() {
        let stale: Vec<String> = (0..40).map(|index| format!("s{index}")).collect();
        let world = World::new(&format!("{ONE}[roles]\nbuild = {}\n", stale.join(",")));
        let (_, out, _) = world.advise(None);
        assert_eq!(
            out.lines()
                .filter(|line| line.starts_with("note: [roles]"))
                .count(),
            32
        );
        assert!(out.ends_with("\nnote: more notes are not shown\n"), "{out}");
        let world = World::new(&format!(
            "{ONE}[roles]\nbuild = {}\n",
            stale[..32].join(",")
        ));
        let (_, out, _) = world.advise(None);
        assert!(!out.contains("more notes"), "{out}");
    }

    fn parsed(words: &[&str]) -> Result<Ask, String> {
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        parse_args(&words)
    }

    #[test]
    fn the_arguments_name_a_role_a_class_and_a_session_in_any_order() {
        assert_eq!(
            parsed(&["--for", "build"]),
            Ok(Ask {
                role: "build".to_owned(),
                class: Class::Ordinary,
                session: None,
                burn: false,
                pair: None,
                strong: false,
                against: None,
            })
        );
        assert_eq!(
            parsed(&["--burn", "--for", "build"]).map(|ask| ask.burn),
            Ok(true)
        );
        for (word, class) in [
            ("bounded", Class::Bounded),
            ("ordinary", Class::Ordinary),
            ("reserved", Class::Reserved),
        ] {
            assert_eq!(
                parsed(&["--session", "aedev", "--class", word, "--for", "nav-light"]),
                Ok(Ask {
                    role: "nav-light".to_owned(),
                    class,
                    session: Some("aedev".to_owned()),
                    burn: false,
                    pair: None,
                    strong: false,
                    against: None,
                })
            );
        }
    }

    #[test]
    fn each_bad_argument_is_refused_for_its_own_reason() {
        for (words, why) in [
            (&[][..], "--for <role> is required"),
            (&["--class", "ordinary"][..], "--for <role> is required"),
            (&["--for"][..], "--for needs a value"),
            (&["--for", "a", "--class"][..], "--class needs a value"),
            (&["--for", "a", "--for", "a"][..], "--for is given twice"),
            (
                &["--burn", "--for", "a", "--burn"][..],
                "--burn is given twice",
            ),
            (&["--for", "a", "--json"][..], "unknown argument: --json"),
            (&["build"][..], "unknown argument: build"),
            (&["--for", "Build"][..], "\"Build\" is not a role word"),
            (
                &["--for", "a", "--class", "Reserved"][..],
                "\"Reserved\" is not bounded, ordinary or reserved",
            ),
            (
                &["--for", "a", "--session", "../a"][..],
                "\"../a\" is not a session name",
            ),
        ] {
            assert_eq!(parsed(words), Err(why.to_owned()), "{words:?}");
        }
    }

    #[test]
    fn the_global_file_and_a_repeat_are_no_project_layer() {
        let files = Files::layered(
            PathBuf::from("/nowhere/global"),
            ["/nowhere/a", "/nowhere/global", "/nowhere/a", "/nowhere/b"]
                .map(|path| (PathBuf::from(path), path == "/nowhere/b")),
        );
        let kept: Vec<(&Path, bool)> = files
            .projects
            .iter()
            .map(|project| (project.path.as_path(), project.optional))
            .collect();
        assert_eq!(files.global, Path::new("/nowhere/global"));
        assert_eq!(
            kept,
            [
                (Path::new("/nowhere/a"), false),
                (Path::new("/nowhere/b"), true),
            ]
        );
    }
}
