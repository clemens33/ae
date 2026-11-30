//! #257 S3b2 Part A acceptance over the public advice entry.
//! The oracle is the ruled Part A plan: two intact reports, then ordered
//! joint suggestions, with no claim of a confirmed rule-11 gate.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private fixtures and stops on setup errors"
)]

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Output;

use ae::time::Timestamp;

const NOW: i64 = 2_000_030_000;
const HOUR: i64 = 3_600;
const CLIENTS: &str = "[clients]\ncc = claude\ncx = codex\n";
const OFF: &str = "[workspace]\nquota = off\n";
const CONFIRM: &str = "gate needs pane confirmation";

struct Rig {
    _scratch: super::cli::OwnedScratch,
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
    sessions: PathBuf,
}

impl Rig {
    fn new(tag: &str, text: &str) -> Self {
        let scratch = super::cli::OwnedScratch::root("pa2", tag);
        let root = fs::canonicalize(scratch.path()).expect("canonical fixture root");
        let home = root.join("home");
        let sessions = root.join("sessions");
        let config = root.join("config");
        fs::create_dir(&home).expect("fixture home");
        fs::create_dir(&sessions).expect("fixture sessions");
        fs::write(&config, text).expect("fixture config");
        Self {
            _scratch: scratch,
            root,
            home,
            config,
            sessions,
        }
    }

    fn offline(tag: &str, text: &str) -> Self {
        Self::new(tag, &format!("{OFF}{CLIENTS}{text}"))
    }

    fn cli(&self, words: &[&str], path: Option<&Path>) -> Output {
        let mut command = super::cli::ae();
        if let Some(path) = path {
            command.env("PATH", path);
        }
        command
            .env("HOME", &self.home)
            .env("AE_HOME", &self.root)
            .env("CONFIG_FILE", &self.config)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .current_dir(&self.root)
            .arg("profiles")
            .args(words)
            .output()
            .expect("public profiles command")
    }

    #[track_caller]
    fn report(&self, words: &[&str]) -> String {
        success(self.cli(words, None))
    }

    #[track_caller]
    fn at(&self, words: &[&str]) -> String {
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        let ask = ae::advice::parse_args(&words).expect("public advice arguments");
        let inputs = ae::quota::Inputs {
            global: Some(&self.config),
            home: Some(&self.home),
            local: None,
            sessions: Some(&self.sessions),
            now: NOW,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = ae::advice::run(&inputs, &ask, &mut out, &mut err).expect("public advice");
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
        String::from_utf8(out).expect("UTF-8 report")
    }

    fn cache(&self, name: &str, used: u32, ahead: i64) {
        let dir = self.root.join(name);
        fs::create_dir_all(&dir).expect("account home");
        let reset = Timestamp::from_epoch(NOW + ahead);
        fs::write(
            dir.join(".claude.json"),
            format!(
                r#"{{"cachedUsageUtilization":{{"fetchedAtMs":{},"utilization":{{"limits":[{{"kind":"weekly_all","group":"weekly_all","percent":{used},"resets_at":"{reset}","scope":null}}]}}}}}}"#,
                (NOW - 60) * 1_000
            ),
        )
        .expect("stored account reading");
    }
}

#[track_caller]
fn success(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).expect("UTF-8 report")
}

// Only the named joint records have the "pair " prefix. The rest of a
// joint line can add detail after its driver and navigator.
fn pairs(view: &str) -> Vec<(&str, &str)> {
    view.lines()
        .filter_map(|line| line.strip_prefix("pair "))
        .map(|line| {
            let mut words = line.split_whitespace();
            let driver = words.next().expect("driver");
            assert_eq!(words.next(), Some("+"), "{line}");
            let navigator = words.next().expect("navigator");
            assert!(line.ends_with(CONFIRM), "{line}");
            (driver, navigator)
        })
        .collect()
}

#[track_caller]
fn contains(view: &str, text: &str) {
    assert!(view.contains(text), "missing {text:?}\n{view}");
}

#[track_caller]
fn two_reports(view: &str, driver: &str, navigator: &str) {
    let (_, after_driver) = view.split_once(driver).expect("intact driver report");
    let (_, after_nav) = after_driver
        .split_once(navigator)
        .expect("intact navigator report");
    assert!(
        !view[..view.len() - after_nav.len()]
            .lines()
            .any(|line| line.starts_with("pair ")),
        "{view}"
    );
}

const BOTH: &str = "\
[profiles]
driver = cc --model claude-opus-5-5 --effort high
nav = cx -m gpt-6.2-sol -c model_reasoning_effort=high
[admission]
driver = tier=top roles=build
nav = tier=top roles=review
";

#[test]
fn two_ranked_reports_precede_cross_lab_pairs_in_driver_then_navigator_order() {
    let rig = Rig::offline(
        "rank",
        "\
[profiles]
alpha = cc --model claude-opus-5-5
beta = cc --model claude-sonnet-5-5
first = cx -m gpt-6.1-sol -c model_reasoning_effort=xhigh
last = cx -m gpt-6.2-sol -c model_reasoning_effort=max
[admission]
alpha = tier=top roles=build
beta = tier=top roles=build
first = tier=top roles=review
last = tier=top roles=review
[roles]
build = beta,alpha
review = last,first
",
    );
    let driver = rig.report(&["--for", "build"]);
    let nav = rig.report(&["--for", "review"]);
    let joined = rig.report(&["--for", "build", "--pair", "review"]);
    two_reports(&joined, &driver, &nav);
    assert_eq!(
        pairs(&joined),
        [
            ("beta", "last"),
            ("beta", "first"),
            ("alpha", "last"),
            ("alpha", "first")
        ],
        "{joined}"
    );
}

#[test]
fn a_joint_refusal_never_changes_either_single_report() {
    let rig = Rig::offline(
        "refusal",
        "\
[profiles]
driver = cc --model claude-opus-5-5
other-tier = cx -m gpt-6.2-sol -c model_reasoning_effort=high
no-tier = cx -m gpt-6.2-sol -c model_reasoning_effort=high
same-lab = cc --model claude-sonnet-5-5 --effort high
low = cx -m gpt-6.2-sol -c model_reasoning_effort=low
unset = cx -m gpt-6.2-sol
[admission]
driver = tier=top roles=build
other-tier = tier=build roles=review
no-tier = roles=review
same-lab = tier=top roles=review
low = tier=top roles=review
unset = tier=top roles=review
",
    );
    let driver = rig.report(&["--for", "build"]);
    let nav = rig.report(&["--for", "review"]);
    let joined = rig.report(&["--for", "build", "--pair", "review"]);
    two_reports(&joined, &driver, &nav);
    assert_eq!(pairs(&joined), [], "{joined}");
    for reason in [
        "tiers differ",
        "tier is unknown",
        "labs are equal",
        "navigator effort must be high, xhigh or max",
    ] {
        contains(&joined, reason);
    }
}

#[test]
fn lab_keys_preserve_case_in_display_and_reject_conflicts_or_unknown_labels() {
    let rig = Rig::offline(
        "lab",
        "\
[profiles]
driver = cx -m gpt-6.2-sol
agrees = cc --model claude-opus-5-5 --effort high
declared = cc --effort high
same = cc --effort high
conflict = cc --model claude-sonnet-5-5 --effort high
typo = cc --effort high
router = cc --effort high
unknown = cc --effort high
[admission]
driver = tier=top roles=build declared_lab=oPeNaI
agrees = tier=top roles=review declared_lab=anthropic
declared = tier=top roles=review declared_lab=gOoGlE
same = tier=top roles=review declared_lab=openai
conflict = tier=top roles=review declared_lab=Google
typo = tier=top roles=review declared_lab=Antropic
router = tier=top roles=review declared_lab=OpenRouter
unknown = tier=top roles=review
",
    );
    let joined = rig.report(&["--for", "build", "--pair", "review"]);
    assert_eq!(
        pairs(&joined),
        [("driver", "agrees"), ("driver", "declared")],
        "{joined}"
    );
    for text in [
        "lab=OpenAI (claimed), oPeNaI (declared)",
        "lab=Anthropic (claimed), anthropic (declared)",
        "lab=gOoGlE (declared)",
        "lab=Antropic (declared)",
        "lab=OpenRouter (declared)",
        "labs conflict",
        "lab is unknown",
        "labs are equal",
    ] {
        contains(&joined, text);
    }
}

#[test]
fn effort_uses_the_option_scoped_facts_that_the_report_displays() {
    let rig = Rig::offline(
        "options",
        "\
[profiles]
driver = cc --model claude-opus-5-5
known = cx -m gpt-6.2-sol -c model_reasoning_effort=high
not-option = cx -m gpt-6.2-sol -- -c model_reasoning_effort=high
expanded = cx -m gpt-6.2-sol $MORE
[admission]
driver = tier=top roles=build
known = tier=top roles=review
not-option = tier=top roles=review
expanded = tier=top roles=review declared_lab=OpenAI
",
    );
    let view = rig.report(&["--for", "build", "--pair", "review"]);
    assert_eq!(pairs(&view), [("driver", "known")], "{view}");
    contains(
        &view,
        "not-option tier=top client=cx model=gpt-6.2-sol effort=unknown",
    );
    contains(
        &view,
        "expanded tier=top client=cx model=unknown effort=unknown route=none lab=OpenAI (declared)",
    );
}

#[test]
fn strong_adds_only_a_tier_exception_and_ordinary_bounded_pairs_stay() {
    let rig = Rig::offline(
        "strong",
        "\
[profiles]
driver = cc --model claude-opus-5-5
normal-low = cx -m gpt-6.2-sol -c model_reasoning_effort=low
strong = cx -m gpt-6.2-sol -c model_reasoning_effort=high
strong-low = cx -m gpt-6.2-sol -c model_reasoning_effort=low
strong-ultra = cx -m gpt-6.2-sol -c model_reasoning_effort=ultra
strong-untiered = cx -m gpt-6.2-sol -c model_reasoning_effort=high
strong-hold = cx -m gpt-6.2-sol -c model_reasoning_effort=high
unlisted = cx -m gpt-6.2-sol -c model_reasoning_effort=high
[admission]
driver = tier=top roles=build
normal-low = tier=top roles=review
strong = tier=build roles=review
strong-low = tier=build roles=review
strong-ultra = tier=build roles=review
strong-untiered = roles=review
strong-hold = tier=build roles=review hold=funding
unlisted = tier=build roles=review
[roles]
strong_driver = driver
strong_nav = strong,strong-low,strong-ultra,strong-untiered,strong-hold
",
    );
    let mut words = vec!["--for", "build", "--pair", "review", "--class", "bounded"];
    let ordinary = rig.report(&words);
    assert_eq!(pairs(&ordinary), [("driver", "normal-low")], "{ordinary}");
    words.push("--strong");
    let strong = rig.report(&words);
    assert_eq!(
        pairs(&strong),
        [("driver", "normal-low"), ("driver", "strong")],
        "{strong}"
    );
    let exception = strong
        .lines()
        .find(|line| line.starts_with("pair driver + strong "))
        .expect("strong joint line");
    contains(
        exception,
        "STRONG PAIR exception: [roles] strong_driver #1, strong_nav #1",
    );
    let normal = strong
        .lines()
        .find(|line| line.starts_with("pair driver + normal-low "))
        .expect("ordinary joint line");
    assert!(!normal.contains("STRONG PAIR"), "{normal}");
    contains(&strong, "ultra does not count");
    contains(&strong, "excluded strong-hold:");
}

#[test]
fn strong_list_ranks_survive_repeated_names_and_a_gap_for_a_missing_profile() {
    let text = "\
[profiles]
driver = cc --model claude-opus-5-5
nav = cx -m gpt-6.2-sol -c model_reasoning_effort=high
[client_pairs]
driver = held,allowed
[admission]
driver = tier=top roles=build clients=allowed
nav = tier=build roles=review
[roles]
strong_driver = vanished,vanished,driver,driver
strong_nav = nav
";
    let config = format!("{OFF}{CLIENTS}allowed = claude\nheld = claude\n{text}");
    let rig = Rig::new("list", &config);
    let ask = ["--for", "build", "--pair", "review", "--strong"];
    let report = rig.report(&ask);
    assert_eq!(pairs(&report), [("driver@allowed", "nav")], "{report}");
    assert!(!report.contains("STRONG PAIR not applied:"), "{report}");
    contains(
        &report,
        "STRONG PAIR exception: [roles] strong_driver #2, strong_nav #1",
    );
    contains(&report, "excluded driver@held: clients= omits held");
    contains(&report, "excluded driver: clients= omits cc");
}

#[test]
fn strong_reports_absent_and_unusable_lists_before_near_pair_reasons() {
    let text = BOTH.replace("nav = tier=top", "nav = tier=build");
    let rig = Rig::offline("list-refusals", &text);
    let ask = ["--for", "build", "--pair", "review", "--strong"];
    for (lists, expected) in [
        (
            "strong_driver = driver\nstrong_nav = nav\nstrong_nav = nav\n",
            &["STRONG PAIR not applied: [roles] strong_nav is unusable (keyed more than once)"][..],
        ),
        (
            "strong_driver = driver\nstrong_nav = nav,\n",
            &[
                "STRONG PAIR not applied: [roles] strong_nav is unusable (the list has an empty entry)",
            ],
        ),
        (
            "strong_driver = driver\n",
            &["STRONG PAIR not applied: [roles] names no strong_nav list"],
        ),
        (
            "strong_nav = nav\n",
            &["STRONG PAIR not applied: [roles] names no strong_driver list"],
        ),
        (
            "strong_nav = nav,\n",
            &[
                "STRONG PAIR not applied: [roles] names no strong_driver list",
                "STRONG PAIR not applied: [roles] strong_nav is unusable (the list has an empty entry)",
            ],
        ),
    ] {
        fs::write(&rig.config, format!("{OFF}{CLIENTS}{text}[roles]\n{lists}"))
            .expect("fixture strong lists");
        let view = rig.report(&ask);
        assert_eq!(pairs(&view), [], "{view}");
        contains(&view, "driver tier=top");
        contains(&view, "nav tier=build");
        let near = view.find("tiers differ").expect("near-pair reason");
        let lines: Vec<_> = view
            .lines()
            .filter(|line| line.starts_with("STRONG PAIR not applied:"))
            .collect();
        assert_eq!(lines, expected, "{view}");
        for line in lines {
            assert!(view.find(line).is_some_and(|at| at < near), "{view}");
        }
    }
}

#[test]
fn two_different_labs_can_pair_when_the_two_roles_are_the_same() {
    let text = BOTH.replace("roles=review", "roles=build");
    let rig = Rig::offline("same-role", &text);
    let joined = rig.report(&["--for", "build", "--pair", "build"]);
    assert_eq!(
        pairs(&joined),
        [("driver", "nav"), ("nav", "driver")],
        "{joined}"
    );
    assert_eq!(
        joined.matches("Profile advice: role=build").count(),
        2,
        "{joined}"
    );
}

#[test]
fn the_pair_cap_counts_hidden_pairs_and_bounds_near_pair_examples() {
    let mut text = String::from("[profiles]\n");
    for i in 0..6 {
        writeln!(text, "d{i} = cc --model claude-opus-5-5").expect("driver");
        writeln!(
            text,
            "n{i} = cx -m gpt-6.2-sol -c model_reasoning_effort=high"
        )
        .expect("navigator");
        writeln!(
            text,
            "low{i} = cx -m gpt-6.2-sol -c model_reasoning_effort=low"
        )
        .expect("low navigator");
    }
    text.push_str("[admission]\n");
    for i in 0..6 {
        writeln!(text, "d{i} = tier=top roles=build").expect("driver policy");
        writeln!(text, "n{i} = tier=top roles=review").expect("navigator policy");
        writeln!(text, "low{i} = tier=top roles=review").expect("low navigator policy");
    }
    let rig = Rig::offline("cut", &text);
    let joined = rig.report(&["--for", "build", "--pair", "review"]);
    let actual = pairs(&joined);
    let expected: Vec<_> = (0..6)
        .flat_map(|d| (0..6).map(move |n| (format!("d{d}"), format!("n{n}"))))
        .take(32)
        .collect();
    assert!(
        actual
            .iter()
            .copied()
            .eq(expected.iter().map(|(d, n)| (d.as_str(), n.as_str()))),
        "{joined}"
    );
    contains(&joined, "4 more pairs not shown");
    let reasons: Vec<_> = joined
        .lines()
        .filter(|line| line.contains("navigator effort must be high, xhigh or max"))
        .collect();
    assert_eq!(reasons.len(), 1, "{joined}");
    contains(reasons[0], "36");
    let examples = reasons[0].match_indices(" + ").count();
    assert!((1..=8).contains(&examples), "{joined}");
}

#[test]
fn joint_order_uses_quota_order_and_excludes_stopped_and_parked_scopes() {
    let rig = Rig::new("quota-order", "");
    fs::write(
        &rig.config,
        format!(
            "\
[workspace]
quota = on
[clients]
front = claude config_home={0}/front
back = claude config_home={0}/back manual_resets=1
stop = claude config_home={0}/stop
park = claude config_home={0}/park
cx = codex
[profiles]
front = front --model claude-opus-5-5 --effort high
back = back --model claude-opus-5-5 --effort high
stop = stop --model claude-opus-5-5 --effort high
park = park --model claude-opus-5-5 --effort high
nav = cx -m gpt-6.2-sol -c model_reasoning_effort=high
[admission]
front = tier=top roles=build
back = tier=top roles=build
stop = tier=top roles=build
park = tier=top roles=build
nav = tier=top roles=review
[roles]
build = front,back,stop,park
",
            rig.root.display()
        ),
    )
    .expect("quota config");
    for (name, used, ahead) in [
        ("front", 85, 18 * HOUR),
        ("back", 80, 48 * HOUR),
        ("stop", 100, HOUR),
        ("park", 97, HOUR),
    ] {
        rig.cache(name, used, ahead);
    }
    let driver = rig.at(&["--for", "build"]);
    let nav = rig.at(&["--for", "review"]);
    let view = rig.at(&["--for", "build", "--pair", "review"]);
    two_reports(&view, &driver, &nav);
    contains(
        &view,
        "Order: [roles] build, then other admitted profiles in [profiles] order. Moved by SPREAD.",
    );
    contains(&view, "excluded stop:");
    contains(&view, "excluded park:");
    assert_eq!(pairs(&view), [("back", "nav"), ("front", "nav")], "{view}");
}

#[test]
fn a_vendor_block_withholds_the_same_candidate_in_both_reports_with_quota_off() {
    let rig = Rig::new(
        "vendor",
        "\
[workspace]
quota = off
[clients]
cc = claude
cx = codex
opencode = opencode
[profiles]
driver = cc --model claude-opus-5-5 --effort high
nav = cx -m gpt-6.2-sol -c model_reasoning_effort=high
blocked = opencode --model github-copilot/gpt-6.1-sol
[admission]
driver = tier=top roles=build
nav = tier=top roles=review
blocked = tier=top roles=build,review declared_lab=Google
",
    );
    let ask = ["--for", "build", "--pair", "review", "--class", "bounded"];
    let clear = rig.at(&ask);
    assert_eq!(
        pairs(&clear),
        [("driver", "nav"), ("driver", "blocked"), ("blocked", "nav")],
        "{clear}"
    );

    let blocks = rig.root.join("vendorblock");
    fs::create_dir(&blocks).expect("vendor block directory");
    let record = format!(
        "version=1\ntool=opencode\nclient=opencode\nprovider=github-copilot\nsince={}\n\
         kind=account\nseat=fixture\nreason=monthly quota exhausted\n",
        NOW - 60,
    );
    ae::vendorblock::parse(record.as_bytes()).expect("well-formed vendor block");
    fs::write(blocks.join("provider-github-copilot.rec"), record).expect("durable vendor block");
    let view = rig.at(&ask);
    assert_eq!(
        view.matches("excluded blocked: vendor block provider-github-copilot")
            .count(),
        2,
        "{view}"
    );
    assert_eq!(pairs(&view), [("driver", "nav")], "{view}");
}

#[test]
fn a_recorded_session_without_tmux_can_pair_without_a_child_process_or_write() {
    let rig = Rig::offline("no-tmux", BOTH);
    let session = rig.sessions.join("offline");
    fs::create_dir(&session).expect("record directory");
    let meta = format!(
        "session=offline\nconfig={}\norigin={}\n",
        rig.config.display(),
        rig.root.display()
    );
    fs::write(session.join("meta"), &meta).expect("record without a tmux selector");
    let bin = rig.root.join("bin");
    fs::create_dir(&bin).expect("private canaries");
    let marker = rig.root.join("child");
    for program in ["tmux", "ps", "claude", "codex", "git", "curl", "sh"] {
        let file = bin.join(program);
        fs::write(
            &file,
            "#!/bin/sh\nprintf '%s\\n' \"$0\" >> \"$AE_HOME/child\"\nexit 99\n",
        )
        .expect("process canary");
        fs::set_permissions(file, fs::Permissions::from_mode(0o700)).expect("canary mode");
    }
    let view = success(rig.cli(
        &["--for", "build", "--pair", "review", "--session", "offline"],
        Some(&bin),
    ));
    contains(
        &view,
        "role=review class=ordinary session=offline data=unknown",
    );
    assert_eq!(pairs(&view), [("driver", "nav")], "{view}");
    assert!(!marker.exists(), "{:?}", fs::read(&marker));
    assert_eq!(
        fs::read_to_string(session.join("meta")).expect("meta"),
        meta
    );
    assert_eq!(fs::read_dir(&session).expect("record directory").count(), 1);
    assert_eq!(
        fs::read_to_string(&rig.config).expect("config"),
        format!("{OFF}{CLIENTS}{BOTH}")
    );
    assert_eq!(fs::read_dir(&rig.root).expect("state root").count(), 4);
}

#[test]
fn incompatible_pair_flags_and_bad_roles_are_usage_errors() {
    let rig = Rig::offline("usage", BOTH);
    for (tail, reason) in [
        (&["--pair"][..], "--pair"),
        (&["--pair", "review", "--pair", "review"], "--pair"),
        (&["--pair", "bad.role"], "role"),
        (&["--pair", "absent"], "no role 'absent'"),
        (&["--strong"], "--strong"),
        (&["--pair", "review", "--strong", "--strong"], "--strong"),
        (&["--pair", "review", "--against", "lead"], "--against"),
        (&["--strong", "--against", "lead"], "--strong"),
    ] {
        let words: Vec<_> = ["--for", "build"]
            .into_iter()
            .chain(tail.iter().copied())
            .collect();
        let output = rig.cli(&words, None);
        assert_eq!(output.status.code(), Some(2), "{words:?} {output:?}");
        assert!(output.stdout.is_empty(), "{words:?} {output:?}");
        contains(&String::from_utf8_lossy(&output.stderr), reason);
    }
}

#[test]
fn no_new_flags_keep_the_full_release_report_byte_for_byte() {
    let rig = Rig::new(
        "byte-oracle",
        include_str!("../fixtures/profadmit-pair/no-flags.ini"),
    );
    assert_eq!(
        rig.report(&["--for", "build"]),
        include_str!("../fixtures/profadmit-pair/no-flags.stdout")
    );
}
