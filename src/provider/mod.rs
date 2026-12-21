//! The provider layer: picking a CLI, asking it for a message, and checking the answer.

pub mod claude;
pub mod codex;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::cli::ProviderChoice;
use crate::error::Error;
use crate::message::{self, CommitMessage};
use crate::process;
use crate::prompt;

/// How long a provider may take before it is killed.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

pub const CLAUDE_INSTALL: &str = "https://code.claude.com/docs/en/setup";
pub const CODEX_INSTALL: &str = "https://github.com/openai/codex";

pub struct GenerateRequest<'a> {
    pub repo_root: &'a Path,
    /// One-line system prompt (it is passed as a command-line argument).
    pub system: &'static str,
    pub prompt: String,
    pub schema: Value,
    pub model: Option<&'a str>,
    pub timeout: Duration,
    /// Print the command line and timings to stderr.
    pub verbose: bool,
}

/// What a provider returned, before validation.
#[derive(Debug, Clone)]
pub struct Reply {
    pub value: Value,
    /// Extra details for `--verbose`, such as cost and session id.
    pub details: Vec<String>,
}

#[derive(Debug)]
pub enum ProviderError {
    /// The CLI is missing or not signed in (exit 4).
    Unavailable(String),
    /// The CLI failed or timed out (exit 5). Not retried.
    Failed(String),
    /// The CLI answered, but not with a usable JSON object. Retried once.
    BadOutput { raw: String, problem: String },
}

pub trait Provider {
    fn name(&self) -> &'static str;
    fn generate(&self, req: &GenerateRequest<'_>) -> Result<Reply, ProviderError>;
}

/// Pick the provider: `--provider` if given, otherwise the first of claude and codex on PATH.
pub fn select(choice: ProviderChoice) -> Result<Box<dyn Provider>, Error> {
    select_with(choice, process::locate)
}

fn select_with(
    choice: ProviderChoice,
    locate: impl Fn(&str) -> Option<PathBuf>,
) -> Result<Box<dyn Provider>, Error> {
    let claude = |path| -> Box<dyn Provider> { Box::new(claude::Claude::new(path)) };
    let codex = |path| -> Box<dyn Provider> { Box::new(codex::Codex::new(path)) };
    match choice {
        ProviderChoice::Claude => locate("claude").map(claude).ok_or_else(|| {
            Error::ProviderUnavailable(format!(
                "claude was not found on PATH; install it from {CLAUDE_INSTALL}"
            ))
        }),
        ProviderChoice::Codex => locate("codex").map(codex).ok_or_else(|| {
            Error::ProviderUnavailable(format!(
                "codex was not found on PATH; install it from {CODEX_INSTALL}"
            ))
        }),
        // Claude first when both are installed (decided 2026-12-20).
        ProviderChoice::Auto => locate("claude")
            .map(claude)
            .or_else(|| locate("codex").map(codex))
            .ok_or_else(|| {
                Error::ProviderUnavailable(format!(
                    "neither claude nor codex was found on PATH; install one:\n  claude: {CLAUDE_INSTALL}\n  codex:  {CODEX_INSTALL}"
                ))
            }),
    }
}

#[derive(Debug, Clone)]
pub struct Generated<T = CommitMessage> {
    pub message: T,
    pub details: Vec<String>,
    /// How many calls it took (1, or 2 after a retry).
    pub attempts: u32,
}

/// Ask the provider for a commit message and validate it.
pub fn generate_message(
    provider: &dyn Provider,
    req: GenerateRequest<'_>,
) -> Result<Generated, Error> {
    generate_validated(provider, req, message::from_json)
}

/// Ask the provider for an answer and check it with `validate`. An answer that can't be
/// used is sent back once with the problem; a second bad answer is an error.
pub fn generate_validated<T>(
    provider: &dyn Provider,
    req: GenerateRequest<'_>,
    validate: impl Fn(&Value) -> Result<T, String>,
) -> Result<Generated<T>, Error> {
    let base_prompt = req.prompt.clone();
    let mut req = req;
    let mut last_problem = String::new();
    for attempt in 1..=2 {
        let problem = match provider.generate(&req) {
            Ok(reply) => match validate(&reply.value) {
                Ok(message) => {
                    return Ok(Generated {
                        message,
                        details: reply.details,
                        attempts: attempt,
                    });
                }
                Err(problem) => (reply.value.to_string(), problem),
            },
            Err(ProviderError::BadOutput { raw, problem }) => (raw, problem),
            Err(ProviderError::Unavailable(m)) => return Err(Error::ProviderUnavailable(m)),
            Err(ProviderError::Failed(m)) => return Err(Error::ProviderOutput(m)),
        };
        if req.verbose {
            eprintln!(
                "{} gave an unusable answer ({}){}",
                provider.name(),
                problem.1,
                if attempt == 1 { "; asking again" } else { "" }
            );
        }
        req.prompt = format!(
            "{base_prompt}{}",
            prompt::retry_note(&problem.0, &problem.1)
        );
        last_problem = problem.1;
    }
    Err(Error::ProviderOutput(format!(
        "{} returned an answer that couldn't be used, twice: {last_problem}",
        provider.name()
    )))
}

/// Parse a JSON object from free text, allowing a Markdown code fence around it.
pub(crate) fn parse_text(text: &str) -> Option<Value> {
    let t = text.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .map(|rest| rest.trim_end().strip_suffix("```").unwrap_or(rest))
        .unwrap_or(t);
    let v: Value = serde_json::from_str(t.trim()).ok()?;
    v.is_object().then_some(v)
}

pub(crate) fn looks_like_auth(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "not signed in",
        "not logged in",
        "authentication",
        "invalid api key",
        "/login",
        "please log in",
        "oauth token",
        "unauthorized",
        "codex login",
    ]
    .iter()
    .any(|needle| t.contains(needle))
}

pub(crate) fn first_line(s: &str) -> &str {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    struct Scripted {
        replies: RefCell<Vec<Result<Reply, ProviderError>>>,
        prompts: RefCell<Vec<String>>,
    }

    impl Scripted {
        fn new(mut replies: Vec<Result<Reply, ProviderError>>) -> Self {
            replies.reverse();
            Scripted {
                replies: RefCell::new(replies),
                prompts: RefCell::new(Vec::new()),
            }
        }
    }

    impl Provider for Scripted {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn generate(&self, req: &GenerateRequest<'_>) -> Result<Reply, ProviderError> {
            self.prompts.borrow_mut().push(req.prompt.clone());
            self.replies.borrow_mut().pop().expect("no more replies")
        }
    }

    fn ok(v: Value) -> Result<Reply, ProviderError> {
        Ok(Reply {
            value: v,
            details: vec![],
        })
    }

    fn good() -> Value {
        json!({"type":"fix","scope":null,"subject":"fix it","body":null,"breaking_change":null})
    }

    fn req() -> GenerateRequest<'static> {
        GenerateRequest {
            repo_root: Path::new("."),
            system: prompt::SYSTEM,
            prompt: "PROMPT".into(),
            schema: message::schema(false),
            model: None,
            timeout: DEFAULT_TIMEOUT,
            verbose: false,
        }
    }

    #[test]
    fn first_answer_used() {
        let p = Scripted::new(vec![ok(good())]);
        let g = generate_message(&p, req()).unwrap();
        assert_eq!(g.message.subject, "fix it");
        assert_eq!(g.attempts, 1);
    }

    #[test]
    fn bad_answer_is_retried_with_the_problem() {
        let p = Scripted::new(vec![ok(json!({"type": "nope"})), ok(good())]);
        let g = generate_message(&p, req()).unwrap();
        assert_eq!(g.attempts, 2);
        let prompts = p.prompts.borrow();
        assert_eq!(prompts[0], "PROMPT");
        assert!(prompts[1].starts_with("PROMPT"));
        assert!(prompts[1].contains("previous answer was rejected"));
        assert!(prompts[1].contains("\"nope\""));
    }

    #[test]
    fn two_bad_answers_fail_with_exit_5() {
        let p = Scripted::new(vec![
            Err(ProviderError::BadOutput {
                raw: "hello".into(),
                problem: "not JSON".into(),
            }),
            ok(json!({"type":"fix","scope":null,"subject":"","body":null,"breaking_change":null})),
        ]);
        let e = generate_message(&p, req()).unwrap_err();
        assert!(matches!(e, Error::ProviderOutput(_)));
        assert!(e.to_string().contains("subject is empty"));
    }

    #[test]
    fn failures_are_not_retried() {
        let p = Scripted::new(vec![Err(ProviderError::Unavailable("log in".into()))]);
        let e = generate_message(&p, req()).unwrap_err();
        assert_eq!(e.exit_code(), crate::error::ExitCode::ProviderUnavailable);
        let p = Scripted::new(vec![Err(ProviderError::Failed("boom".into()))]);
        let e = generate_message(&p, req()).unwrap_err();
        assert_eq!(e.exit_code(), crate::error::ExitCode::ProviderOutput);
    }

    #[test]
    fn selection() {
        let none = |_: &str| None;
        let both = |n: &str| Some(PathBuf::from(format!("/bin/{n}")));
        let codex_only = |n: &str| (n == "codex").then(|| PathBuf::from("/bin/codex"));
        let name = |c, l: &dyn Fn(&str) -> Option<PathBuf>| select_with(c, l).map(|p| p.name());

        assert_eq!(name(ProviderChoice::Auto, &both).unwrap(), "claude");
        assert_eq!(name(ProviderChoice::Auto, &codex_only).unwrap(), "codex");
        assert_eq!(name(ProviderChoice::Codex, &both).unwrap(), "codex");
        assert!(matches!(
            name(ProviderChoice::Auto, &none),
            Err(Error::ProviderUnavailable(_))
        ));
        assert!(matches!(
            name(ProviderChoice::Claude, &codex_only),
            Err(Error::ProviderUnavailable(_))
        ));
        assert!(matches!(
            name(ProviderChoice::Codex, &none),
            Err(Error::ProviderUnavailable(m)) if m.contains("codex was not found")
        ));
    }
}
