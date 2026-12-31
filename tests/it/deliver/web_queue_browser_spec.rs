//! A real browser keeps the waiting text when its listener is replaced.

use std::fs;

use ae::json::Value;

use crate::web_run::{free_port, web_sessions_spec::Listener};

use super::super::web_send_spec::framed_role_rig;
use super::{Browser, Cell, Checked, Failed, PAGE_WAIT, TYPED, Tab, chrome_path, gated};

const BUSY: &str = include_str!("../../fixtures/harness-state/claude-busy-167x40.txt");
const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
const TEXT: &str = "the waiting draft <b data-inert>survives</b> restart 🧭";
const CHECK: &str = "web-queue-restart";

const WATCH: &str = r"
window.__queueWitness = { nonces: 0, bodies: [] };
const send = window.fetch.bind(window);
window.fetch = async (input, options) => {
  const path = new URL(typeof input === 'string' ? input : input.url, location.href).pathname;
  if (path === '/api/nonce') window.__queueWitness.nonces++;
  if (path === '/api/send') {
    const w = window.__queueWitness;
    w.bodies.push(options.body);
    if (w.bodies.length === 1) {
      w.start = performance.now();
      await send(input, options);
      return new Promise((_, no) => options.signal.addEventListener('abort', () => no(options.signal.reason)));
    }
    if (w.bodies.length === 2) w.elapsed = performance.now() - w.start;
    if (w.bodies.length === 3) {
      w.headers = performance.now();
      // The reply line arrived, but the body never does. Check the same id again.
      return new Response(new ReadableStream({
        start(stream) {
          options.signal.addEventListener('abort', () => stream.error(options.signal.reason));
        }
      }), {status: 200});
    }
    if (w.bodies.length === 4) {
      w.bodyWait = performance.now() - w.headers;
      w.early = document.body.innerText.includes('no receipt yet');
    }
  }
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
        open(&mut tab, &first)?;
        hung_poll(&mut tab)?;
        tab.click(CHECK, "box")?;
        tab.call("Input.insertText", Value::obj([("text", Value::str(TEXT))]));
        tab.until(CHECK, TYPED, TEXT, PAGE_WAIT)?;
        reload(&mut tab, TEXT)?;
        send_while_busy(&mut tab)?;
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
        reload(&mut tab, "")?;
        kept(&mut tab)?;
        tab.click_selector(CHECK, "[data-role=kept-line] [data-action=clear]")?;
        tab.until(CHECK, EMPTY, "", PAGE_WAIT)?;
        reload(&mut tab, "")?;
        tab.holds(CHECK, EMPTY, "")?;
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

fn open(tab: &mut Tab, first: &Listener) -> Checked {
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
    Ok(())
}

fn send_while_busy(tab: &mut Tab) -> Checked {
    tab.eval(WATCH).map_err(|why| Failed::new(CHECK, why))?;
    tab.click(CHECK, "send")?;
    tab.until(
        CHECK,
        "const saw = {text: box()?.value, queued: document.body.innerText.includes('queued (0 ahead, waiting: busy)')}; \
         const w = window.__queueWitness;
         return {ok: saw.text === want && saw.queued && w.nonces === 1 &&
         w.bodies.length >= 4 && !w.early && new Set(w.bodies).size === 1 &&
         w.elapsed <= 10000 && w.bodyWait <= 10000, saw};",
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

const EMPTY: &str = "const saw = box()?.value; return {ok: saw === '' && \
    !document.querySelector('[data-role=kept-line]'), saw};";

fn hung_poll(tab: &mut Tab) -> Checked {
    let hold = r"
    const real = window.fetch.bind(window);
    window.fetch = (url, opts) => {
      if (url !== '/api/state' || window.resumePoll) return real(url, opts);
      window.frozenAt ??= performance.now();
      return new Promise((_, no) => opts?.signal?.addEventListener('abort', () => no(opts.signal.reason)));
    };
    document.dispatchEvent(new Event('visibilitychange'));";
    tab.eval(hold).map_err(|why| Failed::new(CHECK, why))?;
    let late = r"const saw = document.body.innerText;
        return {ok: performance.now() - window.frozenAt <= 10000 &&
        /no answer from ae since \d\d:\d\d/.test(saw), saw};";
    tab.until(CHECK, late, "", std::time::Duration::from_secs(12))?;
    tab.eval("window.resumePoll = true")
        .map_err(|why| Failed::new(CHECK, why))?;
    let resumed = "const saw = document.body.innerText; return {ok: !saw.includes('no answer from ae'), saw};";
    tab.until(CHECK, resumed, "", PAGE_WAIT)?;
    Ok(())
}

fn reload(tab: &mut Tab, draft: &str) -> Checked {
    tab.eval("window.staleQueue = true")
        .map_err(|why| Failed::new(CHECK, why))?;
    drop(tab.call("Page.reload", Value::Obj(Vec::new())));
    tab.until(
        CHECK,
        "const saw = box()?.value; return {ok: !window.staleQueue && saw === want && \
         box().placeholder.startsWith('Message ') && !JSON.stringify(localStorage).includes('survives'), saw};",
        draft,
        PAGE_WAIT,
    )?;
    Ok(())
}

fn kept(tab: &mut Tab) -> Checked {
    tab.until(
        CHECK,
        r"const rows = [...document.querySelectorAll('[data-role=kept-line]')];
        const saw = rows.map(r => r.innerText);
        return {ok: saw.length === 1 && saw[0].includes(want) && saw[0].includes('queued, never sent') &&
          /\b\d\d:\d\d\b/.test(saw[0]) && !document.querySelector('[data-inert]') &&
          !!rows[0].querySelector('[data-action=clear]:enabled'), saw};",
        TEXT,
        PAGE_WAIT,
    )?;
    Ok(())
}
