//! The per-role pick `ae init` renders: a harness, one of its models and an
//! effort that model takes, chosen separately and rendered as one profile.
//!
//! Launch words, ids and name stems are ae's own table, not a live probe (init
//! runs no child): a model added later needs one row here, or a hand-written
//! profile. The efforts a prompt OFFERS come from the model catalog; the words a
//! row lists stay accepted when typed or flagged.

use crate::catalog::{self, Join, Request};
use crate::tool::ToolKind;

/// The seats a pick is made for; `Debug` is the prompt label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Lead,
    Colead,
    /// The fleet seat. Only its default is picked: no prompt asks for its parts.
    Orchestrator,
}

impl Role {
    /// The harness and effort a role takes when nothing names one.
    pub(super) const fn defaults(self) -> (&'static str, &'static str) {
        match self {
            Self::Lead => ("claude", "high"),
            Self::Colead => ("codex", "high"),
            Self::Orchestrator => ("codex", "medium"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Model {
    pub(super) id: &'static str,
    /// Stem of the generated profile name; unique across the whole table.
    code: &'static str,
    /// The words the harness itself was measured to take, accepted whether or not the
    /// catalog lists them.
    pub(super) efforts: &'static [&'static str],
}

impl Model {
    /// The role's effort when this model takes it, else the model's first.
    fn effort_for(&self, role: Role) -> &'static str {
        let word = role.defaults().1;
        if self.efforts.contains(&word) {
            word
        } else {
            self.efforts.first().copied().unwrap_or(word)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Harness {
    pub(super) name: &'static str,
    pub(super) provider: &'static str,
    /// Launch words up to the model flag, the model flag, the effort flag up
    /// to its value (a profile command is ONE simple command).
    launch: [&'static str; 3],
    /// The orchestrator seat's launch words up to the model flag, and what follows the
    /// effort: the flags of the catalog seat profiles, not the `--yolo` of a lead.
    seat: [&'static str; 2],
    /// The models a prompt offers, for every role; the first is a lead's and a colead's default.
    pub(super) models: &'static [Model],
    /// The orchestrator seat's default model, one of `models`.
    seat_model: &'static str,
    /// Older ids: accepted when typed or flagged, never listed.
    older: &'static [Model],
}

impl Harness {
    fn tool(&self) -> ToolKind {
        ToolKind::from_binary_name(self.name)
    }

    /// Every row this harness takes: the offered ones, then the older ones.
    fn rows(&'static self) -> impl Iterator<Item = &'static Model> {
        self.models.iter().chain(self.older)
    }

    fn model(&'static self, id: &str) -> Option<&'static Model> {
        self.rows().find(|model| model.id == id)
    }

    fn default_model(&'static self, role: Role) -> Option<&'static Model> {
        match role {
            Role::Orchestrator => self.model(self.seat_model),
            Role::Lead | Role::Colead => self.models.first(),
        }
    }

    /// The ids a prompt lists.
    pub(super) fn listed(&self) -> Vec<&'static str> {
        self.models.iter().map(|model| model.id).collect()
    }

    /// The ids a prompt takes without listing them.
    pub(super) fn unlisted(&self) -> Vec<&'static str> {
        self.older.iter().map(|model| model.id).collect()
    }

    /// `model`'s exact catalog row, through the harness's own alias.
    fn row(&self, model: &Model) -> Option<&'static catalog::Model> {
        let id = self.tool().fact_spelling().catalog_id(model.id);
        match catalog::join(Request::Native(id)) {
            Join::One(row) => Some(row),
            Join::None | Join::Several(_) => None,
        }
    }

    /// The efforts a prompt offers for `model`: the catalog row's, in its order, as far as this
    /// harness's setting can spell them; without a row, the model's own list.
    pub(super) fn offered(&self, model: &Model) -> Vec<&'static str> {
        let Some(row) = self.row(model) else {
            return model.efforts.to_vec();
        };
        let vocabulary = self.tool().adapter().effort.vocabulary();
        row.efforts
            .iter()
            .copied()
            .filter(|word| vocabulary.iter().any(|level| level.word() == *word))
            .collect()
    }

    /// Every effort `model` takes: its own list, then what the catalog adds.
    pub(super) fn accepted(&self, model: &Model) -> Vec<&'static str> {
        let mut words = model.efforts.to_vec();
        for word in self.offered(model) {
            if !words.contains(&word) {
                words.push(word);
            }
        }
        words
    }
}

/// Whether `tool`'s row `id` takes `effort` while the catalog's row for it lists other words.
pub(super) fn omits(tool: ToolKind, id: &str, effort: &str) -> bool {
    HARNESSES
        .iter()
        .filter(|harness| harness.tool() == tool)
        .flat_map(|harness| harness.rows().map(move |model| (harness, model)))
        .any(|(harness, model)| {
            model.id == id
                && harness.accepted(model).contains(&effort)
                && harness
                    .row(model)
                    .is_some_and(|row| !row.efforts.contains(&effort))
        })
}

// Harness vocabulary: `claude --help` (Claude Code 2.1.312, 2026-10-28) lists
// `--effort <level>` as low, medium, high, xhigh, max. That is the harness's
// vocabulary, not per-model server eligibility; `fable` is the CLI's family alias.
const CLAUDE: &[&str] = &["low", "medium", "high", "xhigh", "max"];
// `supported_reasoning_levels` in `~/.codex/models_cache.json`: codex 0.178.0 (fetched
// 2026-12-17) for the offered rows, codex 0.172.0 (fetched 2026-11-27) for the older ones.
const CODEX: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultra"];
// The same cache lists gpt-6-luna without `ultra`.
const CODEX_LUNA: &[&str] = &["low", "medium", "high", "xhigh", "max"];

const fn row(id: &'static str, code: &'static str, efforts: &'static [&'static str]) -> Model {
    Model { id, code, efforts }
}

/// Only these harnesses have a measured table; the rest keep a catalog profile.
pub(super) static HARNESSES: [Harness; 2] = [
    Harness {
        name: "claude",
        provider: "Anthropic",
        launch: [
            "claude --permission-mode bypassPermissions",
            "--model",
            "--effort ",
        ],
        seat: ["claude --permission-mode bypassPermissions", ""],
        models: &[
            row("claude-opus-5-6", "opus56", CLAUDE),
            row("claude-fable-5-2", "fable52", CLAUDE),
            row("claude-sonnet-5-6", "sonnet56", CLAUDE),
            row("claude-haiku-5-5", "haiku55", CLAUDE),
        ],
        seat_model: "claude-fable-5-2",
        older: &[
            row("claude-opus-5-5", "opus55", CLAUDE),
            row("claude-sonnet-5-5", "sonnet55", CLAUDE),
            row("fable", "fable", CLAUDE),
        ],
    },
    Harness {
        name: "codex",
        provider: "OpenAI",
        launch: ["codex --yolo", "-m", "-c model_reasoning_effort="],
        seat: ["codex", " -a never"],
        models: &[
            row("gpt-6.2-sol", "sol62", CODEX),
            row("gpt-6.3-astra", "astra63", CODEX),
            row("gpt-6.1-terra", "terra61", CODEX),
            row("gpt-6-luna", "luna6", CODEX_LUNA),
        ],
        seat_model: "gpt-6.3-astra",
        older: &[
            row("gpt-6.2-astra", "astra62", CODEX),
            row("gpt-6.1-sol", "sol61", CODEX),
            row("gpt-6-astra", "astra6", CODEX),
            row("gpt-6-sol", "sol6", CODEX),
        ],
    },
];

pub(super) fn harness(name: &str) -> Option<&'static Harness> {
    HARNESSES.iter().find(|harness| harness.name == name)
}

/// One validated choice: it can only be built from table rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pick {
    pub(super) harness: &'static Harness,
    pub(super) model: &'static Model,
    pub(super) effort: &'static str,
}

impl Pick {
    /// Resolve a role's pick from optional parts. A missing harness is
    /// inferred from a model id (unique in the table), else `fallback`; a
    /// missing model is the harness's default; a missing effort is the
    /// role's default. The error is the offending value.
    pub(super) fn resolve(
        role: Role,
        fallback: &str,
        harness_arg: Option<&str>,
        model_arg: Option<&str>,
        effort_arg: Option<&str>,
    ) -> Result<Self, String> {
        let inferred = model_arg.and_then(|id| HARNESSES.iter().find(|h| h.model(id).is_some()));
        let wanted = harness_arg.unwrap_or_else(|| inferred.map_or(fallback, |h| h.name));
        let harness = harness(wanted).ok_or_else(|| wanted.to_owned())?;
        let model = match model_arg {
            Some(id) => harness.model(id),
            None => harness.default_model(role),
        }
        .ok_or_else(|| model_arg.unwrap_or(wanted).to_owned())?;
        let effort = match effort_arg {
            Some(word) => harness.accepted(model).into_iter().find(|e| *e == word),
            None => Some(model.effort_for(role)),
        }
        .ok_or_else(|| effort_arg.unwrap_or_default().to_owned())?;
        Ok(Self {
            harness,
            model,
            effort,
        })
    }

    /// The generated profile name: model stem, a dash, the effort. The dash
    /// keeps it apart from every catalog name.
    pub(super) fn name(&self) -> String {
        format!("{}-{}", self.model.code, self.effort)
    }

    /// The orchestrator seat's profile name. Its launch words differ from a lead's, so
    /// it never shares a lead or colead line.
    pub(super) fn seat_name(&self) -> String {
        format!("{}-orch", self.name())
    }

    /// The profile's launch command, in the shape the live seat profiles use.
    pub(super) fn command(&self) -> String {
        self.launched(self.harness.launch[0], "")
    }

    /// The orchestrator seat's launch command.
    pub(super) fn seat_command(&self) -> String {
        let [launch, tail] = self.harness.seat;
        self.launched(launch, tail)
    }

    fn launched(&self, launch: &str, tail: &str) -> String {
        let [_, model_flag, effort_flag] = self.harness.launch;
        format!(
            "{launch} {model_flag} {} {effort_flag}{}{tail}",
            self.model.id, self.effort
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::DEFAULT_CONFIG;
    use crate::seeds::PROFILE_CATALOG;
    use crate::tool::EffortSpec;

    fn picks() -> Vec<Pick> {
        let mut all = Vec::new();
        for harness in &HARNESSES {
            for model in harness.rows() {
                for effort in model.efforts {
                    all.push(Pick {
                        harness,
                        model,
                        effort,
                    });
                }
            }
        }
        all
    }

    #[test]
    fn generated_names_are_unique_and_disjoint_from_every_catalog_and_default_profile() {
        let picks = picks();
        let mut names: Vec<String> = picks
            .iter()
            .flat_map(|pick| [pick.name(), pick.seat_name()])
            .collect();
        let total = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), total, "two table rows render one name");
        for name in &names {
            assert!(crate::config::is_agent_name(name), "{name}");
            assert!(name.contains('-'), "{name}");
            assert!(PROFILE_CATALOG.iter().all(|p| p.name != name), "{name}");
            assert!(
                DEFAULT_CONFIG
                    .lines()
                    .all(|line| !line.starts_with(&format!("{name} = "))),
                "{name} shadows a seeded profile"
            );
        }
        let mut ids: Vec<&str> = HARNESSES
            .iter()
            .flat_map(|h| h.rows().map(|m| m.id))
            .collect();
        let models = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), models, "a model id names two harnesses");
    }

    #[test]
    fn every_row_effort_is_in_the_tools_vocabulary_and_roles_have_defaults() {
        for harness in &HARNESSES {
            let kind = ToolKind::from_binary_name(harness.name);
            let vocabulary = match kind.adapter().effort {
                EffortSpec::Flag { vocabulary, .. } | EffortSpec::ConfigPair { vocabulary, .. } => {
                    vocabulary
                }
                EffortSpec::Unsupported => panic!("{} has no effort spelling", harness.name),
            };
            for model in harness.rows() {
                for effort in model.efforts {
                    assert!(
                        vocabulary.iter().any(|level| level.word() == *effort),
                        "{} {effort}",
                        model.id
                    );
                }
                for role in [Role::Lead, Role::Colead, Role::Orchestrator] {
                    assert!(model.efforts.contains(&role.defaults().1), "{}", model.id);
                }
            }
        }
    }

    #[test]
    fn every_generated_command_round_trips_its_model_and_effort() {
        use crate::profile::{Fact, Source};
        for pick in picks() {
            let kind = ToolKind::from_binary_name(pick.harness.name);
            let command = pick.command();
            let config = crate::config::parse_identity(&format!("[profiles]\np = {command}\n"))
                .expect("a generated profile row parses");
            let facts = crate::profile::facts(&config, "p", None, None);
            assert_eq!(
                facts.harness,
                Fact::Known(kind, Source::Binary),
                "{command}"
            );
            assert_eq!(
                facts.model,
                Fact::Known(pick.model.id.to_owned(), Source::AdapterFlag),
                "{command}"
            );
            assert_eq!(
                facts.effort,
                Fact::Known(pick.effort.to_owned(), Source::AdapterFlag),
                "{command}"
            );
            assert!(facts.simple, "{command}");
        }
    }

    #[test]
    fn the_orchestrator_default_keeps_the_seat_flags_at_medium_effort() {
        // The oracle is the seeded seat profile `luna6orch`, on the seat's model at medium.
        let seeded = DEFAULT_CONFIG
            .lines()
            .find_map(|line| line.strip_prefix("luna6orch = \""))
            .and_then(|rest| rest.strip_suffix('"'))
            .expect("the seeded codex seat profile");
        let codex = Pick::resolve(Role::Orchestrator, "codex", None, None, None).expect("codex");
        assert_eq!(codex.seat_name(), "astra63-medium-orch");
        assert_eq!(
            codex.seat_command(),
            seeded
                .replace("gpt-6-luna", "gpt-6.3-astra")
                .replace("=xhigh", "=medium")
        );
        let claude = Pick::resolve(Role::Orchestrator, "claude", None, None, None).expect("claude");
        assert_eq!(claude.seat_name(), "fable52-medium-orch");
        assert_eq!(
            claude.seat_command(),
            "claude --permission-mode bypassPermissions --model claude-fable-5-2 --effort medium"
        );
    }

    #[test]
    fn resolve_infers_defaults_and_refuses_pairs_the_table_does_not_hold() {
        let ok = |h, m, e| Pick::resolve(Role::Lead, "claude", h, m, e);
        for older in ["claude-opus-5-5", "claude-sonnet-5-5"] {
            assert!(ok(None, Some(older), None).is_ok(), "{older} row kept");
        }
        let opus = ok(None, None, None).expect("defaults");
        assert_eq!(opus.name(), "opus56-high");
        let sol = ok(None, Some("gpt-6.1-sol"), None).expect("inferred harness");
        assert_eq!(sol.harness.name, "codex");
        assert_eq!(sol.effort, "high");
        let colead = Pick::resolve(Role::Colead, "codex", None, None, None).expect("colead");
        assert_eq!(
            (colead.model.id, colead.name()),
            ("gpt-6.2-sol", "sol62-high".to_owned())
        );
        let astra = ok(None, Some("gpt-6.2-astra"), Some("ultra")).expect("6.2 astra row");
        assert_eq!(
            (astra.harness.name, astra.name()),
            ("codex", "astra62-ultra".to_owned())
        );
        for kept in [
            "gpt-6.1-sol",
            "gpt-6.1-terra",
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6-luna",
        ] {
            assert!(ok(None, Some(kept), None).is_ok(), "{kept} row kept");
        }
        assert_eq!(
            ok(Some("claude"), Some("gpt-6.1-sol"), None),
            Err("gpt-6.1-sol".into())
        );
        assert_eq!(ok(Some("grok"), None, None), Err("grok".into()));
        assert_eq!(ok(Some("claude"), None, Some("ultra")), Err("ultra".into()));
        assert_eq!(
            ok(None, Some("gpt-6-luna"), Some("ultra")),
            Err("ultra".into())
        );
        assert!(ok(None, Some("gpt-6-luna"), Some("max")).is_ok());
        assert_eq!(ok(None, Some("nope"), None), Err("nope".into()));
    }
}
