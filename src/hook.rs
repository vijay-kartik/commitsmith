//! `smith hook`: a `prepare-commit-msg` hook, so a plain `git commit` commits with a drafted
//! message.
//!
//! git opens an editor after the hook and a hook can't stop that. So `smith hook install` also
//! sets the repository's `core.editor` to a small script that accepts smith's draft as it is and
//! opens the user's own editor for everything else. With `--edit` that part is left out, and the
//! draft opens in the editor.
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

/// The editor script, in the git directory that worktrees share.
const EDITOR_FILE: &str = "commitsmith-editor";

/// The value of `core.editor`. git runs it in a shell, so it keeps working when the repository
/// moves and in worktrees.
const EDITOR_COMMAND: &str = r#"sh "$(git rev-parse --git-common-dir)/commitsmith-editor""#;

/// Next to git's message file: a copy of the draft that the editor script accepts.
const DRAFT_FILE: &str = "COMMITSMITH_DRAFT";

/// It doesn't call smith, so rebases and other uses of the editor work without it too.
const EDITOR_SCRIPT: &str = r#"#!/bin/sh
# Installed by `smith hook install`. Remove it with `smith hook uninstall`.
# Accepts the message smith just drafted; opens your own editor for anything else.
draft="$(dirname "$1")/COMMITSMITH_DRAFT"
if [ -f "$draft" ] && cmp -s "$draft" "$1"; then
  rm -f "$draft"
  exit 0
fi
editor=$(git config --get-all core.editor | grep -v commitsmith-editor | tail -n 1)
if [ -z "$editor" ]; then
  # What git would use without this repository's settings.
  editor=$(unset GIT_DIR GIT_WORK_TREE; cd / && git var GIT_EDITOR) || exit 1
fi
eval "$editor \"\$@\""
"#;

/// What [`install`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    New(PathBuf),
    Already(PathBuf),
}

/// Install the hook in the repository's hooks directory. A hook that smith didn't write is
/// never touched. With `edit`, drafts open in the editor instead of being committed as they are.
pub fn install(repo: &Repo, edit: bool) -> Result<Installed, Error> {
    let installed = install_hook(repo)?;
    if edit {
        remove_editor(repo)?;
    } else {
        install_editor(repo)?;
    }
    Ok(installed)
}

fn install_editor(repo: &Repo) -> Result<(), Error> {
    let path = editor_path(repo)?;
    std::fs::write(&path, EDITOR_SCRIPT)
        .map_err(|e| Error::Other(anyhow::anyhow!("could not write {}: {e}", path.display())))?;
    // Added last, so it wins over an editor that is already set here, which stays in place.
    remove_editor_setting(repo)?;
    git::run(
        &repo.root,
        ["config", "--local", "--add", "core.editor", EDITOR_COMMAND],
    )?;
    Ok(())
}

fn remove_editor(repo: &Repo) -> Result<(), Error> {
    remove_editor_setting(repo)?;
    let path = editor_path(repo)?;
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(Error::Other(anyhow::anyhow!(
            "could not remove {}: {e}",
            path.display()
        ))),
        _ => Ok(()),
    }
}

/// Take our value out of `core.editor` and leave any other.
fn remove_editor_setting(repo: &Repo) -> Result<(), Error> {
    let args = [
        "config",
        "--local",
        "--unset-all",
        "core.editor",
        EDITOR_FILE,
    ];
    let out = git::run_raw(&repo.root, args, None)?;
    // 5: there was nothing to remove.
    if out.success() || out.code == Some(5) {
        Ok(())
    } else {
        Err(git::failed(&args, &out))
    }
}

fn editor_path(repo: &Repo) -> Result<PathBuf, Error> {
    Ok(rev_parse_path(repo, &["rev-parse", "--git-common-dir"])?.join(EDITOR_FILE))
}

/// Whether git will hand the draft to our editor script, which commits it as it is.
pub fn commits_draft(repo: &Repo) -> bool {
    std::env::var_os("GIT_EDITOR").is_none()
        && git::config_value(&repo.root, "core.editor").as_deref() == Some(EDITOR_COMMAND)
}

/// The user's own `core.editor`, without the one smith installs.
pub fn user_core_editor(repo: &Repo) -> Option<String> {
    let out = git::run_raw(&repo.root, ["config", "--get-all", "core.editor"], None).ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .rfind(|l| !l.contains(EDITOR_FILE))
        .map(str::to_string)
}

/// Where the accepted draft for git's message `file` is kept.
pub fn draft_path(file: &Path) -> PathBuf {
    file.with_file_name(DRAFT_FILE)
}

fn install_hook(repo: &Repo) -> Result<Installed, Error> {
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

/// Remove the hook and the editor setting. Returns the hook's path, or `None` when there is no
/// hook.
pub fn uninstall(repo: &Repo) -> Result<Option<PathBuf>, Error> {
    remove_editor(repo)?;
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

/// Only the message in git's file, without comments or a verbose diff. Nobody edits it before
/// it is committed, and some `commit.cleanup` modes would keep them.
pub fn message_only(file: &[u8], comment: &str) -> Vec<u8> {
    let mut out: Vec<u8> = file
        .split_inclusive(|&b| b == b'\n')
        .take_while(|l| !is_scissors(l, comment))
        .filter(|l| !l.starts_with(comment.as_bytes()))
        .flatten()
        .copied()
        .collect();
    out.truncate(out.trim_ascii_end().len());
    out.push(b'\n');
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
    fn message_only_drops_comments_and_the_diff() {
        let git = format!(
            "\nSigned-off-by: A <a@b.c>\n{GIT}# ------------------------ >8 ------------------------\n+new\n"
        );
        let file = inserted(&git, "feat: x\n\n#12\n");
        assert_eq!(
            message_only(file.as_bytes(), "#"),
            b"feat: x\n\n #12\n\nSigned-off-by: A <a@b.c>\n"
        );
    }

    #[test]
    fn lines_that_look_like_comments_survive() {
        assert!(inserted(GIT, "fix: x\n\n#12 is related\n").contains("\n #12 is related\n"));
    }
}
