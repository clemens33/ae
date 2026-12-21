//! Opening a bridge state: every state file read strictly, the provenance
//! store checked whole against its nonce manifest, and every interrupted
//! send and selection finished before the first call.

use std::collections::{BTreeMap, BTreeSet};

use super::store::{
    self, Damage, Effect, Intent, IntentState, Pinned, Record, parse_halt, parse_held,
    parse_intent, parse_nonce, parse_record, parse_scan, parse_seen, parse_sent_ids, read_with,
};
use super::{Step, Worker};

impl Worker {
    /// Read every state file strictly.
    pub(super) fn load(&mut self) -> Result<(), Damage> {
        let paths = self.paths.clone();
        self.nonce = read_with(&paths.store_file("nonce"), parse_nonce)?.ok_or(Damage)?;
        self.sent = read_with(&paths.store_file("sent-ids"), parse_sent_ids)?.ok_or(Damage)?;
        self.sent_ids = self.sent.iter().map(|row| row.id.clone()).collect();
        self.held = read_with(&paths.store_file("held"), parse_held)?.ok_or(Damage)?;
        self.load_intents()?;
        self.scan = read_with(&paths.file("scan"), parse_scan)?.unwrap_or_default();
        self.halt = read_with(&paths.file("halt"), parse_halt)?.unwrap_or_default();
        let seen = read_with(&paths.file("seen"), parse_seen)?.unwrap_or_default();
        self.seen = seen.into_iter().map(|row| (row.id, row.created)).collect();
        let ids: BTreeSet<String> = self
            .seen
            .keys()
            .chain(self.scan.inflight.iter())
            .cloned()
            .collect();
        for id in ids {
            self.load_record(&id)?;
        }
        Ok(())
    }

    /// Read every intent record the nonce file names, resolved ones too, so
    /// the provenance store loads whole or not at all: a missing record of a
    /// prepared seq is damage, never a crash before the intent was written.
    /// Open intents are kept; a closed seq must hold a closed intent. The
    /// created ids agree: one row per sent intent, at most one per
    /// dispatched one (a crash before its settlement), none for any other
    /// seq and none for a nonce the store never prepared.
    fn load_intents(&mut self) -> Result<(), Damage> {
        if !store::is_dir(&self.paths.store_file("intents")) {
            return Err(Damage);
        }
        let mut rows: BTreeMap<String, usize> = BTreeMap::new();
        for row in &self.sent {
            *rows.entry(row.nonce.clone()).or_default() += 1;
        }
        let manifest = self.nonce.clone();
        for seq in manifest.expected() {
            let intent = self.read_intent(seq)?.ok_or(Damage)?;
            let sent = rows.remove(&intent.nonce).unwrap_or(0);
            let agrees = match intent.state {
                IntentState::Sent => sent == 1,
                IntentState::Dispatched => sent <= 1,
                IntentState::Prepared | IntentState::NotSent => sent == 0,
            };
            if !agrees {
                return Err(Damage);
            }
            let open = manifest.open.binary_search(&seq).is_ok();
            let closed = matches!(intent.state, IntentState::Sent | IntentState::NotSent);
            if open {
                self.intents.insert(seq, intent);
            } else if !closed {
                return Err(Damage);
            }
        }
        // The reserved seq's intent may or may not have been written.
        if let Some(seq) = manifest.reserved
            && let Some(intent) = self.read_intent(seq)?
        {
            if intent.state != IntentState::Prepared {
                return Err(Damage);
            }
            self.intents.insert(seq, intent);
        }
        if rows.is_empty() { Ok(()) } else { Err(Damage) }
    }

    /// The intent record of `seq`, which must name its own nonce.
    fn read_intent(&self, seq: u64) -> Result<Option<Intent>, Damage> {
        let nonce = self.nonce.nonce(seq);
        match read_with(&self.paths.intent(&nonce), parse_intent)? {
            Some(intent) if intent.nonce != nonce => Err(Damage),
            read => Ok(read),
        }
    }

    /// Load the ledger record of `id` when it is there.
    pub(super) fn load_record(&mut self, id: &str) -> Result<(), Damage> {
        if self.records.contains_key(id) {
            return Ok(());
        }
        let Some(record) = read_with(&self.paths.record(id), parse_record)? else {
            return Ok(());
        };
        // The file at `id`'s name holds `id`'s record or the record of an id
        // whose name collides with it, never a record copied from elsewhere.
        if store::record_name(&record.id) != store::record_name(id) {
            return Err(Damage);
        }
        if self.records.contains_key(&record.id) {
            return Ok(());
        }
        self.index(record)
    }

    /// Index a record: one record per file name, one record per minted
    /// request id.
    pub(super) fn index(&mut self, record: Record) -> Result<(), Damage> {
        let name = store::record_name(&record.id);
        if self.names.get(&name).is_some_and(|held| *held != record.id) {
            return Err(Damage);
        }
        if let Pinned::Chat { minted, .. } = &record.pinned {
            let claimed = self.records.values().any(|other| {
                other.id != record.id
                    && matches!(&other.pinned, Pinned::Chat { minted: theirs, .. } if theirs == minted)
            });
            if claimed {
                return Err(Damage);
            }
            self.minted.insert(minted.clone());
        }
        self.names.insert(name, record.id.clone());
        self.records.insert(record.id.clone(), record);
        Ok(())
    }

    /// Finish every interrupted send and selection.
    pub(super) fn recover(&mut self) -> Step {
        // A record an interrupted page pinned is a disposed root: it joins
        // the seen set with its pinned created instant before any later page
        // replaces the inflight list, so the record stays indexed until its
        // ordinary eviction.
        let pinned: Vec<(String, i64)> = self
            .scan
            .inflight
            .iter()
            .filter(|id| !self.seen.contains_key(*id))
            .filter_map(|id| {
                self.records
                    .get(id)
                    .map(|record| (id.clone(), record.created))
            })
            .collect();
        if !pinned.is_empty() {
            self.seen.extend(pinned);
            self.save_seen()?;
        }
        if let Some(seq) = self.nonce.reserved {
            if self.intents.contains_key(&seq) {
                self.nonce.prepared();
            } else {
                self.nonce.abandoned();
            }
            self.save_nonce()?;
        }
        for seq in self.nonce.open.clone() {
            let nonce = self.nonce.nonce(seq);
            match self.intents.get(&seq).map(|intent| intent.state) {
                None | Some(IntentState::Sent | IntentState::NotSent) => self.close_seq(seq)?,
                Some(IntentState::Prepared) => self.close_intent(seq, IntentState::NotSent)?,
                Some(IntentState::Dispatched) => {
                    if self.sent.iter().any(|row| row.nonce == nonce) {
                        self.settle(seq)?;
                    }
                }
            }
        }
        let selections: Vec<String> = self
            .records
            .values()
            .filter(|record| record.effect == Effect::SelectionPending)
            .map(|record| record.id.clone())
            .collect();
        for id in selections {
            self.apply_selection(&id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the driver tests own a private scratch state and plant each damaged file"
)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::super::store::{
        Effect, Intent, IntentState, NonceState, Owner, Pinned, Post, Record, ScanState, SentRow,
        parse_intent, parse_nonce, parse_seen, record_name, render_intent, render_nonce,
        render_record, render_scan, render_sent_ids,
    };
    use super::super::{OpenError, Worker};
    use crate::teams::{Client, load_settings};

    const ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000042";
    const HASH: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    const STARTED: i64 = 1_800_000_000;

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    /// A private bridge state with one configured target.
    struct Scratch {
        root: PathBuf,
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn private(path: &Path, text: &str) {
        fs::write(path, text).expect("write");
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod");
    }

    impl Scratch {
        fn new(tag: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir()
                .join(format!("ae-teamst3-load-{}-{n}-{tag}", std::process::id()));
            let home = root.join("home");
            fs::create_dir_all(&home).expect("home");
            fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod home");
            private(
                &home.join("gateway.key"),
                "FAKE_LOAD_KEY_0123456789abcdef0123456789abcdef0123456789abcdef01\n",
            );
            private(
                &home.join("teams-target.env"),
                "TEAMS_TEAM_ID=team-load-001\nTEAMS_CHANNEL_ID=19:load-001@thread.example\n",
            );
            let config = [
                "[teams]",
                "enabled = true",
                "endpoint = https://gateway.example.invalid/mcp",
                "key_file = ~/gateway.key",
                "target_file = ~/teams-target.env",
                &format!("account_id = {ACCOUNT}"),
                "call_tool = example__call_tool",
                "tool_arg = tool",
                "args_arg = args",
                "query_arg = query_note",
                "context_arg = call_note",
                "profile_tool = example__profile__me",
                "send_tool = example__channel__post",
                &format!("allowed_user_ids = {ACCOUNT}"),
                "list_tool = example__channel__list",
                "self_marker = [example-load-marker]",
                "poll_secs = 60",
                "scope = orchestrator",
            ]
            .join("\n");
            fs::write(root.join("config"), format!("{config}\n")).expect("config");
            Self { root }
        }

        fn client(&self) -> Client {
            let settings = load_settings(&self.root.join("config"), &self.root.join("home"))
                .expect("valid settings")
                .expect("teams configured");
            Client::new(settings)
        }

        fn open(&self) -> Result<Worker, OpenError> {
            Worker::open(self.client(), &self.root.join("teams"), STARTED)
        }

        fn store(&self) -> PathBuf {
            let digest = self.client().settings().binding_digest();
            self.root.join("teams").join("targets").join(digest)
        }

        fn epoch(&self) -> String {
            self.manifest().epoch
        }

        fn manifest(&self) -> NonceState {
            let text = fs::read_to_string(self.store().join("nonce")).expect("nonce");
            parse_nonce(&text).expect("nonce parses")
        }

        fn intent(&self, nonce: &str) -> Intent {
            let text =
                fs::read_to_string(self.store().join("intents").join(nonce)).expect("intent");
            parse_intent(&text).expect("intent parses")
        }
    }

    /// One provenance store, planted whole.
    struct Plant {
        seq: u64,
        reserved: Option<u64>,
        open: Vec<u64>,
        gaps: Vec<u64>,
        intents: Vec<(u64, IntentState)>,
        sent: Vec<(u64, &'static str)>,
    }

    fn nonce(epoch: &str, seq: u64) -> String {
        NonceState {
            epoch: epoch.to_owned(),
            seq,
            reserved: None,
            open: Vec::new(),
            gaps: Vec::new(),
        }
        .nonce(seq)
    }

    fn plant(s: &Scratch, epoch: &str, plant: &Plant) {
        let store = s.store();
        let intents = store.join("intents");
        if intents.is_dir() {
            fs::remove_dir_all(&intents).expect("clear intents");
        } else {
            let _ = fs::remove_file(&intents);
        }
        fs::create_dir(&intents).expect("intents");
        let state = NonceState {
            epoch: epoch.to_owned(),
            seq: plant.seq,
            reserved: plant.reserved,
            open: plant.open.clone(),
            gaps: plant.gaps.clone(),
        };
        private(&store.join("nonce"), &render_nonce(&state));
        for (seq, state) in &plant.intents {
            let intent = Intent {
                nonce: nonce(epoch, *seq),
                hash: HASH.to_owned(),
                state: *state,
                owner: Owner::Ledger(format!("root-{seq}")),
                at: STARTED,
            };
            private(&intents.join(&intent.nonce), &render_intent(&intent));
        }
        let rows: Vec<SentRow> = plant
            .sent
            .iter()
            .map(|(seq, id)| SentRow {
                id: (*id).to_owned(),
                nonce: nonce(epoch, *seq),
            })
            .collect();
        private(&store.join("sent-ids"), &render_sent_ids(&rows));
    }

    /// Seq 1 sent, seq 2 dispatched and open, seq 3 a gap.
    fn whole() -> Plant {
        Plant {
            seq: 3,
            reserved: None,
            open: vec![2],
            gaps: vec![3],
            intents: vec![(1, IntentState::Sent), (2, IntentState::Dispatched)],
            sent: vec![(1, "sent-1")],
        }
    }

    #[test]
    fn a_whole_store_opens_and_holds_its_dispatched_intent() {
        let s = Scratch::new("whole");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        plant(&s, &epoch, &whole());
        let worker = s.open().expect("a whole store opens");
        assert_eq!(worker.status().unresolved, vec![nonce(&epoch, 2)]);
    }

    #[test]
    fn one_damaged_provenance_file_refuses_the_open() {
        let s = Scratch::new("damage");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        let with = |change: &dyn Fn(&mut Plant)| {
            let mut plant = whole();
            change(&mut plant);
            plant
        };
        let cases = [
            (
                "closed intent missing",
                with(&|p: &mut Plant| p.intents.retain(|(seq, _)| *seq != 1)),
            ),
            (
                "open intent missing",
                with(&|p: &mut Plant| p.intents.retain(|(seq, _)| *seq != 2)),
            ),
            ("sent row missing", with(&|p: &mut Plant| p.sent.clear())),
            (
                "two rows for one sent intent",
                with(&|p: &mut Plant| p.sent.push((1, "sent-1b"))),
            ),
            (
                "two rows for one dispatched intent",
                with(&|p: &mut Plant| {
                    p.sent.push((2, "sent-2"));
                    p.sent.push((2, "sent-2b"));
                }),
            ),
            (
                "row for a gap",
                with(&|p: &mut Plant| p.sent.push((3, "sent-3"))),
            ),
            (
                "row for a seq never burned",
                with(&|p: &mut Plant| p.sent.push((4, "sent-4"))),
            ),
            (
                "closed seq holds a dispatched intent",
                with(&|p: &mut Plant| {
                    p.intents = vec![(1, IntentState::Dispatched), (2, IntentState::Dispatched)];
                    p.sent.clear();
                }),
            ),
            (
                "not-sent intent with a row",
                with(&|p: &mut Plant| {
                    p.intents[0] = (1, IntentState::NotSent);
                }),
            ),
            (
                "prepared intent with a row",
                with(&|p: &mut Plant| {
                    p.intents[1] = (2, IntentState::Prepared);
                    p.sent.push((2, "sent-2"));
                }),
            ),
            (
                "reserved intent past prepared",
                with(&|p: &mut Plant| {
                    p.seq = 4;
                    p.reserved = Some(4);
                    p.intents.push((4, IntentState::Dispatched));
                }),
            ),
            (
                "counter at its end, no intents",
                Plant {
                    seq: u64::try_from(i64::MAX).expect("fits"),
                    reserved: None,
                    open: Vec::new(),
                    gaps: Vec::new(),
                    intents: Vec::new(),
                    sent: Vec::new(),
                },
            ),
        ];
        for (label, case) in &cases {
            plant(&s, &epoch, case);
            assert_eq!(s.open().err(), Some(OpenError::Damaged), "{label}");
        }
        plant(&s, &epoch, &whole());
        let intents = s.store().join("intents");
        fs::remove_dir_all(&intents).expect("drop intents");
        fs::write(&intents, "").expect("intents as a file");
        assert_eq!(
            s.open().err(),
            Some(OpenError::Damaged),
            "intents is a file"
        );
    }

    #[test]
    fn linked_state_directories_refuse_the_open() {
        let s = Scratch::new("links");
        drop(s.open().expect("fresh store"));
        let state = s.root.join("teams");
        let elsewhere = s.root.join("elsewhere");
        fs::create_dir(&elsewhere).expect("elsewhere");

        std::os::unix::fs::symlink(&elsewhere, state.join("ingress")).expect("link ingress");
        assert_eq!(s.open().err(), Some(OpenError::Damaged), "linked ingress");
        fs::remove_file(state.join("ingress")).expect("unlink ingress");

        let moved = s.root.join("moved-targets");
        fs::rename(state.join("targets"), &moved).expect("move targets");
        std::os::unix::fs::symlink(&moved, state.join("targets")).expect("link targets");
        assert_eq!(s.open().err(), Some(OpenError::Damaged), "linked targets");
        fs::remove_file(state.join("targets")).expect("unlink targets");
        fs::rename(&moved, state.join("targets")).expect("restore targets");

        let intents = s.store().join("intents");
        let moved = s.root.join("moved-intents");
        fs::rename(&intents, &moved).expect("move intents");
        std::os::unix::fs::symlink(&moved, &intents).expect("link intents");
        assert_eq!(s.open().err(), Some(OpenError::Damaged), "linked intents");
        fs::remove_file(&intents).expect("unlink intents");
        fs::rename(&moved, &intents).expect("restore intents");

        s.open().expect("the real directories open again");
    }

    #[test]
    fn a_record_an_interrupted_page_pinned_stays_indexed() {
        let s = Scratch::new("inflight");
        drop(s.open().expect("fresh store"));
        let state = s.root.join("teams");
        let answer = Record {
            id: "root-owed".to_owned(),
            created: STARTED * 1_000_000,
            body: "/list".to_owned(),
            pinned: Pinned::Reply,
            effect: Effect::Answered,
            post: Post::Owed {
                text: "sessions".to_owned(),
                nonces: Vec::new(),
                invalid: 0,
            },
        };
        fs::create_dir(state.join("ingress")).expect("ingress");
        let path = state.join("ingress").join(record_name(&answer.id));
        private(&path, &render_record(&answer));
        // A crash after the record and before the seen set: only the
        // inflight list names the record.
        let scan = ScanState {
            inflight: vec![answer.id.clone(), "root-undisposed".to_owned()],
            ..ScanState::default()
        };
        private(&state.join("scan"), &render_scan(&scan));
        let worker = s.open().expect("revive");
        assert!(worker.records.contains_key("root-owed"));
        drop(worker);
        let seen = parse_seen(&fs::read_to_string(state.join("seen")).expect("seen"))
            .expect("seen parses");
        let ids: Vec<(&str, i64)> = seen
            .iter()
            .map(|row| (row.id.as_str(), row.created))
            .collect();
        assert_eq!(
            ids,
            vec![("root-owed", STARTED * 1_000_000)],
            "only the pinned root"
        );

        // A later page replaced the inflight list: the record stays indexed.
        private(&state.join("scan"), &render_scan(&ScanState::default()));
        let worker = s.open().expect("second revive");
        assert!(worker.records.contains_key("root-owed"));
    }

    #[test]
    fn a_crash_left_state_opens_and_finishes() {
        let s = Scratch::new("crash");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();

        // A created id written before its settlement settles at open.
        let mut settled = whole();
        settled.sent.push((2, "sent-2"));
        plant(&s, &epoch, &settled);
        let worker = s.open().expect("an unsettled created id opens");
        assert!(worker.status().unresolved.is_empty());
        drop(worker);
        assert_eq!(s.intent(&nonce(&epoch, 2)).state, IntentState::Sent);
        assert!(s.manifest().open.is_empty());

        // A reserved seq without an intent becomes a gap.
        let mut reserved = whole();
        reserved.seq = 4;
        reserved.reserved = Some(4);
        plant(&s, &epoch, &reserved);
        drop(s.open().expect("a bare reservation opens"));
        let manifest = s.manifest();
        assert_eq!((manifest.reserved, manifest.gaps), (None, vec![3, 4]));

        // A reserved seq whose intent was prepared closes not-sent.
        reserved.intents.push((4, IntentState::Prepared));
        plant(&s, &epoch, &reserved);
        let worker = s.open().expect("a prepared reservation opens");
        assert_eq!(worker.status().unresolved, vec![nonce(&epoch, 2)]);
        drop(worker);
        let manifest = s.manifest();
        assert_eq!((manifest.reserved, manifest.open), (None, vec![2]));
        assert_eq!(s.intent(&nonce(&epoch, 4)).state, IntentState::NotSent);
    }
}
