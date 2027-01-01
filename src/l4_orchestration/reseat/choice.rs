//! `--conversation`: a person names the one conversation that a seat starts
//! on. ae proves the file and starts it or nothing. It does not check how that
//! conversation and the one it leaves are related.

use super::{
    Admitted, Ask, Ended, Halt, Moving, Parsed, Prepared, command, owner_command, pasteable,
};
use crate::autoreseat::CauseClass;
use crate::carry::{Crossing, Kind, Mode, Stamp};
use crate::forkid::Parent;
use crate::seat_relaunch::{canonical, global_clients, recorded_store, seat_work_dir};
use crate::tool::ToolKind;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The value of `--conversation`: the id, and the login that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Word {
    id: String,
    login: Option<String>,
}

/// Read `value` into `named`, which no earlier flag may have filled.
pub(super) fn word(value: &str, named: &mut Option<Word>) -> Result<(), String> {
    let (id, login) = value
        .split_once('@')
        .map_or((value, None), |(id, login)| (id, Some(login.to_owned())));
    if !crate::archive::is_canonical_uuid(id) || login.as_deref() == Some("") {
        return Err("Error: --conversation needs <id> or <id>@<login>.".to_owned());
    }
    let id = id.to_owned();
    if named.replace(Word { id, login }).is_some() {
        return Err("Error: --conversation names one conversation, once.".to_owned());
    }
    Ok(())
}

impl Word {
    /// The flag as a command repeats it.
    pub(super) fn flag(&self) -> String {
        let login = self.login.iter().map(|login| format!("@{login}"));
        let word: String = std::iter::once(self.id.clone()).chain(login).collect();
        format!(" --conversation {}", pasteable(&word))
    }
}

/// The conversation a person named, proven before the stop.
pub(super) struct Chosen {
    id: String,
    replaced: String,
    /// The store that holds it, which is also the start's own without a copy.
    pub(super) home: PathBuf,
    path: PathBuf,
    /// The file as the choice saw it.
    stamp: Stamp,
    /// No second choice, of any session, runs before this one is recorded.
    _lock: std::fs::File,
    _claim: std::fs::File,
}

impl Chosen {
    /// Its copy into the store of the start, `None` when it is there.
    pub(super) fn plan(&self, moving: &Moving, work_dir: &str) -> Option<crate::carry::Plan> {
        crate::carry::plan(&crate::carry::Move {
            from_binary: &moving.binary,
            to_binary: &moving.binary,
            tool: moving.tool,
            id: &self.id,
            work_dir: Path::new(work_dir),
            from: Some(&self.home),
            to: Some(&moving.account.as_ref()?.path),
        })
    }

    /// Whether the file is still the chosen one.
    pub(super) fn unmoved(&self) -> bool {
        crate::carry::pinned(&self.home, &self.path).is_ok_and(|now| now == self.stamp)
    }
}

/// Say what the seat records now. The next choice may run from here on.
pub(super) fn published(
    parsed: &Parsed,
    choice: Option<Chosen>,
    out: &mut impl Write,
) -> io::Result<()> {
    let Some(Chosen { id, replaced, .. }) = choice else {
        return Ok(());
    };
    parsed.ended.borrow_mut().left = None;
    let now = format!("'{}' records conversation {id}", parsed.agent);
    if id == replaced {
        return writeln!(out, "{now} in another login now.");
    }
    let note = "kept as prior. ae did not check how the two are related.";
    writeln!(out, "{now} now and leaves {replaced}, {note}")
}

/// The name and the store of every global login of `tool`, and of the default
/// one; `None` for a store that ae cannot name.
fn logins(dir: &Path, tool: ToolKind) -> Vec<(String, Option<PathBuf>)> {
    let mut logins: Vec<(String, Option<PathBuf>)> =
        global_clients(crate::config::global_config_of(dir).as_deref())
            .into_iter()
            .filter(|(_, of, _)| *of == tool)
            .map(|(label, _, home)| (label, home))
            .collect();
    let default = crate::doors::home().zip(tool.adapter().config_home_default);
    if let Some(store) = default.map(|(home, store)| home.join(store)) {
        let home = canonical(&store);
        if home.is_none() || !logins.iter().any(|(_, known)| *known == home) {
            logins.push((home.as_ref().unwrap_or(&store).display().to_string(), home));
        }
    }
    logins
}

/// Whether a person chooses for a stopped session, by the proof a resume takes.
pub(super) fn stopped(parsed: &Parsed, dir: &Path) -> bool {
    let gone = |server| {
        let seen = crate::session_launch::resume_absence(&server, &parsed.session, dir);
        seen.0 == crate::tmux::StopProbe::Absent
    };
    let chosen = parsed.ended.borrow().choice.is_some();
    chosen && crate::session_launch::recorded_server_resolved(dir).is_some_and(gone)
}

/// The one login that `word` names, with the file it holds.
fn found(seat: &Admitted<'_>, at: &Path, parsed: &Parsed, word: &Word) -> Result<PathBuf, String> {
    let id = &word.id;
    // A login ae cannot look into stays: it may hold the file too.
    let mut unseen = None;
    let mut held = logins(&seat.dir, seat.moving.tool);
    held.retain(|(name, home)| {
        let file = |home| crate::run::claude_transcript(home, at, id);
        let seen = home.as_deref().map(file);
        match seen.map(|file| crate::lifecycle::path_metadata(&file)) {
            Some(Ok(_)) => true,
            Some(Err(why)) if why.kind() == io::ErrorKind::NotFound => false,
            _ => {
                unseen = Some(name.clone());
                true
            }
        }
    });
    let wanted = |(name, _): &&(String, _)| word.login.as_ref().is_none_or(|w| w == name);
    let mut named = held.iter().filter(wanted);
    let why = match (named.next(), named.next(), &word.login) {
        _ if held.is_empty() => {
            return Err(format!(
                "no login holds {id} for the directory {}",
                at.display()
            ));
        }
        (None, _, Some(login)) => format!("login {login} does not hold {id}"),
        (Some((name, home)), None, login) if login.is_some() || unseen.is_none() => {
            let unnamed = || format!("ae cannot name the store of login {name}");
            return home.clone().ok_or_else(unnamed);
        }
        _ => match unseen {
            Some(name) => format!("ae cannot look into login {name}, which may hold {id} too"),
            None => format!("{id} lies in {} logins", held.len()),
        },
    };
    let commands = held.iter().map(|(name, _)| {
        let (id, login) = (id.clone(), Some(name.clone()));
        format!("\n  {}", command(parsed, Some(&Word { id, login })))
    });
    Err(why + ". Run one of:" + &commands.collect::<String>())
}

/// The choice this move makes, proven under the lifecycle lock and before the
/// stop; `None` for a move that names no conversation.
pub(super) fn prepare(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    err: &mut impl Write,
) -> Result<Option<Prepared>, Halt> {
    let Some(word) = ask.parsed.ended.borrow().choice.clone() else {
        return Ok(None);
    };
    match choose(ask, seat, locked, &word) {
        Ok((choice, checked)) => Ok(Some(Prepared {
            taken: false,
            prior: word.id,
            guard: None,
            successor: Some(crate::session_launch::launch_token(seat.moving.tool, None)),
            keeping: checked.is_none(),
            checked,
            choice: Some(choice),
        })),
        Err((class, why)) => {
            // A command that a person copies ends its line without a full stop.
            let stop = if why.contains('\n') { "" } else { "." };
            writeln!(err, "Error: {why}{stop}")?;
            Err(Halt::End(Ended::Refused(class)))
        }
    }
}

fn choose(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    locked: &[u8],
    word: &Word,
) -> Result<(Chosen, Option<Crossing>), (CauseClass, String)> {
    let other = |why: String| (CauseClass::Other, why);
    let (id, moving, slot) = (&word.id, &seat.moving, &seat.target.slot);
    let row = |key: &str| crate::lifecycle::meta_value(locked, &format!("{key}.{slot}"));
    let account = moving.account.as_ref();
    let Some(start) = account.filter(|_| moving.tool.names_its_conversation()) else {
        let why = "--conversation needs a start of Claude on a login that ae knows";
        return Err(other(why.to_owned()));
    };
    let lock = crate::lifecycle::sessions_dir(ask.root).join(".conversation-choice.lock");
    let lock = crate::store::lock(&lock, Duration::ZERO).map_err(|why| {
        let why = format!("another choice of a conversation runs, or its lock fails ({why})");
        (CauseClass::Lock, why)
    })?;
    let claim = crate::conversation::claim(&seat.dir)
        .map_err(|why| (CauseClass::Lock, format!("conversation claim lock: {why}")))?;
    let work_dir =
        seat_work_dir(locked, slot).map_err(|line| other(line.replacen("Error: ", "", 1)))?;
    let home = found(seat, Path::new(&work_dir), ask.parsed, word).map_err(other)?;
    let replaced = row("harness_session");
    let recorded = canonical(Path::new(recorded_store(&row("config_home"))));
    if *id == replaced && recorded.as_ref() == Some(&home) {
        let why = "is the recorded conversation, so an ordinary start opens it";
        return Err(other(format!("{id} {why}")));
    }
    let class = CauseClass::CarryUnreadable;
    let unread = |why: String| (class, format!("ae could not read {id} ({why})"));
    let path = crate::run::claude_transcript(&home, Path::new(&work_dir), id);
    let stamp = crate::carry::pinned(&home, &path).map_err(unread)?;
    let head = crate::forkid::head(&path);
    if head.is_none_or(|head| crate::forkid::parent(id, &head) == Parent::Unclear) {
        let why = "its first conversation row is not clear or not its own";
        return Err(unread(why.to_owned()));
    }
    let me = (ask.parsed.session.as_str(), slot.as_str());
    match crate::lifecycle::claims::recorded_elsewhere(ask.root, id, me) {
        Ok(None) => {}
        Ok(Some((session, slot))) => return Err(other(format!("{session}:{slot} records {id}"))),
        Err(why) => {
            let why = format!("ae cannot prove that no other seat records {id} ({why})");
            return Err(other(why));
        }
    }
    let choice = Chosen {
        id: id.clone(),
        replaced,
        home,
        path,
        stamp,
        _lock: lock,
        _claim: claim,
    };
    let Some(plan) = choice.plan(moving, &work_dir) else {
        return Ok((choice, None));
    };
    let mut known = logins(&seat.dir, moving.tool).into_iter();
    let known = known.find(|(_, home)| home.is_some() && *home == canonical(&start.path));
    let login = known.map_or_else(|| start.path.display().to_string(), |(name, _)| name);
    let holds = format!("login {login} holds another file of {id}");
    match crate::carry::run(&plan, Mode::Pin) {
        Ok(checked) if checked.would_archive() => Err((CauseClass::CarryTargetDiffers, holds)),
        Ok(checked) => Ok((choice, Some(checked))),
        Err(why) if why.kind() == Kind::TargetDiffers => {
            Err((CauseClass::CarryTargetDiffers, format!("{holds} ({why})")))
        }
        Err(why) => Err(unread(why.to_string())),
    }
}

/// An explicit pair can keep its own proven account. Read the locked row,
/// including its mode: an implicit store can have exactly the same path.
fn recorded_pair(
    ask: &Ask<'_>,
    seat: &Admitted<'_>,
    meta: &crate::meta::Meta,
    bytes: &[u8],
) -> bool {
    use crate::meta::{RecordedClient, RecordedConfigHome, RecordedConfigHomeBase};
    let slot = &seat.target.slot;
    let (Some(store), Some(label)) = (&seat.moving.account, &seat.moving.pair) else {
        return false;
    };
    store.base.is_none()
        && crate::meta::sole_value(bytes, &format!("seat.{slot}"))
            == Some(seat.target.agent.as_bytes())
        && meta.roster().iter().any(|row| {
            row.slot == *slot
                && row.name == seat.target.agent
                && row.profile.as_ref() == Some(&ask.parsed.profile)
                && matches!(&row.client, RecordedClient::Label(old) if old == label)
                && matches!(&row.config_home, RecordedConfigHome::Path(path) if path == &store.path)
                && row.config_home_base == RecordedConfigHomeBase::Missing
        })
}

/// Settle which conversation the tool works in, as every move does. A choice
/// asks its caller first, and goes no further when this look records a copy: the
/// person chose without knowing it.
pub(super) fn settle(ask: &Ask<'_>, seat: &Admitted<'_>, err: &mut impl Write) -> Result<(), Halt> {
    let (dir, at) = (&seat.dir, &seat.target);
    let bytes = || crate::meta::read_bytes(dir).unwrap_or_default();
    let row = |bytes: &[u8], key: &str| {
        crate::lifecycle::meta_value(bytes, &format!("{key}.{}", at.slot))
    };
    let recorded = |bytes: &[u8]| row(bytes, "harness_session");
    let (before, chosen) = (bytes(), ask.parsed.ended.borrow().choice.is_some());
    let caller = &seat.caller.display;
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&before));
    let pair = crate::lifecycle::meta_value(&before, "layout") == "lead-pair";
    // Both stamps of a seat must name one row, or neither may be there.
    let slot = ask.parsed.ended.borrow().slot.clone();
    let leads = meta.roster().iter().any(|row| {
        row.slot == slot && row.name == *caller && crate::roster::in_lead_pair(&row.slot, pair)
    });
    let outside = slot.is_empty() && caller.is_empty();
    let why = if chosen && !outside && !leads {
        "only the lead, the colead or a shell outside ae names a conversation".to_owned()
    } else if chosen
        && !(ToolKind::from_binary_name(&row(&before, "agent_bin")).names_its_conversation()
            && crate::archive::is_canonical_uuid(&recorded(&before)))
    {
        let why = "records no conversation of Claude, so --conversation cannot name one for it";
        format!("'{}' {why}", at.agent)
    } else {
        // Settlement can publish a fork. Refuse an unusable seat directory
        // before even this first change, also on an ordinary move.
        if let Err(line) = seat_work_dir(&before, &at.slot) {
            writeln!(err, "{line}")?;
            return Err(Halt::End(Ended::Refused(CauseClass::Other)));
        }
        if let Some(conflict) = &seat.moving.conflict
            && !recorded_pair(ask, seat, &meta, &before)
        {
            let session = crate::words::shell_word(&ask.parsed.session);
            let agent = crate::words::shell_word(&ask.parsed.agent);
            let prefix = format!("ae reseat {session} {agent} --using");
            let why = conflict.refusal(&prefix, &seat.from);
            writeln!(err, "{why}\nNothing was reseated.")?;
            // No owner retry of the contradictory selector on dispatch.
            return Err(Halt::End(Ended::Failed));
        }
        crate::forkid::settle_pane(dir, &at.server, &at.pane, &at.slot);
        let now = recorded(&bytes());
        if !chosen || now == recorded(&before) {
            return Ok(());
        }
        let agent = &at.agent;
        format!(
            "'{agent}' works in {now}, a conversation that ae has just recorded: run the command again"
        )
    };
    writeln!(err, "Error: {why}.")?;
    Err(Halt::End(Ended::Refused(CauseClass::Other)))
}

/// Say what a choice that ended early leaves: the seat as it was, or past the
/// stop the pane at its shell.
pub(super) fn left(parsed: &Parsed, how: Ended, err: &mut impl Write) -> io::Result<()> {
    let ended = parsed.ended.borrow();
    match (&ended.choice, ended.left) {
        (Some(_), Some(stopped)) => {
            let was = if stopped { "was stopped and " } else { "" };
            let (agent, again) = (&parsed.agent, owner_command(parsed));
            let line = "does not run. Nothing else was started. Run again:";
            writeln!(err, "'{agent}' {was}{line} {again}")
        }
        (Some(_), None) if matches!(how, Ended::Refused(_)) => {
            writeln!(err, "Nothing was stopped or reseated.")
        }
        _ => Ok(()),
    }
}
