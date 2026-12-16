//! Shutdown with a controlled accept transport and real join handles.
//! Each fixture wait has a deadline so the old one-wake code cannot hang the lane.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::shutdown_with;

const WAIT: Duration = Duration::from_secs(5);
const FIXTURE_WAIT: Duration = Duration::from_secs(15);
const JOIN_CHECK: Duration = Duration::from_millis(100);

fn wait_until_finished(thread: &JoinHandle<()>) {
    let deadline = Instant::now() + WAIT;
    while !thread.is_finished() {
        assert!(Instant::now() < deadline, "SETUP: acceptor did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn check_shutdown(lost_wakes: usize) {
    let stop = AtomicBool::new(false);
    let (wake, incoming) = mpsc::channel::<()>();
    let rescue = wake.clone();
    let (queue, waiting) = mpsc::channel::<()>();
    let acceptor = thread::spawn(move || {
        let _ = incoming.recv_timeout(FIXTURE_WAIT);
        drop(queue);
    });

    // A worker drains only after the acceptor drops its sender. Hold the
    // worker there until the test has checked that shutdown still waits.
    let (release_worker, drain) = mpsc::channel::<()>();
    let drained = Arc::new(AtomicBool::new(false));
    let drained_by_worker = Arc::clone(&drained);
    let worker = thread::spawn(move || {
        let queue_closed =
            waiting.recv_timeout(FIXTURE_WAIT) == Err(mpsc::RecvTimeoutError::Disconnected);
        let released = drain.recv_timeout(FIXTURE_WAIT).is_ok();
        drained_by_worker.store(queue_closed && released, Ordering::SeqCst);
    });

    let (report_wake, accepted) = mpsc::channel();
    let (report_end, ended) = mpsc::channel();
    let coordinator = thread::spawn(move || {
        let mut wakes = 0;
        shutdown_with(&stop, acceptor, vec![worker], |acceptor| {
            assert!(stop.load(Ordering::SeqCst), "woke before setting stop");
            wakes += 1;
            if wakes == lost_wakes + 1 {
                wake.send(()).expect("SETUP: wake receiver");
                // A delivered wake completes the accept before it returns,
                // so no race can require another wake in the control case.
                wait_until_finished(acceptor);
                report_wake.send(()).expect("SETUP: wake observer");
            }
        });
        let _ = report_end.send((wakes, drained.load(Ordering::SeqCst)));
    });

    let delivered = accepted.recv_timeout(WAIT);
    let early_end = delivered.is_ok().then(|| ended.recv_timeout(JOIN_CHECK));
    if delivered.is_err() {
        // Rescue a baseline waiter after measuring the failed retry.
        let _ = rescue.send(());
    }
    let _ = release_worker.send(());
    let result = if let Some(Ok(early)) = early_end {
        Ok(early)
    } else {
        ended.recv_timeout(WAIT)
    };
    if result.is_ok() {
        coordinator.join().expect("shutdown coordinator");
    }

    assert_eq!(delivered, Ok(()), "shutdown never delivered a wake");
    assert_eq!(
        early_end,
        Some(Err(mpsc::RecvTimeoutError::Timeout)),
        "shutdown returned before the worker drained"
    );
    assert_eq!(result, Ok((lost_wakes + 1, true)), "shutdown did not join");
}

#[test]
fn shutdown_retries_a_lost_wake_and_joins_every_thread() {
    check_shutdown(1);
}

#[test]
fn shutdown_needs_one_wake_when_the_first_arrives() {
    check_shutdown(0);
}

#[test]
fn shutdown_does_not_wake_an_acceptor_that_already_ended() {
    let acceptor = thread::spawn(|| {});
    wait_until_finished(&acceptor);
    let (report, ended) = mpsc::channel();
    let coordinator = thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let mut wakes = 0;
        shutdown_with(&stop, acceptor, Vec::new(), |_| wakes += 1);
        let _ = report.send((stop.load(Ordering::SeqCst), wakes));
    });

    assert_eq!(ended.recv_timeout(WAIT), Ok((true, 0)));
    coordinator.join().expect("shutdown coordinator");
}

#[test]
fn shutdown_releases_the_live_acceptor_and_read_workers() {
    use std::net::TcpStream;

    use super::{NoProbe, Options, start};
    use crate::web::clock::SystemClock;
    use crate::web::state::{Read, Source};

    struct Empty;

    impl Source for Empty {
        fn read(&self) -> Read {
            Read::default()
        }
    }

    let running = start(Options {
        port: 0,
        clock: Arc::new(SystemClock),
        source: Arc::new(Empty),
        probe: Arc::new(NoProbe),
        links: Arc::new(|_| {}),
        version: "shutdown-unit".to_owned(),
    })
    .unwrap_or_else(|error| panic!("start: {error}"));

    // Each accept or read thread keeps Shared alive, and Shared owns this flag.
    let stop = Arc::clone(&running.stop);
    let addr = running.addr();
    let (report, ended) = mpsc::channel();
    let coordinator = thread::spawn(move || {
        running.shutdown();
        let owners = Arc::strong_count(&stop);
        if !stop.swap(true, Ordering::SeqCst) {
            // Release a listener left running by a shutdown that did nothing.
            drop(TcpStream::connect_timeout(&addr, WAIT));
        }
        let _ = report.send(owners);
    });

    let owners = ended
        .recv_timeout(FIXTURE_WAIT)
        .expect("public shutdown did not return");
    coordinator.join().expect("shutdown coordinator");
    assert_eq!(owners, 1, "server threads still hold the stop flag");
}
