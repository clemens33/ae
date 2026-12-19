//! The pane-exec census: a tmux pane start whose command is ONE string, one simple command, no
//! redirect and no `exec`.
//!
//! tmux runs a pane command given as a single argument through the server's default shell
//! (`sh -c '<string>'`); two or more arguments are exec'd directly. macOS `/bin/sh` is bash and
//! execs a single simple command, so the pane's foreground process is the command itself. Linux
//! `/bin/sh` is dash and forks it, so the pane's foreground process stays `sh` and ae counts the
//! pane as a shell, not as a running agent (`orphanask`, v2026.12.84 stage 1). A fixture that
//! passes on the Mac therefore fails on Linux only. This scan finds every such start in the
//! source text, so the Mac gate sees what the Linux release run would see.
//!
//! The scan is a pure function of the files it is handed: it reads no filesystem and no
//! environment. It lexes each file into `proc_macro2` token trees, which look inside macros
//! (`assert!`, `vec!`, `format!`), and finds pane starts of two shapes:
//!
//! * a `[...]` group whose first element is a string literal that equals a pane-start verb: its
//!   elements are the argv (`&["new-session", "-d", "sleep 600"]`);
//! * a string literal that begins with a verb and holds more words: its words are the argv, and
//!   a `&[...]` that follows it as the next argument of the same call is appended whole
//!   (`world.tmux("split-window -d -t", &[&pane, "sleep 600"])`).
//!
//! After the verb and its flags, two or more positional words are argv form, none is a bare
//! pane, and exactly one is the command string. A command that cannot be read from the file (a
//! helper call, a field) is listed as unresolved and never fails. Known limits, as for the
//! other whole-tree censuses: a command built by a helper, a `let` with a type ascription, and
//! a command that reaches a pane start through a function parameter are not followed.

use std::collections::HashMap;
use std::str::FromStr;

use proc_macro2::{Delimiter, Group, Literal, TokenStream, TokenTree};

/// The tmux verbs that start a pane.
const VERBS: &[&str] = &[
    "new-session",
    "new-window",
    "split-window",
    "respawn-pane",
    "respawn-window",
];

/// What the scan made of one pane start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    /// One string, one simple command, no redirect and no `exec`: a fork on Linux.
    Violation,
    /// Two or more positional words: tmux execs them without a shell.
    Argv,
    /// No command: the pane runs the default shell itself.
    NoCommand,
    /// One string that holds shell syntax, `exec`, or is a bare shell.
    Safe,
    /// One word the file does not spell out.
    Unresolved,
}

/// One pane start: the file, the 1-based line of its verb, its class and its command text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Start {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) class: Class,
    pub(crate) verb: String,
    /// The command string of a violation or a safe start, the tokens of an unresolved one, and
    /// empty for an argv or a bare pane.
    pub(crate) command: String,
}

/// The result of one scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// Every pane start, in file order and then source order.
    pub(crate) starts: Vec<Start>,
    /// The violations no exempt row suppresses.
    pub(crate) violations: Vec<Start>,
    /// The exempt rows that suppressed no violation, as (path, command, reason).
    pub(crate) stale: Vec<(String, String, String)>,
}

/// The only strings that look like a violation and are not a pane start. Each row is
/// (path, exact command text, reason). A row that matches no violation fails as stale.
pub(crate) const EXEC_EXEMPT: &[(&str, &str, &str)] = &[
    (
        "src/l2_model/session_tmux.rs",
        "/m/watchdog",
        "an expected product argv inside an assert_eq!, not a pane start",
    ),
    (
        "src/l2_model/session_tmux.rs",
        "/m/events-tail",
        "an expected product argv inside an assert_eq!, not a pane start",
    ),
];

/// One argument of a pane start: its string value when it is a literal, the name it would read
/// from a binding, and its tokens as written.
struct Arg {
    text: Option<String>,
    name: Option<String>,
    shown: String,
}

/// Scan the files, drop the exempt violations and report the exempt rows that matched none.
///
/// A file that does not lex as Rust tokens panics with its path.
pub(crate) fn scan(files: &[(&str, &str)], exempt: &[(&str, &str, &str)]) -> Outcome {
    let mut starts = Vec::new();
    for (path, text) in files {
        let stream = TokenStream::from_str(text)
            .unwrap_or_else(|why| panic!("{path}: not a Rust token stream: {why}"));
        let trees: Vec<TokenTree> = stream.into_iter().collect();
        let mut walk = Walk {
            path,
            starts: Vec::new(),
            bindings: HashMap::new(),
        };
        walk.trees(&trees, Delimiter::None, false);
        starts.append(&mut walk.starts);
    }
    let mut used = vec![false; exempt.len()];
    let mut violations = Vec::new();
    for start in starts
        .iter()
        .filter(|start| start.class == Class::Violation)
    {
        let mut suppressed = false;
        for (row, (path, command, _)) in exempt.iter().enumerate() {
            if *path == start.path && *command == start.command {
                used[row] = true;
                suppressed = true;
            }
        }
        if !suppressed {
            violations.push(start.clone());
        }
    }
    let stale = exempt
        .iter()
        .zip(&used)
        .filter(|(_, used)| !**used)
        .map(|((path, command, reason), _)| {
            (
                (*path).to_owned(),
                (*command).to_owned(),
                (*reason).to_owned(),
            )
        })
        .collect();
    Outcome {
        starts,
        violations,
        stale,
    }
}

/// One file's walk: the starts found so far and the nearest preceding `let` of each name.
struct Walk<'a> {
    path: &'a str,
    starts: Vec<Start>,
    /// `Some(text)` for `let name = "text"` or `let name = format!("text", ..)`, `None` for any
    /// other `let` of that name.
    bindings: HashMap<String, Option<String>>,
}

impl Walk<'_> {
    /// Walk the token trees of one group in source order. `owned` is set for the elements of a
    /// bracket group already read as an argv: its literals are not scanned again.
    fn trees(&mut self, trees: &[TokenTree], parent: Delimiter, owned: bool) {
        for (at, tree) in trees.iter().enumerate() {
            match tree {
                TokenTree::Ident(word) if word == "let" => self.binding(&trees[at + 1..]),
                TokenTree::Literal(lit) if !owned => {
                    self.literal_start(lit, &trees[at + 1..], parent);
                }
                TokenTree::Group(group) => {
                    let inner: Vec<TokenTree> = group.stream().into_iter().collect();
                    let owns =
                        group.delimiter() == Delimiter::Bracket && self.bracket_start(&inner);
                    self.trees(&inner, group.delimiter(), owns);
                }
                _ => {}
            }
        }
    }

    /// Record `let [mut] name = ...`: the text of a literal or a `format!` literal, else nothing.
    fn binding(&mut self, rest: &[TokenTree]) {
        let (name, tail) = match rest {
            [TokenTree::Ident(keyword), TokenTree::Ident(name), tail @ ..] if keyword == "mut" => {
                (name, tail)
            }
            [TokenTree::Ident(name), tail @ ..] => (name, tail),
            _ => return,
        };
        let value = match tail {
            [TokenTree::Punct(eq), TokenTree::Literal(lit), ..] if eq.as_char() == '=' => {
                decode(lit)
            }
            [
                TokenTree::Punct(eq),
                TokenTree::Ident(mac),
                TokenTree::Punct(bang),
                TokenTree::Group(args),
                ..,
            ] if eq.as_char() == '=' && mac == "format" && bang.as_char() == '!' => {
                match args.stream().into_iter().next() {
                    Some(TokenTree::Literal(lit)) => decode(&lit),
                    _ => None,
                }
            }
            _ => None,
        };
        self.bindings.insert(name.to_string(), value);
    }

    /// A `[...]` group whose first element is a verb literal is an argv. True when it is one.
    fn bracket_start(&mut self, inner: &[TokenTree]) -> bool {
        let parts = elements(inner);
        let Some((head, rest)) = parts.split_first() else {
            return false;
        };
        let [TokenTree::Literal(first)] = *head else {
            return false;
        };
        let Some(verb) = decode(first).and_then(|text| VERBS.iter().find(|verb| **verb == text))
        else {
            return false;
        };
        let args: Vec<Arg> = rest.iter().map(|element| arg_of(element)).collect();
        self.record(first.span().start().line, verb, &args);
        true
    }

    /// A string literal that begins with a verb and holds more words is a pane start.
    fn literal_start(&mut self, lit: &Literal, after: &[TokenTree], parent: Delimiter) {
        let raw = lit.to_string();
        if !VERBS.iter().any(|verb| raw.contains(verb)) {
            return;
        }
        let Some(text) = decode_raw(&raw) else {
            return;
        };
        let mut words = text.split_ascii_whitespace();
        let Some(verb) = words
            .next()
            .and_then(|first| VERBS.iter().find(|verb| **verb == first))
        else {
            return;
        };
        let mut args: Vec<Arg> = words.map(word_arg).collect();
        if args.is_empty() {
            return;
        }
        if parent == Delimiter::Parenthesis
            && let Some(group) = next_slice(after)
        {
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            args.extend(elements(&inner).into_iter().map(arg_of));
        }
        self.record(lit.span().start().line, verb, &args);
    }

    /// Class one pane start by its positional words and push it.
    fn record(&mut self, line: usize, verb: &str, args: &[Arg]) {
        let flags = value_flags(verb);
        let mut at = 0;
        while let Some(word) = args.get(at).and_then(|arg| arg.text.as_deref()) {
            if !word.starts_with('-') {
                break;
            }
            at += if flags.contains(&word) { 2 } else { 1 };
        }
        let (class, command) = match args.get(at..).unwrap_or_default() {
            [] => (Class::NoCommand, String::new()),
            [one] => self.single(one),
            _ => (Class::Argv, String::new()),
        };
        self.starts.push(Start {
            path: self.path.to_owned(),
            line,
            class,
            verb: verb.to_owned(),
            command,
        });
    }

    /// The class and command text of the one positional word.
    fn single(&self, arg: &Arg) -> (Class, String) {
        let text = arg.text.clone().or_else(|| {
            let name = arg.name.as_ref()?;
            self.bindings.get(name).cloned().flatten()
        });
        match text {
            Some(text) if is_safe(&text) => (Class::Safe, text),
            Some(text) => (Class::Violation, text),
            None => (Class::Unresolved, arg.shown.clone()),
        }
    }
}

/// The flags of a verb that consume the next word. Every other `-word` is a boolean.
fn value_flags(verb: &str) -> &'static [&'static str] {
    match verb {
        "new-session" => &["-c", "-e", "-f", "-F", "-n", "-s", "-t", "-x", "-y"],
        "new-window" => &["-c", "-e", "-F", "-n", "-t"],
        "split-window" => &["-c", "-e", "-F", "-l", "-p", "-t"],
        _ => &["-c", "-e", "-t"],
    }
}

/// True when the shell does not fork the command on Linux or the string is not one simple
/// command: shell syntax, an empty string, `exec` after any assignments, or a bare shell.
fn is_safe(text: &str) -> bool {
    if text.contains([';', '&', '|', '(', ')', '<', '>', '`', '\n', '\r']) || text.starts_with('!')
    {
        return true;
    }
    if text.split_ascii_whitespace().next().is_none() {
        return true;
    }
    let mut words = text
        .split_ascii_whitespace()
        .skip_while(|word| is_assignment(word));
    match words.next() {
        Some("exec") => true,
        Some(first) => is_bare_shell(first) && words.all(|word| word.starts_with('-')),
        None => false,
    }
}

/// `NAME=value` with `NAME` a shell variable name.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        let mut chars = name.chars();
        chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// `sh`, `bash`, `dash`, `zsh` or `fish`, with an optional `/bin/` or `/usr/bin/` prefix.
fn is_bare_shell(word: &str) -> bool {
    let name = word
        .strip_prefix("/bin/")
        .or_else(|| word.strip_prefix("/usr/bin/"))
        .unwrap_or(word);
    matches!(name, "sh" | "bash" | "dash" | "zsh" | "fish")
}

/// The comma-separated elements of a group's tokens, without empty ones.
fn elements(trees: &[TokenTree]) -> Vec<&[TokenTree]> {
    trees
        .split(|tree| matches!(tree, TokenTree::Punct(punct) if punct.as_char() == ','))
        .filter(|element| !element.is_empty())
        .collect()
}

/// The `[...]` group that is the next argument of a call: `, [..]` or `, &[..]`.
fn next_slice(after: &[TokenTree]) -> Option<&Group> {
    match after {
        [TokenTree::Punct(comma), TokenTree::Group(group), ..]
            if comma.as_char() == ',' && group.delimiter() == Delimiter::Bracket =>
        {
            Some(group)
        }
        [
            TokenTree::Punct(comma),
            TokenTree::Punct(amp),
            TokenTree::Group(group),
            ..,
        ] if comma.as_char() == ','
            && amp.as_char() == '&'
            && group.delimiter() == Delimiter::Bracket =>
        {
            Some(group)
        }
        _ => None,
    }
}

/// One word of a string literal, as an argument.
fn word_arg(word: &str) -> Arg {
    Arg {
        text: Some(word.to_owned()),
        name: None,
        shown: word.to_owned(),
    }
}

/// One element of an argv: a string literal gives its text, `&name`, `name` and `name.as_str()`
/// give the name to look up, and anything else is unresolved.
fn arg_of(element: &[TokenTree]) -> Arg {
    let shown = element.iter().fold(String::new(), |mut out, tree| {
        show(tree, &mut out);
        out
    });
    let body = match element {
        [TokenTree::Punct(amp), rest @ ..] if amp.as_char() == '&' => rest,
        all => all,
    };
    let (text, name) = match body {
        [TokenTree::Literal(lit)] => (decode(lit), None),
        other => (None, bound_name(other)),
    };
    Arg { text, name, shown }
}

/// `name` or `name.as_str()`.
fn bound_name(body: &[TokenTree]) -> Option<String> {
    match body {
        [TokenTree::Ident(name)] => Some(name.to_string()),
        [
            TokenTree::Ident(name),
            TokenTree::Punct(dot),
            TokenTree::Ident(method),
            TokenTree::Group(call),
        ] if dot.as_char() == '.'
            && method == "as_str"
            && call.delimiter() == Delimiter::Parenthesis
            && call.stream().is_empty() =>
        {
            Some(name.to_string())
        }
        _ => None,
    }
}

/// The tokens as written, with no whitespace added.
fn show(tree: &TokenTree, out: &mut String) {
    match tree {
        TokenTree::Group(group) => {
            let (open, close) = match group.delimiter() {
                Delimiter::Parenthesis => ("(", ")"),
                Delimiter::Brace => ("{", "}"),
                Delimiter::Bracket => ("[", "]"),
                Delimiter::None => ("", ""),
            };
            out.push_str(open);
            for inner in group.stream() {
                show(&inner, out);
            }
            out.push_str(close);
        }
        other => out.push_str(&other.to_string()),
    }
}

/// The contents of a string literal, escapes decoded; `None` for any other literal.
fn decode(lit: &Literal) -> Option<String> {
    decode_raw(&lit.to_string())
}

fn decode_raw(raw: &str) -> Option<String> {
    if !(raw.starts_with('"') || raw.starts_with("r\"") || raw.starts_with("r#")) {
        return None;
    }
    syn::parse_str::<syn::LitStr>(raw)
        .ok()
        .map(|lit| lit.value())
}
