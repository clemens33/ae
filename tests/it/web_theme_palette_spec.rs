//! The colour contract in app.css. The live browser test separately verifies
//! the cascade, selectors, component wiring, and rendered contrasts.

use std::collections::BTreeMap;

type Palette<'a> = BTreeMap<&'a str, &'a str>;

const ROLES: &[&str] = &[
    "--chat-agent-bg",
    "--chat-own-bg",
    "--chat-heading",
    "--chat-strong",
    "--chat-emphasis",
    "--chat-link",
    "--chat-own-link",
    "--chat-inline-code-ink",
    "--chat-inline-code-bg",
    "--chat-block-code-ink",
    "--chat-block-code-bg",
    "--chat-marker",
    "--chat-tag",
    "--chat-own-tag",
    "--board-item-ink",
    "--board-item-bg",
];

// The palette vocabulary is normal-size text today, including headings and
// list markers. A link or heading can contain inline code. Formatted card
// turns can show the same Markdown roles on the board background.
const TEXT: &[(&str, &str)] = &[
    ("--ink", "--chat-agent-bg"),
    ("--ink", "--chat-own-bg"),
    ("--chat-heading", "--chat-agent-bg"),
    ("--chat-strong", "--chat-agent-bg"),
    ("--chat-emphasis", "--chat-agent-bg"),
    ("--chat-link", "--chat-agent-bg"),
    ("--chat-own-link", "--chat-own-bg"),
    ("--chat-inline-code-ink", "--chat-inline-code-bg"),
    ("--chat-block-code-ink", "--chat-block-code-bg"),
    ("--chat-link", "--chat-inline-code-bg"),
    ("--chat-heading", "--chat-inline-code-bg"),
    ("--chat-marker", "--chat-agent-bg"),
    ("--chat-tag", "--chat-agent-bg"),
    ("--chat-own-tag", "--chat-own-bg"),
    ("--board-item-ink", "--board-item-bg"),
    ("--chat-heading", "--board-item-bg"),
    ("--chat-strong", "--board-item-bg"),
    ("--chat-emphasis", "--board-item-bg"),
    ("--chat-link", "--board-item-bg"),
    ("--chat-marker", "--board-item-bg"),
    ("--ink", "--field"),
    ("--mute", "--rail"),
];
const BOUNDARIES: &[(&str, &str)] = &[
    ("--edge", "--field"),
    ("--edge", "--rail"),
    ("--focus", "--rail"),
    ("--need", "--board-item-bg"),
];

fn uncomment(mut css: &str) -> String {
    let mut clean = String::new();
    while let Some((before, comment)) = css.split_once("/*") {
        clean.push_str(before);
        clean.push(' ');
        css = comment
            .split_once("*/")
            .unwrap_or_else(|| panic!("unterminated CSS comment"))
            .1;
    }
    clean.push_str(css);
    clean
}

// Find a rule at the current level. The palette uses simple rules or a media
// group around one simple rule. A brace in a quoted CSS value is literal.
fn blocks(css: &str) -> Vec<(&str, &str)> {
    let mut result = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    let mut body = 0;
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in css.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(end) = quote {
            if ch == end {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '{' => {
                if depth == 0 {
                    body = index + 1;
                }
                depth += 1;
            }
            '}' => {
                assert!(depth > 0, "unexpected CSS closing brace");
                depth -= 1;
                if depth == 0 {
                    result.push((css[start..body - 1].trim(), &css[body..index]));
                    start = index + 1;
                }
            }
            _ => {}
        }
    }
    assert!(
        depth == 0 && quote.is_none(),
        "unterminated CSS block or string"
    );
    result
}

fn rule<'a>(rules: &[(&str, &'a str)], selector: &str) -> &'a str {
    let mut matching = rules.iter().filter(|(head, _)| {
        head.chars()
            .filter(|ch| !matches!(ch, '"' | '\'') && !ch.is_ascii_whitespace())
            .eq(selector.chars())
    });
    let found = matching
        .next()
        .unwrap_or_else(|| panic!("missing CSS palette rule {selector}"));
    assert!(
        matching.next().is_none(),
        "duplicate palette rule {selector}"
    );
    found.1
}

fn declarations(body: &str) -> Palette<'_> {
    body.split(';')
        .filter_map(|row| row.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
        .filter(|(name, _)| name.starts_with("--"))
        .collect()
}

fn color(palette: &Palette<'_>, token: &str) -> Option<[u8; 3]> {
    let mut current = token;
    for _ in 0..palette.len() {
        let value = palette.get(current)?;
        if let Some(alias) = value.strip_prefix("var(").and_then(|v| v.strip_suffix(')')) {
            current = alias.trim();
            continue;
        }
        let hex = value.strip_prefix('#')?;
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |at, end| u8::from_str_radix(&hex[at..end], 16).ok();
        return match hex.len() {
            3 => Some([byte(0, 1)? * 17, byte(1, 2)? * 17, byte(2, 3)? * 17]),
            6 => Some([byte(0, 2)?, byte(2, 4)?, byte(4, 6)?]),
            _ => None,
        };
    }
    None
}

fn luminance(rgb: [u8; 3]) -> f64 {
    let linear = rgb.map(|channel| {
        let srgb = f64::from(channel) / 255.0;
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
}

#[test]
fn every_web_chat_palette_defines_roles_with_readable_contrast() {
    let clean = uncomment(&super::source("app.css"));
    let rules = blocks(&clean);
    let base = declarations(rule(&rules, ":root"));
    let media = blocks(rule(&rules, "@media(prefers-color-scheme:dark)"));
    let auto_dark = declarations(rule(&media, ":root:where(:not([data-scheme=light]))"));
    let explicit_light = declarations(rule(&rules, ":root[data-scheme=light]"));
    let explicit_dark = declarations(rule(&rules, ":root[data-scheme=dark]"));
    let darcula = declarations(rule(&rules, ":root[data-scheme=darcula]"));
    assert!(!auto_dark.is_empty(), "Auto dark has no colour overrides");
    assert!(
        !explicit_dark.is_empty(),
        "explicit Dark has no colour overrides"
    );
    assert!(!darcula.is_empty(), "Darcula has no colour overrides");

    let mut errors = Vec::new();
    for (mode, media, explicit) in [
        ("Auto / light", None, None),
        ("Auto / dark", Some(&auto_dark), None),
        ("Light", None, Some(&explicit_light)),
        ("Dark / light", None, Some(&explicit_dark)),
        ("Dark / dark", Some(&auto_dark), Some(&explicit_dark)),
        ("Darcula / light", None, Some(&darcula)),
        ("Darcula / dark", Some(&auto_dark), Some(&darcula)),
    ] {
        let mut palette = base.clone();
        for overrides in [media, explicit].into_iter().flatten() {
            palette.extend(overrides);
        }
        for role in ROLES {
            if color(&palette, role).is_none() {
                errors.push(format!("{mode}: missing or unresolved {role}"));
            }
        }
        for (pairs, minimum) in [(TEXT, 4.5), (BOUNDARIES, 3.0)] {
            for &(ink, fill) in pairs {
                if let (Some(a), Some(b)) = (color(&palette, ink), color(&palette, fill)) {
                    let (a, b) = (luminance(a), luminance(b));
                    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    if ratio < minimum {
                        errors.push(format!(
                            "{mode}: {ink} on {fill} is {ratio:.4}:1 < {minimum}:1"
                        ));
                    }
                } else {
                    errors.push(format!("{mode}: cannot resolve pair {ink} on {fill}"));
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
