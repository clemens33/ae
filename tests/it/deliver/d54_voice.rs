//! D54 acceptance from the owner rulings. Drive the real app and send helper
//! against private tmux. The fake Claude only draws frames and records input.

#![allow(
    clippy::expect_used,
    reason = "acceptance fixtures fail loudly when external setup fails"
)]

use std::fs;
use std::mem::ManuallyDrop;

use super::{PANE_WAIT, Rig, await_evidence, lock_is_free};
use crate::o2guard_p2_spec::{Seat, World, uuid_of};

mod sidecar;
mod warming;

const ORCH: &str = "orchestrator";
const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
const WARMUP: &str = "keep holding…";
const HOLD: &str =
    include_str!("../../fixtures/harness-state/claude-voice-holding-2.1.332-120x41.esc");
const INTERIM: &str =
    include_str!("../../fixtures/harness-state/claude-voice-interim-2.1.332-120x41.esc");
const TRANSCRIBING: &str =
    include_str!("../../fixtures/harness-state/claude-voice-transcribing-2.1.332-120x41.txt");
const WORDS: &str = "Review that note in Wien and say Grüße.";
const PRIOR_DRAFT: &str = "Keep my note.";
const UNSENT_NOTICE: &str = "dictation: the text is in the orchestrator input, not sent";

fn checked(rig: &Rig, args: &[&str]) -> String {
    let (ok, text) = rig.tmux(args);
    assert!(ok, "private tmux {args:?}: {text}");
    text
}

fn seal(rig: &Rig, uuid: &str) {
    checked(
        rig,
        &["set-option", "-t", &rig.pane, "@ae_session_uuid", uuid],
    );
    checked(
        rig,
        &["set-option", "-t", &rig.pane, "@ae_main_pane", &rig.pane],
    );
    checked(rig, &["set-option", "-t", &rig.pane, "@ae_attn_rank", "0"]);
    let overlay = rig.scratch.join("orchestrator.config");
    fs::write(&overlay, "[workspace]\norchestrator = true\n").expect("role overlay");
    let path = rig.dir.join("meta");
    let old = fs::read_to_string(&path).expect("seat meta");
    let fields = [
        "schema",
        "session_id",
        "mode",
        "layout",
        "main_pane",
        "meta_agent",
        "local_config",
        "config_home.main",
        "work_dir",
    ];
    let old: Vec<_> = old
        .lines()
        .filter(|row| {
            row.split_once('=')
                .is_none_or(|(name, _)| !fields.contains(&name))
        })
        .collect();
    fs::write(
        path,
        format!(
            "{}\nschema=2\nsession_id={uuid}\nmode=local\nlayout=lead-pair\nmain_pane={}\nmeta_agent=true\nlocal_config={}\nconfig_home.main={}\nwork_dir={}\n",
            old.join("\n"), rig.pane, overlay.display(), rig.scratch.join("claude-home").display(), rig.scratch.display()
        ),
    )
    .expect("private role meta");
    ae::watchdog_glue::touch_beat(&rig.dir).expect("fresh private watchdog beat");
}

fn orchestrator(tag: &str, tool: &str, frame: &str) -> Rig {
    let mut rig = Rig::with_frame(tag, tool, frame);
    checked(&rig, &["rename-session", "-t", &rig.session, ORCH]);
    checked(
        &rig,
        &[
            "set-environment",
            "-t",
            "=orchestrator:",
            "AE_SESSION",
            ORCH,
        ],
    );
    let next = rig.dir.with_file_name(ORCH);
    fs::rename(&rig.dir, &next).expect("private role record");
    rig.dir = next;
    let path = rig.dir.join("meta");
    let old = fs::read_to_string(&path).expect("seat meta");
    fs::write(
        path,
        old.replacen(
            &format!("session={}\n", rig.session),
            "session=orchestrator\n",
            1,
        ),
    )
    .expect("canonical role name");
    ORCH.clone_into(&mut rig.session);
    seal(&rig, &uuid_of(ORCH));
    let home = rig.scratch.join("claude-home");
    fs::create_dir(&home).expect("private Claude config home");
    fs::write(
        home.join("settings.json"),
        r#"{"voice":{"enabled":true,"mode":"hold","autoSubmit":false}}"#,
    )
    .expect("private hold settings");
    rig
}

fn record_hold_launch(rig: &Rig) {
    use std::io::Write as _;

    fs::OpenOptions::new()
        .append(true)
        .open(rig.dir.join("meta"))
        .expect("private role metadata")
        .write_all(b"voice.main=tok-rig\n")
        .expect("bound CLI hold override");
}

fn with_draft(words: &str) -> String {
    IDLE.replace("❯\u{a0}", &format!("❯\u{a0}{words}"))
        .replace(" · ← for agents", "")
}

fn composer_cursor(frame: &str, column: usize) -> String {
    let row = frame
        .lines()
        .position(|line| line.starts_with('❯'))
        .expect("fixture composer row")
        + 1;
    format!("{frame}\x1b[{row};{column}H")
}

fn with_footer(footer: &str) -> String {
    let (frame, mode) = IDLE
        .rsplit_once(" · ← for agents")
        .expect("fixture idle footer");
    assert_eq!(mode.trim(), "", "fixture footer is the final row");
    format!("{frame} · {footer}\n")
}

fn rig_world(rig: &Rig) -> ManuallyDrop<World> {
    // The delivery rig already owns teardown of the socket and state root.
    ManuallyDrop::new(World {
        root: rig.scratch.clone(),
        sock: rig.sock.clone(),
    })
}

fn input(rig: &Rig, pane: &str, bytes: &str) {
    checked(rig, &["send-keys", "-t", pane, "-l", "--", bytes]);
}

fn pane_frame(rig: &Rig, pane: &str) -> String {
    checked(rig, &["capture-pane", "-p", "-t", pane])
}

fn until_screen(rig: &Rig, pane: &str, why: &str, test: impl Fn(&str) -> bool) -> String {
    await_evidence(PANE_WAIT, || {
        let screen = pane_frame(rig, pane);
        test(&screen).then_some(screen)
    })
    .unwrap_or_else(|| panic!("{why}:\n{}", pane_frame(rig, pane)))
}

/// The app's lines for a hold it ended on its own, before any owner stop.
/// The hold circuit keeps a recording only while each read, Space and
/// acknowledgement meets a bound of 60 to 200 ms (`src/l3_services/dictate.rs`).
/// A loaded host can miss one: the circuit then ends for good, drops its
/// client at once and says one of these. A start that found no idle composer
/// missed no bound: `did not start; no key was sent` is a refusal, not a lapse.
const LAPSED: [&str; 3] = [
    "refused: dictation did not start; check the orchestrator input",
    "refused: dictation read the orchestrator too slowly",
    "ae could not verify the result",
];

/// The app's line once the settle after a hold reads Claude's own label.
const SETTLING: &str = "dictation: transcribing";

/// How many times a scenario runs in all when its hold lapses.
const HOLD_TRIES: usize = 3;

/// The hold the scenario needs ended on a missed bound, not by the owner:
/// the app's own line that says so.
struct Lapsed(&'static str);

/// The panel's own column: its chat lines, lowercased and joined.
fn panel_text(screen: &str) -> String {
    screen
        .lines()
        .skip(1)
        .filter_map(|row| row.rsplit_once(['│', '┃']))
        .map(|(_, row)| row.trim())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The lapse the app reports. Only a hold that ended in order gets as far as
/// [`SETTLING`]: after it, the same line is a failure of the settle.
fn hold_lapsed(screen: &str) -> Option<&'static str> {
    let panel = panel_text(screen);
    if panel.contains(SETTLING) {
        return None;
    }
    LAPSED.into_iter().find(|line| panel.contains(line))
}

/// The lapse the app reported with `line`, once this attempt kept what the app
/// promises for it, so that a restart hides no key and no leak: the pane got
/// only Spaces, none at all after a slow first read, and the client and the
/// send lock are gone.
fn lapse(rig: &Rig, line: &'static str) -> Lapsed {
    let wire = rig.wire();
    let clean = wire.iter().all(|key| *key == b' ') && (line != LAPSED[1] || wire.is_empty());
    assert!(clean, "{line}, yet the pane received {wire:?}");
    let ended = await_evidence(PANE_WAIT, || {
        (dictation_children(rig).is_empty() && lock_is_free(&rig.send_lock_path())).then_some(())
    });
    assert!(
        ended.is_some(),
        "{line}, yet the client or the send lock stays"
    );
    Lapsed(line)
}

#[test]
fn only_a_missed_bound_before_the_settle_is_a_lapse() {
    const UNPROVED: &str = "ae could not verify the result; check the orchestrator input";
    const NOT_IDLE: &str = "refused: dictation did not start; no key was sent";
    let lapsed =
        |first: &str, last: &str| hold_lapsed(&format!("header\nmain │ {first}\nmain │ {last}\n"));
    assert_eq!(lapsed("dictation: stopping", UNPROVED), Some(LAPSED[2]));
    assert_eq!(lapsed(SETTLING, UNPROVED), None, "the settle failed");
    assert_eq!(lapsed("", NOT_IDLE), None, "no idle composer was read");
}

/// Run `scenario` on a fresh rig until its hold stays up as far as the
/// scenario needs it, [`HOLD_TRIES`] runs at most. Only a hold the app says
/// it ended on its own starts over, and each restart prints one line. A
/// lapse on the last run fails the test; every other failure panics at once.
fn on_a_live_hold<T>(tag: &str, scenario: impl Fn(&str) -> Result<T, Lapsed>) -> T {
    let test = std::thread::current().name().unwrap_or(tag).to_owned();
    let mut attempt = 1;
    loop {
        match scenario(&format!("{tag}-{attempt}")) {
            Ok(done) => return done,
            Err(Lapsed(line)) if attempt < HOLD_TRIES => {
                eprintln!("hold lapsed, restarting: {test}, run {attempt} of {HOLD_TRIES}: {line}");
                attempt += 1;
            }
            Err(Lapsed(line)) => panic!(
                "{test}: the hold lapsed on a missed bound in all {HOLD_TRIES} runs, last: {line}"
            ),
        }
    }
}

/// [`until_screen`] on `watch`, ended early by a lapse on the app's `pane`. The
/// app is read after the witness: the pane's frame and the panel's `rec` and
/// recording line all outlive the hold, so none of them alone proves a live one.
fn until_held(
    rig: &Rig,
    pane: &str,
    watch: &str,
    why: &str,
    test: impl Fn(&str) -> bool,
) -> Result<String, Lapsed> {
    await_evidence(PANE_WAIT, || {
        let screen = pane_frame(rig, watch);
        let seen = test(&screen);
        if let Some(line) = hold_lapsed(&pane_frame(rig, pane)) {
            return Some(Err(lapse(rig, line)));
        }
        seen.then_some(Ok(screen))
    })
    .unwrap_or_else(|| panic!("{why}:\n{}", pane_frame(rig, watch)))
}

/// [`voice_report`] up to [`SETTLING`], ended early by a lapse. A hold can lapse
/// while the app takes the stop, and the app then says so after
/// `dictation: stopping`. Every report after [`SETTLING`] stays strict.
fn held_report(
    rig: &Rig,
    pane: &str,
    before: &str,
    why: &str,
    message: &str,
) -> Result<String, Lapsed> {
    let before = panel_text(before);
    until_held(rig, pane, pane, why, |screen| {
        !before.contains(message) && panel_text(screen).contains(message)
    })
}

/// `why` does not hold. A lapse lets go of the client and the send lock first,
/// and the app says so a moment later: the lapse it reports, or the failure
/// when it reports none.
fn reported_lapse(rig: &Rig, pane: &str, why: &str) -> Lapsed {
    let line = await_evidence(PANE_WAIT, || hold_lapsed(&pane_frame(rig, pane)));
    let line = line.unwrap_or_else(|| {
        panic!(
            "{why}, and the app reports no lapse:\n{}",
            pane_frame(rig, pane)
        )
    });
    lapse(rig, line)
}

/// The panel reads the pane when it opens and then every five seconds, and
/// only such a read draws `rec`. A hold started right after one must meet every
/// bound until the next, 61 Spaces as measured. Started a second before it, the
/// hold needs 15, and `rec` comes at the same moment. No evidence hangs on this
/// pause: a start that misses the read only holds longer.
fn before_the_next_read(opened: std::time::Instant) {
    let near = opened + std::time::Duration::from_secs(4);
    std::thread::sleep(near.saturating_duration_since(std::time::Instant::now()));
}

fn app(rig: &Rig, home: &str) -> String {
    app_env(rig, home, &[])
}

fn app_env(rig: &Rig, home: &str, extra: &[&str]) -> String {
    checked(
        rig,
        &[
            "set-environment",
            "-t",
            &format!("={home}:"),
            "AE_SESSION",
            home,
        ],
    );
    let root = rig.scratch.display();
    let config = rig.scratch.join("config");
    let gates = rig.scratch.join("gates");
    fs::create_dir(&gates).expect("private app read gates");
    fs::write(&config, "[workspace]\nchat = app\n").expect("private config");
    let args = [
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &format!("={home}:"),
        "env",
        "-u",
        "CLAUDE_CONFIG_DIR",
        "-u",
        "CODEX_HOME",
        "TMUX=",
        "TMUX_PANE=",
        "TERM=xterm-256color",
        "AE_NO_AUTOSTART=1",
        &format!("HOME={root}"),
        &format!("TMUX_TMPDIR={root}"),
        &format!("AE_HOME={root}"),
        &format!("CONFIG_FILE={}", config.display()),
        "AE_TMUX_SERVER_KIND=socket",
        &format!("AE_TMUX_SERVER={}", rig.sock.display()),
        "AE_SEND_DEFER_SEC=0",
        &format!("AE_TEST_APP_READ_GATE={}", gates.display()),
    ];
    let command = [env!("CARGO_BIN_EXE_ae"), "app", home];
    let pane = checked(rig, &[args.as_slice(), extra, command.as_slice()].concat());
    let pane = pane.trim().to_owned();
    until_screen(rig, &pane, "setup: the app reads its home", |screen| {
        screen.contains(&format!("to {home}")) && screen.contains("Enter writes")
    });
    input(rig, &pane, "O");
    until_screen(
        rig,
        &pane,
        "setup: the real panel proved its main pane",
        |screen| {
            screen
                .lines()
                .next()
                .is_some_and(|line| line.contains("pane") && line.contains("F full"))
        },
    );
    pane
}

fn mic(header: &str) -> Option<usize> {
    header
        .find(['🎙', '🎤'])
        .map(|byte| ratatui_core::text::Span::raw(&header[..byte]).width() + 1)
}

fn panel_header(screen: &str) -> &str {
    screen.lines().next().expect("panel header row")
}

fn status(screen: &str, label: &str) -> bool {
    let header = panel_header(screen);
    let Some((_, status)) = header.split_once(['🎙', '🎤']) else {
        return false;
    };
    let shown = status
        .trim_start_matches('\u{fe0f}')
        .split_whitespace()
        .next();
    matches!(
        (label, shown),
        ("unknown", Some("?")) | ("recording", Some("rec"))
    ) || shown.is_some_and(|word| word.eq_ignore_ascii_case(label))
}

fn press_mic(rig: &Rig, pane: &str, shown: &str) {
    let col = mic(panel_header(shown)).expect("the mic is drawn in the panel header beside pane");
    input(rig, pane, &format!("\x1b[<0;{col};1M"));
}

fn untouched(rig: &Rig, decoy: &Seat) {
    // The witness arrives AFTER the app action. Allowing no preceding bytes
    // tests that earlier input could not have gone to the selected seat.
    const BARRIER: &str = "d54 fixture barrier";
    input(rig, &decoy.pane, BARRIER);
    let saw = await_evidence(PANE_WAIT, || {
        let bytes = fs::read(&decoy.receipt).expect("decoy receipt");
        bytes.ends_with(BARRIER.as_bytes()).then_some(bytes)
    });
    assert_eq!(
        saw.as_deref(),
        Some(BARRIER.as_bytes()),
        "the decoy got only its test barrier"
    );
}

fn active_sibling(rig: &Rig) -> Seat {
    let receipt = rig.scratch.join("sibling-receipt");
    fs::write(&receipt, "").expect("private sibling receipt");
    let command = format!("stty raw -echo; exec cat -u > {}", receipt.display());
    let sibling = checked(
        rig,
        &[
            "split-window",
            "-d",
            "-h",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &rig.pane,
            &command,
        ],
    );
    let pane = sibling.trim().to_owned();
    super::pane_command(
        |args| rig.tmux(args),
        &pane,
        std::time::Instant::now() + PANE_WAIT,
        |command| command == "cat",
    );
    checked(rig, &["select-pane", "-t", &pane]);
    let active = checked(
        rig,
        &[
            "display-message",
            "-p",
            "-t",
            "=orchestrator:",
            "#{pane_id}",
        ],
    );
    assert_eq!(active.trim(), pane, "the decoy is the active pane");
    Seat {
        pane,
        dir: rig.dir.clone(),
        receipt,
    }
}

#[test]
fn an_idle_frame_without_a_voice_hint_is_unknown() {
    let rig = orchestrator("voice-unknown", "claude", IDLE);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    until_screen(&rig, &pane, "idle has no positive voice hint", |s| {
        status(s, "unknown")
    });
    assert!(rig.wire().is_empty(), "passive reads send no bytes");
    untouched(&rig, &api);
}

fn redraw_voice_frame(rig: &Rig, frame: &str) {
    fs::write(rig.scratch.join("control"), frame).expect("private Claude redraw");
    rig.frame_barrier();
}

fn arm_voice_start(rig: &Rig, after_burst: &str) {
    rig.arm_frame("onwarm", &with_footer(WARMUP));
    rig.arm_frame("onhold", after_burst);
}

fn voice_wire(rig: &Rig) -> Vec<u8> {
    fs::read(rig.received.with_extension("wire")).expect("private pane wire")
}

fn hold_spaces(rig: &Rig, pane: &str, min: usize) -> Result<(), Lapsed> {
    let reached = await_evidence(PANE_WAIT, || {
        if voice_wire(rig).len() >= min {
            return Some(Ok(()));
        }
        hold_lapsed(&pane_frame(rig, pane)).map(|line| Err(lapse(rig, line)))
    });
    let reached = reached.unwrap_or_else(|| {
        panic!(
            "the mic did not send {min} Spaces to the proved pane, wire {:?}:\n{}",
            voice_wire(rig),
            pane_frame(rig, pane)
        )
    });
    if reached.is_ok() {
        assert_eq!(&voice_wire(rig)[..min], vec![b' '; min]);
    }
    reached
}

fn voice_report(rig: &Rig, pane: &str, before: &str, why: &str, message: &str) -> String {
    let before = panel_text(before);
    until_screen(rig, pane, why, |screen| {
        !before.contains(message) && panel_text(screen).contains(message)
    })
}

/// The panel's `rec` on a hold that sent one more Space after the measured
/// interim frame.
fn recording_past_the_interim(rig: &Rig, pane: &str) -> Result<String, Lapsed> {
    hold_spaces(rig, pane, 6)?;
    until_held(
        rig,
        pane,
        &rig.pane,
        "the measured interim waveform is drawn",
        |s| s.contains("Term.▅"),
    )?;
    let after_interim = voice_wire(rig).len();
    hold_spaces(rig, pane, after_interim + 1)?;
    until_held(
        rig,
        pane,
        pane,
        "the measured hold appears as recording",
        |s| status(s, "recording"),
    )
}

#[test]
fn the_bound_hold_mic_leaves_the_unsent_transcript_in_claude() {
    on_a_live_hold("voice-hold-start", unsent_transcript_after_a_stop);
}

fn unsent_transcript_after_a_stop(tag: &str) -> Result<(), Lapsed> {
    let idle = composer_cursor(IDLE, 3);
    let rig = orchestrator(tag, "claude", &idle);
    record_hold_launch(&rig);
    let project = rig.scratch.join(".claude");
    fs::create_dir(&project).expect("private project settings");
    fs::write(
        project.join("settings.local.json"),
        r#"{"voice":{"enabled":true,"mode":"tap","autoSubmit":true}}"#,
    )
    .expect("private tap settings below the recorded CLI layer");
    let sibling = active_sibling(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let opened = std::time::Instant::now();
    checked(&rig, &["send-keys", "-t", &pane, "Enter"]);
    until_screen(&rig, &pane, "the owner is editing the panel draft", |s| {
        s.contains("Enter sends")
    });
    input(&rig, &pane, PRIOR_DRAFT);
    before_the_next_read(opened);
    let shown = until_screen(&rig, &pane, "the idle control is visible", |s| {
        status(s, "unknown") && s.contains(PRIOR_DRAFT)
    });
    arm_voice_start(&rig, HOLD);
    rig.arm_frame("onrepeat", INTERIM);
    press_mic(&rig, &pane, &shown);
    let recording = recording_past_the_interim(&rig, &pane)?;
    press_mic(&rig, &pane, &recording);
    let stopped = held_report(
        &rig,
        &pane,
        &recording,
        "stop releases the hold while the frame still shows Holding",
        "dictation: stopping",
    )?;
    let at_stop = rig.wire();
    assert!(at_stop.len() >= 6 && at_stop.iter().all(|key| *key == b' '));

    // Keep the frame positive through stop, then reproduce the two observed
    // post-release states. A stale visible waveform must not re-arm the hold.
    redraw_voice_frame(&rig, TRANSCRIBING);
    let processing = held_report(
        &rig,
        &pane,
        &stopped,
        "the controller reads Transcribing before the insert",
        SETTLING,
    )?;
    assert!(!processing.contains(UNSENT_NOTICE));
    let cells = ratatui_core::text::Span::raw(WORDS).width();
    redraw_voice_frame(&rig, &composer_cursor(&with_draft(WORDS), cells + 3));
    let result = voice_report(
        &rig,
        &pane,
        &processing,
        "the notice explains where the text is",
        UNSENT_NOTICE,
    );
    assert!(result.contains("Enter sends"));
    let draft_before = shown
        .lines()
        .rev()
        .take(3)
        .find(|row| row.contains(PRIOR_DRAFT))
        .expect("the panel draft before the click");
    let draft = result.lines().rev().take(3);
    assert!(draft.clone().any(|row| row == draft_before));
    assert!(draft.into_iter().all(|row| !row.contains(WORDS)));
    assert_eq!(
        rig.wire(),
        at_stop,
        "no key, clear, paste or Enter after the stop"
    );
    let source = pane_frame(&rig, &rig.pane);
    assert!(
        source
            .lines()
            .any(|line| line.strip_prefix("❯\u{a0}") == Some(WORDS)),
        "the exact transcript remains in Claude: {source}"
    );
    assert!(
        rig.submitted().is_empty(),
        "the transcript was never submitted"
    );
    assert_eq!(rig.enter_count(), 0, "no Enter was sent to Claude");
    let history = rig.transitions();
    assert!(history.starts_with("onwarm\napp-key\n"), "{history}");
    assert!(history.contains("onhold\n"), "{history}");
    untouched(&rig, &sibling);
    untouched(&rig, &api);
    Ok(())
}

#[test]
fn mic_refuses_an_unread_voice_frame_even_with_a_proved_launch() {
    use ae::harness_state::{Dictation, dictation};
    let (composer, _) = IDLE.rsplit_once("  ⏵⏵").expect("measured idle mode row");
    let unread = format!("{composer}unknown local footer\n");
    assert_eq!(
        dictation(&unread, ae::tool::ToolKind::Claude),
        Dictation::Unread
    );
    let rig = orchestrator("voice-unread-mic", "claude", &composer_cursor(&unread, 3));
    record_hold_launch(&rig);
    let sibling = active_sibling(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "the unread voice frame is unknown", |s| {
        status(s, "unknown")
    });
    press_mic(&rig, &pane, &shown);
    voice_report(
        &rig,
        &pane,
        &shown,
        "the mic explains the unread voice frame",
        "refused: dictation",
    );
    rig.frame_barrier();
    assert!(
        rig.wire().is_empty(),
        "the refused click has no key or paste effect"
    );
    untouched(&rig, &sibling);
    untouched(&rig, &api);
}

#[test]
fn mic_refuses_an_unrecognized_pane_state_with_a_clear_voice_footer() {
    use ae::harness_state::{Dictation, HarnessState, classify, dictation};
    use ae::tool::ToolKind;

    const REFUSAL: &str = "the orchestrator pane state is not recognized; no key was sent";
    let unfamiliar = IDLE.replacen(
        "✻ Crunched for 16s · done 4:01 PM",
        "Unrecognized vendor state",
        1,
    );
    assert_ne!(unfamiliar, IDLE);
    assert_eq!(dictation(&unfamiliar, ToolKind::Claude), Dictation::Clear);
    assert_eq!(
        classify(&unfamiliar, ToolKind::Claude),
        HarnessState::Unknown
    );
    let rig = orchestrator(
        "voice-unknown-pane",
        "claude",
        &composer_cursor(&unfamiliar, 3),
    );
    record_hold_launch(&rig);
    let sibling = active_sibling(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "the mic is visible for the bound pane", |s| {
        mic(panel_header(s)).is_some()
    });
    assert!(!shown.contains("the orchestrator pane state is not recognized"));
    press_mic(&rig, &pane, &shown);
    until_screen(
        &rig,
        &pane,
        "the click explains the unrecognized pane state",
        |s| {
            let panel = s
                .lines()
                .filter_map(|row| row.rsplit_once(['│', '┃']))
                .map(|(_, row)| row.trim())
                .collect::<Vec<_>>()
                .join(" ");
            panel.contains(REFUSAL)
        },
    );
    assert!(
        rig.wire().is_empty(),
        "an unrecognized state receives no input"
    );
    untouched(&rig, &sibling);
    untouched(&rig, &api);
}

#[test]
fn no_warmup_leaves_the_two_probe_spaces_untouched() {
    on_a_live_hold("voice-no-warmup", probe_without_a_warmup);
}

fn probe_without_a_warmup(tag: &str) -> Result<(), Lapsed> {
    let idle = composer_cursor(IDLE, 3);
    let rig = orchestrator(tag, "claude", &idle);
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "the idle control is visible", |s| {
        status(s, "unknown")
    });
    // With voice off, the two Spaces look blank in capture-pane -p. The
    // cursor is two cells later. Even this positive cursor witness may
    // not authorize a destructive key in the notice-only controller.
    rig.arm_frame("onwarm", &composer_cursor(&with_draft("  "), 5));
    press_mic(&rig, &pane, &shown);
    held_report(
        &rig,
        &pane,
        &shown,
        "start reports no warmup",
        "claude showed no hold warmup; two spaces may stay in the orchestrator input",
    )?;
    assert!(rig.transitions().contains("onwarm\n"));
    assert_eq!(rig.wire(), b"  ", "only the probe Spaces");
    assert!(
        rig.submitted().is_empty(),
        "nothing reaches Claude as a turn"
    );
    untouched(&rig, &api);
    Ok(())
}

/// The refusal of a start whose two probe Spaces both went out. A start that
/// missed a bound before the second one probed nothing: the app names the slow
/// read, or one Space is all the pane received.
fn refused_after_the_probe(rig: &Rig, pane: &str, before: &str, why: &str) -> Result<(), Lapsed> {
    let [refused, slow, _] = LAPSED;
    assert_eq!(hold_lapsed(before), None);
    let screen = until_screen(rig, pane, why, |screen| {
        let panel = panel_text(screen);
        panel.contains(refused) || panel.contains(slow)
    });
    if panel_text(&screen).contains(slow) {
        return Err(lapse(rig, slow));
    }
    let wire = rig.wire();
    if wire == b" " {
        return Err(lapse(rig, refused));
    }
    assert_eq!(wire, b"  ", "only the two probe Spaces reached the pane");
    Ok(())
}

#[test]
fn a_changed_composer_during_the_probe_receives_no_cleanup_or_more_space() {
    on_a_live_hold("voice-probe-edit", probe_beside_a_foreign_draft);
}

fn probe_beside_a_foreign_draft(tag: &str) -> Result<(), Lapsed> {
    let idle = composer_cursor(IDLE, 3);
    let rig = orchestrator(tag, "claude", &idle);
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "the idle control is visible", |s| {
        status(s, "unknown")
    });
    let foreign = "Owner edited during the probe.";
    rig.arm_frame(
        "onwarm",
        &composer_cursor(&with_draft(foreign), foreign.len() + 3),
    );
    press_mic(&rig, &pane, &shown);
    refused_after_the_probe(&rig, &pane, &shown, "start reports the changed composer")?;
    assert!(pane_frame(&rig, &rig.pane).contains(foreign));
    untouched(&rig, &api);
    Ok(())
}

#[test]
fn a_probe_with_no_cursor_advance_never_clears_an_apparently_empty_box() {
    on_a_live_hold("voice-probe-swallowed", probe_without_a_cursor_advance);
}

fn probe_without_a_cursor_advance(tag: &str) -> Result<(), Lapsed> {
    let idle = composer_cursor(IDLE, 3);
    let rig = orchestrator(tag, "claude", &idle);
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "the idle control is visible", |s| {
        status(s, "unknown")
    });
    rig.arm_frame("onwarm", &idle);
    press_mic(&rig, &pane, &shown);
    refused_after_the_probe(&rig, &pane, &shown, "start reports an unproved probe")?;
    untouched(&rig, &api);
    Ok(())
}

#[test]
fn a_lapsed_hold_leaves_a_wrapped_insert_unsent_in_claude() {
    on_a_live_hold("voice-wrapped", wrapped_insert_after_a_lapsed_hold);
}

fn wrapped_insert_after_a_lapsed_hold(tag: &str) -> Result<(), Lapsed> {
    let idle = composer_cursor(IDLE, 3);
    let rig = orchestrator(tag, "claude", &idle);
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    checked(&rig, &["send-keys", "-t", &pane, "Enter"]);
    until_screen(&rig, &pane, "the owner is editing the panel draft", |s| {
        s.contains("Enter sends")
    });
    input(&rig, &pane, PRIOR_DRAFT);
    let shown = until_screen(&rig, &pane, "the idle control is visible", |s| {
        status(s, "unknown") && s.contains(PRIOR_DRAFT)
    });
    // The first repeat draws a label without a waveform. That frame still
    // blocks delivery and cannot authorize another Space.
    let label_only = HOLD.replacen('▁', "", 1);
    arm_voice_start(&rig, HOLD);
    rig.arm_frame("onrepeat", &label_only);
    press_mic(&rig, &pane, &shown);
    hold_spaces(&rig, &pane, 6)?;
    until_held(
        &rig,
        &pane,
        &rig.pane,
        "label-only frame after a repeat",
        |s| s.contains("listening…") && !s.contains('▁'),
    )?;
    redraw_voice_frame(&rig, TRANSCRIBING);
    let processing = held_report(
        &rig,
        &pane,
        &shown,
        "the controller sees the actual Transcribing label before the insert",
        SETTLING,
    )?;
    assert!(!processing.contains(UNSENT_NOTICE));
    // This row is short of the border, yet the next word does not fit.
    // Display rows cannot distinguish a dropped separator from a newline.
    let first = "x".repeat(145);
    let second = "Donaudampfschifffahrtsgesellschaft";
    let wrapped = with_draft(&format!("{first}\n  {second}"));
    redraw_voice_frame(&rig, &wrapped);
    let reported = voice_report(
        &rig,
        &pane,
        &processing,
        "the notice explains where the text is",
        UNSENT_NOTICE,
    );
    let draft_before = shown
        .lines()
        .rev()
        .take(3)
        .find(|row| row.contains(PRIOR_DRAFT))
        .expect("the panel draft before the click");
    let draft = reported.lines().rev().take(3);
    assert!(draft.clone().any(|row| row == draft_before));
    assert!(draft.into_iter().all(|row| !row.contains(second)));
    assert_eq!(rig.wire(), b"      ", "no repeat, clear, paste or Enter");
    let source = pane_frame(&rig, &rig.pane);
    assert!(source.contains(&first) && source.contains(second));
    assert!(rig.submitted().is_empty(), "the remote draft stays unsent");
    untouched(&rig, &api);
    Ok(())
}

/// The second click's acknowledgement on a live hold, or the lapse that
/// ended the hold before the click could stop it. The frame keeps showing
/// the hold either way, so only the app's own lines tell the two apart.
fn stop_on_the_holding_frame(rig: &Rig, pane: &str) -> Result<String, Lapsed> {
    before_the_next_read(std::time::Instant::now());
    let idle = until_screen(rig, pane, "the proved idle mic is visible", |screen| {
        status(screen, "unknown")
    });
    arm_voice_start(rig, HOLD);
    press_mic(rig, pane, &idle);
    hold_spaces(rig, pane, 6)?;
    let recording = until_held(rig, pane, pane, "the mic shows the live hold", |screen| {
        status(screen, "recording")
    })?;
    press_mic(rig, pane, &recording);
    held_report(
        rig,
        pane,
        &recording,
        "the second click acknowledges stop while the frame still shows Holding",
        "dictation: stopping",
    )
}

fn assert_no_unsent_claim(screen: &str) {
    assert!(!screen.contains(UNSENT_NOTICE), "{screen}");
    assert!(
        !screen.to_lowercase().contains("nothing was sent"),
        "the result only describes what the app observed: {screen}"
    );
}

#[test]
fn an_empty_result_reports_only_that_no_text_is_visible() {
    on_a_live_hold("voice-empty-result", empty_result_after_a_stop);
}

fn empty_result_after_a_stop(tag: &str) -> Result<(), Lapsed> {
    let idle = composer_cursor(IDLE, 3);
    let rig = orchestrator(tag, "claude", &idle);
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let stopped = stop_on_the_holding_frame(&rig, &pane)?;
    let wire = rig.wire();
    redraw_voice_frame(&rig, TRANSCRIBING);
    let processing = held_report(
        &rig,
        &pane,
        &stopped,
        "the controller observes Transcribing before the empty result",
        SETTLING,
    )?;
    redraw_voice_frame(&rig, &idle);
    let result = voice_report(
        &rig,
        &pane,
        &processing,
        "the empty result only reports the observed input",
        "no text is visible in the orchestrator input",
    );
    assert_no_unsent_claim(&result);
    assert_eq!(
        rig.wire(),
        wire,
        "the empty-result observation sends no key"
    );
    assert!(rig.submitted().is_empty());
    untouched(&rig, &api);
    Ok(())
}

#[test]
fn a_foreign_draft_without_transcribing_reports_an_unproved_result() {
    on_a_live_hold("voice-unproved-result", foreign_draft_after_a_stop);
}

fn foreign_draft_after_a_stop(tag: &str) -> Result<(), Lapsed> {
    const FOREIGN: &str = "Text typed directly in Claude.";
    let rig = orchestrator(tag, "claude", &composer_cursor(IDLE, 3));
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let stopped = stop_on_the_holding_frame(&rig, &pane)?;
    let wire = rig.wire();
    // A lapse says the line this test expects of the settle: the settle must
    // still run on its client when the foreign draft appears.
    owned_child(&rig, &pane, "the stopped hold settles on its client")?;
    redraw_voice_frame(&rig, &with_draft(FOREIGN));
    let result = voice_report(
        &rig,
        &pane,
        &stopped,
        "the foreign draft without Transcribing receives an unproved result",
        "ae could not verify the result",
    );
    assert!(result.contains("check the orchestrator input"));
    assert_no_unsent_claim(&result);
    assert_eq!(rig.wire(), wire, "the unproved result sends no key");
    assert!(pane_frame(&rig, &rig.pane).contains(FOREIGN));
    assert!(rig.submitted().is_empty());
    untouched(&rig, &api);
    Ok(())
}

#[test]
fn the_mic_explains_an_older_launch_without_voice_proof() {
    const DECISION_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
    const MISSING_PROOF: &str = "this launch lacks ae's hold-mode dictation proof";
    let rig = orchestrator("voice-old-launch", "claude", &composer_cursor(IDLE, 3));
    let meta = fs::read_to_string(rig.dir.join("meta")).expect("private launch metadata");
    assert!(meta.lines().any(|row| row.starts_with("launch_id.main=")));
    assert!(!meta.lines().any(|row| row.starts_with("voice.main=")));
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "the older launch has a mic", |s| {
        status(s, "unknown")
    });
    assert!(!shown.contains(MISSING_PROOF));
    arm_voice_start(&rig, HOLD);
    press_mic(&rig, &pane, &shown);
    assert!(
        await_evidence(DECISION_WAIT, || {
            let screen = pane_frame(&rig, &pane);
            (screen.contains(MISSING_PROOF) || status(&screen, "recording")).then_some(())
        })
        .is_some(),
        "the click must refuse or show recording within ten seconds:\n{}",
        pane_frame(&rig, &pane)
    );
    assert!(rig.wire().is_empty(), "the older launch receives no bytes");
    let reported = voice_report(
        &rig,
        &pane,
        &shown,
        "the click reports the missing hold proof",
        "refused: this launch lacks ae's hold-mode dictation proof (docs/app.md)",
    );
    assert!(
        reported.lines().skip(1).all(|row| {
            shown.lines().any(|prior| prior == row) || !row.to_lowercase().contains("relaunch")
        }),
        "the click does not claim a relaunch fixes an unproved launch"
    );
    untouched(&rig, &api);
}

#[derive(Clone, Copy)]
enum ManagedNode {
    File,
    Directory,
    OnAttach,
}

fn managed_policy_on_attach(rig: &Rig, root: &std::path::Path) -> String {
    use std::os::unix::fs::PermissionsExt as _;

    // Only the private control-mode attach creates the node. The panel's
    // preflight has already passed. Every command still reaches real tmux.
    const WRAPPER: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Cwd qw(abs_path);
my $private = 0;
for (my $i = 0; $i + 1 < @ARGV; ++$i) {
    $private = 1 if $ARGV[$i] eq '-S'
        && (abs_path($ARGV[$i + 1]) // '') eq $ENV{D54_POLICY_SOCKET};
}
if ($private && (grep { $_ eq '-C' } @ARGV) && (grep { $_ eq 'attach-session' } @ARGV)) {
    open my $policy, '>', $ENV{D54_POLICY_NODE} or die "managed node: $!";
    print {$policy} "not JSON";
    close $policy or die "close managed node: $!";
}
exec {$ENV{D54_POLICY_TMUX}} $ENV{D54_POLICY_TMUX}, @ARGV;
die "forward tmux: $!";
"#;

    let path = std::env::var_os("PATH").expect("fixture PATH");
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("tmux"))
        .find(|file| file.is_file())
        .expect("real tmux executable");
    let bin = rig.scratch.join("policy-wrapper");
    fs::create_dir(&bin).expect("private tmux wrapper directory");
    let wrapper = bin.join("tmux");
    fs::write(&wrapper, WRAPPER).expect("policy wrapper");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("wrapper executable");
    crate::warm::script(&wrapper);
    let node = root.join("managed-settings.json");
    let socket = rig.sock.canonicalize().expect("private socket");
    for (name, value) in [
        ("D54_POLICY_TMUX", real.display().to_string()),
        ("D54_POLICY_SOCKET", socket.display().to_string()),
        ("D54_POLICY_NODE", node.display().to_string()),
    ] {
        checked(rig, &["set-environment", "-t", "=api:", name, &value]);
    }
    // An unattached new-window client can supply its own PATH. Set the
    // wrapper on the app's explicit env command instead.
    format!("PATH={}:{}", bin.display(), path.to_string_lossy())
}

fn assert_managed_policy_refusal(tag: &str, node: ManagedNode) {
    on_a_live_hold(tag, |run| managed_policy_refusal(run, node));
}

fn managed_policy_refusal(tag: &str, node: ManagedNode) -> Result<(), Lapsed> {
    const NOTICE: &str = "managed claude settings present; ae cannot prove the dictation stays unsent; no key was sent";

    let rig = orchestrator(tag, "claude", &composer_cursor(IDLE, 3));
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let root = rig.scratch.join("managed-policy");
    fs::create_dir(&root).expect("private checkout policy root");
    let wrapper = match node {
        ManagedNode::File => {
            fs::write(root.join("managed-settings.json"), b"not JSON")
                .expect("the policy file need only exist");
            None
        }
        ManagedNode::Directory => {
            fs::create_dir(root.join("managed-settings.d"))
                .expect("the policy directory need only exist");
            None
        }
        ManagedNode::OnAttach => Some(managed_policy_on_attach(&rig, &root)),
    };
    checked(
        &rig,
        &[
            "set-environment",
            "-t",
            "=api:",
            "AE_TEST_CLAUDE_MANAGED_DIR",
            root.to_str().expect("private scratch path"),
        ],
    );
    let pane = match wrapper.as_deref() {
        Some(path) => app_env(&rig, "api", &[path]),
        None => app(&rig, "api"),
    };
    let shown = until_screen(&rig, &pane, "the fully proved idle mic is visible", |s| {
        status(s, "unknown")
    });
    let attachment = [
        "display-message",
        "-p",
        "-t",
        "=orchestrator:",
        "#{session_last_attached}",
    ];
    let before = checked(&rig, &attachment);
    arm_voice_start(&rig, HOLD);
    press_mic(&rig, &pane, &shown);
    let outcome = until_held(
        &rig,
        &pane,
        &pane,
        "the click reaches a policy decision",
        |s| {
            s.to_lowercase().contains("managed claude settings present")
                || !voice_wire(&rig).is_empty()
        },
    )
    .inspect_err(|_| assert!(rig.wire().is_empty(), "a lapsed attempt sent a key"))?;
    if matches!(node, ManagedNode::OnAttach) {
        assert!(
            root.join("managed-settings.json").is_file(),
            "the attach wrapper created the policy before the decision"
        );
    }
    assert!(
        rig.wire().is_empty(),
        "managed policy must refuse before the probe: {outcome}"
    );
    voice_report(
        &rig,
        &pane,
        &shown,
        "the click explains the refusal",
        NOTICE,
    );
    let after = checked(&rig, &attachment);
    if matches!(node, ManagedNode::OnAttach) {
        assert_ne!(after, before, "the control client attached before refusal");
    } else {
        assert_eq!(
            after, before,
            "policy refusal precedes a control client attach"
        );
    }
    assert!(
        fs::read(&rig.received)
            .expect("private submission receipt")
            .is_empty(),
        "no input was submitted"
    );
    untouched(&rig, &api);
    Ok(())
}

#[test]
fn managed_claude_settings_file_refuses_the_probe() {
    assert_managed_policy_refusal("d54-managed-file", ManagedNode::File);
}

#[test]
fn managed_claude_drop_in_directory_refuses_the_probe() {
    assert_managed_policy_refusal("d54-managed-dir", ManagedNode::Directory);
}

#[test]
fn managed_claude_settings_appearing_at_attach_refuse_the_probe() {
    assert_managed_policy_refusal("d54-managed-late", ManagedNode::OnAttach);
}

#[test]
fn a_failed_hook_preflight_refuses_even_with_complete_output() {
    use std::os::unix::fs::PermissionsExt as _;

    const WRAPPER: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Cwd qw(abs_path);
my $private = 0;
for (my $i = 0; $i + 1 < @ARGV; ++$i) {
    $private = 1 if $ARGV[$i] eq '-S'
        && (abs_path($ARGV[$i + 1]) // '') eq $ENV{D54_HOOK_SOCKET};
}
sub mark {
    open my $file, '>', $_[0] or die "hook marker: $!";
    close $file or die "close hook marker: $!";
}
my $real = $ENV{D54_HOOK_TMUX};
if ($private && (grep { $_ eq 'show-hooks' } @ARGV)) {
    system {$real} $real, @ARGV;
    die "real hook read failed" if $? != 0;
    mark($ENV{D54_HOOK_READ});
    exit 67;
}
if ($private && (grep { $_ eq '-C' } @ARGV) && (grep { $_ eq 'attach-session' } @ARGV)) {
    mark($ENV{D54_HOOK_ATTACH});
}
exec {$real} $real, @ARGV;
die "forward tmux: $!";
"#;
    const REFUSAL: &str =
        "refused: dictation cannot attach safely with these tmux hooks (docs/app.md)";

    let rig = orchestrator("voice-hook-status", "claude", &composer_cursor(IDLE, 3));
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let path = std::env::var_os("PATH").expect("fixture PATH");
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("tmux"))
        .find(|file| file.is_file())
        .expect("real tmux executable");
    let bin = rig.scratch.join("hook-wrapper");
    fs::create_dir(&bin).expect("private tmux wrapper directory");
    let wrapper = bin.join("tmux");
    fs::write(&wrapper, WRAPPER).expect("hook wrapper");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("wrapper executable");
    crate::warm::script(&wrapper);
    let receipt = rig.scratch.join("hook-read");
    let attach = rig.scratch.join("hook-attach");
    let socket = rig.sock.canonicalize().expect("private socket");
    let pane = app_env(
        &rig,
        "api",
        &[
            &format!("PATH={}:{}", bin.display(), path.to_string_lossy()),
            &format!("D54_HOOK_TMUX={}", real.display()),
            &format!("D54_HOOK_SOCKET={}", socket.display()),
            &format!("D54_HOOK_READ={}", receipt.display()),
            &format!("D54_HOOK_ATTACH={}", attach.display()),
        ],
    );
    let shown = until_screen(&rig, &pane, "the fully proved idle mic is visible", |s| {
        status(s, "unknown")
    });
    press_mic(&rig, &pane, &shown);
    until_screen(&rig, &pane, "the hook read reaches a decision", |s| {
        s.contains("dictation cannot attach safely") || attach.is_file()
    });
    assert!(
        receipt.is_file(),
        "the wrapper forwarded the complete hook read"
    );
    assert!(
        !attach.exists(),
        "a failed hook read cannot start a sidecar"
    );
    assert!(rig.wire().is_empty(), "the pane receives no bytes");
    voice_report(&rig, &pane, &shown, "the hook-read refusal", REFUSAL);
    untouched(&rig, &api);
}

#[test]
fn a_same_name_replacement_does_not_inherit_the_drawn_control() {
    let rig = orchestrator("voice-replaced", "claude", IDLE);
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let off = until_screen(&rig, &pane, "idle is unknown before any voice input", |s| {
        status(s, "unknown")
    });
    let gate = crate::app_writer_spec::Hold::new(&rig.scratch.join("gates"), "@app-keys");
    press_mic(&rig, &pane, &off);
    gate.held();
    seal(&rig, "99999999-1111-4111-8111-111111111111");
    drop(gate);
    until_screen(&rig, &pane, "the held panel sees the replacement", |s| {
        s.to_lowercase().contains("replaced")
    });
    assert!(rig.wire().is_empty(), "the replacement receives no bytes");
    untouched(&rig, &api);
}

#[test]
fn mic_refuses_a_tap_mode_pane_without_a_bound_hold_override_before_any_key() {
    let rig = orchestrator("voice-tap-mode", "claude", &composer_cursor(IDLE, 3));
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "idle has no positive voice hint", |s| {
        status(s, "unknown")
    });

    // The user file permits hold mode. A later local settings file has higher
    // precedence and denies it, even while the drawn app frame is unchanged.
    let workspace = rig.scratch.join(".claude");
    fs::create_dir(&workspace).expect("private project settings");
    fs::write(
        workspace.join("settings.local.json"),
        r#"{"voice":{"enabled":true,"mode":"tap","autoSubmit":false}}"#,
    )
    .expect("higher precedence tap override");
    let mut meta = fs::read_to_string(rig.dir.join("meta")).expect("role meta");
    meta.push_str("voice.main=tok-before-relaunch\n");
    fs::write(rig.dir.join("meta"), meta).expect("stale launch proof");
    press_mic(&rig, &pane, &shown);
    let reported = voice_report(
        &rig,
        &pane,
        &shown,
        "the click reports the missing hold proof",
        "refused: this launch lacks ae's hold-mode dictation proof (docs/app.md)",
    );
    assert!(
        reported.lines().skip(1).all(|row| {
            shown.lines().any(|prior| prior == row) || !row.to_lowercase().contains("relaunch")
        }),
        "the click does not claim a relaunch fixes an unproved launch"
    );
    rig.frame_barrier();
    assert!(rig.wire().is_empty(), "a tap-mode seat receives no key");
    untouched(&rig, &api);
}

#[test]
fn mic_leaves_an_existing_composer_draft_intact() {
    let rig = orchestrator(
        "voice-occupied",
        "claude",
        &with_draft("My existing draft."),
    );
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "mic is shown next to the proved pane", |s| {
        mic(panel_header(s)).is_some()
    });
    press_mic(&rig, &pane, &shown);
    until_screen(
        &rig,
        &pane,
        "start explains why a pre-existing draft blocks it",
        |s| {
            s.lines().skip(1).any(|row| {
                let row = row.to_lowercase();
                row.contains("composer") || row.contains("draft")
            })
        },
    );
    rig.frame_barrier();
    assert!(
        rig.wire().is_empty(),
        "no voice probe or cleanup touches owner text"
    );
    assert!(pane_frame(&rig, &rig.pane).contains("My existing draft."));
    untouched(&rig, &api);
}

#[test]
fn an_empty_composer_in_a_busy_frame_does_not_start_hold() {
    let busy = include_str!("../../fixtures/harness-state/claude-busy-167x40.txt");
    let rig = orchestrator("voice-busy", "claude", &composer_cursor(busy, 3));
    record_hold_launch(&rig);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let shown = until_screen(&rig, &pane, "mic is shown next to the proved pane", |s| {
        mic(panel_header(s)).is_some()
    });
    press_mic(&rig, &pane, &shown);
    until_screen(&rig, &pane, "the mic reports that Claude is busy", |s| {
        s.lines().skip(1).any(|row| {
            let row = row.to_lowercase();
            row.contains("busy") || row.contains("idle") || row.contains("ready")
        })
    });
    rig.frame_barrier();
    assert!(rig.wire().is_empty(), "a busy Claude receives no voice key");
    untouched(&rig, &api);
}

fn disabled_mic(tool: &str, frame: &str) {
    let rig = orchestrator(&format!("voice-{tool}"), tool, frame);
    let api = rig_world(&rig).session("api", "tui", "");
    let pane = app(&rig, "api");
    let disabled = until_screen(
        &rig,
        &pane,
        "the unsupported tool still has a mic symbol",
        |s| mic(panel_header(s)).is_some(),
    );
    assert!(
        !status(&disabled, "unknown"),
        "the disabled header is distinct from the usable unknown state"
    );
    press_mic(&rig, &pane, &disabled);
    until_screen(
        &rig,
        &pane,
        "the tool exposes its no-dictation reason",
        |s| {
            s.lines().any(|line| {
                let line = line.to_lowercase();
                line.contains("dictation")
                    && (line.contains(tool)
                        || line.contains("unsupported")
                        || line.contains("unavailable"))
            })
        },
    );
    assert!(
        rig.wire().is_empty(),
        "the disabled control sends no {tool} key"
    );
    untouched(&rig, &api);
}

#[test]
fn codex_mic_is_drawn_disabled_with_a_reason() {
    disabled_mic(
        "codex",
        include_str!("../../fixtures/codex-composer/codex-idle-0.155.1-200x40.esc"),
    );
}

#[test]
fn opencode_mic_is_drawn_disabled_with_a_reason() {
    disabled_mic(
        "opencode",
        include_str!("../../fixtures/runtime-identity/opencode-composed-plain-80x24.txt"),
    );
}

#[test]
fn grok_mic_is_drawn_disabled_with_a_reason() {
    disabled_mic(
        "grok",
        include_str!("../../fixtures/runtime-identity/grok-transcript-only.txt"),
    );
}

fn dictation_children(rig: &Rig) -> Vec<u32> {
    checked(
        rig,
        &[
            "list-clients",
            "-F",
            "#{client_control_mode}|#{client_termname}|#{session_name}|#{client_pid}",
        ],
    )
    .lines()
    .filter_map(|row| row.strip_prefix("1|ae-dictation|orchestrator|"))
    .map(|pid| pid.parse().expect("private control-client PID"))
    .collect()
}

/// The dictation's one control client, or the lapse that took it.
fn owned_child(rig: &Rig, pane: &str, why: &str) -> Result<u32, Lapsed> {
    let pids = dictation_children(rig);
    if pids.is_empty() {
        return Err(reported_lapse(rig, pane, why));
    }
    assert_eq!(pids.len(), 1, "{why}: {pids:?}");
    Ok(pids[0])
}

fn start_owned_dictation(rig: &Rig) -> Result<(String, String, u32), Lapsed> {
    const START_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
    record_hold_launch(rig);
    let _api = rig_world(rig).session("api", "tui", "");
    let pane = app(rig, "api");
    before_the_next_read(std::time::Instant::now());
    let idle = until_screen(
        rig,
        &pane,
        "the panel renders its passive idle mic",
        |screen| status(screen, "unknown"),
    );
    assert!(
        dictation_children(rig).is_empty(),
        "idle panel reads must not attach a control client"
    );
    arm_voice_start(rig, HOLD);
    press_mic(rig, &pane, &idle);
    let holding = |screen: &str| {
        status(screen, "recording") && screen.contains("dictation: recording; click the mic")
    };
    let recording = await_evidence(START_WAIT, || {
        let screen = pane_frame(rig, &pane);
        let refused = [
            "the panel no longer shows that orchestrator",
            "pane changed while ae checked it",
            "dictation could not prove the orchestrator's pane",
        ]
        .into_iter()
        .any(|message| screen.contains(message));
        if refused {
            return Some(Ok(screen));
        }
        // A lapse leaves both witnesses of `holding` on the screen.
        if let Some(line) = hold_lapsed(&screen) {
            return Some(Err(lapse(rig, line)));
        }
        (holding(&screen) && voice_wire(rig).len() >= 6).then_some(Ok(screen))
    })
    .unwrap_or_else(|| {
        panic!(
            "the mic must reach a startup outcome within ten seconds:\n{}",
            pane_frame(rig, &pane)
        )
    })?;
    assert!(
        holding(&recording),
        "the unchanged panel and pane must keep the recording live:\n{recording}"
    );
    let pid = owned_child(rig, &pane, "one owned child while holding")?;
    let wire = rig.wire();
    assert!(
        wire.len() >= 6 && wire.iter().all(|byte| *byte == b' '),
        "the live hold receives only Spaces, including a repeat: {wire:?}"
    );
    Ok((pane, recording, pid))
}

#[test]
fn the_mic_refuses_another_delivery_holding_the_panes_send_lock() {
    let rig = orchestrator("voice-locked", "claude", &composer_cursor(IDLE, 3));
    assert_mic_lock_refusal(&rig, |screen| status(screen, "recording"));
}

#[test]
fn the_mic_takes_the_send_lock_before_reading_the_composer() {
    let rig = orchestrator("voice-lock-before-read", "claude", &with_draft(PRIOR_DRAFT));
    assert_mic_lock_refusal(&rig, |screen| {
        screen.contains("dictation starts only on an empty composer")
    });
}

fn assert_mic_lock_refusal(rig: &Rig, wrong_reason: impl Fn(&str) -> bool) {
    const REFUSAL: &str = "another delivery to the orchestrator is in flight";
    record_hold_launch(rig);
    let _api = rig_world(rig).session("api", "tui", "");
    let pane = app(rig, "api");
    let idle = until_screen(rig, &pane, "setup: the proved mic is visible", |screen| {
        status(screen, "unknown")
    });
    assert!(!idle.contains(REFUSAL));
    let lock = rig.send_lock_path();
    fs::create_dir_all(lock.parent().expect("the existing send-lock directory"))
        .expect("prepare the send-lock directory");
    let _held = ae::store::lock(&lock, std::time::Duration::ZERO).expect("a competing delivery");
    let last_attached = [
        "display-message",
        "-p",
        "-t",
        "=orchestrator:",
        "#{session_last_attached}",
    ];
    // The fixture never attaches an orchestrator client. A change here
    // reveals even a sidecar that already detached by the time we read.
    let before = checked(rig, &last_attached);
    arm_voice_start(rig, HOLD);
    press_mic(rig, &pane, &idle);
    let result = until_screen(rig, &pane, "the mic answers the click", |screen| {
        screen.contains(REFUSAL) || wrong_reason(screen)
    });
    assert!(
        result.contains(REFUSAL),
        "the held send lock must win:\n{result}"
    );
    assert_eq!(rig.wire(), b"", "a refused mic must send no pane bytes");
    assert!(dictation_children(rig).is_empty());
    assert_eq!(checked(rig, &last_attached), before, "no sidecar attached");
}

#[test]
fn the_panel_starts_one_child_and_reaps_it_after_read_only_settle() {
    on_a_live_hold("sidecar-panel-stop", one_child_from_start_to_settle);
}

fn one_child_from_start_to_settle(tag: &str) -> Result<(), Lapsed> {
    const DELIVERY: &str = "A competing send must not touch the dictation.";
    let rig = orchestrator(tag, "claude", &composer_cursor(IDLE, 3));
    let (pane, recording, pid) = start_owned_dictation(&rig)?;
    let lock = rig.send_lock_path();
    if lock_is_free(&lock) {
        let why = "the active worker owns the existing delivery lock";
        return Err(reported_lapse(&rig, &pane, why));
    }
    let mut delivery = super::ae()
        .env("AE_HOME", &rig.scratch)
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.pane)
        .env_remove("AE_SENDER_OVERRIDE")
        .env("AE_SEND_DEFER_SEC", "0")
        .arg(ae::cli::SEND)
        .arg(&rig.dir)
        .args(["tui", DELIVERY])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("start a real send helper while the hold is active");
    assert!(
        await_evidence(PANE_WAIT, || {
            fs::read_dir(rig.dir.join("messages"))
                .ok()?
                .flatten()
                .any(|entry| fs::read_to_string(entry.path()).is_ok_and(|s| s.contains(DELIVERY)))
                .then_some(())
        })
        .is_some(),
        "the competing send must reach delivery admission"
    );
    if let Some(status) = delivery.try_wait().expect("observe the delivery") {
        assert!(!status.success(), "the admitted delivery cannot send");
    }
    assert!(rig.wire().iter().all(|key| *key == b' '));
    press_mic(&rig, &pane, &recording);
    let stopped = held_report(
        &rig,
        &pane,
        &recording,
        "stop acknowledges the write fence",
        "dictation: stopping",
    )?;
    let wire = rig.wire();
    redraw_voice_frame(&rig, TRANSCRIBING);
    let processing = held_report(
        &rig,
        &pane,
        &stopped,
        "the worker enters read-only settle",
        SETTLING,
    )?;
    assert_eq!(
        dictation_children(&rig),
        [pid],
        "settle uses the same owned child"
    );
    assert!(!lock_is_free(&lock), "settle retains the delivery lock");
    let cells = ratatui_core::text::Span::raw(WORDS).width();
    redraw_voice_frame(&rig, &composer_cursor(&with_draft(WORDS), cells + 3));
    voice_report(
        &rig,
        &pane,
        &processing,
        "settle leaves the result in Claude",
        UNSENT_NOTICE,
    );
    assert!(
        await_evidence(PANE_WAIT, || dictation_children(&rig)
            .is_empty()
            .then_some(()))
        .is_some(),
        "the finished controller must leave no attached client"
    );
    let outcome = crate::cli::bounded(delivery, PANE_WAIT).expect("the waiting delivery finishes");
    assert!(
        !outcome.status.success(),
        "the visible dictation is a draft"
    );
    let why = String::from_utf8_lossy(&outcome.stderr);
    assert!(
        why.contains("composer occupied") || why.contains("Claude dictation"),
        "{why}"
    );
    assert!(
        lock_is_free(&lock),
        "the reaped worker and the finished delivery leave the lock free"
    );
    assert_eq!(rig.wire(), wire, "the read-only settle sent no key");
    assert!(rig.submitted().is_empty());
    Ok(())
}

#[test]
fn normal_app_exit_during_hold_removes_the_owned_client() {
    on_a_live_hold("sidecar-panel-quit", app_exit_during_a_hold);
}

fn app_exit_during_a_hold(tag: &str) -> Result<(), Lapsed> {
    let rig = orchestrator(tag, "claude", &composer_cursor(IDLE, 3));
    let (pane, _, _) = start_owned_dictation(&rig)?;
    input(&rig, &pane, "O");
    input(&rig, &pane, "qq");
    assert!(
        await_evidence(PANE_WAIT, || {
            let app_closed = !rig.tmux(&["capture-pane", "-p", "-t", &pane]).0;
            (app_closed && dictation_children(&rig).is_empty()).then_some(())
        })
        .is_some(),
        "the app must exit and leave no sidecar attached to the proved pane"
    );
    assert!(rig.wire().iter().all(|key| *key == b' '));
    assert!(rig.submitted().is_empty());
    Ok(())
}

#[test]
fn quitting_during_transcribing_reaps_the_client_and_releases_the_lock() {
    on_a_live_hold("sidecar-quit-settle", app_exit_during_the_settle);
}

fn app_exit_during_the_settle(tag: &str) -> Result<(), Lapsed> {
    // The settle deadline is 15 seconds. Quitting must interrupt it.
    const QUIT_WAIT: std::time::Duration = std::time::Duration::from_secs(4);
    let rig = orchestrator(tag, "claude", &composer_cursor(IDLE, 3));
    let (pane, recording, pid) = start_owned_dictation(&rig)?;
    press_mic(&rig, &pane, &recording);
    let stopped = held_report(
        &rig,
        &pane,
        &recording,
        "stop acknowledges the write fence",
        "dictation: stopping",
    )?;
    let wire = rig.wire();
    redraw_voice_frame(&rig, TRANSCRIBING);
    held_report(
        &rig,
        &pane,
        &stopped,
        "the worker enters read-only settle",
        SETTLING,
    )?;
    let lock = rig.send_lock_path();
    assert_eq!(dictation_children(&rig), [pid]);
    assert!(!lock_is_free(&lock), "settle still owns the delivery lock");

    input(&rig, &pane, "O");
    input(&rig, &pane, "qq");
    assert!(
        await_evidence(QUIT_WAIT, || {
            let app_closed = !rig.tmux(&["capture-pane", "-p", "-t", &pane]).0;
            (app_closed && dictation_children(&rig).is_empty() && lock_is_free(&lock)).then_some(())
        })
        .is_some(),
        "quitting must reap the settling client and release the lock within four seconds"
    );
    assert_eq!(rig.wire(), wire, "settling and quitting send no keys");
    assert!(rig.submitted().is_empty());
    Ok(())
}
