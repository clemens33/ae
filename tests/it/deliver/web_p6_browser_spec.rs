//! Image paste in the composer, driven in the web-smoke Chrome.
//! A synthetic `ClipboardEvent` leaves `clipboardData` null, and an untrusted
//! paste does not insert text, so this fires a bubbling `paste` Event that
//! carries a `DataTransfer`. Text-only pins "not prevented" and no upload.
//! The newline refusal is the note the page already shows.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use super::{Failed, PAGE_WAIT, SEND_WAIT, Tab, Value};

const INIT: &str = r"
(() => {
  const real = window.fetch.bind(window);
  window.__p6 = {pastes: [], sends: []};
  window.fetch = async (url, init) => {
    const path = String(url);
    const answer = await real(url, init);
    if (path.endsWith('/api/paste')) {
      let body = null;
      try { body = await answer.clone().json(); } catch (e) { body = null; }
      window.__p6.pastes.push({status: answer.status, path: body && body.path || '', error: body && body.error || ''});
    } else if (path.endsWith('/api/send') && typeof (init && init.body) === 'string') {
      window.__p6.sends.push(init.body);
    }
    return answer;
  };
  const bytes = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  window.__p6png = new File([bytes], 'shot.png', {type: 'image/png'});
  window.__p6jpeg = new File([Uint8Array.from([0xff, 0xd8, 0xff, 0xd9])], 'shot.jpg', {type: 'image/jpeg'});
  window.__p6paste = (file, text) => {
    const draft = document.querySelector('.composer textarea');
    const data = new DataTransfer();
    if (typeof text === 'string') data.setData('text/plain', text);
    if (file) data.items.add(file);
    const event = new Event('paste', {bubbles: true, cancelable: true});
    Object.defineProperty(event, 'clipboardData', {value: data});
    return !draft.dispatchEvent(event);
  };
})();
";

const BACKSPACE: &str = r"
(() => {
  const draft = document.querySelector('.composer textarea');
  draft.focus();
  draft.setSelectionRange(draft.value.length, draft.value.length);
  draft.dispatchEvent(new KeyboardEvent('keydown', {key: 'Backspace', bubbles: true, cancelable: true}));
})();
";

fn fire(tab: &mut Tab, check: &'static str, script: &str) -> Result<(), Failed> {
    tab.eval(script)
        .map(drop)
        .map_err(|why| Failed::new(check, why))
}

fn hold(tab: &mut Tab, check: &'static str, body: &str, want: &str) -> Result<(), Failed> {
    tab.until(check, body, want, PAGE_WAIT).map(drop)
}

fn clear(tab: &mut Tab) -> Result<(), Failed> {
    fire(
        tab,
        "p6-clear",
        "(() => { const draft = document.querySelector('.composer textarea'); draft.focus(); \
         draft.value = ''; draft.dispatchEvent(new InputEvent('input', {bubbles: true})); })();",
    )?;
    hold(
        tab,
        "p6-cleared",
        "return {ok: box().value === '', saw: box().value};",
        "",
    )
}

fn type_text(tab: &mut Tab, check: &'static str, text: &str) -> Result<(), Failed> {
    clear(tab)?;
    tab.click_selector(check, ".composer textarea")?;
    tab.call("Input.insertText", Value::obj([("text", Value::str(text))]));
    hold(
        tab,
        check,
        "return {ok: box().value === want, saw: box().value};",
        text,
    )
}

fn paste_png(tab: &mut Tab, check: &'static str) -> Result<(), Failed> {
    fire(tab, check, "window.__p6paste(window.__p6png);")
}

fn wait_gone(path: &Path) -> Result<(), Failed> {
    let deadline = Instant::now() + PAGE_WAIT;
    loop {
        match std::fs::metadata(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Failed::new("p6-drop", error.to_string())),
            Ok(_) if Instant::now() >= deadline => {
                return Err(Failed::new(
                    "p6-drop",
                    format!("file stayed {}", path.display()),
                ));
            }
            Ok(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn mode_of(path: &str, root: &Path) -> Result<(), Failed> {
    let path = Path::new(path);
    if path.as_os_str().is_empty() || !path.starts_with(root) {
        return Err(Failed::new("p6-path", path.display().to_string()));
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let shaped = name.starts_with("img-") && name.ends_with(".png");
    if !shaped {
        return Err(Failed::new("p6-path", name.to_owned()));
    }
    let meta =
        std::fs::metadata(path).map_err(|error| Failed::new("p6-mode", error.to_string()))?;
    let mode = meta.permissions().mode() & 0o777;
    if mode != 0o600 {
        return Err(Failed::new(
            "p6-mode",
            format!("{mode:o} {}", path.display()),
        ));
    }
    Ok(())
}

fn still(tab: &mut Tab, out: Option<&Path>) -> Result<(), Failed> {
    let Some(root) = out else {
        return Ok(());
    };
    let dir = root.join("p6-image");
    std::fs::create_dir_all(&dir).map_err(|error| Failed::new("p6-shot", error.to_string()))?;
    tab.shot(Some(&dir), super::CELLS[3], false)
        .map_err(|why| Failed::new("p6-shot", why))
}

/// The P6 stage on the main listener at `listener`, its census included:
/// the pasted JPEG's 400 is the one line it forces.
pub(super) fn check_p6(
    tab: &mut Tab,
    session_dir: &Path,
    base: &str,
    listener: SocketAddr,
    out: Option<&Path>,
) -> Result<(), Failed> {
    let ran = paste(tab, session_dir, base, out);
    super::stage_end(tab, "p6-census", listener, ran)
}

#[allow(
    clippy::too_many_lines,
    reason = "one sequence so the failing step keeps its name"
)]
fn paste(tab: &mut Tab, session_dir: &Path, base: &str, out: Option<&Path>) -> Result<(), Failed> {
    tab.view(super::CELLS[3]);
    tab.call("Page.navigate", Value::obj([("url", Value::str(base))]));
    tab.until("p6-ready", super::READY, "", PAGE_WAIT)
        .map(drop)?;
    fire(tab, "p6-init", INIT)?;

    type_text(tab, "p6-look", "look")?;
    paste_png(tab, "p6-first")?;
    let first = tab.until(
        "p6-first",
        "const row = window.__p6.pastes.at(-1) || {}; \
         return {ok: box().value === 'look [Image #1]' && row.status === 200 && !!row.path, \
         saw: {value: box().value, row}, path: row.path};",
        "",
        PAGE_WAIT,
    )?;
    let path = first.get_str("path").unwrap_or_default().to_owned();
    mode_of(&path, session_dir)?;
    still(tab, out)?;
    hold(
        tab,
        "p6-snap",
        "const draft = box(); \
         const at = draft.value.indexOf('[Image #1]') + 3; \
         draft.focus(); \
         draft.setSelectionRange(at, at); \
         draft.dispatchEvent(new Event('select', {bubbles: true})); \
         return {ok: draft.selectionStart === draft.value.length && draft.selectionEnd === draft.value.length, \
         saw: [draft.selectionStart, draft.value.length]};",
        "",
    )?;

    paste_png(tab, "p6-second")?;
    let second = tab.until(
        "p6-second",
        "const row = window.__p6.pastes.at(-1) || {}; \
         return {ok: box().value === 'look [Image #1] [Image #2]' && row.status === 200, \
         saw: box().value, path: row.path};",
        "",
        PAGE_WAIT,
    )?;
    let dropped = second.get_str("path").unwrap_or_default().to_owned();
    fire(tab, "p6-backspace", BACKSPACE)?;
    hold(
        tab,
        "p6-backspace",
        "const v = box().value; \
         return {ok: v.includes('[Image #1]') && !v.includes('[Image #2]'), saw: v};",
        "",
    )?;
    wait_gone(Path::new(&dropped))?;

    paste_png(tab, "p6-third")?;
    hold(
        tab,
        "p6-third",
        "return {ok: box().value === 'look [Image #1] [Image #2]', saw: box().value};",
        "",
    )?;

    type_text(tab, "p6-middle", "ab")?;
    fire(
        tab,
        "p6-middle",
        "(() => { const draft = document.querySelector('.composer textarea'); draft.focus(); \
         draft.setSelectionRange(1, 1); window.__p6paste(window.__p6png); })();",
    )?;
    hold(
        tab,
        "p6-middle",
        "return {ok: box().value === 'a [Image #1] b', saw: box().value};",
        "",
    )?;

    type_text(tab, "p6-jpeg", "keep")?;
    fire(tab, "p6-jpeg", "window.__p6paste(window.__p6jpeg);")?;
    hold(
        tab,
        "p6-jpeg",
        "const note = document.querySelector('.composer .receipt')?.textContent || ''; \
         return {ok: box().value === 'keep' && note.includes('clipboard image is not a PNG'), \
         saw: {value: box().value, note}};",
        "",
    )?;

    type_text(tab, "p6-both", "x")?;
    fire(
        tab,
        "p6-both",
        "window.__p6paste(window.__p6png, 'http://example.test/a.png');",
    )?;
    hold(
        tab,
        "p6-both",
        "const v = box().value; \
         return {ok: v === 'x [Image #1]' && !v.includes('http://'), saw: v};",
        "",
    )?;

    fire(
        tab,
        "p6-text",
        "window.__p6posts = window.__p6.pastes.length; \
         window.__p6last = window.__p6paste(null, 'hello');",
    )?;
    hold(
        tab,
        "p6-text",
        "return {ok: box().value === 'x [Image #1]' && window.__p6last === false && \
         window.__p6.pastes.length === window.__p6posts, \
         saw: {value: box().value, prevented: window.__p6last, posts: window.__p6.pastes.length}};",
        "",
    )?;
    fire(
        tab,
        "p6-newline",
        "window.__p6posts = window.__p6.pastes.length; \
         window.__p6last = window.__p6paste(null, 'hello\\nworld');",
    )?;
    hold(
        tab,
        "p6-newline",
        "return {ok: window.__p6last === false && box().value === 'x [Image #1]' && \
         window.__p6.pastes.length === window.__p6posts, \
         saw: {value: box().value, prevented: window.__p6last, posts: window.__p6.pastes.length}};",
        "",
    )?;

    fire(
        tab,
        "p6-over",
        "window.__p6posts = window.__p6.pastes.length; \
         window.__p6big = new File([new Uint8Array(20 * 1024 * 1024 + 1)], 'big.png', {type: 'image/png'}); \
         window.__p6paste(window.__p6big);",
    )?;
    hold(
        tab,
        "p6-over",
        "const note = document.querySelector('.composer .receipt')?.textContent || ''; \
         return {ok: note.includes('clipboard image over 20 MiB') && box().value === 'x [Image #1]' && \
         window.__p6.pastes.length === window.__p6posts, saw: {note, value: box().value, \
         posts: window.__p6.pastes.length}};",
        "",
    )?;

    clear(tab)?;
    for n in 1..=32 {
        paste_png(tab, "p6-slots")?;
        let want = n.to_string();
        hold(
            tab,
            "p6-slots",
            "const labels = box().value.match(/\\[Image #\\d+\\]/g) || []; \
             return {ok: labels.length === Number(want) && labels.at(-1) === '[Image #' + want + ']', \
             saw: String(labels.length) + ':' + (labels.at(-1) || '')};",
            &want,
        )?;
    }
    fire(
        tab,
        "p6-33",
        "window.__p6posts = window.__p6.pastes.length; window.__p6paste(window.__p6png);",
    )?;
    hold(
        tab,
        "p6-33",
        "const note = document.querySelector('.composer .receipt')?.textContent || ''; \
         const labels = box().value.match(/\\[Image #\\d+\\]/g) || []; \
         return {ok: note.includes('draft already holds 32 attachments') && labels.length === 32 && \
         !box().value.includes('[Image #33]') && window.__p6.pastes.length === window.__p6posts, \
         saw: {note, n: labels.length, posts: window.__p6.pastes.length}};",
        "",
    )?;

    type_text(tab, "p6-steal", "[Image #1] ")?;
    paste_png(tab, "p6-steal")?;
    hold(
        tab,
        "p6-steal-draft",
        "const labels = box().value.match(/\\[Image #\\d+\\]/g) || []; \
         return {ok: labels.length === 2 && box().value === '[Image #1] [Image #1]', saw: box().value};",
        "",
    )?;
    tab.click_selector("p6-send", ".composer button.send")?;
    let sent = tab.until(
        "p6-send",
        "const raw = window.__p6.sends.at(-1) || ''; \
         let text = ''; \
         try { text = JSON.parse(raw).text || ''; } catch (e) { text = ''; } \
         const plainAt = text.search(/\\[Image #\\d+\\]/); \
         const wireAt = text.search(/\\[Image #\\d+: \"/); \
         const path = (window.__p6.pastes.at(-1) || {}).path || ''; \
         const exact = '[Image #1] [Image #1: \"' + path + '\"]'; \
         const bubbles = [...document.querySelectorAll('.msg.you .bub')].map((n) => n.textContent); \
         const leaked = bubbles.some((t) => path && t.includes(path)); \
         const hit = bubbles.some((t) => t.includes('[Image #1]')); \
         return {ok: text === exact && plainAt !== -1 && wireAt > plainAt && hit && !leaked, \
         saw: {text, exact, hit, leaked}, path};",
        "",
        SEND_WAIT,
    )?;
    let sent_path = sent.get_str("path").unwrap_or_default().to_owned();
    mode_of(&sent_path, session_dir)?;
    if !Path::new(&sent_path).is_file() {
        return Err(Failed::new("p6-kept", sent_path));
    }
    super::ok("p6-image", super::CELLS[3]);
    Ok(())
}
