//! The one reader of a tmux format row: one output line, split at its format's
//! separator into exactly the fields that format renders.
//!
//! A row is kept only whole. Each format's field count sits beside its literal as
//! [`count`] of that literal, and each caller binds the fields with a fixed array
//! pattern, so a format edit that changes its separator count stops compiling at
//! the pattern instead of silently blanking or dropping rows. What a row that is
//! not whole MEANS — a dropped row, a blank pane, a refused reading — stays each
//! caller's own policy, and so does every line preparation (a carriage return,
//! an empty line, the first line only).

/// How many `separator`-separated fields `format` renders: one more than its
/// non-overlapping occurrences of `separator`, which is the count
/// `format.split(separator)` yields.
///
/// The domain is a NONEMPTY separator, which every format here uses. An empty
/// one separates nothing and counts `0`, a count no fixed pattern of a
/// multi-field format accepts.
pub(super) const fn count(format: &str, separator: &str) -> usize {
    let (text, needle) = (format.as_bytes(), separator.as_bytes());
    if needle.is_empty() {
        return 0;
    }
    let mut fields = 1;
    let mut at = 0;
    while at + needle.len() <= text.len() {
        if occurs_at(text, needle, at) {
            fields += 1;
            at += needle.len();
        } else {
            at += 1;
        }
    }
    fields
}

/// Whether `needle` occurs in `text` at byte `at`; the caller keeps
/// `at + needle.len()` within `text`.
const fn occurs_at(text: &[u8], needle: &[u8], at: usize) -> bool {
    let mut offset = 0;
    while offset < needle.len() {
        if text[at + offset] != needle[offset] {
            return false;
        }
        offset += 1;
    }
    true
}

/// The `N` fields of `line` split at EVERY `separator`, or `None` when it holds
/// fewer or more. A separator inside a field makes the row long, so such a row
/// is refused rather than read with every later field shifted.
pub(super) fn exact<'line, const N: usize>(
    line: &'line str,
    separator: &str,
) -> Option<[&'line str; N]> {
    let mut pieces = line.split(separator);
    let fields = fill(&mut pieces)?;
    pieces.next().is_none().then_some(fields)
}

/// The `N` fields of `line` split at its first `N - 1` separators, or `None`
/// when it holds fewer. The LAST field keeps every further separator, for a
/// format whose final free-text field may carry one.
pub(super) fn bounded<'line, const N: usize>(
    line: &'line str,
    separator: &str,
) -> Option<[&'line str; N]> {
    fill(&mut line.splitn(N, separator))
}

/// The `N` fields [`bounded`] would split, with every missing trailing field
/// EMPTY instead of a refusal: the picker's rows, whose display fields may be
/// absent.
pub(super) fn padded<'line, const N: usize>(line: &'line str, separator: &str) -> [&'line str; N] {
    let mut fields = [""; N];
    for (field, piece) in fields.iter_mut().zip(line.splitn(N, separator)) {
        *field = piece;
    }
    fields
}

/// The next `N` pieces, or `None` when fewer remain.
fn fill<'line, const N: usize>(
    pieces: &mut impl Iterator<Item = &'line str>,
) -> Option<[&'line str; N]> {
    let mut fields = [""; N];
    for field in &mut fields {
        *field = pieces.next()?;
    }
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::{bounded, count, exact, padded};

    const SEP: &str = " | ";

    #[test]
    fn count_is_the_split_count_of_the_literal() {
        for format in [
            "",
            "#{a}",
            "#{a} | #{b}",
            " | ",
            " |  | ",
            " | | ",
            "#{a}|#{b} | #{c}",
            "#{s/#{l:[|[:cntrl:]]}//:x} | ä | #{b}",
        ] {
            assert_eq!(count(format, SEP), format.split(SEP).count(), "{format:?}");
        }
        assert_eq!(count("a || b", "|"), 3);
    }

    #[test]
    fn an_empty_separator_counts_no_field() {
        assert_eq!(count("#{a} | #{b}", ""), 0);
        assert_eq!(count("", ""), 0);
    }

    #[test]
    fn exact_keeps_only_a_whole_row() {
        assert_eq!(exact::<3>("a | b | c", SEP), Some(["a", "b", "c"]));
        assert_eq!(exact::<3>(" |  | ", SEP), Some(["", "", ""]));
        assert_eq!(exact::<3>("a | b | ", SEP), Some(["a", "b", ""]));
        assert_eq!(exact::<3>("a|b | c", SEP), None);
        assert_eq!(exact::<3>("a | b", SEP), None);
        assert_eq!(exact::<3>("a | b | c | d", SEP), None);
        assert_eq!(exact::<3>("", SEP), None);
        assert_eq!(exact::<1>("", SEP), Some([""]));
        assert_eq!(exact::<1>("a | b", SEP), None);
    }

    #[test]
    fn bounded_gives_the_last_field_the_rest() {
        assert_eq!(bounded::<3>("a | b | c", SEP), Some(["a", "b", "c"]));
        assert_eq!(
            bounded::<3>("a | b | c | d", SEP),
            Some(["a", "b", "c | d"])
        );
        assert_eq!(bounded::<3>("a | b | ", SEP), Some(["a", "b", ""]));
        assert_eq!(bounded::<3>("a | b", SEP), None);
        assert_eq!(bounded::<3>("", SEP), None);
        assert_eq!(bounded::<1>("a | b", SEP), Some(["a | b"]));
    }

    #[test]
    fn padded_fills_missing_trailing_fields_with_empty() {
        assert_eq!(padded::<3>("a", SEP), ["a", "", ""]);
        assert_eq!(padded::<3>("a | b", SEP), ["a", "b", ""]);
        assert_eq!(padded::<3>("a | b | c | d", SEP), ["a", "b", "c | d"]);
        assert_eq!(padded::<3>("", SEP), ["", "", ""]);
    }
}
