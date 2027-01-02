//! FROZEN ACCEPTANCE (slice claude-door, switch `direct`): ae hands a `send`, an `ask`, a `reply` and a
//! `review` for a Claude seat to a small mod in that client, through files in a folder, and types
//! nothing. Every other text for that seat stays typed.
//!
//! ORACLE: the contract `.local/direct/claude.md`, whose last section wins, the three rulings of
//! 30 December 2026 on `.local/direct/claude-tests.md`, and Claude Code 2.1.358 as measured that day.
//!
//! The protocol. `<session>/direct/<slot>.<uuid>/` belongs to one start of the client process of one
//! seat. The UUID is fresh for each start, also for an ordinary resume, which keeps the recorded
//! `launch_id.<slot>`. The client learns the folder from its environment. The name of that variable is
//! free.
//! * `ready`: one JSON object with `pid`, `session`, `version` and `generation`. The mod writes it at
//!   its start and at each change of the conversation, which raises the generation.
//! * `inbox/<id>.msg`: one line with a JSON object (`launch`, which is that UUID, `conversation` and
//!   `generation`), then the exact text. Files appear by rename, and the order of the names is the
//!   order of the messages. The last line of the text is a line of ae in its brackets that names `<id>`.
//! * `held/<id>.msg`: the same file, after the mod claimed it. `receipts/<id>`: `ok`, `drop <reason>` or `stale`.
//!
//! Only a row of Claude in the file of the right conversation proves a delivery. The fake client below
//! plays the mod and writes the measured rows. A word in a message picks what happens: `BUSY` is taken
//! in the middle of a turn, `WAITS` stays in the queue of the client until the test says how it ends,
//! `DROPS` is removed from it, `TRICKS` and `GARBLED` give false proofs, `CLEARS` meets a new
//! conversation at the claim, `LATE` too, but `ready` names it only after the receipt, and `ROUND`
//! meets one that changed and came back.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, UNIX_EPOCH};

use ae::json::{Value, parse};

use super::{OwnedChild, Rig, ae, helper, pane_command, skip};
use crate::cli::{Runner, bounded};
use crate::support::is_shell;
use crate::watchdog_step::Stepper;

const PEER: &str = "peer";
const SLOT: &str = "spawned.0";
const CLEANUP: &str = "\"action\":\"direct-cleanup\"";
const BODY: &str = "line one\nline \"two\" $HOME `x` 'q' \\n\n\n  indented ü 🙂";

pub(super) const CLAUDE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Cwd ();
use Time::HiRes ();
my $home = $ENV{CLAUDE_CONFIG_DIR} // "$ENV{HOME}/.claude";
sub get { open(my $fh, '<:raw', $_[0]) or return; local $/; return scalar(<$fh>) // ''; }
sub add {
    open(my $fh, '>>:raw', $_[0]) or die "$_[0]: $!";
    syswrite($fh, $_[1]) == length($_[1]) or die "$_[0]: $!";
}
sub put { unlink("$_[0].tmp"); add("$_[0].tmp", $_[1]); rename("$_[0].tmp", $_[0]) or die "$_[0]: $!"; }
sub js {
    my ($text) = @_;
    $text =~ s/([\\"])/\\$1/g;
    $text =~ s/([\x00-\x1f])/sprintf('\\u%04x', ord($1))/ge;
    return qq("$text");
}
if (@ARGV == 1 && $ARGV[0] eq '--version') {
    add("$home/asked", "one\n");
    my $version = get("$home/version") // '2.1.358 (Claude Code)';
    sleep(20) if $version eq 'mute';
    print "$version\n";
    exit 0;
}
my %flag;
for my $at (0 .. $#ARGV - 1) { $flag{$ARGV[$at]} = $ARGV[$at + 1] if $ARGV[$at] =~ /\A--/; }
my $sid = $flag{'--resume'} // $flag{'--session-id'} // 'none';
my ($name) = grep { $ENV{$_} =~ m{/direct/[^/]+/?\z} } sort keys %ENV;
my $door = defined $name ? $ENV{$name} =~ s{/\z}{}r : '';
sub names { opendir(my $dir, $_[0]) or return (); return sort grep { !/\A\./ } readdir($dir); }
my @found = map { names("$door/$_") } qw(inbox held receipts);
add("$home/state-dirs", "$ENV{AE_HOOKSTATE_DIR}\n") if exists $ENV{AE_HOOKSTATE_DIR};
add("$home/starts", join(',', map { js($_) } $sid, $name // '', $door, "@found", @ARGV) =~ s/.*/[$&]\n/sr);
my $mod = $door ne '' && -f(($flag{'--plugin-dir'} // '') . '/hooks/register.js');
my $key = Cwd::getcwd() =~ s/[^A-Za-z0-9]/-/gr;
my $generation = 0;
my @waiting;
sub row {
    my ($id, $row) = @_;
    my @now = gmtime;
    my $at = sprintf('%04d-%02d-%02dT%02d:%02d:%02d.000Z', $now[5] + 1900, $now[4] + 1, @now[3, 2, 1, 0]);
    mkdir($_) for "$home/projects", "$home/projects/$key";
    add("$home/projects/$key/$id.jsonl", qq({"timestamp":"$at","sessionId":"$id",$row}\n));
}
my ($own) = (get(($flag{'--plugin-dir'} // '') . '/.claude-plugin/plugin.json') // '') =~ /"name"\s*:\s*"([^"]+)"/;
$own //= 'ae';
my $plugin = qq("origin":{"kind":"plugin","name":"$own"});
sub human { return $_[0] =~ s/"kind":"plugin","name":"[^"]*"/"kind":"human"/r; }
sub framed { return js("The $own plugin sent a message:\n$_[0]\n\nThis is how Claude Code surfaces a prompt a plugin submits between turns. Address the message above."); }
sub idle { return qq("type":"user",$plugin,"promptSource":"system","pluginPrompt":{"name":"$own","text":) . js($_[0]) . qq(},"message":{"role":"user","content":) . framed($_[0]) . '}'; }
sub busy { return qq("type":"attachment","attachment":{"type":"queued_command","prompt":) . js($_[0]) . qq(,"commandMode":"prompt",$plugin}); }
sub removed { return qq("type":"queue-operation","operation":"remove","reason":"$_[1]","content":) . js($_[0]); }
my ($domain, $born);
if ($^O eq 'linux') {
    ($domain, $born) = ('linux::' . readlink("/proc/$$/ns/pid"), (split(/ /, get("/proc/$$/stat") =~ s/^.*\) //r))[19]);
} else {
    local @ENV{qw(TZ LC_ALL)} = ('UTC0', 'C');
    ($domain, $born) = ('darwin', `/bin/ps -p $$ -o lstart=` =~ s/\A\s+|\s+\z//gr);
}
sub ready {
    $generation += 1;
    mkdir("$home/sessions");
    put("$home/sessions/$$.json", qq({"pid":$$,"sessionId":"$sid","cwd":) . js(Cwd::getcwd()) . qq(,"procStart":"$born","kind":"interactive","pidDomain":"$domain"}\n));
    put("$door/ready", qq({"pid":$$,"session":"$sid","version":"2.1.358","generation":$generation}\n)) if $mod;
}
sub change { $sid = $_[0]; ready(); }
sub other { return sprintf('0a2c7540-%04x-4000-8000-%012x', $$ & 0xffff, Time::HiRes::time() * 1000); }
# Everything that looks like the message and is none of the two rows of its own conversation.
sub tricks {
    my ($text) = @_;
    row($sid, removed($text, 'interrupted'));
    row($sid, qq("type":"user","message":{"role":"user","content":[{"type":"tool_result","content":) . js('{' . idle($text) . '}') . '}]}');
    row($sid, qq("type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":) . js($text) . '}]}');
    row($sid, idle("$text "));
    row($sid, busy($text) =~ s/queued_command/queued_prompt/r);
    row($sid, idle($text) =~ s/"text":/"head":/r);
    row($sid, human(idle($text)));
    row($sid, human(busy($text)));
    row(other(), idle($text));
}
sub enters {
    my ($id, $text) = @_;
    Time::HiRes::sleep(0.05);
    if ($text =~ /BUSY/) { row($sid, removed($text, 'absorbed_mid_turn')); row($sid, busy($text)); }
    else { row($sid, idle($text)); }
    put("$door/receipts/$id", "ok\n");
}
sub drops {
    my ($id, $text) = @_;
    row($sid, removed($text, 'interrupted'));
    put("$door/receipts/$id", "drop the prompt was removed from the queue before it ran\n");
}
sub tick {
    my $say = get("$home/say");
    if (defined $say) {
        print "\e[H\e[2J", get("$home/frame") if $say eq 'show';
        change(other()) if $say eq 'clear';
        row($sid, idle('foreign words') =~ s/\b\Q$own\E\b/other/gr) if $say eq 'foreign';
        print "\e[H\e[2J", get("$home/screen") if $say eq 'screen';
        draw('') if $say eq 'idle';
        my @held = splice(@waiting);
        for my $one (@held) {
            if ($say eq 'drop') { drops(@$one); }
            elsif ($say eq 'enter') { enters(@$one); }
            else { push(@waiting, $one); }
        }
        unlink("$home/say");
        unlink("$home/say");
    }
    return if -e "$home/hold";
    for my $file (grep { /\.msg\z/ } names("$door/inbox")) {
        rename("$door/inbox/$file", "$door/held/$file") or next;
        my $id = $file =~ s/\.msg\z//r;
        my ($head, $text) = split(/\n/, get("$door/held/$file"), 2);
        add("$home/claims", '[' . join(',', js($id), js($head), js($text)) . "]\n");
        my $was = $sid;
        if (-e "$home/grace") {
            Time::HiRes::sleep(0.65);
            draw('') if $text =~ /DROPS/;
        }
        if ($text =~ /LATE/) {
            $sid = other();
            put("$door/receipts/$id", "stale\n");
            Time::HiRes::sleep(0.8);
            ready();
            next;
        }
        change(other()) if $text =~ /CLEARS|ROUND/;
        change($was) if $text =~ /ROUND/;
        my ($launch) = $door =~ /\.([^.\/]+)\z/;
        my $own = $head =~ /"launch":"\Q$launch\E"/ && $head =~ /"conversation":"\Q$sid\E"/ && $head =~ /"generation":$generation\b/;
        if (!$own) { put("$door/receipts/$id", "stale\n"); }
        elsif ($text =~ /DROPS/) { drops($id, $text); }
        elsif ($text =~ /WAITS/) { push(@waiting, [$id, $text]); }
        elsif ($text =~ /TRICKS/) { tricks($text); put("$door/receipts/$id", "ok\n"); }
        elsif ($text =~ /GARBLED/) { put("$door/receipts/$id", "sent\n" x 400_000); }
        else { enters($id, $text); }
    }
}
exit 0 if !-t STDIN;
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw'); binmode(STDOUT, ':raw'); $| = 1;
mkdir("$door/$_") for $mod ? qw(inbox held receipts) : ();
ready();
sub draw {
    my ($box) = @_;
    $box =~ s/[\r\n]+/ /g;
    my $border = "\xe2\x94\x80" x (`stty size` =~ /(\d+)\s*\z/ ? $1 : 80);
    print "\e[H\e[2J\xe2\x9c\xbb Crunched for 1s \xc2\xb7 done 4:01 PM\r\n$border\r\n\e[1m\xe2\x9d\xaf\e[0m\xc2\xa0$box\r\n$border\r\n  \xe2\x8f\xb5\xe2\x8f\xb5 bypass permissions on (shift+tab to cycle)\r\n";
}
print "\e[?2004h";
draw('');
my ($box, $pasting, $next) = ('', 0, 0);
while (1) {
    if ($mod && Time::HiRes::time() >= $next) { tick(); $next = Time::HiRes::time() + 0.1; }
    my $in = '';
    vec($in, fileno(STDIN), 1) = 1;
    next unless select($in, undef, undef, 0.05) > 0;
    sysread(STDIN, my $byte, 1) or last;
    add("$home/bytes", $byte);
    $box .= $byte;
    if ($box =~ s/\e\[200~\z//) { $pasting = 1; }
    elsif ($box =~ s/\e\[201~\z//) { $pasting = 0; draw($box); }
    elsif ($pasting) { $box =~ s/\r\z/\n/; }
    elsif ($box =~ s/[\r\n]\z//) {
        add("$home/turns", js($box) . "\n");
        if ($box =~ m{\A/clear}) { change(other()); }
        else { row($sid, qq("type":"user","origin":{"kind":"human"},"promptSource":"typed","message":{"role":"user","content":) . js($box) . '}'); }
        $box = '';
        draw('');
    }
    elsif ($box =~ /\e(?:\[[0-9]*)?\z/ && select(my $more = $in, undef, undef, 0.05) > 0) { next; }
    elsif ($box =~ /\e\z/) { $box = ''; draw(''); }
    else { draw($box); }
}
"#;

/// What a command answered.
#[derive(Debug)]
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Said {
    fn of(output: std::io::Result<std::process::Output>) -> Self {
        let output = output.unwrap_or_else(|why| panic!("the command runs: {why}"));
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

    /// The id of the request that an `ask` or a `review` printed.
    #[track_caller]
    fn id(&self) -> String {
        let id = self.out.lines().next().unwrap_or_default().trim();
        assert!(ae::tracked::is_request_id(id), "an id: {self:?}");
        id.to_owned()
    }
}

/// A session with a Claude lead and a spawned Claude worker. Each has an account folder of its own.
struct Bench {
    rig: Rig,
    session: &'static str,
    home: PathBuf,
}

impl Bench {
    fn new(session: &'static str) -> Self {
        Self::with_peer(session, "cl-work --model fable")
    }

    fn with_peer(session: &'static str, profile: &str) -> Self {
        let rig = Rig::new(session, &["claude", "codex"], None);
        let home = rig.scratch.join(".claude-work");
        let tools = rig.scratch.join("tools");
        for dir in [&home, &tools] {
            assert!(fs::create_dir_all(dir).is_ok(), "SETUP: {}", dir.display());
        }
        // macOS names a script after its interpreter, so each stub gets one with its own name.
        for tool in ["claude", "codex"] {
            let native = tools.join(tool);
            assert!(fs::copy("/usr/bin/perl", &native).is_ok(), "SETUP: {tool}");
            crate::warm::perl(&native);
            let file = rig.bin.join(tool);
            let body = match tool {
                "claude" => CLAUDE.to_owned(),
                _ => fs::read_to_string(&file).unwrap_or_default(),
            };
            let body = body.replacen("/usr/bin/perl", &native.display().to_string(), 1);
            assert!(fs::write(&file, body).is_ok(), "SETUP: the stub {tool}");
            let mode = fs::Permissions::from_mode(0o755);
            assert!(fs::set_permissions(&file, mode).is_ok(), "SETUP: {tool}");
            crate::warm::script(&file);
        }
        let bin = rig.bin.display();
        let config = format!(
            "[clients]\nclaude = {bin}/claude\ncodex = {bin}/codex\n\
             cl-work = {bin}/claude config_home=$HOME/.claude-work\n\n\
             [profiles]\nleadp = \"claude --model fable\"\npeerp = \"{profile}\"\n\
             cxp = \"codex -m sol\"\n\n\
             [features]\ndirect = on\n\n[roster]\nlead = leadp\n\n\
             [workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\n\
             auto_upgrade = off\nauto_reseat = off\n"
        );
        assert!(fs::write(&rig.config, config).is_ok(), "SETUP: the config");
        let bench = Self { rig, session, home };
        bench.start(session);
        let words = [PEER, "--using", "peerp", "--", "first task"];
        let spawn = helper(&bench.rig.dir(session).join("spawn"));
        let spawned = Said::of(bench.outside(spawn, &words).output());
        assert_eq!(spawned.code, Some(0), "SETUP: the worker: {spawned:?}");
        let first = bench.turns();
        assert!(
            first.len() == 1 && first[0].ends_with("\nfirst task"),
            "the first text of a conversation is typed: {first:?}"
        );
        bench
    }

    /// Start `session`, or resume it after a stop. The panes take the place of the config, and so the
    /// switch, from the environment of the command that starts the server.
    #[track_caller]
    fn start(&self, session: &str) {
        let (sock, words) = (self.rig.sock.display().to_string(), ["--local", session]);
        let launch = self.rig.launch_command_with_server("socket", &sock, &words);
        let said = Said::of(self.outside(launch, &[]).output());
        assert_eq!(said.code, Some(0), "the session starts: {said:?}");
    }

    #[track_caller]
    fn stop(&self) {
        let said = Said::of(self.outside(ae(), &["stop", self.session]).output());
        assert_eq!(said.code, Some(0), "the session stops: {said:?}");
    }

    /// The client of the worker ends, and ae starts it again in the same conversation.
    #[track_caller]
    fn relaunch(&self) {
        let peer = self.pane(self.session, PEER);
        let respawn = ["respawn-pane", "-k", "-t", &peer, "exec /bin/sh"];
        assert!(self.rig.tmux(&respawn).0, "SETUP: the client ends");
        let deadline = Instant::now() + Duration::from_secs(20);
        pane_command(|args| self.rig.tmux(args), &peer, deadline, is_shell);
        let session = format!("@{}", self.session);
        let said = Said::of(self.outside(ae(), &[&session, "relaunch", PEER]).output());
        assert_eq!(said.code, Some(0), "the worker is back: {said:?}");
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

    /// A helper of `session`, from the pane of its seat `agent`.
    fn helper_in(&self, session: &str, verb: &str, words: &[&str], agent: &str) -> Runner {
        let verb = self.rig.dir(session).join(verb);
        let mut command = self.outside(helper(&verb), words);
        command
            .env("TMUX", format!("{},1,0", self.rig.sock.display()))
            .env("TMUX_PANE", self.pane(session, agent));
        command
    }

    fn run(&self, verb: &str, words: &[&str], agent: &str) -> Said {
        Said::of(self.helper_in(self.session, verb, words, agent).output())
    }

    /// The lead sends `text` to the worker.
    fn send(&self, text: &str) -> Said {
        self.run("send", &[PEER, text], "lead")
    }

    /// The lead starts to hand `text` to the worker, and the message is in the folder `at`.
    #[track_caller]
    fn begin(&self, verb: &str, text: &str, at: &str) -> (OwnedChild, String) {
        let before = self.files(at);
        let mut command = self.helper_in(self.session, verb, &[PEER, text], "lead");
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|why| panic!("SETUP: {verb} starts: {why}"));
        let fresh = || self.files(at).into_iter().find(|id| !before.contains(id));
        self.until(&format!("a message in {at}"), || fresh().is_some());
        (child, fresh().unwrap_or_default())
    }

    /// The same, and the sender is killed while it waits. Only the journal knows the message now.
    #[track_caller]
    fn abandon(&self, text: &str, at: &str) -> String {
        let (sender, id) = self.begin("send", text, at);
        drop(sender);
        id
    }

    /// THE WORKING WAY: a message reaches the worker through the folder, and no key is typed.
    #[track_caller]
    fn through(&self, text: &str) -> String {
        let (bytes, claims) = (self.log("bytes"), self.claims().len());
        self.send(text).outcome("sent");
        assert_eq!(self.log("bytes"), bytes, "no key for {text}");
        let mut fresh = self.claims().split_off(claims);
        assert_eq!(fresh.len(), 1, "one message in the folder for {text}");
        fresh.remove(0).0
    }

    /// The lead sends `text`, and it is typed once, as without the switch.
    #[track_caller]
    fn typed(&self, text: &str) {
        let (turns, claims) = (self.turns().len(), self.claims().len());
        self.send(text).outcome("sent");
        let turns = self.turns().split_off(turns);
        assert_eq!(turns, [format!("⟦ae:msg from lead⟧\n{text}")], "typed once");
        assert_eq!(self.claims().len(), claims, "not in the folder: {text}");
    }

    #[track_caller]
    fn until(&self, what: &str, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(40);
        while !ready() {
            assert!(Instant::now() < deadline, "{what}: {}", self.log("turns"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn pane(&self, session: &str, agent: &str) -> String {
        let panes = self.rig.panes(session);
        let found = panes.iter().find(|(_, _, name)| name == agent);
        found.map_or_else(|| panic!("{agent}: {panes:?}"), |(pane, _, _)| pane.clone())
    }

    /// The folder that the last start of the client of `slot` got in its environment.
    fn door(&self, slot: &str) -> PathBuf {
        let starts = self.starts(slot);
        let door = starts.last().map(|start| PathBuf::from(&start[2]));
        let door = door.unwrap_or_else(|| panic!("SETUP: a start of {slot}"));
        let name = door.file_name().and_then(|name| name.to_str());
        let uuid = name.and_then(|name| name.strip_prefix(&format!("{slot}.")));
        let session = Path::new(self.session).join("direct");
        assert!(
            uuid.is_some_and(|uuid| uuid.len() == 36 && uuid.split('-').count() == 5)
                && door.parent().is_some_and(|at| at.ends_with(&session)),
            "a folder for this start of {slot}: {}",
            door.display()
        );
        door
    }

    /// The id of each message in one folder of the worker, in the order of the names.
    fn files(&self, at: &str) -> Vec<String> {
        let files = list(&self.door(SLOT).join(at));
        let names = files.iter().filter_map(|file| file.file_name()?.to_str());
        let ids = names.filter_map(|name| name.strip_suffix(".msg"));
        let ids: BTreeSet<String> = ids.map(str::to_owned).collect();
        ids.into_iter().collect()
    }

    /// A log of the fake client in the account of the worker.
    fn log(&self, name: &str) -> String {
        let text = fs::read(self.home.join(name)).unwrap_or_default();
        String::from_utf8_lossy(&text).into_owned()
    }

    /// Every turn that somebody typed for the worker.
    fn turns(&self) -> Vec<String> {
        let text = |row: Value| row.as_str().map(str::to_owned);
        rows(&self.log("turns"))
            .into_iter()
            .filter_map(text)
            .collect()
    }

    /// The id and the text of each message that the mod claimed.
    fn claims(&self) -> Vec<(String, String)> {
        let text = |row: &Value, at: usize| match row {
            Value::Arr(cells) => cells[at].as_str().unwrap_or_default().to_owned(),
            _ => panic!("SETUP: a claim: {row:?}"),
        };
        let claims = rows(&self.log("claims"));
        claims
            .iter()
            .map(|row| (text(row, 0), text(row, 2)))
            .collect()
    }

    /// The arguments of each start of the client of `slot`. The first four fields are of the fake: the
    /// conversation, the name of the variable, its folder, and the files that it found there.
    fn starts(&self, slot: &str) -> Vec<Vec<String>> {
        let lead = self.rig.scratch.join(".claude");
        let home = if slot == SLOT { &self.home } else { &lead };
        let log = fs::read_to_string(home.join("starts")).unwrap_or_default();
        let text = |cell: &Value| cell.as_str().unwrap_or_default().to_owned();
        let cells = |row: Value| -> Vec<String> {
            match row {
                Value::Arr(cells) => cells.iter().map(text).collect(),
                _ => panic!("SETUP: a start: {row:?}"),
            }
        };
        rows(&log).into_iter().map(cells).collect()
    }

    fn last_start(&self) -> Vec<String> {
        let last = self.starts(SLOT).pop();
        last.unwrap_or_else(|| panic!("SETUP: a start of the worker"))
    }

    /// The text of each message from a plugin in any conversation of the worker, in order.
    fn landed(&self) -> Vec<String> {
        let mut all = Vec::new();
        for file in list(&self.home.join("projects"))
            .iter()
            .flat_map(|key| list(key))
        {
            for row in rows(&fs::read_to_string(file).unwrap_or_default()) {
                let idle = row.get("pluginPrompt").and_then(|own| own.get_str("text"));
                let busy = row.get("attachment").and_then(|own| own.get_str("prompt"));
                all.extend(idle.or(busy).map(str::to_owned));
            }
        }
        all
    }

    /// Steer the fake client.
    fn mark(&self, name: &str, text: &str) {
        let done = fs::write(self.home.join(name), text);
        assert!(done.is_ok(), "SETUP: {name} = {text}");
    }

    /// The mod reads its inbox again, and it answered `id`.
    #[track_caller]
    fn release(&self, id: &str) {
        let gone = fs::remove_file(self.home.join("hold"));
        assert!(gone.is_ok(), "SETUP: the mod goes on");
        let receipt = self.door(SLOT).join("receipts").join(id);
        self.until("a receipt", || receipt.exists());
    }

    /// Tell the client what happens to the messages in its queue, and wait until it did.
    #[track_caller]
    fn say(&self, word: &str) {
        self.mark("say", word);
        let file = self.home.join("say");
        self.until(&format!("the client did: {word}"), || !file.exists());
    }

    /// Change one line of the config.
    fn switch(&self, from: &str, to: &str) {
        let config = fs::read_to_string(&self.rig.config).unwrap_or_default();
        let next = config.replace(from, to);
        assert_ne!(next, config, "SETUP: the config had {from}");
        assert!(fs::write(&self.rig.config, next).is_ok(), "SETUP: {to}");
    }

    /// What ae says in the journal of `session` about the end of the message or request `id`.
    fn endings(&self, session: &str, id: &str) -> Vec<String> {
        let file = self.rig.dir(session).join("events.jsonl");
        let journal = fs::read_to_string(file).unwrap_or_default();
        let own = |row: &&str| row.contains(CLEANUP) && row.contains(id);
        journal.lines().filter(own).map(str::to_owned).collect()
    }

    /// The sender `lead` in `session` hears one time that `id` ended with `word`.
    #[track_caller]
    fn ended(&self, session: &str, id: &str, word: &str) {
        let rows = self.endings(session, id);
        let other = if word == "uncertain" {
            "not delivered"
        } else {
            "uncertain"
        };
        assert!(
            rows.len() == 1
                && rows[0].contains(word)
                && !rows[0].contains(other)
                && rows[0].contains("\"target\":\"lead\""),
            "one row for the sender says {word} of {id}: {rows:?}"
        );
    }

    /// Whether the request `id` of the lead of `session` is open, and all that ae shows of it.
    fn request(&self, session: &str, id: &str) -> (bool, String) {
        let ask = |words: &[&str]| {
            let mut command = self.helper_in(session, "requests", words, "lead");
            Said::of(command.output()).text()
        };
        let pending = |line: &str| line.contains(id) && line.starts_with("pending");
        let open = ask(&["mine"]).lines().any(pending);
        (open, ask(&["--show", id]).to_lowercase().replace('-', " "))
    }
}

fn list(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

/// Each line of `log` as JSON.
fn rows(log: &str) -> Vec<Value> {
    let read = |line: &str| parse(line).unwrap_or_else(|why| panic!("SETUP: {why:?} {line}"));
    log.lines().map(read).collect()
}

/// The text without its last line, which is a line of ae that names the message `id`.
#[track_caller]
fn unsigned<'a>(id: &str, text: &'a str) -> &'a str {
    let (words, line) = text.rsplit_once('\n').unwrap_or_default();
    assert!(
        line.starts_with("⟦ae:") && line.ends_with('⟧') && line.contains(id),
        "the last line names {id}: {text}"
    );
    words
}

/// The real watchdog of the session of a [`Bench`]. It runs one cycle for each signal of the test.
struct Watch {
    meta: PathBuf,
    child: Option<OwnedChild>,
    stepper: Option<Stepper>,
}

impl Watch {
    fn start(bench: &Bench) -> Self {
        let dir = bench.rig.dir(bench.session);
        let log = bench.rig.scratch.join("watchdog.log");
        let log = || {
            let mut file = fs::OpenOptions::new();
            let file = file.create(true).append(true).open(&log);
            file.unwrap_or_else(|why| panic!("SETUP: the log of the watchdog: {why}"))
        };
        let child = bench
            .outside(ae(), &[ae::cli::WATCHDOG_RUN])
            .arg(&dir)
            .args(["--interval", "1", "--step-channel", bench.session])
            .args(["--stale-secs", "999999", "--idle-nudge-secs", "0"])
            .args(["--tg-supervise-secs", "0"])
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &bench.rig.sock)
            .stdout(log())
            .stderr(log())
            .spawn()
            .unwrap_or_else(|why| panic!("SETUP: the watchdog: {why}"));
        let mut stepper = Stepper::new(&bench.rig.sock, bench.session);
        stepper.ready();
        Self {
            meta: dir.join("meta"),
            child: Some(child),
            stepper: Some(stepper),
        }
    }

    fn cycles(&mut self, count: u64) {
        if let Some(stepper) = self.stepper.as_mut() {
            stepper.steps(count);
        }
    }
}

impl Drop for Watch {
    /// A watchdog ends at the first cycle that finds no meta. The stepper signals that cycle when it
    /// goes. This runs after a failed assertion too, so nothing here may panic.
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        let saved = fs::read(&self.meta);
        let _ = fs::remove_file(&self.meta);
        drop(self.stepper.take());
        let _ = bounded(child, Duration::from_secs(20));
        if let Ok(saved) = saved {
            let _ = fs::write(&self.meta, saved);
        }
    }
}

/// RED on 15e16f134: the messages are typed.
///
/// Kills: a changed text, a message without its own id, a line of ae between an ask and its reply
/// command, a row of a busy turn that proves nothing, one name for two messages, and a board that
/// shows the words of an agent or of another tool as words of the owner.
#[test]
fn an_agent_message_reaches_a_claude_seat_without_a_key() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorsend");
    let before = bench.log("bytes");
    bench.send(BODY).outcome("sent");
    let asked = bench.run("ask", &[PEER, "BUSY: a question"], "lead").id();
    bench.run("review", &[PEER, "a review"], "lead").id();
    let owed = bench.run("ask", &["lead", "a question back"], PEER).id();
    bench
        .run("reply", &[&owed, "an answer"], "lead")
        .outcome("sent");
    assert_eq!(bench.log("bytes"), before, "no key reached the pane");

    let claims = bench.claims();
    let ids: BTreeSet<&String> = claims.iter().map(|(id, _)| id).collect();
    let ordered: Vec<&String> = claims.iter().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 4, "{claims:?}");
    assert_eq!(
        ids.into_iter().collect::<Vec<_>>(),
        ordered,
        "names in order"
    );
    let texts: Vec<&str> = claims.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(bench.landed(), texts, "each arrives once and in order");
    let words = ["", asked.as_str(), "a review", "an answer"];
    for ((id, text), words) in claims.iter().zip(words) {
        let safe = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        assert!(
            id.len() <= 128 && id.chars().all(safe),
            "a plain name: {id}"
        );
        assert!(unsigned(id, text).contains(words), "{text}");
    }
    let first = unsigned(&claims[0].0, &claims[0].1);
    assert_eq!(first, format!("⟦ae:msg from lead⟧\n{BODY}"));
    let ask = unsigned(&claims[1].0, &claims[1].1);
    let command = ask.lines().last().unwrap_or_default();
    assert!(
        command.contains("reply --as ") && command.contains(&asked),
        "{ask}"
    );
    assert!(
        bench.request(bench.session, &asked).0,
        "the request is open"
    );

    let pane = bench.pane(bench.session, PEER);
    for keys in [["-l", "words of the owner"], ["--", "Enter"]] {
        let typed = bench
            .rig
            .tmux(&["send-keys", "-t", &pane, keys[0], keys[1]]);
        assert!(typed.0, "SETUP: a person types");
    }
    bench.until("the turn of the person", || {
        bench
            .turns()
            .last()
            .is_some_and(|turn| turn == "words of the owner")
    });
    bench.mark("say", "foreign");
    bench.until("a row of another tool", || !bench.home.join("say").exists());
    let board = Said::of(bench.outside(ae(), &["board", bench.session]).output());
    assert!(board.out.contains("words of the owner"), "{board:?}");
    for words in ["line one", "a question", "a review", "an answer", "foreign"] {
        assert!(
            !board.out.contains(words),
            "no words of the owner: {board:?}"
        );
    }
}

/// RED on 15e16f134: no version gets a `--plugin-dir`.
///
/// Kills: a changed argv or changed keys without the switch, a floor that compares text, one that
/// reads the version of an earlier start, a second question for the same start, a start without an
/// answer that gets the mod, and a mod folder that somebody changed.
#[test]
fn only_the_switch_a_proved_version_and_the_own_files_load_the_mod() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorversion");
    bench.switch("direct = on", "direct = off");
    let asked = || bench.log("asked").lines().count();
    let known = asked();
    bench.relaunch();
    assert_eq!(asked(), known, "without the switch ae asks for no version");
    let plain = bench.last_start();
    let args = [
        "--model",
        "fable",
        "--resume",
        &plain[0],
        "--append-system-prompt",
    ];
    assert_eq!(plain[1..4], ["", "", ""], "no variable and no folder");
    assert_eq!(
        (&plain[4..9], plain.len()),
        (&args.map(str::to_owned)[..], 10)
    );
    let known = bench.log("bytes").len();
    bench.typed("one\ntwo");
    let keys = "\u{1b}[200~⟦ae:msg from lead⟧\rone\rtwo\u{1b}[201~\r";
    assert_eq!(&bench.log("bytes")[known..], keys, "the keys of today");

    bench.switch("direct = off", "direct = on");
    let mut plugin = PathBuf::new();
    let mut doors = BTreeSet::new();
    for (version, loads) in [
        ("2.1.332 (Claude Code)", false),
        ("11.0.0 (Claude Code)", true),
        ("mute", false),
        ("2.2.0 (Claude Code)", true),
        ("Claude Code", false),
        ("2.1.333 (Claude Code)", true),
    ] {
        bench.mark("version", version);
        let known = asked();
        bench.relaunch();
        let mut start = bench.last_start();
        let at = start.iter().position(|word| word == "--plugin-dir");
        assert_eq!(at.is_some(), loads, "{version}: {start:?}");
        if let Some(at) = at {
            plugin = PathBuf::from(&start[at + 1]);
            drop(start.drain(at..at + 2));
            assert!(doors.insert(bench.door(SLOT)), "a folder for each start");
            start[1..3].fill(String::new());
            bench.through(version);
        } else {
            bench.typed(version);
        }
        assert_eq!(start, plain, "{version}: all else is as without the switch");
        assert_eq!(asked(), known + 1, "{version}: one question for this start");
    }
    bench.switch("direct = on", "direct = off");
    bench.typed("the switch is off, and the mod still runs");
    bench.switch("direct = off", "direct = on");
    bench.through("on again");
    bench.switch("watchdog = false", "watchdog = false\nversion_probe = on");
    let known = asked();
    bench.relaunch();
    assert_eq!(
        asked(),
        known + 1,
        "the probe and the floor share one question"
    );
    bench.through("with the probe");

    let script = plugin.join("hooks/register.js");
    let own = fs::read(&script).unwrap_or_default();
    let mode = fs::Permissions::from_mode(0o644);
    let open = fs::set_permissions(&script, mode);
    let changed = open.and_then(|()| fs::write(&script, [&own[..], b"\n// mine\n"].concat()));
    assert!(
        changed.is_ok(),
        "SETUP: somebody changes the mod: {changed:?}"
    );
    bench.relaunch();
    assert_eq!(bench.last_start(), plain, "a changed mod is not loaded");
    bench.typed("without the mod");
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// Kills: a `ready` that only has to exist, one of a process or a conversation that is gone, a read
/// without a limit, and a message in the folder that nobody will take.
#[test]
fn a_ready_that_does_not_fit_the_seat_means_typing() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorready");
    bench.through("the working way");
    let file = bench.door(SLOT).join("ready");
    let good = fs::read_to_string(&file).unwrap_or_default();
    let pid = parse(good.trim())
        .ok()
        .and_then(|ready| ready.get("pid").cloned());
    let pid = pid
        .unwrap_or_else(|| panic!("SETUP: a pid: {good}"))
        .render();
    let lead = fs::read_to_string(bench.door("main").join("ready")).unwrap_or_default();
    let lead = parse(lead.trim())
        .ok()
        .and_then(|ready| ready.get("pid").cloned());
    let lead = lead.unwrap_or_else(|| panic!("SETUP: the lead has the mod too"));
    let with = |other: &str| {
        let next = good.replace(&format!("\"pid\":{pid},"), &format!("\"pid\":{other},"));
        assert_ne!(next, good, "SETUP: another pid");
        next
    };
    let other = good.replace(
        &bench.last_start()[0],
        "0a2c7540-0000-4000-8000-000000000001",
    );
    let copy = bench.rig.scratch.join("ready.copy");
    assert!(fs::write(&copy, &good).is_ok(), "SETUP: a copy");
    for (what, text) in [
        ("the pid of nobody", with("99999999")),
        ("the pid of a test", with(&std::process::id().to_string())),
        ("the pid of the lead, a live Claude", with(&lead.render())),
        ("another conversation", other),
        ("half an object", good[..good.len() / 2].to_owned()),
        ("no object", "[]\n".to_owned()),
        (
            "a huge file",
            format!("{}{}", good.trim(), " ".repeat(8 << 20)),
        ),
        ("a link", String::new()),
        ("no file", String::new()),
    ] {
        assert!(fs::remove_file(&file).is_ok(), "SETUP: {what}");
        let done = match what {
            "no file" => Ok(()),
            "a link" => std::os::unix::fs::symlink(&copy, &file),
            _ => fs::write(&file, text),
        };
        assert!(done.is_ok(), "SETUP: {what}");
        bench.typed(what);
        assert!(bench.files("inbox").is_empty(), "{what}: nothing waits");
    }
    assert!(fs::write(&file, &good).is_ok(), "SETUP: the good one");
    bench.through("the working way again");
}

/// RED on 15e16f134: the second message for the lead is typed.
///
/// Kills: a first text of a conversation, an interrupt, a nudge or the words of a person that wait
/// in the folder.
#[test]
fn everything_that_is_no_message_of_an_agent_stays_typed() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoortyped");
    let lead = |name: &str| {
        let file = bench.rig.scratch.join(".claude").join(name);
        rows(&fs::read_to_string(file).unwrap_or_default()).len()
    };
    for (words, typed, claimed) in [("the first text", 1, 0), ("the second", 1, 1)] {
        bench.run("send", &["lead", words], PEER).outcome("sent");
        assert_eq!((lead("turns"), lead("claims")), (typed, claimed), "{words}");
    }
    bench.through("the working way");
    let mut nudge = bench.helper_in(bench.session, "send", &[PEER, "a nudge"], "lead");
    let mut person = helper(&bench.rig.dir(bench.session).join("send"));
    person = bench.outside(person, &[PEER, "from a person"]);
    let mut stop = bench.helper_in(bench.session, "interrupt", &[PEER, "stop that"], "lead");
    nudge.env("_AE_EVENT_ACTION", "nudge");
    for (command, words) in [
        (&mut nudge, "a nudge"),
        (&mut person, "from a person"),
        (&mut stop, "stop that"),
    ] {
        let before = bench.turns().len();
        let said = Said::of(command.output());
        assert_eq!(said.code, Some(0), "{words}: {said:?}");
        let turns = bench.turns().split_off(before);
        assert!(
            turns.len() == 1 && turns[0].ends_with(words),
            "{words}: {turns:?}"
        );
    }
    assert_eq!(bench.claims().len(), 1, "only the message of the agent");
}

// busyqueue154. The mod controls the claim and the transcript independently of
// the measured turn on the screen. WAITS keeps the text out of the transcript.
const SPIN: &str = include_str!("../fixtures/harness-state/claude-busy-167x40.txt");
const WITH_INPUT: &str = include_str!("../fixtures/claude-composer/claude-queued-busy-2.1.330.esc");
const PERMISSION: &str = include_str!("../fixtures/dialoganswer-false-stuck/permission.txt");
const MIC: &str = include_str!("../fixtures/harness-state/claude-voice-warming-2.1.332-120x40.txt");
const HELD: &str = "peer is busy and has the message; it reads it at its next step unless that turn is interrupted. Do not send it again.";

fn screen(bench: &Bench, frame: &str, witness: &str) {
    let pane = bench.pane(bench.session, PEER);
    let size = ["resize-window", "-t", &pane, "-x", "420", "-y", "80"];
    let resized = bench.rig.tmux(&size);
    assert!(resized.0, "SETUP: {resized:?}");
    bench.mark("screen", &frame.replace('\n', "\r\n"));
    bench.say("screen");
    visible(bench, &pane, witness);
}

fn visible(bench: &Bench, pane: &str, witness: &str) {
    bench.until("the screen is visible", || {
        bench
            .rig
            .tmux(&["capture-pane", "-p", "-t", pane])
            .1
            .contains(witness)
    });
}

fn queued(bench: &Bench, verb: &str, said: &Said) {
    said.outcome("queued");
    let pane = bench.pane(bench.session, PEER);
    assert_eq!(
        said.out,
        format!("{verb} to peer (pane {pane}): {HELD} outcome: queued\n")
    );
}

#[test]
fn busyqueue_two_senders_leave_in_order_before_a_turn_ends() {
    if skip() {
        return;
    }
    let bench = Bench::new("bqsend");
    bench.through("the working way");
    screen(&bench, WITH_INPUT, "esc to interrupt");
    let before = bench.log("bytes");
    let start = Instant::now();
    let (first, one) = bench.begin("send", "WAITS: first", "held");
    let mut second = bench.helper_in(bench.session, "send", &[PEER, "WAITS: second"], "lead");
    let second = second
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|why| panic!("SETUP: {why}"));
    let sent = Said::of(first.wait_with_output());
    let took = start.elapsed();
    let next = Said::of(second.wait_with_output());
    assert!(took <= Duration::from_secs(3), "first: {took:?} {sent:?}");
    queued(&bench, "send", &sent);
    let both = start.elapsed();
    assert!(both <= Duration::from_secs(6), "second: {both:?}");
    queued(&bench, "send", &next);
    let two = bench.claims().pop().unwrap_or_default().0;
    let door = bench.door(SLOT);
    for id in [&one, &two] {
        assert!(!door.join(id).exists(), "no delivery proof yet: {id}");
    }
    let mut watch = Watch::start(&bench);
    watch.cycles(2);
    assert_eq!(bench.landed().len(), 1);
    bench.say("enter");
    watch.cycles(3);
    let claims = bench.claims();
    assert_eq!(claims.len(), 3);
    assert_eq!([&claims[1].0, &claims[2].0], [&one, &two]);
    assert_eq!(
        bench.landed(),
        claims.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
    );
    assert!(
        door.join(one).is_file() && door.join(two).is_file(),
        "both settled"
    );
    assert!(bench.endings(bench.session, "").is_empty());
    assert_eq!(bench.log("bytes"), before);
}

#[test]
fn busyqueue_a_reply_keeps_its_receipt_and_a_stop_settles_the_claim() {
    if skip() {
        return;
    }
    let bench = Bench::new("bqreply");
    bench.through("the working way");
    let owed = bench.run("ask", &["lead", "a question back"], PEER).id();
    screen(&bench, SPIN, "Enchanting");
    let start = Instant::now();
    let sent = bench.run("reply", &[&owed, "WAITS: an answer"], "lead");
    queued(&bench, "reply", &sent);
    assert!(start.elapsed() <= Duration::from_secs(3), "{sent:?}");
    let id = bench.claims().pop().unwrap_or_default().0;
    bench.stop();
    bench.start(bench.session);
    bench.until("the worker is back", || bench.starts(SLOT).len() == 2);
    bench.until("the claim is settled", || {
        !bench.endings(bench.session, &id).is_empty()
    });
    bench.ended(bench.session, &id, "uncertain");
    assert!(!bench.turns().join("\n").contains("WAITS"));
}

#[test]
fn busyqueue_a_late_drop_retires_each_open_request() {
    if skip() {
        return;
    }
    let bench = Bench::new("bqretire");
    bench.through("the working way");
    screen(&bench, SPIN, "Enchanting");
    let before = bench.log("bytes");
    let pairs = ["ask", "review"].map(|verb| {
        let start = Instant::now();
        let (sender, message) = bench.begin(verb, "WAITS: consider this", "held");
        let said = Said::of(sender.wait_with_output());
        let id = said.id();
        assert_eq!(said.code, Some(0), "{said:?}");
        assert_eq!(said.out, format!("{id}\n"));
        assert_eq!(said.err, format!("ae: {verb} {id} queued. {HELD}\n"));
        assert!(start.elapsed() <= Duration::from_secs(3), "{said:?}");
        let (open, shown) = bench.request(bench.session, &id);
        assert!(open && shown.contains("pending"), "{shown}");
        let text = bench.claims().pop().unwrap_or_default().1;
        assert!(text.contains("reply --as ") && text.contains(&id), "{text}");
        (id, message)
    });
    bench.say("drop");
    Watch::start(&bench).cycles(3);
    for (id, message) in pairs {
        bench.ended(bench.session, &message, "not delivered");
        let (open, shown) = bench.request(bench.session, &id);
        assert!(
            !open && shown.contains("retired") && shown.contains("not delivered"),
            "{shown}"
        );
    }
    assert_eq!(bench.log("bytes"), before);
}

#[test]
fn busyqueue_a_delivery_or_a_refusal_during_the_first_second_wins() {
    if skip() {
        return;
    }
    let bench = Bench::new("bqgrace");
    bench.through("the working way");
    screen(&bench, SPIN, "Enchanting");
    bench.mark("grace", "");
    for text in ["BUSY: read before the deadline", "DROPS: removed"] {
        bench.send(text).outcome("sent");
    }
    assert_eq!(bench.landed().len(), 2);
    assert_eq!(bench.turns().len(), 2);
}

fn slow(start: Instant, sender: OwnedChild) {
    let said = Said::of(sender.wait_with_output());
    said.outcome("queued");
    assert!(start.elapsed() >= Duration::from_secs(15), "{said:?}");
    assert!(
        said.out
            .contains("The client may still deliver this message. Do not send it again."),
        "{said:?}"
    );
}

#[test]
fn busyqueue_a_replacement_with_the_same_busy_screen_does_not_inherit_the_claim() {
    if skip() {
        return;
    }
    let bench = Bench::new("bqswap");
    bench.through("the working way");
    screen(&bench, SPIN, "Enchanting");
    let start = Instant::now();
    let (sender, _) = bench.begin("send", "WAITS: before a restart", "held");
    let pane = bench.pane(bench.session, PEER);
    let file = bench.home.join("screen");
    let client = bench.rig.scratch.join("tools/claude");
    let other = [
        "respawn-pane",
        "-k",
        "-t",
        &pane,
        client.to_str().expect("private client"),
        "-e",
        "$|=1; print while <>; sleep 60",
        file.to_str().expect("frame"),
    ];
    assert!(bench.rig.tmux(&other).0, "SETUP: another start");
    visible(&bench, &pane, "Enchanting");
    slow(start, sender);
}

#[test]
fn busyqueue_neither_dictation_nor_a_permission_question_proves_a_running_turn() {
    if skip() {
        return;
    }
    let bench = Bench::new("bqhuman");
    bench.through("the working way");
    let before = bench.log("bytes");
    for (frame, witness) in [(MIC, "keep holding"), (PERMISSION, "proceed?")] {
        screen(&bench, frame, witness);
        let start = Instant::now();
        slow(start, bench.begin("send", "WAITS: a question", "held").0);
    }
    assert_eq!(bench.log("bytes"), before);
}

#[test]
fn busyqueue_one_proof_alone_still_costs_fifteen_seconds() {
    if skip() {
        return;
    }
    let bench = Bench::new("bqslow");
    bench.through("the working way");
    bench.mark("hold", "");
    for at in ["inbox", "held"] {
        screen(&bench, SPIN, "Enchanting");
        let start = Instant::now();
        let (sender, id) = bench.begin("send", "WAITS: no shortcut", at);
        if at == "held" {
            bench.say("idle");
        }
        slow(start, sender);
        if at == "inbox" {
            assert!(fs::remove_file(bench.home.join("hold")).is_ok());
            bench.until("the mod claims the first message", || {
                bench.files("held").contains(&id)
            });
        }
    }
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// Kills: a wait without an end, a message that is typed as well, two messages that change their
/// order, a line that names Codex for a Claude seat, and a watchdog that reports a delivery as a loss.
#[test]
fn messages_that_wait_keep_their_order_and_nobody_types_them() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorwait");
    bench.through("the working way");
    let before = bench.log("bytes");
    bench.mark("hold", "");
    let begun = Instant::now();
    let senders =
        ["the same words", "the same words"].map(|text| bench.begin("send", text, "inbox"));
    let ids = [&senders[0].1, &senders[1].1].map(Clone::clone);
    for (sender, _) in senders {
        let said = Said::of(sender.wait_with_output());
        said.outcome("queued");
        assert!(said.err.is_empty(), "a drawn box: {said:?}");
        assert!(!said.text().contains("Codex"), "{said:?}");
    }
    let took = begun.elapsed();
    assert!(
        took < Duration::from_secs(45),
        "at most 15 s each: {took:?}"
    );
    assert_eq!(bench.files("inbox"), ids, "both wait");
    bench.release(&ids[1]);
    let claims: Vec<String> = bench.claims().into_iter().map(|(id, _)| id).collect();
    assert_eq!(claims[1..], ids, "one claim each and in order");
    assert_eq!(bench.landed().len(), 3, "each arrives once");
    Watch::start(&bench).cycles(3);
    assert_eq!(
        bench.endings(bench.session, ""),
        [""; 0],
        "a delivery needs no word"
    );
    assert_eq!(bench.log("bytes"), before, "nothing is typed");
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// The conversation then holds the text as the note of an Esc, in a tool result, in an answer, with
/// one more character, in two unknown forms, in both right forms but from a person, and in another
/// conversation. The mod says `ok`.
///
/// Kills: `sent` for the receipt alone, for the text or the id anywhere in the file, for a row that
/// no plugin caused, for a row in any conversation, and for a receipt of 2 MB.
#[test]
fn only_the_own_row_in_the_own_conversation_is_a_delivery() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorproof");
    bench.through("the working way");
    let before = bench.log("bytes");
    let senders = ["TRICKS", "GARBLED"].map(|text| bench.begin("send", text, "held").0);
    for sender in senders {
        Said::of(sender.wait_with_output()).outcome("queued");
    }
    assert_eq!(bench.log("bytes"), before, "nothing is typed");
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// Kills: a lost message although its sender still waits, two typed copies, a typed copy with the
/// line for the folder, and a watchdog that reports the same message as lost.
#[test]
fn a_drop_while_the_sender_waits_is_typed_one_time() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoordrop");
    bench.through("the working way");
    for (at, text) in ["DROPS: removed", "ROUND: A to B to A"].iter().enumerate() {
        bench.send(text).outcome("sent");
        assert_eq!(
            bench.claims().len(),
            at + 2,
            "the folder came first: {text}"
        );
        let typed = bench.turns().split_off(at + 1);
        assert_eq!(typed, [format!("⟦ae:msg from lead⟧\n{text}")], "typed once");
    }
    Watch::start(&bench).cycles(3);
    assert_eq!(bench.turns().len(), 3, "the watchdog types nothing");
    for word in ["not delivered", "uncertain"] {
        let rows = bench.endings(bench.session, word);
        assert_eq!(rows, [""; 0], "both messages arrived");
    }
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// The first sender works in another session and has left. The second one is killed while it waits.
///
/// Kills: a late drop that is typed or that nobody hears of, a result in the wrong session, a request
/// that stays open for ever on one of its two sides, and a message that only its living sender knows.
#[test]
fn a_late_end_reaches_the_session_of_the_sender_and_no_pane() {
    if skip() {
        return;
    }
    let (bench, far) = (Bench::new("cdoorlate"), "cdoorfar");
    bench.through("the working way");
    bench.start(far);
    let before = bench.log("bytes");
    let words = ["--cross-session", "@cdoorlate:peer", "WAITS: from afar"];
    let asked = Said::of(bench.helper_in(far, "ask", &words, "lead").output()).id();
    let dropped = bench.files("held").pop().unwrap_or_default();
    let owed = || {
        let inbox = bench.run("requests", &["inbox"], PEER).out;
        let pending = |line: &str| line.starts_with("pending") && line.contains(&asked);
        inbox.lines().any(pending)
    };
    assert!(owed(), "SETUP: the worker has the request in its inbox");
    bench.say("drop");
    bench.mark("hold", "");
    let stale = bench.abandon("the conversation changes first", "inbox");
    bench.say("clear");
    bench.release(&stale);
    Watch::start(&bench).cycles(3);
    bench.ended(far, &dropped, "not delivered");
    bench.ended(bench.session, &stale, "not delivered");
    let (open, shown) = bench.request(far, &asked);
    assert!(!open && shown.contains("not delivered"), "{shown}");
    assert!(!owed(), "the worker owes no answer to a text it never got");
    assert_eq!(bench.log("bytes"), before, "nothing is typed");
    assert_eq!(bench.landed().len(), 1, "nothing else arrived");
}

/// The owner clears the conversation before the mod submits `text`, and nobody types it.
#[track_caller]
fn cleared(session: &'static str, text: &str) {
    let bench = Bench::new(session);
    bench.through("the working way");
    let before = bench.log("bytes");
    let old = bench.last_start().swap_remove(0);
    let said = bench.send(text);
    let word = "not delivered: the conversation changed";
    let told = said.text().contains(word) && !said.out.contains("outcome: sent");
    assert!(told, "{said:?}");
    let ready = bench.door(SLOT).join("ready");
    bench.until("the mod names the new conversation", || {
        fs::read_to_string(&ready).is_ok_and(|ready| !ready.contains(&old))
    });
    assert_eq!(bench.log("bytes"), before, "nothing is typed");
    assert_eq!(bench.landed().len(), 1, "no row in either conversation");
    bench.typed("the first text of the new conversation");
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// Kills: a message for the old conversation that becomes the first words of the new one, and a seat
/// that no message reaches any more.
#[test]
fn a_new_conversation_never_gets_a_message_for_the_old_one() {
    if skip() {
        return;
    }
    cleared("cdoorclear", "CLEARS: for the old conversation");
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// Kills: the `ready` from before a `stale` as the proof that the conversation is still the same. The
/// mod compares for itself, so its receipt can be there first.
#[test]
fn a_stale_receipt_counts_more_than_a_ready_that_is_not_new() {
    if skip() {
        return;
    }
    cleared("cdoorlateready", "LATE: for the old conversation");
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// A hole of 4 TB lies between the first rows and the end of the file. It costs no space, but to read
/// it takes many minutes. So the time limit only ends a send that reads it and measures no good one.
/// Kills: a send that reads the whole conversation.
#[test]
fn a_send_does_not_read_the_whole_conversation() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorlarge");
    bench.through("the working way");
    let before = bench.log("bytes");
    let mut files = list(&bench.home.join("projects"));
    files = files.iter().flat_map(|project| list(project)).collect();
    assert_eq!(files.len(), 1, "SETUP: one conversation");
    let file = fs::OpenOptions::new().append(true).open(&files[0]);
    let grown = file.and_then(|mut file| {
        file.set_len(4 << 40)?;
        file.write_all(b"\n")
    });
    assert!(grown.is_ok(), "SETUP: a large file: {grown:?}");
    for (at, text) in ["one", "BUSY: two"].into_iter().enumerate() {
        let mut command = bench.helper_in(bench.session, "send", &[PEER, text], "lead");
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let sender = command.spawn();
        let sender = sender.unwrap_or_else(|why| panic!("SETUP: a sender: {why}"));
        let ended = bounded(sender, Duration::from_mins(1));
        let ended = ended.unwrap_or_else(|| panic!("{text}: ae reads the whole file"));
        Said::of(Ok(ended)).outcome("sent");
        assert_eq!(bench.claims().len(), at + 2, "through the folder: {text}");
    }
    assert_eq!(bench.log("bytes"), before, "nothing is typed");
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// Kills: a loss that nobody hears of because the worker that sent the message was retired before.
#[test]
fn the_lead_hears_of_the_lost_message_of_a_retired_worker() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorretired");
    bench.through("the working way");
    let spawn = helper(&bench.rig.dir(bench.session).join("spawn"));
    let words = ["kid", "--using", "leadp", "--", "its task"];
    let kid = Said::of(bench.outside(spawn, &words).output());
    assert_eq!(kid.code, Some(0), "SETUP: a second worker: {kid:?}");
    let before = bench.log("bytes");
    let words = [PEER, "WAITS: from a worker"];
    bench.run("send", &words, "kid").outcome("queued");
    let id = bench.files("held").pop().unwrap_or_default();
    let gone = bench.run("retire", &["kid"], "lead");
    assert_eq!(gone.code, Some(0), "SETUP: the worker is retired: {gone:?}");
    bench.say("drop");
    Watch::start(&bench).cycles(3);
    bench.ended(bench.session, &id, "not delivered");
    assert_eq!(bench.log("bytes"), before, "nothing is typed");
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// One request arrived, one was claimed and has no row, and one is untouched. Names that no message
/// of ae has lie beside them.
///
/// Kills: a blind repeat, a loss that ae only guesses, a closed request that can have arrived, a
/// second report at the next resume, and a folder that a new start shares with the old one.
#[test]
fn a_resume_says_one_time_what_became_of_each_message() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorresume");
    bench.through("the working way");
    let arrived = bench.run("ask", &[PEER, "this one arrives"], "lead").id();
    let claimed = bench.begin("ask", "WAITS: claimed", "held");
    bench.mark("hold", "");
    let waiting = bench.begin("ask", "untouched", "inbox");
    let [claimed, waiting] = [claimed, waiting].map(|(sender, id)| {
        let asked = Said::of(sender.wait_with_output()).id();
        (asked, id)
    });
    let old = bench.door(SLOT);
    let long = format!("{}.msg", "x".repeat(200));
    for at in ["inbox", "held", "receipts"] {
        for name in [".msg", "a\nb.msg", "$(x).msg", long.as_str()] {
            assert!(fs::write(old.join(at).join(name), "ok\n").is_ok(), "SETUP");
        }
        let made = fs::create_dir(old.join(at).join("dir.msg"));
        assert!(made.is_ok(), "SETUP");
    }
    // The spawn brief is the only typed turn so far. Each resume owes one reminder
    // of the delivered and uncertain asks, even after the one-time cleanup.
    let mut expected = bench.turns();
    assert_eq!(expected.len(), 1, "{expected:?}");
    let dir = bench.rig.dir(bench.session);
    let dir = dir.display();
    let reminder = format!(
        "⟦ae:ctx⟧\nae: this conversation was resumed. You are agent {PEER} (slot {SLOT}) \
         of session {}, and the helpers in {dir}/ are your own. \
         At this start these requests to you were open: {arrived} from lead, {} from lead. \
         Go on with them: run {dir}/requests inbox to see which are still open, and \
         {dir}/reply --as \"{PEER}\" \"<id>\" \"<your reply>\" to answer each one.",
        bench.session, claimed.0
    );
    for resumes in 2..=3 {
        bench.stop();
        bench.start(bench.session);
        bench.until("the worker is back", || bench.starts(SLOT).len() == resumes);
        bench.ended(bench.session, &waiting.1, "not delivered");
        bench.ended(bench.session, &claimed.1, "uncertain");
        let all = bench.endings(bench.session, "");
        assert_eq!(all.len(), 2, "one time, and nothing else: {all:?}");
        expected.push(reminder.clone());
        assert_eq!(bench.turns(), expected, "one reminder per resume");
    }
    let (open, shown) = bench.request(bench.session, &waiting.0);
    assert!(!open && shown.contains("not delivered"), "{shown}");
    for id in [&arrived, &claimed.0] {
        let (open, shown) = bench.request(bench.session, id);
        assert!(open && !shown.contains("not delivered"), "{id}: {shown}");
    }
    let start = bench.last_start();
    let doors: BTreeSet<String> = bench
        .starts(SLOT)
        .into_iter()
        .map(|mut start| start.swap_remove(2))
        .collect();
    assert_eq!(doors.len(), 3, "each start has its own folder: {doors:?}");
    assert_eq!(start[3], "", "the new client finds no message");
    assert!(fs::remove_file(bench.home.join("hold")).is_ok(), "SETUP");
    bench.through("the working way after a resume");
}

/// Three messages lose their senders, `restart` runs, and the lead hears of two of them.
#[track_caller]
fn settled(session: &'static str, restart: fn(&Bench)) {
    let bench = Bench::new(session);
    bench.through("the working way");
    let late = bench.abandon("WAITS: the row comes late", "held");
    bench.say("enter");
    let claimed = bench.abandon("WAITS: no row comes", "held");
    bench.mark("hold", "");
    let waiting = bench.abandon("untouched", "inbox");
    restart(&bench);
    bench.until("ae reports the end of both", || {
        bench.endings(session, "").len() >= 2
    });
    bench.ended(session, &waiting, "not delivered");
    bench.ended(session, &claimed, "uncertain");
    let rows = bench.endings(session, &late);
    assert_eq!(rows, [""; 0], "a delivery needs no word");
    let typed = bench.turns().join("\n");
    assert!(
        !typed.contains("untouched") && !typed.contains("WAITS"),
        "{typed}"
    );
}

/// RED on 15e16f134: the first message is typed, so the working way fails. A refresh then asks for a
/// checkpoint, which this client never answers. So the test ends it after that ask.
///
/// Kills: a cleanup that only a start of the whole session does.
#[test]
fn a_refresh_settles_the_messages_of_the_old_client() {
    if skip() {
        return;
    }
    settled("cdoorrefresh", |bench| {
        let config = fs::read_to_string(&bench.rig.config).unwrap_or_default();
        let config = format!("{config}\n[prompt]\ninstructions = \"A new rule.\"\n");
        let written = fs::write(&bench.rig.config, config);
        assert!(written.is_ok(), "SETUP: a rule");
        let mut command = bench.outside(ae(), &["refresh", bench.session, PEER]);
        let quiet = command.stdout(Stdio::null()).stderr(Stdio::null());
        let refresh = quiet.spawn();
        assert!(refresh.is_ok(), "SETUP: the refresh runs");
        bench.until("ae asks for a checkpoint", || {
            bench.log("turns").contains("SEATS CHECKPOINT")
        });
        assert_eq!(bench.last_start()[3], "", "the new client finds no message");
    });
}

/// RED on 15e16f134: the first message is typed, so the working way fails.
///
/// Kills: a cleanup that asks the NEW client of the seat which way its messages took.
#[test]
fn a_reseat_to_another_tool_settles_the_messages_of_the_old_client() {
    if skip() {
        return;
    }
    settled("cdoorreseat", |bench| {
        let words = ["reseat", bench.session, PEER, "--using", "cxp"];
        let said = Said::of(bench.outside(ae(), &words).output());
        assert_eq!(said.code, Some(0), "{said:?}");
        let meta = bench.rig.meta(bench.session);
        assert!(meta.contains("agent_bin.spawned.0=codex"), "SETUP: {meta}");
    });
}

/// RED on 15e16f134: ae passes no `--plugin-dir`.
///
/// The real client proves what the file does, in the lane `harness-smoke`. This guard pins what it
/// must never hold, and the check that no lane without that client can run.
///
/// Kills: a mod with the voice of the owner, with a way out of the machine or with a process of its
/// own, a submit before the claim, a wait between the last check and the submit, a check that leaves
/// out the generation (A to B to A), and a file that a running seat can see change.
#[test]
fn the_shipped_mod_is_small_and_only_a_carrier() {
    if skip() {
        return;
    }
    let bench = Bench::new("cdoorfile");
    let start = bench.last_start();
    let at = start.iter().position(|word| word == "--plugin-dir");
    let at = at.unwrap_or_else(|| panic!("the mod is loaded: {start:?}"));
    let root = PathBuf::from(&start[at + 1]);
    let files = [
        ".claude-plugin/plugin.json",
        "hooks/hooks.json",
        "hooks/register.js",
    ];
    let [manifest, hooks, code] = files.map(|name| {
        let file = root.join(name);
        let mode = fs::metadata(&file).map_or(0o777, |found| found.permissions().mode());
        assert_eq!(mode & 0o222, 0, "read-only: {name}");
        fs::read_to_string(&file).unwrap_or_default()
    });
    assert_eq!(list(&root.join("hooks")).len(), 2, "one file with code");
    assert!(parse(manifest.trim()).is_ok_and(|own| own.get_str("name").is_some()));
    assert!(
        parse(hooks.trim()).is_ok() && hooks.contains("./register.js"),
        "{hooks}"
    );
    assert!(code.lines().count() <= 120 && code.lines().all(|line| line.len() <= 160));
    for word in [
        "asUser",
        "fetch",
        "http",
        "WebSocket",
        "mcp",
        "exec",
        ".spawn",
        "process.run",
        "import ",
        "import(",
        "require(",
        "eval(",
        "Function(",
        "fs.remove",
    ] {
        assert!(!code.contains(word), "the mod is only a carrier: {word}");
    }
    for word in [
        "wait: false",
        "launch",
        "conversation",
        "generation",
        &start[1],
    ] {
        assert!(code.contains(word), "{word}");
    }
    let submits: Vec<_> = code.match_indices("$.prompt.submit(").collect();
    assert_eq!(submits.len(), 1, "one place submits");
    let before = &code[..submits[0].0];
    let claim = before
        .lines()
        .any(|line| line.contains(".rename(") && line.contains("held"));
    assert!(claim, "the claim stands before the submit");
    let check = before.rfind("$.session.id()").map(|at| &before[at..]);
    let check = check.unwrap_or_else(|| panic!("a check stands before the submit"));
    let check = check.trim_end().trim_end_matches("await");
    assert!(
        !check.contains("await"),
        "no wait after the last check: {check}"
    );
    // The fake client compares for itself, so only this text holds the shipped file to it.
    assert!(before.contains("JSON.parse("), "it reads the envelope");
    let comment = check.contains("//") || check.contains("/*");
    assert!(
        !comment,
        "no comment between the check and the submit: {check}"
    );
    for word in ["launch", "conversation", "generation"] {
        let compared = check
            .split(['|', '&', '(', ')', '{', ';', '\n'])
            .any(|part| part.contains(word) && (part.contains("!=") || part.contains("===")));
        assert!(compared, "compared just before the submit: {word}: {check}");
    }
}

#[test]
fn waitname_a_queued_send_leaves_the_question_to_the_person() {
    let question = "Do you want to proceed?";
    let frame = format!("{question}\n  1. Yes\n  2. No");
    queued_at("waitquestion", &frame, question);
}

#[test]
fn waitname_a_queued_send_at_an_unknown_dialog_only_asks_for_a_look() {
    queued_at(
        "waitdialog",
        include_str!("../fixtures/claude-chrome-extension.txt"),
        "Claude in Chrome extension detected",
    );
}

#[test]
fn waitname_a_queued_send_keeps_a_bare_row_private() {
    queued_at("wnbare", "PRIVATE tomorrow?", "PRIVATE tomorrow?");
}

fn queued_at(tag: &'static str, frame: &str, title: &str) {
    if skip() {
        return;
    }
    let bench = Bench::new(tag);
    bench.through("first delivery");
    let pane = bench.pane(bench.session, PEER);
    let bytes = bench.log("bytes");
    let held = bench.files("held").len();
    bench.mark("frame", &frame.replace('\n', "\r\n"));
    bench.say("show");
    bench.until("the choice", || {
        let (ok, text) = bench.rig.tmux(&["capture-pane", "-p", "-t", &pane]);
        ok && text.contains(title) && text.contains(frame.lines().last().unwrap_or_default().trim())
    });
    let said = bench.send("WAITS: check the diff");
    said.outcome("queued");
    let cause = "delivery is not confirmed; ae does not see its input box.";
    let line = format!("ae: {PEER} (pane {pane}): {cause} Look at pane {pane}.");
    assert_eq!(said.err.lines().collect::<Vec<_>>(), [line], "{said:?}");
    assert!(!said.out.contains(title), "{said:?}");
    assert_eq!(bench.log("bytes"), bytes, "no answer or second delivery");
    assert_eq!(bench.files("held").len(), held + 1);
}

/// The probe is independent of direct delivery. Compare every argument of the same resume.
#[test]
fn hookstate165_only_a_supported_release_gets_the_second_module() {
    if skip() {
        return;
    }
    let bench = Bench::new("hsfloor");
    let root = bench.rig.dir(bench.session).join("hookstate");
    assert!(!root.exists() && bench.log("state-dirs").is_empty());
    bench.switch("direct = on", "direct = off");
    bench.relaunch();
    let plain = bench.last_start();
    let asked = bench.log("asked");
    assert!(!plain.iter().any(|arg| arg == "--plugin-dir"));
    bench.switch("direct = off", "direct = off\nhookstate = off");
    bench.relaunch();
    assert_eq!(bench.last_start(), plain);
    assert_eq!(bench.log("asked"), asked);
    assert!(!root.exists() && bench.log("state-dirs").is_empty());

    bench.switch("hookstate = off", "hookstate = on");
    for version in ["2.1.334 (Claude Code)", "unknown"] {
        bench.mark("version", version);
        bench.relaunch();
        assert_eq!(bench.last_start(), plain, "{version}");
        assert!(bench.log("state-dirs").is_empty());
    }
    bench.mark("version", "2.1.335 (Claude Code)");
    bench.relaunch();
    let mut start = bench.last_start();
    let at = start.iter().position(|arg| arg == "--plugin-dir");
    let at = at.unwrap_or_else(|| panic!("no state module: {start:?}"));
    let plugin = PathBuf::from(&start[at + 1]);
    assert!(plugin.join("hooks/register.js").is_file());
    drop(start.drain(at..at + 2));
    assert_eq!(start, plain);
    let dir = PathBuf::from(bench.log("state-dirs").trim());
    assert!(dir.is_dir() && dir.parent() == Some(root.as_path()));
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    assert!(name.starts_with(&format!("{SLOT}.")), "{dir:?}");
    bench.switch("direct = off", "direct = on");
    bench.relaunch();
    let both = bench.last_start();
    let folders: BTreeSet<_> = both
        .windows(2)
        .filter(|pair| pair[0] == "--plugin-dir")
        .map(|pair| PathBuf::from(&pair[1]))
        .collect();
    assert_eq!(folders.len(), 2, "{both:?}");
    assert!(folders.contains(&plugin));
    assert_eq!(bench.log("state-dirs").lines().count(), 2);
}

#[test]
fn hookstate165_one_cycle_publishes_the_source_and_off_removes_it() -> std::io::Result<()> {
    if skip() {
        return Ok(());
    }
    let bench = Bench::new("hsread");
    bench.switch("direct = on", "direct = on\nhookstate = on");
    bench.relaunch();
    let ready = bench.door(SLOT).join("ready");
    bench.until("the client pid", || ready.exists());
    let proof = parse(fs::read_to_string(ready)?.trim()).unwrap_or_else(|why| panic!("{why:?}"));
    let Some(Value::Num(pid)) = proof.get("pid") else {
        panic!("{proof:?}")
    };
    let session = proof.get_str("session").unwrap_or_default();
    let dir = PathBuf::from(bench.log("state-dirs").trim());
    assert!(dir.is_dir());
    let now = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis();
    let row = format!(
        r#"{{"v":1,"n":1,"pid":{pid},"session":"{session}","prompt":"","phase":"ended","class":"","at":{now}}}"#
    );
    fs::write(dir.join("state"), row)?;
    let snapshot = bench.rig.dir(bench.session).join("hookstate.json");
    let source = || {
        let text = Said::of(bench.outside(ae(), &["list", "--json"]).output()).out;
        let doc = parse(text.trim()).unwrap_or_else(|why| panic!("{why:?}: {text}"));
        let named = |key: &str, parent: &Value, name: &str| {
            let Some(Value::Arr(rows)) = parent.get(key) else {
                panic!("{text}")
            };
            rows.iter()
                .find(|r| r.get_str("name") == Some(name))
                .cloned()
                .unwrap_or_else(|| panic!("missing {name}: {text}"))
        };
        let own = named("sessions", &doc, bench.session);
        named("agents", &own, PEER).get("state_source").cloned()
    };
    let mut watch = Watch::start(&bench);
    let file = fs::read_to_string(&snapshot)?;
    let data = parse(file.trim()).unwrap_or_else(|why| panic!("{why:?}: {file}"));
    let seat = data.get("seats").and_then(|seats| seats.get(SLOT));
    assert_eq!(seat.and_then(|s| s.get_str("state")), Some("ended"));
    assert_eq!(seat.and_then(|s| s.get_str("source")), Some("hook"));
    assert_eq!(source(), Some(Value::str("hook")));
    let mut check = bench.outside(ae(), &["doctor", "--global"]);
    let doctor = Said::of(check.arg(&bench.rig.config).output()).text();
    assert!(
        doctor.contains("hook state hook: agree 1, disagree 0"),
        "{doctor}"
    );
    bench.switch("hookstate = on", "hookstate = off");
    assert_eq!(source(), None, "off takes effect before the watchdog runs");
    assert!(snapshot.is_file(), "the prior cycle is still on disk");
    watch.cycles(1);
    assert!(!snapshot.exists());
    assert_eq!(source(), None);
    Ok(())
}

#[test]
fn direct_probes_the_client_and_passes_the_plugin_after_the_profiles_env() {
    if skip() {
        return;
    }
    let bench = Bench::with_peer("cdoorenv", "env AE_TEST_PROFILE=work cl-work --model fable");
    assert_eq!(bench.log("asked"), "one\n", "ask Claude in its own account");
    let start = bench.last_start();
    assert_eq!(&start[4], "--plugin-dir", "{start:?}");
    assert!(PathBuf::from(&start[5]).join("hooks/register.js").is_file());
    assert_eq!(start[6..8], ["--model", "fable"]);
    bench.through("an env-prefixed seat");
}

#[path = "claude_direct_end_spec.rs"]
mod claude_direct_end_spec;

#[path = "lostmail210_spec.rs"]
pub(super) mod lostmail210_spec;
