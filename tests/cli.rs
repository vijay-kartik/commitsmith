use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;

/// Write a fake executable named `name` into `dir` that prints `output` for `--version`.
fn fake_bin(dir: &Path, name: &str, output: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho '{output}'\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let path = dir.join(format!("{name}.cmd"));
        std::fs::write(&path, format!("@echo off\r\necho {output}\r\n")).unwrap();
    }
}

fn smith(path_dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("smith").unwrap();
    cmd.env("PATH", path_dir).env("COMMITSMITH_CONFIG", "");
    #[cfg(windows)]
    cmd.env("PATHEXT", ".COM;.EXE;.BAT;.CMD");
    cmd
}

#[test]
fn help_lists_doctor_and_flags() {
    Command::cargo_bin("smith")
        .unwrap()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("doctor").and(predicate::str::contains("--provider")));
}

#[test]
fn version_flag() {
    Command::cargo_bin("smith")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("smith "));
}

#[test]
fn doctor_ok_with_git_and_claude() {
    let dir = tempfile::tempdir().unwrap();
    fake_bin(dir.path(), "git", "git version 2.47.0");
    fake_bin(dir.path(), "claude", "2.1.300 (Claude Code)");
    smith(dir.path()).arg("doctor").assert().success().stdout(
        predicate::str::contains("2.1.300 (Claude Code)")
            .and(predicate::str::contains("codex  not found")),
    );
}

#[test]
fn doctor_fails_without_provider() {
    let dir = tempfile::tempdir().unwrap();
    fake_bin(dir.path(), "git", "git version 2.47.0");
    smith(dir.path())
        .arg("doctor")
        .assert()
        .code(4)
        .stdout(predicate::str::contains("Install at least one provider"));
}

#[test]
fn doctor_colors_follow_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    fake_bin(dir.path(), "git", "git version 2.47.0");
    fake_bin(dir.path(), "claude", "2.1.300 (Claude Code)");
    let run = |vars: &[(&str, &str)]| {
        let mut cmd = smith(dir.path());
        cmd.env_remove("NO_COLOR").env_remove("CLICOLOR_FORCE");
        cmd.envs(vars.iter().copied()).arg("doctor");
        String::from_utf8(cmd.assert().success().get_output().stdout.clone()).unwrap()
    };
    let plain = run(&[]);
    assert!(plain.starts_with("ok git    git version 2.47.0  ["));
    assert!(!plain.contains('\u{1b}'));
    assert!(run(&[("CLICOLOR_FORCE", "1")]).contains("\u{1b}[32m✔"));
    assert_eq!(run(&[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "1")]), plain);
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?} failed");
}

/// A repo with one commit and one unstaged change to `a.txt`.
fn repo_with_change() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "chore: start"]);
    std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
    dir
}

/// Write a fake `claude` into `dir` that records its arguments (and, on Unix, its stdin)
/// and prints the recorded reply in `tests/fixtures/claude/<reply>`.
fn fake_claude(dir: &Path, reply: &str) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/claude")
        .join(reply);
    std::fs::copy(fixture, dir.join("reply.json")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("claude");
        let script = "#!/bin/sh\nd=$(dirname \"$0\")\nprintf '%s\\n' \"$@\" > \"$d/args.txt\"\ncat > \"$d/prompt.txt\"\ncat \"$d/reply.json\"\n";
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let script = "@echo off\r\necho %* > \"%~dp0args.txt\"\r\ntype \"%~dp0reply.json\"\r\n";
        std::fs::write(dir.join("claude.cmd"), script).unwrap();
    }
}

/// `smith` with `bin` first on PATH, in front of the real git.
fn smith_with_bin(bin: &Path, repo: &Path) -> Command {
    let mut paths = vec![bin.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut cmd = Command::cargo_bin("smith").unwrap();
    cmd.env("PATH", std::env::join_paths(paths).unwrap())
        // Ignore the machine's own config file and environment.
        .env("COMMITSMITH_CONFIG", "")
        .env_remove("COMMITSMITH_PROVIDER")
        .env_remove("COMMITSMITH_MODEL")
        .arg("-C")
        .arg(repo);
    cmd
}

/// `git commit -m "$(smith --dry-run)"` must never get escape codes, even with forced colors.
#[test]
fn captured_message_is_never_colored() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");
    smith_with_bin(bin.path(), repo.path())
        .arg("--dry-run")
        .env_remove("NO_COLOR")
        .env("CLICOLOR_FORCE", "1")
        .assert()
        .success()
        .stdout(SUCCESS_MESSAGE)
        .stderr(predicate::str::contains("\u{1b}[32m+1\u{1b}[0m"));
}

#[test]
fn dry_run_prints_the_generated_message() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "--model", "sonnet", "--hint", "cart work"])
        .assert()
        .success()
        .stdout(
            "feat(cart): persist cart contents across sessions\n\n\
             Store the cart in localStorage and restore it on load so items survive a\n\
             page refresh. Clear the stored cart after checkout.\n",
        )
        .stderr(
            predicate::str::contains("Changes: 1 file changed (+1 -0)")
                .and(predicate::str::contains("Asking claude"))
                .and(predicate::str::contains("Nothing was committed").not()),
        );

    let args = std::fs::read_to_string(bin.path().join("args.txt")).unwrap();
    for flag in [
        "-p",
        "--output-format",
        "--json-schema",
        "--tools",
        "--no-session-persistence",
        "--model",
        "sonnet",
    ] {
        assert!(args.contains(flag), "{flag} missing from {args}");
    }
    assert!(
        args.contains("breaking_change"),
        "schema missing from {args}"
    );

    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("+two"), "{prompt}");
        assert!(!prompt.contains("chore: start"), "{prompt}");
        assert!(prompt.contains("cart work"), "{prompt}");
    }
}

#[test]
fn plain_style_and_json_output() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "--style", "plain"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with(
            "Persist cart contents across sessions\n\n",
        ));

    let out = smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["provider"], "claude");
    assert_eq!(v["fields"]["type"], "feat");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .starts_with("feat(cart): persist")
    );
}

#[test]
fn without_dry_run_it_says_nothing_was_committed() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "result-text.json");

    smith_with_bin(bin.path(), repo.path())
        .assert()
        .success()
        .stdout("fix(git): handle a detached HEAD\n")
        .stderr(predicate::str::contains("Nothing was committed"));
}

#[test]
fn claude_not_signed_in_exits_4() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "not-signed-in.json");

    smith_with_bin(bin.path(), repo.path())
        .arg("--dry-run")
        .assert()
        .code(4)
        .stdout("")
        .stderr(predicate::str::contains("isn't signed in"));
}

/// Write a fake `codex` into `dir`. It records its arguments (and, on Unix, its stdin). If
/// `tests/fixtures/codex/<reply>` is given, it writes that file to the path after
/// `--output-last-message`; otherwise it prints `fail` to stderr and exits 1.
fn fake_codex(dir: &Path, reply: Option<&str>, fail: &str) {
    if let Some(reply) = reply {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/codex")
            .join(reply);
        std::fs::copy(fixture, dir.join("reply.txt")).unwrap();
    }
    std::fs::write(dir.join("fail.txt"), format!("{fail}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("codex");
        let script = r#"#!/bin/sh
d=$(dirname "$0")
printf '%s\n' "$@" > "$d/args.txt"
cat > "$d/prompt.txt"
[ -f "$d/reply.txt" ] || { cat "$d/fail.txt" >&2; exit 1; }
while [ $# -gt 0 ]; do
  if [ "$1" = "--output-last-message" ]; then cp "$d/reply.txt" "$2"; fi
  shift
done
echo "codex fake done" >&2
"#;
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        // `shift` also shifts %0, so the script's folder is saved first.
        let script = "@echo off\r\n\
            set \"d=%~dp0\"\r\n\
            echo %* > \"%d%args.txt\"\r\n\
            if not exist \"%d%reply.txt\" (\r\n\
              type \"%d%fail.txt\" 1>&2\r\n\
              exit /b 1\r\n\
            )\r\n\
            :loop\r\n\
            if \"%~1\"==\"\" goto done\r\n\
            if \"%~1\"==\"--output-last-message\" copy /y \"%d%reply.txt\" \"%~2\" >nul\r\n\
            shift\r\n\
            goto loop\r\n\
            :done\r\n";
        std::fs::write(dir.join("codex.cmd"), script).unwrap();
    }
}

#[test]
fn codex_writes_the_message() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_codex(bin.path(), Some("success.json"), "");

    smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "--provider", "codex", "--model", "gpt-5-codex"])
        .assert()
        .success()
        .stdout(SUCCESS_MESSAGE)
        .stderr(predicate::str::contains("Asking codex"));

    let args = std::fs::read_to_string(bin.path().join("args.txt")).unwrap();
    for flag in [
        "exec",
        "--output-schema",
        "--output-last-message",
        "--sandbox",
        "read-only",
        "--ephemeral",
        "gpt-5-codex",
    ] {
        assert!(args.contains(flag), "{flag} missing from {args}");
    }
    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(
            prompt.starts_with("You write git commit messages."),
            "{prompt}"
        );
        assert!(prompt.contains("+two"), "{prompt}");
    }
}

#[test]
fn auto_picks_codex_when_claude_is_missing() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_codex(bin.path(), Some("fenced.txt"), "");

    // The real PATH without any directory that has a claude in it, after the fake codex.
    let mut dirs = vec![bin.path().to_path_buf()];
    dirs.extend(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|d| which::which_in("claude", Some(d), ".").is_err()),
    );
    let mut cmd = Command::cargo_bin("smith").unwrap();
    cmd.env("PATH", std::env::join_paths(dirs).unwrap())
        .arg("-C")
        .arg(repo.path());
    cmd.arg("--dry-run")
        .assert()
        .success()
        .stdout("fix(git): handle a detached HEAD\n")
        .stderr(predicate::str::contains("Asking codex"));
}

#[test]
fn codex_not_signed_in_exits_4() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_codex(
        bin.path(),
        None,
        "ERROR: unexpected status 401 Unauthorized: Missing bearer or basic authentication",
    );

    smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "--provider", "codex"])
        .assert()
        .code(4)
        .stdout("")
        .stderr(predicate::str::contains("codex login"));
}

#[test]
fn codex_commits_with_yes() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_codex(bin.path(), Some("success.json"), "");

    smith_committing(bin.path(), repo.path())
        .args(["--yes", "--provider", "codex"])
        .assert()
        .success();
    assert_eq!(
        git_output(repo.path(), &["log", "-1", "--format=%B"]).trim_end(),
        SUCCESS_MESSAGE.trim_end()
    );
}

#[test]
fn generate_with_clean_tree_exits_3() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    Command::cargo_bin("smith")
        .unwrap()
        .arg("-C")
        .arg(dir.path())
        .assert()
        .code(3)
        .stderr(predicate::str::contains("no changes to commit"));
}

#[test]
fn generate_outside_a_repo_exits_3() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().parent().unwrap().to_path_buf();
    Command::cargo_bin("smith")
        .unwrap()
        .arg("-C")
        .arg(dir.path())
        // Don't let git look above the temp dir for a repository.
        .env("GIT_CEILING_DIRECTORIES", parent)
        .assert()
        .code(3)
        .stderr(predicate::str::contains("not inside a git repository"));
}

#[test]
fn generate_with_missing_directory_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    Command::cargo_bin("smith")
        .unwrap()
        .arg("-C")
        .arg(dir.path().join("missing"))
        .assert()
        .code(2);
}

/// `smith` that can commit: a fixed identity and no signing, whatever the machine's config.
fn smith_committing(bin: &Path, repo: &Path) -> Command {
    let mut cmd = smith_with_bin(bin, repo);
    cmd.env("GIT_AUTHOR_NAME", "T")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "commit.gpgsign")
        .env("GIT_CONFIG_VALUE_0", "false");
    cmd
}

fn git_output(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8(out.stdout).unwrap()
}

const SUCCESS_MESSAGE: &str = "feat(cart): persist cart contents across sessions\n\n\
    Store the cart in localStorage and restore it on load so items survive a\n\
    page refresh. Clear the stored cart after checkout.\n";

#[test]
fn yes_stages_everything_and_commits() {
    let repo = repo_with_change();
    std::fs::write(repo.path().join("new.txt"), "new\n").unwrap();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    smith_committing(bin.path(), repo.path())
        .arg("--yes")
        .assert()
        .success()
        .stdout("")
        .stderr(predicate::str::contains("Committed "));

    assert_eq!(
        git_output(repo.path(), &["log", "-1", "--format=%B"]).trim_end(),
        SUCCESS_MESSAGE.trim_end()
    );
    assert_eq!(git_output(repo.path(), &["status", "--porcelain"]), "");
    let files = git_output(repo.path(), &["show", "--name-only", "--format="]);
    assert!(
        files.contains("a.txt") && files.contains("new.txt"),
        "{files}"
    );
    assert!(!repo.path().join(".git/COMMITSMITH_MSG").exists());
}

#[test]
fn yes_commits_only_what_is_staged() {
    let repo = repo_with_change();
    std::fs::write(repo.path().join("b.txt"), "b\n").unwrap();
    git(repo.path(), &["add", "b.txt"]);
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    smith_committing(bin.path(), repo.path())
        .arg("--yes")
        .assert()
        .success();

    let files = git_output(repo.path(), &["show", "--name-only", "--format="]);
    assert_eq!(files.trim(), "b.txt");
    // The unstaged change to a.txt is left alone.
    assert_eq!(
        git_output(repo.path(), &["status", "--porcelain"]).trim(),
        "M a.txt"
    );
}

#[test]
fn yes_with_json_reports_the_commit() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    let out = smith_committing(bin.path(), repo.path())
        .args(["--yes", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["committed"], true);
    let head = git_output(repo.path(), &["rev-parse", "--short", "HEAD"]);
    assert_eq!(v["commit"], head.trim());
    assert_eq!(v["message"], SUCCESS_MESSAGE);
}

#[test]
fn rejected_commit_exits_6_and_keeps_the_message() {
    let repo = repo_with_change();
    let hook = repo.path().join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'hook says no' >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    smith_committing(bin.path(), repo.path())
        .arg("--yes")
        .assert()
        .code(6)
        .stderr(
            predicate::str::contains("hook says no")
                .and(predicate::str::contains("COMMITSMITH_MSG"))
                .and(predicate::str::contains("git commit -F")),
        );

    let saved = std::fs::read_to_string(repo.path().join(".git/COMMITSMITH_MSG")).unwrap();
    assert_eq!(saved, SUCCESS_MESSAGE);
    assert_eq!(
        git_output(repo.path(), &["log", "--format=%s"]).trim(),
        "chore: start"
    );
}

#[test]
fn without_a_terminal_nothing_is_committed() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    smith_committing(bin.path(), repo.path())
        .assert()
        .success()
        .stdout(SUCCESS_MESSAGE)
        .stderr(predicate::str::contains("smith --yes"));
    assert_eq!(
        git_output(repo.path(), &["log", "--format=%s"]).trim(),
        "chore: start"
    );
}

#[test]
fn repo_config_file_and_env_apply() {
    let repo = repo_with_change();
    std::fs::write(
        repo.path().join(".commitsmith.toml"),
        "style = \"plain\"\nmodel = \"from-file\"\ninstructions = \"Always mention the ticket.\"\n",
    )
    .unwrap();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    smith_with_bin(bin.path(), repo.path())
        .arg("--dry-run")
        .env("COMMITSMITH_MODEL", "from-env")
        .assert()
        .success()
        .stdout(predicate::str::starts_with(
            "Persist cart contents across sessions\n",
        ));
    let args = std::fs::read_to_string(bin.path().join("args.txt")).unwrap();
    assert!(
        args.contains("from-env") && !args.contains("from-file"),
        "{args}"
    );
    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("Always mention the ticket."), "{prompt}");
    }

    smith_with_bin(bin.path(), repo.path())
        .arg("config")
        .assert()
        .success()
        .stdout(
            predicate::str::contains("style          = \"plain\"")
                .and(predicate::str::contains(".commitsmith.toml"))
                .and(predicate::str::contains("provider       = \"auto\""))
                .and(predicate::str::contains("# default")),
        );
}

#[test]
fn user_config_and_bad_config() {
    let repo = repo_with_change();
    let cfg = tempfile::tempdir().unwrap();
    let user = cfg.path().join("config.toml");
    std::fs::write(&user, "provider = \"codex\"\n").unwrap();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");
    fake_codex(bin.path(), Some("fenced.txt"), "");

    smith_with_bin(bin.path(), repo.path())
        .arg("--dry-run")
        .env("COMMITSMITH_CONFIG", &user)
        .assert()
        .success()
        .stderr(predicate::str::contains("Asking codex"));
    // The command line beats the user file.
    smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "-p", "claude"])
        .env("COMMITSMITH_CONFIG", &user)
        .assert()
        .success()
        .stderr(predicate::str::contains("Asking claude"));

    std::fs::write(&user, "provider = \"gpt\"\n").unwrap();
    smith_with_bin(bin.path(), repo.path())
        .arg("--dry-run")
        .env("COMMITSMITH_CONFIG", &user)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("bad config file"));
}

#[test]
fn secrets_stop_the_run_unless_allowed() {
    let repo = repo_with_change();
    let key = format!("AKIA{}", "QWERTYUIOPASDFGH");
    std::fs::write(repo.path().join("a.txt"), format!("one\nkey = {key}\n")).unwrap();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");

    smith_with_bin(bin.path(), repo.path())
        .arg("--dry-run")
        .assert()
        .code(2)
        .stdout("")
        .stderr(
            predicate::str::contains("a.txt:2: AWS access key")
                .and(predicate::str::contains("--no-secret-check"))
                .and(predicate::str::contains(key.as_str()).not()),
        );
    assert!(!bin.path().join("args.txt").exists(), "claude was called");

    smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "--no-secret-check"])
        .assert()
        .success();
}

const EXPLANATION: &str =
    "Adds a second line to `a.txt`.\n\n- Append `two` after `one`\n- Nothing else changes\n";

#[test]
fn explain_prints_an_explanation_and_commits_nothing() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "explain-success.json");
    let head = git_output(repo.path(), &["rev-parse", "HEAD"]);

    smith_with_bin(bin.path(), repo.path())
        .args(["explain", "--hint", "line work"])
        .assert()
        .success()
        .stdout(EXPLANATION)
        .stderr(
            predicate::str::contains("Changes: 1 file changed (+1 -0)")
                .and(predicate::str::contains("Asking claude"))
                .and(predicate::str::contains("Nothing was committed").not()),
        );

    assert_eq!(git_output(repo.path(), &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git_output(repo.path(), &["diff", "--cached", "--name-only"]),
        ""
    );

    let args = std::fs::read_to_string(bin.path().join("args.txt")).unwrap();
    assert!(
        args.contains("explain uncommitted code changes"),
        "system prompt: {args}"
    );
    assert!(args.contains("\"points\""), "schema: {args}");

    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(
            prompt.contains("Explain what the uncommitted changes"),
            "{prompt}"
        );
        assert!(prompt.contains("+two"), "{prompt}");
        assert!(prompt.contains("line work"), "{prompt}");
    }
}

#[test]
fn explain_json_and_staged_scope() {
    let repo = repo_with_change();
    std::fs::write(repo.path().join("b.txt"), "new\n").unwrap();
    git(repo.path(), &["add", "b.txt"]);
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "explain-success.json");

    let out = smith_with_bin(bin.path(), repo.path())
        .args(["explain", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["summary"], "Adds a second line to `a.txt`.");
    assert_eq!(v["points"][0], "Append `two` after `one`");
    assert_eq!(v["text"], EXPLANATION);
    assert_eq!(v["provider"], "claude");
    // Something is staged, so only the staged file is explained.
    assert_eq!(v["files"], 1);

    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("+new"), "{prompt}");
        assert!(!prompt.contains("+two"), "{prompt}");
    }

    smith_with_bin(bin.path(), repo.path())
        .args(["explain", "--json", "--scope", "all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"files\": 2"));
}

#[test]
fn explain_with_clean_tree_exits_3() {
    let repo = repo_with_change();
    git(repo.path(), &["checkout", "--", "a.txt"]);
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "explain-success.json");

    smith_with_bin(bin.path(), repo.path())
        .arg("explain")
        .assert()
        .code(3)
        .stderr(predicate::str::contains(
            "no uncommitted changes to explain",
        ));
}

#[test]
fn explain_stops_on_secrets_unless_allowed() {
    let repo = repo_with_change();
    let key = format!("AKIA{}", "QWERTYUIOPASDFGH");
    std::fs::write(repo.path().join("a.txt"), format!("one\nkey = {key}\n")).unwrap();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "explain-success.json");

    smith_with_bin(bin.path(), repo.path())
        .arg("explain")
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::contains("a.txt:2: AWS access key"));
    assert!(!bin.path().join("args.txt").exists(), "claude was called");
    smith_with_bin(bin.path(), repo.path())
        .args(["explain", "--no-secret-check"])
        .assert()
        .success()
        .stdout(EXPLANATION);
}

/// A repo whose `main` has one commit and whose `feat/cart` branch adds two more.
fn repo_with_branch() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q", "-b", "main"]);
    std::fs::write(d.join("a.txt"), "one\n").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "chore: start"]);
    git(d, &["checkout", "-q", "-b", "feat/cart"]);
    std::fs::write(d.join("cart.js"), "save()\n").unwrap();
    git(d, &["add", "-A"]);
    git(
        d,
        &[
            "commit",
            "-q",
            "-m",
            "feat(cart): save the cart",
            "-m",
            "Uses localStorage.",
        ],
    );
    std::fs::write(d.join("cart.test.js"), "test(save)\n").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "test(cart): cover saving"]);
    dir
}

const PR_TEXT: &str = "feat(cart): keep the cart across sessions\n\n\
    Saves the cart in `localStorage` and restores it on load.\n\n\
    ## Changes\n- Save and restore the cart\n- Cover saving with a test\n";

#[test]
fn pr_dry_run_describes_the_branch() {
    let repo = repo_with_branch();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "pr-success.json");
    // Uncommitted work is not part of the pull request.
    std::fs::write(repo.path().join("a.txt"), "one\nchanged\n").unwrap();

    smith_with_bin(bin.path(), repo.path())
        .args(["pr", "--dry-run", "--hint", "for the checkout work"])
        .assert()
        .success()
        .stdout(PR_TEXT)
        .stderr(
            predicate::str::contains("Into main: 2 commits, 2 files changed on the branch")
                .and(predicate::str::contains("Uncommitted changes are not part"))
                .and(predicate::str::contains("No pull request was created").not()),
        );

    let args = std::fs::read_to_string(bin.path().join("args.txt")).unwrap();
    assert!(args.contains("pull request"), "system prompt: {args}");
    assert!(args.contains("\"title\""), "schema: {args}");

    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("Goes into: main"), "{prompt}");
        assert!(prompt.contains("feat(cart): save the cart"), "{prompt}");
        assert!(prompt.contains("Uses localStorage."), "{prompt}");
        assert!(prompt.contains("+save()"), "{prompt}");
        assert!(prompt.contains("for the checkout work"), "{prompt}");
        assert!(!prompt.contains("chore: start"), "{prompt}");
        assert!(!prompt.contains("+changed"), "{prompt}");
    }
}

#[test]
fn pr_json_and_template() {
    let repo = repo_with_branch();
    std::fs::create_dir(repo.path().join(".github")).unwrap();
    std::fs::write(
        repo.path().join(".github/pull_request_template.md"),
        "## Why\n\n## Testing\n",
    )
    .unwrap();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "pr-success.json");

    let out = smith_with_bin(bin.path(), repo.path())
        .args(["pr", "--json", "--base", "main"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "Template: .github/pull_request_template.md",
        ))
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["title"], "feat(cart): keep the cart across sessions");
    assert!(v["body"].as_str().unwrap().starts_with("Saves the cart"));
    assert_eq!(v["base"], "main");
    assert_eq!(v["commits"], 2);
    assert_eq!(v["created"], false);

    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("# Pull request template"), "{prompt}");
        assert!(prompt.contains("## Testing"), "{prompt}");
    }
}

#[test]
fn pr_without_new_commits_exits_3() {
    let repo = repo_with_branch();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "pr-success.json");
    git(repo.path(), &["checkout", "-q", "main"]);
    git(repo.path(), &["checkout", "-q", "-b", "empty"]);

    smith_with_bin(bin.path(), repo.path())
        .args(["pr", "--dry-run"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("no commits that aren't on main"));
}

#[test]
fn pr_with_unknown_base_exits_2() {
    let repo = repo_with_branch();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "pr-success.json");

    smith_with_bin(bin.path(), repo.path())
        .args(["pr", "--dry-run", "--base", "nope"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("`nope` was not found"));
}

/// Write a fake `gh` that records its arguments and the body file, and prints a URL.
fn fake_gh(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("gh");
        let script = r#"#!/bin/sh
d=$(dirname "$0")
printf '%s\n' "$@" > "$d/gh-args.txt"
while [ $# -gt 0 ]; do
  if [ "$1" = "--body-file" ]; then cp "$2" "$d/gh-body.md"; fi
  shift
done
echo "https://github.com/acme/shop/pull/7"
"#;
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let script = "@echo off\r\n\
            set \"d=%~dp0\"\r\n\
            echo %* > \"%d%gh-args.txt\"\r\n\
            :loop\r\n\
            if \"%~1\"==\"\" goto done\r\n\
            if \"%~1\"==\"--body-file\" copy /y \"%~2\" \"%d%gh-body.md\" >nul\r\n\
            shift\r\n\
            goto loop\r\n\
            :done\r\n\
            echo https://github.com/acme/shop/pull/7\r\n";
        std::fs::write(dir.join("gh.cmd"), script).unwrap();
    }
}

#[test]
fn pr_yes_creates_it_with_gh() {
    let repo = repo_with_branch();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "pr-success.json");
    fake_gh(bin.path());

    smith_with_bin(bin.path(), repo.path())
        .args(["pr", "--yes", "--base", "main", "--draft"])
        .assert()
        .success()
        .stdout("https://github.com/acme/shop/pull/7\n")
        .stderr(predicate::str::contains("Created the pull request"));

    let args = std::fs::read_to_string(bin.path().join("gh-args.txt")).unwrap();
    for part in [
        "create",
        "--title",
        "keep the cart",
        "--base",
        "main",
        "--draft",
    ] {
        assert!(args.contains(part), "{part} missing from {args}");
    }
    let body = std::fs::read_to_string(bin.path().join("gh-body.md")).unwrap();
    assert!(body.starts_with("Saves the cart"), "{body}");
    assert!(body.contains("## Changes"), "{body}");
    // The body file is removed once gh succeeds.
    assert!(!repo.path().join(".git/COMMITSMITH_PR.md").exists());
}

/// A repo on `branch` with these commits (oldest first) and one unstaged change.
fn repo_with_history(branch: &str, commits: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", branch]);
    for message in commits {
        git(
            dir.path(),
            &["commit", "-q", "--allow-empty", "-m", message],
        );
    }
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    dir
}

/// Put `issue` into the fake claude's answer.
fn answer_with_issue(bin: &Path, issue: &str) {
    let path = bin.join("reply.json");
    let reply = std::fs::read_to_string(&path).unwrap();
    let marker = "\"breaking_change\":null";
    assert!(reply.contains(marker));
    std::fs::write(
        path,
        reply.replace(marker, &format!("{marker},\"issue\":\"{issue}\"")),
    )
    .unwrap();
}

#[test]
fn matches_a_plain_past_tense_history_with_tickets() {
    let repo = repo_with_history(
        "feature/shop-42-cart",
        &[
            "SHOP-1: Added the header",
            "SHOP-2: Fixed the footer",
            "SHOP-3: Removed the banner",
        ],
    );
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");
    answer_with_issue(bin.path(), "SHOP-42");

    smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "--style", "repo"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with(
            "SHOP-42: Persist cart contents across sessions\n",
        ))
        .stderr(predicate::str::contains(
            "Style: plain sentences, past tense (\"added\"), issues as `ABC-123:` (from the last 3 commits)",
        ));
    let args = std::fs::read_to_string(bin.path().join("args.txt")).unwrap();
    assert!(args.contains("issue"), "schema: {args}");
    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("past tense"), "{prompt}");
        assert!(prompt.contains("- SHOP-3: Removed the banner"), "{prompt}");
    }

    // A ticket the user didn't mention, copied from an old commit, is left out.
    answer_with_issue(bin.path(), "SHOP-3");
    let reply = std::fs::read_to_string(bin.path().join("reply.json")).unwrap();
    std::fs::write(
        bin.path().join("reply.json"),
        reply.replace(",\"issue\":\"SHOP-42\"", ""),
    )
    .unwrap();
    smith_with_bin(bin.path(), repo.path())
        .args(["--dry-run", "--style", "repo"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("Persist cart contents"));
}

#[test]
fn the_history_is_read_only_on_demand() {
    let repo = repo_with_history("main", &["Added a", "Fixed b", "Removed c"]);
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");
    smith_with_bin(bin.path(), repo.path())
        .arg("--dry-run")
        .assert()
        .success()
        .stdout(predicate::str::starts_with(
            "feat(cart): persist cart contents",
        ))
        .stderr(predicate::str::contains("Style:").not());
    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(!prompt.contains("Added a"), "{prompt}");
        assert!(prompt.contains("imperative mood"), "{prompt}");
    }

    // The config file turns it on for the repository.
    std::fs::write(repo.path().join(".commitsmith.toml"), "style = \"repo\"\n").unwrap();
    smith_with_bin(bin.path(), repo.path())
        .arg("--dry-run")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("Persist cart contents"))
        .stderr(predicate::str::contains("Style: plain sentences"));
}

#[test]
fn matches_area_prefixes_and_issue_footers() {
    let repo = repo_with_history(
        "fix/77",
        &[
            "ui: add a menu\n\nFixes #1",
            "api: remove the cache\n\nFixes #2",
            "ui: handle resize\n\nFixes #3",
        ],
    );
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");
    answer_with_issue(bin.path(), "#77");
    smith_committing(bin.path(), repo.path())
        .args(["--yes", "--all", "--style", "repo"])
        .assert()
        .success();
    let message = git_output(repo.path(), &["log", "-1", "--format=%B"]);
    assert!(
        message.starts_with("cart: persist cart contents across sessions\n"),
        "{message}"
    );
    assert!(message.trim_end().ends_with("\n\nFixes #77"), "{message}");
}

#[test]
fn pr_title_rules_follow_the_history() {
    let repo = repo_with_history("main", &["Added a", "Fixed b", "Removed c"]);
    git(repo.path(), &["checkout", "-q", "-b", "cart"]);
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-q", "-m", "Added d"]);
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "pr-success.json");
    smith_with_bin(bin.path(), repo.path())
        .args(["pr", "--dry-run", "--style", "repo"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Style: plain sentences"));
    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("past tense"), "{prompt}");
        assert!(!prompt.contains("Conventional Commits header"), "{prompt}");
    }
}

/// Run `git commit <args>` with the real hook, `smith` and the fake claude on PATH. The editor
/// (`core.editor` in the user's config) saves what it was shown to `<bin>/seen.txt` and changes
/// nothing. Returns the exit status,
/// what the editor saw (if it opened) and stderr.
fn commit_with_hook(
    bin: &Path,
    repo: &Path,
    args: &[&str],
    env: &[(&str, &str)],
) -> (bool, Option<String>, String) {
    let smith_dir = assert_cmd::cargo::cargo_bin("smith")
        .parent()
        .unwrap()
        .to_path_buf();
    let mut paths = vec![bin.to_path_buf(), smith_dir];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let seen = bin.join("seen.txt");
    let _ = std::fs::remove_file(&seen);
    let _ = std::fs::remove_file(bin.join("args.txt"));
    let editor = format!(
        "f() {{ cp \"$1\" '{}'; }}; f",
        seen.display().to_string().replace('\\', "/")
    );
    let config = bin.join("gitconfig");
    git(
        repo,
        &[
            "config",
            "--file",
            config.to_str().unwrap(),
            "core.editor",
            &editor,
        ],
    );
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false", "commit"])
        .args(args)
        .current_dir(repo)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("COMMITSMITH_CONFIG", "")
        .env_remove("COMMITSMITH_PROVIDER")
        .env_remove("COMMITSMITH_MODEL")
        .env("GIT_CONFIG_GLOBAL", &config)
        .env_remove("GIT_EDITOR")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    (
        out.status.success(),
        std::fs::read_to_string(&seen).ok(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A repository with the hook, one staged and one unstaged change, and a fake claude.
fn repo_with_hook(install_args: &[&str]) -> (tempfile::TempDir, tempfile::TempDir) {
    let repo = repo_with_change();
    git(repo.path(), &["add", "-A"]);
    std::fs::write(repo.path().join("later.txt"), "not yet\n").unwrap();
    let bin = tempfile::tempdir().unwrap();
    fake_claude(bin.path(), "success.json");
    smith_with_bin(bin.path(), repo.path())
        .args(["hook", "install"])
        .args(install_args)
        .assert()
        .success()
        .stderr(predicate::str::contains("prepare-commit-msg"));
    (repo, bin)
}

fn hook_path(repo: &Path) -> std::path::PathBuf {
    repo.join(".git/hooks/prepare-commit-msg")
}

#[test]
fn hook_commits_the_draft_without_an_editor() {
    let (repo, bin) = repo_with_hook(&[]);
    // Comments must not end up in the message, even when git is told to keep them.
    let args = ["-s", "-v", "--cleanup=verbatim"];
    let (ok, seen, stderr) = commit_with_hook(bin.path(), repo.path(), &args, &[]);
    assert!(ok, "{stderr}");
    assert_eq!(seen, None);
    // The draft is shown, since no editor shows it.
    assert!(stderr.contains("  feat(cart): "), "{stderr}");
    let message = git_output(repo.path(), &["log", "-1", "--format=%B"]);
    assert!(message.starts_with("feat(cart): "), "{message}");
    assert!(message.contains("Signed-off-by: T"), "{message}");
    assert!(
        !message.contains('#') && !message.contains("diff --git"),
        "{message}"
    );
    assert!(!repo.path().join(".git/COMMITSMITH_DRAFT").exists());

    // Everything else still opens the user's editor.
    let (ok, seen, stderr) = commit_with_hook(bin.path(), repo.path(), &["--amend"], &[]);
    assert!(ok, "{stderr}");
    assert!(seen.unwrap().starts_with("feat(cart): "));

    // So does a commit without a draft.
    git(repo.path(), &["add", "-A"]);
    fake_claude(bin.path(), "not-signed-in.json");
    let (ok, seen, stderr) = commit_with_hook(bin.path(), repo.path(), &[], &[]);
    assert!(!ok && seen.is_some());
    assert!(stderr.contains("no drafted message"), "{stderr}");

    // And GIT_EDITOR, which beats core.editor, sees the draft.
    fake_claude(bin.path(), "success.json");
    let (ok, _, stderr) =
        commit_with_hook(bin.path(), repo.path(), &[], &[("GIT_EDITOR", "false")]);
    assert!(!ok, "{stderr}");
}

#[test]
fn hook_keeps_the_editor_the_repository_had() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    let editors = || {
        let out = std::process::Command::new("git")
            .args(["config", "--local", "--get-all", "core.editor"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let run = |args: &[&str]| {
        smith_with_bin(bin.path(), repo.path())
            .arg("hook")
            .args(args)
            .assert()
            .success();
    };
    git(repo.path(), &["config", "core.editor", "echo mine"]);
    run(&["install"]);
    run(&["install"]);
    assert_eq!(editors().lines().count(), 2, "{}", editors());
    // The repository's own editor is used for messages smith didn't draft.
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false", "commit", "--amend"])
        .current_dir(repo.path())
        .env_remove("GIT_EDITOR")
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("mine"),
        "{out:?}"
    );
    run(&["install", "--edit"]);
    assert_eq!(editors(), "echo mine\n");
    run(&["install"]);
    run(&["uninstall"]);
    assert_eq!(editors(), "echo mine\n");
    assert!(!repo.path().join(".git/commitsmith-editor").exists());
}

#[test]
fn hook_drafts_the_message_of_a_plain_commit() {
    let (repo, bin) = repo_with_hook(&["--edit"]);
    // The hook describes what is staged, whatever the config says.
    std::fs::write(repo.path().join(".commitsmith.toml"), "scope = \"all\"\n").unwrap();
    let (ok, seen, stderr) = commit_with_hook(bin.path(), repo.path(), &[], &[]);
    assert!(ok, "{stderr}");
    let seen = seen.unwrap();
    assert!(seen.starts_with("feat(cart): "), "{seen}");
    assert!(seen.contains("# Drafted by smith with claude."), "{seen}");
    let message = git_output(repo.path(), &["log", "-1", "--format=%B"]);
    assert!(message.starts_with("feat(cart): "), "{message}");
    assert!(!message.contains("Drafted by"), "{message}");
    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("a.txt"), "{prompt}");
        assert!(!prompt.contains("later.txt"), "{prompt}");
    }
}

#[test]
fn hook_sees_what_commit_all_and_paths_will_commit() {
    let (repo, bin) = repo_with_hook(&["--edit"]);
    git(repo.path(), &["reset", "-q"]);
    let (ok, seen, stderr) = commit_with_hook(bin.path(), repo.path(), &["-a", "-v", "-s"], &[]);
    assert!(ok, "{stderr}");
    assert!(seen.unwrap().starts_with("feat(cart): "));
    let message = git_output(repo.path(), &["log", "-1", "--format=%B"]);
    assert!(message.contains("Signed-off-by: T"), "{message}");
    assert!(!message.contains("diff --git"), "{message}");

    std::fs::write(repo.path().join("a.txt"), "three\n").unwrap();
    git(repo.path(), &["add", "later.txt"]);
    let (ok, seen, stderr) = commit_with_hook(bin.path(), repo.path(), &["a.txt"], &[]);
    assert!(ok, "{stderr}");
    assert!(seen.unwrap().starts_with("feat(cart): "));
    #[cfg(unix)]
    {
        let prompt = std::fs::read_to_string(bin.path().join("prompt.txt")).unwrap();
        assert!(prompt.contains("+three"), "{prompt}");
        assert!(!prompt.contains("later.txt"), "{prompt}");
    }
}

#[test]
fn hook_leaves_commits_that_have_a_message_alone() {
    let (repo, bin) = repo_with_hook(&["--edit"]);
    let called = || bin.path().join("args.txt").exists();

    let (ok, _, stderr) = commit_with_hook(bin.path(), repo.path(), &["-m", "mine"], &[]);
    assert!(ok, "{stderr}");
    assert!(!called());
    let (ok, seen, _) = commit_with_hook(bin.path(), repo.path(), &["--amend"], &[]);
    assert!(ok && !called());
    assert!(seen.unwrap().starts_with("mine\n"));

    // No editor, no text and the off switch: git's own "empty message" ends these.
    git(repo.path(), &["add", "-A"]);
    let (ok, _, _) = commit_with_hook(bin.path(), repo.path(), &["--no-edit"], &[]);
    assert!(!ok && !called());
    let off = [("COMMITSMITH_HOOK", "0")];
    let (ok, seen, _) = commit_with_hook(bin.path(), repo.path(), &[], &off);
    assert!(!ok && !called());
    assert!(!seen.unwrap().contains("smith"));

    // A template with text of its own.
    let template = bin.path().join("template.txt");
    std::fs::write(&template, "Ticket:\n").unwrap();
    let (_, seen, _) = commit_with_hook(
        bin.path(),
        repo.path(),
        &["-t", template.to_str().unwrap()],
        &[],
    );
    assert!(!called());
    assert!(seen.unwrap().starts_with("Ticket:\n"));
}

#[test]
fn hook_problems_never_stop_the_editor() {
    let (repo, bin) = repo_with_hook(&["--edit"]);
    fake_claude(bin.path(), "not-signed-in.json");
    let (_, seen, stderr) = commit_with_hook(bin.path(), repo.path(), &[], &[]);
    assert!(seen.is_some());
    assert!(stderr.contains("no drafted message"), "{stderr}");

    fake_claude(bin.path(), "success.json");
    std::fs::write(repo.path().join(".env"), "A=1\n").unwrap();
    git(repo.path(), &["add", "-f", ".env"]);
    let (_, seen, stderr) = commit_with_hook(bin.path(), repo.path(), &[], &[]);
    assert!(seen.is_some());
    assert!(!bin.path().join("args.txt").exists());
    assert!(stderr.contains("the diff was not sent"), "{stderr}");
}

#[test]
fn hook_install_and_uninstall_only_touch_our_own_hook() {
    let (repo, bin) = repo_with_hook(&["--edit"]);
    let hook = hook_path(repo.path());
    let run = |what: &str| {
        smith_with_bin(bin.path(), repo.path())
            .args(["hook", what])
            .assert()
    };
    run("install")
        .success()
        .stderr(predicate::str::contains("Already installed"));
    run("uninstall").success();
    assert!(!hook.exists());
    run("uninstall")
        .success()
        .stderr(predicate::str::contains("not installed"));

    std::fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap();
    run("install")
        .code(2)
        .stderr(predicate::str::contains("smith hook run \"$@\" || true"));
    run("uninstall").code(2);
    assert_eq!(
        std::fs::read_to_string(&hook).unwrap(),
        "#!/bin/sh\nexit 0\n"
    );
}

#[test]
fn hook_install_follows_hooks_path_and_worktrees() {
    let repo = repo_with_change();
    let bin = tempfile::tempdir().unwrap();
    let install = |dir: &Path| {
        smith_with_bin(bin.path(), dir)
            .args(["hook", "install"])
            .assert()
    };
    // git runs a worktree's hooks from the main repository.
    let trees = tempfile::tempdir().unwrap();
    let tree = trees.path().join("tree");
    git(
        repo.path(),
        &["worktree", "add", "-q", tree.to_str().unwrap()],
    );
    install(&tree).success();
    assert!(hook_path(repo.path()).exists());
    std::fs::write(tree.join("a.txt"), "tree\n").unwrap();
    fake_claude(bin.path(), "success.json");
    let (ok, seen, stderr) = commit_with_hook(bin.path(), &tree, &["-a"], &[]);
    assert!(ok, "{stderr}");
    assert_eq!(seen, None);
    let message = git_output(&tree, &["log", "-1", "--format=%B"]);
    assert!(message.starts_with("feat(cart): "), "{message}");

    git(repo.path(), &["config", "core.hooksPath", ".githooks"]);
    install(repo.path()).success();
    assert!(repo.path().join(".githooks/prepare-commit-msg").exists());

    let shared = trees.path().join("shared");
    git(
        repo.path(),
        &["config", "core.hooksPath", shared.to_str().unwrap()],
    );
    install(repo.path())
        .code(2)
        .stderr(predicate::str::contains("other repositories"));
    assert!(!shared.exists());
}

/// A repo with one commit (`tracked.txt`) and some untracked files.
fn repo_for_ignore() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("tracked.txt"), "t\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "chore: start"]);
    for file in ["a.log", "app/b.log", "app/build/out.bin", "vendor/lib/x.js"] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x\n").unwrap();
    }
    dir
}

fn smith_ignore(repo: &Path) -> Command {
    let mut cmd = Command::cargo_bin("smith").unwrap();
    cmd.env("COMMITSMITH_CONFIG", "")
        .env("NO_COLOR", "1")
        .current_dir(repo)
        .arg("ignore");
    cmd
}

fn gitignore(repo: &Path) -> String {
    std::fs::read_to_string(repo.join(".gitignore")).unwrap_or_default()
}

#[test]
fn ignore_creates_gitignore_and_adds_matching_patterns() {
    let repo = repo_for_ignore();
    smith_ignore(repo.path())
        .args(["*.log", "vendor/"])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("Added *.log to .gitignore (matches 2 paths)")
                .and(predicate::str::contains("Added vendor/ to .gitignore")),
        );
    assert_eq!(gitignore(repo.path()), "*.log\nvendor/\n");
    assert_eq!(
        git_output(repo.path(), &["status", "--porcelain"]),
        "?? .gitignore\n?? app/\n"
    );
}

#[test]
fn ignore_adds_nothing_when_a_pattern_matches_nothing() {
    let repo = repo_for_ignore();
    std::fs::write(repo.path().join(".gitignore"), "/target").unwrap();
    smith_ignore(repo.path())
        .args(["a.log", "missing/"])
        .assert()
        .code(3)
        .stderr(predicate::str::contains(
            "nothing here matches `missing/`, so nothing was added",
        ));
    assert_eq!(gitignore(repo.path()), "/target");
}

#[test]
fn ignore_skips_what_existing_rules_already_ignore() {
    let repo = repo_for_ignore();
    std::fs::write(repo.path().join(".gitignore"), "*.log\nvendor/\n").unwrap();
    smith_ignore(repo.path())
        .args(["*.log", "app/b.log", "vendor/lib/x.js"])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("*.log is already in .gitignore (line 1)")
                .and(predicate::str::contains(
                    "app/b.log: nothing to add, the 1 path it matches is already ignored by .gitignore:1 (*.log)",
                ))
                .and(predicate::str::contains("already ignored by .gitignore:2 (vendor/)")),
        );
    assert_eq!(gitignore(repo.path()), "*.log\nvendor/\n");
}

#[test]
fn ignore_says_what_was_partly_ignored_or_un_ignored() {
    let repo = repo_for_ignore();
    std::fs::write(repo.path().join(".gitignore"), "a.log\n!app/b.log\n").unwrap();
    smith_ignore(repo.path())
        .arg("*.log")
        .assert()
        .success()
        .stderr(
            predicate::str::contains("1 of them was already ignored by .gitignore:1 (a.log)").and(
                predicate::str::contains("app/b.log is un-ignored by .gitignore:2 (!app/b.log)"),
            ),
        );
    assert_eq!(gitignore(repo.path()), "a.log\n!app/b.log\n*.log\n");
}

#[test]
fn ignore_from_a_subdirectory_anchors_the_pattern_there() {
    let repo = repo_for_ignore();
    let mut cmd = smith_ignore(&repo.path().join("app"));
    cmd.arg("build/").assert().success();
    assert_eq!(gitignore(repo.path()), "app/build/\n");
}

#[test]
fn ignore_dry_run_and_tracked_files() {
    let repo = repo_for_ignore();
    smith_ignore(repo.path())
        .args(["tracked.txt", "--dry-run"])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("Would add tracked.txt")
                .and(predicate::str::contains(
                    "git rm -r --cached -- tracked.txt",
                ))
                .and(predicate::str::contains("Dry run")),
        );
    assert!(!repo.path().join(".gitignore").exists());
    smith_ignore(repo.path()).arg("!a.log").assert().code(2);
}
