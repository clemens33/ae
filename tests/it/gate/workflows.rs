//! Hosted workflow policy. The fixed inventory and selectors keep runner labels
//! and groups out of this repository. GitHub workflow state is external evidence.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

const RUST: &str = "rust.yml";
const RELEASE: &str = "release.yml";
const WORKFLOWS: [&str; 2] = [RUST, RELEASE];
const LINUX_IF: &str = "matrix.name == 'linux-x86_64'";
const TAG_IF: &str = "github.ref_type == 'tag'";

type Verdict<T = ()> = Result<T, String>;
type Mapping<'a> = BTreeMap<&'a str, Node<'a>>;

#[derive(Debug)]
enum Node<'a> {
    Map(Mapping<'a>),
    Sequence(Vec<Mapping<'a>>),
    Scalar(&'a str),
    Block(Vec<&'a str>),
}

/// Parse canonical two-space block mappings and sequences of mappings. Retain
/// literal scripts as text. Flow values are opaque scalars and must
/// match a policy field before they can carry any structure. Quoted keys, tags,
/// anchors, folded blocks and multiline plain/quoted scalars all fail closed.
struct Document<'a> {
    lines: Vec<&'a str>,
    cursor: usize,
}

fn indentation(line: &str) -> (usize, &str) {
    let text = line.trim_start_matches(' ');
    (line.len() - text.len(), text)
}

impl<'a> Document<'a> {
    fn parse(text: &'a str) -> Verdict<Mapping<'a>> {
        if text.contains('\r') {
            return Err("workflow files must use LF line endings".to_owned());
        }
        let mut doc = Self {
            lines: text.lines().collect(),
            cursor: 0,
        };
        let map = doc.mapping(0, None)?;
        if doc.peek().is_some() {
            return Err(format!(
                "unread workflow structure at line {}",
                doc.cursor + 1
            ));
        }
        Ok(map)
    }

    fn peek(&mut self) -> Option<(usize, &'a str)> {
        while let Some(line) = self.lines.get(self.cursor) {
            let (indent, text) = indentation(line);
            if !text.is_empty() && !text.starts_with('#') {
                return Some((indent, text));
            }
            self.cursor += 1;
        }
        None
    }

    fn mapping(&mut self, indent: usize, head: Option<&'a str>) -> Verdict<Mapping<'a>> {
        if indent > 20 {
            return Err("workflow nesting exceeds the reviewed grammar".to_owned());
        }
        let mut map = Mapping::new();
        if let Some(line) = head {
            self.entry(&mut map, indent, line)?;
        }
        while let Some((next, line)) = self.peek() {
            if next < indent || (next == indent && line.starts_with("- ")) {
                break;
            }
            if next != indent {
                return Err(format!(
                    "unexpected indentation at line {}",
                    self.cursor + 1
                ));
            }
            self.cursor += 1;
            self.entry(&mut map, indent, line)?;
        }
        Ok(map)
    }

    fn sequence(&mut self, indent: usize) -> Verdict<Vec<Mapping<'a>>> {
        let mut entries = Vec::new();
        while let Some((next, line)) = self.peek() {
            if next < indent {
                break;
            }
            let head = line
                .strip_prefix("- ")
                .filter(|_| next == indent)
                .ok_or_else(|| format!("expected block sequence at line {}", self.cursor + 1))?;
            self.cursor += 1;
            entries.push(self.mapping(indent + 2, Some(head))?);
        }
        Ok(entries)
    }

    fn entry(&mut self, map: &mut Mapping<'a>, indent: usize, line: &'a str) -> Verdict {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("expected workflow key: {line}"))?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(format!("unsupported workflow key `{key}`"));
        }
        if !value.is_empty() && !value.starts_with(' ') {
            return Err(format!("expected a space after `{key}:`"));
        }
        let value = value.trim();
        let node = match value {
            "" => match self.peek() {
                Some((next, child)) if next == indent + 2 && child.starts_with("- ") => {
                    Node::Sequence(self.sequence(next)?)
                }
                Some((next, _)) if next == indent + 2 => Node::Map(self.mapping(next, None)?),
                _ => Node::Scalar(""),
            },
            "|" => Node::Block(self.block(indent + 2)),
            value if value.starts_with(['&', '*', '!', '|', '>', '%', '@', '`']) => {
                return Err(format!("unsupported YAML value for `{key}`"));
            }
            value if value.starts_with('"') && value.contains('\\') => {
                return Err(format!("escaped YAML value for `{key}`"));
            }
            value => Node::Scalar(value),
        };
        if map.insert(key, node).is_some() {
            return Err(format!("duplicate workflow key `{key}`"));
        }
        Ok(())
    }

    fn block(&mut self, indent: usize) -> Vec<&'a str> {
        let mut body = Vec::new();
        while let Some(line) = self.lines.get(self.cursor) {
            if line.trim().is_empty() {
                body.push("");
            } else if indentation(line).0 >= indent {
                body.push(&line[indent..]);
            } else {
                break;
            }
            self.cursor += 1;
        }
        body
    }
}

fn keys(map: &Mapping<'_>, allowed: &[&str], scope: &str) -> Verdict {
    if let Some(key) = map.keys().find(|key| !allowed.contains(key)) {
        return Err(format!("unknown {scope} key `{key}`"));
    }
    Ok(())
}

fn table<'m, 'a>(map: &'m Mapping<'a>, key: &str) -> Verdict<&'m Mapping<'a>> {
    match map.get(key) {
        Some(Node::Map(value)) => Ok(value),
        _ => Err(format!("`{key}` needs a block mapping")),
    }
}

fn entries<'m, 'a>(map: &'m Mapping<'a>, key: &str) -> Verdict<&'m [Mapping<'a>]> {
    match map.get(key) {
        Some(Node::Sequence(value)) if !value.is_empty() => Ok(value),
        _ => Err(format!("`{key}` needs a nonempty block sequence")),
    }
}

fn scalar<'a>(map: &Mapping<'a>, key: &str) -> Option<&'a str> {
    match map.get(key) {
        Some(Node::Scalar(value)) => Some(value),
        _ => None,
    }
}

fn exact(map: &Mapping<'_>, key: &str, want: &str) -> Verdict {
    if scalar(map, key) == Some(want) {
        return Ok(());
    }
    Err(format!("`{key}` must be `{want}`"))
}

/// A forbidden context is rejected before the step kind or scalar field can
/// hide it. Recognize property names in dot and literal bracket form.
fn contexts(text: &str) -> Verdict {
    let lower = text.to_ascii_lowercase();
    let github_token = context_properties(&lower, "github").any(|next| {
        next.trim_start_matches(['\'', '"'])
            .split(|ch| !identifier(ch))
            .next()
            == Some("token")
    });
    if context_properties(&lower, "secrets").next().is_some() || github_token {
        return Err("workflow references a credentials context".to_owned());
    }
    Ok(())
}

fn identifier(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn context_properties<'a>(text: &'a str, root: &'static str) -> impl Iterator<Item = &'a str> {
    text.match_indices(root).filter_map(move |(index, found)| {
        if text[..index].ends_with(identifier) {
            return None;
        }
        let next = text[index + found.len()..].trim_start();
        next.strip_prefix(['.', '[']).map(str::trim_start)
    })
}

fn source_contexts(doc: &Mapping<'_>) -> Verdict {
    for node in doc.values() {
        match node {
            Node::Map(map) => source_contexts(map)?,
            Node::Sequence(items) => {
                for item in items {
                    source_contexts(item)?;
                }
            }
            Node::Scalar(value) => contexts(value)?,
            Node::Block(lines) => {
                for line in lines {
                    contexts(line)?;
                }
            }
        }
    }
    Ok(())
}

fn trigger(doc: &Mapping<'_>, file: &str) -> Verdict {
    let on = table(doc, "on")
        .map_err(|_| "on must be a block mapping with only workflow_dispatch".to_owned())?;
    keys(on, &["workflow_dispatch"], "trigger")?;
    if file == RELEASE {
        return exact(on, "workflow_dispatch", "");
    }
    let dispatch = table(on, "workflow_dispatch")?;
    keys(dispatch, &["inputs"], "dispatch")?;
    let inputs = table(dispatch, "inputs")?;
    keys(inputs, &["mutants"], "dispatch input")?;
    let mutants = table(inputs, "mutants")?;
    keys(
        mutants,
        &["description", "type", "default", "required"],
        "mutants input",
    )?;
    exact(mutants, "type", "boolean")?;
    exact(mutants, "default", "false")?;
    if mutants.contains_key("required") {
        exact(mutants, "required", "false")?;
    }
    Ok(())
}

fn permissions(doc: &Mapping<'_>) -> Verdict {
    if scalar(doc, "permissions") == Some("{}") {
        return Ok(());
    }
    let permissions = table(doc, "permissions")?;
    keys(permissions, &["contents"], "permissions")?;
    exact(permissions, "contents", "read")
}

fn string_fields(map: &Mapping<'_>, key: &str) -> Verdict {
    if map.contains_key(key)
        && table(map, key)?.values().any(|node| {
            !matches!(node, Node::Scalar(value) if !value.starts_with(['[', '{']))
                && !matches!(node, Node::Block(_))
        })
    {
        return Err(format!("{key} values must be scalar"));
    }
    Ok(())
}

fn matrix<'m, 'a>(job: &'m Mapping<'a>) -> Verdict<&'m [Mapping<'a>]> {
    let strategy = table(job, "strategy")?;
    keys(strategy, &["fail-fast", "matrix"], "strategy")?;
    exact(strategy, "fail-fast", "false")?;
    let matrix = table(strategy, "matrix")?;
    keys(matrix, &["include"], "matrix")?;
    let includes = entries(matrix, "include")?;
    if includes.len() != 2 {
        return Err("matrix must contain exactly two include rows".to_owned());
    }
    Ok(includes)
}

fn hosted_matrix(job: &Mapping<'_>) -> Verdict {
    exact(job, "runs-on", "${{ matrix.os }}")?;
    let mut selectors = Vec::new();
    for row in matrix(job)? {
        keys(row, &["os", "name"], "hosted matrix row")?;
        selectors.push((scalar(row, "os"), scalar(row, "name")));
    }
    selectors.sort_unstable();
    match selectors.as_slice() {
        [
            (Some("macos-15"), Some("macos-arm64")),
            (Some("ubuntu-24.04"), Some("linux-x86_64")),
        ] => Ok(()),
        _ => Err("hosted matrix must bind exact ubuntu-24.04 and macos-15 selectors".to_owned()),
    }
}

fn pinned_action(value: &str) -> Verdict {
    let (pin, note) = value
        .split_once(" # ")
        .ok_or_else(|| "action needs a SHA and trailing version comment".to_owned())?;
    let (action, sha) = pin
        .split_once('@')
        .ok_or_else(|| "action needs a full SHA".to_owned())?;
    let name = action.strip_prefix("actions/").unwrap_or_default();
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || sha.len() != 40
        || !sha.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !note
            .strip_prefix('v')
            .is_some_and(|version| version.starts_with(|ch: char| ch.is_ascii_digit()))
    {
        return Err("action needs a first-party actions/ name and a full SHA".to_owned());
    }
    Ok(())
}

fn run_text(text: &str) -> Verdict {
    if text.contains("${{") || text.to_ascii_lowercase().contains("github.event") {
        return Err("GitHub expression or event context in run text".to_owned());
    }
    Ok(())
}

fn run_step(step: &Mapping<'_>) -> Verdict {
    match step.get("run") {
        Some(Node::Scalar(value))
            if !value.is_empty() && !value.starts_with(['[', '{', '"', '\'']) =>
        {
            run_text(value)
        }
        Some(Node::Block(lines)) if lines.iter().any(|line| !line.trim().is_empty()) => {
            lines.iter().try_for_each(|line| run_text(line))
        }
        _ => Err("run must be a literal command or nonempty `|` script".to_owned()),
    }
}

fn steps<'m, 'a>(job: &'m Mapping<'a>) -> Verdict<&'m [Mapping<'a>]> {
    let steps = entries(job, "steps")?;
    for step in steps {
        keys(
            step,
            &["name", "id", "if", "uses", "with", "env", "shell", "run"],
            "step",
        )?;
        string_fields(step, "env")?;
        string_fields(step, "with")?;
        match (step.contains_key("uses"), step.contains_key("run")) {
            (true, false) => {
                pinned_action(scalar(step, "uses").unwrap_or_default())?;
            }
            (false, true) => {
                if step.contains_key("with") {
                    return Err("run step cannot have with".to_owned());
                }
                run_step(step)?;
            }
            _ => return Err("step must select exactly one of run and uses".to_owned()),
        }
    }
    Ok(steps)
}

fn find_run<'m, 'a>(steps: &'m [Mapping<'a>], command: &str) -> Verdict<&'m Mapping<'a>> {
    let mut matches = steps.iter().filter(|step| match step.get("run") {
        Some(Node::Scalar(line)) => *line == command,
        Some(Node::Block(lines)) => lines.iter().any(|line| line.trim() == command),
        _ => false,
    });
    let result = matches
        .next()
        .ok_or_else(|| format!("missing required command `{command}`"))?;
    if matches.next().is_some() {
        return Err(format!("repeated required command `{command}`"));
    }
    Ok(result)
}

fn unconditional(step: &Mapping<'_>, command: &str) -> Verdict {
    if step.contains_key("if") {
        return Err(format!(
            "required command `{command}` must run on every eligible dispatch"
        ));
    }
    if step.contains_key("shell") && scalar(step, "shell") != Some("bash") {
        return Err(format!(
            "required command `{command}` needs the normal shell"
        ));
    }
    Ok(())
}

fn require_lines(step: &Mapping<'_>, proof: &str, required: &[&str]) -> Verdict {
    let Some(Node::Block(lines)) = step.get("run") else {
        return Err(format!("missing {proof} script"));
    };
    let mut remaining = lines.iter().map(|line| line.trim());
    for expected in required {
        if !remaining.any(|line| line == *expected) {
            return Err(format!("{proof} missing or reordered `{expected}`"));
        }
    }
    Ok(())
}

fn rust_proof(job: &Mapping<'_>) -> Verdict {
    hosted_matrix(job)?;
    let steps = steps(job)?;
    for command in ["just rust-check", "just rust-deny", "just rust-vet"] {
        let step = find_run(steps, command)?;
        exact(step, "run", command)?;
        unconditional(step, command)?;
    }
    let full_mutants = find_run(steps, "just rust-mutants")?;
    exact(full_mutants, "run", "just rust-mutants")?;
    match scalar(full_mutants, "if") {
        Some("inputs.mutants" | "github.event_name == 'workflow_dispatch' && inputs.mutants") => {}
        _ => return Err("full mutation lane must be manual opt-in".to_owned()),
    }
    let build = find_run(
        steps,
        "cargo build --release --locked --target x86_64-unknown-linux-musl",
    )?;
    exact(build, "if", LINUX_IF)?;
    require_lines(
        build,
        "rust Linux musl native proof",
        &[
            "cargo build --release --locked --target x86_64-unknown-linux-musl",
            "bin=target/x86_64-unknown-linux-musl/release/ae",
            r#"got="$("$bin" --version)""#,
            r#""$bin" --frobnicate >/dev/null 2>&1"#,
            r#"headers="$(readelf -l "$bin")""#,
            r#"described="$(file -b "$bin")""#,
        ],
    )?;
    let negative = r#""$bin" _net-probe ae-net-probe-must-never-resolve.invalid >/dev/null 2>&1"#;
    let dns = find_run(steps, negative)?;
    exact(dns, "if", LINUX_IF)?;
    require_lines(
        dns,
        "rust Linux musl DNS proof",
        &[
            "bin=target/x86_64-unknown-linux-musl/release/ae",
            negative,
            "code=$?",
            r#"[ "$code" -eq 1 ] || {"#,
            r#"out="$("$bin" _net-probe api.telegram.org)" || {"#,
        ],
    )
}

fn release_proof(job: &Mapping<'_>, linux: bool) -> Verdict {
    if condition(job) != TAG_IF {
        return Err("release job if must require a tag ref".to_owned());
    }
    let steps = steps(job)?;
    let target = if linux {
        "linux-x86_64-musl"
    } else {
        "darwin-arm64"
    };
    let version = r#"version="${GITHUB_REF_NAME#v}""#;
    let bundle = format!(r#"just bundle "$version" {target} "$bin""#);
    let proof = find_run(steps, version)?;
    unconditional(proof, &bundle)?;
    let mut commands = vec![
        version,
        r#"want="ae $version""#,
        r#"got="$($bin --version)""#,
        r#"[ "$got" = "$want" ] || { echo "::error::--version printed '$got', want '$want'"; exit 1; }"#,
    ];
    if linux {
        let build = find_run(
            steps,
            "cargo build --release --locked --target x86_64-unknown-linux-musl",
        )?;
        unconditional(build, "musl build")?;
        commands.extend([
            r#"headers="$(readelf -l "$bin")""#,
            r#"described="$(file -b "$bin")""#,
            r#""$bin" _net-probe ae-release-negative-control.invalid >/dev/null 2>&1"#,
            "invalid_code=$?",
            r#"[ "$invalid_code" -eq 1 ] || { echo "::error::.invalid probe exited $invalid_code, want 1"; exit 1; }"#,
            r#""$bin" _net-probe api.telegram.org >/dev/null"#,
        ]);
    } else {
        commands.push(r#""$bin" _net-probe localhost >/dev/null"#);
    }
    commands.push(&bundle);
    require_lines(proof, "release tag and DNS proof", &commands)
}

fn condition<'a>(job: &Mapping<'a>) -> &'a str {
    let value = scalar(job, "if").unwrap_or_default();
    value
        .strip_prefix("${{")
        .and_then(|rest| rest.strip_suffix("}}"))
        .map_or(value, str::trim)
}

fn workflow(file: &str, text: &str) -> Verdict {
    if !WORKFLOWS.contains(&file) {
        return Err("unknown workflow file".to_owned());
    }
    for line in text
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
    {
        if ["nightly", "cargo fuzz", "cargo-fuzz"]
            .iter()
            .any(|word| line.contains(word))
        {
            return Err("workflows carry no nightly and run no fuzzer".to_owned());
        }
    }
    let doc = Document::parse(text)?;
    keys(
        &doc,
        &["name", "on", "permissions", "env", "concurrency", "jobs"],
        "workflow",
    )?;
    trigger(&doc, file)?;
    permissions(&doc)?;
    source_contexts(&doc)?;
    string_fields(&doc, "env")?;
    let jobs = table(&doc, "jobs")?;
    match file {
        RUST => {
            keys(jobs, &["rust"], "job ID")?;
            let job = table(jobs, "rust")?;
            keys(
                job,
                &["name", "runs-on", "timeout-minutes", "strategy", "steps"],
                "hosted job",
            )?;
            rust_proof(job)
        }
        RELEASE => {
            keys(jobs, &["build-linux", "build-macos"], "job ID")?;
            for (id, image) in [("build-linux", "ubuntu-24.04"), ("build-macos", "macos-15")] {
                let job = table(jobs, id)?;
                keys(
                    job,
                    &["name", "if", "runs-on", "timeout-minutes", "steps"],
                    "hosted job",
                )?;
                exact(job, "runs-on", image)?;
                release_proof(job, id == "build-linux")?;
            }
            Ok(())
        }
        _ => Err("unknown workflow file".to_owned()),
    }
}

pub(super) fn workflow_sources(github: &Path) -> Verdict<Vec<(String, String)>> {
    let dir = github.join("workflows");
    if !fs::symlink_metadata(&dir)
        .map_err(|why| format!("{}: {why}", dir.display()))?
        .is_dir()
    {
        return Err(format!("{} must be a real directory", dir.display()));
    }
    let mut result = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|why| format!("{}: {why}", dir.display()))? {
        let entry = entry.map_err(|why| format!("{}: {why}", dir.display()))?;
        let path = entry.path();
        if !entry
            .file_type()
            .map_err(|why| format!("{}: {why}", path.display()))?
            .is_file()
        {
            return Err(format!("{} must be a regular file", path.display()));
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| format!("{}: non-UTF-8 filename", path.display()))?;
        let text = fs::read_to_string(&path).map_err(|why| format!("{}: {why}", path.display()))?;
        result.push((name, text));
    }
    result.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(result)
}

fn inventory(github: &Path) -> Verdict<Vec<(String, String)>> {
    let actions = github.join("actions");
    match fs::symlink_metadata(&actions) {
        Err(why) if why.kind() == ErrorKind::NotFound => workflow_sources(github),
        Err(why) => Err(format!("{}: {why}", actions.display())),
        Ok(_) => Err(format!(
            "{} is outside the workflow inventory",
            actions.display()
        )),
    }
}

fn check_inventory(files: &[(String, String)]) -> Vec<String> {
    let mut result = Vec::new();
    for file in WORKFLOWS {
        if !files.iter().any(|(name, _)| name == file) {
            result.push(format!("missing workflow {file}"));
        }
    }
    for (name, text) in files {
        if let Err(why) = workflow(name, text) {
            result.push(format!("{name}: {why}"));
        }
    }
    result
}

#[test]
fn checked_in_workflows_allow_manual_dispatch_and_only_reviewed_jobs() {
    let files = inventory(&super::root().join(".github")).expect("read reviewed workflows");
    let problems = check_inventory(&files);
    assert!(problems.is_empty(), "{problems:#?}");
}

#[cfg(test)]
mod fixtures {
    use super::*;

    const RUST_GOOD: &str = r#"name: rust
on:
  workflow_dispatch:
    inputs:
      mutants:
        type: boolean
        default: false
permissions:
  contents: read
jobs:
  rust:
    runs-on: ${{ matrix.os }}
    strategy:
      fail-fast: false
      matrix:
        include:
          - os: ubuntu-24.04
            name: linux-x86_64
          - os: macos-15
            name: macos-arm64
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
      - run: just rust-check
      - run: just rust-deny
      - run: just rust-vet
      - if: inputs.mutants
        run: just rust-mutants
      - if: matrix.name == 'linux-x86_64'
        run: |
          cargo build --release --locked --target x86_64-unknown-linux-musl
          bin=target/x86_64-unknown-linux-musl/release/ae
          got="$("$bin" --version)"
          "$bin" --frobnicate >/dev/null 2>&1
          headers="$(readelf -l "$bin")"
          described="$(file -b "$bin")"
      - if: matrix.name == 'linux-x86_64'
        run: |
          bin=target/x86_64-unknown-linux-musl/release/ae
          "$bin" _net-probe ae-net-probe-must-never-resolve.invalid >/dev/null 2>&1
          code=$?
          [ "$code" -eq 1 ] || {
            exit 1
          }
          out="$("$bin" _net-probe api.telegram.org)" || {
            exit 1
          }
"#;

    fn good(file: &str, text: &str) {
        assert_eq!(workflow(file, text), Ok(()), "{file}");
    }

    fn bad(file: &str, text: &str, before: &str, after: &str, label: &str) {
        assert!(text.contains(before), "fixture does not exercise {label}");
        let changed = text.replacen(before, after, 1);
        let finding = workflow(file, &changed).expect_err(label);
        assert!(
            finding.contains(label),
            "expected {label:?}, got {finding:?}"
        );
    }

    #[test]
    fn trigger_and_job_structure_reject_each_unreviewed_path() {
        good(RUST, RUST_GOOD);
        for forbidden in [
            "push",
            "pull_request",
            "pull_request_target",
            "issue_comment",
            "workflow_run",
            "repository_dispatch",
            "schedule",
            "workflow_call",
            "release",
            "create",
            "fork",
            "watch",
        ] {
            bad(
                RUST,
                RUST_GOOD,
                "on:\n",
                &format!("on:\n  {forbidden}:\n"),
                forbidden,
            );
        }
        let dispatch = "on:\n  workflow_dispatch:\n    inputs:\n      mutants:\n        type: boolean\n        default: false\n";
        for alternate in ["on: [pull_request]\n", "on: {pull_request: {}}\n"] {
            bad(
                RUST,
                RUST_GOOD,
                dispatch,
                alternate,
                "only workflow_dispatch",
            );
        }
        for (before, after, label) in [
            ("on:\n", "\"on\":\n", "unsupported workflow key"),
            (
                "  workflow_dispatch:\n",
                "  'workflow_dispatch':\n",
                "unsupported workflow key",
            ),
            (
                "  workflow_dispatch:\n",
                "  'pull_request':\n",
                "unsupported workflow key",
            ),
            (
                "  workflow_dispatch:\n",
                "  workflow_dispatch: &events\n",
                "unsupported YAML value",
            ),
            (
                "  workflow_dispatch:\n",
                "  workflow_dispatch:\n  workflow_dispatch:\n",
                "duplicate workflow key",
            ),
            (
                "name: rust\n",
                "name: rust\nname: repeated\n",
                "duplicate workflow key",
            ),
            (
                "name: rust\n",
                "name: rust\nrun-name: added\n",
                "unknown workflow key",
            ),
            ("  rust:\n", "  rust:\n  rust:\n", "duplicate workflow key"),
            ("  rust:\n", "  unknown:\n", "unknown job ID"),
            (
                "    runs-on: ${{ matrix.os }}\n",
                "    runs-on: ubuntu-24.04\n    runs-on: ${{ matrix.os }}\n",
                "duplicate workflow key",
            ),
            (
                "  rust:\n",
                "  rust:\n    uses: org/repo/.github/workflows/gate.yml@main\n",
                "unknown hosted job key `uses`",
            ),
            (
                "  rust:\n",
                "  rust:\n    container: image\n",
                "unknown hosted job key `container`",
            ),
            (
                "  rust:\n",
                "  rust:\n    services: {}\n",
                "unknown hosted job key `services`",
            ),
        ] {
            bad(RUST, RUST_GOOD, before, after, label);
        }
    }

    #[test]
    fn permissions_actions_contexts_and_actual_shell_text_are_guarded() {
        good(RUST, RUST_GOOD);
        for (before, after, label) in [
            ("permissions:\n  contents: read\n", "", "permissions"),
            ("contents: read", "contents: write", "contents"),
            (
                "contents: read",
                "contents: read\n  actions: write",
                "permissions key `actions`",
            ),
            (
                "  rust:\n",
                "  rust:\n    permissions: {}\n",
                "unknown hosted job key `permissions`",
            ),
            ("3d3c42e5aac5ba805825da76410c181273ba90b1", "v7", "full SHA"),
            ("actions/checkout", "other/checkout", "first-party"),
            (
                "actions/checkout",
                "actions/repo/.github/workflows/delegate.yml",
                "first-party",
            ),
            (" # v7.0.1", "", "version comment"),
            (
                "      - run: just rust-check\n",
                "      - env:\n          BAD: ${{ secrets.VALUE }}\n        run: just rust-check\n",
                "credentials context",
            ),
            (
                "name: rust\n",
                "name: rust\nenv:\n  BAD: ${{ github.token }}\n",
                "credentials context",
            ),
            (
                "name: rust\n",
                "name: rust\nenv:\n  BAD: ${{ github['token'] }}\n",
                "credentials context",
            ),
            (
                "run: just rust-check",
                "run: echo ${{ github.event.action }}",
                "event context in run",
            ),
            (
                "run: just rust-check",
                "run: echo github.event",
                "event context in run",
            ),
            (
                "run: just rust-check",
                "run: echo ${{ matrix.name }}",
                "GitHub expression",
            ),
            (
                "run: |\n",
                "run: >\n          echo ${{ github.event.action }}\n",
                "unsupported YAML value for `run`",
            ),
            (
                "run: |\n",
                "run: |\n          echo ${{ github.event.action }}\n",
                "event context in run",
            ),
            (
                "run: just rust-check",
                "run: rustup install nightly",
                "no nightly",
            ),
            (
                "run: just rust-check",
                "run: cargo fuzz run sample",
                "no fuzzer",
            ),
        ] {
            bad(RUST, RUST_GOOD, before, after, label);
        }
    }

    #[test]
    fn hosted_routes_and_manual_rust_musl_coverage_are_pinned() {
        good(RUST, RUST_GOOD);
        for (before, after, label) in [
            ("${{ matrix.os }}", "[self-hosted, linux, x64]", "runs-on"),
            ("ubuntu-24.04", "self-hosted", "hosted matrix"),
            ("macos-15", "macos-latest", "hosted matrix"),
            (
                "            name: linux-x86_64",
                "            name: macos-arm64",
                "hosted matrix",
            ),
            (
                "      - run: just rust-check\n",
                "      - run: just rust-test\n",
                "missing required command `just rust-check`",
            ),
            (
                "      - run: just rust-check\n",
                "      - if: 'false'\n        run: just rust-check\n",
                "must run on every eligible dispatch",
            ),
            (
                "      - run: just rust-deny\n",
                "",
                "missing required command `just rust-deny`",
            ),
            (
                "      - run: just rust-vet\n",
                "",
                "missing required command `just rust-vet`",
            ),
            (
                "          headers=",
                "          unused=",
                "musl native proof",
            ),
            ("          code=$?", "          code=1", "musl DNS proof"),
            ("api.telegram.org", "localhost", "musl DNS proof"),
        ] {
            bad(RUST, RUST_GOOD, before, after, label);
        }
    }

    #[test]
    fn the_parked_runner_policy_refuses_label_and_group_routing() {
        for route in [
            "self-hosted",
            "[self-hosted, linux, x64]",
            "[Self-Hosted, macos, arm64]",
            "{group: alternate, labels: ubuntu-24.04}",
            "\n      group: alternate\n      labels: ubuntu-24.04",
        ] {
            for (file, text, selector) in [
                (RUST, RUST_GOOD, "${{ matrix.os }}"),
                (RELEASE, RELEASE_GOOD, "ubuntu-24.04"),
                (RELEASE, RELEASE_GOOD, "macos-15"),
            ] {
                bad(
                    file,
                    text,
                    &format!("runs-on: {selector}"),
                    &format!("runs-on: {route}"),
                    "runs-on",
                );
            }
        }
        bad(
            RUST,
            RUST_GOOD,
            "- os: macos-15",
            "- os: [self-hosted, macos, arm64]",
            "hosted matrix",
        );
    }

    const RELEASE_GOOD: &str = r#"name: release
on:
  workflow_dispatch:
permissions:
  contents: read
jobs:
  build-linux:
    if: github.ref_type == 'tag'
    runs-on: ubuntu-24.04
    steps:
      - run: cargo build --release --locked --target x86_64-unknown-linux-musl
      - run: |
          set -euo pipefail
          version="${GITHUB_REF_NAME#v}"
          bin=target/x86_64-unknown-linux-musl/release/ae
          want="ae $version"
          got="$($bin --version)"
          [ "$got" = "$want" ] || { echo "::error::--version printed '$got', want '$want'"; exit 1; }
          headers="$(readelf -l "$bin")"
          described="$(file -b "$bin")"
          set +e
          "$bin" _net-probe ae-release-negative-control.invalid >/dev/null 2>&1
          invalid_code=$?
          set -e
          [ "$invalid_code" -eq 1 ] || { echo "::error::.invalid probe exited $invalid_code, want 1"; exit 1; }
          "$bin" _net-probe api.telegram.org >/dev/null
          just bundle "$version" linux-x86_64-musl "$bin"
  build-macos:
    if: github.ref_type == 'tag'
    runs-on: macos-15
    steps:
      - run: |
          set -euo pipefail
          version="${GITHUB_REF_NAME#v}"
          bin=target/release/ae
          want="ae $version"
          got="$($bin --version)"
          [ "$got" = "$want" ] || { echo "::error::--version printed '$got', want '$want'"; exit 1; }
          "$bin" _net-probe localhost >/dev/null
          just bundle "$version" darwin-arm64 "$bin"
"#;

    #[test]
    fn the_release_proof_keeps_tag_admission_and_both_hosted_selectors() {
        good(RELEASE, RELEASE_GOOD);
        for (before, after, label) in [
            ("ubuntu-24.04", "[self-hosted, linux, x64]", "runs-on"),
            ("macos-15", "macos-latest", "runs-on"),
            ("    if: github.ref_type == 'tag'\n", "", "tag ref"),
            (
                "ae-release-negative-control.invalid",
                "api.telegram.org",
                "release tag and DNS proof",
            ),
            (
                "_net-probe api.telegram.org",
                "_net-probe localhost",
                "release tag and DNS proof",
            ),
            (
                "_net-probe localhost",
                "_net-probe other",
                "release tag and DNS proof",
            ),
        ] {
            bad(RELEASE, RELEASE_GOOD, before, after, label);
        }
        bad(
            RELEASE,
            RELEASE_GOOD,
            "    if: github.ref_type == 'tag'\n    runs-on: macos-15",
            "    runs-on: macos-15",
            "tag ref",
        );
    }

    #[test]
    fn the_workflow_inventory_refuses_added_file_and_link_shapes() {
        let scratch = super::super::super::cli::OwnedScratch::root("gate", "workflow-inventory");
        let github = scratch.path().join(".github");
        let dir = github.join("workflows");
        fs::create_dir_all(&dir).expect("fixture workflows");
        fs::write(dir.join(RUST), RUST_GOOD).expect("fixture hosted workflow");
        let files = inventory(&github).expect("a plain file may be read");
        assert_eq!(files.len(), 1);
        assert_eq!(check_inventory(&files), ["missing workflow release.yml"]);
        for name in ["foreign.yaml", "unreviewed.yml"] {
            fs::write(dir.join(name), RUST_GOOD).expect("fixture unreviewed workflow");
            let files = inventory(&github).expect("read added file");
            assert!(
                check_inventory(&files)
                    .iter()
                    .any(|problem| problem == &format!("{name}: unknown workflow file"))
            );
            fs::remove_file(dir.join(name)).expect("remove fixture unreviewed workflow");
        }
        fs::create_dir(dir.join("nested")).expect("fixture directory");
        assert!(
            inventory(&github)
                .expect_err("directories refused")
                .contains("regular file")
        );
        fs::remove_dir(dir.join("nested")).expect("remove fixture directory");
        std::os::unix::fs::symlink(dir.join(RUST), dir.join("linked.yml")).expect("fixture link");
        assert!(
            inventory(&github)
                .expect_err("symlinks refused")
                .contains("regular file")
        );
        fs::remove_file(dir.join("linked.yml")).expect("remove fixture symlink");
        fs::create_dir(github.join("actions")).expect("fixture local action folder");
        assert!(
            inventory(&github)
                .expect_err("local actions refused")
                .contains("outside the workflow inventory")
        );
    }
}
