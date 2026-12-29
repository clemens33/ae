//! A chat style proof is believed only while every part of it holds: today's
//! style, the seat's current launch, and the recorded start still running in the
//! delivered pane. Anything else keeps the long footer and the line lands.

use std::fs;

use super::{
    read, recorded_context, rig, stamp_config, stamp_launch, stored, telegram_words, wait_for,
};

/// `key=<style> <slot>:<launch>` of a row, then its pid and start identity.
fn parts(row: &str) -> (&str, &str, &str) {
    let mut words = row.rsplitn(3, ':');
    let identity = words.next().expect("identity");
    let pid = words.next().expect("pid");
    (words.next().expect("style and launch"), pid, identity)
}

#[test]
fn a_style_proof_with_one_wrong_part_keeps_the_long_footer() {
    let r = rig("footerstale");
    let [lead, colead] = stamp_config(&r, ["claude", "claude"]);
    let tool_dir = lead.parent().expect("private fixture directory");
    fs::write(tool_dir.join("footer-tui"), crate::deliver::FAKE_TUI).expect("fixture composer");
    stamp_launch(&r, &["stamp-check", "--local", "--no-attach"]);
    for receipt in [&lead, &colead] {
        assert!(recorded_context(receipt).contains(ae::tracked::CHAT_REPLY_STYLE));
    }
    wait_for("the launched fixture draws its input box", || {
        tool_dir.join("footer-control.drawn").is_file()
    });
    let dir = r.world.root.join("sessions/stamp-check");
    let meta_path = dir.join("meta");
    // The long footer takes more rows than a default window has. A real client scrolls inside its
    // box. This one lets its prompt row leave the screen, and then there is no box to read.
    let pane = read(&meta_path)
        .lines()
        .find_map(|line| line.strip_prefix("main_pane=").map(str::to_owned))
        .expect("setup: the pane of the lead");
    let resize = r.world.tmux("resize-window -x 80 -y 50 -t", &[&pane]);
    assert!(resize.0, "setup: room for the long footer");
    let rows = || {
        read(&meta_path)
            .lines()
            .filter(|line| line.starts_with("chat_style."))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let own = rows()
        .into_iter()
        .find(|row| row.starts_with("chat_style.main="))
        .expect("the lead start records its chat style");
    let other = rows()
        .into_iter()
        .find(|row| !row.starts_with("chat_style.main="))
        .expect("the colead start records its chat style");
    let uuid = ae::meta::Meta::parse(&read(&meta_path))
        .session_id()
        .expect("launched session identity")
        .to_owned();
    let record = |row: &str| {
        let next = read(&meta_path)
            .lines()
            .map(|line| {
                if line.starts_with("chat_style.main=") {
                    row
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&meta_path, next + "\n").expect("the edited record");
    };
    let mut update = 400;
    let mut keeps_style = |words: &str| {
        update += 1;
        let event = telegram_words(
            &r.world.root,
            &dir,
            "stamp-check",
            "lead",
            &uuid,
            update,
            words,
        );
        read(&stored(&event)).ends_with(ae::tracked::CHAT_REPLY_STYLE)
    };

    assert!(!keeps_style("the recorded start proves the style"));
    let (head, pid, identity) = parts(&own);
    let (key, _) = head.split_once('=').expect("key");
    let (_, start) = head.split_once(' ').expect("style and start");
    let (_, others_pid, others_identity) = parts(&other);
    for (why, row) in [
        (
            "no process reads this identity",
            format!("{head}:{pid}:Stale1"),
        ),
        (
            "a live tool with its true identity, in another pane",
            format!("{head}:{others_pid}:{others_identity}"),
        ),
        (
            "an earlier launch of the seat",
            format!("{head}-earlier:{pid}:{identity}"),
        ),
        (
            "another style text",
            format!("{key}={} {start}:{pid}:{identity}", "0".repeat(64)),
        ),
    ] {
        record(&row);
        assert!(keeps_style(why), "{why}: {row}");
    }
    record(&own);
    assert!(!keeps_style("the same record proves again"));
}
