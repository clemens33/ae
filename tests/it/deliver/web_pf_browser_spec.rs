//! Slice F in the real browser: the footer's session count.
//!
//! The owner's 2026-11-29 16:35Z words ask the web footer to show how many ae
//! sessions there are, next to the agent counts, and to stay small. The line
//! reads `Sessions N · Agents N · Working N` from the one fleet count the page
//! already receives. While the fleet read is partial every count is a lower
//! bound and carries `+?`; a missing, failed or malformed count reads
//! `Sessions ?`, never an old number.
//!
//! The arms replace only `state.fleet`, as p3 does, so each case pins one input.
//! The geometry pin is at 1588 px (the owner's desktop) with a 360 px left
//! column the browser keeps: the fleet span and the version share one row, and
//! the footer is no taller than with the old `Agents 28 · Working 9` text
//! measured in the same page, so the pin holds in any font. The partial form,
//! and three-digit counts, may move the version to a second row; the fleet span
//! still stays one line and nothing is cut.
//!
//! The last arms put the column back to its 232 px default: the version takes a
//! row of its own, the fleet span may wrap, but no name leaves its number and
//! nothing in the footer is cut.

use std::path::Path;

use super::{Cell, Checked, Failed, PAGE_WAIT, Tab, Value, ok, smoke_rig, start_listener};

/// The owner's desktop.
const OWNER: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};

const FIXTURE: &str = r"
(() => {
  try { localStorage.setItem('ae-web-left-width', '360'); } catch (_) {}
  const real = window.fetch.bind(window);
  const probe = window.__pfFleet = {arm: 'known', seen: null};
  window.fetch = async (url, init) => {
    if (url !== '/api/state') return real(url, init);
    const arm = probe.arm;
    const headers = new Headers(init?.headers);
    headers.delete('If-None-Match');
    const answer = await real(url, {...init, headers});
    if (answer.status !== 200) return answer;
    const state = await answer.json();
    const hostile = '<span id=pf-foreign>fixture text</span>';
    const fleets = {
      known: {sessions: 5, agents: 28, working: 9, needy: 2, partial: false},
      background: {sessions: 5, agents: 28, working: 9, background: 2, needy: 2, partial: false},
      one: {sessions: 1, agents: 1, working: 0, needy: 0, partial: false},
      partial: {sessions: 5, agents: 28, working: 9, needy: 2, partial: true},
      zero: {sessions: 0, agents: 0, working: 0, needy: 0, partial: false},
      three: {sessions: 12, agents: 128, working: 19, needy: 2, partial: false},
      failed: null,
      'no-sessions': {agents: 28, working: 9, needy: 2, partial: false},
      negative: {sessions: -1, agents: 28, working: 9, needy: 2, partial: false},
      fractional: {sessions: 2.5, agents: 28, working: 9, needy: 2, partial: false},
      text: {sessions: '3', agents: 28, working: 9, needy: 2, partial: false},
      hostile: {sessions: hostile, agents: 28, working: 9, needy: 2, partial: false},
      over: {sessions: 5, agents: 3, working: 9, needy: 2, partial: false},
    };
    state.fleet = fleets[arm];
    if (arm === 'absent') delete state.fleet;
    const reply = new Response(JSON.stringify(state), {
      headers: {'Content-Type': 'application/json', 'ETag': 'pf-' + arm}
    });
    const read = reply.json.bind(reply);
    reply.json = async () => {
      const body = await read();
      probe.seen = arm;
      return body;
    };
    return reply;
  };
})();
";

/// `want` is `{arm, text, title: [substrings], row}`: the fleet span's exact
/// text and title, one row with the version when `row`, the R1 small size, no
/// interaction, and every span inside the footer, uncut on the fleet span.
const STANDING: &str = r"
const {arm, text, title, row} = JSON.parse(want);
const footer = document.querySelector('[data-role=standing]');
const line = footer?.querySelector('[data-role=fleet]');
const version = footer?.querySelector('[data-role=version]');
const here = line?.getBoundingClientRect();
const there = version?.getBoundingClientRect();
const panel = footer?.getBoundingClientRect();
const seen = {
  seen: window.__pfFleet?.seen,
  text: line?.textContent.replace(/\s+/g, ' ').trim(),
  hint: line?.title || footer?.title || '',
  row: !!here && !!there && Math.abs(here.top - there.top) <= 2,
  one: !!here && here.height <= 20,
  font: line ? getComputedStyle(line).fontSize : '',
  interactive: !!line?.matches('a,button,[tabindex]') ||
    !!line?.querySelector('a,button,input,[tabindex]'),
  foreign: !!document.querySelector('#pf-foreign'),
  inside: !!here && !!panel && here.top >= panel.top - 1 && here.bottom <= panel.bottom + 1 &&
    here.left >= panel.left - 1 && here.right <= panel.right + 1,
  versionInside: !!there && !!panel && there.top >= panel.top - 1 &&
    there.bottom <= panel.bottom + 1,
  cut: !!line && line.scrollWidth > line.clientWidth + 1,
};
return {ok: seen.seen === arm && seen.text === text &&
  title.every((each) => seen.hint.includes(each)) && (!row || seen.row) &&
  seen.one && seen.font === '12.5px' && !seen.interactive && !seen.foreign &&
  seen.inside && seen.versionInside && !seen.cut, seen};
";

/// The brief's "no height added at 1588": the footer is no taller with the new
/// text than with the old text measured in the same page, and both are one row.
/// The measurement edits the span's one text node in place, never
/// `textContent`, so the vendored Preact keeps the node it holds and the next
/// arm still renders.
const HEIGHT: &str = r"
const footer = document.querySelector('[data-role=standing]');
const line = footer?.querySelector('[data-role=fleet]');
const version = footer?.querySelector('[data-role=version]');
const node = line?.firstChild;
if (!node || node.nodeType !== 3 || line.childNodes.length !== 1) {
  return {ok: false, seen: {why: 'no single text node', text: line?.textContent}};
}
const row = () => !!version &&
  Math.abs(line.getBoundingClientRect().top - version.getBoundingClientRect().top) <= 2;
const height = () => footer?.getBoundingClientRect().height ?? 0;
const shown = {text: node.data, height: height(), row: row()};
node.data = 'Agents 28 · Working 9';
const old = {height: height(), row: row()};
node.data = shown.text;
const seen = {shown, old, restored: node.data === shown.text};
return {ok: shown.height > 0 && shown.row && old.row && seen.restored &&
  Math.abs(shown.height - old.height) <= 1, seen};
";

/// `want` is `{arm, text}` at the default left column: the fleet span's text,
/// each name on one line with its number, the version below it, and nothing in
/// the footer cut.
const DEFAULT_WIDTH: &str = r"
const {arm, text} = JSON.parse(want);
const footer = document.querySelector('[data-role=standing]');
const line = footer?.querySelector('[data-role=fleet]');
const version = footer?.querySelector('[data-role=version]');
const column = document.querySelector('main > .left')?.getBoundingClientRect().width;
const node = line?.firstChild;
const pairs = [...(node?.data || '').matchAll(/(Sessions|Agents|Working) [^ ]+/g)];
const lines = pairs.map(pair => {
  const range = document.createRange();
  range.setStart(node, pair.index);
  range.setEnd(node, pair.index + pair[0].length);
  return range.getClientRects().length;
});
const panel = footer?.getBoundingClientRect();
const boxes = [line, version].map(one => one?.getBoundingClientRect());
const cut = [footer, line, version].map(one => !one || one.scrollWidth > one.clientWidth + 1);
const seen = {seen: window.__pfFleet?.seen, text: line?.textContent.replace(/\s+/g, ' ').trim(),
  column, lines, cut, below: !!boxes[0] && !!boxes[1] && boxes[1].top >= boxes[0].bottom - 1,
  inside: !!panel && panel.bottom <= innerHeight + 1 && boxes.every(box => !!box && box.width > 0 &&
    box.left >= panel.left - 1 && box.right <= panel.right + 1 && box.top >= panel.top - 1 &&
    box.bottom <= panel.bottom + 1)};
return {ok: seen.seen === arm && seen.text === text && Math.abs(column - 232) <= 1 &&
  lines.length === 3 && lines.every(count => count === 1) && cut.every(one => !one) &&
  seen.below && seen.inside, seen};
";

/// A double click on the left handle: the default width, and nothing kept.
fn default_width(tab: &mut Tab) -> Checked {
    const CHECK: &str = "pf-default-width";
    tab.until(
        CHECK,
        r"
const handle = document.querySelector('[data-role=resize-left]');
handle?.dispatchEvent(new MouseEvent('dblclick', {bubbles: true}));
const saw = {handle: !!handle, kept: localStorage.getItem('ae-web-left-width')};
return {ok: saw.handle && saw.kept === null, saw};
",
        "",
        PAGE_WAIT,
    )?;
    for (name, text) in [
        ("known", "Sessions 5 · Agents 28 · Working 9"),
        ("partial", "Sessions 5+? · Agents 28+? · Working 9+?"),
        ("three", "Sessions 12 · Agents 128 · Working 19"),
    ] {
        arm(tab, name)?;
        let want = Value::obj([("arm", Value::str(name)), ("text", Value::str(text))]).render();
        tab.until(CHECK, DEFAULT_WIDTH, &want, PAGE_WAIT)?;
    }
    ok(CHECK, OWNER);
    Ok(())
}

fn arm(tab: &mut Tab, name: &str) -> Checked {
    let script = format!(
        "window.__pfFleet.arm = {}; document.dispatchEvent(new Event('visibilitychange'));",
        Value::str(name).render()
    );
    tab.eval(&script)
        .map(drop)
        .map_err(|why| Failed::new("pf-fleet-fixture", why))
}

fn line(
    tab: &mut Tab,
    check: &'static str,
    name: &str,
    text: &str,
    title: &[&str],
    row: bool,
) -> Checked {
    let title = Value::Arr(title.iter().map(|each| Value::str(*each)).collect());
    let want = Value::obj([
        ("arm", Value::str(name)),
        ("text", Value::str(text)),
        ("title", title),
        ("row", Value::Bool(row)),
    ]);
    tab.until(check, STANDING, &want.render(), PAGE_WAIT)
        .map(drop)
}

fn still(tab: &mut Tab, out: Option<&Path>, case: &'static str) -> Checked {
    let Some(root) = out else { return Ok(()) };
    let dir = root.join(case);
    std::fs::create_dir_all(&dir).map_err(|error| Failed::new(case, error.to_string()))?;
    tab.shot(Some(&dir), OWNER, false)
        .map_err(|why| Failed::new(case, why))
}

#[allow(
    clippy::too_many_lines,
    reason = "the frozen cases run in one ordered browser session, one arm per fleet input"
)]
pub(super) fn check_pf(tab: &mut Tab, out: Option<&Path>) -> Checked {
    drop(tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str("about:blank"))]),
    ));
    tab.until(
        "pf-fleet-fixture",
        "return {ok: location.href === 'about:blank', saw: location.href};",
        "",
        PAGE_WAIT,
    )?;
    let rig = smoke_rig();
    let listener = start_listener(&rig.scratch);
    tab.view(OWNER);
    let installed = tab.call(
        "Page.addScriptToEvaluateOnNewDocument",
        Value::obj([("source", Value::str(FIXTURE))]),
    );
    let result = (|| {
        if installed.get_str("identifier").is_none() {
            return Err(Failed::new(
                "pf-fleet-fixture",
                "Chrome did not install the fixture",
            ));
        }
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new("pf-fleet-fixture", error));
        }
        line(
            tab,
            "pf-known",
            "known",
            "Sessions 5 · Agents 28 · Working 9",
            &[
                "28 live agents in 5 running sessions",
                "the orchestrator not counted",
                "9 working, 19 not working",
                "2 sessions need you",
            ],
            true,
        )?;
        tab.until("pf-known-height", HEIGHT, "", PAGE_WAIT)
            .map(drop)?;
        still(tab, out, "pf-known")?;
        ok("pf-known", OWNER);

        arm(tab, "background")?;
        line(
            tab,
            "pf-background",
            "background",
            "Sessions 5 · Agents 28 · Working 9 · Background 2",
            &["9 working, 2 background, 17 not working"],
            false,
        )?;
        ok("pf-background", OWNER);

        arm(tab, "one")?;
        line(
            tab,
            "pf-one",
            "one",
            "Sessions 1 · Agents 1 · Working 0",
            &[
                "1 live agent in 1 running session",
                "0 working, 1 not working",
            ],
            true,
        )?;
        ok("pf-one", OWNER);

        arm(tab, "partial")?;
        line(
            tab,
            "pf-partial",
            "partial",
            "Sessions 5+? · Agents 28+? · Working 9+?",
            &[
                "At least 28 live agents in at least 5 running sessions",
                "the orchestrator not counted",
                "at least 9 working",
                "at least 19 not working",
                "Some running sessions could not be read",
            ],
            false,
        )?;
        still(tab, out, "pf-partial")?;
        ok("pf-partial", OWNER);

        arm(tab, "zero")?;
        line(
            tab,
            "pf-zero",
            "zero",
            "Sessions 0 · Agents 0 · Working 0",
            &["0 live agents in 0 running sessions"],
            true,
        )?;
        ok("pf-zero", OWNER);

        arm(tab, "three")?;
        line(
            tab,
            "pf-three",
            "three",
            "Sessions 12 · Agents 128 · Working 19",
            &[
                "128 live agents in 12 running sessions",
                "19 working, 109 not working",
            ],
            false,
        )?;
        still(tab, out, "pf-three")?;
        ok("pf-three", OWNER);

        for (name, check) in [
            ("absent", "pf-absent"),
            ("failed", "pf-failed"),
            ("no-sessions", "pf-no-sessions"),
            ("negative", "pf-negative"),
            ("fractional", "pf-fractional"),
            ("text", "pf-text"),
            ("hostile", "pf-hostile"),
            ("over", "pf-over"),
        ] {
            arm(tab, name)?;
            line(
                tab,
                check,
                name,
                "Sessions ?",
                &["The fleet could not be read."],
                true,
            )?;
            ok(check, OWNER);
        }
        still(tab, out, "pf-failed")?;
        default_width(tab)?;
        still(tab, out, "pf-default-width")?;
        tab.flush();
        if !tab.problems.is_empty() {
            return Err(Failed::new("pf-console", tab.problems.join("; ")));
        }
        Ok(())
    })();
    if let Some(identifier) = installed.get_str("identifier") {
        drop(tab.call(
            "Page.removeScriptToEvaluateOnNewDocument",
            Value::obj([("identifier", Value::str(identifier))]),
        ));
    }
    let result = super::stage_end(tab, "pf-census", listener.addr(), result);
    listener.shutdown();
    result
}
