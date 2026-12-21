//! Staging and committing. `git commit` runs with the user's terminal attached, so hooks
//! print their output and GPG or SSH signing can ask for a passphrase as usual.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::{Repo, git_path, run, trim_newline};
use crate::error::Error;

/// Name of the file in the git dir that holds the message while committing. It is
/// removed after a successful commit and kept when the commit fails.
pub const MSG_FILE: &str = "COMMITSMITH_MSG";

/// Where the message is kept while committing.
pub fn message_path(repo: &Repo) -> PathBuf {
    repo.git_dir.join(MSG_FILE)
}

/// `git add --all`: stage every change in the working tree, including untracked files.
pub fn stage_all(repo: &Repo) -> Result<(), Error> {
    run(&repo.root, ["add", "--all"])?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    /// Abbreviated hash of the new commit.
    pub hash: String,
}

/// Commit what is staged with `message`, via `git commit -F <file>`.
///
/// git's own output goes to stderr, so stdout stays clean for `--json`. When the commit
/// fails (a hook rejected it, signing failed, ...), the message stays in
/// `<git dir>/COMMITSMITH_MSG` and the error says how to reuse it.
pub fn commit(repo: &Repo, message: &str) -> Result<Committed, Error> {
    let path = message_path(repo);
    std::fs::write(&path, message).map_err(|e| {
        Error::CommitFailed(format!(
            "could not write the message to {}: {e}",
            path.display()
        ))
    })?;

    let status = Command::new(git_path()?)
        .arg("commit")
        .arg("-F")
        .arg(&path)
        .current_dir(&repo.root)
        .stdin(Stdio::inherit())
        .stdout(Stdio::from(std::io::stderr()))
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| Error::CommitFailed(format!("could not run git commit: {e}")))?;

    if !status.success() {
        let code = status
            .code()
            .map(|c| format!(" (exit code {c})"))
            .unwrap_or_default();
        return Err(Error::CommitFailed(format!(
            "git commit failed{code}. Your message is saved in {p}; after fixing the problem, commit it with:\n  git commit -F \"{p}\"",
            p = path.display()
        )));
    }

    let _ = std::fs::remove_file(&path);
    let hash = run(&repo.root, ["rev-parse", "--short", "HEAD"])?;
    Ok(Committed {
        hash: String::from_utf8_lossy(trim_newline(&hash)).into_owned(),
    })
}
