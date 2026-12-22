//! `teams resolve <nonce> (--not-sent|--sent <created-id>)` — the owner's
//! word on one post whose outcome the bridge cannot prove, and the status
//! rows that show every such post.
//!
//! An unresolved post holds its owner's later posts and, while inbound is
//! on, every new inbound root. Only proof settles it on its own: one copy of
//! the post found by a scan. The verb runs only while the daemon is stopped,
//! under the same locks as `start` and `stop`. It refuses `--not-sent` until
//! two consecutive complete scans found no copy, and it refuses every word
//! while a created id of the post is durable. One alerts line audits it.
//! Like `stop`, it acts on the recorded bridge source, admitted before the
//! control lock and again under it: a move that won the lock first is what it
//! weighs.

use std::io::Write;
use std::path::Path;

use crate::inventory::DurableRecord;
use crate::json::Value;
use crate::store;
use crate::teams::{
    Client, OwnerPlace, Resolution, ResolveError, UnresolvedView, Verdict, Worker, read_unresolved,
};
use crate::telegram::bridge::Paths;
use crate::telegram_lifecycle::control_lock_for;

use super::{
    CONTROL_WAIT, OwnerLock, Resolved, TEAMS, Typed, probe_owner, settings_of, source, state_dir,
};

/// The most bytes an owner's created id may hold.
pub(super) const ID_CAP: usize = 256;

/// The exact order an owner runs, printed with every unresolved post.
const ORDER: &str = "ae teams status -> ae teams stop -> ae teams resolve <nonce> --not-sent (after 2 clean scans) | --sent <created-id> -> ae teams start";

/// What a start does with a chat row written long before it.
const BACKLOG: &str = "a start posts no chat row older than start minus 600 s";

/// One parsed `resolve` request.
pub(super) struct Request {
    pub(super) nonce: String,
    pub(super) resolution: Resolution,
}

/// Parse the words after `resolve`; `None` is a usage error.
pub(super) fn parse(words: &[String]) -> Option<Request> {
    let [nonce, rest @ ..] = words else {
        return None;
    };
    let resolution = match rest {
        [flag] if flag == "--not-sent" => Resolution::NotSent,
        [flag, id] if flag == "--sent" => Resolution::Sent(id.clone()),
        _ => return None,
    };
    Some(Request {
        nonce: nonce.clone(),
        resolution,
    })
}

/// The age of an intent dispatched at `at`, as status prints it.
fn age(now: i64, at: i64) -> String {
    let secs = now.saturating_sub(at).max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h{:02}m", secs / 3600, secs % 3600 / 60)
    } else {
        format!("{}d{:02}h", secs / 86_400, secs % 86_400 / 3600)
    }
}

/// The durable session records under `ae_home`, read once per command.
fn records(ae_home: &Path) -> Vec<DurableRecord> {
    crate::inventory::durable_meta_records(&crate::inventory::Roots::under(ae_home)).records
}

/// The inventory name of the one durable session whose meta, as the
/// inventory read it, proves `session_id`; `dir`, when the owner names one,
/// must be its directory. A former incarnation, a foreign path, a meta the
/// inventory refused, an invalid name or two claimants prove nothing.
fn proven(records: &[DurableRecord], dir: Option<&Path>, session_id: &str) -> Option<String> {
    if session_id.is_empty() {
        return None;
    }
    let mut names = records
        .iter()
        .filter(|record| dir.is_none_or(|dir| record.path == dir))
        .filter(|record| {
            record
                .snapshot
                .meta
                .as_ref()
                .and_then(crate::meta::Meta::relay_target_id)
                .is_some_and(|id| id.eq_ignore_ascii_case(session_id))
        })
        .map(|record| record.name.as_str());
    let name = names.next()?;
    (names.next().is_none() && crate::config::is_session_name(name)).then(|| name.to_owned())
}

/// The owner kind and its session name: `?` unproven, `-` none.
fn owner_of(records: &[DurableRecord], place: &OwnerPlace) -> (&'static str, String) {
    let unknown = || "?".to_owned();
    match place {
        OwnerPlace::Row { dir, session_id } => (
            "row",
            proven(records, Some(dir.as_path()), session_id).unwrap_or_else(unknown),
        ),
        OwnerPlace::Decide { session_id } => (
            "decide",
            proven(records, None, session_id).unwrap_or_else(unknown),
        ),
        OwnerPlace::Ledger {
            chat: Some((_, dir, session_id)),
        } => (
            "ledger",
            proven(records, Some(dir.as_path()), session_id).unwrap_or_else(unknown),
        ),
        OwnerPlace::Ledger { chat: None } => ("ledger", "-".to_owned()),
        OwnerPlace::Notice => ("notice", "-".to_owned()),
    }
}

fn verdict(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Proved => "proved: created id durable, settlement pending",
        Verdict::OpenOne => "candidates 1 (open scan)",
        Verdict::OpenMany => "candidates many (open scan)",
        Verdict::Clean => "candidates 0",
        Verdict::Duplicate => "candidates many",
        Verdict::NotScanned => "no complete scan yet",
    }
}

/// The status rows of the unresolved posts; read only.
pub(super) fn write_status(
    paths: &Paths,
    digest: Option<&str>,
    now: i64,
    out: &mut impl Write,
) -> crate::error::Result<()> {
    let views = match read_unresolved(&state_dir(paths), digest) {
        Ok(Some((views, held))) if !views.is_empty() => (views, held),
        Ok(_) => {
            writeln!(out, "  unresolved: none")?;
            return Ok(());
        }
        Err(_) => {
            writeln!(out, "  unresolved: unreadable")?;
            return Ok(());
        }
    };
    let (views, held) = views;
    writeln!(
        out,
        "  unresolved: {} (inbound held: {held} roots; later posts of each owner wait)",
        views.len()
    )?;
    let records = records(&paths.ae_home);
    for view in &views {
        let (kind, session) = owner_of(&records, &view.owner);
        writeln!(
            out,
            "    {}  age {}  owner {kind}, session {session}  clean scans {}/2  scan: {}",
            view.nonce,
            age(now, view.at),
            view.clean,
            verdict(view.verdict)
        )?;
    }
    writeln!(out, "  resolve: {ORDER}")?;
    Ok(())
}

/// Write one refusal; nothing was resolved.
fn refuse(err: &mut impl Write, why: &str) -> crate::error::Result<u8> {
    writeln!(err, "ae teams: {why}; nothing was resolved")?;
    Ok(crate::state::EXIT_FAILED)
}

/// The words a refused resolution prints.
fn refusal(nonce: &str, why: ResolveError) -> String {
    match why {
        ResolveError::NotUnresolved => format!("no unresolved intent {nonce}"),
        ResolveError::KnownId => "that created id is already known".to_owned(),
        ResolveError::Proved => {
            format!("a created id of {nonce} is durable; the next start settles it")
        }
        ResolveError::OpenScanCandidate => format!("{nonce} has a candidate in the open scan"),
        ResolveError::TooFewCleanScans { clean } => format!("{nonce} has {clean} of 2 clean scans"),
        ResolveError::Io => "the resolution could not be written".to_owned(),
    }
}

/// The paths the typed flags admit now, as `status` resolves them: the
/// recorded source, or with none the typed flags, else the preamble. A
/// damaged source, or a typed path that differs from the recorded one, is
/// refused.
fn admit(
    ae_home: &Path,
    typed: &Typed,
    err: &mut impl Write,
) -> crate::error::Result<Result<Paths, u8>> {
    match typed.resolve(ae_home) {
        Resolved::Same(paths) => Ok(Ok(paths)),
        Resolved::Damaged => {
            let file = ae_home.join(TEAMS.state_dir).join(source::SOURCE_FILE);
            let why = format!("the bridge source is unreadable ({})", file.display());
            refuse(err, &why).map(Err)
        }
        Resolved::Differs(recorded, _) => {
            let why = format!(
                "the bridge runs from {} (home {}); a different --config or --home names no bridge here",
                recorded.config.display(),
                recorded.home.display()
            );
            refuse(err, &why).map(Err)
        }
    }
}

/// The opened worker under both locks, the paths admitted under the control
/// lock, and the unresolved posts read before the worker opened.
struct Opened {
    worker: Worker,
    paths: Paths,
    views: Vec<UnresolvedView>,
    _control: std::fs::File,
    _owner: std::fs::File,
}

/// Take the control and owner locks and open the bound store, or write the
/// refusal. Nothing is created for a state that is not there.
fn open(
    ae_home: &Path,
    typed: &Typed,
    now: i64,
    err: &mut impl Write,
) -> crate::error::Result<Result<Opened, u8>> {
    let paths = match admit(ae_home, typed, err)? {
        Ok(paths) => paths,
        Err(code) => return Ok(Err(code)),
    };
    let state = state_dir(&paths);
    // The control lock would make the state directory: it is proved first.
    match store::source_presence(&state) {
        store::SourcePresence::Absent => return refuse(err, "no bridge state").map(Err),
        _ if store::prove_real_directory(&state).is_err() => {
            let why = format!("{} is not a real directory", state.display());
            return refuse(err, &why).map(Err);
        }
        _ => {}
    }
    // A bad config refuses before the lock file is made.
    if settings_of(&paths, err)?.is_none() {
        return Ok(Err(crate::state::EXIT_FAILED));
    }
    let Ok(control) = control_lock_for(&TEAMS, &paths.ae_home, CONTROL_WAIT) else {
        return refuse(err, "busy (start/stop in progress) — try again").map(Err);
    };
    // A start that won the lock first may have moved the source: the paths
    // and their settings are taken again under the lock.
    let paths = match admit(ae_home, typed, err)? {
        Ok(paths) => paths,
        Err(code) => return Ok(Err(code)),
    };
    let Some(settings) = settings_of(&paths, err)? else {
        return Ok(Err(crate::state::EXIT_FAILED));
    };
    let owner = match probe_owner(&state) {
        OwnerLock::Free(file) => file,
        OwnerLock::Held => {
            return refuse(err, "the bridge daemon runs: run ae teams stop first").map(Err);
        }
        OwnerLock::Absent => return refuse(err, "no bridge state (no owner lock)").map(Err),
        OwnerLock::Unprobed => {
            return refuse(err, "state unknown (the owner lock could not be probed)").map(Err);
        }
    };
    // A store is proved bound before a worker opens it: an open would
    // bootstrap an unbound state.
    let views = match read_unresolved(&state, Some(&settings.binding_digest())) {
        Ok(Some((views, _))) => views,
        Ok(None) => return refuse(err, "no bridge state bound to this target").map(Err),
        Err(_) => return refuse(err, "the bridge state is unreadable").map(Err),
    };
    match Worker::open(Client::new(settings), &state, now) {
        Ok(worker) => Ok(Ok(Opened {
            worker,
            paths,
            views,
            _control: control,
            _owner: owner,
        })),
        Err(why) => refuse(err, &format!("cannot open the bridge state ({why:?})")).map(Err),
    }
}

/// The one audit line of a resolution.
fn audit_line(nonce: &str, resolution: &Resolution, actor: &str, now: i64) -> String {
    let mut fields = vec![("nonce", Value::str(nonce))];
    match resolution {
        Resolution::NotSent => fields.push(("resolution", Value::str("not-sent"))),
        Resolution::Sent(id) => {
            fields.push(("resolution", Value::str("sent")));
            fields.push(("id", Value::str(id.as_str())));
        }
    }
    fields.push(("actor", Value::str(actor)));
    format!(
        "{} teams resolve {}\n",
        crate::time::Timestamp::from_epoch(now),
        Value::obj(fields).render()
    )
}

/// `teams resolve` for the caller `actor` at `now`, on the paths
/// `typed` admits under the control lock.
pub(super) fn resolve(
    ae_home: &Path,
    typed: &Typed,
    request: &Request,
    actor: &str,
    now: i64,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    if let Resolution::Sent(id) = &request.resolution
        && (id.is_empty() || id.len() > ID_CAP || id.chars().any(char::is_control))
    {
        let why = format!("a created id is 1 to {ID_CAP} bytes without control characters");
        return refuse(err, &why);
    }
    let mut opened = match open(ae_home, typed, now, err)? {
        Ok(opened) => opened,
        Err(code) => return Ok(code),
    };
    let nonce = request.nonce.as_str();
    if let Err(why) = opened
        .worker
        .resolve_checked(nonce, request.resolution.clone())
    {
        return refuse(err, &refusal(nonce, why));
    }
    let how = match &request.resolution {
        Resolution::NotSent => "not sent".to_owned(),
        Resolution::Sent(id) => format!("sent {}", Value::str(id.as_str()).render()),
    };
    let line = audit_line(nonce, &request.resolution, actor, now);
    if opened.worker.append_alert(&line).is_err() {
        let alerts = state_dir(&opened.paths).join("alerts");
        writeln!(
            err,
            "ae teams: resolved but not audited: {nonce} as {how} ({})",
            alerts.display()
        )?;
        return Ok(crate::state::EXIT_FAILED);
    }
    let records = records(&opened.paths.ae_home);
    let (kind, session) = opened
        .views
        .iter()
        .find(|view| view.nonce == nonce)
        .map_or(("?", "?".to_owned()), |view| {
            owner_of(&records, &view.owner)
        });
    writeln!(
        out,
        "ae teams: resolved {nonce} as {how} (owner {kind}, session {session})"
    )?;
    let status = opened.worker.status();
    // A created id can be durable while its settlement still waits, for
    // example on a missing outbound cursor: the intent stays unresolved.
    if status.unresolved.iter().any(|open| open == nonce) {
        writeln!(
            out,
            "  settlement pending: {nonce} stays unresolved until a start settles it; the owner's later posts wait"
        )?;
    } else {
        let effect = match request.resolution {
            Resolution::NotSent => {
                "the owner's post goes out again under a new nonce, then its later posts"
            }
            Resolution::Sent(_) => "the post counts as made; the owner's later posts follow",
        };
        writeln!(out, "  next start: {effect}")?;
    }
    if status.unresolved.is_empty() {
        writeln!(
            out,
            "  next start: inbound routes ({} held roots)",
            status.held
        )?;
    } else {
        let left = status.unresolved.len();
        writeln!(out, "  next start: inbound stays held ({left} unresolved)")?;
    }
    writeln!(out, "  posts: {BACKLOG}")?;
    Ok(0)
}
