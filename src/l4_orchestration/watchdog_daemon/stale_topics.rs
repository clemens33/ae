//! The stale-topic section of the orchestrator's overview: the reads behind
//! [`crate::topic::stale`], all of them of the orchestrator's own session.
//!
//! The section rides an overview that is due for another reason, as the relay
//! line does: it never enters the overview hash, so it makes no turn due.

use std::collections::BTreeSet;
use std::path::Path;

use crate::digest::SessionEntry;
use crate::listing::World;
use crate::store::SourceRead;
use crate::time::Timestamp;
use crate::topic::stale::{self, Facts};

/// Append the section to the overview text `rendered`, on lines of its own.
/// `dir` is the state directory of the orchestrator's session `name`, and only
/// that session's entry of `world` is read.
pub(super) fn append(rendered: &mut String, dir: &Path, name: &str, world: &World) {
    let own = world.sessions.iter().find(|entry| entry.name == name);
    let Some(section) = section(dir, own, world.now) else {
        return;
    };
    if !rendered.is_empty() && !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    rendered.push_str(&section);
    rendered.push('\n');
}

/// The section for the session in `dir`, whose fleet entry is `own`. It reads
/// the live memo and the board and writes nothing. `None` when no topic is
/// stale and every topic could be judged.
fn section(dir: &Path, own: Option<&SessionEntry>, now: Timestamp) -> Option<String> {
    let path = dir.join(crate::store::MEMO);
    let memo = match crate::store::read_capped(&path, crate::topic::MEMO_MAX) {
        Ok(SourceRead::Ready(bytes)) => bytes,
        Ok(SourceRead::Absent) => return None,
        Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => {
            return stale::section(&[], &[format!("memo: {why}")]);
        }
        Err(crate::store::Oversized) => {
            return stale::section(&[], &["memo: exceeds 8 MiB".to_owned()]);
        }
    };
    let cards = crate::topic::cards(&[crate::topic::Source {
        session: String::new(),
        uuid: String::new(),
        incarnation: 0,
        memo,
    }]);
    if cards.is_empty() {
        return None;
    }
    let mut unknown = Vec::new();
    let decided = match crate::deskstore::read(dir) {
        Ok(desk) => Some(decided(desk.as_ref())),
        Err(why) => {
            unknown.push(format!("board: {why}"));
            None
        }
    };
    let unreadable = cards
        .iter()
        .filter(|card| card.unreadable.is_some())
        .count();
    if unreadable > 0 {
        unknown.push(format!("{unreadable} without a readable state"));
    }
    let facts = Facts {
        now,
        others_done: own.is_some_and(others_done),
        decided,
    };
    stale::section(&stale::stale(&cards, &facts), &unknown)
}

/// The slugs the DECIDE items of `desk` tag; none without a board.
fn decided(desk: Option<&crate::desk::Desk>) -> BTreeSet<String> {
    desk.into_iter()
        .flat_map(|desk| &desk.items)
        .filter(|item| item.id.section == crate::desk::Section::Decide)
        .flat_map(|item| crate::topic::decide_tags(&item.text))
        .map(str::to_owned)
        .collect()
}

/// Whether the session has a seat other than main and each of them declares
/// `done`. Main's own `done` acknowledges an overview, so it says nothing of
/// the work. Anything short of a complete roster and journal proves nothing.
fn others_done(own: &SessionEntry) -> bool {
    let Some(main) = own.main_agent.as_deref() else {
        return false;
    };
    if !own.agent_state_is_exact() || own.known_roster().is_none() {
        return false;
    }
    let mut others = own
        .agents
        .iter()
        .filter(|agent| agent.name != main)
        .peekable();
    others.peek().is_some() && others.all(|agent| agent.state.as_deref() == Some("done"))
}

#[cfg(test)]
mod tests {
    use super::{append, others_done, section};
    use crate::digest::{AgentEntry, FactState, RenderKnowledge, SessionEntry, Status};
    use crate::listing::World;
    use crate::time::Timestamp;
    use std::path::{Path, PathBuf};

    const NOW: i64 = 1_800_000_000;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("ae-stale-topics-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch");
            Self(dir)
        }

        fn put(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).expect("fixture file");
        }

        fn section(&self) -> Option<String> {
            section(&self.0, None, Timestamp::from_epoch(NOW))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn filed(age: i64, topic: &str, text: &str) -> String {
        let at = Timestamp::from_epoch(NOW - age);
        format!("{at}\tlead\t{topic}\t{text}\n")
    }

    fn own(seats: &[(&str, Option<&str>)]) -> SessionEntry {
        let mut entry = SessionEntry::new("orch", Status::Running);
        entry.main_agent = Some("lead".to_owned());
        entry.agents = seats
            .iter()
            .map(|(name, state)| AgentEntry {
                name: (*name).to_owned(),
                state: state.map(str::to_owned),
                ..AgentEntry::default()
            })
            .collect();
        entry
    }

    #[test]
    fn only_the_seats_beside_main_prove_the_work_done() {
        let main = ("lead", Some("working"));
        assert!(others_done(&own(&[main, ("a", Some("done"))])));
        assert!(!others_done(&own(&[("lead", Some("done"))])));
        assert!(!others_done(&own(&[
            main,
            ("a", Some("done")),
            ("b", Some("working"))
        ])));
        assert!(!others_done(&own(&[main, ("a", None)])));
        let mut unnamed = own(&[main, ("a", Some("done"))]);
        unnamed.main_agent = None;
        assert!(!others_done(&unnamed));
    }

    #[test]
    fn an_incomplete_roster_or_journal_proves_no_seat_done() {
        for (events, roster) in [
            (FactState::Incomplete, FactState::Complete),
            (FactState::Complete, FactState::Incomplete),
        ] {
            let mut entry = own(&[("lead", None), ("a", Some("done"))]);
            entry.set_render_knowledge(RenderKnowledge {
                mode: FactState::Complete,
                origin: FactState::Complete,
                work_dir: FactState::Complete,
                goal: FactState::Complete,
                events,
                roster,
            });
            assert!(!others_done(&entry));
        }
    }

    #[test]
    fn a_session_without_topics_says_nothing() {
        let scratch = Scratch::new("none");
        scratch.put("desk-record", "corrupt desk\n");
        assert_eq!(scratch.section(), None);
        scratch.put("memo.tsv", &filed(90_000, "decision", "state: moving"));
        assert_eq!(scratch.section(), None);
    }

    #[test]
    fn a_memo_over_the_cap_is_named_unknown() {
        let scratch = Scratch::new("cap");
        let file = std::fs::File::create(scratch.0.join("memo.tsv")).expect("memo");
        file.set_len(crate::topic::MEMO_MAX + 1)
            .expect("sparse memo");
        assert_eq!(
            scratch.section().as_deref(),
            Some("topics: unknown (memo: exceeds 8 MiB)")
        );
    }

    #[test]
    fn an_unreadable_state_and_a_damaged_board_share_one_line() {
        let scratch = Scratch::new("shared");
        scratch.put("desk-record", "corrupt desk\n");
        scratch.put("memo.tsv", &filed(60, "topic-odd", "state: bogus"));
        let said = scratch.section().expect("unknown line");
        assert_eq!(said.lines().count(), 1, "{said}");
        assert!(said.starts_with("topics: unknown (board: "), "{said}");
        assert!(said.ends_with("; 1 without a readable state)"), "{said}");
    }

    #[test]
    fn the_section_stands_on_lines_of_its_own() {
        let scratch = Scratch::new("append");
        scratch.put("memo.tsv", &filed(25_200, "topic-old", "state: moving"));
        let world = World::new(Timestamp::from_epoch(NOW), Vec::new());
        let alone = "STALE TOPICS\n  old: moving, no update for over 6 hours, age 7h\n".to_owned();
        for (before, between) in [("", ""), ("QUIET", "\n"), ("QUIET\n", "")] {
            let mut rendered = before.to_owned();
            append(&mut rendered, &scratch.0, "orch", &world);
            assert_eq!(rendered, format!("{before}{between}{alone}"));
        }
        let mut rendered = "QUIET".to_owned();
        append(&mut rendered, Path::new("/nonexistent"), "orch", &world);
        assert_eq!(rendered, "QUIET");
    }

    #[test]
    fn done_seats_are_read_from_the_named_session_only() {
        let scratch = Scratch::new("named");
        scratch.put("memo.tsv", &filed(60, "topic-young", "state: moving"));
        let mut peer = own(&[("lead", None), ("a", Some("done"))]);
        peer.name = "peer".to_owned();
        let busy = own(&[("lead", None), ("a", Some("working"))]);
        let world = World::new(Timestamp::from_epoch(NOW), vec![peer, busy]);
        let mut rendered = String::new();
        append(&mut rendered, &scratch.0, "orch", &world);
        assert_eq!(rendered, "");
        append(&mut rendered, &scratch.0, "peer", &world);
        assert!(rendered.contains("every other seat is done"), "{rendered}");
    }
}
