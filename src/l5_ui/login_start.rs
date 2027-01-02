//! The user's opt-in Aqua `LaunchAgent`. Only the next login loads it.

use std::fs;
use std::io::{self, BufRead as _, Read as _, Write};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};

use crate::{config, doctor, doors, install, shape, store};

pub(crate) const LAST: &str = "login-start.last";
const PLIST: &str = "Library/LaunchAgents/io.ae.login-start.plist";
const MARKER: &str = "<!-- Managed by ae login-start -->";
const NOTICE: &str = "It starts at your next login. After a restart with FileVault on, somebody must unlock the disk first.";
const ELSEWHERE: &str = "The login item covers only the default state root ~/.ae, not this one.";
const SYSTEM: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

fn home() -> io::Result<PathBuf> {
    doors::home()
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("need an absolute HOME"))
}

fn linked(home: &Path) -> bool {
    install::fixed_paths(home).is_ok_and(|paths| {
        install::current_public_version(&paths).is_ok()
            && paths
                .link
                .to_str()
                .and_then(doctor::resolve_on_path)
                .is_some()
    })
}

/// Keep the command's directory spelling, including stable package manager links.
fn render(home: &Path) -> io::Result<String> {
    let root = home.join(".ae");
    if shape::current().published_home() != Some(&root)
        || doors::ae_home().is_some_and(|p| !doors::same_path(&p, &root))
        || !linked(home)
    {
        return Err(io::Error::other(
            "use the installed ae and its own state root",
        ));
    }
    let invalid = || io::Error::other("cannot read the global profiles");
    let file = root.join("config");
    let text = config::read_present(&file)
        .map_err(|_| invalid())?
        .unwrap_or_default();
    let cfg = config::parse_identity_in(&file, &text).map_err(|_| invalid())?;
    let mut tools = vec!["tmux".to_owned(), "git".to_owned()];
    for (name, _) in &cfg.profiles {
        if let Some(cmd) = cfg.command(name, Some(home)).map_err(|_| invalid())?
            && let Some(tool) = doctor::executable_of(cmd.as_str())
        {
            tools.push(tool);
        }
    }
    let mut dirs = Vec::new();
    for tool in tools {
        if let Some(exe) = doctor::resolve_on_path(&tool)
            && exe.is_absolute()
            && let Some(dir) = exe.parent().map(Path::to_owned)
            && !SYSTEM.iter().any(|sys| dir == Path::new(sys))
            && !dirs.contains(&dir)
        {
            dirs.push(dir);
        }
    }
    if let Some(path) = doctor::search_path() {
        let order: Vec<_> = std::env::split_paths(&path).collect();
        dirs.sort_by_key(|dir| order.iter().position(|p| p == dir).unwrap_or(usize::MAX));
    }
    dirs.extend(SYSTEM.map(PathBuf::from));
    let path = std::env::join_paths(dirs).map_err(io::Error::other)?;
    let path = xml(Path::new(&path))?;
    let home = xml(home)?;
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
{MARKER}
<plist version="1.0"><dict>
<key>Label</key><string>io.ae.login-start</string>
<key>RunAtLoad</key><true/>
<!-- Let the detached update and conversation capture finish after the job exits. -->
<key>AbandonProcessGroup</key><true/>
<key>LimitLoadToSessionType</key><string>Aqua</string>
<key>ProgramArguments</key><array>
<string>{home}/.local/bin/ae</string><string>_login-start</string>
</array>
<key>WorkingDirectory</key><string>{home}</string>
<key>EnvironmentVariables</key><dict>
<key>HOME</key><string>{home}</string>
<key>PATH</key><string>{path}</string>
</dict></dict></plist>
"#
    ))
}

fn xml(path: &Path) -> io::Result<String> {
    let text = path
        .to_str()
        .filter(|s| !s.contains(char::is_control))
        .ok_or_else(|| io::Error::other("invalid path for a plist"))?;
    Ok(text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;"))
}

/// Only a missing path is off. Never follow a link or open a special file.
fn owned(home: &Path, create: bool) -> io::Result<bool> {
    let uid = store::node_meta(home)?.uid();
    for dir in [
        home.to_owned(),
        home.join("Library"),
        home.join("Library/LaunchAgents"),
    ] {
        let meta = match store::node_meta(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !create {
                    return Ok(false);
                }
                fs::DirBuilder::new().mode(0o700).create(&dir)?;
                store::node_meta(&dir)?
            }
            other => other?,
        };
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
            return Err(io::Error::other("unsafe directory"));
        }
    }
    let file = home.join(PLIST);
    match store::node_meta(&file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Ok(meta) if meta.is_file() && meta.uid() == uid => {}
        _ => return Err(io::Error::other("foreign file")),
    }
    let held = store::open_regular(&file)?;
    let owner = held.metadata()?.uid();
    let mut reader = io::BufReader::new(held);
    reader.skip_until(b'\n')?;
    let mut line = Vec::new();
    reader
        .take(MARKER.len() as u64 + 1)
        .read_to_end(&mut line)?;
    if owner != uid || line.strip_suffix(b"\n").unwrap_or(&line) != MARKER.as_bytes() {
        return Err(io::Error::other("foreign file"));
    }
    Ok(true)
}

fn change(home: &Path, enable: bool) -> io::Result<()> {
    let file = home.join(PLIST);
    if !enable {
        if owned(home, false)? {
            fs::remove_file(file)?;
        }
        return Ok(());
    }
    let text = render(home)?;
    if !owned(home, true)? {
        return crate::init::create_exclusive(&file, text.as_bytes(), 0o600);
    }
    store::publish_private_with(&file, text.as_bytes(), |temp, to| {
        if owned(home, false)? {
            fs::rename(temp, to)
        } else {
            Err(io::Error::other("file disappeared during update"))
        }
    })
}

fn status(home: &Path) -> &'static str {
    if store::node_meta(&home.join(PLIST)).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        return "off";
    }
    match owned(home, false) {
        Ok(false) => "off",
        Ok(true) if linked(home) => "on",
        Ok(true) => "broken link",
        Err(_) => "foreign file",
    }
}

/// Whether this call works on another state root than the one the login item
/// restores, the default `$HOME/.ae`: a declared `AE_HOME` counts, also where
/// an installed core does not use it.
fn elsewhere(home: &Path) -> bool {
    let root = home.join(".ae");
    let declared = doors::ae_home();
    let used = doors::state_root(shape::current());
    let mut named = declared.into_iter().chain(used);
    named.any(|path| path != root && !doors::same_path(&path, &root))
}

pub(crate) fn doctor_row(report: &mut doctor::Report) {
    use doctor::Level;
    if cfg!(target_os = "macos") {
        let home = home();
        let (level, word) = match home.as_deref().map(status) {
            Ok(state @ ("on" | "off")) => (Level::Ok, state),
            _ => (Level::Warn, "refused"),
        };
        if word == "off" {
            report.push(level, "login-start", word);
            return;
        }
        let words = if home.is_ok_and(|home| elsewhere(&home)) {
            ELSEWHERE
        } else {
            NOTICE
        };
        report.push(level, "login-start", &format!("{word}. {words}"));
    }
}

pub(crate) fn run(
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let word = tail.first().map_or("", String::as_str);
    if tail.len() != 1 || !matches!(word, "on" | "off" | "status") {
        writeln!(err, "Usage: ae login-start on|off|status")?;
        return Ok(2);
    }
    if !cfg!(target_os = "macos") {
        writeln!(err, "ae login-start is available only on macOS.")?;
        return Ok(1);
    }
    let home = home()?;
    let file = home.join(PLIST);
    if word == "status" {
        let state = status(&home);
        if state == "foreign file" {
            writeln!(out, "login-start: {state} {}", file.display())?;
        } else {
            writeln!(out, "login-start: {state}")?;
        }
        if let Ok(store::SourceRead::Ready(bytes)) =
            store::read_nofollow_capped(&home.join(".ae").join(LAST), 1024 * 1024)
            && let Some(line) = bytes.strip_suffix(b"\n")
            && let Ok(text) = std::str::from_utf8(line)
        {
            let clean = crate::board::terminal_text(text).replace('\t', " ");
            writeln!(out, "{clean}")?;
        }
        writeln!(out, "{NOTICE}")?;
    } else if let Err(why) = change(&home, word == "on") {
        writeln!(err, "ae login-start: {}: {why}", file.display())?;
        return Ok(1);
    } else {
        writeln!(out, "login-start: {word}")?;
    }
    Ok(0)
}
