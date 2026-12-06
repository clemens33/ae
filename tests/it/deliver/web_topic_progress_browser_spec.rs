//! Topic progress and running work through the real listener and browser.

use std::path::Path;

use ae::json::Value;
use ae::time::Timestamp;

use super::{Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, ok, smoke_rig, start_listener};

const DARK: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const LIGHT: Cell = Cell {
    dark: false,
    ..DARK
};
const MOVING: &str = "progress-moving";
const QUIET: &str = "progress-quiet";
const BARE: &str = "progress-bare";
const MOVING_ROW: &str = "button[data-role=side-row][data-slug=progress-moving]";
const QUIET_ROW: &str = "button[data-role=side-row][data-slug=progress-quiet]";
const HOSTILE: &str = r#"<img data-webprogress-hostile alt="literal & safe">"#;
const SETUP: &str = "topic-progress-fixture";
const ABSENT: &str = "absent-progress-and-running-have-no-display";
const MUTE: &str = "stale-progress-and-running-are-muted";
const SIDE: &str = "moving-row-shows-progress-and-own-age";
const DETAIL: &str = "detail-shows-independent-field-ages";
const CAP: &str = "running-list-is-inert-and-capped";
const LIVE: &str = "existing-refresh-updates-open-topic-without-reload";

const AGE_MARGIN: &str = r"
const ageMatches = (text, age) => text.startsWith(age) ||
  text.startsWith(age.replace(/(\d+) min/, (_, n) => (Number(n) + 1) + ' min'));
";

const AMOUNTS: &str = r"
const [slug, sideExpected, percent, age, stale] = JSON.parse(want);
const row = document.querySelector('nav[aria-label=Topics] button[data-role=side-row][data-slug=' + slug + ']');
const panel = document.querySelector('[data-panel=topic][data-slug=' + slug + ']');
const meter = scope => scope?.querySelector('[data-role=topic-progress]');
const leaves = scope => {
  const block = meter(scope);
  const bar = block?.querySelector('progress, [role=progressbar]');
  const rect = bar?.getBoundingClientRect();
  const shown = block?.innerText.trim() || '';
  return {value: bar?.matches('progress') ? bar.value : Number(bar?.getAttribute('aria-valuenow') ?? NaN),
    width: rect?.width, height: rect?.height,
    age: block?.querySelector('[data-role=progress-age]')?.innerText.trim() || '',
    stale: /\bstale\b/i.test(shown), text: shown};
};
const side = leaves(row?.closest('li'));
const detail = leaves(panel);
const bar = meter(row?.closest('li'))?.querySelector('progress, [role=progressbar]');
const under = bar?.getBoundingClientRect().top >= (row?.querySelector('.tl')?.getBoundingClientRect().bottom || Infinity) - 1;
const shows = seen => seen.value === percent && seen.width > seen.height && seen.height > 0 &&
  seen.text.includes(percent + '%') && ageMatches(seen.age, age) && seen.stale === stale;
const sideOk = sideExpected ? row?.closest('[data-group]')?.dataset.group === 'moving' && under && shows(side)
  : !!row && !meter(row.closest('li'));
return {ok: sideOk && (!panel || shows(detail)), saw: {side, detail, under, panel: !!panel}};
";

const RUNNING: &str = r"
const [slug, age, stale, expected, more] = JSON.parse(want);
const panel = document.querySelector('[data-panel=topic][data-slug=' + slug + ']');
const block = panel?.querySelector('[data-role=topic-running]');
const shown = block?.innerText.trim() || '';
const overflow = shown.match(/\b(\d+) more\b/);
const items = [...(block?.querySelectorAll('li') || [])].map(item => item.innerText.trim())
  .filter(text => !/^\+?\d+ more$/.test(text));
const saw = {items, shown, age: block?.querySelector('[data-role=running-age]')?.innerText.trim() || '',
  more: overflow ? Number(overflow[1]) : 0, stale: /\bstale\b/i.test(shown),
  hostile: !!document.querySelector('[data-webprogress-hostile]')};
return {ok: !!block && ageMatches(saw.age, age) && saw.stale === stale && saw.more === more &&
  items.length === expected.length && items.every((text, index) => text === expected[index]) &&
  !saw.hostile, saw};
";

const NO_FIELDS: &str = r"
const row = document.querySelector('[data-group=moving] button[data-role=side-row][data-slug=' + want + ']');
const panel = document.querySelector('[data-panel=topic][data-slug=' + want + ']');
const saw = {row: !!row, panel: !!panel, side: !!row?.closest('li')?.querySelector('[data-role=topic-progress]'),
  progress: !!panel?.querySelector('[data-role=topic-progress]'),
  running: !!panel?.querySelector('[data-role=topic-running]')};
return {ok: saw.row && saw.panel && !saw.side && !saw.progress && !saw.running, saw};
";

const PAINT: &str = r"
const [field, phase] = JSON.parse(want);
const row = document.querySelector('button[data-role=side-row][data-slug=progress-moving]');
const panel = document.querySelector('[data-panel=topic][data-slug=progress-moving]');
const scopes = field === 'progress' ? [row?.closest('li'), panel] : [panel];
const selector = '[data-role=topic-' + field + ']';
const saw = scopes.map(scope => {
  const block = scope?.querySelector(selector);
  return [block, block?.querySelector('progress, [role=progressbar], li')].filter(Boolean).map(node => {
    const {color, backgroundColor, accentColor, opacity, filter} = getComputedStyle(node);
    return {color, backgroundColor, accentColor, opacity: Number(opacity), filter};
  });
});
if (saw.some(nodes => nodes.length !== 2)) return {ok: false, saw};
const reference = window.__topicProgressPaint ??= {};
if (phase === 'sample') {
  reference[field] = saw;
  return {ok: true, saw};
}
const old = reference[field];
const muted = (stale, fresh) => stale.opacity < fresh.opacity || stale.color !== fresh.color ||
  stale.backgroundColor !== fresh.backgroundColor || stale.accentColor !== fresh.accentColor ||
  stale.filter !== fresh.filter;
const ok = !!old && saw.every((nodes, scope) => nodes.some((now, index) => {
  const before = old[scope][index];
  return field === 'running' ? muted(before, now) : muted(now, before);
}));
return {ok, saw: {old, now: saw}};
";

fn memo(rig: &Rig, check: &'static str, slug: &str, seconds_ago: i64, fields: &str) -> Checked {
    let at = Timestamp::from_epoch(Timestamp::now().epoch() - seconds_ago);
    ae::store::open(&rig.dir)
        .append_memo(format!("{at}\ttui\ttopic-{slug}\t{fields}\n").as_bytes())
        .map_err(|error| Failed::new(check, format!("write #{slug}: {error}")))
}

fn seed(rig: &Rig) -> Checked {
    memo(
        rig,
        SETUP,
        MOVING,
        130 * 60,
        &format!(
            "running: ; {HOSTILE} ; Build ; ; Test ; Ship ; Watch ; Confirm ; Omit one ; Omit two ;"
        ),
    )?;
    memo(
        rig,
        SETUP,
        MOVING,
        12 * 60 + 5,
        "title: Release train | state: moving | progress: 37%",
    )?;
    memo(rig, SETUP, MOVING, 0, "last: Checkpoint with no metrics")?;
    memo(
        rig,
        SETUP,
        QUIET,
        110 * 60,
        "title: Build cleanup | state: quiet | progress: 80",
    )?;
    memo(rig, SETUP, QUIET, 6 * 60 + 5, "running: Verify archives")?;
    memo(
        rig,
        SETUP,
        BARE,
        0,
        "title: Bare | state: moving | progress: halfway | running: ; ;",
    )
}

fn wait(tab: &mut Tab, check: &'static str, script: &str, want: &str) -> Checked {
    let source = format!("{AGE_MARGIN}{script}");
    tab.until(check, &source, want, PAGE_WAIT).map(drop)
}

fn selected(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    wait(
        tab,
        check,
        "const saw = document.querySelector('[data-panel=topic]')?.dataset.slug; return {ok: saw === want, saw};",
        slug,
    )
}

fn picture(tab: &mut Tab, out: Option<&Path>, cell: Cell) -> Checked {
    tab.view(cell);
    let scheme = cell.scheme();
    wait(
        tab,
        LIVE,
        "const saw = matchMedia('(prefers-color-scheme: ' + want + ')').matches; return {ok: saw, saw};",
        scheme,
    )?;
    if let Some(out) = out {
        let png = tab.capture().map_err(|error| Failed::new(LIVE, error))?;
        let path = out.join(format!("topic-progress-1440x900-{scheme}.png"));
        std::fs::write(&path, png)
            .map_err(|error| Failed::new(LIVE, format!("write {}: {error}", path.display())))?;
    }
    Ok(())
}

fn absent(tab: &mut Tab) -> Checked {
    tab.click_selector(
        ABSENT,
        "button[data-role=side-row][data-slug=progress-bare]",
    )?;
    selected(tab, ABSENT, BARE)?;
    tab.holds(ABSENT, NO_FIELDS, BARE)
}

fn detail_and_cap(tab: &mut Tab) -> Checked {
    tab.click_selector(DETAIL, MOVING_ROW)?;
    selected(tab, DETAIL, MOVING)?;
    wait(
        tab,
        DETAIL,
        AMOUNTS,
        r#"["progress-moving",true,37,"as of 12 min",false]"#,
    )?;
    let want = Value::Arr(vec![
        Value::str(MOVING),
        Value::str("as of 2 h"),
        Value::Bool(true),
        Value::Arr(
            [HOSTILE, "Build", "Test", "Ship", "Watch", "Confirm"]
                .map(Value::str)
                .to_vec(),
        ),
        Value::Num(2),
    ]);
    wait(tab, CAP, RUNNING, &want.render())?;

    tab.click_selector(DETAIL, "[data-group=rest] [data-action=toggle-group]")?;
    tab.click_selector(DETAIL, QUIET_ROW)?;
    selected(tab, DETAIL, QUIET)?;
    wait(
        tab,
        DETAIL,
        AMOUNTS,
        r#"["progress-quiet",false,80,"as of 1 h",false]"#,
    )?;
    wait(
        tab,
        DETAIL,
        RUNNING,
        r#"["progress-quiet","as of 6 min",false,["Verify archives"],0]"#,
    )
}

fn live(tab: &mut Tab, rig: &Rig, out: Option<&Path>) -> Checked {
    tab.click_selector(LIVE, MOVING_ROW)?;
    selected(tab, LIVE, MOVING)?;
    tab.eval("window.__topicProgressDocument = document")
        .map_err(|error| Failed::new(LIVE, error))?;
    tab.holds(MUTE, PAINT, r#"["progress","sample"]"#)?;
    tab.holds(MUTE, PAINT, r#"["running","sample"]"#)?;
    memo(
        rig,
        LIVE,
        MOVING,
        60 + 5,
        "running: Sign release ; Publish assets",
    )?;
    wait(
        tab,
        LIVE,
        RUNNING,
        r#"["progress-moving","as of 1 min",false,["Sign release","Publish assets"],0]"#,
    )?;
    wait(
        tab,
        LIVE,
        AMOUNTS,
        r#"["progress-moving",true,37,"as of 12 min",false]"#,
    )?;
    tab.holds(MUTE, PAINT, r#"["running","compare"]"#)?;
    picture(tab, out, LIGHT)?;
    picture(tab, out, DARK)?;

    // The append outranks older rows even with a timestamp that predates them.
    memo(rig, LIVE, MOVING, 130 * 60, "progress: 0")?;
    wait(
        tab,
        LIVE,
        AMOUNTS,
        r#"["progress-moving",true,0,"as of 2 h",true]"#,
    )?;
    wait(
        tab,
        LIVE,
        RUNNING,
        r#"["progress-moving","as of 1 min",false,["Sign release","Publish assets"],0]"#,
    )?;
    tab.holds(MUTE, PAINT, r#"["progress","compare"]"#)?;
    selected(tab, LIVE, MOVING)?;
    tab.holds(
        LIVE,
        "const saw = window.__topicProgressDocument === document; return {ok: saw, saw};",
        "",
    )
}

pub(super) fn check_topic_progress(tab: &mut Tab, out: Option<&Path>) -> Checked {
    let rig = smoke_rig();
    seed(&rig)?;
    let listener = start_listener(&rig.scratch);
    tab.view(DARK);
    let loaded = tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str(listener.link()))]),
    );
    let result = (|| {
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new(SETUP, error));
        }
        wait(tab, SETUP, READY, "")?;
        wait(
            tab,
            SIDE,
            AMOUNTS,
            r#"["progress-moving",true,37,"as of 12 min",false]"#,
        )?;
        ok(SIDE, DARK);
        absent(tab)?;
        ok(ABSENT, DARK);
        detail_and_cap(tab)?;
        ok(DETAIL, DARK);
        ok(CAP, DARK);
        live(tab, &rig, out)?;
        ok(LIVE, DARK);
        ok(MUTE, DARK);
        Ok(())
    })();
    let result = super::stage_end(tab, "topic-progress-census", listener.addr(), result);
    listener.shutdown();
    result
}
