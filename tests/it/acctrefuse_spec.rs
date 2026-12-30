//! A seat choice that names a client on the default Claude account, with a profile that pins
//! `CLAUDE_CONFIG_DIR`, contradicts itself. A start, a spawn and a reseat refuse it before any
//! effect and print the two commands that work. A recorded pair of that kind still resumes.
//! Oracle: the owner's ruling and the receipts of the fake tool, never the resolver of ae.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "independent acceptance owns its config, stores, sockets and fake tools"
)]

use std::process::Output;

use super::cli::{byte_tree, git_in};
use super::clientfollow_resume_spec::{Rig, Shape, success};

const KEY: &str = "CLAUDE_CONFIG_DIR";
/// In place of a value for X: the caller has no HOME.
const NO_HOME: &str = "no HOME";
/// No archive and no conversation has this id.
const UNKNOWN: &str = "0199c0de-1234-4890-abcd-ef0123456789";
/// The answer to a start from the unknown archive that passed every check of its seats.
const ADMITTED: &str = "no archive";
/// Whether a refusal prints the command of one way. `None` leaves it open.
const YES: Option<bool> = Some(true);
const NO: Option<bool> = Some(false);

/// `plain` and `other` are two binaries on the default account.
const IDENTITY: &str = "\
[clients]
plain = ROOT/a/claude
other = ROOT/b/claude
work = ROOT/b/claude config_home=ROOT/store-b
cx = ROOT/a/codex

[profiles]
pinned = \"PINNED ROOT/harness.pl --model same\"
clean = \"CLEAN ROOT/harness.pl --model same\"
";

/// Write the config with the first words of both profiles and the rows of approved pairs. KEY,
/// ROOT and SECRET stand for the variable, the private folder and a made-up key.
fn configure(rig: &Rig, pinned: &str, clean: &str, pairs: &str) {
    let identity = IDENTITY
        .replace("PINNED", pinned)
        .replace("CLEAN", clean)
        .replace("KEY", KEY)
        .replace("SECRET", &format!("sk-{}", "a".repeat(20)))
        .replace("ROOT", &rig.scratch.display().to_string());
    let extra = format!("[features]\nworktree = on\n[client_pairs]\n{pairs}");
    rig.write_config(&identity, &extra, false);
}

/// A start on the private server, with `x` as the caller's variable X, or without HOME. It leaves
/// a marker file once every check before the lock has passed.
fn start(rig: &Rig, x: Option<&str>, words: &[&str]) -> Output {
    let mut cmd = rig.command();
    cmd.arg(ae::cli::LAUNCH)
        .arg("--home")
        .arg(&rig.home)
        .arg("--cwd")
        .arg(&rig.project)
        .arg("--global")
        .arg(&rig.config)
        .args(["--server-kind", "socket", "--server"])
        .arg(rig.scratch.join("sock"))
        .args(["--no-attach", "--test-pre-lock-marker", "--", "--local"])
        .args(words)
        .env_remove("X");
    match x {
        Some(NO_HOME) => cmd.env_remove("HOME"),
        Some(x) => cmd.env("X", x),
        None => &mut cmd,
    };
    cmd.output().expect("real start")
}

/// A start that ends at the unknown archive, before it creates anything, if its seats pass.
fn judge(rig: &Rig, x: Option<&str>, seats: &[&str]) -> Output {
    let words = [&["cfsession"][..], seats, &["--from", UNKNOWN]].concat();
    start(rig, x, &words)
}

fn said(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Both streams of a command.
fn both(out: &Output) -> String {
    format!("{}\n{}", said(out), String::from_utf8_lossy(&out.stdout))
}

/// The words of `text` without quotes and closing marks, each choice as `--option value`.
/// `--seat lead=p` is the long form of `--lead p`.
fn words(text: &str) -> Vec<String> {
    text.replace(['\'', '"', '`', '(', ')'], "")
        .replace("ae: ", "")
        .replace("--seat=", "--seat ")
        .replace("--seat lead=", "--lead ")
        .replace("--seat colead=", "--colead ")
        .replace("--lead=", "--lead ")
        .replace("--colead=", "--colead ")
        .replace("--using=", "--using ")
        .split_whitespace()
        .map(|word| word.trim_end_matches(['.', ',', ';', ':']).to_owned())
        .collect()
}

/// Whether `text` prints `command` in one line: its names, at once its choice, and no second one.
/// So the parsers take this choice, and not as a part of the task or as the value of an option.
fn prints(text: &str, command: &str) -> bool {
    let command = words(command);
    let option = &command[command.len() - 2];
    text.lines().map(words).any(|line| {
        line.split(|word| word == "ae").skip(1).any(|found| {
            found
                .strip_prefix(&command[1..])
                .is_some_and(|rest| !rest.contains(option))
        })
    })
}

/// Whether `text` holds the last `count` words of `command`, whatever stands before them.
fn holds(text: &str, command: &str, count: usize) -> bool {
    let command = words(command);
    words(text)
        .windows(count)
        .any(|found| command.ends_with(found))
}

/// Whether `err` tells the caller to define a row in `table`.
fn asks(err: &str, table: &str) -> bool {
    err.contains(table)
        && words(&err.to_lowercase())
            .iter()
            .any(|word| word == "define")
}

/// The names of the checks that do not hold.
fn failed<const N: usize>(checks: [(&'static str, bool); N]) -> Vec<&'static str> {
    checks
        .into_iter()
        .filter(|(_, holds)| !holds)
        .map(|(name, _)| name)
        .collect()
}

/// What a refusal of `command`, which ends in `pinned@<client>`, does wrong. `ways` are the bare
/// profile and the clean profile with the same client.
fn faults(out: &Output, command: &str, ways: [Option<bool>; 2]) -> Vec<&'static str> {
    let (err, all) = (said(out), both(out));
    let (bare, client) = command.rsplit_once('@').expect("a pair");
    let clean = command.replace("pinned@", "clean@");
    // A command that works stands there in full. The choice of any other stands there nowhere.
    let way = |line: &str, works: Option<bool>| match works {
        Some(true) => prints(&err, line),
        Some(false) => !holds(&all, line, 2),
        None => true,
    };
    failed([
        ("refuses", !out.status.success()),
        ("names the profile", err.contains("pinned")),
        ("names its variable", err.contains(KEY)),
        ("names the client", err.contains(client)),
        ("names the default account", err.contains("default")),
        ("keeps other settings", !all.contains("dummy")),
        ("keeps the arguments", !all.contains("harness.pl")),
        (
            "prints nothing hidden and no key",
            !all.contains('\u{200b}') && !all.contains("sk-aaaa"),
        ),
        ("does not repeat the command", !holds(&all, command, 3)),
        ("the way to the account of the profile", way(bare, ways[0])),
        ("the way to the default account", way(&clean, ways[1])),
    ])
}

#[track_caller]
fn refused(out: &Output, command: &str, ways: [Option<bool>; 2]) {
    let missed = faults(out, command, ways);
    assert!(
        missed.is_empty(),
        "{command} missed {missed:?}:\n{}",
        said(out)
    );
}

#[test]
fn a_command_counts_only_with_its_own_names_and_choice() {
    let bare = "ae @s spawn w --using p";
    // The text, whether it prints the command, and whether it makes this choice at all.
    for (text, printed, chosen) in [
        ("Run 'ae @s spawn w --using p'.", true, true),
        ("ae @s spawn w --using=p --worktree t", true, true),
        ("ae @s spawn w -- --using p", false, true),
        ("ae @s spawn w --using p --using q", false, true),
        ("ae @t spawn w --using p", false, true),
        ("ae @s spawn w or ae @t spawn w --using p", false, true),
        ("ae @s spawn x --using=p", false, true),
        ("/state/s/spawn w --using p", false, true),
        ("ae @s spawn w --using p-old", false, false),
        ("ae @s spawn w --using p@c", false, false),
    ] {
        let seen = (prints(text, bare), holds(text, bare, 2));
        assert_eq!(seen, (printed, chosen), "{text}");
    }
    for choice in ["--lead=p", "--seat lead=p", "--seat=lead=p"] {
        let text = format!("ae s {choice}");
        assert!(prints(&text, "ae s --lead p"), "{text}");
    }
    // The same for the row of an approved pair.
    assert!(holds("Add 'p = c'.", "p = c", 3));
    for near in ["my-p = c", "p = c-old", "my-p = c-old"] {
        assert!(!holds(near, "p = c", 3), "{near}");
    }
}

#[test]
fn a_start_refuses_the_default_account_with_a_pinned_profile() {
    let rig = Rig::new("acct-refuse", Shape::ExplicitSolo);
    std::fs::create_dir(&rig.home).expect("a state root, where the marker can appear");
    let marker = rig.home.join(ae::session_launch::TEST_PRE_LOCK_MARKER);
    let root = rig.scratch.display().to_string();
    let mut wrong = Vec::new();
    // The first words of the profile, the folder that the refusal shows, and whether it must offer
    // the clean profile. Where that one lacks other settings, it may ask for a new one instead.
    for (pinned, folder, clean) in [
        ("KEY=/fixed/a plain", "/fixed/a", YES),
        ("KEY=$HOME/fixed plain", "ROOT/fixed", YES),
        ("KEY=${HOME}/.claude plain", "ROOT/.claude", YES),
        ("HOME=/elsewhere KEY=$HOME/fixed plain", "ROOT/fixed", None),
        ("KEY='/fixed/$X' plain", "/fixed/$X", YES),
        ("KEY=$X/a KEY=/fixed/b plain", "/fixed/b", YES),
        ("env -u KEY KEY=/fixed/b plain", "/fixed/b", None),
        ("env KEY=/fixed \"OTHER=$X\" plain", "/fixed", None),
        ("KEY=/early env -u $X KEY=/fixed/b plain", "/fixed/b", None),
        ("A=$X B=dummy KEY=/fixed/a plain --x $X", "/fixed/a", None),
        // Absolute in every case, but not one proved folder.
        ("KEY=/fixed/$X plain", "", YES),
        ("KEY=/fixed${X:+${Y-/side}} plain", "", YES),
        // Proved, but with a hidden character or a key in it. The text may leave the folder out or
        // print it with that part replaced.
        ("KEY=/odd/a\u{200b}b plain", "", YES),
        ("KEY=/odd/SECRET plain", "", YES),
    ] {
        configure(&rig, pinned, "plain", "");
        let [unset, set] = [None, Some(KEY)].map(|x| judge(&rig, x, &["--lead", "pinned@plain"]));
        let err = said(&unset);
        let shown = (!folder.is_empty()).then_some(true);
        let mut missed = faults(&unset, "ae cfsession --lead pinned@plain", [shown, clean]);
        missed.extend(failed([
            (
                "stops before the lock",
                std::fs::remove_file(&marker).is_err(),
            ),
            ("does not read X", both(&unset) == both(&set)),
            (
                "shows the proved folder",
                err.contains(&folder.replace("ROOT", &root)),
            ),
            (
                "hides any other folder",
                shown.is_some() || !both(&unset).contains("/fixed"),
            ),
            (
                "leads to the default account",
                prints(&err, "ae cfsession --lead clean@plain") || asks(&err, "[profiles]"),
            ),
        ]));
        if !missed.is_empty() {
            wrong.push(format!("{pinned} missed {missed:?}:\n{err}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(byte_tree(&rig.home).is_empty(), "a refusal writes nothing");
    assert!(!rig.tmux(&["list-sessions"]).0, "a refusal starts nothing");
}

#[test]
fn every_seat_choice_of_a_start_is_judged() {
    let rig = Rig::new("acct-choices", Shape::ExplicitSolo);
    std::fs::create_dir(&rig.home).expect("a state root, where the marker can appear");
    // The clean profile, the seats, both ways, and the table in which the caller must define one.
    for (clean, seats, ways, table) in [
        ("plain", "--seat lead=pinned@plain", [YES, YES], ""),
        ("plain", "--colead pinned@plain", [YES, YES], ""),
        // A good first choice does not cover a later one.
        ("plain", "--lead clean --colead pinned@plain", [None; 2], ""),
        // `other` is another binary, so the bare profile is not the same start.
        (
            "plain",
            "--lead pinned@other",
            [NO, YES],
            "[clients]|[profiles]",
        ),
        // No profile here is free of the variable.
        (
            "KEY=/fixed/c plain",
            "--lead pinned@plain",
            [YES, NO],
            "[profiles]",
        ),
    ] {
        configure(&rig, "KEY=/fixed/a plain", clean, "");
        let out = judge(&rig, None, &seats.split(' ').collect::<Vec<_>>());
        refused(&out, &format!("ae cfsession {seats}"), ways);
        let err = said(&out);
        let named = table.is_empty() || table.split('|').any(|one| asks(&err, one));
        assert!(named, "{seats} asks for {table}: {err}");
    }
    assert!(byte_tree(&rig.home).is_empty(), "a refusal writes nothing");
    assert!(!rig.tmux(&["list-sessions"]).0, "a refusal starts nothing");
}

#[test]
fn both_start_commands_of_the_refusal_run() {
    let rig = Rig::new("acct-start", Shape::ExplicitSolo);
    std::fs::create_dir(rig.scratch.join(".claude")).expect("the default account");
    configure(&rig, "KEY=ROOT/store-a plain", "plain", "");
    for (name, choice, store) in [
        ("first", "pinned", "store-a"),
        ("second", "clean@plain", ".claude"),
    ] {
        std::fs::write(&rig.receipt, "").expect("fresh receipts");
        success(&start(&rig, None, &[name, "--lead", choice]));
        rig.wait_exec("a", store);
        let default = rig.execs().contains("RAW_CONFIG_DIR=<unset>");
        assert_eq!(default, store == ".claude", "{choice}: {}", rig.execs());
    }
    let out = start(&rig, None, &["cfsession", "--lead", "pinned@plain"]);
    refused(&out, "ae cfsession --lead pinned@plain", [YES, YES]);
    assert!(!rig.dir().exists(), "a refusal records no session");
    assert!(!rig.tmux(&["has-session", "-t", "=cfsession"]).0);

    // The first label on a stopped seat is a new choice too, although the folder is the same. A
    // start cannot move the conversation, so the default account is no way here.
    assert!(rig.tmux(&["kill-session", "-t", "=first"]).0);
    let out = start(&rig, None, &["first", "--lead", "pinned@plain"]);
    refused(&out, "ae first --lead pinned@plain", [YES, NO]);
    assert!(!rig.tmux(&["has-session", "-t", "=first"]).0);
}

#[test]
fn a_choice_without_a_proved_contradiction_gets_the_answer_of_before() {
    let rig = Rig::new("acct-admit", Shape::ExplicitSolo);
    std::fs::create_dir(&rig.home).expect("a state root, where the marker can appear");
    let marker = rig.home.join(ae::session_launch::TEST_PRE_LOCK_MARKER);
    // A caller's variable can change these paths or remove the pin. The check of the store may
    // refuse them one day. The new refusal has no proof for them.
    let open = "no archive|unknown conversation store";
    for (pinned, choice, answer) in [
        ("KEY=/fixed plain", "pinned", ADMITTED),
        ("work", "pinned@plain", ADMITTED),
        ("HOME=/elsewhere plain", "pinned@plain", ADMITTED),
        ("KEY=/fixed env -u KEY plain", "pinned@plain", ADMITTED),
        ("KEY=/fixed env -i plain", "pinned@plain", ADMITTED),
        ("CODEX_HOME=/fixed cx", "pinned@cx", ADMITTED),
        ("KEY=$X/guess plain", "pinned@plain", open),
        ("KEY=$HOMEX/guess plain", "pinned@plain", open),
        ("KEY=${KEY:-/fixed} plain", "pinned@plain", open),
        ("KEY=/fixed env -u $X plain", "pinned@plain", open),
        // These two are judged without HOME. Then the check of the store reads them from the root.
        ("KEY=$HOME/guess plain", "pinned@plain", open),
        ("KEY=${HOME}/guess plain", "pinned@plain", open),
        // The older refusals come first and keep their words.
        ("KEY= plain", "pinned@plain", "is empty or unresolved"),
        ("KEY=$X plain", "pinned@plain", "is empty or unresolved"),
        ("KEY=fixed plain", "pinned@plain", "not an absolute path"),
        ("KEY=\"'/$X\" plain", "pinned@plain", "not an absolute path"),
        ("KEY=/fixed plain", "pinned@work", "both profile and client"),
        ("KEY=/fixed plain", "pinned@cx", "never the harness adapter"),
    ] {
        configure(&rig, pinned, "plain", "");
        let lost = (pinned.contains("HOME/") || pinned.contains("HOME}/")).then_some(NO_HOME);
        for x in [lost, lost.or(Some(KEY))] {
            let out = judge(&rig, x, &["--lead", choice]);
            let err = said(&out);
            let known = answer.split('|').any(|one| err.contains(one));
            assert!(known, "{pinned}, {choice}, X={x:?}: {err}");
            let guessed = ["/fixed", "/guess"].map(|path| both(&out).contains(path));
            assert_eq!(guessed, [false; 2], "{pinned}, {choice}, X={x:?}: {err}");
            let passed = std::fs::remove_file(&marker).is_ok();
            assert_eq!(passed, err.contains(ADMITTED), "{pinned}, {choice}: {err}");
        }
    }
}

#[test]
fn a_spawn_refuses_before_it_creates_anything() {
    let rig = Rig::new("acct-spawn", Shape::ExplicitSolo);
    std::fs::create_dir(rig.scratch.join(".claude")).expect("the default account");
    git_in(&rig.project, &["init", "-q", "-b", "main"]);
    git_in(
        &rig.project,
        &["commit", "-q", "--allow-empty", "-m", "base"],
    );
    let approve = |pairs| configure(&rig, "KEY=ROOT/store-a plain", "plain", pairs);
    approve("clean = plain\n");
    rig.launch();
    // Every spawn asks for a worktree with its own name.
    let spawn = |name, choice| {
        rig.command()
            .args(["@cfsession", "spawn", name, "--using", choice])
            .args(["--worktree", name, "--", "synthetic acceptance task"])
            .output()
            .expect("real spawn")
    };
    let tree = |name: &str| rig.scratch.join("project-wt").join(name);
    for (name, choice, store) in [
        ("first", "pinned", "store-a"),
        ("second", "clean@plain", ".claude"),
    ] {
        success(&spawn(name, choice));
        rig.wait_exec("a", store);
        assert!(tree(name).is_dir(), "{name} has a worktree");
    }
    let third = || spawn("third", "pinned@plain");
    let command = "ae @cfsession spawn third --using pinned@plain";
    // The approval is judged first, as for every other pair.
    let out = third();
    assert!(said(&out).contains("is not an approved pair"), "{out:?}");
    // The way to the default account needs an approval of its own.
    approve("pinned = plain\n");
    let out = third();
    refused(&out, command, [YES, None]);
    let (err, global) = (said(&out), rig.config.display().to_string());
    let place = err.contains("[client_pairs]") && (err.contains(&global) || err.contains("global"));
    let row = holds(&err, "clean = plain", 3);
    assert!(place && row, "the missing row and its place: {err}");
    // Two rows of one profile are both void. So the text prints one row, and it keeps `work`.
    approve("pinned = plain\nclean = work\n");
    let out = third();
    refused(&out, command, [YES, None]);
    let text = said(&out).replace(' ', "");
    let kept = ["clean=work,plain", "clean=plain,work"].map(|row| text.contains(row));
    assert!(kept.contains(&true), "both clients in one row: {out:?}");
    approve("pinned = plain\nclean = plain\n");
    refused(&third(), command, [YES, YES]);
    // Here the bare profile is another command, so it is no way to the pinned account.
    let project = "[profiles]\npinned = \"plain --model project\"\n";
    std::fs::write(rig.project.join(".ae/config"), project).expect("project config");
    refused(&third(), command, [NO, YES]);

    assert!(!rig.meta().contains("spawned.2"), "{}", rig.meta());
    let panes = ["spawned.1", "spawned.2"].map(|slot| rig.pane(slot).is_some());
    assert_eq!(panes, [true, false], "the second worker, no third");
    assert!(!tree("third").exists(), "a refusal leaves no worktree");
    let journal = std::fs::read_to_string(rig.dir().join("events.jsonl")).expect("journal");
    assert!(!journal.contains("third"), "{journal}");
}

/// A session with a live worker on the account store-b, and approvals for both ways. The fake tool
/// writes no conversation, so the rig does it: a move carries the file along.
fn working(tag: &str) -> Rig {
    let rig = Rig::new(tag, Shape::ExplicitSolo);
    std::fs::create_dir(rig.scratch.join(".claude")).expect("the default account");
    let pairs = "pinned = plain\nclean = plain, work\n";
    configure(&rig, "KEY=ROOT/store-a plain", "plain", pairs);
    rig.launch();
    success(&rig.spawn("helper", "clean@work"));
    rig.wait_exec("b", "store-b");
    rig.provider_history("store-b");
    rig
}

fn reseat(rig: &Rig, using: &str) -> Output {
    rig.command()
        .args(["reseat", "cfsession", "helper", "--using", using])
        .arg("--stop-unknown")
        .output()
        .expect("real human reseat")
}

#[test]
fn both_reseat_commands_of_the_refusal_run() {
    let rig = working("acct-moves");
    for (using, store) in [("pinned", "store-a"), ("clean@plain", ".claude")] {
        success(&reseat(&rig, using));
        rig.wait_exec("a", store);
        // The conversation has a new id now.
        rig.provider_history(store);
    }
}

#[test]
fn a_reseat_refuses_while_the_tool_lives_on() {
    let rig = working("acct-reseat");
    let pane = rig.pane("spawned.0").expect("live pane");
    // The shell of the pane outlives a stopped tool, so its command in front is the witness.
    let facts = || {
        let front = "#{pane_pid} #{pane_current_command}";
        let front = rig.tmux(&["display-message", "-p", "-t", &pane, front]);
        assert!(front.0, "the pane is gone: {}", front.1);
        (rig.meta(), rig.execs(), front)
    };
    let before = facts();
    let out = reseat(&rig, "pinned@plain");
    let command = "ae reseat cfsession helper --using pinned@plain";
    refused(&out, command, [YES, YES]);
    assert_eq!(facts(), before, "a refusal stops and records nothing");
}

/// A stopped session whose lead was recorded as `pinned@plain` while the client owned the account
/// store-a. Now the profile pins that account, and the client is on the default one.
fn recorded(tag: &str) -> Rig {
    let rig = Rig::new(tag, Shape::ExplicitSolo);
    std::fs::create_dir(rig.scratch.join(".claude")).expect("the default account");
    configure(&rig, "plain", "plain", "");
    let store = rig.scratch.join("store-a");
    let owned = format!("/a/claude config_home={}\n", store.display());
    let text = std::fs::read_to_string(&rig.config).expect("config");
    std::fs::write(&rig.config, text.replacen("/a/claude\n", &owned, 1)).expect("client account");
    success(&start(&rig, None, &["cfsession", "--lead", "pinned@plain"]));
    stop(&rig);
    configure(&rig, "KEY=ROOT/store-a plain", "plain", "pinned = plain\n");
    rig
}

/// Stop the session once its lead ran on store-a, and begin with fresh receipts.
fn stop(rig: &Rig) {
    rig.wait_exec("a", "store-a");
    assert!(rig.tmux(&["kill-session", "-t", "=cfsession"]).0);
    std::fs::write(&rig.receipt, "").expect("fresh receipts");
}

#[test]
fn a_recorded_pair_resumes_and_takes_a_named_conversation() {
    let rig = recorded("acct-recorded");
    // Inside double quotes a single quote belongs to the value, so the first two paths are relative.
    for pinned in [
        "KEY=\"'/$X\" plain",
        "env \"KEY='/$X\" plain",
        "KEY=ROOT/store-a plain",
    ] {
        configure(&rig, pinned, "plain", "pinned = plain\n");
        success(&start(&rig, None, &["cfsession", "--lead", "pinned@plain"]));
        stop(&rig);
    }
    success(&start(&rig, None, &["cfsession"]));
    rig.wait_exec("a", "store-a");
    // The answer to an unknown conversation comes after the judgement of the account.
    for using in [&[][..], &["--using", "pinned@plain"][..]] {
        let out = rig
            .command()
            .args(["reseat", "cfsession", "lead", "--conversation", UNKNOWN])
            .args(using)
            .output()
            .expect("real human reseat");
        assert!(said(&out).contains("no login holds"), "{using:?}: {out:?}");
    }
    // The record speaks for its own seat only. In a new session the words are a new choice.
    let out = start(&rig, None, &["elsewhere", "--lead", "pinned@plain"]);
    refused(&out, "ae elsewhere --lead pinned@plain", [YES, YES]);
    assert!(!rig.home.join("sessions/elsewhere").exists());
}

#[test]
fn a_recorded_pair_without_its_store_row_resumes_only_as_recorded() {
    let rig = recorded("acct-no-row");
    let forget = || rig.set_row("config_home.main", None);
    forget();
    success(&start(&rig, None, &["cfsession"]));
    stop(&rig);
    // The resume recorded the store again.
    forget();
    let before = rig.meta();
    let out = start(&rig, None, &["cfsession", "--lead", "pinned@plain"]);
    // The recorded client refuses the bare profile, so that command would not run.
    refused(&out, "ae cfsession --lead pinned@plain", [NO, None]);
    // The start without a choice still works, as above. So the text prints it, with no option.
    let text = words(&format!("{} .", said(&out)));
    let alone = |found: &[String]| found[..2] == ["ae", "cfsession"] && !found[2].starts_with('-');
    assert!(text.windows(3).any(alone), "resume as recorded: {out:?}");
    assert_eq!(rig.meta(), before);
    assert!(!rig.tmux(&["has-session", "-t", "=cfsession"]).0);
}
