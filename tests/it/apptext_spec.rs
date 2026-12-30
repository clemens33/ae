//! Frozen acceptance for apptext: an unsent text survives the end of its app,
//! and a `!` line outside tmux shows what it did.
//! Oracle: `.local/journey/apptext.md` rows 1 to 5 and 8 (lead rulings of
//! 2026-12-30). Real apps on a private tmux server, real records, no mock.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private terminal fixtures and reads their effects"
)]

use super::anywin_spec::flight;
use super::app_mode::writing;
use super::app_writer_spec::{Hold, Rig, failed_send};
use super::draftclaim_spec::{assert_no_kept_draft, draft_bodies, offer_shown};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The save after the last edit is due after about 2 s; a loaded host gets 10.
const SAVED: Duration = Duration::from_secs(10);
/// The record an ended app left, as a fixture plants it.
const LEFT: &str = "console.draft.0199c0de-eeee-4890-abcd-ef0123456789";
const BACK: &str = "your unsent text is back";
const WARNED: &str = "may already have been sent";

/// Start writing in the outside app `pane`.
fn enter(rig: &Rig, pane: &str) {
    rig.raw(pane, "i");
    rig.wait(pane, "GUARD the app writes", writing);
}

/// Whether `pane`'s process has ended.
fn ended(rig: &Rig, pane: &str) -> bool {
    rig.tmux(&["display-message", "-p", "-t", pane, "#{pane_dead}"])
        .trim()
        == "1"
}

/// The last words of the app that ended in `pane`, wrapped rows joined.
fn last_words(rig: &Rig, pane: &str) -> String {
    rig.wait(pane, "the app ends", |_| ended(rig, pane));
    rig.tmux(&["capture-pane", "-p", "-J", "-t", pane])
}

/// Keep `pane` readable once its app ended.
fn keep_pane(rig: &Rig, pane: &str) {
    rig.tmux(&["set-window-option", "-t", pane, "remain-on-exit", "on"]);
}

/// Browse, quit with `qq` and read what the app said last.
fn quit(rig: &Rig, pane: &str) -> String {
    keep_pane(rig, pane);
    rig.key(pane, "Escape");
    rig.wait(pane, "GUARD Esc browses", |s| s.contains("? keys"));
    rig.raw(pane, "qq");
    last_words(rig, pane)
}

/// Wait until a record holds `text`, saved while the app still runs.
fn saved(rig: &Rig, text: &str) {
    let until = Instant::now() + SAVED;
    loop {
        let bodies = draft_bodies(&rig.tool.dir);
        if bodies.iter().any(|body| body == text.as_bytes()) {
            return;
        }
        assert!(
            Instant::now() < until,
            "{text:?} is saved after the last edit: {bodies:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether the composer of `pane` shows `text` and nothing else.
fn stands(rig: &Rig, screen: &str, text: &str) -> bool {
    writing(screen) && rig.draft_row(screen).trim() == text
}

/// Start writing in a new app window `name`; the unsent `text` stands there.
fn returned(rig: &Rig, name: &str, text: &str) -> String {
    let (pane, _) = rig.outside(name);
    rig.raw(&pane, "i");
    let screen = rig.wait(&pane, "the unsent text stands in the composer", |s| {
        stands(rig, s, text)
    });
    assert!(screen.contains(BACK), "one line says so: {screen}");
    assert!(
        !screen.contains(WARNED) && !offer_shown(&screen),
        "a text that was never sent has no such warning: {screen}"
    );
    pane
}

/// Start writing in a new app window `name`; nothing comes back.
fn nothing_returns(rig: &Rig, name: &str) {
    let (pane, _) = rig.outside(name);
    enter(rig, &pane);
    std::thread::sleep(Duration::from_millis(500));
    let screen = rig.screen(&pane);
    assert!(stands(rig, &screen, ""), "an empty input: {screen}");
    assert!(!screen.contains(BACK) && !offer_shown(&screen), "{screen}");
}

fn kept_line(rig: &Rig) -> String {
    format!(
        "ae app: unsent text kept for {}; Enter in its chat brings it back",
        rig.home
    )
}

#[test]
fn an_unsent_text_survives_a_quit_and_is_sent_once() {
    let rig = Rig::new("txquit");
    let (pane, _) = rig.outside("a");
    enter(&rig, &pane);
    rig.typed(&pane, "tx-unsent-words");
    let words = quit(&rig, &pane);
    assert!(words.contains(&kept_line(&rig)), "{words}");
    assert!(words.contains("ae app closed"), "{words}");
    let kept: Vec<PathBuf> = fs::read_dir(&rig.tool.dir)
        .expect("session directory")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| fs::read(path).is_ok_and(|body| body == b"tx-unsent-words"))
        .collect();
    assert_eq!(kept.len(), 1, "one record holds the text: {kept:?}");
    let mode = fs::metadata(&kept[0]).expect("record").permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "for its owner only");
    let next = returned(&rig, "b", "tx-unsent-words");
    assert!(rig.asks().is_empty(), "no return sends");
    rig.submit(&next, "tx-unsent-words", 1);
    let words = quit(&rig, &next);
    assert!(!words.contains("unsent text kept"), "{words}");
    nothing_returns(&rig, "c");
    assert_no_kept_draft(&rig.tool.dir);
    assert_eq!(rig.asks().len(), 1);
}

#[test]
fn a_returned_text_comes_back_as_last_edited_and_a_cleared_one_never() {
    let rig = Rig::new("txedit");
    let (pane, _) = rig.outside("a");
    enter(&rig, &pane);
    rig.typed(&pane, "tx-first");
    let _ = quit(&rig, &pane);
    let next = returned(&rig, "b", "tx-first");
    rig.typed(&next, "-edited");
    let _ = quit(&rig, &next);
    let last = returned(&rig, "c", "tx-first-edited");
    rig.key(&last, "C-u");
    rig.wait(&last, "GUARD the text is cleared", |s| stands(&rig, s, ""));
    let words = quit(&rig, &last);
    assert!(!words.contains("unsent text kept"), "{words}");
    nothing_returns(&rig, "d");
}

#[test]
fn an_unsent_text_survives_a_lost_terminal() {
    let rig = Rig::new("txhangup");
    let (pane, _) = rig.outside("a");
    enter(&rig, &pane);
    rig.typed(&pane, "tx-lost-terminal");
    saved(&rig, "tx-lost-terminal");
    let screen = rig.screen(&pane);
    assert!(
        stands(&rig, &screen, "tx-lost-terminal"),
        "the save changes nothing on the screen: {screen}"
    );
    rig.tmux(&["kill-window", "-t", &pane]);
    let _ = returned(&rig, "b", "tx-lost-terminal");
    assert!(rig.asks().is_empty());
}

#[test]
fn another_window_never_takes_the_text_of_a_live_one() {
    let rig = Rig::new("txlive");
    let (a, _) = rig.outside("a");
    enter(&rig, &a);
    rig.typed(&a, "tx-live-text");
    saved(&rig, "tx-live-text");
    let (b, _) = rig.outside_new("b");
    enter(&rig, &b);
    std::thread::sleep(Duration::from_millis(500));
    let screen = rig.screen(&b);
    assert!(stands(&rig, &screen, ""), "{screen}");
    assert!(!screen.contains(BACK) && !offer_shown(&screen), "{screen}");
    assert!(stands(&rig, &rig.screen(&a), "tx-live-text"));
}

#[test]
fn a_takeover_names_a_terminal_and_the_new_app_has_the_text() {
    let rig = Rig::new("txtake");
    let (old, _) = rig.outside("a");
    keep_pane(&rig, &old);
    enter(&rig, &old);
    rig.typed(&old, "tx-taken-over");
    let _ = returned(&rig, "b", "tx-taken-over");
    let words = last_words(&rig, &old);
    assert!(words.contains(&kept_line(&rig)), "{words}");
    assert!(
        words.contains("ae app: another terminal took over"),
        "{words}"
    );
    assert_eq!(words.matches(" took over").count(), 1, "{words}");
    assert!(rig.asks().is_empty());
}

/// Press Enter on the offer, and the line on its way stands in the composer.
fn accept(rig: &Rig, pane: &str, text: &str) {
    rig.key(pane, "Enter");
    rig.wait(pane, "the offered line stands in the composer", |s| {
        rig.draft_row(s).contains(text)
    });
}

/// Send `text` from the composer as ask number `count`. The next kept text may
/// stand there at once.
fn send(rig: &Rig, pane: &str, text: &str, count: usize) {
    rig.key(pane, "Enter");
    rig.wait(pane, "the text is sent once", |s| {
        rig.asks().len() == count
            && rig.tool.submitted().contains(text)
            && !rig.draft_row(s).contains(text)
    });
    let asks = rig.asks();
    assert_eq!(asks[count - 1].summary.as_deref(), Some(text));
}

/// The old app ends its stalled delivery before it lets the new one start, so
/// two records wait then: the line on its way and the text beside it. Their
/// random ids decide which one comes back first.
#[test]
fn a_takeover_during_a_delivery_loses_neither_text() {
    let rig = Rig::new("txtakesend");
    let (old, _) = rig.outside("a");
    keep_pane(&rig, &old);
    enter(&rig, &old);
    let held = flight(&rig, &old, "tx-in-flight");
    rig.typed(&old, "tx-beside-it");
    let (new, _) = rig.outside("b");
    let words = last_words(&rig, &old);
    assert!(words.contains(&kept_line(&rig)), "{words}");
    assert!(rig.asks().is_empty(), "GUARD the delivery was stalled");
    drop(held);
    rig.raw(&new, "i");
    let beside = |s: &str| stands(&rig, s, "tx-beside-it") && s.contains(BACK);
    let first = rig.wait(&new, "one of the two comes back", |s| {
        offer_shown(s) || beside(s)
    });
    if beside(&first) {
        send(&rig, &new, "tx-beside-it", 1);
        rig.wait(&new, "then the line on its way is offered", offer_shown);
        accept(&rig, &new, "tx-in-flight");
        send(&rig, &new, "tx-in-flight", 2);
    } else {
        accept(&rig, &new, "tx-in-flight");
        send(&rig, &new, "tx-in-flight", 1);
        rig.wait(&new, "then the unsent text comes back", beside);
        send(&rig, &new, "tx-beside-it", 2);
    }
    let words = quit(&rig, &new);
    assert!(!words.contains("unsent text kept"), "{words}");
    assert_no_kept_draft(&rig.tool.dir);
}

/// Another process holds the guard that every save needs, for longer than a
/// new app waits for the old one.
#[test]
fn a_save_without_its_lock_does_not_hold_the_takeover_back() {
    let rig = Rig::new("txguard");
    let (old, _) = rig.outside("a");
    keep_pane(&rig, &old);
    enter(&rig, &old);
    let guard = fs::File::options()
        .append(true)
        .create(true)
        .open(rig.tool.dir.join(".console-draft-mutation.lock"))
        .expect("the guard of the records");
    guard.lock().expect("hold the guard");
    rig.typed(&old, "tx-no-lock");
    let _ = rig.outside("b");
    let words = last_words(&rig, &old);
    let line = format!("ae app: could not keep the unsent text for {}: ", rig.home);
    assert!(words.contains(&line), "{words}");
    assert!(words.contains("another terminal took over"), "{words}");
    drop(guard);
}

/// `/close` gives a waiting line back and removes its record, so the text
/// needs a record again, also when nobody touches it.
#[test]
fn a_withdrawn_line_is_saved_again_without_an_edit() {
    let rig = Rig::new("txwithdraw");
    let (pane, _) = rig.outside("a");
    enter(&rig, &pane);
    let held = flight(&rig, &pane, "tx-in-flight");
    rig.typed(&pane, "tx-withdrawn");
    rig.key(&pane, "Enter");
    saved(&rig, "@lead tx-withdrawn");
    rig.typed(&pane, "/close");
    saved(&rig, "/close");
    rig.key(&pane, "Enter");
    rig.wait(&pane, "GUARD the line is back in the composer", |s| {
        stands(&rig, s, "tx-withdrawn")
    });
    saved(&rig, "tx-withdrawn");
    drop(held);
}

#[test]
fn a_refused_line_that_was_edited_is_kept_once_as_edited() {
    let rig = Rig::new("txrefused");
    let (pane, _) = rig.outside("a");
    enter(&rig, &pane);
    failed_send(&rig, &pane, false);
    rig.key(&pane, "End");
    rig.raw(&pane, "-edited");
    rig.wait(&pane, "GUARD the refused line is edited", |s| {
        rig.draft_row(s).contains("failed-kept-edited")
    });
    let words = quit(&rig, &pane);
    assert!(words.contains(&kept_line(&rig)), "{words}");
    let bodies = draft_bodies(&rig.tool.dir);
    let kept: Vec<_> = bodies.iter().map(|b| String::from_utf8_lossy(b)).collect();
    assert!(
        kept.len() == 1 && kept[0].ends_with("failed-kept-edited"),
        "one record, with the edit: {kept:?}"
    );
}

#[test]
fn a_shell_line_never_reaches_the_disk_and_the_exit_says_so() {
    let rig = Rig::new("txbang");
    let (pane, _) = rig.outside("a");
    enter(&rig, &pane);
    // The words are saved while they are a text; a `!` in front makes them a
    // command, and then no copy of them may stay.
    rig.typed(&pane, "tx-secret-line");
    saved(&rig, "tx-secret-line");
    rig.key(&pane, "Home");
    rig.raw(&pane, "!");
    rig.wait(&pane, "GUARD the text is a command now", |s| {
        stands(&rig, s, "!tx-secret-line")
    });
    let until = Instant::now() + SAVED;
    while !draft_bodies(&rig.tool.dir).is_empty() {
        assert!(Instant::now() < until, "the saved copy goes after the edit");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(4));
    assert_no_kept_draft(&rig.tool.dir);
    let words = quit(&rig, &pane);
    let line = format!("ae app: the ! line for {} was not kept", rig.home);
    assert!(words.contains(&line), "{words}");
    assert!(!words.contains("tx-secret-line"), "{words}");
    assert_no_kept_draft(&rig.tool.dir);
    nothing_returns(&rig, "b");
}

#[test]
fn a_text_that_cannot_be_saved_is_named_at_the_exit() {
    let rig = Rig::new("txfail");
    let (pane, _) = rig.outside("a");
    enter(&rig, &pane);
    // Every change of a record takes this guard. A directory in its place fails
    // for every user, root too.
    let guard = rig.tool.dir.join(".console-draft-mutation.lock");
    fs::remove_file(&guard).expect("the app opened its record under the guard");
    fs::create_dir(&guard).expect("a directory in place of the guard");
    rig.typed(&pane, "tx-cannot-save");
    let words = quit(&rig, &pane);
    let line = format!("ae app: could not keep the unsent text for {}: ", rig.home);
    assert!(words.contains(&line), "{words}");
    assert!(!words.contains("unsent text kept"), "{words}");
}

#[test]
fn a_paste_that_starts_writing_follows_the_returned_text() {
    let rig = Rig::new("txpaste");
    fs::write(rig.tool.dir.join(LEFT), "tx-before ").expect("record of an ended app");
    let (pane, _) = rig.outside("a");
    rig.raw(&pane, "\x1b[200~tx-pasted\x1b[201~");
    rig.wait(&pane, "both texts stand in the composer", |s| {
        stands(&rig, s, "tx-before tx-pasted")
    });
    assert!(rig.asks().is_empty());
}

#[test]
fn the_keys_that_start_writing_never_send_the_returned_text() {
    let rig = Rig::new("txsameread");
    fs::write(rig.tool.dir.join(LEFT), "tx-not-sent").expect("record of an ended app");
    let (pane, gates) = rig.outside("a");
    // Both keys are read before the first one acts, however the reads split.
    let keys = Hold::new(&gates, "@app-keys");
    rig.raw(&pane, "i");
    keys.held();
    let second = Hold::new(&gates, "@app-read");
    rig.raw(&pane, "\r");
    second.held();
    drop(second);
    drop(keys);
    rig.wait(&pane, "the text stands in the composer", |s| {
        stands(&rig, s, "tx-not-sent")
    });
    std::thread::sleep(Duration::from_secs(1));
    let screen = rig.screen(&pane);
    assert!(stands(&rig, &screen, "tx-not-sent"), "{screen}");
    assert!(rig.asks().is_empty() && rig.tool.submitted().is_empty());
}

#[test]
fn a_line_that_may_have_been_sent_keeps_its_warning_after_an_edit() {
    let rig = Rig::new("txdoubt");
    fs::write(rig.tool.dir.join(LEFT), "@lead tx-doubt").expect("record of an ended app");
    let (pane, _) = rig.outside("a");
    rig.raw(&pane, "i");
    rig.wait(
        &pane,
        "GUARD the line is offered with its warning",
        offer_shown,
    );
    rig.key(&pane, "Enter");
    rig.wait(&pane, "GUARD the line fills the composer", |s| {
        stands(&rig, s, "@lead tx-doubt")
    });
    rig.key(&pane, "Home");
    rig.tmux(&["send-keys", "-N", "6", "-t", &pane, "Delete"]);
    rig.key(&pane, "End");
    rig.raw(&pane, "-edited");
    rig.wait(&pane, "GUARD the edit took the seat away", |s| {
        stands(&rig, s, "tx-doubt-edited")
    });
    let _ = quit(&rig, &pane);
    let (next, _) = rig.outside("b");
    rig.raw(&next, "i");
    let screen = rig.wait(
        &next,
        "the edited line is offered with its warning",
        offer_shown,
    );
    assert!(!screen.contains(BACK), "{screen}");
    rig.key(&next, "Enter");
    rig.wait(&next, "the edited line fills the composer", |s| {
        stands(&rig, s, "@lead tx-doubt-edited")
    });
    assert!(rig.asks().is_empty());
}

#[test]
fn the_chat_offers_an_unsent_text_with_true_words() {
    let rig = Rig::new("txchat");
    fs::write(rig.tool.dir.join(LEFT), "tx-for-the-chat").expect("record of an ended app");
    let chat = rig.console(true);
    let screen = rig.wait(&chat, "the chat offers the unsent text", |s| {
        s.contains("unsent text from an earlier window · Enter restores · Esc discards")
    });
    assert!(!screen.contains(WARNED), "{screen}");
    rig.key(&chat, "Enter");
    rig.wait(&chat, "Enter puts it into the prompt", |s| {
        s.lines()
            .any(|row| row.trim_end() == "to lead> tx-for-the-chat")
    });
    assert!(rig.asks().is_empty(), "and sends nothing");
}

/// A chat that closes over its offer sent nothing, so the text comes back in the
/// app as the unsent text it still is.
#[test]
fn an_offer_that_a_closed_chat_left_open_is_still_an_unsent_text() {
    let rig = Rig::new("txchatend");
    fs::write(rig.tool.dir.join(LEFT), "tx-left-open").expect("record of an ended app");
    let chat = rig.console(true);
    rig.wait(&chat, "GUARD the chat offers the unsent text", |s| {
        s.contains("unsent text from an earlier window")
    });
    rig.tmux(&["kill-pane", "-t", &chat]);
    let _ = returned(&rig, "a", "tx-left-open");
    assert!(rig.asks().is_empty());
}

/// A home whose sessions run `!` lines in a directory of their own.
fn shell_rig(tag: &str) -> (Rig, String, PathBuf) {
    let rig = Rig::new(tag);
    let work = rig.root.join("work");
    fs::create_dir(&work).expect("work directory");
    let meta = rig.tool.dir.join("meta");
    let text = fs::read_to_string(&meta).expect("meta");
    fs::write(&meta, format!("{text}work_dir={}\n", work.display())).expect("meta with work dir");
    let (pane, _) = rig.outside("a");
    enter(&rig, &pane);
    (rig, pane, work)
}

/// Whether the chat of `screen` has a row of exactly `words`.
fn has_row(screen: &str, words: &str) -> bool {
    screen
        .lines()
        .map(|row| row.rsplit_once('│').map_or(row, |(_, chat)| chat).trim())
        .any(|row| row == words)
}

fn run(rig: &Rig, pane: &str, line: &str) {
    rig.typed(pane, line);
    rig.key(pane, "Enter");
}

#[test]
fn a_shell_line_outside_tmux_shows_its_output() {
    let (rig, pane, work) = shell_rig("txshell");
    run(
        &rig,
        &pane,
        "!expr 40 + 2; expr 50 + 5 >&2; touch made-here",
    );
    let screen = rig.wait(&pane, "the end and both streams show", |s| {
        s.contains("- done") && has_row(s, "42") && has_row(s, "55")
    });
    assert!(!screen.contains("- started"), "{screen}");
    assert!(work.join("made-here").exists(), "it ran in the work dir");
    run(&rig, &pane, "!true");
    rig.wait(&pane, "a silent line says so", |s| s.contains("no output"));
    assert!(rig.asks().is_empty() && rig.tool.submitted().is_empty());
    assert_no_kept_draft(&rig.tool.dir);
}

#[test]
fn a_shell_line_that_fails_says_failed_and_why() {
    let (rig, pane, _) = shell_rig("txshellfail");
    run(&rig, &pane, "!expr 40 + 2 >&2; exit 127");
    let screen = rig.wait(&pane, "the failure shows with its reason", |s| {
        s.contains("- failed (exit 127)") && has_row(s, "42")
    });
    assert!(
        !screen.contains("- started") && !screen.contains("- done"),
        "{screen}"
    );
}

#[test]
fn a_shell_line_that_runs_on_says_where_and_the_app_stays_usable() {
    let (rig, pane, work) = shell_rig("txshellrun");
    // It waits for the file `go`, at most about 30 s.
    let line =
        "!n=0; while [ ! -e go ] && [ $n -lt 300 ]; do sleep 0.1; n=$((n+1)); done; expr 40 + 2";
    run(&rig, &pane, line);
    let screen = rig.wait(&pane, "a running line names its place", |s| {
        s.contains("- running in")
    });
    assert!(!has_row(&screen, "42"), "{screen}");
    rig.typed(&pane, "tx-typed-meanwhile");
    assert!(!has_row(&rig.screen(&pane), "42"), "typed while it ran");
    fs::write(work.join("go"), "").expect("let the command end");
    let screen = rig.wait(&pane, "then its output shows by itself", |s| {
        s.contains("- done") && has_row(s, "42")
    });
    assert!(stands(&rig, &screen, "tx-typed-meanwhile"), "{screen}");
}

#[test]
fn a_long_output_shows_its_first_twenty_lines_and_says_there_is_more() {
    let (rig, pane, _) = shell_rig("txshelllong");
    run(&rig, &pane, "!seq 101 130");
    let screen = rig.wait(&pane, "the cut is named", |s| {
        s.contains("more output not shown")
    });
    assert!(has_row(&screen, "120"), "{screen}");
    assert!(!has_row(&screen, "121"), "{screen}");
}
