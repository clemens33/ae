//! S3a acceptance: global decisions over the effective configured route.
//! Oracle: #257 design §3, §5 and decisions 2–3. The rig owns all config,
//! launch state and executables. This file uses only public ae entry points.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns and inspects the private fixture and fails on setup errors"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::renametell_routing_spec::{A, B, Rig};

const SESSION: &str = "dotfiles";
const ADVICE: &[&str] = &["profiles", "--for", "build"];

fn launch_rows(rig: &Rig, extra: &str) -> String {
    let claude = rig.scratch.join("claude");
    format!(
        "[clients]\nbase = {}\n[profiles]\nfake = \"base\"\n{extra}\n",
        claude.display()
    )
}

fn configure(rig: &Rig, profiles: &str, policy: &str) {
    fs::write(
        &rig.config,
        format!(
            "{}\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\nchat = off\n\
             quota = off\n[roster]\nlead = fake\n{policy}\n",
            launch_rows(rig, profiles)
        ),
    )
    .expect("fixture config");
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Decision {
    Admitted,
    Excluded,
}

fn candidates(view: &str) -> impl Iterator<Item = (&str, &str)> {
    view.lines().filter_map(|line| {
        let name = line.strip_prefix("candidate ")?.split_whitespace().nth(1)?;
        Some((name, line))
    })
}

fn excluded<'a>(view: &'a str, profile: &str) -> impl Iterator<Item = &'a str> {
    view.lines().filter(move |line| {
        let Some((name, reasons)) = line
            .strip_prefix("excluded ")
            .and_then(|row| row.split_once(':'))
        else {
            return false;
        };
        name == profile
            || (name == "(no policy; prose governs)"
                && reasons.split(',').any(|name| name.trim() == profile))
    })
}

#[track_caller]
fn row<'a>(view: &'a str, profile: &str, decision: Decision) -> &'a str {
    let decisions: Vec<_> = candidates(view)
        .filter(|(name, _)| *name == profile)
        .map(|(_, line)| (Decision::Admitted, line))
        .chain(excluded(view, profile).map(|line| (Decision::Excluded, line)))
        .collect();
    assert_eq!(
        decisions.len(),
        1,
        "expected one {profile} decision: {view}"
    );
    assert_eq!(
        decisions[0].0, decision,
        "wrong result for {profile}: {view}"
    );
    decisions[0].1
}

#[track_caller]
fn decision(view: &str, profile: &str, expected: Decision, reason: &str) {
    let line = row(view, profile, expected);
    assert!(
        line.to_ascii_lowercase()
            .contains(&reason.to_ascii_lowercase()),
        "missing {reason:?} for {profile}: {line}"
    );
}

#[track_caller]
fn report(result: (Option<i32>, String, String)) -> String {
    assert_eq!(result.0, Some(0), "advice query: {result:?}");
    result.1
}

fn in_session(rig: &Rig, pane: &str) -> String {
    report(rig.run(ADVICE, Some(pane)))
}

fn outside(rig: &Rig, args: &[&str]) -> String {
    report(rig.run(args, None))
}

fn overlay(rig: &Rig, text: &str) {
    let path = rig.scratch.join(".ae/config");
    fs::create_dir_all(path.parent().expect("overlay parent")).expect("overlay directory");
    fs::write(path, text).expect("fixture overlay");
}

#[test]
fn matched_roles_follow_the_humans_order_and_list_role_bans() {
    let rig = Rig::new("roles");
    configure(
        &rig,
        "tail-z = \"base\"\nalpha = \"base --model claude-opus-5-5\"\n\
         zulu = \"base --model claude-sonnet-5-5\"\n\
         researcher = \"base --model claude-haiku-5-5\"\ntail-a = \"base\"",
        "[admission]\nalpha = tier=top roles=build,judge\n\
         zulu = tier=build roles=build\nresearcher = tier=chore roles=research\n\
         tail-a = roles=build\ntail-z = roles=build\n\
         [roles]\nbuild = zulu, researcher, alpha, stale-name",
    );
    let view = outside(&rig, ADVICE);
    let offered: Vec<_> = candidates(&view).map(|(profile, _)| profile).collect();
    assert_eq!(offered, ["zulu", "alpha", "tail-z", "tail-a"], "{view}");
    decision(
        &view,
        "researcher",
        Decision::Excluded,
        "roles= omits build",
    );
    assert!(
        view.contains("note: [roles] build names no profile 'stale-name'"),
        "{view}"
    );
    assert!(view.contains("because roles=build"), "{view}");
    assert!(
        view.contains("Quota not applied")
            && view.contains("Only automatic spawn uses that advice to choose"),
        "{view}"
    );
}

#[test]
fn explicit_routes_and_explicit_efforts_each_withhold_an_ordered_profile() {
    let rig = Rig::new("explicit");
    configure(
        &rig,
        "plain = \"base --effort xhigh\"\nroute-only = \"base --effort xhigh\"\n\
         effort-only = \"base --effort max\"\noutside-effort = \"base --effort medium\"\n\
         unknown-effort = \"base\"",
        "[admission]\nplain = tier=build roles=build efforts=xhigh explicit_efforts=max\n\
         route-only = tier=build roles=build use=explicit\n\
         effort-only = tier=build roles=build explicit_efforts=max\n\
         outside-effort = roles=build efforts=xhigh\nunknown-effort = roles=build explicit_efforts=max\n\
         [roles]\nbuild = route-only, effort-only, outside-effort, unknown-effort, plain",
    );
    let view = outside(&rig, ADVICE);
    row(&view, "plain", Decision::Admitted);
    decision(
        &view,
        "route-only",
        Decision::Excluded,
        "use=explicit: only a human names it",
    );
    decision(
        &view,
        "effort-only",
        Decision::Excluded,
        "effort max is explicit-only",
    );
    decision(
        &view,
        "outside-effort",
        Decision::Excluded,
        "effort medium is not in efforts=",
    );
    decision(
        &view,
        "unknown-effort",
        Decision::Excluded,
        "effort unknown while explicit_efforts= limits it",
    );
}

#[test]
fn sparing_profiles_require_reserved_work_when_quota_is_unavailable() {
    let rig = Rig::new("sparing");
    configure(
        &rig,
        "sparingly = \"base --model fable\"\nregular = \"base --model claude-opus-5-5\"",
        "[admission]\nsparingly = tier=top roles=build use=sparing\n\
         regular = tier=top roles=build\n[roles]\nbuild = sparingly, regular",
    );
    let default = outside(&rig, ADVICE);
    let ordinary = outside(&rig, &["profiles", "--for", "build", "--class", "ordinary"]);
    let bounded = outside(&rig, &["profiles", "--for", "build", "--class", "bounded"]);
    let reserved = outside(&rig, &["profiles", "--for", "build", "--class", "reserved"]);
    for (view, class) in [
        (&default, "ordinary"),
        (&ordinary, "ordinary"),
        (&bounded, "bounded"),
    ] {
        decision(
            view,
            "sparingly",
            Decision::Excluded,
            &format!("use=sparing: class {class} is not reserved"),
        );
        row(view, "regular", Decision::Admitted);
    }
    row(&reserved, "sparingly", Decision::Admitted);
    row(&reserved, "regular", Decision::Admitted);
}

#[test]
fn a_funding_hold_applies_even_to_reserved_work() {
    let rig = Rig::new("hold");
    configure(
        &rig,
        "funded = \"base\"\nheld-route = \"base\"\nheld-and-banned = \"base\"",
        "[admission]\nfunded = tier=build roles=build\n\
         held-route = tier=build roles=build hold=\"OpenRouter unfunded (budget frozen)\" # valid comment\n\
         held-and-banned = roles=chore hold=\"maintenance ends tomorrow\"\n\
         [roles]\nbuild = held-route, held-and-banned, funded",
    );
    let view = outside(&rig, &["profiles", "--for", "build", "--class", "reserved"]);
    row(&view, "funded", Decision::Admitted);
    decision(
        &view,
        "held-route",
        Decision::Excluded,
        "hold: OpenRouter unfunded (budget frozen)",
    );
    let line = row(&view, "held-and-banned", Decision::Excluded);
    let role = line.find("roles= omits build").expect(line);
    let hold = line.find("hold: maintenance ends tomorrow").expect(line);
    assert!(role < hold, "{line}");
}

#[test]
fn a_resume_only_profile_does_not_gain_admission_from_a_role_list_or_prose() {
    let rig = Rig::new("retired");
    configure(
        &rig,
        "current = \"base\"\nresume-only = \"base\"",
        "[admission]\ncurrent = tier=build roles=build\n[roles]\nbuild = current, resume-only\n\
         [prompt]\nspawn_instructions = \"\"\"\n[admission]\nresume-only = tier=build roles=build\n\"\"\"",
    );
    let view = outside(&rig, ADVICE);
    row(&view, "current", Decision::Admitted);
    decision(&view, "resume-only", Decision::Excluded, "no policy");
}

#[test]
fn private_data_requires_the_callers_proved_global_class() {
    let rig = Rig::new("data");
    let [pane, _] = rig.create(SESSION, A);
    overlay(&rig, "[session_data]\ndotfiles = private\n");
    for (value, reason) in [
        ("mic", "session dotfiles is mic"),
        ("customer", "session dotfiles is customer"),
        ("MIC", "session data class unknown"),
        ("private\ndotfiles = mic", "session data class unknown"),
        ("", "session data class unknown"),
        ("private", ""),
    ] {
        let classes = if value.is_empty() {
            String::new()
        } else {
            format!("\n[session_data]\n{SESSION} = {value}")
        };
        configure(
            &rig,
            "contributor = \"base\"\nregular = \"base\"",
            &format!(
                "[admission]\ncontributor = tier=build roles=build data=private\n\
                 regular = tier=build roles=build\n[roles]\nbuild = contributor, regular{classes}"
            ),
        );
        let view = in_session(&rig, &pane);
        row(&view, "regular", Decision::Admitted);
        if reason.is_empty() {
            row(&view, "contributor", Decision::Admitted);
        } else {
            decision(&view, "contributor", Decision::Excluded, reason);
        }
    }

    // Same cwd and files. No pane proof means the global class is still unknown.
    let view = report(
        rig.command(None)
            .current_dir(rig.scratch.path())
            .args(ADVICE)
            .output()
            .map(|output| {
                (
                    output.status.code(),
                    String::from_utf8_lossy(&output.stdout).into_owned(),
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                )
            })
            .expect("public command"),
    );
    decision(
        &view,
        "contributor",
        Decision::Excluded,
        "session data class unknown",
    );
    let named = outside(&rig, &["profiles", "--for", "build", "--session", SESSION]);
    row(&named, "contributor", Decision::Admitted);
}

#[test]
fn a_session_allowlist_still_binds_in_another_private_session() {
    let rig = Rig::new("sessions");
    let [allowed, _] = rig.create(SESSION, A);
    let [other, _] = rig.create("elsewhere", B);
    configure(
        &rig,
        "contributor = \"base\"",
        "[admission]\ncontributor = tier=chore roles=build data=private sessions=dotfiles,aedev\n\
         [roles]\nbuild = contributor\n[session_data]\ndotfiles = private\nelsewhere = private",
    );
    row(
        &in_session(&rig, &allowed),
        "contributor",
        Decision::Admitted,
    );
    decision(
        &in_session(&rig, &other),
        "contributor",
        Decision::Excluded,
        "sessions= omits elsewhere",
    );
}

#[test]
fn an_overlay_cannot_supply_policy_or_preserve_a_changed_routes_admission() {
    let rig = Rig::new("overlay");
    let [pane, _] = rig.create(SESSION, A);
    configure(
        &rig,
        "stable = \"base\"\nroute = \"base --model claude-opus-5-5\"\nlocal-only = \"base\"",
        "[admission]\nstable = tier=build roles=build\nroute = tier=build roles=build\n\
         [roles]\nbuild = stable, route, local-only",
    );
    let before = in_session(&rig, &pane);
    row(&before, "route", Decision::Admitted);
    decision(&before, "local-only", Decision::Excluded, "no policy");
    overlay(
        &rig,
        "[profiles]\nroute = \"base --model claude-sonnet-5-5\"\n\
         [admission]\nlocal-only = tier=build roles=build\n\
         [roles]\nbuild = local-only, route, stable",
    );
    let after = in_session(&rig, &pane);
    row(&after, "stable", Decision::Admitted);
    decision(
        &after,
        "route",
        Decision::Excluded,
        "project config redefines it",
    );
    row(&after, "local-only", Decision::Excluded);

    overlay(&rig, "# the origin overlay no longer changes any route\n");
    let recorded = rig.scratch.join("nonstandard.config");
    fs::write(
        &recorded,
        "[profiles]\nroute = \"base --model claude-sonnet-5-5\"\n",
    )
    .expect("recorded overlay");
    let meta = rig.dir(SESSION).join("meta");
    let before = fs::read_to_string(&meta).expect("live meta");
    fs::write(
        meta,
        format!("{before}local_config={}\n", recorded.display()),
    )
    .expect("recorded overlay path");
    let view = in_session(&rig, &pane);
    decision(
        &view,
        "route",
        Decision::Excluded,
        "project config redefines it",
    );
    row(&view, "stable", Decision::Admitted);
}

#[test]
fn advice_does_not_make_the_same_manual_spawn_refuse() {
    let rig = Rig::new("manual");
    let [pane, _] = rig.create(SESSION, A);
    configure(
        &rig,
        "manual-route = \"base\"",
        "[admission]\nmanual-route = tier=build roles=build use=explicit\n\
         [roles]\nbuild = manual-route",
    );
    decision(
        &in_session(&rig, &pane),
        "manual-route",
        Decision::Excluded,
        "use=explicit: only a human names it",
    );
    let spawn = rig.helper(
        SESSION,
        "spawn",
        &["manual-seat", "--using", "manual-route"],
        Some(&pane),
    );
    assert_eq!(spawn.0, Some(0), "manual spawn: {spawn:?}");
    let meta = fs::read_to_string(rig.dir(SESSION).join("meta")).expect("live meta");
    assert!(
        meta.lines()
            .any(|line| line == "profile.spawned.0=manual-route"),
        "{meta}"
    );
}

fn snapshot(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path).expect("snapshot directory") {
        let entry = entry.expect("snapshot entry");
        let kind = entry.file_type().expect("snapshot kind");
        let child = entry.path();
        if kind.is_dir() {
            entries.push((child.clone(), Vec::new()));
            entries.extend(snapshot(&child));
        } else if kind.is_file() {
            entries.push((child.clone(), fs::read(&child).expect("snapshot file")));
        }
    }
    entries.sort_unstable();
    entries
}

#[test]
fn an_outside_query_does_not_start_a_child_or_persist_state() {
    let rig = Rig::new("read-only");
    configure(
        &rig,
        "available = \"base --model claude-sonnet-5-5\"",
        "[admission]\navailable = tier=build roles=build\n[roles]\nbuild = available",
    );
    let marker = rig.scratch.join("invoked");
    let bin = rig.scratch.join("bin");
    fs::create_dir(&bin).expect("sentinel directory");
    for (path, executable) in [
        (rig.scratch.join("claude"), "absolute claude"),
        (bin.join("tmux"), "tmux"),
        (bin.join("claude"), "claude"),
        (bin.join("codex"), "codex"),
        (bin.join("opencode"), "opencode"),
        (bin.join("git"), "git"),
        (bin.join("curl"), "curl"),
    ] {
        fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf '%s\\n' '{executable}' >> '{}'\nexit 99\n",
                marker.display()
            ),
        )
        .expect("sentinel executable");
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("sentinel mode");
    }
    let before = snapshot(rig.scratch.path());
    let output = rig
        .command(None)
        .env("PATH", &bin)
        .args(ADVICE)
        .output()
        .expect("public command");
    assert!(
        !marker.exists(),
        "advice started a child: {:?}",
        fs::read(&marker)
    );
    assert_eq!(
        snapshot(rig.scratch.path()),
        before,
        "advice persisted state"
    );
    assert!(output.status.success(), "{output:?}");
    let view = String::from_utf8(output.stdout).expect("UTF-8 report");
    row(&view, "available", Decision::Admitted);
}

#[test]
fn malformed_rows_each_withhold_their_own_candidate() {
    let rig = Rig::new("malformed");
    configure(
        &rig,
        "ok = \"base\"\nrepeat-row = \"base\"\nrepeat-token = \"base\"\nempty-list = \"base\"\n\
         extra-field = \"base\"\nquote-hash = \"base\"\nself-ref = \"base\"\nmissing-ref = \"base\"\n\
         ref-of-ref = \"base\"\nvalid-ref = \"base\"",
        "[admission]\nok = roles=build\nrepeat-row = roles=build\nrepeat-row = roles=build\n\
         repeat-token = roles=build roles=build\nempty-list = roles=build,,judge\n\
         extra-field = roles=build unknown=value\nquote-hash = roles=build hold=\"hidden # comment\"\n\
         self-ref = roles=build like=self-ref\nmissing-ref = roles=build like=no-row\n\
         ref-of-ref = roles=build like=valid-ref\nvalid-ref = like=ok\n[roles]\nbuild = ok",
    );
    let view = outside(&rig, ADVICE);
    for profile in [
        "repeat-row",
        "repeat-token",
        "empty-list",
        "extra-field",
        "quote-hash",
        "self-ref",
        "missing-ref",
        "ref-of-ref",
    ] {
        decision(
            &view,
            profile,
            Decision::Excluded,
            "[admission] row unusable",
        );
    }
    row(&view, "ok", Decision::Admitted);
    row(&view, "valid-ref", Decision::Admitted);
}

#[test]
fn inheritance_retains_explicit_restrictions_and_revalidates_combined_efforts() {
    let rig = Rig::new("inherit");
    configure(
        &rig,
        "parent = \"base --effort high\"\nchild = \"base --effort high\"\n\
         inherited-max = \"base --effort max\"\nconflict = \"base --effort max\"\n\
         effort-parent = \"base --effort high\"\nok = \"base\"",
        "[admission]\nparent = roles=judge use=explicit\nchild = like=parent roles=build use=sparing\n\
         effort-parent = roles=build explicit_efforts=max\n\
         inherited-max = like=effort-parent explicit_efforts=medium\n\
         conflict = like=effort-parent efforts=max\nok = roles=build\n[roles]\nbuild = ok",
    );
    let view = outside(&rig, &["profiles", "--for", "build", "--class", "reserved"]);
    let child = row(&view, "child", Decision::Excluded);
    assert!(
        child.contains("use=explicit") && !child.contains("roles= omits build"),
        "{child}"
    );
    decision(
        &view,
        "inherited-max",
        Decision::Excluded,
        "effort max is explicit-only",
    );
    decision(
        &view,
        "conflict",
        Decision::Excluded,
        "[admission] row unusable",
    );
    row(&view, "effort-parent", Decision::Admitted);
    row(&view, "ok", Decision::Admitted);
}

#[test]
fn project_holds_and_void_rows_withhold_the_base_and_every_heir() {
    let rig = Rig::new("narrow");
    let [pane, _] = rig.create(SESSION, A);
    configure(
        &rig,
        "parent = \"base\"\nchild = \"base\"\nunrelated = \"base\"",
        "[admission]\nparent = roles=build\nchild = like=parent\nunrelated = roles=build\n\
         [roles]\nbuild = parent, child, unrelated",
    );
    let before = in_session(&rig, &pane);
    for profile in ["parent", "child", "unrelated"] {
        row(&before, profile, Decision::Admitted);
    }
    for (policy, reason) in [
        (
            "parent = hold=\"approved project carveout\"",
            "project hold: approved project carveout",
        ),
        (
            "parent = hold=\"ok\"\nparent = hold=\"other\"",
            "project [admission] row unusable",
        ),
    ] {
        overlay(&rig, &format!("[admission]\n{policy}\n"));
        let view = in_session(&rig, &pane);
        for profile in ["parent", "child"] {
            decision(&view, profile, Decision::Excluded, reason);
        }
        row(&view, "unrelated", Decision::Admitted);
    }
}

#[test]
fn changing_only_a_client_executable_or_home_withholds_its_profiles() {
    let rig = Rig::new("client-change");
    let [pane, _] = rig.create(SESSION, A);
    let bin = rig.scratch.join("claude");
    configure(
        &rig,
        "bound = \"alternate\"\nstable = \"base\"",
        &format!(
            "[clients]\nalternate = {}\n[admission]\nbound = roles=build\nstable = roles=build\n\
             [roles]\nbuild = bound, stable",
            bin.display()
        ),
    );
    row(&in_session(&rig, &pane), "bound", Decision::Admitted);
    for client in [
        rig.scratch.join("changed/claude").display().to_string(),
        format!("{} config_home=$HOME/.account-override", bin.display()),
    ] {
        overlay(&rig, &format!("[clients]\nalternate = {client}\n"));
        let view = in_session(&rig, &pane);
        decision(
            &view,
            "bound",
            Decision::Excluded,
            "project config redefines it",
        );
        row(&view, "stable", Decision::Admitted);
    }
}

#[test]
fn account_pair_approval_and_the_admitted_clients_are_distinct() {
    let rig = Rig::new("pairs");
    let [pane, _] = rig.create(SESSION, A);
    let path = rig.scratch.join("claude");
    configure(
        &rig,
        "checked = \"base --effort high\"",
        &format!(
            "[clients]\nfirst = {0} config_home=$HOME/.first\nlimited = {0} config_home=$HOME/.limited\n\
             another = {0} config_home=$HOME/.another\n\
             local-extra = {0} config_home=$HOME/.local-extra\nwrong-tool = codex\n\
             [client_pairs]\nchecked = another, first, limited, wrong-tool\n\
             [admission]\nchecked = roles=build clients=base,first,another\n[roles]\nbuild = checked",
            path.display()
        ),
    );
    overlay(&rig, "[client_pairs]\nchecked = local-extra\n");
    let view = in_session(&rig, &pane);
    let offered: Vec<_> = candidates(&view).map(|(profile, _)| profile).collect();
    assert_eq!(
        offered,
        ["checked", "checked@first", "checked@another"],
        "{view}"
    );
    decision(
        &view,
        "checked@limited",
        Decision::Excluded,
        "clients= omits limited",
    );
    decision(
        &view,
        "checked@wrong-tool",
        Decision::Excluded,
        "does not resolve",
    );
    assert!(
        excluded(&view, "checked@local-extra").next().is_none(),
        "{view}"
    );
}

#[test]
fn declared_model_fills_the_flagless_case_and_preserves_claim_boundaries() {
    let rig = Rig::new("model");
    configure(
        &rig,
        "declared = \"base\"\nconflict = \"base --model claude-sonnet-5-5\"\n\
         ambiguous = \"base --model claude-sonnet-5-5 --model claude-opus-5-5\"\n\
         known = \"base --model claude-sonnet-5-5\"",
        "[admission]\ndeclared = roles=build model=claude-opus-5-5 declared_lab=Anthropic\n\
         conflict = roles=build model=claude-opus-5-5\nambiguous = roles=build model=claude-opus-5-5\n\
         known = roles=build model=claude-sonnet-5-5",
    );
    let view = outside(&rig, ADVICE);
    decision(
        &view,
        "declared",
        Decision::Admitted,
        "model=claude-opus-5-5 (declared)",
    );
    row(&view, "known", Decision::Admitted);
    decision(
        &view,
        "conflict",
        Decision::Excluded,
        "model= says claude-opus-5-5, the command says claude-sonnet-5-5",
    );
    decision(
        &view,
        "ambiguous",
        Decision::Excluded,
        "the command's model is unreadable",
    );
}

#[test]
fn malformed_command_and_unresolved_session_are_usage_and_lookup_errors() {
    let rig = Rig::new("args");
    configure(&rig, "ok = \"base\"", "[admission]\nok = roles=build");
    let empty_path = rig.scratch.join("no-child");
    for args in [
        &["profiles"][..],
        &["profiles", "--for", "missing-role"][..],
        &["profiles", "--for", "build", "--class", "bogus"][..],
        &["profiles", "--for", "build", "--session", "../dotfiles"][..],
    ] {
        let output = rig
            .command(None)
            .env("PATH", &empty_path)
            .args(args)
            .output()
            .expect("public command");
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
    let output = rig.run(
        &["profiles", "--for", "build", "--session", "no-session"],
        None,
    );
    assert_eq!(output.0, Some(1), "{output:?}");
    let _ = rig.create(SESSION, A);
    let meta = rig.dir(SESSION).join("meta");
    let text = fs::read_to_string(&meta).expect("fixture meta");
    let stale = text.replace("session=dotfiles\n", "session=elsewhere\n");
    assert_ne!(stale, text, "the stale-name control must apply");
    fs::write(meta, stale).expect("fixture loses name correlation");
    let output = rig.run(&["profiles", "--for", "build", "--session", SESSION], None);
    assert_eq!(output.0, Some(1), "{output:?}");
}

#[test]
fn missing_required_admission_facts_withhold_their_own_candidates() {
    let rig = Rig::new("missing-facts");
    let bin = rig.scratch.join("claude");
    configure(
        &rig,
        &format!(
            "unknown-client = \"{}\"\nunknown-session = \"base\"\nno-roles = \"base\"\nok = \"base\"",
            bin.display()
        ),
        "[admission]\nunknown-client = roles=build clients=base\n\
         unknown-session = roles=build sessions=dotfiles\nno-roles = tier=build\nok = roles=build\n\
         [roles]\nbuild = ok, no-roles, unknown-client, unknown-session\n\
         [session_data]\ndotfiles = private",
    );
    let view = outside(&rig, ADVICE);
    row(&view, "ok", Decision::Admitted);
    decision(&view, "no-roles", Decision::Excluded, "no roles=");
    decision(
        &view,
        "unknown-session",
        Decision::Excluded,
        "sessions= limits it and no session is known",
    );
    decision(
        &view,
        "unknown-client",
        Decision::Excluded,
        "clients= limits it and the client is unknown",
    );
}

#[test]
fn no_rank_list_and_a_void_rank_list_use_configured_profile_order() {
    let rig = Rig::new("rank-fallback");
    for roles in ["", "\n[roles]\nbuild = alpha, zulu\nbuild = alpha, zulu"] {
        configure(
            &rig,
            "zulu = \"base\"\nalpha = \"base\"",
            &format!("[admission]\nalpha = roles=build\nzulu = roles=build{roles}"),
        );
        let view = outside(&rig, ADVICE);
        let offered: Vec<_> = candidates(&view).map(|(profile, _)| profile).collect();
        assert_eq!(offered, ["zulu", "alpha"], "{view}");
        if roles.is_empty() {
            assert!(
                view.contains("Order: [profiles] order ([roles] names no build list)."),
                "{view}"
            );
        } else {
            assert!(
                view.lines().any(|line| line.starts_with("note:")
                    && line.contains("[roles]")
                    && line.contains("build")),
                "{view}"
            );
        }
    }
}

#[test]
fn a_known_role_with_no_candidate_is_a_successful_explanation() {
    let rig = Rig::new("empty");
    configure(
        &rig,
        "researcher = \"base\"",
        "[admission]\nresearcher = roles=research\n[roles]\nbuild = researcher",
    );
    let view = outside(&rig, ADVICE);
    assert!(candidates(&view).next().is_none(), "{view}");
    assert!(view.to_ascii_lowercase().contains("no candidate"), "{view}");
    decision(
        &view,
        "researcher",
        Decision::Excluded,
        "roles= omits build",
    );
}
