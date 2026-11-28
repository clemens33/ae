//! Desktop layout and keyboard acceptance through Chrome and a live listener.

use std::path::Path;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, SEND_WAIT, Tab, Value, ok, smoke_rig,
    start_listener,
};

const WIDE: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const COMPOSER: &str = ".composer textarea";
const LAYOUT: &str = r"
const main = document.querySelector('main');
const left = document.querySelector('nav[aria-label=Topics]');
let outer = left;
while (outer?.parentElement && outer.parentElement !== main) outer = outer.parentElement;
const rect = node => node?.getBoundingClientRect()?.toJSON();
const a = rect(outer), b = rect(main?.querySelector('.chat')), c = rect(main?.querySelector('.panel'));
const near = (x, y) => Math.abs(x - y) <= 1;
const saw = {a, b, c, chatWidth: Math.round(b?.width), innerWidth, scrollWidth: document.documentElement.scrollWidth};
return {ok: !!a && !!b && !!c && Math.abs(innerWidth - Number(want)) <= 1 &&
    a.width > 0 && b.width > 0 && c.width > 0 && near(a.width, c.width) &&
    near(a.top, c.top) && near(a.top, b.top) && a.right <= b.left + 1 &&
    b.right <= c.left + 1 && near(b.left - a.right, c.left - b.right) &&
    near(b.left + b.right, innerWidth) && near(a.left + c.right, innerWidth) &&
    saw.scrollWidth <= innerWidth, saw};
";

fn page(tab: &mut Tab, run: impl FnOnce(&mut Tab, &Rig) -> Checked) -> Checked {
    let rig = smoke_rig();
    let listener = start_listener(&rig.scratch);
    let result = (|| {
        tab.view(WIDE);
        drop(tab.eval("window.__aeStale = 1"));
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new("p2-start", error));
        }
        tab.until("p2-start", READY, "", PAGE_WAIT)?;
        run(tab, &rig)
    })();
    listener.shutdown();
    result
}

fn layout(tab: &mut Tab, out: Option<&Path>) -> Checked {
    const CHECK: &str = "p2-desktop-layout";
    let mut wide_chat = 0;
    for width in [1100, 1200, 1440, 1920, 2400] {
        let height = if width == 1200 { 800 } else { WIDE.height };
        let cell = Cell {
            width,
            height,
            ..WIDE
        };
        tab.view(cell);
        let seen = tab.until(CHECK, LAYOUT, &width.to_string(), PAGE_WAIT)?;
        let chat = seen.get("saw").and_then(|value| value.get("chatWidth"));
        if width == 1200 {
            tab.shot(out, cell, false)
                .map_err(|why| Failed::new(CHECK, why))?;
        }
        if width == 1920 {
            wide_chat = chat.and_then(pixels).unwrap_or_default();
        }
        if width == 2400 {
            let current = chat.and_then(pixels).unwrap_or_default();
            if !(600..=800).contains(&wide_chat) || wide_chat.abs_diff(current) > 1 {
                return Err(Failed::new(
                    CHECK,
                    format!("chat width grew from {wide_chat} px to {current} px on widening"),
                ));
            }
        }
    }
    ok(CHECK, WIDE);
    Ok(())
}

fn pixels(value: &Value) -> Option<u64> {
    match value {
        Value::Num(n) => u64::try_from(*n).ok(),
        _ => None,
    }
}

fn status(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "p2-orchestrator-status";
    const STATUS: &str = r"
const [version, name, standing] = JSON.parse(want);
const main = document.querySelector('main');
let left = document.querySelector('nav[aria-label=Topics]');
while (left?.parentElement && left.parentElement !== main) left = left.parentElement;
const text = node => node?.innerText?.trim().replace(/\s+/g, ' ') || '';
const wanted = node => {
  const body = text(node);
  return body.includes('ae ' + version) && body.includes(name) && body.includes(standing);
};
const nodes = [...left?.querySelectorAll('*') || []].filter(wanted);
const line = nodes.findLast(n => ![...n.children].some(wanted)) || (wanted(left) ? left : null);
const box = line?.getBoundingClientRect(), outer = left?.getBoundingClientRect();
const top = document.querySelector('.app > header, .app > [role=banner], .app > .top');
const seat = line?.querySelector('[data-role=seat]')?.textContent || '';
const versionText = line?.querySelector('[data-role=version]')?.textContent || '';
const expectedSeat = name + ' · ' + standing;
const reason = seat.slice(expectedSeat.length + 3).trim();
const shownSeat = standing === 'proven' ? seat === expectedSeat :
    seat.startsWith(expectedSeat + ' · ') && !!reason &&
    (standing !== 'gap' || reason.includes('damaged meta_agent role claim'));
const saw = {top: !!top, line: text(line), seat, box: box?.toJSON(), outer: outer?.toJSON()};
return {ok: !!box && !!outer && !top && shownSeat && outer.top <= 2 && box.height > 0 &&
    box.bottom <= innerHeight && outer.bottom - box.bottom <= 40 &&
    versionText === 'ae ' + version && !/\bcore\b/i.test(text(line)) &&
    !line.querySelector('button,input'), saw};
";
    const OPTIONS: &str = r"
const buttons = [...document.querySelectorAll('[data-item=D61] [data-action=choose]')];
const disabled = want === 'stopped';
const saw = buttons.map(b => ({disabled: b.matches(':disabled'), reason: b.title}));
return {ok: saw.length === 2 && saw.every(b => b.disabled === disabled &&
    b.reason === (disabled ? 'No proven orchestrator to send to' : '')), saw};
";
    let expected = |standing: &str| {
        let name = if standing == "gap" {
            "no orchestrator"
        } else {
            rig.session.as_str()
        };
        Value::Arr(vec![
            Value::str("web-smoke"),
            Value::str(name),
            Value::str(standing),
        ])
        .render()
    };
    tab.until(CHECK, STATUS, &expected("proven"), PAGE_WAIT)?;
    let items = ae::desk::parse_input(
        b"DECIDE\nD61 | P2 route choice? 1) Go 2) Wait (recommend 2) #smoke\n",
    )
    .unwrap_or_else(|why| panic!("P2 route choice fixture: {why:?}"));
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .unwrap_or_else(|why| panic!("publish P2 route choice fixture: {why:?}"));
    tab.click_selector(CHECK, "button[data-role=side-row][data-slug=smoke]")?;
    tab.until(CHECK, OPTIONS, "proven", PAGE_WAIT)?;
    let missing = rig.scratch.join("p2-missing-socket");
    ae::meta::rewrite(&rig.dir, "tmux_server_kind", Some("socket"))
        .unwrap_or_else(|error| panic!("P2 stopped selector kind: {error:?}"));
    ae::meta::rewrite(&rig.dir, "tmux_server", missing.to_str())
        .unwrap_or_else(|error| panic!("P2 stopped selector: {error:?}"));
    tab.until(CHECK, STATUS, &expected("stopped"), PAGE_WAIT)?;
    tab.until(CHECK, OPTIONS, "stopped", PAGE_WAIT)?;
    ae::meta::rewrite(&rig.dir, "meta_agent", Some("damaged"))
        .unwrap_or_else(|error| panic!("P2 damaged role fixture: {error:?}"));
    tab.until(CHECK, STATUS, &expected("gap"), PAGE_WAIT)?;
    ok(CHECK, WIDE);
    Ok(())
}

pub(super) fn enter(tab: &mut Tab, modifiers: i64) {
    for kind in ["keyDown", "keyUp"] {
        let mut fields = vec![
            ("type", Value::str(kind)),
            ("key", Value::str("Enter")),
            ("code", Value::str("Enter")),
            ("windowsVirtualKeyCode", Value::Num(13)),
            ("modifiers", Value::Num(modifiers)),
        ];
        if kind == "keyDown" {
            fields.push(("text", Value::str("\r")));
            fields.push(("unmodifiedText", Value::str("\r")));
        }
        tab.call("Input.dispatchKeyEvent", Value::obj(fields));
    }
}

fn keyboard(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "p2-composer-enter";
    const DRAFT: &str = "P2 keyboard draft";
    tab.holds(
        CHECK,
        r"const saw = document.querySelector('.composer')?.innerText;
        return {ok: /\bEnter\b/.test(saw) && /\bAlt\s*\+\s*Enter\b/.test(saw) &&
          !/\b(?:Ctrl|Control)\s*\+\s*Enter\b/.test(saw), saw};",
        "",
    )?;
    tab.click_selector(CHECK, COMPOSER)?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(DRAFT))]),
    );
    enter(tab, 1);
    enter(tab, 8);
    tab.holds(
        CHECK,
        r"const saw = document.querySelector('.composer textarea')?.value;
        return {ok: saw === want + '\n\n', saw};",
        DRAFT,
    )?;
    tab.holds(
        CHECK,
        r"
        const input = document.querySelector('.composer textarea');
        const request = window.fetch.bind(window);
        window.p2Nonces = 0;
        window.p2Posts = [];
        window.fetch = (url, init) => {
            if (url === '/api/nonce') window.p2Nonces++;
            if (url === '/api/send') window.p2Posts.push(init.body);
            return request(url, init);
        };
        input.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', code: 'Enter',
            isComposing: true, bubbles: true, cancelable: true}));
        await new Promise(done => setTimeout(done, 0));
        const saw = {value: input.value, nonces: window.p2Nonces, posts: window.p2Posts};
        return {ok: saw.value === want + '\n\n' && saw.nonces === 0 && saw.posts.length === 0, saw};
        ",
        DRAFT,
    )?;
    tab.holds(
        CHECK,
        r"
        const input = document.querySelector('.composer textarea');
        const duplicate = event => {
          if (event.target !== input || event.key !== 'Enter' || !event.isTrusted) return;
          document.removeEventListener('keydown', duplicate);
          // Bubbling has reached the document after the textarea handler.
          // Re-enter before Chrome returns from that same physical key.
          input.dispatchEvent(new KeyboardEvent('keydown',
            {key: 'Enter', code: 'Enter', bubbles: true, cancelable: true}));
        };
        document.addEventListener('keydown', duplicate);
        return {ok: true};
        ",
        "",
    )?;
    enter(tab, 0);
    tab.until(
        CHECK,
        r"const saw = document.querySelector('.composer .receipt.k-sent')?.textContent;
         const bodies = new Set(window.p2Posts); const nonces = window.p2Nonces;
         const posts = [...bodies].map(body => JSON.parse(body));
         return {ok: !!saw && document.querySelector('.composer textarea')?.value === '' &&
         nonces === 1 && posts.length === 1 && posts[0].text === want + '\n\n',
         saw: {receipt: saw, nonces, posts}};",
        DRAFT,
        SEND_WAIT,
    )?;
    let line = format!(" from human:chat: {DRAFT}\n");
    let count = rig.submitted().matches(&line).count();
    if count != 1 || rig.enter_count() != 1 {
        return Err(Failed::new(
            CHECK,
            format!("expected a single carried draft, saw {count} matching lines"),
        ));
    }
    ok(CHECK, WIDE);
    Ok(())
}

const RECORD: &str = r"
const real = window.fetch.bind(window);
const sent = window.__p2Lines = {nonces: 0, posts: [], receipts: []};
window.fetch = async (url, init) => {
  if (url === '/api/nonce') sent.nonces++;
  if (url !== '/api/send') return real(url, init);
  const body = JSON.parse(init.body);
  sent.posts.push(body);
  const response = await real(url, init);
  if (response.status === 200) sent.receipts.push([body.text, await response.clone().json()]);
  return response;
};
return {ok: true};
";

fn insert(tab: &mut Tab, text: &str) {
    tab.call("Input.insertText", Value::obj([("text", Value::str(text))]));
}

fn no_line_attempt(tab: &mut Tab, check: &'static str, field: &str, value: &str) -> Checked {
    let names = Value::Arr(vec![Value::str(field), Value::str(value)]).render();
    tab.holds(
        check,
        r"
        const [field, value] = JSON.parse(want);
        const input = document.querySelector(field);
        if (!input || document.activeElement !== input) return {ok: false, saw: 'no field focus'};
        window.__p2Count = window.__p2Lines.nonces;
        input.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', code: 'Enter',
          isComposing: true, bubbles: true, cancelable: true}));
        return {ok: input.value === value, saw: input.value};
        ",
        &names,
    )?;
    enter(tab, 1);
    enter(tab, 8);
    tab.holds(
        check,
        r"
        const [field, value] = JSON.parse(want);
        const saw = {value: document.querySelector(field)?.value, nonces: __p2Lines.nonces};
        return {ok: saw.value === value && saw.nonces === window.__p2Count, saw};
        ",
        &names,
    )
}

fn line_enter(tab: &mut Tab, field: &str, text: &str, expected: &str, number: i64) -> Checked {
    const CHECK: &str = "p2-line-keys";
    tab.click_selector(CHECK, field)?;
    tab.holds(
        CHECK,
        "document.querySelector(want).select(); return {ok: true};",
        field,
    )?;
    insert(tab, text);
    no_line_attempt(tab, CHECK, field, text)?;
    enter(tab, 0);
    let wanted = Value::Arr(vec![Value::str(expected), Value::Num(number)]).render();
    tab.until(
        CHECK,
        r"
        const [text, number] = JSON.parse(want);
        const saw = __p2Lines;
        const current = saw.posts.filter(post => post.text === text);
        return {ok: saw.nonces === number && current.length > 0 &&
          current.every(post => post.nonce === current[0].nonce) &&
          saw.receipts.some(([line, receipt]) => line === text && receipt.outcome === 'sent'), saw};
        ",
        &wanted,
        SEND_WAIT,
    )?;
    Ok(())
}

fn lines(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "p2-line-keys";
    const TOPIC: &str = ".new-topic";
    const TITLE: &str = ".new-topic [data-field=title]";
    let items = ae::desk::parse_input(b"DECIDE\nD67 | P2 type an answer #calm\n")
        .unwrap_or_else(|error| panic!("P2 decision fixture: {error:?}"));
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .unwrap_or_else(|error| panic!("publish the P2 board: {error:?}"));
    tab.holds(CHECK, RECORD, "")?;
    line_enter(
        tab,
        TITLE,
        "P2 one topic",
        "#p2-one-topic new P2 one topic",
        1,
    )?;
    tab.click_selector(CHECK, TITLE)?;
    insert(tab, "P2 second topic");
    tab.click_selector(CHECK, &format!("{TOPIC} [data-action=edit-slug]"))?;
    let slug = ".new-topic [data-field=slug]";
    line_enter(
        tab,
        slug,
        "p2-own-slug",
        "#p2-own-slug new P2 second topic",
        2,
    )?;

    tab.click_selector(CHECK, "button[data-role=side-row][data-slug=calm]")?;
    tab.until(
        CHECK,
        "const saw = document.querySelector('[data-panel=topic][data-slug=calm]'); return {ok: !!saw, saw: saw?.textContent};",
        "",
        PAGE_WAIT,
    )?;
    line_enter(
        tab,
        "[data-item=D67] [data-field=answer]",
        "P2 answer",
        "D67 P2 answer",
        3,
    )?;
    tab.click_selector(CHECK, "[data-item=D67] [data-action=talk]")?;
    line_enter(
        tab,
        "[data-item=D67] [data-field=talk]",
        "P2 why",
        "#calm D67: P2 why",
        4,
    )?;
    tab.click_selector(CHECK, "button[data-role=side-all]")?;
    tab.click_selector(CHECK, "[data-action=toggle-group]")?;
    tab.click_selector(CHECK, "button[data-role=side-row][data-slug=s2-m]")?;
    tab.until(
        CHECK,
        "const b = document.querySelector('[data-panel=topic][data-slug=s2-m] button.cl-line'); return {ok: !!b && !b.disabled, saw: b?.outerHTML};",
        "",
        PAGE_WAIT,
    )?;
    tab.click_selector(CHECK, "[data-panel=topic][data-slug=s2-m] button.cl-line")?;
    tab.until(
        CHECK,
        "const saw = document.querySelector('.walk input.reason')?.outerHTML; return {ok: !!saw, saw};",
        "",
        PAGE_WAIT,
    )?;
    line_enter(
        tab,
        ".walk input.reason",
        "P2 close reason",
        "#s2-m close P2 close reason",
        5,
    )?;
    if rig.enter_count() != 5 {
        return Err(Failed::new(
            CHECK,
            "expected one seat input from each of five fields",
        ));
    }
    ok(CHECK, WIDE);
    Ok(())
}

const BAR: &str = r"
const form = document.querySelector('.composer');
const bar = form?.querySelector('[data-role=composer-bar]');
const hint = form?.querySelector('[data-role=keys]');
const input = form?.querySelector('textarea'), send = form?.querySelector('button.send');
const chip = form?.querySelector('[data-role=tag-chip][data-slug=smoke]');
const chat = document.querySelector('main .chat');
if (!bar || !input || !send || !chip || !hint || !chat) return {ok: false, saw: form?.outerHTML};
const bounds = node => node.getBoundingClientRect();
const a = bounds(bar), b = bounds(input), s = bounds(send), c = bounds(chip);
const h = bounds(hint), layout = bounds(chat);
const enclosed = r => r.left >= a.left && r.right <= a.right && r.top >= a.top && r.bottom <= a.bottom;
const outline = node => getComputedStyle(node).outlineStyle !== 'none' &&
    parseFloat(getComputedStyle(node).outlineWidth) > 0;
const border = parseFloat(getComputedStyle(bar).borderTopWidth);
const focused = bar.contains(document.activeElement);
const saw = {height: Math.round(a.height), bottom: Math.round(a.bottom),
    scroll: input.scrollHeight, available: input.clientHeight, width: Math.round(a.width),
    border, shared: outline(bar), fieldOutline: outline(input), focused};
return {ok: [b, s, c].every(enclosed) && bar.contains(input) && bar.contains(send) && bar.contains(chip) &&
    c.left < b.left && s.left >= b.right && s.right >= a.right - 12 &&
    a.width <= 760 + 1 && Math.abs(a.left + a.right - layout.left - layout.right) <= 2 &&
    a.width >= Math.min(layout.width - 48, 760) && layout.bottom - a.bottom < 40 &&
    h.top >= a.bottom - 1 && h.bottom <= layout.bottom && border > 0 &&
    saw.shared === focused && !saw.fieldOutline &&
    (want !== 'focused' || focused), saw};
";

fn bar_metrics(tab: &mut Tab, check: &'static str, need_focus: bool) -> Result<[i64; 4], Failed> {
    let state = if need_focus { "focused" } else { "" };
    let result = tab.until(check, BAR, state, PAGE_WAIT)?;
    let values = ["height", "bottom", "scroll", "available"].map(|key| {
        match result.get("saw").and_then(|facts| facts.get(key)) {
            Some(Value::Num(value)) => *value,
            _ => 0,
        }
    });
    if values.contains(&0) {
        return Err(Failed::new(check, result.render()));
    }
    Ok(values)
}

fn composer_bar(tab: &mut Tab, _: &Rig) -> Checked {
    const CHECK: &str = "p2-composer-bar";
    tab.click_selector(CHECK, "button[data-role=side-row][data-slug=smoke]")?;
    tab.click_selector(CHECK, COMPOSER)?;
    insert(tab, "P2 composing");
    let [initial, bottom, ..] = bar_metrics(tab, CHECK, true)?;
    insert(tab, "\nshort line".repeat(8).as_str());
    let [larger, after, ..] = bar_metrics(tab, CHECK, true)?;
    insert(tab, "\nmore text".repeat(40).as_str());
    let [capped, capped_bottom, scroll, visible] = bar_metrics(tab, CHECK, true)?;
    insert(tab, "\nstill more".repeat(16).as_str());
    let [same, same_bottom, more, same_visible] = bar_metrics(tab, CHECK, true)?;
    if !(initial < larger
        && larger < capped
        && capped.abs_diff(same) <= 1
        && [after, capped_bottom, same_bottom]
            .iter()
            .all(|y| y.abs_diff(bottom) <= 1)
        && scroll > visible
        && more > scroll
        && visible == same_visible)
    {
        return Err(Failed::new(
            CHECK,
            format!(
                "bar heights {initial}/{larger}/{capped}/{same}; bottom {bottom}/{after}/{capped_bottom}/{same_bottom}; draft {scroll}/{more} scrolls in {visible}/{same_visible}"
            ),
        ));
    }
    tab.holds(
        CHECK,
        "const b = document.querySelector('.composer button.send'); b.focus(); return {ok: document.activeElement === b};",
        "",
    )?;
    bar_metrics(tab, CHECK, true)?;
    ok(CHECK, WIDE);
    Ok(())
}

pub(super) fn check_p2(tab: &mut Tab, out: Option<&Path>) -> Checked {
    page(tab, |tab, _| layout(tab, out))?;
    page(tab, status)?;
    page(tab, keyboard)?;
    page(tab, lines)?;
    page(tab, composer_bar)
}
