//! Assembling the identity v2 roster block.
//!
//! The core side of `_meta-init`: given the seats a launch resolved, render the
//! `schema=2` + `seat.<slot>` + `profile.<slot>` + `client.<slot>` +
//! `harness_session.<slot>` + `agent_bin.<slot>` + `config_home.<slot>` +
//! `config_home_base.<slot>` + `work_dir.<slot>` lines that
//! [`crate::meta::init`] publishes in one rename. `client.<slot>` is written
//! only when the launch honored a `profile@client` selection; its absence
//! means no override was recorded. `work_dir.<slot>` is written only when the
//! seat recorded an explicit target; its absence inherits the session dir.
//! `agent.<slot>` is never written, and never read into a seat: a v1 meta is a
//! session to start over from, not one to migrate.

use crate::meta::{Anomaly, Meta};

/// Whether the seat at `slot` is one of the lead pair: the main seat, and
/// worker.0 in a lead-pair layout.
pub(crate) fn in_lead_pair(slot: &str, lead_pair: bool) -> bool {
    slot == "main" || (lead_pair && slot == "worker.0")
}

/// One seat's identity rows, ready to render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatLines {
    /// `main` / `worker.<n>` / `spawned.<n>`.
    pub slot: String,
    /// The agent's name — its v2 identity.
    pub name: String,
    /// The execution profile.
    pub profile: String,
    /// The recorded client override, where the launch honored one.
    pub client: Option<String>,
    /// The recorded binary, where the meta carries one.
    pub binary: Option<String>,
    /// The captured harness session id, where the meta carries one.
    pub harness_session: Option<String>,
    /// The canonical config-home row, where this seat has started before.
    pub config_home: Option<String>,
    /// The canonical effective `HOME` paired with an implicit config home.
    pub config_home_base: Option<String>,
    /// The seat's explicit working directory, where one was recorded.
    pub work_dir: Option<String>,
}

/// Render the v2 roster block for `seats`, in the order given.
#[must_use]
pub fn render(seats: &[SeatLines]) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("schema=2\n");
    for seat in seats {
        // `writeln!` into a String is infallible; the results are consumed to
        // satisfy `-D warnings` without an `unwrap` on the capability boundary.
        let _ = writeln!(out, "seat.{}={}", seat.slot, seat.name);
        let _ = writeln!(out, "profile.{}={}", seat.slot, seat.profile);
        if let Some(client) = &seat.client {
            let _ = writeln!(out, "client.{}={}", seat.slot, client);
        }
        if let Some(binary) = &seat.binary {
            let _ = writeln!(out, "agent_bin.{}={}", seat.slot, binary);
        }
        if let Some(session) = &seat.harness_session {
            let _ = writeln!(out, "harness_session.{}={}", seat.slot, session);
        }
        if let Some(home) = &seat.config_home {
            let _ = writeln!(out, "config_home.{}={}", seat.slot, home);
        }
        if let Some(base) = &seat.config_home_base {
            let _ = writeln!(out, "config_home_base.{}={}", seat.slot, base);
        }
        if let Some(dir) = &seat.work_dir {
            let _ = writeln!(out, "work_dir.{}={}", seat.slot, dir);
        }
    }
    out
}

/// Whether an anomaly makes the ROSTER itself untrustworthy, at the provenance
/// grain:
pub(crate) fn roster_doubting(a: &Anomaly) -> bool {
    const IDENTITY_PREFIXES: [&str; 8] = [
        "agent.",
        "agent_bin.",
        "seat.",
        "profile.",
        "client.",
        "harness_session.",
        "config_home.",
        "config_home_base.",
    ];
    // `work_dir.<slot>` rows are NEVER identity doubt: a seat dir is not an
    // identity, and the resolver owns its verdict. Doubting here would refuse
    // a resume in preflight with a generic reason, before the rebuild could
    // refuse with the shared restore-or-retire wording.
    match a {
        Anomaly::LegacyRoster { .. }
        | Anomaly::DuplicateName { .. }
        | Anomaly::InconsistentConfigHome { .. }
        | Anomaly::MalformedLine { .. } => true,
        Anomaly::MalformedRosterEntry { key, .. } => !key.starts_with("work_dir."),
        Anomaly::DuplicateKey { key, .. } | Anomaly::UnknownKey { key, .. } => {
            IDENTITY_PREFIXES.iter().any(|p| key.starts_with(p))
        }
    }
}

/// How the seat rows of a record claim one name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameClaim {
    /// No row carries it.
    Absent,
    /// One seat carries it, and no row of the block is repeated.
    One,
    /// Two seats carry it, or a repeated `seat.<slot>` row lost a name that may be this one.
    Doubted,
}

/// How `meta` claims `name`. The order of the rows never decides: the parser drops every seat of a
/// name it has seen on two seats, and it cannot see the name of a slot it has dropped already.
#[must_use]
pub(crate) fn name_claim(meta: &Meta, name: &str) -> NameClaim {
    let doubted = meta.anomalies().iter().any(|anomaly| match anomaly {
        Anomaly::DuplicateName { name: twice, .. } => twice == name,
        Anomaly::DuplicateKey { key, .. } => key.starts_with("seat."),
        _ => false,
    });
    if doubted {
        NameClaim::Doubted
    } else if meta.roster().iter().any(|entry| entry.name == name) {
        NameClaim::One
    } else {
        NameClaim::Absent
    }
}

#[cfg(test)]
mod tests {
    use super::{NameClaim, SeatLines, name_claim, render};
    use crate::meta::Meta;

    fn seat(
        slot: &str,
        name: &str,
        profile: &str,
        bin: Option<&str>,
        sid: Option<&str>,
    ) -> SeatLines {
        SeatLines {
            slot: slot.to_owned(),
            name: name.to_owned(),
            profile: profile.to_owned(),
            client: None,
            binary: bin.map(ToOwned::to_owned),
            harness_session: sid.map(ToOwned::to_owned),
            config_home: None,
            config_home_base: None,
            work_dir: None,
        }
    }

    #[test]
    fn render_writes_the_v2_block_and_parses_back_to_the_same_seats() {
        let mut seats = [
            seat("main", "lead", "fable5", Some("claude"), Some("e795")),
            seat("worker.0", "colead", "gpt56sol", Some("codex"), None),
        ];
        seats[0].config_home = Some("/accounts/claude".to_owned());
        seats[1].config_home = Some("implicit:/accounts/codex".to_owned());
        seats[1].config_home_base = Some("/people/colead".to_owned());
        let block = render(&seats);
        assert_eq!(
            block,
            "schema=2\n\
             seat.main=lead\nprofile.main=fable5\nagent_bin.main=claude\nharness_session.main=e795\nconfig_home.main=/accounts/claude\n\
             seat.worker.0=colead\nprofile.worker.0=gpt56sol\nagent_bin.worker.0=codex\nconfig_home.worker.0=implicit:/accounts/codex\nconfig_home_base.worker.0=/people/colead\n"
        );
        // The core's own reader reads it back to exactly these seats.
        let meta = Meta::parse(&block);
        assert_eq!(meta.schema(), Some("2"));
        let roster = meta.roster();
        assert_eq!(roster.len(), 2);
        assert_eq!(roster[0].name, "lead");
        assert_eq!(roster[0].profile.as_deref(), Some("fable5"));
        assert_eq!(roster[0].harness_session.as_deref(), Some("e795"));
        assert_eq!(roster[0].binary.as_deref(), Some("claude"));
        assert_eq!(
            roster[0].config_home,
            crate::meta::RecordedConfigHome::Path("/accounts/claude".into())
        );
        assert_eq!(roster[1].name, "colead");
        assert_eq!(roster[1].harness_session, None);
        assert_eq!(
            roster[1].config_home_base,
            crate::meta::RecordedConfigHomeBase::Path("/people/colead".into())
        );
        assert!(meta.anomalies().is_empty());
    }

    #[test]
    fn render_writes_the_client_row_only_when_a_seat_honored_an_override() {
        let mut seats = [seat("main", "lead", "fable5", Some("claude"), None)];
        // No override: the row stays absent, and the block is byte-identical
        // to the pre-client shape.
        assert_eq!(
            render(&seats),
            "schema=2\nseat.main=lead\nprofile.main=fable5\nagent_bin.main=claude\n"
        );
        assert_eq!(
            Meta::parse(&render(&seats)).roster()[0].client,
            crate::meta::RecordedClient::Missing
        );
        // Honored override: the bare profile keeps its row and the client
        // carries its own, directly after it.
        seats[0].client = Some("cc-work".to_owned());
        let block = render(&seats);
        assert_eq!(
            block,
            "schema=2\nseat.main=lead\nprofile.main=fable5\nclient.main=cc-work\nagent_bin.main=claude\n"
        );
        let roster = Meta::parse(&block).roster().to_vec();
        assert_eq!(roster[0].profile.as_deref(), Some("fable5"));
        assert_eq!(
            roster[0].client,
            crate::meta::RecordedClient::Label("cc-work".to_owned())
        );
    }

    #[test]
    fn a_name_is_claimed_once_or_doubted_in_every_row_order() {
        let claim = |text: &str| name_claim(&Meta::parse(text), "a");
        assert_eq!(claim("seat.main=a\nseat.worker.0=b\n"), NameClaim::One);
        assert_eq!(claim("seat.main=b\n"), NameClaim::Absent);
        assert_eq!(claim(""), NameClaim::Absent);
        // Damage that names no seat is not a claim.
        assert_eq!(
            claim("seat.main=a\nprofile.main=p\nprofile.main=q\nbare\n"),
            NameClaim::One
        );
        // Another name on two seats leaves this one whole.
        assert_eq!(
            claim("seat.main=a\nseat.worker.0=b\nseat.worker.1=b\n"),
            NameClaim::One
        );
        for rows in [
            ["seat.main=a\n", "seat.worker.0=a\n", ""],
            ["seat.main=a\n", "seat.worker.0=a\n", "seat.worker.0=b\n"],
            ["seat.main=a\n", "seat.worker.0=b\n", "seat.worker.0=c\n"],
            ["seat.main=a\n", "seat.worker.0=a\n", "seat.worker.0\n"],
            ["seat.main=b\n", "seat.worker.0=a\n", "seat.worker.0=a\n"],
        ] {
            for [x, y, z] in [
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ] {
                let text = [rows[x], rows[y], rows[z]].concat();
                assert_eq!(claim(&text), NameClaim::Doubted, "{text:?}");
            }
        }
    }

    #[test]
    fn a_duplicate_client_key_doubts_the_roster() {
        assert!(super::roster_doubting(
            &crate::meta::Anomaly::DuplicateKey {
                key: "client.main".to_owned(),
                line: 9,
            }
        ));
        assert!(!super::roster_doubting(&crate::meta::Anomaly::UnknownKey {
            key: "telemetry.main".to_owned(),
            line: 9,
        }));
    }

    #[test]
    fn render_writes_the_seat_dir_row_and_parses_back() {
        let mut seats = [seat("main", "lead", "fable5", None, None)];
        seats[0].work_dir = Some("/w/target".to_owned());
        let block = render(&seats);
        assert!(block.contains("work_dir.main=/w/target\n"), "{block}");
        assert_eq!(
            Meta::parse(&block).roster()[0].work_dir,
            crate::meta::RecordedWorkDir::Path("/w/target".into())
        );
        // Absent stays absent: no row, and the block is byte-identical to the
        // pre-seat-dir shape.
        let seats = [seat("main", "lead", "fable5", None, None)];
        let block = render(&seats);
        assert!(!block.contains("work_dir."), "{block}");
        assert_eq!(
            Meta::parse(&block).roster()[0].work_dir,
            crate::meta::RecordedWorkDir::Missing
        );
    }

    #[test]
    fn seat_dir_damage_never_doubts_the_roster() {
        // A seat dir is not an identity: doubting here would refuse a resume
        // in preflight with a generic reason, stealing the resolver's shared
        // restore-or-retire wording. Every damage shape stays non-doubting.
        for anomaly in [
            crate::meta::Anomaly::DuplicateKey {
                key: "work_dir.main".to_owned(),
                line: 9,
            },
            crate::meta::Anomaly::UnknownKey {
                key: "work_dir.main".to_owned(),
                line: 9,
            },
            crate::meta::Anomaly::MalformedRosterEntry {
                key: "work_dir.main".to_owned(),
                line: 9,
            },
        ] {
            assert!(!super::roster_doubting(&anomaly), "{anomaly:?}");
        }
        // Identity rows still doubt exactly as before.
        assert!(super::roster_doubting(
            &crate::meta::Anomaly::MalformedRosterEntry {
                key: "seat.main".to_owned(),
                line: 9,
            }
        ));
    }
}
