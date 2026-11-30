//! Parser for bounded tails of Codex rollout JSONL files.

use std::collections::BTreeMap;

use crate::json::{self, Value};

use super::pace::{Point, Series, thin};
use super::{
    Account, CREDIT_BALANCE_MAX, Credits, FUTURE_SKEW_SECS, ParseError, Row, Status, Told,
    WindowKey, epoch, freshness, minutes, normalize_balance, percent, vendor_timestamp,
};

/// Readings of one window by (bucket, plan, window minutes).
type Readings = BTreeMap<(String, Option<String>, u32), Vec<Point>>;

/// One parsed Codex rollout observation: its windows and its account facts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// Every vendor limit bucket and window the tail reported.
    pub rows: Vec<Row>,
    /// Account-wide credit and spend-control state, when reported.
    pub account: Account,
    /// The thinned history of every window the tail reported more than once.
    pub points: Vec<Series>,
    /// Every statement of the tail at its newest stamps, whatever their order in the file.
    pub told: Told,
}

/// The statements at one newest stamp: a later stamp replaces them, the same one adds, an
/// earlier one loses.
struct Newest<T> {
    at: i64,
    told: Vec<T>,
}

impl<T: PartialEq> Newest<T> {
    const fn new() -> Self {
        Self {
            at: i64::MIN,
            told: Vec::new(),
        }
    }

    fn tell(&mut self, at: i64, told: T) {
        if at > self.at {
            self.at = at;
            self.told.clear();
        }
        if at == self.at && !self.told.contains(&told) {
            self.told.push(told);
        }
    }
}

/// [`Told`] while the tail is read. Each record counts as it would in a rollout of its own: a
/// window it does not state keeps its reading, and no order in the file decides what stands.
struct Telling {
    /// Per window the records that state a reading of it that still stands.
    stated: BTreeMap<WindowKey, Newest<Row>>,
    /// Per window the records that state none: they take no reading away.
    silent: BTreeMap<WindowKey, Newest<Row>>,
    /// The rows no accepted stamp orders.
    unordered: Vec<Row>,
    credits: Newest<Credits>,
    spend: Newest<bool>,
}

impl Telling {
    const fn new() -> Self {
        Self {
            stated: BTreeMap::new(),
            silent: BTreeMap::new(),
            unordered: Vec::new(),
            credits: Newest::new(),
            spend: Newest::new(),
        }
    }

    /// Take the windows one record states.
    fn rows(&mut self, record: &[Row], now: i64) {
        for row in record {
            let accepted = row
                .observed_at
                .filter(|at| at.saturating_sub(now) < FUTURE_SKEW_SECS);
            let Some(at) = accepted else {
                if !self.unordered.contains(row) {
                    self.unordered.push(row.clone());
                }
                continue;
            };
            let windows = match row.status {
                Status::Fresh | Status::Stale => &mut self.stated,
                _ => &mut self.silent,
            };
            windows
                .entry(WindowKey::of(row))
                .or_insert_with(Newest::new)
                .tell(at, row.clone());
        }
    }

    fn told(mut self) -> Told {
        // A silence a later reading ended is over.
        self.silent.retain(|key, silent| {
            let stated = self.stated.get(key);
            stated.is_none_or(|stated| silent.at >= stated.at)
        });
        let credits = self.credits.told.into_iter().map(|credits| Account {
            credits,
            credits_observed_at: Some(self.credits.at),
            ..Account::default()
        });
        let spend = self.spend.told.into_iter().map(|reached| Account {
            spend_control_reached: Some(reached),
            spend_observed_at: Some(self.spend.at),
            ..Account::default()
        });
        Told {
            accounts: credits.chain(spend).collect(),
            rows: Some(
                (self.stated.into_values())
                    .chain(self.silent.into_values())
                    .flat_map(|newest| newest.told)
                    .chain(self.unordered)
                    .collect(),
            ),
        }
    }
}

/// Parse complete records from a bounded Codex rollout tail.
///
/// Set `starts_at_record_boundary` to false when the byte cap cut the first
/// record; bytes through its newline are then ignored. Bytes after the final
/// newline are always an in-progress record and are ignored.
///
/// # Errors
///
/// Returns [`ParseError`] when any complete record is invalid UTF-8 or JSON.
pub fn parse(
    bytes: &[u8],
    starts_at_record_boundary: bool,
    now: i64,
) -> Result<Snapshot, ParseError> {
    let from = if starts_at_record_boundary {
        0
    } else {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |newline| newline + 1)
    };
    let complete = bytes
        .get(from..)
        .and_then(|tail| tail.iter().rposition(|byte| *byte == b'\n'))
        .map_or(from, |newline| from + newline + 1);

    let mut rows = Vec::new();
    let mut account = Account::default();
    let mut readings = Readings::new();
    let mut telling = Telling::new();
    for raw in bytes
        .get(from..complete)
        .unwrap_or_default()
        .split(|byte| *byte == b'\n')
    {
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let text = std::str::from_utf8(raw).map_err(|_| ParseError::Utf8)?;
        let record = json::parse(text).map_err(|_| ParseError::Json)?;
        let Some(limits) = rate_limits(&record) else {
            continue;
        };
        merge_account(&mut account, &mut telling, limits, &record, now);
        window_points(&mut readings, limits, &record, now);
        let Some(next) = quota_rows(limits, &record, now) else {
            continue;
        };
        // The view's row of a record without a window is a placeholder, not a window.
        if windows(limits).next().is_some() {
            telling.rows(&next, now);
        }
        let bucket = &next[0].bucket;
        rows.retain(|row: &Row| row.bucket != *bucket);
        rows.extend(next);
    }
    rows.sort_by(|left, right| {
        left.bucket
            .cmp(&right.bucket)
            .then_with(|| left.window_minutes.cmp(&right.window_minutes))
    });
    let points = readings
        .into_iter()
        .map(|((bucket, qualifier, window_minutes), points)| Series {
            bucket,
            qualifier,
            window_minutes,
            points: thin(points, window_minutes),
        })
        .collect();
    Ok(Snapshot {
        rows,
        account,
        points,
        told: telling.told(),
    })
}

/// Collect this record's usable window readings, whatever their order in the
/// file: a window states its length, usage, reset and the record its stamp.
fn window_points(readings: &mut Readings, limits: &Value, record: &Value, now: i64) {
    let Some(bucket) = limits.get_str("limit_id") else {
        return;
    };
    let Some(observed_at) = record.get_str("timestamp").and_then(vendor_timestamp) else {
        return;
    };
    if observed_at.saturating_sub(now) >= FUTURE_SKEW_SECS {
        return;
    }
    let qualifier = limits.get_str("plan_type").map(str::to_owned);
    for window in [limits.get("primary"), limits.get("secondary")]
        .into_iter()
        .flatten()
    {
        let (Some(window_minutes), Some(used), Some(resets_at)) = (
            minutes(window.get("window_minutes")),
            percent(window.get("used_percent")).and_then(|literal| literal.parse::<f64>().ok()),
            epoch(window.get("resets_at")),
        ) else {
            continue;
        };
        readings
            .entry((bucket.to_owned(), qualifier.clone(), window_minutes))
            .or_default()
            .push(Point {
                observed_at,
                used,
                resets_at,
            });
    }
}

/// The `rate_limits` OBJECT of a `token_count` record.
///
/// A `rate_limits` that is null or any other shape is not a rate-limit
/// container: it carries neither windows nor account facts, so it must not be
/// read as an empty one.
fn rate_limits(record: &Value) -> Option<&Value> {
    if record.get_str("type") != Some("event_msg") {
        return None;
    }
    let payload = record.get("payload")?;
    if payload.get_str("type") != Some("token_count") {
        return None;
    }
    match payload.get("rate_limits") {
        Some(limits @ Value::Obj(_)) => Some(limits),
        _ => None,
    }
}

/// Fold this record's account facts into the ones already proven.
///
/// This decides only what a record USABLY REPORTS: it must name its bucket and
/// stamp itself within the accepted skew, and each fact is read on its own, so
/// an absent, null or malformed field asserts nothing. Which of those facts may
/// then move what is held is not decided here — [`Account::absorb`] is the one
/// place that rule lives, for this reader and for every later one alike.
///
/// Every ambiguity here resolves toward LESS apparent headroom, because
/// overstating headroom is what sends work to a client that is already capped.
/// A record that names no bucket is not placed against any window at all.
///
/// `telling` takes the same facts, and keeps one that opposes another at its own stamp.
fn merge_account(
    account: &mut Account,
    telling: &mut Telling,
    limits: &Value,
    record: &Value,
    now: i64,
) {
    if limits.get_str("limit_id").is_none_or(str::is_empty) {
        return;
    }
    let Some(observed_at) = record.get_str("timestamp").and_then(vendor_timestamp) else {
        return;
    };
    if observed_at.saturating_sub(now) >= super::FUTURE_SKEW_SECS {
        return;
    }
    let credits = reported_credits(limits.get("credits"));
    let reached = reported_spend_control(limits.get("spend_control_reached"));
    if let Some(credits) = &credits {
        telling.credits.tell(observed_at, credits.clone());
    }
    if let Some(reached) = reached {
        telling.spend.tell(observed_at, reached);
    }
    account.absorb(&Account {
        credits: credits.clone().unwrap_or_default(),
        // A stamp is what says a fact was reported at all, so a field this
        // record did not usably state carries none.
        credits_observed_at: credits.map(|_| observed_at),
        spend_control_reached: reached,
        spend_observed_at: reached.map(|_| observed_at),
    });
}

/// One usable credit report, or `None` for absent, null or malformed state.
fn reported_credits(credits: Option<&Value>) -> Option<Credits> {
    let credits = credits?;
    if credits.get("unlimited") == Some(&Value::Bool(true)) {
        return Some(Credits::Unlimited);
    }
    if credits.get("has_credits") == Some(&Value::Bool(false)) {
        return Some(Credits::Exhausted);
    }
    if credits.get("has_credits") != Some(&Value::Bool(true)) {
        return None;
    }
    // Credits exist. Their amount is shown only when it can be shown exactly:
    // a plain decimal, normalized without changing its value, that fits.
    Some(
        match credits.get_str("balance").and_then(normalize_balance) {
            Some(balance) if balance.chars().count() <= CREDIT_BALANCE_MAX => {
                Credits::Available(balance)
            }
            Some(_) | None => Credits::AvailableUnknown,
        },
    )
}

/// One usable spend-control report, or `None` for absent, null or malformed.
fn reported_spend_control(reached: Option<&Value>) -> Option<bool> {
    match reached? {
        Value::Bool(reached) => Some(*reached),
        _ => None,
    }
}

/// The windows a record states, malformed ones included.
fn windows(limits: &Value) -> impl Iterator<Item = &Value> {
    [limits.get("primary"), limits.get("secondary")]
        .into_iter()
        .flatten()
        .filter(|value| !matches!(value, Value::Null))
}

fn quota_rows(limits: &Value, record: &Value, now: i64) -> Option<Vec<Row>> {
    let bucket = limits.get_str("limit_id")?.to_owned();
    let qualifier = limits.get_str("plan_type").map(str::to_owned);
    let observed_at = record.get_str("timestamp").and_then(vendor_timestamp);
    let mut rows: Vec<Row> = windows(limits)
        .map(|window| window_row(&bucket, qualifier.as_deref(), observed_at, window, now))
        .collect();
    if rows.is_empty() {
        rows.push(Row {
            bucket,
            qualifier,
            window_minutes: None,
            used_percent: None,
            resets_at: None,
            observed_at,
            status: Status::Unknown,
        });
    }
    Some(rows)
}

fn window_row(
    bucket: &str,
    qualifier: Option<&str>,
    observed_at: Option<i64>,
    window: &Value,
    now: i64,
) -> Row {
    let window_minutes = minutes(window.get("window_minutes"));
    let used_percent = percent(window.get("used_percent"));
    let resets_at = epoch(window.get("resets_at"));
    let status = if window_minutes.is_some() && used_percent.is_some() {
        freshness(observed_at, resets_at, now)
    } else {
        Status::Unknown
    };
    Row {
        bucket: bucket.to_owned(),
        qualifier: qualifier.map(str::to_owned),
        window_minutes,
        used_percent,
        resets_at,
        observed_at,
        status,
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::quota::{Account, Credits, ParseError, Status};
    use crate::time::Timestamp;

    const FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/quota/codex-rollout.jsonl");

    fn epoch(text: &str) -> i64 {
        Timestamp::parse(text).expect("fixture timestamp").epoch()
    }

    #[test]
    fn interleaved_buckets_keep_the_newest_observation_per_bucket() {
        let rows = parse(FIXTURE, true, epoch("2026-09-08T09:10:00Z"))
            .expect("fixture parses")
            .rows;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].bucket, "codex");
        assert_eq!(rows[0].window_minutes, Some(10_080));
        assert_eq!(rows[1].bucket, "codex_bengalfox");
        assert_eq!(rows[1].window_minutes, Some(300));
        assert_eq!(rows[1].used_percent.as_deref(), Some("3.5"));
        assert_eq!(rows[2].window_minutes, Some(10_080));
        assert_eq!(rows[2].used_percent.as_deref(), Some("12.0"));
        assert!(rows.iter().all(|row| row.status == Status::Fresh));
    }

    #[test]
    fn an_incomplete_final_record_is_skipped_without_refreshing_age() {
        let mut bytes = FIXTURE.to_vec();
        bytes.extend_from_slice(br#"{"timestamp":"2099-01-01T00:00:00Z""#);
        let rows = parse(&bytes, true, epoch("2026-09-08T09:10:00Z"))
            .expect("partial tail is not a record")
            .rows;
        let bengal = rows
            .iter()
            .find(|row| row.bucket == "codex_bengalfox")
            .expect("bucket remains");
        assert_eq!(bengal.observed_at, Some(epoch("2026-09-08T09:02:00Z")));
    }

    #[test]
    fn a_malformed_complete_record_is_a_read_error() {
        let mut bytes = FIXTURE.to_vec();
        bytes.extend_from_slice(b"{broken}\n");
        assert_eq!(
            parse(&bytes, true, epoch("2026-09-08T09:10:00Z")),
            Err(ParseError::Json)
        );
    }

    #[test]
    fn a_cap_cut_first_record_is_not_treated_as_malformed() {
        let mut bytes = b"middle of json}\n".to_vec();
        bytes.extend_from_slice(FIXTURE);
        assert_eq!(
            parse(&bytes, false, epoch("2026-09-08T09:10:00Z")),
            parse(FIXTURE, true, epoch("2026-09-08T09:10:00Z"))
        );
    }

    #[test]
    fn credits_and_spend_control_come_from_the_newest_record_that_carries_them() {
        let record = |credits: &str, spend: &str| {
            format!(
                r#"{{"timestamp":"2026-09-08T09:00:00Z","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","plan_type":"pro","primary":{{"used_percent":95.0,"window_minutes":10080,"resets_at":1789445400}},"secondary":null,"credits":{credits},"spend_control_reached":{spend}}}}}}}
"#
            )
        };
        let parsed =
            |text: String| parse(text.as_bytes(), true, 1_788_858_600).expect("record parses");

        let live = parsed(record(
            r#"{"has_credits":false,"unlimited":false,"balance":"0"}"#,
            "null",
        ));
        assert_eq!(live.account.credits, Credits::Exhausted);
        assert_eq!(live.account.spend_control_reached, None);
        assert_eq!(live.rows.len(), 1, "windows are unchanged by account facts");

        let unlimited = parsed(record(
            r#"{"has_credits":true,"unlimited":true,"balance":"0"}"#,
            "false",
        ));
        assert_eq!(unlimited.account.credits, Credits::Unlimited);
        assert_eq!(unlimited.account.spend_control_reached, Some(false));

        let balance = parsed(record(
            r#"{"has_credits":true,"unlimited":false,"balance":"12.50"}"#,
            "true",
        ));
        assert_eq!(
            balance.account.credits,
            Credits::Available("12.5".to_owned()),
            "the balance literal is normalized exactly"
        );
        assert_eq!(balance.account.spend_control_reached, Some(true));

        let hostile = parsed(record(
            &format!(
                r#"{{"has_credits":true,"unlimited":false,"balance":"{}"}}"#,
                "9".repeat(300)
            ),
            "true",
        ));
        assert_eq!(
            hostile.account.credits,
            Credits::AvailableUnknown,
            "a balance ae cannot state exactly is never shown clipped"
        );

        let absent = parse(FIXTURE, true, epoch("2026-09-08T09:10:00Z")).expect("fixture parses");
        assert_eq!(
            absent.account,
            Account::default(),
            "a client that reports no credit state gets none invented"
        );
    }

    #[test]
    fn a_proven_account_fact_survives_every_update_that_does_not_replace_it() {
        let capped = |timestamp: &str| {
            format!(
                r#"{{"timestamp":"{timestamp}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","plan_type":"pro","primary":{{"used_percent":95.0,"window_minutes":10080,"resets_at":1789445400}},"secondary":null,"credits":{{"has_credits":false,"unlimited":false,"balance":"0"}},"spend_control_reached":true}}}}}}
"#
            )
        };
        let now = epoch("2026-09-08T09:10:00Z");
        let account = |rollout: String| {
            parse(rollout.as_bytes(), true, now)
                .expect("rollout parses")
                .account
        };
        let proven = account(capped("2026-09-08T09:00:00Z"));
        assert!(proven.spend_capped(), "control: the cap is proven first");

        // Every shape that is not a newer valid account statement.
        for (label, later) in [
            (
                "rate_limits is null",
                r#"{"timestamp":"2026-09-08T09:05:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#,
            ),
            (
                "a valid bucket record carrying no account fields",
                r#"{"timestamp":"2026-09-08T09:05:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex_bengalfox","plan_type":"pro","primary":{"used_percent":4.0,"window_minutes":300,"resets_at":1789445400},"secondary":null}}}"#,
            ),
            (
                "malformed account fields",
                r#"{"timestamp":"2026-09-08T09:05:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","credits":7,"spend_control_reached":"yes"}}}"#,
            ),
            (
                "an unlimited claim with no timestamp of its own",
                r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"credits":{"has_credits":true,"unlimited":true,"balance":"0"}}}}"#,
            ),
            (
                "an older timestamp than the proven fact",
                r#"{"timestamp":"2026-09-08T08:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","credits":{"has_credits":true,"unlimited":true,"balance":"0"}}}}"#,
            ),
            (
                "a timestamp skewed into the future",
                r#"{"timestamp":"2026-09-08T09:20:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","credits":{"has_credits":true,"unlimited":true,"balance":"0"}}}}"#,
            ),
        ] {
            let held = account(capped("2026-09-08T09:00:00Z") + later + "\n");
            assert_eq!(held, proven, "{label} must not replace a proven account");
        }

        // A genuinely newer valid statement does replace it, whole.
        let cleared = account(
            capped("2026-09-08T09:00:00Z")
                + r#"{"timestamp":"2026-09-08T09:05:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","credits":{"has_credits":true,"unlimited":true,"balance":"0"},"spend_control_reached":false}}}"#
                + "\n",
        );
        assert_eq!(cleared.credits, Credits::Unlimited);
        assert_eq!(cleared.spend_control_reached, Some(false));
        assert!(!cleared.spend_capped());
        assert_eq!(
            (cleared.credits_observed_at, cleared.spend_observed_at),
            (
                Some(epoch("2026-09-08T09:05:00Z")),
                Some(epoch("2026-09-08T09:05:00Z"))
            ),
            "each fact carries its own provenance, not a window's"
        );

        // The windows are untouched by any of it.
        let rows = parse(
            (capped("2026-09-08T09:00:00Z")
                + r#"{"timestamp":"2026-09-08T09:05:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#
                + "\n")
                .as_bytes(),
            true,
            now,
        )
        .expect("rollout parses")
        .rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].used_percent.as_deref(), Some("95.0"));
        assert_eq!(rows[0].status, Status::Fresh);
    }

    #[test]
    fn a_proven_cap_lifts_only_on_an_explicit_false_and_each_fact_ages_on_its_own() {
        let now = epoch("2026-09-08T09:10:00Z");
        let at = |text: &str| epoch(text);
        let limits = |extra: &str| {
            format!(
                r#""limit_id":"codex","plan_type":"pro","primary":{{"used_percent":95.0,"window_minutes":10080,"resets_at":1789445400}},"secondary":null{extra}"#
            )
        };
        let record = |timestamp: &str, body: String| {
            format!(
                r#"{{"timestamp":"{timestamp}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{{body}}}}}}}
"#
            )
        };
        let capped = record(
            "2026-09-08T09:00:00Z",
            limits(
                r#","credits":{"has_credits":false,"unlimited":false,"balance":"0"},"spend_control_reached":true"#,
            ),
        );
        let account = |rollout: String| {
            parse(rollout.as_bytes(), true, now)
                .expect("rollout parses")
                .account
        };

        let proven = account(capped.clone());
        assert!(proven.spend_capped(), "control: the cap is proven");
        assert_eq!(proven.credits, Credits::Exhausted);
        assert_eq!(proven.spend_observed_at, Some(at("2026-09-08T09:00:00Z")));
        assert_eq!(proven.credits_observed_at, Some(at("2026-09-08T09:00:00Z")));

        // A newer valid record whose sibling spend field asserts nothing.
        for (label, spend) in [
            ("null", r#","spend_control_reached":null"#),
            ("a malformed string", r#","spend_control_reached":"yes""#),
            ("absent", ""),
        ] {
            let held = account(
                capped.clone()
                    + &record(
                        "2026-09-08T09:05:00Z",
                        limits(&format!(
                            r#","credits":{{"has_credits":true,"unlimited":false,"balance":"5.00"}}{spend}"#
                        )),
                    ),
            );
            assert!(
                held.spend_capped(),
                "{label} asserts nothing, so the proven cap stands"
            );
            assert_eq!(
                held.spend_observed_at,
                Some(at("2026-09-08T09:00:00Z")),
                "{label} must not refresh the age of the fact it did not report"
            );
            assert_eq!(
                held.credits,
                Credits::Available("5".to_owned()),
                "{label} still updates the field it does report"
            );
            assert_eq!(
                held.credits_observed_at,
                Some(at("2026-09-08T09:05:00Z")),
                "{label} ages the field it does report from its own stamp"
            );
        }

        // Only an explicit false lifts it.
        let lifted = account(
            capped.clone()
                + &record(
                    "2026-09-08T09:05:00Z",
                    limits(r#","spend_control_reached":false"#),
                ),
        );
        assert!(!lifted.spend_capped(), "an explicit false is an assertion");
        assert_eq!(lifted.spend_control_reached, Some(false));
        assert_eq!(lifted.spend_observed_at, Some(at("2026-09-08T09:05:00Z")));
        assert_eq!(
            lifted.credits,
            Credits::Exhausted,
            "and it leaves the credit fact it did not report alone"
        );

        // A record that names no bucket is not placed against any window.
        for bucketless in [
            r#""credits":{"has_credits":true,"unlimited":true,"balance":"0"}"#,
            r#""limit_id":"","credits":{"has_credits":true,"unlimited":true,"balance":"0"}"#,
        ] {
            let held =
                account(capped.clone() + &record("2026-09-08T09:05:00Z", bucketless.to_owned()));
            assert_eq!(held, proven, "a bucketless claim changes nothing");
        }
    }

    #[test]
    fn a_balance_too_long_to_state_is_available_rather_than_a_wrong_number() {
        let record = |balance: &str| {
            format!(
                r#"{{"timestamp":"2026-09-08T09:00:00Z","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","credits":{{"has_credits":true,"unlimited":false,"balance":"{balance}"}}}}}}}}
"#
            )
        };
        let credits = |balance: &str| {
            parse(
                record(balance).as_bytes(),
                true,
                epoch("2026-09-08T09:10:00Z"),
            )
            .expect("record parses")
            .account
            .credits
        };
        assert_eq!(credits("12.50"), Credits::Available("12.5".to_owned()));
        assert_eq!(
            credits("123456789"),
            Credits::Available("123456789".to_owned())
        );
        assert_eq!(
            credits("1234567890"),
            Credits::AvailableUnknown,
            "a literal ae cannot state exactly is never shown clipped"
        );
        assert_eq!(
            crate::quota::credits_label(&crate::quota::Policy::for_tests(
                None,
                Account {
                    credits: Credits::AvailableUnknown,
                    credits_observed_at: Some(1),
                    spend_control_reached: None,
                    spend_observed_at: None,
                }
            )),
            "available"
        );
    }

    #[test]
    fn missing_secondary_and_expired_windows_are_explicit() {
        let line = concat!(
            r#"{"timestamp":"2026-09-08T09:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","plan_type":"pro","primary":{"used_percent":7.0,"window_minutes":300,"resets_at":1788858000},"secondary":null}}}"#,
            "\n"
        );
        let rows = parse(line.as_bytes(), true, 1_788_858_000)
            .expect("record parses")
            .rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, Status::Unknown);
    }

    fn reading(ts: &str, windows: &str) -> String {
        format!(
            r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","plan_type":"pro",{windows}}}}}}}
"#
        )
    }

    fn primary(used: &str) -> String {
        format!(
            r#""primary":{{"used_percent":{used},"window_minutes":300,"resets_at":1788861600}},"secondary":null"#
        )
    }

    #[test]
    fn readings_are_kept_by_stamp_while_the_row_stays_the_last_record() {
        let text = [
            reading("2026-09-08T09:05:00Z", &primary("30.0")),
            reading("2026-09-08T09:00:00Z", &primary("20.0")),
            reading("2026-09-08T09:00:00Z", &primary("22.0")),
        ]
        .concat();
        let snapshot = parse(text.as_bytes(), true, epoch("2026-09-08T09:10:00Z")).expect("parses");
        assert_eq!(snapshot.rows[0].used_percent.as_deref(), Some("22.0"));
        let [series] = &snapshot.points[..] else {
            panic!("one window, one series");
        };
        assert_eq!(
            (series.bucket.as_str(), series.window_minutes),
            ("codex", 300)
        );
        assert_eq!(series.qualifier.as_deref(), Some("pro"));
        let seen: Vec<(i64, f64)> = series
            .points
            .iter()
            .map(|p| (p.observed_at, p.used))
            .collect();
        assert_eq!(
            seen,
            [
                (epoch("2026-09-08T09:00:00Z"), 22.0),
                (epoch("2026-09-08T09:05:00Z"), 30.0)
            ],
            "sorted by stamp; an equal stamp keeps the higher used"
        );
    }

    #[test]
    fn a_reading_missing_a_field_or_from_the_future_is_no_point_and_moves_no_row() {
        let now = epoch("2026-09-08T09:10:00Z");
        let good = reading("2026-09-08T09:00:00Z", &primary("20.0"));
        let baseline = parse(good.as_bytes(), true, now).expect("parses");
        let windows = [
            r#""primary":{"used_percent":40.0,"resets_at":1788861600},"secondary":null"#,
            r#""primary":{"window_minutes":300,"resets_at":1788861600},"secondary":null"#,
            r#""primary":{"used_percent":40.0,"window_minutes":300},"secondary":null"#,
            r#""primary":{"used_percent":-1,"window_minutes":300,"resets_at":1788861600},"secondary":null"#,
        ];
        for bad in windows {
            let text = format!("{good}{}", reading("2026-09-08T08:59:00Z", bad));
            let got = parse(text.as_bytes(), true, now).expect("parses");
            assert_eq!(got.points, baseline.points, "{bad}");
        }
        let future = format!(
            "{good}{}",
            reading("2026-09-08T09:15:00Z", &primary("50.0"))
        );
        assert_eq!(
            parse(future.as_bytes(), true, now).expect("parses").points,
            baseline.points,
            "a stamp 5 min ahead is skew, not a reading"
        );
    }

    #[test]
    fn every_window_of_a_record_is_its_own_series_and_retention_is_bounded() {
        let both = r#""primary":{"used_percent":5.0,"window_minutes":300,"resets_at":1788861600},"secondary":{"used_percent":9.0,"window_minutes":10080,"resets_at":1789445400}"#;
        let one = reading("2026-09-08T09:00:00Z", both);
        let snapshot = parse(one.as_bytes(), true, epoch("2026-09-08T09:10:00Z")).expect("parses");
        let windows: Vec<u32> = snapshot.points.iter().map(|s| s.window_minutes).collect();
        assert_eq!(windows, [300, 10_080]);
        let long: String = (0..90)
            .map(|minute| {
                reading(
                    &format!("2026-09-08T{:02}:{:02}:00Z", minute / 60 + 6, minute % 60),
                    &primary(&format!("{minute}.0")),
                )
            })
            .collect();
        let snapshot = parse(long.as_bytes(), true, epoch("2026-09-08T09:10:00Z")).expect("parses");
        let [series] = &snapshot.points[..] else {
            panic!("one window");
        };
        assert!(
            series.points.len() <= 32 && series.points.len() >= 15,
            "{}",
            series.points.len()
        );
        assert_eq!(
            series.points.last().map(|p| p.observed_at),
            Some(epoch("2026-09-08T07:29:00Z")),
            "the newest reading always survives thinning"
        );
    }

    /// The told rows as `used@second`, the told claims as they are, whatever their order.
    fn told(records: &[String]) -> (Vec<String>, Vec<Account>) {
        let now = epoch("2026-09-08T09:10:00Z");
        let parsed = parse(records.concat().as_bytes(), true, now).expect("records parse");
        let mut rows: Vec<String> = parsed
            .told
            .rows
            .expect("a parsed tail tells its own rows")
            .iter()
            .map(|row| {
                let used = row.used_percent.as_deref().unwrap_or("-");
                let at = row.observed_at.map_or(-1, |at| now - at);
                format!("{used}@{at}")
            })
            .collect();
        rows.sort();
        (rows, parsed.told.accounts)
    }

    fn told_record(stamp: &str, bucket: &str, used: Option<&str>, rest: &str) -> String {
        let window = used.map_or_else(
            || "null".to_owned(),
            |used| {
                format!(
                    r#"{{"used_percent":{used},"window_minutes":10080,"resets_at":1789445400}}"#
                )
            },
        );
        format!(
            "{{\"timestamp\":\"{stamp}\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"rate_limits\":{{\"limit_id\":\"{bucket}\",\"plan_type\":\"pro\",\"primary\":{window},\"secondary\":null{rest}}}}}}}\n"
        )
    }

    #[test]
    fn what_a_tail_tells_depends_on_its_stamps_and_never_on_its_record_order() {
        let at = |second: u8| format!("2026-09-08T09:09:{second:02}Z");
        let week = |second: u8, used: &str| told_record(&at(second), "codex", Some(used), "");
        let short = |second: u8, used: &str| week(second, used).replace("10080", "300");
        let blank = |second: u8| week(second, "null");
        let resetless = |second: u8| week(second, "10").replace("1789445400", "null");
        let silent = |second: u8| told_record(&at(second), "codex", None, "");
        let hollow = |second: u8| silent(second).replace("\"primary\":null", "\"primary\":{}");
        let future = told_record("2026-09-08T09:15:00Z", "codex", Some("3"), "");
        let near = told_record("2026-09-08T09:14:59Z", "codex", Some("3"), "");
        let unstamped = told_record("soon", "codex", Some("3"), "");
        let other = told_record(&at(1), "codex_other", Some("7"), "");
        let cases: &[([String; 2], &[&str])] = &[
            ([week(5, "94"), week(5, "100")], &["100@55", "94@55"]),
            ([week(5, "94"), week(5, "94")], &["94@55"]),
            ([week(4, "100"), week(5, "94")], &["94@55"]),
            ([week(5, "94"), short(6, "10")], &["10@54", "94@55"]),
            ([week(5, "94"), short(4, "10")], &["10@56", "94@55"]),
            ([week(5, "94"), blank(4)], &["94@55"]),
            ([week(5, "94"), blank(5)], &["-@55", "94@55"]),
            ([week(5, "94"), blank(6)], &["-@54", "94@55"]),
            ([week(5, "94"), resetless(4)], &["94@55"]),
            ([week(5, "94"), resetless(6)], &["10@54", "94@55"]),
            ([week(5, "94"), hollow(4)], &["-@56", "94@55"]),
            ([week(5, "94"), hollow(6)], &["-@54", "94@55"]),
            ([hollow(4), hollow(6)], &["-@54"]),
            ([week(5, "94"), silent(4)], &["94@55"]),
            ([week(5, "94"), silent(6)], &["94@55"]),
            ([silent(4), silent(6)], &[]),
            ([week(5, "94"), future.clone()], &["3@-300", "94@55"]),
            ([blank(5), future], &["-@55", "3@-300"]),
            ([week(5, "94"), near], &["3@-299"]),
            ([week(5, "94"), unstamped.clone()], &["3@-1", "94@55"]),
            ([unstamped.clone(), unstamped], &["3@-1"]),
            ([week(5, "94"), other], &["7@59", "94@55"]),
        ];
        for ([one, two], rows) in cases {
            for records in [[one.clone(), two.clone()], [two.clone(), one.clone()]] {
                let (seen, accounts) = told(&records);
                assert_eq!(seen, *rows, "{records:?}");
                assert!(accounts.is_empty(), "{accounts:?}");
            }
        }
    }

    #[test]
    fn every_account_claim_at_its_newest_stamp_is_told_and_the_first_stays_held() {
        let now = epoch("2026-09-08T09:10:00Z");
        let record = |before: i64, rest: &str| {
            told_record(
                &Timestamp::from_epoch(now - before).to_string(),
                "codex",
                Some("9"),
                rest,
            )
        };
        let claims = |records: &[String]| told(records).1;
        let cap = r#","spend_control_reached":true"#;
        let clear = r#","spend_control_reached":false"#;
        let spend = |before: i64, reached: bool| Account {
            spend_control_reached: Some(reached),
            spend_observed_at: Some(now - before),
            ..Account::default()
        };
        let credit = r#","credits":{"has_credits":true,"unlimited":false,"balance":"12"}"#;
        let empty = r#","credits":{"has_credits":false}"#;
        let credits = |before: i64, credits: Credits| Account {
            credits,
            credits_observed_at: Some(now - before),
            ..Account::default()
        };
        assert_eq!(
            claims(&[record(60, cap), record(60, clear), record(60, cap)]),
            [spend(60, true), spend(60, false)]
        );
        for records in [
            [record(60, cap), record(61, clear)],
            [record(61, clear), record(60, cap)],
        ] {
            assert_eq!(claims(&records), [spend(60, true)]);
        }
        let held = Credits::Available("12".to_owned());
        assert_eq!(
            claims(&[record(60, credit), record(60, empty), record(50, clear)]),
            [
                credits(60, held.clone()),
                credits(60, Credits::Exhausted),
                spend(50, false)
            ]
        );
        assert_eq!(
            claims(&[record(60, credit), record(59, empty)]),
            [credits(59, Credits::Exhausted)]
        );
        let opposed = [record(60, cap), record(60, clear)].concat();
        let view = parse(opposed.as_bytes(), true, now).expect("records parse");
        assert_eq!(view.account, spend(60, true));
        assert_eq!(view.rows.len(), 1);
    }

    #[test]
    fn ten_thousand_hostile_inputs_never_panic() {
        let mut state = 0xbb67_ae85_84ca_a73b_u64;
        for case in 0..10_000_usize {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let len = usize::try_from(state & 0xff).expect("bounded length");
            let mut bytes = Vec::with_capacity(len + 1);
            for offset in 0..len {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                bytes.push(state.to_le_bytes()[offset & 7]);
            }
            bytes.push(b'\n');
            let _ = parse(
                &bytes,
                state & 1 == 0,
                i64::try_from(case).expect("bounded case"),
            );
        }
    }
}
