//! Measure the rendered desktop chat and keep the narrow view layout.

use std::fmt::Write as _;
use std::path::Path;

use super::{
    CELLS, Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, Value, ok, smoke_rig, start_listener,
};

const SLUG: &str = "p7-wide-msg-tagx";
const CONVERSATION: &str = "0199c0de-7722-4890-abcd-ef0123456789";
const SETUP: &str = "p7-layout-fixture";
const DESKTOP: &str = "p7-desktop-geometry";
const MOBILE: &str = "p7-mobile-geometry";

fn seed(rig: &Rig) {
    ae::store::open(&rig.dir)
        .append_memo(
            format!("2026-11-24T10:00:00Z\ttui\ttopic-{SLUG}\ttitle: Layout fit | state: moving\n")
                .as_bytes(),
        )
        .unwrap_or_else(|error| panic!("publish P7 topic: {error}"));
    let home = rig.scratch.join("claude-p7");
    let project = home.join("projects/p7");
    std::fs::create_dir_all(&project)
        .unwrap_or_else(|error| panic!("create P7 transcript project: {error}"));
    ae::meta::rewrite(&rig.dir, "harness_session.main", Some(CONVERSATION))
        .unwrap_or_else(|error| panic!("publish P7 conversation: {error:?}"));
    ae::meta::rewrite(&rig.dir, "config_home.main", home.to_str())
        .unwrap_or_else(|error| panic!("publish P7 transcript home: {error:?}"));

    // Both voices exercise an ordinary bubble. Enough turns make the stream
    // scroll even when the viewport and the chat are both wide.
    let mut log = String::new();
    for minute in 0..24 {
        let at = format!("2037-11-24T11:{minute:02}:00Z");
        let owner = Value::str(format!("#{SLUG} Fixture owner turn {minute}")).render();
        let agent = Value::str(format!("#{SLUG} Fixture agent turn {minute}")).render();
        writeln!(
            log,
            concat!(
                r#"{{"type":"user","timestamp":"{at}","message":{{"role":"user","content":{owner}}}}}"#,
                "\n",
                r#"{{"type":"assistant","timestamp":"{at}","message":{{"role":"assistant","content":[{{"type":"text","text":{agent}}}]}}}}"#,
            ),
            at = at,
            owner = owner,
            agent = agent,
        )
        .unwrap_or_else(|error| panic!("encode P7 transcript: {error}"));
    }
    std::fs::write(project.join(format!("{CONVERSATION}.jsonl")), log)
        .unwrap_or_else(|error| panic!("write P7 transcript: {error}"));
}

const SELECTED: &str = r"
const chip = document.querySelector('[data-role=tag-chip]');
const stream = document.querySelector('.stream');
const tagged = [...(stream?.querySelectorAll('[data-tags]') ?? [])]
  .filter(row => row.dataset.tags.split(' ').includes(want));
const last = selector => tagged.findLast(row => row.matches(selector))?.querySelector('.bub');
const saw = {chip: chip?.dataset.slug, owner: last('.msg.you')?.textContent,
  agent: last('.msg.k-assistant')?.textContent};
return {ok: saw.chip === want && saw.owner === '#' + want + ' Fixture owner turn 23' &&
  saw.agent === '#' + want + ' Fixture agent turn 23', saw};
";

const DESKTOP_BOXES: &str = r"
const {width, dark, slug, draft} = JSON.parse(want);
const find = selector => document.querySelector(selector);
const rect = node => node?.getBoundingClientRect().toJSON();
const visible = r => r && r.width > 0 && r.height > 0;
const near = (x, y, tolerance = 1) => Math.abs(x - y) <= tolerance;
const contains = (outer, inner) => visible(outer) && visible(inner) &&
  inner.left >= outer.left - 1 && inner.right <= outer.right + 1 &&
  inner.top >= outer.top - 1 && inner.bottom <= outer.bottom + 1;
const sameEdges = (x, y) => visible(x) && visible(y) && near(x.left, y.left) && near(x.right, y.right);
const [left, chat, panel] = ['main .left', 'main .chat', 'main .panel'].map(s => rect(find(s)));
const stream = find('.stream');
const bar = rect(find('[data-role=composer-bar]'));
const chipNode = find('[data-role=tag-chip]');
const chip = rect(chipNode);
const label = chipNode?.querySelector('.tag-name');
const close = rect(chipNode?.querySelector('[data-action=untag]'));
const input = find('.composer textarea');
const inputBox = rect(input);
const send = rect(find('.composer button.send'));
const hintNode = find('.composer [data-role=keys]');
const hint = rect(hintNode);
const rows = [...(stream?.querySelectorAll('[data-tags]') ?? [])]
  .filter(row => row.dataset.tags.split(' ').includes(slug));
const bubble = selector => rect(rows.findLast(row => row.matches(selector))?.querySelector('.bub'));
const owner = bubble('.msg.you'), agent = bubble('.msg.k-assistant');
const inputStyle = input && getComputedStyle(input);
const lineHeight = parseFloat(inputStyle?.lineHeight);
const chipCentre = chip && (chip.top + chip.bottom) / 2;
const labelStyle = label && getComputedStyle(label);
const range = document.createRange();
if (label) range.selectNodeContents(label);
const labelBox = rect(label);
const tagText = range.getBoundingClientRect();
const tagFits = visible(labelBox) &&
  label.textContent === '#' + slug && label.scrollWidth <= label.clientWidth &&
  tagText.left >= labelBox.left - 1 && tagText.right <= labelBox.right + 1;
const documentWidth = document.documentElement.scrollWidth;
const themed = matchMedia('(prefers-color-scheme: dark)').matches === dark;
const columnsFit = [left, chat, panel].every(visible) && near(left.left, 0) &&
  near(left.right, chat.left) && near(chat.right, panel.left) && near(panel.right, innerWidth);
const edgesAgree = contains(chat, bar) && visible(owner) && near(bar.right, owner.right) && sameEdges(bar, agent);
const chipFits = contains(bar, chip) && contains(chip, close);
const chipTypeMatches = near(parseFloat(labelStyle?.fontSize), parseFloat(inputStyle?.fontSize), 0.25) &&
  near(parseFloat(labelStyle?.lineHeight), lineHeight) && chip?.height >= lineHeight - 1 &&
  chip?.height <= lineHeight + 5;
const draftStartsAtTop = input?.scrollTop <= 1;
const controlsBelow = contains(bar, inputBox) && contains(bar, send) &&
  chip?.top >= inputBox.bottom - 1 && send?.top >= inputBox.bottom - 1 &&
  chip?.right <= send.left + 1 && near(chipCentre, (send.top + send.bottom) / 2, 2);
const hintAbsent = !hintNode;
const transcriptOverflows = stream?.scrollHeight > stream?.clientHeight;
const checks = {columnsFit, edgesAgree, tagFits, chipFits, chipTypeMatches, draftStartsAtTop,
  controlsBelow, hintAbsent, transcriptOverflows, themed, draftPresent: input?.value === draft,
  viewportFits: innerWidth === width && documentWidth <= width};
return {ok: Object.values(checks).every(Boolean), saw: {width: innerWidth, documentWidth, checks,
  left, chat, panel, bar, owner, agent, chip, close, labelBox, tagWidth: tagText.width,
  labelWidth: label?.clientWidth, labelScroll: label?.scrollWidth,
  inputBox, lineHeight, chipCentre, send, hint, streamGutter: stream?.offsetWidth - stream?.clientWidth}};
";

const MOBILE_BOXES: &str = r"
const {width, view} = JSON.parse(want);
const find = selector => document.querySelector(selector);
const rect = node => node?.getBoundingClientRect().toJSON();
const visible = r => r && r.width > 0 && r.height > 0;
const near = (x, y) => Math.abs(x - y) <= 1;
const views = rect(find('nav.views'));
const panels = {topics: rect(find('main .left')), chat: rect(find('main .chat')), panel: rect(find('main .panel'))};
const shown = panels[view];
const oneView = Object.keys(panels).every(name => !!visible(panels[name]) === (name === view));
const frame = innerWidth === width && document.documentElement.scrollWidth <= width &&
  visible(views) && visible(shown) && near(views.left, 0) && near(views.right, width) &&
  near(shown.left, 0) && near(shown.right, width) && near(shown.bottom, views.top) &&
  near(views.bottom, innerHeight);
if (view !== 'chat') return {ok: frame && oneView, saw: {width: innerWidth, view, views, panels}};
const input = find('.composer textarea');
const chip = find('[data-role=tag-chip]');
const chipBox = rect(chip);
const bar = rect(find('[data-role=composer-bar]'));
const hint = find('.composer [data-role=keys]');
const agent = rect([...document.querySelectorAll('.msg.k-assistant .bub')].at(-1));
const owner = rect([...document.querySelectorAll('.msg.you .bub')].at(-1));
const ratio = parseFloat(getComputedStyle(chip).fontSize) / parseFloat(getComputedStyle(input).fontSize);
const chatLayout = visible(bar) && !hint && visible(chipBox) && visible(agent) && visible(owner) &&
  near(bar.left, 12) && near(bar.right, width - 12) &&
  near(chipBox.height, width < 760 ? 44 : 32) && Math.abs(ratio - 0.86) <= 0.01 &&
  near(agent.left, bar.left) && near(owner.right, bar.right) &&
  near(agent.width, bar.width * 0.94) && near(owner.width, bar.width * 0.94);
return {ok: frame && oneView && chatLayout, saw: {width: innerWidth, view, views, panels,
  bar, hint: hint?.textContent, chipBox, ratio, agent, owner}};
";

fn mobile(tab: &mut Tab) -> Checked {
    for width in [360, 759] {
        let cell = Cell { width, ..CELLS[2] };
        tab.view(cell);
        for view in ["topics", "panel", "chat"] {
            tab.click_selector(MOBILE, &format!("button[data-role=view-{view}]"))?;
            let want = Value::obj([("width", Value::Num(width)), ("view", Value::str(view))]);
            tab.until(MOBILE, MOBILE_BOXES, &want.render(), PAGE_WAIT)?;
        }
        ok(MOBILE, cell);
    }
    Ok(())
}

fn desktop(tab: &mut Tab, out: Option<&Path>) -> Checked {
    let wide = CELLS[3];
    tab.view(wide);
    tab.click_selector(SETUP, ".composer textarea")?;
    let draft = format!(
        "{}\nThe second draft line.\nThe third draft line.",
        "An ordinary draft can contain a long line of text that wraps in the editor. ".repeat(8)
    );
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str(&draft))]),
    );
    let stills = out.map(|root| root.join("p7-layout"));
    if let Some(dir) = &stills {
        std::fs::create_dir_all(dir).map_err(|error| Failed::new(DESKTOP, error.to_string()))?;
    }

    // Start with the widest cell so the old outer width cap and chat defects
    // appear together in the red receipt.
    for (width, dark) in [
        (3176, true),
        (1440, true),
        (1920, true),
        (3176, false),
        (1440, false),
    ] {
        let cell = Cell {
            width,
            dark,
            ..wide
        };
        tab.view(cell);
        let want = Value::obj([
            ("width", Value::Num(width)),
            ("dark", Value::Bool(dark)),
            ("slug", Value::str(SLUG)),
            ("draft", Value::str(&draft)),
        ]);
        let result = tab.until(DESKTOP, DESKTOP_BOXES, &want.render(), PAGE_WAIT);
        let picture = tab.shot(stills.as_deref(), cell, result.is_err());
        result?;
        picture.map_err(|why| Failed::new(DESKTOP, why))?;
        ok(DESKTOP, cell);
    }
    Ok(())
}

pub(super) fn check_p7(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    seed(&rig);
    let listener = start_listener(&rig.scratch);
    let result = (|| {
        tab.view(CELLS[3]);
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
        tab.until(SETUP, SELECTED, SLUG, PAGE_WAIT)?;
        mobile(tab)?;
        desktop(tab, out)
    })();
    let result = super::stage_end(tab, "p7-census", listener.addr(), result);
    listener.shutdown();
    result.err().map(|failed| {
        format!(
            "web-smoke FAILED at {} (P7 layout): {}",
            failed.check, failed.detail
        )
    })
}
