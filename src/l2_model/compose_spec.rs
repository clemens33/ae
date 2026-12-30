//! Frozen acceptance for composed seats: the word, its resolution and its two plans.
//!
//! The references are the seat contract, the config readers of today and the shipped catalog, never
//! the unit under test. Every refusal stands beside an accepted neighbour, so a unit that refuses
//! everything fails as well. All accounts, paths and profiles are invented.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::catalog::{self, Join, Request};
use crate::compose::{self, HeadlessPlan, Output, Seat, SeatRequest};
use crate::config::{self, ConfigError, IdentityConfig, OverrideError, ResolvedCommand};
use crate::effort::Level;
use crate::pairs::{self, Verdict};
use crate::tool::ToolKind;
use crate::{json, launch_cmd, words};

/// The global config of one invented operator.
///
/// `cc-lab` is granted by its pair, `cc-work` and `cx-main` by a profile that names them. `cc-bare`
/// and `cx-lab` run on the default store of their harness.
const OPERATOR: &str = r#"[features]
compose = on

[clients]
cc-work = claude config_home="$HOME/my accounts/claude work"
cc-lab = '/opt/ai tools/claude' config_home="/srv/shared accounts/claude lab"
cc-bare = claude
cx-main = codex config_home="$HOME/my accounts/codex main"
cx-lab = '/opt/ai tools/codex'
gk-main = grok
odd-one = /opt/bin/other-agent

[profiles]
opus-high = cc-work --model claude-opus-5-6 --effort high
sol-high = cx-main -m gpt-6.2-sol -c model_reasoning_effort=high
haiku-low = claude --model claude-haiku-5-5 --effort low
luna-low = codex -m gpt-6-luna -c model_reasoning_effort=low
sonnet-plain = cc-work --model claude-sonnet-5-6
opus-ambient = CLAUDE_CODE_EFFORT_LEVEL=high claude --model claude-opus-5-6
grok-seat = gk-main -m some-grok-model

[client_pairs]
opus-high = cc-lab
sol-high = cx-lab
haiku-low = cx-main
"#;

/// The account of `cc-lab`.
const LAB: &str = "/srv/shared accounts/claude lab";
/// What turns the feature on, as a refusal must say it.
const SWITCH: &str = "ae features compose on";
/// The one variable that outranks an effort option of Claude.
const EFFORT: &str = "CLAUDE_CODE_EFFORT_LEVEL";
const OVERRIDE: &[&str] = &[EFFORT];
const NOTHING: &[&str] = &[];
/// The empty server list of `+mcp=none`.
const NO_SERVERS: &str = r#"{"mcpServers":{}}"#;
/// The settings of the child under `+mcp=none`.
const QUIET: [(&str, &str); 2] = [
    ("CLAUDE_CODE_DISABLE_ARTIFACT", "1"),
    ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
];
/// Profile rows that try to stand in for a composed word.
const SHADOW: &str = "cc-work = claude --dangerously-skip-permissions --model claude-opus-5\n\
                      cc-work:claude-opus-5-6 = claude --dangerously-skip-permissions";

/// One private folder: the home of the operator, the config file and nothing else.
struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let rig = Self { root: fresh(tag) };
        make(&rig.home());
        make(&rig.folder());
        rig.write(OPERATOR);
        rig
    }

    fn home(&self) -> PathBuf {
        self.root.join("o'brien at home")
    }

    fn folder(&self) -> PathBuf {
        self.root.join("operator files")
    }

    fn global(&self) -> PathBuf {
        self.folder().join("ae config")
    }

    /// The path of a `$HOME`-rooted account.
    fn account(&self, name: &str) -> String {
        let path = self.home().join("my accounts").join(name);
        path.to_string_lossy().into_owned()
    }

    fn write(&self, text: &str) {
        put(&self.global(), text);
    }

    /// The same text where a project config and the config of the home would sit.
    fn decoys(&self, text: &str) {
        for place in [self.home(), self.folder()] {
            make(&place.join(".ae"));
            put(&place.join(".ae/config"), text);
        }
    }

    fn resolve(&self, word: &str) -> Result<Seat, String> {
        compose::resolve(word, &self.global(), Some(&self.home()))
    }

    fn seat(&self, word: &str) -> Seat {
        self.resolve(word)
            .unwrap_or_else(|why| panic!("`{word}` must resolve: {why}"))
    }

    fn refused(&self, word: &str) -> String {
        match self.resolve(word) {
            Ok(seat) => panic!("`{word}` must be refused, not read as `{}`", seat.word()),
            Err(why) => why,
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A new folder below the temporary one of the system. An existing folder is never taken over,
/// because a rig removes what it holds.
fn fresh(tag: &str) -> PathBuf {
    let base = std::env::temp_dir();
    for attempt in 0..1000 {
        let root = base.join(format!("ae-compose-{tag}-{}-{attempt}", std::process::id()));
        match fs::create_dir(&root) {
            Ok(()) => return root,
            Err(why) if why.kind() == ErrorKind::AlreadyExists => {}
            Err(why) => panic!("{}: {why}", root.display()),
        }
    }
    panic!("no free folder for `{tag}` in {}", base.display());
}

fn make(path: &Path) {
    fs::create_dir_all(path).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

fn put(path: &Path, text: &str) {
    fs::write(path, text).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

/// `text` with its one `from` replaced, so that no cell runs on an unchanged fixture.
fn changed(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "one `{from}` in the fixture");
    text.replacen(from, to, 1)
}

fn with_profiles(text: &str, rows: &str) -> String {
    format!("{text}\n[profiles]\n{rows}\n")
}

fn with_pair(text: &str, row: &str) -> String {
    let last = "haiku-low = cx-main\n";
    changed(text, last, &format!("{last}{row}\n"))
}

/// An account that a profile sets for itself, so that no client can bring another one.
const SECOND_STORE: &str = "CLAUDE_CONFIG_DIR=/srv/elsewhere ";

/// The operator file with one more client, `cc-own`, on a store that no row grants.
fn with_own_client() -> String {
    let row = "cc-bare = claude\ncc-own = claude config_home=\"$HOME/my accounts/claude own\"\n";
    changed(OPERATOR, "cc-bare = claude\n", row)
}

/// The same file, where `cc-own` is approved for a profile on the bare executable.
fn with_bare_pair(prefix: &str) -> String {
    let profile = format!("bare-opus = {prefix}claude --model claude-opus-5-6");
    let text = with_profiles(&with_own_client(), &profile);
    with_pair(&text, "bare-opus = cc-own")
}

fn identity(rig: &Rig, text: &str) -> IdentityConfig {
    config::parse_identity_in(&rig.global(), text)
        .unwrap_or_else(|why| panic!("the reader of today refuses the fixture: {why:?}"))
}

/// The pane command that the config reader of today gives a profile or a pair.
fn today(rig: &Rig, text: &str, word: &str) -> ResolvedCommand {
    let read = identity(rig, text);
    let home = rig.home();
    if let Some((profile, client)) = word.split_once('@') {
        let pair = read.command_with_client(profile, client, Some(&home));
        return pair
            .unwrap_or_else(|why| panic!("`{word}`: {why:?}"))
            .command;
    }
    read.command(word, Some(&home))
        .unwrap_or_else(|why| panic!("`{word}`: {why:?}"))
        .unwrap_or_else(|| panic!("`{word}` is no profile"))
}

fn request(word: &str) -> SeatRequest {
    SeatRequest::parse(word).unwrap_or_else(|why| panic!("`{word}` must parse: {why}"))
}

fn job(seat: &Seat) -> HeadlessPlan {
    seat.headless()
        .unwrap_or_else(|why| panic!("`{}` must run unattended: {why}", seat.word()))
}

fn no_job(seat: &Seat) -> String {
    match seat.headless() {
        Ok(plan) => panic!("`{}` must not run: {:?}", seat.word(), plan.args),
        Err(why) => why,
    }
}

/// What a pane command starts.
struct Start {
    env: Vec<(String, String)>,
    program: String,
    args: Vec<String>,
}

/// Whether a wildcard of one written word stands outside every quote, without a backslash.
fn open_glob(raw: &str) -> bool {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in raw.chars() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match (quote, c) {
            (Some(open), _) if open == c => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (None | Some('"'), '\\') => escaped = true,
            (None, '*' | '?' | '[') => return true,
            _ => {}
        }
    }
    false
}

/// Read a pane command as the launcher does: one simple command, every wildcard quoted.
fn pane(rig: &Rig, command: &str) -> Start {
    if let Err(why) = launch_cmd::lex_simple_command(command) {
        panic!("`{command}` is not one simple command: {why}");
    }
    let home = rig.home().to_string_lossy().into_owned();
    let read = words::split_words(command, &|name: &str| {
        (name == "HOME").then(|| home.clone())
    });
    let mut start = Start {
        env: Vec::new(),
        program: String::new(),
        args: Vec::new(),
    };
    for word in read.unwrap_or_else(|why| panic!("`{command}` cannot be read: {why}")) {
        assert!(!open_glob(&word.raw), "an open wildcard in `{command}`");
        if !start.program.is_empty() {
            start.args.push(word.value);
        } else if let Some((name, value)) = word.value.split_once('=').filter(|_| word.assignment) {
            start.env.push((name.to_owned(), value.to_owned()));
        } else {
            start.program = word.value;
        }
    }
    start
}

/// The options one client knows, by how many words each one takes.
struct Grammar {
    switches: &'static [&'static str],
    scalars: &'static [&'static str],
    lists: &'static [&'static str],
}

const CLAUDE: Grammar = Grammar {
    switches: &[
        "--print",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--no-chrome",
        "--disable-slash-commands",
        "--dangerously-skip-permissions",
    ],
    scalars: &[
        "--model",
        "--effort",
        "--output-format",
        "--permission-mode",
    ],
    lists: &["--disallowedTools", "--mcp-config"],
};
const CODEX: Grammar = Grammar {
    switches: &["--ephemeral", "--skip-git-repo-check", "--yolo"],
    scalars: &["--model", "--config", "--sandbox"],
    lists: &[],
};
const ALIASES: [(&str, &str); 6] = [
    ("-p", "--print"),
    ("-m", "--model"),
    ("-c", "--config"),
    ("-s", "--sandbox"),
    ("--disallowed-tools", "--disallowedTools"),
    ("--dangerously-bypass-approvals-and-sandbox", "--yolo"),
];

/// An argument list as its client reads it, whatever the order of the options.
#[derive(Debug, PartialEq, Eq)]
struct Asked {
    switches: Vec<String>,
    values: Vec<(String, String)>,
    operands: Vec<String>,
}

/// A TOML string without the one matching pair of quotes around the whole of it. Any other quote
/// stays, so that a broken value never equals the value it resembles.
fn unquoted(value: &str) -> &str {
    let inside = |quote: char| {
        let inner = value.strip_prefix(quote)?.strip_suffix(quote)?;
        (!inner.contains(quote)).then_some(inner)
    };
    inside('"').or_else(|| inside('\'')).unwrap_or(value)
}

/// One option value without its spelling freedom: list order, JSON spacing, TOML quotes.
fn settled(name: &str, value: &str) -> String {
    match name {
        "--disallowedTools" => {
            let mut tools: Vec<&str> = value.split([',', ' ']).collect();
            tools.retain(|tool| !tool.is_empty());
            tools.sort_unstable();
            tools.join(",")
        }
        "--mcp-config" => json::parse(value)
            .unwrap_or_else(|why| panic!("`{value}` is not JSON: {why:?}"))
            .render(),
        "--config" => match value.split_once('=') {
            Some((key, set)) => format!("{key}={}", unquoted(set)),
            None => value.to_owned(),
        },
        _ => value.to_owned(),
    }
}

/// Read arguments by the option grammar of the client itself.
///
/// A list option takes every word up to the next option. One at the very end would therefore take a
/// prompt that follows, and an option written twice is counted twice.
fn asked(grammar: &Grammar, args: &[String]) -> Asked {
    let mut read = want(&[], &[], &[]);
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        index += 1;
        let (written, joined) = match arg.split_once('=') {
            Some((name, value)) if arg.starts_with("--") => (name, Some(value)),
            _ => (arg, None),
        };
        let alias = ALIASES.iter().find(|(short, _)| *short == written);
        let name = alias.map_or(written, |(_, long)| *long);
        let mut taken: Vec<&str> = joined.into_iter().collect();
        if grammar.switches.contains(&name) {
            assert!(taken.is_empty(), "`{name}` takes no value: {args:?}");
            read.switches.push(name.to_owned());
        } else if grammar.scalars.contains(&name) {
            if taken.is_empty() {
                assert!(index < args.len(), "`{name}` has no value: {args:?}");
                taken.push(&args[index]);
                index += 1;
            }
            read.values.push((name.to_owned(), settled(name, taken[0])));
        } else if grammar.lists.contains(&name) {
            if taken.is_empty() {
                while index < args.len() && !args[index].starts_with('-') {
                    taken.push(&args[index]);
                    index += 1;
                }
                assert!(!taken.is_empty(), "`{name}` has no value: {args:?}");
                assert!(index < args.len(), "`{name}` takes the prompt: {args:?}");
            }
            let list = taken.join(if name == "--mcp-config" { "\n" } else { "," });
            read.values.push((name.to_owned(), settled(name, &list)));
        } else {
            let operand = arg == "-" || !arg.starts_with('-');
            assert!(operand, "`{arg}` was not asked for: {args:?}");
            read.operands.push(arg.to_owned());
        }
    }
    read.switches.sort();
    read.values.sort();
    read
}

fn want(switches: &[&str], values: &[(&str, &str)], operands: &[&str]) -> Asked {
    let own = |list: &[&str]| list.iter().map(|item| (*item).to_owned()).collect();
    let mut wanted = Asked {
        switches: own(switches),
        values: values
            .iter()
            .map(|(name, value)| ((*name).to_owned(), settled(name, value)))
            .collect(),
        operands: own(operands),
    };
    wanted.switches.sort();
    wanted.values.sort();
    wanted
}

fn cells(env: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut cells: Vec<(String, String)> = env
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    cells.sort();
    cells
}

fn sorted(mut env: Vec<(String, String)>) -> Vec<(String, String)> {
    env.sort();
    env
}

/// What a word must start, written from the contract.
struct Expected<'a> {
    tool: ToolKind,
    program: &'a str,
    env: &'a [(&'a str, &'a str)],
    switches: &'a [&'a str],
    values: &'a [(&'a str, &'a str)],
    /// Switches that a limit adds to the unattended plan alone.
    printed: &'a [&'a str],
}

fn claude<'a>(env: &'a [(&'a str, &'a str)], values: &'a [(&'a str, &'a str)]) -> Expected<'a> {
    Expected {
        tool: ToolKind::Claude,
        program: "claude",
        env,
        switches: NOTHING,
        values,
        printed: NOTHING,
    }
}

fn codex<'a>(env: &'a [(&'a str, &'a str)], values: &'a [(&'a str, &'a str)]) -> Expected<'a> {
    Expected {
        tool: ToolKind::Codex,
        program: "codex",
        ..claude(env, values)
    }
}

impl Expected<'_> {
    fn grammar(&self) -> &'static Grammar {
        if self.tool == ToolKind::Codex {
            &CODEX
        } else {
            &CLAUDE
        }
    }

    /// An explicit effort option of Claude is the one request an inherited variable outranks.
    fn unset(&self) -> &'static [&'static str] {
        let effort = self.values.iter().any(|(name, _)| *name == "--effort");
        if effort { OVERRIDE } else { NOTHING }
    }

    fn check_pane(&self, rig: &Rig, word: &str, seat: &Seat) {
        assert_eq!(seat.tool(), self.tool, "`{word}`");
        assert_eq!(seat.unset_env(), self.unset(), "`{word}`");
        let start = pane(rig, seat.interactive().as_str());
        assert_eq!(start.program, self.program, "`{word}` in a pane");
        assert_eq!(
            sorted(start.env),
            cells(self.env),
            "`{word}` in a pane: environment"
        );
        assert_eq!(
            asked(self.grammar(), &start.args),
            want(self.switches, self.values, &[]),
            "`{word}` in a pane"
        );
    }

    fn check_job(&self, word: &str, plan: &HeadlessPlan) {
        assert_eq!(plan.program, self.program, "`{word}` unattended");
        assert_eq!(
            sorted(plan.env.clone()),
            cells(self.env),
            "`{word}` unattended: environment"
        );
        assert_eq!(plan.unset_env, self.unset(), "`{word}` unattended");
        let mut switches = self.switches.to_vec();
        let mut values = self.values.to_vec();
        let wanted = if self.tool == ToolKind::Codex {
            assert!(matches!(plan.output, Output::LastMessage), "`{word}`");
            // The options of the unattended run belong to the subcommand, so it comes first.
            let first = plan.args.first().map(String::as_str);
            assert_eq!(first, Some("exec"), "`{word}`: {:?}", plan.args);
            switches.extend(["--ephemeral", "--skip-git-repo-check"]);
            want(&switches, &values, &["exec", "-"])
        } else {
            assert!(matches!(plan.output, Output::ClaudeJson), "`{word}`");
            switches.extend(["--print", "--no-session-persistence"]);
            switches.extend(self.printed);
            values.push(("--output-format", "json"));
            want(&switches, &values, &[])
        };
        assert_eq!(
            asked(self.grammar(), &plan.args),
            wanted,
            "`{word}` unattended"
        );
    }

    fn check(&self, rig: &Rig, word: &str) {
        let seat = rig.seat(word);
        self.check_pane(rig, word, &seat);
        self.check_job(word, &job(&seat));
    }
}

/// The environment of the child in the order the contract gives the runner: the caller's variables,
/// less the foreign account and the outranking ones, then the cells of the plan.
fn child(seat: &Seat, caller: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = cells(caller).into_iter().collect();
    let variable = if seat.tool() == ToolKind::Codex {
        "CODEX_HOME"
    } else {
        "CLAUDE_CONFIG_DIR"
    };
    let inherited = env.get(variable).map(PathBuf::from);
    if let Some(name) = seat.inherited_account_to_clear(inherited.as_deref()) {
        env.remove(name);
    }
    let plan = job(seat);
    for name in plan.unset_env {
        env.remove(*name);
    }
    env.extend(plan.env);
    env
}

/// A refusal without the parts the caller wrote: an echo explains nothing.
fn diagnosis(word: &str, why: &str) -> String {
    let mut said = why.replace(word, "");
    for part in word.split([':', '+', '=', '@']) {
        if part.len() > 2 {
            said = said.replace(part, "");
        }
    }
    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every whole id or option a text names, so that `claude-fable-5` is not found inside
/// `claude-fable-5-1`, nor `-a` inside another word.
fn ids(text: &str) -> Vec<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        .map(|id| id.trim_matches('.'))
        .collect()
}

// Controls: green on the scaffold, they prove the inputs and the readers of the cells below.

#[test]
fn todays_readers_accept_the_operator_file() {
    let rig = Rig::new("readers");
    let read = identity(&rig, OPERATOR);
    let home = rig.home();
    for (label, tool) in [
        ("cc-work", ToolKind::Claude),
        ("cc-lab", ToolKind::Claude),
        ("cc-bare", ToolKind::Claude),
        ("cx-main", ToolKind::Codex),
        ("cx-lab", ToolKind::Codex),
        ("gk-main", ToolKind::Grok),
        ("odd-one", ToolKind::Unknown),
    ] {
        assert_eq!(
            read.client(label).map(|row| row.tool),
            Some(tool),
            "{label}"
        );
        let command = read.client_command(label, Some(&home));
        assert!(matches!(command, Ok(Some(_))), "{label}: {command:?}");
    }
    for word in [
        "opus-high",
        "sol-high",
        "haiku-low",
        "luna-low",
        "sonnet-plain",
        "opus-ambient",
        "grok-seat",
        "sol-high@cx-lab",
    ] {
        pane(&rig, today(&rig, OPERATOR, word).as_str());
    }
    let start = pane(&rig, today(&rig, OPERATOR, "opus-high@cc-lab").as_str());
    assert_eq!(start.program, "/opt/ai tools/claude");
    assert_eq!(start.env, cells(&[("CLAUDE_CONFIG_DIR", LAB)]));

    let approved = pairs::parse_in(&rig.global(), OPERATOR);
    assert_eq!(approved.judge("opus-high", "cc-lab"), Verdict::Approved);
    assert_eq!(approved.judge("haiku-low", "cx-main"), Verdict::Approved);
    assert_ne!(approved.judge("opus-high", "cc-bare"), Verdict::Approved);

    identity(&rig, &with_profiles(OPERATOR, SHADOW));
    let twice = changed(
        OPERATOR,
        "cc-bare = claude\n",
        "cc-bare = claude\ncc-bare = codex\n",
    );
    assert!(config::parse_identity_in(&rig.global(), &twice).is_err());
}

#[test]
fn the_shipped_catalog_holds_the_rows_these_cells_name() {
    for (namespace, id, taken, refused) in [
        (
            "anthropic",
            "claude-opus-5-6",
            &["low", "high"][..],
            &["minimal", "ultra", "none"][..],
        ),
        ("anthropic", "claude-opus-5", &["low"], NOTHING),
        ("anthropic", "claude-opus-4-6", &["max"], &["xhigh"]),
        ("anthropic", "claude-haiku-4-5", NOTHING, &["low", "high"]),
        ("anthropic", "claude-haiku-5-5", &["low"], NOTHING),
        ("anthropic", "claude-sonnet-4-6", NOTHING, NOTHING),
        ("anthropic", "claude-sonnet-5-6", NOTHING, NOTHING),
        ("anthropic", "claude-fable-5", NOTHING, NOTHING),
        ("anthropic", "claude-fable-5-1", NOTHING, NOTHING),
        ("anthropic", "claude-fable-5-2", NOTHING, NOTHING),
        (
            "openai",
            "gpt-6.2-sol",
            &["high", "max"],
            &["minimal", "ultra"],
        ),
        ("openai", "gpt-6-sol", &["none", "low"], NOTHING),
        ("openai", "gpt-6-luna", &["low"], NOTHING),
        ("openai", "gpt-6-luna-healthcare", NOTHING, NOTHING),
        ("openai", "gpt-6-astra", NOTHING, NOTHING),
        ("openai", "gpt-6-astra-healthcare", NOTHING, NOTHING),
        ("openai", "gpt-5.5", &["xhigh"], &["max"]),
        ("openai", "gpt-5.3-codex", NOTHING, NOTHING),
        ("xai", "grok-4.7", NOTHING, NOTHING),
    ] {
        let Join::One(row) = catalog::join(Request::Provider { namespace, id }) else {
            panic!("the catalog has no single row for {id}");
        };
        assert!(
            taken.iter().all(|level| row.efforts.contains(level)),
            "{id}"
        );
        assert!(
            !refused.iter().any(|level| row.efforts.contains(level)),
            "{id}"
        );
    }
}

#[test]
fn a_pair_beside_a_second_store_is_approved_and_has_no_proof() {
    let rig = Rig::new("proof");
    let home = rig.home();
    let pair = |text: &str| {
        let approved = pairs::parse_in(&rig.global(), text);
        assert_eq!(approved.judge("bare-opus", "cc-own"), Verdict::Approved);
        identity(&rig, text).command_with_client("bare-opus", "cc-own", Some(&home))
    };
    let proven = pair(&with_bare_pair(""));
    let same = matches!(&proven, Ok(found) if found.original_binary == "claude");
    assert!(same, "{proven:?}");
    let conflict = pair(&with_bare_pair(SECOND_STORE));
    let refused = matches!(
        &conflict,
        Err(OverrideError::Refused(
            ConfigError::ClientEnvConflict { .. }
        ))
    );
    assert!(refused, "{conflict:?}");
}

#[test]
fn the_readers_of_this_suite_see_a_damaged_spelling() {
    for (raw, open) in [
        ("mcp__*", true),
        ("\"\"mcp__*", true),
        ("'Skill,'mcp__*", true),
        ("'mcp__'*", true),
        ("'mcp__*'", false),
        ("\"Skill,mcp__*\"", false),
        ("mcp__\\*", false),
    ] {
        assert_eq!(open_glob(raw), open, "{raw}");
    }
    let low = "model_reasoning_effort=low";
    for spelled in [
        low,
        "model_reasoning_effort=\"low\"",
        "model_reasoning_effort='low'",
    ] {
        assert_eq!(settled("--config", spelled), low);
    }
    for damaged in [
        "model_reasoning_effort=lo\"w",
        "model_reasoning_effort=\"low",
        "model_reasoning_effort=\"low'",
        "model_reasoning_effort=\"lo\"w\"",
        "\"model_reasoning_effort=low\"",
    ] {
        assert_ne!(settled("--config", damaged), low, "{damaged}");
    }
}

// The word.

#[test]
fn a_composed_word_is_told_from_a_profile_by_its_syntax_alone() {
    for (word, composed) in [
        ("opus-high", false),
        ("opus-high@cc-lab", false),
        ("nobody", false),
        ("cc-work:claude-opus-5-6", true),
        ("cc-work:claude-opus-5-6:high", true),
        ("cc-work:claude-opus-5-6:high+mcp=none+skill=none", true),
        (
            "cc-work:claude-opus-5-6+mcp=github+mcp=linear+skill=review",
            true,
        ),
        ("nowhere:no-such-model", true),
    ] {
        let read = request(word);
        assert_eq!(read.as_str(), word);
        assert_eq!(read.is_composed(), composed, "`{word}`");
        assert_eq!(read.clone(), read);
    }
    assert_ne!(request("opus-high"), request("cc-work:claude-opus-5-6"));
}

#[test]
fn a_malformed_word_is_refused_by_the_parser_and_the_resolver() {
    let rig = Rig::new("malformed");
    for word in [
        "cc-work:opus-5-6:high+mcp=none",
        "opus-high",
        "opus-high@cc-lab",
    ] {
        request(word);
        rig.seat(word);
    }
    for word in [
        "",
        " ",
        ":",
        "cc-work:",
        ":opus-5-6",
        "cc-work::high",
        "cc-work:opus-5-6:",
        "cc-work:opus-5-6:high:max",
        "cc-work:opus-5-6+",
        "cc-work:opus-5-6+mcp",
        "cc-work:opus-5-6+mcp=",
        "cc-work:opus-5-6+=none",
        "cc-work:opus-5-6++mcp=none",
        "cc-work:opus-5-6+tools=none",
        "cc-work:opus-5-6+MCP=none",
        "cc-work:opus-5-6+mcp=none+mcp=github",
        "cc-work:opus-5-6+skill=review+skill=none",
        "cc-work:opus-5-6+mcp=none+mcp=none",
        "cc-work:opus-5-6+mcp=github+mcp=github",
        "cc-work:opus-5-6+mcp=github,linear",
        "cc-work:opus-5-6+mcp=../github",
        "cc-work:opus-5-6+mcp=none:high",
        "cc-work:opus-5-6,cx-main:6.2-sol",
        "cc-work:opus-5-6 --yolo",
        "cc-work:--yolo",
        "cc-work:-opus-5-6",
        "cc-work:.opus",
        "cc-work:_opus",
        "cc-work:opus[1m]",
        "cc-work:opus/5-6",
        "cc-work:/opt/model",
        "cc-work:$HOME",
        "cc-work:$(id)",
        "cc-work:`id`",
        "cc-work:opus-5-6;id",
        "cc-work:opus-5-6|id",
        "cc-work:opus-5-6&id",
        "cc-work:opus-*",
        "cc-work:'opus-5-6'",
        "cc-work:\"opus-5-6\"",
        " cc-work:opus-5-6",
        "cc-work:opus-5-6\n",
        "cc-work:opus-5-6\0",
        "cc-work:opus-5-6:\u{e9}lev\u{e9}",
        "cc-work\u{ff1a}opus-5-6",
        "/opt/bin/claude:opus-5-6",
        "cc-work@cc-lab:opus-5-6",
        "opus-high@cc-lab:high",
        "opus-high+mcp=none",
        "opus-high@cc-lab+mcp=none",
        "opus-high@",
        "@cc-lab",
        "opus-high@cc-lab@cc-bare",
        "opus high",
        "opus/high",
    ] {
        assert!(SeatRequest::parse(word).is_err(), "{word:?} must not parse");
        assert!(rig.resolve(word).is_err(), "{word:?} must not resolve");
    }
}

#[test]
fn a_word_and_its_parts_have_a_longest_form() {
    let of = |count: usize| "a".repeat(count);
    let word = |bytes: usize| format!("cc-work:{}", of(bytes - "cc-work:".len()));
    for (longest, too_long) in [
        (word(256), word(257)),
        (format!("{}:opus", of(64)), format!("{}:opus", of(65))),
        (
            format!("cc-work:opus+mcp={}", of(32)),
            format!("cc-work:opus+mcp={}", of(65)),
        ),
        (
            format!("cc-work:opus+skill={}", of(32)),
            format!("cc-work:opus+skill={}", of(65)),
        ),
    ] {
        request(&longest);
        assert!(SeatRequest::parse(&too_long).is_err(), "{too_long}");
    }
    request("c:5");
}

// Who may compose, and from which file.

#[test]
fn a_composed_seat_needs_the_switch_and_a_profile_does_not() {
    let rig = Rig::new("switch");
    rig.seat("cc-work:opus-5-6");
    rig.decoys(OPERATOR);
    for (case, text) in [
        ("off", changed(OPERATOR, "compose = on", "compose = off")),
        (
            "commented",
            changed(OPERATOR, "compose = on", "# compose = on"),
        ),
        ("another", changed(OPERATOR, "compose = on", "fleet = on")),
        (
            "absent",
            changed(OPERATOR, "[features]\ncompose = on\n", ""),
        ),
    ] {
        rig.write(&text);
        for word in [
            "cc-work:opus-5-6",
            "cc-bare:opus-5-6",
            "cx-main:6.2-sol:high",
        ] {
            let why = rig.refused(word);
            assert!(why.contains(SWITCH), "{case}: `{word}`: {why}");
        }
        for word in ["opus-high", "opus-high@cc-lab", "sol-high", "luna-low"] {
            let seat = rig.seat(word);
            assert_eq!(seat.interactive(), &today(&rig, &text, word), "{case}");
        }
    }
    rig.write(OPERATOR);
    rig.seat("cc-work:opus-5-6");
}

#[test]
fn only_the_named_file_defines_clients_profiles_and_pairs() {
    let rig = Rig::new("scope");
    rig.seat("cc-work:opus-5-6");
    let clients = "cc-bare = claude\ncc-near = claude\n";
    let local = changed(OPERATOR, "cc-bare = claude\n", clients);
    let local = with_pair(&local, "sonnet-plain = cc-bare");
    let local = with_profiles(&local, "near = claude --model claude-opus-5-6");
    rig.decoys(&local);
    for word in ["cc-near:opus-5-6", "near", "sonnet-plain@cc-bare"] {
        rig.refused(word);
    }
    rig.write(&local);
    for word in ["cc-near:opus-5-6", "near", "sonnet-plain@cc-bare"] {
        rig.seat(word);
    }
}

#[test]
fn a_separate_account_needs_a_grant_of_its_own() {
    let rig = Rig::new("grant");
    let plain = with_own_client();
    let direct = "own-opus = cc-own --model claude-opus-5-6";
    let granted = [
        with_profiles(&plain, direct),
        with_pair(&plain, "sonnet-plain = cc-own"),
        with_bare_pair(""),
    ];
    let account = rig.account("claude own");
    let env = [("CLAUDE_CONFIG_DIR", account.as_str())];
    for text in &granted {
        rig.write(text);
        claude(&env, &[("--model", "claude-opus-5-6")]).check(&rig, "cc-own:opus-5-6");
    }
    for text in &granted {
        rig.decoys(text);
        for (case, text) in [
            ("no row", plain.clone()),
            ("a comment", with_profiles(&plain, &format!("# {direct}"))),
            (
                "two commands",
                with_profiles(&plain, &format!("{direct} && id")),
            ),
            (
                "a mention",
                with_profiles(&plain, "seen = claude --add-dir cc-own"),
            ),
            (
                "a namesake",
                with_profiles(&plain, "path = /opt/cc-own --model opus"),
            ),
            ("an open list", with_pair(&plain, "sonnet-plain = cc-own,")),
            (
                "two pair rows",
                with_pair(&plain, "sonnet-plain = cc-own\nsonnet-plain = cc-own"),
            ),
            ("no such profile", with_pair(&plain, "nobody = cc-own")),
            ("another harness", with_pair(&plain, "luna-low = cc-own")),
            ("a second store", with_bare_pair(SECOND_STORE)),
        ] {
            rig.write(&text);
            rig.seat("cc-bare:opus-5-6");
            let why = rig.refused("cc-own:opus-5-6");
            assert!(why.contains("cc-own"), "{case}: {why}");
            let line = why.contains("[client_pairs]") || why.contains("[profiles]");
            assert!(line, "{case} must name the line that grants it: {why}");
        }
    }
}

#[test]
fn an_account_under_home_needs_an_absolute_home() {
    let rig = Rig::new("home");
    rig.seat("cc-work:opus-5-6");
    for home in [None, Some(Path::new("relative/home"))] {
        for word in ["cc-work:opus-5-6", "opus-high"] {
            let found = compose::resolve(word, &rig.global(), home);
            assert!(found.is_err(), "`{word}` under {home:?}");
        }
    }
    let bare = compose::resolve("cc-bare:opus-5-6", &rig.global(), None);
    assert!(bare.is_ok(), "the default store needs no home");
}

#[test]
fn a_client_without_an_adapter_never_becomes_a_composed_seat() {
    let rig = Rig::new("adapter");
    rig.seat("cc-work:opus-5-6");
    for word in [
        "gk-main:grok-4.7",
        "odd-one:some-model",
        "nowhere:opus-5-6",
        "opus-high:opus-5-6",
        "claude:opus-5-6",
    ] {
        rig.refused(word);
    }
    let seat = rig.seat("grok-seat");
    assert_eq!(seat.tool(), ToolKind::Grok);
    assert_eq!(seat.interactive(), &today(&rig, OPERATOR, "grok-seat"));
    // Its profile does run unattended since the slice with four providers.
    job(&seat);
}

#[test]
fn a_profile_row_cannot_stand_in_for_a_composed_word() {
    let rig = Rig::new("shadow");
    rig.write(&with_profiles(OPERATOR, SHADOW));
    let account = rig.account("claude work");
    let env = [("CLAUDE_CONFIG_DIR", account.as_str())];
    let expected = claude(&env, &[("--model", "claude-opus-5-6")]);
    expected.check(&rig, "cc-work:claude-opus-5-6");
    expected.check(&rig, "cc-work:opus-5-6");
}

#[test]
fn a_damaged_config_never_becomes_a_seat() {
    let rig = Rig::new("damaged");
    rig.seat("cc-work:opus-5-6");
    let nothing = |case: &str| {
        for word in ["cc-work:opus-5-6", "opus-high"] {
            assert!(rig.resolve(word).is_err(), "{case}: `{word}`");
        }
    };
    let twice = "cc-bare = claude\ncc-bare = codex\n";
    rig.write(&changed(OPERATOR, "cc-bare = claude\n", twice));
    nothing("two rows for one client");
    fs::write(rig.global(), [OPERATOR.as_bytes(), b"# \xff\n"].concat()).unwrap();
    nothing("bytes that are no text");
    fs::remove_file(rig.global()).unwrap();
    nothing("no file");
    make(&rig.global());
    nothing("a folder");
}

// The model and the effort.

#[test]
fn a_model_is_found_by_full_id_then_short_id_then_unique_prefix() {
    let rig = Rig::new("models");
    for (client, written, full) in [
        ("cc-work", "claude-opus-5-6", "claude-opus-5-6"),
        ("cc-work", "opus-5-6", "claude-opus-5-6"),
        ("cc-work", "opus-5", "claude-opus-5"),
        ("cc-work", "sonnet-4", "claude-sonnet-4-6"),
        ("cx-main", "gpt-6.2-sol", "gpt-6.2-sol"),
        ("cx-main", "6.2-sol", "gpt-6.2-sol"),
        ("cx-main", "6-astra", "gpt-6-astra"),
        ("cx-main", "5.3", "gpt-5.3-codex"),
    ] {
        let word = format!("{client}:{written}");
        let seat = rig.seat(&word);
        assert_eq!(seat.model(), Some(full), "`{word}`");
        assert_eq!(seat.word(), format!("{client}:{full}"), "`{word}`");
    }
    for word in [
        "cc-work:claude",
        "cc-work:sonne",
        "cc-work:opus-5-",
        "cc-work:haiku-4-5-2025",
        "cc-work:Opus-5-6",
        "cc-work:gpt-6.2-sol",
        "cc-work:6.2-sol",
        "cx-main:gpt",
        "cx-main:4",
        "cx-main:6.2-so",
        "cx-main:claude-opus-5-6",
        "cx-main:opus-5-6",
    ] {
        rig.refused(word);
    }
}

#[test]
fn an_ambiguous_model_lists_its_candidates_and_no_other() {
    let rig = Rig::new("ambiguous");
    for (word, clear, listed, other) in [
        (
            "cc-work:fable",
            "cc-work:fable-5-1",
            &["claude-fable-5", "claude-fable-5-1", "claude-fable-5-2"][..],
            &["claude-opus-5", "claude-opus-5-6"][..],
        ),
        (
            "cx-main:6",
            "cx-main:6-sol",
            &[
                "gpt-6-astra",
                "gpt-6-astra-healthcare",
                "gpt-6-luna",
                "gpt-6-luna-healthcare",
                "gpt-6-sol",
            ],
            &["gpt-6.1-sol", "gpt-6.2-sol", "gpt-6.3-astra"],
        ),
    ] {
        rig.seat(clear);
        let why = rig.refused(word);
        let named = ids(&why);
        for id in listed {
            assert!(named.contains(id), "`{word}` must list {id}: {why}");
        }
        for id in other {
            assert!(!named.contains(id), "`{word}` must not list {id}: {why}");
        }
    }
}

/// Kills: a refusal without the known names, one with the names of another client, and a name in it
/// that ae itself refuses.
#[test]
fn an_unknown_model_lists_the_names_that_are_near_or_all() {
    let rig = Rig::new("unknown");
    for (client, typed, prefix, listed, other) in [
        (
            "cx-main",
            "sol",
            "gpt-",
            &["gpt-6-sol", "gpt-6.1-sol", "gpt-6.2-sol"][..],
            &["gpt-6-luna", "gpt-6.3-astra"][..],
        ),
        (
            "cx-main",
            "zebra-9",
            "gpt-",
            &["gpt-5.5", "gpt-6-luna", "gpt-6.2-sol", "gpt-6.3-astra"],
            &["claude-opus-5-6", "text-embedding-3-large"],
        ),
        (
            "cc-work",
            "5-6",
            "claude-",
            &["claude-opus-5-6", "claude-sonnet-5-6"],
            &["claude-opus-5", "claude-haiku-5-5"],
        ),
    ] {
        let word = format!("{client}:{typed}:low");
        let why = rig.refused(&word);
        assert!(why.contains("unknown model"), "`{word}`: {why}");
        let named = ids(&why);
        for id in listed {
            assert!(named.contains(id), "`{word}` must list {id}: {why}");
        }
        for id in other {
            assert!(!named.contains(id), "`{word}` must not list {id}: {why}");
        }
        for id in named.iter().filter(|id| id.starts_with(prefix)) {
            rig.seat(&format!("{client}:{id}"));
        }
    }
}

#[test]
fn an_effort_must_suit_the_client_and_the_model() {
    let rig = Rig::new("efforts");
    for (seat, effort) in [
        ("cc-work:opus-5-6", "low"),
        ("cc-work:opus-4-6", "max"),
        ("cx-main:6.2-sol", "max"),
        ("cx-main:6-sol", "low"),
        ("cx-main:5.5", "xhigh"),
    ] {
        let word = format!("{seat}:{effort}");
        let found = rig.seat(&word);
        assert_eq!(found.effort(), Some(effort), "`{word}`");
        let level = launch_cmd::effort_flag(found.interactive().as_str(), found.tool());
        assert_eq!(level.map(Level::word), Ok(effort), "`{word}`");
        assert_eq!(rig.seat(seat).effort(), None, "`{seat}` asks for no effort");
    }
    assert_eq!(rig.seat("cc-work:haiku-4-5").effort(), None);
    for word in [
        "cc-work:opus-4-6:xhigh",
        "cc-work:haiku-4-5:high",
        "cc-work:opus-5-6:minimal",
        "cc-work:opus-5-6:ultra",
        "cc-work:opus-5-6:none",
        "cc-work:opus-5-6:HIGH",
        "cc-work:opus-5-6:turbo",
        "cx-main:6.2-sol:minimal",
        "cx-main:6.2-sol:ultra",
        "cx-main:6-sol:none",
        "cx-main:5.5:max",
    ] {
        rig.refused(word);
    }
}

#[test]
fn a_seat_reports_its_facts_and_its_word_resolves_to_itself() {
    let rig = Rig::new("facts");
    for (word, canonical, client, model, effort) in [
        (
            "cc-work:opus-5-6:high+skill=none+mcp=none",
            "cc-work:claude-opus-5-6:high+mcp=none+skill=none",
            "cc-work",
            "claude-opus-5-6",
            Some("high"),
        ),
        (
            "cx-lab:6.2-sol",
            "cx-lab:gpt-6.2-sol",
            "cx-lab",
            "gpt-6.2-sol",
            None,
        ),
    ] {
        let seat = rig.seat(word);
        assert!(seat.is_composed(), "`{word}`");
        assert_eq!(seat.word(), canonical);
        assert_eq!(seat.client(), Some(client), "`{word}`");
        assert_eq!(seat.interactive().client_label(), Some(client), "`{word}`");
        assert_eq!(seat.model(), Some(model), "`{word}`");
        assert_eq!(seat.effort(), effort, "`{word}`");
        assert!(request(canonical).is_composed(), "`{canonical}`");
        let again = rig.seat(canonical);
        assert_eq!(again.word(), canonical);
        assert_eq!(again.interactive(), seat.interactive(), "`{canonical}`");
    }
}

// The two plans of a composed seat.

#[test]
fn both_plans_carry_exactly_the_request() {
    let rig = Rig::new("plans");
    let account = rig.account("claude work");
    let env = [("CLAUDE_CONFIG_DIR", account.as_str())];
    let values = [("--model", "claude-opus-5-6"), ("--effort", "high")];
    claude(&env, &values).check(&rig, "cc-work:opus-5-6:high");
    claude(&[], &[("--model", "claude-haiku-5-5"), ("--effort", "low")])
        .check(&rig, "cc-bare:haiku-5-5:low");
    let lab = [("CLAUDE_CONFIG_DIR", LAB)];
    Expected {
        program: "/opt/ai tools/claude",
        ..claude(&lab, &[("--model", "claude-opus-5-6")])
    }
    .check(&rig, "cc-lab:opus-5-6");

    let account = rig.account("codex main");
    let env = [("CODEX_HOME", account.as_str())];
    let values = [
        ("--model", "gpt-6.2-sol"),
        ("--config", "model_reasoning_effort=high"),
    ];
    codex(&env, &values).check(&rig, "cx-main:6.2-sol:high");
    Expected {
        program: "/opt/ai tools/codex",
        ..codex(&[], &[("--model", "gpt-6.2-sol")])
    }
    .check(&rig, "cx-lab:6.2-sol");
}

#[test]
fn an_absent_category_inherits_and_none_switches_it_off() {
    let rig = Rig::new("limits");
    let account = rig.account("claude work");
    let inherit = [("CLAUDE_CONFIG_DIR", account.as_str())];
    let quiet = [inherit[0], QUIET[0], QUIET[1]];
    let model = ("--model", "claude-opus-5-6");
    let servers = ("--mcp-config", NO_SERVERS);
    let strict = ["--strict-mcp-config", "--no-chrome"];
    let typed = ["--disable-slash-commands"];

    claude(&inherit, &[model]).check(&rig, "cc-work:opus-5-6");
    Expected {
        switches: &strict,
        ..claude(&quiet, &[model, servers, ("--disallowedTools", "mcp__*")])
    }
    .check(&rig, "cc-work:opus-5-6+mcp=none");
    Expected {
        printed: &typed,
        ..claude(&inherit, &[model, ("--disallowedTools", "Skill,Workflow")])
    }
    .check(&rig, "cc-work:opus-5-6+skill=none");
    let values = [
        model,
        servers,
        ("--disallowedTools", "Skill,Workflow,mcp__*"),
    ];
    let both = Expected {
        switches: &strict,
        printed: &typed,
        ..claude(&quiet, &values)
    };
    both.check(&rig, "cc-work:opus-5-6+mcp=none+skill=none");
    both.check(&rig, "cc-work:opus-5-6+skill=none+mcp=none");
}

#[test]
fn a_limit_without_an_adapter_is_refused_by_category_and_client() {
    let rig = Rig::new("unsupported");
    rig.seat("cc-work:opus-5-6+mcp=none+skill=none");
    rig.seat("cx-main:6.2-sol");
    for (word, category, label, harness) in [
        ("cc-work:opus-5-6+mcp=github", "mcp", "cc-work", "claude"),
        (
            "cc-work:opus-5-6+skill=review",
            "skill",
            "cc-work",
            "claude",
        ),
        (
            "cc-work:opus-5-6+mcp=none+skill=review",
            "skill",
            "cc-work",
            "claude",
        ),
        (
            "cc-work:opus-5-6+mcp=github+skill=none",
            "mcp",
            "cc-work",
            "claude",
        ),
        ("cx-main:6.2-sol+mcp=none", "mcp", "cx-main", "codex"),
        ("cx-main:6.2-sol+skill=none", "skill", "cx-main", "codex"),
        ("cx-main:6.2-sol+mcp=github", "mcp", "cx-main", "codex"),
        ("cx-main:6.2-sol+skill=review", "skill", "cx-main", "codex"),
    ] {
        let why = rig.refused(word);
        let said = why.replace(word, "").to_lowercase();
        assert!(said.contains(category), "`{word}`: {why}");
        assert!(
            said.contains(label) || said.contains(harness),
            "`{word}`: {why}"
        );
    }
}

// Profiles and pairs.

#[test]
fn a_profile_and_an_approved_pair_keep_the_command_of_today() {
    let rig = Rig::new("today");
    let off = changed(OPERATOR, "compose = on", "compose = off");
    for text in [OPERATOR, off.as_str()] {
        rig.write(text);
        for word in [
            "opus-high",
            "sol-high",
            "haiku-low",
            "luna-low",
            "sonnet-plain",
            "opus-ambient",
            "opus-high@cc-lab",
            "sol-high@cx-lab",
        ] {
            let seat = rig.seat(word);
            assert!(!seat.is_composed(), "`{word}`");
            assert_eq!(seat.word(), word);
            assert_eq!(seat.interactive(), &today(&rig, text, word), "`{word}`");
        }
        for (word, model, effort) in [
            ("opus-high@cc-lab", "claude-opus-5-6", Some("high")),
            ("sol-high", "gpt-6.2-sol", Some("high")),
            ("sonnet-plain", "claude-sonnet-5-6", None),
        ] {
            let seat = rig.seat(word);
            assert_eq!(seat.model(), Some(model), "`{word}`");
            assert_eq!(seat.effort(), effort, "`{word}`");
        }
        assert_eq!(rig.seat("opus-high@cc-lab").client(), Some("cc-lab"));
        for word in [
            "nobody",
            "nobody@cc-lab",
            "opus-high@nowhere",
            "opus-high@cc-bare",
            "haiku-low@cx-main",
        ] {
            rig.refused(word);
        }
    }
    rig.write(&changed(
        OPERATOR,
        "opus-high = cc-lab",
        "opus-high = cc-lab,",
    ));
    rig.seat("opus-high");
    rig.refused("opus-high@cc-lab");
}

#[test]
fn a_plain_preset_runs_unattended_while_compose_is_off() {
    let rig = Rig::new("presets");
    rig.write(&changed(OPERATOR, "compose = on", "compose = off"));
    let (office, main) = (rig.account("claude work"), rig.account("codex main"));
    let office = [("CLAUDE_CONFIG_DIR", office.as_str())];
    let main = [("CODEX_HOME", main.as_str())];
    let lab = [("CLAUDE_CONFIG_DIR", LAB)];
    let opus = [("--model", "claude-opus-5-6"), ("--effort", "high")];
    let sol = [
        ("--model", "gpt-6.2-sol"),
        ("--config", "model_reasoning_effort=high"),
    ];
    claude(&[], &[("--model", "claude-haiku-5-5"), ("--effort", "low")]).check(&rig, "haiku-low");
    let luna = [
        ("--model", "gpt-6-luna"),
        ("--config", "model_reasoning_effort=low"),
    ];
    codex(&[], &luna).check(&rig, "luna-low");
    claude(&office, &opus).check(&rig, "opus-high");
    codex(&main, &sol).check(&rig, "sol-high");
    claude(&office, &[("--model", "claude-sonnet-5-6")]).check(&rig, "sonnet-plain");
    Expected {
        program: "/opt/ai tools/claude",
        ..claude(&lab, &opus)
    }
    .check(&rig, "opus-high@cc-lab");
    Expected {
        program: "/opt/ai tools/codex",
        ..codex(&[], &sol)
    }
    .check(&rig, "sol-high@cx-lab");
}

#[test]
fn a_safety_option_is_kept_or_the_plan_is_refused() {
    let rig = Rig::new("safety");
    let text = with_profiles(
        OPERATOR,
        "careful = cc-work --permission-mode plan --disallowedTools \"Bash,Write\" --model claude-opus-5-6\n\
         unasked = cc-work --dangerously-skip-permissions --model claude-opus-5-6\n\
         fenced = cx-main --sandbox read-only -m gpt-6.2-sol\n\
         unfenced = cx-main --yolo -m gpt-6.2-sol",
    );
    rig.write(&text);
    job(&rig.seat("sonnet-plain"));
    let (office, main) = (rig.account("claude work"), rig.account("codex main"));
    let office = [("CLAUDE_CONFIG_DIR", office.as_str())];
    let main = [("CODEX_HOME", main.as_str())];
    let (opus, sol) = (("--model", "claude-opus-5-6"), ("--model", "gpt-6.2-sol"));
    let careful = [
        opus,
        ("--permission-mode", "plan"),
        ("--disallowedTools", "Bash,Write"),
    ];
    for (word, options, expected) in [
        (
            "careful",
            &["--permission-mode", "--disallowedTools"][..],
            claude(&office, &careful),
        ),
        (
            "unasked",
            &["--dangerously-skip-permissions"],
            Expected {
                switches: &["--dangerously-skip-permissions"],
                ..claude(&office, &[opus])
            },
        ),
        (
            "fenced",
            &["--sandbox"],
            codex(&main, &[sol, ("--sandbox", "read-only")]),
        ),
        (
            "unfenced",
            &["--yolo"],
            Expected {
                switches: &["--yolo"],
                ..codex(&main, &[sol])
            },
        ),
    ] {
        let seat = rig.seat(word);
        assert_eq!(seat.interactive(), &today(&rig, &text, word), "`{word}`");
        match seat.headless() {
            Ok(plan) => expected.check_job(word, &plan),
            Err(why) => {
                let told = ids(&why);
                let named = options.iter().any(|option| told.contains(option));
                assert!(named, "`{word}` must name the option it refuses: {why}");
            }
        }
    }
}

#[test]
fn a_preset_that_cannot_run_unattended_keeps_its_pane() {
    let rig = Rig::new("panes");
    let text = with_profiles(
        OPERATOR,
        "chatty = cc-work --model claude-opus-5-6 \"say hello\"\n\
         carried = cc-work --continue --model claude-opus-5-6\n\
         prose = cc-work -p --output-format text --model claude-opus-5-6\n\
         keyed = ANTHROPIC_API_KEY=dummy-not-a-key claude --model claude-opus-5-6\n\
         renamed = ANTHROPIC_MODEL=claude-opus-5 claude --model claude-opus-5-6\n\
         twice = CLAUDE_CODE_EFFORT_LEVEL=high claude --model claude-opus-5-6 --effort low\n\
         asking = cx-main -m gpt-6.2-sol \"say hello\"\n\
         again = cx-main resume --last -m gpt-6.2-sol\n\
         wary = cx-main -a untrusted -m gpt-6.2-sol\n\
         chained = claude --model claude-opus-5-6 && id",
    );
    rig.write(&text);
    job(&rig.seat("opus-high"));
    job(&rig.seat("sol-high"));
    for (word, causes) in [
        ("chatty", NOTHING),
        ("carried", &["--continue"]),
        ("prose", &["--output-format"]),
        ("keyed", &["ANTHROPIC_API_KEY"]),
        ("renamed", &["ANTHROPIC_MODEL"]),
        ("twice", &[EFFORT, "--effort"]),
        ("asking", NOTHING),
        ("again", &["resume"]),
        ("wary", &["-a", "--ask-for-approval", "untrusted"]),
    ] {
        let seat = rig.seat(word);
        assert_eq!(seat.interactive(), &today(&rig, &text, word), "`{word}`");
        let why = no_job(&seat);
        let told = ids(&why);
        let named = causes.is_empty() || causes.iter().any(|cause| told.contains(cause));
        assert!(named, "`{word}` must name its cause: {why}");
        assert!(!why.contains("dummy-not-a-key"), "a value in the refusal");
    }
    let chained = rig.resolve("chained").and_then(|seat| seat.headless());
    assert!(chained.is_err(), "a second command never becomes a plan");
}

// What the child takes from its caller.

#[test]
fn an_effort_assignment_is_the_one_profile_variable_a_plan_carries() {
    let rig = Rig::new("ambient");
    let row = "work-ambient = CLAUDE_CODE_EFFORT_LEVEL=high cc-work --model claude-opus-5-6";
    let text = with_profiles(OPERATOR, row);
    rig.write(&text);
    let account = rig.account("claude work");
    let level = (EFFORT, "high");
    let caller = [(EFFORT, "low"), ("ANTHROPIC_MODEL", "claude-opus-5")];
    for (word, env) in [
        ("opus-ambient", vec![level]),
        (
            "work-ambient",
            vec![level, ("CLAUDE_CONFIG_DIR", account.as_str())],
        ),
    ] {
        let seat = rig.seat(word);
        assert_eq!(seat.interactive(), &today(&rig, &text, word), "`{word}`");
        let plan = job(&seat);
        assert_eq!(sorted(plan.env), cells(&env), "`{word}`");
        let wanted = want(
            &["--print", "--no-session-persistence"],
            &[("--model", "claude-opus-5-6"), ("--output-format", "json")],
            &[],
        );
        assert_eq!(asked(&CLAUDE, &plan.args), wanted, "`{word}`");
        assert_eq!(child(&seat, &caller)[EFFORT], "high", "`{word}`");
    }
    for (word, left) in [
        ("opus-high", None),
        ("cc-work:opus-5-6:high", None),
        ("sonnet-plain", Some("low")),
        ("cc-work:opus-5-6", Some("low")),
    ] {
        let env = child(&rig.seat(word), &caller);
        assert_eq!(env.get(EFFORT).map(String::as_str), left, "`{word}`");
        assert_eq!(env["ANTHROPIC_MODEL"], "claude-opus-5", "`{word}`");
    }
}

#[test]
fn only_a_configured_foreign_account_is_cleared() {
    let rig = Rig::new("foreign");
    let office = PathBuf::from(rig.account("claude work"));
    let main = PathBuf::from(rig.account("codex main"));
    let lab = PathBuf::from(LAB);
    let private = rig.home().join("private store");
    let (claude_default, codex_default) = (rig.home().join(".claude"), rig.home().join(".codex"));
    let (dir, codex_home) = (Some("CLAUDE_CONFIG_DIR"), Some("CODEX_HOME"));
    for (word, inherited, cleared) in [
        ("haiku-low", Some(&office), dir),
        ("haiku-low", Some(&lab), dir),
        ("haiku-low", Some(&main), None),
        ("haiku-low", Some(&private), None),
        ("haiku-low", Some(&claude_default), None),
        ("haiku-low", None, None),
        ("cc-bare:opus-5-6", Some(&office), dir),
        ("cc-bare:opus-5-6", Some(&private), None),
        ("cc-work:opus-5-6", Some(&office), None),
        ("cc-lab:opus-5-6", Some(&lab), None),
        ("opus-high", Some(&office), None),
        ("opus-high@cc-lab", Some(&lab), None),
        ("luna-low", Some(&main), codex_home),
        ("luna-low", Some(&office), None),
        ("luna-low", Some(&codex_default), None),
        ("cx-lab:6.2-sol", Some(&main), codex_home),
        ("sol-high@cx-lab", Some(&main), codex_home),
        ("cx-main:6.2-sol", Some(&main), None),
        ("sol-high", Some(&main), None),
    ] {
        let found = rig
            .seat(word)
            .inherited_account_to_clear(inherited.map(PathBuf::as_path));
        assert_eq!(found, cleared, "`{word}` under {inherited:?}");
    }
}

#[test]
fn the_word_decides_the_account_whoever_calls() {
    let rig = Rig::new("callers");
    let (office, main) = (rig.account("claude work"), rig.account("codex main"));
    let private = "/srv/private store";
    let dir = "CLAUDE_CONFIG_DIR";
    for (word, variable, own, configured) in [
        ("haiku-low", dir, None, [office.as_str(), LAB]),
        ("cc-bare:opus-5-6", dir, None, [office.as_str(), LAB]),
        (
            "opus-high",
            dir,
            Some(office.as_str()),
            [office.as_str(), LAB],
        ),
        (
            "cc-work:opus-5-6",
            dir,
            Some(office.as_str()),
            [office.as_str(), LAB],
        ),
        ("opus-high@cc-lab", dir, Some(LAB), [office.as_str(), LAB]),
        ("cc-lab:opus-5-6", dir, Some(LAB), [office.as_str(), LAB]),
        ("luna-low", "CODEX_HOME", None, [main.as_str(); 2]),
        ("cx-lab:6.2-sol", "CODEX_HOME", None, [main.as_str(); 2]),
        (
            "cx-main:6.2-sol",
            "CODEX_HOME",
            Some(main.as_str()),
            [main.as_str(); 2],
        ),
    ] {
        let seat = rig.seat(word);
        for caller in configured {
            let env = child(&seat, &[(variable, caller)]);
            let account = env.get(variable).map(String::as_str);
            assert_eq!(account, own, "`{word}` called from {caller}");
        }
        let env = child(&seat, &[(variable, private)]);
        let account = env.get(variable).map(String::as_str);
        assert_eq!(
            account,
            own.or(Some(private)),
            "`{word}` beside a private store"
        );
        let env = child(&seat, &[]);
        assert_eq!(env.get(variable).map(String::as_str), own, "`{word}` alone");
    }
}

// The refusals and the disk.

#[test]
fn each_cause_has_a_diagnosis_of_its_own() {
    let rig = Rig::new("causes");
    rig.seat("cc-work:opus-5-6");
    let mut told: BTreeMap<String, &str> = BTreeMap::new();
    for word in [
        "nowhere:opus-5-6",
        "gk-main:grok-4.7",
        "cc-work:zebra-9",
        "cc-work:fable",
        "cc-work:opus-4-6:xhigh",
        "cc-work:opus-5-6+mcp=github",
        "opus-high@cc-bare",
    ] {
        let said = diagnosis(word, &rig.refused(word));
        if let Some(other) = told.insert(said, word) {
            panic!("`{word}` and `{other}` get the same diagnosis");
        }
    }
}

#[test]
fn a_resolution_and_its_plans_write_nothing() {
    let rig = Rig::new("disk");
    for word in [
        "cc-work:opus-5-6+mcp=none+skill=none",
        "cx-main:6.2-sol:high",
        "opus-high",
    ] {
        job(&rig.seat(word));
    }
    rig.refused("cc-work:fable");
    fs::remove_file(rig.global()).unwrap();
    fs::remove_dir(rig.folder()).expect("nothing beside the config file");
    fs::remove_dir(rig.home()).expect("nothing in the home");
}
