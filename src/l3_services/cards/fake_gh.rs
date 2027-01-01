//! The fixture of the card tests: a scratch state root with its config, and a fake `gh`.
//!
//! The fake plays a private repository with one issue for each instance, on the calling thread. A
//! call from any other thread starts the program of the config, and that is always a small
//! program below the scratch root.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the acceptance tests own their scratch root"
)]

use std::cell::{RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use super::{Answer, Bridge, Call, Told, pass};
use crate::json::{self, Value};
use crate::telegram::bridge::Paths;
use crate::time::Timestamp;

/// 2027-01-01T12:00:00Z.
pub(crate) const NOW: i64 = 1_798_804_800;
pub(crate) const MINUTE: i64 = 60;
pub(crate) const REPO: &str = "example-owner/example-cards";
/// The issues of alpha, beta and gamma.
pub(crate) const ALPHA: i64 = 12;
pub(crate) const BETA: i64 = 13;
pub(crate) const GAMMA: i64 = 14;

thread_local! {
    static FAKE: RefCell<Option<Gh>> = const { RefCell::new(None) };
}

/// The programs of the rigs. Each has its own new folder, so no entry comes back.
static PROGRAMS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// The answer of the fake on this thread. Without one, only the program of a rig may start.
pub(crate) fn answer(call: &Call) -> Option<Answer> {
    if let Some(gh) = FAKE.with_borrow(Clone::clone) {
        return Some(gh.world().answer(call));
    }
    let program = &call.program;
    let known = PROGRAMS.lock().expect("the list").contains(program);
    let file = fs::symlink_metadata(program).is_ok_and(|seen| seen.is_file());
    assert!(known && file, "{} is no fixture", program.display());
    None
}

/// One call, as the product made it.
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) body: String,
}

impl Seen {
    /// Read the arguments. Every form that the contract does not know fails the test.
    fn of(call: &Call) -> Self {
        let words: Vec<&str> = call.args.iter().map(String::as_str).collect();
        let [
            "api",
            "--hostname",
            "github.com",
            "--method",
            method,
            path,
            rest @ ..,
        ] = words.as_slice()
        else {
            panic!("an unplanned form: {words:?}");
        };
        let planned = match rest {
            [] => *method == "GET" && call.body.is_empty(),
            ["--input", file] => {
                let folder = Path::new(file).parent();
                let private = folder.is_some_and(|folder| folder.ends_with("ae/cards"));
                *method == "PATCH" && private && !call.body.is_empty()
            }
            _ => false,
        };
        assert!(planned, "an unplanned form: {words:?}");
        Self {
            method: (*method).to_owned(),
            path: (*path).to_owned(),
            body: String::from_utf8(call.body.clone()).expect("a UTF-8 body"),
        }
    }
}

/// A method, a part of the path, and the answer that such a call gets. With `true` at the end the
/// work is done all the same.
type Fault = (&'static str, &'static str, Option<i32>, String, bool);

pub(crate) struct World {
    pub(crate) private: bool,
    /// The repository that the calls name.
    serves: &'static str,
    pub(crate) full_name: &'static str,
    /// The repository that an issue says it belongs to.
    pub(crate) home: &'static str,
    pub(crate) pull: bool,
    pub(crate) bodies: BTreeMap<i64, String>,
    calls: Vec<Seen>,
    fault: Option<Fault>,
}

impl World {
    fn answer(&mut self, call: &Call) -> Answer {
        let seen = Seen::of(call);
        self.calls.push(seen.clone());
        if let Some((method, part, code, text, lands)) = self.fault.clone()
            && seen.method.contains(method)
            && seen.path.contains(part)
        {
            if lands {
                let _ = self.serve(&seen);
            }
            let out = text.into_bytes();
            return Answer { code, out };
        }
        self.serve(&seen)
    }

    fn serve(&mut self, seen: &Seen) -> Answer {
        let rest = seen.path.strip_prefix("repos/");
        let rest = rest.and_then(|path| path.strip_prefix(self.serves));
        let number = rest.and_then(|rest| rest.strip_prefix("/issues/"));
        let number = number.and_then(|number| number.parse::<i64>().ok());
        let found = match (seen.method.as_str(), rest, number) {
            ("GET", Some(""), None) => Value::obj([
                ("id", Value::Num(77)),
                ("full_name", Value::str(self.full_name)),
                ("private", Value::Bool(self.private)),
            ]),
            ("GET", _, Some(number)) => self.issue(number),
            ("PATCH", _, Some(number)) => {
                let sent = json::parse(&seen.body).expect("a JSON body");
                assert!(
                    matches!(&sent, Value::Obj(fields) if fields.len() == 1),
                    "the body alone changes"
                );
                let text = sent.get_str("body").expect("a card text").to_owned();
                self.bodies.insert(number, text);
                self.issue(number)
            }
            _ => panic!("an unplanned call: {} {}", seen.method, seen.path),
        };
        Answer {
            code: Some(0),
            out: found.render().into_bytes(),
        }
    }

    fn issue(&self, number: i64) -> Value {
        let url = format!("https://api.github.com/repos/{}/issues/{number}", self.home);
        let body = self.bodies.get(&number).map_or(Value::Null, Value::str);
        let mut fields = vec![
            ("number", Value::Num(number)),
            ("url", Value::str(url)),
            ("body", body),
        ];
        if self.pull {
            fields.push(("pull_request", Value::obj([("url", Value::str("x"))])));
        }
        Value::obj(fields)
    }
}

/// The handle of the fake repository.
#[derive(Clone)]
pub(crate) struct Gh(Rc<RefCell<World>>);

impl Gh {
    pub(crate) fn world(&self) -> RefMut<'_, World> {
        self.0.borrow_mut()
    }

    pub(crate) fn put(&self, issue: i64, body: String) {
        self.world().bodies.insert(issue, body);
    }

    /// Another private repository, with blank issues, takes the place of the one before.
    pub(crate) fn turn_to(&self, name: &'static str) {
        let mut world = self.world();
        (world.serves, world.full_name, world.home) = (name, name, name);
        world.bodies.clear();
    }

    /// The text of the own issue.
    pub(crate) fn own(&self) -> String {
        let own = self.world().bodies.get(&ALPHA).cloned();
        own.unwrap_or_default()
    }

    pub(crate) fn fault(
        &self,
        (method, part): (&'static str, &'static str),
        code: Option<i32>,
        text: &str,
        lands: bool,
    ) {
        self.world().fault = Some((method, part, code, text.to_owned(), lands));
    }

    /// Every call fails this way.
    pub(crate) fn fail(&self, code: Option<i32>, text: &str) {
        self.fault(("", ""), code, text, false);
    }

    pub(crate) fn heal(&self) {
        self.world().fault = None;
    }

    /// The calls since the last reading, as far as `method` names them.
    pub(crate) fn take(&self, method: &str) -> Vec<Seen> {
        let mut calls = std::mem::take(&mut self.world().calls);
        calls.retain(|call| call.method.contains(method));
        calls
    }
}

/// One state root with its config, its program and the fake repository.
pub(crate) struct Rig {
    pub(crate) base: PathBuf,
    pub(crate) gh: Gh,
    /// Minute 0 of this rig.
    pub(crate) zero: i64,
}

impl Rig {
    /// The instance `alpha`. It watches `gamma`, because the ring is closed.
    pub(crate) fn new() -> Self {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let scratch = fs::canonicalize(std::env::temp_dir()).expect("the scratch folder");
        let nanos = UNIX_EPOCH.elapsed().expect("a clock").as_nanos();
        let base = scratch.join(format!("ae-kt-{}-{made}-{nanos}", std::process::id()));
        // A folder that is there already is refused, and nobody removes it: the guard comes later.
        let mut folder = fs::DirBuilder::new();
        folder.mode(0o700).create(&base).expect("a new folder");
        PROGRAMS.lock().expect("the list").insert(base.join("gh"));
        let gh = Gh(Rc::new(RefCell::new(World {
            private: true,
            serves: REPO,
            full_name: REPO,
            home: REPO,
            pull: false,
            bodies: BTreeMap::new(),
            calls: Vec::new(),
            fault: None,
        })));
        FAKE.set(Some(gh.clone()));
        let rig = Self {
            base,
            gh,
            zero: NOW,
        };
        fs::create_dir_all(rig.base.join("ae/sessions")).expect("the state root");
        private(&rig.base.join("ae"), 0o700);
        // A call that a test does not expect fails.
        rig.program("exit 97");
        fs::write(rig.base.join("token"), "000:example\n").expect("a dummy token");
        private(&rig.base.join("token"), 0o600);
        let config = format!(
            "[workspace]\nmain = lead\n\n[telegram]\nenabled = true\ntoken_file = {}/token\n\
             chat_id = -1001234567890\nallowed_user_ids = 42\n\n{}",
            rig.base.display(),
            rig.section()
        );
        fs::write(rig.paths().config, config).expect("the config");
        rig
    }

    /// The same instance with minute 30 at the real time, for the loops with their own clock. Its
    /// neighbour wrote its last card at minute 0, and every card is awake for hours around now.
    pub(crate) fn live() -> Self {
        let mut rig = Self::new();
        rig.zero = Timestamp::now().epoch() - 30 * MINUTE;
        let clock = |minute| Timestamp::from_epoch(rig.at(minute)).to_string()[11..16].to_owned();
        let awake = format!("{}-{}", clock(-300), clock(300));
        rig.edit("08:00-20:00", &awake);
        let card = peer(GAMMA, 5, rig.zero).replace("08:00-20:00", &awake);
        rig.gh.put(GAMMA, card);
        rig
    }

    /// The two sections of this feature.
    pub(crate) fn section(&self) -> String {
        format!(
            "[features]\ncards = on\n\n[cards]\nname = alpha\nrepo = {REPO}\n\
             instances = alpha:12, beta:13, gamma:14\ngh = {}/gh\nawake = 08:00-20:00\n",
            self.base.display()
        )
    }

    pub(crate) fn paths(&self) -> Paths {
        Paths::under(self.base.join("ae"))
    }

    /// Put `to` in the place of `from` in the config.
    pub(crate) fn edit(&self, from: &str, to: &str) {
        let path = self.paths().config;
        let text = fs::read_to_string(&path).expect("the config");
        assert_eq!(text.matches(from).count(), 1, "{from:?} in {text}");
        fs::write(path, text.replace(from, to)).expect("the config");
    }

    pub(crate) fn program(&self, lines: &str) {
        let path = self.base.join("gh");
        fs::write(&path, format!("#!/bin/sh\n{lines}\n")).expect("the scratch program");
        private(&path, 0o700);
    }

    /// A program that plays the private repository with empty issues and writes down what it gets.
    /// Of its environment it keeps the names alone, and whether `HOME` is absolute.
    pub(crate) fn recorder(&self) {
        let api = "https://api.github.com/repos";
        self.program(&format!(
            r#"d="${{0%/*}}"
printf '%s\n' "$*" >> "$d/calls"
/usr/bin/awk 'BEGIN {{ for (name in ENVIRON) print name }}' >> "$d/env"
case "$HOME" in /*) echo yes ;; *) echo no ;; esac >> "$d/home"
pwd >> "$d/folder"
case "$*" in
*PATCH*)
  body=$(/bin/cat "$8")
  /bin/ls -l "$8" > "$d/rights"
  printf '{{"number":12,"url":"{api}/{REPO}/issues/12",%s' "${{body#?}}"
  printf '%s' "$body" > "$d/part" && /bin/mv "$d/part" "$d/sent" ;;
*/issues/*) printf '{{"number":%s,"url":"{api}/{REPO}/issues/%s","body":null}}' "${{6##*/}}" "${{6##*/}}" ;;
*) printf '{{"full_name":"{REPO}","private":true}}' ;;
esac"#
        ));
    }

    /// What the program wrote into `name`, or nothing.
    pub(crate) fn noted(&self, name: &str) -> String {
        fs::read_to_string(self.base.join(name)).unwrap_or_default()
    }

    pub(crate) fn at(&self, minute: i64) -> i64 {
        self.zero + minute * MINUTE
    }

    /// One pass at `minute`.
    pub(crate) fn pass(&self, from: Bridge, minute: i64, tell: &mut dyn FnMut(&str) -> Told) {
        pass(&self.paths(), from, self.at(minute), tell);
    }

    /// A pass every five minutes, both ends included. Each line with its minute.
    pub(crate) fn run(&self, first: i64, last: i64) -> Vec<(i64, String)> {
        let mut told = Vec::new();
        for minute in (first..=last).step_by(5) {
            self.pass(Bridge::Telegram, minute, &mut |line| {
                told.push((minute, line.to_owned()));
                Told::Sent
            });
        }
        told
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        FAKE.set(None);
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn private(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("the rights");
}

/// The card text of another instance.
pub(crate) fn peer(issue: i64, rev: i64, at: i64) -> String {
    let name = if issue == GAMMA { "gamma" } else { "beta" };
    format!(
        "card v1\nname: {name}\nrev: {rev}\nat: {}\nversion: 2027.1.6\n\
         awake: 08:00-20:00\ndecisions: 2\nneeds: 1\n",
        Timestamp::from_epoch(at)
    )
}
