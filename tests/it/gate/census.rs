//! The whole-tree source censuses among the integration tests, derived from the source.
//!
//! A CENSUS is a test whose verdict depends on a tree of source files, not on a file it names:
//! it reads the shared source view (`source_view::tree` or `product`), a module family
//! (`module_family`), a directory of the checkout (`read_dir` of `src`, `tests`, `fuzz` or a
//! directory below them), or a source path the selector's reader cannot place. One new file
//! anywhere in that tree can turn it red, so the advisory guard run (`just guards`, `just pre`)
//! must run it, or a frozen spec or a new product file reddens a whole run after the guards were
//! green. [`census_tests`] finds those tests, and `census_spec` pins each one into the guard set
//! of the justfile. The census is the integration crate's: a unit test that walks `src` runs in
//! `just pre` and the whole lane, and `just guards` is `--test it`.
//!
//! The reads are the merge-gate selector's own (`affected::source_reads`), so the guard and the
//! selector share one idea of "a test reads the checkout". A read is a census when it is a call
//! of the source view (a local variable that happens to be called `product` is not), a module
//! family, an unplaced path, or a directory of `src/` or `tests/` (a fixture corpus included) or
//! of `fuzz/` (the seed corpora) read by a fn that enumerates it (`read_dir`, its own or a
//! callee's). The selector does not place a `fuzz/` path, so the corpus read is this module's
//! own scan of the string literals. The read of one named file is not a census, and neither is
//! the `include_str!` of one seed.
//!
//! A read belongs to every fn whose body holds it, a nested fn included. A fn that calls a census
//! fn is a census fn: a bare or method call resolves to a fn of the same file, a path call
//! (`phase2::scan()`) also to a fn of a file whose module is named by the segment before the
//! call. A test fn that is a census fn is a census test.
//!
//! The threat model is an honest mistake by our own agents, not contrived Rust; the release's
//! whole hp run is the backstop. Known limits, which neither certify nor refuse on their own:
//!
//! * a helper called through a `use` import of another file, a closure stored in a variable, a
//!   fn passed by name and a call written by a macro are not followed;
//! * a name shared by two fns of one file is one fn, so the guard may name a test that only
//!   reads a scratch directory (it then joins the guard set, the safe direction);
//! * a compiler census (a test that runs clippy over the product) has no read to find:
//!   `GUARD_TESTS` may name it by hand.
//!
//! Pure: the caller hands in the files.

use std::collections::{BTreeMap, BTreeSet};

use super::affected::{SOURCE_VIEW_APIS, SourceRead, source_reads};
use super::modtree::{self, Crate, Files, Lexed, TreeError, join_path, lex};

/// One census test and the read that makes it one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Census {
    /// The full nextest name, `module::path::fn`.
    pub(crate) test: String,
    /// The file and line of the read that reached it.
    pub(crate) file: String,
    pub(crate) line: usize,
}

/// One fn with a body: its name, its `fn` token and the span of its body.
struct Item {
    name: String,
    at: usize,
    open: usize,
    close: usize,
}

/// One integration file: its tokens, its fns and the module names that own it.
struct Source<'a> {
    file: &'a str,
    lexed: Lexed<'a>,
    items: Vec<Item>,
    /// The paths of the integration modules that own the file.
    owners: Vec<&'a str>,
    /// The names the file calls the source view's loading fns by.
    view: BTreeSet<String>,
}

/// The file and line of the read behind a census fn.
type Site = (String, usize);

/// A fn by (file index, fn index) and its site.
type Found = BTreeMap<(usize, usize), Site>;

/// The census fns that carry a name, as (file index, site).
type ByName<'a> = BTreeMap<&'a str, Vec<(usize, &'a Site)>>;

/// Whether a path is a directory of the checkout's source trees: `src`, `tests` or one below.
fn in_source_trees(path: &str) -> bool {
    std::path::Path::new(path).extension().is_none()
        && (matches!(path, "src" | "tests")
            || path.starts_with("src/")
            || path.starts_with("tests/"))
}

/// Whether a path is a directory below `fuzz/`, which the selector does not place: a seed corpus.
/// The bare word `fuzz` is no path (`expect("fuzz")` is a message).
fn in_corpus(path: &str) -> bool {
    std::path::Path::new(path).extension().is_none() && path.starts_with("fuzz/")
}

/// The `{ }` span of the fn whose `fn` keyword is at `at`: the first `{` at bracket depth zero
/// before any `;` at that depth.
fn body(lexed: &Lexed, at: usize) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    for open in at + 2..lexed.tokens.len() {
        if lexed.is_punct(open, b'(') || lexed.is_punct(open, b'[') {
            depth += 1;
        } else if lexed.is_punct(open, b')') || lexed.is_punct(open, b']') {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && lexed.is_punct(open, b';') {
            return None;
        } else if depth == 0 && lexed.is_punct(open, b'{') {
            return lexed.matching(open).map(|close| (open, close));
        }
    }
    None
}

/// Every fn of the file that has a body, nested fns included.
fn items(lexed: &Lexed) -> Vec<Item> {
    (0..lexed.tokens.len())
        .filter(|at| lexed.is_ident(*at, "fn"))
        .filter_map(|at| {
            let name = lexed.ident(at + 1)?;
            let (open, close) = body(lexed, at)?;
            Some(Item {
                name: name.to_owned(),
                at,
                open,
                close,
            })
        })
        .collect()
}

/// What the file calls the source view's loading fns by: their own names and every alias.
fn view_names(lexed: &Lexed) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = SOURCE_VIEW_APIS
        .iter()
        .map(|api| (*api).to_owned())
        .collect();
    for at in (0..lexed.tokens.len()).filter(|at| lexed.is_ident(*at, "use")) {
        let Some(end) = (at + 1..lexed.tokens.len()).find(|end| lexed.is_punct(*end, b';')) else {
            continue;
        };
        let mut leaves = Vec::new();
        modtree::use_tree(lexed, at + 1, end, &[], &mut leaves);
        for (path, alias, _) in leaves {
            let segments: Vec<&str> = path.iter().map(String::as_str).collect();
            if let [.., "source_view", api] = segments.as_slice()
                && SOURCE_VIEW_APIS.contains(api)
            {
                names.insert(alias);
            }
        }
    }
    names
}

/// The calls inside a body: each name and, for a path call, the segment before it.
fn calls<'l>(lexed: &'l Lexed, item: &Item) -> impl Iterator<Item = (&'l str, Option<&'l str>)> {
    (item.open + 1..item.close)
        .filter(move |at| lexed.is_punct(at + 1, b'(') && !lexed.is_ident(at - 1, "fn"))
        .filter_map(move |at| {
            let name = lexed.ident(at)?;
            let qualifier = if at >= 3 && lexed.is_path_sep(at - 2) {
                lexed.ident(at - 3)
            } else {
                None
            };
            Some((name, qualifier))
        })
}

/// The integration files of the tree, lexed.
fn sources<'a>(
    files: &'a Files,
    modules: &'a BTreeMap<String, Vec<modtree::ModPath>>,
) -> Vec<Source<'a>> {
    modules
        .iter()
        .filter_map(|(file, owners)| {
            let owners: Vec<&str> = owners
                .iter()
                .filter(|owner| owner.krate == Crate::It)
                .map(|owner| owner.path.as_str())
                .collect();
            if owners.is_empty() {
                return None;
            }
            let lexed = lex(files.get(file)?);
            let items = items(&lexed);
            let view = view_names(&lexed);
            Some(Source {
                file,
                lexed,
                items,
                owners,
                view,
            })
        })
        .collect()
}

/// A fn that calls a fn of `census` is one too, until nothing new joins.
fn propagate(sources: &[Source], census: &mut Found) {
    loop {
        let reached: Found = {
            let mut by_name = ByName::new();
            for ((file_index, fn_index), site) in &*census {
                let name = sources[*file_index].items[*fn_index].name.as_str();
                by_name.entry(name).or_default().push((*file_index, site));
            }
            let mut reached = Found::new();
            for (file_index, source) in sources.iter().enumerate() {
                for (fn_index, item) in source.items.iter().enumerate() {
                    if census.contains_key(&(file_index, fn_index)) {
                        continue;
                    }
                    let site = calls(&source.lexed, item).find_map(|(name, qualifier)| {
                        by_name.get(name)?.iter().find_map(|(other, site)| {
                            let named = qualifier.is_some_and(|segment| {
                                sources[*other]
                                    .owners
                                    .iter()
                                    .any(|path| path.rsplit("::").next() == Some(segment))
                            });
                            (*other == file_index || named).then(|| (*site).clone())
                        })
                    });
                    if let Some(site) = site {
                        reached.insert((file_index, fn_index), site);
                    }
                }
            }
            reached
        };
        if reached.is_empty() {
            return;
        }
        census.extend(reached);
    }
}

/// The fns that enumerate a directory: `read_dir` in the body, or a call of such a fn.
fn enumerators(sources: &[Source]) -> Found {
    let mut found = Found::new();
    for (file_index, source) in sources.iter().enumerate() {
        let lexed = &source.lexed;
        for (fn_index, item) in source.items.iter().enumerate() {
            if let Some(at) = (item.open..item.close).find(|at| lexed.is_ident(*at, "read_dir")) {
                let line = lexed.line(lexed.tokens[at].start);
                found.insert((file_index, fn_index), (source.file.to_owned(), line));
            }
        }
    }
    propagate(sources, &mut found);
    found
}

/// Whether the source view's loading fn is called on `line`, as itself or by an alias.
fn view_called_on(source: &Source, line: usize) -> bool {
    let lexed = &source.lexed;
    (0..lexed.tokens.len()).any(|at| {
        lexed.is_punct(at + 1, b'(')
            && lexed.line(lexed.tokens[at].start) == line
            && lexed
                .ident(at)
                .is_some_and(|name| source.view.contains(name))
    })
}

/// The fns of the file whose body spans `line`.
fn fns_at(source: &Source, line: usize) -> impl Iterator<Item = usize> {
    let lexed = &source.lexed;
    (0..source.items.len()).filter(move |index| {
        let item = &source.items[*index];
        lexed.line(lexed.tokens[item.open].start) <= line
            && line <= lexed.line(lexed.tokens[item.close].start)
    })
}

/// The fns that enumerate a corpus under `fuzz/`: a string literal naming one, in a fn of
/// `enumerating`.
fn corpora(sources: &[Source], enumerating: &Found) -> Found {
    let mut found = Found::new();
    for (file_index, source) in sources.iter().enumerate() {
        let lexed = &source.lexed;
        for at in 0..lexed.tokens.len() {
            if !lexed.literal(at).is_some_and(in_corpus) {
                continue;
            }
            let line = lexed.line(lexed.tokens[at].start);
            for fn_index in fns_at(source, line) {
                if enumerating.contains_key(&(file_index, fn_index)) {
                    found
                        .entry((file_index, fn_index))
                        .or_insert_with(|| (source.file.to_owned(), line));
                }
            }
        }
    }
    found
}

/// The fns whose body holds a census read.
fn direct(sources: &[Source], tracked: &BTreeSet<String>, enumerating: &Found) -> Found {
    let mut found = corpora(sources, enumerating);
    for (file_index, source) in sources.iter().enumerate() {
        let lexed = &source.lexed;
        for (line, read) in source_reads(lexed, tracked) {
            let viewed = matches!(
                read,
                SourceRead::RustTree { .. } | SourceRead::Family { .. }
            );
            if viewed && !view_called_on(source, line) {
                continue;
            }
            for fn_index in fns_at(source, line) {
                let counts = match &read {
                    SourceRead::Path(path) => {
                        in_source_trees(path) && enumerating.contains_key(&(file_index, fn_index))
                    }
                    _ => true,
                };
                if counts {
                    found
                        .entry((file_index, fn_index))
                        .or_insert_with(|| (source.file.to_owned(), line));
                }
            }
        }
    }
    found
}

/// The census tests of the integration crate, sorted by name.
pub(crate) fn census_tests(files: &Files) -> Result<Vec<Census>, TreeError> {
    let modules = modtree::module_map(files)?;
    let tracked: BTreeSet<String> = files.keys().cloned().collect();
    let sources = sources(files, &modules);
    let mut census = direct(&sources, &tracked, &enumerators(&sources));
    propagate(&sources, &mut census);

    let mut tests = BTreeSet::new();
    for (file_index, source) in sources.iter().enumerate() {
        let spans = source.lexed.inline_modules();
        for (at, name) in source.lexed.test_fns() {
            let Some(fn_index) = source.items.iter().position(|item| item.at == at) else {
                continue;
            };
            let Some((file, line)) = census.get(&(file_index, fn_index)) else {
                continue;
            };
            let inline = Lexed::inline_path(&spans, at);
            for owner in &source.owners {
                tests.insert(Census {
                    test: join_path(&join_path(owner, &inline), name),
                    file: file.clone(),
                    line: *line,
                });
            }
        }
    }
    Ok(tests.into_iter().collect())
}
