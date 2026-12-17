//! The tool's own file watcher is not a job (owner report 2026-12-17): Claude
//! Code keeps `git fsmonitor--daemon run` under a session-leading shell of its
//! own for as long as it lives, so a finished seat drew the background mark.
//! The rows are the macOS process table of such a seat; [`WATCHER_ARGS`] is what
//! `ps -ww -o args=` printed for its shell.

use super::{PsArgv, background_task, parse_stat_table, set_watchers_aside, task_running};

const SEAT: &str = "1 0 Ss /sbin/launchd\n4606 1 Ss tmux\n69389 4606 Ss -fish\n\
70774 69389 S+ /Users/example/.local/bin/claude\n";
const WATCHER: &str = "34872 70774 Ss /bin/sh\n34885 34872 S /opt/homebrew/bin/git\n\
34886 34872 S /bin/sh\n";
const JOB: &str = "36124 70774 Ss /bin/zsh\n36188 36124 S bash\n54722 36188 S sleep\n";
const GIT_JOB: &str = "36124 70774 Ss /bin/zsh\n36188 36124 S /usr/bin/git\n";

const WATCHER_ARGS: &str = r#"/bin/sh -c exec 3<&0; "$@" & watcher=$!; (read -r _ <&3; kill 0) & stopper=$!; wait $watcher; kill $stopper sh /opt/homebrew/bin/git -c protocol.ext.allow=never -c core.alternateRefsCommand=f() { git --git-dir="$1" for-each-ref --format='%(objectname)'; }; f -c submodule.recurse=false -c log.showSignature=false -c format.pretty=medium -c mailmap.blob= -c gc.auto=0 -c maintenance.auto=false -c diff.autoRefreshIndex=false -c hook.applypatch-msg.enabled=false -c hook.pre-applypatch.enabled=false -c hook.post-applypatch.enabled=false -c hook.pre-commit.enabled=false -c hook.pre-merge-commit.enabled=false -c hook.prepare-commit-msg.enabled=false -c hook.commit-msg.enabled=false -c hook.post-commit.enabled=false -c hook.pre-rebase.enabled=false -c hook.post-checkout.enabled=false -c hook.post-merge.enabled=false -c hook.pre-push.enabled=false -c hook.pre-receive.enabled=false -c hook.update.enabled=false -c hook.proc-receive.enabled=false -c hook.post-receive.enabled=false -c hook.post-update.enabled=false -c hook.reference-transaction.enabled=false -c hook.push-to-checkout.enabled=false -c hook.pre-auto-gc.enabled=false -c hook.post-rewrite.enabled=false -c hook.sendemail-validate.enabled=false -c hook.fsmonitor-watchman.enabled=false -c hook.p4-changelist.enabled=false -c hook.p4-prepare-changelist.enabled=false -c hook.p4-post-changelist.enabled=false -c hook.p4-pre-submit.enabled=false -c hook.post-index-change.enabled=false --literal-pathspecs -c core.hooksPath=/dev/null -c core.fsmonitor= -c core.askPass= -c core.quotePath=false -c core.safecrlf=false fsmonitor--daemon run"#;

/// One row of the argv read, as `ps` prints it.
#[allow(
    clippy::similar_names,
    reason = "pid and ppid are the canonical process-table field names"
)]
fn printed(pid: u32, ppid: u32, stat: &str, argv: &str) -> String {
    format!("{pid:>5} {ppid:>5} {stat:<4} {argv}\n")
}

/// The watcher's own row of that read.
fn watcher_row() -> String {
    printed(34872, 70774, "Ss", WATCHER_ARGS)
}

/// What both readers say of the seat once the snapshot set its watcher aside,
/// with `answer` as what the argv read prints (`None` is a failed read), and
/// the pids of each read it was asked.
fn reading(rows: &str, answer: Option<&str>) -> (Option<bool>, Option<bool>, Vec<Vec<u32>>) {
    let mut table = parse_stat_table(rows).expect("rows parse");
    let mut asked = Vec::new();
    set_watchers_aside(&mut table, |pids| {
        asked.push(pids.to_vec());
        answer.map(str::to_owned)
    });
    (
        task_running(Some(&table), 69389, "claude"),
        background_task(Some(&table), 70774),
        asked,
    )
}

#[test]
fn the_tools_own_file_watcher_is_not_a_job() {
    assert_eq!(
        reading(&format!("{SEAT}{WATCHER}"), Some(&watcher_row())),
        (Some(false), Some(false), vec![vec![34872]])
    );
}

#[test]
fn a_real_job_beside_the_watcher_still_counts() {
    let (task, background, _) = reading(&format!("{SEAT}{WATCHER}{JOB}"), Some(&watcher_row()));
    assert_eq!((task, background), (Some(true), Some(true)));
}

#[test]
fn one_read_asks_for_every_candidate_and_a_git_job_still_counts() {
    // A job shell that runs git is a candidate too: one read asks for both, and
    // its own argv keeps it a job.
    let answer = format!(
        "{}{}",
        watcher_row(),
        printed(36124, 70774, "Ss", "/bin/zsh -c eval 'git fetch'")
    );
    assert_eq!(
        reading(&format!("{SEAT}{WATCHER}{GIT_JOB}"), Some(&answer)),
        (Some(true), Some(true), vec![vec![34872, 36124]])
    );
}

#[test]
fn only_the_watchers_own_argv_is_set_aside() {
    let other_program = WATCHER_ARGS.replace("/opt/homebrew/bin/git", "/usr/bin/make");
    let other_command = WATCHER_ARGS.replace("fsmonitor--daemon run", "fetch origin");
    let other_script = WATCHER_ARGS.replace("kill $stopper", "kill $stopper; sleep 600");
    let rows = format!("{SEAT}{WATCHER}");
    for argv in [
        other_program.as_str(),
        other_command.as_str(),
        other_script.as_str(),
        "/bin/sh -c git fsmonitor--daemon run",
        &WATCHER_ARGS.replacen("/bin/sh ", "/usr/bin/python3 ", 1),
    ] {
        let (task, background, _) = reading(&rows, Some(&printed(34872, 70774, "Ss", argv)));
        assert_eq!((task, background), (Some(true), Some(true)), "{argv}");
    }
}

#[test]
fn a_read_that_does_not_confirm_the_watcher_leaves_the_job() {
    let rows = format!("{SEAT}{WATCHER}");
    for (why, answer) in [
        ("the read failed", None),
        ("the read printed nothing", Some(String::new())),
        (
            "another parent",
            Some(printed(34872, 1, "Ss", WATCHER_ARGS)),
        ),
        (
            "no longer a session leader",
            Some(printed(34872, 70774, "S", WATCHER_ARGS)),
        ),
        ("another pid", Some(printed(99, 70774, "Ss", WATCHER_ARGS))),
        (
            "an unreadable state",
            Some(printed(34872, 70774, "?Ns", WATCHER_ARGS)),
        ),
        ("a zombie", Some(printed(34872, 70774, "Zs", WATCHER_ARGS))),
    ] {
        let (task, background, _) = reading(&rows, answer.as_deref());
        assert_eq!((task, background), (Some(true), Some(true)), "{why}");
    }
}

#[test]
fn a_row_the_read_was_not_asked_about_keeps_its_flag() {
    // The job shell has no git child, so it is no candidate, whatever the read
    // prints about it.
    let answer = format!(
        "{}{}",
        watcher_row(),
        printed(36124, 70774, "Ss", WATCHER_ARGS)
    );
    let (task, background, _) = reading(&format!("{SEAT}{WATCHER}{JOB}"), Some(&answer));
    assert_eq!((task, background), (Some(true), Some(true)));
}

#[test]
fn the_watcher_hides_no_unreadable_row() {
    let (task, background, _) = reading(
        &format!("{SEAT}{WATCHER}99 70774 ?N (ae)\n"),
        Some(&watcher_row()),
    );
    assert_eq!((task, background), (None, None));
}

#[test]
fn only_a_claude_shell_with_a_git_child_is_asked_about() {
    for rows in [
        // codex runs git under a session-leading shell of its own.
        "800 69389 S+ codex\n801 800 Ss /bin/zsh\n802 801 S git\n",
        // An idle claude: MCP children and a shell with no git under it.
        "90 70774 S /bin/sh\n91 90 S docker\n92 70774 Ss /bin/zsh\n93 92 S cargo\n",
        // A shell that leads no session, and one that is not directly under
        // claude.
        "94 70774 S /bin/sh\n95 94 S git\n96 94 S /bin/sh\n97 96 Ss /bin/sh\n98 97 S git\n",
        // A finished watcher.
        "34872 70774 Zs /bin/sh\n34885 34872 S git\n",
        // An unreadable shell, a finished git child and an unreadable one.
        "34872 70774 ?Ns /bin/sh\n34885 34872 S git\n",
        "34872 70774 Ss /bin/sh\n34885 34872 Z git\n",
        "34872 70774 Ss /bin/sh\n34885 34872 ?N git\n",
    ] {
        let (_, _, asked) = reading(&format!("{SEAT}{rows}"), None);
        assert_eq!(asked, Vec::<Vec<u32>>::new(), "{rows}");
    }
}

#[test]
fn the_argv_read_names_the_candidates_at_unlimited_width() {
    assert_eq!(
        PsArgv::args_of(&[34872, 36124]).as_args(),
        ["-ww", "-o", "pid=,ppid=,stat=,args=", "-p", "34872,36124"]
    );
}
