use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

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
}

#[derive(Debug, clap::Args)]
pub struct GenerateArgs {
    /// Which CLI to call.
    #[arg(short, long, value_enum, default_value_t = ProviderChoice::Auto)]
    pub provider: ProviderChoice,

    /// Model name passed through to the provider.
    #[arg(short, long)]
    pub model: Option<String>,

    /// Which changes to describe.
    #[arg(long, value_enum, default_value_t = Scope::Auto)]
    pub scope: Scope,

    /// Stage everything before committing.
    #[arg(short, long)]
    pub all: bool,

    /// Commit message style.
    #[arg(long, value_enum, default_value_t = Style::Conventional)]
    pub style: Style,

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

    /// Run as if started in PATH.
    #[arg(short = 'C', value_name = "PATH")]
    pub directory: Option<PathBuf>,

    /// Show the provider commands and timings.
    #[arg(short, long)]
    pub verbose: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ProviderChoice {
    Auto,
    Claude,
    Codex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Scope {
    Auto,
    Staged,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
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
        assert_eq!(cli.generate.provider, ProviderChoice::Auto);
        assert_eq!(cli.generate.scope, Scope::Auto);
        assert_eq!(cli.generate.style, Style::Conventional);
    }

    #[test]
    fn doctor_subcommand() {
        let cli = Cli::parse_from(["smith", "doctor"]);
        assert!(matches!(cli.command, Some(Command::Doctor)));
    }
}
