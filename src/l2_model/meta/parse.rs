//! The parser of the session meta and every pure reader of it: text, bytes or
//! a parsed `Meta` in, a fact out. Nothing here touches the filesystem, a lock,
//! the journal or a door. The `meta_parse` target exercises the parser.
//! The diagnostic projection also consumes the locations of refused rows.

use std::path::{Path, PathBuf};

use super::{
    ATTEMPTED_KEY, Anomaly, CHAT_STYLE_PREFIX, CLIENT_PREFIX, CONFIG_HOME_BASE_PREFIX,
    CONFIG_HOME_PREFIX, CONTEXT_PREFIX, CORE_KEY, CREATED_KEY, ContextStamp, ContinuationFate,
    ContinuationPhase, EFFORT_SEAT_ROWS, EFFORT_SESSION_ROWS, HARNESS_SESSION_PREFIX,
    HARNESS_SESSION_PRIOR_PREFIX, LAUNCH_ID_PREFIX, LAUNCH_SETTLED_KEY, LAUNCH_TIME_PREFIX,
    LAUNCHED_EFFORT_PREFIX, LAUNCHED_MODEL_PREFIX, LAUNCHED_PREFIX, Launched, Meta, MetaAgentRole,
    Metadata, OBSERVED_EFFORT_PIN_PREFIX, OBSERVED_EFFORT_PREFIX, OBSERVED_FAMILY,
    OBSERVED_MODEL_PIN_PREFIX, OBSERVED_MODEL_PREFIX, ObservedPair, PRIOR_MAX, PRIOR_TAG,
    PRIOR_TOOL_MAX, PROFILE_PREFIX, PendingRow, Prior, RESEAT_CONTINUATION, RESEAT_ORIGIN,
    ROSTER_BIN_PREFIX, ROSTER_PREFIX, RecordedClient, RecordedConfigHome, RecordedConfigHomeBase,
    RecordedWorkDir, ReseatContinuation, RosterEntry, Rows, SCHEMA_KEY, SEAT_CONFIG_FILE,
    SEAT_PREFIX, SEAT_WORK_DIR_CONTROL, SEAT_WORK_DIR_DUPLICATED, SEAT_WORK_DIR_EMPTY,
    SEAT_WORK_DIR_NO_VALUE, SEAT_WORK_DIR_NON_UTF8, SEAT_WORK_DIR_PREFIX, SEAT_WORK_DIR_RELATIVE,
    SERVER_KEY, SERVER_KIND_KEY, STARTED_KEY, STEER_CHECK, STEER_CHECK_PREFIX, STEER_FAMILY,
    STEER_OFF_PREFIX, STEER_OFF_START_PREFIX, STEER_START_PREFIX, SeatProvenance, SeatTarget,
    Selector, ServerSelector, SlotClaim, TIER_PREFIX, Tier, VERSION_PREFIX, VERSION_START_PREFIX,
    VOICE_PREFIX,
};

impl RecordedWorkDir {
    pub(crate) fn parse(value: &str) -> Self {
        if value.is_empty() {
            Self::Invalid(SEAT_WORK_DIR_EMPTY)
        } else if !Path::new(value).is_absolute() {
            Self::Invalid(SEAT_WORK_DIR_RELATIVE)
        } else if value.chars().any(char::is_control) {
            Self::Invalid(SEAT_WORK_DIR_CONTROL)
        } else {
            Self::Path(PathBuf::from(value))
        }
    }
}

impl RecordedConfigHome {
    /// The value emitted when this state belongs in a meta row.
    #[must_use]
    pub fn record_value(&self) -> Option<String> {
        match self {
            Self::Missing | Self::Invalid => None,
            Self::Path(path) => Some(path.display().to_string()),
            Self::Implicit(path) => Some(format!("implicit:{}", path.display())),
            Self::Absent => Some("absent".to_owned()),
            Self::Unknown => Some("unknown".to_owned()),
        }
    }

    pub(crate) fn parse(value: &str) -> Self {
        if value == "absent" {
            Self::Absent
        } else if value == "unknown" {
            Self::Unknown
        } else if let Some(path) = value.strip_prefix("implicit:")
            && Path::new(path).is_absolute()
            && !path.chars().any(char::is_control)
        {
            Self::Implicit(PathBuf::from(path))
        } else if Path::new(value).is_absolute() && !value.chars().any(char::is_control) {
            Self::Path(PathBuf::from(value))
        } else {
            Self::Invalid
        }
    }
}

impl RecordedConfigHomeBase {
    /// The value emitted when this state belongs in a meta row.
    #[must_use]
    pub fn record_value(&self) -> Option<String> {
        match self {
            Self::Path(path) => Some(path.display().to_string()),
            Self::Missing | Self::Invalid => None,
        }
    }

    pub(crate) fn parse(value: &str) -> Self {
        if Path::new(value).is_absolute() && !value.chars().any(char::is_control) {
            Self::Path(PathBuf::from(value))
        } else {
            Self::Invalid
        }
    }
}

impl RecordedClient {
    /// The value emitted when this state belongs in a meta row.
    #[must_use]
    pub fn record_value(&self) -> Option<String> {
        match self {
            Self::Label(label) => Some(label.clone()),
            Self::Missing | Self::Invalid => None,
        }
    }

    pub(crate) fn parse(value: &str) -> Self {
        if crate::config::is_agent_name(value) {
            Self::Label(value.to_owned())
        } else {
            Self::Invalid
        }
    }
}

fn append_claim(rows: &mut String, raw: &str) {
    rows.push_str(raw);
    rows.push('\n');
}

/// Resume preserves the first id verbatim. Check the same bytes here and
/// before launch, including a CR that the roster parser treats as a line end.
/// Empty legacy ids without that suffix can be assigned on resume.
pub(crate) fn session_id_damage(bytes: &[u8]) -> Option<&'static str> {
    let raw = std::str::from_utf8(first_value(bytes, "session_id")?).ok()?;
    let id = raw.strip_suffix('\r').unwrap_or(raw);
    if !id.is_empty() && crate::archive::canonical_uuid(id).is_empty() {
        Some(crate::damage::BAD_ID)
    } else if raw != id {
        Some(crate::damage::ID_CR)
    } else {
        None
    }
}

/// Locations come from the normal split, including rows that have no entry
/// in the typed roster. A broken row can itself explain a missing partner.
pub(crate) fn diagnosed(bytes: &[u8]) -> (Option<Meta>, crate::damage::Damage) {
    use std::collections::BTreeMap;
    let text = String::from_utf8_lossy(bytes);
    let valid = matches!(text, std::borrow::Cow::Borrowed(_));
    let mut keys = BTreeMap::new();
    let mut errors = BTreeMap::new();
    let mut missing = BTreeMap::new();
    // Lossy text preserves line boundaries for diagnosis. It must never
    // authorize a reader to trust a roster it would otherwise reject.
    if !valid {
        for (index, row) in bytes.split(|byte| *byte == b'\n').enumerate() {
            if std::str::from_utf8(row).is_err() {
                errors.insert(index + 1, crate::damage::ENCODING);
            }
        }
    }
    let meta = Meta::parse_observed(&text, |line, raw, pair| {
        if let Some((key, value)) = pair {
            if let std::collections::btree_map::Entry::Vacant(entry) = keys.entry(key) {
                entry.insert((line, value));
            } else {
                errors
                    .entry(line)
                    .or_insert("the same key as an earlier line");
            }
        } else if !raw.trim().is_empty() {
            errors.entry(line).or_insert("no '=' in this line");
        }
    });
    for anomaly in meta.anomalies() {
        match anomaly {
            Anomaly::DuplicateName { line, .. } => {
                errors
                    .entry(*line)
                    .or_insert("a second seat with this name");
            }
            Anomaly::InconsistentConfigHome { slot } => {
                if let Some((line, _)) = keys
                    .get(format!("{CONFIG_HOME_PREFIX}{slot}").as_str())
                    .or_else(|| keys.get(format!("{CONFIG_HOME_BASE_PREFIX}{slot}").as_str()))
                {
                    missing.insert(*line, "config_home and config_home_base do not match");
                }
            }
            Anomaly::MalformedRosterEntry { line, key }
                if [
                    SEAT_PREFIX,
                    CLIENT_PREFIX,
                    CONFIG_HOME_PREFIX,
                    CONFIG_HOME_BASE_PREFIX,
                    SEAT_WORK_DIR_PREFIX,
                ]
                .iter()
                .any(|prefix| key.starts_with(*prefix)) =>
            {
                errors.entry(*line).or_insert(INVALID);
            }
            _ => {}
        }
    }
    if let Some(&(line, _)) = keys.get("session_id")
        && let Some(reason) = session_id_damage(bytes)
    {
        errors.entry(line).or_insert(reason);
    }
    check_server(&meta, &keys, &mut errors, &mut missing);
    if errors.is_empty() {
        for (&key, &(line, _)) in &keys {
            let (slot, partner, reason) = if let Some(slot) = key.strip_prefix(SEAT_PREFIX) {
                (slot, PROFILE_PREFIX, "this seat has no profile row")
            } else if let Some(slot) = key.strip_prefix(PROFILE_PREFIX) {
                (slot, SEAT_PREFIX, "this profile has no seat row")
            } else {
                continue;
            };
            if !keys.contains_key(format!("{ROSTER_PREFIX}{slot}").as_str())
                && !keys.contains_key(format!("{partner}{slot}").as_str())
            {
                missing.insert(line, reason);
            }
        }
        errors = missing;
    }
    let mut damage = crate::damage::Damage::default();
    for (line, reason) in errors {
        damage.note(line, reason);
    }
    (valid.then_some(meta), damage)
}

const INVALID: &str = "the value is not valid for this key";

fn check_server(
    meta: &Meta,
    keys: &std::collections::BTreeMap<&str, (usize, &str)>,
    errors: &mut std::collections::BTreeMap<usize, &'static str>,
    missing: &mut std::collections::BTreeMap<usize, &'static str>,
) {
    let value = keys.get(SERVER_KEY).copied();
    let Some(&(line, kind)) = keys.get(SERVER_KIND_KEY) else {
        if let Some((at, path)) = value
            && Path::new(path).is_absolute()
        {
            missing.insert(at, "this path has no tmux_server_kind row");
        }
        return;
    };
    if !matches!(kind, "name" | "socket") {
        if !kind.is_empty() || value.is_some_and(|(_, server)| !server.is_empty()) {
            errors
                .entry(line)
                .or_insert("tmux_server_kind is neither name nor socket");
        }
    } else if let Some((at, _)) = value {
        if !meta.server_duplicated && meta.server_selector() == ServerSelector::Ambiguous {
            errors.entry(at).or_insert(INVALID);
        }
    } else {
        missing.insert(line, "this kind has no tmux_server row");
    }
}

impl Meta {
    /// Parse meta text.
    ///
    /// ```
    /// let meta = ae::meta::Meta::parse("mode=local\nwork_dir=/tmp/x\n");
    /// assert_eq!(meta.mode(), Some("local"));
    /// assert!(meta.anomalies().is_empty());
    /// ```
    #[must_use]
    pub fn parse(text: &str) -> Self {
        Self::parse_observed(text, |_, _, _| {})
    }

    /// Keep physical locations for diagnostics before duplicate keys are discarded.
    fn parse_observed<'a>(
        text: &'a str,
        mut observe: impl FnMut(usize, &'a str, Option<(&'a str, &'a str)>),
    ) -> Self {
        let (role, seat_overlay) = role_and_overlay(text.as_bytes());
        let mut meta = Self {
            role,
            seat_overlay,
            ..Self::default()
        };
        let mut seen: Vec<String> = Vec::new();
        for (index, raw) in text.split('\n').enumerate() {
            let line = index + 1;
            let fields = raw.strip_suffix('\r').unwrap_or(raw).split_once('=');
            observe(line, raw, fields);
            // The effort family is its reader's, RAW: a CR is that reader's to judge.
            if raw.starts_with(crate::effort::META_PREFIX) {
                meta.effort_rows.push(raw.to_owned());
                continue;
            }
            // So is the observed family, CR included, for its one reader.
            let claimed = raw_key(raw.as_bytes());
            if OBSERVED_FAMILY
                .iter()
                .any(|prefix| claimed.starts_with(prefix.as_bytes()))
            {
                append_claim(&mut meta.observed_raw, raw);
            }
            // The version row and the start that measured it are their reader's,
            // RAW, as the observed family is.
            if claimed.starts_with(VERSION_PREFIX.as_bytes())
                || claimed.starts_with(VERSION_START_PREFIX.as_bytes())
            {
                append_claim(&mut meta.version_raw, raw);
            }
            if claimed.starts_with(b"slim.") {
                append_claim(&mut meta.slim_raw, raw);
                continue;
            }
            // The tier row is its reader's, RAW: a duplicate or a bad value is
            // that reader's refusal, never a silent pick.
            if claimed.starts_with(TIER_PREFIX.as_bytes()) {
                append_claim(&mut meta.tier_raw, raw);
            }
            // One trailing carriage return is line ENDING, not value: a CRLF
            // meta would otherwise put an invisible byte on the end of a path.
            let raw = raw.strip_suffix('\r').unwrap_or(raw);
            if raw.is_empty() {
                continue;
            }
            // Split on the FIRST equals.
            let Some((key, value)) = fields else {
                // A bare `agent.main` / `seat.main` is still a CLAIM on the
                // slot, so it is noted before the line is refused.
                meta.note_claim(raw, line, false);
                // A bare `context.<slot>` is a damaged claim on that seat's
                // stamp, in either order with a valid row; the MalformedLine
                // below stays.
                if raw
                    .strip_prefix(CONTEXT_PREFIX)
                    .is_some_and(|slot| !slot.is_empty())
                {
                    meta.context_stamps.push((raw.to_owned(), String::new()));
                }
                // A bare seat-dir row reports ONLY its keyed verdict (which
                // the resolver owns): a second MalformedLine anomaly would
                // doubt the roster in preflight and steal the shared wording.
                let bare_work_dir = raw.strip_prefix(SEAT_WORK_DIR_PREFIX).is_some();
                let metadata = raw
                    .strip_prefix(CONFIG_HOME_PREFIX)
                    .map(|slot| (Metadata::ConfigHome, slot))
                    .or_else(|| {
                        raw.strip_prefix(CONFIG_HOME_BASE_PREFIX)
                            .map(|slot| (Metadata::ConfigHomeBase, slot))
                    })
                    .or_else(|| {
                        raw.strip_prefix(CLIENT_PREFIX)
                            .map(|slot| (Metadata::Client, slot))
                    })
                    .or_else(|| {
                        raw.strip_prefix(SEAT_WORK_DIR_PREFIX)
                            .map(|slot| (Metadata::WorkDir, slot))
                    });
                if let Some((which, slot)) = metadata {
                    let already_seen = seen.iter().any(|previous| previous == raw);
                    if already_seen {
                        meta.invalidate(raw);
                        // A repeated bare seat-dir row reports its duplicate:
                        // MalformedLine is suppressed for this family, so
                        // without this the invalidation would be silent.
                        // DuplicateKey on `work_dir.` never doubts the
                        // roster — the resolver still owns the verdict.
                        if bare_work_dir {
                            meta.anomalies.push(Anomaly::DuplicateKey {
                                key: raw.to_owned(),
                                line,
                            });
                        }
                    } else {
                        seen.push(raw.to_owned());
                        meta.set_metadata(which, slot, raw, "", line, false);
                    }
                }
                if !bare_work_dir {
                    meta.anomalies.push(Anomaly::MalformedLine { line });
                }
                continue;
            };
            // Claims are judged on the raw key, BEFORE the duplicate check and
            // before any value is parsed.
            let already_seen = seen.iter().any(|previous| previous == key);
            meta.note_claim(key, line, already_seen);
            if already_seen {
                // UNCLASSIFIED: nobody has ruled whether the first or the last
                // occurrence wins.
                meta.anomalies.push(Anomaly::DuplicateKey {
                    key: key.to_owned(),
                    line,
                });
                meta.invalidate(key);
                continue;
            }
            seen.push(key.to_owned());
            meta.absorb(key, value, line);
        }
        meta.validate_config_home_pairs();
        meta.raw_session_id_proved = meta
            .session_id()
            .is_some_and(|id| id == super::session_id_of(text.as_bytes()));
        meta
    }

    /// Drop whatever a key contributed, because the meta named it twice and no
    /// row says which time counts.
    fn invalidate(&mut self, key: &str) {
        match key {
            "mode" => self.mode = None,
            "origin" => self.origin = None,
            "work_dir" => self.work_dir = None,
            "goal" => self.goal = None,
            "layout" => self.layout = None,
            "session_id" => self.session_id = None,
            "ae_version" => self.ae_version = None,
            "idle_nudge_secs" => self.idle_nudge_secs = None,
            "done_confirmations" => self.done_confirmations = None,
            CORE_KEY => self.ae_core = None,
            CREATED_KEY => self.created = None,
            STARTED_KEY => self.started = None,
            ATTEMPTED_KEY => self.attempted = None,
            LAUNCH_SETTLED_KEY => self.launch_settled = None,
            crate::migrate::KEY => self.declared_version = None,
            SCHEMA_KEY => self.schema = None,
            // A repeated selector key is AMBIGUOUS, which is a
            // stronger statement than invalidation: the flag survives
            // even if the repeats agreed.
            SERVER_KEY | SERVER_KIND_KEY => self.server_duplicated = true,
            _ => {
                if key.strip_prefix(LAUNCH_TIME_PREFIX).is_some() {
                    self.launch_times.retain(|(recorded, _)| recorded != key);
                } else if key.strip_prefix(LAUNCH_ID_PREFIX).is_some() {
                    self.launch_ids.retain(|(recorded, _)| recorded != key);
                } else if key
                    .strip_prefix(CONTEXT_PREFIX)
                    .is_some_and(|slot| !slot.is_empty())
                {
                    self.context_stamps.retain(|(recorded, _)| recorded != key);
                    self.context_stamps.push((key.to_owned(), String::new()));
                } else if key.strip_prefix(OBSERVED_MODEL_PREFIX).is_some() {
                    self.observed_models.retain(|(recorded, _)| recorded != key);
                } else if key.strip_prefix(OBSERVED_MODEL_PIN_PREFIX).is_some() {
                    self.observed_model_pins
                        .retain(|(recorded, _)| recorded != key);
                } else if let Some(slot) = key.strip_prefix(ROSTER_BIN_PREFIX) {
                    if let Some(entry) = self.roster.iter_mut().find(|e| e.slot == slot) {
                        entry.binary = None;
                    }
                    self.pending_binaries.retain(|(pending, _)| pending != slot);
                } else if let Some(slot) = key.strip_prefix(PROFILE_PREFIX) {
                    if let Some(entry) = self.roster.iter_mut().find(|e| e.slot == slot) {
                        entry.profile = None;
                    }
                    self.mark_metadata_duplicated(key);
                } else if let Some(slot) = key.strip_prefix(HARNESS_SESSION_PREFIX) {
                    if let Some(entry) = self.roster.iter_mut().find(|e| e.slot == slot) {
                        entry.harness_session = None;
                    }
                    self.mark_metadata_duplicated(key);
                } else if key.strip_prefix(HARNESS_SESSION_PRIOR_PREFIX).is_some() {
                    self.harness_session_priors
                        .retain(|(recorded, _)| recorded != key);
                } else if let Some(slot) = key.strip_prefix(CONFIG_HOME_PREFIX) {
                    if let Some(entry) = self.roster.iter_mut().find(|e| e.slot == slot) {
                        entry.config_home = RecordedConfigHome::Invalid;
                    }
                    self.mark_metadata_duplicated(key);
                } else if let Some(slot) = key.strip_prefix(CONFIG_HOME_BASE_PREFIX) {
                    if let Some(entry) = self.roster.iter_mut().find(|e| e.slot == slot) {
                        entry.config_home_base = RecordedConfigHomeBase::Invalid;
                    }
                    self.mark_metadata_duplicated(key);
                } else if let Some(slot) = key.strip_prefix(CLIENT_PREFIX) {
                    if let Some(entry) = self.roster.iter_mut().find(|e| e.slot == slot) {
                        entry.client = RecordedClient::Invalid;
                    }
                    self.mark_metadata_duplicated(key);
                } else if let Some(slot) = key.strip_prefix(SEAT_WORK_DIR_PREFIX) {
                    if let Some(entry) = self.roster.iter_mut().find(|e| e.slot == slot) {
                        entry.work_dir = RecordedWorkDir::Invalid(SEAT_WORK_DIR_DUPLICATED);
                    }
                    self.mark_metadata_duplicated(key);
                } else if let Some(slot) = key.strip_prefix(SEAT_PREFIX) {
                    // A doubly-named slot is a slot whose identity is in doubt,
                    // and agents[] membership is roster-defined —
                    // so it contributes no agent rather than a guessed one.
                    self.roster.retain(|entry| entry.slot != slot);
                }
            }
        }
    }

    fn absorb(&mut self, key: &str, value: &str, line: usize) {
        match key {
            "mode" => self.mode = Some(value.to_owned()),
            "origin" => self.origin = Some(value.to_owned()),
            "work_dir" => self.work_dir = Some(value.to_owned()),
            "goal" => self.goal = Some(value.to_owned()),
            "layout" => self.layout = Some(value.to_owned()),
            "session_id" => self.session_id = Some(crate::archive::canonical_uuid(value)),
            "ae_version" => self.ae_version = Some(value.to_owned()),
            "idle_nudge_secs" => self.idle_nudge_secs = Some(value.to_owned()),
            "done_confirmations" => self.done_confirmations = Some(value.to_owned()),
            CORE_KEY => self.ae_core = Some(value.to_owned()),
            CREATED_KEY => self.created = Some(value.to_owned()),
            STARTED_KEY => self.started = Some(value.to_owned()),
            ATTEMPTED_KEY => self.attempted = Some(value.to_owned()),
            LAUNCH_SETTLED_KEY => self.launch_settled = Some(value.to_owned()),
            crate::migrate::KEY => self.declared_version = Some(value.to_owned()),
            // The selector family is the one exception: these two are read and
            // normalized rather than tolerated-and-ignored.
            SERVER_KEY => self.server_value = Some(value.to_owned()),
            SERVER_KIND_KEY => self.server_kind = Some(value.to_owned()),
            SCHEMA_KEY => self.schema = Some(value.to_owned()),
            _ => {
                if key
                    .strip_prefix(LAUNCH_TIME_PREFIX)
                    .is_some_and(|slot| !slot.is_empty())
                {
                    self.launch_times.push((key.to_owned(), value.to_owned()));
                } else if key
                    .strip_prefix(LAUNCH_ID_PREFIX)
                    .is_some_and(|slot| !slot.is_empty())
                {
                    self.launch_ids.push((key.to_owned(), value.to_owned()));
                } else if key
                    .strip_prefix(CONTEXT_PREFIX)
                    .is_some_and(|slot| !slot.is_empty())
                {
                    self.context_stamps.push((key.to_owned(), value.to_owned()));
                } else if key
                    .strip_prefix(OBSERVED_MODEL_PREFIX)
                    .is_some_and(|slot| !slot.is_empty())
                {
                    self.observed_models
                        .push((key.to_owned(), value.to_owned()));
                } else if key
                    .strip_prefix(OBSERVED_MODEL_PIN_PREFIX)
                    .is_some_and(|slot| !slot.is_empty())
                {
                    self.observed_model_pins
                        .push((key.to_owned(), value.to_owned()));
                } else if let Some(slot) = key.strip_prefix(ROSTER_BIN_PREFIX) {
                    self.set_binary(slot, value);
                } else if let Some(slot) = key.strip_prefix(PROFILE_PREFIX) {
                    self.set_metadata(Metadata::Profile, slot, key, value, line, true);
                } else if let Some(slot) = key.strip_prefix(HARNESS_SESSION_PREFIX) {
                    self.set_metadata(Metadata::HarnessSession, slot, key, value, line, true);
                } else if key.strip_prefix(HARNESS_SESSION_PRIOR_PREFIX).is_some() {
                    // RAW, like the observed-model rows: the accessor is the
                    // one place the list is split and `valid_priors` the one
                    // place it is judged.
                    self.harness_session_priors
                        .push((key.to_owned(), value.to_owned()));
                } else if let Some(slot) = key.strip_prefix(CONFIG_HOME_PREFIX) {
                    self.set_metadata(Metadata::ConfigHome, slot, key, value, line, true);
                } else if let Some(slot) = key.strip_prefix(CONFIG_HOME_BASE_PREFIX) {
                    self.set_metadata(Metadata::ConfigHomeBase, slot, key, value, line, true);
                } else if let Some(slot) = key.strip_prefix(CLIENT_PREFIX) {
                    self.set_metadata(Metadata::Client, slot, key, value, line, true);
                } else if let Some(slot) = key.strip_prefix(SEAT_WORK_DIR_PREFIX) {
                    self.set_metadata(Metadata::WorkDir, slot, key, value, line, true);
                } else if OBSERVED_FAMILY[2..]
                    .iter()
                    .any(|prefix| key.starts_with(prefix))
                {
                    // RAW: `observed_pair` and `launched` are their one reader.
                } else if key.starts_with(VERSION_PREFIX) || key.starts_with(VERSION_START_PREFIX) {
                    // RAW: `tool_version` and `version_proof` are their readers
                    // and judge damage.
                } else if STEER_FAMILY.iter().any(|prefix| key.starts_with(prefix)) {
                    // RAW: the busy-steer launch record beside the release;
                    // `steer_start` and `steer_off` are its readers.
                } else if key.starts_with(super::COMPOSE_PREFIX)
                    || key.starts_with(super::HELD_PREFIX)
                    || key.starts_with(TIER_PREFIX)
                {
                    // RAW: raw_composed_seat and raw_seat_tier judge damage.
                } else if let Some(slot) = key.strip_prefix(ROSTER_PREFIX) {
                    self.note_legacy(slot, line);
                } else if let Some(slot) = key.strip_prefix(SEAT_PREFIX) {
                    // A repeated claim was already refused by `note_claim`.
                    if !self.is_repeated(slot) {
                        self.absorb_seat(key, slot, value, line);
                    }
                } else {
                    // Unclassified: recorded, never interpreted.
                    self.anomalies.push(Anomaly::UnknownKey {
                        key: key.to_owned(),
                        line,
                    });
                }
            }
        }
    }

    /// Record a v1 roster row: it names no seat this ae will serve.
    ///
    /// The row is REPORTED rather than dropped. A silent drop would render a v1
    /// session identically to a healthy one whose roster is empty, and
    /// those are the two facts a reader most needs told apart.
    fn note_legacy(&mut self, slot: &str, line: usize) {
        self.anomalies.push(Anomaly::LegacyRoster {
            slot: slot.to_owned(),
            line,
        });
    }

    /// Identity v2: `seat.<slot>=<name>`.
    fn absorb_seat(&mut self, key: &str, slot: &str, value: &str, line: usize) {
        if value.is_empty() {
            self.anomalies.push(Anomaly::MalformedRosterEntry {
                key: key.to_owned(),
                line,
            });
            return;
        }
        // The name is the identity, so it must be UNIQUE across the roster.
        if self.doubtful_names.iter().any(|n| n == value) {
            self.anomalies.push(Anomaly::DuplicateName {
                name: value.to_owned(),
                line,
            });
            return;
        }
        if self.roster.iter().any(|entry| entry.name == value) {
            self.mark_name_doubtful(value, line);
            return;
        }
        let binary = self.take_pending_binary(slot);
        // Empty metadata is ABSENT metadata: the seat is still an agent.
        let profile = take_pending(&mut self.pending_profiles, slot)
            .and_then(|row| (!row.value.is_empty() && !row.duplicated).then_some(row.value));
        let harness_session = take_pending(&mut self.pending_harness, slot)
            .and_then(|row| (!row.value.is_empty() && !row.duplicated).then_some(row.value));
        let config_home = take_pending(&mut self.pending_config_homes, slot).map_or(
            RecordedConfigHome::Missing,
            |row| {
                if row.duplicated {
                    RecordedConfigHome::Invalid
                } else {
                    RecordedConfigHome::parse(&row.value)
                }
            },
        );
        let config_home_base = take_pending(&mut self.pending_config_home_bases, slot).map_or(
            RecordedConfigHomeBase::Missing,
            |row| {
                if row.duplicated {
                    RecordedConfigHomeBase::Invalid
                } else {
                    RecordedConfigHomeBase::parse(&row.value)
                }
            },
        );
        let client =
            take_pending(&mut self.pending_clients, slot).map_or(RecordedClient::Missing, |row| {
                if row.duplicated {
                    RecordedClient::Invalid
                } else {
                    RecordedClient::parse(&row.value)
                }
            });
        let work_dir = take_pending(&mut self.pending_work_dirs, slot).map_or(
            RecordedWorkDir::Missing,
            |row| {
                if row.duplicated {
                    RecordedWorkDir::Invalid(SEAT_WORK_DIR_DUPLICATED)
                } else if row.has_value {
                    RecordedWorkDir::parse(&row.value)
                } else {
                    RecordedWorkDir::Invalid(SEAT_WORK_DIR_NO_VALUE)
                }
            },
        );
        self.roster.push(RosterEntry {
            slot: slot.to_owned(),
            name: value.to_owned(),
            profile,
            client,
            harness_session,
            config_home,
            config_home_base,
            binary,
            work_dir,
        });
    }

    /// Record a `seat.<slot>` KEY claim, and refuse a repeated one.
    fn note_claim(&mut self, key: &str, line: usize, already_seen: bool) {
        let Some(slot) = key.strip_prefix(SEAT_PREFIX) else {
            return;
        };
        let at = self
            .claims
            .iter()
            .position(|claim| claim.slot == slot)
            .unwrap_or_else(|| {
                self.claims.push(SlotClaim {
                    slot: slot.to_owned(),
                    claims: 0,
                });
                self.claims.len() - 1
            });
        self.claims[at].claims += 1;
        if self.claims[at].claims > 1 {
            self.roster.retain(|entry| entry.slot != slot);
            if !already_seen {
                self.anomalies.push(Anomaly::DuplicateKey {
                    key: key.to_owned(),
                    line,
                });
            }
        }
    }

    /// Flag every open metadata row for `key` value-invalidated, keeping its
    /// provenance.
    fn mark_metadata_duplicated(&mut self, key: &str) {
        for list in [
            &mut self.pending_profiles,
            &mut self.pending_harness,
            &mut self.pending_config_homes,
            &mut self.pending_config_home_bases,
            &mut self.pending_clients,
            &mut self.pending_work_dirs,
        ] {
            for row in list.iter_mut() {
                if row.key == key {
                    row.duplicated = true;
                }
            }
        }
    }

    fn is_repeated(&self, slot: &str) -> bool {
        self.claims
            .iter()
            .any(|claim| claim.slot == slot && claim.claims > 1)
    }

    /// Drop every seat named `name`, record the collision at `line`, and
    /// remember the name so no later seat takes it.
    fn mark_name_doubtful(&mut self, name: &str, line: usize) {
        self.roster.retain(|entry| entry.name != name);
        if !self.doubtful_names.iter().any(|n| n == name) {
            self.doubtful_names.push(name.to_owned());
        }
        self.anomalies.push(Anomaly::DuplicateName {
            name: name.to_owned(),
            line,
        });
    }

    /// Named per-seat metadata: attaches to its seat, or waits for one that has
    /// not been read yet.
    fn set_metadata(
        &mut self,
        which: Metadata,
        slot: &str,
        key: &str,
        value: &str,
        line: usize,
        keyed: bool,
    ) {
        let config_home = (which == Metadata::ConfigHome).then(|| RecordedConfigHome::parse(value));
        let config_home_base =
            (which == Metadata::ConfigHomeBase).then(|| RecordedConfigHomeBase::parse(value));
        let client = (which == Metadata::Client).then(|| RecordedClient::parse(value));
        let work_dir = (which == Metadata::WorkDir).then(|| {
            if keyed {
                RecordedWorkDir::parse(value)
            } else {
                RecordedWorkDir::Invalid(SEAT_WORK_DIR_NO_VALUE)
            }
        });
        if slot.is_empty()
            || config_home
                .as_ref()
                .is_some_and(|value| *value == RecordedConfigHome::Invalid)
            || config_home_base
                .as_ref()
                .is_some_and(|value| *value == RecordedConfigHomeBase::Invalid)
            || client
                .as_ref()
                .is_some_and(|value| *value == RecordedClient::Invalid)
            || work_dir
                .as_ref()
                .is_some_and(|value| matches!(value, RecordedWorkDir::Invalid(_)))
        {
            self.anomalies.push(Anomaly::MalformedRosterEntry {
                key: key.to_owned(),
                line,
            });
        }
        // Ownership FIRST, value second: an empty row on a seat is absent
        // metadata, not a missing seat.
        if let Some(existing) = self.roster.iter_mut().find(|entry| entry.slot == slot) {
            let value = (!value.is_empty()).then(|| value.to_owned());
            match which {
                Metadata::Profile => existing.profile = value,
                Metadata::HarnessSession => existing.harness_session = value,
                Metadata::ConfigHome => {
                    existing.config_home = config_home.unwrap_or(RecordedConfigHome::Invalid);
                }
                Metadata::ConfigHomeBase => {
                    existing.config_home_base =
                        config_home_base.unwrap_or(RecordedConfigHomeBase::Invalid);
                }
                Metadata::Client => {
                    existing.client = client.unwrap_or(RecordedClient::Invalid);
                }
                Metadata::WorkDir => {
                    // Unreachable `None`: `which` is WorkDir, so the verdict
                    // above is `Some`. The fallback fails closed.
                    existing.work_dir =
                        work_dir.unwrap_or(RecordedWorkDir::Invalid(SEAT_WORK_DIR_EMPTY));
                }
            }
            return;
        }
        let row = PendingRow {
            slot: slot.to_owned(),
            value: value.to_owned(),
            key: key.to_owned(),
            line,
            duplicated: false,
            has_value: keyed,
        };
        match which {
            Metadata::Profile => self.pending_profiles.push(row),
            Metadata::HarnessSession => self.pending_harness.push(row),
            Metadata::ConfigHome => self.pending_config_homes.push(row),
            Metadata::ConfigHomeBase => self.pending_config_home_bases.push(row),
            Metadata::Client => self.pending_clients.push(row),
            Metadata::WorkDir => self.pending_work_dirs.push(row),
        }
    }

    /// Only an implicit store has a base, and every implicit store needs one.
    fn validate_config_home_pairs(&mut self) {
        for entry in &mut self.roster {
            let valid = matches!(
                (&entry.config_home, &entry.config_home_base),
                (
                    RecordedConfigHome::Implicit(_),
                    RecordedConfigHomeBase::Path(_)
                ) | (
                    RecordedConfigHome::Missing
                        | RecordedConfigHome::Path(_)
                        | RecordedConfigHome::Absent
                        | RecordedConfigHome::Unknown,
                    RecordedConfigHomeBase::Missing
                )
            );
            if !valid {
                entry.config_home = RecordedConfigHome::Invalid;
                entry.config_home_base = RecordedConfigHomeBase::Invalid;
                self.anomalies.push(Anomaly::InconsistentConfigHome {
                    slot: entry.slot.clone(),
                });
            }
        }
    }

    fn set_binary(&mut self, slot: &str, value: &str) {
        if value.is_empty() {
            return;
        }
        match self.roster.iter_mut().find(|entry| entry.slot == slot) {
            Some(existing) => existing.binary = Some(value.to_owned()),
            None => self
                .pending_binaries
                .push((slot.to_owned(), value.to_owned())),
        }
    }

    fn take_pending_binary(&mut self, slot: &str) -> Option<String> {
        let at = self
            .pending_binaries
            .iter()
            .position(|(pending, _)| pending == slot)?;
        Some(self.pending_binaries.swap_remove(at).1)
    }

    /// The normalized server selector, read side only.
    ///
    /// The row's mapping, transcribed rather than paraphrased:
    ///
    /// | recorded | normalizes to |
    /// |---|---|
    /// | `kind=name` + nonempty value | `positive(name)` |
    /// | `kind=socket` + nonempty ABSOLUTE value | `positive(socket)` |
    /// | `kind=ambiguous` | `ambiguous` |
    /// | kind ABSENT + nonempty value | `positive(name)` (the legacy form) |
    /// | no value and no nonempty kind | `missing` |
    /// | anything else | `ambiguous` |
    ///
    /// "Anything else" is not a catch-all for tidiness — it is the row's
    /// fail-closed rule, and it covers an unknown kind, a typed empty value, a
    /// relative socket path, a present-but-EMPTY kind beside a nonempty value,
    /// and duplicate or conflicting selector keys. An absent kind and an empty
    /// kind are deliberately different answers.
    ///
    /// This is READ normalization. No successor writer may emit this fact until
    /// its encoding is separately ratified, so there is no inverse here.
    ///
    /// ```
    /// use ae::meta::{Meta, Selector, ServerSelector};
    ///
    /// let legacy = Meta::parse("tmux_server=work\n");
    /// assert_eq!(
    ///     legacy.server_selector(),
    ///     ServerSelector::Positive(Selector::Name("work".to_owned()))
    /// );
    /// assert_eq!(Meta::parse("mode=local\n").server_selector(), ServerSelector::Missing);
    /// ```
    #[must_use]
    pub fn server_selector(&self) -> ServerSelector {
        if self.server_duplicated {
            return ServerSelector::Ambiguous;
        }
        let value = self.server_value.as_deref().unwrap_or_default();
        match self.server_kind.as_deref() {
            // Absent kind: the one-key form, which named a server.
            None if !value.is_empty() => ServerSelector::Positive(Selector::Name(value.to_owned())),
            None => ServerSelector::Missing,
            // Present but EMPTY.
            Some("") if value.is_empty() => ServerSelector::Missing,
            Some("name") if !value.is_empty() => {
                ServerSelector::Positive(Selector::Name(value.to_owned()))
            }
            Some("socket") if Path::new(value).is_absolute() => {
                ServerSelector::Positive(Selector::Socket(PathBuf::from(value)))
            }
            // Unknown kind, typed empty value, relative socket, empty kind
            // beside a value, explicit `ambiguous` — all one answer.
            Some(_) => ServerSelector::Ambiguous,
        }
    }

    /// The copy mode the session was started in.
    #[must_use]
    pub fn mode(&self) -> Option<&str> {
        self.mode.as_deref()
    }

    /// Where the session came from.
    #[must_use]
    pub fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    /// The working directory its agents run in.
    #[must_use]
    pub fn work_dir(&self) -> Option<&str> {
        self.work_dir.as_deref()
    }

    /// The session's one-line objective.
    #[must_use]
    pub fn goal(&self) -> Option<&str> {
        self.goal.as_deref()
    }

    /// The pane layout the session was created with (`lead-pair`, `vertical`,
    /// ...), `None` when the meta names none or names it twice.
    #[must_use]
    pub fn layout(&self) -> Option<&str> {
        self.layout.as_deref()
    }

    /// The stable `session_id`, when its one row is a UUID — lowercased, as
    /// [`session_id_in`](super::session_id_in) reads it.
    #[must_use]
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref().filter(|id| !id.is_empty())
    }

    /// The session id when the raw target lookup of `relay --status` also
    /// accepts it. The public parsed id retains its ordinary CRLF handling.
    pub(crate) fn relay_target_id(&self) -> Option<&str> {
        self.session_id().filter(|_| self.raw_session_id_proved)
    }

    /// The orchestrator role proof from the same raw metadata this parse
    /// read, including the state root's required local overlay.
    pub(crate) fn role_in(&self, root: &Path) -> MetaAgentRole {
        match self.role {
            MetaAgentRole::Role
                if !self
                    .seat_overlay
                    .as_deref()
                    .is_some_and(|path| is_seat_overlay(path, root)) =>
            {
                MetaAgentRole::Damaged
            }
            role => role,
        }
    }

    /// The ae version captured in this session's meta for the human list
    /// subline.
    #[must_use]
    pub fn ae_version(&self) -> Option<&str> {
        self.ae_version.as_deref()
    }

    /// The model a seat was positively observed running, when one unique,
    /// well-formed `observed_model.<slot>` row says so.
    ///
    /// An empty, duplicated or malformed row is ABSENT, never a model: a
    /// guessed model here would be written into a launch command.
    #[must_use]
    pub fn observed_model(&self, slot: &str) -> Option<&str> {
        observed_row(&self.observed_models, OBSERVED_MODEL_PREFIX, slot)
    }

    #[must_use]
    pub fn launch_id(&self, slot: &str) -> Option<&str> {
        observed_row(&self.launch_ids, LAUNCH_ID_PREFIX, slot)
    }

    /// What `context.<slot>` says of the seat in `slot`: the context version its
    /// last start handed it. Only a roster slot has one, and only one row that
    /// is a single positive `u32` counts; anything else is [`ContextStamp::Invalid`]
    /// and no row is [`ContextStamp::Absent`].
    #[must_use]
    pub fn context_stamp(&self, slot: &str) -> ContextStamp {
        if !self.roster.iter().any(|entry| entry.slot == slot) {
            return ContextStamp::Absent;
        }
        let key = format!("{CONTEXT_PREFIX}{slot}");
        let mut claims = self.context_stamps.iter().filter(|(row, _)| *row == key);
        match (claims.next(), claims.next()) {
            (None, _) => ContextStamp::Absent,
            (Some((_, value)), None) => match value.parse::<u32>() {
                Ok(version) if version >= 1 && value.bytes().all(|b| b.is_ascii_digit()) => {
                    ContextStamp::Valid(version)
                }
                _ => ContextStamp::Invalid,
            },
            // A seat's stamp is one row: any second claim, bare or not, spoils it.
            (Some(_), Some(_)) => ContextStamp::Invalid,
        }
    }

    /// The profile's own model flag value, recorded beside the observation.
    #[must_use]
    pub fn observed_model_pin(&self, slot: &str) -> Option<&str> {
        observed_row(&self.observed_model_pins, OBSERVED_MODEL_PIN_PREFIX, slot)
    }

    /// The seat's whole observed record, judged by [`observed_pair`].
    #[must_use]
    pub fn observed_record(&self, slot: &str) -> Rows<ObservedPair> {
        observed_pair(self.observed_raw.as_bytes(), slot)
    }

    /// What the seat's last tool start measured of its harness, judged by
    /// [`tool_version`].
    #[must_use]
    pub fn tool_version(&self, slot: &str) -> Rows<crate::toolversion::Seen> {
        tool_version(self.version_raw.as_bytes(), slot)
    }

    /// The seat's service tier, judged by [`raw_seat_tier`].
    ///
    /// # Errors
    ///
    /// The refusal for a present row that is not one sole `fast` or `standard`.
    pub fn tier(&self, slot: &str) -> Result<Option<Tier>, String> {
        raw_seat_tier(self.tier_raw.as_bytes(), slot)
    }

    /// The launch form, refusing every damaged claim.
    ///
    /// # Errors
    ///
    /// Names a damaged or duplicate row.
    pub fn slim(&self, slot: &str) -> Result<Option<super::SlimSeat>, String> {
        raw_seat_slim(self.slim_raw.as_bytes(), slot)
    }

    /// The seat's release with the start that measured it, judged by
    /// [`version_proof`].
    #[must_use]
    pub fn version_proof(&self, slot: &str) -> Rows<super::VersionProof> {
        version_proof(self.version_raw.as_bytes(), slot)
    }

    /// The seat's launch baseline, judged by [`launched`].
    #[must_use]
    pub fn launch_baseline(&self, slot: &str) -> Rows<Launched> {
        launched(self.observed_raw.as_bytes(), slot)
    }

    /// The conversations this seat has ABANDONED, oldest first — the raw
    /// `harness_session_prior.<slot>` list, split on commas. The family is this
    /// parser's own: no unknown-key anomaly, never a doubt against the roster.
    /// The list is RAW — a consumer building a path must judge each element
    /// first ([`prior_parts`] does, and it also says which TOOL owns the
    /// conversation) — and a malformed element is NOT a refusal.
    #[must_use]
    pub fn harness_session_prior(&self, slot: &str) -> Vec<&str> {
        let key = format!("{HARNESS_SESSION_PRIOR_PREFIX}{slot}");
        self.harness_session_priors
            .iter()
            .find(|(recorded, _)| *recorded == key)
            .map(|(_, value)| value.split(',').collect())
            .unwrap_or_default()
    }

    /// The version of the core binary this session's helpers are pinned to.
    #[must_use]
    pub fn ae_core_version(&self) -> Option<&str> {
        self.ae_core.as_deref()
    }

    /// When this session was first created.
    #[must_use]
    pub fn created_epoch(&self) -> Option<i64> {
        positive_epoch(self.created.as_deref())
    }

    /// When this session was most recently launched or resumed.
    #[must_use]
    pub fn started_epoch(&self) -> Option<i64> {
        positive_epoch(self.started.as_deref())
    }

    /// The session's own start: the newest of its record's `started` and a resume's `attempted`.
    /// `launched` is the launch stamp, which a spawn or a relaunch moves too: it counts only when
    /// it is older than the record, the claim that the record followed.
    #[must_use]
    pub fn own_start_epoch(&self, launched: i64) -> i64 {
        let started = self
            .started_epoch()
            .map_or(launched, |started| started.min(launched));
        positive_epoch(self.attempted.as_deref()).map_or(started, |at| started.max(at))
    }

    /// When this resume's launch turns ended, whatever each outcome was.
    /// Absent while they are delivering, after a crash, and on a new session.
    #[must_use]
    pub fn launch_settled_epoch(&self) -> Option<i64> {
        positive_epoch(self.launch_settled.as_deref())
    }

    pub(crate) fn launch_epoch(&self, slot: &str) -> Option<i64> {
        let key = format!("{LAUNCH_TIME_PREFIX}{slot}");
        let mut found = self.launch_times.iter().filter(|(held, _)| held == &key);
        let (_, value) = found.next()?;
        if found.next().is_some() {
            return None;
        }
        positive_epoch(Some(value))
    }

    /// Newest configured-seat launch time, for sessions predating started.
    #[must_use]
    pub fn latest_launch_epoch(&self) -> Option<i64> {
        self.launch_times
            .iter()
            .filter_map(|(key, value)| {
                let slot = key.strip_prefix(LAUNCH_TIME_PREFIX)?;
                if slot == "main" || slot.starts_with("worker.") {
                    positive_epoch(Some(value))
                } else {
                    None
                }
            })
            .max()
    }

    /// The shape this meta declares — see [`crate::migrate`].
    #[must_use]
    pub fn meta_version(&self) -> Option<&str> {
        self.declared_version.as_deref()
    }

    /// The roster, in the order the meta lists its `agent.<slot>`
    /// keys.
    #[must_use]
    pub fn roster(&self) -> &[RosterEntry] {
        &self.roster
    }

    /// The raw `schema=` value the writer recorded, if any.
    #[must_use]
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// The inputs the ONE [`resolve_idle_nudge_secs`] resolver classifies: the
    /// RAW row (kept even when the value is unusable) and whether the meta
    /// named it twice. Resolving is deliberately NOT done here — the watchdog
    /// and the read surfaces must judge the same row by the same function.
    #[must_use]
    pub fn idle_nudge_pin(&self) -> (Option<&str>, bool) {
        let doubled = self.anomalies.iter().any(|anomaly| {
            matches!(anomaly, Anomaly::DuplicateKey { key, .. } if key == "idle_nudge_secs")
        });
        (self.idle_nudge_secs.as_deref(), doubled)
    }

    #[must_use]
    pub fn done_confirmations_pin(&self) -> (Option<&str>, bool) {
        let doubled = self.anomalies.iter().any(
            |anomaly| matches!(anomaly, Anomaly::DuplicateKey { key, .. } if key == "done_confirmations"),
        );
        (self.done_confirmations.as_deref(), doubled)
    }

    /// Everything this reader met and is not authorised to interpret.
    #[must_use]
    pub fn anomalies(&self) -> &[Anomaly] {
        &self.anomalies
    }

    /// The seat's `effort.<slot>` record, as its one reader judges it.
    #[must_use]
    pub fn effort(&self, slot: &str) -> crate::effort::Stored {
        let mut rows = String::new();
        for row in &self.effort_rows {
            rows.push_str(row);
            rows.push('\n');
        }
        crate::effort::stored(rows.as_bytes(), slot)
    }
}

/// A persisted epoch that can produce a meaningful age.
fn positive_epoch(value: Option<&str>) -> Option<i64> {
    value?.parse::<i64>().ok().filter(|epoch| *epoch > 0)
}

/// Remove and return the row pending for `slot`, if any.
fn take_pending(pending: &mut Vec<PendingRow>, slot: &str) -> Option<PendingRow> {
    let at = pending.iter().position(|row| row.slot == slot)?;
    Some(pending.swap_remove(at))
}

/// The record-side check for a seat-dir value: the same absolute/control-free
/// rule the parser judges, refused with the shared wording before any write.
pub(crate) fn checked_seat_work_dir(slot: &str, value: &str) -> Result<String, String> {
    match RecordedWorkDir::parse(value) {
        RecordedWorkDir::Path(path) => Ok(path.display().to_string()),
        RecordedWorkDir::Invalid(detail) => Err(seat_work_dir_refusal(slot, detail)),
        // `parse` judges a PRESENT value; only absence is Missing.
        RecordedWorkDir::Missing => Err(seat_work_dir_refusal(slot, SEAT_WORK_DIR_EMPTY)),
    }
}

/// The ONE wording for a present-but-unusable seat-dir row, with the defect
/// the evidence named. Operational consumers propagate it verbatim.
pub(super) fn seat_work_dir_refusal(slot: &str, detail: &str) -> String {
    format!(
        "work_dir.{slot} is present but unusable ({detail}) — \
         restore the recorded path or retire the seat."
    )
}

/// The directory a seat starts in: its recorded `work_dir.<slot>`, or the
/// session default when no row is recorded.
///
/// The ONE judge of a seat-dir row. Absence inherits, a recorded path is
/// returned verbatim, and a present-but-unusable row refuses with the reason
/// every operational consumer propagates. Recovery surfaces (retire, end)
/// never call this — they read the row for audit and are never blocked by it.
/// Absence means a KNOWN seat with no row: an unknown slot refuses, because a
/// typoed slot silently inheriting the session dir is the wrong-repo hazard.
///
/// # Errors
///
/// The shared refusal when the slot's row is present but unusable, or the
/// slot names no recorded seat at all.
pub fn resolve_seat_dir(meta: &Meta, slot: &str) -> Result<String, String> {
    let entry = seat_entry(meta, slot)?;
    match &entry.work_dir {
        RecordedWorkDir::Missing => Ok(meta.work_dir().unwrap_or(".").to_owned()),
        RecordedWorkDir::Path(path) => Ok(path.display().to_string()),
        RecordedWorkDir::Invalid(detail) => Err(seat_work_dir_refusal(slot, detail)),
    }
}

/// The roster row a seat-dir judgment reads — one finder, one unknown-slot
/// wording, shared by the string and the typed resolvers.
fn seat_entry<'a>(meta: &'a Meta, slot: &str) -> Result<&'a RosterEntry, String> {
    meta.roster()
        .iter()
        .find(|entry| entry.slot == slot)
        .ok_or_else(|| {
            format!(
                "no seat is recorded for slot '{slot}' — refusing a directory for an unknown seat."
            )
        })
}

/// Pure selection: a recorded canonical path wins with [`SeatProvenance::Explicit`];
/// absence inherits the session canonical with [`SeatProvenance::Inherited`].
/// No filesystem touch — the caller strict-checks both inputs through the
/// door, and the fuzz lane drives this against synthetic roots.
#[must_use]
pub fn select_seat_target(
    recorded_canonical: Option<PathBuf>,
    session_canonical: PathBuf,
) -> SeatTarget {
    match recorded_canonical {
        Some(canonical) => SeatTarget {
            canonical,
            provenance: SeatProvenance::Explicit,
        },
        None => SeatTarget {
            canonical: session_canonical,
            provenance: SeatProvenance::Inherited,
        },
    }
}

/// Pure containment: is `target` at-or-under `root`, by path COMPONENTS of
/// canonical forms — never string prefix, so `…/ae2` never matches `…/ae` and
/// no `..` survives to climb out. Both inputs must already be canonical; the
/// door proves that, this proves the nesting. No filesystem touch.
#[must_use]
pub fn contained_in(canonical_target: &Path, canonical_root: &Path) -> bool {
    let target: Vec<_> = canonical_target.components().collect();
    let root: Vec<_> = canonical_root.components().collect();
    target.len() >= root.len() && target[..root.len()] == root[..]
}

/// Typed resolve: the [`SeatTarget`] a seat starts from — recorded canonical
/// with `Explicit`, caller-supplied session canonical with `Inherited`. Pure
/// over the parse; the unknown-slot and unusable-row refusals are the shared
/// [`resolve_seat_dir`] wordings, and the strict door owns every filesystem
/// proof underneath, at record and again at each use.
///
/// # Errors
///
/// The shared refusal when the slot names no recorded seat or its row is
/// present but unusable.
pub fn resolve_seat_target(
    meta: &Meta,
    slot: &str,
    session_canonical: PathBuf,
) -> Result<SeatTarget, String> {
    let entry = seat_entry(meta, slot)?;
    match &entry.work_dir {
        RecordedWorkDir::Missing => Ok(select_seat_target(None, session_canonical)),
        RecordedWorkDir::Path(path) => {
            Ok(select_seat_target(Some(path.clone()), session_canonical))
        }
        RecordedWorkDir::Invalid(detail) => Err(seat_work_dir_refusal(slot, detail)),
    }
}

/// The PURE explicit-row selector: what a seat's `work_dir.<slot>` row says,
/// with no inheritance fallback. Missing is a refusal — the explicit JIT
/// must never start a seat whose target was never recorded — Invalid carries
/// its owned reason, and Path carries the value for the strict door to
/// re-prove. Pure over the parse: no filesystem touch, so the `meta_parse`
/// fuzz target drives this for fixed slots.
///
/// # Errors
///
/// The honest no-row refusal, the shared row refusal for a present but
/// unusable row, or the unknown-seat refusal.
pub fn explicit_seat_row(meta: &Meta, slot: &str) -> Result<PathBuf, String> {
    let entry = seat_entry(meta, slot)?;
    match &entry.work_dir {
        RecordedWorkDir::Missing => Err(format!(
            "no work_dir.{slot} row is recorded — the seat has no explicit target."
        )),
        RecordedWorkDir::Path(path) => Ok(path.clone()),
        RecordedWorkDir::Invalid(detail) => Err(seat_work_dir_refusal(slot, detail)),
    }
}

/// The validated `work_dir.<slot>` row in raw meta bytes, for a rebuild that
/// must judge the row BEFORE trusting a parse: `sole_value` answers `None`
/// for a duplicate, an empty value and a lossy read alike, and any of those
/// silently becoming absence would inherit the session dir (the wrong-repo
/// hazard). So: no row is `Ok(None)`, one good row is carried, and anything
/// else refuses with the shared wording — including a bare row, which the
/// byte scan sees as a line without `=`.
///
/// # Errors
///
/// The shared refusal when the slot's row is present but unusable.
pub fn raw_seat_work_dir(bytes: &[u8], slot: &str) -> Result<Option<String>, String> {
    let key = format!("{SEAT_WORK_DIR_PREFIX}{slot}");
    let mut valued: Option<&[u8]> = None;
    let mut seen = 0u32;
    for line in bytes.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let bare = line == key.as_bytes();
        if bare {
            seen += 1;
            continue;
        }
        let Some(value) = line
            .strip_prefix(key.as_bytes())
            .and_then(|rest| rest.strip_prefix(b"="))
        else {
            continue;
        };
        seen += 1;
        valued = Some(value);
    }
    if seen == 0 {
        return Ok(None);
    }
    if seen > 1 {
        return Err(seat_work_dir_refusal(slot, SEAT_WORK_DIR_DUPLICATED));
    }
    let Some(value) = valued else {
        return Err(seat_work_dir_refusal(slot, SEAT_WORK_DIR_NO_VALUE));
    };
    let value = std::str::from_utf8(value)
        .map_err(|_| seat_work_dir_refusal(slot, SEAT_WORK_DIR_NON_UTF8))?;
    // The VALUE verdict is the parser's own: one judge, no drift between the
    // byte scan and the parsed read.
    match RecordedWorkDir::parse(value) {
        RecordedWorkDir::Path(_) => Ok(Some(value.to_owned())),
        RecordedWorkDir::Invalid(detail) => Err(seat_work_dir_refusal(slot, detail)),
        // `parse` judges a PRESENT value; only absence is Missing.
        RecordedWorkDir::Missing => Err(seat_work_dir_refusal(slot, SEAT_WORK_DIR_EMPTY)),
    }
}

/// The `tier.<slot>` row in raw meta bytes. No row is `Ok(None)`: the launch
/// adds no tier word. One `fast` or `standard` row is carried. Anything else —
/// a duplicate, a bare row, a value outside the two, CR included — refuses,
/// because a guessed tier either spends credits faster than the owner chose or
/// silently drops the Fast mode the owner asked for.
///
/// ```
/// use ae::meta::{Tier, raw_seat_tier};
///
/// assert_eq!(raw_seat_tier(b"tier.main=fast\n", "main"), Ok(Some(Tier::Fast)));
/// assert_eq!(raw_seat_tier(b"tier.spawned.0=fast\n", "main"), Ok(None));
/// assert!(raw_seat_tier(b"tier.main=sprint\n", "main").is_err());
/// assert!(raw_seat_tier(b"tier.main=fast\ntier.main=fast\n", "main").is_err());
/// ```
///
/// # Errors
///
/// The refusal naming the row, for a present row that is not one sole valid
/// value.
pub fn raw_seat_tier(bytes: &[u8], slot: &str) -> Result<Option<Tier>, String> {
    let lines = tier_claims(bytes, slot);
    let key = format!("{TIER_PREFIX}{slot}");
    let refusal = |why: &str| {
        format!(
            "{key} is damaged ({why}): expected one row `{key}=fast` or `{key}=standard`; fix or remove it in the session meta — refusing to guess the seat's service tier."
        )
    };
    match lines.as_slice() {
        [] => Ok(None),
        [line] => match line.strip_prefix(key.as_bytes()) {
            Some([b'=', value @ ..]) => std::str::from_utf8(value)
                .ok()
                .and_then(Tier::parse)
                .map(Some)
                .ok_or_else(|| refusal("not fast or standard")),
            _ => Err(refusal("no value")),
        },
        _ => Err(refusal("named more than once")),
    }
}

/// Every raw `tier.<slot>` line, bare and valued, CR kept, in order: what a
/// resume carries forward verbatim and what [`raw_seat_tier`] judges.
#[must_use]
pub fn tier_claims<'a>(bytes: &'a [u8], slot: &str) -> Vec<&'a [u8]> {
    slot_claims(bytes, &format!("{TIER_PREFIX}{slot}"))
}

/// Judge the raw form before launch, without reducing repeated claims.
///
/// # Errors
///
/// A damaged claim must never silently become an ordinary start.
pub fn raw_seat_slim(bytes: &[u8], slot: &str) -> Result<Option<super::SlimSeat>, String> {
    let key = format!("slim.{slot}");
    match slim_claims(bytes, slot).as_slice() {
        [] => Some(None),
        [line] => line.strip_prefix(format!("{key}=").as_bytes())
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(super::SlimSeat::parse_row)
            .map(Some),
        _ => None,
    }.ok_or_else(|| format!(
        "{key} is damaged: expected one row {key}=on or {key}=bare with optional +mcp=ID and +skill=ID. Fix or remove it in the session meta"
    ))
}

/// Keep every claim on a resume, even duplicates and bare keys.
#[must_use]
pub fn slim_claims<'a>(bytes: &'a [u8], slot: &str) -> Vec<&'a [u8]> {
    slot_claims(bytes, &format!("slim.{slot}"))
}

fn slot_claims<'a>(bytes: &'a [u8], key: &str) -> Vec<&'a [u8]> {
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| {
            line.strip_prefix(key.as_bytes())
                .is_some_and(|rest| rest.is_empty() || rest.first() == Some(&b'=') || rest == b"\r")
        })
        .collect()
}

/// Every conversation a session meta NAMES, as `(slot, id)` with the id
/// lowercased: one per id in a `harness_session.<slot>` row and one per element
/// of a `harness_session_prior.<slot>` row, in file order.
///
/// RAW on purpose, because the question is whether ANOTHER session claims a
/// conversation, and the parse answers a narrower one: it drops a repeated
/// key and reaches a predecessor row only through a roster slot, so an orphan
/// row or a doubled one would name nothing. Any row of those two families
/// names its ids here, whatever else is wrong with the file. An element is
/// lowercased and then split by [`prior_parts`], tagged or bare, so a hand edit
/// in any case still names its id; anything else names nothing.
///
/// ```
/// use ae::meta::named_conversations;
///
/// let meta = b"harness_session.main=0199c0de-1234-4890-abcd-ef0123456789\r\n\
///              harness_session_prior.worker.3=claude:0199c0de-5678-4890-abcd-ef0123456789,junk\n\
///              goal=0199c0de-9999-4890-abcd-ef0123456789\n";
/// assert_eq!(
///     named_conversations(meta),
///     [
///         ("main".to_owned(), "0199c0de-1234-4890-abcd-ef0123456789".to_owned()),
///         ("worker.3".to_owned(), "0199c0de-5678-4890-abcd-ef0123456789".to_owned()),
///     ]
/// );
/// ```
#[must_use]
pub fn named_conversations(bytes: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(bytes);
    let mut named = Vec::new();
    for row in text.split('\n') {
        let row = row.strip_suffix('\r').unwrap_or(row);
        let Some((key, value)) = row.split_once('=') else {
            continue;
        };
        if let Some(slot) = key.strip_prefix(HARNESS_SESSION_PREFIX) {
            named.extend(named_id(value).map(|id| (slot.to_owned(), id)));
        } else if let Some(slot) = key.strip_prefix(HARNESS_SESSION_PRIOR_PREFIX) {
            named.extend(
                value
                    .split(',')
                    .filter_map(named_id)
                    .map(|id| (slot.to_owned(), id)),
            );
        }
    }
    named
}

/// The conversation id one row element spells, lowercase, if it spells one.
///
/// The element is lowercased BEFORE the split, so a tag or a UUID typed in any
/// case names the same conversation: this answers who might still claim a
/// file, and a hand edit that [`prior_parts`] would refuse is not a release.
fn named_id(element: &str) -> Option<String> {
    let lowered = element.to_ascii_lowercase();
    prior_parts(&lowered).map(|parts| parts.id.to_owned())
}

/// Effective directory + provenance from raw bytes.
///
/// # Errors
///
/// The shared refusal when the slot's row is present but unusable. The
/// session value is read only when no row is present.
pub fn effective_seat_dir(bytes: &[u8], slot: &str) -> Result<(String, SeatProvenance), String> {
    if let Some(row) = raw_seat_work_dir(bytes, slot)? {
        return Ok((row, SeatProvenance::Explicit));
    }
    let raw = first_value(bytes, "work_dir").unwrap_or_default();
    let session = String::from_utf8_lossy(raw).into_owned();
    Ok((session, SeatProvenance::Inherited))
}

/// Token proof only for explicit rows; inherited seats keep their cwd chains.
#[must_use]
pub fn explicit_token_only(provenance: SeatProvenance) -> bool {
    provenance == SeatProvenance::Explicit
}

/// The value of the FIRST `<key>=` record — `grep "^<key>=" | head -1 |
/// cut -d= -f2-`: records are `\n`-separated (an unterminated last one
/// counts), the key must be followed by `=` exactly, and everything after
/// that first `=` is the value, bytes verbatim — a trailing CR included, as it
/// is to grep.
///
/// ```
/// use ae::meta::first_value;
///
/// let text = b"goal=a=b\r\ngoals=no\ngoal=second\nmode=local";
/// assert_eq!(first_value(text, "goal"), Some(b"a=b\r".as_slice()));
/// assert_eq!(first_value(text, "mode"), Some(b"local".as_slice()));
/// assert_eq!(first_value(text, "goa"), None);
/// assert_eq!(first_value(b"goal=\n", "goal"), Some(b"".as_slice()));
/// ```
#[must_use]
pub fn first_value<'a>(text: &'a [u8], key: &str) -> Option<&'a [u8]> {
    text.split(|byte| *byte == b'\n').find_map(|line| {
        line.strip_prefix(key.as_bytes())
            .and_then(|rest| rest.strip_prefix(b"="))
    })
}

/// The value of `key` when the meta names it EXACTLY ONCE, or `None`.
#[must_use]
pub fn sole_value<'a>(text: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut found = None;
    for line in text.split(|byte| *byte == b'\n') {
        let Some(value) = line
            .strip_prefix(key.as_bytes())
            .and_then(|rest| rest.strip_prefix(b"="))
        else {
            continue;
        };
        if found.is_some() {
            return None; // named twice: the record does not say one thing
        }
        found = Some(value);
    }
    found
}

/// The ONE `idle_nudge_secs` resolver, judged by the watchdog's own refusal
/// rule so both surfaces answer with one number:
///
/// - no row at all → `Some(fallback)` (the caller's documented default);
/// - exactly one usable row → `Some(pinned)`;
/// - a DOUBLED row, or a value that is not an unsigned integer → `None`.
///
/// `None` FAILS CLOSED. The watchdog refuses to start on it; the read side
/// claims NO ceiling (no `waiting-agent` escalation) and names the gap rather
/// than inventing the default, because a surface that invents a cadence can
/// disagree with the pane about a human claim.
#[must_use]
pub fn resolve_idle_nudge_secs(
    recorded: Option<&str>,
    doubled: bool,
    fallback: u64,
) -> Option<u64> {
    if doubled {
        return None;
    }
    match recorded {
        None => Some(fallback),
        Some(raw) => raw.parse::<u64>().ok(),
    }
}

/// Resolve the bounded done-confirmation count. Unlike idle cadence, bad input
/// deliberately falls back and returns the one launch note to print.
#[must_use]
pub fn resolve_done_confirmations(
    recorded: Option<&str>,
    doubled: bool,
    fallback: u8,
) -> (u8, Option<String>) {
    let parsed = (!doubled)
        .then(|| recorded?.parse::<u8>().ok())
        .flatten()
        .filter(|n| *n <= 9);
    match (recorded, parsed) {
        (None, _) => (fallback, None),
        (_, Some(value)) => (value, None),
        _ => (
            fallback,
            Some("done_confirmations ignored; using default 2".to_owned()),
        ),
    }
}

/// One observed-model row, validated. Duplicates were dropped by the reader,
/// so a remaining row is unique; a value that fails the row grammar reads as
/// absent.
fn observed_row<'a>(rows: &'a [(String, String)], prefix: &str, slot: &str) -> Option<&'a str> {
    let key = format!("{prefix}{slot}");
    let (_, value) = rows.iter().find(|(recorded, _)| *recorded == key)?;
    is_observed_row_value(value).then_some(value.as_str())
}

/// The bounded value grammar both observed-model rows share, on the writer and
/// the reader: nonempty, at most 256 bytes, no control bytes and no U+FFFD,
/// which is what a lossy read makes of a byte that was not UTF-8. A model
/// reaches a launch command, so a value that fails this is never a model.
#[must_use]
pub(super) fn is_observed_row_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value
            .chars()
            .any(|c| c.is_control() || c == char::REPLACEMENT_CHARACTER)
}

/// Whether `tool` may be written as a predecessor's tag.
///
/// A BASENAME grammar, deliberately narrow: the tag is never a path component
/// (every consumer uses it to pick a tool, and the id alone builds the
/// filename) but a row that cannot even look like a path is one fewer thing to
/// argue about. A recorded binary that fails this is not tagged at all — see
/// [`prior_element`] — so the writer can never author a row its own reader
/// drops.
#[must_use]
fn is_prior_tool(tool: &str) -> bool {
    !tool.is_empty()
        && tool.len() <= PRIOR_TOOL_MAX
        && tool
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Split one raw predecessor element. `None` means the element is unusable.
///
/// ```ignore
/// assert_eq!(prior_parts("codex:11111111-1111-4111-8111-111111111111")?.tool, Some("codex"));
/// assert_eq!(prior_parts("11111111-1111-4111-8111-111111111111")?.tool, None);
/// ```
#[must_use]
pub fn prior_parts(element: &str) -> Option<Prior<'_>> {
    let uuid = crate::archive::is_canonical_uuid;
    match element.split_once(PRIOR_TAG) {
        // Split at the FIRST tag byte, and the tool grammar admits none of its
        // own, so one element can never split two ways.
        Some((tool, id)) => (is_prior_tool(tool) && (uuid(id) || opencode_prior(tool, id)))
            .then_some(Prior {
                tool: Some(tool),
                id,
            }),
        None => uuid(element).then_some(Prior {
            tool: None,
            id: element,
        }),
    }
}

/// Whether `id` is an `OpenCode` session id owned by the tag `tool`: only the
/// exact tag `opencode` can own one, so a bare or wrapper-tagged `ses_` id is
/// never inferred to belong to it.
fn opencode_prior(tool: &str, id: &str) -> bool {
    tool == "opencode" && crate::session_launch::capture::is_opencode_session_id(id)
}

/// One element, written: `tool:id` where `tool` can be tagged, else the bare id.
#[must_use]
fn prior_element(tool: &str, id: &str) -> String {
    if is_prior_tool(tool) {
        format!("{tool}{PRIOR_TAG}{id}")
    } else {
        id.to_owned()
    }
}

/// The predecessor list `raw`, every UNTAGGED element tagged with `tool`.
///
/// `None` means nothing to write: the list is empty, already fully tagged, or
/// carries something this writer cannot judge. A damaged row is LEFT ALONE
/// rather than cleared — a migration may not destroy what it does not
/// understand, and every reader judges the row element by element anyway.
#[must_use]
pub fn priors_tagged(raw: &[&str], tool: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > PRIOR_MAX || !is_prior_tool(tool) {
        return None;
    }
    let parsed: Option<Vec<Prior<'_>>> = raw.iter().copied().map(prior_parts).collect();
    let parsed = parsed?;
    if parsed.iter().all(|prior| prior.tool.is_some()) {
        return None;
    }
    Some(
        parsed
            .iter()
            .map(|prior| prior_element(prior.tool.unwrap_or(tool), prior.id))
            .collect::<Vec<_>>()
            .join(","),
    )
}

/// The predecessor list `raw` with `id` appended, tagged as `tool`'s — oldest
/// first, the oldest evicted once [`PRIOR_MAX`] is exceeded.
///
/// Every element is `tool:uuid`, `opencode:ses_…` or a legacy bare UUID (the
/// grammar [`crate::archive::is_canonical_uuid`] owns), and a list
/// carrying anything unusable is not carried forward: the row restarts from
/// `id` alone rather than refusing, because a hand-edited predecessor list
/// must not make a session unresumable. The kept elements are tagged on the
/// way through, by [`priors_tagged`]'s rule, so one write settles the whole
/// row and no reader is left guessing about a mixture.
/// `None` means `id` itself is unusable; nothing is recorded.
#[must_use]
pub(crate) fn prior_with(raw: &[&str], id: &str, tool: &str) -> Option<String> {
    if !crate::archive::is_canonical_uuid(id) && !opencode_prior(tool, id) {
        return None;
    }
    let mut ids: Vec<String> = if raw.len() <= PRIOR_MAX
        && let Some(parsed) = raw
            .iter()
            .copied()
            .map(prior_parts)
            .collect::<Option<Vec<_>>>()
    {
        parsed
            .iter()
            .map(|prior| prior_element(prior.tool.unwrap_or(tool), prior.id))
            .collect()
    } else {
        Vec::new()
    };
    ids.push(prior_element(tool, id));
    let excess = ids.len().saturating_sub(PRIOR_MAX);
    ids.drain(..excess);
    Some(ids.join(","))
}

/// Whether the continuation owed to `launch` belongs to a REQUESTED move: the
/// origin row names exactly that launch, the role is proved and `launch` is
/// the current main launch. Anything else, damaged or superseded, reads as
/// automatic.
#[must_use]
pub fn requested_continuation(text: &[u8], launch: &str) -> bool {
    meta_agent_role(text) == MetaAgentRole::Role
        && crate::archive::is_canonical_uuid(launch)
        && sole_value(text, "launch_id.main") == Some(launch.as_bytes())
        && sole_value(text, RESEAT_ORIGIN).and_then(|value| value.strip_prefix(b"requested:"))
            == Some(launch.as_bytes())
}

/// Read a continuation only when its grammar, orchestrator role and current
/// main launch all agree. Missing, damaged and superseded rows confer no turn.
#[must_use]
pub fn reseat_continuation(text: &[u8]) -> Option<ReseatContinuation> {
    continuation_record(text).map(|(owed, _)| owed)
}

/// One UTF-8 value, counting a bare key as a claim too.
fn continuation_row<'a>(text: &'a [u8], key: &str) -> Option<&'a str> {
    let mut claims = raw_lines(text).filter(|line| raw_key(line) == key.as_bytes());
    let value = claims.next()?.get(key.len()..)?.strip_prefix(b"=")?;
    if claims.next().is_some() {
        return None;
    }
    std::str::from_utf8(value).ok()
}

impl super::ContinuationCopy {
    const MAX_BYTES: usize = 32 * 1024;

    /// The stores are `config_home` values. JSON keeps a colon or comma in
    /// either path unambiguous. Only the writer's exact spelling is valid.
    pub(super) fn field(&self) -> String {
        use crate::json::Value;
        Value::Arr(vec![
            Value::str(&self.left),
            Value::str(&self.from),
            Value::str(&self.to),
            Value::str(&self.conversation),
        ])
        .render()
    }

    fn parse(field: &str) -> Option<Self> {
        if field.len() > Self::MAX_BYTES {
            return None;
        }
        let crate::json::Value::Arr(items) = crate::json::parse(field).ok()? else {
            return None;
        };
        let [left, from, to, conversation] = items.as_slice() else {
            return None;
        };
        let copy = Self::checked(
            left.as_str()?,
            from.as_str()?,
            to.as_str()?,
            conversation.as_str()?,
        )?;
        (copy.field() == field).then_some(copy)
    }

    fn checked(left: &str, from: &str, to: &str, conversation: &str) -> Option<Self> {
        let profile = match left.split_once('@') {
            Some((name, client)) if crate::config::is_agent_name(client) => name,
            Some(_) => return None,
            None => left,
        };
        let store = |row: &str| match RecordedConfigHome::parse(row) {
            RecordedConfigHome::Path(path) | RecordedConfigHome::Implicit(path) => Some(path),
            _ => None,
        };
        if !crate::config::is_config_key(profile)
            || store(from)? == store(to)?
            || !crate::archive::is_canonical_uuid(conversation)
        {
            return None;
        }
        Some(Self {
            left: left.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
            conversation: conversation.to_owned(),
        })
    }

    /// Read the source before the move replaces the seat's rows.
    pub(super) fn for_move(before: &str, to: &str) -> Option<Self> {
        let text = before.as_bytes();
        let profile = continuation_row(text, "profile.main")
            .filter(|name| crate::config::is_config_key(name))?;
        let meta = Meta::parse(before);
        let seat = meta
            .roster()
            .iter()
            .find(|row| row.slot == crate::watchdog::MAIN_SLOT)?;
        if seat.client == RecordedClient::Invalid {
            return None;
        }
        let left = super::left_ref(profile, &seat.client);
        let from = continuation_row(text, "config_home.main")?;
        let conversation = continuation_row(text, "harness_session.main")?;
        let copy = Self::checked(&left, from, to, conversation)?;
        (copy.field().len() <= Self::MAX_BYTES).then_some(copy)
    }
}

/// An older row carries no copy authority. A damaged fourth field voids
/// the entire obligation, including its right to deliver a turn.
pub(crate) fn continuation_record(
    text: &[u8],
) -> Option<(ReseatContinuation, Option<super::ContinuationCopy>)> {
    if meta_agent_role(text) != MetaAgentRole::Role {
        return None;
    }
    let row = continuation_row(text, RESEAT_CONTINUATION)?;
    let (phase, rest) = row.split_once(':')?;
    let (fate, rest) = rest.split_once(':')?;
    let (launch, copy) = match rest.split_once(':') {
        Some((launch, field)) if fate == "carried" => {
            (launch, Some(super::ContinuationCopy::parse(field)?))
        }
        Some(_) => return None,
        None => (rest, None),
    };
    if !crate::archive::is_canonical_uuid(launch)
        || continuation_row(text, "launch_id.main") != Some(launch)
    {
        return None;
    }
    let owed = ReseatContinuation {
        launch: launch.to_owned(),
        fate: match fate {
            "carried" => ContinuationFate::Carried,
            "kept" => ContinuationFate::Kept,
            _ => return None,
        },
        phase: match phase {
            "owed" => ContinuationPhase::Owed,
            "claimed" => ContinuationPhase::Claimed,
            _ => return None,
        },
    };
    Some((owed, copy))
}

/// Reduce hostile raw metadata to its orchestrator-role claim.
#[must_use]
pub fn meta_agent_role(text: &[u8]) -> MetaAgentRole {
    let key = b"meta_agent";
    let mut claims = 0_u8;
    for line in text.split(|byte| *byte == b'\n') {
        if line == key {
            return MetaAgentRole::Damaged;
        }
        if line
            .strip_prefix(key)
            .is_some_and(|rest| rest.starts_with(b"="))
        {
            claims = claims.saturating_add(1);
            if claims > 1 {
                return MetaAgentRole::Damaged;
            }
        }
    }
    match (claims, sole_value(text, "meta_agent")) {
        (0, None) => MetaAgentRole::Absent,
        (1, Some(b"true")) => MetaAgentRole::Role,
        _ => MetaAgentRole::Damaged,
    }
}

/// Whether `path` is the canonical local overlay owned by the orchestrator
/// seat of state home `home`. A session named `orchestrator` can still be an
/// ordinary project session, so the overlay path—not the session name—decides
/// identity scope.
#[must_use]
pub(crate) fn is_seat_overlay(path: &Path, home: &Path) -> bool {
    path == home.join(SEAT_CONFIG_FILE)
}

/// The seat proof: `meta` records the one orchestrator role claim and, once,
/// state root `root`'s seat overlay as its local config. The role census, the
/// app's proof of the seat and the dispatcher proof decide by this one
/// predicate.
#[must_use]
pub(crate) fn is_seat(meta: &[u8], root: &Path) -> bool {
    meta_agent_role(meta) == MetaAgentRole::Role
        && seat_overlay(meta).is_some_and(|path| is_seat_overlay(&path, root))
}

/// Capture the role and its sole local overlay in the same metadata parse.
fn role_and_overlay(meta: &[u8]) -> (MetaAgentRole, Option<PathBuf>) {
    let role = meta_agent_role(meta);
    let overlay = if role == MetaAgentRole::Role {
        seat_overlay(meta)
    } else {
        None
    };
    (role, overlay)
}

/// The sole local config path as the existing seat proof reads it.
fn seat_overlay(meta: &[u8]) -> Option<PathBuf> {
    sole_value(meta, crate::config::LOCAL_CONFIG_KEY)
        .map(|value| PathBuf::from(String::from_utf8_lossy(value).as_ref()))
}

/// The dispatcher proof, the one function every S1a gate asks: whether the
/// pane `pane`, stamped as slot `slot` and agent `agent` of the session whose
/// meta is `meta`, is the orchestrator seat's own main pane. The session
/// records the one orchestrator role and, once, state root `root`'s seat
/// overlay as its local config; the caller is its `main` slot, held by the
/// recorded main agent, in the pane the meta records as `main_pane`; and the
/// meta carries exactly one non-empty `launch_id.main`. A session that only
/// claims the role, a worker slot, another agent in the main slot, a replaced
/// pane and a seat without a launch id all fail it. `meta` must be valid
/// UTF-8: a lossy reading would prove a different file. Whether the launch id
/// is still the current one is the caller's to compare, by reading it again.
///
/// # Errors
///
/// What failed, as a clause for a refusal.
pub(crate) fn dispatcher_proof(
    meta: &[u8],
    root: &Path,
    slot: &str,
    agent: &str,
    pane: Option<&str>,
) -> Result<(), &'static str> {
    let Ok(text) = std::str::from_utf8(meta) else {
        return Err("caller session meta is not valid UTF-8");
    };
    if meta_agent_role(meta) != MetaAgentRole::Role {
        return Err("caller session is not an orchestrator");
    }
    if !is_seat(meta, root) {
        return Err("caller session claims the orchestrator role without the seat overlay");
    }
    if slot != "main" {
        return Err("caller is not the orchestrator's main seat");
    }
    let recorded = sole_value(meta, "main_pane").filter(|pane| !pane.is_empty());
    if recorded.is_none() || recorded != pane.map(str::as_bytes) {
        return Err("caller pane is not the orchestrator's recorded main pane");
    }
    let parsed = Meta::parse(text);
    let mut mains = parsed.roster().iter().filter(|entry| entry.slot == "main");
    match (mains.next(), mains.next()) {
        (Some(main), None) if main.name == agent => {}
        _ => return Err("caller is not the agent the orchestrator records as main"),
    }
    if parsed.launch_id("main").is_none() {
        return Err("the orchestrator's main seat records no usable launch id");
    }
    Ok(())
}

/// Whether `meta` proves that the current launch of `slot` started with ae's
/// voice settings: one non-empty `launch_id.<slot>` and one `voice.<slot>`
/// row equal to it. A repeated, stale or missing row proves nothing.
#[must_use]
pub(crate) fn voice_proved(meta: &[u8], slot: &str) -> bool {
    let launch = sole_value(meta, &format!("launch_id.{slot}"));
    launch.is_some_and(|id| !id.is_empty())
        && sole_value(meta, &format!("{VOICE_PREFIX}{slot}")) == launch
}

/// The meta's records, `\n`-separated; a final terminator ends the last one
/// rather than starting another.
pub(super) fn raw_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    body.split(|byte| *byte == b'\n')
        .filter(move |_| !bytes.is_empty())
}

/// A raw line's key: before the first `=`, or the whole line less one
/// trailing CR, so a bare claim is keyed too.
pub(super) fn raw_key(line: &[u8]) -> &[u8] {
    let key = line.split(|byte| *byte == b'=').next().unwrap_or_default();
    if key.len() == line.len() {
        key.strip_suffix(b"\r").unwrap_or(key)
    } else {
        key
    }
}

/// Whether a raw line claims `effort.<slot>` by its [`raw_key`].
pub(super) fn claims_effort(line: &[u8], slot: &str) -> bool {
    raw_key(line).strip_prefix(crate::effort::META_PREFIX.as_bytes()) == Some(slot.as_bytes())
}

/// Every raw `effort.<slot>` line, bare and CR included, in order.
pub(crate) fn effort_claims<'a>(bytes: &'a [u8], slot: &str) -> Vec<&'a [u8]> {
    raw_lines(bytes)
        .filter(|line| claims_effort(line, slot))
        .collect()
}

/// Every raw row of `slot`'s identity and account by its [`raw_key`], bare
/// claims and duplicates kept, in order and byte for byte: what a restart
/// publication must find unchanged.
pub(crate) fn effort_identity(bytes: &[u8], slot: &str) -> Vec<Vec<u8>> {
    raw_lines(bytes)
        .filter(|line| {
            let key = raw_key(line);
            EFFORT_SESSION_ROWS.iter().any(|row| key == row.as_bytes())
                || EFFORT_SEAT_ROWS
                    .iter()
                    .any(|row| key.strip_prefix(row.as_bytes()) == Some(slot.as_bytes()))
        })
        .map(<[u8]>::to_vec)
        .collect()
}

/// A retained worker without an execution pane. Even a bare claim holds.
#[must_use]
pub fn composed_held(bytes: &[u8], slot: &str) -> bool {
    let key = format!("{}{slot}", super::HELD_PREFIX);
    raw_lines(bytes).any(|line| raw_key(line) == key.as_bytes())
        || raw_composed_seat(bytes, slot).is_err()
}

/// Validate all direct requests before rebuilding the roster.
///
/// # Errors
/// An ambiguous or orphan claim blocks the rewrite. A structurally intact
/// word without a witness qualifies for retention alone.
pub fn check_composed_roster(bytes: &[u8], parsed: &Meta) -> Result<(), String> {
    for line in raw_lines(bytes) {
        let key = raw_key(line);
        let suffix = key
            .strip_prefix(super::COMPOSE_PREFIX.as_bytes())
            .or_else(|| key.strip_prefix(super::HELD_PREFIX.as_bytes()))
            .or_else(|| {
                key.strip_prefix(PROFILE_PREFIX.as_bytes())
                    .filter(|_| line.contains(&b':'))
            });
        if let Some(raw) = suffix {
            let slot = std::str::from_utf8(raw).map_err(|_| "invalid composed seat slot")?;
            if !parsed.roster().iter().any(|entry| entry.slot == slot) {
                return Err("composed seat missing from roster".into());
            }
        }
    }
    for entry in parsed.roster() {
        if let Some(record) = retained_composed_seat(bytes, &entry.slot)?
            && entry.profile.as_deref() != Some(record.word)
        {
            return Err("damaged seat identity".into());
        }
    }
    Ok(())
}

/// A direct request and its independent downgrade witness. Inspect every claim
/// before permitting even the ordinary profile or snapshot path.
///
/// # Errors
/// A partial, contradictory or ambiguous seat cannot identify a launch.
pub fn raw_composed_seat<'a>(bytes: &'a [u8], slot: &str) -> Result<Option<&'a str>, String> {
    let Some(record) = retained_composed_seat(bytes, slot)? else {
        return Ok(None);
    };
    if !record.witnessed {
        let name = sole_value(bytes, &format!("{SEAT_PREFIX}{slot}"))
            .and_then(|v| std::str::from_utf8(v).ok())
            .unwrap_or(slot);
        return Err(format!(
            "holding {name}: missing compose_word witness. Retire {name} and spawn again."
        ));
    }
    Ok(Some(record.word))
}

/// Only the roster rebuild may retain a word whose independent proof was
/// discarded by an older core. It cannot authorize a command or a binding.
pub(crate) struct RetainedRequest<'a> {
    pub word: &'a str,
    pub witnessed: bool,
}

pub(crate) fn retained_composed_seat<'a>(
    bytes: &'a [u8],
    slot: &str,
) -> Result<Option<RetainedRequest<'a>>, String> {
    let keys = [
        PROFILE_PREFIX,
        super::COMPOSE_PREFIX,
        SEAT_PREFIX,
        CLIENT_PREFIX,
        ROSTER_BIN_PREFIX,
        CONFIG_HOME_PREFIX,
        CONFIG_HOME_BASE_PREFIX,
        LAUNCH_ID_PREFIX,
        HARNESS_SESSION_PREFIX,
        "capture_floor.",
        super::HELD_PREFIX,
    ]
    .map(|prefix| format!("{prefix}{slot}"));
    if !raw_lines(bytes).any(|line| {
        let key = raw_key(line);
        key == keys[1].as_bytes()
            || key == keys[10].as_bytes()
            || (key == keys[0].as_bytes() && line.contains(&b':'))
    }) {
        return Ok(None);
    }
    let damaged = || {
        format!(
            "damaged composed seat {slot}: check the word, client, binary and account before recovery"
        )
    };
    let rows = sole_rows(bytes, &keys).map_err(|_| damaged())?;
    let word = rows[0].ok_or_else(damaged)?;
    let store = RecordedConfigHome::parse(rows[5].ok_or_else(damaged)?);
    let base = rows[6].map(RecordedConfigHomeBase::parse);
    let binary = rows[4].ok_or_else(damaged)?;
    let tool = crate::tool::ToolKind::from_binary_name(binary);
    let session = rows[8].ok_or_else(damaged)?;
    let missing_floor =
        rows[9].is_none() && rows[1].is_some() && tool.adapter().capture.is_needed();
    if !slot
        .strip_prefix("spawned.")
        .is_some_and(|n| n.parse::<u32>().is_ok_and(|idx| idx.to_string() == n))
        || rows[1].is_some_and(|proof| proof != word)
        || rows[10].is_some_and(|value| value != "1")
        || !composed_profile(word, Some(tool))
        || !rows[2].is_some_and(crate::config::is_agent_name)
        || rows[3] != word.split(':').next()
        || !rows[7].is_some_and(crate::archive::is_canonical_uuid)
        || !(crate::archive::is_canonical_uuid(session)
            || (session == crate::policy::PENDING && !tool.adapter().launch.takes_session_id()))
        || missing_floor
        || rows[9].is_some_and(|floor| floor.parse::<i64>().ok().is_none_or(|epoch| epoch < 0))
        || !matches!(
            (store, base),
            (RecordedConfigHome::Path(_), None)
                | (
                    RecordedConfigHome::Implicit(_),
                    Some(RecordedConfigHomeBase::Path(_))
                )
        )
    {
        return Err(damaged());
    }
    Ok(Some(RetainedRequest {
        word,
        witnessed: rows[1].is_some(),
    }))
}

/// Structural proof for stored and displayed words. Only a fresh resolution
/// can grant a start. A catalog withdrawal does not corrupt a prior record.
pub(crate) fn composed_profile(word: &str, tool: Option<crate::tool::ToolKind>) -> bool {
    if !crate::compose::SeatRequest::parse(word).is_ok_and(|seat| seat.is_composed()) {
        return false;
    }
    let Some((_, tail)) = word.split_once(':') else {
        return false;
    };
    let mut parts = tail.split('+');
    let model = parts.next().unwrap_or_default();
    let id = model.split(':').next().unwrap_or_default();
    let mcp = parts.next();
    let skill = parts.next();
    let fits = |row: crate::tool::SeatSpec| {
        id.strip_prefix(row.model_prefix)
            .is_some_and(|suffix| !suffix.is_empty())
            && match (mcp, skill) {
                (None, None) => true,
                (Some("mcp=none"), None | Some("skill=none")) | (Some("skill=none"), None) => {
                    row.supports_limits
                }
                _ => false,
            }
    };
    parts.next().is_none()
        && match tool {
            Some(kind) => kind.adapter().seat().is_some_and(fits),
            None => crate::tool::seat_specs().any(fits),
        }
}

/// Each key's one value, `None` when absent; a repeated key is a duplicate
/// and a bare claim (no `=`) a row with no usable value.
fn sole_rows<'a>(text: &'a [u8], keys: &[String]) -> Result<Vec<Option<&'a str>>, &'static str> {
    keys.iter()
        .map(|key| {
            let mut found = raw_lines(text).filter(|line| raw_key(line) == key.as_bytes());
            match (found.next(), found.next()) {
                (_, Some(_)) => Err("duplicate"),
                (None, None) => Ok(None),
                (Some(line), None) => line[key.len()..]
                    .strip_prefix(b"=")
                    .and_then(|value| std::str::from_utf8(value).ok())
                    .filter(|value| is_observed_row_value(value))
                    .map(Some)
                    .ok_or("invalid"),
            }
        })
        .collect()
}

/// Every raw line of a seat's four observed rows, bare and CR included, in
/// order: the resume rebuild carries them as written, damage included.
pub(crate) fn observed_claims<'a>(bytes: &'a [u8], slot: &str) -> Vec<&'a [u8]> {
    raw_lines(bytes)
        .filter(|line| {
            OBSERVED_FAMILY[..4]
                .iter()
                .any(|prefix| raw_key(line) == format!("{prefix}{slot}").as_bytes())
        })
        .collect()
}

/// The ONE reader of a seat's four observed rows.
#[must_use]
pub fn observed_pair(text: &[u8], slot: &str) -> Rows<ObservedPair> {
    use crate::effort::Level;
    let keys = [
        OBSERVED_MODEL_PREFIX,
        OBSERVED_MODEL_PIN_PREFIX,
        OBSERVED_EFFORT_PREFIX,
        OBSERVED_EFFORT_PIN_PREFIX,
    ]
    .map(|prefix| format!("{prefix}{slot}"));
    let rows = match sole_rows(text, &keys) {
        Ok(rows) => rows,
        Err(why) => return Rows::Damaged(why),
    };
    let effort = match (rows[2], rows[3]) {
        (None, None) => None,
        (Some(drawn), Some(pin)) => match (Level::parse(drawn), Level::parse(pin)) {
            (Some(drawn), Some(pin)) => Some((drawn, pin)),
            _ => return Rows::Damaged("invalid"),
        },
        _ => return Rows::Damaged("partial"),
    };
    match (rows[0], rows[1]) {
        (None, None) if effort.is_none() => Rows::Absent,
        (Some(model), pin) => Rows::Valid(ObservedPair {
            model: model.to_owned(),
            model_pin: pin.map(str::to_owned),
            effort,
        }),
        _ => Rows::Damaged("partial"),
    }
}

/// The ONE reader of a seat's `version.<slot>` row: absent, one well-formed
/// row ([`crate::toolversion::Seen::parse_row`]), or damaged (`duplicate`, or
/// `invalid` for a bare claim, a value no start writes, an empty, overlong or
/// control-carrying one). A damaged row is ignored, never repaired and never
/// guessed at.
#[must_use]
pub fn tool_version(text: &[u8], slot: &str) -> Rows<crate::toolversion::Seen> {
    let key = [format!("{VERSION_PREFIX}{slot}")];
    match sole_rows(text, &key) {
        Err(why) => Rows::Damaged(why),
        Ok(rows) => match rows[0] {
            None => Rows::Absent,
            Some(value) => crate::toolversion::Seen::parse_row(value)
                .map_or(Rows::Damaged("invalid"), Rows::Valid),
        },
    }
}

/// The ONE reader of a seat's release WITH the start that measured it:
/// `version.<slot>` and `version_start.<slot>` as one identity. Absent when
/// neither row stands; `partial` when only one does (a row from a start that
/// recorded no proof, or a crashed write); `duplicate` or `invalid` as
/// [`tool_version`] judges, and `invalid` for a start that is not
/// `<slot>:<launch_id>:<pid>:<identity>` with a non-empty launch id, a pid of
/// one to ten digits that fits a `u32` and is not 0, and an identity of
/// letters and digits ([`crate::procs::start_identity`]).
#[must_use]
pub fn version_proof(text: &[u8], slot: &str) -> Rows<super::VersionProof> {
    let keys = [
        format!("{VERSION_PREFIX}{slot}"),
        format!("{VERSION_START_PREFIX}{slot}"),
    ];
    let rows = match sole_rows(text, &keys) {
        Ok(rows) => rows,
        Err(why) => return Rows::Damaged(why),
    };
    let [Some(seen), Some(start)] = rows[..] else {
        return if rows.iter().all(Option::is_none) {
            Rows::Absent
        } else {
            Rows::Damaged("partial")
        };
    };
    match (
        crate::toolversion::Seen::parse_row(seen),
        proven_start(start, slot),
    ) {
        (Some(seen), Some(start)) => Rows::Valid(super::VersionProof { seen, start }),
        _ => Rows::Damaged("invalid"),
    }
}

/// The ONE reader of `steer_start.<slot>` (`<release> <start>`): the
/// release the busy-steer pins went in with and the start that took them. A
/// second row is `duplicate`; a bare row, a release that is not one word of
/// digits and dots, or a start [`proven_start`] refuses is `invalid`.
/// Only a whole start row proves a steer; why one is off is [`steer_off`]'s.
#[must_use]
pub fn steer_start(text: &[u8], slot: &str) -> Rows<super::SteerStart> {
    let rows = match sole_rows(text, &[format!("{STEER_START_PREFIX}{slot}")]) {
        Ok(rows) => rows,
        Err(why) => return Rows::Damaged(why),
    };
    let [Some(value)] = rows[..] else {
        return Rows::Absent;
    };
    let release =
        |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    value
        .split_once(' ')
        .filter(|(word, _)| release(word))
        .and_then(|(word, start)| {
            Some(super::SteerStart {
                release: word.to_owned(),
                start: proven_start(start, slot)?,
            })
        })
        .map_or(Rows::Damaged("invalid"), Rows::Valid)
}

/// Whether `text` holds any claim of `slot`'s busy-steer record, bare or whole.
pub(crate) fn steer_claimed(text: &[u8], slot: &str) -> bool {
    raw_lines(text).any(|line| {
        STEER_FAMILY
            .iter()
            .any(|prefix| raw_key(line).strip_prefix(prefix.as_bytes()) == Some(slot.as_bytes()))
    })
}

/// Whether `slot`'s steer start passed every check ae makes now: exactly one
/// `steer_check.<slot>` row, a bare one counted, with [`STEER_CHECK`].
#[must_use]
pub(crate) fn steer_checked(text: &[u8], slot: &str) -> bool {
    let key = [format!("{STEER_CHECK_PREFIX}{slot}")];
    sole_rows(text, &key).is_ok_and(|rows| rows == [Some(STEER_CHECK)])
}

/// The ONE reader of why `slot`'s start put no steer pins in: `steer_off.<slot>`
/// and `steer_off_start.<slot>` as one record. Absent when neither row stands,
/// `partial` when only one does (the start could not be named, or an older ae
/// wrote the word alone), `duplicate` for a second row, and `invalid` for a
/// reason that is no word of small letters or a start [`proven_start`] refuses.
#[must_use]
pub fn steer_off(text: &[u8], slot: &str) -> Rows<super::SteerOff> {
    let keys = [
        format!("{STEER_OFF_PREFIX}{slot}"),
        format!("{STEER_OFF_START_PREFIX}{slot}"),
    ];
    let rows = match sole_rows(text, &keys) {
        Ok(rows) => rows,
        Err(why) => return Rows::Damaged(why),
    };
    let [Some(word), Some(start)] = rows[..] else {
        return if rows.iter().all(Option::is_none) {
            Rows::Absent
        } else {
            Rows::Damaged("partial")
        };
    };
    let named = !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase());
    match proven_start(start, slot).filter(|_| named) {
        Some(start) => Rows::Valid(super::SteerOff {
            word: word.to_owned(),
            start,
        }),
        None => Rows::Damaged("invalid"),
    }
}

/// The ONE reader of `chat_style.<slot>` (`<style> <start>`): the style word as
/// written, which the caller compares with today's fingerprint, and the start
/// that carried it. `None` for no row, a repeated one, one without a space or a
/// start [`proven_start`] refuses: a reader that gets nothing keeps the long
/// footer.
#[must_use]
pub fn chat_style_proof(text: &[u8], slot: &str) -> Option<(String, super::ProvenStart)> {
    let rows = sole_rows(text, &[format!("{CHAT_STYLE_PREFIX}{slot}")]).ok()?;
    let (style, start) = rows.first().copied().flatten()?.split_once(' ')?;
    Some((style.to_owned(), proven_start(start, slot)?))
}

/// `<slot>:<launch_id>:<pid>:<identity>` for `slot`, or `None`.
fn proven_start(value: &str, slot: &str) -> Option<super::ProvenStart> {
    let rest = value.strip_prefix(slot)?.strip_prefix(':')?;
    let (rest, identity) = rest.rsplit_once(':')?;
    let (launch_id, pid) = rest.rsplit_once(':')?;
    let pid = (!pid.is_empty() && pid.len() <= 10 && pid.bytes().all(|b| b.is_ascii_digit()))
        .then(|| pid.parse::<u32>().ok())
        .flatten()
        .filter(|pid| *pid != 0)?;
    let identity = crate::procs::start_identity(identity).filter(|id| id == identity)?;
    (!launch_id.is_empty()).then(|| super::ProvenStart {
        launch_id: launch_id.to_owned(),
        pid,
        identity,
    })
}

/// The ONE reader of a seat's three launch-baseline rows.
#[must_use]
pub fn launched(text: &[u8], slot: &str) -> Rows<Launched> {
    let keys = [
        LAUNCHED_PREFIX,
        LAUNCHED_MODEL_PREFIX,
        LAUNCHED_EFFORT_PREFIX,
    ]
    .map(|prefix| format!("{prefix}{slot}"));
    let rows = match sole_rows(text, &keys) {
        Ok(rows) => rows,
        Err(why) => return Rows::Damaged(why),
    };
    let [Some(start), Some(model), Some(effort)] = rows[..] else {
        return if rows.iter().all(Option::is_none) {
            Rows::Absent
        } else {
            Rows::Damaged("partial")
        };
    };
    let shaped = start
        .strip_prefix(slot)
        .and_then(|rest| rest.strip_prefix(':')?.rsplit_once(':'))
        .is_some_and(|(launch, pid)| {
            !launch.is_empty() && !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit())
        });
    let effort = match effort {
        "-" => None,
        word => match crate::effort::Level::parse(word) {
            Some(level) => Some(level),
            None => return Rows::Damaged("invalid"),
        },
    };
    if !shaped {
        return Rows::Damaged("invalid");
    }
    Rows::Valid(Launched {
        start: start.to_owned(),
        model: (model != "-").then(|| model.to_owned()),
        effort,
    })
}
