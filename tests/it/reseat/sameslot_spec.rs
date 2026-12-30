//! Two sessions send a first message to the same slot at the same moment. All sessions of a tmux
//! server share its paste buffers, and each agent must get the text of its own session.

#![allow(
    clippy::expect_used,
    reason = "fixture setup failures name the missing fact"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::Rig;
use crate::codexfake::{self, Plan};

/// A `tmux` that holds each launch between the load of its text and the paste until both launches
/// have loaded theirs.
const BOTH_LOADED: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($real, $dir) = ('__REAL__', '__DIR__');
if ((grep { $_ eq 'load-buffer' } @ARGV) && (grep { index($_, 'ae-launch-') == 0 } @ARGV)) {
    system { $real } $real, @ARGV;
    die "tmux: $?" if $?;
    open(my $loaded, '>>', "$dir/loaded") or die "loaded: $!";
    print $loaded '.';
    close($loaded) or die "loaded: $!";
    for (1 .. 1000) {
        exit 0 if -s "$dir/loaded" == 2;
        select(undef, undef, undef, 0.02);
    }
    die 'the other launch never loaded its text';
}
exec { $real } $real, @ARGV;
die "tmux: $!";
"#;

/// The directory of that `tmux`, to put first on `PATH`.
fn both_loaded(dir: &Path) -> PathBuf {
    let path = std::env::var_os("PATH").expect("fixture PATH");
    let real = std::env::split_paths(&path)
        .map(|entry| entry.join("tmux"))
        .find(|file| file.is_file())
        .expect("the real tmux");
    let wrapper = dir.join("tmux");
    let script = BOTH_LOADED
        .replace("__REAL__", &real.display().to_string())
        .replace("__DIR__", &dir.display().to_string());
    std::fs::write(&wrapper, script).expect("the wrapper");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
        .expect("an executable wrapper");
    crate::warm::script(&wrapper);
    dir.to_owned()
}

/// Moves the dead seat `scout` to the fake of `tool`.
fn moved(rig: &Rig, first: &Path, tool: &str) -> (Option<i32>, String) {
    let path = std::env::var("PATH").expect("fixture PATH");
    let out = crate::cli::ae()
        .env("PATH", format!("{}:{path}", first.display()))
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env_remove("AE_SENDER_OVERRIDE")
        .args(["reseat", &rig.session, "scout", "--using"])
        .arg(format!("fake-{tool}"))
        .output()
        .expect("the ae binary runs");
    let said = [out.stdout, out.stderr].concat();
    (
        out.status.code(),
        String::from_utf8_lossy(&said).into_owned(),
    )
}

/// The first message that the agent of `rig` took. The fake of Claude writes down each piece of its
/// input, so its message is whole once it is as long as the text for it.
fn taken(rig: &Rig, tool: &str, whole: usize) -> String {
    if tool == "codex" {
        return codexfake::turn(&rig.scratch);
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while rig.received().len() < whole && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    rig.received()
}

fn each_agent_gets_the_text_of_its_own_session(tool: &str) {
    let one = Rig::new(&format!("same{tool}"));
    let two = one.beside(&format!("same{tool}2"));
    let both = [&one, &two];
    for rig in both {
        rig.seat_rows("spawned.0", "scout", "grok", "grok");
        let pane = rig.new_pane("spawned.0", "scout");
        rig.start(&pane, "spawned.0", "grok");
        rig.kill_tools(&pane);
        if tool == "codex" {
            assert!(
                rig.tmux(&["resize-window", "-t", &pane, "-x", "200", "-y", "50"])
                    .0
            );
            codexfake::install(&rig.scratch.join("codex.pl"), &rig.scratch, Plan::KNOWN);
        }
    }
    let first = both_loaded(&one.scratch.join("tools"));
    let first = first.as_path();
    let moves = std::thread::scope(|scope| {
        both.map(|rig| scope.spawn(move || moved(rig, first, tool)))
            .map(|run| run.join().expect("a finished move"))
    });
    let loaded = std::fs::read_to_string(first.join("loaded")).unwrap_or_default();
    assert_eq!(loaded, "..", "both launches met behind their loads");
    for (rig, (code, said)) in both.into_iter().zip(moves) {
        assert_eq!(code, Some(0), "{}: {said}", rig.session);
        assert!(said.contains("seed submitted"), "{}: {said}", rig.session);
        let seed = std::fs::read_to_string(rig.dir.join("seed.scout.md")).expect("the kept text");
        assert!(seed.contains(&rig.session), "the text names its session");
        // A paste sends each line feed as a carriage return, and so does the Enter behind it.
        assert_eq!(
            taken(rig, tool, seed.len()).replace('\r', "\n").trim_end(),
            seed.trim_end(),
            "{}",
            rig.session
        );
    }
}

#[test]
fn sameslot_codex_gets_the_text_of_its_own_session() {
    each_agent_gets_the_text_of_its_own_session("codex");
}

/// Claude takes the other path of a first message, on which nobody compares the box with the text.
#[test]
fn sameslot_claude_gets_the_text_of_its_own_session() {
    each_agent_gets_the_text_of_its_own_session("claude");
}
