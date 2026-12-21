//! The prompt sent to the provider. It has fixed sections: instructions and style rules,
//! repo context, the file summary, the diff, then any revision history.

use std::fmt::Write as _;

use crate::convention::{Convention, Header};
use crate::git::{Changes, Repo, Source};
use crate::message::MAX_SUBJECT;

/// Short system prompt for providers that accept one.
pub const SYSTEM: &str = "You write git commit messages. You read the change description and diff you are given and reply only with a JSON object that matches the provided schema. You never ask questions and never use tools.";

/// Everything the prompt is built from.
#[derive(Debug, Clone)]
pub struct PromptInput<'a> {
    pub repo: &'a Repo,
    pub changes: &'a Changes,
    pub recent_subjects: &'a [String],
    pub convention: &'a Convention,
    pub hint: Option<&'a str>,
    /// Language for the subject and body (`en` by default).
    pub language: &'a str,
    /// House rules from the `instructions` setting.
    pub instructions: Option<&'a str>,
    /// Earlier drafts and the user's feedback on them, oldest first (used by the review loop).
    pub revisions: &'a [Revision],
}

#[derive(Debug, Clone)]
pub struct Revision {
    pub draft: String,
    pub feedback: String,
}

pub fn build(input: &PromptInput<'_>) -> String {
    let mut p = String::new();

    p.push_str("# Task\n\n");
    p.push_str(
        "Write a git commit message for the changes below. Reply with a JSON object with the fields \
         `type`, `scope`, `subject`, `body`",
    );
    p.push_str(if input.convention.issue.is_some() {
        ", `breaking_change` and `issue`.\n\n"
    } else {
        " and `breaking_change`.\n\n"
    });
    p.push_str("# Rules\n\n");
    let _ = writeln!(
        p,
        "- `subject`: one line, {}, at most {MAX_SUBJECT} characters, no trailing period. Do not repeat the type or scope in it.",
        input.convention.tense_rule()
    );
    p.push_str(if input.convention.capital {
        "- `subject` starts with a capital letter.\n"
    } else {
        "- `subject` starts with a lowercase letter, unless its first word is a name that is always written with a capital.\n"
    });
    p.push_str(
        "- `type`: the Conventional Commits type that fits the change best: feat (new behaviour), fix (bug fix), docs, style (formatting only), refactor, perf, test, build (build system or dependencies), ci, chore, revert.\n",
    );
    let _ = writeln!(p, "- `scope`: {}", input.convention.scope_rule());
    p.push_str(
        "- `body`: null when the subject says it all. Otherwise explain what changed and why, in plain prose or a short `- ` list, wrapped at 72 columns. Don't restate the diff line by line, and don't mention file names unless they help.\n\
         - `breaking_change`: null unless the change breaks existing users (removed or renamed public API, changed defaults, changed config or CLI flags); then one sentence that says what breaks and what to do instead.\n\
         - Describe only what the diff shows. Don't invent motivation, tickets or issue numbers.\n",
    );
    if input.convention.no_bodies {
        p.push_str(
            "- Commits in this repository almost never have a body, so leave `body` null unless the subject alone would mislead.\n",
        );
    }
    if let Some(rule) = input.convention.issue_rule() {
        let _ = writeln!(p, "- `issue`: {rule}");
    }
    if !is_english(input.language) {
        let _ = writeln!(
            p,
            "- Write `subject`, `body` and `breaking_change` in this language: {}. Keep `type` and `scope` as they are (English, lowercase).",
            input.language.trim()
        );
    }
    if !input.recent_subjects.is_empty() {
        p.push_str(
            "- Match the tone, length and wording of the recent commit subjects below where they don't conflict with these rules.\n",
        );
        if input.convention.header == Header::Plain {
            p.push_str(
                "- If most of those subjects share a pattern, such as an emoji or a `[tag]` in front, follow it in `subject`.\n",
            );
        }
    }

    if let Some(rules) = input.instructions.map(str::trim).filter(|r| !r.is_empty()) {
        p.push_str("\n# House rules\n\nThe repository's own rules. Follow them where they don't conflict with the schema.\n\n");
        p.push_str(rules);
        p.push('\n');
    }

    p.push_str("\n# Repository\n\n");
    match &input.repo.branch {
        Some(b) => {
            let _ = writeln!(p, "Branch: {b}");
        }
        None => p.push_str("Branch: detached HEAD\n"),
    }
    if !input.repo.has_commits {
        p.push_str("This will be the first commit in the repository.\n");
    }
    if !input.recent_subjects.is_empty() {
        p.push_str("Recent commit subjects, newest first:\n");
        for s in input.recent_subjects {
            let _ = writeln!(p, "- {s}");
        }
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
            Source::Staged => "only the staged changes will be committed",
            Source::All => "all of these will be committed",
            Source::Branch => "already committed on the branch",
        }
    );
    p.push_str(&input.changes.overview());
    p.push_str(
        "\nFiles marked \"diff not shown\" or \"(binary)\" changed too; only their names are known.\n",
    );

    p.push_str("\n# Diff\n\n");
    if input.changes.truncated {
        p.push_str(
            "The diff was cut to fit a size limit; some hunks are missing. Base the message on the file list as well as the diff.\n\n",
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
            "Earlier drafts and the author's feedback on each, oldest first. Write a new message that follows all of the feedback.\n",
        );
        for (i, r) in input.revisions.iter().enumerate() {
            let _ = write!(
                p,
                "\n## Draft {}\n\n```\n{}\n```\n\nFeedback: {}\n",
                i + 1,
                r.draft.trim_end(),
                r.feedback.trim()
            );
        }
    }
    p
}

pub fn is_english(language: &str) -> bool {
    let l = language.trim().to_ascii_lowercase();
    l.is_empty() || l == "en" || l.starts_with("en-") || l.starts_with("en_") || l == "english"
}

/// Text added to the prompt when the first answer couldn't be used.
pub fn retry_note(previous: &str, problem: &str) -> String {
    format!(
        "\n# Your previous answer was rejected\n\nYou replied:\n\n```\n{}\n```\n\nProblem: {problem}. Reply again with a corrected JSON object.\n",
        previous.trim()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Style;
    use crate::convention::PastCommit;
    use crate::git::{FileChange, FileStatus};
    use std::path::PathBuf;

    fn repo(has_commits: bool) -> Repo {
        Repo {
            root: PathBuf::from("/r"),
            git_dir: PathBuf::from("/r/.git"),
            branch: Some("feat/cart".into()),
            has_commits,
        }
    }

    fn changes(truncated: bool) -> Changes {
        Changes {
            source: Source::Staged,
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
            needs_staging: false,
        }
    }

    #[test]
    fn includes_context_diff_and_hint() {
        let r = repo(true);
        let c = changes(false);
        let subjects = vec!["feat(cart): add totals".to_string()];
        let p = build(&PromptInput {
            repo: &r,
            changes: &c,
            recent_subjects: &subjects,
            convention: &Convention::preset(Style::Conventional),
            hint: Some("closes the refresh bug"),
            language: "en",
            instructions: Some("Mention the ticket in the body."),
            revisions: &[],
        });
        assert!(p.contains("Branch: feat/cart"));
        assert!(p.contains("- feat(cart): add totals"));
        assert!(p.contains("M src/cart.rs +3 -1"));
        assert!(p.contains("+fn save() {}"));
        assert!(p.contains("closes the refresh bug"));
        assert!(p.contains("# House rules"));
        assert!(p.contains("Mention the ticket"));
        assert!(!p.contains("this language"));
        assert!(p.contains("only the staged changes"));
        assert!(!p.contains("first commit"));
        assert!(!p.contains("was cut"));
        assert!(!p.contains("# Revisions"));
    }

    #[test]
    fn first_commit_truncation_and_revisions() {
        let r = repo(false);
        let c = changes(true);
        let revisions = vec![Revision {
            draft: "feat: x\n".into(),
            feedback: "mention the expiry".into(),
        }];
        let p = build(&PromptInput {
            repo: &r,
            changes: &c,
            recent_subjects: &[],
            convention: &Convention::preset(Style::Plain),
            hint: None,
            language: "de",
            instructions: None,
            revisions: &revisions,
        });
        assert!(p.contains("first commit"));
        assert!(p.contains("was cut"));
        assert!(p.contains("capital letter"));
        assert!(p.contains("## Draft 1"));
        assert!(p.contains("this language: de"));
        assert!(!p.contains("# House rules"));
        assert!(p.contains("Feedback: mention the expiry"));
    }

    #[test]
    fn describes_the_learned_conventions() {
        let r = repo(true);
        let c = changes(false);
        let history: Vec<PastCommit> = ["Added x", "Fixed y", "Removed z", "Updated a", "Moved b"]
            .iter()
            .map(|s| PastCommit {
                subject: format!("[ABC-1] {s}"),
                ..PastCommit::default()
            })
            .collect();
        let p = build(&PromptInput {
            repo: &r,
            changes: &c,
            recent_subjects: &["[ABC-1] Added x".to_string()],
            convention: &Convention::learn(&history, Style::Auto),
            hint: None,
            language: "en",
            instructions: None,
            revisions: &[],
        });
        assert!(p.contains("`breaking_change` and `issue`."), "{p}");
        assert!(p.contains("past tense"), "{p}");
        assert!(p.contains("capital letter"), "{p}");
        assert!(p.contains("almost never have a body"), "{p}");
        assert!(p.contains("as `[ABC-123]`"), "{p}");
    }

    #[test]
    fn system_prompt_is_one_line() {
        // It is passed as a command-line argument, which must not contain newlines on Windows.
        assert!(!SYSTEM.contains('\n'));
    }
}
