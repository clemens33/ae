//! The read-only view of the asks this bridge carried into a session's
//! chat, for the outbound side to tell its own asks from the fleet's.

use std::path::PathBuf;

use super::store::{Effect, Pinned, Record};

/// One ask this bridge carried, or may have carried, into a session's chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carried {
    /// The request id the ask was minted under.
    pub request_id: String,
    /// The state directory of the session it was pinned to.
    pub dir: PathBuf,
    /// The incarnation it was pinned to.
    pub session_id: String,
    /// What the bridge knows of its delivery.
    pub outcome: Carry,
}

/// What the bridge knows of one carried ask's delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carry {
    /// The chat confirmed the delivery.
    Sent,
    /// The journal already held the ask: it landed earlier.
    Replayed,
    /// The delivery may have landed; it is never carried again.
    Uncertain,
    /// Pinned and about to be carried, or interrupted while carried; the
    /// next cycle judges it against the journal.
    Pending,
}

/// The carried asks among `records`, oldest root first. A root that was
/// refused, or is owed another attempt after a definite refusal, is not one.
pub(super) fn project<'a>(records: impl Iterator<Item = &'a Record>) -> Vec<Carried> {
    let mut carried: Vec<(i64, &str, Carried)> = records
        .filter_map(|record| {
            let Pinned::Chat {
                dir,
                session_id,
                minted,
                ..
            } = &record.pinned
            else {
                return None;
            };
            let outcome = match record.effect {
                Effect::Sent => Carry::Sent,
                Effect::Replayed => Carry::Replayed,
                Effect::Uncertain => Carry::Uncertain,
                Effect::Pending { .. } => Carry::Pending,
                _ => return None,
            };
            let ask = Carried {
                request_id: minted.clone(),
                dir: PathBuf::from(dir),
                session_id: session_id.clone(),
                outcome,
            };
            Some((record.created, record.id.as_str(), ask))
        })
        .collect();
    carried.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    carried.into_iter().map(|(_, _, ask)| ask).collect()
}

#[cfg(test)]
mod tests {
    use super::super::store::Post;
    use super::*;

    fn chat(id: &str, created: i64, effect: Effect) -> Record {
        Record {
            id: id.to_owned(),
            created,
            body: "body".to_owned(),
            pinned: Pinned::Chat {
                session: "demo".to_owned(),
                dir: "/state/sessions/demo".to_owned(),
                session_id: "sid-1".to_owned(),
                pair: vec!["lead".to_owned()],
                seat: None,
                minted: format!("ask-{id}"),
                mint: 0,
                text: "body".to_owned(),
            },
            effect,
            post: Post::None,
        }
    }

    #[test]
    fn only_chat_records_that_may_have_landed_are_carried_oldest_first() {
        let mut reply = chat("reply", 1, Effect::Answered);
        reply.pinned = Pinned::Reply;
        let records = [
            chat("late", 30, Effect::Sent),
            chat(
                "owed",
                5,
                Effect::OwedNo {
                    transient: 1,
                    hard: 0,
                },
            ),
            chat("refused", 6, Effect::Refused),
            chat("early", 10, Effect::Replayed),
            chat("unsure", 20, Effect::Uncertain),
            chat(
                "pinned",
                20,
                Effect::Pending {
                    transient: 0,
                    hard: 1,
                },
            ),
            reply,
        ];
        let carried = project(records.iter());
        let ids: Vec<(&str, Carry)> = carried
            .iter()
            .map(|ask| (ask.request_id.as_str(), ask.outcome))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("ask-early", Carry::Replayed),
                ("ask-pinned", Carry::Pending),
                ("ask-unsure", Carry::Uncertain),
                ("ask-late", Carry::Sent),
            ]
        );
        assert!(carried.iter().all(|ask| {
            ask.dir == std::path::Path::new("/state/sessions/demo") && ask.session_id == "sid-1"
        }));
    }
}
