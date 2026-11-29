//! `ae profiles --for <role>`: every profile the human's policy admits for a role, and every
//! exclusion with its reasons (#257 S3a).
//!
//! Advice only. It reads the config files a spawn would read and the named session's meta,
//! judges them through [`crate::admission`], and prints. It writes nothing, asks no vendor
//! and starts no process, and nothing reads its answer back. Only the command's entry asks
//! tmux, which session a calling pane is in.
//!
//! The policy binds to what the GLOBAL config says a profile runs. A project config that makes
//! the profile resolve to another command or client withholds it. A session reads two project
//! files, because a spawn layers `<origin>/.ae/config` and a later pane start the recorded
//! overlay. A `profile@client` pair runs the global text alone, as a spawn of it does.
//!
//! Filters run before the order, and the order is the human's `[roles]` list, then the
//! `[profiles]` order.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::admission::{Class, Data, Model, NOTES_MAX, Order, Policy, Query, Subject, Verdict};
use crate::config::IdentityConfig;
use crate::profile::{Fact, Facts};
use crate::quota::Inputs;

/// The usage line of every argument refusal.
pub const USAGE: &str =
    "usage: ae profiles --for <role> [--class bounded|ordinary|reserved] [--session <name>]";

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
}

/// Read the words after `profiles`.
///
/// # Errors
///
/// The refusal to print: an unknown or repeated argument, a missing value, or a value outside
/// its grammar.
pub fn parse_args(words: &[String]) -> Result<Ask, String> {
    let (mut role, mut class, mut session) = (None, None, None);
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        let slot = match word.as_str() {
            "--for" => &mut role,
            "--class" => &mut class,
            "--session" => &mut session,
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
    let read = match Files::of(inputs, ask.session.as_deref()).and_then(|files| Read::of(&files)) {
        Ok(read) => read,
        Err(why) => {
            writeln!(err, "ae profiles: {}", cell(&why))?;
            return Ok(EXIT_FAILED);
        }
    };
    let known = read.policy.known_roles();
    if !known.contains(ask.role.as_str()) {
        let known = if known.is_empty() {
            "the config declares none".to_owned()
        } else {
            format!(
                "known roles: {}",
                known.into_iter().collect::<Vec<_>>().join(", ")
            )
        };
        writeln!(err, "ae profiles: no role '{}' ({known})", ask.role)?;
        return Ok(EXIT_USAGE);
    }
    write!(out, "{}", read.render(ask, inputs.home))?;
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
            return Ok(Self::layered(global.to_owned(), local));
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
        Ok(Self::layered(
            PathBuf::from(global),
            started.map(|path| (path, false)).into_iter().chain(spawned),
        ))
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
        }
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

/// Everything read from the files, each read once.
struct Read {
    policy: Policy,
    pairs: crate::pairs::ApprovedPairs,
    global: IdentityConfig,
    layered: Vec<IdentityConfig>,
}

impl Read {
    fn of(files: &Files) -> Result<Self, String> {
        let text = crate::config::read_selected(&files.global).map_err(|why| why.to_string())?;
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

    /// Whether some project layer makes `profile` resolve to another command or client.
    fn redefined(&self, profile: &str, home: Option<&Path>) -> bool {
        let command = |cfg: &IdentityConfig| cfg.command(profile, home).ok().flatten();
        let bound = command(&self.global);
        self.layered.iter().any(|cfg| command(cfg) != bound)
    }

    /// Judge `profile`, through `client` when it is a pair.
    fn judged(
        &self,
        profile: &str,
        client: Option<&str>,
        ask: &Ask,
        home: Option<&Path>,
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
        let subject = Subject {
            effort: facts.effort.known().map(String::as_str),
            client: facts.client.known().map(String::as_str),
            model: facts.stated_model(),
        };
        match self.policy.judge(profile, &subject, &ask.query()) {
            Verdict::NoPolicy => Judged::NoPolicy,
            Verdict::Unusable(why) => {
                Judged::Excluded(vec![format!("[admission] row unusable ({why})")])
            }
            Verdict::Withheld(reasons) => Judged::Excluded(reasons),
            Verdict::Admitted(row, reasons) => Judged::Admitted {
                described: described(row, facts),
                reasons,
            },
        }
    }

    /// The report.
    fn render(&self, ask: &Ask, home: Option<&Path>) -> String {
        let mut report = Report::default();
        let order = self.policy.order(&ask.role);
        let ranks: HashMap<&str, usize> = match order {
            Order::Listed(names) => names.iter().map(String::as_str).zip(1..).collect(),
            Order::Unusable(_) | Order::Unlisted => HashMap::new(),
        };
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
        for profile in profiles.iter().chain(stale) {
            let rank = ranks.get(profile).copied();
            if profiles.contains(profile) {
                let own = self.judged(profile, None, ask, home);
                report.take((*profile).to_owned(), rank, own);
            }
            for client in clients.get(profile).copied().unwrap_or_default() {
                let pair = self.judged(profile, Some(client), ask, home);
                report.take(format!("{profile}@{client}"), rank, pair);
            }
        }
        self.notes(ask, order, &profiles, &mut report);
        report.text(&self.header(ask, order), order, &ask.role)
    }

    fn header(&self, ask: &Ask, order: Order<'_>) -> String {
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
        format!(
            "Profile advice: role={role} class={} session={} data={}\n\
             Advice only: spawn and reseat do not read it; the written spend policy governs.\n\
             Quota not applied (ae quota shows it). A claimed or declared lab never gates rule 11.\n\
             Order: {}\n",
            ask.class.word(),
            session.unwrap_or("none"),
            data.word(),
            cell(&order),
        )
    }

    fn notes(&self, ask: &Ask, order: Order<'_>, profiles: &[&str], report: &mut Report) {
        let role = &ask.role;
        let configured: HashSet<&str> = profiles.iter().copied().collect();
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
    /// The role and session words inside their grammars, asked before any file is named.
    fn checked(&self) -> Result<(), String> {
        if !crate::admission::is_role(&self.role) {
            return Err(format!("{:?} is not a role word", self.role));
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

/// The facts half of a candidate line.
fn described(row: &crate::admission::Row, facts: Facts) -> String {
    let word = |fact: &Fact<String>| match fact {
        Fact::Known(word, _) => word.clone(),
        Fact::Unknown(_) => "unknown".to_owned(),
        Fact::Ambiguous(_) => "ambiguous".to_owned(),
    };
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
        Fact::Unknown(_) if unrouted => "none".to_owned(),
        route => word(route),
    };
    let identity = facts.identity.declaring(row.declared_lab());
    let mut labs = Vec::new();
    // The catalog claims a lab for a model word, so an unreadable one claims none.
    for (lab, source) in [
        (identity.claimed_lab.known().filter(|_| named), "claimed"),
        (identity.declared_lab.known(), "declared"),
    ] {
        if let Some(lab) = lab {
            labs.push(format!("{lab} ({source})"));
        }
    }
    let labs = if labs.is_empty() {
        "unknown".to_owned()
    } else {
        labs.join(", ")
    };
    format!(
        "tier={} client={} model={model} effort={} route={route} lab={labs}",
        row.tier().map_or("none", crate::admission::Tier::word),
        word(&facts.client),
        word(&facts.effort),
    )
}

/// One candidate's outcome.
enum Judged {
    NoPolicy,
    Excluded(Vec<String>),
    Admitted {
        described: String,
        reasons: Vec<String>,
    },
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
    rank: Option<usize>,
    described: String,
    reasons: Vec<String>,
}

impl Report {
    fn take(&mut self, name: String, rank: Option<usize>, judged: Judged) {
        match judged {
            Judged::NoPolicy => self.no_policy.push(name),
            Judged::Excluded(reasons) => {
                self.excluded
                    .push(format!("excluded {name}: {}", reasons.join("; ")));
            }
            Judged::Admitted { described, reasons } => self.candidates.push(Candidate {
                name,
                rank,
                described,
                reasons,
            }),
        }
    }

    fn note(&mut self, text: &str) {
        self.notes.push(format!("note: {text}"));
    }

    /// The whole text. The sort is stable, so equal ranks keep the `[profiles]` order and a
    /// pair follows its profile.
    fn text(mut self, header: &str, order: Order<'_>, role: &str) -> String {
        self.candidates
            .sort_by_key(|candidate| candidate.rank.unwrap_or(usize::MAX));
        let mut text = header.to_owned();
        let mut line = |words: &str| {
            let _ = writeln!(text, "{}", cell(words));
        };
        if self.candidates.is_empty() {
            line(&format!("no candidate for {role}"));
        }
        for (candidate, place) in self.candidates.into_iter().zip(1_usize..) {
            let mut reasons = candidate.reasons;
            match (order, candidate.rank) {
                (Order::Listed(_), Some(rank)) => reasons.push(format!("[roles] {role} #{rank}")),
                (Order::Listed(_), None) => reasons.push(format!("not in [roles] {role}")),
                _ => {}
            }
            line(&format!(
                "candidate {place} {} {}",
                candidate.name, candidate.described
            ));
            line(&format!("  because {}", reasons.join("; ")));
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
            let (global, sessions) = (self.0.join("config"), self.0.join("sessions"));
            let inputs = Inputs {
                home: Some(&self.0),
                global: Some(&global),
                local: None,
                sessions: Some(&sessions),
                now: 0,
            };
            let ask = Ask {
                role: "build".to_owned(),
                class: Class::Ordinary,
                session: session.map(str::to_owned),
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
            })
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
