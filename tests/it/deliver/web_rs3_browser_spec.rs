//! The card, decisions, Revisit, walk and phone stripe of the third restyle slice.

use std::path::Path;

use super::{Cell, Checked, Failed, PAGE_WAIT, Rig, Tab, Value, ok, smoke_rig, start_listener};

const DESK: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};
const SETUP: &str = "rs-r3-fixture";
const QUIET: &str = "[data-panel=topic][data-slug=rs3-quiet]";
const NEED: &str = "[data-panel=topic][data-slug=rs3-decide]";
const ALL: &str = "[data-role=side-all]";
const QUIET_ROW: &str = "[data-role=side-row][data-slug=rs3-quiet]";
const PIN: &str = "[data-panel=topic][data-slug=rs3-quiet] .pin";
const WALK: &str = ".revisit .rv-walk";
const STOP: &str = ".walk .w-stop";

fn seed(rig: &Rig) -> Checked {
    let memo = "\
2026-11-28T18:00:00Z\ttui\ttopic-rs3-quiet\ttitle: Earlier quiet | state: quiet | what: First review.
2026-11-28T18:00:00Z\ttui\ttopic-rs3-later\ttitle: Another quiet | state: quiet | what: Later review.
2026-11-28T20:43:00Z\ttui\ttopic-rs3-quiet\ttitle: A quiet card | state: quiet | what: Read the previous report.
2026-11-28T20:43:00Z\ttui\ttopic-rs3-decide\ttitle: Two decisions | state: quiet | what: Check both plans.
";
    ae::store::open(&rig.dir)
        .append_memo(memo.as_bytes())
        .map_err(|error| Failed::new(SETUP, format!("publish card memos: {error:?}")))?;
    let board = "\
DECIDE
D81 | Ready to send? 1) Send 2) Wait (recommend 2) #rs3-decide
D82 | Which step is next? 1) Review 2) Archive (recommend 1) #rs3-decide
D83 | What else should the card keep? #rs3-decide
";
    let items = ae::desk::parse_input(board.as_bytes())
        .map_err(|error| Failed::new(SETUP, format!("parse decision board: {error:?}")))?;
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .map(drop)
    .map_err(|error| Failed::new(SETUP, format!("publish decision board: {error:?}")))
}

const PAINT: &str = r"
const get = (selector, scope = document) => scope.querySelector(selector);
const css = (node, part) => getComputedStyle(node, part);
const rect = node => node.getBoundingClientRect();
const rgb = raw => raw.match(/[\d.]+/g).map(Number);
const clear = color => color === 'rgba(0, 0, 0, 0)';
const surface = node => {
  for (let item = node; item; item = item.parentElement) {
    const fill = css(item).backgroundColor;
    if (!clear(fill)) return fill;
  }
  return 'rgb(255, 255, 255)';
};
const token = (node, name) => {
  const probe = document.createElement('i');
  probe.style.color = 'var(--' + name + ')';
  node.parentElement.appendChild(probe);
  const color = css(probe).color;
  probe.remove();
  return color;
};
const luminance = color => rgb(color).slice(0, 3).map(n => n / 255)
  .map(n => n <= .04045 ? n / 12.92 : ((n + .055) / 1.055) ** 2.4)
  .reduce((sum, n, i) => sum + n * [.2126, .7152, .0722][i], 0);
const ratio = (ink, fill) => {
  const a = luminance(ink), b = luminance(fill);
  return (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
};
const contrast = (node, property = 'color') => ratio(css(node)[property], surface(node));
const readable = (...nodes) => nodes.every(node => {
  for (let item = node; item; item = item.parentElement) {
    if (css(item).opacity !== '1' || css(item).filter !== 'none') return false;
  }
  return contrast(node) >= 4.5;
});
const noBorder = style => ['Top', 'Right', 'Bottom', 'Left']
  .every(side => style['border' + side + 'Width'] === '0px');
const normalCase = style => style.textTransform === 'none' &&
  ['normal', '0px'].includes(style.letterSpacing);
";

const CARD: &str = r"
const card = get(want);
const title = get('h2', card), field = get('.fld:not(.hist-box) h3', card);
const pin = get('.pin', card), sub = get('.sub', card);
const summary = get('.hist-box > summary', card), count = get('.cnt', summary);
const close = get('.cl-line', card);
const raw = get('.fld .raw', card);
const heading = css(field), disclosure = css(summary, '::before');
const saw = {title: css(title).fontSize, weight: css(title).fontWeight, field: heading.fontSize,
  transform: heading.textTransform, tracking: heading.letterSpacing, pin: css(pin).color,
  count: css(count).fontSize, arrow: disclosure.borderRightWidth,
  disclosure: disclosure.transform, expanded: summary.parentElement.open,
  close: {radius: css(close).borderTopLeftRadius, fill: css(close).backgroundColor},
  sections: [...card.querySelectorAll('.fld')].map(node => {
    const style = css(node);
    return {fill: style.backgroundColor, image: style.backgroundImage, shadow: style.boxShadow,
      outline: style.outlineStyle, border: noBorder(style),
      radius: ['TopLeft', 'TopRight', 'BottomRight', 'BottomLeft']
        .map(corner => style['border' + corner + 'Radius'])};
  })};
// Sections without boxes: every field is bare, with no fill, edge, shadow or rounding.
const bare = saw.sections.length > 0 && saw.sections.every(section => clear(section.fill) &&
  section.image === 'none' && section.shadow === 'none' && section.outline === 'none' &&
  section.border && section.radius.every(radius => radius === '0px'));
return {ok: bare && saw.title === '17px' && saw.weight === '600' &&
  css(title).color === token(title, 'strong') && saw.field === '12.5px' &&
  normalCase(heading) && heading.color === token(field, 'mute') &&
  saw.pin === token(pin, 'mute') && noBorder(css(pin)) && saw.count === '12.5px' &&
  disclosure.borderRightStyle === 'solid' && parseFloat(saw.arrow) > 0 &&
  saw.disclosure !== 'none' && !saw.expanded &&
  saw.close.radius === '6px' && saw.close.fill === token(close, 'soft') &&
  readable(title, field, pin, sub, count, close, raw), saw};
";

const DECISIONS: &str = r"
const card = get(want);
const note = get('p.note', card);
const forms = [...card.querySelectorAll('.decision-answer')].slice(0, 2);
const questions = forms.map(form => get('.dq-text', form));
const ordinary = forms.map(form => get('.dq-choice:not([data-recommended])', form));
const recommended = forms.map(form => get('.dq-choice[data-recommended]', form));
const talk = forms.map(form => get('[data-action=talk]', form));
const dividing = css(forms[1].closest('li'));
const saw = {questions: questions.map(node => [css(node).fontSize, css(node).borderLeftWidth]),
  ordinary: ordinary.map(node => [css(node).backgroundColor, contrast(node)]),
  recommended: recommended.map(node => [css(node).backgroundColor, contrast(node)]),
  talk: talk.map(node => [css(node).fontSize, contrast(node)]),
  rule: dividing.borderTopWidth, ruleInk: dividing.borderTopColor, gap: dividing.marginTop,
  note: [css(note).fontSize, css(note).color, css(note).borderLeftWidth]};
return {ok: forms.length === 2 && questions.every(node => css(node).fontSize === '15px' &&
    noBorder(css(node)) && css(node).color === token(node, 'strong')) &&
  ordinary.every(node => clear(css(node).backgroundColor) &&
    css(node).borderTopColor === token(node, 'edge') && css(node).borderTopWidth === '1px') &&
  [...ordinary, ...recommended].every(node => css(node).fontSize === '14px' &&
    css(node).borderTopLeftRadius === '6px') &&
  recommended.every(node => css(node).backgroundColor === token(node, 'accent') &&
    css(node).color === token(node, 'on-accent') && css(get('.dq-rec', node)).color === css(node).color) &&
  talk.every(node => noBorder(css(node)) && clear(css(node).backgroundColor) &&
    css(node).fontSize === '12.5px' && css(node).color === token(node, 'link')) &&
  saw.rule === '1px' && saw.ruleInk === token(card, 'line') && parseFloat(saw.gap) >= 16 &&
  saw.note[0] === '12.5px' && saw.note[1] === token(note, 'mute') && noBorder(css(note)) &&
  readable(note, ...questions, ...ordinary, ...recommended, ...talk), saw};
";

const PINNED: &str = r"
const pin = get(want);
const saw = {pressed: pin.getAttribute('aria-pressed'), hover: pin.matches(':hover'),
  ink: css(pin).color, ratio: contrast(pin)};
return {ok: saw.pressed === 'true' && !saw.hover && saw.ink === token(pin, 'link') &&
  readable(pin), saw};
";

const ALL_DECISION: &str = r"
const line = get('.allp .dline[data-item=D81] .dq-text');
const style = css(line);
const saw = {font: style.fontSize, ink: style.color, left: style.borderLeftWidth};
return {ok: saw.font === '14px' && saw.ink === token(line, 'strong') &&
  noBorder(style) && readable(line), saw};
";

const REVISIT: &str = r"
const root = get('.revisit');
const head = get('.hd', root), title = get('.nm', root), meta = get('.meta', root);
const links = [...root.querySelectorAll('button.link')];
const style = css(root), heading = css(head);
const saw = {background: style.backgroundColor, border: style.borderTopWidth,
  head: heading.fontSize, tracking: heading.letterSpacing, casing: heading.textTransform,
  meta: css(meta).fontSize, links: links.map(node => css(node).color)};
return {ok: noBorder(style) && clear(style.backgroundColor) && style.boxShadow === 'none' &&
  normalCase(heading) && saw.head === '12.5px' && heading.color === token(head, 'mute') &&
  css(title).color === token(title, 'strong') && saw.meta === '12.5px' &&
  css(meta).color === token(meta, 'mute') &&
  links.length === 3 && links.every(node => css(node).color === token(node, 'link')) &&
  readable(head, title, meta, ...links), saw};
";

const WALK_DIALOG: &str = r"
const dialog = get('.walk'), head = get('h2', dialog), progress = get('.steps i.on', dialog);
const plain = get('[data-walk=keep]', dialog), small = get('small', plain);
const style = css(dialog), action = css(plain);
const saw = {fill: style.backgroundColor, radius: style.borderTopLeftRadius,
  title: css(head).fontSize, progress: [rect(progress).height, css(progress).backgroundColor],
  action: [action.backgroundColor, action.borderTopLeftRadius, action.fontSize],
  detail: [css(small).fontSize, contrast(small)]};
return {ok: saw.fill === token(dialog, 'rail') && saw.radius === '12px' &&
  saw.title === '17px' && css(head).color === token(head, 'strong') &&
  saw.progress[0] === 3 && saw.progress[1] === token(progress, 'live') &&
  saw.action[0] === token(plain, 'soft') && saw.action[1] === '6px' && saw.action[2] === '14px' &&
  saw.detail[0] === '12.5px' && css(small).color === token(small, 'mute') &&
  readable(head, plain, small), saw};
";

const WALK_REASON: &str = r"
const field = get('.walk input.reason');
const close = get('.walk .w-closeok');
field.focus({focusVisible: true, preventScroll: true});
const style = css(field), action = css(close);
const saw = {font: style.fontSize, fill: style.backgroundColor,
  radius: style.borderTopLeftRadius, border: style.borderTopColor,
  focus: [document.activeElement === field, style.outlineWidth, style.outlineColor, style.boxShadow],
  focusContrast: contrast(field, 'outlineColor'),
  disabled: [close.disabled, action.color, action.backgroundColor, action.borderTopColor]};
const halo = style.boxShadow.match(/^rgba\(\d+, \d+, \d+, 0\.[1-9]\d*\) 0px 0px 0px 3px$/);
return {ok: saw.font === '15px' && saw.fill === token(field, 'field') &&
  saw.radius === '6px' && saw.border === token(field, 'edge') &&
  saw.focus[0] && style.outlineStyle === 'solid' && saw.focus[1] === '1px' &&
  saw.focus[2] === token(field, 'focus') && saw.focusContrast >= 3 && !!halo &&
  close.disabled && clear(action.backgroundColor) && action.borderTopColor === token(close, 'line') &&
  action.color === token(close, 'mute') && readable(field, close), saw};
";

const PHONE_STRIPE: &str = r"
const nav = get('.views');
const buttons = [...nav.querySelectorAll('button')];
const on = buttons.filter(node => node.classList.contains('on'));
const active = on[0], style = css(active);
const link = token(active, 'link');
const stripe = style.boxShadow.match(/^(.+) 0px 2px 0px 0px inset$/);
const saw = {width: innerWidth, role: active.dataset.role, ink: style.color,
  stripe: style.boxShadow, ratio: ratio(link, surface(active)),
  heights: buttons.map(node => rect(node).height)};
return {ok: on.length === 1 && saw.role === want && style.color === link &&
  stripe?.[1] === link && saw.ratio >= 4.5 && saw.heights.every(height => height >= 44) &&
  buttons.filter(node => node !== active).every(node =>
    css(node).boxShadow === 'none' && css(node).color === token(node, 'mute')), saw};
";

const PHONE_TARGETS: &str = r#"
const choice = get('.card .dq-choice'), field = get('.card form[data-item="D83"] .dq-input');
const saw = {choice: rect(choice).height, field: rect(field).height, font: css(field).fontSize};
return {ok: saw.choice >= 44 && saw.field >= 44 && parseFloat(saw.font) >= 16, saw};
"#;

fn present(tab: &mut Tab, selector: &str) -> Checked {
    tab.until(
        SETUP,
        "const node = document.querySelector(want); return {ok: !!node, saw: want};",
        selector,
        PAGE_WAIT,
    )
    .map(drop)
}

fn check(
    tab: &mut Tab,
    failures: &mut Vec<String>,
    case: &'static str,
    body: &str,
    want: &str,
    cell: Cell,
) {
    match tab.holds(case, &format!("{PAINT}{body}"), want) {
        Ok(()) => ok(case, cell),
        Err(failed) => failures.push(format!(
            "web-smoke FAILED at {} ({}): {}",
            failed.check,
            cell.name(),
            failed.detail
        )),
    }
}

fn shot(tab: &mut Tab, root: Option<&Path>, name: &str, cell: Cell, failed: bool) -> Checked {
    let dir = root.map(|root| root.join("rs-r3").join(name));
    if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).map_err(|error| Failed::new(SETUP, error.to_string()))?;
    }
    tab.shot(dir.as_deref(), cell, failed)
        .map_err(|error| Failed::new(SETUP, error))
}

fn quiet_card(tab: &mut Tab, out: Option<&Path>, failures: &mut Vec<String>) -> Checked {
    let folded = tab
        .eval("!!document.querySelector('[data-action=toggle-group][aria-expanded=false]')")
        .map_err(|error| Failed::new(SETUP, error))?;
    if folded == Value::Bool(true) {
        tab.click_selector(SETUP, "[data-action=toggle-group][aria-expanded=false]")?;
    }
    tab.click_selector(SETUP, QUIET_ROW)?;
    present(tab, "[data-panel=topic][data-slug=rs3-quiet] .hist-box")?;
    for dark in [true, false] {
        let cell = Cell { dark, ..DESK };
        tab.view(cell);
        let before = failures.len();
        check(tab, failures, "rs-r3-card", CARD, QUIET, cell);
        shot(tab, out, "card", cell, failures.len() > before)?;
    }
    tab.click_selector(SETUP, PIN)?;
    present(tab, &format!("{PIN}[aria-pressed=true]"))?;
    tab.call(
        "Input.dispatchMouseEvent",
        Value::obj([
            ("type", Value::str("mouseMoved")),
            ("x", Value::Num(500)),
            ("y", Value::Num(30)),
        ]),
    );
    for dark in [true, false] {
        let cell = Cell { dark, ..DESK };
        tab.view(cell);
        check(tab, failures, "rs-r3-pinned", PINNED, PIN, cell);
    }
    tab.click_selector(SETUP, PIN)
}

fn desktop(tab: &mut Tab, out: Option<&Path>, failures: &mut Vec<String>) -> Checked {
    tab.click_selector(SETUP, "[data-role=side-row][data-slug=rs3-decide]")?;
    present(
        tab,
        "[data-panel=topic][data-slug=rs3-decide] [data-item=D82] .dq-choice",
    )?;
    for dark in [true, false] {
        let cell = Cell { dark, ..DESK };
        tab.view(cell);
        let before = failures.len();
        check(tab, failures, "rs-r3-decisions", DECISIONS, NEED, cell);
        shot(tab, out, "decisions", cell, failures.len() > before)?;
    }
    tab.click_selector(SETUP, ALL)?;
    present(tab, ".revisit .rv-next")?;
    present(tab, ".allp .dline[data-item=D81] .dq-text")?;
    for dark in [true, false] {
        let cell = Cell { dark, ..DESK };
        tab.view(cell);
        let before = failures.len();
        check(tab, failures, "rs-r3-revisit", REVISIT, "", cell);
        check(tab, failures, "rs-r3-all-decision", ALL_DECISION, "", cell);
        shot(tab, out, "revisit", cell, failures.len() > before)?;
    }
    quiet_card(tab, out, failures)
}

fn walk(tab: &mut Tab, out: Option<&Path>, failures: &mut Vec<String>) -> Checked {
    tab.click_selector(SETUP, ALL)?;
    tab.click_selector(SETUP, WALK)?;
    present(tab, ".walk [data-walk=keep]:enabled")?;
    for dark in [true, false] {
        let cell = Cell { dark, ..DESK };
        tab.view(cell);
        let before = failures.len();
        check(tab, failures, "rs-r3-walk", WALK_DIALOG, "", cell);
        shot(tab, out, "walk", cell, failures.len() > before)?;
    }
    tab.click_selector(SETUP, ".walk [data-walk=close]")?;
    present(tab, ".walk .w-closeok:disabled")?;
    for dark in [true, false] {
        let cell = Cell { dark, ..DESK };
        tab.view(cell);
        check(tab, failures, "rs-r3-walk-reason", WALK_REASON, "", cell);
    }
    tab.click_selector(SETUP, STOP)
}

fn phone(tab: &mut Tab, out: Option<&Path>, failures: &mut Vec<String>) -> Checked {
    for width in [360, 759] {
        for dark in [true, false] {
            let cell = Cell {
                width,
                height: 740,
                dark,
            };
            tab.view(cell);
            let before = failures.len();
            for (role, case) in [
                ("view-topics", "rs-r3-phone-topics-stripe"),
                ("view-chat", "rs-r3-phone-chat-stripe"),
                ("view-panel", "rs-r3-phone-panel-stripe"),
            ] {
                tab.click_selector(SETUP, &format!(".views [data-role={role}]"))?;
                check(tab, failures, case, PHONE_STRIPE, role, cell);
            }
            tab.click_selector(SETUP, ".views [data-role=view-topics]")?;
            tab.click_selector(SETUP, "[data-role=side-row][data-slug=rs3-decide]")?;
            tab.click_selector(SETUP, ".views [data-role=view-panel]")?;
            present(
                tab,
                "[data-panel=topic][data-slug=rs3-decide] form[data-item=D83] .dq-input",
            )?;
            check(
                tab,
                failures,
                "rs-r3-phone-targets",
                PHONE_TARGETS,
                "",
                cell,
            );
            shot(tab, out, "phone", cell, failures.len() > before)?;
        }
    }
    Ok(())
}

fn run(tab: &mut Tab, link: &str, out: Option<&Path>, failures: &mut Vec<String>) -> Checked {
    tab.view(DESK);
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call("Page.navigate", Value::obj([("url", Value::str(link))]));
    if let Some(error) = loaded.get_str("errorText") {
        return Err(Failed::new(SETUP, error));
    }
    present(tab, "[data-role=side-row][data-slug=rs3-decide]")?;
    desktop(tab, out, failures)?;
    walk(tab, out, failures)?;
    phone(tab, out, failures)
}

pub(super) fn check_rs3(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    let mut failures = Vec::new();
    let result = seed(&rig).and_then(|()| {
        let listener = start_listener(&rig.scratch);
        let result = run(tab, &listener.link(), out, &mut failures);
        let result = super::stage_end(tab, "rs3-census", listener.addr(), result);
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
