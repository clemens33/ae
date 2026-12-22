#![no_main]

use ae::dialog::{self, Sample, Start, Step};
use ae::events::{Event, SessionKey};
use libfuzzer_sys::fuzz_target;

const SESSION: &str = "s";
const UUID: &str = "d1410a00-1111-4111-8111-111111111111";
const FRAME: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

// A seat journal read for its dialog-stuck episode: the open fold, the
// cycle's decision, the early held open, and the receipts of both notices.
// Each line is one `events.jsonl` record; a line the journal parser refuses
// is skipped. No input may panic, every answer is a function of its records,
// an episode the fold returns carries only fields the writer builds, a clear
// of that very episode closes it, and an open episode never opens another.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let events: Vec<Event> = text
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .collect();
    let key = SessionKey::new(SESSION, UUID);
    let start = Start {
        start: "main:d1410a01-1111-4111-8111-111111111111:7".to_owned(),
        start_at: "TueDec220600002026".to_owned(),
    };
    let samples = [
        Sample::Missing,
        Sample::Known(start.clone()),
        Sample::Unknown {
            start: start.clone(),
            frame: FRAME.to_owned(),
        },
    ];
    let open = dialog::open_episode(&events, key, "main");
    assert_eq!(open, dialog::open_episode(&events, key, "main"));
    let listed = dialog::open_episodes(&events, key);
    assert_eq!(
        listed
            .iter()
            .find(|(slot, _)| slot == "main")
            .map(|(_, e)| e),
        open.as_ref(),
        "the list and the one-slot fold agree"
    );
    for (_, episode) in &listed {
        assert!(dialog::episode_ok(&episode.id));
        assert!(dialog::frame_ok(&episode.frame));
        assert!(dialog::pane_ok(&episode.pane));
        assert!(dialog::Profile::parse(episode.profile.token()).is_some());
        assert!(dialog::Cause::parse(episode.cause.word()).is_some());
        let _ = dialog::owner_told(&events, &episode.id);
        let _ = dialog::lead_told(&events, &episode.id, "main");
        let _ = dialog::owner_text(SESSION, episode);
        let _ = dialog::lead_text(SESSION, episode, Some(&text));
    }
    for sample in &samples {
        for streak in [0, 2, 3, u32::MAX] {
            for modelled in [false, true] {
                let step = dialog::step(&events, key, "main", "lead", sample, streak, modelled);
                assert_eq!(
                    step,
                    dialog::step(&events, key, "main", "lead", sample, streak, modelled)
                );
                if open.is_some() {
                    assert!(
                        !matches!(step, Step::Open(_)),
                        "an open episode never opens another"
                    );
                }
                if open.is_some() && *sample == Sample::Missing {
                    assert_eq!(step, Step::Hold, "a missing reading keeps the episode");
                }
            }
        }
        let proof = dialog::HeldProof {
            launch: "d1410a01-1111-4111-8111-111111111111".to_owned(),
        };
        let early = dialog::held_open(&events, key, "main", sample, Some(&proof));
        assert!(
            early.is_none() || open.is_none(),
            "no early open over an open episode"
        );
        assert!(dialog::held_open(&events, key, "main", sample, None).is_none());
    }
    if let Some(episode) = &open {
        let mut closed = events.clone();
        closed.push(
            Event::parse_line(&format!(
                r#"{{"ts":"2099-01-01T00:00:00Z","actor":"watchdog","action":"dialog-stuck-cleared","target":"lead","target_slot":"main","target_session":"{SESSION}","target_session_id":"{UUID}","target_pane":"%1","ref":"{}","summary":"why=recovered"}}"#,
                episode.id
            ))
            .expect("a clear record parses"),
        );
        assert!(
            dialog::open_episode(&closed, key, "main").is_none(),
            "a clear of the open episode closes it"
        );
    }
    for event in &events {
        if let Some((source, episode)) = dialog::receipt_source(event) {
            assert!(dialog::episode_ok(episode));
            assert!(!source.is_empty());
        }
    }
});
