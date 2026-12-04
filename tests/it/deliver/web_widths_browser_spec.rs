//! The side columns' widths in the real browser: the drag handles on their inner edges, the mouse,
//! keys and touch that move them, the widths the browser keeps, and the narrow windows that bound
//! or ignore them without forgetting them.
//!
//! From 1100 px the topic list is 232 px and the right panel as wide as `clamp(280px, 24vw,
//! 360px)` until the owner sets a width. The left column takes 180 to 480 px, the right one 240 to
//! 560, and the chat keeps 360: on a window too narrow for both kept widths the right column gives
//! way first. Below 1100 both are 240 px without handles; below 760 one view shows at a time.

use std::path::Path;

use super::{Cell, Checked, Failed, PAGE_WAIT, READY, Tab, Value, ok, smoke_rig, start_listener};

const WIDE: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const ROOMY: Cell = Cell {
    width: 1600,
    ..WIDE
};
const LEAST: Cell = Cell {
    width: 1100,
    ..WIDE
};
const PHONE: Cell = Cell {
    width: 360,
    height: 740,
    dark: true,
};
const TEXTAREA: &str = ".composer textarea";

/// `want` is `{left, right, kept: [left, right], aria}`: both side columns' widths within 1 px,
/// the two stored values exactly, and `aria` either `null`, the handles not shown, or each
/// handle's `[now, min, max]`, the handles shown on their columns' inner edges, 8 px wide, and the
/// chat at least 360 px. No style element or violation of the page's policy, ever.
const COLUMNS: &str = r"
const expected = JSON.parse(want);
const main = document.querySelector('main');
const [left, chat, panel] = ['main > .left', 'main > .chat', 'main > .panel']
  .map(selector => document.querySelector(selector)?.getBoundingClientRect());
const handles = ['left', 'right'].map(side => {
  const node = main?.querySelector(':scope > [data-role=resize-' + side + ']');
  const rect = node?.getBoundingClientRect();
  return {shown: !!node && node.getClientRects().length > 0 && rect.width > 0 && rect.height > 0,
    x: rect?.left, width: rect?.width, height: rect?.height,
    aria: node && ['aria-valuenow', 'aria-valuemin', 'aria-valuemax']
      .map(name => Number(node.getAttribute(name)))};
});
const kept = ['ae-web-left-width', 'ae-web-right-width'].map(key => localStorage.getItem(key));
const saw = {inner: innerWidth, left: left?.width, chat: chat?.width, right: panel?.width, kept,
  handles, gaps: left && chat && panel && [chat.left - left.right, panel.left - chat.right],
  edges: left && panel && [left.left, panel.right], page: document.documentElement.scrollWidth,
  style: main?.getAttribute('style'), sheets: document.querySelectorAll('style').length,
  refused: window.__aeCsp};
const near = (x, y) => Math.abs(x - y) <= 1;
const columns = !!left && !!chat && !!panel && near(saw.left, expected.left) &&
  near(saw.right, expected.right) && saw.gaps.every(gap => near(gap, 0)) &&
  near(saw.edges[0], 0) && near(saw.edges[1], innerWidth) && saw.page <= innerWidth &&
  JSON.stringify(kept) === JSON.stringify(expected.kept) && saw.sheets === 0 &&
  Array.isArray(saw.refused) && saw.refused.length === 0;
const gripped = expected.aria === null ? handles.every(handle => !handle.shown) :
  saw.chat >= 359.5 && handles.every((handle, at) => handle.shown && near(handle.width, 8) &&
    near(handle.height, left.height) &&
    JSON.stringify(handle.aria) === JSON.stringify(expected.aria[at])) &&
  near(handles[0].x, left.right) && near(handles[1].x, panel.left);
return {ok: columns && gripped, saw};
";

/// The handles as a keyboard and a screen reader meet them, between the columns they part.
const HANDLES: &str = r"
const main = document.querySelector('main');
const order = [...(main?.children || [])].map(node => node.dataset.role || node.classList[0]);
const handles = ['left', 'right'].map(side => {
  const node = main?.querySelector(':scope > [data-role=resize-' + side + ']');
  return node && ['role', 'tabindex', 'aria-orientation', 'aria-label']
    .map(name => node.getAttribute(name)).concat(getComputedStyle(node).cursor,
      getComputedStyle(node).touchAction);
});
const saw = {order, handles};
return {ok: order.join() === 'left,resize-left,chat,resize-right,panel' &&
  JSON.stringify(handles) === JSON.stringify([
    ['separator', '0', 'vertical', 'Topic list width', 'col-resize', 'none'],
    ['separator', '0', 'vertical', 'Right column width', 'col-resize', 'none']]), saw};
";

/// The handles cover none of the composer: a file dropped anywhere across it lands in it.
const COMPOSER_CLEAR: &str = r"
const form = document.querySelector('form.composer')?.getBoundingClientRect();
const y = form && Math.round((form.top + form.bottom) / 2);
const hits = form ? [form.left + 1, form.left + 6, form.right - 2].map(x =>
  !!document.elementFromPoint(x, y)?.closest('form.composer')) : [];
return {ok: hits.length === 3 && hits.every(Boolean), saw: {form: form?.toJSON(), hits}};
";

/// A kept width reaches the page as a property of `main` alone; with none kept it has no style.
const BARE: &str = r"
const style = document.querySelector('main')?.getAttribute('style');
return {ok: style === null, saw: style};
";

const SPOT: &str = r"
const role = 'resize-' + want;
const rect = document.querySelector('[data-role=' + role + ']')?.getBoundingClientRect();
const x = rect ? Math.round(rect.left + rect.width / 2) : 0;
const y = rect ? Math.round(rect.top + rect.height / 2) : 0;
const hit = document.elementFromPoint(x, y);
return {ok: !!rect && rect.width > 0 && hit?.dataset.role === role, x, y,
  saw: {rect: rect?.toJSON(), hit: hit?.dataset.role || hit?.className}};
";

const FOCUSED: &str = r"
const saw = {role: document.activeElement?.dataset.role, tag: document.activeElement?.tagName};
return {ok: (saw.role || saw.tag) === want, saw};
";

/// A focused handle draws its line.
const RING: &str = r"
const handle = document.querySelector('[data-role=resize-left]');
const line = handle && getComputedStyle(handle, '::after').backgroundColor;
const focus = getComputedStyle(document.documentElement).getPropertyValue('--focus').trim();
const probe = document.body.appendChild(document.createElement('i'));
probe.style.color = focus;
const ink = getComputedStyle(probe).color;
probe.remove();
const saw = {line, ink, focused: document.activeElement === handle};
return {ok: saw.focused && line === ink, saw};
";

/// One view at a time, as wide as the window, and no handle.
const ONE_VIEW: &str = r"
const shown = ['main > .left', 'main > .chat', 'main > .panel']
  .map(selector => document.querySelector(selector)?.getBoundingClientRect())
  .filter(rect => rect && rect.width > 0 && rect.height > 0);
const handles = [...document.querySelectorAll('[data-role^=resize-]')]
  .filter(node => node.getClientRects().length > 0).length;
const kept = ['ae-web-left-width', 'ae-web-right-width'].map(key => localStorage.getItem(key));
const saw = {inner: innerWidth, widths: shown.map(rect => rect.width), handles, kept,
  page: document.documentElement.scrollWidth};
return {ok: shown.length === 1 && Math.abs(shown[0].width - innerWidth) <= 1 && handles === 0 &&
  saw.page <= innerWidth && JSON.stringify(kept) === want, saw};
";

fn columns(tab: &mut Tab, check: &'static str, want: &str) -> Checked {
    tab.until(check, COLUMNS, want, PAGE_WAIT).map(drop)
}

/// Both widths stored as `left` and `right`, `None` for none, then a new document.
fn reload_with(
    tab: &mut Tab,
    check: &'static str,
    left: Option<&str>,
    right: Option<&str>,
) -> Checked {
    let word = |value: Option<&str>| value.map_or(Value::Null, Value::str);
    tab.holds(
        check,
        r"
const kept = JSON.parse(want);
['ae-web-left-width', 'ae-web-right-width'].forEach((key, at) => kept[at] === null ?
  localStorage.removeItem(key) : localStorage.setItem(key, kept[at]));
return {ok: true};
",
        &Value::Arr(vec![word(left), word(right)]).render(),
    )?;
    reload(tab, check)
}

fn reload(tab: &mut Tab, check: &'static str) -> Checked {
    tab.eval("window.__aeStale = 1")
        .map_err(|error| Failed::new(check, error))?;
    tab.call("Page.reload", Value::Obj(Vec::new()));
    tab.until(check, READY, "", PAGE_WAIT).map(drop)
}

/// Where a press lands on the `side` handle.
fn spot(tab: &mut Tab, check: &'static str, side: &str) -> Result<(i64, i64), Failed> {
    let seen = tab.until(check, SPOT, side, PAGE_WAIT)?;
    match (seen.get("x"), seen.get("y")) {
        (Some(Value::Num(x)), Some(Value::Num(y))) => Ok((*x, *y)),
        _ => Err(Failed::new(check, format!("no spot: {}", seen.render()))),
    }
}

fn mouse(tab: &mut Tab, kind: &str, x: i64, y: i64, held: bool, count: i64) {
    let button = if kind == "mouseMoved" && !held {
        "none"
    } else {
        "left"
    };
    tab.call(
        "Input.dispatchMouseEvent",
        Value::obj([
            ("type", Value::str(kind)),
            ("x", Value::Num(x)),
            ("y", Value::Num(y)),
            ("button", Value::str(button)),
            ("buttons", Value::Num(i64::from(held))),
            ("clickCount", Value::Num(count)),
        ]),
    );
}

fn touch_emulation(tab: &mut Tab, enabled: bool) {
    tab.call(
        "Emulation.setTouchEmulationEnabled",
        Value::obj([
            ("enabled", Value::Bool(enabled)),
            ("maxTouchPoints", Value::Num(1)),
        ]),
    );
}

/// One finger, at `at` or lifted.
fn finger(tab: &mut Tab, kind: &str, at: Option<(i64, i64)>) {
    let points = at.map_or_else(Vec::new, |(x, y)| {
        vec![Value::obj([("x", Value::Num(x)), ("y", Value::Num(y))])]
    });
    tab.call(
        "Input.dispatchTouchEvent",
        Value::obj([
            ("type", Value::str(kind)),
            ("touchPoints", Value::Arr(points)),
        ]),
    );
}

/// The `side` handle pressed, moved `by` px sideways in two steps and released.
fn drag(tab: &mut Tab, check: &'static str, side: &str, by: i64) -> Checked {
    let (x, y) = spot(tab, check, side)?;
    mouse(tab, "mouseMoved", x, y, false, 0);
    mouse(tab, "mousePressed", x, y, true, 1);
    mouse(tab, "mouseMoved", x + by / 2, y, true, 0);
    mouse(tab, "mouseMoved", x + by, y, true, 0);
    mouse(tab, "mouseReleased", x + by, y, false, 1);
    Ok(())
}

/// A drag whose far end is the window column `to`.
fn drag_to(tab: &mut Tab, check: &'static str, side: &str, to: i64) -> Checked {
    let (x, _) = spot(tab, check, side)?;
    drag(tab, check, side, to - x)
}

/// `clicks` presses and releases on the `side` handle that do not move.
fn click(tab: &mut Tab, check: &'static str, side: &str, clicks: i64) -> Checked {
    let (x, y) = spot(tab, check, side)?;
    mouse(tab, "mouseMoved", x, y, false, 0);
    for count in 1..=clicks {
        mouse(tab, "mousePressed", x, y, true, count);
        mouse(tab, "mouseReleased", x, y, false, count);
    }
    Ok(())
}

fn focus(tab: &mut Tab, check: &'static str, side: &str) -> Checked {
    tab.eval(&format!(
        "document.querySelector('[data-role=resize-{side}]').focus()"
    ))
    .map_err(|error| Failed::new(check, error))?;
    tab.holds(check, FOCUSED, &format!("resize-{side}"))
}

fn key(tab: &mut Tab, name: &str, code: i64, shift: bool) {
    for kind in ["rawKeyDown", "keyUp"] {
        tab.call(
            "Input.dispatchKeyEvent",
            Value::obj([
                ("type", Value::str(kind)),
                ("key", Value::str(name)),
                ("code", Value::str(name)),
                ("windowsVirtualKeyCode", Value::Num(code)),
                ("modifiers", Value::Num(if shift { 8 } else { 0 })),
            ]),
        );
    }
}

const HOME: (&str, i64) = ("Home", 36);
const LEFTWARD: (&str, i64) = ("ArrowLeft", 37);
const RIGHTWARD: (&str, i64) = ("ArrowRight", 39);

fn press(tab: &mut Tab, which: (&str, i64), shift: bool) {
    key(tab, which.0, which.1, shift);
}

/// The page, or the part of it `clip` names, kept as `name` under the run's evidence.
fn picture(tab: &mut Tab, out: Option<&Path>, name: &str, clip: Option<(i64, i64)>) -> Checked {
    const CHECK: &str = "widths-picture";
    let Some(out) = out else { return Ok(()) };
    let mut params = vec![("format", Value::str("png"))];
    if let Some((width, height)) = clip {
        params.push((
            "clip",
            Value::obj([
                ("x", Value::Num(0)),
                ("y", Value::Num(0)),
                ("width", Value::Num(width)),
                ("height", Value::Num(height)),
                ("scale", Value::Num(1)),
            ]),
        ));
    }
    let shot = tab
        .try_call("Page.captureScreenshot", Value::obj(params))
        .map_err(|error| Failed::new(CHECK, error))?;
    let png = super::base64_decode(shot.get_str("data").unwrap_or_default());
    let dir = out.join("widths");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(format!("{name}.png")), png))
        .map_err(|error| Failed::new(CHECK, format!("write {name}: {error}")))
}

const DEFAULTS: &str =
    r#"{"left":232,"right":346,"kept":[null,null],"aria":[[232,180,480],[346,240,560]]}"#;

/// The untouched page: its defaults, and a press that does not move changes nothing.
fn defaults(tab: &mut Tab, out: Option<&Path>) -> Checked {
    const CHECK: &str = "widths-default";
    reload_with(tab, CHECK, None, None)?;
    columns(tab, CHECK, DEFAULTS)?;
    tab.holds(CHECK, HANDLES, "")?;
    tab.holds(CHECK, COMPOSER_CLEAR, "")?;
    tab.holds(CHECK, BARE, "")?;
    picture(tab, out, "default-1440-dark", None)?;
    picture(tab, out, "sidebar-top-desktop", Some((560, 320)))?;
    tab.view(Cell {
        dark: false,
        ..WIDE
    });
    columns(tab, CHECK, DEFAULTS)?;
    picture(tab, out, "default-1440-light", None)?;
    tab.view(WIDE);
    tab.click_selector(CHECK, TEXTAREA)?;
    tab.holds(CHECK, FOCUSED, "TEXTAREA")?;
    click(tab, CHECK, "left", 1)?;
    columns(tab, CHECK, DEFAULTS)?;
    tab.holds(CHECK, BARE, "")?;
    tab.holds(CHECK, FOCUSED, "TEXTAREA")?;
    ok(CHECK, WIDE);
    Ok(())
}

/// Each handle drags its own column, the browser keeps both widths across a load, and a double
/// click forgets one and leaves the other.
fn dragged(tab: &mut Tab, out: Option<&Path>) -> Checked {
    const CHECK: &str = "widths-drag";
    const LEFT_ONLY: &str =
        r#"{"left":332,"right":346,"kept":["332",null],"aria":[[332,180,480],[346,240,560]]}"#;
    const BOTH: &str =
        r#"{"left":332,"right":406,"kept":["332","406"],"aria":[[332,180,480],[406,240,560]]}"#;
    const RIGHT_ONLY: &str =
        r#"{"left":232,"right":406,"kept":[null,"406"],"aria":[[232,180,480],[406,240,560]]}"#;
    drag(tab, CHECK, "left", 100)?;
    columns(tab, CHECK, LEFT_ONLY)?;
    // The press left the focus in the draft.
    tab.holds(CHECK, FOCUSED, "TEXTAREA")?;
    picture(tab, out, "dragged-left-1440-dark", None)?;
    reload(tab, CHECK)?;
    columns(tab, CHECK, LEFT_ONLY)?;
    drag(tab, CHECK, "right", -60)?;
    columns(tab, CHECK, BOTH)?;
    reload(tab, CHECK)?;
    columns(tab, CHECK, BOTH)?;
    click(tab, CHECK, "left", 2)?;
    columns(tab, CHECK, RIGHT_ONLY)?;
    reload(tab, CHECK)?;
    columns(tab, CHECK, RIGHT_ONLY)?;
    ok(CHECK, WIDE);
    Ok(())
}

/// Arrows move the handle 16 px, 64 with Shift, and Home goes back to the default.
fn keys(tab: &mut Tab) -> Checked {
    const CHECK: &str = "widths-keys";
    let both = |left: i64, kept: &str, right: i64, other: &str| {
        format!(
            r#"{{"left":{left},"right":{right},"kept":[{kept},{other}],"aria":[[{left},180,480],[{right},240,560]]}}"#
        )
    };
    focus(tab, CHECK, "left")?;
    press(tab, RIGHTWARD, false);
    columns(tab, CHECK, &both(248, r#""248""#, 406, r#""406""#))?;
    tab.holds(CHECK, RING, "")?;
    press(tab, RIGHTWARD, true);
    columns(tab, CHECK, &both(312, r#""312""#, 406, r#""406""#))?;
    press(tab, LEFTWARD, false);
    columns(tab, CHECK, &both(296, r#""296""#, 406, r#""406""#))?;
    press(tab, HOME, false);
    columns(tab, CHECK, &both(232, "null", 406, r#""406""#))?;
    // The right handle moves leftward to widen its column.
    focus(tab, CHECK, "right")?;
    press(tab, LEFTWARD, false);
    columns(tab, CHECK, &both(232, "null", 422, r#""422""#))?;
    press(tab, RIGHTWARD, true);
    columns(tab, CHECK, &both(232, "null", 358, r#""358""#))?;
    press(tab, HOME, false);
    columns(tab, CHECK, DEFAULTS)?;
    ok(CHECK, WIDE);
    Ok(())
}

/// Another pointer on the dragged handle: a press, a move, and each way a drag can end.
const OTHER_POINTER: &str = r"
const handle = document.querySelector('[data-role=resize-left]');
const x = handle.getBoundingClientRect().left + 4;
const send = (type, primary) => handle.dispatchEvent(new PointerEvent(type, {pointerId: 99,
  pointerType: 'touch', isPrimary: primary, button: 0, clientX: x + 100, bubbles: true,
  cancelable: true}));
send('pointerdown', true);
send('pointermove', true);
['pointerup', 'pointercancel', 'lostpointercapture'].forEach(type => send(type, false));
return {ok: true};
";

/// Records every press the page gets from now on.
const WATCH_PRESSES: &str = r"
window.__presses = [];
addEventListener('pointerdown', event => window.__presses.push({trusted: event.isTrusted,
  primary: event.isPrimary, kind: event.pointerType, id: event.pointerId,
  role: event.target.dataset?.role}), {capture: true});
return {ok: true};
";

/// One real finger press reached the left handle, a primary pointer of its own, while the
/// handle still held the mouse.
const FINGER_PRESSED: &str = r"
const presses = window.__presses || [];
const handle = document.querySelector('[data-role=resize-left]');
const [press] = presses;
const saw = {presses, mouse: handle.hasPointerCapture(1)};
return {ok: presses.length === 1 && press.trusted && press.primary && press.kind === 'touch' &&
  press.id !== 1 && press.role === 'resize-left' && saw.mouse, saw};
";

/// A double click that reaches the dragged handle from elsewhere.
const DOUBLE_CLICK: &str = r"
const handle = document.querySelector('[data-role=resize-left]');
handle.dispatchEvent(new MouseEvent('dblclick', {bubbles: true, cancelable: true}));
return {ok: true};
";

const HELD_DEFAULT: &str =
    r#"{"left":262,"right":346,"kept":[null,null],"aria":[[262,180,480],[346,240,560]]}"#;

/// The left handle held with the mouse, moved 30 px from its default, on a fresh page.
fn holding(tab: &mut Tab, check: &'static str) -> Result<(i64, i64), Failed> {
    tab.view(WIDE);
    reload_with(tab, check, None, None)?;
    columns(tab, check, DEFAULTS)?;
    let (x, y) = spot(tab, check, "left")?;
    mouse(tab, "mouseMoved", x, y, false, 0);
    mouse(tab, "mousePressed", x, y, true, 1);
    mouse(tab, "mouseMoved", x + 30, y, true, 0);
    let held = columns(tab, check, HELD_DEFAULT);
    if held.is_err() {
        // The next case runs on this tab: leave nothing pressed.
        mouse(tab, "mouseReleased", x + 30, y, false, 1);
    }
    held.map(|()| (x, y))
}

/// Another pointer's events, then a real finger, on the handle the mouse holds from `x`, `y`.
fn other_pointers(tab: &mut Tab, check: &'static str, (x, y): (i64, i64)) -> Checked {
    tab.holds(check, OTHER_POINTER, "")?;
    // A finger on the handle is the primary pointer of its own type. Touch emulation stays
    // off: it would turn the window's pointer coarse and drop the mouse's state.
    tab.holds(check, WATCH_PRESSES, "")?;
    finger(tab, "touchStart", Some((x + 30, y)));
    let pressed = tab.until(check, FINGER_PRESSED, "", PAGE_WAIT).map(drop);
    finger(tab, "touchEnd", None);
    pressed
}

/// The keys and a double click on the handle, while it is held.
fn keys_on_held(tab: &mut Tab, check: &'static str) -> Checked {
    focus(tab, check, "left")?;
    press(tab, HOME, false);
    press(tab, RIGHTWARD, true);
    tab.holds(check, DOUBLE_CLICK, "")
}

/// A drag belongs to the pointer that began it: another one neither takes it, moves it nor ends it.
fn held_against_pointers(tab: &mut Tab) -> Checked {
    const CHECK: &str = "widths-held-pointer";
    let want =
        r#"{"left":292,"right":346,"kept":["292",null],"aria":[[292,180,480],[346,240,560]]}"#;
    let (x, y) = holding(tab, CHECK)?;
    let pressed = other_pointers(tab, CHECK, (x, y));
    mouse(tab, "mouseMoved", x + 60, y, true, 0);
    mouse(tab, "mouseReleased", x + 60, y, false, 1);
    pressed?;
    columns(tab, CHECK, want)?;
    ok(CHECK, WIDE);
    Ok(())
}

/// The keys and a double click wait while a handle is dragged, so what shows and what is
/// kept cannot part.
fn held_against_keys(tab: &mut Tab) -> Checked {
    const CHECK: &str = "widths-held-keys";
    let (x, y) = holding(tab, CHECK)?;
    let keyed = keys_on_held(tab, CHECK);
    mouse(tab, "mouseReleased", x + 30, y, false, 1);
    keyed?;
    let want =
        r#"{"left":262,"right":346,"kept":["262",null],"aria":[[262,180,480],[346,240,560]]}"#;
    columns(tab, CHECK, want)?;
    reload(tab, CHECK)?;
    columns(tab, CHECK, want)?;
    // Released, the keys work again.
    focus(tab, CHECK, "left")?;
    press(tab, HOME, false);
    columns(tab, CHECK, DEFAULTS)?;
    ok(CHECK, WIDE);
    Ok(())
}

/// Both held cases run, and a failure names each that failed.
fn held(tab: &mut Tab) -> Checked {
    match (held_against_pointers(tab), held_against_keys(tab)) {
        (Err(first), Err(second)) => Err(Failed::new(
            first.check,
            format!("{}; {}: {}", first.detail, second.check, second.detail),
        )),
        (first, second) => first.and(second),
    }
}

/// Drags past either end stop at the column's limits.
fn limits(tab: &mut Tab) -> Checked {
    const CHECK: &str = "widths-limits";
    tab.view(ROOMY);
    reload_with(tab, CHECK, None, None)?;
    columns(
        tab,
        CHECK,
        r#"{"left":232,"right":360,"kept":[null,null],"aria":[[232,180,480],[360,240,560]]}"#,
    )?;
    drag_to(tab, CHECK, "left", 1590)?;
    columns(
        tab,
        CHECK,
        r#"{"left":480,"right":360,"kept":["480",null],"aria":[[480,180,480],[360,240,560]]}"#,
    )?;
    drag_to(tab, CHECK, "left", 2)?;
    columns(
        tab,
        CHECK,
        r#"{"left":180,"right":360,"kept":["180",null],"aria":[[180,180,480],[360,240,560]]}"#,
    )?;
    drag_to(tab, CHECK, "right", 100)?;
    columns(
        tab,
        CHECK,
        r#"{"left":180,"right":560,"kept":["180","560"],"aria":[[180,180,480],[560,240,560]]}"#,
    )?;
    drag_to(tab, CHECK, "right", 1598)?;
    columns(
        tab,
        CHECK,
        r#"{"left":180,"right":240,"kept":["180","240"],"aria":[[180,180,480],[240,240,560]]}"#,
    )?;
    ok(CHECK, ROOMY);
    Ok(())
}

/// A narrower window bounds what shows, the right column first, and keeps what is stored until
/// the owner moves a handle to another width; a wider one shows the kept widths again.
fn constrained(tab: &mut Tab) -> Checked {
    const CHECK: &str = "widths-constrained";
    const ROOM: &str =
        r#"{"left":480,"right":560,"kept":["480","560"],"aria":[[480,180,480],[560,240,560]]}"#;
    const TIGHT: &str =
        r#"{"left":480,"right":260,"kept":["480","560"],"aria":[[480,180,480],[260,240,260]]}"#;
    tab.view(ROOMY);
    reload_with(tab, CHECK, Some("480"), Some("560"))?;
    columns(tab, CHECK, ROOM)?;
    tab.eval("window.__aeSame = 1")
        .map_err(|error| Failed::new(CHECK, error))?;
    tab.view(LEAST);
    columns(tab, CHECK, TIGHT)?;
    // Neither a press, nor a drag or key past the most the window allows, rewrites the store.
    click(tab, CHECK, "right", 1)?;
    drag(tab, CHECK, "right", -40)?;
    focus(tab, CHECK, "right")?;
    press(tab, LEFTWARD, false);
    columns(tab, CHECK, TIGHT)?;
    tab.view(ROOMY);
    columns(tab, CHECK, ROOM)?;
    tab.holds(
        CHECK,
        "return {ok: window.__aeSame === 1, saw: window.__aeSame};",
        "",
    )?;
    tab.view(LEAST);
    columns(tab, CHECK, TIGHT)?;
    focus(tab, CHECK, "left")?;
    press(tab, LEFTWARD, false);
    columns(
        tab,
        CHECK,
        r#"{"left":464,"right":276,"kept":["464","560"],"aria":[[464,180,480],[276,240,276]]}"#,
    )?;
    ok(CHECK, LEAST);
    Ok(())
}

/// A stored width outside its limits shows as the nearer one, an unreadable one as the default,
/// and neither is rewritten by a load.
fn stored(tab: &mut Tab) -> Checked {
    const CHECK: &str = "widths-stored";
    tab.view(WIDE);
    for (left, right, want) in [
        (
            "abc",
            "9999",
            r#"{"left":232,"right":560,"kept":["abc","9999"],"aria":[[232,180,480],[560,240,560]]}"#,
        ),
        (
            "   ",
            "100",
            r#"{"left":232,"right":240,"kept":["   ","100"],"aria":[[232,180,480],[240,240,560]]}"#,
        ),
        (
            "9999",
            "",
            r#"{"left":480,"right":346,"kept":["9999",""],"aria":[[480,180,480],[346,240,560]]}"#,
        ),
        (
            "-5",
            "0x200",
            r#"{"left":180,"right":346,"kept":["-5","0x200"],"aria":[[180,180,480],[346,240,560]]}"#,
        ),
        (
            " 300 ",
            "3.5e2",
            r#"{"left":300,"right":346,"kept":[" 300 ","3.5e2"],"aria":[[300,180,480],[346,240,560]]}"#,
        ),
    ] {
        reload_with(tab, CHECK, Some(left), Some(right))?;
        columns(tab, CHECK, want)?;
    }
    ok(CHECK, WIDE);
    Ok(())
}

/// The standing line's right padding.
const STANDING_EDGE: &str = r"
const saw = getComputedStyle(document.querySelector('[data-role=standing]')).paddingRight;
return {ok: saw === want, saw};
";

/// Below 1100 px the kept widths are ignored: two 240 px columns, then one view, without handles.
/// There the standing line keeps its 16 px right padding; the 232 px default needs 4.
fn narrow(tab: &mut Tab, out: Option<&Path>) -> Checked {
    const CHECK: &str = "widths-narrow";
    const MIDDLE: &str = r#"{"left":240,"right":240,"kept":["480","560"],"aria":null}"#;
    let kept = r#"["480","560"]"#;
    tab.view(Cell { width: 900, ..WIDE });
    reload_with(tab, CHECK, Some("480"), Some("560"))?;
    columns(tab, CHECK, MIDDLE)?;
    for width in [1099, 760] {
        tab.view(Cell { width, ..WIDE });
        columns(tab, CHECK, MIDDLE)?;
        tab.until(CHECK, STANDING_EDGE, "16px", PAGE_WAIT)?;
    }
    tab.view(LEAST);
    columns(
        tab,
        CHECK,
        r#"{"left":480,"right":260,"kept":["480","560"],"aria":[[480,180,480],[260,240,260]]}"#,
    )?;
    tab.until(CHECK, STANDING_EDGE, "4px", PAGE_WAIT)?;
    tab.view(Cell {
        width: 759,
        ..PHONE
    });
    tab.until(CHECK, ONE_VIEW, kept, PAGE_WAIT)?;
    tab.until(CHECK, STANDING_EDGE, "16px", PAGE_WAIT)?;
    tab.view(PHONE);
    tab.click_selector(CHECK, "[data-role=view-topics]")?;
    tab.until(CHECK, ONE_VIEW, kept, PAGE_WAIT)?;
    picture(tab, out, "phone-topics-360", None)?;
    picture(tab, out, "sidebar-top-phone", Some((360, 320)))?;
    tab.click_selector(CHECK, "[data-role=view-chat]")?;
    tab.until(CHECK, ONE_VIEW, kept, PAGE_WAIT)?;
    picture(tab, out, "phone-chat-360", None)?;
    tab.view(WIDE);
    columns(
        tab,
        CHECK,
        r#"{"left":480,"right":560,"kept":["480","560"],"aria":[[480,180,480],[560,240,560]]}"#,
    )?;
    ok(CHECK, PHONE);
    Ok(())
}

/// A finger moves a handle as the mouse does.
fn touched(tab: &mut Tab) -> Checked {
    const CHECK: &str = "widths-touch";
    tab.view(WIDE);
    reload_with(tab, CHECK, None, None)?;
    columns(tab, CHECK, DEFAULTS)?;
    touch_emulation(tab, true);
    let moved = spot(tab, CHECK, "left").map(|(x, y)| {
        finger(tab, "touchStart", Some((x, y)));
        finger(tab, "touchMove", Some((x + 20, y)));
        finger(tab, "touchMove", Some((x + 40, y)));
        finger(tab, "touchEnd", None);
    });
    touch_emulation(tab, false);
    moved?;
    columns(
        tab,
        CHECK,
        r#"{"left":272,"right":346,"kept":["272",null],"aria":[[272,180,480],[346,240,560]]}"#,
    )?;
    ok(CHECK, WIDE);
    Ok(())
}

pub(super) fn check_widths(tab: &mut Tab, out: Option<&Path>) -> Checked {
    let rig = smoke_rig();
    super::web_theme_browser_spec::seed(&rig)?;
    let listener = start_listener(&rig.scratch);
    let result = (|| {
        tab.view(WIDE);
        drop(tab.eval("window.__aeStale = 1"));
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new("widths-start", error));
        }
        tab.until("widths-start", READY, "", PAGE_WAIT)?;
        defaults(tab, out)?;
        dragged(tab, out)?;
        keys(tab)?;
        held(tab)?;
        limits(tab)?;
        constrained(tab)?;
        stored(tab)?;
        narrow(tab, out)?;
        touched(tab)?;
        // The port may serve a later listener: leave nothing under this origin.
        reload_with(tab, "widths-end", None, None)
    })();
    let result = super::stage_end(tab, "widths-census", listener.addr(), result);
    listener.shutdown();
    result
}
