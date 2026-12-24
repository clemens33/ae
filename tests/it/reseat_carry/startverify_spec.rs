//! A move can hold for the human before it has seen any successor frame.
//! The inherited rig runs real seats and the tmux shim faults only the target
//! pane of the private server, after forwarding the successor's shell launch.

#![allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]

use super::{
    CONSENT_STOP, COPY_PAIR, ID, Rig, assert_consent_report, assert_consent_successor,
    consent_clients, consent_on_resume, dead_seat, run_copy_trace, write,
};
use ae::autoreseat::{Decision, Frame, Pane, decide, episode};
use ae::events::Event;
use ae::time::Timestamp;

const UNVERIFIED: &str = "unverified start";

// Reuse COPY_TRACE_TMUX's socket/pane guard, real capture, append-only trace,
// and pass-through. The launch's own shell paste and Enter are forwarded and
// witnessed before the faults arm. Later input is recorded even if tmux refuses
// it. For the controls, wait for the real fake's frame before returning a
// successful capture; this wait is fixture synchronization within one ae read.
const START_FAULT: &str = r#"
my $mode = '__FAULT_MODE__';
my $trace = read_raw("$root/copy-trace");
my $started = $trace =~ /^launch-enter$/m;
my $keys = grep { $_ eq 'send-keys' } @ARGV;
my $paste = grep { $_ eq 'paste-buffer' } @ARGV;
if ($ours && !$started && $paste) {
    system {$real} $real, @ARGV;
    die 'shell launch paste failed' if $?;
    append('launch-paste'); exit 0;
}
if ($ours && !$started && $keys && $ARGV[-1] eq 'Enter' && $trace =~ /^launch-paste$/m) {
    system {$real} $real, @ARGV;
    die 'shell launch Enter failed' if $?;
    append('launch-enter'); exit 0;
}
if ($ours && $started && ($keys || $paste)) {
    append('successor input ' . ($keys ? 'send-keys' : 'paste-buffer'));
}
if ($ours && $started && (grep { $_ eq 'capture-pane' } @ARGV)) {
    my $reads = () = $trace =~ /^read-(?:failed|composer|consent)$/mg;
    if ($mode eq 'all' || ($mode eq 'late' && $reads < 2) || ($mode eq 'once' && $reads > 0)) {
        append('read-failed'); exit 1;
    }
    my $needle = $mode eq 'once' ? 'enter to confirm' : 'accept edits on';
    my $frame = '';
    for (1..200) {
        $frame = capture();
        last if index($frame, $needle) >= 0;
        select undef, undef, undef, 0.01;
    }
    die 'successor fixture did not draw' if index($frame, $needle) < 0;
    append($mode eq 'once' ? 'read-consent' : 'read-composer');
    print $frame; exit 0;
}
"#;

fn fault(rig: &Rig, pane: &str, mode: &str, args: &[&str]) -> (Option<i32>, String, String) {
    run_copy_trace(
        rig,
        pane,
        &START_FAULT.replace("__FAULT_MODE__", mode),
        args,
    )
}

fn trace(rig: &Rig) -> String {
    let trace = std::fs::read_to_string(rig.scratch.join("copy-trace"))
        .expect("the tmux shim saw the launch");
    assert!(trace.starts_with("launch-paste\nlaunch-enter\n"), "{trace}");
    trace
}

fn assert_no_input(trace: &str) {
    assert!(
        !trace.lines().any(|row| row.starts_with("successor input ")),
        "no send-keys or paste-buffer to the successor: {trace}"
    );
}

fn assert_hold_text(line: &str, pane: &str) {
    for part in [UNVERIFIED, "scout", pane, "look at"] {
        assert!(line.contains(part), "missing {part:?}: {line}");
    }
    assert!(!line.contains("consent"), "ae never saw a dialog: {line}");
}

fn assert_honest(text: &str) {
    for claim in [
        CONSENT_STOP,
        "reseated scout",
        "relaunched scout",
        "nothing was moved",
        "nothing was reseated",
        "nothing was relaunched",
    ] {
        assert!(!text.contains(claim), "dishonest result: {text}");
    }
}

fn assert_unverified(
    rig: &Rig,
    pane: &str,
    profile: &str,
    (code, out, err): (Option<i32>, String, String),
) {
    let trace = trace(rig);
    assert_eq!(rig.meta_row("profile.spawned.0"), profile);
    assert!(
        rig.tool_pid(pane, "claude").is_some(),
        "successor remains live"
    );
    assert_eq!(code, Some(3), "held start: {out}\n{err}\n{trace}");
    assert_no_input(&trace);
    assert_eq!(
        trace.lines().skip(2).collect::<Vec<_>>(),
        ["read-failed"; 8],
        "all eight reads fail, and the caller stops observing: {trace}"
    );

    let output = format!("{out}\n{err}");
    let reports: Vec<_> = output
        .lines()
        .filter(|row| row.contains(UNVERIFIED))
        .collect();
    assert_eq!(reports.len(), 1, "one report: {output}");
    assert_hold_text(reports[0], pane);
    assert_honest(&output);

    let journal = rig.events();
    let records: Vec<_> = journal
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| {
            event
                .summary
                .as_deref()
                .is_some_and(|s| s.contains(UNVERIFIED))
        })
        .collect();
    assert_eq!(records.len(), 1, "one durable hold: {journal}");
    assert_eq!(records[0].target.as_deref(), Some("scout"));
    assert_eq!(records[0].target_pane.as_deref(), Some(pane));
    assert_hold_text(records[0].summary.as_deref().expect("hold summary"), pane);
    assert_honest(&journal);
}

#[test]
fn startverify_reseat_holds_the_unread_successor_without_pasting_its_seed() {
    let rig = Rig::new("svreseat");
    let pane = dead_seat(&rig);
    // A conversation with no resolved id has a seed to paste after the move.
    // The test thus exercises a caller that actually has a turn waiting.
    let meta = rig.meta().replace(
        &format!("harness_session.spawned.0={ID}"),
        "harness_session.spawned.0=pending",
    );
    assert!(meta.contains("harness_session.spawned.0=pending\n"));
    write(&rig.dir.join("meta"), meta.as_bytes());

    let result = fault(
        &rig,
        &pane,
        "all",
        &["reseat", &rig.session, "scout", "--using", "fake-claude-b"],
    );
    assert!(
        rig.dir.join("seed.scout.md").is_file(),
        "the move had a seed turn"
    );
    assert_unverified(&rig, &pane, "fake-claude-b", result);
}

#[test]
fn startverify_relaunch_holds_the_unread_successor() {
    let rig = Rig::new("svrelaunch");
    let pane = dead_seat(&rig);
    let result = fault(
        &rig,
        &pane,
        "all",
        &["_relaunch", rig.dir.to_str().expect("fixture dir"), "scout"],
    );
    assert_unverified(&rig, &pane, "fake-claude-a", result);
}

#[test]
fn startverify_later_composer_preserves_the_successful_relaunch() {
    let rig = Rig::new("svlate");
    let pane = dead_seat(&rig);
    let (code, out, err) = fault(
        &rig,
        &pane,
        "late",
        &["_relaunch", rig.dir.to_str().expect("fixture dir"), "scout"],
    );
    let trace = trace(&rig);
    assert!(
        trace.starts_with("launch-paste\nlaunch-enter\nread-failed\nread-failed\nread-composer\n"),
        "the composer became observable after two failures: {trace}"
    );
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(
        out.contains("relaunched scout") && out.contains(&pane),
        "{out}"
    );
    assert_eq!(rig.meta_row("harness_session.spawned.0"), ID);
    assert!(rig.tool_pid(&pane, "claude").is_some());
    assert!(!format!("{out}\n{err}\n{}", rig.events()).contains(UNVERIFIED));
}

#[test]
fn startverify_seen_consent_then_failed_reads_hold_without_a_key() {
    let rig = Rig::new("svconsent");
    let pane = dead_seat(&rig);
    // The move is allowed to answer consent, so the second proof matters.
    consent_clients(&rig, COPY_PAIR, false);
    let receipt = consent_on_resume(&rig);
    let (code, out, err) = fault(
        &rig,
        &pane,
        "once",
        &["reseat", &rig.session, "scout", "--using", "fake-claude-b"],
    );
    let trace = trace(&rig);
    assert!(
        trace.starts_with("launch-paste\nlaunch-enter\nread-consent\nread-failed\n"),
        "the dialog was observed and its later proof failed: {trace}"
    );
    assert_no_input(&trace);
    assert!(
        trace.lines().skip(3).all(|row| row == "read-failed"),
        "{trace}"
    );
    assert_consent_successor(&rig, &pane, "fake-claude-b", &receipt);
    assert_consent_report(&rig, code, &format!("{out}\n{err}"), "fake-claude-b");
    assert!(!format!("{out}\n{err}\n{}", rig.events()).contains(UNVERIFIED));
}

#[test]
fn startverify_held_start_ends_the_episode_until_a_new_cause() {
    // As with the consent hold, an overdue failure can be closed before its
    // still-running leg reports a committed but unverified move.
    let key = "2026-09-25T10:00:00Z";
    let mut events: Vec<_> = [
        r#"{"ts":"2026-09-25T10:00:00Z","actor":"watchdog","action":"limit","target":"scout"}"#,
        r#"{"ts":"2026-09-25T10:10:00Z","actor":"watchdog","action":"auto-reseat","target":"scout","ref":"2026-09-25T10:00:00Z"}"#,
        r#"{"ts":"2026-09-25T10:13:00Z","actor":"watchdog","action":"auto-reseat-failed","target":"scout","ref":"2026-09-25T10:00:00Z"}"#,
    ]
    .into_iter()
    .map(|line| Event::parse_line(line).expect("episode record"))
    .collect();
    let clear = Pane {
        frame: Frame::Clear,
        human_prompt: false,
        client_input: None,
        login: false,
    };
    let after_cooldown = Timestamp::parse("2026-09-25T11:00:00Z")
        .expect("time")
        .epoch();
    let at = |events: &[Event], now| {
        let folded = episode(events, "sv", "spawned.0", "scout").expect("episode");
        decide(Some(&folded), 0, &clear, now)
    };
    assert_eq!(
        at(&events, after_cooldown),
        Decision::Attempt,
        "an ordinary failure can retry"
    );
    events.push(Event::parse_line(&format!(
        r#"{{"ts":"2026-09-25T10:13:20Z","actor":"watchdog","action":"auto-reseat-failed","target":"scout","ref":"{key}","target_slot":"spawned.0","target_session":"sv","summary":"unverified start: scout (pane %1); look at the pane"}}"#
    )).expect("late start hold"));
    assert_eq!(
        at(&events, after_cooldown),
        Decision::Rest,
        "a held start must never retry"
    );

    for line in [
        r#"{"ts":"2026-09-25T11:01:00Z","actor":"watchdog","action":"alert-cleared","target":"scout"}"#,
        r#"{"ts":"2026-09-25T11:02:00Z","actor":"watchdog","action":"limit","target":"scout"}"#,
    ] {
        events.push(Event::parse_line(line).expect("new cause"));
    }
    assert_eq!(
        at(&events, after_cooldown + 600),
        Decision::Attempt,
        "a new cause may open another episode"
    );
}
