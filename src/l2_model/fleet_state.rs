//! Bounded readers for the private fleet directory. No persisted word becomes a path.

pub(crate) const STATES: [&str; 5] = ["ok", "failed", "timeout", "limit", "skipped"];

/// A completed index record names a positive item, a seat and a known outcome.
#[must_use]
pub fn row(line: &str) -> Option<(usize, &str, &str)> {
    let mut fields = line.split('\t');
    let n = fields.next()?.parse::<usize>().ok()?;
    let seat = fields.next()?;
    let status = fields.next()?;
    fields.next()?.parse::<u64>().ok()?;
    let account = fields.next()?;
    (n > 0
        && !seat.is_empty()
        && !account.is_empty()
        && fields.next().is_none()
        && STATES.contains(&status))
    .then_some((n, seat, status))
}

/// Number of successful answers required for each item.
#[must_use]
pub fn copies(header: &str) -> Option<usize> {
    let (digest, n) = header.split_once('\t')?;
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    n.parse().ok().filter(|&value| value > 0)
}
