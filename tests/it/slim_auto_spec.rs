//! The automatic reseat of a slim worker at its usage limit. A profile without a slim form cannot
//! take it, so the watchdog has to pass over such a profile and not stop there.
//!
//! Child of `reseat_headroom_spec`: it uses the rig and the stepped watchdog of that file. No name
//! here has the word slim, because the notice has to say it by itself.

use ae::autoreseat::{FAILED_ACTION, RETRY_COOLDOWN_SECS};

use super::{
    ATTEMPT_ACTION, DONE_ACTION, HELD_ACTION, REFUSED_ACTION, Rig, Timestamp, booked, configure,
    isolate, phase1_remove_unused_profile, rebind, records, until, until_stepped, watch_stepped,
};

/// A slim worker at its limit, and its pane. `targets` is the row of its profile in
/// `[auto_reseat]`. No account has a quota reading, because a known one would come before an
/// unknown one, and then the order of the row would prove nothing.
fn limited_worker(tag: &str, targets: &str) -> (Rig, String) {
    let rig = Rig::new(tag);
    configure(&rig, "", "fake-claude-b", targets);
    std::fs::write(rig.scratch.join("slim-rules.md"), "Hard limits.\n")
        .expect("SETUP: the core text");
    rig.seat_rows("spawned.0", "scout", "claude-b", "claude");
    std::fs::write(
        rig.dir.join("meta"),
        format!("{}slim.spawned.0=on\n", rig.meta()),
    )
    .expect("SETUP: the slim row");
    let pane = rig.new_pane("spawned.0", "scout");
    isolate(&rig, &pane);
    rig.start(&pane, "spawned.0", "claude");
    rig.mark_limited(&pane);
    (rig, pane)
}

/// Whether the journal has a record of the worker with one of these actions.
fn has(rig: &Rig, actions: &[&str]) -> bool {
    actions.iter().any(|action| !booked(rig, action).is_empty())
}

/// Every line that the chat of the owner got.
fn chat_lines(rig: &Rig) -> Vec<String> {
    records(rig)
        .into_iter()
        .filter(|event| event.action == "chat")
        .filter_map(|event| event.summary)
        .collect()
}

/// The wait before the next try of the same limit passes: every record gets older by it, and so
/// does each mention of its time.
fn cool_down(rig: &Rig) {
    let mut text = rig.events();
    for event in records(rig) {
        let older = Timestamp::from_epoch(event.ts.epoch() - RETRY_COOLDOWN_SECS - 60);
        text = text.replace(&event.ts.to_string(), &older.to_string());
    }
    std::fs::write(rig.dir.join("events.jsonl"), text).expect("SETUP: the older journal");
}

/// ae moves the worker to `fake-claude-a` at the first try, and its slim row stays `row`. Gives the
/// words of the start there.
#[track_caller]
fn assert_goes_to_claude(rig: &Rig, row: &str) -> String {
    let before = rig.launched().len();
    let mut daemon = watch_stepped(rig);
    until_stepped(rig, &mut daemon, || {
        has(rig, &[ATTEMPT_ACTION, REFUSED_ACTION])
    });
    // No further cycle: the next tool draws the same limit and would be moved again.
    until(rig, || {
        has(
            rig,
            &[DONE_ACTION, REFUSED_ACTION, FAILED_ACTION, HELD_ACTION],
        )
    });
    let journal = rig.events();
    let profile = rig.meta_row("profile.spawned.0");
    assert_eq!(profile, "fake-claude-a", "{journal}");
    assert_eq!(booked(rig, ATTEMPT_ACTION).len(), 1, "{journal}");
    assert_eq!(booked(rig, DONE_ACTION).len(), 1, "{journal}");
    assert_eq!(rig.meta_row("slim.spawned.0"), row, "{journal}");
    let start = rig.launched().split_off(before);
    assert_eq!(start.matches("--no-chrome").count(), 1, "{start}");
    start
}

/// S17. Kills: a move to the first profile, an attempt that fails there, a move that loses the
/// form, silence, a notice that hides the reason, and a notice for each try.
#[test]
fn a_limited_slim_worker_passes_over_a_profile_without_a_slim_form_and_says_once_if_none_is_left() {
    {
        let (rig, _pane) = limited_worker("hrthin", "fake-opencode, fake-claude-a");
        assert_goes_to_claude(&rig, "on");
    }

    let (rig, pane) = limited_worker("hrthinnone", "fake-opencode, fake-grok");
    // The other accounts of the same client would take it without a row.
    for twin in ["fake-claude", "fake-claude-a"] {
        phase1_remove_unused_profile(&rig, twin);
    }
    let pid = rig.tool_pid(&pane, "claude");
    for time in ["the first try", "the next try"] {
        let mut daemon = watch_stepped(&rig);
        until_stepped(&rig, &mut daemon, || !chat_lines(&rig).is_empty());
        daemon.stepper.steps(3);
        let (lines, journal) = (chat_lines(&rig), rig.events());
        assert_eq!(lines.len(), 1, "{time}: {journal}");
        for word in ["scout", "slim"] {
            assert!(lines[0].contains(word), "{time}: no {word} in {lines:?}");
        }
        let profile = rig.meta_row("profile.spawned.0");
        assert_eq!(profile, "fake-claude-b", "{time}: {journal}");
        assert_eq!(rig.tool_pid(&pane, "claude"), pid, "{time}: it still runs");
        drop(daemon);
        cool_down(&rig);
    }
}

/// S17, X11: Codex has a slim form, so the worker can go there. Kills: a profile that ae passes
/// over, a move that loses the form, and words of the old client.
#[test]
fn a_limited_slim_worker_takes_a_codex_profile_in_its_form() {
    let (rig, _pane) = limited_worker("hrthincx", "fake-opencode, fake-codex");
    // The other accounts of the same client would take it without a row.
    for twin in ["fake-claude", "fake-claude-a"] {
        phase1_remove_unused_profile(&rig, twin);
    }
    let before = rig.launched().len();
    let mut daemon = watch_stepped(&rig);
    until_stepped(&rig, &mut daemon, || {
        has(&rig, &[ATTEMPT_ACTION, REFUSED_ACTION]) || !chat_lines(&rig).is_empty()
    });
    let tried = booked(&rig, ATTEMPT_ACTION).len();
    assert_eq!(tried, 1, "ae finds a profile: {}", rig.events());
    // This Codex draws no box, so ae cannot prove the first turn. The start itself is enough here.
    let log = || rig.launched().split_off(before);
    let over = [REFUSED_ACTION, FAILED_ACTION, HELD_ACTION];
    until(&rig, || log().contains("\ncwd=") || has(&rig, &over));
    let (start, journal) = (log(), rig.events());
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-codex", "{journal}");
    assert_eq!(rig.meta_row("slim.spawned.0"), "on", "{journal}");
    let words = "skills.include_instructions=false";
    assert_eq!(start.matches(words).count(), 1, "{start} {journal}");
    assert!(!start.contains("--no-chrome"), "{start}");
}

/// S17, X11: Codex has a slim form, but ae cannot use it beside this project layer, because the kind
/// of the server is unknown. Kills: a look at the profile alone. It picks the same target at every
/// try, and the worker stays at its limit although the next profile could take it.
#[test]
fn a_limited_slim_worker_passes_over_a_codex_profile_beside_a_layer_that_refuses() {
    let (rig, _pane) = limited_worker("hrthinlayer", "fake-codex, fake-claude-a");
    let layers = rig.scratch.join("work/.codex");
    std::fs::create_dir_all(&layers).expect("SETUP: the folder of the layer");
    let text = "[mcp_servers.lone]\nenabled = true\n";
    std::fs::write(layers.join("config.toml"), text).expect("SETUP: the layer");
    assert_goes_to_claude(&rig, "on");
}

/// S9, S17: the core text is the same for every profile, so a broken one says nothing about any of
/// them. The owner has to hear which file needs a repair. Kills: a notice that gives a profile the
/// fault and hides the file, a move without the core text, and a stop.
#[test]
fn a_limited_slim_worker_with_a_broken_core_text_stays_and_the_owner_hears_the_file() {
    let (rig, pane) = limited_worker("hrthincore", "fake-claude-a");
    let core = rig.scratch.join("slim-rules.md");
    std::fs::write(core, "").expect("SETUP: an empty core text");
    let pid = rig.tool_pid(&pane, "claude");
    let mut daemon = watch_stepped(&rig);
    let over = [DONE_ACTION, REFUSED_ACTION, FAILED_ACTION, HELD_ACTION];
    until_stepped(&rig, &mut daemon, || has(&rig, &over));
    let journal = rig.events();
    let refused = booked(&rig, REFUSED_ACTION);
    let why = refused.first().and_then(|event| event.summary.as_deref());
    let names_the_file = |text: &str| text.contains("slim-rules.md");
    assert!(why.is_some_and(names_the_file), "{why:?}: {journal}");
    until(&rig, || {
        chat_lines(&rig).iter().any(|line| names_the_file(line))
    });
    let profile = rig.meta_row("profile.spawned.0");
    assert_eq!(profile, "fake-claude-b", "{journal}");
    assert_eq!(rig.tool_pid(&pane, "claude"), pid, "it still runs");
}

/// Give the account in `home` one server and the skill `pdf`.
fn furnish(rig: &Rig, home: &str, server: &str) {
    let home = rig.scratch.join(home);
    let skill = home.join("skills/pdf");
    std::fs::create_dir_all(&skill).expect("SETUP: the folder of a skill");
    std::fs::write(skill.join("SKILL.md"), "Read me.\n").expect("SETUP: a skill");
    let record = format!(r#"{{"mcpServers":{{"{server}":{{"command":"true"}}}}}}"#);
    std::fs::write(home.join(".claude.json"), record).expect("SETUP: the record of an account");
}

/// T13: the next account has the skill of the worker and not its server. The worker still goes there,
/// although the account after that one has both. The owner hears what is missing, and the row keeps
/// it for a later account. Kills: a worker that stays at its limit, another order of the accounts,
/// silence, and a row that forgets the server.
#[test]
fn a_limited_slim_worker_moves_without_the_server_that_the_next_account_lacks() {
    let (rig, _pane) = limited_worker("hrthintool", "fake-claude-a, fake-claude-c");
    let config = rig.scratch.join("config");
    let text = std::fs::read_to_string(&config).expect("SETUP: the config");
    let second = text.lines().find(|row| row.starts_with("fake-claude-a ="));
    let second = second.expect("SETUP: the row of the second account");
    let third = second
        .replace("fake-claude-a", "fake-claude-c")
        .replace("home-a", "home-c");
    let text = text.replacen(second, &format!("{second}\n{third}"), 1);
    std::fs::write(&config, text).expect("SETUP: a third account");
    for (home, server) in [
        ("home-b", "house"),
        ("home-a", "garden"),
        ("home-c", "house"),
    ] {
        furnish(&rig, home, server);
    }
    let row = "on+mcp=house+skill=pdf";
    rebind(&rig, "slim.spawned.0", row);

    let start = assert_goes_to_claude(&rig, row);
    let missed =
        |line: &str| line.to_lowercase().contains("not available") && line.contains("house");
    assert!(start.lines().any(missed), "the worker hears it: {start}");
    assert!(start.contains("home-a/skills/pdf/SKILL.md"), "{start}");
    let moved = |line: &String| line.contains(" moved ");
    until(&rig, || chat_lines(&rig).iter().any(moved));
    let lines = chat_lines(&rig);
    let told = lines.iter().find(|line| moved(line)).expect("the notice");
    assert!(told.contains("house") && !told.contains("pdf"), "{told}");
}
