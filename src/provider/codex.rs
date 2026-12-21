//! The Codex adapter: `codex exec --output-schema <file> --output-last-message <file>
//! --sandbox read-only --ephemeral -`, with the prompt on stdin. The model's final message
//! is read from the `--output-last-message` file rather than scraped from stdout.
//! Flags checked against `codex-rs/exec/src/cli.rs` in <https://github.com/openai/codex>.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::Value;

use super::{GenerateRequest, Provider, ProviderError, Reply, looks_like_auth, parse_text};
use crate::process::{self, Output, TimedOut};

pub struct Codex {
    path: PathBuf,
}

impl Codex {
    pub fn new(path: PathBuf) -> Self {
        Codex { path }
    }
}

/// The schema as Codex gets it. OpenAI's strict structured outputs accept only a subset
/// of JSON Schema, so length limits are left out; Commitsmith checks them itself.
pub fn schema_for_codex(schema: &Value) -> Value {
    let mut s = schema.clone();
    if let Some(props) = s.get_mut("properties").and_then(Value::as_object_mut) {
        for p in props.values_mut() {
            if let Some(obj) = p.as_object_mut() {
                obj.remove("maxLength");
                obj.remove("minLength");
            }
        }
    }
    s
}

/// The command-line arguments for one request.
pub fn args(req: &GenerateRequest<'_>, schema_file: &Path, out_file: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec![
        "exec".into(),
        "--output-schema".into(),
        schema_file.into(),
        "--output-last-message".into(),
        out_file.into(),
        // The model may read files but can't change anything or reach the network.
        "--sandbox".into(),
        "read-only".into(),
        // Don't save a session for every commit message.
        "--ephemeral".into(),
        "--skip-git-repo-check".into(),
        "--color".into(),
        "never".into(),
    ];
    if let Some(model) = req.model {
        a.push("--model".into());
        a.push(model.into());
    }
    // Read the prompt from stdin.
    a.push("-".into());
    a
}

/// The text sent on stdin: Codex has no system prompt flag, so it goes first.
pub fn stdin_text(system: &str, prompt_text: &str) -> String {
    format!("{system}\n\n{prompt_text}")
}

impl Provider for Codex {
    fn name(&self) -> &'static str {
        "codex"
    }

    fn generate(&self, req: &GenerateRequest<'_>) -> Result<Reply, ProviderError> {
        let dir = tempfile::Builder::new()
            .prefix("commitsmith-")
            .tempdir()
            .map_err(|e| ProviderError::Failed(format!("could not make a temp dir: {e}")))?;
        let schema_file = dir.path().join("schema.json");
        let out_file = dir.path().join("last-message.json");
        std::fs::write(&schema_file, schema_for_codex(&req.schema).to_string())
            .map_err(|e| ProviderError::Failed(format!("could not write the schema: {e}")))?;

        let args = args(req, &schema_file, &out_file);
        if req.verbose {
            let shown: Vec<String> = args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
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
            Some(stdin_text(req.system, &req.prompt).as_bytes()),
            req.timeout,
        )
        .map_err(|e| match e.downcast_ref::<TimedOut>() {
            Some(t) => ProviderError::Failed(format!("codex {t}")),
            None => ProviderError::Failed(format!("could not run codex: {e}")),
        })?;
        let last_message = std::fs::read_to_string(&out_file).ok();
        let mut reply = parse(&out, last_message.as_deref())?;
        reply.details.insert(
            0,
            format!("codex took {:.1}s", started.elapsed().as_secs_f64()),
        );
        Ok(reply)
    }
}

/// Turn codex's exit status, stderr and last message into a reply.
pub fn parse(out: &Output, last_message: Option<&str>) -> Result<Reply, ProviderError> {
    let message = last_message.map(str::trim).filter(|m| !m.is_empty());
    if !out.success || message.is_none() {
        return Err(failure(out));
    }
    let text = message.unwrap_or_default();
    let value = parse_text(text).ok_or_else(|| ProviderError::BadOutput {
        raw: text.to_string(),
        problem: "the reply wasn't a JSON object".into(),
    })?;
    Ok(Reply {
        value,
        details: Vec::new(),
    })
}

fn failure(out: &Output) -> ProviderError {
    let all = format!("{}\n{}", out.stderr, out.stdout);
    if all.contains("unexpected argument") || all.contains("unrecognized subcommand") {
        return ProviderError::Failed(format!(
            "this version of codex doesn't support the options Commitsmith needs ({}); update it with `npm install -g @openai/codex@latest`",
            reason(out)
        ));
    }
    let reason = reason(out);
    if looks_like_auth(&all) {
        ProviderError::Unavailable(format!(
            "codex isn't signed in ({reason}); run `codex login`"
        ))
    } else if out.success {
        ProviderError::Failed(format!("codex finished without a reply ({reason})"))
    } else {
        ProviderError::Failed(format!("codex failed: {reason}"))
    }
}

/// The most useful line of codex's output: the last line that mentions an error, else the
/// last non-empty line of stderr, then stdout.
fn reason(out: &Output) -> String {
    let lines = |s: &str| -> Vec<String> {
        s.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    };
    let err = lines(&out.stderr);
    err.iter()
        .rev()
        .find(|l| l.to_lowercase().contains("error"))
        .or(err.last())
        .or(lines(&out.stdout).last())
        .cloned()
        .unwrap_or_else(|| "no output".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message;
    use crate::prompt;
    use std::path::Path;

    fn output(success: bool, stdout: &str, stderr: &str) -> Output {
        Output {
            success,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    fn fixture(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/codex")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    #[test]
    fn args_point_at_the_files_and_read_stdin() {
        let req = GenerateRequest {
            repo_root: Path::new("."),
            system: prompt::SYSTEM,
            prompt: "p".into(),
            schema: message::schema(false),
            model: Some("gpt-5-codex"),
            timeout: super::super::DEFAULT_TIMEOUT,
            verbose: false,
        };
        let a: Vec<String> = args(&req, Path::new("s.json"), Path::new("o.json"))
            .into_iter()
            .map(|s| s.into_string().unwrap())
            .collect();
        assert_eq!(a[0], "exec");
        let at = |flag: &str| a[a.iter().position(|s| s == flag).unwrap() + 1].clone();
        assert_eq!(at("--output-schema"), "s.json");
        assert_eq!(at("--output-last-message"), "o.json");
        assert_eq!(at("--sandbox"), "read-only");
        assert_eq!(at("--model"), "gpt-5-codex");
        assert!(a.contains(&"--ephemeral".to_string()));
        assert_eq!(a.last().unwrap(), "-");
    }

    #[test]
    fn schema_drops_length_limits_only() {
        let s = schema_for_codex(&message::schema(false));
        assert!(s["properties"]["subject"].get("maxLength").is_none());
        assert_eq!(s["required"], message::schema(false)["required"]);
        assert_eq!(s["additionalProperties"], false);
    }

    #[test]
    fn stdin_starts_with_the_system_prompt() {
        assert!(stdin_text(prompt::SYSTEM, "PROMPT").starts_with(prompt::SYSTEM));
        assert!(stdin_text(prompt::SYSTEM, "PROMPT").ends_with("PROMPT"));
    }

    #[test]
    fn reads_the_last_message() {
        let r = parse(&output(true, "", ""), Some(&fixture("success.json"))).unwrap();
        assert_eq!(r.value["subject"], "persist cart contents across sessions");
        let r = parse(&output(true, "", ""), Some(&fixture("fenced.txt"))).unwrap();
        assert_eq!(r.value["type"], "fix");
    }

    #[test]
    fn prose_is_bad_output() {
        let e = parse(&output(true, "", ""), Some("I can't do that.")).unwrap_err();
        assert!(matches!(e, ProviderError::BadOutput { .. }));
    }

    #[test]
    fn failures() {
        let e = parse(
            &output(
                false,
                "",
                "[2026-12-21] some progress\nERROR: unexpected status 401 Unauthorized: Missing bearer\n",
            ),
            None,
        )
        .unwrap_err();
        assert!(matches!(e, ProviderError::Unavailable(m) if m.contains("codex login")));

        let e = parse(
            &output(
                false,
                "",
                "error: unexpected argument '--ephemeral' found\n",
            ),
            None,
        )
        .unwrap_err();
        assert!(matches!(e, ProviderError::Failed(m) if m.contains("update it")));

        let e = parse(
            &output(false, "", "ERROR: stream disconnected\nbye\n"),
            None,
        )
        .unwrap_err();
        assert!(matches!(e, ProviderError::Failed(m) if m.contains("stream disconnected")));

        let e = parse(&output(true, "", ""), Some("  ")).unwrap_err();
        assert!(matches!(e, ProviderError::Failed(m) if m.contains("without a reply")));
    }
}
