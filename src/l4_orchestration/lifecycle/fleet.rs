//! Fleet consent travels with the operation. Neither worker lists sessions.

use super::{Proof, Stopper, lock, meta, one_live_id, sessions_dir, supervise_one};
use crate::install::sha256_hex;
use std::io::{self, Write};
use std::path::Path;

const CAUSES: [&str; 6] = [
    "has no positive server record",
    "cannot take the lifecycle lock. Retry shortly",
    "has no readable meta. Check its state",
    "cannot save a new session id. Check meta access",
    "cannot verify its new session id. Check its meta",
    "has an ambiguous or corrupt session id. Check its meta",
];

/// A refused name has no kill token. Bind its two log rows to the same directory and meta.
fn witness(dir: &Path) -> Option<String> {
    use crate::store::{Identity, node_meta, open};
    use std::os::unix::fs::MetadataExt as _;
    // Creating a sibling during the question changes the directory ctime.
    let node = node_meta(dir).ok().filter(std::fs::Metadata::is_dir)?;
    let identity = (node.dev(), node.ino());
    let file = node_meta(&open(dir).meta_path()).ok()?;
    let record = Identity::from_meta(&file)?;
    let digest = sha256_hex(&meta::read_bytes(dir).ok()?);
    let stamp = format!("{identity:?}:{record:?}:{digest}");
    Some(sha256_hex(stamp.as_bytes()))
}

/// Mint only on a truly absent row. A duplicate, a dash or a corrupt id is
/// not a legacy record. Hold one lock at a time, never across the question.
fn freeze(dir: &Path) -> Result<String, usize> {
    let bytes = meta::read_bytes(dir).map_err(|_| 2_usize)?;
    if !matches!(super::server_of(&bytes), super::ServerSelector::Positive(_)) {
        return Err(0);
    }
    if meta::first_value(&bytes, "session_id").is_none() {
        let id = crate::launch::generate_uuid();
        meta::rewrite(dir, "session_id", Some(&id)).map_err(|_| 3_usize)?;
        if one_live_id(dir).as_deref() != Ok(id.as_str()) {
            return Err(4);
        }
        return Ok(id);
    }
    one_live_id(dir).map_err(|()| 5)
}

pub(super) struct Frozen {
    pub(super) members: Vec<(String, String)>,
    pub(super) skipped: usize,
    refused: Vec<(String, String)>,
}

// A tmux continuation and a detached exec both have to carry this one word.
// Stay below the single-argument ceiling and never split a large fleet.
const MAX_PAYLOAD: usize = 64 * 1024;

fn refusal(value: &str) -> Option<(&'static str, &str)> {
    let (code, stamp) = value.split_once(':')?;
    let reason = *CAUSES
        .get(code.parse::<usize>().ok()?)
        .filter(|_| code.len() == 1)?;
    (stamp == "-" || (stamp.len() == 64 && stamp.bytes().all(|b| b.is_ascii_hexdigit())))
        .then_some((reason, stamp))
}

impl Frozen {
    pub(super) fn capture(
        root: &Path,
        names: Vec<String>,
        err: &mut impl Write,
    ) -> io::Result<Self> {
        let (mut members, mut refused) = (Vec::new(), Vec::new());
        for name in names {
            let dir = sessions_dir(root).join(&name);
            let held = lock(root, &name).ok();
            match held.as_ref().ok_or(1_usize).and_then(|_| freeze(&dir)) {
                Ok(id) => members.push((name, id)),
                Err(code) => {
                    let reason = CAUSES[code];
                    let stamp = held
                        .as_ref()
                        .and_then(|_| witness(&dir))
                        .unwrap_or_else(|| "-".to_owned());
                    writeln!(err, "Error: session '{name}' {reason}. Skipping it.")?;
                    if code == 0 {
                        writeln!(err, "  Resolve: 'ae doctor --refresh {name}'.")?;
                    }
                    refused.push((name, format!("{code}:{stamp}")));
                }
            }
        }
        Ok(Self {
            members,
            skipped: refused.len(),
            refused,
        })
    }

    pub(super) fn record(&self, root: &Path, who: &Stopper, err: &mut impl Write) {
        use super::{STOP_REQUEST_ACTION, STOP_RESULT_ACTION, lifecycle_event_line, with_reason};
        for (name, value) in &self.refused {
            let dir = sessions_dir(root).join(name);
            let held = lock(root, name);
            let request = with_reason("stop requested", &who.reason);
            let append = |action, summary: &str| {
                let row = lifecycle_event_line(name, who.journal_actor(), action, summary);
                crate::store::open(&dir).append_event(&row).is_ok()
            };
            if let Some((reason, stamp)) = refusal(value)
                && held.is_ok()
                && witness(&dir).as_deref() == Some(stamp)
                && append(STOP_REQUEST_ACTION, &request)
                && append(STOP_RESULT_ACTION, &format!("FAILED: '{name}' {reason}."))
            {
                continue;
            }
            let _ = writeln!(err, "Journal gap for '{name}'. Check log and identity.");
        }
    }

    pub(super) fn refusals(&self) -> Option<String> {
        Self::encode("--refused=".to_owned(), &self.refused)
    }

    /// Hex protects even pre-grammar names through both tmux parsers. Count
    /// and terminator make a truncated tail unusable even at a pair boundary.
    pub(super) fn payload(&self) -> Option<String> {
        let header = format!("--fleet={}:{}:", self.members.len(), self.skipped);
        Self::encode(header, &self.members)
    }

    fn encode(mut word: String, rows: &[(String, String)]) -> Option<String> {
        use std::fmt::Write as _;
        for (name, id) in rows {
            for byte in name.bytes() {
                write!(word, "{byte:02x}").ok()?;
            }
            write!(word, ":{id},").ok()?;
            if word.len() > MAX_PAYLOAD {
                return None;
            }
        }
        Some(word)
    }

    /// Validate every pair before the handoff or the first stop. A stale
    /// invocation must never fall back to counting today's sessions.
    pub(super) fn parse(word: &str, extra: &[String], handoff: bool) -> Option<Self> {
        if word.len() > MAX_PAYLOAD {
            return None;
        }
        let body = word.strip_prefix("--fleet=")?.strip_suffix(',')?;
        let (count, rest) = body.split_once(':')?;
        let (skips, pairs) = rest.split_once(':')?;
        let skipped = skips.parse::<usize>().ok()?;
        let failures = match (handoff && skipped > 0, extra) {
            (false, []) => None,
            (true, [arg]) if word.len() + arg.len() <= MAX_PAYLOAD => {
                Some(arg.strip_prefix("--refused=")?.strip_suffix(',')?)
            }
            _ => return None,
        };
        let mut names = std::collections::BTreeSet::new();
        let mut decode = |rows: &str, valid: fn(&str) -> bool| {
            let mut members = Vec::new();
            for pair in rows.split(',') {
                let (hex, id) = pair.split_once(':')?;
                if !hex.len().is_multiple_of(2)
                    || !hex.bytes().all(|b| b.is_ascii_hexdigit())
                    || !valid(id)
                {
                    return None;
                }
                let bytes = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                let name = String::from_utf8(bytes).ok()?;
                if name.is_empty()
                    || name.starts_with('.')
                    || name.contains(['/', '\0'])
                    || !names.insert(name.clone())
                {
                    return None;
                }
                members.push((name, id.to_owned()));
            }
            Some(members)
        };
        let members = decode(pairs, crate::archive::is_canonical_uuid)?;
        let refused = match failures {
            None => Vec::new(),
            Some(rows) => decode(rows, |s| refusal(s).is_some())?,
        };
        (members.len() == count.parse::<usize>().ok()? && (!handoff || refused.len() == skipped))
            .then_some(Self {
                members,
                skipped,
                refused,
            })
    }

    pub(super) fn supervise(
        &self,
        root: &Path,
        who: &Stopper,
        out: &mut impl Write,
        err: &mut impl Write,
    ) -> io::Result<u8> {
        let mut failed = self.skipped != 0;
        for (name, id) in &self.members {
            if supervise_one(root, name, Proof::Fleet(id), who, out, err)? != 0 {
                failed = true;
            }
        }
        Ok(u8::from(failed))
    }
}
