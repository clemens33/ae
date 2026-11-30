use std::fmt::Write as _;

use super::{BASIC, Block, Reply, Rig};

#[test]
fn manual_fields_win_without_hiding_catalog_facts_or_leaking_to_a_twin() {
    let rig = Rig::new("manual");
    rig.config(
        r#"[clients]
studio = claude config_home=$HOME/.claude-studio
field = claude config_home=$HOME/.claude-field
[profiles]
author = studio --model claude-opus-5-5 --effort xhigh
twin = field --model claude-opus-5-5 --effort xhigh
memo = codex
[admission]
author = roles=chore
twin = roles=design
[roles]
design = twin
[profile_notes]
author = good=design,judge avoid=chore cost="included in plan" speed="slow but steady" checked=2026-11-30 note="checked in fixture"
memo = note="memory alone"
"#,
    );
    let picture = rig.picture();
    let author = picture.block("author");
    let twin = picture.block("twin");
    assert!(
        author.header.contains("claude-opus-5-5 xhigh") && author.header.contains("client=studio"),
        "{author:?}"
    );
    assert!(
        twin.header.contains("claude-opus-5-5 xhigh") && twin.header.contains("client=field"),
        "{twin:?}"
    );
    author.detail(r#"good for: design, judge (manual, checked 2026-11-30: "checked in fixture")"#);
    author.detail("avoid for: chore (manual, checked 2026-11-30)");
    author.detail(r#"cost: "included in plan" (manual)"#);
    author.detail(r#"speed: "slow but steady" (manual)"#);
    for block in [&author, &twin] {
        block.has("list price $4 in / $20 out per 1M");
        block.has("limit 1000000 ctx");
    }
    twin.detail("good for: no statement");
    twin.detail("speed: no source");
    assert!(
        !twin.facts().any(|fact| fact.contains("manual")),
        "{twin:?}"
    );
    let memo = picture.block("memo");
    memo.detail(r#"note (manual): "memory alone""#);
    memo.detail("good for: no statement");
    assert!(picture.err.is_empty(), "{picture:?}");
}

#[test]
fn like_is_one_hop_with_field_local_precedence_and_dates() {
    let rig = Rig::new("like");
    rig.config(
        r#"[profiles]
origin = codex
heir = codex
other = codex
grandchild = codex
unrooted = codex
badbase = codex
badheir = codex
conflict = codex
selflink = codex
[profile_notes]
origin = good=design avoid=chore checked=2026-09-10
heir = like=origin good=judge checked=2026-11-29
other = like=origin avoid=research
grandchild = like=heir
unrooted = like=missing
badbase = good=judge nonsense=yes
badheir = like=badbase
conflict = like=origin avoid=design
selflink = like=selflink
"#,
    );
    let picture = rig.picture();
    let base = picture.block("origin");
    base.detail("good for: design (manual, checked 2026-09-10)");
    base.detail("avoid for: chore (manual, checked 2026-09-10)");

    let heir = picture.block("heir");
    heir.detail("good for: judge (manual, checked 2026-11-29)");
    heir.detail("avoid for: chore (manual via like=origin, checked 2026-09-10)");
    assert!(
        !heir
            .facts()
            .any(|fact| fact.starts_with("good for: design")),
        "{heir:?}"
    );
    let other = picture.block("other");
    other.detail("good for: design (manual via like=origin, checked 2026-09-10)");
    undated(&other, "avoid for: research");
    assert!(
        !other
            .facts()
            .any(|fact| fact.starts_with("avoid for: chore")),
        "{other:?}"
    );

    for (name, reason) in [
        (
            "grandchild",
            &["itself an heir", "already inherits", "hop"][..],
        ),
        ("unrooted", &["missing", "no row", "unknown"]),
        ("badheir", &["unusable", "void", "invalid"]),
        ("conflict", &["both", "overlap", "conflict"]),
        (
            "selflink",
            &["own row", "itself", "self-reference", "cycle"],
        ),
    ] {
        void(&picture, name, reason);
    }
}

#[track_caller]
fn undated(block: &Block<'_>, start: &str) {
    assert!(
        block.facts().any(|fact| fact.starts_with(start)
            && fact.contains("manual")
            && fact.contains("undated")),
        "expected undated {start:?}: {block:?}"
    );
}

#[track_caller]
fn void(picture: &Reply, name: &str, expected_reason: &[&str]) {
    let block = picture.block(name);
    block.detail("good for: no statement");
    assert!(
        !block.facts().any(|fact| fact.contains("(manual")),
        "a void row donated a token: {block:?}"
    );
    assert!(
        picture.messages().any(|line| {
            let lower = line.to_ascii_lowercase();
            lower
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
                .any(|word| word == name)
                && lower.find(name).is_some_and(|at| {
                    let reason = &lower[at + name.len()..];
                    expected_reason.iter().any(|why| reason.contains(*why))
                })
        }),
        "expected the {name} rejection to name one of {expected_reason:?}: {picture:?}"
    );
}

#[test]
fn a_project_config_changes_neither_inventory_nor_notes() {
    let rig = Rig::new("local");
    rig.config(&format!(
        "{BASIC}[profile_notes]\nplain = good=design checked=2026-08-19\n"
    ));
    let alone = rig.picture();
    alone
        .block("plain")
        .detail("good for: design (manual, checked 2026-08-19)");
    rig.write(
        ".ae/config",
        "[profiles]\nplain = claude --model claude-opus-5-5\nextra = claude\n\
         [profile_notes]\nplain = avoid=design note=\"project poison\"\nextra = good=build\n",
    );
    assert_eq!(rig.picture(), alone);

    rig.write(
        ".ae/config",
        "[profiles]\nplain = claude\nplain = claude\n\
         [profile_notes]\nplain = unknown=project-poison\n",
    );
    assert_eq!(
        rig.picture(),
        alone,
        "even a broken project file changes nothing"
    );
}

#[test]
fn bad_notes_void_only_their_row_and_explain_the_reason() {
    let rig = Rig::new("bad");
    rig.config(
        "[profiles]\n\
         dup = codex\ntokens = codex\nunknown = codex\noverlap = codex\ndate = codex\nsurvivor = codex\n\
         [profile_notes]\n\
         dup = good=build\ndup = avoid=chore\n\
         tokens = good=build checked=2026-09-10 good=judge\n\
         unknown = good=build surprise=yes\n\
         overlap = good=build avoid=build\n\
         date = good=build checked=not-a-date\n\
         survivor = good=design checked=2026-09-10\n",
    );
    let picture = rig.picture();
    for (name, reason) in [
        ("dup", &["twice", "duplicate"][..]),
        ("tokens", &["twice", "duplicate"]),
        ("unknown", &["surprise"]),
        ("overlap", &["both", "overlap", "conflict"]),
        ("date", &["checked", "yyyy-mm-dd", "date"]),
    ] {
        void(&picture, name, reason);
    }
    picture
        .block("survivor")
        .detail("good for: design (manual, checked 2026-09-10)");
}

#[test]
fn a_role_query_annotates_without_reordering_and_leads_with_matching_avoid() {
    let rig = Rig::new("role");
    let config = "[profiles]\nzplain = codex\naflag = codex\nmend = codex\n\
         [profile_notes]\nzplain = good=build\naflag = good=judge avoid=build checked=2026-10-07\n\
         mend = avoid=chore\n";
    let ask = |role| rig.run(&["profiles", "picture", "--for", role]).picture();
    rig.config(config);
    let bare = rig.picture();
    let undeclared_build = ask("build");
    let unknown = ask("undeclared");
    rig.config(&format!("{config}[roles]\nbuild = mend, aflag, zplain\n"));
    let declared_build = ask("build");
    let names = ["zplain", "aflag", "mend"];
    let order = |picture: &Reply| {
        picture
            .out
            .lines()
            .filter(|line| !line.starts_with(char::is_whitespace))
            .filter_map(|line| {
                names
                    .iter()
                    .position(|name| line.split_whitespace().next() == Some(*name))
            })
            .collect::<Vec<_>>()
    };
    let original = order(&bare);
    assert_eq!(original.len(), names.len(), "{bare:?}");
    for picture in [&undeclared_build, &declared_build, &unknown] {
        assert_eq!(order(picture), original, "{picture:?}");
    }

    for picture in [&undeclared_build, &declared_build] {
        let flagged = picture.block("aflag");
        assert!(
            flagged.details.first().is_some_and(|line| {
                line.starts_with("avoid for build") && line.contains("(manual")
            }),
            "matching caution must be the first detail: {flagged:?}"
        );
        flagged.detail("good for: judge (manual, checked 2026-10-07)");
        assert!(
            !picture
                .block("mend")
                .facts()
                .any(|fact| fact.starts_with("avoid for build")),
            "{picture:?}"
        );
    }
    let warns_undeclared = |picture: &Reply, role: &str| {
        picture.messages().any(|line| {
            let line = line.to_ascii_lowercase();
            line.contains(role)
                && ["not declared", "no role", "unknown role", "undeclared role"]
                    .into_iter()
                    .any(|why| line.contains(why))
        })
    };
    for (picture, role) in [(&undeclared_build, "build"), (&unknown, "undeclared")] {
        assert!(
            warns_undeclared(picture, role),
            "an undeclared role gets an annotation and succeeds: {picture:?}"
        );
    }
    assert!(
        !warns_undeclared(&declared_build, "build"),
        "the roles table declares build: {declared_build:?}"
    );
}

#[test]
fn hostile_note_text_cannot_emit_controls_or_add_a_terminal_line() {
    let rig = Rig::new("hostile");
    let mut config = String::from(
        "[profiles]\n\
         multiline = codex\nescape = codex\nc0 = codex\nc1 = codex\noverlong = codex\n\
         printable = codex\nliteral = codex\nok = codex\n\
         [profile_notes]\n\
         multiline = good=judge note=\"opening\n[admission]\ninjected-physical-line = roles=build\n\
         [profile_notes]\n\
         escape = good=judge note=\"left\u{1b}]8;;https://fixture.invalid/\u{7}right\"\n\
         c0 = good=judge cost=\"left\u{d}right\"\n\
         c1 = good=judge speed=\"left\u{85}right\"\n",
    );
    writeln!(
        config,
        "overlong = good=judge note=\"{}unprinted-end\"",
        "x".repeat(4096)
    )
    .expect("format long fixture note");
    config.push_str(
        "printable = note=\"before\u{2028}\u{2029}\u{202e}\u{2066}\u{200b}after\"\n\
         literal = note=\"before\\n[admission]\\nx = roles=build after\"\n\
         ok = good=build note=\"normal note\"\n",
    );
    rig.config(&config);
    let picture = rig.picture();
    for (name, reason) in [
        ("multiline", &["quote", "newline", "line break"][..]),
        ("escape", &["control", "escape", "note"]),
        ("c0", &["control", "cost"]),
        ("c1", &["control", "speed"]),
        ("overlong", &["long", "bytes", "size"]),
    ] {
        void(&picture, name, reason);
    }

    for text in [&picture.out, &picture.err] {
        let unsafe_char = |ch: char| {
            (ch.is_control() && ch != '\n')
                || matches!(
                    ch,
                    '\u{2028}' | '\u{2029}' | '\u{202e}' | '\u{2066}' | '\u{200b}'
                )
        };
        assert!(
            !text.contains(unsafe_char),
            "unescaped terminal control: {text:?}"
        );
        assert!(
            !text
                .lines()
                .any(|line| matches!(line.trim(), "[admission]" | "x = roles=build"))
                && !text.contains("injected-physical-line")
                && !text.contains("unprinted-end"),
            "fixture text escaped the row's terminal boundary: {text:?}"
        );
    }
    let printable = picture.block("printable");
    let rendered = printable
        .facts()
        .find(|fact| fact.starts_with("note (manual):"))
        .unwrap_or_else(|| panic!("expected one safe note: {printable:?}"))
        .to_ascii_lowercase();
    assert!(
        rendered.contains("before") && rendered.contains("after"),
        "{rendered}"
    );
    for escape in ["2028", "2029", "202e", "2066", "200b"] {
        assert!(
            rendered.contains(escape),
            "missing visible escape {escape}: {rendered}"
        );
    }
    let literal = picture.block("literal");
    assert!(
        literal.facts().any(|fact| {
            fact.starts_with("note (manual):")
                && fact.contains(r"\n[admission]")
                && fact.contains(r"\nx = roles=build after")
        }),
        "literal backslashes must stay inert within a displayed note: {literal:?}"
    );
    undated(&picture.block("ok"), "good for: build");
    picture.block("ok").has("normal note");
}
