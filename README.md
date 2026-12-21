# Commitsmith

`smith` reads the uncommitted changes in your git repository, asks the
[Claude Code](https://code.claude.com) or [Codex](https://github.com/openai/codex) CLI to write a
commit message, lets you revise it, and commits.

Status: early development. See the milestones below.

## Install (prebuilt binary)

Each [release](https://github.com/vijay-kartik/commitsmith/releases) has a standalone `smith`
binary for:

| Platform | File |
|---|---|
| macOS, Apple Silicon | `smith-<version>-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `smith-<version>-x86_64-apple-darwin.tar.gz` |
| Windows, x64 | `smith-<version>-x86_64-pc-windows-msvc.zip` |

Unpack it and put `smith` (or `smith.exe`) somewhere on your PATH. Each file has a `.sha256`
next to it. The macOS binaries are not signed yet, so the first run may need
`xattr -d com.apple.quarantine ./smith`.

To publish a release, set `version` in `Cargo.toml`, merge, then push a matching tag
(`git tag v0.2.0 && git push origin v0.2.0`). The Release workflow builds the binaries and
attaches them to a GitHub Release for that tag.

## Install (from source)

```
cargo install --git https://github.com/vijay-kartik/commitsmith
```

This installs one binary, `smith`. You also need `git` and at least one of `claude` or `codex`
on your PATH, logged in.

## Usage

```
smith doctor      # check that git, claude and codex are installed
smith             # generate, review and commit (coming in M1-M3)
smith --help
```

## Milestones

| # | Scope | Status |
|---|---|---|
| M0 | Scaffold, CI on Linux/macOS/Windows, CLI skeleton, `smith doctor` | in progress |
| M1 | Repo detection and change collection | |
| M2 | Claude adapter, JSON schema, parsing, validation | |
| M3 | Review loop, editor, commit | |
| M4 | Codex adapter and auto-detection | |
| M5 | Config file, `--json`, secret check, polish | |
| M6 | Release packaging | |
