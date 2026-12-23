//! `smith explain`: a short plain-language explanation of the uncommitted changes.
//! The reply's schema, its checks, and the prompt. Nothing is committed.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::git::{Changes, Repo, Source};
use crate::message::{WRAP_WIDTH, wrap};
use crate::prompt::is_english;

/// Most points we accept. The explanation is meant to be read at a glance.
pub const MAX_POINTS: usize = 6;
/// Longest summary we accept, in characters.
pub const MAX_SUMMARY: usize = 500;

pub const SYSTEM: &str = "You explain uncommitted code changes to the developer who made them. You read the change description and diff you are given and reply only with a JSON object that matches the provided schema. You never ask questions and never use tools.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Explanation {
    /// One to three sentences on what the changes do as a whole.
    pub summary: String,
    /// The main changes, one line each; may be empty.
    pub points: Vec<String>,
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["summary", "points"],
        "properties": {
            "summary": { "type": "string", "maxLength": MAX_SUMMARY },
            "points": { "type": "array", "items": { "type": "string" } }
        }
    })
}

/// Turn the model's JSON into a valid explanation. The error text is sent back to the
/// model for a second try.
pub fn from_json(value: &Value) -> Result<Explanation, String> {
    let e: Explanation = serde_json::from_value(value.clone())
        .map_err(|e| format!("the JSON doesn't match the schema: {e}"))?;
    e.normalize()
}

impl Explanation {
    pub fn normalize(self) -> Result<Explanation, String> {
        // Line breaks are folded into spaces: the summary prints as one paragraph.
        let summary = self
            .summary
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if summary.is_empty() {
            return Err("the summary is empty".into());
        }
        let len = summary.chars().count();
        if len > MAX_SUMMARY {
            return Err(format!(
                "the summary is {len} characters long; it must be at most {MAX_SUMMARY}"
            ));
        }
        let mut points = Vec::new();
        for p in &self.points {
            let p = p.trim();
            // The list marker is added when rendering.
            let p = p
                .strip_prefix("- ")
                .or_else(|| p.strip_prefix("* "))
                .unwrap_or(p)
                .trim();
            if p.is_empty() {
                continue;
            }
            if p.contains('\n') {
                return Err("each point must be a single line".into());
            }
            points.push(p.to_string());
        }
        if points.len() > MAX_POINTS {
            return Err(format!(
                "there are {} points; give at most {MAX_POINTS}",
                points.len()
            ));
        }
        Ok(Explanation { summary, points })
    }

    /// The summary, a blank line, then the points as a `- ` list, wrapped at 72 columns
    /// like a commit body.
    pub fn render(&self) -> String {
        let mut s = format!("{}\n", wrap(&self.summary, WRAP_WIDTH));
        if !self.points.is_empty() {
            s.push('\n');
            for p in &self.points {
                let _ = writeln!(s, "{}", wrap(&format!("- {p}"), WRAP_WIDTH));
            }
        }
        s
    }
}

/// Everything the prompt is built from.
#[derive(Debug, Clone)]
pub struct PromptInput<'a> {
    pub repo: &'a Repo,
    pub changes: &'a Changes,
    pub hint: Option<&'a str>,
    pub language: &'a str,
}

pub fn build_prompt(input: &PromptInput<'_>) -> String {
    let mut p = String::new();
    p.push_str("# Task\n\n");
    p.push_str(
        "Explain what the uncommitted changes below are about, concisely and clearly, for the \
         developer who made them. Reply with a JSON object with the fields `summary` and \
         `points`.\n\n",
    );
    p.push_str("# Rules\n\n");
    let _ = writeln!(
        p,
        "- `summary`: one to three plain sentences, at most {MAX_SUMMARY} characters, on what the changes do as a whole and, where the diff shows it, why. Lead with the most important change."
    );
    let _ = writeln!(
        p,
        "- `points`: at most {MAX_POINTS} short single-line items, one per notable change, most important first. Use an empty list when the summary says it all. Don't start them with `-`."
    );
    p.push_str(
        "- Mention anything a reviewer should notice: a behaviour change, a removed or renamed public API, a new setting or dependency, or work that looks unfinished (for example a TODO or debug output).\n\
         - Explain; don't write a commit message, and don't restate the diff line by line. Use `code` formatting for names of files, functions, flags and settings.\n\
         - Describe only what the diff shows. Don't invent motivation, tickets or test results.\n",
    );
    if !is_english(input.language) {
        let _ = writeln!(
            p,
            "- Write `summary` and `points` in this language: {}.",
            input.language.trim()
        );
    }

    p.push_str("\n# Repository\n\n");
    match &input.repo.branch {
        Some(b) => {
            let _ = writeln!(p, "Branch: {b}");
        }
        None => p.push_str("Branch: detached HEAD\n"),
    }
    if let Some(hint) = input.hint.map(str::trim).filter(|h| !h.is_empty()) {
        p.push_str("\n# Note from the author\n\n");
        p.push_str(hint);
        p.push('\n');
    }

    p.push_str("\n# Changed files\n\n");
    let _ = writeln!(
        p,
        "{} ({}):",
        input.changes.summary(),
        match input.changes.source {
            Source::Staged => "only the staged changes",
            Source::All => "all uncommitted changes, staged or not, and new files",
            Source::Branch => "committed on the branch",
        }
    );
    p.push_str(&input.changes.overview());
    p.push_str(
        "\nFiles marked \"diff not shown\" or \"(binary)\" changed too; only their names are known.\n",
    );

    p.push_str("\n# Diff\n\n");
    if input.changes.truncated {
        p.push_str(
            "The diff was cut to fit a size limit; some hunks are missing. Base the explanation on the file list as well as the diff.\n\n",
        );
    }
    p.push_str("```diff\n");
    p.push_str(&input.changes.diff);
    if !input.changes.diff.ends_with('\n') {
        p.push('\n');
    }
    p.push_str("```\n");
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{FileChange, FileStatus};
    use std::path::PathBuf;

    fn explain(v: Value) -> Result<Explanation, String> {
        from_json(&v)
    }

    #[test]
    fn schema_requires_every_property() {
        let s = schema();
        assert_eq!(s["required"], json!(["summary", "points"]));
        assert_eq!(s["properties"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn validates_and_renders() {
        let e = explain(json!({
            "summary": "  Saves the cart\r\n in `localStorage`. ",
            "points": ["- Add `save()`", "", "  * Restore on load "]
        }))
        .unwrap();
        assert_eq!(e.summary, "Saves the cart in `localStorage`.");
        assert_eq!(e.points, ["Add `save()`", "Restore on load"]);
        assert_eq!(
            e.render(),
            "Saves the cart in `localStorage`.\n\n- Add `save()`\n- Restore on load\n"
        );
        let e = explain(json!({"summary": "Fixes a typo.", "points": []})).unwrap();
        assert_eq!(e.render(), "Fixes a typo.\n");
        let long = "word ".repeat(30);
        let e = explain(json!({"summary": long, "points": [long]})).unwrap();
        let text = e.render();
        assert!(
            text.lines().all(|l| l.chars().count() <= WRAP_WIDTH),
            "{text}"
        );
        assert!(text.contains("\n\n- word"), "{text}");
        assert!(
            text.contains("\n  word"),
            "points keep a hanging indent: {text}"
        );
    }

    #[test]
    fn rejects_what_cannot_be_used() {
        assert!(
            explain(json!({"summary": " ", "points": []}))
                .unwrap_err()
                .contains("empty")
        );
        assert!(
            explain(json!({"summary": "a".repeat(MAX_SUMMARY + 1), "points": []}))
                .unwrap_err()
                .contains("at most")
        );
        assert!(
            explain(json!({"summary": "x", "points": ["a\nb"]}))
                .unwrap_err()
                .contains("single line")
        );
        let many: Vec<String> = (0..=MAX_POINTS).map(|i| format!("p{i}")).collect();
        assert!(
            explain(json!({"summary": "x", "points": many}))
                .unwrap_err()
                .contains("at most")
        );
        assert!(
            explain(json!({"summary": "x"}))
                .unwrap_err()
                .contains("schema")
        );
    }

    fn repo() -> Repo {
        Repo {
            root: PathBuf::from("/r"),
            git_dir: PathBuf::from("/r/.git"),
            branch: Some("feat/cart".into()),
            has_commits: true,
        }
    }

    fn changes(truncated: bool) -> Changes {
        Changes {
            source: Source::All,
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
            truncated,
            needs_staging: true,
        }
    }

    #[test]
    fn prompt_has_context_diff_and_rules() {
        let (r, c) = (repo(), changes(false));
        let p = build_prompt(&PromptInput {
            repo: &r,
            changes: &c,
            hint: Some("cart work"),
            language: "en",
        });
        assert!(p.contains("Explain what the uncommitted changes"));
        assert!(p.contains("Branch: feat/cart"));
        assert!(p.contains("M src/cart.rs +3 -1"));
        assert!(p.contains("all uncommitted changes"));
        assert!(p.contains("+fn save() {}"));
        assert!(p.contains("cart work"));
        assert!(p.contains("don't write a commit message"));
        assert!(!p.contains("this language"));
        assert!(!p.contains("was cut"));
    }

    #[test]
    fn prompt_with_language_and_truncation() {
        let (r, c) = (repo(), changes(true));
        let p = build_prompt(&PromptInput {
            repo: &r,
            changes: &c,
            hint: None,
            language: "de",
        });
        assert!(p.contains("this language: de"));
        assert!(p.contains("was cut"));
        assert!(!p.contains("# Note from the author"));
    }

    #[test]
    fn system_prompt_is_one_line() {
        assert!(!SYSTEM.contains('\n'));
    }
}
