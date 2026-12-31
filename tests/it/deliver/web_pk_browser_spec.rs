//! Slice K in the real browser: one failure shows one row. While the poll
//! banner shows, a transient card note does not, and it does not come back by
//! itself when the banner goes; a card-only failure shows its note alone; the
//! 404 note keeps its row. A 401 between two failed polls breaks their run. In
//! the drop state the tag chip keeps a visible fill and a 3:1 edge, in both
//! themes. The docs test pins the reread rule and the bar sentence.
//!
//! The page, the listener and the poll are real. The failures are a fetch
//! fixture installed after the load, the way `web_pi_browser_spec.rs` does it:
//! it matches `/api/topic/<slug>` by slug and `/api/state`, logs every request,
//! and a `MutationObserver` records every `p.problem` the page ever shows and
//! every moment a poll banner and a transient card note are in the page
//! together. The page source is never edited and CDP `Fetch` is not used.

use std::path::Path;
use std::thread;
use std::time::Duration;

use ae::json::Value;

use super::{Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, ok, smoke_rig, start_listener};

const SLUG: &str = "pk-keeps-row";
const OTHER: &str = "pk-other";
const GONE: &str = "pk-gone";
const AUTH: &str = "pk-auth";
const DRAFT: &str = "slice K draft";
const NOT_REACHABLE: &str = "ae web is not reachable";
const NO_SESSION: &str = "open the newest link from ae web";
const SESSION_KEY: &str = "ae-web-session";
/// Enough failed polls that a banner cannot clear before a case disarms it.
const LONG: usize = 60;
/// The dragged file: only its type matters, as the drag is never dropped on
/// the composer.
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const WINDOW: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const DROP_CELLS: [Cell; 2] = [
    Cell {
        width: 1588,
        height: 671,
        dark: false,
    },
    Cell {
        width: 1588,
        height: 671,
        dark: true,
    },
];

const SETUP: &str = "pk-setup";
const DOUBLE: &str = "pk-double-one-row";
const BANNER_FIRST: &str = "pk-banner-first";
const KEEPS_ROW: &str = "pk-404-keeps-row";
const STALE: &str = "pk-stale-401-row";
const DROP_CHIP: &str = "pk-drop-chip";
const AUTH_ROW: &str = "pk-auth-one-row";

/// The docs paragraph on polls and card reads, folded to single spaces.
const REREAD: [&str; 5] = [
    "One failed poll shows nothing; the second in a row shows why at the top of the page.",
    "A poll that ae web answers with a `401` breaks the run of failed polls, and a `401` for this \
     tab's session shows the no-session line at once.",
    "A card read that fails or has no answer in 10 s keeps the topic, its tag and the draft, and \
     says why there until a good read; while a poll's line shows, that note does not show, and it \
     does not come back by itself when the line goes.",
    "After a failed card read, each good poll, even a `304`, reads the card again.",
    "Only a `404` shows All; its note says that the topic is gone and shows also while a poll's \
     line shows.",
];
const REREAD_BASE: &str =
    "each good poll, even a `304`, reads the card again, and only a `404` shows All";
/// The reread claim; each use carries the failed-read qualifier. "The page
/// reads the card again before each send" (the walk) is another claim.
const REREAD_ANY: &str = "good poll, even a `304`, reads the card again";
/// What stands right before each use of `REREAD_ANY`.
const REREAD_LEAD: &str = "After a failed card read, each ";
const BAR_NOW: &str = "The chip, the draft, **Attach image** and **Send** sit in one bar.";
const BAR_BASE: &str = "The chip, the draft and **Send** sit in one bar.";

/// The fetch fixture. `topic` maps a slug to one persistent mode (`drop`,
/// `404`, `401`, `500`); an absent slug passes through. `state` is a queue of
/// modes (`drop`, `500`, `401`, `stale401`), one per `/api/state` request; an
/// empty queue passes through. `stale401` puts a bogus session in storage and
/// answers 401, so the page takes its stale-secret arm; the next API request
/// puts the real session back first. A pass-through that still carries the
/// bogus value is counted (`bogusSeen`) and sent with the real one, so the
/// listener never sees the bogus value. The log keeps every
/// request in order with its real status, its fault and the stored session
/// after it (`real`, `bogus` or `set`). `both` records every moment the page
/// holds a poll banner and a transient card note together.
const FIXTURE: &str = r#"(() => {
  const send = window.fetch.bind(window);
  const KEY = 'ae-web-session';
  const pk = window.__pk = {
    topic: {},
    state: [],
    asks: {topic: 0, state: 0},
    faults: {topic: 0, state: 0},
    log: [],
    seen: [],
    both: [],
    stale: null,
    restore: false,
    bogusSeen: 0,
  };
  const stored = () => {
    try { return sessionStorage.getItem(KEY) || ''; } catch (_) { return ''; }
  };
  const kept = () => {
    const value = stored();
    if (pk.stale && value === pk.stale.real) { return 'real'; }
    if (pk.stale && value === pk.stale.bogus) { return 'bogus'; }
    return value ? 'set' : 'none';
  };
  const record = (path, status, etag, fault) => {
    pk.log.push({path, status, etag, fault, kept: kept(), at: performance.now()});
  };
  const refuse = (path, status, fault) => {
    record(path, status, '', fault);
    return new Response('{"error":"fixture"}', {status, headers: {'Content-Type': 'application/json'}});
  };
  const pass = async (path, input, init) => {
    let options = init;
    const auth = options && options.headers ? options.headers.Authorization : '';
    if (pk.stale && auth === 'Bearer ' + pk.stale.bogus) {
      pk.bogusSeen++;
      options = Object.assign({}, options, {
        headers: Object.assign({}, options.headers, {Authorization: 'Bearer ' + pk.stale.real}),
      });
    }
    const answer = await send(input, options);
    record(path, answer.status, answer.headers.get('etag') || '', '');
    return answer;
  };
  window.fetch = async (input, init) => {
    const target = typeof input === 'string' ? input : input.url;
    const path = new URL(target, location.href).pathname;
    if (pk.restore && path.startsWith('/api/')) {
      pk.restore = false;
      try { sessionStorage.setItem(KEY, pk.stale.real); } catch (_) { /* no storage */ }
    }
    if (path.startsWith('/api/topic/')) {
      const slug = decodeURIComponent(path.slice('/api/topic/'.length));
      pk.asks.topic++;
      const mode = pk.topic[slug];
      if (!mode) {
        return pass(path, input, init);
      }
      pk.faults.topic++;
      if (mode === 'drop') {
        record(path, 0, '', mode);
        throw new TypeError('Failed to fetch');
      }
      return refuse(path, Number(mode), mode);
    }
    if (path === '/api/state') {
      pk.asks.state++;
      const mode = pk.state.length ? pk.state.shift() : '';
      if (!mode) {
        return pass(path, input, init);
      }
      pk.faults.state++;
      if (mode === 'drop') {
        record(path, 0, '', mode);
        throw new TypeError('Failed to fetch');
      }
      if (mode === 'stale401') {
        pk.stale = {real: stored(), bogus: 'pk-stale-' + pk.asks.state};
        try { sessionStorage.setItem(KEY, pk.stale.bogus); } catch (_) { /* no storage */ }
        pk.restore = true;
        return refuse(path, 401, mode);
      }
      return refuse(path, Number(mode), mode);
    }
    return send(input, init);
  };
  const transient = (text) => /^#[a-z0-9][a-z0-9-]*: /.test(text) && !text.endsWith('no such topic');
  let current = new Set();
  const note = () => {
    const texts = [...document.querySelectorAll('p.problem')].map((p) => p.textContent || '');
    const now = new Set(texts);
    for (const text of texts) {
      if (!current.has(text)) {
        pk.seen.push({kind: text.startsWith('#') ? 'card' : 'poll', text, at: performance.now()});
      }
    }
    current = now;
    if (texts.some((text) => !text.startsWith('#')) && texts.some(transient)) {
      pk.both.push({texts, at: performance.now()});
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
const PROBLEMS: &str = "const texts = [...document.querySelectorAll('p.problem')].map((p) => \
     p.textContent || '');";
/// The card note for a slug is there and holds the reason.
const NOTE: &str = "const [slug, reason] = JSON.parse(want); const notes = texts.filter((text) => \
     text.startsWith('#' + slug + ': ')); return {ok: notes.some((text) => text.includes(reason)), \
     saw: {texts}};";
/// No card note for the slug.
const NO_NOTE: &str = "const notes = texts.filter((text) => text.startsWith('#' + want + ': ')); \
     return {ok: notes.length === 0, saw: {texts}};";
/// No poll banner.
const NO_POLL: &str = "return {ok: !texts.some((text) => !text.startsWith('#')), saw: {texts}};";
/// No `p.problem` at all.
const NO_PROBLEM: &str = "return {ok: texts.length === 0, saw: {texts}};";
/// Exactly one `p.problem`: the poll banner, holding `want`.
const ONLY_BANNER: &str = "return {ok: texts.length === 1 && !texts[0].startsWith('#') && \
     texts[0].includes(want), saw: {texts}};";
/// Exactly one `p.problem`: the card note for the slug, holding the reason.
const ONLY_NOTE: &str = "const [slug, reason] = JSON.parse(want); return {ok: texts.length === 1 && \
     texts[0].startsWith('#' + slug + ': ') && texts[0].includes(reason), saw: {texts}};";
/// Exactly two `p.problem`: the 404 note `want` and one poll banner.
const TWO_ROWS: &str = "const notes = texts.filter((text) => text.startsWith('#')); const banners = \
     texts.filter((text) => !text.startsWith('#')); return {ok: texts.length === 2 && \
     notes.length === 1 && notes[0] === want && banners.length === 1, saw: {texts}};";
/// The poll banner holding `want` is there (with any card note).
const BANNER: &str = "return {ok: texts.some((text) => !text.startsWith('#') && \
     text.includes(want)), saw: {texts}};";
const ALL: &str = "const row = document.querySelector('button[data-role=side-all][aria-current=true]'); \
     return {ok: !!row, saw: {all: !!row}};";
const NO_CHIP: &str = "const chip = document.querySelector('[data-role=tag-chip]'); return {ok: \
     !chip, saw: {slug: chip ? chip.dataset.slug : null}};";
const PANEL_ALL: &str = "const panel = document.querySelector('[data-panel=all]'); return {ok: \
     !!panel, saw: {panel: !!panel}};";
const SECRET: &str = "let kept = null; try { kept = sessionStorage.getItem('ae-web-session'); } \
     catch (e) { kept = 'storage throws'; } return {ok: kept === want, saw: {same: kept === want, \
     set: !!kept}};";
const SECRET_GONE: &str = "let kept = null; try { kept = sessionStorage.getItem(want); } catch (e) \
     { kept = 'storage throws'; } return {ok: kept === null, saw: {kept}};";
/// The observer saw no poll banner beside a transient card note since `want`.
const NO_BOTH: &str = "const both = window.__pk.both.slice(Number(want)); return {ok: both.length \
     === 0, saw: {both}};";
/// Since `start` the slug's note appeared while no poll banner had.
const NOTE_ALONE: &str = "const [slug, start] = JSON.parse(want); const seen = \
     window.__pk.seen.slice(start); const at = seen.findIndex((s) => s.kind === 'card' && \
     s.text.startsWith('#' + slug + ': ')); return {ok: at >= 0 && !seen.slice(0, at).some((s) => \
     s.kind === 'poll'), saw: {seen}};";
/// Since `start` a poll banner appeared, and no note for the slug after it.
const NO_RETURN: &str = "const [slug, start] = JSON.parse(want); const seen = \
     window.__pk.seen.slice(start); const first = seen.findIndex((s) => s.kind === 'poll'); \
     return {ok: first >= 0 && !seen.slice(first).some((s) => s.text.startsWith('#' + slug + \
     ': ')), saw: {seen}};";
/// Since log entry `start`: a good poll (`poll`: `304`, or `good` for 200 or
/// 304), then a read of the slug with the outcome `read` (`good`: 200 or 304
/// passed through; else that fault).
const AFTER_POLL: &str = "const [slug, start, read, poll] = JSON.parse(want); const log = \
     window.__pk.log.slice(start); const good = (e) => !e.fault && (e.status === 200 || e.status \
     === 304); const polled = (e) => poll === '304' ? !e.fault && e.status === 304 : good(e); \
     const at = log.findIndex((e) => e.path === '/api/state' && polled(e)); const hit = at >= 0 \
     && log.slice(at + 1).some((e) => e.path === '/api/topic/' + slug && (read === 'good' ? \
     good(e) : e.fault === read)); return {ok: hit, saw: {at, log: log.slice(-8)}};";
/// Since log entry `start` the slug was asked with that fault.
const FAULTED: &str = "const [slug, start, fault] = JSON.parse(want); return {ok: \
     window.__pk.log.slice(start).some((e) => e.path === '/api/topic/' + slug && e.fault === \
     fault), saw: {log: window.__pk.log.slice(-6)}};";
/// The stale-401 run: four faults in order, the bogus session only between
/// the 401 and the next request, a pass-through after the fourth, no bogus
/// value at the listener, and the first poll banner after the fourth fault.
const STALE_RUN: &str = "const [start, seenStart] = JSON.parse(want); const log = \
     window.__pk.log.slice(start).filter((e) => e.path === '/api/state'); const faults = \
     log.filter((e) => e.fault); if (faults.length < 4) { return {ok: false, saw: {faults}}; } \
     const fourth = faults[3]; const after = log.filter((e) => !e.fault && e.at > fourth.at && \
     (e.status === 200 || e.status === 304)); const banners = \
     window.__pk.seen.slice(seenStart).filter((s) => s.kind === 'poll'); const saw = {modes: \
     faults.slice(0, 4).map((e) => e.fault), kept: faults.slice(0, 4).map((e) => e.kept), after: \
     after.length, banners, fourth: fourth.at, bogusSeen: window.__pk.bogusSeen}; const ok = \
     saw.modes.join(',') === 'drop,stale401,drop,drop' && faults[1].kept === 'bogus' && \
     faults[2].kept === 'real' && faults[3].kept === 'real' && after.length > 0 && \
     window.__pk.bogusSeen === 0 && banners.length > 0 && banners[0].at > fourth.at && \
     banners[0].text === 'ae web is not reachable' && !banners.some((s) => s.text.includes('open the \
     newest link from ae web')); return {ok, saw};";
/// The centre of the element `want` selects, in CSS pixels.
const POINT: &str = "const node = document.querySelector(want); const r = node ? \
     node.getBoundingClientRect() : null; return {ok: !!r && r.width > 0 && r.height > 0, x: r ? \
     Math.round(r.left + r.width / 2) : 0, y: r ? Math.round(r.top + r.height / 2) : 0, saw: r ? \
     [r.left, r.top, r.width, r.height] : null};";
const DROP_ON: &str = "const form = document.querySelector('form.composer[data-drop]'); return {ok: \
     !!form, saw: {drop: !!form}};";
const DROP_OFF: &str = "const form = document.querySelector('form.composer[data-drop]'); const chip \
     = document.querySelector('[data-role=tag-chip][data-slug=' + want + ']'); return {ok: !form \
     && !!chip, saw: {drop: !!form, chip: !!chip}};";
/// The chip in the drop state: an opaque fill at least 1.2:1 against the
/// bar's drop fill; an edge (a solid border on all four sides or an inset
/// ring) at least 3:1 against the drop fill and the chip fill; the tag name
/// and the remove control at least 4.5:1 on the chip fill.
const DROP_LOOK: &str = r"
const bar = document.querySelector('[data-role=composer-bar]');
const chip = document.querySelector('[data-role=tag-chip][data-slug=' + want + ']');
const label = chip && chip.querySelector('.tag-name');
const remove = chip && chip.querySelector('button');
if (!bar || !chip || !label || !remove) {
  return {ok: false, saw: {bar: !!bar, chip: !!chip, label: !!label, remove: !!remove}};
}
const rgb = (text) => {
  const m = /rgba?\(([^)]*)\)/.exec(text || '');
  if (!m) { return null; }
  const p = m[1].split(/[\s,\/]+/).filter(Boolean).map(Number);
  return {r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1};
};
const lum = (c) => {
  const f = (v) => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b);
};
const ratio = (x, y) => {
  const a = lum(x), b = lum(y);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
};
const round = (n) => Math.round(n * 100) / 100;
const cs = getComputedStyle(chip);
const drop = rgb(getComputedStyle(bar).backgroundColor);
const fill = rgb(cs.backgroundColor);
const edges = [];
const sides = ['Top', 'Right', 'Bottom', 'Left'];
const borders = sides.map((s) => ({style: cs['border' + s + 'Style'],
  width: parseFloat(cs['border' + s + 'Width']), color: rgb(cs['border' + s + 'Color'])}));
if (borders.every((b) => b.style === 'solid' && b.width >= 1 && b.color && b.color.a === 1)) {
  const colors = borders.map((b) => b.color);
  edges.push({kind: 'border', color: colors.reduce((w, c) => (ratio(c, drop) < ratio(w, drop) ? c : w))});
}
const shadows = (cs.boxShadow || '').split(/,(?![^(]*\))/).map((s) => s.trim()).filter((s) => s && s !== 'none');
for (const shadow of shadows) {
  const color = rgb(shadow);
  const sizes = shadow.replace(/rgba?\([^)]*\)/, '').match(/-?[\d.]+px/g) || [];
  const [x, y, blur, spread] = sizes.map(parseFloat).concat([0, 0, 0, 0]);
  if (/\binset\b/.test(shadow) && color && color.a === 1 && x === 0 && y === 0 && blur === 0 && spread >= 1) {
    edges.push({kind: 'ring', color});
  }
}
const best = edges.map((e) => ({kind: e.kind, drop: round(ratio(e.color, drop)), fill: fill ? round(ratio(e.color, fill)) : 0}))
  .sort((a, b) => b.drop - a.drop)[0] || null;
const saw = {drop: getComputedStyle(bar).backgroundColor, fill: cs.backgroundColor,
  border: borders.map((b) => b.style + ' ' + b.width), shadow: cs.boxShadow,
  fillRatio: drop && fill ? round(ratio(fill, drop)) : 0, edge: best,
  label: fill ? round(ratio(rgb(getComputedStyle(label).color), fill)) : 0,
  remove: fill ? round(ratio(rgb(getComputedStyle(remove).color), fill)) : 0};
const ok = !!drop && !!fill && fill.a === 1 && saw.fillRatio >= 1.2 && !!best && best.drop >= 3 &&
  best.fill >= 3 && saw.label >= 4.5 && saw.remove >= 4.5;
return {ok, saw};
";

fn script(tab: &mut Tab, check: &'static str, code: &str) -> Checked {
    tab.eval(code)
        .map(drop)
        .map_err(|why| Failed::new(check, why))
}

/// Wait for `body`, with the page's `p.problem` texts bound as `texts`.
fn wait(tab: &mut Tab, check: &'static str, body: &str, want: &str) -> Checked {
    let body = format!("{PROBLEMS} {body}");
    tab.until(check, &body, want, PAGE_WAIT).map(drop)
}

fn holds(tab: &mut Tab, check: &'static str, body: &str, want: &str) -> Checked {
    let body = format!("{PROBLEMS} {body}");
    tab.holds(check, &body, want)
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

fn pair(name: &str, n: i64) -> String {
    Value::Arr(vec![Value::str(name), Value::Num(n)]).render()
}

fn triple(name: &str, n: i64, third: &str) -> String {
    Value::Arr(vec![Value::str(name), Value::Num(n), Value::str(third)]).render()
}

/// `AFTER_POLL`'s argument: the slug, the log offset, the read and the poll.
fn after(slug: &str, n: i64, read: &str, poll: &str) -> String {
    Value::Arr(vec![
        Value::str(slug),
        Value::Num(n),
        Value::str(read),
        Value::str(poll),
    ])
    .render()
}

fn note(slug: &str, reason: &str) -> String {
    Value::Arr(vec![Value::str(slug), Value::str(reason)]).render()
}

fn memo(rig: &Rig, check: &'static str, slug: &str, fields: &str) -> Checked {
    let line = format!("2026-11-30T08:00:00Z\ttui\ttopic-{slug}\t{fields}\n");
    ae::store::open(&rig.dir)
        .append_memo(line.as_bytes())
        .map_err(|error| Failed::new(check, format!("publish {slug}: {error}")))
}

fn seed(rig: &Rig) -> Checked {
    for (slug, title) in [
        (SLUG, "Slice K keeps one row"),
        (OTHER, "Other topic"),
        (GONE, "Gone topic"),
        (AUTH, "Auth topic"),
    ] {
        memo(rig, SETUP, slug, &format!("title: {title} | state: moving"))?;
    }
    Ok(())
}

fn arm_topic(tab: &mut Tab, check: &'static str, slug: &str, mode: Option<&str>) -> Checked {
    let slug = Value::str(slug).render();
    let code = match mode {
        Some(mode) => format!("window.__pk.topic[{slug}] = {};", Value::str(mode).render()),
        None => format!("delete window.__pk.topic[{slug}];"),
    };
    script(tab, check, &code)
}

fn arm_state(tab: &mut Tab, check: &'static str, modes: &[&str]) -> Checked {
    let queue = Value::Arr(modes.iter().map(|mode| Value::str(*mode)).collect()).render();
    script(tab, check, &format!("window.__pk.state = {queue};"))
}

fn click_row(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    let selector = format!("button[data-role=side-row][data-slug={slug}]");
    tab.click_selector(check, &selector)
}

/// A newly opened topic starts empty, even when the previous topic has a draft.
fn start_draft(tab: &mut Tab, check: &'static str, text: &str) -> Checked {
    wait(tab, check, DRAFT_KEPT, "")?;
    tab.click(check, "box")?;
    tab.call("Input.insertText", Value::obj([("text", Value::str(text))]));
    wait(tab, check, DRAFT_KEPT, text)
}

/// The topic is selected with its chip and its own draft.
fn keeps(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    wait(tab, check, SELECTED, slug)?;
    wait(tab, check, CHIP, slug)?;
    wait(
        tab,
        check,
        DRAFT_KEPT,
        if slug == SLUG { DRAFT } else { slug },
    )
}

/// K1: a card-only failure shows its note alone; the poll banner then shows
/// as the one row, and the note does not come back after it.
fn double(tab: &mut Tab, rig: &Rig) -> Checked {
    let both = number(tab, DOUBLE, "window.__pk.both.length")?;
    let seen = number(tab, DOUBLE, "window.__pk.seen.length")?;
    let log = number(tab, DOUBLE, "window.__pk.log.length")?;
    arm_topic(tab, DOUBLE, SLUG, Some("drop"))?;
    memo(
        rig,
        DOUBLE,
        "pk-spare-one",
        "title: Spare one | state: quiet",
    )?;
    wait(tab, DOUBLE, FAULTED, &triple(SLUG, log, "drop"))?;
    wait(tab, DOUBLE, NOTE, &note(SLUG, NOT_REACHABLE))?;
    holds(tab, DOUBLE, NO_POLL, "")?;
    keeps(tab, DOUBLE, SLUG)?;
    wait(tab, DOUBLE, NOTE_ALONE, &pair(SLUG, seen))?;

    arm_state(tab, DOUBLE, &["drop"; LONG])?;
    wait(tab, DOUBLE, ONLY_BANNER, NOT_REACHABLE)?;
    holds(tab, DOUBLE, NO_NOTE, SLUG)?;
    holds(tab, DOUBLE, NO_BOTH, &both.to_string())?;
    keeps(tab, DOUBLE, SLUG)?;

    let log = number(tab, DOUBLE, "window.__pk.log.length")?;
    arm_topic(tab, DOUBLE, SLUG, None)?;
    arm_state(tab, DOUBLE, &[])?;
    wait(tab, DOUBLE, AFTER_POLL, &after(SLUG, log, "good", "good"))?;
    wait(tab, DOUBLE, NO_PROBLEM, "")?;
    wait(tab, DOUBLE, CARD, SLUG)?;
    keeps(tab, DOUBLE, SLUG)?;
    holds(tab, DOUBLE, NO_BOTH, &both.to_string())?;
    holds(tab, DOUBLE, NO_RETURN, &pair(SLUG, seen))?;
    ok(DOUBLE, WINDOW);
    Ok(())
}

/// K1b: a read that fails while the banner shows says nothing; once the polls
/// work and the read still fails, its note shows alone and clears on the next
/// good read.
fn banner_first(tab: &mut Tab) -> Checked {
    let both = number(tab, BANNER_FIRST, "window.__pk.both.length")?;
    arm_state(tab, BANNER_FIRST, &["drop"; LONG])?;
    wait(tab, BANNER_FIRST, ONLY_BANNER, NOT_REACHABLE)?;
    let log = number(tab, BANNER_FIRST, "window.__pk.log.length")?;
    arm_topic(tab, BANNER_FIRST, OTHER, Some("drop"))?;
    click_row(tab, BANNER_FIRST, OTHER)?;
    wait(tab, BANNER_FIRST, CHIP, OTHER)?;
    start_draft(tab, BANNER_FIRST, OTHER)?;
    keeps(tab, BANNER_FIRST, OTHER)?;
    wait(tab, BANNER_FIRST, FAULTED, &triple(OTHER, log, "drop"))?;
    holds(tab, BANNER_FIRST, ONLY_BANNER, NOT_REACHABLE)?;
    holds(tab, BANNER_FIRST, NO_NOTE, OTHER)?;
    holds(tab, BANNER_FIRST, NO_BOTH, &both.to_string())?;

    let log = number(tab, BANNER_FIRST, "window.__pk.log.length")?;
    arm_state(tab, BANNER_FIRST, &[])?;
    wait(
        tab,
        BANNER_FIRST,
        AFTER_POLL,
        &after(OTHER, log, "drop", "304"),
    )?;
    wait(tab, BANNER_FIRST, ONLY_NOTE, &note(OTHER, NOT_REACHABLE))?;
    keeps(tab, BANNER_FIRST, OTHER)?;

    let log = number(tab, BANNER_FIRST, "window.__pk.log.length")?;
    arm_topic(tab, BANNER_FIRST, OTHER, None)?;
    wait(
        tab,
        BANNER_FIRST,
        AFTER_POLL,
        &after(OTHER, log, "good", "304"),
    )?;
    wait(tab, BANNER_FIRST, NO_NOTE, OTHER)?;
    wait(tab, BANNER_FIRST, NO_PROBLEM, "")?;
    wait(tab, BANNER_FIRST, CARD, OTHER)?;
    keeps(tab, BANNER_FIRST, OTHER)?;
    holds(tab, BANNER_FIRST, NO_BOTH, &both.to_string())?;
    ok(BANNER_FIRST, WINDOW);
    Ok(())
}

/// K1c: the 404 note is another cause and keeps its row beside the banner.
fn keeps_row(tab: &mut Tab) -> Checked {
    let gone = format!("#{GONE}: no such topic");
    arm_topic(tab, KEEPS_ROW, GONE, Some("404"))?;
    click_row(tab, KEEPS_ROW, GONE)?;
    wait(tab, KEEPS_ROW, ALL, "")?;
    wait(tab, KEEPS_ROW, NO_CHIP, "")?;
    wait(tab, KEEPS_ROW, NOTE, &note(GONE, "no such topic"))?;
    wait(tab, KEEPS_ROW, PANEL_ALL, "")?;
    arm_topic(tab, KEEPS_ROW, GONE, None)?;

    arm_state(tab, KEEPS_ROW, &["drop"; LONG])?;
    wait(tab, KEEPS_ROW, BANNER, NOT_REACHABLE)?;
    holds(tab, KEEPS_ROW, TWO_ROWS, &gone)?;
    ok(KEEPS_ROW, WINDOW);

    arm_state(tab, KEEPS_ROW, &[])?;
    wait(tab, KEEPS_ROW, NO_POLL, "")?;
    click_row(tab, KEEPS_ROW, SLUG)?;
    wait(tab, KEEPS_ROW, CARD, SLUG)?;
    wait(tab, KEEPS_ROW, NO_PROBLEM, "")?;
    keeps(tab, KEEPS_ROW, SLUG)?;
    ok(KEEPS_ROW, WINDOW);
    Ok(())
}

/// K3: failed, stale 401, failed shows nothing; the second failure after the
/// 401 shows the banner.
fn stale_row(tab: &mut Tab) -> Checked {
    let real = match tab.eval("sessionStorage.getItem('ae-web-session')") {
        Ok(Value::Str(real)) if !real.is_empty() => real,
        Ok(other) => {
            return Err(Failed::new(
                STALE,
                format!("no session before the case: {}", other.render()),
            ));
        }
        Err(why) => return Err(Failed::new(STALE, why)),
    };
    let log = number(tab, STALE, "window.__pk.log.length")?;
    let seen = number(tab, STALE, "window.__pk.seen.length")?;
    let asked = number(tab, STALE, "window.__pk.asks.state")?;
    arm_state(tab, STALE, &["drop", "stale401", "drop", "drop"])?;
    let run = Value::Arr(vec![Value::Num(log), Value::Num(seen)]).render();
    wait(tab, STALE, STALE_RUN, &run)?;
    wait(tab, STALE, NO_POLL, "")?;
    wait(tab, STALE, SECRET, &real)?;
    at_least(tab, STALE, "window.__pk.asks.state", asked + 6)?;
    holds(tab, STALE, SECRET, &real)?;
    ok(STALE, WINDOW);
    Ok(())
}

fn point(tab: &mut Tab, selector: &str) -> Result<(i64, i64), Failed> {
    let seen = tab.verdict(DROP_CHIP, POINT, selector)?;
    match (seen.get("x"), seen.get("y")) {
        (Some(Value::Num(x)), Some(Value::Num(y))) => Ok((*x, *y)),
        _ => Err(Failed::new(
            DROP_CHIP,
            format!("no point for {selector}: {}", seen.render()),
        )),
    }
}

/// One CDP drag event of `kind` at `(x, y)`, carrying the PNG file `png`, the
/// way `web_pg_browser_spec.rs` drags a file.
fn drag(tab: &mut Tab, kind: &str, (x, y): (i64, i64), png: &Path) -> Checked {
    let name = png
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let data = Value::obj([
        (
            "items",
            Value::Arr(vec![Value::obj([
                ("mimeType", Value::str("image/png")),
                ("data", Value::str("")),
                ("title", Value::str(name)),
                ("baseURL", Value::str("")),
            ])]),
        ),
        (
            "files",
            Value::Arr(vec![Value::str(png.to_string_lossy().into_owned())]),
        ),
        ("dragOperationsMask", Value::Num(1)),
    ]);
    tab.try_call(
        "Input.dispatchDragEvent",
        Value::obj([
            ("type", Value::str(kind)),
            ("x", Value::Num(x)),
            ("y", Value::Num(y)),
            ("data", data),
        ]),
    )
    .map(drop)
    .map_err(|why| Failed::new(DROP_CHIP, why))
}

/// One receipt shot of the drop state, under `out/<check>/`.
fn still(tab: &mut Tab, out: Option<&Path>, cell: Cell) -> Checked {
    let Some(root) = out else { return Ok(()) };
    let dir = root.join(DROP_CHIP);
    std::fs::create_dir_all(&dir).map_err(|error| Failed::new(DROP_CHIP, error.to_string()))?;
    tab.shot(Some(&dir), cell, false)
        .map_err(|why| Failed::new(DROP_CHIP, why))
}

/// K5: the chip keeps a visible fill and an edge in the drop state, in both
/// themes.
fn drop_chip(tab: &mut Tab, rig: &Rig, out: Option<&Path>) -> Checked {
    let png = rig.scratch.join("pk-drag.png");
    std::fs::write(&png, PNG_MAGIC)
        .map_err(|error| Failed::new(DROP_CHIP, format!("{}: {error}", png.display())))?;
    for cell in DROP_CELLS {
        tab.view(cell);
        wait(tab, DROP_CHIP, SELECTED, SLUG)?;
        wait(tab, DROP_CHIP, CHIP, SLUG)?;
        wait(tab, DROP_CHIP, DRAFT_KEPT, DRAFT)?;
        let bar = point(tab, "[data-role=composer-bar]")?;
        drag(tab, "dragEnter", bar, &png)?;
        drag(tab, "dragOver", bar, &png)?;
        wait(tab, DROP_CHIP, DROP_ON, "")?;
        wait(tab, DROP_CHIP, DROP_LOOK, SLUG)?;
        holds(tab, DROP_CHIP, DRAFT_KEPT, DRAFT)?;
        still(tab, out, cell)?;
        // The drag leaves the composer for the stream and is dropped there,
        // where the page turns it down.
        let stream = point(tab, ".stream")?;
        for kind in ["dragEnter", "dragOver", "drop"] {
            drag(tab, kind, stream, &png)?;
        }
        wait(tab, DROP_CHIP, DROP_OFF, SLUG)?;
        holds(tab, DROP_CHIP, DRAFT_KEPT, DRAFT)?;
        ok(DROP_CHIP, cell);
    }
    tab.view(WINDOW);
    Ok(())
}

/// K1d, last: a topic-read 401 note goes when the signed-out line shows.
fn auth_row(tab: &mut Tab) -> Checked {
    arm_topic(tab, AUTH_ROW, AUTH, Some("401"))?;
    click_row(tab, AUTH_ROW, AUTH)?;
    wait(tab, AUTH_ROW, CHIP, AUTH)?;
    start_draft(tab, AUTH_ROW, AUTH)?;
    let faults = number(tab, AUTH_ROW, "window.__pk.faults.topic")?;
    at_least(tab, AUTH_ROW, "window.__pk.faults.topic", faults + 1)?;
    keeps(tab, AUTH_ROW, AUTH)?;
    wait(tab, AUTH_ROW, NOTE, &note(AUTH, "ae web answered 401"))?;
    holds(tab, AUTH_ROW, NO_POLL, "")?;

    let both = number(tab, AUTH_ROW, "window.__pk.both.length")?;
    arm_state(tab, AUTH_ROW, &["401"])?;
    wait(tab, AUTH_ROW, BANNER, NO_SESSION)?;
    holds(tab, AUTH_ROW, NO_NOTE, AUTH)?;
    holds(tab, AUTH_ROW, NO_BOTH, &both.to_string())?;
    wait(tab, AUTH_ROW, SECRET_GONE, SESSION_KEY)?;
    let asked = number(tab, AUTH_ROW, "window.__pk.asks.state")?;
    thread::sleep(Duration::from_secs(4));
    let later = number(tab, AUTH_ROW, "window.__pk.asks.state")?;
    if later != asked {
        return Err(Failed::new(
            AUTH_ROW,
            format!("the signed-out page asked again: {asked} -> {later}"),
        ));
    }
    holds(tab, AUTH_ROW, NO_BOTH, &both.to_string())?;
    ok(AUTH_ROW, WINDOW);
    Ok(())
}

fn run(tab: &mut Tab, link: &str, rig: &Rig, out: Option<&Path>) -> Checked {
    tab.view(WINDOW);
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call("Page.navigate", Value::obj([("url", Value::str(link))]));
    if let Some(error) = loaded.get_str("errorText") {
        return Err(Failed::new(SETUP, format!("the load failed: {error}")));
    }
    tab.until(SETUP, READY, "", PAGE_WAIT)?;
    script(tab, SETUP, FIXTURE)?;
    click_row(tab, SETUP, SLUG)?;
    wait(tab, SETUP, SELECTED, SLUG)?;
    wait(tab, SETUP, CARD, SLUG)?;
    start_draft(tab, SETUP, DRAFT)?;
    wait(tab, SETUP, NO_PROBLEM, "")?;
    ok(SETUP, WINDOW);
    double(tab, rig)?;
    banner_first(tab)?;
    keeps_row(tab)?;
    stale_row(tab)?;
    drop_chip(tab, rig, out)?;
    auth_row(tab)
}

/// The page as the failure left it, under `out/pk-failed/`.
fn failure_shot(tab: &mut Tab, out: Option<&Path>) {
    let Some(root) = out else { return };
    let dir = root.join("pk-failed");
    if let Err(error) = std::fs::create_dir_all(&dir) {
        eprintln!("web-smoke shot: {}: {error}", dir.display());
        return;
    }
    if let Err(why) = tab.shot(Some(&dir), WINDOW, true) {
        eprintln!("web-smoke shot: {why}");
    }
}

/// The slice K stage: its own rig and listener; the tab ends on
/// `about:blank`, in the wide dark cell, before the listener stops.
pub(super) fn check_pk(tab: &mut Tab, out: Option<&Path>) -> Checked {
    let rig = smoke_rig();
    seed(&rig)?;
    let listener = start_listener(&rig.scratch);
    let result = run(tab, &listener.link(), &rig, out);
    tab.view(WINDOW);
    if result.is_err() {
        failure_shot(tab, out);
    }
    let result = super::stage_end(tab, "pk-census", listener.addr(), result);
    listener.shutdown();
    result
}

/// docs/web.md: the reread rule holds only after a failed read, a 401 breaks
/// the run of failed polls, the card note gives way to a poll line except a
/// 404's, and the composer bar names **Attach image**.
#[test]
fn pk_docs_name_the_reread_rule_and_the_attach_control() {
    let docs = include_str!("../../../docs/web.md")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for sentence in REREAD {
        assert!(docs.contains(sentence), "docs/web.md lacks {sentence:?}");
    }
    assert!(
        !docs.contains(REREAD_BASE),
        "docs/web.md still says {REREAD_BASE:?}"
    );
    for (at, _) in docs.match_indices(REREAD_ANY) {
        assert!(
            docs[..at].ends_with(REREAD_LEAD),
            "docs/web.md says {REREAD_ANY:?} without {REREAD_LEAD:?} before it"
        );
    }
    assert!(docs.contains(BAR_NOW), "docs/web.md lacks {BAR_NOW:?}");
    assert!(
        !docs.contains(BAR_BASE),
        "docs/web.md still says {BAR_BASE:?}"
    );
}
