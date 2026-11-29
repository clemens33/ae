//! Exact selection is independent of the shipped snapshot's current collisions.

use super::{Join, Kind, Limit, Model, Rates, Request, join, join_in};

const fn row(
    kind: Kind,
    namespace: &'static str,
    id: &'static str,
    lab: Option<&'static str>,
    canonical: Option<(&'static str, &'static str)>,
) -> Model {
    Model {
        kind,
        namespace,
        id,
        lab,
        canonical,
        efforts: &[],
        rates: Rates {
            input: None,
            cache_write: None,
            cache_read: None,
            output: None,
        },
        limit: Limit {
            context: None,
            input: None,
            output: None,
        },
    }
}

#[test]
fn a_bare_id_refuses_two_native_rows_in_either_order_and_excludes_routes() {
    let openai = row(Kind::Native, "openai", "Case.ID", Some("OpenAI"), None);
    let anthropic = row(
        Kind::Native,
        "anthropic",
        "Case.ID",
        Some("Anthropic"),
        None,
    );
    let marketplace = row(
        Kind::Route,
        "opencode-go",
        "Case.ID",
        Some("OpenAI"),
        Some(("openai", "Case.ID")),
    );
    for rows in [
        [openai, marketplace, anthropic],
        [anthropic, openai, marketplace],
    ] {
        let Join::Several(matches) = join_in(&rows, Request::Native("Case.ID")) else {
            panic!("the two native identities must remain distinct");
        };
        let mut namespaces: Vec<_> = matches.iter().map(|matched| matched.namespace).collect();
        namespaces.sort_unstable();
        assert_eq!(namespaces, ["anthropic", "openai"]);
        assert_eq!(join_in(&rows, Request::Native("case.id")), Join::None);
    }
    assert_eq!(
        join_in(&[marketplace], Request::Native("Case.ID")),
        Join::None
    );
}

#[test]
fn a_route_requires_its_own_key_and_the_exact_native_namespace_and_id() {
    let openai = row(Kind::Native, "openai", "Case.ID", Some("OpenAI"), None);
    let anthropic = row(
        Kind::Native,
        "anthropic",
        "Case.ID",
        Some("Anthropic"),
        None,
    );
    let route = row(
        Kind::Route,
        "opencode-go",
        "listed/model",
        Some("OpenAI"),
        Some(("openai", "Case.ID")),
    );
    let no_canonical = row(Kind::Route, "opencode-go", "no-canonical", None, None);
    let wrong_target = row(
        Kind::Route,
        "opencode-go",
        "wrong-target",
        None,
        Some(("missing", "Case.ID")),
    );
    let rows = [anthropic, route, openai, no_canonical, wrong_target];
    let request = |namespace, id| Request::Route { namespace, id };
    assert_eq!(
        join_in(&rows, request("opencode-go", "listed/model")),
        Join::One(&openai),
    );
    for (namespace, id) in [
        ("unknown", "listed/model"),
        ("opencode-go", "model"),
        ("opencode-go", "no-canonical"),
        ("opencode-go", "wrong-target"),
    ] {
        assert_eq!(
            join_in(&rows, request(namespace, id)),
            Join::None,
            "{namespace}/{id}"
        );
    }
}

#[test]
fn snapshot_contains_the_native_dotted_id_and_declared_context_limits() {
    let Join::One(row) = join(Request::Native("gpt-6.2-sol")) else {
        panic!("native OpenAI gpt-6.2-sol must be present");
    };
    assert_eq!(row.namespace, "openai");
    assert_eq!(row.lab, Some("OpenAI"));
    assert_eq!(
        row.limit,
        Limit {
            context: Some(1_050_000),
            input: Some(922_000),
            output: Some(128_000),
        },
    );
    assert_eq!(join(Request::Native("gpt-6-2-sol")), Join::None);
}
