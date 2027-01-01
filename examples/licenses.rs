//! just licenses regenerates both notices. The merge gate uses the same source reader.
#[path = "../tests/it/gate/licenses.rs"]
mod licenses;

fn main() {
    let check = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("check") => true,
        _ => panic!("usage: just licenses [check]"),
    };
    #[allow(
        clippy::disallowed_types,
        reason = "only this example resolves Cargo's locked target graphs"
    )]
    let cargo = |args: &[&str]| {
        std::process::Command::new(env!("CARGO"))
            .args(args)
            .output()
    };
    licenses::generate(cargo, check);
}
