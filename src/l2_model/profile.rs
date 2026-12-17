//! The typed facts a configured profile states, derived read-only from its launch row (#257 S1).
//!
//! The `[profiles]` argv stays the only source of what runs; nothing here rewrites a row,
//! builds a launch or decides drift. Each fact says where it came from, or why ae cannot say.
//! Two readings stay apart: the ADAPTER reading is the model and effort flag grammar of the
//! harness's own capability row (the reading drift, resume and the effort twin use), and a
//! facts-only SPELLING is argv ae describes for a harness whose row reads no model or effort.
//! A spelling never reaches a launch, a drift pin or a resume.
//!
//! Identity keeps three separate fields with no precedence: the lab a catalog claims, the lab
//! a human declares, and what a seat's meta observed. No function here merges them, and none
//! returns a lab that could satisfy a cross-provider review from a claim or a declaration.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use crate::catalog::{Join, Key, Request};
use crate::config::{IdentityConfig, OverrideError, ResolvedCommand};
use crate::launch_cmd::{EffortRefusal, Resolved, SimpleCommand};
use crate::tool::{FactEffort, FactRoute, ToolKind};

/// One derived fact: a value with its source, why there is none, or the values a command
/// lists without saying which one the harness honours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fact<T> {
    /// The value and where it was read.
    Known(T, Source),
    /// Why ae cannot state the value.
    Unknown(String),
    /// Every candidate as written, in order; ae never picks one.
    Ambiguous(Vec<T>),
}

impl<T> Fact<T> {
    /// The value, whatever its source.
    pub(crate) const fn known(&self) -> Option<&T> {
        match self {
            Self::Known(value, _) => Some(value),
            Self::Unknown(_) | Self::Ambiguous(_) => None,
        }
    }

    /// The value when it was read from exactly `source`.
    pub(crate) fn known_from(&self, source: Source) -> Option<&T> {
        match self {
            Self::Known(value, from) if *from == source => Some(value),
            _ => None,
        }
    }

    fn unknown(why: impl Into<String>) -> Self {
        Self::Unknown(why.into())
    }
}

/// Where a known fact was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// The `[clients]` row the profile's launch word names.
    LaunchWord,
    /// The explicit `profile@client` label, on the same known harness.
    Override,
    /// The resolved command's binary word.
    Binary,
    /// The harness capability row's own model or effort flag.
    AdapterFlag,
    /// A facts-only argv spelling.
    Spelling,
    /// The account variable the command or its client sets.
    AccountVariable,
    /// The harness's default directory under the effective `HOME`.
    DefaultHome,
    /// The session meta's observed record.
    Meta,
    /// The shipped model catalog's exact row.
    Catalog,
    /// The human's `[admission]` row.
    Declaration,
}

/// What one profile, resolved as it would launch, states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The `[clients]` label the launch resolves through.
    pub(crate) client: Fact<String>,
    /// The harness the resolved command runs.
    pub(crate) harness: Fact<ToolKind>,
    /// The harness the strict parse of one simple command runs, the parse a pane start
    /// uses; `harness` also names one for a command that parse refuses.
    pub(crate) launches: Fact<ToolKind>,
    /// Whether the resolved command lexes as one simple command.
    pub(crate) simple: bool,
    /// The config home the harness would get.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "a fact of the command; the advice spreads over accounts by source"
        )
    )]
    pub(crate) home: Fact<PathBuf>,
    /// The exact configured model word.
    pub(crate) model: Fact<String>,
    /// Whether the command provably names no model at all, so a human's declaration may
    /// stand beside it. An unknown model alone does not prove that.
    pub(crate) flagless: bool,
    /// The exact configured effort word.
    pub(crate) effort: Fact<String>,
    /// The route a multi-provider harness names.
    pub(crate) route: Fact<String>,
    /// The three identity fields.
    pub(crate) identity: Identity,
}

impl Facts {
    /// These facts with nothing read from the options: an expansion could add another flag.
    fn unproven(self) -> Self {
        let unknown = || Fact::unknown(OPEN_OPTION);
        Self {
            model: unknown(),
            flagless: false,
            effort: unknown(),
            route: unknown(),
            identity: Identity::of_profile(unknown()),
            ..self
        }
    }

    /// The model as a decision may use it: one usable word, proof that the command names
    /// none, or neither. An expansion, an empty or a flag-word value is unreadable.
    pub(crate) fn stated_model(&self) -> crate::admission::Model<'_> {
        use crate::admission::Model;
        match &self.model {
            Fact::Known(word, _) if usable(word) && !word.starts_with('-') => Model::Named(word),
            Fact::Unknown(_) if self.flagless => Model::Flagless,
            Fact::Known(..) | Fact::Unknown(_) | Fact::Ambiguous(_) => Model::Unreadable,
        }
    }
}

/// Three separate identity facts; none stands in for another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Identity {
    /// The lab the catalog claims for the exact configured model. It never satisfies a
    /// cross-provider review.
    pub(crate) claimed_lab: Fact<String>,
    /// The lab a human declares ([`Identity::declaring`]). It never satisfies a
    /// cross-provider review.
    pub(crate) declared_lab: Fact<String>,
    /// What one seat's meta observed. A profile alone has no incarnation.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "a record has no time and no incarnation, so no exclusion reads it"
        )
    )]
    pub(crate) observed: Fact<Observed>,
}

/// One seat's observed record. Meta stores no observation time, so `at` stays unknown and
/// the record proves nothing about the current incarnation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "a record has no time and no incarnation, so no exclusion reads it"
    )
)]
pub(crate) struct Observed {
    /// The observed model and effort with the profile's pins at that time.
    pub(crate) pair: crate::meta::ObservedPair,
    /// When it was observed.
    pub(crate) at: Fact<i64>,
}

/// The adapter reading of one command for one EXPLICIT harness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Adapter {
    /// `tool`'s model flag, by `launch_cmd::model_flag_value`'s rule.
    pub(crate) model: Fact<String>,
    /// `tool`'s effort setting, by `launch_cmd::effort_flag`'s rule.
    pub(crate) effort: Fact<String>,
}

const NO_INCARNATION: &str = "a profile has no incarnation";
const NO_TIME: &str = "meta records no observation time";
const NO_ROW: &str = "no exact catalog row";
const NO_MODEL: &str = "no single model word";
const NO_DECLARATION: &str = "no lab declared";
const NO_ROUTE: &str = "the command names no route";
const NO_EFFORT: &str = "the command names no effort";
const NOT_SIMPLE: &str = "not one simple command";
const OPEN_OPTION: &str = "an expansion could add another flag";
const NO_HARNESS: &str = "the command runs no known harness";

/// `tool`'s own model and effort flags over `text`: the reading drift, resume and the effort
/// twin use, kept exact. The caller names the harness, so a seat reads with its RECORDED
/// tool. A refusal for naming more than one lists the candidates.
pub(crate) fn adapter(text: &str, tool: ToolKind) -> Adapter {
    let model = match crate::launch_cmd::model_flag_read(text, tool) {
        Ok(Some(value)) => Fact::Known(value, Source::AdapterFlag),
        Ok(None) => Fact::unknown("no-model-flag"),
        Err(word) => several(crate::launch_cmd::model_flag_candidates(text, tool), word),
    };
    let effort = match crate::launch_cmd::effort_flag(text, tool) {
        Ok(level) => Fact::Known(level.word().to_owned(), Source::AdapterFlag),
        Err(EffortRefusal::Ambiguous) => several(
            crate::launch_cmd::effort_candidates(text, tool),
            EffortRefusal::Ambiguous.word(),
        ),
        Err(refusal) => Fact::unknown(refusal.word()),
    };
    Adapter { model, effort }
}

/// Two or more listed candidates are ambiguous; anything else is the refusal `why`.
fn several(candidates: Option<Vec<String>>, why: &str) -> Fact<String> {
    match candidates {
        Some(values) if values.len() > 1 => Fact::Ambiguous(values),
        _ => Fact::unknown(why),
    }
}

/// The facts of profile `name`, resolved as a launch would resolve it: through its own
/// launch word, or through `client_override` (`profile@client`) on the same known harness.
/// `home` is the `HOME` a `$HOME`-rooted client path expands under.
pub(crate) fn facts(
    cfg: &IdentityConfig,
    name: &str,
    client_override: Option<&str>,
    home: Option<&Path>,
) -> Facts {
    stated(cfg, name, client_override, home, false)
}

/// [`facts`] as a decision may use them, while [`facts`] keeps the reading drift and resume
/// share: a word after a bare `--` states nothing, and an option word an expansion could turn
/// into another flag leaves model, effort and route unknown.
pub(crate) fn option_facts(
    cfg: &IdentityConfig,
    name: &str,
    client_override: Option<&str>,
    home: Option<&Path>,
) -> Facts {
    stated(cfg, name, client_override, home, true)
}

/// The command [`option_facts`] reads, or `None` when it does not resolve: a word after a bare
/// `--` names no account.
pub(crate) fn option_command(
    cfg: &IdentityConfig,
    name: &str,
    client_override: Option<&str>,
    home: Option<&Path>,
) -> Option<ResolvedCommand> {
    let command = match client_override {
        None => cfg.command(name, home).ok()??,
        Some(label) => overridden(cfg, name, label, home).ok()?,
    };
    let scope = crate::launch_cmd::option_scope(command.as_str()).to_owned();
    Some(command.with_text(scope))
}

fn stated(
    cfg: &IdentityConfig,
    name: &str,
    client_override: Option<&str>,
    home: Option<&Path>,
    options_only: bool,
) -> Facts {
    let resolved = match client_override {
        None => {
            let client = cfg.profile_client_label(name).map_or_else(
                || Fact::unknown("the launch word names no [clients] row"),
                |label| Fact::Known(label, Source::LaunchWord),
            );
            match cfg.command(name, home) {
                Ok(Some(command)) => Ok((command, client)),
                Ok(None) => Err((client, format!("profile '{name}' is not configured"))),
                Err(error) => Err((client, error.to_string())),
            }
        }
        Some(label) => overridden(cfg, name, label, home)
            .map(|command| (command, Fact::Known(label.to_owned(), Source::Override)))
            .map_err(|why| (Fact::unknown(why.clone()), why)),
    };
    match resolved {
        Ok((command, client)) if options_only => {
            let scope = crate::launch_cmd::option_scope(command.as_str()).to_owned();
            let open = crate::launch_cmd::lex_simple_command(&scope)
                .is_ok_and(|words| could_add_option(&words));
            let facts = described(&command.with_text(scope), client, home);
            if open { facts.unproven() } else { facts }
        }
        Ok((command, client)) => described(&command, client, home),
        Err((client, why)) => Facts {
            client,
            harness: Fact::unknown(why.clone()),
            launches: Fact::unknown(why.clone()),
            simple: false,
            home: Fact::unknown(why.clone()),
            model: Fact::unknown(why.clone()),
            flagless: false,
            effort: Fact::unknown(why.clone()),
            route: Fact::unknown(why.clone()),
            identity: Identity::of_profile(Fact::unknown(why)),
        },
    }
}

/// `name` resolved with its client replaced by `label`, refused unless both sides run the
/// same known harness: the adapter rule a seat override must pass before it launches.
fn overridden(
    cfg: &IdentityConfig,
    name: &str,
    label: &str,
    home: Option<&Path>,
) -> Result<ResolvedCommand, String> {
    let resolved = cfg
        .command_with_client(name, label, home)
        .map_err(|error| match error {
            OverrideError::UnknownProfile => format!("profile '{name}' is not configured"),
            OverrideError::UnknownClient => format!("no [clients] row names '{label}'"),
            OverrideError::ProfileNotSimple(why) => format!("the profile command has {why}"),
            OverrideError::Refused(error) => error.to_string(),
        })?;
    let original = ToolKind::from_known_binary_name(&resolved.original_binary);
    let switched = crate::launch_cmd::lex_simple_command(resolved.command.as_str())
        .ok()
        .and_then(|parsed| ToolKind::from_known_binary_name(&parsed.binary));
    match (original, switched) {
        (Some(from), Some(to)) if from == to => Ok(resolved.command),
        _ => Err(format!(
            "client '{label}' runs another harness than profile '{name}'"
        )),
    }
}

/// The facts of one resolved command.
fn described(command: &ResolvedCommand, client: Fact<String>, home: Option<&Path>) -> Facts {
    let text = command.as_str();
    let lexed = crate::launch_cmd::lex_simple_command(text).ok();
    let simple = lexed.is_some();
    let Some(tool) = crate::launch_cmd::split_binary(text)
        .map(|split| ToolKind::from_binary_name(split.binary_name()))
        .filter(|tool| tool.is_known())
    else {
        let why = NO_HARNESS;
        return Facts {
            client,
            harness: Fact::unknown(why),
            launches: Fact::unknown(why),
            simple,
            home: Fact::unknown(why),
            model: Fact::unknown(why),
            flagless: false,
            effort: Fact::unknown(why),
            route: Fact::unknown(why),
            identity: Identity::of_profile(Fact::unknown(why)),
        };
    };
    let spelling = tool.fact_spelling();
    let read = adapter(text, tool);
    let model = if tool.adapter().model.observes() {
        read.model
    } else {
        spelled(lexed.as_ref(), spelling.model)
    };
    let effort = if tool.adapter().effort.supported() {
        read.effort
    } else {
        match spelling.effort {
            FactEffort::Flag(names) => spelled(lexed.as_ref(), names),
            FactEffort::SlugSuffix => suffix_effort(&model),
            FactEffort::Variant => variant(&model),
            FactEffort::None => Fact::unknown(NO_EFFORT),
        }
    };
    let route = match spelling.route {
        FactRoute::Flag(names) => spelled(lexed.as_ref(), names),
        FactRoute::Namespace => namespace(&model),
        FactRoute::None => Fact::unknown(NO_ROUTE),
    };
    let identity = Identity::of_profile(claimed_lab(tool, lexed.as_ref(), &model, &route));
    let flagless = lexed
        .as_ref()
        .is_some_and(|words| names_no_model(words, tool));
    let launches = match &lexed {
        None => Fact::unknown(NOT_SIMPLE),
        Some(words) if ToolKind::from_known_binary_name(&words.binary) == Some(tool) => {
            Fact::Known(tool, Source::Binary)
        }
        Some(_) => Fact::unknown(NO_HARNESS),
    };
    Facts {
        client,
        harness: Fact::Known(tool, Source::Binary),
        launches,
        simple,
        home: config_home(command, tool, home),
        model,
        flagless,
        effort,
        route,
        identity,
    }
}

/// The lab the catalog claims for the configured model: a routed word joins its exact route row, a
/// flagged provider its exact native row, any other word (after the harness's own alias) the exact
/// native row of its bare id.
fn claimed_lab(
    tool: ToolKind,
    command: Option<&SimpleCommand>,
    model: &Fact<String>,
    route: &Fact<String>,
) -> Fact<String> {
    let Some(word) = model.known() else {
        return Fact::unknown(NO_MODEL);
    };
    let request = match catalog_request(tool, command, word, route) {
        Ok(request) => request,
        Err(why) => return Fact::unknown(why),
    };
    match crate::catalog::join(request) {
        Join::One(row) => row.lab().map_or_else(
            || Fact::unknown(NO_ROW),
            |lab| Fact::Known(lab.to_owned(), Source::Catalog),
        ),
        Join::Several(rows) => {
            let mut labs: Vec<String> = rows
                .iter()
                .filter_map(|row| row.lab())
                .map(str::to_owned)
                .collect();
            labs.sort_unstable();
            labs.dedup();
            if labs.len() > 1 {
                Fact::Ambiguous(labs)
            } else {
                Fact::unknown(NO_ROW)
            }
        }
        Join::None => Fact::unknown(NO_ROW),
    }
}

/// The catalog request `word` makes on `tool`: a routed word its exact route row, a flagged
/// provider its exact native row, any other word (after the harness's own alias) the native rows
/// of its bare id. A route ae cannot read makes none.
fn catalog_request<'w>(
    tool: ToolKind,
    command: Option<&SimpleCommand>,
    word: &'w str,
    route: &'w Fact<String>,
) -> Result<Request<'w>, &'static str> {
    let spelling = tool.fact_spelling();
    let request = match (spelling.route, route) {
        (FactRoute::Namespace, Fact::Known(namespace, _)) => {
            let id = word
                .strip_prefix(namespace.as_str())
                .and_then(|rest| rest.strip_prefix('/'))
                .unwrap_or(word);
            Request::Route {
                namespace,
                id: id.split_once('#').map_or(id, |(id, _)| id),
            }
        }
        (FactRoute::Flag(_), Fact::Known(namespace, _)) => Request::Provider {
            namespace,
            id: word,
        },
        (FactRoute::Namespace, _) => return Err(NO_ROUTE),
        // A named provider ae cannot read is not a bare model word.
        (FactRoute::Flag(names), _) if command.is_some_and(|words| spells(words, names)) => {
            return Err(NO_ROUTE);
        }
        (FactRoute::Flag(_) | FactRoute::None, _) => Request::Native(spelling.catalog_id(word)),
    };
    Ok(request)
}

/// What `ae profiles picture` shows of profile `name`: its [`option_facts`], and the catalog key
/// its configured model asks, read from the same option-scoped command. The key is the claim's
/// request with one picture-only rule: an Agy slug whose last `-` part is its proven effort word
/// drops that part once. No claim, rule 11, launch or advice reads the key.
pub(crate) fn pictured(
    cfg: &IdentityConfig,
    name: &str,
    home: Option<&Path>,
) -> (Facts, Result<Key, &'static str>) {
    let facts = option_facts(cfg, name, None, home);
    let key = picture_key(cfg, name, home, &facts);
    (facts, key)
}

fn picture_key(
    cfg: &IdentityConfig,
    name: &str,
    home: Option<&Path>,
    facts: &Facts,
) -> Result<Key, &'static str> {
    let Some(tool) = facts.harness.known().copied() else {
        return Err(NO_HARNESS);
    };
    let Some(word) = facts.model.known() else {
        return Err(NO_MODEL);
    };
    let word = match (
        tool.fact_spelling().effort,
        facts.effort.known_from(Source::Spelling),
    ) {
        (FactEffort::SlugSuffix, Some(effort)) => word
            .strip_suffix(effort.as_str())
            .and_then(|slug| slug.strip_suffix('-'))
            .unwrap_or(word),
        _ => word,
    };
    let lexed = option_command(cfg, name, None, home)
        .and_then(|command| crate::launch_cmd::lex_simple_command(command.as_str()).ok());
    catalog_request(tool, lexed.as_ref(), word, &facts.route).map(Key::of)
}

impl Identity {
    /// A profile's identity: the catalog's claim, nothing declared or observed.
    fn of_profile(claimed_lab: Fact<String>) -> Self {
        Self {
            claimed_lab,
            declared_lab: Fact::unknown(NO_DECLARATION),
            observed: Fact::unknown(NO_INCARNATION),
        }
    }

    /// This identity with the lab a human declares; the claim stays as it is.
    pub(crate) fn declaring(mut self, lab: Option<&str>) -> Self {
        if let Some(lab) = lab {
            self.declared_lab = Fact::Known(lab.to_owned(), Source::Declaration);
        }
        self
    }
}

/// Whether `command` provably names no model: no flag of a harness whose model flags ae knows,
/// no option that names one (`-c model=`, a settings word), no prefix variable that does, and
/// no operand an expansion could turn into one.
fn names_no_model(command: &SimpleCommand, tool: ToolKind) -> bool {
    let flags = if tool.adapter().model.observes() {
        tool.adapter().model.flags()
    } else {
        tool.fact_spelling().model
    };
    let binary = crate::launch_cmd::launch_binary(command).index;
    let mut prefix = command.assignments.iter().chain(&command.words[..binary]);
    !flags.is_empty()
        && !prefix.any(|word| names_model(word.split('=').next().unwrap_or(word)))
        && !command.operands().iter().any(|word| {
            word.contains('$')
                || names_model(word)
                || flags.iter().any(|flag| word.starts_with(flag))
        })
}

/// Whether an operand could expand to a flag the command does not spell. Each operand expands
/// to one word, so a spelled `--flag=` keeps its flag whatever its value becomes.
fn could_add_option(command: &SimpleCommand) -> bool {
    command.operands().iter().any(|word| {
        word.split_once('$').is_some_and(|(spelled, _)| {
            spelled.is_empty() || (spelled.starts_with('-') && !spelled.contains('='))
        })
    })
}

/// Whether some identifier in `text` is `model` or ends in `_model`.
fn names_model(text: &str) -> bool {
    text.to_ascii_lowercase()
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .any(|name| name == "model" || name.ends_with("_model"))
}

/// Whether `command` names one of `names` after the binary and before a `--`.
fn spells(command: &SimpleCommand, names: &[&str]) -> bool {
    command
        .operands()
        .split(|word| word == "--")
        .next()
        .unwrap_or_default()
        .iter()
        .any(|word| {
            names.iter().any(|name| {
                word.strip_prefix(name)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
            })
        })
}

/// The occurrences of `names` after the binary and before a `--`, split (`-m x`) or joined
/// (`--model=x`): one is known, several are ambiguous, none, a valueless or a flag-word value
/// is unknown. A value must be non-empty and hold no control character or `$`.
fn spelled(command: Option<&SimpleCommand>, names: &[&str]) -> Fact<String> {
    let Some(command) = command else {
        return Fact::unknown(NOT_SIMPLE);
    };
    let words = command
        .operands()
        .split(|word| word == "--")
        .next()
        .unwrap_or_default();
    let mut values = Vec::new();
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        let value = if names.contains(&word.as_str()) {
            rest.next()
                .map(String::as_str)
                .filter(|next| !next.starts_with('-'))
        } else if let Some(value) = names
            .iter()
            .find_map(|name| word.strip_prefix(name)?.strip_prefix('='))
        {
            Some(value)
        } else {
            continue;
        };
        match value.filter(|value| usable(value)) {
            Some(value) => values.push(value.to_owned()),
            None => return Fact::unknown(format!("{} has no usable value", flag_of(word))),
        }
    }
    if values.len() > 1 {
        return Fact::Ambiguous(values);
    }
    values.pop().map_or_else(
        || Fact::unknown(format!("no {} word", names.join("/"))),
        |value| Fact::Known(value, Source::Spelling),
    )
}

fn usable(value: &str) -> bool {
    !value.is_empty() && !value.contains(|ch: char| ch.is_control() || ch == '$')
}

/// The flag part of a split or joined occurrence, for a reason text.
fn flag_of(word: &str) -> &str {
    word.split_once('=').map_or(word, |(flag, _)| flag)
}

/// Agy's effort: the model slug's last `-` part, when it is an effort word.
fn suffix_effort(model: &Fact<String>) -> Fact<String> {
    let Some(slug) = model.known() else {
        return Fact::unknown("no single model slug");
    };
    slug.rsplit_once('-')
        .map(|(_, word)| word)
        .filter(|word| crate::harness_state::is_effort_word(word))
        .map_or_else(
            || Fact::unknown("the model slug names no effort"),
            |word| Fact::Known(word.to_owned(), Source::Spelling),
        )
}

/// `OpenCode`'s effort: the variant request after the model word's `#`, when that request is
/// an effort word. Any other request (`#default`) names no effort; the model word stays whole.
fn variant(model: &Fact<String>) -> Fact<String> {
    let Some(word) = model.known() else {
        return Fact::unknown(NO_MODEL);
    };
    match word.split_once('#') {
        Some((_, request)) if crate::harness_state::is_effort_word(request) => {
            Fact::Known(request.to_owned(), Source::Spelling)
        }
        Some(_) => Fact::unknown("the variant request names no effort"),
        None => Fact::unknown("the model word carries no variant"),
    }
}

/// `OpenCode`'s route: the model word's first `/` component.
fn namespace(model: &Fact<String>) -> Fact<String> {
    let Some(word) = model.known() else {
        return Fact::unknown(NO_MODEL);
    };
    match word.split_once('/') {
        Some((route, _)) if !route.is_empty() => Fact::Known(route.to_owned(), Source::Spelling),
        _ => Fact::unknown(NO_ROUTE),
    }
}

/// The config home `command` gives `tool`, with `HOME` as the only pane variable known: the
/// account variable reads as unset, and any other variable leaves the home unknown.
fn config_home(command: &ResolvedCommand, tool: ToolKind, home: Option<&Path>) -> Fact<PathBuf> {
    let account = tool.adapter().config_home_env;
    let unknown_variable = RefCell::new(None);
    let lookup = |name: &str| {
        if name == "HOME" {
            return home.map(|path| path.display().to_string());
        }
        if account != Some(name) {
            unknown_variable
                .borrow_mut()
                .get_or_insert_with(|| name.to_owned());
        }
        None
    };
    let resolution = crate::launch_cmd::config_home_resolution(command, tool, &lookup);
    if let Some(variable) = unknown_variable.into_inner() {
        return Fact::unknown(format!("depends on pane variable {variable}"));
    }
    match resolution.home {
        Resolved::Path(path) if resolution.explicit => Fact::Known(path, Source::AccountVariable),
        Resolved::Path(path) => Fact::Known(path, Source::DefaultHome),
        Resolved::Absent => Fact::unknown("no config home"),
        Resolved::Unknown(why) => Fact::Unknown(why),
    }
}

/// What `slot`'s meta observed, by [`crate::meta::Meta::observed_record`] alone. The record
/// carries no observation time.
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "a record has no time and no incarnation, so no exclusion reads it"
    )
)]
pub(crate) fn observed(meta: &crate::meta::Meta, slot: &str) -> Fact<Observed> {
    match meta.observed_record(slot) {
        crate::meta::Rows::Valid(pair) => Fact::Known(
            Observed {
                pair,
                at: Fact::unknown(NO_TIME),
            },
            Source::Meta,
        ),
        crate::meta::Rows::Absent => Fact::unknown("no observed record"),
        crate::meta::Rows::Damaged(word) => Fact::unknown(format!("observed record {word}")),
    }
}

/// The lab an OBSERVED model id belongs to: its exact native catalog row (after the one named
/// transcript alias). Labels, client names and configured pins never enter it.
pub(crate) fn observed_lab(id: &str) -> Option<&'static str> {
    match crate::catalog::join(Request::Native(crate::catalog::transcript_id(id))) {
        Join::One(row) => row.lab(),
        Join::None | Join::Several(_) => None,
    }
}

#[cfg(test)]
#[path = "profile_spec.rs"]
#[allow(
    clippy::expect_used,
    reason = "the frozen spec requires valid constant fixtures"
)]
mod spec;

#[cfg(test)]
#[path = "profile_supplement_spec.rs"]
#[allow(
    clippy::expect_used,
    reason = "the frozen supplement requires valid constant fixtures"
)]
mod supplement_spec;

#[cfg(test)]
#[path = "profile_catalog_spec.rs"]
#[allow(
    clippy::expect_used,
    reason = "the frozen catalog spec requires valid constant fixtures"
)]
mod catalog_spec;

#[cfg(test)]
#[path = "profile_catalog_supplement_spec.rs"]
mod catalog_supplement_spec;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Fact, Source, facts, observed_lab, option_facts};
    use crate::admission::Model;
    use crate::tool::ToolKind;

    /// The facts of one command, read from its options.
    fn read(command: &str) -> super::Facts {
        let text = format!("[profiles]\np = {command}\n");
        let cfg = crate::config::parse_identity_in(Path::new("config"), &text).unwrap_or_default();
        option_facts(&cfg, "p", None, Some(Path::new("/home/a")))
    }

    /// Only a command that names no model may carry a declared one, and only one literal
    /// word is a model a decision may compare.
    #[test]
    fn a_decision_reads_the_model_as_named_absent_or_unreadable() {
        for (command, model) in [
            ("claude --effort high", Model::Flagless),
            ("/opt/model/claude", Model::Flagless),
            ("claude -- --model=claude-opus-5-5", Model::Flagless),
            ("claude --model a -- --model b", Model::Named("a")),
            ("claude --model fable", Model::Named("fable")),
            ("claude --model=fable", Model::Named("fable")),
            ("claude --model", Model::Unreadable),
            ("claude --model=", Model::Unreadable),
            ("claude --model --effort high", Model::Unreadable),
            ("claude --model=$PIN", Model::Unreadable),
            ("claude --model a --model b", Model::Unreadable),
            ("claude $MORE", Model::Unreadable),
            ("claude --model a $MORE", Model::Unreadable),
            ("claude --model a -$MORE", Model::Unreadable),
            ("claude --model a --mo${MORE}=b", Model::Unreadable),
            ("claude --model a --add-dir=$MORE", Model::Named("a")),
            ("claude --model a in$MORE", Model::Named("a")),
            ("claude --model a -- $MORE", Model::Named("a")),
            ("claude -- $MORE", Model::Flagless),
            ("claude --settings=$MORE", Model::Unreadable),
            ("ANTHROPIC_MODEL=x claude", Model::Unreadable),
            ("CLAUDE_CONFIG_DIR=/a/model claude", Model::Flagless),
            ("env -u ANTHROPIC_MODEL claude", Model::Unreadable),
            ("codex --yolo", Model::Flagless),
            ("codex -c model_reasoning_effort=high", Model::Flagless),
            ("codex -m gpt-6.2-sol", Model::Named("gpt-6.2-sol")),
            ("codex -c model=gpt-6.2-sol", Model::Unreadable),
            ("vim", Model::Unreadable),
            ("claude; claude", Model::Unreadable),
        ] {
            assert_eq!(read(command).stated_model(), model, "{command}");
        }
    }

    /// An expansion hides a second effort from a decision, and from nothing else: the reading
    /// drift shares stays as it was.
    #[test]
    fn an_expansion_that_could_add_a_flag_leaves_effort_and_route_unknown() {
        for (command, effort) in [
            ("claude --effort high", Some("high")),
            ("claude --effort high $MORE", None),
            ("claude $MORE --effort high", None),
            ("claude --effort high -- $MORE", Some("high")),
            ("claude --effort high --add-dir=$MORE", Some("high")),
        ] {
            assert_eq!(
                read(command).effort.known().map(String::as_str),
                effort,
                "{command}"
            );
        }
        let cfg = crate::config::parse_identity_in(
            Path::new("config"),
            "[profiles]\np = claude --model claude-opus-5-5 --effort high $MORE\n",
        )
        .unwrap_or_default();
        let shared = facts(&cfg, "p", None, None);
        assert_eq!(shared.effort.known().map(String::as_str), Some("high"));
        assert!(shared.identity.claimed_lab.known().is_some());
        let decided = option_facts(&cfg, "p", None, None);
        assert_eq!(decided.identity.claimed_lab.known(), None);
        assert_eq!(decided.launches.known(), Some(&ToolKind::Claude));
        let routed = "opencode --model github-copilot/gpt-6.1-sol";
        for (command, route) in [
            (routed.to_owned(), Some("github-copilot")),
            (format!("{routed} $MORE"), None),
        ] {
            assert_eq!(
                read(&command).route.known().map(String::as_str),
                route,
                "{command}"
            );
        }
    }

    /// The harness is the one the strict parse of a pane start runs, or none.
    #[test]
    fn a_command_a_pane_start_refuses_launches_no_harness() {
        for command in ["claude", "/opt/claude --effort high", "A=b env -i claude"] {
            assert_eq!(
                read(command).launches.known(),
                Some(&ToolKind::Claude),
                "{command}"
            );
        }
        for command in ["-i claude", "claude; claude", "vim", "env"] {
            assert_eq!(read(command).launches.known(), None, "{command}");
        }
    }

    #[test]
    fn a_declared_lab_stands_beside_the_claim_and_replaces_nothing() {
        let cfg = crate::config::parse_identity_in(
            Path::new("config"),
            "[profiles]\np = claude --model claude-opus-5-5\n",
        )
        .unwrap_or_default();
        let identity = facts(&cfg, "p", None, None).identity;
        let claim = identity.claimed_lab.clone();
        assert!(matches!(
            identity.clone().declaring(None).declared_lab,
            Fact::Unknown(_)
        ));
        let declared = identity.declaring(Some("Google"));
        assert_eq!(declared.claimed_lab, claim);
        assert_eq!(
            declared.declared_lab,
            Fact::Known("Google".to_owned(), Source::Declaration)
        );
    }

    #[test]
    fn catalog_observed_ids_and_near_misses() {
        for id in [
            "claude-fable-5-1-20260901",
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-haiku-5-5",
        ] {
            assert_eq!(observed_lab(id), Some("Anthropic"));
        }
        for id in ["muse-spark-1.3", "muse-wonder-1.0"] {
            assert_eq!(observed_lab(id), Some("Meta"));
        }
        assert_eq!(observed_lab("gpt-5.6-luna"), Some("OpenAI"));
        assert_eq!(observed_lab("gemini-4-argon"), Some("Google"));
        for id in [
            "Opus 5 (1M context)",
            "Grok 4.6",
            "claude-opus-",
            "xclaude-fable-5",
            "gpt-sol",
            "muse-spark-",
        ] {
            assert_eq!(observed_lab(id), None);
        }
    }
}
