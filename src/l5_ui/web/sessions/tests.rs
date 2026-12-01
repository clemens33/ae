#![allow(
    clippy::disallowed_methods,
    reason = "tests read back what the store wrote; the boundary is on product code — see clippy.toml"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{CAP, Commit, FILE, HEADER, RECORD, Record, Store, decode, encode, records, restore};
use crate::store::private::{PrivateDir, fault};
use crate::web::auth::{self, Auth, Session};
use crate::web::clock::{Clock, ManualClock};

/// The wall second every test starts at.
const WALL: u64 = 1_795_000_000;
/// HMAC-SHA256 under `ae-web session 1` of 64 hex digits of 32 bytes `00` and
/// 32 bytes `01`, computed outside ae.
const VERIFIER_00: &str = "d43523a120e916effe52750eccd1e73188d0169335c4dc54b7c47e85cf2f0849";
const VERIFIER_01: &str = "1a519e854a0ba09542c06b96470b08643896a330fdfb6ba706af4961feb9c726";

fn record(byte: u8, used: u64) -> Record {
    Record {
        verifier: vec![byte; 32],
        used,
    }
}

fn session(byte: u8, idle: Duration) -> Session {
    Session {
        tag: vec![byte; 32],
        idle,
    }
}

/// The file of one line per `lines`, header first.
fn file(lines: &[&str]) -> Vec<u8> {
    let mut out = b"ae-web-sessions 1\n".to_vec();
    for line in lines {
        out.extend_from_slice(line.as_bytes());
    }
    out
}

fn why(bytes: &[u8]) -> &'static str {
    decode(bytes).expect_err("refused").0
}

#[test]
fn a_file_is_its_header_and_fixed_records_in_order_and_at_most_626_bytes() {
    assert_eq!((HEADER.len(), RECORD, CAP), (18, 76, 626));
    let kept = [record(0xab, 7), record(0x01, 1_795_000_000)];
    let bytes = encode(&kept);
    let expected = file(&[
        &format!("{} 0000000007\n", "ab".repeat(32)),
        &format!("{} 1795000000\n", "01".repeat(32)),
    ]);
    assert_eq!(bytes, expected);
    assert_eq!(decode(&bytes), Ok(kept.to_vec()));
    assert_eq!(decode(&file(&[])), Ok(Vec::new()));
    let eight: Vec<Record> = (0..8).map(|byte| record(byte, WALL)).collect();
    assert_eq!(encode(&eight).len(), CAP);
    assert_eq!(decode(&encode(&eight)), Ok(eight));
}

#[test]
fn one_byte_out_of_shape_refuses_the_whole_file_with_its_own_word() {
    let verifier = "ab".repeat(32);
    let good = format!("{verifier} 0000000007\n");
    assert!(decode(&file(&[&good])).is_ok(), "control");
    let nine: Vec<Record> = (0..9).map(|byte| record(byte, WALL)).collect();
    assert_eq!(why(&encode(&nine)), "is over 626 bytes");
    assert_eq!(why(b""), "has no header");
    assert_eq!(why(b"ae-web-sessions 1"), "has no header");
    assert_eq!(why(b"ae-web-sessions 2\n"), "has no header");
    assert_eq!(why(good.as_bytes()), "has no header");
    assert_eq!(why(&file(&[good.trim_end()])), "its last line is not whole");
    assert_eq!(why(&file(&[&good, &good])), "has a repeated record");
    for bad in [
        "\n".to_owned(),
        format!("{} 0000000007\n", "AB".repeat(32)),
        format!("{} 0000000007\n", "ab".repeat(31)),
        format!("{}g 0000000007\n", &verifier[..63]),
        format!("{verifier} 000000007\n"),
        format!("{verifier} 00000000007\n"),
        format!("{verifier} 000000000x\n"),
        format!("{verifier} +000000007\n"),
        format!("{verifier}  000000007\n"),
        format!("{verifier}\t0000000007\n"),
        format!("{verifier} 0000000007\r\n"),
        format!("{verifier}0000000007\n"),
        format!("{good}\n"),
    ] {
        assert_eq!(why(&file(&[&bad])), "has a record out of shape", "{bad:?}");
    }
    let mut foreign = file(&[&good]);
    foreign[18] = 0xff;
    assert_eq!(why(&foreign), "has a record out of shape");
}

#[test]
fn a_stamp_is_the_last_use_rounded_down() {
    let stamped = |idle| {
        records(&[session(1, idle)], WALL)
            .first()
            .map(|record| record.used)
    };
    assert_eq!(stamped(Duration::ZERO), Some(WALL));
    assert_eq!(stamped(Duration::from_secs(5)), Some(WALL - 5));
    assert_eq!(stamped(Duration::from_millis(5_001)), Some(WALL - 6));
    assert_eq!(
        records(&[session(1, Duration::from_secs(9))], 4),
        [record(1, 0)],
        "a wall before the use stamps zero"
    );
}

#[test]
fn a_reloaded_age_is_rounded_up_and_twelve_hours_or_the_future_drops_it() {
    let aged = |used| restore(vec![record(1, used)], WALL);
    assert_eq!(aged(WALL), [session(1, Duration::from_secs(1))]);
    assert_eq!(
        aged(WALL - 43_198),
        [session(1, Duration::from_secs(43_199))]
    );
    assert_eq!(aged(WALL - 43_199), []);
    assert_eq!(aged(WALL - 43_200), []);
    assert_eq!(aged(WALL + 1), [], "a future stamp");
    assert_eq!(aged(0), []);
    assert_eq!(
        restore(
            vec![record(2, WALL), record(3, 0), record(1, WALL - 9)],
            WALL
        ),
        [
            session(2, Duration::from_secs(1)),
            session(1, Duration::from_secs(10))
        ],
        "the file order is kept"
    );
}

/// A code minted at `clock` and redeemed there for the secret of `byte`s.
fn redeem(auth: &mut Auth, clock: &ManualClock, byte: u8) -> String {
    let code = auth.mint_code([byte; 16], clock.now());
    auth.redeem(&code, [byte; 32], clock.now())
        .unwrap_or_else(|why| panic!("session {byte}: {why:?}"))
}

fn tags(auth: &mut Auth, clock: &ManualClock) -> Vec<String> {
    auth.sessions(clock.now())
        .iter()
        .map(|session| auth::hex(&session.tag))
        .collect()
}

#[test]
fn a_verifier_is_the_same_in_every_listener_and_is_not_the_secret() {
    let clock = ManualClock::new(1_795_000_000);
    for key in [[7; 32], [8; 32]] {
        let mut auth = Auth::new(key);
        let secret = redeem(&mut auth, &clock, 0);
        assert_eq!(secret, "00".repeat(32));
        redeem(&mut auth, &clock, 1);
        assert_eq!(tags(&mut auth, &clock), [VERIFIER_00, VERIFIER_01]);
    }
}

#[test]
fn a_restored_session_takes_its_secret_and_lapses_at_its_own_last_use() {
    let clock = ManualClock::new(1_795_000_000);
    let mut first = Auth::new([7; 32]);
    let secret = redeem(&mut first, &clock, 1);
    let other = redeem(&mut first, &clock, 2);
    let kept: Vec<Session> = first
        .sessions(clock.now())
        .into_iter()
        .take(1)
        .map(|session| Session {
            idle: Duration::from_secs(43_190),
            ..session
        })
        .collect();
    let mut next = Auth::new([9; 32]);
    next.restore(kept.clone(), clock.now());
    assert!(!next.check(&other, clock.now()), "only what was recorded");
    clock.advance(Duration::from_secs(9));
    assert!(next.check(&secret, clock.now()), "control: within 12 h");
    let mut late = Auth::new([9; 32]);
    late.restore(kept, clock.now());
    clock.advance(Duration::from_secs(10));
    assert!(!late.check(&secret, clock.now()), "12 h after its last use");
}

#[test]
fn no_more_than_eight_and_nothing_lapsed_is_restored() {
    let clock = ManualClock::new(1_795_000_000);
    let mut auth = Auth::new([7; 32]);
    auth.restore(vec![session(9, auth::IDLE)], clock.now());
    assert_eq!(auth.sessions(clock.now()), []);
    auth.restore(
        (0..9).map(|byte| session(byte, Duration::ZERO)).collect(),
        clock.now(),
    );
    assert_eq!(auth.sessions(clock.now()).len(), auth::SESSIONS_MAX);
}

#[test]
fn a_use_moves_a_session_to_the_end_even_within_one_instant() {
    let clock = ManualClock::new(1_795_000_000);
    let mut auth = Auth::new([7; 32]);
    let secrets: Vec<String> = (0..8).map(|byte| redeem(&mut auth, &clock, byte)).collect();
    assert!(auth.check(&secrets[0], clock.now()));
    redeem(&mut auth, &clock, 8);
    assert!(auth.check(&secrets[0], clock.now()), "used last");
    assert!(!auth.check(&secrets[1], clock.now()), "used first");
    for secret in &secrets[2..] {
        assert!(auth.check(secret, clock.now()));
    }
}

#[test]
fn a_session_that_is_not_committed_changes_nothing_and_the_code_stays_good() {
    let clock = ManualClock::new(1_795_000_000);
    let mut auth = Auth::new([7; 32]);
    let secrets: Vec<String> = (0..8).map(|byte| redeem(&mut auth, &clock, byte)).collect();
    let before = auth.sessions(clock.now());
    let code = auth.mint_code([9; 16], clock.now());
    let mut offered = Vec::new();
    let refused = auth.redeem_recorded(&code, [9; 32], clock.now(), |sessions| {
        offered = sessions.to_vec();
        false
    });
    assert_eq!(refused, Err(auth::Refused::Unrecorded));
    assert_eq!(auth.sessions(clock.now()), before);
    assert_eq!(offered.len(), 8, "the candidate is at the cap");
    assert_eq!(offered[..7], before[1..], "without the least recently used");
    assert_eq!(
        auth.redeem_recorded("ff", [9; 32], clock.now(), |_| panic!("not committed")),
        Err(auth::Refused::Malformed)
    );
    assert_eq!(
        auth.redeem_recorded(&"f".repeat(32), [9; 32], clock.now(), |_| panic!(
            "not committed"
        )),
        Err(auth::Refused::Unknown)
    );
    let secret = auth
        .redeem_recorded(&code, [9; 32], clock.now(), |_| true)
        .unwrap_or_else(|why| panic!("the code stayed good: {why:?}"));
    assert!(auth.check(&secret, clock.now()));
    assert!(!auth.check(&secrets[0], clock.now()));
    assert_eq!(
        auth.redeem_recorded(&code, [9; 32], clock.now(), |_| true),
        Err(auth::Refused::Unknown),
        "and is spent now"
    );
}

/// A store in a scratch state root, and the lines it told; the root is removed
/// when it drops.
struct Rig {
    root: PathBuf,
    store: Store,
    told: Arc<Mutex<Vec<String>>>,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ae-sessions-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("web")).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        let dir = PrivateDir::open(&root, "web").unwrap_or_else(|why| panic!("{why}"));
        let told = Arc::new(Mutex::new(Vec::new()));
        let lines = Arc::clone(&told);
        let say = move |line: &str| lines.lock().unwrap().push(line.to_owned());
        Self {
            store: Store::new(dir, Arc::new(say)),
            root,
            told,
        }
    }

    fn path(&self) -> PathBuf {
        self.root.join("web").join(FILE)
    }

    fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().clone()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_store_reads_back_what_it_committed_and_a_bad_file_is_refused_by_path() {
    let rig = Rig::new("read");
    assert_eq!(rig.store.load(), Ok(Vec::new()), "absent");
    let kept = [
        session(1, Duration::from_secs(3)),
        session(2, Duration::ZERO),
    ];
    assert_eq!(rig.store.commit(&kept, WALL), Ok(Commit::Kept));
    assert_eq!(
        rig.store.load(),
        Ok(vec![record(1, WALL - 3), record(2, WALL)])
    );
    fs::write(rig.path(), b"ae-web-sessions 1\nx\n").unwrap();
    let refused = rig.store.load().unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!("{} has a record out of shape", rig.path().display())
    );
    assert_eq!(rig.store.forget(), Ok(()));
    assert_eq!(rig.store.load(), Ok(Vec::new()), "forgotten");
    assert_eq!(rig.told(), Vec::<String>::new());
}

#[test]
fn a_failed_commit_lives_in_memory_only_after_the_old_file_is_proven_gone() {
    let rig = Rig::new("memory");
    for (old, point) in [
        (1, fault::Point::BeforeRename),
        (2, fault::Point::AfterRename),
    ] {
        let before = [session(old, Duration::ZERO)];
        assert_eq!(rig.store.commit(&before, WALL), Ok(Commit::Kept));
        assert_eq!(rig.store.load(), Ok(vec![record(old, WALL)]), "{point:?}");
        fault::arm(point);
        let next = [session(9, Duration::ZERO)];
        assert_eq!(rig.store.commit(&next, WALL), Ok(Commit::MemoryOnly));
        assert!(!rig.path().exists(), "{point:?}");
    }
    let told = rig.told();
    assert_eq!(told.len(), 1, "one line per process: {told:?}");
    assert_eq!(
        told[0],
        format!(
            "ae web: sign-ins are not kept: rename: {}: a test made this step fail",
            rig.path().display()
        )
    );
}

#[test]
fn a_failed_commit_whose_old_file_is_not_proven_gone_is_refused_each_time() {
    let rig = Rig::new("refused");
    let old = [session(1, Duration::ZERO)];
    assert_eq!(rig.store.commit(&old, WALL), Ok(Commit::Kept));
    let bytes = fs::read(rig.path()).unwrap();
    for _ in 0..2 {
        fault::arm(fault::Point::BeforeRename);
        fault::arm(fault::Point::Remove);
        let failed = rig
            .store
            .commit(&[session(2, Duration::ZERO)], WALL)
            .unwrap_err();
        assert_eq!(failed.operation, "rename");
        assert_eq!(fs::read(rig.path()).unwrap(), bytes);
    }
    let line = format!(
        "ae web: sign-in refused: rename: {}: a test made this step fail",
        rig.path().display()
    );
    assert_eq!(rig.told(), [line.clone(), line]);
}

#[test]
fn a_removal_that_is_not_proven_to_last_refuses_the_commit_and_the_forgetting() {
    let rig = Rig::new("unsynced");
    let old = [session(1, Duration::ZERO)];
    assert_eq!(rig.store.commit(&old, WALL), Ok(Commit::Kept));
    fault::arm(fault::Point::BeforeRename);
    fault::arm(fault::Point::AfterRemove);
    let failed = rig
        .store
        .commit(&[session(2, Duration::ZERO)], WALL)
        .unwrap_err();
    assert_eq!(failed.operation, "rename");
    assert!(!rig.path().exists(), "the unlink took effect");
    assert_eq!(rig.told().len(), 1);
    assert!(rig.told()[0].starts_with("ae web: sign-in refused: rename: "));
    fault::arm(fault::Point::AfterRemove);
    let forgotten = rig.store.forget().unwrap_err();
    assert_eq!(forgotten.operation, "sync the directory");
    assert_eq!(rig.store.forget(), Ok(()), "control");
}

#[test]
fn a_failed_checkpoint_keeps_the_file_and_is_told_once() {
    let rig = Rig::new("checkpoint");
    let kept = [session(1, Duration::ZERO)];
    assert_eq!(rig.store.checkpoint(&kept, WALL), Ok(()));
    for _ in 0..2 {
        fault::arm(fault::Point::BeforeRename);
        assert!(rig.store.checkpoint(&kept, WALL + 300).is_err());
    }
    assert_eq!(rig.store.load(), Ok(vec![record(1, WALL)]));
    assert_eq!(rig.told().len(), 1);
    assert_eq!(rig.store.checkpoint(&kept, WALL + 300), Ok(()), "control");
    assert_eq!(rig.store.load(), Ok(vec![record(1, WALL + 300)]));
}
