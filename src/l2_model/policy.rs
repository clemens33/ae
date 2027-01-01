//! What ae can prove about the instructions a running seat holds, and since
//! when it cannot: the grammars of `policy.<slot>` (the proof) and
//! `policy_due.<slot>` (the debt), the proof's transitions and the verdict.
//! Pure: the callers own every read, write and lock.
//!
//! The proof says which render a FRESH conversation was handed and which other
//! renders it may have seen since. It is bound to one tool process and one
//! conversation, and every reader compares that binding with what it observes
//! now, so a crash between two writes never reads as proof. The debt proves
//! nothing: it only remembers when the watchdog first saw a seat unproved.

pub(crate) mod files;

/// The first word of the proof file's name.
pub const PROOF_PREFIX: &str = "policy.";
/// The first word of the debt file's name.
pub const DUE_PREFIX: &str = "policy_due.";
/// The most bytes either file may hold.
pub const MAX_BYTES: usize = 8 * 1024;
/// The lock file of a seat's instructions turns, around its slot.
pub const TURN_LOCK_PREFIX: &str = "instructions-turn.";
pub const TURN_LOCK_SUFFIX: &str = ".lock";
/// The file that names the watchdog which takes those locks.
pub const TURN_STAMP: &str = "turn_lock.watchdog";
/// The most other renders a proof names before it says only `overflow`.
const MAX_EXPOSED: usize = 16;
/// The conversation of a launch whose id is not captured yet.
pub const PENDING: &str = "pending";
const NONE: &str = "none";
const KEPT: &str = "kept";
const RESUME: &str = "resume";
const OVERFLOW: &str = "overflow";
const VERSION: &str = "1";

/// A file whose bytes are not exactly one document of its grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damaged;

/// The process and conversation a proof speaks of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub session_id: String,
    pub seat: String,
    pub tool: String,
    pub store: String,
    pub launch_id: String,
    /// `<slot>:<launch>:<pid>:<identity>`.
    pub start: String,
    /// The conversation id, or [`PENDING`].
    pub conversation: String,
}

/// Who answers for one exposure.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Holder {
    /// Nobody may take it back.
    Kept,
    /// The resume that added it by handing it on its argv, and may take it back
    /// when its exec returns.
    Resume,
    /// The one update attempt that added it and may take it back while it can
    /// prove that nothing was pasted.
    Attempt(String),
}

/// The other renders the conversation may have seen.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Exposed {
    Named(Vec<(String, Holder)>),
    /// More than [`MAX_EXPOSED`]: never empty again.
    Overflow,
}

/// One proof file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proof {
    pub binding: Binding,
    /// The render a fresh start handed the conversation; `None` proves nothing.
    origin: Option<String>,
    /// The spend policy at that start: what a worker's is compared with. It is
    /// never text the worker was handed.
    spend: Option<String>,
    exposed: Exposed,
    /// The argv text used for compaction and for a confirmed live prompt.
    handed: Handed,
}

/// Why a proven compaction did not make a seat current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotRefreshed {
    /// The proof speaks of another process or conversation, or it changed.
    Drift,
    /// Another render may have reached the conversation since the resume.
    Exposed,
    /// The configuration changed after the process got its texts.
    ConfigChanged,
}

/// The texts one start put on its argv, from one config snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Handed {
    pub render: Option<String>,
    pub spend: Option<String>,
}

impl Proof {
    /// The proof a fresh conversation starts with: the texts `handed` are all
    /// it has seen.
    #[must_use]
    pub fn fresh(binding: Binding, handed: Handed) -> Self {
        Self {
            binding,
            origin: handed.render.clone(),
            spend: handed.spend.clone(),
            exposed: Exposed::Named(Vec::new()),
            handed,
        }
    }

    /// The record of an exact resume that found no proof: it names the start
    /// and what it handed, and proves nothing.
    #[must_use]
    pub fn unproved(binding: Binding, handed: Handed) -> Self {
        let mut proof = Self {
            binding,
            origin: None,
            spend: None,
            exposed: Exposed::Named(Vec::new()),
            handed: Handed::default(),
        };
        proof.hand(handed, Holder::Kept);
        proof
    }

    /// Read one proof file.
    ///
    /// # Errors
    ///
    /// [`Damaged`] for anything but one whole document of the grammar.
    pub fn parse(bytes: &[u8]) -> Result<Self, Damaged> {
        const KEYS: [&str; 13] = [
            "version",
            "session_id",
            "seat",
            "tool",
            "store",
            "launch_id",
            "start",
            "conversation",
            "origin",
            "spend",
            "exposed",
            "handed",
            "handed_spend",
        ];
        let [
            version,
            session_id,
            seat,
            tool,
            store,
            launch_id,
            start,
            conversation,
            origin,
            spend,
            exposed,
            handed,
            handed_spend,
        ] = fields(bytes, KEYS)?;
        let named = [session_id, seat, tool, launch_id, start, conversation];
        if version != VERSION
            || named.iter().any(|value| value.is_empty())
            || !is_start(start, launch_id)
        {
            return Err(Damaged);
        }
        Ok(Self {
            binding: Binding {
                session_id: session_id.to_owned(),
                seat: seat.to_owned(),
                tool: tool.to_owned(),
                store: store.to_owned(),
                launch_id: launch_id.to_owned(),
                start: start.to_owned(),
                conversation: conversation.to_owned(),
            },
            origin: digest_or_none(origin)?,
            spend: digest_or_none(spend)?,
            exposed: Exposed::parse(exposed)?,
            handed: Handed {
                render: digest_or_none(handed)?,
                spend: digest_or_none(handed_spend)?,
            },
        })
    }

    /// The file's bytes, or `None` when a value cannot be written in the
    /// grammar: the caller then has no proof to publish.
    #[must_use]
    pub fn render(&self) -> Option<String> {
        let bound = &self.binding;
        let text = format!(
            "version={VERSION}\nsession_id={}\nseat={}\ntool={}\nstore={}\nlaunch_id={}\n\
             start={}\nconversation={}\norigin={}\nspend={}\nexposed={}\n\
             handed={}\nhanded_spend={}\n",
            bound.session_id,
            bound.seat,
            bound.tool,
            bound.store,
            bound.launch_id,
            bound.start,
            bound.conversation,
            self.origin.as_deref().unwrap_or(NONE),
            self.spend.as_deref().unwrap_or(NONE),
            self.exposed.render(),
            self.handed.render.as_deref().unwrap_or(NONE),
            self.handed.spend.as_deref().unwrap_or(NONE),
        );
        // A line break in a store path or a name would forge a key.
        (Self::parse(text.as_bytes()).as_ref() == Ok(self)).then_some(text)
    }

    /// Whether an exact resume bound as `now` goes on with the very
    /// conversation this proof speaks of: the session, the tool, a recorded
    /// store and a captured id are the same. The seat's name and its launch may
    /// differ, because neither changes what the conversation has seen.
    #[must_use]
    pub fn continues(&self, now: &Binding) -> bool {
        let held = &self.binding;
        held.session_id == now.session_id
            && held.tool == now.tool
            && !now.store.is_empty()
            && held.store == now.store
            && now.conversation != PENDING
            && held.conversation == now.conversation
    }

    /// Whether launch `launch_id` goes on with conversation `id`, which opened
    /// with `render` and was never given another text: a prompt that a client
    /// recorded for it is then `render`.
    #[must_use]
    pub fn only(&self, launch_id: &str, id: &str, render: &str) -> bool {
        self.binding.launch_id == launch_id
            && self.binding.conversation == id
            && self.origin.as_deref() == Some(render)
            && self.exposed.is_empty()
    }

    /// The proof after an exact resume bound as `now`, which put `handed` on
    /// its argv. The caller has shown that it [`Self::continues`] and that the
    /// conversation exists. The second value says whether its render was added,
    /// so a failed exec takes back only that.
    #[must_use]
    pub fn resumed(mut self, now: Binding, handed: Handed) -> (Self, bool) {
        self.binding = now;
        let added = self.hand(handed, Holder::Resume);
        (self, added)
    }

    /// Record `handed` as this start's texts and expose its render for `holder`.
    fn hand(&mut self, handed: Handed, holder: Holder) -> bool {
        let added = handed
            .render
            .as_deref()
            .is_some_and(|render| self.share(render, holder));
        self.handed = handed;
        added
    }

    /// Take back what [`Self::resumed`] changed in `before` for a start whose
    /// exec returned: the binding, its texts and, when `added`, its exposure.
    /// Whatever was recorded in between stays, and so does an entry this start
    /// took over from an attempt, because that attempt may have pasted since.
    pub fn unresume(&mut self, before: &Self, added: bool) {
        if added && let Some(render) = self.handed.render.take() {
            self.drop_entry(&render, &Holder::Resume);
        }
        self.binding.clone_from(&before.binding);
        self.handed.clone_from(&before.handed);
    }

    /// Name `render` before update attempt `attempt`, whose claim is granted,
    /// takes its turn. The attempt owns the entry only when it was not there. An
    /// entry of another attempt, whose claim is gone, serves two from now on, so
    /// no refusal of either may take it back.
    pub fn attempt(&mut self, render: &str, attempt: &str) {
        self.share(render, Holder::Attempt(attempt.to_owned()));
    }

    /// Take the entry of `attempt` back after a refusal that provably came
    /// before any paste. An entry of any other holder stays.
    pub fn refused(&mut self, render: &str, attempt: &str) {
        self.drop_entry(render, &Holder::Attempt(attempt.to_owned()));
    }

    /// Record that `render` may have reached this conversation, for good.
    /// Returns whether it was named by nobody before.
    pub fn possibly_pasted(&mut self, render: &str) -> bool {
        self.share(render, Holder::Kept)
    }

    /// The origin alone covers a paste only while it matches the argv prompt.
    /// Otherwise the proof must keep a permanent entry for that text.
    #[must_use]
    pub fn keeps(&self, render: &str) -> bool {
        (self.origin.as_deref() == Some(render) && self.handed.render == self.origin)
            || match &self.exposed {
                Exposed::Overflow => true,
                Exposed::Named(list) => list
                    .iter()
                    .any(|(digest, holder)| digest == render && *holder == Holder::Kept),
            }
    }

    /// Name `render` for `own`. An entry that somebody else holds serves two
    /// from now on, so nobody may take it back. Returns whether it is new.
    fn share(&mut self, render: &str, own: Holder) -> bool {
        if let Exposed::Named(list) = &mut self.exposed
            && let Some((_, holder)) = list.iter_mut().find(|(digest, _)| digest == render)
        {
            if *holder != own {
                *holder = Holder::Kept;
            }
            return false;
        }
        self.expose(render, own)
    }

    /// Bind conversation `id`, which a capture for process `start` found.
    /// Returns whether anything changed: a capture for another process changes
    /// nothing. An id in the place of a known other one is another
    /// conversation, so the origin goes.
    pub fn captured(&mut self, start: &str, id: &str) -> bool {
        if self.binding.start != start || self.binding.conversation == id {
            return false;
        }
        if self.binding.conversation != PENDING {
            self.origin = None;
        }
        id.clone_into(&mut self.binding.conversation);
        true
    }

    /// Whether so many renders were named that none of them is known any more.
    #[must_use]
    pub const fn overflowed(&self) -> bool {
        matches!(self.exposed, Exposed::Overflow)
    }

    /// The texts the bound process has on its argv.
    #[must_use]
    pub const fn handed(&self) -> &Handed {
        &self.handed
    }

    /// Judge only the running process by its confirmed argv prompt. Keep the
    /// proof on disk intact: a later resume can restore the first prompt.
    pub(crate) fn live_prompt(&mut self, render: &str) {
        if self.origin.is_some()
            && self.handed.render.as_deref() == Some(render)
            && let Exposed::Named(entries) = &mut self.exposed
            && entries.iter().all(|(_, holder)| *holder == Holder::Resume)
        {
            self.origin.clone_from(&self.handed.render);
            entries.clear();
        }
    }

    /// This proof after a proven compaction of the process that `baseline`, the
    /// proof right after its resume, speaks of. What the conversation has seen
    /// then came from the argv of that process, whose render must still be
    /// `render`, the one of now. Every render named before the compaction is
    /// superseded, so nothing may have been named since `baseline`.
    ///
    /// # Errors
    ///
    /// Why the compaction does not make the seat current.
    pub fn refreshed(&self, baseline: &Self, render: &str) -> Result<Self, NotRefreshed> {
        if self.binding != baseline.binding {
            return Err(NotRefreshed::Drift);
        }
        if self.overflowed() || self.exposed != baseline.exposed {
            return Err(NotRefreshed::Exposed);
        }
        if self != baseline {
            return Err(NotRefreshed::Drift);
        }
        if self.handed.render.as_deref() != Some(render) {
            return Err(NotRefreshed::ConfigChanged);
        }
        Ok(Self::fresh(self.binding.clone(), self.handed.clone()))
    }

    /// A turn that restores the origin after a different resume prompt must
    /// survive the next resume. Returns whether the record changed.
    fn expose(&mut self, render: &str, holder: Holder) -> bool {
        if self.origin.as_deref() == Some(render)
            && (holder == Holder::Resume || self.handed.render == self.origin)
        {
            return false;
        }
        let Exposed::Named(list) = &mut self.exposed else {
            return false;
        };
        if list.iter().any(|(digest, _)| digest == render) {
            return false;
        }
        if list.len() == MAX_EXPOSED {
            self.exposed = Exposed::Overflow;
        } else {
            list.push((render.to_owned(), holder));
        }
        true
    }

    fn drop_entry(&mut self, render: &str, holder: &Holder) {
        if let Exposed::Named(list) = &mut self.exposed {
            list.retain(|(digest, held)| digest != render || held != holder);
        }
    }
}

impl Exposed {
    fn parse(value: &str) -> Result<Self, Damaged> {
        if value == OVERFLOW {
            return Ok(Self::Overflow);
        }
        let mut list: Vec<(String, Holder)> = Vec::new();
        for element in value.split(',').filter(|_| !value.is_empty()) {
            let (digest, holder) = element.split_once(':').ok_or(Damaged)?;
            let token = !holder.is_empty()
                && holder.len() <= 64
                && holder
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.');
            if !is_digest(digest) || !token || list.iter().any(|(held, _)| held == digest) {
                return Err(Damaged);
            }
            let holder = match holder {
                KEPT => Holder::Kept,
                RESUME => Holder::Resume,
                attempt => Holder::Attempt(attempt.to_owned()),
            };
            list.push((digest.to_owned(), holder));
        }
        if list.len() > MAX_EXPOSED {
            return Err(Damaged);
        }
        Ok(Self::Named(list))
    }

    fn render(&self) -> String {
        match self {
            Self::Overflow => OVERFLOW.to_owned(),
            Self::Named(list) => list
                .iter()
                .map(|(digest, holder)| match holder {
                    Holder::Kept => format!("{digest}:{KEPT}"),
                    Holder::Resume => format!("{digest}:{RESUME}"),
                    Holder::Attempt(attempt) => format!("{digest}:{attempt}"),
                })
                .collect::<Vec<_>>()
                .join(","),
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Named(list) if list.is_empty())
    }
}

impl Binding {
    /// The pid the start names, or `None` when it is no start of this launch.
    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        let (_, process) = self.start.split_once(&format!(":{}:", self.launch_id))?;
        process.split_once(':')?.0.parse().ok()
    }
}

/// What a reader found where the proof file belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found<'a> {
    Absent,
    /// Unreadable, not a file, or outside the grammar.
    Damaged,
    Proof(&'a Proof),
}

/// How ae can judge the seat's tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Channel {
    /// Claude Code and Codex: what an exact resume does is measured.
    Measured,
    /// The tool's word: ae hands it context, but what it keeps is not measured.
    Unmeasured(String),
    /// ae has no way to hand it context.
    None,
}

impl Channel {
    /// How ae can judge a seat that runs `tool`.
    #[must_use]
    pub fn of(tool: crate::tool::ToolKind) -> Self {
        use crate::tool::ContextChannel;
        if tool.proves_instructions() {
            Self::Measured
        } else if matches!(tool.adapter().launch.context, ContextChannel::None) {
            Self::None
        } else {
            Self::Unmeasured(tool.as_str().to_owned())
        }
    }
}

/// What the caller observes of the seat now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Now {
    /// The binding the meta and the live process give, `None` when the meta
    /// records no single launch.
    pub binding: Option<Binding>,
    /// Whether the bound process is running as the start it is recorded as;
    /// `None` when the process table could not be read.
    pub live: Option<bool>,
    pub channel: Channel,
    /// The render this core gives the seat now, or why there is none.
    pub render: Result<String, String>,
    /// The digest of the winning spend policy, `None` without one.
    pub spend: Option<String>,
    /// Whether the seat's context carries only a pointer to that policy.
    pub worker: bool,
}

/// What ae can say about the instructions a seat holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    NoLaunch,
    ProcessUnreadable,
    ProofDamaged,
    OtherStart,
    NoRender(String),
    NoChannel,
    Unmeasured(String),
    NotProved,
    PendingConversation,
    Stale,
    /// Only a worker's: its spend policy is not the one its start compared.
    SpendChanged,
    Current,
}

/// Judge one seat. The first matching row decides, and only the last one is
/// current.
#[must_use]
pub fn verdict(found: Found<'_>, now: &Now) -> Verdict {
    let Some(binding) = &now.binding else {
        return Verdict::NoLaunch;
    };
    if now.live.is_none() {
        return Verdict::ProcessUnreadable;
    }
    let render = match &now.render {
        Ok(render) => render,
        Err(why) => return Verdict::NoRender(why.clone()),
    };
    match found {
        Found::Damaged => return Verdict::ProofDamaged,
        Found::Proof(proof) if now.live != Some(true) || !same(&proof.binding, binding) => {
            return Verdict::OtherStart;
        }
        Found::Absent | Found::Proof(_) => {}
    }
    match &now.channel {
        Channel::None => return Verdict::NoChannel,
        Channel::Unmeasured(tool) => return Verdict::Unmeasured(tool.clone()),
        Channel::Measured => {}
    }
    let Found::Proof(proof) = found else {
        return Verdict::NotProved;
    };
    let Some(origin) = &proof.origin else {
        return Verdict::NotProved;
    };
    if proof.binding.conversation == PENDING {
        return Verdict::PendingConversation;
    }
    if origin != render || !proof.exposed.is_empty() {
        return Verdict::Stale;
    }
    if now.worker && proof.spend != now.spend {
        return Verdict::SpendChanged;
    }
    Verdict::Current
}

/// Whether a proof bound as `bound` speaks of the seat observed as `now`.
fn same(bound: &Binding, now: &Binding) -> bool {
    bound == now
}

/// The one word of a debt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    Unknown,
    Unmeasured,
    Unproved,
    Stale,
    Spend,
}

impl Class {
    const ALL: [Self; 5] = [
        Self::Unknown,
        Self::Unmeasured,
        Self::Unproved,
        Self::Stale,
        Self::Spend,
    ];

    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Unmeasured => "unmeasured",
            Self::Unproved => "unproved",
            Self::Stale => "stale",
            Self::Spend => "spend",
        }
    }
}

impl Verdict {
    /// The words after `instructions` in `ae list` and `ae brief`; `None` for
    /// a current seat.
    #[must_use]
    pub fn shown(&self) -> Option<String> {
        Some(match self {
            Self::NoLaunch => "unknown (no launch recorded)".to_owned(),
            Self::ProcessUnreadable => "unknown (process not readable)".to_owned(),
            Self::ProofDamaged => "unknown (proof file damaged)".to_owned(),
            Self::OtherStart => "unknown (proof of another start)".to_owned(),
            Self::NoRender(why) => format!("unknown (cannot render: {why})"),
            Self::NoChannel => "unknown (no context channel)".to_owned(),
            Self::Unmeasured(tool) => format!("unknown (not measured on {tool})"),
            Self::NotProved => "not proved".to_owned(),
            Self::PendingConversation => "unknown (conversation id not captured yet)".to_owned(),
            Self::Stale => "stale".to_owned(),
            Self::SpendChanged => {
                "spend policy changed since start, pointer not verified".to_owned()
            }
            Self::Current => return None,
        })
    }

    /// The debt this verdict opens or keeps; `None` ends it.
    #[must_use]
    pub const fn class(&self) -> Option<Class> {
        Some(match self {
            Self::Current => return None,
            Self::NoChannel | Self::Unmeasured(_) => Class::Unmeasured,
            Self::NotProved => Class::Unproved,
            Self::Stale => Class::Stale,
            Self::SpendChanged => Class::Spend,
            Self::NoLaunch
            | Self::ProcessUnreadable
            | Self::ProofDamaged
            | Self::OtherStart
            | Self::NoRender(_)
            | Self::PendingConversation => Class::Unknown,
        })
    }
}

/// How long ae has seen a seat unproved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Age {
    /// Seconds since the first sight.
    Seen(i64),
    /// The watchdog has not recorded this debt yet.
    NotRecorded,
    /// No watchdog runs for the session, so nobody records one.
    NoWatchdog,
}

impl Age {
    #[must_use]
    pub fn shown(self) -> String {
        match self {
            Self::Seen(secs) => format!("for {}", crate::time::age(Some(secs))),
            Self::NotRecorded => "age not recorded yet".to_owned(),
            Self::NoWatchdog => "age unknown (no watchdog)".to_owned(),
        }
    }

    /// Whether the debt is old enough to be told ([`TELL_AFTER_SECS`]).
    #[must_use]
    pub const fn is_told(self) -> bool {
        matches!(self, Self::Seen(secs) if secs >= TELL_AFTER_SECS)
    }
}

/// The age from which a session's debts are told to its lead and to the
/// orchestrator.
pub const TELL_AFTER_SECS: i64 = 30 * 60;

/// One debt file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub session_id: String,
    pub seat: String,
    /// Unix seconds of the first sight.
    pub since: i64,
    pub class: Class,
}

impl Due {
    /// Read one debt file at `now`.
    ///
    /// # Errors
    ///
    /// [`Damaged`] outside the grammar or for a first sight after `now`.
    pub fn parse(bytes: &[u8], now: i64) -> Result<Self, Damaged> {
        let [version, session_id, seat, since, class] =
            fields(bytes, ["version", "session_id", "seat", "since", "class"])?;
        let digits = !since.is_empty() && since.bytes().all(|byte| byte.is_ascii_digit());
        let since: i64 = since.parse().map_err(|_| Damaged)?;
        let class = Class::ALL
            .into_iter()
            .find(|known| known.word() == class)
            .ok_or(Damaged)?;
        if version != VERSION || !digits || since > now || session_id.is_empty() || seat.is_empty()
        {
            return Err(Damaged);
        }
        Ok(Self {
            session_id: session_id.to_owned(),
            seat: seat.to_owned(),
            since,
            class,
        })
    }

    #[must_use]
    pub fn render(&self) -> String {
        format!(
            "version={VERSION}\nsession_id={}\nseat={}\nsince={}\nclass={}\n",
            self.session_id,
            self.seat,
            self.since,
            self.class.word()
        )
    }

    /// The debt after a cycle saw the seat in `class` at `now`. The first
    /// sight stays while the session and the seat are the same; another seat,
    /// or a damaged or absent file (`None`), starts at `now`.
    #[must_use]
    pub fn seen(held: Option<Self>, session_id: &str, seat: &str, class: Class, now: i64) -> Self {
        let since = held
            .filter(|held| held.session_id == session_id && held.seat == seat)
            .map_or(now, |held| held.since);
        Self {
            session_id: session_id.to_owned(),
            seat: seat.to_owned(),
            since,
            class,
        }
    }
}

/// The value of each of `keys` in one `key=value` document: every key exactly
/// once, in any order, and nothing else.
fn fields<'a, const N: usize>(bytes: &'a [u8], keys: [&str; N]) -> Result<[&'a str; N], Damaged> {
    if bytes.len() > MAX_BYTES {
        return Err(Damaged);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Damaged)?;
    let body = text.strip_suffix('\n').ok_or(Damaged)?;
    let mut found: [Option<&'a str>; N] = [None; N];
    for line in body.split('\n') {
        let (key, value) = line.split_once('=').ok_or(Damaged)?;
        let index = keys.iter().position(|known| *known == key).ok_or(Damaged)?;
        let slot = found.get_mut(index).ok_or(Damaged)?;
        if slot.replace(value).is_some() || value.chars().any(char::is_control) {
            return Err(Damaged);
        }
    }
    let mut values = [""; N];
    for (value, found) in values.iter_mut().zip(found) {
        *value = found.ok_or(Damaged)?;
    }
    Ok(values)
}

/// Whether `start` is `<slot>:<launch>:<pid>:<identity>` of launch `launch`.
fn is_start(start: &str, launch: &str) -> bool {
    let Some((slot, process)) = start.split_once(&format!(":{launch}:")) else {
        return false;
    };
    let Some((pid, identity)) = process.split_once(':') else {
        return false;
    };
    crate::archive::valid_slot(slot)
        && !pid.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && pid.parse::<u32>().is_ok_and(|pid| pid > 0)
        && crate::procs::start_identity(identity).as_deref() == Some(identity)
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn digest_or_none(value: &str) -> Result<Option<String>, Damaged> {
    match value {
        NONE => Ok(None),
        digest if is_digest(digest) => Ok(Some(digest.to_owned())),
        _ => Err(Damaged),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S1: &str = "main:tok:11:MonDec2210";
    const S2: &str = "main:tok:22:MonDec2211";

    fn digest(letter: char) -> String {
        letter.to_string().repeat(64)
    }

    fn binding(start: &str, conversation: &str) -> Binding {
        Binding {
            session_id: "sid".to_owned(),
            seat: "lead".to_owned(),
            tool: "codex".to_owned(),
            store: "/home/x/.codex".to_owned(),
            launch_id: "tok".to_owned(),
            start: start.to_owned(),
            conversation: conversation.to_owned(),
        }
    }

    fn handed(render: char) -> Handed {
        Handed {
            render: Some(digest(render)),
            spend: None,
        }
    }

    fn fresh() -> Proof {
        Proof::fresh(binding(S1, "c1"), handed('a'))
    }

    fn now(render: char) -> Now {
        Now {
            binding: Some(binding(S1, "c1")),
            live: Some(true),
            channel: Channel::Measured,
            render: Ok(digest(render)),
            spend: None,
            worker: false,
        }
    }

    fn judged(proof: &Proof, now: &Now) -> Verdict {
        verdict(Found::Proof(proof), now)
    }

    #[test]
    fn every_binding_field_outranks_an_equal_digest() {
        let proof = fresh();
        assert_eq!(judged(&proof, &now('a')), Verdict::Current);
        let edits: [fn(&mut Binding); 7] = [
            |bound| bound.session_id.push('x'),
            |bound| bound.seat.push('x'),
            |bound| bound.tool.push('x'),
            |bound| bound.store.push('x'),
            |bound| bound.launch_id.push('x'),
            |bound| bound.start.push('x'),
            |bound| bound.conversation.push('x'),
        ];
        for edit in edits {
            let mut other = now('a');
            edit(other.binding.as_mut().expect("the fixture binds a launch"));
            assert_eq!(judged(&proof, &other), Verdict::OtherStart);
        }
        let dead = Now {
            live: Some(false),
            ..now('a')
        };
        assert_eq!(judged(&proof, &dead), Verdict::OtherStart);
    }

    #[test]
    fn each_missing_fact_has_its_own_verdict() {
        let proof = fresh();
        let none = Now {
            binding: None,
            ..now('a')
        };
        assert_eq!(judged(&proof, &none), Verdict::NoLaunch);
        let unread = Now {
            live: None,
            ..now('a')
        };
        assert_eq!(judged(&proof, &unread), Verdict::ProcessUnreadable);
        let refused = Now {
            render: Err("no seat".to_owned()),
            ..now('a')
        };
        assert_eq!(
            judged(&proof, &refused),
            Verdict::NoRender("no seat".to_owned())
        );
        assert_eq!(verdict(Found::Damaged, &now('a')), Verdict::ProofDamaged);
        assert_eq!(verdict(Found::Absent, &now('a')), Verdict::NotProved);
        let silent = Now {
            channel: Channel::None,
            ..now('a')
        };
        assert_eq!(verdict(Found::Absent, &silent), Verdict::NoChannel);
        let other = Now {
            channel: Channel::Unmeasured("gemini".to_owned()),
            ..now('a')
        };
        assert_eq!(
            verdict(Found::Absent, &other),
            Verdict::Unmeasured("gemini".to_owned())
        );
        let unproved = Proof::unproved(binding(S1, "c1"), handed('a'));
        assert_eq!(judged(&unproved, &now('a')), Verdict::NotProved);
        let pending = Proof::fresh(binding(S1, PENDING), handed('a'));
        let waiting = Now {
            binding: Some(binding(S1, PENDING)),
            ..now('a')
        };
        assert_eq!(judged(&pending, &waiting), Verdict::PendingConversation);
        assert_eq!(judged(&proof, &now('b')), Verdict::Stale);
    }

    #[test]
    fn a_worker_owes_a_changed_spend_policy_until_it_returns() {
        for (held, wanted) in [(Some('c'), Some('d')), (Some('c'), None), (None, Some('d'))] {
            let proof = Proof::fresh(
                binding(S1, "c1"),
                Handed {
                    spend: held.map(digest),
                    ..handed('a')
                },
            );
            let mut seat = Now {
                worker: true,
                spend: wanted.map(digest),
                ..now('a')
            };
            assert_eq!(judged(&proof, &seat), Verdict::SpendChanged);
            assert_eq!(
                judged(
                    &proof,
                    &Now {
                        worker: false,
                        ..seat.clone()
                    }
                ),
                Verdict::Current
            );
            assert_eq!(
                judged(
                    &proof,
                    &Now {
                        render: Ok(digest('b')),
                        ..seat.clone()
                    }
                ),
                Verdict::Stale
            );
            seat.spend = held.map(digest);
            assert_eq!(judged(&proof, &seat), Verdict::Current);
        }
    }

    #[test]
    fn only_the_owning_attempt_takes_an_exposure_back() {
        let b = digest('b');
        let mut proof = fresh();
        proof.attempt(&b, "w1");
        // An attempt that lost the claim owns nothing and frees nothing.
        proof.refused(&b, "w2");
        assert_eq!(judged(&proof, &now('a')), Verdict::Stale);
        let mut alone = proof.clone();
        alone.refused(&b, "w1");
        assert_eq!(judged(&alone, &now('a')), Verdict::Current);
        // One that won it later, after the first claim went, shares the entry.
        for (first, second) in [("w1", "w2"), ("w2", "w1")] {
            let mut shared = proof.clone();
            shared.attempt(&b, "w2");
            shared.refused(&b, first);
            shared.refused(&b, second);
            assert_eq!(judged(&shared, &now('a')), Verdict::Stale);
        }
        proof.possibly_pasted(&b);
        proof.refused(&b, "w1");
        assert_eq!(judged(&proof, &now('a')), Verdict::Stale);
    }

    #[test]
    fn a_turn_or_an_attempt_that_names_the_render_of_a_resume_outlives_its_failed_exec() {
        type Edit = fn(&mut Proof);
        let others: [Edit; 2] = [
            |proof| {
                proof.possibly_pasted(&digest('b'));
            },
            |proof| proof.attempt(&digest('b'), "w1"),
        ];
        for other in others {
            let (mut pending, added) = fresh().resumed(binding(S2, "c1"), handed('b'));
            assert!(added);
            other(&mut pending);
            let text = pending.render().expect("a proof");
            assert_eq!(Proof::parse(text.as_bytes()).as_ref(), Ok(&pending));
            pending.unresume(&fresh(), added);
            assert_eq!(judged(&pending, &now('a')), Verdict::Stale);
        }
    }

    #[test]
    fn a_resume_never_proves_its_own_argv() {
        let (proof, added) = fresh().resumed(binding(S2, "c1"), handed('b'));
        assert!(added);
        let at = |render| Now {
            binding: Some(binding(S2, "c1")),
            ..now(render)
        };
        assert_eq!(judged(&proof, &at('b')), Verdict::Stale);
        assert_eq!(judged(&proof, &at('a')), Verdict::Stale);
        assert_eq!(judged(&proof, &now('a')), Verdict::OtherStart);
        let mut failed = proof;
        failed.unresume(&fresh(), added);
        assert_eq!(failed, fresh(), "nothing of the failed start is left");
        let mut seen = fresh();
        seen.possibly_pasted(&digest('b'));
        let (mut again, added) = seen.clone().resumed(binding(S2, "c1"), handed('b'));
        assert!(!added, "an earlier exposure is not this start's");
        again.possibly_pasted(&digest('c'));
        again.unresume(&seen, added);
        seen.possibly_pasted(&digest('c'));
        assert_eq!(again, seen, "earlier and later exposures stay");
        let (same, added) = fresh().resumed(binding(S2, "c1"), handed('a'));
        assert!(!added);
        assert_eq!(judged(&same, &at('a')), Verdict::Current);
    }

    #[test]
    fn a_resume_goes_on_only_with_its_own_proven_conversation() {
        let proof = fresh();
        let mut later = binding(S2, "c1");
        later.seat.push('x');
        later.launch_id.push('x');
        assert!(proof.continues(&later), "a new name and launch");
        let edits: [fn(&mut Binding); 6] = [
            |bound| bound.session_id.push('x'),
            |bound| bound.tool.push('x'),
            |bound| bound.store.push('x'),
            |bound| bound.store.clear(),
            |bound| bound.conversation.push('x'),
            |bound| PENDING.clone_into(&mut bound.conversation),
        ];
        for edit in edits {
            let mut other = binding(S2, "c1");
            edit(&mut other);
            assert!(!proof.continues(&other), "{other:?}");
        }
        for edit in [edits[3], edits[5]] {
            let mut same = binding(S1, "c1");
            edit(&mut same);
            let held = Proof::fresh(same.clone(), handed('a'));
            assert!(!held.continues(&same), "an unknown fact is no match");
        }
    }

    #[test]
    fn each_tool_has_one_channel() {
        use crate::tool::ToolKind;
        for tool in [ToolKind::Claude, ToolKind::Codex] {
            assert_eq!(Channel::of(tool), Channel::Measured);
        }
        for (tool, name) in [
            (ToolKind::Gemini, "gemini"),
            (ToolKind::Agy, "agy"),
            (ToolKind::Grok, "grok"),
            (ToolKind::Muse, "muse"),
            (ToolKind::OpenCode, "opencode"),
        ] {
            assert_eq!(Channel::of(tool), Channel::Unmeasured(name.to_owned()));
        }
        assert_eq!(Channel::of(ToolKind::Unknown), Channel::None);
    }

    #[test]
    fn a_resume_without_a_proof_records_its_start_and_proves_nothing() {
        let proof = Proof::unproved(binding(S2, "c1"), handed('b'));
        let text = proof.render().expect("a writable proof");
        assert_eq!(Proof::parse(text.as_bytes()), Ok(proof.clone()));
        assert_eq!(text.matches(&digest('b')).count(), 2, "exposed and handed");
        for render in ['a', 'b'] {
            let seat = Now {
                binding: Some(binding(S2, "c1")),
                ..now(render)
            };
            assert_eq!(judged(&proof, &seat), Verdict::NotProved);
        }
    }

    #[test]
    fn every_start_records_its_own_texts_and_no_verdict_reads_them() {
        let spend = |letter| Handed {
            spend: Some(digest(letter)),
            ..handed('a')
        };
        let (resumed, _) =
            Proof::fresh(binding(S1, "c1"), spend('c')).resumed(binding(S2, "c1"), spend('d'));
        assert_eq!(resumed.handed, spend('d'));
        assert_eq!(resumed.spend, Some(digest('c')), "the baseline stays");
        let seat = Now {
            binding: Some(binding(S2, "c1")),
            spend: Some(digest('c')),
            worker: true,
            ..now('a')
        };
        assert_eq!(judged(&resumed, &seat), Verdict::Current);
    }

    #[test]
    fn a_capture_binds_only_its_own_start_and_a_replaced_id_loses_the_origin() {
        let mut proof = Proof::fresh(binding(S2, PENDING), handed('a'));
        let before = proof.clone();
        assert!(
            !proof.captured(S1, "c1"),
            "a late capture of an earlier start"
        );
        assert_eq!(proof, before);
        assert!(proof.captured(S2, "c1"));
        let at = |id| Now {
            binding: Some(binding(S2, id)),
            ..now('a')
        };
        assert_eq!(judged(&proof, &at("c1")), Verdict::Current);
        assert!(!proof.captured(S2, "c1"));
        assert!(proof.captured(S2, "c2"));
        assert_eq!(judged(&proof, &at("c2")), Verdict::NotProved);
    }

    #[test]
    fn the_seventeenth_exposure_overflows_for_good() {
        let mut proof = fresh();
        for index in 0..=MAX_EXPOSED {
            let other = format!("{index:064x}");
            proof.attempt(&other, "w1");
            let held = Proof::parse(proof.render().expect("a writable proof").as_bytes());
            assert_eq!(held.as_ref(), Ok(&proof));
            assert_eq!(proof.exposed == Exposed::Overflow, index == MAX_EXPOSED);
        }
        for index in 0..=MAX_EXPOSED {
            proof.refused(&format!("{index:064x}"), "w1");
        }
        assert_eq!(judged(&proof, &now('a')), Verdict::Stale);
    }

    #[test]
    fn a_proof_outside_the_grammar_is_damaged() {
        let good = fresh().render().expect("a writable proof");
        assert_eq!(Proof::parse(good.as_bytes()), Ok(fresh()));
        let a = digest('a');
        for bad in [
            String::new(),
            good.trim_end().to_owned(),
            format!("{good}version=1\n"),
            format!("{good}more=1\n"),
            format!("{good}\n"),
            good.replace("version=1", "version=2"),
            good.replace("seat=lead", "seat="),
            good.replace("seat=lead\n", ""),
            good.replace("seat=lead", "seat=lead\r"),
            good.replace(&a, &a.to_uppercase()),
            good.replace("exposed=", &format!("exposed={a}")),
            good.replace("exposed=", &format!("exposed={a}:")),
            good.replace("exposed=", &format!("exposed={a}:kept,{a}:w1")),
            good.replace("exposed=", "exposed=,"),
            good.replace("exposed=", &format!("exposed={a}:w-1")),
            good.replace("exposed=", &format!("exposed={a}:{}", "w".repeat(65))),
            good.replace("store=", &format!("store={}", "x".repeat(MAX_BYTES))),
        ] {
            assert_ne!(bad, good);
            assert_eq!(Proof::parse(bad.as_bytes()), Err(Damaged), "{bad:?}");
        }
        for holder in ["7.1766443000.0".to_owned(), "w".repeat(64)] {
            let mut held = fresh();
            held.attempt(&digest('b'), &holder);
            let text = held.render().expect("a holder of the grammar");
            assert_eq!(Proof::parse(text.as_bytes()), Ok(held));
        }
        let mut forged = fresh();
        forged.binding.store = "/x\norigin=none".to_owned();
        assert_eq!(forged.render(), None, "a line break forges no key");
    }

    #[test]
    fn a_proof_may_fill_the_whole_file_and_not_one_byte_more() {
        let mut full = fresh();
        let room = MAX_BYTES - full.render().expect("a writable proof").len();
        full.binding.store.push_str(&"x".repeat(room));
        let text = full.render().expect("a proof of the most bytes");
        assert_eq!(text.len(), MAX_BYTES);
        assert_eq!(Proof::parse(text.as_bytes()), Ok(full.clone()));
        full.binding.store.push('x');
        assert_eq!(full.render(), None);
    }

    #[test]
    fn a_debt_keeps_its_first_sight_for_one_seat() {
        let first = Due::seen(None, "sid", "lead", Class::Unproved, 100);
        assert_eq!(
            Due::parse(first.render().as_bytes(), 100),
            Ok(first.clone())
        );
        let later = Due::seen(Some(first.clone()), "sid", "lead", Class::Unknown, 900);
        assert_eq!((later.since, later.class), (100, Class::Unknown));
        assert_eq!(
            Due::seen(Some(first.clone()), "sid", "other", Class::Stale, 900).since,
            900
        );
        assert_eq!(
            Due::seen(Some(first.clone()), "sid2", "lead", Class::Stale, 900).since,
            900
        );
        let text = first.render();
        assert_eq!(
            Due::parse(text.as_bytes(), 99),
            Err(Damaged),
            "a future sight"
        );
        for bad in [
            text.replace("since=100", "since=+100"),
            text.replace("since=100", "since="),
            text.replace("since=100", "since=99999999999999999999"),
            text.replace("class=unproved", "class=gone"),
            text.replace("version=1", "version=2"),
            text.replace("session_id=sid", "session_id="),
            text.replace("seat=lead", "seat="),
            format!("{text}class=unproved\n"),
        ] {
            assert_eq!(Due::parse(bad.as_bytes(), 1_000), Err(Damaged), "{bad:?}");
        }
    }

    #[test]
    fn a_debt_is_told_from_thirty_minutes_on() {
        assert!(!Age::Seen(1_799).is_told());
        assert!(Age::Seen(1_800).is_told());
        assert!(!Age::NotRecorded.is_told() && !Age::NoWatchdog.is_told());
        assert_eq!(Age::Seen(1_860).shown(), "for 31m");
    }

    #[test]
    fn a_proof_with_a_malformed_start_or_a_control_character_is_damaged() {
        let text = Proof::fresh(binding(S1, "c1"), handed('a'))
            .render()
            .expect("a proof");
        assert!(Proof::parse(text.as_bytes()).is_ok(), "the control");
        for start in [
            "main:tok",
            "main:tok:11",
            "main:tok::MonDec2210",
            "main:tok:0:MonDec2210",
            "main:tok:+11:MonDec2210",
            "main:tok:11x:MonDec2210",
            "main:tok:4294967296:MonDec2210",
            "main:tok:11:",
            "main:tok:11:Mon Dec",
            "main:tok:11:MonDec2210:more",
            "main:other:11:MonDec2210",
            "nowhere:tok:11:MonDec2210",
            ":tok:11:MonDec2210",
        ] {
            let bad = text.replace(S1, start);
            assert_ne!(bad, text);
            assert_eq!(Proof::parse(bad.as_bytes()), Err(Damaged), "{start}");
        }
        for control in ['\0', '\t', '\r', '\u{1b}', '\u{85}'] {
            for value in ["seat=", "store=", "conversation="] {
                let bad = text.replace(value, &format!("{value}{control}"));
                assert_eq!(
                    Proof::parse(bad.as_bytes()),
                    Err(Damaged),
                    "{value}{control:?}"
                );
            }
        }
    }

    #[test]
    fn a_start_names_its_pid_only_for_its_own_launch() {
        assert_eq!(binding(S1, "c1").pid(), Some(11));
        for start in ["main:other:11:x", "main:tok:x:y", "main:tok:11", ""] {
            assert_eq!(binding(start, "c1").pid(), None, "{start}");
        }
    }

    /// A seat that began with A, and resumed with C while B had reached it.
    fn resumed() -> Proof {
        let mut before = fresh();
        assert!(before.possibly_pasted(&digest('b')));
        before.resumed(binding(S2, "c1"), handed('c')).0
    }

    #[test]
    fn a_proven_compaction_makes_the_handed_text_the_origin() {
        let baseline = resumed();
        let held = Now {
            binding: Some(binding(S2, "c1")),
            ..now('c')
        };
        assert_eq!(judged(&baseline, &held), Verdict::Stale);
        let after = baseline
            .refreshed(&baseline, &digest('c'))
            .expect("nothing changed since the resume");
        assert_eq!(judged(&after, &held), Verdict::Current);
        assert_eq!(after, Proof::fresh(binding(S2, "c1"), handed('c')));

        let unproved = Proof::unproved(binding(S2, "c1"), handed('c'));
        assert_eq!(judged(&unproved, &held), Verdict::NotProved);
        assert_eq!(unproved.refreshed(&unproved, &digest('c')), Ok(after));

        // The origin is the current text already, and only B is in the way.
        let mut back = fresh();
        assert!(back.possibly_pasted(&digest('b')));
        let (back, _) = back.resumed(binding(S2, "c1"), handed('a'));
        assert!(back.refreshed(&back, &digest('a')).is_ok());

        // An attempt that a crashed watchdog left open is superseded too.
        let mut open = resumed();
        open.attempt(&digest('d'), "1.2.3");
        assert!(open.refreshed(&open, &digest('c')).is_ok());
    }

    #[test]
    fn a_compaction_proves_nothing_once_a_fact_moved() {
        let baseline = resumed();
        let render = digest('c');
        for (start, conversation) in [(S1, "c1"), (S2, "c2")] {
            let mut other = baseline.clone();
            other.binding = binding(start, conversation);
            assert_eq!(
                other.refreshed(&baseline, &render),
                Err(NotRefreshed::Drift)
            );
        }
        let mut exposed = baseline.clone();
        exposed.attempt(&digest('d'), "1.2.3");
        assert_eq!(
            exposed.refreshed(&baseline, &render),
            Err(NotRefreshed::Exposed)
        );
        // The same text, now also from a turn that may have landed.
        let mut kept = baseline.clone();
        kept.possibly_pasted(&render);
        assert_ne!(kept, baseline);
        assert_eq!(
            kept.refreshed(&baseline, &render),
            Err(NotRefreshed::Exposed)
        );
        assert_eq!(
            baseline.refreshed(&baseline, &digest('d')),
            Err(NotRefreshed::ConfigChanged)
        );
        let mut spent = baseline.clone();
        spent.handed.spend = Some(digest('e'));
        assert_eq!(
            spent.refreshed(&baseline, &render),
            Err(NotRefreshed::Drift)
        );
        let mut full = baseline;
        for letter in "0123456789abdef".chars() {
            full.possibly_pasted(&digest(letter));
            full.possibly_pasted(&format!("{letter}0").repeat(32));
        }
        assert!(full.overflowed());
        assert_eq!(full.refreshed(&full, &render), Err(NotRefreshed::Exposed));
    }

    #[test]
    fn a_refreshed_worker_reads_the_spend_policy_it_was_handed() {
        let texts = Handed {
            render: Some(digest('c')),
            spend: Some(digest('e')),
        };
        let baseline = Proof::unproved(binding(S1, "c1"), texts);
        let after = baseline
            .refreshed(&baseline, &digest('c'))
            .expect("the compaction is proven");
        let held = |spend| Now {
            spend: Some(digest(spend)),
            worker: true,
            ..now('c')
        };
        assert_eq!(judged(&after, &held('e')), Verdict::Current);
        assert_eq!(judged(&after, &held('f')), Verdict::SpendChanged);
    }

    #[test]
    fn only_a_current_seat_owes_nothing() {
        for (verdict, class, shown) in [
            (
                Verdict::NoLaunch,
                Class::Unknown,
                "unknown (no launch recorded)",
            ),
            (
                Verdict::ProcessUnreadable,
                Class::Unknown,
                "unknown (process not readable)",
            ),
            (
                Verdict::ProofDamaged,
                Class::Unknown,
                "unknown (proof file damaged)",
            ),
            (
                Verdict::OtherStart,
                Class::Unknown,
                "unknown (proof of another start)",
            ),
            (
                Verdict::NoRender("no seat".to_owned()),
                Class::Unknown,
                "unknown (cannot render: no seat)",
            ),
            (
                Verdict::PendingConversation,
                Class::Unknown,
                "unknown (conversation id not captured yet)",
            ),
            (
                Verdict::NoChannel,
                Class::Unmeasured,
                "unknown (no context channel)",
            ),
            (
                Verdict::Unmeasured("gemini".to_owned()),
                Class::Unmeasured,
                "unknown (not measured on gemini)",
            ),
            (Verdict::NotProved, Class::Unproved, "not proved"),
            (Verdict::Stale, Class::Stale, "stale"),
            (
                Verdict::SpendChanged,
                Class::Spend,
                "spend policy changed since start, pointer not verified",
            ),
        ] {
            assert_eq!(verdict.class(), Some(class), "{verdict:?}");
            assert_eq!(verdict.shown().as_deref(), Some(shown));
        }
        assert_eq!(Verdict::Current.class(), None);
        assert_eq!(Verdict::Current.shown(), None);
    }
}
