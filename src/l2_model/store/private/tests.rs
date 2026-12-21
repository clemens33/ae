#![allow(
    clippy::disallowed_methods,
    reason = "tests read back what the door wrote and plant hostile nodes; the boundary is on product code — see clippy.toml"
)]

use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use super::{Failed, FileMode, PrivateDir, Refusal, TEMP, fault, prove_file};

/// A state root of this test with a `web` directory; removed when it drops.
struct Root(PathBuf);

impl Root {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ae-private-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("web")).unwrap();
        fs::set_permissions(&root, Permissions::from_mode(0o755)).unwrap();
        Self(root)
    }

    fn web(&self) -> PathBuf {
        self.0.join("web")
    }

    fn file(&self) -> PathBuf {
        self.web().join("sessions")
    }

    fn open(&self) -> PrivateDir {
        PrivateDir::open(&self.0, "web").unwrap_or_else(|why| panic!("{why}"))
    }

    /// The file, exact bytes and mode as a listener publishes it: a new node
    /// each time, because the mode of the last one may refuse the write.
    fn plant(&self, bytes: &[u8], mode: u32) {
        let _ = fs::remove_file(self.file());
        fs::write(self.file(), bytes).unwrap();
        fs::set_permissions(self.file(), Permissions::from_mode(mode)).unwrap();
    }

    /// Bar the directory from everyone, and say whether that holds for this
    /// user: a superuser reads through any mode.
    fn bar(&self) -> bool {
        fs::set_permissions(self.web(), Permissions::from_mode(0o000)).unwrap();
        fs::symlink_metadata(self.file())
            .is_err_and(|why| why.kind() == std::io::ErrorKind::PermissionDenied)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.web(), Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().mode() & 0o7777
}

fn words(refusal: &Refusal) -> &str {
    &refusal.why
}

#[test]
fn the_directory_is_made_private_on_its_handle_and_owned_by_the_roots_owner() {
    let root = Root::new("open");
    fs::set_permissions(root.web(), Permissions::from_mode(0o755)).unwrap();
    let dir = root.open();
    assert_eq!(mode(&root.web()), 0o700);
    assert_eq!(dir.file("sessions"), root.file());
    let owner = fs::metadata(&root.0).unwrap().uid();
    assert_eq!(dir.owner, owner);
    let other = PrivateDir::hold(root.web(), owner.wrapping_add(1)).unwrap_err();
    assert_eq!(words(&other), "is owned by another user");
    assert!(
        PrivateDir::hold(root.web(), owner).is_ok(),
        "control: the owner's"
    );
}

#[test]
fn a_directory_narrower_than_private_keeps_its_mode() {
    let root = Root::new("narrow");
    fs::set_permissions(root.web(), Permissions::from_mode(0o500)).unwrap();
    let _held = root.open();
    assert_eq!(
        mode(&root.web()),
        0o500,
        "only a wider mode is made private"
    );
}

#[test]
fn a_directory_that_is_not_private_to_one_owner_is_refused() {
    let root = Root::new("shape");
    fs::remove_dir(root.web()).unwrap();
    let absent = PrivateDir::open(&root.0, "web").unwrap_err();
    assert!(words(&absent).starts_with("unreadable: "), "{absent}");
    fs::write(root.web(), b"x").unwrap();
    assert_eq!(
        words(&PrivateDir::open(&root.0, "web").unwrap_err()),
        "is a regular file"
    );
    fs::remove_file(root.web()).unwrap();
    let elsewhere = root.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, root.web()).unwrap();
    assert_eq!(
        words(&PrivateDir::open(&root.0, "web").unwrap_err()),
        "is a symlink"
    );
    fs::remove_file(root.web()).unwrap();
    fs::create_dir(root.web()).unwrap();
    fs::set_permissions(&root.0, Permissions::from_mode(0o777)).unwrap();
    assert_eq!(
        words(&PrivateDir::open(&root.0, "web").unwrap_err()),
        "may be written by others"
    );
    fs::set_permissions(&root.0, Permissions::from_mode(0o775)).unwrap();
    assert!(
        PrivateDir::open(&root.0, "web").is_ok(),
        "a root its group may write is trusted"
    );
}

#[test]
fn a_root_reached_through_a_link_is_judged_as_the_directory_it_leads_to() {
    let root = Root::new("linked");
    let link = root.0.with_extension("link");
    let _ = fs::remove_file(&link);
    symlink(&root.0, &link).unwrap();
    let opened = PrivateDir::open(&link, "web").is_ok();
    fs::set_permissions(&root.0, Permissions::from_mode(0o777)).unwrap();
    let wide = PrivateDir::open(&link, "web").unwrap_err();
    let _ = fs::remove_file(&link);
    assert!(opened);
    assert_eq!(words(&wide), "may be written by others");
}

#[test]
fn a_read_takes_only_a_regular_file_of_the_owner_with_mode_0600() {
    let root = Root::new("read");
    let dir = root.open();
    assert_eq!(dir.read("sessions", 16), Ok(None));
    root.plant(b"0123456789abcdef", 0o600);
    assert_eq!(
        dir.read("sessions", 16),
        Ok(Some(b"0123456789abcdef".to_vec())),
        "control"
    );
    assert_eq!(
        words(&dir.read("sessions", 15).unwrap_err()),
        "is over 15 bytes"
    );
    for bad in [0o000, 0o400, 0o604, 0o640, 0o644, 0o700, 0o4600] {
        root.plant(b"x", bad);
        assert_eq!(
            words(&dir.read("sessions", 16).unwrap_err()),
            format!("its mode is {bad:04o}, not 0600")
        );
    }
    fs::remove_file(root.file()).unwrap();
    fs::create_dir(root.file()).unwrap();
    assert_eq!(
        words(&dir.read("sessions", 16).unwrap_err()),
        "is a directory"
    );
    fs::remove_dir(root.file()).unwrap();
    let real = root.web().join("real");
    fs::write(&real, b"x").unwrap();
    fs::set_permissions(&real, Permissions::from_mode(0o600)).unwrap();
    symlink(&real, root.file()).unwrap();
    assert_eq!(
        words(&dir.read("sessions", 16).unwrap_err()),
        "is a symlink"
    );
}

#[test]
fn a_file_that_cannot_be_looked_at_is_refused_and_not_absent() {
    let root = Root::new("barred");
    root.plant(b"x", 0o600);
    let dir = root.open();
    if root.bar() {
        let barred = dir.read("sessions", 16).unwrap_err();
        assert!(words(&barred).starts_with("unreadable: "), "{barred}");
    }
}

#[test]
fn a_file_of_another_user_is_refused_and_the_owners_is_read() {
    let root = Root::new("owner");
    root.plant(b"x", 0o600);
    let mut dir = root.open();
    let meta = fs::metadata(root.file()).unwrap();
    assert_eq!(
        prove_file(&root.file(), &meta, meta.uid(), FileMode::ReadWrite),
        Ok(()),
        "control"
    );
    assert_eq!(
        words(
            &prove_file(
                &root.file(),
                &meta,
                meta.uid().wrapping_add(1),
                FileMode::ReadWrite
            )
            .unwrap_err()
        ),
        "is owned by another user"
    );
    dir.owner = dir.owner.wrapping_add(1);
    assert_eq!(
        words(&dir.read("sessions", 16).unwrap_err()),
        "is owned by another user"
    );
}

#[test]
fn a_node_swapped_between_the_status_and_the_open_is_never_followed_or_trusted() {
    let root = Root::new("swap");
    let dir = root.open();
    let elsewhere = root.web().join("elsewhere");
    fs::write(&elsewhere, b"secret").unwrap();
    root.plant(b"x", 0o600);
    let (file, target) = (root.file(), elsewhere.clone());
    super::super::classified_hook::arm(&file, {
        let file = file.clone();
        move || {
            fs::remove_file(&file).unwrap();
            symlink(&target, &file).unwrap();
        }
    });
    let linked = dir.read("sessions", 16).unwrap_err();
    assert!(words(&linked).starts_with("unreadable: "), "{linked}");

    fs::remove_file(&file).unwrap();
    root.plant(b"x", 0o600);
    super::super::classified_hook::arm(&file, {
        let file = file.clone();
        move || fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap()
    });
    assert_eq!(
        words(&dir.read("sessions", 16).unwrap_err()),
        "its mode is 0644, not 0600",
        "the handle's own mode is read after the open"
    );
}

#[test]
fn a_publish_writes_the_whole_file_at_0600_and_never_through_a_planted_link() {
    let root = Root::new("publish");
    let dir = root.open();
    dir.publish("sessions", b"first").unwrap();
    assert_eq!(fs::read(root.file()).unwrap(), b"first");
    assert_eq!(mode(&root.file()), 0o600);
    let outside = root.web().join("outside");
    fs::write(&outside, b"keep").unwrap();
    fs::remove_file(root.file()).unwrap();
    symlink(&outside, root.file()).unwrap();
    dir.publish("sessions", b"second").unwrap();
    assert_eq!(fs::read(&outside).unwrap(), b"keep");
    assert!(!fs::symlink_metadata(root.file()).unwrap().is_symlink());
    assert_eq!(fs::read(root.file()).unwrap(), b"second");
    let names: Vec<_> = fs::read_dir(root.web())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "no temp stays: {names:?}");
}

#[test]
fn a_temp_name_that_is_taken_is_skipped_and_what_is_behind_it_stays() {
    let root = Root::new("temp");
    let dir = root.open();
    let next = TEMP.load(Ordering::Relaxed);
    let taken: Vec<PathBuf> = (next..next + 4)
        .map(|at| {
            root.web()
                .join(format!("sessions.{}.{at}.new", std::process::id()))
        })
        .collect();
    for path in &taken {
        fs::write(path, b"mine").unwrap();
    }
    dir.publish("sessions", b"new").unwrap();
    assert_eq!(fs::read(root.file()).unwrap(), b"new");
    for path in &taken {
        assert_eq!(fs::read(path).unwrap(), b"mine", "{}", path.display());
    }
}

#[test]
fn a_failed_publish_names_its_step_and_leaves_what_that_step_can_leave() {
    let root = Root::new("fault");
    let dir = root.open();
    dir.publish("sessions", b"old").unwrap();
    fault::arm(fault::Point::BeforeRename);
    let before = dir.publish("sessions", b"new").unwrap_err();
    assert_eq!(before.operation, "rename");
    assert_eq!(fs::read(root.file()).unwrap(), b"old", "before the rename");
    assert_eq!(fs::read_dir(root.web()).unwrap().count(), 1, "no temp");
    fault::arm(fault::Point::AfterRename);
    let after = dir.publish("sessions", b"new").unwrap_err();
    assert_eq!(after.operation, "sync the directory");
    assert_eq!(fs::read(root.file()).unwrap(), b"new", "after the rename");
    dir.publish("sessions", b"next")
        .unwrap_or_else(|why| panic!("control: {why}"));
}

#[test]
fn a_removal_is_proven_and_its_failed_step_is_named() {
    let root = Root::new("remove");
    let dir = root.open();
    dir.remove("sessions")
        .unwrap_or_else(|why| panic!("an absent file is gone: {why}"));
    dir.publish("sessions", b"x").unwrap();
    fault::arm(fault::Point::Remove);
    assert_eq!(dir.remove("sessions").unwrap_err().operation, "unlink");
    assert!(root.file().exists());
    fault::arm(fault::Point::AfterRemove);
    let unsynced = dir.remove("sessions").unwrap_err();
    assert_eq!(unsynced.operation, "sync the directory");
    assert!(!root.file().exists(), "gone, and not proven to stay gone");
    dir.remove("sessions")
        .unwrap_or_else(|why| panic!("control: {why}"));
    assert!(!root.file().exists());
    fs::create_dir(root.file()).unwrap();
    assert_eq!(dir.remove("sessions").unwrap_err().operation, "unlink");
}

#[test]
fn a_removal_that_cannot_be_looked_at_afterwards_is_not_proven() {
    let root = Root::new("unproven");
    let dir = root.open();
    dir.publish("sessions", b"x").unwrap();
    let web = root.web();
    super::super::classified_hook::arm(&root.file(), move || {
        fs::set_permissions(&web, Permissions::from_mode(0o000)).unwrap();
    });
    let unproven = dir.remove("sessions");
    let barred = fs::symlink_metadata(root.file())
        .is_err_and(|why| why.kind() == std::io::ErrorKind::PermissionDenied);
    if barred {
        assert_eq!(unproven.unwrap_err().operation, "prove it gone");
    } else {
        assert_eq!(unproven, Ok(()), "a superuser is not barred");
    }
}

#[test]
fn a_directory_that_was_replaced_while_held_fails_every_operation_and_is_not_written() {
    let root = Root::new("replaced");
    let dir = root.open();
    dir.publish("sessions", b"kept").unwrap();
    fs::rename(root.web(), root.0.join("aside")).unwrap();
    fs::create_dir(root.web()).unwrap();
    let replaced: [Result<(), String>; 3] = [
        dir.read("sessions", 16)
            .map(|_| ())
            .map_err(|why| why.to_string()),
        dir.publish("sessions", b"new")
            .map_err(|why: Failed| why.to_string()),
        dir.remove("sessions").map_err(|why| why.to_string()),
    ];
    for result in replaced {
        let why = result.unwrap_err();
        assert!(why.contains("was replaced while ae web runs"), "{why}");
    }
    assert_eq!(fs::read_dir(root.web()).unwrap().count(), 0);
    assert_eq!(fs::read(root.0.join("aside/sessions")).unwrap(), b"kept");
}
