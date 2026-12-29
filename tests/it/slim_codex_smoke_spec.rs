//! The parts of Codex in the slim cases of the live smoke, `just harness-smoke slim-codex`.
//!
//! A slim Codex seat works in its normal account, so its global file stays, and every seat has to
//! show it. A slim seat has to lack the skills, the subagents and every MCP server, also the one of
//! a plugin, which ae cannot name. The user of this fixture has switched all of that on.
//!
//! The address of the stand-in stands in the `config.toml` of an account, so each seat has an
//! account of its own. The files are the same but for the name of the seat in each mark:
//!
//! | Seat | Form | Account |
//! |---|---|---|
//! | `lead` | normal | a folder of its own, named by `CODEX_HOME` |
//! | `thin` | `--slim` | a folder of its own, named by `CODEX_HOME` |
//! | `bare` | `--slim=bare` | `$HOME/.codex` |
//!
//! No model registers a seat here, so ae finds the conversation of `thin` by its launch token. A
//! resumed conversation keeps the core text that it began with.
//!
//! Connected apps need a real login, so this case says nothing about them.

use std::collections::BTreeSet;

use ae::json::{Value, parse};

use super::{
    CORE, Case, Form, LOGIN, PROJECT, QUESTION, Seat, StandIn, TOOLS, World, assert_one, items,
    names_of, post, put, saying, stream, task,
};

/// The account of a client without `CODEX_HOME`.
const DEFAULT: &str = "home/.codex";

/// The tool that starts a subagent.
const SUBAGENT: &str = "spawn_agent";

/// The account of a seat is a folder below the root of the world.
const SEATS: [Seat; 3] = [
    Seat {
        name: "thin",
        form: Form::Slim,
        account: "thin",
    },
    Seat {
        name: "bare",
        form: Form::Bare,
        account: DEFAULT,
    },
    Seat {
        name: "lead",
        form: Form::Normal,
        account: "lead",
    },
];

pub(super) const CASE: Case = Case {
    client: "codex",
    command: TOOLS[1].cmd,
    file: "AGENTS.md",
    seats: &SEATS,
    desk: "[roster]\nlead = lead\n\n[workspace]\nmain = lead\nlayout = vertical\n",
    accounts,
    setting,
    faults: faults_of,
    servers: &["", PLUGIN],
    resumed: CORE[0],
};

/// What follows the name of a seat in the address of the MCP server that its plugin brings.
const PLUGIN: &str = "-plugin";

/// What the global file or the skill of `seat` says.
fn mark(seat: &Seat, kind: &str) -> String {
    format!("{}-{kind}-mark", seat.name)
}

/// Every account has a global file, a skill, an MCP server and a plugin with another one.
fn accounts(world: &World) {
    for seat in &SEATS {
        let account = world.root.join(seat.account);
        put(&account.join("config.toml"), &config(world, seat));
        put(&account.join("AGENTS.md"), &saying(&mark(seat, "file")));
        // The client may list a skill by its name alone.
        let skill = mark(seat, "skill");
        put(
            &account.join("skills/house/SKILL.md"),
            &format!("---\nname: {skill}\ndescription: Nobody needs it.\n---\nNothing.\n"),
        );
        let plugin = account.join("plugins/cache/smoke/planted/local");
        put(
            &plugin.join(".codex-plugin/plugin.json"),
            r#"{"name":"planted"}"#,
        );
        let url = format!("{}{PLUGIN}/mcp", world.address(seat));
        put(
            &plugin.join(".mcp.json"),
            &format!(r#"{{"mcpServers":{{"plugged":{{"type":"http","url":"{url}"}}}}}}"#),
        );
    }
}

/// The settings of `seat`. The project is trusted, so no dialog stands in the way.
fn config(world: &World, seat: &Seat) -> String {
    let address = world.address(seat);
    let project = world.real.display();
    format!(
        r#"model_provider = "smoke"
check_for_update_on_startup = false

[analytics]
enabled = false

[features]
connectors = true
enable_request_compression = false
multi_agent_v2 = true
plugins = true

[model_providers.smoke]
name = "smoke"
base_url = "{address}/v1"
experimental_bearer_token = "{LOGIN}"

[mcp_servers."smoke.web"]
url = "{address}/mcp"

[plugins."planted@smoke"]
enabled = true

[projects."{project}"]
trust_level = "trusted"
"#
    )
}

/// The client asks for news and for plugins at each start. The stand-in as its proxy refuses that.
fn setting(world: &World, seat: &Seat) -> String {
    let proxy = format!("HTTPS_PROXY=http://127.0.0.1:{}", world.stand_in.port);
    if seat.account == DEFAULT {
        return proxy;
    }
    let account = world.root.join(seat.account);
    format!("{proxy} CODEX_HOME={}", account.display())
}

/// The name of every tool that `body` offers. The client lists the tools of some models in an item
/// of the input, and it groups tools in a namespace.
fn offered(body: &Value) -> BTreeSet<&str> {
    let mut open: Vec<&Value> = items(body, "input")
        .iter()
        .filter(|item| item.get_str("type") == Some("additional_tools"))
        .chain([body])
        .flat_map(|holder| items(holder, "tools"))
        .collect();
    let mut names = BTreeSet::new();
    while let Some(tool) = open.pop() {
        names.extend(tool.get_str("name"));
        open.extend(items(tool, "tools"));
    }
    names
}

/// Every way `body` is not a request of `seat` while its conversation has the core text `core`.
fn faults_of(seat: &Seat, body: &Value, core: &str) -> Vec<String> {
    let all = body.render();
    let slim = seat.form != Form::Normal;
    let mut found = Vec::new();
    for word in CORE {
        let told = all.matches(word).count();
        if told != usize::from(slim && word == core) {
            found.push(format!("{word} stands {told} times in the request"));
        }
    }
    let (file, skill) = (mark(seat, "file"), mark(seat, "skill"));
    for (what, there, wanted) in [
        (file.as_str(), all.contains(&file), true),
        (skill.as_str(), all.contains(&skill), !slim),
        // A text can name a tool that the client does not offer.
        (SUBAGENT, offered(body).contains(SUBAGENT), !slim),
        (PROJECT, all.contains(PROJECT), seat.form != Form::Bare),
    ] {
        if there != wanted {
            let state = if wanted { "missing" } else { "there" };
            found.push(format!("{what} is {state}"));
        }
    }
    found
}

/// The events of an answer, in the order of the API.
pub(super) fn events(number: usize, _model: &Value) -> String {
    let start = format!(r#","response":{{"id":"resp_{number}"}}"#);
    let item = format!(
        r#","item":{{"type":"message","role":"assistant","id":"msg_{number}","content":[{{"type":"output_text","text":"Noted."}}]}}"#
    );
    let usage = r#""usage":{"input_tokens":10,"input_tokens_details":null,"output_tokens":2,"output_tokens_details":null,"total_tokens":12}"#;
    let end = format!(r#","response":{{"id":"resp_{number}",{usage}}}"#);
    stream(&[
        ("response.created", start.as_str()),
        ("response.output_item.done", item.as_str()),
        ("response.completed", end.as_str()),
    ])
}

// ─── in the gate: the answer and the judge, without the client ────────────

/// A request in the shape that client 0.180.0 gives it: the tools, what ae and the client tell the
/// model, what the client read of the instruction files, and the question.
fn request_of(tools: &[&str], told: &str, files: &str) -> Value {
    let message = |role: &str, text: &str| {
        let part = Value::obj([
            ("type", Value::str("input_text")),
            ("text", Value::str(text)),
        ]);
        Value::obj([
            ("type", Value::str("message")),
            ("role", Value::str(role)),
            ("content", Value::Arr(vec![part])),
        ])
    };
    let tools = tools
        .iter()
        .map(|name| Value::obj([("name", Value::str(*name))]))
        .collect();
    let group = Value::obj([
        ("type", Value::str("namespace")),
        ("name", Value::str("group")),
        ("tools", Value::Arr(tools)),
    ]);
    let offer = Value::obj([
        ("type", Value::str("additional_tools")),
        ("tools", Value::Arr(vec![group])),
    ]);
    let input = vec![
        offer,
        message("developer", told),
        message("user", files),
        message("user", &task(QUESTION[0])),
    ];
    Value::obj([
        ("model", Value::str("gpt-6-luna")),
        ("input", Value::Arr(input)),
        ("text", Value::obj([("verbosity", Value::str("low"))])),
    ])
}

#[test]
fn the_stand_in_answers_codex_and_sets_its_request_for_a_title_aside() {
    let stand_in = StandIn::start();
    let login = format!("Bearer {LOGIN}");
    let path = "/thin/v1/responses";
    let sent = request_of(&["exec"], CORE[0], PROJECT);

    // It has the question too, but it wants a title in a JSON schema.
    let title = sent.render().replace(
        r#""verbosity":"low""#,
        r#""format":{"type":"json_schema","name":"title"}"#,
    );
    assert_ne!(title, sent.render(), "a request of another kind");
    post(&stand_in, path, &login, &title);
    assert_eq!(stand_in.request("thin", QUESTION[0]), None);

    let (head, stream) = post(&stand_in, path, &login, &sent.render());
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("content-type: text/event-stream"), "{head}");
    assert_eq!(
        names_of(&stream),
        [
            "response.created",
            "response.output_item.done",
            "response.completed"
        ],
        "{stream}"
    );
    assert_eq!(stand_in.request("thin", QUESTION[0]), Some(sent));
    assert_eq!(stand_in.request("thin", QUESTION[1]), None);
    assert_eq!(stand_in.strangers(), 0);
}

#[test]
fn a_tool_counts_wherever_codex_offers_it_and_only_under_its_exact_name() {
    let offers = |body: &str| {
        let body = parse(body).expect("a body in JSON");
        offered(&body).contains(SUBAGENT)
    };
    for place in [
        r#"{"tools":[TOOL]}"#,
        r#"{"tools":[{"type":"namespace","name":"group","tools":[TOOL]}]}"#,
        r#"{"input":[{"type":"additional_tools","tools":[TOOL]}]}"#,
        r#"{"input":[{"type":"additional_tools","tools":[{"type":"namespace","tools":[TOOL]}]}]}"#,
    ] {
        let with = |name: &str| {
            let tool = format!(r#"{{"type":"function","name":"{name}"}}"#);
            place.replace("TOOL", &tool)
        };
        assert!(offers(&with(SUBAGENT)), "{place}");
        assert!(!offers(&with("spawn_agents")), "{place}");
    }
    // A call in the history of a conversation offers nothing.
    let call = format!(r#"{{"input":[{{"type":"function_call","name":"{SUBAGENT}"}}]}}"#);
    assert!(!offers(&call));
}

#[test]
fn the_judge_names_the_fault_of_a_slim_codex_request() {
    let [thin, bare, _] = &SEATS;
    let none: [String; 0] = [];
    let core = CORE[0];
    let own = mark(thin, "file");
    let files = format!("{own} {PROJECT}");
    let good = request_of(&["exec"], core, &files);
    assert_eq!(faults_of(thin, &good, core), none);
    let alone = request_of(&["exec"], core, &mark(bare, "file"));
    assert_eq!(faults_of(bare, &alone, core), none);
    let prose = request_of(&["exec"], &format!("{core} {SUBAGENT}"), &files);
    assert_eq!(faults_of(thin, &prose, core), none, "a name is no tool");

    let twice = format!("{core} {core}");
    let skill = mark(thin, "skill");
    let skilled = format!("{core} {skill}");
    for (body, word) in [
        (request_of(&["exec"], "", &files), core),
        (request_of(&["exec"], &twice, &files), core),
        (request_of(&["exec"], &skilled, &files), skill.as_str()),
        (request_of(&["exec", SUBAGENT], core, &files), SUBAGENT),
        (request_of(&["exec"], core, PROJECT), own.as_str()),
        (request_of(&["exec"], core, &own), PROJECT),
    ] {
        assert_one(&faults_of(thin, &body, core), word);
    }
    let whole = format!("{} {PROJECT}", mark(bare, "file"));
    let body = request_of(&["exec"], core, &whole);
    assert_one(&faults_of(bare, &body, core), PROJECT);
}

#[test]
fn the_judge_names_what_a_codex_control_lacks() {
    let [_, _, lead] = &SEATS;
    let none: [String; 0] = [];
    let (file, skill) = (mark(lead, "file"), mark(lead, "skill"));
    let files = format!("{file} {PROJECT}");
    let tools = ["exec", SUBAGENT];
    let good = request_of(&tools, &skill, &files);
    assert_eq!(faults_of(lead, &good, CORE[0]), none);

    let told = format!("{skill} {}", CORE[0]);
    let prose = format!("{skill} {SUBAGENT}");
    for (body, word) in [
        (request_of(&tools, "", &files), skill.as_str()),
        (request_of(&tools[..1], &skill, &files), SUBAGENT),
        (request_of(&tools[..1], &prose, &files), SUBAGENT),
        (request_of(&tools, &skill, PROJECT), file.as_str()),
        (request_of(&tools, &told, &files), CORE[0]),
    ] {
        assert_one(&faults_of(lead, &body, CORE[0]), word);
    }
}
