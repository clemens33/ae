//! `ae <name> --setup <setup>`: the seats that really start, what is recorded, and what a later
//! start does with the record. Oracle: the locked rules, never the product's own output.
//! Child of `setups_spec`: the same fixture. Its config also has a roster on a decoy profile: a
//! start of the decoy proves that the roster was used where the setup or the record decides.

use super::*;

/// Signs its start with its pane, its program and the owner of the account it really uses, draws
/// the box of its tool and takes every text that is pasted and sent: a resumed Codex gets one.
/// Asked for its version it runs the script `ask-TOOL`, if there is one, answers and is no start.
const SIGNED: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my ($tool) = $0 =~ m{([^/]+)\z};
if (@ARGV == 1 && $ARGV[0] eq '--version') {
    open(my $asked, '>>', "@R/asked") or die;
    print $asked "$tool\n";
    close($asked);
    system('/bin/sh', "@R/ask-$tool") if -e "@R/ask-$tool";
    print "1.0.0\n";
    exit 0;
}
system("stty raw -echo 2>/dev/null");
binmode($_, ':raw') for (*STDIN, *STDOUT);
$| = 1;
my $codex = $tool eq 'codex';
my $home = ($codex ? $ENV{CODEX_HOME} : $ENV{CLAUDE_CONFIG_DIR}) // '-';
my ($who) = $home =~ m{([^/]+)\z};
if (open(my $in, '<', "$home/who")) { chomp($who = <$in>); }
open(my $log, '>>', "@R/started") or die;
print $log "$ENV{TMUX_PANE} $tool $who\n";
close($log);
my ($buf, $pasting, $ch) = ('', 0, '');
sub draw {
    (my $shown = $buf) =~ s/[\r\n]/ /g;
    print "\e[H\e[2Jfake transcript\r\n\e[1m", $codex ? "\xe2\x80\xba" : "\xe2\x9d\xaf";
    print "\e[0m\xc2\xa0$shown\r\n", $codex ? '' : "\xe2\x94\x80" x 400;
    print "\r\n  fake-model  ~/x\r\n";
}
print "\e[?2004h";
draw();
while (sysread(STDIN, $ch, 1)) {
    $buf .= $ch;
    if ($buf =~ s/\e\[200~\z//) { $pasting = 1; }
    elsif ($buf =~ s/\e\[201~\z//) { $pasting = 0; draw(); }
    elsif ($pasting) { $buf =~ s/\r\z/\n/; }
    elsif ($buf =~ s/[\r\n]\z//) { $buf = ''; draw(); }
    else { draw(); }
}
"#;
const DECOY: &str = "[roster]\nlead = decoy\nscout = decoy\nhelper = decoy\n[workspace]\n\
                     main = lead\nworkers = scout\nlayout = vertical\nchat = off\n\
                     watchdog = false\nauto_trust = off\nauto_upgrade = off\n";
/// The rows that say who sits where, on which account.
const SEATS: [&str; 5] = ["seat.", "profile.", "client.", "config_home.", "layout="];
/// The starts of the lead `a` and the colead `x`.
const PAIR: [&str; 2] = ["claude a", "codex x"];
const TWO_LABS: &str = "provider| labs";

/// The accounts of `list` with the decoy roster and `more` sections.
fn team(list: &str, more: &str) -> String {
    let rows = accounts(list).replacen("[profiles]\n", "[profiles]\ndecoy = @R/bin/idle\n", 1);
    format!("{rows}{DECOY}{more}")
}

/// A fixture with signing harnesses, on a private server that outlives each session.
fn lab(tag: &str, config: &str) -> Bench {
    let bench = Bench::new(tag, config);
    let decoy = "#!/bin/sh\necho \"$TMUX_PANE decoy -\" >>@R/started\nexec sleep 600\n";
    for (tool, text) in [("claude", SIGNED), ("codex", SIGNED), ("idle", decoy)] {
        let name = format!("bin/{tool}");
        bench.file(&name, text);
        crate::warm::script(&bench.root.join(name));
    }
    bench.keep();
    let shell = bench
        .world
        .tmux("set-option -g default-shell", &["/bin/sh"]);
    assert!(shell.0, "setup: the shell of each pane");
    bench
}

/// The words of `text`, a seat whole: `lead=PROFILE[@CLIENT]`.
fn tokens(text: &str) -> Vec<&str> {
    let edge = |ch: char| !ch.is_ascii_alphanumeric() && !"=@_-.".contains(ch);
    let real = |word: &&str| word.contains(|ch: char| ch.is_ascii_alphanumeric());
    let words = text.split(edge).map(|word| word.trim_matches('.'));
    words.filter(real).collect()
}

/// The seats that `text` names, in its order.
fn named(text: &str) -> String {
    let words = tokens(text).into_iter();
    let seats = words.filter(|word| word.starts_with("lead=") || word.starts_with("colead="));
    seats.collect::<Vec<_>>().join(" ")
}

impl Bench {
    /// Every start so far, sorted: `PANE PROGRAM ACCOUNT`.
    fn log(&self) -> Vec<String> {
        let text = fs::read_to_string(self.root.join("started")).unwrap_or_default();
        let mut log: Vec<String> = text.lines().map(str::to_owned).collect();
        log.sort_unstable();
        log
    }

    /// The one value of `row` in the record of `session`.
    #[track_caller]
    fn fact(&self, session: &str, row: &str) -> Option<String> {
        let (meta, key) = (self.meta(session), format!("{row}="));
        let mut held = meta.lines().filter_map(|line| line.strip_prefix(&key));
        let value = held.next().map(str::to_owned);
        assert!(held.next().is_none(), "one {row}: {meta}");
        value
    }

    /// The recorded seats, which no later start may change.
    fn seats(&self, session: &str) -> Vec<String> {
        let meta = self.meta(session);
        let kept = |line: &&str| SEATS.iter().any(|key| line.starts_with(key));
        let mut rows: Vec<String> = meta.lines().filter(kept).map(str::to_owned).collect();
        rows.sort_unstable();
        rows
    }

    /// `line` starts exactly `want` (`lead=PROFILE[@CLIENT] …`) in `session`: by its record, and
    /// by the `starts` that the harnesses sign, each in the pane of its seat. Only a start with a
    /// setup tells a choice.
    #[track_caller]
    fn launches(&self, line: &str, session: &str, want: &str, starts: &[&str]) -> Out {
        let _ = fs::remove_file(self.root.join("started"));
        self.seated(line, session, want, starts, self.run(line))
    }

    /// The same for a start that already gave `out`.
    #[track_caller]
    fn seated(&self, line: &str, session: &str, want: &str, starts: &[&str], out: Out) -> Out {
        assert_eq!(out.0, Some(0), "{line}: {out:?}");
        let slots = ["main", "worker.0", "worker.1"];
        let bound = |slot: &&str| self.fact(session, &format!("config_home.{slot}")).is_some();
        let ready = || self.log().len() >= starts.len() && slots[..starts.len()].iter().all(bound);
        let until = Instant::now() + PANE_WAIT;
        while !ready() {
            assert!(Instant::now() < until, "{line}: {:?} {out:?}", self.log());
            std::thread::sleep(Duration::from_millis(25));
        }
        let seat = |slot: &&str| {
            let name = self.fact(session, &format!("seat.{slot}"))?;
            let profile = self.fact(session, &format!("profile.{slot}"));
            let client = self.fact(session, &format!("client.{slot}"));
            let client = client.map_or_else(String::new, |label| format!("@{label}"));
            Some(format!("{name}={}{client}", profile.unwrap_or_default()))
        };
        let seated: Vec<String> = slots.iter().filter_map(seat).collect();
        assert_eq!(seated.join(" "), want, "{line}: {out:?}");
        let (target, format) = (format!("={session}:"), "#{@ae_slot} #{pane_id}");
        let list = "list-panes -s -t";
        let panes = self.world.tmux(list, &[&target, "-F", format]).1;
        let mut panes: Vec<_> = panes
            .lines()
            .filter_map(|line| line.split_once(' '))
            .collect();
        panes.retain(|(slot, _)| !slot.is_empty());
        panes.sort_unstable();
        let held: Vec<&str> = panes.iter().map(|(slot, _)| *slot).collect();
        assert_eq!(held, slots[..seated.len()], "{line}");
        let signed = panes.iter().zip(starts);
        let mut signed: Vec<String> = signed.map(|((_, id), by)| format!("{id} {by}")).collect();
        signed.sort_unstable();
        assert_eq!(self.log(), signed, "{line}: {out:?}");
        let chosen = named(&out.1) + &named(&out.2);
        assert!(
            line.contains("--setup") || chosen.is_empty(),
            "{line}: {out:?}"
        );
        out
    }

    /// A start with a setup: also the one line that names seats, with its name, exactly these seats
    /// and `because` before the reason, and the layout of its size.
    #[track_caller]
    fn sets_up(&self, line: &str, want: &str, starts: &[&str]) {
        let session = line.split(' ').next().expect("a name");
        let (_, setup) = line.split_once("--setup").expect("a setup");
        let setup = tokens(setup)[0].trim_start_matches('=');
        let out = self.launches(&format!("{line} --no-attach"), session, want, starts);
        let said = format!("{}\n{}", out.1, out.2);
        let told: Vec<&str> = said
            .lines()
            .filter(|line| !named(line).is_empty())
            .collect();
        assert_eq!(told.len(), 1, "one choice: {out:?}");
        let (_, reason) = told[0].split_once("because ").expect("a reason");
        assert_eq!(named(told[0]), want, "{line}: {out:?}");
        assert!(
            tokens(told[0]).contains(&setup),
            "the name of {setup}: {out:?}"
        );
        assert!(!tokens(reason).is_empty(), "a reason: {out:?}");
        assert!(!format!("{out:?}").contains("HIDDEN"), "{out:?}");
        let layout = ["lead-solo", "lead-pair"][starts.len() - 1];
        assert_eq!(self.fact(session, "layout").as_deref(), Some(layout));
    }

    /// `line` fails for its own cause, which `words` name (`ONE|OTHER, NEXT`; a short name stands
    /// alone), and leaves every file, pane and start as it was.
    #[track_caller]
    fn refuses(&self, line: &str, words: &str) {
        let format = "#{session_name} #{pane_id} #{pane_pid}";
        let panes = || self.world.tmux("list-panes -a -F", &[format]).1;
        let before = (self.state(), panes());
        let out = self.run(line);
        assert!(out.0.is_some_and(|code| code != 0), "{line}: {out:?}");
        assert!(
            !out.2.contains("unknown flag"),
            "{line}: its own cause: {out:?}"
        );
        let alone: Vec<&str> = out
            .2
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .collect();
        for word in words.split(", ") {
            let has = |word: &str| alone.contains(&word) || word.len() > 2 && out.2.contains(word);
            let said = word.split('|').any(has);
            assert!(said, "{line} names {word}: {out:?}");
        }
        assert!(!format!("{out:?}").contains("HIDDEN"), "{out:?}");
        self.untouched(&before.0, line);
        assert_eq!(panes(), before.1, "{line}");
    }

    /// `line` changed nothing since `before`. A new, empty lock of its session is no effect.
    #[track_caller]
    pub(super) fn untouched(&self, before: &State, line: &str) {
        let session = line.split(' ').next().expect("a name");
        let lock = self
            .root
            .join(format!("sessions/.lifecycle.{session}.lock"));
        let now = self.state();
        let empty = now
            .get(&lock)
            .is_some_and(|(kind, text)| kind.is_file() && text.is_empty());
        let mut changes = self.changes(before);
        changes.retain(|path| *path != lock || !empty || before.contains_key(path));
        assert!(changes.is_empty(), "{line} changed {changes:?}");
    }

    /// The seat of the orchestrator on the private server; from here on it is the caller.
    fn orchestrator(&mut self) -> PathBuf {
        let overlay = include_str!("../../contrib/aeorchestrator/orchestrator.config");
        self.file("orchestrator.config", overlay);
        let extra = self.full("meta_agent=true\nlocal_config=@R/orchestrator.config\n");
        let seat = self.world.session("orchestrator", "boss", &extra);
        let meta = self.meta("orchestrator") + &format!("main_pane={}\n", seat.pane);
        self.file("sessions/orchestrator/meta", &meta);
        self.pane = Some(seat.pane);
        seat.dir
    }

    /// Run ae with `words` on a terminal outside tmux, its companions allowed: code and errors.
    #[track_caller]
    fn typed(&self, words: &str) -> (String, String) {
        let done = self.root.join("done");
        let _ = fs::remove_file(&done);
        let isolated = crate::cli::ae();
        // The shadow of the real harnesses and the dead addresses of the runner, nothing ambient.
        let kept = |(key, value): (&std::ffi::OsStr, Option<&std::ffi::OsStr>)| {
            let (key, value) = (key.to_str()?, value?.to_str()?);
            let ours = key == "PATH" || key.starts_with("AE_TEST_");
            ours.then(|| format!("{key}='{value}'"))
        };
        let kept: Vec<String> = isolated.get_envs().filter_map(kept).collect();
        assert!(kept.iter().any(|item| item.starts_with("PATH=")), "setup");
        let line = format!(
            "env -i TERM=\"$TERM\" {} HOME=@R/home AE_HOME=@R TMUX_TMPDIR=@R SHELL=/bin/sh \
             AE_TMUX_SERVER_KIND=socket AE_TMUX_SERVER=@R/sock '{}' {words} 2>@R/said; \
             echo $? >@R/done; exec sleep 600",
            kept.join(" "),
            env!("CARGO_BIN_EXE_ae"),
        );
        let place = self.full("@R/q");
        let window = "new-window -d -t keeper: -c";
        assert!(
            self.world.tmux(window, &[&place, &self.full(&line)]).0,
            "setup: a terminal"
        );
        let until = Instant::now() + PANE_WAIT;
        loop {
            let code = fs::read_to_string(&done).unwrap_or_default();
            let said = fs::read_to_string(self.root.join("said")).unwrap_or_default();
            if code.ends_with('\n') {
                return (code.trim().to_owned(), said);
            }
            assert!(Instant::now() < until, "{words} did not return: {said}");
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

// L1. Kills: the roster beside or instead of the setup, a start that differs from the preview,
// the layout or the seat name of the config on a setup, an unspoken choice, a needed roster.
#[test]
fn a_setup_starts_exactly_its_previewed_seat_and_not_the_roster() {
    let list = "ch claude chore; bu claude build; tp claude top";
    let config = team(list, "");
    let bench = lab("slone", &config);
    bench.shows("--session one", "small: lead=bu");
    bench.sets_up("one --local --setup small", "lead=bu", &["claude bu"]);
    // The record holds the canonical path, which on macOS is not the spelling of the config.
    let home = bench.fact("one", "config_home.main").expect("an account");
    assert!(home.ends_with("/acct/bu"), "{home}");
    let boss = config.replace("lead = decoy", "boss = decoy");
    bench.config(&boss.replace("main = lead", "main = boss"));
    bench.sets_up("two --setup=small --local", "lead=bu", &["claude bu"]);
    let (rows, _) = config.split_once("[roster]").expect("a roster");
    bench.config(&format!(
        "{rows}[workspace]\nchat = off\nwatchdog = false\nauto_trust = off\n"
    ));
    bench.sets_up("three --local --setup small", "lead=bu", &["claude bu"]);
}

// L2. Kills: the lead fixed before its pinned partner, a pair of one provider, a third seat.
#[test]
fn a_pinned_colead_moves_the_choice_of_the_lead() {
    let bench = lab(
        "slpair",
        &team("a claude top; x codex top", "[roles]\njudge = a, x\n"),
    );
    bench.used("a", 10);
    let both = ["claude a", "codex x"];
    bench.sets_up("free --local --setup large", "lead=a colead=x", &both);
    bench.sets_up(
        "pinned --local --setup large --colead a",
        "lead=x colead=a",
        &["codex x", "claude a"],
    );
    bench.config(&team("a claude top", ""));
    bench.refuses(
        "none --local --no-attach --setup large --colead a",
        TWO_LABS,
    );
}

// L12, L14. Kills: a choice the second parse loses or makes again, a changed summary, a request
// row before a refusal or without the seat, a command, path or secret in it, a wider bound resume.
#[test]
fn the_orchestrators_create_records_the_seat_that_starts() {
    let list = "a claude build; b claude build; h claude roles=build hold=\"HIDDENHOLD\"";
    let more = "[setups]\nmine = lead=b\nheld = lead=h\n[client_pairs]\nb = a\n";
    let config = team(list, more)
        .replace("@R/acct/", "@R/acct/HIDDENPATH-")
        .replace("b = b ", "b = API_KEY=HIDDENKEY b ")
        .replace(OPUS, &format!("{OPUS} --add-dir /HIDDENARG"));
    let mut bench = lab("slaudit", &config);
    let seat = bench.orchestrator();
    let create = "target --dir @R/q --local --setup";
    bench.refuses(&format!("{create} held --no-attach"), "hold");
    bench.sets_up(
        &format!("{create} mine"),
        "lead=b",
        &["claude HIDDENPATH-b"],
    );
    bench.refuses(&format!("{create} mine --no-attach"), "target, exist");
    // The same profile on an approved client: the row has to name the pair, not the bare profile.
    let line = "paired --dir @R/q --local --setup small --lead b@a";
    bench.sets_up(line, "lead=b@a", &["claude HIDDENPATH-a"]);
    let journal = fs::read_to_string(seat.join("events.jsonl")).expect("the seat's journal");
    let request = |line: &&str| line.contains("dispatch-request");
    let rows: Vec<&str> = journal.lines().filter(request).collect();
    assert_eq!(rows.len(), 2, "{journal}");
    for (text, summary, setup, chosen) in [
        (rows[0], "create target", "mine", "lead=b"),
        (rows[1], "create paired", "small", "lead=b@a"),
    ] {
        let row = ae::json::parse(text).expect("a row");
        assert_eq!(row.get_str("summary"), Some(summary), "{journal}");
        assert!(tokens(text).contains(&setup), "{setup}: {journal}");
        assert_eq!(named(text), chosen, "{journal}");
    }
    assert!(!journal.contains("HIDDEN"), "{journal}");
    let kept = bench.seats("target");
    let id = bench.fact("target", "session_id").expect("an id");
    bench.stop("target");
    let bound = format!("target --resume --no-attach --expect-uuid {id}");
    bench.refuses(&format!("{bound} --setup mine"), "--expect-uuid");
    bench.launches(&bound, "target", "lead=b", &["claude HIDDENPATH-b"]);
    assert_eq!(bench.seats("target"), kept);
}

// L13. Kills: `--setup` read as a plain start of an existing session, the word `worktree` of a
// setup counted as the one mode, a refusal after the request row, a way to an explicit-only seat.
#[test]
fn the_orchestrator_creates_with_a_setup_only_in_the_create_form() {
    let list = "a claude build; e claude roles=build use=explicit";
    let more = "[setups]\ntry = lead=a worktree\nhuman = lead=e\n";
    let mut bench = lab("slform", &team(list, more));
    bench.sets_up("there --local --setup small", "lead=a", &["claude a"]);
    bench.stop("there");
    bench.orchestrator();
    let form = "three launch forms";
    for (line, words) in [
        ("there --setup small", form),
        ("there --dir @R/q --local --setup small", "there, exist"),
        ("there --resume --setup small", form),
        ("new --setup small", form),
        ("new --local --setup small", form),
        ("new --dir @R/q --setup try", form),
        (
            "new --setup small --dir @R/q --local --copy",
            "more than one",
        ),
        ("new --dir @R/q --local --setup human", "explicit|human, e"),
        ("new --dir @R/q --local --setup nosuch", "nosuch"),
    ] {
        bench.refuses(&format!("{line} --no-attach"), words);
    }
    let line = "new --dir @R/q --local --setup small";
    bench.refuses(line, "--no-attach");
    let line = format!("{line} --lead e --no-attach");
    bench.refuses(&line, "explicit|human, e");
}

// L17. Kills: a resume that asks the setup, the policy, the tiers or the worker list again.
#[test]
fn a_resume_keeps_the_recorded_seat_whatever_the_config_says_now() {
    let mine = "[setups]\nmine = lead=a\n";
    let old = team("a claude build; b claude build", mine);
    let bench = lab("slkeep", &old);
    bench.sets_up("kept --local --setup mine", "lead=a", &["claude a"]);
    let seats = bench.seats("kept");
    let id = bench.fact("kept", "session_id").expect("an id");
    let bound = format!("kept --resume --no-attach --expect-uuid {id}");
    let list = "a claude roles=chore hold=\"parked\"; b claude build";
    let now = team(list, "[setups]\nmine = lead=b\n").replace("= scout\n", "= scout,helper\n");
    let (rows, _) = now.split_once("[roster]").expect("a roster");
    let bare = format!("{rows}[workspace]\nchat = off\nwatchdog = false\nauto_trust = off\n");
    for (config, line) in [
        (&now, "--no-attach"),
        (&now, "kept --no-attach"),
        (&now, bound.as_str()),
        (&bare, "kept --no-attach"),
    ] {
        bench.stop("kept");
        bench.config(config);
        if line == "--no-attach" {
            // A crash ten minutes after the start, one minute after the last beat of the watchdog.
            let start = Timestamp::now().epoch() - 600;
            bench.file("sessions/kept/.launch-attempt", &format!("{start}\n"));
            let beat = bench.root.join("sessions/kept/.watchdog-beat");
            let beat = fs::File::create(beat).expect("watchdog beat");
            let heartbeat_at = SystemTime::now() - Duration::from_mins(1);
            beat.set_modified(heartbeat_at).expect("beat time");
        }
        bench.launches(line, "kept", "lead=a", &["claude a"]);
        assert_eq!(bench.seats("kept"), seats, "{line}");
    }
}

/// A running pair of the setup `duo`, and its config with a longer worker list and no setup.
#[track_caller]
fn pair(tag: &str) -> (Bench, String) {
    let list = "a claude top; x codex top";
    let bench = lab(tag, &team(list, "[setups]\nduo = lead=a colead=x\n"));
    bench.sets_up("duo --local --setup duo", "lead=a colead=x", &PAIR);
    let grown = team(list, "").replace("= scout\n", "= scout,helper\n");
    (bench, grown)
}

// L18. Kills: a second worker that joins the pair, a lost peer.
#[test]
fn a_recorded_pair_stays_a_pair() {
    let (bench, grown) = pair("slduo");
    let seats = bench.seats("duo");
    bench.stop("duo");
    bench.config(&grown);
    bench.launches("duo --no-attach", "duo", "lead=a colead=x", &PAIR);
    assert_eq!(bench.seats("duo"), seats);
}

// L19. Kills: a lost approved successor, one that also changes the peer or lets a worker join.
#[test]
fn only_its_successor_moves_a_seat_of_a_recorded_pair() {
    let (bench, grown) = pair("slnext");
    let peer = || {
        let mut rows = bench.seats("duo");
        rows.retain(|row| row.contains(".worker."));
        rows
    };
    let before = peer();
    bench.stop("duo");
    let next = format!("[profiles]\na2 = a {OPUS} --verbose\n");
    let moved = grown.replacen("[profiles]\n", &next, 1);
    bench.config(&format!("{moved}[profile_successors]\na = a2\n"));
    bench.launches("duo --no-attach", "duo", "lead=a2 colead=x", &PAIR);
    assert_eq!(peer(), before);
}

// L20. Kills: a reboot that archives a setup session and starts the roster in its place, a guard
// that also stops the reboot of an ordinary session.
#[test]
fn a_reboot_of_a_setup_session_refuses_before_any_loss() {
    let bench = lab("slboot", &team("a claude build", ""));
    bench.launches(
        "plain --local --no-attach --solo",
        "plain",
        "lead=decoy",
        &["decoy -"],
    );
    let out = bench.run("reboot -f --digest-only plain");
    assert!(out.0 == Some(0) && bench.runs("plain"), "{out:?}");
    bench.sets_up("boot --local --setup small", "lead=a", &["claude a"]);
    bench.refuses("reboot -f --digest-only boot", "setup");
    assert!(bench.runs("boot"));
}

// L3. Kills: a pair that stays with a blocked or unproven partner, a lone lead as a way out.
#[test]
fn a_pair_takes_the_next_proven_partner_or_nothing_starts() {
    let list = "r claude top; a claude top; x codex top; y codex top";
    let config = team(list, "[roles]\njudge = r, a, x, y\n");
    let foreign = config.replacen("r = r ", "r = ANTHROPIC_BASE_URL=http://127.0.0.1:9 r ", 1);
    assert_ne!(config, foreign, "setup");
    let bench = lab("slnext", &foreign);
    bench.block("x", "codex");
    let both = ["claude a", "codex y"];
    bench.sets_up("again --local --setup large", "lead=a colead=y", &both);
    bench.block("y", "codex");
    bench.refuses("none --local --no-attach --setup large", TWO_LABS);
}

// L4, L6, L7. Kills: a setup as its own approval, a role or tier test on an exact seat or none on
// a pinned one, a pin that is replaced, a way to an explicit-only seat, an ignored
// option, the rules of another session name or data class.
#[test]
fn an_exact_or_pinned_seat_is_used_or_named_and_never_replaced() {
    let list = "a claude build; b claude build; y codex build; ch claude tier=chore roles=chore; \
                x codex tier=chore roles=chore; low claude tier=chore roles=build; \
                e claude roles=build use=explicit; h claude roles=build hold=\"on hold\"; \
                f claude roles=build explicit_efforts=high; \
                near claude roles=build sessions=kin,guest data=private";
    let more = "[roles]\nbuild = a, b, y\n[setups]\nmine = lead=ch\nheld = lead=h\nhuman = lead=e\n\
                mate = lead=near\n[session_data]\nkin = private\nnew = private\nguest = customer\n";
    let bench = lab("slpin", &team(list, more));
    bench.file("p/.ae/config", "[admission]\nch = hold=\"paused here\"\n");
    let (added, turned) = (["claude a", "codex x"], ["codex y", "claude b"]);
    for (line, want, starts) in [
        ("exact mine", "lead=ch", &["claude ch"][..]),
        ("kin mate", "lead=near", &["claude near"]),
        ("pin small --lead b", "lead=b", &["claude b"]),
        ("add small --colead x", "lead=a colead=x", &added),
        ("turn small --colead b", "lead=y colead=b", &turned),
        ("alone large --solo", "lead=a", &["claude a"]),
    ] {
        if line.starts_with("alone") {
            bench.config(&team("a claude top", ""));
        }
        let line = line.replacen(' ', " --local --setup ", 1);
        bench.sets_up(&line, want, starts);
    }
    bench.config(&team(list, more));
    let guest = "guest --local --no-attach --setup mate";
    bench.refuses(guest, "near, data|private");
    let from = "--setup small --from 0b7d5c1e-6f0a-4c38-9a55-2f4e8c0d9b11";
    let human = "e, explicit|human, --lead e";
    for (line, words) in [
        ("--setup mate", "near, session"),
        ("--setup held", "h, hold"),
        ("--setup mine --dir @R/p", "ch, hold"),
        ("--setup human", human),
        ("--setup small --lead e", human),
        ("--setup small --lead f", "f, effort"),
        ("--setup small --lead ch", "ch, role"),
        ("--setup small --lead low", "low, tier"),
        ("--setup small --lead nobody", "nobody"),
        ("--setup small --colead b --lead a", TWO_LABS),
        ("--setup small --solo --colead x", "--solo"),
        ("--setup small --seat scout=a", "scout"),
        ("--setup small use lead", "'use'|use lead"),
        (from, "--from"),
        ("--setup small --resume", "--resume"),
        ("--setup small --setup mine", "--setup"),
        ("--setup=", "--setup"),
        ("--setup nosuch", "nosuch"),
    ] {
        bench.refuses(&format!("new --local --no-attach {line}"), words);
    }
    // Green before and after: without a setup a human names any profile, and the roster stays.
    let line = "plain --local --no-attach --lead e";
    bench.launches(
        line,
        "plain",
        "lead=e scout=decoy",
        &["claude e", "decoy -"],
    );
}

// L5, D49. Kills: an approved client that is recorded but not used, a bare pin that turns into a
// client, a client pin without its approval, one against the fixed account, an attach that judges.
#[test]
fn an_approved_client_runs_on_its_own_account_and_a_bare_pin_stays_bare() {
    let config = |account: &str, home: &str| {
        let rows = format!(
            "[clients]\nown = @R/bin/claude\nwork = @R/bin/claude{home}\n\
             low = @R/bin/claude config_home=@R/acct/low\n[profiles]\ndecoy = @R/bin/idle\n\
             p = {account}own {OPUS}\nlow = low {OPUS}\n[client_pairs]\np = work\n[admission]\n\
             p = tier=build {ALL}\nlow = tier=build {ALL}\n[roles]\nbuild = p, low\n"
        );
        rows + DECOY
    };
    let own = config("", " config_home=@R/acct/work");
    // Both names of one command and one account: a pin keeps the name that was typed.
    let twin = " = @R/bin/claude config_home=@R/acct/work\n";
    let bench = lab("slclient", &own.replacen(" = @R/bin/claude\n", twin, 1));
    let work = ["claude work"];
    for (name, pin) in [("twin", "p@work"), ("bare", "p")] {
        let line = format!("{name} --local --setup small --lead {pin}");
        bench.sets_up(&line, &format!("lead={pin}"), &work);
    }
    bench.config(&own);
    bench.block("own", "claude");
    bench.sets_up("free --local --setup small", "lead=p@work", &work);
    bench.sets_up(
        "pin --local --setup small --lead p@work",
        "lead=p@work",
        &work,
    );
    let small = "new --local --no-attach --setup small --lead";
    bench.refuses(&format!("{small} p"), "vendor block");
    bench.refuses(&format!("{small} p@low"), "p@low|client_pairs|approved");
    // With its own client free again, a resume still keeps the recorded one.
    bench.stop("pin");
    fs::remove_dir_all(bench.root.join("vendorblock")).expect("the block");
    bench.launches("pin --no-attach", "pin", "lead=p@work", &work);
    bench.block("own", "claude");
    bench.config(&config("CLAUDE_CONFIG_DIR=@R/acct/blue ", ""));
    bench.sets_up("fixed --local --setup small", "lead=low", &["claude low"]);
    bench.refuses(&format!("{small} p@work"), "p@work|account");
    bench.config(&own.replace("\nwork = ", "\ngone = "));
    let now = || bench.meta("pin") + &bench.world.tmux("list-panes -a -F #{pane_pid}", &[]).1;
    let before = now();
    let out = bench.run("pin --no-attach");
    let told = out.1.starts_with("Session 'pin' is running. Attach with: ");
    assert!(out.0 == Some(0) && told && now() == before, "{out:?}");
}

// L8. Kills: an explicit place that loses to the word of the setup, a config that beats the word,
// a full copy where the setup asked for a worktree.
#[test]
fn an_explicit_place_wins_over_the_worktree_word() {
    let config = team("a claude build", "").replace("chat = off\n", "chat = off\ncopy = full\n");
    let bench = lab("slplace", &config);
    let git = "GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -C @R/q";
    let commit = "-c user.name=t -c user.email=t@t commit -q --allow-empty -m one";
    let make = bench.full(&format!("{git} init -q && {git} {commit}"));
    assert!(
        bench.world.tmux("run-shell", &[&make]).0,
        "setup: a repository"
    );
    for (line, mode) in [
        ("word --setup explore", "git"),
        ("here --setup explore --local", "local"),
        ("whole --copy --setup explore", "full"),
        ("config --setup small", "full"),
        ("tree --setup small --worktree", "git"),
    ] {
        bench.sets_up(line, "lead=a", &["claude a"]);
        let name = line.split(' ').next().expect("a name");
        assert_eq!(bench.fact(name, "mode").as_deref(), Some(mode), "{line}");
    }
    let line = "nogit --dir @R/p --no-attach --setup explore";
    bench.refuses(line, "--local, --copy");
    let line = "typed --dir @R/p --worktree --setup explore";
    bench.sets_up(line, "lead=a", &["claude a"]);
    assert_eq!(bench.fact("typed", "mode").as_deref(), Some("full"));
}

// L8. Kills: a full copy where the folder stops being a repository once a setup chose a worktree.
// The fake answers one question about one folder, yes once and then no. A typed place falls back.
#[test]
fn a_folder_that_loses_git_after_the_choice_is_not_copied() {
    let bench = lab("slgit", &team("a claude build", ""));
    let fake = "#!/bin/sh\ncase \"$*\" in '-C '*'/q rev-parse --is-inside-work-tree')\n\
                [ ! -e @R/asked ] && echo yes >@R/asked && exit 0; echo no >>@R/asked; exit 128;;\n\
                esac\nPATH=${PATH#*:}; exec git \"$@\"\n";
    bench.file("git/git", fake);
    let git = bench.root.join("git/git");
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).expect("executable");
    crate::warm::script(&git);
    let path = bench.full("@R/git:") + &crate::cli::shadowed_path();
    let sock = bench.full("@R/sock");
    let start = |line: &str| {
        let vars = [("PATH", path.as_str()), ("AE_TMUX_SERVER", sock.as_str())];
        let line = bench.full(line);
        let words: Vec<&str> = line.split(' ').collect();
        bench.world.run(None, &words, &vars)
    };
    let asked = || fs::read_to_string(bench.root.join("asked")).unwrap_or_default();
    let out = start("gone --dir @R/q --no-attach --setup explore");
    assert!(asked().starts_with("yes\n"), "no choice: {out:?}");
    let made = ["sessions/gone", "worktrees/gone"].map(|path| bench.root.join(path).exists());
    let none = made == [false; 2] && !bench.runs("gone") && bench.log().is_empty();
    assert!(out.0.is_some_and(|code| code != 0) && none, "{out:?}");
    let cause = out.2.contains("Git") || out.2.contains("git worktree");
    assert!(cause, "Git is the cause: {out:?}");
    let again = "rm @R/asked && @R/git/git -C @R/q rev-parse --is-inside-work-tree";
    assert!(bench.world.tmux("run-shell", &[&bench.full(again)]).0);
    let line = "typed --dir @R/q --worktree --no-attach --setup explore";
    bench.seated(line, "typed", "lead=a", &["claude a"], start(line));
    assert!(asked().starts_with("yes\nno\n"), "{}", asked());
    assert_eq!(bench.fact("typed", "mode").as_deref(), Some("full"));
}

// L10. Kills: a rename alias that a setup reclaims for a second session.
#[test]
fn a_setup_never_takes_the_old_name_of_a_session() {
    let bench = Bench::new("slalias", IDLE);
    bench.keep();
    bench.start("old");
    // Only the rename of a running session leaves its old name as an alias.
    let out = bench.run("rename old kept");
    assert_eq!(out.0, Some(0), "setup: {out:?}");
    assert!(
        bench.root.join("sessions/old").is_symlink(),
        "setup: an alias"
    );
    bench.config(&team("a claude build", ""));
    bench.refuses("old --local --no-attach --setup small", "old, alias|kept");
}

// L11. Kills: a seeded config, a guessed policy, a start before the refusal.
#[test]
fn without_a_policy_or_a_config_nothing_is_made() {
    let full = team("a claude build", "");
    let (head, tail) = full.split_once("[admission]\n").expect("a policy");
    let (_, tail) = tail.split_once("[roster]").expect("a roster");
    let bench = lab("slempty", &format!("{head}[roster]{tail}"));
    let line = "new --local --no-attach --setup small";
    bench.refuses(line, "[admission]");
    fs::remove_file(bench.root.join("config")).expect("fixture config");
    bench.refuses(line, "ae init");
}

// L15. The command stays the same. Kills: a seat, lead or colead, that starts on an account nobody
// judged, no check directly before the exec. The start by hand shows that the change lands.
#[test]
fn a_lead_whose_account_moves_after_the_choice_does_not_start() {
    moves("slmove", "--setup small --lead a", "a", false);
}

#[test]
fn a_colead_whose_account_moves_after_the_choice_does_not_start() {
    moves("slpeer", "--setup large", "x", false);
}

#[test]
fn a_lead_whose_account_moves_before_its_first_check_is_not_even_asked() {
    moves("slsoon", "--setup small --lead a", "a", true);
}

#[test]
fn a_seat_that_a_human_starts_follows_its_moved_account() {
    for (tag, early) in [("slhand", false), ("slhome", true)] {
        moves(tag, "--solo --lead a", "a", early);
    }
}

/// Start `line` while the account `moved`, `x` of the colead or that of the lead, becomes `c`.
/// The change is complete before ae goes on: ae waits for the version of the harness, after every
/// earlier check. `early`: the login shell of the first pane ends its profile before it reads the
/// start. The keeper `%0` has the same HOME and may still read that profile: it changes nothing.
#[track_caller]
fn moves(tag: &str, line: &str, moved: &str, early: bool) {
    let (seat, tool) = if moved == "x" {
        (["worker.0", "colead"], "codex")
    } else {
        (["main", "lead"], "claude")
    };
    let more = "version_probe = on\n[roles]\njudge = a, x\n";
    let bench = lab(tag, &team("a claude top; x codex top", more));
    // The first pane starts before ae sets the environment of its session.
    let home = bench.full("@R");
    let known = bench.world.tmux("set-environment -g AE_HOME", &[&home]);
    assert!(known.0, "setup: the config that the pane reads");
    for name in ["a", "c", "x"] {
        bench.file(&format!("acct/{name}/who"), &format!("{name}\n"));
    }
    // The marker tells that the whole change stands, and how often.
    let change = format!(
        "mv @R/acct/{moved} @R/acct/old && ln -s c @R/acct/{moved} && echo {tool} >>@R/moved\n"
    );
    if early {
        let hook = format!("[ \"$TMUX_PANE\" != %1 ] || {{\n{change}}}\n");
        bench.file(".profile", &hook);
        bench.file("home/.profile", &hook);
    } else {
        bench.file(&format!("ask-{tool}"), &change);
    }
    let out = bench.run(&format!("new --local --no-attach {line}"));
    // A launch refused before its panes changes no account: nothing is left to wait for. The
    // session is read first: a teardown between the two reads leaves the marker behind.
    let alive = bench.runs("new") || bench.root.join("moved").exists();
    assert!(alive, "{line}: no pane: {out:?}");
    let (until, place) = (Instant::now() + PANE_WAIT, format!("acct/{moved}"));
    // Until the changed account is used, or its own seat tells the refusal and is at its shell.
    let (main, down) = loop {
        let format = "#{@ae_slot} #{pane_current_command} #{pane_id}";
        let text = bench
            .world
            .tmux("list-panes -s -t", &["=new:", "-F", format])
            .1;
        let panes: Vec<Vec<&str>> = text.lines().map(|line| line.split(' ').collect()).collect();
        let at = |slot: &str| panes.iter().find(|pane| pane.len() == 3 && pane[0] == slot);
        let own = at(seat[0]);
        let shown = own.map(|pane| bench.world.tmux("capture-pane -p -J -t", &[pane[2]]).1);
        let said = out.2.clone() + "\n" + &shown.unwrap_or_default();
        // The server answers, still holds the keeper and has no such session: a real teardown.
        let (up, sessions) = bench.world.tmux("list-sessions -F #{session_name}", &[]);
        let has = |name: &str| sessions.lines().any(|line| line == name);
        let down = up && has("keeper") && !has("new");
        let idle = own.map_or(down, |pane| crate::support::is_shell(pane[1]));
        // Its own words: the account by its path, or the seat with its account as the cause.
        let refused = said.lines().any(|line| {
            let (words, has) = (tokens(line), |word: &&str| line.contains(*word));
            let named = words.contains(&moved) || seat.iter().any(|name| words.contains(name));
            let cause = ["account", "config_home", "store"].iter().any(has);
            ["ae: ", "Error: "].iter().any(has) && (line.contains(&place) || named && cause)
        });
        if refused && idle || bench.log().iter().any(|start| start.ends_with(" c")) {
            let main = at("main").map(|pane| format!("{} claude a", pane[2]));
            break (main, down);
        }
        assert!(
            Instant::now() < until,
            "{line}: {:?} {out:?} {said}",
            bench.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    // No retry and no other seat: only the lead in its own pane runs beside a refused colead.
    let mut log = bench.log();
    let own = |start: &String| {
        main.as_ref()
            .map_or(down && start.ends_with(" claude a"), |by| start == by)
    };
    if let Some(at) = log.iter().position(own).filter(|_| moved == "x") {
        log.remove(at);
    }
    let moved_to = log.iter().filter(|start| start.ends_with(" claude c"));
    let (used, by_hand) = (moved_to.count(), usize::from(!line.contains("--setup")));
    assert_eq!(
        (log.len(), used),
        (by_hand, by_hand),
        "{line}: {log:?} {out:?}"
    );
    let times = |file: &str| {
        let text = fs::read_to_string(bench.root.join(file)).unwrap_or_default();
        text.lines().filter(|word| *word == tool).count()
    };
    let asked = if early { by_hand } else { 1 };
    let seen = [times("moved"), times("asked")];
    assert_eq!(seen, [1, asked], "{line}: changes, questions: {out:?}");
}

// L15. Kills: a proof that reads the account variable of the caller or of the pane and refuses the
// default account, which follows HOME alone, or a seat that runs on the inherited one.
#[test]
fn an_inherited_account_variable_neither_stops_nor_moves_a_seat() {
    let rows = team("a claude top; x codex top", "[roles]\njudge = a, x\n");
    let rows = rows.replace(" config_home=@R/acct/a", "");
    let bench = lab("slenv", &rows.replace(" config_home=@R/acct/x", ""));
    let paths = ["@R/home", "@R/acct/b", "@R/sock"].map(|path| bench.full(path));
    let [home, other, sock] = paths.each_ref().map(String::as_str);
    let mut vars = vec![("HOME", home)];
    vars.extend(["CLAUDE_CONFIG_DIR", "CODEX_HOME"].map(|key| (key, other)));
    for (key, value) in &vars {
        assert!(bench.world.tmux("set-environment -g", &[key, value]).0);
    }
    vars.extend([("AE_TMUX_SERVER", sock), ("AE_NO_AUTOSTART", "1")]);
    let line = bench.full("new --dir @R/q --local --no-attach --setup large");
    let words: Vec<&str> = line.split(' ').collect();
    let out = bench.world.run(None, &words, &vars);
    let both = ["claude -", "codex -"];
    bench.seated(&line, "new", "lead=a colead=x", &both, out);
    let root = fs::canonicalize(&bench.root).expect("fixture root");
    for (slot, store) in [("main", "claude"), ("worker.0", "codex")] {
        let store = format!("implicit:{}/home/.{store}", root.display());
        let row = format!("config_home.{slot}");
        assert_eq!(bench.fact("new", &row), Some(store));
    }
}

// L16. Kills: an approved client that stays in the choice where the project changes the profile or
// one of its two clients, a cause that hides the project, the same limit on an ordinary spawn.
#[test]
fn a_project_that_changes_an_approved_pair_takes_it_out_of_the_choice() {
    let list = "a claude build; w claude tier=chore roles=chore; t claude top";
    let mut bench = lab("slmate", &team(list, "[client_pairs]\na = w\n"));
    bench.block("a", "claude");
    let changes = [
        "[profiles]\na = a --model claude-opus-5-5 --effort max\n",
        "[clients]\nw = @R/bin/claude config_home=@R/acct/other\n",
        "[clients]\na = @R/bin/claude config_home=@R/acct/other\n",
        "[clients]\na = @R/bin/codex\n",
    ];
    for (at, change) in changes.into_iter().enumerate() {
        bench.file("p/.ae/config", change);
        bench.shows("--dir @R/p", "small: lead=t");
        let (name, place) = (format!("s{at}"), "--dir @R/p --local --setup small");
        bench.sets_up(&format!("{name} {place}"), "lead=t", &["claude t"]);
        bench.refuses(&format!("new {place} --no-attach --lead a@w"), "project");
        bench.pane = bench.log()[0].split(' ').next().map(str::to_owned);
        let line = format!("_spawn @R/sessions/{name} w --role build --size S --dry-run probe");
        let out = bench.run(&line);
        assert_eq!(out.0, Some(0), "{line}: {out:?}");
        assert!(out.1.contains(" a@w tier=build "), "{line}: {out:?}");
        bench.pane = None;
    }
}

// L16. Kills: a project that swaps the command or the account behind the chosen name, a choice
// made for the folder of the caller instead of the named one.
#[test]
fn a_project_cannot_swap_what_the_setup_starts() {
    let more = "[roles]\nbuild = a, t\n[setups]\nmine = lead=a\n";
    let mut bench = lab("slswap", &team("a claude build; t claude top", more));
    for (name, change) in [
        (
            "words",
            "[profiles]\na = a --model claude-opus-5-5 --effort max\n",
        ),
        (
            "place",
            "[clients]\na = @R/bin/claude config_home=@R/acct/other\n",
        ),
    ] {
        bench.file("p/.ae/config", change);
        let line = format!("{name} --dir @R/p --local --setup small");
        bench.sets_up(&line, "lead=t", &["claude t"]);
        bench.refuses("new --dir @R/p --local --no-attach --setup mine", "project");
    }
    bench.cwd = "p";
    bench.sets_up(
        "far --dir @R/q --local --setup small",
        "lead=a",
        &["claude a"],
    );
}

// Ruling 12. Kills: an orchestrator that a refused setup starts. The same terminal starts it with
// an ordinary launch.
#[test]
fn a_refused_setup_starts_no_orchestrator() {
    let config = team(
        "h claude roles=build hold=\"on hold\"",
        "[setups]\nheld = lead=h\n",
    )
    .replace("helper = decoy\n", "orchestrator = decoy\n")
    .replace("chat = off\n", "chat = off\nquota = off\n");
    let bench = lab("slkick", &config);
    let seat = bench.root.join("sessions/orchestrator");
    for (setup, word) in [("nosuch", "nosuch"), ("held", "hold")] {
        let (code, said) = bench.typed(&format!("new --local --no-attach --setup {setup}"));
        assert_ne!(code, "0", "{said}");
        assert!(
            said.contains(word) && !said.contains("unknown flag"),
            "{said}"
        );
        assert!(!seat.exists() && bench.log().is_empty(), "{setup}: {said}");
        assert!(!bench.root.join("sessions/new").exists(), "{setup}: {said}");
    }
    let (code, said) = bench.typed("plain --local --no-attach --solo");
    assert_eq!(code, "0", "{said}");
    assert!(
        seat.join("meta").exists(),
        "no orchestrator to miss: {said}"
    );
}

// L21, green before and after. Kills: a setup table that every start has to read.
#[test]
fn a_broken_setup_table_changes_no_ordinary_start() {
    let broken = "[setups]\nsmall = nonsense\nsmall = twice\n";
    let bench = lab("slplain", &team("a claude build", broken));
    let both = ["decoy -", "decoy -"];
    bench.launches(
        "plain --local --no-attach",
        "plain",
        "lead=decoy scout=decoy",
        &both,
    );
    assert_eq!(bench.fact("plain", "layout").as_deref(), Some("vertical"));
}
