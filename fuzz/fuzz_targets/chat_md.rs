#![no_main]

use std::sync::Arc;

use ae::chatmd::{self, Block, Inline, Leaf};
use ae::json::{self, Value};
use ae::web::chat::{BODY_MAX, Row};
use ae::web::state;
use libfuzzer_sys::fuzz_target;

// One reply body: untrusted text an agent wrote. `chatmd::read` gives either no
// tree or a bounded one whose leaves read as the body where they say so and
// whose links open `http` or `https` addresses of printable ASCII; every refused
// range indexes the body. `chatmd::plain` only drops marks: apart from spaces,
// what it prints stands in the body in order. The state document of the body as
// an answer row is one JSON object whose `md` holds the closed vocabulary alone,
// every anchor a web address or a file route, and no `ae web` code spelled out.

fn inline(body: &str, nodes: &mut usize, depth: usize, run: &[Inline]) {
    assert!(depth <= chatmd::MAX_DEPTH, "nested past the bound");
    let leaf = |leaf: &Leaf| {
        if let Some(at) = leaf.at {
            assert_eq!(body.get(at..at + leaf.text.len()), Some(leaf.text.as_str()));
        }
    };
    for one in run {
        *nodes += 1;
        match one {
            Inline::Text(text) | Inline::Code(text) => leaf(text),
            Inline::Strong(inner) | Inline::Emphasis(inner) => {
                inline(body, nodes, depth + 1, inner);
            }
            Inline::Link { href, content } => {
                assert!(chatmd::is_web(href), "a link opens {href:?}");
                assert!(href.bytes().all(|byte| (0x21..=0x7e).contains(&byte)));
                inline(body, nodes, depth + 1, content);
            }
        }
    }
}

fn blocks(body: &str, nodes: &mut usize, depth: usize, tree: &[Block]) {
    assert!(depth <= chatmd::MAX_DEPTH, "nested past the bound");
    for block in tree {
        *nodes += 1;
        match block {
            Block::Paragraph(run) | Block::Heading(run) | Block::Code(run) => {
                inline(body, nodes, depth + 1, run);
            }
            Block::Bullets(items) | Block::Numbered(_, items) => {
                for item in items {
                    *nodes += 1;
                    blocks(body, nodes, depth + 2, item);
                }
            }
        }
    }
}

fn list(value: &Value) -> &[Value] {
    let Value::Arr(items) = value else {
        panic!("not a list: {value:?}");
    };
    items
}

/// The strings of the `md` run `value`, checked against the vocabulary,
/// appended to `seen`.
fn served_run(value: &Value, seen: &mut String) {
    for item in list(value) {
        let node = match item {
            Value::Str(text) => {
                seen.push_str(text);
                continue;
            }
            other => list(other),
        };
        match node {
            [Value::Str(kind), run] if matches!(kind.as_str(), "b" | "i" | "code") => {
                served_run(run, seen);
            }
            [Value::Str(kind), Value::Str(href), run] if kind == "a" => {
                assert!(chatmd::is_web(href), "an anchor opens {href:?}");
                served_run(run, seen);
            }
            [Value::Str(kind), Value::Str(href), run] if kind == "f" => {
                assert!(href.starts_with("/file/"), "a file anchor opens {href:?}");
                served_run(run, seen);
            }
            other => panic!("not an inline node: {other:?}"),
        }
    }
}

/// The strings of the `md` block list `value`, as [`served_run`].
fn served(value: &Value, seen: &mut String) {
    for block in list(value) {
        match list(block) {
            [Value::Str(kind), run] if matches!(kind.as_str(), "p" | "h" | "pre") => {
                served_run(run, seen);
            }
            [Value::Str(kind), items] if kind == "ul" => {
                list(items).iter().for_each(|item| served(item, seen));
            }
            [Value::Str(kind), Value::Num(_), items] if kind == "ol" => {
                list(items).iter().for_each(|item| served(item, seen));
            }
            other => panic!("not a block: {other:?}"),
        }
    }
}

fn spells_a_code(text: &str) -> bool {
    text.split("#c=")
        .skip(1)
        .any(|after| after.bytes().take_while(u8::is_ascii_hexdigit).count() >= 32)
}

fuzz_target!(|data: &[u8]| {
    let body = String::from_utf8_lossy(data);
    let reading = chatmd::read(&body);
    if let Some(tree) = &reading.blocks {
        let mut nodes = 0;
        blocks(&body, &mut nodes, 0, tree);
        assert!(nodes <= 2 * chatmd::MAX_NODES, "{nodes} nodes");
    }
    for range in &reading.inert {
        assert!(body.get(range.clone()).is_some(), "refused range {range:?}");
    }
    let plain = chatmd::plain(&body);
    let mut left = body.chars();
    for ch in plain.chars().filter(|ch| *ch != ' ') {
        assert!(left.any(|had| had == ch), "{ch:?} is not of the body");
    }

    let mut read = state::Read::default();
    read.chat.rows.push(Row {
        kind: "answer".to_owned(),
        who: "lead".to_owned(),
        body: body.chars().take(BODY_MAX / 4).collect(),
        ..Row::default()
    });
    read.base.dir = Some("/w".to_owned());
    let document = state::render(Arc::new(read), "fuzz", 0, &[0; 32]).body;
    let text = std::str::from_utf8(&document).expect("a UTF-8 document");
    let value = json::parse(text).expect("a JSON document");
    let Some(Value::Arr(rows)) = value.get("chat").and_then(|chat| chat.get("rows")) else {
        panic!("no rows");
    };
    if let Some(md) = rows[0].get("md") {
        let mut seen = String::new();
        served(md, &mut seen);
        assert!(!spells_a_code(&seen), "a code in the formatted strings");
    }
});
