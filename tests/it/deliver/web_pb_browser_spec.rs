//! Slice B in the real browser: the topic card and its decisions.
//!
//! `pb-state-differs` pins lead ruling ae-20261129T025717Z-64476be5: a state
//! that differs from the group stays a State field. The sub line does not
//! repeat that word. A state equal to the group is not a field.

use std::path::Path;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, Value, ok, smoke_rig, start_listener,
};

const QUIET: &str = "pb-quiet";
const DRIFT: &str = "pb-drift";
const NEED: &str = "pb-need";
const WHAT: &str = "The thing to do next is short.";
const OWNER: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};
const PHONE_CELL: Cell = Cell {
    width: 360,
    height: 740,
    dark: true,
};

const QUIET_CARD: &str = r#"
const card = document.querySelector('[data-panel=topic][data-slug="' + want + '"]');
const sub = card?.querySelector('.sub');
const subText = sub?.textContent.replace(/\s+/g, ' ').trim() || '';
const origin = sub?.querySelector('[data-role=card-origin]');
const labels = [...(card?.querySelectorAll('.fld h3 span') || [])].map(node => node.textContent);
const what = [...(card?.querySelectorAll('.fld') || [])].find(field =>
  field.querySelector('h3 span')?.textContent === 'What');
const whatTop = what && card
  ? what.querySelector('.raw').getBoundingClientRect().top - card.getBoundingClientRect().top
  : -1;
const box = card?.querySelector('details.hist-box');
const pin = card?.querySelector('[data-action=pin]');
const star = pin?.querySelector('span');
if (pin) pin.focus({focusVisible: true});
const pinStyle = pin ? getComputedStyle(pin) : null;
const pinBox = pin?.getBoundingClientRect();
const close = card?.querySelector('button.cl-line');
const cardBox = card?.getBoundingClientRect();
const closeBox = close?.getBoundingClientRect();
const src = card?.querySelector('.src');
const saw = {
  labels, whatTop, subText,
  what: what?.querySelector('.raw')?.textContent,
  open: box?.open, count: box?.querySelector('.cnt')?.textContent,
  heading: box?.querySelector('h3')?.textContent,
  originText: origin?.textContent, originTitle: origin?.getAttribute('title'),
  pin: pinBox && {w: pinBox.width, h: pinBox.height},
  pinBorder: pinStyle && parseFloat(pinStyle.borderTopWidth),
  pinOutline: pinStyle && pinStyle.outlineWidth,
  star: star?.textContent, hidden: star?.getAttribute('aria-hidden'),
  closeW: closeBox && cardBox && closeBox.width,
  cardW: cardBox && cardBox.width,
  closeMid: closeBox && cardBox && Math.abs((closeBox.left + closeBox.right) / 2 -
    (cardBox.left + cardBox.right) / 2),
  src: src && getComputedStyle(src).color,
  mute: sub && getComputedStyle(sub).color
};
const closeFits = saw.closeW < saw.cardW - 80 && saw.closeMid < 24;
const outlined = pinStyle && pinStyle.outlineStyle !== 'none' &&
  parseFloat(pinStyle.outlineWidth) >= 2 && saw.pinBorder === 0;
return {ok: !!card && !labels.includes('Title') && !labels.includes('State') &&
  saw.what === 'The thing to do next is short.' && whatTop > 24 && whatTop <= 120 &&
  box && box.open === false && saw.heading === 'Earlier records' && saw.count === '1' &&
  subText.includes('#pb-quiet') && subText.includes('Quiet') && subText.includes('20:43') &&
  !subText.includes('reviewed') && !/AM|PM/.test(subText) &&
  (origin?.textContent || '').includes('20:43') && (origin?.getAttribute('title') || '').includes(' · ') &&
  saw.pin && saw.pin.w >= 44 && saw.pin.h >= 44 && outlined &&
  saw.hidden === 'true' && (saw.star === '☆' || saw.star === '★') && closeFits &&
  saw.src === saw.mute, saw};
"#;

const STATE_DIFFERS: &str = r#"
const card = document.querySelector('[data-panel=topic][data-slug="' + want + '"]');
const labels = [...(card?.querySelectorAll('.fld h3 span') || [])].map(node => node.textContent);
const state = [...(card?.querySelectorAll('.fld') || [])].find(field =>
  field.querySelector('h3 span')?.textContent === 'State');
const raw = state?.querySelector('.raw')?.textContent || '';
const sub = card?.querySelector('.sub')?.textContent.replace(/\s+/g, ' ') || '';
const saw = {labels, raw, sub};
return {ok: !!card && !labels.includes('Title') && raw === 'moving' &&
  sub.includes('Needs you') && !/\bmoving\b/.test(sub), saw};
"#;

const DECISIONS: &str = r#"
const card = document.querySelector('[data-panel=topic][data-slug="' + want + '"]');
const forms = [...(card?.querySelectorAll('form.decision-answer') || [])].filter(form =>
  form.querySelector('.dq-choice'));
const bottoms = forms.map(form => form.getBoundingClientRect().bottom);
const rec = card?.querySelector('[data-recommended]');
const probe = document.createElement('i');
probe.style.background = 'var(--accent)';
(card || document.body).appendChild(probe);
const accent = getComputedStyle(probe).backgroundColor;
probe.remove();
const choice = card?.querySelector('.dq-choice');
const items = [...(card?.querySelectorAll('ul.dqs > li') || [])];
const question = card?.querySelector('.decision-answer .dq-text');
const talk = card?.querySelector('[data-action=talk]');
if (talk) talk.focus({focusVisible: true});
const talkStyle = talk ? getComputedStyle(talk) : null;
const saw = {
  bottoms, width: innerWidth, height: innerHeight,
  pick: document.body.innerText.includes('Pick the recommended'),
  fill: !!(rec && getComputedStyle(rec).backgroundColor === accent),
  choiceHeight: choice ? choice.getBoundingClientRect().height : 0,
  rule: items[1] ? getComputedStyle(items[1]).borderTopWidth : '',
  gap: items[1] ? parseFloat(getComputedStyle(items[1]).marginTop) : 0,
  question: question ? parseFloat(getComputedStyle(question).fontSize) : 0,
  talkBorder: talkStyle ? parseFloat(talkStyle.borderTopWidth) : -1,
  talkOutline: talkStyle ? parseFloat(talkStyle.outlineWidth) : 0
};
const ok = forms.length === 2 && Math.max(...bottoms) < 520 && innerWidth === 1588 &&
  innerHeight === 671 && !saw.pick && saw.fill && saw.choiceHeight <= 36 && saw.choiceHeight >= 30 &&
  saw.rule === '1px' && saw.gap >= 16 && saw.question >= 15 && saw.talkBorder === 0 &&
  saw.talkOutline >= 2;
return {ok, saw};
"#;

const SENT: &str = r"
const posts = window.__pb?.posts || [];
const hit = posts.some(post => post.text === want && post.item === 'D81');
return {ok: hit, saw: posts};
";

const PHONE: &str = r#"
const choice = document.querySelector('[data-panel=topic][data-slug="' + want + '"] .dq-choice');
const input = document.querySelector('form[data-item=D84] .dq-input');
const style = input ? getComputedStyle(input) : null;
const saw = {
  choice: choice ? choice.getBoundingClientRect().height : 0,
  input: input ? input.getBoundingClientRect().height : 0,
  font: style ? parseFloat(style.fontSize) : 0,
  width: innerWidth
};
return {ok: innerWidth === 360 && saw.choice >= 44 && saw.input >= 44 && saw.font >= 16, saw};
"#;

const RECORD: &str = r"
(() => {
  const send = window.fetch.bind(window);
  const proof = window.__pb = {posts: []};
  window.fetch = async (url, init) => {
    if (url === '/api/send' && init && init.body) {
      const body = JSON.parse(init.body);
      proof.posts.push({text: body.text, item: body.decide && body.decide.item});
    }
    return send(url, init);
  };
  return {ok: true};
})()
";

fn seed(rig: &Rig) {
    let memo = format!(
        "\
2026-11-28T18:00:00Z\ttui\ttopic-{QUIET}\ttitle: Earlier quiet | state: quiet | what: Older what
2026-11-28T20:43:00Z\ttui\ttopic-{QUIET}\ttitle: Quiet card | state: quiet | what: {WHAT}
2026-11-28T20:43:00Z\ttui\ttopic-{DRIFT}\ttitle: Drift card | state: moving | what: Still waiting under Needs you.
2026-11-28T20:43:00Z\ttui\ttopic-{NEED}\ttitle: Two decisions | state: quiet | what: After the two decisions.
",
    );
    ae::store::open(&rig.dir)
        .append_memo(memo.as_bytes())
        .unwrap_or_else(|error| panic!("publish card memos: {error:?}"));
    let board = format!(
        "\
DECIDE
D81 | Ship the nightly package this evening? 1) Ship 2) Hold (recommend 2) #{NEED}
D82 | Wait for the second host to finish? 1) Wait 2) Go (recommend 1) #{NEED}
D83 | Note the drift? 1) Yes 2) No (recommend 1) #{DRIFT}
D84 | What should the card keep? #{NEED}
",
    );
    let items = ae::desk::parse_input(board.as_bytes())
        .unwrap_or_else(|error| panic!("card board: {error:?}"));
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .unwrap_or_else(|error| panic!("publish card board: {error:?}"));
}

fn unfold_rest(tab: &mut Tab) -> Checked {
    const CHECK: &str = "pb-open";
    let expanded = tab
        .eval(
            "document.querySelector('[data-group=rest] [data-action=toggle-group]')?.getAttribute('aria-expanded')",
        )
        .map_err(|why| Failed::new(CHECK, why))?;
    if expanded == Value::str("false") {
        tab.click_selector(CHECK, "[data-group=rest] [data-action=toggle-group]")?;
        tab.until(
            CHECK,
            "const button = document.querySelector('[data-group=rest] [data-action=toggle-group]');              return {ok: button?.getAttribute('aria-expanded') === 'true', saw: button?.getAttribute('aria-expanded')};",
            "",
            PAGE_WAIT,
        )
        .map(drop)?;
    }
    Ok(())
}

fn open(tab: &mut Tab, slug: &str) -> Checked {
    tab.click_selector(
        "pb-open",
        &format!("button[data-role=side-row][data-slug={slug}]"),
    )?;
    tab.until(
        "pb-open",
        "const slug = document.querySelector('[data-panel=topic]')?.dataset.slug; \
         return {ok: slug === want, saw: slug};",
        slug,
        PAGE_WAIT,
    )
    .map(drop)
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

fn prepare(tab: &mut Tab, link: &str) -> Checked {
    tab.view(OWNER);
    tab.call(
        "Emulation.setLocaleOverride",
        Value::obj([("locale", Value::str("en_US"))]),
    );
    tab.call(
        "Emulation.setTimezoneOverride",
        Value::obj([("timezoneId", Value::str("UTC"))]),
    );
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call("Page.navigate", Value::obj([("url", Value::str(link))]));
    if let Some(error) = loaded.get_str("errorText") {
        return Err(Failed::new("pb-open", error));
    }
    tab.until("pb-open", READY, "", PAGE_WAIT).map(drop)
}

fn locale_off(tab: &mut Tab) {
    tab.call(
        "Emulation.setLocaleOverride",
        Value::obj([("locale", Value::str(""))]),
    );
    tab.call(
        "Emulation.setTimezoneOverride",
        Value::obj([("timezoneId", Value::str(""))]),
    );
}

pub(super) fn check_pb(tab: &mut Tab, out: Option<&Path>) -> Option<String> {
    let rig = smoke_rig();
    seed(&rig);
    let listener = start_listener(&rig.scratch);
    let mut failures = Vec::new();
    let ran = (|| {
        // P6's JPEG refusal is a 400 that Chrome logs on purpose. Forgive that
        // ONE entry by its exact shape and keep every other problem, including
        // one an earlier stage left, so `pb-console` still fails on a leak.
        tab.flush();
        if let Some(at) = tab.problems.iter().position(|problem| {
            problem
                .strip_prefix(
                    "console network: Failed to load resource: the server responded \
                     with a status of 400 (Bad Request) http://",
                )
                .is_some_and(|rest| {
                    rest.ends_with("/api/paste") && !rest.contains(char::is_whitespace)
                })
        }) {
            tab.problems.remove(at);
        }
        prepare(tab, &listener.link())?;
        unfold_rest(tab)?;
        open(tab, QUIET)?;
        receipt(
            &mut failures,
            tab.holds("pb-quiet-card", QUIET_CARD, QUIET),
            "pb-quiet-card",
            OWNER,
        );
        open(tab, DRIFT)?;
        receipt(
            &mut failures,
            tab.holds("pb-state-differs", STATE_DIFFERS, DRIFT),
            "pb-state-differs",
            OWNER,
        );
        open(tab, NEED)?;
        receipt(
            &mut failures,
            tab.holds("pb-decisions", DECISIONS, NEED),
            "pb-decisions",
            OWNER,
        );
        tab.eval(RECORD)
            .map(drop)
            .map_err(|why| Failed::new("pb-recommend-send", why))?;
        tab.click_selector(
            "pb-recommend-send",
            "form[data-item=D81] [data-recommended]",
        )?;
        receipt(
            &mut failures,
            tab.until("pb-recommend-send", SENT, "D81 2", PAGE_WAIT)
                .map(drop),
            "pb-recommend-send",
            OWNER,
        );
        if let Some(dir) = out.map(|root| root.join("pb-card")) {
            std::fs::create_dir_all(&dir)
                .map_err(|error| Failed::new("pb-open", error.to_string()))?;
            tab.shot(Some(&dir), OWNER, false)
                .map_err(|error| Failed::new("pb-open", error))?;
        }
        tab.view(PHONE_CELL);
        tab.click_selector("pb-phone-targets", "button[data-role=view-topics]")?;
        open(tab, NEED)?;
        tab.click_selector("pb-phone-targets", "button[data-role=view-panel]")?;
        receipt(
            &mut failures,
            tab.holds("pb-phone-targets", PHONE, NEED),
            "pb-phone-targets",
            PHONE_CELL,
        );
        tab.flush();
        if !tab.problems.is_empty() {
            return Err(Failed::new("pb-console", tab.problems.join("; ")));
        }
        Ok(())
    })();
    locale_off(tab);
    listener.shutdown();
    if let Err(failed) = ran {
        failures.push(format!(
            "web-smoke FAILED at {} (slice B): {}",
            failed.check, failed.detail
        ));
    }
    (!failures.is_empty()).then(|| failures.join("\n"))
}
