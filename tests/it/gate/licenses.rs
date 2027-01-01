//! Shared by the merge guard and the release example. Only Cargo selects the linked packages.
#![allow(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    reason = "the generator reads pinned inputs and stops at a missing or malformed field"
)]

use ae::json::{Value, parse};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

#[derive(Default)]
struct Notices {
    index: String,
    blocks: Vec<(String, String)>,
}

impl Notices {
    fn add(&mut self, kind: &str, name: &str, version: &str, license: &str, texts: &[String]) {
        let mut ids = Vec::new();
        for text in texts {
            assert!(!text.trim().is_empty(), "empty license for {name}");
            let id = self
                .blocks
                .iter()
                .position(|(body, _)| body == text)
                .unwrap_or_else(|| {
                    self.blocks.push((text.clone(), String::new()));
                    self.blocks.len() - 1
                });
            writeln!(self.blocks[id].1, "{name} {version}").unwrap();
            ids.push((id + 1).to_string());
        }
        let ids = ids.join(",");
        writeln!(self.index, "{kind}\t{name}\t{version}\t{license}\t{ids}").unwrap();
    }
    fn render(mut self) -> String {
        for (i, (body, owners)) in self.blocks.iter().enumerate() {
            write!(self.index, "\n=== {} ===\n{owners}\n{body}", i + 1).unwrap();
            if !body.ends_with('\n') {
                self.index.push('\n');
            }
        }
        self.index
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn package(rows: &mut Notices, package: &Value) {
    let get = |key| package.get_str(key).unwrap();
    let (name, version) = (get("name"), get("version"));
    let Some(license) = package.get_str("license") else {
        panic!("no license for {name}")
    };
    let dir = Path::new(get("manifest_path")).parent().unwrap();
    let (choice, file) = match (name, license) {
        ("ryu", "Apache-2.0 OR BSL-1.0") => ("Apache-2.0", "LICENSE-APACHE"),
        ("ureq-proto", "MIT OR Apache-2.0") => ("MIT", "LICENSE-MIT.txt"),
        ("untrusted", "ISC") => ("ISC", "LICENSE.txt"),
        (_, other) if other != "MIT" && other.split(" OR ").any(|part| part == "MIT") => {
            ("MIT", "LICENSE-MIT")
        }
        (
            _,
            "MIT" | "Zlib" | "Apache-2.0 AND ISC" | "ISC" | "BSD-3-Clause" | "CDLA-Permissive-2.0",
        ) => (license, "LICENSE"),
        _ => panic!("choose a license for {name} {version}: {license}"),
    };
    let mut texts = vec![read(&dir.join(file))];
    for extra in ["COPYRIGHT", "COPYING", "NOTICE"] {
        let path = dir.join(extra);
        if path.try_exists().unwrap() {
            texts.push(read(&path));
        }
    }
    if name == "ring" {
        for extra in [
            "LICENSE-other-bits",
            "LICENSE-BoringSSL",
            "src/polyfill/once_cell/LICENSE-MIT",
            "third_party/fiat/LICENSE",
        ] {
            texts.push(read(&dir.join(extra)));
        }
        // Sorted, distinct copyright lines from the pinned archive, including assembly.
        let file = format!("examples/licenses.ring-{version}-NOTICE");
        texts.push(read(Path::new(&file)));
    }
    rows.add("crate", name, version, choice, &texts);
}

pub(crate) fn generate(cargo: fn(&[&str]) -> std::io::Result<std::process::Output>, check: bool) {
    let resolve = |args: &[&str]| {
        let out = cargo(args).unwrap();
        assert!(
            out.status.success(),
            "cargo {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    for (platform, target) in [
        ("darwin-arm64", "aarch64-apple-darwin"),
        ("linux-x86_64-musl", "x86_64-unknown-linux-musl"),
    ] {
        let filter = "--filter-platform";
        let args = ["metadata", "--locked", "--format-version=1", filter, target];
        let metadata = parse(&resolve(&args)).unwrap();
        let Some(Value::Arr(packages)) = metadata.get("packages") else {
            panic!("missing packages")
        };
        let edges = "-enormal,no-proc-macro";
        let prefix = "--prefix=none";
        let tree = resolve(&["tree", "--locked", "--target", target, edges, prefix]);
        let mut rows = Notices::default();
        rows.add("ae", "ae", "-", "MIT", &[read(Path::new("LICENSE"))]);
        let mut linked = BTreeMap::new();
        for line in tree.lines() {
            let mut fields = line.split_whitespace();
            let name = fields.next().unwrap();
            if name != "ae" {
                let version = fields.next().unwrap().trim_start_matches('v');
                linked.insert((name, version), line);
            }
        }
        for ((n, v), line) in linked {
            let matches =
                |p: &&Value| p.get_str("name") == Some(n) && p.get_str("version") == Some(v);
            let p = packages
                .iter()
                .find(matches)
                .unwrap_or_else(|| panic!("missing {line}"));
            package(&mut rows, p);
        }
        let mut local =
            |kind, n, v, l, file: &str| rows.add(kind, n, v, l, &[read(Path::new(file))]);
        let web = |file| format!("src/l5_ui/web/assets/LICENSE-{file}.txt");
        let pins = read(Path::new("src/l5_ui/web/assets/VENDOR.md"));
        let version = |key: &str| pins.split_once(key).unwrap().1.split(' ').next().unwrap();
        local("web", "preact", version("| preact "), "MIT", &web("preact"));
        local("web", "htm", version("| htm "), "Apache-2.0", &web("htm"));
        let models = "examples/catalog_gen.models.dev-LICENSE";
        let snapshot = read(Path::new("src/l2_model/catalog/snapshot.rs"));
        let date = snapshot.split_once("const DATE: &str = ").unwrap().1;
        let day = date.split('"').nth(1).unwrap();
        local("data", "models.dev", day, "MIT", models);
        if platform.starts_with("linux") {
            // https://musl.libc.org/releases/musl-1.2.5.tar.gz, COPYRIGHT in full.
            let musl = "examples/licenses.musl-COPYRIGHT";
            local("libc", "musl", "1.2.5", "MIT", musl);
        }
        let output = rows.render();
        let path = format!("THIRD-PARTY-LICENSES-{platform}.txt");
        assert!(
            output.len() < 2 << 20
                && !["\0", "/Users/", "/home/", "/.cargo/"]
                    .iter()
                    .any(|s| output.contains(*s)),
            "invalid {path}"
        );
        if check {
            assert!(
                read(Path::new(&path)) == output,
                "{path} is stale; run just licenses"
            );
        } else {
            std::fs::write(path, output).unwrap();
        }
    }
}
