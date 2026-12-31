//! Slice I in the real browser: a transient topic read keeps the selected
//! topic, its tag chip and the draft; the page asks again on the next poll and
//! clears the note on the next good read. A 404 still leaves, a topic-read 401
//! keeps (D1), the poll banner waits for two failed polls in a row, and a
//! signed-out state 401 still banners at once and halts.
//!
//! The page, the listener and the poll are real. The failures are a fetch
//! fixture installed after the load, the way `web_signedout_browser.rs` wraps
//! `fetch`: it matches `/api/topic/<slug>` by slug and `/api/state`, logs the
//! real status and `ETag` of every pass-through, and records every banner the
//! page ever shows. The page source is never edited and CDP `Fetch` is not used
//! (its `requestPaused` events route into `Tab::plant`).

use std::thread;
use std::time::Duration;

use ae::json::Value;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, SEND_WAIT, Tab, ok, smoke_rig, start_listener,
};

const SLUG: &str = "pi-keeps-topic";
const SPARE: &str = "pi-spare-one";
const GONE: &str = "pi-gone";
const AUTH: &str = "pi-auth";
const BAD: &str = "pi-bad";
const EXTRA: &str = "pi-spare-two";
const DRAFT: &str = "slice I draft";
const AUTH_DRAFT: &str = "slice I auth draft";
const NO_SESSION: &str = "open the newest link from ae web";
const SESSION_KEY: &str = "ae-web-session";
/// The stuck read must end before this check can fail: the plan's deadline is
/// 10 s and `PAGE_WAIT` is 30 s, so a note at 10 s has room.
const HANG_WAIT: Duration = Duration::from_secs(25);
const WINDOW: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};

const SETUP: &str = "pi-setup";
const TRANSIENT_500: &str = "pi-transient-500";
const TRANSIENT_DROP: &str = "pi-transient-drop";
const TRANSIENT_BAD: &str = "pi-transient-bad";
const RECOVER: &str = "pi-recover";
const TRANSIENT_HANG: &str = "pi-transient-hang";
const SEND_TAGGED: &str = "pi-send-tagged";
const GONE_404: &str = "pi-gone-404";
const POLL_BLIP: &str = "pi-poll-blip";
const POLL_TWO: &str = "pi-poll-two";
const TOPIC_401: &str = "pi-topic-401";
const POLL_401: &str = "pi-poll-401";

/// The fetch fixture. Installed after the load; every request the page makes
/// after this point goes through it. `topic` maps a slug to a queue of modes
/// (`500`, `drop`, `bad`, `404`, `401`, `hang`), shifted one per matching
/// request; an empty or absent queue passes through. `state` is
/// `{mode, left}` for `/api/state`; `left` counts down and then passes through.
/// The log keeps the request order and each response's real status and `ETag`.
const FIXTURE: &str = r#"(() => {
  const send = window.fetch.bind(window);
  const pi = window.__pi = {
    topic: {},
    state: null,
    asks: {topic: 0, state: 0},
    faults: {topic: 0, state: 0},
    log: [],
    seen: [],
    chip: null,
  };
  const record = (path, status, etag, fault) => {
    pi.log.push({path, status, etag, fault, at: performance.now()});
  };
  window.fetch = async (input, init) => {
    const target = typeof input === 'string' ? input : input.url;
    const path = new URL(target, location.href).pathname;
    if (path.startsWith('/api/topic/')) {
      const slug = decodeURIComponent(path.slice('/api/topic/'.length));
      pi.asks.topic++;
      const plan = pi.topic[slug];
      if (Array.isArray(plan) && plan.length) {
        const mode = plan.shift();
        pi.faults.topic++;
        if (mode === 'hang') {
          record(path, 0, '', mode);
          const signal = init && init.signal;
          return new Promise((resolve, reject) => {
            if (!signal) {
              return;
            }
            if (signal.aborted) {
              reject(new DOMException('Aborted', 'AbortError'));
              return;
            }
            signal.addEventListener('abort',
              () => reject(new DOMException('Aborted', 'AbortError')), {once: true});
          });
        }
        if (mode === 'drop') {
          record(path, 0, '', mode);
          throw new TypeError('Failed to fetch');
        }
        const status = mode === '500' ? 500 : mode === '404' ? 404 : mode === '401' ? 401 : 200;
        const body = mode === 'bad' ? '{' : mode === '404' ? '{"error":"no such topic"}' : '{"error":"fixture"}';
        record(path, status, '', mode);
        return new Response(body, {status});
      }
      const answer = await send(input, init);
      record(path, answer.status, answer.headers.get('etag') || '', '');
      return answer;
    }
    if (path === '/api/state') {
      pi.asks.state++;
      const fault = pi.state;
      if (fault && fault.left > 0) {
        fault.left--;
        pi.faults.state++;
        if (fault.mode === 'drop') {
          record(path, 0, '', 'drop');
          throw new TypeError('Failed to fetch');
        }
        const status = fault.mode === '401' ? 401 : 500;
        record(path, status, '', fault.mode);
        return new Response('{"error":"fixture"}', {status});
      }
      const answer = await send(input, init);
      record(path, answer.status, answer.headers.get('etag') || '', '');
      return answer;
    }
    return send(input, init);
  };
  let current = new Set();
  const note = () => {
    const now = new Set();
    for (const p of document.querySelectorAll('p.problem')) {
      const text = p.textContent || '';
      now.add(text);
      if (!current.has(text)) {
        const kind = text.startsWith('#') ? 'card' : 'poll';
        pi.seen.push({kind, text, at: performance.now()});
      }
    }
    current = now;
    const chip = document.querySelector('[data-role=tag-chip]');
    if (chip) {
      pi.chip = chip.dataset.slug;
    }
  };
  new MutationObserver(note).observe(document.body,
    {childList: true, subtree: true, characterData: true});
  note();
})()"#;

const SELECTED: &str = "const row = document.querySelector('button[data-role=side-row][data-slug=' + \
     want + '][aria-current=true]'); return {ok: !!row, saw: {slug: row ? row.dataset.slug : null}};";
const CHIP: &str = "const chip = document.querySelector('[data-role=tag-chip][data-slug=' + want + \
     ']'); return {ok: !!chip, saw: {slug: chip ? chip.dataset.slug : null}};";
const CARD: &str = "const card = document.querySelector('[data-panel=topic][data-slug=' + want + \
     ']'); return {ok: !!card, saw: {slug: card ? card.dataset.slug : null}};";
const DRAFT_KEPT: &str = "const box = document.querySelector('.composer textarea'); return {ok: \
     !!box && box.value === want, saw: {value: box ? box.value : null}};";
const NOTE: &str = "const [slug, reason] = JSON.parse(want); const notes = \
     [...document.querySelectorAll('p.problem')].map((p) => p.textContent || '').filter((text) => \
     text.startsWith('#' + slug + ': ')); return {ok: notes.some((text) => \
     text.includes(reason)), saw: {notes}};";
const NO_NOTE: &str = "const notes = [...document.querySelectorAll('p.problem')].map((p) => \
     p.textContent || '').filter((text) => text.startsWith('#' + want + ': ')); return {ok: \
     notes.length === 0, saw: {notes}};";
const NO_POLL: &str = "const banners = [...document.querySelectorAll('p.problem')].map((p) => \
     p.textContent || '').filter((text) => !text.startsWith('#')); return {ok: banners.length === \
     0, saw: {banners}};";
const POLL: &str = "const banners = [...document.querySelectorAll('p.problem')].map((p) => \
     p.textContent || '').filter((text) => !text.startsWith('#')); return {ok: \
     banners.some((text) => text.includes(want)), saw: {banners}};";
const ALL: &str = "const row = document.querySelector('button[data-role=side-all][aria-current=true]'); \
     return {ok: !!row, saw: {all: !!row}};";
const NO_CHIP: &str = "const chip = document.querySelector('[data-role=tag-chip]'); return {ok: \
     !chip, saw: {slug: chip ? chip.dataset.slug : null}};";
const PANEL_ALL: &str = "const panel = document.querySelector('[data-panel=all]'); return {ok: \
     !!panel, saw: {panel: !!panel}};";
const RECEIPT: &str = "const sent = document.querySelector('.composer .receipt.k-sent'); const box = \
     document.querySelector('.composer textarea'); return {ok: !!sent && !!box && box.value === '', \
     saw: {receipt: sent ? sent.textContent : null, value: box ? box.value : null}};";
const SECRET_GONE: &str = "let kept = null; try { kept = sessionStorage.getItem(want); } catch (e) \
     { kept = 'storage throws'; } return {ok: kept === null, saw: {kept}};";
/// The state poll that triggered the `drop` read was a 304, and that poll
/// interval held exactly one topic read.
const RETRY_304: &str = "const log = window.__pi.log; const at = log.findLastIndex((e) => \
     e.path === '/api/topic/' + want && e.fault === 'drop'); if (at < 0) { return {ok: false, \
     saw: {at}}; } let state = -1; for (let i = at - 1; i >= 0; i--) { if (log[i].path === \
     '/api/state') { state = i; break; } } if (state < 0) { return {ok: false, saw: {at, state}}; \
     } let next = log.length; for (let i = state + 1; i < log.length; i++) { if (log[i].path === \
     '/api/state') { next = i; break; } } const topics = log.slice(state + 1, next).filter((e) => \
     e.path.startsWith('/api/topic/')).length; return {ok: log[state].status === 304 && topics === \
     1, saw: {state: log[state], topics}};";
/// After the recovery: no topic read follows a 304 state poll, and at most one
/// follows a 200.
const QUIET: &str = "const [slug, start] = JSON.parse(want); const log = \
     window.__pi.log.slice(start); for (let i = 0; i < log.length; i++) { if (log[i].path !== \
     '/api/state') { continue; } let topics = 0; for (let j = i + 1; j < log.length && log[j].path \
     !== '/api/state'; j++) { if (log[j].path.startsWith('/api/topic/')) { topics++; } } if \
     (log[i].status === 304 && topics !== 0 || topics > 1) { return {ok: false, saw: {i, state: \
     log[i], topics}}; } } return {ok: true, saw: {from: start, seen: log.length}};";
/// The first poll banner comes after the second of `n` failed polls.
const ORDER: &str = "const [start, n] = JSON.parse(want); const seen = \
     window.__pi.seen.slice(start).filter((s) => s.kind === 'poll'); const faults = \
     window.__pi.log.filter((e) => e.path === '/api/state' && e.fault).slice(-n); if \
     (!seen.length || faults.length < n) { return {ok: false, saw: {seen, faults}}; } return {ok: \
     seen[0].at > faults[n - 1].at, saw: {first: seen[0], last: faults[n - 1]}};";
/// The first read of `want` was the malformed body, not a pass-through.
const BAD_FAULT: &str = "const log = window.__pi.log; const first = log.find((e) => e.path === \
     '/api/topic/' + want); return {ok: !!first && first.fault === 'bad', saw: {first}};";

/// The hang read was issued: the fixture logged its fault.
const HANG_FAULT: &str = "return {ok: window.__pi.log.some((e) => e.fault === 'hang'), saw: \
     {hang: window.__pi.log.filter((e) => e.fault === 'hang').length}};";

fn script(tab: &mut Tab, check: &'static str, code: &str) -> Checked {
    tab.eval(code)
        .map(drop)
        .map_err(|why| Failed::new(check, why))
}

fn wait(tab: &mut Tab, check: &'static str, body: &str, want: &str) -> Checked {
    tab.until(check, body, want, PAGE_WAIT).map(drop)
}

fn number(tab: &mut Tab, check: &'static str, expr: &str) -> Result<i64, Failed> {
    match tab.eval(expr) {
        Ok(Value::Num(n)) => Ok(n),
        Ok(other) => Err(Failed::new(
            check,
            format!("{expr} is not a number: {}", other.render()),
        )),
        Err(why) => Err(Failed::new(check, why)),
    }
}

fn at_least(tab: &mut Tab, check: &'static str, expr: &str, n: i64) -> Checked {
    let body = format!("const n = {expr}; return {{ok: n >= {n}, saw: {{n}}}};");
    wait(tab, check, &body, "")
}

fn memo(rig: &Rig, slug: &str, fields: &str) -> Checked {
    let line = format!("2026-11-24T08:00:00Z\ttui\ttopic-{slug}\t{fields}\n");
    ae::store::open(&rig.dir)
        .append_memo(line.as_bytes())
        .map_err(|error| Failed::new(SETUP, format!("publish {slug}: {error}")))
}

fn seed(rig: &Rig) -> Checked {
    for (slug, title, state) in [
        (SLUG, "Slice I keeps the topic", "moving"),
        (GONE, "Gone topic", "moving"),
        (AUTH, "Auth topic", "moving"),
        (BAD, "Bad body topic", "moving"),
    ] {
        memo(rig, slug, &format!("title: {title} | state: {state}"))?;
    }
    Ok(())
}

fn arm_topic(tab: &mut Tab, check: &'static str, slug: &str, plan: &[&str]) -> Checked {
    let plan = Value::Arr(plan.iter().map(|mode| Value::str(*mode)).collect()).render();
    let slug = Value::str(slug).render();
    script(tab, check, &format!("window.__pi.topic[{slug}] = {plan};"))
}

fn arm_state(tab: &mut Tab, check: &'static str, mode: &str, left: i64) -> Checked {
    let mode = Value::str(mode).render();
    script(
        tab,
        check,
        &format!("window.__pi.state = {{mode: {mode}, left: {left}}};"),
    )
}

fn click_row(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    let selector = format!("button[data-role=side-row][data-slug={slug}]");
    tab.click_selector(check, &selector)
}

fn select(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    click_row(tab, check, slug)?;
    wait(tab, check, SELECTED, slug)
}

fn kept(tab: &mut Tab, check: &'static str, slug: &str, draft: &str, reason: &str) -> Checked {
    wait(tab, check, SELECTED, slug)?;
    wait(tab, check, CHIP, slug)?;
    wait(tab, check, DRAFT_KEPT, draft)?;
    let note = Value::Arr(vec![Value::str(slug), Value::str(reason)]).render();
    wait(tab, check, NOTE, &note)?;
    wait(tab, check, NO_POLL, "")
}

fn transient(tab: &mut Tab, rig: &Rig) -> Checked {
    let mut plan = ["drop"; 20];
    plan[0] = "500";
    arm_topic(tab, TRANSIENT_500, SLUG, &plan)?;
    memo(rig, SPARE, "title: Spare one | state: quiet")?;
    at_least(tab, TRANSIENT_500, "window.__pi.faults.topic", 1)?;
    kept(tab, TRANSIENT_500, SLUG, DRAFT, "500")?;
    ok(TRANSIENT_500, WINDOW);

    at_least(tab, TRANSIENT_DROP, "window.__pi.faults.topic", 2)?;
    kept(tab, TRANSIENT_DROP, SLUG, DRAFT, "not reachable")?;
    wait(tab, TRANSIENT_DROP, RETRY_304, SLUG)?;
    ok(TRANSIENT_DROP, WINDOW);

    arm_topic(tab, RECOVER, SLUG, &[])?;
    wait(tab, RECOVER, NO_NOTE, SLUG)?;
    wait(tab, RECOVER, CARD, SLUG)?;
    wait(tab, RECOVER, SELECTED, SLUG)?;
    wait(tab, RECOVER, CHIP, SLUG)?;
    wait(tab, RECOVER, DRAFT_KEPT, DRAFT)?;
    let start = number(tab, RECOVER, "window.__pi.log.length")?;
    let asks = number(tab, RECOVER, "window.__pi.asks.state")?;
    at_least(tab, RECOVER, "window.__pi.asks.state", asks + 2)?;
    let quiet = Value::Arr(vec![Value::str(SLUG), Value::Num(start)]).render();
    wait(tab, RECOVER, QUIET, &quiet)?;
    ok(RECOVER, WINDOW);

    // The malformed body is a fresh topic so no earlier note can stand in for it.
    arm_topic(tab, TRANSIENT_BAD, BAD, &["bad"; 20])?;
    click_row(tab, TRANSIENT_BAD, BAD)?;
    wait(tab, TRANSIENT_BAD, CHIP, BAD)?;
    wait(tab, TRANSIENT_BAD, DRAFT_KEPT, "")?;
    tab.click(TRANSIENT_BAD, "box")?;
    tab.call("Input.insertText", Value::obj([("text", Value::str(BAD))]));
    let faults = number(tab, TRANSIENT_BAD, "window.__pi.faults.topic")?;
    at_least(tab, TRANSIENT_BAD, "window.__pi.faults.topic", faults + 1)?;
    kept(tab, TRANSIENT_BAD, BAD, BAD, "not reachable")?;
    wait(tab, TRANSIENT_BAD, BAD_FAULT, BAD)?;
    ok(TRANSIENT_BAD, WINDOW);
    arm_topic(tab, TRANSIENT_BAD, BAD, &[])?;
    wait(tab, TRANSIENT_BAD, NO_NOTE, BAD)?;
    wait(tab, TRANSIENT_BAD, CARD, BAD)?;
    select(tab, TRANSIENT_HANG, SLUG)?;
    wait(tab, TRANSIENT_HANG, CARD, SLUG)?;
    wait(tab, TRANSIENT_HANG, CHIP, SLUG)?;
    wait(tab, TRANSIENT_HANG, DRAFT_KEPT, DRAFT)?;

    arm_topic(tab, TRANSIENT_HANG, SLUG, &["hang"; 20])?;
    memo(rig, EXTRA, "title: Spare two | state: quiet")?;
    wait(tab, TRANSIENT_HANG, HANG_FAULT, "")?;
    kept_within(tab, TRANSIENT_HANG, SLUG, DRAFT, "not reachable")?;
    ok(TRANSIENT_HANG, WINDOW);
    arm_topic(tab, TRANSIENT_HANG, SLUG, &[])?;
    wait(tab, TRANSIENT_HANG, NO_NOTE, SLUG)?;
    wait(tab, TRANSIENT_HANG, CARD, SLUG)?;
    ok(TRANSIENT_HANG, WINDOW);
    Ok(())
}

/// The stuck read fails on its own deadline; give it `HANG_WAIT`, not `PAGE_WAIT`.
fn kept_within(
    tab: &mut Tab,
    check: &'static str,
    slug: &str,
    draft: &str,
    reason: &str,
) -> Checked {
    wait(tab, check, SELECTED, slug)?;
    wait(tab, check, CHIP, slug)?;
    wait(tab, check, DRAFT_KEPT, draft)?;
    let note = Value::Arr(vec![Value::str(slug), Value::str(reason)]).render();
    tab.until(check, NOTE, &note, HANG_WAIT)?;
    wait(tab, check, NO_POLL, "")
}

fn send_tagged(tab: &mut Tab, rig: &Rig) -> Checked {
    tab.click(SEND_TAGGED, "send")?;
    tab.until(SEND_TAGGED, RECEIPT, "", SEND_WAIT)?;
    let line = format!(" from human:chat: #{SLUG}: {DRAFT}\n");
    let seen = rig.submitted();
    if seen.matches(&line).count() != 1 {
        return Err(Failed::new(
            SEND_TAGGED,
            format!("carried {line:?} not exactly once: {seen:?}"),
        ));
    }
    ok(SEND_TAGGED, WINDOW);
    Ok(())
}

fn gone(tab: &mut Tab) -> Checked {
    arm_topic(tab, GONE_404, GONE, &["404"])?;
    click_row(tab, GONE_404, GONE)?;
    wait(tab, GONE_404, ALL, "")?;
    wait(tab, GONE_404, NO_CHIP, "")?;
    let note = Value::Arr(vec![Value::str(GONE), Value::str("no such topic")]).render();
    wait(tab, GONE_404, NOTE, &note)?;
    wait(tab, GONE_404, PANEL_ALL, "")?;
    ok(GONE_404, WINDOW);
    arm_topic(tab, GONE_404, GONE, &[])?;
    Ok(())
}

fn blip(tab: &mut Tab) -> Checked {
    let start = number(tab, POLL_BLIP, "window.__pi.seen.length")?;
    for faults in [1, 2] {
        let asks = number(tab, POLL_BLIP, "window.__pi.asks.state")?;
        arm_state(tab, POLL_BLIP, "500", 1)?;
        at_least(tab, POLL_BLIP, "window.__pi.faults.state", faults)?;
        at_least(tab, POLL_BLIP, "window.__pi.asks.state", asks + 2)?;
        wait(tab, POLL_BLIP, NO_POLL, "")?;
    }
    let quiet = format!(
        "const seen = window.__pi.seen.slice({start}).filter((s) => s.kind === 'poll'); return \
         {{ok: seen.length === 0, saw: {{seen}}}};"
    );
    wait(tab, POLL_BLIP, &quiet, "")?;
    ok(POLL_BLIP, WINDOW);
    Ok(())
}

fn two_polls(tab: &mut Tab) -> Checked {
    let start = number(tab, POLL_TWO, "window.__pi.seen.length")?;
    let faults = number(tab, POLL_TWO, "window.__pi.faults.state")?;
    let asks = number(tab, POLL_TWO, "window.__pi.asks.state")?;
    arm_state(tab, POLL_TWO, "500", 2)?;
    at_least(tab, POLL_TWO, "window.__pi.faults.state", faults + 2)?;
    wait(tab, POLL_TWO, POLL, "ae web answered 500")?;
    let order = Value::Arr(vec![Value::Num(start), Value::Num(2)]).render();
    wait(tab, POLL_TWO, ORDER, &order)?;
    at_least(tab, POLL_TWO, "window.__pi.asks.state", asks + 3)?;
    wait(tab, POLL_TWO, NO_POLL, "")?;
    ok(POLL_TWO, WINDOW);
    Ok(())
}

fn auth_read(tab: &mut Tab) -> Checked {
    arm_topic(tab, TOPIC_401, AUTH, &["401"; 20])?;
    select(tab, TOPIC_401, AUTH)?;
    wait(tab, TOPIC_401, CHIP, AUTH)?;
    wait(tab, TOPIC_401, DRAFT_KEPT, "")?;
    tab.click(TOPIC_401, "box")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(AUTH_DRAFT))]),
    );
    wait(tab, TOPIC_401, DRAFT_KEPT, AUTH_DRAFT)?;
    let faults = number(tab, TOPIC_401, "window.__pi.faults.topic")?;
    at_least(tab, TOPIC_401, "window.__pi.faults.topic", faults + 1)?;
    wait(tab, TOPIC_401, DRAFT_KEPT, AUTH_DRAFT)?;
    let note = Value::Arr(vec![Value::str(AUTH), Value::str("401")]).render();
    wait(tab, TOPIC_401, NOTE, &note)?;
    wait(tab, TOPIC_401, NO_POLL, "")?;
    ok(TOPIC_401, WINDOW);
    arm_topic(tab, TOPIC_401, AUTH, &[])?;
    wait(tab, TOPIC_401, NO_NOTE, AUTH)?;
    wait(tab, TOPIC_401, CARD, AUTH)?;
    wait(tab, TOPIC_401, DRAFT_KEPT, AUTH_DRAFT)?;
    ok(TOPIC_401, WINDOW);
    Ok(())
}

fn poll_401(tab: &mut Tab) -> Checked {
    let faults = number(tab, POLL_401, "window.__pi.faults.state")?;
    arm_state(tab, POLL_401, "401", 1)?;
    at_least(tab, POLL_401, "window.__pi.faults.state", faults + 1)?;
    let asks = number(tab, POLL_401, "window.__pi.asks.state")?;
    wait(tab, POLL_401, POLL, NO_SESSION)?;
    thread::sleep(Duration::from_secs(4));
    let later = number(tab, POLL_401, "window.__pi.asks.state")?;
    if later != asks {
        return Err(Failed::new(
            POLL_401,
            format!("the halted page asked again: {asks} -> {later}"),
        ));
    }
    wait(tab, POLL_401, SECRET_GONE, SESSION_KEY)?;
    ok(POLL_401, WINDOW);
    Ok(())
}

fn run(tab: &mut Tab, link: &str, rig: &Rig) -> Checked {
    tab.view(WINDOW);
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call("Page.navigate", Value::obj([("url", Value::str(link))]));
    if let Some(error) = loaded.get_str("errorText") {
        return Err(Failed::new(SETUP, format!("the load failed: {error}")));
    }
    wait(tab, SETUP, READY, "")?;
    script(tab, SETUP, FIXTURE)?;
    select(tab, SETUP, SLUG)?;
    wait(tab, SETUP, CARD, SLUG)?;
    tab.click(SETUP, "box")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(DRAFT))]),
    );
    wait(tab, SETUP, DRAFT_KEPT, DRAFT)?;
    ok(SETUP, WINDOW);
    transient(tab, rig)?;
    send_tagged(tab, rig)?;
    gone(tab)?;
    blip(tab)?;
    two_polls(tab)?;
    auth_read(tab)?;
    poll_401(tab)?;
    Ok(())
}

pub(super) fn check_pi(tab: &mut Tab) -> Checked {
    let rig = smoke_rig();
    seed(&rig)?;
    let listener = start_listener(&rig.scratch);
    let result = run(tab, &listener.link(), &rig);
    let result = super::stage_end(tab, "pi-census", listener.addr(), result);
    listener.shutdown();
    result
}
