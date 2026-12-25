//! The family of a conversation: the files of one project directory that lead
//! to one common id through the parents their first conversation rows name.

use super::{HEAD, LINKS, Parent};
use crate::refresh_facts::{only_str, parsed};
use crate::time::Timestamp;
use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How much of a file is read until its first conversation row is among it.
const STEPS: [u64; 3] = [64 * 1024, 512 * 1024, HEAD];
/// The most bytes that one look at a family reads, and the longest it takes.
pub(crate) const CAPS: (u64, Duration) = (512 * 1024 * 1024, Duration::from_secs(5));

/// One conversation file.
pub(crate) struct Member {
    pub(crate) id: String,
    pub(crate) login: String,
    path: PathBuf,
    /// `Unclear` in a family: the recorded conversation, of which no file is there.
    pub(crate) parent: Parent,
    /// The first and the last own turn seen, in microseconds.
    pub(crate) turns: Option<(i64, i64)>,
}

impl Member {
    fn new(id: &str, login: &str, path: PathBuf, parent: Parent) -> Self {
        let (id, login, turns) = (id.to_owned(), login.to_owned(), None);
        Self {
            id,
            login,
            path,
            parent,
            turns,
        }
    }
}

/// What one look at the logins found.
pub(crate) struct Family {
    /// By last own turn, oldest first; those without a seen turn before them.
    pub(crate) members: Vec<Member>,
    /// The files whose parent is not clear, by id and login.
    pub(crate) unread: Vec<Member>,
    /// Why files can be missing here.
    pub(crate) gaps: Vec<String>,
}

/// What a look may still read. Once `spent`, it reads nothing more.
struct Budget {
    bytes: u64,
    end: Instant,
    spent: bool,
}

impl Budget {
    fn over(&mut self) -> bool {
        self.spent |= Instant::now() >= self.end;
        self.spent
    }

    fn open(&mut self, path: &Path) -> Option<(File, u64)> {
        (!self.over()).then_some(())?;
        let file = crate::store::open_regular(path).ok()?;
        let len = file.metadata().ok()?.len();
        Some((file, len))
    }

    fn part(&mut self, file: &File, from: u64, len: u64) -> Option<Vec<u8>> {
        self.spent |= len > self.bytes;
        self.bytes = self.bytes.checked_sub(len).filter(|_| !self.over())?;
        let mut bytes = vec![0; usize::try_from(len).ok()?];
        file.read_exact_at(&mut bytes, from).ok()?;
        Some(bytes)
    }

    fn origin(&mut self, path: &Path, id: &str) -> Option<Parent> {
        let (file, len) = self.open(path)?;
        for step in STEPS {
            let parent = super::parent(id, &self.part(&file, 0, step.min(len))?);
            if parent != Parent::Unclear {
                return Some(parent);
            }
        }
        None
    }

    /// The first and the last own turn in the first and the last 8 MiB, or in
    /// the first alone where the budget ends between them.
    fn turns(&mut self, path: &Path) -> Option<(i64, i64)> {
        let (file, len) = self.open(path)?;
        let head = self.part(&file, 0, HEAD.min(len))?;
        // With the byte before it: only a line end there makes its first row whole.
        let from = len.saturating_sub(HEAD + 1);
        let tail = self.part(&file, from, len - from).unwrap_or_default();
        let cut = tail.iter().position(|byte| from > 0 && *byte == b'\n');
        let turns = rows(&head).chain(rows(&tail[cut.unwrap_or(0)..]));
        let first = turns.clone().find_map(own_turn)?;
        Some((first, turns.rev().find_map(own_turn)?))
    }
}

/// The rows of `bytes` that a line end closes.
fn rows(bytes: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> + Clone {
    let end = bytes.iter().rposition(|byte| *byte == b'\n').unwrap_or(0);
    bytes[..end].split(|byte| *byte == b'\n')
}

/// When `row` was written, if it is a turn that no parent handed down.
fn own_turn(row: &[u8]) -> Option<i64> {
    let row = parsed(row).filter(|row| row.get("forkedFrom").is_none())?;
    matches!(only_str(&row, "type")?, "user" | "assistant").then_some(())?;
    Timestamp::parse_micros(only_str(&row, "timestamp")?)
}

/// The conversations of `project` in the store `home`; none where it is absent.
/// A link on the way could lead to another project, so `None` refuses it.
fn listed(home: &Path, project: &str, budget: &mut Budget) -> Option<Vec<(String, PathBuf)>> {
    let mut dir = home.to_path_buf();
    for part in ["projects", project] {
        dir.push(part);
        match crate::store::node_meta(&dir) {
            Ok(node) if node.is_dir() => {}
            Err(why) if why.kind() == io::ErrorKind::NotFound => return Some(Vec::new()),
            _ => return None,
        }
    }
    let paths = crate::archive::read_entries(&dir).ok()?.into_iter();
    let named = |path: PathBuf| {
        let id = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
        let id = Some(id.to_owned()).filter(|id| crate::archive::is_canonical_uuid(id))?;
        let regular = crate::store::node_meta(&path).is_ok_and(|node| node.is_file());
        regular.then_some((id, path))
    };
    let within = paths.take_while(|_| !budget.over());
    Some(within.filter_map(named).collect())
}

/// `id` and the ids over it, at most [`LINKS`] parents up.
fn above<'a>(origins: &'a BTreeMap<String, Parent>, id: &'a str) -> Vec<&'a str> {
    let up = |id: &&str| match origins.get(*id) {
        Some(Parent::Of(up)) => Some(up.as_str()),
        _ => None,
    };
    let chain = std::iter::successors(Some(id), up);
    chain.take(LINKS + 1).collect()
}

/// The family of `recorded`, which the seat records in the login at `here`.
pub(crate) fn read(
    (recorded, here): (&str, Option<usize>),
    logins: &[(String, Option<PathBuf>)],
    work_dir: &Path,
    (bytes, time): (u64, Duration),
) -> Family {
    let mut budget = Budget {
        bytes,
        end: Instant::now() + time,
        spent: false,
    };
    let project = crate::carry::project_key(work_dir);
    let (mut files, mut gaps, mut missing) = (Vec::new(), Vec::new(), here);
    for (at, (login, home)) in logins.iter().enumerate() {
        let Some(home) = home else {
            gaps.push(format!("login {login} has no store that ae can name"));
            continue;
        };
        if budget.over() {
            continue;
        }
        let Some(ids) = listed(home, &project, &mut budget) else {
            gaps.push(format!("login {login} cannot be listed"));
            missing = missing.filter(|here| *here != at);
            continue;
        };
        for (id, path) in ids {
            missing = missing.filter(|here| *here != at || id != recorded);
            let parent = budget.origin(&path, &id).unwrap_or(Parent::Unclear);
            if !budget.spent {
                files.push(Member::new(&id, login, path, parent));
            }
        }
    }
    // The logins that ae cannot name come first.
    gaps.sort_by_key(|gap| gap.ends_with("cannot be listed"));
    // Two files of one id that name different parents prove neither.
    let mut origins: BTreeMap<String, Parent> = BTreeMap::new();
    for file in files.iter().filter(|file| file.parent != Parent::Unclear) {
        let known = origins
            .entry(file.id.clone())
            .or_insert_with(|| file.parent.clone());
        if *known != file.parent {
            *known = Parent::Unclear;
        }
    }
    let clear = |file: &Member| {
        file.parent != Parent::Unclear && origins.get(&file.id) == Some(&file.parent)
    };
    let (mut members, mut unread): (Vec<_>, Vec<_>) = files.into_iter().partition(clear);
    let ours = above(&origins, recorded);
    members.retain(|file| above(&origins, &file.id).iter().any(|id| ours.contains(id)));
    for file in &mut members {
        file.turns = budget.turns(&file.path);
    }
    // Only a look that ended by itself proves that a file is missing.
    if let Some(at) = missing.filter(|_| !budget.over()) {
        let login = &logins[at].0;
        members.push(Member::new(
            recorded,
            login,
            PathBuf::new(),
            Parent::Unclear,
        ));
    }
    let name = |file: &Member| (file.id.clone(), file.login.clone());
    members.sort_by_key(|file| (file.turns.map(|(_, last)| last), name(file)));
    unread.sort_by_key(name);
    if budget.spent {
        let (size, time) = (bytes / 1024 / 1024, time.as_secs());
        gaps.push(format!("the scan ended after {size} MB or {time} s"));
    }
    Family {
        members,
        unread,
        gaps,
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture writes its own scratch files"
)]
mod tests {
    use super::{Budget, CAPS, Family, HEAD, read};
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    const ID: &str = "11111111-1111-4111-8111-111111111111";
    const COPY: &str = "22222222-2222-4222-8222-222222222222";

    /// A login with the conversation [`ID`] and its [`COPY`], and what both hold.
    fn login(tag: &str) -> (PathBuf, u64) {
        let home = std::env::temp_dir().join(format!("ae-family-{tag}-{}", std::process::id()));
        let project = home
            .join("projects")
            .join(crate::carry::project_key(Path::new("/w")));
        let from = format!(r#","forkedFrom":{{"sessionId":"{ID}"}}"#);
        let mut bytes = 0;
        for (id, from) in [(ID, ""), (COPY, from.as_str())] {
            let row = format!(
                "{{\"type\":\"user\",\"sessionId\":\"{id}\"{from},\"timestamp\":\"2026-12-19T10:12:07.000Z\"}}\n"
            );
            bytes += row.len() as u64;
            assert!(std::fs::create_dir_all(&project).is_ok());
            assert!(std::fs::write(project.join(format!("{id}.jsonl")), row).is_ok());
        }
        (home, bytes)
    }

    #[test]
    fn a_cut_short_scan_proves_neither_a_missing_record_nor_a_broken_login() {
        let (home, _) = login("cut");
        // Listing below a regular file would give NotADirectory. The recorded
        // login really is empty, but only a completed visit can prove that.
        let blind = home.join("blind");
        assert!(std::fs::write(&blind, b"file").is_ok());
        let logins = [
            ("first".to_owned(), Some(home.clone())),
            ("blind".to_owned(), Some(blind)),
            ("last".to_owned(), Some(home.join("empty"))),
        ];
        let work = Path::new("/w");
        let scan = |caps| read((ID, Some(2)), &logins, work, caps);
        let full = scan(CAPS);
        assert!(full.members.iter().any(|file| file.login == "last"));
        assert_eq!(full.gaps, ["login blind cannot be listed"]);
        for (caps, reason) in [
            (
                (CAPS.0, Duration::ZERO),
                "the scan ended after 512 MB or 0 s",
            ),
            ((1, CAPS.1), "the scan ended after 0 MB or 5 s"),
        ] {
            let found = scan(caps);
            assert_eq!(found.gaps, [reason]);
            assert!(found.members.is_empty());
            assert!(found.unread.is_empty());
        }
        assert!(std::fs::remove_dir_all(home).is_ok());
    }

    fn look(home: &Path, caps: (u64, Duration)) -> (Vec<String>, usize, Vec<String>) {
        let logins = [("work".to_owned(), Some(home.to_path_buf()))];
        let Family {
            members,
            unread,
            gaps,
        } = read((ID, Some(0)), &logins, Path::new("/w"), caps);
        let ids = members.into_iter().map(|file| file.id).collect();
        (ids, unread.len(), gaps)
    }

    #[test]
    fn a_look_past_its_size_or_its_time_says_so_and_calls_no_file_missing_or_unread() {
        let (home, bytes) = login("caps");
        let both = vec![COPY.to_owned(), ID.to_owned()];
        // Each file is read once for its origin, and at both ends for its turns.
        assert_eq!(look(&home, (3 * bytes, CAPS.1)), (both, 0, Vec::new()));
        let gap = |text: &str| vec![format!("the scan ended after {text}")];
        for caps in [(0, CAPS.1), (CAPS.0, Duration::ZERO)] {
            let (size, time) = (caps.0 / 1024 / 1024, caps.1.as_secs());
            let text = format!("{size} MB or {time} s");
            assert_eq!(look(&home, caps), (Vec::new(), 0, gap(&text)));
        }
        // The last tail is one byte too long: the turn its head showed still counts.
        let logins = [("work".to_owned(), Some(home.clone()))];
        let caps = (3 * bytes - 1, CAPS.1);
        let cut = read((ID, Some(0)), &logins, Path::new("/w"), caps);
        assert_eq!((cut.members.len(), cut.unread.len()), (2, 0));
        assert!(cut.members.iter().all(|file| file.turns.is_some()));
        assert_eq!(cut.gaps, gap("0 MB or 5 s"));
        assert_eq!(CAPS, (512 * 1024 * 1024, Duration::from_secs(5)));
        assert!(std::fs::remove_dir_all(home).is_ok());
    }
    #[test]
    fn a_spent_look_opens_no_later_login_and_calls_nothing_there_missing() {
        let (home, _) = login("between");
        let blind = home.join("blind");
        assert!(std::fs::create_dir_all(&blind).is_ok());
        assert!(std::fs::write(blind.join("projects"), b"file").is_ok());
        let logins = [
            ("work".to_owned(), Some(home.clone())),
            ("blind".to_owned(), Some(blind)),
            ("bare".to_owned(), Some(home.join("bare"))),
        ];
        let look = |caps| {
            let found = read((ID, Some(2)), &logins, Path::new("/w"), caps);
            let missing = found.members.iter().any(|file| file.login == "bare");
            (missing, found.gaps)
        };
        let unlisted = "login blind cannot be listed".to_owned();
        assert_eq!(look(CAPS), (true, vec![unlisted]));
        let gap = "the scan ended after 0 MB or 5 s".to_owned();
        assert_eq!(look((0, CAPS.1)), (false, vec![gap]));
        assert!(std::fs::remove_dir_all(home).is_ok());
    }

    #[test]
    fn a_link_on_the_way_to_the_project_shows_nothing_of_where_it_leads() {
        let (home, _) = login("link");
        let key = crate::carry::project_key(Path::new("/w"));
        let gap = vec!["login work cannot be listed".to_owned()];
        for part in [Path::new("projects").join(key), "projects".into()] {
            let (real, aside) = (home.join(part), home.join("aside"));
            assert_eq!(look(&home, CAPS).0.len(), 2);
            assert!(std::fs::rename(&real, &aside).is_ok());
            assert!(symlink(&aside, &real).is_ok());
            assert_eq!(look(&home, CAPS), (Vec::new(), 0, gap.clone()));
            assert!(std::fs::remove_file(&real).is_ok());
            assert!(std::fs::rename(&aside, &real).is_ok());
        }
        assert!(std::fs::remove_dir_all(home).is_ok());
    }

    #[test]
    fn a_row_that_the_tail_cuts_in_two_is_no_turn_and_a_whole_one_there_is() {
        let (home, _) = login("tail");
        let row = br#"{"type":"user","timestamp":"2026-12-19T10:12:07.000Z"}"#;
        let half = usize::try_from(HEAD).unwrap_or(usize::MAX);
        for (before, seen) in [(b'x', false), (b'\n', true)] {
            // The last 8 MiB begin exactly at the row.
            let mut bytes = vec![b'x'; half];
            bytes.push(before);
            bytes.extend(row);
            bytes.push(b'\n');
            bytes.resize(2 * half, b' ');
            bytes.push(b'\n');
            let path = home.join("tail");
            assert!(std::fs::write(&path, bytes).is_ok());
            let mut budget = Budget {
                bytes: CAPS.0,
                end: Instant::now() + CAPS.1,
                spent: false,
            };
            assert_eq!(budget.turns(&path).is_some(), seen);
        }
        assert!(std::fs::remove_dir_all(home).is_ok());
    }
}
