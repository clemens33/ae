#![no_main]

use ae::forkid::{Parent, Process, named, parent};
use libfuzzer_sys::fuzz_target;
use std::path::Path;

const ID: &str = "22222222-2222-4222-8222-222222222222";
const WORK: &str = "/w";

// Claude's record of a running process and the first rows of a conversation
// file: another program's files, read to say where a seat works. No bytes may
// panic, a name is always a canonical id, one record never proves two starts,
// and a copy never names itself.
fuzz_target!(|data: &[u8]| {
    let canonical = |id: &str| {
        id.len() == 36
            && id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f' | b'-'))
    };
    for born in [1_798_122_408, 24_857_997] {
        let process = Process { pid: 194, born };
        if let Some(id) = named(data, process, Path::new(WORK)) {
            assert!(canonical(&id));
            let later = Process {
                born: born + 1,
                ..process
            };
            assert_eq!(named(data, later, Path::new(WORK)), None);
            assert_eq!(named(data, process, Path::new("/other")), None);
        }
    }
    if let Parent::Of(from) = parent(ID, data) {
        assert!(canonical(&from) && from != ID);
    }
});
