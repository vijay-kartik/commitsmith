use std::process::ExitCode as StdExitCode;

use clap::Parser;
use commitsmith::cli::{Cli, Command, GenerateArgs};
use commitsmith::doctor;
use commitsmith::error::{Error, ExitCode};
use commitsmith::git::commit::Committed;
use commitsmith::git::{self, Changes, CollectOptions, Repo};
use commitsmith::message::{self, CommitMessage};
use commitsmith::prompt::{self, PromptInput, Revision};
use commitsmith::provider::{self, GenerateRequest, Provider};
use commitsmith::ui::review::{self, Outcome};
use commitsmith::ui::{self, TermUi};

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
    let ctx = DraftContext {
        args,
        repo: &repo,
        changes: &changes,
        recent: &recent,
        provider: provider.as_ref(),
    };

    eprintln!("Asking {}…", provider.name());
    let first = ctx.draft(&[])?;
    let text = first.render(args.style);

    if args.dry_run {
        print_result(args, provider.name(), &text, Some(&first), None);
        return Ok(ExitCode::Ok);
    }

    if args.yes {
        if !args.json {
            eprintln!("\n{}\n", ui::indent(&text));
        }
        let committed = commit(&repo, &changes, &text)?;
        print_result(args, provider.name(), &text, Some(&first), Some(&committed));
        return Ok(ExitCode::Ok);
    }

    if args.json || !ui::is_interactive() {
        print_result(args, provider.name(), &text, Some(&first), None);
        eprintln!(
            "\nNothing was committed: smith only asks before committing in a terminal. Run `smith --yes` to commit without asking."
        );
        return Ok(ExitCode::Ok);
    }

    ui::install_ctrlc_handler();
    let mut term = TermUi::new(&repo, changes.files.len());
    let outcome = review::run(
        &mut term,
        text,
        changes.needs_staging && !args.all,
        |history| {
            eprintln!("Revising with {}…", provider.name());
            Ok(ctx.draft(history)?.render(args.style))
        },
    )?;
    match outcome {
        Outcome::Commit(message) => {
            let committed = commit(&repo, &changes, &message)?;
            eprintln!("Committed {}.", committed.hash);
            Ok(ExitCode::Ok)
        }
        Outcome::Print(message) => {
            print!("{message}");
            Ok(ExitCode::Ok)
        }
        Outcome::Quit => Err(Error::Cancelled),
    }
}

/// What every draft is built from.
struct DraftContext<'a> {
    args: &'a GenerateArgs,
    repo: &'a Repo,
    changes: &'a Changes,
    recent: &'a [String],
    provider: &'a dyn Provider,
}

impl DraftContext<'_> {
    /// Ask the provider for a draft, given the earlier drafts and feedback.
    fn draft(&self, revisions: &[Revision]) -> Result<CommitMessage, Error> {
        let prompt = prompt::build(&PromptInput {
            repo: self.repo,
            changes: self.changes,
            recent_subjects: self.recent,
            style: self.args.style,
            hint: self.args.hint.as_deref(),
            revisions,
        });
        let generated = provider::generate_message(
            self.provider,
            GenerateRequest {
                repo_root: &self.repo.root,
                prompt,
                schema: message::schema(),
                model: self.args.model.as_deref(),
                timeout: provider::DEFAULT_TIMEOUT,
                verbose: self.args.verbose,
            },
        )?;
        if self.args.verbose {
            for d in &generated.details {
                eprintln!("{d}");
            }
        }
        Ok(generated.message)
    }
}

/// Stage everything if the described changes need it, then commit.
fn commit(repo: &Repo, changes: &Changes, message: &str) -> Result<Committed, Error> {
    if changes.needs_staging {
        git::commit::stage_all(repo)?;
    }
    git::commit::commit(repo, message)
}

/// Print the message on stdout (or JSON with `--json`). Status stays on stderr.
fn print_result(
    args: &GenerateArgs,
    provider: &str,
    text: &str,
    fields: Option<&CommitMessage>,
    committed: Option<&Committed>,
) {
    if args.json {
        let out = serde_json::json!({
            "message": text,
            "provider": provider,
            "fields": fields,
            "committed": committed.is_some(),
            "commit": committed.map(|c| c.hash.as_str()),
        });
        println!("{out:#}");
    } else if let Some(c) = committed {
        eprintln!("Committed {}.", c.hash);
    } else {
        eprintln!();
        print!("{text}");
    }
}
