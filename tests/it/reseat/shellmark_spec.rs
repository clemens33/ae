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
