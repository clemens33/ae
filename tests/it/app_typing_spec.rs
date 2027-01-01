//! Frozen apptype acceptance: brief R1–R7, P1–P4 and accepted critique.
//! Oracles are literal fixture bytes, captured terminal cells and the public
//! help. Reuses the private Settings rig; no new process or environment door.

use crate::app_mode::writing;
use crate::draftclaim_spec::{assert_no_kept_draft, draft_bodies, offer_shown};
use std::fs;
use std::time::{Duration, Instant};

use super::{FRAME, Rig, WAIT, quote};

const FINISH: Duration = Duration::from_secs(40);

/// The existing direct-send defer door, set in the private session environment.
const SHORT_DEFER: &str = "8";

fn open(tag: &str) -> (Rig, String) {
    let rig = Rig::new(tag);
    let (pane, _) = rig.direct(300, 60, &rig.root.join("config"));
    rig.ready(&pane);
    (rig, pane)
}

fn open_short_defer(tag: &str) -> (Rig, String) {
    let rig = Rig::new(tag);
    rig.tmux(&[
        "set-environment",
        "-t",
        &rig.name,
        "AE_SEND_DEFER_SEC",
        SHORT_DEFER,
    ]);
    let (pane, _) = rig.direct(300, 60, &rig.root.join("config"));
    rig.ready(&pane);

    // Keep the settings transcript at startup. At Send the same seat is an
    // unmodelled AGY pane with a measured human-only prompt, which gives one
    // real direct refusal instead of waiting on an unreadable modelled box.
    let control = rig.root.join("control");
    fs::write(
        &control,
        include_bytes!("../fixtures/agy-composer/agy-trust-modal-frame.txt"),
    )
    .expect("recorded human-only prompt");
    let command = format!(
        "exec perl {} {} {} 400 agy 0 frame {}",
        quote(&rig.root.join("faketui.pl").to_string_lossy()),
        quote(&rig.root.join("received").to_string_lossy()),
        quote(&rig.root.join("enters").to_string_lossy()),
        quote(&control.to_string_lossy()),
    );
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.tool.pane, &command]);
    rig.wait(&rig.tool.pane, WAIT, "AGY fixture drew its prompt", |s| {
        s.contains("Do you trust the contents of this project?")
    });
    let meta = rig.tool.dir.join("meta");
    let recorded = fs::read_to_string(&meta).expect("fixture meta");
    let direct = recorded.replace("agent_bin.main=claude", "agent_bin.main=agy");
    assert_ne!(recorded, direct);
    ae::store::publish_private(&meta, direct.as_bytes()).expect("fixture tool selection");
    (rig, pane)
}

fn target_lock(rig: &Rig) -> fs::File {
    let locks = rig.root.join("sessions/.locks");
    fs::create_dir_all(&locks).expect("fixture target locks");
    let pane = rig.tool.pane.replace('%', "_");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(locks.join(format!("send-lock-{pane}")))
        .expect("fixture target lock");
    lock.try_lock().expect("hold the real delivery attempt");
    lock
}

fn journal(rig: &Rig) -> Vec<u8> {
    fs::read(rig.tool.dir.join("events.jsonl")).expect("private journal")
}

fn alive(rig: &Rig, pane: &str) {
    assert_eq!(
        rig.tmux(&["display-message", "-p", "-t", pane, "#{alternate_on}"])
            .trim(),
        "1",
        "typing leaves the app on its alternate screen"
    );
}

fn selected_stopped(rig: &Rig, pane: &str) {
    rig.stopped("zzzstopped");
    rig.reveal_stopped(pane);
    rig.wait(pane, WAIT, "GUARD stopped card loaded", |s| {
        s.contains("zzzstopped")
    });
    rig.keys(pane, "2");
    rig.wait(pane, WAIT, "GUARD stopped selection", |s| {
        s.contains("read-only") && s.contains("zzzstopped is stopped")
    });
}

#[test]
fn browse_paste_enters_write_with_literal_controls_and_no_action() {
    let (rig, pane) = open("typepaste");
    let before = journal(&rig);
    let seat = rig.screen(&rig.tool.pane);
    let payload = "/close\nq s 9 !\nPASTE-END";
    rig.literal(&pane, &format!("\x1b[200~{payload}\x03\x1b[201~"));
    let shown = rig.wait(&pane, FRAME, "R1 paste becomes a draft", |s| {
        writing(s) && s.contains("PASTE-END")
    });
    assert!(shown.contains("/close") && shown.contains("q s 9 !"));
    alive(&rig, &pane);
    assert_eq!(journal(&rig), before, "paste never executes an action");
    assert_eq!(
        rig.screen(&rig.tool.pane),
        seat,
        "no paste key reaches a seat"
    );
    rig.keys(&pane, "Escape");
    rig.wait(&pane, FRAME, "R1 Esc retains the pasted draft", |s| {
        s.contains("draft kept") && s.contains("PASTE-END")
    });
}

#[test]
fn a_split_paste_preserves_every_fragment_and_the_submitted_literal_bytes() {
    let (rig, pane) = open("typesplit");
    rig.literal(&pane, "\x1b[200~PASTE-FIRST");
    rig.wait(&pane, FRAME, "R1 first fragment enters writing", |s| {
        s.contains("PASTE-FIRST") && writing(s)
    });
    rig.literal(&pane, "\nPASTE-MIDDLE");
    rig.wait(&pane, FRAME, "B1 second read keeps the paste origin", |s| {
        s.contains("PASTE-MIDDLE")
    });
    rig.literal(&pane, "\nPASTE-LAST\x1b[201~");
    rig.wait(&pane, FRAME, "B1 third read preserves the tail", |s| {
        s.contains("PASTE-FIRST") && s.contains("PASTE-MIDDLE") && s.contains("PASTE-LAST")
    });
    assert!(journal(&rig).is_empty(), "no action before explicit Enter");
    rig.keys(&pane, "Enter");
    // S1 migration: admission persists into the writer's OWN record,
    // discovered beside any legacy name (invariants 1, 6).
    let want = b"@lead PASTE-FIRST\nPASTE-MIDDLE\nPASTE-LAST";
    let until = Instant::now() + FRAME;
    while !draft_bodies(&rig.tool.dir).iter().any(|body| body == want) {
        assert!(
            Instant::now() < until,
            "GUARD submit persisted literal draft in the writer's own record; \
             B1 display and submit preserve the whole paste"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn read_only_paste_names_the_refusal_and_never_writes() {
    let (rig, pane) = open("typero");
    selected_stopped(&rig, &pane);
    let home = journal(&rig);
    let stopped = rig.root.join("sessions/zzzstopped");
    rig.literal(&pane, "\x1b[200~q s PASTE-REFUSED\x1b[201~");
    let shown = rig.wait(&pane, FRAME, "R1 one visible paste refusal", |s| {
        s.contains("paste not taken") && s.contains("stopped")
    });
    assert_eq!(shown.matches("paste not taken").count(), 1);
    assert!(!shown.contains("PASTE-REFUSED") && !writing(&shown));
    assert_eq!(journal(&rig), home);
    // S1 migration: no instance kept a draft for the stopped target (inv. 1).
    assert_no_kept_draft(&stopped);
    alive(&rig, &pane);
}

#[test]
fn paste_composes_under_a_live_writer_lease_and_send_waits() {
    let (rig, pane) = open("typepastebusy");
    let witness = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(rig.tool.dir.join(".console-writer.lock"))
        .expect("fixture writer lease");
    witness
        .lock()
        .expect("GUARD another app owns the writer lease");
    rig.literal(&pane, "\x1b[200~BUSY-PASTE\x1b[201~");
    let shown = rig.wait(&pane, FRAME, "S2 held writer lease permits paste", |s| {
        writing(s) && s.contains("BUSY-PASTE")
    });
    assert!(!shown.contains("paste not taken"));
    assert!(journal(&rig).is_empty(), "paste alone never submits");
    let began = Instant::now();
    rig.keys(&pane, "Enter");
    let queued = "queued (0 ahead, waiting: held)";
    let shown = rig.wait(&pane, FRAME, "P2 Send waits on the held lease", |s| {
        writing(s)
            && s.contains(queued)
            && s.lines()
                .rev()
                .nth(1)
                .and_then(|row| row.split_once('│'))
                .is_some_and(|(_, draft)| draft.trim().is_empty())
    });
    assert!(began.elapsed() < FRAME, "submit never waits LOCK_WAIT");
    assert_eq!(shown.matches(queued).count(), 1);
    assert!(journal(&rig).is_empty());
    assert_eq!(draft_bodies(&rig.tool.dir), [b"@lead BUSY-PASTE".to_vec()]);
    rig.literal(&pane, "/close");
    rig.keys(&pane, "Enter");
    rig.wait(&pane, FRAME, "withdrawal returns the pasted draft", |s| {
        writing(s) && s.contains("withdrawn")
    });
    rig.literal(&pane, "-KEPT");
    rig.wait(
        &pane,
        FRAME,
        "the withdrawn draft remains editable during contention",
        |s| writing(s) && s.contains("BUSY-PASTE-KEPT"),
    );
    alive(&rig, &pane);
}

#[test]
fn stopped_hint_offers_the_start_key_without_prefix_h() {
    let (rig, pane) = open("typehint");
    selected_stopped(&rig, &pane);
    let shown = rig.wait(
        &pane,
        FRAME,
        "R4(a) stopped hint names true recovery",
        |s| s.contains("zzzstopped is stopped; s starts it"),
    );
    assert!(
        !shown.contains("prefix h"),
        "stopped hint must not offer the host chat"
    );
}

#[test]
fn q_arms_any_other_key_disarms_and_only_a_second_q_quits() {
    let (rig, pane) = open("typequit");
    rig.literal(&pane, "q");
    rig.wait(&pane, FRAME, "R2 q visibly arms", |s| {
        s.contains("q again to quit")
    });
    alive(&rig, &pane);
    rig.literal(&pane, "x");
    rig.wait(&pane, FRAME, "R2 unbound x disarms", |s| {
        !s.contains("q again to quit")
    });
    rig.literal(&pane, "q");
    rig.wait(&pane, FRAME, "R2 q after another key only arms", |s| {
        s.contains("q again to quit")
    });
    alive(&rig, &pane);
    rig.literal(&pane, "q");
    rig.wait(&pane, FRAME, "R2 second q ends the app", |s| {
        s.contains("ae app closed")
    });
    assert_eq!(
        rig.tmux(&["display-message", "-p", "-t", &pane, "#{alternate_on}"])
            .trim(),
        "0"
    );
}

#[test]
fn q_arm_expires_and_a_late_q_only_arms_again() {
    let (rig, pane) = open("typeexpire");
    rig.literal(&pane, "q");
    rig.wait(&pane, FRAME, "R2 first q arm", |s| {
        s.contains("q again to quit")
    });
    rig.wait(
        &pane,
        Duration::from_secs(4),
        "R2 short arm expires on idle",
        |s| !s.contains("q again to quit"),
    );
    rig.literal(&pane, "q");
    rig.wait(&pane, FRAME, "R2 late q re-arms", |s| {
        s.contains("q again to quit")
    });
    alive(&rig, &pane);
}

#[test]
fn quick_in_one_read_keeps_the_app_up_and_the_old_key_origin_guard() {
    let (rig, pane) = open("typequick");
    let before = journal(&rig);
    let seat = rig.screen(&rig.tool.pane);
    rig.literal(&pane, "quick");
    let shown = rig.wait(&pane, FRAME, "R2 quick keeps the app and B4 guard", |s| {
        writing(s) && s.contains("dropped the keys typed before writing started")
    });
    assert!(!shown.contains("q again to quit"));
    assert_eq!(journal(&rig), before);
    assert_eq!(
        rig.screen(&rig.tool.pane),
        seat,
        "R2 no letters go to a seat"
    );
    alive(&rig, &pane);
}

#[test]
fn quick_key_by_key_keeps_ck_as_the_draft() {
    let (rig, pane) = open("typetyped");
    rig.literal(&pane, "q");
    rig.wait(&pane, FRAME, "R2 q arm", |s| s.contains("q again to quit"));
    rig.literal(&pane, "u");
    rig.wait(&pane, FRAME, "R2 u disarm", |s| {
        !s.contains("q again to quit")
    });
    rig.literal(&pane, "i");
    rig.wait(
        &pane,
        FRAME,
        "GUARD i lease acquired before remaining keys",
        writing,
    );
    rig.literal(&pane, "c");
    rig.literal(&pane, "k");
    rig.wait(
        &pane,
        FRAME,
        "R2 quick typed across reads has ck draft",
        |s| {
            let rows: Vec<&str> = s.lines().collect();
            rows.iter()
                .rposition(|line| {
                    line.rsplit('│')
                        .next()
                        .is_some_and(|cell| cell.trim_start().starts_with("to "))
                })
                .and_then(|address| rows.get(address + 1))
                .is_some_and(|line| line.trim_end().ends_with("ck"))
        },
    );
    assert!(journal(&rig).is_empty());
    alive(&rig, &pane);
}

fn word_on_a_stopped_selection(word: &str) {
    let rig = Rig::new(&format!("typero{word}"));
    // A launch leaves this mark on its session. Without it no read takes the session as running,
    // and the sidebar can then say that it is on another server.
    rig.tmux(&["set-environment", "-t", &rig.name, "AE_SESSION", "1"]);
    let (pane, _) = rig.direct(300, 60, &rig.root.join("config"));
    rig.ready(&pane);
    selected_stopped(&rig, &pane);
    let before = journal(&rig);
    let seat = rig.screen(&rig.tool.pane);
    rig.literal(&pane, word);
    // The existing k/Up in quick moves from stopped to the preceding home.
    // Pin both the expected selection and its exact Agents body.
    let (selected, agents) = if word == "quick" {
        (rig.name.as_str(), "No seat facts: watchdog publishes none.")
    } else {
        ("zzzstopped", "Not running: no seat facts.")
    };
    // Tab is a later visible effect, proving the word was processed.
    rig.keys(&pane, "Tab");
    rig.wait(&pane, FRAME, "R2 word processed before Agents", |s| {
        s.lines().next().is_some_and(|row| row.contains(selected)) && s.contains(agents)
    });
    alive(&rig, &pane);
    assert_eq!(journal(&rig), before);
    assert_eq!(rig.screen(&rig.tool.pane), seat);
    // S1 migration: no instance kept a draft for the stopped target (inv. 1).
    assert_no_kept_draft(&rig.root.join("sessions/zzzstopped"));
}

#[test]
fn quick_on_a_stopped_selection_keeps_app_and_seats_untouched() {
    word_on_a_stopped_selection("quick");
}

#[test]
fn hello_on_a_stopped_selection_keeps_app_and_seats_untouched() {
    word_on_a_stopped_selection("hello");
}

#[test]
fn nonempty_draft_interrupt_clears_it_and_ctrl_y_brings_it_back() {
    let (rig, pane) = open("typectrlc");
    rig.keys(&pane, "Enter");
    rig.wait(&pane, FRAME, "GUARD writing before draft", writing);
    rig.literal(&pane, "DRAFT-KEPT");
    rig.wait(&pane, FRAME, "GUARD draft drawn, clear key named", |s| {
        s.contains("DRAFT-KEPT") && s.contains("^C clears")
    });
    rig.keys(&pane, "C-c");
    rig.wait(&pane, FRAME, "C1 first interrupt clears the draft", |s| {
        s.contains("draft cleared") && !s.contains("DRAFT-KEPT") && !s.contains("^C clears")
    });
    alive(&rig, &pane);
    rig.keys(&pane, "C-y");
    rig.wait(&pane, FRAME, "C1 ^Y brings the draft back", |s| {
        s.contains("DRAFT-KEPT") && s.contains("^C clears")
    });
    rig.keys(&pane, "C-u");
    rig.wait(&pane, FRAME, "C1 ^U clears it as well", |s| {
        s.contains("draft cleared") && !s.contains("DRAFT-KEPT")
    });
    rig.keys(&pane, "C-c");
    rig.wait(
        &pane,
        FRAME,
        "C1 an interrupt just after a clear arms",
        |s| s.contains("^C again to quit · ^Y brings draft back"),
    );
    alive(&rig, &pane);
    rig.keys(&pane, "C-c");
    rig.wait(&pane, FRAME, "C1 a further interrupt quits", |s| {
        s.contains("ae app closed")
    });
}

#[test]
fn tmux_exit_restores_normal_screen_and_prints_one_plain_restart_line() {
    let (rig, pane) = open("typeexit");
    rig.keys(&pane, "C-c");
    let shown = rig.wait(&pane, FRAME, "R3 tmux restart hint", |s| {
        s.contains("ae app closed")
    });
    assert_eq!(shown.matches("ae app closed").count(), 1);
    assert!(shown.contains("run: ae app (in a chat window, prefix h reopens it)"));
    assert_eq!(
        rig.tmux(&["display-message", "-p", "-t", &pane, "#{alternate_on}"])
            .trim(),
        "0"
    );
    assert!(
        !rig.styled(&pane).contains('\x1b'),
        "R3 line is plain after terminal restore"
    );
}

#[test]
fn outside_tmux_exit_hint_contains_no_tmux_shortcut() {
    let rig = Rig::new("typeoutside");
    let command = format!(
        "env -u TMUX -u TMUX_PANE -u CLAUDE_CONFIG_DIR -u CODEX_HOME HOME={} AE_HOME={} CONFIG_FILE={} AE_TMUX_SERVER_KIND=socket AE_TMUX_SERVER={} {} app {}; sleep 30",
        super::quote(&rig.root.to_string_lossy()),
        super::quote(&rig.root.to_string_lossy()),
        super::quote(&rig.root.join("config").to_string_lossy()),
        super::quote(&rig.socket.to_string_lossy()),
        super::quote(env!("CARGO_BIN_EXE_ae")),
        super::quote(&rig.name),
    );
    let pane = rig
        .tmux(&[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &rig.name,
            &command,
        ])
        .trim()
        .to_owned();
    rig.ready(&pane);
    rig.keys(&pane, "C-c");
    let shown = rig.wait(&pane, FRAME, "R3 outside restart hint", |s| {
        s.contains("ae app closed")
    });
    assert_eq!(shown.matches("ae app closed").count(), 1);
    assert!(shown.contains("ae app closed - run: ae app"));
    assert!(!shown.contains("prefix") && !shown.contains("tmux") && !shown.contains("chat window"));
}

#[test]
fn keys_row_is_the_mode_word_one_hint_the_version_and_the_gear_at_every_width() {
    let tail = format!("{} *", ae::version_line());
    for width in [40, 60, 89, 160, 300] {
        let look = ae::theme::Look::read("off", "", "off", "off");
        let buf = super::closed_frame(width, 28, &look, true);
        let row: String = super::row(&buf, 27)
            .chars()
            .skip(if width >= 140 { 47 } else { 2 })
            .collect();
        assert!(row.starts_with("Enter writes · ? keys"), "{width}: {row}");
        let rest = row
            .trim_end()
            .strip_suffix(if width == 40 && tail.chars().count() > 15 {
                "*"
            } else {
                tail.as_str()
            })
            .expect("version and gear end the row");
        assert_eq!(
            rest.trim_end(),
            "Enter writes · ? keys",
            "{width}: no other key is named"
        );
    }
}

fn collect_help(rig: &Rig, pane: &str) -> String {
    let mut text = String::new();
    let mut previous = String::new();
    for _ in 0..80 {
        let shown = rig.screen(pane);
        text.push_str(&shown);
        if shown == previous {
            return text;
        }
        previous = shown;
        rig.keys(pane, "PageDown");
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("help never reached a scroll bound");
}

#[test]
fn question_opens_one_read_only_keys_overlay_with_every_existing_key() {
    let (rig, pane) = open("typehelp");
    let before = journal(&rig);
    rig.literal(&pane, "?");
    rig.wait(&pane, FRAME, "R4(d) question opens Keys overlay", |s| {
        super::is_settings(s) && s.lines().nth(1).is_some_and(|row| row.contains("Keys"))
    });
    let text = collect_help(&rig, &pane);
    for key in [
        "Browse",
        "Write",
        "Settings",
        "Held",
        "1-9",
        "!",
        "j/k",
        "Tab",
        "qq",
        "oo",
        "n/p",
        "PgUp",
        "PgDn",
        "Esc",
        "Enter",
        "s",
        ",",
        "?",
        "^C",
        "Left",
        "Right",
        "Home",
        "End",
        "^A",
        "^E",
        "^U",
        "^Y",
        "Backspace",
        "Delete",
        "@",
        "/close",
        "/open",
        "paste",
        "1-7",
    ] {
        assert!(text.contains(key), "R4(d) help omits {key}: {text}");
    }
    rig.literal(&pane, "q , QUICK-OVERLAY");
    assert_eq!(journal(&rig), before, "help does not submit an ask");
    rig.keys(&pane, "Escape");
    rig.wait(&pane, FRAME, "R4(d) Esc closes help", |s| {
        !super::is_settings(s)
    });
}

#[test]
fn narrow_help_is_reachable_scrollable_and_closes_without_a_draft() {
    let (rig, pane) = open("typehelpfloor");
    rig.tmux(&["resize-window", "-t", &pane, "-x", "40", "-y", "8"]);
    rig.wait(&pane, FRAME, "GUARD minimum frame", |s| {
        s.contains("now 40x8")
    });
    rig.literal(&pane, "?");
    rig.wait(&pane, FRAME, "R4(d) Keys reachable at 40x8", |s| {
        super::is_settings(s) && s.lines().nth(1).is_some_and(|row| row.contains("Keys"))
    });
    let text = collect_help(&rig, &pane);
    for section in ["Browse", "Write", "Settings"] {
        assert!(text.contains(section), "minimum help can reach {section}");
    }
    rig.keys(&pane, "Escape");
    rig.wait(&pane, FRAME, "R4(d) minimum help closes", |s| {
        !super::is_settings(s)
    });
    assert!(journal(&rig).is_empty());
}

#[test]
fn ask_in_flight_names_target_then_outcome_is_visible_exactly_once() {
    let (rig, pane) = open_short_defer("typeflight");
    rig.keys(&pane, "Enter");
    rig.wait(&pane, FRAME, "GUARD acquired writer before ask", |s| {
        writing(s)
    });
    rig.literal(&pane, "FLIGHT-BODY");
    rig.wait(&pane, FRAME, "GUARD whole body drawn", |s| {
        s.contains("FLIGHT-BODY")
    });
    let held = target_lock(&rig);
    rig.keys(&pane, "Enter");
    let admission = rig.tool.dir.join(".console-admission.lock");
    let shown = rig.wait(
        &pane,
        FRAME,
        "R4(f) in-flight line before blocking delivery",
        |s| {
            s.contains("sending to lead")
                && fs::File::open(&admission).is_ok_and(|lease| {
                    matches!(lease.try_lock(), Err(fs::TryLockError::WouldBlock))
                })
        },
    );
    assert_eq!(shown.matches("sending to lead").count(), 1);
    drop(held);
    let done = rig.wait(&pane, FINISH, "R4(f) eventual delivery outcome", |s| {
        s.contains("not delivered") && !s.contains("sending to lead")
    });
    assert_eq!(
        done.matches("not delivered").count(),
        1,
        "R4(f) one outcome before refresh"
    );
    // The periodic settled read must not later add the same outcome again.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        rig.screen(&pane).matches("not delivered").count(),
        1,
        "R4(f) one outcome after refresh"
    );
}

#[test]
fn refused_delivery_outcome_is_not_duplicated_by_a_notice_or_refresh() {
    let (rig, pane) = open_short_defer("typeoutcome");
    rig.keys(&pane, "Enter");
    rig.wait(&pane, FRAME, "GUARD writer before refused delivery", |s| {
        writing(s)
    });
    rig.literal(&pane, "OUTCOME-BODY");
    rig.wait(&pane, FRAME, "GUARD complete outcome body drawn", |s| {
        s.contains("OUTCOME-BODY")
    });
    rig.keys(&pane, "Enter");
    let done = rig.wait(&pane, FINISH, "R4(f) refused outcome read", |s| {
        s.contains("not delivered") && !s.contains("sending to lead")
    });
    assert_eq!(
        done.matches("not delivered").count(),
        1,
        "R4(f) journal and app notice must not duplicate the outcome"
    );
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(rig.screen(&pane).matches("not delivered").count(), 1);
}

#[test]
fn kept_draft_banner_names_target_open_keys_without_host_prefix_h() {
    let rig = Rig::new("typekept");
    rig.stopped("zzzforeign");
    let foreign = rig.root.join("sessions/zzzforeign");
    let meta = fs::read_to_string(foreign.join("meta")).expect("foreign fixture meta");
    let id = meta
        .lines()
        .find_map(|line| line.strip_prefix("session_id="))
        .expect("foreign id");
    rig.tmux(&["new-session", "-d", "-s", "zzzforeign", "exec sleep 600"]);
    rig.tmux(&["set-option", "-t", "zzzforeign", "@ae_session_uuid", id]);
    fs::write(foreign.join("events.jsonl"), "").expect("foreign journal");
    fs::write(foreign.join("console.draft"), "KEPT-FOREIGN-DRAFT").expect("fixture draft");
    let (pane, _) = rig.direct(300, 60, &rig.root.join("config"));
    rig.ready(&pane);
    rig.wait(&pane, WAIT, "GUARD running foreign card", |s| {
        s.contains("zzzforeign")
    });
    rig.keys(&pane, "2");
    rig.wait(&pane, WAIT, "GUARD foreign input selection", |s| {
        s.contains("to zzzforeign") && s.contains("Enter writes")
    });
    rig.keys(&pane, "Enter");
    // S1 migration: the planted plain file is a legacy orphan — offered
    // first (invariants 3, 5), filled by the next fresh Enter only.
    let offered = rig.wait(&pane, FRAME, "S1 foreign kept line is offered", offer_shown);
    assert!(
        !offered.contains("KEPT-FOREIGN-DRAFT"),
        "S1 the offer never fills the composer"
    );
    rig.keys(&pane, "Enter");
    let shown = rig.wait(
        &pane,
        FRAME,
        "S1 accepted offer restores with banner",
        |s| s.contains("Kept line, maybe already sent") && s.contains("KEPT-FOREIGN-DRAFT"),
    );
    assert!(
        !shown.contains("prefix H"),
        "R4(b) host pair shortcut is false for foreign selection"
    );
    assert!(
        shown.contains("Agents") && shown.contains("oo"),
        "R4(b) true target inspection keys: {shown}"
    );
}

#[test]
fn cli_help_names_the_selected_sessions_lead_pair() {
    let out = super::super::cli::ae()
        .arg("help")
        .output()
        .expect("ae help");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        text.contains("selected session's lead pair"),
        "R4(e) help is stale: {text}"
    );
    assert!(!text.contains("only the home session's lead pair"));
}
