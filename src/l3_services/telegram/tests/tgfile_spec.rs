//! Frozen acceptance of the slice `tgfile`: a lead seat sends one report file to the owner's chat.
//!
//! Oracle: the owner's decision D52, the rulings R1 to R2 of 1 Jan 2027, and the Bot API
//! (`sendDocument`: multipart, a caption of at most 1024 characters). Never the code.
//!
//! Every case goes through `run_say`, the entry of the `say` helper. Only the calling pane, the
//! state root and the network are replaced, and the network is always a loopback server.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{CHAT, Fake, Judge, Outbound, Reply, Seen};
use crate::inventory::ServerId;
use crate::json::{self, Value};
use crate::meta::Selector;
use crate::telegram::test_seam::{self, TOKEN};
use crate::telegram::{Echoes, Wanted, Watch, load_settings};
use crate::tmux::{ObservedViewer, OptionReading};

const DEMO: (&str, &str) = ("demo", "0199c0de-3333-4890-abcd-ef0123456789");
const SIDE: (&str, &str) = ("side", "0199c0de-4444-4890-abcd-ef0123456789");
const TOPIC: &str = "#ae-research";
const OPEN: &str = "allowed_file_topics = \"#ae-research\"\n";
const LIMIT: usize = 10_000_000;
/// Where a real report lies in a checkout.
const REPORT: &str = "checkout/.local/landscape/runs/2027-01-01/report.html";
/// What a self-contained report looks like, with the shapes that a scan must not mistake.
const PAGE: &str = "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>Agents</title>\n<style>body{font:16px/1.5 system-ui}</style></head>\n<body><h1>Größe &amp; Kosten</h1><p>INSIDE-THE-REPORT, 2027-01-01T09:15:00Z</p>\n<a href=\"https://example.org/task-risk-analysis-of-many-agents?x=1:2\">source</a>\n<svg viewBox=\"0 0 9 9\"><path d=\"M0 0L9 9\"/></svg>\n<script>const sum='9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08';</script>\n</body></html>\n";

/// A home with a state root, one orchestrator session `demo`, one other session `side`, a fake
/// Telegram and the lead of `demo` as the caller.
struct Rig {
    home: PathBuf,
    dir: PathBuf,
    fake: Fake,
}

impl Rig {
    fn new(tag: &str) -> Self {
        // Short, for the tmux socket, and without a link on the way.
        let temp = fs::canonicalize("/tmp").unwrap();
        let home = temp.join(format!("ae-tgf-{tag}-{}", std::process::id()));
        fs::remove_dir_all(&home).ok();
        let root = home.join(".ae");
        let role = format!(
            "meta_agent=true\nlocal_config={}\n",
            root.join("orchestrator.config").display()
        );
        for ((name, uuid), more) in [(DEMO, role.as_str()), (SIDE, "")] {
            let dir = root.join("sessions").join(name);
            fs::create_dir_all(&dir).unwrap();
            let meta = format!(
                "schema=2\nsession={name}\nsession_id={uuid}\nlayout=lead-pair\n{more}\
                 tmux_server_kind=socket\ntmux_server={}\nmain_pane=%1\nlaunch_id.main=launch-1\n\
                 seat.main=lead\nseat.worker.0=colead\nseat.spawned.0=scout\n",
                home.join("t.sock").display()
            );
            fs::write(dir.join("meta"), meta).unwrap();
        }
        token_at(&home.join("bot.token"), TOKEN);
        let fake = Fake::one(Reply::ok());
        test_seam::BASE.set(Some(fake.base.clone()));
        let dir = root.join("sessions/demo");
        test_seam::ROOT.set(Some(root));
        let rig = Self { home, dir, fake };
        rig.config(OPEN);
        rig.caller(DEMO, "main", "lead");
        rig
    }

    fn config(&self, lines: &str) {
        let config = telegram_block(&self.home.join("bot.token"), CHAT) + lines;
        fs::write(self.home.join(".ae/config"), config).unwrap();
    }

    /// The pane that calls: its session, slot and name on the server `socket`.
    fn pane(&self, session: (&str, &str), slot: &str, agent: &str, socket: &str) {
        let socket = self.home.join(socket);
        let viewer = ObservedViewer {
            slot: Some(slot.to_owned()),
            session: Some(session.0.to_owned()),
            agent: Some(agent.to_owned()),
            session_uuid: OptionReading::Set(session.1.to_owned()),
            socket_path: Some(socket.display().to_string()),
        };
        let server = ServerId::Selected(Selector::Socket(socket));
        test_seam::PANE.set(Some((viewer, server)));
    }

    fn caller(&self, session: (&str, &str), slot: &str, agent: &str) {
        self.pane(session, slot, agent, "t.sock");
    }

    /// The file `name` below the home.
    fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.home.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    /// `say <words>`: the exit code and everything it printed.
    fn say(&self, words: &[&str]) -> (u8, String) {
        let tail: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::run_say(&self.dir, &tail, &mut out, &mut err).unwrap();
        out.extend(err);
        (code, String::from_utf8(out).unwrap())
    }

    fn attach(&self, path: &Path, caption: &str) -> (u8, String) {
        let path = path.display().to_string();
        self.say(&["--topic", TOPIC, "--file", &path, caption])
    }

    fn journal(&self) -> String {
        fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default()
    }

    /// `say <words>` is refused before anything leaves: no request and no journal row.
    fn refuses(&self, case: &str, words: &[&str]) -> String {
        let before = (self.fake.requests().len(), self.journal());
        let (code, said) = self.say(words);
        assert_ne!(code, 0, "{case}: {said}");
        assert!(!said.trim().is_empty(), "{case}: the refusal says why");
        let after = (self.fake.requests().len(), self.journal());
        assert_eq!(after, before, "{case}: {said}");
        said
    }

    fn refuses_file(&self, case: &str, path: &Path) -> String {
        let path = path.display().to_string();
        self.refuses(case, &["--topic", TOPIC, "--file", &path, "A report"])
    }

    /// How many more requests a pass of the Telegram bridge makes, and how many rows Teams takes.
    fn forwards(&self) -> (usize, usize) {
        let watch = || Watch {
            pair: vec!["lead".to_owned(), "colead".to_owned()],
            since: i64::MIN,
            echoes: Echoes::default(),
        };
        let before = self.fake.requests().len();
        let pass = Outbound::watching(&self.dir, "demo", watch()).pump(&self.fake.api());
        assert_eq!(pass.failure, None);
        let teams = Outbound::named(&self.dir, "demo", watch(), "teams.cursor");
        let journal = self.journal();
        let rows = journal.split_inclusive('\n');
        let taken = rows.filter(|row| matches!(teams.wanted(row.as_bytes()), Wanted::Send(_)));
        (self.fake.requests().len() - before, taken.count())
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        test_seam::BASE.set(None);
        test_seam::PANE.set(None);
        test_seam::ROOT.set(None);
        fs::remove_dir_all(&self.home).ok();
    }
}

fn token_at(path: &Path, token: &str) {
    fs::write(path, format!("{token}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn telegram_block(token: &Path, chat: &str) -> String {
    let token = token.display();
    format!("[telegram]\nenabled = true\ntoken_file = \"{token}\"\nchat_id = {chat}\n")
}

/// The parts of a multipart request, each as its head and its body.
fn parts(seen: &Seen) -> Vec<(&str, &str)> {
    let kind = seen.content_type.as_deref().unwrap_or_default();
    let (form, boundary) = kind.split_once("boundary=").unwrap_or_default();
    assert!(form.starts_with("multipart/form-data;"), "{kind}");
    let line = format!("--{}", boundary.trim_matches('"'));
    let body = seen.body.trim_end().strip_prefix(&line).unwrap();
    let body = body.strip_suffix(&format!("\r\n{line}--")).unwrap();
    body.split(&format!("\r\n{line}"))
        .map(|part| {
            let part = part.strip_prefix("\r\n").unwrap();
            part.split_once("\r\n\r\n").unwrap()
        })
        .collect()
}

/// The body of the one part `name`.
fn part<'a>(seen: &'a Seen, name: &str) -> &'a str {
    let name = format!("; name=\"{name}\"");
    let all = parts(seen);
    let mut found = all.iter().filter(|(head, _)| head.contains(&name));
    let &(_, body) = found.next().unwrap_or_else(|| panic!("no part{name}"));
    assert!(found.next().is_none(), "two parts{name}");
    body
}

/// The rows of `journal` that carry the record of a file.
fn records(journal: &str) -> Vec<Value> {
    let rows = journal.lines().map(|line| json::parse(line).unwrap());
    rows.filter(|row| row.get("file_sha256").is_some())
        .collect()
}

// ─── the file arrives ────────────────────────────────────────────────────

/// Invariants 1 to 5. Wrong products caught: a request before the record, a path or the content
/// in the journal, a caption that a bridge sends a second time, and a pass that stops for good.
#[test]
fn a_report_from_a_checkout_arrives_once_and_its_text_is_never_sent_again() {
    let rig = Rig::new("arrives");
    let path = rig.file(REPORT, PAGE);
    let ledger = rig.dir.join("events.jsonl");
    let at_request = Arc::new(std::sync::Mutex::new(String::new()));
    let note = Arc::clone(&at_request);
    rig.fake
        .script(vec![Reply::Judged(Judge(Arc::new(move |_, _| {
            *note.lock().unwrap() = fs::read_to_string(&ledger).unwrap_or_default();
            Reply::ok()
        })))]);
    for (at, (slot, seat)) in [("main", "lead"), ("worker.0", "colead")]
        .into_iter()
        .enumerate()
    {
        rig.caller(DEMO, slot, seat);
        let file = path.display().to_string();
        let words = ["--topic", TOPIC, "--file", &file, "Here is", "the report."];
        let (code, said) = rig.say(&words);
        assert_eq!(code, 0, "{said}");
        let seen = rig.fake.requests();
        assert_eq!(seen.len(), at + 1, "one request for one file");
        let seen = seen.last().unwrap();
        assert_eq!(seen.path, format!("/bot{TOKEN}/sendDocument"));
        assert_eq!(part(seen, "chat_id"), CHAT);
        assert_eq!(part(seen, "document"), PAGE);
        assert_eq!(part(seen, "disable_notification"), "true");
        let caption = part(seen, "caption");
        assert!(
            caption.starts_with(&format!("[demo] {seat}\n")),
            "{caption}"
        );
        assert!(caption.contains("Here is the report."), "{caption}");
        assert!(!seen.body.contains("parse_mode"), "the caption is plain");
        assert!(seen.body.contains("filename=\"report.html\""));

        let record = records(&at_request.lock().unwrap()).pop();
        let record = record.expect("the record stands before the request");
        assert_eq!(record.get_str("action"), Some("chat"));
        assert_eq!(record.get_str("actor"), Some(seat));
        assert_eq!(record.get_str("file_topic"), Some(TOPIC));
        assert_eq!(record.get_str("file_name"), Some("report.html"));
        let size = PAGE.len().to_string();
        assert_eq!(record.get_str("file_bytes"), Some(size.as_str()));
        let hash = crate::install::sha256_hex(PAGE.as_bytes());
        assert_eq!(record.get_str("file_sha256"), Some(hash.as_str()));
        let text = record.get_str("summary").unwrap_or_default();
        assert!(text.contains("Here is the report."), "{text}");
        assert_eq!(crate::topic::tags(text), ["ae-research"], "{text}");
    }
    let journal = rig.journal();
    assert_eq!(records(&journal).len(), 2);
    for private in ["landscape", "INSIDE-THE-REPORT", TOKEN] {
        assert!(!journal.contains(private), "{private} in the journal");
    }
    assert_eq!(rig.forwards(), (0, 0), "no bridge repeats the text");
    assert_eq!(rig.say(&["A", "later", "line."]).0, 0);
    assert_eq!(rig.forwards(), (1, 1), "a plain line still goes out");
}

/// R1 and R1a. A relative path is read from the working directory, here the package.
#[test]
fn markdown_a_relative_path_and_a_project_local_folder_are_accepted() {
    let rig = Rig::new("accepted");
    let note = rig.file(
        "checkout/.local/landscape/periodic/note.md",
        "# Note\n\nDone.\n",
    );
    for (path, text) in [
        (note, "# Note\n\nDone.\n".to_owned()),
        (
            PathBuf::from("docs/index.md"),
            fs::read_to_string("docs/index.md").unwrap(),
        ),
    ] {
        let (code, said) = rig.attach(&path, "A note");
        assert_eq!(code, 0, "{}: {said}", path.display());
        assert_eq!(part(rig.fake.requests().last().unwrap(), "document"), text);
    }
}

/// Invariant 5. Wrong products caught: a name that ends its header, and a fixed boundary that a
/// file can contain.
#[test]
fn a_hostile_name_and_a_file_with_the_old_boundary_cannot_add_a_part() {
    let rig = Rig::new("wire");
    let path = rig.file("checkout/a\"\r\nX-Evil: ü; name=\"chat_id.html", PAGE);
    let (code, said) = rig.attach(&path, "One");
    assert_eq!(code, 0, "{said}");
    let first = rig.fake.requests().pop().unwrap();
    let all = parts(&first);
    let (head, _) = all.iter().find(|(_, body)| *body == PAGE).unwrap();
    let name = head.split_once("filename=\"").unwrap().1;
    let name = name.split_once('"').unwrap().0;
    let safe = |ch: char| ch.is_ascii_alphanumeric() || "._-".contains(ch);
    assert!(name.chars().all(safe), "{name}");
    assert_eq!(name.rsplit('.').next(), Some("html"), "{name}");
    assert!(!first.body.contains("\r\nX-Evil"));
    assert_eq!(part(&first, "chat_id"), CHAT);

    let kind = first.content_type.as_deref().unwrap();
    let old = kind.split_once("boundary=").unwrap().1.trim_matches('"');
    let evil = format!(
        "{PAGE}\r\n--{old}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n1\r\n--{old}--\r\n"
    );
    let (code, said) = rig.attach(&rig.file("checkout/evil.html", &evil), "Two");
    assert_eq!(code, 0, "{said}");
    let second = rig.fake.requests().pop().unwrap();
    assert_eq!(parts(&second).len(), all.len());
    assert_eq!(part(&second, "document"), evil);
}

/// Both limits hold to the unit: 10,000,000 bytes and a caption of 1024 characters, never cut.
#[test]
fn the_size_and_the_caption_are_accepted_at_the_limit_and_refused_one_past_it() {
    let rig = Rig::new("limits");
    let mut big = PAGE.to_owned();
    big.push_str(&"<!-- a line of a long report -->\n".repeat(LIMIT / 33));
    big.truncate(LIMIT - 1);
    big.push('\n');
    let path = rig.file("checkout/big.html", &big);
    let (code, said) = rig.attach(&path, "x");
    assert_eq!(code, 0, "{said}");
    let seen = rig.fake.requests().pop().unwrap();
    assert!(part(&seen, "document") == big, "the whole file arrives");
    let label = part(&seen, "caption").encode_utf16().count() - 1;
    big.push('\n');
    rig.refuses_file("a byte more", &rig.file("checkout/big.html", &big));

    let path = rig.file(REPORT, PAGE);
    let fits = "é".repeat(1024 - label);
    let (code, said) = rig.attach(&path, &fits);
    assert_eq!(code, 0, "{said}");
    let seen = rig.fake.requests().pop().unwrap();
    assert!(part(&seen, "caption").contains(&fits), "the whole caption");
    let file = path.display().to_string();
    let more = fits + "é";
    rig.refuses(
        "a caption too long",
        &["--topic", TOPIC, "--file", &file, &more],
    );
}

// ─── who, what topic and which chat ──────────────────────────────────────

/// Invariant 1. Wrong products caught: a prefix match, a match without case, a default that is
/// open, the first or last of two keys, and a bad list that stops the text bridge.
#[test]
fn a_topic_that_is_not_exactly_on_the_owners_list_sends_nothing() {
    let rig = Rig::new("topics");
    let path = rig.file(REPORT, PAGE).display().to_string();
    let words = |topic| ["--topic", topic, "--file", &path, "For #ae-research"];
    for list in [
        "",
        "allowed_file_topics =\n",
        "allowed_file_topics = \" \"\n",
        // Without quotes, the `#` starts a comment.
        "allowed_file_topics = #ae-research\n",
        "allowed_file_topics = \"ae-research\"\n",
        "allowed_file_topics = \"#ae\"\n",
        "allowed_file_topics = \"#ae-research-2, #other\"\n",
        "allowed_file_topics = \"#AE-Research\"\n",
        "allowed_file_topics = \"*\"\n",
        "allowed_file_topics = \"#ae-research,,#other\"\n",
        "allowed_file_topics = \"#ae-research #other\"\n",
        "allowed_file_topics = \"#ae-research, #Not_A_Topic\"\n",
        "allowed_file_topics = \"#ae-research\"\nallowed_file_topics = \"#ae-research\"\n",
        "[other]\nallowed_file_topics = \"#ae-research\"\n",
    ] {
        rig.config(list);
        let said = rig.refuses(list, &words(TOPIC));
        assert!(said.contains("allowed_file_topics"), "{list}: {said}");
        let loaded = load_settings(&rig.home.join(".ae/config"), &rig.home);
        assert!(loaded.is_ok(), "{list}: the text bridge still starts");
    }
    rig.config("allowed_file_topics = \"#other, #ae-research\"\n");
    for topic in [
        "",
        "ae-research",
        "#AE-research",
        "#ae-research ",
        "#ae",
        "#ae-research,#other",
    ] {
        rig.refuses(topic, &words(topic));
    }
    let (code, said) = rig.say(&words(TOPIC));
    assert_eq!(code, 0, "{said}");
}

/// Invariant 2 and the rule of `say`. Wrong products caught: a check of the name alone, of the
/// slot alone, and a census that fails and opens the door.
#[test]
fn only_a_lead_seat_of_a_session_in_scope_can_send_a_file() {
    let mut rig = Rig::new("seats");
    let path = rig.file(REPORT, PAGE);
    for (session, slot, agent) in [
        (DEMO, "spawned.0", "scout"),
        (DEMO, "spawned.0", "lead"),
        (DEMO, "main", "scout"),
        (SIDE, "main", "lead"),
        (("demo", SIDE.1), "main", "lead"),
    ] {
        rig.caller(session, slot, agent);
        rig.refuses_file(&format!("{session:?} {slot} {agent}"), &path);
    }
    rig.pane(DEMO, "main", "lead", "other.sock");
    rig.refuses_file("the same names on another server", &path);
    test_seam::PANE.set(Some((ObservedViewer::default(), ServerId::Ambient)));
    rig.refuses_file("no seat", &path);
    rig.caller(DEMO, "main", "lead");

    let on = telegram_block(&rig.home.join("bot.token"), CHAT) + OPEN;
    let config = rig.home.join(".ae/config");
    fs::write(&config, on.replace("enabled = true", "enabled = false")).unwrap();
    rig.refuses_file("the bridge is off", &path);
    // A node that no server listens on is how tmux leaves a stopped server behind.
    fs::write(&config, &on).unwrap();
    drop(UnixListener::bind(rig.home.join("t.sock")).unwrap());
    rig.refuses_file("the bridge is proven stopped", &path);
    fs::remove_file(rig.home.join("t.sock")).unwrap();
    fs::write(&config, format!("[teams]\nenabled = true\n{OPEN}")).unwrap();
    let said = rig.refuses_file("Teams alone", &path);
    assert!(
        said.contains("Teams") && said.trim().lines().count() == 1,
        "{said}"
    );

    let demo = rig.dir.clone();
    rig.dir = demo.with_file_name("side");
    rig.caller(SIDE, "main", "lead");
    rig.config(OPEN);
    rig.refuses_file("a session out of scope", &path);
    rig.config(&format!("scope = all\n{OPEN}"));
    let (code, said) = rig.attach(&path, "In scope");
    assert_eq!(code, 0, "{said}");

    rig.config(OPEN);
    rig.dir.clone_from(&demo);
    rig.caller(DEMO, "main", "lead");
    let claim = "schema=2\nsession=side\nmeta_agent=true\nseat.main=lead\n";
    fs::write(demo.with_file_name("side").join("meta"), claim).unwrap();
    rig.refuses_file("two sessions claim the role", &path);
    fs::remove_dir_all(demo.with_file_name("side")).unwrap();
    let meta = fs::read_to_string(demo.join("meta")).unwrap();
    let meta = meta.replace("meta_agent=true\n", "");
    fs::write(demo.join("meta"), meta).unwrap();
    rig.refuses_file("no session has the role", &path);
}

/// R1: a session does not choose the owner's list, the token or the chat. Its meta records the
/// config file it was started with, and any seat can write there.
#[test]
fn the_config_that_the_session_names_gives_no_permission_and_no_chat() {
    let rig = Rig::new("config");
    let path = rig.file(REPORT, PAGE);
    token_at(&rig.home.join("other.token"), &format!("{TOKEN}-OTHER"));
    let chosen = telegram_block(&rig.home.join("other.token"), "4242") + OPEN;
    let chosen = rig.file("checkout/chosen", chosen);
    let meta = fs::read_to_string(rig.dir.join("meta")).unwrap();
    let meta = format!("{meta}config={}\n", chosen.display());
    fs::write(rig.dir.join("meta"), meta).unwrap();
    rig.config("");
    let said = rig.refuses_file("only the session allows it", &path);
    assert!(said.contains("allowed_file_topics"), "{said}");
    rig.config(OPEN);
    let (code, said) = rig.attach(&path, "A report");
    assert_eq!(code, 0, "{said}");
    let seen = rig.fake.requests().pop().unwrap();
    assert_eq!(part(&seen, "chat_id"), CHAT);
    assert_eq!(seen.path, format!("/bot{TOKEN}/sendDocument"));
    test_seam::ROOT.set(Some(rig.home.join("installation/.ae")));
    rig.refuses_file("a session of another state root", &path);
}

// ─── which file ──────────────────────────────────────────────────────────

/// Invariant 3, R1, R1a and R1b.
#[test]
fn a_file_of_the_wrong_kind_or_from_a_private_place_sends_nothing() {
    let rig = Rig::new("files");
    let png = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), PAGE.as_bytes()].concat();
    for (name, bytes) in [
        ("report.pdf", PAGE.as_bytes()),
        ("report.html.sh", PAGE.as_bytes()),
        ("report", PAGE.as_bytes()),
        (".report.html", PAGE.as_bytes()),
        ("empty.html", b""),
        ("text.html", b"only words, no page\n"),
        ("nul.md", b"# Note\n\0\n"),
        ("latin.md", b"# Gr\xf6\xdfe\n"),
        ("image.html", &png),
    ] {
        rig.refuses_file(name, &rig.file(&format!("checkout/{name}"), bytes));
    }
    for store in [
        ".ssh",
        ".gnupg",
        ".aws",
        ".config",
        ".ae",
        ".claude",
        ".claude-work",
        ".codex",
        ".gemini",
        ".grok",
        ".docker",
        ".kube",
        "Library",
    ] {
        for place in [store.to_owned(), format!("checkout/{store}/deep")] {
            rig.refuses_file(&place, &rig.file(&format!("{place}/report.html"), PAGE));
        }
    }
    for place in [".local/share", ".hidden"] {
        rig.refuses_file(place, &rig.file(&format!("{place}/report.html"), PAGE));
    }
    let path = rig.file(REPORT, PAGE);
    let checkout = rig.home.join("checkout");
    symlink(&path, checkout.join("link.html")).unwrap();
    rig.refuses_file("a link", &checkout.join("link.html"));
    symlink(rig.home.join(".ssh"), checkout.join("notes")).unwrap();
    rig.refuses_file("a folder link", &checkout.join("notes/report.html"));
    fs::create_dir(checkout.join("folder.html")).unwrap();
    rig.refuses_file("a folder", &checkout.join("folder.html"));
    rig.refuses_file("no file", &checkout.join("absent.html"));
    rig.refuses_file(
        "a step up",
        &checkout.join(".local/../.local/landscape/runs/2027-01-01/report.html"),
    );
    assert_eq!(rig.attach(&path, "The same file by its own path").0, 0);
}

/// Invariant 3: an obvious secret in the file, its name or the caption. The refusal repeats none.
#[test]
fn an_obvious_secret_sends_nothing_and_is_not_repeated() {
    let rig = Rig::new("secrets");
    let clean = rig.file(REPORT, PAGE).display().to_string();
    for secret in [
        TOKEN.to_owned(),
        CHAT.to_owned(),
        format!("987654321:AA{}", "Hd7-q_".repeat(6).split_at(33).0),
        format!("gh{}_{}", 'p', "a1B2".repeat(9)),
        format!("-----BEGIN {} KEY-----", "PRIVATE"),
    ] {
        let page = PAGE.replace("INSIDE", &format!("<b>{secret}</b>"));
        let said = rig.refuses_file("in the file", &rig.file("checkout/page.html", page));
        assert!(!said.contains(&secret), "{said}");
        let words = ["--topic", TOPIC, "--file", &clean, "See", &secret];
        let said = rig.refuses("in the caption", &words);
        assert!(!said.contains(&secret), "{said}");
        let named = rig.file(&format!("checkout/{secret}.html"), PAGE);
        let said = rig.refuses_file("in the name", &named);
        assert!(!said.contains(&secret), "{said}");
    }
    assert_eq!(rig.say(&["--topic", TOPIC, "--file", &clean, "See"]).0, 0);
}

// ─── the command line and the answer ─────────────────────────────────────

/// R1: a command that starts as a file command never becomes a line of text.
#[test]
fn a_malformed_file_command_sends_and_records_nothing() {
    let rig = Rig::new("malformed");
    let file = rig.file(REPORT, PAGE).display().to_string();
    for words in [
        &["--topic"][..],
        &["--file"],
        &["--file", &file, "text"],
        &["--topic", TOPIC, "text"],
        &["--topic", TOPIC, "--file"],
        &["--topic", TOPIC, "--file", &file],
        &["--topic", TOPIC, "--file", &file, " \n"],
        &["--topic", TOPIC, "--topic", TOPIC, "--file", &file, "text"],
        &["--topic", TOPIC, "--file", &file, "--file", &file, "text"],
    ] {
        rig.refuses(&format!("{words:?}"), words);
    }
}

/// The control of the test above: every other line stays the text it is today.
#[test]
fn a_line_that_only_mentions_the_options_stays_text() {
    let rig = Rig::new("legacy");
    for words in [
        &["Use", "--topic", TOPIC, "--file", "report.html"][..],
        &["--note", "a line"],
        &["a whole line about --file"],
    ] {
        let (code, said) = rig.say(words);
        assert_eq!(code, 0, "{words:?}: {said}");
        let journal = rig.journal();
        let row = json::parse(journal.lines().last().unwrap()).unwrap();
        assert_eq!(row.get_str("summary"), Some(words.join(" ").as_str()));
    }
    assert!(
        rig.fake.requests().is_empty(),
        "the bridge sends text, not say"
    );
}

/// R1: the record comes first. Without a journal nothing leaves.
#[test]
fn a_journal_that_cannot_be_written_sends_nothing() {
    let rig = Rig::new("ledger");
    let path = rig.file(REPORT, PAGE);
    fs::create_dir(rig.dir.join("events.jsonl")).unwrap();
    rig.refuses_file("no journal", &path);
}

/// Invariant 4. One request in every case. A cut is unknown, and ae does not send again by itself.
#[test]
fn a_refused_and_an_unknown_delivery_are_named_and_never_repeated() {
    let rig = Rig::new("answers");
    let path = rig.file(REPORT, PAGE);
    let limited = r#"{"ok":false,"error_code":429,"parameters":{"retry_after":1}}"#;
    // An answer that `serve` does not frame: the connection ends without one.
    let cut = Reply::Judged(Judge(Arc::new(|_, _| Reply::Phone(Arc::default()))));
    for (at, (reply, word, other)) in [
        (Reply::json(200, r#"{"ok":false}"#), "refused", "unknown"),
        (Reply::json(400, r#"{"ok":false}"#), "refused", "unknown"),
        (Reply::json(429, limited), "refused", "unknown"),
        (Reply::json(500, r#"{"ok":false}"#), "unknown", "refused"),
        (Reply::json(200, "no json"), "unknown", "refused"),
        (cut, "unknown", "refused"),
    ]
    .into_iter()
    .enumerate()
    {
        let case = format!("{reply:?}");
        rig.fake.script(vec![reply]);
        let (code, said) = rig.attach(&path, "A report");
        assert_ne!(code, 0, "{case}: {said}");
        let plain = said.to_ascii_lowercase();
        assert!(
            plain.contains(word) && !plain.contains(other),
            "{case}: {said}"
        );
        assert!(!said.contains(TOKEN), "{case}: the address is secret");
        assert_eq!(rig.fake.requests().len(), at + 1, "{case}: one request");
        let journal = rig.journal();
        assert_eq!(records(&journal).len(), at + 1, "{case}: one record");
        let last = json::parse(journal.lines().last().unwrap()).unwrap();
        assert!(last.get_str("outcome").is_none_or(|told| told == word));
    }
    rig.fake.script(vec![Reply::ok()]);
    assert_eq!(rig.forwards(), (0, 0), "no bridge sends it later");
}
