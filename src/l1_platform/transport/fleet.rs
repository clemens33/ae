//! Fleet process door. The guard survives a terminal signal to the foreground
//! group. Its only control channel is stdin, closed by the kernel on runner death.
use super::{CaptureScratch, command_for};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::FileExt as _;
use std::os::unix::fs::FileTypeExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CAP: usize = 1 << 20;
const GRACE: Duration = Duration::from_secs(5);

fn signal(id: u32, kind: &str) -> io::Result<bool> {
    command_for("/bin/kill", &[kind, "--", &format!("-{id}")], &[], false)
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
}

fn stop(mut groups: BTreeSet<u32>, mut leader: Option<&mut Child>) {
    let start = Instant::now();
    for &id in &groups {
        let _ = signal(id, "-TERM");
    }
    while start.elapsed() < GRACE {
        if let Some(child) = leader.as_mut() {
            let _ = child.try_wait();
        }
        groups.retain(|&id| signal(id, "-0").unwrap_or(true));
        if groups.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for id in groups {
        let _ = signal(id, "-KILL");
    }
}

// Private entry for the guard (no argv) and the pre-registered exec handoff.
pub(crate) fn handoff(args: &[String]) -> io::Result<u8> {
    let refusal = || io::Error::other("expected the fleet runner");
    let mut pipe = std::fs::OpenOptions::new().read(true).open("/dev/stdin")?;
    if !pipe.metadata()?.file_type().is_fifo() {
        return Err(refusal());
    }
    // One unbuffered byte. The rest of the pipe is the prompt for exec.
    let mut start = [0];
    pipe.read_exact(&mut start)?;
    if start != [0xAF] {
        return Err(refusal());
    }
    if let Some((program, tail)) = args.split_first() {
        let why = command_for(program, tail, &[], false)
            .env("AE_FLEET", "job")
            .exec();
        return Err(io::Error::other(format!("{program}: {why}")));
    }
    // The coordinator sends process groups as signed numbers. Its other records
    // are the latest counts and an explicit end. EOF alone means it died.
    let mut groups = BTreeSet::new();
    let mut progress = None;
    for line in io::BufReader::new(pipe).lines().map_while(Result::ok) {
        if line == "done" {
            progress = None;
            break;
        }
        if line.starts_with("ok ")
            && line.len() < 256
            && line.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        {
            progress = Some(line);
            continue;
        }
        let Ok(id) = line.parse::<i32>() else { break };
        if id > 1 {
            groups.insert(id.unsigned_abs());
        } else if id < -1 {
            groups.remove(&id.unsigned_abs());
        }
    }
    stop(groups, None);
    if let Some(counts) = progress {
        // A pipe with no reader must never keep the directory locked.
        let (sent, received) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().spawn(move || {
            let _ = writeln!(io::stderr(), "ae fleet: stopped. {counts}");
            let _ = sent.send(());
        });
        let _ = received.recv_timeout(Duration::from_millis(250));
    }
    Ok(0)
}

pub(crate) struct Guard {
    child: Child,
    pipe: Mutex<Option<ChildStdin>>,
    exe: String,
    launch: Mutex<()>,
}

impl Guard {
    pub(crate) fn start(lock: &std::fs::File) -> io::Result<Self> {
        let exe = crate::shape::resolved_exe()
            .and_then(|path| path.into_os_string().into_string().ok())
            .ok_or_else(|| io::Error::other("cannot locate ae"))?;
        let mut child = command_for(&exe, &["_fleet"], &[("AE_FLEET", "handoff")], false)
            .stdin(Stdio::piped())
            // Keep DIR locked through cleanup even after a hard kill of the coordinator.
            .stdout(Stdio::from(lock.try_clone()?))
            .stderr(Stdio::inherit())
            .process_group(0)
            .spawn()?;
        let ready = child
            .stdin
            .take()
            .ok_or_else(io::Error::last_os_error)
            .and_then(|mut pipe| {
                pipe.write_all(&[0xAF])?;
                if !signal(child.id(), "-0")? {
                    return Err(io::Error::other("cannot signal the guard group"));
                }
                Ok(pipe)
            });
        let pipe = ready.inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })?;
        Ok(Self {
            launch: Mutex::new(()),
            child,
            pipe: Mutex::new(Some(pipe)),
            exe,
        })
    }

    fn register(&self, id: u32, sign: &str) -> io::Result<()> {
        self.send(format!("{sign}{id}\n").as_bytes())
    }

    pub(crate) fn send(&self, record: &[u8]) -> io::Result<()> {
        let mut lock = self
            .pipe
            .lock()
            .map_err(|_| io::Error::other("guard pipe unavailable"))?;
        let pipe = lock.as_mut().ok_or_else(io::Error::last_os_error)?;
        pipe.write_all(record)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.send(b"done\n");
        drop(
            self.pipe
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        );
        let _ = self.child.wait();
    }
}

pub(crate) struct Launch<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub env: &'a [(String, String)],
    pub remove: &'a [&'a str],
    pub cwd: &'a Path,
    pub prompt: Vec<u8>,
    pub timeout: Duration,
}

pub(crate) struct Attempt(pub io::Result<Capture>);

pub(crate) struct Capture {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

// Cloned file handles share an offset. Positional reads leave a late writer alone.
fn capture(file: &File, tail: bool) -> io::Result<Vec<u8>> {
    let len = file.metadata()?.len();
    let mut bytes = vec![0; usize::try_from(len).unwrap_or(CAP).min(CAP)];
    let start = if tail {
        len.saturating_sub(CAP as u64)
    } else {
        0
    };
    file.read_exact_at(&mut bytes, start)?;
    Ok(bytes)
}

fn scratch(tag: &str) -> io::Result<File> {
    let mut tmp = CaptureScratch::tagged(tag).ok_or_else(io::Error::last_os_error)?;
    std::fs::remove_file(&tmp.path)?;
    tmp.path.clear();
    tmp.file.try_clone()
}

impl Guard {
    // A launch error stops dispatch. A completed attempt belongs to its item.
    pub(crate) fn run(&self, job: Launch<'_>) -> io::Result<Attempt> {
        let mut cmd = command_for(&self.exe, &["_fleet", job.program], &[], false);
        for key in [
            "TMUX",
            "TMUX_PANE",
            "AE_SESSION",
            "AE_ORIGIN",
            "AE_DIR",
            "AE_MODE",
            "AE_TMUX_SERVER",
            "AE_TMUX_SERVER_KIND",
            "CODEX_THREAD_ID",
            "CLAUDECODE",
            "CLAUDE_CODE_SESSION",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_MESSAGING_SOCKET",
            "CLAUDE_CODE_MESSAGING_TOKEN",
            "ANTIGRAVITY_LS_ADDRESS",
            "ANTIGRAVITY_CSRF_TOKEN",
            "ANTIGRAVITY_CONVERSATION_ID",
            "ANTIGRAVITY_ROOT_CONVERSATION_ID",
        ]
        .into_iter()
        .chain(job.remove.iter().copied())
        {
            cmd.env_remove(key);
        }
        // Serialize pipe creation and spawn where CLOEXEC is a second syscall.
        let serial = self
            .launch
            .lock()
            .map_err(|_| io::Error::other("launch lock"))?;
        let stdout = scratch("fleet-out")?;
        let stderr = scratch("fleet-err")?;
        let mut child = cmd
            .args(job.args)
            .current_dir(job.cwd)
            .env_remove("PWD")
            .envs(job.env.iter().map(|(key, value)| (key, value)))
            .env("AE_FLEET", "handoff")
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::from(stdout.try_clone()?))
            .stderr(Stdio::from(stderr.try_clone()?))
            .spawn()?;
        drop(cmd);
        drop(serial);
        let id = child.id();
        let began = Instant::now();
        // The group can only wait or die on EOF until registration succeeds.
        let (tx, rx) = std::sync::mpsc::channel();
        let start = self.register(id, "").and_then(|()| {
            let mut input = child.stdin.take().ok_or_else(io::Error::last_os_error)?;
            let prompt = job.prompt;
            std::thread::Builder::new().spawn(move || {
                let sent = input
                    .write_all(&[0xAF])
                    .and_then(|()| input.write_all(&prompt));
                let _ = tx.send(sent.is_ok());
            })
        });
        let _writer = start.inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
            let _ = self.register(id, "-");
        })?;
        Ok(Attempt(self.finish(
            child,
            began,
            job.timeout,
            &stdout,
            &stderr,
            &rx,
        )))
    }

    fn finish(
        &self,
        mut child: Child,
        began: Instant,
        timeout: Duration,
        stdout: &File,
        stderr: &File,
        delivery: &std::sync::mpsc::Receiver<bool>,
    ) -> io::Result<Capture> {
        let id = child.id();
        let over = || {
            [stdout, stderr]
                .iter()
                .any(|f| f.metadata().is_ok_and(|m| m.len() > CAP as u64))
        };
        let exit: io::Result<bool> = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status.success()),
                Err(e) => break Err(e),
                Ok(None) => {}
            }
            if began.elapsed() >= timeout {
                break Err(io::ErrorKind::TimedOut.into());
            }
            if over() {
                break Err(io::Error::other("stream exceeds 1 MiB"));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // A reaped leader can leave workers. Keep the group registered only through cleanup.
        stop(BTreeSet::from([id]), Some(&mut child));
        let _ = child.kill();
        let _ = child.wait();
        let _ = self.register(id, "-");
        let diagnostics = capture(stderr, true).map_or_else(
            |e| e.to_string(),
            |bytes| String::from_utf8_lossy(&bytes).into_owned(),
        );
        let success = exit.map_err(|e| io::Error::new(e.kind(), format!("{e}\n{diagnostics}")))?;
        if over() {
            return Err(io::Error::other(format!(
                "stream exceeds 1 MiB\n{diagnostics}"
            )));
        }
        // A descendant outside the group may hold an unread stdin. Never wait for it.
        let sent = delivery.recv_timeout(Duration::from_millis(50)) == Ok(true);
        let answer = String::from_utf8(capture(stdout, false).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("reading client stdout: {e}\n{diagnostics}"),
            )
        })?);
        Ok(Capture {
            success: success && sent && answer.is_ok(),
            stdout: answer.unwrap_or_default(),
            stderr: diagnostics,
        })
    }
}
