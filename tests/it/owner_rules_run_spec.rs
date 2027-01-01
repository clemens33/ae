#![allow(
    clippy::expect_used,
    reason = "acceptance fixture failures identify the missing prerequisite"
)]

use super::{RS, Rig};
use std::fs;
use std::path::{Path, PathBuf};

const HEAD: &str = "OWNER STANDING RULES (from ";
const END: &str = "--- END OWNER STANDING RULES ---";
const RULE: &str =
    "# Fixture rules — café\n[workspace]\n\"\"\"\nKeep \x60$example\x60 and 'quotes' literal.\\";
const LAUNCH: &str = "tok-owner-rules";
const RETAINED: &str = "11111111-1111-4111-8111-111111111111";
// SHA-256 of RULE as UTF-8, calculated independently with shasum -a 256.
const RULE_HASH: &str = "3c0c2a83e609cdb3aa42c55c29568dce6e4c445ea801ea14f5f8d5338426e2b3";

fn orchestrator_rig(tag: &str) -> Rig {
    let mut rig = Rig::new(tag);
    rig.dir = rig.scratch.join("sessions/orchestrator");
    fs::create_dir(&rig.dir).expect("the dedicated session directory");
    rig
}

fn seat(rig: &Rig, tool: &str, orchestrator: bool, resume: bool) -> PathBuf {
    let launch = if resume { "tok-owner-resume" } else { LAUNCH };
    rig.seat_with_launch_id(tool, if resume { RETAINED } else { "" }, Some(launch));
    if resume {
        rig.started();
        rig.transcript(tool, RETAINED);
    }
    let overlay = rig.scratch.join("orchestrator.config");
    fs::write(
        &overlay,
        "[workspace]\nmain = orchestrator\norchestrator = true\n",
    )
    .expect("fixture seat overlay");
    if orchestrator {
        let config = fs::read_to_string(&rig.config)
            .expect("the global profile configuration")
            .replace("lead = claude\n", &format!("orchestrator = {tool}\n"))
            .replace("main = lead\n", "main = orchestrator\n");
        fs::write(&rig.config, config).expect("the global roster seat");
        let path = rig.dir.join("meta");
        let meta = fs::read_to_string(&path)
            .expect("fixture meta")
            .replace("seat.main=lead\n", "seat.main=orchestrator\n")
            .replace("session=fixture\n", "session=orchestrator\n");
        fs::write(path, meta).expect("fixture's dedicated seat");
        rig.append_meta(&format!(
            "meta_agent=true\nlocal_config={}",
            overlay.display()
        ));
    }
    rig.scratch.join("orchestrator-rules.md")
}

fn exec(rig: &Rig) -> (Vec<String>, String) {
    if rig.out.exists() {
        fs::remove_file(&rig.out).expect("clear the earlier exec receipt");
    }
    let out = rig.run_raw(&[
        ("AE_HOME", rig.scratch.to_str().expect("UTF-8 state root")),
        (
            "CONFIG_FILE",
            rig.config.to_str().expect("UTF-8 config path"),
        ),
    ]);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "the fixture tool must execute: {said}"
    );
    let argv = fs::read_to_string(&rig.out)
        .expect("the tool records its executed argv")
        .split(RS)
        .map(ToOwned::to_owned)
        .collect();
    (argv, said)
}

fn context(tool: &str, argv: &[String]) -> String {
    if tool == "claude" {
        return argv
            .windows(2)
            .find(|pair| pair[0] == "--append-system-prompt")
            .expect("the Claude system context reaches the executable")[1]
            .clone();
    }
    // A basic string containing the fixture characters uses the same escapes
    // in TOML and JSON. Decode the executed value before comparing the body.
    let encoded = argv
        .iter()
        .find_map(|arg| arg.strip_prefix("developer_instructions="))
        .expect("the Codex developer context reaches the executable");
    let ae::json::Value::Str(decoded) = ae::json::parse(encoded).expect("the encoded context")
    else {
        panic!("the developer context must be a string");
    };
    decoded
}

fn assert_block(ctx: &str, path: &Path, body: &str) {
    let heading = format!("{HEAD}{})", path.display());
    assert_eq!(ctx.matches(&heading).count(), 1);
    let (_, block) = ctx
        .split_once(&heading)
        .expect("the actual state-root path");
    let (size, after_heading) = block.split_once('\n').expect("a separate body");
    assert_eq!(size, format!(" — {} bytes:", body.len()));
    let after_body = after_heading
        .strip_prefix(body)
        .expect("the exact rule bytes");
    assert!(
        after_body
            .strip_prefix('\n')
            .is_some_and(|remaining| remaining.starts_with(END)),
        "a dedicated end delimiter follows the complete rules"
    );
}

fn assert_stamp(rig: &Rig, launch: &str, digest: &str) {
    let meta = fs::read_to_string(rig.dir.join("meta")).expect("the actual launch metadata");
    let row = |key| meta.lines().find_map(|line| line.strip_prefix(key));
    assert_eq!(row("rules.main="), Some(digest), "{meta}");
    assert_eq!(row("rules_launch.main="), Some(launch), "{meta}");
}

#[test]
fn the_orchestrator_launch_appends_the_exact_owner_rules_for_claude_and_codex() {
    for tool in ["claude", "codex"] {
        let rig = orchestrator_rig(&format!("owner-rules-{tool}"));
        let rules = seat(&rig, tool, true, false);
        fs::write(&rules, RULE).expect("the owner writes the state-root file");
        let default = rig.home.join(".ae");
        fs::create_dir(&default).expect("a separate default state root");
        fs::write(default.join("orchestrator-rules.md"), "WRONG_HOME_RULE")
            .expect("opposed value outside the active state root");
        let (argv, said) = exec(&rig);
        let ctx = context(tool, &argv);
        assert_block(&ctx, &rules, RULE);
        assert_stamp(&rig, LAUNCH, RULE_HASH);
        assert!(!ctx.contains("WRONG_HOME_RULE"));
        assert!(!said.contains("orchestrator-rules.md"), "{said}");
        assert_eq!(fs::read_to_string(&rules).expect("owner file"), RULE);
    }
}

#[test]
fn an_exact_resume_reads_the_current_rules_in_its_original_conversation() {
    for tool in ["claude", "codex"] {
        let rig = orchestrator_rig(&format!("owner-resume-{tool}"));
        let rules = seat(&rig, tool, true, false);
        fs::write(&rules, "Earlier owner sentence.").expect("first rule");
        let (first, _) = exec(&rig);
        assert_block(&context(tool, &first), &rules, "Earlier owner sentence.");

        seat(&rig, tool, true, true);
        fs::write(&rules, RULE).expect("the owner changes the rule before resume");
        let (resumed, _) = exec(&rig);
        assert!(
            resumed.iter().any(|arg| arg == RETAINED)
                && resumed
                    .iter()
                    .any(|arg| arg == "resume" || arg == "--resume"),
            "the executable received the retained conversation id"
        );
        let ctx = context(tool, &resumed);
        assert_block(&ctx, &rules, RULE);
        assert_stamp(&rig, "tok-owner-resume", RULE_HASH);
        assert!(!ctx.contains("Earlier owner sentence."));
    }
}

#[test]
fn an_ordinary_main_seat_never_receives_the_orchestrator_rules() {
    let rig = Rig::new("owner-rules-ordinary");
    let rules = seat(&rig, "claude", false, false);
    fs::write(&rules, RULE).expect("rules exist for a different seat");
    let (argv, said) = exec(&rig);
    let ctx = context("claude", &argv);
    assert!(!ctx.contains("OWNER STANDING RULES") && !ctx.contains(RULE));
    assert!(!said.contains("orchestrator-rules.md"), "{said}");
}

#[test]
fn owner_rules_launch_accepts_the_limit_and_warns_once_for_each_refused_input() {
    let rig = orchestrator_rig("owner-rules-read");
    let rules = seat(&rig, "claude", true, false);
    let (argv, said) = exec(&rig);
    assert!(!context("claude", &argv).contains(HEAD));
    assert!(!said.contains("orchestrator-rules.md"), "{said}");
    assert!(!rules.exists(), "launch never creates the file");
    assert_stamp(&rig, LAUNCH, "-");

    fs::write(&rules, []).expect("an empty owner file");
    let (argv, said) = exec(&rig);
    assert!(!context("claude", &argv).contains(HEAD));
    assert!(!said.contains("orchestrator-rules.md"), "{said}");
    assert_stamp(&rig, LAUNCH, "-");

    let marker = "A fixture prefix must not leak on refusal.";
    let exact = format!("{marker}é{}", ".".repeat(16 * 1024 - marker.len() - 2));
    fs::write(&rules, &exact).expect("exactly 16 KiB");
    let (argv, said) = exec(&rig);
    assert_block(&context("claude", &argv), &rules, &exact);
    assert!(!said.contains("orchestrator-rules.md"), "{said}");

    let mut invalid = marker.as_bytes().to_vec();
    invalid.push(0xff);
    let oversize = format!("{exact}.");
    for bytes in [oversize.as_bytes(), invalid.as_slice()] {
        fs::write(&rules, bytes).expect("the owner file is refused as a whole");
        let (argv, said) = exec(&rig);
        assert_refused(&rig, &rules, &argv, &said, marker);
        assert_eq!(fs::read(&rules).expect("owner file"), bytes);
    }
    fs::remove_file(&rules).expect("replace the file with a directory");
    fs::create_dir(&rules).expect("non-file node at the rules path");
    let (argv, said) = exec(&rig);
    assert_refused(&rig, &rules, &argv, &said, marker);
    assert!(rules.is_dir());
    fs::remove_dir(&rules).expect("replace the directory with a symlink");
    let linked = rig.home.join("foreign-rules.md");
    fs::write(&linked, marker).expect("the linked file contains a readable opposed value");
    std::os::unix::fs::symlink(&linked, &rules).expect("a non-regular owner rules path");
    let (argv, said) = exec(&rig);
    assert_refused(&rig, &rules, &argv, &said, marker);
    assert_eq!(
        fs::read_to_string(linked).expect("the linked file stays intact"),
        marker
    );
}

#[test]
fn the_shipped_charter_teaches_focus_and_the_owner_rules_protocol() {
    let rig = orchestrator_rig("owner-rules-template");
    let rules = seat(&rig, "claude", true, false);
    let template = include_str!("../../contrib/aeorchestrator/orchestrator.config");
    let (_, prompt) = template
        .split_once("\n[prompt]\n")
        .expect("the shipped seat prompt");
    // The public names of the author, and the shape of a home path or a mail address.
    // A bare login or employer name is not caught here.
    for token in ["Clemens", "clemens33", "/Users/", "/home/"] {
        assert!(
            !prompt.contains(token),
            "private content in shipped prompt: {token}"
        );
    }
    let mail = prompt.split_whitespace().find(|word| {
        word.split_once('@').is_some_and(|(name, host)| {
            name.ends_with(|c: char| c.is_ascii_alphanumeric()) && host.contains('.')
        })
    });
    assert_eq!(mail, None, "a mail address in shipped prompt");
    let overlay = rules.with_file_name("orchestrator.config");
    fs::write(overlay, template).expect("the complete shipped seat overlay");
    let (argv, _) = exec(&rig);
    let ctx = context("claude", &argv);
    for term in [
        "## Focus",
        "theoretical",
        "RULES UPDATE",
        "OWNER STANDING RULES",
    ] {
        assert!(ctx.contains(term), "the executed charter lacks {term:?}");
    }
    assert!(
        prompt.contains("orchestrator-rules.md"),
        "the shipped charter names the file"
    );
    let meta = fs::read_to_string(rig.dir.join("meta")).expect("the executed charter's metadata");
    assert!(meta.lines().any(|line| line == "charter.main=16"), "{meta}");
}

#[test]
fn owner_rule_text_cannot_advance_the_orchestrator_charter_version() {
    let rig = orchestrator_rig("owner-rules-charter");
    let rules = seat(&rig, "claude", true, false);
    let body = "You are the owner's chief of staff across the ae fleet";
    fs::write(&rules, body).expect("the owner text happens to quote the charter marker");
    let (argv, _) = exec(&rig);
    assert_block(&context("claude", &argv), &rules, body);
    let meta = fs::read_to_string(rig.dir.join("meta")).expect("the launch meta");
    assert!(
        meta.lines().any(|line| line == "charter.main=1"),
        "the seat overlay still teaches charter 1: {meta}"
    );
}

fn assert_refused(rig: &Rig, path: &Path, argv: &[String], said: &str, marker: &str) {
    let ctx = context("claude", argv);
    assert!(!ctx.contains(HEAD) && !ctx.contains(marker));
    let named = path.to_str().expect("UTF-8 path");
    assert_eq!(
        said.lines().filter(|line| line.contains(named)).count(),
        1,
        "exactly one refusal warning names the path: {said}"
    );
    assert_stamp(rig, LAUNCH, "-");
}

#[test]
fn the_orchestrator_launch_keeps_its_context_proof_and_omits_lead_only_instructions() {
    let rig = orchestrator_rig("orch-role");
    let rules = seat(&rig, "claude", true, false);
    fs::write(&rules, RULE).expect("the owner writes the state-root file");
    let global = fs::read_to_string(&rig.config).expect("the global fixture");
    let spend = "Fixture policy for selecting spawned profiles.";
    fs::write(
        &rig.config,
        format!("{global}\n[prompt]\nspawn_instructions = {spend}\n"),
    )
    .expect("a nonempty global spend policy");
    let overlay = rules.with_file_name("orchestrator.config");
    let template = include_str!("../../contrib/aeorchestrator/orchestrator.config");
    fs::write(&overlay, template).expect("the shipped seat overlay");
    let charter = template
        .split_once("\ninstructions = \"\"\"\n")
        .and_then(|(_, text)| text.split_once("\n\"\"\""))
        .expect("the fixture supplies a charter")
        .0;

    let (argv, _) = exec(&rig);
    let ctx = context("claude", &argv);
    assert_block(&ctx, &rules, RULE);
    assert_stamp(&rig, LAUNCH, RULE_HASH);
    let meta = fs::read_to_string(rig.dir.join("meta")).expect("the actual launch metadata");
    let stamps: Vec<_> = meta
        .lines()
        .filter_map(|line| line.strip_prefix("context.main="))
        .collect();
    assert_eq!(
        stamps,
        ["1"],
        "the slim card still earns the current relay context stamp"
    );

    let (generic, supplied) = ctx
        .split_once(" --- Workspace instructions: ")
        .expect("the launch carries the owner's charter");
    assert!(
        supplied.starts_with(charter),
        "the role change must carry the complete charter as supplied"
    );
    let quota = format!("{}/quota", rig.dir.display());
    let confirmed = format!(
        "For a creation that requires owner confirmation, query {quota} once before choosing a profile."
    );
    assert!(ctx.contains(&confirmed), "missing confirmed-create query");
    assert!(
        ctx.contains(
            "For a direct owner request that qualifies for one-turn local creation, do not query quota."
        ),
        "missing direct-create exception"
    );
    assert_eq!(
        ctx.matches(&quota).count(),
        1,
        "the full launch context contains another quota helper reference"
    );
    assert!(
        !ctx.contains("Before each delegation batch, session creation")
            && !ctx.contains("a profile whose scope ae cannot read"),
        "the full launch context still contains a conflicting preflight rule"
    );
    let lead_only = [
        "LEAD ROLE:",
        "LEADERSHIP PEER:",
        "(9) Delegation:",
        "Worker briefs:",
        "Evidence: when a judgment seat",
        "(11) Cross-provider review:",
        "A lead must never write product code",
    ];
    let leaked: Vec<_> = lead_only
        .into_iter()
        .filter(|&text| generic.contains(text))
        .collect();
    assert!(
        leaked.is_empty(),
        "lead-only instructions reached the orchestrator: {leaked:?}"
    );
    assert!(!ctx.contains(spend) && !ctx.contains(" --- Spawn instructions:"));
}
