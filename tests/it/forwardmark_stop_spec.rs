//! A forwarded text approves no bound stop, end or rename, and the owner's own comment right
//! after it does. The binary, the tmux server and the console ingress are real; the fixture adds
//! the journal member the bridge writes for a forwarded message.

use super::*;

const REFUSED: &str = "forwarded or sent through a bot, not the owner's own words";
const RENAMED: &str = "exec-renamed";

/// Mark the opening of `id` as the bridge marks a forwarded message.
fn mark(dispatcher: &Seat, id: &str) {
    let path = dispatcher.dir.join("events.jsonl");
    let before = fs::read_to_string(&path).unwrap_or_else(|why| panic!("owner journal: {why}"));
    let reference = format!(r#""ref":"{id}""#);
    let after: String = before
        .lines()
        .map(|line| {
            let opening = line.contains(r#""action":"ask""#) && line.contains(&reference);
            match line.strip_suffix('}').filter(|_| opening) {
                Some(open) => format!("{open},\"forwarded\":\"telegram\"}}\n"),
                None => format!("{line}\n"),
            }
        })
        .collect();
    assert_ne!(after, before, "the fixture marks the opening of {id}");
    fs::write(&path, after).unwrap_or_else(|why| panic!("marked journal: {why}"));
}

/// The arguments of the bound `verb` on the target, approved by `input`.
fn bound<'a>(verb: &'a str, id: &'a str, input: &'a str) -> Vec<&'a str> {
    let mut args = vec![verb, TARGET];
    match verb {
        "end" => args.push("--keep-history"),
        "rename" => args.push(RENAMED),
        _ => {}
    }
    args.extend(["--expect-uuid", id, "--owner-input", input]);
    args
}

/// A forwarded `<verb> exec-target` is refused by the bound `verb`, and changes nothing.
fn assert_forward_refused(verb: &str, update: i64) {
    let (rig, dispatcher) = fixture(&format!("fwd-{verb}"));
    let caller = Some(dispatcher.pane.as_str());
    let id = create(&rig, None, TARGET);
    declare(&rig, TARGET, "lead", "done");
    declare(&rig, TARGET, "colead", "working");
    let text = format!("{verb} {TARGET}");
    let forward = owner_input(&rig, &dispatcher, &text, update);
    mark(&dispatcher, &forward);
    let comment = owner_input(&rig, &dispatcher, &text, update + 1);
    let out = run(&rig, caller, &bound(verb, &id, &forward));
    refused(&out);
    assert!(words(&out).contains(REFUSED), "{}", words(&out));
    assert!(live(&rig, TARGET), "{verb} acted on a forwarded text");
    assert!(
        !events(&dispatcher.dir)
            .iter()
            .any(|row| row.owner_input.as_deref() == Some(forward.as_str())),
        "a refused forward leaves no dispatch"
    );
    succeeds(&run(&rig, caller, &bound(verb, &id, &comment)));
    assert!(!live(&rig, TARGET), "the owner's own comment approves");
    match verb {
        "end" => {
            let meta = rig.home.join("archive").join(&id).join("meta");
            let kept = fs::read_to_string(&meta).unwrap_or_else(|why| panic!("history: {why}"));
            let source = format!("source_session_id={id}");
            assert!(kept.lines().any(|row| row == source), "{kept}");
        }
        "rename" => {
            assert!(live(&rig, RENAMED));
            assert_eq!(uuid(&rig, RENAMED), id);
        }
        _ => assert_eq!(uuid(&rig, TARGET), id),
    }
}

#[test]
fn a_forwarded_stop_approves_nothing_and_the_owners_comment_after_it_does() {
    assert_forward_refused("stop", 241);
}

#[test]
fn a_forwarded_end_approves_nothing_and_the_owners_comment_after_it_does() {
    assert_forward_refused("end", 243);
}

#[test]
fn a_forwarded_rename_approves_nothing_and_the_owners_comment_after_it_does() {
    assert_forward_refused("rename", 245);
}
