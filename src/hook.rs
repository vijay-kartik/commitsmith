//! `smith hook`: a `prepare-commit-msg` hook that puts a drafted message in the editor that a
//! plain `git commit` opens.
//!
//! This module installs and removes the hook script and edits git's message file. Drafting is
//! done by the caller, which must never make the commit fail.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::git::{self, Repo};

/// Set to `0` to commit once without a draft: `COMMITSMITH_HOOK=0 git commit`.
pub const HOOK_ENV: &str = "COMMITSMITH_HOOK";

const NAME: &str = "prepare-commit-msg";

/// The line to add to a hook that already exists.
const MANUAL_LINE: &str = r#"smith hook run "$@" || true"#;

/// Only Ctrl-C (130) stops the commit. Any other failure, such as an older smith that doesn't
/// know `hook`, leaves the user with git's usual empty message.
const SCRIPT: &str = r#"#!/bin/sh
# Installed by `smith hook install`. Remove it with `smith hook uninstall`.
if ! command -v smith >/dev/null 2>&1; then
  echo "smith is not on PATH, so there is no drafted message." >&2
  exit 0
fi
smith hook run "$@"
[ $? -ne 130 ]
"#;

/// What [`install`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    New(PathBuf),
    Already(PathBuf),
}

/// Install the hook in the repository's hooks directory. A hook that smith didn't write is
/// never touched.
pub fn install(repo: &Repo) -> Result<Installed, Error> {
    let dir = hooks_dir(repo)?;
    if !belongs_to(repo, &dir)? {
        return Err(Error::Usage(format!(
            "core.hooksPath is {}, outside this repository, so a hook there could run for other repositories too. To use it anyway, add this line to {NAME} there:\n  {MANUAL_LINE}",
            dir.display()
        )));
    }
    let path = dir.join(NAME);
    let failed = |e: std::io::Error| {
        Error::Other(anyhow::anyhow!("could not write {}: {e}", path.display()))
    };
    std::fs::create_dir_all(&dir).map_err(failed)?;

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o755);
    }
    match options.open(&path) {
        Ok(mut file) => {
            file.write_all(SCRIPT.as_bytes()).map_err(failed)?;
            Ok(Installed::New(path))
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            if is_ours(&path) {
                Ok(Installed::Already(path))
            } else {
                Err(Error::Usage(format!(
                    "{} already exists and was left alone. To get drafts from it too, add this line to it:\n  {MANUAL_LINE}",
                    path.display()
                )))
            }
        }
        Err(e) => Err(failed(e)),
    }
}

/// Remove the hook. Returns its path, or `None` when there is no hook.
pub fn uninstall(repo: &Repo) -> Result<Option<PathBuf>, Error> {
    let path = hooks_dir(repo)?.join(NAME);
    if path.symlink_metadata().is_err() {
        return Ok(None);
    }
    if !is_ours(&path) {
        return Err(Error::Usage(format!(
            "{} isn't the hook smith installed, or was changed since, so it was left alone. Remove the `smith hook run` line from it by hand",
            path.display()
        )));
    }
    std::fs::remove_file(&path)
        .map_err(|e| Error::Other(anyhow::anyhow!("could not remove {}: {e}", path.display())))?;
    Ok(Some(path))
}

fn is_ours(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n") == SCRIPT)
}

/// Where git looks for this repository's hooks, following `core.hooksPath` and worktrees.
fn hooks_dir(repo: &Repo) -> Result<PathBuf, Error> {
    rev_parse_path(repo, &["rev-parse", "--git-path", "hooks"])
}

fn rev_parse_path(repo: &Repo, args: &[&str]) -> Result<PathBuf, Error> {
    let out = git::run(&repo.root, args)?;
    Ok(repo.root.join(git::bytes_to_path(git::trim_newline(&out))))
}

/// Whether `dir` is inside the working tree or the git directory.
fn belongs_to(repo: &Repo, dir: &Path) -> Result<bool, Error> {
    let common = rev_parse_path(repo, &["rev-parse", "--git-common-dir"])?;
    let dir = resolve(dir);
    Ok(dir.starts_with(resolve(&repo.root)) || dir.starts_with(resolve(&common)))
}

/// `path` without symlinks, also when its last parts don't exist yet.
fn resolve(path: &Path) -> PathBuf {
    if let Ok(p) = path.canonicalize() {
        return p;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => resolve(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// Whether this commit wants a draft, from the hook's second argument and the environment.
///
/// git names the source of a message it already has (`message` for `-m` and `-F`, `merge`,
/// `squash`, `commit` for `--amend` and `-c`), and sets `GIT_EDITOR=:` when it won't open an
/// editor. Without an editor nobody would see the draft before it is committed.
pub fn wants_draft(source: Option<&str>) -> bool {
    matches!(source, None | Some("" | "template"))
        && std::env::var_os("GIT_EDITOR").is_none_or(|e| e != ":")
        && std::env::var_os(HOOK_ENV).is_none_or(|v| v != "0")
}

/// What git puts in front of comment lines in this repository.
pub fn comment_prefix(repo: &Repo) -> String {
    ["core.commentString", "core.commentChar"]
        .iter()
        .find_map(|key| git::config_value(&repo.root, key))
        .filter(|c| c != "auto")
        .unwrap_or_else(|| "#".into())
}

/// The part of git's message file that isn't comments: `true` if the user already has text
/// there, for example from a commit template. A sign-off from `git commit -s` doesn't count.
pub fn has_text(file: &[u8], comment: &str) -> bool {
    file.split(|&b| b == b'\n')
        .take_while(|l| !is_scissors(l, comment))
        .any(|l| {
            let l = l.trim_ascii();
            !l.is_empty() && !l.starts_with(comment.as_bytes()) && !l.starts_with(b"Signed-off-by:")
        })
}

/// The line above the diff in `git commit -v`. Everything below it is ignored.
fn is_scissors(line: &[u8], comment: &str) -> bool {
    line.strip_prefix(comment.as_bytes())
        .is_some_and(|l| l.trim_ascii() == b"------------------------ >8 ------------------------")
}

/// Put `draft` above what git wrote, with a comment that says where it came from.
pub fn insert(file: &[u8], draft: &str, comment: &str, provider: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(file.len() + draft.len() + 128);
    for line in draft.trim_end().lines() {
        // git would drop the line as a comment.
        if line.starts_with(comment) {
            out.push(b' ');
        }
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
    out.push(b'\n');

    let start = file
        .iter()
        .position(|b| !matches!(b, b'\n' | b'\r'))
        .unwrap_or(file.len());
    let note = format!(
        "{comment} Drafted by smith with {provider}. To cancel the commit, delete the message.\n"
    );
    // The note goes next to git's own comments. Without any, git may be set to keep comments.
    let mut noted = false;
    for line in file[start..].split_inclusive(|&b| b == b'\n') {
        let is_comment = !noted && line.starts_with(comment.as_bytes());
        let scissors = is_comment && is_scissors(line, comment);
        if is_comment && !scissors {
            out.extend_from_slice(note.as_bytes());
        }
        out.extend_from_slice(line);
        // Above the scissors a comment can be part of the message; below, it never is.
        if scissors {
            out.extend_from_slice(note.as_bytes());
        }
        noted |= is_comment;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIT: &str = "\n# Please enter the commit message\n# On branch main\n";
    const NOTE: &str =
        "# Drafted by smith with claude. To cancel the commit, delete the message.\n";

    fn inserted(file: &str, draft: &str) -> String {
        String::from_utf8(insert(file.as_bytes(), draft, "#", "claude")).unwrap()
    }

    #[test]
    fn draft_goes_above_the_comments() {
        assert_eq!(
            inserted(GIT, "feat: x\n\nWhy.\n"),
            format!("feat: x\n\nWhy.\n\n{NOTE}{}", &GIT[1..])
        );
    }

    #[test]
    fn keeps_a_sign_off() {
        let file = format!("\n\nSigned-off-by: A <a@b.c>\n{GIT}");
        assert!(!has_text(file.as_bytes(), "#"));
        assert!(inserted(&file, "feat: x\n").starts_with("feat: x\n\nSigned-off-by: A <a@b.c>\n"));
    }

    #[test]
    fn text_from_a_template_counts_but_the_verbose_diff_does_not() {
        assert!(!has_text(GIT.as_bytes(), "#"));
        assert!(has_text(b"Ticket:\n# help\n", "#"));
        let verbose =
            format!("{GIT}# ------------------------ >8 ------------------------\n+new\n");
        assert!(!has_text(verbose.as_bytes(), "#"));
        assert!(has_text(b"# not a comment here\n", ";"));
    }

    #[test]
    fn note_stays_out_of_the_message() {
        // `commit.cleanup = scissors` keeps comments above the scissors line.
        let scissors = "# ------------------------ >8 ------------------------\n";
        let out = inserted(&format!("\n{scissors}# Do not modify\n"), "feat: x\n");
        assert_eq!(out, format!("feat: x\n\n{scissors}{NOTE}# Do not modify\n"));
        // `commit.status = false` writes no comments.
        assert_eq!(inserted("", "feat: x\n"), "feat: x\n\n");
    }

    #[test]
    fn lines_that_look_like_comments_survive() {
        assert!(inserted(GIT, "fix: x\n\n#12 is related\n").contains("\n #12 is related\n"));
    }
}
