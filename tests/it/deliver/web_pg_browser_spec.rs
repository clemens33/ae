//! Slice G browser acceptance: attach an image with the button or by drag and
//! drop, from the owner words.
//!
//! One live listener on a smoke rig of its own, one headless Chrome tab. The
//! picker path is a real pointer click on the control, with the file input
//! filled through the `DevTools` protocol; the drop path is an injected drag that
//! carries real files. Every upload is read at the listener: the request body
//! must be a PNG (its signature, decode, size and first pixel are checked in
//! the page), and the saved file must be a 0600 `img-*.png` under the session's
//! `messages/`. The PNG is byte-identical to the file; JPEG, GIF and `WebP`
//! are converted, and the GIF fixture's first frame is red, so a second frame
//! would fail. A text drag keeps the browser's own insertion, a file dropped outside
//! the composer does not navigate, and without a route the control is disabled.
//!
//! The shared attach cap and the paste notes are pinned by
//! `web_p6_browser_spec`; this stage proves that pick and drop share that one
//! list by numbering the labels across both paths.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use ae::json::Value;

use super::{Cell, Checked, Failed, PAGE_WAIT, READY, Rig, Tab, ok, smoke_rig, start_listener};

const CONTROL: &str = "[data-action=attach]";
const BAR: &str = "[data-role=composer-bar]";
const INPUT: &str = "[data-role=attach-input]";
const FORM: &str = "form.composer";
const STREAM: &str = ".stream";
const TEXTAREA: &str = ".composer textarea";
const WIDE: Cell = Cell {
    width: 1440,
    height: 900,
    dark: true,
};
const PHONE: Cell = Cell {
    width: 360,
    height: 740,
    dark: false,
};
const SHOT_DARK: Cell = Cell {
    width: 1588,
    height: 671,
    dark: true,
};
const SHOT_LIGHT: Cell = Cell {
    width: 1588,
    height: 671,
    dark: false,
};
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const ACCEPT: &str = "image/gif,image/jpeg,image/png,image/webp";
const LIMIT: usize = 20 * 1024 * 1024;

/// A 2x1 PNG, red then blue.
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR42mP4z8AAQv8BD/kD/Zh51wAAAAAASUVORK5CYII=";
/// A 2x1 JPEG of the same pixels.
const JPEG_B64: &str = "/9j/4AAQSkZJRgABAQAASABIAAD/4QBMRXhpZgAATU0AKgAAAAgAAYdpAAQAAAABAAAAGgAAAAAAA6ABAAMAAAABAAEAAKACAAQAAAABAAAAAqADAAQAAAABAAAAAQAAAAD/7QA4UGhvdG9zaG9wIDMuMAA4QklNBAQAAAAAAAA4QklNBCUAAAAAABDUHYzZjwCyBOmACZjs+EJ+/8AAEQgAAQACAwEiAAIRAQMRAf/EAB8AAAEFAQEBAQEBAAAAAAAAAAABAgMEBQYHCAkKC//EALUQAAIBAwMCBAMFBQQEAAABfQECAwAEEQUSITFBBhNRYQcicRQygZGhCCNCscEVUtHwJDNicoIJChYXGBkaJSYnKCkqNDU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6g4SFhoeIiYqSk5SVlpeYmZqio6Slpqeoqaqys7S1tre4ubrCw8TFxsfIycrS09TV1tfY2drh4uPk5ebn6Onq8fLz9PX29/j5+v/EAB8BAAMBAQEBAQEBAQEAAAAAAAABAgMEBQYHCAkKC//EALURAAIBAgQEAwQHBQQEAAECdwABAgMRBAUhMQYSQVEHYXETIjKBCBRCkaGxwQkjM1LwFWJy0QoWJDThJfEXGBkaJicoKSo1Njc4OTpDREVGR0hJSlNUVVZXWFlaY2RlZmdoaWpzdHV2d3h5eoKDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uLj5OXm5+jp6vLz9PX29/j5+v/bAEMAAgICAgICAwICAwUDAwMFBgUFBQUGCAYGBgYGCAoICAgICAgKCgoKCgoKCgwMDAwMDA4ODg4ODw8PDw8PDw8PD//bAEMBAgICBAQEBwQEBxALCQsQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEP/dAAQAAf/aAAwDAQACEQMRAD8A/IvxD/yH9S/6+Zv/AEM1j1seIf8AkP6l/wBfM3/oZrHr+qD+1D//2Q==";
/// A 1x1 GIF whose first frame is red and whose second frame is blue.
const GIF_B64: &str = "R0lGODlhAQABAAAAACH5BAQKAAAALAAAAAABAAEAgP8AAAAAAAICRAEAIfkEBAoAAAAsAAAAAAEAAQCAAAD/AAAAAgJEAQA7";
/// A 2x1 `WebP` of the PNG's pixels.
const WEBP_B64: &str = "UklGRgACAABXRUJQVlA4WAoAAAAgAAAAAQAAAAAASUNDUMgBAAAAAAHIAAAAAAQwAABtbnRyUkdCIFhZWiAH4AABAAEAAAAAAABhY3NwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAQAA9tYAAQAAAADTLQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAlkZXNjAAAA8AAAACRyWFlaAAABFAAAABRnWFlaAAABKAAAABRiWFlaAAABPAAAABR3dHB0AAABUAAAABRyVFJDAAABZAAAAChnVFJDAAABZAAAAChiVFJDAAABZAAAAChjcHJ0AAABjAAAADxtbHVjAAAAAAAAAAEAAAAMZW5VUwAAAAgAAAAcAHMAUgBHAEJYWVogAAAAAAAAb6IAADj1AAADkFhZWiAAAAAAAABimQAAt4UAABjaWFlaIAAAAAAAACSgAAAPhAAAts9YWVogAAAAAAAA9tYAAQAAAADTLXBhcmEAAAAAAAQAAAACZmYAAPKnAAANWQAAE9AAAApbAAAAAAAAAABtbHVjAAAAAAAAAAEAAAAMZW5VUwAAACAAAAAcAEcAbwBvAGcAbABlACAASQBuAGMALgAgADIAMAAxADZWUDhMEQAAAC8BAAAADxDzv//zHw4yov8BAA==";

/// The files one run writes for the picker, the drop, the refusals and the
/// exact-bytes check.
struct Fixtures {
    png: PathBuf,
    jpeg: PathBuf,
    webp: PathBuf,
    gif: PathBuf,
    big: PathBuf,
    text: PathBuf,
}

fn fixtures(rig: &Rig) -> Result<Fixtures, Failed> {
    let dir = rig.scratch.join("pg-attach");
    std::fs::create_dir_all(&dir).map_err(|error| Failed::new("pg-fixture", error.to_string()))?;
    let write = |name: &str, bytes: &[u8]| -> Result<PathBuf, Failed> {
        let path = dir.join(name);
        std::fs::write(&path, bytes)
            .map_err(|error| Failed::new("pg-fixture", format!("{}: {error}", path.display())))?;
        Ok(path)
    };
    let png = write("pg-plain.png", &super::base64_decode(PNG_B64))?;
    let jpeg = write("pg-photo.jpg", &super::base64_decode(JPEG_B64))?;
    let webp = write("pg-shot.webp", &super::base64_decode(WEBP_B64))?;
    let gif = write("pg-anim.gif", &super::base64_decode(GIF_B64))?;
    let mut big = Vec::with_capacity(LIMIT + PNG_MAGIC.len());
    big.extend_from_slice(PNG_MAGIC);
    big.resize(LIMIT + PNG_MAGIC.len(), 0);
    let big = write("pg-big.png", &big)?;
    let text = write("notes.txt", b"not an image\n")?;
    Ok(Fixtures {
        png,
        jpeg,
        webp,
        gif,
        big,
        text,
    })
}

/// The page-side record of every paste, the attach input's prototype click,
/// and the bar's computed drop look.
const INIT: &str = r"
(() => {
  const real = window.fetch.bind(window);
  window.__pg = {posts: [], picks: []};
  window.__pg.style = () => {
    const bar = document.querySelector('.composer .bar');
    if (!bar) return '';
    const s = getComputedStyle(bar);
    return [s.borderStyle, s.borderColor, s.backgroundColor, s.boxShadow].join('|');
  };
  window.fetch = async (url, init) => {
    const answer = await real(url, init);
    if (String(url).endsWith('/api/paste')) {
      let body = null;
      try { body = await answer.clone().json(); } catch (error) { body = null; }
      let probe = null;
      if (init && init.body && typeof init.body.arrayBuffer === 'function') {
        try {
          const bytes = new Uint8Array(await init.body.arrayBuffer());
          const sig = [...bytes.slice(0, 8)].map((b) => b.toString(16).padStart(2, '0')).join('');
          const bitmap = await createImageBitmap(new Blob([bytes], {type: 'image/png'}));
          const w = bitmap.width;
          const h = bitmap.height;
          const canvas = document.createElement('canvas');
          canvas.width = w;
          canvas.height = h;
          const draw = canvas.getContext('2d');
          draw.drawImage(bitmap, 0, 0);
          const pixel = [...draw.getImageData(0, 0, 1, 1).data];
          bitmap.close();
          probe = {sig, w, h, pixel};
        } catch (error) { probe = {sig: '', w: 0, h: 0, pixel: [], error: String(error)}; }
      }
      window.__pg.posts.push({status: answer.status, path: (body && body.path) || '',
        error: (body && body.error) || '', probe});
    }
    return answer;
  };
  const click = HTMLElement.prototype.click;
  HTMLElement.prototype.click = function () {
    if (this.matches('[data-role=attach-input]')) {
      window.__pg.picks.push('click');
      return undefined;
    }
    return click.call(this);
  };
  if (HTMLInputElement.prototype.showPicker) {
    const pick = HTMLInputElement.prototype.showPicker;
    HTMLInputElement.prototype.showPicker = function () {
      if (this.matches('[data-role=attach-input]')) {
        window.__pg.picks.push('showPicker');
        return undefined;
      }
      return pick.call(this);
    };
  }
})()
";

const POINT: &str = r"
const node = document.querySelector(want);
if (!node) return {ok: false, saw: 'no ' + want};
const r = node.getBoundingClientRect();
return {ok: r.width > 0 && r.height > 0, x: Math.round(r.left + r.width / 2),
  y: Math.round(r.top + r.height / 2), saw: [r.left, r.top, r.width, r.height]};
";

/// A point in the form's own left padding, outside the bar: the wider target
/// the plan chose for a near miss.
const FORM_EDGE: &str = r"
const form = document.querySelector(want);
const bar = form && form.querySelector('[data-role=composer-bar]');
if (!form || !bar) return {ok: false, saw: 'no form'};
const f = form.getBoundingClientRect();
const b = bar.getBoundingClientRect();
return {ok: b.left - f.left > 8, x: Math.round(f.left + 5),
  y: Math.round((b.top + b.bottom) / 2),
  saw: {form: [f.left, f.top, f.right, f.bottom], bar: [b.left, b.top, b.right, b.bottom]}};
";

const LOOK: &str = r"
const bar = document.querySelector('[data-role=composer-bar]');
const control = document.querySelector('[data-action=attach]');
const input = document.querySelector('[data-role=attach-input]');
const accepts = input ? input.accept.split(',').map((one) => one.trim()).sort().join(',') : '';
return {ok: !!bar && !!control && !!input && bar.contains(control) &&
  control.tagName === 'BUTTON' && control.type === 'button' &&
  control.getAttribute('aria-label') === 'Attach image' && control.disabled === false &&
  input.type === 'file' && input.multiple === true &&
  input.getClientRects().length === 0 && accepts === want,
  saw: {bar: !!bar, control: control && [control.tagName, control.type, control.disabled,
  control.getAttribute('aria-label')], input: input && [input.type, input.multiple,
  input.getClientRects().length, accepts]}};
";

const CHIP: &str = r"
const chip = document.querySelector('[data-role=tag-chip][data-slug=smoke]');
return {ok: !!chip, saw: !!chip};
";

/// R2 with the control: the draft over the bar's full width, and the chip,
/// the attach control and Send on the row under it, in that left-to-right
/// order, sharing one centre.
const GEOMETRY: &str = r"
const form = document.querySelector('.composer');
const bar = form && form.querySelector('[data-role=composer-bar]');
const field = form && form.querySelector('textarea');
const chip = form && form.querySelector('[data-role=tag-chip]');
const control = form && form.querySelector('[data-action=attach]');
const send = form && form.querySelector('button.send');
const box = (node) => node && node.getBoundingClientRect();
const b = box(bar), f = box(field), c = box(chip), a = box(control), s = box(send);
if (![b, f, c, a, s].every((r) => r && r.width > 0 && r.height > 0)) {
  return {ok: false, saw: {bar: b, field: f, chip: c, attach: a, send: s}};
}
const centre = (r) => (r.top + r.bottom) / 2;
const inside = (r) => r.left >= b.left - 1 && r.right <= b.right + 1 &&
  r.top >= b.top - 1 && r.bottom <= b.bottom + 1;
return {ok: [f, c, a, s].every(inside) && f.left <= b.left + 9 && f.right >= b.right - 9 &&
  c.top >= f.bottom - 1 && a.top >= f.bottom - 1 && s.top >= f.bottom - 1 &&
  c.left <= b.left + 9 && c.right <= a.left + 1 && a.right <= s.left + 1 &&
  Math.abs(centre(c) - centre(s)) <= 2 && Math.abs(centre(a) - centre(s)) <= 2 &&
  s.right >= b.right - 12,
  saw: {bar: b, field: f, chip: c, attach: a, send: s}};
";

const PHONE_GEOMETRY: &str = r"
const form = document.querySelector('.composer');
const bar = form && form.querySelector('[data-role=composer-bar]');
const field = form && form.querySelector('textarea');
const control = form && form.querySelector('[data-action=attach]');
const send = form && form.querySelector('button.send');
const box = (node) => node && node.getBoundingClientRect();
const b = box(bar), f = box(field), a = box(control), s = box(send);
if (![b, f, a, s].every((r) => r && r.width > 0 && r.height > 0)) {
  return {ok: false, saw: {bar: b, field: f, attach: a, send: s}};
}
const inside = (r) => r.left >= b.left - 1 && r.right <= b.right + 1 &&
  r.top >= b.top - 1 && r.bottom <= b.bottom + 1;
return {ok: innerWidth === 360 && document.documentElement.scrollWidth <= innerWidth &&
  [f, a, s].every(inside) && f.width > 0 && f.right <= a.left + 1 && a.right <= s.left + 1,
  saw: {width: innerWidth, scroll: document.documentElement.scrollWidth, bar: b, field: f,
    attach: a, send: s}};
";

const CARET: &str = r"
const field = document.querySelector('.composer textarea');
if (!field) return {ok: false, saw: 'no field'};
field.focus();
field.value = 'az';
field.dispatchEvent(new InputEvent('input', {bubbles: true}));
field.setSelectionRange(1, 1);
return {ok: field.value === 'az' && field.selectionStart === 1, saw: field.value};
";

/// Put the caret before the last character of the expected draft, so the drops
/// continue the numbering the picker left.
const SET_CARET: &str = r"
const field = document.querySelector('.composer textarea');
if (!field || field.value !== want) return {ok: false, saw: field && field.value};
const at = field.value.length - 1;
field.focus();
field.setSelectionRange(at, at);
return {ok: field.selectionStart === at, saw: field.value};
";

const CLEAR: &str = r"
const field = document.querySelector('.composer textarea');
if (!field) return {ok: false, saw: 'no field'};
field.focus();
field.value = '';
field.dispatchEvent(new InputEvent('input', {bubbles: true}));
return {ok: field.value === '', saw: field.value};
";

const SET_TEXT: &str = r"
const field = document.querySelector('.composer textarea');
if (!field) return {ok: false, saw: 'no field'};
field.focus();
field.value = want;
field.dispatchEvent(new InputEvent('input', {bubbles: true}));
return {ok: field.value === want, saw: field.value};
";

const PICKED: &str = r"
const control = document.querySelector('[data-action=attach]');
const picks = (window.__pg && window.__pg.picks) || [];
return {ok: !!control && control.disabled === false && picks.length === 1 &&
  (picks[0] === 'click' || picks[0] === 'showPicker'),
  saw: {picks, disabled: control && control.disabled}};
";

/// The picker's four labels, in file order, the draft focused again, and the
/// input reset so the same file can be chosen again.
const PICKED_LABELS: &str = r"
const posts = (window.__pg && window.__pg.posts) || [];
const labels = (box().value.match(/\[Image #\d+\]/g) || []);
const input = document.querySelector('[data-role=attach-input]');
return {ok: box().value === want && labels.length === 4 && posts.length === 4 &&
  document.activeElement === box() && !!input && input.value === '',
  saw: {value: box().value, labels, posts: posts.length,
    active: document.activeElement === box(), input: input && input.value}};
";

/// The drop's labels, in order, with the draft focused after the batch.
const DROP_LABELS: &str = r"
const posts = (window.__pg && window.__pg.posts) || [];
const labels = (box().value.match(/\[Image #\d+\]/g) || []);
return {ok: box().value === want && document.activeElement === box(),
  saw: {value: box().value, labels, posts: posts.length,
  active: document.activeElement === box()}};
";

/// Every paste answer: 200, a saved absolute path and a PNG body that decodes
/// at the size the converted image should have; a red first pixel where the
/// fixture is red.
const POSTS: &str = r"
const wants = JSON.parse(want);
const posts = (window.__pg && window.__pg.posts) || [];
const magic = '89504e470d0a1a0a';
const ok = posts.length === wants.length && posts.every((post, at) => {
  const probe = post.probe;
  const one = wants[at];
  return post.status === 200 && post.path.startsWith('/') && !!probe &&
    probe.sig === magic && probe.w === one.w && probe.h === one.h &&
    (!one.red || (probe.pixel[0] > 200 && probe.pixel[1] < 60 && probe.pixel[2] < 60));
});
return {ok, saw: posts};
";

const DROP_STATE: &str = r"
const state = document.querySelector('form.composer[data-drop]');
return {ok: !!state && window.__pg.style() !== window.__pg.rest,
  saw: {state: !!state, now: window.__pg.style(), rest: window.__pg.rest}};
";

const DROP_LEFT: &str = r"
const state = document.querySelector('form.composer[data-drop]');
return {ok: !state && window.__pg.style() === window.__pg.rest,
  saw: {state: !!state, now: window.__pg.style(), rest: window.__pg.rest}};
";

const NOTE_LIMIT: &str = r"
const note = (document.querySelector('.composer .receipt') || {}).textContent || '';
const posts = (window.__pg && window.__pg.posts) || [];
return {ok: box().value === 'keep' && note.includes(want) && posts.length === 0,
  saw: {note, posts: posts.length, value: box().value}};
";

const NOTE_NAME: &str = r"
const note = (document.querySelector('.composer .receipt') || {}).textContent || '';
const posts = (window.__pg && window.__pg.posts) || [];
return {ok: box().value === 'keep' && note.includes('notes.txt') && note.includes(want) &&
  posts.length === 0, saw: {note, posts: posts.length, value: box().value}};
";

const TEXT_PLAIN: &str = r"
const value = box().value;
const posts = (window.__pg && window.__pg.posts) || [];
const labels = (value.match(/\[Image #\d+\]/g) || []);
return {ok: value === 'hello' && posts.length === 0 && labels.length === 0 &&
  !document.querySelector('form.composer[data-drop]'),
  saw: {value, posts: posts.length, labels, state: !!document.querySelector('form.composer[data-drop]')}};
";

/// A file dropped on the stream is cancelled by the page-wide guard: the tab
/// does not navigate to the file, and nothing is uploaded or labelled.
const GUARD: &str = r"
await new Promise((resolve) => setTimeout(resolve, 800));
const field = document.querySelector('.composer textarea');
const posts = (window.__pg && window.__pg.posts) || [];
const labels = field ? (field.value.match(/\[Image #\d+\]/g) || []) : [];
return {ok: location.protocol === 'http:' && !!field && field.value === 'guard' &&
  posts.length === 0 && labels.length === 0,
  saw: {href: location.href, field: field && field.value, posts: posts.length, labels}};
";

const OFF: &str = r"
const control = document.querySelector('[data-action=attach]');
const send = document.querySelector('.composer .send');
const field = document.querySelector('.composer textarea');
return {ok: !!control && !!send && !!field && field.placeholder === want &&
  control.disabled === true && send.disabled === true,
  saw: {placeholder: field && field.placeholder, control: control && control.disabled,
    send: send && send.disabled}};
";

const OFF_STILL: &str = r"
const control = document.querySelector('[data-action=attach]');
const send = document.querySelector('.composer .send');
const field = document.querySelector('.composer textarea');
return {ok: !!control && !!send && !!field && field.value === 'x' &&
  control.disabled === true && send.disabled === true,
  saw: {value: field && field.value, control: control && control.disabled,
    send: send && send.disabled}};
";

const OFF_CLICK: &str = r"
const picks = (window.__pg && window.__pg.picks) || [];
const posts = (window.__pg && window.__pg.posts) || [];
const labels = (box().value.match(/\[Image #\d+\]/g) || []);
return {ok: picks.length === 0 && posts.length === 0 && labels.length === 0 && box().value === 'x',
  saw: {picks, posts: posts.length, labels, value: box().value}};
";

fn run(tab: &mut Tab, check: &'static str, script: &str) -> Checked {
    tab.eval(script)
        .map(drop)
        .map_err(|why| Failed::new(check, why))
}

fn point(tab: &mut Tab, check: &'static str, selector: &str) -> Result<(i64, i64), Failed> {
    let seen = tab.verdict(check, POINT, selector)?;
    let x = match seen.get("x") {
        Some(Value::Num(value)) => *value,
        _ => return Err(Failed::new(check, format!("no x for {selector}"))),
    };
    let y = match seen.get("y") {
        Some(Value::Num(value)) => *value,
        _ => return Err(Failed::new(check, format!("no y for {selector}"))),
    };
    Ok((x, y))
}

fn form_edge(tab: &mut Tab, check: &'static str) -> Result<(i64, i64), Failed> {
    let seen = tab.verdict(check, FORM_EDGE, FORM)?;
    let x = match seen.get("x") {
        Some(Value::Num(value)) => *value,
        _ => return Err(Failed::new(check, "no edge x".to_owned())),
    };
    let y = match seen.get("y") {
        Some(Value::Num(value)) => *value,
        _ => return Err(Failed::new(check, "no edge y".to_owned())),
    };
    Ok((x, y))
}

fn drag(
    tab: &mut Tab,
    check: &'static str,
    kind: &'static str,
    (x, y): (i64, i64),
    data: &Value,
) -> Checked {
    tab.try_call(
        "Input.dispatchDragEvent",
        Value::obj([
            ("type", Value::str(kind)),
            ("x", Value::Num(x)),
            ("y", Value::Num(y)),
            ("data", data.clone()),
        ]),
    )
    .map(drop)
    .map_err(|why| Failed::new(check, why))
}

fn file_drag(path: &Path, mime: &str) -> Value {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    Value::obj([
        (
            "items",
            Value::Arr(vec![Value::obj([
                ("mimeType", Value::str(mime)),
                ("data", Value::str("")),
                ("title", Value::str(name)),
                ("baseURL", Value::str("")),
            ])]),
        ),
        (
            "files",
            Value::Arr(vec![Value::str(path.to_string_lossy().into_owned())]),
        ),
        ("dragOperationsMask", Value::Num(1)),
    ])
}

fn text_drag() -> Value {
    Value::obj([
        (
            "items",
            Value::Arr(vec![Value::obj([
                ("mimeType", Value::str("text/plain")),
                ("data", Value::str("hello")),
                ("title", Value::str("")),
                ("baseURL", Value::str("")),
            ])]),
        ),
        ("files", Value::Arr(Vec::new())),
        ("dragOperationsMask", Value::Num(1)),
    ])
}

fn set_files(tab: &mut Tab, check: &'static str, files: &[PathBuf]) -> Checked {
    let expression = format!("document.querySelector({})", Value::str(INPUT).render());
    let object = tab
        .try_call(
            "Runtime.evaluate",
            Value::obj([
                ("expression", Value::str(expression)),
                ("objectGroup", Value::str("pg")),
            ]),
        )
        .map_err(|why| Failed::new(check, why))?;
    let id = object
        .get("result")
        .and_then(|result| result.get_str("objectId"))
        .ok_or_else(|| Failed::new(check, "no attach input in the page".to_owned()))?;
    let list = files
        .iter()
        .map(|path| Value::str(path.to_string_lossy().into_owned()))
        .collect();
    tab.try_call(
        "DOM.setFileInputFiles",
        Value::obj([("files", Value::Arr(list)), ("objectId", Value::str(id))]),
    )
    .map(drop)
    .map_err(|why| Failed::new(check, why))
}

fn post_want(width: i64, height: i64, red: bool) -> Value {
    Value::obj([
        ("w", Value::Num(width)),
        ("h", Value::Num(height)),
        ("red", Value::Bool(red)),
    ])
}

/// The saved images of the last answered pastes: every one an absolute path
/// under the session, an `img-*.png` name, mode 0600 and a PNG.
fn kept(
    tab: &mut Tab,
    check: &'static str,
    root: &Path,
    count: usize,
) -> Result<Vec<PathBuf>, Failed> {
    let seen = tab
        .eval("window.__pg.posts")
        .map_err(|why| Failed::new(check, why))?;
    let Value::Arr(items) = seen else {
        return Err(Failed::new(check, "the posts are not a list".to_owned()));
    };
    if items.len() != count {
        return Err(Failed::new(
            check,
            format!("{} posts, want {count}", items.len()),
        ));
    }
    let mut paths = Vec::with_capacity(count);
    for item in &items {
        let path = item.get_str("path").unwrap_or_default();
        if path.is_empty() {
            return Err(Failed::new(check, "no saved path".to_owned()));
        }
        let path = PathBuf::from(path);
        if !path.starts_with(root) {
            return Err(Failed::new(
                check,
                format!("{} is outside the session", path.display()),
            ));
        }
        let named = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let image = named.starts_with("img-")
            && path.extension().and_then(|ext| ext.to_str()) == Some("png");
        if !image {
            return Err(Failed::new(check, format!("bad image name {named}")));
        }
        let meta = std::fs::metadata(&path)
            .map_err(|error| Failed::new(check, format!("{}: {error}", path.display())))?;
        if meta.permissions().mode() & 0o777 != 0o600 {
            return Err(Failed::new(
                check,
                format!("{} is not 0600", path.display()),
            ));
        }
        let bytes = std::fs::read(&path)
            .map_err(|error| Failed::new(check, format!("{}: {error}", path.display())))?;
        if !bytes.starts_with(PNG_MAGIC) {
            return Err(Failed::new(
                check,
                format!("{} is not a PNG", path.display()),
            ));
        }
        paths.push(path);
    }
    Ok(paths)
}

fn as_written(path: &Path, check: &'static str) -> Result<Vec<u8>, Failed> {
    std::fs::read(path).map_err(|error| Failed::new(check, format!("{}: {error}", path.display())))
}

fn look(tab: &mut Tab) -> Checked {
    tab.holds("pg-look", LOOK, ACCEPT)
}

fn geometry(tab: &mut Tab) -> Checked {
    const CHECK: &str = "pg-geometry";
    tab.click_selector(CHECK, "[data-role=side-row][data-slug=smoke]")?;
    tab.until(CHECK, CHIP, "", PAGE_WAIT).map(drop)?;
    tab.holds(CHECK, GEOMETRY, "")
}

fn phone(tab: &mut Tab) -> Checked {
    tab.view(PHONE);
    let result = tab.holds("pg-phone", PHONE_GEOMETRY, "");
    tab.view(WIDE);
    result
}

/// The control's look, then both paths with the same fixtures: four files
/// through the picker and three through real drags, all sharing one label
/// list, then the saved images at the listener.
fn picker(tab: &mut Tab, fixtures: &Fixtures, rig: &Rig) -> Checked {
    const CHECK: &str = "pg-picker";
    tab.holds("pg-caret", CARET, "")?;
    run(
        tab,
        CHECK,
        "window.__pg.picks.length = 0; window.__pg.posts.length = 0;",
    )?;
    tab.click_selector(CHECK, CONTROL)?;
    tab.holds("pg-picked", PICKED, "")?;
    set_files(
        tab,
        "pg-files",
        &[
            fixtures.png.clone(),
            fixtures.jpeg.clone(),
            fixtures.webp.clone(),
            fixtures.gif.clone(),
        ],
    )?;
    tab.until(
        "pg-labels",
        PICKED_LABELS,
        "a [Image #1] [Image #2] [Image #3] [Image #4] z",
        PAGE_WAIT,
    )?;
    let wants = Value::Arr(vec![
        post_want(2, 1, false),
        post_want(2, 1, false),
        post_want(2, 1, true),
        post_want(1, 1, true),
    ]);
    tab.holds("pg-posts", POSTS, &wants.render())?;
    let paths = kept(tab, "pg-saved", &rig.dir, 4)?;
    let source = as_written(&fixtures.png, "pg-as-is")?;
    let saved = as_written(
        paths
            .first()
            .ok_or_else(|| Failed::new("pg-as-is", "no first saved image".to_owned()))?,
        "pg-as-is",
    )?;
    if saved != source {
        return Err(Failed::new("pg-as-is", "the PNG did not go up as it is"));
    }
    Ok(())
}

fn drop_files(tab: &mut Tab, fixtures: &Fixtures, rig: &Rig) -> Checked {
    const CHECK: &str = "pg-drop";
    tab.holds(
        "pg-caret",
        SET_CARET,
        "a [Image #1] [Image #2] [Image #3] [Image #4] z",
    )?;
    run(
        tab,
        CHECK,
        "window.__pg.posts.length = 0; window.__pg.rest = window.__pg.style();",
    )?;
    let bar = point(tab, CHECK, BAR)?;
    let edge = form_edge(tab, CHECK)?;
    let stream = point(tab, CHECK, STREAM)?;
    let png = file_drag(&fixtures.png, "image/png");
    drag(tab, CHECK, "dragEnter", bar, &png)?;
    drag(tab, CHECK, "dragOver", bar, &png)?;
    tab.holds("pg-drop-state", DROP_STATE, "")?;
    drag(tab, CHECK, "dragEnter", stream, &png)?;
    drag(tab, CHECK, "dragOver", stream, &png)?;
    tab.holds("pg-drop-left", DROP_LEFT, "")?;
    drag(tab, CHECK, "dragEnter", edge, &png)?;
    drag(tab, CHECK, "dragOver", edge, &png)?;
    drag(tab, CHECK, "drop", edge, &png)?;
    tab.until(
        "pg-drop-one",
        DROP_LABELS,
        "a [Image #1] [Image #2] [Image #3] [Image #4] [Image #5] z",
        PAGE_WAIT,
    )?;
    let jpeg = file_drag(&fixtures.jpeg, "image/jpeg");
    for kind in ["dragEnter", "dragOver", "drop"] {
        drag(tab, CHECK, kind, bar, &jpeg)?;
    }
    tab.until(
        "pg-drop-two",
        DROP_LABELS,
        "a [Image #1] [Image #2] [Image #3] [Image #4] [Image #5] [Image #6] z",
        PAGE_WAIT,
    )?;
    let webp = file_drag(&fixtures.webp, "image/webp");
    for kind in ["dragEnter", "dragOver", "drop"] {
        drag(tab, CHECK, kind, bar, &webp)?;
    }
    tab.until(
        "pg-drop-three",
        DROP_LABELS,
        "a [Image #1] [Image #2] [Image #3] [Image #4] [Image #5] [Image #6] [Image #7] z",
        PAGE_WAIT,
    )?;
    let wants = Value::Arr(vec![
        post_want(2, 1, false),
        post_want(2, 1, false),
        post_want(2, 1, true),
    ]);
    tab.holds("pg-drop-posts", POSTS, &wants.render())?;
    let paths = kept(tab, "pg-drop-saved", &rig.dir, 3)?;
    let source = as_written(&fixtures.png, "pg-drop-as-is")?;
    let saved = as_written(
        paths
            .first()
            .ok_or_else(|| Failed::new("pg-drop-as-is", "no first saved image".to_owned()))?,
        "pg-drop-as-is",
    )?;
    if saved != source {
        return Err(Failed::new(
            "pg-drop-as-is",
            "the dropped PNG did not go up as it is",
        ));
    }
    Ok(())
}

fn refuse(tab: &mut Tab, fixtures: &Fixtures) -> Checked {
    const CHECK: &str = "pg-refuse";
    tab.holds("pg-keep", SET_TEXT, "keep")?;
    run(tab, CHECK, "window.__pg.posts.length = 0;")?;
    set_files(tab, CHECK, std::slice::from_ref(&fixtures.big))?;
    tab.until("pg-big", NOTE_LIMIT, "20 MiB", PAGE_WAIT)?;
    set_files(tab, CHECK, std::slice::from_ref(&fixtures.text))?;
    tab.until(
        "pg-text-file",
        NOTE_NAME,
        "PNG, JPEG, GIF or WebP",
        PAGE_WAIT,
    )?;
    set_files(tab, CHECK, std::slice::from_ref(&fixtures.big))?;
    tab.until("pg-big-again", NOTE_LIMIT, "20 MiB", PAGE_WAIT)?;
    let bar = point(tab, CHECK, BAR)?;
    let text = file_drag(&fixtures.text, "text/plain");
    for kind in ["dragEnter", "dragOver", "drop"] {
        drag(tab, CHECK, kind, bar, &text)?;
    }
    tab.until(
        "pg-text-drop",
        NOTE_NAME,
        "PNG, JPEG, GIF or WebP",
        PAGE_WAIT,
    )?;
    tab.holds("pg-clear", CLEAR, "")?;
    let field = point(tab, CHECK, TEXTAREA)?;
    let plain = text_drag();
    drag(tab, CHECK, "dragEnter", field, &plain)?;
    drag(tab, CHECK, "dragOver", field, &plain)?;
    tab.holds(
        "pg-text-off",
        "return {ok: !document.querySelector('form.composer[data-drop]'), \
         saw: !!document.querySelector('form.composer[data-drop]')};",
        "",
    )?;
    drag(tab, CHECK, "drop", field, &plain)?;
    tab.until("pg-text-plain", TEXT_PLAIN, "", PAGE_WAIT)?;
    Ok(())
}

fn guard(tab: &mut Tab, fixtures: &Fixtures) -> Checked {
    const CHECK: &str = "pg-guard";
    tab.holds("pg-guard-text", SET_TEXT, "guard")?;
    run(tab, CHECK, "window.__pg.posts.length = 0;")?;
    let stream = point(tab, CHECK, STREAM)?;
    let png = file_drag(&fixtures.png, "image/png");
    for kind in ["dragEnter", "dragOver", "drop"] {
        drag(tab, CHECK, kind, stream, &png)?;
    }
    tab.until("pg-guard-alive", GUARD, "", PAGE_WAIT)?;
    Ok(())
}

/// The report's pictures, at 1588x671 in both schemes: the composer with the
/// control and a synthetic draft, and the same bar under a file drag.
fn shots(tab: &mut Tab, fixtures: &Fixtures, out: Option<&Path>) -> Checked {
    const CHECK: &str = "pg-shot";
    let Some(root) = out else {
        return Ok(());
    };
    let control = root.join("pg-control");
    let dropping = root.join("pg-drop");
    std::fs::create_dir_all(&control).map_err(|error| Failed::new(CHECK, error.to_string()))?;
    std::fs::create_dir_all(&dropping).map_err(|error| Failed::new(CHECK, error.to_string()))?;
    tab.view(SHOT_DARK);
    tab.holds("pg-shot-text", SET_TEXT, "Attach check")?;
    tab.shot(Some(&control), SHOT_DARK, false)
        .map_err(|why| Failed::new(CHECK, why))?;
    tab.view(SHOT_LIGHT);
    tab.shot(Some(&control), SHOT_LIGHT, false)
        .map_err(|why| Failed::new(CHECK, why))?;
    let png = file_drag(&fixtures.png, "image/png");
    for cell in [SHOT_DARK, SHOT_LIGHT] {
        tab.view(cell);
        run(
            tab,
            CHECK,
            "window.__pg.rest = window.__pg.style(); window.__pg.posts.length = 0;",
        )?;
        let bar = point(tab, CHECK, BAR)?;
        drag(tab, CHECK, "dragEnter", bar, &png)?;
        drag(tab, CHECK, "dragOver", bar, &png)?;
        tab.holds("pg-shot-state", DROP_STATE, "")?;
        tab.shot(Some(&dropping), cell, false)
            .map_err(|why| Failed::new(CHECK, why))?;
        let stream = point(tab, CHECK, STREAM)?;
        drag(tab, CHECK, "dragEnter", stream, &png)?;
        drag(tab, CHECK, "dragOver", stream, &png)?;
        tab.holds("pg-shot-off", DROP_LEFT, "")?;
    }
    tab.view(WIDE);
    Ok(())
}

fn off(tab: &mut Tab, rig: &Rig) -> Checked {
    const CHECK: &str = "pg-off";
    ae::meta::rewrite(&rig.dir, "tmux_server_kind", Some("socket"))
        .map_err(|why| Failed::new(CHECK, format!("{why:?}")))?;
    let absent = rig.scratch.join("pg-no-route");
    let path = absent
        .to_str()
        .ok_or_else(|| Failed::new(CHECK, "no absent socket path".to_owned()))?;
    ae::meta::rewrite(&rig.dir, "tmux_server", Some(path))
        .map_err(|why| Failed::new(CHECK, format!("{why:?}")))?;
    tab.until("pg-off", OFF, "No orchestrator to send to", PAGE_WAIT)?;
    tab.holds("pg-off-text", SET_TEXT, "x")?;
    tab.holds("pg-off-still", OFF_STILL, "")?;
    run(tab, CHECK, "window.__pg.picks.length = 0;")?;
    tab.click_selector(CHECK, CONTROL)?;
    tab.holds("pg-off-click", OFF_CLICK, "")?;
    Ok(())
}

pub(super) fn check_pg(tab: &mut Tab, out: Option<&Path>) -> Checked {
    let rig = smoke_rig();
    let listener = start_listener(&rig.scratch);
    let result = (|| {
        let fixtures = fixtures(&rig)?;
        tab.view(WIDE);
        drop(tab.eval("window.__aeStale = 1"));
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new("pg-start", error));
        }
        tab.until("pg-start", READY, "", PAGE_WAIT).map(drop)?;
        run(tab, "pg-init", INIT)?;
        look(tab)?;
        geometry(tab)?;
        phone(tab)?;
        shots(tab, &fixtures, out)?;
        picker(tab, &fixtures, &rig)?;
        drop_files(tab, &fixtures, &rig)?;
        refuse(tab, &fixtures)?;
        guard(tab, &fixtures)?;
        off(tab, &rig)?;
        tab.flush();
        if !tab.problems.is_empty() {
            return Err(Failed::new("pg-console", tab.problems.join("; ")));
        }
        ok("pg-attach", WIDE);
        Ok(())
    })();
    let result = super::stage_end(tab, "pg-census", listener.addr(), result);
    listener.shutdown();
    result
}
