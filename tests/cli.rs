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
    cmd.env("PATH", path_dir);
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

#[test]
fn generate_collects_changes_then_stops_before_m2() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();

    Command::cargo_bin("smith")
        .unwrap()
        .arg("-C")
        .arg(dir.path())
        .arg("-v")
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("branch: main")
                .and(predicate::str::contains("Changes: 1 file changed (+1 -0)"))
                .and(predicate::str::contains("+two"))
                .and(predicate::str::contains("M2")),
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
