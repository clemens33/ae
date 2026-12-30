//! Foreground scheduling. Only the coordinator writes the index and parks clients.
use crate::compose::{self, HeadlessPlan, Output};
use crate::fleet_state::{STATES, copies, row};
use crate::transport::fleet::{Guard, Launch};
use crate::{
    archive, doors, features, install,
    json::{self, Value},
    redact, store, watchdog,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::Path;
use std::time::{Duration, Instant};

const INDEX: &str = "index.tsv";
const MANIFEST: &str = "manifest";
type Result<T> = io::Result<T>;

enum Outcome {
    Recorded(&'static str, String),
    Stop(io::Error),
}

struct Seat {
    name: String,
    request: String,
    account: (&'static str, String),
    plan: HeadlessPlan,
    remove: Vec<&'static str>,
}

impl Seat {
    fn new(word: &str, global: &Path) -> Result<Self> {
        let home = doors::home().filter(|dir| dir.is_absolute());
        let refusal =
            |why: String| io::Error::other(format!("seat {}: {why}", word.escape_debug()));
        let seat = compose::resolve(word, global, home.as_deref()).map_err(refusal)?;
        let inherited = match seat.tool().adapter().config_home_env {
            Some("CLAUDE_CONFIG_DIR") => doors::claude_config_dir(),
            Some("CODEX_HOME") => doors::codex_home(),
            _ => None,
        };
        if inherited.is_some() && home.is_none() {
            return Err(io::Error::other(
                "an inherited client account requires absolute HOME",
            ));
        }
        let clear = seat.inherited_account_to_clear(inherited.as_deref().map(Path::new));
        let plan = seat.headless().map_err(refusal)?;
        Ok(Self {
            name: seat.word().to_owned(),
            request: seat.interactive().as_str().to_owned(),
            account: (
                seat.tool().as_str(),
                seat.client().unwrap_or("default").to_owned(),
            ),
            remove: plan.unset_env.iter().copied().chain(clear).collect(),
            plan,
        })
    }

    fn claude(&self) -> bool {
        matches!(self.plan.output, Output::ClaudeJson)
    }
}

struct Run<'a> {
    dir: &'a Path,
    items: Vec<String>,
    seats: Vec<Seat>,
    template: String,
    each: bool,
    width: usize,
    timeout: Duration,
}

fn read(path: &Path) -> Result<String> {
    read_with_header(path, 0)
}

fn read_manifest(dir: &Path) -> Result<String> {
    // The full items file still fits after the 64 hex digits, tab, copy count and newline.
    read_with_header(&dir.join(MANIFEST), 64 + 1 + 20 + 1)
}

fn read_with_header(path: &Path, header: u64) -> Result<String> {
    match store::read_capped(path, (64 << 20) + header) {
        Ok(store::SourceRead::Ready(bytes)) => String::from_utf8(bytes).map_err(io::Error::other),
        Ok(store::SourceRead::Absent) => {
            Err(io::Error::other(format!("missing {}", path.display())))
        }
        Ok(store::SourceRead::Invalid(why) | store::SourceRead::Unreadable(why)) => {
            Err(io::Error::other(format!("{}: {why}", path.display())))
        }
        Err(_) => Err(io::Error::other(format!(
            "cannot read {} (maximum 64 MiB{})",
            path.display(),
            if header == 0 { "" } else { " plus the header" }
        ))),
    }
}

impl<'a> Run<'a> {
    fn parse(args: &'a [String], global: &Path) -> Result<Self> {
        if doors::fleet_marker().is_some() {
            return Err(io::Error::other("a fleet job cannot start a fleet"));
        }
        let mut flags = BTreeMap::new();
        let mut words = args.iter().map(String::as_str);
        let mut each = false;
        while let Some(key) = words.next() {
            if key == "--each" && !each {
                each = true;
                continue;
            }
            if !matches!(
                key,
                "--items" | "--using" | "--out" | "--prompt" | "--jobs" | "--timeout"
            ) || flags
                .insert(
                    key,
                    words
                        .next()
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| io::Error::other(format!("{key} needs a value")))?,
                )
                .is_some()
            {
                return Err(io::Error::other(format!(
                    "invalid or repeated argument {key}"
                )));
            }
        }
        let required = |key: &str| {
            flags
                .get(key)
                .copied()
                .ok_or_else(|| io::Error::other(format!("missing {key}")))
        };
        let width = flags
            .get("--jobs")
            .unwrap_or(&"4")
            .parse()
            .ok()
            .filter(|n| (1..=100).contains(n))
            .ok_or_else(|| io::Error::other("--jobs needs 1 to 100"))?;
        let seconds = flags
            .get("--timeout")
            .unwrap_or(&"1200")
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| io::Error::other("--timeout needs positive seconds"))?;
        let items: Vec<_> = read(Path::new(required("--items")?))?
            .lines()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if !(1..=4096).contains(&items.len()) {
            return Err(io::Error::other("--items needs 1 to 4096 non-empty lines"));
        }
        let template = flags
            .get("--prompt")
            .map_or_else(|| Ok("{item}".to_owned()), |s| read(Path::new(s)))?;
        if !template.contains("{item}") {
            let path = crate::terminal::inert(required("--prompt")?);
            return Err(io::Error::other(format!(
                "{path} has no {{item}}, so every job would get the same text. Write {{item}} where the line belongs"
            )));
        }
        let seats = required("--using")?
            .split(',')
            .map(|word| Seat::new(word, global))
            .collect::<Result<Vec<_>>>()?;
        if each && seats.iter().map(|s| &s.name).collect::<BTreeSet<_>>().len() != seats.len() {
            return Err(io::Error::other("duplicate --each seat"));
        }
        let run = Self {
            dir: Path::new(required("--out")?),
            items,
            seats,
            template,
            each,
            width,
            timeout: Duration::from_secs(seconds),
        };
        run.validate()?;
        Ok(run)
    }

    fn validate(&self) -> Result<()> {
        let inserts = self.template.matches("{item}").count();
        let fixed = self.template.len() - inserts * "{item}".len();
        if self
            .items
            .iter()
            .any(|s| fixed.saturating_add(inserts.saturating_mul(s.len())) > 64 << 20)
        {
            return Err(io::Error::other("expanded prompt exceeds 64 MiB"));
        }
        if self.seats.iter().any(|seat| seat.plan.slash_commands) {
            for (i, item) in self.items.iter().enumerate() {
                if self
                    .template
                    .replace("{item}", item)
                    .trim_start()
                    .starts_with('/')
                {
                    return Err(io::Error::other(format!(
                        "item {} starts with a slash. Use --prompt FILE with words before {{item}}",
                        i + 1
                    )));
                }
            }
        }
        Ok(())
    }

    fn copies(&self) -> usize {
        if self.each { self.seats.len() } else { 1 }
    }

    fn jobs(&self) -> usize {
        self.items.len() * self.copies()
    }

    fn header(&self, items: &[impl std::fmt::Debug]) -> String {
        let words: Vec<_> = self
            .seats
            .iter()
            .map(|s| (&s.name, &s.account, &s.request, &s.plan.env))
            .collect();
        let hash = install::sha256_hex(
            format!("{} {words:?} {:?} {:?}", self.each, self.template, items).as_bytes(),
        );
        format!("{hash}\t{}", self.copies())
    }

    /// A matching folder needs a new manifest only when the list grew.
    fn check_manifest(&self, previous: &str) -> Result<bool> {
        let (old, body) = previous
            .split_once('\n')
            .ok_or_else(|| io::Error::other("invalid manifest"))?;
        let before: Vec<_> = body.split('\n').collect();
        let same = before
            .iter()
            .zip(&self.items)
            .take_while(|(a, b)| **a == b.as_str())
            .count();
        let same_setup = old == self.header(&before);
        if same == before.len() && same_setup {
            return Ok(same < self.items.len());
        }
        let mut why = String::new();
        if same != before.len() || same != self.items.len() {
            why = format!(
                "the items changed from item {} on ({} before, {} now)",
                same + 1,
                before.len(),
                self.items.len()
            );
            if same_setup {
                return Err(io::Error::other(format!(
                    "{why}. Take a new --out, or a file with only the new items"
                )));
            }
            why.push_str(" and ");
        }
        Err(io::Error::other(format!(
            "{why}the prompt or the seats changed. Take a new --out"
        )))
    }

    fn resume(&self) -> Result<BTreeSet<(usize, usize)>> {
        let mut kept = String::new();
        let mut done = BTreeSet::new();
        let previous = match store::read_capped_in(self.dir, INDEX, 64 << 20) {
            Ok(store::SourceRead::Absent) => Vec::new(),
            Ok(store::SourceRead::Ready(bytes)) => bytes,
            _ => return Err(io::Error::other("cannot read the fleet index")),
        };
        let text = String::from_utf8(previous).map_err(io::Error::other)?;
        for line in text.lines() {
            if let Some((n, word, "ok")) = row(line)
                && n <= self.items.len()
                && let Some(k) = self.seats.iter().enumerate().position(|(k, s)| {
                    s.name == word
                        && store::source_presence(&self.dir.join(format!("{n}-{}.md", k + 1)))
                            == store::SourcePresence::Regular
                })
                && done.insert((n - 1, if self.each { k } else { 0 }))
            {
                kept.push_str(line);
                kept.push('\n');
            }
        }
        store::publish_private_in(self.dir, INDEX, kept.as_bytes())?;
        Ok(done)
    }

    fn prepare(&self) -> Result<std::fs::File> {
        let create = DirBuilder::new().mode(0o700).create(self.dir);
        if let Err(e) = create
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            if e.kind() == io::ErrorKind::NotFound
                && let Some(parent) = self.dir.parent()
                && !parent.as_os_str().is_empty()
            {
                return Err(io::Error::other(format!(
                    "the folder {} does not exist. ae creates only the last folder",
                    crate::terminal::inert(&parent.to_string_lossy())
                )));
            }
            return Err(e);
        }
        store::prove_real_directory(self.dir)?;
        let lock = OpenOptions::new().read(true).open(self.dir)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::other(format!(
                    "a run is still active in this folder. See ae fleet status {}",
                    crate::terminal::inert(&self.dir.to_string_lossy())
                )));
            }
            Err(fs::TryLockError::Error(why)) => return Err(why),
        }
        let fresh = archive::read_entries(self.dir)?.is_empty();
        if fresh {
            lock.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        if fresh || self.check_manifest(&read_manifest(self.dir)?)? {
            let manifest = format!("{}\n{}", self.header(&self.items), self.items.join("\n"));
            store::publish_private_in(self.dir, MANIFEST, manifest.as_bytes())?;
        }
        Ok(lock)
    }

    fn introduce(&self, err: &mut impl Write, kept: usize) {
        if self.width > std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
        {
            let _ = writeln!(
                err,
                "ae fleet: more jobs than cores, about 250 MiB per agent"
            );
        }
        let items = self.items.len();
        let seats = self.seats.len();
        let jobs = self.jobs();
        let item = if items == 1 { "item" } else { "items" };
        let seat = if seats == 1 { "seat" } else { "seats" };
        let job = if jobs == 1 { "job" } else { "jobs" };
        let size = if self.each || seats == 1 {
            format!("{items} {item} x {seats} {seat} = {jobs} {job}")
        } else {
            format!("{items} {item} = {jobs} {job}, shared by {seats} seats")
        };
        let seconds = self.timeout.as_secs();
        let limit = if seconds.is_multiple_of(60) {
            format!("{} min", seconds / 60)
        } else {
            format!("{seconds} s")
        };
        let folder = crate::terminal::inert(&self.dir.join("work").to_string_lossy());
        let again = if kept == 0 {
            String::new()
        } else {
            let answers = if kept == 1 { "answer" } else { "answers" };
            format!("; {kept} finished {answers} kept, {} to do", jobs - kept)
        };
        let _ = writeln!(
            err,
            "ae fleet: {size}, up to {} at a time, limit {limit} per try, each in its own empty folder below {folder}{again}",
            self.width
        );
    }

    fn execute(&self, err: &mut impl Write) -> Result<Counts> {
        let lock = self.prepare()?;
        let done = self.resume()?;
        let mut index = OpenOptions::new().append(true).open(self.dir.join(INDEX))?;
        let work = self.dir.join("work");
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&work)?;
        store::prove_real_directory(&work)?;
        let guard = Guard::start(&lock)?;
        let copies = self.copies();
        let mut counts = Counts([done.len(), 0, 0, 0, 0]);
        counts.report(&guard, self.jobs())?;
        self.introduce(err, done.len());
        let mut queue = (0..self.items.len())
            .flat_map(|i| (0..copies).map(move |k| (i, k)))
            .filter(|job| !done.contains(job));
        let mut parked = BTreeSet::new();
        std::thread::scope(|scope| {
            let (send, recv) = std::sync::mpsc::channel::<((usize, usize), Outcome, u64)>();
            let mut active = 0;
            let mut abort = None;
            loop {
                while abort.is_none()
                    && active < self.width
                    && let Some((i, slot)) = queue.next()
                {
                    let first = if self.each {
                        slot
                    } else {
                        i % self.seats.len()
                    };
                    let available = (first..first + (if self.each { 1 } else { self.seats.len() }))
                        .map(|k| k % self.seats.len())
                        .find(|&k| !parked.contains(&self.seats[k].account));
                    let tx = send.clone();
                    let guard = &guard;
                    let spawned = std::thread::Builder::new().spawn_scoped(scope, move || {
                        let start = Instant::now();
                        let k = available.unwrap_or(first);
                        let result = if available.is_some() {
                            self.item(guard, i, k)
                        } else {
                            Outcome::Recorded("skipped", String::new())
                        };
                        let _ = tx.send(((i, k), result, start.elapsed().as_secs()));
                    });
                    if let Err(e) = spawned {
                        abort = Some(e);
                        break;
                    }
                    active += 1;
                }
                if active == 0 {
                    break;
                }
                let ((i, k), result, seconds) = recv.recv().map_err(io::Error::other)?;
                active -= 1;
                let (status, detail) = match result {
                    Outcome::Recorded(status, detail) => (status, detail),
                    Outcome::Stop(why) => {
                        abort = Some(why);
                        continue;
                    }
                };
                let seat = &self.seats[k];
                if status == "limit" {
                    parked.insert(&seat.account);
                }
                let n = i + 1;
                let record = format!(
                    "{n}\t{}\t{status}\t{seconds}\t{}\n",
                    seat.name, seat.account.1
                );
                index.write_all(record.as_bytes())?;
                counts.add(status);
                counts.report(&guard, self.jobs())?;
                let row = format!("{n} {} {status} {seconds}s", seat.name);
                match status {
                    "ok" => {
                        let _ = writeln!(err, "{row}");
                    }
                    "skipped" => {
                        let _ = writeln!(err, "{row}: {SKIPPED}");
                    }
                    _ => {
                        let path = self.dir.join(format!("{n}-{}.err", k + 1));
                        let file = crate::terminal::inert(&path.to_string_lossy());
                        let _ = writeln!(err, "{row}: {detail} ({file})");
                    }
                }
            }
            if let Some(why) = abort {
                return Err(io::Error::other(format!(
                    "{why}. Run the same command again"
                )));
            }
            Ok(counts)
        })
    }

    fn item(&self, guard: &Guard, i: usize, k: usize) -> Outcome {
        let mut tail = String::new();
        self.job(guard, i, k, &mut tail).unwrap_or_else(|e| {
            let reason = redact::redact_text(&format!("{e}\n{tail}")).0;
            let _ = store::publish_private_in(
                self.dir,
                &format!("{}-{}.err", i + 1, k + 1),
                reason.as_bytes(),
            );
            Outcome::Recorded("failed", reason_line(&reason))
        })
    }

    fn job(&self, guard: &Guard, i: usize, k: usize, tail: &mut String) -> Result<Outcome> {
        let at = |path: &Path, e: io::Error| {
            io::Error::new(e.kind(), format!("{}: {e}", path.display()))
        };
        let seat = &self.seats[k];
        let stem = format!("{}-{}", i + 1, k + 1);
        let cwd = self.dir.join("work").join(&stem);
        let plan = &seat.plan;
        let n = i + 1;
        let slots = if self.each {
            k + 1..=k + 1
        } else {
            1..=self.seats.len()
        };
        for slot in slots {
            for ext in ["md", "err"] {
                let path = self.dir.join(format!("{n}-{slot}.{ext}"));
                if let Err(e) = fs::remove_file(&path)
                    && e.kind() != io::ErrorKind::NotFound
                {
                    return Err(at(&path, e));
                }
            }
        }
        let mut retry = true;
        loop {
            if let Err(e) = fs::remove_dir_all(&cwd)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(at(&cwd, e));
            }
            DirBuilder::new()
                .mode(0o700)
                .create(&cwd)
                .map_err(|e| at(&cwd, e))?;
            let prompt = self.template.replace("{item}", &self.items[i]);
            let launch = Launch {
                program: &plan.program,
                args: &plan.args,
                env: &plan.env,
                remove: &seat.remove,
                cwd: &cwd,
                prompt: prompt.into_bytes(),
                timeout: self.timeout,
            };
            let raw = match guard.run(launch) {
                Ok(completed) => completed.0,
                Err(why) => return Ok(Outcome::Stop(why)),
            };
            let (status, text) = match raw {
                Ok(raw) => {
                    let result = answer(seat, &raw);
                    *tail = raw.stderr;
                    result
                }
                Err(e) if e.kind() == io::ErrorKind::TimedOut => ("timeout", e.to_string()),
                Err(e) => ("failed", e.to_string()),
            };
            if retry && status == "retry" {
                retry = false;
                continue;
            }
            let status = if status == "retry" { "failed" } else { status };
            let (ext, body) = if status == "ok" {
                ("md", text)
            } else {
                ("err", redact::redact_text(&text).0)
            };
            let name = format!("{stem}.{ext}");
            store::publish_private_in(self.dir, &name, body.as_bytes())
                .map_err(|e| at(&self.dir.join(name), e))?;
            let detail = match status {
                "ok" => String::new(),
                "timeout" => "time limit reached".to_owned(),
                _ => reason_line(&body),
            };
            return Ok(Outcome::Recorded(status, detail));
        }
    }
}

fn answer(seat: &Seat, raw: &crate::transport::fleet::Capture) -> (&'static str, String) {
    let diagnostic = &raw.stderr;
    let mut text = raw.stdout.clone();
    let mut valid = raw.success;
    if seat.claude() {
        let object = json::parse(&text).ok();
        let field = |key: &str| object.as_ref()?.get(key);
        valid &= field("is_error") == Some(&Value::Bool(false))
            && field("subtype").and_then(Value::as_str) == Some("success");
        if let Some(last) = field("result").and_then(Value::as_str) {
            let mut pieces = Vec::new();
            if let Some(Value::Arr(earlier)) = field("earlier_results") {
                pieces.extend(earlier.iter().filter_map(Value::as_str));
            }
            pieces.push(last);
            text = pieces.join("\n\n");
        } else {
            valid = false;
        }
        if raw.success
            && diagnostic
                .lines()
                .any(|line| line.starts_with("Background tasks still running"))
        {
            return ("failed", format!("{diagnostic}\n{text}"));
        }
    }
    if valid && !text.trim().is_empty() {
        return ("ok", text);
    }
    let why = format!("{diagnostic}\n{text}");
    for line in why.lines().rev().filter(|line| !line.is_empty()).take(3) {
        let notice = line
            .trim_start_matches("ERROR: ")
            .trim_start_matches("Error: ");
        if watchdog::headless_limit(seat.account.0, notice) {
            return ("limit", why);
        }
        if notice.starts_with("Not logged in") || notice.contains("Please run /login") {
            return ("failed", why);
        }
    }
    ("retry", why)
}

const SKIPPED: &str = "not started, usage limit";

/// Use the same redacted report for both the live row and a later status.
fn reason_line(report: &str) -> String {
    let mut last = "no error output";
    let mut error = None;
    for (i, line) in report.lines().map(str::trim).enumerate() {
        if i == 0 && line == "stream exceeds 1 MiB"
            || line.starts_with("Background tasks still running")
        {
            return crate::fleetfeed::clean(line, 200);
        }
        if !line.contains(char::is_alphanumeric) {
            continue;
        }
        last = line;
        if let Some(prefix) = line.get(..5)
            && prefix.eq_ignore_ascii_case("error")
            && line[5..].starts_with(|ch: char| ch == ':' || ch.is_whitespace())
        {
            let words = line[5..].trim_start_matches(':').trim();
            if words.contains(char::is_alphanumeric) {
                error = Some(words);
            }
        }
    }
    crate::fleetfeed::clean(error.unwrap_or(last), 200)
}

#[derive(Default)]
struct Counts([usize; 5]);

const REPEAT: &str = "Repeat the same command to go on: finished answers are kept";

impl Counts {
    fn report(&self, guard: &Guard, jobs: usize) -> Result<()> {
        let mut line = Vec::new();
        self.show(&mut line)?;
        let left = jobs - self.0.iter().sum::<usize>();
        writeln!(line, "unfinished {left}. {REPEAT}")?;
        guard.send(&line)
    }

    fn add(&mut self, status: &str) {
        if let Some(pos) = STATES.iter().position(|&s| s == status) {
            self.0[pos] += 1;
        }
    }
    fn show(&self, out: &mut impl Write) -> Result<()> {
        for (key, n) in STATES.iter().zip(self.0) {
            write!(out, "{key} {n} ")?;
        }
        Ok(())
    }
}

/// The index records seat names, not slot numbers. Never guess which of
/// several reports belongs to a particular seat.
fn reports(dir: &Path) -> Result<BTreeMap<usize, Vec<usize>>> {
    let mut files: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for path in archive::read_entries(dir)? {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some((item, seat)) = name.strip_suffix(".err").and_then(|s| s.split_once('-'))
            && let (Ok(n), Ok(k)) = (item.parse::<usize>(), seat.parse::<usize>())
            && n > 0
            && k > 0
            && name == format!("{n}-{k}.err")
            && store::source_presence(&path) == store::SourcePresence::Regular
        {
            files.entry(n).or_default().push(k);
        }
    }
    Ok(files)
}

fn detail(dir: &Path, n: usize, state: &str, slots: &[usize]) -> String {
    if state == "skipped" {
        return SKIPPED.to_owned();
    }
    let label = match state {
        "timeout" => "time limit",
        "limit" => "usage limit",
        _ => state,
    };
    let folder = crate::terminal::inert(&dir.to_string_lossy());
    let [k] = slots else {
        return format!("{label} ({folder}/{n}-*.err)");
    };
    let name = format!("{n}-{k}.err");
    let file = crate::terminal::inert(&dir.join(&name).to_string_lossy());
    if state != "timeout"
        && let Ok(store::SourceRead::Ready(bytes)) = store::read_capped_in(dir, &name, 8 << 20)
        && let Ok(text) = std::str::from_utf8(&bytes)
    {
        let why = reason_line(text);
        return format!("{label}: {why} ({file})");
    }
    format!("{label} ({file})")
}

fn status(dir: &Path, out: &mut impl Write) -> Result<u8> {
    store::prove_real_directory(dir)?;
    let manifest = read_manifest(dir)?;
    let mut lines = manifest.lines();
    let copies = lines
        .next()
        .and_then(copies)
        .ok_or_else(|| io::Error::other("invalid manifest"))?;
    let index = read(&dir.join(INDEX))?;
    let mut jobs: BTreeMap<usize, Vec<_>> = BTreeMap::new();
    let mut counts = Counts::default();
    for (n, seat, state) in index.lines().filter_map(row) {
        counts.add(state);
        jobs.entry(n).or_default().push((seat, state));
    }
    counts.show(out)?;
    writeln!(out, "{}", dir.display())?;
    let files = reports(dir)?;
    for (n, item) in (1..).zip(lines) {
        let rows = jobs.get(&n).map_or(&[][..], Vec::as_slice);
        if rows.len() == copies && rows.iter().all(|&(_, state)| state == "ok") {
            continue;
        }
        writeln!(out, "{n} {}", crate::terminal::inert(item))?;
        let needs_report = rows
            .iter()
            .filter(|&&(_, s)| s != "ok" && s != "skipped")
            .count();
        let slots = files
            .get(&n)
            .filter(|_| needs_report == 1)
            .map_or(&[][..], Vec::as_slice);
        for &(seat, state) in rows {
            if state != "ok" {
                let name = crate::terminal::inert(seat);
                writeln!(out, "  {name} {}", detail(dir, n, state, slots))?;
            }
        }
        let left = copies.saturating_sub(rows.len());
        if left > 0 {
            let number = if copies > 1 {
                format!("{left} ")
            } else {
                String::new()
            };
            writeln!(out, "  {number}no result yet")?;
        }
    }
    Ok(0)
}

pub(crate) fn run(args: &[String], out: &mut impl Write, err: &mut impl Write) -> Result<u8> {
    let shape = crate::shape::current();
    let global = doors::declared_config_file(shape)
        .or_else(|| doors::state_root(shape).map(|root| doors::config_file(shape, &root)))
        .ok_or_else(|| io::Error::other(crate::shape::NO_STATE_ROOT))?;
    features::require(&global, features::Feature::Fleet).map_err(io::Error::other)?;
    match args {
        [verb, dir] if verb == "status" => status(Path::new(dir), out),
        [verb, tail @ ..] if verb == "run" => {
            let run = Run::parse(tail, &global)
                .map_err(|why| io::Error::new(io::ErrorKind::InvalidInput, why))?;
            let start = Instant::now();
            let counts = run
                .execute(err)
                .map_err(|why| io::Error::other(format!("{}: {why}", run.dir.display())))?;
            counts.show(out)?;
            writeln!(
                out,
                "{} seconds {}",
                start.elapsed().as_secs(),
                run.dir.display()
            )?;
            let jobs = run.jobs();
            let missing = jobs - counts.0[0];
            if missing > 0 {
                let noun = if jobs == 1 { "job" } else { "jobs" };
                let verb = if missing == 1 { "has" } else { "have" };
                let _ = writeln!(
                    err,
                    "ae fleet: {missing} of {jobs} {noun} {verb} no answer. {REPEAT}"
                );
            }
            Ok(u8::from(missing > 0))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: ae fleet run --items FILE --using SEATS --out DIR or ae fleet status DIR",
        )),
    }
}
