//! FROZEN ACCEPTANCE (licences191): the work of other people travels with the download. Each platform
//! has one committed file of notices and `ae licenses` prints it.
//!
//! ORACLE: `.local/brief-licences191.md` and `.local/showcase/part-c-licences.md`. What is linked is
//! what cargo itself resolves for the release target. The texts of ae, Preact, htm and models.dev
//! are the files of this tree, and those of ring the files that cargo unpacked. That an archive keeps
//! its three members, tests/it/gate/relprep_spec.rs judges on a real archive.
//!
//! The layout is the one agreed with the generator: header rows
//! `kind<TAB>name<TAB>version<TAB>licence<TAB>ids`, an empty line, then for each id a block of the
//! line `=== id ===`, one line `name version` for each package of the text, an empty line and the
//! text.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance reads the committed files and the tree, and asks cargo what is linked"
)]

use super::cli::{ae_hermetic, helper};
use ae::install::sha256_hex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// `COPYRIGHT` of the musl 1.2.5 release (https://musl.libc.org/releases/musl-1.2.5.tar.gz), the
/// libc of the Linux build.
const MUSL: &str = "f9bc4423732350eb0b3f7ed7e91d530298476f8fec0c6c427a1c04ade22655af";

/// The two platforms of a release and the Rust target of each.
const PLATFORMS: [(&str, &str); 2] = [
    ("darwin-arm64", "aarch64-apple-darwin"),
    ("linux-x86_64-musl", "x86_64-unknown-linux-musl"),
];

/// One package that a file names: kind, name and version.
type Listed = (String, String, String);

fn listed(kind: &str, name: &str, version: &str) -> Listed {
    (kind.to_owned(), name.to_owned(), version.to_owned())
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn text(path: &str) -> String {
    let path = root().join(path);
    std::fs::read_to_string(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))
}

fn file_name(platform: &str) -> String {
    format!("THIRD-PARTY-LICENSES-{platform}.txt")
}

struct Row {
    kind: String,
    name: String,
    version: String,
    licence: String,
    ids: Vec<String>,
}

struct Block {
    id: String,
    /// The lines above the text.
    owners: BTreeSet<String>,
    text: String,
}

/// The committed file of one platform.
struct Notices {
    rows: Vec<Row>,
    blocks: Vec<Block>,
}

/// The id of a line that opens a block.
fn opens(line: &str) -> Option<&str> {
    let id = line.strip_prefix("=== ")?.strip_suffix(" ===")?;
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).then_some(id)
}

fn notices(platform: &str) -> Notices {
    let all = text(&file_name(platform));
    let mut lines = all.split('\n').peekable();
    let mut rows = Vec::new();
    while let Some(line) = lines.next_if(|line| opens(line).is_none()) {
        if line.is_empty() {
            continue;
        }
        let cells: Vec<&str> = line.split('\t').collect();
        let [kind, name, version, licence, ids] = cells[..] else {
            panic!("{platform}: a header row of five cells, not {line:?}");
        };
        rows.push(Row {
            kind: kind.to_owned(),
            name: name.to_owned(),
            version: version.to_owned(),
            licence: licence.to_owned(),
            ids: ids.split(',').map(str::to_owned).collect(),
        });
    }
    let mut blocks = Vec::new();
    while let Some(line) = lines.next() {
        let id = opens(line).expect("SETUP: a block line").to_owned();
        let owners = lines.by_ref().take_while(|line| !line.is_empty());
        let owners = owners.map(str::to_owned).collect();
        let mut body = Vec::new();
        while let Some(line) = lines.next_if(|line| opens(line).is_none()) {
            body.push(line);
        }
        let text = body.join("\n").trim_end_matches('\n').to_owned();
        blocks.push(Block { id, owners, text });
    }
    Notices { rows, blocks }
}

impl Notices {
    /// The row of the package `name` and the texts that it points at.
    fn of(&self, name: &str) -> (&Row, Vec<&str>) {
        let row = self.rows.iter().find(|row| row.name == name);
        let row = row.unwrap_or_else(|| panic!("no row of {name}"));
        let mine = self
            .blocks
            .iter()
            .filter(|block| row.ids.contains(&block.id));
        (row, mine.map(|block| block.text.as_str()).collect())
    }
}

/// What cargo prints for `args`, run on this tree.
fn cargo(args: &[&str]) -> String {
    let mut cargo = helper(Path::new(env!("CARGO")));
    // The runner gives a child a scratch home. Cargo and rustup need the one they were built in.
    cargo
        .current_dir(root())
        .env("HOME", env!("HOME"))
        .args(args);
    let said = cargo.output().expect("SETUP: cargo runs");
    let why = String::from_utf8_lossy(&said.stderr);
    assert!(said.status.success(), "cargo {args:?}: {why}");
    String::from_utf8(said.stdout).expect("SETUP: cargo prints UTF-8")
}

/// Name and version of every package that the release of `target` links, as cargo resolves it:
/// normal dependencies with the default features, without proc macros and what only they use.
fn linked(target: &str) -> BTreeSet<(String, String)> {
    let tree = cargo(&[
        "tree",
        "--color",
        "never",
        "--locked",
        "--target",
        target,
        "-e",
        "normal,no-proc-macro",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]);
    let found: BTreeSet<_> = tree
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (name, version) = (words.next()?, words.next()?.strip_prefix('v')?);
            (name != "ae").then(|| (name.to_owned(), version.to_owned()))
        })
        .collect();
    assert!(found.len() > 20, "SETUP: a whole graph: {tree}");
    found
}

/// The folder of the linked crate `name` as cargo unpacked it from its archive.
fn unpacked(name: &str) -> PathBuf {
    let (_, target) = PLATFORMS[0];
    let said = cargo(&[
        "metadata",
        "--locked",
        "--format-version=1",
        "--filter-platform",
        target,
    ]);
    let all = ae::json::parse(&said).expect("SETUP: cargo metadata is JSON");
    let Some(ae::json::Value::Arr(packages)) = all.get("packages") else {
        panic!("SETUP: cargo metadata names its packages");
    };
    let package = packages.iter().find(|p| p.get_str("name") == Some(name));
    let manifest = package.and_then(|p| p.get_str("manifest_path"));
    let manifest = Path::new(manifest.expect("SETUP: the manifest of the crate"));
    manifest
        .parent()
        .expect("SETUP: a manifest in a folder")
        .to_owned()
}

/// Every package of Cargo.lock with its version.
fn locked() -> BTreeSet<(String, String)> {
    let value = |line: &str, key: &str| Some(line.strip_prefix(key)?.strip_suffix('"')?.to_owned());
    let lock = text("Cargo.lock");
    let mut lines = lock.lines();
    let mut found = BTreeSet::new();
    while let Some(line) = lines.next() {
        if let Some(name) = value(line, "name = \"") {
            let version = lines.next().and_then(|line| value(line, "version = \""));
            found.insert((name, version.expect("SETUP: a version below a name")));
        }
    }
    found
}

/// The packages of `ae web` and their versions, as the vendor record of the tree names them.
fn vendored() -> BTreeSet<(String, String)> {
    let found: BTreeSet<_> = text("src/l5_ui/web/assets/VENDOR.md")
        .lines()
        .filter_map(|line| {
            let mut cells = line.split('|').map(str::trim);
            let (file, package) = (cells.nth(1)?, cells.next()?);
            let (name, version) = package.split_once(' ')?;
            (file.ends_with(".mjs") && !version.contains(' '))
                .then(|| (name.to_owned(), version.to_owned()))
        })
        .collect();
    assert_eq!(found.len(), 2, "SETUP: preact and htm: {found:?}");
    found
}

/// The day of the models.dev snapshot that ae carries.
fn catalog_date() -> String {
    let source = text("src/l2_model/catalog/snapshot.rs");
    let date = source.split("const DATE: &str = \"").nth(1);
    let date = date.and_then(|rest| rest.split('"').next());
    date.expect("SETUP: the day of the snapshot").to_owned()
}

/// What the file of `platform` has to name: what cargo links, and what ae carries beside crates.
fn expected(platform: &str, target: &str) -> BTreeSet<Listed> {
    let crates = linked(target).into_iter();
    let mut all: BTreeSet<_> = crates.map(|(name, v)| listed("crate", &name, &v)).collect();
    all.insert(listed("ae", "ae", "-"));
    all.extend(vendored().iter().map(|(name, v)| listed("web", name, v)));
    all.insert(listed("data", "models.dev", &catalog_date()));
    if platform.starts_with("linux") {
        all.insert(listed("libc", "musl", "1.2.5"));
    }
    all
}

/// Kills: a package that is linked and not named, one that is named and not linked (a build, test,
/// proc-macro or other-platform package), a version that is not the one of Cargo.lock, a package
/// that stands twice, and a missing or extra row for ae, Preact, htm, models.dev or musl.
#[test]
fn licences191_each_file_names_exactly_what_its_platform_links() {
    // Both graphs and the lock first: a run without the files still proves that cargo answers.
    let graphs = PLATFORMS.map(|(platform, target)| (platform, expected(platform, target)));
    let locked = locked();
    for (platform, expected) in graphs {
        let rows = notices(platform).rows;
        let crates = rows.iter().filter(|r| r.kind == "crate");
        let unlocked: Vec<_> = crates
            .map(|r| (r.name.clone(), r.version.clone()))
            .filter(|package| !locked.contains(package))
            .collect();
        assert!(
            unlocked.is_empty(),
            "{platform}: not in Cargo.lock: {unlocked:?}"
        );
        let named = rows.iter().map(|r| listed(&r.kind, &r.name, &r.version));
        let named: BTreeSet<_> = named.collect();
        assert_eq!(
            named.len(),
            rows.len(),
            "{platform}: a package stands twice"
        );
        let missing: Vec<_> = expected.difference(&named).collect();
        let unlinked: Vec<_> = named.difference(&expected).collect();
        assert!(
            missing.is_empty() && unlinked.is_empty(),
            "{platform}: missing {missing:?}, not linked {unlinked:?}"
        );
    }
}

/// Kills: a row without a text, a text that no row points at, an empty text, a list above a text
/// that is not the one of its rows, and one text that stands twice.
#[test]
fn licences191_every_row_has_its_text_below_the_list_of_its_packages() {
    for (platform, _) in PLATFORMS {
        let Notices { rows, blocks } = notices(platform);
        let mut pointed: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for row in &rows {
            assert!(!row.licence.is_empty(), "{platform}: {}", row.name);
            for id in &row.ids {
                let owner = format!("{} {}", row.name, row.version);
                pointed.entry(id.as_str()).or_default().insert(owner);
            }
        }
        let mut texts = BTreeSet::new();
        for block in &blocks {
            let id = &block.id;
            let owners = pointed.remove(id.as_str());
            assert_eq!(owners.as_ref(), Some(&block.owners), "{platform}: {id}");
            assert!(!block.text.trim().is_empty(), "{platform}: {id} is empty");
            assert!(texts.insert(&block.text), "{platform}: {id} stands twice");
        }
        assert!(pointed.is_empty(), "{platform}: no text for {pointed:?}");
    }
}

/// Kills: the licence of ae, Preact, htm, the models.dev data or musl left out, retyped, cut or put
/// under another name, and a licence word that is not theirs. A text is compared byte for byte but
/// for the newlines at its end, which the layout sets.
#[test]
fn licences191_the_texts_that_the_tree_carries_stand_byte_for_byte() {
    let own = [
        ("ae", "MIT", "LICENSE"),
        ("preact", "MIT", "src/l5_ui/web/assets/LICENSE-preact.txt"),
        ("htm", "Apache-2.0", "src/l5_ui/web/assets/LICENSE-htm.txt"),
        (
            "models.dev",
            "MIT",
            "examples/catalog_gen.models.dev-LICENSE",
        ),
    ];
    let own = own.map(|(name, licence, path)| (name, licence, path, text(path)));
    for (platform, _) in PLATFORMS {
        let notices = notices(platform);
        for (name, licence, path, carried) in &own {
            let (row, texts) = notices.of(name);
            assert_eq!(row.licence, *licence, "{platform}: {name}");
            let carried = carried.trim_end_matches('\n');
            assert!(texts.contains(&carried), "{platform}: {name} and {path}");
        }
        if platform.starts_with("linux") {
            let (row, texts) = notices.of("musl");
            assert_eq!(row.licence, "MIT", "{platform}: musl");
            let upstream = |text: &&str| sha256_hex(format!("{text}\n").as_bytes()) == MUSL;
            assert!(
                texts.iter().any(upstream),
                "{platform}: not the COPYRIGHT of the musl release"
            );
        }
    }
}

/// Kills: a text of ring that is left out. ring takes code of other projects, keeps their licences
/// in files of their own and names them in its licence file: all of them apply at once.
#[test]
fn licences191_ring_stands_with_every_licence_file_of_its_archive() {
    let ring = unpacked("ring");
    let files = [
        "LICENSE",
        "LICENSE-other-bits",
        "LICENSE-BoringSSL",
        "src/polyfill/once_cell/LICENSE-MIT",
        "third_party/fiat/LICENSE",
    ];
    let files = files.map(|file| {
        let path = ring.join(file);
        let carried = std::fs::read_to_string(&path).expect("SETUP: a licence file of ring");
        (file, carried)
    });
    for (platform, _) in PLATFORMS {
        let notices = notices(platform);
        let (row, texts) = notices.of("ring");
        assert_eq!(row.licence, "Apache-2.0 AND ISC", "{platform}: ring");
        for (file, carried) in &files {
            let carried = carried.trim_end_matches('\n');
            assert!(texts.contains(&carried), "{platform}: ring without {file}");
        }
    }
}

/// Kills: a file above 2 MiB, one that is not text and one that names a path of the machine that
/// wrote it.
#[test]
fn licences191_each_file_is_small_text_without_a_private_path() {
    for (platform, _) in PLATFORMS {
        let all = text(&file_name(platform));
        assert!(all.len() < 2 << 20, "{platform}: {} bytes", all.len());
        assert!(!all.contains('\0'), "{platform}: a NUL");
        let places = ["/Users/", "/home/", "/.cargo/", "registry/src"];
        for private in places.into_iter().chain([env!("CARGO_MANIFEST_DIR")]) {
            assert!(!all.contains(private), "{platform}: {private}");
        }
    }
}

/// Kills: a program that prints other bytes than the committed file of its platform or adds a line
/// to them, and one that needs a config or tmux or writes into a home.
#[test]
fn licences191_ae_licenses_prints_the_file_of_its_platform_in_a_blank_home_without_tmux() {
    let mac = cfg!(target_os = "macos");
    let (platform, _) = PLATFORMS[usize::from(!mac)];
    let (mut ae, home) = ae_hermetic();
    // No folder in the search path, so neither tmux nor any other program.
    let said = ae.arg("licenses").env("PATH", "").output();
    let said = said.expect("ae runs");
    let why = String::from_utf8_lossy(&said.stderr);
    assert_eq!((said.status.code(), &*why), (Some(0), ""));
    let file = text(&file_name(platform));
    let printed = String::from_utf8_lossy(&said.stdout);
    assert!(
        said.stdout == file.as_bytes(),
        "`ae licenses` is not {platform}: {} and {} bytes, from {:?}",
        said.stdout.len(),
        file.len(),
        printed.lines().next()
    );
    assert!(!home.exists(), "a blank home stays blank");
}
