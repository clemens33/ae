//! Slice E in the real browser: the plain labels of the left panel, the quiet
//! standing line and the delivered receipt.
//!
//! The four points of the owner's 07:45Z feedback, as docs/web.md now words
//! them: a visible `Topics` heading above the topic groups, the no-topic row
//! named `ae` above that heading (the owner's 2026-12-04 words), the right
//! panel's `All topics` list unchanged, and a delivered send that reads
//! `Delivered` with its request id only in its title.
//!
//! The standing line is quiet while a send can work: no `[data-role=seat]`, no
//! bare state word anywhere in the footer. When a send cannot work the line
//! says `Cannot send: …`, and the technical detail moves to that span's title.
//! `pe-stopped` and `pe-absent` pin the two sentences this slice fixes; the gap
//! and the proven-without-route arms have no fixture here (see the README).
//!
//! The geometry pin is the brief's "nothing else in the side panel moves more
//! than 2 px": the heading is hidden in the same page and the rows are measured
//! again, so the `ae` row above it holds and every row below it shifts by the
//! same delta (0 < delta <= 40) while its x, width and height, and the chat,
//! right panel and standing boxes, hold within 2 px.

use std::path::Path;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, Rig, SEND_WAIT, Tab, Value, ok, smoke_rig, start_listener,
};

const OWNER: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};
const PHONE: Cell = Cell {
    width: 360,
    height: 740,
    dark: true,
};
const DRAFT: &str = "slice E one plain receipt";

/// Drawn with the state read: the version span, the quiet line, both topics.
const READY: &str = r"
const foot = document.querySelector('[data-role=standing]');
const seat = foot?.querySelector('[data-role=seat]');
const version = foot?.querySelector('[data-role=version]');
const rows = document.querySelectorAll('button.row').length;
const seen = {seat: !!seat, version: version?.textContent.trim(), rows,
  placeholder: box()?.placeholder};
return {ok: window.__aeStale === undefined && !!foot && !seat && !!version &&
  /^ae /.test(version.textContent) && rows >= 2 && !!box() &&
  box().placeholder.startsWith('Message '), seen};
";

/// Point 2 and point 3: the first row at the top of the column, named `ae` and
/// selected, the heading under it and above the groups, and the right panel's
/// list still `All topics`.
const LABELS: &str = r"
const left = document.querySelector('main > .left');
const nav = left?.querySelector('nav[aria-label=Topics]');
const rows = [...(nav?.querySelectorAll('button:is([data-role=side-all],[data-role=side-row])') || [])];
const all = rows[0];
const heads = [...(left?.querySelectorAll('h1,h2,h3,h4,h5,h6') || [])]
  .filter(head => head.textContent.trim() === 'Topics');
const head = heads[0];
const hr = head?.getBoundingClientRect();
const lr = left?.getBoundingClientRect();
const first = rows[0]?.getBoundingClientRect();
const below = left?.querySelector('[data-group] .sg')?.getBoundingClientRect();
const panel = document.querySelector('[data-panel=all]');
const groups = [...(panel?.querySelectorAll('.grp') || [])]
  .map(node => node.textContent.replace(/\s+/g, ' ').trim());
const seen = {heads: heads.length, tag: head?.tagName,
  head: hr && [hr.left, hr.top, hr.right, hr.bottom].map(Math.round),
  left: lr && [lr.left, lr.top, lr.right, lr.bottom].map(Math.round),
  first: first && [first.left, first.top, first.right, first.bottom].map(Math.round),
  group: below && Math.round(below.top),
  row: all?.textContent.replace(/\s+/g, ' ').trim(), current: all?.getAttribute('aria-current'),
  title: all?.getAttribute('title'), nav: nav?.getAttribute('aria-label'), groups};
return {ok: !!left && !!nav && seen.nav === 'Topics' && heads.length === 1 &&
  /^H[1-6]$/.test(head.tagName) && hr.width > 0 && hr.height > 0 &&
  getComputedStyle(head).visibility !== 'hidden' && getComputedStyle(head).display !== 'none' &&
  first.top >= lr.top - 1 && first.top - lr.top <= 12 &&
  hr.top >= first.bottom - 1 && hr.top - first.bottom <= 8 &&
  !!below && below.top >= hr.bottom - 1 &&
  seen.row === 'ae orchestrator' && seen.current === 'true' &&
  groups.some(text => text.startsWith('All topics')), seen};
";

/// The row selects the no-topic chat: a topic first, then the row, and the
/// panel is All's with no topic tag on the draft.
const SELECT: &str = r"
const all = document.querySelector('button[data-role=side-all]');
const panel = document.querySelector('[data-panel=all]');
const chip = document.querySelector('[data-role=tag-chip]');
const seen = {current: all?.getAttribute('aria-current'), panel: !!panel, chip: !!chip};
return {ok: !!all && all.getAttribute('aria-current') === 'true' && !!panel && !chip, seen};
";

/// The heading's own height pushes the rows below it down; the `ae` row above
/// it and everything else hold.
const GEOMETRY: &str = r"
const left = document.querySelector('main > .left');
const nav = left?.querySelector('nav[aria-label=Topics]');
const head = [...(left?.querySelectorAll('h1,h2,h3,h4,h5,h6') || [])]
  .find(node => node.textContent.trim() === 'Topics');
const rows = [...(nav?.querySelectorAll('button:is([data-role=side-all],[data-role=side-row])') || [])];
const rect = node => { const one = node?.getBoundingClientRect(); return one ? [one.left, one.top, one.width, one.height] : null; };
const others = () => ['.chat', 'main > .panel', '[data-role=standing]', '.composer .bar']
  .map(selector => rect(document.querySelector(selector)));
const same = (one, other) => !!one && !!other && one.every((value, at) => Math.abs(value - other[at]) <= 2);
const shown = rows.map(rect);
const shownOther = others();
if (head) head.style.display = 'none';
const hidden = rows.map(rect);
const hiddenOther = others();
if (head) head.style.display = '';
const delta = shown.map((one, at) => (one && hidden[at] ? one[1] - hidden[at][1] : 0));
const seen = {rows: rows.length, delta, others: shownOther, hidden: hiddenOther, head: rect(head)};
return {ok: !!head && rows.length >= 3 && Math.abs(delta[0]) <= 2 &&
  delta.slice(1).every(step => step > 0 && step <= 40 && Math.abs(step - delta[1]) <= 2) &&
  shown.every((one, at) => [0, 2, 3].every(key => Math.abs(one[key] - hidden[at][key]) <= 2)) &&
  shownOther.every((one, at) => same(one, hiddenOther[at])), seen};
";

/// Point 1, quiet: no seat span, no bare state word, version and fleet kept,
/// and the composer names the route (Send stays off until there is a draft).
const STANDING: &str = r"
const foot = document.querySelector('[data-role=standing]');
const seat = foot?.querySelector('[data-role=seat]');
const version = foot?.querySelector('[data-role=version]');
const fleet = foot?.querySelector('[data-role=fleet]');
const seen = {seat: !!seat, version: version?.textContent.trim(),
  fleet: fleet?.textContent.trim(), placeholder: box()?.placeholder,
  proven: /\bproven\b/.test(foot?.textContent || '')};
return {ok: !!foot && !seat && !!version && /^ae /.test(seen.version || '') &&
  !!fleet && /^Sessions\s/.test(seen.fleet || '') &&
  (seen.placeholder || '').startsWith('Message ') && !seen.proven, seen};
";

/// Point 1, a send that cannot work: the fixed sentence, the detail in the
/// span's title, the need class and the composer's no-route placeholder.
const STOPPED: &str = r"
const {want: wantText, name} = JSON.parse(want);
const foot = document.querySelector('[data-role=standing]');
const seat = foot?.querySelector('[data-role=seat]');
const text = seat?.textContent.replace(/\s+/g, ' ').trim() || '';
const title = seat?.getAttribute('title') || '';
const seen = {text, title, cls: seat?.className, placeholder: box()?.placeholder,
  proven: /\bproven\b/.test(foot?.textContent || '')};
return {ok: !!seat && text === wantText && title.includes(name) &&
  title.includes(' does not run: ') &&
  seat.classList.contains('st-need') && (seen.placeholder || '').startsWith('No orchestrator') &&
  !seen.proven, seen};
";

/// Point 1, no orchestrator: the fixed sentence and its title.
const ABSENT: &str = r"
const {want: wantText, wantTitle} = JSON.parse(want);
const foot = document.querySelector('[data-role=standing]');
const seat = foot?.querySelector('[data-role=seat]');
const text = seat?.textContent.replace(/\s+/g, ' ').trim() || '';
const title = seat?.getAttribute('title') || '';
const seen = {text, title, placeholder: box()?.placeholder,
  proven: /\bproven\b/.test(foot?.textContent || '')};
return {ok: !!seat && text === wantText && title === wantTitle &&
  (seen.placeholder || '').startsWith('No orchestrator') && !seen.proven, seen};
";

/// Point 4: the delivered receipt is plain, its id sits in the title only, and
/// the draft is gone.
const DELIVERED: &str = r"
const sent = document.querySelector('.composer .receipt.k-sent');
const text = sent?.textContent.replace(/\s+/g, ' ').trim() || '';
const title = sent?.getAttribute('title') || '';
const id = (title.match(/ae-\d{8}T\d{6}Z-[0-9a-f]+/) || [''])[0];
const seen = {text, title, value: box().value, id};
return {ok: !!sent && text === 'Delivered' && !text.includes('ae-') && !!id &&
  title.startsWith('Request id ') && box().value === '', seen, id};
";

const TYPED: &str = "return {ok: box().value === want, saw: box().value};";

fn receipt(failures: &mut Vec<String>, result: Checked, check: &str, cell: Cell) {
    match result {
        Ok(()) => ok(check, cell),
        Err(failed) => failures.push(format!(
            "web-smoke FAILED at {} ({}): {}",
            failed.check,
            cell.name(),
            failed.detail
        )),
    }
}

fn prepare(tab: &mut Tab, link: &str) -> Checked {
    tab.view(OWNER);
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call("Page.navigate", Value::obj([("url", Value::str(link))]));
    if let Some(error) = loaded.get_str("errorText") {
        return Err(Failed::new("pe-open", error));
    }
    tab.until("pe-open", READY, "", PAGE_WAIT).map(drop)
}

fn labels(tab: &mut Tab) -> Checked {
    tab.holds("pe-labels", LABELS, "")
}

/// A topic first, so the row's click is what returns the page to the no-topic
/// chat; the card's panel is the proof it left.
fn select(tab: &mut Tab) -> Checked {
    tab.click_selector("pe-select", "button[data-role=side-row]")?;
    tab.until(
        "pe-select",
        "const seen = !!document.querySelector('[data-panel=topic]'); return {ok: seen, seen};",
        "",
        PAGE_WAIT,
    )?;
    tab.click_selector("pe-select", "button[data-role=side-all]")?;
    tab.until("pe-select", SELECT, "", PAGE_WAIT).map(drop)
}

fn delivered(tab: &mut Tab, rig: &Rig) -> Checked {
    tab.click("pe-delivered", "box")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(DRAFT))]),
    );
    tab.until("pe-delivered", TYPED, DRAFT, PAGE_WAIT)?;
    tab.click("pe-delivered", "send")?;
    let seen = tab.until("pe-delivered", DELIVERED, "", SEND_WAIT)?;
    let id = seen.get_str("id").unwrap_or_default();
    if !ae::tracked::is_request_id(id) {
        return Err(Failed::new(
            "pe-delivered",
            format!("the receipt names no request id: {}", seen.render()),
        ));
    }
    let received = rig.submitted();
    if received.matches(DRAFT).count() != 1 {
        return Err(Failed::new(
            "pe-delivered",
            format!("the seat received the draft not exactly once: {received:?}"),
        ));
    }
    Ok(())
}

fn rewrite(rig: &Rig, key: &str, value: Option<&str>) -> Checked {
    ae::meta::rewrite(&rig.dir, key, value)
        .map_err(|error| Failed::new("pe-standing", format!("rewrite {key}: {error:?}")))
}

/// The orchestrator stops: its recorded server no longer answers, and the
/// standing line says so in plain words.
fn stopped(tab: &mut Tab, rig: &Rig) -> Checked {
    let missing = rig.scratch.join("pe-missing-socket");
    rewrite(rig, "tmux_server", missing.to_str())?;
    // Text-neutral on the detail: true of the base tip and of the slice H tip,
    // so the base RED reaches the ph-* cases. The exact new title is pinned by
    // ph-stopped-other-name on its own rig.
    let want = Value::obj([
        (
            "want",
            Value::str("Cannot send: the orchestrator is stopped."),
        ),
        ("name", Value::str(rig.session.as_str())),
    ])
    .render();
    let seen = tab.until("pe-stopped", STOPPED, &want, PAGE_WAIT);
    let restore = rewrite(rig, "tmux_server", rig.sock.to_str());
    let seen = seen?;
    restore?;
    drop(seen);
    Ok(())
}

/// No session holds the role: the fixed sentence and title.
fn absent(tab: &mut Tab, rig: &Rig) -> Checked {
    rewrite(rig, "meta_agent", None)?;
    let want = Value::obj([
        ("want", Value::str("Cannot send: there is no orchestrator.")),
        (
            "wantTitle",
            Value::str("No ae session is the orchestrator."),
        ),
    ])
    .render();
    let seen = tab.until("pe-absent", ABSENT, &want, PAGE_WAIT);
    let restore = rewrite(rig, "meta_agent", Some("true"));
    let seen = seen?;
    restore?;
    drop(seen);
    Ok(())
}

/// Below 760 the same labels show in the Topics view.
fn narrow(tab: &mut Tab) -> Checked {
    tab.view(PHONE);
    tab.click_selector("pe-narrow", "button[data-role=view-topics]")?;
    tab.until(
        "pe-narrow",
        r"
const left = document.querySelector('main > .left');
const nav = left?.querySelector('nav[aria-label=Topics]');
const head = [...(left?.querySelectorAll('h1,h2,h3,h4,h5,h6') || [])]
  .find(node => node.textContent.trim() === 'Topics');
const all = document.querySelector('button[data-role=side-all]');
const hr = head?.getBoundingClientRect();
const ar = all?.getBoundingClientRect();
const foot = document.querySelector('[data-role=standing]')?.getBoundingClientRect();
const seen = {head: !!head && hr.width > 0 && hr.height > 0 && hr.top >= 0 &&
  hr.bottom <= innerHeight, row: all?.textContent.replace(/\s+/g, ' ').trim(),
  above: !!ar && !!hr && ar.height >= 44 && ar.top >= 0 && ar.bottom <= hr.top + 1,
  width: innerWidth, scroll: document.documentElement.scrollWidth,
  foot: !!foot && foot.bottom <= innerHeight + 1, nav: !!nav};
return {ok: innerWidth === 360 && seen.nav && seen.head && seen.row === 'ae orchestrator' && seen.above &&
  seen.scroll <= innerWidth && seen.foot, seen};
",
        "",
        PAGE_WAIT,
    )
    .map(drop)
}

pub(super) fn check_pe(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    let listener = start_listener(&rig.scratch);
    let mut failures = Vec::new();
    let ran = (|| {
        prepare(tab, &listener.link())?;
        receipt(&mut failures, labels(tab), "pe-labels", OWNER);
        receipt(&mut failures, select(tab), "pe-select", OWNER);
        receipt(
            &mut failures,
            tab.holds("pe-geometry", GEOMETRY, ""),
            "pe-geometry",
            OWNER,
        );
        receipt(
            &mut failures,
            tab.holds("pe-standing", STANDING, ""),
            "pe-standing",
            OWNER,
        );
        if let Some(dir) = out.map(|root| root.join("pe-labels")) {
            std::fs::create_dir_all(&dir)
                .map_err(|error| Failed::new("pe-open", error.to_string()))?;
            tab.shot(Some(&dir), OWNER, false)
                .map_err(|error| Failed::new("pe-open", error))?;
        }
        receipt(&mut failures, delivered(tab, &rig), "pe-delivered", OWNER);
        receipt(&mut failures, stopped(tab, &rig), "pe-stopped", OWNER);
        receipt(&mut failures, absent(tab, &rig), "pe-absent", OWNER);
        receipt(&mut failures, narrow(tab), "pe-narrow", PHONE);
        tab.flush();
        if !tab.problems.is_empty() {
            return Err(Failed::new("pe-console", tab.problems.join("; ")));
        }
        Ok(())
    })();
    let ran = super::stage_end(tab, "pe-census", listener.addr(), ran);
    listener.shutdown();
    if let Err(failed) = ran {
        failures.push(format!(
            "web-smoke FAILED at {} (slice E): {}",
            failed.check, failed.detail
        ));
    }
    (!failures.is_empty()).then(|| failures.join("\n"))
}
