//! The colour schemes through the served page, real CSS cascade and browser storage. The page
//! shows Auto and offers no choice, so the named schemes are set on the root element here.

use std::path::Path;

use super::{Cell, Checked, Failed, PAGE_WAIT, Rig, Tab, Value};

const CHECK: &str = "webtheme-palette";
const REMOVED: &str = r"
const choice = localStorage.getItem('ae-web-scheme');
const other = localStorage.getItem('webtheme-other');
return {ok: choice === null && other === 'kept', saw: {choice, other}};
";
const TOPICS: &str = r"
const box = document.querySelector('[data-role=standing] [data-role=version]')?.getBoundingClientRect();
const selectors = document.querySelectorAll('select, option, [data-role=scheme]').length;
return {ok: !!box && box.width > 0 && box.height > 0 && selectors === 0,
  saw: {box: box?.toJSON(), selectors}};
";
const PALETTE: &str = concat!(
    "return (",
    include_str!("web_theme_browser_fixture.js"),
    ")(JSON.parse(want));"
);
const READY: &str = r"
const answer = document.querySelector('.stream .msg.k-answer .bub');
const board = document.querySelector('[data-section=decisions] [data-item=D81]');
const card = document.querySelector('.stream .msg.k-card .bub');
const load = String(performance.timeOrigin);
return {ok: answer?.textContent.includes('WEBMD-PROSE') && !!board && !!card && load !== want,
  saw: {answer: !!answer, board: !!board, card: !!card, load, previousLoad: want}};
";

pub(super) fn seed(rig: &Rig) -> Checked {
    let items = ae::desk::parse_input(b"DECIDE\nD81 | Which layout reads better? #smoke\n")
        .map_err(|error| Failed::new("webtheme-fixture", format!("parse board: {error:?}")))?;
    ae::deskstore::set(
        &rig.dir,
        items,
        ae::time::Timestamp::from_epoch(1_795_000_000),
        "tui",
    )
    .map_err(|error| Failed::new("webtheme-fixture", format!("publish board: {error:?}")))?;
    super::web_p5_links_spec::say(rig, "#smoke Theme fixture topic tag");
    let state = concat!(
        r#"{"ts":"2037-11-28T12:02:00Z","actor":"tui","action":"state","ref":"waiting-user","summary":"Theme fixture decision"}"#,
        "\n"
    );
    ae::store::open(&rig.dir)
        .append_event(state)
        .map_err(|error| Failed::new("webtheme-fixture", format!("publish chat state: {error}")))?;
    Ok(())
}

fn palette(tab: &mut Tab, mode: &str, cell: Cell, action: &str) -> Result<Value, Failed> {
    let params = Value::obj([
        ("mode", Value::str(mode)),
        ("system", Value::str(cell.scheme())),
        ("action", Value::str(action)),
    ]);
    let measured = tab.verdict(CHECK, PALETTE, &params.render())?;
    println!(
        "web-smoke ok {CHECK} {mode} with {} system ({action})",
        cell.scheme()
    );
    Ok(measured)
}

fn picture(tab: &mut Tab, out: Option<&Path>, name: &str) -> Checked {
    let Some(out) = out else { return Ok(()) };
    if name != "phone-topics" {
        tab.eval(
        "document.querySelector('.stream .msg.k-answer .head').scrollIntoView({block: 'start'})",
    )
    .map_err(|error| Failed::new(CHECK, error))?;
    }
    let dir = out.join("schemes");
    let shot = tab.capture().map_err(|error| Failed::new(CHECK, error))?;
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(format!("{name}.png")), shot))
        .map_err(|error| Failed::new(CHECK, format!("write scheme receipt: {error}")))
}

fn reload(tab: &mut Tab) -> Checked {
    let previous = tab
        .eval("String(performance.timeOrigin)")
        .map_err(|error| Failed::new("webtheme-reload", error))?;
    let Value::Str(previous) = previous else {
        return Err(Failed::new(
            "webtheme-reload",
            "missing prior navigation identity",
        ));
    };
    tab.call("Page.reload", Value::Obj(Vec::new()));
    tab.until("webtheme-reload", READY, &previous, PAGE_WAIT)?;
    Ok(())
}

pub(super) fn check(tab: &mut Tab, cell: Cell, out: Option<&Path>) -> Checked {
    let light = Cell {
        dark: false,
        ..cell
    };
    let dark = Cell { dark: true, ..cell };
    tab.until("webtheme-ready", READY, "", PAGE_WAIT)?;
    tab.view(light);
    tab.holds(
        "webtheme-fresh-storage",
        "const stored = localStorage.getItem('ae-web-scheme'); return {ok: stored === null, saw: stored};",
        "",
    )?;
    let auto_light = palette(tab, "auto", light, "read")?;
    picture(tab, out, "auto-light")?;
    tab.view(dark);
    let auto_dark = palette(tab, "auto", dark, "read")?;
    picture(tab, out, "auto-dark")?;

    let explicit_light = palette(tab, "light", dark, "set")?;
    picture(tab, out, "light")?;
    tab.view(light);
    let explicit_dark = palette(tab, "dark", light, "set")?;
    picture(tab, out, "dark")?;

    let darcula = palette(tab, "darcula", light, "set")?;
    let paint = |measurement: &Value| {
        measurement
            .get("saw")
            .and_then(|seen| seen.get("tables"))
            .map(Value::render)
    };
    if paint(&auto_light) != paint(&explicit_light) || paint(&auto_dark) != paint(&explicit_dark) {
        return Err(Failed::new(
            CHECK,
            "Light or Dark differs from Auto under its system preference",
        ));
    }
    if paint(&darcula) == paint(&explicit_dark) {
        return Err(Failed::new(
            CHECK,
            "Darcula and Dark paint the same chat and board colours",
        ));
    }
    picture(tab, out, "darcula")?;
    tab.view(dark);
    palette(tab, "darcula", dark, "read")?;

    // A choice the browser holds, a scheme's name or not, is removed as the page
    // loads and the page shows Auto. Another key stays.
    for stored in ["darcula", "unknown-theme"] {
        tab.eval(&format!(
            "localStorage.setItem('ae-web-scheme', '{stored}'); \
             localStorage.setItem('webtheme-other', 'kept')"
        ))
        .map_err(|error| Failed::new("webtheme-stored-choice", error))?;
        reload(tab)?;
        tab.holds("webtheme-stored-choice", REMOVED, "")?;
        tab.view(dark);
        palette(tab, "auto", dark, "read")?;
        tab.view(light);
        palette(tab, "auto", light, "read")?;
    }

    tab.view(Cell {
        width: 360,
        height: 740,
        dark: true,
    });
    tab.click_selector("webtheme-phone-topics", "[data-role=view-topics]")?;
    tab.until("webtheme-phone-topics", TOPICS, "", PAGE_WAIT)?;
    let result = picture(tab, out, "phone-topics");
    tab.view(dark);
    result
}
