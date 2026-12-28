//! Interactive worker admission. A transported command is never account evidence.
use crate::meta;
use crate::tool::ToolKind;
use std::path::{Path, PathBuf};

/// The account a profile selects, resolved once and kept whole: the path a
/// carry copies INTO, and the two rows that record it.
///
/// Held together because they are one identity — an implicit store and an
/// explicit one over the same path are different accounts, and a row published
/// without its base would say the wrong one.
#[derive(PartialEq, Eq)]
pub(crate) struct Account {
    /// The canonical directory itself.
    pub(crate) path: PathBuf,
    /// `config_home.<slot>`, in [`crate::meta::RecordedConfigHome`]'s grammar.
    pub(crate) row: String,
    /// `config_home_base.<slot>` — the canonical effective `HOME` an implicit
    /// store was selected against, and `None` for an explicit one.
    pub(crate) base: Option<String>,
}

pub(crate) fn account(
    command: &crate::config::ResolvedCommand,
    tool: ToolKind,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<Account> {
    let resolution = crate::launch_cmd::config_home_resolution(command, tool, lookup);
    let crate::launch_cmd::Resolved::Path(path) =
        crate::run::canonical_config_home(&resolution.home).ok()?
    else {
        return None;
    };
    if resolution.explicit {
        return Some(Account {
            row: path.display().to_string(),
            path,
            base: None,
        });
    }
    // An IMPLICIT store is only an identity together with the HOME that
    // selected it, so a base ae cannot canonicalize is not half an answer.
    let crate::launch_cmd::Resolved::Path(base) =
        crate::run::canonical_config_home(&resolution.base).ok()?
    else {
        return None;
    };
    Some(Account {
        row: format!("implicit:{}", path.display()),
        path,
        base: Some(base.display().to_string()),
    })
}

pub(crate) struct Admission {
    pub(crate) request: crate::compose::Seat,
    pub(crate) store: Account,
}

impl Admission {
    /// Evaluate the child after both env prefixes. A foreign named store may
    /// be cleared. An unrelated inherited account cannot select this seat.
    pub(super) fn apply(
        &self,
        client: &mut super::EnvPrefix,
        outer: Option<&super::EnvPrefix>,
    ) -> Result<(), String> {
        let tool = self.request.tool();
        let variable = tool
            .adapter()
            .config_home_env
            .ok_or("missing seat account key")?;
        let inherited = |name: &str| {
            let inherited = super::env_lookup(name);
            match outer {
                Some(env) => env.effective(name, inherited),
                None => inherited,
            }
        };
        client
            .unset
            .extend(self.request.unset_env().iter().copied().map(str::to_owned));
        let path = crate::launch_cmd::Resolved::Path(self.store.path.clone());
        if self.store.base.is_none() {
            super::apply_config_home(client, tool, &path);
        } else {
            let ambient = inherited(variable).map(PathBuf::from);
            if let Some(key) = self.request.inherited_account_to_clear(ambient.as_deref()) {
                client.unset.push(key.to_owned());
            }
        }
        let child = |name: &str| client.effective(name, inherited(name));
        let matches = if self.store.base.is_some() {
            child(variable).is_none()
                && account(self.request.interactive(), tool, &child).as_ref() == Some(&self.store)
        } else {
            child(variable).as_deref().map(Path::new) == Some(self.store.path.as_path())
                && super::canonical_config_home(&path).is_ok_and(|actual| actual == path)
        };
        if !matches {
            return Err(format!(
                "cannot prove the child account for {}",
                self.request.word()
            ));
        }
        Ok(())
    }

    pub(super) fn fresh_command(
        &self,
        snapshot: Option<&str>,
    ) -> Result<crate::config::ResolvedCommand, String> {
        let fresh = self.request.interactive();
        if snapshot.is_some_and(|held| held != fresh.as_str()) {
            return Err(format!(
                "composed seat {} has a stale command",
                self.request.word()
            ));
        }
        Ok(fresh.clone())
    }
}

pub(crate) fn admit(
    word: &str,
    global: Option<&Path>,
    home: Option<&Path>,
) -> Result<Admission, String> {
    let global = global
        .filter(|path| path.is_absolute())
        .ok_or("missing absolute global config for composed seat")?;
    let home = home.filter(|dir| dir.is_absolute());
    let request = crate::compose::resolve(word, global, home)
        .map_err(|why| format!("global config: {word}: {why}"))?;
    if !request.is_composed() {
        return Err("expected CLIENT:MODEL".into());
    }
    let store = account(request.interactive(), request.tool(), &|name| {
        home.filter(|_| name == "HOME")
            .map(|dir| dir.display().to_string())
    })
    .ok_or_else(|| format!("cannot prove the global config account for {word}"))?;
    Ok(Admission { request, store })
}

pub(crate) fn recover(
    bytes: &[u8],
    slot: &str,
    home: Option<&Path>,
) -> Result<Option<Admission>, String> {
    if meta::composed_held(bytes, slot) {
        meta::raw_composed_seat(bytes, slot)?;
        return Err(format!(
            "composed seat {slot} is held. Stop, restore authority and resume, or retire and spawn again"
        ));
    }
    restore(bytes, slot, home)
}

pub(crate) fn restore(
    bytes: &[u8],
    slot: &str,
    home: Option<&Path>,
) -> Result<Option<Admission>, String> {
    let Some(word) = meta::raw_composed_seat(bytes, slot)? else {
        return Ok(None);
    };
    let global = meta::sole_value(bytes, "config")
        .and_then(|v| std::str::from_utf8(v).ok())
        .map(Path::new);
    let admission = admit(word, global, home)?;
    let value = |key: &str| {
        meta::sole_value(bytes, &format!("{key}.{slot}")).and_then(|v| std::str::from_utf8(v).ok())
    };
    let document = meta::Meta::parse(&String::from_utf8_lossy(bytes));
    if !document.roster().iter().any(|entry| {
        entry.slot == slot
            && entry.profile.as_deref() == Some(word)
            && entry.client.record_value().as_deref() == value("client")
            && entry.config_home.record_value().as_deref() == value("config_home")
            && entry.config_home_base.record_value().as_deref() == value("config_home_base")
    }) {
        return Err(format!("damaged roster entry for composed seat {slot}"));
    }
    let parsed = crate::launch_cmd::lex_simple_command(admission.request.interactive().as_str())
        .map_err(|why| why.to_string())?;
    if admission.request.word() != word
        || value("agent_bin").map(ToolKind::from_binary_name) != Some(admission.request.tool())
        || value("client") != admission.request.client()
        || value("agent_bin") != Some(parsed.binary.as_str())
        || value("config_home") != Some(admission.store.row.as_str())
        || value("config_home_base") != admission.store.base.as_deref()
    {
        return Err(format!(
            "composed seat {word} changed client, tool, model or account"
        ));
    }
    Ok(Some(admission))
}
