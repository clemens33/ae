//! The servers and skills that a lead names for a slim worker, through the public commands: spawn,
//! list, stop and resume, relaunch and reseat. The bench is that of `slim_spawn_spec.rs`.
//!
//! `slim_tools_run_spec.rs` judges word for word what one start hands the client. Here a start only
//! has to show the server `house` and the skill `pdf` of the account that it runs on.

use std::fmt::Write as _;
use std::fs;

use ae::json::Value;

use super::super::{
    BRIEF, Bench, CORE, PAIR, Start, WORKER, assert_normal, assert_slim, entry, had_a_turn,
    keeps_running, listed, skip, slim_rows, spawn, thin, worker_row,
};
use super::{LAYER, SOL, told};

/// A mark in the values of every server.
const SECRET: &str = "SECRET-MARK";

/// The worker of most tests here, with its options in no special order.
const FURNISHED: [&str; 10] = [
    WORKER, "--using", PAIR, "--mcp", "house", "--slim", "--skill", "pdf", "--", BRIEF,
];
/// Its row.
const ROW: &str = "slim.spawned.0=on+mcp=house+skill=pdf";

/// The accounts of Claude: the record and the folder with the skills.
const WORK: [&str; 2] = [".claude-work/.claude.json", ".claude-work"];
const DEFAULT: [&str; 2] = [".claude.json", ".claude"];

#[track_caller]
fn put(bench: &Bench, path: &str, text: &str) {
    let path = bench.rig.scratch.join(path);
    let folder = path
        .parent()
        .is_some_and(|dir| fs::create_dir_all(dir).is_ok());
    assert!(
        folder && fs::write(&path, text).is_ok(),
        "SETUP: {}",
        path.display()
    );
}

/// Give a Claude account the servers in `names`. The client allows no blank and no control
/// character in a name, so the last two come from an edit by hand.
fn add_servers(bench: &Bench, record: &str, names: &[&str]) {
    let mut entries = String::new();
    for name in names {
        let _ = write!(entries, r#""{name}":{{"command":"{SECRET}"}},"#);
    }
    let by_hand = r#""with blank":{},"red\u001b[31m":{}"#;
    let text = format!(r#"{{"mcpServers":{{{entries}{by_hand}}}}}"#);
    put(bench, record, &text);
}

fn add_skill(bench: &Bench, account: &str, name: &str) {
    put(
        bench,
        &format!("{account}/skills/{name}/SKILL.md"),
        "Read me.\n",
    );
}

/// Two servers and two skills in the second account of each client.
fn furnish(bench: &Bench) {
    add_servers(bench, WORK[0], &["house", "garden"]);
    let layer = format!(
        "[mcp_servers.house]\ncommand = \"{SECRET}\"\n\n[mcp_servers.garden]\nurl = \"{SECRET}\"\n"
    );
    put(bench, LAYER, &layer);
    for account in [WORK[1], ".codex-work"] {
        add_skill(bench, account, "pdf");
        add_skill(bench, account, "docx");
    }
}

/// Whether `text` has this path of the bench, in either spelling of its scratch folder.
fn has_path(bench: &Bench, text: &str, path: &str) -> bool {
    let scratch = &bench.rig.scratch;
    let real = fs::canonicalize(scratch).unwrap_or_else(|_| scratch.to_path_buf());
    [scratch.join(path), real.join(path)]
        .iter()
        .any(|file| text.contains(&file.display().to_string()))
}

/// The start has `house` and `pdf` of this Claude account, and its settings let no other server in.
#[track_caller]
fn assert_furnished(bench: &Bench, start: &Start, [record, folder]: [&str; 2]) {
    let files = start.values(&["--mcp-config"]);
    let sound = files.len() == 1 && files[0].ends_with(".claude.json");
    assert!(sound && has_path(bench, files[0], record), "{start:?}");
    let settings = start.values(&["--settings"]).concat();
    assert!(
        settings.contains(r#""allowedMcpServers":[{"serverName":"house"}]"#),
        "{settings}"
    );
    let told = start.values(&["--append-system-prompt"]).concat();
    let skill = format!("{folder}/skills/pdf/SKILL.md");
    assert!(has_path(bench, &told, &skill), "{told}");
    assert!(!start.argv.concat().contains(SECRET), "{start:?}");
}

/// T1, T2, T9, T14: both clients, beside a normal lead.
#[test]
fn a_slim_worker_gets_the_tools_of_its_task_and_the_list_shows_them() {
    if skip() {
        return;
    }
    let bench = thin("toolone");
    furnish(&bench);
    spawn(&bench, &FURNISHED).accepted("a worker with a server and a skill");
    let first = bench.start("claude", "b", 1);
    assert_furnished(&bench, &first, WORK);
    assert!(!first.argv.concat().contains(BRIEF), "{first:?}");

    let words = [
        "second",
        "--using",
        SOL,
        "--slim=bare",
        "--skill=pdf",
        "--mcp=house",
        "--mcp",
        "garden",
        "--",
        BRIEF,
    ];
    spawn(&bench, &words).accepted("a Codex worker with two servers and a skill");
    let second = bench.start("codex", "b", 1);
    assert_eq!(
        second.settings("mcp_servers"),
        [concat!(
            r#"{"codex_tui"={url="http://127.0.0.1",enabled=false},"#,
            r#""garden"={enabled=true},"house"={enabled=true}}"#
        )],
        "{second:?}"
    );
    let text = told(&second);
    let skill = ".codex-work/skills/pdf/SKILL.md";
    assert!(has_path(&bench, &text, skill), "{text}");

    let rows = [ROW, "slim.spawned.1=bare+mcp=house+mcp=garden+skill=pdf"];
    assert_eq!(slim_rows(&bench), rows);
    let shown = [WORKER, "second", "lead"].map(|name| listed(&bench, name));
    assert!(shown[0].contains(" · slim +house +pdf"), "{shown:?}");
    assert!(
        shown[1].contains(" · slim bare +house +garden +pdf"),
        "{shown:?}"
    );
    let list = |names: &[&str]| Some(Value::Arr(names.iter().copied().map(Value::str).collect()));
    for (name, expected) in [
        (
            WORKER,
            [Some(Value::str("on")), list(&["house"]), list(&["pdf"])],
        ),
        (
            "second",
            [
                Some(Value::str("bare")),
                list(&["house", "garden"]),
                list(&["pdf"]),
            ],
        ),
        ("lead", [None, None, None]),
    ] {
        let seat = entry(&bench, name);
        let members = ["slim", "mcp", "skill"].map(|key| seat.get(key).cloned());
        assert_eq!(members, expected, "{seat}");
    }
    let facts = bench.facts();
    for text in [&facts.meta, &facts.events, &shown.concat()] {
        assert!(!text.contains(SECRET), "{text}");
    }
}

/// The request fails and creates nothing: no row, no event, no pane, no start. Gives its message,
/// which has no value of a server and no name that nobody can ask for.
#[track_caller]
fn refusal(bench: &Bench, words: &[&str]) -> String {
    let before = bench.facts();
    let said = spawn(bench, words);
    assert!(matches!(said.code, Some(1 | 2)), "{words:?}: {said:?}");
    assert_eq!(bench.facts(), before, "{words:?} creates nothing: {said:?}");
    let text = said.text();
    for foreign in [SECRET, "\u{1b}", "with blank"] {
        assert!(!text.contains(foreign), "{words:?}, {foreign:?}: {said:?}");
    }
    text
}

/// T6, T16: the lead sees what it can ask for. A layer of the project is not the account of the
/// worker, a folder without the file is no skill, and the entry that ae writes for the screen of
/// Codex is no server of anybody.
#[test]
fn a_name_that_the_account_does_not_have_creates_nothing_and_shows_the_known_ones() {
    if skip() {
        return;
    }
    let bench = thin("toolno");
    furnish(&bench);
    let porch = format!("[mcp_servers.porch]\ncommand = \"{SECRET}\"\n");
    put(&bench, "project/.codex/config.toml", &porch);
    for account in [WORK[1], ".codex-work"] {
        put(
            &bench,
            &format!("{account}/skills/porch/notes.md"),
            "None.\n",
        );
    }
    for profile in [PAIR, SOL] {
        for (option, known) in [("--mcp", ["house", "garden"]), ("--skill", ["pdf", "docx"])] {
            // On a Mac the file system finds `PDF` too, and then the row would have a wrong name.
            for name in ["porch", "HOUSE", "PDF", "codex_tui"] {
                let words = [
                    WORKER, "--using", profile, "--slim", option, name, "--", BRIEF,
                ];
                let text = refusal(&bench, &words);
                for word in [name, known[0], known[1]] {
                    assert!(text.contains(word), "{words:?}: no {word}: {text}");
                }
                let shown = text.contains("codex_tui");
                assert_eq!(shown, name == "codex_tui", "{words:?}: {text}");
            }
        }
    }
    // One name of two is enough.
    let mut both = FURNISHED;
    both[7] = "porch";
    assert!(refusal(&bench, &both).contains("porch"));

    put(&bench, WORK[0], &format!("{{\"mcpServers\":{{\"{SECRET}"));
    let text = refusal(&bench, &FURNISHED);
    assert!(text.contains(".claude.json"), "a damaged record: {text}");

    furnish(&bench);
    spawn(&bench, &FURNISHED).accepted("control: the sound request");
    assert_furnished(&bench, &bench.start("claude", "b", 1), WORK);
}

/// T7: the owner gets the command for exactly this account. ae runs nothing: the client of the bench
/// notes every start.
#[test]
fn an_account_without_a_server_shows_the_owner_the_command_that_adds_one() {
    if skip() {
        return;
    }
    let bench = thin("toolnone");
    let local = r#"{"projects":{"/one":{"mcpServers":{"house":{"command":"SECRET-MARK"}}}}}"#;
    for record in [None, Some(r#"{"mcpServers":{}}"#), Some(local)] {
        for (profile, path, account) in
            [(PAIR, WORK[0], Some(WORK[1])), ("otherx", DEFAULT[0], None)]
        {
            if let Some(record) = record {
                put(&bench, path, record);
            }
            let words = [
                WORKER, "--using", profile, "--slim", "--mcp", "house", "--", BRIEF,
            ];
            let text = refusal(&bench, &words);
            let Some((before, _)) = text.split_once("claude mcp add --scope user house") else {
                panic!("{profile}, {record:?}: the command: {text}");
            };
            let place = before
                .rsplit_once("CLAUDE_CONFIG_DIR=")
                .map(|(_, path)| path);
            let right = match (place, account) {
                (Some(place), Some(account)) => has_path(&bench, place, account),
                (place, account) => place.is_none() && account.is_none(),
            };
            assert!(right, "{profile}, {record:?}: the account: {text}");
        }
    }
}

/// T1: a request that says nothing clear. The last names are sound, and together they are too long.
#[test]
fn a_name_that_is_no_name_creates_nothing() {
    if skip() {
        return;
    }
    let bench = thin("toolbad");
    furnish(&bench);
    let long = ["a", "b", "c", "d", "e"].map(|letter| letter.repeat(60));
    let mut many = vec!["--slim"];
    for name in &long {
        add_skill(&bench, WORK[1], name);
        many.extend(["--skill", name.as_str()]);
    }
    let cases: [(&[&str], &str); 11] = [
        (&["--mcp", "house"], "--slim"),
        (&["--skill", "pdf"], "--slim"),
        (&["--slim", "--mcp", ""], "--mcp"),
        (&["--slim", "--mcp="], "--mcp"),
        (&["--slim", "--mcp", "none"], "--mcp"),
        (&["--slim", "--mcp", "with blank"], "--mcp"),
        (&["--slim", "--mcp", "house", "--mcp", "house"], "--mcp"),
        (&["--slim", "--skill", "../pdf"], "--skill"),
        (&["--slim", "--skill", "pdf,docx"], "--skill"),
        (&["--slim", "--skill", "pdf", "--skill=pdf"], "--skill"),
        (&many, "--skill"),
    ];
    for (options, what) in cases {
        let words = [&[WORKER, "--using", PAIR][..], options, &["--", BRIEF]].concat();
        let before = bench.facts();
        let said = spawn(&bench, &words);
        assert!(matches!(said.code, Some(1 | 2)), "{options:?}: {said:?}");
        assert_eq!(bench.facts(), before, "{options:?}: {said:?}");
        assert!(said.text().contains(what), "{options:?}: {said:?}");
    }
}

/// T2, T10, T11: a stop and a resume keep the row and the tools. The owner takes the server away and
/// gives it back later: the worker starts without it and says so, and then it has it again.
#[test]
fn a_worker_comes_back_with_its_tools_as_far_as_the_account_has_them() {
    if skip() {
        return;
    }
    let bench = thin("toolstop");
    furnish(&bench);
    spawn(&bench, &FURNISHED).accepted("a worker with a server and a skill");
    let first = bench.start("claude", "b", 1);
    let id = first.values(&["--session-id"]).concat();
    had_a_turn(&bench, WORK[1], &id);
    bench.stop();
    bench.launch().accepted("the session resumes");
    let again = bench.start("claude", "b", 2);
    assert_eq!(again.values(&["--resume"]), [id.as_str()], "{again:?}");
    assert_furnished(&bench, &again, WORK);

    add_servers(&bench, WORK[0], &["garden"]);
    bench.end_worker();
    bench.relaunch().accepted("a start without the server");
    let without = bench.start("claude", "b", 3);
    assert_slim(&bench, &without, WORK[1], "on", CORE);
    let text = without.values(&["--append-system-prompt"]).concat();
    let missed =
        |line: &str| line.to_lowercase().contains("not available") && line.contains("house");
    assert!(text.lines().any(missed), "{text}");
    assert_eq!(slim_rows(&bench), [ROW]);

    furnish(&bench);
    bench.end_worker();
    bench.relaunch().accepted("a start with the server again");
    assert_furnished(&bench, &bench.start("claude", "b", 4), WORK);
}

/// T12: ae looks into the new account before it stops the client. A move that goes on takes the
/// server and the skill of that account, and `--no-slim` asks for no name at all.
#[test]
fn a_reseat_needs_the_tools_in_the_new_account_and_names_the_way_out() {
    if skip() {
        return;
    }
    let bench = thin("toolmove");
    furnish(&bench);
    put(&bench, LAYER, "[mcp_servers.garden]\ncommand = \"one\"\n");
    spawn(&bench, &FURNISHED).accepted("a worker with a server and a skill");
    let first = bench.start("claude", "b", 1);
    assert_furnished(&bench, &first, WORK);
    for what in ["house", "--no-slim"] {
        keeps_running(&bench, "otherx", what);
        keeps_running(&bench, SOL, what);
    }
    add_servers(&bench, DEFAULT[0], &["house"]);
    keeps_running(&bench, "otherx", "pdf");

    add_skill(&bench, DEFAULT[1], "pdf");
    let id = first.values(&["--session-id"]).concat();
    had_a_turn(&bench, WORK[1], &id);
    bench.end_worker();
    let moved = bench.reseat(&["--using", "otherx"]);
    moved.accepted("an account with both");
    assert_furnished(&bench, &bench.start("claude", "a", 2), DEFAULT);
    assert_eq!(slim_rows(&bench), [ROW]);

    // The way out that the refusal names, on an account without the server.
    add_servers(&bench, WORK[0], &["garden"]);
    had_a_turn(&bench, DEFAULT[1], &worker_row(&bench, "harness_session"));
    bench.end_worker();
    let back = bench.reseat(&["--using", PAIR, "--no-slim"]);
    back.accepted("the normal form");
    assert_normal(&bench.start("claude", "b", 2));
    assert_eq!(slim_rows(&bench), Vec::<String>::new());
}
