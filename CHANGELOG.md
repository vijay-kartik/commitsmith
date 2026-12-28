# Changelog

All notable changes to Commitsmith. Versions follow [Semantic Versioning](https://semver.org).

## Unreleased

### New

- `smith explain` explains in plain words what the uncommitted changes do: a short summary and
  a few points, including anything a reviewer should notice. It commits nothing. `--json`,
  `--scope`, `--hint`, `--provider` and `--model` work as for commits.
- `smith ignore <pattern>...` adds files, directories or gitignore patterns to the top
  `.gitignore`, only when something in the working tree matches them. Patterns that are already
  listed, or whose matches existing rules already ignore, aren't added again; smith names the
  rule. Tracked files are pointed out with the command to untrack them. `--dry-run` shows what
  would change.

### Packaging

- Windows: the install script and the builds it downloads now come from the website
  (`irm https://vijay-kartik.github.io/commitsmith/install.ps1 | iex`), so installing works on
  networks that block github.com. The website also links the zip for installing by hand.

## 0.3.0

### New

- `smith hook install` adds a `prepare-commit-msg` hook, so a plain `git commit` drafts a
  message and commits with it, without opening the editor (`--edit` opens each draft first).
  Commits that already have a message are left alone, and a failed draft never blocks the commit. `COMMITSMITH_HOOK=0` skips it once; `smith hook uninstall` removes it.
- `--style repo` (or `style = "repo"` in the config) learns the repository's style from its last 20
  commits and matches it: Conventional Commits, `area: subject` or plain sentences, scopes, tense,
  capitals, issue references and whether commits have bodies. A `Style:` line says what it found,
  and `smith pr` titles follow it too.
- Colors in the terminal: `smith doctor`, the status lines, the draft (type, scope, subject,
  headings), the menu and prompts, the commit result, `smith pr`, `smith config` and `--help`.
  Piped output is unchanged, and `NO_COLOR` turns colors off.

### Changed

- With styles other than `repo`, the commit history is no longer read; before, the last 5 commit subjects
  were part of the prompt.

### Packaging

- The Intel Mac build is optional: when GitHub has no Mac runner free for it, the release, Homebrew
  (Apple Silicon and Linux), Scoop and crates.io go out without it. The install script then tells
  Intel Mac users to pick an earlier version or use `cargo install commitsmith`.

### Docs

- The GitHub Pages site shows `smith pr` with the new colored output.

## 0.2.0

### New

- `smith pr` writes a pull request title and description from the commits on the current branch
  since its base (`--base`, else `origin/HEAD`, `main` or `master`). It follows the repository's
  pull request template when there is one. Review it like a commit message, then create the
  pull request with `gh pr create` (`--draft` for a draft) or print it. `--yes`, `--dry-run` and
  `--json` work as for commits.

### Packaging

- Each `v*` release tag now also publishes the Homebrew formula (`vijay-kartik/tap`), the
  Scoop manifest (`vijay-kartik/scoop-bucket`) and the crate on crates.io from the release
  workflow. Pull requests check that the formula and manifest install on macOS and Windows.

## 0.1.0

First release.

- `smith` collects the uncommitted changes in the current repository (staged changes if
  anything is staged, otherwise everything), asks the Claude Code (`claude`) or Codex (`codex`)
  CLI for a commit message as schema-checked JSON, and commits it.
- Review loop: commit, give feedback and regenerate, edit in your editor, regenerate, print
  only, or quit. `--yes` commits without asking; `--dry-run` only prints.
- Providers: `--provider claude|codex|auto`; auto prefers claude, then codex.
- Config: `.commitsmith.toml` in the repository, a user config file, `COMMITSMITH_PROVIDER` and
  `COMMITSMITH_MODEL`; `smith config` shows the settings in effect and their sources.
- Secret check before sending a diff; `--no-secret-check` skips it.
- `smith doctor` checks git, claude and codex.
- Binaries for Linux (x86_64, ARM64; static), macOS (Apple Silicon, Intel) and Windows (x64),
  with install scripts for each.
- Packages: Homebrew (`brew install vijay-kartik/tap/commitsmith`), Scoop (the
  `vijay-kartik/scoop-bucket` bucket) and crates.io (`cargo install commitsmith`), updated by
  the release workflow on each tag.
