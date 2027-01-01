//! The desktop frame and the colour safety of the intermediate restyle.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::{Cell, Checked, Failed, PAGE_WAIT, Rig, Tab, Value, ok, smoke_rig, start_listener};

pub(super) const CELL: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};
const SETUP: &str = "rs-r1-fixture";
const CONVERSATION: &str = "0199c0de-7321-4890-abcd-ef0123456789";
pub(super) const TOPIC: &str = "[data-role=side-row][data-slug=rs-moving]";
pub(super) const ALL: &str = "[data-role=side-all]";
const CARD: &str = "[data-panel=topic][data-slug=rs-moving]";
const WALK: &str = ".revisit button.rv-walk";

pub(super) fn seed(rig: &Rig, opened: i64) -> PathBuf {
    ae::store::open(&rig.dir)
        .append_memo(
            b"2026-11-28T09:59:00Z\ttui\ttopic-rs-moving\ttitle: Earlier frame | state: moving\n\
              2026-11-28T10:00:00Z\ttui\ttopic-rs-moving\ttitle: Frame fixture | state: moving\n\
              2026-11-28T10:01:00Z\ttui\ttopic-rs-decide\ttitle: Publish the minutes | state: moving\n\
              2026-11-28T10:02:00Z\ttui\ttopic-rs-quiet\ttitle: Earlier minutes | state: quiet | what: Read the draft\n",
        )
        .unwrap_or_else(|error| panic!("publish restyle topics: {error}"));
    let items = ae::desk::parse_input(
        b"DECIDE\nD91 | What is our meeting time? 1) Morning 2) Evening (recommend 2)\n\
          D92 | Shall we publish the minutes? #rs-decide\n",
    )
    .unwrap_or_else(|error| panic!("parse restyle board: {error}"));
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(opened),
        "tui",
    )
    .unwrap_or_else(|error| panic!("publish restyle board: {error}"));

    let home = rig.scratch.join("claude-rs");
    let project = home.join("projects/rs");
    std::fs::create_dir_all(&project)
        .unwrap_or_else(|error| panic!("create restyle transcript directory: {error}"));
    ae::meta::rewrite(&rig.dir, "harness_session.main", Some(CONVERSATION))
        .unwrap_or_else(|error| panic!("publish restyle conversation: {error:?}"));
    ae::meta::rewrite(&rig.dir, "config_home.main", home.to_str())
        .unwrap_or_else(|error| panic!("publish restyle transcript home: {error:?}"));
    let transcript = project.join(format!("{CONVERSATION}.jsonl"));
    std::fs::write(
        &transcript,
        concat!(
            r##"{"type":"user","timestamp":"2037-11-28T20:15:00Z","message":{"role":"user","content":"#rs-moving Please check https://example.invalid/owner"}}"##,
            "\n",
            r##"{"type":"assistant","timestamp":"2037-11-28T20:16:00Z","message":{"role":"assistant","content":[{"type":"text","text":"#rs-moving Notes at https://example.invalid/agent"}]}}"##,
            "\n",
        ),
    )
    .unwrap_or_else(|error| panic!("write restyle transcript: {error}"));
    transcript
}

pub(super) fn add_unread(transcript: &Path) {
    let turn = concat!(
        r##"{"type":"assistant","timestamp":"2037-11-28T20:17:00Z","message":{"role":"assistant","content":[{"type":"text","text":"#rs-moving A new transcript turn"}]}}"##,
        "\n",
    );
    std::fs::OpenOptions::new()
        .append(true)
        .open(transcript)
        .unwrap_or_else(|error| panic!("open restyle transcript: {error}"))
        .write_all(turn.as_bytes())
        .unwrap_or_else(|error| panic!("append restyle transcript turn: {error}"));
}

pub(super) const READY: &str = r"
const found = ['[data-panel=all] .row', '[data-role=fleet]', '[data-role=version]',
  '.composer textarea', '.msg.you .bub a', '.msg.k-assistant .bub a',
  '[data-item=D91] [data-recommended]:enabled', '[data-item=D92] .link'].map(s =>
  [s, !!document.querySelector(s)]);
return {ok: found.every(([, exists]) => exists), saw: found};
";

const OBSERVE: &str = r"
const get = selector => document.querySelector(selector);
const css = (node, part) => getComputedStyle(node, part);
const rgb = (raw = '') => {
  const match = raw.match(/^rgba?\(([^)]+)\)$/);
  if (!match) return null;
  const color = match[1].split(/,\s*/).map(Number);
  if (color.length === 3) color.push(1);
  return color.length === 4 && color.every(Number.isFinite) ? color : null;
};
const over = (front, back, opacity = front[3]) => front.slice(0, 3)
  .map((value, i) => value * opacity + back[i] * (1 - opacity));
const lit = color => color.slice(0, 3).map(n => n / 255)
  .map(n => n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4)
  .reduce((sum, value, i) => sum + value * [0.2126, 0.7152, 0.0722][i], 0);
const contrast = (front, back) => {
  if (!front || !back) return 0;
  const x = lit(front), y = lit(back);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
};
// Composite the path from the browser canvas down to the observed element.
// Element opacity applies to its text and its whole subtree as one group.
const painted = (node, front) => {
  const layers = [];
  for (let item = node; item; item = item.parentElement) {
    const style = css(item);
    const fill = rgb(style.backgroundColor);
    if (!fill || style.backgroundImage !== 'none' || style.filter !== 'none') return 0;
    layers.push([fill, Number(style.opacity)]);
  }
  if (!front) return 0;
  const pixel = foreground => {
    const visit = (i, under) => {
      if (i < 0) return foreground ? over(front, under) : under;
      const [fill, opacity] = layers[i];
      return over(visit(i - 1, over(fill, under)), under, opacity);
    };
    return visit(layers.length - 1, [255, 255, 255]);
  };
  return contrast(pixel(true), pixel(false));
};
const sample = (selector, property = 'color', part) => {
  const node = get(selector);
  if (!node || node.getClientRects().length === 0) return {selector, ratio: 0};
  const value = css(node, part)[property];
  return {selector, value, ratio: painted(node, rgb(value))};
};
const measured = (samples, minimum) => samples.every(({ratio}) => ratio >= minimum);
const ring = node => {
  const style = css(node);
  const field = parseFloat(style.outlineOffset) > 0 ? node.parentElement : node;
  return {width: style.outlineStyle === 'none' ? '0px' : style.outlineWidth,
    color: style.outlineColor, shadow: style.boxShadow,
    ratio: painted(field, rgb(style.outlineColor))};
};
const focused = (node, read) => {
  if (!node) return {focused: false};
  node.focus({focusVisible: true, preventScroll: true});
  const result = {focused: document.activeElement === node && node.matches(':focus-visible'), ...read()};
  node.blur();
  return result;
};
const noHalo = style => style?.shadow === 'none';
const legibleRing = style => parseFloat(style?.width) > 0 && style.ratio >= 3;
const controlRing = style => style?.width === '2px' && noHalo(style) && legibleRing(style);
const focusRing = selector => {
  const node = get(selector);
  return {selector, ...focused(node, () => ring(node))};
};
const focusColor = result => result.focused && legibleRing(result);
const composerButton = selector => {
  const button = get(selector);
  const result = focused(button, () => ({button: ring(button), bar: ring(get('[data-role=composer-bar]'))}));
  return {...result, ok: result.focused && controlRing(result.button) &&
    result.bar?.width === '1px' && noHalo(result.bar) && legibleRing(result.bar)};
};
";

const FRAME: &str = r"
const dark = want === 'dark';
const read = dark ? 'rgb(43, 43, 43)' : 'rgb(255, 255, 255)';
const rail = dark ? 'rgb(49, 51, 53)' : 'rgb(247, 248, 250)';
const selection = dark ? 'rgb(53, 70, 91)' : 'rgb(219, 231, 246)';
const [left, panel, chat, composer, selected] = ['.left', '.allp', '.chat', '.composer',
  '[data-role=side-all][aria-current=true]'].map(get);
const fills = [left, panel, chat, composer, selected].map(node => node && css(node).backgroundColor);
const borders = [[left, 'Right'], [panel, 'Left'], [selected, 'Left']]
  .map(([node, side]) => node && css(node)['border' + side + 'Width']);
const widths = [left, chat, panel].map(node => node?.getBoundingClientRect().width ?? 0);
const standing = get('[data-role=standing]');
const standingSmall = ['[data-role=version]', '[data-role=fleet]'].map(selector =>
  css(standing.querySelector(selector)).fontSize);
const saw = {fills, borders, widths, standingSmall};
return {ok: matchMedia('(prefers-color-scheme: dark)').matches === dark &&
  JSON.stringify(fills) === JSON.stringify([rail, rail, read, read, selection]) &&
  borders.every(width => width === '0px') && widths.every(width => width > 0) &&
  standingSmall.every(size => size === '12.5px'), saw};
";

const TYPE: &str = r"
const roots = [...document.querySelectorAll('.left, .allp > .grp, .allp > .row, .allp > input')];
const labels = roots.flatMap(node => [node, ...node.querySelectorAll('*')]);
labels.push(get('.composer textarea'));
const sizes = [...new Set(labels.filter(node => node.getClientRects().length &&
  (node.matches('input, textarea') || [...node.childNodes].some(child =>
    child.nodeType === Node.TEXT_NODE && child.textContent.trim())))
  .map(node => css(node).fontSize))].sort();
const headings = [...document.querySelectorAll('.side-head, .sg, .sg-fold, .allp .grp')]
  .map(node => [node.innerText.trim(), css(node).textTransform, css(node).letterSpacing]);
const numerals = ['.standing', '.sg span', '.allp .grp', '.row .meta', '.tab .n']
  .map(selector => [selector, css(get(selector)).fontVariantNumeric]);
const saw = {sizes, headings, numerals};
return {ok: sizes.length <= 6 && ['12.5px', '14px', '15px'].every(size => sizes.includes(size)) &&
  headings.some(([name]) => name.startsWith('Needs you')) &&
  headings.some(([name]) => name.startsWith('All topics')) &&
  headings.every(([, casing, tracking]) => casing === 'none' &&
    (tracking === 'normal' || tracking === '0px')) &&
  numerals.every(([, style]) => style.includes('tabular-nums')), saw};
";

const PALETTE: &str = r"
// Resolve the design's named pairs in the browser, independently of their use in widgets.
const pairs = [
  ['strong', ['read', 'rail', 'accent-soft', 'you']],
  ['ink', ['read', 'rail', 'you', 'need-soft', 'accent-soft']],
  ['mute', ['read', 'rail', 'raise', 'soft']],
  ['link', ['read', 'rail', 'need-soft']],
  ['on-accent', ['accent']],
  ['need', ['read', 'rail']],
  ['edge', ['read', 'rail', 'raise'], 3],
  ['focus', ['read', 'rail'], 3],
  ['live', ['rail', 'accent-soft'], 3],
];
const probe = document.createElement('i');
probe.style.position = 'absolute';
probe.style.visibility = 'hidden';
document.body.append(probe);
const saw = pairs.flatMap(([ink, fills, minimum = 4.5]) => fills.map(fill => {
  probe.style.color = `var(--${ink})`;
  probe.style.backgroundColor = `var(--${fill})`;
  const style = css(probe);
  return {ink, fill, minimum, ratio: contrast(rgb(style.color), rgb(style.backgroundColor))};
}));
probe.remove();
return {ok: saw.every(({ratio, minimum}) => ratio >= minimum), saw};
";

const LIVE_CONTRAST: &str = r"
const texts = ['.side-head', '.sg', '[data-group=needs] .sg', '[data-role=side-all] .tl',
  '[data-slug=rs-moving] .tl', '[data-slug=rs-moving] .n', '[data-role=decisions]',
  '[data-role=version]', '[data-role=fleet]', '.allp .grp', '.allp .grp.need',
  '.allp .row .nm', '.allp .row .ln', '.allp .row .meta', '[data-item=D92] .link',
  '[data-item=D91] .dq-choice:not([data-recommended]) span',
  '[data-item=D91] [data-recommended] span', '[data-item=D91] .dq-rec',
  '.msg.you .bub', '.msg.you .bub a', '.msg.k-assistant .bub', '.msg.k-assistant .bub a',
  '.composer .send:disabled', '.new-topic button[data-action=new-topic]:disabled'];
const samples = texts.map(selector => sample(selector));
samples.push(sample('.allp input[type=search]', 'color', '::placeholder'));
samples.push(sample('.composer textarea', 'color', '::placeholder'));
const marker = sample('[data-slug=rs-moving] .dot', 'backgroundColor');
// The dot itself has a fill, so its contrast is against the row, not its own fill.
const moving = painted(get('[data-slug=rs-moving]'), rgb(marker.value));
return {ok: measured(samples, 4.5) && moving >= 3, saw: {samples, moving}};
";

const FOCUS: &str = r"
const halo = style => !style.shadow.includes('inset') &&
  (style.shadow.match(/-?[\d.]+px/g) || []).join(' ') === '0px 0px 0px 3px';
const controls = ['[data-role=side-all]', '.sg-fold', '.allp .row', '[data-item=D92] .link',
  '.msg.you .bub a'];
const preserveShape = ['[data-item=D91] [data-action=talk]', '.new-topic input[data-field=title]'];
const pending = preserveShape.map(focusRing);
const buttons = controls.map(focusRing);
const search = focusRing('.allp input[type=search]');
const textarea = get('.composer textarea');
const bar = get('[data-role=composer-bar]');
const draft = focused(textarea, () => ({bar: ring(bar), self: ring(textarea)}));
const ok = buttons.every(result => result.focused && controlRing(result)) &&
  pending.every(focusColor) && focusColor(search) && search.width === '1px' && halo(search) &&
  draft.focused && draft.bar.width === '1px' && halo(draft.bar) && legibleRing(draft.bar) &&
  draft.self.width === '0px' && noHalo(draft.self);
return {ok, saw: {buttons, pending, search, draft}};
";

const CARD_FOCUS: &str = r"
const saw = ['[data-panel=topic] [data-action=pin]', '[data-panel=topic] .hist-box > summary']
  .map(focusRing);
return {ok: saw.every(focusColor), saw};
";

const WALK_FOCUS: &str = r"
const saw = focusRing('.walk input.reason');
return {ok: focusColor(saw), saw};
";

const IDLE: &str = r"
const composer = get('.composer');
const draft = get('.composer textarea');
const height = composer.getBoundingClientRect().height;
const lineHeight = parseFloat(css(draft).lineHeight);
const minimum = parseFloat(css(draft).minHeight);
const saw = {width: innerWidth, height, lineHeight, minimum, draft: draft.value};
return {ok: innerWidth === 1588 && height > 0 && height <= 100 && draft.value === '' &&
  Math.abs(lineHeight / parseFloat(css(draft).fontSize) - 1.5) < 0.01 &&
  Math.abs(minimum - (lineHeight + 12)) < 0.5, saw};
";

const HOVER: &str = r"
const row = get('.allp .row:hover');
const text = row?.querySelector('.meta');
const shade = want === 'dark' ? 'rgb(57, 60, 63)' : 'rgb(236, 239, 243)';
const fill = row && css(row).backgroundColor;
const ratio = text ? painted(text, rgb(css(text).color)) : 0;
return {ok: fill === shade && ratio >= 4.5, saw: {fill, ratio}};
";

const SELECTED: &str = r"
const tab = '[data-role=side-row][data-slug=rs-moving][aria-current=true][data-pinned]';
const star = sample(tab + ' .tl', 'color', '::before');
const content = get(tab) ? css(get(tab + ' .tl'), '::before').content : null;
const title = sample(tab + ' .tl');
const fill = get(tab + ' .dot') ? css(get(tab + ' .dot')).backgroundColor : null;
const moving = fill ? painted(get(tab), rgb(fill)) : 0;
const chip = sample('[data-role=tag-chip] .tag-name');
const buttonFocus = composerButton('.composer [data-action=untag]:enabled');
return {ok: !!content && content.includes('★') && measured([star, title, chip], 4.5) &&
  moving >= 3 && buttonFocus.ok, saw: {star, content, title, moving, chip, buttonFocus}};
";

const SEND: &str = r"
const text = sample('.composer .send:enabled');
const buttonFocus = composerButton('.composer .send:enabled');
return {ok: text.ratio >= 4.5 && buttonFocus.ok, saw: {text, buttonFocus}};
";

const DISABLED: &str = r"
const tests = [sample('[data-role=standing] .st-need'),
  sample('[data-item=D91] [data-recommended]:disabled span'),
  sample('[data-item=D91] .dq-choice:not([data-recommended]):disabled span'),
  sample('[data-item=D91] .dq-choice:disabled .dq-rec')];
// Every option of the disabled decision, the recommended one too: no fill, a
// --line border and --mute text, as a disabled Send, Ask or Answer. The text
// is what its spans paint: the label, and the recommended option's marker.
const probe = document.createElement('i');
document.body.append(probe);
const resolve = name => {
  probe.style.color = `var(--${name})`;
  return css(probe).color;
};
const line = resolve('line'), mute = resolve('mute');
probe.remove();
const behind = node => {
  for (let item = node; item; item = item.parentElement) {
    const fill = rgb(css(item).backgroundColor);
    if (fill && fill[3] === 1) return fill;
  }
  return [255, 255, 255, 1];
};
const choices = [...document.querySelectorAll('[data-item=D91] .dq-choice')].map(node => {
  const style = css(node), fill = rgb(style.backgroundColor);
  return {recommended: node.matches('[data-recommended]'), disabled: node.matches(':disabled'),
    opacity: style.opacity, fill: style.backgroundColor, image: style.backgroundImage,
    clear: !!fill && (fill[3] === 0 || fill.join() === behind(node.parentElement).join()),
    border: ['Top', 'Right', 'Bottom', 'Left'].map(side => [style['border' + side + 'Style'],
      style['border' + side + 'Width'], style['border' + side + 'Color']]),
    color: style.color, inks: [...node.querySelectorAll('span')].map(span => css(span).color)};
});
const plain = choices.length >= 2 && choices.some(choice => choice.recommended) &&
  choices.every(choice => choice.disabled && choice.opacity === '1' && choice.clear &&
    choice.image === 'none' && choice.color === mute &&
    choice.inks.length === (choice.recommended ? 2 : 1) && choice.inks.every(ink => ink === mute) &&
    choice.border.every(([kind, width, color]) => kind === 'solid' && parseFloat(width) > 0 &&
      color === line));
return {ok: measured(tests, 4.5) && plain, saw: {tests, line, mute, choices}};
";

const WALK_DISABLED: &str = r"
const tests = [sample('.walk button[data-walk=keep]:disabled'),
  sample('.walk button[data-walk=keep]:disabled small')];
return {ok: measured(tests, 4.5), saw: tests};
";

fn check(tab: &mut Tab, name: &'static str, body: &str, cell: Cell, failures: &mut Vec<String>) {
    let script = format!("{OBSERVE}{body}");
    match tab.holds(name, &script, cell.scheme()) {
        Ok(()) => ok(name, cell),
        Err(failed) => failures.push(format!(
            "web-smoke FAILED at {} ({}): {}",
            failed.check,
            cell.name(),
            failed.detail
        )),
    }
}

pub(super) fn ready(tab: &mut Tab, predicate: &str, selector: &str) -> Checked {
    tab.until(SETUP, predicate, selector, PAGE_WAIT).map(drop)
}

fn expect_selector(tab: &mut Tab, selector: &str) -> Checked {
    ready(
        tab,
        "return {ok: !!document.querySelector(want), saw: want};",
        selector,
    )
}

fn pointer(tab: &mut Tab, x: Value, y: Value) {
    tab.call(
        "Input.dispatchMouseEvent",
        Value::obj([("type", Value::str("mouseMoved")), ("x", x), ("y", y)]),
    );
}

fn point_at_row(tab: &mut Tab) -> Checked {
    let point = tab.verdict(SETUP, super::SPOT_SELECTOR, ".allp .row")?;
    let coord = |key| {
        point
            .get(key)
            .cloned()
            .ok_or_else(|| Failed::new(SETUP, format!("missing hover point {key}")))
    };
    pointer(tab, coord("x")?, coord("y")?);
    expect_selector(tab, ".allp .row:hover")
}

fn all_panel(tab: &mut Tab, out: Option<&Path>, failures: &mut Vec<String>) -> Checked {
    let pictures = out.map(|path| path.join("rs-r1"));
    if let Some(dir) = &pictures {
        std::fs::create_dir_all(dir).map_err(|error| Failed::new(SETUP, error.to_string()))?;
    }
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        let before = failures.len();
        for (name, body) in [
            ("rs-r1-frame", FRAME),
            ("rs-r1-type", TYPE),
            ("rs-r1-palette", PALETTE),
            ("rs-r1-text-contrast", LIVE_CONTRAST),
            ("rs-r1-focus", FOCUS),
            ("rs-r1-idle-composer", IDLE),
        ] {
            check(tab, name, body, cell, failures);
        }
        tab.shot(pictures.as_deref(), cell, failures.len() > before)
            .map_err(|error| Failed::new(SETUP, error))?;
        point_at_row(tab)?;
        check(tab, "rs-r1-hover", HOVER, cell, failures);
        pointer(tab, Value::Num(550), Value::Num(50));
        tab.eval("document.querySelector('.allp').scrollTop = 0")
            .map_err(|error| Failed::new(SETUP, error))?;
    }
    Ok(())
}

fn topic_panel(tab: &mut Tab, failures: &mut Vec<String>) -> Checked {
    tab.click_selector(SETUP, TOPIC)?;
    expect_selector(tab, CARD)?;
    tab.click_selector(SETUP, "[data-panel=topic] [data-action=pin]")?;
    expect_selector(
        tab,
        "[data-role=side-row][data-slug=rs-moving][data-pinned]",
    )?;
    pointer(tab, Value::Num(550), Value::Num(50));
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        check(tab, "rs-r1-selected-topic", SELECTED, cell, failures);
        check(tab, "rs-r1-card-focus", CARD_FOCUS, cell, failures);
    }
    tab.click_selector(SETUP, ".composer textarea")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str("Restyle focus fixture"))]),
    );
    expect_selector(tab, ".composer .send:enabled")?;
    pointer(tab, Value::Num(550), Value::Num(50));
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        check(tab, "rs-r1-send", SEND, cell, failures);
    }
    Ok(())
}

fn stopped(tab: &mut Tab, rig: &Rig, failures: &mut Vec<String>) -> Checked {
    let missing = rig.scratch.join("rs-missing-socket");
    ae::meta::rewrite(&rig.dir, "tmux_server_kind", Some("socket"))
        .unwrap_or_else(|error| panic!("publish restyle stopped selector kind: {error:?}"));
    ae::meta::rewrite(&rig.dir, "tmux_server", missing.to_str())
        .unwrap_or_else(|error| panic!("publish restyle stopped selector: {error:?}"));
    expect_selector(tab, "[data-item=D91] .dq-choice:disabled")?;
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        check(tab, "rs-r1-disabled", DISABLED, cell, failures);
    }
    tab.click_selector(SETUP, WALK)?;
    expect_selector(tab, ".walk button[data-walk=keep]:disabled")?;
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        check(tab, "rs-r1-walk-disabled", WALK_DISABLED, cell, failures);
    }
    Ok(())
}

fn walk_focus(tab: &mut Tab, failures: &mut Vec<String>) -> Checked {
    tab.click_selector(SETUP, ALL)?;
    tab.click_selector(SETUP, WALK)?;
    expect_selector(tab, ".walk button[data-walk=close]:enabled")?;
    tab.click_selector(SETUP, ".walk button[data-walk=close]")?;
    expect_selector(tab, ".walk input.reason")?;
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        check(tab, "rs-r1-walk-focus", WALK_FOCUS, cell, failures);
    }
    tab.click_selector(SETUP, ".walk button.w-stop")
}

pub(super) fn check_rs(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    let transcript = seed(&rig, 1_795_000_000);
    let listener = start_listener(&rig.scratch);
    let mut failures = Vec::new();
    let result = (|| {
        tab.view(CELL);
        drop(tab.eval("window.__aeStale = 1"));
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new(SETUP, error));
        }
        ready(tab, READY, "")?;
        add_unread(&transcript);
        expect_selector(tab, "[data-slug=rs-moving] [data-role=unread]")?;
        pointer(tab, Value::Num(550), Value::Num(50));
        all_panel(tab, out, &mut failures)?;
        topic_panel(tab, &mut failures)?;
        walk_focus(tab, &mut failures)?;
        stopped(tab, &rig, &mut failures)
    })();
    let result = super::stage_end(tab, "rs-census", listener.addr(), result);
    listener.shutdown();
    if let Err(failed) = result {
        failures.push(format!(
            "web-smoke FAILED at {} (R1): {}",
            failed.check, failed.detail
        ));
    }
    (!failures.is_empty()).then(|| failures.join("\n"))
}
