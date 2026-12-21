use std::process::ExitCode as StdExitCode;

use clap::Parser;
use commitsmith::cli::{Cli, Command, GenerateArgs};
use commitsmith::doctor;
use commitsmith::error::{Error, ExitCode};
use commitsmith::git::{self, CollectOptions, Repo};

fn main() -> StdExitCode {
    let cli = Cli::parse();

    let result = match cli.command {
        Some(Command::Doctor) => run_doctor(),
        None => run_generate(&cli.generate),
    };

    match result {
        Ok(code) => code.into(),
        Err(e) => {
            eprintln!("smith: {e}");
            e.exit_code().into()
        }
    }
}

fn run_doctor() -> Result<ExitCode, Error> {
    let report = doctor::run();
    print!("{}", report.render());
    if report.healthy() {
        Ok(ExitCode::Ok)
    } else {
        Err(Error::ProviderUnavailable(
            "some required tools are missing".into(),
        ))
    }
}

fn run_generate(args: &GenerateArgs) -> Result<ExitCode, Error> {
    let start = match &args.directory {
        Some(dir) => dir.clone(),
        None => std::env::current_dir()
            .map_err(|e| Error::Usage(format!("can't read the current directory: {e}")))?,
    };
    let repo = Repo::discover(&start)?;
    repo.ensure_no_operation(args.force)?;
    let changes = git::changes::collect(
        &repo,
        &CollectOptions {
            scope: args.scope,
            stage_all: args.all,
            ..CollectOptions::default()
        },
    )?;

    // Status goes to stderr; stdout is kept for the message itself.
    eprintln!("Repo: {}", repo.describe());
    eprintln!("Changes: {}", changes.summary());
    if args.verbose {
        eprint!("\n{}", changes.overview());
        if changes.truncated {
            eprintln!("(diff cut to fit the size budget)");
        }
        eprint!("\n{}", changes.diff);
    }

    Err(Error::NotImplemented(
        "message generation isn't built yet (milestone M2); use -v to see the collected diff",
    ))
}
