//! The further account homes `ae init` offers: `$HOME/.claude-<s>` and
//! `$HOME/.codex-<s>`, each one client on an installed tool, added only on a yes.
//!
//! A home is eligible when `<s>` is safe as a client name, the entry is a real
//! directory (a link could point at the default home) and it holds that tool's
//! state. Only names and file types are read, never a file's content.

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
    (
        "claude",
        &[".claude.json", ".credentials.json"],
        &["projects"],
    ),
    ("codex", &["auth.json"], &["sessions"]),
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
            .is_some_and(|suffix| {
                !suffix.is_empty()
                    && suffix
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            })
    })
}

/// What `path` itself is; a link is a link, never its target.
#[allow(
    clippy::disallowed_methods,
    reason = "a door: init classifies a candidate account home and its markers without following links — see clippy.toml"
)]
fn entry(path: &Path) -> Option<fs::FileType> {
    fs::symlink_metadata(path).ok().map(|meta| meta.file_type())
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
                .any(|name| entry(&path.join(name)).is_some_and(|kind| !kind.is_dir()))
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
        write!(
            out,
            "Add client {} for account home ~/{}? [y/N]: ",
            home.client(),
            home.dir
        )?;
        out.flush()?;
        match super::read_answer(input)?.as_deref() {
            Some("y") => confirmed.push(home.clone()),
            Some("" | "n") => {}
            _ => return Ok(None),
        }
    }
    Ok(Some(confirmed))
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
