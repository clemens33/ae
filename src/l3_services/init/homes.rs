//! The further account homes `ae init` offers: `$HOME/.claude-<s>` and
//! `$HOME/.codex-<s>`, each one client on an installed tool, added only on a yes.
//!
//! A home is eligible when `<s>` is safe as a client name, the entry is a real
//! directory (a link could point at the default home) and it holds that tool's
//! non-credential state: a regular file or a real directory of a known name.
//! Only names and file types are read, without following a link, never a file's
//! content.

use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

/// A tool, the files that mark its home and the directories that do.
type Marker = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

/// The tools that take `config_home=`.
const MARKERS: [Marker; 2] = [
    ("claude", &["history.jsonl"], &["projects"]),
    ("codex", &["history.jsonl"], &["sessions"]),
];

/// One offered home: its tool and its directory name under `$HOME`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Home {
    tool: &'static str,
    dir: String,
}

impl Home {
    /// The client name: the directory's without the leading dot.
    fn client(&self) -> &str {
        self.dir.trim_start_matches('.')
    }

    fn row(&self) -> String {
        format!(
            "{} = {} config_home=$HOME/{}",
            self.client(),
            self.tool,
            self.dir
        )
    }
}

/// The row a directory name belongs to, when its suffix is a safe name.
fn marker_of(dir: &str) -> Option<Marker> {
    let rest = dir.strip_prefix('.')?;
    MARKERS.into_iter().find(|(tool, _, _)| {
        rest.strip_prefix(tool)
            .and_then(|tail| tail.strip_prefix('-'))
            .is_some_and(|suffix| !suffix.is_empty() && crate::config::is_agent_name(rest))
    })
}

/// What `path` itself is; a link is a link, never its target.
fn entry(path: &Path) -> Option<fs::FileType> {
    crate::store::node_meta(path)
        .ok()
        .map(|meta| meta.file_type())
}

/// The eligible homes under `home` for the installed tools, in name order. A
/// directory that cannot be listed offers nothing.
#[allow(
    clippy::disallowed_methods,
    reason = "a door: init lists the home directory once for further account homes — see clippy.toml"
)]
pub(super) fn candidates(home: &Path, installed: impl Fn(&str) -> bool) -> Vec<Home> {
    let Ok(listing) = fs::read_dir(home) else {
        return Vec::new();
    };
    let mut homes: Vec<Home> = listing
        .filter_map(Result::ok)
        .filter_map(|item| {
            let dir = item.file_name().into_string().ok()?;
            let (tool, files, dirs) = marker_of(&dir)?;
            let path = home.join(&dir);
            if !installed(tool) || !entry(&path)?.is_dir() {
                return None;
            }
            let marked = files
                .iter()
                .any(|name| entry(&path.join(name)).is_some_and(|kind| kind.is_file()))
                || dirs
                    .iter()
                    .any(|name| entry(&path.join(name)).is_some_and(|kind| kind.is_dir()));
            marked.then_some(Home { tool, dir })
        })
        .collect();
    homes.sort_by(|left, right| left.dir.cmp(&right.dir));
    homes
}

/// Ask about each home. `None` is an answer that is neither yes nor no.
pub(super) fn confirm(
    homes: &[Home],
    input: &mut impl Read,
    out: &mut impl Write,
) -> io::Result<Option<Vec<Home>>> {
    let mut confirmed = Vec::new();
    for home in homes {
        let question = format!(
            "Add client {} for account home ~/{}? [y/N]: ",
            home.client(),
            home.dir
        );
        match super::retry(
            input,
            out,
            question.as_bytes(),
            "yes or no",
            |answer| match answer.to_ascii_lowercase().as_str() {
                "y" | "yes" => Some(true),
                "" | "n" | "no" => Some(false),
                _ => None,
            },
        ) {
            Ok(true) => confirmed.push(home.clone()),
            Ok(false) => {}
            Err(why) if why.kind() == io::ErrorKind::InvalidData => return Ok(None),
            Err(why) => return Err(why),
        }
    }
    Ok(Some(confirmed))
}

/// Keep the chosen lead on its own tool. For the other tool, use a
/// seeded high-effort profile (suffix `h`) even if it has no roster seat.
pub(super) fn starts(homes: &[Home], lead: &super::Seat) -> String {
    use std::fmt::Write as _;

    let mut lines = String::new();
    let chosen = lead.name();
    for home in homes {
        let profile = if lead.harness() == home.tool && !chosen.ends_with("orch") {
            chosen.as_str()
        } else if let Some(seed) = super::PROFILE_CATALOG
            .iter()
            .find(|seed| seed.harness == home.tool && seed.name.ends_with('h'))
        {
            seed.name
        } else {
            continue;
        };
        let client = home.client();
        let _ = writeln!(
            lines,
            "Start a lead on {client}: ae {client} --lead {profile}@{client}"
        );
    }
    lines
}

/// `text` with one client row per home, closing its `[clients]` section.
pub(super) fn with_rows(text: &str, homes: &[Home]) -> String {
    let mut output = String::with_capacity(text.len());
    let mut in_clients = false;
    for line in text.lines() {
        if line.starts_with('[') && line.ends_with(']') {
            in_clients = line == "[clients]";
        }
        if in_clients && line.is_empty() {
            for home in homes {
                output.push_str(&home.row());
                output.push('\n');
            }
            in_clients = false;
        }
        output.push_str(line);
        output.push('\n');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::candidates;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;

    #[test]
    fn offered_client_names_fit_the_config_label_limit() {
        let root = std::env::temp_dir().join(format!("aeh-labels{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut expected = Vec::new();
        for tool in ["claude", "codex"] {
            let suffix = "x".repeat(64 - tool.len() - 1);
            let valid = format!(".{tool}-{suffix}");
            let invalid = format!("{valid}x");
            for dir in [&valid, &invalid] {
                fs::create_dir_all(root.join(dir)).expect("home");
                fs::write(root.join(dir).join("history.jsonl"), "").expect("history");
            }
            expected.push(valid);
        }
        let offered: Vec<String> = candidates(&root, |_| true)
            .into_iter()
            .map(|home| home.dir)
            .collect();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(offered, expected);
    }

    #[test]
    fn only_a_regular_file_or_a_real_directory_marks_a_home() {
        // A short name: a socket path has a small limit.
        let root = std::env::temp_dir().join(format!("aeh{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in [
            ".claude-gone",
            ".claude-link",
            ".claude-ok",
            ".codex-dir",
            ".codex-ok",
            ".codex-s",
        ] {
            fs::create_dir_all(root.join(dir)).expect("home");
        }
        // No marker: a dangling link, a link to a file, a directory, a socket.
        symlink("nowhere", root.join(".claude-gone/history.jsonl")).expect("dangling");
        fs::write(root.join("target"), "{}").expect("target");
        symlink("../target", root.join(".claude-link/history.jsonl")).expect("link");
        fs::create_dir(root.join(".codex-dir/history.jsonl")).expect("directory");
        let _socket = UnixListener::bind(root.join(".codex-s/history.jsonl")).expect("socket");
        // Markers.
        fs::write(root.join(".claude-ok/history.jsonl"), "{}").expect("file");
        fs::create_dir(root.join(".codex-ok/sessions")).expect("sessions");

        let offered: Vec<String> = candidates(&root, |_| true)
            .into_iter()
            .map(|home| home.dir)
            .collect();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(offered, [".claude-ok", ".codex-ok"]);
    }
}
