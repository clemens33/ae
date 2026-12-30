//! FROZEN ACCEPTANCE (slice A, switch `direct`): ae hands a message for a Codex seat to the queue of
//! its conversation, through `codex app-server` over standard input and output, and types nothing.
//!
//! ORACLE: the plan `.local/direct/plan.md` with the rulings of 30 December 2026, and the behaviour
//! of codex 0.180.0 as measured that day (`.local/direct/measure/README.md`). The real client takes
//! a row of the queue every 10 s. The answers and the rollout rows of the stub are the measured ones.
//!
//! * The order is `thread/queue/list`, then `thread/queue/add` with an own client id. Without a good
//!   answer before the add ae types as before. After the add it never types this message.
//! * The receipt is the own client id in the rollout of the proven conversation: `sent`. Without it
//!   the answer is `queued` after at most 15 s.
//! * Before a resume and a retire ae removes its own rows and tells the sender. A row that it cannot
//!   remove stops no resume, and the lead hears which message can still arrive.
//! * A row older than 60 s is typed only when its removal is confirmed.
//!
//! The queue is a folder of the account with one file for each row, so a removal and the window that
//! takes a row exclude each other, as measured (30 of 30 races). A word in a message picks the fault:
//! `MUTE` is stored without an answer, `DENIED` is refused, `STUCK` cannot be removed, `RACED` is
//! taken by the window just before its removal, `ELSEWHERE` lands in another conversation.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ae::json::{Value, parse};

use super::{Rig, ae, helper, pane_command, skip};
use crate::cli::Runner;
use crate::support::is_shell;
use crate::watchdog_step::Stepper;

const PEER: &str = "peer";
const SLOT: &str = "spawned.0";
const OTHER_THREAD: &str = "01a2c754-e794-7c73-961e-b48b1ba7e1bc";
/// Rows of a person at the window and of another tool. The last name begins almost like one of ae.
const FOREIGN: [&str; 2] = ["1d23ba79-9bc8-4fa0-b13c-9549f523d8ba", "aerial-tool-7"];

/// What the stub does before it is a window: serve the queue, or take one row as the window does.
const SERVER: &str = r#"
{
    use Time::HiRes ();
    use POSIX ();
    my $home = $ENV{CODEX_HOME} // "$ENV{HOME}/.codex";
    sub q_read { open(my $fh, '<:raw', $_[0]) or return; local $/; return scalar <$fh>; }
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
    sub q_take {
        my (undef, $thread, $client, $text) = q_cells($_[0]);
        unlink($_[0]) or return;
        $thread = '__OTHER__' if $text =~ /ELSEWHERE/;
        my @now = gmtime;
        my $at = sprintf('%04d-%02d-%02dT%02d:%02d:%02d.000Z', $now[5] + 1900, $now[4] + 1, @now[3, 2, 1, 0]);
        my $turn = sprintf('01a2c754-%04x-7000-8000-%012x', $$ & 0xffff, Time::HiRes::time() * 1000);
        my $ids = qq("turn_id":"$turn","root_turn_id":"$turn");
        my $rows = '';
        for my $row (
            qq("event_msg","payload":{"type":"task_started","turn_attribution":{"turn_id":"$turn","turn_trigger":"queue","parent_turn_id":null,"initiating_agent_path":null,"root_turn_id":"$turn"},$ids,"model_context_window":475000,"collaboration_mode_kind":"default"}),
            qq("response_item","payload":{"type":"message","id":"msg_$turn","role":"user","content":[{"type":"input_text","text":"$text"}],"internal_chat_message_metadata_passthrough":{"turn_id":"$turn","content_item_kinds":["user.text"]}}),
            qq("event_msg","payload":{"type":"item_completed","thread_id":"$thread","turn_id":"$turn","item":{"type":"UserMessage","id":"$turn","client_id":"$client","content":[{"type":"text","text":"$text","text_elements":[]}]}}),
            qq("event_msg","payload":{"type":"task_complete",$ids,"last_agent_message":"Noted."}),
        ) { $rows .= qq({"timestamp":"$at","type":$row}\n); }
        my $file = q_rollout($thread) // die "no rollout of $thread";
        open(my $fh, '>>:raw', $file) or die "$file: $!";
        syswrite($fh, $rows) == length($rows) or die "$file: $!";
    }
    if (($ARGV[0] // '') eq 'take') { q_take($_) for q_rows(); exit 0; }
    if (grep { $_ eq 'app-server' } @ARGV) {
        q_log('servers', join(' ', @ARGV) . "\n");
        my $fault = q_read("$home/fault") // '';
        exit 1 if $fault eq 'gone';
        $| = 1;
        my ($open, $count) = (0, 0);
        while (my $line = <STDIN>) {
            $line =~ s/\s*\z//;
            q_log('calls', "$line\n");
            my $field = sub { return $line =~ /"$_[0]"\s*:\s*"((?:[^"\\]|\\.)*)"/ ? $1 : ''; };
            my ($id) = $line =~ /"id"\s*:\s*("[^"]*"|\d+)/ or next;
            my ($method, $thread) = ($field->('method'), $field->('threadId'));
            my $good = sub { print qq({"id":$id,"result":$_[0]}\n); };
            my $bad = sub { print qq({"error":{"code":$_[0],"message":"$_[1]"},"id":$id}\n); };
            if ($method eq 'initialize') {
                $open = $line =~ /"experimentalApi"\s*:\s*true/;
                if ($fault eq 'closed') { $bad->(-32600, 'not now'); }
                else { $good->(qq({"codexHome":"$home","platformFamily":"unix","platformOs":"macos","userAgent":"codex/0.180.0"})); }
            } elsif ($method !~ m{\Athread/queue/(?:list|add|delete)\z} || $fault eq 'nolist') {
                $bad->(-32600, "Invalid request: unknown variant `$method`");
            } elsif (!$open) {
                $bad->(-32600, "$method requires experimentalApi capability");
            } elsif ($method eq 'thread/queue/list') {
                my @found;
                for my $cells (map { [q_cells($_)] } q_rows()) {
                    my ($row, $of, $client, $text) = @$cells;
                    push @found, qq({"id":"$row","input":[{"type":"text","text":"$text","text_elements":[]}],"clientUserMessageId":"$client","responsesapiClientMetadata":null})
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
                exit 0 if $text =~ /MUTE/;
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
                $good->('{"deleted":' . (defined $file && unlink($file) ? 'true' : 'false') . '}');
            }
        }
        exit 0;
    }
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
    home: PathBuf,
    thread: String,
    rollout: PathBuf,
}

impl Bench {
    /// The conversation of the worker is not proven yet: see [`Bench::bind`].
    fn unbound(session: &'static str) -> Self {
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
            }
            assert!(fs::write(&file, body).is_ok(), "SETUP: the stub {tool}");
            let mode = fs::Permissions::from_mode(0o755);
            assert!(fs::set_permissions(&file, mode).is_ok(), "SETUP: {tool}");
            crate::warm::script(&file);
        }
        let bin = rig.bin.display();
        let config = format!(
            "[clients]\nclaude = {bin}/claude\n\
             cx-work = {bin}/codex config_home=$HOME/.codex-work\n\n\
             [profiles]\nleadp = \"claude --model fable\"\npeerp = \"cx-work -m sol\"\n\n\
             [features]\ndirect = on\n\n[roster]\nlead = leadp\n\n\
             [workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\n\
             auto_upgrade = off\nauto_reseat = off\n"
        );
        assert!(fs::write(&rig.config, config).is_ok(), "SETUP: the config");
        let bench = Self {
            rig,
            session,
            home,
            thread: String::new(),
            rollout: PathBuf::new(),
        };
        bench.start();
        let words = [PEER, "--using", "peerp", "--", "first task"];
        let spawned = bench.run("spawn", &words, None);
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
    }

    /// Start the session, or resume it after a stop.
    #[track_caller]
    fn start(&self) -> Said {
        let (code, out, err) = self.rig.launch(&["--local", self.session]);
        let said = Said { code, out, err };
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

    /// A helper of the session, from the pane of `agent` or from a shell outside ae.
    fn run(&self, verb: &str, words: &[&str], agent: Option<&str>) -> Said {
        let verb = self.rig.dir(self.session).join(verb);
        let mut command = self.outside(helper(&verb), words);
        if let Some(agent) = agent {
            command
                .env("TMUX", format!("{},1,0", self.rig.sock.display()))
                .env("TMUX_PANE", self.pane(agent));
        }
        Said::of(&mut command)
    }

    /// The lead sends `text` to the worker.
    fn send(&self, text: &str) -> Said {
        self.run("send", &[PEER, text], Some("lead"))
    }

    /// The lead asks the worker, and the answer is the id of the request.
    #[track_caller]
    fn ask(&self, text: &str) -> String {
        let said = self.run("ask", &[PEER, text], Some("lead"));
        assert_eq!(said.code, Some(0), "the ask: {said:?}");
        let id = said.out.lines().next().unwrap_or_default().trim();
        assert!(ae::tracked::is_request_id(id), "an id: {said:?}");
        id.to_owned()
    }

    /// Whether `id` is still open for the lead, and all that ae says about it.
    fn request(&self, id: &str) -> (bool, String) {
        let mine = self.run("requests", &["mine"], Some("lead"));
        let open = mine
            .out
            .lines()
            .any(|line| line.contains(id) && line.starts_with("pending"));
        let shown = self.run("requests", &["--show", id], Some("lead"));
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

    /// Whether the last typed turn of a window has these words.
    fn typed(&self, words: &str) -> bool {
        let frames = fs::read_dir(self.rig.scratch.join("codex-frames"));
        frames.into_iter().flatten().flatten().any(|entry| {
            let turn = fs::read_to_string(entry.path().join("codex.turn"));
            turn.is_ok_and(|text| text.contains(words))
        })
    }

    fn turns(&self) -> usize {
        let keys = self.keys();
        keys.iter().filter(|key| key.starts_with("turn ")).count()
    }

    fn log(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.home.join(name)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// The parameters of every call of this method, in order.
    fn calls(&self, method: &str) -> Vec<Value> {
        let calls = self.log("calls");
        calls
            .iter()
            .map(|line| parse(line).unwrap_or_else(|why| panic!("one JSON a line: {why:?} {line}")))
            .filter(|call| call.get_str("method") == Some(method))
            .filter_map(|call| call.get("params").cloned())
            .collect()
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

    /// The client ids in the conversation of the worker.
    fn arrived(&self) -> Vec<String> {
        let text = fs::read_to_string(&self.rollout).unwrap_or_default();
        let ids = text.split("\"client_id\":\"").skip(1);
        ids.filter_map(|rest| rest.split('"').next().map(str::to_owned))
            .collect()
    }

    /// Steer the stub. `window` = `open`: every row is taken soon after it came. `fault`: how the
    /// server answers before an add.
    fn mark(&self, name: &str, text: &str) {
        let done = fs::write(self.home.join(name), text);
        assert!(done.is_ok(), "SETUP: {name} = {text}");
    }

    /// Two rows that are not from ae wait in the conversation of the worker.
    fn plant(&self) {
        for (at, client) in FOREIGN.iter().enumerate() {
            let row = format!(
                "01a2c754-000{at}-7000-8000-000000000000\t{}\t{client}\tmy own line",
                self.thread
            );
            let file = self.home.join(format!("queue/000{at}"));
            assert!(fs::write(file, row).is_ok(), "SETUP: a row of {client}");
        }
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

/// RED on f5fcfbecf: the messages are typed.
///
/// Kills: a message that is typed although the queue took it, the queue of the wrong account or
/// conversation, an add without the list before it, a text on a command line, a changed text, and a
/// client id that ae uses twice.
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
    let review = bench.run("review", &[PEER, "a review"], Some("lead"));
    assert_eq!(review.code, Some(0), "{review:?}");
    let owed = bench.run("ask", &["lead", "a question back"], Some(PEER));
    assert_eq!(owed.code, Some(0), "SETUP: the worker asks: {owed:?}");
    let reply = [owed.out.trim(), "an answer"];
    bench.run("reply", &reply, Some("lead")).outcome("sent");
    assert_eq!(bench.keys(), before, "no key reached the pane");

    let adds = bench.calls("thread/queue/add");
    let ids: Vec<&str> = adds
        .iter()
        .filter_map(|add| add.get_str("clientUserMessageId"))
        .collect();
    assert_eq!(bench.arrived(), ids, "each arrives once and in order");
    let unique: BTreeSet<&&str> = ids.iter().collect();
    assert_eq!((ids.len(), unique.len()), (4, 4), "{ids:?}");
    let words = [body, asked.as_str(), "a review", "an answer"];
    for (add, words) in adds.iter().zip(words) {
        assert_eq!(add.get_str("threadId"), Some(bench.thread.as_str()));
        let Some(Value::Arr(input)) = add.get("input") else {
            panic!("an input: {add:?}");
        };
        let texts: Vec<&str> = input.iter().filter_map(|it| it.get_str("text")).collect();
        assert!(texts.len() == 1 && texts[0].contains(words), "{texts:?}");
    }
    let calls = bench.log("calls");
    let first = calls.iter().find(|line| line.contains("thread/queue/"));
    assert!(first.is_some_and(|line| line.contains("thread/queue/list")));
    let argv = bench.log("servers").join("\n");
    assert!(
        !argv.contains("line one") && !argv.contains(&asked),
        "{argv}"
    );
    assert!(bench.request(&asked).0, "the request is open");
}

/// RED on f5fcfbecf: nobody asks the queue before the message is typed.
///
/// Kills: a route that is on without its switch, a message that is lost when Codex has no queue, an
/// add after a list that failed, an add to a conversation that nobody proved, an interrupt that waits
/// in the queue, and a message in the queue of a window that is gone: it fires at the next resume.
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
    for fault in ["closed", "nolist", "shape"] {
        bench.mark("fault", fault);
        let asked = bench.log("servers").len();
        assert!(asked > 0, "ae asked before {fault}");
        typed(&bench, fault);
        assert!(bench.log("servers").len() > asked, "{fault}: ae asked");
    }
    bench.mark("fault", "none");
    let before = bench.turns();
    let said = bench.run("interrupt", &[PEER, "stop that"], Some("lead"));
    assert_eq!(said.code, Some(0), "{said:?}");
    assert_eq!(bench.turns(), before + 1, "{said:?}");

    bench.end_tool();
    let said = bench.send("nobody is there");
    assert!(said.code == Some(1) && said.out.is_empty(), "{said:?}");
    assert!(said.err.contains("REFUSED"), "{said:?}");
    assert_eq!(bench.calls("thread/queue/add").len(), 0, "never an add");
}

/// RED on f5fcfbecf: both messages are typed.
///
/// Kills: a second way after an unknown result, and a result that sounds like a delivery.
#[test]
fn a_message_without_an_answer_is_never_typed() {
    if skip() {
        return;
    }
    let bench = Bench::new("directmute");
    let before = bench.keys();
    let mute = bench.send("MUTE: stored without an answer");
    let words = mute.text();
    assert!(
        words.contains("uncertain") || words.contains("unknown"),
        "ae says that it does not know: {mute:?}"
    );
    let denied = bench.send("DENIED: refused after the add");
    for said in [&mute, &denied] {
        assert!(!said.out.contains("outcome: sent"), "{said:?}");
        assert!(!said.out.contains("outcome: queued"), "{said:?}");
    }
    assert_eq!(bench.keys(), before, "nothing is typed");
    assert_eq!(bench.queue().len(), 1, "one row, and no second add of it");
}

/// RED on f5fcfbecf: the messages are typed.
///
/// Kills: a receipt by the text (two equal bodies), by the client id in any conversation, by the
/// answer to the add alone, a wait without an end, and a queued message that is typed as well.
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
    assert_eq!(bench.arrived().len(), 1, "only the first one arrived");
    assert_eq!(bench.keys(), before, "nothing is typed");
}

/// A message waits, `restart` runs, and the next window finds only the rows that are not from ae.
#[track_caller]
fn taken_back(session: &'static str, starts: usize, restart: fn(&Bench)) {
    let bench = Bench::new(session);
    let id = bench.ask("do this later");
    assert_eq!(bench.queue().len(), 1, "the message waits");
    bench.plant();
    let before = bench.log("starts").len();
    restart(&bench);
    let seen = bench.log("starts").split_off(before);
    let clean = format!(". {}", FOREIGN.join(" "));
    assert_eq!(seen, vec![clean; starts], "what the next window found");
    assert_eq!(bench.queue(), FOREIGN, "only the own row is removed");
    let told = || {
        let (open, shown) = bench.request(&id);
        !open && shown.contains("not delivered")
    };
    bench.until("the asker is told", told);
}

/// RED on f5fcfbecf: the message is typed and does not wait.
///
/// Kills: a message that fires at the resume, in front of the resume turn, a removal of the row of a
/// person or of another tool, and a sender who still waits for an answer.
#[test]
fn a_resume_takes_a_waiting_message_back() {
    if skip() {
        return;
    }
    taken_back("directresume", 1, |bench| {
        bench.stop();
        bench.start();
        bench.until("the worker is back", || bench.log("starts").len() == 2);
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
    taken_back("directrelaunch", 1, |bench| {
        bench.end_tool();
        let session = format!("@{}", bench.session);
        let said = Said::of(&mut bench.outside(ae(), &[&session, "relaunch", PEER]));
        assert_eq!(said.code, Some(0), "{said:?}");
    });
}

/// RED on f5fcfbecf, as [`a_resume_takes_a_waiting_message_back`]. The refresh goes on with a
/// checkpoint that this stub never answers, so the test ends it after the new start.
///
/// Kills: a refresh that keeps the conversation and its old message.
#[test]
fn a_refresh_takes_a_waiting_message_back() {
    if skip() {
        return;
    }
    taken_back("directrefresh", 1, |bench| {
        let config = fs::read_to_string(&bench.rig.config).unwrap_or_default();
        let config = format!("{config}\n[prompt]\ninstructions = \"A new rule.\"\n");
        let written = fs::write(&bench.rig.config, config);
        assert!(written.is_ok(), "SETUP: a new rule");
        let words = ["refresh", bench.session, PEER];
        let refresh = bench.outside(ae(), &words).spawn();
        assert!(refresh.is_ok(), "SETUP: the refresh runs");
        bench.until("the worker is back", || bench.log("starts").len() == 2);
    });
}

/// RED on f5fcfbecf, as [`a_resume_takes_a_waiting_message_back`].
///
/// Kills: a message that stays in the conversation of a retired worker.
#[test]
fn a_retire_takes_a_waiting_message_back() {
    if skip() {
        return;
    }
    taken_back("directretire", 0, |bench| {
        let said = bench.run("retire", &[PEER, "--drop-owed", "over"], Some("lead"));
        assert_eq!(said.code, Some(0), "{said:?}");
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
    let journal = bench.rig.dir(bench.session).join("events.jsonl");
    let rows = || fs::read_to_string(&journal).unwrap_or_default();
    let known = rows().len();
    bench.stop();
    let resumed = bench.start();
    bench.until("the worker is back", || bench.log("starts").len() == 2);
    assert_eq!(bench.arrived(), waiting[..1], "the first one arrived");
    assert_eq!(bench.queue(), waiting[1..], "the second one still waits");
    for id in [&raced, &stuck] {
        let (open, shown) = bench.request(id);
        assert!(open && !shown.contains("not delivered"), "{id}: {shown}");
    }
    let all = rows();
    let noted = all[known..]
        .lines()
        .any(|row| row.contains(&stuck) && row.contains("\"target\":\"lead\""));
    assert!(
        noted || resumed.text().contains(&stuck),
        "the lead hears that {stuck} can still arrive: {resumed:?}"
    );
}

/// RED on f5fcfbecf: the messages are typed at once.
///
/// The race of a parked queue: after `Esc` the window reads no row until somebody types. The clock
/// is the real one, because the 60 s are the contract.
///
/// Kills: a message that waits for ever, one that is typed too early, typed twice or typed beside
/// its row, and one that is typed although the window took it just before the removal.
#[test]
fn a_parked_message_is_typed_only_after_a_proved_removal() {
    if skip() {
        return;
    }
    let bench = Bench::new("directpark");
    let turns = bench.turns();
    let begun = Instant::now();
    bench.send("parked words").outcome("queued");
    bench.send("RACED: the window is faster").outcome("queued");
    let waiting = bench.queue();
    assert_eq!(waiting.len(), 2, "both wait");

    let log = fs::File::create(bench.rig.scratch.join("watch.err"));
    let log = log.unwrap_or_else(|why| panic!("SETUP: the log of the watchdog: {why}"));
    let mut command = ae();
    command
        .arg(ae::cli::WATCHDOG_RUN)
        .arg(bench.rig.dir(bench.session))
        .args(["--interval", "60", "--step-channel", "directsteps"])
        .args(["--idle-nudge-secs", "0", "--tg-supervise-secs", "0"])
        .env("HOME", &bench.rig.scratch)
        .env("AE_HOME", &bench.rig.home)
        .env("CONFIG_FILE", &bench.rig.config)
        .stdout(std::process::Stdio::null())
        .stderr(log);
    let _watchdog = command
        .spawn()
        .unwrap_or_else(|why| panic!("SETUP: the watchdog: {why}"));
    let mut steps = Stepper::new(&bench.rig.sock, "directsteps");
    steps.ready();
    steps.steps(1);
    let early = bench.turns();
    if begun.elapsed() < Duration::from_secs(55) {
        assert_eq!(early, turns, "nothing is typed before 60 s");
    }

    let bound = Duration::from_secs(120);
    let done = steps.step_until_within(bound, || bench.turns() > turns && bench.queue().is_empty());
    assert!(done.is_some(), "{:?} {:?}", bench.keys(), bench.queue());
    steps.steps(2);
    assert_eq!(bench.turns(), turns + 1, "typed once: {:?}", bench.keys());
    assert!(bench.typed("parked words"), "the parked one is typed");
    assert_eq!(bench.arrived(), waiting[1..], "the other one arrived");
}
