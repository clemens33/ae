#![no_main]

use libfuzzer_sys::fuzz_target;

// events.jsonl: hand-editable hostile persisted state. `parse_line` is the
// production door — `EventLog::drain` drives it once per line, and the
// session/requests/telegram/usage readers call it directly. `from_json` has
// no other production caller, so the same target drives it with a Value the
// real JSON parser produced from the same bytes — never a hand-built tree.
//
// `wait_on` is lenient: whatever the bytes, a target survives only on a
// `waiting-agent` state record and only when the target grammar admits it.
fuzz_target!(|data: &[u8]| {
    // The cut a read without the journal lock takes: through the last LF.
    let complete = ae::event_text::complete_prefix(data);
    assert!(data.starts_with(complete));
    assert!(complete.last().is_none_or(|byte| *byte == b'\n'));
    assert!(!data[complete.len()..].contains(&b'\n'));
    assert_eq!(
        ae::event_text::unterminated(data),
        complete.len() != data.len()
    );
    let _ = std::hint::black_box(ae::requests::states(complete));
    let text = String::from_utf8_lossy(data);
    if let Ok(event) = std::hint::black_box(ae::events::Event::parse_line(&text))
        && let Some(on) = &event.wait_on
    {
        assert!(event.action == "state" && event.reference.as_deref() == Some("waiting-agent"));
        assert!(ae::wait_on::Target::parse(on, "").is_some());
        let _ = std::hint::black_box(ae::wait_on::Target::parse(on, "mac"));
    }
    // A paste receipt is what `resubmit` acts on: whatever the bytes, one rides
    // only its own row, names a tool start, and a pointer only with its digest.
    if let Ok(event) = ae::events::Event::parse_line(&text)
        && let Some(paste) = &event.paste
    {
        assert_eq!(event.action, "paste-receipt");
        assert!(paste.started().is_some());
        assert_eq!(paste.pointer.is_some(), paste.pointer_sha256.is_some());
    }
    if let Ok(value) = ae::json::parse(&text) {
        let _ = std::hint::black_box(ae::events::Event::from_json(&value));
        // `schema_version` is descriptive metadata: reading it is total, and
        // the member's presence, absence or value changes no field of the
        // record and no error the record earns.
        let _ = std::hint::black_box(ae::events::schema_version(&value));
        if let ae::json::Value::Obj(fields) = &value {
            let bare = ae::json::Value::Obj(
                fields
                    .iter()
                    .filter(|(key, _)| key != "schema_version")
                    .cloned()
                    .collect(),
            );
            assert_eq!(
                ae::events::Event::from_json(&value),
                ae::events::Event::from_json(&bare)
            );
        }
    }
    // The request reader retains strict opening facts from these same
    // hostile records, including optional launch keys and damaged rows.
    let _ = std::hint::black_box(ae::requests::states(data));
    if let Some(line) = text.lines().next()
        && let Ok(event) = ae::events::Event::parse_line(line)
        && let Some(id) = event.reference
    {
        let pair = [data, line.as_bytes()];
        let _ = std::hint::black_box(ae::requests::bound_opening(pair, &id, None));
        let repair = text.lines().last().map(str::as_bytes);
        let _ = std::hint::black_box(ae::requests::bound_opening(pair, &id, repair));
    }
    // `relay --status` folds one claim, then its opening, from these rows;
    // the first row's id and origin drive both.
    let events: Vec<_> = text
        .lines()
        .filter_map(|line| ae::events::Event::parse_line(line).ok())
        .collect();
    // The busy-steer fold over the same rows, in order, for both origins: a
    // free id holds nothing, a live attempt holds exactly its one digest, a
    // marker naming no digest holds every record and is never freed, and a
    // paused id is a live or a conflicting one.
    // The strict origin member is read off the same value as the lenient
    // label: the event is the one `parse_line` gives, and only a `Web` member
    // carries the label.
    let rows: Vec<_> = text
        .lines()
        .filter_map(|line| ae::events::Event::parse_line_with_origin(line).ok())
        .collect();
    assert_eq!(rows.len(), events.len());
    for ((event, member), lenient) in rows.iter().zip(&events) {
        assert_eq!(event, lenient);
        assert_eq!(
            *member == ae::events::OriginMember::Web,
            event.origin.is_some()
        );
    }
    for origin in [
        ae::tracked::SteerOrigin::Console,
        ae::tracked::SteerOrigin::Web,
    ] {
        let read = ae::tracked::steer_states(&rows, origin);
        for state in read.states.values() {
            use ae::tracked::SteerPhase;
            match &state.phase {
                SteerPhase::None | SteerPhase::Withdrawn => {
                    assert!(state.digests.is_empty() && !state.any);
                    assert!(!state.holds(""));
                }
                SteerPhase::Live(_) => assert!(state.digests.len() == 1 && !state.any),
                SteerPhase::Sent | SteerPhase::Closed | SteerPhase::Conflict => {}
            }
            assert!(!state.any || matches!(state.phase, SteerPhase::Conflict | SteerPhase::Closed));
            assert_eq!(
                state.pauses(),
                matches!(state.phase, SteerPhase::Live(_) | SteerPhase::Conflict)
            );
        }
        assert!(!read.damaged || read.holds(""));
    }
    if let Some(first) = events.first()
        && let (Some(id), Some(origin)) = (&first.reference, first.actor_session_id.value())
        && let Ok(claim) = ae::relay::claimed(&events, id, origin)
        && let Ok(Some(at)) = ae::relay::opening(&events, id, origin, &claim)
    {
        assert_eq!(events[at].reference.as_ref(), Some(id));
    }
    // `wait-held` (#225): whatever the one typed reader admits spells its
    // summary back through the one writer, exactly.
    for event in &events {
        if let Some((state, reason, on)) = event.wait_held() {
            let spelled = ae::watchdog::wait_held_summary(state, reason, on);
            assert_eq!(event.summary.as_deref(), Some(spelled.as_str()));
        }
    }
    // `state working --until` (#225 F6): an accepted deadline rides only a
    // `working` state, later than its `ts` and at most four hours after it, and
    // the bound fold over these rows names a declaration before its receipt,
    // which only the watchdog writes.
    for event in &events {
        if let Some(until) = event.quiet_until {
            assert!(event.action == "state" && event.reference.as_deref() == Some("working"));
            let span = until.epoch() - event.ts.epoch();
            assert!(span > 0 && span <= i64::from(ae::events::QUIET_CAP_SECS));
        }
    }
    let quiet_key = ae::events::SessionKey::new("s", "11111111-1111-4111-8111-111111111111");
    if let Some(bound) = ae::watchdog::quietbound::quiet_bound(&events, quiet_key, "main", "lead") {
        assert!(bound.declared < events.len());
        assert!(
            bound
                .receipt
                .is_none_or(|at| at > bound.declared && at < events.len())
        );
        if let Some(at) = bound.receipt {
            assert_eq!(events[at].actor, ae::watchdog::WATCHDOG_ACTOR);
            assert_eq!(events[at].action, ae::watchdog::quietbound::DUE_ACTION);
        }
    }
    // `_run`'s conversation choices: a decoded record spells its own `ref`
    // back. The currency fold takes its seat, baseline, live start and
    // completeness from the hostile rows too: any ref's first token, or none.
    for event in &events {
        if let Some(Ok(record)) = ae::conversation::decode(event) {
            let spelled = ae::conversation::reference(&record);
            assert_eq!(event.reference.as_deref(), Some(spelled.as_str()));
        }
    }
    let keys: Vec<&str> = events
        .iter()
        .filter_map(|e| e.reference.as_deref()?.split(' ').next())
        .collect();
    let pick = |n: usize| keys.get(n % (keys.len() + 1)).copied();
    let bits = data.iter().fold(0usize, |h, b| {
        h.wrapping_mul(31).wrapping_add(usize::from(*b))
    });
    let mut seat = pick(bits >> 8).unwrap_or("main").split(':');
    let (slot, launch) = (seat.next().unwrap_or(""), seat.next().unwrap_or(""));
    let launched = [
        None,
        Some(Err(())),
        pick(bits >> 2).map(Ok),
        pick(bits >> 4).map(Ok),
    ][(bits >> 6) % 4];
    let live = pick(bits >> 4);
    let verdict = ae::conversation::current(&events, bits % 2 == 0, slot, launch, launched, live);
    if let ae::conversation::Verdict::Current(record) = verdict {
        assert!(bits % 2 == 0 && Some(record.start_key.as_str()) == live);
    }
    // `host-suspended` records (I15): whatever the bytes, an awake age is
    // never more than the wall age, and a clock behind reads zero.
    let slept = ae::watchdog::Suspensions::read(&events);
    let now = events.last().map_or(0, |event| event.ts.epoch());
    for event in &events {
        let from = event.ts.epoch();
        let awake = slept.awake_secs(from, now);
        if now > from {
            assert!(awake <= now.abs_diff(from));
        } else {
            assert_eq!(awake, 0);
        }
    }
    // The resume trim's hold: whatever the bytes, the cap bounds it, it never
    // marks a line another rule keeps, and what it publishes holds again.
    let rows: Vec<&str> = text.lines().collect();
    let (old, new) = rows.split_at((bits >> 3) % (rows.len() + 1));
    let cap = (bits >> 9) % 5;
    let already: Vec<bool> = (0..old.len())
        .map(|at| bits % 2 == 0 && (bits >> (at % 16)) % 7 == 0)
        .collect();
    let session = ae::events::SessionKey::new(slot, launch);
    let held = ae::session::trimhold::hold(old, new, &already, session, cap);
    assert_eq!(held.marks.len(), old.len());
    assert_eq!(held.marks.iter().filter(|mark| **mark).count(), held.kept);
    assert!(held.kept <= cap);
    assert!(
        !held
            .marks
            .iter()
            .zip(&already)
            .any(|(mark, kept)| *mark && *kept)
    );
    let kept: Vec<&str> = old
        .iter()
        .zip(&held.marks)
        .filter(|(_, mark)| **mark)
        .map(|(line, _)| *line)
        .collect();
    if !already.contains(&true) {
        let again = ae::session::trimhold::hold(&kept, new, &[], session, cap);
        assert_eq!((again.kept, again.cut), (kept.len(), 0));
    }
});
