//! Acceptance: `ae <word>` alone on the line, and a start that no terminal can show.
//!
//! ORACLE: the pages, not the code. `docs/getting-started/quick-start.md` says that a helper word
//! needs a session (`ae @<session> state`), so a lone `ae state` may not start a session with
//! agents in the current folder. A session that bears such a name opens by it as before. And a
//! person or a program without a terminal gets the answer of `--no-attach`: the session runs, this
//! command attaches to it, exit 0. tmux cannot attach there, so its error is no answer.

use super::{Rig, WAIT, command, gated, has_frame, lands, quote, wait_for_rc};
use std::time::{Duration, Instant};

/// Every helper word that no command of ae answers. `usage`, `quota`, `loop` and `watchdog` are
/// commands too, `agents` is taken for a mistyped `ae list`, and a name with `_` is no helper for
/// people.
fn lone_words() -> Vec<&'static str> {
    let words: Vec<&str> = ae::shim::HELPERS
        .iter()
        .map(|helper| helper.name)
        .filter(|word| !ae::entry::ROUTED_VERBS.contains(word))
        .filter(|word| *word != "agents" && !word.starts_with('_'))
        .collect();
    for known in ["state", "spawn", "memo"] {
        assert!(words.contains(&known), "SETUP: {known} is a helper");
    }
    words
}

fn refusal(word: &str) -> String {
    format!(
        "Error: '{word}' is a session helper, not a new session name. Run it as: ae @<session> {word}. No session was created; to create one with this name: ae {word} --local\n"
    )
}

/// The command that attaches to `name` on the server of `rig`.
fn hint(rig: &Rig, name: &str) -> String {
    format!("tmux -S {} attach -t \"={name}\"\n", rig.socket.display())
}

#[test]
fn a_lone_helper_word_is_refused_and_starts_nothing() {
    let rig = Rig::split("alone");
    let before = crate::cli::byte_tree(&rig.home);
    for word in lone_words() {
        let answer = rig.run(&[word], &format!("alone-{word}"));
        assert_eq!(answer.code, Some(2), "{word}: {}", answer.all());
        assert_eq!(answer.err(), refusal(word));
        assert_eq!(answer.out(), "", "{word}");
    }
    assert_eq!(
        crate::cli::byte_tree(&rig.home),
        before,
        "nothing is written"
    );
    assert!(
        !rig.tmux(&["list-sessions"]).0,
        "no tmux server is started for it"
    );
}

/// On a terminal the word would open the app on a new session. Inside tmux it is the same line.
#[test]
fn a_lone_helper_word_on_a_terminal_is_refused_before_the_app_opens() {
    let rig = Rig::new("aloneterm");
    for (tag, outside) in [("outside", true), ("inside", false)] {
        let rc = rig.scratch.join(format!("rc-{tag}"));
        let gate = rig.scratch.join(format!("go-{tag}"));
        let pane = rig.pane("host", &gated(&command(&["state"], &rc, outside), &gate));
        std::fs::write(&gate, "").expect("release the pane");
        let screen = rig.wait(&pane, "an answer to the lone word", |screen| {
            screen.contains("is a session helper") || has_frame(screen)
        });
        assert!(!has_frame(&screen), "{tag}: no app opens:\n{screen}");
        assert!(
            screen.contains(
                "Error: 'state' is a session helper, not a new session name. Run it as: ae @<session> state."
            ),
            "{tag}:\n{screen}"
        );
        assert_eq!(wait_for_rc(&rc), "2", "{tag}");
        assert!(rig.recorded().is_empty(), "{tag}: {:?}", rig.recorded());
    }
}

/// A renamed session leaves its old name as a link for the helper paths that agents already hold.
/// The name has no record of its own, and a launch would make a NEW session of it.
#[test]
fn a_name_that_a_session_was_renamed_away_from_is_refused_too() {
    let rig = Rig::new("alonelink");
    rig.launch("state");
    let renamed = rig.run(&["rename", "state", "work"], "rename");
    assert_eq!(renamed.code, Some(0), "SETUP: {}", renamed.all());
    let kept = std::fs::read_link(rig.dir("state")).expect("the old name stays as a link");

    let answer = rig.run(&["state"], "renamed-away");
    assert_eq!(answer.code, Some(2), "{}", answer.all());
    assert_eq!(answer.err(), refusal("state"));
    assert_eq!(answer.out(), "");
    assert_eq!(
        std::fs::read_link(rig.dir("state")).ok(),
        Some(kept),
        "the old helper path stays"
    );
    assert_eq!(rig.recorded(), ["work"]);
    assert!(!rig.has_session("state"), "no tmux session is started");
}

/// CONTROL: a session that bears a helper word opens by it, running and stopped, without a flag.
#[test]
fn a_session_named_like_a_helper_opens_by_that_word() {
    let rig = Rig::new("alonenamed");
    rig.launch("state");
    for (tag, stopped) in [("running", false), ("stopped", true)] {
        if stopped {
            rig.stop("state");
        }
        let rc = rig.scratch.join(format!("rc-{tag}"));
        let gate = rig.scratch.join(format!("go-{tag}"));
        let pane = rig.pane("host", &gated(&command(&["state"], &rc, true), &gate));
        std::fs::write(&gate, "").expect("release the pane");
        rig.wait(&pane, "the app on the named session", |screen| {
            lands(screen, "state")
        });
        assert_eq!(rig.quit(&pane, &rc), "0", "{tag}");
        assert!(rig.has_session("state"), "{tag}: the session runs");
    }
    assert_eq!(rig.recorded(), ["state"]);
}

/// CONTROL: only the lone word is refused. A launch flag asks for the session, and a rename may
/// still give a session such a name.
#[test]
fn a_launch_flag_and_a_rename_still_take_a_helper_word() {
    let rig = Rig::new("aloneflag");
    let made = rig.run(&["memo", "--no-attach"], "flag");
    assert_eq!(made.code, Some(0), "{}", made.all());
    assert_eq!(rig.recorded(), ["memo"]);
    let renamed = rig.run(&["rename", "memo", "spawn"], "into");
    assert_eq!(renamed.code, Some(0), "{}", renamed.all());
    assert_eq!(rig.recorded(), ["spawn"]);
    let running = rig.run(&["spawn", "--no-attach"], "again");
    assert_eq!(running.code, Some(0), "{}", running.all());
    assert_eq!(
        running.out(),
        format!(
            "Session 'spawn' is running. Attach with: {}",
            hint(&rig, "spawn")
        )
    );
}

#[test]
fn a_start_without_a_terminal_says_that_the_session_runs() {
    let rig = Rig::new("pipe");
    let started = format!(
        "Session 'pipe' started. Attach with: {}",
        hint(&rig, "pipe")
    );
    let running = format!(
        "Session 'pipe' is running. Attach with: {}",
        hint(&rig, "pipe")
    );

    let first = rig.run(&["pipe"], "pipe-new");
    assert_eq!(first.code, Some(0), "a new session: {}", first.all());
    assert!(first.out().ends_with(&started), "{}", first.all());
    assert!(!first.err().contains("not a terminal"), "{}", first.err());

    for args in [&["pipe"][..], &["pipe", "--tmux"][..]] {
        let again = rig.run(args, "pipe-running");
        assert_eq!(again.code, Some(0), "{args:?}: {}", again.all());
        assert_eq!(again.out(), running, "{args:?}: {}", again.err());
    }

    rig.stop("pipe");
    let resumed = rig.run(&["pipe"], "pipe-stopped");
    assert_eq!(
        resumed.code,
        Some(0),
        "a stopped session: {}",
        resumed.all()
    );
    assert!(resumed.out().ends_with(&started), "{}", resumed.all());
    assert!(rig.has_session("pipe"), "the session was resumed");
}

/// The way out that the refusal names works, and the lone word then reaches that session.
#[test]
fn the_way_out_of_the_refusal_makes_a_session_that_the_word_reaches() {
    let rig = Rig::new("aloneout");
    let made = rig.run(&["state", "--local"], "local");
    assert_eq!(made.code, Some(0), "{}", made.all());
    let said = |what: &str| {
        format!(
            "Session 'state' {what}. Attach with: {}",
            hint(&rig, "state")
        )
    };
    assert!(made.out().ends_with(&said("started")), "{}", made.all());
    let reached = rig.run(&["state"], "reached");
    assert_eq!(reached.code, Some(0), "{}", reached.all());
    assert_eq!(reached.out(), said("is running"), "{}", reached.err());
}

/// CONTROL: tmux needs a terminal on standard input alone. With one, ae attaches as before, also
/// when a program reads what it prints.
#[test]
fn a_terminal_on_standard_input_is_enough_to_attach() {
    let rig = Rig::new("pipeattach");
    rig.launch("one");
    let rc = rig.scratch.join("rc");
    let gate = rig.scratch.join("go");
    let line = format!(
        "{{ env -u TMUX -u TMUX_PANE {} one; printf '%s' \"$?\" > {}; }} | cat >/dev/null; exec cat >/dev/null",
        quote(env!("CARGO_BIN_EXE_ae")),
        quote(&rc.display().to_string())
    );
    let pane = rig.pane("host", &gated(&line, &gate));
    std::fs::write(&gate, "").expect("release the pane");
    let tty = rig.pane_tty(&pane);
    let until = Instant::now() + WAIT;
    while !rig.clients().contains(&tty) {
        assert!(
            Instant::now() < until,
            "a client attaches on {tty}; screen:\n{}",
            rig.screen(&pane)
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let (ok, why) = rig.tmux(&["detach-client", "-t", &tty]);
    assert!(ok, "detach the client: {why}");
    assert_eq!(wait_for_rc(&rc), "0", "an attach returns 0 on detach");
}

/// CONTROL: inside tmux the answer does not depend on standard input.
#[test]
fn inside_the_session_a_start_without_a_terminal_answers_as_before() {
    let rig = Rig::new("pipeinside");
    rig.launch("one");
    let rc = rig.scratch.join("rc");
    let gate = rig.scratch.join("go");
    let line = format!(
        "{} one </dev/null; printf '%s' \"$?\" > {}; exec cat >/dev/null",
        quote(env!("CARGO_BIN_EXE_ae")),
        quote(&rc.display().to_string())
    );
    let pane = rig.pane("one", &gated(&line, &gate));
    std::fs::write(&gate, "").expect("release the pane");
    let screen = rig.wait(&pane, "the in-place line", |screen| {
        screen.contains("you are in 'one'") || screen.contains("Attach with:")
    });
    assert!(screen.contains("you are in 'one'"), "{screen}");
    assert_eq!(wait_for_rc(&rc), "0");
}
