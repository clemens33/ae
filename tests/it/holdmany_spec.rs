//! Acceptance of the slice holdmany: `ask` and `review` that an agent of the session `a` sends to
//! the session `c` through the helper of a third session `b`.
//!
//! ae records such a request in `a` and in `c`. ORACLE: every command that ae prints must work for
//! the agent that reads it, so the tests run the printed words. The core stands in an installed
//! layout, because only there it prints `ae @<session> …` as a person sees it.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "private-server fixtures read and alter only their scratch state"
)]

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::cli::helper;
use super::renametell_routing_spec::{A, B, CEILING, Rig};

const C: &str = "0199c0de-4444-4890-abcd-ef0123456789";
const ACROSS: &str = "--cross-session";
const QUESTION: &str = "Check the API";
const ANSWER: &str = "It is right.";
const FOOTER: &str = "Reply only with: ";
/// ae says this when the pane does not prove that the text was submitted.
const UNKNOWN: &str = "recorded, its submit unknown. It may have landed. ae will not retry it. \
                       Do not resend. Check: ";

/// Three live sessions of one installed ae.
struct World {
    rig: Rig,
    core: PathBuf,
    /// The lead of `a`, who asks.
    asker: String,
    /// The lead of `b`, whose helper carries the request.
    between: String,
    /// The lead of `c`, who answers, and the other seat of `c`.
    target: [String; 2],
}

/// Publish the core under test below `home`, as the installer lays it out.
fn publish(home: &Path) -> PathBuf {
    let version = home.join(".ae/versions").join(ae::VERSION);
    let bin = home.join(".local/bin");
    fs::create_dir_all(&version).expect("version directory");
    fs::create_dir_all(&bin).expect("command directory");
    let core = version.join("ae-core");
    fs::copy(env!("CARGO_BIN_EXE_ae"), &core).expect("published core");
    let installer = version.join("install");
    fs::write(&installer, "#!/bin/sh\n").expect("published installer");
    fs::set_permissions(&installer, fs::Permissions::from_mode(0o555)).expect("installer mode");
    let zeros = "0".repeat(64);
    let manifest = format!("{zeros}  ae-core\n{zeros}  install\n");
    fs::write(version.join("SHA256SUMS"), manifest).expect("published manifest");
    symlink(&core, bin.join("ae")).expect("public command");
    core
}

impl World {
    fn new(tag: &str) -> Self {
        let mut rig = Rig::new(&format!("hold-{tag}"));
        rig.root = rig.scratch.join(".ae");
        let core = publish(&rig.scratch);
        let [asker, _] = rig.create("a", A);
        let [between, _] = rig.create("b", B);
        let target = rig.create("c", C);
        Self {
            rig,
            core,
            asker,
            between,
            target,
        }
    }

    /// Give the lead of `c` a program without an input box that ae knows.
    fn target_without_a_box(&self) {
        let meta = self.rig.dir("c").join("meta");
        let text = fs::read_to_string(&meta).expect("meta of c");
        let plain = text.replace("agent_bin.main=claude", "agent_bin.main=cat");
        assert_ne!(plain, text, "SETUP: the program of the seat");
        fs::write(&meta, plain).expect("meta of c");
        let receipt = self.rig.receipt(C, "lead");
        let program = format!("exec cat >> {}", receipt.display());
        let pane = self.target[0].as_str();
        self.rig.tmux(&["respawn-pane", "-k", "-t", pane, &program]);
        let running = [
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_current_command}",
        ];
        self.until("cat runs", || {
            (self.rig.tmux(&running).trim() == "cat").then_some(())
        });
    }

    fn until<T>(&self, what: &str, look: impl Fn() -> Option<T>) -> T {
        let deadline = Instant::now() + CEILING;
        loop {
            if let Some(found) = look() {
                return found;
            }
            let state = self.rig.scratch.display();
            assert!(Instant::now() < deadline, "SETUP {what}: {state}");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Run the installed ae in `pane`, under the name `alias` when the caller sets one.
    fn run(
        &self,
        pane: &str,
        words: &[&str],
        alias: Option<&str>,
    ) -> (Option<i32>, String, String) {
        let mut command = helper(&self.core);
        command
            .env("HOME", &self.rig.scratch)
            .env("TMUX_TMPDIR", &self.rig.scratch)
            .env("TMUX", format!("{},0,0", self.rig.socket.display()))
            .env("TMUX_PANE", pane)
            .env("AE_NO_AUTOSTART", "1");
        for door in [
            "AE_HOME",
            "CONFIG_FILE",
            "AE_TMUX_SERVER",
            "AE_TMUX_SERVER_KIND",
        ] {
            command.env_remove(door);
        }
        if let Some(alias) = alias {
            command.env("AE_SENDER_OVERRIDE", alias);
        }
        let out = command.args(words).output().expect("installed ae");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Run a command that ae printed, with `last` in place of its placeholder.
    fn typed(&self, pane: &str, line: &str, last: Option<&str>) -> (Option<i32>, String, String) {
        let mut words = ae::words::split(line, &|_| None).unwrap_or_default();
        assert_eq!(words.first().map(String::as_str), Some("ae"), "{line}");
        if let Some(last) = last {
            words.pop();
            words.push(last.to_owned());
        }
        let words: Vec<&str> = words.iter().skip(1).map(String::as_str).collect();
        self.run(pane, &words, None)
    }

    /// Open a request. Its id, and what ae said about the delivery.
    fn opens(&self, pane: &str, words: &[&str], alias: Option<&str>) -> (String, String) {
        let words = [words, &[QUESTION]].concat();
        let (code, out, err) = self.run(pane, &words, alias);
        assert_eq!(code, Some(0), "SETUP {words:?}: {out}{err}");
        (out.trim().to_owned(), err)
    }

    /// The reply command that the lead of `c` reads below the request `id`.
    fn printed(&self, id: &str) -> String {
        let quoted = format!("\"{id}\"");
        self.until("the request arrives", || {
            let texts = self.rig.received(C, "lead");
            let mut lines = texts.iter().flat_map(|text| text.lines());
            let line = lines.find(|line| line.starts_with(FOOTER) && line.contains(&quoted))?;
            line.ends_with(">\"")
                .then(|| line[FOOTER.len()..].to_owned())
        })
    }

    /// The status of request `id` in a `requests` view, or none.
    fn status(&self, pane: &str, words: &[&str], id: &str) -> Option<String> {
        let (code, out, err) = self.run(pane, words, None);
        assert_eq!(code, Some(0), "SETUP {words:?}: {out}{err}");
        status_in(&out, id)
    }
}

/// The pane, the words, a name in place of the seat, the session and the name in the reply command,
/// and the check command.
type Case<'a> = (
    &'a str,
    &'a [&'a str],
    Option<&'a str>,
    Option<(&'a str, &'a str)>,
    &'a str,
);

fn status_in(view: &str, id: &str) -> Option<String> {
    let row = view.lines().find(|line| line.contains(id))?;
    row.split_whitespace().next().map(ToOwned::to_owned)
}

// Kills: a reply command of the session that has no record, as `ae @…` or as a path; a refused ask;
// a third record in `b`; a repair for `ask` alone.
#[test]
fn the_printed_reply_reaches_the_asker_and_closes_the_request() {
    let w = World::new("reply");
    let [target, _] = &w.target;
    for (verb, placeholder) in [("ask", "<your reply>"), ("review", "<your review>")] {
        let (id, _) = w.opens(w.asker.as_str(), &["@b", verb, ACROSS, "@c:lead"], None);
        let line = w.printed(&id);
        let (code, out, err) = w.typed(target, &line, Some(ANSWER));
        assert_eq!(code, Some(0), "{line}: {out}{err}");
        let answer = format!("⟦ae:msg from @c:lead⟧\n[{id}] {ANSWER}");
        assert_eq!(w.rig.received(A, "lead").last(), Some(&answer), "{verb}");
        let closed = Some("replied".to_owned());
        assert_eq!(
            w.status(w.asker.as_str(), &["@a", "requests", "mine"], &id),
            closed
        );
        assert_eq!(w.status(target, &["@c", "requests", "inbox"], &id), closed);
        assert_eq!(w.status(&w.between, &["@b", "requests", "all"], &id), None);
        let wanted = format!("ae @c reply --as \"@c:lead\" \"{id}\" \"{placeholder}\"");
        assert_eq!(line, wanted, "{verb}");
    }
    // The core of a checkout prints the path of the helper instead of the short form.
    let words = [ACROSS, "@c:lead", QUESTION];
    let (code, out, err) = w.rig.helper("b", "ask", &words, Some(&w.asker));
    assert_eq!(code, Some(0), "SETUP checkout: {out}{err}");
    let id = out.trim();
    let reply = w.rig.dir("c").join("reply");
    let wanted = format!(
        "{} --as \"@c:lead\" \"{id}\" \"<your reply>\"",
        reply.display()
    );
    assert_eq!(w.printed(id), wanted, "checkout");
}

// Kills: a check that lists nothing, so that the asker sends the same request again.
#[test]
fn the_printed_check_lists_the_request() {
    let w = World::new("check");
    w.target_without_a_box();
    for verb in ["ask", "review"] {
        let (id, said) = w.opens(w.asker.as_str(), &["@b", verb, ACROSS, "@c:lead"], None);
        let head = format!("ae: {verb} {id} {UNKNOWN}");
        let line = said.trim_end().strip_prefix(&head).expect(&said);
        let (code, out, err) = w.typed(&w.asker, line, None);
        assert_eq!(code, Some(0), "{line}: {out}{err}");
        let open = Some("pending".to_owned());
        assert_eq!(status_in(&out, &id), open, "{line}: {out}");
        assert_eq!(line, "ae '@a' requests mine", "{verb}");
    }
}

// Pins base. Kills: a new spelling where the session of the helper has a record: the helper of the
// asker, the helper of the target, and a sender that has a name but no seat. In the last row both
// seats are in `c`. ae records that request in `b` alone, so the check must stay with `b`.
#[test]
fn a_helper_whose_session_has_the_record_keeps_its_commands() {
    let w = World::new("keep");
    w.target_without_a_box();
    let [_, peer] = &w.target;
    let cases: [Case<'_>; 4] = [
        (
            w.asker.as_str(),
            &["@a", "ask", ACROSS, "@c:lead"],
            None,
            Some(("a", "@c:lead")),
            "'@a' requests mine",
        ),
        (
            w.asker.as_str(),
            &["@c", "ask", ACROSS, "lead"],
            None,
            Some(("c", "lead")),
            "'@c' requests mine",
        ),
        (
            w.asker.as_str(),
            &["@b", "ask", ACROSS, "@c:lead"],
            Some("bridge"),
            Some(("b", "@c:lead")),
            "'@b' requests all",
        ),
        (
            peer.as_str(),
            &["@b", "ask", "@c:lead"],
            None,
            None,
            "'@b' requests mine",
        ),
    ];
    for (pane, words, alias, reply, check) in cases {
        let (id, said) = w.opens(pane, words, alias);
        assert_eq!(
            said,
            format!("ae: ask {id} {UNKNOWN}ae {check}\n"),
            "{words:?}"
        );
        let (_, out, err) = w.typed(pane, &format!("ae {check}"), None);
        let open = Some("pending".to_owned());
        assert_eq!(status_in(&out, &id), open, "{words:?}: {out}{err}");
        if let Some((session, name)) = reply {
            let wanted = format!("ae @{session} reply --as \"{name}\" \"{id}\" \"<your reply>\"");
            assert_eq!(w.printed(&id), wanted, "{words:?}");
        }
    }
}
