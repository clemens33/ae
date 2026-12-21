//! Additional behaviour pins for the Teams gateway client and settings.

#![allow(
    clippy::disallowed_methods,
    reason = "tests create private scratch files and serve a bounded loopback fixture"
)]

use std::fs::{self, OpenOptions};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::json::{self, Value};

use super::super::{Client, FailureKind, Op, Page};
use super::{Settings, SettingsError, load_settings};

const ACCOUNT: &str = "example-account-a";
const OTHER_ACCOUNT: &str = "example-account-b";
const TEAM: &str = "example-team-a";
const CHANNEL: &str = "19:example-channel-b@thread.example";
const KEY: &str = "synthetic-test-key-a";
const CALL: &str = "example__invoke";
const PROFILE: &str = "example__whoami";
const SEND: &str = "example__post";
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("ae-teams-proof-{}-{n}", std::process::id()));
        fs::create_dir(&root).expect("new scratch directory");
        let home = Self(root);
        private(&home.0.join("key"), KEY);
        private(
            &home.0.join("target"),
            &format!("TEAMS_TEAM_ID={TEAM}\nTEAMS_CHANNEL_ID={CHANNEL}\n"),
        );
        home
    }

    fn config(endpoint: &str) -> String {
        format!(
            "[teams]\nenabled = true\nendpoint = {endpoint}\nkey_file = ~/key\n\
             target_file = ~/target\naccount_id = {ACCOUNT}\ncall_tool = {CALL}\n\
             tool_arg = tool\nargs_arg = args\nprofile_tool = {PROFILE}\nsend_tool = {SEND}\n"
        )
    }

    fn read(&self, text: &str) -> Result<Option<Settings>, SettingsError> {
        let path = self.0.join("config");
        fs::write(&path, text).expect("write synthetic config");
        load_settings(&path, &self.0)
    }

    fn load(&self, text: &str) -> Settings {
        self.read(text)
            .expect("valid settings")
            .expect("present Teams section")
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn private(path: &Path, text: &str) {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .expect("private synthetic fixture")
        .write_all(text.as_bytes())
        .expect("write fixture");
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream
                    .set_nonblocking(false)
                    .expect("blocking fixture stream");
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .expect("bounded request read");
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .expect("bounded response write");
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "expected loopback request");
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(error) => panic!("loopback accept: {error}"),
        }
    }
}

fn receive_and_reply(listener: &TcpListener, account: &str) -> String {
    let mut reader = BufReader::new(accept(listener));
    let mut length = None;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).expect("request header") > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().expect("request length"));
        }
    }
    let length = length.expect("bounded request body");
    assert!(length < 8192);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("request body");
    let request =
        json::parse(std::str::from_utf8(&body).expect("UTF-8 request")).expect("JSON request");
    let tool = request
        .get("params")
        .and_then(|params| params.get("arguments"))
        .and_then(|args| args.get_str("tool"))
        .expect("inner tool")
        .to_owned();
    let inner = Value::obj([("id", Value::str(account))]).render();
    let item = Value::obj([("type", Value::str("text")), ("text", Value::str(inner))]);
    let response = Value::obj([
        ("jsonrpc", Value::str("2.0")),
        ("id", Value::Num(1)),
        ("result", Value::obj([("content", Value::Arr(vec![item]))])),
    ])
    .render();
    write!(
        reader.get_mut(),
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
        response.len()
    )
    .expect("write synthetic response");
    tool
}

#[test]
fn account_proof_is_stale_at_exactly_six_hours() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback fixture");
    listener.set_nonblocking(true).expect("bounded accept");
    let endpoint = format!(
        "http://{}/",
        listener.local_addr().expect("loopback address")
    );
    let home = Home::new();
    let mut client = Client::new(home.load(&Home::config(&endpoint)));
    std::thread::scope(|scope| {
        let serve = scope.spawn(|| {
            [ACCOUNT, OTHER_ACCOUNT].map(|account| receive_and_reply(&listener, account))
        });
        client.check_account().expect("first account proof");
        client.advance_clock_for_test(Duration::from_hours(6));
        let result = client.send("one row");
        assert_eq!(serve.join().expect("fixture finished"), [PROFILE, PROFILE]);
        let failure = result.expect_err("a different account cannot post");
        assert_eq!(failure.kind, FailureKind::Account);
        assert_eq!(failure.phase, Op::Profile);
        assert!(failure.is_not_sent());
    });
}

#[test]
fn page_debug_has_a_count_without_message_or_cursor_text() {
    let cursor = format!("https://example.test/teams/{TEAM}/channels/{CHANNEL}/messages");
    let page = Page {
        items: vec![Value::str("private synthetic message")],
        truncated: true,
        cursor: Some(cursor.clone()),
    };
    let text = format!("{page:?}");
    assert!(text.contains("Page") && text.contains("item_count: 1"));
    for needle in [TEAM, CHANNEL, &cursor, "private synthetic message"] {
        assert!(!text.contains(needle));
    }
}

#[test]
fn client_debug_identifies_the_client_without_private_settings() {
    let home = Home::new();
    let endpoint = "https://example.test/opaque-path";
    let client = Client::new(home.load(&Home::config(endpoint)));
    let text = format!("{client:?}");
    assert!(text.contains("Client"));
    for needle in [KEY, endpoint, ACCOUNT, TEAM, CHANNEL, CALL, PROFILE, SEND] {
        assert!(!text.contains(needle));
    }
}

#[test]
fn typed_transport_errors_preserve_dispatch_certainty() {
    use super::super::transport_failure;
    use std::io::{Error, ErrorKind};
    use ureq::{Error as UreqError, Timeout};

    for error in [
        UreqError::HostNotFound,
        UreqError::ConnectionFailed,
        UreqError::Timeout(Timeout::Resolve),
        UreqError::Timeout(Timeout::Connect),
        UreqError::Io(Error::from(ErrorKind::ConnectionRefused)),
    ] {
        assert_eq!(transport_failure(error), FailureKind::Connect);
    }
    for timeout in [Timeout::Global, Timeout::RecvResponse, Timeout::RecvBody] {
        assert_eq!(
            transport_failure(UreqError::Timeout(timeout)),
            FailureKind::Timeout
        );
    }
    for error in [
        UreqError::Io(Error::from(ErrorKind::BrokenPipe)),
        UreqError::Tls("synthetic"),
    ] {
        assert_eq!(transport_failure(error), FailureKind::Transport);
    }
}

#[test]
fn response_body_timeouts_are_distinct_from_other_io() {
    use super::super::body_failure;
    use std::io::{Error, ErrorKind};

    assert_eq!(
        body_failure(&Error::from(ErrorKind::TimedOut)),
        FailureKind::Timeout
    );
    let nested = Error::other(ureq::Error::Timeout(ureq::Timeout::RecvBody));
    assert_ne!(nested.kind(), ErrorKind::TimedOut);
    assert_eq!(body_failure(&nested), FailureKind::Timeout);
    assert_eq!(
        body_failure(&Error::from(ErrorKind::BrokenPipe)),
        FailureKind::Transport
    );
}

#[test]
fn settings_return_the_configured_worker_controls_and_defaults() {
    let home = Home::new();
    let endpoint = "https://example.test/opaque-path";
    let base = Home::config(endpoint);
    let default = home.load(&base);
    assert!(default.enabled());
    assert_eq!(default.account_id(), ACCOUNT);
    assert!(default.allowed_user_ids().is_empty());
    assert_eq!(default.self_marker(), None);
    assert_eq!(default.poll_secs(), 60);
    assert!(!default.scope_is_all());
    assert!(default.also_sessions().next().is_none());
    let disabled = home.load(&base.replace("enabled = true", "enabled = false"));
    assert!(!disabled.enabled());
    let omitted = home.load(&base.replace("enabled = true\n", ""));
    assert!(!omitted.enabled());

    let inbound = format!(
        "{base}allowed_user_ids = person-a, person-b person-c\n\
         list_tool = example__list\nself_marker = [synthetic-marker]\npoll_secs = 75\n\
         scope = all\nalso = extra-session, ABCDEF01-0000-0000-0000-000000000001\n"
    );
    let configured = home.load(&inbound);
    assert_eq!(
        configured.allowed_user_ids(),
        ["person-a", "person-b", "person-c"]
    );
    assert_eq!(configured.self_marker(), Some("[synthetic-marker]"));
    assert_eq!(configured.poll_secs(), 75);
    assert!(configured.scope_is_all());
    assert_eq!(
        configured.also_sessions().collect::<Vec<_>>(),
        ["extra-session", "abcdef01-0000-0000-0000-000000000001"]
    );
    let text = format!("{configured:?}");
    assert!(text.contains("Settings"));
    for needle in [
        KEY,
        endpoint,
        ACCOUNT,
        TEAM,
        CHANNEL,
        CALL,
        PROFILE,
        SEND,
        "example__list",
        "[synthetic-marker]",
        "person-a",
    ] {
        assert!(!text.contains(needle));
    }
}

#[test]
fn binding_digest_covers_only_the_endpoint_account_and_target_pair() {
    let home = Home::new();
    let base = Home::config("https://example.test/opaque-path");
    let digest = home.load(&base).binding_digest();
    // SHA-256 of the UTF-8 bytes of the canonical JSON tuple, calculated
    // independently: ["https://example.test/opaque-path","example-account-a",
    // "example-team-a","19:example-channel-b@thread.example"] (no whitespace).
    assert_eq!(
        digest,
        "398fc06f026fd322f4be386957fff52dd1ba55042226e1f4c4543c118475421c"
    );
    let inbound = format!(
        "{base}allowed_user_ids = person-a\nlist_tool = example__list\nself_marker = [synthetic-marker]\n"
    );
    fs::write(home.0.join("key"), "synthetic-replacement-key").expect("rotate synthetic key");
    assert_eq!(home.load(&inbound).binding_digest(), digest);
    assert_ne!(
        home.load(&base.replace("opaque-path", "other-path"))
            .binding_digest(),
        digest
    );
    assert_ne!(
        home.load(&base.replace(ACCOUNT, OTHER_ACCOUNT))
            .binding_digest(),
        digest
    );
    fs::write(
        home.0.join("target"),
        format!("TEAMS_TEAM_ID=example-team-other\nTEAMS_CHANNEL_ID={CHANNEL}\n"),
    )
    .expect("change team");
    assert_ne!(home.load(&base).binding_digest(), digest);
    fs::write(
        home.0.join("target"),
        format!("TEAMS_TEAM_ID={TEAM}\nTEAMS_CHANNEL_ID=19:example-channel-other@thread.example\n"),
    )
    .expect("change channel");
    assert_ne!(home.load(&base).binding_digest(), digest);
}

#[test]
fn opaque_key_file_has_a_sixteen_kibibyte_bound() {
    let home = Home::new();
    let base = Home::config("https://example.test/opaque-path");
    // The local key is opaque. The bounded read admits a complete file at
    // its chosen 16 KiB limit and refuses an additional byte, not a prefix.
    let key = home.0.join("key");
    fs::write(&key, "k".repeat(16 * 1024)).expect("key at the cap");
    assert!(home.load(&base).key().is_some());
    fs::write(&key, "k".repeat(16 * 1024 + 1)).expect("key above the cap");
    assert!(home.read(&base).is_err());
}

#[test]
fn global_config_comments_are_ignored_and_required_values_are_nonempty_and_printable() {
    let home = Home::new();
    let base = Home::config("https://example.test/opaque-path");
    let commented = base.replace(
        "[teams]\n",
        "[teams]\n\n# example comment\n; second comment\n",
    );
    let settings = home.load(&format!(
        "{commented}allowed_user_ids = # empty list\nalso =\n"
    ));
    assert!(settings.allowed_user_ids().is_empty());
    assert!(settings.also_sessions().next().is_none());
    for value in ["", "\"\"", "\"account\tcontrol\""] {
        let invalid = base.replace(
            &format!("account_id = {ACCOUNT}"),
            &format!("account_id = {value}"),
        );
        let error = home
            .read(&invalid)
            .expect_err("empty or control-bearing account must fail");
        assert!(error.to_string().contains("account_id"));
    }
}

#[test]
fn config_line_grammar_refuses_an_invalid_empty_key() {
    use super::config_row;

    assert_eq!(
        config_row("allowed_user_ids ="),
        Some(("allowed_user_ids", String::new()))
    );
    assert_eq!(config_row("also = # empty"), Some(("also", String::new())));
    assert!(config_row("bad key =").is_none());
    assert!(config_row("bad key = # empty").is_none());
}

#[test]
fn invalid_instruction_blocks_report_the_actual_source_line() {
    let home = Home::new();
    let base = Home::config("https://example.test/opaque-path");
    for (tail, offset) in [
        ("query_arg = \"\"\"\n", 1),
        (
            "[prompt]\ninstructions = \"\"\"\nsynthetic-private-block\n",
            2,
        ),
    ] {
        let error = home
            .read(&format!("{base}{tail}"))
            .expect_err("invalid config block");
        let expected = format!(
            "{}:{}:",
            home.0.join("config").display(),
            base.lines().count() + offset
        );
        assert!(error.to_string().starts_with(&expected));
        assert!(!error.to_string().contains("synthetic-private-block"));
    }
}

#[test]
fn absolute_uri_requires_both_scheme_and_authority() {
    use super::absolute_uri;
    use ureq::http::Uri;

    let authority_only = "example.test:443";
    let parsed: Uri = authority_only.parse().expect("HTTP authority-form control");
    assert!(parsed.authority().is_some() && parsed.scheme().is_none());
    assert!(absolute_uri(authority_only).is_none());
    assert!(absolute_uri("/relative/path").is_none());
    assert!(absolute_uri("https://example.test/path").is_some());
}

#[test]
fn target_identifiers_are_single_unambiguous_path_components() {
    use super::parse_target;

    let valid = format!("TEAMS_TEAM_ID={TEAM}\nTEAMS_CHANNEL_ID={CHANNEL}\n");
    assert_eq!(
        parse_target(&valid),
        Some((TEAM.to_owned(), CHANNEL.to_owned()))
    );
    for component in ["a b", "a/b", "a\\b", "a?b", "a#b", ".", ".."] {
        let bad_team = format!("TEAMS_TEAM_ID={component}\nTEAMS_CHANNEL_ID={CHANNEL}\n");
        let bad_channel = format!("TEAMS_TEAM_ID={TEAM}\nTEAMS_CHANNEL_ID={component}\n");
        assert!(parse_target(&bad_team).is_none());
        assert!(parse_target(&bad_channel).is_none());
    }
}
