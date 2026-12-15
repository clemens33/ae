//! The busy-steer launch of the orchestrator's main codex seat: its own
//! version question, the config layers codex 0.177.4 reads, the two launch
//! pins, and the `steer_start.<slot>` / `steer_off.<slot>` record. Nothing
//! here delivers; until the steer carry reads the record, nothing reads it.

use std::path::{Path, PathBuf};

use crate::codex_config::{self, Conflict};

/// The one codex release whose busy steer was measured.
pub(super) const STEER_RELEASE: &str = "0.177.4";
/// Enter submits, so one Enter on a staged ask steers the running turn.
const SUBMIT_PIN: &str = r#"tui.keymap.composer.submit="enter""#;
/// The pane title names the active thread, which the steer reads.
const TITLE_PIN: &str = r#"tui.terminal_title=["session-id"]"#;
/// The largest config layer ae reads; a larger one is no layer ae can judge.
const LAYER_CAP: u64 = 1 << 20;
/// Codex's system layers on Unix: the system config and the legacy managed one.
const SYSTEM_LAYERS: [&str; 2] = ["/etc/codex/config.toml", "/etc/codex/managed_config.toml"];

/// What a steer launch records about its pins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Steer {
    /// Both pins go in: `<release> <start>`, the `steer_start.<slot>` value.
    Pinned(String),
    /// Neither goes in: the first reason that holds, `steer_off.<slot>`.
    Off(&'static str),
}

impl Steer {
    /// The one meta row this start writes.
    pub(super) fn row(&self) -> crate::meta::SteerRow<'_> {
        match self {
            Self::Pinned(value) => crate::meta::SteerRow::Start(value),
            Self::Off(word) => crate::meta::SteerRow::Off(word),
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

/// What this start may pin: the measured release; on an exact resume, a
/// launch directory that is the work directory ae recorded for the seat, the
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
    if !matches!(seen, crate::toolversion::Seen::Release(release) if release == STEER_RELEASE) {
        return Steer::Off("version");
    }
    let Some(start) = start else {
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
        None => Steer::Pinned(format!("{STEER_RELEASE} {start}")),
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
    let moved = resume_dir.into_iter().flat_map(|dir| ["-C", dir]);
    let pins = moved.chain(["-c", SUBMIT_PIN, "-c", TITLE_PIN]);
    argv.splice(at..at, pins.map(str::to_owned));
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
        let mut worst = codex_config::argv(self.argv);
        let mut profiles = match codex_config::argv_profiles(self.argv) {
            Ok(names) => names,
            Err(conflict) => return Some(conflict),
        };
        let (Some(home), Some(cwd)) = (self.home(), self.cwd.as_deref()) else {
            return Some(Conflict::Config);
        };
        let mut files: Vec<PathBuf> = SYSTEM_LAYERS.iter().map(PathBuf::from).collect();
        files.push(home.join("config.toml"));
        files.push(home.join("managed_config.toml"));
        files.push(cwd.join("config.toml"));
        files.extend(project_dirs(cwd).map(|dir| dir.join(".codex/config.toml")));
        for file in &files {
            let layer = read_layer(file);
            worst = worst.max(layer.conflict);
            profiles.extend(layer.profiles);
        }
        for name in profiles {
            if !plain_name(&name) {
                return Some(Conflict::Config);
            }
            worst = worst.max(read_layer(&home.join(format!("{name}.config.toml"))).conflict);
        }
        worst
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
fn project_dirs(cwd: &Path) -> impl Iterator<Item = &Path> {
    cwd.ancestors()
}

/// One file name, as codex joins a profile name to its home.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// One layer read through a link, as codex reads it: absent is no layer, and
/// anything but a regular file ae can read whole is [`Conflict::Config`].
fn read_layer(path: &Path) -> codex_config::Layer {
    let unread = codex_config::Layer {
        conflict: Some(Conflict::Config),
        profiles: Vec::new(),
    };
    let canonical = match std::fs::canonicalize(path) {
        Ok(canonical) => canonical,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {
            return codex_config::Layer::default();
        }
        Err(_) => return unread,
    };
    match crate::store::read_capped(&canonical, LAYER_CAP) {
        Ok(crate::store::SourceRead::Ready(bytes)) => codex_config::layer(&bytes),
        Ok(crate::store::SourceRead::Absent) => codex_config::Layer::default(),
        _ => unread,
    }
}

/// Whether `meta` holds a steer row of `slot`: a start that asks no version
/// still takes such a row back, because it no longer describes this start.
pub(super) fn recorded(meta: &[u8], slot: &str) -> bool {
    let keys = [
        format!("{}{slot}=", crate::meta::STEER_START_PREFIX),
        format!("{}{slot}=", crate::meta::STEER_OFF_PREFIX),
    ];
    meta.split(|byte| *byte == b'\n')
        .any(|line| keys.iter().any(|key| line.starts_with(key.as_bytes())))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        Layers, SUBMIT_PIN, Steer, TITLE_PIN, applies_in, decide, pin, plain_name, project_dirs,
        read_layer, recorded,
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
        for seen in [
            Seen::Release("0.177.3".to_owned()),
            Seen::Release("0.177.40".to_owned()),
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
            Steer::Off("title").row(),
            crate::meta::SteerRow::Off("title")
        );
        assert_eq!(
            Steer::Pinned("v s".to_owned()).row(),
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
        assert!(recorded(b"x=1\nsteer_start.main=v\n", "main"));
        assert!(recorded(b"steer_off.main=title\n", "main"));
        assert!(!recorded(
            b"steer_off.main.x=title\nsteer_off.worker.0=t\n",
            "main"
        ));
        assert!(!recorded(b"xsteer_off.main=t\n", "main"));
    }
}
