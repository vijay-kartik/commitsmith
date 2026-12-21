//! The Claude Code adapter: `claude -p --output-format json --json-schema ...`, with the
//! prompt on stdin. See <https://code.claude.com/docs/en/headless>.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Instant;

use serde_json::Value;

use super::{GenerateRequest, Provider, ProviderError, Reply};
use crate::process::{self, Output, TimedOut};
use crate::prompt;

pub struct Claude {
    path: PathBuf,
}

impl Claude {
    pub fn new(path: PathBuf) -> Self {
        Claude { path }
    }
}

/// The command-line arguments for one request. Every argument is a single line, because
/// on Windows `claude` may be an npm `.cmd` shim, and batch files can't take newlines.
pub fn args(req: &GenerateRequest<'_>) -> Vec<OsString> {
    let mut a: Vec<OsString> = [
        "-p",
        "--output-format",
        "json",
        "--json-schema",
        &req.schema.to_string(),
        // No tools: the model only reads the prompt. `--tools` takes a list, so it is
        // followed straight away by another option.
        "--tools",
        "",
        // Don't clutter the user's session history or load their MCP servers.
        "--no-session-persistence",
        "--strict-mcp-config",
        "--system-prompt",
        prompt::SYSTEM,
    ]
    .iter()
    .map(OsString::from)
    .collect();
    if let Some(model) = req.model {
        a.push("--model".into());
        a.push(model.into());
    }
    a
}

impl Provider for Claude {
    fn name(&self) -> &'static str {
        "claude"
    }

    fn generate(&self, req: &GenerateRequest<'_>) -> Result<Reply, ProviderError> {
        let args = args(req);
        if req.verbose {
            let shown: Vec<String> = args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .map(|a| {
                    if a.starts_with('{') {
                        "'<schema>'".to_string()
                    } else if a.is_empty() || a.contains(' ') {
                        format!("'{a}'")
                    } else {
                        a
                    }
                })
                .collect();
            eprintln!(
                "$ {} {}  < prompt ({} bytes)",
                self.path.display(),
                shown.join(" "),
                req.prompt.len()
            );
        }
        let started = Instant::now();
        let out = process::run(
            &self.path,
            &args,
            Some(req.repo_root),
            Some(req.prompt.as_bytes()),
            req.timeout,
        )
        .map_err(|e| match e.downcast_ref::<TimedOut>() {
            Some(t) => ProviderError::Failed(format!("claude {t}")),
            None => ProviderError::Failed(format!("could not run claude: {e}")),
        })?;
        let mut reply = parse(&out)?;
        reply.details.insert(
            0,
            format!("claude took {:.1}s", started.elapsed().as_secs_f64()),
        );
        Ok(reply)
    }
}

/// Read claude's JSON envelope. The message is in `structured_output`; older versions or
/// odd replies may only have it as text in `result`.
pub fn parse(out: &Output) -> Result<Reply, ProviderError> {
    let stdout = out.stdout.trim();
    let envelope: Value = match serde_json::from_str(stdout) {
        Ok(v) => v,
        Err(_) => return Err(not_json(out)),
    };
    // With `verbose` on in the user's settings, claude prints every message as an array.
    let envelope = match envelope {
        Value::Array(items) => items
            .into_iter()
            .rev()
            .find(|m| m["type"] == "result")
            .ok_or_else(|| ProviderError::Failed("claude's output had no result".into()))?,
        v => v,
    };

    let result_text = envelope["result"].as_str().unwrap_or_default().trim();
    let is_error = envelope["is_error"].as_bool().unwrap_or(false)
        || envelope["subtype"]
            .as_str()
            .is_some_and(|s| s.starts_with("error"));
    if is_error || !out.success {
        let reason = [
            result_text,
            envelope["subtype"].as_str().unwrap_or_default(),
            first_line(&out.stderr),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("no details")
        .to_string();
        return Err(error_for(&reason));
    }

    let mut details = Vec::new();
    if let Some(cost) = envelope["total_cost_usd"].as_f64() {
        details.push(format!("cost: ${cost:.4}"));
    }
    if let Some(models) = envelope["modelUsage"].as_object()
        && !models.is_empty()
    {
        let names: Vec<&str> = models.keys().map(String::as_str).collect();
        details.push(format!("model: {}", names.join(", ")));
    }
    if let Some(id) = envelope["session_id"].as_str() {
        details.push(format!("session: {id}"));
    }

    let value = match envelope.get("structured_output") {
        Some(v) if v.is_object() => v.clone(),
        _ => parse_text(result_text).ok_or_else(|| ProviderError::BadOutput {
            raw: result_text.to_string(),
            problem: "the reply wasn't a JSON object".into(),
        })?,
    };
    Ok(Reply { value, details })
}

/// Parse a JSON object from free text, allowing a Markdown code fence around it.
fn parse_text(text: &str) -> Option<Value> {
    let t = text.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .map(|rest| rest.trim_end().strip_suffix("```").unwrap_or(rest))
        .unwrap_or(t);
    let v: Value = serde_json::from_str(t.trim()).ok()?;
    v.is_object().then_some(v)
}

fn not_json(out: &Output) -> ProviderError {
    let stderr = out.stderr.trim();
    if !out.success || out.stdout.trim().is_empty() {
        if stderr.contains("unknown option") {
            return ProviderError::Failed(format!(
                "this version of claude doesn't support the options Commitsmith needs ({}); update it with `claude update`",
                first_line(stderr)
            ));
        }
        let reason = [first_line(stderr), first_line(&out.stdout)]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or("no output");
        return error_for(reason);
    }
    let snippet: String = out.stdout.trim().chars().take(200).collect();
    ProviderError::Failed(format!("claude printed output that isn't JSON: {snippet}"))
}

fn error_for(reason: &str) -> ProviderError {
    if looks_like_auth(reason) {
        ProviderError::Unavailable(format!(
            "claude isn't signed in ({reason}); run `claude` once and log in"
        ))
    } else {
        ProviderError::Failed(format!("claude failed: {reason}"))
    }
}

fn looks_like_auth(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "not signed in",
        "not logged in",
        "authentication",
        "invalid api key",
        "/login",
        "please log in",
        "oauth token",
    ]
    .iter()
    .any(|needle| t.contains(needle))
}

fn first_line(s: &str) -> &str {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message;
    use serde_json::json;
    use std::path::Path;

    fn fixture(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn output(stdout: &str, success: bool, stderr: &str) -> Output {
        Output {
            success,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    #[test]
    fn args_have_no_newlines_and_include_model() {
        let req = GenerateRequest {
            repo_root: Path::new("."),
            prompt: "p\nq".into(),
            schema: message::schema(),
            model: Some("sonnet"),
            timeout: super::super::DEFAULT_TIMEOUT,
            verbose: false,
        };
        let a: Vec<String> = args(&req)
            .into_iter()
            .map(|s| s.into_string().unwrap())
            .collect();
        assert!(a.iter().all(|s| !s.contains('\n')));
        let i = a.iter().position(|s| s == "--json-schema").unwrap();
        let schema: Value = serde_json::from_str(&a[i + 1]).unwrap();
        assert_eq!(schema, message::schema());
        let t = a.iter().position(|s| s == "--tools").unwrap();
        assert_eq!(a[t + 1], "");
        assert!(a[t + 2].starts_with("--"));
        assert_eq!(&a[a.len() - 2..], ["--model", "sonnet"]);
        assert!(!a.contains(&"p\nq".to_string()));
    }

    #[test]
    fn structured_output() {
        let r = parse(&output(&fixture("success.json"), true, "")).unwrap();
        assert_eq!(r.value["subject"], "persist cart contents across sessions");
        assert!(r.details.iter().any(|d| d.starts_with("cost: $0.01")));
        assert!(r.details.iter().any(|d| d.contains("claude-sonnet")));
    }

    #[test]
    fn result_text_in_a_code_fence() {
        let r = parse(&output(&fixture("result-text.json"), true, "")).unwrap();
        assert_eq!(r.value["type"], "fix");
    }

    #[test]
    fn verbose_array_output() {
        let r = parse(&output(&fixture("verbose-array.json"), true, "")).unwrap();
        assert_eq!(r.value["subject"], "add a readme");
    }

    #[test]
    fn not_signed_in() {
        let e = parse(&output(&fixture("not-signed-in.json"), true, "")).unwrap_err();
        assert!(matches!(e, ProviderError::Unavailable(m) if m.contains("isn't signed in")));
    }

    #[test]
    fn error_subtype() {
        let e = parse(&output(
            &json!({"type":"result","subtype":"error_max_turns","is_error":true}).to_string(),
            false,
            "",
        ))
        .unwrap_err();
        assert!(matches!(e, ProviderError::Failed(m) if m.contains("error_max_turns")));
    }

    #[test]
    fn prose_reply_is_bad_output() {
        let env = json!({"type":"result","subtype":"success","is_error":false,"result":"Sure! Here is a message."});
        let e = parse(&output(&env.to_string(), true, "")).unwrap_err();
        assert!(matches!(e, ProviderError::BadOutput { raw, .. } if raw.starts_with("Sure!")));
    }

    #[test]
    fn non_json_output() {
        let e = parse(&output(
            "",
            false,
            "error: unknown option '--json-schema'\n",
        ))
        .unwrap_err();
        assert!(matches!(e, ProviderError::Failed(m) if m.contains("claude update")));
        let e = parse(&output("", false, "Invalid API key · Please run /login")).unwrap_err();
        assert!(matches!(e, ProviderError::Unavailable(_)));
        let e = parse(&output("hello", true, "")).unwrap_err();
        assert!(matches!(e, ProviderError::Failed(m) if m.contains("isn't JSON")));
    }
}
