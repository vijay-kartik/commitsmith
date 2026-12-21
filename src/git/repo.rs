//! Finding the repository and checking that it is in a state we can commit in.

use std::fmt;
use std::path::{Path, PathBuf};

use super::{bytes_to_path, failed, run, run_raw, trim_newline};
use crate::error::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// Top of the working tree.
    pub root: PathBuf,
    /// The git directory for this working tree (differs from `root/.git` in worktrees).
    pub git_dir: PathBuf,
    /// Current branch, or `None` on a detached HEAD.
    pub branch: Option<String>,
    /// False before the first commit.
    pub has_commits: bool,
}

/// A git operation that writes its own commit message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Operation::Merge => "merge",
            Operation::Rebase => "rebase",
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
        })
    }
}

impl Repo {
    /// Find the repository that contains `start`, the way git itself does.
    pub fn discover(start: &Path) -> Result<Repo, Error> {
        if !start.is_dir() {
            return Err(Error::Usage(format!(
                "{} is not a directory",
                start.display()
            )));
        }
        let args = ["rev-parse", "--show-toplevel", "--absolute-git-dir"];
        let out = run_raw(start, args, None)?;
        if !out.success() {
            if out.stderr.contains("not a git repository") {
                return Err(Error::NotARepo(format!(
                    "{} is not inside a git repository",
                    start.display()
                )));
            }
            if out.stderr.contains("must be run in a work tree") {
                return Err(Error::NotARepo(format!(
                    "{} is not inside a git working tree",
                    start.display()
                )));
            }
            return Err(failed(&args, &out));
        }
        let mut lines = out.stdout.split(|&b| b == b'\n');
        let root = lines.next().map(trim_newline).unwrap_or_default();
        let git_dir = lines.next().map(trim_newline).unwrap_or_default();
        if root.is_empty() || git_dir.is_empty() {
            return Err(Error::Git("`git rev-parse` gave no repository path".into()));
        }
        let root = bytes_to_path(root);
        let git_dir = bytes_to_path(git_dir);

        let branch = run_raw(&root, ["symbolic-ref", "--quiet", "--short", "HEAD"], None)?;
        let branch = branch
            .success()
            .then(|| String::from_utf8_lossy(trim_newline(&branch.stdout)).into_owned());

        let head = run_raw(
            &root,
            ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
            None,
        )?;

        Ok(Repo {
            root,
            git_dir,
            branch,
            has_commits: head.success(),
        })
    }

    /// A merge, rebase, cherry-pick or revert that is waiting to be finished.
    pub fn operation_in_progress(&self) -> Option<Operation> {
        let has = |name: &str| self.git_dir.join(name).exists();
        if has("rebase-merge") || has("rebase-apply") {
            Some(Operation::Rebase)
        } else if has("MERGE_HEAD") {
            Some(Operation::Merge)
        } else if has("CHERRY_PICK_HEAD") {
            Some(Operation::CherryPick)
        } else if has("REVERT_HEAD") {
            Some(Operation::Revert)
        } else {
            None
        }
    }

    /// Refuse to run during an operation that writes its own message, unless forced.
    pub fn ensure_no_operation(&self, force: bool) -> Result<(), Error> {
        match self.operation_in_progress() {
            Some(op) if !force => Err(Error::OperationInProgress(op)),
            _ => Ok(()),
        }
    }

    /// Subjects of the last `n` commits, newest first, so the model can match the repo's style.
    pub fn recent_subjects(&self, n: usize) -> Result<Vec<String>, Error> {
        if !self.has_commits || n == 0 {
            return Ok(Vec::new());
        }
        let out = run(
            &self.root,
            ["log", "--no-color", &format!("-{n}"), "--format=%s"],
        )?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect())
    }

    /// One line for the user: where we are and on which branch.
    pub fn describe(&self) -> String {
        let branch = match (&self.branch, self.has_commits) {
            (Some(b), true) => format!("branch: {b}"),
            (Some(b), false) => format!("branch: {b}, no commits yet"),
            (None, _) => "detached HEAD".to_string(),
        };
        format!("{} ({branch})", self.root.display())
    }
}
