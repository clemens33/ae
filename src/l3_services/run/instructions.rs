//! Whether a running seat holds the instructions this core renders for it now.
//! `ae list` and `ae brief` show every seat that fails the check with the exact
//! way to the current ones.
//!
//! An ordinary seat is judged by its proof file ([`crate::policy`],
//! [`observe`]), which `ae list`, `ae brief` and the watchdog's debt step read
//! through the one function here.
//!
//! The orchestrator's own seat ([`judge`]) is judged by the
//! `instructions.<slot>` row a start records ([`super::stamp_context`]).
//! The row is the fingerprint of the context the start rendered and handed the
//! seat, before the owner rules and conversation notices, or of the render a
//! landed watchdog update turn handed it since. A fingerprint other than the
//! current render's proves the seat stale, and so does an update turn the
//! watchdog claimed for the launch and never settled (it may have been
//! pasted), and, for the orchestrator seat, a launch-bound charter older than
//! the one its current prompt teaches. No fingerprint for the running launch
//! proves nothing either way: the seat's instructions are unverified.

use super::{ContextRoute, refresh};
use crate::digest::StaleInstructions;
use crate::policy::files::{self, OnDisk};
use crate::policy::{Age, Channel, Class, Now, Verdict, verdict};
use crate::procs::{Place, Starts};
use crate::refresh_facts::{Look, Refusal};
use crate::time::Timestamp;
use crate::tool::ToolKind;
use std::path::Path;

/// The session as the shell layer can address it: the caller owns the verb
/// list, which this layer may not read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Name<'a> {
    /// The session's proved inventory name, never a meta row.
    pub(crate) word: &'a str,
    /// Whether `ae <word>` reaches a command instead of the session.
    pub(crate) routed: bool,
    /// Whether `ae <word>` is the orchestrator verb, which reaches the role
    /// and not an ordinary session of that name.
    pub(crate) orchestrator_verb: bool,
    /// Whether a start takes `word` as a session name: the session grammar,
    /// which no quoting gets around.
    pub(crate) grammar: bool,
}

/// Every running process, when one of `proofs` names one to look for; `None`
/// when they could not be read.
pub(crate) fn starts<'a>(mut proofs: impl Iterator<Item = &'a OnDisk>) -> Option<Starts> {
    if proofs.any(|held| matches!(held, OnDisk::Proof(_))) {
        crate::procs::starts()
    } else {
        Some(Starts::default())
    }
}

/// What one look at an ordinary seat shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Observed {
    pub(crate) verdict: Verdict,
    /// The last update turn that landed in this launch brought the current
    /// render.
    sent: bool,
    /// The seat was handed a pointer to a spend policy in force.
    pointer: bool,
}

/// Whether `slot` is judged by [`judge`] and never by a proof: the proved
/// orchestrator seat, whose charter step owns its instructions.
pub(crate) fn is_charter_seat(dir: &Path, slot: &str) -> bool {
    super::seat_main(dir, slot)
}

/// Judge `slot` of the session at `dir`, whose meta reads `meta`, by the proof
/// `held` and the running `starts` ([`starts`]). `pane` is the root process of
/// the seat's pane: a proved process outside it is not the seat's, and one that
/// cannot be placed is not readable.
/// The caller asks only of a live seat. `None` when the proof or the seat
/// changed during the look. Reads, never writes.
pub(crate) fn observe(
    dir: &Path,
    meta: &[u8],
    (slot, pane): (&str, Option<u32>),
    held: &OnDisk,
    starts: Option<&Starts>,
) -> Option<Observed> {
    let (process, live) = match (held, starts) {
        // Nothing names a process, so there is none to compare.
        (OnDisk::Absent | OnDisk::Damaged | OnDisk::Blocked(_), _) => (String::new(), Some(true)),
        (OnDisk::Proof(_), None) => (String::new(), None),
        (OnDisk::Proof(proof), Some(starts)) => match proof.binding.pid() {
            None => (String::new(), Some(false)),
            Some(pid) => match starts.of(pane, pid) {
                Place::Inside(identity) => (format!("{pid}:{identity}"), Some(true)),
                Place::Gone => (String::new(), Some(false)),
                Place::Unknown => (String::new(), None),
            },
        },
    };
    let tool = ToolKind::from_binary_name(row(meta, "agent_bin", slot).unwrap_or_default());
    let mut now = Now {
        binding: files::binding_of(meta, slot, &process),
        live,
        channel: Channel::of(tool),
        render: Err(String::new()),
        spend: None,
        worker: false,
    };
    match super::current_texts(dir, slot) {
        Err(why) => {
            now.render = Err(crate::evidence::inert(
                why.lines().next().unwrap_or_default(),
            ));
        }
        Ok(texts) => {
            now.render = Ok(super::instructions_fingerprint(&texts.context));
            now.spend = texts.spend_digest();
            now.worker = texts.worker;
        }
    }
    let sent = row(meta, "launch_id", slot)
        .and_then(|launch| crate::meta::instructions_sent(meta, slot, launch))
        .is_some_and(|sent| now.render.as_deref() == Ok(sent));
    let mut visible = held.clone();
    if matches!(
        tool.adapter().launch.context,
        super::ContextChannel::SystemPromptFlag(_)
    ) && let OnDisk::Proof(proof) = &mut visible
        && let Some([Some(render), None]) =
            crate::meta::instructions_turns(meta, slot, &proof.binding.launch_id)
    {
        proof.live_prompt(&render);
    }
    let observed = Observed {
        verdict: verdict(visible.found(), &now),
        sent,
        pointer: now.worker && now.spend.is_some(),
    };
    // The render was read after the proof: only when both still stand did they
    // stand together.
    still(dir, meta, slot, held).then_some(observed)
}

/// Whether `slot` still has the whole binding that `meta` records, and the
/// proof `held`.
pub(crate) fn still(dir: &Path, meta: &[u8], slot: &str, held: &OnDisk) -> bool {
    unchanged(dir, meta, slot)
        && files::read_proof(dir, slot) == *held
        && crate::meta::read_bytes(dir)
            .is_ok_and(|now| files::binding_of(&now, slot, "") == files::binding_of(meta, slot, ""))
}

/// When and by whom the age of a debt is read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Clock {
    /// Unix seconds.
    pub(crate) now: i64,
    /// Whether a watchdog records debts for the session.
    pub(crate) watched: bool,
}

/// The fact to show for the ordinary seat `slot` that `observed` describes, or
/// `None` when there is nothing to show.
#[must_use]
pub(crate) fn fact(
    dir: &Path,
    meta: &[u8],
    slot: &str,
    name: Name<'_>,
    observed: Observed,
    clock: Clock,
    look: impl FnOnce() -> Option<Look>,
) -> Option<StaleInstructions> {
    let Observed {
        verdict,
        sent,
        pointer,
    } = observed;
    if verdict == Verdict::Current {
        return pointer.then_some(StaleInstructions::Pointer);
    }
    let session = crate::meta::session_id_of(meta);
    let seat = row(meta, "seat", slot).unwrap_or_default();
    let age = if clock.watched {
        files::owed_since(dir, (&session, slot, seat), clock.now)
            .map_or(Age::NotRecorded, |due| Age::Seen(clock.now - due.since))
    } else {
        Age::NoWatchdog
    };
    let recover = verdict
        .class()
        .and_then(|class| owed_way_back(dir, meta, slot, name, class))
        .map(|way| {
            if way.starts_with("ae refresh ") {
                refresh_now(dir, meta, slot, look, way)
            } else {
                way
            }
        });
    Some(StaleInstructions::Owed {
        verdict,
        age,
        sent,
        recover,
    })
}

/// How `slot`, which owes a debt of `class`, gets its current instructions;
/// `None` where nothing hands them over.
pub(crate) fn owed_way_back(
    dir: &Path,
    meta: &[u8],
    slot: &str,
    name: Name<'_>,
    class: Class,
) -> Option<String> {
    let tool = ToolKind::from_binary_name(row(meta, "agent_bin", slot).unwrap_or_default());
    let channel = Channel::of(tool);
    if class != Class::Spend
        && channel != Channel::None
        && slot != "main"
        && crate::requests::is_slot(slot)
        && awaiting_id(meta, slot, tool)
    {
        return Some("wait for its first turn, or answer a question in its pane".to_owned());
    }
    let route = || recovery(dir, meta, slot, super::context_route(tool), name);
    let session = crate::meta::first_value(meta, "work_dir").unwrap_or_default();
    let work = refresh::work_dir(meta, slot, &String::from_utf8_lossy(session));
    // Without its folder a seat has no render to compare, so any class can meet this.
    if channel == Channel::Measured
        && let Err(refresh::Gap::Directory(why)) = work
    {
        return Some(match crate::meta::raw_seat_work_dir(meta, slot) {
            Ok(Some(own)) => format!("restore its folder {own}"),
            _ => why,
        });
    }
    if channel == Channel::Measured
        && matches!(class, Class::Unproved | Class::Stale)
        && let Some(command) = refresh_command(dir, meta, slot, name)
    {
        let id = row(meta, "harness_session", slot).unwrap_or_default();
        let check = refresh::conversation(id)
            .and_then(|()| refresh::records(dir, meta, slot, tool, id, &work?));
        let reason = match check {
            Err(refresh::Gap::NoId) => "ae has not recorded its id",
            Err(refresh::Gap::Directory(why)) => return Some(why),
            Err(refresh::Gap::NoMarker) => "its start marker is gone",
            Err(refresh::Gap::NoHome) => return way_back(class, &channel, route),
            Err(refresh::Gap::NoFile) => match refresh::strict(dir, meta, slot, id) {
                Some(true) => "no file holds it",
                Some(false) => {
                    let agent = row(meta, "seat", slot)?;
                    return Some(format!(
                        "no saved conversation to keep; end the tool in its pane, then \
                         ae @{} relaunch {agent} (starts a fresh one)",
                        name.word
                    ));
                }
                None => return Some(command),
            },
            Ok(_) | Err(refresh::Gap::Unreadable(_) | refresh::Gap::BadMarker) => {
                return Some(command);
            }
        };
        return Some(format!(
            "a fresh conversation; ae cannot resume this one ({reason})"
        ));
    }
    way_back(class, &channel, route)
}

/// A plain spawn can omit the pending row for a client that supplies its
/// own id. A repeated or unreadable row is a damaged record.
fn awaiting_id(meta: &[u8], slot: &str, tool: ToolKind) -> bool {
    let key = format!("harness_session.{slot}");
    if meta
        .split(|&byte| byte == b'\n')
        .any(|line| line == key.as_bytes())
    {
        return false;
    }
    if crate::meta::first_value(meta, &key).is_some() {
        return row(meta, "harness_session", slot) == Some(crate::launch::PENDING);
    }
    !crate::launch::takes_launch_session_id(tool)
}

/// `command`, a refresh that ae names, behind what the person does first when
/// `ae refresh` would refuse what `look` shows of the seat now. A screen that ae
/// cannot read proves no rest.
fn refresh_now(
    dir: &Path,
    meta: &[u8],
    slot: &str,
    look: impl FnOnce() -> Option<Look>,
    command: String,
) -> String {
    let why = look().map_or(Some(Refusal::UnknownFrame), |look| {
        crate::refresh_facts::quiet(&look)
            .err()
            .map(|refused| refused.why)
    });
    let agent = row(meta, "seat", slot).unwrap_or_default();
    let declared = crate::state::quiet_until(dir, agent).filter(|until| *until > Timestamp::now());
    let first = match why.or(declared.map(|_| Refusal::Working)) {
        None => return command,
        Some(Refusal::Prompt) => return "answer the question in its pane first".to_owned(),
        Some(Refusal::Draft) => "Check and clear the input box first, then",
        Some(Refusal::Working) => "after its declared work ends,",
        Some(Refusal::Busy) => "after its turn ends,",
        Some(Refusal::Limit) => "after its usage limit resets,",
        Some(Refusal::Background) => "end its background job first, then",
        Some(_) => "look at its pane first and press nothing blind, then",
    };
    format!("{first} {command}")
}

/// The command that gives `slot` its current instructions and keeps its
/// conversation. `None` for a seat that `ae refresh` cannot name or would
/// always refuse: one whose exposures overflowed, one of a named instance, whose
/// sessions the `ae` on the path does not see, and one with a name outside the
/// grammar. A name that is also an ae command works, because it is an operand.
fn refresh_command(dir: &Path, meta: &[u8], slot: &str, name: Name<'_>) -> Option<String> {
    let agent = row(meta, "seat", slot)?;
    let instance = crate::doors::state_root(crate::shape::current())
        .is_some_and(|root| crate::instance::instance_of(&root).is_some());
    let overflowed =
        matches!(files::read_proof(dir, slot), OnDisk::Proof(proof) if proof.overflowed());
    (name.grammar && !instance && !overflowed && crate::config::is_agent_name(agent))
        .then(|| format!("ae refresh {} {agent}", name.word))
}

/// How a seat on `channel` that owes a debt of `class` gets its current
/// instructions, `None` where nothing hands them over. `route` is the command
/// that [`recovery`] names.
fn way_back(class: Class, channel: &Channel, route: impl FnOnce() -> String) -> Option<String> {
    if class == Class::Spend {
        return Some("the worker reads the Spawn instructions section of workspace.md again (ae cannot confirm it)".to_owned());
    }
    match channel {
        Channel::None => None,
        Channel::Unmeasured(_) => Some(format!("{} (effect not measured)", route())),
        Channel::Measured => Some(measured_way_back(&route())),
    }
}

/// The way back on a tool whose resume keeps what the conversation has read:
/// only a fresh conversation is proved, and no reading shows what a compaction
/// left.
fn measured_way_back(route: &str) -> String {
    if route == RENAME {
        return format!(
            "a fresh conversation; or {RENAME}, then stop, resume and /compact (ae cannot confirm it)"
        );
    }
    format!("a fresh conversation; or {route}, then /compact (ae cannot confirm it)")
}

/// The fact to show for the orchestrator's own seat `slot` of the session
/// `name` at `dir`, whose meta reads `meta`, or `None` when there is nothing to
/// show: the seat holds the current render, records no single launch, or runs a tool without a context
/// channel. The caller asks only of a running seat. Reads, never writes.
#[must_use]
pub(crate) fn judge(
    dir: &Path,
    meta: &[u8],
    slot: &str,
    name: Name<'_>,
) -> Option<StaleInstructions> {
    let launch = row(meta, "launch_id", slot).filter(|launch| !launch.is_empty())?;
    let tool = row(meta, "agent_bin", slot).unwrap_or_default();
    let route = super::context_route(ToolKind::from_binary_name(tool));
    if route == ContextRoute::NoChannel {
        return None;
    }
    let recover = recovery(dir, meta, slot, route, name);
    let fact = match super::current_context(dir, slot) {
        Err(why) => {
            let why = crate::evidence::inert(why.lines().next().unwrap_or_default());
            StaleInstructions::Unavailable { why, recover }
        }
        Ok((context, prompt)) => {
            let wanted = super::instructions_fingerprint(&context);
            match crate::meta::instructions_held(meta, slot, launch) {
                Some(held)
                    if held == wanted
                        && !crate::meta::instructions_uncertain(meta, slot, launch) =>
                {
                    return None;
                }
                Some(_) => StaleInstructions::Stale { recover },
                None if charter_behind(dir, meta, slot, launch, prompt.as_deref()) => {
                    StaleInstructions::Stale { recover }
                }
                None => StaleInstructions::Unrecorded { recover },
            }
        }
    };
    // The seat read, the render and the charter proof read the meta again: a
    // launch that replaced this one in between, a reseat included, would pair
    // this launch's fact and recovery with another seat. No fact is shown then.
    unchanged(dir, meta, slot).then_some(fact)
}

/// Whether the meta at `dir` still records the session, the agent and the
/// launch of `slot` that `meta` recorded: a launch id names one start.
fn unchanged(dir: &Path, meta: &[u8], slot: &str) -> bool {
    let Ok(now) = crate::meta::read_bytes(dir) else {
        return false;
    };
    let same = |key: &str| crate::meta::sole_value(&now, key) == crate::meta::sole_value(meta, key);
    same("session_id") && same(&format!("seat.{slot}")) && same(&format!("launch_id.{slot}"))
}

/// The one `<key>.<slot>` row of `meta` as text: `None` for no row, a repeated
/// row or one that is not UTF-8.
fn row<'a>(meta: &'a [u8], key: &str, slot: &str) -> Option<&'a str> {
    crate::meta::sole_value(meta, &format!("{key}.{slot}"))
        .and_then(|value| std::str::from_utf8(value).ok())
}

/// Whether `slot` is the orchestrator seat's main slot and its launch
/// `launch` recorded a charter older than the one `prompt`, its current
/// `[prompt] instructions`, teaches. The row rule of the watchdog's charter
/// step: only one `charter` row bound by one `charter_launch` row to this
/// launch counts as evidence.
fn charter_behind(dir: &Path, meta: &[u8], slot: &str, launch: &str, prompt: Option<&str>) -> bool {
    super::seat_charter(dir, slot, prompt)
        .is_some_and(|current| held_charter_below(meta, slot, launch, current))
}

/// Whether `meta` binds one `charter` row of `slot` by one `charter_launch`
/// row to the launch `launch`, and that charter is older than `current`.
fn held_charter_below(meta: &[u8], slot: &str, launch: &str, current: u32) -> bool {
    row(meta, "charter_launch", slot) == Some(launch)
        && row(meta, "charter", slot)
            .and_then(|held| held.parse::<u32>().ok())
            .is_some_and(|held| held < current)
}

/// The exact command that hands `slot` its current instructions, when one
/// exists, else the honest way there. The tool's context route decides first:
/// a tool whose exact resume hands no context (`FreshOnly`) needs a fresh
/// conversation in every role. A resuming tool gets a stop and a resume of the
/// session, which adopts a renamed orchestrator's saved seat overlay, and the
/// proved orchestrator under its canonical name gets a stop and `ae
/// orchestrator`. A named instance's sessions name that instance, because the
/// `ae` on the path starts the default root.
fn recovery(dir: &Path, meta: &[u8], slot: &str, route: ContextRoute, name: Name<'_>) -> String {
    let root = crate::doors::state_root(crate::shape::current());
    let orchestrator = root
        .as_deref()
        .is_some_and(|root| crate::meta::is_seat(meta, root));
    let instance = root
        .as_deref()
        .and_then(crate::instance::instance_of)
        .map(str::to_owned);
    if route == ContextRoute::FreshOnly {
        return fresh(dir, meta, slot, name, orchestrator, instance.is_none());
    }
    if let Some(instance) = instance {
        return format!("stop and resume the session with instance {instance}'s own ae command");
    }
    let Some(word) = command_word(name) else {
        return RENAME.to_owned();
    };
    match (name.orchestrator_verb, orchestrator) {
        (true, true) => format!("ae stop {word}; ae orchestrator"),
        (true, false) => RENAME.to_owned(),
        (false, _) => format!("ae stop {word}; ae {word} --resume"),
    }
}

/// What a session gets that no ae command can name.
const RENAME: &str = "rename the session first (no ae command can name it)";

/// The way to a fresh conversation for `slot`, whose tool's exact resume hands
/// no context. Only a spawned seat can be retired. A reboot starts fresh
/// conversations for the whole session from its `[workspace]` roster and the
/// plain project config, so it is offered only in the default root, outside
/// the orchestrator session, when the reboot's own gates pass and its roster
/// puts this agent in this slot again ([`crate::compact::reboot_keeps`]).
fn fresh(
    dir: &Path,
    meta: &[u8],
    slot: &str,
    name: Name<'_>,
    orchestrator: bool,
    default_root: bool,
) -> String {
    let seated = row(meta, "seat", slot).unwrap_or_default();
    let agent = crate::evidence::inert(seated);
    if slot.starts_with("spawned.") {
        return format!(
            "start a fresh conversation for {agent}: reseat it to another profile, or retire and respawn it (that loses its conversation)"
        );
    }
    if default_root
        && !orchestrator
        && !name.orchestrator_verb
        && let Some(word) = command_word(name)
        && let Some(keep) = crate::compact::reboot_keeps(dir, meta, slot, seated)
    {
        let flag = if keep { " --keep-history" } else { "" };
        return format!(
            "ae reboot{flag} {word} · fresh conversations for every seat of the session"
        );
    }
    format!("start a fresh conversation for {agent}: reseat it to another profile")
}

/// The session name as one shell word for an ae command, or `None` when no
/// command can name it: a routed verb reaches its command, `all` makes `ae
/// stop` stop the whole fleet, and a start refuses any name outside the
/// session grammar, even quoted.
fn command_word(name: Name<'_>) -> Option<String> {
    let word = name.word;
    (name.grammar && !name.routed && word != "all").then(|| word.to_owned())
}

/// The seat in `slot` of the session at `dir` has the conversation `id`, and ae can resume it: its rows in
/// the meta, its start marker and its file.
#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the fixture builds a private session directory"
)]
pub(crate) fn converses(dir: &Path, slot: &str, id: &str) {
    let home = std::fs::canonicalize(dir).expect("a session directory");
    let place = home.display().to_string();
    for (key, value) in [
        ("work_dir".to_owned(), place.as_str()),
        (format!("config_home.{slot}"), place.as_str()),
        (format!("harness_session.{slot}"), id),
    ] {
        crate::meta::rewrite(dir, &key, Some(value)).expect("a row of the meta");
    }
    super::publish_marker(&super::started_marker(dir, slot)).expect("a start marker");
    let kept = super::claude_transcript(&home, &home, id);
    std::fs::create_dir_all(kept.parent().expect("a store")).expect("a store");
    std::fs::write(kept, "{}\n").expect("a saved conversation");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(word: &str) -> Name<'_> {
        Name {
            word,
            routed: false,
            orchestrator_verb: false,
            grammar: true,
        }
    }

    #[test]
    fn a_command_names_a_session_only_when_every_ae_word_reaches_it() {
        assert_eq!(command_word(name("my-app")).as_deref(), Some("my-app"));
        assert_eq!(command_word(name("all")), None, "all stops the whole fleet");
        let outside = Name {
            grammar: false,
            ..name("my app")
        };
        assert_eq!(command_word(outside), None, "a name a start refuses");
        let routed = Name {
            routed: true,
            ..name("list")
        };
        assert_eq!(command_word(routed), None, "a routed verb");
    }

    #[test]
    fn the_way_back_names_what_ae_can_and_cannot_prove() {
        let route = || "ae stop s; ae s --resume".to_owned();
        let back = |class, channel| way_back(class, &channel, route);
        for class in [Class::Unproved, Class::Stale, Class::Unknown] {
            assert_eq!(
                back(class, Channel::Measured).as_deref(),
                Some(
                    "a fresh conversation; or ae stop s; ae s --resume, then /compact (ae cannot confirm it)"
                )
            );
        }
        assert_eq!(
            measured_way_back(RENAME),
            "a fresh conversation; or rename the session first (no ae command can name it), then stop, resume and /compact (ae cannot confirm it)"
        );
        assert_eq!(
            back(Class::Unmeasured, Channel::Unmeasured("gemini".to_owned())).as_deref(),
            Some("ae stop s; ae s --resume (effect not measured)")
        );
        assert_eq!(back(Class::Unknown, Channel::None), None);
        assert_eq!(
            back(Class::Spend, Channel::Measured).as_deref(),
            Some(
                "the worker reads the Spawn instructions section of workspace.md again (ae cannot confirm it)"
            )
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the case owns a private session directory"
    )]
    fn a_measured_seat_that_ae_can_name_gets_the_refresh() {
        let local = Local::new("named", "");
        let dir = local.dir();
        let seats = "mode=git\nseat.main=lead\nagent_bin.main=claude\nseat.worker.0=peer\nagent_bin.worker.0=codex\nseat.worker.1=g\nagent_bin.worker.1=gemini\nseat.worker.2=-x\nagent_bin.worker.2=claude\n";
        std::fs::write(dir.join("meta"), seats).expect("meta");
        for (at, slot) in ["main", "worker.0", "worker.1", "worker.2"]
            .iter()
            .enumerate()
        {
            converses(
                &dir,
                slot,
                &format!("11111111-1111-4111-8111-11111111111{at}"),
            );
        }
        let meta = std::fs::read(dir.join("meta")).expect("meta");
        let back =
            |slot: &str, word: Name<'_>, class| owed_way_back(&dir, &meta, slot, word, class);
        for class in [Class::Unproved, Class::Stale] {
            assert_eq!(
                back("main", name("my-app"), class).as_deref(),
                Some("ae refresh my-app lead")
            );
            assert_eq!(
                back("worker.0", name("my-app"), class).as_deref(),
                Some("ae refresh my-app peer")
            );
        }
        let routed = Name {
            routed: true,
            ..name("list")
        };
        assert_eq!(
            back("main", routed, Class::Stale).as_deref(),
            Some("ae refresh list lead"),
            "an operand is never read as a command"
        );
        let outside = Name {
            grammar: false,
            ..name("my app")
        };
        for (slot, word, class) in [
            ("main", name("my-app"), Class::Unknown),
            ("main", name("my-app"), Class::Spend),
            ("main", outside, Class::Stale),
            ("worker.1", name("my-app"), Class::Unmeasured),
            ("worker.2", name("my-app"), Class::Stale),
        ] {
            let way = back(slot, word, class).unwrap_or_default();
            assert!(!way.contains("ae refresh"), "{slot} {class:?}: {way}");
        }
    }

    /// FROZEN (slice wttrust): a worker without a conversation id has had no turn yet, or it stands
    /// at a question. A new conversation helps in neither case. A spawn from a plain profile records
    /// no id at all, and a launch or a spawn with a model of its own records `pending`.
    ///
    /// RED on `a620a86d2`: `a fresh conversation; or ae stop my-app; ae my-app --resume, then
    /// /compact (ae cannot confirm it)`.
    ///
    /// Kills: advice for `pending` alone, and advice that also reaches a damaged id, an id with two
    /// rows, a Claude without an id (ae gives it one at the start) or the lead.
    #[test]
    fn wttrust_a_worker_before_its_first_turn_is_told_to_wait_for_it() {
        let dir = Path::new("/nonexistent/ae-instructions/sess");
        let wait = "wait for its first turn, or answer a question in its pane";
        let owed = [Class::Unknown, Class::Unproved, Class::Stale];
        let back = |slot: &str, tool: &str, id: &str, class| {
            let meta = format!("mode=local\nseat.{slot}=bob\nagent_bin.{slot}={tool}\n{id}");
            owed_way_back(dir, meta.as_bytes(), slot, name("my-app"), class)
        };
        for slot in ["worker.0", "spawned.0"] {
            let pending = format!("harness_session.{slot}=pending\n");
            for id in [pending.as_str(), ""] {
                for class in owed {
                    let way = back(slot, "codex", id, class);
                    assert_eq!(way.as_deref(), Some(wait), "{slot} {id:?} {class:?}");
                }
                let spend = back(slot, "codex", id, Class::Spend).unwrap_or_default();
                assert!(
                    spend.contains("Spawn instructions section"),
                    "{slot}: {spend}"
                );
            }
        }
        let damaged = "harness_session.spawned.0=no id\n";
        let twice = "harness_session.spawned.0=pending\nharness_session.spawned.0=pending\n";
        let lead = "harness_session.main=pending\n";
        for (slot, tool, id) in [
            ("spawned.0", "codex", damaged),
            ("spawned.0", "codex", twice),
            ("spawned.0", "claude", ""),
            ("main", "codex", lead),
            ("main", "codex", ""),
        ] {
            for class in owed {
                let way = back(slot, tool, id, class).unwrap_or_default();
                assert!(
                    way.starts_with("a fresh conversation; "),
                    "control: {slot} {tool} {id:?} {class:?}: {way}"
                );
            }
        }
    }

    #[test]
    fn the_route_decides_the_recovery_before_the_role() {
        let dir = Path::new("/nonexistent/ae-instructions/sess");
        let meta = b"mode=git\nseat.main=lead\nseat.worker.0=peer\nseat.spawned.0=scout\n";
        let resume =
            |slot: &str, word: &str| recovery(dir, meta, slot, ContextRoute::Resume, name(word));
        assert_eq!(
            resume("main", "my-app"),
            "ae stop my-app; ae my-app --resume"
        );
        assert_eq!(
            resume("spawned.0", "my-app"),
            "ae stop my-app; ae my-app --resume"
        );
        assert_eq!(resume("main", "all"), RENAME);
        let unproved = Name {
            orchestrator_verb: true,
            ..name("orchestrator")
        };
        assert_eq!(
            recovery(dir, meta, "main", ContextRoute::Resume, unproved),
            RENAME,
            "ae orchestrator reaches the role, not an ordinary session of that name"
        );
        let fresh = |slot: &str| recovery(dir, meta, slot, ContextRoute::FreshOnly, name("my-app"));
        assert_eq!(
            fresh("spawned.0"),
            "start a fresh conversation for scout: reseat it to another profile, or retire and respawn it (that loses its conversation)"
        );
        assert_eq!(
            fresh("main"),
            "start a fresh conversation for lead: reseat it to another profile",
            "a git-mode session has no reboot"
        );
        assert_eq!(
            fresh("worker.0"),
            "start a fresh conversation for peer: reseat it to another profile"
        );
    }

    /// A scratch root holding one local session `sess` whose project config
    /// is `config`, removed on drop.
    struct Local(std::path::PathBuf);
    impl Local {
        #[allow(
            clippy::disallowed_methods,
            reason = "the fixture builds a real session directory"
        )]
        fn new(tag: &str, config: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("ae-instructions-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("sess")).expect("scratch");
            std::fs::write(root.join("config"), config).expect("config");
            let uuid = "11111111-1111-1111-1111-111111111111";
            let meta = format!(
                "session_id={uuid}\nmode=local\norigin={root}\nseat.main=lead\nprofile.main=cl\nharness_session.main={uuid}\nseat.worker.0=peer\nconfig={root}/config\n",
                root = root.display()
            );
            std::fs::write(root.join("sess").join("meta"), meta).expect("meta");
            Self(root)
        }
        fn dir(&self) -> std::path::PathBuf {
            self.0.join("sess")
        }
    }
    impl Drop for Local {
        #[allow(
            clippy::disallowed_methods,
            reason = "the fixture removes its own scratch root"
        )]
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_reboot_is_named_only_for_an_ordinary_seat_of_the_default_root_that_it_starts_again() {
        let plain = Local::new("reboot", "[workspace]\nmain = lead\nworkers = peer\n");
        let dir = plain.dir();
        let meta = crate::meta::read_bytes(&dir).expect("meta");
        let reboot = "ae reboot sess · fresh conversations for every seat of the session";
        let reseat = "start a fresh conversation for lead: reseat it to another profile";
        assert_eq!(
            fresh(&dir, &meta, "main", name("sess"), false, true),
            reboot
        );
        assert_eq!(
            fresh(&dir, &meta, "worker.0", name("sess"), false, true),
            reboot,
            "the roster starts peer as worker 0 again"
        );
        assert_eq!(
            fresh(&dir, &meta, "main", name("sess"), true, true),
            reseat,
            "a reboot loses the orchestrator role"
        );
        let verb = Name {
            orchestrator_verb: true,
            ..name("sess")
        };
        assert_eq!(
            fresh(&dir, &meta, "main", verb, false, true),
            reseat,
            "ae reboot cannot name the orchestrator session"
        );
        assert_eq!(
            fresh(&dir, &meta, "main", name("sess"), false, false),
            reseat,
            "a named instance's reboot is not the ae on the path"
        );
        let purge = Local::new(
            "purge",
            "[workspace]\nmain = lead\nworkers = peer\npurge_agent_history = true\n",
        );
        let dir = purge.dir();
        let meta = crate::meta::read_bytes(&dir).expect("meta");
        assert_eq!(
            fresh(&dir, &meta, "main", name("sess"), false, true),
            "ae reboot --keep-history sess · fresh conversations for every seat of the session"
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture rewrites a real session meta"
    )]
    fn a_fact_stands_only_while_the_session_the_agent_and_the_launch_it_read_stay() {
        let local = Local::new("unchanged", "[workspace]\nmain = lead\n");
        let dir = local.dir();
        let read = "session_id=S1\nseat.main=lead\nlaunch_id.main=L1\nother=1\n";
        std::fs::remove_file(dir.join("meta")).expect("no meta");
        assert!(!unchanged(&dir, read.as_bytes(), "main"), "no meta to read");
        for (now, stands, why) in [
            (read, true, "the same rows"),
            (
                "session_id=S1\nseat.main=lead\nlaunch_id.main=L1\nother=2\n",
                true,
                "an unrelated row changed",
            ),
            (
                "session_id=S2\nseat.main=lead\nlaunch_id.main=L1\n",
                false,
                "another session",
            ),
            (
                "session_id=S1\nseat.main=peer\nlaunch_id.main=L1\n",
                false,
                "another agent",
            ),
            (
                "session_id=S1\nseat.main=lead\nlaunch_id.main=L2\n",
                false,
                "another launch",
            ),
        ] {
            std::fs::write(dir.join("meta"), now).expect("meta");
            assert_eq!(unchanged(&dir, read.as_bytes(), "main"), stands, "{why}");
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes a real session meta and proof"
    )]
    fn a_look_stands_only_while_the_whole_binding_and_the_proof_stay() {
        let local = Local::new("still", "[workspace]\nmain = lead\n");
        let dir = local.dir();
        let read = "session_id=11111111-1111-1111-1111-111111111111\nseat.main=lead\nprofile.main=cl\nagent_bin.main=claude\nconfig_home.main=/h/.claude\nlaunch_id.main=L1\nharness_session.main=c1\n";
        let holds = |held: &OnDisk| still(&dir, read.as_bytes(), "main", held);
        std::fs::write(dir.join("meta"), read).expect("meta");
        assert!(holds(&OnDisk::Absent));
        assert!(!holds(&OnDisk::Damaged), "the proof was damaged then");
        for (from, to) in [
            ("harness_session.main=c1", "harness_session.main=c2"),
            ("agent_bin.main=claude", "agent_bin.main=codex"),
            ("config_home.main=/h/.claude", "config_home.main=/h/.other"),
            ("launch_id.main=L1", "launch_id.main=L2"),
        ] {
            std::fs::write(dir.join("meta"), read.replace(from, to)).expect("meta");
            assert!(!holds(&OnDisk::Absent), "{to}");
        }
        std::fs::write(dir.join("meta"), read).expect("meta");
        std::fs::write(files::proof_path(&dir, "main"), "version=1\n").expect("a proof");
        assert!(!holds(&OnDisk::Absent), "a proof came");
        assert!(holds(&OnDisk::Damaged));
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes a real session debt"
    )]
    fn a_fact_tells_the_age_of_this_seats_debt_and_a_current_seat_only_its_pointer() {
        let local = Local::new("fact", "[workspace]\nmain = lead\n");
        let dir = local.dir();
        let meta = crate::meta::read_bytes(&dir).expect("meta");
        let shows = |verdict: Verdict, pointer: bool, watched: bool| {
            let observed = Observed {
                verdict,
                sent: false,
                pointer,
            };
            let clock = Clock {
                now: 1_000,
                watched,
            };
            fact(&dir, &meta, "main", name("sess"), observed, clock, || None)
        };
        let age = |watched: bool| match shows(Verdict::Stale, true, watched) {
            Some(StaleInstructions::Owed { age, .. }) => age,
            other => panic!("{other:?}"),
        };
        assert_eq!(shows(Verdict::Current, false, true), None);
        assert_eq!(
            shows(Verdict::Current, true, true),
            Some(StaleInstructions::Pointer)
        );
        assert_eq!(age(true), Age::NotRecorded);
        let session = crate::meta::session_id_of(&meta);
        let due = crate::policy::Due::seen(None, &session, "lead", Class::Stale, 400);
        std::fs::write(files::due_path(&dir, "main"), due.render()).expect("a debt");
        assert_eq!(age(true), Age::Seen(600));
        assert_eq!(age(false), Age::NoWatchdog);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes a real session meta"
    )]
    fn only_a_worker_under_a_spend_policy_holds_a_pointer_to_it() {
        for (policy, pointed) in [("spawn_instructions = \"Ask first.\"\n", true), ("", false)] {
            let config = format!(
                "[profiles]\ncl = \"claude\"\n\n[prompt]\ninstructions = \"Work.\"\n{policy}"
            );
            let local = Local::new("pointer", &config);
            let dir = local.dir();
            let root = local.0.display();
            let meta = format!(
                "session=sess\nsession_id=11111111-1111-1111-1111-111111111111\nmode=local\norigin={root}\nwork_dir={root}\nconfig={root}/config\nseat.main=lead\nprofile.main=cl\nagent_bin.main=claude\nlaunch_id.main=L1\nseat.spawned.0=scout\nprofile.spawned.0=cl\nagent_bin.spawned.0=claude\nlaunch_id.spawned.0=L1\n"
            );
            std::fs::write(dir.join("meta"), &meta).expect("meta");
            let pointer = |slot: &str| {
                let none = Starts::default();
                let seat = (slot, None);
                let seen = observe(&dir, meta.as_bytes(), seat, &OnDisk::Absent, Some(&none))
                    .expect("nothing changed");
                assert_eq!(seen.verdict, Verdict::NotProved, "{slot}");
                seen.pointer
            };
            assert_eq!(pointer("spawned.0"), pointed);
            assert!(!pointer("main"), "a lead holds the whole policy");
        }
    }

    #[test]
    fn only_a_charter_bound_to_this_launch_and_older_than_the_current_one_is_behind() {
        for (meta, behind, why) in [
            (
                "charter_launch.main=L1\ncharter.main=9\n",
                true,
                "one older",
            ),
            (
                "charter_launch.main=L1\ncharter.main=10\n",
                false,
                "the current one",
            ),
            (
                "charter_launch.main=L1\ncharter.main=11\n",
                false,
                "a newer one",
            ),
            (
                "charter_launch.main=L0\ncharter.main=9\n",
                false,
                "another launch",
            ),
            ("charter.main=9\n", false, "no launch binding"),
            ("charter_launch.main=L1\n", false, "no charter row"),
            (
                "charter_launch.main=L1\ncharter.main=x\n",
                false,
                "not a number",
            ),
            (
                "charter_launch.main=L1\ncharter.main=9\ncharter.main=9\n",
                false,
                "a repeated row",
            ),
        ] {
            assert_eq!(
                held_charter_below(meta.as_bytes(), "main", "L1", 10),
                behind,
                "{why}"
            );
        }
    }
}
