/// Child-process helper: run a command to completion with a hard deadline.
///
/// `Command::output()` waits forever. A hung `mo`, `docker` or `brew` would
/// freeze a scan or a flush with no way out, so every external tool goes
/// through here instead. Output pipes are drained on their own threads so a
/// chatty child can never dead-lock against a full pipe buffer.

use anyhow::{Context, Result};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct CmdOutput {
    /// None when the process was killed by a signal (including our timeout).
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl CmdOutput {
    pub fn success(&self) -> bool {
        !self.timed_out && self.code == Some(0)
    }

    /// stdout followed by stderr — for showing a tool's full report.
    pub fn combined(&self) -> String {
        let mut s = self.stdout.clone();
        if !self.stderr.trim().is_empty() {
            if !s.is_empty() && !s.ends_with('\n') {
                s.push('\n');
            }
            s.push_str(&self.stderr);
        }
        s
    }
}

/// Run `cmd` with stdin closed, capturing output, killing it at `timeout`.
pub fn run_with_timeout(cmd: Command, timeout: Duration) -> Result<CmdOutput> {
    run_with_stdin(cmd, Stdio::null(), timeout)
}

/// Like `run_with_timeout`, with the child's stdin connected to `stdin`
/// (typically an open file holding a prompt too long for an argument).
pub fn run_with_stdin(mut cmd: Command, stdin: Stdio, timeout: Duration) -> Result<CmdOutput> {
    let program = cmd.get_program().to_string_lossy().to_string();
    let mut child = cmd
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Failed to start `{program}`"))?;

    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out_t = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err_t = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait().with_context(|| format!("Failed to wait for `{program}`"))? {
            Some(status) => break Some(status),
            // A cancelled scan must not wait for its helper process: treat it
            // exactly like a deadline (scan_ctl discards the result anyway).
            None if Instant::now() >= deadline || crate::scan_ctl::cancelled() => {
                timed_out = true;
                let _ = child.kill();
                break child.wait().ok();
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    };

    let stdout = String::from_utf8_lossy(&out_t.join().unwrap_or_default()).to_string();
    let stderr = String::from_utf8_lossy(&err_t.join().unwrap_or_default()).to_string();

    Ok(CmdOutput {
        code: if timed_out { None } else { status.and_then(|s| s.code()) },
        stdout,
        stderr,
        timed_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_exit_code() {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "echo out; echo err >&2; exit 3"]);
        let o = run_with_timeout(c, Duration::from_secs(10)).unwrap();
        assert_eq!(o.code, Some(3));
        assert_eq!(o.stdout.trim(), "out");
        assert_eq!(o.stderr.trim(), "err");
        assert!(!o.success());
        assert!(!o.timed_out);
    }

    #[test]
    fn kills_a_hung_process_at_the_deadline() {
        let mut c = Command::new("/bin/sleep");
        c.arg("30");
        let started = Instant::now();
        let o = run_with_timeout(c, Duration::from_millis(300)).unwrap();
        assert!(o.timed_out);
        assert!(!o.success());
        assert!(started.elapsed() < Duration::from_secs(5), "timeout did not fire");
    }

    #[test]
    fn a_cancelled_scan_kills_its_helper_process() {
        let started = Instant::now();
        let worker = std::thread::spawn(|| {
            crate::scan_ctl::run("t-proc-cancel", None, || {
                let mut c = Command::new("/bin/sleep");
                c.arg("30");
                run_with_timeout(c, Duration::from_secs(60))
            })
        });
        // wait until the job exists, then cancel it
        while !crate::scan_ctl::cancel("t-proc-cancel") {
            std::thread::sleep(Duration::from_millis(5));
            assert!(started.elapsed() < Duration::from_secs(5));
        }
        assert!(worker.join().unwrap().is_err());
        assert!(started.elapsed() < Duration::from_secs(5), "the child kept the scan alive");
    }

    #[test]
    fn large_output_on_both_pipes_does_not_deadlock() {
        // ~1 MB on each pipe — far beyond the 64 KB pipe buffer.
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "i=0; while [ $i -lt 20000 ]; do echo 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'; echo 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb' >&2; i=$((i+1)); done"]);
        let o = run_with_timeout(c, Duration::from_secs(60)).unwrap();
        assert!(o.success(), "exit {:?} timed_out {}", o.code, o.timed_out);
        assert_eq!(o.stdout.lines().count(), 20000);
        assert_eq!(o.stderr.lines().count(), 20000);
    }

    #[test]
    fn missing_binary_is_an_error_not_a_panic() {
        let c = Command::new("/nonexistent/definitely-not-here");
        assert!(run_with_timeout(c, Duration::from_secs(1)).is_err());
    }

    #[test]
    fn stdin_is_closed_so_prompts_cannot_hang() {
        // `cat` with an open stdin would wait forever; with it closed it exits.
        let c = Command::new("/bin/cat");
        let o = run_with_timeout(c, Duration::from_secs(10)).unwrap();
        assert!(o.success());
    }
}
