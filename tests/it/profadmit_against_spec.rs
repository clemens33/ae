//! #257 S3b2 B acceptance: advice about the current producer pane.
//! Oracle: s3b2-plan.md rev7, including the foreground and process-table ruling.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns the private state, process fixtures and tmux socket"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::cli::{OwnedScratch, ae};

const SESSION: &str = "target";
const SEAT: &str = "maker";
const SID: &str = "11111111-1111-4111-8111-111111111111";
const OTHER_SID: &str = "22222222-2222-4222-8222-222222222222";
const UNPROVEN: &str = "Rule 11: producer lab unproven (";
const END: &str = "); nothing is marked safe";
const CONFIRM: &str = "rule 11: gate needs pane confirmation";
const CX_44: &str = include_str!("../fixtures/harness-state/codex-idle-hint-wrap-0.172-44w.txt");
const CX_80: &str = include_str!("../fixtures/harness-state/codex-idle-hint-wrap-0.172-80w.txt");
const CLAUDE: &str = include_str!("../fixtures/harness-state/claude-opus55-1m-2.1.280.txt");

const CONFIG: &str = "\
[workspace]
quota = off
[profiles]
claimed = codex --model gpt-6.1-sol
declared = grok
both = codex --model gpt-6.1-sol
disagree-claim = codex --model gpt-6.1-sol
disagree-declared = claude --model claude-opus-5-5
other = claude --model claude-opus-5-5
different-labs = claude --model claude-opus-5-5
unknown = codex --model gpt-6.1-unknown
router = grok
unreadable = codex --model gpt-6.1-sol --model gpt-6.2-sol
held = codex --model gpt-6.1-sol
[admission]
claimed = roles=build
declared = roles=build declared_lab=openai
both = roles=build declared_lab=OpenAI
disagree-claim = roles=build declared_lab=Anthropic
disagree-declared = roles=build declared_lab=OpenAI
other = roles=build
different-labs = roles=build declared_lab=Google
unknown = roles=build
router = roles=build declared_lab=OpenRouter
unreadable = roles=build
held = roles=build hold=maintenance
[roles]
build = other, different-labs, unknown, router, unreadable, disagree-declared, both, claimed, declared, disagree-claim, held
";

// These implement the external observations only. Every response is still
// parsed by ae's real transport, metadata, process-tree and identity readers.
// The phase changes in the capture call, never according to a clock.
const TMUX: &str = r#"#!/bin/sh
d=$AGAINST_FIXTURE
[ "$1" = -u ] && shift
case "$1:$2" in
    "-S:$d/socket"|"-S:$d/other-socket") ;;
    *)
        printf 'unexpected socket: %s\n' "$*" >> "$d/unexpected"
        exit 97 ;;
esac
shift 2
printf '%s\n' "$1" >> "$d/tmux.calls"
phase=before
[ ! -f "$d/captured" ] || phase=after
case "$1:$*" in
    'display-message:display-message -p #{pid} | #{start_time}')
        cat "$d/server.$phase" ;;
    'display-message:display-message -p -t %17 #{pane_dead}'|'display-message:display-message -p -t %18 #{pane_dead}')
        cat "$d/dead.$phase" ;;
    'list-panes:list-panes -s -t =target -F '*)
        cat "$d/panes.$phase" ;;
    'capture-pane:capture-pane -p -J -S -40 -E - -t %17')
        printf 'capture\n' >> "$d/tmux.reads"
        : > "$d/captured"
        if [ -f "$d/replace-meta" ]; then
            cp "$d/replace-meta" "$AGAINST_META" || exit 98
        fi
        cat "$d/capture" ;;
    *)
        printf 'unexpected tmux: %s\n' "$*" >> "$d/unexpected"
        exit 97 ;;
esac
"#;

const PROCESS_TABLE: &str = r#"#!/bin/sh
d=$AGAINST_FIXTURE
if [ "$#" != 3 ] || [ "$1" != -A ] || [ "$2" != -o ] || [ "$3" != pid=,ppid=,comm= ]; then
    printf 'unexpected process query: %s\n' "$*" >> "$d/unexpected"
    exit 97
fi
phase=before
[ ! -f "$d/captured" ] || phase=after
printf '%s\n' "$phase" >> "$d/process.reads"
cat "$d/process.$phase"
"#;

const CANARY: &str = r#"#!/bin/sh
printf 'unexpected child: %s\n' "$0" >> "$AGAINST_FIXTURE/unexpected"
exit 97
"#;

struct World {
    _scratch: OwnedScratch,
    root: PathBuf,
    io: PathBuf,
    meta: PathBuf,
}

impl World {
    fn new(tag: &str) -> Self {
        let scratch = OwnedScratch::root("pab", tag);
        let root = fs::canonicalize(scratch.path()).expect("fixture root");
        let io = root.join("io");
        let meta = root.join("state/sessions").join(SESSION).join("meta");
        for dir in [
            io.join("bin"),
            root.join("origin"),
            root.join("home"),
            meta.parent().expect("session directory").to_owned(),
        ] {
            fs::create_dir_all(dir).expect("fixture directory");
        }
        fs::write(root.join("state/config"), CONFIG).expect("config");
        for (program, script) in [("tmux", TMUX), ("ps", PROCESS_TABLE)].into_iter().chain(
            [
                "codex", "claude", "grok", "agy", "muse", "opencode", "curl", "git",
            ]
            .map(|program| (program, CANARY)),
        ) {
            executable(&io.join("bin").join(program), script);
        }
        let world = Self {
            _scratch: scratch,
            root,
            io,
            meta,
        };
        world.producer("codex", "codex", CX_80);
        for phase in ["before", "after"] {
            world.write(&format!("server.{phase}"), "201 | 1700000000\n");
            world.write(&format!("dead.{phase}"), "0\n");
        }
        world
    }

    fn meta_for(&self, tool: &str) -> String {
        format!(
            "schema=2\nsession={SESSION}\nsession_id={SID}\norigin={}\nconfig={}\n\
             tmux_server_kind=socket\ntmux_server={}\nmain_pane=%17\n\
             seat.main={SEAT}\nprofile.main=other\nagent_bin.main={tool}\n\
             launch_id.main=prior-launch\nobserved_model.main=gpt-6.1-sol\n\
             observed_model_pin.main=gpt-6.1-sol\n",
            self.root.join("origin").display(),
            self.root.join("state/config").display(),
            self.io.join("socket").display(),
        )
    }

    fn producer(&self, tool: &str, foreground: &str, capture: &str) {
        fs::write(&self.meta, self.meta_for(tool)).expect("producer meta");
        for phase in ["before", "after"] {
            self.write(
                &format!("panes.{phase}"),
                &format!("%17 | main | {SEAT} | 901 |  |  | {foreground}\n"),
            );
            self.write(
                &format!("process.{phase}"),
                &format!("901 1 sh\n902 901 {tool}\n"),
            );
        }
        self.write("capture", capture);
    }

    fn write(&self, file: &str, body: &str) {
        fs::write(self.io.join(file), body).expect("external observation");
    }

    fn query(&self, args: &[&str]) -> Run {
        // A second query repeats the same observation from its first end.
        for file in [
            "captured",
            "tmux.calls",
            "tmux.reads",
            "process.reads",
            "unexpected",
        ] {
            let file = self.io.join(file);
            if file.exists() {
                fs::remove_file(file).expect("prior fixture trace");
            }
        }
        let output = ae()
            .env("HOME", self.root.join("home"))
            .env("AE_HOME", self.root.join("state"))
            .env("CONFIG_FILE", self.root.join("state/config"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.io.join("bin").display()),
            )
            .env("AGAINST_FIXTURE", &self.io)
            .env("AGAINST_META", &self.meta)
            .current_dir(self.root.join("origin"))
            .args(["profiles", "--for", "build"])
            .args(args)
            .output()
            .expect("run profiles");
        assert!(
            !self.io.join("unexpected").exists(),
            "{:?}",
            fs::read_to_string(self.io.join("unexpected"))
        );
        Run {
            code: output.status.code(),
            out: String::from_utf8(output.stdout).expect("UTF-8 stdout"),
            err: String::from_utf8(output.stderr).expect("UTF-8 stderr"),
        }
    }

    fn plain(&self) -> String {
        let report = self.query(&["--session", SESSION]).report();
        same_header(&report, SESSION);
        report
    }

    fn against(&self) -> String {
        let report = self
            .query(&["--session", SESSION, "--against", SEAT])
            .report();
        same_header(&report, SESSION);
        report
    }

    #[track_caller]
    fn no_live_reads(&self) {
        assert!(!self.io.join("tmux.calls").exists(), "unexpected tmux read");
        assert!(
            !self.io.join("process.reads").exists(),
            "unexpected process read"
        );
    }

    fn prove_capture_read(&self) {
        assert_eq!(
            fs::read_to_string(self.io.join("tmux.reads")).expect("capture read"),
            "capture\n"
        );
    }
}

#[derive(Debug)]
struct Run {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Run {
    #[track_caller]
    fn report(self) -> String {
        assert_eq!(self.code, Some(0), "{self:?}");
        assert!(self.err.is_empty(), "{self:?}");
        self.out
    }

    #[track_caller]
    fn refused(self, code: i32) {
        assert_eq!(self.code, Some(code), "{self:?}");
        assert!(self.out.is_empty() && !self.err.is_empty(), "{self:?}");
    }
}

fn executable(path: &Path, script: &str) {
    fs::write(path, script).expect("fixture script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("executable fixture");
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut entries = vec![(dir.to_owned(), None)];
    for entry in fs::read_dir(dir).expect("fixture state directory") {
        let entry = entry.expect("fixture state entry");
        let path = entry.path();
        if entry.file_type().expect("fixture state type").is_dir() {
            entries.extend(snapshot(&path));
        } else {
            entries.push((
                path.clone(),
                Some(fs::read(path).expect("fixture state file")),
            ));
        }
    }
    entries.sort_unstable();
    entries
}

#[track_caller]
fn same_header(report: &str, session: &str) {
    let header = format!(
        "Profile advice: role=build class=ordinary session={session} data=unknown\n\
         ae profiles gives advice. Only automatic spawn uses that advice to choose. An explicit --using keeps its current checks.\n\
         Quota not applied (ae quota shows it). A claimed or declared lab never gates rule 11.\n\
         Order: [roles] build, then other admitted profiles in [profiles] order.\n"
    );
    assert!(report.starts_with(&header), "{report}");
}

#[track_caller]
fn rule11(report: &str) -> &str {
    let lines: Vec<_> = report
        .lines()
        .filter(|line| line.starts_with("Rule 11: "))
        .collect();
    assert_eq!(lines.len(), 1, "{report}");
    assert_eq!(report.lines().nth(4), Some(lines[0]), "{report}");
    lines[0]
}

#[track_caller]
fn unproven(report: &str, plain: &str) {
    let line = rule11(report);
    let reason = line
        .strip_prefix(UNPROVEN)
        .and_then(|line| line.strip_suffix(END));
    assert!(reason.is_some_and(|why| !why.trim().is_empty()), "{report}");
    assert_eq!(report.replacen(&format!("{line}\n"), "", 1), plain);
}

#[track_caller]
fn proven(report: &str, seat: &str, model: &str, lab: &str) {
    assert_eq!(
        rule11(report),
        format!(
            "Rule 11: producer {seat} runs {model}, lab {lab}, read from its pane now; \
             a claimed or declared lab equal to it is excluded. Gate needs pane confirmation."
        )
    );
}

fn candidate_names(report: &str) -> Vec<&str> {
    report
        .lines()
        .filter_map(|line| line.strip_prefix("candidate "))
        .map(|line| line.split_whitespace().nth(1).expect("profile name"))
        .collect()
}

#[track_caller]
fn exclusion(report: &str, name: &str) -> String {
    let prefix = format!("excluded {name}:");
    assert!(!candidate_names(report).contains(&name), "{report}");
    report
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing {prefix}: {report}"))
        .trim()
        .to_owned()
}

#[track_caller]
fn confirms(report: &str, name: &str) {
    let reasons = report.lines().skip_while(|line| {
        line.strip_prefix("candidate ")
            .and_then(|row| row.split_whitespace().nth(1))
            != Some(name)
    });
    assert!(
        reasons
            .skip(1)
            .take_while(|line| line.starts_with("  "))
            .any(|line| line.contains(CONFIRM)),
        "{name}: {report}"
    );
}

#[test]
fn a_wrapped_codex_producer_excludes_each_independent_same_lab_source() {
    let world = World::new("labs");
    for frame in [CX_44, CX_80] {
        world.write("capture", frame);
        let report = world.against();
        proven(&report, SEAT, "gpt-6.2-sol", "OpenAI");
        assert_eq!(
            candidate_names(&report),
            ["other", "different-labs", "unknown", "router", "unreadable"]
        );
        for name in candidate_names(&report) {
            confirms(&report, name);
        }
        let claimed = "rule 11: lab OpenAI (claimed) equals the producer's";
        let declared = "rule 11: lab OpenAI (declared) equals the producer's";
        assert_eq!(exclusion(&report, "claimed"), claimed);
        assert_eq!(
            exclusion(&report, "declared"),
            "rule 11: lab openai (declared) equals the producer's"
        );
        assert_eq!(exclusion(&report, "both"), format!("{claimed}; {declared}"));
        assert_eq!(exclusion(&report, "disagree-claim"), claimed);
        assert_eq!(exclusion(&report, "disagree-declared"), declared);
        assert_eq!(
            exclusion(&report, "held"),
            format!("hold: maintenance; {claimed}")
        );
        world.prove_capture_read();
        assert_eq!(
            fs::read_to_string(world.io.join("process.reads")).expect("two-end process proof"),
            "before\nafter\n"
        );
    }
}

#[test]
fn a_claude_label_is_proved_even_with_a_corroborated_version_foreground() {
    for foreground in ["claude", "2.1.280"] {
        let world = World::new("claude");
        world.producer("claude", foreground, CLAUDE);
        let report = world.against();
        proven(&report, SEAT, "Opus 5.5 (1M context)", "Anthropic");
        assert!(exclusion(&report, "other").contains("lab Anthropic (claimed)"));
        confirms(&report, "claimed");
        world.prove_capture_read();
    }
}

#[test]
fn an_unreadable_capture_never_uses_a_stored_observed_model() {
    let world = World::new("drift");
    let plain = world.plain();
    fs::remove_file(world.io.join("capture")).expect("failed capture fixture");
    unproven(&world.against(), &plain);
    world.prove_capture_read();
}

#[test]
fn unrecognised_or_unsupported_pane_labels_never_prove_a_lab() {
    let world = World::new("labels");
    let plain = world.plain();
    world.write("capture", &CX_80.replace("GPT-6.2-Sol", "GPT-6.2-Solar"));
    unproven(&world.against(), &plain);
    world.prove_capture_read();
    world.producer(
        "claude",
        "claude",
        &CLAUDE.replace("Opus 5.5", "Unknown 9.0"),
    );
    unproven(&world.against(), &plain);
    world.prove_capture_read();
    for tool in ["muse", "opencode", "agy", "grok"] {
        world.producer(tool, tool, CX_80);
        unproven(&world.against(), &plain);
    }
}

#[test]
fn a_shell_with_a_background_harness_and_its_retained_frame_is_unproven() {
    let world = World::new("shell");
    let plain = world.plain();
    for (tool, frame) in [("codex", CX_80), ("claude", CLAUDE)] {
        world.producer(tool, "sh", frame);
        unproven(&world.against(), &plain);
    }
}

#[test]
fn a_failed_missing_or_conflicting_process_proof_never_excludes() {
    let world = World::new("process");
    let plain = world.plain();
    for (foreground, table) in [
        ("claude", "broken process row\n"),
        ("claude", "902 901 claude\n"),
        ("claude", "901 1 sh\n902 901 claude\n903 901 codex\n"),
        ("2.1.280", "901 1 sh\n902 901 helper\n"),
        ("codex", "901 1 sh\n902 901 claude\n"),
    ] {
        world.producer("claude", foreground, CLAUDE);
        world.write("process.before", table);
        unproven(&world.against(), &plain);
    }
    world.producer("codex", "codex", CX_80);
    fs::remove_file(world.io.join("process.after")).expect("failed second process snapshot");
    unproven(&world.against(), &plain);
    world.prove_capture_read();
    assert_eq!(
        fs::read_to_string(world.io.join("process.reads")).expect("process reads"),
        "before\nafter\n"
    );
}

#[test]
fn a_foreign_harness_stays_outside_the_pane_only_with_complete_lineage() {
    let world = World::new("foreign-process");
    let plain = world.plain();
    for phase in ["before", "after"] {
        world.write(
            &format!("process.{phase}"),
            "901 1 sh\n902 901 codex\n700 1 claude\n",
        );
    }
    proven(&world.against(), SEAT, "gpt-6.2-sol", "OpenAI");
    world.write("process.after", "901 1 sh\n902 901 codex\n700 699 claude\n");
    unproven(&world.against(), &plain);
}

#[test]
fn a_dead_unstamped_or_duplicated_producer_slot_is_unproven() {
    let world = World::new("panes");
    let plain = world.plain();
    let valid = "%17 | main | maker | 901 |  |  | codex\n";
    for bad in [
        "%17 | main | anyone | 901 |  |  | codex\n",
        "%17 | worker.0 | maker | 901 |  |  | codex\n",
        "%17 | main | maker |  |  |  | codex\n",
        "%17 | main | maker | 901 |  |  | codex\n%18 | main | someone | 902 |  |  | codex\n",
    ] {
        world.write("panes.before", bad);
        unproven(&world.against(), &plain);
    }
    world.write("panes.before", valid);
    world.write("dead.before", "1\n");
    unproven(&world.against(), &plain);
}

#[test]
fn a_changed_pane_id_pid_foreground_dead_flag_or_server_cancels_the_proof() {
    for (file, changed) in [
        ("panes.after", "%18 | main | maker | 901 |  |  | codex\n"),
        ("panes.after", "%17 | main | maker | 902 |  |  | codex\n"),
        ("panes.after", "%17 | main | maker | 901 |  |  | sh\n"),
        ("panes.after", "%17 | main | another | 901 |  |  | codex\n"),
        (
            "panes.after",
            "%17 | worker.0 | maker | 901 |  |  | codex\n",
        ),
        ("dead.after", "1\n"),
        ("server.after", "202 | 1700000000\n"),
        ("server.after", "201 | 1700000001\n"),
    ] {
        let world = World::new("bracket");
        let plain = world.plain();
        world.write(file, changed);
        unproven(&world.against(), &plain);
        world.prove_capture_read();
    }
}

#[test]
fn a_changed_session_or_launch_record_cancels_the_proof() {
    for (old, new) in [
        ("session=target", "session=other"),
        (SID, OTHER_SID),
        ("launch_id.main=prior-launch", "launch_id.main=other-launch"),
        ("profile.main=other", "profile.main=claimed"),
        ("agent_bin.main=codex", "agent_bin.main=claude"),
        ("seat.main=maker", "seat.main=other"),
    ] {
        let world = World::new("meta");
        let plain = world.plain();
        world.write("replace-meta", &world.meta_for("codex").replace(old, new));
        unproven(&world.against(), &plain);
        world.prove_capture_read();
    }

    // Both endpoints can return identical pane and server observations. Only
    // the positive selector changes between the initial and final meta reads.
    let world = World::new("other-socket");
    let plain = world.plain();
    let after = world
        .meta_for("codex")
        .replace("/socket\n", "/other-socket\n");
    world.write("replace-meta", &after);
    unproven(&world.against(), &plain);
    world.prove_capture_read();
}

#[test]
fn a_missing_empty_or_repeated_launch_id_refuses_and_watchdog_chatter_does_not() {
    let world = World::new("launch");
    let plain = world.plain();
    for launch in [
        "",
        "launch_id.main=\n",
        "launch_id.main=one\nlaunch_id.main=two\n",
    ] {
        fs::write(
            &world.meta,
            world
                .meta_for("codex")
                .replace("launch_id.main=prior-launch\n", launch),
        )
        .expect("changed launch row");
        unproven(&world.against(), &plain);
    }
    fs::write(&world.meta, world.meta_for("codex")).expect("restored meta");
    world.write(
        "replace-meta",
        &world.meta_for("codex").replace(
            "observed_model.main=gpt-6.1-sol",
            "observed_model.main=gpt-6-astra",
        ),
    );
    world.write(
        "panes.after",
        "%17 | main | maker | 901 | idle:1:0:0:2 |  | codex\n",
    );
    proven(&world.against(), SEAT, "gpt-6.2-sol", "OpenAI");
}

#[test]
fn missing_session_missing_or_ambiguous_seat_and_incompatible_flags_are_command_errors() {
    let world = World::new("missing");
    for (args, code) in [
        (&["--against", SEAT][..], 2),
        (&["--session", SESSION, "--against"][..], 2),
        (&["--session", SESSION, "--against", "nope"][..], 1),
    ] {
        world.query(args).refused(code);
        world.no_live_reads();
    }
    let conflict = world.query(&["--session", SESSION, "--against", SEAT, "--pair", "build"]);
    assert!(
        conflict.err.lines().any(|line| {
            !line.starts_with("usage:") && line.contains("--against") && line.contains("--pair")
        }),
        "{}",
        conflict.err
    );
    conflict.refused(2);
    world.no_live_reads();
    let double = format!(
        "{}seat.worker.0={SEAT}\nprofile.worker.0=other\nagent_bin.worker.0=codex\nlaunch_id.worker.0=second\n",
        world.meta_for("codex")
    );
    fs::write(&world.meta, double).expect("ambiguous roster");
    world
        .query(&["--session", SESSION, "--against", SEAT])
        .refused(1);
    world.no_live_reads();
}

#[test]
fn ordinary_advice_preserves_its_header_and_never_asks_for_live_proof() {
    let world = World::new("plain");
    let report = world.plain();
    assert_eq!(
        candidate_names(&report),
        [
            "other",
            "different-labs",
            "unknown",
            "router",
            "unreadable",
            "disagree-declared",
            "both",
            "claimed",
            "declared",
            "disagree-claim",
        ],
    );
    assert!(!report.contains("Rule 11: "), "{report}");
    world.no_live_reads();
}

#[test]
fn proving_a_producer_leaves_state_and_the_normal_report_unchanged() {
    let world = World::new("readonly");
    let state = || {
        ["state", "home", "origin"]
            .into_iter()
            .flat_map(|part| snapshot(&world.root.join(part)))
            .collect::<Vec<_>>()
    };
    let before = state();
    let plain = world.plain();
    proven(&world.against(), SEAT, "gpt-6.2-sol", "OpenAI");
    assert_eq!(state(), before);
    assert_eq!(world.plain(), plain);
}

#[test]
fn the_proved_callers_own_seat_can_be_the_producer_on_real_tmux() {
    let rig = super::seat_relaunch::Rig::new("pa-caller");
    let config = rig.scratch.join("config");
    let meta = rig.dir.join("meta");
    fs::write(&config, CONFIG).expect("recorded config");
    let text = format!(
        "{}session_id={SID}\nseat.worker.0={SEAT}\nprofile.worker.0=other\n\
         agent_bin.worker.0=codex\nlaunch_id.worker.0=live-launch\n",
        fs::read_to_string(&meta).expect("fixture meta"),
    );
    fs::write(&meta, text).expect("producer roster");
    let frame = rig.scratch.join("against-frame");
    let codex = rig.scratch.join("tools/codex");
    let draw = rig.scratch.join("against-draw");
    let start_frame = rig.scratch.join("against-start-frame");
    fs::write(&frame, CX_44).expect("captured frame");
    executable(
        &draw,
        &format!(
            "#!/bin/sh\nwhile [ ! -f '{}' ]; do sleep 0.05; done\n\
             set -m\n/bin/cat '{}'\n'{}' -e 'sleep 120'\nexit $?\n",
            start_frame.display(),
            frame.display(),
            codex.display()
        ),
    );
    let pane = rig.new_pane_running("worker.0", SEAT, &format!("/bin/sh '{}'", draw.display()));
    fs::write(&start_frame, "").expect("release the shell after the rig observes it");
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let (live, foreground) = rig.tmux(&[
            "display-message",
            "-p",
            "-t",
            &pane,
            "#{pane_current_command}",
        ]);
        let (read, capture) = rig.tmux(&["capture-pane", "-p", "-J", "-t", &pane]);
        if live
            && foreground.trim() == "codex"
            && read
            && capture.contains("← for agents")
            && rig.tool_pid(&pane, "codex").is_some()
        {
            break;
        }
        assert!(
            Instant::now() < until,
            "fixture foreground: {foreground}, frame: {capture}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let before = fs::read(&meta).expect("initial meta");
    let (code, report, err) =
        rig.run_top(&pane, &["profiles", "--for", "build", "--against", SEAT]);
    assert_eq!(code, Some(0), "{err}");
    assert!(err.is_empty(), "{err}");
    same_header(&report, &rig.session);
    proven(&report, SEAT, "gpt-6.2-sol", "OpenAI");
    assert_eq!(fs::read(&meta).expect("retained meta"), before);
}
