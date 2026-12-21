//! Running external programs (git, claude, codex) portably.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use wait_timeout::ChildExt;

/// Find a program on PATH. On Windows this also finds `.cmd`/`.bat` shims
/// such as the ones npm installs for `claude` and `codex`.
pub fn locate(program: &str) -> Option<PathBuf> {
    which::which(program).ok()
}

#[derive(Debug)]
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Run `program args...` and capture its output, killing it after `timeout`.
pub fn run_with_timeout<I, S>(program: &Path, args: I, timeout: Duration) -> anyhow::Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(program, args, None, None, timeout)
}

/// Run `program args...` in `cwd` (or the current directory), feed it `stdin`, and
/// capture its output, killing it after `timeout`.
pub fn run<I, S>(
    program: &Path,
    args: I,
    cwd: Option<&Path>,
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> anyhow::Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn()?;

    // Write stdin on its own thread: a large prompt can fill the pipe before the child
    // starts reading, and a child that exits without reading must not fail the run.
    let in_t = match (stdin, child.stdin.take()) {
        (Some(input), Some(mut pipe)) => {
            let input = input.to_vec();
            Some(std::thread::spawn(move || {
                let _ = pipe.write_all(&input);
                // Dropping the pipe closes it, so the child sees end of input.
            }))
        }
        _ => None,
    };

    // Drain both pipes on separate threads so neither fills up and blocks the child.
    let mut out = child.stdout.take().expect("stdout is piped");
    let mut err = child.stderr.take().expect("stderr is piped");
    let out_t = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out.read_to_end(&mut s);
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = err.read_to_end(&mut s);
        s
    });

    let status = match child.wait_timeout(timeout)? {
        Some(status) => status,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TimedOut(timeout).into());
        }
    };
    if let Some(t) = in_t {
        let _ = t.join();
    }

    Ok(Output {
        success: status.success(),
        stdout: String::from_utf8_lossy(&out_t.join().unwrap_or_default()).into_owned(),
        stderr: String::from_utf8_lossy(&err_t.join().unwrap_or_default()).into_owned(),
    })
}

/// The child ran longer than its timeout and was killed.
#[derive(Debug, Clone, Copy)]
pub struct TimedOut(pub Duration);

impl std::fmt::Display for TimedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "timed out after {}s", self.0.as_secs())
    }
}

impl std::error::Error for TimedOut {}
