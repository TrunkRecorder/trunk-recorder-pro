//! Running another program for its answer, for no longer than it may take: a plugin's `--describe`
//! ([`crate::plugins::try_describe`]), an update's trial of the new version ([`crate::update`]).

use std::io::{ErrorKind, Read};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Most of what a program says that's kept, of its stdout and its stderr each.
const MOST: usize = 4 << 20;
/// How long a program may be busy.
const BUSY: Duration = Duration::from_secs(2);

/// What a program that was run said.
pub struct Ran {
    /// None: it ran past its limit, and was killed.
    pub status: Option<ExitStatus>,
    pub out: String,
    pub err: String,
    /// How long starting it took.
    pub spawned: Duration,
}

/// Run `cmd` for at most `limit`, with nothing on its stdin. Err: it couldn't be started, or waited on.
pub fn run(cmd: &mut Command, limit: Duration) -> Result<Ran, String> {
    let t0 = Instant::now();
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = loop {
        match cmd.spawn() {
            // (Linux: one just written isn't run while anything has it open to write, as another program that was started
            // at that moment has, until it runs.)
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && t0.elapsed() < BUSY => std::thread::sleep(Duration::from_millis(20)),
            r => break r.map_err(|e| e.to_string())?,
        }
    };
    let spawned = t0.elapsed();
    // Both pipes are read as it goes, so neither can fill and stall it, and
    // what came is there even if something it started keeps a pipe open.
    type Pipe = (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>);
    let read = |pipe: Option<Box<dyn Read + Send>>| -> Pipe {
        let (buf, (tx, rx)) = (Arc::new(Mutex::new(Vec::new())), mpsc::channel());
        if let Some(mut p) = pipe {
            let buf = buf.clone();
            std::thread::spawn(move || {
                let mut b = [0u8; 4096];
                while let Ok(n @ 1..) = p.read(&mut b) {
                    let mut buf = buf.lock().unwrap();
                    let room = MOST - buf.len();
                    buf.extend_from_slice(&b[..n.min(room)]);
                }
                let _ = tx.send(());
            });
        }
        (buf, rx)
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as _));
    let err = read(child.stderr.take().map(|p| Box::new(p) as _));
    // (The end of each pipe, waited on until `by`: not for whatever still holds one.)
    let got = |(buf, done): Pipe, by: Instant| {
        let _ = done.recv_timeout(by.saturating_duration_since(Instant::now()));
        let b = buf.lock().unwrap();
        String::from_utf8_lossy(&b).into_owned()
    };
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(s);
        }
        if t0.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let by = Instant::now() + Duration::from_secs(1);
    Ok(Ran { status, out: got(out, by), err: got(err, by), spawned })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A program that's still open to be written is waited for, not said to be one that can't be run.
    #[test]
    fn a_program_that_was_just_written_runs() {
        let dir = crate::db::TestDir::new("child-busy");
        let program = dir.join("program");
        // (Not `echo`: on some systems that's one program with the others, which goes by the name it's run by.)
        std::fs::copy("/bin/sh", &program).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let open = std::fs::OpenOptions::new().append(true).open(&program).unwrap();
        assert_eq!(Command::new(&program).spawn().unwrap_err().kind(), ErrorKind::ExecutableFileBusy);
        let closes = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(open);
        });
        assert_eq!(run(Command::new(&program).args(["-c", "echo hi"]), Duration::from_secs(10)).unwrap().out, "hi\n");
        closes.join().unwrap();
    }
}
