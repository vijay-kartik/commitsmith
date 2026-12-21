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
smith --dry-run   # write a commit message for your changes and print it
smith -v          # also show the diff, the claude command, timing and cost
smith             # generate, review and commit (the review loop and commit come in M3)
smith --help
```

Until M3, `smith` prints the message without committing. To commit it yourself:
`smith --dry-run | git commit -F -`.

## How the message is written

`smith` sends a prompt (instructions, branch, the last 5 commit subjects, the file list and the
diff) to `claude -p` on stdin, with no tools, no MCP servers and no saved session. Claude must
answer with JSON matching a schema (`type`, `scope`, `subject`, `body`, `breaking_change`).
`smith` checks it: the subject must be one line of at most 72 characters; a trailing period, a
repeated `type(scope):` prefix and long body lines are fixed automatically. An answer that still
doesn't fit is sent back once with the problem, then `smith` gives up with exit code 5.

`--style conventional` (the default) renders `type(scope)!: subject`, the body, and a
`BREAKING CHANGE:` footer. `--style plain` renders only the subject and body. `--hint` adds your
own context, `--model` picks the Claude model, and `--json` prints the message and its fields as
JSON.

Your diff is sent to Anthropic through your own `claude` login; `smith` never sees an API key.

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
| M2 | Claude adapter, JSON schema, parsing, validation | done |
| M3 | Review loop, editor, commit | |
| M4 | Codex adapter and auto-detection | |
| M5 | Config file, `--json`, secret check, polish | |
| M6 | Release packaging | |

## License

MIT. See [LICENSE](LICENSE).
