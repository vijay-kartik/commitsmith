# Commitsmith

[![CI](https://github.com/vijay-kartik/commitsmith/actions/workflows/ci.yml/badge.svg)](https://github.com/vijay-kartik/commitsmith/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Website: [vijay-kartik.github.io/commitsmith](https://vijay-kartik.github.io/commitsmith/)**

**Commit messages written from your diff, by the AI CLI you already use.**

`smith` reads the uncommitted changes in your git repository, asks the
[Claude Code](https://code.claude.com) or [Codex](https://github.com/openai/codex) CLI to write a
commit message, lets you revise it in plain words, and commits. One small binary for Linux, macOS
and Windows. No API keys: it uses your existing `claude` or `codex` login.

![smith writes a commit message, takes feedback, and commits](docs/demo.gif)

<sub>The recording is the real `smith` binary; the model's replies are canned so the demo is
repeatable.</sub>

## Why

- **Run it anywhere in a repo.** It finds the repository, describes what's staged (or everything,
  if nothing is), and leaves lock files, binaries and minified files out of the prompt.
- **You stay in charge.** Commit, give feedback ("mention the expiry, shorter body"), edit in your
  editor, or ask for another draft. Nothing is committed until you say so.
- **Messages that fit your history.** Conventional Commits by default (`feat(cart): ...`), plain
  subject and body, or `--style repo` to match the repository's last 20 commits. The model answers
  in checked JSON, so subjects stay one line under 72 characters.
- **Careful with your code.** A secret check runs before any diff leaves your machine, Claude runs
  with no tools, and Codex runs in a read-only sandbox.
- **Scriptable.** `--yes`, `--dry-run` and `--json` for hooks and scripts.

## Quick start

```
# 1. Install (macOS and Linux; Windows and other ways below)
brew install vijay-kartik/tap/commitsmith

# 2. Check that git and claude or codex are found
smith doctor

# 3. In any repository with changes
git add -p        # optional: stage what you want committed
smith
```

## Install

You need `git` and at least one of `claude` or `codex` on your PATH, logged in. Then pick one:

**Homebrew** (macOS and Linux)

```
brew install vijay-kartik/tap/commitsmith
```

**Scoop** (Windows)

```
scoop bucket add commitsmith https://github.com/vijay-kartik/scoop-bucket
scoop install commitsmith
```

**Cargo** (any platform with Rust 1.85 or later; builds from source)

```
cargo install commitsmith
```

**Install script, Linux and macOS**

```
curl -fsSL https://raw.githubusercontent.com/vijay-kartik/commitsmith/main/install/install.sh | sh
```

**Install script, Windows (PowerShell)**

```
irm https://vijay-kartik.github.io/commitsmith/install.ps1 | iex
```

The Windows script and the build it installs come from the
[website](https://vijay-kartik.github.io/commitsmith/#install), not github.com, so this works on
company networks that block GitHub. If scripts are blocked too, download
[smith-windows-x64.zip](https://vijay-kartik.github.io/commitsmith/download/smith-windows-x64.zip),
unzip it and put `smith.exe` in a folder on your PATH.

The scripts download the right binary of the latest
[release](https://github.com/vijay-kartik/commitsmith/releases), check its SHA-256, and put it
in `~/.local/bin` (Linux, macOS) or `%LOCALAPPDATA%\Programs\smith` (Windows, added to your
PATH). Set `SMITH_VERSION` to pick a version and `SMITH_INSTALL_DIR` to pick the folder.

Upgrade with `brew upgrade commitsmith`, `scoop update commitsmith`, `cargo install commitsmith`
or by running the script again. Every way installs the same `smith` command.

**By hand**: each release has a standalone binary, with a `.sha256` next to it:

| Platform | File |
|---|---|
| Linux, x86_64 (static) | `smith-<version>-x86_64-unknown-linux-musl.tar.gz` |
| Linux, ARM64 (static) | `smith-<version>-aarch64-unknown-linux-musl.tar.gz` |
| macOS, Apple Silicon | `smith-<version>-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `smith-<version>-x86_64-apple-darwin.tar.gz` |
| Windows, x64 | `smith-<version>-x86_64-pc-windows-msvc.zip` |

Unpack it and put `smith` (or `smith.exe`) on your PATH. The macOS binaries are not signed yet,
so a browser-downloaded one may need `xattr -d com.apple.quarantine ./smith` before its first
run (the install script doesn't).

**Latest code from `main`**: `cargo install --git https://github.com/vijay-kartik/commitsmith`.

## Usage

```
smith doctor      # check that git, claude and codex are installed
smith config      # show the settings in effect and where each comes from
smith             # write a commit message, review it, and commit
smith --dry-run   # only print the message
smith --yes       # commit the first draft without asking
smith -v          # also show the diff, the claude command, timing and cost
smith explain     # explain in plain words what the uncommitted changes do
smith pr          # write a pull request title and description for the branch
smith ignore build/ '*.log'   # add patterns to .gitignore, if something matches them
smith hook install   # make a plain `git commit` here use a drafted message
smith --help
```

Output is in color in a terminal and plain when piped. Set `NO_COLOR=1` to turn colors off.

## Reviewing the message

In a terminal, `smith` shows the draft and asks what to do next:

| Choice | What happens |
|---|---|
| Commit | Runs `git commit -F` with the message. Hooks and signing run as usual. |
| Give feedback and regenerate | Asks for a line of feedback (for example "mention the expiry, shorter body") and asks for a new draft. Feedback adds up: each new draft sees every earlier draft and comment. |
| Edit in your editor | Opens the draft in `GIT_EDITOR`, `core.editor`, `VISUAL` or `EDITOR` (else `notepad` on Windows, `vi` elsewhere). What you save is used as is. |
| Regenerate | Asks for a different draft from the same changes. |
| Print only | Prints the message on stdout and exits without committing. |
| Quit | Exits with code 130 (Escape, `q` and Ctrl-C do the same). |

If nothing was staged, `smith` described all your changes, so before committing it asks to stage
them all with `git add --all` (`-a` stages without asking). If a hook or signing makes
`git commit` fail, `smith` exits with code 6 and keeps the message in `.git/COMMITSMITH_MSG`;
commit it later with `git commit -F .git/COMMITSMITH_MSG`.

When stdin, stdout or stderr isn't a terminal (a script, a pipe, a git hook), `smith` prints the
message and commits nothing, unless you pass `--yes`. `smith --yes --json` commits and prints
the message and the new commit's hash as JSON.

## How the message is written

`smith` sends a prompt (instructions, branch, the file list and the diff) on stdin to one of two CLIs:

- **Claude Code**: `claude -p --output-format json --json-schema ...`, with no tools, no MCP
  servers and no saved session.
- **Codex**: `codex exec --output-schema <file> --output-last-message <file> --sandbox read-only
  --ephemeral -`. Codex can read the repository but not change it, and `smith` reads its final
  message from the file.

`--provider claude` or `--provider codex` picks one; by default `smith` uses `claude` if it is on
your PATH, otherwise `codex`. The model must answer with JSON matching a schema (`type`, `scope`,
`subject`, `body`, `breaking_change`).
`smith` checks it: the subject must be one line of at most 72 characters; a trailing period, a
repeated `type(scope):` prefix and long body lines are fixed automatically. An answer that still
doesn't fit is sent back once with the problem, then `smith` gives up with exit code 5.

`--style conventional` (the default) renders `type(scope)!: subject`, the body, and a
`BREAKING CHANGE:` footer. `--style plain` renders only the subject and body. `--style repo` matches
the repository's own commits (see below). `--hint` adds your own context, `--model` is passed to the
provider, and `--json` prints the message and its fields as JSON.

### Matching the repository's style

With `--style repo`, `smith` learns the style from the last 20 commits on the current branch and says
what it found. Those commits' subjects are then part of the prompt. Put `style = "repo"` in the config
to have it always on; with the other styles the history isn't read.

```
Style: Conventional Commits with scopes, imperative ("add"), issues as `Refs: #123` (from the last 20 commits)
```

| It looks at | And matches |
|---|---|
| The first line | `type(scope): subject`, `area: subject` or a plain sentence, and capital or lowercase |
| Scopes | Whether commits have them, and the names already in use |
| Tense | "add", "added", "adds" or "adding" |
| Issue references | Where they go and how they look: `[ABC-12] ...`, `feat(ABC-12): ...`, `... (#12)`, `Fixes #12` |
| Bodies | Left out when hardly any commit has one |

An issue number is only added when your branch name (`fix/123-login`), `--hint` or feedback mentions
it. Merges, reverts, fixups and commits by bots are skipped, newer commits count more than older
ones, and the pull request numbers GitHub adds to squash merges aren't taken for issues. With fewer
than 3 commits to learn from, `smith` writes Conventional Commits.

Use `instructions` in the config for rules the history doesn't show.

Your diff is sent to Anthropic or OpenAI through your own `claude` or `codex` login; `smith`
never sees an API key.

## Explaining your changes

`smith explain` tells you what your uncommitted changes are about, without writing a commit
message or committing anything. It sends the same changes `smith` would describe (what's staged,
or everything if nothing is; `--scope` picks), and prints a short summary and a few points:

```
$ smith explain
✔ Repo: shop (feat/cart)
✔ Changes: 2 files changed (+41 -3)

Saves the cart in `localStorage` and restores it on page load, so items survive a refresh.

- Add `saveCart()` and `loadCart()` in `cart.js`
- Clear the stored cart after checkout
- `console.log` left in `loadCart()`
```

It points out what a reviewer should notice, such as a changed public API, a new setting or
leftover debug output. `--json` prints `summary`, `points`, `text`, `provider` and `files`.
`--provider`, `--model`, `--hint`, `--scope`, `--no-secret-check`, `-C` and `-v` work as for
commits, and so do the settings below except `style` and `instructions`. Because it changes
nothing, it also runs during a merge or rebase.

## Ignoring files

`smith ignore` adds files, directories or patterns to the `.gitignore` at the top of the
repository, but only when something in the working tree matches them, so a typo doesn't end up
in the file:

```
$ smith ignore build/ '*.log'
✔ Added build/ to .gitignore (matches 12 paths)
✔ Added *.log to .gitignore (matches 3 paths)
  1 of them was already ignored by app/.gitignore:2 (debug.log).
```

- Patterns are gitignore patterns, such as `build/`, `*.log` or `docs/**/*.pdf`. Quote globs so
  your shell doesn't expand them. git decides what they match, so they work exactly as they
  would in the file.
- They are relative to the directory you run in. From `app/`, `build/` is added as `app/build/`.
  Start a pattern with `/` to anchor it at the top of the repository.
- If a pattern matches nothing, nothing is added (exit code 3), not even the other patterns.
- If the line is already in `.gitignore`, or everything it matches is already ignored by
  another rule (for example `node_modules/x` under `node_modules/`), it isn't added again and
  smith names the rule. If only some matches are ignored already, the pattern is added and smith
  says which rule covered the rest. A rule in `.git/info/exclude` or your global excludes file
  doesn't count, since it only applies on your machine.
- If a `!pattern` un-ignores something the new line matches, smith says so: the new line comes
  last, so it wins.
- Files git already tracks stay tracked. smith lists them with the `git rm -r --cached` command
  that stops tracking them.
- `--dry-run` shows what would be added. `-C` works as for the other commands. Negations and
  comments are refused: edit `.gitignore` by hand for those.

## Git hook

Prefer to keep typing `git commit`? Run this once in a repository:

```
smith hook install
```

It adds a `prepare-commit-msg` hook. From then on, a plain `git commit` drafts a message for what
is being committed, shows it, and **commits with it straight away**, without opening your editor.
`git commit -a` and `git commit <file>` work too. To change the message afterwards, use
`git commit --amend`.

To look at each draft first, install with `smith hook install --edit`: the draft then opens in your
editor. Delete the message there to cancel, because closing the editor without changes commits it.

- Commits that already have a message are left alone: `-m`, `-F`, `--amend`, `-c`, merges,
  squashes, rebases, and templates with text of their own. So is `--no-edit`.
- If no draft can be made (not logged in, offline, a timeout, or the secret check found
  something), it says why and the editor opens as usual. The hook never blocks the commit.
- `COMMITSMITH_HOOK=0 git commit` skips the draft once. Ctrl-C while it is drafting cancels the
  commit.
- The hook uses the settings below, except `scope`.
- `smith hook uninstall` removes it.
- git always opens an editor after this hook, so `smith` also adds a `core.editor` to the
  repository's `.git/config`. It accepts the draft and opens your own editor for everything else,
  such as `--amend` and rebases. If `GIT_EDITOR` is set, it wins and the draft opens there.

The hook goes where git looks for hooks, including a `core.hooksPath` inside the repository. If you
already have a `prepare-commit-msg` hook, `smith` doesn't change it and shows the line to add.

## Pull request descriptions

`smith pr` writes a pull request title and description from the commits on the current branch.
It finds where the branch left its base (`origin/HEAD`, else `origin/main`, `origin/master`,
`main` or `master`; `--base <branch>` picks another), and sends the model every commit subject
and body since then, the file list and the branch's diff. Uncommitted changes are left out.

![smith pr shows a draft title and description, and a menu to create the pull request](docs/smith-pr.png)

The title follows `--style` and is at most 72
characters. The body is GitHub Markdown: a short summary and a `## Changes` list. If the
repository has a pull request template (`.github/pull_request_template.md` and the other places
GitHub looks), the body fills in its headings instead, with `TODO` where the commits can't tell.

The review menu is the same as for commits, with **Create the pull request (gh pr create)** in
place of Commit. It runs the [GitHub CLI](https://cli.github.com), so it appears only when `gh`
is on your PATH; gh may ask where to push the branch. If gh fails, the description stays in
`.git/COMMITSMITH_PR.md`.

```
smith pr                  # review, then create with gh or print
smith pr --base develop   # the pull request goes into develop
smith pr --dry-run        # print the title, a blank line, and the body
smith pr --yes --draft    # create a draft pull request from the first version
smith pr --json           # title, body, base and commit count as JSON
```

`--provider`, `--model`, `--hint`, `--no-secret-check`, `-C` and `-v` work as for commits, and
so do the settings below except `scope` and `instructions`.

## Configuration

Settings come from, highest first: command-line flags, the `COMMITSMITH_PROVIDER` and
`COMMITSMITH_MODEL` environment variables, `.commitsmith.toml` in the repository root, your user
config file, then the defaults below. The user file is `~/.config/commitsmith/config.toml` on
Linux, `~/Library/Application Support/commitsmith/config.toml` on macOS and
`%APPDATA%\commitsmith\config\config.toml` on Windows; set `COMMITSMITH_CONFIG` to use another
path. `smith config` prints every setting and where it came from.

```toml
provider = "auto"          # claude | codex | auto
model = ""                 # passed to the provider when set
style = "conventional"     # conventional | plain | repo
scope = "auto"             # staged | all | auto
language = "en"            # language for the subject and body
timeout_secs = 120         # how long the provider may take
max_diff_bytes = 61440     # diff budget in total
max_file_bytes = 8192      # diff budget per file
exclude = ["dist/**"]      # more files whose diff isn't sent (user and repo lists add up)
instructions = ""          # house rules added to the prompt
secret_check = true        # stop before sending a diff that looks like it has secrets
```

Unknown keys and bad values are errors (exit code 2), so typos don't go unnoticed.

## Secret check

Before anything is sent, `smith` looks at the added lines and file names for obvious secrets:
private keys, AWS, GitHub, Slack, Anthropic, OpenAI, Google and Stripe keys, `.env` files, and
`.pem`/`.key` files. It lists what it found (file and line, never the secret itself). In a
terminal it asks before sending; otherwise it stops with exit code 2. Pass `--no-secret-check`
or set `secret_check = false` to skip it. It's a seatbelt, not a full secret scanner.

## Which changes are described

- If anything is staged, only the staged changes (that is what will be committed).
- Otherwise all tracked changes plus untracked files (`--scope all`, or `-a` to stage them).
- Binary files, lock files (`Cargo.lock`, `package-lock.json`, `yarn.lock`, ...) and minified
  files are listed by name, but their diffs are not sent.
- The diff is capped at 8 KB per file and 60 KB in total. When it doesn't fit, smaller hunks go
  in first, every file stays in the overview, and the cut places are marked.
- During a merge, rebase, cherry-pick or revert, `smith` stops (git writes those messages)
  unless you pass `--force`.

## Contributing

Issues and pull requests are welcome. `cargo test` runs the test suite; CI runs it on
Linux, macOS and Windows. Release notes are in [CHANGELOG.md](CHANGELOG.md).

### Releasing

1. Set `version` in `Cargo.toml` and move the `Unreleased` notes in `CHANGELOG.md` under it.
2. Merge to `main`, then push a matching tag: `git tag v0.1.0 && git push origin v0.1.0`.
3. The Release workflow checks the tag matches `Cargo.toml`, builds the five binaries, smoke
   tests each, and publishes a GitHub Release with the archives, checksums and install scripts.
4. It then runs the Packages workflow, which writes `Formula/commitsmith.rb` to
   [vijay-kartik/homebrew-tap](https://github.com/vijay-kartik/homebrew-tap) and
   `bucket/commitsmith.json` to [vijay-kartik/scoop-bucket](https://github.com/vijay-kartik/scoop-bucket)
   (stable tags only), and runs `cargo publish` unless that version is already on crates.io.
   It needs two repository secrets; without one, that step is skipped with a warning:
   - `PACKAGES_TOKEN`: a fine-grained token with Contents read and write on the two repositories.
   - `CARGO_REGISTRY_TOKEN`: a crates.io token with the publish-new and publish-update scopes.

   To redo a release's packages, run Actions > Packages > Run workflow with the tag.
5. When the Release run ends, the Pages workflow publishes the website again with the new Windows
   build. To redo that, run Actions > Pages > Run workflow.

## License

MIT. See [LICENSE](LICENSE).
