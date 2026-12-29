//! Restore races at baseline 719c5d23: scan output is frozen before the competing effect.
use super::*;

const GONE: &str = "saved record gone before the lifecycle lock";

const AFTER_SCAN: &str = r#"
if ((grep { $_ eq 'list-sessions' } @ARGV) && !-e $ENV{AE_LSP_ONCE}) {
    my $countfile = "$ENV{AE_LSP_ONCE}.count";
    my $count = 0;
    if (open(my $old, '<', $countfile)) { $count = <$old> || 0; close($old); }
    $count++;
    open(my $next, '>', $countfile) or die "count: $!";
    print $next $count; close($next) or die "close count: $!";
    # List 1 is the scan's, before the launch. List 2 is the launch's own
    # probe: its preflight saw the record, and the lock is not taken yet.
    my $target = $ENV{AE_LSP_FAULT} =~ /^(guard|late-rename)$/ ? 2 : 1;
    if ($count == $target) {
    open(my $once, '>', $ENV{AE_LSP_ONCE}) or die "once: $!";
    print $once "applied\n"; close($once) or die "close once: $!";
    open(my $listed, '-|', $ENV{AE_LAUNCHX_REAL_TMUX}, @ARGV) or die "snapshot: $!";
    print while <$listed>;
    close($listed) or die "snapshot failed: $?";
    my $fault = $ENV{AE_LSP_FAULT};
    if ($fault eq 'gone') {
        rename($ENV{AE_LSP_META}, "$ENV{AE_LSP_META}.saved") or die "withdraw meta: $!";
    } elsif ($fault eq 'guard') {
        open(my $stamp, '>', $ENV{AE_LSP_STAMP}) or die "stamp: $!";
        print $stamp "1\n"; close($stamp) or die "close stamp: $!";
    } elsif ($fault eq 'running') {
        system($ENV{AE_LAUNCHX_REAL_TMUX}, '-u', '-S', $ENV{AE_LSP_SOCKET},
            'new-session', '-d', '-s', 'held', '-c', $ENV{AE_LSP_PROJECT}) == 0
            or die "concurrent session create: $?";
    } elsif ($fault =~ /-rename$/) {
        rename($ENV{AE_LSP_DIR}, "$ENV{AE_LSP_DIR}-new") or die "move session: $!";
        symlink("$ENV{AE_LSP_DIR}-new", $ENV{AE_LSP_DIR}) or die "leave alias: $!";
        system($ENV{AE_LAUNCHX_REAL_TMUX}, '-u', '-S', $ENV{AE_LSP_SOCKET},
            'new-session', '-d', '-s', 'held-new', '-c', $ENV{AE_LSP_PROJECT}) == 0
            or die "live owner: $?";
    } else { die "unknown fault: $fault"; }
    exit 0;
    }
}
"#;

#[test]
fn launchsplit_restore_rechecks_record_guard_and_running_name_after_scan() {
    skips_after_scan(&[
        ("gone", GONE),
        ("guard", "launched again since the scan"),
        ("running", "already running"),
    ]);
}

#[test]
fn launchsplit_restore_keeps_the_alias_of_a_rename_before_its_preflight() {
    skips_after_scan(&[("early-rename", GONE)]);
}

#[test]
fn launchsplit_restore_keeps_the_alias_of_a_rename_after_its_preflight() {
    skips_after_scan(&[("late-rename", GONE)]);
}

fn skips_after_scan(races: &[(&str, &str)]) {
    for &(fault, reason) in races {
        let fleet = Fleet::new(&format!("lsp-{fault}"));
        fleet.missing("held", 600, Some(60));
        let dir = fleet.dir("held");
        let meta = dir.join("meta");
        let before = std::fs::read(&meta).unwrap_or_else(|why| panic!("saved metadata: {why}"));
        let journal = dir.join("events.jsonl");
        let journal_before =
            std::fs::read(&journal).unwrap_or_else(|why| panic!("saved journal: {why}"));
        let stamp = dir.join(".launch-attempt");
        let stamp_before =
            std::fs::read(&stamp).unwrap_or_else(|why| panic!("saved launch attempt: {why}"));
        let mut command = fleet.command(&["--no-attach"]);
        let log = crate::session_launch::launchx_trace_command(&mut command, &fleet.scratch);
        let wrapper = fleet.scratch.join("trace-bin/tmux");
        let original = std::fs::read_to_string(&wrapper)
            .unwrap_or_else(|why| panic!("existing tmux wrapper: {why}"));
        let marker = "exec {$ENV{AE_LAUNCHX_REAL_TMUX}}";
        assert_eq!(original.matches(marker).count(), 1, "one insertion point");
        std::fs::write(
            &wrapper,
            original.replace(marker, &format!("{AFTER_SCAN}\n{marker}")),
        )
        .unwrap_or_else(|why| panic!("controlled competing effect after real scan: {why}"));
        let once = fleet.scratch.join("after-scan");
        command
            .env("AE_LSP_ONCE", &once)
            .env("AE_LSP_FAULT", fault)
            .env("AE_LSP_DIR", &dir)
            .env("AE_LSP_META", &meta)
            .env("AE_LSP_STAMP", &stamp)
            .env("AE_LSP_SOCKET", &fleet.socket)
            .env("AE_LSP_PROJECT", &fleet.project);
        let result = command
            .output()
            .unwrap_or_else(|why| panic!("guarded restore: {why}"));
        success(&result);
        assert_eq!(
            std::fs::read(&once).unwrap_or_else(|why| panic!("effect applied: {why}")),
            b"applied\n"
        );
        let alias = std::fs::read_link(&dir).ok();
        let renamed = fault.ends_with("-rename");
        let kept = fleet.dir(if renamed { "held-new" } else { "held" });
        assert_eq!(
            String::from_utf8_lossy(&result.stderr),
            format!("ae: skipped held: {reason}\n"),
            "fault={fault}, alias={alias:?}"
        );
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            stdout.contains("ae: restoring held ("),
            "scan never selected restore: {stdout}"
        );
        assert!(
            !stdout.contains("ae: restored held ("),
            "skip counted as restored: {stdout}"
        );
        let trace = crate::session_launch::launchx_trace_text(&log, &fleet.scratch, false);
        assert!(
            !trace.contains("\tnew-session\t"),
            "product rebuilt after skip: {trace}"
        );
        assert!(
            !trace.contains("\tkill-session\t"),
            "product killed a concurrent launch: {trace}"
        );
        unchanged(&kept.join("events.jsonl"), &journal_before);
        if fault == "gone" {
            assert!(!meta.exists(), "restore republished withdrawn record");
            unchanged(&dir.join("meta.saved"), &before);
        } else {
            unchanged(&kept.join("meta"), &before);
        }
        if fault != "guard" {
            unchanged(&kept.join(".launch-attempt"), &stamp_before);
        }
        assert_eq!(
            fleet.names(),
            if fault == "running" {
                vec!["held", "keeper"]
            } else if renamed {
                vec!["held-new", "keeper"]
            } else {
                vec!["keeper"]
            }
        );
        // A skip takes no name: old helper paths must still reach the live owner.
        assert_eq!(alias, renamed.then_some(kept), "fault={fault}");
    }
}
