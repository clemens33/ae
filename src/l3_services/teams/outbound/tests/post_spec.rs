//! `Worker::post` answered directly against a scripted loopback gateway: the
//! finish-first path of a created post whose settlement the state cannot
//! prove yet, the time a halt or a rate deadline leaves, and a created id the
//! store already holds under another nonce.
//!
//! Oracle: the send protocol of the Teams bridge design (intent before send,
//! the created id durable before anything settles, an owner that is not
//! settled holds its next post) and the `PostOutcome` contract of the seam.
//! All names, keys, URLs and identifiers are synthetic.

use std::fs;
use std::path::PathBuf;

use crate::teams::{Halt, Settings, TOLD_FILE, Worker};

use super::super::{PostOutcome, PostRequest, Settlement, Target};
use super::fixture::{
    ALPHA_SID, BASE_TIME, FAKE_ACCOUNT, FakeGateway, SEND_TOOL, Scratch, ScriptedReply,
    extract_nonce, reply_plain_refusal, reply_profile, reply_send, reply_tool_error,
};

/// One worker of an outbound-only bridge on a gateway that plays `sends`.
struct Rig {
    scratch: Scratch,
    gw: FakeGateway,
    settings: Settings,
    worker: Worker,
}

impl Rig {
    fn new(tag: &str, sends: Vec<ScriptedReply>) -> Self {
        let scratch = Scratch::new(tag);
        let profiles = (0..3).map(|_| reply_profile(FAKE_ACCOUNT)).collect();
        let gw = FakeGateway::by_tool(profiles, vec![], sends);
        let settings = scratch.settings_outbound_all(&gw.endpoint);
        let worker = Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME)
            .expect("open worker");
        Self {
            scratch,
            gw,
            settings,
            worker,
        }
    }

    /// The target directory of the provenance store.
    fn store(&self) -> PathBuf {
        self.scratch.target_dir(&self.settings)
    }

    /// Make the generation the settlement of an opening needs to prove.
    fn write_generation(&self) {
        fs::create_dir_all(self.store()).expect("target directory");
        let target = Target::new(&self.scratch.state, &self.settings.binding_digest());
        assert!(target.set_generation(1).is_ok(), "generation written");
    }

    fn store_text(&self, name: &str) -> String {
        fs::read_to_string(self.store().join(name)).unwrap_or_default()
    }

    /// The told set of DECIDE keys, kept under the bridge state root.
    fn told(&self) -> String {
        fs::read_to_string(self.scratch.state.join(TOLD_FILE)).unwrap_or_default()
    }

    /// The nonces of the posts the gateway received, oldest first.
    fn nonces(&self) -> Vec<String> {
        self.gw
            .sent_bodies()
            .iter()
            .map(|body| extract_nonce(body).expect("nonce label"))
            .collect()
    }
}

/// A DECIDE opening key of the item `item`.
fn key(item: u32) -> String {
    format!("{ALPHA_SID}:D{item}:{BASE_TIME}:0123456789abcdef:1")
}

fn request(text: &str, key: &str) -> PostRequest {
    PostRequest {
        text: text.to_owned(),
        settlement: Settlement::Decide {
            key: key.to_owned(),
            generation: 1,
        },
    }
}

fn rate(seconds: u32) -> ScriptedReply {
    reply_tool_error(
        SEND_TOOL,
        &format!("rate_limited Retry after {seconds} seconds."),
    )
}

#[test]
fn a_created_post_the_state_cannot_settle_is_ambiguous_until_the_state_proves_it() {
    let mut rig = Rig::new("post-finish-first", vec![reply_send("created-1")]);
    let key = key(1);

    // No generation file: the created id is durable, the settlement is not provable.
    let first = rig.worker.post(BASE_TIME + 1, request("opening one", &key));
    assert_eq!(first, PostOutcome::Ambiguous, "created but unsettled");
    let nonces = rig.nonces();
    assert_eq!(nonces.len(), 1, "one post on the wire");
    let sent_ids = rig.store_text("sent-ids");
    assert!(sent_ids.contains("created-1") && sent_ids.contains(&nonces[0]));
    assert_eq!(rig.worker.status().unresolved, nonces, "the owner is held");
    assert!(!rig.told().contains(&key), "not told yet");

    // Finish-first: the settlement is tried again and still proves nothing,
    // although it returns Ok: the post is not Created and nothing is sent again.
    let again = rig.worker.post(BASE_TIME + 2, request("opening one", &key));
    assert_eq!(again, PostOutcome::Ambiguous, "settlement still unproven");
    assert_eq!(rig.nonces(), nonces, "no second send");
    assert_eq!(rig.worker.status().unresolved, nonces, "still held");

    // The state is repaired: the third call settles the same post, never sends.
    rig.write_generation();
    let done = rig.worker.post(BASE_TIME + 3, request("opening one", &key));
    assert_eq!(done, PostOutcome::Created, "settled from the durable id");
    assert_eq!(rig.nonces(), nonces, "still the one post on the wire");
    assert!(rig.worker.status().unresolved.is_empty(), "nothing held");
    assert!(rig.told().lines().any(|line| line == key));
    let intent = rig.store_text(&format!("intents/{}", nonces[0]));
    assert!(intent.contains("sent") && !intent.contains("dispatched"));
}

#[test]
fn a_rate_deadline_blocks_the_post_and_reports_the_time_left() {
    let mut rig = Rig::new("post-rate-left", vec![rate(30)]);
    let key = key(1);

    let first = rig.worker.post(BASE_TIME + 5, request("opening one", &key));
    assert_eq!(first, PostOutcome::NotSent, "the rate refusal sent nothing");
    assert_eq!(rig.worker.status().not_before, Some(BASE_TIME + 35));
    assert!(
        rig.worker.status().unresolved.is_empty(),
        "the intent closed"
    );

    let blocked = rig
        .worker
        .post(BASE_TIME + 15, request("opening one", &key));
    assert_eq!(blocked, PostOutcome::Blocked { retry_in: Some(20) });
    let blocked = rig
        .worker
        .post(BASE_TIME + 34, request("opening one", &key));
    assert_eq!(blocked, PostOutcome::Blocked { retry_in: Some(1) });
    assert_eq!(rig.gw.sent_bodies().len(), 1, "the gateway saw one request");
}

#[test]
fn an_active_halt_reports_no_time_at_or_after_the_rate_deadline() {
    let mut rig = Rig::new(
        "post-halt-no-time",
        vec![rate(30), reply_plain_refusal("approval needed")],
    );
    let key = key(1);

    let first = rig.worker.post(BASE_TIME + 5, request("opening one", &key));
    assert_eq!(first, PostOutcome::NotSent);
    assert_eq!(rig.worker.status().not_before, Some(BASE_TIME + 35));

    // The deadline is reached; the gateway refuses the post for no known
    // reason: the send halt is set and the post may have been created.
    let refused = rig
        .worker
        .post(BASE_TIME + 35, request("opening one", &key));
    assert_eq!(
        refused,
        PostOutcome::Ambiguous,
        "the refusal may have posted"
    );
    assert_eq!(rig.worker.status().halts, vec![Halt::Send]);
    assert_eq!(rig.worker.status().not_before, Some(BASE_TIME + 35));
    assert_eq!(rig.nonces().len(), 2, "the rate call and the refused call");

    // The halt, not the deadline, blocks now: at the deadline and after it
    // no time is left to name.
    let at = rig
        .worker
        .post(BASE_TIME + 35, request("opening one", &key));
    assert_eq!(
        at,
        PostOutcome::Blocked { retry_in: None },
        "at the deadline"
    );
    let after = rig
        .worker
        .post(BASE_TIME + 36, request("opening one", &key));
    assert_eq!(after, PostOutcome::Blocked { retry_in: None }, "past it");
    assert_eq!(rig.nonces().len(), 2, "nothing more was sent");
}

#[test]
fn a_created_id_held_under_another_nonce_proves_nothing_and_the_owner_stays_held() {
    let mut rig = Rig::new(
        "post-dup-created",
        vec![reply_send("dup-id"), reply_send("dup-id")],
    );
    rig.write_generation();
    let (first_key, second_key) = (key(1), key(2));

    let first = rig
        .worker
        .post(BASE_TIME + 1, request("opening one", &first_key));
    assert_eq!(first, PostOutcome::Created);

    // The gateway answers the second post with the id of the first.
    let second = rig
        .worker
        .post(BASE_TIME + 2, request("opening two", &second_key));
    assert_eq!(
        second,
        PostOutcome::Ambiguous,
        "the repeated id proves nothing"
    );
    let nonces = rig.nonces();
    assert_eq!(nonces.len(), 2, "two posts on the wire");
    assert_ne!(nonces[0], nonces[1]);

    let sent_ids = rig.store_text("sent-ids");
    let rows: Vec<&str> = sent_ids.lines().filter(|l| l.contains("dup-id")).collect();
    assert_eq!(
        rows.len(),
        1,
        "the id is recorded once, for the first nonce"
    );
    assert!(rows[0].contains(&nonces[0]) && !rows[0].contains(&nonces[1]));
    assert_eq!(rig.worker.status().unresolved, vec![nonces[1].clone()]);
    assert!(
        rig.store_text(&format!("intents/{}", nonces[1]))
            .contains("dispatched")
    );
    let told = rig.told();
    assert!(told.lines().any(|line| line == first_key));
    assert!(!told.lines().any(|line| line == second_key), "not told");

    // The owner stays held: a new call waits and sends nothing.
    let held = rig
        .worker
        .post(BASE_TIME + 3, request("opening two", &second_key));
    assert_eq!(
        held,
        PostOutcome::Waiting {
            resend_in: Some(3599)
        }
    );
    assert_eq!(rig.nonces().len(), 2, "still two posts on the wire");
}
