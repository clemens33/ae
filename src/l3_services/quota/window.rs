//! The pure window rules of one quota scope: which reading of a window stands,
//! when it proves an account has nothing left, and one row as a window. The
//! seat legs and the profile advice ask the same rules, so they cannot disagree.

use super::Status;

/// What a judged percentage reads when nothing is left.
pub(crate) const FULL: f64 = 100.0;

/// One quota window that binds a candidate, judged by the quota module.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub judged: f64,
    /// The one classifier put this window at critical.
    pub critical: bool,
    /// The vendor stated a length of at least a day ([`crate::quota::proven_long`]):
    /// only such a window decides headroom.
    pub long: bool,
    pub observed_at: i64,
    pub resets_at: Option<i64>,
    pub status: Status,
    /// The window as the quota table names it, for a record.
    pub label: String,
}

/// One row as the quota module judges it: the effective percentage, the one
/// classifier's level, and whether the number still stands at `now`.
pub(crate) fn window(
    group: &crate::quota::Group,
    row: &crate::quota::Row,
    now: i64,
) -> Option<Window> {
    let reading = crate::quota::Reading::of(group.policy.clone(), row.clone())?;
    let judged = crate::quota::Classified::first(reading);
    let status = match row.status {
        crate::quota::Status::Fresh | crate::quota::Status::Stale => {
            crate::quota::freshness(row.observed_at, row.resets_at, now)
        }
        other => other,
    };
    Some(Window {
        judged: judged.judged(),
        critical: judged.level() == crate::quota::QuotaLevel::Critical,
        long: crate::quota::proven_long(row.window_minutes),
        observed_at: judged.observed_at(),
        resets_at: row.resets_at,
        status,
        label: crate::quota::window_name(row),
    })
}

/// Per window the newest usable reading rules: a usable reading is dropped
/// when a usable reading of the same window, `key`, was observed strictly
/// later, stale or fresh alike. A tie keeps both, so the worse still decides;
/// a reading ae cannot use neither rules nor is ruled, and is kept as it is.
/// Order is kept.
#[must_use]
pub fn current<K: PartialEq>(windows: Vec<(K, Window)>) -> Vec<(K, Window)> {
    let superseded: Vec<bool> = windows
        .iter()
        .map(|(key, window)| superseded(key, window, windows.iter().map(|(k, w)| (k, w))))
        .collect();
    windows
        .into_iter()
        .zip(superseded)
        .filter_map(|(entry, gone)| (!gone).then_some(entry))
        .collect()
}

/// Whether the usable reading `window` of `key` is ruled out by a usable
/// reading of the same key among `readings` observed strictly later: the one
/// rule of [`current`], also for a spend cap a reading carries (#311).
#[must_use]
pub fn superseded<'a, K: PartialEq + 'a>(
    key: &K,
    window: &Window,
    mut readings: impl Iterator<Item = (&'a K, &'a Window)>,
) -> bool {
    usable(window)
        && readings.any(|(other, newer)| {
            other == key && usable(newer) && newer.observed_at > window.observed_at
        })
}

/// The fresh window that proves an account has nothing left, or that a fresh
/// row reports its spend cap. Per window the newest reading rules: a healthy
/// reading as new as an exhausted one takes its proof away, an older one
/// cannot, and another window never does. Stale and unknown rows prove nothing.
#[must_use]
pub fn exhausted(windows: &[(crate::quota::WindowKey, Window)], capped: bool) -> Option<Window> {
    let fresh = || {
        windows
            .iter()
            .filter(|(_, row)| row.status == Status::Fresh)
    };
    let worst = |left: &&Window, right: &&Window| left.judged.total_cmp(&right.judged);
    if capped {
        let window = fresh().map(|(_, row)| row).max_by(worst)?;
        return Some(Window {
            judged: FULL,
            ..window.clone()
        });
    }
    let answered = |key: &crate::quota::WindowKey, full: &Window| {
        fresh().any(|(other, row)| {
            other == key && row.judged < FULL && row.observed_at >= full.observed_at
        })
    };
    fresh()
        .filter(|(key, row)| row.judged >= FULL && !answered(key, row))
        .map(|(_, row)| row)
        .max_by(worst)
        .cloned()
}

/// A window whose number still stands: read before its reset. The status
/// carries that, because `quota::freshness` reads a passed reset as unknown.
pub(crate) fn usable(window: &Window) -> bool {
    matches!(window.status, Status::Fresh | Status::Stale)
}
