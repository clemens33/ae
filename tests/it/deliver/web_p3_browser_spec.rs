//! The standing line consumes authenticated state replies in Chrome. Replace
//! only the fleet field so each browser arm controls one input independently.

use std::path::Path;

use super::{CELLS, Checked, Failed, PAGE_WAIT, Tab, Value, ok, smoke_rig, start_listener};

const FIXTURE: &str = r"
(() => {
  const real = window.fetch.bind(window);
  const probe = window.__p3Fleet = {arm: 'known', seen: null};
  window.fetch = async (url, init) => {
    if (url !== '/api/state') return real(url, init);
    const arm = probe.arm;
    const headers = new Headers(init?.headers);
    headers.delete('If-None-Match');
    const answer = await real(url, {...init, headers});
    if (answer.status !== 200) return answer;
    const state = await answer.json();
    const hostile = '<span id=p3-foreign>fixture text</span>';
    state.fleet = {sessions: 2, agents: 7, working: 3, needy: 2, partial: arm === 'partial', name: hostile};
    if (arm === 'failed') state.fleet = null;
    if (arm === 'hostile') state.fleet.agents = hostile;
    if (arm === 'absent') delete state.fleet;
    const reply = new Response(JSON.stringify(state), {
      headers: {'Content-Type': 'application/json', 'ETag': 'p3-' + arm}
    });
    const read = reply.json.bind(reply);
    reply.json = async () => {
      const body = await read();
      probe.seen = arm;
      return body;
    };
    return reply;
  };
})();
";

const STANDING: &str = r"
const {arm, text} = JSON.parse(want);
const footer = document.querySelector('[data-role=standing]');
const line = footer?.querySelector('[data-role=fleet]');
const rect = line?.getBoundingClientRect();
const panel = footer?.getBoundingClientRect();
const saw = {
  seen: window.__p3Fleet?.seen,
  text: line?.textContent.replace(/\s+/g, ' ').trim(),
  hint: line?.title || footer?.title || '',
  visible: !!rect && rect.width > 0 && rect.height > 0 && rect.top >= 0 &&
    rect.bottom <= innerHeight && rect.bottom <= panel.bottom + 1 &&
    rect.left >= panel.left - 1 && rect.right <= panel.right + 1,
  seat: footer?.querySelector('[data-role=seat]')?.textContent.trim(),
  version: footer?.querySelector('[data-role=version]')?.textContent.trim(),
  foreign: !!document.querySelector('#p3-foreign'),
  interactive: !!line?.matches('a,button,[tabindex]') ||
    !!line?.querySelector('a,button,input,[tabindex]')
};
const hint = saw.hint.toLowerCase();
const detail = 'some running sessions could not be read';
const tooltip = arm === 'known' ? hint.includes('4 not working') &&
  hint.includes('2 sessions need you') && !hint.includes('at least') && !hint.includes(detail) :
  arm === 'partial' ? hint.includes('at least 4 not working') &&
    hint.includes('at least 2 sessions need you') && hint.includes(detail) && !hint.includes('+?') :
  !hint.includes('not working') && !hint.includes('sessions need you');
return {ok: saw.seen === arm && saw.visible && !saw.seat && /^ae /.test(saw.version || '') &&
  saw.text === text && !footer.textContent.toLowerCase().includes('needs you') &&
  !saw.foreign && !saw.interactive && tooltip, saw};
";

fn arm(tab: &mut Tab, name: &str) -> Checked {
    let script = format!(
        "window.__p3Fleet.arm = {}; document.dispatchEvent(new Event('visibilitychange'));",
        Value::str(name).render()
    );
    tab.eval(&script)
        .map(drop)
        .map_err(|why| Failed::new("p3-fleet-fixture", why))
}

fn standing(tab: &mut Tab, check: &'static str, name: &str, text: &str) -> Checked {
    let want = Value::obj([("arm", Value::str(name)), ("text", Value::str(text))]);
    tab.until(check, STANDING, &want.render(), PAGE_WAIT)
        .map(drop)
}

fn still(tab: &mut Tab, out: Option<&Path>, case: &'static str) -> Checked {
    let Some(root) = out else { return Ok(()) };
    let dir = root.join(case);
    std::fs::create_dir_all(&dir).map_err(|error| Failed::new(case, error.to_string()))?;
    tab.shot(Some(&dir), CELLS[3], false)
        .map_err(|why| Failed::new(case, why))
}

#[allow(
    clippy::too_many_lines,
    reason = "the frozen arms run in one ordered browser session"
)]
pub(super) fn check_p3(tab: &mut Tab, out: Option<&Path>) -> Checked {
    drop(tab.call(
        "Page.navigate",
        Value::obj([("url", Value::str("about:blank"))]),
    ));
    tab.until(
        "p3-fleet-fixture",
        "return {ok: location.href === 'about:blank', saw: location.href};",
        "",
        PAGE_WAIT,
    )?;
    let rig = smoke_rig();
    let listener = start_listener(&rig.scratch);
    let wide = CELLS[3];
    tab.view(wide);
    let installed = tab.call(
        "Page.addScriptToEvaluateOnNewDocument",
        Value::obj([("source", Value::str(FIXTURE))]),
    );
    let result = (|| {
        if installed.get_str("identifier").is_none() {
            return Err(Failed::new(
                "p3-fleet-fixture",
                "Chrome did not install the fixture",
            ));
        }
        let loaded = tab.call(
            "Page.navigate",
            Value::obj([("url", Value::str(listener.link()))]),
        );
        if let Some(error) = loaded.get_str("errorText") {
            return Err(Failed::new("p3-fleet-fixture", error));
        }
        standing(
            tab,
            "p3-fleet-counts",
            "known",
            "Sessions 2 · Agents 7 · Working 3",
        )?;
        still(tab, out, "p3-fleet-counts")?;
        ok("p3-fleet-counts", wide);

        arm(tab, "partial")?;
        standing(
            tab,
            "p3-fleet-partial",
            "partial",
            "Sessions 2+? · Agents 7+? · Working 3+?",
        )?;
        ok("p3-fleet-partial", wide);

        arm(tab, "hostile")?;
        tab.until(
            "p3-fleet-inert",
            r"
const line = document.querySelector('[data-role=standing] [data-role=fleet]');
const saw = {arm: window.__p3Fleet?.seen, text: line?.textContent,
  foreign: !!document.querySelector('#p3-foreign')};
const handled = saw.text === 'Sessions ?' || saw.text?.includes('<span id=p3-foreign>');
return {ok: saw.arm === 'hostile' && handled && !saw.foreign, saw};
",
            "",
            PAGE_WAIT,
        )?;
        ok("p3-fleet-inert", wide);

        arm(tab, "known")?;
        standing(
            tab,
            "p3-fleet-recovered",
            "known",
            "Sessions 2 · Agents 7 · Working 3",
        )?;
        arm(tab, "failed")?;
        standing(tab, "p3-fleet-failed", "failed", "Sessions ?")?;
        still(tab, out, "p3-fleet-failed")?;
        ok("p3-fleet-failed", wide);

        arm(tab, "known")?;
        standing(
            tab,
            "p3-fleet-recovered",
            "known",
            "Sessions 2 · Agents 7 · Working 3",
        )?;
        arm(tab, "absent")?;
        standing(tab, "p3-fleet-absent", "absent", "Sessions ?")?;
        ok("p3-fleet-absent", wide);
        tab.flush();
        if !tab.problems.is_empty() {
            return Err(Failed::new("p3-fleet-console", tab.problems.join("; ")));
        }
        Ok(())
    })();
    if let Some(identifier) = installed.get_str("identifier") {
        drop(tab.call(
            "Page.removeScriptToEvaluateOnNewDocument",
            Value::obj([("identifier", Value::str(identifier))]),
        ));
    }
    let result = super::stage_end(tab, "p3-census", listener.addr(), result);
    listener.shutdown();
    result
}
