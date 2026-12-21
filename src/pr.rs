//! `smith pr`: a pull request title and description written from the branch's commits.
//! The reply's schema, its checks, the prompt, and handing the result to `gh pr create`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::convention::{Convention, Header};
use crate::error::Error;
use crate::git::branch::CommitInfo;
use crate::git::{Changes, Repo};
use crate::prompt::{Revision, is_english};

/// Longest title we accept. GitHub allows more, but lists cut long titles off.
pub const MAX_TITLE: usize = 72;
/// Cap on the commit messages put in the prompt.
const MAX_COMMIT_TEXT: usize = 16 * 1024;
/// Cap on a pull request template put in the prompt.
const MAX_TEMPLATE: usize = 8 * 1024;
/// Where the description is kept while `gh` runs (and after, if it fails).
pub const BODY_FILE: &str = "COMMITSMITH_PR.md";

pub const SYSTEM: &str = "You write GitHub pull request titles and descriptions. You read the commits and diff you are given and reply only with a JSON object that matches the provided schema. You never ask questions and never use tools.";

pub const GH_INSTALL: &str = "https://cli.github.com";

/// Where GitHub looks for a pull request template, in the order we try them.
const TEMPLATE_PATHS: &[&str] = &[
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "pull_request_template.md",
    "PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.md",
    "docs/PULL_REQUEST_TEMPLATE.md",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDescription {
    pub title: String,
    /// GitHub Markdown; may be empty.
    pub body: String,
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "body"],
        "properties": {
            "title": { "type": "string", "maxLength": MAX_TITLE },
            "body": { "type": "string" }
        }
    })
}

/// Turn the model's JSON into a valid description. The error text is sent back to the
/// model for a second try.
pub fn from_json(value: &Value) -> Result<PrDescription, String> {
    let d: PrDescription = serde_json::from_value(value.clone())
        .map_err(|e| format!("the JSON doesn't match the schema: {e}"))?;
    d.normalize()
}

impl PrDescription {
    pub fn normalize(self) -> Result<PrDescription, String> {
        let mut title = self.title.trim().to_string();
        if title.contains('\n') {
            return Err("the title must be a single line".into());
        }
        while title.ends_with('.') && !title.ends_with("...") {
            title.pop();
        }
        let title = title.trim().to_string();
        if title.is_empty() {
            return Err("the title is empty".into());
        }
        let len = title.chars().count();
        if len > MAX_TITLE {
            return Err(format!(
                "the title is {len} characters long; it must be at most {MAX_TITLE}"
            ));
        }
        let body = self.body.replace("\r\n", "\n").trim().to_string();
        Ok(PrDescription { title, body })
    }

    /// The title, a blank line, then the body: what the user reviews and edits.
    pub fn render(&self) -> String {
        if self.body.is_empty() {
            format!("{}\n", self.title)
        } else {
            format!("{}\n\n{}\n", self.title, self.body)
        }
    }

    /// The reverse of [`render`](Self::render), for text the user edited: the first
    /// non-empty line is the title and the rest is the body.
    pub fn parse(text: &str) -> Option<PrDescription> {
        let text = text.replace("\r\n", "\n");
        let text = text.trim_start();
        let (title, body) = text.split_once('\n').unwrap_or((text, ""));
        let title = title.trim();
        if title.is_empty() {
            return None;
        }
        Some(PrDescription {
            title: title.to_string(),
            body: body.trim().to_string(),
        })
    }
}

/// The repository's pull request template, if it has one.
pub fn find_template(root: &Path) -> Option<(PathBuf, String)> {
    TEMPLATE_PATHS.iter().find_map(|rel| {
        let path = root.join(rel);
        let text = std::fs::read_to_string(&path).ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| (PathBuf::from(rel), cut(text, MAX_TEMPLATE).to_string()))
    })
}

/// Everything the prompt is built from.
#[derive(Debug, Clone)]
pub struct PromptInput<'a> {
    pub repo: &'a Repo,
    /// The branch the pull request goes into.
    pub base: &'a str,
    /// Oldest first.
    pub commits: &'a [CommitInfo],
    pub changes: &'a Changes,
    pub convention: &'a Convention,
    pub hint: Option<&'a str>,
    pub language: &'a str,
    pub template: Option<&'a str>,
    pub revisions: &'a [Revision],
}

pub fn build_prompt(input: &PromptInput<'_>) -> String {
    let mut p = String::new();
    p.push_str("# Task\n\n");
    p.push_str(
        "Write the title and description of a GitHub pull request for the branch below, from its \
         commits and diff. Reply with a JSON object with the fields `title` and `body`.\n\n",
    );
    p.push_str("# Rules\n\n");
    let _ = writeln!(
        p,
        "- `title`: one line, at most {MAX_TITLE} characters, no trailing period. It sums up the whole branch, not its last commit."
    );
    let c = input.convention;
    let capital = if c.capital {
        "a capital"
    } else {
        "a lowercase"
    };
    let _ = match c.header {
        Header::Conventional => writeln!(
            p,
            "- Write the title as a Conventional Commits header, `type(scope): summary` (scope optional), for example `feat(cart): keep the cart across sessions`. Pick the type that fits the branch as a whole. The summary starts with {capital} letter and uses {}.",
            c.tense_rule()
        ),
        Header::Area => writeln!(
            p,
            "- Write the title as `area: summary`, as this repository's commits do (areas in use: {}). The summary starts with {capital} letter and uses {}.",
            c.scopes.join(", "),
            c.tense_rule()
        ),
        Header::Plain => writeln!(
            p,
            "- Write the title as a short sentence that starts with {capital} letter and uses {}, for example `Keep the cart across sessions`.",
            c.tense_rule()
        ),
    };
    if input.template.is_some() {
        p.push_str(
            "- `body`: GitHub Markdown that fills in the repository's pull request template below. Keep its headings and order. Fill each section from the commits and diff; where they can't tell you the answer (for example how it was tested by hand), write `TODO`. Leave checkboxes unchecked unless the changes clearly do what they say.\n",
        );
    } else {
        p.push_str(
            "- `body`: GitHub Markdown. Start with one to three sentences on what the branch does and why. Then a `## Changes` section with a short `- ` list grouped by topic, not one item per commit. Add a `## Notes` section only for something a reviewer must know: a breaking change, a migration, a new setting or dependency, or what is left to do.\n",
        );
    }
    p.push_str(
        "- Don't hard-wrap lines in the body. Use `code` formatting for names of files, functions, flags and settings.\n\
         - Describe only what the commits and diff show. Don't invent motivation, issue numbers, test results or screenshots.\n",
    );
    if !is_english(input.language) {
        let _ = writeln!(
            p,
            "- Write the title and body in this language: {}. Keep a Conventional Commits type and scope in English.",
            input.language.trim()
        );
    }

    if let Some(template) = input.template {
        p.push_str("\n# Pull request template\n\n```markdown\n");
        p.push_str(template);
        p.push_str("\n```\n");
    }

    p.push_str("\n# Branch\n\n");
    match &input.repo.branch {
        Some(b) => {
            let _ = writeln!(p, "Branch: {b}");
        }
        None => p.push_str("Branch: detached HEAD\n"),
    }
    let _ = writeln!(p, "Goes into: {}", input.base);

    if let Some(hint) = input.hint.map(str::trim).filter(|h| !h.is_empty()) {
        p.push_str("\n# Note from the author\n\n");
        p.push_str(hint);
        p.push('\n');
    }

    let _ = write!(p, "\n# Commits ({}, oldest first)\n\n", input.commits.len());
    let mut used = 0;
    let mut bodies_cut = false;
    for c in input.commits {
        let _ = writeln!(p, "## {} {}", c.hash, c.subject);
        if !c.body.is_empty() {
            if used + c.body.len() <= MAX_COMMIT_TEXT {
                used += c.body.len();
                let _ = writeln!(p, "\n{}", c.body);
            } else {
                bodies_cut = true;
            }
        }
        p.push('\n');
    }
    if bodies_cut {
        p.push_str("(Some commit bodies were left out to fit a size limit.)\n");
    }

    p.push_str("\n# Changed files\n\n");
    let _ = writeln!(p, "{}:", input.changes.summary());
    p.push_str(&input.changes.overview());
    p.push_str(
        "\nFiles marked \"diff not shown\" or \"(binary)\" changed too; only their names are known.\n",
    );

    p.push_str("\n# Diff\n\n");
    if input.changes.truncated {
        p.push_str(
            "The diff was cut to fit a size limit; some hunks are missing. Rely on the commits and the file list as well.\n\n",
        );
    }
    p.push_str("```diff\n");
    p.push_str(&input.changes.diff);
    if !input.changes.diff.ends_with('\n') {
        p.push('\n');
    }
    p.push_str("```\n");

    if !input.revisions.is_empty() {
        p.push_str("\n# Revisions\n\n");
        p.push_str(
            "Earlier drafts and the author's feedback on each, oldest first. Write a new title and body that follow all of the feedback.\n",
        );
        for (i, r) in input.revisions.iter().enumerate() {
            let _ = write!(
                p,
                "\n## Draft {}\n\n````markdown\n{}\n````\n\nFeedback: {}\n",
                i + 1,
                r.draft.trim_end(),
                r.feedback.trim()
            );
        }
    }
    p
}

/// At most `max` bytes of `s`, cut at a character boundary.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The arguments for `gh pr create`. The body goes through a file so it can be any length
/// and contain any characters.
pub fn gh_args(title: &str, body_file: &Path, base: Option<&str>, draft: bool) -> Vec<String> {
    let mut a = vec![
        "pr".to_string(),
        "create".to_string(),
        "--title".to_string(),
        title.to_string(),
        "--body-file".to_string(),
        body_file.to_string_lossy().into_owned(),
    ];
    if let Some(base) = base {
        a.push("--base".into());
        a.push(base.into());
    }
    if draft {
        a.push("--draft".into());
    }
    a
}

/// Open the pull request with `gh pr create` and return what it printed (the new pull
/// request's address). gh may ask questions, such as where to push the branch, so the
/// terminal stays connected; only its stdout is captured.
pub fn create_with_gh(
    gh: &Path,
    repo: &Repo,
    description: &PrDescription,
    base: Option<&str>,
    draft: bool,
) -> Result<String, Error> {
    let body_file = repo.git_dir.join(BODY_FILE);
    std::fs::write(&body_file, format!("{}\n", description.body)).map_err(|e| {
        Error::CommitFailed(format!("could not write {}: {e}", body_file.display()))
    })?;
    let kept = || {
        format!(
            "the description is kept in {}; create the pull request with `gh pr create --title \"...\" --body-file {}`",
            body_file.display(),
            body_file.display()
        )
    };
    let out = Command::new(gh)
        .args(gh_args(&description.title, &body_file, base, draft))
        .current_dir(&repo.root)
        .stdin(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdout(Stdio::piped())
        .output()
        .map_err(|e| Error::CommitFailed(format!("could not run gh: {e}; {}", kept())))?;
    if !out.status.success() {
        return Err(Error::CommitFailed(format!(
            "`gh pr create` failed; {}",
            kept()
        )));
    }
    let _ = std::fs::remove_file(&body_file);
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(stdout
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Style;
    use crate::git::{FileChange, FileStatus, Source};

    fn desc(v: Value) -> Result<PrDescription, String> {
        from_json(&v)
    }

    #[test]
    fn schema_requires_every_property() {
        let s = schema();
        assert_eq!(s["required"], json!(["title", "body"]));
        assert_eq!(s["properties"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn validates_and_renders() {
        let d = desc(
            json!({"title": " feat: add pr. ", "body": "Adds it.\r\n\r\n## Changes\r\n- one\n"}),
        )
        .unwrap();
        assert_eq!(d.title, "feat: add pr");
        assert_eq!(
            d.render(),
            "feat: add pr\n\nAdds it.\n\n## Changes\n- one\n"
        );
        let d = desc(json!({"title": "x", "body": "  "})).unwrap();
        assert_eq!(d.render(), "x\n");

        assert!(
            desc(json!({"title": "", "body": ""}))
                .unwrap_err()
                .contains("empty")
        );
        assert!(
            desc(json!({"title": "a\nb", "body": ""}))
                .unwrap_err()
                .contains("single line")
        );
        assert!(
            desc(json!({"title": "a".repeat(73), "body": ""}))
                .unwrap_err()
                .contains("73")
        );
        assert!(desc(json!({"title": "x"})).unwrap_err().contains("schema"));
    }

    #[test]
    fn parse_is_the_reverse_of_render() {
        let d = PrDescription {
            title: "feat: x".into(),
            body: "Body.\n\n## Changes\n- a".into(),
        };
        assert_eq!(PrDescription::parse(&d.render()).unwrap(), d);
        assert_eq!(
            PrDescription::parse("\n  title only  \n").unwrap(),
            PrDescription {
                title: "title only".into(),
                body: String::new()
            }
        );
        assert!(PrDescription::parse("  \n").is_none());
    }

    fn repo() -> Repo {
        Repo {
            root: PathBuf::from("/r"),
            git_dir: PathBuf::from("/r/.git"),
            branch: Some("feat/cart".into()),
            has_commits: true,
        }
    }

    fn changes() -> Changes {
        Changes {
            source: Source::Branch,
            files: vec![FileChange {
                path: PathBuf::from("src/cart.rs"),
                old_path: None,
                status: FileStatus::Modified,
                additions: Some(3),
                deletions: Some(1),
                untracked: false,
                omitted: None,
                cut: false,
            }],
            diff: "diff --git a/src/cart.rs b/src/cart.rs\n+fn save() {}\n".into(),
            truncated: false,
            needs_staging: false,
        }
    }

    fn commits() -> Vec<CommitInfo> {
        vec![
            CommitInfo {
                hash: "abc1234".into(),
                subject: "feat(cart): save the cart".into(),
                body: "Store it in localStorage.".into(),
            },
            CommitInfo {
                hash: "def5678".into(),
                subject: "test(cart): cover saving".into(),
                body: String::new(),
            },
        ]
    }

    #[test]
    fn prompt_has_commits_diff_and_rules() {
        let (r, c, commits) = (repo(), changes(), commits());
        let p = build_prompt(&PromptInput {
            repo: &r,
            base: "origin/main",
            commits: &commits,
            changes: &c,
            convention: &Convention::preset(Style::Conventional),
            hint: Some("fixes the refresh bug"),
            language: "en",
            template: None,
            revisions: &[],
        });
        assert!(p.contains("Branch: feat/cart"));
        assert!(p.contains("Goes into: origin/main"));
        assert!(p.contains("# Commits (2, oldest first)"));
        assert!(p.contains("## abc1234 feat(cart): save the cart\n\nStore it in localStorage."));
        assert!(p.contains("M src/cart.rs +3 -1"));
        assert!(p.contains("+fn save() {}"));
        assert!(p.contains("fixes the refresh bug"));
        assert!(p.contains("Conventional Commits header"));
        assert!(p.contains("## Changes"));
        assert!(!p.contains("# Pull request template"));
        assert!(!p.contains("this language"));
        assert!(!p.contains("# Revisions"));
    }

    #[test]
    fn prompt_with_template_language_and_revisions() {
        let (r, c, commits) = (repo(), changes(), commits());
        let revisions = vec![Revision {
            draft: "feat: x\n\n## Summary\n".into(),
            feedback: "shorter".into(),
        }];
        let p = build_prompt(&PromptInput {
            repo: &r,
            base: "main",
            commits: &commits,
            changes: &c,
            convention: &Convention::preset(Style::Plain),
            hint: None,
            language: "de",
            template: Some("## Summary\n\n## Testing\n- [ ] tests pass"),
            revisions: &revisions,
        });
        assert!(p.contains("# Pull request template"));
        assert!(p.contains("## Testing"));
        assert!(p.contains("write `TODO`"));
        assert!(p.contains("capital letter"));
        assert!(p.contains("this language: de"));
        assert!(p.contains("## Draft 1"));
        assert!(p.contains("Feedback: shorter"));
    }

    #[test]
    fn system_prompt_is_one_line() {
        assert!(!SYSTEM.contains('\n'));
    }

    #[test]
    fn gh_arguments() {
        let a = gh_args("feat: x", Path::new("/r/.git/b.md"), Some("main"), true);
        assert_eq!(
            a,
            [
                "pr",
                "create",
                "--title",
                "feat: x",
                "--body-file",
                "/r/.git/b.md",
                "--base",
                "main",
                "--draft"
            ]
        );
        let a = gh_args("t", Path::new("b.md"), None, false);
        assert!(!a.contains(&"--base".to_string()));
        assert!(!a.contains(&"--draft".to_string()));
    }

    #[test]
    fn template_is_found_and_cut() {
        let dir = tempfile::tempdir().unwrap();
        assert!(find_template(dir.path()).is_none());
        std::fs::create_dir(dir.path().join(".github")).unwrap();
        std::fs::write(
            dir.path().join(".github/pull_request_template.md"),
            "## What\n\n## Why\n",
        )
        .unwrap();
        let (path, text) = find_template(dir.path()).unwrap();
        assert_eq!(path, PathBuf::from(".github/pull_request_template.md"));
        assert_eq!(text, "## What\n\n## Why");
        assert_eq!(cut("héllo", 2), "h");
    }
}
