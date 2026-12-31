//! Supplementary lifecycle checks for dangling names and prune/rename exclusion.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "unit fixtures inspect only their own scratch entries"
)]

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;

use super::{checked_target, create_alias, expire, prune, reclaim, resolve, target};

struct Scratch {
    path: PathBuf,
    _owner: crate::tool_stats_fixture::Fixture,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let owner = crate::tool_stats_fixture::Fixture::new();
        let root = owner.0.join(format!("regsid-maint-{tag}"));
        fs::create_dir_all(root.join("sessions")).expect("sessions root");
        Self {
            path: root,
            _owner: owner,
        }
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.path.join("sessions").join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn parent_is_not_a_direct_child_and_never_reclaimed() {
    let root = Scratch::new("parent");
    let alias = root.dir("old");
    let parent = root.dir("..");
    std::os::unix::fs::symlink(&parent, &alias).expect("parent link");
    assert!(target(&alias).is_none(), "parent escapes sessions root");
    reclaim(&alias).expect("unrecognized entry is left alone");
    assert_eq!(fs::read_link(&alias).expect("kept link"), parent);
}

#[test]
fn dangling_alias_is_reclaimable_without_a_target() {
    let root = Scratch::new("reclaim");
    let alias = root.dir("old");
    let missing = root.dir("missing");
    create_alias(&alias, &missing).expect("dangling alias");
    reclaim(&alias).expect("dangling name reclaimed");
    assert!(fs::symlink_metadata(&alias).is_err());
}

#[test]
fn relative_session_roots_keep_working_filesystem_helpers() {
    let root = Scratch::new("relative");
    fs::create_dir(root.dir("new")).expect("new directory");
    let cwd = std::env::current_dir().expect("test cwd");
    let mut relative = PathBuf::new();
    for component in cwd.components() {
        if matches!(component, std::path::Component::Normal(_)) {
            relative.push("..");
        }
    }
    relative.push(root.path.strip_prefix("/").expect("absolute fixture root"));
    let alias = relative.join("sessions/old");
    let new = relative.join("sessions/new");
    create_alias(&alias, &new).expect("relative root alias");
    assert_eq!(
        fs::read_link(&alias).expect("relative root readlink"),
        std::path::Path::new("new"),
        "relative roots need a sibling link, without repeating the state path"
    );
    assert_eq!(resolve(&alias), Some(new));
}

#[test]
fn pruning_keeps_busy_and_live_targets_and_foreign_entries() {
    let root = Scratch::new("prune");
    let missing = root.dir("missing");
    let alias = root.dir("old");
    create_alias(&alias, &missing).expect("dangling alias");
    let live = root.dir("live");
    fs::create_dir(&live).expect("live target");
    create_alias(&root.dir("live-old"), &live).expect("live alias");
    fs::write(root.dir("file"), b"keep").expect("foreign file");
    std::os::unix::fs::symlink(&root.path, root.dir("external")).expect("external link");
    let held = crate::lifecycle::lock(&root.path, "missing").expect("rename target lock");
    prune(&root.path, None).expect("doctor skips busy rename target");
    assert!(fs::read_link(&alias).is_ok(), "busy alias stays");
    drop(held);
    prune(&root.path, None).expect("prune after rename lock released");
    assert!(
        fs::symlink_metadata(&alias).is_err(),
        "dangling alias pruned"
    );
    assert_eq!(
        fs::read_link(root.dir("live-old")).expect("live link"),
        live
    );
    assert_eq!(fs::read(root.dir("file")).expect("kept file"), b"keep");
    assert_eq!(
        fs::read_link(root.dir("external")).expect("external link"),
        root.path
    );
}

/// Two names of one lifecycle key could be one name in two letter cases or a second hard link.
/// The sweep cannot tell, so it refuses before any link goes.
#[test]
fn a_shared_lifecycle_key_stops_the_sweep_before_any_link_goes() {
    let root = Scratch::new("shared-key");
    let key = |name: &str| root.dir(&format!(".lifecycle.{name}.lock"));
    let leads = || ["other", "stale"].map(|path| fs::read_link(root.dir(path)).ok());
    let (new, owner) = (root.dir("snew"), root.dir("sowner"));
    create_alias(&root.dir("other"), &owner).expect("a right path");
    create_alias(&root.dir("stale"), &new).expect("an older path");
    fs::write(key("snew"), b"").expect("the key of the new name");
    fs::hard_link(key("snew"), key("sowner")).expect("its second name");
    let _held = crate::lifecycle::lock(&root.path, "snew").expect("a free name");
    let mut said = Vec::new();
    let refused = expire(&new, &mut said).map_err(|why| why.kind());
    assert_eq!(leads(), [Some(owner.clone()), Some(new.clone())]);
    assert_eq!((refused, said.len()), (Err(ErrorKind::InvalidData), 0));
    // The held key keeps two names, and the other owner gets a key of its own.
    fs::rename(key("sowner"), key("sthird")).expect("the second name moves on");
    fs::write(key("sowner"), b"").expect("a key of its own");
    expire(&new, &mut said).expect("the other owner is in no doubt");
    assert_eq!(leads(), [Some(owner), None]);
}

/// Keeps what the sweep says. Its first words change the sessions folder, once.
struct Meddler<F> {
    said: Vec<u8>,
    change: Option<F>,
}

impl<F: FnOnce()> Write for Meddler<F> {
    fn write(&mut self, words: &[u8]) -> io::Result<usize> {
        if !words.is_empty()
            && let Some(change) = self.change.take()
        {
            change();
        }
        self.said.write(words)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The sweep reads a link again before it removes it. A folder has no fixed order, so the
/// first warning changes whichever of the two links is left.
#[test]
fn the_sweep_spares_a_link_that_changed_after_it_was_listed() {
    let refused = Err(ErrorKind::InvalidData);
    for (case, wanted) in [("file", refused), ("gone", Ok(())), ("path", refused)] {
        let root = Scratch::new("changed");
        let (new, owner) = (root.dir("snew"), root.dir("sowner"));
        let links = ["one", "two"].map(|name| root.dir(name));
        for link in &links {
            create_alias(link, &new).expect("an older path");
        }
        let _held = crate::lifecycle::lock(&root.path, "snew").expect("a free name");
        let change = Some(|| {
            let left = links.iter().find(|link| target(link).is_some());
            let left = left.expect("the second link");
            fs::remove_file(left).expect("it goes");
            match case {
                "file" => fs::write(left, b"keep").expect("a file in its place"),
                "path" => create_alias(left, &owner).expect("a path of another owner"),
                _ => {}
            }
        });
        let said = Vec::new();
        let mut told = Meddler { said, change };
        let ended = expire(&new, &mut told).map_err(|why| why.kind());
        let said = String::from_utf8(told.said).expect("text");
        assert_eq!(ended, wanted, "{case}: {said}");
        let kept = links.iter().find(|link| fs::symlink_metadata(link).is_ok());
        let kept = kept.map(|link| (fs::read(link).ok(), target(link)));
        let right = match case {
            "file" => Some((Some(b"keep".to_vec()), None)),
            "path" => Some((None, Some(owner))),
            _ => None,
        };
        assert_eq!(kept, right, "{case}: {said}");
        // One whole warning, for a link that did go.
        let whole = links.map(|link| {
            let link = link.to_string_lossy().escape_debug().to_string();
            format!("Warning: old helper path {link} was not kept (name reused).\n")
        });
        assert!(whole.contains(&said), "{case}: {said}");
    }
}

/// While `close` holds, the older path cannot go. The sweep says so and keeps it. Once it is
/// open again the same sweep takes it away.
fn stops_while_closed(tag: &str, mut close: impl FnMut(&Scratch, bool)) {
    let root = Scratch::new(tag);
    let (stale, new) = (root.dir("stale"), root.dir("snew"));
    create_alias(&stale, &new).expect("an older path");
    let _held = crate::lifecycle::lock(&root.path, "snew").expect("a free name");
    let mut said = Vec::new();
    close(&root, true);
    let refused = expire(&new, &mut said).map_err(|why| why.kind());
    close(&root, false);
    let wanted = (Err(ErrorKind::PermissionDenied), 0);
    assert_eq!((refused, said.len()), wanted, "it went on, or runs as root");
    assert_eq!(fs::read_link(&stale).expect("the kept link"), new);
    expire(&new, &mut said).expect("open again");
    let gone = fs::symlink_metadata(&stale).expect_err("the same sweep takes it");
    assert_eq!(gone.kind(), ErrorKind::NotFound);
}

/// A link that stays would lead to the next owner of the name.
#[test]
fn a_link_that_cannot_be_removed_stops_the_sweep() {
    use std::os::unix::fs::PermissionsExt as _;
    stops_while_closed("sealed", |root, closed| {
        let mode = fs::Permissions::from_mode(if closed { 0o500 } else { 0o700 });
        fs::set_permissions(root.path.join("sessions"), mode).expect("the folder's mode");
    });
}

/// On a Mac a link has a mode of its own, so it can be there and stay unreadable.
#[cfg(target_os = "macos")]
#[test]
fn a_link_that_cannot_be_read_stops_the_sweep() {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    // `O_SYMLINK` opens the link itself. Its target is absent, so following it would fail.
    const LINK_ITSELF: i32 = 0x0020_0000;
    let mut held = None;
    stops_while_closed("unread", |root, closed| {
        let link = held.get_or_insert_with(|| {
            let mut open = fs::OpenOptions::new();
            let link = open.read(true).custom_flags(LINK_ITSELF);
            link.open(root.dir("stale")).expect("the link itself")
        });
        // A folder stands at the target for a moment: its mode must not move.
        let target = root.dir("snew");
        fs::create_dir(&target).expect("a target");
        let seen = || fs::metadata(&target).expect("its node").permissions();
        let before = seen();
        let mode = fs::Permissions::from_mode(if closed { 0o000 } else { 0o755 });
        link.set_permissions(mode).expect("the link's own mode");
        assert_eq!(seen(), before, "only the link changes");
        fs::remove_dir(&target).expect("a vacant name again");
    });
}

/// A path that cannot be looked up is an error, never an ordinary entry.
#[test]
fn a_path_that_cannot_be_looked_up_is_no_ordinary_entry() {
    let root = Scratch::new("loop");
    std::os::unix::fs::symlink("loop", root.dir("loop")).expect("a link to itself");
    let leaf = root.dir("loop/leaf");
    let own = fs::symlink_metadata(&leaf).expect_err("a loop has no leaf");
    assert_ne!(own.kind(), ErrorKind::NotFound);
    let read = checked_target(&leaf).map_err(|why| why.raw_os_error());
    assert_eq!(read, Err(own.raw_os_error()));
}
