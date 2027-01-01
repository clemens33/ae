//! What one codex config layer says about the two settings ae pins on a
//! busy-steer launch, the composer's submit key and the terminal title, and
//! about the queue key whose hint the steer reads before its Enter (codex
//! 0.177.4 and 0.178.0, `config/src/tui_keymap.rs` and the TUI config).
//!
//! A config file is hand-edited and hostile: this reads a conservative TOML
//! subset and fails closed. Anything it cannot read whole is
//! [`Conflict::Config`], never "no conflict".

pub(crate) mod slim;

/// Exercise both slim layer policies and the profile reader from the
/// existing hostile-input target without exporting any server data.
#[doc(hidden)]
#[must_use]
pub fn slim_readable(bytes: &[u8], operands: &[String]) -> bool {
    let _ = slim::check(operands);
    let managed = slim::read(bytes, true, true);
    let ordinary = slim::read(bytes, false, false);
    debug_assert!(managed.is_err() || ordinary.is_ok());
    ordinary.is_ok()
}

/// Why ae leaves both launch pins out, in the order a launch names the first
/// that holds: a later variant outranks an earlier one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Conflict {
    /// A layer sets `tui.terminal_title`.
    Title,
    /// A layer binds a submit or a queue action, or binds a plain Enter to any
    /// action.
    Keymap,
    /// A layer ae cannot read whole.
    Config,
}

impl Conflict {
    /// The word `steer_off.<slot>` records.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Keymap => "keymap",
            Self::Config => "config",
        }
    }
}

/// What one config layer holds for a steer launch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layer {
    /// The worst conflict the layer holds, `None` for none.
    pub conflict: Option<Conflict>,
    /// The profiles it selects with a top-level `profile` string, whose
    /// `<name>.config.toml` codex then reads from its home.
    pub profiles: Vec<String>,
    /// It sets `tui.terminal_title`, whatever else it holds.
    pub title: bool,
}

/// What one whole TOML document holds.
#[must_use]
pub fn layer(bytes: &[u8]) -> Layer {
    let unread = Layer {
        conflict: Some(Conflict::Config),
        ..Layer::default()
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return unread;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut read = Layer::default();
    let scanned = Scan::new(text).document(&mut |path, value| {
        let found = leaf(path, value);
        read.title |= found == Some(Conflict::Title);
        read.conflict = read.conflict.max(found);
        match (path, value) {
            ([key], Value::Str(name)) if key == "profile" => read.profiles.push(name.clone()),
            ([key], _) if key == "profile" => read.conflict = Some(Conflict::Config),
            _ => {}
        }
    });
    if scanned.is_err() {
        return unread;
    }
    read
}

/// The conflict one whole TOML document holds, `None` for none.
#[must_use]
pub fn document(bytes: &[u8]) -> Option<Conflict> {
    layer(bytes).conflict
}

/// The conflict the `-c`/`--config` overrides of a codex argv hold (the
/// program word first), `None` for none. A setting codex reads as TOML is
/// judged as TOML; one that is not TOML is the raw string codex then takes.
#[must_use]
pub fn argv(argv: &[String]) -> Option<Conflict> {
    overrides(argv, &mut false)
}

/// [`argv`], with `title` set when one of them sets `tui.terminal_title`. A prompt is never read.
pub fn overrides(argv: &[String], title: &mut bool) -> Option<Conflict> {
    let mut worst = None;
    let mut words = argv.iter().skip(1);
    while let Some(word) = words.next() {
        let setting = match word.as_str() {
            "--" => break,
            "-c" | "--config" => match words.next() {
                Some(setting) => setting.as_str(),
                None => return Some(Conflict::Config),
            },
            other => match other
                .strip_prefix("--config=")
                .or_else(|| other.strip_prefix("-c"))
            {
                Some(setting) => setting.strip_prefix('=').unwrap_or(setting),
                None => continue,
            },
        };
        worst = worst.max(setting_conflict(setting, title));
    }
    worst
}

/// The profiles a codex argv selects, the program word first: `-p NAME`,
/// `-pNAME`, `-p=NAME`, `--profile NAME`, `--profile=NAME`, and a `-c`
/// override of the top-level `profile` key in any `-c` spelling.
///
/// # Errors
///
/// [`Conflict::Config`] for a profile flag that names nothing, a `profile`
/// override that is no string, a `-C`/`--cd` working directory in any
/// spelling, and `--worktree`: codex reads its project layers from that
/// directory or from the new managed worktree, which ae does not resolve.
pub fn argv_profiles(argv: &[String]) -> Result<Vec<String>, Conflict> {
    profiles(argv.get(1..).unwrap_or_default())
}

pub(crate) fn profiles(operands: &[String]) -> Result<Vec<String>, Conflict> {
    let mut names = Vec::new();
    let mut words = operands.iter();
    while let Some(word) = words.next() {
        let word = word.as_str();
        if word == "--" {
            break;
        }
        if word == "--cd"
            || word.starts_with("--cd=")
            || word.starts_with("-C")
            || word == "--worktree"
            || word.starts_with("--worktree=")
        {
            return Err(Conflict::Config);
        }
        let chosen = match word {
            "-p" | "--profile" => Some(words.next().ok_or(Conflict::Config)?.clone()),
            "-c" | "--config" => setting_profile(words.next().ok_or(Conflict::Config)?)?,
            other => {
                if let Some(setting) = other
                    .strip_prefix("--config=")
                    .or_else(|| other.strip_prefix("-c"))
                {
                    setting_profile(setting.strip_prefix('=').unwrap_or(setting))?
                } else if let Some(name) = other
                    .strip_prefix("--profile=")
                    .or_else(|| other.strip_prefix("-p"))
                {
                    let name = name.strip_prefix('=').unwrap_or(name);
                    if name.is_empty() {
                        return Err(Conflict::Config);
                    }
                    Some(name.to_owned())
                } else {
                    None
                }
            }
        };
        names.extend(chosen);
    }
    Ok(names)
}

/// The profile one `key=value` override selects, `None` when it sets another
/// key; a value that is not TOML is the raw string codex takes.
fn setting_profile(setting: &str) -> Result<Option<String>, Conflict> {
    let Some((key, value)) = setting.split_once('=') else {
        return Ok(None);
    };
    let mut scan = Scan::new(key);
    let Ok(path) = scan.key() else {
        return Ok(None);
    };
    scan.blank();
    if !scan.done() || path != ["profile"] {
        return Ok(None);
    }
    let mut scan = Scan::new(value);
    let read = scan.plain();
    scan.blank();
    match read {
        Ok(Value::Str(name) | Value::Bare(name)) if scan.done() => Ok(Some(name)),
        Ok(_) if scan.done() => Err(Conflict::Config),
        _ => Ok(Some(value.trim().to_owned())),
    }
}

/// One `key=value` override; `title` is set when it sets the terminal title.
fn setting_conflict(setting: &str, title: &mut bool) -> Option<Conflict> {
    let Some((key, value)) = setting.split_once('=') else {
        return Some(Conflict::Config);
    };
    let mut scan = Scan::new(key);
    let Ok(path) = scan.key() else {
        return Some(Conflict::Config);
    };
    scan.blank();
    if !scan.done() {
        return Some(Conflict::Config);
    }
    let mut worst = None;
    let mut scan = Scan::new(value);
    let typed = scan.value(&path, &mut |path, value| {
        let found = leaf(path, value);
        *title |= found == Some(Conflict::Title);
        worst = worst.max(found);
    });
    scan.blank();
    if typed.is_ok() && scan.done() {
        return worst;
    }
    let found = leaf(&path, &Value::Str(value.trim().to_owned()));
    *title |= found == Some(Conflict::Title);
    found
}

/// What one leaf, at its full dotted `path`, holds.
fn leaf(path: &[String], value: &Value) -> Option<Conflict> {
    let path = match path {
        [profiles, _, rest @ ..] if profiles == "profiles" => rest,
        _ => path,
    };
    match path {
        [tui, title, ..] if tui == "tui" && title == "terminal_title" => Some(Conflict::Title),
        [tui, keymap, rest @ ..] if tui == "tui" && keymap == "keymap" => {
            // The queue action too: codex draws its key, `tab` by default, only
            // once the box holds text, and no hint at all for an empty binding.
            let judged = matches!(rest, [scope, action, ..]
                if (scope == "composer" || scope == "global")
                    && (action == "submit" || action == "queue"));
            (judged || binds_enter(value)).then_some(Conflict::Keymap)
        }
        _ => None,
    }
}

/// Whether a keymap value binds a plain Enter (`enter`, or codex's alias
/// `return`, with no modifier) in any stroke of any binding. A value that is
/// not a string or a list of them binds what ae cannot say: it counts.
fn binds_enter(value: &Value) -> bool {
    match value {
        Value::Str(binding) => binding.split_whitespace().any(plain_enter),
        Value::Arr(items) => items.iter().any(binds_enter),
        // Not TOML in a file, but the raw string codex takes from `-c`.
        Value::Bare(word) => plain_enter(word),
        Value::Other => true,
    }
}

/// One stroke as codex normalizes it: lowercase, `-`-separated, modifier
/// segments first. A stroke with a modifier is no plain Enter.
fn plain_enter(stroke: &str) -> bool {
    const MODIFIERS: [&str; 8] = [
        "ctrl", "control", "alt", "option", "shift", "super", "cmd", "command",
    ];
    let lower = stroke.to_ascii_lowercase();
    let segments: Vec<&str> = lower
        .split('-')
        .filter(|segment| !segment.is_empty())
        .collect();
    let modified = segments
        .first()
        .is_some_and(|first| MODIFIERS.contains(first));
    !modified && matches!(segments.join("-").as_str(), "enter" | "return")
}

/// A value as far as the judgment needs it. An inline table at a key never
/// appears: its keys are flattened into their own leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Str(String),
    Arr(Vec<Self>),
    /// An unquoted scalar: a number, a boolean, a date, or a word.
    Bare(String),
    /// An inline table inside an array.
    Other,
}

/// The document could not be read whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Unread;

/// Nesting deeper than this is no config ae reads.
const DEPTH: usize = 32;

struct Scan<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
}

impl<'a> Scan<'a> {
    const fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            depth: 0,
        }
    }

    fn rest(&self) -> &'a str {
        self.text.get(self.at..).unwrap_or_default()
    }

    fn done(&self) -> bool {
        self.rest().is_empty()
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn eat(&mut self, token: &str) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    fn bump(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.at += next.len_utf8();
        Some(next)
    }

    /// Spaces and tabs.
    fn blank(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.at += 1;
        }
    }

    /// A comment up to, not including, its line end.
    fn comment(&mut self) -> Result<(), Unread> {
        if self.eat("#") {
            while let Some(next) = self.peek() {
                if next == '\n' || next == '\r' {
                    break;
                }
                if next.is_control() && next != '\t' {
                    return Err(Unread);
                }
                self.at += next.len_utf8();
            }
        }
        Ok(())
    }

    /// The end of one line: blanks, an optional comment, then a newline or
    /// the end of the text.
    fn line_end(&mut self) -> Result<(), Unread> {
        self.blank();
        self.comment()?;
        if self.done() || self.eat("\n") || self.eat("\r\n") {
            Ok(())
        } else {
            Err(Unread)
        }
    }

    /// Blanks, comments and newlines, as arrays and inline tables allow.
    fn gaps(&mut self) -> Result<(), Unread> {
        loop {
            self.blank();
            self.comment()?;
            if !(self.eat("\n") || self.eat("\r\n")) {
                return Ok(());
            }
        }
    }

    /// The whole document, each leaf to `each` with its full path.
    fn document(&mut self, each: &mut dyn FnMut(&[String], &Value)) -> Result<(), Unread> {
        self.walk(each, false)
    }

    fn walk(
        &mut self,
        each: &mut dyn FnMut(&[String], &Value),
        tables: bool,
    ) -> Result<(), Unread> {
        let mut table: Vec<String> = Vec::new();
        loop {
            self.gaps()?;
            if self.done() {
                return Ok(());
            }
            if self.eat("[") {
                let array = self.eat("[");
                self.blank();
                table = self.key()?;
                if tables {
                    each(&table, &Value::Other);
                }
                self.blank();
                if !self.eat("]") || (array && !self.eat("]")) {
                    return Err(Unread);
                }
            } else {
                let key = self.key()?;
                self.blank();
                if !self.eat("=") {
                    return Err(Unread);
                }
                self.blank();
                let path = [table.as_slice(), key.as_slice()].concat();
                self.value(&path, each)?;
            }
            self.line_end()?;
        }
    }

    /// A dotted key.
    fn key(&mut self) -> Result<Vec<String>, Unread> {
        let mut path = vec![self.simple_key()?];
        loop {
            let mark = self.at;
            self.blank();
            if !self.eat(".") {
                self.at = mark;
                return Ok(path);
            }
            self.blank();
            path.push(self.simple_key()?);
        }
    }

    fn simple_key(&mut self) -> Result<String, Unread> {
        if self.rest().starts_with("\"\"\"") || self.rest().starts_with("'''") {
            return Err(Unread);
        }
        if self.eat("\"") {
            return self.basic();
        }
        if self.eat("'") {
            return self.literal();
        }
        let start = self.at;
        while matches!(self.peek(), Some(next) if next.is_ascii_alphanumeric() || next == '_' || next == '-')
        {
            self.at += 1;
        }
        if self.at == start {
            return Err(Unread);
        }
        Ok(self.text[start..self.at].to_owned())
    }

    /// One value at `path`: a leaf to `each`, or an inline table's leaves.
    fn value(
        &mut self,
        path: &[String],
        each: &mut dyn FnMut(&[String], &Value),
    ) -> Result<(), Unread> {
        if self.depth >= DEPTH {
            return Err(Unread);
        }
        self.depth += 1;
        let read = if self.eat("{") {
            self.inline_table(path, each)
        } else {
            self.plain().map(|value| each(path, &value))
        };
        self.depth -= 1;
        read
    }

    fn inline_table(
        &mut self,
        path: &[String],
        each: &mut dyn FnMut(&[String], &Value),
    ) -> Result<(), Unread> {
        self.gaps()?;
        if self.eat("}") {
            return Ok(());
        }
        loop {
            let key = self.key()?;
            self.blank();
            if !self.eat("=") {
                return Err(Unread);
            }
            self.blank();
            let inner = [path, key.as_slice()].concat();
            self.value(&inner, each)?;
            self.gaps()?;
            if self.eat("}") {
                return Ok(());
            }
            if !self.eat(",") {
                return Err(Unread);
            }
            self.gaps()?;
            if self.eat("}") {
                return Ok(());
            }
        }
    }

    /// A value that is no inline table. An inline table inside an array is
    /// a value ae cannot judge: [`Value::Other`].
    fn plain(&mut self) -> Result<Value, Unread> {
        if self.eat("\"\"\"") {
            return self.multi_basic().map(Value::Str);
        }
        if self.eat("'''") {
            return self.multi_literal().map(Value::Str);
        }
        if self.eat("\"") {
            return self.basic().map(Value::Str);
        }
        if self.eat("'") {
            return self.literal().map(Value::Str);
        }
        if self.eat("[") {
            return self.array();
        }
        if self.eat("{") {
            let mut ignore = |_: &[String], _: &Value| {};
            return self.inline_table(&[], &mut ignore).map(|()| Value::Other);
        }
        let start = self.at;
        while let Some(next) = self.peek()
            && !matches!(
                next,
                ' ' | '\t' | '\r' | '\n' | ',' | ']' | '}' | '#' | '=' | '"' | '\'' | '[' | '{'
            )
            && !next.is_control()
        {
            self.at += next.len_utf8();
        }
        if self.at == start {
            return Err(Unread);
        }
        Ok(Value::Bare(self.text[start..self.at].to_owned()))
    }

    fn array(&mut self) -> Result<Value, Unread> {
        if self.depth >= DEPTH {
            return Err(Unread);
        }
        self.depth += 1;
        let mut items = Vec::new();
        let read = loop {
            if let Err(unread) = self.gaps() {
                break Err(unread);
            }
            if self.eat("]") {
                break Ok(());
            }
            match self.plain() {
                Ok(item) => items.push(item),
                Err(unread) => break Err(unread),
            }
            if let Err(unread) = self.gaps() {
                break Err(unread);
            }
            if self.eat("]") {
                break Ok(());
            }
            if !self.eat(",") {
                break Err(Unread);
            }
        };
        self.depth -= 1;
        read.map(|()| Value::Arr(items))
    }

    /// A basic string after its opening quote.
    fn basic(&mut self) -> Result<String, Unread> {
        let mut out = String::new();
        loop {
            match self.bump().ok_or(Unread)? {
                '"' => return Ok(out),
                '\\' => out.push(self.escape()?),
                '\t' => out.push('\t'),
                next if next.is_control() => return Err(Unread),
                next => out.push(next),
            }
        }
    }

    /// A multi-line basic string after its opening quotes.
    fn multi_basic(&mut self) -> Result<String, Unread> {
        let _ = self.eat("\n") || self.eat("\r\n");
        let mut out = String::new();
        loop {
            if self.eat("\"\"\"") {
                // Up to two more quotes belong to the string.
                for _ in 0..2 {
                    if self.eat("\"") {
                        out.push('"');
                    }
                }
                return Ok(out);
            }
            match self.bump().ok_or(Unread)? {
                '\\' => {
                    let mark = self.at;
                    self.blank();
                    if self.eat("\n") || self.eat("\r\n") {
                        while matches!(self.peek(), Some(' ' | '\t' | '\n'))
                            || self.rest().starts_with("\r\n")
                        {
                            if !self.eat("\r\n") {
                                self.at += 1;
                            }
                        }
                    } else {
                        self.at = mark;
                        out.push(self.escape()?);
                    }
                }
                '\r' if self.eat("\n") => out.push('\n'),
                next @ ('\t' | '\n') => out.push(next),
                next if next.is_control() => return Err(Unread),
                next => out.push(next),
            }
        }
    }

    /// A literal string after its opening quote.
    fn literal(&mut self) -> Result<String, Unread> {
        let mut out = String::new();
        loop {
            match self.bump().ok_or(Unread)? {
                '\'' => return Ok(out),
                '\t' => out.push('\t'),
                next if next.is_control() => return Err(Unread),
                next => out.push(next),
            }
        }
    }

    /// A multi-line literal string after its opening quotes.
    fn multi_literal(&mut self) -> Result<String, Unread> {
        let _ = self.eat("\n") || self.eat("\r\n");
        let mut out = String::new();
        loop {
            if self.eat("'''") {
                for _ in 0..2 {
                    if self.eat("'") {
                        out.push('\'');
                    }
                }
                return Ok(out);
            }
            match self.bump().ok_or(Unread)? {
                '\r' if self.eat("\n") => out.push('\n'),
                next @ ('\t' | '\n') => out.push(next),
                next if next.is_control() => return Err(Unread),
                next => out.push(next),
            }
        }
    }

    /// One escape after its backslash.
    fn escape(&mut self) -> Result<char, Unread> {
        let width = match self.bump().ok_or(Unread)? {
            'b' => return Ok('\u{8}'),
            't' => return Ok('\t'),
            'n' => return Ok('\n'),
            'f' => return Ok('\u{c}'),
            'r' => return Ok('\r'),
            'e' => return Ok('\u{1b}'),
            '"' => return Ok('"'),
            '\\' => return Ok('\\'),
            'x' => 2,
            'u' => 4,
            'U' => 8,
            _ => return Err(Unread),
        };
        let digits = self.rest().get(..width).ok_or(Unread)?;
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Unread);
        }
        self.at += width;
        u32::from_str_radix(digits, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or(Unread)
    }
}

#[cfg(test)]
mod tests {
    use super::{Conflict, argv, argv_profiles, document, layer};

    #[test]
    fn every_binding_of_the_queue_key_is_a_conflict_even_an_empty_one() {
        for text in [
            "[tui.keymap.composer]\nqueue = []\n",
            "[tui.keymap.composer]\nqueue = 'ctrl-q'\n",
            "[tui.keymap.composer]\nqueue = 'tab'\n",
            "[tui.keymap.global]\nqueue = ['ctrl-q', 'tab']\n",
            "tui.keymap.composer.queue = []\n",
            "[profiles.work.tui.keymap.composer]\nqueue = []\n",
        ] {
            assert_eq!(document(text.as_bytes()), Some(Conflict::Keymap), "{text}");
        }
        for setting in ["tui.keymap.composer.queue=[]", "tui.keymap.global.queue=f9"] {
            assert_eq!(
                argv(&["codex", "-c", setting].map(str::to_owned)),
                Some(Conflict::Keymap),
                "{setting}"
            );
        }
        let other = "[tui.keymap.chat]\nedit_queued_message = 'alt-up'\n";
        assert_eq!(document(other.as_bytes()), None, "another action");
    }

    #[test]
    fn the_measured_conflicts_and_their_words() {
        let cases: [(&str, Option<Conflict>); 12] = [
            ("", None),
            ("model = \"gpt\"\n[tui]\nanimations = false\n", None),
            (
                "[tui.keymap.composer]\nsubmit = 'f12'\n",
                Some(Conflict::Keymap),
            ),
            (
                "[tui.keymap.editor]\ninsert_newline = 'enter'\n",
                Some(Conflict::Keymap),
            ),
            (
                "[tui]\nterminal_title = ['project-name']\n",
                Some(Conflict::Title),
            ),
            ("[tui\n", Some(Conflict::Config)),
            (
                "[tui.keymap.editor]\ninsert_newline = ['shift-enter', 'ctrl-j']\n",
                None,
            ),
            ("[tui.keymap.chat]\ninterrupt_turn = \"esc\"\n", None),
            (
                "[tui.keymap.pager]\nclose = [\n  'q', # comment\n  'Return',\n]\n",
                Some(Conflict::Keymap),
            ),
            (
                "tui = { keymap = { global = { submit = \"ctrl-s\" } } }\n",
                Some(Conflict::Keymap),
            ),
            (
                "[profiles.work.tui]\nterminal_title = []\n",
                Some(Conflict::Title),
            ),
            (
                "[tui]\nterminal_title = []\n[tui.keymap.global]\nsubmit = 'x'\n[x\n",
                Some(Conflict::Config),
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(document(text.as_bytes()), expected, "{text:?}");
        }
        assert_eq!(Conflict::Config.word(), "config");
        assert_eq!(Conflict::Keymap.word(), "keymap");
        assert_eq!(Conflict::Title.word(), "title");
    }

    #[test]
    fn escaped_keys_strings_and_unreadable_bytes_fail_toward_a_conflict() {
        let escaped = "\"\\u0074ui\".\"terminal_title\" = []\n";
        assert!(escaped.contains('\\'), "SETUP: the key is escaped");
        assert_eq!(document(escaped.as_bytes()), Some(Conflict::Title));
        let escaped_enter = "[tui.keymap.list]\naccept = \"\\u0065nter\"\n";
        assert_eq!(document(escaped_enter.as_bytes()), Some(Conflict::Keymap));
        assert_eq!(document(b"[tui]\xff\n"), Some(Conflict::Config));
        assert_eq!(document(b"x = \"\\q\"\n"), Some(Conflict::Config));
        assert_eq!(document(b"x = 1 2\n"), Some(Conflict::Config));
        assert_eq!(
            document("\u{feff}[tui]\nterminal_title = []\n".as_bytes()),
            Some(Conflict::Title)
        );
        let deep = format!("x = {}{}\n", "[".repeat(40), "]".repeat(40));
        assert_eq!(document(deep.as_bytes()), Some(Conflict::Config));
        let multi = "x = \"\"\"\nline \\\n  more \"\"\"\"\ny = '''a\nb'''\n";
        assert_eq!(document(multi.as_bytes()), None);
        let after_unicode = "x = été\n[tui]\nterminal_title = []\n";
        assert_eq!(document(after_unicode.as_bytes()), Some(Conflict::Title));
        assert_eq!(
            document(b"[tui.keymap.chat]\ninterrupt_turn = 5\n"),
            None,
            "a number binds no Enter"
        );
        let keymap_other = "[tui.keymap]\ncomposer = [{ submit = 1 }]\n";
        assert_eq!(document(keymap_other.as_bytes()), Some(Conflict::Keymap));
    }

    #[test]
    fn argv_overrides_are_judged_like_a_layer() {
        let words = |list: &[&str]| -> Vec<String> {
            std::iter::once("codex")
                .chain(list.iter().copied())
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(argv(&words(&[])), None);
        assert_eq!(
            argv(&words(&[
                "-c",
                "tui.keymap.chat.interrupt_turn=\"esc\"",
                "resume",
                "id"
            ])),
            None
        );
        assert_eq!(
            argv(&words(&["-c", "tui.keymap.chat.interrupt_turn=esc"])),
            None,
            "the documented interrupt opt-in, a bare word codex takes raw"
        );
        assert_eq!(
            argv(&words(&["--config=tui.terminal_title=[\"x\"]"])),
            Some(Conflict::Title)
        );
        assert_eq!(
            argv(&words(&["-ctui.keymap.composer.submit=f12"])),
            Some(Conflict::Keymap)
        );
        assert_eq!(argv(&words(&["-c"])), Some(Conflict::Config));
        assert_eq!(argv(&words(&["-c", "no-equals"])), Some(Conflict::Config));
        assert_eq!(
            argv(&words(&["-c", "tui.keymap.editor.insert_newline=enter"])),
            Some(Conflict::Keymap)
        );
        assert_eq!(
            argv(&words(&["--", "-c", "tui.terminal_title=[]"])),
            None,
            "words after -- are no overrides"
        );
    }

    #[test]
    fn argv_selects_profiles_in_every_spelling_and_refuses_a_working_directory() {
        let words = |list: &[&str]| -> Vec<String> {
            std::iter::once("codex")
                .chain(list.iter().copied())
                .map(str::to_owned)
                .collect()
        };
        let names =
            |list: &[&str]| -> Vec<String> { list.iter().map(|name| (*name).to_owned()).collect() };
        assert_eq!(
            argv_profiles(&words(&[
                "resume",
                "id",
                "-p",
                "a",
                "-pb",
                "-p=c",
                "--profile",
                "d",
                "--profile=e",
                "-c",
                "profile=f",
                "-cprofile=\"g\"",
                "--config=profile='h'",
                "-c",
                "model=x",
                "--",
                "-pz",
            ])),
            Ok(names(&["a", "b", "c", "d", "e", "f", "g", "h"]))
        );
        assert_eq!(
            argv_profiles(&words(&["--", "-C", "x"])),
            Ok(Vec::new()),
            "after -- no word is an option"
        );
        for bad in [
            &["-p"][..],
            &["--profile"],
            &["--profile="],
            &["-p="],
            &["-c"],
            &["-c", "profile=[1]"],
            &["-C", "x"],
            &["-Cx"],
            &["-C=x"],
            &["--cd", "x"],
            &["--worktree"],
            &["--worktree=true"],
            &["--cd=x"],
        ] {
            assert_eq!(argv_profiles(&words(bad)), Err(Conflict::Config), "{bad:?}");
        }
    }

    /// The scanner's edges a mutation run found unpinned: only a top-level
    /// `profile` string selects a profile, a `profile` of another type is a
    /// conflict, one line holds one key, a comment holds no control
    /// character but a tab, an array-of-tables header closes twice, a
    /// keymap judgement needs the whole `tui.keymap` path, the depth limit
    /// counts nesting and not siblings, inline table entries need a comma
    /// between them, and an override that is not whole TOML is the raw
    /// string codex takes.
    #[test]
    fn the_scanner_edges_a_mutation_run_found() {
        let read = layer(b"model = \"gpt\"\nprofile = \"work\"\n");
        assert_eq!(read.profiles, ["work"], "only the profile key selects");
        assert_eq!(read.conflict, None);
        assert_eq!(layer(b"profile = 1\n").conflict, Some(Conflict::Config));
        assert_eq!(document(b"a = 1 b = 2\n"), Some(Conflict::Config));
        assert_eq!(document(b"x = 1 # a\x07b\n"), Some(Conflict::Config));
        assert_eq!(document(b"x = 1 #\ta tab\n"), None);
        assert_eq!(document(b"[[a]]\nb = 1\n"), None);
        assert_eq!(document(b"[[a]\nb = 1\n"), Some(Conflict::Config));
        assert_eq!(
            document(b"[tui]\nalt_screen = \"enter\"\n"),
            None,
            "an Enter outside tui.keymap binds nothing"
        );
        assert_eq!(document(b"[model.keymap]\nx = \"enter\"\n"), None);
        let siblings: Vec<String> = (0..40).map(|at| format!("k{at} = {at}\n")).collect();
        assert_eq!(
            document(siblings.concat().as_bytes()),
            None,
            "the depth limit counts nesting, not siblings"
        );
        assert_eq!(document(b"x = { a = 1, b = 2 }\n"), None);
        assert_eq!(document(b"x = { a = 1 b = 2 }\n"), Some(Conflict::Config));
        let words = |list: &[&str]| -> Vec<String> {
            std::iter::once("codex")
                .chain(list.iter().copied())
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(
            argv_profiles(&words(&["-c", "profile=a x"])),
            Ok(vec!["a x".to_owned()]),
            "a value that is not whole TOML is the raw string"
        );
        assert_eq!(
            argv(&words(&["-c", "tui.keymap.chat.interrupt_turn=esc enter"])),
            Some(Conflict::Keymap),
            "the raw string's strokes include a plain Enter"
        );
    }
}
