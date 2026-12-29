use std::path::PathBuf;

use clap::builder::styling::{AnsiColor, Styles};
use clap::{Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};

/// Colors for `--help` and usage errors. clap drops them when the output isn't a terminal or
/// `NO_COLOR` is set.
const HELP_STYLES: Styles = Styles::styled()
    .header(AnsiColor::Yellow.on_default().bold())
    .usage(AnsiColor::Yellow.on_default().bold())
    .literal(AnsiColor::Cyan.on_default().bold())
    .placeholder(AnsiColor::Magenta.on_default());

/// Generate a commit message for your uncommitted changes, review it, and commit.
#[derive(Debug, Parser)]
#[command(name = "smith", version, about, long_about = None, styles = HELP_STYLES)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub generate: GenerateArgs,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check that git and the claude/codex CLIs are installed and usable.
    Doctor,
    /// Show the settings in effect and where each one comes from.
    Config,
    /// Explain in plain words what the uncommitted changes do. Nothing is committed.
    Explain(ExplainArgs),
    /// Write a pull request title and description from the branch's commits.
    Pr(PrArgs),
    /// Add files, directories or patterns to .gitignore, if something here matches them.
    Ignore(IgnoreArgs),
    /// Make a plain `git commit` use a drafted message, with a prepare-commit-msg hook.
    #[command(subcommand)]
    Hook(HookCommand),
}

#[derive(Debug, Subcommand)]
pub enum HookCommand {
    /// Install the hook in this repository.
    Install {
        /// Open each draft in your editor before committing.
        #[arg(long)]
        edit: bool,
    },
    /// Remove the hook that `smith hook install` wrote.
    Uninstall,
    /// What the hook calls: write a draft into git's message file.
    #[command(hide = true)]
    Run(HookRunArgs),
}

/// The arguments git gives a prepare-commit-msg hook.
#[derive(Debug, clap::Args)]
pub struct HookRunArgs {
    /// The file with the commit message.
    pub file: PathBuf,
    /// Where the message came from, when git already has one.
    pub source: Option<String>,
    /// The commit being amended or reused.
    pub commit: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct ExplainArgs {
    /// Which CLI to call [default: auto].
    #[arg(short, long, value_enum)]
    pub provider: Option<ProviderChoice>,

    /// Model name passed through to the provider.
    #[arg(short, long)]
    pub model: Option<String>,

    /// Which changes to explain [default: auto].
    #[arg(long, value_enum)]
    pub scope: Option<Scope>,

    /// Extra context for the explanation.
    #[arg(long)]
    pub hint: Option<String>,

    /// Print the result as JSON (for scripts).
    #[arg(long)]
    pub json: bool,

    /// Send the diff even if it seems to contain secrets.
    #[arg(long)]
    pub no_secret_check: bool,

    /// Run as if started in PATH.
    #[arg(short = 'C', value_name = "PATH")]
    pub directory: Option<PathBuf>,

    /// Also show the diff, the provider command and timing.
    #[arg(short, long)]
    pub verbose: bool,
}

impl ExplainArgs {
    /// The shared settings, in the shape the config resolver takes. `top` holds the flags
    /// given before `explain` (as in `smith -C repo explain`); flags after `explain` win.
    pub fn generate_args(&self, top: &GenerateArgs) -> GenerateArgs {
        GenerateArgs {
            provider: self.provider.or(top.provider),
            model: self.model.clone().or_else(|| top.model.clone()),
            scope: self.scope.or(top.scope),
            all: false,
            style: None,
            hint: self.hint.clone().or_else(|| top.hint.clone()),
            yes: false,
            dry_run: false,
            json: self.json || top.json,
            force: false,
            no_secret_check: self.no_secret_check || top.no_secret_check,
            directory: self.directory.clone().or_else(|| top.directory.clone()),
            verbose: self.verbose || top.verbose,
        }
    }
}

#[derive(Debug, clap::Args)]
pub struct IgnoreArgs {
    /// Paths or gitignore patterns (`build/`, `*.log`), relative to the current directory.
    #[arg(required = true, value_name = "PATTERN")]
    pub patterns: Vec<String>,

    /// Show what would be added, never change .gitignore.
    #[arg(long)]
    pub dry_run: bool,

    /// Run as if started in PATH.
    #[arg(short = 'C', value_name = "PATH")]
    pub directory: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct PrArgs {
    /// The branch the pull request goes into [default: origin/HEAD, else main or master].
    #[arg(short, long, value_name = "BRANCH")]
    pub base: Option<String>,

    /// Open the pull request as a draft (with gh).
    #[arg(long)]
    pub draft: bool,

    /// Which CLI to call [default: auto].
    #[arg(short, long, value_enum)]
    pub provider: Option<ProviderChoice>,

    /// Model name passed through to the provider.
    #[arg(short, long)]
    pub model: Option<String>,

    /// Title style [default: conventional].
    #[arg(long, value_enum)]
    pub style: Option<Style>,

    /// Extra context for the first draft.
    #[arg(long)]
    pub hint: Option<String>,

    /// Create the pull request with gh from the first draft, without asking.
    #[arg(short, long)]
    pub yes: bool,

    /// Print the title and description, never create the pull request.
    #[arg(long)]
    pub dry_run: bool,

    /// Print the result as JSON (for scripts).
    #[arg(long)]
    pub json: bool,

    /// Send the diff even if it seems to contain secrets.
    #[arg(long)]
    pub no_secret_check: bool,

    /// Run as if started in PATH.
    #[arg(short = 'C', value_name = "PATH")]
    pub directory: Option<PathBuf>,

    /// Show the provider commands and timings.
    #[arg(short, long)]
    pub verbose: bool,
}

impl PrArgs {
    /// The shared settings, in the shape the config resolver takes. `top` holds the flags
    /// given before `pr` (as in `smith -C repo pr`); flags after `pr` win.
    pub fn generate_args(&self, top: &GenerateArgs) -> GenerateArgs {
        GenerateArgs {
            provider: self.provider.or(top.provider),
            model: self.model.clone().or_else(|| top.model.clone()),
            scope: None,
            all: false,
            style: self.style.or(top.style),
            hint: self.hint.clone().or_else(|| top.hint.clone()),
            yes: self.yes || top.yes,
            dry_run: self.dry_run || top.dry_run,
            json: self.json || top.json,
            force: false,
            no_secret_check: self.no_secret_check || top.no_secret_check,
            directory: self.directory.clone().or_else(|| top.directory.clone()),
            verbose: self.verbose || top.verbose,
        }
    }
}

#[derive(Debug, clap::Args)]
pub struct GenerateArgs {
    /// Which CLI to call [default: auto].
    #[arg(short, long, value_enum)]
    pub provider: Option<ProviderChoice>,

    /// Model name passed through to the provider.
    #[arg(short, long)]
    pub model: Option<String>,

    /// Which changes to describe [default: auto].
    #[arg(long, value_enum)]
    pub scope: Option<Scope>,

    /// Stage everything before committing.
    #[arg(short, long)]
    pub all: bool,

    /// Commit message style [default: conventional].
    #[arg(long, value_enum)]
    pub style: Option<Style>,

    /// Extra context for the first draft.
    #[arg(long)]
    pub hint: Option<String>,

    /// Commit the first draft without asking.
    #[arg(short, long)]
    pub yes: bool,

    /// Print the message, never commit.
    #[arg(long)]
    pub dry_run: bool,

    /// Print the result as JSON (for scripts).
    #[arg(long)]
    pub json: bool,

    /// Run even when a merge, rebase, cherry-pick or revert is in progress.
    #[arg(long)]
    pub force: bool,

    /// Send the diff even if it seems to contain secrets.
    #[arg(long)]
    pub no_secret_check: bool,

    /// Run as if started in PATH.
    #[arg(short = 'C', value_name = "PATH")]
    pub directory: Option<PathBuf>,

    /// Show the provider commands and timings.
    #[arg(short, long)]
    pub verbose: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderChoice {
    Auto,
    Claude,
    Codex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Auto,
    Staged,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// `type(scope): subject`
    Conventional,
    /// Only a subject and a body.
    Plain,
    /// Match the repository's last 20 commits.
    Repo,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn defaults() {
        let cli = Cli::parse_from(["smith"]);
        assert!(cli.command.is_none());
        // Unset flags stay None so the config file and environment can fill them in.
        assert_eq!(cli.generate.provider, None);
        assert_eq!(cli.generate.scope, None);
        assert_eq!(cli.generate.style, None);
        let cli = Cli::parse_from(["smith", "-p", "codex", "--style", "plain"]);
        assert_eq!(cli.generate.provider, Some(ProviderChoice::Codex));
        assert_eq!(cli.generate.style, Some(Style::Plain));
    }

    #[test]
    fn subcommands() {
        let cli = Cli::parse_from(["smith", "doctor"]);
        assert!(matches!(cli.command, Some(Command::Doctor)));
        let cli = Cli::parse_from(["smith", "config"]);
        assert!(matches!(cli.command, Some(Command::Config)));
    }

    #[test]
    fn hook_subcommands() {
        let cli = Cli::parse_from(["smith", "hook", "install"]);
        assert!(matches!(
            cli.command,
            Some(Command::Hook(HookCommand::Install { edit: false }))
        ));
        let cli = Cli::parse_from([
            "smith",
            "hook",
            "run",
            ".git/COMMIT_EDITMSG",
            "commit",
            "HEAD",
        ]);
        let Some(Command::Hook(HookCommand::Run(args))) = cli.command else {
            panic!("not hook run");
        };
        assert_eq!(args.source.as_deref(), Some("commit"));
    }

    #[test]
    fn pr_subcommand() {
        let cli = Cli::parse_from([
            "smith", "-C", "repo", "-p", "claude", "pr", "--base", "develop", "-p", "codex",
            "--draft",
        ]);
        let Some(Command::Pr(args)) = &cli.command else {
            panic!("not pr");
        };
        assert_eq!(args.base.as_deref(), Some("develop"));
        assert!(args.draft);
        let g = args.generate_args(&cli.generate);
        assert_eq!(g.provider, Some(ProviderChoice::Codex));
        assert_eq!(g.directory, Some(PathBuf::from("repo")));
        assert_eq!(g.scope, None);
    }

    #[test]
    fn explain_subcommand() {
        let cli = Cli::parse_from([
            "smith", "-C", "repo", "--scope", "all", "explain", "-p", "codex", "--json",
        ]);
        let Some(Command::Explain(args)) = &cli.command else {
            panic!("not explain");
        };
        let g = args.generate_args(&cli.generate);
        assert_eq!(g.provider, Some(ProviderChoice::Codex));
        assert_eq!(g.scope, Some(Scope::All));
        assert_eq!(g.directory, Some(PathBuf::from("repo")));
        assert!(g.json);
        assert!(!g.yes);
        let cli = Cli::parse_from(["smith", "explain", "--scope", "staged"]);
        let Some(Command::Explain(args)) = &cli.command else {
            panic!("not explain");
        };
        assert_eq!(args.scope, Some(Scope::Staged));
    }

    #[test]
    fn ignore_subcommand() {
        let cli = Cli::parse_from(["smith", "ignore", "build/", "*.log", "--dry-run"]);
        let Some(Command::Ignore(args)) = &cli.command else {
            panic!("not ignore");
        };
        assert_eq!(args.patterns, ["build/", "*.log"]);
        assert!(args.dry_run);
        assert!(Cli::try_parse_from(["smith", "ignore"]).is_err());
    }
}
