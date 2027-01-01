#![no_main]

use ae::topic::{self, Group, Source, State};
use libfuzzer_sys::fuzz_target;

// The topic checkpoints of a memo, hand-editable persisted state `ae web`
// reads every second, and the `#slug` tags of free text. The cards come out
// sorted by slug, each slug once and whole; every shown field carries a
// value; `close` shows only under a `closed` state; an unreadable card is one
// without a state word; a wait always puts a card in Needs You. Every tag is a
// whole slug that follows a `#` in the text, each once.
fuzz_target!(|data: &[u8]| {
    let cards = topic::cards(&[Source {
        session: "fuzz".to_owned(),
        uuid: "0199c0de-0000-4890-abcd-ef0123456789".to_owned(),
        incarnation: 0,
        memo: data.to_vec(),
    }]);
    for pair in cards.windows(2) {
        assert!(pair[0].slug < pair[1].slug, "cards sorted, each slug once");
    }
    for card in &cards {
        assert!(topic::is_slug(&card.slug), "a whole slug");
        let state = card
            .state
            .as_ref()
            .and_then(|field| State::parse(&field.value));
        assert_eq!(card.unreadable.is_some(), state.is_none());
        assert!(card.close.is_none() || state == Some(State::Closed));
        for field in [
            &card.title,
            &card.state,
            &card.what,
            &card.last,
            &card.next,
            &card.src,
            &card.close,
        ]
        .into_iter()
        .flatten()
        {
            assert!(!field.value.is_empty(), "a shown field has a value");
        }
        assert!(matches!(topic::group(card, true), Group::NeedsYou));
        if let Some(progress) = &card.progress {
            assert!(progress.value <= 100, "a shown progress is a percent");
        }
        if let Some(running) = &card.running {
            assert!(
                running_holds(&running.value),
                "a shown running list holds items"
            );
        }
    }

    let text = String::from_utf8_lossy(data);
    let tags = topic::tags(&text);
    for (at, tag) in tags.iter().enumerate() {
        assert!(topic::is_slug(tag), "a whole slug");
        assert!(text.contains(&format!("#{tag}")));
        assert!(!tags[..at].contains(tag), "each tag once");
    }
    let fields = topic::parse_record(&text);
    for value in [
        &fields.title,
        &fields.state,
        &fields.what,
        &fields.last,
        &fields.next,
        &fields.src,
        &fields.close,
    ]
    .into_iter()
    .flatten()
    {
        assert!(!value.is_empty(), "an empty value carries nothing");
    }
    assert!(fields.progress.is_none_or(|percent| percent <= 100));
    assert!(fields.running.as_ref().is_none_or(running_holds));
});

/// Whether a running list is what the grammar promises: at most
/// `RUNNING_SHOW` items, at least one, each trimmed, non-empty and free of the
/// item separator.
fn running_holds(running: &topic::Running) -> bool {
    let legal = |name: &str| {
        name.len() <= 128
            && name
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    };
    let mut seen = std::collections::BTreeSet::new();
    assert!(running.sessions.len() <= 5);
    for (name, id) in &running.sessions {
        assert!(seen.insert(name), "one line per session");
        assert!(
            legal(name)
                || name
                    .split_once('/')
                    .is_some_and(|(host, job)| legal(host) && legal(job))
        );
        if let Some(uuid) = id {
            assert!(legal(name), "only local sessions carry identities");
            assert_eq!(uuid.len(), 36);
            assert!(uuid.bytes().enumerate().all(|(at, byte)| match at {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase(),
            }));
        }
    }
    !running.items.is_empty()
        && running.items.len() <= topic::RUNNING_SHOW
        && running.items.iter().all(|item| {
            !item.is_empty()
                && item.trim_matches(|ch: char| ch.is_ascii_whitespace()) == item
                && !item.contains(';')
        })
}
