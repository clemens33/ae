//! Opening a bridge state: every state file read strictly, the provenance
//! store checked whole against its nonce manifest, and every interrupted
//! send and selection finished before the first call.

use std::collections::BTreeSet;

use super::store::{
    self, Damage, Effect, IntentState, Pinned, Record, parse_halt, parse_held, parse_nonce,
    parse_record, parse_scan, parse_seen, parse_sent_ids, read_with,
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
        let open = store::coherent_intents(&self.paths, &self.nonce, &self.sent)?;
        self.intents.extend(open);
        Ok(())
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

    use super::super::super::outbound::{RowOccurrence, RowSettlement};
    use super::super::cycle::Ctx;
    use super::super::outbound_history;
    use super::super::store::{
        Clean, Effect, Episode, Intent, IntentState, NonceState, Owner, OwnerPlace, Paths, Pinned,
        Post, Record, ScanState, SentRow, Verdict, mint_id, parse_halt, parse_intent, parse_nonce,
        parse_record, parse_scan, parse_seen, record_name, render_intent, render_nonce,
        render_record, render_scan, render_sent_ids, unresolved_view,
    };
    use super::super::{Cycle, Effects, OpenError, Unreadable, Worker, read_unresolved};
    use crate::teams::{Client, load_settings};
    use crate::telegram::inbound::{Origin, Submit, Submitted};
    use crate::telegram::routing::{RunningSession, Seat, Target, World};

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
                clean: None,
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
    fn an_intent_file_holds_the_intent_of_its_own_nonce() {
        let s = Scratch::new("foreign");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        let settled = Plant {
            intents: vec![(1, IntentState::NotSent), (2, IntentState::Dispatched)],
            sent: Vec::new(),
            ..whole()
        };
        plant(&s, &epoch, &settled);
        drop(s.open().expect("the settled store opens"));
        plant(&s, &epoch, &settled);
        let foreign = Intent {
            nonce: nonce(&epoch, 3),
            hash: HASH.to_owned(),
            state: IntentState::NotSent,
            owner: Owner::Ledger("root-1".to_owned()),
            at: STARTED,
            clean: None,
        };
        private(
            &s.store().join("intents").join(nonce(&epoch, 1)),
            &render_intent(&foreign),
        );
        assert_eq!(
            s.open().err(),
            Some(OpenError::Damaged),
            "an intent named for another nonce"
        );
    }

    fn chat(id: &str, minted: &str) -> Record {
        Record {
            id: id.to_owned(),
            created: STARTED * 1_000_000,
            body: "hello".to_owned(),
            pinned: Pinned::Chat {
                session: "work".to_owned(),
                dir: "/tmp/work".to_owned(),
                session_id: "sid-1".to_owned(),
                pair: Vec::new(),
                seat: None,
                minted: minted.to_owned(),
                mint: 0,
                text: "hello".to_owned(),
            },
            effect: Effect::Sent,
            post: Post::None,
        }
    }

    fn owed(id: &str, second: i64, pinned: Pinned, effect: Effect, nonces: &[&str]) -> Record {
        Record {
            id: id.to_owned(),
            created: (STARTED + second) * 1_000_000,
            body: "/list".to_owned(),
            pinned,
            effect,
            post: Post::Owed {
                text: "answer".to_owned(),
                nonces: nonces.iter().map(|nonce| (*nonce).to_owned()).collect(),
                invalid: 0,
            },
        }
    }

    #[test]
    fn an_owed_post_waits_for_its_selection_and_its_unresolved_intent() {
        let s = Scratch::new("owed");
        let mut worker = s.open().expect("fresh store");
        let epoch = s.epoch();
        let bound = nonce(&epoch, 7);
        for record in [
            owed("root-answer", 1, Pinned::Reply, Effect::Answered, &[]),
            owed(
                "root-select",
                2,
                Pinned::Select(None),
                Effect::SelectionPending,
                &[],
            ),
            owed("root-bound", 3, Pinned::Reply, Effect::Answered, &[&bound]),
        ] {
            worker.records.insert(record.id.clone(), record);
        }
        let intent = Intent {
            nonce: bound,
            hash: HASH.to_owned(),
            state: IntentState::Dispatched,
            owner: Owner::Ledger("root-bound".to_owned()),
            at: STARTED,
            clean: None,
        };
        worker.intents.insert(7, intent);
        let ledger = |ids: &[&str]| -> Vec<Owner> {
            ids.iter()
                .map(|id| Owner::Ledger((*id).to_owned()))
                .collect()
        };
        // An inbound bridge never re-sends past an unresolved intent, and a
        // selection's answer waits until the selection is written.
        assert_eq!(worker.owed_owners(STARTED + 7200), ledger(&["root-answer"]));
        // An outbound-only bridge re-sends after one hour.
        worker.inbound = false;
        assert_eq!(worker.owed_owners(STARTED + 3599), ledger(&["root-answer"]));
        assert_eq!(
            worker.owed_owners(STARTED + 3600),
            ledger(&["root-answer", "root-bound"])
        );
        // The written selection's answer is owed like any other.
        if let Some(record) = worker.records.get_mut("root-select") {
            record.effect = Effect::Answered;
        }
        assert_eq!(
            worker.owed_owners(STARTED + 3600),
            ledger(&["root-answer", "root-select", "root-bound"])
        );
    }

    /// A world with no running session and effects no test here reaches.
    struct Idle;

    impl World for Idle {
        fn running(&self) -> Vec<RunningSession> {
            Vec::new()
        }

        fn seat(&self) -> Seat {
            Seat::Vacant
        }
    }

    impl Submit for Idle {
        fn submit(&self, _: &Target, _: &str, _: &Origin) -> Submitted {
            panic!("no page of these tests submits")
        }
    }

    impl Effects for Idle {
        fn replayed(&self, _: &Path, _: &str, _: &str) -> Result<bool, Unreadable> {
            panic!("no page of these tests reads a journal")
        }

        fn claimed(&self, _: &Path, _: &str) -> Result<bool, Unreadable> {
            panic!("no page of these tests reads a journal")
        }

        fn quota(&self, _: i64) -> String {
            panic!("no page of these tests answers /quota")
        }
    }

    fn final_record(id: &str, created: i64) -> Record {
        Record {
            id: id.to_owned(),
            created,
            body: "/list".to_owned(),
            pinned: Pinned::Reply,
            effect: Effect::Answered,
            post: Post::Done,
        }
    }

    fn seen_file(s: &Scratch) -> Vec<(String, i64)> {
        let text = fs::read_to_string(s.root.join("teams").join("seen")).expect("seen");
        parse_seen(&text)
            .expect("seen parses")
            .into_iter()
            .map(|row| (row.id, row.created))
            .collect()
    }

    #[test]
    fn a_page_keeps_the_held_roots_until_they_are_seen() {
        let s = Scratch::new("held");
        let mut worker = s.open().expect("fresh store");
        let idle = Idle;
        let cx = Ctx {
            now: STARTED,
            horizon: STARTED - 3600,
            world: &idle,
            effects: &idle,
        };
        let mut out = Cycle::default();
        worker.held = vec!["root-last-window".to_owned(), "root-seen".to_owned()];
        worker
            .seen
            .insert("root-seen".to_owned(), STARTED * 1_000_000);
        worker
            .page(&[], Some("c-1".to_owned()), cx, &mut out)
            .expect("first page");
        assert_eq!(
            worker.held,
            vec!["root-last-window".to_owned()],
            "the first page keeps an undisposed held root and drops a seen one"
        );
        worker.page(&[], None, cx, &mut out).expect("second page");
        assert_eq!(
            worker.held,
            vec!["root-last-window".to_owned()],
            "a later page keeps it too"
        );
    }

    /// The status view of a ledger-owned intent names the chat its own record
    /// pins, refuses a record that another id's name holds, and counts only
    /// ids the store does not know as open-scan candidates.
    #[test]
    fn the_status_view_names_a_ledger_chat_and_counts_only_unknown_candidates() {
        let s = Scratch::new("view");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        plant(&s, &epoch, &whole());
        let state = s.root.join("teams");
        let digest = s.client().settings().binding_digest();
        let paths = Paths::new(&state, &digest);
        fs::create_dir_all(paths.ingress_dir()).expect("ingress");
        let view = || {
            let (views, _) = unresolved_view(&state, &digest).expect("the store reads");
            assert_eq!(views.len(), 1);
            assert_eq!(views[0].nonce, nonce(&epoch, 2));
            views[0].clone()
        };
        let first = view();
        assert_eq!(first.owner, OwnerPlace::Ledger { chat: None });
        assert_eq!(first.verdict, Verdict::NotScanned);
        // A chat record as a scan writes it: its minted id is its own mint.
        let ledger = |id: &str| {
            let text = render_record(&chat(id, &mint_id(id, STARTED * 1_000_000, 0)));
            assert!(parse_record(&text).is_some(), "{id} is a whole record");
            text
        };
        private(&paths.record("root-2"), &ledger("root-2"));
        let chat_of = Some((
            "work".to_owned(),
            PathBuf::from("/tmp/work"),
            "sid-1".to_owned(),
        ));
        assert_eq!(view().owner, OwnerPlace::Ledger { chat: chat_of });
        private(&paths.record("root-2"), &ledger("root-9"));
        assert!(
            unresolved_view(&state, &digest).is_err(),
            "another id's record at root-2's name"
        );
        fs::remove_file(paths.record("root-2")).expect("drop the record");
        let scan_with = |ids: &[&str]| {
            let scan = ScanState {
                candidates: vec![(
                    nonce(&epoch, 2),
                    ids.iter().map(|id| (*id).to_owned()).collect(),
                )],
                ..ScanState::default()
            };
            let text = render_scan(&scan);
            assert!(parse_scan(&text).is_some(), "{ids:?} is a whole scan state");
            private(&paths.file("scan"), &text);
            view().verdict
        };
        assert_eq!(scan_with(&["copy-1", "copy-2"]), Verdict::OpenMany);
        assert_eq!(scan_with(&["copy-1"]), Verdict::OpenOne);
        assert_eq!(
            scan_with(&["sent-1"]),
            Verdict::NotScanned,
            "seq 1's created id is no candidate"
        );
    }

    /// An intent written before the clean count existed counts from the
    /// first window that may still count once a worker opens it.
    #[test]
    fn an_open_arms_a_legacy_dispatched_intent() {
        let s = Scratch::new("legacy");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        plant(&s, &epoch, &whole());
        // A whole scan file, so only the legacy arm can arm the intent.
        let scan = render_scan(&ScanState::default());
        assert!(parse_scan(&scan).is_some(), "a whole scan state");
        private(&s.root.join("teams").join("scan"), &scan);
        assert_eq!(s.intent(&nonce(&epoch, 2)).clean, None, "a legacy intent");
        let worker = s.open().expect("a whole store opens");
        let armed = Clean {
            count: 0,
            next: worker.first_countable(),
        };
        assert_eq!(
            worker.intents.get(&2).map(|intent| intent.clean),
            Some(Some(armed))
        );
    }

    /// The status read follows no link: a linked ingress directory refuses it.
    #[test]
    fn status_refuses_a_linked_ingress_directory() {
        let s = Scratch::new("linked-ingress");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        plant(&s, &epoch, &whole());
        let state = s.root.join("teams");
        let digest = s.client().settings().binding_digest();
        assert!(matches!(
            read_unresolved(&state, Some(&digest)),
            Ok(Some(_))
        ));
        let ingress = state.join("ingress");
        if ingress.exists() {
            fs::remove_dir_all(&ingress).expect("drop ingress");
        }
        let elsewhere = s.root.join("elsewhere");
        fs::create_dir(&elsewhere).expect("elsewhere");
        std::os::unix::fs::symlink(&elsewhere, &ingress).expect("link ingress");
        assert!(read_unresolved(&state, Some(&digest)).is_err());
    }

    #[test]
    fn a_ledger_record_on_disk_is_known_before_it_is_loaded() {
        let s = Scratch::new("known");
        let mut worker = s.open().expect("fresh store");
        let record = final_record("root-on-disk", STARTED * 1_000_000);
        let ingress = s.root.join("teams").join("ingress");
        fs::create_dir(&ingress).expect("ingress");
        private(
            &ingress.join(record_name(&record.id)),
            &render_record(&record),
        );
        assert_eq!(worker.known("root-absent"), Ok(false));
        assert_eq!(worker.known("root-on-disk"), Ok(true));
        assert!(worker.records.contains_key("root-on-disk"), "now indexed");
    }

    #[test]
    fn eviction_drops_exactly_what_fell_below_the_horizon_and_persists_it() {
        let s = Scratch::new("evict");
        let mut worker = s.open().expect("fresh store");
        let floor = STARTED * 1_000_000;
        let ingress = s.root.join("teams").join("ingress");
        fs::create_dir(&ingress).expect("ingress");
        let mut owed = final_record("below-owed", floor - 1);
        owed.post = Post::Owed {
            text: "answer".to_owned(),
            nonces: Vec::new(),
            invalid: 0,
        };
        for record in [
            final_record("below-final", floor - 1),
            final_record("at-floor", floor),
            final_record("below-named", floor - 1),
            owed,
        ] {
            private(
                &ingress.join(record_name(&record.id)),
                &render_record(&record),
            );
            worker.seen.insert(record.id.clone(), record.created);
            worker.index(record).expect("index");
        }
        worker.seen.insert("seen-below".to_owned(), floor - 1);
        worker.seen.insert("seen-at".to_owned(), floor);
        worker.save_seen().expect("seen saved");
        let intent = Intent {
            nonce: nonce(&s.epoch(), 9),
            hash: HASH.to_owned(),
            state: IntentState::Dispatched,
            owner: Owner::Ledger("below-named".to_owned()),
            at: STARTED,
            clean: None,
        };
        worker.intents.insert(9, intent);

        worker.evict(floor).expect("evict");
        let records: Vec<&str> = worker.records.keys().map(String::as_str).collect();
        assert_eq!(records, vec!["at-floor", "below-named", "below-owed"]);
        assert!(
            !ingress.join(record_name("below-final")).exists(),
            "pruned on disk"
        );
        assert!(ingress.join(record_name("at-floor")).exists());
        let seen = vec![
            ("at-floor".to_owned(), floor),
            ("below-named".to_owned(), floor - 1),
            ("below-owed".to_owned(), floor - 1),
            ("seen-at".to_owned(), floor),
        ];
        assert_eq!(
            seen_file(&s),
            seen,
            "the seen file holds what is still indexed or recent"
        );

        // A seen id below the horizon is dropped from the seen file also
        // when no record is pruned with it.
        worker.seen.insert("seen-later".to_owned(), floor - 1);
        worker.save_seen().expect("seen saved");
        worker.evict(floor).expect("evict again");
        assert_eq!(worker.records.len(), 3, "nothing more to prune");
        assert_eq!(seen_file(&s), seen, "the seen file is rewritten");
    }

    /// Bind a dispatched intent of `owner` at `seq`; returns its nonce.
    fn dispatched(s: &Scratch, worker: &mut Worker, seq: u64, owner: Owner) -> String {
        let intent = Intent {
            nonce: nonce(&s.epoch(), seq),
            hash: HASH.to_owned(),
            state: IntentState::Dispatched,
            owner,
            at: STARTED,
            clean: None,
        };
        let bound = intent.nonce.clone();
        worker.intents.insert(seq, intent);
        bound
    }

    fn post_of<'a>(worker: &'a Worker, id: &str) -> &'a Post {
        &worker.records.get(id).expect("record").post
    }

    #[test]
    fn a_created_id_settles_only_its_own_nonce_once() {
        let s = Scratch::new("created");
        let mut worker = s.open().expect("fresh store");
        let n5 = dispatched(&s, &mut worker, 5, Owner::Ledger("r5".to_owned()));
        let n6 = dispatched(&s, &mut worker, 6, Owner::Ledger("r6".to_owned()));
        for record in [
            owed("r5", 1, Pinned::Reply, Effect::Answered, &[&n5]),
            owed("r6", 2, Pinned::Reply, Effect::Answered, &[&n6]),
        ] {
            worker.records.insert(record.id.clone(), record);
        }
        worker.sent.push(SentRow {
            id: "id-1".to_owned(),
            nonce: n5,
        });
        assert_eq!(
            worker.created(5, "id-2".to_owned()),
            Ok(false),
            "a second id"
        );
        assert_eq!(worker.sent.len(), 1);
        assert!(worker.intents.contains_key(&5), "unresolved");
        assert_eq!(
            worker.created(6, "id-1".to_owned()),
            Ok(false),
            "another nonce's id"
        );
        assert!(worker.intents.contains_key(&6), "unresolved");
        assert_eq!(
            worker.created(5, "id-1".to_owned()),
            Ok(true),
            "its own id again"
        );
        assert_eq!(post_of(&worker, "r5"), &Post::Done);
        assert!(!worker.intents.contains_key(&5), "closed");
        assert_eq!(worker.created(6, "id-6".to_owned()), Ok(true), "a fresh id");
        assert_eq!(worker.sent.len(), 2);
        assert_eq!(post_of(&worker, "r6"), &Post::Done);
    }

    #[test]
    fn a_flushed_created_id_settles_the_intent_of_its_own_nonce() {
        let s = Scratch::new("flush");
        let mut worker = s.open().expect("fresh store");
        let n5 = dispatched(&s, &mut worker, 5, Owner::Ledger("r5".to_owned()));
        let n6 = dispatched(&s, &mut worker, 6, Owner::Ledger("r6".to_owned()));
        for record in [
            owed("r5", 1, Pinned::Reply, Effect::Answered, &[&n5]),
            owed("r6", 2, Pinned::Reply, Effect::Answered, &[&n6]),
        ] {
            worker.records.insert(record.id.clone(), record);
        }
        worker.sent.push(SentRow {
            id: "id-5".to_owned(),
            nonce: n5.clone(),
        });
        worker.unwritten = Some((n5, false));
        worker.flush_unwritten().expect("flush");
        assert_eq!(worker.unwritten, None);
        assert_eq!(post_of(&worker, "r5"), &Post::Done);
        assert!(!worker.intents.contains_key(&5));
        assert!(worker.intents.contains_key(&6), "another nonce stays");
        assert!(matches!(post_of(&worker, "r6"), Post::Owed { .. }));
    }

    #[test]
    fn a_settled_episode_removes_only_its_own_closed_entry() {
        let s = Scratch::new("episode");
        let mut worker = s.open().expect("fresh store");
        let n7 = dispatched(&s, &mut worker, 7, Owner::Episode("nonplain#1".to_owned()));
        worker.halt.episode_seq = 3;
        worker.halt.episodes = vec![
            Episode {
                key: "nonplain#1".to_owned(),
                open: false,
                post: Post::Owed {
                    text: "notice".to_owned(),
                    nonces: vec![n7],
                    invalid: 0,
                },
            },
            Episode {
                key: "nonplain#2".to_owned(),
                open: false,
                post: Post::Skipped,
            },
            Episode {
                key: "nonplain#3".to_owned(),
                open: true,
                post: Post::Done,
            },
        ];
        worker.settle(7).expect("settle");
        let keys: Vec<&str> = worker
            .halt
            .episodes
            .iter()
            .map(|episode| episode.key.as_str())
            .collect();
        assert_eq!(keys, vec!["nonplain#2", "nonplain#3"]);
        assert!(!worker.intents.contains_key(&7));
    }

    #[test]
    fn owed_episodes_go_out_in_episode_order() {
        let s = Scratch::new("order");
        let mut worker = s.open().expect("fresh store");
        let episode = |key: &str| Episode {
            key: key.to_owned(),
            open: false,
            post: Post::Owed {
                text: "notice".to_owned(),
                nonces: Vec::new(),
                invalid: 0,
            },
        };
        worker.halt.episode_seq = 10;
        worker.halt.episodes = vec![episode("nonplain#10"), episode("nonplain#9")];
        assert_eq!(
            worker.owed_owners(STARTED),
            vec![
                Owner::Episode("nonplain#9".to_owned()),
                Owner::Episode("nonplain#10".to_owned()),
            ]
        );
    }

    #[test]
    fn closing_an_intent_forgets_both_its_notices_durably() {
        let s = Scratch::new("untell");
        let mut worker = s.open().expect("fresh store");
        let n5 = dispatched(&s, &mut worker, 5, Owner::Ledger("r5".to_owned()));
        let n6 = dispatched(&s, &mut worker, 6, Owner::Ledger("r6".to_owned()));
        let told = |s: &Scratch| {
            let text = fs::read_to_string(s.root.join("teams").join("halt")).expect("halt");
            parse_halt(&text).expect("halt parses").told
        };
        worker.halt.told = vec![format!("held:{n5}")];
        worker.save_halt().expect("halt saved");
        worker
            .close_intent(5, IntentState::NotSent)
            .expect("close 5");
        assert_eq!(told(&s), Vec::<String>::new(), "one notice told");
        worker.halt.told = vec![format!("held:{n6}"), format!("dup:{n6}")];
        worker.save_halt().expect("halt saved");
        worker
            .close_intent(6, IntentState::NotSent)
            .expect("close 6");
        assert_eq!(told(&s), Vec::<String>::new(), "both notices told");
    }

    #[test]
    fn index_holds_one_id_per_file_name_and_per_minted_request_id() {
        let s = Scratch::new("index");
        let mut worker = s.open().expect("fresh store");
        let minted = "ae-20270115T080000Z-0000aaaa";
        worker.index(chat("root-a", minted)).expect("first record");
        worker
            .index(chat("root-a", minted))
            .expect("the same record again is no conflict");
        assert_eq!(
            worker.index(chat("root-b", minted)),
            Err(super::Damage),
            "a second id claims the minted request id"
        );
        worker
            .names
            .insert(record_name("root-c"), "root-a".to_owned());
        assert_eq!(
            worker.index(chat("root-c", "ae-20270115T080000Z-0000cccc")),
            Err(super::Damage),
            "a second id holds the file name"
        );
        assert_eq!(worker.records.len(), 1);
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

    fn row_owner(line_hash: &str, done: bool) -> Owner {
        Owner::Row {
            row: RowSettlement {
                occurrence: RowOccurrence {
                    meta_dir: PathBuf::from("/tmp/example/sessions/alpha"),
                    session_id: "0199c0de-2222-4890-abcd-ef0123456789".to_owned(),
                    generation: 1,
                    inode: 7,
                    start: 0,
                    end: 10,
                },
                line_hash: line_hash.to_owned(),
            },
            done,
        }
    }

    /// Replace the intent of `seq` with one of `owner`.
    fn own(s: &Scratch, epoch: &str, seq: u64, state: IntentState, owner: Owner) {
        let intent = Intent {
            nonce: nonce(epoch, seq),
            hash: HASH.to_owned(),
            state,
            owner,
            at: STARTED,
            clean: None,
        };
        private(
            &s.store().join("intents").join(&intent.nonce),
            &render_intent(&intent),
        );
    }

    #[test]
    fn a_done_owner_needs_a_sibling_that_holds_a_created_id() {
        let s = Scratch::new("done-proof");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        let other = HASH.replace('0', "1");

        // Seq 1 is sent with its created id, seq 2 is open and done: proved.
        plant(&s, &epoch, &whole());
        own(&s, &epoch, 1, IntentState::Sent, row_owner(HASH, false));
        own(
            &s,
            &epoch,
            2,
            IntentState::Dispatched,
            row_owner(HASH, true),
        );
        let worker = s
            .open()
            .expect("a done owner with its settled sibling opens");
        assert_eq!(worker.status().unresolved, vec![nonce(&epoch, 2)]);
        drop(worker);

        // The sibling is another owner's: nothing proves the done flag.
        plant(&s, &epoch, &whole());
        own(&s, &epoch, 1, IntentState::Sent, row_owner(&other, false));
        own(
            &s,
            &epoch,
            2,
            IntentState::Dispatched,
            row_owner(HASH, true),
        );
        assert_eq!(s.open().err(), Some(OpenError::Damaged), "foreign sibling");

        // The sibling holds no created id: it proves nothing either.
        let mut unsent = whole();
        unsent.sent.clear();
        unsent.intents = vec![(1, IntentState::NotSent), (2, IntentState::Dispatched)];
        plant(&s, &epoch, &unsent);
        own(&s, &epoch, 1, IntentState::NotSent, row_owner(HASH, false));
        own(
            &s,
            &epoch,
            2,
            IntentState::Dispatched,
            row_owner(HASH, true),
        );
        assert_eq!(s.open().err(), Some(OpenError::Damaged), "no created id");
    }

    #[test]
    fn outbound_history_reads_every_intent_record_closed_ones_included() {
        let s = Scratch::new("history");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        let root = s.root.join("teams");
        let digest = s.client().settings().binding_digest();
        assert_eq!(outbound_history(&root, &digest), Some(false), "fresh store");

        plant(&s, &epoch, &whole());
        assert_eq!(outbound_history(&root, &digest), Some(false), "ledger only");

        own(&s, &epoch, 1, IntentState::Sent, row_owner(HASH, false));
        assert_eq!(outbound_history(&root, &digest), Some(true), "closed row");

        plant(&s, &epoch, &whole());
        own(
            &s,
            &epoch,
            2,
            IntentState::Dispatched,
            row_owner(HASH, false),
        );
        assert_eq!(outbound_history(&root, &digest), Some(true), "open row");

        plant(&s, &epoch, &whole());
        fs::remove_file(s.store().join("intents").join(nonce(&epoch, 1))).expect("remove");
        assert_eq!(
            outbound_history(&root, &digest),
            None,
            "a record is missing"
        );

        plant(&s, &epoch, &whole());
        fs::remove_file(s.store().join("nonce")).expect("remove manifest");
        assert_eq!(
            outbound_history(&root, &digest),
            None,
            "a store without its manifest"
        );
    }

    #[test]
    fn the_pumps_refuse_to_start_on_intent_history_without_a_generation() {
        use super::super::super::outbound::Pumps;

        let s = Scratch::new("pumps-history");
        drop(s.open().expect("fresh store"));
        let epoch = s.epoch();
        let root = s.root.join("teams");
        let settings = s.client().settings().clone();
        assert!(
            Pumps::new(&root, &settings, 0).is_ok(),
            "a fresh store has no history"
        );

        plant(&s, &epoch, &whole());
        assert!(
            Pumps::new(&root, &settings, 0).is_ok(),
            "ledger intents are not outbound history"
        );

        own(&s, &epoch, 1, IntentState::Sent, row_owner(HASH, false));
        assert!(
            Pumps::new(&root, &settings, 0).is_err(),
            "a closed row intent with no generation file: its numbers may be reused"
        );

        fs::write(
            root.join("targets")
                .join(settings.binding_digest())
                .join("outbound-gen"),
            "ae-teams-outbound-gen-v1 1\n",
        )
        .expect("write generation");
        assert!(
            Pumps::new(&root, &settings, 0).is_ok(),
            "the generation file covers the history"
        );
    }
}
