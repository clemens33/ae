//! The two SHAPES, black-box: what an INSTALLED `ae` refuses, what it ignores,
//! and what a CHECKOUT build honours instead.
//!
//! The subject has to be a real process, because the fact under test is
//! `current_exe()` — where this binary SITS. A library test can only be told
//! the answer; a copy of the product binary planted in a fixture version
//! directory IS the answer, and it is the only way to reach the installed arm
//! at all.
//!
//! What is planted is exactly what `install` publishes: a version
//! directory named for the crate version holding `ae-core`, `install` and a
//! two-line `SHA256SUMS`, under `<HOME>/.ae/versions/`.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

use std::path::{Path, PathBuf};

#[path = "jroot_spec.rs"]
mod jroot_spec;

/// A fixture install: a HOME with one published version directory under it.
struct Install {
    scratch: PathBuf,
    home: PathBuf,
    version_dir: PathBuf,
}

impl Install {
    /// Plant the three members `install` publishes, with a well-formed manifest.
    fn plant(tag: &str) -> Self {
        let scratch = super::cli::OwnedScratch::root("shape", tag).keep();
        let home = scratch.join("home");
        let version_dir = home.join(".ae").join("versions").join(ae::VERSION);
        assert!(
            std::fs::create_dir_all(&version_dir).is_ok(),
            "a version directory"
        );
        let rig = Self {
            scratch,
            home,
            version_dir,
        };
        assert!(
            std::fs::copy(env!("CARGO_BIN_EXE_ae"), rig.core()).is_ok(),
            "the core member is a copy of the product binary"
        );
        rig.write_installer("#!/bin/sh\necho \"installer ran: $AE_VERSION\"\n");
        rig.write_manifest(&format!("{0}  ae-core\n{0}  install\n", "0".repeat(64)));
        let command = rig.public_command();
        assert!(
            command
                .parent()
                .is_some_and(|parent| std::fs::create_dir_all(parent).is_ok()),
            "the public command directory"
        );
        assert!(
            std::os::unix::fs::symlink(rig.core(), command).is_ok(),
            "the public command pointer"
        );
        rig
    }

    fn core(&self) -> PathBuf {
        self.version_dir.join("ae-core")
    }

    fn manifest(&self) -> PathBuf {
        self.version_dir.join("SHA256SUMS")
    }

    fn public_command(&self) -> PathBuf {
        self.home.join(".local").join("bin").join("ae")
    }

    /// Replace the public pointer with a private executable that records the
    /// detached argv and whether the scheduler leaked its caller's pin.
    fn replace_public_pointer_with_marker(&self, record: &Path, done: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        let command = self.public_command();
        // Never write through the helper link: remove it before writing the
        // marker in its place, exactly as every fixture replacement must.
        let _ = std::fs::remove_file(&command);
        let script = format!(
            "#!/bin/sh\n\
             version=absent\n\
             if [ \"${{AE_VERSION+x}}\" = x ]; then version=present; fi\n\
             printf '%s\\t%s\\n' \"$1\" \"$version\" >> \"{}\"\n\
             : > \"{}\"\n",
            record.display(),
            done.display()
        );
        assert!(std::fs::write(&command, script).is_ok(), "the marker");
        assert!(
            std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).is_ok(),
            "the executable marker"
        );
    }

    fn write_manifest(&self, text: &str) {
        let path = self.manifest();
        let _ = std::fs::remove_file(&path);
        assert!(std::fs::write(&path, text).is_ok(), "a manifest");
    }

    fn write_installer(&self, script: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = self.version_dir.join("install");
        let _ = std::fs::remove_file(&path);
        assert!(std::fs::write(&path, script).is_ok(), "an installer");
        assert!(
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o555)).is_ok(),
            "0555, as install publishes it"
        );
    }

    /// A directory that stands in for a session, with one helper LINK in it.
    fn helper(&self, name: &str) -> PathBuf {
        let dir = self.scratch.join("sess");
        let _ = std::fs::create_dir_all(&dir);
        let link = dir.join(name);
        let _ = std::fs::remove_file(&link);
        assert!(
            std::os::unix::fs::symlink(self.core(), &link).is_ok(),
            "a helper link"
        );
        link
    }

    /// Run the planted core AS the installed `ae`, with `HOME` pointing at the
    /// fixture and `extra` on top.
    fn run(&self, extra: &[(&str, &str)], argv: &[&str]) -> (Option<i32>, String, String) {
        self.run_as(&self.core(), extra, argv)
    }

    /// The same, invoked through `program` — a helper link, or the core itself.
    fn run_as(
        &self,
        program: &Path,
        extra: &[(&str, &str)],
        argv: &[&str],
    ) -> (Option<i32>, String, String) {
        #[allow(
            clippy::disallowed_types,
            reason = "the black-box door: an INSTALLED shape is a process whose current_exe() sits in a version directory, which only running that file produces"
        )]
        let mut command = std::process::Command::new(program);
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_HOME")
            .env_remove("CONFIG_FILE")
            .env_remove("AE_TMUX_SERVER")
            .env_remove("AE_TMUX_SERVER_KIND")
            .env("AE_NO_AUTOSTART", "1")
            .env("HOME", &self.home)
            .env("TMUX_TMPDIR", &self.scratch)
            .current_dir(&self.scratch);
        for (name, value) in extra {
            command.env(name, value);
        }
        let mut feed_input = (argv.first() == Some(&"_quota-feed")).then(|| {
            std::fs::File::open(self.scratch.join("feed-stdin"))
                .unwrap_or_else(|why| panic!("fixture statusline stdin: {why}"))
        });
        if let Some(file) = &feed_input {
            command.stdin(
                file.try_clone()
                    .unwrap_or_else(|why| panic!("stdin clone: {why}")),
            );
        }
        let out = command
            .args(argv)
            .output()
            .unwrap_or_else(|why| panic!("the planted core should run: {why}"));
        if let Some(file) = &mut feed_input {
            assert_eq!(
                std::io::Seek::stream_position(file)
                    .unwrap_or_else(|why| panic!("stdin offset: {why}")),
                file.metadata()
                    .unwrap_or_else(|why| panic!("stdin size: {why}"))
                    .len(),
                "a broken installed feed still drains stdin to EOF"
            );
        }
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        let _ = remove(&self.scratch);
    }
}

/// Remove a tree whose members may be 0555 — the mode `install` publishes.
fn remove(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let _ = std::fs::set_permissions(entry.path(), std::fs::Permissions::from_mode(0o755));
            if entry.path().is_dir() {
                let _ = remove(&entry.path());
            }
        }
    }
    std::fs::remove_dir_all(path)
}

#[test]
fn a_well_formed_version_directory_runs_and_pins_its_own_home() {
    let rig = Install::plant("valid");
    let (code, stdout, stderr) = rig.run(&[], &["doctor"]);
    assert!(code.is_some(), "the planted core ran");
    let report = format!("{stdout}{stderr}");
    assert!(
        report.contains(&rig.home.join(".ae").join("sessions").display().to_string()),
        "an installed ae keeps its state under $HOME/.ae: {report}"
    );
    assert!(
        !report.contains("ignoring inherited"),
        "nothing was set, so nothing is named: {report}"
    );
}

#[test]
fn an_installed_ae_ignores_the_home_and_server_doors_and_says_which() {
    let rig = Install::plant("ignore");
    let (_, stdout, stderr) = rig.run(
        &[
            ("AE_HOME", "/evil/ae"),
            ("CONFIG_FILE", "/evil/config"),
            ("AE_TMUX_SERVER_KIND", "name"),
            ("AE_TMUX_SERVER", "someone-elses"),
        ],
        &["doctor"],
    );
    assert!(
        stderr.contains("ae: ignoring inherited"),
        "one aggregated notice: {stderr}"
    );
    for named in [
        "AE_HOME=/evil/ae",
        "CONFIG_FILE=/evil/config",
        "AE_TMUX_SERVER=someone-elses",
        "AE_TMUX_SERVER_KIND=name",
    ] {
        assert!(stderr.contains(named), "{named} unnamed in: {stderr}");
    }
    assert_eq!(
        stderr.matches("ignoring inherited").count(),
        1,
        "ONE notice, not one per variable: {stderr}"
    );
    let report = format!("{stdout}{stderr}");
    assert!(
        !report.contains("/evil/ae/sessions"),
        "the ignored home must not reach the state root: {report}"
    );
    assert!(
        report.contains(&rig.home.join(".ae").join("sessions").display().to_string()),
        "the pinned home did: {report}"
    );
}

#[test]
fn startup_notice_keeps_inherited_values_on_one_line() {
    let rig = Install::plant("notice-values");
    // Stop at argument parsing, before any tmux probe or prompt.
    for (value, shown) in [
        ("/tmp/Größe 'a'\\b", "/tmp/Größe 'a'\\b"),
        (
            "a\nb\r\t\x1b[31m\x7f\u{85}\u{2028}z",
            r"a\u{a}b\u{d}\u{9}\u{1b}[31m\u{7f}\u{85}\u{2028}z",
        ),
    ] {
        let (code, _, stderr) = rig.run(
            &[("AE_HOME", "/other"), ("AE_TMUX_SERVER", value)],
            &["init", "--invalid"],
        );
        assert_eq!(code, Some(2), "{stderr:?}");
        let (notice, _) = stderr.split_once("ae init:").expect("init reached");
        assert_eq!(
            notice,
            format!("ae: ignoring inherited AE_HOME=/other AE_TMUX_SERVER={shown}\n")
        );
    }
}

#[test]
fn startup_notice_keeps_both_home_paths_on_one_line() {
    let rig = Install::plant("notice-home");
    let published = rig.scratch.join("root\nhere");
    std::fs::rename(&rig.home, &published).expect("move the published tree");
    let program = published
        .join(".ae/versions")
        .join(ae::VERSION)
        .join("ae-core");
    let (code, _, stderr) = rig.run_as(&program, &[("HOME", "/other\r\x1bhome")], &["list"]);
    assert_eq!(code, Some(2), "{stderr:?}");
    let root = rig.scratch.canonicalize().expect("resolved fixture root");
    assert_eq!(
        stderr,
        format!(
            "ae: this core is published under {}/root\\u{{a}}here/.ae but HOME names /other\\u{{d}}\\u{{1b}}home\n\
             ae: an installed ae never adopts a foreign state root — run the ae published under that HOME, or correct HOME.\n",
            root.display()
        )
    );
}

#[test]
fn startup_notice_keeps_manifest_text_on_one_line() {
    let rig = Install::plant("notice-manifest");
    rig.write_manifest("bad\trow\x1b[0m\r\n");
    let (code, _, stderr) = rig.run(&[], &["list"]);
    assert_eq!(code, Some(2), "{stderr:?}");
    assert_eq!(
        stderr,
        "ae: SHA256SUMS: malformed manifest line: bad\\u{9}row\\u{1b}[0m\\u{d}\nae: run 'ae upgrade' to reinstall.\n"
    );
}

#[test]
fn startup_notice_keeps_version_text_on_one_line() {
    let rig = Install::plant("notice-version");
    let other = rig.version_dir.with_file_name("other\nversion");
    std::fs::rename(&rig.version_dir, &other).expect("move the version directory");
    let (code, _, stderr) = rig.run_as(&other.join("ae-core"), &[], &["list"]);
    assert_eq!(code, Some(2), "{stderr:?}");
    assert_eq!(
        stderr,
        format!(
            "ae: this core is installed as version other\\u{{a}}version but reports {}\nae: run 'ae upgrade' to reinstall.\n",
            ae::VERSION
        )
    );
}

#[test]
fn installed_compact_tripwire_prints_alone_despite_inherited_doors() {
    // Routed before the notice: inherited checkout doors cannot join the
    // tripwire's stderr. The same env on `doctor` names every variable (the
    // control above), so a vacuous fixture would fail there, not here.
    let rig = Install::plant("compact-notice");
    let doors = &[
        ("AE_HOME", "/evil/ae"),
        ("CONFIG_FILE", "/evil/config"),
        ("AE_TMUX_SERVER_KIND", "name"),
        ("AE_TMUX_SERVER", "someone-elses"),
    ];
    let (_, _, doctor_err) = rig.run(doors, &["doctor"]);
    assert!(
        doctor_err.contains("ae: ignoring inherited"),
        "control: the notice fires here: {doctor_err}"
    );
    let (code, stdout, stderr) = rig.run(doors, &["compact", "--force", "sess"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert_eq!(
        stderr,
        "ae: '--force' belongs to the destructive verb, which is now 'ae reboot'. Run: ae reboot --force [name]\n"
    );
    assert!(stdout.is_empty());
}

/// A2: the installed core never reads the crash seam. An armed value emits
/// no attestation and parks nothing; an invalid ambient value cannot enable
/// a hook or change the normal rename — the outputs are identical with and
/// without the variable. Smallest defeating mutation: gate the seam on the
/// variable without the `honours_environment` check.
#[test]
fn an_installed_rename_ignores_the_crash_seam() {
    let rig = Install::plant("rename-seam");
    let plain = rig.run(&[], &["rename", "nosuch", "new"]);
    for var in ["after-intent", "bogus-boundary"] {
        let (code, out, err) = rig.run(
            &[("AE_TEST_RENAME_CRASH_AT", var)],
            &["rename", "nosuch", "new"],
        );
        assert_eq!(
            (code, out.as_str(), err.as_str()),
            (plain.0, plain.1.as_str(), plain.2.as_str()),
            "var {var:?} changed an installed rename"
        );
        assert!(
            !err.contains("rename-crash-boundary") && !err.contains("rename-crash-timeout"),
            "no attestation from an installed core (var {var:?}): {err}"
        );
        assert!(
            !err.contains("AE_TEST_RENAME_CRASH_AT"),
            "no seam refusal from an installed core (var {var:?}): {err}"
        );
    }
}

#[test]
fn installed_init_reports_ignored_config_doors_and_writes_the_pinned_path() {
    use std::os::unix::fs::PermissionsExt as _;

    let rig = Install::plant("init-ignore");
    let bin = rig.scratch.join("bin");
    assert!(std::fs::create_dir_all(&bin).is_ok(), "fake bin");
    let claude = bin.join("claude");
    assert!(std::fs::write(&claude, b"not executed\n").is_ok());
    assert!(
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).is_ok(),
        "executable fake"
    );
    let ignored_home = rig.scratch.join("ignored-ae-home");
    let ignored_config = rig.scratch.join("ignored-config");
    let path = bin.display().to_string();
    let home = ignored_home.display().to_string();
    let config = ignored_config.display().to_string();

    let (code, stdout, stderr) = rig.run(
        &[
            ("PATH", &path),
            ("AE_HOME", &home),
            ("CONFIG_FILE", &config),
        ],
        &["init", "--yes"],
    );
    let pinned_config = rig.home.join(".ae").join("config");
    assert_eq!(code, Some(0), "{stdout}\n{stderr}");
    assert!(stderr.contains("ae: ignoring inherited"), "{stderr}");
    assert!(stderr.contains(&format!("AE_HOME={home}")), "{stderr}");
    assert!(
        stderr.contains(&format!("CONFIG_FILE={config}")),
        "{stderr}"
    );
    let written_config = std::fs::canonicalize(&pinned_config).expect("written installed config");
    assert!(
        stdout.contains(&format!("Wrote config to {}", written_config.display())),
        "{stdout}"
    );
    assert!(pinned_config.is_file(), "installed path used");
    assert!(!ignored_config.exists(), "inherited CONFIG_FILE ignored");
}

#[test]
fn a_home_equal_to_the_default_is_not_worth_a_notice() {
    let rig = Install::plant("samehome");
    let same = rig.home.join(".ae");
    let (_, _, stderr) = rig.run(
        &[
            ("AE_HOME", &same.display().to_string()),
            ("CONFIG_FILE", &same.join("config").display().to_string()),
        ],
        &["doctor"],
    );
    assert!(
        !stderr.contains("ignoring inherited"),
        "a value that changes nothing is not a deviation: {stderr}"
    );
}

#[test]
fn a_tampered_manifest_refuses_before_any_effect() {
    let rig = Install::plant("tampered");
    for (text, why) in [
        ("nonsense\n", "not the format at all"),
        (
            &format!("{}  ae-core\n", "0".repeat(64)),
            "one member, not two",
        ),
        (
            &format!("{}  ae-core\n{0}  install\n", "0".repeat(63)),
            "a short digest",
        ),
        (
            &format!("{0}  ae-core\n{0}  install", "0".repeat(64)),
            "no trailing newline",
        ),
    ] {
        rig.write_manifest(text);
        let (code, stdout, stderr) = rig.run(&[], &["list"]);
        assert_eq!(code, Some(2), "{why}: {stdout}{stderr}");
        assert!(stdout.is_empty(), "{why}: a refusal must not reach stdout");
        assert!(stderr.contains("SHA256SUMS"), "{why}: {stderr}");
        assert!(stderr.contains("ae upgrade"), "{why}: {stderr}");
        assert!(
            !rig.home.join(".ae").join("sessions").exists(),
            "{why}: a refused invocation created state"
        );
    }
}

#[test]
fn a_missing_or_linked_member_refuses_too() {
    let rig = Install::plant("members");
    let installer = rig.version_dir.join("install");
    assert!(std::fs::remove_file(&installer).is_ok(), "remove a member");
    let (code, _, stderr) = rig.run(&[], &["list"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("missing install"), "{stderr}");

    // A LINK is not a member, and the classification is an lstat so it never
    // reads through to whatever the link points at.
    assert!(
        std::os::unix::fs::symlink("/bin/sh", &installer).is_ok(),
        "a link where a member belongs"
    );
    let (code, _, stderr) = rig.run(&[], &["list"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("not a regular file"), "{stderr}");
}

#[test]
fn a_version_directory_named_for_another_version_refuses() {
    let rig = Install::plant("wrongver");
    let wrong = rig.home.join(".ae").join("versions").join("1999.1.1");
    assert!(std::fs::create_dir_all(&wrong).is_ok(), "a second version");
    assert!(
        std::fs::copy(rig.core(), wrong.join("ae-core")).is_ok(),
        "the same core, published under a name it does not report"
    );
    assert!(
        std::fs::copy(rig.version_dir.join("install"), wrong.join("install")).is_ok(),
        "and its installer"
    );
    assert!(
        std::fs::copy(rig.manifest(), wrong.join("SHA256SUMS")).is_ok(),
        "and its manifest"
    );
    #[allow(
        clippy::disallowed_types,
        reason = "the black-box door: the shape under test is where the binary SITS"
    )]
    let out = std::process::Command::new(wrong.join("ae-core"))
        .env("HOME", &rig.home)
        .env_remove("AE_HOME")
        .env("AE_NO_AUTOSTART", "1")
        .arg("list")
        .output()
        .unwrap_or_else(|why| panic!("the planted core should run: {why}"));
    assert_eq!(out.status.code(), Some(2), "{:?}", out.status);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("1999.1.1"), "{stderr}");
    assert!(stderr.contains(ae::VERSION), "{stderr}");
}

#[test]
fn version_and_upgrade_answer_on_a_broken_install() {
    // The whole reason both sit ahead of the gate: `version` DIAGNOSES a broken
    // install and `upgrade` REPAIRS one, so neither may depend on it.
    let rig = Install::plant("broken");
    rig.write_manifest("nonsense\n");

    let (code, stdout, _) = rig.run(&[], &["version"]);
    assert_eq!(code, Some(0), "version answers anyway");
    // Both lines answer on a broken install: the core version, and the tmux
    // floor reading that says whether this machine can run ae at all.
    assert!(
        stdout.starts_with(&format!("{}\n", ae::version_line())),
        "{stdout}"
    );
    assert!(
        stdout
            .lines()
            .nth(1)
            .unwrap_or_default()
            .starts_with("tmux "),
        "{stdout}"
    );

    // `upgrade` reaches its OWN vocabulary rather than the gate's.
    let (code, stdout, stderr) = rig.run(&[("AE_VERSION", "not-a-version")], &["upgrade"]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(
        stderr.contains("AE_VERSION must be a CalVer tag"),
        "upgrade did not get past the broken-install gate: {stderr}"
    );
    assert!(
        !stderr.contains("run 'ae upgrade' to reinstall"),
        "the gate refused the one word that repairs it: {stderr}"
    );
}

#[test]
fn upgrade_takes_no_argument_and_refuses_before_it_runs_anything() {
    let rig = Install::plant("upgradeargv");
    let (code, stdout, stderr) = rig.run(&[], &["upgrade", "2026.9.9"]);
    assert_eq!(code, Some(2), "{stdout}{stderr}");
    assert!(stdout.is_empty(), "nothing ran: {stdout}");
    assert!(stderr.contains("AE_VERSION"), "{stderr}");
    assert!(!stderr.contains("installer ran"), "{stderr}");
}

#[test]
fn doctor_warns_when_the_published_core_is_writable_and_not_when_it_is_not() {
    use std::os::unix::fs::PermissionsExt as _;
    let rig = Install::plant("writable");

    // As `install` publishes it.
    assert!(
        std::fs::set_permissions(rig.core(), std::fs::Permissions::from_mode(0o555)).is_ok(),
        "0555"
    );
    let (_, stdout, stderr) = rig.run(&[], &["doctor"]);
    let report = format!("{stdout}{stderr}");
    assert!(
        !report.contains("is writable"),
        "a read-only core is not a warning: {report}"
    );

    // And after somebody chmods it — the state a helper link writes through to.
    assert!(
        std::fs::set_permissions(rig.core(), std::fs::Permissions::from_mode(0o755)).is_ok(),
        "0755"
    );
    let (_, stdout, stderr) = rig.run(&[], &["doctor"]);
    let report = format!("{stdout}{stderr}");
    assert!(report.contains("is writable"), "{report}");
    assert!(
        report.contains("WARN"),
        "a warning, never a refusal — doctor has to RUN to say it: {report}"
    );
}

/// **B1.**
#[test]
fn an_internal_entry_pays_the_install_gate_and_publishes_nothing() {
    let rig = Install::plant("internal");
    rig.write_manifest("nonsense\n");
    let session = rig.scratch.join("render");
    assert!(std::fs::create_dir_all(&session).is_ok(), "a session dir");

    let (code, stdout, stderr) = rig.run(&[], &["_shims-render", &session.display().to_string()]);
    assert_eq!(code, Some(2), "{stdout}{stderr}");
    assert!(stderr.contains("SHA256SUMS"), "{stderr}");
    assert!(stderr.contains("ae upgrade"), "{stderr}");
    let published = std::fs::read_dir(&session)
        .map(std::iter::Iterator::count)
        .unwrap_or_default();
    assert_eq!(published, 0, "a refused render published {published} links");

    let (code, stdout, stderr) = rig.run(&[], &["_autoupgrade"]);
    assert_eq!(code, Some(2), "{stdout}{stderr}");
    assert!(stderr.contains("SHA256SUMS"), "{stderr}");
    assert!(
        !rig.home.join(".ae").join("upgrade.check").exists(),
        "a refused automatic check published state"
    );
    let (code, stdout, stderr) = rig.run(&[], &["_cards-publish"]);
    assert_eq!(code, Some(2), "{stdout}{stderr}");
    assert!(stderr.contains("SHA256SUMS"), "{stderr}");
    assert!(
        !rig.home.join(".ae/cards").exists(),
        "a refused card turn wrote state"
    );
}

#[test]
fn a_statusline_feed_on_a_broken_install_drains_silently_and_publishes_nothing() {
    let rig = Install::plant("feedgate");
    rig.write_manifest("broken\n");
    for input in [
        br#"{"rate_limits":{"five_hour":{"used_percentage":42,"resets_at":4070908800}}}"#.to_vec(),
        vec![b' '; 2 * 1024 * 1024],
    ] {
        assert!(std::fs::write(rig.scratch.join("feed-stdin"), input).is_ok());
        let (code, out, err) = rig.run(&[], &["_quota-feed"]);
        assert_eq!(code, Some(0));
        assert!(out.is_empty() && err.is_empty(), "out={out}; err={err}");
        assert!(
            !rig.home.join(".ae/quota-feed").exists(),
            "broken install cannot publish"
        );
    }
    let (code, _, err) = rig.run(&[], &["_quota", "/missing"]);
    assert_eq!(code, Some(2));
    assert!(
        !err.is_empty(),
        "ordinary hidden verbs keep the loud refusal"
    );
}

/// **B1, the other half.**
#[test]
fn a_session_helper_pays_the_install_gate_too() {
    let rig = Install::plant("helpergate");
    rig.write_manifest("nonsense\n");
    let send = rig.helper("send");

    let (code, stdout, stderr) = rig.run_as(&send, &[], &["someone", "hello"]);
    assert_eq!(code, Some(2), "{stdout}{stderr}");
    assert!(
        stderr.contains("SHA256SUMS"),
        "a helper must refuse for the SAME reason the public word does: {stderr}"
    );
}

/// **B1, the third half.** `ae @<session> <helper>` is a second spelling of a
/// helper link, so it pays exactly what a link pays: the gate, and nothing
/// more.
#[test]
fn the_short_helper_form_pays_the_install_gate_too() {
    let rig = Install::plant("shortgate");
    rig.write_manifest("nonsense\n");
    let session = rig.home.join(".ae").join("sessions").join("demo");
    assert!(std::fs::create_dir_all(&session).is_ok(), "a session dir");

    let (code, stdout, stderr) = rig.run(&[], &["@demo", "memo", "read"]);
    assert_eq!(code, Some(2), "{stdout}{stderr}");
    assert!(
        stderr.contains("SHA256SUMS"),
        "the short form must refuse for the SAME reason the link does: {stderr}"
    );
    // And a malformed one is refused by the gate too, not by the parser: the
    // gate is ABOVE the route, so a broken install never reaches the words.
    let (code, _, stderr) = rig.run(&[], &["@", "memo"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("SHA256SUMS"), "{stderr}");
}

/// The short form keeps a HELPER's observational shape: an installed run that
/// inherits a door it will ignore says so on the PUBLIC path, and must not say
/// it into an agent's pane.
#[test]
fn the_short_helper_form_carries_no_public_preamble_noise() {
    let rig = Install::plant("shortnoise");
    let session = rig.home.join(".ae").join("sessions").join("demo");
    assert!(std::fs::create_dir_all(&session).is_ok(), "a session dir");
    let inherited = [("AE_TMUX_SERVER", "/nowhere/tmux.sock")];

    // The public word says it.
    let (_, _, stderr) = rig.run(&inherited, &["list"]);
    assert!(
        stderr.contains("ignoring inherited AE_TMUX_SERVER"),
        "the public path is where the notice belongs: {stderr}"
    );
    // The short form does not — and it still runs.
    let (code, stdout, stderr) = rig.run(&inherited, &["@demo", "memo", "read"]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(
        !stderr.contains("ignoring inherited"),
        "a helper's stderr is the agent's pane: {stderr}"
    );
    assert_eq!(stderr, "", "the short form is silent on success: {stderr}");
}

#[test]
fn a_suppressed_installed_list_has_zero_automatic_upgrade_effects() {
    let rig = Install::plant("autoupgrade-suppressed");
    let record = rig.scratch.join("autoupgrade.argv");
    let done = rig.scratch.join("autoupgrade.done");
    rig.replace_public_pointer_with_marker(&record, &done);

    let (code, stdout, stderr) = rig.run(&[], &["list"]);
    assert_eq!(code, Some(0), "list failed: {stdout}{stderr}");
    assert!(!record.exists(), "the suppressed hook ran the marker");
    assert!(!done.exists(), "the suppressed child completed");
    for name in [
        ae::autoupgrade::LOCK_FILE,
        ae::autoupgrade::CHECK_FILE,
        ae::autoupgrade::LOG_FILE,
    ] {
        assert!(
            !rig.home.join(".ae").join(name).exists(),
            "the suppressed hook created {name}"
        );
    }
}

#[test]
fn an_enabled_installed_list_starts_one_pinless_bounded_child() {
    let rig = Install::plant("autoupgrade-enabled");
    let record = rig.scratch.join("autoupgrade.argv");
    let done = rig.scratch.join("autoupgrade.done");
    rig.replace_public_pointer_with_marker(&record, &done);
    // macOS serializes first execution of freshly written scripts under
    // parallel load. Prime that test-only platform check before the
    // detached path; a real public pointer is an already-published native core.
    let (direct_code, direct_out, direct_err) = rig.run_as(&rig.public_command(), &[], &["probe"]);
    assert_eq!(
        direct_code,
        Some(0),
        "direct marker failed: {direct_out}{direct_err}"
    );
    assert!(std::fs::remove_file(&record).is_ok(), "clear direct record");
    assert!(std::fs::remove_file(&done).is_ok(), "clear direct done");
    assert!(
        std::fs::write(
            rig.home.join(".ae").join("config"),
            "[workspace]\nauto_upgrade = on\n",
        )
        .is_ok(),
        "the global policy"
    );

    let (code, stdout, stderr) = rig.run(
        &[("AE_NO_AUTOSTART", "0"), ("AE_VERSION", "9999.1.1")],
        &["list"],
    );
    assert_eq!(code, Some(0), "list failed: {stdout}{stderr}");
    super::support::evidence("the end of the detached marker", || {
        if done.exists() {
            Ok(())
        } else {
            Err(format!("no {}", done.display()))
        }
    });
    assert_eq!(
        std::fs::read_to_string(&record).unwrap_or_default(),
        "_autoupgrade\tabsent\n",
        "one fixed child argv; scheduled children inherit no AE_VERSION"
    );
    for name in [
        ae::autoupgrade::LOCK_FILE,
        ae::autoupgrade::CHECK_FILE,
        ae::autoupgrade::LOG_FILE,
    ] {
        assert!(
            !rig.home.join(".ae").join(name).exists(),
            "the marker-only child unexpectedly created {name}"
        );
    }
}

/// **B2.**
#[test]
fn a_published_core_refuses_a_foreign_home_instead_of_adopting_it() {
    let rig = Install::plant("foreignhome");
    let fake = rig.scratch.join("fakehome");
    let foreign = rig.scratch.join("foreign-ae");
    assert!(std::fs::create_dir_all(&fake).is_ok(), "a second home");

    let (code, stdout, stderr) = rig.run(
        &[
            ("HOME", &fake.display().to_string()),
            ("AE_HOME", &foreign.display().to_string()),
        ],
        &["doctor"],
    );
    assert_eq!(code, Some(2), "{stdout}{stderr}");
    assert!(
        !foreign.join("sessions").exists(),
        "a refused invocation built state under the foreign root"
    );
    // BOTH roots are named: which of the two is the mistake is the caller's to
    // know, and the published one is the resolved spelling this core answers
    // `current_exe()` with.
    let published = std::fs::canonicalize(&rig.home).unwrap_or_else(|_| rig.home.clone());
    assert!(
        stderr.contains(&published.join(".ae").display().to_string()),
        "the published root is unnamed: {stderr}"
    );
    assert!(
        stderr.contains(&fake.display().to_string()),
        "the inherited HOME is unnamed: {stderr}"
    );
}

/// The seat pack's reply lines are a surface that TELLS an agent what to run,
/// so in the installed shape — where the command link exists and the session
/// name is canonical — they must print the same short spelling the ask/review
/// footer does. Only a process whose `current_exe()` sits in a version
/// directory reads the installed arm at all, so this is the one place the
/// shape fact reaches the pack end to end.
#[test]
fn an_installed_seat_pack_prints_the_short_reply_spelling() {
    let rig = Install::plant("seatpack-spelling");
    let dir = rig.home.join(".ae").join("sessions").join("demo");
    assert!(std::fs::create_dir_all(&dir).is_ok(), "the session dir");
    let server = rig.scratch.join("no-server.sock");
    assert!(
        !server.exists(),
        "nothing may answer at {}",
        server.display()
    );
    let work = rig.scratch.join("work");
    assert!(
        std::fs::create_dir_all(work.join(".git")).is_ok(),
        "the work dir"
    );
    assert!(
        std::fs::write(work.join(".git").join("HEAD"), "ref: refs/heads/demo\n").is_ok(),
        "a HEAD to name the branch"
    );
    let meta = format!(
        "mode=local\nmeta_version=2\nsession=demo\nae_version=2026.9.5\nwork_dir={}\n\
         seat.main=lead\nprofile.main=cl\nseat.spawned.0=scribe\nprofile.spawned.0=cx\n\
         tmux_server_kind=socket\ntmux_server={}\n",
        work.display(),
        server.display()
    );
    assert!(
        std::fs::write(dir.join("meta"), meta).is_ok(),
        "a planted meta"
    );
    // One pending ask addressed to the seat being packed: the row that makes
    // the pack render a reply command at all.
    let id = "ae-20260918T120000Z-0123abcd";
    let ask = format!(
        r#"{{"ts":"{}","actor":"lead","action":"ask","target":"scribe","ref":"{id}","actor_slot":"main","actor_session":"demo","target_slot":"spawned.0","target_session":"demo","summary":"which cap applies"}}"#,
        ae::time::Timestamp::from_epoch(ae::time::Timestamp::now().epoch() - 600)
    );
    assert!(
        std::fs::write(dir.join("events.jsonl"), format!("{ask}\n")).is_ok(),
        "a planted ledger"
    );

    let (code, stdout, stderr) = rig.run(&[], &["brief", "demo", "--seat", "scribe"]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(
        stdout.contains(&format!(
            "    reply: ae @demo reply --as \"scribe\" \"{id}\" \"<your reply>\"\n"
        )),
        "{stdout}"
    );
}

/// **B3.**
#[test]
fn only_shape_asks_the_os_where_this_binary_is() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    let mut scanned = 0_usize;
    let mut pending = vec![src.clone()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            if path.file_name().is_some_and(|name| name == "shape.rs") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            scanned += 1;
            for (number, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if line.contains("env::current_exe(") || line.contains("use std::env::current_exe")
                {
                    offenders.push(format!("{}:{}", path.display(), number + 1));
                }
            }
        }
    }
    assert!(
        scanned > 10,
        "the scan found only {scanned} sources; it did not run"
    );
    assert!(
        offenders.is_empty(),
        "current_exe() belongs to shape::resolved_exe, which resolves it: {offenders:?}"
    );
}

#[test]
fn the_version_line_is_ae_and_the_cargo_version() {
    // The oracle is the manifest's own variable, not the item under test.
    let manifest = env!("CARGO_PKG_VERSION");
    assert_eq!(ae::VERSION, manifest);
    assert_eq!(ae::version_line(), format!("ae {manifest}"));
}
