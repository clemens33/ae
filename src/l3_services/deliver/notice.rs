//! The oversize-body NOTICE: what crosses the pane when the message will not.
//!
//! Ported from `ae`'s `_notice_compose`, `_notice_prepare`,
//! `_notice_reconstruct` and `_notice_prove`.
//!
//! A framed body over [`LIMIT`] bytes is not pasted. The sender writes it to
//! its own `messages/*.txt` and pastes a POINTER of at most [`NOTICE_CAP`]
//! bytes instead — and because a pointer is a delivery instruction rather than
//! the delivery itself, Enter is FORBIDDEN until the pane's visible input rows
//! prove the exact staged bytes. That proof is [`prove`], and it is the reason
//! [`reconstruct`] exists: the two modelled TUIs wrap a long row with a
//! two-space continuation indent, and `capture-pane` drops the visual wrap
//! space at the row boundary, so the rows have to be rejoined before they can
//! be compared byte for byte.
//!
//! The rejoin reinserts exactly ONE space, and only where the INTENDED bytes
//! prove one belongs. No other whitespace is normalised: this is a
//! byte-preserving proof, not a pretty-printer.

use std::path::Path;

use crate::tool::InputModel;

/// The framed-body size above which a notice replaces the paste.
pub const LIMIT: u64 = 8192;

/// The largest notice that may be treated as a small pointer.
pub const NOTICE_CAP: usize = 300;

/// What the paste will carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// The framed body itself.
    Direct,
    /// A pointer to the body file, which must be PROVEN on screen before
    /// Enter.
    Notice(String),
}

/// A notice that could not be composed as a small pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused;

/// Decide the mode for this delivery — `_notice_prepare`.
///
/// # Errors
///
/// [`Refused`]: the composed pointer would exceed [`NOTICE_CAP`], or the body
/// file is not one this composer can name. Refuses BEFORE any paste.
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen preparer's inputs, spelled out rather than bundled"
)]
pub fn prepare(
    model: InputModel,
    action: &str,
    reference: &str,
    actor: &str,
    target_session: &str,
    own_session: &str,
    body_file: &Path,
    bytes: u64,
    reply_dir: &Path,
) -> Result<Mode, Refused> {
    // Even a short context turn can become a paste chip. Recovery needs
    // every byte on screen, so those three turns always use a pointer.
    if !model.is_modelled() || (bytes <= LIMIT && !crate::watchdog::context_update(action)) {
        return Ok(Mode::Direct);
    }
    compose(
        action,
        reference,
        actor,
        body_file,
        bytes,
        target_session,
        own_session,
        reply_dir,
    )
    .map(Mode::Notice)
    .ok_or(Refused)
}

/// Compose the pointer that replaces an oversized framed body —
/// `_notice_compose`.
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen composer's inputs, spelled out rather than bundled"
)]
#[must_use]
pub fn compose(
    action: &str,
    reference: &str,
    actor: &str,
    body_file: &Path,
    bytes: u64,
    target_session: &str,
    own_session: &str,
    reply_dir: &Path,
) -> Option<String> {
    let name = body_file.file_name()?.to_str()?;
    // The store publishes `<stem>.<action>.<unique>.txt` and nothing else, so
    // this is a check on ae's own writer, not a user-supplied filename — the
    // case-insensitive comparison clippy suggests would accept a name this
    // path can never produce.
    if std::path::Path::new(name)
        .extension()
        .is_none_or(|ext| ext != "txt")
    {
        return None;
    }
    let same_session = !own_session.is_empty() && target_session == own_session;
    // The helper directories of two sessions are siblings. The saved body
    // already gives the exact reply command, including its session.
    let sibling = !same_session
        && crate::config::is_session_name(own_session)
        && reply_dir.file_name()? == own_session
        && body_file == reply_dir.join("messages").join(name);
    let location = if same_session {
        format!(" in your session dir: messages/{name}")
    } else if sibling {
        format!(": ../{own_session}/messages/{name}")
    } else {
        format!(": {}", body_file.display())
    };
    // Keep the full name and path in a narrow pane. Only a proved sibling
    // path gets the short instruction. The saved body has the reply command.
    let peer_tail = if sibling && actor.starts_with('@') && peer_action(action) {
        format!(" read it ../{own_session}/messages/{name} ⟧-⟧")
    } else {
        format!("{location} — read it first ⟧-⟧")
    };
    let notice = match action {
        "spawn" => format!(
            "{}[{reference}] LONG BODY {bytes} B{location} — read it fully, then begin ⟧-⟧",
            crate::provenance::brief(actor)
        ),
        "ask" | "review" | "reply" => {
            if reference.is_empty() {
                return None;
            }
            format!(
                "{}[{reference}] LONG BODY {bytes} B{peer_tail}",
                crate::provenance::peer(actor)
            )
        }
        // A control action keeps its own verb even as a pointer: demoting it to
        // the peer envelope would tell the reader to weigh it as a colleague's
        // message instead of stopping for it.
        "interrupt" => format!(
            "{}[-] LONG BODY {bytes} B{location} — read it first ⟧-⟧",
            crate::provenance::interrupt(actor)
        ),
        // The orchestrator seat's charter update is one submit: the pointer
        // itself says what the saved body is.
        crate::watchdog::CHARTER_UPDATE_ACTION => format!(
            "{}[-] LONG BODY {bytes} B{location} — CHARTER UPDATE (ae {}): read it ⟧-⟧",
            crate::provenance::peer(actor),
            crate::shape::VERSION
        ),
        // So is a lead-role seat's instructions update: its saved body is the
        // whole current render.
        crate::watchdog::INSTRUCTIONS_UPDATE_ACTION => format!(
            "{}[-] LONG BODY {bytes} B{location} — INSTRUCTIONS UPDATE (ae {}): read it ⟧-⟧",
            crate::provenance::peer(actor),
            crate::shape::VERSION
        ),
        // So is the owner rules update: its saved body is the whole new block.
        crate::watchdog::RULES_UPDATE_ACTION => format!(
            "{}[-] LONG BODY {bytes} B{location} — RULES UPDATE (ae {}): read it ⟧-⟧",
            crate::provenance::peer(actor),
            crate::shape::VERSION
        ),
        _ => format!(
            "{}[-] LONG BODY {bytes} B{peer_tail}",
            crate::provenance::peer(actor)
        ),
    };
    (notice.len() <= NOTICE_CAP).then_some(notice)
}

pub(crate) fn peer_action(action: &str) -> bool {
    matches!(action, "ask" | "review" | "reply" | "send")
}

/// Restore the preceding sibling wording from a freshly composed pointer.
pub(crate) fn prior_remote(text: &str) -> Option<String> {
    let (head, path) = text.strip_suffix(" ⟧-⟧")?.rsplit_once(" B read it ../")?;
    let old = format!("{head} B: ../{path} — read it first ⟧-⟧");
    (old.len() <= NOTICE_CAP).then_some(old)
}

/// Read the release from the update heading, after its provenance line,
/// or from the corresponding pointer. Only this one field may vary across
/// upgrades. The other bytes must still agree exactly.
pub(crate) fn update_release(text: &str) -> Option<&str> {
    let (_, versioned) = text.split_once(" UPDATE (ae ")?;
    let (release, _) = versioned.split_once("): ")?;
    crate::install::is_version(release).then_some(release)
}

/// Rebuild a fresh update with just the release of the original paste.
pub(crate) fn at_release(text: &str, release: &str) -> String {
    text.replacen(
        &format!(" UPDATE (ae {}): ", crate::shape::VERSION),
        &format!(" UPDATE (ae {release}): "),
        1,
    )
}

/// Reconstruct an older peer pointer for an outstanding receipt only. The
/// saved body, routing and reference must still produce exactly those bytes.
pub(crate) fn previous(
    action: &str,
    reference: &str,
    actor: &str,
    body_file: &Path,
    bytes: u64,
    same_session: bool,
) -> Option<String> {
    let name = body_file.file_name()?.to_str()?;
    let reply_dir = body_file.parent()?.parent()?;
    let path = if same_session {
        format!("messages/{name}")
    } else {
        body_file.display().to_string()
    };
    let notice = match action {
        "ask" | "review" | "reply" => {
            if reference.is_empty() {
                return None;
            }
            if same_session {
                format!(
                    "{}[{reference}] LONG BODY {bytes} B in your session dir: {path} — read it first; then run your reply helper: reply {reference} ⟧{reference}⟧",
                    crate::provenance::peer(actor)
                )
            } else {
                format!(
                    "{}[{reference}] LONG BODY {bytes} B: {path} — read it first; reply: {}/reply {reference} ⟧{reference}⟧",
                    crate::provenance::peer(actor),
                    reply_dir.display()
                )
            }
        }
        "send" => format!(
            "{}[-] LONG BODY {bytes} B in your session dir: {path} — read it first ⟧-⟧",
            crate::provenance::peer(actor)
        ),
        _ => return None,
    };
    (notice.len() <= NOTICE_CAP).then_some(notice)
}

/// Rejoin a one-line notice out of a captured input box — `_notice_reconstruct`.
#[must_use]
pub fn reconstruct(model: InputModel, capture: &str, intended: &str) -> Option<String> {
    let (segments, width) = crate::harness_state::composer_segments(capture, model);
    let rows: Vec<String> = if width.is_some() {
        crate::sgr::plain_rows(&segments)
            .lines()
            .map(str::to_owned)
            .collect()
    } else {
        capture.lines().map(strip_csi).collect()
    };
    // The head does NOT identify the live composer: the send arm's reference is
    // empty (`[-]`), so every historical send echo from the same actor repeats
    // the same head, and an ask/review echo can repeat its id too. What
    // disambiguates is the anchor the occupancy read shares — the composer is
    // the BOTTOM-MOST prompt row (`region::composer_row`). A whole-pane capture
    // may carry several notices; only the last of them is still in the box.
    let head = head_of(intended);
    if head != GENERIC_HEAD && !head_is_wellformed(&head) {
        return None;
    }
    let ornaments: &[&'static str] = match model {
        InputModel::BorderDelimited => &["❯", ">", "▌"],
        InputModel::StyleDelimited => &["›"],
        InputModel::Unmodelled => return None,
    };
    // A box scrolled past its first or last row hides rows the pointer
    // cannot vouch for, however exactly the visible rows match it.
    if model == InputModel::BorderDelimited && super::region::clipped(&segments) {
        return None;
    }
    // Direction is the disambiguator here, so this anchor asks for NO styling
    // filter on a single composer. Beside a side chat the proven ruled
    // prompt must also be live. The filter can only ever REMOVE candidates: an echo lies above
    // the box, so bottom-most already defeats it, while a live composer that
    // failed the one (synthetic, unmeasured) styling model would be skipped in
    // favour of a styled echo ABOVE it — a mis-anchor. Asking for `false` is
    // also the FAITHFUL PORT of this function before the anchor change: the old
    // scan ran over CSI-stripped rows and never filtered on styling at all. The
    // occupancy read keeps its stricter filter from the same shared rule.
    let (row_index, ornament) = super::region::composer_row(&segments, width.is_some(), ornaments)?;
    // `rows` (`capture.lines()`) and `segments` (`parse`) count each `\n` once,
    // so composer_row's line index addresses the same row here. A `\n` inside a
    // CSI or after a bare ESC would desync the two; tmux `-e` emits SGR only.
    let row = rows.get(row_index)?;
    let orn_at = row.find(ornament)?;
    // NOT redundant: composer_row judged blankness on PARSED segments, which
    // drop OSC and non-CSI escapes, while this row comes from `strip_csi`,
    // which keeps an OSC payload as text. A tmux `-e` capture emits SGR only,
    // so the two views agree there; this check keeps any divergence a refusal.
    if !super::region::is_blank(&row[..orn_at]) {
        return None;
    }
    let line = &row[orn_at + ornament.len()..];
    let line = line
        .strip_prefix(' ')
        .or_else(|| line.strip_prefix('\u{a0}'))
        .unwrap_or(line);
    // A long request id can wrap the head itself. Require a real start
    // on the prompt row. The full proof compares every byte after rejoining.
    if line.is_empty() || !intended.starts_with(line) {
        return None;
    }
    let mut candidate = line.to_owned();
    for rest in &rows[row_index + 1..] {
        let rest = rest.trim_end_matches(' ');
        if model == InputModel::StyleDelimited && super::region::is_blank(rest) {
            break;
        }
        if model == InputModel::BorderDelimited && is_rule(rest) {
            break;
        }
        let Some(part) = rest.strip_prefix("  ") else {
            break;
        };
        // Reinsert exactly the one wrap-space the intended bytes prove.
        if let Some(remainder) = intended.strip_prefix(candidate.as_str())
            && remainder.starts_with(' ')
        {
            candidate.push(' ');
        }
        candidate.push_str(part);
    }
    Some(candidate)
}

/// Does the pane show EXACTLY the notice that was staged — `_notice_prove`?
#[must_use]
pub fn prove(model: InputModel, capture: &str, intended: &str) -> bool {
    let Some(candidate) = reconstruct(model, capture, intended) else {
        return false;
    };
    let head = head_of(intended);
    if head != GENERIC_HEAD && !head_is_wellformed(&head) {
        return false;
    }
    if head == intended || !candidate.starts_with(&head) {
        return false;
    }
    if let Some(id) = bracketed_id(&head) {
        let terminal = format!("⟧{id}⟧");
        if intended.ends_with(&terminal) && !candidate.ends_with(&terminal) {
            return false;
        }
    }
    candidate == intended
}

/// The head used when the intended text carries no ` LONG BODY` marker at all.
const GENERIC_HEAD: &str = crate::provenance::PEER_HEAD;

/// The notice's head — everything before ` LONG BODY`, or [`GENERIC_HEAD`].
fn head_of(intended: &str) -> String {
    match intended.find(" LONG BODY") {
        Some(at) if at > 0 => intended[..at].to_owned(),
        _ => GENERIC_HEAD.to_owned(),
    }
}

/// Whether a head is one of the marker shapes a notice may carry.
fn head_is_wellformed(head: &str) -> bool {
    head.starts_with(crate::provenance::PEER_PREFIX)
        || ((head.starts_with(crate::provenance::BRIEF_PREFIX)
            || head.starts_with(crate::provenance::INTERRUPT_PREFIX))
            && head.ends_with(']'))
}

/// The first `[…]` group in `head`, if any — the request id sentinel.
fn bracketed_id(head: &str) -> Option<&str> {
    let open = head.find('[')?;
    let rest = &head[open + 1..];
    let close = rest.find(']')?;
    (close > 0).then(|| &rest[..close])
}

/// Is this row claude's box rule — blank but for a run of U+2500?
fn is_rule(row: &str) -> bool {
    let trimmed = super::region::trim_posix(row);
    !trimmed.is_empty() && trimmed.chars().all(|ch| ch == '─')
}

/// Drop CSI styling, keeping every printable byte — including NBSP, which is
/// data for the rejoin.
fn strip_csi(row: &str) -> String {
    let mut out = String::with_capacity(row.len());
    let mut rest = row;
    while let Some(at) = rest.find('\u{1b}') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let Some(body) = after.strip_prefix('[') else {
            // Not a CSI: drop the ESC and carry on.
            rest = after;
            continue;
        };
        // `[0-9;?]*[ -/]*[@-~]` — parameters, intermediates, one final byte.
        let mut chars = body.char_indices();
        let mut end = None;
        for (offset, ch) in chars.by_ref() {
            if matches!(ch, '0'..='9' | ';' | '?') {
                continue;
            }
            if (' '..='/').contains(&ch) {
                continue;
            }
            if ('@'..='~').contains(&ch) {
                end = Some(offset + ch.len_utf8());
            }
            break;
        }
        rest = end.map_or(body, |offset| &body[offset..]);
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        LIMIT, Mode, NOTICE_CAP, Refused, compose, head_is_wellformed, head_of, prepare, prove,
        reconstruct,
    };
    use crate::tool::InputModel;

    fn body(name: &str) -> std::path::PathBuf {
        Path::new("/m/sessions/s/messages").join(name)
    }

    #[test]
    fn a_same_session_pointer_is_session_relative_and_names_the_request() {
        let notice = compose(
            "ask",
            "ae-1",
            "lead",
            &body("ae-1.ask.abc.txt"),
            9000,
            "s",
            "s",
            Path::new("/m/sessions/s"),
        )
        .expect("a pointer");
        // How to answer stands in the body, so the pointer may leave it out.
        assert!(
            notice.starts_with(
                "⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B in your session dir: messages/ae-1.ask.abc.txt — read it first"
            ) && notice.ends_with('⟧'),
            "{notice}"
        );
    }

    #[test]
    fn a_cross_session_pointer_leads_into_the_senders_session() {
        let notice = compose(
            "review",
            "review-2",
            "lead",
            &body("review-2.review.abc.txt"),
            9000,
            "other",
            "s",
            Path::new("/m/sessions/s"),
        )
        .expect("a pointer");
        assert!(
            notice.starts_with("⟦ae:msg from lead⟧[review-2] LONG BODY 9000 B")
                && notice.contains("/s/messages/review-2.review.abc.txt — read it first")
                && notice.ends_with('⟧'),
            "`messages/` names a DIFFERENT directory in the recipient's session: {notice}"
        );
    }

    #[test]
    fn a_charter_update_pointer_names_the_update_in_one_submit_under_the_cap() {
        let name =
            "charter-1795167229-a836036f-ec62-4c39-80da-2f5d7037e502.charter-update.344a73.txt";
        let notice = compose(
            crate::watchdog::CHARTER_UPDATE_ACTION,
            "charter-1795167229-a836036f-ec62-4c39-80da-2f5d7037e502",
            "watchdog",
            &body(name),
            12_000,
            "orchestrator",
            "orchestrator",
            Path::new("/m/sessions/orchestrator"),
        )
        .expect("a pointer at a real launch id's length");
        let words = format!(
            "⟦ae:msg from watchdog⟧[-] LONG BODY 12000 B in your session dir: messages/{name} — CHARTER UPDATE (ae {}): read it",
            crate::shape::VERSION
        );
        assert!(
            notice.starts_with(&words) && notice.ends_with("⟧-⟧"),
            "{notice}"
        );
        assert!(notice.len() <= NOTICE_CAP, "{}", notice.len());
        assert!(head_is_wellformed(&head_of(&notice)), "{notice}");
    }

    #[test]
    fn an_instructions_update_pointer_fits_a_six_digit_body_and_thirteen_byte_release() {
        let reference = "context-1795167229-a836036f-ec62-4c39-80da-2f5d7037e502";
        let name = format!("{reference}.instructions-update.344a73.txt");
        let version = crate::shape::VERSION;
        // Charge the missing release bytes to the filename to exercise the
        // real cap check without requiring an injectable version.
        let padding = "x".repeat(13usize.saturating_sub(version.len()));
        let path = body(&format!("{padding}{name}"));
        let notice = compose(
            "instructions-update",
            reference,
            "watchdog",
            &path,
            999_999,
            "s",
            "s",
            Path::new("/m/sessions/s"),
        )
        .expect("the real cap must leave room for a thirteen byte release");
        assert!(notice.starts_with("⟦ae:msg from watchdog⟧[-] LONG BODY 999999 B"));
        assert!(notice.contains(&format!("messages/{padding}{name}")));
        assert!(notice.contains(&format!("INSTRUCTIONS UPDATE (ae {version})")));
        assert!(notice.len() <= NOTICE_CAP);
        assert!(head_is_wellformed(&head_of(&notice)));
    }

    #[test]
    fn a_rules_update_pointer_names_the_update_in_one_submit_under_the_cap() {
        let name = "rules-1795167229-a836036f-ec62-4c39-80da-2f5d7037e502.rules-update.344a73.txt";
        let notice = compose(
            crate::watchdog::RULES_UPDATE_ACTION,
            "rules-1795167229-a836036f-ec62-4c39-80da-2f5d7037e502",
            "watchdog",
            &body(name),
            12_000,
            "orchestrator",
            "orchestrator",
            Path::new("/m/sessions/orchestrator"),
        )
        .expect("a pointer at a real launch id's length");
        let words = format!(
            "⟦ae:msg from watchdog⟧[-] LONG BODY 12000 B in your session dir: messages/{name} — RULES UPDATE (ae {}): read it",
            crate::shape::VERSION
        );
        assert!(
            notice.starts_with(&words) && notice.ends_with("⟧-⟧"),
            "{notice}"
        );
        assert!(notice.len() <= NOTICE_CAP, "{}", notice.len());
        assert!(head_is_wellformed(&head_of(&notice)), "{notice}");
    }

    #[test]
    fn a_context_turn_is_a_pointer_at_every_size_and_a_short_send_is_not() {
        // A tool folds a text of a few rows into a chip, which `resubmit`
        // cannot prove. A pointer of one line stands in the box as it is.
        let mode = |action: &str| {
            prepare(
                InputModel::BorderDelimited,
                action,
                "",
                "watchdog",
                "s",
                "s",
                &body("msg-x.update.abc.txt"),
                400,
                Path::new("/m/sessions/s"),
            )
        };
        for action in [
            crate::watchdog::CHARTER_UPDATE_ACTION,
            crate::watchdog::INSTRUCTIONS_UPDATE_ACTION,
            crate::watchdog::RULES_UPDATE_ACTION,
        ] {
            assert!(matches!(mode(action), Ok(Mode::Notice(_))), "{action}");
        }
        assert_eq!(mode("send"), Ok(Mode::Direct));
    }

    #[test]
    fn the_other_arms_keep_their_own_authority_at_notice_size() {
        let task = compose(
            "spawn",
            "t1",
            "ae",
            &body("t1.spawn.abc.txt"),
            9000,
            "s",
            "s",
            Path::new("/m/sessions/s"),
        )
        .expect("a pointer");
        assert!(
            task.starts_with(&format!(
                "{}[t1] LONG BODY 9000 B",
                crate::provenance::brief("ae")
            )) && task.contains("then begin ⟧")
                && task.ends_with('⟧'),
            "a spawn is an INSTRUCTION, not transcript chat: {task}"
        );
        // An oversize INTERRUPT keeps the control-action verb: the peer head
        // would tell the reader to weigh it as a colleague's message.
        let interrupted = compose(
            "interrupt",
            "",
            "lead",
            &body("msg-x.interrupt.abc.txt"),
            9000,
            "s",
            "s",
            Path::new("/m/sessions/s"),
        )
        .expect("a pointer");
        assert!(
            interrupted.starts_with(&format!(
                "{}[-] LONG BODY 9000 B",
                crate::provenance::interrupt("lead")
            )) && interrupted.ends_with("read it first ⟧-⟧"),
            "{interrupted}"
        );
        assert!(head_is_wellformed(&head_of(&interrupted)), "{interrupted}");
        // A plain send is the peer arm's refless default.
        let bare = compose(
            "send",
            "",
            "lead",
            &body("msg-x.send.abc.txt"),
            9000,
            "s",
            "s",
            Path::new("/m/sessions/s"),
        )
        .expect("a pointer");
        assert!(
            bare.starts_with("⟦ae:msg from lead⟧[-]") && bare.ends_with("⟧-⟧"),
            "{bare}"
        );
        assert_eq!(
            compose(
                "ask",
                "",
                "lead",
                &body("x.ask.a.txt"),
                9000,
                "s",
                "s",
                Path::new("/m")
            ),
            None,
            "a tracked pointer with no id has no reply contract to name"
        );
        assert_eq!(
            compose(
                "ask",
                "r",
                "lead",
                &body("x.ask.a.log"),
                9000,
                "s",
                "s",
                Path::new("/m")
            ),
            None,
            "the store publishes `.txt`; anything else is not its record"
        );
    }

    #[test]
    fn a_pointer_that_would_not_be_small_is_refused_before_any_paste() {
        let session = "s".repeat(128);
        let home = Path::new("/m/sessions").join(&session);
        let id = "ae-20261229T110540Z-0f3ad3ed";
        let long = home.join("messages").join(format!("{id}.ask.2ab5d8.txt"));
        assert_eq!(
            compose(
                "ask",
                id,
                &format!("{session}:colead"),
                &long,
                9000,
                "other",
                &session,
                &home
            ),
            None,
            "the body stays recoverable where it is; nothing is pasted"
        );
    }

    #[test]
    fn only_an_oversize_body_to_a_modelled_tool_becomes_a_pointer() {
        let file = body("ae-1.ask.abc.txt");
        let call = |model, bytes| {
            prepare(
                model,
                "ask",
                "ae-1",
                "lead",
                "s",
                "s",
                &file,
                bytes,
                Path::new("/m/sessions/s"),
            )
        };
        assert_eq!(
            call(InputModel::BorderDelimited, LIMIT),
            Ok(Mode::Direct),
            "at the limit, not over it"
        );
        assert!(matches!(
            call(InputModel::BorderDelimited, LIMIT + 1),
            Ok(Mode::Notice(_))
        ));
        assert!(matches!(
            call(InputModel::StyleDelimited, LIMIT + 1),
            Ok(Mode::Notice(_))
        ));
        assert_eq!(
            call(InputModel::Unmodelled, LIMIT + 1),
            Ok(Mode::Direct),
            "an unmodelled TUI has no sensor, so the on-screen proof cannot be taken"
        );
        let unnameable = Path::new("/m/messages/r.ask.a.log");
        assert_eq!(
            prepare(
                InputModel::BorderDelimited,
                "ask",
                "ae-1",
                "lead",
                "s",
                "s",
                unnameable,
                LIMIT + 1,
                Path::new("/m")
            ),
            Err(Refused)
        );
    }

    /// A claude box, wrapping the pointer across rows with the TWO-SPACE
    /// continuation indent both modelled TUIs draw — and `capture-pane` drops
    /// the visual wrap space at the row boundary, which is the whole reason
    /// the rejoin exists.
    fn wrapped(head: &str, rest: &[&str]) -> String {
        let mut region = String::from("transcript\n\u{1b}[1m❯\u{1b}[0m ");
        region.push_str(head);
        region.push('\n');
        for row in rest {
            region.push_str("  ");
            region.push_str(row);
            region.push('\n');
        }
        region.push_str(&"─".repeat(60));
        region.push_str("\n  model\n");
        region
    }

    #[test]
    fn a_wrapped_pointer_is_rejoined_with_exactly_the_wrap_space_the_bytes_prove() {
        let intended = "⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B in your session dir: messages/ae-1.ask.abc.txt — read it first ⟧ae-1⟧";
        // The wrap falls INSIDE a word: no space belongs there.
        let inside = wrapped(
            "⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B in your session dir: messages/ae-1.ask.a",
            &["bc.txt — read it first ⟧ae-1⟧"],
        );
        assert_eq!(
            reconstruct(InputModel::BorderDelimited, &inside, intended).as_deref(),
            Some(intended)
        );
        assert!(prove(InputModel::BorderDelimited, &inside, intended));
        // The wrap falls AT a space: exactly one is reinserted.
        let at_space = wrapped(
            "⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B in your session dir:",
            &["messages/ae-1.ask.abc.txt — read it first ⟧ae-1⟧"],
        );
        assert_eq!(
            reconstruct(InputModel::BorderDelimited, &at_space, intended).as_deref(),
            Some(intended)
        );
        assert!(prove(InputModel::BorderDelimited, &at_space, intended));
    }

    #[test]
    fn a_live_composer_wins_over_a_transcript_echo_of_an_earlier_notice() {
        // A send notice has NO request id (the `[-]` sentinel), so a whole-pane
        // capture can carry several rows with the SAME head — the historical
        // echo sits ABOVE the live box. The proof must anchor on the composer,
        // the bottom-most prompt row, exactly as the occupancy read does: a
        // top-down scan takes the oldest echo and fails the send it should
        // confirm.
        let intended = "⟦ae:msg from worker⟧[-] LONG BODY 9000 B in your session dir: messages/new.send.bb.txt — read it first ⟧-⟧";
        let old = "⟦ae:msg from worker⟧[-] LONG BODY 12345 B in your session dir: messages/old.send.aa.txt — read it first ⟧-⟧";
        let capture = format!(
            "\u{1b}[2m❯\u{1b}[0m {old}\ntranscript row\n\u{1b}[1m❯\u{1b}[0m {intended}\n{}\n  model  ~/x\n",
            "─".repeat(60)
        );
        assert_eq!(
            reconstruct(InputModel::BorderDelimited, &capture, intended).as_deref(),
            Some(intended),
            "the live composer, not the echo above it"
        );
        assert!(prove(InputModel::BorderDelimited, &capture, intended));
    }

    #[test]
    fn a_wider_ornament_echo_does_not_capture_the_notice_anchor() {
        // The anchor list is the occupancy read's own (["❯", ">", "▌"]), so a
        // `>` transcript echo carrying the SAME head — above the live composer —
        // must not be mistaken for the box. Before the shared anchor a lone-`❯`
        // reconstruct skipped this row by luck; after the widening it must lose
        // to the bottom-most row on purpose.
        let intended = "⟦ae:msg from worker⟧[-] LONG BODY 9000 B in your session dir: messages/new.send.cc.txt — read it first ⟧-⟧";
        let old = "⟦ae:msg from worker⟧[-] LONG BODY 12345 B in your session dir: messages/old.send.dd.txt — read it first ⟧-⟧";
        let capture = format!(
            "> {old}\ntranscript row\n\u{1b}[1m❯\u{1b}[0m {intended}\n{}\n  model  ~/x\n",
            "─".repeat(60)
        );
        assert_eq!(
            reconstruct(InputModel::BorderDelimited, &capture, intended).as_deref(),
            Some(intended),
            "the bottom-most row wins even when an echo uses another ornament"
        );
        assert!(prove(InputModel::BorderDelimited, &capture, intended));
    }

    #[test]
    fn a_codex_echo_above_the_box_never_captures_the_notice_anchor() {
        // Direction, not styling, defeats an echo: the anchor is the BOTTOM-MOST
        // ornament row. The live composer here is deliberately PLAIN — the one
        // styling model (codex bold-not-dim) is synthetic and unmeasured, and
        // filtering on it here would be NEW behaviour, not a port: the
        // pre-change scan never filtered on styling at all.
        let intended = "⟦ae:msg from worker⟧[-] LONG BODY 9000 B in your session dir: messages/new.send.ee.txt — read it first ⟧-⟧";
        let old = "⟦ae:msg from worker⟧[-] LONG BODY 12345 B in your session dir: messages/old.send.ff.txt — read it first ⟧-⟧";
        let capture =
            format!("\u{1b}[1;2m›\u{1b}[0m {old}\ntranscript\n› {intended}\n\n  gpt  ~/x\n");
        assert_eq!(
            reconstruct(InputModel::StyleDelimited, &capture, intended).as_deref(),
            Some(intended),
            "the bottom-most row wins; styling is not this anchor's question"
        );
        assert!(prove(InputModel::StyleDelimited, &capture, intended));
        // A cleared box below the echo is NOT a staged notice, whatever the
        // echo above still says.
        let cleared =
            format!("\u{1b}[1;2m›\u{1b}[0m {old}\ntranscript\n\u{1b}[1m›\u{1b}[0m\n\n  gpt  ~/x\n");
        assert_eq!(
            reconstruct(InputModel::StyleDelimited, &cleared, intended),
            None
        );
        assert!(!prove(InputModel::StyleDelimited, &cleared, intended));
    }

    /// A pointer whose visible bytes match exactly is still no proof when the
    /// box is scrolled past its end: the `↓` rule proves rows the capture hides.
    #[test]
    fn a_pointer_in_a_box_scrolled_past_its_end_is_not_proven() {
        let intended = "⟦ae:msg from worker⟧[-] LONG BODY 9000 B in your session dir: messages/new.send.bb.txt — read it first ⟧-⟧";
        let rule = "─".repeat(60);
        let footer = "  ⏵⏵ bypass permissions on (shift+tab to cycle)";
        let closed = format!("transcript\n{rule}\n❯ {intended}\n{rule}\n{footer}\n");
        assert!(
            prove(InputModel::BorderDelimited, &closed, intended),
            "control"
        );
        let scrolled = format!(
            "transcript\n{rule}\n❯ {intended}\n─── ↓ 2 more {}\n{footer}\n",
            "─".repeat(47)
        );
        assert_eq!(
            reconstruct(InputModel::BorderDelimited, &scrolled, intended),
            None
        );
        assert!(!prove(InputModel::BorderDelimited, &scrolled, intended));
    }

    #[test]
    fn a_clipped_head_or_tail_is_not_proven() {
        let intended = "⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B in your session dir: messages/ae-1.ask.abc.txt — read it first ⟧ae-1⟧";
        // The terminal sentinel is missing: the pointer is cut short.
        let clipped = wrapped(
            "⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B in your session dir: messages/ae-1.ask.a",
            &["bc.txt — read it first"],
        );
        assert!(!prove(InputModel::BorderDelimited, &clipped, intended));
        // The head is not on any prompt row: a transcript line carrying the
        // same bytes is not the input box.
        let transcript = format!(
            "{intended}\n\u{1b}[1m❯\u{1b}[0m\u{a0}\n{}\n",
            "─".repeat(60)
        );
        assert_eq!(
            reconstruct(InputModel::BorderDelimited, &transcript, intended),
            None
        );
        assert!(!prove(InputModel::BorderDelimited, &transcript, intended));
        // An unmodelled tool has no ornament to anchor on.
        assert!(!prove(
            InputModel::Unmodelled,
            &wrapped(intended, &[]),
            intended
        ));
    }

    #[test]
    fn a_codex_box_ends_at_a_blank_row_where_a_claude_box_ends_at_its_border() {
        let intended = "⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B: /m/x.ask.a.txt — read it first; reply: /m/reply ae-1 ⟧ae-1⟧";
        let region = "transcript\n\u{1b}[1m›\u{1b}[0m ⟦ae:msg from lead⟧[ae-1] LONG BODY 9000 B: /m/x.ask.a.txt — read it first; reply: /m/reply\n  ae-1 ⟧ae-1⟧\n\n  gpt  ~/x\n";
        assert!(
            prove(InputModel::StyleDelimited, region, intended),
            "{region:?}"
        );
    }
}
