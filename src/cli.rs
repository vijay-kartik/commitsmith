use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};

/// Generate a commit message for your uncommitted changes, review it, and commit.
#[derive(Debug, Parser)]
#[command(name = "smith", version, about, long_about = None)]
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
    Conventional,
    Plain,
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
}
