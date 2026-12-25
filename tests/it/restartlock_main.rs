//! The child half of `restartlock_spec`: the real `main` of `src/main.rs`, run
//! beside a thread that prints. `src/main.rs` registers this file for tests
//! alone, because `main` is private to it.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the child reads and writes its own scratch working directory"
)]

use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

#[test]
#[ignore = "run only by restartlock_spec, which holds this child's input open"]
fn the_real_main_runs_beside_a_thread_that_prints() {
    // `main` reads this process's own argv. Any other words would be a launch.
    if std::env::args().nth(1).as_deref() != Some("_quota-feed") {
        return;
    }
    let worker = std::thread::spawn(|| {
        let until = Instant::now() + Duration::from_secs(60);
        while !Path::new("go").exists() {
            if Instant::now() >= until {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::write("printing", "").expect("the worker's mark");
        let _ = writeln!(std::io::stderr(), "a notice from the worker");
    });
    let _code = super::main();
    worker.join().expect("the worker ends");
}
