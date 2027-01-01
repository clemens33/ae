//! Slice C against the real listener, desk and headless browser.

use std::path::Path;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, SPOT_SELECTOR, Tab, Value, ok, smoke_rig,
    start_listener,
};

const WINDOW: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};
const SETUP: &str = "pc-frame-fixture";
const CHOICE_ROW: &str = "button[data-role=side-row][data-slug=pc-choice]";
const DECISIONS: &[u8] =
    b"DECIDE\nD81 | Which window fits? 1) Morning 2) Evening (recommend 2) #pc-choice\n\
                          D82 | Who can take the minutes?\n";
const PLAIN: &[u8] = b"DECIDE\nD83 | Should we review #pc-plain this week? #pc-plain\n";

fn board(rig: &Rig, text: &[u8]) {
    let items = ae::desk::parse_input(text)
        .unwrap_or_else(|error| panic!("parse slice C board: {error:?}"));
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .unwrap_or_else(|error| panic!("publish slice C board: {error:?}"));
}

const ALL_READY: &str = r"
const panel = document.querySelector('[data-panel=all]');
const ids = [...(panel?.querySelectorAll('[data-section=decisions] [data-item]') || [])]
  .map(node => node.dataset.item).sort();
const hasRevisit = !!panel?.querySelector('.revisit');
const count = document.querySelector('[data-group=needs] [data-slug=pc-choice] [data-role=decisions]')?.textContent;
return {ok: ids.join(' ') === 'D81 D82' && hasRevisit && count === '1 decision',
  saw: {ids, hasRevisit, count}};
";

const ORDER: &str = r"
const panel = document.querySelector('[data-panel=all]');
const form = panel.querySelector('.new-topic');
const decisions = panel.querySelector('[data-section=decisions]');
const revisit = panel.querySelector('.revisit');
const items = [...decisions.querySelectorAll('[data-item]')];
const viewportTop = panel.getBoundingClientRect().top;
const top = node => node.getBoundingClientRect().top - viewportTop;
const positions = [top(form), top(decisions), top(items[0]), top(revisit)];
const last = items.at(-1).getBoundingClientRect().bottom - viewportTop;
const duplicateHeading = decisions.innerText.toLowerCase().includes('decisions without a topic');
const saw = {positions, last, duplicateHeading, width: innerWidth, height: innerHeight};
return {ok: innerWidth === 1588 && innerHeight === 671 && panel.scrollTop === 0 &&
  items.length === 2 && positions[0] >= 0 && positions[0] < positions[1] &&
  positions[1] <= positions[2] && positions[2] <= 140 && last <= positions[3] &&
  !duplicateHeading, saw};
";

const CHOICE: &str = r"
const item = document.querySelector('[data-panel=all] [data-item=D81]');
const text = item?.innerText.replace(/^waits \d+ (?:min|h|days?)$/m, '').trim().replace(/\s+/g, ' ');
return {ok: text === 'D81 Which window fits? #pc-choice' &&
  !!item.querySelector('button[data-action=open-tab][data-slug=pc-choice]'), saw: text};
";

const PLAIN_READY: &str = r"
const id = document.querySelector('[data-panel=all] [data-section=decisions] [data-item]')
  ?.dataset.item;
return {ok: id === 'D83', saw: id};
";

const PLAIN_TEXT: &str = r"
const item = document.querySelector('[data-panel=all] [data-item=D83]');
const text = item?.innerText.replace(/^waits \d+ (?:min|h|days?)$/m, '').trim().replace(/\s+/g, ' ');
return {ok: text === 'D83 Should we review #pc-plain this week? #pc-plain' &&
  !!item.querySelector('button[data-action=open-tab][data-slug=pc-plain]'), saw: text};
";

const SEARCH: &str = r"
const panel = document.querySelector('[data-panel=all]');
const search = panel.querySelector('input[type=search]').getBoundingClientRect();
const form = panel.querySelector('.new-topic').getBoundingClientRect();
const frame = panel.getBoundingClientRect();
const gap = [search.left - frame.left, frame.right - search.right];
const near = (one, other) => Math.abs(one - other) <= 1;
return {ok: search.width > 0 && gap.every(inset => inset > 0) &&
  near(search.left, form.left) && near(search.right, form.right),
  saw: {gap, search: [search.left, search.right], form: [form.left, form.right]}};
";

const LINK: &str = r"
const link = document.querySelector('[data-panel=all] [data-item=D81] button[data-action=open-tab]');
const {height, width} = link.getBoundingClientRect();
const desktop = matchMedia('(min-width: 760px)').matches;
return {ok: width >= 44 && (desktop ? height >= 24 && height < 44 : height >= 44),
  saw: {desktop, height, width}};
";

const PREVIEW: &str = r"
const preview = document.querySelector('[data-panel=all] [data-role=preview]');
const text = preview?.innerText.trim() ?? '';
const height = preview?.getBoundingClientRect().height ?? 0;
return {ok: text === want && (want ? height > 0 : height === 0), saw: {text, height}};
";

const COLORS: &str = r"
const rgb = raw => {
  const text = raw.trim();
  if (/^#[a-f\d]{6}$/i.test(text)) return text.slice(1).match(/../g).map(n => parseInt(n, 16));
  return /^rgba?\(/.test(text) ? text.match(/[\d.]+/g).map(Number) : [];
};
const rootStyle = getComputedStyle(document.documentElement);
const token = name => rgb(rootStyle.getPropertyValue('--' + name));
const same = (one, other) => one.length >= 3 && one.slice(0, 3).join() === other.slice(0, 3).join();
const opaque = color => color.length === 3 || color[3] === 1;
const surface = node => {
  for (let parent = node; parent; parent = parent.parentElement) {
    const color = rgb(getComputedStyle(parent).backgroundColor);
    if (opaque(color)) return color;
  }
  return [];
};
const lum = color => color.slice(0, 3).map(n => n / 255)
  .map(s => s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4)
  .reduce((sum, n, i) => sum + n * [0.2126, 0.7152, 0.0722][i], 0);
const ratio = (a, b) => {
  if (!opaque(a) || !opaque(b)) return 0;
  const x = lum(a), y = lum(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
};
";

const SCROLLBARS: &str = r"
const selectors = ['.side', '.stream', 'main .panel', '.composer', '.composer textarea'];
const saw = selectors.map(selector => {
  const style = getComputedStyle(document.querySelector(selector));
  const [thumb, track] = (style.scrollbarColor ?? '').match(/rgba?\([^)]+\)/g) || [];
  return {selector, width: style.scrollbarWidth, colors: style.scrollbarColor,
    tinted: !!thumb && same(rgb(thumb), token('edge')),
    clear: !!track && rgb(track)[3] === 0};
});
return {ok: saw.every(({width, tinted, clear}) => width === 'thin' && tinted && clear), saw};
";

const DISABLED: &str = r"
const controls = [
  ['Send', '.composer button.send'],
  ['Ask', '[data-panel=all] [data-action=new-topic]'],
  ['Answer', '[data-panel=all] [data-item=D82] [data-action=answer]']
];
const theme = matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
const saw = controls.map(([label, selector]) => {
  const button = document.querySelector(selector);
  if (!button) return {label, found: false};
  const style = getComputedStyle(button);
  const foreground = rgb(style.color);
  const fill = rgb(style.backgroundColor);
  const behind = surface(button.parentElement);
  const border = ['Top', 'Right', 'Bottom', 'Left'].every(side =>
    style['border' + side + 'Style'] === 'solid' &&
    parseFloat(style['border' + side + 'Width']) > 0 &&
    same(rgb(style['border' + side + 'Color']), token('line')));
  return {label, found: button.innerText.trim() === label && button.getBoundingClientRect().height > 0,
    disabled: button.matches(':disabled'), opacity: style.opacity,
    clear: fill[3] === 0 || same(fill, behind), border,
    muted: same(foreground, token('mute')), contrast: ratio(foreground, behind)};
});
return {ok: theme === want && saw.every(button => button.found && button.disabled &&
  button.opacity === '1' && button.clear && button.border && button.muted && button.contrast >= 4.5),
  saw: {theme, controls: saw}};
";

const COUNT: &str = r"
const row = document.querySelector('button[data-role=side-row][data-slug=pc-choice]');
const title = row.querySelector('.tl');
const count = row.querySelector('[data-role=decisions]');
const selected = row.getAttribute('aria-current') === 'true';
const hovered = row.matches(':hover');
const state = selected ? 'selected' : hovered ? 'hover' : 'normal';
const center = node => {
  const range = document.createRange();
  range.selectNodeContents(node);
  const {top, height, width} = range.getBoundingClientRect();
  return width > 0 ? top + height / 2 : null;
};
const style = getComputedStyle(count);
const fill = rgb(style.backgroundColor);
const foreground = rgb(style.color);
const behind = surface(row);
const contrast = ratio(foreground, surface(count));
const centers = [center(title), center(count)];
const rowHeight = row.getBoundingClientRect().height;
const borderless = ['Top', 'Right', 'Bottom', 'Left'].every(side =>
  parseFloat(style['border' + side + 'Width']) === 0);
const unboxed = borderless && (fill[3] === 0 || same(fill, behind));
const saw = {state, text: count.innerText.trim(), rowHeight, centers, unboxed, contrast,
  foreground, behind};
return {ok: state === want && (!selected || !hovered) && !row.querySelector('[data-role=unread]') &&
  saw.text === '1 decision' && rowHeight > 0 && rowHeight <= (row.querySelector('[data-role=waits]') ? 56 : 38) &&
  centers.every(value => value !== null) && Math.abs(centers[0] - centers[1]) <= 4 &&
  unboxed && contrast >= 4.5 && same(foreground, token(want === 'normal' ? 'need' : 'ink')),
  saw};
";

const CARD_READY: &str = r"
const slug = document.querySelector('[data-panel=topic]')?.dataset.slug;
const current = document.querySelector('[data-role=side-row][aria-current=true]')?.dataset.slug;
return {ok: slug === 'pc-choice' && current === slug, saw: {slug, current}};
";

fn record(failures: &mut Vec<String>, result: Checked, name: &'static str, cell: Cell) {
    match result {
        Ok(()) => ok(name, cell),
        Err(failed) => failures.push(format!(
            "web-smoke FAILED at {} ({}): {}",
            failed.check,
            cell.name(),
            failed.detail
        )),
    }
}

fn move_pointer(tab: &mut Tab, x: i64, y: i64) {
    tab.call(
        "Input.dispatchMouseEvent",
        Value::obj([
            ("type", Value::str("mouseMoved")),
            ("x", Value::Num(x)),
            ("y", Value::Num(y)),
        ]),
    );
}

fn shots(tab: &mut Tab, out: Option<&Path>, view: &str, failed: bool) -> Checked {
    let Some(dir) = out.map(|path| path.join("pc-frame").join(view)) else {
        return Ok(());
    };
    std::fs::create_dir_all(&dir).map_err(|error| Failed::new(SETUP, error.to_string()))?;
    for (width, height) in [(1440, 900), (WINDOW.width, WINDOW.height)] {
        for dark in [true, false] {
            let cell = Cell {
                width,
                height,
                dark,
            };
            tab.view(cell);
            tab.shot(Some(&dir), cell, failed)
                .map_err(|error| Failed::new(SETUP, error))?;
        }
    }
    tab.view(WINDOW);
    Ok(())
}

fn all_panel(tab: &mut Tab, failures: &mut Vec<String>, out: Option<&Path>) -> Checked {
    for (name, body) in [
        ("pc-all-order", ORDER),
        ("pc-decision-question", CHOICE),
        ("pc-search-inset", SEARCH),
        ("pc-decision-link-size", LINK),
        ("pc-new-topic-preview", PREVIEW),
    ] {
        record(failures, tab.holds(name, body, ""), name, WINDOW);
    }
    for dark in [true, false] {
        let cell = Cell { dark, ..WINDOW };
        tab.view(cell);
        for (name, body, want) in [
            ("pc-scrollbars", SCROLLBARS, ""),
            ("pc-disabled-actions", DISABLED, cell.scheme()),
            ("pc-count-normal", COUNT, "normal"),
        ] {
            let script = format!("{COLORS}{body}");
            record(failures, tab.holds(name, &script, want), name, cell);
        }
    }
    tab.view(WINDOW);
    shots(tab, out, "all", !failures.is_empty())?;

    let narrow = Cell {
        width: 360,
        height: 740,
        ..WINDOW
    };
    tab.view(narrow);
    tab.click_selector(SETUP, "button[data-role=view-panel]")?;
    let link = "pc-decision-link-size";
    record(failures, tab.holds(link, LINK, ""), link, narrow);
    tab.view(WINDOW);

    tab.click_selector(SETUP, ".new-topic [data-field=title]")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str("Review the agenda"))]),
    );
    let preview = "pc-new-topic-preview";
    let expected = "#review-the-agenda new Review the agenda";
    record(
        failures,
        tab.holds(preview, PREVIEW, expected),
        preview,
        WINDOW,
    );
    Ok(())
}

fn side_count(tab: &mut Tab, failures: &mut Vec<String>, out: Option<&Path>) -> Checked {
    let script = format!("{COLORS}{COUNT}");
    let spot = tab.verdict(SETUP, SPOT_SELECTOR, CHOICE_ROW)?;
    let (Some(Value::Num(x)), Some(Value::Num(y))) = (spot.get("x"), spot.get("y")) else {
        return Err(Failed::new(
            SETUP,
            format!("no hover spot: {}", spot.render()),
        ));
    };
    for dark in [true, false] {
        let cell = Cell { dark, ..WINDOW };
        tab.view(cell);
        move_pointer(tab, *x, *y);
        let name = "pc-count-hover";
        record(failures, tab.holds(name, &script, "hover"), name, cell);
    }

    tab.click_selector(SETUP, CHOICE_ROW)?;
    tab.until(SETUP, CARD_READY, "", PAGE_WAIT)?;
    move_pointer(tab, 500, 200);
    for dark in [true, false] {
        let cell = Cell { dark, ..WINDOW };
        tab.view(cell);
        let name = "pc-count-selected";
        record(failures, tab.holds(name, &script, "selected"), name, cell);
    }
    tab.view(WINDOW);
    shots(tab, out, "needs", !failures.is_empty())
}

pub(super) fn check_pc(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    ae::store::open(&rig.dir)
        .append_memo(
            b"2026-11-28T10:00:00Z\ttui\ttopic-pc-choice\ttitle: Meeting window | state: moving\n\
              2026-11-28T10:01:00Z\ttui\ttopic-pc-plain\ttitle: Weekly review | state: moving\n",
        )
        .unwrap_or_else(|error| panic!("publish slice C topics: {error}"));
    board(&rig, DECISIONS);
    let listener = start_listener(&rig.scratch);
    let mut failures = Vec::new();
    let ran = (|| {
        tab.view(WINDOW);
        drop(tab.eval("window.__aeStale = 1"));
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new(SETUP, error));
        }
        tab.until(SETUP, READY, "", PAGE_WAIT)?;
        tab.until(SETUP, ALL_READY, "", PAGE_WAIT)?;
        move_pointer(tab, 500, 200);
        ok(SETUP, WINDOW);
        all_panel(tab, &mut failures, out)?;
        side_count(tab, &mut failures, out)?;

        tab.click_selector(SETUP, "button[data-role=side-all]")?;
        board(&rig, PLAIN);
        tab.until(SETUP, PLAIN_READY, "", PAGE_WAIT)?;
        let name = "pc-decision-plain";
        record(&mut failures, tab.holds(name, PLAIN_TEXT, ""), name, WINDOW);
        Ok(())
    })();
    let ran = super::stage_end(tab, "pc-census", listener.addr(), ran);
    listener.shutdown();
    if let Err(failed) = ran {
        failures.push(format!(
            "web-smoke FAILED at {} (slice C): {}",
            failed.check, failed.detail
        ));
    }
    (!failures.is_empty()).then(|| failures.join("\n"))
}
