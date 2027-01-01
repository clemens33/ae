//! The sessions of a topic card in the real browser, at phone width: the lines
//! and their words, a long name, no way to act on them, a held topic answer,
//! and an answer of ae web that stops coming.

use ae::json::Value;
use ae::time::Timestamp;

use super::super::web_fleet_spec::topiclive_spec::{activity, asks, id, listener, stopped, worker};
use super::{Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, VIEW, ok, smoke_rig, stage_end};

const WIDE: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const PHONE: Cell = Cell {
    width: 390,
    height: 844,
    dark: true,
};
const SETUP: &str = "topiclive-fixture";
const LINES: &str = "card-tells-each-session-in-one-line";
const PLAIN: &str = "a-session-line-offers-no-action";
const FIT: &str = "session-lines-fit-a-phone";
const ROW: &str = "button[data-role=side-row][data-slug=live]";

/// The page's own requests, with an answer of ae web that the stage chooses:
/// `old` repeats the first topic document, `down` fails the state poll, `hung`
/// gives it no end, not even at the page's own deadline, until the stage lets
/// it go, and `out` ends the session.
const WIRE: &str = r"
(() => {
  const real = window.fetch.bind(window);
  window.__aeMode = '';
  window.fetch = async (path, init) => {
    const to = String(path);
    if (to.startsWith('/api/topic/')) {
      if (window.__aeMode === 'old' && window.__aeTopic) {
        return new Response(window.__aeTopic, {status: 200, headers: {ETag: '\x22old\x22'}});
      }
      let answer = await real(path, init);
      if (answer.status === 200 && !window.__aeTopic) {
        window.__aeTopic = await answer.clone().text();
      }
      return answer;
    }
    if (to === '/api/state') {
      if (window.__aeMode === 'down') { throw new TypeError('no answer'); }
      if (window.__aeMode === 'hung') { await new Promise(free => { window.__aeFree = free; }); }
      if (window.__aeMode === 'out') { return new Response('', {status: 401}); }
    }
    return real(path, init);
  };
})()
";

const BOX: &str = r"
const card = document.querySelector('[data-panel=topic][data-slug=live]');
const box = card?.querySelector('[data-role=topic-sessions]');
const lines = [...(box?.querySelectorAll('[data-role=topic-session]') || [])];
const part = (line, role) => line.querySelector('[data-role=session-' + role + ']');
const leaf = line => [...line.querySelectorAll('*')]
  .find(node => !node.childElementCount && node.textContent === line.dataset.session);
";

/// `want` is `[[name, word or null, ages or null]…], more]`: an age is right
/// when it is one of `ages`, as minutes may pass before the page draws it.
const SAYS: &str = r"
const [expected, more] = JSON.parse(want);
const saw = {lines: lines.map(line => [line.dataset.session, part(line, 'state')?.innerText.trim() ?? null,
    part(line, 'state')?.dataset.state ?? null, part(line, 'age')?.innerText.trim() ?? null, !!leaf(line)]),
  more: box?.querySelector('[data-role=sessions-more]')?.innerText.trim() ?? null};
return {ok: !!box && saw.more === more && saw.lines.length === expected.length &&
  expected.every(([name, word, ages], at) => {
    const [shown, text, state, age, whole] = saw.lines[at];
    return shown === name && whole && text === word && state === word &&
      (ages === null ? age === null : ages.includes(age));
  }), saw};
";

/// The names stay and every word and age is gone.
const SILENT: &str = r"
const saw = {names: lines.length, told: document.querySelectorAll('[data-role=session-state], [data-role=session-age]').length};
return {ok: saw.told === 0 && (want === 'out' || saw.names === Number(want)), saw};
";

/// Nothing in the lines can be pressed, opened or focused.
const INERT: &str = r"
const acts = box ? [...box.querySelectorAll('a, button, input, [role=button], [role=link], [tabindex], [href]')]
  .map(node => node.outerHTML) : null;
return {ok: !!box && acts.length === 0 && !box.closest('a, button'), saw: acts};
";

/// Each session is one line inside the page. Only a name is cut, and only the
/// one too long for the phone. A person's turn alone has a colour of its own.
const ONE_LINE: &str = r"
const rows = lines.map(line => {
  const [name, state, age] = [leaf(line), part(line, 'state'), part(line, 'age')];
  const at = node => node?.getBoundingClientRect();
  return {session: line.dataset.session.slice(0, 12), height: at(line).height, top: at(line).top, left: at(line).left,
    right: Math.max(...[name, state, age].filter(Boolean).map(node => at(node).right)),
    apart: (!state || at(name).right <= at(state).left + 0.5) && (!age || at(state).right <= at(age).left + 0.5),
    cut: name.scrollWidth > name.clientWidth && getComputedStyle(name).textOverflow === 'ellipsis',
    word: state?.innerText.trim(), color: state && getComputedStyle(state).color};
});
const page = document.documentElement.scrollWidth;
const color = word => rows.find(row => row.word === word)?.color;
const others = ['works', 'waits', 'stopped'].map(color);
const saw = {page, inner: innerWidth, rows};
return {ok: innerWidth === 390 && page <= innerWidth && rows.length === 5 &&
  rows.every((row, at) => row.left >= 0 && row.right <= innerWidth && row.apart && row.cut === (at === 0) &&
    row.height > 0 && Math.abs(row.height - rows[1].height) <= 1 && (at === 0 || row.top > rows[at - 1].top)) &&
  others.every(each => !!each && each === others[0]) && !!color('needs you') && color('needs you') !== others[0], saw};
";

/// The card's own list shows the newest checkpoint, as its session lines do.
const ITEMS: &str = r"
const items = [...(card?.querySelectorAll('[data-role=topic-running] li') || [])].map(item => item.innerText.trim());
return {ok: JSON.stringify(items) === want, saw: items};
";

fn check(tab: &mut Tab, name: &'static str, script: &str, want: &str) -> Checked {
    tab.until(name, &format!("{BOX}{script}"), want, PAGE_WAIT)
        .map(drop)
}

fn wire(tab: &mut Tab, script: &str) -> Checked {
    tab.eval(script)
        .map(drop)
        .map_err(|error| Failed::new(SETUP, error))
}

fn checkpoint(rig: &Rig, text: &str) -> Checked {
    let at = Timestamp::now();
    ae::store::open(&rig.dir)
        .append_memo(format!("{at}\ttui\ttopic-live\t{text}\n").as_bytes())
        .map_err(|error| Failed::new(SETUP, format!("write the checkpoint: {error}")))
}

/// A line of the expectation: the name, its word and the ages it may show.
fn line(name: &str, told: Option<(&str, &[&str])>) -> Value {
    let (word, ages) = told.map_or((Value::Null, Value::Null), |(word, ages)| {
        let ages = ages.iter().map(|age| Value::str(*age)).collect();
        (Value::str(word), Value::Arr(ages))
    });
    Value::Arr(vec![Value::str(name), word, ages])
}

fn seed(rig: &Rig, long: &str) -> Checked {
    let now = Timestamp::now().epoch();
    worker(rig, long, 90, "working");
    activity(rig, long, now - 12 * 60);
    worker(rig, "asks", 91, "waiting-user");
    asks(rig, "asks", 91, ("main", "lead"), now - 3 * 60);
    // A clock that ran ahead: an activity in the future is no age.
    worker(rig, "waits", 92, "waiting-agent");
    activity(rig, "waits", now + 86_400);
    stopped(rig, "old-job", 93);
    activity(rig, "old-job", now - 2 * 86_400);
    worker(rig, "later", 94, "working");
    activity(rig, "later", now - 3_600);
    let ids: Vec<String> = [(long, 90), ("asks", 91), ("waits", 92), ("old-job", 93)]
        .iter()
        .map(|(name, index)| format!("{name}={}", id(*index)))
        .collect();
    checkpoint(
        rig,
        &format!(
            "title: Live | state: moving | running: a ({long}); b (asks); c (waits); d (old-job); \
             e (host/remote); f (later); g (gone) | running-ids: v1 {}",
            ids.join(";")
        ),
    )
}

fn stage(tab: &mut Tab, rig: &Rig, long: &str) -> Checked {
    tab.until(SETUP, READY, "", PAGE_WAIT)?;
    wire(tab, WIRE)?;
    tab.click_selector(SETUP, ROW)?;
    tab.view(PHONE);
    tab.click_selector(SETUP, "[data-role=view-panel]")?;
    tab.until(SETUP, VIEW, "view-panel", PAGE_WAIT)?;
    let first = Value::Arr(vec![
        Value::Arr(vec![
            line(long, Some(("works", &["12m", "13m", "14m"]))),
            line("asks", Some(("needs you", &["3m", "4m", "5m"]))),
            line("waits", Some(("waits", &["—"]))),
            line("old-job", Some(("stopped", &["2d"]))),
            line("host/remote", None),
        ]),
        Value::str("+2 more"),
    ])
    .render();
    check(tab, LINES, SAYS, &first)?;
    ok(LINES, PHONE);
    check(tab, PLAIN, INERT, "")?;
    ok(PLAIN, PHONE);
    check(tab, FIT, ONE_LINE, "")?;
    ok(FIT, PHONE);

    for (mode, name) in [
        ("down", "a-lost-answer-tells-no-state"),
        ("hung", "an-answer-that-never-ends-tells-no-state"),
    ] {
        wire(tab, &format!("window.__aeMode = '{mode}'"))?;
        check(tab, name, SILENT, "5")?;
        wire(tab, "window.__aeMode = ''; window.__aeFree?.()")?;
        check(tab, name, SAYS, &first)?;
        ok(name, PHONE);
    }

    // The topic document stays the first one; the new checkpoint is in the
    // state answer alone, and the card shows it whole.
    let held = "a-held-topic-answer-lends-no-state";
    check(
        tab,
        held,
        "const kept = window.__aeTopic || ''; return {ok: kept.includes('host/remote'), saw: kept.slice(0, 400)};",
        "",
    )?;
    wire(tab, "window.__aeMode = 'old'")?;
    checkpoint(
        rig,
        &format!("running: sign (later) | running-ids: v1 later={}", id(94)),
    )?;
    let next = Value::Arr(vec![
        Value::Arr(vec![line("later", Some(("works", &["1h"])))]),
        Value::Null,
    ]);
    check(tab, held, SAYS, &next.render())?;
    check(tab, held, ITEMS, r#"["sign (later)"]"#)?;
    ok(held, PHONE);

    let out = "a-signed-out-page-tells-no-state";
    wire(tab, "window.__aeMode = 'out'")?;
    check(tab, out, SILENT, "out")?;
    ok(out, PHONE);
    Ok(())
}

pub(super) fn check_topiclive(tab: &mut Tab) -> Checked {
    let rig = smoke_rig();
    let long = format!("long-{}", "n".repeat(123));
    seed(&rig, &long)?;
    let (_child, port, link) = listener(&rig);
    tab.view(WIDE);
    let loaded = tab.call("Page.navigate", Value::obj([("url", Value::str(link))]));
    let result = match loaded.get_str("errorText") {
        Some(error) => Err(Failed::new(SETUP, error)),
        None => stage(tab, &rig, &long),
    };
    let address = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    stage_end(tab, "topiclive-census", address, result)
}
