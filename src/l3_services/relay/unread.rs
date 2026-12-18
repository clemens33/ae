//! The unread replies and closures of the orchestrator's own relay claims.
//! This fold uses the fleet read's records. It reads no file and writes no
//! echo; only `relay --status` acknowledges a reply or closure.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    ATTEMPT, Claim, ECHO_ACTOR, RESULT, UnreadEntry, UnreadRelays, claimed_rows, console, echo_of,
    echoed_mark, opening_rows,
};
use crate::events::{Event, SessionKey};

/// One canonical session with a parsed session uuid and its raw lookup proof.
/// Its whole journal, when read; a held target with lost evidence is
/// distinct from a gone one.
pub(crate) struct RelayTarget<'a> {
    pub(crate) name: &'a str,
    pub(crate) uuid: &'a str,
    pub(crate) strict: bool,
    pub(crate) events: Option<&'a [Event]>,
}

/// The own journal's rows of an id and whether at least one attempt bears
/// the proved origin. A duplicated or damaged attempt still retains a told
/// key while its rows cannot prove another unread item.
#[derive(Default)]
struct OwnRows<'a> {
    rows: Vec<&'a Event>,
    claimed: bool,
}

fn own_rows<'a>(origin: &str, own: &'a [Event]) -> BTreeMap<&'a str, OwnRows<'a>> {
    let mut by_id = BTreeMap::<&str, OwnRows<'_>>::new();
    for event in own {
        let Some(id) = event
            .reference
            .as_deref()
            .filter(|id| crate::pulse::id_ok(id))
        else {
            continue;
        };
        if matches!(event.action.as_str(), ATTEMPT | RESULT)
            || (event.action == "chat" && event.actor == ECHO_ACTOR)
        {
            let held = by_id.entry(id).or_default();
            held.rows.push(event);
            held.claimed |= event.action == ATTEMPT
                && !origin.is_empty()
                && event.actor_session_id.value() == Some(origin);
        }
    }
    by_id
}

/// One whole own journal, with the read evidence of its targets. Only a
/// unique claim and opening can contribute a new unread item. Each target
/// needed by a claim is indexed once, then reused for its other claims.
pub(crate) fn unread(origin: &str, own: &[Event], targets: &[RelayTarget<'_>]) -> UnreadRelays {
    let mut unread = UnreadRelays::default();
    let mut held = BTreeMap::<&str, Option<&RelayTarget<'_>>>::new();
    let mut damaged = BTreeSet::new();
    for target in targets {
        if !target.strict {
            damaged.insert(target.uuid);
            continue;
        }
        held.entry(target.uuid)
            .and_modify(|held| *held = None)
            .or_insert(Some(target));
    }
    let mut reads = BTreeMap::new();
    for (id, rows) in own_rows(origin, own)
        .into_iter()
        .filter(|(_, rows)| rows.claimed)
    {
        unread.claimed_ids.insert(id.to_owned());
        let Ok(claim) = claimed_rows(&rows.rows.iter().copied(), own.len(), id, origin) else {
            unread.incomplete = true;
            continue;
        };
        let Some(holder) = held.get(claim.target_uuid.as_str()) else {
            // A parsed uuid with no strict raw holder is incomplete. A uuid
            // that has disappeared entirely is gone.
            unread.incomplete |= damaged.contains(claim.target_uuid.as_str());
            continue;
        };
        let Some((target, events)) = holder.and_then(|target| Some((target, target.events?)))
        else {
            unread.incomplete = true;
            continue;
        };
        let read = reads
            .entry(target.uuid)
            .or_insert_with(|| TargetRead::new(target.name, target.uuid, events));
        let opened = match read.opening(id, origin, &claim) {
            Ok(Some(at)) if read.is_current(id, at) => at,
            Ok(None) => continue,
            Ok(Some(_)) | Err(_) => {
                unread.incomplete = true;
                continue;
            }
        };
        let (mut marks, incomplete) = read.unread_marks(id, opened);
        unread.incomplete |= incomplete;
        for mark in rows
            .rows
            .iter()
            .filter_map(|event| echo_of(event, id))
            .filter_map(echoed_mark)
        {
            marks.remove(mark);
        }
        unread
            .entries
            .extend(marks.into_iter().map(|mark| UnreadEntry {
                id: id.to_owned(),
                session: target.name.to_owned(),
                mark: mark.to_owned(),
            }));
    }
    unread
}

/// The target request state in journal order, indexed by request id. The
/// status reader uses the same closure and admission evidence as `unread()`.
pub(super) struct TargetRead<'a> {
    events: &'a [Event],
    openings: BTreeMap<&'a str, Vec<(usize, &'a Event)>>,
    closures: BTreeMap<&'a str, Vec<(usize, &'a Event)>>,
    answers: BTreeMap<String, Vec<(usize, String)>>,
}

impl<'a> TargetRead<'a> {
    pub(super) fn new(name: &str, uuid: &str, events: &'a [Event]) -> Self {
        let mut read = Self {
            events,
            openings: BTreeMap::new(),
            closures: BTreeMap::new(),
            answers: BTreeMap::new(),
        };
        for (at, event) in events.iter().enumerate() {
            if crate::events::opens_request(&event.action)
                && let Some(id) = event.reference.as_deref()
            {
                read.openings.entry(id).or_default().push((at, event));
            }
        }
        for (at, request) in crate::session::request_closures(events, SessionKey::new(name, uuid)) {
            if let Some(id) = request.reference.as_deref() {
                read.closures.entry(id).or_default().push((at, request));
            }
        }
        for (id, at, seat) in console::lane::answer_records(name, events) {
            read.answers.entry(id).or_default().push((at, seat));
        }
        read
    }

    fn opening(&self, id: &str, origin: &str, claim: &Claim) -> Result<Option<usize>, String> {
        let rows = self.openings.get(id).map(Vec::as_slice).unwrap_or_default();
        opening_rows(rows.iter().copied(), id, origin, claim)
    }

    /// The request reader would judge a later opening instead, however the
    /// console lane might admit replies to its own earlier ask.
    fn is_current(&self, id: &str, at: usize) -> bool {
        self.openings
            .get(id)
            .and_then(|rows| rows.last())
            .is_some_and(|(newest, _)| *newest == at)
    }

    pub(super) fn answers(&self, id: &str) -> &[(usize, String)] {
        self.answers.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    /// The closure of this exact opening, by the ledger's first closure
    /// (including retirement by uuid). A later withdrawal cannot change the
    /// mark, even if it changes the displayed request status word.
    pub(super) fn terminal_mark(&self, id: &str, opened: usize) -> Option<&'static str> {
        if !self.is_current(id, opened) {
            return None;
        }
        let (at, _) = self
            .closures
            .get(id)?
            .iter()
            .find(|(_, request)| std::ptr::eq(*request, &raw const self.events[opened]))?;
        match self.events[*at].action.as_str() {
            "cancel" => Some("cancelled"),
            "retire" | crate::events::RETIRE_REQUEST => Some("retired"),
            _ => None,
        }
    }

    /// Each admitted answer nonce, or the terminal closure when no answer
    /// was admitted. A damaged nonce cannot name an unread key or an echo.
    fn unread_marks(&self, id: &str, opened: usize) -> (BTreeSet<&str>, bool) {
        let answers = self.answers(id);
        let mut marks = BTreeSet::new();
        let mut incomplete = false;
        if answers.is_empty() {
            marks.extend(self.terminal_mark(id, opened));
        } else {
            for (at, _) in answers {
                match console::stored_nonce(&self.events[*at]) {
                    Some(nonce) => {
                        marks.insert(nonce);
                    }
                    None => incomplete = true,
                }
            }
        }
        (marks, incomplete)
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture owns a scratch journal for the status echo repair"
)]
mod tests {
    use super::{RelayTarget, unread};
    use crate::events::Event;
    use std::fs;

    const OWN: &str = "11111111-1111-4111-8111-111111111111";
    const TARGET: &str = "22222222-2222-4222-8222-222222222222";
    const OTHER: &str = "33333333-3333-4333-8333-333333333333";
    const ID: &str = "ae-20261218T100000Z-00000001";

    fn event(line: &str) -> Event {
        Event::parse_line(line).unwrap_or_else(|why| panic!("fixture: {why}: {line}"))
    }

    fn claim(origin: &str) -> String {
        format!(
            r#"{{"ts":"2026-12-18T10:00:00Z","actor":"lead","action":"relay-attempt","ref":"{ID}","actor_session_id":"{origin}","target_slot":"main","target_session":"work","target_session_id":"{TARGET}"}}"#
        )
    }

    fn result(outcome: &str) -> Event {
        event(&format!(
            r#"{{"ts":"2026-12-18T10:00:01Z","actor":"lead","action":"relay-result","ref":"{ID}","outcome":"{outcome}"}}"#
        ))
    }

    fn ask() -> String {
        format!(
            r#"{{"ts":"2026-12-18T10:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"{ID}","relay_origin":"{OWN}","target_slot":"main","target_session":"work","target_session_id":"{TARGET}","target_server":"/s","target_pane":"%1","target_session_uuid":"{TARGET}"}}"#
        )
    }

    fn reply(nonce: &str, pane: &str) -> Event {
        event(&format!(
            r#"{{"ts":"2026-12-18T10:01:00Z","actor":"lead","action":"reply","target":"console:local","ref":"{ID}","actor_slot":"main","actor_session":"work","actor_session_id":"{TARGET}","caller_server":"/s","caller_pane":"{pane}","caller_session_uuid":"{TARGET}","body_file":"messages/{ID}.reply.{nonce}.txt"}}"#
        ))
    }

    fn echo(mark: &str) -> Event {
        event(&format!(
            r#"{{"ts":"2026-12-18T10:02:00Z","actor":"ae:relay","action":"chat","ref":"{ID}","summary":"reply {mark} from lead: done"}}"#
        ))
    }

    fn target(events: Option<&[Event]>) -> RelayTarget<'_> {
        RelayTarget {
            name: "renamed",
            uuid: TARGET,
            strict: true,
            events,
        }
    }

    #[test]
    fn rw_a_reply_requires_its_own_claim_and_admitted_opening() {
        let replies = [event(&ask()), reply("a1b2c3", "%1"), reply("d4e5f6", "%2")];
        let targets = [target(Some(&replies))];
        for outcome in ["sent", "uncertain", "not-delivered"] {
            let ours = [event(&claim(OWN)), result(outcome)];
            let got = unread(OWN, &ours, &targets);
            assert_eq!(got.entries.len(), 1);
            assert_eq!(got.entries[0].id, ID);
            assert_eq!(got.entries[0].mark, "a1b2c3");
            assert_eq!(got.entries[0].session, "renamed");
            assert!(!got.incomplete);
        }
        let foreign = [event(&claim(OTHER)), result("sent")];
        let got = unread(OWN, &foreign, &targets);
        assert!(got.entries.is_empty() && got.claimed_ids.is_empty());
        let competing = [event(&ask()), event(&ask()), reply("a1b2c3", "%1")];
        let got = unread(OWN, &[event(&claim(OWN))], &[target(Some(&competing))]);
        assert!(got.entries.is_empty() && got.incomplete);
        assert!(got.claimed_ids.contains(ID));
    }

    #[test]
    fn rw_nonce_read_echoes_clear_only_their_answer_and_damaged_claims_keep_told_ids() {
        let replies = [
            event(&ask()),
            reply("a1b2c3", "%1"),
            reply("d4e5f6", "%1"),
            reply("d4e5f6", "%1"),
        ];
        let own = [event(&claim(OWN)), result("sent"), echo("a1b2c3")];
        let targets = [target(Some(&replies))];
        let got = unread(OWN, &own, &targets);
        assert_eq!(got.entries.len(), 1);
        assert_eq!(got.entries[0].mark, "d4e5f6");
        let mut damaged = own.to_vec();
        damaged.push(result("uncertain"));
        let got = unread(OWN, &damaged, &targets);
        assert!(got.entries.is_empty() && got.incomplete);
        assert!(
            got.claimed_ids.contains(ID),
            "a duplicate result cannot forget a told key"
        );
        let malformed = [event(&ask()), reply("bad", "%1")];
        let got = unread(OWN, &own, &[target(Some(&malformed))]);
        assert!(got.entries.is_empty() && got.incomplete);
    }

    #[test]
    fn rw_an_opening_must_be_the_current_request_but_need_not_be_the_first_record() {
        let own = [event(&claim(OWN))];
        let unrelated = event(
            r#"{"ts":"2026-12-18T09:59:00Z","actor":"lead","action":"chat","summary":"before relay"}"#,
        );
        let rows = [unrelated.clone(), event(&ask()), reply("a1b2c3", "%1")];
        let got = unread(OWN, &own, &[target(Some(&rows))]);
        assert_eq!(got.entries.len(), 1);
        assert_eq!(got.entries[0].mark, "a1b2c3");
        assert!(!got.incomplete);

        let reopened = event(&format!(
            r#"{{"ts":"2026-12-18T10:02:00Z","actor":"another","action":"ask","target":"lead","ref":"{ID}"}}"#
        ));
        let rows = [unrelated, event(&ask()), reply("a1b2c3", "%1"), reopened];
        let got = unread(OWN, &own, &[target(Some(&rows))]);
        assert!(got.entries.is_empty() && got.incomplete);
        assert!(got.claimed_ids.contains(ID));
    }

    #[test]
    fn rw_a_held_unreadable_or_duplicated_target_is_incomplete_but_a_gone_target_is_not() {
        let own = [event(&claim(OWN))];
        let replies = [event(&ask()), reply("a1b2c3", "%1")];
        for targets in [
            vec![target(None)],
            vec![target(Some(&replies)), target(Some(&replies))],
        ] {
            let got = unread(OWN, &own, &targets);
            assert!(got.entries.is_empty() && got.incomplete);
            assert!(got.claimed_ids.contains(ID));
        }
        let replacement = RelayTarget {
            name: "work",
            uuid: OTHER,
            strict: true,
            events: Some(&replies),
        };
        let got = unread(OWN, &own, &[replacement]);
        assert!(got.entries.is_empty() && !got.incomplete);
        assert!(got.claimed_ids.contains(ID));
    }

    #[test]
    fn rw_retirement_then_withdrawal_keeps_the_first_terminal_mark_through_status_repair() {
        let retired = r#"{"ts":"2026-12-18T10:01:00Z","actor":"ae","action":"retire","target":"lead","target_slot":"main"}"#;
        let cancel = format!(
            r#"{{"ts":"2026-12-18T10:02:00Z","actor":"console:local","action":"cancel","ref":"{ID}"}}"#
        );
        let rows = [event(&ask()), event(retired), event(&cancel)];
        let own = [event(&claim(OWN))];
        let targets = [target(Some(&rows))];
        let got = unread(OWN, &own, &targets);
        assert_eq!(got.entries.len(), 1);
        assert_eq!(got.entries[0].mark, "retired");
        assert_eq!(unread(OWN, &own, &[target(Some(&rows[..2]))]), got);
        let terminal_echo = event(&format!(
            r#"{{"ts":"2026-12-18T10:02:00Z","actor":"ae:relay","action":"chat","ref":"{ID}","summary":"terminal retired"}}"#
        ));
        assert!(super::super::is_status_echo(&terminal_echo));
        let answered_late = [event(&ask()), event(retired), reply("d4e5f6", "%1")];
        let with_echo = [event(&claim(OWN)), terminal_echo];
        let got = unread(OWN, &with_echo, &[target(Some(&answered_late))]);
        assert_eq!(got.entries.len(), 1);
        assert_eq!(got.entries[0].mark, "d4e5f6");

        let root = std::env::temp_dir().join(format!("ae-relay-terminal-{}", std::process::id()));
        let caller = root.join("sessions/orch");
        let dir = root.join("sessions/renamed");
        fs::create_dir_all(&caller).unwrap_or_else(|why| panic!("caller fixture: {why}"));
        fs::create_dir_all(&dir).unwrap_or_else(|why| panic!("target fixture: {why}"));
        fs::write(caller.join("meta"), format!("session_id={OWN}\n"))
            .unwrap_or_else(|why| panic!("caller meta: {why}"));
        fs::write(dir.join("meta"), format!("session_id={TARGET}\n"))
            .unwrap_or_else(|why| panic!("target meta: {why}"));
        fs::write(caller.join("events.jsonl"), format!("{}\n", claim(OWN)))
            .unwrap_or_else(|why| panic!("own journal: {why}"));
        fs::write(
            dir.join("events.jsonl"),
            format!("{}\n{retired}\n{cancel}\n", ask()),
        )
        .unwrap_or_else(|why| panic!("target journal: {why}"));
        let claim =
            super::super::claimed(&own, ID, OWN).unwrap_or_else(|why| panic!("claim: {why}"));
        let mut found = super::super::Found {
            caller: caller.clone(),
            claim,
            request: "unknown",
            terminal: None,
            answers: Vec::new(),
            gap: None,
        };
        super::super::read_target(&mut found, ID, OWN)
            .unwrap_or_else(|why| panic!("status target: {why}"));
        assert_eq!(found.request, "cancelled");
        assert_eq!(found.terminal, Some("retired"));
        let read = || {
            super::super::strict_journal(&caller)
                .unwrap_or_else(|why| panic!("echo journal: {why}"))
                .1
        };
        for _ in 0..2 {
            super::super::repair(&found, ID, "uncertain")
                .unwrap_or_else(|why| panic!("status repair: {why}"));
            let own = read();
            let echoed: Vec<&str> = own
                .iter()
                .filter_map(|event| super::echo_of(event, ID))
                .filter(|summary| summary.starts_with("terminal "))
                .collect();
            assert_eq!(echoed, ["terminal retired"]);
            assert!(unread(OWN, &own, &targets).entries.is_empty());
        }
        fs::remove_dir_all(&root).unwrap_or_else(|why| panic!("fixture cleanup: {why}"));
    }
}
