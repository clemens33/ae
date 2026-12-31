//! S3a browser acceptance. One live listener and fake seat deliver both lines.

use ae::json::Value;

use super::{
    Cell, Checked, Failed, PAGE_WAIT, READY, Rig, SEND_WAIT, Tab, ok, smoke_rig, start_listener,
};

const DESK: &str = r#"[data-panel=topic][data-slug=smoke] .decision-answer[data-item="D67"]"#;
const CARD: &str = r#"[data-panel=topic][data-slug=calm] .decision-answer[data-item="D67"]"#;
const TOPIC: &str = "[data-panel=all] .new-topic";
const QUESTION: &str = "Choose <img src=x onerror=alert(1)> #smoke #calm";
const REPLACEMENT: &str = "Replacement question #smoke #calm";
const TITLE: &str = "Übergabe | #note";
const SLUG: &str = "uebergabe-note";
const TOPIC_LINE: &str = "#uebergabe-note new Übergabe | #note";
const CASE: &str = "s3a-compose";
const PARITY: &str = "s3a-parser-parity";
const INSTALL: &str = include_str!("web_compose_browser_fixture.js");

fn script(tab: &mut Tab, check: &'static str, code: &str) -> Checked {
    tab.eval(code)
        .map(drop)
        .map_err(|why| Failed::new(check, why))
}

fn wait(tab: &mut Tab, check: &'static str, body: &str, want: &str) -> Checked {
    tab.until(check, body, want, PAGE_WAIT).map(drop)
}

fn edit(tab: &mut Tab, which: &str, field: &str, value: &str) -> Checked {
    at_panel(tab, CASE, which)?;
    let value = Value::str(value).render();
    script(
        tab,
        CASE,
        &format!("__s3.set('{which}', '{field}', {value})"),
    )
}

fn click(tab: &mut Tab, check: &'static str, root: &str, action: &str) -> Checked {
    let which = match root {
        DESK => "desk",
        CARD => "card",
        TOPIC => "topic",
        _ => unreachable!("unexpected form selector"),
    };
    at_panel(tab, check, which)?;
    tab.click_selector(check, &format!(r#"{root} button[data-action="{action}"]"#))
}

fn at_panel(tab: &mut Tab, check: &'static str, which: &str) -> Checked {
    let (select, panel) = match which {
        "desk" => (
            "button[data-role=side-row][data-slug=smoke]",
            "[data-panel=topic][data-slug=smoke]",
        ),
        "card" => (
            "button[data-role=side-row][data-slug=calm]",
            "[data-panel=topic][data-slug=calm]",
        ),
        "topic" => ("button[data-role=side-all]", "[data-panel=all]"),
        _ => unreachable!("unknown form location"),
    };
    let topics_visible = tab
        .eval(
            "(document.querySelector('[data-role=view-topics]')?.getClientRects().length ?? 0) > 0",
        )
        .map_err(|why| Failed::new(check, why))?;
    if topics_visible == Value::Bool(true) {
        tab.click_selector(check, "[data-role=view-topics]")?;
    }
    tab.click_selector(check, select)?;
    wait(
        tab,
        check,
        "const panel = document.querySelector(want); return {ok: !!panel, saw: panel?.dataset};",
        panel,
    )
}

fn publish_board(rig: &Rig, question: &str) {
    let input = format!("DECIDE\nD67 | {question}\n");
    let items = ae::desk::parse_input(input.as_bytes()).expect("S3a browser fixture board");
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .expect("publish S3a browser fixture board");
}

fn measure(tab: &mut Tab, root: &str, action: &str, field: &str) -> Checked {
    let args = format!(
        "{}, {}, {}",
        Value::str(root).render(),
        Value::str(action).render(),
        Value::str(field).render()
    );
    tab.holds(
        "s3a-phone-controls",
        &format!(
            "const [scope, action, field] = [{args}]; const root = document.querySelector(scope); \
             const b = root?.querySelector('button[data-action=' + action + ']'); \
             const f = root?.querySelector('input[data-field=' + field + ']'); \
             const r = b?.getBoundingClientRect(), i = f?.getBoundingClientRect(); \
             const fs = f ? parseFloat(getComputedStyle(f).fontSize) : 0; \
             const wide = document.documentElement.scrollWidth; \
             const saw = {{button: r?.toJSON(), input: i?.toJSON(), fs, wide, innerWidth}}; \
             return {{ok: !!r && !!i && r.width >= 44 && r.height >= 44 && \
             i.width >= 44 && i.height >= 44 && fs >= 16 && wide <= innerWidth, saw}};"
        ),
        "",
    )
}

fn phone(tab: &mut Tab, cell: Cell) -> Checked {
    const CHECK: &str = "s3a-phone-controls";
    tab.view(cell);
    tab.call(
        "Emulation.setTouchEmulationEnabled",
        Value::obj([
            ("enabled", Value::Bool(true)),
            ("maxTouchPoints", Value::Num(1)),
        ]),
    );
    for (which, root, action, field) in [
        ("topic", TOPIC, "new-topic", "title"),
        ("desk", DESK, "answer", "answer"),
        ("card", CARD, "answer", "answer"),
    ] {
        at_panel(tab, CHECK, which)?;
        tab.click_selector(CHECK, "[data-role=view-panel]")?;
        measure(tab, root, action, field)?;
    }
    at_panel(tab, CHECK, "topic")?;
    ok(CHECK, cell);
    Ok(())
}

fn parity_attempt(tab: &mut Tab, which: &str, action: &str, expected: &str) -> Checked {
    script(tab, PARITY, "__s3.reset()")?;
    let press = format!("__s3.press('{which}', '{action}')");
    script(tab, PARITY, &press)?;
    if expected.is_empty() {
        return no_requests(tab, PARITY);
    }
    wait(
        tab,
        PARITY,
        &format!(
            "const p = __s3.posts.map(post => JSON.parse(post.body)); \
             const saw = {{nonce: __s3.nonce, p, elapsed: __s3.posts[0]?.elapsed, status: __s3.status('{which}')}}; \
             return {{ok: saw.nonce === 1 && p.length === 1 && p[0].text === want && saw.elapsed < 3000 && \
             saw.status.includes(__s3.parserRefusal), saw}};"
        ),
        expected,
    )
}

fn controls_and_parser_parity(tab: &mut Tab) -> Checked {
    script(tab, PARITY, "__s3.parser = true")?;
    edit(tab, "topic", "title", "Übergabe Mac mini")?;
    tab.holds(
        PARITY,
        "const saw = __s3.preview(); return {ok: saw === want, saw};",
        "#uebergabe-mac-mini new Übergabe Mac mini",
    )?;
    click(tab, PARITY, TOPIC, "edit-slug")?;
    let slugs = [
        "".to_owned(),
        "x".repeat(48),
        "x".repeat(49),
        "1".to_owned(),
        "one-".to_owned(),
        "two--parts".to_owned(),
        "-front".to_owned(),
        "Upper".to_owned(),
        "ümlaut".to_owned(),
        "a_b".to_owned(),
        "a.b".to_owned(),
        "a b".to_owned(),
    ];
    for slug in slugs {
        edit(tab, "topic", "slug", &slug)?;
        let expected = if ae::topic::is_slug(&slug) {
            format!("#{slug} new Übergabe Mac mini")
        } else {
            String::new()
        };
        parity_attempt(tab, "topic", "new-topic", &expected)
            .map_err(|why| Failed::new(PARITY, format!("slug {slug:?}: {}", why.detail)))?;
    }

    // A real Closed row is an occupied slug, even though the desk has no
    // open work for it. Slug parity above uses values absent from the desk.
    edit(tab, "topic", "slug", "s2-closed")?;
    parity_attempt(tab, "topic", "new-topic", "")?;
    edit(tab, "topic", "slug", "s3-parity-only")?;

    for (which, field, action, limit, prefix) in [
        ("desk", "answer", "answer", 120, "D67 "),
        ("card", "answer", "answer", 120, "D67 "),
        ("topic", "title", "new-topic", 80, "#s3-parity-only new "),
    ] {
        let cases = [
            ("🧭".repeat(limit), true),
            ("🧭".repeat(limit + 1), false),
            ("".to_owned(), false),
            (" \u{3000}".to_owned(), false),
            ("\u{feff}one\u{feff}".to_owned(), true),
            ("one\u{0085}two".to_owned(), false),
            ("one\u{007f}two".to_owned(), false),
            ("one\u{2028}two".to_owned(), false),
            ("one\u{2029}two".to_owned(), false),
            ("one\u{00a0}two".to_owned(), true),
            ("\u{00a0}\u{2003}trim me\u{202f}\u{3000}".to_owned(), true),
        ];
        for (input, accepted) in cases {
            edit(tab, which, field, &input)?;
            if field == "answer" {
                tab.holds(
                    PARITY,
                    &format!(
                        "const b = __s3.button('{which}', '{action}'); \
                         return {{ok: !!b && b.disabled === !{accepted}, saw: b?.disabled}};"
                    ),
                    "",
                )?;
            }
            let expected = if accepted {
                format!("{prefix}{}", input.trim())
            } else {
                String::new()
            };
            parity_attempt(tab, which, action, &expected)
                .map_err(|why| Failed::new(PARITY, format!("{field} {input:?}: {}", why.detail)))?;
        }

        edit(tab, which, field, "original")?;
        for invalid in ["one\ntwo", "one\u{0001}two", "one\u{2028}two"] {
            let invalid = Value::str(invalid).render();
            tab.holds(
                "s3a-paste",
                &format!(
                    "const cancelled = __s3.paste('{which}', '{field}', {invalid}); \
                     await new Promise(done => setTimeout(done, 0)); \
                     const value = __s3.field('{which}', '{field}')?.value; \
                     const status = __s3.status('{which}'); \
                     return {{ok: cancelled && value === 'original' && /paste cancelled/i.test(status), \
                     saw: {{cancelled, value, status}}}};"
                ),
                "",
            )?;
        }
    }
    edit(tab, "topic", "slug", SLUG)?;
    script(tab, PARITY, "__s3.parser = false; __s3.reset()")?;
    no_requests(tab, PARITY)
}

fn no_requests(tab: &mut Tab, check: &'static str) -> Checked {
    tab.holds(
        check,
        "const saw = {nonce: __s3.nonce, posts: __s3.posts.length}; \
         return {ok: saw.nonce === 0 && saw.posts === 0, saw};",
        "",
    )
}

fn both_buttons(tab: &mut Tab, check: &'static str, enabled: bool) -> Checked {
    for which in ["desk", "card"] {
        at_panel(tab, check, which)?;
        wait(
            tab,
            check,
            &format!(
                "const b = __s3.button('{which}', 'answer'); const saw = b?.disabled; \
                 return {{ok: !!b && saw === (want === 'disabled'), saw}};"
            ),
            if enabled { "enabled" } else { "disabled" },
        )?;
    }
    at_panel(tab, check, "desk")
}

fn enable_aligned_answers(tab: &mut Tab, check: &'static str) -> Checked {
    edit(tab, "desk", "answer", "1")?;
    edit(tab, "card", "answer", "1")?;
    both_buttons(tab, check, true)
}

fn both_literals(tab: &mut Tab, check: &'static str, text: &str) -> Checked {
    for which in ["desk", "card"] {
        at_panel(tab, check, which)?;
        wait(
            tab,
            check,
            &format!(
                "const root = __s3.root('{which}'); const saw = root?.textContent; \
                 return {{ok: saw?.includes(want) && !root.querySelector('img'), saw}};"
            ),
            text,
        )?;
    }
    Ok(())
}

fn card_skew(tab: &mut Tab, rig: &Rig, cell: Cell) -> Checked {
    const CHECK: &str = "s3a-card-skew";
    enable_aligned_answers(tab, CHECK)?;
    both_literals(tab, CHECK, QUESTION)?;

    for skew in [REPLACEMENT, "missing", QUESTION] {
        at_panel(tab, CHECK, "desk")?;
        if skew == QUESTION {
            publish_board(rig, REPLACEMENT);
            wait(
                tab,
                CHECK,
                "const saw = __s3.root('desk')?.textContent; return {ok: saw?.includes(want), saw};",
                REPLACEMENT,
            )?;
        }
        let value = Value::str(skew).render();
        script(tab, CHECK, &format!("__s3.skew = {value}"))?;
        at_panel(tab, CHECK, "card")?;
        let selector = if skew == "missing" {
            r#"[data-panel=topic][data-slug=calm] .decision-answer[data-item="D98"]"#
        } else {
            CARD
        };
        let selector = Value::str(selector).render();
        let body = format!(
            "const root = document.querySelector({selector}); \
             const field = root?.querySelector('[data-field=answer]'); \
             if (field && !field.disabled && !field.readOnly && field.value !== '1') {{ \
               field.value = '1'; field.dispatchEvent(new InputEvent('input', {{bubbles: true}})); \
               await new Promise(done => setTimeout(done, 0)); \
             }} \
             const button = root?.querySelector('[data-action=answer]'); \
             const saw = root?.textContent; const frozen = !!button && button.disabled; \
             if (frozen) button.click(); \
             return {{ok: frozen && saw?.includes(want) && __s3.posts.length === 0, saw}};"
        );
        wait(
            tab,
            CHECK,
            &body,
            if skew == "missing" { QUESTION } else { skew },
        )?;
    }
    script(tab, CHECK, "__s3.skew = null")?;
    ae::store::open(&rig.dir)
        .append_memo(b"2026-11-22T10:10:00Z\ttui\ttopic-smoke\twhat: Refresh the open card\n")
        .expect("publish a real snapshot change to refresh the open card");
    both_literals(tab, CHECK, REPLACEMENT)?;
    enable_aligned_answers(tab, CHECK)?;
    ok(CHECK, cell);
    Ok(())
}

fn stale_board(tab: &mut Tab, rig: &Rig, cell: Cell) -> Checked {
    const CHECK: &str = "s3a-board-poll";
    edit(tab, "desk", "answer", "1")?;
    script(tab, CHECK, "__s3.reset(); __s3.holdPosts()")?;
    click(tab, CHECK, DESK, "answer")?;
    wait(
        tab,
        CHECK,
        "const saw = __s3.posts; return {ok: saw.length === 1 && saw[0].elapsed < 3000 && __s3.nonce === 1, saw};",
        "",
    )?;
    both_buttons(tab, CHECK, false)?;
    publish_board(rig, QUESTION);
    both_literals(tab, CHECK, QUESTION)?;
    // The new question renders while the previous proof is still in flight.
    // Release the original body to the real listener after publishing the new board.
    script(tab, CHECK, "__s3.releasePosts()")?;
    wait(
        tab,
        CHECK,
        "const saw = {status: __s3.lastStatus, error: __s3.error, posts: __s3.posts.length}; \
         return {ok: saw.status === 409 && /decision changed/i.test(saw.error) && saw.posts === 1, saw};",
        "",
    )?;
    at_panel(tab, CHECK, "desk")?;
    wait(
        tab,
        CHECK,
        "const root = __s3.root('desk'); const saw = __s3.status('desk'); \
         return {ok: !!root && !saw.trim() && \
         !root.querySelector('[data-action=check]'), saw};",
        "",
    )?;
    assert_eq!(
        rig.enter_count(),
        0,
        "a superseded decision reached the seat"
    );
    script(tab, CHECK, "__s3.reset()")?;
    enable_aligned_answers(tab, CHECK)?;
    ok(CHECK, cell);
    Ok(())
}

fn warning_ownership(tab: &mut Tab, rig: &Rig, cell: Cell) -> Checked {
    const CHECK: &str = "s3a-warning-ownership";
    const THIRD: &str = "Third question #smoke #calm";
    edit(tab, "desk", "answer", "first answer")?;
    script(
        tab,
        CHECK,
        "__s3.reset(); __s3.holdPosts(); __s3.releaseFirst = __s3.releasePosts",
    )?;
    click(tab, CHECK, DESK, "answer")?;
    wait(
        tab,
        CHECK,
        "const saw = __s3.posts; return {ok: saw.length === 1 && saw[0].elapsed < 3000, saw};",
        "",
    )?;

    publish_board(rig, REPLACEMENT);
    both_literals(tab, CHECK, REPLACEMENT)?;
    edit(tab, "desk", "answer", "second answer")?;
    script(tab, CHECK, "__s3.holdPosts()")?;
    click(tab, CHECK, DESK, "answer")?;
    wait(
        tab,
        CHECK,
        "const saw = __s3.posts; return {ok: saw.length === 2 && __s3.nonce === 2 && saw[0].body !== saw[1].body, saw};",
        "",
    )?;

    publish_board(rig, THIRD);
    both_literals(tab, CHECK, THIRD)?;
    at_panel(tab, CHECK, "desk")?;
    wait(
        tab,
        CHECK,
        "const saw = __s3.status('desk'); return {ok: /may have reached/.test(saw), saw};",
        "",
    )?;
    script(tab, CHECK, "__s3.releaseFirst()")?;
    wait(
        tab,
        CHECK,
        "const saw = __s3.posts.map(p => p.status); return {ok: saw[0] === 409 && saw[1] === undefined, saw};",
        "",
    )?;
    tab.holds(
        CHECK,
        "await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))); \
         const saw = {first: __s3.posts[0].status, warning: __s3.status('desk')}; \
         return {ok: /may have reached/.test(saw.warning), saw};",
        "",
    )?;
    script(tab, CHECK, "__s3.releasePosts()")?;
    wait(
        tab,
        CHECK,
        "const saw = {replies: __s3.posts.map(p => p.status), note: __s3.status('desk')}; \
         return {ok: saw.replies.length === 2 && saw.replies.every(code => code === 409) && !saw.note.trim(), saw};",
        "",
    )?;
    assert_eq!(rig.enter_count(), 0, "a superseded answer reached the seat");
    ok(CHECK, cell);
    Ok(())
}

fn late_nonce(tab: &mut Tab, rig: &Rig, cell: Cell, next: &str, refusal: Option<i64>) -> Checked {
    let check = if refusal.is_some() {
        "s3a-refused-nonce"
    } else {
        "s3a-stale-nonce"
    };
    let status = refusal.unwrap_or(200).to_string();
    let reject = refusal.map_or(Value::Null, Value::Num).render();
    edit(tab, "desk", "answer", "answer still getting a nonce")?;
    script(
        tab,
        check,
        &format!("__s3.reset(); __s3.holdNonce({reject})"),
    )?;
    click(tab, check, DESK, "answer")?;
    wait(
        tab,
        check,
        "const saw = __s3.nonce; return {ok: saw === 1 && __s3.posts.length === 0, saw};",
        "",
    )?;
    publish_board(rig, next);
    both_literals(tab, check, next)?;
    at_panel(tab, check, "desk")?;
    script(tab, check, "__s3.releaseNonce()")?;
    wait(
        tab,
        check,
        "const saw = {status: __s3.nonceStatus, posts: __s3.posts, note: __s3.status('desk')}; \
         return {ok: saw.status === Number(want) && !saw.posts.length && !saw.note.trim(), saw};",
        &status,
    )?;
    tab.holds(
        check,
        "await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))); \
         const saw = {posts: __s3.posts, note: __s3.status('desk')}; \
         return {ok: !saw.posts.length && !saw.note.trim(), saw};",
        "",
    )?;
    assert_eq!(
        rig.enter_count(),
        0,
        "an answer for superseded text reached the seat"
    );
    script(tab, check, "__s3.reset()")?;
    enable_aligned_answers(tab, check)?;
    ok(check, cell);
    Ok(())
}

#[allow(
    clippy::disallowed_methods,
    reason = "read the test rig's own route fixture"
)]
fn change_route(rig: &Rig, before: &str, after: &str) {
    let path = rig.dir.join("meta");
    let original = std::fs::read_to_string(&path).expect("read fixture route");
    assert_eq!(original.matches(before).count(), 1);
    let next = rig.dir.join("fixture-meta-s3a-next");
    std::fs::write(&next, original.replacen(before, after, 1)).expect("write fixture route");
    std::fs::rename(next, path).expect("publish fixture route");
}

fn both_statuses(
    tab: &mut Tab,
    check: &'static str,
    locations: [&str; 2],
    pattern: &str,
) -> Checked {
    for which in locations {
        at_panel(tab, check, which)?;
        wait(
            tab,
            check,
            &format!(
                "const saw = __s3.status('{which}'); \
                 return {{ok: new RegExp(want, 'i').test(saw), saw}};"
            ),
            pattern,
        )?;
    }
    Ok(())
}

fn route_moves(tab: &mut Tab, rig: &Rig, cell: Cell) -> Checked {
    const CHECK: &str = "s3a-route";
    edit(tab, "desk", "answer", "1")?;
    edit(tab, "topic", "title", TITLE)?;
    script(
        tab,
        CHECK,
        "__s3.reset(); __s3.oldRoute = __s3.state.route.id; __s3.holdState = true; __s3.holdPosts();",
    )?;
    for (root, action) in [(DESK, "answer"), (TOPIC, "new-topic")] {
        click(tab, CHECK, root, action)?;
    }
    wait(
        tab,
        CHECK,
        "const saw = __s3.posts; return {ok: saw.length === 2 && saw.every(p => p.elapsed < 3000) && __s3.nonce === 2, saw};",
        "",
    )?;
    change_route(rig, "seat.worker.0=side-old", "seat.worker.0=side-s3a");
    script(tab, CHECK, "__s3.releasePosts()")?;
    both_statuses(tab, CHECK, ["desk", "topic"], "the orchestrator changed")?;
    tab.holds(
        CHECK,
        "const bodies = __s3.posts.map(p => JSON.parse(p.body)); __s3.spent = bodies.map(b => b.nonce); \
         const saw = {nonce: __s3.nonce, bodies, status: __s3.lastStatus}; \
         return {ok: saw.nonce === 2 && bodies.length === 2 && saw.status === 409 && \
         bodies.every(b => b.route === __s3.oldRoute) && bodies.some(b => b.text === 'D67 1') && \
         bodies.some(b => b.text === want), saw};",
        TOPIC_LINE,
    )?;
    assert_eq!(rig.enter_count(), 0, "a stale route reached the seat");
    script(tab, CHECK, "__s3.holdState = false; __s3.wake()")?;
    wait(
        tab,
        CHECK,
        "const saw = __s3.state.route.id; return {ok: saw !== __s3.oldRoute, saw};",
        "",
    )?;
    ok(CHECK, cell);
    Ok(())
}

fn check_again(tab: &mut Tab, rig: &Rig, cell: Cell, decision: bool) -> Checked {
    let (check, root, which, field, input, action, line, count) = if decision {
        (
            "s3a-answer",
            DESK,
            "desk",
            "answer",
            "1",
            "answer",
            "D67 1",
            1,
        )
    } else {
        (
            "s3a-new-topic",
            TOPIC,
            "topic",
            "title",
            TITLE,
            "new-topic",
            TOPIC_LINE,
            2,
        )
    };
    if decision {
        enable_aligned_answers(tab, check)?;
    } else {
        edit(tab, which, field, input)?;
    }
    script(tab, check, "__s3.reset(); __s3.loss = true;")?;
    if !decision {
        script(tab, check, "__s3.holdState = true;")?;
    }
    click(tab, check, root, action)?;
    wait(
        tab,
        check,
        &format!(
            "const saw = {{posts: __s3.posts, status: __s3.status('{which}')}}; \
             return {{ok: saw.posts.length === 1 && saw.posts[0].elapsed < 3000 && \
             !__s3.button('{which}', 'undo') && JSON.parse(saw.posts[0].body).text === want, saw}};"
        ),
        line,
    )?;
    if decision {
        both_buttons(tab, check, false)?;
    }
    if !decision {
        tab.holds(
            check,
            "return {ok: !__s3.chip(want), saw: __s3.status('topic')};",
            SLUG,
        )?;
    }
    let body = format!(
        "const button = __s3.button('{which}', 'check'); \
         return {{ok: !!button && !button.disabled && button.textContent.includes('Check again'), \
         saw: __s3.status('{which}')}};"
    );
    tab.until(check, &body, "", SEND_WAIT)?;
    let body = format!(
        "const field = __s3.field('{which}', '{field}'), root = __s3.root('{which}'); \
         const action = __s3.button('{which}', '{action}'); \
         const saw = {{value: field?.value, nonce: __s3.nonce, posts: __s3.posts.length}}; \
         return {{ok: saw.value === want && (!!field && (field.readOnly || field.matches(':disabled'))) \
         && (!action || action.disabled) && saw.nonce === 1 && saw.posts === 1 && \
         __s3.realReceipt?.outcome === 'sent' && !!root, saw}};"
    );
    tab.holds(check, &body, input)?;
    if !decision {
        tab.holds(
            check,
            "return {ok: !__s3.chip(want), saw: __s3.status('topic')};",
            SLUG,
        )?;
    }
    assert_eq!(rig.enter_count(), count);
    if !decision {
        wait_for_new_topic_rows(tab, cell)?;
    }
    click(tab, check, root, "check")?;
    if decision {
        both_statuses(
            tab,
            check,
            ["desk", "card"],
            "answered.*waiting for the orchestrator",
        )?;
    } else {
        wait(
            tab,
            check,
            "return {ok: __s3.chip(want), saw: __s3.status('topic')};",
            SLUG,
        )?;
    }
    let proof = if decision {
        "const current = __s3.state.desk.decide.find(row => row.item === 'D67'); \
         const proof = body.decide?.item === 'D67' && body.decide?.bind === current?.bind;"
    } else {
        "const proof = !('decide' in body);"
    };
    let body = format!(
        "const [first, second] = __s3.posts, body = JSON.parse(first?.body || '{{}}');          {proof}          const saw = {{count: __s3.posts.length, nonce: __s3.nonce, elapsed: first?.elapsed, body, proof}};          return {{ok: saw.count === 2 && saw.nonce === 1 && first.body === second?.body &&          first.elapsed < 3000 && body.text === want && proof && \
         !__s3.spent?.includes(body.nonce), saw}};"
    );
    tab.holds(check, &body, line)?;
    assert_eq!(rig.enter_count(), count);
    let submitted = rig.submitted();
    let expected = format!(" from human:chat: {line}\n");
    if submitted.matches(&expected).count() != 1 {
        return Err(Failed::new(
            check,
            format!("wanted one {line:?} in {submitted:?}"),
        ));
    }
    ok(check, cell);
    Ok(())
}

fn wait_for_new_topic_rows(tab: &mut Tab, cell: Cell) -> Checked {
    const CHECK: &str = "s3a-new-topic-layout";
    // The send has reached the seat. Keep the new snapshot out until we have
    // measured the open form, then wait for the real rows to render.
    tab.holds(
        CHECK,
        r"
        __s3.waitingRows = () => ['note', 'uebergabe-note'].map(slug =>
            [...document.querySelectorAll('[data-panel=all] button.row')].some(row => {
                const line = row.querySelector('.ln')?.textContent;
                return line?.split(' ')[0] === '#' + slug && line.includes('waiting for a reply (1)') &&
                    row.querySelector('.nm')?.textContent === slug;
            }));
        __s3.checkAgain = () => {
            const button = __s3.button('topic', 'check');
            return button && !button.disabled && button.textContent.includes('Check again') ? button : null;
        };
        __s3.newTopicRects = () => [__s3.root('topic'), __s3.checkAgain()].map(node => {
            if (!node) return null;
            const {x, y, width, height} = node.getBoundingClientRect();
            return [x, y, width, height];
        });
        const rows = __s3.waitingRows();
        const rects = __s3.rectsBeforePublish = __s3.newTopicRects();
        return {ok: rows.every(present => !present) && rects.every(r => r && r[2] > 0 && r[3] > 0),
            saw: {rows, rects}};
        ",
        "",
    )?;
    script(tab, CHECK, "__s3.holdState = false; __s3.wake()")?;
    wait(
        tab,
        CHECK,
        "const rows = __s3.waitingRows(), check = !!__s3.checkAgain(); \
         return {ok: rows.every(Boolean) && check, saw: {rows, check}};",
        "",
    )?;
    tab.holds(
        CHECK,
        "const before = __s3.rectsBeforePublish, after = __s3.newTopicRects(); \
         return {ok: after.every((r, i) => r?.every((value, j) => \
         Math.abs(value - before[i][j]) < 1)), saw: {before, after}};",
        "",
    )?;
    ok(CHECK, cell);
    Ok(())
}

#[allow(
    clippy::disallowed_methods,
    reason = "read the test rig's own memo fixture"
)]
fn finish_topic(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "s3a-topic-chip";
    at_panel(tab, CHECK, "topic")?;
    assert!(
        !rig.dir.join("memo.tsv").exists()
            || !std::fs::read_to_string(rig.dir.join("memo.tsv"))
                .expect("fixture memo")
                .contains(&format!("\ttopic-{SLUG}\t"))
    );
    ae::store::open(&rig.dir)
        .append_memo(
            format!("2026-11-22T12:00:00Z\ttui\ttopic-{SLUG}\ttitle: Created | state: quiet\n")
                .as_bytes(),
        )
        .expect("simulated orchestrator records the requested topic after the receipt");
    wait(
        tab,
        CHECK,
        "const row = [...document.querySelectorAll('[data-panel=all] button.row .ln')].find(\
         e => e.textContent.split(' ')[0] === '#' + want);          const saw = {row: !!row, chip: __s3.chip(want)}; return {ok: saw.row && !saw.chip, saw};",
        SLUG,
    )
}

fn cap_wait(tab: &mut Tab, rig: &Rig, cell: Cell) -> Checked {
    const CHECK: &str = "s3a-cap";
    for number in 1..=8 {
        let id = format!("ae-20261122T200000Z-{number:08x}");
        let event = Value::obj([
            ("ts", Value::str("2026-11-22T20:00:00Z")),
            ("actor", Value::str("console:local")),
            ("action", Value::str("ask")),
            ("target", Value::str("tui")),
            ("actor_session", Value::str(rig.session.as_str())),
            ("target_session", Value::str(rig.session.as_str())),
            ("target_slot", Value::str("main")),
            ("ref", Value::str(id)),
        ]);
        ae::store::open(&rig.dir)
            .append_event(&format!("{}\n", event.render()))
            .expect("fill the remaining console slots");
    }
    publish_board(rig, REPLACEMENT);
    at_panel(tab, CHECK, "desk")?;
    wait(
        tab,
        CHECK,
        "const saw = __s3.root('desk')?.textContent; return {ok: saw?.includes(want), saw};",
        REPLACEMENT,
    )?;
    edit(tab, "desk", "answer", "keep this answer")?;
    click(tab, CHECK, DESK, "answer")?;
    wait(
        tab,
        CHECK,
        "const saw = __s3.status('desk'); const input = __s3.field('desk','answer'); \
         return {ok: saw.includes('queued (0 ahead, waiting: cap-full)') && \
         saw.includes('ten lines have no answer') && \
         !!input && (input.matches(':disabled') || input.readOnly) && input.value === want, saw};",
        "keep this answer",
    )?;
    assert_eq!(
        rig.enter_count(),
        2,
        "a draft waiting at the cap carried input"
    );
    ok(CHECK, cell);
    Ok(())
}

pub(super) fn check_s3a(tab: &mut Tab) -> Checked {
    let rig = smoke_rig();
    publish_board(&rig, QUESTION);
    let listener = start_listener(&rig.scratch);
    let phone_small = Cell {
        width: 360,
        height: 740,
        dark: false,
    };
    let phone_large = Cell {
        width: 390,
        height: 844,
        dark: true,
    };
    let wide = Cell {
        width: 1440,
        height: 900,
        dark: true,
    };
    tab.view(phone_small);
    drop(tab.eval("window.__aeStale = 1"));
    let loaded = tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str(listener.link()))]),
    );
    if let Some(error) = loaded.get_str("errorText") {
        let failed = Err(Failed::new(
            CASE,
            format!("could not load test page: {error}"),
        ));
        let result = super::stage_end(tab, "s3a-census", listener.addr(), failed);
        listener.shutdown();
        return result;
    }
    let result = (|| {
        wait(tab, CASE, READY, "")?;
        phone(tab, phone_small)?;
        phone(tab, phone_large)?;
        tab.view(wide);
        tab.call(
            "Emulation.setTouchEmulationEnabled",
            Value::obj([("enabled", Value::Bool(false))]),
        );
        script(tab, CASE, INSTALL)?;
        both_buttons(tab, "s3a-answer-disabled", false)?;
        controls_and_parser_parity(tab)?;
        card_skew(tab, &rig, wide)?;
        stale_board(tab, &rig, wide)?;
        warning_ownership(tab, &rig, wide)?;
        late_nonce(tab, &rig, wide, REPLACEMENT, None)?;
        late_nonce(tab, &rig, wide, QUESTION, Some(403))?;
        route_moves(tab, &rig, wide)?;
        check_again(tab, &rig, wide, true)?;
        check_again(tab, &rig, wide, false)?;
        finish_topic(tab, &rig)?;
        cap_wait(tab, &rig, wide)
    })();
    let result = super::stage_end(tab, "s3a-census", listener.addr(), result);
    listener.shutdown();
    result
}
