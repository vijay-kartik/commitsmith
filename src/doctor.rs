//! `smith doctor`: report whether the tools Commitsmith depends on are available.

use std::fmt::Write as _;
use std::time::Duration;

use crate::process;
use crate::ui::paint::Paint;

const VERSION_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStatus {
    pub name: &'static str,
    pub path: Option<String>,
    pub version: Option<String>,
    pub problem: Option<String>,
}

impl ToolStatus {
    pub fn ok(&self) -> bool {
        self.path.is_some() && self.problem.is_none()
    }
}

#[derive(Debug)]
pub struct Report {
    pub git: ToolStatus,
    pub providers: Vec<ToolStatus>,
}

impl Report {
    /// Commitsmith can run when git works and at least one provider does.
    pub fn healthy(&self) -> bool {
        self.git.ok() && self.providers.iter().any(ToolStatus::ok)
    }

    pub fn render(&self, paint: Paint) -> String {
        let mut s = String::new();
        let any_provider = self.providers.iter().any(ToolStatus::ok);
        for t in std::iter::once(&self.git).chain(&self.providers) {
            // One missing provider is fine as long as the other one works.
            let optional = t.path.is_none() && t.name != "git" && any_provider;
            let mark = match (t.ok(), paint.marks()) {
                (true, true) => paint.check(),
                (false, true) if optional => format!("{} ", paint.dim("-")),
                (false, true) => format!("{} ", paint.red("✘")),
                (true, false) => "ok ".to_string(),
                (false, false) => "-- ".to_string(),
            };
            let name = paint.bold(format_args!("{:<7}", t.name));
            let detail = match (&t.path, &t.version, &t.problem) {
                (None, _, _) if optional => paint.dim("not found on PATH"),
                (None, _, _) => paint.red("not found on PATH"),
                (Some(p), _, Some(problem)) => {
                    format!("{p} {}", paint.red(format_args!("({problem})")))
                }
                (Some(p), Some(v), None) => format!("{v}  {}", paint.dim(format_args!("[{p}]"))),
                (Some(p), None, None) => p.clone(),
            };
            let _ = writeln!(s, "{mark}{name}{detail}");
        }
        if !self.git.ok() {
            let _ = writeln!(
                s,
                "\ngit is required: {}",
                paint.cyan("https://git-scm.com/downloads")
            );
        }
        if !any_provider {
            let _ = writeln!(
                s,
                "\nInstall at least one provider:\n  claude: {}\n  codex:  {}",
                paint.cyan("https://code.claude.com/docs/en/setup"),
                paint.cyan("https://github.com/openai/codex")
            );
        }
        s
    }
}

pub fn check_tool(name: &'static str) -> ToolStatus {
    let Some(path) = process::locate(name) else {
        return ToolStatus {
            name,
            path: None,
            version: None,
            problem: None,
        };
    };
    let path_str = path.display().to_string();
    match process::run_with_timeout(&path, ["--version"], VERSION_TIMEOUT) {
        Ok(out) if out.success => ToolStatus {
            name,
            path: Some(path_str),
            version: out.stdout.lines().next().map(|l| l.trim().to_string()),
            problem: None,
        },
        Ok(out) => ToolStatus {
            name,
            path: Some(path_str),
            version: None,
            problem: Some(format!(
                "`{name} --version` failed: {}",
                out.stderr.lines().next().unwrap_or("no output").trim()
            )),
        },
        Err(e) => ToolStatus {
            name,
            path: Some(path_str),
            version: None,
            problem: Some(e.to_string()),
        },
    }
}

pub fn run() -> Report {
    Report {
        git: check_tool("git"),
        providers: vec![check_tool("claude"), check_tool("codex")],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(name: &'static str, found: bool) -> ToolStatus {
        ToolStatus {
            name,
            path: found.then(|| format!("/bin/{name}")),
            version: found.then(|| "1.0".into()),
            problem: None,
        }
    }

    #[test]
    fn healthy_needs_git_and_one_provider() {
        let r = Report {
            git: status("git", true),
            providers: vec![status("claude", false), status("codex", true)],
        };
        assert!(r.healthy());
        let r = Report {
            git: status("git", true),
            providers: vec![status("claude", false), status("codex", false)],
        };
        assert!(!r.healthy());
        let r = Report {
            git: status("git", false),
            providers: vec![status("claude", true)],
        };
        assert!(!r.healthy());
    }

    #[test]
    fn render_mentions_missing_tools() {
        let r = Report {
            git: status("git", true),
            providers: vec![status("claude", false), status("codex", false)],
        };
        let text = r.render(Paint::PLAIN);
        assert!(text.contains("claude not found on PATH"));
        assert!(text.contains("Install at least one provider"));
    }
}
