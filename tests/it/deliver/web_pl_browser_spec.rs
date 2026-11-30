//! Slice L browser acceptance: the stream's new-turn button, the coverage
//! lines on the orchestrator row only, the archive line only while an archive
//! is damaged, and the first editing key clearing a delivered receipt.
//!
//! One live listener on a smoke rig of its own, one headless Chrome tab. The
//! checks run in this order, each naming its own failure: `pl-new`,
//! `pl-coverage`, `pl-archive`, `pl-notes`. On the base they all fail, each at
//! its own name; the stage ends with its console census and leaves the tab on
//! `about:blank` before the listener stops.

use std::io::Write as _;
use std::path::Path;

use ae::json::Value;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, SEND_WAIT, Tab, ok, smoke_rig, start_listener,
};

const CELL: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const LIGHT: Cell = Cell {
    width: 1440,
    height: 900,
    dark: false,
};
const CONVERSATION: &str = "0199c0de-7a11-4890-abcd-ef0123456789";
/// The claimed archive: its tree is never judged while the claim exists.
const CLAIMED: &str = "0199c0de-7a12-4890-abcd-ef0123456789";
/// The damaged archive: an empty tree fails the archive validator.
const DAMAGED: &str = "0199c0de-7a13-4890-abcd-ef0123456789";
const SETUP: &str = "pl-setup";
const BOX: &str = ".composer textarea";
const SEND: &str = ".composer .send";
const INPUT: &str = "[data-role=attach-input]";
const DRAFT: &str = "PL receipt fixture";
const COVERAGE: &str = "coverage incomplete: ";
const ARCHIVES: &str = "archives not read";

/// The newest seeded turn, and the turns the stage appends while scrolled up.
const SEEDED_LAST: &str = "PL seeded turn 23";
const SECOND: &str = "PL second turn while scrolled up";
const THIRD: &str = "PL third turn while scrolled up";
const FOURTH: &str = "PL fourth turn while scrolled up";

/// The stream is at its newest turn and `want` is the last row's text.
const BOTTOM: &str = r"
const stream = document.querySelector('.stream');
const last = stream?.querySelector('.msg:last-of-type .bub');
const remaining = stream ? Math.round(stream.scrollHeight - stream.clientHeight - stream.scrollTop) : null;
const frame = stream?.getBoundingClientRect();
const turn = last?.getBoundingClientRect();
const visible = !!turn && turn.top >= frame.top - 2 && turn.bottom <= frame.bottom + 2;
return {ok: remaining !== null && remaining < 48 && visible && (last?.textContent || '').includes(want), saw: {remaining, visible, last: last?.textContent}};
";

/// `want` is somewhere in the stream's text.
const ARRIVED: &str = r"
const text = document.querySelector('.stream')?.textContent || '';
return {ok: text.includes(want), saw: text.slice(-120)};
";

/// The stream is scrolled to its top and its content overflows it.
const TOP: &str = r"
const stream = document.querySelector('.stream');
stream.scrollTop = 0;
await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
return {ok: stream.scrollTop === 0 && stream.scrollHeight > stream.clientHeight + 48, saw: {top: stream.scrollTop, height: stream.scrollHeight, client: stream.clientHeight}};
";

/// A reader's own scroll to the bottom.
const BOTTOM_HAND: &str = r"
const stream = document.querySelector('.stream');
stream.scrollTop = stream.scrollHeight;
await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
return {ok: stream.scrollTop > 0, saw: {top: stream.scrollTop}};
";

/// The four boxes that must not move while the button shows.
const STORE: &str = r"
const rect = (node) => {
  if (!node) return null;
  const box = node.getBoundingClientRect();
  return [Math.round(box.left), Math.round(box.top), Math.round(box.right), Math.round(box.bottom)];
};
window.__plRects = {
  chat: rect(document.querySelector('.chat')),
  stream: rect(document.querySelector('.stream')),
  composer: rect(document.querySelector('.composer')),
  bar: rect(document.querySelector('.composer .bar')),
};
return {ok: Object.values(window.__plRects).every(Boolean), saw: window.__plRects};
";

const SAME: &str = r"
const rect = (node) => {
  const box = node.getBoundingClientRect();
  return [Math.round(box.left), Math.round(box.top), Math.round(box.right), Math.round(box.bottom)];
};
const now = {
  chat: rect(document.querySelector('.chat')),
  stream: rect(document.querySelector('.stream')),
  composer: rect(document.querySelector('.composer')),
  bar: rect(document.querySelector('.composer .bar')),
};
const before = window.__plRects || {};
const same = ['chat', 'stream', 'composer', 'bar'].every((key) =>
  before[key] && now[key] && before[key].every((value, at) => Math.abs(value - now[key][at]) <= 1));
return {ok: same, saw: {before, now}};
";

/// One `.chat` button whose text is `↓ N new`, or none.
const JUMPS: &str = r"
const jumps = [...document.querySelectorAll('.chat button')].filter((button) => /^↓ \d+ new$/.test(button.textContent.trim()));
return {ok: jumps.length === Number(want), saw: jumps.map((button) => button.textContent.trim())};
";

/// Exactly one such button, and its text names `want` new turns.
const JUMP_SAYS: &str = r"
const jumps = [...document.querySelectorAll('.chat button')].filter((button) => /^↓ \d+ new$/.test(button.textContent.trim()));
const saw = jumps.map((button) => button.textContent.trim());
return {ok: saw.length === 1 && saw[0] === '↓ ' + want + ' new', saw};
";

/// The press point of the button's centre, and whether a press lands on it.
const SPOT_JUMP: &str = r"
const jump = [...document.querySelectorAll('.chat button')].find((button) => /^↓ \d+ new$/.test(button.textContent.trim()));
if (!jump) return {ok: false, saw: 'no jump button'};
jump.scrollIntoView({block: 'nearest'});
const box = jump.getBoundingClientRect();
const x = Math.round(box.left + box.width / 2);
const y = Math.round(box.top + box.height / 2);
const hit = document.elementFromPoint(x, y);
return {ok: !!hit && (hit === jump || jump.contains(hit)), x, y, saw: {x, y, hit: hit ? hit.tagName + '.' + hit.className : null}};
";

/// The button is out of flow inside `.chat`, over the stream and above the composer.
const PLACE: &str = r"
const jump = [...document.querySelectorAll('.chat button')].find((button) => /^↓ \d+ new$/.test(button.textContent.trim()));
const chat = document.querySelector('.chat');
const stream = document.querySelector('.stream');
const composer = document.querySelector('.composer');
if (!jump || !chat || !stream || !composer) return {ok: false, saw: 'missing'};
const style = getComputedStyle(jump);
const own = jump.getBoundingClientRect();
const frame = stream.getBoundingClientRect();
const bar = composer.getBoundingClientRect();
const inside = own.left >= frame.left - 1 && own.right <= frame.right + 1 &&
  own.top >= frame.top - 1 && own.bottom <= frame.bottom + 1;
const above = own.bottom <= bar.top + 1;
return {ok: inside && above && style.position === 'absolute' && jump.offsetParent === chat,
  saw: {position: style.position, inChat: jump.offsetParent === chat, inside, above,
    box: [own.left, own.top, own.right, own.bottom],
    stream: [frame.left, frame.top, frame.right, frame.bottom],
    composer: [bar.left, bar.top, bar.right, bar.bottom]}};
";

/// A native button, in the tab order, not disabled, with an accessible name.
const NAMED: &str = r"
const jump = [...document.querySelectorAll('.chat button')].find((button) => /^↓ \d+ new$/.test(button.textContent.trim()));
if (!jump) return {ok: false, saw: 'no jump button'};
const name = jump.getAttribute('aria-label') || jump.getAttribute('title') || jump.textContent.trim();
return {ok: jump.tagName === 'BUTTON' && jump.tabIndex === 0 && !jump.disabled &&
  typeof name === 'string' && name.length > 0 && /new/.test(name),
  saw: {tag: jump.tagName, tabIndex: jump.tabIndex, disabled: jump.disabled, name}};
";

/// Existing tokens only, and readable in this theme.
const COLORS: &str = r"
const jump = [...document.querySelectorAll('.chat button')].find((button) => /^↓ \d+ new$/.test(button.textContent.trim()));
if (!jump) return {ok: false, saw: 'no jump button'};
const names = ['bg', 'panel', 'read', 'rail', 'field', 'raise', 'soft', 'strong', 'ink', 'mute',
  'line', 'edge', 'link', 'accent', 'on-accent', 'accent-soft', 'focus', 'halo', 'live', 'need',
  'need-soft', 'you'];
const probe = document.createElement('span');
document.body.append(probe);
const resolve = (name) => {
  probe.style.color = '';
  probe.style.color = 'var(--' + name + ')';
  return getComputedStyle(probe).color;
};
const palette = new Set(names.map(resolve));
probe.remove();
const channels = (value) => (value.match(/[\d.]+/g) || []).map(Number);
const luminance = (value) => channels(value).slice(0, 3)
  .map((channel) => channel / 255)
  .map((channel) => channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4)
  .reduce((sum, channel, at) => sum + channel * [0.2126, 0.7152, 0.0722][at], 0);
const contrast = (one, other) => {
  const first = luminance(one);
  const second = luminance(other);
  return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
};
const style = getComputedStyle(jump);
const fill = style.backgroundColor;
const ink = style.color;
const edge = style.borderTopColor;
const reading = getComputedStyle(document.querySelector('.chat')).backgroundColor;
const known = [fill, ink, edge].every((value) => palette.has(value));
const text = contrast(ink, fill);
const border = contrast(edge, reading);
return {ok: known && text >= 4.5 && border >= 3,
  saw: {fill, ink, edge, reading, known, text: +text.toFixed(2), border: +border.toFixed(2)}};
";

const FOCUS_JUMP: &str = r"
const jump = [...document.querySelectorAll('.chat button')].find((button) => /^↓ \d+ new$/.test(button.textContent.trim()));
if (!jump) return {ok: false, saw: 'no jump button'};
jump.focus();
return {ok: document.activeElement === jump, saw: {active: document.activeElement?.tagName, text: jump.textContent.trim()}};
";

const FOCUS_BOX: &str = r"
const box = document.querySelector('.composer textarea');
return {ok: !!box && document.activeElement === box, saw: {active: document.activeElement?.tagName}};
";

const COVERED: &str = r"
const gaps = [...document.querySelectorAll('.stream .gap')].map((gap) => gap.textContent.trim()).filter((text) => text.startsWith(want));
return {ok: gaps.length > 0, saw: gaps};
";

const NO_COVERAGE: &str = r"
const gaps = [...document.querySelectorAll('.stream .gap')].map((gap) => gap.textContent.trim()).filter((text) => text.startsWith(want));
return {ok: gaps.length === 0, saw: gaps};
";

const TOPIC: &str = r"
const panel = document.querySelector('[data-panel=topic]');
const row = document.querySelector('button[data-role=side-row][data-slug=' + want + ']');
return {ok: !!panel && panel.dataset.slug === want && row?.getAttribute('aria-current') === 'true',
  saw: {slug: panel?.dataset.slug, current: row?.getAttribute('aria-current')}};
";

const EMPTY: &str = r"
const text = document.querySelector('.stream')?.innerText || '';
return {ok: text.includes('No messages with #' + want + ' in the newest turns.'), saw: text.slice(0, 160)};
";

const ALL_PANEL: &str = r"
const panel = document.querySelector('[data-panel=all]');
return {ok: !!panel, saw: !!panel};
";

const NO_ARCHIVE: &str = r"
const notes = [...document.querySelectorAll('.allp .note')].map((note) => note.textContent.replace(/\s+/g, ' ').trim());
return {ok: notes.every((text) => !text.includes(want)), saw: notes};
";

const ARCHIVE_LINE: &str = r"
const notes = [...document.querySelectorAll('.allp .note')].map((note) => note.textContent.replace(/\s+/g, ' ').trim());
const line = notes.find((text) => text.includes(want));
return {ok: !!line && line.includes('2 archives not read') && line.includes('1 damaged'), saw: notes};
";

const SEND_READY: &str = r"
const button = document.querySelector('.composer .send');
return {ok: !!button && !button.disabled, saw: {disabled: button?.disabled}};
";

const CLEARED: &str = r"
const note = document.querySelector('.composer .receipt');
const box = document.querySelector('.composer textarea');
return {ok: !note && box?.value === want, saw: {note: note?.className, value: box?.value}};
";

const RECEIPT: &str = r"
const [kind, marker] = JSON.parse(want);
const note = document.querySelector('.composer .receipt.' + kind);
const saw = {note: note ? note.className + ': ' + note.textContent.trim() : null};
return {ok: !!note && note.textContent.includes(marker), saw};
";

/// A 200 receipt for every send, refused first and unknown after; the poll and
/// the nonce still reach the listener.
const FIXTURE: &str = r"
(() => {
  const real = window.fetch.bind(window);
  window.__pl = {real, outcome: 'refused'};
  window.fetch = (url, init) => {
    if (url === '/api/send') {
      const body = JSON.stringify({
        outcome: window.__pl.outcome,
        words: 'fixture ' + window.__pl.outcome,
        id: 'ae-20261130T120000Z-0000abcd',
      });
      return Promise.resolve(new Response(body, {status: 200, headers: {'Content-Type': 'application/json'}}));
    }
    return window.__pl.real(url, init);
  };
  return true;
})()
";

const FIXTURE_UNKNOWN: &str = "window.__pl.outcome = 'unknown'; true";

const FIXTURE_OFF: &str = "window.fetch = window.__pl.real; delete window.__pl; true";

/// One assistant turn appended to the transcript, one chat row.
fn said(transcript: &Path, at: &str, text: &str) -> Checked {
    let body = Value::str(text).render();
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(transcript)
        .map_err(|error| Failed::new(SETUP, format!("open the transcript: {error}")))?;
    writeln!(
        log,
        r#"{{"type":"assistant","timestamp":"{at}","message":{{"role":"assistant","content":[{{"type":"text","text":{body}}}]}}}}"#,
    )
    .map_err(|error| Failed::new(SETUP, format!("append the transcript: {error}")))
}

/// One user and one assistant turn, so the seeded chat scrolls at 1440x900.
fn turn(transcript: &Path, minute: u8, text: &str) -> Checked {
    let at = format!("2037-11-24T11:{minute:02}:00Z");
    let body = Value::str(text).render();
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(transcript)
        .map_err(|error| Failed::new(SETUP, format!("open the transcript: {error}")))?;
    writeln!(
        log,
        concat!(
            r#"{{"type":"user","timestamp":"{at}","message":{{"role":"user","content":"PL fixture prompt"}}}}"#,
            "\n",
            r#"{{"type":"assistant","timestamp":"{at}","message":{{"role":"assistant","content":[{{"type":"text","text":{body}}}]}}}}"#,
        ),
        at = at,
        body = body,
    )
    .map_err(|error| Failed::new(SETUP, format!("append the transcript: {error}")))
}

/// The transcript the chat follows, and the claimed archive that must not show
/// the archive line on its own.
fn seed(rig: &Rig) -> Checked {
    let home = rig.scratch.join("claude-pl");
    let project = home.join("projects/pl");
    std::fs::create_dir_all(&project)
        .map_err(|error| Failed::new(SETUP, format!("create the transcript directory: {error}")))?;
    for (key, value) in [
        ("harness_session.main", Some(CONVERSATION)),
        ("config_home.main", home.to_str()),
    ] {
        ae::meta::rewrite(&rig.dir, key, value)
            .map_err(|error| Failed::new(SETUP, format!("rewrite {key}: {error:?}")))?;
    }
    let transcript = project.join(format!("{CONVERSATION}.jsonl"));
    let words = "The stream wraps this ordinary transcript text at narrower widths. ".repeat(3);
    for minute in 0..24 {
        turn(
            &transcript,
            minute,
            &format!("PL seeded turn {minute}: {words}"),
        )?;
    }
    let archive = rig.scratch.join("archive");
    std::fs::create_dir_all(archive.join(CLAIMED))
        .map_err(|error| Failed::new(SETUP, format!("create the claimed archive: {error}")))?;
    std::fs::create_dir_all(archive.join(format!(".publishing.{CLAIMED}")))
        .map_err(|error| Failed::new(SETUP, format!("claim the archive: {error}")))
}

/// One real editing key in the focused draft.
fn key(tab: &mut Tab, letter: &str) {
    let upper = letter.to_ascii_uppercase();
    let code = format!("Key{upper}");
    let point = i64::from(upper.as_bytes()[0]);
    for kind in ["keyDown", "keyUp"] {
        let mut fields = vec![
            ("type", Value::str(kind)),
            ("key", Value::str(letter)),
            ("code", Value::str(code.as_str())),
            ("windowsVirtualKeyCode", Value::Num(point)),
            ("nativeVirtualKeyCode", Value::Num(point)),
        ];
        if kind == "keyDown" {
            fields.push(("text", Value::str(letter)));
            fields.push(("unmodifiedText", Value::str(letter)));
        }
        tab.call("Input.dispatchKeyEvent", Value::obj(fields));
    }
}

/// A real pick through the hidden attach input.
fn pick(tab: &mut Tab, check: &'static str, path: &Path) -> Checked {
    let expression = format!("document.querySelector({})", Value::str(INPUT).render());
    let object = tab
        .try_call(
            "Runtime.evaluate",
            Value::obj([
                ("expression", Value::str(expression)),
                ("objectGroup", Value::str("pl")),
            ]),
        )
        .map_err(|why| Failed::new(check, why))?;
    let id = object
        .get("result")
        .and_then(|result| result.get_str("objectId"))
        .ok_or_else(|| Failed::new(check, "no attach input in the page".to_owned()))?;
    let files = Value::Arr(vec![Value::str(path.to_string_lossy().into_owned())]);
    tab.try_call(
        "DOM.setFileInputFiles",
        Value::obj([("files", files), ("objectId", Value::str(id))]),
    )
    .map(drop)
    .map_err(|why| Failed::new(check, why))
}

/// The wanted receipt as the `RECEIPT` script's `want`: its class and a word of
/// its text.
fn receipt(kind: &str, marker: &str) -> String {
    Value::Arr(vec![Value::str(kind), Value::str(marker)]).render()
}

fn newest(tab: &mut Tab, transcript: &Path) -> Checked {
    const CHECK: &str = "pl-new";
    tab.until(CHECK, BOTTOM, SEEDED_LAST, PAGE_WAIT)?;
    tab.verdict(CHECK, TOP, "")?;
    tab.verdict(CHECK, STORE, "")?;
    said(
        transcript,
        "2037-11-25T12:00:00Z",
        "PL first turn while scrolled up",
    )?;
    said(transcript, "2037-11-25T12:01:00Z", SECOND)?;
    tab.until(CHECK, ARRIVED, SECOND, PAGE_WAIT)?;
    tab.until(CHECK, JUMP_SAYS, &Value::Num(2).render(), PAGE_WAIT)?;
    tab.holds(CHECK, SAME, "")?;
    tab.holds(CHECK, PLACE, "")?;
    tab.holds(CHECK, NAMED, "")?;
    for cell in [LIGHT, CELL] {
        tab.view(cell);
        tab.until(CHECK, JUMP_SAYS, &Value::Num(2).render(), PAGE_WAIT)?;
        tab.holds("pl-jump-colors", COLORS, "")
            .map_err(|failed| Failed::new(CHECK, format!("{}: {}", cell.name(), failed.detail)))?;
    }
    tab.view(CELL);
    let spot = tab.verdict(CHECK, SPOT_JUMP, "")?;
    tab.press(CHECK, &spot)?;
    tab.until(CHECK, BOTTOM, SECOND, PAGE_WAIT)?;
    tab.until(CHECK, JUMPS, &Value::Num(0).render(), PAGE_WAIT)?;
    tab.verdict(CHECK, TOP, "")?;
    said(transcript, "2037-11-25T12:02:00Z", THIRD)?;
    tab.until(CHECK, ARRIVED, THIRD, PAGE_WAIT)?;
    tab.until(CHECK, JUMP_SAYS, &Value::Num(1).render(), PAGE_WAIT)?;
    tab.verdict(CHECK, BOTTOM_HAND, "")?;
    tab.until(CHECK, JUMPS, &Value::Num(0).render(), PAGE_WAIT)?;
    tab.verdict(CHECK, TOP, "")?;
    said(transcript, "2037-11-25T12:03:00Z", FOURTH)?;
    tab.until(CHECK, ARRIVED, FOURTH, PAGE_WAIT)?;
    tab.until(CHECK, JUMP_SAYS, &Value::Num(1).render(), PAGE_WAIT)?;
    tab.verdict(CHECK, FOCUS_JUMP, "")?;
    super::web_p2_browser_spec::enter(tab, 0);
    tab.until(CHECK, BOTTOM, FOURTH, PAGE_WAIT)?;
    tab.until(CHECK, JUMPS, &Value::Num(0).render(), PAGE_WAIT)?;
    tab.holds(CHECK, FOCUS_BOX, "")?;
    ok(CHECK, CELL);
    Ok(())
}

fn coverage(tab: &mut Tab) -> Checked {
    const CHECK: &str = "pl-coverage";
    tab.until(CHECK, COVERED, COVERAGE, PAGE_WAIT)?;
    tab.click_selector(CHECK, "button[data-role=side-row][data-slug=smoke]")?;
    tab.until(CHECK, TOPIC, "smoke", PAGE_WAIT)?;
    tab.until(CHECK, EMPTY, "smoke", PAGE_WAIT)?;
    tab.holds(CHECK, NO_COVERAGE, COVERAGE)?;
    tab.click_selector(CHECK, "button[data-role=side-all]")?;
    tab.until(CHECK, ALL_PANEL, "", PAGE_WAIT)?;
    tab.until(CHECK, COVERED, COVERAGE, PAGE_WAIT)?;
    ok(CHECK, CELL);
    Ok(())
}

fn archives(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "pl-archive";
    tab.click_selector(CHECK, "button[data-role=side-all]")?;
    tab.until(CHECK, ALL_PANEL, "", PAGE_WAIT)?;
    tab.holds(CHECK, NO_ARCHIVE, ARCHIVES)?;
    std::fs::create_dir_all(rig.scratch.join("archive").join(DAMAGED))
        .map_err(|error| Failed::new(CHECK, format!("create the damaged archive: {error}")))?;
    tab.until(CHECK, ARCHIVE_LINE, ARCHIVES, PAGE_WAIT)?;
    ok(CHECK, CELL);
    Ok(())
}

fn notes(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "pl-notes";
    tab.click_selector(CHECK, BOX)?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(DRAFT))]),
    );
    tab.until(CHECK, SEND_READY, "", PAGE_WAIT)?;
    tab.click_selector(CHECK, SEND)?;
    tab.until(CHECK, RECEIPT, &receipt("k-sent", "Delivered"), SEND_WAIT)?;
    let received = rig.submitted();
    if received.matches(DRAFT).count() != 1 {
        return Err(Failed::new(
            CHECK,
            format!("the seat received the draft not exactly once: {received:?}"),
        ));
    }
    tab.click_selector(CHECK, BOX)?;
    key(tab, "a");
    tab.until(CHECK, CLEARED, "a", PAGE_WAIT)?;
    tab.eval(FIXTURE).map_err(|why| Failed::new(CHECK, why))?;
    tab.click_selector(CHECK, BOX)?;
    tab.call("Input.insertText", Value::obj([("text", Value::str("x"))]));
    tab.click_selector(CHECK, SEND)?;
    tab.until(
        CHECK,
        RECEIPT,
        &receipt("k-refused", "fixture refused"),
        SEND_WAIT,
    )?;
    tab.click_selector(CHECK, BOX)?;
    key(tab, "b");
    tab.holds(CHECK, RECEIPT, &receipt("k-refused", "fixture refused"))?;
    tab.eval(FIXTURE_UNKNOWN)
        .map_err(|why| Failed::new(CHECK, why))?;
    tab.click_selector(CHECK, BOX)?;
    tab.call("Input.insertText", Value::obj([("text", Value::str("y"))]));
    tab.click_selector(CHECK, SEND)?;
    tab.until(
        CHECK,
        RECEIPT,
        &receipt("k-unknown", "fixture unknown"),
        SEND_WAIT,
    )?;
    tab.click_selector(CHECK, BOX)?;
    key(tab, "c");
    tab.holds(CHECK, RECEIPT, &receipt("k-unknown", "fixture unknown"))?;
    tab.eval(FIXTURE_OFF)
        .map_err(|why| Failed::new(CHECK, why))?;
    let path = rig.scratch.join("pl-note.txt");
    std::fs::write(&path, "not an image")
        .map_err(|error| Failed::new(CHECK, format!("write the pick fixture: {error}")))?;
    pick(tab, CHECK, &path)?;
    tab.until(
        CHECK,
        RECEIPT,
        &receipt("k-error", "is not a PNG"),
        PAGE_WAIT,
    )?;
    key(tab, "d");
    tab.holds(CHECK, RECEIPT, &receipt("k-error", "is not a PNG"))?;
    ok(CHECK, CELL);
    Ok(())
}

pub(super) fn check_pl(tab: &mut Tab) -> Checked {
    let rig = smoke_rig();
    (|| -> Checked {
        seed(&rig)?;
        let transcript = rig
            .scratch
            .join("claude-pl")
            .join("projects/pl")
            .join(format!("{CONVERSATION}.jsonl"));
        let listener = start_listener(&rig.scratch);
        let mut failures = Vec::new();
        let start = (|| -> Checked {
            tab.view(CELL);
            drop(tab.eval("window.__aeStale = 1"));
            let loaded = tab.call(
                "Page.navigate",
                Value::obj([("url", Value::str(listener.link()))]),
            );
            if let Some(error) = loaded.get_str("errorText") {
                return Err(Failed::new(SETUP, error));
            }
            tab.until(SETUP, READY, "", PAGE_WAIT)?;
            Ok(())
        })();
        if let Err(failed) = start {
            failures.push(format!(
                "web-smoke FAILED at {}: {}",
                failed.check, failed.detail
            ));
        } else {
            for (check, ran) in [
                ("pl-new", newest(tab, &transcript)),
                ("pl-coverage", coverage(tab)),
                ("pl-archive", archives(tab, &rig)),
                ("pl-notes", notes(tab, &rig)),
            ] {
                if let Err(failed) = ran {
                    failures.push(format!("web-smoke FAILED at {check}: {}", failed.detail));
                }
            }
        }
        let ran = if failures.is_empty() {
            Ok(())
        } else {
            Err(Failed::new("pl-checks", failures.join("\n")))
        };
        let ran = super::stage_end(tab, "pl-census", listener.addr(), ran);
        listener.shutdown();
        ran
    })()
}
