//! A real browser keeps the waiting text when its listener is replaced.

use std::fs;

use ae::json::Value;

use crate::web_run::{free_port, web_sessions_spec::Listener};

use super::super::web_send_spec::framed_role_rig;
use super::{Browser, Cell, Checked, Failed, PAGE_WAIT, TYPED, Tab, chrome_path, gated};

const BUSY: &str = include_str!("../../fixtures/harness-state/claude-busy-167x40.txt");
const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
const TEXT: &str = "the waiting browser draft survives restart";
const CHECK: &str = "web-queue-restart";

const WATCH: &str = r"
window.__queueWitness = { nonces: 0, bodies: [] };
const send = window.fetch.bind(window);
window.fetch = (input, options) => {
  const path = new URL(typeof input === 'string' ? input : input.url, location.href).pathname;
  if (path === '/api/nonce') window.__queueWitness.nonces++;
  if (path === '/api/send') window.__queueWitness.bodies.push(options.body);
  return send(input, options);
};
";

#[test]
#[ignore = "needs an explicit scratch Chrome and AE_WEB_SMOKE=1"]
fn live_web_queue_restart_keeps_the_waiting_text() {
    if !gated() {
        return;
    }
    let rig = framed_role_rig("wqbrowser", BUSY);
    let port = free_port();
    let start = || Listener::start(&rig.scratch, port, Some(&rig.sock), false);
    let first = start();
    let mut browser = Browser::start(&chrome_path(), &rig.scratch);
    let mut tab = browser.tab();
    tab.prepare(false);
    tab.view(Cell {
        width: 1440,
        height: 900,
        dark: true,
    });
    let result = (|| {
        send_while_busy(&mut tab, &first)?;
        assert!(rig.wire().is_empty());
        drop(first.stop());
        tab.until(
            CHECK,
            "const saw = {text: box()?.value, again: document.querySelector('.composer button.send')?.textContent}; \
             return {ok: saw.text === want && saw.again?.includes('Check again'), saw};",
            TEXT,
            PAGE_WAIT,
        )?;
        fs::write(rig.scratch.join("control"), IDLE)
            .unwrap_or_else(|error| panic!("draw idle after stopping the listener: {error}"));
        rig.frame_barrier();
        let next = start();
        check_expired(&mut tab)?;
        assert!(
            rig.wire().is_empty(),
            "the restarted worker pasted the old draft"
        );
        drop(next.stop());
        Ok::<(), Failed>(())
    })();
    tab.close();
    browser.wait();
    if let Err(failure) = result {
        panic!("{}: {}", failure.check, failure.detail);
    }
}

fn send_while_busy(tab: &mut Tab, first: &Listener) -> Checked {
    tab.try_call(
        "Page.navigate",
        Value::obj([("url", Value::str(first.link()))]),
    )
    .map_err(|why| Failed::new(CHECK, why))?;
    tab.until(
        CHECK,
        "const saw = box()?.placeholder; return {ok: saw?.startsWith('Message '), saw};",
        "",
        PAGE_WAIT,
    )?;
    tab.eval(WATCH).map_err(|why| Failed::new(CHECK, why))?;
    tab.click(CHECK, "box")?;
    tab.call("Input.insertText", Value::obj([("text", Value::str(TEXT))]));
    tab.until(CHECK, TYPED, TEXT, PAGE_WAIT)?;
    tab.click(CHECK, "send")?;
    tab.until(
        CHECK,
        "const saw = {text: box()?.value, queued: document.body.innerText.includes('queued (0 ahead, waiting: busy)')}; \
         return {ok: saw.text === want && saw.queued, saw};",
        TEXT,
        PAGE_WAIT,
    )?;
    Ok(())
}

fn check_expired(tab: &mut Tab) -> Checked {
    tab.click(CHECK, "send")?;
    tab.until(
        CHECK,
        "const saw = {text: box()?.value, editable: !box()?.readOnly, \
          expired: document.body.innerText.includes('expired draft id: send it as a new message'), \
          nonces: window.__queueWitness.nonces, posts: window.__queueWitness.bodies.length, \
          bodies: new Set(window.__queueWitness.bodies).size}; \
         return {ok: saw.text === want && saw.editable && saw.expired && saw.nonces === 1 && \
          saw.posts >= 2 && saw.bodies === 1, saw};",
        TEXT,
        PAGE_WAIT,
    )?;
    Ok(())
}
