//! Frozen firstrun acceptance (spec v1, base b78dba58):
//! 1. Unrecognised pane dialogs/questions bound and sanitise the visible
//!    question (<= 160 chars, controls/escapes removed, marked as pane text
//!    and data) in the spawn refusal, the undelivered failure record, and
//!    the later `brief-gave-up` event.
//! 2. Claude Code's "Turn on cloud memory for local sessions?" dialog is
//!    recognised as a named dialog with its own name and tells the human to
//!    answer it once in that pane (reconstructed 80x24 fixture).
//! 3. `ae` never answers that dialog itself.
//! 4. Recognised dialogs keep their current text; busy or unreadable panes
//!    without a question keep today's unready reason.
//! 5. `ae list` or `ae brief` shows the pending brief's named/quoted blocker
//!    without breaking existing formats or `--json`.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance fixtures own private filesystem, environment and tmux state"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use ae::events::Event;
use ae::time::Timestamp;

use super::{
    OPENCODE_HIGHLIGHTS_HOME, OPENCODE_IDLE_HOME, OPENCODE_MODAL_TASK, Rig, opencode_startup_rig,
    tmux_present, wait_for_path,
};

const CLOUD_MEMORY_FRAME: &str =
    include_str!("../fixtures/claude-cloud-memory/claude-cloud-memory-80x24.txt");

/// The consent has 26 rows, so a pane of 23 rows shows its title only in the history.
const CONSENT: &str = include_str!("../fixtures/claude-bypass-consent/consent-40x23-2.1.358.txt");

const FAKE_CLAUDE_DIALOG: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h";
my $border = "\xe2\x94\x80" x 400;
my $ornament = "\xe2\x9d\xaf";
my $nbsp = "\xc2\xa0";
open(my $log, '>>', "__LAUNCHED__") or die; print $log join(" ", @ARGV), "\n"; close($log);
sub draw_ready {
    my ($content) = @_;
    $content =~ s/[\r\n]/ /g;
    print "\e[H\e[2J";
    print "fake claude transcript\r\n";
    print "\e[1m$ornament\e[0m$nbsp$content\r\n";
    print "$border\r\n";
    print "  fake-model  ~/x\r\n";
}
sub draw_start {
    open(my $frame, '<:raw', "__START_FRAME__") or die;
    local $/;
    my $screen = <$frame>;
    close($frame);
    $screen =~ s/\r?\n\z//;
    $screen =~ s/\r?\n/\r\n/g;
    print "\e[H\e[2J", $screen;
}
sub mark {
    my ($path) = @_;
    open(my $fh, '>', $path) or die;
    close($fh);
}
draw_start();
mark("__DRAWN__");
my $switched = (-e "__READY_ON_START__") ? 1 : 0;
my $buf = "";
my $pasting = 0;
my $ch;
while (1) {
    if (!$switched && -e "__SWITCH__") {
        draw_ready("");
        mark("__SWITCHED__");
        $switched = 1;
    }
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    next unless select($ready, undef, undef, 0.05) > 0;
    last unless sysread(STDIN, $ch, 1);
    open(my $wf, '>>', "__WIRE__") or die;
    binmode($wf);
    print $wf $ch;
    close($wf);
    next unless $switched;
    $buf .= $ch;
    if ($buf =~ s/\e\[200~\z//) { $pasting = 1; next; }
    if ($buf =~ s/\e\[201~\z//) { $pasting = 0; draw_ready($buf); next; }
    if ($pasting && $ch eq "\r") { chop($buf); $buf .= "\n"; next; }
    if (!$pasting && ($ch eq "\r" || $ch eq "\n")) {
        $buf =~ s/[\r\n]\z//;
        open(my $fh, '>>', "__RECEIVED__") or die;
        binmode($fh);
        print $fh $buf;
        close($fh);
        $buf = "";
        draw_ready("");
        next;
    }
    draw_ready($buf) unless $pasting;
}
"#;

const CAPTURE_ESCAPE_TMUX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $tmux = $ENV{FIRSTRUN_REAL_TMUX} // die "missing FIRSTRUN_REAL_TMUX";
my $skip_pane = $ENV{FIRSTRUN_MAIN_PANE} // "";
my $payload = $ENV{FIRSTRUN_ESCAPE_FRAME} // die "missing FIRSTRUN_ESCAPE_FRAME";
my $i = 0;
while ($i < @ARGV && $ARGV[$i] =~ /^-/) {
    $i += ($ARGV[$i] =~ /^-[SLf]$/) ? 2 : 1;
}
my $cmd = $ARGV[$i] // '';
if ($cmd eq 'capture-pane') {
    my $target = '';
    for (my $j = $i + 1; $j < @ARGV; $j++) {
        if ($ARGV[$j] eq '-t' && $j + 1 < @ARGV) {
            $target = $ARGV[$j + 1];
            last;
        }
    }
    if ($target ne '' && $target ne $skip_pane) {
        print $payload;
        exit 0;
    }
}
exec {$tmux} $tmux, @ARGV;
"#;

/// The real tmux, but it cannot read the history of a pane.
const NO_HISTORY_TMUX: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $tmux = $ENV{FIRSTRUN_REAL_TMUX} // die "missing FIRSTRUN_REAL_TMUX";
my ($at) = grep { $ARGV[$_] eq 'capture-pane' } 0 .. $#ARGV;
exit 1 if defined($at) && grep { $_ eq '-S' } @ARGV[$at .. $#ARGV];
exec {$tmux} $tmux, @ARGV;
"#;

struct ClaudeDialogControl {
    drawn: PathBuf,
    ready_on_start: PathBuf,
    switch: PathBuf,
    switched: PathBuf,
    wire: PathBuf,
}

fn install_claude_dialog_fake(rig: &Rig, frame: &str) -> ClaudeDialogControl {
    let start_frame = rig.scratch.join("cl-start-frame");
    let ctrl = ClaudeDialogControl {
        drawn: rig.scratch.join("cl-drawn"),
        ready_on_start: rig.scratch.join("cl-ready-on-start"),
        switch: rig.scratch.join("cl-switch"),
        switched: rig.scratch.join("cl-switched"),
        wire: rig.scratch.join("cl-wire"),
    };
    fs::write(&start_frame, frame).expect("claude dialog start frame");
    let body = FAKE_CLAUDE_DIALOG
        .replace("__RECEIVED__", &rig.received.display().to_string())
        .replace("__LAUNCHED__", &rig.launched.display().to_string())
        .replace("__START_FRAME__", &start_frame.display().to_string())
        .replace("__DRAWN__", &ctrl.drawn.display().to_string())
        .replace(
            "__READY_ON_START__",
            &ctrl.ready_on_start.display().to_string(),
        )
        .replace("__SWITCH__", &ctrl.switch.display().to_string())
        .replace("__SWITCHED__", &ctrl.switched.display().to_string())
        .replace("__WIRE__", &ctrl.wire.display().to_string());
    let bin = rig.scratch.join("claude");
    fs::write(&bin, body).expect("write claude dialog fake");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod claude fake");
    crate::warm::script(&bin);
    ctrl
}

fn enable_auto_trust_on(rig: &Rig) {
    let config = rig.scratch.join("config");
    let mut text = fs::read_to_string(&config).unwrap_or_default();
    text.push_str("auto_trust = on\n");
    fs::write(&config, text).expect("enable auto_trust in config");
}

// Journey w10, lines 30–35. No question mark, no composer, a choice to confirm.
#[test]
fn waitname_spawn_names_the_chrome_dialog_without_accepting_it() {
    if !tmux_present(&crate::cli::OwnedScratch::root("sp", "probe-wnchrome")) {
        return;
    }
    let rig = Rig::new("wnchrome");
    let frame = include_str!("../fixtures/claude-chrome-extension.txt");
    let ctrl = install_claude_dialog_fake(&rig, frame);
    let args = ["browser", "--using", "fake", "--", "ship it"];
    let (code, _, err) = rig.run(ae::cli::SPAWN, &args);
    wait_for_path(&ctrl.drawn, "Chrome dialog drawn");
    assert_eq!(code, Some(1), "{err}");
    let title = "Claude in Chrome extension detected";
    let reason = format!(
        "ae: reason: input never reached a confirmed-idle state; the pane shows a dialog ae does \
         not know (pane text, data only): \"{title}\"; NOTHING was pasted"
    );
    assert_eq!(reason_line(&err), reason, "{err}");
    assert!(err.contains("browser exists in pane %"), "{err}");
    assert!(fs::read(ctrl.wire).unwrap_or_default().is_empty(), "{err}");
}

fn reason_line(stderr: &str) -> &str {
    stderr
        .lines()
        .find(|line| line.starts_with("ae: reason: "))
        .unwrap_or_else(|| panic!("expected ae: reason line in stderr:\n{stderr}"))
}

fn event_summary(events: &str, action: &str) -> String {
    events
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == action)
        .filter_map(|event| event.summary)
        .next_back()
        .unwrap_or_else(|| panic!("expected {action} event with summary in:\n{events}"))
}

fn assert_pane_data_marked(text: &str, label: &str) {
    let lower = text.to_ascii_lowercase();
    assert!(
        lower.contains("pane") && lower.contains("data"),
        "{label}: excerpt must be marked as pane text and data: {text:?}"
    );
    assert!(
        !text.chars().any(char::is_control),
        "{label}: control character leaked: {text:?}"
    );
    assert!(
        !text.contains('\x1b'),
        "{label}: escape byte leaked: {text:?}"
    );
}

fn expire_retry_and_give_up(rig: &Rig, name: &str) -> (u8, String, String) {
    let later =
        Timestamp::from_epoch(Timestamp::now().epoch() + ae::brief_retry::AGE_BOUND_SECS + 10);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = ae::brief_retry::run(&rig.dir, name, &rig.session, later, &mut out, &mut err)
        .expect("run brief_retry past expiry");
    (
        code,
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    )
}

fn run_ae(rig: &Rig, args: &[&str]) -> (Option<i32>, String, String) {
    let out = crate::cli::ae()
        .env("AE_HOME", &rig.scratch)
        .env("HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args(args)
        .output()
        .expect("run ae command");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn assert_blocker_across_lifecycle(rig: &Rig, name: &str, stderr: &str, question: &str) {
    let reason = reason_line(stderr);
    assert!(
        reason.contains(question),
        "refusal misses question: {reason}"
    );
    assert_pane_data_marked(reason, "spawn refusal");

    let events = rig.events();
    let failed = event_summary(&events, "spawn-failed");
    assert!(
        failed.contains(question),
        "spawn-failed misses question: {failed}"
    );
    assert_pane_data_marked(&failed, "spawn-failed");

    assert!(
        ae::brief_retry::read(&rig.dir, "spawned.0").is_some_and(|res| res.is_ok()),
        "retry record must exist for {name}"
    );

    let (retry_code, _, retry_err) = expire_retry_and_give_up(rig, name);
    assert_eq!(retry_code, 1, "give-up exits 1: {retry_err}");
    let gave_up = event_summary(&rig.events(), ae::brief_retry::GAVE_UP_ACTION);
    assert!(
        gave_up.contains(question),
        "brief-gave-up misses question: {gave_up}"
    );
    assert_pane_data_marked(&gave_up, "brief-gave-up");
}

#[test]
fn firstrun_unrecognised_opencode_question_marks_pane_text_as_data_and_persists_to_give_up() {
    let rig = opencode_startup_rig("froc");
    let control = rig.enable_opencode_profile();
    let question = "Enable automatic workspace indexing?";
    let frame = format!("Release notes v2.5\n\n{question}\n\n1. Yes\n2. No\n");
    fs::write(&control.start_frame, frame).expect("write unrecognised opencode frame");

    let (code, stdout, stderr) = rig.run(
        ae::cli::SPAWN,
        &["ocask", "--using", "ocfake", "--", OPENCODE_MODAL_TASK],
    );
    wait_for_path(&control.composed, "fake opencode drew unrecognised dialog");
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("SPAWN INCOMPLETE"), "{stderr}");
    assert!(
        fs::read(&control.received).unwrap_or_default().is_empty(),
        "nothing may be pasted into an unrecognised dialog"
    );
    assert_blocker_across_lifecycle(&rig, "ocask", &stderr, question);
}

#[test]
fn firstrun_unrecognised_claude_question_marks_pane_text_as_data_and_persists_to_give_up() {
    let rig = opencode_startup_rig("frcl");
    let question = "Enable experimental tool sandboxing?";
    let frame = format!("Experimental setup\n\n{question}\n\n❯ Yes\n  No\n");
    let ctrl = install_claude_dialog_fake(&rig, &frame);

    let (code, stdout, stderr) = rig.run(
        ae::cli::SPAWN,
        &["clask", "--using", "fake", "--", "implement feature"],
    );
    wait_for_path(&ctrl.drawn, "fake claude drew unrecognised dialog");
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("SPAWN INCOMPLETE"), "{stderr}");
    assert!(
        fs::read(&ctrl.wire).unwrap_or_default().is_empty(),
        "no keys may be sent to an unrecognised dialog"
    );
    assert_blocker_across_lifecycle(&rig, "clask", &stderr, question);
}

/// A seat that asks for the consent in a pane as small as that of a phone, with `auto_trust = on`.
fn consent_rig(tag: &str) -> (Rig, ClaudeDialogControl) {
    let rig = Rig::new_sized(tag, "40", "23");
    let size = ["set-option", "-t", &rig.session, "default-size", "40x23"];
    assert!(rig.tmux(&size).0, "setup: the size of a new window");
    enable_auto_trust_on(&rig);
    let ctrl = install_claude_dialog_fake(&rig, CONSENT);
    (rig, ctrl)
}

/// stockclaude: Claude asks for this consent at its first start in the Bypass Permissions mode, and
/// the brief cannot arrive. Spawn and the retry tell the person why. ae never answers it.
#[test]
fn anyclaude_spawn_and_the_retry_of_its_brief_name_the_consent() {
    const NAMED: &str = "Bypass Permissions consent is open in the pane now; answer it once in that pane (ae never answers it)";
    if !tmux_present(&crate::cli::OwnedScratch::root("sp", "probe-frcon")) {
        return;
    }
    let (rig, ctrl) = consent_rig("frcon");
    let args = ["asked", "--using", "fake", "--", "ship it"];
    let (code, _, stderr) = rig.run(ae::cli::SPAWN, &args);
    wait_for_path(&ctrl.drawn, "fake claude drew the consent");
    assert_eq!(code, Some(1), "{stderr}");
    let reason = format!(
        "ae: reason: input never reached a confirmed-idle state; {NAMED}; NOTHING was pasted"
    );
    assert_eq!(reason_line(&stderr), reason, "{stderr}");
    let failed = event_summary(&rig.events(), "spawn-failed");
    assert!(failed.contains(NAMED), "spawn-failed: {failed}");
    let (code, _, said) = expire_retry_and_give_up(&rig, "asked");
    assert_eq!(code, 1, "{said}");
    let gave_up = event_summary(&rig.events(), ae::brief_retry::GAVE_UP_ACTION);
    assert!(gave_up.contains(NAMED), "brief-gave-up: {gave_up}");
    let wire = fs::read(&ctrl.wire).unwrap_or_default();
    assert!(wire.is_empty(), "ae pressed a key: {wire:?}");
}

/// CONTROL: the screen of that pane shows the answers and the hint, but not the question. When ae
/// cannot read the history, it proves nothing and names nothing.
#[test]
fn anyclaude_a_consent_without_its_title_keeps_the_old_reason() {
    if !tmux_present(&crate::cli::OwnedScratch::root("sp", "probe-frhis")) {
        return;
    }
    let (rig, ctrl) = consent_rig("frhis");
    let inherited = std::env::var_os("PATH").expect("fixture PATH");
    let real = std::env::split_paths(&inherited)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("real tmux");
    let shims = rig.scratch.join("no-history-bin");
    fs::create_dir_all(&shims).expect("shim dir");
    let shim = shims.join("tmux");
    fs::write(&shim, NO_HISTORY_TMUX).expect("write the shim");
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("chmod shim");
    crate::warm::script(&shim);
    let dirs = std::iter::once(shims).chain(std::env::split_paths(&inherited));
    let path = std::env::join_paths(dirs).expect("join PATH");
    let (code, _, stderr) = rig.run_with_env(
        ae::cli::SPAWN,
        &["hidden", "--using", "fake", "--", "ship it"],
        &[
            ("PATH", &path.to_string_lossy()),
            ("FIRSTRUN_REAL_TMUX", &real.display().to_string()),
        ],
    );
    wait_for_path(&ctrl.drawn, "fake claude drew the consent");
    assert_eq!(code, Some(1), "{stderr}");
    let bare =
        "ae: reason: input never reached a confirmed-idle state (busy, modal, or unreadable)";
    assert_eq!(reason_line(&stderr), bare, "{stderr}");
}

#[test]
fn firstrun_unrecognised_question_excerpt_is_bounded_to_160_chars() {
    if !tmux_present(&crate::cli::OwnedScratch::root("sp", "probe-frbnd")) {
        return;
    }
    let rig = Rig::new("frbnd");
    let long_question = format!("Allow_plugin_{}_end?", "x".repeat(220));
    let frame = format!("Workspace prompt\n\n{long_question}\n\n❯ Yes\n  No\n");
    let ctrl = install_claude_dialog_fake(&rig, &frame);

    let (code, _, stderr) = rig.run(
        ae::cli::SPAWN,
        &["longq", "--using", "fake", "--", "build widget"],
    );
    wait_for_path(&ctrl.drawn, "fake claude drew long question");
    assert_eq!(code, Some(1), "{stderr}");

    let reason = reason_line(&stderr);
    let failed = event_summary(&rig.events(), "spawn-failed");
    let (retry_code, _, retry_err) = expire_retry_and_give_up(&rig, "longq");
    assert_eq!(retry_code, 1, "{retry_err}");
    let gave_up = event_summary(&rig.events(), ae::brief_retry::GAVE_UP_ACTION);

    for (label, text) in [
        ("refusal", reason),
        ("spawn-failed", failed.as_str()),
        ("brief-gave-up", gave_up.as_str()),
    ] {
        let x_count = text.matches('x').count();
        assert!(
            x_count > 0 && x_count <= 160,
            "{label}: excerpt must be present and bounded to <= 160 chars (x_count={x_count}): {text}"
        );
        assert_pane_data_marked(text, label);
    }
}

#[test]
fn firstrun_unrecognised_question_strips_escapes_and_control_characters() {
    if !tmux_present(&crate::cli::OwnedScratch::root("sp", "probe-fresc")) {
        return;
    }
    let rig = Rig::new("fresc");
    let ctrl = install_claude_dialog_fake(&rig, "Allow custom hook?\n");
    let inherited = std::env::var_os("PATH").expect("fixture PATH");
    let real_tmux = std::env::split_paths(&inherited)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("real tmux");
    let shim_dir = rig.scratch.join("esc-tmux-bin");
    fs::create_dir_all(&shim_dir).expect("shim dir");
    let shim = shim_dir.join("tmux");
    fs::write(&shim, CAPTURE_ESCAPE_TMUX).expect("write escape shim");
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("chmod shim");
    crate::warm::script(&shim);
    let path =
        std::env::join_paths(std::iter::once(shim_dir).chain(std::env::split_paths(&inherited)))
            .expect("join PATH");
    let path_str = path.to_string_lossy().into_owned();
    let real_str = real_tmux.display().to_string();
    let raw_payload = "\x1b[31mAllow \tcustom\x07 hook?\x1b[0m\r\n";

    let (code, _, stderr) = rig.run_with_env(
        ae::cli::SPAWN,
        &["escq", "--using", "fake", "--", "build widget"],
        &[
            ("PATH", &path_str),
            ("FIRSTRUN_REAL_TMUX", &real_str),
            ("FIRSTRUN_MAIN_PANE", &rig.main_pane),
            ("FIRSTRUN_ESCAPE_FRAME", raw_payload),
        ],
    );
    wait_for_path(&ctrl.drawn, "fake claude started");
    assert_eq!(code, Some(1), "{stderr}");

    let reason = reason_line(&stderr);
    let failed = event_summary(&rig.events(), "spawn-failed");
    let (retry_code, _, retry_err) = expire_retry_and_give_up(&rig, "escq");
    assert_eq!(retry_code, 1, "{retry_err}");
    let gave_up = event_summary(&rig.events(), ae::brief_retry::GAVE_UP_ACTION);
    for (label, text) in [
        ("refusal", reason),
        ("spawn-failed", failed.as_str()),
        ("brief-gave-up", gave_up.as_str()),
    ] {
        assert!(
            text.contains("Allow") && text.contains("custom") && text.contains("hook?"),
            "{label}: sanitised question words missing: {text:?}"
        );
        assert!(
            !text.contains("[31m") && !text.contains("[0m"),
            "{label}: CSI escape tail leaked: {text:?}"
        );
        assert_pane_data_marked(text, label);
    }
}

#[test]
fn firstrun_claude_cloud_memory_is_named_tells_human_to_answer_once_and_never_auto_answers() {
    let rig = opencode_startup_rig("clmem");
    enable_auto_trust_on(&rig);
    let ctrl = install_claude_dialog_fake(&rig, CLOUD_MEMORY_FRAME);

    if let Some(prompt) = ae::watchdog::human_prompt_class(CLOUD_MEMORY_FRAME, "claude") {
        assert_eq!(
            prompt.trust, None,
            "cloud memory must never have trust answer"
        );
        assert!(!prompt.dismiss, "cloud memory must never auto-dismiss");
    }

    let (code, stdout, stderr) = rig.run(
        ae::cli::SPAWN,
        &["memseat", "--using", "fake", "--", "ship it"],
    );
    wait_for_path(&ctrl.drawn, "fake claude drew cloud memory dialog");
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("SPAWN INCOMPLETE"), "{stderr}");
    assert!(
        fs::read(&ctrl.wire).unwrap_or_default().is_empty(),
        "ae must never send keys to cloud-memory dialog even with auto_trust on"
    );

    let lower_err = stderr.to_ascii_lowercase();
    assert!(
        lower_err.contains("cloud") && lower_err.contains("memory"),
        "refusal must name cloud memory dialog: {stderr}"
    );
    assert!(
        lower_err.contains("answer") && lower_err.contains("once") && lower_err.contains("pane"),
        "message must tell human to answer it once in that pane: {stderr}"
    );
    assert!(
        !stderr.contains("(busy, modal, or unreadable)"),
        "named dialog must not fall back to generic unready reason: {stderr}"
    );

    let failed = event_summary(&rig.events(), "spawn-failed").to_ascii_lowercase();
    assert!(
        failed.contains("cloud") && failed.contains("memory"),
        "spawn-failed must name cloud memory dialog: {failed}"
    );

    let (retry_code, _, retry_err) = expire_retry_and_give_up(&rig, "memseat");
    assert_eq!(retry_code, 1, "{retry_err}");
    let gave_up =
        event_summary(&rig.events(), ae::brief_retry::GAVE_UP_ACTION).to_ascii_lowercase();
    assert!(
        gave_up.contains("cloud") && gave_up.contains("memory"),
        "brief-gave-up must name cloud memory dialog: {gave_up}"
    );
}

#[test]
fn firstrun_busy_claude_without_question_keeps_existing_unready_reason() {
    if !tmux_present(&crate::cli::OwnedScratch::root("sp", "probe-frbusy")) {
        return;
    }
    let rig = Rig::new("frbusy");
    rig.make_claude_input_busy();

    let (code, _, stderr) = rig.run(
        ae::cli::SPAWN,
        &["busyseat", "--using", "fake", "--", "build widget"],
    );
    assert_eq!(code, Some(1), "{stderr}");
    let reason = reason_line(&stderr);
    assert_eq!(
        reason,
        "ae: reason: input never reached a confirmed-idle state (busy, modal, or unreadable)"
    );
    let failed = event_summary(&rig.events(), "spawn-failed");
    assert_eq!(
        failed,
        "brief not delivered: input never reached a confirmed-idle state (busy, modal, or unreadable)"
    );
}

#[test]
fn firstrun_unmodelled_boot_without_question_keeps_existing_unready_reason() {
    let rig = opencode_startup_rig("frboot");
    let control = rig.enable_opencode_profile();
    fs::write(&control.start_frame, "opencode is starting\n").expect("write boot frame");

    let (code, _, stderr) = rig.run(
        ae::cli::SPAWN,
        &["ocboot", "--using", "ocfake", "--", OPENCODE_MODAL_TASK],
    );
    wait_for_path(&control.composed, "fake opencode drew boot frame");
    let (pane, _, _) = rig
        .panes()
        .into_iter()
        .find(|(_, _, name)| name == "ocboot")
        .expect("spawned seat");
    let step = format!("ae: look at pane {pane}: ae cannot tell what it shows");
    assert!(stderr.lines().any(|row| row == step), "{stderr}");
    assert_eq!(code, Some(1), "{stderr}");
    let reason = reason_line(&stderr);
    assert_eq!(
        reason,
        "ae: reason: input never reached a confirmed-idle state (busy, modal, or unreadable)"
    );
}

#[test]
fn firstrun_recognised_opencode_highlights_keeps_existing_reason() {
    let rig = opencode_startup_rig("frkeep");
    let control = rig.enable_opencode_profile();
    fs::write(&control.start_frame, OPENCODE_HIGHLIGHTS_HOME).expect("highlights frame");
    fs::write(&control.next_frame, OPENCODE_IDLE_HOME).expect("idle frame");

    let (code, _, stderr) = rig.run(
        ae::cli::SPAWN,
        &["ockeep", "--using", "ocfake", "--", OPENCODE_MODAL_TASK],
    );
    wait_for_path(&control.composed, "fake opencode drew highlights");
    assert_eq!(code, Some(1), "{stderr}");
    let reason = reason_line(&stderr);
    assert_eq!(
        reason,
        "ae: reason: input never reached a confirmed-idle state; OpenCode's \"What's new\" release-highlights dialog is open in the pane now; NOTHING was pasted"
    );
}

#[test]
fn firstrun_ready_claude_with_quoted_cloud_memory_question_receives_brief() {
    if !tmux_present(&crate::cli::OwnedScratch::root("sp", "probe-frquot")) {
        return;
    }
    let rig = Rig::new("frquot");
    let ready_with_quote = format!(
        "transcript echo: Turn on cloud memory for local sessions?\n\x1b[1m❯\x1b[0m\u{a0}\n{}\n  fake-model  ~/x\n",
        "─".repeat(80)
    );
    let ctrl = install_claude_dialog_fake(&rig, &ready_with_quote);
    fs::write(&ctrl.ready_on_start, "").expect("ready on start with quoted transcript");

    let (code, stdout, stderr) = rig.run(
        ae::cli::SPAWN,
        &["clquote", "--using", "fake", "--", "build quoted"],
    );
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.submitted().contains("build quoted"),
        "ready composer must receive brief even when transcript quotes dialog"
    );
}

#[test]
fn firstrun_list_or_brief_shows_pending_cloud_memory_blocker_without_json_change() {
    let rig = opencode_startup_rig("frlmem");
    let ctrl = install_claude_dialog_fake(&rig, CLOUD_MEMORY_FRAME);

    let (code, _, stderr) = rig.run(
        ae::cli::SPAWN,
        &["mempend", "--using", "fake", "--", "pending task"],
    );
    wait_for_path(&ctrl.drawn, "fake claude drew cloud memory");
    assert_eq!(code, Some(1), "{stderr}");

    let (l_code, list_out, l_err) = run_ae(&rig, &["list"]);
    assert_eq!(l_code, Some(0), "ae list stderr: {l_err}");
    let (b_code, brief_out, b_err) = run_ae(&rig, &["brief", &rig.session]);
    assert_eq!(b_code, Some(0), "ae brief stderr: {b_err}");
    let (j_code, json_out, j_err) = run_ae(&rig, &["list", "--json"]);
    assert_eq!(j_code, Some(0), "ae list --json stderr: {j_err}");
    assert!(
        ae::json::parse(&json_out).is_ok(),
        "ae list --json must remain valid JSON: {json_out}"
    );

    let list_lower = list_out.to_ascii_lowercase();
    let brief_lower = brief_out.to_ascii_lowercase();
    let shown = (list_lower.contains("cloud") && list_lower.contains("memory"))
        || (brief_lower.contains("cloud") && brief_lower.contains("memory"));
    assert!(
        shown,
        "ae list or ae brief must show pending cloud-memory blocker:\nLIST:\n{list_out}\nBRIEF:\n{brief_out}"
    );
}

#[test]
fn firstrun_list_or_brief_shows_pending_quoted_question_and_clears_after_delivery() {
    let rig = opencode_startup_rig("frlask");
    let question = "Enable workspace plugin sync?";
    let frame = format!("Plugin setup\n\n{question}\n\n❯ Yes\n  No\n");
    let ctrl = install_claude_dialog_fake(&rig, &frame);

    let (code, _, stderr) = rig.run(
        ae::cli::SPAWN,
        &["askpend", "--using", "fake", "--", "pending task"],
    );
    wait_for_path(&ctrl.drawn, "fake claude drew plugin question");
    assert_eq!(code, Some(1), "{stderr}");

    let (l_code, list_out, l_err) = run_ae(&rig, &["list"]);
    assert_eq!(l_code, Some(0), "ae list stderr: {l_err}");
    let (b_code, brief_out, b_err) = run_ae(&rig, &["brief", &rig.session]);
    assert_eq!(b_code, Some(0), "ae brief stderr: {b_err}");

    let in_list = list_out.contains(question);
    let in_brief = brief_out.contains(question);
    assert!(
        in_list || in_brief,
        "ae list or ae brief must show pending quoted blocker:\nLIST:\n{list_out}\nBRIEF:\n{brief_out}"
    );
    if in_list {
        let line = list_out
            .lines()
            .find(|line| line.contains(question))
            .unwrap_or_default();
        assert_pane_data_marked(line, "ae list pending blocker");
    }
    if in_brief {
        let line = brief_out
            .lines()
            .find(|line| line.contains(question))
            .unwrap_or_default();
        assert_pane_data_marked(line, "ae brief pending blocker");
    }

    fs::write(&ctrl.switch, "").expect("switch claude fake to ready composer");
    wait_for_path(&ctrl.switched, "claude fake switched to ready composer");
    std::thread::sleep(Duration::from_millis(150));
    let (r_code, _, r_err) = rig.run_with_env(
        ae::cli::SEND,
        &["askpend", ""],
        &[("_AE_EVENT_ACTION", ae::brief_retry::RETRY_ACTION)],
    );
    assert_eq!(r_code, Some(0), "retry delivery failed: {r_err}");
    assert!(rig.submitted().contains("pending task"));

    let (_, list_after, _) = run_ae(&rig, &["list"]);
    let (_, brief_after, _) = run_ae(&rig, &["brief", &rig.session]);
    assert!(
        !list_after.contains(question) && !brief_after.contains(question),
        "pending blocker must clear after delivery:\nLIST:\n{list_after}\nBRIEF:\n{brief_after}"
    );
}
