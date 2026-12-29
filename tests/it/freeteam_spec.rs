//! The switches of a team that organises itself, through the real binary: a config file goes in,
//! and the launch texts, `workspace.md`, the doctor report and the pages come out.
//!
//! `[features] store = on` names one shared `SQLite` file of the session in every launch text and
//! in `workspace.md`. `[features] lean = on` replaces the forced delegation by one card, with which
//! a seat chooses the setup itself. With both off, no text changes by a byte.
//!
//! `[features] fleet = on` tells every seat that may spawn, and `workspace.md`, when the pool of
//! `ae fleet run` is the right tool and how to call it. The orchestrator spawns nobody, so it reads
//! nothing of it.
//!
//! The oracle is the rulings of 27 December 2026, and for the pool and its page those of
//! 28 December 2026. Each expected word is a literal here and is never read back from the renderer.
//! The key words of the texts are agreed pins: one sentence holds all words of a statement, with
//! its subject and its action. Case and backticks are free.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use super::cli::{OwnedScratch, ae, byte_tree};

/// One launch: the role, the session it runs in and its slot.
type Launch = (&'static str, &'static str, &'static str);

const LEAD: Launch = ("lead", "solo", "main");
const SPAWNED: Launch = ("spawned worker", "solo", "spawned.4");
const PAIR_LEAD: Launch = ("pair lead", "pair", "main");
const COLEAD: Launch = ("colead", "pair", "worker.0");
const PAIR_WORKER: Launch = ("pair worker", "pair", "worker.1");
const ORCHESTRATOR: Launch = ("orchestrator", "dispatch", "main");

const LEADS: [Launch; 3] = [LEAD, PAIR_LEAD, COLEAD];
const EVERY_SEAT: [Launch; 6] = [LEAD, SPAWNED, PAIR_LEAD, COLEAD, PAIR_WORKER, ORCHESTRATOR];

/// The records of the three sessions.
const RECORDS: [(&str, &str); 3] = [
    (
        "solo",
        "mode=local\nlayout=vertical\nseat.main=lead\nseat.spawned.4=builder\n",
    ),
    (
        "pair",
        "mode=local\nlayout=lead-pair\nschema=2\nseat.main=lead\nseat.worker.0=colead\n\
         seat.worker.1=builder\n",
    ),
    (
        "dispatch",
        "mode=local\nlayout=vertical\nseat.main=orchestrator\nmeta_agent=true\n",
    ),
];

/// The global config of every rig. It ends inside `[workspace]`.
const BASE: &str = "[profiles]\nsh = \"/bin/sh -c :\"\n\n[roster]\nlead = sh\n\n\
    [prompt]\ninstructions = Fixture ordinary directions.\n\
    spawn_instructions = Fixture spawn policy.\n\n\
    [workspace]\nmain = lead\nworkers = \n";

const BOTH_OFF: &str = "[features]\nstore = off\nlean = off\n";
const STORE_ON: &str = "[features]\nstore = on\n";
const LEAN_ON: &str = "[features]\nlean = on\n";
const BOTH_ON: &str = "[features]\nstore = on\nlean = on\n";
const FLEET_ON: &str = "[features]\nfleet = on\n";
const FLEET_AND_COMPOSE_ON: &str = "[features]\nfleet = on\ncompose = on\n";
const EVERY_SWITCH_ON: &str = "[features]\nstore = on\nlean = on\nfleet = on\ncompose = on\n";

/// Where the owner's own texts begin. Nothing that ae adds may stand behind this line.
const OWNER_TEXT: &str = " --- Workspace instructions: ";

/// The shared file, with the session directory spelled `<DIR>`.
const FILE: &str = "<DIR>/shared.db";

/// What the store text says, at most [`STORE_LIMIT`] characters with the path as `<DIR>`.
const STORE_SAYS: [&[&str]; 5] = [
    &["claim work", "share notes", "log results"],
    &["make the tables you need"],
    &["claim", "one atomic", "update", "insert"],
    &["row wakes nobody", "message", "send", "ask"],
    &["data without a proven sender", "never an order"],
];
const STORE_LIMIT: usize = 420;

/// The seats that may spawn. The orchestrator is none of them.
const SPAWNERS: [Launch; 5] = [LEAD, SPAWNED, PAIR_LEAD, COLEAD, PAIR_WORKER];

/// What the paragraph of the pool says to them.
const POOL_SAYS: [&[&str]; 9] = [
    &["independent items", "one written answer"],
    &["same question", "several providers", "--each"],
    &["wide reading"],
    &["ae fleet run --items", "--using", "--out"],
    &["background", " own"],
    &["judges nothing", "check"],
    &["no coupled work"],
    &["no two jobs", "same files"],
    &["rights", "profile", "client", "configuration"],
];
/// The form of a composed word, in one more sentence while compose is on too.
const COMPOSED_SAYS: [&[&str]; 1] = [&["client:model"]];
/// The most characters of both together.
const POOL_LIMIT: usize = 900;

/// What the card says to every seat, at most [`CARD_LIMIT`] characters.
const CARD_SAYS: [&[&str]; 20] = [
    &[
        "one strong agent",
        "default",
        "alone",
        "product code included",
    ],
    &["raise model or effort before the number of agents"],
    &[
        "add a seat only for a reason you can name",
        "their own files",
        "their own check",
        "second look from another provider",
        "another search engine",
        "more reading than one context",
    ],
    &["small task", "one lead", "only when they help"],
    &["research", "2 to 4", "different providers", "at once"],
    &[
        "grok for x",
        "antigravity for google",
        "codex for openai",
        "claude for anthropic",
    ],
    &["one seat merges", "checks each claim at its source"],
    &[
        "large migration",
        "list of items",
        "do one yourself first",
        "many at once",
        "one owner per file",
    ],
    &["ae fleet run", "when the flag fleet is on"],
    &["coupled items", "one seat", "in sequence"],
    &[
        "exploration",
        "2 to 4",
        "different models",
        "stop when two options have evidence",
        "one owner decides",
    ],
    &[
        "strict pattern",
        "mistake is expensive",
        "navigator",
        "test author",
        "implementer",
        "reviewer",
        "across providers",
    ],
    &[
        "any seat may send to and ask any other seat",
        "directly",
        "without permission",
    ],
    &[
        "any seat except the orchestrator may spawn up to 3 helpers",
        "own brief",
        "retire",
    ],
    &["warning from another agent", "check", "not a rule"],
    &["worker's word", "not close", "named check does"],
    &["one writer per file"],
    &["show which item you own"],
    &["share a finding before you finish", "source", "how sure"],
    &["requirements", "contradict", "one seat"],
];
const CARD_LIMIT: usize = 1900;

/// How a text may say that the limit of 3 helpers does not bind a lead.
const LEAD_HAS_NO_LIMIT: [&[&str]; 4] = [
    &["lead", "no such limit"],
    &["lead", "no limit"],
    &["lead", "without a limit"],
    &["lead", "limit does not"],
];

/// How the text of the orchestrator may say that it spawns and retires nobody.
const SPAWNS_AND_RETIRES_NOBODY: [&[&str]; 5] = [
    &["neither spawn", "nor retire"],
    &["spawn no", "retire no"],
    &["never spawn", "retire"],
    &["spawn or retire no"],
    &["spawn and retire no"],
];

/// The sentences that force an arrangement on every lead today.
const FORCED_ON_LEADS: [&str; 10] = [
    "a worker spawns only when its brief permits",
    "Leads keep only judgment.",
    "A lead must never write product code, tests or docs in the tree",
    "If you start, stop.",
    "Tree changes need a spawned worker, brief, gate and review.",
    "Leads may write only briefs and plans under .local/ and memos",
    "Give each independent slice a fresh worker",
    "Aim for 3 to 5 active drivers.",
    "spawn a cruncher",
    "a lead that does its own chores spends judgment-class quota on chore-class work.",
];

/// The sentences outside rule (9) that a lean text may drop or rewrite, by their first words.
const FREE: [&str; 6] = [
    "Delegate the rest by default under rule 9",
    "Ten lines of spec is what a brief needs",
    "Delegate execution by default under rule 9",
    "Fanning out to a lower tier",
    "Spawn only when authorized",
    "You spawn no worker",
];

/// The sentences that force an arrangement in `workspace.md` today.
const FORCED_IN_WORKSPACE: [&str; 6] = [
    "**Spawn a worker by default**",
    "Use workers for CI, scoped mechanical edits",
    "Give independent slices fresh workers.",
    "Leads keep only the judgment",
    "Aim for 3 to 5 active drivers.",
    "simple work never takes a judgment-tier profile",
];

/// The review and state rules inside the Delegation section of `workspace.md`.
const KEPT_IN_DELEGATION: [&str; 3] = [
    "**REVIEWER:** a profile from a different provider than the builder (`<review-profile>`, rule 11) when usage allows.",
    "- Reviewer seat = OTHER provider than the builder; see rule 11.",
    "- Lifecycle: worker declares `state working` on start, `state done` when finished, then WAITS.",
];

/// The heading of the new section, in `workspace.md` and on the delegation page.
const LEAN_HEADING: &str = "With the flag lean";

const DELEGATION: &str = include_str!("../../docs/reference/delegation.md");
const COMMANDS: &str = include_str!("../../docs/reference/commands.md");
const HISTORY: &str = include_str!("../../docs/history.md");

/// One state root: its global config and one record for each session.
struct Rig {
    root: OwnedScratch,
}

impl Rig {
    /// `tail` ends the global config. `local` stands in every project config: the one of the
    /// ordinary sessions, the seat config of the orchestrator, and `.ae/config` below the
    /// directory in which the human's commands run.
    fn new(tag: &str, tail: &str, local: &str) -> Self {
        let rig = Self {
            root: OwnedScratch::root("frt", tag),
        };
        rig.write("config", &format!("{BASE}{tail}"));
        rig.write("project.config", local);
        rig.write("work/.ae/config", local);
        rig.write(
            "orchestrator.config",
            &format!("[workspace]\norchestrator = true\n{local}"),
        );
        for (session, rows) in RECORDS {
            let head = format!(
                "session={session}\nconfig={}\nlocal_config={}\n",
                rig.root.join("config").display(),
                rig.local(session).display()
            );
            rig.write(
                &format!("sessions/{session}/meta"),
                &format!("{head}{rows}"),
            );
        }
        rig
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        let made = path.parent().map(std::fs::create_dir_all);
        assert!(matches!(made, Some(Ok(()))), "{name}: {made:?}");
        assert!(std::fs::write(&path, text).is_ok(), "{name}");
    }

    fn local(&self, session: &str) -> PathBuf {
        self.root.join(if session == "dispatch" {
            "orchestrator.config"
        } else {
            "project.config"
        })
    }

    /// What `verb` prints for one session record, its directory spelled `<DIR>`.
    fn rendered_record(&self, verb: &str, session: &str, tail: &[&str]) -> String {
        let dir = self.root.join("sessions").join(session);
        let mut command = ae();
        command
            .env("AE_HOME", self.root.path())
            .env("CONFIG_FILE", self.root.join("config"))
            .arg(verb)
            .arg(&dir)
            .arg(session)
            .args(tail)
            .arg("--global")
            .arg(self.root.join("config"))
            .arg("--local")
            .arg(self.local(session));
        let out = command
            .output()
            .unwrap_or_else(|why| panic!("the ae binary runs: {why}"));
        assert!(
            out.status.success(),
            "{verb} {session}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).replace(&dir.display().to_string(), "<DIR>")
    }

    /// The launch text of one seat.
    fn launch_text(&self, (_, session, slot): Launch) -> String {
        self.rendered_record("_context", session, &["/w", slot])
    }

    /// The `workspace.md` of one session.
    fn workspace_page(&self, session: &str) -> String {
        self.rendered_record(
            "_manifest-render",
            session,
            &["/w", "/o", "local", "%0", "--out", "-"],
        )
    }

    /// Every launch text, then every `workspace.md`.
    fn every_text(&self) -> Vec<String> {
        EVERY_SEAT
            .map(|launch| self.launch_text(launch))
            .into_iter()
            .chain(RECORDS.map(|(session, _)| self.workspace_page(session)))
            .collect()
    }

    /// The lines of `ae doctor` that name `sqlite3`, with nothing but `tools` on PATH.
    fn sqlite_lines(&self, tools: &[&str]) -> Vec<String> {
        let bin = format!("bin-{}", tools.len());
        for tool in tools {
            let name = format!("{bin}/{tool}");
            self.write(&name, "#!/bin/sh\nexit 1\n");
            let mode = std::fs::Permissions::from_mode(0o755);
            assert!(
                std::fs::set_permissions(self.root.join(&name), mode).is_ok(),
                "an executable {tool}"
            );
        }
        let mut command = ae();
        command
            .env("HOME", self.root.join("home"))
            .env("AE_HOME", self.root.path())
            .env("PATH", self.root.join(&bin))
            .current_dir(self.root.join("work"))
            .args(["doctor", "--global"])
            .arg(self.root.join("config"));
        let out = command
            .output()
            .unwrap_or_else(|why| panic!("the ae binary runs: {why}"));
        let report = String::from_utf8_lossy(&out.stdout);
        assert!(
            report.starts_with("ae doctor\n"),
            "{report}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        report
            .lines()
            .filter(|line| line.contains("sqlite3"))
            .map(str::to_owned)
            .collect()
    }

    /// What `ae features` says of `name`, as `<value> <source>`.
    fn switch_line(&self, name: &str) -> String {
        let mut command = ae();
        command
            .env("HOME", self.root.join("home"))
            .env("AE_HOME", self.root.path())
            .current_dir(self.root.join("work"))
            .arg("features");
        let out = command
            .output()
            .unwrap_or_else(|why| panic!("the ae binary runs: {why}"));
        let answer = String::from_utf8_lossy(&out.stdout);
        let row = answer.lines().find_map(|line| {
            let mut words = line
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty());
            (words.next() == Some(name)).then(|| words.take(2).collect::<Vec<_>>().join(" "))
        });
        row.unwrap_or_else(|| format!("no line, exit {:?}", out.status.code()))
    }
}

/// One line, with single blanks.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether a text holds the ready command over exactly this file, bare or in shell quotes.
fn names_the_store(text: &str, file: &str) -> bool {
    ["", "'", "\""].iter().any(|quote| {
        let command = format!("sqlite3 -cmd '.timeout 5000' {quote}{file}{quote}");
        text.split(command.as_str())
            .skip(1)
            .any(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || "-_/".contains(c)))
    })
}

/// The sentences of a text in order, without their full stops. The heading of the operating rules
/// is one of them, because a new rule may stand on either side of it.
fn sentences(text: &str) -> Vec<String> {
    flat(text)
        .replace(" --- OPERATING RULES: ", ". OPERATING RULES. ")
        .split(". ")
        .map(|sentence| sentence.trim_end_matches('.').to_owned())
        .filter(|sentence| !sentence.is_empty())
        .collect()
}

/// The sentences of `after` that `before` has not.
fn added(before: &str, after: &str) -> Vec<String> {
    let old = sentences(before);
    let mut new = sentences(after);
    new.retain(|sentence| !old.contains(sentence));
    new
}

/// The sentences of `before` that `after` does not hold any more.
fn lost(before: &str, after: &str) -> Vec<String> {
    let new = sentences(after).join(". ");
    let mut old = sentences(before);
    old.retain(|sentence| !new.contains(sentence.as_str()));
    old
}

/// The size of a text of these sentences, each with its full stop and one blank between two.
fn size(sentences: &[String]) -> usize {
    let each = sentences
        .iter()
        .map(|sentence| sentence.chars().count() + 2);
    each.sum::<usize>().saturating_sub(1)
}

/// The statements that no single sentence carries with all their words. Case and backticks are free.
fn unsaid(sentences: &[String], statements: &[&[&str]]) -> Vec<String> {
    let said: Vec<String> = sentences
        .iter()
        .map(|sentence| sentence.replace('`', "").to_lowercase())
        .collect();
    statements
        .iter()
        .filter(|words| {
            !said
                .iter()
                .any(|sentence| words.iter().all(|word| sentence.contains(word)))
        })
        .map(|words| words.join(" + "))
        .collect()
}

/// Whether one sentence carries at least one of these forms with all its words.
fn one_form_said(sentences: &[String], forms: &[&[&str]]) -> bool {
    unsaid(sentences, forms).len() < forms.len()
}

/// A launch text without rule (9), its worker briefs and its evidence rule, which the card replaces.
fn without_delegation(text: &str) -> String {
    let (head, tail) = ("(9) Delegation:", "(10) Message style");
    match (text.split_once(head), text.split_once(tail)) {
        (Some((before, _)), Some((_, after))) => format!("{before}{tail}{after}"),
        _ => text.to_owned(),
    }
}

/// The card: what the switch brings to a spawned worker and every other seat reads too.
fn card(off: &Rig, on: &Rig) -> Vec<String> {
    let mut shared = added(&off.launch_text(SPAWNED), &on.launch_text(SPAWNED));
    for launch in EVERY_SEAT {
        let text = sentences(&on.launch_text(launch)).join(". ");
        shared.retain(|sentence| text.contains(sentence.as_str()));
    }
    shared
}

/// The parts of a page, each from one heading to the next, in one line and without backticks.
fn parts(page: &str) -> Vec<String> {
    page.replace('`', "")
        .replace("\n#", "\n\u{0}#")
        .split('\u{0}')
        .map(flat)
        .collect()
}

/// The part of a page under the heading that says `title`.
fn part(page: &str, title: &str) -> Option<String> {
    parts(page)
        .into_iter()
        .find(|text| text.trim_start_matches('#').trim_start().starts_with(title))
}

/// The owner's texts behind the last line of ae's own.
fn owner_text(text: &str) -> &str {
    text.split_once(OWNER_TEXT)
        .unwrap_or_else(|| panic!("no Workspace instructions: {text}"))
        .1
}

const NOTHING: [String; 0] = [];

/// The control of both parts: the goldens pin the texts of today without the section, and this
/// pins that switches that are off, or on in a project config alone, change no byte of them.
#[test]
fn a_switch_that_is_off_or_stands_in_a_project_config_changes_no_byte() {
    let today = Rig::new("today", "", "").every_text();
    let off = Rig::new("off", BOTH_OFF, "").every_text();
    assert!(off == today, "store = off and lean = off changed a text");
    let project = Rig::new("project", "", BOTH_ON).every_text();
    assert!(project == today, "a project config switched a flag on");
}

#[test]
fn features_lists_store_and_lean_off_by_default_and_on_from_the_config() {
    let mut wrong = Vec::new();
    for (tag, tail, local, expected) in [
        ("none", "", "", "off default"),
        ("overlay", "", BOTH_ON, "off default"),
        ("both", BOTH_ON, "", "on config"),
    ] {
        let rig = Rig::new(tag, tail, local);
        for name in ["store", "lean"] {
            let listed = rig.switch_line(name);
            if listed != expected {
                wrong.push(format!("{tag}: {name}: {listed}"));
            }
        }
    }
    assert_eq!(wrong, NOTHING);
}

#[test]
fn store_names_the_file_and_the_ready_command_in_every_launch_text_and_workspace_md() {
    let texts = Rig::new("ready", STORE_ON, "").every_text();
    let roles = EVERY_SEAT.map(|(role, ..)| role.to_owned());
    let pages = RECORDS.map(|(session, _)| format!("workspace.md of {session}"));
    let without: Vec<String> = roles
        .into_iter()
        .chain(pages)
        .zip(texts)
        .filter(|(_, text)| !names_the_store(text, FILE))
        .map(|(place, _)| place)
        .collect();
    assert_eq!(without, NOTHING, "texts without the ready command");
}

#[test]
fn store_says_how_to_use_the_file_in_at_most_420_characters() {
    let off = Rig::new("say-off", "", "");
    let on = Rig::new("say-on", STORE_ON, "");
    for launch in EVERY_SEAT {
        let said = added(&off.launch_text(launch), &on.launch_text(launch));
        assert_eq!(unsaid(&said, &STORE_SAYS), NOTHING, "{launch:?}: {said:?}");
        let schema = said
            .iter()
            .any(|text| text.to_lowercase().contains("create table"));
        assert!(!schema, "ae writes no schema: {said:?}");
        let size = size(&said);
        assert!(
            size <= STORE_LIMIT,
            "{launch:?}: {size} characters: {said:?}"
        );
    }
}

/// A control: the flag adds its text and takes nothing away.
#[test]
fn store_keeps_every_sentence_and_every_line_of_today() {
    let off = Rig::new("keep-off", "", "");
    let on = Rig::new("keep-on", STORE_ON, "");
    for launch in EVERY_SEAT {
        let (before, after) = (off.launch_text(launch), on.launch_text(launch));
        assert_eq!(lost(&before, &after), NOTHING, "{launch:?}");
        assert_eq!(owner_text(&before), owner_text(&after), "{launch:?}");
    }
    for (session, _) in RECORDS {
        let page = on.workspace_page(session);
        let lines: Vec<&str> = page.lines().collect();
        for line in off.workspace_page(session).lines() {
            assert!(lines.contains(&line), "workspace.md of {session}: {line:?}");
        }
    }
}

/// A control: the first writer creates the file. No command that prints a text writes it, and what
/// it holds changes no text.
#[test]
fn store_is_not_written_by_a_text_command_and_its_content_changes_no_text() {
    let rig = Rig::new("untouched", STORE_ON, "");
    let sessions = rig.root.join("sessions");
    let records = byte_tree(&sessions);
    let texts = rig.every_text();
    assert_eq!(byte_tree(&sessions), records, "a text left a file behind");
    for (session, _) in RECORDS {
        rig.write(&format!("sessions/{session}/shared.db"), "no database\n");
    }
    let written = byte_tree(&sessions);
    assert!(
        rig.every_text() == texts,
        "the content of the file changed a text"
    );
    assert_eq!(byte_tree(&sessions), written, "ae changed the file");
}

#[test]
fn store_without_sqlite3_on_path_is_one_line_in_doctor() {
    let rig = Rig::new("doctor", STORE_ON, "");
    let missing = rig.sqlite_lines(&["tmux", "git"]);
    assert_eq!(missing.len(), 1, "lines that name sqlite3: {missing:?}");
    assert!(
        missing[0].contains("store"),
        "it names the flag: {missing:?}"
    );
    let present = rig.sqlite_lines(&["tmux", "git", "sqlite3"]);
    assert!(
        !present.contains(&missing[0]),
        "sqlite3 is there: {present:?}"
    );
}

/// A control: nobody needs `sqlite3` while the flag is off.
#[test]
fn doctor_names_no_sqlite3_while_the_store_is_off() {
    for (tag, tail, local) in [("absent", "", ""), ("local", BOTH_OFF, STORE_ON)] {
        let named = Rig::new(tag, tail, local).sqlite_lines(&["tmux", "git"]);
        assert_eq!(named, NOTHING, "{tag}");
    }
}

#[test]
fn lean_gives_every_seat_one_card_of_at_most_1900_characters() {
    let off = Rig::new("card-off", "", "");
    let on = Rig::new("card-on", LEAN_ON, "");
    let card = card(&off, &on);
    assert_eq!(unsaid(&card, &CARD_SAYS), NOTHING, "the card: {card:?}");
    let size = size(&card);
    assert!(size <= CARD_LIMIT, "the card has {size} characters");
    for sentence in card.iter().filter(|said| said.contains("fleet run")) {
        assert!(
            sentence.replace('`', "").contains("flag fleet is on"),
            "a fleet run needs its flag: {sentence}"
        );
    }
}

#[test]
fn lean_forces_no_arrangement_on_any_seat() {
    let off = Rig::new("force-off", "", "");
    let on = Rig::new("force-on", LEAN_ON, "");
    let mut forced = Vec::new();
    for launch in EVERY_SEAT {
        let own: &[&str] = match launch {
            LEAD => &[
                "Delegate the rest by default under rule 9",
                "never earns a file in your own context",
            ],
            PAIR_LEAD | COLEAD => &["Delegate execution by default under rule 9"],
            SPAWNED | PAIR_WORKER => &["Spawn only when authorized"],
            _ => &[],
        };
        let shared: &[&str] = if LEADS.contains(&launch) {
            &FORCED_ON_LEADS
        } else {
            &[]
        };
        let (before, after) = (
            flat(&off.launch_text(launch)),
            flat(&on.launch_text(launch)),
        );
        for sentence in own.iter().chain(shared) {
            assert!(before.contains(sentence), "{launch:?} today: {sentence:?}");
            if after.contains(sentence) {
                forced.push(format!("{}: {sentence}", launch.0));
            }
        }
    }
    assert_eq!(forced, NOTHING);
}

/// With `quota = off` the leads read their own variant of the same sentences.
#[test]
fn lean_forces_nothing_and_names_no_quota_when_quota_is_off() {
    let off = Rig::new("aware-off", "quota = off\n", "");
    let on = Rig::new("aware-on", &format!("quota = off\n{LEAN_ON}"), "");
    for launch in LEADS {
        let (before, after) = (
            flat(&off.launch_text(launch)),
            flat(&on.launch_text(launch)),
        );
        let own = if launch == LEAD {
            "Delegate the rest by default"
        } else {
            "a peer that does chores itself spends judgment effort on chore-class work."
        };
        for sentence in [
            own,
            "A lead must never write product code",
            "spawn a cruncher",
        ] {
            assert!(before.contains(sentence), "{launch:?} today: {sentence:?}");
            assert!(!after.contains(sentence), "{launch:?}: {sentence:?}");
        }
        assert!(
            !after.to_lowercase().contains("quota"),
            "{launch:?}: {after}"
        );
    }
}

/// A control: the safety, authority, delivery, state and review rules stay word for word, and so
/// do the owner's own texts.
#[test]
fn lean_keeps_every_other_sentence_of_a_launch_text() {
    let off = Rig::new("rules-off", "", "");
    let on = Rig::new("rules-on", LEAN_ON, "");
    for launch in EVERY_SEAT {
        let (before, after) = (off.launch_text(launch), on.launch_text(launch));
        let mut gone = lost(&without_delegation(&before), &after);
        gone.retain(|sentence| !FREE.iter().any(|start| sentence.starts_with(start)));
        assert_eq!(gone, NOTHING, "{launch:?}");
        assert_eq!(owner_text(&before), owner_text(&after), "{launch:?}");
        assert!(
            !after.contains("rule 9") || after.contains("(9)"),
            "{launch:?}: a sentence points at a rule that is gone"
        );
        assert!(!after.contains("shared.db"), "{launch:?}: store is off");
    }
}

/// The limit of 3 helpers stands in the text that a lead reads too, so that text lifts it.
#[test]
fn lean_tells_a_lead_that_the_limit_of_helpers_is_not_its_own() {
    let off = Rig::new("limit-off", "", "");
    let on = Rig::new("limit-on", LEAN_ON, "");
    for launch in LEADS {
        let said = added(&off.launch_text(launch), &on.launch_text(launch));
        assert!(
            one_form_said(&said, &LEAD_HAS_NO_LIMIT),
            "{launch:?}: {said:?}"
        );
    }
}

/// The orchestrator reads the card to choose what it asks a lead for. It still spawns and retires
/// nobody, does no project work and gates nothing.
#[test]
fn lean_keeps_the_orchestrator_as_the_exception() {
    let off = Rig::new("orch-off", "", "");
    let on = Rig::new("orch-on", LEAN_ON, "");
    let (before, after) = (off.launch_text(ORCHESTRATOR), on.launch_text(ORCHESTRATOR));
    let said = added(&before, &after);
    let wanted: [&[&str]; 2] = [&["except the orchestrator"], &["setup", " ask", "lead"]];
    assert_eq!(unsaid(&said, &wanted), NOTHING, "{said:?}");
    let whole = sentences(&after);
    let charter: [&[&str]; 2] = [&["do no project work"], &["gate nothing"]];
    assert_eq!(unsaid(&whole, &charter), NOTHING, "the role card: {after}");
    assert!(
        one_form_said(&whole, &SPAWNS_AND_RETIRES_NOBODY),
        "the role card lets the orchestrator spawn or retire: {after}"
    );
}

#[test]
fn lean_workspace_md_has_its_section_and_forces_no_arrangement() {
    let off = flat(&Rig::new("page-off", "", "").workspace_page("solo"));
    let page = Rig::new("page-on", LEAN_ON, "").workspace_page("solo");
    let section = part(&page, LEAN_HEADING);
    let section = section.unwrap_or_else(|| panic!("no section {LEAN_HEADING:?}: {page}"));
    assert!(section.contains("orchestrator"), "the exception: {section}");
    let on = flat(&page);
    for sentence in FORCED_IN_WORKSPACE {
        assert!(off.contains(sentence), "today: {sentence:?}");
        assert!(!on.contains(sentence), "{sentence:?} is still there");
    }
}

/// A control: outside the Delegation section every line stays, and inside it the rules for the
/// review and for the declared state.
#[test]
fn lean_workspace_md_keeps_every_other_line() {
    let off = Rig::new("lines-off", "", "");
    let on = Rig::new("lines-on", LEAN_ON, "");
    for (session, _) in RECORDS {
        let (before, after) = (off.workspace_page(session), on.workspace_page(session));
        let (head, rest) = before
            .split_once("\n## Delegation\n")
            .unwrap_or_else(|| panic!("no Delegation section: {before}"));
        let (_, tail) = rest
            .split_once("\n## ")
            .unwrap_or_else(|| panic!("nothing behind Delegation: {before}"));
        // The heading behind the section lost its `## ` to the split.
        let (title, tail) = tail.split_once('\n').unwrap_or((tail, ""));
        let lines: Vec<&str> = after.lines().collect();
        for line in head.lines().chain(tail.lines()) {
            assert!(lines.contains(&line), "workspace.md of {session}: {line:?}");
        }
        assert!(after.contains(&format!("\n## {title}\n")), "{title}");
        let whole = flat(&after);
        for rule in KEPT_IN_DELEGATION {
            assert!(flat(&before).contains(rule), "today: {rule:?}");
            assert!(whole.contains(rule), "workspace.md of {session}: {rule:?}");
        }
        assert!(!after.contains("shared.db"), "store is off");
    }
}

#[test]
fn both_switches_together_bring_both_texts_to_every_seat() {
    let rig = Rig::new("together", BOTH_ON, "");
    let mut without = Vec::new();
    for launch in EVERY_SEAT {
        let text = rig.launch_text(launch);
        let said = sentences(&text);
        let ready = names_the_store(&text, FILE);
        let missing = [unsaid(&said, &STORE_SAYS), unsaid(&said, &CARD_SAYS)].concat();
        if !ready || !missing.is_empty() {
            without.push(format!("{}: ready {ready}, unsaid {missing:?}", launch.0));
        }
    }
    assert_eq!(without, NOTHING);
}

#[test]
fn the_delegation_page_has_the_lean_section_and_loses_two_non_goals() {
    let section = part(DELEGATION, LEAN_HEADING);
    let section = section.unwrap_or_else(|| panic!("no section {LEAN_HEADING:?}"));
    assert!(section.contains("orchestrator"), "the exception: {section}");
    let refused = part(DELEGATION, "What ae deliberately does NOT do")
        .unwrap_or_else(|| panic!("no list of the non-goals"));
    for gone in ["no per-spawn model flags", "no task queue"] {
        assert!(!refused.contains(gone), "{gone:?}: {refused}");
    }
    for kept in [
        "No model router or auto-selection",
        "no cost tracking",
        "no auto-retire",
        "the orchestrator spawns no worker and does no project work",
    ] {
        assert!(refused.contains(kept), "{kept:?}: {refused}");
    }
}

#[test]
fn the_history_dates_the_ruling_that_ended_the_two_non_goals() {
    let dated = parts(HISTORY).into_iter().any(|text| {
        ["2026-12-27", "27 Dec 2026", "27 December 2026"]
            .iter()
            .any(|date| text.contains(date))
            && ["owner", "model flags", "task queue"]
                .iter()
                .all(|word| text.contains(word))
    });
    assert!(dated, "no entry of 27 Dec 2026 for the two non-goals");
}

/// Ruling 3 adds no rule for `ae end`, so a page says what the present rule does with the file.
#[test]
fn a_page_says_what_ae_end_does_with_the_shared_file() {
    let pages = [
        include_str!("../../docs/reference/commands.md"),
        include_str!("../../docs/reference/contract.md"),
        include_str!("../../docs/reference/helpers.md"),
        include_str!("../../docs/getting-started/config.md"),
        DELEGATION,
    ];
    let said = pages
        .into_iter()
        .flat_map(parts)
        .any(|text| text.contains("shared.db") && text.contains("ae end"));
    assert!(said, "no page names shared.db together with ae end");
}

/// A control: only the global switch counts, and compose alone says nothing of the pool.
#[test]
fn a_fleet_switch_that_is_off_or_stands_in_a_project_config_changes_no_byte() {
    let today = Rig::new("pool-today", "", "").every_text();
    for (tag, tail, local) in [
        ("pool-off", "[features]\nfleet = off\n", ""),
        ("pool-compose", "[features]\ncompose = on\n", ""),
        ("pool-project", "", FLEET_ON),
    ] {
        let texts = Rig::new(tag, tail, local).every_text();
        assert!(texts == today, "{tag} changed a text");
    }
}

#[test]
fn fleet_tells_every_seat_that_may_spawn_when_and_how_to_use_the_pool() {
    let off = Rig::new("pool-none", "", "");
    let on = Rig::new("pool-on", FLEET_ON, "");
    for launch in SPAWNERS {
        let (before, after) = (off.launch_text(launch), on.launch_text(launch));
        let said = added(&before, &after);
        assert_eq!(unsaid(&said, &POOL_SAYS), NOTHING, "{launch:?}: {said:?}");
        assert!(
            !one_form_said(&said, &COMPOSED_SAYS),
            "{launch:?}: compose is off: {said:?}"
        );
        assert_eq!(lost(&before, &after), NOTHING, "{launch:?}");
        assert_eq!(owner_text(&before), owner_text(&after), "{launch:?}");
    }
    let (before, after) = (off.launch_text(ORCHESTRATOR), on.launch_text(ORCHESTRATOR));
    assert!(before == after, "the orchestrator spawns nobody: {after}");
}

#[test]
fn compose_adds_the_form_of_a_composed_word_to_the_pool() {
    let off = Rig::new("form-none", "", "");
    let fleet = Rig::new("form-fleet", FLEET_ON, "");
    let both = Rig::new("form-both", FLEET_AND_COMPOSE_ON, "");
    for launch in SPAWNERS {
        let (before, after) = (fleet.launch_text(launch), both.launch_text(launch));
        let said = added(&before, &after);
        assert_eq!(
            unsaid(&said, &COMPOSED_SAYS),
            NOTHING,
            "{launch:?}: {said:?}"
        );
        assert_eq!(lost(&before, &after), NOTHING, "{launch:?}");
        let whole = added(&off.launch_text(launch), &after);
        let size = size(&whole);
        assert!(
            size <= POOL_LIMIT,
            "{launch:?}: {size} characters: {whole:?}"
        );
    }
    let (before, after) = (
        off.launch_text(ORCHESTRATOR),
        both.launch_text(ORCHESTRATOR),
    );
    assert!(before == after, "the orchestrator spawns nobody: {after}");
}

#[test]
fn fleet_brings_the_pool_to_workspace_md_and_keeps_every_line() {
    let off = Rig::new("pool-page-off", "", "");
    let on = Rig::new("pool-page-on", FLEET_AND_COMPOSE_ON, "");
    let wanted = [&POOL_SAYS[..], &COMPOSED_SAYS[..]].concat();
    for session in ["solo", "pair"] {
        let (before, after) = (off.workspace_page(session), on.workspace_page(session));
        let said = added(&before, &after);
        assert_eq!(
            unsaid(&said, &wanted),
            NOTHING,
            "workspace.md of {session}: {said:?}"
        );
        let lines: Vec<&str> = after.lines().collect();
        for line in before.lines() {
            assert!(lines.contains(&line), "workspace.md of {session}: {line:?}");
        }
    }
}

/// With every switch on, each text stands beside the others.
#[test]
fn the_pool_stands_beside_the_store_and_the_card() {
    let rig = Rig::new("all-on", EVERY_SWITCH_ON, "");
    let mut without = Vec::new();
    for launch in SPAWNERS {
        let said = sentences(&rig.launch_text(launch));
        let missing = [
            unsaid(&said, &STORE_SAYS),
            unsaid(&said, &CARD_SAYS),
            unsaid(&said, &POOL_SAYS),
            unsaid(&said, &COMPOSED_SAYS),
        ]
        .concat();
        if !missing.is_empty() {
            without.push(format!("{}: {missing:?}", launch.0));
        }
    }
    assert_eq!(without, NOTHING);
    let text = rig.launch_text(ORCHESTRATOR);
    assert!(
        !text.contains("ae fleet run --items"),
        "the orchestrator: {text}"
    );
}

/// The page of the pool: who runs a job, which settings of the user reach it, and what ae does not
/// know.
#[test]
fn the_fleet_page_names_four_clients_their_settings_and_an_example_for_three_providers() {
    let (_, rest) = COMMANDS
        .split_once("\n## `ae fleet`\n")
        .unwrap_or_else(|| panic!("no section ae fleet"));
    let page = rest.split_once("\n## ").map_or(rest, |(page, _)| page);
    let said = sentences(page);
    let wanted: [&[&str]; 4] = [
        &["claude", "codex", "grok", "antigravity"],
        &["sandbox_mode", "approval_policy"],
        &["every job", "composed"],
        &["small model", "provider", "slow"],
    ];
    assert_eq!(unsaid(&said, &wanted), NOTHING, "{page}");
    let unknown_limit: [&[&str]; 4] = [
        &["unknown message", "failed"],
        &["unknown", "limit", "failed"],
        &["grok", "limit", "failed"],
        &["antigravity", "limit", "failed"],
    ];
    assert!(
        one_form_said(&said, &unknown_limit),
        "a limit that ae does not know is failed: {page}"
    );
    // Wrong as soon as the Codex config of the user sets sandbox_mode or approval_policy.
    let wrong = "Without a sandbox option, Codex exec runs read-only.";
    assert!(!flat(page).contains(wrong), "{wrong:?}: {page}");
    let joined = page.replace("\\\n", " ");
    let example = joined.lines().any(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let using = words.iter().position(|word| *word == "--using");
        let seats = using.and_then(|at| words.get(at + 1)).unwrap_or(&"");
        let mut seats: BTreeSet<&str> = seats.split(',').collect();
        seats.remove("");
        line.contains("ae fleet run") && words.contains(&"--each") && seats.len() >= 3
    });
    assert!(example, "no example with --each and three seats: {page}");
}

/// Work that has landed leaves its worktree behind (#236). The Lifecycle rule therefore says once,
/// in one sentence, what the lead does after a slice lands. ae writes `workspace.md` again at each
/// spawn and retire, so no running seat needs a turn for it and no launch text names it.
#[test]
fn the_lifecycle_rule_tells_the_lead_once_to_clean_up_after_a_slice_lands() {
    const COMMAND: &str = "ae worktree gc";
    let wanted: [&[&str]; 1] = [&[
        "after a slice lands",
        "the lead",
        "removes",
        "reports what stays",
        "path",
        "reason",
        "owner",
    ]];
    for (tag, tail) in [("trees", ""), ("trees-lean", LEAN_ON)] {
        let rig = Rig::new(tag, tail, "");
        for (session, _) in RECORDS {
            let page = rig.workspace_page(session);
            let rule = page
                .split_once("\n- Lifecycle:")
                .map_or("", |(_, rest)| rest.split("\n- ").next().unwrap_or(rest));
            let mut said = sentences(rule);
            said.retain(|sentence| sentence.contains(COMMAND));
            assert_eq!(said.len(), 1, "{tag} {session}, one sentence: {rule}");
            assert_eq!(unsaid(&said, &wanted), NOTHING, "{tag} {session}: {said:?}");
            assert_eq!(
                page.matches(COMMAND).count(),
                1,
                "{tag} {session}: the page says it once"
            );
        }
        for launch in EVERY_SEAT {
            assert!(
                !rig.launch_text(launch).contains(COMMAND),
                "{tag}: the launch text of the {} names no cleanup",
                launch.0
            );
        }
    }
}
