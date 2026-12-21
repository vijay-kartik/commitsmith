# Commitsmith

`smith` reads the uncommitted changes in your git repository, asks the
[Claude Code](https://code.claude.com) or [Codex](https://github.com/openai/codex) CLI to write a
commit message, lets you revise it, and commits.

Status: early development. See the milestones below.

## Install (from source)

```
cargo install --git https://github.com/vijay-kartik/commitsmith
```

This installs one binary, `smith`. You also need `git` and at least one of `claude` or `codex`
on your PATH, logged in.

## Usage

```
smith doctor      # check that git, claude and codex are installed
smith -v          # show the repo, the changes and the diff that will be sent (M1)
smith             # generate, review and commit (coming in M2-M3)
smith --help
```

## Which changes are described

- If anything is staged, only the staged changes (that is what will be committed).
- Otherwise all tracked changes plus untracked files (`--scope all`, or `-a` to stage them).
- Binary files, lock files (`Cargo.lock`, `package-lock.json`, `yarn.lock`, ...) and minified
  files are listed by name, but their diffs are not sent.
- The diff is capped at 8 KB per file and 60 KB in total. When it doesn't fit, smaller hunks go
  in first, every file stays in the overview, and the cut places are marked.
- During a merge, rebase, cherry-pick or revert, `smith` stops (git writes those messages)
  unless you pass `--force`.

## Milestones

| # | Scope | Status |
|---|---|---|
| M0 | Scaffold, CI on Linux/macOS/Windows, CLI skeleton, `smith doctor` | done |
| M1 | Repo detection and change collection | done |
| M2 | Claude adapter, JSON schema, parsing, validation | |
| M3 | Review loop, editor, commit | |
| M4 | Codex adapter and auto-detection | |
| M5 | Config file, `--json`, secret check, polish | |
| M6 | Release packaging | |

## License

MIT. See [LICENSE](LICENSE).
