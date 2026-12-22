//! The one send path of every Teams root ae posts, in its durable order: a
//! burned seq, a prepared intent, the owner bound to its nonce, the intent
//! dispatched, the call, the created id, the settlement, the closed intent.

use super::super::decide::{DecideSettled, is_key, settle_decide};
use super::super::outbound::{
    PostOutcome, PostRequest, RowSettled, RowSettlement, Settlement, settle_row,
};
use super::cycle::Call;
use super::store::{
    Clean, Intent, IntentState, Owner, Post, SentRow, render_intent, render_sent_ids,
};
use super::{Crash, Cycle, Notice, Step, Stop, Worker};
use crate::teams::{FailureKind, Halt, Op};
use std::path::Path;

/// The most characters of a post's text; a longer one is cut with a marker.
const POST_CHARS: usize = 4000;

/// The content of one post: its nonce label, then its text.
pub(super) fn content(nonce: &str, text: &str) -> String {
    let body = if text.chars().count() > POST_CHARS {
        let mut cut: String = text.chars().take(POST_CHARS - 1).collect();
        cut.push('…');
        cut
    } else {
        text.to_owned()
    };
    format!("[ae {nonce}] {body}")
}

impl Worker {
    /// Send every owed post the halts allow, oldest owner first. `Ok(false)`
    /// when the posts of this cycle end but its scan may go on: a halt that
    /// holds sends only, or a refused post. The recovery post goes first;
    /// while an episode is open, or its recovery post is owed, no other post
    /// goes, and the scan after it may change that.
    pub(super) fn post_owed(&mut self, now: i64, out: &mut Cycle) -> Step<bool> {
        if self.halt.reach.is_some() {
            return Ok(true);
        }
        for owner in self.owed_owners(now) {
            if !self.gate(now, Call::Send)? {
                return Ok(false);
            }
            // Read again before each owner: a recovery post that stayed owed
            // holds the rest.
            if !is_outage_owner(&owner) && self.sends_held() {
                return Ok(true);
            }
            if !self.post_owner(&owner, now, out)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The owners with an owed post that may be sent now.
    pub(super) fn owed_owners(&self, now: i64) -> Vec<Owner> {
        let mut records: Vec<(&i64, &String)> = self
            .records
            .values()
            .filter(|record| {
                record.effect != super::store::Effect::SelectionPending
                    && matches!(record.post, Post::Owed { .. })
            })
            .map(|record| (&record.created, &record.id))
            .collect();
        records.sort();
        let ledger = records.into_iter().map(|(_, id)| Owner::Ledger(id.clone()));
        let mut episodes: Vec<(u64, String)> = self
            .halt
            .episodes
            .iter()
            .filter(|episode| matches!(episode.post, Post::Owed { .. }))
            .map(|episode| (episode_seq(&episode.key), episode.key.clone()))
            .collect();
        episodes.sort();
        // The recovery post goes before every other owner.
        let (outages, others): (Vec<Owner>, Vec<Owner>) = episodes
            .into_iter()
            .map(|(_, key)| Owner::Episode(key))
            .partition(is_outage_owner);
        outages
            .into_iter()
            .chain(ledger)
            .chain(others)
            .filter(|owner| self.may_send(owner, now))
            .collect()
    }

    /// A post bound to an unresolved intent waits for its resolution; an
    /// outbound-only bridge re-sends it under a new nonce after one hour. The
    /// binding is the post's own nonce list, so an orphan intent of an owner
    /// key an earlier state used never holds a new post.
    fn may_send(&self, owner: &Owner, now: i64) -> bool {
        let post = match owner {
            Owner::Ledger(id) => self.records.get(id).map(|record| &record.post),
            Owner::Episode(key) => self
                .halt
                .episodes
                .iter()
                .find(|episode| &episode.key == key)
                .map(|episode| &episode.post),
            // The outbound pumps own these posts: no ledger holds them.
            Owner::Row { .. } | Owner::Decide { .. } => None,
        };
        let Some(Post::Owed { nonces, .. }) = post else {
            return false;
        };
        let latest = self
            .intents
            .values()
            .filter(|intent| {
                intent.state == IntentState::Dispatched && nonces.contains(&intent.nonce)
            })
            .map(|intent| intent.at)
            .max();
        match latest {
            None => true,
            Some(_) if self.inbound => false,
            Some(at) => now.saturating_sub(at) >= 3600,
        }
    }

    /// Steps s1 to s8 for one owner. `Ok(false)` when the posts of this
    /// cycle end and its scan may go on.
    fn post_owner(&mut self, owner: &Owner, now: i64, out: &mut Cycle) -> Step<bool> {
        let Some(Post::Owed { text, .. }) = self.owner_post(owner).cloned() else {
            return Ok(true);
        };
        self.dispatch(owner, &text, now, out)
    }

    /// Steps s1 to s8 for the content `text` of `owner`.
    fn dispatch(&mut self, owner: &Owner, text: &str, now: i64, out: &mut Cycle) -> Step<bool> {
        let Some(seq) = self.nonce.next() else {
            return Err(self.die());
        };
        self.save_nonce()?;
        self.at(Crash::Seq)?;
        // From here the seq is reserved: its intent is written, then the seq
        // is recorded open, so every later intent record is required.
        let nonce = self.nonce.nonce(seq);
        let body = content(&nonce, text);
        let intent = Intent {
            nonce: nonce.clone(),
            hash: crate::install::sha256_hex(body.as_bytes()),
            state: IntentState::Prepared,
            owner: owner.clone(),
            at: now,
            clean: None,
        };
        if super::store::create_new(&self.paths.intent(&nonce), &render_intent(&intent)).is_err() {
            return Err(self.die());
        }
        self.intents.insert(seq, intent);
        self.at(Crash::Prepared)?;
        self.nonce.prepared();
        self.save_nonce()?;
        if let Some(Post::Owed { nonces, .. }) = self.owner_post(owner) {
            nonces.push(nonce.clone());
        }
        self.save_owner(owner)?;
        self.at(Crash::Bound)?;
        let next = self.first_countable();
        if let Some(intent) = self.intents.get_mut(&seq) {
            intent.state = IntentState::Dispatched;
            intent.at = now;
            intent.clean = Some(Clean { count: 0, next });
        }
        self.save_intent(seq)?;
        self.at(Crash::Dispatched)?;
        match self.client.send(&body) {
            Ok(created) => {
                // The created id is the proof: durable before anything else.
                let posted = self.created(seq, created)?;
                self.succeeded()?;
                self.worked(now)?;
                if posted {
                    out.posted += 1;
                }
                Ok(true)
            }
            Err(failure) => {
                let not_sent = failure.is_not_sent();
                let refused = not_sent
                    && failure.kind == FailureKind::InvalidArgument
                    && failure.phase == Op::Send;
                let sends_only = failure.halt_for() == Some(Halt::Send);
                // The policy (retry count, rate deadline, halt) is durable
                // before the intent closes: a crash between them leaves the
                // intent unresolved, which holds instead of retrying early.
                if refused {
                    self.refused_post(owner, now, out)?;
                } else {
                    self.failed(failure, now, out)?;
                }
                if not_sent {
                    self.close_intent(seq, IntentState::NotSent)?;
                }
                if refused || sends_only {
                    return Ok(false);
                }
                Err(Stop::Calls)
            }
        }
    }

    /// A send the gateway refused as an invalid argument: one retry under a
    /// new nonce, then the post is skipped.
    fn refused_post(&mut self, owner: &Owner, now: i64, out: &mut Cycle) -> Step {
        let skip = match self.owner_post(owner) {
            Some(Post::Owed { invalid, .. }) => {
                *invalid = invalid.saturating_add(1);
                *invalid >= 2
            }
            _ => false,
        };
        if skip && let Some(post) = self.owner_post(owner) {
            *post = Post::Skipped;
        }
        self.save_owner(owner)?;
        if skip {
            self.notice(Notice::PostSkipped, now, out);
        }
        Ok(())
    }

    /// Steps s6 to s8: record the created id, settle, close the intent.
    /// `Ok(false)` when the id is already known under another nonce, or the
    /// nonce already has another id: such a response proves nothing, so the
    /// intent stays unresolved. A nonce never has two created ids.
    pub(super) fn created(&mut self, seq: u64, id: String) -> Step<bool> {
        let Some(nonce) = self.intents.get(&seq).map(|intent| intent.nonce.clone()) else {
            return Ok(false);
        };
        if self
            .sent
            .iter()
            .any(|row| row.nonce == nonce && row.id != id)
        {
            return Ok(false);
        }
        match self.sent.iter().find(|row| row.id == id) {
            Some(row) if row.nonce != nonce => return Ok(false),
            Some(_) => {}
            None => {
                self.sent_ids.insert(id.clone());
                self.sent.push(SentRow {
                    id,
                    nonce: nonce.clone(),
                });
                if self.write_sent_ids().is_err() {
                    self.unwritten = Some((nonce, false));
                    return Err(Stop::Calls);
                }
            }
        }
        self.at(Crash::SentId)?;
        self.settle(seq)?;
        Ok(true)
    }

    /// Rewrite the provenance store's created ids.
    pub(super) fn write_sent_ids(&self) -> std::io::Result<()> {
        super::store::write(
            &self.paths.store_file("sent-ids"),
            &render_sent_ids(&self.sent),
        )
    }

    /// Steps s7 and s8 for an intent whose created id is durable.
    pub(super) fn settle(&mut self, seq: u64) -> Step {
        let Some(intent) = self.intents.get(&seq).cloned() else {
            return Ok(());
        };
        let settles = matches!(
            self.owner_post(&intent.owner),
            Some(Post::Owed { nonces, .. }) if nonces.contains(&intent.nonce)
        );
        if settles {
            if let Some(post) = self.owner_post(&intent.owner) {
                *post = Post::Done;
            }
            if let super::store::Owner::Episode(key) = &intent.owner {
                let key = key.clone();
                self.halt
                    .episodes
                    .retain(|episode| episode.key != key || episode.open);
            }
            self.save_owner(&intent.owner)?;
        }
        // An owner settled through another nonce has nothing left to settle.
        if !intent.owner.is_done() {
            if !self.settle_outbound(&intent.owner)? {
                // The created id is durable but the settlement is not proved:
                // the intent stays unresolved and the settlement is retried.
                return Ok(());
            }
            self.finish_owner(seq, &intent.owner)?;
        }
        self.at(Crash::Settled)?;
        self.close_intent(seq, IntentState::Sent)
    }

    /// Close an intent: write its final state, then drop its seq.
    pub(super) fn close_intent(&mut self, seq: u64, state: IntentState) -> Step {
        let nonce = match self.intents.get_mut(&seq) {
            Some(intent) => {
                intent.state = state;
                intent.nonce.clone()
            }
            None => return self.close_seq(seq),
        };
        self.save_intent(seq)?;
        let told = self.untell(&format!("held:{nonce}")) | self.untell(&format!("dup:{nonce}"));
        if told {
            self.save_halt()?;
        }
        self.close_seq(seq)
    }

    /// Drop a seq from the open set.
    pub(super) fn close_seq(&mut self, seq: u64) -> Step {
        self.intents.remove(&seq);
        let before = self.nonce.open.len();
        self.nonce.open.retain(|open| *open != seq);
        if before == self.nonce.open.len() {
            return Ok(());
        }
        self.save_nonce()
    }

    /// Write the created id an earlier cycle could not write.
    pub(super) fn flush_unwritten(&mut self) -> Step {
        let Some((nonce, _)) = self.unwritten.clone() else {
            return Ok(());
        };
        if self.write_sent_ids().is_err() {
            return Err(Stop::Calls);
        }
        self.unwritten = None;
        let seq = self
            .intents
            .iter()
            .find(|(_, intent)| intent.nonce == nonce)
            .map(|(seq, _)| *seq);
        seq.map_or(Ok(()), |seq| self.settle(seq))
    }
}

// ─── the outbound pumps' entry ──────────────────────────────────────────

/// How long an outbound-only bridge waits for an unresolved post of an owner
/// before it posts again under a new nonce.
const RESEND_SECS: i64 = 3600;

/// The owner of one request, when its identity can be persisted: an
/// absolute UTF-8 directory, positions that fit the intent file, a digest of
/// the line and a generation, or a key the told set accepts.
fn owner_of(settlement: Settlement) -> Option<Owner> {
    const MAX: u64 = i64::MAX as u64;
    match settlement {
        Settlement::Row(row) => {
            let place = &row.occurrence;
            let sound = place
                .meta_dir
                .to_str()
                .is_some_and(|dir| dir.starts_with('/'))
                && !place.session_id.is_empty()
                && (1..=MAX).contains(&place.generation)
                && place.inode <= MAX
                && place.start < place.end
                && place.end <= MAX
                && row.line_hash.len() == 64
                && row
                    .line_hash
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
            sound.then_some(Owner::Row { row, done: false })
        }
        Settlement::Decide { key, generation } => (is_key(&key) && (1..=MAX).contains(&generation))
            .then_some(Owner::Decide {
                key,
                generation,
                done: false,
            }),
    }
}

impl Worker {
    /// Append one local notice of the outbound pass to the alerts file, the
    /// way the inbound cycle does: best effort, the pass never waits on it.
    pub(crate) fn alert_outbound(&self, now: i64, notice: &super::super::OutboundNotice) {
        let line = format!("{} {notice:?}\n", crate::time::Timestamp::from_epoch(now));
        let _ = super::store::append_log(&self.paths.file("alerts"), &line);
    }

    /// Whether this worker keeps the bridge state `root` of the target
    /// `digest`.
    pub(crate) fn serves(&self, root: &Path, digest: &str) -> bool {
        self.paths.root == root && self.client.settings().binding_digest() == digest
    }

    /// Post one row or DECIDE opening for the outbound pumps: one intent, one
    /// call, the owner settled once the created id is durable. A request
    /// whose owner has an unresolved intent waits, and an outbound-only
    /// bridge posts it again under a new nonce after an hour.
    pub(crate) fn post(&mut self, now: i64, request: PostRequest) -> PostOutcome {
        let Some(owner) = owner_of(request.settlement) else {
            return PostOutcome::NotSent;
        };
        if self.dead {
            return PostOutcome::Blocked { retry_in: None };
        }
        // A post whose created id is durable and whose settlement was not
        // proved is finished first: posting again would repeat it. While a
        // created id is unwritten the send gate holds, and nothing settles on
        // an id that is not durable.
        if self.unwritten.is_none()
            && let Some(seq) = self.unsettled_seq(&owner)
        {
            let settled = self.settle(seq);
            return if self.dead {
                PostOutcome::Blocked { retry_in: None }
            } else if settled.is_ok() && !self.unresolved_of(&owner) {
                PostOutcome::Created
            } else {
                PostOutcome::Ambiguous
            };
        }
        // An open episode, or its owed recovery post, holds every row.
        if !matches!(self.gate(now, Call::Send), Ok(true)) || self.sends_held() {
            let retry_in = self
                .halt
                .not_before
                .filter(|until| *until > now)
                .and_then(|until| u64::try_from(until - now).ok());
            return PostOutcome::Blocked { retry_in };
        }
        if let Some(waiting) = self.waiting(&owner, now) {
            return waiting;
        }
        let mut out = Cycle::default();
        let done = self.dispatch(&owner, &request.text, now, &mut out);
        if self.dead {
            return PostOutcome::Blocked { retry_in: None };
        }
        match done {
            Ok(true) if out.posted > 0 && !self.unresolved_of(&owner) => PostOutcome::Created,
            _ if self.unresolved_of(&owner) => PostOutcome::Ambiguous,
            _ => PostOutcome::NotSent,
        }
    }

    /// The unresolved intents that hold `owner`: sent through some nonce they
    /// are not, and an owner settled through another nonce holds nothing.
    fn holding<'a>(&'a self, owner: &'a Owner) -> impl Iterator<Item = (&'a u64, &'a Intent)> {
        self.intents.iter().filter(move |(_, intent)| {
            intent.state == IntentState::Dispatched
                && !intent.owner.is_done()
                && intent.owner.same(owner)
        })
    }

    fn unresolved_of(&self, owner: &Owner) -> bool {
        self.holding(owner).next().is_some()
    }

    /// The seq of an unresolved intent of `owner` whose created id is durable.
    fn unsettled_seq(&self, owner: &Owner) -> Option<u64> {
        self.holding(owner)
            .find(|(_, intent)| self.sent.iter().any(|row| row.nonce == intent.nonce))
            .map(|(seq, _)| *seq)
    }

    /// `Some` while an unresolved intent of `owner` holds a new post.
    fn waiting(&self, owner: &Owner, now: i64) -> Option<PostOutcome> {
        let latest = self.holding(owner).map(|(_, intent)| intent.at).max()?;
        if self.inbound {
            return Some(PostOutcome::Waiting { resend_in: None });
        }
        let waited = now.saturating_sub(latest);
        (waited < RESEND_SECS).then(|| PostOutcome::Waiting {
            resend_in: u64::try_from(RESEND_SECS - waited).ok(),
        })
    }

    /// The unresolved row posts of the session `session_id` at `dir`.
    pub(crate) fn row_owners(&self, dir: &Path, session_id: &str) -> Vec<RowSettlement> {
        self.intents
            .values()
            .filter(|intent| intent.state == IntentState::Dispatched && !intent.owner.is_done())
            .filter_map(|intent| match &intent.owner {
                Owner::Row { row, .. }
                    if row.occurrence.meta_dir == dir
                        && row.occurrence.session_id == session_id =>
                {
                    Some(row.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Settle a row or an opening against the outbound state. `Ok(false)`
    /// when the state cannot prove the settlement yet; the worker ends when
    /// that state cannot be written.
    fn settle_outbound(&mut self, owner: &Owner) -> Step<bool> {
        let root = self.paths.root.clone();
        let digest = self.client.settings().binding_digest();
        let proven = match owner {
            Owner::Row { row, .. } => {
                settle_row(&root, &digest, row).map(|done| done != RowSettled::Retry)
            }
            Owner::Decide {
                key, generation, ..
            } => settle_decide(&root, &digest, key, *generation)
                .map(|done| done != DecideSettled::Retry),
            Owner::Ledger(_) | Owner::Episode(_) => return Ok(true),
        };
        proven.map_err(|_| self.die())
    }

    /// The owner is settled: its other unresolved intents hold nothing and
    /// settle nothing, whatever becomes of their nonces.
    fn finish_owner(&mut self, seq: u64, owner: &Owner) -> Step {
        if !matches!(owner, Owner::Row { .. } | Owner::Decide { .. }) {
            return Ok(());
        }
        let others: Vec<u64> = self
            .intents
            .iter()
            .filter(|(other, intent)| {
                **other != seq
                    && intent.state == IntentState::Dispatched
                    && !intent.owner.is_done()
                    && intent.owner.same(owner)
            })
            .map(|(other, _)| *other)
            .collect();
        for other in others {
            if let Some(intent) = self.intents.get_mut(&other) {
                intent.owner = intent.owner.settled();
            }
            self.save_intent(other)?;
        }
        Ok(())
    }
}

/// Whether `owner` is a recovery post's episode.
fn is_outage_owner(owner: &Owner) -> bool {
    matches!(owner, Owner::Episode(key) if super::reach::is_outage(key))
}

/// The seq of an episode key `<class>#<seq>`.
fn episode_seq(key: &str) -> u64 {
    key.rsplit_once('#')
        .and_then(|(_, seq)| seq.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::super::store::Owner;
    use super::{content, is_outage_owner};

    #[test]
    fn a_post_keeps_its_limit_and_a_longer_one_is_cut_with_a_marker() {
        // The limit counts characters, not bytes: each "é" is two bytes.
        let at_limit = "é".repeat(4000);
        assert_eq!(content("n-1", &at_limit), format!("[ae n-1] {at_limit}"));
        let over = "é".repeat(4001);
        let cut = content("n-1", &over);
        let body = cut.strip_prefix("[ae n-1] ").expect("label");
        assert_eq!(body.chars().count(), 4000, "cut to the limit");
        assert_eq!(body, format!("{}…", "é".repeat(3999)));
    }

    #[test]
    fn only_an_outage_episode_owns_the_recovery_post() {
        assert!(is_outage_owner(&Owner::Episode("outage#1".to_owned())));
        assert!(!is_outage_owner(&Owner::Episode("nonplain#1".to_owned())));
        assert!(!is_outage_owner(&Owner::Ledger("outage#1".to_owned())));
    }
}
