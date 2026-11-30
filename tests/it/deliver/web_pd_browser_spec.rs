//! Slice D: the rendered composer across desktop widths and a live breakpoint crossing.

use std::path::Path;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, Value, ok, smoke_rig, start_listener,
};

const SLUG: &str = "release-checkpoint-draft";
const TURN: &str = "The composer fixture has one real agent turn.";
const CONVERSATION: &str = "0199c0de-9900-4890-abcd-ef0123456789";
const SETUP: &str = "pd-composer-fixture";
const IDLE: &str = "pd-idle-composer";
const NARROW: &str = "pd-narrow-composer";
const DRAFT_CHECK: &str = "pd-three-line-draft";
const RESIZE: &str = "pd-live-resize";
const DRAFT: &str = "First line.\nSecond line.\nThird line.";
const WINDOW: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};
const EDGE: Cell = Cell {
    width: 760,
    ..WINDOW
};

fn seed(rig: &Rig) {
    let memo = format!(
        "2026-11-29T10:00:00Z\ttui\ttopic-{SLUG}\ttitle: Composer fixture | state: moving\n"
    );
    ae::store::open(&rig.dir)
        .append_memo(memo.as_bytes())
        .unwrap_or_else(|error| panic!("publish composer topic: {error}"));
    let home = rig.scratch.join("claude-pd");
    let project = home.join("projects/pd");
    std::fs::create_dir_all(&project)
        .unwrap_or_else(|error| panic!("create composer transcript project: {error}"));
    ae::meta::rewrite(&rig.dir, "harness_session.main", Some(CONVERSATION))
        .unwrap_or_else(|error| panic!("publish composer conversation: {error:?}"));
    ae::meta::rewrite(&rig.dir, "config_home.main", home.to_str())
        .unwrap_or_else(|error| panic!("publish composer transcript home: {error:?}"));
    // The console keeps replies to human turns. Seed the tagged owner turn first.
    let owner = Value::str(format!("#{SLUG} Check the composer fixture.")).render();
    let turn = Value::str(format!("#{SLUG} {TURN}")).render();
    let transcript = format!(
        concat!(
            r#"{{"type":"user","timestamp":"2037-11-29T09:59:00Z","message":{{"role":"user","content":{owner}}}}}"#,
            "\n",
            r#"{{"type":"assistant","timestamp":"2037-11-29T10:00:00Z","message":{{"role":"assistant","content":[{{"type":"text","text":{turn}}}]}}}}"#,
            "\n",
        ),
        owner = owner,
        turn = turn,
    );
    std::fs::write(project.join(format!("{CONVERSATION}.jsonl")), transcript)
        .unwrap_or_else(|error| panic!("write composer transcript: {error}"));
}

const SELECTED: &str = r"
const [slug, turn] = JSON.parse(want);
const chip = document.querySelector('[data-role=tag-chip]');
const agent = [...document.querySelectorAll('.stream .msg.k-assistant[data-tags]')]
  .find(row => row.dataset.tags.split(' ').includes(slug));
const saw = {chip: chip?.dataset.slug, label: chip?.querySelector('.tag-name')?.textContent,
  turn: agent?.querySelector('.bub')?.textContent};
return {ok: saw.chip === slug && slug.length === 24 && saw.label === '#' + slug &&
  saw.turn === '#' + slug + ' ' + turn, saw};
";

const DESKTOP_BOXES: &str = r"
const {width, dark, draft, tagged, destination} = JSON.parse(want);
const find = selector => document.querySelector(selector);
const rect = node => node?.getBoundingClientRect().toJSON();
const form = find('.composer'), editor = form?.querySelector('textarea');
const barNode = form?.querySelector('[data-role=composer-bar]');
const chipNode = form?.querySelector('[data-role=tag-chip]');
const sendNode = form?.querySelector('button.send');
const label = chipNode?.querySelector('.tag-name');
const [composer, bar, field, chip, close, send, agent] = [
  form, barNode, editor, chipNode, chipNode?.querySelector('[data-action=untag]'),
  sendNode, find('.stream .msg.k-assistant .bub'),
].map(rect);
const visible = box => box?.width > 0 && box.height > 0;
if (![composer, bar, field, send, agent].every(visible)) {
  return {ok: false, saw: {composer, bar, field, send, agent}};
}
const near = (one, other, tolerance = 1) => Math.abs(one - other) <= tolerance;
const contains = (outer, inner) => visible(inner) && inner.left >= outer.left - 1 &&
  inner.right <= outer.right + 1 && inner.top >= outer.top - 1 && inner.bottom <= outer.bottom + 1;
const center = box => (box.top + box.bottom) / 2;
const barStyle = getComputedStyle(barNode), fieldStyle = getComputedStyle(editor);
const left = bar.left + parseFloat(barStyle.borderLeftWidth) + parseFloat(barStyle.paddingLeft);
const right = bar.right - parseFloat(barStyle.borderRightWidth) - parseFloat(barStyle.paddingRight);
const line = parseFloat(fieldStyle.lineHeight);
const contentHeight = field.height - parseFloat(fieldStyle.paddingTop) - parseFloat(fieldStyle.paddingBottom)
  - parseFloat(fieldStyle.borderTopWidth) - parseFloat(fieldStyle.borderBottomWidth);
const checks = {
  viewport: innerWidth === width && document.documentElement.scrollWidth <= width &&
    matchMedia('(prefers-color-scheme: dark)').matches === dark,
  field: contains(bar, field) && near(field.left, left) && near(field.right, right),
  send: contains(bar, send) && send.top >= field.bottom - 1 && near(send.right, right) &&
    sendNode.disabled === (draft === ''),
  chip: tagged ? contains(bar, chip) && contains(chip, close) && near(chip.left, left) &&
    chip.top >= field.bottom - 1 && chip.right <= send.left + 1 && near(center(chip), center(send))
    : !chipNode,
  tagFits: !tagged || width < 1440 || label?.scrollWidth <= label?.clientWidth,
  edges: near(agent.left, bar.left) && near(agent.right, bar.right),
  text: editor.value === draft && editor.placeholder === destination &&
    !form.querySelector('[data-role=keys]'),
  compact: draft !== '' || (composer.height <= 100 && near(contentHeight, line)),
};
return {ok: Object.values(checks).every(Boolean), saw: {checks, width: innerWidth, composer,
  bar, field, chip, close, send, agent, left, right, line, contentHeight, placeholder: editor.placeholder}};
";

const NARROW_BOXES: &str = r"
const [width, destination] = JSON.parse(want);
const form = document.querySelector('.composer');
const editor = form?.querySelector('textarea');
const rect = selector => form?.querySelector(selector)?.getBoundingClientRect().toJSON();
const [bar, field, chip, send] = ['[data-role=composer-bar]', 'textarea', '[data-role=tag-chip]',
  'button.send'].map(rect);
if (!bar || !field || !chip || !send) return {ok: false, saw: {bar, field, chip, send}};
const fieldStyle = getComputedStyle(editor), formStyle = getComputedStyle(form);
const minHeight = parseFloat(fieldStyle.minHeight), lineHeight = parseFloat(fieldStyle.lineHeight);
const padding = style => ['paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft']
  .map(key => parseFloat(style[key]));
const formPadding = padding(formStyle), fieldPadding = padding(fieldStyle);
const hint = form.querySelector('[data-role=keys]');
const saw = {width: innerWidth, placeholder: editor.placeholder, hint: hint?.textContent, bar, field,
  chip, send, minHeight, lineHeight, formPadding, fieldPadding};
return {ok: innerWidth === width && document.documentElement.scrollWidth <= width &&
  saw.placeholder === destination && !hint && chip.right <= field.left + 1 &&
  field.right <= send.left + 1 && field.width > 0 && send.bottom <= bar.bottom &&
  formPadding.join(',') === '8,12,10,12' && fieldPadding.every(px => px === 6) &&
  Math.abs(minHeight - (2 * lineHeight + 12)) <= 1 && field.height >= minHeight - 1, saw};
";

const RECORD_IDLE: &str = r"
const field = document.querySelector('.composer textarea');
const bar = document.querySelector('[data-role=composer-bar]');
if (!field || !bar || document.activeElement !== field || field.value !== '') return {ok: false};
window.__pdDraft = {field, height: field.getBoundingClientRect().height,
  bottom: bar.getBoundingClientRect().bottom};
return {ok: true};
";

const GROWN: &str = r"
const saved = window.__pdDraft;
const field = document.querySelector('.composer textarea');
const bar = document.querySelector('[data-role=composer-bar]')?.getBoundingClientRect();
if (!saved || !field || !bar) return {ok: false};
const height = field.getBoundingClientRect().height;
const line = parseFloat(getComputedStyle(field).lineHeight);
const saw = {value: field.value, height, idleHeight: saved.height, line,
  scroll: field.scrollHeight, client: field.clientHeight, bottom: bar.bottom, before: saved.bottom};
return {ok: field === saved.field && field.value === want &&
  Math.abs(height - saved.height - 2 * line) <= 1 && field.scrollHeight <= field.clientHeight + 1 &&
  Math.abs(bar.bottom - saved.bottom) <= 1 && document.activeElement === field, saw};
";

const KEPT: &str = r"
const {width, draft, destination} = JSON.parse(want);
const fields = document.querySelectorAll('.composer textarea'), field = fields[0];
const saw = {width: innerWidth, count: fields.length, value: field?.value,
  sameField: field === window.__pdDraft?.field, focused: document.activeElement === field,
  start: field?.selectionStart, end: field?.selectionEnd, placeholder: field?.placeholder};
return {ok: saw.width === width && saw.count === 1 && saw.sameField && saw.value === draft &&
  saw.focused && saw.start === draft.length && saw.end === draft.length &&
  saw.placeholder === destination, saw};
";

const FOCUSED: &str = r"
const active = document.activeElement;
const saw = {tag: active?.tagName, name: active?.getAttribute('aria-label'), action: active?.dataset.action};
return {ok: active === document.querySelector(want), saw};
";

fn desktop_want(cell: Cell, draft: &str, tagged: bool, destination: &str) -> String {
    Value::obj([
        ("width", Value::Num(cell.width)),
        ("dark", Value::Bool(cell.dark)),
        ("draft", Value::str(draft)),
        ("tagged", Value::Bool(tagged)),
        ("destination", Value::str(destination)),
    ])
    .render()
}

fn desktop(tab: &mut Tab, stills: Option<&Path>, destination: &str) -> Checked {
    for cell in [
        WINDOW,
        Cell {
            dark: false,
            ..WINDOW
        },
        Cell {
            width: 1440,
            height: 900,
            ..WINDOW
        },
        Cell {
            width: 1440,
            height: 900,
            dark: false,
        },
        EDGE,
    ] {
        tab.view(cell);
        let want = desktop_want(cell, "", true, destination);
        let result = tab.until(IDLE, DESKTOP_BOXES, &want, PAGE_WAIT);
        let shot = if cell.width == EDGE.width {
            Ok(())
        } else {
            tab.shot(stills, cell, result.is_err())
        };
        result?;
        shot.map_err(|why| Failed::new(IDLE, why))?;
        ok(IDLE, cell);
    }
    Ok(())
}

fn narrow_want(width: i64, destination: &str) -> String {
    Value::Arr(vec![Value::Num(width), Value::str(destination)]).render()
}

fn mobile(tab: &mut Tab, destination: &str) -> Checked {
    for width in [759, 360] {
        let cell = Cell { width, ..WINDOW };
        tab.view(cell);
        tab.until(
            NARROW,
            NARROW_BOXES,
            &narrow_want(width, destination),
            PAGE_WAIT,
        )?;
        ok(NARROW, cell);
    }
    Ok(())
}

fn draft(tab: &mut Tab, destination: &str) -> Checked {
    tab.view(WINDOW);
    tab.click_selector(DRAFT_CHECK, ".composer textarea")?;
    tab.holds(DRAFT_CHECK, RECORD_IDLE, "")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(DRAFT))]),
    );
    tab.until(DRAFT_CHECK, GROWN, DRAFT, PAGE_WAIT)?;
    tab.holds(
        DRAFT_CHECK,
        DESKTOP_BOXES,
        &desktop_want(WINDOW, DRAFT, true, destination),
    )?;
    ok(DRAFT_CHECK, WINDOW);

    for width in [759, 760, 759] {
        let cell = Cell { width, ..WINDOW };
        tab.view(cell);
        let want = Value::obj([
            ("width", Value::Num(width)),
            ("draft", Value::str(DRAFT)),
            ("destination", Value::str(destination)),
        ]);
        tab.until(RESIZE, KEPT, &want.render(), PAGE_WAIT)?;
        if width == EDGE.width {
            tab.holds(
                RESIZE,
                DESKTOP_BOXES,
                &desktop_want(cell, DRAFT, true, destination),
            )?;
        } else {
            tab.holds(RESIZE, NARROW_BOXES, &narrow_want(width, destination))?;
        }
        ok(RESIZE, cell);
    }
    Ok(())
}

fn tab_key(tab: &mut Tab, modifiers: i64) {
    for kind in ["keyDown", "keyUp"] {
        tab.call(
            "Input.dispatchKeyEvent",
            Value::obj([
                ("type", Value::str(kind)),
                ("key", Value::str("Tab")),
                ("code", Value::str("Tab")),
                ("windowsVirtualKeyCode", Value::Num(9)),
                ("modifiers", Value::Num(modifiers)),
            ]),
        );
    }
}

fn untagged(tab: &mut Tab, destination: &str) -> Checked {
    const CHECK: &str = "pd-composer-controls";
    const CHIP: &str = ".composer [data-action=untag]";
    tab.view(EDGE);
    tab.holds(CHECK, FOCUSED, ".composer textarea")?;
    tab_key(tab, 0);
    tab.holds(CHECK, FOCUSED, ".composer .send")?;
    tab_key(tab, 8);
    tab.holds(CHECK, FOCUSED, ".composer textarea")?;
    tab_key(tab, 8);
    tab.holds(CHECK, FOCUSED, CHIP)?;
    tab.click_selector(CHECK, CHIP)?;
    tab.until(
        CHECK,
        DESKTOP_BOXES,
        &desktop_want(EDGE, DRAFT, false, destination),
        PAGE_WAIT,
    )?;
    ok(CHECK, EDGE);
    Ok(())
}

fn matching_route(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "pd-matching-route";
    ae::meta::rewrite(&rig.dir, "seat.main", Some(rig.session.as_str()))
        .map_err(|why| Failed::new(CHECK, format!("set the main seat name: {why:?}")))?;
    let destination = format!("Message {}", rig.session);
    for cell in [
        EDGE,
        Cell {
            width: 360,
            ..WINDOW
        },
    ] {
        tab.view(cell);
        tab.until(
            CHECK,
            "const saw = document.querySelector('.composer textarea')?.placeholder; return {ok: saw === want, saw};",
            &destination,
            PAGE_WAIT,
        )?;
        ok(CHECK, cell);
    }
    Ok(())
}

pub(super) fn check_pd(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    seed(&rig);
    let listener = start_listener(&rig.scratch);
    let result = (|| {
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
        tab.click_selector(
            SETUP,
            &format!("button[data-role=side-row][data-slug={SLUG}]"),
        )?;
        let expected = Value::Arr(vec![Value::str(SLUG), Value::str(TURN)]).render();
        tab.until(SETUP, SELECTED, &expected, PAGE_WAIT)?;
        ok(SETUP, WINDOW);
        let stills = out.map(|root| root.join("pd-composer"));
        if let Some(dir) = &stills {
            std::fs::create_dir_all(dir).map_err(|error| Failed::new(SETUP, error.to_string()))?;
        }
        let destination = format!("Message tui in {}", rig.session);
        desktop(tab, stills.as_deref(), &destination)?;
        mobile(tab, &destination)?;
        draft(tab, &destination)?;
        untagged(tab, &destination)?;
        matching_route(tab, &rig)
    })();
    let result = super::stage_end(tab, "pd-census", listener.addr(), result);
    listener.shutdown();
    result.err().map(|failed| {
        format!(
            "web-smoke FAILED at {} (slice D composer): {}",
            failed.check, failed.detail
        )
    })
}
