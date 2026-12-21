//! A quick check for obvious secrets in the diff before it is sent to a provider. It looks
//! at added lines and at file names; it is a seatbelt, not a full secret scanner.

use std::fmt;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::git::Changes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    /// Line in the new file, when the finding is in the diff.
    pub line: Option<u32>,
    pub kind: &'static str,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(l) => write!(f, "{}:{l}: {}", self.path, self.kind),
            None => write!(f, "{}: {}", self.path, self.kind),
        }
    }
}

fn patterns() -> &'static [(&'static str, Regex)] {
    static P: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    P.get_or_init(|| {
        [
            ("private key", r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----"),
            ("AWS access key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
            (
                "GitHub token",
                r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{60,})",
            ),
            ("Slack token", r"\bxox[abprs]-[A-Za-z0-9-]{10,}"),
            ("Anthropic API key", r"\bsk-ant-[A-Za-z0-9_-]{20,}"),
            ("OpenAI API key", r"\bsk-(?:proj-)?[A-Za-z0-9_-]{32,}"),
            ("Google API key", r"\bAIza[0-9A-Za-z_-]{35}\b"),
            ("Stripe live key", r"\b[rs]k_live_[0-9A-Za-z]{20,}"),
        ]
        .into_iter()
        .map(|(k, p)| (k, Regex::new(p).expect("valid pattern")))
        .collect()
    })
}

/// What kind of secret a file name suggests, if any.
pub fn secret_file_kind(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name == ".env" {
        return Some("environment file");
    }
    if let Some(rest) = name.strip_prefix(".env.") {
        let harmless = ["example", "sample", "template", "dist", "defaults"];
        return (!harmless.contains(&rest)).then_some("environment file");
    }
    if ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].contains(&name.as_str()) {
        return Some("SSH private key file");
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "pem" | "key" | "p12" | "pfx" => Some("key or certificate file"),
        _ => None,
    }
}

/// Look at what would be sent: the names of files whose diff is included, and the added
/// lines of the diff. At most one finding per line.
pub fn scan(changes: &Changes) -> Vec<Finding> {
    let mut found = Vec::new();
    for f in &changes.files {
        if f.omitted.is_none()
            && let Some(kind) = secret_file_kind(&f.path)
        {
            found.push(Finding {
                path: f.path.to_string_lossy().replace('\\', "/"),
                line: None,
                kind,
            });
        }
    }
    found.extend(scan_diff(&changes.diff));
    found
}

fn scan_diff(diff: &str) -> Vec<Finding> {
    let hunk = Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)").expect("valid pattern");
    let mut found = Vec::new();
    let mut path = String::new();
    let mut line: u32 = 0;
    for l in diff.lines() {
        if let Some(p) = l.strip_prefix("+++ ") {
            path = p.strip_prefix("b/").unwrap_or(p).to_string();
            continue;
        }
        if l.starts_with("--- ") || l.starts_with("diff --git ") {
            continue;
        }
        if let Some(c) = hunk.captures(l) {
            line = c[1].parse().unwrap_or(0);
            continue;
        }
        if let Some(added) = l.strip_prefix('+') {
            if let Some((kind, _)) = patterns().iter().find(|(_, re)| re.is_match(added)) {
                found.push(Finding {
                    path: path.clone(),
                    line: Some(line),
                    kind,
                });
            }
            line += 1;
        } else if !l.starts_with('-') && !l.starts_with('\\') {
            line += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_secrets_in_added_lines_only() {
        let aws = format!("AKIA{}", "ABCDEFGHIJKLMNOP");
        let diff = format!(
            "diff --git a/app.py b/app.py\n--- a/app.py\n+++ b/app.py\n@@ -1,3 +10,4 @@\n ctx\n-old = '{aws}'\n+key = '{aws}'\n+print('ok')\n+-----BEGIN OPENSSH PRIVATE KEY-----\n"
        );
        let f = scan_diff(&diff);
        assert_eq!(
            f,
            [
                Finding {
                    path: "app.py".into(),
                    line: Some(11),
                    kind: "AWS access key"
                },
                Finding {
                    path: "app.py".into(),
                    line: Some(13),
                    kind: "private key"
                },
            ]
        );
    }

    #[test]
    fn known_token_shapes() {
        let cases = [
            (format!("ghp_{}", "a".repeat(36)), "GitHub token"),
            (
                format!("sk-ant-api03-{}", "x".repeat(30)),
                "Anthropic API key",
            ),
            (format!("sk-proj-{}", "y".repeat(40)), "OpenAI API key"),
            (format!("xoxb-{}", "1".repeat(20)), "Slack token"),
            (format!("AIza{}", "z".repeat(35)), "Google API key"),
        ];
        for (token, kind) in cases {
            let diff = format!("+++ b/x\n@@ -0,0 +1 @@\n+t = \"{token}\"\n");
            assert_eq!(scan_diff(&diff)[0].kind, kind, "{token}");
        }
        let harmless = "+++ b/x\n@@ -0,0 +1,2 @@\n+let sk = \"sk-short\";\n+AKIA is a prefix\n";
        assert!(scan_diff(harmless).is_empty());
    }

    #[test]
    fn secret_file_names() {
        assert!(secret_file_kind(Path::new(".env")).is_some());
        assert!(secret_file_kind(Path::new("config/.env.production")).is_some());
        assert!(secret_file_kind(Path::new(".env.example")).is_none());
        assert!(secret_file_kind(Path::new("certs/server.pem")).is_some());
        assert!(secret_file_kind(Path::new(".ssh/id_ed25519")).is_some());
        assert!(secret_file_kind(Path::new(".ssh/id_ed25519.pub")).is_none());
        assert!(secret_file_kind(Path::new("src/main.rs")).is_none());
    }
}
