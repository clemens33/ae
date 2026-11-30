//! #257 S3b1 acceptance: quota advice over stored observations.
//! Oracle: ruled S3b plan rev4, SHA-256
//! 61124231279883cf574f4ec87a473a6dea7c83d8df385423938abef32eafa859.
//! The fixture publishes vendor cache, rollout, history and session records.
//! Advice must correlate, judge and order them through its public entry.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private fixtures and stops on setup errors"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use ae::quota::history::{self, PolicyFacts, Row, Sample, Scope};
use ae::time::Timestamp;

const NOW: i64 = 2_000_030_000;
const SEEN: i64 = NOW - 60;
const HOUR: i64 = 3_600;
const LATER: i64 = NOW + 48 * HOUR;
const WEEK: (&str, u32) = ("weekly_all", 10_080);
const SCOPED: (&str, u32) = ("weekly_scoped", 10_080);
const SHORT: (&str, u32) = ("session", 300);
const INC: &str = "11111111-1111-4111-8111-111111111111";
const OFF: &str =
    "Quota not applied (ae quota shows it). A claimed or declared lab never gates rule 11.";
const LAB: &str = "A claimed or declared lab never gates rule 11.";
const CREDIT: &str = r#","credits":{"has_credits":true,"unlimited":false,"balance":"12"}"#;
const UNLIMITED: &str = r#","credits":{"has_credits":true,"unlimited":true,"balance":"0"}"#;
const EMPTY: &str = r#","credits":{"has_credits":false,"unlimited":false,"balance":"0"}"#;
const CAP: &str = r#","spend_control_reached":true"#;
const UNCAPPED: &str = r#","spend_control_reached":false"#;

struct Rig {
    _scratch: super::cli::OwnedScratch,
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
    sessions: PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let scratch = super::cli::OwnedScratch::root("pa", tag);
        let root = fs::canonicalize(scratch.path()).expect("canonical scratch");
        let home = root.join("home");
        let config = root.join("config");
        let sessions = root.join("sessions");
        fs::create_dir(&home).expect("home");
        fs::create_dir(&sessions).expect("sessions");
        Self {
            _scratch: scratch,
            root,
            home,
            config,
            sessions,
        }
    }

    fn clients(&self, tool: &str, clients: &[(&str, &str, &str)]) -> String {
        let mut text = String::from("[clients]\n");
        for &(name, dir, extra) in clients {
            let home = self.root.join(dir);
            fs::create_dir_all(&home).expect("client home");
            writeln!(
                text,
                "{name} = {tool} config_home={}{extra}",
                home.display()
            )
            .expect("client row");
        }
        text
    }

    fn configure(&self, clients: &str, rows: &str) {
        fs::write(&self.config, format!("{clients}{rows}\n")).expect("config");
    }

    fn claude(tag: &str, policy: &str) -> Self {
        let rig = Self::new(tag);
        rig.configure(
            &rig.clients("claude", &[("cc", "cc", "")]),
            &format!(
                "[profiles]\np = cc --model claude-opus-5-5 --effort high\n\
                 [admission]\np = roles=build {policy}"
            ),
        );
        rig
    }

    fn codex(tag: &str, extra: &str) -> Self {
        let rig = Self::new(tag);
        rig.configure(
            &rig.clients("codex", &[("cx", "cx", extra)]),
            "[profiles]\np = cx --model gpt-6.2-sol -c model_reasoning_effort=high\n\
             [admission]\np = roles=build",
        );
        rig
    }

    fn cache(&self, dir: &str, observed: i64, windows: &[Window<'_>]) {
        let limits = windows
            .iter()
            .map(Window::json)
            .collect::<Vec<_>>()
            .join(",");
        fs::write(
            self.root.join(dir).join(".claude.json"),
            format!(
                r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{},"utilization":{{"limits":[{limits}]}}}}}}"#,
                observed * 1_000
            ),
        ).expect("cache");
    }

    // Stamp old raw points in the exact account and reset instance. The
    // current cache is the endpoint. The PACE table is built by the real reader.
    fn history(&self, dir: &str, points: &[(Window<'_>, i64, &str)]) {
        let name = format!("hist-{dir}");
        let session = self.sessions.join(&name);
        let path = session.join("quota-history");
        fs::create_dir_all(&path).expect("history directory");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("history mode");
        fs::write(
            session.join("meta"),
            format!("session={name}\nsession_id={INC}\n"),
        )
        .expect("history meta");
        let home = self.root.join(dir);
        let scope = Scope {
            tool: "claude".to_owned(),
            source: home.join(".claude.json").display().to_string(),
            account: Some(home.display().to_string()),
        };
        let mut days = std::collections::BTreeMap::<String, String>::new();
        for &(window, ago, old) in points {
            let observed_at = SEEN - ago;
            let collected_at = observed_at + 10;
            let sample = Sample {
                producer: name.clone(),
                incarnation: INC.to_owned(),
                collected_at,
                scope: scope.clone(),
                bucket: window.key.0.to_owned(),
                qualifier: window.model.map(str::to_owned),
                window_minutes: Some(window.key.1),
                resets_at: window.reset.expect("history reset"),
                observed_at,
                raw: old.to_owned(),
                effective: format!("{:.6}", old.parse::<f64>().expect("raw point")),
                derivation: "raw".to_owned(),
                policy: PolicyFacts {
                    version: 1,
                    manual_resets: None,
                    credits: "unreported".to_owned(),
                    spend_cap: None,
                },
            };
            let day = days.entry(utc_day(collected_at)).or_default();
            day.push_str(&history::render(&Row::Sample(sample)));
            day.push('\n');
        }
        for (day, text) in days {
            let file = path.join(format!("{day}.jsonl"));
            fs::write(&file, text).expect("history day");
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600))
                .expect("history day mode");
        }
    }

    fn rollout(&self, dir: &str, index: u32, profile: &str, records: &[String]) -> PathBuf {
        // The UUID stamp is 2033-05-18, the same UTC day as NOW.
        let id = format!("01d1aadc-f500-7352-ade3-{index:012x}");
        let session = self.sessions.join(format!("rollout-{index}"));
        fs::create_dir_all(&session).expect("rollout session");
        let home = self.root.join(dir);
        fs::write(
            session.join("meta"),
            format!(
                "schema=2\nseat.main=lead\nprofile.main={profile}\nharness_session.main={id}\n\
                 agent_bin.main=codex\nconfig_home.main={}\n",
                home.display()
            ),
        )
        .expect("rollout meta");
        let day = home.join("sessions").join(utc_day(NOW).replace('-', "/"));
        fs::create_dir_all(&day).expect("rollout day");
        let path = day.join(format!("rollout-test-{id}.jsonl"));
        fs::write(&path, records.join("\n") + "\n").expect("rollout");
        path
    }

    #[track_caller]
    fn report(&self, tail: &[&str]) -> String {
        self.report_at(tail, NOW)
    }

    #[track_caller]
    fn report_at(&self, tail: &[&str], now: i64) -> String {
        let words = ["--for", "build"]
            .into_iter()
            .chain(tail.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let ask = ae::advice::parse_args(&words).expect("public profiles arguments");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let inputs = ae::quota::Inputs {
            home: Some(&self.home),
            global: Some(&self.config),
            local: None,
            sessions: Some(&self.sessions),
            now,
        };
        let code =
            ae::advice::run(&inputs, &ask, &mut out, &mut err).expect("public profiles advice");
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
        String::from_utf8(out).expect("UTF-8 report")
    }
}

fn utc_day(epoch: i64) -> String {
    Timestamp::from_epoch(epoch)
        .to_string()
        .split('T')
        .next()
        .expect("UTC date")
        .to_owned()
}

#[derive(Clone, Copy)]
struct Window<'a> {
    key: (&'a str, u32),
    model: Option<&'a str>,
    percent: &'a str,
    reset: Option<i64>,
}

impl Window<'_> {
    fn json(&self) -> String {
        let kind = self.key.0;
        let percent = self.percent;
        let reset = self.reset.map_or_else(
            || "null".to_owned(),
            |at| format!("\"{}\"", Timestamp::from_epoch(at)),
        );
        let scope = self.model.map_or_else(
            || "null".to_owned(),
            |model| format!(r#"{{"model":{{"display_name":"{model}"}}}}"#),
        );
        format!(r#"{{"kind":"{kind}","percent":{percent},"resets_at":{reset},"scope":{scope}}}"#)
    }
}

fn window<'a>(key: (&'a str, u32), percent: &'a str, reset: i64) -> Window<'a> {
    Window {
        key,
        model: None,
        percent,
        reset: Some(reset),
    }
}

fn scoped<'a>(model: &'a str, percent: &'a str, reset: i64) -> Window<'a> {
    Window {
        model: Some(model),
        ..window(SCOPED, percent, reset)
    }
}

fn event(at: i64, short: &str, week: &str, extra: &str) -> String {
    codex_event(at, 300, short, week, extra)
}

fn codex_event(at: i64, minutes: u32, primary: &str, week: &str, extra: &str) -> String {
    let at = Timestamp::from_epoch(at);
    let short_reset = NOW + HOUR;
    format!(
        r#"{{"timestamp":"{at}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","plan_type":"pro","primary":{{"used_percent":{primary},"window_minutes":{minutes},"resets_at":{short_reset}}},"secondary":{{"used_percent":{week},"window_minutes":10080,"resets_at":{LATER}}}{extra}}}}}}}"#
    )
}

fn candidates(view: &str) -> Vec<&str> {
    view.lines()
        .filter_map(|line| line.strip_prefix("candidate ")?.split_whitespace().nth(1))
        .collect()
}

#[track_caller]
fn entry<'a>(view: &'a str, name: &str, admitted: bool) -> &'a str {
    let is_entry = |line: &str| line.starts_with("candidate ") || line.starts_with("excluded ");
    let matches = |line: &str| {
        if admitted {
            line.strip_prefix("candidate ")
                .and_then(|rest| rest.split_whitespace().nth(1))
                == Some(name)
        } else {
            line.strip_prefix("excluded ")
                .and_then(|rest| rest.split_once(':'))
                .is_some_and(|(found, _)| found == name)
        }
    };
    let mut entries = view.split_inclusive('\n');
    let mut start = 0;
    let first = entries
        .find(|line| {
            if matches(line) {
                true
            } else {
                start += line.len();
                false
            }
        })
        .unwrap_or_else(|| {
            panic!(
                "missing {} row for {name}:\n{view}",
                if admitted { "candidate" } else { "excluded" }
            )
        });
    assert_eq!(candidates(view).contains(&name), admitted, "{view}");
    let len = first.len()
        + entries
            .take_while(|line| !is_entry(line) && !line.starts_with("note: "))
            .map(str::len)
            .sum::<usize>();
    &view[start..start + len]
}

#[track_caller]
fn has(text: &str, word: &str) {
    assert!(text.contains(word), "expected {word:?}:\n{text}");
}

#[track_caller]
fn lacks(text: &str, word: &str) {
    assert!(!text.contains(word), "unexpected {word:?}:\n{text}");
}

#[track_caller]
fn moved_from(entry: &str, rule: &str, old: &str) {
    let reason = entry.lines().find(|line| {
        line.contains(rule)
            && line
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == old)
    });
    assert!(
        reason.is_some(),
        "expected {rule} to name old place {old}:\n{entry}"
    );
}

#[test]
fn step_and_park_use_the_exact_weekly_thresholds() {
    let rig = Rig::claude("thresholds", "");
    for (raw, admitted, step) in [
        ("79.9", true, false),
        ("80", true, true),
        ("94.9", true, true),
        ("95", false, false),
    ] {
        rig.cache(
            "cc",
            SEEN,
            &[window(WEEK, raw, LATER), window(SHORT, "99.9", NOW + HOUR)],
        );
        let view = rig.report(&[]);
        has(
            &view,
            &format!(
                "Quota: stored readings at {}; no vendor is asked; a pane's usage-limit line is not read.",
                Timestamp::from_epoch(NOW)
            ),
        );
        has(&view, LAB);
        let row = entry(&view, "p", admitted);
        has(row, &format!("{raw}%"));
        assert_eq!(row.contains("80% step: lower effort first"), step, "{view}");
        assert_eq!(row.contains("parked: weekly_all"), !admitted, "{view}");
        lacks(row, "exhausted");
    }
}

#[test]
fn any_fresh_applicable_window_can_stop_at_one_hundred() {
    let rig = Rig::claude("short-stop", "");
    rig.cache(
        "cc",
        SEEN,
        &[window(WEEK, "20", LATER), window(SHORT, "100", NOW + HOUR)],
    );
    let view = rig.report(&[]);
    let row = entry(&view, "p", false);
    for word in ["exhausted", "session", "100%"] {
        has(row, word);
    }
    lacks(row, "parked");
    let rig = Rig::codex("month-stop", "");
    rig.rollout("cx", 1, "p", &[codex_event(SEEN, 43_200, "100", "20", "")]);
    let view = rig.report(&[]);
    has(entry(&view, "p", false), "exhausted");
}

#[test]
fn stale_and_unorderable_rows_remain_usable() {
    let rig = Rig::claude("fresh", "");
    for (seen, reset, reason) in [
        (NOW - 900, Some(LATER), "parked: weekly_all"),
        (NOW - 901, Some(LATER), "stale weekly_all 96%"),
        (NOW - 3 * HOUR, Some(LATER), "stale weekly_all 96%"),
        (NOW + 299, Some(LATER), "parked: weekly_all"),
        (NOW + 300, Some(LATER), "quota unknown"),
        (SEEN, Some(NOW), "quota unknown"),
        (SEEN, None, "quota unknown"),
    ] {
        rig.cache(
            "cc",
            seen,
            &[Window {
                reset,
                ..window(WEEK, "96", LATER)
            }],
        );
        let view = rig.report(&[]);
        let row = entry(&view, "p", !reason.starts_with("parked"));
        has(row, reason);
        lacks(row, "exception BURN");
        if reason.starts_with("stale") {
            has(row, "ae quota refreshes it");
            has(row, "resets in");
            has(row, "unknown, usable");
        }
        if reason == "quota unknown" {
            has(row, ": usable, no reason to spend faster");
        }
        if seen == NOW - 3 * HOUR {
            has(row, "3h old");
        }
    }
}

#[test]
fn a_model_window_needs_positive_option_evidence_to_exclude() {
    let rig = Rig::new("models");
    rig.configure(
        &rig.clients("claude", &[("cc", "cc", "")]),
        "[profiles]\nmatched = cc --model claude-fable-5-1\nother = cc --model claude-opus-5-5\n\
         declared = cc\nafter = cc -- --model claude-fable-5-1\n\
         [admission]\nmatched = roles=build\nother = roles=build\n\
         declared = roles=build model=claude-fable-5-1\nafter = roles=build",
    );
    for (raw, reason) in [("96", "parked"), ("100", "exhausted")] {
        rig.cache("cc", SEEN, &[scoped("Fable", raw, LATER)]);
        let view = rig.report(&[]);
        let row = entry(&view, "matched", false);
        has(row, reason);
        has(row, "weekly_scoped");
        lacks(entry(&view, "other", true), "may bind");
        has(entry(&view, "declared", true), "may bind");
        has(entry(&view, "after", true), "may bind");
    }
}

#[test]
fn a_recorded_rollout_owner_does_not_rebind_a_configured_account() {
    let rig = Rig::codex("rebound", "");
    // Both historical seats say p. The old login must not hide a current
    // PARK, and its later exhaustion must not park a healthy current login.
    rig.rollout("old-cx", 1, "p", &[event(SEEN + 1, "10", "10", "")]);
    rig.rollout("cx", 2, "p", &[event(SEEN, "10", "96", "")]);
    has(entry(&rig.report(&[]), "p", false), "parked");
    rig.rollout("old-cx", 1, "p", &[event(SEEN + 1, "10", "100", "")]);
    rig.rollout("cx", 2, "p", &[event(SEEN, "10", "79", "")]);
    has(entry(&rig.report(&[]), "p", true), "79%");
}

#[test]
fn an_approved_pair_judges_the_override_account_and_keeps_its_project_hold() {
    let rig = Rig::new("client-pair");
    rig.configure(
        &rig.clients("claude", &[("cc", "cc", ""), ("alternate", "alt", "")]),
        "[profiles]\np = cc --model claude-opus-5-5 --effort high\n\
         [admission]\np = roles=build\n[client_pairs]\np = alternate",
    );
    rig.cache("cc", SEEN, &[window(WEEK, "98", LATER)]);
    rig.cache("alt", SEEN, &[window(WEEK, "31", LATER)]);
    let view = rig.report(&[]);
    has(entry(&view, "p", false), "parked");
    has(entry(&view, "p@alternate", true), "31%");

    let overlay = rig.root.join("overlay");
    fs::write(&overlay, "[admission]\np = hold=\"wait for project\"\n").expect("project hold");
    session(&rig, &rig.config, &overlay, None);
    let view = rig.report(&["--session", "target"]);
    has(entry(&view, "p@alternate", false), "wait for project");
}

fn session(rig: &Rig, global: &Path, overlay: &Path, pin: Option<&str>) {
    let target = rig.sessions.join("target");
    let origin = rig.root.join("origin");
    fs::create_dir_all(&target).expect("session");
    fs::create_dir_all(origin.join(".ae")).expect("origin");
    let pin = pin.map_or_else(String::new, |value| format!("quota={value}\n"));
    fs::write(
        target.join("meta"),
        format!(
            "session=target\nconfig={}\norigin={}\nlocal_config={}\n{pin}",
            global.display(),
            origin.display(),
            overlay.display()
        ),
    )
    .expect("session record");
}

#[test]
fn quota_uses_recorded_global_and_start_overlay_with_pin_precedence() {
    let rig = Rig::claude("quota-pin", "");
    let clients = rig.clients("claude", &[("cc", "recorded", "")]);
    let recorded = rig.root.join("recorded.ini");
    fs::write(
        &recorded,
        format!(
            "{clients}[profiles]\np = cc --model claude-opus-5-5\n\
             [admission]\np = roles=build\n[workspace]\nquota = on\n"
        ),
    )
    .expect("recorded global");
    rig.cache("cc", SEEN, &[window(WEEK, "20", LATER)]);
    rig.cache("recorded", SEEN, &[window(WEEK, "96", LATER)]);
    let overlay = rig.root.join("overlay");
    fs::write(&overlay, "[workspace]\nquota = off\n").expect("start overlay");
    session(&rig, &recorded, &overlay, None);
    fs::write(
        rig.root.join("origin/.ae/config"),
        "[workspace]\nquota = on\n",
    )
    .expect("spawn layer");
    let args = ["--session", "target"];

    let view = rig.report(&args);
    assert_eq!(view.lines().nth(2), Some(OFF), "{view}");
    entry(&view, "p", true);
    session(&rig, &recorded, &overlay, Some("on"));
    has(
        entry(&rig.report(&args), "p", false),
        "parked: weekly_all 96%",
    );
    session(&rig, &recorded, &overlay, Some("off"));
    fs::write(&overlay, "[workspace]\nquota = on\n").expect("on overlay");
    let view = rig.report(&args);
    assert_eq!(view.lines().nth(2), Some(OFF), "{view}");
    entry(&view, "p", true);
    has(entry(&rig.report(&[]), "p", true), "20%");
}

#[test]
fn quota_off_leaves_the_exact_old_header_but_a_matching_vendor_block_still_stops() {
    let rig = Rig::new("vendorblock");
    rig.configure(
        "[clients]\nopencode = opencode\n",
        "[workspace]\nquota = off\n[profiles]\ncop = opencode --model github-copilot/gpt-6.1-sol\n\
         other = opencode --model opencode-go/deepseek-v4-flash\n\
         [admission]\ncop = roles=build\nother = roles=build",
    );
    let blocked = rig.root.join("vendorblock");
    fs::create_dir(&blocked).expect("block dir");
    let path = blocked.join("provider-github-copilot.rec");
    fs::write(
        &path,
        format!(
            "version=1\ntool=opencode\nclient=opencode\nprovider=github-copilot\nsince={SEEN}\n\
             kind=account\nseat=fixture\nreason=monthly quota exhausted\n"
        ),
    )
    .expect("vendor block");
    let view = rig.report(&[]);
    assert_eq!(view.lines().nth(2), Some(OFF), "{view}");
    let row = entry(&view, "cop", false);
    has(row, "vendor block provider-github-copilot (account since");
    has(row, "ae quota clear provider-github-copilot");
    entry(&view, "other", true);
    fs::write(path, "damaged").expect("damage block");
    assert_eq!(candidates(&rig.report(&[])), ["cop", "other"]);
}

#[test]
fn antigravity_unknown_explains_its_other_process_and_leaves_order_alone() {
    let rig = Rig::new("agy");
    rig.configure(
        "[clients]\nagy = agy\n",
        "[profiles]\nfirst = agy\nsecond = agy\n\
         [admission]\nfirst = roles=build\nsecond = roles=build",
    );
    let view = rig.report(&[]);
    assert_eq!(candidates(&view), ["first", "second"], "{view}");
    has(&view, "ae quota shows it, this command cannot");
    lacks(&view, "exception");
}

#[test]
fn an_equal_healthy_reading_defeats_stop_but_the_worse_weekly_still_parks() {
    let rig = Rig::codex("weekly-tie", "");
    rig.rollout("cx", 1, "p", &[event(SEEN, "20", "100", "")]);
    rig.rollout("cx", 2, "p", &[event(SEEN, "20", "94", "")]);
    let view = rig.report(&[]);
    let row = entry(&view, "p", false);
    has(row, "parked");
    has(row, "100%");
    lacks(row, "exhausted");
    lacks(row, "--burn would lift");
    rig.rollout("cx", 2, "p", &[event(SEEN + 1, "20", "94", "")]);
    has(entry(&rig.report(&[]), "p", true), "94%");
}

#[test]
fn burn_needs_the_flag_and_accepts_only_its_exact_reset_band() {
    let rig = Rig::claude("burn-band", "");
    for (left, lift) in [
        (900, false),
        (901, true),
        (2 * HOUR, true),
        (2 * HOUR + 1, false),
    ] {
        let reset = NOW + left;
        rig.cache("cc", SEEN, &[window(WEEK, "96", reset)]);
        let stop_at = Timestamp::from_epoch(reset - 900).to_string();
        let plain = rig.report(&[]);
        let parked = entry(&plain, "p", false);
        has(parked, "parked");
        assert_eq!(
            parked.contains("--burn would lift it until"),
            lift,
            "{plain}"
        );
        if lift {
            has(parked, &stop_at);
        }
        let burn = rig.report(&["--burn"]);
        let row = entry(&burn, "p", lift);
        assert_eq!(row.contains("exception BURN"), lift, "{burn}");
        if lift {
            has(row, &stop_at);
            has(row, "queued useful work only; stop on a usage-limit line");
        }
    }
    let reset = NOW + HOUR;
    rig.cache("cc", SEEN, &[window(WEEK, "96", reset)]);
    let initial = rig.report(&["--burn"]);
    has(entry(&initial, "p", true), "exception BURN");
    let view = rig.report_at(&["--burn"], reset);
    let row = entry(&view, "p", true);
    has(row, "quota unknown");
    lacks(row, "exception BURN");
}

#[test]
fn every_parking_window_binds_burn_until_the_earliest_deadline() {
    let rig = Rig::claude("burn-all", "");
    let week = window(WEEK, "96", NOW + 90 * 60);
    let opus = scoped("Opus", "97", NOW + HOUR);
    rig.cache("cc", SEEN, &[week, opus]);
    let view = rig.report(&["--burn"]);
    let row = entry(&view, "p", true);
    has(row, "exception BURN");
    has(row, &Timestamp::from_epoch(NOW + 45 * 60).to_string());
    for extra in [
        scoped("Opus", "97", NOW + 2 * HOUR + 1),
        scoped("unrecognized family", "97", NOW + HOUR),
        window(SHORT, "null", NOW + HOUR),
        window(SHORT, "100", NOW + HOUR),
    ] {
        rig.cache("cc", SEEN, &[week, extra]);
        let view = rig.report(&["--burn"]);
        let row = entry(&view, "p", false);
        lacks(row, "exception BURN");
        lacks(row, "--burn would lift");
        if extra.percent == "100" {
            has(row, "exhausted");
        } else {
            has(row, "parked");
        }
    }
}

#[test]
fn near_reset_requires_all_step_windows_to_be_in_the_band() {
    let rig = Rig::claude("near-reset", "");
    let all = window(WEEK, "80", NOW + 12 * HOUR);
    let here = scoped("Opus", "81", NOW + 6 * HOUR);
    let elsewhere = scoped("Fable", "94", LATER);
    rig.cache("cc", SEEN, &[all, here, elsewhere]);
    rig.history("cc", &[(all, 8 * HOUR, "80"), (here, 8 * HOUR, "81")]);
    let view = rig.report(&[]);
    let row = entry(&view, "p", true);
    has(row, "exception NEAR RESET: 80% step lifted");
    lacks(row, "80% step: lower effort first");

    let late = scoped("Opus", "81", NOW + 12 * HOUR + 1);
    rig.cache("cc", SEEN, &[all, late, elsewhere]);
    rig.history("cc", &[(all, 8 * HOUR, "80"), (late, 8 * HOUR, "81")]);
    let view = rig.report(&[]);
    let row = entry(&view, "p", true);
    has(row, "80% step: lower effort first");
    lacks(row, "NEAR RESET");
}

#[test]
fn a_pace_rate_equal_to_the_reset_is_safe_but_a_forecast_before_it_is_advice() {
    let rig = Rig::claude("pace-eta", "");
    // 60 -> 80 in exactly 8 h is 2.5 pp/h, so the remaining 20 takes 8 h.
    for (left, safe) in [(8 * HOUR, true), (8 * HOUR + 1, false)] {
        let week = window(WEEK, "80", NOW + left);
        rig.cache("cc", SEEN, &[week]);
        rig.history("cc", &[(week, 8 * HOUR, "60")]);
        let view = rig.report(&[]);
        let row = entry(&view, "p", true);
        assert_eq!(row.contains("exception NEAR RESET"), safe, "{view}");
        assert_eq!(
            row.contains("80% step: lower effort first"),
            !safe,
            "{view}"
        );
        if !safe {
            has(row, "PACE forecast weekly_all");
            has(row, "a forecast, never a stop");
        }
    }
}

#[test]
fn unknown_pace_and_disputed_reset_instances_cannot_lift_the_step() {
    let rig = Rig::claude("pace-tie", "");
    let week = window(WEEK, "80", NOW + 8 * HOUR);
    rig.cache("cc", SEEN, &[week]);
    let view = rig.report(&[]);
    let row = entry(&view, "p", true);
    has(row, "80% step: lower effort first");
    lacks(row, "NEAR RESET");

    rig.history("cc", &[(week, 8 * HOUR, "80")]);
    let view = rig.report(&[]);
    has(entry(&view, "p", true), "exception NEAR RESET");
    // Same key, percent and stamp; the resets differ by a whole hour.
    rig.cache("cc", SEEN, &[week, window(WEEK, "80", NOW + 9 * HOUR)]);
    let view = rig.report(&[]);
    let row = entry(&view, "p", true);
    has(row, "80% step: lower effort first");
    lacks(row, "NEAR RESET");
}

#[test]
fn use_it_lifts_sparing_at_its_two_exact_bands() {
    let rig = Rig::claude("use-band", "use=sparing");
    for (raw, hours, seconds, allowed) in [
        ("50", 36, 0, true),
        ("50.1", 36, 0, false),
        ("50", 36, 1, false),
        ("70", 12, 0, true),
        ("70.1", 12, 0, false),
        ("70", 12, 1, false),
    ] {
        let week = window(WEEK, raw, NOW + hours * HOUR + seconds);
        rig.cache("cc", SEEN, &[week]);
        rig.history("cc", &[(week, 8 * HOUR, raw)]);
        let view = rig.report(&[]);
        let row = entry(&view, "p", allowed);
        if allowed {
            has(row, "USE IT");
            lacks(row, "class ordinary is not reserved");
        } else {
            has(row, "use=sparing: class ordinary is not reserved");
            lacks(row, "USE IT");
        }
    }
}

#[test]
fn use_it_uses_all_applicable_windows_and_leaves_independent_policy_blocks() {
    let rig = Rig::new("use-order");
    rig.configure(
        &rig.clients("claude", &[("cc", "cc", ""), ("other", "other", "")]),
        "[profiles]\nregular = other --model claude-sonnet-5-5 --effort high\n\
         sparing = cc --model claude-opus-5-5 --effort high\n\
         held = cc --model claude-opus-5-5 --effort high\n\
         restricted = cc --model claude-opus-5-5 --effort high\n\
         privacy = cc --model claude-opus-5-5 --effort high\n\
         [roles]\nbuild = regular, sparing, held, restricted, privacy\n\
         [admission]\nregular = roles=build\nsparing = roles=build use=sparing\n\
         held = roles=build use=sparing hold=\"keep this held\"\n\
         restricted = roles=build use=sparing explicit_efforts=high\n\
         privacy = roles=build use=sparing data=private",
    );
    let week = window(WEEK, "45", NOW + 12 * HOUR);
    let short = window(SHORT, "40", NOW + HOUR);
    rig.cache("cc", SEEN, &[week, short]);
    rig.history("cc", &[(week, 8 * HOUR, "45")]);
    let view = rig.report(&[]);
    has(entry(&view, "sparing", false), "use=sparing");

    rig.history("cc", &[(week, 8 * HOUR, "45"), (short, 40 * 60, "40")]);
    let view = rig.report(&[]);
    assert_eq!(candidates(&view), ["sparing", "regular"], "{view}");
    let row = entry(&view, "sparing", true);
    moved_from(row, "USE IT", "2");
    let order = view
        .lines()
        .find(|line| line.starts_with("Order:"))
        .expect("order line");
    has(order, "USE IT");
    // The same PACE evidence lifts sparing while independent holds stand.
    let held = entry(&view, "held", false);
    has(held, "keep this held");
    lacks(held, "class ordinary is not reserved");
    let restricted = entry(&view, "restricted", false);
    has(restricted, "effort high is explicit-only");
    lacks(restricted, "class ordinary is not reserved");
    let privacy = entry(&view, "privacy", false);
    has(privacy, "session data class unknown");
    lacks(privacy, "class ordinary is not reserved");

    let other_week = scoped("Opus", "71", NOW + 12 * HOUR);
    rig.cache("cc", SEEN, &[week, short, other_week]);
    rig.history(
        "cc",
        &[
            (week, 8 * HOUR, "45"),
            (short, 40 * 60, "40"),
            (other_week, 8 * HOUR, "71"),
        ],
    );
    let view = rig.report(&[]);
    has(entry(&view, "sparing", false), "use=sparing");
}

#[test]
fn a_stale_older_window_yields_but_incomplete_current_evidence_cannot_lift() {
    let rig = Rig::codex("old-keys", " manual_resets=1");
    // BURN is not the only way to exercise completeness. CREDITS needs no
    // PACE and a superseded stale rollout must not poison that proof.
    rig.rollout("cx", 1, "p", &[event(NOW - 3 * HOUR, "10", "99", "")]);
    rig.rollout("cx", 2, "p", &[event(SEEN, "10", "98", CREDIT)]);
    let view = rig.report(&[]);
    has(entry(&view, "p", true), "exception CREDITS");
    let damaged = rig.rollout("cx", 3, "p", &[event(SEEN, "10", "98", "")]);
    fs::remove_file(&damaged).expect("replace recorded rollout");
    fs::create_dir(damaged).expect("unreadable rollout entry");
    let view = rig.report(&[]);
    let row = entry(&view, "p", true);
    // The ordinary manual reset remains in force: 98/2 = 49%, even though
    // the scan cannot grant credit relief. The shown weekly must not park.
    has(row, "49%");
    lacks(row, "exception CREDITS");
    lacks(row, "USE IT");
}

#[test]
fn credit_relief_uses_shown_weekly_in_its_words_and_does_not_reorder() {
    let rig = Rig::new("credit-order");
    rig.configure(
        &rig.clients("codex", &[("cx", "cx", ""), ("plain", "plain", "")]),
        "[profiles]\ncredit = cx --model gpt-6.2-sol -c model_reasoning_effort=high\n\
         plain = plain --model gpt-6.2-sol -c model_reasoning_effort=high\n\
         [roles]\nbuild = credit, plain\n[admission]\ncredit = roles=build\nplain = roles=build",
    );
    rig.rollout("cx", 1, "credit", &[event(SEEN, "10", "97", CREDIT)]);
    rig.rollout("plain", 2, "plain", &[event(SEEN, "10", "79", "")]);
    let view = rig.report(&[]);
    assert_eq!(candidates(&view), ["credit", "plain"], "{view}");
    let row = entry(&view, "credit", true);
    for word in [
        "exception CREDITS: weekly 97% runs on credits",
        "default credit rule: another scope with window headroom first",
        "codex credits (2026-11-11)",
        "complex navigation and gates",
        "about one in three ordinary reviews",
        "chores elsewhere",
    ] {
        has(row, word);
    }
    lacks(row, "80% step");
    lacks(row, "USE IT");
    lacks(row, "SPREAD");
    rig.rollout("cx", 1, "credit", &[event(SEEN, "10", "100", UNLIMITED)]);
    let view = rig.report(&[]);
    assert_eq!(candidates(&view), ["credit", "plain"], "{view}");
    has(entry(&view, "credit", true), "credits unlimited");
}

#[test]
fn stale_contested_revoked_and_incomplete_credit_claims_supply_no_relief() {
    let rig = Rig::codex("credit-proof", "");
    for (stamp, old, second) in [
        (NOW - 901, CREDIT, ""),
        (NOW - 901, UNLIMITED, ""),
        (SEEN, CREDIT, EMPTY),
        (SEEN, UNLIMITED, EMPTY),
        (SEEN - 1, CREDIT, EMPTY),
    ] {
        rig.rollout("cx", 1, "p", &[event(stamp, "10", "97", old)]);
        rig.rollout("cx", 2, "p", &[event(SEEN, "10", "97", second)]);
        let view = rig.report(&[]);
        let row = entry(&view, "p", false);
        has(row, "parked");
        lacks(row, "exception CREDITS");
    }
    // A read error vetoes relief even when it is the only obstacle. A proven
    // 97% weekly remains sufficient for PARK.
    rig.rollout("cx", 1, "p", &[event(SEEN, "10", "97", CREDIT)]);
    let damaged = rig.rollout("cx", 2, "p", &[event(SEEN, "10", "97", "")]);
    fs::remove_file(&damaged).expect("replace recorded rollout");
    fs::create_dir(damaged).expect("unreadable rollout entry");
    let view = rig.report(&[]);
    let row = entry(&view, "p", false);
    has(row, "parked");
    has(row, "credit relief unproven: incomplete scan");

    rig.rollout("cx", 1, "p", &[event(SEEN, "100", "70", CREDIT)]);
    let view = rig.report(&[]);
    let row = entry(&view, "p", false);
    has(row, "exhausted");
    lacks(row, "exception CREDITS");
}

#[test]
fn spend_cap_uses_its_own_clock_ties_and_the_latest_clear() {
    let rig = Rig::codex("cap-clock", "");
    for (stamp, opposite, want_stop, stale) in [
        (NOW - 900, None, true, false),
        (NOW - 901, None, false, true),
        (NOW - 3 * HOUR, None, false, true),
        (SEEN, Some(SEEN), false, false),
        (SEEN, Some(SEEN + 1), false, false),
        (SEEN, Some(SEEN - 1), true, false),
    ] {
        rig.rollout("cx", 1, "p", &[event(stamp, "10", "70", CAP)]);
        let at = opposite.unwrap_or(SEEN);
        let extra = if opposite.is_some() { UNCAPPED } else { "" };
        rig.rollout("cx", 2, "p", &[event(at, "10", "70", extra)]);
        let view = rig.report(&[]);
        let row = entry(&view, "p", !want_stop);
        if want_stop || stale {
            has(row, "spend cap");
        }
        if stale {
            has(row, "ae quota refreshes it");
        }
        if stamp == NOW - 3 * HOUR {
            has(row, "3h ago");
        }
        lacks(row, "parked");
        lacks(row, "exhausted");
    }
}

#[test]
fn spread_uses_the_lowest_judged_weekly_rate_and_preserves_other_model_slots() {
    let rig = Rig::new("spread");
    rig.configure(
        &rig.clients("claude", &[("a", "a", " manual_resets=1"), ("b", "b", ""), ("m", "m", ""), ("u", "u", "")]),
        "[profiles]\nfront = b --model claude-opus-5-5 --effort high\n\
         middle = m --model claude-sonnet-5-5 --effort high\n\
         unknown = u --model claude-opus-5-5 --effort high\n\
         back = a --model claude-opus-5-5 --effort high\n\
         [roles]\nbuild = front, middle, unknown, back\n\
         [admission]\nfront = roles=build\nmiddle = roles=build\nunknown = roles=build\nback = roles=build",
    );
    // front: (100−85)/18 = .83. back: (100−40)/48 = 1.25,
    // using the manual reset. The raw number would give .42.
    rig.cache("b", SEEN, &[window(WEEK, "85", NOW + 18 * HOUR)]);
    let all = window(WEEK, "80", LATER);
    rig.cache(
        "a",
        SEEN,
        &[all, scoped("Other unidentified family", "30", LATER)],
    );
    let view = rig.report(&[]);
    assert_eq!(
        candidates(&view),
        ["front", "middle", "unknown", "back"],
        "{view}"
    );
    has(entry(&view, "back", true), "may bind");

    rig.cache("a", SEEN, &[all]);
    let view = rig.report(&[]);
    assert_eq!(
        candidates(&view),
        ["back", "middle", "unknown", "front"],
        "{view}"
    );
    let row = entry(&view, "back", true);
    has(row, "40%");
    moved_from(row, "SPREAD", "4");
    let order = view
        .lines()
        .find(|line| line.starts_with("Order:"))
        .expect("order line");
    has(order, "SPREAD");

    // Another proven Opus weekly governs: (100−48)/72 = .72.
    // The otherwise identical Fable weekly is irrelevant to Opus.
    let slower = NOW + 72 * HOUR;
    rig.cache("a", SEEN, &[all, scoped("Fable", "96", slower)]);
    assert_eq!(
        candidates(&rig.report(&[])),
        ["back", "middle", "unknown", "front"]
    );
    rig.cache("a", SEEN, &[all, scoped("Opus", "96", slower)]);
    let view = rig.report(&[]);
    assert_eq!(
        candidates(&view),
        ["front", "middle", "unknown", "back"],
        "{view}"
    );
    lacks(entry(&view, "back", true), "SPREAD");
}

#[test]
fn spread_keeps_equal_values_aliases_other_efforts_and_the_two_role_blocks_in_place() {
    let rig = Rig::new("spread-slots");
    let clients = rig.clients(
        "claude",
        &[
            ("a", "a", ""),
            ("alias", "a", ""),
            ("b", "b", ""),
            ("u", "u", ""),
            ("m", "m", ""),
            ("h", "h", ""),
            ("e", "e", ""),
        ],
    );
    rig.configure(
        &clients,
        "[profiles]\nlisted = m --model fable --effort high\n\
         one = a --model fable --effort high\nalias = alias --model fable --effort high\n\
         two = b --model fable --effort high\nunknown = u --model fable\n\
         effort = e --model fable --effort xhigh\nheadroom = h --model fable --effort high\n\
         [roles]\nbuild = listed, one, alias, two, unknown, effort\n\
         [admission]\nlisted = roles=build\none = roles=build\nalias = roles=build\n\
         two = roles=build\nunknown = roles=build\neffort = roles=build\nheadroom = roles=build",
    );
    for (dir, raw) in [
        ("a", "90"),
        ("m", "85"),
        ("b", "85"),
        ("u", "10"),
        ("h", "10"),
        ("e", "10"),
    ] {
        rig.cache(dir, SEEN, &[window(WEEK, raw, LATER)]);
    }
    let view = rig.report(&[]);
    assert_eq!(
        candidates(&view),
        [
            "listed", "one", "alias", "two", "unknown", "effort", "headroom"
        ],
        "{view}"
    );
    has(entry(&view, "listed", true), "85%");
    lacks(&view, "SPREAD");
}

fn files(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut entries = Vec::new();
    for child in fs::read_dir(path).expect("snapshot directory") {
        let child = child.expect("snapshot entry").path();
        if child.is_dir() {
            entries.push((child.clone(), Vec::new()));
            entries.extend(files(&child));
        } else {
            entries.push((child.clone(), fs::read(child).expect("snapshot bytes")));
        }
    }
    entries.sort_unstable();
    entries
}

#[test]
fn outside_cli_burn_reads_existing_quota_without_starting_or_writing_anything() {
    let rig = Rig::new("offline");
    let bin = rig.root.join("bin");
    fs::create_dir(&bin).expect("canary bin");
    let marker = rig.root.join("child");
    for word in [
        "claude", "codex", "curl", "git", "tmux", "opencode", "agy", "gh",
    ] {
        let file = bin.join(word);
        fs::write(
            &file,
            format!(
                "#!/bin/sh\nprintf '%s\\n' '{word}' >> '{}'\nexit 99\n",
                marker.display()
            ),
        )
        .expect("canary");
        fs::set_permissions(file, fs::Permissions::from_mode(0o700)).expect("canary mode");
    }
    let now = Timestamp::now().epoch();
    rig.configure(
        &rig.clients(
            bin.join("claude").to_str().expect("canary path"),
            &[("cc", "cc", ""), ("other", "other", "")],
        ),
        "[workspace]\nquota = on\n[profiles]\nplain = other --model claude-sonnet-5-5\n\
         p = cc --model claude-opus-5-5\n[admission]\nplain = roles=build\np = roles=build",
    );
    rig.cache("cc", now - 60, &[window(WEEK, "96", now + HOUR)]);
    rig.cache("other", now - 60, &[window(WEEK, "40", now + 48 * HOUR)]);
    let before = files(&rig.root);
    let mut command = super::cli::ae();
    let output = command
        .env("HOME", &rig.home)
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", &rig.config)
        .env("PATH", &bin)
        .current_dir(&rig.root)
        .args(["profiles", "--for", "build", "--burn"])
        .output()
        .expect("public profiles command");
    assert!(!marker.exists(), "started a child: {:?}", fs::read(&marker));
    assert_eq!(files(&rig.root), before, "advice persisted state");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let view = String::from_utf8(output.stdout).expect("UTF-8 report");
    assert_eq!(candidates(&view), ["plain", "p"], "{view}");
    has(entry(&view, "p", true), "exception BURN");

    let dup = super::cli::ae()
        .env("HOME", &rig.home)
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", &rig.config)
        .env("PATH", &bin)
        .current_dir(&rig.root)
        .args(["profiles", "--for", "build", "--burn", "--burn"])
        .output()
        .expect("duplicate burn");
    assert_eq!(dup.status.code(), Some(2), "{dup:?}");
    has(&String::from_utf8_lossy(&dup.stderr), "--burn");
    assert_eq!(files(&rig.root), before, "usage failure persisted state");
}

/// A single Codex window: distinct limit ids keep equal-length windows
/// independently current without introducing ties or missing halves.
fn single_week(at: i64, bucket: &str, used: u32, extra: &str) -> String {
    let at = Timestamp::from_epoch(at);
    let reset = NOW + 12 * HOUR;
    format!(
        r#"{{"timestamp":"{at}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"{bucket}","plan_type":"pro","primary":{{"used_percent":{used},"window_minutes":10080,"resets_at":{reset}}},"secondary":null{extra}}}}}}}"#
    )
}

#[test]
fn the_quota_line_distinguishes_shown_from_judged_and_names_its_window_cut() {
    let rig = Rig::codex("quota-line", "");
    let keys: Vec<_> = (0..10).map(|n| format!("codex_fixture_{n:02}")).collect();
    let records: Vec<_> = (60..70)
        .zip(&keys)
        .map(|(used, key)| single_week(SEEN, key, used, CREDIT))
        .collect();
    rig.rollout("cx", 1, "p", &records);
    let view = rig.report(&[]);
    let row = entry(&view, "p", true);
    let lines = row
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("quota "));
    let mut detail = lines.filter_map(|line| line.split_once(": "));
    let (scope, windows) = detail.next().expect("quota <scope>: <windows>");
    assert!(!scope.trim().is_empty(), "{row}");
    assert!(detail.next().is_none(), "expected one quota line:\n{row}");
    assert_eq!(
        keys.iter()
            .filter(|key| windows.contains(key.as_str()))
            .count(),
        8,
        "{row}"
    );
    let mut percentages = windows
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '%' && ch != '.')
        .filter_map(|word| word.trim_end_matches('.').strip_suffix('%'))
        .filter_map(|raw| raw.parse::<f64>().ok());
    assert!(
        percentages.clone().any(|used| used.abs() < f64::EPSILON),
        "expected a judged zero percent cell:\n{row}"
    );
    assert!(
        percentages.any(|used| (60.0..70.0).contains(&used)),
        "the line must show a vendor percentage alongside the zero it judges:\n{row}"
    );
    has(windows, "1m");
    has(windows, "reset");
    let lower = row.to_ascii_lowercase();
    assert!(
        ["cut", "not shown", "omitted", "more window"]
            .iter()
            .any(|words| lower.contains(words)),
        "the cut must be named:\n{row}"
    );
}

#[test]
fn a_full_copilot_cache_is_visible_in_quota_and_unknown_for_advice() {
    use ae::quota::go::{Cached, KeyIdentity, Sample as ProviderSample};

    let rig = Rig::new("copilot");
    let key = rig.root.join("copilot.key");
    fs::write(&key, "synthetic-test-key\n").expect("synthetic key");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).expect("key mode");
    let meta = fs::metadata(&key).expect("key identity");
    let reset = Timestamp::from_epoch(LATER);
    let cached = Cached {
        key: KeyIdentity {
            path: key.display().to_string(),
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime_ns: meta.mtime() * 1_000_000_000 + meta.mtime_nsec(),
        },
        attempt_at: SEEN,
        outcome: "ok".to_owned(),
        samples: vec![ProviderSample {
            at: SEEN,
            body: format!(
                r#"{{"copilot_plan":"business","quota_reset_date_utc":"{reset}","quota_snapshots":{{"premium_interactions":{{"entitlement":300,"remaining":0,"unlimited":false}}}}}}"#
            ),
        }],
    };
    let quota = rig.root.join("quota");
    fs::create_dir(&quota).expect("quota directory");
    fs::set_permissions(&quota, fs::Permissions::from_mode(0o700)).expect("quota mode");
    let cache = quota.join("github-copilot.json");
    fs::write(&cache, cached.render()).expect("stored Copilot answer");
    fs::set_permissions(cache, fs::Permissions::from_mode(0o600)).expect("cache mode");
    rig.configure(
        "[clients]\nopencode = opencode\n",
        &format!(
            "[workspace]\nquota = on\ncopilot_token_file = {}\n\
             [profiles]\np = opencode --model github-copilot/gpt-6.1-sol\n\
             [admission]\np = roles=build",
            key.display()
        ),
    );

    // Positive control: the real offline quota view finds the fresh record.
    let inputs = ae::quota::Inputs {
        home: Some(&rig.home),
        global: Some(&rig.config),
        local: None,
        sessions: Some(&rig.sessions),
        now: NOW,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = ae::quota::run_profiles(&inputs, 1 << 20, &mut out, &mut err).expect("stored view");
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
    let stored = String::from_utf8(out).expect("UTF-8 quota view");
    let premium = stored
        .lines()
        .find(|line| line.contains("premium") && line.contains("100%"));
    assert!(
        premium.is_some_and(|line| line.contains("fresh")),
        "{stored}"
    );

    let before = files(&rig.root);
    let view = rig.report(&[]);
    let row = entry(&view, "p", true);
    has(row, "quota unknown");
    has(row, ": usable, no reason to spend faster");
    for forbidden in ["exhausted", "parked", "exception", "USE IT", "SPREAD"] {
        lacks(row, forbidden);
    }
    assert_eq!(
        files(&rig.root),
        before,
        "advice refreshed or wrote the provider cache"
    );
}

#[test]
fn credits_remove_an_otherwise_known_pace_and_cannot_lift_sparing() {
    let rig = Rig::codex("pace-absent", "");
    fs::write(
        &rig.config,
        format!(
            "{} use=sparing\n",
            fs::read_to_string(&rig.config).expect("config").trim_end()
        ),
    )
    .expect("sparing");
    let head = single_week(SEEN - 8 * HOUR, "codex", 45, "");
    rig.rollout(
        "cx",
        1,
        "p",
        &[head.clone(), single_week(SEEN, "codex", 45, "")],
    );
    let view = rig.report(&[]);
    has(entry(&view, "p", true), "USE IT");

    // Every time and raw point is unchanged. Proven credit relief makes the
    // formerly bounded PACE absent, which supplies no proof for USE IT.
    rig.rollout(
        "cx",
        1,
        "p",
        &[head, single_week(SEEN, "codex", 45, CREDIT)],
    );
    let view = rig.report(&[]);
    let row = entry(&view, "p", false);
    has(row, "use=sparing: class ordinary is not reserved");
    lacks(row, "USE IT");
}
