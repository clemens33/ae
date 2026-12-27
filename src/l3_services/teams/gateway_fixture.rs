//! What the scripted loopback gateways of the Teams tests share.

use std::io;

/// Whether a scripted gateway goes on after `accept` failed with `why`. An
/// aborted connection or a signal costs one call, never the gateway. Any
/// other error is printed and ends it: no later call of the test is answered.
pub(crate) fn accept_goes_on(why: &io::Error) -> bool {
    let goes_on = matches!(
        why.kind(),
        io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
    );
    if !goes_on {
        eprintln!("fake gateway accept failed: {why}");
    }
    goes_on
}
