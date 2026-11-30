//! Slice A in the real browser, with a journal, transcript and short topic.

use std::path::Path;

use ae::time::Timestamp;
use ae::tracked::{CONSOLE_SINK, EventFields, IdentityTriple, chat_line_for, event_line};

use super::super::COMPACT_UUID;
use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, Value, ok, smoke_rig, start_listener,
};

const TOPIC: &str = "pa-two";
const WIDE_TAG: &str = "pa-wide";
const CONVERSATION: &str = "0199c0de-8800-4890-abcd-ef0123456789";
const ASK: &str = "ae-20261128T201500Z-0000abcd";
const OWNER: &str = "Please check the service restart once more.";
const URL: &str = "https://example.invalid/status";
const MEASURE: &str = "The nightly package matched all three recorded totals. The next batch starts tomorrow at the scheduled time. ";
const OWNER_WINDOW: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};

const SETUP: &str = "pa-chat-fixture";

fn seed_transcript(rig: &Rig) {
    for (slug, title) in [(TOPIC, "Restart check"), (WIDE_TAG, "Nightly batch")] {
        let memo =
            format!("2026-11-28T10:00:00Z\ttui\ttopic-{slug}\ttitle: {title} | state: moving\n");
        ae::store::open(&rig.dir)
            .append_memo(memo.as_bytes())
            .unwrap_or_else(|error| panic!("publish #{slug}: {error}"));
    }
    let home = rig.scratch.join("claude-pa");
    let project = home.join("projects/pa");
    std::fs::create_dir_all(&project)
        .unwrap_or_else(|error| panic!("create chat transcript project: {error}"));
    ae::meta::rewrite(&rig.dir, "harness_session.main", Some(CONVERSATION))
        .unwrap_or_else(|error| panic!("publish chat conversation: {error:?}"));
    ae::meta::rewrite(&rig.dir, "config_home.main", home.to_str())
        .unwrap_or_else(|error| panic!("publish chat transcript home: {error:?}"));

    let owner = Value::str(format!("#{TOPIC} {OWNER}")).render();
    let agent = Value::str(format!("#{TOPIC}: Restart confirmed. {URL} #{TOPIC}")).render();
    let long = Value::str(format!("#{WIDE_TAG} {}", MEASURE.repeat(4).trim_end())).render();
    let transcript = format!(
        concat!(
            r#"{{"type":"user","timestamp":"2037-11-28T20:15:00Z","message":{{"role":"user","content":{owner}}}}}"#,
            "\n",
            r#"{{"type":"assistant","timestamp":"2037-11-28T20:16:00Z","message":{{"role":"assistant","content":[{{"type":"text","text":{agent}}}]}}}}"#,
            "\n",
            r#"{{"type":"assistant","timestamp":"2037-11-29T00:14:00Z","message":{{"role":"assistant","content":[{{"type":"text","text":{long}}}]}}}}"#,
            "\n",
            r#"{{"type":"user","timestamp":"2037-11-29T00:15:00Z","message":{{"role":"user","content":{long}}}}}"#,
            "\n",
        ),
        owner = owner,
        agent = agent,
        long = long,
    );
    std::fs::write(project.join(format!("{CONVERSATION}.jsonl")), transcript)
        .unwrap_or_else(|error| panic!("write chat transcript: {error}"));
}

fn seed_journal(rig: &Rig) {
    let stamp = IdentityTriple {
        server: rig.sock.to_string_lossy().into_owned(),
        pane: rig.pane.clone(),
        session_uuid: COMPACT_UUID.to_owned(),
    };
    let at = |text| Timestamp::parse(text).unwrap_or_else(|| panic!("fixture timestamp {text}"));
    let ask = EventFields::new(
        at("2026-11-28T20:15:00Z"),
        CONSOLE_SINK,
        "ask",
        "orchestrator",
        ASK,
        "",
        "",
        "main",
        &rig.session,
        "Check the smoke fixture.",
        "",
    )
    .with_target(Some(&stamp));
    let answer = EventFields::new(
        at("2026-11-28T20:16:00Z"),
        "orchestrator",
        "reply",
        CONSOLE_SINK,
        ASK,
        "main",
        &rig.session,
        "",
        "",
        "The smoke fixture passed.",
        "",
    )
    .with_caller(Some(&stamp));
    let said = chat_line_for(
        at("2026-11-28T20:17:00Z"),
        "tui",
        "main",
        "",
        "The next fixture is ready.",
    );
    let store = ae::store::open(&rig.dir);
    for line in [event_line(&ask), event_line(&answer), said] {
        store
            .append_event(&line)
            .unwrap_or_else(|error| panic!("publish chat record: {error}"));
    }
}

const CASE_READY: &str = r"
const {topic, wide} = JSON.parse(want);
const kind = selector => document.querySelector('.stream .msg.' + selector + ' .bub');
const {hour12, timeZone} = new Intl.DateTimeFormat(undefined, {hour: 'numeric'}).resolvedOptions();
const saw = {
  ask: kind('k-asked')?.textContent,
  answer: kind('k-answer')?.textContent,
  said: kind('k-said')?.textContent,
  wideAgent: !!document.querySelector('.k-assistant[data-tags=' + wide + '] .bub'),
  wideOwner: !!document.querySelector('.k-pane[data-tags=' + wide + '] .bub'),
  topic: !!document.querySelector('button[data-role=side-row][data-slug=' + topic + ']'),
  hour12, timeZone
};
return {ok: saw.ask === 'Check the smoke fixture.' && saw.answer === 'The smoke fixture passed.' &&
  saw.said === 'The next fixture is ready.' && saw.wideAgent && saw.wideOwner && saw.topic &&
  hour12 && timeZone === 'UTC', saw};
";

const HEADERS: &str = r"
const header = kind => document.querySelector('.stream .k-' + kind + ' .who');
const cases = [['asked', 'to orchestrator'], ['answer', 'answers'], ['said', 'said']];
const words = cases.map(([kind, word]) => {
  const node = header(kind);
  return {word, visible: node?.innerText, dom: node?.textContent};
});
const pane = header('pane')?.innerText;
const preview = words[1].visible?.includes('600-char preview');
return {ok: words.every(({word, visible, dom}) =>
  visible && dom?.includes(word) && !visible.includes(word)) &&
  pane?.includes('pane · transcript') && preview, saw: {words, pane}};
";

const TIME: &str = r"
const evening = document.querySelector('.stream .k-pane time')?.innerText.trim();
const midnight = document.querySelector('.stream .k-assistant[data-tags=' + want + '] time')
  ?.innerText.trim();
return {ok: evening === '20:15' && midnight === '00:14', saw: {evening, midnight}};
";

const TAG_IN_ALL: &str = r"
const bubble = document.querySelector('.stream .k-assistant[data-tags=' + want + '] .bub');
const lead = bubble?.querySelector('.lead-tag');
const owner = document.querySelector('.stream .k-pane .bub');
const color = node => node && getComputedStyle(node).color;
const saw = {text: bubble?.innerText, tag: lead?.textContent, lead: color(lead),
  ink: color(bubble), mute: color(document.querySelector('.stream .day')),
  ownerTag: color(owner?.querySelector('.lead-tag')), ownerInk: color(owner)};
const tag = '#' + want;
return {ok: saw.text?.startsWith(tag + ':') && [tag, tag + ':'].includes(saw.tag?.trim()) &&
  saw.lead === saw.mute && saw.lead !== saw.ink &&
  saw.ownerTag && saw.ownerTag === saw.ownerInk, saw};
";

const LINE_MEASURE: &str = r"
const measure = bubble => {
  const walker = document.createTreeWalker(bubble, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  const lines = new Map();
  let seen = 0;
  while (walker.nextNode()) {
    const node = walker.currentNode;
    if (getComputedStyle(node.parentElement).visibility !== 'visible') continue;
    for (let index = 0; index < node.length; index++) {
      range.setStart(node, index);
      range.setEnd(node, index + 1);
      const rect = [...range.getClientRects()].find(r => r.width > 0 && r.height > 0);
      if (!rect) continue;
      const y = Math.round(rect.top);
      lines.set(y, (lines.get(y) ?? 0) + 1);
      seen++;
    }
  }
  const {width, left, right} = bubble.getBoundingClientRect();
  return {width, left, right, seen, longest: Math.max(0, ...lines.values())};
};
const bubble = kind => document.querySelector('.stream .k-' + kind + '[data-tags=' + want + '] .bub');
const agent = measure(bubble('assistant'));
const owner = measure(bubble('pane'));
const bar = document.querySelector('[data-role=composer-bar]').getBoundingClientRect();
const near = (one, other) => Math.abs(one - other) <= 1;
const linesFit = ({seen, longest}) => seen >= 300 && longest >= 80 && longest <= 125;
const agentFits = near(agent.left, bar.left) && near(agent.right, bar.right) && linesFit(agent);
const ownerFits = near(owner.right, bar.right) && owner.width <= 813 && linesFit(owner);
return {ok: innerWidth === 1920 && agentFits && ownerFits,
  saw: {width: innerWidth, barWidth: bar.width, agentFits, ownerFits, agent, owner}};
";

const SELECTED: &str = r"
const stream = document.querySelector('.stream');
const rows = [...stream.querySelectorAll('article.msg')];
const chip = document.querySelector('[data-role=tag-chip]')?.dataset.slug;
const saw = {chip, kinds: rows.map(row => row.className), tags: rows.map(row => row.dataset.tags)};
return {ok: chip === want && rows.length === 2 && rows.every(r => r.dataset.tags === want) &&
  rows[0].matches('.you.k-pane') && rows[1].matches('.k-assistant'), saw};
";

const TAG_SELECTED: &str = r"
const {topic, url} = JSON.parse(want);
const bubble = document.querySelector('.stream .k-assistant .bub');
const expected = '#' + topic + ': Restart confirmed. ' + url + ' #' + topic;
const saw = {visible: bubble?.innerText.trim(), dom: bubble?.textContent,
  link: bubble?.querySelector('a')?.href};
return {ok: saw.dom === expected && saw.visible?.startsWith('Restart confirmed.') &&
  saw.visible.endsWith('#' + topic) &&
  saw.link === url, saw};
";

const TOPIC_BOXES: &str = r"
const {owner, width, height} = JSON.parse(want);
const stream = document.querySelector('.stream');
const bar = document.querySelector('[data-role=composer-bar]').getBoundingClientRect();
const composer = document.querySelector('.composer').getBoundingClientRect();
const ownerRow = stream.querySelector('.msg.you');
const agent = stream.querySelector('.msg.k-assistant .bub').getBoundingClientRect();
const bubble = ownerRow.querySelector('.bub');
const box = bubble.getBoundingClientRect();
const label = ownerRow.querySelector('.who b').getBoundingClientRect();
const range = document.createRange();
range.selectNodeContents(bubble);
const text = range.getBoundingClientRect();
const near = (x, y) => Math.abs(x - y) <= 1;
const gapX = Math.max(0, label.left - text.right, text.left - label.right);
const gapY = text.top - label.bottom;
const tail = composer.top - agent.bottom;
const viewport = innerWidth === width && innerHeight === height;
const rightEdge = bar.width > 0 && box.width > 0 && near(box.right, bar.right);
const saw = {width: innerWidth, height: innerHeight, owner: box.width, bar: bar.width,
  gapX, gapY, tail, rightEdge, agentLeft: agent.left, barLeft: bar.left};
if (width < 760) {
  const boxHeight = selector => document.querySelector(selector)?.getBoundingClientRect().height;
  const chatOnly = boxHeight('main .chat') > 0 && boxHeight('nav.views') > 0 &&
    boxHeight('main .left') === 0 && boxHeight('main .panel') === 0;
  return {ok: viewport && rightEdge && chatOnly && near(box.width, bar.width * 0.94),
    saw: {...saw, chatOnly}};
}
const compact = bubble.innerText.trim() === owner && box.width < bar.width / 2 &&
  label.width > 0 && text.width > 0 && gapX <= 24 && gapY >= 0 && gapY <= 24 &&
  label.right <= box.right + 1 && box.right - label.right <= box.width;
const bothEdges = agent.width > 0 && near(agent.left, bar.left) && near(agent.right, bar.right);
return {ok: viewport && rightEdge && compact && bothEdges && tail >= 0 && tail <= 24,
  saw: {...saw, compact, bothEdges}};
";

const EMPTY_TOPIC: &str = r"
const stream = document.querySelector('.stream');
const chip = document.querySelector('[data-role=tag-chip]')?.dataset.slug;
const saw = {chip, turns: stream.querySelectorAll('article.msg').length, text: stream.innerText};
return {ok: chip === want && saw.turns === 0 &&
  saw.text.includes('No messages with #' + want + ' in the newest turns.'), saw};
";

const CARD_READY: &str = r"
const slug = document.querySelector('[data-panel=topic]')?.dataset.slug;
return {ok: slug === want, saw: slug};
";

fn open_topic(tab: &mut Tab, slug: &str) -> Checked {
    tab.click_selector(
        SETUP,
        &format!("button[data-role=side-row][data-slug={slug}]"),
    )
}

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

fn topic_boxes(tab: &mut Tab, cell: Cell) -> Checked {
    let want = Value::obj([
        ("owner", Value::str(OWNER)),
        ("width", Value::Num(cell.width)),
        ("height", Value::Num(cell.height)),
    ]);
    tab.holds("pa-topic-geometry", TOPIC_BOXES, &want.render())
}

fn check_topic(tab: &mut Tab, failures: &mut Vec<String>, out: Option<&Path>) -> Checked {
    let cell = OWNER_WINDOW;
    tab.view(cell);
    open_topic(tab, TOPIC)?;
    tab.until(SETUP, SELECTED, TOPIC, PAGE_WAIT)?;
    tab.until(SETUP, CARD_READY, TOPIC, PAGE_WAIT)?;
    let want = Value::obj([("topic", Value::str(TOPIC)), ("url", Value::str(URL))]);
    receipt(
        failures,
        tab.holds("pa-selected-tag", TAG_SELECTED, &want.render()),
        "pa-selected-tag",
        cell,
    );
    receipt(failures, topic_boxes(tab, cell), "pa-topic-geometry", cell);
    if let Some(dir) = out.map(|root| root.join("pa-chat")) {
        std::fs::create_dir_all(&dir).map_err(|error| Failed::new(SETUP, error.to_string()))?;
        for (width, height) in [(1440, 900), (1588, 671)] {
            for dark in [true, false] {
                let shot = Cell {
                    width,
                    height,
                    dark,
                };
                tab.view(shot);
                tab.shot(Some(&dir), shot, false)
                    .map_err(|error| Failed::new(SETUP, error))?;
            }
        }
    }
    let narrow = Cell { width: 759, ..cell };
    tab.view(narrow);
    tab.click_selector(SETUP, "button[data-role=view-chat]")?;
    receipt(
        failures,
        topic_boxes(tab, narrow),
        "pa-topic-geometry",
        narrow,
    );

    tab.view(cell);
    open_topic(tab, "calm")?;
    tab.until(SETUP, CARD_READY, "calm", PAGE_WAIT)?;
    receipt(
        failures,
        tab.holds("pa-empty-topic", EMPTY_TOPIC, "calm"),
        "pa-empty-topic",
        cell,
    );
    Ok(())
}

pub(super) fn check_pa(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    seed_transcript(&rig);
    seed_journal(&rig);
    let listener = start_listener(&rig.scratch);
    let wide = Cell {
        width: 1920,
        ..OWNER_WINDOW
    };
    let mut failures = Vec::new();
    let ran = (|| {
        tab.view(wide);
        tab.call(
            "Emulation.setLocaleOverride",
            Value::obj([("locale", Value::str("en_US"))]),
        );
        tab.call(
            "Emulation.setTimezoneOverride",
            Value::obj([("timezoneId", Value::str("UTC"))]),
        );
        drop(tab.eval("window.__aeStale = 1"));
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new(SETUP, error));
        }
        tab.until(SETUP, READY, "", PAGE_WAIT)?;
        let want = Value::obj([("topic", Value::str(TOPIC)), ("wide", Value::str(WIDE_TAG))]);
        tab.until(SETUP, CASE_READY, &want.render(), PAGE_WAIT)?;
        ok(SETUP, wide);
        for (check, body, want) in [
            ("pa-qualifiers", HEADERS, ""),
            ("pa-clock", TIME, WIDE_TAG),
            ("pa-all-tag", TAG_IN_ALL, TOPIC),
            ("pa-line-measure", LINE_MEASURE, WIDE_TAG),
        ] {
            receipt(&mut failures, tab.holds(check, body, want), check, wide);
        }
        check_topic(tab, &mut failures, out)
    })();
    tab.call(
        "Emulation.setLocaleOverride",
        Value::obj([("locale", Value::str(""))]),
    );
    tab.call(
        "Emulation.setTimezoneOverride",
        Value::obj([("timezoneId", Value::str(""))]),
    );
    let ran = super::stage_end(tab, "pa-census", listener.addr(), ran);
    listener.shutdown();
    if let Err(failed) = ran {
        failures.push(format!(
            "web-smoke FAILED at {} (slice A): {}",
            failed.check, failed.detail
        ));
    }
    (!failures.is_empty()).then(|| failures.join("\n"))
}
