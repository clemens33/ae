//! The busy-steer launch of the orchestrator's main codex seat: its own
//! version question, the config layers codex 0.177.4 reads, the two launch
//! pins, and the `steer_start.<slot>` / `steer_off.<slot>` record, with the one
//! judgement of it that the steer carry and the chat share ([`admitted`],
//! [`off`]). Nothing here delivers.

use std::path::{Path, PathBuf};

use crate::codex_config::{self, Conflict};
use crate::meta::{ProvenStart, Rows, SteerStart};
use crate::tool::{STEERED_RELEASES, SteeredRelease, steered_release};
use crate::toolversion::Seen;

/// Enter submits, so one Enter on a staged ask steers the running turn.
const SUBMIT_PIN: &str = r#"tui.keymap.composer.submit="enter""#;
/// The pane title names the active thread, which the steer reads.
const TITLE_PIN: &str = r#"tui.terminal_title=["session-id"]"#;
/// The largest config layer ae reads; a larger one is no layer ae can judge.
const LAYER_CAP: u64 = 1 << 20;
/// Codex's system layers on Unix: the system config and the legacy managed one.
pub(super) const SYSTEM_LAYERS: [&str; 2] =
    ["/etc/codex/config.toml", "/etc/codex/managed_config.toml"];

/// What a steer launch records about its pins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Steer {
    /// Both pins go in: `<release> <start>`, the `steer_start.<slot>` value.
    Pinned(String),
    /// Neither goes in: the first reason that holds, `steer_off.<slot>`.
    Off(&'static str),
}

impl Steer {
    /// The one record this start writes; `start` is the start a steer would bind
    /// to, `None` when it cannot be named.
    pub(super) fn row<'a>(&'a self, start: Option<&'a str>) -> crate::meta::SteerRow<'a> {
        match self {
            Self::Pinned(value) => crate::meta::SteerRow::Start(value),
            Self::Off(word) => crate::meta::SteerRow::Off(word, start),
        }
    }
}

/// Whether `slot` of the session whose meta is `meta` is the orchestrator
/// seat's main codex slot, by the one seat proof run's own [`super::seat_main`]
/// asks: the role and, once, this state root's seat overlay. The one seat a
/// busy steer is for.
pub(super) fn applies(meta: &[u8], slot: &str, tool: crate::tool::ToolKind) -> bool {
    applies_in(
        meta,
        slot,
        tool,
        crate::doors::state_root(crate::shape::current()).as_deref(),
    )
}

/// [`applies`] against state root `root`.
pub(crate) fn applies_in(
    meta: &[u8],
    slot: &str,
    tool: crate::tool::ToolKind,
    root: Option<&Path>,
) -> bool {
    tool == crate::tool::ToolKind::steered()
        && slot == crate::watchdog::MAIN_SLOT
        && root.is_some_and(|root| crate::meta::is_seat(meta, root))
}

/// The whole steer start `meta` records for `slot`'s current launch, and the
/// measured entry of its release: the one proof that both pins went in, after
/// every check ae makes now ([`crate::meta::STEER_CHECK`]).
pub(crate) fn admitted(
    meta: &[u8],
    slot: &str,
) -> Result<(SteerStart, &'static SteeredRelease), &'static str> {
    let Rows::Valid(found) = crate::meta::steer_start(meta, slot) else {
        return Err("no steer start is recorded");
    };
    if !crate::meta::steer_checked(meta, slot) {
        return Err("the recorded start did not pass every check");
    }
    let measured = steered_release(&found.release)
        .filter(|_| current(meta, slot, &found.start))
        .ok_or("the recorded start is not this launch of a measured codex")?;
    Ok((found, measured))
}

/// Whether `start` is of the launch `meta` names for `slot` now. A resume keeps
/// the launch id, so this alone does not say the process still runs.
fn current(meta: &[u8], slot: &str, start: &ProvenStart) -> bool {
    crate::meta::sole_value(meta, &format!("launch_id.{slot}")) == Some(start.launch_id.as_bytes())
}

/// Whether `start` is the newest start `meta` records for `slot`: of its current
/// launch and, when a `launched.<slot>` row stands, the one that row names.
/// `_run` writes that row first, so a start whose steer record was never
/// written does not pass for the one before it.
fn newest(meta: &[u8], slot: &str, start: &ProvenStart) -> bool {
    current(meta, slot, start)
        && match crate::meta::launched(meta, slot) {
            Rows::Absent => true,
            Rows::Valid(launched) => {
                launched.start == format!("{slot}:{}:{}", start.launch_id, start.pid)
            }
            Rows::Damaged(_) => false,
        }
}

/// Why a busy steer of a seat is off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Off {
    /// The running start recorded this reason.
    Reason(String),
    /// No whole record is proved to be the running start's. The start the meta
    /// names now, whole or not, so that a newer one is told apart.
    Unrecorded(String),
}

/// Why `slot` cannot be steered while its turn runs, as `meta` records it under
/// state root `root`; `None` when it can, or is not the one seat a steer is for
/// ([`applies_in`]). `runs` says whether a recorded start is the process it
/// names, still running. A record that is not UTF-8 explains nothing: the steer
/// refuses it whole.
pub(crate) fn off(
    meta: &[u8],
    slot: &str,
    root: Option<&Path>,
    runs: impl Fn(&ProvenStart) -> bool,
) -> Option<Off> {
    let tool = crate::meta::Meta::parse(&String::from_utf8_lossy(meta))
        .roster()
        .iter()
        .find(|entry| entry.slot == slot)
        .and_then(|entry| entry.binary.as_deref())
        .and_then(crate::tool::ToolKind::from_known_binary_name)?;
    if !applies_in(meta, slot, tool, root) {
        return None;
    }
    let unrecorded = || {
        let row = |key: &str| {
            crate::meta::sole_value(meta, &format!("{key}{slot}"))
                .map(String::from_utf8_lossy)
                .unwrap_or_default()
        };
        let (launch, start) = (row("launch_id."), row(crate::meta::LAUNCHED_PREFIX));
        Off::Unrecorded(format!("{launch} {start}"))
    };
    let whole = std::str::from_utf8(meta).is_ok();
    // An admitted start is judged as the steer judges it: by its live process.
    if let Ok((found, _)) = admitted(meta, slot) {
        return (!whole || !runs(&found.start)).then(unrecorded);
    }
    let proved = |start: &ProvenStart| whole && newest(meta, slot, start) && runs(start);
    let reason = match crate::meta::steer_off(meta, slot) {
        Rows::Valid(off) if proved(&off.start) => {
            reason(&off.word, &crate::meta::tool_version(meta, slot))
        }
        _ => None,
    };
    Some(reason.map_or_else(unrecorded, Off::Reason))
}

/// What the recorded `word` means to the human, `seen` being the release of the
/// same start. `None` for a word or a release that explains nothing: an ae that
/// admits fewer releases wrote it.
fn reason(word: &str, seen: &Rows<Seen>) -> Option<String> {
    let text = match (word, seen) {
        ("version", Rows::Valid(Seen::Release(release))) => {
            if steered_release(release).is_some() {
                return None;
            }
            let measured: Vec<&str> = STEERED_RELEASES.iter().map(|entry| entry.release).collect();
            return Some(format!(
                "codex {release} is not measured (measured: {})",
                measured.join(", ")
            ));
        }
        ("version", Rows::Valid(Seen::Unknown(why))) => {
            return Some(format!("the codex version is unknown ({})", why.word()));
        }
        ("directory", _) => "codex starts in another directory than ae recorded",
        ("config", _) => "a codex config file cannot be read whole",
        ("keymap", _) => "the codex config binds Enter, submit or queue",
        ("title", _) => "the codex config sets the terminal title",
        _ => return None,
    };
    Some(text.to_owned())
}

/// What this start may pin: a measured release ([`STEERED_RELEASES`]); on an
/// exact resume, a launch directory that is the work directory ae recorded for the seat, the
/// `-C` value both pins carry ([`pin`]); and no config layer that binds
/// submit, binds a plain Enter or sets the title. Codex walks the parents of
/// the `-C` path as written, so only that same path, not another spelling of
/// it, keeps the layers judged at the launch directory the ones codex reads.
/// An argv that selects a conversation itself ([`selects_elsewhere`]) holds
/// the same way: codex reloads its config at that thread's directory.
/// `start` is the start a version proof names, `None` when the start cannot
/// be named.
pub(super) fn decide(
    seen: &crate::toolversion::Seen,
    start: Option<String>,
    layers: &Layers<'_>,
) -> Steer {
    let measured = match seen {
        Seen::Release(release) => steered_release(release),
        Seen::Unknown(_) => None,
    };
    let (Some(measured), Some(start)) = (measured, start) else {
        return Steer::Off("version");
    };
    let composed = layers.resume_dir.as_deref();
    if selects_elsewhere(layers.argv, composed.is_some())
        || composed.is_some_and(|dir| layers.cwd.as_deref() != Some(Path::new(dir)))
    {
        return Steer::Off("directory");
    }
    match layers.conflict() {
        Some(conflict) => Steer::Off(conflict.word()),
        None => Steer::Pinned(format!("{} {start}", measured.release)),
    }
}

/// The codex 0.177.4 subcommands that open a conversation codex selects
/// itself: a previous thread, a fork of one, or the agent command center.
const SELECTING: [&str; 3] = ["resume", "fork", "agents"];

/// Whether `argv` selects a conversation ae did not compose: a [`SELECTING`]
/// word before a `--`, other than the one `resume` of the exact resume ae
/// composed (`composed`). Codex then resumes, forks or switches to a thread
/// whose recorded directory ae does not know, and reloads its config there.
fn selects_elsewhere(argv: &[String], composed: bool) -> bool {
    let mut selecting = argv
        .iter()
        .skip(1)
        .take_while(|word| *word != "--")
        .filter(|word| SELECTING.contains(&word.as_str()));
    match (selecting.next(), selecting.next()) {
        (None, _) => false,
        (Some(only), None) => !(composed && only == "resume"),
        _ => true,
    }
}

/// Put both pins into a codex argv: behind every word, before a `--`, after
/// which no word is an option, and before the seat's tier pair, which stays
/// the last `-c` pair (`apply_tier`). On a resume they stand behind
/// `resume <id>` beside the pairs `compose` moved there: codex 0.177.4 merges
/// the overrides before the subcommand first and the subcommand's own after
/// them (`finalize_resume_interactive`), so a pair there outranks an earlier
/// pair of the same key. On an exact resume, `-C <resume_dir>` goes in
/// first: codex 0.177.4 then resumes in that directory without asking and
/// reloads its config there, never at the directory the conversation
/// recorded last (`effective_resume_cwd_mode`, `ConfigBuilder::build`).
pub(super) fn pin(argv: &mut Vec<String>, tool: crate::tool::ToolKind, resume_dir: Option<&str>) {
    let moved = resume_dir.into_iter().flat_map(|dir| ["-C", dir]);
    let pins = moved.chain(["-c", SUBMIT_PIN, "-c", TITLE_PIN]);
    splice(argv, tool, pins);
}

/// The title pin alone, at the same place: the pane title names the thread the Codex queue
/// writes to.
pub(super) fn pin_title(argv: &mut Vec<String>, tool: crate::tool::ToolKind) {
    splice(argv, tool, ["-c", TITLE_PIN]);
}

fn splice<'a>(
    argv: &mut Vec<String>,
    tool: crate::tool::ToolKind,
    pins: impl IntoIterator<Item = &'a str>,
) {
    let end = argv
        .iter()
        .skip(1)
        .position(|word| word == "--")
        .map_or(argv.len(), |at| at + 1);
    let tier = [crate::meta::Tier::Fast, crate::meta::Tier::Standard]
        .into_iter()
        .filter_map(|tier| tool.tier_argv(tier))
        .map(|words| words.split_whitespace().collect::<Vec<_>>())
        .find(|words| {
            end.checked_sub(words.len())
                .filter(|&from| from >= 1)
                .and_then(|from| argv.get(from..end))
                .is_some_and(|found| found.iter().map(String::as_str).eq(words.iter().copied()))
        })
        .map_or(0, |words| words.len());
    let at = end - tier;
    argv.splice(at..at, pins.into_iter().map(str::to_owned));
}

/// How a start reads one variable of the tool's own environment.
pub(super) type EnvRead<'a> = Box<dyn Fn(&str) -> Option<String> + 'a>;

/// What a start's layers are read from: its argv, its environment and the
/// working directory the tool starts in.
pub(super) struct Layers<'a> {
    pub(super) argv: &'a [String],
    /// The value `name` has in the tool's own environment.
    pub(super) env: EnvRead<'a>,
    pub(super) cwd: Option<PathBuf>,
    /// On an exact resume, the work directory ae recorded for the seat.
    pub(super) resume_dir: Option<String>,
}

impl Layers<'_> {
    /// The worst conflict over every layer codex 0.177.4 reads that ae can
    /// read: the system and legacy managed files, `$CODEX_HOME`'s config,
    /// legacy managed config and each selected profile file, the working
    /// directory's `config.toml`, every `.codex/config.toml` from there up to
    /// the filesystem root ([`project_dirs`]), and the argv overrides. A layer
    /// that is there but cannot be read whole is [`Conflict::Config`].
    fn conflict(&self) -> Option<Conflict> {
        self.judge().0
    }

    /// Whether the terminal title may be the person's: an override or a layer sets it, or ae
    /// cannot read a layer whole.
    pub(super) fn titled(&self) -> bool {
        let (worst, title) = self.judge();
        let argued = self.argv.iter().any(|word| word.contains("terminal_title"));
        title || argued || worst == Some(Conflict::Config)
    }

    /// [`Self::conflict`], and whether a layer file sets the title under a worse conflict too.
    fn judge(&self) -> (Option<Conflict>, bool) {
        let mut worst = codex_config::argv(self.argv);
        let mut title = false;
        let mut profiles = match codex_config::argv_profiles(self.argv) {
            Ok(names) => names,
            Err(conflict) => return (Some(conflict), title),
        };
        let (Some(home), Some(cwd)) = (self.home(), self.cwd.as_deref()) else {
            return (Some(Conflict::Config), title);
        };
        let mut files: Vec<PathBuf> = SYSTEM_LAYERS.iter().map(PathBuf::from).collect();
        files.push(home.join("config.toml"));
        files.push(home.join("managed_config.toml"));
        files.push(cwd.join("config.toml"));
        files.extend(project_dirs(cwd).map(|dir| dir.join(".codex/config.toml")));
        for file in &files {
            let layer = read_layer(file);
            title |= layer.title;
            worst = worst.max(layer.conflict);
            profiles.extend(layer.profiles);
        }
        for name in profiles {
            if !plain_name(&name) {
                return (Some(Conflict::Config), title);
            }
            let layer = read_layer(&home.join(format!("{name}.config.toml")));
            title |= layer.title;
            worst = worst.max(layer.conflict);
        }
        (worst, title)
    }

    /// `$CODEX_HOME`, else `$HOME/.codex`, as the tool's environment names
    /// it; `None` when neither names an absolute directory.
    fn home(&self) -> Option<PathBuf> {
        let home = match (self.env)("CODEX_HOME") {
            Some(home) => PathBuf::from(home),
            None => PathBuf::from((self.env)("HOME")?).join(".codex"),
        };
        home.is_absolute().then_some(home)
    }
}

/// Every directory from `cwd` up to the filesystem root. Codex 0.177.4 reads
/// `.codex/config.toml` from its working directory up to its project root,
/// which its markers decide (a `.git` it can follow, `project_root_markers`
/// from any layer or `-c`); that root is always one of these directories, so
/// reading them all never misses a layer codex reads, at the price of holding
/// for one above the root that codex skips.
pub(super) fn project_dirs(cwd: &Path) -> impl Iterator<Item = &Path> {
    cwd.ancestors()
}

/// One file name, as codex joins a profile name to its home.
pub(super) fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// One layer read through a link, as codex reads it: absent is no layer, and
/// anything but a regular file ae can read whole is [`Conflict::Config`].
fn read_layer(path: &Path) -> codex_config::Layer {
    let unread = codex_config::Layer {
        conflict: Some(Conflict::Config),
        ..codex_config::Layer::default()
    };
    match layer_bytes(path) {
        Ok(Some(bytes)) => codex_config::layer(&bytes),
        Ok(None) => codex_config::Layer::default(),
        Err(()) => unread,
    }
}

/// Both steer and slim follow links and require a complete, bounded regular file.
pub(super) fn layer_bytes(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    let canonical = match std::fs::canonicalize(path) {
        Ok(canonical) => canonical,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    match crate::store::read_capped(&canonical, LAYER_CAP) {
        Ok(crate::store::SourceRead::Ready(bytes)) => Ok(Some(bytes)),
        Ok(crate::store::SourceRead::Absent) => Ok(None),
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        Layers, Off, SUBMIT_PIN, Steer, TITLE_PIN, admitted, applies_in, decide, off, pin,
        plain_name, project_dirs, read_layer,
    };
    use crate::codex_config::Conflict;
    use crate::toolversion::{Seen, Why};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!("ae-steer-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("scratch root");
            Self(root)
        }

        fn put(&self, relative: &str, text: &str) -> PathBuf {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("scratch dirs");
            std::fs::write(&path, text).expect("scratch file");
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| (*word).to_owned()).collect()
    }

    fn layers<'a>(argv: &'a [String], home: &'a Path, cwd: &Path) -> Layers<'a> {
        Layers {
            argv,
            env: Box::new(move |name: &str| {
                (name == "CODEX_HOME").then(|| home.display().to_string())
            }),
            cwd: Some(cwd.to_path_buf()),
            resume_dir: None,
        }
    }

    #[test]
    fn both_pins_ride_behind_every_word_and_before_a_double_dash() {
        let codex = crate::tool::ToolKind::Codex;
        let mut fresh = words(&["codex", "-a", "never", "start the task"]);
        pin(&mut fresh, codex, None);
        assert_eq!(
            fresh,
            words(&[
                "codex",
                "-a",
                "never",
                "start the task",
                "-c",
                r#"tui.keymap.composer.submit="enter""#,
                "-c",
                r#"tui.terminal_title=["session-id"]"#,
            ])
        );
        let mut resumed = words(&["codex", "resume", "id", "--", "--literal"]);
        pin(&mut resumed, codex, None);
        assert_eq!(resumed[..3], words(&["codex", "resume", "id"])[..]);
        assert_eq!(resumed[3], "-c");
        assert_eq!(resumed[7..], words(&["--", "--literal"])[..]);
        let mut leading = words(&["--", "x"]);
        pin(&mut leading, codex, None);
        assert_eq!(
            leading[..2],
            words(&["--", "x"])[..],
            "the program word is never a separator"
        );
        let mut fast = words(&["codex", "resume", "id", "-c", "service_tier=priority"]);
        pin(&mut fast, codex, None);
        assert_eq!(fast[3..7], words(&["-c", SUBMIT_PIN, "-c", TITLE_PIN])[..]);
        assert_eq!(
            fast[7..],
            words(&["-c", "service_tier=priority"])[..],
            "the tier pair stays the last -c pair"
        );
        let mut standard = words(&["codex", "-c", "service_tier=default", "--", "x"]);
        pin(&mut standard, codex, None);
        assert_eq!(
            standard[5..],
            words(&["-c", "service_tier=default", "--", "x"])[..]
        );
        let mut bare = words(&["-c", "service_tier=priority"]);
        pin(&mut bare, codex, None);
        assert_eq!(
            bare[..2],
            words(&["-c", "service_tier=priority"])[..],
            "the program word stays first"
        );
    }

    /// The orchestrator seat's meta under `/state`, with `rows` after it.
    fn seat(rows: &str) -> String {
        format!(
            "session=fx\nmeta_agent=true\nlocal_config=/state/orchestrator.config\n\
             seat.main=lead\nagent_bin.main=codex\nlaunch_id.main=L\n{rows}"
        )
    }

    fn judged(meta: &str, runs: bool) -> Option<Off> {
        off(
            meta.as_bytes(),
            "main",
            Some(Path::new("/state")),
            |start| runs && start.pid == 7 && start.identity == "A",
        )
    }

    #[test]
    fn a_steer_that_is_off_is_explained_only_by_the_running_starts_own_record() {
        let refused = "version.main=0.179.0\nsteer_off.main=version\n";
        let own = format!("{refused}steer_off_start.main=main:L:7:A\n");
        let says = |text: &str| Some(Off::Reason(text.to_owned()));
        assert_eq!(
            judged(&seat(&own), true),
            says("codex 0.179.0 is not measured (measured: 0.177.4, 0.178.0)")
        );
        assert_eq!(
            judged(&seat(&own).replacen("0.179.0", "unknown timeout", 1), true),
            says("the codex version is unknown (timeout)")
        );
        for (word, text) in [
            (
                "directory",
                "codex starts in another directory than ae recorded",
            ),
            ("config", "a codex config file cannot be read whole"),
            ("keymap", "the codex config binds Enter, submit or queue"),
            ("title", "the codex config sets the terminal title"),
        ] {
            let meta = seat(&own).replacen("=version\n", &format!("={word}\n"), 1);
            assert_eq!(judged(&meta, true), says(text), "{word}");
        }
        for (name, rows, runs) in [
            ("no record", String::new(), true),
            ("a record without its start", refused.to_owned(), true),
            ("an ended process", own.clone(), false),
            ("another launch", own.replace(":L:", ":K:"), true),
            (
                "a newer start",
                format!(
                    "{own}launched.main=main:L:8\nlaunched_model.main=-\nlaunched_effort.main=-\n"
                ),
                true,
            ),
            (
                "a damaged newest start",
                format!("{own}launched.main=main:L:7\n"),
                true,
            ),
            (
                "a release this ae admits",
                own.replace("0.179.0", "0.178.0"),
                true,
            ),
            (
                "a word ae does not write",
                own.replace("=version\n", "=mood\n"),
                true,
            ),
        ] {
            assert!(
                matches!(judged(&seat(&rows), runs), Some(Off::Unrecorded(_))),
                "{name}"
            );
        }
        let same =
            format!("{own}launched.main=main:L:7\nlaunched_model.main=-\nlaunched_effort.main=-\n");
        assert!(matches!(judged(&seat(&same), true), Some(Off::Reason(_))));
    }

    #[test]
    fn a_steer_that_is_on_and_every_other_seat_say_nothing() {
        for release in ["0.177.4", "0.178.0"] {
            let start = format!("steer_start.main={release} main:L:7:A\n");
            for check in [
                "",
                "steer_check.main=1\n",
                "steer_check.main=\n",
                "steer_check.main=2\nsteer_check.main=2\n",
                "steer_check.main\nsteer_check.main=2\n",
                "steer_check.main=2\nsteer_check.main\r\n",
                "steer_check.main=2 \n",
                "steer_check.main=22\n",
                "steer_check.worker.0=2\n",
            ] {
                let older = seat(&format!("{start}{check}"));
                assert!(admitted(older.as_bytes(), "main").is_err(), "{check:?}");
                assert!(
                    matches!(judged(&older, true), Some(Off::Unrecorded(_))),
                    "{check:?}"
                );
            }
            let meta = seat(&format!("{start}steer_check.main=2\n"));
            assert!(admitted(meta.as_bytes(), "main").is_ok(), "{release}");
            assert_eq!(judged(&meta, true), None, "{release}");
            let odd = format!("{meta}launched.main=main:L:7\n");
            assert_eq!(judged(&odd, true), None, "the steer reads no launched row");
            assert!(
                matches!(judged(&meta, false), Some(Off::Unrecorded(_))),
                "an ended start"
            );
        }
        for row in [
            "steer_start.main=0.178.0 main:L:7:A\nsteer_check.main=2\n",
            "version.main=0.179.0\nsteer_off.main=version\nsteer_off_start.main=main:L:7:A\n",
        ] {
            let mut meta = seat(row).into_bytes();
            meta.extend_from_slice(b"note=\xff\n");
            let root = Some(Path::new("/state"));
            assert!(
                matches!(off(&meta, "main", root, |_| true), Some(Off::Unrecorded(_))),
                "not UTF-8: {row}"
            );
        }
        let later = seat("steer_start.main=0.179.0 main:L:7:A\nsteer_check.main=2\n");
        assert!(admitted(later.as_bytes(), "main").is_err());
        assert_eq!(judged(&later, true), Some(Off::Unrecorded("L ".to_owned())));
        // A resume keeps the launch id: the start its first row names differs.
        let resumed = format!("{later}launched.main=main:L:8\n");
        assert_eq!(
            judged(&resumed, true),
            Some(Off::Unrecorded("L main:L:8".to_owned()))
        );
        let off_row =
            "version.main=0.179.0\nsteer_off.main=version\nsteer_off_start.main=main:L:7:A\n";
        let claude = seat(off_row).replacen("=codex\n", "=claude\n", 1);
        assert_eq!(judged(&claude, true), None, "another tool");
        let plain = seat(off_row).replacen("meta_agent=true\n", "", 1);
        assert_eq!(judged(&plain, true), None, "no orchestrator role");
    }

    #[test]
    fn only_the_measured_release_and_a_named_start_pin_and_a_conflict_names_why() {
        let root = Scratch::new("decide");
        let home = root.0.join("home");
        let cwd = root.0.join("work");
        std::fs::create_dir_all(&cwd).expect("work dir");
        let argv = words(&["codex"]);
        let release = Seen::Release("0.177.4".to_owned());
        let start = || Some("main:L:1:X".to_owned());
        assert_eq!(
            decide(&release, start(), &layers(&argv, &home, &cwd)),
            Steer::Pinned("0.177.4 main:L:1:X".to_owned())
        );
        let newer = Seen::Release("0.178.0".to_owned());
        assert_eq!(
            decide(&newer, start(), &layers(&argv, &home, &cwd)),
            Steer::Pinned("0.178.0 main:L:1:X".to_owned())
        );
        for seen in [
            Seen::Release("0.177.3".to_owned()),
            Seen::Release("0.177.40".to_owned()),
            Seen::Release("0.178.1".to_owned()),
            Seen::Release("0.179.0".to_owned()),
            Seen::Unknown(Why::Timeout),
        ] {
            assert_eq!(
                decide(&seen, start(), &layers(&argv, &home, &cwd)),
                Steer::Off("version")
            );
        }
        assert_eq!(
            decide(&release, None, &layers(&argv, &home, &cwd)),
            Steer::Off("version")
        );
        root.put("home/config.toml", "[tui]\nterminal_title = []\n");
        assert_eq!(
            decide(&release, start(), &layers(&argv, &home, &cwd)),
            Steer::Off("title")
        );
        assert_eq!(
            Steer::Off("title").row(Some("main:L:7:A")),
            crate::meta::SteerRow::Off("title", Some("main:L:7:A"))
        );
        assert_eq!(
            Steer::Pinned("v s".to_owned()).row(None),
            crate::meta::SteerRow::Start("v s")
        );
    }

    #[test]
    fn every_layer_codex_reads_is_judged_and_the_worst_wins() {
        let root = Scratch::new("layers");
        let home = root.0.join("home");
        let project = root.0.join("repo");
        let cwd = project.join("sub/dir");
        std::fs::create_dir_all(&cwd).expect("work dir");
        std::fs::create_dir_all(project.join(".git")).expect("project root marker");
        let plain = words(&["codex"]);
        let judge = |argv: &[String]| layers(argv, &home, &cwd).conflict();
        assert_eq!(judge(&plain), None);
        // The project chain: from the working dir up to the marked root.
        let nested = root.put(
            "repo/sub/.codex/config.toml",
            "[tui]\nterminal_title = []\n",
        );
        assert_eq!(judge(&plain), Some(Conflict::Title));
        std::fs::remove_file(nested).expect("drop layer");
        let at_root = root.put(
            "repo/.codex/config.toml",
            "[tui.keymap.composer]\nsubmit = 'f1'\n",
        );
        assert_eq!(judge(&plain), Some(Conflict::Keymap));
        std::fs::remove_file(at_root).expect("drop layer");
        // A nearer marker codex may not follow hides nothing: an empty `.git`
        // in `sub` with the layer above it.
        std::fs::create_dir_all(project.join("sub/.git")).expect("empty nearer marker");
        let beyond = root.put("repo/.codex/config.toml", "[tui]\nterminal_title = []\n");
        assert_eq!(judge(&plain), Some(Conflict::Title));
        std::fs::remove_file(beyond).expect("drop layer");
        // Above the marked root is read too: the superset.
        let above = root.put(".codex/config.toml", "[tui]\nterminal_title = []\n");
        assert_eq!(judge(&plain), Some(Conflict::Title));
        std::fs::remove_file(above).expect("drop layer");
        assert_eq!(judge(&plain), None);
        // The working directory's own config.toml.
        let own = root.put("repo/sub/dir/config.toml", "[tui\n");
        assert_eq!(judge(&plain), Some(Conflict::Config));
        std::fs::remove_file(own).expect("drop layer");
        // A profile file the argv or a layer selects, and only then.
        root.put("home/work.config.toml", "[tui]\nterminal_title = []\n");
        assert_eq!(judge(&plain), None);
        assert_eq!(
            judge(&words(&["codex", "-p", "work"])),
            Some(Conflict::Title)
        );
        assert_eq!(
            judge(&words(&["codex", "-p", "../x"])),
            Some(Conflict::Config)
        );
        assert_eq!(judge(&words(&["codex", "-p"])), Some(Conflict::Config));
        let selecting = root.put("home/config.toml", "profile = \"work\"\n");
        assert_eq!(judge(&plain), Some(Conflict::Title));
        std::fs::remove_file(selecting).expect("drop layer");
        root.put(
            "home/managed_config.toml",
            "[tui.keymap.global]\nsubmit = 'x'\n",
        );
        assert_eq!(judge(&plain), Some(Conflict::Keymap));
        // The argv itself, beside a title layer: the worse word wins.
        root.put("home/config.toml", "[tui]\nterminal_title = []\n");
        assert_eq!(
            judge(&words(&["codex", "-c", "tui.keymap.composer.submit=x"])),
            Some(Conflict::Keymap)
        );
        // No home, or no working directory, is no layer ae can judge.
        let homeless = Layers {
            argv: &plain,
            env: Box::new(|_: &str| None),
            cwd: Some(cwd.clone()),
            resume_dir: None,
        };
        assert_eq!(homeless.conflict(), Some(Conflict::Config));
        let relative = Layers {
            argv: &plain,
            env: Box::new(|name: &str| (name == "CODEX_HOME").then(|| "rel/home".to_owned())),
            cwd: Some(cwd.clone()),
            resume_dir: None,
        };
        assert_eq!(relative.conflict(), Some(Conflict::Config));
        let nowhere = Layers {
            argv: &plain,
            env: Box::new(|name: &str| {
                (name == "CODEX_HOME").then(|| "/nonexistent-ae".to_owned())
            }),
            cwd: None,
            resume_dir: None,
        };
        assert_eq!(nowhere.conflict(), Some(Conflict::Config));
    }

    #[test]
    fn home_falls_back_to_dot_codex_under_home() {
        let fallback = Layers {
            argv: &[],
            env: Box::new(|name: &str| (name == "HOME").then(|| "/h".to_owned())),
            cwd: None,
            resume_dir: None,
        };
        assert_eq!(fallback.home(), Some(PathBuf::from("/h/.codex")));
        let explicit = Layers {
            argv: &[],
            env: Box::new(|name: &str| match name {
                "CODEX_HOME" => Some("/c".to_owned()),
                "HOME" => Some("/h".to_owned()),
                _ => None,
            }),
            cwd: None,
            resume_dir: None,
        };
        assert_eq!(explicit.home(), Some(PathBuf::from("/c")));
    }

    #[test]
    fn a_layer_is_read_through_a_link_and_anything_unreadable_is_config() {
        let root = Scratch::new("read");
        let target = root.put("dotfiles/config.toml", "[tui]\nterminal_title = []\n");
        let link = root.0.join("home/config.toml");
        std::fs::create_dir_all(link.parent().expect("home")).expect("home dir");
        std::os::unix::fs::symlink(&target, &link).expect("linked layer");
        assert_eq!(read_layer(&link).conflict, Some(Conflict::Title));
        assert_eq!(
            read_layer(&root.0.join("absent.toml")),
            crate::codex_config::Layer::default()
        );
        let dangling = root.0.join("home/dangling.toml");
        std::os::unix::fs::symlink(root.0.join("gone"), &dangling).expect("dangling link");
        assert_eq!(read_layer(&dangling), crate::codex_config::Layer::default());
        std::fs::create_dir_all(root.0.join("dir.toml")).expect("a directory");
        assert_eq!(
            read_layer(&root.0.join("dir.toml")).conflict,
            Some(Conflict::Config)
        );
        let big = root.put("big.toml", &"#".repeat((1 << 20) + 1));
        assert_eq!(read_layer(&big).conflict, Some(Conflict::Config));
        let fits = root.put("fits.toml", &"#".repeat(1 << 20));
        assert_eq!(read_layer(&fits).conflict, None);
    }

    #[test]
    fn an_exact_resume_pins_its_recorded_work_directory_or_nothing() {
        let root = Scratch::new("resume");
        let home = root.0.join("home");
        let cwd = root.0.join("work");
        std::fs::create_dir_all(&cwd).expect("work dir");
        let release = Seen::Release("0.177.4".to_owned());
        let start = || Some("main:L:1:X".to_owned());
        let plain = words(&["codex", "resume", "id"]);
        let judge = |argv: &[String], dir: &Path| {
            let mut judged = layers(argv, &home, &cwd);
            judged.resume_dir = Some(dir.display().to_string());
            decide(&release, start(), &judged)
        };
        assert_eq!(
            judge(&plain, &cwd),
            Steer::Pinned("0.177.4 main:L:1:X".to_owned())
        );
        assert_eq!(
            judge(&plain, &root.0.join("other")),
            Steer::Off("directory")
        );
        // Codex reads the project layers above the `-C` path as written, so
        // another spelling of the launch directory is another config root.
        let alias = root.0.join("alias");
        std::fs::create_dir_all(&alias).expect("alias parent");
        std::os::unix::fs::symlink(&cwd, alias.join("work")).expect("aliased work dir");
        root.put("alias/.codex/config.toml", "[tui]\nterminal_title = []\n");
        assert_eq!(judge(&plain, &alias.join("work")), Steer::Off("directory"));
        assert_eq!(
            judge(&words(&["codex", "resume", "id", "-C", "x"]), &cwd),
            Steer::Off("config"),
            "a user -C keeps its hold"
        );
        for argv in [
            &["codex", "resume", "--last", "resume", "id"][..],
            &["codex", "fork", "--last", "resume", "id"][..],
            &["codex", "resume", "id", "agents"][..],
        ] {
            assert_eq!(
                judge(&words(argv), &cwd),
                Steer::Off("directory"),
                "a second selection beside the composed resume: {argv:?}"
            );
        }
        let mut unknown = layers(&plain, &home, &cwd);
        unknown.cwd = None;
        unknown.resume_dir = Some(cwd.display().to_string());
        assert_eq!(decide(&release, start(), &unknown), Steer::Off("directory"));
        let mut resumed = words(&[
            "codex",
            "resume",
            "id",
            "-c",
            "service_tier=priority",
            "--",
            "x",
        ]);
        pin(&mut resumed, crate::tool::ToolKind::Codex, Some("/w/d"));
        assert_eq!(
            resumed,
            words(&[
                "codex",
                "resume",
                "id",
                "-C",
                "/w/d",
                "-c",
                SUBMIT_PIN,
                "-c",
                TITLE_PIN,
                "-c",
                "service_tier=priority",
                "--",
                "x",
            ])
        );
    }

    #[test]
    fn a_conversation_the_argv_selects_itself_holds_both_pins() {
        let root = Scratch::new("selects");
        let home = root.0.join("home");
        let cwd = root.0.join("work");
        std::fs::create_dir_all(&cwd).expect("work dir");
        let release = Seen::Release("0.177.4".to_owned());
        let start = || Some("main:L:1:X".to_owned());
        let judge = |argv: &[&str]| decide(&release, start(), &layers(&words(argv), &home, &cwd));
        for argv in [
            &["codex", "fork", "--last"][..],
            &["codex", "-a", "never", "resume", "--last", "go on"][..],
            &["codex", "resume"][..],
            &["codex", "agents"][..],
        ] {
            assert_eq!(judge(argv), Steer::Off("directory"), "{argv:?}");
        }
        for argv in [
            &["codex"][..],
            &["codex", "--", "resume"][..],
            &["codex", "-c", "x=fork", "resume the task"][..],
        ] {
            assert_eq!(
                judge(argv),
                Steer::Pinned("0.177.4 main:L:1:X".to_owned()),
                "no subcommand selects: {argv:?}"
            );
        }
    }

    #[test]
    fn project_dirs_walk_to_the_filesystem_root_through_every_marker() {
        let root = Scratch::new("dirs");
        let cwd = root.0.join("a/b/c");
        std::fs::create_dir_all(&cwd).expect("dirs");
        root.put("a/.git", "gitdir: elsewhere\n");
        std::fs::create_dir_all(cwd.join(".git")).expect("nearer marker");
        let dirs: Vec<&Path> = project_dirs(&cwd).collect();
        assert_eq!(dirs.first(), Some(&cwd.as_path()));
        assert_eq!(dirs.last(), Some(&Path::new("/")));
        for dir in [root.0.join("a/b"), root.0.join("a"), root.0.clone()] {
            assert!(dirs.contains(&dir.as_path()), "{dir:?} in {dirs:?}");
        }
    }

    #[test]
    fn names_seats_and_records() {
        for name in ["work", "a.b", "x-1"] {
            assert!(plain_name(name), "{name}");
        }
        for name in ["", ".", "..", "a/b", "a\0b"] {
            assert!(!plain_name(name), "{name:?}");
        }
        let codex = crate::tool::ToolKind::Codex;
        let state = Path::new("/state");
        let seat = b"seat.main=lead\nmeta_agent=true\nlocal_config=/state/orchestrator.config\n";
        assert!(applies_in(seat, "main", codex, Some(state)));
        assert!(!applies_in(seat, "worker.0", codex, Some(state)));
        assert!(!applies_in(
            seat,
            "main",
            crate::tool::ToolKind::Claude,
            Some(state)
        ));
        assert!(!applies_in(seat, "main", codex, None), "no state root");
        assert!(
            !applies_in(seat, "main", codex, Some(Path::new("/other"))),
            "another state root's overlay"
        );
        for meta in [
            &b"seat.main=lead\nmeta_agent=true\n"[..],
            b"seat.main=lead\nmeta_agent=true\nlocal_config=/other/orchestrator.config\n",
            b"seat.main=lead\nmeta_agent=true\nlocal_config=/state/other.config\n",
            b"seat.main=lead\nlocal_config=/state/orchestrator.config\n",
        ] {
            assert!(
                !applies_in(meta, "main", codex, Some(state)),
                "the role line alone, a foreign or missing overlay, no role: {}",
                String::from_utf8_lossy(meta)
            );
        }
        assert!(crate::meta::steer_claimed(
            b"x=1\nsteer_start.main=v\n",
            "main"
        ));
        assert!(crate::meta::steer_claimed(
            b"x=1\nsteer_check.main=2\n",
            "main"
        ));
        assert!(crate::meta::steer_claimed(
            b"steer_off.main=title\n",
            "main"
        ));
        assert!(!crate::meta::steer_claimed(
            b"steer_off.main.x=title\nsteer_off.worker.0=t\n",
            "main"
        ));
        assert!(!crate::meta::steer_claimed(b"xsteer_off.main=t\n", "main"));
    }
}
