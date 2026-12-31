use super::{Context, Inputs, Path, Read, Setup, clean, config, table};
use crate::doors;
use crate::json::Value as V;
use std::fmt::Write as _;

pub(crate) fn report(args: &[String], global: &Path, sessions: &Path) -> Result<String, String> {
    let mut args = args.iter().map(String::as_str);
    let (mut json, mut session, mut dir) = (false, None, None);
    while let Some(flag) = args.next() {
        match flag {
            "--json" if !json => json = true,
            "--session" if session.is_none() => {
                let name = args.next().ok_or("--session needs a name")?;
                if !config::is_session_name(name) {
                    return Err(format!("invalid session {name:?}"));
                }
                session = Some(name);
            }
            "--dir" if dir.is_none() => {
                let path = args.next().ok_or("--dir needs a folder")?;
                dir = Some(
                    doors::canonical_strict_dir(Path::new(path))
                        .map_err(|_| format!("cannot open folder {path:?}"))?,
                );
            }
            _ => return Err(format!("unknown or repeated argument {flag:?}")),
        }
    }
    let place = dir.unwrap_or_else(doors::cwd);
    let project = place.join(".ae/config");
    let home = doors::home();
    let inputs = Inputs {
        home: home.as_deref(),
        global: Some(global),
        local: Some(&project),
        sessions: Some(sessions),
        now: crate::time::Timestamp::now().epoch(),
    };
    let (read, missing) = Read::preview(&inputs).map_err(|_| {
        let global = global.to_string_lossy();
        let project = project.to_string_lossy();
        format!("Check the global file {global:?} and selected project file {project:?}.")
    })?;
    let ctx = Context {
        read: &read,
        inputs: &inputs,
        session,
        guidance: guidance(&read, &inputs, missing),
    };
    let mut out = String::new();
    let mut rows = Vec::new();
    for row in table(global, &read.text)? {
        let choice = row
            .seats
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|spec| ctx.choose(spec, &[], false));
        let (names, reason) = match choice {
            Ok(selected) => (
                selected.into_iter().map(|c| c.fit.name).collect::<Vec<_>>(),
                "First eligible choice in spawn order.".to_owned(),
            ),
            Err(why) => (Vec::new(), clean(&why)),
        };
        let name = row.name.as_str();
        if json {
            rows.push(document(&row, name, &names, &reason));
        } else {
            let status = if names.is_empty() {
                "unavailable"
            } else {
                "available"
            };
            let _ = write!(out, "{name}: {status}");
            for (seat, fit) in ["lead", "colead"].into_iter().zip(names) {
                let _ = write!(out, " {seat}={fit}");
            }
            if row.worktree {
                out.push_str(" worktree");
            }
            let _ = writeln!(out, "  {}  {reason}", row.purpose.unwrap_or(""));
        }
    }
    if json {
        let report = V::obj([("schema_version", V::Num(1)), ("setups", V::Arr(rows))]);
        let _ = writeln!(out, "{}", report.render());
    }
    Ok(out)
}

fn document(row: &Setup<'_>, name: &str, names: &[String], reason: &str) -> V {
    let seats = ["lead", "colead"]
        .into_iter()
        .zip(names)
        .map(|(seat, word)| {
            let (profile, client) = word
                .split_once('@')
                .map_or((word.as_str(), V::Null), |(p, c)| (p, V::str(c)));
            V::obj([
                ("seat", V::str(seat)),
                ("profile", V::str(profile)),
                ("client", client),
            ])
        });
    V::obj([
        ("name", V::str(name)),
        ("available", V::Bool(!names.is_empty())),
        ("purpose", row.purpose.map_or(V::Null, V::str)),
        ("worktree", V::Bool(row.worktree)),
        ("seats", V::Arr(seats.collect())),
        ("reason", V::str(reason)),
    ])
}

pub(super) fn guidance(read: &Read, inputs: &Inputs<'_>, missing: bool) -> String {
    if missing {
        return "Run ae init, then choose a tier and roles for each profile in [admission].".into();
    }
    if read
        .text
        .lines()
        .any(|line| config::section_header(line.trim()).as_deref() == Some("admission"))
    {
        return String::new();
    }
    let mut line = "Add [admission]. You choose each tier and roles.".to_owned();
    for (name, _) in &read.global.profiles {
        let facts = crate::profile::option_facts(&read.global, name, None, inputs.home);
        if config::is_agent_name(name)
            && facts.identity.claimed_lab.known().is_some()
            && let Some(model) = facts.model.known()
            && model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            let _ = write!(
                line,
                "; {name} = model={model} tier=<choose> roles=<choose>"
            );
        }
    }
    line
}
