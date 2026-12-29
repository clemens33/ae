//! enterrest acceptance (issue #224), the first turn of a tool other than
//! Codex: a moved seat's seed gets no Enter into a question that only a human
//! may answer, and a held one is told as not submitted.
//!
//! The successor is a fake that draws claude's frozen idle frame and takes the
//! paste into its box. Its profile passes its own `--settings`, so ae proves no
//! voice settings for it and an unread screen holds nothing by the voice gate.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build real files beside the assertions"
)]

use std::fmt::Write as _;

use super::super::seat_relaunch::Rig;
use crate::enter_shim as shim;

const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
const TRUST: &str = include_str!("../../fixtures/claude-trust/claude-trust-modal-80x24.txt");
const QUESTION: &str = "Quick safety check:";
const BOX: &str = "[Pasted text #1]";
/// A row only the seed pack carries.
const SEED: &str = "successor instructions";
const PASTE_END: &str = "\x1b[201~";

const CLAUDE_FAKE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $dir = "__DIR__";
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
print "\e[?2004h";
sub draw {
    my ($content) = @_;
    open my $in, '<:raw', "$dir/es.idle" or die;
    local $/;
    my $screen = <$in>;
    close $in;
    $screen =~ s/\s+\z//;
    $screen =~ s/(\xe2\x9d\xaf\xc2\xa0)/$1$content/ or die "no composer row";
    $screen =~ s/\r?\n/\r\n/g;
    print "\e[H\e[2J$screen";
}
draw('');
my ($buf, $pasting) = ('', 0);
while (1) {
    exit 0 if -e "$dir/__EXIT__";
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    next unless select($ready, undef, undef, 0.05) > 0;
    last unless sysread(STDIN, my $ch, 1);
    open my $log, '>>:raw', "$dir/es.received" or die;
    print $log $ch;
    close $log;
    $buf = substr($buf . $ch, -6);
    if ($buf eq "\e[200~") { $pasting = 1; next; }
    if ($buf eq "\e[201~") { $pasting = 0; draw('[Pasted text #1]'); next; }
    if (!$pasting && $ch eq "\r" && !-e "$dir/es.stuck") { draw(''); }
}
"#;

/// A dead seat ready to move, and the claude successor among its profiles.
fn rig(tag: &str) -> Rig {
    let rig = Rig::new(tag);
    rig.seat_rows("spawned.0", "scout", "grok", "grok");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "grok");
    rig.kill_tools(&pane);
    let script = rig.scratch.join("es-claude.pl");
    let body = CLAUDE_FAKE.replace("__DIR__", &rig.scratch.display().to_string());
    std::fs::write(&script, body).expect("setup: the fake");
    std::fs::write(rig.scratch.join("es.idle"), IDLE).expect("setup: the idle frame");
    std::fs::write(rig.scratch.join("es.received"), "").expect("setup: receipt");
    let config = rig.scratch.join("config");
    let mut profile = String::new();
    let _ = write!(
        profile,
        "fake-claude-es = \"{} {} --settings={}\"\n\n[workspace]",
        rig.scratch.join("tools").join("claude").display(),
        script.display(),
        rig.scratch.join("own.json").display()
    );
    let text = std::fs::read_to_string(&config).expect("setup: config");
    std::fs::write(&config, text.replacen("\n[workspace]", &profile, 1)).expect("setup: profile");
    rig
}

/// Move the seat onto `profile` with the shim armed by `arms`.
fn moved(rig: &Rig, profile: &str, arms: &[(&str, &str)]) -> (Option<i32>, String) {
    let envs = shim::envs(&rig.scratch, arms);
    let mut command = super::super::cli::ae();
    command
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env_remove("AE_SENDER_OVERRIDE")
        .args(["reseat", &rig.session, "scout", "--using", profile]);
    for (key, value) in &envs {
        command.env(key, value);
    }
    let out = command.output().expect("setup: reseat");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The arms of a seed move, `after` naming what follows its paste or its Enter.
fn seed_arms<'a>(
    rig: &Rig,
    after: (&'a str, &'a str),
    frame: &str,
    proof: &'a str,
    file: &'a str,
) -> Vec<(&'a str, &'a str)> {
    std::fs::write(rig.scratch.join("es.frame"), frame).expect("setup: frame");
    vec![
        ("ES_MARK", SEED),
        ("ES_SHOWN", BOX),
        after,
        ("ES_FRAME", file),
        ("ES_PROOF", proof),
    ]
}

/// The bytes the successor received after the seed's one paste, read behind a
/// fixed sentinel so a late Enter is not missed.
fn after_paste(rig: &Rig, pane: &str) -> String {
    let sentinel = "es-sentinel";
    assert!(rig.tmux(&["send-keys", "-t", pane, "-l", sentinel]).0);
    let until = std::time::Instant::now() + std::time::Duration::from_mins(1);
    loop {
        let wire = std::fs::read(rig.scratch.join("es.received")).expect("setup: receipt");
        let wire = String::from_utf8_lossy(&wire).into_owned();
        if let Some(seen) = wire.strip_suffix(sentinel) {
            assert_eq!(
                seen.matches(PASTE_END).count(),
                1,
                "one seed paste: {seen:?}"
            );
            let (_, after) = seen
                .split_once(PASTE_END)
                .unwrap_or_else(|| panic!("setup: the seed was pasted: {seen:?}"));
            return after.to_owned();
        }
        assert!(
            std::time::Instant::now() < until,
            "setup: the sentinel never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn seat_pane(rig: &Rig) -> String {
    let (ok, panes) = rig.tmux(&[
        "list-panes",
        "-s",
        "-t",
        &rig.session,
        "-F",
        "#{pane_id} #{@ae_slot}",
    ]);
    assert!(ok, "setup: panes");
    panes
        .lines()
        .find_map(|line| line.strip_suffix(" spawned.0"))
        .expect("setup: the seat's pane")
        .to_owned()
}

fn frame_path(rig: &Rig) -> String {
    rig.scratch.join("es.frame").display().to_string()
}

/// The seed was held: no byte after the paste, the move reports a turn that did
/// not land and says why, and the seed is kept.
fn assert_held(rig: &Rig, code: Option<i32>, stderr: &str) {
    assert_eq!(
        after_paste(rig, &seat_pane(rig)),
        "",
        "no Enter for the seed: {stderr}"
    );
    assert_told(rig, code, stderr);
}

/// The move of a held seed fails, says why, and keeps the seed.
fn assert_told(rig: &Rig, code: Option<i32>, stderr: &str) {
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("a turn never landed"),
        "the move says so: {stderr}"
    );
    assert!(
        shim::says_unsubmitted(stderr),
        "told as not submitted: {stderr}"
    );
    assert!(
        !stderr.to_lowercase().contains("nothing was pasted"),
        "the text WAS pasted: {stderr}"
    );
    assert!(rig.dir.join("seed.scout.md").exists(), "the seed is kept");
}

#[test]
fn a_folder_trust_drawn_at_the_seed_paste_gets_no_enter() {
    assert!(
        ae::watchdog::human_prompt_class(TRUST, "claude").is_some(),
        "setup: the detector names this question"
    );
    let rig = rig("esseed");
    let file = frame_path(&rig);
    let arms = seed_arms(&rig, ("ES_PASTE", "paint"), TRUST, QUESTION, &file);
    let (code, stderr) = moved(&rig, "fake-claude-es", &arms);
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: the question drew: {trace:?} {stderr}"
    );
    assert_held(&rig, code, &stderr);
}

#[test]
fn a_screen_ae_cannot_read_at_the_seed_paste_gets_no_enter() {
    let rig = rig("esseedblind");
    let file = frame_path(&rig);
    let arms = seed_arms(&rig, ("ES_PASTE", "blind"), "", "", &file);
    let (code, stderr) = moved(&rig, "fake-claude-es", &arms);
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "blind"),
        "ae must try to read the screen before the Enter: {trace:?} {stderr}"
    );
    assert_held(&rig, code, &stderr);
}

/// Control: a box that keeps the seed is pressed three times, one screen read
/// ahead of each Enter.
#[test]
fn each_seed_enter_costs_one_screen_read() {
    let rig = rig("esseedstuck");
    std::fs::write(rig.scratch.join("es.stuck"), "").expect("setup: stuck");
    let envs = [("ES_MARK", SEED), ("ES_SHOWN", BOX)];
    let (code, stderr) = moved(&rig, "fake-claude-es", &envs);
    let trace = shim::trace(&rig.scratch);
    assert_eq!(after_paste(&rig, &seat_pane(&rig)), "\r\r\r", "{stderr}");
    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(
        shim::reads_before_each_enter(&trace),
        [1, 1, 1],
        "{trace:?}"
    );
}

/// Control: a question drawn after the first Enter gets no second one.
#[test]
fn a_folder_trust_drawn_after_the_seed_enter_gets_no_second_enter() {
    let rig = rig("esseedafter");
    std::fs::write(rig.scratch.join("es.stuck"), "").expect("setup: stuck");
    let file = frame_path(&rig);
    let arms = seed_arms(&rig, ("ES_ENTER", "paint"), TRUST, QUESTION, &file);
    let (_, stderr) = moved(&rig, "fake-claude-es", &arms);
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: the question drew: {trace:?}"
    );
    assert_eq!(after_paste(&rig, &seat_pane(&rig)), "\r", "{stderr}");
}

/// Control: the question quoted above the box that holds the seed stops nothing.
#[test]
fn a_question_quoted_above_the_seed_box_still_gets_its_enter() {
    let bar = "\u{2500}".repeat(80);
    let quoted = format!(
        "Quoted historical modal:\n{}\n\u{23fa} that was the screen.\n{bar}\n\u{276f}\u{a0}{BOX}\n{bar}\n",
        TRUST.trim_end()
    );
    assert!(
        ae::watchdog::human_prompt_class(&quoted, "claude").is_none(),
        "setup: a quote above the box is not live"
    );
    let rig = rig("esseedquote");
    let file = frame_path(&rig);
    let arms = seed_arms(
        &rig,
        ("ES_PASTE", "paint"),
        &quoted,
        "Quoted historical modal:",
        &file,
    );
    let (_, stderr) = moved(&rig, "fake-claude-es", &arms);
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: {trace:?}"
    );
    assert_eq!(after_paste(&rig, &seat_pane(&rig)), "\r", "{stderr}");
}

/// opencode asks questions of its own (`prompt224_spec`), so a screen ae cannot
/// read can hold one. Its seed gets no Enter there, as the seed of claude.
#[test]
fn an_opencode_seed_gets_no_enter_on_an_unread_screen() {
    let rig = rig("esseedoc");
    let envs = [
        ("ES_MARK", SEED),
        ("ES_SHOWN", "Ask anything"),
        ("ES_PASTE", "blind"),
    ];
    let (code, stderr) = moved(&rig, "fake-opencode", &envs);
    let trace = shim::trace(&rig.scratch);
    assert!(
        !trace.iter().any(|line| line == "enter"),
        "no Enter for the seed: {trace:?} {stderr}"
    );
    assert!(
        trace.iter().any(|line| line == "blind"),
        "ae must try to read the screen before the Enter: {trace:?} {stderr}"
    );
    assert_told(&rig, code, &stderr);
}
