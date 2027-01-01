//! One live page, a clock tick without a board write, and the same origin across reloads.

use ae::time::Timestamp;

use super::web_rs_browser_spec::{ALL, CELL, READY, TOPIC, add_unread, ready, seed};
use super::{Cell, Checked, Failed, Tab, Value, smoke_rig, start_listener};

const CHECK: &str = "phonewait201";
const BADGE: &str = "[data-slug=rs-moving] [data-role=unread]";
const DECIDE: &str = "[data-role=side-row][data-slug=rs-decide]";

fn reload(tab: &mut Tab) -> Checked {
    tab.eval("window.__aeStale = 1")
        .map_err(|why| Failed::new(CHECK, why))?;
    drop(tab.call("Page.reload", Value::Obj(Vec::new())));
    ready(
        tab,
        &format!("if (window.__aeStale) return {{ok:false}}; {READY}"),
        "",
    )
}

fn marks(tab: &mut Tab, transcript: &std::path::Path) -> Checked {
    let absent = "return {ok: !document.querySelector(want), saw: want};";
    let present =
        "const saw = document.querySelector(want)?.textContent; return {ok:saw === '1', saw};";
    tab.holds(CHECK, absent, BADGE)?;
    add_unread(transcript);
    ready(tab, present, BADGE)?;
    reload(tab)?;
    tab.holds("phonewait201-reload", present, BADGE)?;
    tab.holds(
        CHECK,
        r"
      const safe = v => Number.isSafeInteger(v) || (v && typeof v === 'object' &&
        Object.entries(v).every(([k,n])=>/^[a-z0-9-]+$/.test(k) && safe(n)));
      const entries=Object.entries(localStorage);
      return {ok: entries.length>0 && entries.every(([k,v])=>/^[a-z0-9-]+$/.test(k) && safe(JSON.parse(v))),
        saw: entries.length};",
        "",
    )?;
    tab.click_selector(CHECK, TOPIC)?;
    ready(tab, absent, BADGE)?;
    tab.click_selector(CHECK, ALL)?;
    reload(tab)?;
    tab.holds("phonewait201-read", absent, BADGE)?;
    for script in [
        "for (const k of Object.keys(localStorage)) localStorage.setItem(k, '{broken')",
        "Object.defineProperty(window,'localStorage',{get(){throw new DOMException('Denied','SecurityError')}})",
    ] {
        let installed = tab.call(
            "Page.addScriptToEvaluateOnNewDocument",
            Value::obj([("source", Value::str(script))]),
        );
        let id = installed
            .get_str("identifier")
            .ok_or_else(|| Failed::new(CHECK, "install storage refusal"))?;
        let result = reload(tab).and_then(|()| tab.holds(CHECK, absent, BADGE));
        drop(tab.call(
            "Page.removeScriptToEvaluateOnNewDocument",
            Value::obj([("identifier", Value::str(id))]),
        ));
        result?;
    }
    Ok(())
}

fn ages(tab: &mut Tab) -> Checked {
    tab.holds("phonewait201-ages", r"
      const age = s => document.querySelector(s+' [data-role=waits]')?.textContent.trim();
      const items = [...document.querySelectorAll('.allp [data-item]')].map(e=>e.dataset.item);
      const saw = [age('.allp [data-item=D91]'), age('.allp [data-item=D92]'),
        age('.allp [data-item=D93]'), age(want), items];
      const button = document.querySelector('.allp [data-item=D92] .link');
      window.tap201 = [button, button.getBoundingClientRect().top];
      const start = Date.now();
      Date.now = () => start + 60000;
      return {ok: saw.slice(0,4).join('|') === 'waits 2 days|waits 12 min|waits 1 h|waits 1 h' &&
        items.join() === 'D91,D92,D93' && document.querySelector(want+' [data-role=decisions]')?.textContent.trim() === '2 decisions', saw};",
        DECIDE)?;
    ready(
        tab,
        r"
      const [node,y] = window.tap201;
      const saw = document.querySelector('.allp [data-item=D92] [data-role=waits]')?.textContent.trim();
      return {ok:saw === 'waits 13 min' && node.isConnected && node.getBoundingClientRect().top === y,saw};",
        "",
    )?;
    tab.click_selector(CHECK, DECIDE)?;
    ready(
        tab,
        r"
      const saw = [...document.querySelectorAll('[data-panel=topic] [data-role=waits]')].map(e=>e.textContent.trim());
      return {ok:saw.includes('waits 1 h') && saw.includes('waits 13 min'),saw};",
        "",
    )?;
    tab.click_selector(CHECK, ALL)
}

fn phone(tab: &mut Tab) -> Checked {
    tab.click_selector(CHECK, TOPIC)?;
    tab.view(Cell {
        width: 390,
        height: 844,
        dark: true,
    });
    tab.click_selector(CHECK, "[data-role=view-chat]")?;
    tab.eval(r"
      document.querySelector('.composer textarea').focus();
      const original=window.fetch.bind(window);
      window.fetch=(url,options)=>url==='/api/lines'
        ? Promise.resolve(new Response(JSON.stringify({lines:[{line:'one',at:Math.floor(Date.now()/1000),state:'kept',
          text:'x'.repeat(320),words:'queued, never sent'}]}))) : original(url,options);
      document.dispatchEvent(new Event('visibilitychange'));").map_err(|why| Failed::new(CHECK,why))?;
    drop(tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str("draft"))]),
    ));
    ready(
        tab,
        "return {ok:!!document.querySelector('[data-role=kept-line]') && !!document.querySelector('[data-action=untag]')};",
        "",
    )?;
    tab.holds("phonewait201-targets",r"
      const targets = ['.composer .send','.composer .attach','[data-action=untag]'].map(s=>document.querySelector(s));
      const rects = targets.map(e=>e.getBoundingClientRect());
      const saw = rects.map(r=>[r.x,r.y,r.width,r.height]);
      return {ok:rects.every((r,i)=>r.width>=44 && r.height>=44 && r.left>=0 && r.right<=390 &&
        [[2,2],[r.width-2,r.height-2],[1,r.height/2],[r.width/2,1]].every(([x,y])=>
          targets[i].contains(document.elementFromPoint(r.left+x,r.top+y))) &&
        rects.slice(i+1).every(b=>b.left>=r.right || b.right<=r.left || b.top>=r.bottom || b.bottom<=r.top)),saw};","")?;
    tab.holds(
        "phonewait201-wrap",
        r"
      const line=document.querySelector('[data-role=kept-line] span:nth-child(2)');
      const range=document.createRange(); range.selectNodeContents(line);
      const boxes=[...range.getClientRects()];
      const saw=[document.documentElement.scrollWidth,boxes.length];
      return {ok:line.textContent==='x'.repeat(320) && saw[0]<=390 && boxes.length>1 &&
        boxes.every(b=>b.left>=0 && b.right<=390),saw};",
        "",
    )
}

pub(super) fn check_phonewait(tab: &mut Tab) -> Checked {
    let rig = smoke_rig();
    let now = Timestamp::now().epoch();
    let transcript = seed(&rig, now - 2 * 86_400 - 600);
    // Reopen D92 so sorting oldest first would move D93 ahead of it.
    let remaining = ae::desk::parse_input(
        b"DECIDE\nD91 | What is our meeting time? 1) Morning 2) Evening (recommend 2)\n\
          D93 | Also translate? #rs-decide\n",
    )
    .unwrap_or_else(|error| panic!("parse interim board: {error}"));
    ae::deskstore::set(
        &rig.dir,
        remaining,
        Timestamp::from_epoch(now - 3600),
        "tui",
    )
    .unwrap_or_else(|error| panic!("publish interim board: {error}"));
    let items = ae::desk::parse_input(
        b"DECIDE\nD91 | What is our meeting time? 1) Morning 2) Evening (recommend 2)\n\
          D92 | Publish now? #rs-decide\nD93 | Also translate? #rs-decide\n",
    )
    .unwrap_or_else(|error| panic!("parse phone board: {error}"));
    ae::deskstore::set(
        &rig.dir,
        items,
        Timestamp::from_epoch(now - 12 * 60 - 15),
        "tui",
    )
    .unwrap_or_else(|error| panic!("publish phone board: {error}"));
    let listener = start_listener(&rig.scratch);
    let installed = tab.call("Page.addScriptToEvaluateOnNewDocument",
        Value::obj([("source",Value::str("const interval = window.setInterval.bind(window); window.setInterval=(cb,ms,...a)=>interval(cb,ms>=10000 && ms<=60000 ? 500 : ms,...a);"))]));
    let result = (|| {
        tab.view(CELL);
        tab.eval("window.__aeStale = 1")
            .map_err(|why| Failed::new(CHECK, why))?;
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new(CHECK, error));
        }
        ready(
            tab,
            &format!("if (window.__aeStale) return {{ok:false}}; {READY}"),
            "",
        )?;
        ages(tab)?;
        marks(tab, &transcript)?;
        phone(tab)
    })();
    if let Some(id) = installed.get_str("identifier") {
        drop(tab.call(
            "Page.removeScriptToEvaluateOnNewDocument",
            Value::obj([("identifier", Value::str(id))]),
        ));
    }
    let result = super::stage_end(tab, "phonewait-census", listener.addr(), result);
    listener.shutdown();
    result
}
