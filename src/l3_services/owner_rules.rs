//! The owner's standing rules for the orchestrator seat: one UTF-8 file in ae's
//! state root, read as opaque text. A launch hands the seat its content as one
//! delimited block of the launch context, and the watchdog hands a running seat
//! one `RULES UPDATE` turn when the file changes. This module owns the file's
//! name, its one reader, the fingerprint both paths compare and every text they
//! say. It interprets nothing the file holds.

use std::path::{Path, PathBuf};

use crate::store::SourceRead;

/// The file's name in ae's state root.
pub const FILE: &str = "orchestrator-rules.md";

/// The most bytes of the file a launch or the watchdog reads: a larger file is
/// refused as a whole, never cut.
pub const CAP: u64 = 16 * 1024;

/// What `rules.<slot>` records for a seat that holds no rules: the file was
/// missing, empty or refused when the launch read it, or the seat was told its
/// rules no longer apply.
pub const NONE_HELD: &str = "-";

/// The words that open the block a launch and a `RULES UPDATE` turn carry.
const HEAD: &str = "OWNER STANDING RULES (from ";

/// The line that ends the block: the seat reads everything between the heading
/// and this line as the owner's text, whatever it contains.
const END: &str = "--- END OWNER STANDING RULES ---";

/// What the owner rules file holds right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rules {
    /// No file, or an empty one.
    None,
    /// The whole file: non-empty UTF-8 text of at most [`CAP`] bytes.
    Held(String),
    /// A file ae refuses as a whole, and why: over the cap, not UTF-8, holding
    /// a NUL byte (a tool's launch argument cannot carry one), not a regular
    /// file (a symlink included, never followed) or unreadable.
    Refused(String),
}

impl Rules {
    /// What a seat that holds exactly these rules records as `rules.<slot>`:
    /// the SHA-256 of the file's bytes, or [`NONE_HELD`].
    #[must_use]
    pub fn fingerprint(&self) -> String {
        match self {
            Self::Held(text) => crate::install::sha256_hex(text.as_bytes()),
            Self::None | Self::Refused(_) => NONE_HELD.to_owned(),
        }
    }
}

/// The owner rules file of the state root `root`.
#[must_use]
pub fn path(root: &Path) -> PathBuf {
    root.join(FILE)
}

/// Read the owner rules file of the state root `root`. The path is classified
/// without following a link before anything opens, so a symlink, a directory
/// or a FIFO is refused unread.
#[must_use]
pub fn read(root: &Path) -> Rules {
    match crate::store::read_capped(&path(root), CAP) {
        Ok(SourceRead::Absent) => Rules::None,
        Ok(SourceRead::Ready(bytes)) if bytes.is_empty() => Rules::None,
        Ok(SourceRead::Ready(bytes)) if bytes.contains(&0) => {
            Rules::Refused("it holds a NUL byte".to_owned())
        }
        Ok(SourceRead::Ready(bytes)) => match String::from_utf8(bytes) {
            Ok(text) => Rules::Held(text),
            Err(_) => Rules::Refused("it is not UTF-8 text".to_owned()),
        },
        Ok(SourceRead::Invalid(what)) => {
            Rules::Refused(format!("it is {what}, not a regular file"))
        }
        Ok(SourceRead::Unreadable(why)) => Rules::Refused(format!("it cannot be read ({why})")),
        Err(_) => Rules::Refused(format!("it is larger than {} KiB", CAP / 1024)),
    }
}

/// The block: the heading with the path and the exact byte count, the file's
/// bytes, then the end line.
fn block(path: &Path, text: &str) -> String {
    format!(
        "{HEAD}{}) — {} bytes:\n{text}\n{END}",
        path.display(),
        text.len()
    )
}

/// What the launch context says of the file: the block when it holds rules,
/// else one line that names the file and why no rules apply, so the seat knows
/// where the owner's rules go.
#[must_use]
pub fn context_text(path: &Path, rules: &Rules) -> String {
    match rules {
        Rules::Held(text) => block(path, text),
        Rules::None => format!(
            "OWNER STANDING RULES: none. The owner rules file {} is missing or empty.",
            path.display()
        ),
        Rules::Refused(why) => format!(
            "OWNER STANDING RULES: none. The owner rules file {} is refused ({why}); no owner rules apply until the owner fixes it.",
            path.display()
        ),
    }
}

/// The one stderr line a launch says when it refused the file; `None` for a
/// file that is missing, empty or accepted.
#[must_use]
pub fn refusal_notice(path: &Path, rules: &Rules) -> Option<String> {
    match rules {
        Rules::Refused(why) => Some(format!(
            "ae: the owner rules file {} is refused ({why}); this launch carries no OWNER STANDING RULES",
            path.display()
        )),
        Rules::Held(_) | Rules::None => None,
    }
}

/// The watchdog's `RULES UPDATE` turn for `rules` of the file at `path`, for a
/// seat that holds other rules. A refused file sends nothing: the seat keeps
/// what it holds until the owner fixes the file.
#[must_use]
pub fn update_turn(version: &str, path: &Path, rules: &Rules) -> Option<String> {
    match rules {
        Rules::Held(text) => Some(format!(
            "RULES UPDATE (ae {version}): the owner's standing rules changed. This block replaces every OWNER STANDING RULES block you hold:\n\n{}",
            block(path, text)
        )),
        Rules::None => Some(format!(
            "RULES UPDATE (ae {version}): the owner rules file {} holds no rules now. The OWNER STANDING RULES you hold no longer apply.",
            path.display()
        )),
        Rules::Refused(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(tag: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/ae-rules-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch root");
        dir
    }

    fn refused(rules: Rules) -> String {
        match rules {
            Rules::Refused(why) => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_missing_and_an_empty_file_hold_no_rules() {
        let dir = root("none");
        assert_eq!(read(&dir), Rules::None);
        std::fs::write(path(&dir), []).expect("an empty owner file");
        assert_eq!(read(&dir), Rules::None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_whole_file_is_the_rules_up_to_the_cap_and_never_trimmed() {
        let dir = root("held");
        // "  é\n" is 5 bytes and "\n\n" is 2.
        let text = format!("  é\n{}\n\n", "x".repeat(16 * 1024 - 7));
        assert_eq!(text.len(), 16 * 1024);
        std::fs::write(path(&dir), &text).expect("a file of exactly the cap");
        assert_eq!(read(&dir), Rules::Held(text.clone()));
        std::fs::write(path(&dir), format!("{text}.")).expect("one byte over");
        assert!(refused(read(&dir)).contains("larger than 16 KiB"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_utf8_or_not_regular_is_refused_unread() {
        let dir = root("refused");
        std::fs::write(path(&dir), [b'a', 0xff]).expect("invalid UTF-8");
        assert!(refused(read(&dir)).contains("not UTF-8"));
        // A NUL is valid UTF-8 and would end the seat's launch argument early.
        std::fs::write(path(&dir), "rule\0more").expect("a NUL byte");
        assert!(refused(read(&dir)).contains("NUL byte"));
        std::fs::remove_file(path(&dir)).expect("replace it");
        std::fs::create_dir(path(&dir)).expect("a directory");
        assert!(refused(read(&dir)).contains("a directory"));
        std::fs::remove_dir(path(&dir)).expect("replace it");
        let target = dir.join("target");
        std::fs::write(&target, "linked text").expect("a link target");
        std::os::unix::fs::symlink(&target, path(&dir)).expect("a symlink");
        let why = refused(read(&dir));
        assert!(
            why.contains("a symlink") && !why.contains("linked text"),
            "{why}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_fingerprint_is_the_sha256_of_the_bytes_and_none_held_otherwise() {
        // `printf 'abc' | shasum -a 256`
        assert_eq!(
            Rules::Held("abc".to_owned()).fingerprint(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(Rules::None.fingerprint(), NONE_HELD);
        assert_eq!(Rules::Refused("why".to_owned()).fingerprint(), NONE_HELD);
    }

    #[test]
    fn the_block_carries_the_path_the_byte_count_the_bytes_and_the_end_line() {
        let p = Path::new("/state/orchestrator-rules.md");
        assert_eq!(
            context_text(p, &Rules::Held("é rule\n".to_owned())),
            "OWNER STANDING RULES (from /state/orchestrator-rules.md) — 8 bytes:\né rule\n\n--- END OWNER STANDING RULES ---"
        );
    }

    #[test]
    fn a_context_without_rules_names_the_file_and_never_the_block_heading() {
        let p = Path::new("/state/orchestrator-rules.md");
        for rules in [Rules::None, Rules::Refused("it is a symlink".to_owned())] {
            let said = context_text(p, &rules);
            assert!(said.contains("/state/orchestrator-rules.md"), "{said}");
            assert!(!said.contains(HEAD), "{said}");
            assert!(!said.contains('\n'), "one line: {said}");
        }
        assert!(refusal_notice(p, &Rules::None).is_none());
        assert!(refusal_notice(p, &Rules::Held("x".to_owned())).is_none());
        let notice = refusal_notice(p, &Rules::Refused("it is a symlink".to_owned()))
            .expect("a refusal is said");
        assert!(
            notice.starts_with("ae: ") && !notice.contains('\n'),
            "{notice}"
        );
    }

    #[test]
    fn an_update_turn_replaces_the_rules_or_says_they_no_longer_apply() {
        let p = Path::new("/state/orchestrator-rules.md");
        let held = update_turn("2026.1.1", p, &Rules::Held("Rule.".to_owned())).expect("a turn");
        assert!(held.starts_with("RULES UPDATE (ae 2026.1.1): "), "{held}");
        assert!(held.contains(
            "OWNER STANDING RULES (from /state/orchestrator-rules.md) — 5 bytes:\nRule.\n--- END"
        ));
        assert_eq!(held.matches("RULES UPDATE (ae ").count(), 1);
        let gone = update_turn("2026.1.1", p, &Rules::None).expect("a turn");
        assert!(
            gone.contains("no longer apply") && !gone.contains(HEAD),
            "{gone}"
        );
        assert!(update_turn("2026.1.1", p, &Rules::Refused("x".to_owned())).is_none());
    }
}
