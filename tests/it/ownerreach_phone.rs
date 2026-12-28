// Frozen helper of the ownerreach addenda. Include it inside their modules, never at EOF of a spec.
//
// The bridge covers the session of the PROVEN orchestrator, and another session only when the
// setting `also` names it. So each journal is judged alone, with the pump of the product. What the
// journal of the orchestrator gives is on the phone in each scope. What the own journal of a session
// gives comes on top of it with `also`.

/// The overlay of the state root `root`, and the rows of the meta that make its session
/// `orchestrator` the proven one.
fn role_rows(root: &std::path::Path) -> String {
    let overlay = root.join("orchestrator.config");
    std::fs::write(&overlay, "[workspace]\n").expect("SETUP: the overlay of the orchestrator");
    format!("meta_agent=true\nlocal_config={}\n", overlay.display())
}

/// A phone that accepts each message.
#[derive(Default)]
struct Phone(std::cell::RefCell<Vec<String>>);

impl ae::telegram::Deliver for Phone {
    type Failure = std::convert::Infallible;

    fn deliver(&self, row: &ae::telegram::Row<'_>) -> Result<(), Self::Failure> {
        self.0.borrow_mut().push(row.text.to_owned());
        Ok(())
    }
}

/// The messages with the words `about` that the journal in `dir` gives to the phone while the scope
/// of the bridge covers that session. A further call gives only what is new.
fn phone_gets(dir: &std::path::Path, about: &str) -> Vec<String> {
    if !dir.join("events.jsonl").exists() {
        return Vec::new();
    }
    let label = dir.file_name().expect("SETUP: the name of a session");
    let watch = ae::telegram::Watch {
        pair: vec!["lead".to_owned(), "colead".to_owned()],
        since: i64::MIN,
        echoes: ae::telegram::Echoes::default(),
    };
    let phone = Phone::default();
    let pass =
        ae::telegram::Outbound::watching(dir, label.to_string_lossy(), watch).pump_with(&phone);
    assert!(pass.failure.is_none(), "the bridge reads {}", dir.display());
    let mut sent = phone.0.into_inner();
    sent.retain(|text| text.contains(about));
    sent
}
