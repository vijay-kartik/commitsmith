//! The commit message the model returns: its JSON schema, validation (with small
//! automatic fixes), and rendering in the chosen style.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::Style;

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
}

/// The JSON schema sent to the provider. Every property is required and nullable,
/// because Codex's structured output mode needs every property listed in `required`.
pub fn schema() -> Value {
    let types: Vec<&str> = CommitType::ALL.iter().map(|t| t.as_str()).collect();
    json!({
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
    })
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
        })
    }

    /// The full message text, ready for `git commit -F`.
    pub fn render(&self, style: Style) -> String {
        let mut out = match style {
            Style::Conventional => {
                let scope = self
                    .scope
                    .as_deref()
                    .map(|s| format!("({s})"))
                    .unwrap_or_default();
                let bang = if self.breaking_change.is_some() {
                    "!"
                } else {
                    ""
                };
                format!("{}{scope}{bang}: {}", self.r#type, self.subject)
            }
            Style::Plain => capitalize(&self.subject),
        };
        if let Some(body) = &self.body {
            out.push_str("\n\n");
            out.push_str(body);
        }
        if style == Style::Conventional
            && let Some(breaking) = &self.breaking_change
        {
            out.push_str("\n\n");
            out.push_str(&wrap(&format!("BREAKING CHANGE: {breaking}"), WRAP_WIDTH));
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

    fn msg(v: Value) -> Result<CommitMessage, String> {
        from_json(&v)
    }

    #[test]
    fn schema_lists_every_property_as_required() {
        let s = schema();
        let props = s["properties"].as_object().unwrap();
        let required: Vec<&str> = s["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(props.len(), required.len());
        for key in props.keys() {
            assert!(required.contains(&key.as_str()), "{key} not required");
        }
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
            m.render(Style::Conventional),
            "feat(cart): persist cart contents across sessions\n\nStore the cart in localStorage.\n"
        );
        assert_eq!(
            m.render(Style::Plain),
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
            m.render(Style::Conventional),
            "refactor!: rename the config file\n\nBREAKING CHANGE: the config now lives in smith.toml\n"
        );
        assert_eq!(m.render(Style::Plain), "Rename the config file\n");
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
