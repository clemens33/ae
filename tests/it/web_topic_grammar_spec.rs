//! S1b topic grammar, precedence, provenance and grouping.

use ae::topic::{self, Card, Field, Group, Source, State};

const FIRST_UUID: &str = "0199c0de-1111-4890-abcd-ef0123456789";
const LAST_UUID: &str = "0199c0de-2222-4890-abcd-ef0123456789";

fn source(session: &str, uuid: &str, incarnation: usize, memo: &str) -> Source {
    Source {
        session: session.to_owned(),
        uuid: uuid.to_owned(),
        incarnation,
        memo: memo.as_bytes().to_vec(),
    }
}

fn card<'a>(cards: &'a [Card], slug: &str) -> &'a Card {
    cards
        .iter()
        .find(|entry| entry.slug == slug)
        .unwrap_or_else(|| panic!("card {slug}"))
}

fn field(field: Option<&Field>) -> &Field {
    field.unwrap_or_else(|| panic!("populated field"))
}

#[test]
fn a_memo_topic_requires_the_whole_ascii_slug() {
    let limit = format!("0{}-", "z".repeat(46));
    for slug in ["0", "web", "m2-release", "trailing-", &limit] {
        assert!(topic::is_slug(slug), "{slug}");
        let name = format!("topic-{slug}");
        assert_eq!(topic::slug_of(&name), Some(slug));
    }
    let too_long = format!("{limit}0");
    for slug in ["", "-web", " Web", "Web", "w_eb", "wéb", "web ", &too_long] {
        assert!(!topic::is_slug(slug), "{slug:?}");
        assert_eq!(topic::slug_of(&format!("topic-{slug}")), None, "{slug:?}");
    }
    for bare in ["web", "topics-web", "Topic-web", "topic", "topic--web"] {
        assert_eq!(topic::slug_of(bare), None, "{bare}");
    }
}

#[test]
fn memo_fields_unescape_pipe_and_backslash_and_keep_the_last_value() {
    let fields = topic::parse_record(
        r"before colon | title: replaced | what: C:\\tmp\q | title: Web \| UI | state: quiet | What: ignored | src: source: 1; /tmp/2 | next: ",
    );
    assert_eq!(fields.title.as_deref(), Some("Web | UI"));
    assert_eq!(fields.what.as_deref(), Some(r"C:\tmp\q"));
    assert_eq!(fields.state.as_deref(), Some("quiet"));
    assert_eq!(fields.src.as_deref(), Some("source: 1; /tmp/2"));
    assert_eq!(fields.last, None);
    assert_eq!(fields.next, None);
    assert_eq!(fields.close, None);
    for (word, parsed) in [
        ("needs", State::Needs),
        ("moving", State::Moving),
        ("quiet", State::Quiet),
        ("parked", State::Parked),
        ("closed", State::Closed),
    ] {
        assert_eq!(State::parse(word).map(|state| state.word()), Some(word));
        assert_eq!(parsed.word(), word);
    }
    for invalid in ["NEEDS", "new", " quiet", "", "closed extra"] {
        assert!(State::parse(invalid).is_none(), "{invalid:?}");
    }
}

#[test]
fn tags_obey_both_token_boundaries_and_keep_first_occurrence() {
    assert_eq!(
        topic::tags("#start #punct, #nested!)\n#start\u{a0}#nb\u{2003}#em #last"),
        ["start", "punct", "nested", "nb", "em", "last"]
    );
    assert_eq!(
        topic::tags(
            "a#one (#two) ##three #four#five #x,#y #Web #webX #web_2 #web/path #webé #web— #tail-"
        ),
        ["x", "tail-"]
    );
    let slug = "z".repeat(48);
    let text = format!("#{slug} #{slug}z #after.");
    assert_eq!(topic::tags(&text), [slug.as_str(), "after"]);
}

/// A pasted image reads `[Image #1: <path>]`; a run of digits is no topic, so the marker, an
/// option number and an issue number name nothing, while a slug with a letter or a dash does.
#[test]
fn a_tag_of_digits_only_is_never_a_topic() {
    let owner = "und wenn ich image poste mit raute symbol + 1 - kein neues topic !!! [Image #1: /x/img-1.png]";
    assert!(topic::tags(owner).is_empty());
    assert!(topic::tags("[Image #12: /x/a.png] #3, #007)").is_empty());
    assert_eq!(
        topic::tags("#1 #2026-plan #1a #ship"),
        ["2026-plan", "1a", "ship"]
    );
}

#[test]
fn fields_follow_incarnation_and_append_order_and_reviewed_uses_any_latest_record() {
    let last = source(
        "current",
        LAST_UUID,
        12,
        "2026-04-30T12:00:00Z\tlead\ttopic-release\ttitle: replaced by append | state: moving\n\
         2026-04-29T12:00:00Z\tlead\ttopic-release\ttitle: current title | next: choose\n\
         2026-04-28T12:00:00Z\tlead\ttopic-release\tignored: newest checkpoint\n\
         2026-04-28T12:00:00Z\tlead\ttopic-alpha\tstate: parked\n",
    );
    let first = source(
        "older",
        FIRST_UUID,
        7,
        "2026-10-15T12:00:00Z\tlead\ttopic-release\ttitle: prior title | what: retained what | state: closed | close: prior reason\n\
         2026-10-15T12:00:00Z\tlead\ttopic-Invalid\tstate: closed\n",
    );
    // The slice order, clocks and actual rank point in different directions.
    let cards = topic::cards(&[last, first]);
    assert_eq!(
        cards
            .iter()
            .map(|entry| entry.slug.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "release"]
    );
    let release = card(&cards, "release");
    assert_eq!(field(release.title.as_ref()).value, "current title");
    assert_eq!(
        field(release.title.as_ref()).origin.at,
        "2026-04-29T12:00:00Z"
    );
    assert_eq!(field(release.title.as_ref()).origin.session, "current");
    assert_eq!(field(release.title.as_ref()).origin.uuid, LAST_UUID);
    assert_eq!(field(release.what.as_ref()).value, "retained what");
    assert_eq!(
        field(release.what.as_ref()).origin.at,
        "2026-10-15T12:00:00Z"
    );
    assert_eq!(field(release.what.as_ref()).origin.session, "older");
    assert_eq!(field(release.what.as_ref()).origin.uuid, FIRST_UUID);
    assert_eq!(field(release.state.as_ref()).value, "moving");
    assert_eq!(field(release.next.as_ref()).value, "choose");
    assert!(release.close.is_none());
    assert_eq!(release.reviewed, "2026-04-28T12:00:00Z");
    assert_eq!(release.history.len(), 1);
    assert_eq!(release.history[0].text, "ignored: newest checkpoint");
}

#[test]
fn closed_and_unreadable_checkpoints_have_distinct_projections() {
    let entries = topic::cards(&[source(
        "current",
        LAST_UUID,
        0,
        "2026-03-01T12:00:00Z\tlead\ttopic-done\tstate: closed | close: approved\n\
         2026-03-01T12:00:00Z\tlead\ttopic-blocked\tstate: needs\n\
         2026-03-01T12:00:00Z\tlead\ttopic-pending\tstate: quiet\n\
         2026-03-01T12:00:00Z\tlead\ttopic-damaged\tstate: moving | what: kept\n\
         2026-03-01T12:00:00Z\tlead\ttopic-damaged\tstate: unrecognized | unparsed: evidence\n\
         2026-03-01T12:00:00Z\tlead\ttopic-missing\tunknown: text still shown\n",
    )]);
    let done = card(&entries, "done");
    assert_eq!(field(done.close.as_ref()).value, "approved");
    assert!(done.unreadable.is_none());
    assert!(matches!(topic::group(done, false), Group::Closed));
    let pending = card(&entries, "pending");
    assert!(matches!(topic::group(pending, false), Group::Quiet));
    assert!(matches!(topic::group(pending, true), Group::NeedsYou));
    assert!(matches!(
        topic::group(card(&entries, "blocked"), false),
        Group::NeedsYou
    ));
    let damaged = card(&entries, "damaged");
    assert_eq!(
        damaged.unreadable.as_deref(),
        Some("state: unrecognized | unparsed: evidence")
    );
    assert!(matches!(topic::group(damaged, false), Group::Unreadable));
    let missing = card(&entries, "missing");
    assert_eq!(
        missing.unreadable.as_deref(),
        Some("unknown: text still shown")
    );
    assert!(matches!(topic::group(missing, false), Group::Unreadable));
}

#[test]
fn topic_progress_parses_both_spellings_and_includes_zero_and_one_hundred() {
    for (raw, expected) in [("37", 37), ("42%", 42), ("0", 0), ("100%", 100)] {
        let fields =
            topic::parse_record(&format!("title: Release | progress: {raw} | next: Check"));
        assert_eq!(fields.progress, Some(expected), "{raw}");
        assert_eq!(fields.title.as_deref(), Some("Release"), "{raw}");
        assert_eq!(fields.next.as_deref(), Some("Check"), "{raw}");
    }
}

#[test]
fn invalid_topic_progress_is_absent_and_preserves_the_other_fields() {
    for raw in [
        "-1",
        "+5",
        "%",
        "4 2",
        "101%",
        "256",
        "halfway",
        "42%%",
        "1.5",
        "99999999999999999999",
    ] {
        let fields = topic::parse_record(&format!(
            "title: Release | progress: {raw} | next: Check | running: Pack"
        ));
        assert_eq!(fields.progress, None, "{raw}");
        assert_eq!(fields.title.as_deref(), Some("Release"), "{raw}");
        assert_eq!(fields.next.as_deref(), Some("Check"), "{raw}");
        assert!(fields.running.is_some(), "{raw}");
    }
    let fields = topic::parse_record("progress: 34 | progress: unknown | progress: 56%");
    assert_eq!(fields.progress, Some(56));
    let fields = topic::parse_record("progress: 34 | progress: unknown");
    assert_eq!(fields.progress, Some(34));
}

#[test]
fn topic_running_trims_each_item_and_counts_only_nonempty_omissions() {
    let fields = topic::parse_record(
        r"running: ; Pack ; ; Sign ; Upload \| verify ; Deploy ; Smoke ; Tag ;  ; Notify ; Archive ;",
    );
    let running = fields.running.unwrap_or_else(|| panic!("running items"));
    assert_eq!(
        running.items,
        ["Pack", "Sign", "Upload | verify", "Deploy", "Smoke", "Tag"]
    );
    assert_eq!(running.more, 2);

    let fields = topic::parse_record("running: ; ; ; | state: moving");
    assert_eq!(fields.running, None);
    assert_eq!(fields.state.as_deref(), Some("moving"));
}

#[test]
fn topic_progress_and_running_keep_their_own_ranked_origins_across_partial_rows() {
    let previous = source(
        "older",
        FIRST_UUID,
        2,
        "2026-10-05T10:00:00Z\tlead\ttopic-release\tprogress: 99% | running: Prior run\n",
    );
    let current = source(
        "current",
        LAST_UUID,
        3,
        "2026-10-04T10:00:00Z\tlead\ttopic-release\ttitle: Release | state: moving | progress: 42% | running: Prior job\n\
         2026-10-04T10:01:00Z\tlead\ttopic-release\trunning: Build ; Verify\n\
         2026-10-04T10:14:00Z\tlead\ttopic-release\tlast: Reviewed | progress: 101% | running: ; ;\n",
    );
    let cards = topic::cards(&[previous, current]);
    let release = card(&cards, "release");
    let progress = release
        .progress
        .as_ref()
        .unwrap_or_else(|| panic!("progress"));
    let running = release
        .running
        .as_ref()
        .unwrap_or_else(|| panic!("running"));
    assert_eq!(release.reviewed, "2026-10-04T10:14:00Z");
    assert_eq!(field(release.last.as_ref()).value, "Reviewed");
    assert_eq!(progress.value, 42);
    assert_eq!(progress.origin.at, "2026-10-04T10:00:00Z");
    assert_eq!(progress.origin.uuid, LAST_UUID);
    assert_eq!(running.value.items, ["Build", "Verify"]);
    assert_eq!(running.origin.at, "2026-10-04T10:01:00Z");
    assert_eq!(running.origin.uuid, LAST_UUID);
    assert_eq!(release.history.len(), 1);
    assert_eq!(release.history[0].origin.uuid, FIRST_UUID);
}
