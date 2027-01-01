//! A measurement only. Discard the title, paths and row bodies at each look.
use super::{Class, Meta, Path, Seat, Timestamp, V, Word};
use crate::quota::{Bounded::Ready, Budget};
use crate::store::{SourceRead, prove_real_directory};
use std::fmt::Write as _;

const SPINNER: [char; 8] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧'];

pub(crate) fn screen(title: Option<&str>) -> Word {
    match title {
        Some(s) if s.starts_with("⚠ Action required") => "",
        Some(s) if s.starts_with(SPINNER) => "busy",
        Some(s) if s == "grok" || s.ends_with(" - grok") => "idle",
        _ => "",
    }
}

fn home(dir: &Path, local: Option<&Path>, seat: &Seat) -> Option<std::path::PathBuf> {
    use crate::run::{env_lookup, read_seat_command};
    let Some(profile) = &seat.profile else {
        let cmd = crate::config::IdentityConfig::resolved_snapshot("grok");
        return crate::launch_cmd::grok_home(&cmd, &env_lookup);
    };
    let global = crate::config::global_config_of(dir);
    let cfg = crate::config::read_identity(global.as_deref(), local).ok()?;
    let home = crate::doors::home();
    let (name, slot, client) = (&seat.name, &seat.slot, &seat.client);
    let cmd = read_seat_command(&cfg, profile, name, slot, client, home.as_deref()).ok()?;
    crate::launch_cmd::grok_home(&cmd, &env_lookup)
}

fn encoded(cwd: &str) -> Option<String> {
    let mut name = String::new();
    for b in cwd.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            name.push(char::from(b));
        } else {
            write!(name, "%{b:02X}").ok()?;
        }
    }
    cwd.starts_with('/').then_some(name)
}

pub(super) fn read(
    dir: &Path,
    local: Option<&Path>,
    meta: &Meta,
    seat: &Seat,
    seen: &mut super::Seen,
) -> Option<Word> {
    let (key, pid) = seen.start.rsplit_once(':')?;
    let (slot, launch) = key.split_once(':')?;
    if slot != seat.slot || launch != meta.launch_id(slot)? {
        return None;
    }
    let pid = pid.parse().ok()?;
    let birth = crate::forkid::epoch(pid)?;
    let root = home(dir, local, seat)?;
    prove_real_directory(&root).ok()?;
    let SourceRead::Ready(bytes) =
        crate::store::read_nofollow_capped(&root.join("active_sessions.json"), 64 << 10).ok()?
    else {
        return None;
    };
    let sessions = root.join("sessions");
    prove_real_directory(&sessions).ok()?;
    let mut budget = Budget::local(4 << 20);
    let (mut newest, mut latest) = (None, i64::MIN);
    for (id, cwd) in active(&bytes, pid, birth)? {
        let project = sessions.join(cwd);
        let chat = project.join(&id);
        prove_real_directory(&project).ok()?;
        prove_real_directory(&chat).ok()?;
        let bytes = tail(&chat, "events.jsonl", &mut budget)?;
        if bytes.is_empty() {
            continue;
        }
        let (start, word) = events(&bytes, &id)?;
        if start > latest {
            newest = Some((word, chat, id));
            latest = start;
        } else if start == latest {
            newest = None;
        }
    }
    let (word, chat, id) = newest.filter(|_| latest / 1_000_000 >= birth)?;
    seen.row = if word == "running" {
        "turn_started"
    } else {
        "turn_ended"
    };
    if word == "failed" {
        let bytes = tail(&chat, "updates.jsonl", &mut budget)?;
        seen.end = Some(failure(&bytes, &id, latest)?);
    }
    Some(word)
}

fn active(bytes: &[u8], pid: u32, birth: i64) -> Option<Vec<(String, String)>> {
    let V::Arr(items) = crate::json::parse(std::str::from_utf8(bytes).ok()?).ok()? else {
        return None;
    };
    let mut chats = Vec::new();
    for item in items {
        if item.get("pid") != Some(&V::Num(i64::from(pid))) {
            continue;
        }
        let V::Num(at) = item.get("pid_start")? else {
            return None;
        };
        if *at / 1_000_000 != birth {
            continue;
        }
        let id = crate::usage::valid_id(item.get_str("session_id"))?;
        chats.push((id, encoded(item.get_str("cwd")?)?));
    }
    Some(chats)
}

fn tail(dir: &Path, file: &str, budget: &mut Budget) -> Option<Vec<u8>> {
    let Ready((mut bytes, aligned)) =
        crate::quota::bounded_tail(&dir.join(file), 1 << 20, budget).ok()?
    else {
        return None;
    };
    if !aligned {
        let cut = bytes.iter().position(|b| *b == b'\n')?;
        drop(bytes.drain(..=cut));
    }
    Some(bytes)
}

fn parse(line: &[u8]) -> Option<V> {
    crate::json::parse(super::record_text(line.strip_suffix(b"\n")?)?).ok()
}

fn events(bytes: &[u8], id: &str) -> Option<(i64, Word)> {
    let (mut start, mut word) = (None, "running");
    let (mut permission, mut question) = (false, false);
    for line in super::records(bytes) {
        let row = parse(line)?;
        let kind = row.get_str("type")?;
        match kind {
            "turn_started" => {
                if row.get_str("session_id")? != id {
                    return None;
                }
                start = Some(Timestamp::parse_micros(row.get_str("ts")?)?);
                (word, permission, question) = ("running", false, false);
            }
            "permission_requested" => permission = true,
            "permission_resolved" => permission = false,
            "tool_started" | "tool_completed"
                if row.get_str("tool_name") == Some("ask_user_question") =>
            {
                question = kind == "tool_started";
            }
            "turn_ended" => {
                word = match row.get_str("outcome")? {
                    "completed" | "cancelled" => "ended",
                    "error" => "failed",
                    _ => return None,
                };
            }
            _ => {}
        }
    }
    if word == "running" && (permission || question) {
        word = "question";
    }
    Some((start?, word))
}

fn failure(bytes: &[u8], id: &str, start: i64) -> Option<Class> {
    let mut class = None;
    for line in super::records(bytes) {
        let row = parse(line)?;
        let Some(params) = row.get("params") else {
            continue;
        };
        let Some(update) = params.get("update") else {
            continue;
        };
        if params.get_str("sessionId") != Some(id)
            || update.get_str("sessionUpdate") != Some("turn_completed")
        {
            continue;
        }
        let V::Num(at) = row.get("timestamp_us")? else {
            return None;
        };
        if *at < start {
            continue;
        }
        let error = update.get("error")?;
        let status = error.get("data").and_then(|d| d.get("http_status"));
        class = Some(match update.get_str("stop_reason")? {
            "rate_limit" => Class::Limit,
            "error" if status == Some(&V::Num(401)) => Class::Login,
            "error" => Class::Api,
            _ => return None,
        });
    }
    class
}

/// Exercise all three file decoders without a process or a store.
pub fn fuzz(bytes: &[u8]) {
    let _ = active(bytes, 1, 1);
    let _ = events(bytes, "id");
    let _ = failure(bytes, "id", 0);
}
