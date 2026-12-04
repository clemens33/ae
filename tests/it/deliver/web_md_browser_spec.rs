//! Markdown chat through the real listener, journal, and browser.

use std::path::Path;

use ae::time::Timestamp;
use ae::tracked::{CONSOLE_SINK, EventFields, IdentityTriple, event_line};

use super::super::COMPACT_UUID;
use super::web_p5_links_spec::say;
use super::{CELLS, Checked, Failed, PAGE_WAIT, Rig, Tab, Value, ok, smoke_rig, start_listener};

const ANSWER: &str = concat!(
    "# Heading one\n\n## Heading two\n\n### Heading three\n\n",
    "WEBMD-PROSE **bold *inner*** and *italic* with `inline **literal** <i>`.\n\n",
    "WEBMD-SECOND [secure](https://example.invalid/a?x=1&y=2) and ",
    "[web](http://example.invalid/plain).\n\n",
    "3. ordered first\n4. ordered second\n\n- bullet first\n- bullet second\n\n",
    "```text\n**literal code**\n<a>literal tag</a>\n```\n\n",
);
const LITERAL: &str = concat!(
    "WEBMD-LITERAL <i id=webmd-foreign style=\"color: red\" onclick=\"\">foreign</i>\n\n",
    "<style data-webmd-foreign></style>\n\n",
    "<script type=\"text/plain\" data-webmd-foreign>literal script</script>\n\n",
    "#### Heading four\n\n> quoted line\n\n![image](/fixture.png)\n\n",
    "| x | y |\n| --- | --- |\n| a | b |",
);
const LINKS: &str = concat!(
    "WEBMD-LINKS [script](javascript:marker) [data](data:text/plain,marker) ",
    "[mail](mailto:person@example.invalid) [relative](/file/fixture) ",
    "[network](//example.invalid/page) ",
    "[safe label](https://example.invalid/control) ",
    "[<b id=webmd-label>label</b>](https://example.invalid/label)",
);

fn seed(rig: &Rig, long: &str) {
    const ASK: &str = "ae-20261128T201500Z-0000abcd";
    const NAME: &str = "ae-20261128T201500Z-0000abcd.reply.abcdef.txt";
    let at = |text| Timestamp::parse(text).unwrap_or_else(|| panic!("fixture timestamp {text}"));
    let stamp = IdentityTriple {
        server: rig.sock.to_string_lossy().into_owned(),
        pane: rig.pane.clone(),
        session_uuid: COMPACT_UUID.to_owned(),
    };
    let messages = rig.dir.join("messages");
    std::fs::create_dir_all(&messages)
        .unwrap_or_else(|error| panic!("create fixture messages: {error}"));
    std::fs::write(messages.join(NAME), format!("{ANSWER}{long}"))
        .unwrap_or_else(|error| panic!("store fixture answer: {error}"));
    let path = format!("messages/{NAME}");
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
        "#smoke Which formatting is available? https://example.invalid/owner",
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
        "Summary gives way to the stored reply.",
        &path,
    )
    .with_caller(Some(&stamp));
    let store = ae::store::open(&rig.dir);
    for line in [event_line(&ask), event_line(&answer)] {
        store
            .append_event(&line)
            .unwrap_or_else(|error| panic!("publish Markdown fixture record: {error}"));
    }
    say(rig, LITERAL);
    say(rig, LINKS);
}

const PRESENT: &str = r"
const find = (kind, marker) => [...document.querySelectorAll('.stream .' + kind + ' .bub')]
  .find(node => node.textContent.includes(marker));
const answer = find('k-answer', 'WEBMD-PROSE');
const raw = find('k-said', 'WEBMD-LITERAL');
const urls = find('k-said', 'WEBMD-LINKS');
return {ok: !!(answer && raw && urls), saw: {answer: !!answer, raw: !!raw, urls: !!urls}};
";

const VERIFY: &str = r#"
const find = (kind, marker) => [...document.querySelectorAll('.stream .' + kind + ' .bub')]
  .find(node => node.textContent.includes(marker));
const answer = find('k-answer', 'WEBMD-PROSE');
const raw = find('k-said', 'WEBMD-LITERAL');
const urls = find('k-said', 'WEBMD-LINKS');
const has = (root, selector, text) => [...root.querySelectorAll(selector)]
  .some(node => node.textContent === text);
const list = (tag, expected) => [...answer.querySelectorAll(tag)].some(node =>
  [...node.children].filter(child => child.matches('li'))
    .map(child => child.textContent.trim()).join('|') === expected);
const safe = (root, label, href) => [...root.querySelectorAll('a')].some(a =>
  a.textContent === label && a.href === href && a.target === '_blank' &&
  a.relList.contains('noopener') && a.relList.contains('noreferrer'));
const presence = (root, strings) => strings.every(text => root.textContent.includes(text));
const noForeign = root => !root.querySelector('img, style, script, [style], [onclick], [data-webmd-foreign], #webmd-foreign, #webmd-label');
const allowedTargets = new Set(['https://example.invalid/control', 'https://example.invalid/label']);
const seenTargets = [...urls.querySelectorAll('a')].map(a => a.href);
const checks = {
  bold: has(answer, 'strong, b', 'bold inner'),
  italic: has(answer, 'em, i', 'italic'),
  nested: has(answer, ':is(strong,b) :is(em,i)', 'inner') ||
    has(answer, ':is(em,i) :is(strong,b)', 'inner'),
  inline: has(answer, 'code', 'inline **literal** <i>'),
  fenced: [...answer.querySelectorAll('pre')].some(
    node => node.textContent.trimEnd() === '**literal code**\n<a>literal tag</a>' &&
      !node.querySelector('a')),
  headings: ['Heading one', 'Heading two', 'Heading three'].every(line =>
    has(answer, 'h1, h2, h3, :is(p,div) > :is(strong,b)', line)),
  paragraphs: [...answer.querySelectorAll('p')].some(p => p.textContent.startsWith('WEBMD-PROSE')) &&
    [...answer.querySelectorAll('p')].some(p => p.textContent.startsWith('WEBMD-SECOND')),
  lists: list('ol', 'ordered first|ordered second') && list('ul', 'bullet first|bullet second'),
  https: safe(answer, 'secure', 'https://example.invalid/a?x=1&y=2'),
  http: safe(answer, 'web', 'http://example.invalid/plain'),
  long: answer.textContent.includes(want),
  literal: presence(raw, ['<i id=webmd-foreign style=\"color: red\" onclick=\"\">foreign</i>',
    '<style data-webmd-foreign></style>', '<script type=\"text/plain\" data-webmd-foreign>literal script</script>',
    '#### Heading four', '> quoted line', '![image](/fixture.png)', '| --- | --- |']) &&
    !raw.querySelector('h4, blockquote, table, a'),
  hostileUrls: presence(urls, ['[script](javascript:marker)', '[data](data:text/plain,marker)',
    '[mail](mailto:person@example.invalid)', '[relative](/file/fixture)',
    '[network](//example.invalid/page)']) &&
    seenTargets.length === allowedTargets.size && seenTargets.every(href => allowedTargets.has(href)),
  sameBubbleControl: safe(urls, 'safe label', 'https://example.invalid/control'),
  literalLabel: safe(urls, '<b id=webmd-label>label</b>', 'https://example.invalid/label'),
  escaping: [answer, raw, urls].every(noForeign),
};
return {ok: Object.values(checks).every(Boolean), saw: {checks, seenTargets}};
"#;

pub(super) fn check_md(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    let long = format!("WEBMD-LONG {} WEBMD-TAIL", "é".repeat(16_384));
    seed(&rig, &long);
    if let Err(failed) = super::web_theme_browser_spec::seed(&rig) {
        return Some(format!(
            "web-smoke FAILED at {}: {}",
            failed.check, failed.detail
        ));
    }
    let listener = start_listener(&rig.scratch);
    let result: Checked = (|| {
        let cell = CELLS[3];
        tab.view(cell);
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new("webmd-fixture", error));
        }
        tab.until("webmd-fixture", PRESENT, "", PAGE_WAIT)?;
        tab.holds("webmd-rendered-subset", VERIFY, &long)?;
        ok("webmd-rendered-subset", cell);
        super::web_theme_browser_spec::check(tab, cell, out)
    })();
    let result = super::stage_end(tab, "webmd-census", listener.addr(), result);
    listener.shutdown();
    result.err().map(|failed| {
        format!(
            "web-smoke FAILED at {} (Markdown chat): {}",
            failed.check, failed.detail
        )
    })
}
