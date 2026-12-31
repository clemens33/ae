//! Per-profile policy as data (#257 S3a): `[admission]`, `[roles]` and `[session_data]` of the
//! GLOBAL config. Both `ae profiles --for <role>` and automatic `spawn` judge these rows.
//!
//! ```text
//! [admission]
//! opus56x = tier=top roles=build,judge efforts=medium,high,xhigh
//! opus56h = like=opus56x
//! orflash = tier=chore roles=chore data=private hold="route unfunded"
//!
//! [roles]
//! build = sonnet56x, opus56x      # order only, never admission
//!
//! [session_data]
//! notes = private                 # private, mic or customer
//! ```
//!
//! Explicit `--using` keeps its own checks. The written spend policy still governs.
//! Every doubt withholds:
//!
//! - a row ae cannot read in full, or a profile keyed twice, admits nothing and says why; the
//!   other rows stay usable;
//! - an unreadable role list orders nothing, and no list admits anyone;
//! - a session class that is absent, unreadable or keyed twice is [`Data::Unknown`], which
//!   never counts as private;
//! - an effort, client or session ae does not know never passes a limit on it.
//!
//! `like=` names one row, one hop. The heir is the combination, judged as combined: its own
//! roles, efforts, sessions, clients, tier, model and declared lab replace the inherited ones,
//! `use=` takes the stricter word, `explicit_efforts=` adds, and nothing lifts an inherited
//! `data=private` or hold.
//!
//! A project `.ae/config` only narrows. Its `[admission]` row counts for `hold=` alone, on that
//! profile and every heir of it; a project row ae cannot read withholds the same profiles. Its
//! `[roles]` and `[session_data]` are ignored.
//!
//! A `#` ends a row before its tokens are read, so a `#` inside a quoted hold leaves the quote
//! open and the row admits nothing. Quotes belong to a token, never to a whole row.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::config;

const ADMISSION: &str = "admission";
const ROLES: &str = "roles";
const SESSION_DATA: &str = "session_data";

/// The longest echo of a rejected word inside a reason, in characters.
const ECHO: usize = 40;
/// The longest `[admission]` value, in bytes: an heir copies its base, so a row is bounded.
const ROW_MAX: usize = 1024;
/// How many notes a parse keeps, and a report prints.
pub(crate) const NOTES_MAX: usize = 32;

/// The tier a row declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// The strongest seats.
    Top,
    /// Seats that build.
    Build,
    /// Seats for mechanical work.
    Chore,
}

impl Tier {
    const ALL: [Self; 3] = [Self::Top, Self::Build, Self::Chore];

    pub(crate) fn requested(
        file: &Path,
        text: &str,
        role: &str,
        size: &str,
    ) -> Result<Self, String> {
        use Tier::{Build, Chore, Top};
        let mut table = [
            ("build", [Build, Build, Top]),
            ("review", [Build, Build, Top]),
            ("navigate", [Chore, Build, Build]),
            ("chore", [Chore, Chore, Build]),
            ("research", [Build, Build, Top]),
            ("judge", [Top; 3]),
        ];
        let mut seen = BTreeSet::new();
        for entry in config::section_entries(file, text, "spawn_tiers")? {
            let key = entry.key;
            let bad = || format!("invalid or repeated [spawn_tiers] key {}", echo(&key));
            let (_, row) = table
                .iter_mut()
                .find(|(name, _)| *name == key)
                .ok_or_else(bad)?;
            let mut words = entry.value.as_deref().unwrap_or_default().split('/');
            for tier in row {
                let word = words.next().ok_or_else(bad)?;
                *tier = Self::ALL
                    .into_iter()
                    .find(|t| t.word() == word)
                    .ok_or_else(bad)?;
            }
            if words.next().is_some() || !seen.insert(key.clone()) {
                return Err(bad());
            }
        }
        let index = ["S", "M", "L"].iter().position(|&s| s == size);
        table
            .into_iter()
            .find(|(name, _)| *name == role)
            .and_then(|(_, row)| row.get(index?).copied())
            .ok_or_else(|| "automatic spawn needs --role and --size".to_owned())
    }

    /// The config word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Build => "build",
            Self::Chore => "chore",
        }
    }
}

/// The kind of work advice is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Class {
    /// Small, closed work.
    Bounded,
    /// Everything else.
    #[default]
    Ordinary,
    /// Work the human reserved the scarce profiles for.
    Reserved,
}

impl Class {
    const ALL: [Self; 3] = [Self::Bounded, Self::Ordinary, Self::Reserved];

    /// The command-line word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Bounded => "bounded",
            Self::Ordinary => "ordinary",
            Self::Reserved => "reserved",
        }
    }

    /// The class a command-line word names.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| class.word() == word)
    }
}

/// Whose data a session handles, as the human declared it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Data {
    /// The human's own.
    Private,
    /// The employer's.
    Mic,
    /// A customer's.
    Customer,
    /// Nothing usable declares it.
    Unknown,
}

impl Data {
    const DECLARED: [Self; 3] = [Self::Private, Self::Mic, Self::Customer];

    /// The config word; no config spells `unknown`.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Mic => "mic",
            Self::Customer => "customer",
            Self::Unknown => "unknown",
        }
    }
}

/// When a row may be offered at all; the later variant is the stricter one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    Sparing,
    Explicit,
}

/// How a project config withholds a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Narrowing {
    Hold(String),
    Unusable(String),
}

type Words = BTreeSet<String>;

/// One usable row, combined with the row its `like=` names.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    tier: Option<Tier>,
    roles: Option<Words>,
    efforts: Option<Words>,
    explicit_efforts: Words,
    usage: Option<Use>,
    private: bool,
    sessions: Option<Words>,
    clients: Option<Words>,
    hold: Option<String>,
    model: Option<String>,
    declared_lab: Option<String>,
    like: Option<String>,
    narrowing: Vec<Narrowing>,
}

impl Row {
    /// The declared tier.
    #[must_use]
    pub const fn tier(&self) -> Option<Tier> {
        self.tier
    }

    /// The model declared for a command that names none.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// The lab the human declares. It never satisfies a cross-provider review.
    #[must_use]
    pub fn declared_lab(&self) -> Option<&str> {
        self.declared_lab.as_deref()
    }

    /// This row as the heir of `base`.
    fn over(mut self, base: &Self) -> Self {
        self.tier = self.tier.or(base.tier);
        self.roles = self.roles.or_else(|| base.roles.clone());
        self.efforts = self.efforts.or_else(|| base.efforts.clone());
        self.explicit_efforts
            .extend(base.explicit_efforts.iter().cloned());
        self.usage = self.usage.max(base.usage);
        self.private |= base.private;
        self.sessions = self.sessions.or_else(|| base.sessions.clone());
        self.clients = self.clients.or_else(|| base.clients.clone());
        self.hold = self.hold.or_else(|| base.hold.clone());
        self.model = self.model.or_else(|| base.model.clone());
        self.declared_lab = self.declared_lab.or_else(|| base.declared_lab.clone());
        let own = std::mem::replace(&mut self.narrowing, base.narrowing.clone());
        for narrowing in own {
            self.narrow(narrowing);
        }
        self
    }

    fn narrow(&mut self, narrowing: Narrowing) {
        if !self.narrowing.contains(&narrowing) {
            self.narrowing.push(narrowing);
        }
    }

    /// The row, unless an effort word is both admitted and explicit-only.
    fn consistent(self) -> Result<Self, String> {
        let both = self
            .efforts
            .iter()
            .flatten()
            .find(|word| self.explicit_efforts.contains(*word));
        match both {
            Some(word) => Err(format!(
                "effort {word} is in efforts= and explicit_efforts="
            )),
            None => Ok(self),
        }
    }
}

/// The model word of a candidate's command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model<'a> {
    /// The one model word.
    Named(&'a str),
    /// The command names no model at all.
    Flagless,
    /// Several model words, or one ae cannot read.
    Unreadable,
}

/// What a candidate's command states; `None` is unknown or ambiguous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subject<'a> {
    /// The effort word.
    pub effort: Option<&'a str>,
    /// The `[clients]` label.
    pub client: Option<&'a str>,
    /// The model word.
    pub model: Model<'a>,
    /// Why its own quota scope has spare capacity to use up: what lifts `use=sparing`, and
    /// nothing else.
    pub use_it: Option<&'a str>,
}

/// What advice is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query<'a> {
    /// The role word.
    pub role: &'a str,
    /// The work class.
    pub class: Class,
    /// The session the seat would join, when one is known.
    pub session: Option<&'a str>,
}

/// What the policy says about one candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict<'a> {
    /// No row: the written policy alone governs.
    NoPolicy,
    /// A row ae cannot read in full, and why.
    Unusable(&'a str),
    /// Every rule that withholds it, in rule order.
    Withheld(Vec<String>),
    /// The row and the rules it passed on a stated word, in rule order.
    Admitted(&'a Row, Vec<String>),
}

/// The order `[roles]` gives one role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order<'a> {
    /// The human's list.
    Listed(&'a [String]),
    /// A list ae cannot read in full, and why.
    Unusable(&'a str),
    /// No list for the role.
    Unlisted,
}

/// A section's rows in file order, one per key; a key written twice is unusable.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Keyed<T> {
    rows: Vec<(String, Result<T, String>)>,
    at: HashMap<String, usize>,
}

impl<T> Default for Keyed<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            at: HashMap::new(),
        }
    }
}

impl<T> Keyed<T> {
    fn claim(&mut self, key: String, row: Result<T, String>) {
        if let Some(held) = self.get_mut(&key) {
            *held = Err("keyed more than once".to_owned());
        } else {
            self.at.insert(key.clone(), self.rows.len());
            self.rows.push((key, row));
        }
    }

    fn get(&self, key: &str) -> Option<&Result<T, String>> {
        let at = *self.at.get(key)?;
        self.rows.get(at).map(|(_, row)| row)
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Result<T, String>> {
        let at = *self.at.get(key)?;
        self.rows.get_mut(at).map(|(_, row)| row)
    }
}

/// The parsed policy of one global config, narrowed by project configs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Policy {
    rows: Keyed<Row>,
    roles: Keyed<Vec<String>>,
    data: Keyed<Data>,
    notes: Vec<String>,
}

impl Policy {
    /// Judge one candidate of `profile`: every rule against it, in rule order.
    #[must_use]
    pub fn judge(&self, profile: &str, subject: &Subject<'_>, query: &Query<'_>) -> Verdict<'_> {
        self.judge_seat(profile, subject, query, false)
    }

    /// An exact setup seat waives only the role requirement.
    pub(crate) fn judge_seat(
        &self,
        profile: &str,
        subject: &Subject<'_>,
        query: &Query<'_>,
        exact: bool,
    ) -> Verdict<'_> {
        let row = match self.rows.get(profile) {
            None => return Verdict::NoPolicy,
            Some(Err(why)) => return Verdict::Unusable(why),
            Some(Ok(row)) => row,
        };
        let mut rules = Rules::default();
        if !exact {
            rules.role(row, query.role);
        }
        rules.explicit(row);
        rules.effort(row, subject.effort);
        rules.sparing(row, query.class, subject.use_it);
        rules.data(row, query.session, self);
        rules.session(row, query.session);
        rules.client(row, subject.client);
        rules.holds(row);
        rules.model(row, subject.model);
        if rules.against.is_empty() {
            Verdict::Admitted(row, rules.passed)
        } else {
            Verdict::Withheld(rules.against)
        }
    }

    /// The usable row of `profile`.
    #[must_use]
    pub fn row(&self, profile: &str) -> Option<&Row> {
        self.rows.get(profile)?.as_ref().ok()
    }

    /// The declared class of `session`.
    #[must_use]
    pub fn data_of(&self, session: &str) -> Data {
        match self.data.get(session) {
            Some(Ok(data)) => *data,
            Some(Err(_)) | None => Data::Unknown,
        }
    }

    /// Why the class row of `session` is unusable, when it is.
    #[must_use]
    pub fn data_refusal(&self, session: &str) -> Option<&str> {
        self.data.get(session)?.as_ref().err().map(String::as_str)
    }

    /// The order of `role`.
    #[must_use]
    pub fn order(&self, role: &str) -> Order<'_> {
        match self.roles.get(role) {
            None => Order::Unlisted,
            Some(Err(why)) => Order::Unusable(why),
            Some(Ok(names)) => Order::Listed(names),
        }
    }

    /// Every role a usable row admits or a `[roles]` key names.
    #[must_use]
    pub fn known_roles(&self) -> BTreeSet<&str> {
        let admitted = self
            .rows
            .rows
            .iter()
            .filter_map(|(_, row)| row.as_ref().ok());
        admitted
            .filter_map(|row| row.roles.as_ref())
            .flatten()
            .chain(self.roles.rows.iter().map(|(role, _)| role))
            .map(String::as_str)
            .collect()
    }

    /// Whether `[admission]` keys `profile`, readably or not.
    #[must_use]
    pub fn names(&self, profile: &str) -> bool {
        self.rows.at.contains_key(profile)
    }

    /// The profiles `[admission]` keys, in file order.
    pub fn profiles(&self) -> impl Iterator<Item = &str> {
        self.rows.rows.iter().map(|(profile, _)| profile.as_str())
    }

    /// What the parse ignored.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    fn note(&mut self, text: String) {
        if self.notes.contains(&text) {
            return;
        }
        match self.notes.len() {
            len if len < NOTES_MAX => self.notes.push(text),
            NOTES_MAX => self
                .notes
                .push("more was ignored and is not listed".to_owned()),
            _ => {}
        }
    }

    /// Apply one project config to the written global rows, before any heir combines.
    fn narrow(&mut self, file: &Path, text: &str) -> Result<(), String> {
        let (narrowing, strays) = admission_in(file, text)?;
        for stray in strays {
            self.note(format!("project {stray}"));
        }
        for (profile, row) in narrowing.rows {
            let narrowing = match row {
                Err(why) => Narrowing::Unusable(why),
                Ok(row) => {
                    let hold_alone = Row {
                        hold: row.hold.clone(),
                        ..Row::default()
                    };
                    if row != hold_alone {
                        self.note(format!(
                            "project [admission] '{profile}': only hold= counts, a project admits nothing"
                        ));
                    }
                    let Some(hold) = row.hold else { continue };
                    Narrowing::Hold(hold)
                }
            };
            if let Some(Ok(row)) = self.rows.get_mut(&profile) {
                row.narrow(narrowing);
            }
        }
        for section in [ROLES, SESSION_DATA] {
            if !config::section_entries(file, text, section)?.is_empty() {
                self.note(format!(
                    "project [{section}] is ignored: the global config alone declares it"
                ));
            }
        }
        Ok(())
    }

    /// Combine every heir with the one row it names.
    fn combine(&mut self) {
        let written = self.rows.clone();
        for (profile, row) in &mut self.rows.rows {
            let Ok(own) = row else { continue };
            let own = std::mem::take(own);
            *row = match own.like.clone() {
                None => own.consistent(),
                Some(base) => {
                    base_of(&written, profile, &base).and_then(|base| own.over(&base).consistent())
                }
            };
        }
    }
}

/// The row `profile`'s `like=` names: another row, usable, and no heir itself.
fn base_of(written: &Keyed<Row>, profile: &str, base: &str) -> Result<Row, String> {
    if base == profile {
        return Err("like= names its own row".to_owned());
    }
    match written.get(base) {
        None => Err(format!("like={base} names no row")),
        Some(Ok(row)) if row.like.is_some() => Err(format!("like={base} is itself an heir")),
        Some(row) => row
            .clone()
            .and_then(Row::consistent)
            .map_err(|_| format!("like={base} names an unusable row")),
    }
}

/// The rules one candidate met, split by outcome.
#[derive(Default)]
struct Rules {
    against: Vec<String>,
    passed: Vec<String>,
}

impl Rules {
    fn against(&mut self, reason: impl Into<String>) {
        self.against.push(reason.into());
    }

    fn passed(&mut self, reason: String) {
        self.passed.push(reason);
    }

    fn role(&mut self, row: &Row, role: &str) {
        match &row.roles {
            None => self.against("no roles="),
            Some(roles) if roles.contains(role) => self.passed(format!("roles={role}")),
            Some(_) => self.against(format!("roles= omits {role}")),
        }
    }

    fn explicit(&mut self, row: &Row) {
        if row.usage == Some(Use::Explicit) {
            self.against("use=explicit: only a human names it");
        }
    }

    fn effort(&mut self, row: &Row, effort: Option<&str>) {
        match (effort, &row.efforts) {
            (None, Some(_)) => self.against("effort unknown while efforts= limits it"),
            (None, None) if !row.explicit_efforts.is_empty() => {
                self.against("effort unknown while explicit_efforts= limits it");
            }
            (Some(word), _) if row.explicit_efforts.contains(word) => {
                self.against(format!("effort {word} is explicit-only"));
            }
            (Some(word), Some(efforts)) if efforts.contains(word) => {
                self.passed(format!("effort {word} in efforts="));
            }
            (Some(word), Some(_)) => self.against(format!("effort {word} is not in efforts=")),
            (_, None) => {}
        }
    }

    fn sparing(&mut self, row: &Row, class: Class, use_it: Option<&str>) {
        if row.usage != Some(Use::Sparing) {
            return;
        }
        if class == Class::Reserved {
            self.passed("use=sparing with class reserved".to_owned());
        } else if let Some(why) = use_it {
            self.passed(format!("use=sparing lifted by USE IT ({why})"));
        } else {
            self.against(format!(
                "use=sparing: class {} is not reserved",
                class.word()
            ));
        }
    }

    fn data(&mut self, row: &Row, session: Option<&str>, policy: &Policy) {
        if !row.private {
            return;
        }
        match session.map(|name| (name, policy.data_of(name))) {
            Some((name, Data::Private)) => {
                self.passed(format!("data=private matches session {name}"));
            }
            Some((name, data @ (Data::Mic | Data::Customer))) => {
                self.against(format!("data=private: session {name} is {}", data.word()));
            }
            Some((_, Data::Unknown)) | None => {
                self.against("data=private: session data class unknown");
            }
        }
    }

    fn session(&mut self, row: &Row, session: Option<&str>) {
        let Some(sessions) = &row.sessions else {
            return;
        };
        match session {
            None => self.against("sessions= limits it and no session is known"),
            Some(name) if sessions.contains(name) => self.passed(format!("sessions= names {name}")),
            Some(name) => self.against(format!("sessions= omits {name}")),
        }
    }

    fn client(&mut self, row: &Row, client: Option<&str>) {
        let Some(clients) = &row.clients else {
            return;
        };
        match client {
            None => self.against("clients= limits it and the client is unknown"),
            Some(label) if clients.contains(label) => {
                self.passed(format!("clients= names {label}"));
            }
            Some(label) => self.against(format!("clients= omits {label}")),
        }
    }

    fn holds(&mut self, row: &Row) {
        if let Some(text) = &row.hold {
            self.against(format!("hold: {text}"));
        }
        for narrowing in &row.narrowing {
            self.against(match narrowing {
                Narrowing::Hold(text) => format!("project hold: {text}"),
                Narrowing::Unusable(why) => format!("project [admission] row unusable ({why})"),
            });
        }
    }

    fn model(&mut self, row: &Row, model: Model<'_>) {
        let Some(declared) = row.model() else {
            return;
        };
        match model {
            Model::Flagless => {}
            Model::Named(word) if word == declared => {}
            Model::Named(word) => {
                self.against(format!("model= says {declared}, the command says {word}"));
            }
            Model::Unreadable => self.against(format!(
                "model= says {declared}, the command's model is unreadable"
            )),
        }
    }
}

/// A rejected word inside a reason: escaped and clipped, because a human typed it.
pub(crate) fn echo(word: &str) -> String {
    let clipped: String = word.chars().take(ECHO).collect();
    format!("{clipped:?}")
}

fn refused(key: &str, word: &str) -> String {
    format!("{key}= does not take {}", echo(word))
}

/// Whether `word` is a role word.
#[must_use]
pub fn is_role(word: &str) -> bool {
    word.len() <= 32
        && word.starts_with(|ch: char| ch.is_ascii_lowercase())
        && word
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn is_effort(word: &str) -> bool {
    word.len() <= 16
        && word.starts_with(|ch: char| ch.is_ascii_lowercase())
        && word
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Split a row into its `key=value` tokens: whitespace apart, a value bare or in one `"…"`.
pub(crate) fn tokens(value: &str) -> Result<Vec<(&str, &str)>, String> {
    let mut found = Vec::new();
    let mut rest = value.trim();
    while !rest.is_empty() {
        let word = rest.split_whitespace().next().unwrap_or(rest);
        let key = match word.split_once('=') {
            Some((key, _)) if !key.is_empty() && !key.contains('"') => key,
            _ => return Err(format!("{} is not key=value", echo(word))),
        };
        let after = &rest[key.len() + 1..];
        let (value, tail) = if let Some(quoted) = after.strip_prefix('"') {
            let Some((value, tail)) = quoted.split_once('"') else {
                return Err(format!("the quote of {} is not closed", echo(key)));
            };
            if tail.starts_with(|ch: char| !ch.is_whitespace()) {
                return Err(format!("text follows the quote of {}", echo(key)));
            }
            (value, tail)
        } else {
            let (value, tail) = after
                .find(char::is_whitespace)
                .map_or((after, ""), |end| after.split_at(end));
            if value.contains('"') {
                return Err(format!("{} has a stray quote", echo(key)));
            }
            (value, tail)
        };
        found.push((key, value));
        rest = tail.trim_start();
    }
    Ok(found)
}

/// A comma list: every entry legal, repeats collapsed.
pub(crate) fn words(key: &str, value: &str, legal: fn(&str) -> bool) -> Result<Words, String> {
    value
        .split(',')
        .map(|word| match word.trim_matches(' ') {
            "" => Err(format!("{key}= has an empty entry")),
            word if legal(word) => Ok(word.to_owned()),
            word => Err(refused(key, word)),
        })
        .collect()
}

/// Printable, non-blank text.
pub(crate) fn text_of(key: &str, value: &str) -> Result<String, String> {
    if value.trim().is_empty() || value.contains(char::is_control) {
        Err(refused(key, value))
    } else {
        Ok(value.to_owned())
    }
}

/// One `[admission]` value as written, before its `like=` combines.
fn row_of(value: &str) -> Result<Row, String> {
    if value.len() > ROW_MAX {
        return Err(format!("the row is longer than {ROW_MAX} bytes"));
    }
    if value.contains(|ch: char| ch.is_control() && ch != '\t') {
        return Err("the row carries a control character".to_owned());
    }
    let tokens = tokens(value)?;
    if tokens.is_empty() {
        return Err("the row is empty".to_owned());
    }
    let mut row = Row::default();
    let mut seen = HashSet::new();
    for (key, word) in tokens {
        if !seen.insert(key) {
            return Err(format!("{} is given twice", echo(key)));
        }
        match key {
            "tier" => {
                let tier = Tier::ALL.into_iter().find(|tier| tier.word() == word);
                row.tier = Some(tier.ok_or_else(|| refused(key, word))?);
            }
            "roles" => row.roles = Some(words(key, word, is_role)?),
            "efforts" => row.efforts = Some(words(key, word, is_effort)?),
            "explicit_efforts" => row.explicit_efforts = words(key, word, is_effort)?,
            "sessions" => row.sessions = Some(words(key, word, config::is_session_name)?),
            "clients" => row.clients = Some(words(key, word, config::is_agent_name)?),
            "use" if word == "sparing" => row.usage = Some(Use::Sparing),
            "use" if word == "explicit" => row.usage = Some(Use::Explicit),
            "data" if word == Data::Private.word() => row.private = true,
            "hold" => row.hold = Some(text_of(key, word)?),
            "model" => row.model = Some(text_of(key, word)?),
            "declared_lab" => row.declared_lab = Some(text_of(key, word)?),
            "like" if config::is_config_key(word) => row.like = Some(word.to_owned()),
            "use" | "data" | "like" => return Err(refused(key, word)),
            _ => return Err(format!("{} is not a token", echo(key))),
        }
    }
    Ok(row)
}

/// The `[admission]` rows as written, and a note for each key no profile can carry.
fn admission_in(file: &Path, text: &str) -> Result<(Keyed<Row>, Vec<String>), String> {
    let mut rows = Keyed::default();
    let mut strays = Vec::new();
    for (key, value) in config::section_rows(file, text, ADMISSION)? {
        if config::is_config_key(key) {
            rows.claim(key.to_owned(), row_of(value));
        } else {
            strays.push(format!(
                "[admission] key {} is not a profile name",
                echo(key)
            ));
        }
    }
    Ok((rows, strays))
}

/// One `[roles]` value: profile names in order, repeats collapsed.
fn order_of(value: &str) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for name in value.split(',').map(|name| name.trim_matches([' ', '\t'])) {
        if name.is_empty() {
            return Err("the list has an empty entry".to_owned());
        }
        if !config::is_config_key(name) {
            return Err(format!("{} is not a profile name", echo(name)));
        }
        if seen.insert(name) {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

/// Parse the policy out of config texts already read: the global file, narrowed by each
/// project file. The paths name the texts in a refusal.
///
/// # Errors
///
/// A text that is not config text.
pub fn parse_in(global: &Path, text: &str, projects: &[(&Path, &str)]) -> Result<Policy, String> {
    let (rows, strays) = admission_in(global, text)?;
    let mut policy = Policy {
        rows,
        ..Policy::default()
    };
    for stray in strays {
        policy.note(stray);
    }
    for entry in config::section_entries(global, text, ROLES)? {
        if is_role(&entry.key) {
            let order = order_of(entry.value.as_deref().unwrap_or_default());
            policy.roles.claim(entry.key, order);
        } else {
            policy.note(format!(
                "[roles] key {} is not a role word",
                echo(&entry.key)
            ));
        }
    }
    for entry in config::section_entries(global, text, SESSION_DATA)? {
        if config::is_session_name(&entry.key) {
            let word = entry.value.as_deref().unwrap_or_default();
            let class = Data::DECLARED.into_iter().find(|data| data.word() == word);
            policy.data.claim(
                entry.key,
                class.ok_or_else(|| format!("{} is not private, mic or customer", echo(word))),
            );
        } else {
            policy.note(format!(
                "[session_data] key {} is not a session name",
                echo(&entry.key)
            ));
        }
    }
    for (file, text) in projects {
        policy.narrow(file, text)?;
    }
    policy.combine();
    Ok(policy)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        Class, Data, Model, NOTES_MAX, Order, Policy, Query, ROW_MAX, Subject, Verdict, parse_in,
    };

    const SUBJECT: Subject<'static> = Subject {
        effort: Some("high"),
        client: Some("claude"),
        model: Model::Named("claude-opus-5-5"),
        use_it: None,
    };

    fn parsed(global: &str, projects: &[&str]) -> Policy {
        let projects: Vec<_> = projects
            .iter()
            .map(|text| (Path::new("project"), *text))
            .collect();
        parse_in(Path::new("global"), global, &projects).expect("config text")
    }

    fn rows(rows: &str) -> Policy {
        parsed(&format!("[admission]\n{rows}\n"), &[])
    }

    fn query(session: Option<&'static str>) -> Query<'static> {
        Query {
            role: "build",
            class: Class::Ordinary,
            session,
        }
    }

    fn verdict<'a>(policy: &'a Policy, profile: &str) -> Verdict<'a> {
        policy.judge(profile, &SUBJECT, &query(Some("home")))
    }

    #[track_caller]
    fn against(policy: &Policy, profile: &str) -> Vec<String> {
        match verdict(policy, profile) {
            Verdict::Withheld(reasons) => reasons,
            other => panic!("{profile} must be withheld: {other:?}"),
        }
    }

    #[track_caller]
    fn passed(policy: &Policy, profile: &str) -> Vec<String> {
        match verdict(policy, profile) {
            Verdict::Admitted(_, reasons) => reasons,
            other => panic!("{profile} must be admitted: {other:?}"),
        }
    }

    #[test]
    fn each_row_ae_cannot_read_in_full_is_unusable_for_its_own_reason() {
        for (row, why) in [
            ("", "the row is empty"),
            ("build", "\"build\" is not key=value"),
            ("=build", "\"=build\" is not key=value"),
            ("roles = build", "\"roles\" is not key=value"),
            ("\"a\"=b c", "\"\\\"a\\\"=b\" is not key=value"),
            ("roles=", "roles= has an empty entry"),
            ("roles=build,,chore", "roles= has an empty entry"),
            ("roles=build,", "roles= has an empty entry"),
            ("roles=Build", "roles= does not take \"Build\""),
            ("roles=1build", "roles= does not take \"1build\""),
            (
                "roles=build efforts=x-high",
                "efforts= does not take \"x-high\"",
            ),
            (
                "roles=build sessions=a/b",
                "sessions= does not take \"a/b\"",
            ),
            ("roles=build clients=-a", "clients= does not take \"-a\""),
            ("tier=best", "tier= does not take \"best\""),
            ("use=never", "use= does not take \"never\""),
            ("data=mic", "data= does not take \"mic\""),
            ("like=x@y", "like= does not take \"x@y\""),
            ("hold=\"\" roles=build", "hold= does not take \"\""),
            ("hold=\" \" roles=build", "hold= does not take \" \""),
            ("model=", "model= does not take \"\""),
            (
                "roles=build hold=\"open",
                "the quote of \"hold\" is not closed",
            ),
            (
                "roles=build hold=\"a # b\"",
                "the quote of \"hold\" is not closed",
            ),
            (
                "roles=build hold=\"a\"b c",
                "text follows the quote of \"hold\"",
            ),
            ("roles=bu\"ild", "\"roles\" has a stray quote"),
            (
                "roles=\"build,\tchore\"",
                "roles= does not take \"\\tchore\"",
            ),
            ("hold=\"a\tb\"", "hold= does not take \"a\\tb\""),
            (
                "\"roles=build\"",
                "\"\\\"roles=build\\\"\" is not key=value",
            ),
            (
                "\"roles=build hold=\"a # b\"\"",
                "\"\\\"roles=build\" is not key=value",
            ),
            ("roles=build roles=chore", "\"roles\" is given twice"),
            ("roles=build color=red", "\"color\" is not a token"),
            (
                "roles=build efforts=high explicit_efforts=high",
                "effort high is in efforts= and explicit_efforts=",
            ),
            ("like=x", "like= names its own row"),
            ("like=gone", "like=gone names no row"),
        ] {
            let policy = rows(&format!("x = {row}\nok = roles=build"));
            assert_eq!(verdict(&policy, "x"), Verdict::Unusable(why), "{row:?}");
            assert_eq!(passed(&policy, "ok"), ["roles=build"], "{row:?}");
        }
        for row in [
            "hold=\"a\u{7}b\"",
            "roles=\"build,\u{b}chore\"",
            "tier=top\u{c}roles=build",
        ] {
            let policy = rows(&format!("x = roles=build {row}"));
            assert_eq!(
                verdict(&policy, "x"),
                Verdict::Unusable("the row carries a control character"),
                "{row:?}"
            );
        }
    }

    #[test]
    fn a_row_longer_than_the_bound_is_unusable_and_one_at_the_bound_is_not() {
        let fill = ROW_MAX - "roles=build model=".len();
        for (extra, unusable) in [(0, false), (1, true)] {
            let policy = rows(&format!(
                "x = roles=build model={}",
                "m".repeat(fill + extra)
            ));
            assert_eq!(
                matches!(verdict(&policy, "x"), Verdict::Unusable(_)),
                unusable
            );
        }
    }

    #[test]
    fn the_role_and_effort_grammars_bound_their_words() {
        for (role, legal) in [
            ("a".repeat(32), true),
            ("a".repeat(33), false),
            ("a_b-9".to_owned(), true),
            ("_a".to_owned(), false),
            (String::new(), false),
        ] {
            assert_eq!(super::is_role(&role), legal, "{role}");
        }
        for (effort, legal) in [
            ("a".repeat(16), true),
            ("a".repeat(17), false),
            ("x9".to_owned(), true),
            ("9x".to_owned(), false),
            ("a_b".to_owned(), false),
        ] {
            assert_eq!(super::is_effort(&effort), legal, "{effort}");
        }
    }

    #[test]
    fn a_profile_keyed_twice_is_unusable_and_an_unlisted_one_has_no_policy() {
        let policy = rows("x = roles=build\nx = roles=build\ny = roles=build # note");
        assert_eq!(
            verdict(&policy, "x"),
            Verdict::Unusable("keyed more than once")
        );
        assert_eq!(passed(&policy, "y"), ["roles=build"]);
        assert_eq!(verdict(&policy, "z"), Verdict::NoPolicy);
        assert!(policy.names("x") && policy.names("y") && !policy.names("z"));
        assert_eq!(policy.profiles().collect::<Vec<_>>(), ["x", "y"]);
    }

    #[test]
    fn an_heir_replaces_lists_and_texts_and_keeps_every_restriction() {
        let policy = rows(
            "base = tier=top roles=judge efforts=max explicit_efforts=low use=explicit \
             data=private sessions=s clients=c hold=\"old\" model=m declared_lab=L\n\
             heir = like=base roles=build use=sparing explicit_efforts=medium hold=\"new\"\n\
             own = like=base tier=chore roles=build efforts=high sessions=home clients=claude \
             model=claude-opus-5-5 declared_lab=K\n\
             sparing = use=sparing roles=build\nstricter = like=sparing use=explicit",
        );
        assert_eq!(
            against(&policy, "heir"),
            [
                "use=explicit: only a human names it",
                "effort high is not in efforts=",
                "data=private: session data class unknown",
                "sessions= omits home",
                "clients= omits claude",
                "hold: new",
                "model= says m, the command says claude-opus-5-5",
            ]
        );
        for effort in ["low", "medium"] {
            let subject = Subject {
                effort: Some(effort),
                ..SUBJECT
            };
            let Verdict::Withheld(reasons) = policy.judge("heir", &subject, &query(None)) else {
                panic!("{effort} is explicit-only");
            };
            assert!(
                reasons.contains(&format!("effort {effort} is explicit-only")),
                "{reasons:?}"
            );
        }
        assert_eq!(
            against(&policy, "own"),
            [
                "use=explicit: only a human names it",
                "data=private: session data class unknown",
                "hold: old",
            ]
        );
        assert_eq!(
            against(&policy, "stricter"),
            ["use=explicit: only a human names it"]
        );
        let plain = rows("base = tier=top roles=build declared_lab=L\nheir = like=base model=m");
        for (profile, model) in [("base", None), ("heir", Some("m"))] {
            let subject = Subject {
                model: Model::Flagless,
                ..SUBJECT
            };
            let Verdict::Admitted(row, _) = plain.judge(profile, &subject, &query(None)) else {
                panic!("{profile} must be admitted");
            };
            assert_eq!(row.tier().map(super::Tier::word), Some("top"));
            assert_eq!(row.declared_lab(), Some("L"));
            assert_eq!(row.model(), model);
        }
    }

    #[test]
    fn a_profile_shows_its_own_usable_row_or_none() {
        let policy = rows(
            "x = roles=build\nx = roles=build\n\
             base = roles=build declared_lab=L\nheir = like=base declared_lab=K",
        );
        let lab = |profile| policy.row(profile).map(super::Row::declared_lab);
        assert_eq!(lab("base"), Some(Some("L")));
        assert_eq!(lab("heir"), Some(Some("K")));
        assert_eq!(lab("x"), None);
        assert_eq!(lab("unlisted"), None);
    }

    #[test]
    fn an_heir_of_an_heir_or_of_an_unusable_row_is_unusable() {
        let policy = rows(
            "base = roles=build efforts=high\nheir = like=base\nchain = like=heir\n\
             wide = like=base explicit_efforts=high\nbad = roles=\nunder = like=bad\n\
             both = roles=build efforts=max explicit_efforts=max\nover = like=both efforts=high",
        );
        assert_eq!(passed(&policy, "heir")[0], "roles=build");
        for (profile, why) in [
            ("chain", "like=heir is itself an heir"),
            ("wide", "effort high is in efforts= and explicit_efforts="),
            ("under", "like=bad names an unusable row"),
            ("over", "like=both names an unusable row"),
        ] {
            assert_eq!(verdict(&policy, profile), Verdict::Unusable(why));
        }
    }

    #[test]
    fn every_failing_rule_is_listed_in_rule_order() {
        let policy = parsed(
            "[admission]\nx = roles=chore use=sparing explicit_efforts=high data=private \
             sessions=s clients=c hold=\"h\" model=m\n[session_data]\nhome = customer\n",
            &["[admission]\nx = hold=\"p\"\n"],
        );
        assert_eq!(
            against(&policy, "x"),
            [
                "roles= omits build",
                "effort high is explicit-only",
                "use=sparing: class ordinary is not reserved",
                "data=private: session home is customer",
                "sessions= omits home",
                "clients= omits claude",
                "hold: h",
                "project hold: p",
                "model= says m, the command says claude-opus-5-5",
            ]
        );
        assert_eq!(against(&rows("x = tier=top"), "x"), ["no roles="]);
    }

    #[test]
    fn every_passed_rule_is_listed_in_rule_order() {
        let policy = parsed(
            "[admission]\nx = roles=build use=sparing efforts=high data=private sessions=home \
             clients=claude model=claude-opus-5-5\n[session_data]\nhome = private\n",
            &[],
        );
        let reserved = Query {
            class: Class::Reserved,
            ..query(Some("home"))
        };
        let Verdict::Admitted(_, reasons) = policy.judge("x", &SUBJECT, &reserved) else {
            panic!("every rule passes");
        };
        assert_eq!(
            reasons,
            [
                "roles=build",
                "effort high in efforts=",
                "use=sparing with class reserved",
                "data=private matches session home",
                "sessions= names home",
                "clients= names claude",
            ]
        );
    }

    #[test]
    fn a_fact_ae_does_not_know_never_passes_a_limit_on_it() {
        let policy = rows(
            "efforts = roles=build efforts=high\nexplicit = roles=build explicit_efforts=max\n\
             sessions = roles=build sessions=home\nclients = roles=build clients=claude\n\
             model = roles=build model=m\ndata = roles=build data=private\nfree = roles=build",
        );
        let blind = Subject {
            effort: None,
            client: None,
            model: Model::Unreadable,
            use_it: None,
        };
        for (profile, why) in [
            ("efforts", "effort unknown while efforts= limits it"),
            (
                "explicit",
                "effort unknown while explicit_efforts= limits it",
            ),
            ("sessions", "sessions= limits it and no session is known"),
            ("clients", "clients= limits it and the client is unknown"),
            ("model", "model= says m, the command's model is unreadable"),
            ("data", "data=private: session data class unknown"),
        ] {
            assert_eq!(
                policy.judge(profile, &blind, &query(None)),
                Verdict::Withheld(vec![why.to_owned()])
            );
        }
        assert!(matches!(
            policy.judge("free", &blind, &query(None)),
            Verdict::Admitted(..)
        ));
    }

    #[test]
    fn a_session_class_is_unknown_unless_one_row_declares_it() {
        let policy = parsed(
            "[session_data]\na = private\nb = mic\nc = customer\nd = Private\ne = private\n\
             e = private\nf = unknown\ng =\ni = \" private\"\nbad/name = private\n",
            &["[session_data]\nh = private\n"],
        );
        for (session, data) in [
            ("a", Data::Private),
            ("b", Data::Mic),
            ("c", Data::Customer),
            ("d", Data::Unknown),
            ("e", Data::Unknown),
            ("f", Data::Unknown),
            ("g", Data::Unknown),
            ("h", Data::Unknown),
            ("i", Data::Unknown),
        ] {
            assert_eq!(policy.data_of(session), data, "{session}");
        }
        assert_eq!(policy.data_refusal("a"), None);
        assert_eq!(policy.data_refusal("h"), None);
        assert_eq!(policy.data_refusal("e"), Some("keyed more than once"));
        assert_eq!(
            policy.data_refusal("d"),
            Some("\"Private\" is not private, mic or customer")
        );
        assert_eq!(
            policy.notes(),
            [
                "[session_data] key \"bad/name\" is not a session name",
                "project [session_data] is ignored: the global config alone declares it",
            ]
        );
    }

    #[test]
    fn a_project_only_withholds_and_its_word_reaches_the_heirs() {
        let global = "[admission]\nbase = roles=build hold=\"global\"\n\
                      heir = like=base hold=\"own\"\nopen = roles=build\nvoid = roles=build\n\
                      under = like=void\n";
        let policy = parsed(
            global,
            &[
                "[admission]\nbase = hold=\"paused\"\nheir = hold=\"later\"\n\
                 open = roles=judge use=explicit\nvoid = hold=\"a\"\nvoid = hold=\"b\"\n\
                 new = roles=build\nbad@key = hold=\"x\"\n[roles]\nbuild = open\n",
                "[admission]\nbase = hold=\"paused\"\n",
            ],
        );
        assert_eq!(
            against(&policy, "base"),
            ["hold: global", "project hold: paused"]
        );
        assert_eq!(
            against(&policy, "heir"),
            ["hold: own", "project hold: paused", "project hold: later"]
        );
        assert_eq!(passed(&policy, "open"), ["roles=build"]);
        for profile in ["void", "under"] {
            assert_eq!(
                against(&policy, profile),
                ["project [admission] row unusable (keyed more than once)"]
            );
        }
        assert_eq!(verdict(&policy, "new"), Verdict::NoPolicy);
        assert_eq!(policy.order("build"), Order::Unlisted);
        assert_eq!(
            policy.notes(),
            [
                "project [admission] key \"bad@key\" is not a profile name",
                "project [admission] 'open': only hold= counts, a project admits nothing",
                "project [admission] 'new': only hold= counts, a project admits nothing",
                "project [roles] is ignored: the global config alone declares it",
            ]
        );
    }

    #[test]
    fn a_role_list_orders_or_says_why_it_cannot() {
        let policy = parsed(
            "[roles]\nbuild = a, b , a\nchore = a,,b\njudge = a@c\nnav = a\nnav = b\nnone =\n\
             vt = a,\u{b}b\nBad = a\n[admission]\nx = roles=gate,build\ny = roles=\n",
            &[],
        );
        assert_eq!(
            policy.order("build"),
            Order::Listed(&["a".to_owned(), "b".to_owned()])
        );
        for (role, why) in [
            ("chore", "the list has an empty entry"),
            ("judge", "\"a@c\" is not a profile name"),
            ("nav", "keyed more than once"),
            ("none", "the list has an empty entry"),
            ("vt", "\"\\u{b}b\" is not a profile name"),
        ] {
            assert_eq!(policy.order(role), Order::Unusable(why));
        }
        assert_eq!(policy.order("gate"), Order::Unlisted);
        assert_eq!(
            policy.known_roles().into_iter().collect::<Vec<_>>(),
            ["build", "chore", "gate", "judge", "nav", "none", "vt"]
        );
        assert_eq!(policy.notes(), ["[roles] key \"Bad\" is not a role word"]);
    }

    #[test]
    fn notes_are_bounded_and_the_cut_is_named() {
        let keys = |indexes: &mut dyn Iterator<Item = usize>| {
            let rows: Vec<String> = indexes.map(|index| format!("{index} = a\n")).collect();
            rows.concat()
        };
        let cut = keys(&mut (0..NOTES_MAX + 9));
        let policy = parsed(&format!("[roles]\n{cut}"), &[]);
        assert_eq!(policy.notes().len(), NOTES_MAX + 1);
        assert_eq!(
            policy.notes().last().map(String::as_str),
            Some("more was ignored and is not listed")
        );
        let repeats = keys(&mut (0..NOTES_MAX).chain(0..9));
        let policy = parsed(&format!("[roles]\n{repeats}"), &[]);
        assert_eq!(policy.notes().len(), NOTES_MAX, "a repeat cuts nothing");
    }

    #[test]
    fn a_long_rejected_word_is_clipped_and_escaped() {
        let policy = rows(&format!("x = roles={}", "Z".repeat(200)));
        let why = format!("roles= does not take \"{}\"", "Z".repeat(super::ECHO));
        assert_eq!(verdict(&policy, "x"), Verdict::Unusable(&why));
    }
}
