//! FROZEN ACCEPTANCE (slice wttrust): whose folder question ae answers in a linked worktree.
//!
//! The spawn, the checkouts and the watchdog are real, on a private tmux server. Only the client is
//! fake: it draws a measured question with the folders of the rig and keeps every byte it gets.
//!
//! A "yes" there trusts the main checkout. ae gives it only while four facts hold, and proves them
//! before each key: the question names the folder of the worker and the folder of the session, the
//! worker stands in `<folder of the session>-wt/<its name>`, and Git lists that worktree.

use std::path::{Path, PathBuf};

use super::{
    Rig, fs, nidle_after_the_trust_answer, symlink, text, wait_for, wait_for_submitted, write,
};
use crate::cli::{OwnedScratch, git_in};

const CODEX: &str = include_str!("../fixtures/codex-trust/codex-trust-worktree-0.180.0-200x50.txt");
const CLAUDE: &str =
    include_str!("../fixtures/claude-trust/claude-trust-repo-worktree-2.1.358-200x50.txt");
const SUBFOLDER: &str =
    include_str!("../fixtures/claude-trust/claude-trust-repo-subfolder-2.1.358-200x50.txt");
const IMPORTS: &str = include_str!("../fixtures/claude-imports/claude-imports-2.1.358-120x40.txt");

const CODEX_BUSY: &str = include_str!("../fixtures/codex-composer/codex-busy-0.180.0-199x39.esc");
const CLAUDE_BUSY: &str = include_str!("../fixtures/harness-state/claude-busy-167x40.txt");

const TASK: &str = "synthetic worktree task";
/// ae makes the worktree of `bob` on this new branch.
const MADE: [&str; 2] = ["--worktree", "topic/bob"];
const DOWN: &str = "\x1b[B";
/// What a person learns at the import question: its words, its name and the two ways out.
const ASKS: &str = "Allow external CLAUDE.md file imports?";
const WAY_AROUND: [&str; 3] = [
    "Claude Code's question about CLAUDE.md imports",
    "answer it in the pane",
    "or start the worker in the root folder of the checkout",
];

/// `frame` as the client draws it in `worker`, below the main checkout `checkout`.
fn drawn(frame: &str, worker: &Path, checkout: &Path) -> String {
    let row = |folder: &Path| format!("{}\n", folder.display());
    frame
        .replace("/private/tmp/wttrust/proj-wt/bob\n", &row(worker))
        .replace("/private/tmp/wttrust/proj\n", &row(checkout))
}

/// The measured question of Claude after the arrow.
fn yes(worker: &Path, checkout: &Path) -> String {
    drawn(CLAUDE, worker, checkout)
        .replace("❯ No, exit", "  No, exit")
        .replace("  Yes, I trust", "❯ Yes, I trust")
}

fn moved(from: &Path, to: &Path) {
    fs::rename(from, to).unwrap_or_else(|why| panic!("setup: {}: {why}", from.display()));
}

fn whole_project(checkout: &Path) -> String {
    format!("a yes would trust the whole project {}", checkout.display())
}

/// A session in the main checkout `p`. Its lead works, so ae has nothing to type or to ask there.
struct World {
    rig: Rig,
    checkout: PathBuf,
    /// Where ae puts the worktree of `bob`.
    tree: PathBuf,
    /// Where the client of `bob` finds its screens and keeps its input.
    client: PathBuf,
    /// The checkouts lie beside the home of ae, because ae starts no worker inside its own home.
    _projects: OwnedScratch,
}

impl World {
    fn new(tag: &str, tool: &str) -> Self {
        let rig = Rig::new(tag, tool, "normal");
        let projects = OwnedScratch::root("wt", tag);
        let [root, beside] = [rig.root.as_path(), projects.path()].map(|folder| {
            fs::canonicalize(folder).unwrap_or_else(|why| panic!("setup: root: {why}"))
        });
        let idle = text(root.join("idle"));
        rig.repaint(match tool {
            "codex" => CODEX_BUSY,
            _ => CLAUDE_BUSY,
        });
        let (checkout, client) = (beside.join("p"), root.join("client"));
        for made in [checkout.join("sub"), client.clone(), beside.join("other")] {
            fs::create_dir_all(&made).unwrap_or_else(|why| panic!("setup: folder: {why}"));
        }
        git_in(&checkout, &["init", "-q", "-b", "main"]);
        git_in(&checkout, &["commit", "-q", "--allow-empty", "-m", "one"]);
        for key in ["work_dir", "work_dir.main", "origin"] {
            rig.replace_meta(key, &checkout.display().to_string());
        }
        let session = rig.dir.display().to_string();
        for (name, body) in [
            ("idle", idle.as_str()),
            ("tool", tool),
            ("mode", "normal"),
            ("session-dir", session.as_str()),
            ("wire", ""),
            ("actions", ""),
        ] {
            write(client.join(name), body);
        }
        let config = format!(
            "[profiles]\nfake = \"{0}/bin/{tool} {0}/vendor.pl {0}/client\"\n[workspace]\n\
             main = lead\nlayout = vertical\nauto_trust = on\nquota = off\nauto_upgrade = off\n\
             theme = off\nmotion = off\n[features]\nworktree = on\n",
            root.display()
        );
        write(root.join("config"), config);
        Self {
            rig,
            tree: beside.join("p-wt/bob"),
            checkout,
            client,
            _projects: projects,
        }
    }

    /// A person makes the worktree of `name` with Git, at the place that ae would take.
    fn by_hand(&self, name: &str) -> PathBuf {
        let tree = self.tree.with_file_name(name);
        let path = tree.display().to_string();
        git_in(
            &self.checkout,
            &["worktree", "add", "-q", "-b", name, &path],
        );
        tree
    }

    /// `spawn bob` with `place`, for a client that draws `first`.
    fn spawns(&self, place: [&str; 2], first: &str) -> (i32, String) {
        write(self.client.join("frame"), first);
        let mut call = self.rig.command(ae::cli::SPAWN);
        for word in ["bob", "--using", "fake", place[0], place[1], "--", TASK] {
            call = call.arg(word);
        }
        let (code, out, err) = self.rig.invoke(call, "spawn");
        (code, format!("{out}\n{err}"))
    }

    /// `bob` runs in `place` and stands at an empty box. The keys so far are forgotten.
    fn works(&self, place: [&str; 2]) {
        let (code, said) = self.spawns(place, &text(self.client.join("idle")));
        assert_eq!(code, 0, "setup: bob runs: {said}");
        self.keys();
        write(self.client.join("wire"), "");
    }

    /// The client of `bob` draws `frame`.
    fn draws(&self, frame: &str) {
        let _ = fs::remove_file(self.client.join("repainted"));
        write(self.client.join("next"), frame);
        moved(&self.client.join("next"), &self.client.join("repaint"));
        wait_for("the client of bob draws", || {
            self.client.join("repainted").is_file()
        });
    }

    /// Every byte that reached the client of `bob`.
    fn keys(&self) -> String {
        let _ = fs::remove_file(self.client.join("drained"));
        write(self.client.join("drain"), "yes");
        wait_for("the client of bob read its input", || {
            self.client.join("drained").is_file()
        });
        text(self.client.join("wire"))
    }

    /// What a person reads after `ae <words>`.
    fn shows(&self, words: &[&str]) -> String {
        let mut call = self.rig.environment();
        for word in words {
            call = call.arg(word);
        }
        self.rig.invoke(call, "view").1
    }

    /// What the journal says about `bob` in the rows `action`.
    fn rows(&self, action: &str) -> Vec<String> {
        let rows = self.rig.events().into_iter();
        rows.filter(|row| row.action == action && row.target.as_deref() == Some("bob"))
            .filter_map(|row| row.summary)
            .collect()
    }

    /// ae answered this start once, and says to the journal and to the chat which checkout it
    /// trusted.
    fn trusted(&self, tool: &str) {
        let said = format!("trusted {} for bob ({tool})", self.checkout.display());
        assert_eq!(self.rows("auto-trust"), [said.as_str()], "{tool}");
        assert_eq!(self.rows("auto-trust-reserved").len(), 1, "{tool}");
        let rows = self.rig.events().into_iter();
        let chat: Vec<_> = rows
            .filter(|row| row.action == "chat")
            .filter_map(|row| row.summary)
            .filter(|summary| summary.contains("trusted"))
            .collect();
        assert_eq!(chat, [said], "{tool}: one line in the chat");
    }

    /// `bob` asks `frame`: ae names the question with `words` and types nothing. Then the question
    /// goes away.
    fn left_to_a_person(&self, case: &str, frame: &str, words: &str) {
        let told = self.rows("human-prompt").len();
        let gone = self.rows("human-prompt-cleared").len();
        self.draws(frame);
        self.rig
            .until(case, || self.rows("human-prompt").len() > told);
        let said = self.rows("human-prompt").pop().unwrap_or_default();
        assert!(said.contains(words), "{case}: {words:?} in {said:?}");
        assert_eq!(self.keys(), "", "{case}: no key");
        self.draws(&text(self.client.join("idle")));
        self.rig.until("the question is gone", || {
            self.rows("human-prompt-cleared").len() > gone
        });
    }
}

/// Both tools, and both ways to a worktree: ae made it, or a person made it at the same place.
///
/// RED on `a620a86d2` for Codex: no key, and `dialog differs from the measured one`.
///
/// Kills: an answer that names the worktree instead of the checkout it trusted, and a second answer
/// for one start.
#[test]
fn wttrust_a_worker_in_its_worktree_is_trusted_once() {
    for (tool, frame, by_ae, keys) in [
        ("codex", CODEX, true, "\r"),
        ("claude", CLAUDE, false, "\x1b[B\r"),
    ] {
        let mut world = World::new(&format!("wt-yes-{tool}"), tool);
        if by_ae {
            world.works(MADE);
        } else {
            let tree = world.by_hand("bob").display().to_string();
            world.works(["--dir", &tree]);
        }
        let question = drawn(frame, &world.tree, &world.checkout);
        world.draws(&question);
        world.rig.start_stepped();
        world.rig.wait_five_cycles();
        let told = world.rows("human-prompt");
        assert_eq!(world.keys(), keys, "{tool}: the answer alone: {told:?}");
        world.trusted(tool);
        world.draws(&question);
        world.rig.wait_five_cycles();
        assert_eq!(world.keys(), keys, "{tool}: one answer for one start");
    }
}

/// The session started in a linked folder, so its record holds the link. Git and the client name the
/// real folder. ae answers the folder question of the lead there today, so it answers `bob` too.
///
/// RED on `a620a86d2`: no key, and `dialog differs from the measured one`.
///
/// Kills: a proof that compares the text of the record with the path on the screen.
#[test]
fn wttrust_a_worker_of_a_session_behind_a_link_is_trusted_too() {
    let mut world = World::new("wt-link", "codex");
    let link = world.checkout.with_file_name("linked");
    symlink(&world.checkout, &link).unwrap_or_else(|why| panic!("setup: link: {why}"));
    for key in ["work_dir", "origin"] {
        world.rig.replace_meta(key, &link.display().to_string());
    }
    world.works(MADE);
    world.draws(&drawn(CODEX, &world.tree, &world.checkout));
    world.rig.start_stepped();
    world.rig.wait_five_cycles();
    let told = world.rows("human-prompt");
    assert_eq!(world.keys(), "\r", "the answer alone: {told:?}");
    world.trusted("codex");
}

/// No watchdog runs: the spawn itself answers, and then it hands over the task.
///
/// RED on `a620a86d2`: the spawn gives up after 15 s, `an unrecognised question`.
#[test]
fn wttrust_a_spawn_answers_for_its_worktree_and_hands_over_the_task() {
    let world = World::new("wt-spawn", "claude");
    let question = drawn(CLAUDE, &world.tree, &world.checkout);
    let (code, said) = world.spawns(MADE, &question);
    assert_eq!(code, 0, "the worker has its task: {said}");
    let actions = text(world.client.join("actions"));
    assert!(actions.starts_with("Down\nEnter\n"), "{actions}");
    let submitted = wait_for_submitted(&world.client.join("submitted"), TASK);
    assert!(submitted.contains(TASK), "{submitted}");
    world.trusted("claude");
}

/// One worker in its worktree, and one fact less in each case. At the end every fact holds, and ae
/// answers the same question of the same start. So no case was refused for another reason.
///
/// RED on `a620a86d2` in the first case: `dialog differs from the measured one`.
///
/// Kills: a proof without the session, without Git, without the name of the worker, with a resolved
/// alias in place of that name, and a person who does not learn what a "yes" trusts.
#[test]
fn wttrust_each_missing_fact_leaves_the_question_to_a_person() {
    let mut world = World::new("wt-doubt", "codex");
    let alice = world.by_hand("alice");
    world.works(MADE);
    let (checkout, tree) = (world.checkout.clone(), world.tree.clone());
    let [away, other] = ["away", "other"].map(|name| checkout.with_file_name(name));
    let whole = whole_project(&checkout);
    let question = drawn(CODEX, &tree, &checkout);
    world.rig.start_stepped();

    world.left_to_a_person(
        "the worktree of another worker on the screen",
        &drawn(CODEX, &alice, &checkout),
        &format!("the modal names {}, not the seat's folder", alice.display()),
    );
    world.left_to_a_person(
        "another main checkout on the screen",
        &drawn(CODEX, &tree, &other),
        &whole_project(&other),
    );

    let listed = checkout.join(".git/worktrees/bob");
    moved(&listed, &away);
    world.left_to_a_person("a folder that Git does not list", &question, &whole);
    moved(&away, &listed);

    let git = checkout.join(".git");
    moved(&git, &away);
    world.left_to_a_person("Git gives no answer", &question, &whole);
    moved(&away, &git);

    let below = checkout.join("sub");
    let records = |key: &str, folder: &Path| {
        world.rig.replace_meta(key, &folder.display().to_string());
    };
    records("work_dir", &below);
    world.left_to_a_person("a session in a subfolder", &question, &whole);
    // Git lists the next worktree too, but its main checkout is not the folder of the session.
    let inner = checkout.join("sub-wt/bob");
    let place = inner.display().to_string();
    git_in(&checkout, &["worktree", "add", "-q", "-b", "inner", &place]);
    records("work_dir.spawned.0", &inner);
    world.left_to_a_person(
        "a worktree beside the subfolder of the session",
        &drawn(CODEX, &inner, &below),
        &whole_project(&below),
    );
    records("work_dir.spawned.0", &tree);
    records("work_dir", &checkout);

    world.rig.replace_meta("mode", "duplicate");
    world.left_to_a_person("no local session", &question, "Trust this folder?");
    world.rig.replace_meta("mode", "local");

    records("work_dir.spawned.0", &below);
    let plain = drawn(CODEX, &below, &checkout);
    world.left_to_a_person("a plain subfolder", &plain, &whole);

    // The place of bob leads to the worktree of alice, and `--dir` records where it leads.
    moved(&tree, &away);
    symlink(&alice, &tree).unwrap_or_else(|why| panic!("setup: alias: {why}"));
    records("work_dir.spawned.0", &alice);
    let hers = drawn(CODEX, &alice, &checkout);
    world.left_to_a_person("the worktree of another worker", &hers, &whole);
    fs::remove_file(&tree).unwrap_or_else(|why| panic!("setup: alias: {why}"));
    moved(&away, &tree);
    records("work_dir.spawned.0", &tree);

    let config = world.rig.root.join("config");
    let on = text(&config);
    write(&config, on.replace("auto_trust = on", "auto_trust = off"));
    let asks = "folder trust — attach to review and answer";
    world.left_to_a_person("auto_trust = off", &question, asks);
    write(&config, on);

    world.draws(&question);
    world.rig.wait_five_cycles();
    assert_eq!(world.keys(), "\r", "every fact holds again");
    world.trusted("codex");
}

/// The lead is no worker of a spawn. It asks from a worktree that Git lists, with its own name.
///
/// Control: ae types nothing today either.
///
/// Kills: a proof that holds for every seat.
#[test]
fn wttrust_the_question_of_the_lead_stays_with_a_person() {
    let mut world = World::new("wt-lead", "codex");
    let tree = world.by_hand("lead");
    let folder = tree.display().to_string();
    world.rig.replace_meta("work_dir.main", &folder);
    world.rig.repaint(&drawn(CODEX, &tree, &world.checkout));
    world.rig.start_stepped();
    world.rig.wait_five_cycles();
    assert_eq!(world.rig.wire(), b"", "no key for the lead");
    assert_eq!(world.rig.count("human-prompt"), 1, "a person is asked once");
    assert_eq!(world.rig.count("auto-trust-reserved"), 0);
}

/// `spawn bob --dir <subfolder>` for a Claude that asks `frame` at once: what the spawn says, and
/// the one naming of the watchdog after it. ae types nothing.
fn in_a_subfolder(tag: &str, frame: &str) -> (World, String, String) {
    let mut world = World::new(tag, "claude");
    let below = world.checkout.join("sub");
    let place = below.display().to_string();
    let question = drawn(frame, &below, &world.checkout);
    let (code, said) = world.spawns(["--dir", &place], &question);
    assert_eq!(code, 1, "{tag}: the task did not arrive: {said}");
    world.rig.start_stepped();
    world.rig.wait_five_cycles();
    assert_eq!(world.keys(), "", "{tag}: no key");
    let told = world.rows("human-prompt");
    let [told] = told.as_slice() else {
        panic!("{tag}: a person is asked once: {told:?}");
    };
    let told = told.clone();
    (world, said, told)
}

/// Claude draws no `Opened from` in a plain subfolder, so nothing on the screen names the folder of
/// the worker, and a "yes" trusts more than that folder.
///
/// RED on `a620a86d2`: the watchdog names nothing.
#[test]
fn wttrust_claude_in_a_subfolder_is_named_with_what_a_yes_trusts() {
    let (world, said, told) = in_a_subfolder("wt-sub", SUBFOLDER);
    let whole = whole_project(&world.checkout);
    assert!(said.contains(&whole), "the spawn: {said}");
    for words in ["Trust this repository?", whole.as_str()] {
        assert!(told.contains(words), "{words:?} in {told:?}");
    }
}

/// The import question stands where the trust question was answered before. A person learns its
/// name and the way around it from the spawn, and its words from `list`, `next` and `brief`.
///
/// RED on `a620a86d2`: the watchdog names nothing, and the spawn says `an unrecognised question`.
#[test]
fn wttrust_a_spawn_in_a_subfolder_names_the_import_question_and_the_way_around_it() {
    let (world, said, told) = in_a_subfolder("wt-import", IMPORTS);
    for words in WAY_AROUND.into_iter().chain(["NOTHING was pasted"]) {
        assert!(said.contains(words), "the spawn: {words:?} in {said}");
    }
    assert!(told.starts_with(ASKS), "{told}");
    let waits = format!("waits at a question: {ASKS}");
    for (words, shown) in [
        (&["list"][..], waits.as_str()),
        (&["next"], waits.as_str()),
        (&["brief", "s"], ASKS),
    ] {
        let view = world.shows(words);
        assert!(view.contains(shown), "{words:?}: {shown:?} in {view}");
    }
}

/// A new Codex has no conversation id before its first turn. A new conversation would help nobody
/// then. `list` and `brief` give the same advice, and a named question comes first.
///
/// RED on `a620a86d2`: `a fresh conversation; or ae stop s; ae s --resume, then /compact (ae cannot
/// confirm it)`.
#[test]
fn wttrust_list_and_brief_tell_a_new_worker_to_wait_for_its_first_turn() {
    let mut world = World::new("wt-way", "codex");
    world.works(MADE);
    world.rig.start_stepped();
    world.rig.wait_five_cycles();
    let advice = |world: &World| {
        [&["list"][..], &["brief", "s"]].map(|words| {
            let view = world.shows(words);
            view.lines()
                .filter(|row| row.contains("bob"))
                .find_map(|row| row.split_once(" · recover: "))
                .map_or_else(
                    || panic!("no advice for bob: {view}"),
                    |(_, way)| way.to_owned(),
                )
        })
    };
    let wait = "wait for its first turn, or answer a question in its pane";
    assert_eq!(advice(&world), [wait; 2], "list, brief");
    let other = world.checkout.with_file_name("other");
    world.draws(&drawn(CODEX, &world.tree, &other));
    world.rig.wait_five_cycles();
    let first = "answer the question in its pane first";
    assert_eq!(advice(&world), [first; 2], "list, brief");
}

/// The question after the arrow, in a pane that is one column too narrow for `Opened from` and the
/// folder in one row. `claude-trust-repo-worktree-apart-yes-2.1.358-95x40.txt` is such a capture.
fn apart(worker: &Path, checkout: &Path) -> String {
    let [main, tree] = [checkout, worker].map(|folder| folder.display().to_string());
    yes(worker, checkout)
        .replace(&"─".repeat(200), &"─".repeat(tree.chars().count() + 15))
        .replace(&format!(" {main}\n"), &format!(" │ {main}\n"))
        .replace(
            &format!(" Opened from {tree}\n"),
            &format!(" │ Opened from\n │ {tree}\n"),
        )
}

/// ae pressed the arrow, and then one thing changes: the main checkout, the worktree or the layout
/// on the screen, or the list of Git, which loses `bob` or the worktree of another worker. ae proves
/// all of it again, so no Enter follows.
///
/// RED on `a620a86d2`: no arrow either, because the question has no name.
///
/// Kills: a second proof that takes the folders, the layout or the list from the first one, and one
/// that only looks whether Git still lists `bob`.
#[test]
fn wttrust_a_fact_that_changes_after_the_arrow_gets_no_enter() {
    for case in ["checkout", "worktree", "layout", "bob", "alice"] {
        let mut world = World::new(&format!("wt-nav-{case}"), "claude");
        world.by_hand("alice");
        world.works(MADE);
        let other = world.checkout.with_file_name("other");
        let next = world.client.join("after-down");
        match case {
            "checkout" => write(next, yes(&world.tree, &other)),
            "worktree" => write(next, yes(&other, &world.checkout)),
            "layout" => write(next, apart(&world.tree, &world.checkout)),
            gone => {
                let listed = world.checkout.join(".git/worktrees").join(gone);
                let names = format!("{}\n{}", listed.display(), other.join(gone).display());
                write(world.client.join("moved-by-down"), names);
            }
        }
        world.draws(&drawn(CLAUDE, &world.tree, &world.checkout));
        world.rig.start_stepped();
        world.rig.wait_five_cycles();
        assert_eq!(world.keys(), DOWN, "{case}: the arrow alone");
        assert_eq!(world.rows("auto-trust").len(), 0, "{case}");
        assert_eq!(world.rows("auto-trust-failed").len(), 1, "{case}");
        assert_eq!(world.rows("human-prompt").len(), 1, "{case}: told once");
    }
}

/// The import question takes the place of an answered folder question. The answer counts, no key
/// follows, and a person learns which question it is and the way around it.
///
/// RED on `a620a86d2`: nothing is named.
#[test]
fn wttrust_the_import_question_after_a_trust_answer_is_named_and_gets_no_key() {
    let named = nidle_after_the_trust_answer("wt-imports", IMPORTS);
    let [told] = named.as_slice() else {
        panic!("one naming: {named:?}");
    };
    assert!(told.starts_with(ASKS), "{told}");
    for words in WAY_AROUND {
        assert!(told.contains(words), "{words:?} in {told:?}");
    }
}
