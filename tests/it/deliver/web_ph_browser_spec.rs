//! Slice H in the real browser: the stopped tooltip never restates the name as
//! its own role, and the proven-without-route sentence stays pinned.
//!
//! Items 1 and 2 of the brief, on a real listener and a real rig. The stopped
//! arms flip the recorded tmux server, as slice E does; the own-name arm forces
//! only the state reply's `orchestrator.name` to the canonical name, so the
//! stopped state and ae's reason stay the server's. The proven-without-route
//! arm removes `launch_id.main`, which `prove_role` never reads and
//! `route_facts` refuses on an empty launch, so the server itself emits
//! `proven` with `route: null`.
//!
//! Each case proves its fixture through `window.__ph` before it judges the
//! page, so a fixture failure never reads as a product failure. The state
//! wrapper strips `If-None-Match` and serves its own `ETag`, as the P3 fleet
//! fixture does; without both, a 304 would hide the fixture or keep it after
//! the restore.

use super::{Cell, Checked, Failed, PAGE_WAIT, Rig, Tab, Value, ok, smoke_rig, start_listener};

const OWNER: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};

/// The fixture wrapper: record every state reply, rewrite the name for one
/// arm, and answer 200 with its own `ETag` so the app never keeps a 304 body.
const FIXTURE: &str = r"
(() => {
  const real = window.fetch.bind(window);
  const probe = window.__ph = {arm: 'observe', seen: 0, served: null,
    name: '', state: '', why: '', route: null};
  window.__phRestore = () => { window.fetch = real; };
  window.fetch = async (url, init) => {
    if (url !== '/api/state') return real(url, init);
    const headers = new Headers(init?.headers);
    headers.delete('If-None-Match');
    const answer = await real(url, {...init, headers});
    if (answer.status !== 200) return answer;
    const body = await answer.json();
    const seat = body && body.orchestrator ? body.orchestrator : {};
    probe.served = {name: seat.name, state: seat.state, why: seat.why};
    if (probe.arm === 'own-name') seat.name = 'orchestrator';
    probe.name = typeof seat.name === 'string' ? seat.name : '';
    probe.state = typeof seat.state === 'string' ? seat.state : '';
    probe.why = typeof seat.why === 'string' ? seat.why : '';
    probe.route = body.route;
    probe.seen += 1;
    return new Response(JSON.stringify(body), {
      headers: {'Content-Type': 'application/json', 'ETag': 'ph-' + probe.seen}
    });
  };
  return {ok: true};
})()
";

/// The loaded page: a proven orchestrator with a route, so the line is quiet.
const READY: &str = r"
const foot = document.querySelector('[data-role=standing]');
const seat = foot?.querySelector('[data-role=seat]');
const version = foot?.querySelector('[data-role=version]');
const seen = {seat: !!seat, version: version?.textContent.trim(),
  placeholder: box()?.placeholder};
return {ok: !!foot && !seat && !!version && /^ae /.test(version.textContent) &&
  !!box() && (seen.placeholder || '').startsWith('Message '), seen};
";

/// `want` is `{name, real}`: the name the reply must carry, and the session
/// name the server itself recorded. The fixture gate reads the served object;
/// the pin reads the sentence and the exact title.
const STOPPED: &str = r"
const {name, real} = JSON.parse(want);
const foot = document.querySelector('[data-role=standing]');
const seat = foot?.querySelector('[data-role=seat]');
const text = seat?.textContent.replace(/\s+/g, ' ').trim() || '';
const title = seat?.getAttribute('title') || '';
const probe = window.__ph || {};
const seen = {text, title, served: probe.served, name: probe.name, state: probe.state,
  why: probe.why, cls: seat?.className, placeholder: box()?.placeholder};
const fixture = probe.served && probe.served.state === 'stopped' &&
  probe.served.name === real && probe.name === name && probe.why !== '' &&
  probe.route === null;
const tip = 'Session ' + name + ' does not run: ' + probe.why + '.';
return {ok: !!seat && fixture && text === 'Cannot send: the orchestrator is stopped.' &&
  title === tip && !title.includes(name + ' is the orchestrator') &&
  seat.classList.contains('st-need') &&
  (seen.placeholder || '').startsWith('No orchestrator'), seen};
";

/// The proven seat holds the role and runs, but its main launch is gone, so
/// the server emits no route. The sentence and title are pinned exactly.
const NOT_READY: &str = r"
const foot = document.querySelector('[data-role=standing]');
const seat = foot?.querySelector('[data-role=seat]');
const text = seat?.textContent.replace(/\s+/g, ' ').trim() || '';
const title = seat?.getAttribute('title') || '';
const probe = window.__ph || {};
const seen = {text, title, served: probe.served, name: probe.name, state: probe.state,
  route: probe.route, cls: seat?.className, placeholder: box()?.placeholder};
const fixture = probe.served && probe.served.state === 'proven' &&
  probe.route === null && probe.name !== '' && probe.served.name === probe.name;
const tip = 'ae cannot send to ' + probe.name + ' now.';
return {ok: !!seat && fixture && text === 'Cannot send: the orchestrator is not ready.' &&
  title === tip && seat.classList.contains('st-need') &&
  (seen.placeholder || '').startsWith('No orchestrator'), seen};
";

/// The restore control: a proven route brings the quiet line back.
const QUIET: &str = r"
const foot = document.querySelector('[data-role=standing]');
const seat = foot?.querySelector('[data-role=seat]');
const probe = window.__ph || {};
return {ok: !!foot && !seat && probe.seen > 0,
  saw: {seat: !!seat, seen: probe.seen}};
";

fn receipt(failures: &mut Vec<String>, result: Checked, check: &str) {
    match result {
        Ok(()) => ok(check, OWNER),
        Err(failed) => failures.push(format!(
            "web-smoke FAILED at {} ({}): {}",
            failed.check,
            OWNER.name(),
            failed.detail
        )),
    }
}

fn prepare(tab: &mut Tab, link: &str) -> Checked {
    tab.view(OWNER);
    let loaded = tab.call("Page.navigate", Value::obj([("url", Value::str(link))]));
    if let Some(error) = loaded.get_str("errorText") {
        return Err(Failed::new("ph-open", error));
    }
    tab.until("ph-open", READY, "", PAGE_WAIT).map(drop)
}

fn install(tab: &mut Tab) -> Checked {
    tab.eval(FIXTURE)
        .map(drop)
        .map_err(|why| Failed::new("ph-fixture", why))
}

fn arm(tab: &mut Tab, name: &str) -> Checked {
    let rendered = Value::str(name).render();
    tab.eval(&format!("window.__ph.arm = {rendered}"))
        .map(drop)
        .map_err(|why| Failed::new("ph-fixture", why))
}

fn uninstall(tab: &mut Tab) -> Checked {
    tab.eval("window.__phRestore && window.__phRestore()")
        .map(drop)
        .map_err(|why| Failed::new("ph-fixture", why))
}

fn rewrite(rig: &Rig, key: &str, value: Option<&str>) -> Checked {
    ae::meta::rewrite(&rig.dir, key, value)
        .map_err(|error| Failed::new("ph-fixture", format!("rewrite {key}: {error:?}")))
}

/// The `launch_id.main` the rig recorded, read before the pin removes it.
fn launch_main(rig: &Rig) -> Result<String, Failed> {
    let meta = std::fs::read_to_string(rig.dir.join("meta"))
        .map_err(|error| Failed::new("ph-proven-no-route", format!("read meta: {error}")))?;
    meta.lines()
        .find_map(|line| line.strip_prefix("launch_id.main="))
        .map(ToOwned::to_owned)
        .ok_or_else(|| Failed::new("ph-proven-no-route", "meta has no launch_id.main"))
}

/// The canonical name: the state reply is the real stopped state, with only
/// its name replaced. On base the old title fails this pin after the fixture
/// gate passed.
fn own_name(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "ph-stopped-own-name";
    let missing = rig.scratch.join("ph-missing-socket");
    arm(tab, "own-name")?;
    rewrite(rig, "tmux_server", missing.to_str())?;
    let want = Value::obj([
        ("name", Value::str("orchestrator")),
        ("real", Value::str(rig.session.as_str())),
    ])
    .render();
    let seen = tab.until(CHECK, STOPPED, &want, PAGE_WAIT);
    let restore = rewrite(rig, "tmux_server", rig.sock.to_str());
    let seen = seen?;
    restore?;
    tab.until(CHECK, QUIET, "", PAGE_WAIT).map(drop)?;
    drop(seen);
    Ok(())
}

/// A stopped seat under any other name: the same invariant, and the title
/// still names the session.
fn other_name(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "ph-stopped-other-name";
    let missing = rig.scratch.join("ph-missing-socket");
    arm(tab, "observe")?;
    rewrite(rig, "tmux_server", missing.to_str())?;
    let want = Value::obj([
        ("name", Value::str(rig.session.as_str())),
        ("real", Value::str(rig.session.as_str())),
    ])
    .render();
    let seen = tab.until(CHECK, STOPPED, &want, PAGE_WAIT);
    let restore = rewrite(rig, "tmux_server", rig.sock.to_str());
    let seen = seen?;
    restore?;
    tab.until(CHECK, QUIET, "", PAGE_WAIT).map(drop)?;
    drop(seen);
    Ok(())
}

/// Item 2: proven, but the main launch is gone, so there is no route. Its
/// sentence and title are unchanged by slice H and pinned here.
fn proven_no_route(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "ph-proven-no-route";
    let launch = launch_main(rig)?;
    arm(tab, "observe")?;
    rewrite(rig, "launch_id.main", None)?;
    let seen = tab.until(CHECK, NOT_READY, "", PAGE_WAIT);
    let restore = rewrite(rig, "launch_id.main", Some(launch.as_str()));
    let seen = seen?;
    restore?;
    tab.until(CHECK, QUIET, "", PAGE_WAIT).map(drop)?;
    drop(seen);
    Ok(())
}

pub(super) fn check_ph(tab: &mut Tab) -> Option<String> {
    let rig = smoke_rig();
    let listener = start_listener(&rig.scratch);
    let mut failures = Vec::new();
    let ran = (|| {
        prepare(tab, &listener.link())?;
        install(tab)?;
        receipt(&mut failures, own_name(tab, &rig), "ph-stopped-own-name");
        receipt(
            &mut failures,
            other_name(tab, &rig),
            "ph-stopped-other-name",
        );
        receipt(
            &mut failures,
            proven_no_route(tab, &rig),
            "ph-proven-no-route",
        );
        uninstall(tab)?;
        tab.flush();
        if !tab.problems.is_empty() {
            return Err(Failed::new("ph-console", tab.problems.join("; ")));
        }
        Ok(())
    })();
    tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str("about:blank"))]),
    );
    listener.shutdown();
    if let Err(failed) = ran {
        failures.push(format!(
            "web-smoke FAILED at {} (slice H): {}",
            failed.check, failed.detail
        ));
    }
    (!failures.is_empty()).then(|| failures.join("\n"))
}
