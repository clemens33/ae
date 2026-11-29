//! Independent projection oracles for a miniature `models.dev` response.

#[path = "catalog_gen.rs"]
mod project;

use ae::json::{self, Value};
use project::{Header, Kind, NATIVE, ROUTE, Row, project, render};

const INPUT: &str = include_str!("../fixtures/catalog/s2-source.json");

fn reverse_objects(value: &mut Value) {
    match value {
        Value::Obj(fields) => {
            fields.reverse();
            for (_, child) in fields {
                reverse_objects(child);
            }
        }
        Value::Arr(items) => {
            for child in items {
                reverse_objects(child);
            }
        }
        _ => {}
    }
}

fn fixture_rows() -> Result<Vec<Row>, String> {
    let value = json::parse(INPUT).map_err(|error| format!("invalid catalog fixture: {error}"))?;
    project(&value, NATIVE, ROUTE)
}

#[test]
fn project_preserves_exact_ids_and_only_the_selected_optional_fields() {
    let rows = fixture_rows().expect("catalog projection");
    let keys = rows
        .iter()
        .map(|row| (row.namespace.as_str(), row.id.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [
            ("anthropic", "Catalog-Mixed.Case"),
            ("openai", "Catalog-Mixed.Case"),
            ("opencode-go", "route/model"),
            ("opencode-go", "unresolved"),
        ],
    );

    let [anthropic, openai, route, unresolved] = rows.as_slice() else {
        panic!("four fixture rows");
    };
    assert_eq!(anthropic.kind, Kind::Native);
    assert_eq!(anthropic.lab.as_deref(), Some("Anthropic"));
    assert_eq!(anthropic.efforts, ["medium", "high"]);
    assert_eq!(
        anthropic.rates,
        [
            Some(1_000_000),
            Some(500_000),
            Some(250_000),
            Some(2_000_000)
        ]
    );
    assert_eq!(anthropic.limit, [Some(8192), None, None]);

    assert_eq!(openai.kind, Kind::Native);
    assert_eq!(openai.lab.as_deref(), Some("OpenAI"));
    assert_eq!(openai.efforts, ["none", "high", "max"]);
    assert_eq!(
        openai.rates,
        [Some(123_456), None, Some(0), Some(9_250_000)]
    );
    assert_eq!(openai.limit, [Some(4096), Some(3072), Some(1024)]);

    assert_eq!(route.kind, Kind::Route);
    assert_eq!(route.lab.as_deref(), Some("OpenAI"));
    let (namespace, model) = route.canonical.as_ref().expect("routed origin");
    assert_eq!(
        (namespace.as_str(), model.as_str()),
        ("openai", "Catalog-Mixed.Case")
    );
    assert_eq!(unresolved.kind, Kind::Route);
    assert_eq!(unresolved.lab, None);
}

#[test]
fn projection_and_render_ignore_noncontract_fields_and_object_key_order() {
    let mut reordered = json::parse(INPUT).expect("valid models.dev fixture");
    reverse_objects(&mut reordered);
    let original = fixture_rows().expect("catalog projection");
    let reordered_rows = project(&reordered, NATIVE, ROUTE).expect("reordered projection");
    assert_eq!(original, reordered_rows);
    let header = Header {
        url: "https://models.dev/api.json".to_owned(),
        date: "2026-11-28".to_owned(),
        sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
        licence_url: "https://raw.githubusercontent.com/anomalyco/models.dev/dev/LICENSE"
            .to_owned(),
        licence: "CATALOG NOTICE FIXTURE\nNOTICE BODY FIXTURE".to_owned(),
    };
    let rendered = render(&original, &header);
    assert_eq!(rendered, render(&reordered_rows, &header));
    for text in [
        header.url.as_str(),
        header.date.as_str(),
        header.sha256.as_str(),
        header.licence_url.as_str(),
        "CATALOG NOTICE FIXTURE",
        "NOTICE BODY FIXTURE",
    ] {
        assert!(rendered.contains(text), "{text}: {rendered}");
    }
    for rejected in [
        "ignored-benchmark-field",
        "ignored-provider-field",
        "ignored-model-field",
        "Ignored Route Label",
        "9999999",
        "9_999_999",
    ] {
        assert!(!rendered.contains(rejected), "{rejected}: {rendered}");
    }
}

#[test]
fn selected_rates_refuse_invalid_or_inexact_values() {
    for bad_rate in ["0.0000005", "-1", "\"1\"", "18446744073710"] {
        let input = INPUT.replace("0.123456", bad_rate);
        let value = json::parse(&input).expect("well-formed JSON with an invalid rate");
        let error = project(&value, NATIVE, ROUTE).expect_err("rate must be exact and in range");
        for component in ["openai", "Catalog-Mixed.Case", "input"] {
            assert!(error.contains(component), "{bad_rate}: {error}");
        }
    }
}
