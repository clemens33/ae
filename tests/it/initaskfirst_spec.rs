//! Acceptance: `ae init` asks once whether agents may act without asking.
//!
//! ORACLE: the requirement, not the code. "yes" writes the frozen base bytes. "no" writes the
//! same file without the skip flag of Claude Code, Codex and Muse Code, and switches ae's own
//! trust answer and the start of the orchestrator off. Enter alone decides nothing. What "no"
//! must write is derived here from the frozen "yes" files by removing the documented flags.

#![allow(
    clippy::disallowed_methods,
    reason = "unit fixtures inspect their own temporary config files"
)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use super::initrender_spec::{CASES, discovered};
use super::tests::Scratch;
use super::*;

const QUESTION: &str = "May agents run commands and change files without asking you?";
const YES: &str = "  1) yes  fewer stops. Use it in a project that is in git.";
const NO: &str = "  2) no   each tool uses its own safety rules. You answer in the agent's pane.";
/// The same line when no covered tool is installed.
const TRUST: &str =
    "  2) no   You decide whether to trust the folder. Each tool keeps its own settings.";
/// What "no" means for each covered tool, and no more than is known: Codex
/// still works inside its workspace, and Muse Code was not measured.
const MEANS: [(&str, &str); 3] = [
    (
        "claude",
        "          Claude Code asks before commands and file changes.",
    ),
    (
        "codex",
        "          Codex works freely in the project and temporary folders. It asks before it writes elsewhere or uses the network.",
    ),
    ("muse", "          Muse Code uses its own prompts."),
];
/// The documented skip flag of each covered tool, as a seed or a pick writes it.
const SKIPS: [(&str, &str); 4] = [
    ("claude", " --permission-mode bypassPermissions"),
    ("codex", " --yolo"),
    ("codex", " -a never"),
    ("muse", " --yolo"),
];
/// Flags that settle every other question.
const SETTLED: [&str; 7] = [
    "--lead",
    "opus56x",
    "--solo",
    "--orchestrator",
    "sol62orch",
    "--palette",
    "a",
];

/// What the person sees; the program writes it and the person reads it.
#[derive(Clone, Default)]
struct Screen(Rc<RefCell<Vec<u8>>>);

impl Write for Screen {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A person who takes the default of every other prompt with Enter, answers
/// the question with `replies` in turn and then closes the terminal.
struct Person {
    screen: Screen,
    seen: usize,
    typed: VecDeque<u8>,
    replies: VecDeque<String>,
    /// What stood on the screen each time the question waited.
    asked: Vec<String>,
    /// Every prompt in order, the question as `?`.
    prompts: Vec<String>,
}

impl Person {
    fn new(screen: &Screen, replies: &[&str]) -> Self {
        Self {
            screen: screen.clone(),
            seen: 0,
            typed: VecDeque::new(),
            replies: replies.iter().map(|reply| (*reply).to_owned()).collect(),
            asked: Vec::new(),
            prompts: Vec::new(),
        }
    }

    /// Read the new part of the screen and type the answer, if there is one.
    fn answer(&mut self) {
        let text = {
            let all = self.screen.0.borrow();
            let text = String::from_utf8_lossy(&all[self.seen..]).into_owned();
            self.seen = all.len();
            text
        };
        let last = text.lines().next_back().unwrap_or_default();
        let other = ["Lead ", "Colead ", "Orchestrator ", "Palette ["]
            .iter()
            .any(|label| last.starts_with(label));
        let reply = if other {
            let label = last.split(" [").next().unwrap_or_default();
            self.prompts.push(label.to_owned());
            Some(String::new())
        } else {
            self.prompts.push("?".to_owned());
            self.asked.push(text);
            self.replies.pop_front()
        };
        if let Some(reply) = reply {
            self.typed.extend(reply.bytes().chain(*b"\n"));
        }
    }
}

impl Read for Person {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.typed.is_empty() {
            self.answer();
        }
        let mut count = 0;
        for slot in buffer.iter_mut() {
            let Some(byte) = self.typed.pop_front() else {
                break;
            };
            *slot = byte;
            count += 1;
        }
        Ok(count)
    }
}

/// A folder of this test that no config stands in yet.
struct Place(Scratch);

impl Place {
    fn new(tag: &str) -> Self {
        Self(Scratch::new(&format!("askfirst-{tag}")))
    }

    fn config(&self) -> PathBuf {
        self.0.0.join("config")
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0.0)
            .expect("unit scratch")
            .map(|entry| {
                let entry = entry.expect("scratch entry");
                entry.file_name().to_string_lossy().into_owned()
            })
            .collect();
        names.sort();
        names
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.0.join(name)).unwrap_or_else(|why| panic!("{name}: {why}"))
    }
}

struct Run {
    code: u8,
    out: String,
    err: String,
    asked: Vec<String>,
    prompts: Vec<String>,
}

impl Run {
    /// Whether one line says that `config` is the file to change or edit later.
    fn says_where(&self, config: &Path) -> bool {
        self.out.lines().any(|row| {
            let told = row.to_lowercase();
            row.contains(&config.display().to_string())
                && (told.contains("change") || told.contains("edit"))
        })
    }
}

/// `ae init <tail>` with `tools` installed, at the terminal of a person with
/// these `replies` or, without them, without a terminal.
fn init(place: &Place, tools: &[&str], tail: &[&str], replies: Option<&[&str]>) -> Run {
    let screen = Screen::default();
    let mut person = replies.map(|replies| Person::new(&screen, replies));
    let tail: Vec<String> = tail.iter().map(|word| (*word).to_owned()).collect();
    let mut err = Vec::new();
    let code = run_with(
        &place.config(),
        &tail,
        &discovered(tools),
        Vec::new,
        person.as_mut(),
        &mut screen.clone(),
        &mut err,
    )
    .expect("streams");
    let out = String::from_utf8_lossy(&screen.0.borrow()).into_owned();
    let (asked, prompts) = person.map_or_else(Default::default, |it| (it.asked, it.prompts));
    Run {
        code,
        out,
        err: String::from_utf8_lossy(&err).into_owned(),
        asked,
        prompts,
    }
}

/// A config without its first line, which holds the day.
fn body(text: &str) -> &str {
    let (head, body) = text.split_once('\n').expect("a header line");
    assert!(head.starts_with("# written by ae init on "), "{head}");
    body
}

/// The frozen "yes" file with the skip flags of the covered tools removed.
fn without_skips(yes: &str) -> String {
    yes.lines().fold(String::new(), |kept, line| {
        let mut line = line.to_owned();
        if let Some((name, command)) = line.clone().split_once(" = \"")
            && !name.starts_with('#')
        {
            for (tool, flag) in SKIPS {
                if command.split(' ').next() == Some(tool) {
                    line = line.replace(flag, "");
                }
            }
        }
        kept + &line + "\n"
    })
}

/// The lines that `text` has beyond the "no" form of the frozen file `yes`,
/// which must stand in it whole and in order.
fn added(name: &str, yes: &str, text: &str) -> Vec<String> {
    let wanted = without_skips(body(yes));
    let mut wanted = wanted.lines().peekable();
    let mut added = Vec::new();
    for line in body(text).lines() {
        if wanted.peek() == Some(&line) {
            wanted.next();
        } else {
            added.push(line.to_owned());
        }
    }
    assert_eq!(wanted.next(), None, "{name}: missing or changed\n{text}");
    added
}

/// `text` is the "no" answer over the frozen file `yes`: no skip flag of a
/// covered tool, two switches and comments. Returns the orchestrator line.
fn assert_asks_first(name: &str, yes: &str, text: &str) -> Option<String> {
    let extra = added(name, yes, text);
    let mut switches: Vec<&str> = extra
        .iter()
        .map(String::as_str)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    switches.sort_unstable();
    assert_eq!(
        switches,
        ["auto_trust = off", "orchestrator_autostart = off"],
        "{name}"
    );
    for flag in ["bypassPermissions", "--yolo", "-a never"] {
        assert!(!text.contains(flag), "{name}: {flag}\n{text}");
    }
    let lines: Vec<&String> = extra
        .iter()
        .filter(|line| line.contains("ae orchestrator"))
        .collect();
    assert!(lines.len() <= 1, "{name}: {lines:?}");
    lines
        .first()
        .map(|line| line.trim_start_matches(['#', ' ']).to_owned())
}

/// The frozen "yes" file of the case `name`.
fn frozen(name: &str) -> &'static str {
    CASES
        .iter()
        .find(|case| case.name == name)
        .map(|case| case.golden)
        .expect("a frozen case")
}

const ALL: [&str; 7] = SUPPORTED;

/// "yes", "1" and `--yes` write what `ae init` wrote before the question, for
/// every frozen choice of tools and flags. `--yes` asks nothing at a terminal
/// and says in one line that agents act without asking.
#[test]
fn askfirst_yes_writes_the_frozen_bytes_and_the_flag_says_what_it_means() {
    for case in CASES.iter().filter(|case| !case.tools.is_empty()) {
        let yes = [&["--yes"], case.flags].concat();
        for (by, tail, replies, asked) in [
            ("--yes without a terminal", yes.as_slice(), None, 0),
            ("--yes at a terminal", yes.as_slice(), Some(&[][..]), 0),
            ("yes", case.flags, Some(&["yes"][..]), 1),
            ("1", case.flags, Some(&["1"][..]), 1),
        ] {
            let place = Place::new("yes");
            let run = init(&place, case.tools, tail, replies);
            let name = format!("{} by {by}", case.name);
            assert_eq!(run.code, 0, "{name}: {}\n{}", run.out, run.err);
            assert_eq!(body(&place.read("config")), body(case.golden), "{name}");
            assert_eq!(run.asked.len(), asked, "{name}: {:?}", run.prompts);
            if tail.contains(&"--yes") {
                assert!(run.prompts.is_empty(), "{name}: {:?}", run.prompts);
                let said: Vec<&str> = run
                    .out
                    .lines()
                    .filter(|line| line.contains("without asking"))
                    .collect();
                assert!(
                    matches!(said[..], [line] if line.contains("--yes")),
                    "{name}: one line on the effect of --yes: {said:?}"
                );
            }
        }
    }
}

/// The question comes once, in the words of the requirement, after the last
/// role and before the palette, and also when flags settle everything else.
/// The answer decides then too: "yes" writes the file of `--yes`.
#[test]
fn askfirst_the_question_stands_between_the_roles_and_the_palette() {
    let place = Place::new("place");
    let run = init(&place, &ALL, &[], Some(&["yes"]));
    let at = run.prompts.iter().position(|prompt| prompt == "?");
    assert_eq!(run.asked.len(), 1, "{:?}", run.prompts);
    let at = at.expect("the question");
    assert_eq!(run.prompts[at - 1], "Orchestrator effort");
    assert_eq!(run.prompts[at + 1..], ["Palette"]);
    let rows: Vec<&str> = run.asked[0]
        .lines()
        .skip_while(|row| *row != QUESTION)
        .take(6)
        .collect();
    let means = MEANS.map(|(_, line)| line);
    let wanted = [&[QUESTION, YES, NO][..], &means].concat();
    assert_eq!(rows, wanted, "{}", run.asked[0]);

    let settled = Place::new("settled");
    let run = init(&settled, &ALL, &SETTLED, Some(&["yes"]));
    assert_eq!(run.prompts, ["?"], "{}", run.out);
    let script = Place::new("script");
    init(&script, &ALL, &[&["--yes"], &SETTLED[..]].concat(), None);
    let text = settled.read("config");
    assert_eq!(body(&text), body(&script.read("config")));
    assert!(text.contains("bypassPermissions"), "{text}");
}

/// The question has one line for each installed tool it covers and names no
/// other. With none of them it says that the answer is about folder trust.
#[test]
fn askfirst_the_question_names_only_the_installed_tools_it_covers() {
    for (tools, named) in [
        (&["claude", "opencode"][..], &["Claude Code"][..]),
        (&["codex", "agy"], &["Codex"]),
        (&["muse", "grok"], &["Muse Code"]),
        (&["claude", "muse"], &["Claude Code", "Muse Code"]),
        (&["grok", "agy", "opencode"], &[]),
    ] {
        let place = Place::new("names");
        let run = init(&place, tools, &[], Some(&["yes"]));
        assert_eq!(run.asked.len(), 1, "{tools:?}: {:?}", run.prompts);
        let asked = run.asked[0]
            .split_once(QUESTION)
            .map_or_else(|| panic!("{tools:?}: {}", run.asked[0]), |(_, rest)| rest);
        for tool in [
            "Claude Code",
            "Codex",
            "Muse Code",
            "OpenCode",
            "Antigravity",
            "Grok",
        ] {
            assert_eq!(
                asked.contains(tool),
                named.contains(&tool),
                "{tools:?}, {tool}: {asked}"
            );
        }
        let lines: Vec<&str> = MEANS
            .iter()
            .filter(|(tool, _)| tools.contains(tool))
            .map(|(_, line)| *line)
            .collect();
        let no = if named.is_empty() { TRUST } else { NO };
        let wanted = [&["", YES, no][..], &lines].concat();
        let told: Vec<&str> = asked.lines().take(wanted.len()).collect();
        assert_eq!(told, wanted, "{tools:?}: {asked}");
    }
}

/// "no" takes the skip flag from every profile of a covered tool, a seed or a
/// pick, and changes nothing else but the two switches. The reason and the
/// start of the orchestrator stand as one sentence in the file and, when there
/// is an orchestrator, in the output. The output names the file to edit later.
#[test]
fn askfirst_no_takes_every_skip_flag_and_switches_trust_and_autostart_off() {
    for case in CASES.iter().filter(|case| !case.tools.is_empty()) {
        let place = Place::new("no");
        let run = init(&place, case.tools, case.flags, Some(&["no"]));
        let name = case.name;
        assert_eq!(run.asked.len(), 1, "{name}: {:?}", run.prompts);
        assert_eq!(run.code, 0, "{name}: {}\n{}", run.out, run.err);
        let text = place.read("config");
        let line = assert_asks_first(name, case.golden, &text);
        let config = place.config();
        assert_eq!(
            crate::config::global_auto_trust(Some(&config)),
            crate::config::AutoTrust::Off,
            "{name}"
        );
        assert_eq!(
            crate::config::global_orchestrator_autostart(Some(&config)),
            crate::config::OrchestratorAutostart::Off,
            "{name}"
        );
        let said = |words: &str| run.out.lines().filter(|row| row.contains(words)).count();
        if case.flags.contains(&"--no-orchestrator") {
            assert_eq!(said("ae orchestrator"), 0, "{name}: {}", run.out);
        } else {
            let line = line.unwrap_or_else(|| panic!("{name}: no reason in\n{text}"));
            assert!(line.contains("approval"), "{name}: {line}");
            assert_eq!(said(&line), 1, "{name}: {line}\n{}", run.out);
        }
        assert!(run.says_where(&config), "{name}: {}", run.out);
    }
}

/// The rows of the table with `--ask-first`: "no" without the question, at a
/// terminal and without one, and nothing without `--yes` and a terminal.
#[test]
fn askfirst_the_flag_answers_no_and_leaves_the_other_rules_alone() {
    let yes = frozen("all");
    for (by, tail, replies, code, prompts) in [
        (
            "--yes, no terminal",
            &["--yes", "--ask-first"][..],
            None,
            0,
            0,
        ),
        (
            "--yes, terminal",
            &["--ask-first", "--yes"],
            Some(&[][..]),
            0,
            0,
        ),
        // Three for the lead, the colead, three for the orchestrator, the palette.
        ("terminal", &["--ask-first"], Some(&[][..]), 0, 8),
        ("no terminal", &["--ask-first"], None, EXIT_FAILED, 0),
    ] {
        let place = Place::new("flag");
        let run = init(&place, &ALL, tail, replies);
        assert_eq!(run.code, code, "{by}: {}\n{}", run.out, run.err);
        assert_eq!(run.prompts.len(), prompts, "{by}: {:?}", run.prompts);
        assert!(run.asked.is_empty(), "{by}: {:?}", run.asked);
        assert!(!run.out.contains(QUESTION), "{by}: {}", run.out);
        if code == 0 {
            assert!(!run.out.contains("without asking"), "{by}: {}", run.out);
            assert_asks_first(by, yes, &place.read("config"));
        } else {
            // With --yes alone the person would get the opposite of the choice.
            assert!(run.err.contains("rerun with --yes"), "{by}: {}", run.err);
            assert!(run.err.contains("--ask-first"), "{by}: {}", run.err);
            assert!(place.files().is_empty(), "{by}: {:?}", place.files());
            assert!(!run.says_where(&place.config()), "{by}: {}", run.out);
            let (_, proposal) = run
                .out
                .split_once("\nProposed config for ")
                .and_then(|(_, rest)| rest.split_once(":\n"))
                .expect("the proposal");
            // The preview ends with one more line break than the file.
            let proposal = proposal.strip_suffix('\n').expect("the last line");
            assert_asks_first(by, yes, proposal);
        }
    }
    assert!(USAGE.contains("[--ask-first]"), "{USAGE}");

    let place = Place::new("hint");
    let plain = init(&place, &ALL, &[], None);
    assert!(!plain.err.contains("--ask-first"), "{}", plain.err);
    // Like every other flag of ae init, it counts once.
    let twice = init(&place, &ALL, &["--yes", "--ask-first", "--ask-first"], None);
    assert_eq!(twice.code, EXIT_USAGE, "{}", twice.err);
    assert!(place.files().is_empty(), "{:?}", place.files());
}

/// Enter alone or a word that is no answer asks again, three times in all. Then,
/// or at once when the terminal is closed, nothing is written.
#[test]
fn askfirst_enter_is_no_answer_and_three_tries_are_all() {
    for (replies, asked, written) in [
        (&["", "yes"][..], 2, Some(false)),
        (&["", "", "no"], 3, Some(true)),
        (&["maybe", "", "2"], 3, Some(true)),
        (&["", "3", "1"], 3, Some(false)),
        (&["", "", "", "yes"], 3, None),
        (&["maybe", "0", "without", "no"], 3, None),
        (&[], 1, None),
        (&[""], 2, None),
    ] {
        let place = Place::new("again");
        let run = init(&place, &ALL, &[], Some(replies));
        assert_eq!(run.asked.len(), asked, "{replies:?}: {:?}", run.prompts);
        if let Some(asks_first) = written {
            assert_eq!(run.code, 0, "{replies:?}: {}", run.err);
            let text = place.read("config");
            if asks_first {
                assert_asks_first("all", frozen("all"), &text);
            } else {
                assert_eq!(body(&text), body(frozen("all")), "{replies:?}");
            }
        } else {
            assert_eq!(run.code, EXIT_FAILED, "{replies:?}: {}", run.out);
            assert!(run.err.contains("config was not written"), "{}", run.err);
            assert!(place.files().is_empty(), "{replies:?}: {:?}", place.files());
            assert_eq!(run.prompts.last().map(String::as_str), Some("?"));
        }
    }
}

/// An existing config stays byte for byte. The answer goes into the proposal
/// alone, and the difference shows the skip flags that would go or come. With
/// `--force` the backup is the old file and the new file holds the answer.
#[test]
fn askfirst_an_existing_config_keeps_its_bytes_and_sees_the_flags_go_or_come() {
    const SKIPS_ROW: &str = "opus56h = \"claude --permission-mode bypassPermissions --model claude-opus-5-6 --effort high\"";
    const ASKS_ROW: &str = "opus56h = \"claude --model claude-opus-5-6 --effort high\"";
    for (tag, before, after, gone, come) in [
        ("go", "yes", "no", SKIPS_ROW, ASKS_ROW),
        ("come", "no", "yes", ASKS_ROW, SKIPS_ROW),
    ] {
        let place = Place::new(tag);
        let first = init(&place, &ALL, &[], Some(&[before]));
        assert_eq!(first.asked.len(), 1, "{tag}: {:?}", first.prompts);
        let old = place.read("config");

        let run = init(&place, &ALL, &[], Some(&[after]));
        assert_eq!(run.code, 0, "{tag}: {}", run.err);
        assert_eq!(place.read("config"), old, "{tag}");
        assert_eq!(place.files(), ["config", "config.proposed"], "{tag}");
        assert_eq!(
            run.says_where(&place.config()),
            after == "no",
            "{tag}: {}",
            run.out
        );
        let rows: Vec<&str> = run.out.lines().collect();
        assert!(rows.contains(&format!("-{gone}").as_str()), "{}", run.out);
        assert!(rows.contains(&format!("+{come}").as_str()), "{}", run.out);

        let forced = init(&place, &ALL, &["--force"], Some(&[after]));
        assert_eq!(forced.code, 0, "{tag}: {}", forced.err);
        let text = place.read("config");
        assert_eq!(body(&text), body(&place.read("config.proposed")), "{tag}");
        let backups: Vec<String> = place
            .files()
            .into_iter()
            .filter(|name| Path::new(name).extension().is_some_and(|end| end == "bak"))
            .collect();
        assert_eq!(backups.len(), 1, "{tag}: {backups:?}");
        assert_eq!(place.read(&backups[0]), old, "{tag}");
        if after == "no" {
            assert_asks_first(tag, frozen("all"), &text);
        } else {
            assert_eq!(body(&text), body(frozen("all")), "{tag}");
        }
    }
}

/// What a new person reads at the question about the orchestrator (firsthourfix194, row C).
const SEPARATE: &str = "It is a separate agent for all sessions and uses the same account. Choose none for a single agent.";
/// What the end says once the config is written and ae will start the orchestrator by itself.
const STARTS: &str = "The orchestrator starts with your first session. ae list shows it, ae stop orchestrator stops it until you start ae again.";

/// RED on `c730fdf98`: the question names the role alone.
///
/// Kills: the sentence at another role, after the prompt or twice, and one without a question.
#[test]
fn firsthour_the_orchestrator_question_says_what_a_choice_starts() {
    let place = Place::new("fh-question");
    let run = init(&place, &ALL, &[], Some(&["yes"]));
    let rows: Vec<&str> = run.out.lines().collect();
    let at = rows.iter().position(|row| *row == SEPARATE);
    let at = at.unwrap_or_else(|| panic!("no sentence: {}", run.out));
    let role = Role::Orchestrator.description();
    let above = format!("Orchestrator: {role}");
    assert!(rows[at - 1].ends_with(&above), "{}", run.out);
    let prompt = rows[at + 1];
    assert!(prompt.starts_with("Orchestrator harness ["), "{prompt}");
    assert_eq!(run.out.matches(SEPARATE).count(), 1, "{}", run.out);

    for (by, tail, replies) in [
        ("--yes", &["--yes"][..], None),
        (
            "--no-orchestrator",
            &["--no-orchestrator"],
            Some(&["yes"][..]),
        ),
        ("--orchestrator", &SETTLED, Some(&["yes"][..])),
    ] {
        let place = Place::new("fh-settled");
        let run = init(&place, &ALL, tail, replies);
        assert_eq!(run.code, 0, "{by}: {}", run.err);
        assert!(!run.out.contains("separate agent"), "{by}: {}", run.out);
    }
}

/// The line stands where it is true: an orchestrator was chosen, the config is written, and the
/// config lets ae start the orchestrator. The config itself is read by the product's own reader.
///
/// RED on `c730fdf98`: no line.
///
/// Kills: the line for no orchestrator, for answer "no" or `--ask-first`, where ae starts nothing by
/// itself, for a config that was not written, and one below the next command.
#[test]
fn firsthour_the_end_names_the_orchestrator_that_ae_will_start() {
    let none = "--no-orchestrator";
    for (by, tools, tail, replies, told) in [
        ("yes", &ALL[..], &[][..], Some(&["yes"][..]), true),
        ("--yes", &ALL, &["--yes"], None, true),
        ("--force", &ALL, &["--yes", "--force"], None, true),
        ("a settled one", &ALL, &SETTLED, Some(&["yes"][..]), true),
        ("none", &ALL, &["--yes", none], None, false),
        ("another tool", &["grok"], &["--yes"], None, true),
        ("no", &ALL, &[], Some(&["no"][..]), false),
        ("--ask-first", &ALL, &["--yes", "--ask-first"], None, false),
    ] {
        let place = Place::new("fh-end");
        if tail.contains(&"--force") {
            fs::write(place.config(), "# mine\n").expect("an older config");
        }
        let run = init(&place, tools, tail, replies);
        assert_eq!(run.code, 0, "{by}: {}", run.err);
        let config = place.config();
        let starts = crate::config::global_orchestrator_autostart(Some(&config))
            == crate::config::OrchestratorAutostart::On;
        let chosen = place.read("config").contains("\norchestrator = ");
        assert_eq!(starts && chosen, told, "SETUP: {by}");
        let rows: Vec<&str> = run.out.lines().rev().take(2).collect();
        assert_eq!(rows[0], "Next, in your project folder: ae <name>", "{by}");
        assert_eq!(rows[1] == STARTS, told, "{by}: {}", run.out);
        let count = run.out.matches("The orchestrator starts").count();
        assert_eq!(count, usize::from(told), "{by}: {}", run.out);
    }
}

/// CONTROL: no config was written, so nothing starts.
#[test]
fn firsthour_an_init_that_writes_nothing_promises_no_orchestrator() {
    for (by, older, tail, replies) in [
        ("a preview", false, &[][..], None),
        ("a proposal", true, &["--yes"], None),
        ("no answer", false, &[], Some(&[][..])),
    ] {
        let place = Place::new("fh-nothing");
        if older {
            fs::write(place.config(), "# mine\n").expect("an older config");
        }
        let run = init(&place, &ALL, tail, replies);
        assert!(
            !run.out.contains("The orchestrator starts"),
            "{by}: {}",
            run.out
        );
        let written = place.files().contains(&"config".to_owned());
        assert_eq!(written, older, "SETUP: {by}");
    }
}
