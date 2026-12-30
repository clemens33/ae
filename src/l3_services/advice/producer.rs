//! The producer of `ae profiles --for <role> --against <seat>` (#257 S3b2): the lab a seat's
//! harness names on its own pane, now.
//!
//! One bracket proves it. The seat's record, the tmux server, the one pane stamped for the slot,
//! the word that holds that pane's foreground and the process table below it are read before the
//! pane is captured and again, backwards, after it, and the two ends must agree. A live shell can
//! keep a complete former frame, so the frame alone proves nothing. Nothing stored enters either: no
//! observed model row, no profile and no declaration, because a row has no time and no
//! incarnation.
//!
//! The name attributes a lab under the harness's native convention. It cannot authenticate the
//! backend behind it, so the advice still asks for a pane confirmation.

use std::path::{Path, PathBuf};

use super::Shown;
use crate::catalog::{Join, Request};
use crate::inventory::ServerId;
use crate::meta::{Meta, Selector, ServerSelector};
use crate::procs::{Observed, Proc};
use crate::profile::Fact;
use crate::roster::NameClaim;
use crate::tmux::{ServerIdentity, WatchPane};
use crate::tool::{DrawnLab, ToolKind};

/// What a candidate's reasons say where a producer is proven and nothing excludes it.
pub(super) const CONFIRM: &str = "rule 11: gate needs pane confirmation";

/// A session's record as the advice read it: its canonical directory and its bytes.
pub(super) struct Record {
    pub(super) dir: PathBuf,
    pub(super) bytes: Vec<u8>,
}

impl Record {
    /// The bytes the record holds now, while its directory is still the same one.
    fn again(dir: &Path) -> Option<Vec<u8>> {
        let same = crate::doors::canonical_strict_dir(dir).ok()? == dir;
        same.then(|| crate::meta::read_bytes(dir).ok()).flatten()
    }

    /// Refuse a name that is not exactly one seat of this record.
    pub(super) fn names(&self, session: &str, seat: &str) -> Result<(), String> {
        let text = std::str::from_utf8(&self.bytes)
            .map_err(|_| format!("the record of session '{session}' is not text"))?;
        match crate::roster::name_claim(&Meta::parse(text), seat) {
            NameClaim::One => Ok(()),
            NameClaim::Absent => Err(format!("session '{session}' has no seat '{seat}'")),
            NameClaim::Doubted => Err(format!(
                "session '{session}' does not name seat '{seat}' exactly once"
            )),
        }
    }
}

/// A producer whose pane named its model, and the lab of that model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Proven {
    seat: String,
    model: String,
    /// The catalog's spelling, which every comparison uses.
    lab: &'static str,
}

/// Why nothing is proven.
pub(super) type Unproven = &'static str;

/// Line five of the report.
pub(super) fn line(outcome: &Result<Proven, Unproven>) -> String {
    match outcome {
        Ok(Proven { seat, model, lab }) => format!(
            "Rule 11: producer {seat} runs {model}, lab {lab}, read from its pane now; a claimed \
             or declared lab equal to it is excluded. Gate needs pane confirmation."
        ),
        Err(why) => format!("Rule 11: producer lab unproven ({why}); nothing is marked safe"),
    }
}

impl Proven {
    pub(super) fn conflicts(
        &self,
        shown: &Shown,
        command: Option<&crate::config::ResolvedCommand>,
    ) -> bool {
        let lab = command
            .and_then(|cmd| crate::tool::served_provider(cmd.as_str()))
            .map(crate::tool::Provider::word);
        lab.is_none()
            || lab == Some(self.lab)
            || shown
                .declared
                .as_deref()
                .is_some_and(|word| crate::catalog::lab_named(word) != lab)
            || shown
                .claimed
                .as_ref()
                .and_then(Fact::known)
                .is_some_and(|word| crate::catalog::lab_named(word) != lab)
    }

    /// Why a candidate that shows these labs is excluded: each source counts on its own, also
    /// when the other one disagrees.
    pub(super) fn excludes(&self, shown: &Shown) -> Vec<String> {
        let claimed = shown.claimed.as_ref().and_then(Fact::known);
        [(claimed, "claimed"), (shown.declared.as_ref(), "declared")]
            .into_iter()
            .filter_map(|(lab, source)| Some((lab?, source)))
            .filter(|(lab, _)| crate::catalog::lab_named(lab) == Some(self.lab))
            .map(|(lab, source)| format!("rule 11: lab {lab} ({source}) equals the producer's"))
            .collect()
    }
}

/// What the record says of one seat; the bracket compares it whole.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Claim {
    session: String,
    uuid: String,
    server: Selector,
    slot: String,
    name: String,
    binary: String,
    profile: String,
    launch: String,
}

impl Claim {
    fn of(bytes: &[u8], seat: &str) -> Result<Self, Unproven> {
        let text = std::str::from_utf8(bytes).map_err(|_| "its session record is not text")?;
        let meta = Meta::parse(text);
        if meta.anomalies().iter().any(crate::roster::roster_doubting) {
            return Err("the seats of its session record are in doubt");
        }
        let mut named = meta.roster().iter().filter(|entry| entry.name == seat);
        let (Some(entry), None) = (named.next(), named.next()) else {
            return Err("its session record names no one such seat");
        };
        let slot = entry.slot.clone();
        let sole = |key: &str| {
            crate::meta::sole_value(bytes, key)
                .and_then(|value| std::str::from_utf8(value).ok())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let own = |key: &str| sole(&format!("{key}.{slot}"));
        let ServerSelector::Positive(server) = meta.server_selector() else {
            return Err("its session record names no one tmux server");
        };
        let uuid = sole("session_id").map(|row| crate::archive::canonical_uuid(&row));
        Ok(Self {
            session: sole("session").ok_or("its session record is damaged")?,
            uuid: uuid
                .filter(|uuid| !uuid.is_empty())
                .ok_or("its session record has no one id")?,
            server,
            name: own("seat").ok_or("its seat row is damaged")?,
            binary: own("agent_bin").ok_or("no one harness is recorded for it")?,
            profile: own("profile").ok_or("no one profile is recorded for it")?,
            launch: own("launch_id").ok_or("no one launch is recorded for it")?,
            slot,
        })
    }

    /// The recorded harness, when a name it draws can prove a lab.
    fn tool(&self) -> Result<ToolKind, Unproven> {
        let base = self.binary.rsplit('/').next().unwrap_or(&self.binary);
        let tool = ToolKind::from_binary_name(base);
        match tool.drawn_lab() {
            DrawnLab::None => Err("its harness draws no name that proves a lab"),
            DrawnLab::Catalog(_) | DrawnLab::Label(_) => Ok(tool),
        }
    }
}

/// The bracket's reads, each one answer of its own, so that a test can change an answer between
/// two others.
trait Live {
    fn server(&self) -> Option<ServerIdentity>;
    fn panes(&self, session: &str) -> Option<Vec<WatchPane>>;
    fn dead(&self, pane: &str) -> Option<bool>;
    fn table(&self) -> Option<Vec<Proc>>;
    fn capture(&self, pane: &str) -> Option<String>;
    fn record(&self) -> Option<Vec<u8>>;
}

/// The answers of the recorded tmux server, the process table and the record on disk.
struct Host<'a> {
    server: ServerId,
    dir: &'a Path,
}

impl Live for Host<'_> {
    fn server(&self) -> Option<ServerIdentity> {
        crate::transport::observe_server_identity(&self.server)
    }

    fn panes(&self, session: &str) -> Option<Vec<WatchPane>> {
        crate::transport::observe_watch_panes(&self.server, session)
    }

    fn dead(&self, pane: &str) -> Option<bool> {
        crate::transport::observe_pane_dead(&self.server, pane)
    }

    fn table(&self) -> Option<Vec<Proc>> {
        crate::procs::snapshot()
    }

    fn capture(&self, pane: &str) -> Option<String> {
        crate::transport::capture_pane(&self.server, pane)
    }

    fn record(&self) -> Option<Vec<u8>> {
        Record::again(self.dir)
    }
}

/// The pane that holds the seat, and what its foreground says it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sight {
    pane: String,
    pid: u32,
    foreground: String,
}

impl Sight {
    fn of(live: &impl Live, claim: &Claim) -> Result<Self, Unproven> {
        let panes = live
            .panes(&claim.session)
            .ok_or("its session's panes cannot be read")?;
        holder(&panes, claim)
    }

    /// Refuse a pane that is not alive, or that runs anything but `tool`.
    fn stands(
        &self,
        tool: ToolKind,
        dead: Option<bool>,
        table: Option<&[Proc]>,
    ) -> Result<(), Unproven> {
        if dead != Some(false) {
            return Err("its pane is not proven alive");
        }
        if !runs(tool, &self.foreground, self.pid, table) {
            return Err("its pane is not proven to run its recorded harness");
        }
        Ok(())
    }
}

/// The one pane stamped for the slot, when its agent stamp names the seat too.
fn holder(panes: &[WatchPane], claim: &Claim) -> Result<Sight, Unproven> {
    let mut held = panes
        .iter()
        .filter(|pane| pane.slot.as_deref() == Some(&claim.slot));
    let (Some(pane), None) = (held.next(), held.next()) else {
        return Err("no one pane is stamped for its slot");
    };
    if pane.agent.as_deref() != Some(&claim.name) {
        return Err("its pane is stamped for another agent");
    }
    Ok(Sight {
        pane: pane.pane_id.clone(),
        pid: pane.pane_pid.ok_or("its pane has no process id")?,
        foreground: pane.current_command.clone(),
    })
}

/// Whether the pane runs `tool` and nothing else: the foreground word decides, over a process
/// tree that is whole. It must name the tool, or be a release for a tool whose install is named by
/// its version. Every other word, a shell's first of all, proves nothing whatever runs behind it.
fn runs(tool: ToolKind, foreground: &str, pid: u32, table: Option<&[Proc]>) -> bool {
    let named = crate::procs::name_matches(foreground, tool.as_str())
        || (tool.foreground_may_be_version() && crate::toolversion::is_release(foreground));
    named
        && crate::procs::covered_reading(foreground, Some(pid), table)
            == Observed::Harness(vec![tool])
}

/// The catalog's word for the lab behind `model`, as `tool` draws it.
fn lab(tool: ToolKind, model: &str) -> Option<&'static str> {
    match tool.drawn_lab() {
        DrawnLab::Catalog(lab) => match crate::catalog::join(Request::Native(model)) {
            Join::One(row) => row.lab().filter(|word| *word == lab.word()),
            Join::None | Join::Several(_) => None,
        },
        DrawnLab::Label(lab) => crate::catalog::lab_named(lab.word()),
        DrawnLab::None => None,
    }
}

/// Prove what `seat` runs now, or say why nothing is proven.
pub(super) fn prove(record: &Record, seat: &str) -> Result<Proven, Unproven> {
    pinned(record, seat).map(|(proof, _)| proof)
}

#[derive(PartialEq, Eq)]
pub(crate) struct Witness(Claim, Sight, ServerIdentity, Proven);

pub(super) fn pinned(record: &Record, seat: &str) -> Result<(Proven, Witness), Unproven> {
    let claim = Claim::of(&record.bytes, seat)?;
    let host = Host {
        server: ServerId::Selected(claim.server.clone()),
        dir: &record.dir,
    };
    inspect(&host, &claim)
}

/// Read both ends around one capture of the pane that holds `claim`. The far end is the near end
/// backwards, so the server answers after every other live read, and the record is read last.
#[cfg(test)]
fn bracket(live: &impl Live, claim: &Claim) -> Result<Proven, Unproven> {
    inspect(live, claim).map(|(proof, _)| proof)
}

fn inspect(live: &impl Live, claim: &Claim) -> Result<(Proven, Witness), Unproven> {
    let tool = claim.tool()?;
    let server = live.server().ok_or("its tmux server does not answer")?;
    let sight = Sight::of(live, claim)?;
    let dead = live.dead(&sight.pane);
    sight.stands(tool, dead, live.table().as_deref())?;
    let capture = live
        .capture(&sight.pane)
        .ok_or("its pane cannot be captured")?;
    let table = live.table();
    sight.stands(tool, live.dead(&sight.pane), table.as_deref())?;
    let same = Sight::of(live, claim)? == sight && live.server() == Some(server.clone());
    let now = live
        .record()
        .ok_or("its session record cannot be read again")?;
    if !same || Claim::of(&now, &claim.name).as_ref() != Ok(claim) {
        return Err("its pane or its session record changed while it was read");
    }
    let model = crate::harness_state::observed_identity(&capture, tool)
        .model
        .ok_or("its pane shows no model ae knows")?;
    let lab = lab(tool, &model).ok_or("no lab is known for the model its pane shows")?;
    let proof = Proven {
        seat: claim.name.clone(),
        model,
        lab,
    };
    Ok((proof.clone(), Witness(claim.clone(), sight, server, proof)))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use super::super::Shown;
    use super::{Claim, Live, Proven, Record, Unproven, bracket, holder, lab, line, runs};
    use crate::meta::Selector;
    use crate::procs::Proc;
    use crate::profile::{Fact, Source};
    use crate::tmux::{ServerIdentity, WatchPane};
    use crate::tool::ToolKind;

    const FRAME: &str =
        include_str!("../../../tests/fixtures/harness-state/claude-opus55-1m-2.1.280.txt");

    const META: &str = "schema=2\nsession=s\nsession_id=11111111-1111-4111-8111-111111111111\n\
                        tmux_server_kind=socket\ntmux_server=/x/sock\nseat.main=lead\n\
                        seat.worker.0=maker\nprofile.worker.0=p\nagent_bin.worker.0=codex\n\
                        launch_id.worker.0=l1\n";

    fn claim() -> Claim {
        Claim::of(META.as_bytes(), "maker").expect("a whole record")
    }

    #[test]
    fn a_claim_is_whole_or_says_which_row_is_missing() {
        assert_eq!(
            claim(),
            Claim {
                session: "s".to_owned(),
                uuid: "11111111-1111-4111-8111-111111111111".to_owned(),
                server: Selector::Socket("/x/sock".into()),
                slot: "worker.0".to_owned(),
                name: "maker".to_owned(),
                binary: "codex".to_owned(),
                profile: "p".to_owned(),
                launch: "l1".to_owned(),
            }
        );
        for (row, why) in [
            ("session=s\n", "its session record is damaged"),
            (
                "session_id=11111111-1111-4111-8111-111111111111\n",
                "its session record has no one id",
            ),
            (
                "tmux_server=/x/sock\n",
                "its session record names no one tmux server",
            ),
            (
                "seat.worker.0=maker\n",
                "its session record names no one such seat",
            ),
            ("profile.worker.0=p\n", "no one profile is recorded for it"),
            (
                "agent_bin.worker.0=codex\n",
                "no one harness is recorded for it",
            ),
            (
                "launch_id.worker.0=l1\n",
                "no one launch is recorded for it",
            ),
        ] {
            let without = META.replacen(row, "", 1);
            assert_ne!(without, META, "{row}");
            assert_eq!(Claim::of(without.as_bytes(), "maker"), Err(why), "{row}");
        }
        let twice = format!("{META}seat.worker.1=maker\n");
        assert_eq!(
            Claim::of(twice.as_bytes(), "maker"),
            Err("the seats of its session record are in doubt")
        );
        assert_eq!(
            Claim::of(b"session=\xff\n", "maker"),
            Err("its session record is not text")
        );
    }

    #[test]
    fn a_seat_name_is_exactly_one_seat_or_says_how_it_is_not() {
        let record = |meta: &[u8]| Record {
            dir: PathBuf::new(),
            bytes: meta.to_vec(),
        };
        let held = record(META.as_bytes());
        assert_eq!(held.names("s", "maker"), Ok(()));
        assert_eq!(held.names("s", "lead"), Ok(()));
        assert_eq!(
            held.names("s", "nobody"),
            Err("session 's' has no seat 'nobody'".to_owned())
        );
        let twice = record(format!("{META}seat.worker.1=maker\n").as_bytes());
        assert_eq!(
            twice.names("s", "maker"),
            Err("session 's' does not name seat 'maker' exactly once".to_owned())
        );
        assert_eq!(
            twice.names("s", "nobody"),
            Err("session 's' has no seat 'nobody'".to_owned())
        );
        assert_eq!(
            record(&b"session=\xff\n"[..]).names("s", "maker"),
            Err("the record of session 's' is not text".to_owned())
        );
    }

    #[test]
    fn a_name_on_two_seat_rows_is_refused_in_every_row_order() {
        let (first, second, main) = (
            "seat.worker.0=maker\n",
            "seat.worker.0=other\n",
            "seat.main=maker\n",
        );
        for rows in [
            [first, second, main],
            [second, first, main],
            [first, main, second],
            [second, main, first],
            [main, first, second],
            [main, second, first],
        ] {
            let meta = META
                .replace("seat.main=lead\n", "")
                .replace("seat.worker.0=maker\n", &rows.concat())
                + "profile.main=p\nagent_bin.main=codex\nlaunch_id.main=l2\n";
            let record = Record {
                dir: PathBuf::new(),
                bytes: meta.clone().into_bytes(),
            };
            assert_eq!(
                record.names("s", "maker"),
                Err("session 's' does not name seat 'maker' exactly once".to_owned()),
                "{rows:?}"
            );
            assert_eq!(
                Claim::of(meta.as_bytes(), "maker"),
                Err("the seats of its session record are in doubt"),
                "{rows:?}"
            );
        }
    }

    #[test]
    fn only_a_harness_with_a_measured_model_name_can_be_a_producer() {
        for (binary, tool) in [
            ("codex", Some(ToolKind::Codex)),
            ("/opt/bin/claude", Some(ToolKind::Claude)),
            ("grok", None),
            ("nothing", None),
        ] {
            let claim = Claim {
                binary: binary.to_owned(),
                ..claim()
            };
            assert_eq!(claim.tool().ok(), tool, "{binary}");
        }
    }

    fn pane(slot: &str, agent: &str, pid: Option<u32>) -> WatchPane {
        WatchPane {
            pane_id: "%1".to_owned(),
            slot: Some(slot.to_owned()),
            agent: Some(agent.to_owned()),
            current_command: "codex".to_owned(),
            pane_pid: pid,
            observed: String::new(),
            window: None,
        }
    }

    #[test]
    fn exactly_one_pane_holds_a_slot() {
        let other = || pane("main", "lead", Some(8));
        let own = || pane("worker.0", "maker", Some(9));
        let held = |panes: &[WatchPane]| holder(panes, &claim()).map(|sight| sight.pid);
        assert_eq!(held(&[other(), own()]), Ok(9));
        assert_eq!(held(&[other()]), Err("no one pane is stamped for its slot"));
        assert_eq!(
            held(&[own(), pane("worker.0", "someone", Some(10))]),
            Err("no one pane is stamped for its slot")
        );
        assert_eq!(
            held(&[pane("worker.0", "someone", Some(10))]),
            Err("its pane is stamped for another agent")
        );
        assert_eq!(
            held(&[pane("worker.0", "maker", None)]),
            Err("its pane has no process id")
        );
    }

    fn table(rows: &[(u32, u32, &str)]) -> Vec<Proc> {
        let row = |&(pid, ppid, comm): &(u32, u32, &str)| Proc {
            pid,
            ppid,
            comm: comm.to_owned(),
        };
        rows.iter().map(row).collect()
    }

    #[test]
    fn the_foreground_word_decides_over_a_whole_tree() {
        let codex = &[(9, 1, "sh"), (10, 9, "codex")][..];
        let claude = &[(9, 1, "sh"), (10, 9, "/x/bin/claude")][..];
        let both = &[(9, 1, "sh"), (10, 9, "codex"), (11, 10, "claude")][..];
        let (c, d) = (ToolKind::Codex, ToolKind::Claude);
        for (tool, word, rows, stands) in [
            (c, "codex", codex, true),
            (c, "sh", codex, false),
            (c, "", codex, false),
            (c, "2.1.280", codex, false),
            (c, "codex", both, false),
            (c, "codex", &codex[1..], false),
            (c, "codex", claude, false),
            (d, "claude", claude, true),
            (d, "2.1.280", claude, true),
            (d, "2.1.280", &claude[..1], false),
            (d, "2.1", claude, true),
            (d, "fish", claude, false),
            (d, "ksh", claude, false),
            (d, "tcsh", claude, false),
            (d, "vim", claude, false),
            (d, "2", claude, false),
            (d, "codex", claude, false),
            (d, "2.1.280", both, false),
        ] {
            let rows = table(rows);
            assert_eq!(runs(tool, word, 9, Some(&rows)), stands, "{word} {rows:?}");
        }
        assert!(!runs(c, "codex", 9, None));
    }

    /// A live Claude seat with a retained frame. Every read is recorded, and from the read after
    /// `replaced` on another tmux server answers.
    struct Fake {
        foreground: &'static str,
        replaced: usize,
        reads: RefCell<Vec<&'static str>>,
    }

    impl Fake {
        fn new(foreground: &'static str, replaced: usize) -> Self {
            Self {
                foreground,
                replaced,
                reads: RefCell::new(Vec::new()),
            }
        }

        fn meta() -> String {
            META.replace("=codex\n", "=claude\n")
        }

        fn note(&self, read: &'static str) -> usize {
            let mut reads = self.reads.borrow_mut();
            reads.push(read);
            reads.len()
        }

        fn proof(&self) -> Result<Proven, Unproven> {
            let claim = Claim::of(Self::meta().as_bytes(), "maker").expect("a whole record");
            bracket(self, &claim)
        }
    }

    impl Live for Fake {
        fn server(&self) -> Option<ServerIdentity> {
            let pid = if self.note("server") > self.replaced {
                "202"
            } else {
                "201"
            };
            Some(ServerIdentity {
                pid: pid.to_owned(),
                start: "1700000000".to_owned(),
            })
        }

        fn panes(&self, session: &str) -> Option<Vec<WatchPane>> {
            self.note("panes");
            assert_eq!(session, "s");
            Some(vec![WatchPane {
                current_command: self.foreground.to_owned(),
                ..pane("worker.0", "maker", Some(9))
            }])
        }

        fn dead(&self, pane: &str) -> Option<bool> {
            self.note("dead");
            assert_eq!(pane, "%1");
            Some(false)
        }

        fn table(&self) -> Option<Vec<Proc>> {
            self.note("table");
            Some(table(&[(9, 1, "sh"), (10, 9, "/x/bin/claude")]))
        }

        fn capture(&self, pane: &str) -> Option<String> {
            self.note("capture");
            assert_eq!(pane, "%1");
            Some(FRAME.to_owned())
        }

        fn record(&self) -> Option<Vec<u8>> {
            self.note("record");
            Some(Self::meta().into_bytes())
        }
    }

    #[test]
    fn the_far_end_reads_the_near_end_backwards_and_the_record_last() {
        let fake = Fake::new("2.1.280", usize::MAX);
        assert_eq!(fake.proof().expect("a whole bracket").lab, "Anthropic");
        assert_eq!(
            *fake.reads.borrow(),
            [
                "server", "panes", "dead", "table", "capture", "table", "dead", "panes", "server",
                "record",
            ]
        );
    }

    #[test]
    fn a_server_replaced_before_the_last_live_read_proves_nothing() {
        for after in 1..=8 {
            assert_eq!(
                Fake::new("claude", after).proof(),
                Err("its pane or its session record changed while it was read"),
                "after read {after}"
            );
        }
    }

    #[test]
    fn an_unfamiliar_foreground_over_a_running_claude_and_its_frame_proves_nothing() {
        for word in ["ksh", "tcsh", "csh", "vim", "node", "2", ""] {
            assert_eq!(
                Fake::new(word, usize::MAX).proof(),
                Err("its pane is not proven to run its recorded harness"),
                "{word}"
            );
        }
    }

    #[test]
    fn a_drawn_name_has_the_lab_of_its_harness_or_none() {
        for (tool, model, known) in [
            (ToolKind::Codex, "gpt-6.2-sol", Some("OpenAI")),
            (ToolKind::Codex, "claude-opus-5-5", None),
            (ToolKind::Codex, "gpt-6.2-solar", None),
            (ToolKind::Claude, "Opus 5.5", Some("Anthropic")),
            (ToolKind::Grok, "gpt-6.2-sol", None),
        ] {
            assert_eq!(lab(tool, model), known, "{model}");
        }
    }

    fn shown(claimed: Option<Fact<String>>, declared: Option<&str>) -> Shown {
        Shown {
            tier: None,
            client: Fact::Unknown(String::new()),
            model: "m".to_owned(),
            effort: Fact::Unknown(String::new()),
            route: "none".to_owned(),
            claimed,
            declared: declared.map(str::to_owned),
        }
    }

    #[test]
    fn each_source_excludes_on_its_own_and_doubt_never_does() {
        let proven = Proven {
            seat: "maker".to_owned(),
            model: "gpt-6.2-sol".to_owned(),
            lab: "OpenAI",
        };
        let claim = |word: &str| Some(Fact::Known(word.to_owned(), Source::Catalog));
        let several = || Some(Fact::Ambiguous(vec!["OpenAI".to_owned()]));
        let by = |word: &str, source: &str| {
            format!("rule 11: lab {word} ({source}) equals the producer's")
        };
        for (claimed, declared, reasons) in [
            (claim("OpenAI"), None, vec![by("OpenAI", "claimed")]),
            (
                claim("OpenAI"),
                Some("openai"),
                vec![by("OpenAI", "claimed"), by("openai", "declared")],
            ),
            (
                claim("OpenAI"),
                Some("Google"),
                vec![by("OpenAI", "claimed")],
            ),
            (
                claim("Google"),
                Some("OPENAI"),
                vec![by("OPENAI", "declared")],
            ),
            (several(), Some("OpenAI"), vec![by("OpenAI", "declared")]),
            (several(), None, vec![]),
            (Some(Fact::Unknown(String::new())), None, vec![]),
            (claim("Google"), Some("OpenRouter"), vec![]),
            (None, None, vec![]),
        ] {
            assert_eq!(proven.excludes(&shown(claimed, declared)), reasons);
        }
    }

    #[test]
    fn the_rule_11_line_never_says_what_served() {
        assert_eq!(
            line(&Err("why")),
            "Rule 11: producer lab unproven (why); nothing is marked safe"
        );
        let proven = Proven {
            seat: "maker".to_owned(),
            model: "Opus 5.5".to_owned(),
            lab: "Anthropic",
        };
        let said = line(&Ok(proven));
        assert!(said.ends_with("Gate needs pane confirmation."), "{said}");
        assert!(!said.contains("served"), "{said}");
    }
}
