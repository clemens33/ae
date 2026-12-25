//! `--conversation list`: the family of the seat's conversation, for a person
//! to read. It writes no file and asks no tool, and ae chooses none.

use super::choice::{self, Word};
use super::{Parsed, command};
use crate::forkid::{Parent, family};
use crate::seat_relaunch::{canonical, recorded_store, usable_work_dir};
use crate::time::Timestamp;
use crate::tool::ToolKind;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

/// The most files the list names as not read.
const UNREAD: usize = 20;

/// The whole text for the seat that `parsed` names, or the one line of the refusal.
pub(super) fn sheet(root: &Path, parsed: &Parsed) -> Result<String, String> {
    let (session, agent) = (&parsed.session, &parsed.agent);
    let dir = crate::lifecycle::sessions_dir(root).join(session);
    let named = crate::session_launch::name::is_session_name(session);
    let bytes = named.then(|| crate::meta::read_bytes(&dir).ok()).flatten();
    let bytes =
        bytes.ok_or_else(|| format!("Error: no session named '{session}' that ae could read."))?;
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let seat = meta.roster().iter().find(|row| row.name == *agent);
    let seat = seat.ok_or_else(|| format!("Error: '{agent}' is no seat of '{session}'."))?;
    let row = |key: &str| crate::lifecycle::meta_value(&bytes, &format!("{key}.{}", seat.slot));
    let tool = ToolKind::from_binary_name(&row("agent_bin"));
    let recorded = row("harness_session");
    if !(tool.names_its_conversation() && crate::archive::is_canonical_uuid(&recorded)) {
        return Err(format!("Error: '{agent}' {}.", choice::NONE_RECORDED));
    }
    let work_dir = usable_work_dir(&bytes)?;
    let mut logins = choice::logins(&dir, tool);
    let mut known = BTreeSet::new();
    logins.retain(|(_, home)| home.is_none() || known.insert(home.clone()));
    let store = canonical(Path::new(recorded_store(&row("config_home"))));
    let here = logins
        .iter()
        .position(|(_, home)| home.is_some() && *home == store);
    let found = family::read(
        (&recorded, here),
        &logins,
        Path::new(&work_dir),
        family::CAPS,
    );
    let here = here.map(|at| &logins[at].0);
    let place = here.map_or_else(
        || "a login that no global client names, not searched".to_owned(),
        |login| format!("login {login}"),
    );
    let mut text = format!(
        "{session}:{agent} records {recorded} ({place}). Its family, by last own turn, oldest \
         first, UTC:\n"
    );
    let mut moves = "";
    for file in &found.members {
        let (id, login) = (file.id.clone(), file.login.clone());
        let mine = id == recorded && Some(&login) == here;
        let _ = write!(text, "  {id}  login {login}");
        if let Parent::Of(up) = &file.parent {
            let _ = write!(text, ", copy of {up}");
        }
        let turns = file
            .turns
            .map(|(first, last)| (minute(first), minute(last)));
        let _ = match turns {
            _ if file.parent == Parent::Unclear => writeln!(text, ", recorded, no file found"),
            None => write!(text, ", no own turn seen"),
            Some((first, last)) => write!(text, ", own turns {first} to {last}"),
        };
        if file.parent != Parent::Unclear {
            text += if mine { ", recorded\n" } else { "\n" };
        }
        if !mine {
            let login = Some(login);
            let _ = writeln!(text, "      {}", command(parsed, Some(&Word { id, login })));
            moves = "A command keeps the recorded profile. Add --using <profile[@client]> to \
                     start in another login.\n";
        }
    }
    for file in found.unread.iter().take(UNREAD) {
        let _ = writeln!(text, "  not read: {} in login {}", file.id, file.login);
    }
    if let more @ 1.. = found.unread.len().saturating_sub(UNREAD) {
        let _ = writeln!(text, "  not read: {more} more files");
    }
    for gap in &found.gaps {
        let _ = writeln!(text, "  incomplete: {gap}");
    }
    text += moves;
    if choice::stopped(parsed, &dir) {
        text += "The session is stopped: resume it first, then list again.\n";
    }
    Ok(text + "The times are information. ae chooses none.\n")
}

/// The UTC minute of `micros`.
fn minute(micros: i64) -> String {
    let time = Timestamp::from_epoch(micros.div_euclid(1_000_000)).to_string();
    format!("{}Z", time.get(..16).unwrap_or(&time))
}
