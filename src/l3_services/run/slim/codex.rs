//! Build launch-only overrides from the layers Codex 0.180.0 reads on Unix.
//! In particular neither a plain project config nor a managed home file counts.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::codex_config::slim::{self, Transport};
use crate::meta::Slim;
use crate::run::steer;

#[derive(Default)]
struct Servers(BTreeMap<String, (Option<Transport>, PathBuf)>);

impl Servers {
    /// A project may be untrusted. Its transport can only fill a gap in
    /// what the layers loaded even in an untrusted folder tell us.
    fn include(&mut self, path: &Path, layer: slim::Layer, project: bool) {
        for (name, kind) in layer.servers {
            let entry = self
                .0
                .entry(name)
                .or_insert_with(|| (None, path.to_owned()));
            if kind.is_some() && (!project || entry.0.is_none()) {
                entry.0 = kind;
            }
        }
    }

    fn setting(self) -> Result<Option<String>, String> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let mut rows = Vec::new();
        for (name, (kind, path)) in self.0 {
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
            let id = crate::launch::toml_basic_string(&name);
            rows.push(format!("{id}={{{placeholder},enabled=false}}"));
        }
        Ok(Some(format!("mcp_servers={{{}}}", rows.join(","))))
    }
}

fn read(path: &Path, managed: bool, form: Slim) -> Result<slim::Layer, String> {
    let refusal = |key: &str| format!("--slim cannot use {key} in {}", path.display());
    let Some(bytes) = steer::layer_bytes(path).map_err(|()| refusal("config"))? else {
        return Ok(slim::Layer::default());
    };
    slim::read(&bytes, managed, form == Slim::Bare).map_err(refusal)
}

fn servers(
    system: [&Path; 2],
    home: &Path,
    cwd: &Path,
    operands: &[String],
    form: Slim,
) -> Result<Option<String>, String> {
    let mut profiles = crate::codex_config::profiles(operands)
        .map_err(|_| "--slim cannot resolve the Codex profile")?;
    let mut found = Servers::default();
    let [base, managed] = system;
    for file in [base, &home.join("config.toml")] {
        let mut layer = read(file, false, form)?;
        profiles.extend(layer.profile.take());
        found.include(file, layer, false);
    }
    for name in profiles {
        if !steer::plain_name(&name) {
            return Err("--slim needs a plain Codex profile name".into());
        }
        let path = home.join(format!("{name}.config.toml"));
        found.include(&path, read(&path, false, form)?, false);
    }
    found.include(managed, read(managed, true, form)?, false);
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
        found.include(&path, read(&path, false, form)?, true);
    }
    found.setting()
}

pub(super) fn overrides(
    operands: &[String],
    home: Option<&Path>,
    cwd: &Path,
    form: Slim,
) -> Result<String, String> {
    let home = home.ok_or("--slim needs an absolute Codex account path")?;
    let table = servers(
        steer::SYSTEM_LAYERS.map(Path::new),
        home,
        cwd,
        operands,
        form,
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
    if let Some(setting) = table {
        words.push_str(" -c ");
        words.push_str(&crate::words::shell_quote(&setting));
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::{Slim, servers};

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
            servers([&system, &managed], &account, &project, &[], form)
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
        let table = judge(compatible, Slim::Bare)
            .expect("compatible")
            .expect("servers");
        assert!(table.contains(r#""same"={url="http://127.0.0.1",enabled=false}"#));
        std::fs::remove_dir_all(root).expect("remove fixture");
    }
}
