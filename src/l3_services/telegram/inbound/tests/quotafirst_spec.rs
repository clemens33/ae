//! Frozen acceptance of the slice `quotafirst`: `/quota` on the phone names the quota to use first.
//!
//! Oracle: the rulings 1 to 15 of 27 Dec 2026, never the code. Every reading is a file as Claude
//! Code, Codex or Grok leaves it. Every answer is the one message that the real inbox says to the
//! chat. No cell names a field of the view.

use std::path::PathBuf;

use super::super::{Handled, Inbox, Knobs, Update};
use super::{Recorder, message, policy, temp};
use crate::telegram::routing::RunningSession;
use crate::time::Timestamp;

/// 2026-09-08T09:10:00Z.
const NOW: i64 = 1_788_858_600;
const HOUR: i64 = 3_600;
/// The real case: 6 h 3 min before the reset.
const LEFT: i64 = 6 * HOUR + 180;
/// The age of a reading: 3 min 7 s.
const AGE: i64 = 187;
/// One second older than a reading that is still fresh.
const OLD: i64 = 15 * 60 + 1;

const HEADER: &str = "Quota · cached only";
/// The line of the real case.
const REAL: &str = "Use first: claude-p, 78 % free, resets in 6h03m.";

/// One Claude account, and its home.
const CLAUDE: &str = "[clients]\nclaude-p = claude config_home=$HOME/.claude-p\n";
const HOME: &str = ".claude-p/";

/// One Codex account, and three sessions of ae with one Codex seat each: name, first day and rollout
/// id, which states the same day.
const CODEX: &str = "[clients]\ncodex = codex\n[profiles]\nastra = codex --model astra\n";
const BUSY: (&str, &str, &str) = ("busy", "2026-09-08", "01a08046-1974-7352-ade3-81a786200795");
const IDLE: (&str, &str, &str) = ("idle", "2026-09-08", "01a08046-2000-7abc-8abc-aaaaaaaaaaaa");
const LAST: (&str, &str, &str) = ("last", "2026-08-31", "01a0570c-0280-7abc-8abc-bbbbbbbbbbbb");

/// The two limits that a Codex account can have. The second one counts too, whatever its name says.
const MAIN: &str = r#""limit_id":"codex","limit_name":null"#;
const SPARK: &str = r#""limit_id":"codex_bengalfox","limit_name":"GPT-5.3-Codex-Spark""#;

/// What a Codex account says of its credits and its spend cap.
const PLAIN: &str = r#""credits":{"has_credits":false,"unlimited":false,"balance":"0"},"spend_control_reached":false"#;
const CAPPED: &str = r#""credits":{"has_credits":false,"unlimited":false,"balance":"0"},"spend_control_reached":true"#;
const BALANCE: &str = r#""credits":{"has_credits":true,"unlimited":false,"balance":"12.5"},"spend_control_reached":false"#;
const UNLIMITED: &str = r#""credits":{"has_credits":true,"unlimited":true,"balance":"0"},"spend_control_reached":false"#;

/// One window in the quota cache of Claude Code, `left` seconds before its reset.
fn limit(kind: &str, scope: &str, used: &str, left: i64) -> String {
    let reset = Timestamp::from_epoch(NOW + left);
    format!(r#"{{"kind":"{kind}","percent":{used},"resets_at":"{reset}","scope":{scope}}}"#)
}

/// The 5-hour window.
fn session(used: &str, left: i64) -> String {
    limit("session", "null", used, left)
}

/// The weekly window of the whole account.
fn week(used: &str, left: i64) -> String {
    limit("weekly_all", "null", used, left)
}

/// A weekly window that names a model.
fn fable(used: &str, left: i64) -> String {
    let scope = r#"{"model":{"id":null,"display_name":"Fable"},"surface":null}"#;
    limit("weekly_scoped", scope, used, left)
}

/// One record of a Codex rollout: the weekly window of the limit `of`, read `age` seconds ago, and
/// what the account says besides.
fn record(of: &str, age: i64, used: &str, left: i64, account: &str) -> String {
    let at = Timestamp::from_epoch(NOW - age);
    let reset = NOW + left;
    let window = format!(r#"{{"used_percent":{used},"window_minutes":10080,"resets_at":{reset}}}"#);
    let limits = format!(r#"{of},"primary":{window},{account}"#);
    let payload = format!(
        r#"{{"type":"token_count","rate_limits":{{{limits},"secondary":null,"plan_type":"pro"}}}}"#
    );
    format!(r#"{{"timestamp":"{at}","type":"event_msg","payload":{payload}}}"#) + "\n"
}

/// The files of one operator: the config, the homes of the clients and the state of ae.
struct Rig(PathBuf);

impl Rig {
    fn new(tag: &str, config: &str) -> Self {
        let root = std::fs::canonicalize(temp(&format!("quotafirst-{tag}"))).unwrap();
        let rig = Self(root);
        rig.put("config", config);
        rig
    }

    fn put(&self, leaf: &str, text: &str) {
        let path = self.0.join(leaf);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The Claude account in `home` has `windows`, read `age` seconds ago.
    fn claude(&self, home: &str, age: i64, windows: &[String]) -> &Self {
        let at = (NOW - age) * 1_000;
        let limits = windows.join(",");
        let cache = format!(r#"{{"fetchedAtMs":{at},"utilization":{{"limits":[{limits}]}}}}"#);
        let text = format!(r#"{{"cachedUsageUtilization":{cache}}}"#);
        self.put(&format!("home/{home}.claude.json"), &text);
        self
    }

    /// The seat of the ae session `name` has the rollout `id` of `day` with `records`.
    fn codex(&self, (name, day, id): (&str, &str, &str), records: &[String]) -> &Self {
        let meta = format!(
            "schema=2\nmode=local\nseat.main=lead\nprofile.main=astra\n\
             agent_bin.main=codex\nharness_session.main={id}\n"
        );
        self.put(&format!("ae/sessions/{name}/meta"), &meta);
        let folder = format!("home/.codex/sessions/{}", day.replace('-', "/"));
        let leaf = format!("{folder}/rollout-{day}T09-00-00-{id}.jsonl");
        self.put(&leaf, &records.concat());
        self
    }

    /// The one message that answers `/quota`.
    fn answer(&self) -> String {
        let at = |leaf| self.0.join(leaf);
        let inbox = Inbox::new(self.0.clone(), Knobs::default());
        let inbox = inbox.with_quota(at("home"), at("config"), at("ae"));
        let mut order = message("/quota");
        order.date = NOW;
        let update = Update {
            id: 7,
            message: Some(order),
        };
        let nobody: Vec<RunningSession> = Vec::new();
        let chat = Recorder::default();
        let handled = inbox.handle(&update, &policy(), &nobody, &chat, &chat, NOW);
        assert!(matches!(handled, Handled::Routed), "ae answers");
        let said = chat.said.lock().unwrap();
        assert_eq!(said.len(), 1, "one message: {said:?}");
        said[0].clone()
    }

    /// The lines of the answer that name a quota to use first.
    fn first(&self) -> String {
        let answer = self.answer();
        let lines = answer.lines().filter(|line| line.starts_with("Use first"));
        lines.collect::<Vec<_>>().join("\n")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

// ─── the line ────────────────────────────────────────────────────────────

/// Rulings 1, 5, 6, 10 and 13 with the real case: 22 % of the week used, read 3 min ago, 6 h 3 min
/// before the reset. No history exists, so the pace is unknown.
#[test]
fn quotafirst_the_real_case_puts_one_line_before_the_unchanged_answer() {
    let rig = Rig::new("real", CLAUDE);
    rig.claude(HOME, AGE, &[session("5", 2 * HOUR + 600), week("22", LEFT)]);
    let answer = rig.answer();
    let rest = "Quota · cached only\n\nclaude · claude-p\n\
        Session 5h: 5% effective used\nreset in 2h10m · seen 3m ago · fresh\n\
        Weekly 7d: 22% effective used\nreset in 6h03m · seen 3m ago · fresh";
    assert!(answer.ends_with(rest), "{answer}");
    assert_eq!(answer, format!("{REAL}\n{rest}"));
}

/// Rulings 6 and 10: at most 50 % and 36 h, or at most 70 % and 12 h. A whole hour has no minutes.
#[test]
fn quotafirst_the_line_keeps_the_present_limits_of_use_it() {
    let rig = Rig::new("limits", CLAUDE);
    let cases = [
        ("0", 36 * HOUR, "100 % free, resets in 1d 12h"),
        ("50", 36 * HOUR, "50 % free, resets in 1d 12h"),
        ("50", 36 * HOUR + 60, ""),
        ("51", 36 * HOUR, ""),
        ("60", 20 * HOUR, ""),
        ("70", 12 * HOUR, "30 % free, resets in 12h"),
        ("70", 12 * HOUR + 60, ""),
        ("71", 12 * HOUR, ""),
    ];
    let got = cases.map(|(used, left, _)| rig.claude(HOME, AGE, &[week(used, left)]).first());
    let want = cases.map(|(_, _, words)| {
        if words.is_empty() {
            String::new()
        } else {
            format!("Use first: claude-p, {words}.")
        }
    });
    assert_eq!(got, want);
}

/// Rulings 3 and 6: a reading is fresh for 15 minutes. An old one gives no line, and an unknown one
/// gives none: a time 5 min in the future, or a reset that has passed.
#[test]
fn quotafirst_only_a_fresh_reading_gives_the_line() {
    let rig = Rig::new("fresh", CLAUDE);
    let got = [(15 * 60, LEFT), (OLD, LEFT), (-300, LEFT), (AGE, -60)]
        .map(|(age, left)| rig.claude(HOME, age, &[week("22", left)]).first());
    assert_eq!(got, [REAL, "", "", ""]);
}

/// Rulings 7 and 10. The judged percentage decides: 90 % used with one reset in hand is 45 %. The
/// free share is rounded down: 21.2 % used is 78 % free.
#[test]
fn quotafirst_the_free_share_is_the_judged_one_rounded_down() {
    let spare = "spare = claude config_home=$HOME/.spare manual_resets=1\n";
    let rig = Rig::new("share", &format!("{CLAUDE}{spare}"));
    rig.claude(HOME, AGE, &[week("21.2", LEFT)]);
    rig.claude(".spare/", AGE, &[week("90", 9 * HOUR + 300)]);
    let line = "Use first: spare, 55 % free, resets in 9h05m.";
    assert_eq!(rig.first(), format!("{REAL}\n{line}"));
}

/// Rulings 3, 6 and 7 with two weekly windows of one account. The larger share used and the earlier
/// reset make the line. A second window that is outside the limits, old or unknown takes it away.
#[test]
fn quotafirst_every_weekly_window_of_the_account_counts() {
    let rig = Rig::new("weeks", CODEX);
    let got = [
        (AGE, "40.0", 9 * HOUR),
        (AGE, "10.0", 3 * HOUR),
        (AGE, "10.0", 120 * HOUR),
        (AGE, "60.0", 20 * HOUR),
        (OLD, "30.0", 9 * HOUR),
        (AGE, "30.0", -60),
    ]
    .map(|(age, used, left)| {
        let one = record(MAIN, AGE, "22.0", LEFT, PLAIN);
        let other = record(SPARK, age, used, left, PLAIN);
        rig.codex(BUSY, &[one, other]).first()
    });
    let more = "Use first: ~/.codex, 60 % free, resets in 6h03m.";
    let less = "Use first: ~/.codex, 78 % free, resets in 3h.";
    assert_eq!(got, [more, less, "", "", "", ""]);
}

/// Rulings 3 and 6: the reading of a window is the newest one, as the rest of the answer shows it. A
/// seat that has been idle for two hours states the same window and does not take the line away.
#[test]
fn quotafirst_the_newest_reading_of_a_weekly_window_counts() {
    let rig = Rig::new("idle", CODEX);
    rig.codex(BUSY, &[record(MAIN, AGE, "22.0", LEFT, PLAIN)]);
    rig.codex(IDLE, &[record(MAIN, 2 * HOUR, "20.0", LEFT, PLAIN)]);
    let line = "Use first: ~/.codex, 78 % free, resets in 6h03m.";
    assert_eq!(rig.first(), line);
}

/// Ruling 14: a seat that has been idle since last week states the same window as well, with a reset
/// that has passed. The newest reading of a window decides, so the line stands.
#[test]
fn quotafirst_a_reading_from_last_week_does_not_take_the_line_away() {
    let rig = Rig::new("last", CODEX);
    rig.codex(
        LAST,
        &[record(MAIN, 192 * HOUR, "95.0", -168 * HOUR, PLAIN)],
    );
    let alone = rig.answer();
    assert!(alone.contains("(last report 8d ago)"), "read: {alone}");
    rig.codex(IDLE, &[record(MAIN, 2 * HOUR, "20.0", LEFT, PLAIN)]);
    rig.codex(BUSY, &[record(MAIN, AGE, "22.0", LEFT, PLAIN)]);
    let line = "Use first: ~/.codex, 78 % free, resets in 6h03m.";
    assert_eq!(rig.first(), line);
}

/// Ruling 15: the subscription tier that Grok states beside its weekly window is not a model. The
/// window is one of the account and gives the line.
#[test]
fn quotafirst_a_weekly_window_with_a_subscription_tier_gives_the_line() {
    let rig = Rig::new("tier", "[clients]\ngx = grok\n");
    let at = |seconds| Timestamp::from_epoch(NOW + seconds);
    let (read, start, end) = (at(-AGE), at(LEFT - 168 * HOUR), at(LEFT));
    let period = format!(r#""billingPeriodStart":"{start}","billingPeriodEnd":"{end}""#);
    let config = format!(r#""config":{{"creditUsagePercent":22.0,{period}}}"#);
    let tier = r#""onDemandEnabled":false,"subscriptionTier":"SuperGrok""#;
    let msg = r#""msg":"billing: fetched credits config""#;
    let entry = format!(r#"{{"ts":"{read}",{msg},"ctx":{{{config},{tier}}}}}"#) + "\n";
    rig.put("home/.grok/logs/unified.jsonl", &entry);
    let answer = rig.answer();
    let rest = "Quota · cached only\n\ngrok · gx\ncredits SuperGrok 7d: 22% effective used\n\
        reset in 6h03m · seen 3m ago · fresh";
    assert!(answer.ends_with(rest), "{answer}");
    let line = "Use first: gx, 78 % free, resets in 6h03m.";
    assert_eq!(answer, format!("{line}\n{rest}"));
}

/// Rulings 6 and 12: a window that names a model never takes the line away, not even a used-up one,
/// and it never gives a line.
#[test]
fn quotafirst_a_window_that_names_a_model_is_ignored() {
    let rig = Rig::new("model", CLAUDE);
    let got = [
        vec![week("22", LEFT), fable("90", 120 * HOUR)],
        vec![week("22", LEFT), fable("100", LEFT)],
        vec![fable("10", LEFT)],
    ]
    .map(|windows| rig.claude(HOME, AGE, &windows).first());
    assert_eq!(got, [REAL, REAL, ""]);
}

/// Ruling 6: a used-up 5-hour window takes the line away, a nearly used-up one does not.
#[test]
fn quotafirst_a_used_up_window_of_the_account_takes_the_line_away() {
    let rig = Rig::new("full", CLAUDE);
    let got = ["99", "100"].map(|used| {
        let windows = [session(used, HOUR), week("22", LEFT)];
        rig.claude(HOME, AGE, &windows).first()
    });
    assert_eq!(got, [REAL, ""]);
}

/// Rulings 1 and 7: the earliest reset stands first, and a third finding has no line. The scopes of
/// the answer stand in the opposite order. The default account has the name of its title.
#[test]
fn quotafirst_the_two_earliest_resets_make_the_lines() {
    let more = "claude = claude\nlate = claude config_home=$HOME/.late\n";
    let rig = Rig::new("order", &format!("{CLAUDE}{more}"));
    rig.claude(".late/", AGE, &[week("5", 30 * HOUR)]);
    rig.claude(HOME, AGE, &[week("22", LEFT)]);
    rig.claude("", AGE, &[week("45", 3 * HOUR)]);
    let line = "Use first: ~/.claude, 55 % free, resets in 3h.";
    assert_eq!(rig.first(), format!("{line}\n{REAL}"));
}

/// The block of one account without a finding, as the present answer shows it.
fn calm(name: &str) -> String {
    format!(
        "\n\nclaude · {name}\nSession 5h: 5% effective used\n\
         reset in 2h10m · seen 3m ago · fresh\nWeekly 7d: 10% effective used\n\
         reset in 5d · seen 3m ago · fresh"
    )
}

/// Ruling 8: the lines count into the 3900 bytes of an answer, which stays filled to the last
/// character, and the mark counts each scope that is not whole. The two accounts with a line have
/// the least headroom, so their blocks fall off.
#[test]
fn quotafirst_the_lines_count_into_the_cap_of_a_full_answer() {
    let names: Vec<String> = (0..40).map(|at| format!("a{at:02}")).collect();
    let clients: Vec<String> = names
        .iter()
        .map(|name| format!("{name} = claude config_home=$HOME/.{name}\n"))
        .collect();
    let soon = "soon = claude config_home=$HOME/.soon\n";
    let rig = Rig::new("cap", &format!("{CLAUDE}{soon}{}", clients.concat()));
    for name in &names {
        let windows = [session("5", 2 * HOUR + 600), week("10", 120 * HOUR)];
        rig.claude(&format!(".{name}/"), AGE, &windows);
    }
    rig.claude(HOME, AGE, &[week("22", LEFT)]);
    rig.claude(".soon/", AGE, &[week("40", 3 * HOUR + 300)]);
    let answer = rig.answer();
    let size = answer.len();
    assert!((3_897..=3_900).contains(&size), "{size} bytes: {answer}");
    let whole = names.iter().filter(|name| answer.contains(&calm(name)));
    let cut = names.len() + 2 - whole.count();
    let mark = format!("\n…({cut} scopes not shown in full; run ae quota)");
    assert!(answer.ends_with(&mark), "{mark:?} ends {answer}");
    let line = "Use first: soon, 60 % free, resets in 3h05m.";
    let head = format!("{line}\n{REAL}\n{HEADER}{}", calm(&names[0]));
    assert!(answer.starts_with(&head), "{answer}");
}

// ─── no line, as before the slice ────────────────────────────────────────

/// Rulings 3 to 6 and 12: without a finding the answer has no line and no other text. The words of
/// each row prove that ae read the state that takes the line away.
#[test]
fn quotafirst_control_no_finding_leaves_the_answer_as_it_was() {
    let one = Rig::new("none-claude", CLAUDE);
    let two = Rig::new("none-codex", CODEX);
    let claude = |age, windows: &[String]| one.claude(HOME, age, windows).answer();
    let codex = |account| {
        let rows = [record(MAIN, AGE, "22.0", LEFT, account)];
        two.codex(BUSY, &rows).answer()
    };
    let same = "Quota · cached only\n\nclaude · claude-p\n\
        Weekly 7d: 60% effective used\nreset in 20h00m · seen 3m ago · fresh";
    assert_eq!(claude(AGE, &[week("60", 20 * HOUR)]), same);

    let full = [session("100", HOUR), week("22", LEFT)];
    for (answer, words) in [
        (claude(OLD, &[week("22", LEFT)]), "stale"),
        (claude(AGE, &full), "100% effective used · critical"),
        (claude(AGE, &[session("10", HOUR)]), "Session 5h: 10%"),
        (codex(CAPPED), "spend cap reached"),
        (codex(BALANCE), "runs on credits"),
        (codex(UNLIMITED), "credits unlimited"),
    ] {
        let read = answer.starts_with(HEADER) && answer.contains(words);
        assert!(read, "{words}: {answer}");
        assert!(!answer.contains("Use first"), "{words}: {answer}");
    }
}
