//! The parts of Codex in the slim cases of the live smoke, `just harness-smoke slim-codex`.
//!
//! A slim Codex seat works in its normal account, so its global file stays, and every seat has to
//! show it. A slim seat has to lack the skills, the subagents and every MCP server, also the one of
//! a plugin, which ae cannot name. The user of this fixture has switched all of that on. The seat
//! `kit` has to get the one server and the path of the one skill that it names.
//!
//! The screen of the client brings an MCP server too. Its tools start other tasks and talk to them,
//! and a slim seat has to lack these. A request does not name the tools of a server. So the first
//! answer to a question is a call that lists every tool. The judge reads the request before it and
//! the one that brings the list.
//!
//! The address of the stand-in stands in the `config.toml` of an account, so each seat has an
//! account of its own. The files are the same but for the name of the seat in each mark:
//!
//! | Seat | Form | Account |
//! |---|---|---|
//! | `lead` | normal | a folder of its own, named by `CODEX_HOME` |
//! | `thin` | `--slim` | a folder of its own, named by `CODEX_HOME` |
//! | `bare` | `--slim=bare` | `$HOME/.codex` |
//! | `kit` | `--slim --mcp smoke --skill house` | a folder of its own, named by `CODEX_HOME` |
//!
//! No model registers a seat here, so ae finds the conversation of `thin` by its launch token. A
//! resumed conversation keeps the core text that it began with.
//!
//! Connected apps need a real login, so this case says nothing about them.

use std::collections::BTreeSet;

use ae::json::{Value, parse};

use super::{
    CORE, Case, Form, LOGIN, PROJECT, QUESTION, SKILL, Seat, StandIn, TOOLS, World, assert_one,
    items, miscounts, names_of, post, put, saying, stream, task, texts, verdict,
};

/// The account of a client without `CODEX_HOME`.
const DEFAULT: &str = "home/.codex";

/// The tool that starts a subagent.
const SUBAGENT: &str = "spawn_agent";

/// The tools of the screen that start another task or talk to one. The client puts the name of a
/// group before them, and that is not the same in each of its forms.
const DELEGATION: [&str; 3] = ["create_thread", "fork_thread", "send_message_to_thread"];

/// The one tool of the server that a seat can name.
const SERVED: &str = "mcp__smoke__mark";

/// What a seat runs at its first answer. The client gives the name of every tool that code can call.
const LISTING: &str = "text(JSON.stringify(ALL_TOOLS.map(tool => tool.name)));";

/// The account of a seat is a folder below the root of the world.
const SEATS: [Seat; 4] = [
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
        name: "kit",
        form: Form::Kit,
        account: "kit",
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
    is_last: |body| listing(body).is_some(),
    servers: &["", NAMED, PLUGIN],
    chosen: NAMED,
    resumed: CORE[0],
    kit_folder: "kit",
};

/// What follows the name of a seat in the address of the MCP server that its plugin brings.
const PLUGIN: &str = "-plugin";

/// What follows the name of a seat in the address of the MCP server that `--mcp` can name. The one
/// of the address without it has a dot in its name.
const NAMED: &str = "-named";

/// What the global file or the skill of `seat` says.
fn mark(seat: &Seat, kind: &str) -> String {
    format!("{}-{kind}-mark", seat.name)
}

/// Every account has a global file, a skill, two MCP servers and a plugin with another one.
fn accounts(world: &World) {
    for seat in &SEATS {
        let account = world.root.join(seat.account);
        put(&account.join("config.toml"), &config(world, seat));
        put(&account.join("AGENTS.md"), &saying(&mark(seat, "file")));
        // The client may list a skill by its name alone.
        let skill = mark(seat, "skill");
        put(
            &account.join(SKILL),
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

[mcp_servers.smoke]
url = "{address}{NAMED}/mcp"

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

/// Whether `body` asks for a title of the conversation. It has the question too, but it wants a text
/// in a JSON schema.
pub(super) fn wants_title(body: &Value) -> bool {
    let format = body.get("text").and_then(|text| text.get("format"));
    format.and_then(|format| format.get_str("type")) == Some("json_schema")
}

/// What the call of [`LISTING`] gave, when `body` is the request that brings it.
fn listing(body: &Value) -> Option<String> {
    let last = items(body, "input").last()?;
    let is_result = last.get_str("type") == Some("custom_tool_call_output");
    is_result.then(|| texts(last.get("output")).concat())
}

/// The names in what a [`listing`] `said`. The client writes a line about the run before them.
fn listed(said: &str) -> BTreeSet<String> {
    let names = said.find('[').and_then(|at| parse(&said[at..]).ok());
    let Some(Value::Arr(names)) = names else {
        return BTreeSet::new();
    };
    names
        .iter()
        .filter_map(|name| match name {
            Value::Str(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// Whether `name` is `tool`, alone or behind the name of a group.
fn is_tool(name: &str, tool: &str) -> bool {
    name.strip_suffix(tool)
        .is_some_and(|group| group.is_empty() || group.ends_with("__"))
}

/// Whether a slim seat has `name` only when it asks for it: the tool of an MCP server, and one that
/// starts a subagent or another task.
fn is_extra(name: &str) -> bool {
    let mut others = DELEGATION.into_iter().chain([SUBAGENT]);
    name.starts_with("mcp__") || others.any(|tool| is_tool(name, tool))
}

/// A fault for the tools that `seat` can call and should not, or the other way round. A request
/// offers only a part of them, so a tool is missing only when the list lacks it too.
fn misfits(seat: &Seat, body: &Value) -> Vec<String> {
    let said = listing(body);
    let own = said.as_deref().map(listed).unwrap_or_default();
    if said.is_some() && own.is_empty() {
        return vec!["it does not list its tools".to_owned()];
    }
    let mut tools = offered(body);
    tools.extend(own.iter().map(String::as_str));
    tools.retain(|name| is_extra(name));
    if seat.form == Form::Normal {
        let mut due = vec![SUBAGENT];
        if said.is_some() {
            due.extend(DELEGATION);
            due.push(SERVED);
        }
        return due
            .into_iter()
            .filter(|tool| !tools.iter().any(|name| is_tool(name, tool)))
            .map(|tool| format!("the control lacks the tool {tool}"))
            .collect();
    }
    let due: BTreeSet<&str> = (seat.form == Form::Kit)
        .then_some(SERVED)
        .into_iter()
        .collect();
    let extra: Vec<&str> = tools.difference(&due).copied().collect();
    let mut missing: Vec<&str> = due.difference(&tools).copied().collect();
    if said.is_none() {
        missing.clear();
    }
    if extra.is_empty() && missing.is_empty() {
        return Vec::new();
    }
    vec![format!("tools {extra:?} too many, {missing:?} missing")]
}

/// Every way `body` is not a request of `seat` while its conversation has the core text `core`.
fn faults_of(seat: &Seat, body: &Value, core: &str) -> Vec<String> {
    let all = body.render();
    let slim = seat.form != Form::Normal;
    let mut found = miscounts(seat, &all, core);
    found.extend(misfits(seat, body));
    let (file, skill) = (mark(seat, "file"), mark(seat, "skill"));
    for (what, there, wanted) in [
        (file.as_str(), all.contains(&file), true),
        (skill.as_str(), all.contains(&skill), !slim),
        (PROJECT, all.contains(PROJECT), seat.form != Form::Bare),
    ] {
        if there != wanted {
            let state = if wanted { "missing" } else { "there" };
            found.push(format!("{what} is {state}"));
        }
    }
    found
}

/// The events of the answer to `body`, in the order of the API: the call of [`LISTING`] first, and
/// one short text when its result is there or when the client wants a title.
pub(super) fn events(number: usize, body: &Value) -> String {
    let start = format!(r#","response":{{"id":"resp_{number}"}}"#);
    let item = if wants_title(body) || listing(body).is_some() {
        format!(
            r#","item":{{"type":"message","role":"assistant","id":"msg_{number}","content":[{{"type":"output_text","text":"Noted."}}]}}"#
        )
    } else {
        format!(
            r#","item":{{"type":"custom_tool_call","id":"ctc_{number}","call_id":"call_{number}","name":"exec","namespace":"functions","input":"{LISTING}"}}"#
        )
    };
    let usage = r#""usage":{"input_tokens":10,"input_tokens_details":null,"output_tokens":2,"output_tokens_details":null,"total_tokens":12}"#;
    let end = format!(r#","response":{{"id":"resp_{number}",{usage}}}"#);
    stream(&[
        ("response.created", start.as_str()),
        ("response.output_item.done", item.as_str()),
        ("response.completed", end.as_str()),
    ])
}

// ─── in the gate: the answer and the judge, without the client ────────────

/// What a slim seat lists. The last one is from the screen and stays in every seat.
const PLAIN: [&str; 3] = ["apply_patch", "exec_command", "codex_tui__read_thread"];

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

/// The next request of the same conversation: `body` and the result of [`LISTING`] with `names`.
fn listing_of(body: &Value, names: &[&str]) -> Value {
    let names = Value::Arr(names.iter().map(|name| Value::str(*name)).collect());
    let part = |text: String| {
        Value::obj([
            ("type", Value::str("input_text")),
            ("text", Value::str(text)),
        ])
    };
    let result = Value::obj([
        ("type", Value::str("custom_tool_call_output")),
        ("call_id", Value::str("call_0")),
        (
            "output",
            Value::Arr(vec![
                part("Script completed\nWall time 0.0 seconds\nOutput:\n".to_owned()),
                part(names.render()),
            ]),
        ),
    ]);
    let input = [items(body, "input"), &[result]].concat();
    Value::obj([
        ("model", Value::str("gpt-6-luna")),
        ("input", Value::Arr(input)),
        ("text", Value::obj([("verbosity", Value::str("low"))])),
    ])
}

/// The request that brings the list of a seat without subagents.
fn plain_of(told: &str, files: &str) -> Value {
    listing_of(&request_of(&["exec"], told, files), &PLAIN)
}

/// The last request of a seat that got the server it names, with `told` by ae.
pub(super) fn kit_request(seat: &Seat, told: &str) -> Value {
    let files = format!("{} {PROJECT}", mark(seat, "file"));
    let asked = request_of(&["exec"], told, &files);
    listing_of(&asked, &[&PLAIN[..], &[SERVED]].concat())
}

/// The request for a title of the same conversation.
#[track_caller]
fn title_of(body: &Value) -> Value {
    let title = body.render().replace(
        r#""verbosity":"low""#,
        r#""format":{"type":"json_schema","name":"title"}"#,
    );
    assert_ne!(title, body.render(), "a request of another kind");
    parse(&title).unwrap_or_else(|why| panic!("a title: {why:?}"))
}

#[test]
fn the_stand_in_asks_codex_for_its_tools_and_keeps_both_requests() {
    let stand_in = StandIn::start();
    let login = format!("Bearer {LOGIN}");
    let path = "/thin/v1/responses";
    let asked = request_of(&["exec"], CORE[0], PROJECT);
    let brought = listing_of(&asked, &PLAIN);
    let kept = |question| stand_in.requests(&CASE, "thin", question);

    for (body, call) in [
        (&title_of(&asked), false),
        (&asked, true),
        (&brought, false),
    ] {
        assert!(kept(QUESTION[0]).is_empty(), "before {body}");
        let (head, stream) = post(&stand_in, path, &login, &body.render());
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
        assert_eq!(stream.contains(LISTING), call, "{stream}");
    }
    assert_eq!(kept(QUESTION[0]), [asked, brought]);
    assert!(kept(QUESTION[1]).is_empty());
    assert_eq!(stand_in.strangers(), 0);
}

/// The first request can have a tool or a text that the next one lacks. So the judge reads both, and
/// it leaves out a request for a title, whatever that has.
#[test]
fn a_fault_of_the_first_codex_request_counts_beside_a_clean_list() {
    let [thin, ..] = &SEATS;
    let core = CORE[0];
    let login = format!("Bearer {LOGIN}");
    let files = format!("{} {PROJECT}", mark(thin, "file"));
    let skill = mark(thin, "skill");
    let clean = request_of(&["exec"], core, &files);
    let subagents = request_of(&["exec", SUBAGENT], core, &files);
    let skilled = request_of(&["exec"], &format!("{core} {skill}"), &files);
    for (first, next, word) in [
        (&clean, &clean, None),
        (&subagents, &clean, Some(SUBAGENT)),
        (&skilled, &clean, Some(skill.as_str())),
        (&clean, &skilled, Some(skill.as_str())),
        // The same fault in both is one fault.
        (&skilled, &skilled, Some(skill.as_str())),
    ] {
        let stand_in = StandIn::start();
        let judged = || verdict(&CASE, &stand_in, thin, QUESTION[0], core, "");
        for body in [&title_of(&subagents), first, &listing_of(next, &PLAIN)] {
            assert_eq!(judged(), None, "{word:?}: a request is still to come");
            post(&stand_in, "/thin/v1/responses", &login, &body.render());
        }
        let found = judged().unwrap_or_else(|| panic!("{word:?}: a verdict"));
        match word {
            Some(word) => assert_one(&found, word),
            None => assert!(found.is_empty(), "{found:?}"),
        }
    }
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
    let [thin, bare, ..] = &SEATS;
    let none: [String; 0] = [];
    let core = CORE[0];
    let own = mark(thin, "file");
    let files = format!("{own} {PROJECT}");
    assert_eq!(faults_of(thin, &plain_of(core, &files), core), none);
    let alone = plain_of(core, &mark(bare, "file"));
    assert_eq!(faults_of(bare, &alone, core), none);
    let prose = plain_of(&format!("{core} {SUBAGENT}"), &files);
    assert_eq!(faults_of(thin, &prose, core), none, "a name is no tool");

    let twice = format!("{core} {core}");
    let skill = mark(thin, "skill");
    for (body, word) in [
        (plain_of("", &files), core),
        (plain_of(&twice, &files), core),
        (plain_of(&format!("{core} {skill}"), &files), skill.as_str()),
        (plain_of(&format!("{core} /thin/{SKILL}"), &files), SKILL),
        (plain_of(core, PROJECT), own.as_str()),
        (plain_of(core, &own), PROJECT),
    ] {
        assert_one(&faults_of(thin, &body, core), word);
    }
    let whole = format!("{} {PROJECT}", mark(bare, "file"));
    assert_one(&faults_of(bare, &plain_of(core, &whole), core), PROJECT);
}

#[test]
fn the_judge_names_every_tool_that_a_slim_codex_seat_should_not_have() {
    let [thin, ..] = &SEATS;
    let core = CORE[0];
    let files = format!("{} {PROJECT}", mark(thin, "file"));
    let asked = request_of(&["exec"], core, &files);
    for tool in [
        SERVED,
        "mcp__plugged__mark",
        "mcp__codex_tui__list_threads",
        "mcp__codex_tui__create_thread",
        "codex_tui__fork_thread",
        "send_message_to_thread",
        "agents__spawn_agent",
    ] {
        let body = listing_of(&asked, &[&PLAIN[..], &[tool]].concat());
        assert_one(&faults_of(thin, &body, core), tool);
    }
    let direct = request_of(&["exec", SUBAGENT], core, &files);
    let body = listing_of(&direct, &PLAIN);
    assert_one(&faults_of(thin, &body, core), SUBAGENT);

    // An empty list says nothing about the tools, so it is a fault and not a pass.
    let body = listing_of(&asked, &[]);
    assert_one(&faults_of(thin, &body, core), "does not list");
}

#[test]
fn the_judge_names_the_fault_of_a_slim_codex_request_with_a_server_and_a_skill() {
    let [_, _, kit, _] = &SEATS;
    let none: [String; 0] = [];
    let core = CORE[0];
    let files = format!("{} {PROJECT}", mark(kit, "file"));
    let told = format!("{core} /kit/{SKILL}");
    let skill = mark(kit, "skill");
    let other = "mcp__smoke_web__mark";
    let body = |told: &str, served: &[&str]| {
        let asked = request_of(&["exec"], told, &files);
        listing_of(&asked, &[&PLAIN[..], served].concat())
    };
    assert_eq!(faults_of(kit, &body(&told, &[SERVED]), core), none);

    for (body, word) in [
        (body(core, &[SERVED]), SKILL),
        (body(&format!("{told} /home/{SKILL}"), &[SERVED]), SKILL),
        (body(&told, &[]), SERVED),
        (body(&told, &[SERVED, other]), other),
        (body(&format!("{told} {skill}"), &[SERVED]), skill.as_str()),
    ] {
        assert_one(&faults_of(kit, &body, core), word);
    }
    let wrong = faults_of(kit, &body(&told, &[other]), core);
    assert_one(&wrong, other);
    assert_one(&wrong, SERVED);
}

#[test]
fn the_judge_names_what_a_codex_control_lacks() {
    let [.., lead] = &SEATS;
    let none: [String; 0] = [];
    let (file, skill) = (mark(lead, "file"), mark(lead, "skill"));
    let files = format!("{file} {PROJECT}");
    let tools = ["exec", SUBAGENT];
    let mut names: Vec<String> = DELEGATION
        .iter()
        .map(|tool| format!("mcp__codex_tui__{tool}"))
        .collect();
    names.push(SERVED.to_owned());
    let whole: Vec<&str> = names.iter().map(String::as_str).chain(PLAIN).collect();
    let good = listing_of(&request_of(&tools, &skill, &files), &whole);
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
        let body = listing_of(&body, &whole);
        assert_one(&faults_of(lead, &body, CORE[0]), word);
    }
    for tool in DELEGATION.into_iter().chain([SERVED]) {
        let left: Vec<&str> = whole
            .iter()
            .copied()
            .filter(|name| !is_tool(name, tool))
            .collect();
        let body = listing_of(&request_of(&tools, &skill, &files), &left);
        assert_one(&faults_of(lead, &body, CORE[0]), tool);
    }
}
