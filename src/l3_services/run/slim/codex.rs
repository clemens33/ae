//! Build launch-only overrides from the layers Codex 0.180.0 reads on Unix.
//! In particular neither a plain project config nor a managed home file counts.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::Destination;
use crate::codex_config::slim::{self, Transport};
use crate::meta::{Slim, SlimSeat};
use crate::run::steer;

#[derive(Default)]
struct Servers {
    layers: BTreeMap<String, (Option<Transport>, PathBuf)>,
    account: std::collections::BTreeSet<String>,
}

impl Servers {
    /// A project may be untrusted. Its transport can only fill a gap in
    /// what the layers loaded even in an untrusted folder tell us.
    fn include(&mut self, path: &Path, layer: slim::Layer, project: bool, selectable: bool) {
        for (name, kind) in layer.servers {
            if selectable && kind.is_some() && super::tools::selectable(&name) {
                self.account.insert(name.clone());
            }
            let entry = self
                .layers
                .entry(name)
                .or_insert_with(|| (None, path.to_owned()));
            if kind.is_some() && (!project || entry.0.is_none()) {
                entry.0 = kind;
            }
        }
    }

    fn setting(mut self, chosen: &[String], known: &mut super::Tools) -> Result<String, String> {
        // The TUI supplies a delegation server even with an empty account.
        self.layers
            .entry("codex_tui".into())
            .or_insert_with(|| (Some(Transport::Url), PathBuf::new()));
        known.servers = self.account;
        let mut rows = Vec::new();
        for (name, (kind, path)) in self.layers {
            let id = crate::launch::toml_basic_string(&name);
            if known.servers.contains(&name) && chosen.contains(&name) {
                rows.push(format!("{id}={{enabled=true}}"));
                continue;
            }
            let placeholder = match kind {
                Some(Transport::Command) => r#"command="false""#,
                Some(Transport::Url) => r#"url="http://127.0.0.1""#,
                None => {
                    return Err(format!(
                        "--slim needs a command or url for mcp_servers in {}",
                        path.display()
                    ));
                }
            };
            rows.push(format!("{id}={{{placeholder},enabled=false}}"));
        }
        Ok(format!("mcp_servers={{{}}}", rows.join(",")))
    }
}

fn read(path: &Path, managed: bool, form: Slim) -> Result<slim::Layer, String> {
    let refusal = |key: &str| format!("--slim cannot use {key} in {}", path.display());
    let Some(bytes) = steer::layer_bytes(path).map_err(|()| refusal("config"))? else {
        return Ok(slim::Layer::default());
    };
    slim::read(&bytes, managed, form == Slim::Bare).map_err(refusal)
}

fn servers<'a>(
    system: [&Path; 2],
    home: &Path,
    cwd: impl Into<Destination<'a>>,
    operands: &[String],
    seat: &SlimSeat,
    known: &mut super::Tools,
) -> Result<String, String> {
    let form = seat.form;
    let mut profiles = crate::codex_config::profiles(operands)
        .map_err(|_| "--slim cannot resolve the Codex profile")?;
    let mut found = Servers::default();
    let [base, managed] = system;
    for file in [base, &home.join("config.toml")] {
        let mut layer = read(file, false, form)?;
        profiles.extend(layer.profile.take());
        found.include(file, layer, false, file != base);
    }
    for name in profiles {
        if !steer::plain_name(&name) {
            return Err("--slim needs a plain Codex profile name".into());
        }
        let path = home.join(format!("{name}.config.toml"));
        found.include(&path, read(&path, false, form)?, false, true);
    }
    let policy = read(managed, true, form)?;
    for (name, &enabled) in &policy.enforced {
        if enabled != (found.account.contains(name) && seat.mcp.contains(name)) {
            return Err(format!(
                "--slim cannot use mcp_servers.enabled in {}",
                managed.display()
            ));
        }
    }
    found.include(managed, policy, false, false);
    let cwd = match cwd.into() {
        Destination::Existing(path) => path,
        Destination::Checkout { path, main, commit } => {
            let config = path.join(".codex/config.toml");
            let refusal = || {
                format!(
                    "--slim cannot verify {}. A tracked layer needs Git check-attr --source and a regular file without checkout filters. Use --dir with an existing checkout.",
                    config.display()
                )
            };
            let parent = path.parent().ok_or_else(refusal)?;
            let ancestor = match crate::store::classify_directory(parent) {
                Ok(()) => parent,
                Err(crate::store::SourceRead::Absent) => parent.parent().ok_or_else(refusal)?,
                Err(_) => return Err(refusal()),
            };
            if let Some(bytes) = crate::git::codex_layer(main, commit).map_err(|()| refusal())? {
                let layer = slim::read(bytes.as_bytes(), false, form == Slim::Bare)
                    .map_err(|key| format!("--slim cannot use {key} in {}", config.display()))?;
                found.include(&config, layer, true, false);
            }
            ancestor
        }
    };
    // The session may retain a symlink spelling. Codex loads the ancestors
    // of the physical directory, including the repository above the link target.
    let physical = crate::doors::canonical_strict_dir(cwd).map_err(|_| {
        format!(
            "--slim cannot resolve the Codex working directory {}",
            cwd.display()
        )
    })?;
    for dir in steer::project_dirs(&physical) {
        let path = dir.join(".codex/config.toml");
        found.include(&path, read(&path, false, form)?, true, false);
    }
    found.setting(&seat.mcp, known)
}

pub(super) fn overrides(
    operands: &[String],
    home: Option<&Path>,
    cwd: Destination<'_>,
    seat: &SlimSeat,
    known: &mut super::Tools,
) -> Result<String, String> {
    let form = seat.form;
    let home = home.ok_or("--slim needs an absolute Codex account path")?;
    let table = servers(
        steer::SYSTEM_LAYERS.map(Path::new),
        home,
        cwd,
        operands,
        seat,
        known,
    )?;
    let mut words = String::new();
    for (key, value) in slim::COMMON
        .iter()
        .copied()
        .chain((form == Slim::Bare).then_some(slim::BARE))
    {
        words.push_str(" -c ");
        words.push_str(key);
        words.push('=');
        words.push_str(value);
    }
    words.push_str(" -c ");
    words.push_str(&crate::words::shell_quote(&table));
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::{Slim, servers};
    use crate::meta::SlimSeat;

    #[test]
    fn managed_overrides_must_agree_and_system_transport_beats_project() {
        let root = std::env::temp_dir().join(format!("ae-slim-layers-{}", std::process::id()));
        let project = root.join("project");
        let account = root.join("account");
        let system = root.join("system.toml");
        let managed = root.join("managed_config.toml");
        std::fs::create_dir(&root).expect("private fixture");
        std::fs::create_dir_all(project.join(".codex")).expect("project");
        std::fs::write(&system, "[mcp_servers.same]\nurl='private'\n").expect("system");
        std::fs::write(
            project.join(".codex/config.toml"),
            "[mcp_servers.same]\ncommand='private'\n",
        )
        .expect("project config");
        let judge = |text: &str, form| {
            std::fs::write(&managed, text).expect("managed");
            let seat = SlimSeat::new(form, &[]).expect("plain");
            servers(
                [&system, &managed],
                &account,
                &project,
                &[],
                &seat,
                &mut super::super::Tools::default(),
            )
        };
        for (text, key) in [
            ("features.apps=true", "features.apps"),
            ("features.connectors=true", "features.connectors"),
            (
                "features.multi_agent_v2={enabled=true}",
                "features.multi_agent_v2",
            ),
            (
                "[features]\nmulti_agent_v2.enabled=true",
                "features.multi_agent_v2",
            ),
            ("agents.enabled=true", "agents.enabled"),
            (
                "skills.include_instructions=true",
                "skills.include_instructions",
            ),
            ("developer_instructions='private'", "developer_instructions"),
            ("mcp_servers.same.enabled=true", "enabled"),
            ("[broken", "config"),
        ] {
            let refusal = judge(text, Slim::On).expect_err("managed layer wins");
            assert!(refusal.contains(key) && refusal.contains("managed_config.toml"));
            assert!(!refusal.contains("private"));
        }
        assert!(judge("[features.multi_agent_v2]\nenabled=false", Slim::On).is_ok());
        let limit = "project_doc_max_bytes=100";
        assert!(judge(limit, Slim::On).is_ok());
        assert!(
            judge(limit, Slim::Bare)
                .expect_err("bare limit")
                .contains("project_doc_max_bytes")
        );
        let compatible = "features.apps=false\nproject_doc_max_bytes=0\nmcp_servers.same.args=[]";
        let table = judge(compatible, Slim::Bare).expect("compatible");
        assert!(table.contains(r#""same"={url="http://127.0.0.1",enabled=false}"#));
        std::fs::create_dir_all(&account).expect("account");
        std::fs::write(
            account.join("config.toml"),
            "[mcp_servers.chosen]\ncommand='true'",
        )
        .expect("account config");
        let seat = SlimSeat::new(Slim::On, &[("mcp", "chosen")]).expect("selection");
        let selected = |policy: &str| {
            std::fs::write(&managed, policy).expect("policy");
            servers(
                [&system, &managed],
                &account,
                &project,
                &[],
                &seat,
                &mut super::super::Tools::default(),
            )
        };
        assert!(selected("mcp_servers.chosen.enabled=false").is_err());
        let pinned =
            selected("mcp_servers.chosen.enabled=true\n[mcp_servers.codex_tui]\ncommand='private'")
                .expect("compatible selection");
        assert!(pinned.contains(r#""chosen"={enabled=true}"#));
        assert_eq!(pinned.matches("codex_tui").count(), 1);
        assert!(pinned.contains(r#""codex_tui"={command="false",enabled=false}"#));
        std::fs::remove_dir_all(root).expect("remove fixture");
    }
}
