//! Observe endpoint connections, child invocations and changes to owned state.

use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::cli::Runner;

use super::{PICTURE, Rig, capture};

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    path: PathBuf,
    mode: u32,
    inode: u64,
    modified: SystemTime,
    bytes: Option<Vec<u8>>,
}

fn snapshot(root: &Path) -> Vec<Entry> {
    let mut pending = vec![root.to_owned()];
    let mut tree = Vec::new();
    while let Some(path) = pending.pop() {
        let meta = fs::symlink_metadata(&path).expect("read fixture metadata");
        let bytes = if meta.is_dir() {
            for entry in fs::read_dir(&path).expect("read fixture directory") {
                pending.push(entry.expect("fixture directory entry").path());
            }
            None
        } else {
            assert!(meta.is_file(), "unexpected node at {}", path.display());
            Some(fs::read(&path).expect("read fixture bytes"))
        };
        tree.push(Entry {
            path,
            mode: meta.mode(),
            inode: meta.ino(),
            modified: meta.modified().expect("fixture modification time"),
            bytes,
        });
    }
    tree.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    tree
}

fn install_sentinels(rig: &Rig) {
    for bin in [
        "agy", "claude", "codex", "curl", "gemini", "git", "grok", "muse", "opencode", "ps", "tmux",
    ] {
        let path = format!("bin/{bin}");
        rig.write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"$0\" >> \"$HOME/invoked\"\nexit 99\n",
        );
        fs::set_permissions(rig.root().join(path), fs::Permissions::from_mode(0o755))
            .expect("executable process sentinel");
    }
}

fn guarded_command(rig: &Rig, url: &str) -> Runner {
    let socket = rig.root().join("private.sock");
    let mut command = rig.command();
    command
        .env("PATH", rig.root().join("bin"))
        .env("TMPDIR", rig.root().join("tmp"))
        .env("TMUX_TMPDIR", rig.root())
        .env("AE_TMUX_SERVER", &socket)
        .env("TMUX", format!("{},0,0", socket.display()))
        .env("TMUX_PANE", "%77")
        .env("XDG_CACHE_HOME", rig.root().join("cache"))
        .env("XDG_CONFIG_HOME", rig.root().join("xdg-config"))
        .env("XDG_STATE_HOME", rig.root().join("xdg-state"))
        .env("AE_TEST_GO_USAGE_URL", url)
        .env("AE_TEST_COPILOT_USAGE_URL", url)
        .env("HTTP_PROXY", url)
        .env("HTTPS_PROXY", url)
        .env("ALL_PROXY", url)
        .env("http_proxy", url)
        .env("https_proxy", url)
        .env("all_proxy", url)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .env_remove("AE_NO_AUTOSTART");
    command
}

#[test]
fn picture_asks_no_vendor_starts_no_process_and_writes_nothing() {
    let rig = Rig::new("offline");
    rig.config(
        r#"[workspace]
quota = on
version_probe = on
opencode_go_key_file = $HOME/dummy-go
copilot_token_file = $HOME/dummy-copilot
[profiles]
plain = codex -m gpt-6.2-sol -c model_reasoning_effort=high
agy = agy --model gemini-4-argon-high
go = "opencode --model opencode-go/gemini-4-argon#high"
copilot = opencode --model github-copilot/gpt-5
[profile_notes]
plain = good=build checked=2026-10-07
"#,
    );
    for file in ["dummy-go", "dummy-copilot"] {
        rig.write(file, "synthetic-fixture-credential\n");
        fs::set_permissions(rig.root().join(file), fs::Permissions::from_mode(0o600))
            .expect("private fixture credential");
    }
    install_sentinels(&rig);
    rig.write("tmp/exists", "");
    rig.write("state/sessions/fixture/meta", "schema=2\nmode=local\n");

    let listener = TcpListener::bind("127.0.0.1:0").expect("private loopback");
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let url = format!(
        "http://{}/fixture",
        listener.local_addr().expect("loopback address")
    );
    let before = snapshot(rig.root());
    let reply = capture(&mut guarded_command(&rig, &url), PICTURE).picture();
    reply
        .block("plain")
        .detail("good for: build (manual, checked 2026-10-07)");
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock),
        "picture opened a connection to a vendor seam or proxy: {reply:?}"
    );
    assert!(
        !rig.root().join("invoked").exists(),
        "picture invoked a PATH sentinel: {reply:?}"
    );
    assert_eq!(snapshot(rig.root()), before, "picture changed the fixture");
}
