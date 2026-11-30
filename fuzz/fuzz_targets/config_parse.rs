#![no_main]

use libfuzzer_sys::fuzz_target;

// The identity v2 INI parser, over one whole config text. `read_identity` reads
// the file and hands the parser a `str`, so lossy conversion puts every input
// byte in play as the one thing the parser can see. The auto reseat settings
// read the same global text, through their own entry (the lead floor and its
// `[model_tiers]` rows too), and so does the strict effort switch. The
// approved-pair list and the profile successor table are hand-edited global
// text read through `section_entries`, so their pure entries take the same
// bytes. The admission policy reads it the same way, and a project text may only
// narrow it. Telegram also reads the global text before opening its token file.
// The reserved-guard keys write into every lead seat's instructions, so the
// target also puts the input after each key and judges what the parser
// accepts.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let _ = std::hint::black_box(ae::config::parse_identity(&text));
    // Also drive the manual reset value directly, without requiring mutations
    // to preserve an INI section and a client declaration around it.
    let reset = format!("[clients]\ncodex = codex manual_resets={text}\n");
    let _ = std::hint::black_box(ae::config::parse_identity(&reset));
    let reseat = ae::autoreseat::settings_in(std::path::Path::new("config"), &text);
    for (lead_pair, slot) in [
        (true, "main"),
        (true, "worker.0"),
        (false, "main"),
        (true, "worker.1"),
    ] {
        let view = reseat.seat_view(lead_pair, slot);
        let _ = std::hint::black_box((view.headroom_at, view.headroom_key()));
        // The lead floor: every written `[model_tiers]` pin, plus pins no row
        // names, read under both pin rules and judged for two tools, so a row
        // text cannot panic the match or the verdict.
        let pins = reseat.tiers.iter().map(|row| row.pin.as_str()).chain([
            "opus55x",
            "claude-opus-5-5",
            "gpt-5.5",
            "",
        ]);
        for pin in pins {
            for rule in [ae::tool::PinMatch::Exact, ae::tool::PinMatch::FamilyVersion] {
                let _ = std::hint::black_box(reseat.tier_of(pin, rule));
            }
            for tool in [ae::tool::ToolKind::Claude, ae::tool::ToolKind::Codex] {
                let model = ae::autoreseat::Model {
                    pin: Some(pin.to_owned()),
                    tool: Some(tool),
                };
                let _ = std::hint::black_box(view.floor_refuses(&model));
            }
        }
        let _ = std::hint::black_box(view.floor_refuses(&ae::autoreseat::Model::default()));
        let _ = std::hint::black_box(view.lead_seat);
    }
    let _ = std::hint::black_box(reseat);
    let _ = std::hint::black_box(ae::config::auto_effort_in(
        std::path::Path::new("config"),
        &text,
    ));
    // The version probe switch: a global-only key whose every value but exact
    // `on` asks nothing, so a hostile text can only ever turn it on by spelling it.
    let _ = std::hint::black_box(ae::config::version_probe_in(
        std::path::Path::new("config"),
        &text,
    ));
    for global in [
        text.to_string(),
        format!("[workspace]\nreserved_systems = {text}\n"),
        format!("[workspace]\nreserved_organisation = {text}\n"),
    ] {
        let reserved = ae::config::reserved_in(std::path::Path::new("config"), &global);
        assert!(reserved.systems.len() <= ae::config::RESERVED_SYSTEMS_MAX);
        for name in reserved.systems.iter().chain(&reserved.organisation) {
            assert!(!name.is_empty());
            assert!(name.chars().count() <= ae::config::RESERVED_NAME_MAX_CHARS);
            assert!(
                name.chars()
                    .all(|ch| ch.is_alphanumeric() || " -._&+/'".contains(ch)),
                "{name:?}"
            );
        }
        for (_, why) in &reserved.refused {
            assert!(!why.chars().any(char::is_control), "{why:?}");
        }
    }
    let pairs = ae::pairs::parse_in(std::path::Path::new("config"), &text);
    let _ = std::hint::black_box(pairs.judge("opus55x", "cc-work"));
    // The profile successor table is hand-edited global text too: its shape
    // parse and its judgement against the identity the same text declares.
    let identity = ae::config::parse_identity(&text).unwrap_or_default();
    let successors = ae::successors::judged_in(
        std::path::Path::new("config"),
        &text,
        &identity,
        Some(std::path::Path::new("/home/fuzz")),
    );
    let _ = std::hint::black_box((
        successors.target("sol61x"),
        successors.usable(),
        successors.notes(),
        successors.is_empty(),
    ));
    // The admission policy: the text as the whole config, as one row's value and as a
    // project narrowing, judged blind and sighted. No reason carries a control character,
    // and no project text admits a profile the global text alone withholds.
    let config = std::path::Path::new("config");
    let seen = ae::admission::Subject {
        effort: Some("high"),
        client: Some("claude"),
        model: ae::admission::Model::Named("claude-opus-5-5"),
        use_it: Some("weekly_all 45%"),
    };
    let blind = ae::admission::Subject {
        effort: None,
        client: None,
        model: ae::admission::Model::Unreadable,
        use_it: None,
    };
    let row = format!("[admission]\nbase = {text}\nheir = like=base roles=build\n");
    let open =
        "[admission]\nbase = roles=build\nheir = like=base\n[session_data]\naedev = private\n";
    for (global, project) in [
        (&*text, &*text),
        (row.as_str(), ""),
        (open, &*text),
        (open, row.as_str()),
    ] {
        let Ok(alone) = ae::admission::parse_in(config, global, &[]) else {
            continue;
        };
        for role in alone.known_roles() {
            assert!(ae::admission::is_role(role), "{role:?}");
            let _ = std::hint::black_box(alone.order(role));
        }
        for note in alone.notes() {
            assert!(!note.chars().any(char::is_control), "{note:?}");
        }
        let _ = std::hint::black_box((alone.data_of("aedev"), alone.data_refusal("aedev")));
        let Ok(narrowed) = ae::admission::parse_in(config, global, &[(config, project)]) else {
            continue;
        };
        for profile in alone.profiles() {
            assert!(narrowed.names(profile), "{profile:?}");
            for subject in [&seen, &blind] {
                for session in [None, Some("aedev")] {
                    let query = ae::admission::Query {
                        role: "build",
                        class: ae::admission::Class::Reserved,
                        session,
                    };
                    let before = alone.judge(profile, subject, &query);
                    let after = narrowed.judge(profile, subject, &query);
                    let reasons = match &after {
                        ae::admission::Verdict::NoPolicy => unreachable!("{profile:?} is keyed"),
                        ae::admission::Verdict::Unusable(why) => vec![(*why).to_owned()],
                        ae::admission::Verdict::Withheld(reasons) => reasons.clone(),
                        ae::admission::Verdict::Admitted(_, reasons) => {
                            assert!(
                                matches!(before, ae::admission::Verdict::Admitted(..)),
                                "a project admitted {profile:?}"
                            );
                            reasons.clone()
                        }
                    };
                    assert!(!reasons.is_empty(), "{profile:?}");
                    for reason in reasons {
                        assert!(!reason.chars().any(char::is_control), "{reason:?}");
                    }
                }
            }
        }
    }
    let _ = std::hint::black_box(ae::telegram::validate_settings_in(
        std::path::Path::new("config"),
        &text,
    ));
    // `[profile_notes]` and `ae profiles picture`: the text as the whole global config and as
    // one notes row with an heir, read through the production parser and drawn through the real
    // picture, with and without `--for`. No drawn character may hide, reorder or break a line:
    // the oracle below is typed from UAX #9's Bidi_Control set and the invisible format points,
    // independent of the picture's own escape table.
    let hidden = |ch: char| {
        (ch.is_control() && ch != '\n')
            || matches!(
                ch,
                '\u{00ad}'
                    | '\u{061c}'
                    | '\u{200b}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{2060}'
                    | '\u{feff}'
                    | '\u{1bca0}'..='\u{1bca3}'
                    | '\u{e0000}'..='\u{e007f}'
            )
    };
    let noted = format!(
        "[profiles]\nbase = codex -m gpt-6.2-sol\nheir = codex\n[profile_notes]\nbase = {text}\nheir = like=base good=build\n"
    );
    for global in [&*text, noted.as_str()] {
        if let Ok(notes) = ae::profile_notes::parse_in(config, global) {
            for (profile, _, row) in notes.rows() {
                assert!(!profile.is_empty(), "{global:?}");
                if let Ok(row) = row {
                    let both = row.good.as_ref().zip(row.avoid.as_ref());
                    assert!(
                        both.is_none_or(|(good, avoid)| good.value.is_disjoint(&avoid.value)),
                        "{row:?}"
                    );
                }
            }
        }
        for role in [None, Some("build")] {
            let home = Some(std::path::Path::new("/home/fuzz"));
            if let Ok(picture) = ae::evidence::picture_in(config, global, role, home) {
                assert!(!picture.contains(hidden), "{picture:?}");
            }
        }
    }
});
