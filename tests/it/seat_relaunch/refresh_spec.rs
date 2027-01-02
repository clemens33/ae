//! Refresh acceptance at the public binary: real `_run`, private tmux,
//! actual tool processes (interpreter copies), and actual checkpoint helpers.
//! The vendor substitute records its argv and submits only the bytes it sees.
//! The test authors the synthetic vendor-store rows and controls their timing.

#![allow(clippy::expect_used, reason = "private fixture evidence")]

use super::Rig;
use crate::cli::{OwnedChild, Runner, ae, bounded};
use crate::deliver::FAKE_TUI;
use crate::o2guard_p2_spec::World;
use crate::support::edit_once;
use ae::harness_state::{HarnessState, classify};
use ae::json::Value;
use ae::tool::ToolKind;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SESSION_ID: &str = "11111111-2222-4333-8444-555555555555";
const CONVERSATION: &str = "22222222-3333-4444-8555-666666666666";
const LAUNCH: &str = "33333333-4444-4555-8666-777777777777";
const A: &str = "Refresh acceptance instructions alpha.";
const C: &str = "Refresh acceptance instructions charlie.";
const CLAUDE_DONE: &str = "✻ Fixture · done 12:53 PM";
const CODEX_DONE: &str = "  done 12:53 PM";
const WAIT: Duration = Duration::from_mins(3);

type Out = (Option<i32>, String, String);

fn await_fact<T>(reason: &str, mut fact: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(value) = fact() {
            return value;
        }
        assert!(Instant::now() < deadline, "{reason}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("private fixture file")
}

fn set_row(path: &Path, key: &str, value: &str) {
    let original = read(path);
    let mut next = String::new();
    for line in original.lines() {
        if line.split_once('=').is_none_or(|(k, _)| k != key) {
            writeln!(next, "{line}").expect("string write");
        }
    }
    writeln!(next, "{key}={value}").expect("string write");
    fs::write(path, next).expect("fixture row");
}

// The fake is a real interpreter under the pane. Its process birth, namespace
// and working directory belong to it, even when the OS reuses a pid.
const PROCESS_FILE: &str = r#"
if ($kind eq 'claude') {
    require Cwd;
    my ($domain, $born);
    if ($^O eq 'linux') {
        open(my $stat, '<', "/proc/$$/stat") or die 'stat';
        my $line = <$stat>;
        close($stat);
        $line =~ s/^.*\) // or die 'stat comm';
        $born = (split / /, $line)[19];
        $domain = 'linux::' . (readlink("/proc/$$/ns/pid") or die 'namespace');
    } else {
        local $ENV{TZ} = 'UTC0';
        local $ENV{LC_ALL} = 'C';
        $domain = 'darwin';
        $born = `/bin/ps -p $$ -o lstart=`;
        $born =~ s/^\s+|\s+$//g;
        die 'birth' unless length $born;
    }
    my $cwd = Cwd::getcwd();
    $cwd =~ s/(["\\])/\\$1/g;
    my $file = "__ROOT__/home-a/sessions/$$.json";
    open(my $tmp, '>:raw', "$file.tmp") or die 'scratch process';
    print $tmp qq|{"pid":$$,"procStart":"$born","pidDomain":"$domain","kind":"interactive","cwd":"$cwd","sessionId":"__ID__"}\n|;
    close($tmp) or die 'close record';
    rename("$file.tmp", $file) or die 'publish record';
}
"#;

/// The same paste/Enter receiver the existing seatcompact integration uses.
/// The Claude receiver also publishes the witness of its own process. The
/// fixture never calls product logic to manufacture a compaction verdict.
fn prepare_fake(rig: &Rig, tool: &str) {
    let root = rig.scratch.display();
    let release = if tool == "claude" {
        "2.1.354"
    } else {
        "0.179.0"
    };
    let setup = format!(
        r#"if (@ARGV == 1 && $ARGV[0] eq '--version') {{ print "{tool} {release}\n"; exit 0; }}
open(my $launch, '>', "{root}/argv.$$") or die;
print $launch join("\0", @ARGV);
close($launch);
my ($out, $enters, $cols, $kind, $marker_secs, $mode, $control) =
    ("{root}/received", "{root}/enters", 200, "{tool}", 0, "compact", "{root}/control");
"#,
    );
    let codex = r#"    if ($kind eq 'codex') {
        print "\e[H\e[2JEarlier user quoted: 1 background terminal running\r\n$above\r\n\r\n$border\r\n\e[1m\e[39m$ornament\e[0m ";
        print $content eq '' ? "\e[2mAsk Codex to do anything\e[0m" : $content;
        print "\r\n$border\r\n  GPT-6.2-Sol high \xc2\xb7 ~/fixture \xc2\xb7 Context 2% used \xc2\xb7 weekly 70% left\r\n  \xe2\x86\x90 for agents \xc2\xb7 ? for shortcuts\r\n";
        return;
    }
"#;
    let override_frame = format!(
        r#"sub draw {{
    my ($content) = @_;
    if (open(my $frame, '<:raw', "{root}/frame-override")) {{
        local $/;
        my $screen = <$frame>;
        close($frame);
        $screen =~ s/\r?\n/\r\n/g;
        print "\e[H\e[2J$screen";
        return;
    }}"#
    );
    let record = PROCESS_FILE
        .replace("__ROOT__", &root.to_string())
        .replace("__ID__", CONVERSATION);
    let setup = format!("{setup}{record}");
    let mut script = FAKE_TUI.to_owned();
    for (piece, new) in [
        (
            "my ($out, $enters, $cols, $kind, $marker_secs, $mode, $control) = @ARGV;",
            setup.as_str(),
        ),
        (
            "my $above = \"fake tui transcript\";",
            format!("my $above = '{}';", done(tool)).as_str(),
        ),
        (
            "sub draw_claude {\n    my ($content) = @_;\n",
            format!("sub draw_claude {{\n    my ($content) = @_;\n{codex}").as_str(),
        ),
        (
            "sub draw {\n    my ($content) = @_;",
            override_frame.as_str(),
        ),
        (
            "$above\\r\\n$border",
            "Earlier transcript mentioned \\xc2\\xb7 1 shell\\r\\n$above\\r\\n$border",
        ),
        (
            "\\xf0\\x9f\\xa7\\xa0 fake context",
            "\\xf0\\x9f\\xa7\\xa0 Fable 5.1 (xhigh)  \\xf0\\x9f\\x93\\x81 ae  \\xf0\\x9f\\x8c\\xbf main  ctx 41%  \\x24234.88  cache warm",
        ),
        (
            "bypass permissions on\\r\\n",
            "bypass permissions on (shift+tab to cycle) \\xc2\\xb7 \\xe2\\x86\\x90 for agents\\r\\n",
        ),
        ("print $fh $buf;", "print $fh $buf, \"\\n\";"),
    ]
    .into_iter()
    .chain(left_refresh_spec::TRAPS)
    {
        script = edit_once(&script, piece, new);
    }
    assert!(script.contains("/frame-override"));
    assert!(script.contains("/argv.$$"), "argv receipt seam applied");
    fs::write(rig.scratch.join(format!("{tool}.pl")), script).expect("private receiver");
    fs::write(rig.scratch.join("control"), done(tool)).expect("initial done row");
}

fn done(tool: &str) -> &'static str {
    if tool == "claude" {
        CLAUDE_DONE
    } else {
        CODEX_DONE
    }
}

fn mark_owned(rig: &Rig, session: &str) {
    // Real launches stamp the session environment. Without this marker fleet
    // liveness returns Unknown even when the named tmux session exists.
    assert!(
        rig.tmux(&["set-environment", "-t", session, "AE_SESSION", "1"])
            .0,
        "positive fixture ownership for {session}"
    );
}

fn prepare_meta(rig: &Rig, root: &Path, slot: &str, tool: &str, profile: &str, cwd: &Path) {
    mark_owned(rig, &rig.session);
    let meta = rig.dir.join("meta");
    let work = root.join("work");
    if cwd != work {
        fs::create_dir(cwd).expect("the seat checkout");
        set_row(
            &meta,
            &format!("work_dir.{slot}"),
            &cwd.display().to_string(),
        );
    }
    let config = root.join("config");
    fs::write(
        rig.dir.join(ae::store::LAUNCH_ATTEMPT),
        ae::time::Timestamp::now().epoch().to_string(),
    )
    .expect("normal session launch stamp");
    for (key, value) in [
        ("session_id".to_owned(), SESSION_ID.to_owned()),
        ("work_dir".to_owned(), work.display().to_string()),
        (format!("profile.{slot}"), format!("fake-{profile}")),
        (format!("agent_bin.{slot}"), tool.to_owned()),
        (format!("launch_id.{slot}"), LAUNCH.to_owned()),
        (
            format!("harness_session.{slot}"),
            if tool == "claude" {
                CONVERSATION
            } else {
                "pending"
            }
            .to_owned(),
        ),
        (
            format!("capture_floor.{slot}"),
            (ae::time::Timestamp::now().epoch() - 1).to_string(),
        ),
    ] {
        set_row(&meta, &key, &value);
    }
    assert!(
        rig.tmux(&[
            "set-option",
            "-t",
            &rig.session,
            "@ae_session_uuid",
            SESSION_ID
        ])
        .0
    );
    for (key, value) in [
        ("HOME", root),
        ("AE_HOME", root),
        ("CONFIG_FILE", config.as_path()),
    ] {
        assert!(
            rig.tmux(&[
                "set-environment",
                "-t",
                &rig.session,
                key,
                &value.to_string_lossy()
            ])
            .0
        );
    }
}

struct RefreshRig {
    rig: Rig,
    pane: String,
    slot: String,
    agent: String,
    tool: String,
    config: PathBuf,
    transcript: PathBuf,
    initial_pid: u32,
}

impl RefreshRig {
    fn new(tag: &str, tool: &str, slot: &str) -> Self {
        Self::in_project(tag, tool, slot, "work")
    }

    fn in_project(tag: &str, tool: &str, slot: &str, project: &str) -> Self {
        let rig = Rig::new(tag);
        let root = fs::canonicalize(&rig.scratch).expect("canonical scratch");
        let (agent, profile) = (
            if slot == "main" { "lead" } else { "scout" },
            if tool == "claude" {
                "claude-a"
            } else {
                "codex"
            },
        );
        let pane = if slot == "main" {
            rig.main_pane.clone()
        } else {
            rig.seat_rows(slot, agent, profile, tool);
            rig.new_pane(slot, agent)
        };
        let config = root.join("config");
        let account = if tool == "claude" {
            root.join("home-a")
        } else {
            root.join("home-codex")
        };
        fs::create_dir_all(&account).expect("private conversation store");
        let contents = read(&config).replace(
            "fake-codex = \"",
            &format!("fake-codex = \"CODEX_HOME={} ", account.display()),
        );
        fs::write(&config, format!("{contents}watchdog = false\nchat = off\nquota = off\nauto_upgrade = off\nauto_trust = off\nversion_probe = off\n[prompt]\ninstructions = \"{A}\"\n")).expect("fixture config");
        let work = root.join(project);
        prepare_meta(&rig, &root, slot, tool, profile, &work);
        if tool == "claude" {
            fs::create_dir_all(account.join("sessions")).expect("private Claude witnesses");
        }
        prepare_fake(&rig, tool);
        crate::warm::perl(&root.join("tools").join(tool));
        let start = format!(
            "cd {} && HOME={} AE_HOME={} CONFIG_FILE={} {} _run {} {slot}",
            work.display(),
            root.display(),
            root.display(),
            config.display(),
            env!("CARGO_BIN_EXE_ae"),
            rig.dir.display()
        );
        assert!(rig.tmux(&["send-keys", "-t", &pane, &start, "Enter"]).0);
        let pid = await_fact(
            "a private _run reached the actual named interpreter",
            || {
                rig.tool_pid(&pane, tool).filter(|pid| {
                    root.join(format!("argv.{pid}")).is_file()
                        && classify(&rig.capture(&pane), ToolKind::from_binary_name(tool))
                            == HarnessState::Idle
                })
            },
        );
        let transcript = if tool == "claude" {
            account
                .join("projects")
                .join(ae::carry::project_key(&work))
                .join(format!("{CONVERSATION}.jsonl"))
        } else {
            let day = ae::time::Timestamp::now().to_string()[..10].replace('-', "/");
            account
                .join("sessions")
                .join(day)
                .join(format!("rollout-{CONVERSATION}.jsonl"))
        };
        fs::create_dir_all(transcript.parent().expect("store parent")).expect("conversation store");
        plant_transcript(&transcript, tool, &work);
        let fixture = Self {
            rig,
            pane,
            slot: slot.to_owned(),
            agent: agent.to_owned(),
            tool: tool.to_owned(),
            config,
            transcript,
            initial_pid: pid,
        };
        if tool == "codex" {
            fixture.success(&[
                "_register-sid",
                &fixture.rig.dir.to_string_lossy(),
                slot,
                CONVERSATION,
            ]);
        }
        assert_eq!(fixture.id(), CONVERSATION, "actual fresh start identity");
        assert!(
            fixture.argv(pid).contains(A),
            "the fresh start really received A"
        );
        assert!(fixture.rig.tool_pid(&fixture.pane, tool).is_some());
        fixture.assert_running();
        fixture
    }

    fn command(&self, caller: Option<&str>, args: &[&str]) -> Runner {
        let mut cmd = ae();
        cmd.env("HOME", &self.rig.scratch)
            .env("AE_HOME", &self.rig.scratch)
            .env("CONFIG_FILE", &self.config)
            .env("TMUX_TMPDIR", &self.rig.scratch)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &self.rig.sock)
            .env("AE_NO_AUTOSTART", "1")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_SENDER_OVERRIDE")
            .current_dir(self.rig.scratch.join("work"))
            .stdin(std::process::Stdio::null())
            .args(args);
        if let Some(pane) = caller {
            cmd.env("TMUX", format!("{},0,0", self.rig.sock.display()))
                .env("TMUX_PANE", pane);
        }
        cmd
    }

    fn run(&self, caller: Option<&str>, args: &[&str]) -> Out {
        let output = self.command(caller, args).output().expect("fixture entry");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn success(&self, args: &[&str]) -> String {
        let out = self.run(None, args);
        assert_eq!(out.0, Some(0), "{args:?}: {out:?}");
        out.1
    }

    fn assert_running(&self) {
        let listed = self.success(&["list"]);
        assert!(
            listed.lines().any(|line| {
                let mut cells = line.split_whitespace();
                cells.next() == Some(self.rig.session.as_str()) && cells.next() == Some("running")
            }),
            "the fixture session must be running: {listed}"
        );
    }

    fn status(&self) -> String {
        let status = self.success(&["brief", &self.rig.session]);
        assert!(
            status.starts_with(&format!("{} · running", self.rig.session)),
            "the fixture session must be running: {status}"
        );
        status
    }

    /// The way back that `ae brief` and `ae list` show for the seat, in the same words. For a seat
    /// that is only not proved, `ae list` says just that and `ae brief` alone names the way.
    fn way_back(&self) -> String {
        let views = [self.status(), self.success(&["list"])];
        let bare = views[0].contains("instructions not proved");
        if bare {
            let list = &views[1];
            assert_eq!(list.matches("instructions not proved").count(), 1, "{list}");
            assert!(!list.contains(" · recover: "), "{list}");
        }
        let views = if bare { &views[..1] } else { &views[..] };
        let mut ways = views.iter().map(|view| {
            let ways: Vec<&str> = view
                .lines()
                .filter_map(|line| line.split_once(" · recover: "))
                .map(|(_, way)| way)
                .collect();
            assert_eq!(ways.len(), 1, "one seat owes: {view}");
            ways[0].to_owned()
        });
        let brief = ways.next().expect("the way of the brief");
        assert!(ways.all(|list| list == brief), "both views say the same");
        brief
    }

    fn stale(&self) {
        fs::write(&self.config, read(&self.config).replace(A, C))
            .expect("change current launch instructions");
        assert!(
            self.status().contains("instructions stale"),
            "{}",
            self.status()
        );
    }

    fn id(&self) -> String {
        self.rig.meta_row(&format!("harness_session.{}", self.slot))
    }

    fn argv(&self, pid: u32) -> String {
        read(&self.rig.scratch.join(format!("argv.{pid}")))
    }

    fn control(&self, row: &str) {
        let temp = self.rig.scratch.join("control.tmp");
        fs::write(&temp, row).expect("a new vendor state");
        fs::rename(&temp, self.rig.scratch.join("control")).expect("atomic redraw control");
    }

    fn start_refresh(&self, caller: Option<&str>, tail: &[&str]) -> OwnedChild {
        let mut argv = vec!["refresh", self.rig.session.as_str()];
        argv.extend(tail);
        self.start_command(caller, &argv)
    }

    fn start_command(&self, caller: Option<&str>, argv: &[&str]) -> OwnedChild {
        let mut command = self.command(caller, argv);
        let shim = self.rig.scratch.join("between-looks");
        if shim.join("tmux").is_file() {
            command.env(
                "PATH",
                format!("{}:{}", shim.display(), crate::cli::shadowed_path()),
            );
        }
        command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("refresh child")
    }

    fn events(&self) -> Vec<Value> {
        self.rig
            .complete_events()
            .lines()
            .map(|line| ae::json::parse(line).expect("valid event"))
            .collect()
    }

    fn phase(&self, phase: &str) -> Option<Value> {
        self.events().into_iter().find(|row| {
            row.get_str("action") == Some("seat-refresh") && row.get_str("phase") == Some(phase)
        })
    }

    fn wait_event(&self, child: &mut OwnedChild, predicate: impl Fn(&Value) -> bool) -> Value {
        await_fact("refresh progress event", || {
            let event = self.events().into_iter().find(&predicate);
            assert!(
                event.is_some() || child.try_wait().expect("refresh child status").is_none(),
                "refresh exited too soon: {}",
                self.rig.complete_events()
            );
            event
        })
    }

    fn answer(&self, ask: &Value) {
        let reference = ask.get_str("ref").expect("checkpoint reference");
        let scope = format!("@{}", self.rig.session);
        let memo = format!("{reference} saved current task");
        for args in [
            vec![
                scope.as_str(),
                "memo",
                "add",
                "--topic",
                "checkpoint",
                &memo,
            ],
            vec![scope.as_str(), "reply", reference, "saved"],
        ] {
            let out = self.run(Some(&self.pane), &args);
            assert_eq!(out.0, Some(0), "checkpoint {args:?}: {out:?}");
        }
    }

    fn refuse(&self, caller: Option<&str>, tail: &[&str], reason: &str) {
        self.refusal(caller, tail, reason);
    }

    fn refusal(&self, caller: Option<&str>, tail: &[&str], reason: &str) -> String {
        let before = self.rig.received();
        let id = self.id();
        let strict = fs::read(ae::run::must_resume_marker(&self.rig.dir, &self.slot)).ok();
        let proof = self.rig.dir.join(format!("policy.{}", self.slot));
        let binding = fs::read(&proof).ok();
        let pid = self.rig.tool_pid(&self.pane, &self.tool);
        assert!(pid.is_some(), "a live seat at admission");
        let output = bounded(self.start_refresh(caller, tail), Duration::from_secs(30))
            .expect("a refusal returns without waiting for a checkpoint");
        let out = (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert_eq!(out.0, Some(1), "{reason}: {out:?}");
        // The verb owns a typed refusal line. An ordinary launch of a
        // session called `refresh`, or a different refusal, cannot satisfy it.
        let prefix = format!("ae refresh: refused ({reason}): ");
        let mut refusals = out
            .2
            .lines()
            .filter(|line| line.starts_with("ae refresh: refused ("));
        let detail = refusals
            .next()
            .and_then(|line| line.strip_prefix(&prefix))
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| panic!("expected {prefix:?} followed by a reason: {out:?}"));
        assert!(refusals.next().is_none(), "one typed refusal: {out:?}");
        if reason == "overflow" {
            assert!(
                detail.contains("fresh conversation"),
                "overflow recovery: {out:?}"
            );
        }
        assert_eq!(
            self.rig.tool_pid(&self.pane, &self.tool),
            pid,
            "original start remains"
        );
        assert_eq!(self.id(), id, "same conversation");
        assert_eq!(
            fs::read(&proof).ok(),
            binding,
            "refusal leaves the proof unchanged"
        );
        assert_eq!(self.rig.received(), before, "no receipt on refusal");
        assert_eq!(
            fs::read(ae::run::must_resume_marker(&self.rig.dir, &self.slot)).ok(),
            strict,
            "strict record unchanged"
        );
        assert!(
            !self
                .events()
                .iter()
                .any(|row| row.get_str("action") == Some("seat-refresh")),
            "refusal before stopping writes no refresh row"
        );
        detail.to_owned()
    }
}

fn plant_transcript(path: &Path, tool: &str, work: &Path) {
    let born = ae::time::Timestamp::now().to_string();
    let cwd = Value::str(work.to_string_lossy()).render();
    let bytes = if tool == "claude" {
        format!(
            "{{\"type\":\"user\",\"sessionId\":\"{CONVERSATION}\",\"timestamp\":\"{born}\",\"cwd\":{cwd},\"message\":{{\"role\":\"user\",\"content\":\"fixture\"}}}}\n"
        )
    } else {
        format!(
            "{{\"timestamp\":\"{born}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{CONVERSATION}\",\"cwd\":{cwd}}}}}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={LAUNCH}\"}}]}}}}\n"
        )
    };
    fs::write(path, bytes).expect("synthetic captured conversation");
}

fn assert_current(fixture: &RefreshRig) {
    fixture.assert_running();
    let status = fixture.status();
    let line = status
        .lines()
        .find(|line| line.contains(&fixture.agent) && line.contains(&fixture.slot));
    assert!(
        status.contains(&fixture.agent),
        "the seat is visible: {status}"
    );
    assert!(
        !status.contains("instructions stale")
            && !status.contains("instructions not proved")
            && !status.contains("instructions unknown")
            && !status.contains("instructions unverified")
            && !status.contains("instructions spend policy changed"),
        "current seat {line:?}: {status}"
    );
}

/// The positive control starts with a real A-origin, then actually changes to
/// C. Keep both displays in the test: changing only one leaves a stale remedy.
#[test]
fn refresh_current_seat_refuses_and_stale_seat_has_the_new_recovery_command() {
    let fixture = RefreshRig::new("rfcurrency", "claude", "main");
    assert_current(&fixture);
    for tail in [["lead", "other"], ["lead", "--force"]] {
        let out = fixture.run(None, &["refresh", &fixture.rig.session, tail[0], tail[1]]);
        assert_eq!(out.0, Some(2), "one seat, no force: {out:?}");
    }
    fixture.refuse(None, &[], "current");
    fixture.stale();
    let recovery = format!("ae refresh {} lead", fixture.rig.session);
    for view in [fixture.status(), fixture.success(&["list"])] {
        assert!(
            view.lines()
                .any(|line| line.contains("instructions stale") && line.contains(&recovery)),
            "{view}"
        );
    }
}

#[test]
fn refresh_missing_conversation_pending_or_start_marker_refuses_before_stopping() {
    let fixture = RefreshRig::new("rfexact", "claude", "main");
    fixture.stale();
    let bytes = fs::read(&fixture.transcript).expect("conversation store");
    fs::remove_file(&fixture.transcript).expect("missing conversation");
    fixture.refuse(None, &[], "store");
    fs::write(&fixture.transcript, bytes).expect("restore the conversation");
    let marker = ae::run::started_marker(&fixture.rig.dir, "main");
    let saved = fs::read(&marker).expect("real start marker");
    fs::remove_file(&marker).expect("no start marker");
    fixture.refuse(None, &[], "start-marker");
    fs::write(&marker, saved).expect("restore start marker");
    set_row(
        &fixture.rig.dir.join("meta"),
        "harness_session.main",
        "pending",
    );
    fixture.refuse(None, &[], "no-conversation");
}

/// The seat owes its instructions, and `ae refresh` refuses it for a reason that stands in the records of
/// ae. Each reason comes alone. The refresh is named before the first one and after the last one.
///
/// RED on `0806fd8d1`: every line names `ae refresh`, which ae then refuses.
///
/// Kills: a command in the advice that ae does not accept, a relaunch that a strict record forbids,
/// a promise to keep a conversation that a restart loses, and advice that never returns after repair.
#[test]
fn the_advice_names_a_refresh_only_where_ae_accepts_it() {
    let fixture = RefreshRig::new("rfadvice", "claude", "main");
    fixture.stale();
    let (dir, session) = (&fixture.rig.dir, &fixture.rig.session);
    let refresh = format!("ae refresh {session} lead");
    assert_eq!(fixture.way_back(), refresh, "control: nothing is missing");
    let mut seen = Vec::new();
    let mut refused = |category: &'static str| {
        fixture.refuse(None, &[], category);
        seen.push((category, fixture.way_back()));
    };

    let away = fixture.transcript.with_extension("away");
    fs::rename(&fixture.transcript, &away).expect("no saved conversation");
    refused("store");
    // ae holds this seat to its conversation, so a relaunch refuses a fresh one.
    let strict = ae::run::must_resume_marker(dir, "main");
    fs::write(&strict, format!("{CONVERSATION} {LAUNCH}\n")).expect("a strict record");
    refused("store");
    fs::remove_file(&strict).expect("no strict record");
    fs::rename(&away, &fixture.transcript).expect("the conversation is back");

    let marker = ae::run::started_marker(dir, "main");
    let saved = fs::read(&marker).expect("real start marker");
    fs::remove_file(&marker).expect("no start marker");
    refused("start-marker");
    fs::write(&marker, saved).expect("restore start marker");

    // The transcript still belongs to this seat when the session moves elsewhere.
    let meta = dir.join("meta");
    let facts = read(&meta);
    let work = fixture.rig.meta_row("work_dir");
    let other = fixture.rig.scratch.join("other");
    fs::create_dir(&other).expect("another directory");
    let other = fs::canonicalize(other).expect("another directory");
    set_row(&meta, "work_dir", &other.display().to_string());
    set_row(&meta, "work_dir.main", &work);
    assert_eq!(
        fixture.way_back(),
        refresh,
        "the transcript is in the seat project"
    );
    fs::write(&meta, &facts).expect("the directory of the session");

    // A seat of an older ae has no proof. ae never learned its conversation, or not where that is kept.
    let proof = dir.join("policy.main");
    let held = fs::read(&proof).expect("the proof of this start");
    fs::remove_file(&proof).expect("no proof");
    set_row(&meta, "harness_session.main", "pending");
    refused("no-conversation");
    fs::write(&meta, &facts).expect("the recorded conversation");
    ae::meta::rewrite(dir, "config_home.main", None).expect("no recorded store");
    refused("store");
    fs::write(&meta, &facts).expect("the recorded store");
    fs::write(&proof, held).expect("the proof");
    assert_eq!(fixture.way_back(), refresh, "control: all is back");

    let fresh = |why: &str| format!("a fresh conversation; ae cannot resume this one ({why})");
    let wanted = [
        (
            "store",
            format!(
                "no saved conversation to keep; end the tool in its pane, then ae @{session} relaunch lead (starts a fresh one)"
            ),
        ),
        ("store", fresh("no file holds it")),
        ("start-marker", fresh("its start marker is gone")),
        ("no-conversation", fresh("ae has not recorded its id")),
        (
            "store",
            format!(
                "a fresh conversation; or ae stop {session}; ae {session} --resume, then /compact (ae cannot confirm it)"
            ),
        ),
    ];
    assert_eq!(
        seen, wanted,
        "refused, and the way back that both views show"
    );
}

/// The seat never had a turn, so no file holds its conversation. A person does what the line says.
///
/// RED on `0806fd8d1`: the line names `ae refresh`, and that changes nothing.
///
/// Kills: advice that ae refuses, and advice after which the seat still owes its instructions.
#[test]
fn the_advice_for_a_seat_without_a_saved_conversation_ends_its_debt() {
    let fixture = RefreshRig::new("rfnoturn", "claude", "main");
    fixture.stale();
    fs::remove_file(&fixture.transcript).expect("no saved conversation");
    let way = fixture.way_back();
    let command = way
        .split_once("end the tool in its pane, then ae ")
        .and_then(|(_, rest)| rest.split_once(" ("))
        .map_or_else(
            || panic!("a command that ae accepts here: {way}"),
            |(command, _)| command.split(' ').collect::<Vec<_>>(),
        );
    // The tool ends, and the pane is at its shell again.
    let respawn = ["respawn-pane", "-k", "-t", &fixture.pane];
    assert!(fixture.rig.tmux(&respawn).0, "the tool ends");
    assert!(
        fixture.rig.wait_until(&fixture.pane, super::is_shell),
        "the pane is at its shell"
    );
    fixture.success(&command);
    let pid = await_fact(
        "the tool runs again and wrote what it was started with",
        || {
            let started = |pid: &u32| fixture.rig.scratch.join(format!("argv.{pid}")).is_file();
            fixture
                .rig
                .tool_pid(&fixture.pane, "claude")
                .filter(started)
        },
    );
    assert_ne!(pid, fixture.initial_pid, "a new start");
    assert!(
        fixture.argv(pid).contains(C),
        "with the instructions of now"
    );
    assert_current(&fixture);
}

/// Slice jnarrow, row 7: while a question stands on the seat's screen, no command helps before its answer.
/// The seat still owes its instructions, and the command is back when the question is gone.
///
/// RED on `e8612405a`: the line names `ae refresh` all the time, and ae refuses that at a dialog.
///
/// Kills: advice that reads only one of the two records, and advice that outlives the question.
#[test]
fn the_advice_answers_a_question_on_the_screen_first() {
    let fixture = RefreshRig::new("rfquestion", "claude", "main");
    fixture.stale();
    let session = fixture.rig.session.as_str();
    let book = |action: &str, summary: &str| {
        let stamp = ae::time::Timestamp::now().to_string();
        let mut fields = vec![
            ("ts", stamp.as_str()),
            ("actor", "watchdog"),
            ("action", action),
            ("target", "lead"),
            ("actor_session", session),
            ("summary", summary),
        ];
        if action.starts_with("dialog-stuck") {
            fields.extend([
                ("target_slot", "main"),
                ("target_session", session),
                ("target_session_id", SESSION_ID),
                ("target_pane", fixture.pane.as_str()),
                ("ref", "dg-20261230T000000Z-0000000a"),
            ]);
        }
        let row = fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), Value::str(value)));
        let row = Value::Obj(row.collect()).render();
        let journal = fixture.rig.dir.join("events.jsonl");
        let mut journal = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(journal)
            .expect("the journal");
        writeln!(journal, "{row}").expect("one row");
    };
    let refresh = format!("ae refresh {session} lead");
    assert_eq!(fixture.way_back(), refresh, "control: no question stands");
    let unreadable = format!(
        "cause=unknown-3 start=main:{LAUNCH}:123 start_at=WedDec300000002026 frame={} profile=fake-claude-a",
        "c7".repeat(32)
    );
    for (opens, words, ends, gone) in [
        (
            "human-prompt",
            "Trust this folder? — press: enter — answer it in the pane",
            "human-prompt-cleared",
            "the human-only prompt is gone from the pane",
        ),
        (
            "dialog-stuck",
            unreadable.as_str(),
            "dialog-stuck-cleared",
            "why=recovered",
        ),
    ] {
        book(opens, words);
        assert_eq!(
            fixture.way_back(),
            "answer the question in its pane first",
            "{opens}"
        );
        let status = fixture.status();
        assert!(status.contains("instructions stale"), "{opens}: {status}");
        book(ends, gone);
        assert_eq!(fixture.way_back(), refresh, "control: {ends}");
    }
}

/// A restart would yield the conversation that another seat records, so a refresh
/// refuses before it stops anything.
#[test]
fn refresh_refuses_a_conversation_that_another_seat_records() {
    let fixture = RefreshRig::new("rfheld", "claude", "main");
    fixture.stale();
    let peer = fixture.rig.scratch.join("sessions/peer");
    fs::create_dir_all(&peer).expect("another session");
    fs::write(
        peer.join("meta"),
        format!(
            "session=peer\nsession_id=99999999-9999-4999-8999-999999999999\nmode=local\nschema=2\nseat.main=holder\nagent_bin.main=claude\n\
             harness_session.main={CONVERSATION}\n"
        ),
    )
    .expect("the holder");

    let detail = fixture.refusal(None, &[], "no-conversation");

    assert!(detail.contains("peer/holder"), "{detail}");
}

fn role(fixture: &RefreshRig) -> crate::o2guard_p2_spec::Seat {
    let world = ManuallyDrop::new(World {
        root: fixture.rig.scratch.clone(),
        sock: fixture.rig.sock.clone(),
    });
    let overlay = world.root.join("orchestrator.config");
    fs::write(
        &overlay,
        include_str!("../../../contrib/aeorchestrator/orchestrator.config"),
    )
    .expect("private role overlay");
    let dispatcher = world.session(
        "orc",
        "boss",
        &format!("meta_agent=true\nlocal_config={}\n", overlay.display()),
    );
    set_row(&dispatcher.dir.join("meta"), "main_pane", &dispatcher.pane);
    mark_owned(&fixture.rig, "orc");
    dispatcher
}

#[test]
fn refresh_refuses_ordinary_and_unbound_orchestrator_callers() {
    let fixture = RefreshRig::new("rfactor", "claude", "main");
    fixture.stale();
    let world = ManuallyDrop::new(World {
        root: fixture.rig.scratch.clone(),
        sock: fixture.rig.sock.clone(),
    });
    let other = world.session("ordinary", "other", "");
    mark_owned(&fixture.rig, "ordinary");
    let dispatcher = role(&fixture);
    fixture.refuse(Some(&fixture.pane), &[], "caller");
    fixture.refuse(Some(&other.pane), &[], "caller");
    fixture.refuse(Some(&dispatcher.pane), &[], "uuid");
    fixture.refuse(
        Some(&dispatcher.pane),
        &["lead", "--expect-uuid", CONVERSATION],
        "uuid",
    );
    assert!(fixture.rig.received().is_empty());
}

const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
const LIMIT: &str = include_str!("../../fixtures/harness-state/claude-limit-2.1.296-180x50.txt");
const TRUST: &str = include_str!("../../fixtures/claude-trust/claude-trust-modal-39x23.txt");

fn paint(fixture: &RefreshRig, frame: &str, label: &str, needle: &str) {
    fs::write(fixture.rig.scratch.join("frame-override"), frame).expect("new synthetic frame");
    fixture.control(label);
    await_fact("requested frame now visible", || {
        fixture
            .rig
            .capture(&fixture.pane)
            .contains(needle)
            .then_some(())
    });
}

#[test]
fn refresh_refuses_draft_prompt_limit_background_and_unknown_footer_on_stale_seat() {
    let fixture = RefreshRig::new("rfframe", "claude", "main");
    fixture.stale();
    let shell = IDLE.replace("· ← for agents", "· 1 shell · ← for agents");
    let unknown = IDLE.replace("· ← for agents", "· unmeasured · ← for agents");
    let draft = IDLE.replace("❯\u{a0}", "❯ half a sentence");
    let busy = IDLE.replace(
        "✻ Crunched for 16s · done 4:01 PM",
        "✳ Thinking… (3s · esc to interrupt)",
    );
    let cells = [
        (shell.as_str(), "shell", "1 shell", "background"),
        (unknown.as_str(), "footer", "unmeasured", "footer"),
        (LIMIT, "limit", "⚠ Usage limit reached", "limit"),
        (draft.as_str(), "draft", "half a sentence", "draft"),
        (TRUST, "modal", "Quick safety check:", "prompt"),
        (busy.as_str(), "busy", "esc to interrupt", "busy"),
    ];
    for (frame, label, needle, reason) in cells {
        assert!(frame.contains(needle), "fixture {label} actually changed");
        paint(&fixture, frame, label, needle);
        if matches!(label, "shell" | "footer" | "limit") {
            await_fact("the independent idle read still passes", || {
                (classify(&fixture.rig.capture(&fixture.pane), ToolKind::Claude)
                    == HarnessState::Idle)
                    .then_some(())
            });
        }
        fixture.refuse(None, &[], reason);
    }
    // Same live stale seat, unchanged measured frame. Its admission must
    // reach the durable stopping row, as the P-b ended controls do.
    paint(
        &fixture,
        IDLE,
        "unchanged-idle",
        "✻ Crunched for 16s · done 4:01 PM",
    );
    await_fact("the unchanged frame is complete and idle", || {
        (classify(&fixture.rig.capture(&fixture.pane), ToolKind::Claude) == HarnessState::Idle)
            .then_some(())
    });
    let mut child = fixture.start_refresh(None, &[]);
    fixture.wait_event(&mut child, |row| {
        row.get_str("action") == Some("seat-refresh") && row.get_str("phase") == Some("stopping")
    });
    drop(child);
}

/// stockclaude: the status line of another person and the sign of the vim keys hold no refresh. The
/// `/rc` that Claude draws at the right edge above its mode row still does.
#[test]
fn anyclaude_refresh_takes_a_seat_below_any_status_line() {
    let fixture = RefreshRig::new("rfany", "claude", "main");
    fixture.stale();
    let status = "  🧠 Fable 5.1 (xhigh)  📁 ae  🌿 main  ctx 41%  $234.88  cache warm";
    let frame = edit_once(IDLE, status, "  my line one\n  my line two");
    let frame = edit_once(&frame, "  ⏵⏵ bypass", "  -- INSERT -- ⏵⏵ bypass");
    let mode = "\n  -- INSERT -- ⏵⏵ bypass permissions on (shift+tab to cycle) · ← for agents";
    let remote = format!("  my line two{:>64}{mode}", "/rc");
    let remote = edit_once(&frame, &format!("  my line two{mode}"), &remote);
    paint(&fixture, &remote, "any-remote", &format!("/rc{mode}"));
    fixture.refuse(None, &[], "footer");
    paint(
        &fixture,
        &frame,
        "any-person",
        &format!("my line two{mode}"),
    );
    let mut child = fixture.start_refresh(None, &[]);
    fixture.wait_event(&mut child, |row| {
        row.get_str("action") == Some("seat-refresh") && row.get_str("phase") == Some("stopping")
    });
    drop(child);
}

/// The P-b footer shapes at 60/80/160 columns with a dummy path replacing
/// the measured private path. The historical row stays above a later answer.
fn codex_pb_frame(width: usize, running: Option<&str>) -> String {
    let rule = "─".repeat(width);
    let footer = match width {
        60 => {
            "  GPT-6.2-Sol high · /tmp/fixture/which/continues/at/this/\n  path · Context 2% used · weekly 70% left\n  ← for agents · ? for shortcuts  ⚠ 2 warnings · f2 to view"
        }
        80 => {
            "  GPT-6.2-Sol high · /tmp/fixture\n  · Context 2% used · weekly 70% left\n  ← for agents · ? for shortcuts                      ⚠ 2 warnings · f2 to view"
        }
        160 => {
            "  GPT-6.2-Sol high · /tmp/fixture · Context 2% used · weekly 70% left\n  ← for agents · ? for shortcuts                                                                                                      ⚠ 2 warnings · f2 to view"
        }
        _ => panic!("P-b measured widths only"),
    };
    let live = running.map_or_else(String::new, |row| format!("\x1b[2m{row}\x1b[0m\n\n"));
    format!(
        "Earlier terminal report\n  1 background terminal running · /ps to view · /stop to clo\n\n• DONE\n\n{live}{rule}\n\x1b[1m\x1b[39m›\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m\n{rule}\n{footer}\n"
    )
}

fn resize(fixture: &RefreshRig, width: usize) {
    assert!(
        fixture
            .rig
            .tmux(&[
                "resize-window",
                "-t",
                &fixture.pane,
                "-x",
                &width.to_string(),
                "-y",
                "30"
            ])
            .0
    );
}

/// P-b (Codex 0.179.0): a live row above the top rule, one empty line
/// between. One/two and the narrow clipped suffix refuse before stopping.
#[test]
fn refresh_codex_background_terminals_refuse_even_with_a_clipped_row() {
    let fixture = RefreshRig::new("rfcodexbg", "codex", "main");
    fixture.stale();
    for (width, row) in [
        (
            80,
            "  1 background terminal running · /ps to view · /stop to close",
        ),
        (
            80,
            "  2 background terminals running · /ps to view · /stop to close",
        ),
        (
            60,
            "  1 background terminal running · /ps to view · /stop to clo",
        ),
        (
            60,
            "  2 background terminals running · /ps to view · /stop to cl",
        ),
        (
            160,
            "  1 background terminal running · /ps to view · /stop to close",
        ),
        (
            160,
            "  2 background terminals running · /ps to view · /stop to close",
        ),
    ] {
        resize(&fixture, width);
        let frame = codex_pb_frame(width, Some(row));
        paint(
            &fixture,
            &frame,
            &format!("pb-{width}-{row}"),
            &format!("• DONE\n\n{row}\n\n{}\n", "─".repeat(width)),
        );
        fixture.refuse(None, &[], "background");
    }
}

/// P-b 3-ended controls at the same widths: stop admission must succeed
/// once the live row disappears. The historical terminal report remains.
/// End after the durable admission row: real completion is tested separately.
#[test]
fn refresh_codex_ended_background_rows_are_only_history() {
    for width in [60, 80, 160] {
        let fixture = RefreshRig::new(&format!("rfcodexend{width}"), "codex", "main");
        fixture.stale();
        resize(&fixture, width);
        let frame = codex_pb_frame(width, None);
        paint(
            &fixture,
            &frame,
            &format!("pb-ended-{width}"),
            "Earlier terminal report",
        );
        await_fact("the ended frame is complete and idle", || {
            (classify(&fixture.rig.capture(&fixture.pane), ToolKind::Codex) == HarnessState::Idle)
                .then_some(())
        });
        let mut child = fixture.start_refresh(None, &[]);
        fixture.wait_event(&mut child, |row| {
            row.get_str("action") == Some("seat-refresh")
                && row.get_str("phase") == Some("stopping")
        });
        drop(child);
    }
}

/// The exact top-level evidence shape, sanitized from P-c, with a timestamp
/// after the actual dispatch. A summary or user message with the same words
/// is deliberately excluded from this positive record.
fn append_compaction(fixture: &RefreshRig) {
    let born = ae::time::Timestamp::now().to_string();
    let row = if fixture.tool == "claude" {
        format!(
            "{{\"parentUuid\":null,\"logicalParentUuid\":\"{CONVERSATION}\",\"isSidechain\":false,\"type\":\"system\",\"subtype\":\"compact_boundary\",\"content\":\"Conversation compacted\",\"level\":\"info\",\"compactMetadata\":{{\"trigger\":\"manual\",\"preTokens\":400,\"postTokens\":100}},\"uuid\":\"{LAUNCH}\",\"timestamp\":\"{born}\",\"sessionId\":\"{CONVERSATION}\",\"version\":\"2.1.354\"}}"
        )
    } else {
        format!(
            "{{\"timestamp\":\"{born}\",\"ordinal\":24,\"type\":\"compacted\",\"payload\":{{\"message\":\"fixture summary\",\"replacement_history\":[{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"{C}\"}}]}}]}}}}"
        )
    };
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .open(&fixture.transcript)
            .expect("same store inode"),
        "{row}"
    )
    .expect("new vendor record");
}

fn compact_receipts(fixture: &RefreshRig) -> usize {
    fixture
        .rig
        .received()
        .lines()
        .filter(|line| *line == "/compact" || line.starts_with("/compact checkpoint "))
        .count()
}

fn refresh_checkpoint(
    fixture: &RefreshRig,
    caller: Option<&str>,
    tail: &[&str],
) -> (OwnedChild, u32, Value) {
    wait_checkpoint(fixture, fixture.start_refresh(caller, tail))
}

fn wait_checkpoint(fixture: &RefreshRig, mut child: OwnedChild) -> (OwnedChild, u32, Value) {
    let ask = fixture.wait_event(&mut child, |row| row.get_str("action") == Some("ask"));
    let pid = fixture
        .rig
        .tool_pid(&fixture.pane, &fixture.tool)
        .expect("resumed tool is live");
    assert_ne!(pid, fixture.initial_pid, "new process before checkpoint");
    assert_eq!(fixture.id(), CONVERSATION);
    let argv = fixture.argv(pid);
    let resume_word = if fixture.tool == "claude" {
        "--resume"
    } else {
        "resume"
    };
    assert!(
        argv.contains(&format!("{resume_word}\0{CONVERSATION}")),
        "exact resume argv: {argv:?}"
    );
    assert!(
        argv.contains(C),
        "current instructions in actual launch argv"
    );
    assert!(!argv.contains(A), "original instructions were superseded");
    assert!(
        fixture.phase("resumed").is_some(),
        "resume journal precedes checkpoint"
    );
    await_fact("the actual checkpoint reached the tool", || {
        fixture
            .rig
            .received()
            .contains(ask.get_str("ref").expect("checkpoint ref"))
            .then_some(())
    });
    assert_eq!(
        compact_receipts(fixture),
        0,
        "checkpoint has not been answered"
    );
    (child, pid, ask)
}

fn await_compact(fixture: &RefreshRig, child: &mut OwnedChild) {
    fixture.wait_event(child, |row| row.get_str("action") == Some("seat-compact"));
    await_fact("actual slash command received", || {
        (compact_receipts(fixture) == 1).then_some(())
    });
    assert!(
        fixture.phase("compacting").is_some(),
        "compaction was durably attempted"
    );
}

fn refresh_dispatch(
    fixture: &RefreshRig,
    caller: Option<&str>,
    tail: &[&str],
) -> (OwnedChild, u32) {
    let (mut child, pid, ask) = refresh_checkpoint(fixture, caller, tail);
    fixture.answer(&ask);
    await_compact(fixture, &mut child);
    (child, pid)
}

fn conclude(fixture: &RefreshRig, child: OwnedChild, pid: u32, actor: &str) {
    append_compaction(fixture);
    fixture.control(if fixture.tool == "claude" {
        "⎿  Compacted (ctrl+o to see full summary)"
    } else {
        "  done 12:54 PM"
    });
    let output = bounded(child, WAIT).expect("refresh returned");
    assert_eq!(
        output.status.code(),
        Some(0),
        "{output:?}\n{}",
        fixture.rig.complete_events()
    );
    assert_eq!(
        fixture.rig.tool_pid(&fixture.pane, &fixture.tool),
        Some(pid)
    );
    assert_eq!(fixture.id(), CONVERSATION);
    assert_journal(fixture, pid, actor);
    assert_current(fixture);
}

fn assert_journal(fixture: &RefreshRig, pid: u32, actor: &str) {
    let journal = fixture.events();
    let phases: Vec<_> = journal
        .iter()
        .filter(|row| row.get_str("action") == Some("seat-refresh"))
        .collect();
    let names: Vec<_> = phases
        .iter()
        .map(|row| row.get_str("phase").expect("explicit phase"))
        .collect();
    assert_eq!(names, ["stopping", "resumed", "compacting", "done"]);
    let run = phases[0].get_str("run").expect("refresh id");
    assert!(run.starts_with("refresh-"), "{run}");
    for row in &phases {
        for (field, expected) in [
            ("run", run),
            ("ref", run),
            ("target_slot", fixture.slot.as_str()),
            ("target_session", fixture.rig.session.as_str()),
            ("target_session_id", SESSION_ID),
            ("conversation", CONVERSATION),
            ("launch", LAUNCH),
            ("actor", actor),
        ] {
            assert_eq!(row.get_str(field), Some(expected), "{field}: {row:?}");
        }
        let expected_pid = if row.get_str("phase") == Some("stopping") {
            fixture.initial_pid
        } else {
            pid
        };
        assert_eq!(
            row.get_str("start")
                .and_then(|start| start.split(':').nth(2))
                .and_then(|pid| pid.parse().ok()),
            Some(expected_pid)
        );
    }
    let handed = phases[1].get_str("handed").expect("resumed launch digest");
    let proof = read(&fixture.rig.dir.join(format!("policy.{}", fixture.slot)));
    assert!(
        proof.lines().any(|line| line == format!("origin={handed}")),
        "{proof}"
    );
    assert!(proof.lines().any(|line| line == "exposed="), "{proof}");
    assert!(
        proof.lines().any(|line| line == format!("handed={handed}")),
        "{proof}"
    );
    assert_eq!(handed.len(), 64);
    for row in &phases[1..] {
        assert_eq!(row.get_str("handed"), Some(handed));
    }
    assert!(phases[0].get_str("handed").is_none());
    assert!(phases.iter().all(|row| row.get_str("reason").is_none()));
    let strict = read(&ae::run::must_resume_marker(
        &fixture.rig.dir,
        &fixture.slot,
    ));
    assert!(
        strict
            .lines()
            .any(|line| line == format!("{CONVERSATION} {LAUNCH}"))
    );
    let checkpoint = journal
        .iter()
        .find(|row| row.get_str("action") == Some("ask"))
        .expect("the checkpoint")
        .get_str("ref")
        .expect("request id");
    for action in ["seat-compact", "seat-compact-observed"] {
        let rows: Vec<_> = journal
            .iter()
            .filter(|row| row.get_str("action") == Some(action))
            .collect();
        assert_eq!(rows.len(), 1, "one {action}");
        assert_eq!(rows[0].get_str("run"), Some(run));
        assert_eq!(rows[0].get_str("ref"), Some(checkpoint));
    }
    assert!(
        !journal
            .iter()
            .any(|row| row.get_str("action") == Some("seat-compact-run")),
        "one refresh run, no fleet compaction"
    );
}

#[test]
fn refresh_human_stale_claude_resumes_compacts_and_proves_current() {
    let fixture = RefreshRig::new("rfclaude", "claude", "main");
    fixture.stale();
    // A prior possible update turn B remains in the proof on exact resume.
    let proof = fixture.rig.dir.join("policy.main");
    set_row(&proof, "exposed", &format!("{}:kept", "b".repeat(64)));
    crate::deadtool::claude_release(&fixture.rig.scratch.join("tools/claude"), "2.1.358");
    let (mut child, pid, ask) = refresh_checkpoint(&fixture, None, &[]);
    let launch = fixture.argv(pid);
    let words: Vec<_> = launch.split('\0').collect();
    assert!(
        words
            .windows(2)
            .any(|pair| pair == ["--system-prompt-snapshot", "off"]),
        "{words:?}"
    );
    let work = fs::canonicalize(fixture.rig.scratch.join("work")).expect("session folder");
    folder_refresh_spec::check_cwd(&fixture, pid, &work);
    let busy = IDLE
        .replace(
            "✻ Crunched for 16s · done 4:01 PM",
            "✳ Thinking… (3s · esc to interrupt)",
        )
        .replace("· ← for agents", "· esc to interrupt");
    paint(&fixture, &busy, "checkpoint-busy", "✳ Thinking…");
    assert_eq!(
        classify(&fixture.rig.capture(&fixture.pane), ToolKind::Claude),
        HarnessState::Busy
    );
    fixture.answer(&ask);
    // The real reply closes the checkpoint during the tool's turn. Keep the
    // frame busy across several checkpoint polling intervals before releasing it.
    let busy_until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < busy_until {
        assert!(
            child.try_wait().expect("refresh child status").is_none(),
            "refresh must wait for the checkpoint turn to end: {}",
            fixture.rig.complete_events()
        );
        assert!(fixture.phase("compacting").is_none(), "busy at dispatch");
        assert_eq!(compact_receipts(&fixture), 0, "slash command while busy");
        std::thread::sleep(Duration::from_millis(100));
    }
    fs::remove_file(fixture.rig.scratch.join("frame-override")).expect("release busy frame");
    fixture.control(CLAUDE_DONE);
    await_fact("idle after checkpoint turn", || {
        (classify(&fixture.rig.capture(&fixture.pane), ToolKind::Claude) == HarnessState::Idle)
            .then_some(())
    });
    await_compact(&fixture, &mut child);
    assert!(
        read(&proof).contains(&"b".repeat(64)),
        "B survives through the dispatch"
    );
    conclude(&fixture, child, pid, "human");
}

#[test]
fn refresh_overflow_needs_a_fresh_conversation_before_stop() {
    let fixture = RefreshRig::new("rfoverflow", "claude", "main");
    fixture.stale();
    let proof = fixture.rig.dir.join("policy.main");
    set_row(&proof, "exposed", "overflow");
    fixture.refuse(None, &[], "overflow");
    assert!(read(&proof).contains("exposed=overflow"));
}

#[test]
fn refresh_bound_orchestrator_codex_resumes_compacts_and_proves_current() {
    let fixture = RefreshRig::new("rfcodex", "codex", "main");
    fixture.stale();
    let dispatcher = role(&fixture);
    let (child, pid) = refresh_dispatch(
        &fixture,
        Some(&dispatcher.pane),
        &["lead", "--expect-uuid", SESSION_ID],
    );
    conclude(&fixture, child, pid, "ae/orchestrator");
    let events = crate::o2guard_p2_spec::ledger(&dispatcher.dir);
    for action in ["dispatch-request", "dispatch-result"] {
        assert!(
            events.contains(&format!("\"action\":\"{action}\"")),
            "{events}"
        );
    }
}

#[test]
fn refresh_named_spawned_legacy_seat_is_admitted() {
    let fixture = RefreshRig::new("rflegacy", "claude", "spawned.0");
    let proof = fixture.rig.dir.join("policy.spawned.0");
    fs::remove_file(proof).expect("legacy seat has no proof file");
    fs::write(&fixture.config, read(&fixture.config).replace(A, C)).expect("changed launch render");
    assert!(
        fixture.status().contains("instructions not proved"),
        "{}",
        fixture.status()
    );
    let (child, pid) = refresh_dispatch(&fixture, None, &["scout"]);
    conclude(&fixture, child, pid, "human");
}

#[test]
fn refresh_config_changes_after_checkpoint_keep_instructions_stale_even_after_compaction() {
    let fixture = RefreshRig::new("rfdrift", "claude", "main");
    fixture.stale();
    let (child, pid) = refresh_dispatch(&fixture, None, &[]);
    fs::write(
        &fixture.config,
        read(&fixture.config).replace(C, "Refresh acceptance instructions delta."),
    )
    .expect("new current render during compact");
    append_compaction(&fixture);
    fixture.control("⎿  Compacted (ctrl+o to see full summary)");
    let out = bounded(child, WAIT).expect("refresh returned");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(fixture.phase("done").is_none());
    let failed = fixture.phase("failed").expect("partial failure journal");
    assert_eq!(
        failed
            .get_str("reason")
            .map(|reason| reason.split(':').next().expect("category")),
        Some("config-changed")
    );
    assert_eq!(
        fixture.rig.tool_pid(&fixture.pane, &fixture.tool),
        Some(pid)
    );
    assert_eq!(fixture.id(), CONVERSATION);
    assert!(
        fixture.status().contains("instructions stale"),
        "{}",
        fixture.status()
    );
    assert_eq!(compact_receipts(&fixture), 1, "one compaction attempt");
}

const SECOND_ID: &str = "44444444-5555-4666-8777-888888888888";

/// Put `script` before the real tmux, its `__REAL__`, for the refresh command alone.
fn tmux_shim(fixture: &RefreshRig, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    let path = crate::cli::shadowed_path();
    let real = std::env::split_paths(&path)
        .map(|p| p.join("tmux"))
        .find(|p| p.is_file())
        .expect("real tmux");
    let dir = fixture.rig.scratch.join("between-looks");
    fs::create_dir(&dir).expect("private tmux shim");
    let shim = dir.join("tmux");
    fs::write(
        &shim,
        script.replace("__REAL__", &real.display().to_string()),
    )
    .expect("tmux wrapper");
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("executable wrapper");
    crate::warm::script(&shim);
}

/// Only the refresh command sees this tmux. Its first screen read lies
/// between the admission look and the locked stop. The swap is atomic and
/// consumes its source, so later reads cannot perform it again.
fn between_looks(fixture: &RefreshRig, record: &Path) -> PathBuf {
    let script = r#"#!/usr/bin/perl
use strict;
use warnings;
my $record = '__FILE__';
if ((grep { $_ eq 'capture-pane' } @ARGV) && -e "$record.next") {
    rename("$record.next", $record) or die 'change at first reading';
    open(my $mark, '>', "$record.changed") or die 'mark change';
    close($mark) or die 'finish marker';
}
exec '__REAL__', @ARGV or die 'tmux';
"#;
    tmux_shim(
        fixture,
        &script.replace("__FILE__", &record.display().to_string()),
    );
    PathBuf::from(format!("{}.changed", record.display()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Witness {
    Same,
    Other,
    Unknown,
    Unsettled,
}

fn live_witness(tag: &str, first: Witness, second: Witness) {
    use Witness::{Other, Same, Unknown, Unsettled};
    let fixture = RefreshRig::new(tag, "claude", "main");
    fixture.stale();
    let record = fixture
        .rig
        .scratch
        .join("home-a/sessions")
        .join(format!("{}.json", fixture.initial_pid));
    let same = read(&record);
    assert!(same.contains(CONVERSATION));
    let other = same.replace(CONVERSATION, SECOND_ID);
    let sibling = fixture
        .transcript
        .with_file_name(format!("{SECOND_ID}.jsonl"));
    if [first, second].contains(&Other) {
        fs::write(
            &sibling,
            read(&fixture.transcript).replace(CONVERSATION, SECOND_ID),
        )
        .expect("a full first user row under the unrelated id");
    }
    let bytes = |look| match look {
        Same => same.as_str(),
        Other | Unsettled => other.as_str(),
        Unknown => "{}\n",
    };
    fs::write(&record, bytes(first)).expect("admission witness");
    fs::write(record.with_extension("json.next"), bytes(second)).expect("next witness");
    let changed = between_looks(&fixture, &record);
    if first == Unknown && second == Same {
        let (child, pid) = refresh_dispatch(&fixture, None, &[]);
        assert!(
            changed.is_file(),
            "we really replaced the unreadable file before stop"
        );
        conclude(&fixture, child, pid, "human");
        return;
    }
    let detail = fixture.refusal(None, &[], "seat");
    let early = matches!(first, Other | Unsettled);
    assert_eq!(
        changed.is_file(),
        !early,
        "{first:?} then {second:?}: {detail}"
    );
    assert_eq!(read(&record), bytes(if early { first } else { second }));
    match if early { first } else { second } {
        Unknown => {
            assert!(
                detail.contains("could not check which conversation it works in"),
                "{detail}"
            );
            assert!(
                detail.contains("try again in a few seconds")
                    && detail.contains("compact it by hand"),
                "{detail}"
            );
        }
        Other => assert!(
            detail.contains(SECOND_ID) && detail.contains("no copy of the recorded one"),
            "{detail}"
        ),
        Unsettled => assert!(detail.contains(SECOND_ID), "{detail}"),
        Same => panic!("a known conversation should pass"),
    }
}

#[test]
fn refresh_keeps_the_first_proof_of_unrelated_work_even_if_the_witness_then_disappears() {
    live_witness("rfother", Witness::Other, Witness::Unknown);
}

#[test]
fn refresh_does_not_stop_a_claude_whose_witness_disappears_under_the_locks() {
    live_witness("rflost", Witness::Same, Witness::Unknown);
}

#[test]
fn refresh_refuses_an_unrelated_conversation_first_seen_at_the_locked_stop() {
    live_witness("rfchanged", Witness::Same, Witness::Other);
}

#[test]
fn refresh_cannot_stop_a_claude_that_never_proved_its_conversation() {
    live_witness("rfunknown", Witness::Unknown, Witness::Unknown);
}

#[test]
fn refresh_still_keeps_a_possible_copy_without_a_readable_origin_at_the_stop() {
    live_witness("rfunclear", Witness::Same, Witness::Unsettled);
}

#[test]
fn an_unreadable_first_look_may_recover_at_the_locked_stop() {
    live_witness("rfrecovers", Witness::Unknown, Witness::Same);
}

#[path = "deadclear_spec.rs"]
mod deadclear_spec;
#[path = "folder_refresh_spec.rs"]
mod folder_refresh_spec;
#[path = "left_refresh_spec.rs"]
mod left_refresh_spec;
#[path = "seatwait_refresh_spec.rs"]
mod seatwait_refresh_spec;
#[path = "slim_refresh_spec.rs"]
mod slim_refresh_spec;
