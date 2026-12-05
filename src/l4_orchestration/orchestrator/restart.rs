//! The orchestrator seat's restart, on the owner's own order alone: from the
//! phone, or from an agent seat that cites the owner's stored words. It stops
//! the seat's session when it runs and starts it from its record. It sends no
//! key and no text into a pane and clears no draft: a restart ends the pane,
//! and an unsent draft goes with it.

use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::inventory::ServerId;
use crate::lifecycle::{self, bound};
use crate::meta::{self, ServerSelector};
use crate::telegram::bridge::Census;
use crate::telegram::inbound::{Recover, Restart, Restarted};
use crate::tmux::StopProbe;

/// The opening row of one order, in the seat's own journal.
const ORDERED_ACTION: &str = "orchestrator-restart";

/// What the order came to, in the same journal.
const RESULT_ACTION: &str = "orchestrator-restart-result";

/// The reason the stop records.
const REASON: &str = "the owner ordered a restart";

/// What an order allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    /// Stop a running seat and start it; start a stopped one.
    Restart,
    /// Start a stopped seat; a running one is refused.
    Start,
}

/// How a stopped orchestrator is started. The shell holds the launch inputs.
pub(crate) trait Launcher: Send + Sync {
    /// What a start needs and can be read before anything is stopped.
    fn ready(&self) -> Result<(), String>;

    /// Start the stopped session `name`, proven to be `uuid` under its
    /// lifecycle lock, on the owner input `input`.
    fn start(&self, name: &str, uuid: &str, input: &str) -> Result<(), String>;
}

/// The whole owner words that order a restart, and the one act each names.
const ORDERS: [(&str, Act); 6] = [
    ("restart orchestrator", Act::Restart),
    ("restart the orchestrator", Act::Restart),
    ("orchestrator neu starten", Act::Restart),
    ("start orchestrator", Act::Start),
    ("start the orchestrator", Act::Start),
    ("starte orchestrator", Act::Start),
];

/// The act the owner words `words` order: the whole of them is one order, in
/// any letter case, with at most one closing `.` or `!`. Words that only
/// mention a restart order nothing.
fn ordered(words: &str) -> Option<Act> {
    let words = words.trim();
    let words = words.strip_suffix(['.', '!']).unwrap_or(words);
    ORDERS
        .iter()
        .find(|(order, _)| words.eq_ignore_ascii_case(order))
        .map(|(_, act)| *act)
}

/// The act the proven owner words `words` of input `id` order a seat to carry
/// out.
///
/// # Errors
///
/// Why they order nothing.
pub(crate) fn seat_act(id: &str, words: &str) -> Result<Act, String> {
    ordered(words).ok_or_else(|| {
        let orders = ORDERS.map(|(order, _)| format!("'{order}'")).join(", ");
        format!("owner input {id} orders no restart: its whole words must be one of {orders}")
    })
}

/// One order and who gave it.
pub(crate) struct Order<'a> {
    pub(crate) act: Act,
    /// The owner input that gave it: each row's `ref`.
    pub(crate) input: &'a str,
    /// The id the asker named it by, in the reply and in each row.
    pub(crate) request: &'a str,
    /// Who asked, as one observation placed the caller.
    pub(crate) asker: &'a bound::Seen,
    /// The asking seat's session uuid; an order never restarts its asker's
    /// own session.
    pub(crate) own: Option<&'a str>,
}

/// Carry out `order` on the one session the role census proves. `spend` records
/// the order as used, after every proof and before the first effect.
pub(crate) fn run(
    root: &Path,
    census: Census,
    launcher: &dyn Launcher,
    order: &Order<'_>,
    spend: impl FnOnce() -> Result<(), String>,
) -> Restarted {
    let proved = Target::prove(root, census, order)
        .and_then(|target| launcher.ready().and_then(|()| spend()).map(|()| target));
    match proved {
        Ok(target) => target.carry_out(root, launcher, order),
        Err(why) => refused(&why),
    }
}

/// The reply to an order nothing was done for.
pub(crate) fn refused(why: &str) -> Restarted {
    Restarted {
        done: false,
        text: format!("ae: restart REFUSED — {why}. Nothing was changed."),
    }
}

/// The orchestrator's session, as proved before anything acts.
struct Target {
    name: String,
    uuid: String,
    running: bool,
}

impl Target {
    /// The session the census proves, its identity as its record names it, and
    /// whether it runs. Every doubt is a refusal.
    fn prove(root: &Path, census: Census, order: &Order<'_>) -> Result<Self, String> {
        let name = census(root)
            .map_err(|why| format!("the orchestrator seat cannot be proven ({why})"))?
            .ok_or_else(|| "no session records the orchestrator role".to_owned())?;
        let dir = lifecycle::sessions_dir(root).join(&name);
        let bytes = meta::read_bytes(&dir)
            .map_err(|_| format!("ae cannot read the metadata of '{name}'"))?;
        let uuid = meta::sole_value(&bytes, "session_id")
            .map(|value| crate::archive::canonical_uuid(&String::from_utf8_lossy(value)))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("'{name}' records no single session uuid"))?;
        if order.own == Some(uuid.as_str()) {
            return Err("the orchestrator seat never restarts its own session".to_owned());
        }
        let ServerSelector::Positive(selector) = lifecycle::server_of(&bytes) else {
            return Err(format!(
                "'{name}' has no positive server record, so ae cannot tell which tmux server owns it"
            ));
        };
        let server = ServerId::Selected(selector);
        // The resume's own absence proof, which also reads a seat a host reboot
        // stopped; anything short of it must prove the live session whole.
        let running = match crate::session_launch::resume_absence(&server, &name, &dir).0 {
            StopProbe::Absent => false,
            StopProbe::Present | StopProbe::Unknown => {
                match bound::prove(&dir, &name, &uuid, "restart") {
                    bound::Proof::Proven { .. } => true,
                    bound::Proof::Absent { .. } => false,
                    bound::Proof::Refused(why) => return Err(why),
                }
            }
        };
        if running && order.act == Act::Start {
            return Err(
                "the orchestrator is running, and these words only start a stopped one".to_owned(),
            );
        }
        Ok(Self {
            name,
            uuid,
            running,
        })
    }

    /// Journal the order, act, and journal what it came to.
    fn carry_out(&self, root: &Path, launcher: &dyn Launcher, order: &Order<'_>) -> Restarted {
        let how = if self.running {
            "stop then start"
        } else {
            "start"
        };
        let ordered = format!("request {}: {how} ordered by the owner", order.request);
        if let Err(why) = self.journal(root, order, ORDERED_ACTION, &ordered) {
            return refused(&format!("the order could not be journaled ({why})"));
        }
        let mut restarted = self.act(root, launcher, order);
        let came_to = format!("request {}: {}", order.request, restarted.text);
        if let Err(why) = self.journal(root, order, RESULT_ACTION, &came_to) {
            let _ = write!(
                restarted.text,
                "\nWarning: ae could not record the result ({why})."
            );
        }
        restarted
    }

    fn journal(
        &self,
        root: &Path,
        order: &Order<'_>,
        action: &str,
        summary: &str,
    ) -> Result<(), String> {
        let row = order
            .asker
            .row((&self.name, &self.uuid), action, order.input, summary);
        crate::store::open(&lifecycle::sessions_dir(root).join(&self.name))
            .append_event(&row)
            .map_err(|why| why.to_string())
    }

    /// The stop, when it runs, and the start. Nothing starts after a stop that
    /// is not proven.
    fn act(&self, root: &Path, launcher: &dyn Launcher, order: &Order<'_>) -> Restarted {
        let Self { name, uuid, .. } = self;
        if self.running {
            match bound::owner_stop(root, (name, uuid), order.asker, REASON) {
                Ok(()) => {}
                Err(bound::Unstopped::Refused(why)) => return refused(&why),
                Err(bound::Unstopped::Unproven(why)) => {
                    return Restarted {
                        done: false,
                        text: format!(
                            "ae: restart FAILED — the stop ran and ae cannot prove the \
                             orchestrator stopped, so nothing was started: {why}"
                        ),
                    };
                }
            }
        }
        let request = order.request;
        let (done, text) = match launcher.start(name, uuid, order.input) {
            Ok(()) if self.running => (
                true,
                format!(
                    "Orchestrator restarted ({request}): session '{name}' was stopped and started \
                     again from its record. Any unsent draft in its composer is lost."
                ),
            ),
            Ok(()) => (
                true,
                format!(
                    "Orchestrator started ({request}): session '{name}' was stopped and runs again."
                ),
            ),
            Err(why) => {
                let was = if self.running { "was" } else { "is" };
                (
                    false,
                    format!(
                        "ae: restart FAILED — the orchestrator {was} stopped and the start failed: \
                         {why}"
                    ),
                )
            }
        };
        Restarted { done, text }
    }
}

/// The owner's order from the phone. The bridge claims it before asking.
pub(crate) struct Phone {
    root: PathBuf,
    census: Census,
    launcher: Arc<dyn Launcher>,
}

impl Phone {
    pub(crate) fn new(root: PathBuf, census: Census, launcher: Arc<dyn Launcher>) -> Self {
        Self {
            root,
            census,
            launcher,
        }
    }
}

impl fmt::Debug for Phone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Phone")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Recover for Phone {
    fn restart(&self, order: &Restart) -> Restarted {
        // The owner, outside every pane.
        let asker = bound::observe(&self.root, &bound::Caller::Outside);
        let order = Order {
            act: Act::Restart,
            input: &order.input_id,
            request: &order.input_id,
            asker: &asker,
            own: None,
        };
        run(
            &self.root,
            self.census,
            self.launcher.as_ref(),
            &order,
            || Ok(()),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::{Act, Launcher, Phone, ordered, seat_act};
    use crate::telegram::inbound::{Recover, Restart};

    struct NeverStarts;

    impl Launcher for NeverStarts {
        fn ready(&self) -> Result<(), String> {
            panic!("an unproven seat was readied")
        }

        fn start(&self, _name: &str, _uuid: &str, _input: &str) -> Result<(), String> {
            panic!("an unproven seat was started")
        }
    }

    fn two_claims(_root: &Path) -> Result<Option<String>, String> {
        Err("two sessions claim the role".to_owned())
    }

    #[test]
    fn a_phone_order_for_an_unproven_seat_is_refused_with_the_census_reason() {
        let phone = Phone::new("/no-such-ae-home".into(), two_claims, Arc::new(NeverStarts));
        let came_to = phone.restart(&Restart {
            input_id: "tg:7".to_owned(),
        });
        assert!(!came_to.done);
        assert!(
            came_to.text.contains("REFUSED")
                && came_to.text.contains("two sessions claim the role")
                && came_to.text.ends_with("Nothing was changed."),
            "{}",
            came_to.text
        );
        assert!(format!("{phone:?}").contains("/no-such-ae-home"));
    }

    #[test]
    fn only_a_whole_order_orders_and_a_start_word_never_restarts() {
        for (words, act) in [
            ("restart orchestrator", Act::Restart),
            (" Restart The Orchestrator. ", Act::Restart),
            ("ORCHESTRATOR NEU STARTEN!", Act::Restart),
            ("start orchestrator", Act::Start),
            ("start the orchestrator.", Act::Start),
            ("Starte orchestrator!", Act::Start),
        ] {
            assert_eq!(ordered(words), Some(act), "{words:?}");
        }
        for words in [
            "",
            "restart",
            "orchestrator",
            "do not restart orchestrator",
            "restart orchestrator?",
            "restart orchestrator!!",
            "restart orchestrator now",
            "please restart the orchestrator",
            "restart  orchestrator",
            "restart orchestrator\nand more",
        ] {
            assert_eq!(ordered(words), None, "{words:?}");
        }
    }

    #[test]
    fn words_that_order_nothing_are_refused_with_the_orders() {
        assert_eq!(seat_act("id", "starte orchestrator"), Ok(Act::Start));
        let other = seat_act("id", "restart").expect_err("no order");
        assert!(other.contains("input id orders no restart"), "{other}");
        assert!(other.contains("'restart orchestrator'"), "{other}");
    }
}
