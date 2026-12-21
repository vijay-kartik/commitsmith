//! Talking to git. Commitsmith runs the `git` command rather than linking libgit2, so the
//! user's own git config, attributes and hooks apply exactly as they would by hand.

pub mod branch;
pub mod changes;
pub mod commit;
pub mod repo;

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::error::Error;
use crate::process;

pub use changes::{Changes, CollectOptions, FileChange, FileStatus, Omitted, Source};
pub use repo::{Operation, Repo};

#[derive(Debug)]
pub(crate) struct GitOutput {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl GitOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

pub(crate) fn git_path() -> Result<&'static Path, Error> {
    static GIT: OnceLock<Option<PathBuf>> = OnceLock::new();
    GIT.get_or_init(|| process::locate("git"))
        .as_deref()
        .ok_or_else(|| Error::Git("git was not found on PATH (see `smith doctor`)".into()))
}

/// Run `git args...` in `dir` and return whatever it produced, whatever its exit code.
pub(crate) fn run_raw<I, S>(dir: &Path, args: I, stdin: Option<&[u8]>) -> Result<GitOutput, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new(git_path()?);
    cmd.args(args)
        .current_dir(dir)
        // English messages, so errors such as "not a git repository" can be recognised.
        .env("LC_ALL", "C")
        .env("LANGUAGE", "C")
        // Read-only commands should never take index.lock away from the user's own git.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Git(format!("could not run git: {e}")))?;
    if let Some(input) = stdin {
        let mut pipe = child.stdin.take().expect("stdin is piped");
        pipe.write_all(input)
            .map_err(|e| Error::Git(format!("could not write to git: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| Error::Git(format!("could not run git: {e}")))?;
    Ok(GitOutput {
        code: out.status.code(),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Run `git args...` in `dir` and return its stdout, failing on a non-zero exit.
pub(crate) fn run<I, S>(dir: &Path, args: I) -> Result<Vec<u8>, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<S> = args.into_iter().collect();
    let out = run_raw(dir, &args, None)?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(failed(&args, &out))
    }
}

pub(crate) fn failed<S: AsRef<OsStr>>(args: &[S], out: &GitOutput) -> Error {
    let cmd: Vec<String> = args
        .iter()
        .map(|a| a.as_ref().to_string_lossy().into_owned())
        .collect();
    let reason = out
        .stderr
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no error output")
        .trim();
    Error::Git(format!("`git {}` failed: {reason}", cmd.join(" ")))
}

/// A path as git printed it. On Unix git prints raw bytes, so non-UTF-8 names survive.
pub(crate) fn bytes_to_path(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Strip one trailing newline (and a carriage return before it).
pub(crate) fn trim_newline(bytes: &[u8]) -> &[u8] {
    let b = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    b.strip_suffix(b"\r").unwrap_or(b)
}

/// A git config value as git resolves it for `dir`, or `None` when it isn't set.
pub(crate) fn config_value(dir: &Path, key: &str) -> Option<String> {
    let out = run_raw(dir, ["config", "--get", key], None).ok()?;
    if !out.success() {
        return None;
    }
    let value = String::from_utf8_lossy(trim_newline(&out.stdout)).into_owned();
    (!value.is_empty()).then_some(value)
}
