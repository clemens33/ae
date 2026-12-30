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
    my $target = $ENV{AE_LSP_FAULT} =~ /^(guard|late-(proved-)?rename)$/ ? 2 : 1;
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
        rename("$ENV{AE_LSP_DIR}/meta.proved", $ENV{AE_LSP_META})
            or die "rename the record: $!" if $fault =~ /proved/;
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

/// The same skip when ae can prove the successor: the log has the row and the record the name.
#[test]
fn launchsplit_restore_skips_a_proved_rename_too() {
    skips_after_scan(&[("early-proved-rename", GONE), ("late-proved-rename", GONE)]);
}

/// What `ae rename held held-new` leaves in the session: its row by the writer of the product,
/// and the record under the new name, which the competing effect puts in place.
fn prove_rename(dir: &Path) -> std::io::Result<PathBuf> {
    use ae::session_notice::{RENAME_ACTION, RENAME_ACTOR};
    let now = ae::time::Timestamp::now();
    let row = ae::state::event_line(now, RENAME_ACTOR, RENAME_ACTION, "", "held -> held-new");
    ae::store::open(dir).append_event(&row)?;
    let meta = std::fs::read_to_string(dir.join("meta"))?;
    assert_eq!(meta.matches("session=held\n").count(), 1, "{meta}");
    let renamed = meta.replace("session=held\n", "session=held-new\n");
    std::fs::write(dir.join("meta.proved"), renamed)?;
    Ok(dir.join("meta.proved"))
}

/// The fixture is a real proof: the owner's own start is told the successor.
fn tells_the_owner(fleet: &Fleet) {
    let out = fleet.run(&["held", "--no-attach"]);
    let said = String::from_utf8_lossy(&out.stderr);
    let now = "a session named 'held' was renamed; that session is now 'held-new'";
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains(now), "{said}");
}

fn skips_after_scan(races: &[(&str, &str)]) {
    for &(fault, reason) in races {
        let fleet = Fleet::new(&format!("lsp-{fault}"));
        fleet.missing("held", 600, Some(60));
        let dir = fleet.dir("held");
        let meta = dir.join("meta");
        let mut record = meta.clone();
        if fault.contains("proved") {
            record = prove_rename(&dir).unwrap_or_else(|why| panic!("a proved rename: {why}"));
        }
        let before = std::fs::read(&record).unwrap_or_else(|why| panic!("saved metadata: {why}"));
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
        if fault.contains("proved") {
            tells_the_owner(&fleet);
        }
    }
}
