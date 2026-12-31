//! Publish an exact embedded mod once. Never repair a tree a client could have loaded.
use crate::store::{self, SourceRead};
use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

const SCRIPT: &str = include_str!("register.js");
const META: &str = r#"{"name":"ae","version":"1.0.0"}"#;
const HOOKS: &str = r#"{"modules":["./register.js"]}"#;

pub(crate) fn supported(release: &str) -> bool {
    crate::toolversion::is_release(release)
        && crate::toolversion::release_parts(release) >= [2, 1, 333, 0]
}

pub(super) fn folder(root: &Path, slot: &str, launch: &str) -> Option<PathBuf> {
    (crate::requests::is_slot(slot) && crate::archive::is_canonical_uuid(launch))
        .then(|| root.join(format!("{slot}.{launch}")))
}

pub(super) fn binding(slot: &str, launch: &str, pid: u32) -> String {
    format!("{slot}:{launch}:{pid}")
}

fn mkdir(path: &Path) -> Option<()> {
    fs::DirBuilder::new().mode(0o700).create(path).ok()?;
    Some(())
}

pub(super) fn active(dir: &Path, slot: &str) -> bool {
    store::prove_real_directory(&dir.join("direct")).is_ok()
        && store::read_capped_in(&dir.join("direct"), slot, 256)
            .is_ok_and(|read| matches!(read, SourceRead::Ready(_)))
}

/// `root` as a private folder of its own, or the real folder that is there.
pub(crate) fn private(root: &Path) -> Option<()> {
    mkdir(root).or_else(|| store::prove_real_directory(root).ok())
}

pub(crate) fn prepare(dir: &Path, slot: &str, token: &str) -> Option<(String, String)> {
    let root = dir.join("direct");
    let launch = crate::launch::generate_uuid();
    let door = folder(&root, slot, &launch)?;
    let base = dir.parent()?.parent()?;
    let plugin = materialize(base, META, SCRIPT, "Using pane delivery.")?;
    private(&root)?;
    mkdir(&door)?;
    for name in ["inbox", "held", "receipts"] {
        mkdir(&door.join(name))?;
    }
    let start = binding(slot, token, std::process::id());
    store::publish_private_in(&root, slot, format!("{start}\n{launch}").as_bytes()).ok()?;
    Some((plugin, door.to_str()?.to_owned()))
}

/// The plugin folder `<base>/mod/<hash>` of the mod that `manifest` names and `script` is;
/// `without` is said when the tree there is not the published one.
pub(crate) fn materialize(
    base: &Path,
    manifest: &str,
    script: &str,
    without: &str,
) -> Option<String> {
    let root = base.join("mod");
    private(&root)?;
    let hash = crate::install::sha256_hex(format!("{manifest}\n{HOOKS}\n{script}").as_bytes());
    let path = root.join(hash);
    let folders = [("hooks", 2), (".claude-plugin", 1), ("", 2)];
    let members = [
        (".claude-plugin/plugin.json", manifest),
        ("hooks/hooks.json", HOOKS),
        ("hooks/register.js", script),
    ];
    if matches!(store::classify_directory(&path), Err(SourceRead::Absent)) {
        let stage = root.join(crate::launch::generate_uuid());
        mkdir(&stage)?;
        mkdir(&stage.join("hooks"))?;
        mkdir(&stage.join(".claude-plugin"))?;
        for (name, text) in members {
            let file = stage.join(name);
            store::publish_private(&file, text.as_bytes()).ok()?;
            store::open_regular(&file)
                .ok()?
                .set_permissions(fs::Permissions::from_mode(0o400))
                .ok()?;
        }
        for (name, _) in folders {
            fs::set_permissions(stage.join(name), fs::Permissions::from_mode(0o500)).ok()?;
        }
        if fs::rename(&stage, &path).is_err() {
            for (name, _) in folders.into_iter().rev() {
                let _ = fs::set_permissions(stage.join(name), fs::Permissions::from_mode(0o700));
            }
            let _ = fs::remove_dir_all(stage);
        }
    }
    for (name, count) in folders {
        let sub = path.join(name);
        store::prove_real_directory(&sub).ok()?;
        if store::stream_entries(&sub).ok()?.count() != count
            || store::node_meta(&sub).ok()?.permissions().mode() & 0o777 != 0o500
        {
            eprintln!(
                "ae: unexpected files or permissions in {}. {without}",
                sub.display()
            );
            return None;
        }
    }
    for (name, text) in members {
        let file = path.join(name);
        let SourceRead::Ready(bytes) =
            store::read_nofollow_capped(&file, text.len() as u64).ok()?
        else {
            return None;
        };
        if bytes != text.as_bytes() || !store::node_meta(&file).ok()?.permissions().readonly() {
            return None;
        }
    }
    Some(path.to_str()?.to_owned())
}
