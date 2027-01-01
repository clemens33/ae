//! T1 in the real browser, listener and fake orchestrator seat.

use ae::json::Value;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, SEND_WAIT, Tab, ok, smoke_rig, start_listener,
};

const ALL: &str = "button[data-role=side-all]";
const D61: &str = "form.decision-answer[data-item=D61]";
const QUESTION: &str = "Deploy <b data-t1-hostile>this</b>?";
const OPTION: &str = "<i data-t1-hostile>Hold</i>";
const CONVERSATION: &str = "0199c0de-3162-4890-abcd-ef0123456789";
const CELL: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const RECORD: &str = r"(() => {
  const send = window.fetch.bind(window);
  const proof = window.__t1 = {posts: [], nonces: 0, firstClick: 0, gate: null};
  proof.statuses = [];
  new MutationObserver(() => {
    const rows = [...document.querySelectorAll('form[data-item=D61] > [data-role=status]')];
    const state = rows.map(row => row.textContent.trim());
    if (state.length && JSON.stringify(state) !== JSON.stringify(proof.statuses.at(-1))) {
      proof.statuses.push(state);
    }
  }).observe(document.body, {childList: true, subtree: true, characterData: true});
  // The pause between two carries, not the page's other timers, runs at once while `fast` is set.
  const later = window.setTimeout.bind(window);
  window.setTimeout = (run, ms, ...rest) => later(run, proof.fast && ms === 1000 ? 0 : ms, ...rest);
  proof.hold = () => {
    proof.gate = new Promise(resolve => {
      proof.release = () => { proof.gate = null; resolve(); };
    });
  };
  addEventListener('click', event => {
    if (event.target.closest('form[data-item=D61] :is([data-action=recommend],[data-action=choose],input[data-choice])')) {
      if (!proof.firstClick) proof.firstClick = performance.now();
    }
  }, true);
  window.fetch = async (url, init) => {
    if (url === '/api/state') {
      const headers = new Headers(init?.headers);
      if (!proof.state) headers.delete('If-None-Match');
      const response = await send(url, {...init, headers});
      if (response.status === 200) proof.state = await response.clone().json();
      return response;
    }
    if (url === '/api/nonce') proof.nonces++;
    if (url !== '/api/send') return send(url, init);
    const post = {body: JSON.parse(init.body), elapsed: performance.now() - proof.firstClick};
    proof.posts.push(post);
    if (proof.script?.length) {
      const [status, body] = proof.script.shift();
      post.status = status;
      if (status === 0) throw new TypeError('Failed to fetch');
      return new Response(body, {status});
    }
    if (post.body.decide && proof.gate) await proof.gate;
    if (post.body.decide && proof.responses?.length) {
      return new Response(null, {status: proof.responses.shift()});
    }
    const response = await send(url, init);
    post.status = response.status;
    if (response.status === 409) post.error = (await response.clone().json()).error;
    if (response.status === 200) post.receipt = await response.clone().json();
    return response;
  };
})()";

fn script(tab: &mut Tab, check: &'static str, code: &str) -> Checked {
    tab.eval(code)
        .map(drop)
        .map_err(|why| Failed::new(check, why))
}

fn wait(tab: &mut Tab, check: &'static str, body: &str, want: &str) -> Checked {
    tab.until(check, body, want, PAGE_WAIT).map(drop)
}

fn aboard(rig: &Rig, first: &str) {
    let board = format!(
        "DECIDE\n\
         D61 | {QUESTION} 1) {first} 2) {OPTION} (recommend 2) #smoke | https://example.org/docs?a=1&b=2 | /tmp/a<b>\n\
         D62 | Wohin? 1) Hier 2) Dort (Empfehlung 1) #calm\n\
         D63 | Deploy canary? 1) Go 2) Hold (recommend 2) #smoke #reserved\n\
         D64 | Confirm the rollout target #reserved\n\
         D65 | Decide while quiet? 1) Go 2) Hold (recommend 2) #s2-m\n\
         D66 | Legacy prose #smoke\n\
         D67 | No topic legacy prose\n\
         D68 | Agree? 1) part2) #C 2) Ordinary #reserved_extra #calm\n\
         D69 | Missing option? 1) Go 3) Hold (recommend 3) #smoke\n"
    );
    let items = ae::desk::parse_input(board.as_bytes()).expect("T1 fixture decision grammar");
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .expect("publish T1 fixture board");
}

#[allow(
    clippy::disallowed_methods,
    reason = "read this isolated browser rig's own meta fixture"
)]
fn seed(rig: &Rig) {
    let meta = rig.dir.join("meta");
    let mut lines = std::fs::read_to_string(&meta).expect("browser fixture meta");
    let store = rig.scratch.join("claude-t1");
    lines.push_str(&format!(
        "\nharness_session.main={CONVERSATION}\nconfig_home.main={}\n",
        store.display(),
    ));
    std::fs::write(meta, lines).expect("publish browser fixture meta");
    let transcript = store.join("projects/t1");
    std::fs::create_dir_all(&transcript).expect("create transcript project");
    let messages = [
        "#smoke Smoke-only row",
        "#calm Calm-only row",
        "#smoke: #calm. #t1-moving Both-tabs row <b data-t1-hostile>",
        "Unknown-only row #does-not-exist",
        "Untagged row x#smoke #smoke_x",
    ];
    let log: String = messages
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let words = Value::str(*text).render();
            format!(
                concat!(
                    r#"{{"type":"user","timestamp":"2026-11-23T10:0{i}:00Z","message":{{"role":"user","content":"Fixture question {i}"}}}}"#,
                    "\n",
                    r#"{{"type":"assistant","timestamp":"2026-11-23T10:0{i}:01Z","message":{{"role":"assistant","content":[{{"type":"text","text":{words}}}]}}}}"#,
                ),
                i = i,
                words = words,
            ) + "\n"
        })
        .collect();
    std::fs::write(transcript.join(format!("{CONVERSATION}.jsonl")), log)
        .expect("publish browser fixture transcript");
    ae::store::open(&rig.dir)
        .append_memo(
            b"2026-11-23T08:00:00Z\ttui\ttopic-t1-unreadable\ttitle: Unreadable T1 topic\n\
              2026-11-23T08:01:00Z\ttui\ttopic-reserved\ttitle: Legacy reserved memo | state: quiet\n\
              2026-11-23T08:02:00Z\ttui\ttopic-t1-moving\ttitle: Moving T1 topic | state: moving\n",
        )
        .expect("publish browser fixture topics");
    aboard(rig, "Go");
}

fn state_check(tab: &mut Tab) -> Checked {
    const CHECK: &str = "t1-alle";
    wait(
        tab,
        CHECK,
        "const tabs = [...document.querySelectorAll('nav[aria-label=Topics] button:is([data-role=side-all],[data-role=side-row])')]; \
         const first = tabs.shift(); const panel = document.querySelector('[data-panel=all]'); \
         const slugs = tabs.map(t => t.dataset.slug).sort(); \
         const rows = [...(panel?.querySelectorAll('button.row .ln') || [])].map(e => e.textContent); \
         const decisions = panel?.querySelector('[data-section=decisions]'); \
         const all = panel?.textContent || ''; \
         const saw = {slugs, rows, selected: first?.getAttribute('aria-current'), all}; \
         return {ok: first?.dataset.role === 'side-all' && saw.selected === 'true' && \
         slugs.join(' ') === 'calm s2-m smoke t1-moving t1-unreadable' && \
         ['s2-z','s2-parked','s2-closed','t1-unreadable'].every(s => rows.some(x => x.split(' ')[0] === '#' + s)) && \
         !!panel.querySelector('.revisit .rv-walk') && !!panel.querySelector('.new-topic') && \
         !!decisions?.querySelector('[data-action=open-tab][data-slug=smoke]') && \
         ['D61','D62','D63','D64','D65','D66','D67','D68','D69'].every(id => all.includes(id)) && \
         !panel.querySelector('form[data-item=D61], form[data-item=D66]') && \
         !!panel.querySelector('[data-section=untagged] form[data-item=D67] [data-field=answer]'), saw};",
        "",
    )?;
    wait(
        tab,
        "t1-legacy-marker-routing",
        "const desk = __t1.state?.desk; const a = desk?.decide.find(d => d.item === 'D63'); \
         const b = desk?.decide.find(d => d.item === 'D64'); \
         const memo = desk?.groups.flatMap(g => g.rows).find(r => r.slug === 'reserved'); \
         const saw = {a, b, memo}; return {ok: a?.tags.join(',') === 'smoke' && b?.tags.length === 0 && \
         !Object.hasOwn(a, 'reserved') && !Object.hasOwn(b, 'reserved') && \
         memo?.state === 'quiet' && !memo.waits.some(w => w.kind === 'decide'), saw};",
        "",
    )?;
    wait(
        tab,
        "t1-legacy-marker-prose",
        "const form = document.querySelector('form[data-item=D64]'); const saw = form?.textContent; \
         const answer = form?.querySelector('input[data-field=answer]'); \
         return {ok: saw?.includes('Confirm the rollout target') && !/reserved/i.test(saw) && \
         !form.hasAttribute('data-reserved') && !!answer?.matches(':enabled'), saw};",
        "",
    )?;
    ok(CHECK, CELL);
    Ok(())
}

fn visible_rows(tab: &mut Tab, check: &'static str, expected: &str) -> Checked {
    wait(
        tab,
        check,
        "const rows = [...document.querySelectorAll('article.msg .bub')].map(el => el.textContent); \
         const names = ['Smoke-only row','Calm-only row','Both-tabs row','Unknown-only row','Untagged row']; \
         const saw = names.filter(name => rows.some(row => row.includes(name))).join(','); \
         return {ok: saw === want && !document.querySelector('[data-t1-hostile]'), saw: {saw, rows}};",
        expected,
    )
}

fn choose(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    let selector = if slug.is_empty() {
        ALL.to_owned()
    } else {
        format!("button[data-role=side-row][data-slug={slug}]")
    };
    tab.click_selector(check, &selector)?;
    wait(
        tab,
        check,
        "const active = document.querySelector('nav[aria-label=Topics] button[aria-current=true]'); \
         const saw = active?.dataset.slug || ''; \
         const panel = document.querySelector(want ? '[data-panel=topic]' : '[data-panel=all]'); \
         return {ok: !!active && saw === want && !!panel && (panel.dataset.slug || '') === want, saw};",
        slug,
    )
}

fn tabs_and_filter(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "t1-filter";
    visible_rows(
        tab,
        CHECK,
        "Smoke-only row,Calm-only row,Both-tabs row,Unknown-only row,Untagged row",
    )?;
    tab.click_selector(
        CHECK,
        "[data-section=decisions] [data-action=open-tab][data-slug=smoke]",
    )?;
    visible_rows(tab, CHECK, "Smoke-only row,Both-tabs row")?;
    tab.click(CHECK, "box")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str("draft survives tabs"))]),
    );
    choose(tab, CHECK, "calm")?;
    visible_rows(tab, CHECK, "Calm-only row,Both-tabs row")?;
    tab.holds(
        "tab-focus-kept",
        "const box = document.querySelector('.composer textarea'); \
         const saw = {value: box?.value, focused: document.activeElement === box}; \
         return {ok: saw.value === want && saw.focused, saw};",
        "",
    )?;
    choose(tab, CHECK, "smoke")?;
    tab.holds(CHECK, "const saw = document.querySelector('.composer textarea').value; return {ok:saw===want,saw};","draft survives tabs")?;
    choose(tab, CHECK, "calm")?;
    for (item, recommendation) in [("D62", "1"), ("D68", "")] {
        let selector = Value::str(format!("form[data-item={item}]")).render();
        wait(
            tab,
            "t1-choice-grammar",
            &format!(
                "const form = document.querySelector({selector}); \
                 const choices = [...(form?.querySelectorAll('button[data-action=choose][data-choice]') || [])]; \
                 const recommended = form?.querySelector('[data-recommended][data-choice], [data-recommended] [data-choice]'); \
                 const saw = {{n: choices.map(r => r.dataset.choice), rec: recommended?.dataset.choice || '', text: form?.textContent}}; \
                 return {{ok: saw.n.join(',') === '1,2' && saw.rec === want && \
                 (Boolean(want) || (saw.text.includes('part2) #C') && saw.text.includes('#reserved_extra'))), saw}};"
            ),
            recommendation,
        )?;
    }

    choose(tab, CHECK, "t1-moving")?;
    visible_rows(tab, CHECK, "Both-tabs row")?;
    ae::store::open(&rig.dir)
        .append_memo(b"2026-11-24T08:02:00Z\ttui\ttopic-t1-moving\tstate: quiet\n")
        .expect("quiet the selected automatic topic");
    wait(
        tab,
        CHECK,
        "const fold = document.querySelector('[data-group=rest]'); \
         const row = fold?.querySelector('button[data-role=side-row][aria-current=true]'); \
         const card = document.querySelector('[data-panel=topic]'); \
         const saw = {expanded: fold?.querySelector('[data-action=toggle-group]')?.getAttribute('aria-expanded'), \
         selected: row?.dataset.slug, card: card?.dataset.slug}; \
         return {ok: saw.expanded === 'false' && saw.selected === want && saw.card === want, saw};",
        "t1-moving",
    )?;
    visible_rows(tab, CHECK, "Both-tabs row")?;
    choose(tab, CHECK, "")?;
    tab.holds(
        CHECK,
        "const row = [...document.querySelectorAll('[data-panel=all] button.row')].find(row => \
         row.querySelector('.ln')?.textContent.split(' ')[0] === '#s2-parked'); \
         if (row) row.dataset.t1Parked = ''; return {ok: !!row, saw: row?.textContent};",
        "",
    )?;
    tab.click_selector(CHECK, "[data-t1-parked]")?;
    wait(
        tab,
        CHECK,
        "const saw = document.querySelector('button[data-role=side-row][data-slug=s2-parked]')?.getAttribute('aria-current'); \
         return {ok: saw === 'true', saw};",
        "",
    )?;
    choose(tab, CHECK, "")?;
    tab.holds(CHECK, "const saw = !!document.querySelector('button[data-role=side-row][data-slug=s2-parked]'); return {ok: !saw, saw};", "")?;
    visible_rows(
        tab,
        CHECK,
        "Smoke-only row,Calm-only row,Both-tabs row,Unknown-only row,Untagged row",
    )?;
    ok(CHECK, CELL);
    Ok(())
}

fn picked(tab: &mut Tab, check: &'static str, expected: &str) -> Checked {
    wait(
        tab,
        check,
        r"
const answers = __t1.posts.filter(post => post.body.decide);
const form = document.querySelector('form[data-item=D61]');
const status = form?.querySelectorAll(':scope > [data-role=status]') || [];
const first = answers[0], bind = __t1.state?.desk.decide.find(d => d.item === 'D61')?.bind;
const saw = {answers, status: [...status].map(node => node.textContent)};
return {ok: !!first && first.elapsed < 3000 && first.body.text === want &&
    first.body.decide.item === 'D61' && /^[0-9a-f]{64}$/.test(bind) &&
    first.body.decide.bind === bind && answers.every(p => p.body.nonce === first.body.nonce &&
        p.body.text === want && p.body.decide.bind === bind) &&
    !!form && !form.querySelector('[data-action=answer],[data-action=undo]') &&
    status.length === 1, saw};
",
        expected,
    )
}

fn sent(tab: &mut Tab, check: &'static str, expected: &str) -> Checked {
    tab.until(
        check,
        "const saw = __t1.posts; \
         return {ok: saw.some(p => p.body.text === want && p.receipt?.outcome === 'sent'), saw};",
        expected,
        SEND_WAIT,
    )
    .map(drop)
}

fn recommended(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "t1-recommended-flow";
    const PICK: &str = "t1-pick-recommended";
    script(tab, CHECK, "__t1.hold(); __t1.responses = [503, 202]")?;
    tab.click_selector(CHECK, &format!("{D61} [data-recommended]"))?;
    wait(
        tab,
        PICK,
        "const saw = __t1.posts; return {ok: saw.some(post => post.body.decide), saw};",
        "",
    )?;
    ok(PICK, CELL);
    picked(tab, CHECK, "D61 2")?;
    tab.holds(
        CHECK,
        "const form = document.querySelector('form[data-item=D61]'); \
         const actions = [...form.querySelectorAll('[data-action=choose]')]; \
         actions.forEach(button => button.click()); const saw = __t1.posts; \
         return {ok: actions.length === 2 && actions.every(b => b.matches(':disabled')) && \
         saw.length === 1 && __t1.nonces === 1, saw};",
        "",
    )?;

    // Discussion is a plain send independent of the outstanding answer.
    tab.click_selector(CHECK, &format!("{D61} [data-action=talk]"))?;
    tab.click_selector(CHECK, &format!("{D61} [data-field=talk]"))?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str("Please explain"))]),
    );
    super::web_p2_browser_spec::enter(tab, 0);
    sent(tab, CHECK, "#smoke D61: Please explain")?;
    tab.holds(
        CHECK,
        "const talk = __t1.posts.filter(p => !p.body.decide); \
         return {ok: __t1.nonces === 2 && talk.length >= 1 && talk.every(p => \
         p.body.text === want && p.body.nonce === talk[0].body.nonce), saw: talk};",
        "#smoke D61: Please explain",
    )?;
    assert_eq!(
        rig.enter_count(),
        1,
        "discussion reached the seat before the answer"
    );
    script(tab, CHECK, "__t1.release()")?;
    sent(tab, CHECK, "D61 2")?;
    wait(
        tab,
        "phonewords192-receipt",
        "const saw = __t1.statuses; return {ok: saw.some(row => row.some(s => s.includes(want))), saw};",
        &format!("D61: {OPTION}"),
    )?;
    tab.holds(
        CHECK,
        r"
const saw = __t1.statuses;
const options = __t1.posts.filter(post => post.body.decide).map(post => post.body);
return {ok: saw.every(row => row.length === 1) && saw.some(row => row[0] === 'busy, retrying') &&
  saw.some(row => row[0] === 'queued') && options.length >= 3 &&
  new Set(options.map(body => JSON.stringify(body))).size === 1, saw};
",
        "",
    )?;
    assert_eq!(
        rig.enter_count(),
        2,
        "one recommended answer and one discussion sent"
    );
    ok(CHECK, CELL);
    Ok(())
}

fn has_first_choice(tab: &mut Tab, check: &'static str, expected: &str) -> Checked {
    wait(
        tab,
        check,
        "const first = document.querySelector('form[data-item=D61] [data-choice=\"1\"]'); \
         const saw = first?.textContent?.trim(); return {ok: !!first && saw === want, saw};",
        expected,
    )
}

fn changed_choice(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "t1-choice-changed";
    aboard(rig, "Go soon");
    has_first_choice(tab, CHECK, "1) Go soon")?;
    script(
        tab,
        CHECK,
        "__t1.posts.length = 0; __t1.nonces = 0; __t1.firstClick = 0; __t1.hold()",
    )?;
    tab.click_selector(CHECK, &format!(r#"{D61} [data-choice="1"]"#))?;
    picked(tab, CHECK, "D61 1")?;
    aboard(rig, "Go later");
    has_first_choice(tab, CHECK, "1) Go later")?;
    script(tab, CHECK, "__t1.release()")?;
    wait(
        tab,
        CHECK,
        "const saw = __t1.posts; return {ok: saw.length === 1 && __t1.nonces === 1 && \
         saw[0].status === 409 && /decision changed/i.test(saw[0].error), saw};",
        "",
    )?;
    assert_eq!(rig.enter_count(), 2, "a stale choice added no seat input");
    aboard(rig, "Go");
    has_first_choice(tab, CHECK, "1) Go")?;
    ok(CHECK, CELL);
    Ok(())
}

fn decision(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "t1-choice-send";
    const LEGACY: &str = "t1-legacy-marker-answer";
    choose(tab, CHECK, "smoke")?;
    wait(
        tab,
        "t1-legacy-answer",
        "const forms = ['D66','D69'].map(id => document.querySelector('form[data-item=' + id + ']')); \
         const saw = forms.map(f => f?.textContent); \
         return {ok: forms.every(f => f?.querySelector('input[data-field=answer]') && \
         !f.querySelector('[data-choice]')), saw};",
        "",
    )?;
    let texts = Value::Arr(vec![Value::str(QUESTION), Value::str(OPTION)]).render();
    wait(
        tab,
        CHECK,
        &format!(
            "const form = document.querySelector('{D61}'); const saw = form?.textContent; \
             const options = [...(form?.querySelectorAll('button[data-action=choose][data-choice]') || [])]; \
             const [question, option] = {texts}; \
             return {{ok: saw?.includes(question) && saw.includes(option) && \
             options.map(r => r.dataset.choice).join(',') === '1,2' && \
             !form.querySelector('[data-t1-hostile], input[type=checkbox], input:checked, input[type=radio]') && \
             !!form.querySelector('[data-recommended][data-choice=\"2\"], [data-recommended] [data-choice=\"2\"]'), saw}};"
        ),
        "",
    )?;
    wait(
        tab,
        "phonewords192-decision-links",
        r"const form = document.querySelector('form[data-item=D61]');
         const urls = [...form.querySelectorAll('a')];
         const saw = {links: urls.map(a => a.href), text: form.innerText};
         return {ok: urls.length === 1 && urls[0].href === want &&
           urls[0].target === '_blank' && urls[0].relList.contains('noopener') &&
           urls[0].relList.contains('noreferrer') && saw.text.includes('/tmp/a<b>'), saw};",
        "https://example.org/docs?a=1&b=2",
    )?;
    recommended(tab, rig)?;
    changed_choice(tab, rig)?;

    script(
        tab,
        CHECK,
        "__t1.posts.length = 0; __t1.nonces = 0; __t1.firstClick = 0; __t1.hold()",
    )?;
    tab.click_selector(CHECK, &format!(r#"{D61} [data-choice="1"]"#))?;
    picked(tab, CHECK, "D61 1")?;
    choose(tab, CHECK, "calm")?;
    choose(tab, CHECK, "smoke")?;
    picked(tab, CHECK, "D61 1")?;
    script(tab, CHECK, "__t1.release()")?;
    sent(tab, CHECK, "D61 1")?;
    assert_eq!(
        rig.enter_count(),
        3,
        "discussion and both selected answers reached the seat"
    );
    let actual = rig.submitted();
    for words in ["#smoke D61: Please explain", "D61 2", "D61 1"] {
        let line = format!(" from human:chat: {words}\n");
        assert_eq!(actual.matches(&line).count(), 1, "carried {words:?}");
    }
    tab.holds(
        CHECK,
        "const form = document.querySelector('form[data-item=D61]'); \
         const notes = [...form.querySelectorAll(':scope > [data-role=status]')]; \
         const saw = notes.map(note => note.textContent); \
         return {ok: __t1.nonces === 1 && notes.length === 1 && /sent|answered/i.test(saw[0]), saw};",
        "",
    )?;
    wait(
        tab,
        LEGACY,
        "const form = document.querySelector('form[data-item=D63]'); const saw = form?.textContent; \
         const choices = [...(form?.querySelectorAll('button[data-choice]:enabled') || [])]; \
         return {ok: saw?.includes('Deploy canary?') && !/reserved/i.test(saw) && \
         !form.hasAttribute('data-reserved') && choices.map(b => b.dataset.choice).join(',') === '1,2', saw};",
        "",
    )?;
    tab.click_selector(LEGACY, r#"form[data-item=D63] button[data-choice="1"]"#)?;
    sent(tab, LEGACY, "D63 1")?;
    assert_eq!(
        rig.enter_count(),
        4,
        "the legacy decision added one owner turn"
    );
    assert_eq!(
        rig.submitted().matches(" from human:chat: D63 1\n").count(),
        1,
        "the selected option reaches the seat as owner words"
    );
    ok(LEGACY, CELL);
    choose(tab, CHECK, "")?;
    wait(
        tab,
        "phonewords192-chat",
        "const saw = [...document.querySelectorAll('article.msg .bub')].map(e => e.textContent); \
         return {ok: saw.includes(want), saw};",
        "D63: Go",
    )?;
    script(tab, CHECK, "window.__aeStale = 1")?;
    tab.call("Page.reload", Value::Obj(Vec::new()));
    wait(tab, CHECK, READY, "")?;
    choose(tab, CHECK, "smoke")?;
    wait(
        tab,
        "weblines162-reloaded-choice",
        "const form = document.querySelector('[data-item=D63]'); const saw = form?.innerText; \
         return {ok: saw?.includes('Answered: 1) Go') && !form.querySelector('button[data-choice]'), saw};",
        "",
    )?;
    ok(CHECK, CELL);
    Ok(())
}

fn send_drafts(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "t1-draft-prefix";
    choose(tab, CHECK, "smoke")?;
    script(tab, CHECK, RECORD)?;
    for (at, (text, expected)) in [
        ("close the loop", "#smoke: close the loop"),
        ("keep the note", "keep the note"),
        ("keep the context", "#smoke: keep the context"),
        ("ask Anna to review", "#smoke: ask Anna to review"),
        ("new idea", "#smoke: new idea"),
        ("D61: 2", "#smoke: D61: 2"),
        ("D61 2?", "#smoke: D61 2?"),
        ("D61 3", "#smoke: D61 3"),
        ("D62 1", "#smoke: D62 1"),
        ("D61 2", "D61 2"),
    ]
    .into_iter()
    .enumerate()
    {
        let chip = "[data-role=tag-chip][data-slug=smoke]";
        wait(
            tab,
            CHECK,
            "const chip = document.querySelector(want); const saw = chip?.textContent; \
             return {ok: saw?.includes('#smoke') && !!chip.querySelector('[data-action=untag]'), saw};",
            chip,
        )?;
        if at == 1 {
            tab.click_selector(CHECK, &format!("{chip} [data-action=untag]"))?;
            tab.holds(
                CHECK,
                "const saw = {chip: !!document.querySelector(want), \
                 active: document.querySelector('nav[aria-label=Topics] button[aria-current=true]')?.dataset.slug}; \
                 return {ok: !saw.chip && saw.active === 'smoke', saw};",
                chip,
            )?;
        }
        tab.click(CHECK, "box")?;
        tab.call("Input.insertText", Value::obj([("text", Value::str(text))]));
        tab.click(CHECK, "send")?;
        tab.until(
            CHECK,
            "const saw = document.querySelector('.composer .receipt.k-sent')?.textContent; \
             const box = document.querySelector('.composer textarea'); \
             return {ok: !!saw && box?.value === '', saw};",
            "",
            SEND_WAIT,
        )?;
        tab.holds(
            CHECK,
            "const saw = __t1.posts.at(-1)?.body; \
             const bound = saw?.decide?.item === 'D61' && Boolean(saw.decide.bind); \
             return {ok: saw?.text === want && (want === 'D61 2' ? bound : !Object.hasOwn(saw, 'decide')), saw};",
            expected,
        )?;
        assert_eq!(rig.enter_count(), at + 1, "one more send reaches the seat");
        let line = format!(" from human:chat: {expected}\n");
        assert_eq!(
            rig.submitted().matches(&line).count(),
            1,
            "carried {expected:?}"
        );
    }
    let opening = rig
        .events()
        .lines()
        .map(|line| ae::events::Event::parse_line(line).expect("valid journal event"))
        .rfind(|event| event.action == "ask")
        .expect("one owner ask for the last composer submission");
    let id = opening.reference.expect("the ask has a request id");
    let (code, proof, err) = rig.run_said(ae::cli::REQUESTS, &["--verify", &id], &[]);
    assert_eq!(code, Some(0), "{proof} {err}");
    assert!(
        proof.starts_with("owner ingress\norigin: web:local\n"),
        "{proof}"
    );
    assert_eq!(
        proof.split_once("\ntext:\n").map(|(_, words)| words),
        Some("D61 2\n")
    );
    stale_composer_selection(tab, rig)?;
    unsent_composer(tab, rig)?;
    ok(CHECK, CELL);
    Ok(())
}

fn stale_composer_selection(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "t1-stale-composer-selection";
    aboard(rig, "Go again");
    has_first_choice(tab, CHECK, "1) Go again")?;
    let before = rig.enter_count();
    script(tab, CHECK, "__t1.posts.length = 0; __t1.hold()")?;
    tab.click(CHECK, "box")?;
    tab.call(
        "Input.insertText",
        Value::obj([("text", Value::str("D61 1"))]),
    );
    tab.click(CHECK, "send")?;
    wait(
        tab,
        CHECK,
        "const saw = __t1.posts[0]; \
         return {ok: saw?.body.text === want && saw.body.decide?.item === 'D61', saw};",
        "D61 1",
    )?;
    aboard(rig, "Go after review");
    has_first_choice(tab, CHECK, "1) Go after review")?;
    script(tab, CHECK, "__t1.release()")?;
    wait(
        tab,
        CHECK,
        "const post = __t1.posts[0]; const box = document.querySelector('.composer textarea'); \
         const saw = {status: post?.status, text: box?.value, editable: box?.matches(':enabled:not([readonly])')}; \
         return {ok: saw.status === 409 && saw.text === want && saw.editable, saw};",
        "D61 1",
    )?;
    assert_eq!(
        rig.enter_count(),
        before,
        "the stale choice added no seat input"
    );
    Ok(())
}

/// The composer after a carry ended: its status line, its send button's label
/// and its frozen draft, with `posts` posted in all under one draft id.
fn composer_end(posts: usize, button: &str, note: &str) -> String {
    let (button, note) = (Value::str(button).render(), Value::str(note).render());
    format!(
        "const note = document.querySelector('.composer .receipt'); \
         const box = document.querySelector('.composer textarea'); \
         const send = document.querySelector('.composer .send'); \
         const saw = {{note: note?.textContent.trim().replace(/\\s+/g, ' '), \
         button: send?.textContent.trim(), frozen: box?.matches('[readonly]'), \
         posts: __t1.posts.length, nonces: new Set(__t1.posts.map(p => p.body.nonce)).size, \
         one: new Set(__t1.posts.map(p => JSON.stringify(p.body))).size}}; \
         return {{ok: saw.posts === {posts} && saw.nonces === 1 && saw.one === 1 && saw.frozen && \
         saw.button === {button} && saw.note === {note}, saw}};"
    )
}

/// The posts of one draft after its last press: `posts` in all, every one with
/// the exact body of the first (its text, draft id and route), the last one
/// answered 200.
fn one_body(posts: usize, text: &str) -> String {
    let text = Value::str(text).render();
    format!(
        "const all = __t1.posts; const first = JSON.stringify(all[0]?.body); \
         const saw = {{posts: all.length, same: all.every(p => JSON.stringify(p.body) === first), \
         text: all[0]?.body.text, last: all.at(-1)?.status}}; \
         return {{ok: saw.posts === {posts} && saw.same && saw.last === 200 && \
         typeof saw.text === 'string' && saw.text.includes({text}), saw}};"
    )
}

/// The post log emptied and the page's pause between carries at once.
const FRESH: &str = "__t1.posts.length = 0; __t1.fast = true";

/// The scripted answers of one composer carry: `lead`, then 120 refusals that
/// say why.
fn refusals(lead: &str) -> String {
    let body = Value::obj([
        ("error", Value::str("busy, retry")),
        ("why", Value::str("ae web is overloaded")),
    ]);
    let refusal = format!("[503, {}]", Value::str(body.render()).render());
    let all = std::iter::repeat_n(refusal, 120)
        .collect::<Vec<_>>()
        .join(",");
    format!("__t1.script = [{lead}{all}]")
}

/// The scripted receipt that ends a carry: the listener took the draft and sent it.
const SENT: &str = r#"__t1.script = [[200, "{\"outcome\":\"sent\",\"words\":\"\",\"id\":\"ae-20261214T000000Z-00000001\"}"]]"#;

/// A carry that only ever heard 503 never reached the queue: the composer says
/// nothing was typed and offers Send again, and that press posts the same
/// draft id and body once more. A carry that was accepted at some point, or
/// whose answer was lost or unreadable, keeps Check again. Every answer is
/// scripted, so the seat is never typed to; the listener's own refusals and
/// receipts are pinned in the integration specs.
fn unsent_composer(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "t1-unsent-composer";
    let before = rig.enter_count();
    let typed = |tab: &mut Tab, text: &str| {
        tab.click(CHECK, "box")?;
        tab.call("Input.insertText", Value::obj([("text", Value::str(text))]));
        tab.click(CHECK, "send")
    };
    let delivered = "const saw = document.querySelector('.composer .receipt.k-sent')?.textContent; \
                     const box = document.querySelector('.composer textarea'); \
                     return {ok: !!saw && box?.value === '', saw: [saw, box?.value]};";
    let again = "Check again";
    let may_land = "no receipt yet: it may still land; Check again asks once more";

    // Nothing accepted: 120 refusals, then the words the owner needs.
    script(tab, CHECK, FRESH)?;
    script(tab, CHECK, &refusals(""))?;
    typed(tab, "not sent while busy")?;
    tab.until(
        CHECK,
        &composer_end(
            120,
            "Send again",
            "not sent: ae web is overloaded; nothing was typed; Send again sends it now",
        ),
        "",
        SEND_WAIT,
    )?;
    // The press posts the same draft id and body once more.
    script(tab, CHECK, SENT)?;
    tab.click(CHECK, "send")?;
    tab.until(CHECK, delivered, "", SEND_WAIT)?;
    tab.until(CHECK, &one_body(121, "not sent while busy"), "", SEND_WAIT)?;

    // Accepted once, then refused: it may have landed, so Check again stays.
    let queued = r#"[202, "{\"state\":\"queued\",\"id\":\"ae-20261214T000000Z-00000000\",\"words\":\"queued (0 ahead, waiting: busy)\"}"],"#;
    script(tab, CHECK, FRESH)?;
    script(tab, CHECK, &refusals(queued))?;
    typed(tab, "accepted then refused")?;
    tab.until(CHECK, &composer_end(121, again, may_land), "", SEND_WAIT)?;
    script(tab, CHECK, SENT)?;
    tab.click(CHECK, "send")?;
    tab.until(CHECK, delivered, "", SEND_WAIT)?;
    tab.until(
        CHECK,
        &one_body(122, "accepted then refused"),
        "",
        SEND_WAIT,
    )?;

    // An answer lost to the network may have been accepted: a later run of
    // refusals for the same draft id cannot say it was never sent.
    script(tab, CHECK, FRESH)?;
    script(tab, CHECK, "__t1.script = [[0]]")?;
    typed(tab, "lost, then refused")?;
    tab.until(
        CHECK,
        "const saw = document.querySelector('.composer .receipt.k-error')?.textContent; \
         return {ok: /not reachable/.test(saw), saw};",
        "",
        SEND_WAIT,
    )?;
    script(tab, CHECK, &refusals(""))?;
    tab.click(CHECK, "send")?;
    tab.until(CHECK, &composer_end(121, again, may_land), "", SEND_WAIT)?;
    script(tab, CHECK, SENT)?;
    tab.click(CHECK, "send")?;
    tab.until(CHECK, delivered, "", SEND_WAIT)?;
    tab.until(CHECK, &one_body(122, "lost, then refused"), "", SEND_WAIT)?;

    // A 200 that is no receipt (null, or an outcome without words) is an answer
    // nobody can settle the draft with: it was reached, so it stays open under
    // its draft id, and refusals after it still end with Check again.
    script(tab, CHECK, FRESH)?;
    script(tab, CHECK, r#"__t1.script = [[200, "null"]]"#)?;
    typed(tab, "null receipt, then refused")?;
    let unreadable = |posts: usize| {
        format!(
            "const saw = document.querySelector('.composer .receipt.k-error')?.textContent; \
             const send = document.querySelector('.composer .send')?.textContent.trim(); \
             return {{ok: __t1.posts.length === {posts} && /may still land/.test(saw) && \
             send === 'Check again', saw: [saw, send, __t1.posts.length]}};"
        )
    };
    tab.until(CHECK, &unreadable(1), "", SEND_WAIT)?;
    script(
        tab,
        CHECK,
        r#"__t1.script = [[200, "{\"outcome\":\"refused\"}"]]"#,
    )?;
    tab.click(CHECK, "send")?;
    tab.until(CHECK, &unreadable(2), "", SEND_WAIT)?;
    script(tab, CHECK, &refusals(""))?;
    tab.click(CHECK, "send")?;
    tab.until(CHECK, &composer_end(122, again, may_land), "", SEND_WAIT)?;
    script(tab, CHECK, SENT)?;
    tab.click(CHECK, "send")?;
    tab.until(CHECK, delivered, "", SEND_WAIT)?;
    tab.until(
        CHECK,
        &one_body(123, "null receipt, then refused"),
        "",
        SEND_WAIT,
    )?;
    assert_eq!(rig.enter_count(), before, "scripted answers typed nothing");
    Ok(())
}

fn append_history(rig: &Rig, turns: impl IntoIterator<Item = (i64, String)>) {
    let mut log = String::new();
    for (offset, words) in turns {
        log.push_str(&ae::tracked::chat_line_for(
            ae::time::Timestamp::from_epoch(1_800_000_000 + offset),
            "tui",
            "main",
            "",
            &words,
        ));
    }
    ae::store::open(&rig.dir)
        .append_event(&log)
        .expect("publish historical chat turns");
}

fn seed_history(rig: &Rig) {
    append_history(
        rig,
        [
            (0, "#calm wt-calm-old".to_owned()),
            (1, "#smoke wt-smoke-0".to_owned()),
        ],
    );
}

fn history_rows(tab: &mut Tab, check: &'static str, slug: &str) -> Checked {
    wait(
        tab,
        check,
        r"
        const selected = document.querySelector('nav[aria-label=Topics] button[aria-current=true]');
        const stream = document.querySelector('.stream');
        const rows = [...(stream?.querySelectorAll('article.msg') || [])].map(row =>
          row.querySelector('.bub')?.textContent.match(/\bwt-(?:calm-old|shared|(?:smoke|recent)-\d+)\b/)?.[0] ?? null);
        const notices = [...(stream?.querySelectorAll('p, [role=status]') || [])]
          .filter(p => !p.closest('article') && p.getClientRects().length)
          .map(p => p.textContent)
          .filter(words => /\b(?:older|earlier)\b/i.test(words) && /\b(?:turns|messages)\b/i.test(words));
        const sequences = {
          '': Array.from({length: 500}, (_, i) => 'wt-recent-' + i),
          smoke: [...Array.from({length: 499}, (_, i) => 'wt-smoke-' + (i + 4)), 'wt-shared'],
          calm: ['wt-calm-old', 'wt-shared', 'wt-recent-499'],
        };
        const gap = want === '' || (want === 'smoke' ? notices.some(text => /\b4\b/.test(text)) : !notices.length);
        const active = selected ? selected.dataset.slug || '' : null;
        const exact = rows.length === sequences[want].length && rows.every((id, i) => id === sequences[want][i]);
        const saw = {active, count: rows.length, first: rows[0], last: rows.at(-1), notices};
        return {ok: active === want && Boolean(stream?.getClientRects().length) && exact && gap, saw};
        ",
        slug,
    )
}

fn older_topic_turns(tab: &mut Tab, rig: &Rig) -> Checked {
    wait(
        tab,
        "t1-history-fixture",
        r"
        const calm = document.querySelector('.stream article[data-tags=calm]');
        const smoke = document.querySelector('.stream article[data-tags=smoke]');
        const saw = [calm?.textContent, smoke?.textContent];
        return {ok: saw[0]?.includes('wt-calm-old') && saw[1]?.includes('wt-smoke-0'), saw};
        ",
        "",
    )?;
    append_history(
        rig,
        (1..=502)
            .map(|i| (i + 1, format!("#smoke wt-smoke-{i}")))
            .chain(std::iter::once((504, "#smoke #calm wt-shared".to_owned())))
            .chain((0..500).map(|i| {
                let tag = if i == 499 { "#calm " } else { "" };
                (505 + i, format!("{tag}wt-recent-{i}"))
            })),
    );

    history_rows(tab, "t1-history-all-before", "")?;
    choose(tab, "t1-history-side-row", "smoke")?;
    history_rows(tab, "t1-history-older-turns", "smoke")?;
    choose(tab, "t1-history-reopen-all", "")?;
    tab.holds(
        "t1-history-find-overview-row",
        r"
        const row = [...document.querySelectorAll('[data-panel=all] button.row')]
          .find(button => button.querySelector('.ln')?.textContent.split(' ')[0] === '#calm');
        if (row) row.dataset.t1HistoryCalm = '';
        return {ok: Boolean(row), saw: row?.textContent};
        ",
        "",
    )?;
    tab.click_selector("t1-history-overview-row", "[data-t1-history-calm]")?;
    history_rows(tab, "t1-history-two-topics", "calm")?;

    let phone = Cell {
        width: 360,
        height: 740,
        ..CELL
    };
    tab.view(phone);
    for slug in ["smoke", "calm", ""] {
        const CHECK: &str = "t1-history-narrow-topics";
        tab.click_selector(CHECK, "button[data-role=view-topics]")?;
        wait(
            tab,
            CHECK,
            "const saw = document.querySelector('.app')?.className; return {ok: saw === 'app view-topics', saw};",
            "",
        )?;
        choose(tab, CHECK, slug)?;
        history_rows(tab, CHECK, slug)?;
    }
    ok("t1-history", phone);
    Ok(())
}

fn run(
    tab: &mut Tab,
    fixture: impl FnOnce(&Rig),
    census: &'static str,
    check: impl FnOnce(&mut Tab, &Rig) -> Checked,
) -> Checked {
    let rig = smoke_rig();
    fixture(&rig);
    let listener = start_listener(&rig.scratch);
    tab.view(CELL);
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str(listener.link()))]),
    );
    let result = if let Some(error) = loaded.get_str("errorText") {
        Err(Failed::new(
            "t1-start",
            format!("could not load T1 page: {error}"),
        ))
    } else {
        (|| {
            wait(tab, "t1-ready", READY, "")?;
            check(tab, &rig)
        })()
    };
    let result = super::stage_end(tab, census, listener.addr(), result);
    listener.shutdown();
    result
}

pub(super) fn check_t1(tab: &mut Tab) -> Checked {
    run(tab, seed, "t1-census", |tab, rig| {
        script(tab, "t1-observe", RECORD)?;
        state_check(tab)?;
        tabs_and_filter(tab, rig)?;
        decision(tab, rig)
    })?;
    run(
        tab,
        |rig| aboard(rig, "Go"),
        "t1-drafts-census",
        send_drafts,
    )?;
    run(tab, seed_history, "t1-history-census", older_topic_turns)
}
