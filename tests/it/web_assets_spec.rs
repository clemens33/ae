//! S1a static asset pins. Browser behavior is exercised by the separate Chrome smoke.

use std::path::Path;

const ASSETS: &str = "src/l5_ui/web/assets";
const PREACT: &str = "bdcbd9abdf2c77c5c45326eab42191e949222d479d0d5f69467387a77040cb55";
const HTM: &str = "ab33dd3f38059b9be4d5f5350128eefb2356639c4e0bbe9d9e8b3ba75847e9e4";
const HOOKS: &str = "427a330c992595bfd3f6cfe43eb6ba7a238ea1a7fa99c0e4a8f380a30dde473b";
const UPSTREAM_HOOKS: &str = "e862ab2973aa6455eaa0f77c5d832d2157d6be59a17c8ba546550a575b58c6b4";
const SERVED_IMPORT: &str = r#"from"./preact.mjs""#;
const UPSTREAM_IMPORT: &str = r#"from"preact""#;

#[allow(
    clippy::disallowed_methods,
    reason = "read the repository's pinned static fixtures"
)]
fn asset(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(ASSETS)
        .join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn source(name: &str) -> String {
    String::from_utf8(asset(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn compact(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect()
}

/// The page's source with a string that `+` carries over several lines read as one string.
fn joined(source: &str) -> String {
    let mut whole = String::with_capacity(source.len());
    for part in source.split('+') {
        let before = whole.trim_end().strip_suffix('"').map(str::len);
        if let (Some(length), Some(rest)) = (before, part.trim_start().strip_prefix('"')) {
            whole.truncate(length);
            whole.push_str(rest);
        } else {
            if !whole.is_empty() {
                whole.push('+');
            }
            whole.push_str(part);
        }
    }
    whole
}

/// A page without an orchestrator names the way to one. It cannot see the config, so it says both
/// steps. The words that say why nothing can be sent stay as they are, and so does the empty chat
/// of a page that has an orchestrator. Which chat shows which text is proven in the browser
/// (`web_topic_lifecycle_browser_spec`).
#[test]
fn the_page_names_the_way_to_an_orchestrator() {
    let page = joined(&source("app.mjs"));
    for words in [
        "There is no orchestrator. To choose one, add orchestrator = <profile> under [roster] in ~/.ae/config, with a profile from [profiles]. Then run in a terminal: ae orchestrator",
        "No messages yet.",
        "Cannot send: there is no orchestrator.",
        "No ae session is the orchestrator.",
        "No orchestrator to send to",
    ] {
        assert_eq!(page.matches(words).count(), 1, "{words}");
    }
}

#[test]
fn approved_vendor_bytes_match_both_ends_of_the_hooks_rewrite() {
    for (file, digest) in [
        ("preact.mjs", PREACT),
        ("htm.mjs", HTM),
        ("hooks.mjs", HOOKS),
    ] {
        assert_eq!(ae::install::sha256_hex(&asset(file)), digest, "{file}");
    }

    let hooks = source("hooks.mjs");
    assert_eq!(hooks.matches(SERVED_IMPORT).count(), 1);
    assert!(!hooks.contains(UPSTREAM_IMPORT));
    let upstream = hooks.replacen(SERVED_IMPORT, UPSTREAM_IMPORT, 1);
    assert_eq!(ae::install::sha256_hex(upstream.as_bytes()), UPSTREAM_HOOKS);

    let vendor = source("VENDOR.md");
    for fact in [
        PREACT,
        HTM,
        HOOKS,
        UPSTREAM_HOOKS,
        SERVED_IMPORT,
        UPSTREAM_IMPORT,
        "https://registry.npmjs.org/preact/-/preact-11.2.0.tgz",
        "https://registry.npmjs.org/htm/-/htm-3.1.1.tgz",
    ] {
        assert!(vendor.contains(fact), "VENDOR.md omits {fact}");
    }
    assert!(vendor.contains("MIT"), "VENDOR.md omits the license");
}

#[test]
fn the_index_loads_external_modules_and_styles_with_no_inline_code() {
    let markup = source("index.html");
    let normalized = markup.to_ascii_lowercase();
    assert!(!normalized.contains("<style"));
    assert!(!normalized.contains("javascript:"));

    assert_eq!(normalized.matches("<script").count(), 1);
    let mut app_entry = false;
    for (start, _) in normalized.match_indices("<script") {
        let (tag, body) = normalized[start..]
            .split_once('>')
            .unwrap_or_else(|| panic!("unterminated script start tag"));
        assert!(compact(tag).contains("src="), "missing external src: {tag}");
        let (script, _) = body
            .split_once("</script")
            .unwrap_or_else(|| panic!("missing script end tag"));
        assert!(script.trim().is_empty(), "inline script: {script}");
        app_entry |= compact(tag).contains(r#"src="/assets/app.mjs""#)
            && compact(tag).contains(r#"type="module""#);
    }
    assert!(app_entry, "the mount's module entry is missing");
    for (tag, _) in normalized
        .split('<')
        .filter_map(|text| text.split_once('>'))
    {
        for (before, _) in tag.match_indices('=') {
            let name = tag[..before]
                .trim_end()
                .rsplit(|character: char| !character.is_ascii_alphanumeric() && character != '-')
                .next()
                .unwrap_or_default();
            assert_ne!(name, "style", "inline style: {tag}");
            assert!(!name.starts_with("on"), "inline event handler: {tag}");
        }
    }
    let markup = compact(&normalized);
    assert!(markup.contains(r#"href="/assets/app.css""#));
    assert!(markup.contains(r#"<divid="root"></div>"#));
}

#[test]
fn the_application_source_keeps_agent_text_away_from_html_and_code_sinks() {
    let app = source("app.mjs");
    let words = app.split(|character: char| {
        !character.is_ascii_alphanumeric() && !matches!(character, '_' | '$')
    });
    for forbidden in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "dangerouslySetInnerHTML",
        "createContextualFragment",
        "parseFromString",
        "setHTML",
        "setHTMLUnsafe",
        "srcdoc",
        "eval",
        "indexedDB",
        "cookie",
        "cookieStore",
        "caches",
        "openDatabase",
    ] {
        assert!(!words.clone().any(|word| word == forbidden), "{forbidden}");
    }

    // The column widths are the page's one style write: the column's own variable, set or
    // removed on `main` through the CSSOM, which the policy allows. No other style sink.
    let mut app = compact(&app);
    for write in [
        r#"main.style.setProperty(column.property,width+"px")"#,
        "main.style.removeProperty(column.property)",
    ] {
        assert_eq!(app.matches(write).count(), 1, "{write}");
        app = app.replacen(write, "", 1);
    }
    for forbidden in [
        "newFunction(",
        "document.write(",
        "document.writeln(",
        "document.cookie",
        r#"document["cookie"]"#,
        "document['cookie']",
        "style=",
        "style:",
        r#""style":"#,
        "'style':",
        ".style.",
    ] {
        assert!(!app.contains(forbidden), "{forbidden}");
    }
    for timer in ["setTimeout(", "setInterval("] {
        for (at, _) in app.match_indices(timer) {
            let first = app[at + timer.len()..].trim_start_matches('(');
            assert!(
                !first.starts_with(['"', '\'', '`']),
                "string argument to {timer}"
            );
        }
    }
}

#[test]
fn the_page_offers_no_colour_selector() {
    for name in ["app.mjs", "index.html"] {
        let markup = source(name).to_ascii_lowercase();
        for tag in ["<select", "<option"] {
            assert!(!markup.contains(tag), "{name} holds {tag}");
        }
    }
}

/// The side panel's first entry reads `ae orchestrator`, above the `Topics` heading, and the groups follow.
#[test]
fn the_side_panel_names_the_whole_chat_ae_above_the_topics_heading() {
    let app = compact(&source("app.mjs"));
    let marks = [
        r#"<divclass="side-top">"#,
        r#"<ul><li><${SideRow}slug=""label="aeorchestrator"title=${WHOLE_CHAT}"#,
        r#"<h2class="side-head">Topics</h2>"#,
        "${shownGroups(lists,dead.total||untagged).map(",
    ];
    let places: Vec<usize> = marks
        .iter()
        .map(|mark| {
            assert_eq!(app.matches(mark).count(), 1, "{mark}");
            app.find(mark).unwrap_or_default()
        })
        .collect();
    assert!(places.is_sorted(), "side panel order: {places:?}");
    assert!(!app.contains(r#"label="orchestrator""#));
    assert!(app.contains(r#"constWHOLE_CHAT="Thewholeaechat."#));
    assert!(app.contains(
        r#"{id:"needs",label:"Needsyou",has:(row,pins,owed)=>row.state==="needs"||decides(row,owed)>0},"#
    ));
    // Which waits the group counts is the browser cell's; here only its place and name.
    assert!(app.contains(r#"{id:"reply",label:"Waitingforareply",has:(row)=>"#));
    assert!(app.contains(r#"aria-label="Messagetoae""#));
}

/// An answered decision waits for no reply: the reply group and the row do not count every
/// wait, and the walk has words for it. What they show is the browser cell's
/// (`answered_replies`), which no gate runs.
#[test]
fn smalls177_an_answered_decision_is_not_counted_as_a_reply_wait() {
    let app = compact(&source("app.mjs"));
    for old in [
        r"has:(row)=>row.waits.length>0}",
        "constwaits=row.waits.length;",
    ] {
        assert!(!app.contains(old), "{old}");
    }
    // The walk gives the reason. The card also names who removes that decision.
    let words = "still has an answered decision.".replace(' ', "");
    assert!(app.contains(&words), "{words}");
}

/// A paused draft's controls: Withdraw always, and Retry only where the server's 202 offers
/// it by `retry: true`, so a steered pause, whose 202 says `retry: false`, shows Withdraw
/// alone while an ordinary paused draft keeps both.
#[test]
fn a_paused_draft_offers_retry_only_where_the_server_says_it_may_be_sent_again() {
    let app = compact(&source("app.mjs"));
    let marks = [
        "constretry=row.retry===true;",
        r#"return{kind:"wait",label:"",words:row.words,id:"",state,retry,nonce};"#,
        r#"data-action="withdraw"onClick=${withdraw}>Withdraw</button>${note.state==="paused"&&note.retry?html`<buttontype="button"class="dq-btn"data-action="retry"onClick=${retry}>Retry</button>`"#,
    ];
    for mark in marks {
        assert_eq!(app.matches(mark).count(), 1, "{mark}");
    }
    assert_eq!(app.matches(r#"data-action="retry""#).count(), 1);
}

/// The side columns' widths: the style sheet's defaults and limits, the right column yielding
/// first so the chat keeps 360 px, no handle below 1100 px, the standing line's narrow right
/// padding only from there up, and the handles' own limits and steps.
#[test]
fn the_side_columns_have_their_own_bounded_widths() {
    let css = compact(&source("app.css"));
    for rule in [
        "--left:232px;--right:clamp(280px,24vw,360px);",
        "grid-template-columns:minmax(180px,min(var(--left),480px))0minmax(360px,1fr)0\
         minmax(240px,min(var(--right),560px,100%-360px-min(var(--left),480px)));",
        "@medianotalland(min-width:1100px){main{grid-template-columns:240pxminmax(0,1fr)240px;}\
         .resize{display:none;}}",
        "padding:8px16px10px;border-top:1pxsolidvar(--line);font-size:var(--small);",
        "@media(min-width:1100px){.standing{padding-right:4px;}}",
    ] {
        assert_eq!(css.matches(rule).count(), 1, "{rule}");
    }
    let app = compact(&source("app.mjs"));
    for line in [
        r#"constLEFT={key:LEFT_KEY,property:"--left",min:180,max:480,widens:1,"#,
        r#"constRIGHT={key:RIGHT_KEY,property:"--right",min:240,max:560,widens:-1,"#,
        "constCHAT_MIN=360;",
        "constSTEP_PX=16;",
        "constSHIFT_STEP_PX=64;",
        "<${Handle}column=${LEFT}/>",
        "<${Handle}column=${RIGHT}/>",
    ] {
        assert_eq!(app.matches(line).count(), 1, "{line}");
    }
    assert_eq!(app.matches("<${Handle}").count(), 2, "handles");
}

#[test]
fn weblines162_only_the_tab_can_keep_a_draft_alongside_its_session() {
    let app = compact(&source("app.mjs"));
    for (area, binding, key, methods) in [
        (
            "sessionStorage",
            "KEY",
            "ae-web-session",
            &["getItem", "setItem", "removeItem"][..],
        ),
        (
            "sessionStorage",
            "DRAFT_KEY",
            "ae-web-draft",
            &["getItem", "setItem", "removeItem"][..],
        ),
        (
            "localStorage",
            "PINS_KEY",
            "ae-web-pins",
            &["getItem", "setItem"][..],
        ),
        (
            "localStorage",
            "SCHEME_KEY",
            "ae-web-scheme",
            &["removeItem"][..],
        ),
    ] {
        let declaration = format!(r#"const{binding}="{key}";"#);
        assert_eq!(app.matches(&declaration).count(), 1, "{key} binding");
        for method in methods {
            let after_key = if *method == "setItem" { ',' } else { ')' };
            let call = format!("{area}.{method}({binding}{after_key}");
            assert_eq!(app.matches(&call).count(), 1, "{key}: {method}");
        }
    }
    // The width keys: one read, one write and one removal, of the column's own key, and a
    // column is only ever the left or the right one.
    for (binding, key) in [
        ("LEFT_KEY", "ae-web-left-width"),
        ("RIGHT_KEY", "ae-web-right-width"),
    ] {
        let declaration = format!(r#"const{binding}="{key}";"#);
        assert_eq!(app.matches(&declaration).count(), 1, "{key} binding");
        assert_eq!(app.matches(binding).count(), 2, "{key}: declared and given");
    }
    for call in [
        "localStorage.getItem(column.key)",
        "localStorage.setItem(column.key,",
        "localStorage.removeItem(column.key)",
    ] {
        assert_eq!(app.matches(call).count(), 1, "{call}");
    }
    // The unread marks read the stored times, then compare them before writing.
    assert_eq!(app.matches(r#"constSEEN_KEY="ae-web-seen";"#).count(), 1);
    assert_eq!(app.matches("localStorage.getItem(SEEN_KEY)").count(), 2);
    assert_eq!(app.matches("localStorage.setItem(SEEN_KEY,").count(), 1);
    assert_eq!(app.matches("sessionStorage").count(), 6);
    assert_eq!(app.matches("localStorage").count(), 9);
    assert_eq!(app.matches(".getItem(").count(), 6, "storage reads");
    assert_eq!(app.matches(".setItem(").count(), 5, "storage writes");
    assert_eq!(app.matches(".removeItem(").count(), 4, "storage removal");
}

#[test]
fn weblines162_the_page_names_the_answer_and_the_reason_a_line_waits() {
    let app = joined(&source("app.mjs"));
    for words in [
        "Answered: ",
        "Sign in",
        "ten lines have no answer",
        "no answer from ae since ",
        "no receipt yet",
        "Check again",
        "kept-line",
    ] {
        assert!(app.contains(words), "missing {words}");
    }
    let code = compact(&app);
    assert!(code.contains(".answered"), "read the journal answer");
    for ms in ["5000", "8000", "60000"] {
        assert!(code.contains(ms), "missing deadline {ms}");
    }
}

#[test]
fn application_network_calls_use_the_api_prefix_and_literal_endpoint_names() {
    let app = compact(&source("app.mjs"));
    assert_eq!(app.matches("fetch(").count(), 1);
    assert!(
        app.contains(r#"fetch("/api/"+path,"#) || app.contains("fetch('/api/'+path,"),
        "the sole fetch must use the API prefix"
    );
    assert!(app.contains("from\"./preact.mjs\"") || app.contains("from'./preact.mjs'"));
    assert!(app.contains("from\"./hooks.mjs\"") || app.contains("from'./hooks.mjs'"));
    assert!(app.contains("from\"./htm.mjs\"") || app.contains("from'./htm.mjs'"));
    for endpoint in ["session", "state", "lines", "clear"] {
        assert!(
            app.contains(&format!("api(\"{endpoint}\""))
                || app.contains(&format!("api('{endpoint}'")),
            "missing API consumer for {endpoint}"
        );
    }
    for (at, _) in app.match_indices("api(") {
        if app[..at].ends_with("function") {
            continue;
        }
        let arguments = &app[at + "api(".len()..];
        let mut chars = arguments.chars();
        let quote = chars.next().unwrap_or_default();
        assert!(matches!(quote, '"' | '\''), "computed API path");
        let (path, rest) = chars
            .as_str()
            .split_once(quote)
            .unwrap_or_else(|| panic!("unterminated API path"));
        assert!(
            (matches!(
                path,
                "session"
                    | "state"
                    | "nonce"
                    | "send"
                    | "paste"
                    | "paste/drop"
                    | "withdraw"
                    | "retry"
                    | "lines"
                    | "clear"
            ) && rest.starts_with([',', ')']))
                || (path == "topic/" && rest.starts_with('+')),
            "unexpected API path: {path}"
        );
    }
    // A chat link can navigate from its new-tab anchor. Every other URL sink
    // still goes through the checks below, including any second anchor.
    let chat_anchor = r#"<ahref=${href}target="_blank"rel="noopenernoreferrer">"#;
    let app = app.replacen(chat_anchor, "<a>", 1);
    for forbidden in [
        "://",
        r#""//"#,
        "'//",
        "XMLHttpRequest",
        "WebSocket",
        "EventSource",
        "sendBeacon",
        "window.open(",
        "location.assign(",
        "location.replace(",
        "location.href=",
        "location.hash=",
        "href=",
        "href:",
    ] {
        assert!(!app.contains(forbidden), "unexpected URL use: {forbidden}");
    }
}

#[test]
fn the_index_names_the_embedded_same_origin_icon() {
    let index = source("index.html");
    assert!(
        index
            .split('<')
            .filter_map(|text| text.split_once('>'))
            .filter(|(tag, _)| tag.starts_with("link "))
            .map(|(tag, _)| compact(tag))
            .any(|tag| tag.contains(r#"rel="icon""#) && tag.contains(r#"href="/assets/icon.svg""#)),
        "index must link the local desktop icon"
    );
    let served = ae::web::assets::find("/assets/icon.svg").expect("embedded desktop icon");
    assert_eq!(served.content_type.split(';').next(), Some("image/svg+xml"));
    let file = source("icon.svg");
    assert!(file.trim_start().starts_with("<svg"));
    assert_eq!(served.bytes, file.as_bytes());
}

#[path = "web_theme_palette_spec.rs"]
mod web_theme_palette_spec;
