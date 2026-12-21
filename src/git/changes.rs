//! Collecting the uncommitted changes: which ones, which files to leave out of the diff,
//! and cutting the diff down to a size budget.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobSet, GlobSetBuilder};

use super::{Repo, bytes_to_path, run, run_raw, trim_newline};
use crate::cli::Scope;
use crate::error::Error;

/// Default cap on one file's diff.
pub const DEFAULT_MAX_FILE_BYTES: usize = 8 * 1024;
/// Default cap on the whole diff.
pub const DEFAULT_MAX_DIFF_BYTES: usize = 60 * 1024;
/// Untracked files larger than this are listed by name only.
const UNTRACKED_READ_LIMIT: u64 = 1024 * 1024;
/// Git's own heuristic: a NUL byte in the first 8000 bytes means binary.
const BINARY_SNIFF_BYTES: usize = 8000;
/// Don't bother showing a partial hunk smaller than this.
const MIN_PARTIAL_HUNK: usize = 256;

/// Lock files: their diffs are long and say little. Their names stay in the summary.
const LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "go.sum",
    "composer.lock",
    "Gemfile.lock",
    "poetry.lock",
    "Pipfile.lock",
    "uv.lock",
    "flake.lock",
    "Podfile.lock",
    "pubspec.lock",
    "mix.lock",
    "packages.lock.json",
];

const MINIFIED_SUFFIXES: &[&str] = &[".min.js", ".min.mjs", ".min.css"];

#[derive(Debug, Clone)]
pub struct CollectOptions {
    pub scope: Scope,
    /// `-a`: everything will be staged, so describe everything.
    pub stage_all: bool,
    pub max_file_bytes: usize,
    pub max_diff_bytes: usize,
    /// Extra glob patterns whose diffs are left out (`exclude` in the config).
    pub exclude: Vec<String>,
}

impl Default for CollectOptions {
    fn default() -> Self {
        CollectOptions {
            scope: Scope::Auto,
            stage_all: false,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_diff_bytes: DEFAULT_MAX_DIFF_BYTES,
            exclude: Vec::new(),
        }
    }
}

/// Which changes were described.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Only what is staged in the index.
    Staged,
    /// Everything in the working tree, including untracked files.
    All,
    /// What the current branch changed since it left its base (for `smith pr`).
    Branch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
}

impl FileStatus {
    pub fn letter(self) -> char {
        match self {
            FileStatus::Added => 'A',
            FileStatus::Modified => 'M',
            FileStatus::Deleted => 'D',
            FileStatus::Renamed => 'R',
            FileStatus::Copied => 'C',
        }
    }
}

/// Why a file's diff was left out. The file is still listed in the overview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Omitted {
    Binary,
    Lockfile,
    Minified,
    Excluded,
    TooLarge,
}

impl Omitted {
    fn label(self) -> &'static str {
        match self {
            Omitted::Binary => "binary",
            Omitted::Lockfile => "lock file",
            Omitted::Minified => "minified",
            Omitted::Excluded => "excluded",
            Omitted::TooLarge => "too large",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: PathBuf,
    /// The old path of a rename or copy.
    pub old_path: Option<PathBuf>,
    pub status: FileStatus,
    /// Line counts; `None` for binary files.
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub untracked: bool,
    /// Set when the file's diff is left out entirely on purpose.
    pub omitted: Option<Omitted>,
    /// Set when some or all of the file's diff was cut to fit the size budget.
    pub cut: bool,
}

#[derive(Debug, Clone)]
pub struct Changes {
    pub source: Source,
    /// Every changed file, including those whose diff was left out.
    pub files: Vec<FileChange>,
    /// The diff to show the model, within the size budget.
    pub diff: String,
    /// True when the size budget cut anything.
    pub truncated: bool,
    /// True when committing these changes needs `git add -A` first.
    pub needs_staging: bool,
}

impl Changes {
    pub fn additions(&self) -> u64 {
        self.files.iter().filter_map(|f| f.additions).sum()
    }

    pub fn deletions(&self) -> u64 {
        self.files.iter().filter_map(|f| f.deletions).sum()
    }

    /// For example "3 files staged (+84 -12)".
    pub fn summary(&self) -> String {
        format!(
            "{} (+{} -{})",
            self.headline(),
            self.additions(),
            self.deletions()
        )
    }

    /// The summary without the line counts, for example "3 files staged".
    pub fn headline(&self) -> String {
        let n = self.files.len();
        let files = if n == 1 { "file" } else { "files" };
        match self.source {
            Source::Staged => format!("{n} {files} staged"),
            Source::All => {
                let untracked = self.files.iter().filter(|f| f.untracked).count();
                if untracked > 0 {
                    format!("{n} {files} changed, {untracked} untracked")
                } else {
                    format!("{n} {files} changed")
                }
            }
            Source::Branch => format!("{n} {files} changed on the branch"),
        }
    }

    /// One line per file, like `git diff --stat`, including files whose diff was left out.
    pub fn overview(&self) -> String {
        let mut s = String::new();
        for f in &self.files {
            let _ = write!(s, "{} {}", f.status.letter(), f.path.display());
            if let Some(old) = &f.old_path {
                let _ = write!(s, " (from {})", old.display());
            }
            match (f.additions, f.deletions) {
                (Some(a), Some(d)) => {
                    let _ = write!(s, " +{a} -{d}");
                }
                _ => s.push_str(" (binary)"),
            }
            let mut notes = Vec::new();
            if f.untracked {
                notes.push("untracked".to_string());
            }
            match f.omitted {
                Some(Omitted::Binary) | None => {}
                Some(reason) => notes.push(format!("{}, diff not shown", reason.label())),
            }
            if f.cut {
                notes.push("diff cut to fit".to_string());
            }
            if !notes.is_empty() {
                let _ = write!(s, " [{}]", notes.join("; "));
            }
            s.push('\n');
        }
        s
    }
}

/// Collect the changes to describe, following the scope rules in the design doc:
/// with `--scope auto`, describe the staged changes if anything is staged, otherwise
/// everything including untracked files.
pub fn collect(repo: &Repo, opts: &CollectOptions) -> Result<Changes, Error> {
    let root = &repo.root;
    let excludes = build_excludes(&opts.exclude)?;

    let staged_any = has_diff(root, &["--cached"])?;
    let source = if opts.stage_all {
        Source::All
    } else {
        match opts.scope {
            Scope::Staged => Source::Staged,
            Scope::All => Source::All,
            Scope::Auto if staged_any => Source::Staged,
            Scope::Auto => Source::All,
        }
    };
    if source == Source::Staged && !staged_any {
        return Err(Error::NothingToCommit(
            "nothing is staged (stage files with `git add`, or use --scope all)".into(),
        ));
    }

    // What to compare against: the index for staged changes, HEAD (or the empty tree before
    // the first commit) for everything.
    let base: OsString = match source {
        Source::Staged => "--cached".into(),
        Source::All if repo.has_commits => "HEAD".into(),
        Source::All => empty_tree(root)?.into(),
        Source::Branch => unreachable!("collect_range describes branches"),
    };

    let mut raw = tracked_changes(root, &base)?;

    let mut needs_staging = false;
    if source == Source::All {
        let untracked = untracked_paths(root)?;
        needs_staging = !untracked.is_empty() || has_diff(root, &[])?;
        for rel in untracked {
            raw.push(untracked_file(root, rel)?);
        }
    }

    if raw.is_empty() {
        return Err(Error::NothingToCommit(
            "there are no changes to commit".into(),
        ));
    }

    Ok(fit(raw, source, needs_staging, &excludes, opts))
}

/// Collect what the current branch changed since `from` (a commit, usually the merge base
/// with the branch the pull request will go into). Only committed changes count.
pub fn collect_range(repo: &Repo, from: &str, opts: &CollectOptions) -> Result<Changes, Error> {
    let excludes = build_excludes(&opts.exclude)?;
    let range: OsString = format!("{from}..HEAD").into();
    let raw = tracked_changes(&repo.root, &range)?;
    if raw.is_empty() {
        return Err(Error::NothingToCommit(
            "the branch's commits don't change any files".into(),
        ));
    }
    Ok(fit(raw, Source::Branch, false, &excludes, opts))
}

/// Leave out the files that shouldn't be shown and cut the rest to the size budget.
fn fit(
    mut raw: Vec<RawFile>,
    source: Source,
    needs_staging: bool,
    excludes: &GlobSet,
    opts: &CollectOptions,
) -> Changes {
    for f in &mut raw {
        if f.change.omitted.is_none() {
            f.change.omitted = classify(&f.change.path, excludes);
        }
    }

    let patches: Vec<&str> = raw
        .iter()
        .map(|f| match f.change.omitted {
            Some(_) => "",
            None => f.patch.as_str(),
        })
        .collect();
    let fitted = fit_to_budget(&patches, opts.max_file_bytes, opts.max_diff_bytes);

    let mut diff = String::new();
    let mut truncated = false;
    let mut files = Vec::with_capacity(raw.len());
    for (mut f, (text, cut)) in raw.into_iter().zip(fitted) {
        diff.push_str(&text);
        f.change.cut = cut;
        truncated |= cut;
        files.push(f.change);
    }

    Changes {
        source,
        files,
        diff,
        truncated,
        needs_staging,
    }
}

/// A changed file together with its full, uncut patch.
#[derive(Debug)]
struct RawFile {
    change: FileChange,
    patch: String,
}

const DIFF_ARGS: &[&str] = &["diff", "--no-color", "--no-ext-diff", "-M"];

/// `git diff --quiet <extra>` exits with 1 when there is a difference.
fn has_diff(root: &Path, extra: &[&str]) -> Result<bool, Error> {
    let mut args: Vec<&str> = vec!["diff", "--quiet", "--no-ext-diff"];
    args.extend_from_slice(extra);
    let out = run_raw(root, &args, None)?;
    match out.code {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(super::failed(&args, &out)),
    }
}

/// The id of the empty tree, which differs between SHA-1 and SHA-256 repositories.
fn empty_tree(root: &Path) -> Result<String, Error> {
    let args = ["hash-object", "-t", "tree", "--stdin"];
    let out = run_raw(root, args, Some(b""))?;
    if !out.success() {
        return Err(super::failed(&args, &out));
    }
    Ok(String::from_utf8_lossy(trim_newline(&out.stdout)).into_owned())
}

fn diff_args(base: &OsString, extra: &[&str]) -> Vec<OsString> {
    let mut args: Vec<OsString> = DIFF_ARGS.iter().map(OsString::from).collect();
    args.extend(extra.iter().map(OsString::from));
    args.push(base.clone());
    args
}

fn tracked_changes(root: &Path, base: &OsString) -> Result<Vec<RawFile>, Error> {
    let mut numstat_args = diff_args(base, &["--numstat", "-z"]);
    numstat_args.push("--".into());
    let entries = parse_numstat(&run(root, &numstat_args)?);
    if entries.is_empty() {
        return Ok(Vec::new());
    }

    let mut patch_args = diff_args(base, &[]);
    patch_args.push("--".into());
    let patch = String::from_utf8_lossy(&run(root, &patch_args)?).into_owned();
    let mut segments = split_patch(&patch);

    // Both commands list files in the same order. If they somehow don't line up, ask git
    // for each file's patch on its own rather than pair them up wrongly.
    if segments.len() != entries.len() {
        segments = Vec::with_capacity(entries.len());
        for e in &entries {
            let mut args = diff_args(base, &[]);
            args.push("--".into());
            if let Some(old) = &e.old_path {
                args.push(old.clone().into_os_string());
            }
            args.push(e.path.clone().into_os_string());
            segments.push(String::from_utf8_lossy(&run(root, &args)?).into_owned());
        }
    }

    Ok(entries
        .into_iter()
        .zip(segments)
        .map(|(e, patch)| {
            let binary = e.additions.is_none();
            let status = if e.old_path.is_some() && status_from_header(&patch) == FileStatus::Copied
            {
                FileStatus::Copied
            } else if e.old_path.is_some() {
                FileStatus::Renamed
            } else {
                status_from_header(&patch)
            };
            RawFile {
                change: FileChange {
                    path: e.path,
                    old_path: e.old_path,
                    status,
                    additions: e.additions,
                    deletions: e.deletions,
                    untracked: false,
                    omitted: binary.then_some(Omitted::Binary),
                    cut: false,
                },
                patch,
            }
        })
        .collect())
}

fn untracked_paths(root: &Path) -> Result<Vec<PathBuf>, Error> {
    let out = run(root, ["ls-files", "--others", "--exclude-standard", "-z"])?;
    Ok(out
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        // A nested repository shows up as "dir/"; it isn't a file we can describe.
        .filter(|p| !p.ends_with(b"/"))
        .map(bytes_to_path)
        .collect())
}

/// Describe an untracked file as if it had been added, in `git diff` format.
fn untracked_file(root: &Path, rel: PathBuf) -> Result<RawFile, Error> {
    let full = root.join(&rel);
    let mut change = FileChange {
        path: rel.clone(),
        old_path: None,
        status: FileStatus::Added,
        additions: None,
        deletions: None,
        untracked: true,
        omitted: None,
        cut: false,
    };
    let io_err = |e: std::io::Error| Error::Git(format!("could not read {}: {e}", full.display()));
    let meta = std::fs::symlink_metadata(&full).map_err(io_err)?;
    let name = slash_path(&rel);

    let (mode, content) = if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&full).map_err(io_err)?;
        ("120000", target.to_string_lossy().into_owned().into_bytes())
    } else if meta.len() > UNTRACKED_READ_LIMIT {
        change.omitted = Some(Omitted::TooLarge);
        return Ok(RawFile {
            change,
            patch: String::new(),
        });
    } else {
        let bytes = std::fs::read(&full).map_err(io_err)?;
        if is_binary(&bytes) {
            change.omitted = Some(Omitted::Binary);
            return Ok(RawFile {
                change,
                patch: String::new(),
            });
        }
        (file_mode(&meta), bytes)
    };

    let text = String::from_utf8_lossy(&content);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    change.additions = Some(lines.len() as u64);
    change.deletions = Some(0);

    let mut patch = format!(
        "diff --git a/{name} b/{name}\nnew file mode {mode}\n--- /dev/null\n+++ b/{name}\n"
    );
    if !lines.is_empty() {
        let _ = writeln!(patch, "@@ -0,0 +1,{} @@", lines.len());
        for line in &lines {
            patch.push('+');
            patch.push_str(line);
        }
        if !text.ends_with('\n') {
            patch.push_str("\n\\ No newline at end of file\n");
        }
    }
    Ok(RawFile { change, patch })
}

#[cfg(unix)]
fn file_mode(meta: &std::fs::Metadata) -> &'static str {
    use std::os::unix::fs::PermissionsExt;
    if meta.permissions().mode() & 0o111 != 0 {
        "100755"
    } else {
        "100644"
    }
}

#[cfg(not(unix))]
fn file_mode(_meta: &std::fs::Metadata) -> &'static str {
    "100644"
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0)
}

/// A path with forward slashes, as git prints it.
fn slash_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.into_owned()
    }
}

fn build_excludes(patterns: &[String]) -> Result<GlobSet, Error> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        let glob =
            Glob::new(p).map_err(|e| Error::Usage(format!("bad exclude pattern {p:?}: {e}")))?;
        b.add(glob);
    }
    b.build()
        .map_err(|e| Error::Usage(format!("bad exclude patterns: {e}")))
}

/// Whether a file's diff should be left out by default.
fn classify(path: &Path, excludes: &GlobSet) -> Option<Omitted> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    if LOCKFILES.contains(&name.as_ref()) {
        Some(Omitted::Lockfile)
    } else if MINIFIED_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        Some(Omitted::Minified)
    } else if excludes.is_match(slash_path(path)) {
        Some(Omitted::Excluded)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NumstatEntry {
    additions: Option<u64>,
    deletions: Option<u64>,
    path: PathBuf,
    old_path: Option<PathBuf>,
}

/// Parse `git diff --numstat -z`. Each entry is `added\tdeleted\tpath\0`, or for a rename
/// `added\tdeleted\t\0old\0new\0`. Binary files show `-` for both counts.
fn parse_numstat(out: &[u8]) -> Vec<NumstatEntry> {
    let mut tokens = out.split(|&b| b == 0);
    let mut entries = Vec::new();
    while let Some(tok) = tokens.next() {
        if tok.is_empty() {
            continue;
        }
        let mut parts = tok.splitn(3, |&b| b == b'\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let count = |s: &[u8]| std::str::from_utf8(s).ok().and_then(|s| s.parse().ok());
        let (path, old_path) = if path.is_empty() {
            let (Some(old), Some(new)) = (tokens.next(), tokens.next()) else {
                break;
            };
            (bytes_to_path(new), Some(bytes_to_path(old)))
        } else {
            (bytes_to_path(path), None)
        };
        entries.push(NumstatEntry {
            additions: count(a),
            deletions: count(d),
            path,
            old_path,
        });
    }
    entries
}

/// Split a multi-file patch into one string per file.
fn split_patch(patch: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            out.push(String::new());
        }
        if let Some(cur) = out.last_mut() {
            cur.push_str(line);
        }
    }
    out
}

fn status_from_header(patch: &str) -> FileStatus {
    let (header, _) = split_hunks(patch);
    for line in header.lines() {
        if line.starts_with("new file mode") {
            return FileStatus::Added;
        }
        if line.starts_with("deleted file mode") {
            return FileStatus::Deleted;
        }
        if line.starts_with("rename from ") {
            return FileStatus::Renamed;
        }
        if line.starts_with("copy from ") {
            return FileStatus::Copied;
        }
    }
    FileStatus::Modified
}

/// Split one file's patch into its header and its hunks.
fn split_hunks(patch: &str) -> (&str, Vec<&str>) {
    let mut starts = Vec::new();
    let mut pos = 0;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("@@ ") {
            starts.push(pos);
        }
        pos += line.len();
    }
    let Some(&first) = starts.first() else {
        return (patch, Vec::new());
    };
    let mut hunks = Vec::with_capacity(starts.len());
    for (i, &s) in starts.iter().enumerate() {
        let e = starts.get(i + 1).copied().unwrap_or(patch.len());
        hunks.push(&patch[s..e]);
    }
    (&patch[..first], hunks)
}

/// The longest prefix of `s` that ends at a line break and is at most `max` bytes.
fn prefix_at_line(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = 0;
    for line in s.split_inclusive('\n') {
        if end + line.len() > max {
            break;
        }
        end += line.len();
    }
    &s[..end]
}

/// Fit per-file patches into the size budget. Each file gets at most `max_file` bytes and
/// all files together at most `max_total`. Smaller hunks go in first, so as many separate
/// changes as possible are shown; a file that gets no whole hunk may get the start of its
/// first one. Cut places are marked in the text. Returns each file's text and whether it
/// was cut. An empty input patch gives empty text and is not counted as cut.
fn fit_to_budget(patches: &[&str], max_file: usize, max_total: usize) -> Vec<(String, bool)> {
    let parsed: Vec<(&str, Vec<&str>)> = patches.iter().map(|p| split_hunks(p)).collect();
    let mut used = vec![0usize; parsed.len()];
    let mut header_in = vec![false; parsed.len()];
    let mut taken: Vec<Vec<bool>> = parsed.iter().map(|(_, h)| vec![false; h.len()]).collect();
    let mut total = 0usize;

    // Candidates: every hunk, plus header-only patches (binary, mode change, empty file).
    let mut candidates: Vec<(usize, Option<usize>, usize)> = Vec::new();
    for (i, (header, hunks)) in parsed.iter().enumerate() {
        if header.is_empty() && hunks.is_empty() {
            continue;
        }
        if hunks.is_empty() {
            candidates.push((i, None, 0));
        }
        for (j, h) in hunks.iter().enumerate() {
            candidates.push((i, Some(j), h.len()));
        }
    }
    candidates.sort_by_key(|&(i, j, len)| (len, i, j));

    for (i, j, len) in candidates {
        let header_cost = if header_in[i] { 0 } else { parsed[i].0.len() };
        let cost = len + header_cost;
        if used[i] + cost <= max_file && total + cost <= max_total {
            used[i] += cost;
            total += cost;
            header_in[i] = true;
            if let Some(j) = j {
                taken[i][j] = true;
            }
        }
    }

    // Files that got nothing: show the start of their first hunk if there is room.
    let mut partial: Vec<Option<&str>> = vec![None; parsed.len()];
    for (i, (header, hunks)) in parsed.iter().enumerate() {
        if header_in[i] || hunks.is_empty() {
            continue;
        }
        let room = max_file.min(max_total - total);
        if room < header.len() + MIN_PARTIAL_HUNK {
            continue;
        }
        let part = prefix_at_line(hunks[0], room - header.len());
        if part.len() < MIN_PARTIAL_HUNK.min(hunks[0].len()) {
            continue;
        }
        used[i] += header.len() + part.len();
        total += header.len() + part.len();
        header_in[i] = true;
        partial[i] = Some(part);
    }

    parsed
        .iter()
        .enumerate()
        .map(|(i, (header, hunks))| {
            if header.is_empty() && hunks.is_empty() {
                return (String::new(), false);
            }
            if !header_in[i] {
                return (String::new(), true);
            }
            let mut s = String::from(*header);
            let mut cut = false;
            let mut skipped = 0usize;
            let flush = |s: &mut String, skipped: &mut usize| {
                if *skipped > 0 {
                    let _ = writeln!(
                        s,
                        "[... {} hunk{} not shown to fit the size budget]",
                        skipped,
                        if *skipped == 1 { "" } else { "s" }
                    );
                    *skipped = 0;
                }
            };
            for (j, h) in hunks.iter().enumerate() {
                if taken[i][j] {
                    flush(&mut s, &mut skipped);
                    s.push_str(h);
                } else if j == 0 && partial[i].is_some() {
                    s.push_str(partial[i].unwrap_or_default());
                    s.push_str("[... rest of this hunk not shown to fit the size budget]\n");
                    cut = true;
                } else {
                    skipped += 1;
                    cut = true;
                }
            }
            flush(&mut s, &mut skipped);
            (s, cut)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_patch(name: &str, hunks: &[usize]) -> String {
        let mut s = format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n");
        for (k, &lines) in hunks.iter().enumerate() {
            let _ = writeln!(s, "@@ -{k},1 +{k},{lines} @@");
            for n in 0..lines {
                let _ = writeln!(s, "+line {n} of hunk {k} in {name}");
            }
        }
        s
    }

    #[test]
    fn numstat_plain_rename_and_binary() {
        let out = b"3\t1\tsrc/a.rs\0-\t-\tlogo.png\x000\t0\t\0old name.txt\0new name.txt\0";
        let e = parse_numstat(out);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].path, PathBuf::from("src/a.rs"));
        assert_eq!((e[0].additions, e[0].deletions), (Some(3), Some(1)));
        assert_eq!(e[1].additions, None);
        assert_eq!(e[2].path, PathBuf::from("new name.txt"));
        assert_eq!(e[2].old_path, Some(PathBuf::from("old name.txt")));
    }

    #[test]
    fn split_patch_and_hunks() {
        let p = format!("{}{}", file_patch("a", &[1, 2]), file_patch("b", &[3]));
        let segs = split_patch(&p);
        assert_eq!(segs.len(), 2);
        let (header, hunks) = split_hunks(&segs[0]);
        assert!(header.starts_with("diff --git a/a b/a"));
        assert_eq!(hunks.len(), 2);
        assert!(hunks[1].starts_with("@@ -1,1 +1,2 @@"));
        assert_eq!(
            header.len() + hunks.iter().map(|h| h.len()).sum::<usize>(),
            segs[0].len()
        );
    }

    #[test]
    fn status_from_headers() {
        assert_eq!(
            status_from_header("diff --git a/x b/x\nnew file mode 100644\n"),
            FileStatus::Added
        );
        assert_eq!(
            status_from_header("diff --git a/x b/x\ndeleted file mode 100644\n"),
            FileStatus::Deleted
        );
        assert_eq!(
            status_from_header("diff --git a/x b/y\nsimilarity index 90%\nrename from x\n"),
            FileStatus::Renamed
        );
        assert_eq!(
            status_from_header("diff --git a/x b/x\n@@ -1 +1 @@\n+new file mode\n"),
            FileStatus::Modified
        );
    }

    #[test]
    fn classify_defaults_and_excludes() {
        let ex = build_excludes(&["dist/**".into(), "*.snap".into()]).unwrap();
        assert_eq!(
            classify(Path::new("Cargo.lock"), &ex),
            Some(Omitted::Lockfile)
        );
        assert_eq!(
            classify(Path::new("web/yarn.lock"), &ex),
            Some(Omitted::Lockfile)
        );
        assert_eq!(
            classify(Path::new("a/app.min.js"), &ex),
            Some(Omitted::Minified)
        );
        assert_eq!(
            classify(Path::new("dist/out.js"), &ex),
            Some(Omitted::Excluded)
        );
        assert_eq!(
            classify(Path::new("tests/x/y.snap"), &ex),
            Some(Omitted::Excluded)
        );
        assert_eq!(classify(Path::new("src/main.rs"), &ex), None);
        assert!(build_excludes(&["a[".into()]).is_err());
    }

    #[test]
    fn budget_keeps_everything_when_it_fits() {
        let a = file_patch("a", &[2, 3]);
        let b = file_patch("b", &[1]);
        let out = fit_to_budget(&[&a, "", &b], 10_000, 10_000);
        assert_eq!(out[0], (a.clone(), false));
        assert_eq!(out[1], (String::new(), false));
        assert_eq!(out[2], (b.clone(), false));
    }

    #[test]
    fn budget_prefers_small_hunks() {
        // One big hunk and two small ones in the same file; only room for the small ones.
        let a = file_patch("a", &[2, 200, 2]);
        let (header, hunks) = split_hunks(&a);
        let max = header.len() + hunks[0].len() + hunks[2].len() + 10;
        let out = fit_to_budget(&[&a], max, 100_000);
        let (text, cut) = &out[0];
        assert!(cut);
        assert!(text.contains(hunks[0]));
        assert!(text.contains(hunks[2]));
        assert!(!text.contains("line 150 of hunk 1"));
        assert!(text.contains("[... 1 hunk not shown to fit the size budget]"));
    }

    #[test]
    fn budget_total_cap_across_files() {
        let files: Vec<String> = (0..20)
            .map(|i| file_patch(&format!("f{i}"), &[30]))
            .collect();
        let refs: Vec<&str> = files.iter().map(String::as_str).collect();
        let one = files[0].len();
        let out = fit_to_budget(&refs, 100_000, one * 5 + 1);
        let whole = out.iter().filter(|(t, c)| !c && !t.is_empty()).count();
        assert_eq!(whole, 5);
        let total: usize = out.iter().map(|(t, _)| t.len()).sum();
        // Only cut markers may go over the cap.
        assert!(total <= one * 5 + 1 + 20 * 80, "total {total}");
        assert!(out.iter().skip(5).all(|(_, c)| *c));
    }

    #[test]
    fn budget_shows_start_of_a_huge_single_hunk() {
        let a = file_patch("big", &[2000]);
        let out = fit_to_budget(&[&a], 8 * 1024, 60 * 1024);
        let (text, cut) = &out[0];
        assert!(cut);
        assert!(text.starts_with("diff --git a/big b/big"));
        assert!(text.contains("line 0 of hunk 0"));
        assert!(text.contains("[... rest of this hunk not shown"));
        assert!(text.len() <= 8 * 1024 + 80);
        // Cut at a line boundary: the line before the marker is complete.
        let before = text.split("[... rest").next().unwrap();
        assert!(before.ends_with('\n'));
    }

    #[test]
    fn budget_header_only_patch() {
        let bin = "diff --git a/x b/x\nold mode 100644\nnew mode 100755\n";
        let out = fit_to_budget(&[bin], 1000, 1000);
        assert_eq!(out[0], (bin.to_string(), false));
    }

    #[test]
    fn prefix_respects_lines() {
        assert_eq!(prefix_at_line("ab\ncd\nef\n", 7), "ab\ncd\n");
        assert_eq!(prefix_at_line("ab\n", 100), "ab\n");
        assert_eq!(prefix_at_line("abcdef\n", 3), "");
    }

    #[test]
    fn binary_sniff() {
        assert!(is_binary(b"PNG\0\x01"));
        assert!(!is_binary(b"plain text\n"));
    }
}
