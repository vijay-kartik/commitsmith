//! Colors for what smith prints: green marks, cyan paths and choices, magenta branches and
//! scopes, yellow commit types and hashes, dim side notes.
//!
//! A [`Paint`] belongs to one output stream. When that stream is neither a terminal nor
//! forced to color, every function here returns its text unchanged, so piped output has no
//! escape codes and no marks. With `NO_COLOR` a terminal keeps the marks but no colors.

use std::fmt::Display;
use std::io::IsTerminal;

use console::Style;

use crate::git::{Changes, Repo};
use crate::message::CommitType;

/// Turn colors off everywhere, prompts included, when `NO_COLOR` is set to anything but an
/// empty string, even if `CLICOLOR_FORCE` is set too. Call once, before any output.
pub fn init() {
    if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        console::set_colors_enabled(false);
        console::set_colors_enabled_stderr(false);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Paint {
    color: bool,
    marks: bool,
}

impl Paint {
    /// Unchanged text: no colors, no marks.
    pub const PLAIN: Paint = Paint {
        color: false,
        marks: false,
    };

    pub fn stdout() -> Paint {
        let color = console::colors_enabled();
        Paint {
            color,
            marks: color || std::io::stdout().is_terminal(),
        }
    }

    /// For a message or link on stdout that scripts capture, as in
    /// `git commit -m "$(smith --dry-run)"`: plain unless stdout is a terminal, even with
    /// `CLICOLOR_FORCE`.
    pub fn stdout_result() -> Paint {
        if std::io::stdout().is_terminal() {
            Paint::stdout()
        } else {
            Paint::PLAIN
        }
    }

    pub fn stderr() -> Paint {
        let color = console::colors_enabled_stderr();
        Paint {
            color,
            marks: color || std::io::stderr().is_terminal(),
        }
    }

    fn apply(self, style: Style, text: impl Display) -> String {
        style.force_styling(self.color).apply_to(text).to_string()
    }

    pub fn bold(self, text: impl Display) -> String {
        self.apply(Style::new().bold(), text)
    }

    /// Side notes. The dim attribute stays readable on light and dark themes, unlike
    /// bright black.
    pub fn dim(self, text: impl Display) -> String {
        self.apply(Style::new().dim(), text)
    }

    pub fn green(self, text: impl Display) -> String {
        self.apply(Style::new().green(), text)
    }

    pub fn red(self, text: impl Display) -> String {
        self.apply(Style::new().red(), text)
    }

    /// Paths, links and setting names.
    pub fn cyan(self, text: impl Display) -> String {
        self.apply(Style::new().cyan(), text)
    }

    /// Branch names.
    pub fn magenta(self, text: impl Display) -> String {
        self.apply(Style::new().magenta(), text)
    }

    /// Commit hashes and warnings.
    pub fn yellow(self, text: impl Display) -> String {
        self.apply(Style::new().yellow().bold(), text)
    }

    /// The `smith:` in front of an error.
    pub fn error_prefix(self) -> String {
        self.apply(Style::new().red().bold(), "smith:")
    }

    /// `✔ ` in front of a finished step, on a terminal only.
    pub fn check(self) -> String {
        self.mark(self.green("✔"))
    }

    /// `! ` in front of a warning, on a terminal only.
    pub fn warn(self) -> String {
        self.mark(self.yellow("!"))
    }

    fn mark(self, mark: String) -> String {
        if self.marks {
            format!("{mark} ")
        } else {
            String::new()
        }
    }

    pub fn marks(self) -> bool {
        self.marks
    }

    /// [`Repo::describe`] in color.
    pub fn repo(self, repo: &Repo) -> String {
        let root = self.cyan(repo.root.display());
        let Some(branch) = &repo.branch else {
            return format!("{root} {}", self.dim("(detached HEAD)"));
        };
        let end = if repo.has_commits {
            ")"
        } else {
            ", no commits yet)"
        };
        format!(
            "{root} {}{}{}",
            self.dim("(branch: "),
            self.magenta(branch),
            self.dim(end)
        )
    }

    /// [`Changes::summary`] in color.
    pub fn summary(self, changes: &Changes) -> String {
        format!(
            "{} {}{} {}{}",
            self.bold(changes.headline()),
            self.dim("("),
            self.green(format_args!("+{}", changes.additions())),
            self.red(format_args!("-{}", changes.deletions())),
            self.dim(")")
        )
    }

    /// A commit message or pull request description: the type, scope and subject of the
    /// first line, `BREAKING CHANGE:` footers and Markdown headings stand out.
    pub fn message(self, text: &str) -> String {
        if !self.color {
            return text.to_string();
        }
        let mut in_code = false;
        text.split_inclusive('\n')
            .enumerate()
            .map(|(i, line)| {
                let (line, newline) = match line.strip_suffix('\n') {
                    Some(l) => (l, "\n"),
                    None => (line, ""),
                };
                if line.trim_start().starts_with("```") {
                    in_code = !in_code;
                }
                let painted = if i == 0 {
                    self.header(line)
                } else if in_code {
                    line.to_string()
                } else if let Some(rest) = line.strip_prefix("BREAKING CHANGE:") {
                    format!(
                        "{}{rest}",
                        self.apply(Style::new().red().bold(), "BREAKING CHANGE:")
                    )
                } else if is_heading(line) {
                    self.apply(Style::new().cyan().bold(), line)
                } else {
                    line.to_string()
                };
                painted + newline
            })
            .collect()
    }

    /// `type(scope)!: subject`, or any other first line in bold.
    fn header(self, line: &str) -> String {
        let Some((ty, scope, bang, subject)) = split_header(line) else {
            return self.bold(line);
        };
        let mut s = self.yellow(ty);
        if let Some(scope) = scope {
            s += &format!("({})", self.apply(Style::new().magenta().bold(), scope));
        }
        if bang {
            s += &self.apply(Style::new().red().bold(), "!");
        }
        s + ": " + &self.bold(subject)
    }
}

fn is_heading(line: &str) -> bool {
    let rest = line.trim_start_matches('#');
    (1..=6).contains(&(line.len() - rest.len())) && rest.starts_with(' ')
}

/// Split a Conventional Commits first line into type, scope, `!` and subject. `None` when
/// it isn't one, so a plain subject such as "Note: ..." isn't taken for a type.
fn split_header(line: &str) -> Option<(&str, Option<&str>, bool, &str)> {
    let (head, subject) = line.split_once(": ")?;
    let (head, bang) = match head.strip_suffix('!') {
        Some(h) => (h, true),
        None => (head, false),
    };
    let (ty, scope) = match head.split_once('(') {
        Some((ty, rest)) => (ty, Some(rest.strip_suffix(')')?)),
        None => (head, None),
    };
    CommitType::ALL
        .iter()
        .any(|t| t.as_str() == ty)
        .then_some((ty, scope, bang, subject))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{FileChange, FileStatus, Source};
    use std::path::PathBuf;

    const COLOR: Paint = Paint {
        color: true,
        marks: true,
    };
    const NO_COLOR: Paint = Paint {
        color: false,
        marks: true,
    };

    #[test]
    fn plain_text_is_unchanged_and_no_color_keeps_only_marks() {
        let text = "feat(cart)!: x\n\n## Why\nBREAKING CHANGE: y\n";
        assert_eq!(Paint::PLAIN.message(text), text);
        assert_eq!(Paint::PLAIN.check(), "");
        assert_eq!(Paint::PLAIN.error_prefix(), "smith:");
        assert_eq!(NO_COLOR.message(text), text);
        assert_eq!(NO_COLOR.check(), "✔ ");
    }

    #[test]
    fn colors_never_change_the_words() {
        for text in [
            "feat(cart)!: keep it\n\nBody\n\nBREAKING CHANGE: y\n",
            "Add a thing\n\n## Changes\n- one\n\n```sh\n# comment\n```\n",
            "fix: no newline at the end",
            "",
        ] {
            assert_eq!(console::strip_ansi_codes(&COLOR.message(text)), text);
        }
    }

    #[test]
    fn paints_the_header() {
        assert_eq!(
            COLOR.message("feat(cart): persist\n"),
            "\u{1b}[33m\u{1b}[1mfeat\u{1b}[0m(\u{1b}[35m\u{1b}[1mcart\u{1b}[0m): \u{1b}[1mpersist\u{1b}[0m\n"
        );
        // A line inside a code block isn't a heading.
        let fenced = COLOR.message("t\n```\n# comment\n```\n## Real\n");
        assert!(fenced.contains("\n# comment\n"));
        assert!(!fenced.contains("\n## Real"));
    }

    #[test]
    fn splits_only_conventional_headers() {
        assert_eq!(
            split_header("fix(api)!: a: b"),
            Some(("fix", Some("api"), true, "a: b"))
        );
        assert_eq!(split_header("docs: x"), Some(("docs", None, false, "x")));
        assert_eq!(split_header("Note: x"), None);
        assert_eq!(split_header("fix(api: x"), None);
        assert_eq!(split_header("Add x"), None);
    }

    #[test]
    fn headings_need_a_space() {
        assert!(is_heading("## Changes"));
        assert!(!is_heading("#123 is fixed"));
        assert!(!is_heading("text"));
    }

    #[test]
    fn status_lines_match_their_plain_versions() {
        let mut repo = Repo {
            root: PathBuf::from("/code/shop"),
            git_dir: PathBuf::from("/code/shop/.git"),
            branch: Some("feat/cart".into()),
            has_commits: true,
        };
        let check = |r: &Repo| {
            assert_eq!(Paint::PLAIN.repo(r), r.describe());
            assert_eq!(console::strip_ansi_codes(&COLOR.repo(r)), r.describe());
        };
        check(&repo);
        repo.has_commits = false;
        check(&repo);
        repo.branch = None;
        check(&repo);

        let changes = Changes {
            source: Source::Staged,
            files: vec![FileChange {
                path: PathBuf::from("a.rs"),
                old_path: None,
                status: FileStatus::Modified,
                additions: Some(84),
                deletions: Some(12),
                untracked: false,
                omitted: None,
                cut: false,
            }],
            diff: String::new(),
            truncated: false,
            needs_staging: false,
        };
        assert_eq!(Paint::PLAIN.summary(&changes), changes.summary());
        assert_eq!(
            console::strip_ansi_codes(&COLOR.summary(&changes)),
            changes.summary()
        );
    }
}
