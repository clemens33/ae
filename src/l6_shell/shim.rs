//! Session helpers as LINKS to the core.
//!
//! A helper IS the core, reached through a symlink named `send`, `ask`,
//! `watchdog` and so on. The dispatch is this module: the core reads the
//! BASENAME of `argv[0]`, and derives the session directory from its dirname.
//!
//! A helper has TWO accepted spellings and this module owns both, because a
//! second helper table is a second set of names to drift. The LINK
//! (`<state-root>/sessions/<session>/send lead "hi"`) names its session by the
//! path it was invoked through; the SHORT FORM (`ae @<session> send lead "hi"`)
//! names it with a marked first word to the core's own argv. Both end at the
//! same [`Helper`], the same [`translate`] and the same dispatch, and a helper
//! reached by BARE name is still refused by [`bare_refusal`] — a name with no
//! `/` and no `@` has no session to derive and ae will not guess one.
//!
//! What the short form does NOT carry is AUTHORITY. It selects the session
//! directory a helper acts on, nothing else: caller identity stays whatever the
//! live pane proves, exactly as it does through the link.
//!
//! It is also CANONICAL-NAME-ONLY. [`short_form`] asks
//! [`crate::session_launch::name::is_session_name`] and nothing else, while the
//! commands that address an EXISTING session also admit a name retained from
//! before that grammar (`lib.rs::session_name_usable`). So a pre-grammar session
//! is reachable by its LINK alone — deliberately: the marker is a new spelling,
//! not the one place such a name would finally be normalised, and its refusal
//! prints the path spelling that works.

use std::path::{Component, Path, PathBuf};

/// One session helper: the file name, the core entry it runs, and the words it
/// prepends to the caller's argv.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Helper {
    /// The file name in the session directory.
    pub name: &'static str,
    /// The core entry the link runs.
    pub entry: &'static str,
    /// Words inserted between the session directory and the caller's argv.
    pub prefix: &'static [&'static str],
    /// The helper's argv grammar and purpose, printed without session access.
    pub usage: &'static str,
}

/// Goal usage shared with the legacy internal entry's usage errors.
pub const GOAL_USAGE: &str = "Usage: goal            # show the session goal\n       goal <text>     # set it (one line)\n       goal --clear    # remove it\n";

pub(crate) const SAY_USAGE: &str = "Usage: say [text…]\nRecord a line in the session journal; no arguments reads stdin.\nThe orchestrator's lead-pair lines appear in ae web and ae chat.\nOther seats and ordinary sessions count the line in chat coverage.\nWith [telegram] enabled, a running Telegram bridge forwards lead-pair lines\nfrom sessions in its scope. Restart it after you change scope or also.\nWorkers can send or ask their lead to reach the human.\n";

/// THE helper set — the names a session directory holds, and the only names
/// this dispatch answers to.
pub const HELPERS: [Helper; 29] = [
    Helper {
        name: "send",
        usage: "Usage: send [--cross-session] <agent-name|pane-id|@session:agent> <message>\nDeliver a message to another agent.\n",
        entry: crate::cli::SEND,
        prefix: &[],
    },
    Helper {
        name: "relay",
        usage: "Usage: relay <session[:agent]> (--owner-input <ask-id> | --quote <words> [--said <time>] | --interim-ruling) --task <text> [--context <text>]\n       relay --status <request-id>\nSend one tracked ask from the orchestrator or read its status. Include the owner's stored ask, a quote or an interim ruling with the task.\n",
        entry: crate::cli::RELAY,
        prefix: &[],
    },
    Helper {
        name: "ask",
        usage: "Usage: ask [--cross-session] <agent-name|pane-id|@session:agent> <question>\nSend a tracked question that requires a reply.\n",
        entry: crate::cli::ASK,
        prefix: &[],
    },
    Helper {
        name: "review",
        usage: "Usage: review [--cross-session] <agent-name|pane-id|@session:agent> <request>\nRequest a tracked critical review.\n",
        entry: crate::cli::REVIEW,
        prefix: &[],
    },
    Helper {
        name: "reply",
        usage: "Usage: reply [--as <agent>] <request-id> <message>\nReply to a logged ask or review.\n",
        entry: crate::cli::REPLY,
        prefix: &[],
    },
    Helper {
        name: "withdraw",
        usage: "Usage: withdraw <request-id> <reason>\nWithdraw an open ask or review you sent.\n",
        entry: crate::cli::WITHDRAW,
        prefix: &[],
    },
    Helper {
        name: "accept",
        usage: "Usage: accept <request-id> <note>\nAccept an open ask or review sent to you; a reply is still owed.\n",
        entry: crate::cli::ACCEPT,
        prefix: &[],
    },
    Helper {
        name: "requests",
        usage: "Usage: requests [mine|inbox|all] [--limit N]\n       requests --verify <request-id>\n       requests --show <request-id>\nInspect tracked requests, look up the stored record of the owner's words or read a request and its reply in full.\n",
        entry: crate::cli::REQUESTS,
        prefix: &[],
    },
    Helper {
        name: "state",
        usage: "Usage: state [working|waiting-user|waiting-agent|blocked|done] [reason]\n       state waiting-agent --on <agent|session:agent|@session> <reason>\n       state working --until <duration> <reason>   (your own job, at most 4h)\nShow or declare your work state. Use -- before a reason that mentions --until or --on.\n",
        entry: crate::cli::STATE,
        prefix: &[],
    },
    Helper {
        name: "mark-done",
        usage: "Usage: mark-done [message]\nDeclare done with an optional message. Use -- before a message that mentions --until or --on.\n",
        entry: crate::cli::STATE,
        prefix: &["done"],
    },
    Helper {
        name: "say",
        usage: SAY_USAGE,
        entry: crate::cli::SAY,
        prefix: &[],
    },
    Helper {
        name: "memo",
        usage: "Usage: memo add [--topic <topic>] <text> | read [--all] [--topic <topic>] | list | show <topic> | tail [n]\nWrite or read durable session memory. Use memo add -- before text that mentions --topic. Use list for the bare read (newest record per topic) or show <topic> for read --topic <topic> (newest 5 records). An empty topic selects every record. The --all flag lifts either bound: read --all gives every record and read --all --topic <topic> gives one topic's full history.\n",
        entry: crate::cli::MEMO,
        prefix: &[],
    },
    Helper {
        name: "goal",
        usage: GOAL_USAGE,
        entry: crate::cli::GOAL,
        prefix: &[],
    },
    Helper {
        name: "desk",
        usage: "Usage: desk show\n       desk set [--dry-run] [<file>|-]\n       desk check [--all]\n       desk backlog show\n       desk backlog set [<file>|-]\nShow the orchestrator board in the form `desk set` reads, replace the whole board from a file or standard input (orchestrator seat only), or check it against what ae owes the owner (read-only). Add --dry-run to set to validate without writing. A bare desk shows it. The backlog is a second list of parked items that the board never shows: `desk backlog set` replaces it whole (orchestrator seat only). To move an item off the board, run `desk backlog set` with the item first and `desk set` without it only after that exits 0.\n",
        entry: crate::cli::DESK,
        prefix: &[],
    },
    Helper {
        name: "peek",
        usage: "Usage: peek <agent> [lines]\nCapture recent pane output for inspection.\n",
        entry: crate::cli::PEEK,
        prefix: &[],
    },
    Helper {
        name: "peak",
        usage: "Usage: peak <agent> [lines]\nAlias for peek: capture recent pane output.\n",
        entry: crate::cli::PEEK,
        prefix: &[],
    },
    Helper {
        name: "agents",
        usage: "Usage: agents [--all]\nList session agents, or all running sessions' agents.\n",
        entry: crate::cli::AGENTS,
        prefix: &[],
    },
    Helper {
        name: "quota",
        usage: "Usage: quota\nShow cached quota windows and effective headroom.\n",
        entry: crate::cli::QUOTA,
        prefix: &[],
    },
    Helper {
        name: "usage",
        usage: "Usage: usage [--hourly]\nShow this session's offline token usage and reference-price spend.\n--hourly: six UTC hour buckets, no prices.\n",
        entry: crate::cli::USAGE,
        prefix: &[],
    },
    Helper {
        name: "focus",
        usage: "Usage: focus <agent>\nSwitch tmux focus to an agent's pane.\n",
        entry: crate::cli::FOCUS,
        prefix: &[],
    },
    Helper {
        name: "interrupt",
        usage: "Usage: interrupt [--cross-session] <agent-name|pane-id|@session:agent> [message]\nCancel an agent's current turn.\n",
        entry: crate::cli::INTERRUPT,
        prefix: &[],
    },
    Helper {
        name: "resubmit",
        usage: "Usage: resubmit [--cross-session] <agent-name|pane-id|@session:agent>\nPress the submit key once on text ae pasted into that seat and never saw submitted.\nRefuses, and changes nothing, unless the box shows exactly that text and the seat is idle. A paste from before ae kept receipts is refused.\n",
        entry: crate::cli::RESUBMIT,
        prefix: &[],
    },
    Helper {
        name: "spawn",
        usage: "Usage: spawn <name> --using <profile[@client]|client:model[:effort]> [--dir <absolute path> | --worktree <branch> [--base <ref>]] [--role <role>] [--size <S|M|L>] [--fast|--no-fast] [--slim|--slim=bare] [--mcp NAME]... [--skill NAME]... [--] [prompt]\n       spawn <name> --role <role> --size <S|M|L> [--for AGENT] [--dry-run] [--dir <absolute path> | --worktree <branch> [--base <ref>]] [--fast|--no-fast] [--slim|--slim=bare] [--mcp NAME]... [--skill NAME]... [--] [prompt]\nChoose a profile with --using or let ae choose with both --role and --size. Automatic review requires --for AGENT.\nOn any automatic role, --for needs a live producer here and proof of a different provider. --dry-run checks the choice without starting a worker.\nAdd an agent to this session. Use -- before a prompt that mentions options. Direct client:model requests need ae features compose on in the global config. --dir starts it in that existing directory, e.g. its own git worktree, instead of the session's.\n--worktree creates a new branch at the session HEAD or --base commit. Enable it with ae features worktree on.\n--slim needs a named Claude or Codex profile (you or ae can choose it), a task and ae features slim on. --slim=bare also skips project rules.\nWith either slim form, repeat --mcp NAME for each account server and --skill NAME for each skill.\nAutomatic selection filters profiles for slim and speed options. --fast runs a codex agent at codex Fast mode (service tier priority), --no-fast at the standard tier; another tool refuses both.\n--role (build, review, navigate, chore, research or judge) and --size class the task for `ae stats tasks`; without them it is unclassified.\n",
        entry: crate::cli::SPAWN,
        prefix: &[],
    },
    Helper {
        name: "retire",
        usage: "Usage: retire <agent-name|pane-id> [--keep-worktree] [--drop-owed] [reason]\nRemove a spawned agent. The optional reason is journaled on the retire record.\nA dirty, unmerged or locked worktree that the worker still owns blocks retirement.\nFinish or abort any active git operation first. Otherwise merge or clean the tree.\nA complete patch match counts for a branch. A failed patch check blocks retirement.\nUse --keep-worktree only as the first word after the target to take over cleanup\nand journal the blocking paths.\nOpen tracked asks and reviews block retirement. Use --drop-owed before the reason,\nafter --keep-worktree if present, to close each owed request with a nonblank reason.\n",
        entry: crate::cli::RETIRE,
        prefix: &[],
    },
    Helper {
        name: "relaunch",
        usage: "Usage: relaunch <agent>\nRestart a provably dead seat in this session.\n",
        entry: crate::cli::RELAUNCH,
        prefix: &[],
    },
    Helper {
        name: "_register-sid",
        usage: "Usage: _register-sid <slot> [session-id]\nInternal: register the Codex session id; not for direct use.\n",
        entry: crate::cli::REGISTER_SID,
        prefix: &[],
    },
    Helper {
        name: "watchdog",
        usage: "Usage: watchdog [--interval <n>] [--quota-every-secs <n>] [--idle-nudge-secs <n>]\n       [--stale-secs <n>] [--max-nudges <n>] [--throttle-alert-cycles <n>]\n       [--undelivered-max <n>] [--quiet-beat-ms <n>] [--quiet-tries <n>]\n       [--quiet-panes-per-cycle <n>] [--sweep-secs <n>] [--sweep-retry-secs <n>]\n       [--sweep-retry-max <n>] [--tg-supervise-secs <n>]\nInternal: run the session watchdog; not for direct use.\n",
        entry: crate::cli::WATCHDOG_RUN,
        prefix: &[],
    },
    Helper {
        name: "loop",
        usage: "Usage: loop [watchdog options]\nInternal: deprecated alias for watchdog; not for direct use.\n",
        entry: crate::cli::WATCHDOG_RUN,
        prefix: &[],
    },
    Helper {
        name: "events-tail",
        usage: "Usage: events-tail\nInternal: show the live event log; not for direct use.\n",
        entry: crate::cli::EVENTS_TAIL,
        prefix: &[],
    },
];

/// The helper `name` names, if any.
#[must_use]
pub fn lookup(name: &str) -> Option<&'static Helper> {
    HELPERS.iter().find(|helper| helper.name == name)
}

/// Only the first word after a helper requests help; later flags are operands.
#[must_use]
pub fn help(helper: &Helper, tail: &[String]) -> Option<&'static str> {
    matches!(tail.first().map(String::as_str), Some("--help" | "-h")).then_some(helper.usage)
}

/// What `argv[0]` says this process is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// A helper link invoked by path: run `entry` against `dir`.
    Helper {
        /// The helper the basename named.
        helper: &'static Helper,
        /// The session directory, absolute.
        dir: PathBuf,
    },
    /// A helper name with no directory to derive a session from.
    Bare(&'static str),
    /// Not a helper at all — the core under its own name.
    Core,
}

/// Classify `program` (`argv[0]`) against the helper set, resolving a relative
/// directory against `cwd`.
#[must_use]
pub fn classify(program: &str, cwd: &Path) -> Invocation {
    let Some(base) = Path::new(program).file_name().and_then(|n| n.to_str()) else {
        return Invocation::Core;
    };
    let Some(helper) = lookup(base) else {
        return Invocation::Core;
    };
    let parent = Path::new(program).parent().unwrap_or(Path::new(""));
    if parent.as_os_str().is_empty() {
        return Invocation::Bare(helper.name);
    }
    let joined = if parent.is_absolute() {
        parent.to_path_buf()
    } else {
        cwd.join(parent)
    };
    Invocation::Helper {
        helper,
        dir: normalise(&joined),
    }
}

/// The one line a helper reached by name is refused with.
///
/// It names BOTH accepted spellings, because the refusal is the only place a
/// caller who typed the third one is reading.
#[must_use]
pub fn bare_refusal(name: &str) -> String {
    format!(
        "ae: '{name}' is a session helper — run it by its full path (<session-dir>/{name}) or as 'ae @<session> {name} …'; invoked by name it has no session directory to derive."
    )
}

/// The marker that makes a public `ae` argv a helper call: `ae @<session>
/// <helper> <args…>`. Attached to the session, so `ae @ send` is not it.
pub const SESSION_MARKER: char = '@';

/// The accepted spellings, printed under every refusal this route writes.
///
/// It names the link too: the short form is a second spelling, never a
/// replacement, and a caller who got the marker wrong may well want the path.
pub const SHORT_FORM_USAGE: &str = "Usage: ae @<session> <helper> [args…]   (example: ae @demo send lead 'ready')\n       the session's own link stays valid: <state-root>/sessions/<session>/<helper> [args…]";

/// What a public argv says about the short helper form.
///
/// Every arm is decided from the WORDS alone — the session still has to be
/// proven on disk by the caller, which is where the marker's one privilege
/// ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Short<'a> {
    /// No leading marker: this argv is not the short form and the ordinary
    /// route still owns it.
    Absent,
    /// A well-formed call, parsed and nothing more.
    Call {
        /// The session named after the marker, already through the grammar.
        session: &'a str,
        /// The helper the second word named.
        helper: &'static Helper,
        /// Every word after the helper, untouched.
        tail: &'a [String],
    },
    /// The marker was typed and the rest was not a helper call: the refusal to
    /// print, exit 2, with nothing on disk read and nothing written.
    Usage(String),
}

/// Classify a PUBLIC argv (the words after the program name) against the short
/// helper form.
///
/// The marker is parsed here, above every fall-through, so `@…` can never reach
/// the launch route and create, resume or rename a session.
#[must_use]
pub fn short_form(args: &[String]) -> Short<'_> {
    let Some(session) = args
        .first()
        .and_then(|word| word.strip_prefix(SESSION_MARKER))
    else {
        return Short::Absent;
    };
    if session.is_empty() {
        return Short::Usage(short_refusal("'@' names no session"));
    }
    // The canonical session-name grammar is also the traversal guard: it admits
    // no `/`, no `.` and no `..`, so a marked word can never leave the sessions
    // root.
    if !crate::session_launch::name::is_session_name(session) {
        return Short::Usage(short_refusal(&format!("'{session}' is not a session name")));
    }
    let Some(word) = args.get(1) else {
        return Short::Usage(short_refusal(&format!("'@{session}' names no helper")));
    };
    let Some(helper) = lookup(word) else {
        return Short::Usage(short_refusal(&format!("'{word}' is not a session helper")));
    };
    Short::Call {
        session,
        helper,
        tail: &args[2..],
    }
}

/// One refusal: what was wrong, then the spellings that are right.
fn short_refusal(why: &str) -> String {
    format!("ae: {why}.\n{SHORT_FORM_USAGE}\n")
}

/// Drop `.` components and resolve `..` lexically.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// The argv the dispatch hands to [`crate::cli::Request::parse`] for `helper`
/// in `dir`, given the words the caller typed after the helper's own name.
#[must_use]
pub fn translate(helper: &Helper, dir: &Path, tail: &[String]) -> Vec<String> {
    let mut argv = Vec::with_capacity(2 + helper.prefix.len() + tail.len());
    argv.push(helper.entry.to_owned());
    argv.push(dir.display().to_string());
    argv.extend(helper.prefix.iter().map(|word| (*word).to_owned()));
    argv.extend_from_slice(tail);
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_helper_has_usage_and_only_a_leading_flag_requests_it() {
        for helper in HELPERS {
            assert!(helper.usage.starts_with(&format!("Usage: {}", helper.name)));
            assert!(helper.usage.lines().count() >= 2, "grammar and purpose");
            assert_eq!(help(&helper, &[]), None);
            for flag in ["--help", "-h"] {
                assert_eq!(help(&helper, &[flag.to_owned()]), Some(helper.usage));
                assert_eq!(
                    help(&helper, &["operand".to_owned(), flag.to_owned()]),
                    None
                );
            }
        }
        for (name, target) in [("send", "lead"), ("reply", "request-id")] {
            let helper = lookup(name).expect("contract helper");
            let tail = [target.to_owned(), "--help".to_owned()];
            let translated = translate(helper, Path::new("/s/demo"), &tail);
            assert_eq!(&translated[2..], tail, "help remains the message body");
        }
    }

    #[test]
    fn a_link_invoked_by_path_names_its_own_session() {
        let Invocation::Helper { helper, dir } = classify("/s/tg1/send", Path::new("/anywhere"))
        else {
            panic!("a path invocation is a helper");
        };
        assert_eq!(helper.entry, crate::cli::SEND);
        assert_eq!(dir, Path::new("/s/tg1"));
    }

    #[test]
    fn a_relative_link_resolves_against_the_working_directory() {
        let Invocation::Helper { dir, .. } = classify("./peek", Path::new("/s/tg1")) else {
            panic!("a relative path invocation is a helper");
        };
        assert_eq!(dir, Path::new("/s/tg1"));
    }

    #[test]
    fn a_bare_helper_name_is_refused_by_name() {
        assert_eq!(classify("send", Path::new("/s")), Invocation::Bare("send"));
        assert!(bare_refusal("send").contains("<session-dir>/send"));
    }

    #[test]
    fn the_core_under_its_own_name_is_not_a_helper() {
        assert_eq!(
            classify("/opt/ae/ae-core", Path::new("/s")),
            Invocation::Core
        );
        assert_eq!(classify("ae", Path::new("/s")), Invocation::Core);
    }

    #[test]
    fn mark_done_is_state_done_with_the_rest_as_the_reason() {
        let helper = lookup("mark-done").expect("mark-done is a helper");
        let argv = translate(helper, Path::new("/s/tg1"), &["shipped".to_owned()]);
        assert_eq!(argv, ["_state", "/s/tg1", "done", "shipped"]);
    }

    #[test]
    fn relay_is_a_universal_link_to_its_privileged_core_entry() {
        let helper = lookup("relay").expect("relay is a helper");
        let argv = translate(
            helper,
            Path::new("/s/orchestrator"),
            &["work:lead".to_owned(), "ship it".to_owned()],
        );
        assert_eq!(argv, ["_relay", "/s/orchestrator", "work:lead", "ship it"]);
    }

    /// The lookup reads records. Its help promises no proof, so no reader takes
    /// a missing record for a missing permission.
    #[test]
    fn requests_help_describes_the_verify_lookup_as_a_record() {
        let usage = lookup("requests").expect("requests is a helper").usage;
        assert!(
            usage.contains("\n       requests --verify <request-id>\n"),
            "{usage}"
        );
        assert!(!usage.contains("prove"), "{usage}");
        assert!(usage.contains("record"), "{usage}");
    }

    #[test]
    fn quota_is_a_session_derived_read_only_helper() {
        let helper = lookup("quota").expect("quota is a helper");
        let argv = translate(helper, Path::new("/s/work"), &[]);
        assert_eq!(argv, ["_quota", "/s/work"]);
    }

    #[test]
    fn usage_is_a_session_derived_read_only_helper() {
        let helper = lookup("usage").expect("usage is a helper");
        let argv = translate(helper, Path::new("/s/work"), &[]);
        assert_eq!(argv, ["_usage", "/s/work"]);
        assert_eq!(HELPERS.len(), 29);
    }

    #[test]
    fn the_aliases_reach_the_same_entries_as_the_names_they_alias() {
        for (alias, name) in [("peak", "peek"), ("loop", "watchdog")] {
            let (a, n) = (lookup(alias).expect(alias), lookup(name).expect(name));
            assert_eq!(a.entry, n.entry, "{alias} aliases {name}");
            assert!(a.prefix.is_empty());
        }
    }

    #[test]
    fn the_short_form_takes_every_helper_name_and_no_other_word() {
        for helper in HELPERS {
            let argv = [
                "@demo".to_owned(),
                helper.name.to_owned(),
                "tail".to_owned(),
            ];
            let Short::Call {
                session,
                helper: taken,
                tail,
            } = short_form(&argv)
            else {
                panic!("'{}' is a helper, so the short form takes it", helper.name);
            };
            assert_eq!(session, "demo");
            assert_eq!(*taken, helper, "the one table answered");
            assert_eq!(tail, ["tail"], "the tail is untouched");
        }
        // A word the table does not hold is a usage error, never a core
        // command and never a session name.
        for word in ["list", "brief", "_launch", "sned", ""] {
            let argv = ["@demo".to_owned(), word.to_owned()];
            assert!(
                matches!(short_form(&argv), Short::Usage(_)),
                "'{word}' is not a helper"
            );
        }
    }

    #[test]
    fn the_short_form_answers_only_a_marked_first_word() {
        for argv in [vec![], vec!["send"], vec!["demo", "send"], vec!["list"]] {
            let argv: Vec<String> = argv.into_iter().map(str::to_owned).collect();
            assert_eq!(
                short_form(&argv),
                Short::Absent,
                "{argv:?} carries no marker, so the ordinary route still owns it"
            );
        }
    }

    #[test]
    fn a_marked_word_that_is_not_a_helper_call_is_a_usage_error_naming_the_spelling() {
        for argv in [
            vec!["@"],
            vec!["@", "send"],
            vec!["@demo"],
            vec!["@demo", "nosuch"],
            vec!["@..", "send"],
            vec!["@../escape", "send"],
            vec!["@a/b", "send"],
            vec!["@-lead", "send"],
            vec!["@.hidden", "send"],
        ] {
            let owned: Vec<String> = argv.iter().map(|word| (*word).to_owned()).collect();
            let Short::Usage(refusal) = short_form(&owned) else {
                panic!("{argv:?} is not a helper call");
            };
            assert!(
                refusal.contains("ae @<session> <helper>"),
                "{argv:?} must name the accepted spelling: {refusal}"
            );
            assert!(
                refusal.contains("the session's own link stays valid"),
                "{argv:?} must keep the path spelling on offer: {refusal}"
            );
        }
    }

    #[test]
    fn the_short_form_and_the_link_reach_one_translation() {
        // The fixed prefix is the proof: `mark-done` is `state done`, and the
        // short form gets it from the same table rather than a second copy.
        let argv = [
            "@demo".to_owned(),
            "mark-done".to_owned(),
            "shipped".to_owned(),
        ];
        let Short::Call { helper, tail, .. } = short_form(&argv) else {
            panic!("mark-done is a helper");
        };
        assert_eq!(
            translate(helper, Path::new("/s/demo"), tail),
            ["_state", "/s/demo", "done", "shipped"]
        );
        // And an alias lands on the entry it aliases, through the same route.
        for (alias, name) in [("peak", "peek"), ("loop", "watchdog")] {
            let aliased = ["@demo".to_owned(), alias.to_owned()];
            let named = ["@demo".to_owned(), name.to_owned()];
            let (Short::Call { helper: a, .. }, Short::Call { helper: n, .. }) =
                (short_form(&aliased), short_form(&named))
            else {
                panic!("{alias} and {name} are both helpers");
            };
            assert_eq!(a.entry, n.entry, "{alias} aliases {name}");
        }
    }

    #[test]
    fn the_bare_refusal_names_both_accepted_spellings() {
        let refusal = bare_refusal("send");
        assert!(refusal.contains("<session-dir>/send"), "{refusal}");
        assert!(refusal.contains("ae @<session> send"), "{refusal}");
    }

    #[test]
    fn every_helper_name_is_distinct() {
        let mut names: Vec<&str> = HELPERS.iter().map(|helper| helper.name).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(
            names.len(),
            count,
            "a duplicate name is a link written twice"
        );
    }
}
