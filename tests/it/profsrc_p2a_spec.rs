//! P2a black-box acceptance against the checkout ae binary and scripted loopback HTTP.
//! Inputs and oracle are synthetic. See .local/profsrc/p2a/spec.md and its driver cases.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private fixtures, observes their effects and serves loopback HTTP"
)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use ae::json::Value;

use super::cli::{OwnedChild, OwnedScratch, Runner, ae, mkfifo};

const LIMIT: Duration = Duration::from_secs(30);
const OPT_IN: &str = "[workspace]\nprofile_sources = models.dev\n";
const REFRESH: &[&str] = &["profiles", "refresh", "models.dev"];
const FIXTURE: &str = include_str!("profsrc_p2a_spec/fixtures/match.json");
const FIXTURE_SHA256: &str = "0d07b0352e4d90b238601fd9e46898c295b8145f712bba9483e0168a83ba9a7d";

struct Loopback {
    listener: TcpListener,
    url: String,
}

impl Loopback {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let address = listener.local_addr().expect("bound address");
        Self {
            listener,
            url: format!("http://{address}/models.json"),
        }
    }

    fn request(&self, refresh: &mut OwnedChild) -> TcpStream {
        let deadline = Instant::now() + LIMIT;
        let mut stream = loop {
            match self.listener.accept() {
                Ok((stream, _)) => break stream,
                Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {
                    if let Some(status) = refresh.try_wait().expect("refresh status") {
                        panic!("refresh exited {status} before any request reached the endpoint");
                    }
                    assert!(Instant::now() < deadline, "refresh made no request");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(why) => panic!("accept loopback connection: {why}"),
            }
        };
        stream.set_nonblocking(false).expect("blocking connection");
        stream.set_read_timeout(Some(LIMIT)).expect("read timeout");
        stream
            .set_write_timeout(Some(LIMIT))
            .expect("write timeout");
        let mut head = String::new();
        let mut reader = BufReader::new((&mut stream).take(16_384));
        loop {
            let mut line = String::new();
            assert_ne!(
                reader.read_line(&mut line).expect("request line"),
                0,
                "{head}"
            );
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        let mut lines = head.lines();
        let first = lines.next().expect("request line");
        assert!(first.starts_with("GET /models.json HTTP/"), "{head}");
        for line in lines {
            let lower = line.to_ascii_lowercase();
            assert!(
                !lower.starts_with("authorization:") && !lower.starts_with("x-api-key:"),
                "models.dev sends no credential: {head}"
            );
        }
        stream
    }

    #[track_caller]
    fn idle(&self) {
        assert!(
            matches!(self.listener.accept(), Err(why) if why.kind() == std::io::ErrorKind::WouldBlock),
            "unexpected connection at {}",
            self.url
        );
    }
}

fn reply(mut stream: TcpStream, status: &str, headers: &str, body: &[u8]) {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n",
        body.len()
    )
    .expect("write response head");
    stream.write_all(body).expect("write response body");
}

fn start(command: &mut Runner) -> OwnedChild {
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the checkout binary")
}

fn finish(mut child: OwnedChild) -> Output {
    let deadline = Instant::now() + LIMIT;
    loop {
        if child.try_wait().expect("child status").is_some() {
            return child.wait_with_output().expect("collect child output");
        }
        assert!(Instant::now() < deadline, "the CLI did not return");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[track_caller]
fn stdout(output: &Output) -> &str {
    assert!(output.status.success(), "{output:?}");
    std::str::from_utf8(&output.stdout).expect("UTF-8 stdout")
}

fn report(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn says_off(report: &str) -> bool {
    report
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .any(|word| word == "off")
}

struct Rig {
    scratch: OwnedScratch,
}

impl Rig {
    fn new(tag: &str, config: &str) -> Self {
        let rig = Self {
            scratch: OwnedScratch::root("p2a", tag),
        };
        std::fs::create_dir(rig.path().join("state")).expect("private fixture state root");
        rig.config(config);
        rig
    }

    fn path(&self) -> &Path {
        self.scratch.path()
    }

    fn config(&self, config: &str) {
        std::fs::write(self.path().join("global.ini"), config).expect("write global fixture");
    }

    fn evidence(&self) -> PathBuf {
        self.path().join("state/evidence")
    }

    fn cache(&self) -> PathBuf {
        self.evidence().join("models.dev.json")
    }

    fn private_evidence(&self) {
        std::fs::create_dir(self.evidence()).expect("build evidence directory fixture");
        std::fs::set_permissions(self.evidence(), std::fs::Permissions::from_mode(0o700))
            .expect("mark evidence directory private");
    }

    fn command(&self, endpoint: &Loopback, argv: &[&str]) -> Runner {
        let mut command = ae();
        command
            .env("HOME", self.path())
            .env("AE_HOME", self.path().join("state"))
            .env("CONFIG_FILE", self.path().join("global.ini"))
            .env("AE_TEST_EVIDENCE_URL", &endpoint.url)
            .current_dir(self.path())
            .args(argv);
        for name in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "no_proxy",
        ] {
            command.env_remove(name);
        }
        command
    }

    fn run(&self, endpoint: &Loopback, argv: &[&str]) -> Output {
        finish(start(&mut self.command(endpoint, argv)))
    }

    fn fetch(&self, endpoint: &Loopback, body: &[u8]) -> Output {
        let mut child = start(&mut self.command(endpoint, REFRESH));
        reply(
            endpoint.request(&mut child),
            "200 OK",
            "ETag: \"p2a\"\r\n",
            body,
        );
        let output = finish(child);
        endpoint.idle();
        output
    }

    fn picture(&self, endpoint: &Loopback) -> String {
        stdout(&self.run(endpoint, &["profiles", "picture"])).to_owned()
    }
}

#[track_caller]
fn block<'a>(picture: &'a str, name: &str) -> Vec<&'a str> {
    let prefix = format!("{name}  ");
    let mut lines = picture.lines();
    assert!(
        lines.any(|line| line.starts_with(&prefix)),
        "{name}: {picture}"
    );
    lines.take_while(|line| line.starts_with("  ")).collect()
}

fn has_cell(block: &[&str], name: &str) -> bool {
    block.iter().any(|line| line.contains(name))
}

#[track_caller]
fn assert_caliper(row: &[&str]) {
    let cell = row
        .iter()
        .find(|line| line.contains("Caliper-P2"))
        .expect("matched Caliper-P2 cell");
    for fact in [
        "17.250",
        "accuracy",
        "7.1",
        "subset-amber",
        "fixture harness",
        "no fallback",
        "models.dev",
        "evidence.example/records/p2",
        "2026-10-15",
    ] {
        assert!(cell.contains(fact), "missing {fact} in {cell}");
    }
    assert!(!cell.contains("xhigh effort"), "{cell}");
    assert!(!has_cell(row, "High-P2"), "{row:?}");
}

fn profile_order(picture: &str) -> Vec<&'static str> {
    picture
        .lines()
        .filter_map(|line| {
            let (name, _) = line.split_once("  ")?;
            ["author", "twin", "high", "route", "agy", "sol"]
                .into_iter()
                .find(|profile| *profile == name)
        })
        .collect()
}

#[track_caller]
fn read_normalized_cache(rig: &Rig) -> String {
    assert_eq!(
        std::fs::symlink_metadata(rig.evidence())
            .expect("directory")
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::symlink_metadata(rig.cache())
            .expect("cache file")
            .mode()
            & 0o777,
        0o600
    );
    let stored = std::fs::read_to_string(rig.cache()).expect("read normalized cache");
    assert!(ae::json::parse(&stored).is_ok(), "{stored}");
    for fact in [FIXTURE_SHA256, "Caliper-P2", "17.250", "\"quoted\""] {
        assert!(stored.contains(fact), "missing {fact} in {stored}");
    }
    assert!(!stored.contains("RAW-WIRE-METADATA-51e4"), "{stored}");
    stored
}

#[test]
fn help_advertises_refresh_and_bad_argv_asks_no_vendor() {
    let rig = Rig::new("help", "[workspace]\nbroken = \"\"\"\n");
    let endpoint = Loopback::new();
    for words in [&["--help"][..], &["profiles", "refresh", "--help"][..]] {
        let output = rig.run(&endpoint, words);
        assert!(
            stdout(&output).contains("ae profiles refresh"),
            "{output:?}"
        );
    }
    for words in [
        &["profiles", "refresh", "--force"][..],
        &["profiles", "refresh", "wrong-source"],
        &["profiles", "refresh", "models.dev", "models.dev"],
    ] {
        let output = rig.run(&endpoint, words);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            report(&output).contains("ae profiles refresh"),
            "{output:?}"
        );
    }
    endpoint.idle();
    assert!(!rig.evidence().exists());
}

#[test]
fn absent_global_opt_in_and_project_opt_in_make_no_attempt() {
    let endpoint = Loopback::new();
    let rig = Rig::new("opt-in", "[profiles]\nplain = claude\n");
    for argv in [REFRESH, &["profiles", "refresh"]] {
        let output = rig.run(&endpoint, argv);
        let _ = stdout(&output);
        assert!(says_off(&report(&output)), "{output:?}");
        endpoint.idle();
        assert!(!rig.evidence().exists());
    }
    let project = rig.path().join(".ae");
    std::fs::create_dir(&project).expect("make project config directory");
    std::fs::write(project.join("config"), OPT_IN).expect("project opts in");
    let output = rig.run(&endpoint, REFRESH);
    let _ = stdout(&output);
    assert!(says_off(&report(&output)), "{output:?}");
    endpoint.idle();
    assert!(!rig.evidence().exists());
    std::fs::remove_file(rig.path().join("global.ini")).expect("remove global fixture");
    let output = rig.run(&endpoint, REFRESH);
    let _ = stdout(&output);
    assert!(says_off(&report(&output)), "{output:?}");
    assert!(!rig.path().join("global.ini").exists());
    assert!(!rig.evidence().exists());
    endpoint.idle();
    rig.config("[workspace]\nprofile_sources = epoch, aa\n");
    let output = rig.run(&endpoint, &["profiles", "refresh"]);
    let _ = stdout(&output);
    assert!(says_off(&report(&output)), "{output:?}");
    endpoint.idle();
    assert!(!rig.evidence().exists());
    // Adding the global models.dev word makes the case live.
    rig.config("[workspace]\nprofile_sources = epoch, models.dev, aa\n");
    let mut worker = start(&mut rig.command(&endpoint, &["profiles", "refresh"]));
    reply(
        endpoint.request(&mut worker),
        "200 OK",
        "",
        FIXTURE.as_bytes(),
    );
    let _ = stdout(&finish(worker));
    endpoint.idle();
    assert!(rig.cache().is_file());
}

#[test]
fn store_and_picture_keep_exact_cells_and_manual_facts() {
    const PROFILES: &str = r#"[clients]
studio = claude config_home=$HOME/.claude-studio
field = claude config_home=$HOME/.claude-field
[profiles]
author = studio --model claude-opus-5-5 --effort xhigh
twin = field --model claude-opus-5-5 --effort xhigh
high = claude --model claude-opus-5-5 --effort high
route = "opencode --model opencode-go/gemini-4-argon-contributor#high"
agy = agy --model gemini-4-argon-high
sol = codex -m gpt-6.2-sol -c model_reasoning_effort=high
[profile_notes]
author = good=build cost="subscription" speed="slow"
"#;
    let endpoint = Loopback::new();
    let config = format!("{OPT_IN}{PROFILES}");
    let rig = Rig::new("cells", &config);
    let cold = rig.picture(&endpoint);
    assert!(!cold.contains("Caliper-P2"), "{cold}");
    assert!(!rig.evidence().exists(), "picture is a reader");
    endpoint.idle();

    let _ = stdout(&rig.fetch(&endpoint, FIXTURE.as_bytes()));
    let stored = read_normalized_cache(&rig);
    let picture = rig.picture(&endpoint);
    assert_eq!(profile_order(&picture), profile_order(&cold), "{picture}");
    for (name, client) in [("author  ", "client=studio"), ("twin  ", "client=field")] {
        assert!(
            picture
                .lines()
                .any(|line| line.starts_with(name) && line.contains(client)),
            "{picture}"
        );
    }
    let author = block(&picture, "author");
    let twin = block(&picture, "twin");
    assert_caliper(&author);
    assert_caliper(&twin);
    assert!(has_cell(&author, "good for: build (manual"), "{author:?}");
    assert!(
        has_cell(&author, "subscription") && has_cell(&author, "list price"),
        "{author:?}"
    );
    assert!(has_cell(&author, "speed: \"slow\""), "{author:?}");
    assert!(has_cell(&twin, "good for: no statement"), "{twin:?}");
    let high = block(&picture, "high");
    assert!(
        has_cell(&high, "High-P2") && has_cell(&high, "with tools"),
        "{high:?}"
    );
    assert!(has_cell(&high, "undated"), "{high:?}");
    assert!(!has_cell(&high, "Caliper-P2"), "{high:?}");
    for name in ["route", "agy"] {
        assert!(has_cell(&block(&picture, name), "Canon-P2"), "{picture}");
    }
    for withheld in ["Unknown-Effort-P2", "Wrong-Namespace-P2", "Longer-Model-P2"] {
        assert!(!picture.contains(withheld), "{picture}");
    }
    assert!(has_cell(&block(&picture, "sol"), "unmatched"), "{picture}");
    assert_eq!(
        std::fs::read_to_string(rig.cache()).expect("cache after picture"),
        stored
    );
    assert_eq!(
        std::fs::read_to_string(rig.path().join("global.ini")).expect("config"),
        config
    );
    endpoint.idle();

    rig.config(PROFILES);
    let off = rig.picture(&endpoint);
    assert!(
        off.lines()
            .any(|line| line.contains("models.dev") && says_off(line)),
        "{off}"
    );
    for unavailable in ["Caliper-P2", "High-P2", "Canon-P2"] {
        assert!(!off.contains(unavailable), "{off}");
    }
    assert!(
        has_cell(&block(&off, "author"), "good for: build (manual"),
        "{off}"
    );
    let _ = stdout(&rig.run(&endpoint, REFRESH));
    assert_eq!(
        std::fs::read_to_string(rig.cache()).expect("cache while off"),
        stored
    );
    endpoint.idle();
    rig.config(&config);
    assert!(rig.picture(&endpoint).contains("Caliper-P2"));
    endpoint.idle();
}

#[test]
fn redirects_are_refused_and_proxy_variables_do_not_intercept_a_get() {
    let endpoint = Loopback::new();
    let redirect = Loopback::new();
    let proxy = Loopback::new();
    let rig = Rig::new("redirect", OPT_IN);
    let mut command = rig.command(&endpoint, REFRESH);
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        command.env(name, &proxy.url);
    }
    let mut worker = start(&mut command);
    let stream = endpoint.request(&mut worker);
    reply(
        stream,
        "302 Found",
        &format!("Location: {}\r\n", redirect.url),
        &[],
    );
    let output = finish(worker);
    let _ = stdout(&output);
    assert!(report(&output).contains("redirected"), "{output:?}");
    redirect.idle();
    proxy.idle();
    endpoint.idle();
}

#[test]
fn competing_refresh_does_not_wait_and_a_killed_worker_leaves_a_spent_attempt() {
    let endpoint = Loopback::new();
    let rig = Rig::new("reserve", OPT_IN);
    let mut first = start(&mut rig.command(&endpoint, REFRESH));
    let held = endpoint.request(&mut first);
    let reserved = std::fs::read_to_string(rig.cache()).expect("reservation is visible before GET");
    assert!(reserved.contains("\"reserved\""), "{reserved}");
    let competing = rig.run(&endpoint, REFRESH);
    let _ = stdout(&competing);
    endpoint.idle();
    assert!(first.try_wait().expect("held refresh alive").is_none());
    assert_eq!(
        std::fs::read_to_string(rig.cache()).expect("cache while held"),
        reserved
    );
    first
        .kill()
        .expect("kill worker after request and before result");
    assert!(!finish(first).status.success());
    drop(held);
    let retry = rig.run(&endpoint, REFRESH);
    let _ = stdout(&retry);
    assert!(report(&retry).contains("not due until"), "{retry:?}");
    assert_eq!(
        std::fs::read_to_string(rig.cache()).expect("crash ledger"),
        reserved
    );
    endpoint.idle();

    // Change the state root alone. The config, HOME and source are identical.
    let other = rig.path().join("other-state");
    std::fs::create_dir(&other).expect("second state root under the same HOME");
    let mut command = rig.command(&endpoint, REFRESH);
    command.env("AE_HOME", &other);
    let mut worker = start(&mut command);
    reply(
        endpoint.request(&mut worker),
        "200 OK",
        "",
        FIXTURE.as_bytes(),
    );
    let _ = stdout(&finish(worker));
    assert!(other.join("evidence/models.dev.json").is_file());
    assert_eq!(
        std::fs::read_to_string(rig.cache()).expect("first ledger"),
        reserved
    );
    endpoint.idle();
}

#[test]
fn a_429_persists_the_refusal_for_the_next_process() {
    let endpoint = Loopback::new();
    let rig = Rig::new("retry-after", OPT_IN);
    let mut worker = start(&mut rig.command(&endpoint, REFRESH));
    reply(
        endpoint.request(&mut worker),
        "429 Too Many Requests",
        "Retry-After: 28800\r\n",
        &[],
    );
    let output = finish(worker);
    let _ = stdout(&output);
    assert!(report(&output).contains("throttled"), "{output:?}");
    let before = std::fs::read(rig.cache()).expect("persistent throttle outcome");
    let retry = rig.run(&endpoint, REFRESH);
    let _ = stdout(&retry);
    assert!(report(&retry).contains("not due until"), "{retry:?}");
    assert_eq!(
        std::fs::read(rig.cache()).expect("same throttle outcome"),
        before
    );
    endpoint.idle();
}

#[test]
fn directory_and_cache_refusals_do_not_fetch_or_overwrite() {
    let endpoint = Loopback::new();
    let real = Rig::new("real-dir", "");
    real.private_evidence();
    let link_dir = Rig::new("link-dir", OPT_IN);
    symlink(real.evidence(), link_dir.evidence()).expect("linked evidence directory");
    let shared = Rig::new("shared-dir", OPT_IN);
    shared.private_evidence();
    std::fs::set_permissions(shared.evidence(), std::fs::Permissions::from_mode(0o755))
        .expect("make directory non-private");
    let link_cache = Rig::new("link-cache", OPT_IN);
    link_cache.private_evidence();
    // A corrupt target could mask link-following behind a parse refusal.
    // A client that follows this dangling link can mistake it for absence.
    symlink(real.cache(), link_cache.cache()).expect("dangling cache link");
    let dir_cache = Rig::new("dir-cache", OPT_IN);
    dir_cache.private_evidence();
    std::fs::create_dir(dir_cache.cache()).expect("cache is a directory");
    let fifo_cache = Rig::new("fifo-cache", OPT_IN);
    fifo_cache.private_evidence();
    mkfifo(&fifo_cache.cache());
    let damaged = Rig::new("damaged-cache", OPT_IN);
    damaged.private_evidence();
    std::fs::write(damaged.cache(), b"damaged record").expect("damaged cache bytes");

    for rig in [
        &link_dir,
        &shared,
        &link_cache,
        &dir_cache,
        &fifo_cache,
        &damaged,
    ] {
        let output = rig.run(&endpoint, REFRESH);
        assert_ne!(output.status.code(), Some(2), "{output:?}");
        let reason = report(&output);
        assert!(
            reason.contains("evidence") || reason.contains("models.dev"),
            "{reason}"
        );
        endpoint.idle();
    }
    assert!(
        std::fs::symlink_metadata(link_dir.evidence())
            .expect("directory link")
            .is_symlink()
    );
    assert!(
        std::fs::symlink_metadata(link_cache.cache())
            .expect("cache link")
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_dir(real.evidence())
            .expect("target directory")
            .count(),
        0
    );
    assert_eq!(
        std::fs::symlink_metadata(shared.evidence())
            .expect("shared mode")
            .mode()
            & 0o777,
        0o755
    );
    assert!(!shared.cache().exists());
    assert!(dir_cache.cache().is_dir());
    assert!(
        std::fs::symlink_metadata(fifo_cache.cache())
            .expect("preserved cache FIFO")
            .file_type()
            .is_fifo()
    );
    assert_eq!(
        std::fs::read(damaged.cache()).expect("damaged bytes unchanged"),
        b"damaged record"
    );

    // Give the same links a positive target. The reader still withholds it.
    let config = format!("{OPT_IN}{ONE_PROFILE}");
    real.config(&config);
    let _ = stdout(&real.fetch(&endpoint, FIXTURE.as_bytes()));
    assert!(real.picture(&endpoint).contains("Caliper-P2"));
    for rig in [&link_dir, &link_cache] {
        rig.config(&config);
        assert!(!rig.picture(&endpoint).contains("Caliper-P2"));
    }
    endpoint.idle();
}

/// A synthetic source-model object. The members we do not read carry ordinary
/// model metadata on the wire, so a body rejected for a row reaches that row.
fn source_body(rows: Vec<Value>) -> String {
    let id = "anthropic/claude-opus-5-5";
    Value::obj([(
        id,
        Value::obj([
            ("id", Value::str(id)),
            ("name", Value::str("Synthetic model")),
            ("benchmarks", Value::Arr(rows)),
        ]),
    )])
    .render()
}

fn cell(name: &str, field: &str, text: &str) -> Value {
    let mut row = vec![
        ("name", Value::str(name)),
        ("score", Value::Raw("47.125".to_owned())),
        ("variant", Value::str("xhigh")),
        ("metric", Value::str("accuracy")),
        (
            "source",
            Value::str("https://evidence.example/records/filter"),
        ),
    ];
    if let Some((_, value)) = row.iter_mut().find(|(key, _)| *key == field) {
        *value = Value::str(text);
    } else {
        row.push((field, Value::str(text)));
    }
    Value::obj(row)
}

const ONE_PROFILE: &str = "[profiles]\nplain = claude --model claude-opus-5-5 --effort xhigh\n";

#[test]
fn malformed_wire_bodies_are_all_or_nothing_at_the_five_percent_boundary() {
    let endpoint = Loopback::new();
    let config = format!("{OPT_IN}{ONE_PROFILE}");
    let good = cell("Retain-Control-P2A", "harness", "fixture");
    let bad = Value::obj([
        ("name", Value::str("Bad-Row-P2A")),
        ("source", Value::str("https://evidence.example/records/bad")),
        ("score", Value::Bool(false)),
    ]);
    let rows = |total: usize| {
        let mut rows = vec![bad.clone(), good.clone()];
        for i in 2..total {
            rows.push(cell(&format!("Filler-{i}"), "harness", "fixture"));
        }
        source_body(rows)
    };
    let body = rows(10);
    let fresh = source_body(vec![good.clone()]);
    // Duplicate within otherwise unused model metadata. The valid control reaches the adapter.
    let twice = fresh.replacen(
        "\"name\":\"Synthetic model\"",
        "\"name\":\"Synthetic model\",\"name\":\"Synthetic twin\"",
        1,
    );
    assert_ne!(twice, fresh);
    let mut invalid_utf8 = fresh.into_bytes();
    let index = invalid_utf8
        .iter()
        .position(|byte| *byte == b'R')
        .expect("control string");
    invalid_utf8[index] = 0xff;
    for (tag, body) in [
        ("bad-ratio", body.as_bytes()),
        ("dup-key", twice.as_bytes()),
        ("invalid-utf8", invalid_utf8.as_slice()),
    ] {
        let rig = Rig::new(tag, &config);
        let output = rig.fetch(&endpoint, body);
        let _ = stdout(&output);
        assert!(report(&output).contains("malformed"), "{output:?}");
        assert!(!rig.picture(&endpoint).contains("Retain-Control-P2A"));
        endpoint.idle();
    }

    let rig = Rig::new("exact-five", &config);
    let _ = stdout(&rig.fetch(&endpoint, rows(20).as_bytes()));
    let picture = rig.picture(&endpoint);
    assert!(picture.contains("Retain-Control-P2A"), "{picture}");
    assert!(!picture.contains("Bad-Row-P2A"), "{picture}");
    endpoint.idle();
}

#[test]
fn aa_origins_never_reach_the_cache_or_picture_but_whole_token_controls_do() {
    let mut rows = vec![
        cell(
            "Omit-host",
            "source",
            "https://artificialanalysis.ai/omit-host",
        ),
        cell(
            "Omit-subdomain",
            "source",
            "https://sub.ARTIFICIALANALYSIS.AI/omit-subdomain",
        ),
        cell("Omit-name aRtIfIcIaL aNaLySiS", "harness", "normal"),
        cell("Omit-end-X-AA", "harness", "normal"),
        cell("AA-X-Omit-start", "harness", "normal"),
        cell("Keep-BAAI", "harness", "normal"),
        cell("Keep-AAA", "harness", "normal"),
        cell(
            "Keep-citation-host",
            "source",
            "https://artificialanalysis.ai.example/keep",
        ),
    ];
    for (field, text) in [
        ("variant", "xhigh; Artificial Analysis"),
        ("harness", "Artificial Analysis"),
        ("dataset", "Artificial Analysis"),
        ("version", "Artificial Analysis"),
        ("metric", "Artificial Analysis"),
    ] {
        rows.push(cell(&format!("Omit-{field}"), field, text));
    }
    let endpoint = Loopback::new();
    let rig = Rig::new("aa-origin", &format!("{OPT_IN}{ONE_PROFILE}"));
    let _ = stdout(&rig.fetch(&endpoint, source_body(rows).as_bytes()));
    let store = std::fs::read_to_string(rig.cache()).expect("normalised records");
    let picture = rig.picture(&endpoint);
    for surface in [&store, &picture] {
        for kept in ["Keep-BAAI", "Keep-AAA", "Keep-citation-host"] {
            assert!(surface.contains(kept), "missing {kept}: {surface}");
        }
        assert!(!surface.contains("Omit-"), "{surface}");
    }
    endpoint.idle();
}

#[test]
fn vendor_text_is_inert_in_the_real_picture() {
    const HOSTILE: &str = "Visible-P2A\n[admission]\nx = roles=build\r\t\u{1b}]8;;https://evidence.example\u{7}\u{202e}\u{200b}\u{2028}\u{9b}";
    let body = source_body(vec![cell(HOSTILE, "harness", "fixture")]);
    let endpoint = Loopback::new();
    let rig = Rig::new("terminal", &format!("{OPT_IN}{ONE_PROFILE}"));
    let _ = stdout(&rig.fetch(&endpoint, body.as_bytes()));
    let picture = rig.picture(&endpoint);
    let row = block(&picture, "plain");
    let line = row
        .iter()
        .find(|line| line.contains("Visible-P2A"))
        .expect(&picture);
    for fact in ["[admission]", "x = roles=build", "47.125"] {
        assert!(line.contains(fact), "{line}");
    }
    for control in [
        '\r', '\t', '\u{1b}', '\u{7}', '\u{202e}', '\u{200b}', '\u{2028}', '\u{9b}',
    ] {
        assert!(!picture.contains(control), "{picture:?}");
        assert!(
            line.contains(&format!("\\u{{{:x}}}", u32::from(control))),
            "{line}"
        );
    }
    assert!(
        line.contains("\\u{a}") && !picture.contains("\n[admission]\n"),
        "{picture:?}"
    );
    endpoint.idle();
}
