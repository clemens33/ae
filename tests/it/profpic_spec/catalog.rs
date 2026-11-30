//! The configs are synthetic. The dated, rights-cleared S2 snapshot is production
//! input to the command, so its planted discriminants need no injected catalog.

use super::{Block, Rig};

#[track_caller]
fn price<'a>(block: &'a Block<'_>, label: &str) -> &'a str {
    let mut prices = block.facts().filter(|fact| fact.starts_with(label));
    let price = prices
        .next()
        .unwrap_or_else(|| panic!("expected {label:?}: {block:#?}"));
    assert!(prices.next().is_none(), "two price statements: {block:#?}");
    price
}

#[track_caller]
fn limits(block: &Block<'_>, context: &str, input: &str, output: &str) {
    let mut values = block.facts().filter(|fact| fact.starts_with("limit"));
    let value = values
        .next()
        .unwrap_or_else(|| panic!("expected limits: {block:#?}"));
    let value = value.replace(',', "");
    for (amount, unit) in [(context, "ctx"), (input, "in"), (output, "out")] {
        let words = value
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty());
        assert!(
            words
                .clone()
                .zip(words.skip(1))
                .any(|pair| pair == (amount, unit)),
            "missing limit {amount} {unit}: {block:#?}"
        );
    }
    assert!(values.next().is_none(), "two limit statements: {block:#?}");
}

#[track_caller]
fn unknown(block: &Block<'_>) {
    for what in ["price", "limit"] {
        assert!(
            block
                .facts()
                .any(|fact| fact.contains(what) && fact.contains("unknown")),
            "missing explicit unknown {what}: {block:#?}"
        );
    }
    assert!(
        !block.facts().any(|fact| fact.contains('$')),
        "an unmatched profile got a price: {block:#?}"
    );
}

#[track_caller]
fn rates(detail: &str, input: &str, output: &str) {
    let (held_in, rest) = detail
        .split_once(" in / ")
        .unwrap_or_else(|| panic!("expected input and output rates: {detail:?}"));
    let (_, held_in) = held_in
        .rsplit_once('$')
        .unwrap_or_else(|| panic!("expected USD input rate: {detail:?}"));
    let (held_out, _) = rest
        .split_once(" out per 1M")
        .unwrap_or_else(|| panic!("expected a rate per million tokens: {detail:?}"));
    let held_out = held_out
        .strip_prefix('$')
        .unwrap_or_else(|| panic!("expected USD output rate: {detail:?}"));
    assert_eq!(decimal(held_in), input, "{detail:?}");
    assert_eq!(decimal(held_out), output, "{detail:?}");
}

fn decimal(word: &str) -> &str {
    if word.contains('.') {
        word.trim_end_matches('0').trim_end_matches('.')
    } else {
        word
    }
}

fn names_row(text: &str, id: &str) -> bool {
    text.split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_')))
        .any(|word| word == id)
}

#[test]
fn two_clients_for_one_model_and_effort_show_the_same_catalog_facts() {
    let rig = Rig::new("twins");
    rig.config(
        r#"[clients]
field = codex config_home=$HOME/.codex-field
studio = codex config_home=$HOME/.codex-studio
[profiles]
one = field -m gpt-6.2-sol -c model_reasoning_effort=high
two = studio -m gpt-6.2-sol -c model_reasoning_effort=high
"#,
    );
    let picture = rig.picture();
    let one = picture.block("one");
    let two = picture.block("two");
    for (block, client) in [(&one, "client=field"), (&two, "client=studio")] {
        assert!(block.header.contains("gpt-6.2-sol high"), "{block:?}");
        assert!(block.header.contains(client), "{block:?}");
        rates(price(block, "list price"), "2", "10");
        limits(block, "1050000", "922000", "128000");
    }
}

#[test]
fn bare_catalog_ids_match_exactly_and_missing_fields_remain_unknown() {
    let rig = Rig::new("exact");
    rig.config(
        r#"[profiles]
prefix = codex -m gpt-6.2-so
sol = codex -m gpt-6.2-sol
health = codex -m gpt-6.2-sol-healthcare
bare = claude --model claude-opus-5
longer = claude --model claude-opus-5-5
no_rates = codex -m lyria-3-clip-preview
"#,
    );
    let picture = rig.picture();
    unknown(&picture.block("prefix"));
    rates(price(&picture.block("sol"), "list price"), "2", "10");
    rates(price(&picture.block("health"), "list price"), "2", "10");
    rates(price(&picture.block("bare"), "list price"), "5", "25");
    rates(price(&picture.block("longer"), "list price"), "4", "20");

    let partial = picture.block("no_rates");
    assert!(
        price(&partial, "list price").contains("unknown"),
        "{partial:?}"
    );
    limits(&partial, "131072", "unknown", "65536");
}

#[test]
fn only_agy_may_drop_one_proven_effort_suffix_for_catalog_facts() {
    let rig = Rig::new("agy");
    rig.config(
        r#"[profiles]
proven = agy --model gemini-4-argon-high
unproven = agy --model gemini-4-argon-fixture
wrong_client = codex -m gemini-4-argon-high -c model_reasoning_effort=high
partial = agy --model gemini-4-argon-extra-high
exact = agy --model gemini-4-argon
"#,
    );
    let picture = rig.picture();
    let proven = picture.block("proven");
    assert!(
        proven.header.contains("gemini-4-argon-high high"),
        "{proven:?}"
    );
    rates(price(&proven, "list price"), "2", "10");
    limits(&proven, "1048576", "unknown", "32768");

    for name in ["unproven", "wrong_client", "partial"] {
        unknown(&picture.block(name));
    }
    let exact = picture.block("exact");
    rates(price(&exact, "list price"), "2", "10");
    limits(&exact, "1048576", "unknown", "32768");
}

#[test]
fn route_prices_and_limits_resolve_together_and_name_their_source_row() {
    let rig = Rig::new("route");
    rig.config(
        r#"[profiles]
canonical = "opencode --model opencode-go/gemini-4-argon-contributor#high"
fallback = "opencode --model opencode-go/deepseek-v4.1-flash#max"
free = "opencode --model opencode-go/cat-jam-free#high"
wrong_namespace = "opencode --model fixture-go/deepseek-v4.1-flash#max"
wrong_id = "opencode --model opencode-go/deepseek-v4.1-flash-1017#max"
"#,
    );
    let picture = rig.picture();
    let canonical = picture.block("canonical");
    let list_price = price(&canonical, "list price");
    rates(list_price, "2", "10");
    assert!(names_row(list_price, "gemini-4-argon"), "{canonical:?}");
    limits(&canonical, "1048576", "unknown", "32768");
    assert!(
        !canonical
            .facts()
            .any(|fact| fact.starts_with("route price")),
        "{canonical:?}"
    );

    let fallback = picture.block("fallback");
    assert!(
        fallback
            .header
            .contains("opencode-go/deepseek-v4.1-flash#max max"),
        "{fallback:?}"
    );
    rates(price(&fallback, "route price"), "0.15", "0.6");
    limits(&fallback, "1000000", "unknown", "384000");
    let free = picture.block("free");
    assert!(
        free.header.contains("opencode-go/cat-jam-free#high"),
        "{free:?}"
    );
    rates(price(&free, "route price"), "0", "0");
    limits(&free, "1048576", "unknown", "131072");
    for block in [&fallback, &free] {
        assert!(
            !block.facts().any(|fact| fact.starts_with("list price")),
            "{block:?}"
        );
    }
    for name in ["wrong_namespace", "wrong_id"] {
        unknown(&picture.block(name));
    }
}
