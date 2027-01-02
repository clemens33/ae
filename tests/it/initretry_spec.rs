//! Acceptance (firstrun212, F2): a wrong answer in `ae init` costs one line, not every answer.
//!
//! ORACLE: the requirement. A wrong answer gives one line that names the valid answers and asks
//! the same question again. Earlier answers stay. Three wrong answers to one question end init
//! and write nothing. A closed terminal ends it at once.

#![allow(
    clippy::disallowed_methods,
    reason = "unit fixtures inspect their own temporary config files"
)]

use super::initrender_spec::discovered;
use super::tests::Scratch;
use super::*;

/// One question: what its prompt starts with, what this person answers, and every answer that it
/// names as valid.
struct Question {
    prompt: &'static str,
    answer: &'static str,
    valid: &'static [&'static str],
}

const CLAUDE: &[&str] = &[
    "claude-opus-5-6",
    "claude-fable-5-2",
    "claude-sonnet-5-6",
    "claude-haiku-5-5",
];
const CODEX: &[&str] = &[
    "gpt-6.2-sol",
    "gpt-6.3-astra",
    "gpt-6.1-terra",
    "gpt-6-luna",
];
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

const fn question(
    prompt: &'static str,
    answer: &'static str,
    valid: &'static [&'static str],
) -> Question {
    Question {
        prompt,
        answer,
        valid,
    }
}

/// Every question of `ae init` with Claude Code, Codex and one further account home, in order. No
/// answer is a default, so a lost answer shows in the file.
const QUESTIONS: [Question; 12] = [
    question("Lead harness [", "codex", &["claude", "codex"]),
    question("Lead model [", "gpt-6.1-terra", CODEX),
    question("Lead effort [", "low", EFFORTS),
    question("Colead harness [", "claude", &["claude", "codex", "solo"]),
    question("Colead model [", "claude-sonnet-5-6", CLAUDE),
    question("Colead effort [", "max", EFFORTS),
    question(
        "Orchestrator harness [",
        "claude",
        &["claude", "codex", "none"],
    ),
    question("Orchestrator model [", "claude-opus-5-6", CLAUDE),
    question("Orchestrator effort [", "low", EFFORTS),
    question("Your choice (1 or 2): ", "no", &["1", "2"]),
    question("Palette [", "b", &["darcula", "a", "b"]),
    question("Add client ", "y", &["y", "n"]),
];

struct Run {
    code: u8,
    out: String,
    err: String,
    config: Option<String>,
    files: usize,
}

/// `ae init <tail>` at a terminal that gives `typed` and is then closed.
fn init(tag: &str, tools: &[&str], tail: &[&str], typed: &str) -> Run {
    let scratch = Scratch::new(&format!("retry-{tag}"));
    let home = scratch.0.join("home");
    fs::create_dir_all(home.join(".claude-work/projects")).expect("an account home");
    let place = scratch.0.join("place");
    fs::create_dir_all(&place).expect("a config folder");
    let path = place.join("config");
    let tail: Vec<String> = tail.iter().map(|word| (*word).to_owned()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_with(
        &path,
        &tail,
        &discovered(tools),
        || homes::candidates(&home, |tool| tools.contains(&tool)),
        Some(&mut typed.as_bytes()),
        &mut out,
        &mut err,
    )
    .expect("streams");
    Run {
        code,
        out: String::from_utf8_lossy(&out).into_owned(),
        err: String::from_utf8_lossy(&err).into_owned(),
        config: fs::read_to_string(&path).ok(),
        files: fs::read_dir(&place).expect("the config folder").count(),
    }
}

/// The answers up to and without question `end`, each on its line.
fn answers(end: usize) -> String {
    QUESTIONS[..end]
        .iter()
        .fold(String::new(), |typed, asked| typed + asked.answer + "\n")
}

/// A config without its first line, which holds the day.
fn body(run: &Run) -> &str {
    let text = run
        .config
        .as_deref()
        .unwrap_or_else(|| panic!("no config: {}\n{}", run.out, run.err));
    text.split_once('\n').expect("a header line").1
}

/// What stands between each prompt of `asked` and the end of the line that it is on. Input has no
/// echo here, so this is the line that answers a wrong word.
fn said(run: &Run, asked: &Question) -> Vec<String> {
    run.out
        .split(asked.prompt)
        .skip(1)
        .map(|after| {
            let line = after.trim_start_matches('\n').lines().next();
            let line = line.unwrap_or_default();
            // The rest of a prompt ends with a colon and a space; this prompt may hold none.
            line.rsplit_once("): ")
                .or_else(|| line.rsplit_once("]: "))
                .map_or(line, |(_, said)| said)
                .to_owned()
        })
        .collect()
}

/// Whether `line` names `answer` as a word of its own.
fn names(line: &str, answer: &str) -> bool {
    line.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '.'))
        .map(|word| word.trim_matches('.'))
        .any(|word| {
            word.eq_ignore_ascii_case(answer)
                || (answer == "y" && word.eq_ignore_ascii_case("yes"))
                || (answer == "n" && word.eq_ignore_ascii_case("no"))
        })
}

const TOOLS: [&str; 2] = ["claude", "codex"];

fn nothing_written(run: &Run, name: &str) {
    assert_eq!(run.code, EXIT_FAILED, "{name}: {}\n{}", run.out, run.err);
    assert_eq!(run.files, 0, "{name}: a file was written");
    assert!(
        run.err.contains("config was not written"),
        "{name}: {}",
        run.err
    );
}

/// RED on `306f9b936`: the first wrong word ends init.
///
/// Kills: a question that starts again from the first one, a lost earlier answer, a silent repeat,
/// and a line that leaves out a valid answer.
#[test]
fn initretry_a_wrong_answer_names_the_valid_ones_and_repeats_only_its_question() {
    let whole = answers(QUESTIONS.len());
    let plain = init("plain", &TOOLS, &[], &whole);
    assert_eq!(plain.code, 0, "SETUP: {}\n{}", plain.out, plain.err);
    for asked in &QUESTIONS {
        assert_eq!(plain.out.matches(asked.prompt).count(), 1, "{}", plain.out);
    }
    for (at, asked) in QUESTIONS.iter().enumerate() {
        let typed = whole.split_at(answers(at).len());
        let run = init(
            "one",
            &TOOLS,
            &[],
            &format!("{}bogus\n{}", typed.0, typed.1),
        );
        let name = asked.prompt;
        assert_eq!(run.code, 0, "{name}: {}\n{}", run.out, run.err);
        assert_eq!(body(&run), body(&plain), "{name}: an answer was lost");
        for other in &QUESTIONS {
            let times = 1 + usize::from(other.prompt == name);
            assert_eq!(
                run.out.matches(other.prompt).count(),
                times,
                "{name}, {}: {}",
                other.prompt,
                run.out
            );
        }
        let line = &said(&run, asked)[0];
        for answer in asked.valid {
            assert!(names(line, answer), "{name}: no {answer} in {line:?}");
        }
        // One line more than the run without the mistake, apart from the repeated question.
        let repeat = if name.starts_with("Your choice") {
            plain
                .out
                .split_once("May agents run commands")
                .and_then(|(_, rest)| rest.split_once(name))
                .map_or(0, |(block, _)| block.matches('\n').count())
        } else {
            0
        };
        let lines = |run: &Run| run.out.matches('\n').count();
        let more = lines(&run) - lines(&plain);
        assert!(
            more == 1 || more == 1 + repeat,
            "{name}: {more} lines more: {}",
            run.out
        );
        assert!(!run.err.contains("config was not written"), "{}", run.err);
    }
}

/// RED on `306f9b936`.
///
/// Kills: one count of tries for the whole of init.
#[test]
fn initretry_each_question_has_its_own_three_tries() {
    let plain = init("plain2", &TOOLS, &[], &answers(QUESTIONS.len()));
    let typed = QUESTIONS.iter().fold(String::new(), |typed, asked| {
        typed + "bogus\n0\n" + asked.answer + "\n"
    });
    let run = init("two", &TOOLS, &[], &typed);
    assert_eq!(run.code, 0, "{}\n{}", run.out, run.err);
    assert_eq!(body(&run), body(&plain));
    for asked in &QUESTIONS {
        let count = run.out.matches(asked.prompt).count();
        assert_eq!(count, 3, "{}: {}", asked.prompt, run.out);
    }
}

/// RED on `306f9b936`: one wrong word is enough, and the last line blames an "overlong" answer.
///
/// Kills: a fourth try, a later question after the third, and the old words.
#[test]
fn initretry_three_wrong_answers_to_one_question_write_nothing() {
    for (at, asked) in QUESTIONS.iter().enumerate() {
        let name = asked.prompt;
        let typed = format!("{}bogus\n0\nbogus\n{}\n\n\n", answers(at), asked.answer);
        let run = init("three", &TOOLS, &[], &typed);
        nothing_written(&run, name);
        assert_eq!(run.out.matches(name).count(), 3, "{name}: {}", run.out);
        for later in &QUESTIONS[at + 1..] {
            assert!(!run.out.contains(later.prompt), "{name}: {}", run.out);
        }
        for word in ["invalid, incomplete", "overlong"] {
            assert!(!run.err.contains(word), "{name}: {}", run.err);
        }
    }
}

/// CONTROL: a closed terminal is no wrong answer, also after half a word.
///
/// Kills: a loop that reads the end of the input three times.
#[test]
fn initretry_a_closed_terminal_ends_at_once() {
    for (at, asked) in QUESTIONS.iter().enumerate() {
        for half in ["", "bo"] {
            let run = init("closed", &TOOLS, &[], &(answers(at) + half));
            nothing_written(&run, asked.prompt);
            let count = run.out.matches(asked.prompt).count();
            assert_eq!(count, 1, "{} {half:?}: {}", asked.prompt, run.out);
        }
    }
}

/// A role without a model and an effort cannot take a flag for one of them. Its name is a wrong
/// answer like any other, and the flag stays.
///
/// RED on `306f9b936`.
///
/// Kills: a dropped flag, and an init that still ends at this one wrong answer.
#[test]
fn initretry_a_choice_that_would_drop_a_flag_is_asked_again() {
    let settled = ["--no-orchestrator", "--palette", "a", "--ask-first"];
    let tools = ["claude", "codex", "grok"];
    for (flags, typed, prompt, kept) in [
        (
            ["--lead-effort", "low", "--colead", "sol62x"],
            "grok\nclaude\nclaude-opus-5-6\nn\n",
            "Lead harness [",
            "opus56-low",
        ),
        (
            ["--colead-effort", "low", "--lead", "opus56x"],
            "solo\nclaude\nclaude-opus-5-6\nn\n",
            "Colead harness [",
            "opus56-low",
        ),
    ] {
        let run = init("flag", &tools, &[&settled[..], &flags].concat(), typed);
        assert_eq!(run.code, 0, "{prompt}: {}\n{}", run.out, run.err);
        assert_eq!(run.out.matches(prompt).count(), 2, "{}", run.out);
        assert!(body(&run).contains(kept), "{prompt}: {}", body(&run));
    }
}

/// An effort given as a flag limits the harnesses and the models that fit. Any other one is a
/// wrong answer, which is asked again.
///
/// RED on `306f9b936`.
///
/// Kills: an init that ends without a reason after the last answer.
#[test]
fn initretry_a_choice_that_cannot_take_the_effort_of_a_flag_is_asked_again() {
    let tail = [
        "--colead-effort",
        "ultra",
        "--lead",
        "opus56x",
        "--no-orchestrator",
        "--palette",
        "a",
        "--ask-first",
    ];
    let typed = "claude\ncodex\ngpt-6-luna\ngpt-6.2-sol\nn\n";
    let run = init("effort", &TOOLS, &tail, typed);
    assert_eq!(run.code, 0, "{}\n{}", run.out, run.err);
    for prompt in ["Colead harness [", "Colead model ["] {
        assert_eq!(run.out.matches(prompt).count(), 2, "{prompt}: {}", run.out);
    }
    assert!(body(&run).contains("sol62-ultra"), "{}", body(&run));
}
