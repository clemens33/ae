//! Private instance cards. Only a higher revision proves progress.
use crate::{
    config, features, inventory, session, store, telegram::bridge::Paths, time::Timestamp,
};
use std::{collections::BTreeMap, fmt::Write as _, num::NonZeroU64, path::PathBuf};
#[cfg(test)]
mod cards_spec;
#[cfg(test)]
pub(crate) mod fake_gh;
mod github;

/// The bridge whose loop runs a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bridge {
    Telegram,
    Teams,
}

/// What became of one line for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    Sent,
    Refused,
    Unknown,
}

#[derive(Debug)]
pub struct Card {
    pub name: String,
    pub rev: u64,
    pub at: i64,
    pub version: String,
    pub awake: String,
    pub decisions: u32,
    pub needs: u32,
    pub text: Notes,
}

fn seconds(s: &str) -> Option<i64> {
    Timestamp::parse(&format!("1970-01-01T{s}:00Z")).map(Timestamp::epoch)
}
fn window(s: &str) -> Option<(i64, i64)> {
    let (a, b) = s.split_once('-')?;
    let pair = (seconds(a)?, seconds(b)?);
    (pair.0 != pair.1).then_some(pair)
}

fn safe(s: &str) -> bool {
    let mut previous = None;
    !s.is_empty()
        && !s.contains('`')
        && !s.chars().any(|c| {
            let before = previous.replace(c);
            c.is_control()
                || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                || (matches!(c, '/' | '~')
                    && before.is_none_or(|p| !p.is_alphanumeric() && !":/.-_)".contains(p)))
        })
        && crate::redact::redact_text(s).1.is_empty()
}

type Notes = Vec<(String, String)>;
type Fields<'a> = BTreeMap<&'a str, &'a str>;
fn fields<'a>(lines: impl Iterator<Item = &'a str>) -> Option<(Fields<'a>, Notes)> {
    let mut rows = BTreeMap::new();
    let mut text = Vec::new();
    for line in lines {
        let (k, v) = line.split_once(": ")?;
        if k == "decision" {
            let (id, t) = v.split_once(' ').unwrap_or((v, ""));
            if !matches!(
                id.as_bytes(),
                [b'D', b'1'..=b'9'] | [b'D', b'1'..=b'9', b'0'..=b'9']
            ) {
                return None;
            }
            text.push((id.to_owned(), t.to_owned()));
        } else if rows.insert(k, v).is_some() {
            return None;
        }
    }
    Some((rows, text))
}

/// Bounded, passive text shared with peers and read from the local cache.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<Card> {
    if bytes.len() > 16_384 {
        return None;
    }
    let raw = std::str::from_utf8(bytes).ok()?;
    let mut lines = unfence(raw).unwrap_or(raw).lines();
    if lines.next()? != "card v1" {
        return None;
    }
    let (rows, text) = fields(lines)?;
    let name = *rows.get("name")?;
    let version = *rows.get("version")?;
    let awake = *rows.get("awake")?;
    window(awake)?;
    let rev = rows.get("rev")?.parse().ok()?;
    let decisions = rows.get("decisions")?.parse().ok()?;
    if !config::is_agent_name(name)
        || rev == 0
        || !version.split('.').all(config::is_agent_name)
        || version.len() > 40
        || text.len() > usize::try_from(decisions).ok()?
    {
        return None;
    }
    Some(Card {
        name: name.into(),
        rev,
        at: Timestamp::parse(rows.get("at")?)?.epoch(),
        version: version.into(),
        awake: awake.into(),
        decisions,
        needs: rows.get("needs")?.parse().ok()?,
        text,
    })
}

fn unfence(raw: &str) -> Option<&str> {
    let body = raw
        .trim_end_matches('\n')
        .strip_prefix("```\n")?
        .strip_suffix("\n```")?;
    (!body.contains("```")).then_some(body)
}

/// Apply the same passive-display checks to a fetched issue and a hand-edited cache.
fn cached(body: &str) -> Option<Card> {
    let mut card = parse(body.as_bytes())?;
    if unfence(body).is_none() {
        card.text.clear();
    }
    card.text.truncate(3);
    for (_, t) in &mut card.text {
        if !safe(t) || t.contains('@') || t.contains("://") {
            t.clear();
        } else {
            *t = t.chars().take(crate::desk::MAX_TEXT).collect();
        }
    }
    Some(card)
}

impl Card {
    fn body(&self, fenced: bool) -> String {
        let plain = self.render();
        if fenced {
            format!("```\n{plain}\n```")
        } else {
            plain
        }
    }

    /// One passive issue body, with unsafe decision text withheld.
    #[must_use]
    pub fn render(&self) -> String {
        let at = Timestamp::from_epoch(self.at);
        let mut s = format!(
            "card v1\nname: {}\nrev: {}\nat: {at}\nversion: {}\nawake: {}\ndecisions: {}\nneeds: {}",
            self.name, self.rev, self.version, self.awake, self.decisions, self.needs
        );
        for (id, t) in &self.text {
            if t.is_empty() {
                let _ = write!(s, "\ndecision: {id}");
            } else if safe(t) {
                let _ = write!(s, "\ndecision: {id} {t}");
            }
        }
        s
    }
}

pub(crate) struct Call {
    program: PathBuf,
    args: Vec<String>,
    body: Vec<u8>,
}
pub(crate) struct Answer {
    code: Option<i32>,
    out: Vec<u8>,
}
fn gh(call: &Call) -> Answer {
    #[cfg(test)]
    if let Some(answer) = fake_gh::answer(call) {
        return answer;
    }
    github::start(call)
}
struct Setup {
    dir: PathBuf,
    name: String,
    repo: String,
    gh: PathBuf,
    awake: String,
    ring: Vec<(String, u64)>,
    text: bool,
}
const SINCE: &str = "GitHub is not reachable since ";
impl Setup {
    fn load(p: &Paths) -> Option<Result<Self, &'static str>> {
        if p.config != p.ae_home.join("config") {
            return None;
        }
        let data = config::read_global_text(&p.config).ok().flatten()?;
        features::on_in(&p.config, &data, features::Feature::Cards)
            .then(|| Self::read(p, &data).ok_or("check [cards]"))
    }
    fn read(p: &Paths, data: &str) -> Option<Self> {
        let file = &p.config;
        let mut fields = BTreeMap::new();
        for row in config::section_entries(file, data, "cards").ok()? {
            if fields.insert(row.key, row.value?).is_some() {
                return None;
            }
        }
        let name = fields.remove("name")?;
        let repo = fields.remove("repo")?;
        let gh = fields.remove("gh").map(PathBuf::from).or_else(|| {
            ["/opt/homebrew/bin/gh", "/usr/bin/gh"]
                .into_iter()
                .map(PathBuf::from)
                .find(|p| store::source_presence(p) != store::SourcePresence::Absent)
        })?;
        let awake = fields.remove("awake")?;
        window(&awake)?;
        let mut ring = Vec::new();
        for entry in fields.remove("instances")?.split(',') {
            let (n, i) = entry.trim().split_once(':')?;
            let number = i.parse::<u64>().ok()?;
            if !config::is_agent_name(n)
                || number == 0
                || ring.iter().any(|(s, j)| s == n || *j == number)
            {
                return None;
            }
            ring.push((n.to_owned(), number));
        }
        let text = match fields.remove("text").as_deref() {
            None | Some("off") => false,
            Some("on") => true,
            _ => return None,
        };
        if !fields.is_empty()
            || ring.len() > 12
            || !gh.is_absolute()
            || !p.ae_home.is_absolute()
            || repo.split('/').count() != 2
            || !repo
                .split('/')
                .all(|s| s.split('.').all(config::is_agent_name))
            || !ring.iter().any(|(n, _)| n == &name)
        {
            return None;
        }
        Some(Self {
            name,
            repo,
            gh,
            awake,
            ring,
            text,
            dir: p.ae_home.join("cards"),
        })
    }

    fn known(&self, note: &str) -> bool {
        matches!(
            note,
            "" | "check the private repository"
                | "no access with the active gh login"
                | "unsafe card"
                | "cannot save cards/state"
                | "revision exhausted"
        ) || self.ring.iter().any(|(name, n)| {
            note == format!("another machine uses the name {name}")
                || note == format!("issue {n} holds another text")
                || note == format!("cannot read the card from {name}")
        }) || note
            .strip_prefix(SINCE)
            .and_then(|t| t.strip_suffix('Z'))
            .and_then(seconds)
            .is_some()
    }

    fn number(&self, name: &str) -> Option<u64> {
        self.ring.iter().find(|(n, _)| n == name).map(|p| p.1)
    }

    fn snapshot(&self, p: &Paths, rev: u64, at: i64) -> Card {
        let mut card = Card {
            name: self.name.clone(),
            rev,
            at,
            version: crate::shape::VERSION.into(),
            awake: self.awake.clone(),
            decisions: 0,
            needs: 0,
            text: Vec::new(),
        };
        let mut boards = Vec::new();
        for row in inventory::durable_records(&p.roots()).records {
            let Some(meta) = row.snapshot.meta else {
                continue;
            };
            if meta.role_in(&p.ae_home) == crate::meta::MetaAgentRole::Role {
                boards.push(row.path);
            }
            if let Some(main) = meta.roster().iter().find(|r| r.slot == "main")
                && let Some(log) = row.snapshot.events
                && session::latest_declaration_in(&log.events, &row.name, "main", &main.name)
                    .and_then(|e| e.declared_state())
                    == Some("waiting-user")
            {
                card.needs += 1;
            }
        }
        if let [dir] = boards.as_slice()
            && let Ok(Some(board)) = crate::deskstore::read(dir)
        {
            for item in board
                .items
                .into_iter()
                .filter(|i| i.id.section == crate::desk::Section::Decide)
            {
                card.decisions += 1;
                if self.text {
                    card.text.push((item.id.to_string(), item.text));
                }
            }
        }
        card
    }
}
#[derive(Default)]
struct State {
    rev: u64,
    last: i64,
    note: String,
    seen: BTreeMap<String, (i64, Card)>,
}
impl State {
    fn save(&self, c: &Setup) -> Option<()> {
        let (rev, last, note) = (self.rev, self.last, &self.note);
        let (repo, name, issue) = (&c.repo, &c.name, c.number(&c.name)?);
        let mut s =
            format!("repo: {repo}\nname: {name}:{issue}\nrev: {rev}\nlast: {last}\nnote: {note}");
        for (when, card) in self.seen.values() {
            let issue = c.number(&card.name)?;
            let _ = write!(
                s,
                "\n\nseen: {when} {issue}\n{}",
                card.body(!card.text.is_empty())
            );
        }
        store::publish_private_in(&c.dir, "state", s.as_bytes()).ok()
    }
    fn load(c: &Setup) -> Option<Self> {
        match store::read_capped_in(&c.dir, "state", 262_144).ok()? {
            store::SourceRead::Absent => Some(Self::default()),
            store::SourceRead::Ready(bytes) => read_state(&bytes, Some(c)),
            _ => None,
        }
    }
}

fn read_state(raw: &[u8], setup: Option<&Setup>) -> Option<State> {
    if raw.len() > 262_144 {
        return None;
    }
    let mut groups = std::str::from_utf8(raw).ok()?.split("\n\n");
    let (keys, _) = fields(groups.next()?.lines())?;
    let mut s = State {
        rev: keys.get("rev")?.parse().ok()?,
        last: keys.get("last")?.parse().ok()?,
        note: keys.get("note")?.to_string(),
        ..State::default()
    };
    let repo = *keys.get("repo")?;
    let (name, number) = keys.get("name")?.split_once(':')?;
    if let Some(c) = setup
        && (repo != c.repo || name != c.name || c.number(name)? != number.parse::<u64>().ok()?)
    {
        return Some(State::default());
    }
    for group in groups {
        let (seen, body) = group.split_once('\n')?;
        let card = cached(body)?;
        let (age, id) = seen.strip_prefix("seen: ")?.split_once(' ')?;
        let issue = id.parse().ok()?;
        if setup.is_some_and(|c| c.number(&card.name) != Some(issue)) {
            continue;
        }
        let at = age.parse().ok()?;
        if s.seen.insert(card.name.clone(), (at, card)).is_some() {
            return None;
        }
    }
    if setup.is_some_and(|c| !c.known(&s.note)) {
        if let Some(peer) = s.note.strip_prefix("cannot read the card from ") {
            config::is_agent_name(peer).then_some(())?;
        } else {
            let n: NonZeroU64 = s.note.split(' ').nth(1)?.parse().ok()?;
            (s.note == format!("issue {n} holds another text")).then_some(())?;
        }
        s.note.clear();
    }
    Some(s)
}

/// The state reader shared with the hostile-input fuzz target.
#[must_use]
pub fn valid_state(raw: &[u8]) -> bool {
    read_state(raw, None).is_some()
}

impl State {
    fn observe(&mut self, card: Card, now: i64) {
        if self
            .seen
            .get(&card.name)
            .is_none_or(|(_, old)| card.rev > old.rev)
        {
            self.seen.insert(card.name.clone(), (now, card));
        }
    }

    fn exchange(&mut self, c: &Setup, p: &Paths, now: i64) -> Result<(), String> {
        c.private()?;
        let mut bad = None;
        for (name, n) in &c.ring {
            let body = c.issue(*n, None)?;
            let read = cached(&body).filter(|v| &v.name == name);
            if name == &c.name {
                if read.as_ref().is_some_and(|v| v.rev > self.rev) {
                    return Err(format!("another machine uses the name {name}"));
                }
                if read.is_none() && (!body.trim().is_empty() || self.seen.contains_key(name)) {
                    return Err(format!("issue {n} holds another text"));
                }
            }
            if let Some(card) = read {
                self.observe(card, now);
            } else if name != &c.name && !body.trim().is_empty() {
                bad = Some(format!("cannot read the card from {name}"));
            }
        }
        let rev = if self.rev == 0 {
            now.max(1).unsigned_abs()
        } else {
            self.rev.checked_add(1).ok_or("revision exhausted")?
        };
        let card = c.snapshot(p, rev, now);
        let wire = card.body(c.text);
        if parse(wire.as_bytes()).is_none() || !crate::redact::redact_text(&wire).1.is_empty() {
            return Err("unsafe card".into());
        }
        self.rev = rev;
        self.save(c).ok_or("cannot save cards/state")?;
        c.issue(c.number(&c.name).ok_or("no own issue")?, Some(&wire))?;
        self.observe(card, now);
        bad.map_or(Ok(()), Err)
    }
}

pub(crate) fn pass(p: &Paths, _from: Bridge, now: i64, _tell: &mut dyn FnMut(&str) -> Told) {
    use std::{os::unix::fs::DirBuilderExt as _, time::Duration};
    let Some(Ok(c)) = Setup::load(p) else {
        return;
    };
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&c.dir);
    if store::prove_real_directory(&c.dir).is_err() {
        return;
    }
    let Ok(_lock) = store::lock(&c.dir.join("lock"), Duration::ZERO) else {
        return;
    };
    // A killed writer can leave its private PATCH body. Unlink only this leaf.
    let _ = std::fs::remove_file(c.dir.join("input"));
    let Some(mut state) = State::load(&c) else {
        return;
    };
    if state.last != 0 && (0..300).contains(&now.saturating_sub(state.last)) {
        return;
    }
    state.last = now;
    if state.save(&c).is_some() {
        state.note = match state.exchange(&c, p, now) {
            Err(why) if why == github::UNREACHABLE => {
                if state.note.starts_with(SINCE) {
                    state.note
                } else {
                    let minute = now.rem_euclid(86_400) / 60;
                    format!("{SINCE}{:02}:{:02}Z", minute / 60, minute % 60)
                }
            }
            result => result.err().unwrap_or_default(),
        };
        let _ = state.save(&c);
    }
}

pub(crate) fn board_lines(p: &Paths, now: i64) -> Vec<String> {
    let Some(Ok(c)) = Setup::load(p) else {
        return Vec::new();
    };
    let Some(s) = State::load(&c) else {
        return vec![DAMAGE.into()];
    };
    let mut lines: Vec<_> = s.note.lines().map(str::to_owned).collect();
    for (name, _) in c.ring {
        lines.push(match s.seen.get(&name) {
            None if s.note.ends_with(&format!("from {name}")) => continue,
            None => format!("no card from {name} yet"),
            Some((seen, card)) => {
                let age = now.saturating_sub(*seen).max(0) / 60;
                let plural = if card.decisions == 1 { "" } else { "s" };
                let mut row = format!(
                    "{name} · {age} min · {} decision{plural} · {} need you",
                    card.decisions, card.needs
                );
                if name != c.name {
                    for (id, text) in &card.text {
                        let _ = write!(row, "\n  {id}");
                        if !text.is_empty() {
                            let _ = write!(row, " {text}");
                        }
                    }
                }
                row
            }
        });
    }
    lines
}

const DAMAGE: &str = "the file cards/state is damaged; cards stop until you move it away";
pub(crate) fn doctor_line(p: &Paths, now: i64) -> Option<String> {
    let c = match Setup::load(p)? {
        Ok(c) => c,
        Err(why) => return Some(why.into()),
    };
    Some(match State::load(&c) {
        None => DAMAGE.into(),
        Some(s) => {
            let note = if s.note.is_empty() {
                String::new()
            } else {
                format!("{}. ", s.note)
            };
            let Some((seen, _)) = s.seen.get(&c.name) else {
                return Some(format!("{note}no confirmed own card yet"));
            };
            let age = now.saturating_sub(*seen).max(0);
            if age > 900 {
                let minute = seen.rem_euclid(86_400) / 60;
                format!(
                    "{note}no new own card since {:02}:{:02}Z ({} min ago)",
                    minute / 60,
                    minute % 60,
                    age / 60
                )
            } else {
                format!("{note}own card confirmed {} min ago", age / 60)
            }
        }
    })
}

/// Keep relay deadlines independent of the network. The file lock elects across relays.
#[derive(Default)]
pub(crate) struct Pump {
    due: i64,
    task: Option<std::thread::JoinHandle<()>>,
}
impl Pump {
    pub(crate) fn tick(&mut self, p: &Paths) {
        let now = Timestamp::now().epoch();
        if (1..=300).contains(&self.due.saturating_sub(now))
            || self.task.as_ref().is_some_and(|j| !j.is_finished())
        {
            return;
        }
        self.due = now.saturating_add(300);
        if !crate::doors::no_autostart() && matches!(Setup::load(p), Some(Ok(_))) {
            let paths = p.clone();
            self.task = std::thread::Builder::new()
                .spawn(move || pass(&paths, Bridge::Telegram, now, &mut |_| Told::Refused))
                .ok();
        }
    }
}
