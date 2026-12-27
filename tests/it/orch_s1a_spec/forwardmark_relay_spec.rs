//! A forwarded ask binds no relay, and it proves none that cited it. The asks are real console
//! ingress; the fixture adds the journal member the bridge writes for a forwarded message.

use super::*;

const REFUSED: &str = "forwarded or sent through a bot, not the owner's own words";

fn mark(r: &Rig, id: &str) {
    substitute_owner_opening(r, id, r#""actor":"console:local","forwarded":"telegram""#);
}

fn input(r: &Rig, update: i64) -> Event {
    let uuid = uuid_of("orch");
    telegram(&r.world.root, &r.caller.dir, "orch", "boss", &uuid, update)
}

fn id_of(event: &Event) -> &str {
    let Some(id) = event.reference.as_deref() else {
        panic!("an ask without an id: {event:?}");
    };
    id
}

#[test]
fn a_forwarded_ask_binds_no_relay_and_the_owners_next_ask_does() {
    let r = rig("fwdrelay");
    stamp(&r, "1");
    let forward = input(&r, 41);
    mark(&r, id_of(&forward));
    let target = r.owner.home.as_str();
    let args = |id| [target, "--owner-input", id, "--task", TASK];
    refuse(&r, &args(id_of(&forward)), REFUSED);
    let own = input(&r, 42);
    let (id, _) = deliver(&r, &args(id_of(&own))[1..]);
    proved(
        &verify(&r, target, &r.owner.tool.pane, &id),
        &own.ts.to_string(),
        "orch",
        "lead",
        OWNER,
    );
}

#[test]
fn a_relay_that_cites_a_forwarded_ask_proves_nothing() {
    let r = rig("fwdcited");
    stamp(&r, "1");
    let cited = input(&r, 43);
    let (id, _) = deliver(&r, &["--owner-input", id_of(&cited), "--task", TASK]);
    let check = || verify(&r, &r.owner.home, &r.owner.tool.pane, &id);
    proved(&check(), &cited.ts.to_string(), "orch", "lead", OWNER);
    mark(&r, id_of(&cited));
    for out in [check(), verify(&r, "orch", &r.caller.pane, id_of(&cited))] {
        unproved(&out);
        assert!(words(&out).contains(REFUSED), "{}", words(&out));
    }
}
