//! `smith ignore`: add a pattern to the repository's `.gitignore`, but only when something in
//! the working tree matches it.
//!
//! Patterns are gitignore patterns (`build/`, `*.log`, `docs/**/*.pdf`), taken relative to the
//! directory smith runs in and written to the `.gitignore` at the top of the repository. git
//! itself decides what a pattern matches (`git ls-files -i -x`) and whether the existing rules
//! already ignore it (`git check-ignore`), so the answer is the same as git's.

use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::git::{self, Repo};

/// The file the patterns go into, at the top of the working tree.
pub const FILE: &str = ".gitignore";

/// Something in the working tree that a pattern matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Path from the top of the repository, as git printed it.
    pub path: Vec<u8>,
    /// git tracks it, so ignoring it changes nothing until it is untracked.
    pub tracked: bool,
    /// The last ignore rule that matches it today, if any.
    pub rule: Option<Rule>,
}

impl Match {
    pub fn display(&self) -> String {
        String::from_utf8_lossy(&self.path).into_owned()
    }

    /// Already ignored by a `.gitignore` in the repository. A rule in `.git/info/exclude` or a
    /// global excludes file doesn't count: it only applies on this machine.
    pub fn covered(&self) -> bool {
        self.rule.as_ref().is_some_and(|r| !r.negated && r.shared())
    }

    /// A `!pattern` keeps it from being ignored today.
    pub fn kept(&self) -> bool {
        self.rule.as_ref().is_some_and(|r| r.negated)
    }
}

/// A line of an ignore file, as `git check-ignore -v` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The file it is in, relative to the top of the repository (or absolute when it is outside).
    pub source: String,
    pub line: usize,
    pub pattern: String,
    pub negated: bool,
}

impl Rule {
    /// In a `.gitignore` inside the repository, so everyone who clones it has the rule.
    pub fn shared(&self) -> bool {
        let path = Path::new(&self.source);
        path.is_relative()
            && !self.source.starts_with(".git/")
            && path.file_name().is_some_and(|n| n == FILE)
    }

    /// `.gitignore:3 (*.log)`
    pub fn describe(&self) -> String {
        format!("{}:{} ({})", self.source, self.line, self.pattern)
    }
}

/// What to do with one pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Append `line` to `.gitignore`.
    Add,
    /// The same line is already in the top `.gitignore`; nothing to add.
    Listed { line: usize },
    /// Everything it matches is already ignored by other rules; nothing to add.
    Covered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// What the user typed.
    pub input: String,
    /// The line for the top `.gitignore`.
    pub line: String,
    pub matches: Vec<Match>,
    pub action: Action,
}

impl Plan {
    pub fn tracked(&self) -> Vec<&Match> {
        self.matches.iter().filter(|m| m.tracked).collect()
    }

    /// The distinct shared rules that already ignore some of the matches.
    pub fn covering_rules(&self) -> Vec<&Rule> {
        let mut rules: Vec<&Rule> = Vec::new();
        for r in self
            .matches
            .iter()
            .filter(|m| m.covered())
            .filter_map(|m| m.rule.as_ref())
        {
            if !rules.contains(&r) {
                rules.push(r);
            }
        }
        rules
    }
}

/// Work out what `smith ignore inputs...` would do, run from `start`. Nothing is written.
/// Fails, for all patterns, when one of them matches nothing.
pub fn plan(repo: &Repo, start: &Path, inputs: &[String]) -> Result<Vec<Plan>, Error> {
    if inputs.is_empty() {
        return Err(Error::Usage(
            "give a file, a directory or a pattern to ignore".into(),
        ));
    }
    let prefix = git::run(start, ["rev-parse", "--show-prefix"])?;
    let prefix = String::from_utf8_lossy(git::trim_newline(&prefix)).into_owned();
    let existing = read(&repo.root)?;

    let mut plans: Vec<Plan> = Vec::new();
    let mut unmatched = Vec::new();
    for input in inputs {
        let line = to_line(input, &prefix, &repo.root)?;
        if plans.iter().any(|p| p.line == line) {
            continue;
        }
        let listed = existing
            .lines()
            .position(|l| l.trim_end() == line)
            .map(|i| i + 1);
        let matches = find_matches(repo, start, &line, input)?;
        if matches.is_empty() {
            match listed {
                // Nothing there now, but the line is already in place.
                Some(n) => plans.push(Plan {
                    input: input.clone(),
                    line,
                    matches,
                    action: Action::Listed { line: n },
                }),
                None => unmatched.push(input.clone()),
            }
            continue;
        }
        let action = if matches.iter().all(Match::covered) {
            let same_line = matches.iter().all(|m| {
                m.rule
                    .as_ref()
                    .is_some_and(|r| r.source == FILE && r.pattern == line)
            });
            match listed {
                Some(n) if same_line => Action::Listed { line: n },
                _ => Action::Covered,
            }
        } else {
            Action::Add
        };
        plans.push(Plan {
            input: input.clone(),
            line,
            matches,
            action,
        });
    }

    if !unmatched.is_empty() {
        let names: Vec<String> = unmatched.iter().map(|u| format!("`{u}`")).collect();
        return Err(Error::NothingToCommit(format!(
            "nothing here matches {}, so nothing was added to {FILE}",
            names.join(" or ")
        )));
    }
    Ok(plans)
}

/// Append the lines of the plans whose action is [`Action::Add`] to the top `.gitignore`,
/// creating it if needed. Returns the file's path, or `None` when nothing was added.
pub fn apply(repo: &Repo, plans: &[Plan]) -> Result<Option<PathBuf>, Error> {
    let lines: Vec<&str> = plans
        .iter()
        .filter(|p| p.action == Action::Add)
        .map(|p| p.line.as_str())
        .collect();
    if lines.is_empty() {
        return Ok(None);
    }
    let path = repo.root.join(FILE);
    let existing = read(&repo.root)?;
    let content = appended(&existing, &lines);
    std::fs::write(&path, content)
        .map_err(|e| Error::Other(anyhow::anyhow!("could not write {}: {e}", path.display())))?;
    Ok(Some(path))
}

/// `existing` with `lines` added at the end, in the file's own line endings.
pub fn appended(existing: &str, lines: &[&str]) -> String {
    let eol = if existing.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    for line in lines {
        out.push_str(line);
        out.push_str(eol);
    }
    out
}

fn read(root: &Path) -> Result<String, Error> {
    let path = root.join(FILE);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(Error::Other(anyhow::anyhow!(
            "could not read {}: {e}",
            path.display()
        ))),
    }
}

fn has_glob(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

/// Turn what the user typed into a line for the top `.gitignore`.
///
/// - `./` and `..` are resolved against the directory smith runs in (`prefix` is that directory
///   relative to the top, as `git rev-parse --show-prefix` prints it).
/// - In a subdirectory the pattern is anchored there: `build/` in `app` becomes `app/build/`.
/// - An absolute path inside the repository becomes a path from its top, anchored with `/`.
///   On Unix, any other path starting with `/` is kept as the gitignore way to anchor a pattern
///   at the top (`/target`).
/// - `!negations` and `#comments` are refused: those are edits to make by hand.
pub fn to_line(input: &str, prefix: &str, root: &Path) -> Result<String, Error> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(Error::Usage("the pattern is empty".into()));
    }
    if trimmed.starts_with('!') || trimmed.starts_with('#') {
        return Err(Error::Usage(format!(
            "`{trimmed}` is a negation or a comment; smith ignore only adds patterns, so edit {FILE} by hand for that"
        )));
    }
    #[cfg(windows)]
    let typed = trimmed.replace('\\', "/");
    #[cfg(not(windows))]
    let typed = trimmed.to_string();

    // An absolute path to something in the repository.
    let as_path = Path::new(trimmed);
    if as_path.is_absolute() {
        let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let target = as_path
            .canonicalize()
            .unwrap_or_else(|_| as_path.to_path_buf());
        if let Ok(rel) = target.strip_prefix(&canonical_root) {
            let mut rel = rel.to_string_lossy().replace('\\', "/");
            if rel.is_empty() {
                return Err(Error::Usage("that is the whole repository".into()));
            }
            if typed.ends_with('/') || (target.is_dir() && !rel.ends_with('/')) {
                rel.push('/');
            }
            return Ok(format!("/{rel}"));
        }
        if !typed.starts_with('/') {
            return Err(Error::Usage(format!(
                "{trimmed} is outside the repository at {}",
                root.display()
            )));
        }
    }

    // `/pattern`: anchored at the top already.
    if let Some(rest) = typed.strip_prefix('/') {
        let joined = normalize(rest, input)?;
        return Ok(format!("/{joined}"));
    }

    normalize(&format!("{prefix}{typed}"), input)
}

/// Resolve `.` and `..` segments, keep a trailing `/`, and refuse to leave the repository.
fn normalize(path: &str, input: &str) -> Result<String, Error> {
    let dir = path.ends_with('/') || path.ends_with("/.") || path == ".";
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(Error::Usage(format!("`{input}` is outside the repository")));
                }
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        return Err(Error::Usage(format!(
            "`{input}` is the whole repository; name what inside it to ignore"
        )));
    }
    let mut out = parts.join("/");
    if dir {
        out.push('/');
    }
    Ok(out)
}

/// What `line` matches, tracked or not, with the rule that ignores each today.
fn find_matches(repo: &Repo, start: &Path, line: &str, input: &str) -> Result<Vec<Match>, Error> {
    let list = |extra: &[&str]| -> Result<Vec<Vec<u8>>, Error> {
        let mut args = vec!["ls-files", "-z", "--ignored", "--exclude", line];
        args.extend_from_slice(extra);
        let out = git::run(&repo.root, &args)?;
        Ok(out
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    };
    let mut matches: Vec<Match> = list(&["--cached"])?
        .into_iter()
        .map(|path| Match {
            path,
            tracked: true,
            rule: None,
        })
        .collect();
    for path in list(&["--others"])? {
        if !matches.iter().any(|m| m.path == path) {
            matches.push(Match {
                path,
                tracked: false,
                rule: None,
            });
        }
    }
    // git lists files only, so an empty directory named outright counts too.
    if matches.is_empty() && !has_glob(input) {
        let typed = start.join(input.trim());
        if typed.is_dir() && typed.read_dir().is_ok_and(|mut d| d.next().is_none()) {
            let mut path = line
                .trim_start_matches('/')
                .trim_end_matches('/')
                .to_string();
            path.push('/');
            matches.push(Match {
                path: path.into_bytes(),
                tracked: false,
                rule: None,
            });
        }
    }
    if matches.is_empty() {
        return Ok(matches);
    }

    let mut stdin = Vec::new();
    for m in &matches {
        stdin.extend_from_slice(&m.path);
        stdin.push(0);
    }
    let args = [
        "check-ignore",
        "--verbose",
        "--non-matching",
        "--no-index",
        "-z",
        "--stdin",
    ];
    let out = git::run_raw(&repo.root, args, Some(&stdin))?;
    // 0: some are ignored, 1: none are. Anything else is a real failure.
    if !matches!(out.code, Some(0) | Some(1)) {
        return Err(git::failed(&args, &out));
    }
    let fields: Vec<&[u8]> = out.stdout.split(|&b| b == 0).collect();
    for record in fields.chunks(4) {
        let [source, line_no, pattern, path] = record else {
            continue;
        };
        if source.is_empty() {
            continue;
        }
        let pattern = String::from_utf8_lossy(pattern).into_owned();
        let rule = Rule {
            source: String::from_utf8_lossy(source).into_owned(),
            line: String::from_utf8_lossy(line_no).parse().unwrap_or(0),
            negated: pattern.starts_with('!'),
            pattern,
        };
        if let Some(m) = matches.iter_mut().find(|m| m.path == *path) {
            m.rule = Some(rule);
        }
    }
    Ok(matches)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(input: &str, prefix: &str) -> Result<String, Error> {
        to_line(input, prefix, Path::new("/nonexistent/repo"))
    }

    #[test]
    fn lines_from_the_top() {
        assert_eq!(line("build/", "").unwrap(), "build/");
        assert_eq!(line("./build", "").unwrap(), "build");
        assert_eq!(line("*.log", "").unwrap(), "*.log");
        assert_eq!(line("docs/**/*.pdf", "").unwrap(), "docs/**/*.pdf");
        assert_eq!(line("  tmp/  ", "").unwrap(), "tmp/");
    }

    #[test]
    fn lines_from_a_subdirectory_are_anchored_there() {
        assert_eq!(line("build/", "app/").unwrap(), "app/build/");
        assert_eq!(line("*.log", "app/").unwrap(), "app/*.log");
        assert_eq!(line("../lib/out", "app/").unwrap(), "lib/out");
        assert_eq!(line(".", "app/").unwrap(), "app/");
    }

    #[test]
    fn anchored_patterns_stay_at_the_top() {
        assert_eq!(line("/target", "app/").unwrap(), "/target");
    }

    #[test]
    fn refused_inputs() {
        for bad in ["", "  ", "!keep.log", "# note", "..", "../x", "."] {
            assert!(
                matches!(line(bad, ""), Err(Error::Usage(_))),
                "{bad:?} was accepted"
            );
        }
    }

    #[test]
    fn appending_keeps_the_file_shape() {
        assert_eq!(appended("", &["a"]), "a\n");
        assert_eq!(appended("/target", &["a", "b/"]), "/target\na\nb/\n");
        assert_eq!(appended("/target\n", &["a"]), "/target\na\n");
        assert_eq!(appended("x\r\ny", &["a"]), "x\r\ny\r\na\r\n");
    }

    #[test]
    fn shared_rules() {
        let rule = |source: &str| Rule {
            source: source.into(),
            line: 1,
            pattern: "x".into(),
            negated: false,
        };
        assert!(rule(".gitignore").shared());
        assert!(rule("app/.gitignore").shared());
        assert!(!rule(".git/info/exclude").shared());
        assert!(!rule("/home/me/.config/git/ignore").shared());
    }
}
