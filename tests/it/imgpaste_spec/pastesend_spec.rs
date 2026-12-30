//! Acceptance cases: a draft is not sent while the image pasted into it is
//! still being read (h42b).
//!
//! The clipboard read runs beside the composer and may take seconds. Its image
//! belongs to the draft in which `^V` was pressed, so a send waits for it, as
//! the Send of the web page does. The real chat and the real app run in a
//! private tmux here. Their clipboard tool answers only when the test opens its
//! gate, so every key below is pressed at a known moment of the read.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::time::{Duration, Instant};

use super::{Rig, WAIT, until};

/// What the one line about a send that came too early says.
const READING: &str = "the clipboard image is still being read";
/// The tool that waits is given up after 8 seconds, so a longer wait for the
/// refusal could only find the end of the read.
const HELD: Duration = Duration::from_secs(6);
/// After this time no read of the clipboard runs any more.
const GIVEN_UP: Duration = Duration::from_secs(10);

/// The rig's composer, open for writing in the app or in the owner chat.
struct Composer {
    rig: Rig,
    pane: String,
}

impl Composer {
    fn new(tag: &str, app: bool) -> Self {
        let rig = Rig::new(tag, app);
        gated(&rig);
        let pane = rig.open();
        let composer = Self { rig, pane };
        if app {
            let address = format!("to {}", composer.rig.name);
            composer.shows(WAIT, "the app composer", |s| s.contains(&address));
            composer.keys(&["i"]);
            composer.shows(WAIT, "writing starts", crate::app_mode::writing);
        } else {
            composer.shows(WAIT, "the owner prompt", |s| s.contains("to lead>"));
        }
        composer
    }

    fn keys(&self, tail: &[&str]) {
        self.rig.keys(&self.pane, tail);
    }

    fn shows(&self, within: Duration, why: &str, met: impl Fn(&str) -> bool) -> String {
        self.rig.wait(&self.pane, within, why, met)
    }

    /// Close the gate of the clipboard tool: the next read waits, and then
    /// answers as `mode` says.
    fn close(&self, mode: &str) {
        for name in ["clip-runs", "clip-go", "clip-done"] {
            let _ = fs::remove_file(self.rig.root.join(name));
        }
        fs::write(self.rig.root.join("clip-mode"), mode).expect("clipboard mode");
    }

    fn open(&self) {
        fs::write(self.rig.root.join("clip-go"), "").expect("the gate opens");
    }

    /// Whether the clipboard tool left its mark `name` since the last `close`.
    fn marked(&self, name: &str) -> bool {
        self.rig.root.join(name).exists()
    }

    /// The clipboard tool of the last `^V` runs and waits at its gate.
    fn reading(&self) {
        until("the clipboard is being read", || self.marked("clip-runs"));
    }

    /// One send that came too early: the line says why, and nothing was sent.
    fn held_back(&self) {
        self.shows(HELD, "a send waits for its image", |s| s.contains(READING));
        assert!(!self.asked(), "nothing is sent during the read");
    }

    fn asked(&self) -> bool {
        self.rig.tool.events().contains("\"action\":\"ask\"")
    }

    /// Enter sends now, and the stored words are those that `whole` accepts.
    fn sends(&self, whole: impl Fn(&str) -> bool) {
        self.keys(&["Enter"]);
        until("the next Enter sends the whole draft", || {
            self.asked()
                && self
                    .rig
                    .entries()
                    .iter()
                    .any(|(_, file)| fs::read_to_string(file).is_ok_and(|text| whole(&text)))
        });
    }
}

/// Give `rig` a clipboard tool with a gate: it says that it runs, waits for the
/// gate, but never longer than ten seconds, answers as `clip-mode` says and
/// says that it is done.
fn gated(rig: &Rig) {
    let clip = rig.root.join("clip");
    let at = |name: &str| rig.root.join(name).display().to_string();
    let script = format!(
        "#!/bin/sh\n: > '{runs}'\nn=0\nwhile [ ! -f '{go}' ] && [ $n -lt 200 ]; do sleep 0.05; n=$((n+1)); done\ncase \"$(cat '{mode}')\" in\npng) printf '\\211PNG\\r\\n\\032\\nIMGPASTE-PROBE' ;;\njunk) printf 'junkjunkjunk' ;;\nesac\n: > '{done}'\n",
        runs = at("clip-runs"),
        go = at("clip-go"),
        mode = at("clip-mode"),
        done = at("clip-done"),
    );
    fs::write(&clip, script).expect("a clipboard tool with a gate");
    fs::set_permissions(&clip, fs::Permissions::from_mode(0o755)).expect("clip executable");
    crate::warm::script(&clip);
}

/// `ab` with the cursor between the letters, `^V` there and Enter during the
/// read. `together` gives both keys to the terminal at once.
fn a_send_waits_for_the_image_of_its_draft(tag: &str, app: bool, together: bool) {
    let composer = Composer::new(tag, app);
    composer.close("png");
    composer.keys(&["-l", "ab"]);
    composer.keys(&["Left"]);
    if together {
        composer.keys(&["C-v", "Enter"]);
        composer.reading();
    } else {
        composer.keys(&["C-v"]);
        composer.reading();
        composer.keys(&["Enter"]);
    }
    composer.held_back();
    composer.open();
    composer.shows(WAIT, "the image lands at the cursor of its draft", |s| {
        s.contains("a [Image #1] b")
    });
    let (_, image) = composer.rig.image(1);
    let wire = format!("a [Image #1: \"{}\"] b", image.display());
    composer.sends(|text| text.contains(&wire));
}

/// Red at `console/term.rs:1258`: the read is bound to the writer, so the words
/// go without their image.
#[test]
fn a_send_in_the_chat_waits_for_the_image_of_its_draft() {
    a_send_waits_for_the_image_of_its_draft("pschattwo", false, false);
}

/// Red at `console/term.rs:1258`, where the read starts only after both keys of
/// one terminal read were taken.
#[test]
fn a_send_in_the_chat_waits_when_both_keys_arrive_at_once() {
    a_send_waits_for_the_image_of_its_draft("pschatone", false, true);
}

/// Red at `app/flight.rs:300`: the entry of the writer does not change with a
/// send.
#[test]
fn a_send_in_the_app_waits_for_the_image_of_its_draft() {
    a_send_waits_for_the_image_of_its_draft("psapptwo", true, false);
    a_send_waits_for_the_image_of_its_draft("psappone", true, true);
}

/// Red at `console/input.rs:2178`: a command takes its line at once too, and
/// the image lands in the question that is written next.
#[test]
fn a_command_in_the_chat_waits_for_the_image_of_its_draft() {
    let composer = Composer::new("pscommand", false);
    composer.close("png");
    composer.keys(&["-l", "/board"]);
    composer.keys(&["C-v"]);
    composer.reading();
    composer.keys(&["Enter"]);
    composer.held_back();
    composer.open();
    composer.shows(WAIT, "the image lands in the draft of the command", |s| {
        s.contains("/board [Image #1]")
    });
}

/// Red at the same two lines. The refusal ends with the read, also when the
/// read brings no image.
#[test]
fn a_read_that_fails_holds_no_later_send() {
    for (tag, app) in [("psfailchat", false), ("psfailapp", true)] {
        let composer = Composer::new(tag, app);
        composer.close("junk");
        composer.keys(&["-l", "look here"]);
        composer.keys(&["C-v"]);
        composer.reading();
        composer.keys(&["Enter"]);
        composer.held_back();
        composer.open();
        composer.shows(WAIT, "the read ends with its error", |s| {
            s.contains("clipboard image is not a PNG")
        });
        composer.sends(|text| text.contains("look here"));
    }
}

/// Red at the same two lines. A send that is held back leaves the images of
/// the draft its own: one that is erased then still leaves the disk.
#[test]
fn a_send_held_back_leaves_the_images_to_their_draft() {
    for (tag, app) in [("psownchat", false), ("psownapp", true)] {
        let composer = Composer::new(tag, app);
        composer.close("png");
        composer.open();
        composer.keys(&["C-v"]);
        let (_, first) = composer.rig.image(1);
        composer.shows(WAIT, "the first image", |s| s.contains("[Image #1]"));
        composer.close("junk");
        composer.keys(&["C-v"]);
        composer.reading();
        composer.keys(&["Enter"]);
        composer.held_back();
        composer.keys(&["BSpace"]);
        until("an erased image leaves the disk", || !first.exists());
        composer.open();
    }
}

/// Green before the repair: a read that its writer left behind holds no send of
/// the next entry, although the draft and the running read are the same. Its
/// late image reaches no draft.
#[test]
fn a_read_left_behind_holds_no_send_and_reaches_no_draft() {
    let composer = Composer::new("psleave", true);
    composer.close("png");
    composer.keys(&["-l", "look here"]);
    composer.keys(&["C-v"]);
    composer.reading();
    let begun = Instant::now();
    composer.keys(&["Escape"]);
    composer.shows(WAIT, "writing ends", |s| !crate::app_mode::writing(s));
    composer.keys(&["i"]);
    composer.shows(WAIT, "writing starts again", |s| {
        crate::app_mode::writing(s) && s.contains("look here")
    });
    composer.sends(|text| text.contains("look here"));
    composer.open();
    // On a slow host the send above can outlast the read.
    until("the old read ends", || {
        composer.marked("clip-done") || begun.elapsed() > GIVEN_UP
    });
    // A new read starts only after the app took the answer of the old one.
    composer.close("junk");
    until("the app took the old answer", || {
        composer.keys(&["C-v"]);
        composer.marked("clip-runs")
    });
    composer.keys(&["-l", "next words"]);
    let screen = composer.shows(WAIT, "the next draft", |s| s.contains("next words"));
    assert!(!screen.contains("[Image #1]"), "{screen}");
    composer.open();
}
