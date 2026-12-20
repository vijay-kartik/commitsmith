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

#[test]
fn generate_is_not_built_yet() {
    Command::cargo_bin("smith")
        .unwrap()
        .assert()
        .code(1)
        .stderr(predicate::str::contains("smith doctor"));
}
