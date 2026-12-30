//! O6 S2 acceptance: oracle = lead ruling r1/r1a, not the notice renderer.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "owned scratch fixtures inspect real _run argv, context files and journal"
)]
use super::cli::{OwnedScratch, ae, core_word};
use ae::events::Event;
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

#[path = "bcrash_context_spec.rs"]
pub(crate) mod bcrash_context_spec;

const LAUNCH: &str = "11111111-1111-4111-8111-111111111111";
const ID: &str = "abcd1234-abcd-4123-8123-123456789abc";
const NO_ID: &str = "CONVERSATION: your previous conversation was not resumed: no id was recorded for it. This start opened a fresh one.";

/// The order of a lost start.
fn generic() -> String {
    let core = core_word();
    format!(
        " Before any other work run: {core} brief 'fixture' --seat 'lead' — it holds your notes and your open requests; do not repeat what it shows as done."
    )
}

/// The same for the main seat of the orchestrator.
fn fleet_order() -> String {
    let core = core_word();
    format!(
        " Before any other work re-read the fleet state ({core} list, {core} brief --all) and tell the owner."
    )
}

struct Rig {
    scratch: OwnedScratch,
    dir: PathBuf,
    project: PathBuf,
    home: PathBuf,
    tool: String,
    slot: String,
}

impl Rig {
    fn new(tag: &str, tool: &str, slot: &str, id: Option<&str>, resume: bool) -> Self {
        let scratch = OwnedScratch::root("o6c", tag);
        let dir = scratch.join("state/sessions/fixture");
        let project = scratch.join("project");
        let home = scratch.join("home");
        let bin = scratch.join("bin");
        for path in [&dir, &project, &home, &bin, &home.join(".codex")] {
            std::fs::create_dir_all(path).expect("owned directory");
        }
        let fake = bin.join(tool);
        // NUL-delimited argv preserves the actual argument boundaries and newlines.
        std::fs::write(
            &fake,
            "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"$AE_O6_ARGV\"\nprintf '%s' \"$$\" > \"$AE_O6_PID\"\n",
        )
        .expect("owned fake tool");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("executable fake tool");
        let config = scratch.join("config");
        std::fs::write(
            &config,
            format!("[profiles]\ntest = \"{}\"\n", fake.display()),
        )
        .expect("profile");
        let mut meta = format!(
            "schema=2\nmode=local\nlayout=vertical\nsession=fixture\nsession_id={LAUNCH}\norigin={}\nwork_dir={}\nconfig={}\nseat.{slot}=lead\nprofile.{slot}=test\nagent_bin.{slot}={tool}\nlaunch_id.{slot}={LAUNCH}\n",
            project.display(),
            project.display(),
            config.display()
        );
        if let Some(id) = id {
            writeln!(meta, "harness_session.{slot}={id}").expect("id row");
        }
        std::fs::write(dir.join("meta"), meta).expect("meta");
        if resume {
            std::fs::write(dir.join(format!("launch.{slot}.started")), "").expect("resume marker");
        }
        Self {
            scratch,
            dir,
            project,
            home,
            tool: tool.to_owned(),
            slot: slot.to_owned(),
        }
    }

    fn row(&self, key: &str, value: &str) {
        let text = std::fs::read_to_string(self.dir.join("meta")).expect("meta");
        let mut lines: Vec<_> = text
            .lines()
            .filter(|line| !line.starts_with(&format!("{key}=")))
            .map(str::to_owned)
            .collect();
        lines.push(format!("{key}={value}"));
        std::fs::write(self.dir.join("meta"), format!("{}\n", lines.join("\n")))
            .expect("owned row");
    }

    fn run(&self) -> String {
        let out = ae()
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env("HOME", &self.home)
            .env("CODEX_HOME", self.home.join(".codex"))
            .env("AE_HOME", self.scratch.join("state"))
            .env("TMUX_TMPDIR", self.scratch.path())
            .env("AE_O6_ARGV", self.scratch.join("argv"))
            .env("AE_O6_PID", self.scratch.join("pid"))
            .current_dir(&self.project)
            .arg(ae::cli::RUN)
            .arg(&self.dir)
            .arg(&self.slot)
            .output()
            .expect("real _run");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(self.scratch.join("pid").is_file(), "tool actually execed");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    fn argv(&self) -> Vec<String> {
        std::fs::read(self.scratch.join("argv"))
            .expect("argv")
            .split(|byte| *byte == 0)
            .filter(|bytes| !bytes.is_empty())
            .map(|bytes| String::from_utf8(bytes.to_vec()).expect("UTF-8 fixture argv"))
            .collect()
    }

    fn payload(&self) -> String {
        let args = self.argv();
        match self.tool.as_str() {
            "codex" => {
                let literal = args
                    .iter()
                    .find_map(|arg| arg.strip_prefix("developer_instructions="))
                    .expect("developer context argument");
                // Fixture subset of TOML basic strings shares JSON string escapes.
                let ae::json::Value::Str(text) = ae::json::parse(literal).expect("encoded context")
                else {
                    panic!("string context")
                };
                text
            }
            "claude" => args
                .windows(2)
                .find(|pair| pair[0] == "--append-system-prompt")
                .expect("system context")[1]
                .clone(),
            "opencode" => {
                std::fs::read_to_string(self.dir.join(format!("opencode.{}.md", self.slot)))
                    .expect("actual instruction file")
            }
            _ => args
                .iter()
                .find(|arg| arg.starts_with("⟦ae:ctx⟧\n"))
                .expect("existing marked user turn")
                .clone(),
        }
    }

    fn decisions(&self) -> Vec<Event> {
        std::fs::read_to_string(self.dir.join("events.jsonl"))
            .expect("journal")
            .lines()
            .map(|line| Event::parse_line(line).expect("valid event"))
            .filter(|event| event.action.starts_with("conversation-"))
            .collect()
    }
}

fn notice(payload: &str, exact: &str) {
    assert_eq!(payload.matches("CONVERSATION:").count(), 1, "{payload}");
    let suffix = payload.split_once("CONVERSATION:").expect("notice").1;
    let after = suffix
        .strip_prefix(exact.strip_prefix("CONVERSATION:").expect("oracle prefix"))
        .unwrap_or_else(|| panic!("expected {exact:?} in {payload:?}"));
    assert!(
        after.is_empty()
            || after == "\n"
            || after.starts_with(" --- CRITICAL FIRST TASK:")
            || after.starts_with("\nAE_")
            || after.starts_with(" --- IMPORTANT:"),
        "unexpected notice tail {after:?}"
    );
    assert!(!payload.contains("you have no memory"));
}

/// A start that lost nothing gets neither the notice nor an order without it.
fn no_order(payload: &str) {
    for piece in [
        "CONVERSATION:",
        "Before any other work",
        "ae brief 'fixture'",
        "Recover state with",
        "re-read the fleet state",
    ] {
        assert!(!payload.contains(piece), "{piece:?} in {payload}");
    }
}

#[test]
fn codex_loss_causes_and_prior_come_from_this_runs_decision() {
    for (tag, id, cause, lost) in [
        (
            "absent",
            None,
            "no-id",
            " was not resumed: no id was recorded for it",
        ),
        (
            "empty",
            Some(""),
            "no-id",
            " was not resumed: no id was recorded for it",
        ),
        (
            "pending",
            Some("pending"),
            "no-id",
            " was not resumed: no id was recorded for it",
        ),
        (
            "deleted",
            Some(ID),
            "not-found",
            " abcd1234 was not resumed: it was not found in its store",
        ),
        (
            "unreadable",
            Some(ID),
            "unreadable",
            " abcd1234 was not resumed: its store could not be read",
        ),
    ] {
        let rig = Rig::new(tag, "codex", "main", id, true);
        if tag == "unreadable" {
            std::fs::write(rig.home.join(".codex/sessions"), "ENOTDIR").expect("unreadable store");
        }
        rig.run();
        let expected = format!(
            "CONVERSATION: your previous conversation{lost}. This start opened a fresh one.{}",
            generic()
        );
        notice(&rig.payload(), &expected);
        assert!(!rig.payload().contains("re-read the fleet state"));
        let decisions = rig.decisions();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].action, format!("conversation-lost-{cause}"));
        let pid = std::fs::read_to_string(rig.scratch.join("pid")).expect("exec pid");
        let expected_prior = if cause == "no-id" { "-" } else { ID };
        assert_eq!(
            decisions[0].reference.as_deref(),
            Some(format!("main:{LAUNCH}:{pid} {expected_prior} pending").as_str())
        );
    }
}

#[test]
fn non_loss_starts_do_not_invent_a_notice() {
    for (tag, tool, resume, action) in [
        ("create", "codex", false, "conversation-new"),
        ("resumed", "codex", true, "conversation-resumed"),
        ("unproven", "gemini", true, "conversation-unproven"),
    ] {
        let rig = Rig::new(tag, tool, "main", Some(ID), resume);
        if tool == "codex" {
            let store = rig.home.join(".codex/sessions/2026/10/29");
            std::fs::create_dir_all(&store).expect("dated store");
            std::fs::write(store.join(format!("rollout-{ID}.jsonl")), "{}\n")
                .expect("found rollout");
        }
        rig.run();
        no_order(&rig.payload());
        assert_eq!(rig.decisions().last().expect("decision").action, action);
    }
}

#[test]
fn fallback_uses_existing_system_and_user_turn_channels() {
    for tool in ["claude", "gemini", "muse"] {
        let rig = Rig::new(tool, tool, "main", Some("pending"), true);
        rig.run();
        let text = rig.payload();
        notice(&text, &format!("{NO_ID}{}", generic()));
        if tool != "claude" {
            assert_eq!(text.lines().next(), Some("⟦ae:ctx⟧"));
            assert!(text.contains("Wait for the user to give you a task."));
        }
    }
}

#[test]
fn opencode_rewrites_instructions_without_stale_loss_on_the_next_start() {
    let rig = Rig::new("oc", "opencode", "main", Some("pending"), true);
    rig.run();
    notice(&rig.payload(), &format!("{NO_ID}{}", generic()));
    assert_eq!(
        rig.decisions().last().expect("loss").action,
        "conversation-lost-no-id"
    );
    rig.row("harness_session.main", ID);
    rig.run();
    no_order(&rig.payload());
    assert_eq!(
        rig.decisions().last().expect("unproven resume").action,
        "conversation-unproven"
    );
}

#[test]
fn fleet_recovery_is_only_for_a_proven_orchestrator_main_seat() {
    for (tag, slot, role, fleet) in [
        ("role", "main", "true", true),
        ("worker", "spawned.0", "true", false),
        ("damaged", "main", "false", false),
        ("absent-role", "main", "", false),
        ("duplicate", "main", "true\nmeta_agent=true", false),
    ] {
        let rig = Rig::new(tag, "codex", slot, Some("pending"), true);
        if !role.is_empty() {
            rig.row("meta_agent", role);
        }
        rig.run();
        notice(
            &rig.payload(),
            &format!("{NO_ID}{}", if fleet { fleet_order() } else { generic() }),
        );
        assert_eq!(rig.payload().contains("re-read the fleet state"), fleet);
    }
}

#[test]
fn recovery_pointer_quotes_operands_and_handles_unusable_names() {
    let cases = [
        (
            "quoted",
            "old team's session",
            "lead",
            " Before any other work run: CORE brief 'old team'\\''s session' --seat 'lead' — it holds your notes and your open requests; do not repeat what it shows as done.",
        ),
        (
            "bad-agent",
            "fixture",
            "bad agent",
            " Recover state with: CORE brief 'fixture'",
        ),
        (
            "agent-tab",
            "fixture",
            "bad\tagent",
            " Recover state with: CORE brief 'fixture'",
        ),
        ("session-tab", "bad\tname", "lead", ""),
    ];
    for (tag, session, agent, tail) in cases {
        let rig = Rig::new(tag, "codex", "main", Some("pending"), true);
        rig.row("session", session);
        rig.row("seat.main", agent);
        rig.run();
        let tail = tail.replace("CORE", &core_word());
        notice(&rig.payload(), &format!("{NO_ID}{tail}"));
    }
}

#[test]
fn failed_journal_append_still_tells_the_execed_seat() {
    let rig = Rig::new("append", "codex", "main", Some("pending"), true);
    std::fs::create_dir(rig.dir.join("events.jsonl")).expect("unappendable journal");
    let err = rig.run();
    assert!(
        err.contains("could not journal the conversation decision"),
        "{err}"
    );
    notice(&rig.payload(), &format!("{NO_ID}{}", generic()));
}
