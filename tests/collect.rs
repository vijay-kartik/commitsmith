//! Repo detection and change collection against real, throwaway git repositories.

use std::path::{Path, PathBuf};
use std::process::Command;

use commitsmith::cli::Scope;
use commitsmith::error::{Error, ExitCode};
use commitsmith::git::changes::collect;
use commitsmith::git::{CollectOptions, FileStatus, Omitted, Operation, Repo, Source};

/// A temporary repository that ignores the machine's global and system git config.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let f = Fixture {
            dir: tempfile::tempdir().unwrap(),
        };
        f.git(&["init", "-q", "-b", "main"]);
        f
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .current_dir(self.root())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null_device())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        let p = self.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn repo(&self) -> Repo {
        Repo::discover(self.root()).unwrap()
    }

    fn collect(&self, opts: CollectOptions) -> Result<commitsmith::git::Changes, Error> {
        collect(&self.repo(), &opts)
    }
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

fn same(a: &Path, b: &Path) -> bool {
    std::fs::canonicalize(a).unwrap() == std::fs::canonicalize(b).unwrap()
}

fn paths(c: &commitsmith::git::Changes) -> Vec<PathBuf> {
    c.files.iter().map(|f| f.path.clone()).collect()
}

#[test]
fn discovers_root_from_a_subfolder() {
    let f = Fixture::new();
    f.write("a/b/c.txt", "x\n");
    f.commit_all("init");
    let repo = Repo::discover(&f.root().join("a/b")).unwrap();
    assert!(same(&repo.root, f.root()));
    assert!(same(&repo.git_dir, &f.root().join(".git")));
    assert_eq!(repo.branch.as_deref(), Some("main"));
    assert!(repo.has_commits);
}

#[test]
fn not_a_repo() {
    let dir = tempfile::tempdir().unwrap();
    // Stop git from finding a repository above the temp dir.
    let err = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    if err.status.success() {
        return; // the temp dir lives inside some repository on this machine
    }
    let e = Repo::discover(dir.path()).unwrap_err();
    assert!(matches!(e, Error::NotARepo(_)), "{e:?}");
    assert_eq!(e.exit_code(), ExitCode::NothingToDo);
}

#[test]
fn missing_directory_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let e = Repo::discover(&dir.path().join("nope")).unwrap_err();
    assert_eq!(e.exit_code(), ExitCode::Usage);
}

#[test]
fn unborn_branch_and_detached_head() {
    let f = Fixture::new();
    let repo = f.repo();
    assert!(!repo.has_commits);
    assert_eq!(repo.branch.as_deref(), Some("main"));
    assert!(repo.recent_commits(5).unwrap().is_empty());

    f.write("a.txt", "1\n");
    f.commit_all("first");
    f.write("a.txt", "2\n");
    f.commit_all("second");
    f.git(&["checkout", "-q", "--detach", "HEAD~1"]);
    let repo = f.repo();
    assert_eq!(repo.branch, None);
    let recent = repo.recent_commits(5).unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].subject, "first");
}

#[test]
fn recent_commits_newest_first() {
    let f = Fixture::new();
    for i in 0..7 {
        f.write("a.txt", format!("{i}\n"));
        f.commit_all(&format!("commit {i}"));
    }
    let s = f.repo().recent_commits(5).unwrap();
    assert_eq!(s.len(), 5);
    assert_eq!(s[0].subject, "commit 6");
    assert_eq!(s[4].subject, "commit 2");
}

#[test]
fn merge_in_progress_is_refused_unless_forced() {
    let f = Fixture::new();
    f.write("a.txt", "base\n");
    f.commit_all("base");
    f.git(&["checkout", "-q", "-b", "other"]);
    f.write("a.txt", "other\n");
    f.commit_all("other");
    f.git(&["checkout", "-q", "main"]);
    f.write("a.txt", "main\n");
    f.commit_all("main");
    // Conflicting merge leaves MERGE_HEAD behind.
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@e",
            "merge",
            "other",
        ])
        .current_dir(f.root())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_device())
        .output()
        .unwrap();
    assert!(!status.status.success());

    let repo = f.repo();
    assert_eq!(repo.operation_in_progress(), Some(Operation::Merge));
    let e = repo.ensure_no_operation(false).unwrap_err();
    assert_eq!(e.exit_code(), ExitCode::NothingToDo);
    assert!(e.to_string().contains("merge"));
    assert!(repo.ensure_no_operation(true).is_ok());
}

#[test]
fn clean_tree_has_nothing_to_commit() {
    let f = Fixture::new();
    f.write("a.txt", "x\n");
    f.commit_all("init");
    let e = f.collect(CollectOptions::default()).unwrap_err();
    assert!(matches!(e, Error::NothingToCommit(_)), "{e:?}");
    assert_eq!(e.exit_code(), ExitCode::NothingToDo);
}

#[test]
fn auto_scope_prefers_staged() {
    let f = Fixture::new();
    f.write("staged.txt", "a\n");
    f.write("unstaged.txt", "a\n");
    f.commit_all("init");
    f.write("staged.txt", "a\nb\n");
    f.write("unstaged.txt", "a\nc\n");
    f.write("new.txt", "n\n");
    f.git(&["add", "staged.txt"]);

    let c = f.collect(CollectOptions::default()).unwrap();
    assert_eq!(c.source, Source::Staged);
    assert_eq!(paths(&c), vec![PathBuf::from("staged.txt")]);
    assert!(!c.needs_staging);
    assert_eq!(c.summary(), "1 file staged (+1 -0)");
    assert!(c.diff.contains("+b\n"));
    assert!(!c.diff.contains("+c\n"));

    // --scope all describes everything, including the untracked file.
    let c = f
        .collect(CollectOptions {
            scope: Scope::All,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(c.source, Source::All);
    assert_eq!(
        paths(&c),
        vec![
            PathBuf::from("staged.txt"),
            PathBuf::from("unstaged.txt"),
            PathBuf::from("new.txt")
        ]
    );
    assert!(c.needs_staging);
    assert_eq!(c.summary(), "3 files changed, 1 untracked (+3 -0)");
}

#[test]
fn auto_scope_without_staged_takes_everything() {
    let f = Fixture::new();
    f.write("a.txt", "one\ntwo\n");
    f.write("gone.txt", "bye\n");
    f.commit_all("init");
    f.write("a.txt", "one\n");
    std::fs::remove_file(f.root().join("gone.txt")).unwrap();
    f.write("dir/new.rs", "fn main() {}\n");

    let c = f.collect(CollectOptions::default()).unwrap();
    assert_eq!(c.source, Source::All);
    assert!(c.needs_staging);
    let by = |p: &str| c.files.iter().find(|f| f.path == Path::new(p)).unwrap();
    assert_eq!(by("a.txt").status, FileStatus::Modified);
    assert_eq!(by("gone.txt").status, FileStatus::Deleted);
    let new = by("dir/new.rs");
    assert_eq!(new.status, FileStatus::Added);
    assert!(new.untracked);
    assert_eq!(new.additions, Some(1));
    assert!(
        c.diff
            .contains("+++ b/dir/new.rs\n@@ -0,0 +1,1 @@\n+fn main() {}\n")
    );
}

#[test]
fn staged_scope_with_nothing_staged() {
    let f = Fixture::new();
    f.write("a.txt", "x\n");
    f.commit_all("init");
    f.write("a.txt", "y\n");
    let e = f
        .collect(CollectOptions {
            scope: Scope::Staged,
            ..Default::default()
        })
        .unwrap_err();
    assert!(e.to_string().contains("nothing is staged"));
}

#[test]
fn stage_all_flag_describes_everything() {
    let f = Fixture::new();
    f.write("a.txt", "x\n");
    f.write("b.txt", "x\n");
    f.commit_all("init");
    f.write("a.txt", "y\n");
    f.write("b.txt", "y\n");
    f.git(&["add", "a.txt"]);
    let c = f
        .collect(CollectOptions {
            stage_all: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(c.source, Source::All);
    assert_eq!(c.files.len(), 2);
}

#[test]
fn first_commit_works_in_both_scopes() {
    let f = Fixture::new();
    f.write("README.md", "# hi\n");
    f.write("src/lib.rs", "pub fn f() {}\n");
    // Nothing staged: everything is untracked.
    let c = f.collect(CollectOptions::default()).unwrap();
    assert_eq!(c.source, Source::All);
    assert_eq!(c.files.len(), 2);
    assert!(c.files.iter().all(|f| f.untracked));

    // Staged before the first commit: compared against the empty tree via the index.
    f.git(&["add", "README.md"]);
    let c = f.collect(CollectOptions::default()).unwrap();
    assert_eq!(c.source, Source::Staged);
    assert_eq!(paths(&c), vec![PathBuf::from("README.md")]);
    assert_eq!(c.files[0].status, FileStatus::Added);

    // --scope all before the first commit: tracked (staged) plus untracked.
    let c = f
        .collect(CollectOptions {
            scope: Scope::All,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(c.files.len(), 2);
    assert!(!c.files[0].untracked);
    assert!(c.files[1].untracked);
}

#[test]
fn renames_are_detected() {
    let f = Fixture::new();
    let body: String = (0..30).map(|i| format!("line {i}\n")).collect();
    f.write("old.txt", &body);
    f.commit_all("init");
    f.git(&["mv", "old.txt", "new.txt"]);
    let c = f.collect(CollectOptions::default()).unwrap();
    assert_eq!(c.files.len(), 1);
    let r = &c.files[0];
    assert_eq!(r.status, FileStatus::Renamed);
    assert_eq!(r.path, PathBuf::from("new.txt"));
    assert_eq!(r.old_path, Some(PathBuf::from("old.txt")));
    assert!(c.overview().contains("R new.txt (from old.txt) +0 -0"));
}

#[test]
fn binary_lockfiles_minified_and_excluded_are_listed_but_not_shown() {
    let f = Fixture::new();
    f.write("keep.txt", "a\n");
    f.commit_all("init");
    f.write("keep.txt", "a\nb\n");
    f.write("logo.png", b"\x89PNG\r\n\x1a\n\0\0\0binary");
    f.write("Cargo.lock", "lock contents that should not be shown\n");
    f.write(
        "web/app.min.js",
        "minified contents that should not be shown\n",
    );
    f.write(
        "dist/bundle.js",
        "excluded contents that should not be shown\n",
    );
    f.write(".gitignore", "ignored.log\n");
    f.write("ignored.log", "never listed\n");
    f.git(&["add", "-A"]);

    let c = f
        .collect(CollectOptions {
            exclude: vec!["dist/**".into()],
            ..Default::default()
        })
        .unwrap();
    let omitted = |p: &str| {
        c.files
            .iter()
            .find(|f| f.path == Path::new(p))
            .unwrap_or_else(|| panic!("{p} missing"))
            .omitted
    };
    assert_eq!(omitted("keep.txt"), None);
    assert_eq!(omitted("logo.png"), Some(Omitted::Binary));
    assert_eq!(omitted("Cargo.lock"), Some(Omitted::Lockfile));
    assert_eq!(omitted("web/app.min.js"), Some(Omitted::Minified));
    assert_eq!(omitted("dist/bundle.js"), Some(Omitted::Excluded));
    assert!(!c.files.iter().any(|f| f.path == Path::new("ignored.log")));
    assert!(!c.diff.contains("should not be shown"));
    assert!(c.diff.contains("+b\n"));
    let ov = c.overview();
    assert!(ov.contains("A logo.png (binary)"), "{ov}");
    assert!(
        ov.contains("A Cargo.lock +1 -0 [lock file, diff not shown]"),
        "{ov}"
    );
}

#[test]
fn untracked_binary_and_empty_files() {
    let f = Fixture::new();
    f.write("a.txt", "x\n");
    f.commit_all("init");
    f.write("blob.bin", b"abc\0def");
    f.write("empty.txt", "");
    f.write("nonl.txt", "no newline");
    let c = f.collect(CollectOptions::default()).unwrap();
    let by = |p: &str| c.files.iter().find(|f| f.path == Path::new(p)).unwrap();
    assert_eq!(by("blob.bin").omitted, Some(Omitted::Binary));
    assert_eq!(by("empty.txt").additions, Some(0));
    assert_eq!(by("nonl.txt").additions, Some(1));
    assert!(c.diff.contains("+++ b/empty.txt\n"));
    assert!(
        c.diff
            .contains("+no newline\n\\ No newline at end of file\n")
    );
}

#[test]
fn size_budget_cuts_the_diff_and_says_so() {
    let f = Fixture::new();
    for i in 0..10 {
        f.write(&format!("f{i}.txt"), "start\n");
    }
    f.commit_all("init");
    for i in 0..10 {
        let body: String = (0..400)
            .map(|n| format!("file {i} new line {n}\n"))
            .collect();
        f.write(&format!("f{i}.txt"), format!("start\n{body}"));
    }
    let opts = CollectOptions {
        max_file_bytes: 2048,
        max_diff_bytes: 8192,
        ..Default::default()
    };
    let c = f.collect(opts).unwrap();
    assert!(c.truncated);
    assert_eq!(c.files.len(), 10);
    // Every file is still in the overview even if its diff didn't fit.
    assert_eq!(c.overview().lines().count(), 10);
    assert!(c.files.iter().all(|f| f.cut));
    assert!(
        c.diff.len() <= 8192 + 10 * 80,
        "diff is {} bytes",
        c.diff.len()
    );
    assert!(c.diff.contains("not shown to fit the size budget"));

    // With the default budget the same change is cut much less.
    let c = f.collect(CollectOptions::default()).unwrap();
    assert!(c.diff.len() <= 60 * 1024 + 10 * 80);
}

#[test]
fn file_names_with_spaces_and_unicode() {
    let f = Fixture::new();
    f.write("a.txt", "x\n");
    f.commit_all("init");
    f.write("dir with space/naïve file.txt", "hello\n");
    let c = f.collect(CollectOptions::default()).unwrap();
    assert_eq!(
        c.files[0].path,
        PathBuf::from("dir with space/naïve file.txt")
    );
    assert_eq!(c.files[0].additions, Some(1));
}

#[test]
fn works_from_a_linked_worktree() {
    let f = Fixture::new();
    f.write("a.txt", "x\n");
    f.commit_all("init");
    let wt = tempfile::tempdir().unwrap();
    let wt_path = wt.path().join("wt");
    f.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "side",
        wt_path.to_str().unwrap(),
    ]);
    std::fs::write(wt_path.join("a.txt"), "changed\n").unwrap();

    let repo = Repo::discover(&wt_path).unwrap();
    assert!(same(&repo.root, &wt_path));
    assert_eq!(repo.branch.as_deref(), Some("side"));
    assert!(!same(&repo.git_dir, &f.root().join(".git")));
    let c = collect(&repo, &CollectOptions::default()).unwrap();
    assert_eq!(paths(&c), vec![PathBuf::from("a.txt")]);
}
