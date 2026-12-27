//! Visible single-line text for terminal output.

use std::fmt::Write as _;

/// `text` with every character that could hide, reorder or break a terminal line as a visible
/// `\u{…}` escape: each control (C0, DEL, C1, newline and tab included), the soft hyphen, the
/// bidi controls, the zero-width and invisible format characters, the line and paragraph
/// separators, the interlinear annotation and shorthand format controls, and the tag characters.
/// A backslash stays as written.
pub(crate) fn inert(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if hidden(ch) {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(ch));
        } else {
            out.push(ch);
        }
    }
    out
}

fn hidden(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{00ad}'
                | '\u{061c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{e0000}'..='\u{e007f}'
        )
}
