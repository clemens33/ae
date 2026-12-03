//! The file route: `GET /file/<path>` opens a file that a chat turn links, in
//! its own browser tab, without the page's session.
//!
//! A path is served only when it is, exactly, a file link of a turn that the
//! snapshot the listener serves now gives a page, in its rows or in the chat of
//! a topic ([`super::state::Snapshot::linked`]), and its parent directory,
//! proven canonical, lies under the work dir of a placed ae session that is not
//! the home or above it. The file itself is read through the store's capped
//! reader, which refuses a symlink, folder, FIFO, socket or device leaf before
//! it opens anything. Named residual: a same-user swap between the proof and
//! the open.
//!
//! An `.html` or `.htm` file is served as HTML without the content security
//! policy, so its own scripts and styles run (the owner's decision); text is
//! raw UTF-8, a known image its bytes. Anything else is a short plain page.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::http::{Csp, Response};
use crate::store::{self, SourceRead};

/// The route's prefix: a file URL is this followed by its encoded path.
pub const PREFIX: &str = "/file";
/// The most bytes of a file the route serves.
pub const FILE_MAX: u64 = 16 * 1024 * 1024;

/// The places a file may be served from: the work dirs ae sessions record and
/// the home, which never counts as one, nor does a dir above it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    /// The recorded work dirs, as the metas spell them.
    pub work_dirs: Vec<PathBuf>,
    /// The viewer's home; a listener that cannot prove it serves no file.
    pub home: Option<PathBuf>,
}

/// The encoded path of a request path that names the file route, else `None`.
#[must_use]
pub fn target(path: &str) -> Option<&str> {
    path.strip_prefix(PREFIX)
        .filter(|rest| rest.starts_with('/'))
}

/// The route's href for a file link whose URL is `url` (`file://` and the
/// percent-encoded path), or `None` for any other URL.
#[must_use]
pub fn href(url: &str) -> Option<String> {
    url.strip_prefix("file://")
        .filter(|path| path.starts_with('/'))
        .map(|path| format!("{PREFIX}{path}"))
}

/// The answer to `GET /file<encoded>`: the file when `linked` holds its exact
/// path and it lies under a counted work dir of `places`, else a plain
/// refusal; the policy its head carries. `places` is read only for a linked
/// path.
#[must_use]
pub fn serve(
    encoded: &str,
    linked: &BTreeSet<String>,
    places: impl FnOnce() -> Places,
) -> (Response, Csp) {
    let Some(wanted) = decode(encoded) else {
        return refused(400, encoded, "not a percent-encoded UTF-8 path");
    };
    if !linked.contains(&wanted) {
        return refused(404, &wanted, "not a file link in the chat");
    }
    // A trailing slash names a folder, and `Path::file_name` would drop it.
    if wanted.ends_with('/') {
        return refused(404, &wanted, "a folder path, not a file");
    }
    let path = Path::new(&wanted);
    let (Some(parent), Some(leaf)) = (path.parent(), path.file_name()) else {
        return refused(403, &wanted, OUTSIDE);
    };
    let roots = counted(&places());
    let Ok(parent) = crate::doors::canonical_strict_dir(parent) else {
        return refused(404, &wanted, "not found");
    };
    if !roots.iter().any(|root| parent.starts_with(root)) {
        return refused(403, &wanted, OUTSIDE);
    }
    match store::read_capped(&parent.join(leaf), FILE_MAX) {
        Ok(SourceRead::Ready(bytes)) => typed(&wanted, bytes),
        Ok(SourceRead::Absent) => refused(404, &wanted, "not found"),
        Ok(SourceRead::Invalid(what)) => refused(404, &wanted, &format!("{what}, not a file")),
        Ok(SourceRead::Unreadable(why)) => refused(404, &wanted, &format!("unreadable: {why}")),
        Err(store::Oversized) => refused(413, &wanted, "over the 16 MiB limit"),
    }
}

/// Why a path outside every counted work dir is refused.
const OUTSIDE: &str = "not under a session work dir";

/// The canonical work dirs of `places` that count: each proven a directory,
/// none the home or above it. No proven home, no dir counts.
fn counted(places: &Places) -> Vec<PathBuf> {
    let Some(home) = places
        .home
        .as_deref()
        .and_then(|home| crate::doors::canonical_strict_dir(home).ok())
    else {
        return Vec::new();
    };
    places
        .work_dirs
        .iter()
        .filter_map(|dir| crate::doors::canonical_strict_dir(dir).ok())
        .filter(|dir| !home.starts_with(dir))
        .collect()
}

/// The file `path` holding `bytes` as its type serves it, by its lowercased
/// extension: HTML without the policy, a known image as it is, a PDF refused,
/// anything else as text when it is UTF-8 without a NUL.
fn typed(path: &str, bytes: Vec<u8>) -> (Response, Csp) {
    let extension = Path::new(path)
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    let (content_type, csp) = match extension.as_deref() {
        Some("html" | "htm") => ("text/html; charset=utf-8", Csp::Off),
        Some("png") => ("image/png", Csp::Pinned),
        Some("jpg" | "jpeg") => ("image/jpeg", Csp::Pinned),
        Some("gif") => ("image/gif", Csp::Pinned),
        Some("webp") => ("image/webp", Csp::Pinned),
        Some("svg") => ("image/svg+xml", Csp::Pinned),
        Some("pdf") => return refused(415, path, "a PDF: ae web serves text, HTML and images"),
        _ if !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok() => {
            (super::http::TEXT, Csp::Pinned)
        }
        _ => return refused(415, path, "not UTF-8 text, HTML or an image"),
    };
    let response = Response {
        status: 200,
        content_type,
        body: bytes.into(),
        etag: None,
    };
    (response, csp)
}

/// The plain refusal page for `path` with status `status`.
fn refused(status: u16, path: &str, why: &str) -> (Response, Csp) {
    let words = format!("ae web: {}: {why}", super::chat::words(path));
    (Response::text(status, &words), Csp::Pinned)
}

/// `encoded` with each `%XX` read as its byte, or `None` when a `%` is not
/// followed by two hex digits or the bytes are not UTF-8.
fn decode(encoded: &str) -> Option<String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%' {
            let pair = bytes.get(at + 1..at + 3)?;
            if !pair.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            out.push(u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?);
            at += 3;
        } else {
            out.push(byte);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Csp, FILE_MAX, decode, href, serve, target, typed};

    /// The route reads only `/file/…`, and a file URL maps onto it whole.
    #[test]
    fn the_route_reads_its_own_prefix_and_maps_a_file_url_onto_it() {
        assert_eq!(target("/file/a/b.md"), Some("/a/b.md"));
        assert_eq!(target("/file"), None);
        assert_eq!(target("/filed/a"), None);
        assert_eq!(
            href("file:///a/b%20c.md").as_deref(),
            Some("/file/a/b%20c.md")
        );
        assert_eq!(href("https://x/y"), None);
    }

    /// A linked path that ends in a slash names a folder: it is refused before
    /// any place is read, never served as the file without the slash.
    #[test]
    fn a_linked_path_with_a_trailing_slash_is_refused_before_any_read() {
        let linked = BTreeSet::from(["/w/a.md/".to_owned()]);
        let (response, _) = serve("/w/a.md/", &linked, || {
            panic!("a folder path must not read the places")
        });
        assert_eq!(response.status, 404);
    }

    /// A `%` must lead two hex digits and the bytes must be UTF-8.
    #[test]
    fn decode_is_strict() {
        assert_eq!(decode("/a%20b/%C3%BC").as_deref(), Some("/a b/\u{fc}"));
        assert_eq!(decode("/a%2"), None);
        assert_eq!(decode("/a%zz"), None);
        assert_eq!(decode("/a%+1"), None);
        assert_eq!(decode("/a%FF"), None);
    }

    /// Each image type the route serves goes out as its registered media type
    /// with the pinned policy, whatever the case of its extension.
    #[test]
    fn each_image_extension_is_served_as_its_registered_type() {
        // A NUL keeps the bytes from passing as text, as real image bytes do.
        let image = b"\x00image".to_vec();
        for (path, content_type) in [
            ("/w/a.png", "image/png"),
            ("/w/a.jpg", "image/jpeg"),
            ("/w/a.JPEG", "image/jpeg"),
            ("/w/a.gif", "image/gif"),
            ("/w/a.webp", "image/webp"),
            ("/w/a.svg", "image/svg+xml"),
        ] {
            let (response, csp) = typed(path, image.clone());
            assert_eq!(
                (response.status, response.content_type, csp),
                (200, content_type, Csp::Pinned),
                "{path}"
            );
        }
    }

    /// The route reads at most 16 MiB of a file, the cap its contract names.
    #[test]
    fn the_read_cap_is_sixteen_mebibytes() {
        assert_eq!(FILE_MAX, 16 << 20);
    }
}
