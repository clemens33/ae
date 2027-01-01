//! Same-tab continuity through a real process restart, then real revocation.
//! The witness records HTTP statuses and counts, never credentials.

use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr};

use ae::json::Value;

use crate::web_run::{free_port, web_sessions_spec::Listener};

use super::{
    Cell, Checked, DRAFT, Failed, HOSTILE, HOSTILE_ROW, PAGE_WAIT, TYPED, Tab, sent, show_all,
    smoke_rig,
};

const WATCH_SESSION: &str = "
(() => {
  const receipt = { statuses: [], exchanges: 0, phase: 0 };
  window.__restartReceipt = receipt;
  const send = window.fetch.bind(window);
  window.fetch = (input, options) => {
    const path = new URL(typeof input === 'string' ? input : input.url, location.href).pathname;
    if (path === '/api/session') receipt.exchanges++;
    const phase = receipt.phase;
    return send(input, options).then(reply => {
      if (path === '/api/state') receipt.statuses.push([phase, reply.status]);
      return reply;
    });
  };
})();
";

const AUTHENTICATED: &str = "
const seen = window.__restartReceipt;
return {ok: !!seen && seen.phase === Number(want) && seen.exchanges === 1 &&
            seen.statuses.some(([phase, status]) => phase === seen.phase && status === 200) &&
            !seen.statuses.some(([, status]) => status === 401) && location.hash === '',
        saw: seen};
";

const WITNESS: &str = "web smoke topic written between starts";
const REVOKED: &str = "
const seen = window.__restartReceipt;
const refused = seen?.statuses.filter(([phase, status]) => phase === 2 && status === 401).length;
return {ok: seen?.phase === 2 && seen.exchanges === 1 && refused === 1 &&
            document.body.innerText.includes('open the newest link from ae web'),
        saw: {refused, exchanges: seen?.exchanges}};
";

pub(super) fn check_restart(tab: &mut Tab) -> Checked {
    let rig = smoke_rig();
    let port = free_port();
    let start = |forget| Listener::start(&rig.scratch, port, Some(&rig.sock), forget);
    let first = start(false);
    tab.view(Cell {
        width: 1440,
        height: 900,
        dark: true,
    });
    let installed = tab.call(
        "Page.addScriptToEvaluateOnNewDocument",
        Value::obj([("source", Value::str(WATCH_SESSION))]),
    );
    let script = installed.get_str("identifier").unwrap_or_default();
    let result = same_tab(tab, &rig, first, start);
    tab.call(
        "Page.removeScriptToEvaluateOnNewDocument",
        Value::obj([("identifier", Value::str(script))]),
    );
    result
}

fn same_tab(
    tab: &mut Tab,
    rig: &super::Rig,
    first: Listener,
    start: impl Fn(bool) -> Listener,
) -> Checked {
    tab.try_call(
        "Page.navigate",
        Value::obj([("url", Value::str(first.link()))]),
    )
    .map_err(|_| Failed::new("restart-setup", "navigation failed"))?;
    tab.until("restart-setup", HOSTILE_ROW, HOSTILE, PAGE_WAIT)?;
    tab.until("restart-setup", AUTHENTICATED, "0", PAGE_WAIT)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, first.port));
    tab.flush();
    let before = tab.problems.len();
    drop(first.stop());
    set_phase(tab, 1)?;

    append_witness(rig);
    let next = start(false);
    tab.flush();
    audit_gap(&mut tab.problems, before, address);
    tab.until("restart-keeps-tab", AUTHENTICATED, "1", PAGE_WAIT)?;
    tab.until(
        "restart-updates-chat",
        "const title = document.body.innerText.includes(want); return {ok: title, saw: title};",
        WITNESS,
        PAGE_WAIT,
    )?;
    show_all(tab, "restart-can-send")?;
    tab.click("restart-can-send", "box")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(DRAFT))]),
    );
    tab.until("restart-can-send", TYPED, DRAFT, PAGE_WAIT)?;
    sent(tab, rig)?;
    set_phase(tab, 2)?;
    tab.flush();
    let before = tab.problems.len();
    let (out, _) = next.stop();
    if out.iter().any(|line| line.starts_with("ae web: new link ")) {
        return Err(Failed::new(
            "restart-keeps-tab",
            "the restarted listener minted a fresh link",
        ));
    }
    let revoked = start(true);
    tab.flush();
    audit_gap(&mut tab.problems, before, address);
    let result = tab
        .until("restart-revokes-tab", REVOKED, "", PAGE_WAIT)
        .map(drop);
    super::stage_end(tab, "restart-census", address, result)?;
    drop(revoked);
    println!(
        "web-smoke PASS: restart-keeps-tab, restart-updates-chat, restart-can-send, restart-revokes-tab"
    );
    Ok(())
}

/// One state poll can meet the closed port. Leave every other line for `stage_end`.
fn audit_gap(problems: &mut Vec<String>, before: usize, address: SocketAddr) {
    let refused = format!(
        "console network: Failed to load resource: net::ERR_CONNECTION_REFUSED http://{address}/api/state"
    );
    if let Some(at) = problems[before..].iter().position(|line| line == &refused) {
        problems.remove(before + at);
    }
}

#[test]
fn smokeall203_only_one_state_refusal_per_listener_gap_is_expected() {
    let line = |port, path: &str| {
        format!(
            "console network: Failed to load resource: net::ERR_CONNECTION_REFUSED http://127.0.0.1:{port}/api/{path}"
        )
    };
    let poll = line(8010, "state");
    let other = line(8011, "state");
    let send = line(8010, "send");
    let expected = vec![poll.clone(), other, send, poll.clone()];
    let mut errors = expected.clone();
    errors.push(poll.clone());
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 8010));
    audit_gap(&mut errors, 1, address);
    assert_eq!(errors, expected);
    let before = errors.len();
    errors.push(poll);
    audit_gap(&mut errors, before, address);
    assert_eq!(errors, expected);
}

fn set_phase(tab: &mut Tab, phase: u8) -> Checked {
    tab.holds(
        "restart-setup",
        "window.__restartReceipt.phase = Number(want); return {ok: true, saw: true};",
        &phase.to_string(),
    )
}

fn append_witness(rig: &super::Rig) {
    let mut memos = std::fs::OpenOptions::new()
        .append(true)
        .open(rig.dir.join("memo.tsv"))
        .unwrap_or_else(|error| panic!("open scratch memo: {error}"));
    writeln!(
        memos,
        "2026-11-22T10:02:00Z\ttui\ttopic-restart-witness\ttitle: {WITNESS} | state: needs | what: Check continuity."
    )
    .unwrap_or_else(|error| panic!("append scratch topic: {error}"));
}
