//! Driver cases of the evidence GET (P2a): endpoint choice, headers and the real client.

#![allow(
    clippy::disallowed_methods,
    reason = "a test fixture: loopback servers the client under test calls"
)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use super::super::store::{self, Outcome};
use super::{
    Answer, Failure, MAX_BODY, MODELS_URL, classify, delay, endpoint_with, get, is_endpoint,
    is_etag, loopback, same_etag,
};
use crate::shape::Shape;

/// One loopback exchange: answers `response` and hands back the request head it read.
fn serve(response: Vec<u8>) -> (String, std::thread::JoinHandle<String>) {
    serve_each(vec![response])
}

/// One loopback endpoint that answers each of `responses` on a connection of its own, and hands
/// back every request head it read.
fn serve_each(responses: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback");
    let url = format!(
        "http://{}/models.json",
        listener.local_addr().expect("addr")
    );
    let handle = std::thread::spawn(move || {
        let mut heads = String::new();
        for response in responses {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).expect("line") == 0 || line == "\r\n" {
                    break;
                }
                heads.push_str(&line);
            }
            let mut stream = stream;
            // The client may hang up mid-answer (the cap case); that is its right.
            let _ = stream.write_all(&response);
        }
        heads
    });
    (url, handle)
}

/// The head the server read. A client that never came leaves it empty instead of a hang.
fn finish(url: &str, server: std::thread::JoinHandle<String>) -> String {
    let at = url
        .trim_start_matches("http://")
        .trim_end_matches("/models.json");
    drop(TcpStream::connect(at));
    server.join().expect("server")
}

fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

#[test]
fn p2a_an_installed_core_asks_the_constant_and_reads_no_override() {
    let installed = Shape::Installed {
        home: PathBuf::from("/nowhere/.ae"),
        version_dir: PathBuf::from("/nowhere/.ae/versions/2026.1.1"),
        version: "2026.1.1".to_owned(),
    };
    let asked = endpoint_with(&installed, || panic!("an installed core reads no override"));
    assert_eq!(asked.as_deref(), Ok(MODELS_URL));
    let from = |raw: &str| endpoint_with(&Shape::Checkout, || Some(raw.into()));
    assert_eq!(
        endpoint_with(&Shape::Checkout, || None).as_deref(),
        Ok(MODELS_URL)
    );
    assert_eq!(
        from("http://127.0.0.1:9/models.json").as_deref(),
        Ok("http://127.0.0.1:9/models.json")
    );
    for refused in [
        "",
        " ",
        "https://models.dev/models.json",
        "http://models.dev/models.json",
        "http://127.0.0.1:80@evil.example/",
        "http://127.0.0.1.evil.example/",
        "http://localhost:9/",
        "ftp://127.0.0.1/",
    ] {
        assert!(from(refused).is_err(), "{refused}");
    }
}

#[test]
fn p2a_only_a_numeric_loopback_is_exempt_from_tls() {
    for yes in [
        "http://127.0.0.1",
        "http://127.0.0.1/",
        "http://127.0.0.1:9/models.json",
        "http://[::1]:9/x",
    ] {
        assert!(loopback(yes) && is_endpoint(yes), "{yes}");
    }
    for no in [
        "http://127.0.0.1:",
        "http://127.0.0.1:+9/",
        "http://127.0.0.1:99999/",
        "http://127.0.0.1@evil.example/",
        "http://127.0.0.1?x",
        "http://127.0.0.1/a b",
        "http://[::1].evil.example/",
        "https://127.0.0.1/",
        "http://evil.example/",
    ] {
        assert!(!loopback(no) && !is_endpoint(no), "{no}");
    }
    assert!(is_endpoint(MODELS_URL) && !loopback(MODELS_URL));
}

#[test]
fn p2a_the_validator_is_sent_exactly_when_one_is_held() {
    let (url, server) = serve(answer("200 OK", "ETag: \"p2a-v1\"\r\n", b"{}"));
    assert_eq!(
        get(&url, None),
        Ok(Answer::Body {
            body: b"{}".to_vec(),
            etag: Some("\"p2a-v1\"".to_owned())
        })
    );
    let head = finish(&url, server).to_ascii_lowercase();
    assert!(head.starts_with("get /models.json "), "{head}");
    assert!(head.contains("accept: application/json\r\n"), "{head}");
    for header in ["if-none-match", "authorization", "x-api-key", "cookie"] {
        assert!(!head.contains(&format!("{header}:")), "{head}");
    }
    let (url, server) = serve(answer("304 Not Modified", "", b""));
    assert_eq!(
        get(&url, Some("\"p2a-v1\"")),
        Ok(Answer::NotModified { etag: None })
    );
    let head = finish(&url, server).to_ascii_lowercase();
    assert!(head.contains("if-none-match: \"p2a-v1\"\r\n"), "{head}");
}

/// A 304 without a tag renews; one whose tag cannot be read is no answer to a validator.
#[test]
fn p2a_a_304_tag_is_left_out_or_readable() {
    let over = format!("ETag: \"{}\"\r\n", "a".repeat(255));
    for (headers, want) in [
        ("", Ok(None)),
        ("ETag: \"p2a-v1\"\r\n", Ok(Some("\"p2a-v1\""))),
        ("ETag: W/\"p2a-v1\"\r\n", Ok(Some("W/\"p2a-v1\""))),
        ("ETag: \"else\"\r\n", Ok(Some("\"else\""))),
        ("ETag: p2a-v1\r\n", Err(Failure::Malformed)),
        ("ETag:\r\n", Err(Failure::Malformed)),
        (
            "ETag: \"p2a-v1\"\r\nETag: \"p2a-v1\"\r\n",
            Err(Failure::Malformed),
        ),
        (
            "ETag: \"p2a-v1\"\r\nETag: \"else\"\r\n",
            Err(Failure::Malformed),
        ),
        (over.as_str(), Err(Failure::Malformed)),
    ] {
        let (url, server) = serve(answer("304 Not Modified", headers, b""));
        let got = get(&url, Some("\"p2a-v1\""));
        finish(&url, server);
        let want = want.map(|etag| Answer::NotModified {
            etag: etag.map(str::to_owned),
        });
        assert_eq!(got.map_err(|refused| refused.failure), want, "{headers}");
    }
    // A 200 with such a tag lands without a validator.
    let (url, server) = serve(answer("200 OK", "ETag: p2a-v1\r\n", b"{}"));
    let got = get(&url, None);
    finish(&url, server);
    assert!(
        matches!(got, Ok(Answer::Body { etag: None, .. })),
        "{got:?}"
    );
}

/// The store and the real client together: one endpoint, a 200, then a due 304.
#[test]
fn p2a_one_endpoint_answers_a_200_and_then_a_due_304() {
    const T: i64 = 1_792_454_400;
    const DAY: i64 = 86_400;
    let body =
        br#"{"a/b":{"benchmarks":[{"name":"Kept","score":1.50,"source":"https://x.test/"}]}}"#;
    for (tag, second, outcome, fetched) in [
        ("304", "", Outcome::NotModified, T + DAY),
        (
            "304-tag",
            "ETag: W/\"p2a-v1\"\r\n",
            Outcome::NotModified,
            T + DAY,
        ),
        (
            "304-else",
            "ETag: \"else\"\r\n",
            Outcome::Failed(Failure::Malformed),
            T,
        ),
        (
            "304-bad",
            "ETag: p2a-v1\r\n",
            Outcome::Failed(Failure::Malformed),
            T,
        ),
    ] {
        let root = PathBuf::from(format!("/tmp/ae-p2a-e2e-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch");
        let (url, server) = serve_each(vec![
            answer("200 OK", "ETag: \"p2a-v1\"\r\n", body),
            answer("304 Not Modified", second, b""),
        ]);
        let refresh = |now: i64| {
            let clock = store::Clock {
                wall: &|| Duration::from_secs(now.unsigned_abs()),
                steady: &|| Duration::ZERO,
            };
            store::refresh_with(&root, &url, &store::Disk, &clock, |etag| get(&url, etag))
        };
        let held = || match store::read(&root) {
            store::Held::Record(record) => *record,
            other => panic!("{other:?}"),
        };
        let first = refresh(T);
        assert!(
            matches!(first, store::Refresh::Asked { kept: true, .. }),
            "{first:?}"
        );
        let fresh = held();
        assert!(matches!(refresh(T + DAY - 1), store::Refresh::NotDue(_)));
        let again = refresh(T + DAY);
        assert!(
            matches!(again, store::Refresh::Asked { kept: true, .. }),
            "{again:?}"
        );
        let heads = finish(&url, server).to_ascii_lowercase();
        let (_, conditional) = heads
            .split_once("get /models.json ")
            .expect("the first GET");
        let (plain, conditional) = conditional
            .split_once("get /models.json ")
            .expect("the second GET");
        assert!(!plain.contains("if-none-match"), "{plain}");
        assert!(
            conditional.contains("if-none-match: \"p2a-v1\"\r\n"),
            "{conditional}"
        );
        let renewed = held();
        assert_eq!(renewed.outcome, outcome, "{tag}");
        let (was, is) = (
            fresh.good_of(&url).expect("result"),
            renewed.good_of(&url).expect("result"),
        );
        assert_eq!((is.fetched_at, &is.cells), (fetched, &was.cells), "{tag}");
        assert_eq!(is.cells[0].value, "1.50");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn p2a_a_429_keeps_its_retry_after_and_every_other_status_its_class() {
    for (header, kept) in [
        ("Retry-After: 28800\r\n", Some("28800")),
        (
            "Retry-After: Tue, 20 Oct 2026 08:00:00 GMT\r\n",
            Some("Tue, 20 Oct 2026 08:00:00 GMT"),
        ),
        ("", None),
        ("Retry-After: 1\r\nRetry-After: 2\r\n", None),
    ] {
        let (url, server) = serve(answer("429 Too Many Requests", header, b""));
        let refused = get(&url, None).expect_err("a 429");
        finish(&url, server);
        assert_eq!(refused.failure, Failure::Throttled);
        assert_eq!(refused.retry_after.as_deref(), kept, "{header}");
    }
    for (status, headers, want) in [
        (
            "302 Found",
            "Location: http://127.0.0.1:9/elsewhere\r\n",
            Failure::Redirected,
        ),
        ("301 Moved", "", Failure::Redirected),
        ("204 No Content", "", Failure::Status(204)),
        ("404 Not Found", "", Failure::Status(404)),
        (
            "503 Unavailable",
            "Retry-After: 9\r\n",
            Failure::Status(503),
        ),
    ] {
        let (url, server) = serve(answer(status, headers, b""));
        let refused = get(&url, None).expect_err(status);
        finish(&url, server);
        assert_eq!(
            (refused.failure, refused.retry_after),
            (want, None),
            "{status}"
        );
    }
    let closed = TcpListener::bind("127.0.0.1:0").expect("loopback");
    let url = format!("http://{}/models.json", closed.local_addr().expect("addr"));
    drop(closed);
    assert_eq!(
        get(&url, None).map_err(|refused| refused.failure),
        Err(Failure::Transport)
    );
}

/// The streaming bound: a chunked answer, so no `Content-Length` helps.
#[test]
fn p2a_the_body_cap_holds_without_a_content_length() {
    for (size, fits) in [(MAX_BODY, true), (MAX_BODY + 1, false)] {
        let mut response =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        response.extend(format!("{size:x}\r\n").into_bytes());
        response.extend(std::iter::repeat_n(b' ', size));
        response.extend(b"\r\n0\r\n\r\n");
        let (url, server) = serve(response);
        let got = get(&url, None);
        finish(&url, server);
        match got {
            Ok(Answer::Body { body, etag: None }) => assert!(fits && body.len() == size, "{size}"),
            other => {
                assert_eq!(
                    other.map_err(|refused| refused.failure),
                    Err(Failure::TooLarge)
                );
                assert!(!fits, "{size}");
            }
        }
    }
}

#[test]
fn p2a_an_entity_tag_is_bounded_and_compared_weakly() {
    for yes in ["\"\"", "\"a\"", "W/\"a\"", "\"a8ae2f\""] {
        assert!(is_etag(yes), "{yes}");
    }
    let long = format!("\"{}\"", "a".repeat(254));
    assert!(is_etag(&long));
    let over = format!("\"{}\"", "a".repeat(255));
    for no in [
        "",
        "a",
        "\"",
        "\"a",
        "w/\"a\"",
        "\"a b\"",
        "\"a\"b\"",
        "\"\u{e9}\"",
        "\"\r\n\"",
        &over,
    ] {
        assert!(!is_etag(no), "{no:?}");
    }
    assert!(same_etag("\"a\"", "W/\"a\"") && same_etag("W/\"a\"", "W/\"a\""));
    assert!(!same_etag("\"a\"", "\"b\""));
}

#[test]
fn p2a_retry_after_reads_seconds_and_the_three_dates() {
    // 2026-10-20T00:00:00Z.
    const NOW: i64 = 1_792_454_400;
    for (value, want) in [
        ("60", Some(60)),
        (" 28800 ", Some(28_800)),
        ("99999999999999999999", Some(i64::MAX)),
        ("Tue, 20 Oct 2026 08:00:00 GMT", Some(28_800)),
        ("Tuesday, 20-Oct-26 08:00:00 GMT", Some(28_800)),
        ("Tue Oct 20 08:00:00 2026", Some(28_800)),
        ("Thu Nov  5 00:00:00 2026", Some(16 * 86_400)),
        ("Mon, 19 Oct 2026 23:00:00 GMT", Some(-3600)),
        ("Sunday, 06-Nov-94 08:49:37 GMT", Some(784_111_777 - NOW)),
        ("", None),
        ("-1", None),
        ("1.5", None),
        ("soon", None),
        ("Tue, 20 Oct 2026 08:00:00 CET", None),
        ("Tue, 20 Okt 2026 08:00:00 GMT", None),
        ("Tue, 31 Feb 2026 08:00:00 GMT", None),
        ("Tuesday, 20-Oct-2026 08:00:00 GMT", None),
        ("Tuesday, 20-Oct-26-1 08:00:00 GMT", None),
        ("Tue 20 Oct 2026 08:00:00 GMT", None),
        ("Tuesday 20-Oct-26 08:00:00 GMT", None),
        ("Tuesday, 20-Oct-ab 08:00:00 GMT", None),
        ("Tue, 20 Oct 26 08:00:00 GMT", None),
        ("Tue Oct 20 08:00:00 26", None),
        ("Tuesday, 20-Oct-+6 08:00:00 GMT", None),
        // A weekday's name, in the form's own length.
        ("Xyz, 20 Oct 2026 08:00:00 GMT", None),
        ("Tuesday, 20 Oct 2026 08:00:00 GMT", None),
        ("tue, 20 Oct 2026 08:00:00 GMT", None),
        (", 20 Oct 2026 08:00:00 GMT", None),
        ("Tue, 20-Oct-26 08:00:00 GMT", None),
        ("Xyzday, 20-Oct-26 08:00:00 GMT", None),
        ("Tuesday Oct 20 08:00:00 2026", None),
        ("Xyz Oct 20 08:00:00 2026", None),
        ("Wednesday, 21-Oct-26 00:00:00 GMT", Some(86_400)),
        ("Monday, 20-Oct-36 00:00:00 GMT", Some(3653 * 86_400)),
    ] {
        assert_eq!(delay(value, NOW), want, "{value}");
    }
}

/// Two digits mean the latest such year at most 50 calendar years ahead, to the second.
#[test]
fn p2a_a_two_digit_year_moves_with_the_calendar() {
    let at = |text: &str| {
        crate::time::Timestamp::parse(text)
            .expect("instant")
            .epoch()
    };
    for (now, text, want) in [
        (
            "2026-10-20T08:00:00Z",
            "Tuesday, 20-Oct-76 08:00:00 GMT",
            "2076-10-20T08:00:00Z",
        ),
        (
            "2026-10-20T08:00:00Z",
            "Tuesday, 20-Oct-76 08:00:01 GMT",
            "1976-10-20T08:00:01Z",
        ),
        (
            "2026-10-20T08:00:00Z",
            "Tuesday, 20-Oct-77 08:00:00 GMT",
            "1977-10-20T08:00:00Z",
        ),
        (
            "2026-10-20T08:00:00Z",
            "Tuesday, 20-Oct-00 08:00:00 GMT",
            "2000-10-20T08:00:00Z",
        ),
        (
            "2099-12-31T23:59:59Z",
            "Friday, 01-Jan-00 00:00:00 GMT",
            "2100-01-01T00:00:00Z",
        ),
        (
            "2099-12-31T23:59:59Z",
            "Friday, 01-Jan-60 00:00:00 GMT",
            "2060-01-01T00:00:00Z",
        ),
        (
            "2099-12-31T23:59:59Z",
            "Friday, 01-Jan-49 00:00:00 GMT",
            "2149-01-01T00:00:00Z",
        ),
        (
            "2099-12-31T23:59:59Z",
            "Friday, 01-Jan-50 00:00:00 GMT",
            "2050-01-01T00:00:00Z",
        ),
        (
            "2099-12-31T23:59:59Z",
            "Friday, 29-Feb-00 00:00:00 GMT",
            "2000-02-29T00:00:00Z",
        ),
        (
            "2024-02-29T00:00:00Z",
            "Thursday, 28-Feb-74 00:00:00 GMT",
            "2074-02-28T00:00:00Z",
        ),
        (
            "2024-02-29T00:00:00Z",
            "Thursday, 01-Mar-74 00:00:00 GMT",
            "1974-03-01T00:00:00Z",
        ),
    ] {
        assert_eq!(
            delay(text, at(now)),
            Some(at(want) - at(now)),
            "{now} {text}"
        );
    }
}

/// The real client before its first request byte: a TLS peer that never answers the handshake
/// reads no GET, and the client gives up well inside the whole-call ceiling.
#[test]
fn p2a_a_silent_tls_peer_is_given_up_before_any_request_byte() {
    use std::io::Read as _;
    let phases = super::TIMEOUT_RESOLVE + super::TIMEOUT_CONNECT + super::TIMEOUT_CONNECT;
    assert!(phases < super::TIMEOUT_GLOBAL && super::TIMEOUT_GLOBAL == Duration::from_secs(20));
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback");
    let at = listener.local_addr().expect("address");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .expect("timeout");
        let mut read = Vec::new();
        let _ = stream.read_to_end(&mut read);
        read
    });
    let began = std::time::Instant::now();
    let got = get(&format!("https://{at}/models.json"), None);
    let took = began.elapsed();
    drop(TcpStream::connect(at));
    let read = server.join().expect("server");
    assert_eq!(
        got.map_err(|refused| refused.failure),
        Err(Failure::Timeout)
    );
    assert!(took < Duration::from_secs(15), "{took:?}");
    assert_eq!(read.first(), Some(&0x16), "a TLS handshake record came");
    assert!(!read.windows(4).any(|bytes| bytes == b"GET "));
}

#[test]
fn p2a_a_client_timeout_is_its_own_class() {
    assert_eq!(
        classify(ureq::Error::Timeout(ureq::Timeout::Global)),
        Failure::Timeout
    );
    assert_eq!(classify(ureq::Error::ConnectionFailed), Failure::Transport);
}
