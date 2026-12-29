use super::*;
use ae::harness_state::{HarnessState, classify};
use ae::tool::ToolKind;
use std::fmt::Write as _;

const HEAD: &str = "RULES UPDATE (ae ";
const HELD_RULE: &str = "A fixture rule already delivered at launch.";
// SHA-256 of HELD_RULE as UTF-8, calculated independently with shasum -a 256.
const HELD_HASH: &str = "f10500162adc3c58ae758047f2220ea72d116105e17c0d6d2bb33b81d0066aa2";

fn receipt(rig: &Rig) -> (String, usize) {
    let received = fs::read_to_string(rig.root.join("received")).expect("composer receipt");
    let enters = fs::read_to_string(rig.root.join("enters")).expect("submit record");
    (received, enters.lines().count())
}

fn submitted_body(rig: &Rig, before: &(String, usize), heading: &str) -> String {
    let (after, enters) = receipt(rig);
    assert_eq!(enters, before.1 + 1, "one Enter for {heading}");
    let turn = after
        .strip_prefix(&before.0)
        .expect("only the new turn follows the prior receipts");
    assert_eq!(turn.matches(heading).count(), 1, "{turn:?}");
    let Some((_, pointer)) = turn.split_once(" B in your session dir: messages/") else {
        return turn.to_owned();
    };
    let (name, _) = pointer
        .split_once(" — ")
        .expect("the body pointer has a suffix");
    assert_eq!(
        Path::new(name).file_name().and_then(|n| n.to_str()),
        Some(name)
    );
    fs::read_to_string(rig.tool.dir.join("messages").join(name))
        .expect("the new turn's submitted pointer names its complete body")
}

fn declare(rig: &Rig, state: &str) {
    let world = ManuallyDrop::new(World {
        root: rig.root.clone(),
        sock: rig.socket.clone(),
    });
    let scope = format!("@{}", rig.home);
    let out = world.run(
        Some(&rig.tool.pane),
        &[
            &scope,
            "state",
            state,
            "The fixture marks the real orchestrator through its ordinary state helper.",
        ],
        &[],
    );
    assert_eq!(out.0, Some(0), "{}", words(&out));
}

fn assert_update(rig: &Rig, before: &(String, usize), rules: &Path, expected: &str) {
    let body = submitted_body(rig, before, HEAD);
    assert!(body.contains(HEAD));
    let heading = format!("OWNER STANDING RULES (from {})", rules.display());
    assert!(body.contains(&heading), "the turn names the owner file");
    assert_eq!(body.matches(expected).count(), 1, "one complete rules body");
    assert!(body.contains("--- END OWNER STANDING RULES ---"));
}

fn start_with_old_charter(rig: &Rig, held_hash: Option<&str>) -> (OwnedChild, Stepper) {
    super::super::orchrename_charter_spec::turn_fixture(rig);
    let global = rig.root.join("config");
    let meta = rig.tool.dir.join("meta");
    prepare_old_launch(rig, &global, &meta);
    let mut record = fs::read_to_string(&meta).expect("the orchestrator meta");
    record.push_str("sweep_sec=0\n");
    if let Some(hash) = held_hash {
        writeln!(record, "rules.main={hash}\nrules_launch.main=tok-rig")
            .expect("append the rules stamp to the in-memory metadata fixture");
    }
    fs::write(&meta, record).expect("disable unrelated overview turns");
    declare(rig, "done");
    let (watchdog, mut stepper) = start_watchdog(rig, &global);
    stepper.ready();
    // Calibrate the real stepped delivery and advance to the current
    // charter through its own normal turn, regardless of charter version.
    if !receipt(rig).0.contains(CHARTER_HEAD) {
        stepper.step();
    }
    let received = receipt(rig);
    assert_charter_notice(&rig.tool.dir, &received.0);
    assert!(!received.0.contains(HEAD), "the charter owns its own turn");
    (watchdog, stepper)
}

#[test]
fn a_charter_update_explicitly_preserves_the_owner_rules() {
    let rig = Rig::new("ownerrulescharter");
    let rules = rig.root.join("orchestrator-rules.md");
    fs::write(&rules, HELD_RULE).expect("the live seat holds this rules file");
    let (_watchdog, _stepper) = start_with_old_charter(&rig, Some(HELD_HASH));
    let body = submitted_body(&rig, &(String::new(), 0), CHARTER_HEAD);
    let first = body
        .lines()
        .find(|line| line.starts_with(CHARTER_HEAD))
        .expect("the charter header line");
    assert!(
        first.contains("OWNER STANDING RULES") && first.contains("stays in force"),
        "the charter header explicitly preserves separately held rules: {first:?}"
    );
}

#[test]
fn a_rule_delivered_at_launch_is_not_repeated_after_the_charter_update() {
    let rig = Rig::new("ownerrulesheld");
    let rules = rig.root.join("orchestrator-rules.md");
    fs::write(&rules, HELD_RULE).expect("the file matches the existing launch stamp");
    let (_watchdog, mut stepper) = start_with_old_charter(&rig, Some(HELD_HASH));
    let charter = receipt(&rig);
    stepper.steps(2);
    assert_eq!(
        receipt(&rig),
        charter,
        "the launching seat already holds these bytes"
    );
    let updated = "A new fixture rule after launch.";
    fs::write(&rules, updated).expect("change the same file");
    stepper.step();
    assert_update(&rig, &charter, &rules, updated);
}

#[test]
fn a_live_rule_change_waits_for_idle_and_submits_once_per_change() {
    let rig = Rig::new("ownerrules");
    let rules = rig.root.join("orchestrator-rules.md");
    fs::write(&rules, HELD_RULE).expect("an owner file already exists when the charter lags");
    let (_watchdog, mut stepper) = start_with_old_charter(&rig, None);
    let charter = receipt(&rig);
    stepper.step();
    assert_update(&rig, &charter, &rules, HELD_RULE);
    let initial = receipt(&rig);

    declare(&rig, "working");
    let first = "Fixture owner rule for the first live edit.";
    fs::write(&rules, first).expect("the owner publishes the first edit");
    stepper.step();
    assert_eq!(receipt(&rig), initial, "a working seat gets no update");
    declare(&rig, "done");
    stepper.step();
    assert_update(&rig, &initial, &rules, first);

    let after_first = receipt(&rig);
    fs::write(&rules, first).expect("rewrite the same contents");
    stepper.steps(2);
    assert_eq!(
        receipt(&rig),
        after_first,
        "the same contents are not sent twice"
    );

    let second = format!("# Second edit\n{}", "Complete fixture line.\n".repeat(430));
    fs::write(&rules, &second).expect("the owner publishes a second edit");
    stepper.step();
    assert_update(&rig, &after_first, &rules, &second);
    let after_second = receipt(&rig);
    stepper.step();
    assert_eq!(
        receipt(&rig),
        after_second,
        "no repeat after the second edit"
    );

    fs::write(&rules, [0xff]).expect("the next write is not valid UTF-8");
    stepper.step();
    assert_eq!(receipt(&rig), after_second, "invalid bytes send no turn");

    fs::remove_file(&rules).expect("the owner removes the current rules");
    stepper.step();
    let removed = submitted_body(&rig, &after_second, HEAD);
    assert!(removed.contains("no longer apply"), "{removed:?}");
    assert!(!removed.contains("Complete fixture line."));
    let after_removal = receipt(&rig);
    stepper.step();
    assert_eq!(receipt(&rig), after_removal, "no repeat after removal");
}

/// An unconfirmed charter turn holds back its own render, never a later edit of the owner.
#[test]
fn an_unconfirmed_charter_turn_does_not_withhold_a_later_owner_rule() {
    let rig = Rig::new("ownerrulesopen");
    let rules = rig.root.join("orchestrator-rules.md");
    fs::write(&rules, HELD_RULE).expect("the file matches the existing launch stamp");
    let (_watchdog, mut stepper) = start_with_old_charter(&rig, Some(HELD_HASH));
    let pane = &rig.tool.pane;
    let claim = || {
        let meta = fs::read_to_string(rig.tool.dir.join("meta")).expect("the seat record");
        let row = meta
            .lines()
            .find(|line| line.starts_with("instructions_pending.main="));
        row.map(str::to_owned)
    };
    let holds = |stepper: &mut Stepper, why: &str| {
        let before = (receipt(&rig), rig.screen(pane));
        stepper.step();
        assert_eq!((receipt(&rig), rig.screen(pane)), before, "{why}");
    };
    let clear = |state: HarnessState| {
        rig.key(pane, "C-u");
        rig.wait(pane, "SETUP: an empty box", |screen| {
            !screen.contains(CHARTER_HEAD) && classify(screen, ToolKind::Codex) == state
        });
    };

    // The same charter in other words, for a box that keeps its text at Enter.
    assert_eq!(claim(), None, "SETUP: the first charter turn landed");
    let [swallow, busy] = ["control.swallow", "control.busy"].map(|name| rig.root.join(name));
    fs::write(&swallow, []).expect("SETUP: Enter is lost");
    let overlay = rig.root.join("orchestrator.config");
    let prompt = fs::read_to_string(&overlay).expect("the seat overlay");
    fs::write(&overlay, prompt.replace(OWNER_LINE, "Another sentence."))
        .expect("SETUP: the render changes, its charter version does not");
    stepper.step();
    let uncertain = claim();
    assert!(uncertain.is_some(), "SETUP: the new turn is unconfirmed");
    assert!(
        rig.screen(pane).contains(CHARTER_HEAD),
        "SETUP: its pointer stands in the box"
    );

    let edited = "Fixture owner rule written after the uncertain turn.";
    fs::write(&rules, edited).expect("the owner edits the rules");
    holds(&mut stepper, "no turn on top of a pointer in the box");
    // An Enter that landed unread leaves an empty box, a running turn and the old `done`.
    fs::remove_file(swallow).expect("SETUP: Enter arrives again");
    fs::write(&busy, []).expect("SETUP: a turn runs");
    clear(HarnessState::Busy);
    holds(&mut stepper, "an empty box admits no turn while one runs");

    fs::remove_file(busy).expect("SETUP: the turn ends");
    clear(HarnessState::Idle);
    let before = receipt(&rig);
    stepper.steps(2);
    assert_update(&rig, &before, &rules, edited);
    holds(&mut stepper, "one turn for one edit, no charter replay");
    assert_eq!(claim(), uncertain, "the charter turn stays uncertain");

    // A damaged record sends nothing. The restored row alone lets the same edit through.
    let meta = rig.tool.dir.join("meta");
    let valid = uncertain.expect("SETUP: the open claim");
    let damaged = format!("{valid},x");
    let swap = |from: &str, to: &str| {
        let record = fs::read_to_string(&meta).expect("the seat record");
        fs::write(&meta, record.replace(from, to)).expect("SETUP: the record");
        assert_eq!(claim().as_deref(), Some(to), "SETUP: the claim row");
    };
    let second = "Fixture owner rule written beside a damaged claim.";
    fs::write(&rules, second).expect("the owner edits the rules again");
    swap(&valid, &damaged);
    holds(&mut stepper, "a damaged claim admits no turn");
    swap(&damaged, &valid);
    let before = receipt(&rig);
    stepper.step();
    assert_update(&rig, &before, &rules, second);
}
