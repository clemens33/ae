//! Slim Codex seats, judged at one start: what `_run` hands the client of a worker whose meta
//! carries the row `slim.spawned.0`.
//!
//! Codex keeps its normal home. ae switches connectors, plugins, skills, subagents and every MCP
//! server off with `-c` words. No word drops the global instructions of the account, so ae says
//! that the client still reads them. The fixture, the core text and the first message are those of
//! `slim_run_spec.rs`. Each definition of a server carries a mark that must never leave its file.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use ae::json::Value;

use super::{
    AGENT, CONVERSATION, CORE, EDITED, FIRST, FIRST_LINE, Rig, SEAT, SESSION, Started, claude,
    configure, core, names, put, row, seat, squashed, start, start_seat, worker,
};

/// The words of the seat's own profile.
const PROFILE: &str = "--yolo -m sol -c model_reasoning_effort=low";
const FIRST_SETTING: (&str, &str) = ("model_reasoning_effort", "low");

/// The settings that both slim forms add, and the one that `bare` adds.
const ADDED: [(&str, &str); 6] = [
    ("agents.enabled", "false"),
    ("features.apps", "false"),
    // The old name of `apps`. Codex applies it after the new one, so without this word a home or a
    // trusted project with the old name keeps the connectors.
    ("features.connectors", "false"),
    // Without this one, a home with the second multi-agent mode keeps the subagent tools.
    ("features.multi_agent_v2", "false"),
    ("features.plugins", "false"),
    ("skills.include_instructions", "false"),
];
const BARE: (&str, &str) = ("project_doc_max_bytes", "0");
const SERVERS: &str = "mcp_servers";
const TEXT: &str = "developer_instructions";

/// Everything that a slim start touches in the configuration, beside the text.
const TOUCHED: [&str; 7] = [
    "agents",
    "apps",
    "features",
    "mcp_servers",
    "plugins",
    "project_doc_max_bytes",
    "skills",
];

/// What ae calls the text that every start of the account still reads. It is in `AGENTS.md` or in
/// `AGENTS.override.md` of the home, so a file name alone would not be true.
const GLOBAL: &str = "global account instructions";

/// A mark in the values of every server.
const SECRET: &str = "SECRET-MARK";

/// The command of the profile with the fixture client and `extra` words.
fn codex(rig: &Rig, extra: &str) -> String {
    let command = format!("{} {PROFILE} {extra}", rig.tool("codex"));
    command.trim_end().to_owned()
}

/// A rig whose worker runs Codex, with `extra` words in its profile.
fn codex_worker(tag: &str, extra: &str) -> Rig {
    let rig = worker(tag);
    configure(&rig, &codex(&rig, extra), "");
    rig
}

/// One start of the worker: its first one, or the next one of the same conversation.
fn begin(rig: &Rig, rows: &str, again: bool) -> Started {
    seat(rig, "codex", rows);
    if again {
        fs::write(ae::run::started_marker(&rig.dir, SEAT), "").expect("a start marker");
        rig.transcript("codex", CONVERSATION);
    } else {
        let recorded = rig.dir.join(format!("launch.{SEAT}.prompt"));
        fs::write(recorded, FIRST).expect("a recorded first message");
    }
    start(rig)
}

/// The start goes on with the recorded conversation.
fn resumes(started: &Started) -> bool {
    let mut pairs = started.argv.windows(2);
    pairs.any(|pair| pair[0] == "resume" && pair[1] == CONVERSATION)
}

/// Every `-c` setting of a start, in its order: the key, and the value as it is written.
fn settings(argv: &[String]) -> Vec<(&str, &str)> {
    let mut found = Vec::new();
    let mut words = argv.iter();
    while let Some(word) = words.next() {
        if word == "-c" {
            let setting = words.next().and_then(|next| next.split_once('='));
            found.push(setting.unwrap_or_else(|| panic!("a setting behind -c: {argv:?}")));
        }
    }
    found
}

fn is_touched(key: &str) -> bool {
    TOUCHED.contains(&key.split('.').next().unwrap_or_default())
}

/// The settings of the slim form stand behind the one of the profile, each once and with its exact
/// value. `servers` is the table of its servers.
#[track_caller]
fn assert_added(started: &Started, form: &str, servers: &str, case: &str) {
    assert!(started.ran, "{case}: {}", started.said);
    // Codex takes a setting of a resumed conversation only behind `resume <id>`.
    let resume = started.argv.iter().position(|word| word == "resume");
    let early = settings(&started.argv[..resume.unwrap_or_default()]);
    assert!(early.is_empty(), "{case}: {:?}", started.argv);
    let all = settings(&started.argv);
    assert_eq!(
        all.first(),
        Some(&FIRST_SETTING),
        "{case}: the profile first"
    );
    let mut expected = ADDED.to_vec();
    if form == "bare" {
        expected.push(BARE);
    }
    expected.push((SERVERS, servers));
    expected.sort_unstable();
    let mut seen: Vec<_> = all.into_iter().filter(|(key, _)| is_touched(key)).collect();
    seen.sort_unstable();
    assert_eq!(seen, expected, "{case}: {:?}", started.argv);
}

/// The words of a start without those that slim adds. Of the seat text only the key is left.
fn rest(argv: &[String]) -> Vec<&str> {
    let mut left = Vec::new();
    let mut words = argv.iter().map(String::as_str);
    while let Some(word) = words.next() {
        if word != "-c" {
            left.push(word);
            continue;
        }
        let setting = words.next().unwrap_or_default();
        let key = setting.split('=').next().unwrap_or_default();
        if !is_touched(key) {
            left.push(if key == TEXT { key } else { setting });
        }
    }
    left
}

/// The names in the account folder.
fn account(rig: &Rig) -> BTreeSet<PathBuf> {
    let entries = fs::read_dir(rig.home.join(".codex")).expect("the account folder");
    entries
        .map(|entry| entry.expect("an entry of the account").path())
        .collect()
}

/// X2, X8: for a first start and for the next one of the same conversation. Everything else is the
/// normal start, the account too, and the account folder gets nothing new.
#[test]
fn a_slim_codex_start_adds_its_words_once_and_leaves_the_rest_alone() {
    for (at, (form, again)) in [("on", false), ("bare", false), ("on", true), ("bare", true)]
        .into_iter()
        .enumerate()
    {
        let case = format!("{form}, again {again}");
        let rig = codex_worker(&format!("thin-cxwords{at}"), "");
        let normal = begin(&rig, "", again);
        assert!(normal.ran, "{case}, control: {}", normal.said);
        assert_eq!(resumes(&normal), again, "{case}, control");
        assert!(
            !settings(&normal.argv)
                .iter()
                .any(|(key, _)| is_touched(key)),
            "{case}, control: {:?}",
            normal.argv
        );
        let before = account(&rig);

        let slim = begin(&rig, &row(form), again);
        assert_added(&slim, form, &table(&[]), &case);
        assert_eq!(rest(&slim.argv), rest(&normal.argv), "{case}");
        assert_eq!(slim.codex_home, normal.codex_home, "{case}: the account");
        assert_eq!(account(&rig), before, "{case}: the account folder");
        let first = slim.argv.last().is_some_and(|word| word.contains(FIRST));
        assert_eq!(first, !again, "{case}: the first message comes last");
    }
}

/// Where the config layers of a Codex start stand. `profile` is the file of `-p deep`.
fn layer(rig: &Rig, place: &str) -> PathBuf {
    let account = rig.home.join(".codex");
    match place {
        "home" => account.join("config.toml"),
        "profile" => account.join("deep.config.toml"),
        "project" => rig.project.join(".codex/config.toml"),
        "above" => rig.scratch.join(".codex/config.toml"),
        other => panic!("a layer: {other}"),
    }
}

fn plant(path: &Path, bytes: &[u8]) {
    let folder = path.parent().expect("the folder of a layer");
    fs::create_dir_all(folder).expect("the folder of a layer");
    fs::write(path, bytes).expect("a layer");
}

/// The server that the screen of the client brings to every seat, as TOML writes its name. Its tools
/// start other tasks and talk to them. No layer defines it, and an entry with its name keeps it out.
const SCREEN: &str = r#""codex_tui""#;

/// T16: the table that switches `servers` and [`SCREEN`] off. Each has its name as TOML writes it
/// and its kind. Codex refuses a server without a transport, so each entry has a harmless one of
/// the right kind.
fn table(servers: &[(&str, &str)]) -> String {
    let mut all = servers.to_vec();
    if !all.iter().any(|(name, _)| *name == SCREEN) {
        all.push((SCREEN, "url"));
    }
    all.sort_unstable();
    let entries: Vec<String> = all
        .iter()
        .map(|(name, kind)| {
            let transport = match *kind {
                "url" => r#"url="http://127.0.0.1""#,
                _ => r#"command="false""#,
            };
            format!("{name}={{{transport},enabled=false}}")
        })
        .collect();
    format!("{{{}}}", entries.join(","))
}

/// X5: the mark of the servers is in no word, no message and no file of the session.
#[track_caller]
fn assert_no_secret(rig: &Rig, started: &Started, case: &str) {
    assert!(
        !started.argv.concat().contains(SECRET),
        "{case}: in the words"
    );
    assert!(!started.said.contains(SECRET), "{case}: {}", started.said);
    let mut folders = vec![rig.dir.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("a folder of the session") {
            let entry = entry.expect("an entry of the session");
            let kind = entry.file_type().expect("the kind of an entry");
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                let bytes = fs::read(entry.path()).expect("a file of the session");
                let text = String::from_utf8_lossy(&bytes);
                assert!(!text.contains(SECRET), "{case}: in {entry:?}");
            }
        }
    }
}

const HOME_LAYER: &str = r#"model = "sol"

[mcp_servers.plain]
command = "/bin/SECRET-MARK-1"
args = ["--token", "SECRET-MARK-2"]
env = { TOKEN = "SECRET-MARK-3" }

[mcp_servers."with.dot"]
url = "https://secret.invalid/SECRET-MARK-4"
bearer_token_env_var = "SECRET-MARK-5"
http_headers = { Authorization = "SECRET-MARK-6" }

[mcp_servers."at@a/b:c"]
command = "SECRET-MARK-7"
enabled = false

[mcp_servers.'odd "one" \']
command = "SECRET-MARK-8"

[mcp_servers.both]
url = "https://secret.invalid/SECRET-MARK-9"

[mcp_servers.codex_tui]
command = "SECRET-MARK-20"

[mcp_servers.split]
command = "SECRET-MARK-10"

[mcp_servers.web]
url = "https://secret.invalid/SECRET-MARK-17"

[mcp_servers.part]
enabled = true

[projects."/some/folder"]
trust_level = "trusted"
"#;

/// The other two ways in which TOML writes a server.
const PROFILE_LAYER: &str = r#"mcp_servers.deep.command = "SECRET-MARK-11"
mcp_servers.inline = { command = "SECRET-MARK-12", args = [] }
"#;

/// Codex always loads the home, and a project only when the user trusts it. So the home decides the
/// kind of `both`, `split` and `web`. It says nothing about the kind of `part`.
const PROJECT_LAYER: &str = r#"[mcp_servers.both]
enabled_tools = ["one"]

[mcp_servers.split]
url = "https://secret.invalid/SECRET-MARK-13"

[mcp_servers.web]
command = "SECRET-MARK-18"

[mcp_servers.part]
command = "SECRET-MARK-19"

[mcp_servers.here]
command = "SECRET-MARK-14"
"#;

/// X3, X4, X5, T16: ae names the servers of every layer once, in one word and in a fixed order. It
/// takes the name and the kind out of a layer and nothing else.
#[test]
fn every_server_of_every_layer_is_switched_off_by_its_name() {
    let rig = codex_worker("thin-cxservers", "-p deep");
    for (place, text) in [
        ("home", HOME_LAYER),
        ("profile", PROFILE_LAYER),
        ("project", PROJECT_LAYER),
        ("above", "[mcp_servers.above]\nurl = \"SECRET-MARK-16\"\n"),
    ] {
        plant(&layer(&rig, place), text.as_bytes());
    }
    // Codex does not load this one, so it can be the file of any other tool.
    plant(&rig.project.join("config.toml"), b"[mcp_servers.other");
    let servers = table(&[
        (r#""above""#, "url"),
        (r#""at@a/b:c""#, "command"),
        (r#""both""#, "url"),
        // Two entries with one name would end the client.
        (SCREEN, "command"),
        (r#""deep""#, "command"),
        (r#""here""#, "command"),
        (r#""inline""#, "command"),
        (r#""odd \"one\" \\""#, "command"),
        (r#""part""#, "command"),
        (r#""plain""#, "command"),
        (r#""split""#, "command"),
        (r#""web""#, "url"),
        (r#""with.dot""#, "url"),
    ]);
    for (form, again) in [("on", false), ("bare", true)] {
        let case = format!("{form}, again {again}");
        let started = begin(&rig, &row(form), again);
        assert_added(&started, form, &servers, &case);
        assert_no_secret(&rig, &started, &case);
    }
}

/// X4: Codex looks for its layers above the real folder, not above a link that leads there. ae
/// records the folder of a session as the user wrote it, so that can be a link.
#[test]
fn a_start_through_a_link_finds_the_layers_above_the_real_folder() {
    let rig = codex_worker("thin-cxlink", "");
    let real = rig.scratch.join("real");
    plant(
        &real.join(".codex/config.toml"),
        b"[mcp_servers.here]\ncommand = \"one\"\n",
    );
    let folder = real.join("part");
    fs::rename(&rig.project, &folder).expect("the real folder");
    std::os::unix::fs::symlink(&folder, &rig.project).expect("a link in its place");
    let servers = table(&[(r#""here""#, "command")]);
    let started = begin(&rig, &row("on"), false);
    assert_added(&started, "on", &servers, "through a link");
}

/// X3, X4, X5: ae starts nothing when it cannot say which servers a layer has and of which kind. It
/// names the file and shows nothing of it.
#[test]
fn a_layer_that_ae_cannot_read_refuses_the_start_and_names_the_file() {
    let broken = format!("[mcp_servers.plain]\ncommand = \"{SECRET}\n");
    for (at, (place, kind)) in [
        ("home", "not TOML"),
        ("profile", "not TOML"),
        ("project", "not TOML"),
        ("above", "not TOML"),
        ("home", "not UTF-8"),
        ("project", "a folder"),
        ("home", "a server without a transport"),
    ]
    .into_iter()
    .enumerate()
    {
        let case = format!("{place}, {kind}");
        let rig = codex_worker(&format!("thin-cxlayer{at}"), "-p deep");
        let path = layer(&rig, place);
        match kind {
            "not TOML" => plant(&path, broken.as_bytes()),
            "not UTF-8" => plant(
                &path,
                b"[mcp_servers.plain]\ncommand = \"SECRET-MARK\xff\"\n",
            ),
            "a folder" => fs::create_dir_all(&path).expect("a folder in the place of a layer"),
            _ => plant(&path, b"[mcp_servers.lone]\nenabled = true\n"),
        }
        let started = begin(&rig, &row("on"), false);
        started.assert_refused("config.toml", &case);
        assert!(
            names(&rig, &started.said, &path),
            "{case}: {}",
            started.said
        );
        assert_no_secret(&rig, &started, &case);
    }
}

/// X4: such a word moves Codex to a folder or to a machine whose layers ae does not know.
#[test]
fn a_profile_that_moves_codex_to_another_place_refuses() {
    let rig = worker("thin-cxmoved");
    for (words, flag) in [
        ("-C /tmp", "-C"),
        ("--cd /tmp", "--cd"),
        ("--cd=/tmp", "--cd"),
        ("--worktree", "--worktree"),
        ("--remote ws://127.0.0.1:9", "--remote"),
        ("--remote=ws://127.0.0.1:9", "--remote"),
    ] {
        configure(&rig, &codex(&rig, words), "");
        begin(&rig, &row("on"), false).assert_refused(flag, words);
    }
}

/// X5, X6: ae cannot join its own words with those of the profile, so it says which key is in the
/// way. The value stays unsaid, because a profile can hold a secret too.
#[test]
fn a_profile_that_sets_one_of_the_slim_keys_itself_refuses() {
    let rig = worker("thin-cxkeys");
    let refuses = |words: &str, named: &str| {
        configure(&rig, &codex(&rig, words), "");
        let started = begin(&rig, &row("on"), false);
        started.assert_refused(named, words);
        assert_no_secret(&rig, &started, words);
    };
    for (setting, named) in [
        ("skills.include_instructions=true", "skills"),
        ("skills={include_instructions=true}", "skills"),
        ("features.apps=true", "apps"),
        ("features.connectors=true", "connectors"),
        ("features.plugins=true", "plugins"),
        ("features.multi_agent_v2=true", "multi_agent_v2"),
        ("features={multi_agent_v2=true}", "features"),
        ("agents.enabled=true", "agents"),
        ("apps._default.enabled=true", "apps"),
        ("plugins._default.enabled=true", "plugins"),
        ("mcp_servers.own.command=SECRET-MARK", "mcp_servers"),
        (
            "mcp_servers.own.http_headers.Authorization=SECRET-MARK",
            "mcp_servers",
        ),
        // Codex splits a key at its dots and takes this name as it is. TOML wants quotes around it.
        ("mcp_servers.@x.command=SECRET-MARK", "mcp_servers"),
        ("mcp_servers={}", "mcp_servers"),
        ("project_doc_max_bytes=9", "project_doc_max_bytes"),
        (
            "developer_instructions=SECRET-MARK",
            "developer_instructions",
        ),
        ("model_instructions_file=own.md", "model_instructions_file"),
    ] {
        for flag in ["-c ", "-c", "-c=", "--config ", "--config="] {
            refuses(&format!("{flag}'{setting}'"), named);
        }
    }
    // Which of two keys ae names is open.
    let both = "-c 'features={apps=true}' -c mcp_servers.own.env.TOKEN=SECRET-MARK";
    configure(&rig, &codex(&rig, both), "");
    let started = begin(&rig, &row("on"), false);
    let keys = ["features", "mcp_servers"];
    let named = keys.into_iter().find(|key| started.said.contains(key));
    started.assert_refused(named.unwrap_or("one of the two keys"), both);
    assert_no_secret(&rig, &started, both);
    // `--enable` beats a setting behind `-c`, wherever the two stand.
    for feature in ["apps", "connectors", "plugins", "multi_agent_v2"] {
        refuses(&format!("--enable {feature}"), "--enable");
        refuses(&format!("--enable={feature}"), "--enable");
    }
    // Behind two dashes Codex would read the words of ae as a message.
    refuses("--", "--");
}

/// The one seat text of a Codex start. The escapes that ae writes are the same in TOML and JSON.
#[track_caller]
fn told(started: &Started) -> String {
    let all = settings(&started.argv);
    let texts: Vec<&str> = all
        .iter()
        .filter_map(|(key, value)| (*key == TEXT).then_some(*value))
        .collect();
    assert_eq!(
        texts.len(),
        1,
        "one text: {:?} {}",
        started.argv,
        started.said
    );
    match ae::json::parse(texts[0]) {
        Ok(Value::Str(text)) => text,
        other => panic!("a seat text: {other:?}"),
    }
}

/// X7: the short text of S8 with the core text whole, the lines that Codex always needs, and the
/// truth about the global instructions. The rest of the normal worker text stays out.
#[test]
fn the_text_of_a_slim_codex_seat_is_short_and_says_what_the_client_still_reads() {
    let rig = codex_worker("thin-cxtext", "");
    let marker = format!("AE_CODEX_LAUNCH_ID=tok-1\nAE_CODEX_SLOT={SEAT}");
    let register = format!("_register-sid {SEAT}");
    let needed = [
        register.as_str(),
        "rollout-*-$CODEX_THREAD_ID.jsonl",
        marker.as_str(),
    ];
    let prompt = "[prompt]\ninstructions = \"WORKSPACE-MARK-71\"\n\
        spawn_instructions = \"SPEND-MARK-72\"\n";
    configure(&rig, &codex(&rig, ""), prompt);
    let normal = told(&begin(&rig, "", false));
    assert!(normal.contains("WORKSPACE-MARK-71"), "control: {normal}");
    for part in needed {
        assert!(normal.contains(part), "control, {part:?}: {normal}");
    }

    for form in ["on", "bare"] {
        let text = told(&begin(&rig, &row(form), false));
        assert_eq!(text.matches(CORE).count(), 1, "{form}: {text}");
        let flat = squashed(&text);
        for part in [AGENT, SEAT, SESSION, FIRST_LINE, "waiting-agent --on"] {
            assert!(flat.contains(part), "{form}: no {part:?}: {text}");
        }
        for part in needed {
            let count = |text: &str| text.matches(part).count();
            assert_eq!(count(&text), count(&normal), "{form}, {part:?}: {text}");
        }
        for helper in ["ask", "state", "_register-sid"] {
            let path = rig.dir.join(helper);
            assert!(names(&rig, &text, &path), "{form}, {helper}: {text}");
        }
        for foreign in ["WORKSPACE-MARK-71", "SPEND-MARK-72", "workspace.md"] {
            assert!(!text.contains(foreign), "{form}: {foreign}: {text}");
        }
        assert!(text.contains(GLOBAL), "{form}: no {GLOBAL:?}: {text}");
    }

    // A slim Claude start leaves its global file out, so there it would not be true. It has nothing
    // to do with the files of Codex either.
    plant(&layer(&rig, "home"), b"[mcp_servers.plain");
    configure(&rig, &claude(&rig), "");
    seat(&rig, "claude", &row("on"));
    let other = start(&rig);
    assert!(other.ran, "beside a broken Codex layer: {}", other.said);
    assert!(!other.seat_text().contains(GLOBAL), "{}", other.seat_text());
}

/// X8: each start takes the layers and the core text as they are then.
#[test]
fn the_next_codex_start_reads_the_layers_and_the_core_text_again() {
    let rig = codex_worker("thin-cxnext", "");
    let path = layer(&rig, "home");
    plant(&path, b"[mcp_servers.old]\ncommand = \"one\"\n");
    let first = begin(&rig, &row("on"), false);
    let old = table(&[(r#""old""#, "command")]);
    assert_added(&first, "on", &old, "the first start");
    assert_eq!(told(&first).matches(CORE).count(), 1);

    plant(&path, b"[mcp_servers.new]\nurl = \"https://two.invalid\"\n");
    put(&core(&rig), EDITED.as_bytes());
    let second = begin(&rig, &row("on"), true);
    assert!(resumes(&second), "{:?}", second.argv);
    let new = table(&[(r#""new""#, "url")]);
    assert_added(&second, "on", &new, "the next start");
    let text = told(&second);
    assert_eq!(text.matches(EDITED).count(), 1, "{text}");
    assert!(!text.contains("Hard limits of this fixture."), "{text}");
}

/// X13, T15: the lead hears that both clients have the form, what a slim Codex worker still reads,
/// and the two options that give a worker its tools.
#[test]
fn the_lead_hears_what_a_slim_codex_worker_still_reads() {
    let rig = worker("thin-cxlead");
    let lead = |switch: &str| {
        configure(&rig, &claude(&rig), switch);
        let rows = format!(
            "agent_bin.main=claude\nlaunch_id.main=tok-0\nharness_session.main={CONVERSATION}\n"
        );
        seat(&rig, "claude", &rows);
        start_seat(&rig, "main").seat_text().to_owned()
    };
    let before = lead("");
    for word in ["--slim", "--mcp", "--skill", GLOBAL] {
        assert!(!before.contains(word), "control, {word}: {before}");
    }
    let text = lead("[features]\nslim = on\n");
    let offer = text
        .lines()
        .find(|line| line.contains("--slim=bare"))
        .unwrap_or_else(|| panic!("the lead hears of --slim: {text}"));
    for word in ["Claude", "Codex", GLOBAL, "--mcp", "--skill"] {
        assert!(offer.contains(word), "no {word:?}: {offer}");
    }
}

/// GUARD, X12: without the row neither the switch, nor a layer that ae cannot read, nor a word of the
/// profile makes a Codex start slim or refuses it.
#[test]
fn a_codex_seat_without_the_row_starts_word_for_word_as_before() {
    let own = "-c mcp_servers.own.command=own --enable apps";
    let rig = codex_worker("thin-cxguard", own);
    fs::remove_file(core(&rig)).expect("a state root without a core text");
    for text in ["", "[mcp_servers.plain"] {
        plant(&layer(&rig, "home"), text.as_bytes());
        configure(&rig, &codex(&rig, own), "");
        let before = begin(&rig, "", false);
        assert!(before.ran, "{text:?}: {}", before.said);
        let mut touched = settings(&before.argv);
        touched.retain(|(key, _)| is_touched(key));
        let only = [("mcp_servers.own.command", "own")];
        assert_eq!(touched, only, "{text:?}: {:?}", before.argv);

        for switch in ["slim = off", "slim = on"] {
            configure(&rig, &codex(&rig, own), &format!("[features]\n{switch}\n"));
            let after = begin(&rig, "", false);
            assert_eq!(
                after.argv, before.argv,
                "{switch}, {text:?}: {}",
                after.said
            );
        }
    }
}

#[path = "slim_tools_run_spec.rs"]
mod slim_tools_run_spec;
