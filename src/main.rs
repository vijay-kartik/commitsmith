use std::process::ExitCode as StdExitCode;

use clap::Parser;
use commitsmith::cli::{Cli, Command, GenerateArgs};
use commitsmith::doctor;
use commitsmith::error::{Error, ExitCode};
use commitsmith::git::{self, CollectOptions, Repo};
use commitsmith::message;
use commitsmith::prompt::{self, PromptInput};
use commitsmith::provider::{self, GenerateRequest};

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
        if !changes.diff.ends_with('\n') {
            eprintln!();
        }
        eprintln!();
    }

    let provider = provider::select(args.provider)?;
    let recent = repo.recent_subjects(5)?;
    let prompt = prompt::build(&PromptInput {
        repo: &repo,
        changes: &changes,
        recent_subjects: &recent,
        style: args.style,
        hint: args.hint.as_deref(),
        revisions: &[],
    });
    eprintln!("Asking {}…", provider.name());
    let generated = provider::generate_message(
        provider.as_ref(),
        GenerateRequest {
            repo_root: &repo.root,
            prompt,
            schema: message::schema(),
            model: args.model.as_deref(),
            timeout: provider::DEFAULT_TIMEOUT,
            verbose: args.verbose,
        },
    )?;
    if args.verbose {
        for d in &generated.details {
            eprintln!("{d}");
        }
    }

    let text = generated.message.render(args.style);
    if args.json {
        let out = serde_json::json!({
            "message": text,
            "provider": provider.name(),
            "fields": generated.message,
        });
        println!("{out:#}");
    } else {
        eprintln!();
        print!("{text}");
    }

    if !args.dry_run {
        // The review loop and `git commit` arrive in milestone M3.
        eprintln!(
            "\nNothing was committed: committing arrives in milestone M3. Use `git commit -F -` to commit this message."
        );
    }
    Ok(ExitCode::Ok)
}
