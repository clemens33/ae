//! Console input, pure: terminal reads to keys, keys to one composed line, a
//! line to a command, and the step machine that says what each act does. The
//! reads, the tmux readings and the writes live in `console::term`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use super::needs::SeatRef;
use super::queue::Provenance;
use super::submit::{Draft, Outcome};
use super::target::{self, RoleRoute, Target};
use super::view::{Style, Styled};
use crate::board::terminal_text;
use crate::token::{self, Kind};

/// The most bytes one composed line holds: the draft file's own cap.
pub const CAP: usize = 65_536;
/// An escape sequence still open past this many bytes is dropped whole.
pub const PENDING_MAX: usize = 16;
/// The most rows the composer takes, the elision marker rows included.
pub const ROWS_MAX: usize = 10;
/// Bracketed paste on: the terminal marks every paste.
pub const PASTE_ON: &str = "\x1b[?2004h";
/// Bracketed paste off.
pub const PASTE_OFF: &str = "\x1b[?2004l";
/// Opens every composer draw: autowrap off.
pub const DRAW_OPEN: &str = "\x1b[?7l";
/// Closes every composer draw, in the same write: autowrap back on.
pub const DRAW_CLOSE: &str = "\x1b[?7h";
/// Written on every exit: autowrap on, bracketed paste off.
pub const RESTORE: &str = "\x1b[?7h\x1b[?2004l";

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
/// Mouse reports retain at most this many bytes, then discard through M/m.
const MOUSE_MAX: usize = 32;

/// An app mouse event at a zero-based terminal cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mouse {
    pub kind: MouseKind,
    pub column: u16,
    pub row: u16,
}

/// The mouse events the app takes; every other report is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Click,
    WheelUp,
    WheelDown,
    /// Motion while the left button is held.
    Drag,
    /// The left button let go.
    Release,
    /// An unmodified right press: the session menu. Its release is dropped.
    Menu,
}

/// One key, as the composer takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// Literal bytes: a typed run, or anything inside a paste.
    Text(Vec<u8>),
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    ClearLine,
    /// `^W`: the word before the cursor, up to whitespace.
    KillBigWord,
    /// `Opt+Backspace` (`ESC DEL`): the word before the cursor, up to any
    /// character that is not a letter or digit.
    KillWord,
    /// `^K`: the rest of the cursor's line, or its break when nothing is left.
    KillToEnd,
    /// `^Y`: the text `^U`, `^C`, `^W`, `Opt+Backspace` or `^K` last took, put back
    /// at the cursor once.
    Yank,
    Enter,
    /// Alt+o confirms an offered orchestrator redirect.
    Redirect,
    /// `^J` or Alt+Enter: a line break in the draft, never a send.
    Newline,
    /// `^V` outside a bracketed paste, in either input surface.
    ImagePaste,
    /// Alt+y copies the draft.
    CopyDraft,
    /// The keys below come only from [`Keys::app`]; the chat's decoder never
    /// spells one.
    Mouse(Mouse),
    Up,
    Down,
    PageUp,
    PageDown,
    Tab,
    /// A lone `ESC`, once [`ESC_IDLE`] passed with nothing after it.
    Escape,
    /// `^C` outside a paste.
    Interrupt,
    /// A bracketed paste's bytes, kept apart from typed text.
    Pasted(Vec<u8>),
}

impl Key {
    /// A send must leave the line in place until its image arrives.
    pub(crate) fn during_image_read(&self) -> Option<Effect> {
        matches!(self, Self::Enter | Self::Redirect).then(|| {
            Effect::Print(
                "refused: the clipboard image is still being read - Enter again when it shows"
                    .to_owned(),
            )
        })
    }

    /// Whether this key edits the draft and invalidates a held selection.
    pub(crate) fn edits_draft(&self) -> bool {
        matches!(
            self,
            Self::Pasted(_)
                | Self::Text(_)
                | Self::Newline
                | Self::Backspace
                | Self::Delete
                | Self::ClearLine
                | Self::Yank
                | Self::KillBigWord
                | Self::KillWord
                | Self::KillToEnd
        )
    }
}

/// How long a lone `ESC` waits for the rest of a sequence before
/// [`Keys::idle`] reads it as [`Key::Escape`].
pub const ESC_IDLE: std::time::Duration = std::time::Duration::from_millis(50);

/// Terminal reads cut into keys. Each key carries the stamp of the read that
/// held its first byte — for text inside a paste, the read that held the
/// paste's opening `ESC` — so a key begun before some moment is known as such
/// however the reads split it. A paste is literal until its own close or the
/// end of input: nothing inside one is ever Enter, ^U or an erase.
#[derive(Debug, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "decoder facts the reads set and clear independently: the app flag, a report open or discarded, a CR just folded"
)]
pub struct Keys {
    /// An escape sequence begun and not yet complete.
    pending: Vec<u8>,
    /// The stamp of the read that began `pending` outside a paste.
    begun: Option<Instant>,
    /// Chat only: read stamps of a proper prefix of `PASTE_START` beginning
    /// at the second Esc of a consumed pair.
    paste_prefix: Vec<Instant>,
    /// The open paste's origin.
    paste: Option<Instant>,
    /// The app's decoder: [`Keys::app`].
    app: bool,
    /// SGR report open; oversized reports keep only the discard flag.
    mouse: bool,
    discarded: bool,
    /// Bytes left in a legacy X10 report, consumed even when they are ESC.
    x10: u8,
    /// The paste's last byte was a CR, so a LF right behind it is the same break.
    lf_skip: bool,
}

impl Keys {
    /// The app's decoder: the chat's keys plus the app-only ones.
    #[must_use]
    pub fn app() -> Self {
        Self {
            app: true,
            ..Self::default()
        }
    }

    /// The keys an idle moment completes, in the app's decoder alone: a lone
    /// `ESC` past [`ESC_IDLE`] is [`Key::Escape`], any other sequence stalled
    /// that long is dropped, and nothing inside a paste ever expires.
    pub fn idle(&mut self, now: Instant) -> Vec<(Key, Instant)> {
        self.expired(now, self.app)
    }

    fn expired(&mut self, now: Instant, escape: bool) -> Vec<(Key, Instant)> {
        let Some(begun) = self.begun.filter(|_| escape && self.paste.is_none()) else {
            return Vec::new();
        };
        if now.saturating_duration_since(begun) < ESC_IDLE {
            return Vec::new();
        }
        self.begun = None;
        (self.mouse, self.discarded, self.x10) = (false, false, 0);
        match std::mem::take(&mut self.pending).as_slice() {
            [0x1b] => vec![(Key::Escape, begun)],
            _ => Vec::new(),
        }
    }

    /// The stamp of the read that began the sequence still waiting for its
    /// rest, which its key will carry: none for a report already discarded,
    /// which can never become one.
    #[must_use]
    pub fn begun(&self) -> Option<Instant> {
        self.begun.filter(|_| !self.discarded)
    }

    /// The keys `chunk` completes, read at `stamp`. Each byte goes to the one
    /// step its state names. Resolve a possible paste after two chat Escs
    /// first, then a paste, X10 or SGR report, escape sequence or plain key.
    pub fn feed(&mut self, chunk: &[u8], stamp: Instant) -> Vec<(Key, Instant)> {
        let mut keys = Vec::new();
        for &byte in chunk {
            if self.after_double_esc(&mut keys, byte, stamp) {
                continue;
            }
            if let Some(origin) = self.paste {
                self.pasting(&mut keys, byte, origin);
            } else if self.x10 > 0 {
                self.skipping();
            } else if self.mouse {
                self.reporting(&mut keys, byte, stamp);
            } else if !self.pending.is_empty() || byte == 0x1b {
                self.escaping(&mut keys, byte, stamp);
            } else {
                typed(&mut keys, byte, self.app, stamp);
            }
        }
        keys
    }

    /// Chat drops two Escs, but the second can still open a paste. A partial
    /// suffix like `[20` waits across reads until completion or mismatch.
    /// On mismatch type the suffix at its original stamps and let the caller
    /// decode the mismatching byte normally.
    fn after_double_esc(
        &mut self,
        keys: &mut Vec<(Key, Instant)>,
        byte: u8,
        stamp: Instant,
    ) -> bool {
        let Some(&origin) = self.paste_prefix.first() else {
            return false;
        };
        let matched = self.paste_prefix.len();
        if PASTE_START.get(matched) != Some(&byte) {
            for (part, at) in PASTE_START.iter().zip(self.paste_prefix.drain(..)).skip(1) {
                text(keys, std::slice::from_ref(part), at);
            }
            return false;
        }
        if matched + 1 == PASTE_START.len() {
            self.paste_prefix.clear();
            (self.paste, self.lf_skip) = (Some(origin), false);
        } else {
            self.paste_prefix.push(stamp);
        }
        true
    }

    /// One byte inside a paste: literal, unless it may still be the close.
    fn pasting(&mut self, keys: &mut Vec<(Key, Instant)>, byte: u8, origin: Instant) {
        match paste_hold(&mut self.pending, byte) {
            Hold::Byte => self.literal(keys, &[byte], origin),
            Hold::Held => {}
            Hold::Closed => self.paste = None,
            Hold::Flush(held) => self.literal(keys, &held, origin),
        }
    }

    /// One payload byte of a legacy X10 report: consumed, an ESC too.
    fn skipping(&mut self) {
        self.x10 -= 1;
        if self.x10 == 0 {
            self.begun = None;
        }
    }

    /// One byte of an SGR mouse report: kept up to [`MOUSE_MAX`], then only
    /// the discard flag; `M` or `m` ends it, and an ESC starts afresh.
    fn reporting(&mut self, keys: &mut Vec<(Key, Instant)>, byte: u8, stamp: Instant) {
        if byte == 0x1b {
            // A fresh escape resynchronizes a damaged report.
            self.pending = vec![byte];
            self.begun = Some(stamp);
            (self.mouse, self.discarded) = (false, false);
            return;
        }
        if !self.discarded {
            if self.pending.len() < MOUSE_MAX {
                self.pending.push(byte);
            } else {
                self.pending.clear();
                self.discarded = true;
            }
        }
        if matches!(byte, b'M' | b'm') {
            if !self.discarded {
                keys.extend(mouse(&self.pending).zip(self.begun));
            }
            self.pending.clear();
            self.begun = None;
            (self.mouse, self.discarded) = (false, false);
        }
    }

    /// One byte of an escape sequence, begun or continued: what it opens (a
    /// paste, a report) or the key it completes, stamped by the read that
    /// began it.
    fn escaping(&mut self, keys: &mut Vec<(Key, Instant)>, byte: u8, stamp: Instant) {
        if byte == 0x1b && self.pending == [0x1b] {
            if !self.app {
                self.pending.clear();
                self.begun = None;
                self.paste_prefix.push(stamp);
                return;
            }
            // Nothing continues an escape with a second one: the
            // first was a lone Esc.
            keys.extend(self.begun.map(|began| (Key::Escape, began)));
            self.pending.clear();
        }
        if self.pending.is_empty() {
            self.begun = Some(stamp);
        }
        self.pending.push(byte);
        match opened(&self.pending, self.app) {
            Opened::Open => {}
            Opened::Paste => {
                (self.paste, self.lf_skip) = (self.begun.take(), false);
                self.pending.clear();
            }
            Opened::Report => self.mouse = true,
            Opened::Legacy => {
                self.pending.clear();
                self.x10 = 3;
            }
            Opened::Closed => {
                let began = self.begun.take();
                let seq = std::mem::take(&mut self.pending);
                keys.extend(spelled(&seq, self.app).zip(began));
            }
        }
    }

    /// Paste bytes, a CR or CRLF folded to LF: the chat's are text, the app's
    /// stay a [`Key::Pasted`], so browsing can swallow a paste whole.
    fn literal(&mut self, keys: &mut Vec<(Key, Instant)>, bytes: &[u8], origin: Instant) {
        let mut folded = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            let eaten = self.lf_skip && byte == b'\n';
            self.lf_skip = byte == b'\r';
            if !eaten {
                folded.push(if byte == b'\r' { b'\n' } else { byte });
            }
        }
        let bytes = folded.as_slice();
        if bytes.is_empty() {
            return;
        }
        if !self.app {
            text(keys, bytes, origin);
            return;
        }
        if let Some((Key::Pasted(run), at)) = keys.last_mut()
            && *at == origin
        {
            run.extend_from_slice(bytes);
            return;
        }
        keys.push((Key::Pasted(bytes.to_vec()), origin));
    }
}

/// The only SGR reports the app admits: unmodified left press, motion while
/// held and release, unmodified right press, and vertical wheel.
fn mouse(seq: &[u8]) -> Option<Key> {
    let (last, body) = seq.strip_prefix(b"\x1b[<")?.split_last()?;
    let body = std::str::from_utf8(body).ok()?;
    let mut fields = body.split(';');
    let number = |field: &str| {
        (!field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| field.parse::<u32>().ok())
            .flatten()
    };
    let kind = match (number(fields.next()?)?, last) {
        (0, b'M') => MouseKind::Click,
        (32, b'M') => MouseKind::Drag,
        (0, b'm') => MouseKind::Release,
        (2, b'M') => MouseKind::Menu,
        (64, b'M') => MouseKind::WheelUp,
        (65, b'M') => MouseKind::WheelDown,
        _ => return None,
    };
    let column = u16::try_from(number(fields.next()?)?.checked_sub(1)?).ok()?;
    let row = u16::try_from(number(fields.next()?)?.checked_sub(1)?).ok()?;
    fields
        .next()
        .is_none()
        .then_some(Key::Mouse(Mouse { kind, column, row }))
}

/// Append `bytes` to the last key when it is text from the same origin.
fn text(keys: &mut Vec<(Key, Instant)>, bytes: &[u8], origin: Instant) {
    if let Some((Key::Text(run), at)) = keys.last_mut()
        && *at == origin
    {
        run.extend_from_slice(bytes);
        return;
    }
    keys.push((Key::Text(bytes.to_vec()), origin));
}

/// One byte outside any sequence, report or paste: the control key it is,
/// nothing when the app drops it, else text.
fn typed(keys: &mut Vec<(Key, Instant)>, byte: u8, app: bool, stamp: Instant) {
    let key = match byte {
        0x7f | 0x08 => Key::Backspace,
        0x01 => Key::Home,
        0x05 => Key::End,
        0x15 => Key::ClearLine,
        0x17 => Key::KillBigWord,
        0x0b => Key::KillToEnd,
        0x19 => Key::Yank,
        0x16 => Key::ImagePaste,
        b'\r' => Key::Enter,
        b'\n' => Key::Newline,
        0x09 if app => Key::Tab,
        0x03 if app => Key::Interrupt,
        // The app drops every other control: ^Z or ^\\ never
        // suspends or kills it, and none reaches a draft.
        ..0x20 if app => return,
        _ => return text(keys, &[byte], stamp),
    };
    keys.push((key, stamp));
}

/// What the bytes of an escape sequence so far are.
#[derive(Debug, PartialEq, Eq)]
enum Opened {
    /// Still waiting for its end.
    Open,
    /// `ESC [ 2 0 0 ~`: a bracketed paste begins.
    Paste,
    /// `ESC [ <` in the app: an SGR mouse report begins.
    Report,
    /// `ESC [ M` in the app: a legacy X10 report begins.
    Legacy,
    /// Complete, or open past [`PENDING_MAX`] and dropped whole.
    Closed,
}

/// Classify `seq`, the bytes of one escape sequence so far: the paste open
/// and the app's report openers come before the generic end of a sequence.
fn opened(seq: &[u8], app: bool) -> Opened {
    match seq {
        _ if seq == PASTE_START => Opened::Paste,
        b"\x1b[<" if app => Opened::Report,
        b"\x1b[M" if app => Opened::Legacy,
        _ if escape_done(seq) || seq.len() > PENDING_MAX => Opened::Closed,
        _ => Opened::Open,
    }
}

/// The key a complete escape sequence spells, the app's extras only in the app.
fn spelled(seq: &[u8], app: bool) -> Option<Key> {
    editing(seq).or_else(|| app.then(|| moving(seq)).flatten())
}

/// What one byte inside a paste did to the bytes held behind it.
#[derive(Debug, PartialEq, Eq)]
enum Hold {
    /// Nothing held and no ESC: the byte is paste text.
    Byte,
    /// The held bytes are still a proper prefix of the close.
    Held,
    /// The close `ESC [ 2 0 1 ~` is complete.
    Closed,
    /// The held bytes can no longer close the paste: they are text.
    Flush(Vec<u8>),
}

/// One byte of a paste against the bytes `pending` holds back: only `ESC [ 2 0 1 ~`
/// ends a paste, so only a proper prefix of it is kept and a mismatch hands
/// the held bytes back as text, a trailing ESC kept as the new start.
fn paste_hold(pending: &mut Vec<u8>, byte: u8) -> Hold {
    if pending.is_empty() && byte != 0x1b {
        return Hold::Byte;
    }
    pending.push(byte);
    if *pending == PASTE_END {
        pending.clear();
        Hold::Closed
    } else if PASTE_END.starts_with(pending) {
        Hold::Held
    } else {
        let mut held = std::mem::take(pending);
        if byte == 0x1b {
            held.pop();
            pending.push(byte);
        }
        Hold::Flush(held)
    }
}

/// Whether escape sequence `seq` is complete: a CSI at its final byte, an
/// SS3 after its one byte, any other `ESC x` at once.
fn escape_done(seq: &[u8]) -> bool {
    match seq {
        [0x1b] | [0x1b, b'[' | b'O'] => false,
        [0x1b, b'[', .., last] => (0x40..=0x7e).contains(last),
        _ => true,
    }
}

/// The app-only key a complete escape sequence spells, in either cursor-key
/// mode: the vertical arrows and the pages.
fn moving(seq: &[u8]) -> Option<Key> {
    Some(match seq {
        b"\x1b[A" | b"\x1bOA" => Key::Up,
        b"\x1b[B" | b"\x1bOB" => Key::Down,
        b"\x1b[5~" => Key::PageUp,
        b"\x1b[6~" => Key::PageDown,
        _ => return None,
    })
}

/// The editing key a complete escape sequence spells, in either cursor-key
/// mode, and Alt+Enter (`ESC CR` or `ESC LF`); any other sequence is no key.
fn editing(seq: &[u8]) -> Option<Key> {
    Some(match seq {
        b"\x1b\r" | b"\x1b\n" => Key::Newline,
        b"\x1bo" => Key::Redirect,
        b"\x1by" => Key::CopyDraft,
        b"\x1b\x7f" | b"\x1b\x08" => Key::KillWord,
        b"\x1b[D" | b"\x1bOD" => Key::Left,
        b"\x1b[C" | b"\x1bOC" => Key::Right,
        b"\x1b[H" | b"\x1bOH" | b"\x1b[1~" | b"\x1b[7~" => Key::Home,
        b"\x1b[F" | b"\x1bOF" | b"\x1b[4~" | b"\x1b[8~" => Key::End,
        b"\x1b[3~" => Key::Delete,
        _ => return None,
    })
}

/// What Enter made of the composed bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entered {
    Line(Vec<u8>),
    Over,
    Empty,
}

/// One composed line: literal bytes up to [`CAP`], and the byte offset the
/// cursor is at, where text goes in and an erase takes out. Past the cap it is
/// over — later bytes are dropped and Enter refuses — until ^U clears it. The
/// text a clear or a kill last took waits in `cleared` until ^Y puts it back or a
/// send ends the draft.
///
/// An attachment is an atom in the bytes: [`token::RESERVED`] and then
/// `0x80 + slot`, two bytes the cursor never splits and one erase takes whole.
/// No outside byte is ever the reserved one (it enters as U+FFFD), so no read
/// split or erase can forge an atom. `refs` says what each slot stands for;
/// the line length the cap judges counts an atom as the wire text it sends as.
#[derive(Debug, Default)]
pub struct Composer {
    /// Address and complete turns when the first text entered this draft.
    sight: Option<(String, Vec<u64>)>,
    bytes: Vec<u8>,
    cursor: usize,
    over: bool,
    cleared: Vec<u8>,
    refs: BTreeMap<u8, Attachment>,
    /// Paths of owned attachments whose last atom left the draft, until taken.
    released: Vec<String>,
    /// The bracketed paste being read, while nothing else has touched the draft.
    paste: Option<PasteRun>,
}

/// A bracketed paste read fragment by fragment. Each fragment judges the
/// WHOLE paste again, so the draft is the same however the reads split it;
/// any other change to the draft ends the run, and a fragment after that
/// starts a new one.
#[derive(Debug)]
struct PasteRun {
    origin: Instant,
    /// Where the run's shown bytes begin in the draft, and how many there are.
    start: usize,
    shown: usize,
    /// Every byte of the paste so far.
    raw: Vec<u8>,
    /// What is shown is attachment tokens rather than the paste's own text.
    tokens: bool,
    /// Past the size a list of paths can be: the paste stays text.
    plain: bool,
}

/// What one attachment slot stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Attachment {
    kind: Kind,
    path: String,
    /// Minted here from a file ae saved: released when its last atom is gone.
    owned: bool,
}

/// The slot an atom at `bytes[at..]` names.
fn atom_at(bytes: &[u8], at: usize) -> Option<u8> {
    let (first, second) = (*bytes.get(at)?, *bytes.get(at + 1)?);
    let slot = second.checked_sub(0x80)?;
    (first == token::RESERVED && usize::from(slot) < token::SLOTS).then_some(slot)
}

/// `bytes` as runs of text and single atoms: start, end, and the slot of an atom.
fn parts(bytes: &[u8]) -> Vec<(usize, usize, Option<u8>)> {
    let mut parts = Vec::new();
    let (mut from, mut at) = (0, 0);
    while at < bytes.len() {
        let Some(slot) = atom_at(bytes, at) else {
            at += 1;
            continue;
        };
        if from < at {
            parts.push((from, at, None));
        }
        parts.push((at, at + 2, Some(slot)));
        (from, at) = (at + 2, at + 2);
    }
    if from < bytes.len() {
        parts.push((from, bytes.len(), None));
    }
    parts
}

/// The lowest slot no attachment in `refs` holds.
fn open_slot(refs: &BTreeMap<u8, Attachment>) -> Option<u8> {
    (0..)
        .take(token::SLOTS)
        .find(|slot| !refs.contains_key(slot))
}

/// The highest image number in `refs`, 0 when it holds none.
fn top_image(refs: &BTreeMap<u8, Attachment>) -> u32 {
    (refs.values())
        .filter_map(|held| match held.kind {
            Kind::Image(n) => Some(n),
            Kind::File => None,
        })
        .max()
        .unwrap_or(0)
}

/// The two bytes of the atom for `slot`.
fn atom(slot: u8) -> [u8; 2] {
    [token::RESERVED, 0x80 + slot]
}

/// Whether an atom ends exactly at `end` in `bytes`. The reserved byte only
/// ever begins an atom, so it two bytes back says so.
fn atom_before(bytes: &[u8], end: usize) -> bool {
    end >= 2 && atom_at(bytes, end - 2).is_some()
}

/// The slots `bytes` holds an atom of.
fn slots(bytes: &[u8]) -> BTreeSet<u8> {
    parts(bytes)
        .into_iter()
        .filter_map(|(_, _, slot)| slot)
        .collect()
}

/// `bytes` from outside the composer, made safe to splice: the reserved byte
/// is never valid UTF-8, so an outside one becomes U+FFFD.
fn external(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        if byte == token::RESERVED {
            out.extend_from_slice("\u{fffd}".as_bytes());
        } else {
            out.push(byte);
        }
    }
    out
}

impl Composer {
    /// Take one key; `Some` for Enter alone.
    pub fn key(&mut self, key: Key) -> Option<Entered> {
        self.paste = None;
        let entered = self.step(key);
        if self.bytes.is_empty() {
            self.sight = None;
        }
        self.prune();
        entered
    }

    fn step(&mut self, key: Key) -> Option<Entered> {
        // A line break goes in like typed text: no snap, the cap rules alike.
        let key = if key == Key::Newline {
            Key::Text(b"\n".to_vec())
        } else {
            key
        };
        if !matches!(key, Key::Text(_) | Key::Pasted(_)) {
            self.snap();
        }
        match key {
            Key::Text(text) | Key::Pasted(text) if !self.over => self.insert(&text),
            Key::Backspace if !self.over => {
                let from = self.unit(false);
                self.bytes.drain(from..self.cursor);
                self.cursor = from;
            }
            Key::Delete if !self.over => {
                self.bytes.drain(self.cursor..self.unit(true));
            }
            Key::Left if !self.over => self.cursor = self.unit(false),
            Key::Right if !self.over => self.cursor = self.unit(true),
            Key::Home | Key::End | Key::Up | Key::Down if !self.over => self.move_line(&key),
            Key::ClearLine => {
                let kept = std::mem::take(&mut self.bytes);
                let cleared = if kept.is_empty() {
                    std::mem::take(&mut self.cleared)
                } else {
                    kept
                };
                *self = Self {
                    cleared,
                    refs: std::mem::take(&mut self.refs),
                    released: std::mem::take(&mut self.released),
                    ..Self::default()
                };
            }
            Key::KillBigWord if !self.over => self.kill(self.word_start(true), self.cursor),
            Key::KillWord if !self.over => self.kill(self.word_start(false), self.cursor),
            Key::KillToEnd if !self.over => {
                let rest = &self.bytes[self.cursor..];
                let to = match rest.iter().position(|&byte| byte == b'\n') {
                    Some(0) => 1,
                    Some(len) => len,
                    None => rest.len(),
                };
                self.kill(self.cursor, self.cursor + to);
            }
            Key::Yank
                if !self.over && self.weight(&self.bytes) + self.weight(&self.cleared) <= CAP =>
            {
                let back = std::mem::take(&mut self.cleared);
                if !back.is_empty() {
                    self.sight = None;
                }
                self.bytes
                    .splice(self.cursor..self.cursor, back.iter().copied());
                self.cursor += back.len();
            }
            Key::Enter if self.over => return Some(Entered::Over),
            Key::Enter if self.bytes.is_empty() => return Some(Entered::Empty),
            Key::Enter => {
                // A send transfers what the line holds to the history: those
                // files are no longer the draft's to delete.
                let line = self.resolved();
                let sent = slots(&self.bytes);
                self.refs.retain(|slot, _| !sent.contains(slot));
                self.bytes.clear();
                (self.cursor, self.cleared) = (0, Vec::new());
                return Some(Entered::Line(line));
            }
            Key::Text(_)
            | Key::Backspace
            | Key::Delete
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::Yank
            | Key::KillBigWord
            | Key::KillWord
            | Key::KillToEnd
            | Key::Up
            | Key::Down
            | Key::PageUp
            | Key::PageDown
            | Key::Tab
            | Key::Escape
            | Key::Interrupt
            | Key::Redirect
            | Key::Mouse(_)
            | Key::Pasted(_)
            | Key::ImagePaste
            | Key::CopyDraft
            | Key::Newline => {}
        }
        None
    }

    /// Vertical movement counts composer units, so a token or a multibyte
    /// character is never split. A hard break belongs to the preceding line.
    fn move_line(&mut self, key: &Key) {
        let start = |at| {
            self.bytes[..at]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |n| n + 1)
        };
        let end = |at: usize| {
            self.bytes[at..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(self.bytes.len(), |n| at + n)
        };
        let (left, right) = (start(self.cursor), end(self.cursor));
        let next = match key {
            Key::Home => {
                self.cursor = left;
                return;
            }
            Key::End => {
                self.cursor = right;
                return;
            }
            Key::Up if left > 0 => start(left - 1),
            Key::Down if right < self.bytes.len() => right + 1,
            _ => return,
        };
        let ends = self.ends();
        let column = ends
            .iter()
            .filter(|&&at| left < at && at <= self.cursor)
            .count();
        let last = end(next);
        self.cursor = ends
            .into_iter()
            .filter(|&at| at >= next)
            .nth(column)
            .unwrap_or(last)
            .min(last);
    }

    /// `bytes` a refused entry gave up, back in front of the draft, the cursor
    /// at its end: what was typed meanwhile follows in the order it was typed.
    fn put_back(&mut self, bytes: &[u8]) {
        self.cursor = 0;
        self.restore(bytes);
        self.cursor = self.bytes.len();
    }

    /// `bytes` a kept or refused line gave back, at the cursor: a token in the
    /// line's own wire form is an attachment again, in a free slot and not
    /// owned (the file is not this draft's to delete); anything else is
    /// outside text. Typed or pasted lookalikes never come through here.
    fn restore(&mut self, bytes: &[u8]) {
        self.sight = None;
        self.paste = None;
        if self.over {
            return;
        }
        let raw = external(bytes);
        if self.weight(&self.bytes) + raw.len() > CAP {
            self.over = true;
            return;
        }
        let mut put = Vec::with_capacity(raw.len());
        for chunk in raw.utf8_chunks() {
            for piece in token::parse(chunk.valid()) {
                match piece {
                    token::Piece::Text(run) => put.extend_from_slice(run.as_bytes()),
                    token::Piece::Token { kind, path } => {
                        let wire = token::wire(kind, path).unwrap_or_default();
                        match open_slot(&self.refs) {
                            Some(slot) if !wire.is_empty() => {
                                let owned = false;
                                let path = path.to_owned();
                                self.refs.insert(slot, Attachment { kind, path, owned });
                                put.extend_from_slice(&atom(slot));
                            }
                            _ => put.extend_from_slice(wire.as_bytes()),
                        }
                    }
                }
            }
            put.extend_from_slice(chunk.invalid());
        }
        self.bytes
            .splice(self.cursor..self.cursor, put.iter().copied());
        self.cursor += put.len();
        self.prune();
    }

    /// Typed or pasted `text` at the cursor, past the cap the draft is over.
    fn insert(&mut self, text: &[u8]) {
        let text = external(text);
        if self.weight(&self.bytes) + text.len() > CAP {
            self.over = true;
        } else {
            self.bytes
                .splice(self.cursor..self.cursor, text.iter().copied());
            self.cursor += text.len();
        }
    }

    /// A clipboard image the caller saved, as an owned token at the cursor.
    fn image_path(&mut self, path: &str) -> Result<(), String> {
        self.attach(Kind::Image(0), path, true)
    }

    /// An attachment token at the cursor, spaced from its neighbours; an
    /// image takes the next free number. Refused, the draft is untouched.
    fn attach(&mut self, kind: Kind, path: &str, owned: bool) -> Result<(), String> {
        self.paste = None;
        self.place(&[(kind, path.to_owned())], owned).map(|_| ())
    }

    /// `found` as tokens at the cursor, one space between them and one from
    /// each neighbour that is not blank; images are numbered on from the
    /// highest this draft holds. All of them or none. The bytes put in.
    fn place(&mut self, found: &[(Kind, String)], owned: bool) -> Result<usize, String> {
        let cursor = self.snapped();
        let gap = |byte: Option<&u8>| byte.is_some_and(|b| !matches!(b, b' ' | b'\n'));
        let left = gap(cursor.checked_sub(1).and_then(|i| self.bytes.get(i)));
        let right = gap(self.bytes.get(cursor));
        if self.over {
            return Err("draft has no room for the clipboard image".to_owned());
        }
        let mut refs = self.refs.clone();
        let mut top = top_image(&refs);
        let mut put = Vec::with_capacity(4 * found.len() + 2);
        put.extend(left.then_some(b' '));
        let mut weight = usize::from(left) + usize::from(right);
        for (index, (kind, path)) in found.iter().enumerate() {
            let Some(slot) = open_slot(&refs) else {
                return Err(format!("draft already holds {} attachments", token::SLOTS));
            };
            let kind = match kind {
                Kind::Image(_) if top >= token::MAX_N => {
                    return Err(
                        "image numbering is exhausted for this draft - send or clear it".to_owned(),
                    );
                }
                Kind::Image(_) => {
                    top += 1;
                    Kind::Image(top)
                }
                Kind::File => Kind::File,
            };
            let Some(wire) = token::wire(kind, path) else {
                return Err("that path cannot be sent in a message".to_owned());
            };
            if index > 0 {
                put.push(b' ');
                weight += 1;
            }
            weight += wire.len();
            put.extend_from_slice(&atom(slot));
            let path = path.clone();
            refs.insert(slot, Attachment { kind, path, owned });
        }
        put.extend(right.then_some(b' '));
        if self.weight(&self.bytes) + weight > CAP {
            return Err("draft has no room for the clipboard image".to_owned());
        }
        self.refs = refs;
        self.cursor = cursor;
        self.bytes.splice(cursor..cursor, put.iter().copied());
        self.cursor += put.len();
        self.prune();
        Ok(put.len())
    }

    /// One fragment of a bracketed paste, `origin` the paste's own stamp. A
    /// paste that is nothing but file paths shows as tokens; the whole paste
    /// is judged again with each fragment, so the draft is the same however
    /// the reads split it.
    fn paste(&mut self, fragment: &[u8], origin: Instant) {
        if self.over {
            self.paste = None;
            return;
        }
        let mut run = match self.paste.take() {
            Some(run) if run.origin == origin => run,
            _ => PasteRun {
                origin,
                start: self.cursor,
                shown: 0,
                raw: Vec::new(),
                tokens: false,
                plain: false,
            },
        };
        run.raw.extend_from_slice(fragment);
        run.plain |= run.raw.len() > token::PASTE_MAX;
        let found = (!run.plain)
            .then(|| token::classify_paste(&run.raw))
            .flatten();
        if found.is_none() && !run.tokens {
            self.insert(fragment);
            run.shown += external(fragment).len();
        } else {
            let end = (run.start + run.shown).min(self.bytes.len());
            self.bytes.drain(run.start.min(end)..end);
            self.cursor = run.start.min(end);
            self.prune();
            let placed = found.map(|found| self.place(&found, false));
            if let Some(Ok(len)) = placed {
                (run.shown, run.tokens) = (len, true);
            } else {
                self.insert(&run.raw);
                (run.shown, run.tokens) = (external(&run.raw).len(), false);
            }
        }
        if !self.over {
            self.paste = Some(run);
        }
    }

    /// The attachment references the draft no longer holds an atom of: an owned
    /// one's file is the caller's to remove, through [`Composer::take_released`].
    fn prune(&mut self) {
        let mut live = slots(&self.bytes);
        live.extend(slots(&self.cleared));
        let gone: Vec<u8> = (self.refs.keys())
            .filter(|slot| !live.contains(slot))
            .copied()
            .collect();
        for slot in gone {
            if let Some(held) = self.refs.remove(&slot)
                && held.owned
            {
                self.released.push(held.path);
            }
        }
    }

    /// The owned files that left the draft since the last call.
    pub fn take_released(&mut self) -> Vec<String> {
        std::mem::take(&mut self.released)
    }

    /// An empty composer for a draft dropped whole: it owes the caller the
    /// files already released and every owned one the draft still held, in
    /// the line or in the undo slot, since nothing is left to send or restore them.
    fn vacated(&mut self) -> Self {
        let mut released = std::mem::take(&mut self.released);
        released.extend(
            std::mem::take(&mut self.refs)
                .into_values()
                .filter(|held| held.owned)
                .map(|held| held.path),
        );
        Self {
            released,
            ..Self::default()
        }
    }

    /// What `bytes` weighs against [`CAP`]: an atom counts as the wire text it
    /// sends as.
    fn weight(&self, bytes: &[u8]) -> usize {
        let wire = |slot: &u8| {
            let held = self.refs.get(slot);
            held.and_then(|held| token::wire(held.kind, &held.path))
                .map_or(2, |text| text.len())
        };
        (parts(bytes).into_iter())
            .map(|(start, end, slot)| slot.as_ref().map_or(end - start, wire))
            .sum()
    }

    /// The line as it is sent: every atom as its wire text.
    fn resolved(&self) -> Vec<u8> {
        let mut line = Vec::with_capacity(self.bytes.len());
        for (start, end, slot) in parts(&self.bytes) {
            let wire = slot
                .and_then(|slot| self.refs.get(&slot))
                .and_then(|held| token::wire(held.kind, &held.path));
            match wire {
                Some(text) => line.extend_from_slice(text.as_bytes()),
                None => line.extend_from_slice(&self.bytes[start..end]),
            }
        }
        line
    }

    /// What an atom shows in the draft.
    fn label(&self, slot: u8) -> String {
        (self.refs.get(&slot)).map_or_else(
            || "\u{fffd}".to_owned(),
            |held| token::label(held.kind, &held.path),
        )
    }

    /// Where each unit of the draft ends, 0 first: a character, a byte that
    /// is not UTF-8, or a whole attachment atom.
    fn ends(&self) -> Vec<usize> {
        let mut ends = vec![0];
        for (start, end, slot) in parts(&self.bytes) {
            if slot.is_some() {
                ends.push(end);
                continue;
            }
            for chunk in self.bytes[start..end].utf8_chunks() {
                let valid = chunk.valid().chars().map(char::len_utf8);
                for len in valid.chain(chunk.invalid().iter().map(|_| 1)) {
                    ends.push(ends[ends.len() - 1] + len);
                }
            }
        }
        ends
    }

    /// The cursor as a key that is not text and the layout read it: on the end of
    /// the character it sits inside, since text goes in at any byte offset.
    fn snapped(&self) -> usize {
        let next = self.ends().into_iter().find(|&end| end >= self.cursor);
        next.unwrap_or(self.bytes.len())
    }

    fn snap(&mut self) {
        self.cursor = self.snapped();
    }

    /// Where the word before the cursor begins: blanks skipped, then its bytes.
    /// A big word is any run without whitespace; the other is letters, digits
    /// and non-ASCII characters. Both stop at an ASCII byte, so on a boundary.
    /// An attachment atom is a word of its own, whichever kill asks.
    fn word_start(&self, big: bool) -> usize {
        let word = |byte: &u8| {
            if big {
                !byte.is_ascii_whitespace()
            } else {
                byte.is_ascii_alphanumeric() || !byte.is_ascii()
            }
        };
        let head = &self.bytes[..self.cursor];
        let blanks = head.iter().rev().take_while(|byte| !word(byte)).count();
        let kept = &head[..head.len() - blanks];
        if atom_before(kept, kept.len()) {
            return kept.len() - 2;
        }
        let mut start = kept.len();
        while start > 0 && word(&kept[start - 1]) && !atom_before(kept, start) {
            start -= 1;
        }
        start
    }

    /// Take `from..to` out, the cursor at `from`, and keep it for ^Y; taking
    /// nothing leaves what ^Y holds.
    fn kill(&mut self, from: usize, to: usize) {
        if from < to {
            self.cleared = self.bytes.drain(from..to).collect();
            self.cursor = from;
        }
    }

    /// The offset one unit from the cursor, the cursor itself at either end.
    fn unit(&self, forward: bool) -> usize {
        let ends = self.ends();
        let beyond = |end: &usize| {
            if forward {
                *end > self.cursor
            } else {
                *end < self.cursor
            }
        };
        let found = if forward {
            ends.into_iter().find(beyond)
        } else {
            ends.into_iter().rev().find(beyond)
        };
        found.unwrap_or(self.cursor)
    }

    /// `prompt`, then the whole draft on one line — never a byte a terminal
    /// would act on — or, past the cap, the notice saying so.
    #[must_use]
    pub fn line(&self, prompt: &str) -> String {
        if self.over {
            return format!("{prompt}{}", over_notice());
        }
        format!("{prompt}{}", self.draft_text(true))
    }

    /// The draft's attachment labels and literal text made safe for a terminal.
    /// The preview flattens layout controls before sanitizing the text.
    fn draft_text(&self, flat: bool) -> String {
        let mut draft = String::new();
        for (start, end, slot) in parts(&self.bytes) {
            if let Some(slot) = slot {
                draft.push_str(&self.label(slot));
            } else {
                let text = String::from_utf8_lossy(&self.bytes[start..end]);
                if flat {
                    draft.push_str(&text.replace(['\n', '\r', '\t'], " "));
                } else {
                    draft.push_str(&text);
                }
            }
        }
        terminal_text(&draft)
    }

    /// The draft laid out for a pane of `size`, `prompt` on its first row.
    #[must_use]
    pub fn view(&self, prompt: &str, size: Size) -> View {
        let width = size.width.max(1);
        let keep = width.div_ceil(2).min(3);
        let indent = prompt.chars().map(cells).sum::<usize>().min(width - keep);
        let anchor = clip(prompt, indent);
        let pad = " ".repeat(indent - anchor.chars().map(cells).sum::<usize>());
        let (first, rest) = (format!("{anchor}{pad}"), " ".repeat(indent));
        let area = width - indent;
        let (texts, row, before) = if self.over {
            let row = clip(&over_notice(), area);
            (vec![row.clone()], 0, row)
        } else {
            self.wrapped(area)
        };
        let cap = ROWS_MAX.min(size.height.saturating_sub(1).max(1));
        let win = window(texts.len(), row, cap);
        let mut shown = Vec::new();
        if win.above {
            shown.push(clip(&format!("… +{} lines above", win.start), area));
        }
        shown.extend_from_slice(&texts[win.start..win.end]);
        if win.below {
            let hidden = texts.len() - win.end;
            shown.push(clip(&format!("… +{hidden} lines below"), area));
        }
        let cursor_row = usize::from(win.above) + row - win.start;
        let lead = |at: usize| if at == 0 { &first } else { &rest };
        let rows = (shown.iter().enumerate())
            .map(|(at, text)| format!("{}{text}", lead(at)))
            .collect();
        View {
            rows,
            text_rows: if self.over {
                0..0
            } else {
                let first = usize::from(win.above);
                first..first + win.end - win.start
            },
            cursor_row,
            before: format!("{}{before}", lead(cursor_row)),
            anchor,
        }
    }

    /// The draft in rows of at most `area` cells, the row the cursor is on and
    /// that row up to it. A break is `\n` or a `\r` not followed by `\n`; a
    /// byte that is not UTF-8 is its own unit, drawn as U+FFFD, and an
    /// attachment is its label, never broken across rows (one wider than the
    /// area is cut to it).
    fn wrapped(&self, area: usize) -> (Vec<String>, usize, String) {
        let mut rows = Rows::new(area, self.snapped());
        for (start, end, slot) in parts(&self.bytes) {
            if let Some(slot) = slot {
                rows.atom(start, &self.label(slot));
                continue;
            }
            let mut at = start;
            for chunk in self.bytes[start..end].utf8_chunks() {
                let valid = chunk.valid();
                let clean = terminal_text(valid);
                for ((offset, orig), shown) in valid.char_indices().zip(clean.chars()) {
                    rows.unit(at + offset, orig, shown);
                }
                at += valid.len();
                for _ in chunk.invalid() {
                    rows.unit(at, '\u{fffd}', '\u{fffd}');
                    at += 1;
                }
            }
        }
        rows.finish(self.bytes.len())
    }
}

/// The notice a draft past the cap shows in place of itself.
fn over_notice() -> String {
    format!("draft over {CAP} bytes - ^U clears")
}

/// The cells `ch` takes, a non-ASCII character counted as two: ae has no
/// width table, so it errs wide, which breaks a row early and never late.
fn cells(ch: char) -> usize {
    if ch.is_ascii() { 1 } else { 2 }
}

/// The start of `text` that fits `cells`.
fn clip(text: &str, cells_max: usize) -> String {
    let mut used = 0;
    let fits = |ch: &char| {
        used += cells(*ch);
        used <= cells_max
    };
    text.chars().take_while(fits).collect()
}

/// How a shown unit sits in a row break: an ordinary character, or the first
/// or a later character of an attachment label, which a row never breaks inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glue {
    Plain,
    Head,
    Tail,
}

/// A draft being laid out in rows of at most `area` cells.
#[derive(Default)]
struct Rows {
    area: usize,
    done: Vec<String>,
    line: String,
    used: usize,
    /// Shown units of the current hard-break segment, with draft byte offsets.
    pending: Vec<(usize, char, Glue)>,
    /// The byte offset the cursor is at.
    cursor: usize,
    /// The row and text before the cursor, once its offset is reached.
    seen: Option<(usize, String)>,
    /// A `\r` is open: a break unless a `\n` follows it at once.
    cr: bool,
}

impl Rows {
    fn new(area: usize, cursor: usize) -> Self {
        Self {
            area,
            cursor,
            ..Self::default()
        }
    }

    fn end_row(&mut self) {
        self.done.push(std::mem::take(&mut self.line));
        self.used = 0;
    }

    fn mark(&mut self, at: usize) {
        if self.seen.is_none() && at >= self.cursor {
            self.seen = Some((self.done.len(), self.line.clone()));
        }
    }

    /// Finalize rows before locating the cursor: an overflowing prefix ends
    /// at its last space, otherwise at its last fitting character; a label
    /// is never split, so a break lands before it, or cuts one that is wider
    /// than a row to the row.
    fn flush(&mut self) {
        let units = std::mem::take(&mut self.pending);
        let mut start = 0;
        while start < units.len() {
            let (mut end, mut used, mut space) = (start, 0, None);
            while end < units.len() && used + cells(units[end].1) <= self.area {
                used += cells(units[end].1);
                if units[end].1 == ' ' && units[end].2 == Glue::Plain {
                    space = Some(end + 1);
                }
                end += 1;
            }
            let mut next = end;
            if end < units.len() {
                end = space.unwrap_or(end);
                next = end;
                if units[end].2 == Glue::Tail {
                    match (start..end).rev().find(|&i| units[i].2 == Glue::Head) {
                        Some(head) if head > start => (end, next) = (head, head),
                        _ => {
                            let rest = (end..units.len()).find(|&i| units[i].2 != Glue::Tail);
                            next = rest.unwrap_or(units.len());
                        }
                    }
                }
            }
            for &(at, shown, _) in &units[start..end] {
                self.mark(at);
                self.line.push(shown);
                self.used += cells(shown);
            }
            start = next;
            if start < units.len() {
                self.end_row();
            }
        }
    }

    /// The label of an attachment atom at byte `at`: one unit run, whole.
    fn atom(&mut self, at: usize, label: &str) {
        for (index, shown) in terminal_text(label).chars().enumerate() {
            let glue = if index == 0 { Glue::Head } else { Glue::Tail };
            self.put(at, shown, shown, glue);
        }
    }

    /// The unit at byte `at`: `orig` as typed, `shown` as drawn. A two-cell one
    /// in a one-cell area is drawn as `?`: no row is wider than its area.
    fn unit(&mut self, at: usize, orig: char, shown: char) {
        self.put(at, orig, shown, Glue::Plain);
    }

    fn put(&mut self, at: usize, orig: char, mut shown: char, glue: Glue) {
        if std::mem::take(&mut self.cr) && orig != '\n' {
            self.end_row();
        }
        match orig {
            '\r' => {
                self.flush();
                self.mark(at);
                self.cr = true;
            }
            '\n' => {
                self.flush();
                self.mark(at);
                self.end_row();
            }
            _ => {
                if shown == '\t' {
                    shown = ' ';
                }
                if cells(shown) > self.area {
                    shown = '?';
                }
                self.pending.push((at, shown, glue));
            }
        }
    }

    /// The rows, the cursor row and its text before it; a cursor at the end of
    /// a full row is on the empty row after it.
    fn finish(mut self, len: usize) -> (Vec<String>, usize, String) {
        self.flush();
        if std::mem::take(&mut self.cr) {
            self.end_row();
        }
        if self.cursor >= len {
            if self.used + 1 > self.area {
                self.end_row();
            }
            self.mark(self.cursor);
        }
        let last = (self.done.len(), self.line.clone());
        self.done.push(self.line);
        let (row, before) = self.seen.unwrap_or(last);
        (self.done, row, before)
    }
}

/// The rows of a layout that are shown: `start..end`, a marker row each side.
struct Window {
    start: usize,
    end: usize,
    above: bool,
    below: bool,
}

/// Which of `total` rows `cap` shows, the cursor's among them. The tail when
/// it holds the cursor, else the rows around it; a marker costs a row and
/// needs a cap of three, below which the cursor row is shown with what fits.
fn window(total: usize, cursor: usize, cap: usize) -> Window {
    let plain = |start: usize, end: usize| Window {
        start,
        end,
        above: false,
        below: false,
    };
    if total <= cap {
        return plain(0, total);
    }
    if cap < 3 {
        let start = (cursor + 1).saturating_sub(cap);
        return plain(start, start + cap);
    }
    let tail = total - (cap - 1);
    if cursor >= tail {
        return Window {
            above: true,
            ..plain(tail, total)
        };
    }
    let budget = cap - 2;
    let start = cursor.saturating_sub(budget / 2);
    if start == 0 {
        return Window {
            below: true,
            ..plain(0, cap - 1)
        };
    }
    Window {
        above: true,
        below: true,
        ..plain(start, start + budget)
    }
}

/// The terminal's size in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: usize,
    pub height: usize,
}

impl Size {
    /// Assumed while tmux does not say.
    pub const FALLBACK: Self = Self {
        width: 80,
        height: 24,
    };
}

/// The composer as the screen shows it, wrapped for one [`Size`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// Every row, the prompt or its indent included.
    pub rows: Vec<String>,
    /// The draft rows, excluding elision markers and the over-cap notice.
    pub text_rows: std::ops::Range<usize>,
    /// The row the cursor is on.
    pub cursor_row: usize,
    /// That row up to the cursor.
    pub before: String,
    /// The prompt as drawn on the first row: where a screen read back starts.
    pub anchor: String,
}

/// The chat prints this list. The app opens the matching settings tab.
pub(crate) const HELP: &str = "commands: @<seat> text · /open <agent> · /close [id] · /retry <id> · /board [backlog] · /more <n> · /quit · !<command>";

/// What `/board` answers when an operand other than `backlog` follows it.
const BOARD_OPERAND: &str = "refused: /board takes no argument but backlog";
#[cfg(test)]
#[path = "deskbl_cmd_spec.rs"]
mod deskbl_cmd_spec;

/// What one entered line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// List the commands of this input.
    Help,
    Ask {
        seat: String,
        body: String,
    },
    Close(Option<String>),
    /// Select the pane of the seat by this name, in this chat's session.
    Open(String),
    /// Print the folded turn with this fold number whole.
    More(String),
    /// Print this session's board, read now.
    Board,
    /// `/board backlog`: print this session's backlog, read now.
    BoardBacklog,
    /// `/board` with an operand other than `backlog`: answered with one line, and the entry is
    /// not kept, for a command that only reads has nothing to lose.
    BoardOperand,
    /// Run this line, the human's own command, outside the session.
    Shell(String),
    /// `/quit`: leave, once the waiting messages allow it.
    Quit,
    /// `/retry <id>`: try a paused waiting message again.
    Retry(String),
    Refused(String),
}

/// Read one entered line. `@<seat> <body>` asks that lead-pair seat, its body
/// literal whatever it begins with; `!<command>` runs that one line as the
/// human's own command; a bare `/close` withdraws this console's
/// newest open ask, `/close <id>` a named one, `/open <agent>` selects that
/// seat's pane without a word to it, a bare `/board` prints this session's
/// board, and any other bare `/word` is refused, so only a seat prefix carries a slash or a `!` to a seat; anything
/// else asks `pair[0]`, the main seat.
#[must_use]
pub fn command(raw: &[u8], pair: &[String]) -> Command {
    command_to(raw, pair, pair.first().map_or("", String::as_str))
}

/// [`command`] with an unprefixed line asking `speaker`, the seat last addressed.
#[must_use]
pub fn command_to(raw: &[u8], pair: &[String], speaker: &str) -> Command {
    let Ok(text) = std::str::from_utf8(raw) else {
        return Command::Refused("the line is not UTF-8".to_owned());
    };
    if let Some(routed) = text.strip_prefix('@') {
        let (seat, body) = routed
            .split_once(char::is_whitespace)
            .unwrap_or((routed, ""));
        if seat.contains(':') {
            let why = format!("@{seat} names another session; this chat asks its own lead pair");
            return Command::Refused(why);
        }
        if !pair.iter().any(|name| name == seat) {
            let why = format!("@{seat} is not a lead-pair seat");
            if crate::config::is_agent_name(seat) {
                return Command::Refused(format!("{why}; /open {seat} opens a worker's pane"));
            }
            return Command::Refused(why);
        }
        return ask(seat, body);
    }
    if let Some(rest) = text.strip_prefix('!') {
        return shell(rest);
    }
    if text.starts_with('/') {
        let mut words = text.split_whitespace();
        let word = words.next().unwrap_or(text);
        return match (word, words.collect::<Vec<_>>().as_slice()) {
            ("/help", []) => Command::Help,
            ("/close", []) => Command::Close(None),
            ("/close", [id]) => Command::Close(Some((*id).to_owned())),
            ("/close", _) => Command::Refused("/close takes at most one request id".to_owned()),
            ("/quit", []) => Command::Quit,
            ("/quit", _) => Command::Refused("/quit takes no argument".to_owned()),
            ("/retry", [id]) => Command::Retry((*id).to_owned()),
            ("/retry", _) => Command::Refused("/retry takes one message id".to_owned()),
            ("/open", [name]) if name.contains(':') => Command::Refused(format!(
                "/open {name} names another session; this chat opens its own seats"
            )),
            ("/open", [name]) if crate::config::is_agent_name(name) => {
                Command::Open((*name).to_owned())
            }
            ("/open", _) => Command::Refused("/open takes one agent name".to_owned()),
            ("/more", [number])
                if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
            {
                Command::More((*number).to_owned())
            }
            ("/more", _) => Command::Refused("/more takes one fold number".to_owned()),
            ("/board", []) => Command::Board,
            ("/board", ["backlog"]) => Command::BoardBacklog,
            ("/board", _) => Command::BoardOperand,
            _ => Command::Refused(format!(
                "unknown command {word}; /help lists the commands; to send it, name a seat: @{speaker} {word} \
                 (a line starting with ! the same way)"
            )),
        };
    }
    ask(speaker, text)
}

/// `!<rest>`: one line to run. A control character refuses BEFORE the trim,
/// so a line break at either end cannot be trimmed away into a second line.
fn shell(rest: &str) -> Command {
    if rest.chars().any(|ch| ch.is_control() && ch != '\t') {
        return Command::Refused("! runs one line, without control characters".to_owned());
    }
    match rest.trim() {
        "" => Command::Refused("nothing to run after !".to_owned()),
        line => Command::Shell(line.to_owned()),
    }
}

fn ask(seat: &str, body: &str) -> Command {
    if body.trim().is_empty() {
        return Command::Refused(format!("nothing to ask @{seat}"));
    }
    Command::Ask {
        seat: seat.to_owned(),
        body: body.to_owned(),
    }
}

/// One reading of whether this console owns its session's input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    Owner,
    NotOwner(String),
    Unknown,
}

/// What the console does next, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    ImagePaste,
    /// Copy the draft's display text to the clipboard.
    Copy(String),
    /// Remove the claimed record; the offer stays pending until acknowledged.
    DiscardDraft,
    /// Bracketed paste on or off, written before the line that announces it.
    Paste(bool),
    Print(String),
    /// Lane text whose header, body and outcome keep their line breaks.
    Lane(String),
    /// Lane text a dressed console has already neutralised and coloured.
    Styled(Styled),
    /// Submit `raw`, the entered bytes, as an ask of `seat`.
    Ask {
        raw: Vec<u8>,
        seat: String,
        body: String,
    },
    /// Send this draft to the orchestrator, with the original for refusal.
    Redirect {
        raw: Vec<u8>,
        body: String,
    },
    /// Withdraw this console's ask: the named one, or the newest open one.
    Close(Option<String>),
    /// Select this seat's pane, as the chat's last settled read named it.
    Open(SeatRef),
    /// Print the folded turn with this fold number whole.
    More(String),
    /// Print the board of this session, read now.
    Board,
    /// Print the backlog of this session, read now.
    BoardBacklog,
    /// Run `line`, entered as `raw`: refused, `raw` goes back to the composer.
    Shell {
        raw: Vec<u8>,
        line: String,
    },
    /// `/quit`: leave once the waiting messages allow it.
    Quit,
    /// `/retry <id>` of a paused waiting message.
    Retry(String),
    /// The human's answer to a `/retry` confirmation of message `id`.
    Confirm {
        id: String,
        yes: bool,
    },
}

/// The console's input as a step machine. It composes asks only while it owns
/// the session's input, and then only keys whose first byte was read after it
/// took ownership: nothing typed at a read-only console — queued, or split
/// across that moment — is ever sent. A read-only console composes for
/// `/open` alone, and promotion drops that draft.
#[derive(Debug, Default)]
pub struct Input {
    pair: Vec<String>,
    /// The seat an unprefixed line asks: where `pair` last had an `@seat` ask
    /// go, main until then. Process memory only.
    speaker: usize,
    keys: Keys,
    composer: Composer,
    /// Since when this console takes input; `None` while it does not.
    since: Option<Instant>,
    /// The reason last printed for being read-only, so a tick repeats none.
    read_only: Option<String>,
    /// Since when this read-only console composes `/open` lines.
    reading: Option<Instant>,
    /// The seats `/open` may name; `None` until a settled read.
    seats: Option<Vec<SeatRef>>,
    /// The terminal's input has ended.
    closed: bool,
    offer: Option<Offer>,
    /// No key from the read that accepted/discarded an offer may submit.
    spent: Option<Instant>,
    resumed: Option<Instant>,
    target: Option<Target>,
    running: Option<Vec<String>>,
    can_redirect: bool,
    route: Option<RoleRoute>,
    /// The pair seats whose question the chat printed as standing.
    asking: Vec<String>,
    confirmation: Option<Confirmation>,
    redirect: Option<RoleRoute>,
    /// The recovered draft and kept records the composer's words carry.
    provenance: Provenance,
    /// What each line entered as a Send carried, in Enter order, until its
    /// Send takes it: one token per Ask or Redirect, none for a command.
    entered: std::collections::VecDeque<Provenance>,
    /// The paused message whose `/retry` waits for Enter or Esc, armed when.
    retrying: Option<(String, Instant)>,
    /// The waiting rows as this console last printed them.
    shown: Vec<super::waiting::RowView>,
    /// What a quit said last while this console stays.
    staying: Option<String>,
    /// A quit lets this console leave.
    leaving: bool,
    /// Until when a verified Send looks for the next recovered draft to offer.
    reoffer: Option<Instant>,
    /// The quiet waiting line this console printed last.
    pub(crate) quiet: Option<String>,
    /// When the next kept line was asked for: a discard, or an empty Enter.
    pub(crate) kept_wanted: Option<Instant>,
}

#[derive(Debug)]
struct Confirmation {
    facts: Option<(Vec<u8>, String, Option<u64>)>,
    at: Instant,
    unpainted: bool,
    can_redirect: bool,
    route: Option<RoleRoute>,
}

#[derive(Debug)]
pub(crate) struct Choice {
    pub facts: (Vec<u8>, String, Option<u64>),
    pub warning: Option<String>,
}

/// Why a one-character `answer` to `seat` asks first: another of `asking`, the
/// seats whose question stands, may be the one the person answers.
pub(crate) fn other_asks(asking: &[String], seat: &str, answer: &str) -> Option<String> {
    if !matches!(answer.as_bytes(), [byte] if byte.is_ascii_alphanumeric()) {
        return None;
    }
    let other = asking.iter().find(|name| *name != seat)?;
    Some(format!(
        "{other} is asking. Enter sends {answer} to {seat}, Esc keeps the text; \
         @{other} {answer} answers {other}"
    ))
}

#[derive(Debug)]
struct Offer {
    words: &'static str,
    bytes: Vec<u8>,
    how: String,
    at: Instant,
    /// The claim of the orphan offered, consumed by its verified Send.
    claim: Option<crate::store::Claim>,
}

const OFFER: &str =
    "kept line from an earlier window; may already have been sent · Enter restores · Esc discards";
/// The offer of a line ae can prove was queued and never typed.
const QUEUED_OFFER: &str = "queued, never sent · Enter restores · Esc discards";

/// The quiet line for `count` kept lines no window holds, `behind` an offer.
pub(crate) fn waiting_words(count: usize, behind: bool) -> Option<String> {
    Some(match (count, behind) {
        (0, _) => return None,
        (1, false) => "1 unsent line waits · Enter shows it".to_owned(),
        (_, false) => format!("{count} unsent lines wait · Enter shows the first"),
        (1, true) => "1 more unsent line waits".to_owned(),
        (_, true) => format!("{count} more unsent lines wait"),
    })
}

impl Input {
    /// A read-only input for a lead pair, main seat first.
    #[must_use]
    pub fn new(pair: Vec<String>) -> Self {
        Self {
            pair,
            ..Self::default()
        }
    }

    /// Address this composer to its current session.
    pub fn set_target(&mut self, target: Target) {
        if self.target.as_ref() != Some(&target) {
            self.cancel_confirmation();
            self.target = Some(target);
        }
    }

    pub(super) fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// The last positively running names, or no fleet answer yet.
    pub fn set_running(&mut self, running: Option<Vec<String>>) {
        self.running = running;
    }

    /// Whether an orchestrator redirect can be offered for the next warning.
    pub fn set_redirect(&mut self, available: bool) {
        self.can_redirect = available;
    }

    pub(crate) fn set_route(&mut self, route: Option<RoleRoute>) {
        self.set_redirect(route.is_some());
        self.route = route;
    }

    pub(crate) fn take_redirect(&mut self) -> Option<RoleRoute> {
        self.redirect.take()
    }

    pub(crate) fn cancel_confirmation(&mut self) {
        self.confirmation = None;
    }

    pub(crate) fn confirming(&self) -> bool {
        self.confirmation.is_some()
    }

    pub(crate) fn warning_unpainted(&self) -> bool {
        self.confirmation
            .as_ref()
            .is_some_and(|guard| guard.unpainted)
    }

    pub(crate) fn warning_painted(&mut self, at: Instant) {
        if let Some(guard) = &mut self.confirmation
            && guard.unpainted
        {
            guard.unpainted = false;
            guard.at = at;
        }
    }

    /// An armed choice takes Esc before either surface's normal Esc action.
    pub(crate) fn takes_escape(&self) -> bool {
        self.offering() || self.confirmation.is_some() || self.retrying.is_some()
    }

    pub(crate) fn sight(&self) -> Option<&(String, Vec<u64>)> {
        self.composer.sight.as_ref()
    }

    pub(crate) fn remember(&mut self, sight: Option<(String, Vec<u64>)>) {
        self.composer.sight = sight.filter(|_| !self.offering());
    }

    fn warn(&mut self, key: &Key, choice: Option<Choice>) -> Option<Effect> {
        let armed = self.confirmation.as_ref();
        if armed.is_some_and(|guard| guard.facts.as_ref() == choice.as_ref().map(|c| &c.facts))
            || (armed.is_none() && *key == Key::Redirect)
        {
            return None;
        }
        let (facts, challenge) = choice.map_or((None, None), |c| (Some(c.facts), c.warning));
        let challenge = challenge.or_else(|| self.asking_warning());
        let can_redirect = challenge.is_none() && self.can_redirect;
        let warning = challenge.or_else(|| self.name_warning())?;
        self.confirmation = Some(Confirmation {
            facts,
            at: Instant::now(),
            unpainted: true,
            can_redirect,
            route: self.route.clone(),
        });
        Some(Effect::Print(warning))
    }

    /// The pair seats whose question stands: [`other_asks`] reads them on Enter.
    pub(super) fn set_asking(&mut self, asking: Vec<String>) {
        self.asking = asking;
    }

    fn asking_warning(&self) -> Option<String> {
        let raw = self.composer.resolved();
        match command_to(&raw, &self.pair, self.speaker()) {
            Command::Ask { seat, body } if !raw.starts_with(b"@") => {
                other_asks(&self.asking, &seat, body.trim())
            }
            _ => None,
        }
    }

    /// The human's ask text, with opaque attachment atoms left out. After
    /// finding a token, check that ordinary command parsing would send it.
    fn name_warning(&self) -> Option<String> {
        let target = self.target.as_ref()?;
        if target.orchestrator() || self.composer.over {
            return None;
        }
        let mut text = String::with_capacity(self.composer.bytes.len());
        for (start, end, slot) in parts(&self.composer.bytes) {
            if slot.is_some() {
                text.push(' ');
            } else {
                text.push_str(std::str::from_utf8(&self.composer.bytes[start..end]).ok()?);
            }
        }
        let body = if text.starts_with('@') {
            text.split_once(char::is_whitespace)?.1
        } else {
            &text
        };
        let token = target::suspect(body, target, self.running.as_deref())?;
        if !matches!(
            command_to(&self.composer.resolved(), &self.pair, self.speaker()),
            Command::Ask { .. }
        ) {
            return None;
        }
        Some(target::warning(token, target, self.can_redirect))
    }

    fn redirect(&mut self) -> Option<Effect> {
        let guard = self.confirmation.take_if(|guard| guard.can_redirect)?;
        let Some(Entered::Line(raw)) = self.composer.key(Key::Enter) else {
            return None;
        };
        let Command::Ask { body, .. } = command_to(&raw, &self.pair, self.speaker()) else {
            self.composer.put_back(&raw);
            return None;
        };
        let carried = std::mem::take(&mut self.provenance);
        self.entered.push_back(carried);
        self.redirect = guard.route;
        Some(Effect::Redirect { raw, body })
    }

    /// The seats `/open` names: the roster of the chat's last SETTLED read,
    /// replaced whole by each one.
    pub fn set_seats(&mut self, seats: Vec<SeatRef>) {
        self.seats = Some(seats);
    }

    /// A fresh ownership `reading`, completed at `now`. Only a positive one
    /// promotes, an unknown one changes nothing, and a change drops the draft.
    pub fn tick(&mut self, reading: Reading, now: Instant) -> Vec<Effect> {
        if self.closed {
            return Vec::new();
        }
        match reading {
            Reading::Owner if self.since.is_none() => {
                self.cancel_confirmation();
                (self.since, self.reading) = (Some(now), None);
                self.composer = self.composer.vacated();
                self.provenance = Provenance::default();
                let mut effects = vec![Effect::Paste(true)];
                if self.read_only.take().is_some() {
                    effects.push(Effect::Print("accepting input".to_owned()));
                }
                effects
            }
            Reading::NotOwner(why) if self.read_only.as_ref() != Some(&why) => {
                self.cancel_confirmation();
                (self.since, self.reading) = (None, Some(now));
                self.composer = self.composer.vacated();
                self.provenance = Provenance::default();
                let line = format!("read-only: {why} - prefix h opens it");
                self.read_only = Some(why);
                vec![Effect::Paste(false), Effect::Print(line)]
            }
            _ => Vec::new(),
        }
    }

    /// The kept `draft` put back in the composer, literally, and the line saying
    /// it may already be sent: no byte of it is read as a command until a fresh
    /// Enter, and a console that takes no input restores nothing.
    pub fn restore(&mut self, draft: Draft) -> Vec<Effect> {
        self.restore_for(draft, "(prefix H)")
    }

    /// [`Input::restore`] naming `how` the seats' panes are checked, for a
    /// console where the chat's own key does not reach them.
    pub fn restore_for(&mut self, draft: Draft, how: &str) -> Vec<Effect> {
        if self.since.is_none() {
            return Vec::new();
        }
        let said = match draft {
            Draft::Nothing => return Vec::new(),
            Draft::Offer(bytes) => {
                self.offer = Some(Offer {
                    words: OFFER,
                    bytes,
                    how: how.to_owned(),
                    at: Instant::now(),
                    claim: None,
                });
                OFFER.to_owned()
            }
            Draft::Kept(bytes) => {
                self.composer.restore(&bytes);
                self.provenance.kept = Some(self.composer.resolved());
                let seats = self.pair.join(", ");
                format!("Kept line, maybe already sent: check {seats} panes {how} before Enter")
            }
            Draft::Refused(why) => format!("refused: {why}"),
        };
        vec![Effect::Print(said)]
    }

    /// Keep a recovered line tied to its writer after a proven session rename.
    pub(crate) fn follow_draft(&mut self, old: &str, new: &std::path::Path) {
        let offered = self.offer.as_mut().and_then(|offer| offer.claim.as_mut());
        for claim in offered.into_iter().chain(self.provenance.claim.as_mut()) {
            if let Some(dir) = claim.record.parent()
                && dir.parent() == new.parent()
                && dir.file_name().and_then(|name| name.to_str()) == Some(old)
                && let Some(file) = claim.record.file_name()
            {
                claim.record = new.join(file);
            }
        }
    }

    /// An orphan's `claim`, offered: Enter fills the composer with its bytes
    /// and its claim, Esc discards it.
    pub(crate) fn offer_claim(&mut self, claim: crate::store::Claim, how: &str) -> Vec<Effect> {
        if self.since.is_none() {
            return Vec::new();
        }
        let words = if super::submit::never_typed(&claim) {
            QUEUED_OFFER
        } else if how.is_empty() {
            "unsent text from an earlier window · Enter restores · Esc discards"
        } else {
            OFFER
        };
        self.offer = Some(Offer {
            words,
            bytes: claim.bytes.clone(),
            how: how.to_owned(),
            at: Instant::now(),
            claim: Some(claim),
        });
        vec![Effect::Print(words.to_owned())]
    }

    /// What a taken input found: a claim is offered, a kept line restored.
    pub(crate) fn restore_found(&mut self, found: super::submit::Found, how: &str) -> Vec<Effect> {
        match found {
            super::submit::Found::Unsent(claim) => self.offer_claim(claim, ""),
            super::submit::Found::Claimed(claim) => self.offer_claim(claim, how),
            super::submit::Found::Draft(draft) => self.restore_for(draft, how),
            super::submit::Found::Restored(claim) => {
                if self.since.is_none() {
                    return Vec::new();
                }
                let line = claim.bytes.clone();
                self.provenance.claim = Some(claim);
                self.restore_for(super::submit::Draft::Kept(line), how)
            }
            super::submit::Found::Own(record, line) => {
                if self.since.is_none() {
                    return Vec::new();
                }
                if !self.provenance.supersedes.contains(&record) {
                    self.provenance.supersedes.push(record);
                }
                self.restore_for(super::submit::Draft::Kept(line), how)
            }
        }
    }

    /// What the line just entered carried: empty when it carried nothing.
    pub(crate) fn take_entered(&mut self) -> Provenance {
        self.entered.pop_front().unwrap_or_default()
    }

    /// A Send's words back in the composer, ahead of anything typed since,
    /// with the records and the claim they carry.
    pub(crate) fn give_back(&mut self, raw: &[u8], carried: Provenance) {
        let alone = self.composer.bytes.is_empty();
        self.put_back(raw);
        self.provenance.supersedes.extend(carried.supersedes);
        if carried.claim.is_some() {
            self.provenance.claim = carried.claim;
        }
        // Only the caller knows what a record holds: a refused edit holds none.
        if alone {
            self.provenance.kept = carried.kept;
        }
    }

    /// Whether the composer holds just what a record already keeps.
    pub(crate) fn draft_on_disk(&self) -> bool {
        self.provenance.kept.as_deref() == Some(self.composer.resolved().as_slice())
    }

    pub(crate) fn plain_draft(&self) -> bool {
        self.provenance.claim.is_none() && self.provenance.supersedes.is_empty()
    }

    pub(crate) fn empty_or_shell(&self) -> bool {
        self.composer.bytes.is_empty() || self.composer.bytes.starts_with(b"!")
    }

    /// Whether the composer is empty, offers nothing and carries nothing: only
    /// then may a quit keep an unsaved line in its record.
    pub(crate) fn composer_free(&self) -> bool {
        self.draft().is_empty()
            && !self.offering()
            && self.provenance.claim.is_none()
            && self.provenance.supersedes.is_empty()
            && self.entered.is_empty()
    }

    /// Arm the `/retry` confirmation of `id`: the next Enter confirms it, any
    /// other key keeps the message paused.
    pub(crate) fn arm_retry(&mut self, id: String) {
        self.retrying = Some((id, Instant::now()));
    }

    /// The rows of `rows` that differ from those last shown; `rows` are shown now.
    pub(crate) fn rows_changed(
        &mut self,
        rows: Vec<super::waiting::RowView>,
    ) -> Vec<super::waiting::RowView> {
        let changed = rows
            .iter()
            .filter(|row| !self.shown.contains(row))
            .cloned()
            .collect();
        self.shown = rows;
        changed
    }

    /// `words` when a quit says something new while this console stays.
    pub(crate) fn stay(&mut self, words: String) -> Option<String> {
        if self.staying.as_ref() == Some(&words) {
            return None;
        }
        self.staying = Some(words.clone());
        Some(words)
    }

    /// The quit lets this console leave.
    pub(crate) fn leave(&mut self) {
        self.leaving = true;
    }

    /// Whether a quit lets this console leave.
    pub(crate) fn leaving(&self) -> bool {
        self.leaving
    }

    /// Look for the next recovered draft to offer until `until`.
    pub(crate) fn look_for_offer(&mut self, until: Instant) {
        self.reoffer = Some(until);
    }

    /// Whether to look for the next recovered draft at `now`: while looking,
    /// on an owner's empty composer with nothing offered.
    pub(crate) fn offer_due(&mut self, now: Instant) -> bool {
        match self.reoffer {
            Some(until) if now > until => {
                self.reoffer = None;
                false
            }
            Some(_) => {
                self.since.is_some() && self.offer.is_none() && self.composer.bytes.is_empty()
            }
            None => false,
        }
    }

    /// Whether a verified Send still looks for the next recovered draft.
    pub(crate) fn looking_for_offer(&self) -> bool {
        self.reoffer.is_some()
    }

    /// The next recovered draft was found, or none is left.
    pub(crate) fn offer_found(&mut self) {
        self.reoffer = None;
    }

    /// Re-entry presents the same claim, never discovering a second orphan.
    pub(crate) fn reoffer(&mut self) -> Vec<Effect> {
        let Some(offer) = &mut self.offer else {
            return Vec::new();
        };
        offer.at = Instant::now();
        vec![Effect::Print(offer.words.to_owned())]
    }

    pub(crate) fn offering(&self) -> bool {
        self.offer.is_some()
    }

    pub(crate) fn discarded(&mut self) {
        self.offer = None;
        self.kept_wanted = Some(Instant::now());
    }

    /// One terminal read, stamped when the read returned.
    pub fn chunk(&mut self, bytes: &[u8], stamp: Instant) -> Vec<Effect> {
        self.chunk_with_clipboard(bytes, stamp, false)
    }

    pub(super) fn chunk_with_clipboard(
        &mut self,
        bytes: &[u8],
        stamp: Instant,
        reading_image: bool,
    ) -> Vec<Effect> {
        let keys = self.keys.feed(bytes, stamp);
        self.keyed_with_clipboard(keys, reading_image, None)
    }

    /// The chat normally consumes Esc sequences without a standalone Esc
    /// action. A pending choice needs the same lone-Esc timeout as the app.
    pub(crate) fn idle(&mut self, now: Instant) -> Vec<Effect> {
        let keys = self.keys.expired(now, self.takes_escape());
        self.keyed(keys)
    }

    /// Keys a caller decoded itself, each with the moment its first byte was
    /// read: the same gate as [`Input::chunk`], so a key read before this
    /// input took ownership is never composed.
    pub fn keyed(&mut self, keys: Vec<(Key, Instant)>) -> Vec<Effect> {
        self.keyed_with_clipboard(keys, false, None)
    }

    fn too_early(&self, key: &Key, origin: Instant) -> bool {
        self.since
            .or(self.reading)
            .is_none_or(|since| origin < since)
            || self.spent.is_some_and(|spent| origin <= spent)
            || (matches!(key, Key::Enter | Key::Redirect)
                && self.resumed.is_some_and(|at| origin <= at))
    }

    /// The caller knows the read bound to this writer. A paste in this batch
    /// also holds later sends, before the caller can start the read.
    pub(crate) fn keyed_with_clipboard(
        &mut self,
        keys: Vec<(Key, Instant)>,
        mut reading_image: bool,
        mut choice: Option<Choice>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        for (key, origin) in keys {
            if self.too_early(&key, origin) {
                continue;
            }
            if let Some(offer) = &self.offer
                && self.since.is_some()
            {
                if origin < offer.at {
                    continue;
                }
                match key {
                    Key::Enter => {
                        if let Some(offer) = self.offer.take() {
                            if offer.how.is_empty() || offer.words == QUEUED_OFFER {
                                self.composer.restore(&offer.bytes);
                            } else {
                                effects
                                    .extend(self.restore_for(Draft::Kept(offer.bytes), &offer.how));
                            }
                            self.provenance.claim = offer.claim;
                            self.provenance.kept = Some(self.composer.resolved());
                        }
                        self.spent = Some(origin);
                    }
                    Key::Escape => {
                        effects.push(Effect::DiscardDraft);
                        self.spent = Some(origin);
                    }
                    _ => {}
                }
                continue;
            }
            if let Some((id, at)) = self.retrying.take() {
                if origin <= at {
                    self.retrying = Some((id, at));
                } else {
                    let yes = key == Key::Enter;
                    effects.push(Effect::Confirm { id, yes });
                    if matches!(key, Key::Enter | Key::Escape) {
                        self.spent = Some(origin);
                        continue;
                    }
                }
            }
            if key == Key::CopyDraft {
                effects.push(Effect::Copy(self.composer.draft_text(false)));
                continue;
            }
            if key == Key::ImagePaste {
                if self.taking() {
                    reading_image = true;
                    effects.push(Effect::ImagePaste);
                }
                continue;
            }
            if reading_image && let Some(warning) = key.during_image_read() {
                effects.push(warning);
                continue;
            }
            if matches!(key, Key::Enter | Key::Escape | Key::Redirect)
                && self
                    .confirmation
                    .as_ref()
                    .is_some_and(|guard| origin <= guard.at)
            {
                continue;
            }
            if key == Key::Escape || key.edits_draft() {
                self.cancel_confirmation();
            }
            if matches!(key, Key::Enter | Key::Redirect)
                && self.since.is_some()
                && !self.composer.over
                && let Some(warning) = self.warn(&key, choice.take())
            {
                effects.push(warning);
                continue;
            }
            match key {
                Key::Redirect => {
                    effects.extend(self.redirect());
                    continue;
                }
                Key::Enter => self.cancel_confirmation(),
                _ => {}
            }
            let entered = match key {
                Key::Pasted(fragment) => {
                    self.composer.paste(&fragment, origin);
                    None
                }
                key => self.composer.key(key),
            };
            effects.extend(self.entered_line(entered));
        }
        effects
    }

    /// What one Enter produced, its provenance token bound to it: a Send
    /// queues the token, words a command put back keep it, anything else
    /// drops it.
    fn entered_line(&mut self, entered: Option<Entered>) -> Option<Effect> {
        let carried = if matches!(entered, Some(Entered::Line(_))) {
            Some(std::mem::take(&mut self.provenance))
        } else {
            if self.composer.bytes.is_empty() {
                self.provenance = Provenance::default();
            }
            None
        };
        let effect = match entered {
            None => return None,
            Some(Entered::Empty) => {
                self.kept_wanted = Some(Instant::now());
                return None;
            }
            Some(Entered::Over) => Effect::Print(format!(
                "refused: the draft is over {CAP} bytes - ^U clears it"
            )),
            Some(Entered::Line(raw)) if self.since.is_none() => self.read_only_line(&raw),
            Some(Entered::Line(raw)) => self.written(raw),
        };
        if let Some(carried) = carried {
            if matches!(effect, Effect::Ask { .. } | Effect::Redirect { .. }) {
                self.entered.push_back(carried);
            } else if !self.composer.bytes.is_empty() {
                self.provenance = carried;
            }
        }
        Some(effect)
    }

    /// What a line entered while this input writes asks for.
    fn written(&mut self, raw: Vec<u8>) -> Effect {
        match command_to(&raw, &self.pair, self.speaker()) {
            Command::Ask { seat, body } => {
                let at = self.pair.iter().position(|name| *name == seat);
                self.speaker = at.filter(|_| raw.starts_with(b"@")).unwrap_or(self.speaker);
                Effect::Ask { raw, seat, body }
            }
            Command::Help => Effect::Print(HELP.to_owned()),
            Command::Close(id) => Effect::Close(id),
            Command::Open(name) => self.open(&name),
            Command::More(number) => Effect::More(number),
            Command::Board => Effect::Board,
            Command::BoardBacklog => Effect::BoardBacklog,
            Command::BoardOperand => Effect::Print(BOARD_OPERAND.to_owned()),
            Command::Shell(line) => Effect::Shell { raw, line },
            Command::Quit => Effect::Quit,
            Command::Retry(id) => Effect::Retry(id),
            Command::Refused(why) => {
                self.composer.put_back(&raw);
                Effect::Print(format!("refused: {why}"))
            }
        }
    }

    fn read_only_line(&mut self, raw: &[u8]) -> Effect {
        match command_to(raw, &self.pair, self.speaker()) {
            Command::Help => Effect::Print(HELP.to_owned()),
            Command::Open(name) => self.open(&name),
            Command::More(number) => Effect::More(number),
            Command::Board => Effect::Board,
            Command::BoardBacklog => Effect::BoardBacklog,
            Command::BoardOperand => Effect::Print(BOARD_OPERAND.to_owned()),
            Command::Refused(why)
                if [&b"/open"[..], b"/more"]
                    .contains(&raw.split(|b| *b == b' ').next().unwrap_or(&[])) =>
            {
                self.composer.put_back(raw);
                Effect::Print(format!("refused: {why}"))
            }
            _ => {
                self.composer.put_back(raw);
                Effect::Print(
                    "refused: read-only: only /open <agent> works here - prefix h opens the owner chat"
                        .to_owned(),
                )
            }
        }
    }

    /// An entry the caller could not carry out, back in the composer ahead of
    /// anything typed since.
    pub fn put_back(&mut self, raw: &[u8]) {
        self.cancel_confirmation();
        self.composer.put_back(raw);
    }

    /// ^C over a draft: the whole draft cleared, kept for [`Key::Yank`]. `false`
    /// when the composer held nothing.
    pub fn clear(&mut self) -> bool {
        self.cancel_confirmation();
        let had = !self.draft().is_empty();
        let _ = self.composer.key(Key::ClearLine);
        self.provenance = Provenance::default();
        had
    }

    /// The draft dropped whole, for an input about to be discarded: its owned
    /// images wait in [`Input::take_released`] for the caller to remove.
    pub fn vacate(&mut self) {
        self.cancel_confirmation();
        self.composer = self.composer.vacated();
        self.provenance = Provenance::default();
    }

    /// `/open name`: the seat of that name in the last settled roster, or why not.
    fn open(&self, name: &str) -> Effect {
        let seat = self
            .seats
            .as_ref()
            .map(|seats| seats.iter().find(|seat| seat.name == name));
        match seat {
            Some(Some(seat)) => Effect::Open(seat.clone()),
            Some(None) => {
                Effect::Print(format!("refused: /open {name}: not a seat of this session"))
            }
            None => Effect::Print(format!("refused: /open {name}: no roster read yet")),
        }
    }

    /// The end of the terminal's input: paste off, the draft dropped, and no
    /// key taken again.
    pub fn closed(&mut self) -> Vec<Effect> {
        self.cancel_confirmation();
        (self.keys, self.composer) = (Keys::default(), self.composer.vacated());
        (self.since, self.reading, self.closed) = (None, None, true);
        let line = "input closed; this chat only reads now".to_owned();
        vec![Effect::Paste(false), Effect::Print(line)]
    }

    /// The seat an unprefixed line asks.
    #[must_use]
    pub fn speaker(&self) -> &str {
        self.pair.get(self.speaker).map_or("", String::as_str)
    }

    /// Whether this console takes input.
    #[must_use]
    pub fn taking(&self) -> bool {
        self.since.is_some()
    }

    pub(crate) fn writer_epoch(&self) -> Option<Instant> {
        self.since
    }

    /// A saved clipboard image as an owned token at the cursor.
    pub(crate) fn image_path(&mut self, path: &str) -> Result<(), String> {
        self.composer.image_path(path)?;
        self.cancel_confirmation();
        Ok(())
    }

    /// The owned files the draft let go of since the last call: the caller removes them.
    pub fn take_released(&mut self) -> Vec<String> {
        self.composer.take_released()
    }

    /// Whether a composer is shown: always for the owner, while a draft is
    /// typed for a read-only console.
    #[must_use]
    pub fn composing(&self) -> bool {
        self.since.is_some() || (self.reading.is_some() && !self.composer.bytes.is_empty())
    }

    /// The prompt. The seat name is the meta's, kept verbatim there, so it is
    /// made inert here.
    fn prompt(&self) -> String {
        if self.since.is_none() {
            return "open> ".to_owned();
        }
        let speaker = terminal_text(self.speaker());
        format!("to {}> ", speaker.replace(['\n', '\t'], " "))
    }

    /// The composer on one line, while it is shown.
    #[must_use]
    pub fn line(&self) -> Option<String> {
        self.composing().then(|| self.composer.line(&self.prompt()))
    }

    /// The composer wrapped for a pane of `size`, while it is shown.
    #[must_use]
    pub fn view(&self, size: Size) -> Option<View> {
        self.composing()
            .then(|| self.composer.view(&self.prompt(), size))
    }

    /// The draft alone, wrapped to `size` with no prompt: for a caller that
    /// draws its own address before it.
    #[must_use]
    pub fn bare_view(&self, size: Size) -> View {
        self.composer.view("", size)
    }

    /// Recall displayed text literally. Even token-shaped words are text.
    pub(crate) fn recall(&mut self, text: &str) {
        self.vacate();
        self.composer.insert(text.as_bytes());
    }

    /// Restore the app's own composer with no delivery claim. Ignore
    /// submissions read before the human could see what came back.
    pub(crate) fn resume_unsent(&mut self, bytes: &[u8]) -> Vec<Effect> {
        self.cancel_confirmation();
        self.composer.restore(bytes);
        self.provenance.kept = Some(self.composer.resolved());
        self.resumed = Some(Instant::now());
        vec![Effect::Print("your unsent text is back".to_owned())]
    }

    /// An accepted offer still lives in the original writer's record.
    pub(crate) fn draft_provenance(&mut self) -> &mut Provenance {
        &mut self.provenance
    }

    /// The app stores an edited uncertain delivery under the original
    /// address when the edit removed its prefix.
    pub(crate) fn saved_bytes(&self) -> Vec<u8> {
        let bytes = self.unsent();
        if bytes.is_empty() || bytes.starts_with(b"!") {
            return Vec::new();
        }
        if !bytes.starts_with(b"@")
            && let Some(claim) = &self.provenance.claim
        {
            let seat = claim
                .bytes
                .split(u8::is_ascii_whitespace)
                .next()
                .unwrap_or_default();
            let seat = if seat.starts_with(b"@") {
                &seat[1..]
            } else {
                self.speaker().as_bytes()
            };
            return [b"@".as_slice(), seat, b" ", &bytes].concat();
        }
        bytes
    }

    /// Whole composer contents in the same form that Enter takes.
    pub(crate) fn unsent(&self) -> Vec<u8> {
        self.composer.resolved()
    }

    /// The draft on one line, made inert.
    #[must_use]
    pub fn draft(&self) -> String {
        self.composer.line("")
    }
}

/// The one line that says what became of an ask of `seat`.
#[must_use]
pub fn outcome_line(outcome: &Outcome, seat: &str) -> String {
    let check = format!("check {seat} pane (prefix H)");
    match outcome {
        Outcome::Sent(_, None) => "sent".to_owned(),
        Outcome::Sent(_, Some(kept)) => format!("sent; {kept}"),
        Outcome::Uncertain(_) => format!("uncertain: {check}"),
        Outcome::Held(_) => crate::deliver::HELD_PASTE.to_owned(),
        Outcome::Steered(_) => {
            format!("held, not resent: it may have landed in {seat}'s running turn; {check}")
        }
        Outcome::NotDelivered(_) => "not delivered".to_owned(),
        Outcome::Unknown(_, said) => unrecorded_line(said, &check),
    }
}

/// The cells of what a delivery said that the line for an unrecorded ask keeps.
const SAID_CELLS: usize = 120;

/// The line for an ask no record shows: what its delivery said, flattened to
/// one clipped printable line, then the doubt.
#[must_use]
pub fn unrecorded_line(said: &str, check: &str) -> String {
    let flat = said.split_whitespace().collect::<Vec<_>>().join(" ");
    let said = crate::event_text::display_cell(&flat, SAID_CELLS);
    if said.is_empty() {
        format!("no record of it; it may have been delivered - {check}")
    } else {
        format!("no record of it ({said}); it may have been delivered - {check}")
    }
}

/// What the last [`paint`] left: where its composer's rows are.
#[derive(Debug, Default)]
pub struct Screen {
    drawn: Option<Drawn>,
    /// How this console draws its composer and the lines it prints.
    style: Style,
}

#[derive(Debug)]
struct Drawn {
    rows: usize,
    /// The rows from the first one down to the one the cursor is on.
    up: usize,
    width: usize,
    anchor: String,
    /// A caption fills its row. The seat prompt can lead into draft text.
    anchor_exact: bool,
}

/// The terminal's screen as tmux has it now, read once after the pane narrowed.
#[derive(Debug)]
pub struct Seen {
    /// The screen row the cursor is on.
    pub cursor_y: usize,
    /// The visible rows, trailing blanks trimmed.
    pub capture: String,
}

impl Screen {
    /// A screen whose paints are drawn in `style`.
    #[must_use]
    pub fn styled(style: Style) -> Self {
        Self { drawn: None, style }
    }

    /// Whether a composer is on the terminal.
    #[must_use]
    pub fn drawn(&self) -> bool {
        self.drawn.is_some()
    }

    /// Whether erasing at `size` needs the screen read: narrowed, prompt findable.
    #[must_use]
    pub fn needs_seen(&self, size: Size) -> bool {
        let narrowed = |drawn: &Drawn| size.width < drawn.width && trusted(&drawn.anchor);
        self.drawn.as_ref().is_some_and(narrowed)
    }

    /// The write that puts the cursor below the composer, for a line to print
    /// after it; nothing when none is drawn.
    pub fn settle(&mut self) -> String {
        let Some(drawn) = self.drawn.take() else {
            return String::new();
        };
        match drawn.rows.saturating_sub(drawn.up + 1) {
            0 => "\r\n".to_owned(),
            below => format!("\x1b[{below}B\r\n"),
        }
    }
}

/// A prompt long and plain enough to tell from draft text on a screen.
fn trusted(anchor: &str) -> bool {
    anchor.is_ascii() && anchor.trim_end().len() >= 4
}

/// The rows from the composer's first row down to the cursor row, read off
/// `seen`: the prompt as the narrower pane split it, the nearest one at or
/// above the cursor; none means the top is in tmux's history. `None` when the
/// prompt is not [`trusted`].
fn anchor_up(seen: &Seen, anchor: &str, width: usize, exact: bool) -> Option<usize> {
    if !trusted(anchor) {
        return None;
    }
    let pieces: Vec<&str> = anchor
        .as_bytes()
        .chunks(width.max(1))
        .filter_map(|piece| std::str::from_utf8(piece).ok())
        .map(str::trim_end)
        .collect();
    let rows: Vec<&str> = seen.capture.lines().map(str::trim_end).collect();
    let last = pieces.len() - 1;
    let matches = |top: &usize| {
        let at = |piece: usize| rows.get(top + piece).copied().unwrap_or_default();
        let whole = pieces[..last].iter().enumerate();
        let tail = at(last);
        whole.into_iter().all(|(piece, text)| at(piece) == *text)
            && if exact {
                tail == pieces[last]
            } else {
                tail.starts_with(pieces[last])
            }
    };
    let top = seen.cursor_y.checked_sub(last);
    let found = top.and_then(|top| (0..=top).rev().find(matches));
    Some(found.map_or(seen.cursor_y, |top| seen.cursor_y - top))
}

/// The write that takes the last draw away: up to its first row, then clear
/// to the end of the screen. Tmux splits a row a narrowed pane cannot hold,
/// so then the way up is read off the screen, else it is as drawn.
fn erase(drawn: &Drawn, size: Size, seen: Option<&Seen>) -> String {
    let read = seen.filter(|_| size.width < drawn.width);
    let up = read
        .and_then(|seen| anchor_up(seen, &drawn.anchor, size.width, drawn.anchor_exact))
        .unwrap_or(drawn.up);
    match up {
        0 => "\r\x1b[J".to_owned(),
        rise => format!("\x1b[{rise}A\r\x1b[J"),
    }
}

/// The composer's rows, made to exist first by a newline each, which scrolls a
/// composer at the screen's foot, so the cursor saved on its row stays true.
fn draw(view: &View, style: &Style, caption: Option<&(String, bool)>) -> String {
    let rows = view.rows.len() + usize::from(caption.is_some());
    let below = rows.saturating_sub(1);
    let mut out = String::from(DRAW_OPEN);
    if below > 0 {
        out.extend(["\n".repeat(below), format!("\x1b[{below}A")]);
    }
    out.push('\r');
    if let Some((words, orchestrator)) = caption {
        out.push_str(&style.target(words, *orchestrator));
        out.push_str("\r\n");
    }
    for (at, row) in view.rows.iter().enumerate() {
        // The prompt leads the first row; dressed, it wears the human's hue.
        let dress = |piece: &str| match piece.strip_prefix(view.anchor.as_str()) {
            Some(rest) if at == 0 && !view.anchor.is_empty() => {
                format!("{}{rest}", style.human(&view.anchor))
            }
            _ => piece.to_owned(),
        };
        if at == view.cursor_row {
            let (head, tail) = row.split_at_checked(view.before.len()).unwrap_or((row, ""));
            out.extend([dress(head).as_str(), "\x1b7", tail]);
        } else {
            out.push_str(&dress(row));
        }
        if at + 1 < view.rows.len() {
            out.push_str("\r\n");
        }
    }
    out.extend(["\x1b8", DRAW_CLOSE]);
    out
}

/// One write: the last composer taken away, `text`, each paste switch and
/// printed line in order, then `view` drawn when there is one. `seen` is the
/// screen read after the pane narrowed.
#[must_use]
pub fn paint(
    screen: &mut Screen,
    text: &str,
    effects: &[Effect],
    view: Option<&View>,
    size: Size,
    seen: Option<&Seen>,
) -> String {
    paint_target(screen, text, effects, view, size, seen, None)
}

pub(super) fn paint_target(
    screen: &mut Screen,
    text: &str,
    effects: &[Effect],
    view: Option<&View>,
    size: Size,
    seen: Option<&Seen>,
    target: Option<&Target>,
) -> String {
    let mut out = match screen.drawn.take() {
        Some(drawn) => erase(&drawn, size, seen),
        None if !text.is_empty() || !effects.is_empty() => "\r\x1b[K".to_owned(),
        None => String::new(),
    };
    out.push_str(text);
    for effect in effects {
        match effect {
            Effect::Paste(on) => out.push_str(if *on { PASTE_ON } else { PASTE_OFF }),
            Effect::Lane(text) => out.push_str(&terminal_text(text)),
            Effect::Styled(text) => out.push_str(text.as_str()),
            Effect::Print(said) => {
                out.push_str(&screen.style.status(&said.replace(['\n', '\t'], " ")));
                out.push('\n');
            }
            // The console acts on these before it paints; nothing is drawn.
            Effect::Ask { .. }
            | Effect::Redirect { .. }
            | Effect::DiscardDraft
            | Effect::Close(_)
            | Effect::Open(_)
            | Effect::More(_)
            | Effect::Board
            | Effect::BoardBacklog
            | Effect::Copy(_)
            | Effect::Shell { .. }
            | Effect::Quit
            | Effect::Retry(_)
            | Effect::Confirm { .. }
            | Effect::ImagePaste => {}
        }
    }
    if let Some(view) = view {
        let caption = target.filter(|_| size.height >= 2).map(|target| {
            (
                clip(&target::label(target), size.width),
                target.orchestrator(),
            )
        });
        out.push_str(&draw(view, &screen.style, caption.as_ref()));
        let extra = usize::from(caption.is_some());
        screen.drawn = Some(Drawn {
            rows: view.rows.len() + extra,
            up: view.cursor_row + extra,
            width: size.width,
            anchor_exact: caption.is_some(),
            anchor: caption.map_or_else(|| view.anchor.clone(), |(words, _)| words),
        });
    }
    out
}

#[cfg(test)]
mod board_backlog_tests;

#[cfg(test)]
mod imgtoken_spec;

#[cfg(test)]
mod inputfeed_spec;

#[cfg(test)]
mod chattarget_spec;

#[cfg(test)]
mod composercopy_spec;

#[cfg(test)]
mod tests {
    use super::{
        CAP, Command, Composer, Draft, Effect, Entered, Hold, Input, Key, Keys, Opened, Outcome,
        PASTE_END, PASTE_START, Reading, Screen, Seen, Size, View, anchor_up, command, command_to,
        draw, opened, outcome_line, paint, paste_hold, spelled, typed, window,
    };
    use std::time::{Duration, Instant};

    const WHY: &str = "input owned by window @2";

    #[test]
    fn a_pending_offer_cannot_be_accepted_at_a_read_only_chat() {
        let mut input = Input::new(vec!["lead".to_owned()]);
        let _ = input.tick(Reading::Owner, Instant::now());
        let _ = input.restore(Draft::Offer(b"kept".to_vec()));
        let _ = input.tick(Reading::NotOwner(WHY.to_owned()), Instant::now());
        assert!(input.keyed(vec![(Key::Escape, Instant::now())]).is_empty());
        assert!(input.chunk(b"\r", Instant::now()).is_empty());
        assert_eq!(
            input.chunk(b"/more 1\r", Instant::now()),
            [Effect::More("1".to_owned())]
        );
        assert!(input.offering(), "read-only Enter cannot waive consent");
        let _ = input.tick(Reading::Owner, Instant::now());
        assert!(!input.reoffer().is_empty());
        assert!(input.draft().is_empty());
        let filled = input.chunk(b"\r", Instant::now());
        assert!(
            matches!(filled.as_slice(), [Effect::Print(line)] if line.contains("maybe already sent"))
        );
        assert_eq!(input.draft(), "kept");
    }

    #[test]
    fn offer_acceptance_spends_its_entire_read_and_discard_waits_for_ack() {
        let mut input = Input::new(vec!["lead".to_owned()]);
        let _ = input.tick(Reading::Owner, Instant::now());
        let acquiring = Instant::now();
        let _ = input.restore(Draft::Offer(b"kept".to_vec()));
        assert!(input.chunk(b"\r", acquiring).is_empty());
        let filled = input.chunk(b"\r\rmore\r", Instant::now());
        assert!(matches!(filled.as_slice(), [Effect::Print(_)]));
        assert_eq!(
            input.draft(),
            "kept",
            "the rest of that read neither edits nor sends"
        );
        assert!(matches!(
            input.chunk(b"\r", Instant::now()).as_slice(),
            [Effect::Ask { .. }]
        ));
        let _ = input.restore(Draft::Offer(b"another".to_vec()));
        assert_eq!(
            input.keyed(vec![(Key::Escape, Instant::now())]),
            [Effect::DiscardDraft]
        );
        assert!(
            input.offering(),
            "failed storage acknowledgement keeps the offer"
        );
        assert!(!input.reoffer().is_empty());
        input.discarded();
        assert!(!input.offering());
        assert!(input.draft().is_empty());
    }

    fn size(width: usize, height: usize) -> Size {
        Size { width, height }
    }

    fn drafted(bytes: &[u8]) -> Composer {
        let mut composer = Composer::default();
        let _ = composer.key(Key::Text(bytes.to_vec()));
        composer
    }

    #[test]
    fn image_paths_space_neighbours_keep_the_cursor_and_refuse_without_wedging() {
        for (draft, cursor, expected, after) in [
            ("", 0, "[Image #1]", "[Image #1]!"),
            ("ab", 1, "a [Image #1] b", "a [Image #1] !b"),
            ("a b", 2, "a [Image #1] b", "a [Image #1] !b"),
            ("a\nb", 2, "a [Image #1] b", "a [Image #1] !b"),
            ("a\nb", 1, "a [Image #1] b", "a [Image #1]! b"),
            ("a", 1, "a [Image #1]", "a [Image #1]!"),
            ("a", 0, "[Image #1] a", "[Image #1] !a"),
        ] {
            let mut c = drafted(draft.as_bytes());
            c.cursor = cursor;
            c.image_path("/img.png").unwrap();
            assert_eq!(c.line(""), expected);
            c.key(Key::Text(b"!".to_vec()));
            assert_eq!(c.line(""), after, "draft {draft:?}, cursor {cursor}");
            let Some(super::Entered::Line(raw)) = c.key(Key::Enter) else {
                panic!("image line must resolve");
            };
            assert!(
                String::from_utf8(raw)
                    .unwrap()
                    .contains("[Image #1: \"/img.png\"]")
            );
        }
        let mut c = drafted(&vec![b'x'; CAP - 1]);
        let saved = (c.bytes.clone(), c.cursor);
        assert!(c.image_path("/img.png").is_err());
        assert_eq!((c.bytes.clone(), c.cursor), saved);
        assert!(!c.over);
        c.key(Key::Text(vec![b'y']));
        assert_eq!(
            c.key(Key::Enter),
            Some(Entered::Line([vec![b'x'; CAP - 1], vec![b'y']].concat()))
        );
    }

    #[test]
    fn image_paste_decodes_both_modes_across_reads_but_is_literal_in_a_paste() {
        let at = Instant::now();
        for (mut keys, literal) in [
            (Keys::default(), Key::Text(vec![0x16])),
            (Keys::app(), Key::Pasted(vec![0x16])),
        ] {
            assert_eq!(keys.feed(b"a", at), [(Key::Text(vec![b'a']), at)]);
            assert_eq!(keys.feed(b"\x16", at), [(Key::ImagePaste, at)]);
            let mut got = Vec::new();
            for byte in b"\x1b[200~\x16\x1b[201~" {
                got.extend(keys.feed(&[*byte], at));
            }
            assert_eq!(got, [(literal, at)]);
        }
        let mut input = Input::new(vec!["lead".to_owned()]);
        input.tick(Reading::NotOwner("elsewhere".to_owned()), at);
        assert!(input.chunk(b"\x16", at).is_empty());
        input.tick(Reading::Owner, at);
        assert_eq!(input.chunk(b"\x16", at), [Effect::ImagePaste]);
        input.chunk(b"typed", at);
        input.image_path("/img.png").unwrap();
        assert_eq!(input.draft(), "typed [Image #1]");
    }

    /// The write of `view` on a fresh terminal, the screen it leaves behind.
    fn drawn(input: &Input, size: Size) -> (Screen, String) {
        let mut screen = Screen::default();
        let out = paint(&mut screen, "", &[], input.view(size).as_ref(), size, None);
        (screen, out)
    }

    fn pair() -> Vec<String> {
        vec!["lead".to_owned(), "colead".to_owned()]
    }

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    fn owner(base: Instant) -> Input {
        let mut input = Input::new(pair());
        let _ = input.tick(Reading::Owner, base);
        input
    }

    fn asks(effects: &[Effect]) -> Vec<&str> {
        let mut bodies = Vec::new();
        for effect in effects {
            if let Effect::Ask { body, .. } = effect {
                bodies.push(body.as_str());
            }
        }
        bodies
    }

    /// The keys of `reads`, adjacent text joined whatever its origin.
    fn joined(keys: &mut Keys, reads: &[&[u8]], stamp: Instant) -> Vec<Key> {
        let mut out: Vec<Key> = Vec::new();
        for (key, _) in reads.iter().flat_map(|read| keys.feed(read, stamp)) {
            match (out.last_mut(), key) {
                (Some(Key::Text(run)), Key::Text(more)) => run.extend(more),
                (_, key) => out.push(key),
            }
        }
        out
    }

    #[test]
    fn only_a_cr_is_enter_and_lf_and_alt_enter_are_a_newline_in_both_decoders() {
        for mut keys in [Keys::default(), Keys::app()] {
            let got = joined(&mut keys, &[b"\r\n\x1b\r\x1b\n"], Instant::now());
            assert_eq!(got, [Key::Enter, Key::Newline, Key::Newline, Key::Newline]);
        }
    }

    #[test]
    fn a_paste_folds_cr_and_crlf_to_one_lf_however_the_reads_split_it() {
        let stream = b"\x1b[200~a\r\nb\r\r\nc\x1b[201~\r\n";
        let base = Instant::now();
        for cut in 0..=stream.len() {
            for mut keys in [Keys::default(), Keys::app()] {
                let mut got = Vec::new();
                for (key, _) in [&stream[..cut], &stream[cut..]]
                    .iter()
                    .flat_map(|read| keys.feed(read, base))
                {
                    match key {
                        Key::Text(bytes) | Key::Pasted(bytes) => got.extend(bytes),
                        other => got.extend(format!("<{other:?}>").bytes()),
                    }
                }
                assert_eq!(got, b"a\nb\n\nc<Enter><Newline>", "{cut}");
            }
        }
    }

    #[test]
    fn a_newline_goes_in_at_the_cursor_and_the_cap_still_binds() {
        let mut composer = drafted(b"ab");
        let _ = composer.key(Key::Left);
        let _ = composer.key(Key::Newline);
        assert_eq!(composer.bytes, b"a\nb");
        let mut full = drafted(&vec![b'a'; CAP]);
        let _ = full.key(Key::Newline);
        assert!(full.over, "a break past the cap is over");
    }

    #[test]
    fn a_line_put_back_leads_what_was_typed_since() {
        let base = Instant::now();
        let mut input = owner(base);
        let _ = input.chunk(b"later", at(base, 1));
        input.put_back(b"first ");
        assert_eq!(input.line().as_deref(), Some("to lead> first later"));
        assert_eq!(asks(&input.chunk(b"\r", at(base, 2))), ["first later"]);
        // It leads the whole text, not only the line that holds the cursor.
        let _ = input.chunk(b"\x1b[200~two\nthree\x1b[201~", at(base, 3));
        input.put_back(b"one ");
        assert_eq!(asks(&input.chunk(b"!\r", at(base, 4))), ["one two\nthree!"]);
    }

    #[test]
    fn ctrl_u_clears_every_line_and_ctrl_y_puts_it_back_once_at_the_cursor() {
        let draft = b"one\ntwo\nthree";
        assert_eq!(edited(draft, b"\x15z"), b"z", "every line goes, not one");
        assert_eq!(edited(draft, b"\x15\x19"), draft, "^Y restores it whole");
        assert_eq!(edited(draft, b"\x15\x19\x19"), draft, "only once");
        assert_eq!(
            edited(draft, b"\x15\x15\x19"),
            draft,
            "^U on empty keeps it"
        );
        assert_eq!(
            edited(b"a", b"\x15b\x15\x19"),
            b"b",
            "the newest clear wins"
        );
        assert_eq!(edited(b"ab", b"\x15xy\x1b[D\x19"), b"xaby", "at the cursor");
        assert_eq!(edited(b"hi", b"\x19"), b"hi", "nothing cleared: no change");
        let mut composer = drafted(b"a");
        let _ = (
            composer.key(Key::ClearLine),
            composer.key(Key::Text(b"b".to_vec())),
        );
        assert_eq!(composer.key(Key::Enter), Some(Entered::Line(b"b".to_vec())));
        let _ = composer.key(Key::Yank);
        assert_eq!(
            composer.key(Key::Enter),
            Some(Entered::Empty),
            "a send ends it"
        );
    }

    #[test]
    fn ctrl_y_never_pushes_a_draft_past_the_cap_and_keeps_what_it_could_not_put_back() {
        let mut composer = drafted(&vec![b'a'; CAP]);
        let _ = (
            composer.key(Key::ClearLine),
            composer.key(Key::Text(b"b".to_vec())),
        );
        let _ = composer.key(Key::Yank);
        assert_eq!(composer.line(""), "b", "refused: no room, not over");
        let _ = (composer.key(Key::Backspace), composer.key(Key::Yank));
        assert_eq!(
            composer.key(Key::Enter),
            Some(Entered::Line(vec![b'a'; CAP]))
        );
    }

    #[test]
    fn both_decoders_spell_ctrl_y_as_yank_and_the_input_clear_reports_what_it_took() {
        let base = Instant::now();
        for mut keys in [Keys::default(), Keys::app()] {
            assert_eq!(keys.feed(b"\x19", base), [(Key::Yank, base)]);
        }
        let mut input = owner(base);
        let _ = input.chunk(b"x", at(base, 1));
        assert!(input.clear(), "text was cleared");
        assert_eq!(input.line().as_deref(), Some("to lead> "));
        assert!(!input.clear(), "an empty composer clears nothing");
        let _ = input.chunk(b"\x19", at(base, 2));
        assert_eq!(input.line().as_deref(), Some("to lead> x"));
    }

    /// `draft` typed, `stream` read by the chat's decoder and by the app's alike,
    /// then what Enter sends: both must come to the same bytes.
    fn killed(draft: &[u8], stream: &[u8]) -> Vec<u8> {
        let [chat, app] = [Keys::default(), Keys::app()].map(|mut keys| {
            let mut composer = drafted(draft);
            for (key, _) in keys.feed(stream, Instant::now()) {
                drop(composer.key(key));
            }
            match composer.key(Key::Enter) {
                Some(Entered::Line(bytes)) => bytes,
                _ => Vec::new(),
            }
        });
        assert_eq!(chat, app, "the two decoders agree on {stream:?}");
        chat
    }

    #[test]
    fn ctrl_w_takes_the_word_before_the_cursor_up_to_whitespace() {
        assert_eq!(
            killed(b"one two/three  ", b"\x17"),
            b"one ",
            "blanks, then word"
        );
        assert_eq!(killed(b"ab cd", b"\x1b[D\x17"), b"ab d", "from the cursor");
        assert_eq!(killed(b"abc", b"\x01\x17"), b"abc", "nothing before it");
        assert_eq!(
            killed("a \u{e9}\u{4e2d}".as_bytes(), b"\x17"),
            b"a ",
            "multibyte"
        );
        assert_eq!(
            killed(b"x one\ntwo", b"\x17\x17"),
            b"x ",
            "a break is a blank"
        );
    }

    #[test]
    fn alt_backspace_takes_the_alphanumeric_word_before_the_cursor() {
        assert_eq!(killed(b"one two/three", b"\x1b\x7f"), b"one two/");
        assert_eq!(killed(b"x foo-bar", b"\x1b\x7f"), b"x foo-");
        assert_eq!(
            killed(b"x foo-bar", b"\x1b\x7f\x1b\x7f"),
            b"x ",
            "punctuation, then word"
        );
        assert_eq!(
            killed("a \u{e9}\u{4e2d} b".as_bytes(), b"\x1b\x7f"),
            "a \u{e9}\u{4e2d} ".as_bytes()
        );
        assert_eq!(
            killed("a \u{e9}\u{4e2d}".as_bytes(), b"\x1b\x7f"),
            b"a ",
            "letters, not bytes"
        );
        assert_eq!(
            killed(b"ab cd", b"\x1b[D\x1b\x7f"),
            b"ab d",
            "from the cursor"
        );
        assert_eq!(
            killed(b"x foo-bar", b"\x1b\x08"),
            b"x foo-",
            "ESC ^H is the same key"
        );
    }

    #[test]
    fn ctrl_k_takes_the_rest_of_the_line_and_the_break_only_from_its_end() {
        // Left to the start of the text, then `n` Rights, then ^K.
        let start = b"\x1b[D".repeat(16);
        let after = |n: usize| [start.clone(), b"\x1b[C".repeat(n), b"\x0b".to_vec()].concat();
        assert_eq!(killed(b"one two", &after(3)), b"one");
        assert_eq!(
            killed(b"one\ntwo\nthree", &after(5)),
            b"one\nt\nthree",
            "this line only"
        );
        assert_eq!(
            killed(b"one\ntwo", &after(3)),
            b"onetwo",
            "at its end: the break"
        );
        assert_eq!(killed(b"one", b"\x0b"), b"one", "nothing after it");
        assert_eq!(killed(b"a\n\nb", &after(2)), b"a\nb", "an empty line goes");
    }

    #[test]
    fn every_kill_fills_the_one_slot_ctrl_y_restores_at_the_cursor_once() {
        let all = b"one two three";
        assert_eq!(killed(all, b"\x17\x19"), all);
        assert_eq!(killed(all, b"\x1b\x7f\x19"), all);
        assert_eq!(killed(all, b"\x01\x1b[C\x1b[C\x1b[C\x0b\x19"), all);
        assert_eq!(killed(all, b"\x17\x19\x19"), all, "only once");
        assert_eq!(
            killed(b"a b c", b"\x17\x17\x19"),
            b"a b ",
            "the newest kill wins"
        );
        assert_eq!(killed(b"ab cd", b"\x17\x01\x19"), b"cdab ", "at the cursor");
        assert_eq!(
            killed(b"a b", b"\x17\x0b\x19"),
            b"a b",
            "a kill of nothing keeps it"
        );
        assert_eq!(
            killed(b"a b", b"\x15\x17\x19"),
            b"a b",
            "^W over ^U's clear keeps it"
        );
        assert_eq!(
            killed(b"a b", b"\x17\x15\x19"),
            b"a ",
            "^U after a kill is the newest"
        );
        assert_eq!(
            killed(b"", b"\x1b[200~a\x17b\x0b\x1b[201~"),
            b"a\x17b\x0b",
            "a paste is text"
        );
    }

    #[test]
    fn an_owned_composer_takes_the_kill_keys_and_ctrl_y_brings_the_text_back() {
        let base = Instant::now();
        let mut input = owner(base);
        let mut line = |bytes: &[u8], ms: u64| {
            let _ = input.chunk(bytes, at(base, ms));
            input.line()
        };
        assert_eq!(
            line(b"say hello big/world", 1).as_deref(),
            Some("to lead> say hello big/world")
        );
        assert_eq!(line(b"\x17", 2).as_deref(), Some("to lead> say hello "));
        assert_eq!(line(b"\x1b\x7f", 3).as_deref(), Some("to lead> say "));
        assert_eq!(
            line(b"\x01\x1b[C\x1b[C\x1b[C\x0b", 4).as_deref(),
            Some("to lead> say")
        );
        assert_eq!(line(b"\x19", 5).as_deref(), Some("to lead> say "));
    }

    #[test]
    fn a_paste_is_one_literal_run_however_its_markers_are_split() {
        let stream = b"x\x1b[200~a\rb\x15\x7f\n\x1b[D\x1b[201~y\r";
        let want = [Key::Text(b"xa\nb\x15\x7f\n\x1b[Dy".to_vec()), Key::Enter];
        let base = Instant::now();
        for cut in 0..=stream.len() {
            let reads = [&stream[..cut], &stream[cut..]];
            assert_eq!(joined(&mut Keys::default(), &reads, base), want, "{cut}");
        }
    }

    #[test]
    fn a_run_is_one_key_and_a_paste_holds_back_only_what_may_still_close_it() {
        let base = Instant::now();
        let stream = b"ab\x1b[200~\x1b\x1b[201~\r\x1b[200~\x1b[X";
        let text = |bytes: &[u8]| (Key::Text(bytes.to_vec()), base);
        let want = [text(b"ab\x1b"), (Key::Enter, base), text(b"\x1b[X")];
        assert_eq!(Keys::default().feed(stream, base), want);
    }

    #[test]
    fn outside_a_paste_escapes_are_consumed_and_one_left_open_is_dropped_whole() {
        let closed = [b"\x1b[".as_slice(), &[b'1'; 13], b"m"].concat();
        let open = [b"\x1b[".as_slice(), &[b'1'; 15]].concat();
        let reads: [&[u8]; 5] = [
            b"\x1b[D\x1b[201~\x1bOAa\x7f\x15",
            &closed,
            &open,
            b"z\r",
            b"\x08",
        ];
        let want = [
            Key::Left,
            Key::Text(b"a".to_vec()),
            Key::Backspace,
            Key::ClearLine,
            Key::Text(b"z".to_vec()),
            Key::Enter,
            Key::Backspace,
        ];
        assert_eq!(joined(&mut Keys::default(), &reads, Instant::now()), want);
    }

    #[test]
    fn every_spelling_of_an_editing_key_is_that_key_however_the_reads_split_it() {
        let keys: [(&[u8], Option<Key>); 26] = [
            (b"\x1b[D", Some(Key::Left)),
            (b"\x1bOD", Some(Key::Left)),
            (b"\x1b[C", Some(Key::Right)),
            (b"\x1bOC", Some(Key::Right)),
            (b"\x1b[H", Some(Key::Home)),
            (b"\x1bOH", Some(Key::Home)),
            (b"\x1b[1~", Some(Key::Home)),
            (b"\x1b[7~", Some(Key::Home)),
            (b"\x01", Some(Key::Home)),
            (b"\x1b[F", Some(Key::End)),
            (b"\x1bOF", Some(Key::End)),
            (b"\x1b[4~", Some(Key::End)),
            (b"\x1b[8~", Some(Key::End)),
            (b"\x05", Some(Key::End)),
            (b"\x1b[3~", Some(Key::Delete)),
            (b"\x17", Some(Key::KillBigWord)),
            (b"\x1b\x7f", Some(Key::KillWord)),
            (b"\x1b\x08", Some(Key::KillWord)),
            (b"\x0b", Some(Key::KillToEnd)),
            (b"\x1b[1;5D", None),
            (b"\x1b[A", None),
            (b"\x1bOB", None),
            (b"\x1b[2~", None),
            (b"\x1b[5~", None),
            (b"\x1b[6~", None),
            (b"\x1bx", None),
        ];
        for (seq, key) in keys {
            let stream = [b"a", seq, b"b"].concat();
            let want = match key {
                Some(key) => vec![Key::Text(b"a".to_vec()), key, Key::Text(b"b".to_vec())],
                None => vec![Key::Text(b"ab".to_vec())],
            };
            for cut in 0..=stream.len() {
                let reads = [&stream[..cut], &stream[cut..]];
                let got = joined(&mut Keys::default(), &reads, Instant::now());
                assert_eq!(got, want, "{seq:?} cut at {cut}");
            }
        }
    }

    /// `draft` typed, `stream` read as keys, then what Enter sends.
    fn edited(draft: &[u8], stream: &[u8]) -> Vec<u8> {
        let mut composer = drafted(draft);
        for (key, _) in Keys::default().feed(stream, Instant::now()) {
            assert_eq!(composer.key(key), None);
        }
        match composer.key(Key::Enter) {
            Some(Entered::Line(bytes)) => bytes,
            _ => Vec::new(),
        }
    }

    #[test]
    fn text_goes_in_and_comes_out_at_the_cursor_a_unit_at_a_time() {
        let cases: [(&str, &[u8], &[u8]); 8] = [
            (
                "aé中z",
                b"\x1b[D\x1b[D!\x1b[3~\x7f\x1b[C?",
                "aéz?".as_bytes(),
            ),
            ("ab", b"\x01\x7f\x1b[D\x05\x1b[3~\x1b[C!", b"ab!"),
            ("a\nb", b"\x01!\x05?", b"a\n!b?"),
            (
                "a\nb",
                b"\x1b[D\x1b[D\x1b[D!\x1b[C\x1b[C\x1b[C\x1b[C?",
                b"!a\nb?",
            ),
            ("a中", b"\x1b[D\x7f", "中".as_bytes()),
            ("ab", b"\x01\x1b[C\x1b[3~\x1b[3~\x1b[3~", b"a"),
            ("abc", b"\x1b[D\x15x", b"x"),
            ("ab", b"\x1b[D\x1b[200~\x1b[D\x1b[201~!", b"a\x1b[D!b"),
        ];
        for (draft, stream, want) in cases {
            assert_eq!(edited(draft.as_bytes(), stream), want, "{draft:?}");
        }
        let text = |bytes: &[u8]| Key::Text(bytes.to_vec());
        let hostile = |draft: &[u8], keys: Vec<Key>| {
            let mut composer = drafted(draft);
            for key in keys {
                drop(composer.key(key));
            }
            composer.key(Key::Enter)
        };
        let line = |bytes: &[u8]| Some(Entered::Line(bytes.to_vec()));
        let split = vec![Key::Left, text(b"\xe4"), text(b"\xb8\xad"), text(b"!")];
        assert_eq!(
            hostile(b"ab", split),
            line("a中!b".as_bytes()),
            "split in two reads"
        );
        let bad = b"a\xff\xb8";
        assert_eq!(
            hostile(bad, vec![Key::Left, Key::Backspace]),
            line(b"a\xb8")
        );
        let walk = vec![Key::Home, Key::Right, Key::Delete, Key::Delete];
        assert_eq!(hostile(bad, walk), line(b"a"), "each stray byte is a unit");
        // Text goes in contiguously at the byte offset, however the reads split
        // it, even when it completes a character with what follows; only a key
        // that is not text moves the cursor on to the end of that character.
        let (home, stray) = (Key::Home, b"\xa9x");
        let block = hostile(stray, vec![home.clone(), text(b"\xc3\xa9Z")]);
        let parts = hostile(stray, vec![home.clone(), text(b"\xc3"), text(b"\xa9Z")]);
        let want = line(b"\xc3\xa9Z\xa9x");
        assert_eq!((&block, &parts), (&want, &want));
        let past = vec![home.clone(), text(b"\xc3"), Key::Delete, text(b"!")];
        assert_eq!(hostile(stray, past), line(b"\xc3\xa9!"), "Delete after it");
        let whole = hostile(stray, vec![home, text(b"\xc3"), Key::Backspace]);
        assert_eq!(whole, line(b"x"), "Backspace erases it whole");
    }

    #[test]
    fn a_restored_draft_leaves_the_cursor_at_its_end() {
        let base = Instant::now();
        let mut input = owner(base);
        let _ = input.restore(Draft::Kept(b"ab".to_vec()));
        assert_eq!(
            asks(&input.chunk(b"!\x1b[D\x1b[D?\r", at(base, 1))),
            ["a?b!"]
        );
    }

    #[test]
    fn the_cursor_is_where_the_next_byte_goes_on_the_row_it_lands_on() {
        let left = "\x1b[D";
        let view = |draft: &str, stream: &str| {
            let mut composer = drafted(draft.as_bytes());
            for (key, _) in Keys::default().feed(stream.as_bytes(), Instant::now()) {
                let _ = composer.key(key);
            }
            composer.view("to> ", size(10, 24))
        };
        let cases = [
            ("abcdefghij", "\x01".to_owned(), (0, "to> ")),
            ("abcdefghij", left.repeat(4), (1, "    ")),
            ("abcdefghij", left.repeat(5), (0, "to> abcde")),
            ("a\nbc", left.to_string(), (1, "    b")),
            ("a\nbc", left.repeat(3), (0, "to> a")),
            (
                "abcdef\nz",
                format!("{}{}", left.repeat(8), "\x1b[C".repeat(6)),
                (0, "to> abcdef"),
            ),
            ("中中中中", left.repeat(2), (0, "to> 中中")),
            ("abcde", String::new(), (0, "to> abcde")),
            ("abcdef", String::new(), (1, "    ")),
        ];
        for (draft, stream, (row, before)) in cases {
            let shown = view(draft, &stream);
            assert_eq!(
                (shown.cursor_row, shown.before.as_str()),
                (row, before),
                "{draft:?}"
            );
        }
        let mut mixed = drafted(b"ab\xffcd");
        for key in [Key::Home, Key::Right, Key::Right, Key::Right, Key::Right] {
            let _ = mixed.key(key);
        }
        assert_eq!(mixed.view("to> ", size(10, 24)).before, "to> ab\u{fffd}c");
        let draft = (0..20)
            .map(|n| format!("l{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let tall = view(&draft, &left.repeat(draft.len()));
        assert_eq!((tall.cursor_row, tall.rows.len()), (0, 10));
        assert!(
            tall.rows[9].starts_with("    … +11"),
            "a below marker, clipped to the area"
        );
        // A cursor inside the final character, the byte offset text leaves it at,
        // is drawn where the end of that character is: after it, on a row of its own.
        let mut inside = drafted(b"\xb8\xad");
        let _ = (
            inside.key(Key::Home),
            inside.key(Key::Text(b"\xe4".to_vec())),
        );
        let seen = inside.view("", size(2, 24));
        let _ = inside.key(Key::End);
        assert_eq!(seen, inside.view("", size(2, 24)));
        assert_eq!((seen.cursor_row, seen.rows.len()), (1, 2));
    }

    #[test]
    fn an_interior_cursor_is_where_a_paint_climbs_to_and_a_settle_comes_down_from() {
        let base = Instant::now();
        let mut input = owner(base);
        let first_row = format!("\x1b[200~a\nb\nc\x1b[201~{}", "\x1b[D".repeat(5));
        let _ = input.chunk(first_row.as_bytes(), at(base, 1));
        let big = size(40, 24);
        let (mut screen, first) = drawn(&input, big);
        assert!(
            first.contains("to lead> \x1b7a\r\n"),
            "saved on the cursor row: {first:?}"
        );
        let again = paint(&mut screen, "", &[], input.view(big).as_ref(), big, None);
        assert!(
            again.starts_with("\r\x1b[J"),
            "already on the first row: {again:?}"
        );
        assert_eq!(
            screen.settle(),
            "\x1b[2B\r\n",
            "down the rows below the cursor"
        );
    }

    #[test]
    fn the_composer_holds_exactly_the_cap_and_refuses_past_it_until_cleared() {
        let mut composer = Composer::default();
        let (full, big) = (vec![b'a'; CAP], Key::Text(vec![b'a'; CAP]));
        assert_eq!(composer.key(Key::Text(full.clone())), None);
        assert_eq!(composer.key(Key::Enter), Some(Entered::Line(full)));
        for key in [big, Key::Text(vec![b'b']), Key::Backspace] {
            assert_eq!(composer.key(key), None);
        }
        assert_eq!(composer.key(Key::Enter), Some(Entered::Over));
        let over = "to lead> draft over 65536 bytes - ^U clears";
        assert_eq!(composer.line("to lead> "), over);
        assert_eq!(composer.key(Key::ClearLine), None);
        assert_eq!(composer.key(Key::Enter), Some(Entered::Empty));
        let _ = composer.key(Key::Text("a🎉".as_bytes().to_vec()));
        let _ = composer.key(Key::Backspace);
        assert_eq!(composer.key(Key::Enter), Some(Entered::Line(b"a".to_vec())));
    }
    #[test]
    fn an_over_draft_ignores_text_and_edit_keys_at_a_unit_boundary() {
        let mut composer = drafted(b"ab");
        let _ = (composer.key(Key::Home), composer.key(Key::Right));
        assert_eq!(composer.key(Key::Text(vec![b'x'; CAP])), None);
        let keys = [
            Key::Backspace,
            Key::Delete,
            Key::Left,
            Key::Right,
            Key::Home,
            Key::End,
        ];
        for key in [Key::Text(b"c".to_vec())].into_iter().chain(keys) {
            assert_eq!(composer.key(key), None);
            assert_eq!(
                (composer.bytes.as_slice(), composer.cursor),
                (&b"ab"[..], 1)
            );
        }
        assert_eq!(composer.key(Key::Enter), Some(Entered::Over));
    }

    #[test]
    fn an_over_limit_ask_with_a_board_id_still_gets_the_cap_refusal() {
        let base = Instant::now();
        let mut input = owner(base);
        input.set_target(super::Target::Session("superset".to_owned()));
        assert!(input.chunk(b"choose D44", at(base, 1)).is_empty());
        assert!(input.chunk(&vec![b'x'; CAP], at(base, 2)).is_empty());

        assert_eq!(
            input.chunk(b"\r", at(base, 3)),
            [Effect::Print(
                "refused: the draft is over 65536 bytes - ^U clears it".to_owned()
            )]
        );
        assert!(!input.confirming());
    }

    #[test]
    fn the_composer_line_is_the_whole_draft_on_one_line_with_nothing_live() {
        let line = drafted(b"first\nx\x1b[2J\x07\tb").line("p> ");
        assert_eq!(line, "p> first x\u{fffd}[2J\u{fffd} b");
    }

    #[test]
    fn a_draft_wraps_after_its_prompt_and_every_break_is_a_row() {
        let view = |draft: &[u8], width| drafted(draft).view("to> ", size(width, 24));
        let wrapped = view(b"abcdefghij", 10);
        assert_eq!(wrapped.rows, ["to> abcdef", "    ghij"]);
        assert_eq!(
            (wrapped.cursor_row, wrapped.before.as_str()),
            (1, "    ghij")
        );
        assert_eq!(wrapped.anchor, "to> ");
        let full = view(b"abcdef", 10);
        assert_eq!(full.rows, ["to> abcdef", "    "], "the next byte's row");
        assert_eq!((full.cursor_row, full.before.as_str()), (1, "    "));
        let breaks = view(b"a\nb\r\nc\rd\n", 10);
        assert_eq!(breaks.rows, ["to> a", "    b", "    c", "    d", "    "]);
        assert_eq!(breaks.cursor_row, 4, "CRLF is one break");
        let wide = view("中中中中".as_bytes(), 10);
        assert_eq!(wide.rows, ["to> 中中中", "    中"], "a wide one counts two");
        let odd = view(b"x\ty\xffz\x1b[2J", 40);
        assert_eq!(odd.rows, ["to> x y\u{fffd}z\u{fffd}[2J"]);
        assert_eq!(view(b"", 10).before, "to> ");
    }

    #[test]
    fn at_any_size_no_row_is_wider_than_the_pane_and_the_cursor_row_shows() {
        let mixed = ["a中é\nb\r\n\tz\x07".as_bytes(), b"\xff", &b"q".repeat(40)].concat();
        let drafts = [
            b"".to_vec(),
            mixed,
            "中é".repeat(30).into_bytes(),
            b"x\n".repeat(15),
        ];
        for draft in &drafts {
            for (width, height) in (1..=14).flat_map(|w| [1, 2, 3, 6, 24].map(|h| (w, h))) {
                let view = drafted(draft).view("to lead> ", size(width, height));
                let at = format!("{width}x{height}");
                assert!(
                    view.rows.len() <= 10.min(height.saturating_sub(1).max(1)),
                    "{at}"
                );
                for row in &view.rows {
                    assert!(
                        row.chars().map(super::cells).sum::<usize>() <= width,
                        "{at}"
                    );
                    assert!(!row.contains(|ch: char| ch.is_control()), "{at}");
                }
                let row = view.rows.get(view.cursor_row).expect(&at);
                assert!(row.starts_with(&view.before), "{at}");
            }
        }
    }

    #[test]
    fn the_window_keeps_the_cursor_row_and_spends_a_row_on_each_marker() {
        let cases = [
            ((5, 4, 10), (0, 5, false, false)),
            ((30, 29, 10), (21, 30, true, false)),
            ((30, 15, 10), (11, 19, true, true)),
            ((30, 2, 10), (0, 9, false, true)),
            ((30, 29, 3), (28, 30, true, false)),
            ((30, 15, 3), (15, 16, true, true)),
            ((30, 15, 2), (14, 16, false, false)),
            ((30, 15, 1), (15, 16, false, false)),
            ((30, 0, 2), (0, 2, false, false)),
        ];
        for ((total, cursor, cap), want) in cases {
            let shown = window(total, cursor, cap);
            let got = (shown.start, shown.end, shown.above, shown.below);
            assert_eq!(got, want, "{total} {cursor} {cap}");
        }
    }

    #[test]
    fn a_tall_draft_shows_its_tail_under_a_marker_and_the_pane_height_bounds_it() {
        let draft = (0..20)
            .map(|n| format!("l{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let shown = |height| drafted(draft.as_bytes()).view("to> ", size(40, height));
        let tall = shown(24);
        assert_eq!((tall.rows.len(), tall.cursor_row), (10, 9));
        assert_eq!(
            (tall.rows[0].as_str(), tall.rows[9].as_str()),
            ("to> … +11 lines above", "    l19")
        );
        let short = [
            "to> … +16 lines above",
            "    l16",
            "    l17",
            "    l18",
            "    l19",
        ];
        assert_eq!(shown(6).rows, short);
        assert_eq!(shown(2).rows, ["to> l19"], "one row: the cursor's");
    }

    #[test]
    fn a_draft_past_the_cap_is_one_notice_row_clipped_to_the_pane() {
        let mut composer = drafted(&vec![b'a'; CAP]);
        let _ = composer.key(Key::Text(b"b".to_vec()));
        let rows = |width| composer.view("to lead> ", size(width, 24)).rows;
        assert_eq!(rows(80), ["to lead> draft over 65536 bytes - ^U clears"]);
        assert_eq!(rows(20), ["to lead> draft over "]);
    }

    #[test]
    fn a_line_is_an_ask_of_its_seat_a_close_or_a_named_refusal() {
        let ask = |seat: &str, body: &str| Command::Ask {
            seat: seat.to_owned(),
            body: body.to_owned(),
        };
        let no = |why: &str| Command::Refused(why.to_owned());
        let cases: [(&[u8], Command); 6] = [
            (b"@colead  two\nlines", ask("colead", " two\nlines")),
            (b"/close a b", no("/close takes at most one request id")),
            (b"@ hi", no("@ is not a lead-pair seat")),
            (b"@colead", no("nothing to ask @colead")),
            (b" \t", no("nothing to ask @lead")),
            (b"\xff", no("the line is not UTF-8")),
        ];
        for (raw, want) in cases {
            let got = command(raw, &pair());
            assert_eq!(got, want, "{}", String::from_utf8_lossy(raw));
        }
    }

    #[test]
    fn an_at_line_that_asks_moves_the_speaker_and_nothing_else_does_but_a_restart() {
        let base = Instant::now();
        let mut input = owner(base);
        let say = |input: &mut Input, line: &[u8]| match input.chunk(line, base).as_slice() {
            [Effect::Ask { seat, body, .. }] => format!("ask {seat} {body}"),
            [Effect::Close(Some(id))] => format!("close {id}"),
            [Effect::Close(None)] => "close newest".to_owned(),
            [Effect::Print(said)] => said.clone(),
            other => format!("{other:?}"),
        };
        let cases = [
            ("hi", "ask lead hi", "lead"),
            ("@colead a", "ask colead a", "colead"),
            ("b", "ask colead b", "colead"),
            ("/close x", "close x", "colead"),
            ("@colead", "refused: nothing to ask @colead", "colead"),
            (
                "@zz q",
                "refused: @zz is not a lead-pair seat; /open zz opens a worker's pane",
                "colead",
            ),
            (
                "@a:b q",
                "refused: @a:b names another session; this chat asks its own lead pair",
                "colead",
            ),
            (
                "/w",
                "refused: unknown command /w; /help lists the commands; to send it, name a seat: @colead /w (a line starting with ! the same way)",
                "colead",
            ),
            (" ", "refused: nothing to ask @colead", "colead"),
            ("@lead m", "ask lead m", "lead"),
        ];
        for (line, want, speaker) in cases {
            assert_eq!(
                say(&mut input, &[line.as_bytes(), b"\r"].concat()),
                want,
                "{line}"
            );
            let _ = input.chunk(b"\x15", base);
            assert_eq!(input.line(), Some(format!("to {speaker}> ")), "{line}");
        }
        let _ = say(&mut input, b"@colead a\r");
        let _ = input.tick(Reading::NotOwner(WHY.to_owned()), base);
        let _ = input.tick(Reading::Owner, base);
        assert_eq!(
            input.line().as_deref(),
            Some("to colead> "),
            "kept across a demotion"
        );
        assert_eq!(
            owner(base).line().as_deref(),
            Some("to lead> "),
            "a restart is main"
        );
        let to_colead = command_to(b"hi", &pair(), "colead");
        assert_eq!(
            to_colead,
            Command::Ask {
                seat: "colead".to_owned(),
                body: "hi".to_owned()
            }
        );
    }

    #[test]
    fn a_restored_draft_is_literal_until_a_fresh_enter_and_only_an_owner_takes_one() {
        let base = Instant::now();
        let kept = |bytes: &[u8]| Draft::Kept(bytes.to_vec());
        let mut idle = Input::new(pair());
        assert_eq!(idle.restore(kept(b"x")), [], "no input, no restore");
        let trio = ["lead", "colead", "third"].map(str::to_owned).to_vec();
        let mut input = Input::new(trio);
        let _ = input.tick(Reading::Owner, base);
        let line = "Kept line, maybe already sent: check lead, colead, third panes (prefix H) before Enter";
        let raw = b"@colead /close x";
        assert_eq!(input.restore(kept(raw)), [Effect::Print(line.to_owned())]);
        assert_eq!(input.line().as_deref(), Some("to lead> @colead /close x"));
        let ask = Effect::Ask {
            raw: raw.to_vec(),
            seat: "colead".to_owned(),
            body: "/close x".to_owned(),
        };
        assert_eq!(input.chunk(b"\r", base), [ask], "the body stays literal");
        assert_eq!(input.line().as_deref(), Some("to colead> "));
        let mut input = owner(base);
        assert_eq!(input.restore(Draft::Nothing), []);
        let why = "the kept draft is over 65536 bytes and was not restored";
        let refused = [Effect::Print(format!("refused: {why}"))];
        assert_eq!(input.restore(Draft::Refused(why.to_owned())), refused);
        assert_eq!(input.line().as_deref(), Some("to lead> "));
        let _ = input.restore(kept(b"\xc3"));
        let not_utf8 = [Effect::Print("refused: the line is not UTF-8".to_owned())];
        assert_eq!(input.chunk(b"\r", base), not_utf8);
        let _ = input.chunk(b"\x15", base);
        let _ = input.restore(kept(&vec![b'a'; CAP]));
        assert_eq!(
            asks(&input.chunk(b"\r", base))[0].len(),
            CAP,
            "exactly the cap"
        );
        let _ = input.restore(kept(&vec![b'a'; CAP + 1]));
        let over = "to lead> draft over 65536 bytes - ^U clears";
        assert_eq!(input.line().as_deref(), Some(over));
    }

    #[test]
    fn ownership_turns_paste_on_before_the_prompt_and_off_before_the_read_only_line() {
        let base = Instant::now();
        let mut input = Input::new(pair());
        assert_eq!(input.tick(Reading::Unknown, base), [], "never promotes");
        let not = || Reading::NotOwner(WHY.to_owned());
        let demoted = || {
            let line = format!("read-only: {WHY} - prefix h opens it");
            vec![Effect::Paste(false), Effect::Print(line)]
        };
        let accepting = Effect::Print("accepting input".to_owned());
        let promoted = [Effect::Paste(true), accepting];
        assert_eq!(input.tick(not(), at(base, 1)), demoted());
        assert_eq!(input.tick(not(), at(base, 2)), []);
        // A read-only console composes for `/open` alone and refuses the rest.
        let refused =
            "refused: read-only: only /open <agent> works here - prefix h opens the owner chat";
        assert_eq!(
            input.chunk(b"typed\r", at(base, 3)),
            [Effect::Print(refused.to_owned())]
        );
        assert_eq!(input.line().as_deref(), Some("open> typed"));
        assert_eq!(input.tick(Reading::Owner, at(base, 4)), promoted);
        assert_eq!(input.line().as_deref(), Some("to lead> "));
        assert_eq!(input.chunk(b"half", at(base, 5)), []);
        assert_eq!(
            input.tick(Reading::Owner, at(base, 6)),
            [],
            "still the owner"
        );
        assert_eq!(input.line().as_deref(), Some("to lead> half"));
        assert_eq!(input.tick(not(), at(base, 6)), demoted());
        assert_eq!(input.tick(Reading::Owner, at(base, 7)), promoted);
        assert_eq!(input.chunk(b"\r", at(base, 8)), [], "draft dropped");
        let first = Input::new(pair()).tick(Reading::Owner, base);
        assert_eq!(first, [Effect::Paste(true)]);
        let big = size(80, 24);
        let paint = |text: &str, effects: &[Effect], view: Option<&View>| {
            paint(&mut Screen::default(), text, effects, view, big, None)
        };
        let shown = paint("", &promoted, input.view(big).as_ref());
        let want = "\r\x1b[K\x1b[?2004haccepting input\n\x1b[?7l\rto lead> \x1b7\x1b8\x1b[?7h";
        assert_eq!(shown, want);
        let want = format!("\r\x1b[K\x1b[?2004lread-only: {WHY} - prefix h opens it\n");
        assert_eq!(paint("", &demoted(), None), want);
        assert_eq!(
            (paint("", &[], None), paint("x", &[], None)),
            (String::new(), "\r\x1b[Kx".to_owned())
        );
        assert_eq!(super::RESTORE, "\x1b[?7h\x1b[?2004l");
    }

    #[test]
    fn a_paint_takes_away_exactly_the_rows_it_drew_and_prints_above_them() {
        let base = Instant::now();
        let mut input = owner(base);
        let _ = input.chunk(b"\x1b[200~a\nb\nc\x1b[201~", at(base, 1));
        let big = size(40, 24);
        let (mut screen, first) = drawn(&input, big);
        let rows = "to lead> a\r\n         b\r\n         c";
        assert_eq!(
            first,
            format!("\x1b[?7l\n\n\x1b[2A\r{rows}\x1b7\x1b8\x1b[?7h")
        );
        let effects = [Effect::Paste(true), Effect::Print("hi".to_owned())];
        let again = paint(
            &mut screen,
            "L\n",
            &effects,
            input.view(big).as_ref(),
            big,
            None,
        );
        let want = format!("\x1b[2A\r\x1b[JL\n\x1b[?2004hhi\n{first}");
        assert_eq!(
            again, want,
            "up to the first row, clear, lane, composer again"
        );
        assert_eq!(screen.settle(), "\r\n", "the cursor is on the last row");
        assert_eq!(screen.settle(), "", "and nothing is left to settle");
        let none = paint(&mut drawn(&input, big).0, "", &[], None, big, None);
        assert_eq!(
            none, "\x1b[2A\r\x1b[J",
            "a composer that goes is taken away"
        );
    }

    #[test]
    fn lane_effects_keep_header_body_and_outcome_on_separate_inert_lines() {
        let effects = [Effect::Lane(
            "## ask\n  q\t\x1b[2J\n  sent id\n\n".to_owned(),
        )];
        let out = paint(
            &mut Screen::default(),
            "",
            &effects,
            None,
            size(80, 24),
            None,
        );
        assert_eq!(out, "\r\x1b[K## ask\n  q\t\u{fffd}[2J\n  sent id\n\n");
    }

    #[test]
    fn tabs_and_repeated_spaces_wrap_without_changing_the_entered_bytes() {
        let mut composer = drafted(b"aa\tbb  cc");
        let view = composer.view("", size(5, 24));
        assert_eq!(view.rows, ["aa ", "bb  ", "cc"]);
        assert_eq!((view.cursor_row, view.before.as_str()), (2, "cc"));
        assert_eq!(
            composer.key(Key::Enter),
            Some(Entered::Line(b"aa\tbb  cc".to_vec()))
        );
    }

    #[test]
    fn a_seat_name_from_the_meta_reaches_the_prompt_inert() {
        let mut input = Input::new(vec!["le\x1b[2Jad\x07\n".to_owned()]);
        let _ = input.tick(Reading::Owner, Instant::now());
        let inert = "to le\u{fffd}[2Jad\u{fffd} > ";
        assert_eq!(input.line().as_deref(), Some(inert));
    }

    #[test]
    fn nothing_begun_before_ownership_is_composed_however_the_reads_split_it() {
        let base = Instant::now();
        let mut input = Input::new(pair());
        let _ = input.tick(Reading::Owner, at(base, 5));
        assert_eq!(input.chunk(b"x\r", at(base, 4)), [], "read before");
        assert_eq!(asks(&input.chunk(b"y\r", at(base, 6))), ["y"]);
        let stream = b"\x1b[200~ab\r\x1b[201~";
        for cut in 1..=stream.len() {
            let mut input = Input::new(pair());
            assert_eq!(input.chunk(&stream[..cut], at(base, 1)), [], "{cut}");
            let _ = input.tick(Reading::Owner, at(base, 2));
            assert_eq!(input.chunk(&stream[cut..], at(base, 3)), [], "{cut}");
            assert_eq!(asks(&input.chunk(b"e\r", at(base, 4))), ["e"], "{cut}");
            let mut control = owner(base);
            let _ = control.chunk(&stream[..cut], at(base, 1));
            let _ = control.chunk(&stream[cut..], at(base, 2));
            assert_eq!(asks(&control.chunk(b"\r", at(base, 3))), ["ab\n"], "{cut}");
        }
    }

    #[test]
    fn an_overflowing_paste_submits_nothing_until_it_is_cleared() {
        let base = Instant::now();
        let mut input = owner(base);
        let tail: &[u8] = b"\x15x\ry\nz\r\n\x1b[201~";
        let paste = [b"\x1b[200~".as_slice(), &vec![b'a'; CAP], tail].concat();
        for read in paste.chunks(4096) {
            assert_eq!(input.chunk(read, base), []);
        }
        let refused = "refused: the draft is over 65536 bytes - ^U clears it".to_owned();
        assert_eq!(input.chunk(b"\r", at(base, 1)), [Effect::Print(refused)]);
        assert_eq!(asks(&input.chunk(b"\x15x\r", at(base, 2))), ["x"]);
    }

    #[test]
    fn the_end_of_input_ends_a_paste_and_nothing_is_taken_after_it() {
        let base = Instant::now();
        let mut input = owner(base);
        assert_eq!(input.chunk(b"\x1b[200~half\r", at(base, 1)), []);
        let closed = "input closed; this chat only reads now".to_owned();
        assert_eq!(
            input.closed(),
            [Effect::Paste(false), Effect::Print(closed)]
        );
        assert_eq!(input.line(), None);
        assert_eq!(input.tick(Reading::Owner, at(base, 2)), []);
        assert_eq!(input.chunk(b"x\r", at(base, 3)), []);
    }

    #[test]
    fn after_a_narrowing_the_way_up_is_the_prompt_found_on_the_screen() {
        let up = |cursor_y, capture: &str, anchor, width| {
            let seen = Seen {
                cursor_y,
                capture: capture.to_owned(),
            };
            anchor_up(&seen, anchor, width, false)
        };
        let split = "L1\nto le\nad> ab\n     cd\n     ef";
        assert_eq!(up(4, split, "to lead> ", 5), Some(3), "the prompt, split");
        assert_eq!(
            up(1, "ad> ab\n     cd", "to lead> ", 5),
            Some(1),
            "in history"
        );
        let ones = "t\no\n\nl\ne\na\nd\n>";
        assert_eq!(
            up(8, ones, "to lead> ", 1),
            Some(8),
            "a cell wide, blanks read"
        );
        let spelt = "to le\nad> x\nto le\nad> y";
        assert_eq!(
            up(3, spelt, "to lead> ", 5),
            Some(1),
            "L1: a draft spelling it"
        );
        assert_eq!(
            up(3, spelt, "to> ", 2),
            None,
            "too short to tell from a draft"
        );
        assert_eq!(up(3, spelt, "é> abc", 5), None, "not plain ASCII");
    }

    #[test]
    fn a_caption_matching_the_lead_name_is_erased_from_its_own_row() {
        let input = owner(Instant::now());
        let mut screen = Screen::default();
        let wide = size(80, 24);
        let target = super::Target::Session("lead".into());
        let _ = super::paint_target(
            &mut screen,
            "",
            &[],
            input.view(wide).as_ref(),
            wide,
            None,
            Some(&target),
        );
        let seen = Seen {
            cursor_y: 4,
            capture: "lane\nto le\nad\nto le\nad> a".into(),
        };
        let erased = paint(&mut screen, "", &[], None, size(5, 24), Some(&seen));
        assert_eq!(erased, "\x1b[3A\r\x1b[J");
    }

    /// `draft` drawn at `from` columns, the pane narrowed to `to` and painted
    /// over `capture`: the screen read, the row erased from, what Enter sends.
    fn narrowed(
        draft: &[u8],
        (from, to): (usize, usize),
        capture: &str,
        cursor_y: usize,
    ) -> (bool, usize, Vec<u8>) {
        let base = Instant::now();
        let mut input = owner(base);
        let _ = input.chunk(draft, at(base, 1));
        let (mut screen, _) = drawn(&input, size(from, 24));
        let read = screen.needs_seen(size(to, 24));
        let seen = Seen {
            cursor_y,
            capture: capture.to_owned(),
        };
        let view = input.view(size(to, 24));
        let out = paint(
            &mut screen,
            "",
            &[],
            view.as_ref(),
            size(to, 24),
            Some(&seen),
        );
        let up = out
            .strip_prefix("\x1b[")
            .and_then(|rest| rest.split_once('A'));
        let up = up.map_or(0, |(rows, _)| rows.parse().expect("rows up"));
        let sent = match input.chunk(b"\r", at(base, 2)).as_slice() {
            [Effect::Ask { raw, .. }] => raw.clone(),
            other => panic!("{other:?}"),
        };
        (read, cursor_y - up, sent)
    }

    #[test]
    fn l1_a_composer_drawn_in_six_columns_leaves_stale_rows_under_the_lane_and_the_draft_whole() {
        let capture = "vvv\nto \nabc\n   \ndef\n   \nghi\n   \nj";
        let (read, from, sent) = narrowed(b"abcdefghij", (6, 3), capture, 8);
        assert!(!read, "its prompt is `to `, too short to find");
        assert_eq!(from, 5, "rows 1 to 4 stay, the lane row 0 is never cleared");
        assert_eq!(sent, b"abcdefghij", "a fresh Enter sends the whole draft");
    }

    #[test]
    fn l1_a_draft_spelling_the_prompt_leaves_stale_rows_under_the_lane_and_the_draft_whole() {
        let capture = "lane\nto le\nad> x\nto le\nad> z";
        let (read, from, sent) = narrowed(b"xto lead> z", (40, 5), capture, 4);
        assert!(read, "a prompt long enough to find");
        assert_eq!(from, 3, "the draft's copy of it, not the real top at row 1");
        assert_eq!(sent, b"xto lead> z", "a fresh Enter sends the whole draft");
        let (screen, _) = drawn(&owner(Instant::now()), size(40, 24));
        assert!(!screen.needs_seen(size(40, 24)) && !screen.needs_seen(size(60, 24)));
    }

    #[test]
    fn a_screen_is_drawn_from_its_first_composer_until_it_is_settled() {
        assert!(!Screen::default().drawn());
        let (mut screen, _) = drawn(&owner(Instant::now()), size(40, 24));
        assert!(screen.drawn());
        let _ = screen.settle();
        assert!(!screen.drawn());
    }

    #[test]
    fn a_pane_that_did_not_narrow_is_erased_as_drawn_whatever_the_screen_says() {
        let (read, from, _) = narrowed(b"abcdefghij", (20, 20), "to lead> x\nlane\nlane", 2);
        assert!(!read, "no screen read was owed");
        assert_eq!(from, 2, "one row drawn: no climb, the rows above are lane");
    }

    #[test]
    fn every_outcome_is_one_line_hiding_its_request_id() {
        let id = || "ae-1".to_owned();
        let kept = Some("the draft is kept (denied)".to_owned());
        let check = "check lead pane (prefix H)";
        for (outcome, line) in [
            (
                Outcome::Sent(id(), kept),
                "sent; the draft is kept (denied)".to_owned(),
            ),
            (Outcome::Uncertain(id()), format!("uncertain: {check}")),
            (Outcome::NotDelivered(id()), "not delivered".to_owned()),
            (
                Outcome::Unknown(id(), "said".to_owned()),
                format!("no record of it (said); it may have been delivered - {check}"),
            ),
            (
                Outcome::Unknown(id(), String::new()),
                format!("no record of it; it may have been delivered - {check}"),
            ),
            (
                Outcome::Unknown(
                    id(),
                    "notice UNCONFIRMED\n\x1b[31mre-send\x07 \u{202e}".to_owned(),
                ),
                format!(
                    "no record of it (notice UNCONFIRMED ?re-send? ?); it may have been delivered - {check}"
                ),
            ),
        ] {
            assert_eq!(outcome_line(&outcome, "lead"), line);
        }
    }

    #[test]
    fn a_long_said_is_clipped_to_one_line() {
        let said = "x".repeat(500);
        let line = outcome_line(&Outcome::Unknown("ae-1".to_owned(), said), "lead");
        assert!(line.chars().count() < 260, "{}", line.chars().count());
        assert!(!line.contains('\n') && line.starts_with("no record of it (xxx"));
    }

    /// A dressed screen's 24-bit foreground escape for a palette colour.
    fn hue(hex: &str) -> String {
        let at = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex");
        format!("\x1b[38;2;{};{};{}m", at(1), at(3), at(5))
    }

    #[test]
    fn a_dressed_screen_wears_the_prompt_tones_what_it_prints_and_keeps_lane_text_inert() {
        use crate::console::view::{Printed, Style};
        use crate::theme::Palette;
        let palette = Palette::DARCULA;
        let style = Style::resolve(true, None, None, "lead");
        let (base, big) = (Instant::now(), size(40, 24));
        let input = owner(base);
        let mut screen = Screen::styled(style.clone());
        let prompt = paint(&mut screen, "", &[], input.view(big).as_ref(), big, None);
        let want = format!(
            "\x1b[?7l\r{}to lead> \x1b[0m\x1b7\x1b8\x1b[?7h",
            hue(palette.title)
        );
        assert_eq!(
            prompt, want,
            "the prompt wears the human's hue, the cursor mark stays"
        );
        let effects = [
            Effect::Print("refused: no\nmore".to_owned()),
            Effect::Print("no record of id; check".to_owned()),
            Effect::Print("accepting input".to_owned()),
            Effect::Lane("a\x1b[2Jb\n".to_owned()),
            Printed::styled(style).lane("\x1b[0mdressed\n".to_owned()),
        ];
        let shown = paint(&mut screen, "", &effects, None, big, None);
        let said = |hex: &str, line: &str| format!("{}{line}\x1b[0m\n", hue(hex));
        let want = format!(
            "\r\x1b[J{}{}{}a\u{fffd}[2Jb\n\x1b[0mdressed\n",
            said(palette.dead, "refused: no more"),
            said(palette.waiting_agent, "no record of id; check"),
            said(palette.dim, "accepting input"),
        );
        assert_eq!(shown, want);
        let mut plain = Screen::default();
        let line = [Effect::Print("refused: no".to_owned())];
        assert_eq!(
            paint(&mut plain, "", &line, None, big, None),
            "\r\x1b[Krefused: no\n"
        );
    }

    #[test]
    fn only_the_first_row_wears_the_prompt_hue_even_when_a_later_row_starts_with_it() {
        use crate::console::view::Style;
        let style = Style::resolve(true, None, None, "lead");
        let view = View {
            rows: vec!["to lead> hi".to_owned(), "to lead> again".to_owned()],
            text_rows: 0..2,
            cursor_row: 1,
            before: "to lead> ag".to_owned(),
            anchor: "to lead> ".to_owned(),
        };
        let drawn = draw(&view, &style, None);
        let tone = hue(crate::theme::Palette::DARCULA.title);
        assert_eq!(drawn.matches("\x1b[38;2;").count(), 1, "{drawn:?}");
        assert!(
            drawn.contains(&format!("\r{tone}to lead> \x1b[0mhi\r\n")),
            "the first row wears the hue: {drawn:?}"
        );
        assert!(
            drawn.contains("\r\nto lead> ag\x1b7ain\x1b8"),
            "a later row stays plain, the cursor mark where it was: {drawn:?}"
        );
    }

    /// docs/app.md: `^Z` and `^\` are dropped and never suspend or quit, and
    /// ^V requests an image, no other unbound control byte reaches a draft.
    #[test]
    fn the_app_drops_every_other_control_byte() {
        let at = Instant::now();
        let mut app = Keys::app();
        assert_eq!(
            app.feed(b"\x1a\x1c\x02\x16a", at),
            [(Key::ImagePaste, at), (Key::Text(b"a".to_vec()), at)]
        );
    }

    /// A garbled report cannot swallow typing after the escape idle bound.
    #[test]
    fn an_overlong_mouse_report_expires_on_idle() {
        let at = Instant::now();
        let mut app = Keys::app();
        let mut report = b"\x1b[<0;".to_vec();
        report.extend(std::iter::repeat_n(b'9', 100));
        assert!(app.feed(&report, at).is_empty());
        assert!(app.idle(at + super::ESC_IDLE).is_empty());
        assert_eq!(
            app.feed(b"q", at + super::ESC_IDLE),
            [(Key::Text(b"q".to_vec()), at + super::ESC_IDLE)]
        );
    }

    #[test]
    fn plus_signed_mouse_fields_are_dropped_before_the_next_click() {
        let at = Instant::now();
        for report in [
            b"\x1b[<+0;1;1M".as_slice(),
            b"\x1b[<0;+1;1M",
            b"\x1b[<0;1;+1M",
        ] {
            let mut app = Keys::app();
            assert!(app.feed(report, at).is_empty());
            assert_eq!(
                app.feed(b"\x1b[<0;1;1M", at),
                [(
                    Key::Mouse(super::Mouse {
                        kind: super::MouseKind::Click,
                        column: 0,
                        row: 0,
                    }),
                    at
                )]
            );
        }
    }

    #[test]
    fn mouse_reports_accept_32_bytes_and_drop_33() {
        let at = Instant::now();
        let click = (
            Key::Mouse(super::Mouse {
                kind: super::MouseKind::Click,
                column: 0,
                row: 0,
            }),
            at,
        );
        for length in [32, 33] {
            let mut report = b"\x1b[<".to_vec();
            report.extend(std::iter::repeat_n(b'0', length - 8));
            report.extend_from_slice(b";1;1M");
            assert_eq!(report.len(), length);
            let mut app = Keys::app();
            let expected = if length == 32 {
                vec![click.clone()]
            } else {
                vec![]
            };
            assert_eq!(app.feed(&report, at), expected);
            assert_eq!(app.feed(b"\x1b[<0;1;1M", at), std::slice::from_ref(&click));
        }
    }

    #[test]
    fn a_partial_x10_report_expires_after_any_payload_prefix() {
        let at = Instant::now();
        for payload in 0..3 {
            let mut app = Keys::app();
            let report = &b"\x1b[M   "[..3 + payload];
            assert!(app.feed(report, at).is_empty());
            assert!(app.idle(at + super::ESC_IDLE).is_empty());
            assert_eq!(
                app.feed(b"q", at + super::ESC_IDLE),
                [(Key::Text(b"q".to_vec()), at + super::ESC_IDLE)]
            );
        }
    }

    #[test]
    fn bang_command_grammar_and_literal_at_seat_routing() {
        let seats = pair();
        for (raw, want) in [
            ("!ls", Command::Shell("ls".to_owned())),
            ("! git status ", Command::Shell("git status".to_owned())),
            ("!a\tb", Command::Shell("a\tb".to_owned())),
            ("!", Command::Refused("nothing to run after !".to_owned())),
            ("!   ", Command::Refused("nothing to run after !".to_owned())),
            ("!\t ", Command::Refused("nothing to run after !".to_owned())),
            (
                "!ls\n",
                Command::Refused("! runs one line, without control characters".to_owned()),
            ),
            (
                "!\nls",
                Command::Refused("! runs one line, without control characters".to_owned()),
            ),
            (
                "!a\nb",
                Command::Refused("! runs one line, without control characters".to_owned()),
            ),
            (
                "!a\rb",
                Command::Refused("! runs one line, without control characters".to_owned()),
            ),
            (
                "!a\x1bb",
                Command::Refused("! runs one line, without control characters".to_owned()),
            ),
            (
                "!a\0b",
                Command::Refused("! runs one line, without control characters".to_owned()),
            ),
            (
                "@lead !ls",
                Command::Ask {
                    seat: "lead".to_owned(),
                    body: "!ls".to_owned(),
                },
            ),
            (
                "@colead ! git status",
                Command::Ask {
                    seat: "colead".to_owned(),
                    body: "! git status".to_owned(),
                },
            ),
            (
                "/foo",
                Command::Refused(
                    "unknown command /foo; /help lists the commands; to send it, name a seat: @colead /foo (a line starting with ! the same way)"
                        .to_owned(),
                ),
            ),
        ] {
            assert_eq!(command_to(raw.as_bytes(), &seats, "colead"), want, "{raw:?}");
        }
    }

    #[test]
    fn bang_input_owner_emits_shell_keeps_speaker_and_readonly_refuses_preserving_draft() {
        let base = Instant::now();
        let mut input = owner(base);
        let _ = input.chunk(b"@colead hi\r", at(base, 1));
        assert_eq!(input.line().as_deref(), Some("to colead> "));

        let effects = input.chunk(b"! git status \r", at(base, 2));
        assert_eq!(
            effects,
            [Effect::Shell {
                raw: b"! git status ".to_vec(),
                line: "git status".to_owned(),
            }]
        );
        assert_eq!(
            input.line().as_deref(),
            Some("to colead> "),
            "speaker stays colead"
        );

        let empty_bang = input.chunk(b"!  \r", at(base, 3));
        assert_eq!(
            empty_bang,
            [Effect::Print("refused: nothing to run after !".to_owned())]
        );
        assert_eq!(input.draft(), "!  ", "refused ! line put back");
        let _ = input.chunk(b"\x15", at(base, 4));

        let multiline = input.chunk(b"!ls\x1b\r\r", at(base, 5));
        assert_eq!(
            multiline,
            [Effect::Print(
                "refused: ! runs one line, without control characters".to_owned()
            )]
        );
        assert_eq!(
            input.draft(),
            "!ls ",
            "multiline ! line put back (LF rendered as space)"
        );
        let _ = input.chunk(b"\x15", at(base, 6));

        let _ = input.tick(Reading::NotOwner("elsewhere".to_owned()), at(base, 7));
        let ro = input.chunk(b"!ls\r", at(base, 8));
        assert_eq!(
            ro,
            [Effect::Print(
                "refused: read-only: only /open <agent> works here - prefix h opens the owner chat"
                    .to_owned()
            )]
        );
        assert_eq!(
            input.draft(),
            "!ls",
            "read-only puts !ls back into the draft"
        );
    }

    /// ASCII and the keys `Key` documents: `^A` `^E` `^U` `^W` `^K` `^Y` `^V`, DEL and BS, CR and LF.
    #[test]
    fn typed_spells_each_control_byte_as_its_key_and_the_app_alone_drops_the_rest() {
        let at = Instant::now();
        let named: [(u8, Key); 11] = [
            (0x7f, Key::Backspace),
            (0x08, Key::Backspace),
            (0x01, Key::Home),
            (0x05, Key::End),
            (0x15, Key::ClearLine),
            (0x17, Key::KillBigWord),
            (0x0b, Key::KillToEnd),
            (0x19, Key::Yank),
            (0x16, Key::ImagePaste),
            (b'\r', Key::Enter),
            (b'\n', Key::Newline),
        ];
        let mut out = Vec::new();
        for app in [false, true] {
            for (byte, key) in &named {
                out.clear();
                typed(&mut out, *byte, app, at);
                assert_eq!(out, [(key.clone(), at)], "{byte:#04x} app={app}");
            }
        }
        for (byte, key) in [(0x09, Key::Tab), (0x03, Key::Interrupt)] {
            out.clear();
            typed(&mut out, byte, true, at);
            assert_eq!(out, [(key, at)], "{byte:#04x} in the app");
            out.clear();
            typed(&mut out, byte, false, at);
            assert_eq!(
                out,
                [(Key::Text(vec![byte]), at)],
                "{byte:#04x} in the chat"
            );
        }
        let spelled_bytes: Vec<u8> = named.iter().map(|(byte, _)| *byte).collect();
        for byte in
            (0x00..0x20).filter(|b| ![0x09, 0x03, 0x1b].contains(b) && !spelled_bytes.contains(b))
        {
            out.clear();
            typed(&mut out, byte, true, at);
            assert_eq!(out, [], "{byte:#04x} is dropped in the app");
            typed(&mut out, byte, false, at);
            assert_eq!(
                out,
                [(Key::Text(vec![byte]), at)],
                "{byte:#04x} is text in the chat"
            );
        }
        for byte in [b' ', b'a', b'~', 0xc3, 0xa9, 0xff] {
            for app in [false, true] {
                out.clear();
                typed(&mut out, byte, app, at);
                assert_eq!(out, [(Key::Text(vec![byte]), at)], "{byte:#04x} app={app}");
            }
        }
    }

    #[test]
    fn typed_joins_text_of_one_read_and_splits_it_at_another() {
        let (first, second) = (
            Instant::now(),
            Instant::now() + std::time::Duration::from_millis(5),
        );
        let mut out = Vec::new();
        for (byte, at) in [(b'a', first), (b'b', first), (b'c', second)] {
            typed(&mut out, byte, false, at);
        }
        assert_eq!(
            out,
            [
                (Key::Text(b"ab".to_vec()), first),
                (Key::Text(b"c".to_vec()), second)
            ]
        );
    }

    /// ECMA-48 5.4: a CSI is `ESC [`, parameters 0x30-0x3F, intermediates 0x20-0x2F and one
    /// final byte 0x40-0x7E; SS3 is `ESC O` and one byte; any other `ESC x` is complete.
    #[test]
    fn opened_follows_the_escape_grammar_in_both_decoders() {
        const ESC: u8 = 0x1b;
        let open_to_the_limit = [&[ESC, b'['][..], &[b'1'; 14]].concat();
        let rows: Vec<(Vec<u8>, Opened)> = vec![
            (vec![ESC], Opened::Open),
            (vec![ESC, b'['], Opened::Open),
            (vec![ESC, b'O'], Opened::Open),
            (vec![ESC, b'O', b'A'], Opened::Closed),
            (vec![ESC, b'x'], Opened::Closed),
            (vec![ESC, ESC], Opened::Closed),
            (vec![ESC, 0x7f], Opened::Closed),
            (vec![ESC, b'\r'], Opened::Closed),
            (vec![ESC, b'[', b'D'], Opened::Closed),
            (vec![ESC, b'[', b'1', b';', b'5'], Opened::Open),
            (vec![ESC, b'[', b'1', b';', b'5', b'D'], Opened::Closed),
            (vec![ESC, b'[', b' '], Opened::Open),
            (vec![ESC, b'[', b'?'], Opened::Open),
            (vec![ESC, b'[', b'@'], Opened::Closed),
            (vec![ESC, b'[', b'~'], Opened::Closed),
            (vec![ESC, b'[', 0x7f], Opened::Open),
            (open_to_the_limit.clone(), Opened::Open),
            ([&open_to_the_limit[..], b"1"].concat(), Opened::Closed),
            ([&open_to_the_limit[..], b"m"].concat(), Opened::Closed),
        ];
        for (seq, want) in rows {
            for app in [false, true] {
                assert_eq!(opened(&seq, app), want, "{seq:02x?} app={app}");
            }
        }
    }

    /// xterm ctlseqs: `ESC [ 200 ~` opens a bracketed paste in either decoder (the close
    /// `ESC [ 201 ~` alone is an ordinary complete CSI); `ESC [ <` opens an SGR mouse
    /// report and `ESC [ M` an X10 one, and only the app reads them: the chat sees a
    /// CSI still open, and a CSI whose final byte is M.
    #[test]
    fn opened_reads_the_paste_open_everywhere_and_the_mouse_openers_in_the_app_alone() {
        for app in [false, true] {
            assert_eq!(opened(PASTE_START, app), Opened::Paste);
            assert_eq!(opened(&PASTE_START[..5], app), Opened::Open);
            assert_eq!(opened(PASTE_END, app), Opened::Closed);
        }
        assert_eq!(opened(b"\x1b[<", false), Opened::Open);
        assert_eq!(opened(b"\x1b[<", true), Opened::Report);
        assert_eq!(opened(b"\x1b[M", false), Opened::Closed);
        assert_eq!(opened(b"\x1b[M", true), Opened::Legacy);
    }

    /// xterm ctlseqs: cursor keys are `CSI A..D` or `SS3 A..D`, Home and End `CSI H` `CSI F`
    /// or `SS3 H` `SS3 F` or the VT220/rxvt `~` forms; Delete `CSI 3 ~`; Page Up and Down
    /// `CSI 5 ~` and `CSI 6 ~`. Alt+Enter and Alt+Backspace are ESC and the key.
    #[test]
    fn spelled_gives_the_editing_keys_to_both_decoders_and_up_down_and_pages_to_the_app() {
        let both: &[(&[u8], Key)] = &[
            (b"\x1b[D", Key::Left),
            (b"\x1bOD", Key::Left),
            (b"\x1b[C", Key::Right),
            (b"\x1bOC", Key::Right),
            (b"\x1b[H", Key::Home),
            (b"\x1bOH", Key::Home),
            (b"\x1b[1~", Key::Home),
            (b"\x1b[7~", Key::Home),
            (b"\x1b[F", Key::End),
            (b"\x1bOF", Key::End),
            (b"\x1b[4~", Key::End),
            (b"\x1b[8~", Key::End),
            (b"\x1b[3~", Key::Delete),
            (b"\x1b\r", Key::Newline),
            (b"\x1b\n", Key::Newline),
            (b"\x1b\x7f", Key::KillWord),
            (b"\x1b\x08", Key::KillWord),
        ];
        for (seq, key) in both.iter().cloned() {
            for app in [false, true] {
                assert_eq!(spelled(seq, app), Some(key.clone()), "{seq:?} app={app}");
            }
        }
        let app_only: [(&[u8], Key); 6] = [
            (b"\x1b[A", Key::Up),
            (b"\x1bOA", Key::Up),
            (b"\x1b[B", Key::Down),
            (b"\x1bOB", Key::Down),
            (b"\x1b[5~", Key::PageUp),
            (b"\x1b[6~", Key::PageDown),
        ];
        for (seq, key) in app_only {
            assert_eq!(spelled(seq, false), None, "{seq:?} in the chat");
            assert_eq!(spelled(seq, true), Some(key), "{seq:?} in the app");
        }
        for seq in [
            &b"\x1b[1;5D"[..],
            b"\x1b[2~",
            b"\x1bx",
            b"\x1b\x1b",
            b"\x1b[201~",
            b"\x1b[<",
        ] {
            for app in [false, true] {
                assert_eq!(spelled(seq, app), None, "{seq:?} app={app}");
            }
        }
    }

    /// xterm ctlseqs: a bracketed paste ends at `ESC [ 2 0 1 ~` and nowhere else.
    #[test]
    fn paste_hold_keeps_back_only_what_may_still_close_the_paste() {
        let step = |pending: &mut Vec<u8>, bytes: &[u8]| -> Vec<Hold> {
            bytes
                .iter()
                .map(|&byte| paste_hold(pending, byte))
                .collect()
        };
        let held = |count: usize, last: Hold| -> Vec<Hold> {
            (0..count).map(|_| Hold::Held).chain([last]).collect()
        };
        let mut pending = Vec::new();
        assert_eq!(step(&mut pending, b"ab"), [Hold::Byte, Hold::Byte]);
        assert_eq!(pending, b"");
        assert_eq!(step(&mut pending, PASTE_END), held(5, Hold::Closed));
        assert_eq!(pending, b"", "the close leaves nothing held");

        // A prefix of the close that breaks is text, the byte that broke it with it.
        assert_eq!(
            step(&mut pending, b"\x1b[20x"),
            held(4, Hold::Flush(b"\x1b[20x".to_vec()))
        );
        assert_eq!(pending, b"");
        // The start of a paste inside one is text: its third digit is not the close's.
        let mut want = held(4, Hold::Flush(b"\x1b[200".to_vec()));
        want.push(Hold::Byte);
        assert_eq!(step(&mut pending, b"\x1b[200~"), want);
        // An ESC breaks a prefix and starts the next one.
        assert_eq!(
            step(&mut pending, b"\x1b[2\x1b"),
            held(3, Hold::Flush(b"\x1b[2".to_vec()))
        );
        assert_eq!(pending, b"\x1b");
        assert_eq!(step(&mut pending, b"\x1b"), [Hold::Flush(b"\x1b".to_vec())]);
        assert_eq!(pending, b"\x1b");
        assert_eq!(step(&mut pending, b"[201~"), held(4, Hold::Closed));
        assert_eq!(pending, b"");
    }
}
