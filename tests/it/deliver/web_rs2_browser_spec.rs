//! The stream, composer and delivery receipts of the second restyle slice.

use std::path::Path;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, Rig, SEND_WAIT, Tab, Value, ok, smoke_rig, start_listener,
};

const CELL: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};
const SETUP: &str = "rs-r2-fixture";
const CONVERSATION: &str = "0199c0de-7322-4890-abcd-ef0123456789";
const FIELD: &str = ".composer textarea";
const SEND: &str = ".composer .send:enabled";
const DRAFT: &str = "Please confirm the revised chat layout.";

fn seed(rig: &Rig) -> Checked {
    let home = rig.scratch.join("claude-rs2");
    let project = home.join("projects/rs2");
    std::fs::create_dir_all(&project)
        .map_err(|error| Failed::new(SETUP, format!("create transcript directory: {error}")))?;
    for (key, value) in [
        ("harness_session.main", Some(CONVERSATION)),
        ("config_home.main", home.to_str()),
    ] {
        ae::meta::rewrite(&rig.dir, key, value)
            .map_err(|error| Failed::new(SETUP, format!("rewrite {key}: {error:?}")))?;
    }
    std::fs::write(
        project.join(format!("{CONVERSATION}.jsonl")),
        concat!(
            r##"{"type":"user","timestamp":"2037-11-27T12:00:00Z","message":{"role":"user","content":"#calm Please check https://example.invalid/owner"}}"##,
            "\n",
            r##"{"type":"assistant","timestamp":"2037-11-28T12:00:00Z","message":{"role":"assistant","content":[{"type":"text","text":"#calm The report is at https://example.invalid/agent"}]}}"##,
            "\n",
        ),
    )
    .map_err(|error| Failed::new(SETUP, format!("write transcript: {error}")))?;
    ae::store::open(&rig.dir)
        .append_event(concat!(
            r#"{"ts":"2037-11-28T12:01:00Z","actor":"watchdog","action":"chat","summary":"R2 system fixture"}"#,
            "\n",
            r#"{"ts":"2037-11-28T12:02:00Z","actor":"tui","action":"state","ref":"waiting-user","summary":"R2 decision fixture"}"#,
            "\n",
        ))
        .map_err(|error| Failed::new(SETUP, format!("publish chat journal: {error}")))
}

const READY: &str = r"
const selectors = ['.msg.k-assistant[data-tags=calm] .bub a', '.msg.you.k-pane[data-tags=calm] .bub a',
  '.msg.system.k-said .bub', '.msg.k-card .bub', '.stream .gap', '.composer textarea'];
const seen = selectors.map(selector => [selector, document.querySelector(selector)?.textContent]);
return {ok: window.__aeStale === undefined && seen.every(([, value]) => typeof value === 'string') &&
  seen[2][1].includes('R2 system fixture') && seen[3][1].includes('R2 decision fixture') &&
  document.querySelectorAll('.stream .day').length >= 2, saw: seen};
";

const OBSERVE: &str = r"
const get = selector => document.querySelector(selector);
const css = (node, pseudo) => getComputedStyle(node, pseudo);
const rect = node => node.getBoundingClientRect();
const rgb = value => value.match(/[\d.]+/g)?.map(Number) ?? [];
const luminance = value => rgb(value).slice(0, 3).map(channel => channel / 255)
  .map(channel => channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4)
  .reduce((sum, channel, index) => sum + channel * [0.2126, 0.7152, 0.0722][index], 0);
const contrast = (a, b) => {
  const first = luminance(a), second = luminance(b);
  return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
};
const fill = node => {
  for (let layer = node; layer; layer = layer.parentElement) {
    const value = css(layer).backgroundColor;
    if (rgb(value).length === 3) return value;
    if (rgb(value)[3] !== 0) return '';
  }
  return '';
};
const against = (ink, surface) => surface && rgb(ink).length === 3 ? contrast(ink, surface) : 0;
const text = node => against(css(node).color, fill(node));
const borders = style => ['Top', 'Right', 'Bottom', 'Left'].map(side => style['border' + side + 'Width']);
const bare = style => borders(style).every(width => width === '0px') && style.boxShadow === 'none' &&
  style.backgroundImage === 'none';
const near = (one, other) => Math.abs(one - other) <= 1;
const contentLeft = node => rect(node).left + parseFloat(css(node).borderLeftWidth) +
  parseFloat(css(node).paddingLeft);
const resolve = name => {
  const probe = document.createElement('span');
  probe.style.color = 'var(--' + name + ')';
  document.body.append(probe);
  const color = css(probe).color;
  probe.remove();
  return color;
};
";

const TURNS: &str = r"
const agent = get('.msg.k-assistant[data-tags=calm] .bub');
const owner = get('.msg.you.k-pane[data-tags=calm] .bub');
const system = get('.msg.system.k-said .bub');
const byline = agent.parentElement.querySelector('.who');
const reading = fill(get('.chat'));
const turn = node => {
  const style = css(node);
  const link = node.querySelector('a');
  return {fill: fill(node), bare: bare(style), border: borders(style),
    wrapperBare: bare(css(node.parentElement)), wrapperBorder: borders(css(node.parentElement)),
    radius: style.borderTopLeftRadius,
    text: text(node), link: link ? text(link) : 0, linkInk: link && css(link).color,
    right: rect(node).right};
};
const saw = {reading, agent: turn(agent), system: turn(system), owner: turn(owner),
  agentName: css(byline.querySelector('b')).fontSize, when: css(byline).fontSize,
  numerals: css(byline).fontVariantNumeric, barRight: rect(get('.composer .bar')).right};
return {ok: [saw.agent, saw.system].every(item =>
    item.bare && item.wrapperBare && item.fill === reading && item.text >= 4.5) &&
  saw.agent.link >= 4.5 && saw.agent.linkInk === resolve('link') &&
  saw.owner.fill === resolve('you') && saw.owner.fill !== reading && saw.owner.radius === '10px' &&
  saw.owner.text >= 4.5 && saw.owner.link >= 4.5 && saw.owner.linkInk === resolve('strong') &&
  near(saw.owner.right, saw.barRight) && saw.agentName === '14px' && saw.when === '12.5px' &&
  saw.numerals.includes('tabular-nums'), saw};
";

const DAY: &str = r#"
const rule = (day, pseudo) => {
  const style = css(day, pseudo);
  return {content: style.content, width: parseFloat(style.width), height: style.height,
    fill: style.backgroundColor};
};
const days = [...document.querySelectorAll('.stream .day')].map(day => {
  const label = document.createRange();
  label.selectNodeContents(day);
  const phrase = label.getBoundingClientRect(), box = rect(day);
  return {name: day.textContent.trim(), size: css(day).fontSize, color: css(day).color,
    contrast: text(day), centered: near(phrase.left + phrase.width / 2, box.left + box.width / 2),
    rules: ['::before', '::after'].map(pseudo => rule(day, pseudo))};
});
const gap = get('.stream .gap');
const saw = {days, gap: {size: css(gap).fontSize, color: css(gap).color, bare: bare(css(gap)),
  contrast: text(gap)}};
const mute = resolve('mute'), stroke = resolve('line');
return {ok: days.length >= 2 && days.every(day => day.name && day.size === '12.5px' &&
  day.color === mute && day.contrast >= 4.5 && day.centered && day.rules.every(line =>
    line.content === '""' && line.width > 0 && line.height === '1px' && line.fill === stroke)) &&
  saw.gap.size === '12.5px' && saw.gap.color === mute && saw.gap.bare &&
  saw.gap.contrast >= 4.5, saw};
"#;

const DECISION: &str = r"
const card = get('.msg.k-card .bub');
const style = css(card);
const saw = {fill: fill(card), text: text(card), radius: style.borderTopLeftRadius,
  border: borders(style), mark: style.boxShadow};
return {ok: saw.fill === resolve('need-soft') && saw.text >= 4.5 && saw.radius === '6px' &&
  saw.border.every(width => width === '0px') && saw.mark.includes('inset') &&
  saw.mark.includes(resolve('need')) && (saw.mark.match(/-?[\d.]+px/g) ?? []).join(' ') === '2px 0px 0px 0px',
  saw};
";

const COMPOSER: &str = r"
const form = get('.composer'), bar = get('.composer .bar'), field = get('.composer textarea');
const button = get('.composer .send'), barStyle = css(bar);
const saw = {width: innerWidth, height: rect(form).height, draft: field.value, top: css(form).borderTopWidth,
  border: borders(barStyle), edge: against(barStyle.borderTopColor, fill(bar)),
  fill: fill(bar), radius: barStyle.borderTopLeftRadius, disabled: button.disabled,
  buttonSize: css(button).fontSize, buttonText: text(button)};
return {ok: saw.width === 1588 && saw.height > 0 && saw.height <= 100 && saw.draft === '' &&
  saw.top === '0px' && saw.border.every(width => width === '1px') && saw.edge >= 3 &&
  saw.fill === resolve('raise') && saw.radius === '10px' && saw.disabled &&
  saw.buttonSize === '14px' && saw.buttonText >= 4.5, saw};
";

const CHIP: &str = r"
const agent = get('.msg.k-assistant[data-tags=calm] .bub');
const byline = agent.parentElement.querySelector('.who');
const field = get('.composer textarea'), bar = get('.composer .bar');
const chip = get('[data-role=tag-chip][data-slug=calm]'), remove = chip.querySelector('button');
const label = chip.querySelector('.tag-name');
const left = rect(bar).left;
const saw = {axis: [contentLeft(agent), contentLeft(byline), contentLeft(field), rect(label).left]
  .map(position => position - left), boxEdge: rect(chip).left - left,
  color: fill(chip), radius: css(chip).borderTopLeftRadius,
  label: text(label), remove: text(remove)};
return {ok: saw.axis.every(offset => near(offset, 13)) && saw.color === resolve('accent-soft') &&
  saw.radius === '6px' && saw.label >= 4.5 && saw.remove >= 4.5, saw};
";

const ENABLED: &str = r"
const button = get('.composer .send');
const saw = {color: css(button).color, fill: fill(button), text: text(button),
  font: css(button).fontSize, radius: css(button).borderTopLeftRadius};
return {ok: !button.disabled && saw.color === resolve('on-accent') && saw.fill === resolve('accent') &&
  saw.text >= 4.5 && saw.font === '14px' && saw.radius === '6px', saw};
";

const RECEIPT: &str = r"
const terminal = get('.composer .receipt.k-' + want);
if (!terminal) return {ok: false, saw: want};
const style = css(terminal);
const sent = want === 'sent';
const content = terminal.textContent.trim();
// One line on the draft's text axis: the box is one line tall, and its text
// starts 13 px inside the bar, where the draft's text starts.
const range = document.createRange();
range.selectNodeContents(terminal);
const first = range.getClientRects()[0];
const saw = {kind: want, content, color: style.color, size: style.fontSize,
  contrast: text(terminal), border: borders(style), title: terminal.title,
  height: rect(terminal).height, line: parseFloat(style.lineHeight),
  axis: first ? first.left - rect(get('.composer .bar')).left : null};
return {ok: (sent ? content === 'Delivered' && /^Request id ae-/.test(saw.title) : /too large/i.test(content)) &&
  saw.color === resolve(sent ? 'mute' : 'need') && saw.size === '12.5px' &&
  saw.contrast >= 4.5 && bare(style) && near(saw.height, saw.line) &&
  saw.axis !== null && near(saw.axis, 13), saw};
";

fn measure(
    tab: &mut Tab,
    failures: &mut Vec<String>,
    case: &'static str,
    body: &str,
    want: &str,
    cell: Cell,
) {
    let script = format!("{OBSERVE}{body}");
    match tab.holds(case, &script, want) {
        Ok(()) => ok(case, cell),
        Err(failed) => failures.push(format!(
            "web-smoke FAILED at {} ({}): {}",
            failed.check,
            cell.name(),
            failed.detail
        )),
    }
}

fn await_node(tab: &mut Tab, selector: &str, wait: std::time::Duration) -> Checked {
    tab.until(
        SETUP,
        "return {ok: !!document.querySelector(want), saw: want};",
        selector,
        wait,
    )
    .map(drop)
}

fn frame(tab: &mut Tab, out: Option<&Path>, failures: &mut Vec<String>) -> Checked {
    let pictures = out.map(|path| path.join("rs-r2"));
    if let Some(dir) = &pictures {
        std::fs::create_dir_all(dir).map_err(|error| Failed::new(SETUP, error.to_string()))?;
    }
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        let before = failures.len();
        for (case, body) in [
            ("rs-r2-turns", TURNS),
            ("rs-r2-day-rule", DAY),
            ("rs-r2-decision", DECISION),
            ("rs-r2-idle-composer", COMPOSER),
        ] {
            measure(tab, failures, case, body, "", cell);
        }
        tab.shot(pictures.as_deref(), cell, failures.len() > before)
            .map_err(|error| Failed::new(SETUP, error))?;
    }
    Ok(())
}

fn type_draft(tab: &mut Tab, draft: &str) -> Checked {
    tab.click_selector(SETUP, FIELD)?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(draft))]),
    );
    await_node(tab, SEND, PAGE_WAIT)
}

fn tagged(tab: &mut Tab, failures: &mut Vec<String>) -> Checked {
    tab.click_selector(SETUP, "[data-role=side-row][data-slug=calm]")?;
    await_node(tab, "[data-panel=topic][data-slug=calm]", PAGE_WAIT)?;
    await_node(tab, "[data-role=tag-chip][data-slug=calm]", PAGE_WAIT)?;
    await_node(tab, ".msg.k-assistant[data-tags=calm] .bub", PAGE_WAIT)?;
    type_draft(tab, DRAFT)?;
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        measure(tab, failures, "rs-r2-tagged-axis", CHIP, "", cell);
        measure(tab, failures, "rs-r2-send", ENABLED, "", cell);
    }
    Ok(())
}

fn receipts(tab: &mut Tab, rig: &Rig, failures: &mut Vec<String>) -> Checked {
    tab.click_selector(SETUP, SEND)?;
    await_node(tab, ".composer .receipt.k-sent", SEND_WAIT)?;
    let delivered = rig.submitted();
    if delivered.matches(DRAFT).count() != 1 {
        return Err(Failed::new(
            SETUP,
            "the fixture seat did not receive one draft",
        ));
    }
    check_receipt(tab, failures, "rs-r2-delivered", "sent");

    // A body over the HTTP cap produces a real terminal error before delivery.
    let too_large = "x".repeat(ae::web::http::BODY_MAX + 1);
    type_draft(tab, &too_large)?;
    tab.click_selector(SETUP, SEND)?;
    await_node(tab, ".composer .receipt.k-error", SEND_WAIT)?;
    check_receipt(tab, failures, "rs-r2-error", "error");
    if rig.submitted() != delivered {
        return Err(Failed::new(
            SETUP,
            "the terminal error carried input to the fixture seat",
        ));
    }
    Ok(())
}

fn check_receipt(tab: &mut Tab, failures: &mut Vec<String>, case: &'static str, kind: &str) {
    for dark in [true, false] {
        let cell = Cell { dark, ..CELL };
        tab.view(cell);
        measure(tab, failures, case, RECEIPT, kind, cell);
    }
}

fn run(
    tab: &mut Tab,
    rig: &Rig,
    link: &str,
    out: Option<&Path>,
    failures: &mut Vec<String>,
) -> Checked {
    tab.view(CELL);
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call("Page.navigate", Value::obj([("url", Value::str(link))]));
    if let Some(error) = loaded.get_str("errorText") {
        return Err(Failed::new(SETUP, error));
    }
    tab.until(SETUP, READY, "", PAGE_WAIT)?;
    frame(tab, out, failures)?;
    tagged(tab, failures)?;
    receipts(tab, rig, failures)
}

pub(super) fn check_rs2(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    let mut failures = Vec::new();
    let result = seed(&rig).and_then(|()| {
        let listener = start_listener(&rig.scratch);
        let result = run(tab, &rig, &listener.link(), out, &mut failures);
        let result = super::stage_end(tab, "rs2-census", listener.addr(), result);
        listener.shutdown();
        result
    });
    if let Err(failed) = result {
        failures.push(format!(
            "web-smoke FAILED at {}: {}",
            failed.check, failed.detail
        ));
    }
    (!failures.is_empty()).then(|| failures.join("\n"))
}
