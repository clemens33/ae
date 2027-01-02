//! FROZEN ACCEPTANCE (slice A, switch `direct`): ae hands a `send`, an `ask`, a `reply` and a `review`
//! for a Codex seat to the queue of its conversation, through `codex app-server` over standard input
//! and output, and types nothing. Every other text for that seat stays typed.
//!
//! ORACLE: the plan `.local/direct/plan.md` with its smaller first slice of 30 December 2026, and
//! codex 0.180.0 as measured that day (`.local/direct/measure/README.md`). The real client takes a
//! row of the queue every 10 s. The answers and the rollout rows of the stub are the measured ones.
//!
//! * The order is `thread/queue/list`, then `thread/queue/add` with an own client id. Without a good
//!   answer before the add ae types as before. After the add it never types this message.
//! * The receipt is the own client id of a user message in the rollout of the proven conversation:
//!   `sent`. Without it the answer is `queued` after at most 15 s.
//! * Before each resume of the conversation, also by a relaunch or a refresh, ae removes its own rows
//!   and says so. A row that it cannot remove stops nothing, and the lead hears which message can
//!   still arrive.
//! * A running turn over an empty box, both proved by one screen, gets the message typed: the queue
//!   waits until the turn ends. The way is chosen before the queue is asked and never changes.
//!
//! The queue is a folder of the account with one file for each row, so a removal and the window that
//! takes a row exclude each other, as measured (30 of 30 races). A word in a message picks the fault:
//! `MUTE` is stored without an answer, `HANG` too and the server stays, `DENIED` is refused, `STUCK`
//! cannot be removed, `PICTURE` has an image beside its text, `RACED` is taken by the window just before its removal, `ELSEWHERE` lands in
//! another conversation and leaves only traces of its id in the own one.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ae::deliver::region::{Occupancy, occupancy};
use ae::json::{Value, parse};
use ae::tool::{InputModel, ToolKind};

use super::{Rig, ae, helper, pane_command, skip};
use crate::cli::{OwnedChild, Runner};
use crate::support::is_shell;

#[path = "codexchild171_spec.rs"]
mod codexchild171_spec;

#[path = "codexfollow171_spec.rs"]
mod codexfollow171_spec;

#[path = "lostmail210_codex_spec.rs"]
mod lostmail210_codex_spec;

const PEER: &str = "peer";
const SLOT: &str = "spawned.0";
const LIST: &str = "thread/queue/list";
const ADD: &str = "thread/queue/add";
const OTHER_THREAD: &str = "01a2c754-e794-7c73-961e-b48b1ba7e1bc";
/// Rows of a person at the window and of another tool. The last name begins almost like one of ae.
const FOREIGN: [&str; 2] = ["1d23ba79-9bc8-4fa0-b13c-9549f523d8ba", "aerial-tool-7"];

/// A running turn over an empty box, and two screens without a box, as codex draws them.
const WORKING: &str = include_str!("../fixtures/codex-composer/codex-working-0.180.0-80x30.esc");
const SERVICE_WAIT: &str =
    include_str!("../fixtures/codex-composer/codex-service-wait-0.170.0-80w.esc");
const DIALOG: &str = include_str!("../fixtures/codex-trust/codex-trust-modal-0.180.0-80x24.esc");
const RUNS: &str = "esc to interrupt)";
const DRAFT: &str = "my own words";

/// The window shows the screen in `frame` with a draft in its box. `behind`: a person types right
/// behind the paste.
const SHOW: &str = r#"    settled();
    if (defined(my $new = q_read("$ENV{CODEX_HOME}/frame"))) {
        ($person, $draft, $frame{ready}) = split /\t/, $new, 3; undef $draft if $draft eq '';
        ($typed, $columns, $frame{filled}) = ('', 80, "\n  \e[1mtab\e[0m to queue message");
        draw(); unlink("$ENV{CODEX_HOME}/frame");
    }
"#;

/// A `tmux` that loses each Enter, or lets the pane change during the call with the word `__WHEN__`:
/// the window shows `next`, or another client replaces it (`swap`). `-e` is a styled look.
const LATE: &str = r#"#!/usr/bin/perl
use strict; use warnings;
my ($home, $when) = ('__HOME__', '__WHEN__');
my ($real) = grep { -x $_ && $_ ne $0 } map { "$_/tmux" } split /:/, $ENV{PATH};
exit 0 if $when eq 'Enter' && $ARGV[-1] eq $when;
my $code = system { $real } $real, @ARGV;
if ($when eq 'switch') {
    # Only the initial probe sees the old record. The queue belongs to the new Codex start.
    my $old = -e "$home/old";
    my $row = $old ? 'old' : 'current';
    rename("$home/$row", $ENV{BENCH_META}) or die "$row: $!"
        if $old ? $ARGV[-1] eq '#{pane_pid} | #{pane_current_command}' : -e "$home/current";
}
if (grep { $_ eq $when } @ARGV) {
    my $starts = -s "$home/starts"; rename("$home/next", "$home/frame");
    if (unlink("$home/swap")) {
        my @server = @ARGV[0 .. (grep { $ARGV[$_] eq 'capture-pane' } 0 .. $#ARGV)[0] - 1];
        my @swap = (qw(respawn-pane -k -t), $ARGV[-1], "exec env CODEX_HOME=$home " . $0 =~ s/tmux\z/codex/r);
        ++$starts unless system { $real } $real, @server, @swap;
    }
    for (1 .. 500) { last if !-e "$home/frame" && -s "$home/starts" >= $starts; select(undef, undef, undef, 0.02); }
}
exit($code >> 8);
"#;

/// What the stub does before it is a window: serve the queue, and take a row as the window does.
const SERVER: &str = r#"
{
    use Time::HiRes ();
    use POSIX ();
    my $home = $ENV{CODEX_HOME} // "$ENV{HOME}/.codex";
    sub q_read { open(my $fh, '<:raw', $_[0]) or return; local $/; return scalar <$fh>; }
    sub q_visible {
        my $file = q_read("$home/visible") // return;
        open(my $fh, '>>:raw', $file) or die "$file: $!";
        my $text = $_[0]; $text =~ s/([\\"])/\\$1/g; $text =~ s/\n/\\n/g;
        syswrite($fh, qq({"type":"event_msg","payload":{"type":"user_message","message":"$text"}}\n)) or die $!;
    }
    sub q_change {
        my $words = q_read("$home/$_[0]") // return;
        unlink("$home/$_[0]");
        delete local @ENV{qw(TMUX TMUX_PANE)};
        system(split /\n/, $words) == 0 or die "change title: $?";
    }
    sub q_log {
        open(my $fh, '>>:raw', "$home/$_[0]") or die "$_[0]: $!";
        syswrite($fh, $_[1]) == length($_[1]) or die "$_[0]: $!";
    }
    sub q_rows {
        opendir(my $dir, "$home/queue") or return ();
        return map {; "$home/queue/$_" } sort grep { !/\A\./ } readdir($dir);
    }
    sub q_cells { return split /\t/, q_read($_[0]) // '', 4; }
    sub q_rollout { return (glob("$home/sessions/*/*/*/*-$_[0].jsonl"))[0]; }
    # A message lands in the rollout of $into, and its rows name the conversation $of.
    sub q_land {
        my ($into, $of, $client, $text) = @_;
        my @now = gmtime;
        my $at = sprintf('%04d-%02d-%02dT%02d:%02d:%02d.000Z', $now[5] + 1900, $now[4] + 1, @now[3, 2, 1, 0]);
        my $turn = sprintf('01a2c754-%04x-7000-8000-%012x', $$ & 0xffff, Time::HiRes::time() * 1000);
        my $ids = qq("turn_id":"$turn","root_turn_id":"$turn");
        my $rows = '';
        for my $row (
            qq("event_msg","payload":{"type":"task_started","turn_attribution":{"turn_id":"$turn","turn_trigger":"queue","parent_turn_id":null,"initiating_agent_path":null,"root_turn_id":"$turn"},$ids,"model_context_window":475000,"collaboration_mode_kind":"default"}),
            qq("response_item","payload":{"type":"message","id":"msg_$turn","role":"user","content":[{"type":"input_text","text":"$text"}],"internal_chat_message_metadata_passthrough":{"turn_id":"$turn","content_item_kinds":["user.text"]}}),
            qq("event_msg","payload":{"type":"item_completed","thread_id":"$of","turn_id":"$turn","item":{"type":"UserMessage","id":"$turn","client_id":"$client","content":[{"type":"text","text":"$text","text_elements":[]}]}}),
            qq("event_msg","payload":{"type":"task_complete",$ids,"last_agent_message":"Noted."}),
        ) { $rows .= qq({"timestamp":"$at","type":$row}\n); }
        my $file = q_rollout($into) // die "no rollout of $into";
        open(my $fh, '>>:raw', $file) or die "$file: $!";
        syswrite($fh, $rows) == length($rows) or die "$file: $!";
    }
    sub q_take {
        my (undef, $thread, $client, $text) = q_cells($_[0]);
        unlink($_[0]) or return;
        return q_land($thread, $thread, $client, $text) if $text !~ /ELSEWHERE/;
        q_land('__OTHER__', '__OTHER__', $client, $text);
        q_land($thread, '__OTHER__', $client, $text);
        q_land($thread, $thread, 'typed-by-a-person', qq(I saw \\"client_id\\":\\"$client\\" there));
    }
    # A server that hangs: it keeps its pipes open, and its number tells whether ae ended it.
    sub q_hang { q_log('hung', "$$\n"); sleep(120); exit 0; }
    # Somebody starts another client in the pane while ae waits for the list.
    sub q_swap {
        my $words = q_read("$home/hook") // return;
        unlink("$home/hook");
        my $before = -s "$home/starts";
        delete local @ENV{qw(TMUX TMUX_PANE)};
        system(split /\n/, $words) == 0 or die "the other client: $?";
        for (1 .. 500) { last if -s "$home/starts" > $before; Time::HiRes::sleep(0.02); }
    }
    if (grep { $_ eq 'app-server' } @ARGV) {
        q_log('servers', join(' ', @ARGV) . "\n");
        my $fault = q_read("$home/fault") // '';
        exit 1 if $fault eq 'gone';
        $| = 1;
        my ($open, $count) = (0, 0);
        while (my $line = <STDIN>) {
            $line =~ s/\s*\z//;
            q_log('calls', "$$\t$line\n");
            my $field = sub { return $line =~ /"$_[0]"\s*:\s*"((?:[^"\\]|\\.)*)"/ ? $1 : ''; };
            my ($id) = $line =~ /"id"\s*:\s*("[^"]*"|\d+)/ or next;
            my ($method, $thread) = ($field->('method'), $field->('threadId'));
            my $good = sub { print qq({"id":$id,"result":$_[0]}\n); };
            my $bad = sub { print qq({"error":{"code":$_[0],"message":"$_[1]"},"id":$id}\n); };
            if ($method eq 'initialize') {
                $open = $line =~ /"experimentalApi"\s*:\s*true/;
                q_hang() if $fault eq 'hang';
                if ($fault eq 'closed') { $bad->(-32600, 'not now'); }
                else { $good->(qq({"codexHome":"$home","platformFamily":"unix","platformOs":"macos","userAgent":"codex/0.180.0"})); }
            } elsif ($method !~ m{\Athread/queue/(?:list|add|delete)\z} || $fault eq 'nolist') {
                $bad->(-32600, "Invalid request: unknown variant `$method`");
            } elsif (!$open) {
                $bad->(-32600, "$method requires experimentalApi capability");
            } elsif ($method eq 'thread/queue/list') {
                q_swap();
                q_change("on-list");
                my @found;
                for my $cells (map { [q_cells($_)] } q_rows()) {
                    my ($row, $of, $client, $text) = @$cells;
                    my $image = $text =~ /PICTURE/ ? ',{"type":"image","url":"data:image/png;base64,iVBORw0KGgo="}' : '';
                    push @found, qq({"id":"$row","input":[{"type":"text","text":"$text","text_elements":[]}$image],"clientUserMessageId":"$client","responsesapiClientMetadata":null})
                        if ($of // '') eq $thread;
                }
                $good->($fault eq 'shape' ? '{"rows":7}' : '{"data":[' . join(',', @found) . '],"nextCursor":null}');
            } elsif ($method eq 'thread/queue/add') {
                my ($client, $text) = ($field->('clientUserMessageId'), $field->('text'));
                if (!defined q_rollout($thread)) {
                    $bad->(-32603, "failed to read thread: invalid thread-store request: no rollout found for thread id $thread");
                    next;
                }
                if ($text =~ /DENIED/) { $bad->(-32603, 'the store is closed'); next; }
                my $at = sprintf('%.0f', Time::HiRes::time() * 1000) . sprintf('%05d%03d', $$, ++$count);
                my $row = sprintf('01a2c754-%04x-7%03x-8000-%012x', $$ & 0xffff, $count, substr($at, 0, 13));
                my $file = "$home/queue/$at";
                open(my $fh, '>:raw', "$home/queue/.$at") or die "queue: $!";
                print $fh join("\t", $row, $thread, $client, $text);
                close($fh) or die "queue: $!";
                rename("$home/queue/.$at", $file) or die "queue: $!";
                rename("$home/next", "$home/frame"); # a turn may start right after this add
                q_take($file) if -e "$home/taken";
                q_change("on-add");
                exit 0 if $text =~ /MUTE/;
                q_hang() if $text =~ /HANG/;
                $good->(qq({"queuedSubmission":{"id":"$row","input":[{"type":"text","text":"$text","text_elements":[]}],"clientUserMessageId":"$client","responsesapiClientMetadata":null}}));
                # The window has its own beat, and it outlives this server.
                if (-s "$home/window" && !(fork() // die "fork: $!")) {
                    POSIX::setsid();
                    close($_) for (*STDIN, *STDOUT, *STDERR);
                    Time::HiRes::sleep(0.4);
                    q_take($file);
                    POSIX::_exit(0);
                }
            } else {
                my $wanted = $field->('queuedSubmissionId');
                my ($file) = grep { (q_cells($_))[0] eq $wanted } q_rows();
                my $text = defined $file ? (q_cells($file))[3] : '';
                if ($text =~ /STUCK/) { $bad->(-32603, 'the store is closed'); next; }
                q_take($file) if $text =~ /RACED/;
                q_change("on-delete");
                $good->('{"deleted":' . (defined $file && unlink($file) ? 'true' : 'false') . '}');
            }
        }
        exit 0;
    }
    my $words = join(' ', @ARGV); $words =~ s/\n/ /g;
    q_log('argv', "$words\n");
    q_log('starts', join(' ', '.', map { (q_cells($_))[2] } q_rows()) . "\n");
}
"#;

/// What one command answered.
#[derive(Debug)]
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Said {
    fn of(command: &mut Runner) -> Self {
        let output = command
            .output()
            .unwrap_or_else(|why| panic!("the command runs: {why}"));
        Self::read(&output)
    }

    fn read(output: &std::process::Output) -> Self {
        Self {
            code: output.status.code(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    fn text(&self) -> String {
        format!("{}\n{}", self.out, self.err)
    }

    /// The one line of a receipt, with this outcome.
    #[track_caller]
    fn outcome(&self, word: &str) {
        let tail = format!("outcome: {word}");
        let lines: Vec<&str> = self.out.lines().collect();
        assert!(
            self.code == Some(0) && lines.len() == 1 && lines[0].ends_with(&tail),
            "expected {tail}: {self:?}"
        );
    }
}

/// A session with a Claude lead and a spawned Codex worker, whose account is a folder of its own.
struct Bench {
    rig: Rig,
    session: &'static str,
    /// The launch carries the rig's home and config, see [`Bench::carried`].
    carried: bool,
    home: PathBuf,
    thread: String,
    rollout: PathBuf,
}

impl Bench {
    /// The conversation of the worker is not proven yet: see [`Bench::bind`].
    fn unbound(session: &'static str) -> Self {
        Self::profile(session, "on")
    }

    fn profile(session: &'static str, mode: &str) -> Self {
        Self::build(session, mode, false)
    }

    /// [`Bench::profile`] for a case that judges how a pane starts the worker. `_run` reads its
    /// global config from its environment, so the launch carries the home and the config of the
    /// rig there, as `ae` does: flags alone leave every switch off in a pane.
    fn carried(session: &'static str, mode: &str) -> Self {
        Self::build(session, mode, true)
    }

    fn build(session: &'static str, mode: &str, carried: bool) -> Self {
        let rig = Rig::new(session, &["claude", "codex"], None);
        let home = rig.scratch.join(".codex-work");
        let tools = rig.scratch.join("tools");
        for dir in [&home.join("queue"), &tools] {
            assert!(fs::create_dir_all(dir).is_ok(), "SETUP: {}", dir.display());
        }
        // macOS names a script after its interpreter, so each stub gets one with its own name.
        for tool in ["claude", "codex"] {
            let native = tools.join(tool);
            assert!(fs::copy("/usr/bin/perl", &native).is_ok(), "SETUP: {tool}");
            crate::warm::perl(&native);
            let file = rig.bin.join(tool);
            let body = fs::read_to_string(&file).unwrap_or_default();
            let mut body = body.replacen("/usr/bin/perl", &native.display().to_string(), 1);
            if tool == "codex" {
                let server = SERVER.replace("__OTHER__", OTHER_THREAD);
                body = body.replacen("use warnings;\n", &format!("use warnings;\n{server}"), 1);
                let entered = "    q_visible(($draft // '') . $typed); ++$turns;";
                body = body.replacen("    ++$turns;", entered, 1);
                body = body.replacen("    settled();\n", SHOW, 1);
            }
            assert!(fs::write(&file, body).is_ok(), "SETUP: the stub {tool}");
            let mode = fs::Permissions::from_mode(0o755);
            assert!(fs::set_permissions(&file, mode).is_ok(), "SETUP: {tool}");
            crate::warm::script(&file);
        }
        let bin = rig.bin.display();
        // `hooks` and `ownhooks` have only `hookstate` on.
        let direct = if matches!(mode, "off" | "hooks" | "ownhooks") {
            "off"
        } else {
            "on"
        };
        let hooks = if matches!(mode, "hooks" | "ownhooks") {
            "\nhookstate = on"
        } else {
            ""
        };
        let pin = if mode == "unpinned" { "" } else { " -m sol" };
        let config = format!(
            "[clients]\nclaude = {bin}/claude\n\
             cx-work = {bin}/codex config_home=$HOME/.codex-work\n\n\
             [profiles]\nleadp = \"claude --model fable\"\npeerp = \"cx-work{pin}\"\n\n\
             [features]\ndirect = {direct}{hooks}\n\n[roster]\nlead = leadp\n\n\
             [workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\n\
             auto_upgrade = off\nauto_reseat = off\n"
        );
        assert!(fs::write(&rig.config, config).is_ok(), "SETUP: the config");
        let bench = Self {
            rig,
            session,
            carried,
            home,
            thread: String::new(),
            rollout: PathBuf::new(),
        };
        if mode == "own" || mode == "ownhooks" {
            let tui = "[tui]\nterminal_title = [\"model\"]\n";
            assert!(fs::write(bench.home.join("config.toml"), tui).is_ok());
        }
        bench.start();
        let words = [PEER, "--using", "peerp", "--", "explain terminal_title"];
        let spawn = helper(&bench.rig.dir(session).join("spawn"));
        let spawned = Said::of(&mut bench.outside(spawn, &words));
        assert_eq!(spawned.code, Some(0), "SETUP: the worker: {spawned:?}");
        // The first task is an argument of the client, so no turn is typed for it.
        bench.until("the worker runs", || bench.log("starts").len() == 1);
        bench
    }

    fn new(session: &'static str) -> Self {
        let mut bench = Self::unbound(session);
        bench.bind();
        bench
    }

    /// The real watchdog of the session: its drift check reads the window of the worker.
    fn watch(&self) -> OwnedChild {
        let mut command = self.outside(ae(), &["_watchdog-run"]);
        let dir = self.rig.dir(self.session);
        command
            .arg(dir)
            .args(["--interval", "1", "--stale-secs", "999999"]);
        command.args(["--tg-supervise-secs", "0", "--idle-nudge-secs", "0"]);
        command.stdout(std::process::Stdio::null());
        command.stderr(std::process::Stdio::null());
        command
            .spawn()
            .unwrap_or_else(|why| panic!("the watchdog runs: {why}"))
    }

    /// The window, now wide enough for [`WORKING`], shows this, with the words `seen`: see [`SHOW`].
    #[track_caller]
    fn show(&self, person: &str, draft: &str, screen: &str, seen: &str) {
        let peer = self.pane(PEER);
        let resize = ["resize-window", "-t", &peer, "-x", "240", "-y", "60"];
        assert!(self.rig.tmux(&resize).0, "SETUP: a wide window");
        self.mark("next", &format!("{person}\t{draft}\t{screen}"));
        let frame = self.home.join("frame");
        let _ = fs::rename(self.home.join("next"), &frame);
        self.until(seen, || !frame.exists() && self.screen("-p").contains(seen));
    }

    fn screen(&self, how: &str) -> String {
        let look = ["capture-pane", how, "-t", &self.pane(PEER)];
        self.rig.tmux(&look).1
    }

    /// [`Bench::send`] through the `tmux` of [`LATE`].
    fn send_late(&self, when: &str, text: &str) -> Said {
        let file = self.rig.bin.join("tmux");
        let late = LATE.replace("__HOME__", &self.home.display().to_string());
        let written = fs::write(&file, late.replace("__WHEN__", when));
        let mode = fs::Permissions::from_mode(0o755);
        assert!(written.is_ok() && fs::set_permissions(&file, mode).is_ok());
        crate::warm::script(&file);
        let path = format!("{}:{}", self.rig.bin.display(), crate::cli::shadowed_path());
        let mut send = self.inside("send", &[PEER, text], "lead");
        send.env("BENCH_META", self.rig.dir(self.session).join("meta"));
        Said::of(send.env("PATH", path).env("AE_SEND_DEFER_SEC", "1"))
    }

    /// Prove the conversation of the worker, as its first turn does.
    fn bind(&mut self) {
        let now = ae::time::Timestamp::now().to_string();
        let born = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis());
        let hex = format!("{born:012x}");
        self.thread = format!("{}-{}-7da2-b14e-2f2efe68f5b5", &hex[..8], &hex[8..]);
        let meta = fs::read_to_string(self.rig.dir(self.session).join("meta")).unwrap_or_default();
        let key = format!("launch_id.{SLOT}=");
        let launch = meta.lines().find_map(|line| line.strip_prefix(&key));
        let launch = launch.unwrap_or_else(|| panic!("SETUP: a launch id: {meta}"));
        let day = self.home.join("sessions").join(now[..10].replace('-', "/"));
        assert!(fs::create_dir_all(&day).is_ok(), "SETUP: a day");
        for (thread, launch) in [(OTHER_THREAD, "none"), (self.thread.as_str(), launch)] {
            let rows = format!(
                "{{\"timestamp\":\"{now}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{thread}\",\"cwd\":\"{}\"}}}}\n\
                 {{\"timestamp\":\"{now}\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={launch}\"}}]}}}}\n",
                self.rig.project.display()
            );
            let stamp = now[..19].replace(':', "-");
            self.rollout = day.join(format!("rollout-{stamp}-{thread}.jsonl"));
            let written = fs::write(&self.rollout, rows);
            assert!(written.is_ok(), "SETUP: a conversation");
        }
        let out = ae()
            .env("HOME", &self.rig.scratch)
            .arg(ae::cli::REGISTER_SID)
            .arg(self.rig.dir(self.session))
            .args([SLOT, &self.thread])
            .output()
            .unwrap_or_else(|why| panic!("the handshake runs: {why}"));
        assert!(out.status.success(), "SETUP: the handshake: {out:?}");
        self.title(&format!("{}...", &self.thread[..29]));
    }

    fn title(&self, name: &str) {
        let pane = self.pane(PEER);
        assert!(self.rig.tmux(&["select-pane", "-t", &pane, "-T", name]).0);
    }

    fn switch_at(&self, when: &str, title: &str) {
        let sock = self.rig.sock.display().to_string();
        let pane = self.pane(PEER);
        let args = ["tmux", "-S", &sock, "select-pane", "-t", &pane, "-T", title];
        self.mark(when, &args.join("\n"));
    }

    /// Start the session, or resume it after a stop.
    #[track_caller]
    fn start(&self) -> Said {
        let server = self.rig.sock.display().to_string();
        let words = ["--local", self.session];
        let mut launch = self
            .rig
            .launch_command_with_server("socket", &server, &words);
        if self.carried {
            launch.env("AE_HOME", &self.rig.home);
            launch.env("CONFIG_FILE", &self.rig.config);
        }
        let said = Said::of(&mut launch);
        assert_eq!(said.code, Some(0), "the session starts: {said:?}");
        said
    }

    /// `command` from a shell outside ae.
    fn outside(&self, mut command: Runner, words: &[&str]) -> Runner {
        command
            .env("HOME", &self.rig.scratch)
            .env("AE_HOME", &self.rig.home)
            .env("CONFIG_FILE", &self.rig.config)
            .env("TMUX_TMPDIR", &self.rig.scratch)
            .env_remove("AE_SENDER_OVERRIDE")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(words);
        command
    }

    /// A helper of the session, from the pane of `agent`.
    fn inside(&self, verb: &str, words: &[&str], agent: &str) -> Runner {
        let verb = self.rig.dir(self.session).join(verb);
        let mut command = self.outside(helper(&verb), words);
        command
            .env("TMUX", format!("{},1,0", self.rig.sock.display()))
            .env("TMUX_PANE", self.pane(agent));
        command
    }

    fn run(&self, verb: &str, words: &[&str], agent: &str) -> Said {
        Said::of(&mut self.inside(verb, words, agent))
    }

    /// The lead sends `text` to the worker.
    fn send(&self, text: &str) -> Said {
        self.run("send", &[PEER, text], "lead")
    }

    /// The lead asks the worker, and the answer is the id of the request.
    #[track_caller]
    fn ask(&self, text: &str) -> String {
        let said = self.run("ask", &[PEER, text], "lead");
        assert_eq!(said.code, Some(0), "the ask: {said:?}");
        let id = said.out.lines().next().unwrap_or_default().trim();
        assert!(ae::tracked::is_request_id(id), "an id: {said:?}");
        id.to_owned()
    }

    /// Whether `id` is still open for the lead, and all that ae says about it.
    fn request(&self, id: &str) -> (bool, String) {
        let mine = self.run("requests", &["mine"], "lead");
        let open = mine
            .out
            .lines()
            .any(|line| line.contains(id) && line.starts_with("pending"));
        let shown = self.run("requests", &["--show", id], "lead");
        (open, shown.text().to_lowercase().replace('-', " "))
    }

    #[track_caller]
    fn until(&self, what: &str, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready() {
            assert!(Instant::now() < deadline, "{what}: {:?}", self.keys());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn pane(&self, agent: &str) -> String {
        let panes = self.rig.panes(self.session);
        let found = panes.iter().find(|(_, _, name)| name == agent);
        found.map_or_else(|| panic!("{agent}: {panes:?}"), |(pane, _, _)| pane.clone())
    }

    /// Everything that any window of the worker took from its pane.
    fn keys(&self) -> Vec<String> {
        let mut all = Vec::new();
        for dir in fs::read_dir(self.rig.scratch.join("codex-frames"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
        {
            all.extend(crate::codexfake::taken(&dir.path()));
        }
        all
    }

    fn turns(&self) -> usize {
        let keys = self.keys();
        keys.iter().filter(|key| key.starts_with("turn ")).count()
    }

    /// Whether the last typed turn of a window of the worker has these words.
    fn typed(&self, words: &str) -> bool {
        let windows = fs::read_dir(self.rig.scratch.join("codex-frames"));
        windows.into_iter().flatten().flatten().any(|window| {
            let turn = fs::read_to_string(window.path().join("codex.turn"));
            turn.is_ok_and(|turn| turn.contains(words))
        })
    }

    fn log(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.home.join(name)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// Every message to a server, in order: the server, the method and the parameters.
    fn calls(&self) -> Vec<(String, String, Value)> {
        let read = |line: &String| {
            let (server, call) = line.split_once('\t')?;
            let call = parse(call).unwrap_or_else(|why| panic!("one JSON a line: {why:?} {call}"));
            let method = call.get_str("method")?.to_owned();
            let given = call
                .get("params")
                .cloned()
                .unwrap_or(Value::Arr(Vec::new()));
            Some((server.to_owned(), method, given))
        };
        self.log("calls").iter().filter_map(read).collect()
    }

    /// The client id of every add so far, in order.
    fn adds(&self) -> Vec<String> {
        let calls = self.calls();
        let adds = calls.iter().filter(|call| call.1 == ADD);
        adds.map(|(_, _, given)| {
            let client = given.get_str("clientUserMessageId");
            client.unwrap_or_default().to_owned()
        })
        .collect()
    }

    /// ae ended every server that hung, `count` so far.
    #[track_caller]
    fn ended(&self, count: usize) {
        let hung = self.log("hung");
        assert_eq!(hung.len(), count, "SETUP: the servers that hung");
        self.until("no server is left", || {
            hung.iter().all(|server| {
                let probe = helper(Path::new("/bin/kill")).args(["-0", server]).output();
                probe.is_ok_and(|probe| !probe.status.success())
            })
        });
    }

    /// The client id of every row that waits, in order.
    fn queue(&self) -> Vec<String> {
        let mut files: Vec<PathBuf> = fs::read_dir(self.home.join("queue"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        files.sort();
        files
            .iter()
            .filter_map(|file| fs::read_to_string(file).ok())
            .filter_map(|row| row.split('\t').nth(2).map(str::to_owned))
            .collect()
    }

    /// The client id of every user message in the conversation of the worker.
    fn arrived(&self) -> Vec<String> {
        let text = fs::read_to_string(&self.rollout).unwrap_or_default();
        let read = |line: &str| {
            let row = parse(line).unwrap_or_else(|why| panic!("SETUP: a row: {why:?} {line}"));
            let payload = row.get("payload")?;
            let own = payload.get_str("thread_id") == Some(self.thread.as_str());
            let client = payload.get("item")?.get_str("client_id")?;
            own.then(|| client.to_owned())
        };
        text.lines().filter_map(read).collect()
    }

    /// Steer the stub. `window` = `open`: every row is taken soon after it came. `fault`: how the
    /// server answers before an add.
    fn mark(&self, name: &str, text: &str) {
        let done = fs::write(self.home.join(name), text);
        assert!(done.is_ok(), "SETUP: {name} = {text}");
    }

    /// Two rows that are not from ae wait in the conversation of the worker, each with an image.
    fn plant(&self) {
        for (at, client) in FOREIGN.iter().enumerate() {
            let row = format!(
                "01a2c754-000{at}-7000-8000-000000000000\t{}\t{client}\tPICTURE of my own",
                self.thread
            );
            let file = self.home.join(format!("queue/000{at}"));
            assert!(fs::write(file, row).is_ok(), "SETUP: a row of {client}");
        }
    }

    /// All that the journal says so far.
    fn journal(&self) -> String {
        let file = self.rig.dir(self.session).join("events.jsonl");
        fs::read_to_string(file).unwrap_or_default()
    }

    /// Whether `said`, or a row for the lead after the first `known` bytes, names the request `id`.
    fn told(&self, id: &str, known: usize, said: &Said) -> bool {
        let row = |row: &str| row.contains(id) && row.contains("\"target\":\"lead\"");
        said.text().contains(id) || self.journal()[known..].lines().any(row)
    }

    #[track_caller]
    fn stop(&self) {
        let said = Said::of(&mut self.outside(ae(), &["stop", self.session]));
        assert_eq!(said.code, Some(0), "the session stops: {said:?}");
    }

    /// The client of the worker has ended, and its pane shows a shell.
    fn end_tool(&self) {
        let peer = self.pane(PEER);
        let respawn = ["respawn-pane", "-k", "-t", &peer, "exec /bin/sh"];
        assert!(self.rig.tmux(&respawn).0, "SETUP: the client ends");
        let deadline = Instant::now() + Duration::from_secs(20);
        pane_command(|args| self.rig.tmux(args), &peer, deadline, is_shell);
    }
}

#[test]
fn launched169_a_worker_without_a_pinned_model_keeps_the_queue() {
    if skip() {
        return;
    }
    let mut bench = Bench::profile("cxfree", "unpinned");
    bench.bind();
    bench.mark("window", "open");
    {
        let _watchdog = bench.watch();
        let meta = bench.rig.dir(bench.session).join("meta");
        let read = format!("observed_model.{SLOT}=");
        bench.until("the drift check read the model", || {
            fs::read_to_string(&meta).is_ok_and(|text| text.contains(&read))
        });
    }
    bench.send("after the drift check").outcome("sent");
    assert_eq!(bench.adds().len(), 1, "handed to the queue");
    assert_eq!(bench.arrived(), bench.adds());
    assert!(bench.journal().contains("direct-pending"));
    assert!(!bench.typed("after the drift check"));
}

#[test]
fn codexnew167_only_the_visible_conversation_gets_the_words() {
    if skip() {
        return;
    }
    let fresh = "019f8c31-e794-7c73-961e-b48b1ba7e1bc";
    let title = format!("{}...", &fresh[..29]);
    for (name, during_list) in [("cxnew", false), ("cxlist", true)] {
        let bench = Bench::new(name);
        bench.mark("window", "open");
        bench.send("before the switch").outcome("sent");
        let queued = bench.adds();
        assert_eq!(queued.len(), 1);
        assert_eq!(bench.arrived(), queued);
        assert_eq!(bench.turns(), 0);
        let file = bench
            .rollout
            .to_string_lossy()
            .replace(&bench.thread, fresh);
        assert!(!Path::new(&file).exists());
        bench.mark("visible", &file);
        if during_list {
            bench.switch_at("on-list", &title);
        } else {
            bench.title(&title);
        }
        let words = "only in the visible conversation";
        bench.send(words).outcome("sent");
        assert_eq!(bench.adds(), queued, "no add after /new");
        assert!(bench.queue().is_empty());
        assert_eq!(bench.turns(), 1);
        bench.until("the first prompt creates the new rollout", || {
            fs::read_to_string(&file).is_ok_and(|text| text.contains(words))
        });
        let old = fs::read_to_string(&bench.rollout).unwrap_or_default();
        assert!(!old.contains(words));
    }
}

#[test]
fn codexnew167_a_worker_gets_the_pin_unless_the_person_chose_a_title() {
    if skip() {
        return;
    }
    let other = format!("{}...", &OTHER_THREAD[..29]);
    for (name, mode, title) in [
        ("cxold", "on", "Codex"),
        ("cxoff", "off", "Codex"),
        ("cxown", "own", "model sol"),
        ("cxother", "on", other.as_str()),
    ] {
        let mut bench = Bench::carried(name, mode);
        bench.bind();
        bench.title(title);
        bench.mark("window", "open");
        bench.send("for the box").outcome("sent");
        assert!(bench.adds().is_empty());
        assert!(bench.typed("for the box"));
        let pin = r#"tui.terminal_title=["session-id"]"#;
        let argv = bench.log("argv").join(" ");
        assert!(argv.contains("explain terminal_title"), "{argv}");
        assert_eq!(argv.contains("tui.terminal_title"), mode == "on", "{argv}");
        if name == "cxold" {
            bench.stop();
            bench.start();
            bench.until("the second start", || bench.log("argv").len() == 2);
            assert!(bench.log("argv").iter().all(|args| args.contains(pin)));
        }
    }
}

#[test]
fn codexnew167_a_receipt_on_the_old_thread_never_proves_the_new_one() {
    if skip() {
        return;
    }
    for (name, taken) in [("cxadd", true), ("cxwithdraw", false)] {
        let bench = Bench::new(name);
        if taken {
            bench.mark("taken", "yes");
        }
        bench.switch_at("on-add", &format!("{}...", &OTHER_THREAD[..29]));
        let said = bench.send("the title changes after the add");
        assert_eq!(bench.adds().len(), 1);
        assert_eq!(bench.turns(), 0);
        assert!(bench.queue().is_empty());
        if taken {
            said.outcome("uncertain");
            assert!(bench.journal().contains("unconfirmed-input"));
        } else {
            assert_eq!(said.code, Some(1), "{said:?}");
            assert!(!said.out.contains("outcome:"));
            assert!(said.err.contains("withdrew the message"), "{said:?}");
            let removed = |call: &(String, String, Value)| call.1 == "thread/queue/delete";
            assert!(bench.calls().iter().any(removed));
        }
    }
}

/// RED on f5fcfbecf: the messages are typed.
///
/// Kills: a message that is typed although the queue took it, the queue of the wrong account or
/// conversation, an add without its own list or without the whole greeting of the protocol, a text
/// on a command line, a changed text, and a client id that ae uses twice.
#[test]
fn a_message_reaches_a_codex_seat_without_a_key() {
    if skip() {
        return;
    }
    let bench = Bench::new("directsend");
    bench.mark("window", "open");
    let before = bench.keys();
    let body = "line one\nline \"two\" $HOME `x` 'q' \\n\n\n  indented ü 🙂";
    bench.send(body).outcome("sent");
    let asked = bench.ask("a question");
    let review = bench.run("review", &[PEER, "a review"], "lead");
    assert_eq!(review.code, Some(0), "{review:?}");
    let owed = bench.run("ask", &["lead", "a question back"], PEER);
    assert_eq!(owed.code, Some(0), "SETUP: the worker asks: {owed:?}");
    let reply = [owed.out.trim(), "an answer"];
    bench.run("reply", &reply, "lead").outcome("sent");
    assert_eq!(bench.keys(), before, "no key reached the pane");

    let ids = bench.adds();
    assert_eq!(bench.arrived(), ids, "each arrives once and in order");
    let unique: BTreeSet<&String> = ids.iter().collect();
    assert_eq!((ids.len(), unique.len()), (4, 4), "{ids:?}");
    let words = [body, asked.as_str(), "a review", "an answer"];
    let calls = bench.calls();
    let adds = calls.iter().enumerate().filter(|(_, call)| call.1 == ADD);
    for ((at, (server, _, add)), words) in adds.zip(words) {
        let thread = Some(bench.thread.as_str());
        assert_eq!(add.get_str("threadId"), thread);
        let queue = |call: &&(String, String, Value)| call.1.starts_with("thread/queue/");
        let asked = calls[..at].iter().rfind(queue);
        assert!(
            asked.is_some_and(|call| call.1 == LIST && call.2.get_str("threadId") == thread),
            "a list of this conversation comes before each add: {asked:?}"
        );
        let hello: Vec<&str> = calls[..at]
            .iter()
            .filter(|call| call.0 == *server)
            .map(|call| call.1.as_str())
            .take(2)
            .collect();
        assert_eq!(hello, ["initialize", "initialized"], "{words}");
        let Some(Value::Arr(input)) = add.get("input") else {
            panic!("an input: {add:?}");
        };
        assert!(input.len() == 1 && input[0].get_str("type") == Some("text"));
        let text = input[0].get_str("text").unwrap_or_default();
        assert!(text.contains(words), "{text}");
    }
    let argv = bench.log("servers").join("\n");
    assert!(
        !argv.contains("line one") && !argv.contains(&asked),
        "{argv}"
    );
    assert!(bench.request(&asked).0, "the request is open");
}

// The user types in the side chat. The main thread receives the unrelated request.
#[test]
fn waitname_the_sender_never_sees_a_question_from_the_side_chat() {
    if skip() {
        return;
    }
    let bench = Bench::new("wnside");
    let frame = include_str!("../fixtures/gateread/codex-side-focused-0.180.0-80x24.esc");
    let secret = "PRIVATE transfer tomorrow?";
    let draft = frame.replace("\x1b[2mAsk a follow-up question", secret);
    bench.show("", "", &draft, secret);
    let said = bench.send("an independent request");
    said.outcome("queued");
    assert_eq!(bench.queue().len(), 1);
    let pane = bench.pane(PEER);
    let cause = "delivery is not confirmed; ae does not see its input box.";
    let hint = format!("ae: peer (pane {pane}): {cause} Look at pane {pane}.\n");
    assert_eq!(said.err, hint, "{said:?}");
    assert!(!said.out.contains("PRIVATE"), "{said:?}");
    assert!(bench.screen("-p").contains(secret));
}

#[test]
fn waitname_codex_replaces_claude_before_the_add() {
    if skip() {
        return;
    }
    let bench = Bench::new("wncodex");
    let secret = "PRIVATE tomorrow?";
    bench.show("", secret, WORKING, secret);
    let meta = fs::read_to_string(bench.rig.dir(bench.session).join("meta")).unwrap_or_default();
    let key = "agent_bin.spawned.0=codex";
    assert!(meta.contains(key), "SETUP: a Codex seat");
    bench.mark("old", &meta.replace(key, "agent_bin.spawned.0=claude"));
    bench.mark("current", &meta);
    let said = bench.send_late("switch", "for the new client");
    said.outcome("queued");
    assert!(!bench.home.join("old").exists() && bench.queue().len() == 1);
    assert!(
        said.err.is_empty() && !said.text().contains("PRIVATE"),
        "{said:?}"
    );
}

// Same pane id, different client after the add. Its screen tells us nothing
// about the message of the former client.
#[test]
fn waitname_a_queued_send_quotes_nothing_from_a_replacement() {
    if skip() {
        return;
    }
    let bench = Bench::new("wnswitch");
    let mut command = bench.inside("send", &[PEER, "for the original client"], "lead");
    let pipe = std::process::Stdio::piped;
    let sender = command
        .stdout(pipe())
        .stderr(pipe())
        .spawn()
        .expect("a sender");
    bench.until("the add reached the queue", || bench.queue().len() == 1);
    let pane = bench.pane(PEER);
    let other = [
        "respawn-pane",
        "-k",
        "-t",
        &pane,
        "/usr/bin/perl",
        "-e",
        "$|=1; print qq(\\e[H\\e[2JPRIVATE replacement?\\r\\n); sleep 60",
    ];
    assert!(bench.rig.tmux(&other).0, "SETUP: another tool");
    bench.until("the other tool", || {
        bench.screen("-p").contains("PRIVATE replacement?")
    });
    let out = sender.wait_with_output().expect("the sender finishes");
    let said = Said::read(&out);
    said.outcome("queued");
    assert!(
        said.err.is_empty() && !said.out.contains("PRIVATE"),
        "{said:?}"
    );
}

/// RED on f5fcfbecf: nobody asks the queue before the message is typed.
///
/// Kills: a route that is on without its switch, a message that is lost when Codex has no queue, an
/// add after a list that failed, a server that hangs for ever, an add to a conversation that nobody
/// proved, a first task, a nudge or an interrupt that waits in the queue, and a message in the queue
/// of a window that is gone: it fires at the next resume.
#[test]
fn what_the_queue_cannot_take_is_typed() {
    if skip() {
        return;
    }
    let mut bench = Bench::unbound("directtype");
    let typed = |bench: &Bench, what: &str| {
        let before = bench.turns();
        bench.send(what).outcome("sent");
        assert_eq!(bench.turns(), before + 1, "{what}: {:?}", bench.keys());
    };
    typed(&bench, "nobody proved the conversation");
    bench.bind();
    let on = fs::read_to_string(&bench.rig.config).unwrap_or_default();
    let off = on.replace("direct = on", "direct = off");
    for (config, what) in [(off, "without the switch"), (on, "gone")] {
        assert_eq!(bench.log("servers").len(), 0, "ae asked nobody yet");
        let written = fs::write(&bench.rig.config, config);
        assert!(written.is_ok(), "SETUP: the switch");
        bench.mark("fault", what);
        typed(&bench, what);
    }
    for fault in ["closed", "nolist", "shape", "hang"] {
        bench.mark("fault", fault);
        let asked = bench.log("servers").len();
        assert!(asked > 0, "ae asked before {fault}");
        typed(&bench, fault);
        assert!(bench.log("servers").len() > asked, "{fault}: ae asked");
    }
    bench.ended(1);
    bench.mark("fault", "none");
    let before = bench.turns();
    let mut nudge = bench.inside("send", &[PEER, "a nudge"], "lead");
    let said = Said::of(nudge.env("_AE_EVENT_ACTION", "nudge"));
    assert_eq!(said.code, Some(0), "{said:?}");
    assert_eq!(bench.turns(), before + 1, "a nudge is typed: {said:?}");
    let said = bench.run("interrupt", &[PEER, "stop that"], "lead");
    assert_eq!(said.code, Some(0), "{said:?}");
    assert_eq!(bench.turns(), before + 2, "an interrupt is typed: {said:?}");

    bench.end_tool();
    let said = bench.send("nobody is there");
    assert!(said.code == Some(1) && said.out.is_empty(), "{said:?}");
    assert!(said.err.contains("REFUSED"), "{said:?}");
    assert_eq!(bench.adds(), Vec::<String>::new(), "never an add");
}

/// RED on f5fcfbecf: nobody asks for the list, so nobody changes the client.
///
/// The recorded conversation belongs to the client that ae started. Somebody starts another one in
/// the same pane, first while ae waits for the list, and the second message finds it there.
///
/// Kills: a proof that is older than the add, and an old conversation as the proof of a new client.
#[test]
fn another_client_in_the_pane_never_gets_the_old_conversation() {
    if skip() {
        return;
    }
    let bench = Bench::new("directswap");
    let (home, bin) = (bench.home.display(), bench.rig.bin.display());
    let client = format!("exec env CODEX_HOME={home} {bin}/codex");
    let (sock, pane) = (bench.rig.sock.display().to_string(), bench.pane(PEER));
    let words = [
        "tmux",
        "-S",
        &sock,
        "respawn-pane",
        "-k",
        "-t",
        &pane,
        &client,
    ];
    bench.mark("hook", &words.join("\n"));
    let said = bench.send("the client changes under this one");
    assert_eq!(bench.log("starts").len(), 2, "ae asked: {said:?}");
    assert!(!said.out.contains("outcome: queued"), "{said:?}");
    assert_eq!(bench.adds(), Vec::<String>::new(), "{said:?}");

    let before = bench.turns();
    bench
        .send("the old proof is still recorded")
        .outcome("sent");
    assert_eq!(bench.turns(), before + 1, "{:?}", bench.keys());
    assert_eq!(bench.adds(), Vec::<String>::new(), "never an add");
}

/// RED on f5fcfbecf: both messages are typed.
///
/// Kills: a second way after an unknown result, a result that sounds like a delivery, and a server
/// that hangs: ae waits for ever, or leaves it behind.
#[test]
fn a_message_without_an_answer_is_never_typed() {
    if skip() {
        return;
    }
    let bench = Bench::new("directmute");
    let before = bench.keys();
    let mute = bench.send("MUTE: stored without an answer");
    let begun = Instant::now();
    let hang = bench.send("HANG: stored, and the server stays");
    let took = begun.elapsed();
    assert!(took < Duration::from_mins(1), "a bounded wait: {took:?}");
    bench.ended(1);
    for said in [&mute, &hang] {
        let words = said.text();
        assert!(
            words.contains("uncertain") || words.contains("unknown"),
            "ae says that it does not know: {said:?}"
        );
    }
    let denied = bench.send("DENIED: refused after the add");
    for said in [&mute, &hang, &denied] {
        assert!(!said.out.contains("outcome: sent"), "{said:?}");
        assert!(!said.out.contains("outcome: queued"), "{said:?}");
    }
    assert_eq!(bench.keys(), before, "nothing is typed");
    assert_eq!(bench.queue().len(), 2, "one row each, and no second add");
}

/// RED on f5fcfbecf: the messages are typed.
///
/// Kills: a receipt by the text (two equal bodies), by the client id in any conversation, in a row
/// that names another one or in the words of a person, by the answer to the add alone, a wait
/// without an end, and a queued message that is typed as well.
#[test]
fn a_receipt_is_the_own_row_in_the_proven_conversation() {
    if skip() {
        return;
    }
    let bench = Bench::new("directreceipt");
    let before = bench.keys();
    bench.mark("window", "open");
    bench.send("the same words").outcome("sent");
    bench.mark("window", "");
    let begun = Instant::now();
    bench.send("the same words").outcome("queued");
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(30), "at most 15 s: {took:?}");
    assert_eq!(bench.queue().len(), 1, "the second one waits");

    bench.mark("window", "open");
    bench
        .send("ELSEWHERE: another conversation")
        .outcome("queued");
    let (adds, arrived) = (bench.adds(), bench.arrived());
    assert_eq!(arrived[..], [adds[0].as_str(), "typed-by-a-person"]);
    assert_eq!(bench.keys(), before, "nothing is typed");
}

/// A message waits, `restart` runs, and the next window finds only the rows that are not from ae.
#[track_caller]
fn taken_back(session: &'static str, restart: fn(&Bench) -> Said) {
    let bench = Bench::new(session);
    let id = bench.ask("do this later");
    assert_eq!(bench.queue().len(), 1, "the message waits");
    bench.plant();
    let known = bench.journal().len();
    let said = restart(&bench);
    bench.until("the worker is back", || bench.log("starts").len() == 2);
    let clean = format!(". {}", FOREIGN.join(" "));
    assert_eq!(bench.log("starts")[1], clean, "what the next window found");
    assert_eq!(bench.queue(), FOREIGN, "only the own row is removed");
    let (_, shown) = bench.request(&id);
    assert!(
        shown.contains("not delivered") || bench.told(&id, known, &said),
        "ae says that {id} did not arrive: {said:?} {shown}"
    );
    assert!(!bench.typed("do this later"), "never typed after an add");
}

/// RED on f5fcfbecf: the message is typed and does not wait.
///
/// Kills: a message that fires at the resume, in front of the resume turn, a removal of the row of a
/// person or of another tool, a removal that a row with an image stops, and one that nobody hears of.
#[test]
fn a_resume_takes_a_waiting_message_back() {
    if skip() {
        return;
    }
    taken_back("directresume", |bench| {
        bench.stop();
        bench.start()
    });
}

/// RED on f5fcfbecf, as [`a_resume_takes_a_waiting_message_back`].
///
/// Kills: a removal that only a start of the whole session does.
#[test]
fn a_relaunch_takes_a_waiting_message_back() {
    if skip() {
        return;
    }
    taken_back("directrelaunch", |bench| {
        bench.end_tool();
        let session = format!("@{}", bench.session);
        let said = Said::of(&mut bench.outside(ae(), &[&session, "relaunch", PEER]));
        assert_eq!(said.code, Some(0), "{said:?}");
        said
    });
}

/// RED on f5fcfbecf, as [`a_resume_takes_a_waiting_message_back`]. A refresh resumes the same
/// conversation and then asks for a checkpoint, which this stub never answers. So the test ends it
/// after that ask.
///
/// Kills: a removal that the resume inside a refresh leaves out, and an ask of ae itself, not of an
/// agent, that goes to the queue.
#[test]
fn a_refresh_takes_a_waiting_message_back() {
    if skip() {
        return;
    }
    taken_back("directrefresh", |bench| {
        let config = fs::read_to_string(&bench.rig.config).unwrap_or_default();
        let config = format!("{config}\n[prompt]\ninstructions = \"A new rule.\"\n");
        let written = fs::write(&bench.rig.config, config);
        assert!(written.is_ok(), "SETUP: a new rule");
        let report = bench.rig.scratch.join("refresh.log");
        let log = || {
            let file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&report);
            file.unwrap_or_else(|why| panic!("SETUP: the log of the refresh: {why}"))
        };
        let words = ["refresh", bench.session, PEER];
        let mut command = bench.outside(ae(), &words);
        let refresh = command.stdout(log()).stderr(log()).spawn();
        assert!(refresh.is_ok(), "SETUP: the refresh runs");
        let told = || fs::read_to_string(&report).unwrap_or_default();
        bench.until("the refresh reports the new start", || {
            told().contains("runs its conversation again")
        });
        bench.until("ae types its own ask", || bench.typed("SEATS CHECKPOINT"));
        Said {
            code: None,
            out: told(),
            err: String::new(),
        }
    });
}

/// RED on f5fcfbecf: the messages are typed and do not wait.
///
/// The race of a resume: the window takes one message just before its removal, and the removal of
/// the other one fails.
///
/// Kills: "not delivered" for a message that arrived or can still arrive, a resume that a failed
/// removal stops, and a lead that hears nothing of it.
#[test]
fn a_resume_reports_only_a_proved_removal() {
    if skip() {
        return;
    }
    let bench = Bench::new("directrace");
    let raced = bench.ask("RACED: the window is faster");
    let stuck = bench.ask("STUCK: it cannot be removed");
    let waiting = bench.queue();
    assert_eq!(waiting.len(), 2, "both wait");
    let known = bench.journal().len();
    bench.stop();
    let resumed = bench.start();
    bench.until("the worker is back", || bench.log("starts").len() == 2);
    assert_eq!(bench.arrived(), waiting[..1], "the first one arrived");
    assert_eq!(bench.queue(), waiting[1..], "the second one still waits");
    for id in [&raced, &stuck] {
        let (open, shown) = bench.request(id);
        assert!(open && !shown.contains("not delivered"), "{id}: {shown}");
    }
    for words in ["the window is faster", "it cannot be removed"] {
        assert!(!bench.typed(words), "never typed after an add: {words}");
    }
    assert!(
        bench.told(&stuck, known, &resumed),
        "the lead hears that {stuck} can still arrive: {resumed:?}"
    );
}

/// RED on f5fcfbecf: the first message is typed.
///
/// Kills: a lead who hears, at a resume without a list, that a message can still arrive which arrived
/// long ago.
#[test]
fn a_resume_without_a_list_names_only_what_can_still_arrive() {
    if skip() {
        return;
    }
    let bench = Bench::new("directnolist");
    bench.mark("window", "open");
    let old = bench.ask("this one arrives");
    bench.mark("window", "");
    let waiting = bench.ask("this one waits");
    let adds = bench.adds();
    assert_eq!((adds.len(), bench.queue().len()), (2, 1), "one waits");
    assert_eq!(bench.arrived(), adds[..1], "the other one arrived");
    bench.mark("fault", "nolist");
    let known = bench.journal().len();
    bench.stop();
    let resumed = bench.start();
    bench.until("the worker is back", || bench.log("starts").len() == 2);
    assert!(bench.told(&waiting, known, &resumed), "{resumed:?}");
    for id in [&old, &adds[0]] {
        assert!(!bench.told(id, known, &resumed), "{id} arrived long ago");
    }
}

/// RED on 845b81b27: ae asks the queue, and the message waits there until the turn has ended.
///
/// Kills: a queue or a record of it before ae types, a message that goes both ways, and a waiting row
/// that ae takes away.
#[test]
fn a_running_turn_gets_a_message_in_its_empty_box() {
    if skip() {
        return;
    }
    let bench = Bench::new("directbusy");
    bench.plant();
    bench.mark("window", "open");
    bench.show("", "", WORKING, &"─".repeat(80));
    let before = bench.keys().len();
    let said = bench.send("a correction");
    assert!(bench.adds().is_empty(), "the turn runs: {said:?}");
    said.outcome("sent");
    let once = ["paste ready", "enter ready draft", "turn sent"];
    assert!(bench.keys().split_off(before) == once && bench.typed("a correction"));
    let asked = bench.ask("a question");
    assert!(bench.typed(&asked) && bench.request(&asked).0, "{asked}");
    let review = bench.run("review", &[PEER, "a review"], "lead");
    assert!(review.code == Some(0) && bench.typed("a review"));
    let owed = bench.run("ask", &["lead", "a question back"], PEER);
    let reply = [owed.out.trim(), "an answer"];
    bench.run("reply", &reply, "lead").outcome("sent");
    assert!(bench.typed("an answer"));
    assert_eq!(bench.keys().split_off(before), once.repeat(4));
    assert_eq!(bench.queue(), FOREIGN, "the rows that wait still wait");
    assert!(bench.log("servers").is_empty() && !bench.journal().contains("direct-pending"));
}

/// GREEN on 845b81b27: a guard. [`a_message_reaches_a_codex_seat_without_a_key`] has the idle box.
///
/// Kills: a key into a draft, a search, a dialog or a service wait, a turn that only a cut row or two
/// screens suggest, and an unknown add that is typed because a turn runs by then.
#[test]
fn without_a_running_turn_and_an_empty_box_the_queue_takes_it() {
    if skip() {
        return;
    }
    let bench = Bench::new("directother");
    let keys = bench.keys();
    bench.mark("next", &format!("\t\t{WORKING}"));
    let mute = bench.send("MUTE: the turn starts after this add");
    bench.until("SETUP: the turn", || bench.screen("-p").contains(RUNS));
    assert!(mute.text().contains("uncertain"), "{mute:?}");
    bench.mark("window", "open");
    let (over, _) = WORKING.rsplit_once("\n  \u{1b}[1m←").unwrap_or_default();
    let search = format!("{over}\n  \u{1b}[2mreverse-i-search: \u{1b}[0m");
    let cut = WORKING.replacen(" to interrupt)", " to inter…", 1);
    let bright = WORKING.replacen("\u{1b}[2mAsk", "Ask", 1);
    for (draft, screen, seen) in [
        ("", search.as_str(), "reverse-i-search:"),
        ("", cut.as_str(), "esc to inter…"),
        ("", SERVICE_WAIT, "Dismiss and keep waiting"),
        ("", DIALOG, "Trust and continue"),
        (DRAFT, WORKING, DRAFT),
        ("", bright.as_str(), RUNS),
    ] {
        bench.show("", draft, screen, seen);
        bench.send("this one waits").outcome("sent");
        assert!(bench.screen("-p").contains(seen), "{seen}: it still stands");
    }
    // Printed it is a running turn, styled a draft. The second look finds an idle empty box.
    let styled = occupancy(&bench.screen("-ep"), InputModel::StyleDelimited);
    let printed = ae::harness_state::classify(&bench.screen("-p"), ToolKind::Codex);
    assert_eq!((printed.as_str(), styled), ("busy", Occupancy::Occupied));
    let (_, idle) = WORKING.split_once('\n').unwrap_or_default();
    bench.mark("next", &format!("\t\t{idle}"));
    bench.send_late("capture-pane", "late").outcome("sent");
    assert_eq!((bench.keys(), bench.adds().len()), (keys, 8));
}

/// RED on 845b81b27: the first message goes to the queue.
///
/// Kills: a second way after a late draft, words behind the paste or a lost Enter, and a key for a
/// client that replaced the proved one during the look that chose the way.
#[test]
fn a_message_for_the_box_never_enters_the_queue() {
    if skip() {
        return;
    }
    let bench = Bench::new("directlost");
    for (when, person, late, pasted) in [
        ("-e", "", DRAFT, 0),
        ("load-buffer", "", DRAFT, 0),
        ("", "behind", "", 1),
        ("Enter", "", "", 1),
        ("-e", "", "swap", 0),
    ] {
        bench.show(person, "", WORKING, RUNS);
        let change = if late == "swap" { late } else { "next" };
        bench.mark(change, &format!("\t{late}\t{WORKING}"));
        let before = bench.keys().len();
        let said = bench.send_late(when, "for the box");
        assert!(bench.adds().is_empty(), "{when} {late}: {said:?}");
        let unknown = when == "Enter" && said.out.contains("outcome: uncertain");
        assert!(said.code == Some(1) || unknown, "{when} {late}: {said:?}");
        let keys = bench.keys().split_off(before);
        assert_eq!(keys, vec!["paste ready"; pasted], "{when} {late}: {said:?}");
    }
    assert_eq!(bench.log("starts").len(), 2, "SETUP: another client");
    assert!(bench.log("servers").is_empty() && !bench.journal().contains("direct-pending"));
}
