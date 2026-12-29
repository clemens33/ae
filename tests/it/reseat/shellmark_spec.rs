//! Issue 6: the real reseat must keep the original process until the marker
//! disappears. The vendor substitute only redraws the two measured frames.

#![allow(
    clippy::expect_used,
    reason = "fixture setup failures name the missing fact"
)]

use super::Rig;
use std::fs;
use std::time::{Duration, Instant};

const REPLAY: &str = r#"
use strict;
use warnings;
my $root = '__ROOT__';
system('stty raw -echo 2>/dev/null');
binmode(STDOUT, ':raw');
$| = 1;
sub draw {
    my ($ended) = @_;
    my $name = $ended ? 'ended' : 'running';
    open(my $frame, '<:raw', "$root/$name") or die;
    local $/;
    my $screen = <$frame>;
    close($frame);
    $screen =~ s/\n\z//;
    $screen =~ s/\n/\r\n/g;
    print "\e[H\e[2J$screen";
    open(my $receipt, '>', "$root/drawn.$$.tmp") or die;
    print $receipt $ended ? 'ended' : '__MARKER__';
    close($receipt);
    rename("$root/drawn.$$.tmp", "$root/drawn.$$") or die;
}
draw(0);
while (!-e "$root/end-work") { select(undef, undef, undef, 0.05); }
draw(1);
while (1) { select(undef, undef, undef, 0.05); }
"#;

fn refusal_then_move(tool: &str, marker: &str, marker_text: &str, running: &str, ended: &str) {
    let rig = Rig::new(&format!("shellmark{tool}"));
    fs::write(rig.scratch.join("running"), running).expect("running capture");
    fs::write(rig.scratch.join("ended"), ended).expect("ended capture");
    fs::write(
        rig.scratch.join(format!("{tool}.pl")),
        REPLAY
            .replace("__ROOT__", &rig.scratch.display().to_string())
            .replace("__MARKER__", marker),
    )
    .expect("vendor frame replay");
    rig.seat_rows("spawned.0", "scout", tool, tool);
    let pane = rig.new_pane("spawned.0", "scout");
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "80", "-y", "40"])
            .0
    );
    rig.start(&pane, "spawned.0", tool);
    let pid = rig.tool_pid(&pane, tool).expect("running predecessor");
    assert!(rig.capture(&pane).contains(marker));

    let reseat = || {
        rig.run_top(
            &rig.main_pane,
            &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
        )
    };
    let (code, out, err) = reseat();
    assert_eq!(code, Some(1), "out={out} err={err}");
    let refusal = err
        .lines()
        .find(|line| line.starts_with("Error:"))
        .expect("refusal line");
    let advice = refusal.to_ascii_lowercase();
    assert!(refusal.contains(marker_text), "{err}");
    assert!(advice.contains("end the background work"), "{err}");
    assert!(advice.contains("--stop-unknown"), "{err}");
    assert!(advice.contains("kill"), "{err}");
    assert_eq!(rig.tool_pid(&pane, tool), Some(pid));
    assert_eq!(rig.meta_row("profile.spawned.0"), format!("fake-{tool}"));

    fs::write(rig.scratch.join("end-work"), "").expect("work ends");
    let receipt = rig.scratch.join(format!("drawn.{pid}"));
    let deadline = Instant::now() + Duration::from_secs(30);
    while fs::read_to_string(&receipt).unwrap_or_default() != "ended"
        || rig.capture(&pane).contains(marker)
    {
        assert!(Instant::now() < deadline, "ended frame never drawn");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(rig.tmux(&["clear-history", "-t", &pane]).0);
    assert_eq!(rig.tool_pid(&pane, tool), Some(pid));

    let (code, out, err) = reseat();
    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(out.contains("reseated scout"), "{out}");
    assert!(rig.tool_pid(&pane, tool).is_none());
    assert!(rig.tool_pid(&pane, "opencode").is_some());
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-opencode");
}

#[test]
fn shellmark_claude_running_shell_refuses_until_it_ends() {
    refusal_then_move(
        "claude",
        "1 shell · ↓ to manage",
        "1 shell",
        include_str!("../../fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc"),
        include_str!(
            "../../fixtures/harness-state/shellmark/shell-ended-fullscreen-2.1.357-80x24.esc"
        ),
    );
}

#[test]
fn shellmark_codex_running_terminal_refuses_until_it_ends() {
    refusal_then_move(
        "codex",
        "1 background terminal running",
        "1 background terminal running",
        include_str!("../../fixtures/codex-composer/codex-background-terminal-0.180.0-80x30.esc"),
        include_str!("../../fixtures/codex-composer/codex-background-ended-0.180.0-80x30.esc"),
    );
}

// ---- slice sidesplit: an open side chat of Codex

/// The footer of the main thread while a side chat is open, at every width.
const SIDE_CHAT: &str = "⌃/ for side";

/// A person has a side chat open, and a stop would end it. The main box is empty and no turn runs, so
/// the seat takes messages. That is no leave to end it. Once the side chat is closed, the same move
/// goes, also when the transcript quotes the footer.
fn side_chat_keeps_its_seat(columns: &str, open: &str, closed: &str) {
    let rig = Rig::new(&format!("sidekeep{columns}"));
    let quote = format!("the footer said {SIDE_CHAT}");
    let closed = closed.replacen("\n\n", &format!("\n  {quote}\n"), 1);
    for (name, screen) in [("running", open), ("ended", closed.as_str())] {
        fs::write(rig.scratch.join(name), screen).expect("a recorded screen");
    }
    fs::write(
        rig.scratch.join("codex.pl"),
        REPLAY
            .replace("__ROOT__", &rig.scratch.display().to_string())
            .replace("__MARKER__", SIDE_CHAT),
    )
    .expect("vendor frame replay");
    rig.seat_rows("spawned.0", "scout", "codex", "codex");
    let pane = rig.new_pane("spawned.0", "scout");
    let size = ["resize-window", "-t", &pane, "-x", columns, "-y", "30"];
    assert!(rig.tmux(&size).0);
    rig.start(&pane, "spawned.0", "codex");
    let pid = rig.tool_pid(&pane, "codex").expect("running predecessor");

    let reseat = || {
        rig.run_top(
            &rig.main_pane,
            &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
        )
    };
    let (code, out, err) = reseat();
    assert_eq!(code, Some(1), "out={out} err={err}");
    assert_eq!(rig.tool_pid(&pane, "codex"), Some(pid), "{err}");
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-codex", "{err}");

    fs::write(rig.scratch.join("end-work"), "").expect("the side chat ends");
    let receipt = rig.scratch.join(format!("drawn.{pid}"));
    let deadline = Instant::now() + Duration::from_secs(30);
    while fs::read_to_string(&receipt).unwrap_or_default() != "ended"
        || !rig.capture(&pane).contains(&quote)
    {
        assert!(Instant::now() < deadline, "ended frame never drawn");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Codex draws in the alternate screen, so no row of the older frame stays above it.
    assert!(rig.tmux(&["clear-history", "-t", &pane]).0);
    let (code, out, err) = reseat();
    assert_eq!(code, Some(0), "out={out} err={err}");
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-opencode");
}

#[test]
fn sidesplit_an_open_side_chat_keeps_its_seat_until_it_is_closed() {
    side_chat_keeps_its_seat(
        "100",
        include_str!("../../fixtures/sidesplit/codex-side-draft-0.180.0-100x30.esc"),
        include_str!("../../fixtures/sidesplit/codex-alone-0.180.0-100x30.esc"),
    );
}

/// Below 100 columns the side chat stands behind the main thread, and only the footer names it.
#[test]
fn sidesplit_a_side_chat_behind_the_main_thread_keeps_its_seat_too() {
    side_chat_keeps_its_seat(
        "80",
        include_str!("../../fixtures/sidesplit/codex-main-0.180.0-80x30.esc"),
        include_str!("../../fixtures/codex-composer/codex-background-ended-0.180.0-80x30.esc"),
    );
}

// ---- slice reviewsmall, C6: the background refusal gives back the whole move

/// A move away from a `tool` whose background work runs, with a client or a tier.
/// The refusal repeats the command as it was typed, with the flag. That command
/// then makes the same move, to the ordinary fake Codex.
fn refusal_repeats(tag: &str, tool: &str, frame: &str, marker: &str, tail: &[&str]) -> Rig {
    let rig = Rig::new(tag);
    let script = rig.scratch.join(format!("{tool}.pl"));
    let ordinary = fs::read_to_string(&script).expect("the ordinary fake");
    fs::write(rig.scratch.join("running"), frame).expect("running capture");
    fs::write(
        &script,
        REPLAY
            .replace("__ROOT__", &rig.scratch.display().to_string())
            .replace("__MARKER__", marker),
    )
    .expect("vendor frame replay");
    rig.seat_rows("spawned.0", "scout", tool, tool);
    let pane = rig.new_pane("spawned.0", "scout");
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "80", "-y", "40"])
            .0
    );
    rig.start(&pane, "spawned.0", tool);
    super::spare_client(&rig, (tail == ["--fast"]).then_some("spawned.0"));
    let pid = rig.tool_pid(&pane, tool).expect("running predecessor");
    // Only the next start reads the script again.
    fs::write(&script, ordinary).expect("the successor's fake");

    let mut args = vec!["reseat", &rig.session, "scout"];
    args.extend_from_slice(tail);
    let (code, out, err) = rig.run_top(&rig.main_pane, &args);
    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(err.contains("background work still runs"), "{err}");
    assert_eq!(rig.tool_pid(&pane, tool), Some(pid), "{err}");
    let expected = format!("ae {} --stop-unknown", args.join(" "));
    let printed = err
        .split_once("run: ")
        .and_then(|(_, rest)| rest.split_once(" — "))
        .map(|(command, _)| command);
    assert_eq!(printed, Some(expected.as_str()), "{err}");

    let repeat: Vec<&str> = expected.split(' ').skip(1).collect();
    // The fake Codex draws no composer, so its first turn may stay unsent and
    // the exit code says so. Only the move itself is judged here.
    let (_, out, err) = rig.run_top(&rig.main_pane, &repeat);
    let next = rig.tool_pid(&pane, "codex");
    assert!(
        next.is_some() && next != Some(pid),
        "{expected}: out={out} err={err}"
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-codex");
    rig
}

#[test]
fn reviewsmall_the_background_refusal_repeats_the_client() {
    let rig = refusal_repeats(
        "bgclient",
        "claude",
        include_str!("../../fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc"),
        "1 shell · ↓ to manage",
        &["--using", "fake-codex@spare"],
    );
    assert_eq!(rig.meta_row("client.spawned.0"), "spare");
}

#[test]
fn reviewsmall_the_background_refusal_repeats_the_tier_alone() {
    let rig = refusal_repeats(
        "bgtier",
        "codex",
        include_str!("../../fixtures/codex-composer/codex-background-terminal-0.180.0-80x30.esc"),
        "1 background terminal running",
        &["--fast"],
    );
    assert_eq!(rig.meta_row("tier.spawned.0"), "fast");
    let argv = rig.launched();
    assert!(argv.contains("-c service_tier=priority"), "{argv}");
}
