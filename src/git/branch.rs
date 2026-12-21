//! What the current branch adds on top of the branch a pull request would go into.

use super::{Repo, run, run_raw, trim_newline};
use crate::error::Error;

/// Branches tried, in order, when there is no `origin/HEAD` and no `--base`.
const BASE_CANDIDATES: &[&str] = &["origin/main", "origin/master", "main", "master"];

/// The branch the pull request goes into, and where the current branch left it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    /// As given with `--base` or as found, for example `origin/main`.
    pub name: String,
    /// The commit the current branch started from (`git merge-base HEAD <base>`).
    pub merge_base: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    /// Abbreviated hash.
    pub hash: String,
    pub subject: String,
    /// Empty when the commit has no body.
    pub body: String,
}

/// Find the base branch: `explicit` if given, else `origin/HEAD`, else the first of
/// `origin/main`, `origin/master`, `main` and `master` that exists and isn't the current
/// branch.
pub fn find_base(repo: &Repo, explicit: Option<&str>) -> Result<Base, Error> {
    if !repo.has_commits {
        return Err(Error::NothingToCommit(
            "the repository has no commits yet".into(),
        ));
    }
    let name = match explicit.map(str::trim).filter(|b| !b.is_empty()) {
        Some(b) => {
            if !is_commit(repo, b)? {
                return Err(Error::Usage(format!(
                    "the base branch `{b}` was not found (fetch it, or check the name)"
                )));
            }
            b.to_string()
        }
        None => detect_base(repo)?.ok_or_else(|| {
            Error::Usage(
                "couldn't tell which branch the pull request goes into; pass --base <branch>"
                    .into(),
            )
        })?,
    };
    let args = ["merge-base", "HEAD", name.as_str()];
    let out = run_raw(&repo.root, args, None)?;
    if !out.success() {
        return Err(Error::Usage(format!(
            "the current branch and `{name}` have no history in common"
        )));
    }
    let merge_base = String::from_utf8_lossy(trim_newline(&out.stdout)).into_owned();
    Ok(Base { name, merge_base })
}

fn detect_base(repo: &Repo) -> Result<Option<String>, Error> {
    let out = run_raw(
        &repo.root,
        [
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
        None,
    )?;
    if out.success() {
        let name = String::from_utf8_lossy(trim_newline(&out.stdout)).into_owned();
        if !name.is_empty() {
            return Ok(Some(name));
        }
    }
    for candidate in BASE_CANDIDATES {
        if repo.branch.as_deref() == Some(*candidate) {
            continue;
        }
        if is_commit(repo, candidate)? {
            return Ok(Some(candidate.to_string()));
        }
    }
    Ok(None)
}

fn is_commit(repo: &Repo, rev: &str) -> Result<bool, Error> {
    let spec = format!("{rev}^{{commit}}");
    let out = run_raw(
        &repo.root,
        ["rev-parse", "--verify", "--quiet", &spec],
        None,
    )?;
    Ok(out.success())
}

/// The commits on the current branch since `merge_base`, oldest first, without merges.
pub fn commits(repo: &Repo, merge_base: &str) -> Result<Vec<CommitInfo>, Error> {
    let range = format!("{merge_base}..HEAD");
    let out = run(
        &repo.root,
        [
            "log",
            "--reverse",
            "--no-merges",
            "--no-color",
            "--format=%h%x00%s%x00%b%x1e",
            range.as_str(),
        ],
    )?;
    Ok(parse_log(&String::from_utf8_lossy(&out)))
}

fn parse_log(out: &str) -> Vec<CommitInfo> {
    out.split('\u{1e}')
        .filter_map(|record| {
            let record = record.trim_start_matches(['\n', '\r']);
            let mut parts = record.splitn(3, '\0');
            let hash = parts.next()?.trim();
            if hash.is_empty() {
                return None;
            }
            Some(CommitInfo {
                hash: hash.to_string(),
                subject: parts.next().unwrap_or_default().trim().to_string(),
                body: parts.next().unwrap_or_default().trim().to_string(),
            })
        })
        .collect()
}

/// True when tracked files have changes that aren't committed.
pub fn has_uncommitted(repo: &Repo) -> Result<bool, Error> {
    let out = run(
        &repo.root,
        ["status", "--porcelain", "--untracked-files=no"],
    )?;
    Ok(!out.iter().all(u8::is_ascii_whitespace))
}

/// The branch name for `gh pr create --base`: `origin/main` becomes `main` when it is a
/// remote-tracking branch.
pub fn branch_on_remote(repo: &Repo, base: &str) -> String {
    let remote_ref = format!("refs/remotes/{base}");
    let tracked = run_raw(
        &repo.root,
        ["show-ref", "--verify", "--quiet", &remote_ref],
        None,
    )
    .map(|o| o.success())
    .unwrap_or(false);
    match base.split_once('/') {
        Some((_, branch)) if tracked => branch.to_string(),
        _ => base.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_log_records() {
        let out = "abc1234\0feat: one\0\x1e\ndef5678\0fix: two\0Body line\n\nMore.\n\x1e\n";
        let c = parse_log(out);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].hash, "abc1234");
        assert_eq!(c[0].subject, "feat: one");
        assert_eq!(c[0].body, "");
        assert_eq!(c[1].body, "Body line\n\nMore.");
        assert!(parse_log("").is_empty());
    }
}
