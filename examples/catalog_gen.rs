//! The dev-time catalog generator `just catalog-refresh` runs (#257 S2): models.dev `api.json`
//! on stdin, `src/l2_model/catalog/snapshot.rs` on stdout. The recipe passes the source URL, the
//! response's HTTP `Date` and the SHA-256 of the exact input bytes as the three arguments. Nothing here reads
//! a file, the environment or the network; the projection lives in `tests/it/catalog_gen.rs`.

use std::io::{Read as _, Write as _};
use std::process::ExitCode;

#[path = "../tests/it/catalog_gen.rs"]
mod project;

/// Where the source data's licence is published.
const LICENCE_URL: &str = "https://raw.githubusercontent.com/anomalyco/models.dev/dev/LICENSE";

/// The source data's licence, verbatim as fetched 2026-11-28 (SHA-256 dc2dc41c9fea2fd3c41c21c6f484844cab367800b88ff24781f980ad3a9d160a).
const LICENCE: &str = include_str!("catalog_gen.models.dev-LICENSE");

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (Some(url), Some(http_date), Some(sha256), None) =
        (args.next(), args.next(), args.next(), args.next())
    else {
        eprintln!("usage: catalog_gen <URL> <HTTP Date> <SHA-256 of the input>");
        return ExitCode::FAILURE;
    };
    let mut input = String::new();
    if std::io::stdin().lock().read_to_string(&mut input).is_err() {
        eprintln!("catalog_gen: stdin is not readable UTF-8");
        return ExitCode::FAILURE;
    }
    let rows = match ae::json::parse(&input)
        .map_err(|error| error.to_string())
        .and_then(|value| project::project(&value, project::NATIVE, project::ROUTE))
    {
        Ok(rows) => rows,
        Err(why) => {
            eprintln!("catalog_gen: {why}");
            return ExitCode::FAILURE;
        }
    };
    // A response that lost a listed provider would silently drop its prices and identities.
    if let Some(missing) = project::NATIVE
        .iter()
        .chain(project::ROUTE)
        .find(|listed| rows.iter().all(|row| row.namespace != **listed))
    {
        eprintln!("catalog_gen: {missing}: no row in the input");
        return ExitCode::FAILURE;
    }
    let date = match iso_day(&http_date) {
        Ok(date) => date,
        Err(why) => {
            eprintln!("catalog_gen: {why}");
            return ExitCode::FAILURE;
        }
    };
    let header = project::Header {
        url,
        date,
        sha256,
        licence_url: LICENCE_URL.to_owned(),
        licence: LICENCE.to_owned(),
    };
    let mut stdout = std::io::stdout().lock();
    match stdout
        .write_all(project::render(&rows, &header).as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// The `YYYY-MM-DD` day of an HTTP `Date` header, in the one form HTTP sends
/// (`Sat, 28 Nov 2026 11:29:47 GMT`), its calendar day checked.
fn iso_day(http_date: &str) -> Result<String, String> {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let refuse = || format!("not an HTTP date: {http_date}");
    let words: Vec<&str> = http_date.split(' ').collect();
    let [weekday, day, month, year, clock, "GMT"] = words.as_slice() else {
        return Err(refuse());
    };
    let month = MONTHS
        .iter()
        .position(|name| name == month)
        .ok_or_else(refuse)?;
    let (day, year) = (
        number(day, 2).ok_or_else(refuse)?,
        number(year, 4).ok_or_else(refuse)?,
    );
    let clock: Vec<&str> = clock.split(':').collect();
    let [hour, minute, second] = clock.as_slice() else {
        return Err(refuse());
    };
    let in_range = |text: &str, below: usize| number(text, 2).is_some_and(|value| value < below);
    if !(in_range(hour, 24) && in_range(minute, 60) && in_range(second, 61)) {
        return Err(refuse());
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let february = if leap { 29 } else { 28 };
    let length = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month];
    if year == 0 || day == 0 || day > length {
        return Err(refuse());
    }
    // Sakamoto's weekday: January and February count with the previous year.
    let shifted = year - usize::from(month < 2);
    let offset = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][month];
    let index = (shifted + shifted / 4 - shifted / 100 + shifted / 400 + offset + day) % 7;
    if *weekday != format!("{},", DAYS[index]) {
        return Err(refuse());
    }
    Ok(format!("{year:04}-{:02}-{day:02}", month + 1))
}

/// `text` as a number of exactly `width` digits.
fn number(text: &str, width: usize) -> Option<usize> {
    (text.len() == width && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}
