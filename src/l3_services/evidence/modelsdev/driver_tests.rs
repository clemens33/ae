//! Driver cases of the models.dev adapter (P2a): bytes in, cells out.

use super::{CELLS_MAX, Cell, MAX_BODY, Refusal, citation, parse, split};
use crate::json::Value;

const MODEL: &str = "anthropic/claude-opus-5-5";

/// A body of one model with `rows`.
fn body(rows: &[String]) -> String {
    format!(
        r#"{{"{MODEL}":{{"id":"{MODEL}","benchmarks":[{}]}}}}"#,
        rows.join(",")
    )
}

/// One row: a control row named `name` with `extra` members.
fn row(name: &str, extra: &str) -> String {
    format!(r#"{{"name":"{name}","score":1.50,"source":"https://x.test/p"{extra}}}"#)
}

/// `bad` beside 19 valid rows, so one malformed row is exactly 5 %.
fn beside(bad: &str) -> String {
    let mut rows: Vec<String> = (0..19).map(|at| row(&format!("Fill-{at}"), "")).collect();
    rows.push(bad.to_owned());
    body(&rows)
}

fn cells(body: &str) -> Vec<Cell> {
    parse(body.as_bytes()).expect("accepted body").cells
}

fn names(body: &str) -> Vec<String> {
    cells(body).into_iter().map(|cell| cell.name).collect()
}

#[test]
fn p2a_the_variant_table_selects_one_whole_effort_segment() {
    for (variant, effort, rest) in [
        ("xhigh", Some("xhigh"), &[][..]),
        ("xhigh effort; no fallback", Some("xhigh"), &["no fallback"]),
        (
            "reasoning effort high, with tools",
            Some("high"),
            &["with tools"],
        ),
        (
            "low; with tools; no fallback",
            Some("low"),
            &["with tools", "no fallback"],
        ),
        (
            "highest available effort",
            None,
            &["highest available effort"],
        ),
        ("reasoning_effort=100", None, &["reasoning_effort=100"]),
        ("", None, &[]),
        (" ; , ", None, &[]),
        ("high; xhigh", None, &["high", "xhigh"]),
        ("high high", None, &["high high"]),
        ("high xhigh", None, &["high xhigh"]),
        ("promax", None, &["promax"]),
        ("_32K", None, &["_32K"]),
        ("XHIGH", None, &["XHIGH"]),
        (
            "reasoning effort max effort",
            None,
            &["reasoning effort max effort"],
        ),
    ] {
        let (got, conditions) = split(variant);
        assert_eq!(got.as_deref(), effort, "{variant}");
        assert_eq!(conditions, rest, "{variant}");
    }
    let held = cells(&body(&[
        row("A", r#","variant":"max effort; x""#),
        row("B", ""),
    ]));
    assert_eq!(held[0].effort.as_deref(), Some("max"));
    assert_eq!(held[0].conditions, ["x"]);
    assert_eq!((&held[1].effort, held[1].conditions.len()), (&None, 0));
}

#[test]
fn p2a_every_field_is_kept_as_written_and_no_score_is_rescaled() {
    let full = r#","metric":"accuracy","version":"7.1","dataset":"amber","harness":"rig","date":"2026-10-15""#;
    let held = cells(&body(&[row("Full", full)]));
    assert_eq!(
        held,
        [Cell {
            model: MODEL.to_owned(),
            effort: None,
            name: "Full".to_owned(),
            version: Some("7.1".to_owned()),
            dataset: Some("amber".to_owned()),
            value: "1.50".to_owned(),
            unit: Some("accuracy".to_owned()),
            conditions: Vec::new(),
            harness: Some("rig".to_owned()),
            source: "https://x.test/p".to_owned(),
            measured: Some("2026-10-15".to_owned()),
        }]
    );
    for score in ["-0", "0", "17.250", "1e2", "-3"] {
        let text = row("S", "").replace("1.50", score);
        assert_eq!(cells(&body(&[text]))[0].value, score);
    }
}

/// The source's schema has a string score and a month date: both are kept as written.
#[test]
fn p2a_a_decimal_string_and_a_month_are_kept_verbatim() {
    for score in ["17.250", "-0", "0", "63.20", "-3.0"] {
        let text = row("S", "").replace("1.50", &format!("\"{score}\""));
        assert_eq!(cells(&body(&[text]))[0].value, score);
    }
    for date in ["2026-10", "2026-12", "2024-02-29", "2026-10-15"] {
        let held = cells(&body(&[row("D", &format!(r#","date":"{date}""#))]));
        assert_eq!(held[0].measured.as_deref(), Some(date));
        assert!(held[0].admissible(), "{date}");
    }
    let mut rows: Vec<String> = (0..10).map(|at| row(&format!("N-{at}"), "")).collect();
    rows.extend(
        (0..10)
            .map(|at| row(&format!("S-{at}"), r#","date":"2026-10""#).replace("1.50", "\"1.50\"")),
    );
    assert_eq!(cells(&body(&rows)).len(), 20, "none of them is malformed");
}

#[test]
fn p2a_the_body_cap_is_exact() {
    let mut text = body(&[row("Cap", "")]).into_bytes();
    text.resize(MAX_BODY, b' ');
    assert_eq!(parse(&text).map(|parsed| parsed.cells.len()), Ok(1));
    text.push(b' ');
    assert_eq!(parse(&text), Err(Refusal::TooLarge));
}

/// Containers: the document, the model and `depth - 2` arrays in ignored metadata.
fn nested(depth: usize) -> String {
    let (open, close) = ("[".repeat(depth - 2), "]".repeat(depth - 2));
    format!(
        r#"{{"{MODEL}":{{"meta":{open}{close},"benchmarks":[{}]}}}}"#,
        row("N", "")
    )
}

#[test]
fn p2a_a_defect_anywhere_refuses_the_whole_body() {
    assert_eq!(names(&nested(64)), ["N"]);
    let good = body(&[row("G", "")]);
    for bad in [
        nested(65),
        nested(80),
        good.replacen(r#""id":"#, r#""id":0,"id":"#, 1),
        good.replacen(
            r#""benchmarks":"#,
            r#""meta":{"a":1,"a":2},"benchmarks":"#,
            1,
        ),
        format!("[{good}]"),
        "7".to_owned(),
        good[..good.len() - 1].to_owned(),
        format!("{good}{good}"),
        format!(r#"{{"{MODEL}":[]}}"#),
        format!(r#"{{"{MODEL}":null}}"#),
        format!(r#"{{"{MODEL}":{{"benchmarks":{{}}}}}}"#),
        format!(r#"{{"{MODEL}":{{"benchmarks":null}}}}"#),
    ] {
        assert_eq!(parse(bad.as_bytes()), Err(Refusal::Malformed), "{bad}");
    }
    let mut broken = good.clone().into_bytes();
    let at = good.find('G').expect("control");
    broken[at] = 0xff;
    assert_eq!(parse(&broken), Err(Refusal::Malformed));
    assert_eq!(names(&good), ["G"]);
    let beside_plain = good.replacen('{', r#"{"plain/model":{"id":"plain/model"},"#, 1);
    assert_eq!(names(&beside_plain), ["G"]);
    assert_eq!(parse(b"{}").map(|parsed| parsed.cells), Ok(Vec::new()));
}

#[test]
fn p2a_malformed_rows_are_counted_and_more_than_five_percent_refuse() {
    let long = "x".repeat(513);
    for bad in [
        "7".to_owned(),
        r#"{"score":1,"source":"https://x.test/"}"#.to_owned(),
        row("", ""),
        row("  ", ""),
        row("B", "").replace("1.50", "\"1e2\""),
        row("B", "").replace("1.50", "\"63.2%\""),
        row("B", "").replace("1.50", "\" 1\""),
        row("B", "").replace("1.50", "\"+1\""),
        row("B", "").replace("1.50", "\"01\""),
        row("B", "").replace("1.50", "\"\""),
        row("B", "").replace("1.50", &format!("\"{}\"", "1".repeat(65))),
        row("B", "").replace("1.50", "false"),
        row("B", "").replace("1.50", &"1".repeat(65)),
        row("B", "").replace(r#""https://x.test/p""#, "7"),
        row("B", r#","variant":null"#),
        row("B", r#","metric":7"#),
        row("B", r#","date":"2026-13-01""#),
        row("B", r#","date":"2026-13""#),
        row("B", r#","date":"2026-00""#),
        row("B", r#","date":"2026-1""#),
        row("B", r#","date":"2026""#),
        row("B", r#","date":"2026-02-30""#),
        row("B", &format!(r#","variant":"{long}""#)),
        row(&long, ""),
        row("B", &format!(r#","harness":"{long}""#)),
        // A malformed row stays malformed whatever its citation or name would exclude.
        row("X-AA", r#","metric":7"#),
    ] {
        let parsed = parse(beside(&bad).as_bytes()).expect("exactly 5 %");
        assert_eq!((parsed.cells.len(), parsed.malformed), (19, 1), "{bad}");
        let alone = body(&[row("A", ""), bad.clone()]);
        assert_eq!(parse(alone.as_bytes()), Err(Refusal::Malformed), "{bad}");
    }
    for good in [
        row(&"x".repeat(512), ""),
        row("B", &format!(r#","harness":"{}""#, "x".repeat(512))),
        row("B", "").replace("1.50", &"1".repeat(64)),
        row("B", "").replace("1.50", &format!("\"{}\"", "1".repeat(64))),
    ] {
        assert_eq!(cells(&body(&[good])).len(), 1);
    }
    for key in ["bare", "/id", "space/", "/"] {
        let unkeyed = body(&[row("K", "")]).replacen(MODEL, key, 1);
        assert_eq!(parse(unkeyed.as_bytes()), Err(Refusal::Malformed), "{key}");
    }
}

/// `count` compact rows over one model, as driver-cases.md spells them, without the base-36
/// identity `aa`: a whole `AA` token is excluded.
fn compact(count: usize) -> String {
    let rows: Vec<String> = (1..)
        .filter(|at| *at != 10 * 36 + 10)
        .take(count)
        .map(|at: usize| {
            let mut name = String::new();
            let mut left = at;
            while left > 0 {
                name.insert(
                    0,
                    char::from_digit(u32::try_from(left % 36).expect("digit"), 36)
                        .expect("base 36"),
                );
                left /= 36;
            }
            format!(r#"{{"name":"{name}","score":1,"source":"https://x.test/"}}"#)
        })
        .collect();
    body(&rows)
}

#[test]
fn p2a_the_record_cap_is_exact() {
    let most = compact(CELLS_MAX);
    assert!(most.len() < MAX_BODY, "{}", most.len());
    assert_eq!(cells(&most).len(), CELLS_MAX);
    let over = compact(CELLS_MAX + 1);
    assert!(over.len() < MAX_BODY, "{}", over.len());
    assert_eq!(parse(over.as_bytes()), Err(Refusal::TooLarge));
}

#[test]
fn p2a_an_unusable_citation_drops_its_cell_alone() {
    let tail = |total: usize| {
        format!(
            "https://x.test/{}",
            "p".repeat(total - "https://x.test/".len())
        )
    };
    let cited = |url: &str| format!(r#"{{"name":"Cited","score":1,"source":"{url}"}}"#);
    for url in [
        "http://x.test/p",
        "HTTPS://x.test/p",
        "https://user@x.test/p",
        "https://user:pw@x.test/p",
        "https:///p",
        "https://",
        "https://?q",
        "https://x.test/a b",
        "https://x.test/\\u0007",
        "https://x.test/\\u00e9",
        "https://x.test\\\\@y.test/",
        "https://x..test/",
        "https://.x.test/",
        "https://x_y.test/",
        "https://x.test:99999/",
        "https://x.test:+80/",
        "https://x.test:/",
        "https://x.test/%zz",
        "https://x.test/%4",
        "https://x%2etest/",
        "https://artificialanalysis%2eai/p",
        "https://%61rtificialanalysis.ai/p",
        "https://[::1/p",
        "https://[gggg::1]/p",
        "https://[::1]x/p",
        "https://x.test/[p]",
        "https://x.test/#a#b",
        tail(301).as_str(),
    ] {
        let parsed = parse(body(&[row("Control", ""), cited(url)]).as_bytes()).expect(url);
        let kept: Vec<&str> = parsed.cells.iter().map(|cell| cell.name.as_str()).collect();
        assert_eq!((kept, parsed.uncited), (vec!["Control"], 1), "{url}");
    }
    let missing = r#"{"name":"M","score":1}"#.to_owned();
    let parsed = parse(body(&[row("Control", ""), missing]).as_bytes()).expect("missing");
    assert_eq!(
        (parsed.cells.len(), parsed.uncited, parsed.malformed),
        (1, 1, 0)
    );
    for (url, shown) in [
        (tail(300).as_str(), None),
        ("https://x.test", Some("x.test")),
        ("https://X.Test:8443/a%2Fb?q=1#f", Some("x.test:8443/a%2Fb")),
        ("https://[2001:DB8::1]:8443/p", Some("[2001:db8::1]:8443/p")),
        ("https://x.test./p", Some("x.test./p")),
        ("https://x.test/@p:a/(b)", Some("x.test/@p:a/(b)")),
        ("https://x.test?user@y", Some("x.test")),
    ] {
        assert_eq!(cells(&body(&[cited(url)])).len(), 1, "{url}");
        if let Some(shown) = shown {
            assert_eq!(
                citation(url).map(|at| at.to_string()).as_deref(),
                Some(shown)
            );
        }
    }
}

#[test]
fn p2a_artificial_analysis_rows_never_become_cells() {
    let host = |url: &str| format!(r#"{{"name":"H","score":1,"source":"{url}"}}"#);
    let mut excluded = vec![
        host("https://artificialanalysis.ai/p"),
        host("https://artificialanalysis.ai./p"),
        host("https://www.ArtificialAnalysis.AI:443/p"),
        host("https://a.b.artificialanalysis.ai"),
        row("ARTIFICIAL analysis Index", ""),
        row("GDPval-AA", ""),
        row("aa", ""),
        row("X (AA) y", ""),
        row("AA_LCR", ""),
        row("B", r#","variant":"high; AutomationBench-AA""#),
        row("B", r#","variant":"Artificial, Analysis; AA""#),
    ];
    for field in ["variant", "harness", "dataset", "version", "metric"] {
        for text in ["x Artificial Analysis y", "tier AA", "Aa-1"] {
            excluded.push(row("B", &format!(r#","{field}":"{text}""#)));
        }
    }
    for bad in &excluded {
        let parsed = parse(body(&[row("Control", ""), bad.clone()]).as_bytes()).expect(bad);
        assert_eq!(
            (parsed.cells.len(), parsed.excluded, parsed.malformed),
            (1, 1, 0),
            "{bad}"
        );
    }
    for kept in [
        host("https://artificialanalysis.ai.example/p"),
        host("https://notartificialanalysis.ai/p"),
        host("https://x.test/artificialanalysis.ai"),
        row("BAAI", ""),
        row("AAA", ""),
        row("Artificial-Analysis", ""),
        row("B", r#","variant":"A; A""#),
    ] {
        assert_eq!(cells(&body(std::slice::from_ref(&kept))).len(), 1, "{kept}");
    }
}

#[test]
fn p2a_a_cell_answers_for_its_exact_pair_alone() {
    let held = &cells(&body(&[row("P", "")]))[0];
    assert!(held.is_about("anthropic", "claude-opus-5-5"));
    for (space, id) in [
        ("anthropic", "claude-opus-5"),
        ("anthropic", "claude-opus-5-5-x"),
        ("openai", "claude-opus-5-5"),
        ("anthropic/claude-opus-5-5", ""),
    ] {
        assert!(!held.is_about(space, id), "{space}/{id}");
    }
    assert!(matches!(super::strict("{\"a\":1}"), Some(Value::Obj(_))));
}
