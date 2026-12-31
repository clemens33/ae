//! The joint suggestions of `ae profiles --for <role> --pair <role>` (#257 S3b2).
//!
//! Judged over two reports that are already complete: a pair is made of two admitted candidates
//! in their final places, so it never brings back a withheld one. A lab is a catalog's claim or
//! a human's declaration, so a pair is a suggestion and rule 11 stays with the pane.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use super::{Candidate, Shown, cell};
use crate::admission::{Class, NOTES_MAX, Order, Policy, Tier};
use crate::profile::Fact;

/// At most this many pairs are printed.
const PAIRS_MAX: usize = 32;

/// At most this many examples of one reason.
const EXAMPLES_MAX: usize = 8;

/// The efforts a navigator may run; `ultra` is none of them (2026-11-30).
const FLOOR: [&str; 3] = ["high", "xhigh", "max"];

const STRONG_DRIVER: &str = "strong_driver";
const STRONG_NAV: &str = "strong_nav";

/// The two roles and what the caller allows.
pub(super) struct Asked<'a> {
    pub(super) driver: &'a str,
    pub(super) navigator: &'a str,
    pub(super) class: Class,
    /// Whether two profiles of the strong lists may differ in tier.
    pub(super) strong: bool,
}

/// Why two candidates are no pair, in the order the tests run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Refusal {
    TierUnknown,
    TiersDiffer,
    LabsConflict,
    LabUnknown,
    LabsEqual,
    Effort,
}

impl Refusal {
    const ALL: [Self; 6] = [
        Self::TierUnknown,
        Self::TiersDiffer,
        Self::LabsConflict,
        Self::LabUnknown,
        Self::LabsEqual,
        Self::Effort,
    ];

    const fn words(self) -> &'static str {
        match self {
            Self::TierUnknown => "tier is unknown",
            Self::TiersDiffer => "tiers differ",
            Self::LabsConflict => "labs conflict",
            Self::LabUnknown => "lab is unknown",
            Self::LabsEqual => "labs are equal",
            Self::Effort => "navigator effort must be high, xhigh or max; ultra does not count",
        }
    }
}

/// What one candidate's two lab sources prove together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lab<'a> {
    /// The one lab, and the word its source wrote.
    Known {
        key: &'static str,
        shown: &'a str,
    },
    /// The claim and the declaration name two labs.
    Conflict,
    Unknown,
}

impl<'a> Lab<'a> {
    /// An ambiguous claim stays unknown whatever a human declares, and a declared word that
    /// names no lab of the catalog corroborates nothing.
    fn of(shown: &'a Shown) -> Self {
        let key = |word: &str| crate::catalog::lab_named(word);
        let known = |word: &'a String| {
            key(word).map_or(Self::Unknown, |key| Self::Known { key, shown: word })
        };
        match (&shown.claimed, &shown.declared) {
            (Some(Fact::Known(claimed, _)), Some(declared)) => {
                match (key(claimed), key(declared)) {
                    (Some(claim), Some(other)) if claim != other => Self::Conflict,
                    (Some(_), Some(_)) => known(claimed),
                    _ => Self::Unknown,
                }
            }
            (Some(Fact::Known(word, _)), None) | (Some(Fact::Unknown(_)) | None, Some(word)) => {
                known(word)
            }
            (Some(Fact::Ambiguous(_)), _) | (Some(Fact::Unknown(_)) | None, None) => Self::Unknown,
        }
    }
}

pub(super) fn provider(shown: &Shown, command: &str) -> Option<&'static str> {
    let proven = crate::tool::served_provider(command)?.word();
    match Lab::of(shown) {
        Lab::Known { key, .. } if key.eq_ignore_ascii_case(proven) => Some(key),
        _ => None,
    }
}

/// One candidate as a pair reads it.
struct Seat<'a> {
    name: &'a str,
    tier: Option<Tier>,
    lab: Lab<'a>,
    floor: bool,
    /// Its profile's place in the strong list of its side.
    strong: Option<usize>,
}

impl<'a> Seat<'a> {
    fn of(candidate: &'a Candidate, strong: &HashMap<&str, usize>) -> Self {
        let shown = &candidate.admitted.shown;
        Self {
            name: &candidate.name,
            tier: shown.tier,
            lab: Lab::of(shown),
            floor: shown
                .effort
                .known()
                .is_some_and(|word| FLOOR.contains(&word.as_str())),
            strong: strong.get(candidate.profile.as_str()).copied(),
        }
    }

    /// The pair led by this seat, or why there is none.
    fn with<'s>(&'s self, navigator: &'s Self, asked: &Asked<'_>) -> Result<Pair<'s>, Refusal> {
        let (Some(tier), Some(other)) = (self.tier, navigator.tier) else {
            return Err(Refusal::TierUnknown);
        };
        let exception = match (self.strong, navigator.strong) {
            _ if tier == other => None,
            (Some(driver), Some(navigator)) => Some((driver, navigator)),
            _ => return Err(Refusal::TiersDiffer),
        };
        let labs = match (self.lab, navigator.lab) {
            (Lab::Conflict, _) | (_, Lab::Conflict) => return Err(Refusal::LabsConflict),
            (Lab::Unknown, _) | (_, Lab::Unknown) => return Err(Refusal::LabUnknown),
            (Lab::Known { key, .. }, Lab::Known { key: own, .. }) if key == own => {
                return Err(Refusal::LabsEqual);
            }
            (Lab::Known { shown, .. }, Lab::Known { shown: own, .. }) => (shown, own),
        };
        // A bounded class waives the floor of an ordinary pair alone.
        let waived = asked.class == Class::Bounded && exception.is_none();
        if !navigator.floor && !waived {
            return Err(Refusal::Effort);
        }
        Ok(Pair {
            names: (self.name, navigator.name),
            tiers: (tier, other),
            labs,
            exception,
        })
    }
}

/// Two candidates every test let stand, driver first.
struct Pair<'a> {
    names: (&'a str, &'a str),
    tiers: (Tier, Tier),
    labs: (&'a str, &'a str),
    /// Their places in the strong lists, when only those lists let the tiers differ.
    exception: Option<(usize, usize)>,
}

impl Pair<'_> {
    fn line(&self) -> String {
        let (driver, navigator) = self.names;
        let (tier, other) = self.tiers;
        let (lab, own) = self.labs;
        let mut text = format!("pair {driver} + {navigator} tier={}", tier.word());
        if tier != other {
            let _ = write!(text, "/{}", other.word());
        }
        let _ = write!(text, " lab={lab}/{own};");
        if let Some((driver, navigator)) = self.exception {
            let _ = write!(
                text,
                " STRONG PAIR exception: [roles] {STRONG_DRIVER} #{driver}, {STRONG_NAV} #{navigator};"
            );
        }
        text.push_str(" gate needs pane confirmation");
        text
    }
}

/// What the strong lists say beside the pairs.
#[derive(Default)]
struct Said {
    refusals: Vec<String>,
    notes: Vec<String>,
}

impl Said {
    /// The places of one strong list; none when it is absent or unusable.
    fn strong<'a>(
        &mut self,
        policy: &'a Policy,
        list: &str,
        configured: &HashSet<&str>,
    ) -> HashMap<&'a str, usize> {
        let why = match policy.order(list) {
            Order::Listed(names) => {
                let missing = names
                    .iter()
                    .filter(|name| !configured.contains(name.as_str()));
                self.notes.extend(
                    missing.map(|name| format!("[roles] {list} names no profile '{name}'")),
                );
                return names.iter().map(String::as_str).zip(1..).collect();
            }
            Order::Unusable(why) => format!("{list} is unusable ({why})"),
            Order::Unlisted => format!("names no {list} list"),
        };
        self.refusals
            .push(format!("STRONG PAIR not applied: [roles] {why}"));
        HashMap::new()
    }
}

/// The pairs of two ordered reports, then why the other combinations are none.
pub(super) fn joint(
    policy: &Policy,
    asked: &Asked<'_>,
    configured: &HashSet<&str>,
    drivers: &[Candidate],
    navigators: &[Candidate],
) -> String {
    let mut said = Said::default();
    let (mut leads, mut reviews) = (HashMap::new(), HashMap::new());
    if asked.strong {
        leads = said.strong(policy, STRONG_DRIVER, configured);
        reviews = said.strong(policy, STRONG_NAV, configured);
    }
    let drivers: Vec<Seat<'_>> = drivers.iter().map(|one| Seat::of(one, &leads)).collect();
    let navigators: Vec<Seat<'_>> = navigators
        .iter()
        .map(|one| Seat::of(one, &reviews))
        .collect();
    let mut pairs = Vec::new();
    let mut hidden = 0_usize;
    let mut refused: HashMap<Refusal, (usize, Vec<String>)> = HashMap::new();
    for driver in &drivers {
        // A candidate never navigates its own work.
        for navigator in navigators.iter().filter(|other| other.name != driver.name) {
            match driver.with(navigator, asked) {
                Ok(pair) if pairs.len() < PAIRS_MAX => pairs.push(pair.line()),
                Ok(_) => hidden += 1,
                Err(why) => {
                    let (count, examples) = refused.entry(why).or_default();
                    *count += 1;
                    if examples.len() < EXAMPLES_MAX {
                        examples.push(format!("{} + {}", driver.name, navigator.name));
                    }
                }
            }
        }
    }
    let mut lines = vec![format!(
        "Pairs: {} with {} as navigator, in report order; each is a suggestion and no gate.",
        asked.driver, asked.navigator
    )];
    if pairs.is_empty() {
        lines.push("no pair stands".to_owned());
    }
    lines.append(&mut pairs);
    if hidden > 0 {
        lines.push(format!("{hidden} more pairs not shown"));
    }
    lines.append(&mut said.refusals);
    for why in Refusal::ALL {
        if let Some((count, examples)) = refused.get(&why) {
            let rest = if *count > examples.len() { ", ..." } else { "" };
            lines.push(format!(
                "no pair, {}: {count} ({}{rest})",
                why.words(),
                examples.join(", ")
            ));
        }
    }
    let more = said.notes.len() > NOTES_MAX;
    lines.extend(
        said.notes
            .iter()
            .take(NOTES_MAX)
            .map(|note| format!("note: {note}")),
    );
    if more {
        lines.push("note: more notes are not shown".to_owned());
    }
    let mut text = String::new();
    for line in &lines {
        let _ = writeln!(text, "{}", cell(line));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::super::{Admitted, Candidate, Shown};
    use super::{Asked, EXAMPLES_MAX, Lab, joint};
    use crate::admission::{Class, NOTES_MAX, Policy, Tier};
    use crate::profile::{Fact, Source};
    use crate::quota::advise::Advice;

    fn claim(lab: &str) -> Fact<String> {
        Fact::Known(lab.to_owned(), Source::Catalog)
    }

    fn shown(claimed: Option<Fact<String>>, declared: Option<&str>) -> Shown {
        Shown {
            tier: Some(Tier::Top),
            client: Fact::Unknown(String::new()),
            model: "m".to_owned(),
            effort: Fact::Unknown(String::new()),
            route: "none".to_owned(),
            claimed,
            declared: declared.map(str::to_owned),
        }
    }

    fn seat(name: &str, shown: Shown) -> Candidate {
        Candidate {
            name: name.to_owned(),
            profile: name.to_owned(),
            rank: None,
            admitted: Admitted {
                shown,
                reasons: Vec::new(),
                quota: Advice::default(),
                twin: None,
            },
        }
    }

    /// The joint text of one driver and one navigator at `class`.
    fn paired(driver: Shown, navigator: Shown, class: Class) -> String {
        let asked = Asked {
            driver: "build",
            navigator: "review",
            class,
            strong: false,
        };
        let configured = ["d", "n"].into_iter().collect();
        let (drivers, navigators) = ([seat("d", driver)], [seat("n", navigator)]);
        joint(
            &Policy::default(),
            &asked,
            &configured,
            &drivers,
            &navigators,
        )
    }

    #[test]
    fn a_lab_is_known_only_when_its_sources_prove_one_lab_of_the_catalog() {
        let known = |key, word: &'static str| Lab::Known { key, shown: word };
        for (claimed, declared, expected) in [
            (None, None, Lab::Unknown),
            (None, Some("openai"), known("OpenAI", "openai")),
            (None, Some("OpenRouter"), Lab::Unknown),
            // Two source names of one lab are that lab, and contradict nothing.
            (None, Some("SpaceXSI"), known("xAI", "SpaceXSI")),
            (Some(claim("xAI")), Some("SpaceXSI"), known("xAI", "xAI")),
            (Some(claim("OpenAI")), None, known("OpenAI", "OpenAI")),
            (
                Some(claim("OpenAI")),
                Some("OPENAI"),
                known("OpenAI", "OpenAI"),
            ),
            (Some(claim("OpenAI")), Some("Google"), Lab::Conflict),
            // A word outside the catalog corroborates nothing and contradicts nothing.
            (Some(claim("OpenAI")), Some("OpenIA"), Lab::Unknown),
            (Some(claim("OpenAI")), Some("OpenRouter"), Lab::Unknown),
            (
                Some(Fact::Unknown(String::new())),
                Some("xai"),
                known("xAI", "xai"),
            ),
            (Some(Fact::Unknown(String::new())), None, Lab::Unknown),
            (
                Some(Fact::Ambiguous(vec![
                    "OpenAI".to_owned(),
                    "Google".to_owned(),
                ])),
                Some("OpenAI"),
                Lab::Unknown,
            ),
        ] {
            let shown = shown(claimed, declared);
            assert_eq!(Lab::of(&shown), expected, "{shown}");
        }
    }

    #[test]
    fn two_source_names_of_one_lab_never_make_a_cross_provider_pair() {
        for (driver, navigator) in [
            ("xAI", "SpaceXSI"),
            ("SpaceXSI", "xai"),
            ("spacexsi", "XAI"),
        ] {
            let text = paired(
                shown(None, Some(driver)),
                shown(None, Some(navigator)),
                Class::Bounded,
            );
            assert!(
                text.contains("no pair, labs are equal: 1 (d + n)\n"),
                "{driver}/{navigator}: {text}"
            );
        }
    }

    #[test]
    fn an_ambiguous_claim_pairs_with_nobody_whatever_is_declared() {
        let both = vec!["OpenAI".to_owned(), "Google".to_owned()];
        let text = paired(
            shown(Some(claim("Anthropic")), None),
            shown(Some(Fact::Ambiguous(both)), Some("OpenAI")),
            Class::Bounded,
        );
        assert!(
            text.contains("no pair, lab is unknown: 1 (d + n)\n"),
            "{text}"
        );
        assert!(
            !text.lines().any(|line| line.starts_with("pair ")),
            "{text}"
        );
    }

    const STRONG: Asked<'static> = Asked {
        driver: "build",
        navigator: "review",
        class: Class::Ordinary,
        strong: true,
    };

    fn policy(config: &str) -> Policy {
        crate::admission::parse_in(std::path::Path::new("/c"), config, &[]).expect("a policy")
    }

    #[test]
    fn a_pair_line_names_a_second_tier_only_when_the_strong_lists_let_it_differ() {
        let lists = policy("[roles]\nstrong_driver = x,d\nstrong_nav = n\n");
        let configured = ["d", "n", "x"].into_iter().collect();
        for (tier, line) in [
            (
                Tier::Top,
                "pair d + n tier=top lab=Anthropic/OpenAI; gate needs pane confirmation",
            ),
            (
                Tier::Build,
                "pair d + n tier=top/build lab=Anthropic/OpenAI; \
                 STRONG PAIR exception: [roles] strong_driver #2, strong_nav #1; \
                 gate needs pane confirmation",
            ),
        ] {
            let navigator = Shown {
                tier: Some(tier),
                effort: Fact::Known("max".to_owned(), Source::AdapterFlag),
                ..shown(Some(claim("OpenAI")), None)
            };
            let drivers = [seat("d", shown(Some(claim("Anthropic")), None))];
            let text = joint(
                &lists,
                &STRONG,
                &configured,
                &drivers,
                &[seat("n", navigator)],
            );
            assert_eq!(text.lines().skip(1).collect::<Vec<_>>(), [line]);
        }
    }

    #[test]
    fn the_examples_of_a_reason_stop_at_the_cap_and_the_cut_is_said() {
        let drivers = [seat("d", shown(Some(claim("OpenAI")), None))];
        for (count, cut) in [(EXAMPLES_MAX, ""), (EXAMPLES_MAX + 1, ", ...")] {
            let navigators: Vec<_> = (0..count)
                .map(|at| seat(&format!("n{at}"), shown(Some(claim("OpenAI")), None)))
                .collect();
            let configured = std::iter::once("d").collect();
            let text = joint(
                &Policy::default(),
                &Asked {
                    strong: false,
                    ..STRONG
                },
                &configured,
                &drivers,
                &navigators,
            );
            let examples: Vec<_> = (0..EXAMPLES_MAX).map(|at| format!("d + n{at}")).collect();
            let line = format!(
                "no pair, labs are equal: {count} ({}{cut})",
                examples.join(", ")
            );
            assert_eq!(text.lines().last(), Some(line.as_str()));
        }
    }

    #[test]
    fn the_strong_list_notes_stop_at_the_cap_and_the_cut_is_said() {
        let configured = std::iter::once("n").collect();
        let text = |missing: usize| {
            let list: Vec<String> = (0..missing).map(|at| format!("gone{at}")).collect();
            let config = format!(
                "[roles]\nstrong_driver = n,{}\nstrong_nav = n\n",
                list.join(",")
            );
            joint(&policy(&config), &STRONG, &configured, &[], &[])
        };
        assert_eq!(
            text(1),
            "Pairs: build with review as navigator, in report order; each is a suggestion and no gate.\n\
             no pair stands\n\
             note: [roles] strong_driver names no profile 'gone0'\n"
        );
        for (missing, cut) in [(NOTES_MAX, false), (NOTES_MAX + 1, true)] {
            let text = text(missing);
            let notes = text.matches("\nnote: [roles] strong_driver names").count();
            assert_eq!(notes, NOTES_MAX, "{text}");
            assert_eq!(
                text.ends_with("\nnote: more notes are not shown\n"),
                cut,
                "{text}"
            );
        }
    }

    #[test]
    fn only_the_three_written_efforts_meet_the_navigator_floor() {
        let navigator = |effort: Fact<String>| Shown {
            effort,
            ..shown(Some(claim("OpenAI")), None)
        };
        let stated = |word: &str| Fact::Known(word.to_owned(), Source::AdapterFlag);
        let efforts = [
            "none", "minimal", "low", "medium", "ultra", "High", "high", "xhigh", "max",
        ]
        .map(stated)
        .into_iter()
        .chain([
            Fact::Unknown(String::new()),
            Fact::Ambiguous(vec!["high".to_owned(), "max".to_owned()]),
        ]);
        let mut stood = Vec::new();
        for effort in efforts {
            for class in [Class::Ordinary, Class::Reserved, Class::Bounded] {
                let driver = shown(Some(claim("Anthropic")), None);
                let text = paired(driver, navigator(effort.clone()), class);
                let pair = text.lines().any(|line| line.starts_with("pair d + n "));
                let floor = text.contains("ultra does not count: 1 (d + n)");
                assert_ne!(pair, floor, "{text}");
                if class == Class::Bounded {
                    assert!(pair, "{text}");
                } else if pair {
                    stood.extend(effort.known().cloned());
                }
            }
        }
        assert_eq!(stood, ["high", "high", "xhigh", "xhigh", "max", "max"]);
    }
}
