//! SCRATCH probe [DEBUG-fx]: which loopback ports time out for this account. Never part of the slice.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KNOWN: [u16; 12] = [
    22, 49168, 49204, 55604, 55603, 55252, 55104, 55564, 50000, 50001, 61257, 58477,
];

fn dest(port: u16) -> String {
    match TcpListener::bind(("127.0.0.1", port)) {
        Err(error) => format!("dest {port}: bind {error}"),
        Ok(listener) => {
            let addr = listener.local_addr().expect("addr");
            let start = Instant::now();
            let result = TcpStream::connect_timeout(&addr, Duration::from_secs(4));
            format!(
                "dest {port}: connect {} after {:?}",
                result.map_or_else(|error| format!("ERR {error}"), |_| "ok".to_owned()),
                start.elapsed()
            )
        }
    }
}

fn src(source: u16, listener: SocketAddr) -> String {
    let start = Instant::now();
    let out = Command::new("/usr/bin/nc")
        .args(["-z", "-w", "4", "-s", "127.0.0.1", "-p"])
        .arg(source.to_string())
        .arg("127.0.0.1")
        .arg(listener.port().to_string())
        .output()
        .expect("nc");
    format!(
        "src {source}: nc {} after {:?} {}",
        out.status,
        start.elapsed(),
        String::from_utf8_lossy(&out.stderr).trim()
    )
}

fn known() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listener");
    let addr = listener.local_addr().expect("addr");
    let mut report = String::new();
    for port in KNOWN {
        report.push_str(&format!("[DEBUG-fx] {}\n", dest(port)));
    }
    for port in KNOWN {
        report.push_str(&format!("[DEBUG-fx] {}\n", src(port, addr)));
    }
    format!("[DEBUG-fx] REPORT known\n{report}")
}

fn dest_scan() -> String {
    let blocked = Arc::new(Mutex::new(Vec::new()));
    let used = Arc::new(Mutex::new(0_u32));
    let handles: Vec<_> = (0..8_u32)
        .map(|worker| {
            let blocked = Arc::clone(&blocked);
            let used = Arc::clone(&used);
            std::thread::spawn(move || {
                let mut port = 1024 + worker;
                while port < 65535 {
                    match TcpListener::bind(("127.0.0.1", u16::try_from(port).expect("port"))) {
                        Err(_) => *used.lock().expect("lock") += 1,
                        Ok(listener) => {
                            let addr = listener.local_addr().expect("addr");
                            if TcpStream::connect_timeout(&addr, Duration::from_millis(600))
                                .is_err()
                            {
                                blocked.lock().expect("lock").push(port);
                            }
                        }
                    }
                    port += 8;
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join");
    }
    let mut list = blocked.lock().expect("lock").clone();
    list.sort_unstable();
    format!(
        "[DEBUG-fx] REPORT dest-scan blocked={list:?} in-use={}",
        used.lock().expect("lock")
    )
}

fn src_scan() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listener");
    let addr = listener.local_addr().expect("addr");
    let blocked = Arc::new(Mutex::new(Vec::new()));
    let handles: Vec<_> = (0..8_u32)
        .map(|worker| {
            let blocked = Arc::clone(&blocked);
            std::thread::spawn(move || {
                let mut port = 49152 + worker;
                while port < 65535 {
                    let ok = Command::new("/usr/bin/nc")
                        .args(["-z", "-w", "1", "-s", "127.0.0.1", "-p"])
                        .arg(port.to_string())
                        .arg("127.0.0.1")
                        .arg(addr.port().to_string())
                        .status()
                        .is_ok_and(|status| status.success());
                    if !ok {
                        blocked.lock().expect("lock").push(port);
                    }
                    port += 8;
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join");
    }
    let mut list = blocked.lock().expect("lock").clone();
    list.sort_unstable();
    format!("[DEBUG-fx] REPORT src-scan failed={list:?}")
}

#[test]
fn flakefix_probe_all() {
    let a = known();
    eprintln!("{a}");
    let b = dest_scan();
    eprintln!("{b}");
    let c = src_scan();
    eprintln!("{c}");
    panic!("{a}\n{b}\n{c}");
}
