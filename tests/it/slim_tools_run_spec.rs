//! The servers and skills that a lead names for a slim worker, judged at one start: what `_run`
//! hands the client of a worker with a row like `slim.spawned.0=on+mcp=house+skill=pdf`.
//!
//! ae hands over names and paths. The client reads the definition of a server in its own file, where
//! every value has a mark here that must never leave it. The fixture and the core text are those of
//! `slim_run_spec.rs`, and the layers of Codex those of `slim_codex_run_spec.rs`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use ae::json::Value;

use super::super::{
    ADDED, CONVERSATION, CORE, KEY, NO_SERVERS, Rig, Started, assert_added as assert_plain, claude,
    configure, excluded, names, ran_before, resolved, rest, row, seat, start, value, worker,
};
use super::{assert_added, assert_no_secret, begin, codex, layer, plant, told};

/// The record of a Claude account. ae takes the names of the servers and the two ids out of it. The
/// client gives no server a dot, a blank or an empty name, so the last three come from an edit by
/// hand.
const RECORD: &str = r#"{
  "mcpServers": {
    "house": {"type": "http", "url": "SECRET-MARK-1", "headers": {"Key": "SECRET-MARK-2"}},
    "garden": {"command": "SECRET-MARK-3", "args": ["SECRET-MARK-4"], "env": {"KEY": "SECRET-MARK-5"}},
    "with.dot": {"type": "sse", "url": "SECRET-MARK-6"},
    "with blank": {},
    "": {"command": "SECRET-MARK-9"}
  },
  "oauthAccount": {
    "accountUuid": "0b51c3ae-0000-4000-8000-00000000000a",
    "emailAddress": "SECRET-MARK-7",
    "organizationUuid": "7d20f1c4-0000-4000-8000-00000000000b"
  },
  "projects": {"/some/folder": {"mcpServers": {"local": {"command": "SECRET-MARK-8"}}}}
}"#;

/// Where the client keeps the skills that this account gets from claude.ai.
const SYNCED: &str = "skills/synced/\
    7d20f1c4-0000-4000-8000-00000000000b_0b51c3ae-0000-4000-8000-00000000000a";

const SKILL: &str = "---\nname: pdf\ndescription: SKILL-MARK-1\n---\nSKILL-MARK-2\n";

/// The settings of a slim Claude start by their keys.
fn settings_of(started: &Started, case: &str) -> BTreeMap<String, Value> {
    let text = value(&started.argv, "--settings").unwrap_or_default();
    match ae::json::parse(text) {
        Ok(Value::Obj(fields)) => fields.into_iter().collect(),
        other => panic!("{case}: settings: {other:?} {}", started.said),
    }
}

/// A list of servers in the settings, as ae writes it, in the order of the names. An entry has the
/// name of its server and nothing else.
fn servers(names: &[&str]) -> Vec<String> {
    let entry = |name: &&str| format!(r#"{{"serverName":"{name}"}}"#);
    names.iter().map(entry).collect()
}

/// The words of `rest`, but not the id of a new conversation, because each start draws another one.
/// The recorded id stays in, so a start that loses its conversation shows.
fn steady(argv: &[String]) -> Vec<&str> {
    let drawn = value(argv, "--session-id").filter(|id| *id != CONVERSATION);
    let mut words = rest(argv);
    words.retain(|word| Some(*word) != drawn);
    words
}

/// The client reads the servers in `record`. Its settings let `chosen` through and keep `others`
/// out, but for the empty name: with that one in a list the client waits at a dialog. Everything
/// else is `plain`, the slim start of the same seat without a name.
#[track_caller]
fn assert_servers(
    rig: &Rig,
    (started, plain): (&Started, &Started),
    record: &Path,
    (chosen, others): (&[&str], &[&str]),
    case: &str,
) {
    assert!(started.ran, "{case}: {}", started.said);
    let argv = &started.argv;
    assert_eq!(steady(argv), steady(&plain.argv), "{case}");
    for flag in ADDED {
        let count = argv.iter().filter(|word| *word == flag).count();
        assert_eq!(count, 1, "{case}: one {flag}: {argv:?}");
    }
    // `rest` leaves the values of the slim words out.
    for flag in ["--tools", "--system-prompt-snapshot"] {
        assert_eq!(
            value(argv, flag),
            value(&plain.argv, flag),
            "{case}: {flag}"
        );
    }
    let mut words = argv.iter().skip_while(|word| *word != "--mcp-config");
    let file = words.nth(1).map(Path::new);
    assert!(
        file == Some(record) || file == Some(resolved(rig, record).as_path()),
        "{case}: the record of the account: {argv:?}"
    );
    // The option takes any number of values, so another option has to follow.
    let after = words.next().map_or("--", String::as_str);
    assert!(after.starts_with("--"), "{case}: a second value {after:?}");

    let (mut now, before) = (settings_of(started, case), settings_of(plain, case));
    for (key, expected) in [("allowedMcpServers", chosen), ("deniedMcpServers", others)] {
        let Some(Value::Arr(entries)) = now.remove(key) else {
            panic!("{case}: a list {key}: {argv:?}");
        };
        let mut listed: Vec<String> = entries.iter().map(Value::render).collect();
        listed.sort_unstable();
        assert_eq!(listed, servers(expected), "{case}: {key}");
    }
    assert_eq!(now, before, "{case}: the other settings");
}

/// T3, T9, for the three ways to give a profile its account. The record of the account that is not
/// in use has a server of its own, so a look into the wrong file shows.
#[test]
fn a_claude_start_gets_its_named_servers_and_no_other() {
    let rig = worker("thin-tlclaude");
    let work = rig.home.join(".claude-work");
    let records = [&rig.home, &work].map(|folder| folder.join(".claude.json"));
    let by_row = format!("CLAUDE_CONFIG_DIR={} {}", work.display(), claude(&rig));
    for (kind, used) in [
        ("the default account", 0),
        ("a client", 1),
        ("a profile row", 1),
    ] {
        match kind {
            "a client" => rig.client_profile("custom", "claude", &work),
            "a profile row" => configure(&rig, &by_row, ""),
            _ => configure(&rig, &claude(&rig), ""),
        }
        plant(&records[used], RECORD.as_bytes());
        let other = RECORD.replace("garden", "stranger");
        plant(&records[1 - used], other.as_bytes());

        for (form, again, tools, chosen, others) in [
            (
                "on",
                false,
                "+mcp=house",
                &["house"][..],
                &["garden", "with blank", "with.dot"][..],
            ),
            (
                "bare",
                true,
                "+mcp=house+mcp=garden",
                &["garden", "house"][..],
                &["with blank", "with.dot"][..],
            ),
        ] {
            let case = format!("{kind}, {form}");
            // Only the default account has the conversation. The other two start a new one.
            let opened = |form: &str| {
                seat(&rig, "claude", &row(form));
                if again {
                    ran_before(&rig);
                }
                start(&rig)
            };
            let plain = opened(form);
            // The control: an account with servers changes nothing for a worker without a name.
            assert_eq!(value(&plain.argv, "--mcp-config"), Some(NO_SERVERS));
            excluded(&rig, &plain, &case);

            let started = opened(&format!("{form}{tools}"));
            let named = (chosen, others);
            assert_servers(&rig, (&started, &plain), &records[used], named, &case);
            assert_no_secret(&rig, &started, &case);
        }
    }
}

/// T3: the record can be a link, for a user who keeps it elsewhere. The client reads it like a file
/// and leaves the link in its place. Kills: a reader that takes a link for no record. The worker
/// would lose its server, and the owner would hear that the account has none.
#[test]
fn a_linked_record_is_the_record_of_its_account() {
    let rig = worker("thin-tllink");
    let record = rig.home.join(".claude.json");
    let elsewhere = rig.scratch.join("elsewhere/record.json");
    plant(&elsewhere, RECORD.as_bytes());
    std::os::unix::fs::symlink(&elsewhere, &record).expect("a link to the record");
    let opened = |form: &str| {
        seat(&rig, "claude", &row(form));
        start(&rig)
    };
    let plain = opened("on");
    let started = opened("on+mcp=house");
    // The client reads the same file through either path.
    let file = value(&started.argv, "--mcp-config").unwrap_or_default();
    let used = if names(&rig, file, &elsewhere) {
        &elsewhere
    } else {
        &record
    };
    let named = (&["house"][..], &["garden", "with blank", "with.dot"][..]);
    assert_servers(&rig, (&started, &plain), used, named, "a link");
    let text = started.seat_text();
    assert!(!is_missed(text, "house"), "{text}");
}

/// T4, T9, T16: also a server that the account keeps off, and one of the profile's own file.
#[test]
fn a_codex_start_gets_its_named_servers_and_no_other() {
    let rig = worker("thin-tlcodex");
    configure(&rig, &codex(&rig, "-p deep"), "");
    let account = r#"
[mcp_servers.plain]
command = "SECRET-MARK-1"
env = { TOKEN = "SECRET-MARK-2" }

[mcp_servers.idle]
url = "SECRET-MARK-3"
bearer_token_env_var = "SECRET-MARK-4"
enabled = false

[mcp_servers.web]
url = "SECRET-MARK-5"

[mcp_servers."with.dot"]
url = "SECRET-MARK-6"
"#;
    for (place, text) in [
        ("home", account),
        (
            "profile",
            "[mcp_servers.deep]\ncommand = \"SECRET-MARK-7\"\n",
        ),
        (
            "project",
            "[mcp_servers.porch]\ncommand = \"SECRET-MARK-8\"\n",
        ),
    ] {
        plant(&layer(&rig, place), text.as_bytes());
    }
    let table = concat!(
        r#"{"codex_tui"={url="http://127.0.0.1",enabled=false},"#,
        r#""deep"={enabled=true},"idle"={enabled=true},"plain"={enabled=true},"#,
        r#""porch"={command="false",enabled=false},"#,
        r#""web"={url="http://127.0.0.1",enabled=false},"#,
        r#""with.dot"={url="http://127.0.0.1",enabled=false}}"#
    );
    for (form, again) in [("on", false), ("bare", true)] {
        let case = format!("{form}, again {again}");
        let tools = format!("{form}+mcp=plain+mcp=idle+mcp=deep");
        let started = begin(&rig, &row(&tools), again);
        assert_added(&started, form, table, &case);
        assert_no_secret(&rig, &started, &case);
    }
}

/// The seat text of a slim start of `tool` in `form`.
fn text_of(rig: &Rig, tool: &str, form: &str) -> String {
    if tool == "codex" {
        return told(&begin(rig, &row(form), false));
    }
    seat(rig, "claude", &row(form));
    start(rig).seat_text().to_owned()
}

/// Whether a line of the text says that `name` is missing.
fn is_missed(text: &str, name: &str) -> bool {
    text.lines()
        .any(|line| line.to_lowercase().contains("not available") && line.contains(name))
}

/// A rig whose worker runs `tool`, with an account that has the server `house`.
fn furnished(tag: &str, tool: &str) -> Rig {
    let rig = worker(&format!("{tag}-{tool}"));
    if tool == "codex" {
        configure(&rig, &codex(&rig, ""), "");
        plant(
            &layer(&rig, "home"),
            b"[mcp_servers.house]\ncommand = \"SECRET-MARK\"\n",
        );
    } else {
        plant(&rig.home.join(".claude.json"), RECORD.as_bytes());
    }
    rig
}

/// T5: one short line for each name, and the text of the plain form around them. The worker learns
/// where the skill is and reads it by itself. It tells its owner when the server stays away.
#[test]
fn the_text_names_a_server_and_a_skill_in_short_lines() {
    for tool in ["claude", "codex"] {
        let rig = furnished("thin-tltext", tool);
        let file = rig.home.join(format!(".{tool}/skills/pdf/SKILL.md"));
        plant(&file, SKILL.as_bytes());
        let plain = text_of(&rig, tool, "on");
        for foreign in ["MCP", "SKILL"] {
            assert!(!plain.contains(foreign), "{tool}, control: {plain}");
        }

        let text = text_of(&rig, tool, "on+mcp=house+skill=pdf");
        for line in plain.lines() {
            assert!(text.contains(line), "{tool}: no {line:?}: {text}");
        }
        assert_eq!(text.matches(CORE).count(), 1, "{tool}: {text}");
        let line = |word: &str| {
            let mut found = text.lines().filter(|line| line.contains(word));
            let line = found.next().unwrap_or_else(|| panic!("{word}: {text}"));
            assert_eq!(found.next(), None, "{tool}: one line with {word}");
            line
        };
        let server = line("house");
        for word in ["MCP", "owner"] {
            assert!(server.contains(word), "{tool}: no {word}: {server}");
        }
        let skill = line("SKILL.md");
        assert!(names(&rig, skill, &file), "{tool}: {skill}");
        for word in ["house", "pdf"] {
            assert!(!is_missed(&text, word), "{tool}: {text}");
        }
        assert!(!text.contains("SKILL-MARK"), "{tool}: {text}");
        let more = text.len() - plain.len();
        assert!(more < 400 + file.as_os_str().len(), "{tool}: {more} bytes");
    }
}

/// T8: the first place that has the skill wins. Kills: a fixed place, a wrong order, and a check that
/// does not follow a link, because most skills of a user are links to a folder elsewhere.
#[test]
fn a_skill_comes_from_the_first_place_that_has_it() {
    for tool in ["claude", "codex"] {
        let rig = furnished("thin-tlskill", tool);
        let account = rig.home.join(format!(".{tool}"));
        let own = account.join("skills");
        let places = if tool == "claude" {
            vec![own.clone(), account.join(SYNCED)]
        } else {
            let shared = rig.home.join(".agents/skills");
            vec![own.clone(), shared, own.join(".system")]
        };
        let mut hidden: Vec<PathBuf> = Vec::new();
        for place in places.iter().rev() {
            let file = place.join("pdf/SKILL.md");
            plant(&file, SKILL.as_bytes());
            let text = text_of(&rig, tool, "on+skill=pdf");
            assert!(
                names(&rig, &text, &file),
                "{tool}, {}: {text}",
                file.display()
            );
            for old in &hidden {
                let shown = old.display();
                assert!(!names(&rig, &text, old), "{tool}, not {shown}: {text}");
            }
            hidden.push(file);
        }

        let elsewhere = rig.scratch.join("elsewhere");
        fs::rename(&own, &elsewhere).expect("the skills move");
        fs::create_dir(&own).expect("the place of the skills");
        let linked = own.join("pdf");
        std::os::unix::fs::symlink(elsewhere.join("pdf"), &linked).expect("a link to the skill");
        let text = text_of(&rig, tool, "on+skill=pdf");
        let either = [linked, elsewhere.join("pdf")];
        assert!(
            either
                .iter()
                .any(|folder| names(&rig, &text, &folder.join("SKILL.md"))),
            "{tool}, a link: {text}"
        );
    }
}

/// T10: the owner took the server or the skill away after the spawn. The start goes on, and nothing
/// else comes in the place of what is missing. A row stays as it is, so a tool that is back later
/// comes with the next start.
#[test]
fn a_claude_start_goes_on_without_what_the_account_no_longer_has() {
    let rig = worker("thin-tllost");
    let record = rig.home.join(".claude.json");
    let skills = rig.home.join(".claude/skills");
    // A synced skill of another account, and a folder in the place of the file.
    plant(&skills.join("synced/one_two/pdf/SKILL.md"), b"Another.\n");
    fs::create_dir_all(skills.join("pdf/SKILL.md")).expect("a folder");
    let rows = row("on+mcp=house+mcp=garden+skill=pdf");
    let opened = |rows: &str| {
        seat(&rig, "claude", rows);
        start(&rig)
    };
    let plain = opened(&row("on"));
    let shed = RECORD.replace("house", "shed");
    let neither = shed.replace("garden", "barn");
    for (kind, text) in [
        ("no record", None),
        ("one server is gone", Some(shed.as_str())),
        ("both servers are gone", Some(neither.as_str())),
        ("not JSON", Some(&RECORD[..90])),
        (
            "no table of servers",
            Some(r#"{"mcpServers":["SECRET-MARK"]}"#),
        ),
    ] {
        if let Some(text) = text {
            plant(&record, text.as_bytes());
        }
        let started = opened(&rows);
        assert!(started.ran, "{kind}: {}", started.said);
        let told = started.seat_text();
        for name in ["house", "pdf"] {
            assert!(is_missed(told, name), "{kind}: {name}: {told}");
        }
        assert!(!told.contains("SKILL.md"), "{kind}: {told}");
        let left = kind == "one server is gone";
        assert_eq!(is_missed(told, "garden"), !left, "{kind}: {told}");
        if left {
            let named = (&["garden"][..], &["shed", "with blank", "with.dot"][..]);
            assert_servers(&rig, (&started, &plain), &record, named, kind);
        } else {
            assert_plain(&started.argv, kind);
            excluded(&rig, &started, kind);
        }
        assert_no_secret(&rig, &started, kind);
        let meta = fs::read_to_string(rig.dir.join("meta")).expect("the meta");
        assert!(meta.contains(&rows), "{kind}: {meta}");
    }
}

/// T4, T10: Codex ends at once when a setting names a server that no layer defines. It reads the
/// layer of a project only when the user trusts that folder, so a server that stands only there
/// does not count.
#[test]
fn a_codex_start_goes_on_without_what_the_account_no_longer_has() {
    let rig = furnished("thin-tlgone", "codex");
    plant(
        &layer(&rig, "project"),
        b"[mcp_servers.porch]\ncommand = \"SECRET-MARK\"\n",
    );
    let table = concat!(
        r#"{"codex_tui"={url="http://127.0.0.1",enabled=false},"house"={enabled=true},"#,
        r#""porch"={command="false",enabled=false}}"#
    );
    let tools = "on+mcp=attic+mcp=house+mcp=porch+skill=pdf";
    let started = begin(&rig, &row(tools), false);
    assert_added(&started, "on", table, tools);
    let text = told(&started);
    for (name, missed) in [
        ("attic", true),
        ("house", false),
        ("porch", true),
        ("pdf", true),
    ] {
        assert_eq!(is_missed(&text, name), missed, "{name}: {text}");
    }
    assert_no_secret(&rig, &started, tools);
}

/// T2: a name that says nothing clear never starts a client, because the lead would count on a tool
/// that is not there. The name of a skill becomes a part of a path, so it has to be a plain word.
#[test]
fn a_row_with_a_damaged_name_refuses_the_start() {
    let rig = furnished("thin-tlrow", "claude");
    let skills = rig.home.join(".claude/skills");
    for folder in ["pdf", ".hidden", "../pdf"] {
        plant(&skills.join(folder).join("SKILL.md"), SKILL.as_bytes());
    }
    let sound = row("on+mcp=house+skill=pdf");
    seat(&rig, "claude", &sound);
    assert!(start(&rig).ran, "control: a sound row");

    // Each name is sound, and together they are too long.
    let mut long = "on".to_owned();
    for at in 0..5 {
        let _ = write!(long, "+skill={at}{}", "x".repeat(60));
    }
    let single = [
        "on+",
        "on+mcp",
        "on+mcp=",
        "on+mcp=house+",
        "on+mcp=house+mcp=house",
        "on+mcp=with blank",
        "on+mcp=with.dot",
        "on+skill=../pdf",
        "on+skill=.hidden",
        "on+skill=pdf/",
        "on+tool=house",
        "on+MCP=house",
        "on,mcp=house",
        "+mcp=house",
        "full+mcp=house",
        long.as_str(),
    ]
    .map(row);
    let double = [sound.repeat(2), format!("{sound}{}", row("on"))];
    for rows in single.iter().chain(&double) {
        seat(&rig, "claude", rows);
        start(&rig).assert_refused(KEY, &format!("{rows:?}"));
    }
}
