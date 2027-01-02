//! T2 tab lifecycle with a real browser, listener, and desk.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use ae::json::Value;

use super::{Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, ok, smoke_rig, start_listener};

const WIDE: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const NARROW: Cell = Cell {
    width: 360,
    height: 740,
    dark: true,
};
const ALL: &str = "button[data-role=side-all]";
const PIN: &str = "button[data-action=pin]";
const TOPICS_VIEW: &str = "[data-role=view-topics]";
const TARGET: &str = "t2-99";
const CURRENT: &str = "0199c0de-3122-4890-abcd-ef0123456789";
const NEXT: &str = "0199c0de-3123-4890-abcd-ef0123456789";

const CLIPPED: &str = r#"
const bar = document.querySelector('nav[aria-label=Topics]');
const all = bar.querySelector('button[data-role=side-all][aria-current=true]');
const target = bar.querySelector('button[data-role=side-row][data-slug="' + want + '"]');
const edge = bar.getBoundingClientRect().bottom;
const saw = {all: !!all, allVisible: all?.getBoundingClientRect().bottom <= edge,
  bottom: target?.getBoundingClientRect().bottom, edge, offset: bar.scrollTop,
  width: document.documentElement.scrollWidth};
return {ok: bar.clientHeight > 0 && saw.all && saw.allVisible && saw.bottom > edge + 1 &&
  saw.offset < 1 && saw.width <= innerWidth, saw};
"#;

const VISIBLE: &str = r"
const bar = document.querySelector('nav[aria-label=Topics]');
const selected = bar.querySelector('button[aria-current=true]');
const outer = bar.getBoundingClientRect();
const inner = selected?.getBoundingClientRect();
const saw = {slug: selected?.dataset.slug, top: inner?.top, bottom: inner?.bottom,
  panelTop: outer.top, panelBottom: outer.bottom, offset: bar.scrollTop};
return {ok: inner?.height > 0 && saw.slug === want && saw.offset > 0 &&
  saw.top >= saw.panelTop - 1 && saw.bottom <= saw.panelBottom + 1, saw};
";

const WHEEL_POINT: &str = r"
const bar = document.querySelector('nav[aria-label=Topics]');
const r = bar.getBoundingClientRect();
const x = Math.floor(r.left + r.width / 2);
const y = Math.floor(r.top + r.height / 2);
const saw = {x, y, canScroll: bar.scrollHeight > bar.clientHeight};
return {ok: saw.canScroll && bar.contains(document.elementFromPoint(x, y)), x, y, saw};
";

const WHEEL_MOVED: &str = r"
const bar = document.querySelector('nav[aria-label=Topics]');
const saw = {offset: bar.scrollTop, page: scrollY};
return {ok: saw.offset > 0 && saw.page === 0, saw};
";

const SCROLL_STAYS: &str = r"
const bar = document.querySelector('nav[aria-label=Topics]');
const selected = bar.querySelector('button[aria-current=true]');
const marker = bar.querySelector('[data-slug=t2-00]');
const clipped = selected?.getBoundingClientRect().bottom > bar.getBoundingClientRect().bottom + 1;
const saw = {offset: bar.scrollTop, slug: selected?.dataset.slug, marker: !!marker, clipped};
return {ok: saw.marker && saw.slug === want && saw.offset < 1 && saw.clipped, saw};
";

const KNOWN_LATE: &str = r"
const saw = !!document.querySelector('button[data-role=side-row][data-slug=t2-future]');
return {ok: saw, saw};
";

const BADGES: &str = r"
const [expected, marker] = JSON.parse(want);
const tabs = [...document.querySelectorAll('nav[aria-label=Topics] button:is([data-role=side-all],[data-role=side-row])')];
const badges = Object.fromEntries(tabs.flatMap(t => {
  const count = t.querySelector('[data-role=unread]');
  return count ? [[t.dataset.slug || 'all', count.textContent.trim()]] : [];
}));
const messages = [...document.querySelectorAll('article.msg .bub')];
const shown = messages.some(row => row.textContent.includes(marker));
const saw = {badges, shown};
return {ok: shown && Object.keys(badges).length === Object.keys(expected).length &&
  Object.entries(expected).every(([slug, count]) => badges[slug] === count), saw};
";

/// No session holds the role: the reason at the composer, and the way to an orchestrator where an
/// empty chat says `No messages yet.` otherwise.
const ROLE_ABSENT: &str = r"
const chip = document.querySelector('[data-role=standing] [data-role=seat]')?.textContent;
const rows = document.querySelectorAll('article.msg').length;
const notes = [...document.querySelectorAll('.stream p.gap')].map(note => note.textContent.trim());
const way = 'There is no orchestrator. To choose one, add orchestrator = <profile> under [roster] in ~/.ae/config, with a profile from [profiles]. Then run in a terminal: ae orchestrator';
return {ok: chip === 'Cannot send: there is no orchestrator.' && rows === 0 &&
  notes.includes(way) && !notes.includes('No messages yet.'), saw: {chip, rows, notes}};
";

const PRIOR: &str = r"
const old = [...document.querySelectorAll('article.msg')].find(row => row.textContent.includes(want));
const saw = old?.querySelector('.who span')?.textContent || '';
return {ok: saw.includes('prior 1'), saw};
";

const SELECTED: &str = r"
const tab = document.querySelector('nav[aria-label=Topics] button[aria-current=true]');
const panel = document.querySelector(want ? '[data-panel=topic]' : '[data-panel=all]');
const saw = {tab: tab ? tab.dataset.slug || '' : null,
  card: panel ? panel.dataset.slug || '' : null};
return {ok: saw.tab === want && saw.card === want, saw};
";

const MARK_ROW: &str = r"
const row = [...document.querySelectorAll('[data-panel=all] button.row')].find(button =>
  button.querySelector('.ln')?.textContent.split(' ')[0] === '#' + want);
if (row) row.dataset.t2Row = want;
return {ok: !!row, saw: row?.textContent};
";

const PIN_STATE: &str = r#"
const [slug, expected] = JSON.parse(want);
const panel = document.querySelector('[data-panel=topic][data-slug="' + slug + '"]');
const button = panel?.querySelector('button[data-action=pin]');
const tab = document.querySelector('button[data-role=side-row][data-slug="' + slug + '"]');
const saw = {pressed: button?.getAttribute('aria-pressed'), disabled: button?.disabled,
  pinned: !!tab?.hasAttribute('data-pinned'), height: button?.getBoundingClientRect().height};
return {ok: saw.pressed === String(expected) && saw.pinned === expected && saw.height >= 44, saw};
"#;

const STORAGE: &str = r"
const raw = localStorage.getItem('ae-web-pins');
const saw = raw === null ? null : JSON.parse(raw);
const expected = JSON.parse(want);
return {ok: Array.isArray(saw) && saw.length === expected.length &&
  expected.every(slug => saw.includes(slug)), saw};
";

const CORRUPT: &str = r"
const saw = {raw: localStorage.getItem('ae-web-pins'), pins: document.querySelectorAll('[data-pinned]').length,
  all: document.querySelector('button[data-role=side-all]')?.getAttribute('aria-current')};
return {ok: saw.raw === want && saw.pins === 0 && saw.all === 'true', saw};
";

const PINNED_STATE: &str = r#"
const [slug, state] = JSON.parse(want);
const panel = document.querySelector('[data-panel=topic][data-slug="' + slug + '"]');
const selected = document.querySelector('button[data-role=side-row][aria-current=true][data-slug="' + slug + '"]');
const label = {needs: 'Needs you', moving: 'Moving', quiet: 'Quiet', parked: 'Parked', closed: 'Closed'}[state] || state;
const sub = panel?.querySelector('.sub')?.textContent || '';
const fields = [...(panel?.querySelectorAll('.fld p.raw') || [])].map(p => p.textContent);
const saw = {pinned: !!selected?.hasAttribute('data-pinned'), sub, fields};
return {ok: saw.pinned && sub.includes(label) && !fields.includes(state), saw};
"#;

const CLOSED_DECISION: &str = r#"
const card = document.querySelector('[data-panel=topic][data-slug="' + want + '"]');
const selected = document.querySelector('button[data-role=side-row][aria-current=true][data-slug="' + want + '"]');
const fields = [...(card?.querySelectorAll('.fld p.raw') || [])].map(p => p.textContent);
const choice = card?.querySelector('form[data-item=D71]');
const saw = {selected: !!selected, closed: fields.includes('closed'), choice: !!choice};
return {ok: saw.selected && saw.closed && saw.choice, saw};
"#;

const LEFT_BAR: &str = r#"
const all = document.querySelector('button[data-role=side-all]')?.getAttribute('aria-current');
const gone = !document.querySelector('button[data-role=side-row][data-slug="' + want + '"]');
const saw = {all, gone};
return {ok: all === 'true' && gone && !!document.querySelector('[data-panel=all]'), saw};
"#;

const CLOSED_REOPENED: &str = r#"
const side = document.querySelector('nav[aria-label=Topics]');
const row = side?.querySelector('button[data-role=side-row][data-slug="' + want + '"]');
const panel = document.querySelector('[data-panel=topic]');
const closed = (panel?.querySelector('.sub')?.textContent || '').includes('Closed');
const saw = {side: !!side, row: !!row, card: panel?.dataset.slug, closed};
return {ok: saw.side && !saw.row && saw.card === want && saw.closed, saw};
"#;

const CAP: &str = r#"
const panel = document.querySelector('[data-panel=topic][data-slug="' + want + '"]');
const button = panel?.querySelector('button[data-action=pin]');
const pins = [...document.querySelectorAll('button[data-role=side-row][data-pinned]')].map(tab => tab.dataset.slug);
const expected = Array.from({length: 32}, (_, i) => 't2-' + String(i + 10));
const saw = {pins, disabled: button?.disabled, pressed: button?.getAttribute('aria-pressed')};
return {ok: saw.disabled === true && saw.pressed === 'false' &&
  pins.length === expected.length && expected.every(slug => pins.includes(slug)), saw};
"#;

fn script(tab: &mut Tab, check: &'static str, code: &str) -> Checked {
    tab.eval(code)
        .map(drop)
        .map_err(|why| Failed::new(check, why))
}

fn wait(tab: &mut Tab, check: &'static str, body: &str, want: &str) -> Checked {
    tab.until(check, body, want, PAGE_WAIT).map(drop)
}

fn select(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    let selector = if slug.is_empty() {
        ALL.to_owned()
    } else {
        format!(r#"button[data-role=side-row][data-slug="{slug}"]"#)
    };
    tab.click_selector(check, &selector)?;
    wait(tab, check, SELECTED, slug)
}

fn open_row(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    tab.holds(check, MARK_ROW, slug)?;
    tab.click_selector(check, &format!(r#"[data-t2-row="{slug}"]"#))?;
    wait(tab, check, SELECTED, slug)
}

fn memo(rig: &Rig, slug: &str, fields: &str) {
    ae::store::open(&rig.dir)
        .append_memo(format!("2026-11-24T08:00:00Z\ttui\ttopic-{slug}\t{fields}\n").as_bytes())
        .expect("publish T2 topic record");
}

fn board(rig: &Rig, decision: bool) {
    let items = if decision {
        ae::desk::parse_input(b"DECIDE\nD71 | Proceed? 1) Go 2) Hold #t2-99\n")
            .expect("T2 fixture decision")
    } else {
        Vec::new()
    };
    publish_board(rig, items);
}

fn publish_board(rig: &Rig, items: Vec<ae::desk::Item>) {
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .expect("publish T2 fixture board");
}

fn turn(path: &Path, second: u8, human: &str, assistant: &str) {
    let human = Value::str(human).render();
    let assistant = Value::str(assistant).render();
    let lines = format!(
        concat!(
            r#"{{"type":"user","timestamp":"2026-11-24T10:00:{second:02}Z","message":{{"role":"user","content":{human}}}}}"#,
            "\n",
            r#"{{"type":"assistant","timestamp":"2026-11-24T10:00:{second:02}Z","message":{{"role":"assistant","content":[{{"type":"text","text":{assistant}}}]}}}}"#,
            "\n",
        ),
        second = second,
        human = human,
        assistant = assistant,
    );
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open T2 transcript")
        .write_all(lines.as_bytes())
        .expect("append T2 transcript turn");
}

#[allow(
    clippy::disallowed_methods,
    reason = "read this isolated browser rig's own meta fixture"
)]
fn conversation(rig: &Rig, id: &str, prior: Option<&str>) -> PathBuf {
    let path = rig.dir.join("meta");
    let before = std::fs::read_to_string(&path).expect("T2 fixture meta");
    let store = rig.scratch.join("claude-t2");
    let lines = before
        .lines()
        .filter(|line| {
            !line.starts_with("harness_session.main=")
                && !line.starts_with("config_home.main=")
                && !line.starts_with("harness_session_prior.main=")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let prior = prior.map_or_else(String::new, |prior| {
        format!("harness_session_prior.main=claude:{prior}\n")
    });
    let replacement = path.with_extension("t2-new");
    std::fs::write(
        &replacement,
        format!(
            "{lines}\nharness_session.main={id}\nconfig_home.main={}\n{prior}",
            store.display()
        ),
    )
    .expect("publish T2 fixture conversation");
    std::fs::rename(replacement, path).expect("replace T2 fixture meta");
    let transcript = store.join("projects/t2");
    std::fs::create_dir_all(&transcript).expect("create T2 transcript project");
    transcript.join(format!("{id}.jsonl"))
}

fn overflow(tab: &mut Tab, rig: &Rig) -> Checked {
    const WHEEL: &str = "t2-wheel";
    const SCROLL: &str = "t2-scroll";
    tab.holds(WHEEL, CLIPPED, TARGET)?;
    let point = tab.until(WHEEL, WHEEL_POINT, "", PAGE_WAIT)?;
    tab.call(
        "Input.dispatchMouseEvent",
        Value::obj([
            ("type", Value::str("mouseWheel")),
            ("x", point.get("x").expect("wheel x").clone()),
            ("y", point.get("y").expect("wheel y").clone()),
            ("deltaX", Value::Num(0)),
            ("deltaY", Value::Num(700)),
        ]),
    );
    wait(tab, WHEEL, WHEEL_MOVED, "")?;
    ok(WHEEL, WIDE);

    tab.view(NARROW);
    tab.click_selector(SCROLL, TOPICS_VIEW)?;
    script(
        tab,
        SCROLL,
        "document.querySelector('nav[aria-label=Topics]').scrollTop = 0",
    )?;
    wait(tab, SCROLL, CLIPPED, TARGET)?;
    tab.click(SCROLL, "panel")?;
    // A side row click would scroll that row inside the harness before the product acted.
    open_row(tab, SCROLL, TARGET)?;
    tab.click_selector(SCROLL, TOPICS_VIEW)?;
    wait(tab, SCROLL, VISIBLE, TARGET)?;
    script(
        tab,
        SCROLL,
        "document.querySelector('nav[aria-label=Topics]').scrollTop = 0",
    )?;
    memo(rig, "t2-00", "title: Newly inserted | state: needs");
    wait(tab, SCROLL, SCROLL_STAYS, TARGET)?;
    ok(SCROLL, NARROW);

    tab.view(WIDE);
    Ok(())
}

fn unread(tab: &mut Tab, rig: &Rig, path: &Path) -> Checked {
    const CHECK: &str = "t2-unread";
    select(tab, CHECK, "")?;
    wait(tab, CHECK, BADGES, r#"[{},"T2 baseline"]"#)?;
    turn(
        path,
        2,
        "#t2-01 T2 owner",
        "#t2-01 #t2-02 #t2-future T2 pair",
    );
    wait(
        tab,
        CHECK,
        BADGES,
        r#"[{"t2-01":"1","t2-02":"1"},"T2 pair"]"#,
    )?;
    tab.holds(CHECK, BADGES, r#"[{"t2-01":"1","t2-02":"1"},"T2 owner"]"#)?;
    // Two independently recorded turns can have the same visible identity.
    turn(
        path,
        2,
        "T2 repeat prompt",
        "#t2-01 #t2-02 #t2-future T2 pair",
    );
    wait(
        tab,
        CHECK,
        BADGES,
        r#"[{"t2-01":"2","t2-02":"2"},"T2 repeat prompt"]"#,
    )?;
    // Knowing a topic now can add a tag to an old row without adding a turn.
    memo(rig, "t2-future", "title: Later topic | state: moving");
    wait(tab, CHECK, KNOWN_LATE, "")?;
    tab.holds(
        CHECK,
        BADGES,
        r#"[{"t2-01":"2","t2-02":"2"},"T2 baseline"]"#,
    )?;
    select(tab, CHECK, "t2-01")?;
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"2"},"T2 pair"]"#)?;
    turn(path, 3, "T2 next prompt", "#t2-01 #t2-02 T2 next");
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 next"]"#)?;

    // A standing console reads predecessors only when it opens. Let the
    // listener see the role absent, then restore it without reloading the page.
    let next = conversation(rig, NEXT, Some(CURRENT));
    turn(&next, 4, "T2 new conversation", "T2 untagged answer");
    ae::meta::rewrite(&rig.dir, "meta_agent", None).expect("remove the T2 fixture role");
    let gap = wait(tab, CHECK, ROLE_ABSENT, "").and_then(|()| wait(tab, CHECK, SELECTED, ""));
    ae::meta::rewrite(&rig.dir, "meta_agent", Some("true")).expect("restore the T2 fixture role");
    gap?;
    wait(tab, CHECK, PRIOR, "T2 baseline")?;
    tab.holds(CHECK, BADGES, r#"[{"t2-02":"3"},"T2 next"]"#)?;
    select(tab, CHECK, "t2-01")?;
    ok(CHECK, WIDE);
    new_turns(tab, &next)
}

fn new_turns(tab: &mut Tab, path: &Path) -> Checked {
    const CHECK: &str = "t2-new-turns";
    // As in the pin case, first read the topic that acquired its tag late.
    select(tab, CHECK, "t2-future")?;
    select(tab, CHECK, "t2-01")?;
    // The open topic reads the reply. All is still at the preceding turn.
    turn(path, 5, "#t2-01 T2 question", "#t2-01 T2 fifth");
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 fifth"]"#)?;
    let phone = Cell {
        width: 390,
        height: 844,
        ..NARROW
    };
    tab.view(phone);
    reload_chat(tab, CHECK)?;
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 fifth"]"#)?;
    wait(tab, CHECK, BOUNDARY, "T2 fifth")?;
    turn(path, 6, "T2 query", "T2 untagged sixth");
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 untagged sixth"]"#)?;
    tab.holds(CHECK, BOUNDARY, "T2 fifth")?;
    tab.click_selector(CHECK, TOPICS_VIEW)?;
    select(tab, CHECK, "t2-01")?;
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 fifth"]"#)?;
    tab.holds(CHECK, BOUNDARY, "")?;
    tab.click_selector(CHECK, TOPICS_VIEW)?;
    select(tab, CHECK, "")?;
    tab.holds(CHECK, BOUNDARY, "")?;
    // Two new turns after the reload share one divider in this topic.
    turn(path, 7, "#t2-01 T2 request", "#t2-01 T2 seventh");
    turn(path, 8, "T2 request", "#t2-01 T2 eighth");
    wait(
        tab,
        CHECK,
        BADGES,
        r#"[{"t2-01":"2","t2-02":"3"},"T2 eighth"]"#,
    )?;
    tab.holds(CHECK, BOUNDARY, "")?;
    tab.click_selector(CHECK, TOPICS_VIEW)?;
    select(tab, CHECK, "t2-01")?;
    wait(tab, CHECK, BOUNDARY, "T2 seventh")?;
    scrolled_reload(tab, path, phone)?;
    tab.view(WIDE);
    select(tab, CHECK, "t2-01")?;
    ok(CHECK, phone);
    Ok(())
}

const BOUNDARY: &str = r"
const lines = [...document.querySelectorAll('.stream [role=separator]')];
const next = lines[0]?.nextElementSibling;
const rect = lines[0]?.getBoundingClientRect();
const saw = {count: lines.length, next: next?.textContent, width: rect?.width, height: rect?.height};
return {ok: want ? lines.length === 1 && rect.width > 0 && rect.height > 0 &&
  next?.matches('article.msg') && next.querySelector('.bub')?.textContent.includes(want)
  : !lines.length, saw};
";

fn reload_chat(tab: &mut Tab, check: &'static str) -> Checked {
    script(tab, check, "window.__aeStale = 1")?;
    tab.call("Page.reload", Value::Obj(Vec::new()));
    wait(tab, check, READY, "")
}

fn scrolled_reload(tab: &mut Tab, path: &Path, phone: Cell) -> Checked {
    const CHECK: &str = "t2-scrolled-reload";
    turn(path, 9, "T2 plain", "T2 plain ninth");
    turn(path, 10, "T2 next", "#t2-01 T2 tenth");
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 tenth"]"#)?;
    reload_chat(tab, CHECK)?;
    wait(tab, CHECK, BOUNDARY, "T2 plain ninth")?;
    tab.holds(CHECK, BADGES, r#"[{"t2-02":"3"},"T2 tenth"]"#)?;
    tab.holds(
        CHECK,
        r"
const stream = document.querySelector('.stream');
stream.scrollTop = 0;
await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
const saw = {top: stream.scrollTop, extra: stream.scrollHeight - stream.clientHeight};
return {ok: saw.top === 0 && saw.extra > 48, saw};",
        "",
    )?;
    turn(path, 11, "T2 last prompt", "T2 below the fold");
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 below the fold"]"#)?;
    let jump = "return {ok: !!document.querySelector('[data-role=jump-new]')}";
    wait(tab, CHECK, jump, "")?;
    reload_chat(tab, CHECK)?;
    wait(tab, CHECK, BOUNDARY, "T2 below the fold")?;
    tab.click_selector(CHECK, TOPICS_VIEW)?;
    turn(path, 12, "T2 hidden prompt", "T2 behind Topics");
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 behind Topics"]"#)?;
    reload_chat(tab, CHECK)?;
    tab.holds(CHECK, BOUNDARY, "T2 behind Topics")?;
    hidden_chat(tab, path)?;
    ok(CHECK, phone);
    Ok(())
}

const HIDE: &str = "window.__t2Read = localStorage.getItem('ae-web-seen');
    Object.defineProperty(document, 'hidden', {configurable:true, value:true});
    document.dispatchEvent(new Event('visibilitychange'))";
const SHOW: &str = "delete document.hidden; document.dispatchEvent(new Event('visibilitychange'))";
// The listener can reuse a snapshot for a second. The wake poll must see the appended turn.
const FRESH_READ: &str = r"
const last = performance.getEntriesByType('resource').filter(r => r.name.endsWith('/api/state')).at(-1);
const saw = last && performance.now() - last.responseEnd;
return {ok: saw > 1000, saw};";

fn hidden_chat(tab: &mut Tab, path: &Path) -> Checked {
    const CHECK: &str = "t2-hidden-chat";
    // The first poll after sleep brings the reply.
    wait(tab, CHECK, FRESH_READ, "")?;
    script(tab, CHECK, HIDE)?;
    turn(path, 13, "T2 asleep", "T2 after sleep");
    script(tab, CHECK, SHOW)?;
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 after sleep"]"#)?;
    tab.holds(CHECK, BOUNDARY, "T2 after sleep")?;
    two_replies(tab, path, 14, "")?;
    tab.click_selector(CHECK, TOPICS_VIEW)?;
    select(tab, CHECK, "t2-01")?;
    tab.holds(CHECK, BOUNDARY, "")?;
    two_replies(tab, path, 16, "#t2-01 ")
}

fn two_replies(tab: &mut Tab, path: &Path, second: u8, prefix: &str) -> Checked {
    const CHECK: &str = "t2-background-poll";
    let first = format!("T2 away {second}");
    let next = format!("T2 returned {second}");
    // The background poll brings the first reply. The wake poll brings the second.
    wait(tab, CHECK, FRESH_READ, "")?;
    script(tab, CHECK, HIDE)?;
    turn(path, second, "T2 away", &format!("{prefix}{first}"));
    let shown = |text: &str| format!(r#"[{{"t2-02":"3"}},"{text}"]"#);
    wait(tab, CHECK, BADGES, &shown(&first))?;
    let unread = "return {ok: localStorage.getItem('ae-web-seen') === window.__t2Read};";
    tab.holds(CHECK, unread, "")?;
    wait(tab, CHECK, FRESH_READ, "")?;
    turn(path, second + 1, "T2 back", &format!("{prefix}{next}"));
    script(tab, CHECK, SHOW)?;
    wait(tab, CHECK, BADGES, &shown(&next))?;
    tab.holds(CHECK, BOUNDARY, &first)
}

fn stored_marks(tab: &mut Tab) -> Checked {
    const CHECK: &str = "t2-stored-marks";
    // Keep only the earlier version's fields. The topic count survives.
    script(
        tab,
        CHECK,
        r"
const key = 'ae-web-seen';
const {base, topics} = JSON.parse(localStorage.getItem(key));
localStorage.setItem(key, JSON.stringify({base, topics}));",
    )?;
    reload_chat(tab, CHECK)?;
    wait(tab, CHECK, BADGES, r#"[{"t2-02":"3"},"T2 tenth"]"#)?;
    tab.holds(CHECK, BOUNDARY, "")?;
    for action in [
        "localStorage.removeItem('ae-web-seen')",
        "localStorage.setItem('ae-web-seen', '{broken')",
    ] {
        script(tab, CHECK, action)?;
        reload_chat(tab, CHECK)?;
        wait(tab, CHECK, BADGES, r#"[{},"T2 tenth"]"#)?;
        tab.holds(CHECK, BOUNDARY, "")?;
    }
    ok(CHECK, WIDE);
    Ok(())
}

fn pins_and_close(tab: &mut Tab, rig: &Rig) -> Checked {
    const PIN_CHECK: &str = "t2-pin";
    const CLOSE: &str = "t2-close";
    let pin = r#"["t2-01",true]"#;
    wait(tab, PIN_CHECK, PIN_STATE, r#"["t2-01",false]"#)?;
    // A different tab can write the same key before this tab sees its event.
    script(
        tab,
        PIN_CHECK,
        r#"localStorage.setItem('ae-web-pins', '["t2-02"]')"#,
    )?;
    tab.click_selector(PIN_CHECK, PIN)?;
    wait(tab, PIN_CHECK, PIN_STATE, pin)?;
    tab.holds(PIN_CHECK, STORAGE, r#"["t2-01","t2-02"]"#)?;
    memo(rig, "t2-01", "state: quiet");
    wait(tab, PIN_CHECK, PINNED_STATE, r#"["t2-01","quiet"]"#)?;
    select(tab, PIN_CHECK, "")?;

    // A turn tagged before its topic was known has no live mark. Read it before reload.
    select(tab, PIN_CHECK, "t2-future")?;
    select(tab, PIN_CHECK, "t2-01")?;
    memo(rig, "t2-01", "state: closed | close: T2 pinned close");
    wait(tab, CLOSE, PINNED_STATE, r#"["t2-01","closed"]"#)?;
    script(tab, PIN_CHECK, "window.__aeStale = 1")?;
    tab.call("Page.reload", Value::Obj(Vec::new()));
    wait(tab, PIN_CHECK, READY, "")?;
    wait(tab, PIN_CHECK, SELECTED, "")?;
    wait(tab, PIN_CHECK, BADGES, r#"[{"t2-02":"3"},"T2 next"]"#)?;
    select(tab, PIN_CHECK, "t2-01")?;
    wait(tab, PIN_CHECK, PIN_STATE, pin)?;
    tab.click_selector(PIN_CHECK, PIN)?;
    wait(tab, PIN_CHECK, PIN_STATE, r#"["t2-01",false]"#)?;
    tab.holds(PIN_CHECK, STORAGE, r#"["t2-02"]"#)?;
    select(tab, PIN_CHECK, "")?;
    tab.holds(PIN_CHECK, LEFT_BAR, "t2-01")?;
    ok(PIN_CHECK, WIDE);

    open_row(tab, CLOSE, "t2-manual")?;
    memo(
        rig,
        "t2-manual",
        "state: closed | close: T2 temporary close",
    );
    wait(tab, CLOSE, LEFT_BAR, "t2-manual")?;
    tab.holds(CLOSE, MARK_ROW, "t2-manual")?;
    tab.click_selector(CLOSE, r#"[data-t2-row="t2-manual"]"#)?;
    wait(tab, CLOSE, CLOSED_REOPENED, "t2-manual")?;
    select(tab, CLOSE, "t2-99")?;
    memo(
        rig,
        "t2-99",
        "state: closed | close: T2 decision still open",
    );
    wait(tab, CLOSE, CLOSED_DECISION, "t2-99")?;
    board(rig, false);
    wait(tab, CLOSE, LEFT_BAR, "t2-99")?;
    ok(CLOSE, WIDE);
    Ok(())
}

fn pin_input(tab: &mut Tab) -> Checked {
    const CHECK: &str = "t2-pin-input";
    script(
        tab,
        CHECK,
        "localStorage.setItem('ae-web-pins', '{broken'); window.__aeStale = 1",
    )?;
    tab.call("Page.reload", Value::Obj(Vec::new()));
    wait(tab, CHECK, READY, "")?;
    tab.holds(CHECK, CORRUPT, "{broken")?;
    select(tab, CHECK, "t2-02")?;
    script(
        tab,
        CHECK,
        r"
const pins = ['MIXED', null, {slug: 't2-02'}, '-invalid', 'a'.repeat(49),
  't2-10', 't2-10', ...Array.from({length: 32}, (_, i) => 't2-' + String(i + 11))];
const key = 'ae-web-pins';
localStorage.setItem(key, JSON.stringify(pins));
dispatchEvent(new StorageEvent('storage', {key, storageArea: localStorage}));
",
    )?;
    wait(tab, CHECK, CAP, "t2-02")?;
    select(tab, CHECK, "t2-10")?;
    tab.click_selector(CHECK, PIN)?;
    let want = Value::Arr((11..42).map(|i| Value::str(format!("t2-{i}"))).collect()).render();
    tab.holds(CHECK, STORAGE, &want)?;
    ok(CHECK, WIDE);
    Ok(())
}

pub(super) fn check_t2(tab: &mut Tab) -> Checked {
    let rig = smoke_rig();
    for i in (1..=2).chain(10..=42).chain([99]) {
        memo(
            &rig,
            &format!("t2-{i:02}"),
            &format!("title: T2 topic {i:02} with plenty of words | state: moving"),
        );
    }
    memo(&rig, "t2-manual", "title: T2 manual | state: quiet");
    let path = conversation(&rig, CURRENT, None);
    turn(
        &path,
        1,
        "T2 initial question",
        "#t2-01 #t2-future T2 baseline",
    );
    let listener = start_listener(&rig.scratch);
    tab.view(WIDE);
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str(listener.link()))]),
    );
    let result = if let Some(error) = loaded.get_str("errorText") {
        Err(Failed::new(
            "t2-start",
            format!("could not load T2 page: {error}"),
        ))
    } else {
        (|| {
            wait(tab, "t2-ready", READY, "")?;
            overflow(tab, &rig)?;
            board(&rig, true);
            unread(tab, &rig, &path)?;
            pins_and_close(tab, &rig)?;
            stored_marks(tab)?;
            pin_input(tab)
        })()
    };
    drop(tab.eval("localStorage.removeItem('ae-web-pins')"));
    let result = super::stage_end(tab, "t2-census", listener.addr(), result);
    listener.shutdown();
    result
}

fn needs_page(tab: &mut Tab, rig: &Rig) -> Checked {
    const CASE: &str = "webneeds166-count";
    let badges = r"
const many = role => [...document.querySelectorAll('[data-role='+role+']')];
const dead = many('dead-seat')[0];
const saw = {labels:many('needs-count').map(x=>x.textContent.trim()), entry:dead?.textContent,
  more:many('dead-more')[0]?.textContent, other:many('untagged-needs')[0]?.textContent};
return {ok:[...document.querySelectorAll('[data-panel=all] button.row .ln')].some(n=>n.textContent.trim()==='#smoke · waits on you (1)') && saw.labels.length===2 && ['view-topics','view-panel'].every(role=>
  many(role)[0]?.querySelector('[data-role=needs-count]')?.textContent.trim()==='27') &&
  dead?.dataset.session==='lab' && dead.dataset.seat==='a<b>' && !dead.querySelector('b') &&
  saw.entry.includes('a<b> · lab') && dead.querySelector('[data-role=dead-way]')?.textContent.includes('ae @lab relaunch a<b>') &&
  dead.closest('.sgroup[data-group=needs]') && saw.more?.includes('and 4 more') && many('dead-seat').length===20 &&
  saw.other?.includes('1 decision without a topic'), saw};";
    wait(tab, CASE, badges, "")?;
    tab.click_selector(CASE, "[data-role=untagged-needs]")?;
    let overview = "return {ok:!!document.querySelector('[data-role=view-panel].on') && !!document.querySelector('[data-panel=all]')}";
    wait(tab, CASE, overview, "")?;
    tab.click_selector(CASE, TOPICS_VIEW)?;
    board(rig, false);
    memo(rig, "smoke", "state: moving");
    memo(rig, "now", "state: moving");
    let panel = r"
const saw = document.querySelectorAll('[data-role=needs-count], [data-role=dead-seat], [data-role=untagged-needs], .sgroup[data-group=needs]').length;
return {ok:saw===0,saw};";
    wait(tab, CASE, panel, "")
}

fn drafts(tab: &mut Tab, rig: &Rig) -> Checked {
    const CASE: &str = "webneeds166-phone";
    const LONG: &str = "abcdefghijklmnopqrstuvwx";
    const PARKED: &str = "parked166";
    let open = |t: &mut Tab, slug: &str, text: &str| {
        t.click_selector(CASE, TOPICS_VIEW)?;
        select(t, CASE, slug)?;
        let chat = "document.querySelector('[data-role=view-chat]').click()";
        script(t, CASE, chat)?;
        wait(
            t,
            CASE,
            r"
const [slug, value] = JSON.parse(want);
const saw = {box:box166()?.value, tag:document.querySelector('.tag-name')?.textContent||''};
return {ok:saw.box===value && saw.tag===(slug?'#'+slug:''),saw};",
            &format!(r#"["{slug}","{text}"]"#),
        )
    };
    open(tab, "smoke", "")?;
    script(tab, CASE, "type166('first')")?;
    open(tab, LONG, "")?;
    script(tab, CASE, "type166('second')")?;
    open(tab, "", "")?;
    script(tab, CASE, "type166('general')")?;
    open(tab, "smoke", "first")?;
    script(tab, CASE, "window.__aeStale = 1")?;
    tab.call("Page.reload", Value::Obj(Vec::new()));
    wait(tab, CASE, READY, "")?;
    open(tab, "", "general")?;
    open(tab, LONG, "second")?;
    let phone = |height| Cell { height, ..NARROW };
    tab.view(phone(640));
    script(tab, CASE, "type166('x'.repeat(240))")?;
    wait(
        tab,
        CASE,
        r"
const chip=document.querySelector('.tag-name'),send=document.querySelector('.composer button.send');
const saw={name:send.getAttribute('aria-label'),chip:chip.textContent,width:chip.clientWidth,need:chip.scrollWidth};
return {ok:matchMedia('(pointer:coarse)').matches && saw.name==='Send to #'+want && saw.width>0 && saw.width>=saw.need && saw.chip==='#'+want &&
  box166().getBoundingClientRect().bottom<=chip.getBoundingClientRect().top+1,saw};",
        LONG,
    )?;
    script(tab, CASE, "type166('second')")?;
    open(tab, "smoke", "first")?;
    script(tab, CASE, "keyboard166()")?;
    super::web_p2_browser_spec::enter(tab, 0);
    let newline =
        r"const saw=[box166().value,sent166];return {ok:saw[0]==='first\n'&&!sent166.length,saw};";
    tab.holds(CASE, newline, "")?;
    script(tab, CASE, "type166(box166().value+'next')")?;
    tab.click_selector(CASE, ".composer .send")?;
    let delivered = r"return {ok:box166().value===''&&sent166.length===1&&sent166[0]==='#smoke: first\nnext',saw:sent166};";
    wait(tab, CASE, delivered, "")?;
    open(tab, LONG, "second")?;
    script(tab, CASE, "delete visualViewport.height;box166().focus()")?;
    tab.view(phone(400));
    super::web_p2_browser_spec::enter(tab, 0);
    let resized = r"return {ok:box166().value==='second\n'&&sent166.length===1,saw:sent166};";
    tab.holds(CASE, resized, "")?;
    tab.view(phone(640));
    script(tab, CASE, "type166('second')")?;
    super::web_p2_browser_spec::enter(tab, 0);
    let key = r"return {ok:box166().value===''&&sent166[1]==='#'+want+': second',saw:sent166};";
    wait(tab, CASE, key, LONG)?;
    open(tab, "", "general")?;
    let off = Value::obj([("enabled", Value::Bool(false))]);
    tab.call("Emulation.setTouchEmulationEnabled", off);
    script(tab, CASE, "keyboard166()")?;
    super::web_p2_browser_spec::enter(tab, 0);
    let fine = "return {ok:!matchMedia('(pointer:coarse)').matches&&sent166[2]==='general'&&!box166().value,saw:sent166};";
    wait(tab, CASE, fine, "")?;
    open(tab, "now", "")?;
    script(tab, CASE, "type166('preserved')")?;
    memo(rig, "now", "state: closed | close: done");
    let moved = r"
const note=document.querySelector('[data-role=draft-moved]')?.textContent;
const saw={note,box:box166().value,tag:!!document.querySelector('.tag-name')};
return {ok:note?.includes('Your draft for #'+want+' moved to All: that topic is closed or gone.') &&
  saw.box==='preserved' && !saw.tag,saw};";
    wait(tab, CASE, moved, "now")?;

    // LONG still waits for a reply to "second", so closing it would keep its row.
    memo(rig, PARKED, "title: Parked | state: moving");
    wait(
        tab,
        CASE,
        "return {ok:!!document.querySelector('[data-role=side-row][data-slug='+want+']')};",
        PARKED,
    )?;
    // Close a parked topic while All still awaits its own receipt.
    open(tab, PARKED, "")?;
    script(tab, CASE, "type166('parked')")?;
    open(tab, "", "preserved")?;
    delayed_receipt(tab, rig, PARKED)
}

fn delayed_receipt(tab: &mut Tab, rig: &Rig, parked: &str) -> Checked {
    const CASE: &str = "webneeds166-receipt";
    script(tab, CASE, "window.delay166 = true")?;
    tab.click_selector(CASE, ".composer .send")?;
    wait(
        tab,
        CASE,
        "return {ok:!!window.release166,saw:sent166};",
        "",
    )?;
    memo(rig, parked, "state: closed | close: done");
    let closed = r"
const row = document.querySelector('[data-role=side-row][data-slug='+want+']');
return {ok:!!document.querySelector('[data-role=side-all]') && !row,saw:box166().value};";
    wait(tab, CASE, closed, parked)?;
    tab.holds(
        CASE,
        "return {ok:box166().value===want,saw:box166().value};",
        "preserved",
    )?;
    script(tab, CASE, "window.release166()")?;
    let restored = r"
const note=[...document.querySelectorAll('[data-role=draft-moved]')].some(n=>n.textContent.includes('#'+want+' moved to All'));
const saw={sent:sent166,box:box166().value,note};
return {ok:note && saw.sent.length===4 && saw.sent[3]==='preserved' && saw.box==='parked',saw};";
    wait(tab, CASE, restored, parked)
}

const CARD168: &str = r"
const panel = document.querySelector('[data-panel=topic][data-slug=heads]');
const head = panel?.querySelector('.fld > h3')?.textContent.trim();
const note = [...(panel?.querySelectorAll('p.note') || [])]
  .map(p => p.textContent.trim()).find(text => text.includes('cannot be closed'));
const saw = {head, note, text: panel?.textContent};
return {ok: head + ' / ' + note === want && saw.text.includes('Answered: 1) Ship'), saw};";

const COUNT168: &str = r"
const section = document.querySelector('[data-panel=all] [data-section=decisions]');
const count = section?.querySelector('.grp > span + span')?.textContent || 'none';
const need = !!section?.querySelector('.grp.need');
const line = section?.querySelector('[data-item=D81]')?.textContent || '';
const saw = {count, need, line};
return {ok: count === want && need === (want !== 'none') && line.includes('Answered: 1) Ship'), saw};";

/// webheads168: an answered decision waits on nobody. Its card says so and the
/// count keeps the open ones; an open decision beside it heads the card as a wait
/// again.
fn answered_heads(tab: &mut Tab, rig: &Rig) -> Checked {
    const CASE: &str = "webheads168";
    const ASKED: &str =
        "DECIDE\nD81 | Ship it? 1) Ship 2) Hold #heads\nD82 | Rename it? 1) Yes 2) No\n";
    const TAB: &str = "document.querySelector('[data-role=view-panel]').click()";
    let publish = |board: &str| {
        let items = ae::desk::parse_input(board.as_bytes()).expect("webheads168 decisions");
        publish_board(rig, items);
    };
    let show = |t: &mut Tab, slug: &str| {
        t.click_selector(CASE, TOPICS_VIEW)?;
        select(t, CASE, slug)?;
        script(t, CASE, TAB)
    };
    // A press looks once, so it waits until the page shows an enabled target.
    let press = |t: &mut Tab, selector: &str| {
        let ready = "const el = document.querySelector(want); \
             return {ok: !!el && !el.matches(':disabled'), saw: !!el};";
        wait(t, CASE, ready, selector)?;
        t.click_selector(CASE, selector)
    };
    memo(rig, "heads", "title: Heads | state: moving");
    publish(ASKED);
    // The delayed receipt stage left every send held.
    script(tab, CASE, "window.delay166 = false")?;
    let listed = "return {ok: !!document.querySelector(want)};";
    wait(tab, CASE, listed, "[data-role=side-row][data-slug=heads]")?;
    show(tab, "heads")?;
    press(
        tab,
        "[data-panel=topic] [data-item=D81] button[data-choice='1']",
    )?;
    let answered = "Answered / This topic cannot be closed until the orchestrator removes the answered decision.";
    wait(tab, CASE, CARD168, answered)?;
    show(tab, "")?;
    wait(tab, CASE, COUNT168, "1")?;
    press(
        tab,
        "[data-panel=all] [data-item=D82] button[data-choice='2']",
    )?;
    wait(tab, CASE, COUNT168, "none")?;
    publish(&format!("{ASKED}D83 | Announce it? 1) Yes 2) No #heads\n"));
    show(tab, "heads")?;
    let open = "Waits for you / This topic is under Needs you, so it cannot be closed from here.";
    wait(tab, CASE, CARD168, open)
}

const FLEET166: &str = r"
// Reload a real desk and hold only the fleet sample fixed across polls.
(() => {
const original = window.fetch.bind(window); window.sent166 = [];
const seen = new Set();
window.fetch = async (target, options) => {
  const answer = await original(target, options);
  if (String(target).endsWith('/api/send')) {
    // A queued or busy answer can repeat the same draft. Count each nonce once.
    const {nonce, text} = JSON.parse(options.body);
    if (!seen.has(nonce)) {
      seen.add(nonce);
      sent166.push(text);
    }
    if (window.delay166 && answer.status === 200) {
      await new Promise(resolve => {window.release166 = () => {window.delay166 = false; resolve();};});
    }
  }
  if (!String(target).endsWith('/api/state') || answer.status !== 200) return answer;
  const state = await answer.json();
  if (state.desk?.decide?.length) {
    state.fleet = {...state.fleet, dead:Array.from({length:20},(_,i)=>({session:'lab',seat:i?'peer'+i:'a<b>'}))};
    state.fleet.dead_total = 24;
  }
  return Response.json(state);
};
window.keyboard166 = () => {
  Object.defineProperty(visualViewport,'height',{value:400,configurable:true});
  box166().focus();
  box166().setSelectionRange(99,99);
};
window.box166 = () => document.querySelector('.composer textarea');
window.type166 = value => {
  const field = box166(); field.focus(); field.value = value;
  field.dispatchEvent(new Event('input',{bubbles:true}));
};
})();
";

// smalls177: a topic's place in the side panel and its row under All topics. `want` is that
// row's whole text; the reply group holds the topic exactly when the row counts a reply.
const ROW177: &str = r"
const slug = want.split(' ')[0].slice(1);
const side = '[data-role=side-row][data-slug=' + slug + ']';
const listed = !!document.querySelector(side);
const reply = !!document.querySelector('[data-group=reply] ' + side);
const row = [...document.querySelectorAll('[data-panel=all] button.row .ln')]
  .map(line => line.textContent).find(line => line.split(' ')[0] === '#' + slug);
const saw = {listed, reply, row};
return {ok: listed && reply === want.includes('waiting for a reply') && row === want, saw};";

/// A console ask that is still open and tags `slug`: a reply the owner waits for.
fn console_ask(rig: &Rig, number: u8, slug: &str) {
    let ask = Value::obj([
        ("ts", Value::str("2026-11-24T10:00:00Z")),
        ("actor", Value::str(ae::tracked::CONSOLE_SINK)),
        ("action", Value::str("ask")),
        ("target", Value::str("lead")),
        ("target_slot", Value::str("main")),
        ("target_session", Value::str(&rig.session)),
        (
            "ref",
            Value::str(format!("ae-20261124T100000Z-000001{number}")),
        ),
        (
            "summary",
            Value::str(format!("#{slug} say what comes next")),
        ),
    ]);
    ae::store::open(&rig.dir)
        .append_event(&format!("{}\n", ask.render()))
        .expect("smalls177 fixture ask");
}

/// smalls177 (S6): an answered decision is no reply wait. Its topic leaves the reply group and
/// its row counts nothing; an open ask beside it counts one; the walk says of each what holds
/// the topic.
fn answered_replies(tab: &mut Tab, rig: &Rig) -> Checked {
    const CASE: &str = "smalls177";
    const ASKED: &str =
        "DECIDE\nD81 | Ship it? 1) Ship 2) Hold #heads\nD82 | Rename it? 1) Yes 2) No\n";
    const THERE: &str = "return {ok: !!document.querySelector(want)};";
    const WHY: &str = "const saw = document.querySelector('.walk .w-gone')?.textContent || ''; \
         return {ok: saw.endsWith(want), saw};";
    // The walk covers the page, so a choice behind it takes a DOM click.
    const CHOOSE: &str = "const el = document.querySelector(want); \
         if (!el || el.matches(':disabled')) return {ok: false, saw: !!el}; \
         el.click(); return {ok: true, saw: true};";
    let publish = |board: &str| {
        let items = ae::desk::parse_input(board.as_bytes()).expect("smalls177 decisions");
        publish_board(rig, items);
    };
    let all_topics = |t: &mut Tab| {
        t.click_selector(CASE, TOPICS_VIEW)?;
        select(t, CASE, "")?;
        script(
            t,
            CASE,
            "document.querySelector('[data-role=view-panel]').click()",
        )
    };
    publish(ASKED);
    all_topics(tab)?;
    wait(tab, CASE, ROW177, "#heads")?;
    console_ask(rig, 77, "heads");
    wait(tab, CASE, ROW177, "#heads · waiting for a reply (1)")?;
    // A topic that waits cannot be walked, so the walk opens before this one waits.
    memo(rig, "calm168", "title: Calm | state: quiet");
    wait(tab, CASE, MARK_ROW, "calm168")?;
    open_row(tab, CASE, "calm168")?;
    tab.click_selector(CASE, "[data-panel=topic] .cl-line")?;
    wait(tab, CASE, THERE, ".walk")?;
    publish(&format!("{ASKED}D85 | Drop it? 1) Yes 2) No #calm168\n"));
    wait(
        tab,
        CASE,
        CHOOSE,
        "[data-panel=topic] [data-item=D85] button[data-choice='1']",
    )?;
    wait(tab, CASE, WHY, "still has an answered decision.")?;
    console_ask(rig, 78, "calm168");
    wait(tab, CASE, WHY, "waits for a reply.")?;
    tab.click_selector(CASE, ".walk .w-stop")?;
    all_topics(tab)?;
    wait(tab, CASE, ROW177, "#calm168 · waiting for a reply (1)")
}

pub(super) fn check_webneeds(tab: &mut Tab) -> Checked {
    let rig = smoke_rig();
    memo(&rig, "now", "title: Now | state: needs");
    memo(&rig, "abcdefghijklmnopqrstuvwx", "state: moving");
    let items = ae::desk::parse_input(
        b"DECIDE\nD71 | Go? 1) Go 2) Wait #smoke #abcdefghijklmnopqrstuvwx\nD72 | No topic\n",
    )
    .expect("fixture decisions");
    publish_board(&rig, items);
    turn(&conversation(&rig, CURRENT, None), 1, "Ready", "Starting");
    let listener = start_listener(&rig.scratch);
    let injected = tab.call(
        "Page.addScriptToEvaluateOnNewDocument",
        Value::obj([("source", Value::str(FLEET166))]),
    );
    tab.view(Cell {
        width: 390,
        height: 844,
        ..NARROW
    });
    let touch = |on| Value::obj([("enabled", Value::Bool(on))]);
    tab.call("Emulation.setTouchEmulationEnabled", touch(true));
    drop(tab.eval("window.__aeStale = 1"));
    tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str(listener.link()))]),
    );
    let result = (|| {
        wait(tab, "webneeds166-ready", READY, "")?;
        tab.click_selector("webneeds166-count", TOPICS_VIEW)?;
        needs_page(tab, &rig)?;
        drafts(tab, &rig)?;
        answered_heads(tab, &rig)?;
        answered_replies(tab, &rig)
    })();
    tab.call("Emulation.setTouchEmulationEnabled", touch(false));
    if let Some(id) = injected.get_str("identifier") {
        tab.call(
            "Page.removeScriptToEvaluateOnNewDocument",
            Value::obj([("identifier", Value::str(id))]),
        );
    }
    let result = super::stage_end(tab, "webneeds166-census", listener.addr(), result);
    listener.shutdown();
    result
}
