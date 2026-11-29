//! An actual report click and the side panel's closed-topic exceptions.

use std::collections::BTreeMap;
use std::path::Path;

use super::web_p5_links_spec::{REPORT, say, worktree};
use super::{
    Browser, CELLS, Checked, Failed, PAGE_WAIT, Rig, Socket, Tab, Value, await_evidence, http_get,
    json, ok, smoke_rig, start_listener,
};

const LINK_CHECK: &str = "p5-chat-file-link";
const REPORT_CHECK: &str = "p5-report-new-tab";
const CLOSED_CHECK: &str = "p5-closed-topics";
const WIDE: super::Cell = CELLS[3];
const HOSTILE: &str = "<img id=p5-foreign src=x onerror=alert(1)>";
const WEB_URL: &str = "HTTPS://example.invalid/read";
const ALL: &str = "[data-role=side-all]";
const FOLD: &str = "[data-group=rest] [data-action=toggle-group]";

const LINK: &str = r"
const {label, body, url, webUrl} = JSON.parse(want);
const bubble = [...document.querySelectorAll('.bub')].find(node => node.textContent === body);
const links = [...(bubble?.querySelectorAll('a') || [])];
const [link, web] = links;
const secret = sessionStorage.getItem('ae-web-session');
const newTab = anchor => anchor.target === '_blank' && anchor.relList.contains('noopener') &&
  anchor.relList.contains('noreferrer');
const saw = {body: bubble?.textContent, links: links.map(anchor => anchor.outerHTML),
  authenticated: !!secret, rawMarkup: !!document.querySelector('#p5-foreign')};
return {ok: saw.authenticated && !saw.rawMarkup && links.length === 2 &&
  link.textContent === label && link.href === url && newTab(link) && !link.href.includes(secret) &&
  web.textContent === webUrl && web.getAttribute('href') === webUrl && newTab(web), saw};
";

const LINK_POINT: &str = r"
const link = [...document.querySelectorAll('.bub a')].find(anchor => anchor.href === want);
link?.scrollIntoView({block: 'nearest'});
const rect = link?.getClientRects()[0];
if (!rect) return {ok: false, saw: 'no link box'};
const x = Math.round(rect.left + rect.width / 2);
const y = Math.round(rect.top + rect.height / 2);
const hit = document.elementFromPoint(x, y);
return {ok: hit === link || link.contains(hit), x, y, saw: {x, y, hit: hit?.outerHTML}};
";

const OPEN_REPORT: &str = r"
const element = document.querySelector('#report');
const saw = {command: element?.textContent, color: element && getComputedStyle(element).color,
  contentType: document.contentType, opener: window.opener !== null,
  bearer: sessionStorage.getItem('ae-web-session') !== null, url: location.href};
return {ok: saw.command === 'P5 report script ran' && saw.color === 'rgb(37, 101, 153)' &&
  saw.contentType === 'text/html' && !saw.opener && !saw.bearer && saw.url === want, saw};
";

fn popup(browser: &Browser, url: &str) -> Result<(String, Tab), Failed> {
    let target = await_evidence(PAGE_WAIT, || {
        let list = http_get(browser.port, "/json/list")?;
        let Value::Arr(targets) = json::parse(&list).ok()? else {
            return None;
        };
        targets.into_iter().find(|target| {
            target.get_str("type") == Some("page") && target.get_str("url") == Some(url)
        })
    })
    .ok_or_else(|| Failed::new(REPORT_CHECK, format!("no new page target at {url}")))?;
    let id = target
        .get_str("id")
        .ok_or_else(|| Failed::new(REPORT_CHECK, "the new page has no target id"))?;
    let path = target
        .get_str("webSocketDebuggerUrl")
        .and_then(|websocket| websocket.find("/devtools/").map(|at| &websocket[at..]))
        .ok_or_else(|| Failed::new(REPORT_CHECK, "the new page has no DevTools socket"))?;
    let child = Tab {
        socket: Socket::open(browser.port, path),
        next: 1,
        replies: BTreeMap::new(),
        problems: Vec::new(),
        planted: 0,
        fault: None,
    };
    Ok((id.to_owned(), child))
}

fn report_opening(tab: &mut Tab, browser: &Browser, label: &str, body: &str, url: &str) -> Checked {
    let want = Value::obj([
        ("label", Value::str(label)),
        ("body", Value::str(body)),
        ("url", Value::str(url)),
        ("webUrl", Value::str(WEB_URL)),
    ])
    .render();
    tab.until(LINK_CHECK, LINK, &want, PAGE_WAIT)?;
    ok(LINK_CHECK, WIDE);
    let point = tab.verdict(REPORT_CHECK, LINK_POINT, url)?;
    tab.press(REPORT_CHECK, &point)?;
    let (id, mut child) = popup(browser, url)?;
    let result = child.until(REPORT_CHECK, OPEN_REPORT, url, PAGE_WAIT);
    let close = tab.try_call(
        "Target.closeTarget",
        Value::obj([("targetId", Value::str(id))]),
    );
    result?;
    close.map_err(|why| Failed::new(REPORT_CHECK, why))?;
    tab.holds(LINK_CHECK, LINK, &want)?;
    ok(REPORT_CHECK, WIDE);
    Ok(())
}

fn seed_closed(rig: &Rig) {
    for (slug, title) in [
        ("p5-closed-plain", "P5 plain closed"),
        ("p5-closed-pin", "P5 pinned closed"),
        ("p5-closed-wait", "P5 waiting closed"),
    ] {
        let memo = format!(
            "2026-11-28T10:00:00Z\ttui\ttopic-{slug}\ttitle: {title} | state: closed | close: P5 fixture\n"
        );
        ae::store::open(&rig.dir)
            .append_memo(memo.as_bytes())
            .unwrap_or_else(|error| panic!("publish #{slug}: {error}"));
    }
    let board = ae::desk::parse_input(b"DECIDE\nD71 | Await owner on #p5-closed-wait\n")
        .unwrap_or_else(|error| panic!("parse P5 closed topic wait: {error:?}"));
    ae::deskstore::set(
        &rig.dir,
        board,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .unwrap_or_else(|error| panic!("publish P5 closed topic wait: {error}"));
}

const FIND_ALL_CLOSED: &str = r"
const panel = document.querySelector('[data-panel=all]');
const slugs = [...(panel?.querySelectorAll('button.row .ln') || [])];
const row = slug => slugs.find(element => element.textContent.split(' ')[0] === '#' + slug);
const pinned = row('p5-closed-pin');
if (pinned) pinned.closest('button').dataset.p5PinFixture = '';
const saw = slugs.map(element => element.textContent);
return {ok: !!row('p5-closed-plain') && !!pinned && !!row('p5-closed-wait'), saw};
";

const CLOSED_SIDE: &str = r"
const side = document.querySelector('nav[aria-label=Topics]');
const row = slug => side?.querySelector('[data-role=side-row][data-slug=' + slug + ']');
const group = slug => row(slug)?.closest('[data-group]')?.dataset.group;
const fold = side?.querySelector('[data-group=rest] [aria-expanded]');
const saw = {plain: group('p5-closed-plain'), pinned: group('p5-closed-pin'),
  waited: group('p5-closed-wait'), label: fold?.textContent, expanded: fold?.getAttribute('aria-expanded')};
return {ok: !row('p5-closed-plain') && saw.pinned === 'pinned' && saw.waited === 'needs' &&
  saw.expanded === 'true' && saw.label.includes('Quiet, parked') && !saw.label.includes('closed'), saw};
";

fn closed_topics(tab: &mut Tab) -> Checked {
    tab.click_selector(CLOSED_CHECK, ALL)?;
    tab.until(CLOSED_CHECK, FIND_ALL_CLOSED, "", PAGE_WAIT)?;
    tab.click_selector(CLOSED_CHECK, "[data-p5-pin-fixture]")?;
    tab.until(
        CLOSED_CHECK,
        "const pin = document.querySelector(want); return {ok: !!pin, saw: pin?.outerHTML};",
        "[data-action=pin][aria-pressed=false]",
        PAGE_WAIT,
    )?;
    tab.click_selector(CLOSED_CHECK, "[data-action=pin]")?;
    tab.click_selector(CLOSED_CHECK, ALL)?;
    tab.click_selector(CLOSED_CHECK, FOLD)?;
    tab.until(CLOSED_CHECK, CLOSED_SIDE, "", PAGE_WAIT)?;
    tab.holds(CLOSED_CHECK, FIND_ALL_CLOSED, "")?;
    ok(CLOSED_CHECK, WIDE);
    Ok(())
}

pub(super) fn check_p5(tab: &mut Tab, browser: &Browser, out: Option<&Path>) -> Checked {
    let rig = smoke_rig();
    let report = worktree(&rig).join(REPORT);
    let label = format!("{}:12:3", report.display());
    let body = format!("P5 ü🙂 Owner report [{label}]. {WEB_URL} /open memo-key {HOSTILE}");
    say(&rig, &body);
    seed_closed(&rig);
    let listener = start_listener(&rig.scratch);
    tab.view(WIDE);
    tab.problems.clear();
    let loaded = tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str(listener.link()))]),
    );
    let result = (|| {
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new(LINK_CHECK, error));
        }
        let url = format!("http://{}/file{}", listener.addr(), report.display());
        report_opening(tab, browser, &label, &body, &url)?;
        if let Some(out) = out {
            let dir = out.join("p5-chat-file-link");
            std::fs::create_dir_all(&dir)
                .map_err(|error| Failed::new(LINK_CHECK, error.to_string()))?;
            tab.shot(Some(&dir), WIDE, false)
                .map_err(|why| Failed::new(LINK_CHECK, why))?;
        }
        closed_topics(tab)?;
        tab.flush();
        if !tab.problems.is_empty() {
            return Err(Failed::new(LINK_CHECK, tab.problems.join("; ")));
        }
        Ok(())
    })();
    tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str("about:blank"))]),
    );
    listener.shutdown();
    result
}
