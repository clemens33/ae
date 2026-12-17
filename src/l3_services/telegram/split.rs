//! One Telegram message is at most 4096 characters, so a longer text goes out as
//! numbered parts, cut at a line or a blank where there is one.

/// The most UTF-16 units one part holds: under Telegram's 4096 however it counts.
pub(super) const PART_UNITS: usize = 3900;

/// The most parts one text becomes; every part number has one digit.
pub(super) const MAX_PARTS: usize = 8;

/// The longest header that is repeated on every part, in UTF-16 units. A longer
/// one is damaged data and goes out once, as text.
const HEAD_UNITS: usize = 200;

/// The longest name between the `&` and the `;` of an entity.
const ENTITY_MAX: usize = 10;

/// What the last part says when the text does not fit in [`MAX_PARTS`].
const REST: &str = "… the rest of this message is in ae web or the chat.";

/// The messages one text becomes: the text itself when it fits, else numbered
/// parts whose chunks join to the text. `head` is the `[session] speaker` line
/// of a forwarded row, which every part repeats so that a reply to any of them
/// is routed; a text of the bridge's own has none, whatever it looks like.
pub(super) fn parts(head: Option<&str>, body: &str) -> Vec<String> {
    let whole = match head {
        Some(head) if body.is_empty() => head.to_owned(),
        Some(head) => format!("{head}\n{body}"),
        None => body.to_owned(),
    };
    if units(&whole) <= PART_UNITS {
        return vec![whole];
    }
    let repeated = head.filter(|head| units(head) <= HEAD_UNITS && !head.contains('\n'));
    let text = if repeated.is_some() {
        body
    } else {
        whole.as_str()
    };
    let number = |part: usize, of: usize| match repeated {
        Some(head) => format!("{head} ({part}/{of})\n"),
        None => format!("({part}/{of})\n"),
    };
    let room = PART_UNITS - units(&number(MAX_PARTS, MAX_PARTS));
    let mut chunks = Vec::new();
    let mut left = text;
    while !left.is_empty() && chunks.len() < MAX_PARTS {
        let (chunk, rest) = left.split_at(cut(left, room));
        chunks.push(chunk);
        left = rest;
    }
    if let Some(last) = chunks.last_mut()
        && !left.is_empty()
    {
        *last = REST;
    }
    let of = chunks.len();
    chunks
        .into_iter()
        .zip(1..)
        .map(|(chunk, part)| number(part, of) + chunk)
        .collect()
}

/// The length of `text` as Telegram's clients count it.
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Where the first chunk of `text` ends, in bytes, for a chunk of at most `room`
/// units: after the last line end in the second half of the room, else after
/// the last blank there, else at the room's edge, short of an entity.
fn cut(text: &str, room: usize) -> usize {
    let (mut used, mut line, mut blank) = (0, None, None);
    for (at, character) in text.char_indices() {
        used += units(&text[at..at + character.len_utf8()]);
        if used > room {
            return line.or(blank).unwrap_or_else(|| before_entity(text, at));
        }
        if character.is_whitespace() && used > room / 2 {
            blank = Some(at + character.len_utf8());
            if character == '\n' {
                line = blank;
            }
        }
    }
    text.len()
}

/// `end`, or the start of the `&name;` that a cut at `end` would break.
fn before_entity(text: &str, end: usize) -> usize {
    let Some(start) = text[..end].rfind('&') else {
        return end;
    };
    let after = &text.as_bytes()[start + 1..];
    let named = after
        .iter()
        .take(ENTITY_MAX + 1)
        .position(|byte| *byte == b';');
    match named {
        Some(length)
            if start + 1 + length >= end
                && length > 0
                && after[..length]
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'#') =>
        {
            start
        }
        _ => end,
    }
}

#[cfg(test)]
mod tests {
    use super::{PART_UNITS, parts, units};

    #[test]
    fn a_text_that_fits_is_one_message_and_is_not_numbered() {
        assert_eq!(parts(None, "short"), ["short"]);
        assert_eq!(parts(Some("[s] a"), ""), ["[s] a"]);
        assert_eq!(parts(Some("[s] a"), "body"), ["[s] a\nbody"]);
        let full = "x".repeat(PART_UNITS);
        assert_eq!(parts(None, &full), std::slice::from_ref(&full));
    }

    #[test]
    fn the_cut_stays_out_of_an_entity_and_keeps_a_bare_ampersand() {
        // The room of a headerless part is PART_UNITS less "(8/8)\n".
        let room = PART_UNITS - 6;
        for before in [1, 3, 5] {
            let body = format!("{}&#x1F;{}", "x".repeat(room - before), "y".repeat(100));
            let sent = parts(None, &body);
            assert_eq!(sent[0], format!("(1/2)\n{}", "x".repeat(room - before)));
        }
        let bare = format!("{}& no name;{}", "x".repeat(room - 1), "y".repeat(100));
        let sent = parts(None, &bare);
        assert_eq!(units(&sent[0]), PART_UNITS);
        assert!(sent[0].ends_with('&'), "a bare ampersand is no entity");
    }

    #[test]
    fn an_end_of_line_in_the_first_half_is_not_a_cut() {
        let body = format!("a\n{}", "x".repeat(2 * PART_UNITS));
        let sent = parts(None, &body);
        assert_eq!(units(&sent[0]), PART_UNITS);
    }

    #[test]
    fn a_text_that_needs_exactly_the_bound_keeps_all_of_it() {
        let room = PART_UNITS - 6;
        let body = "x".repeat(8 * room);
        let sent = parts(None, &body);
        assert_eq!(sent.len(), 8);
        assert!(sent[7].ends_with('x'), "no notice when all of it fits");
        let longer = parts(None, &format!("{body}z"));
        assert_eq!(longer.len(), 8);
        assert!(longer[7].ends_with(super::REST));
    }
}
