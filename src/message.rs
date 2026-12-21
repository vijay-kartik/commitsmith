//! The commit message the model returns: its JSON schema, validation (with small
//! automatic fixes), and rendering in the repository's conventions.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::convention::{Convention, Header, IssueStyle, Place, contains_word};

/// Longest subject line we accept.
pub const MAX_SUBJECT: usize = 72;
/// Body lines are wrapped to this width.
pub const WRAP_WIDTH: usize = 72;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommitType {
    Feat,
    Fix,
    Docs,
    Style,
    Refactor,
    Perf,
    Test,
    Build,
    Ci,
    Chore,
    Revert,
}

impl CommitType {
    pub const ALL: [CommitType; 11] = [
        CommitType::Feat,
        CommitType::Fix,
        CommitType::Docs,
        CommitType::Style,
        CommitType::Refactor,
        CommitType::Perf,
        CommitType::Test,
        CommitType::Build,
        CommitType::Ci,
        CommitType::Chore,
        CommitType::Revert,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CommitType::Feat => "feat",
            CommitType::Fix => "fix",
            CommitType::Docs => "docs",
            CommitType::Style => "style",
            CommitType::Refactor => "refactor",
            CommitType::Perf => "perf",
            CommitType::Test => "test",
            CommitType::Build => "build",
            CommitType::Ci => "ci",
            CommitType::Chore => "chore",
            CommitType::Revert => "revert",
        }
    }
}

impl fmt::Display for CommitType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitMessage {
    pub r#type: CommitType,
    pub scope: Option<String>,
    pub subject: String,
    pub body: Option<String>,
    pub breaking_change: Option<String>,
    /// The issue the change belongs to, in repositories whose commits reference issues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

/// The JSON schema sent to the provider. Every property is required and nullable,
/// because Codex's structured output mode needs every property listed in `required`.
/// `issue` is asked for only `with_issue`.
pub fn schema(with_issue: bool) -> Value {
    let types: Vec<&str> = CommitType::ALL.iter().map(|t| t.as_str()).collect();
    let mut schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["type", "scope", "subject", "body", "breaking_change"],
        "properties": {
            "type": { "type": "string", "enum": types },
            "scope": { "type": ["string", "null"] },
            "subject": { "type": "string", "maxLength": MAX_SUBJECT },
            "body": { "type": ["string", "null"] },
            "breaking_change": { "type": ["string", "null"] }
        }
    });
    if with_issue {
        schema["properties"]["issue"] = json!({ "type": ["string", "null"] });
        if let Some(required) = schema["required"].as_array_mut() {
            required.push(json!("issue"));
        }
    }
    schema
}

/// Turn the model's JSON into a valid message, fixing small problems on the way.
/// The error text is written to be sent back to the model for a second try.
pub fn from_json(value: &Value) -> Result<CommitMessage, String> {
    let msg: CommitMessage = serde_json::from_value(value.clone())
        .map_err(|e| format!("the JSON doesn't match the schema: {e}"))?;
    msg.normalize()
}

impl CommitMessage {
    /// Validate, applying the automatic fixes from the design doc.
    pub fn normalize(self) -> Result<CommitMessage, String> {
        let scope = non_empty(self.scope).map(|s| {
            s.trim_matches(|c: char| c == '(' || c == ')' || c.is_whitespace())
                .to_string()
        });
        let scope = non_empty(scope);

        let mut subject = self.subject.trim().to_string();
        if subject.contains('\n') {
            return Err("the subject must be a single line".into());
        }
        // The model sometimes repeats the header prefix ("feat(cli): ...") inside the subject.
        subject = strip_header_prefix(&subject, self.r#type).to_string();
        while subject.ends_with('.') && !subject.ends_with("...") {
            subject.pop();
        }
        let subject = subject.trim().to_string();
        if subject.is_empty() {
            return Err("the subject is empty".into());
        }
        let len = subject.chars().count();
        if len > MAX_SUBJECT {
            return Err(format!(
                "the subject is {len} characters long; it must be at most {MAX_SUBJECT}"
            ));
        }

        let body = non_empty(self.body).map(|b| wrap(&b, WRAP_WIDTH));
        let breaking_change = non_empty(self.breaking_change);

        Ok(CommitMessage {
            r#type: self.r#type,
            scope,
            subject,
            body,
            breaking_change,
            issue: non_empty(self.issue),
        })
    }

    /// Keep the issue only if the repository references issues and one of `sources` (the
    /// branch name and what the user wrote) mentions it.
    pub fn check_issue(&mut self, style: Option<&IssueStyle>, sources: &[&str]) {
        self.issue = match (style, self.issue.take()) {
            (Some(style), Some(issue)) => style.accept(&issue, sources),
            _ => None,
        };
    }

    /// The full message text in the repository's conventions, ready for `git commit -F`.
    pub fn render(&self, convention: &Convention) -> String {
        let header = convention.header;
        // The reference as it goes at `place`, or nothing if it goes elsewhere or the model
        // already wrote it there.
        let issue_at = |place: Place, already_in: &str| -> String {
            match (&convention.issue, &self.issue) {
                (Some(style), Some(issue))
                    if style.place == place && !contains_word(already_in, issue) =>
                {
                    style.format(issue)
                }
                _ => String::new(),
            }
        };

        let mut out = issue_at(Place::Start, &self.subject);
        let issue_scope = issue_at(Place::Scope, "");
        let scope = if issue_scope.is_empty() {
            self.scope.as_deref()
        } else {
            Some(issue_scope.as_str())
        };
        let mut subject = self.subject.as_str();
        match (header, scope) {
            (Header::Conventional, scope) => {
                let ty = self.r#type.as_str();
                if convention.capital_type {
                    out.push_str(&capitalize(ty));
                } else {
                    out.push_str(ty);
                }
                if let Some(s) = scope {
                    out.push_str(&format!("({s})"));
                }
                if self.breaking_change.is_some() {
                    out.push('!');
                }
                out.push_str(": ");
            }
            (Header::Area, Some(area)) => {
                // The model sometimes repeats the area inside the subject.
                if let Some(rest) = subject
                    .strip_prefix(area)
                    .and_then(|r| r.strip_prefix(':'))
                    .map(str::trim_start)
                    .filter(|r| !r.is_empty())
                {
                    subject = rest;
                }
                out.push_str(&format!("{area}: "));
            }
            (Header::Area | Header::Plain, _) => {}
        }
        out.push_str(&issue_at(Place::AfterHeader, subject));
        if convention.capital {
            out.push_str(&capitalize(subject));
        } else {
            out.push_str(subject);
        }
        out.push_str(&issue_at(Place::End, subject));

        if let Some(body) = &self.body {
            out.push_str("\n\n");
            out.push_str(body);
        }
        let breaking = self
            .breaking_change
            .as_ref()
            .filter(|_| header == Header::Conventional);
        if let Some(breaking) = breaking {
            out.push_str("\n\n");
            out.push_str(&wrap(&format!("BREAKING CHANGE: {breaking}"), WRAP_WIDTH));
        }
        let footer = issue_at(Place::Footer, self.body.as_deref().unwrap_or_default());
        if !footer.is_empty() {
            // Footers belong together in the last paragraph.
            out.push_str(if breaking.is_some() { "\n" } else { "\n\n" });
            out.push_str(&footer);
        }
        out.push('\n');
        out
    }
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().replace("\r\n", "\n"))
        .filter(|s| !s.is_empty())
}

fn strip_header_prefix(subject: &str, ty: CommitType) -> &str {
    let Some(rest) = subject.strip_prefix(ty.as_str()) else {
        return subject;
    };
    let rest = match rest.strip_prefix('(') {
        Some(r) => match r.find(')') {
            Some(i) => &r[i + 1..],
            None => return subject,
        },
        None => rest,
    };
    let rest = rest.strip_prefix('!').unwrap_or(rest);
    match rest.strip_prefix(':') {
        Some(r) => r.trim_start(),
        None => subject,
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Wrap each line longer than `width` at word boundaries. Short lines, blank lines and
/// line breaks the model chose are kept; list items keep a hanging indent.
pub fn wrap(text: &str, width: usize) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.chars().count() <= width {
            out.push(line.to_string());
            continue;
        }
        let indent_len = line.len() - line.trim_start().len();
        let trimmed = line.trim_start();
        let marker_len = list_marker_len(trimmed);
        let hanging = " ".repeat(indent_len + marker_len);
        let mut current = line[..indent_len].to_string();
        let mut current_len = indent_len;
        let mut first_word = true;
        for word in trimmed.split_whitespace() {
            let wlen = word.chars().count();
            if !first_word && current_len + 1 + wlen > width {
                out.push(std::mem::take(&mut current));
                current = hanging.clone();
                current_len = hanging.len();
                first_word = true;
            }
            if !first_word {
                current.push(' ');
                current_len += 1;
            }
            current.push_str(word);
            current_len += wlen;
            first_word = false;
        }
        out.push(current);
    }
    out.join("\n")
}

/// Length of a leading "- ", "* " or "1. " list marker, including the space.
fn list_marker_len(s: &str) -> usize {
    if s.starts_with("- ") || s.starts_with("* ") {
        return 2;
    }
    let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && s[digits..].starts_with(". ") {
        return digits + 2;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Style;

    fn msg(v: Value) -> Result<CommitMessage, String> {
        from_json(&v)
    }

    #[test]
    fn schema_lists_every_property_as_required() {
        for (s, count) in [(schema(false), 5), (schema(true), 6)] {
            let props = s["properties"].as_object().unwrap();
            let required: Vec<&str> = s["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(props.len(), count);
            assert_eq!(props.len(), required.len());
            for key in props.keys() {
                assert!(required.contains(&key.as_str()), "{key} not required");
            }
        }
        let s = schema(false);
        assert_eq!(
            s["properties"]["type"]["enum"].as_array().unwrap().len(),
            11
        );
    }

    #[test]
    fn parses_and_renders_conventional() {
        let m = msg(json!({
            "type": "feat", "scope": "cart", "subject": "persist cart contents across sessions",
            "body": "Store the cart in localStorage.", "breaking_change": null
        }))
        .unwrap();
        assert_eq!(
            m.render(&Convention::preset(Style::Conventional)),
            "feat(cart): persist cart contents across sessions\n\nStore the cart in localStorage.\n"
        );
        assert_eq!(
            m.render(&Convention::preset(Style::Plain)),
            "Persist cart contents across sessions\n\nStore the cart in localStorage.\n"
        );
    }

    #[test]
    fn breaking_change_adds_bang_and_footer() {
        let m = msg(json!({
            "type": "refactor", "scope": null, "subject": "rename the config file",
            "body": null, "breaking_change": "the config now lives in smith.toml"
        }))
        .unwrap();
        assert_eq!(
            m.render(&Convention::preset(Style::Conventional)),
            "refactor!: rename the config file\n\nBREAKING CHANGE: the config now lives in smith.toml\n"
        );
        assert_eq!(
            m.render(&Convention::preset(Style::Plain)),
            "Rename the config file\n"
        );
    }

    #[test]
    fn fixes_small_problems() {
        let m = msg(json!({
            "type": "fix", "scope": " (git) ", "subject": "fix(git): handle detached HEAD.",
            "body": "  \n", "breaking_change": ""
        }))
        .unwrap();
        assert_eq!(m.scope.as_deref(), Some("git"));
        assert_eq!(m.subject, "handle detached HEAD");
        assert_eq!(m.body, None);
        assert_eq!(m.breaking_change, None);
    }

    fn with_issue(place: Place, template: &str, header: Header, issue: &str) -> String {
        let convention = Convention {
            header,
            issue: Some(IssueStyle {
                place,
                template: template.into(),
                number: false,
            }),
            ..Convention::preset(Style::Conventional)
        };
        let mut m = msg(json!({
            "type": "fix", "scope": "api", "subject": "handle timeouts",
            "body": "Retry once.", "breaking_change": null, "issue": issue
        }))
        .unwrap();
        m.check_issue(convention.issue.as_ref(), &["fix/abc-12-timeouts"]);
        m.render(&convention)
    }

    #[test]
    fn puts_the_issue_where_the_repository_does() {
        use Header::*;
        let subject = |place, template, header| {
            let text = with_issue(place, template, header, "ABC-12");
            text.lines().next().unwrap().to_string()
        };
        assert_eq!(
            subject(Place::Start, "[{}] ", Conventional),
            "[ABC-12] fix(api): handle timeouts"
        );
        assert_eq!(
            subject(Place::Scope, "{}", Conventional),
            "fix(ABC-12): handle timeouts"
        );
        assert_eq!(
            subject(Place::AfterHeader, "{} ", Conventional),
            "fix(api): ABC-12 handle timeouts"
        );
        assert_eq!(
            subject(Place::End, " ({})", Area),
            "api: handle timeouts (ABC-12)"
        );
        assert_eq!(
            subject(Place::Start, "{}: ", Plain),
            "ABC-12: handle timeouts"
        );
        assert_eq!(
            with_issue(Place::Footer, "Refs: {}", Plain, "ABC-12"),
            "handle timeouts\n\nRetry once.\n\nRefs: ABC-12\n"
        );
        // An issue that nobody mentioned is dropped.
        assert_eq!(
            with_issue(Place::Footer, "Refs: {}", Plain, "ABC-99"),
            "handle timeouts\n\nRetry once.\n"
        );
    }

    #[test]
    fn issue_footer_joins_the_breaking_change_footer_and_is_not_repeated() {
        let convention = Convention {
            issue: Some(IssueStyle {
                place: Place::Footer,
                template: "Fixes {}".into(),
                number: true,
            }),
            ..Convention::preset(Style::Conventional)
        };
        let mut m = msg(json!({
            "type": "feat", "scope": null, "subject": "drop v1", "body": null,
            "breaking_change": "v1 is gone", "issue": "#4"
        }))
        .unwrap();
        assert!(
            m.render(&convention)
                .ends_with("\n\nBREAKING CHANGE: v1 is gone\nFixes #4\n")
        );
        m.body = Some("Fixes #4".into());
        assert_eq!(m.render(&convention).matches("#4").count(), 1);
    }

    #[test]
    fn area_and_capitals() {
        let m = msg(json!({
            "type": "fix", "scope": "net/http", "subject": "net/http: handle empty hosts",
            "body": null, "breaking_change": null
        }))
        .unwrap();
        let mut c = Convention {
            header: Header::Area,
            ..Convention::preset(Style::Conventional)
        };
        assert_eq!(m.render(&c), "net/http: handle empty hosts\n");
        c.capital = true;
        assert_eq!(m.render(&c), "net/http: Handle empty hosts\n");
        c.header = Header::Conventional;
        c.capital_type = true;
        let m = CommitMessage {
            scope: None,
            subject: "add x".into(),
            ..m
        };
        assert_eq!(m.render(&c), "Fix: Add x\n");
    }

    #[test]
    fn keeps_an_ellipsis() {
        let m = msg(json!({
            "type": "chore", "scope": null, "subject": "wait for it...",
            "body": null, "breaking_change": null
        }))
        .unwrap();
        assert_eq!(m.subject, "wait for it...");
    }

    #[test]
    fn rejects_bad_messages() {
        let base = json!({
            "type": "feat", "scope": null, "subject": "x", "body": null, "breaking_change": null
        });
        let with = |k: &str, v: Value| {
            let mut b = base.clone();
            b[k] = v;
            msg(b).unwrap_err()
        };
        assert!(with("type", json!("feature")).contains("schema"));
        assert!(with("subject", json!("  ")).contains("empty"));
        assert!(with("subject", json!("a\nb")).contains("single line"));
        assert!(with("subject", json!("a".repeat(73))).contains("73 characters"));
        let mut missing = base.clone();
        missing.as_object_mut().unwrap().remove("subject");
        assert!(msg(missing).unwrap_err().contains("subject"));
    }

    #[test]
    fn wraps_long_body_lines() {
        let long = "word ".repeat(30);
        let wrapped = wrap(long.trim(), 20);
        assert!(wrapped.lines().all(|l| l.chars().count() <= 20));
        assert_eq!(wrapped.split_whitespace().count(), 30);

        let bullet = format!("- {}", "item ".repeat(10).trim());
        assert_eq!(
            wrap(&bullet, 20),
            "- item item item\n  item item item\n  item item item\n  item"
        );
        assert_eq!(wrap("short\n\nlines", 20), "short\n\nlines");
    }
}
