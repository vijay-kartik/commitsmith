use std::path::PathBuf;
use std::process::ExitCode as StdExitCode;
use std::time::Duration;

use clap::Parser;
use commitsmith::cli::{Cli, Command, GenerateArgs};
use commitsmith::config::{Config, Layers};
use commitsmith::doctor;
use commitsmith::error::{Error, ExitCode};
use commitsmith::git::commit::Committed;
use commitsmith::git::{self, Changes, CollectOptions, Repo};
use commitsmith::message::{self, CommitMessage};
use commitsmith::prompt::{self, PromptInput, Revision};
use commitsmith::provider::{self, GenerateRequest, Provider};
use commitsmith::secrets;
use commitsmith::ui::review::{self, Outcome};
use commitsmith::ui::{self, TermUi};

fn main() -> StdExitCode {
    let cli = Cli::parse();

    let result = match cli.command {
        Some(Command::Doctor) => run_doctor(),
        Some(Command::Config) => run_config(&cli.generate),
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

fn start_dir(args: &GenerateArgs) -> Result<PathBuf, Error> {
    match &args.directory {
        Some(dir) => Ok(dir.clone()),
        None => std::env::current_dir()
            .map_err(|e| Error::Usage(format!("can't read the current directory: {e}"))),
    }
}

/// `smith config`: show the settings in effect. Works outside a repository too.
fn run_config(args: &GenerateArgs) -> Result<ExitCode, Error> {
    let repo = match Repo::discover(&start_dir(args)?) {
        Ok(r) => Some(r),
        Err(Error::NotARepo(_)) => None,
        Err(e) => return Err(e),
    };
    let (layers, locations) = Layers::load(repo.as_ref().map(|r| r.root.as_path()))?;
    let config = Config::resolve(&layers, args)?;
    print!("{}", config.render(&locations));
    Ok(ExitCode::Ok)
}

fn run_generate(args: &GenerateArgs) -> Result<ExitCode, Error> {
    let repo = Repo::discover(&start_dir(args)?)?;
    let (layers, _) = Layers::load(Some(&repo.root))?;
    let config = Config::resolve(&layers, args)?;
    repo.ensure_no_operation(args.force)?;
    let changes = git::changes::collect(
        &repo,
        &CollectOptions {
            scope: config.scope.value,
            stage_all: args.all,
            max_file_bytes: config.max_file_bytes.value,
            max_diff_bytes: config.max_diff_bytes.value,
            exclude: config.exclude.value.clone(),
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

    let interactive = !args.yes && !args.dry_run && !args.json && ui::is_interactive();
    if interactive {
        ui::install_ctrlc_handler();
    }

    let provider = provider::select(config.provider.value)?;
    if config.secret_check.value {
        check_secrets(&changes, provider.name(), interactive)?;
    }
    let recent = repo.recent_subjects(5)?;
    let style = config.style.value;
    let ctx = DraftContext {
        args,
        config: &config,
        repo: &repo,
        changes: &changes,
        recent: &recent,
        provider: provider.as_ref(),
    };

    let first = ctx.draft(&[], &format!("Asking {}…", provider.name()))?;
    let text = first.render(style);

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

    if !interactive {
        print_result(args, provider.name(), &text, Some(&first), None);
        eprintln!(
            "\nNothing was committed: smith only asks before committing in a terminal. Run `smith --yes` to commit without asking."
        );
        return Ok(ExitCode::Ok);
    }

    let mut term = TermUi::new(&repo, changes.files.len());
    let outcome = review::run(
        &mut term,
        text,
        changes.needs_staging && !args.all,
        |history| {
            let status = format!("Revising with {}…", provider.name());
            Ok(ctx.draft(history, &status)?.render(style))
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
    config: &'a Config,
    repo: &'a Repo,
    changes: &'a Changes,
    recent: &'a [String],
    provider: &'a dyn Provider,
}

impl DraftContext<'_> {
    /// Ask the provider for a draft, given the earlier drafts and feedback.
    /// `status` is shown next to a spinner while the provider works.
    fn draft(&self, revisions: &[Revision], status: &str) -> Result<CommitMessage, Error> {
        let config = self.config;
        let prompt = prompt::build(&PromptInput {
            repo: self.repo,
            changes: self.changes,
            recent_subjects: self.recent,
            style: config.style.value,
            hint: self.args.hint.as_deref(),
            language: &config.language.value,
            instructions: config.instructions.value.as_deref(),
            revisions,
        });
        // The spinner would garble --verbose output, so it only runs without it.
        let spinner = ui::Spinner::start(status, !self.args.verbose);
        let generated = provider::generate_message(
            self.provider,
            GenerateRequest {
                repo_root: &self.repo.root,
                prompt,
                schema: message::schema(),
                model: config.model.value.as_deref(),
                timeout: Duration::from_secs(config.timeout_secs.value),
                verbose: self.args.verbose,
            },
        );
        spinner.finish();
        let generated = generated?;
        if self.args.verbose {
            for d in &generated.details {
                eprintln!("{d}");
            }
        }
        Ok(generated.message)
    }
}

/// Stop before sending a diff that seems to contain secrets, unless the user says so.
fn check_secrets(changes: &Changes, provider: &str, interactive: bool) -> Result<(), Error> {
    let findings = secrets::scan(changes);
    if findings.is_empty() {
        return Ok(());
    }
    eprintln!("The changes seem to contain secrets:");
    for f in findings.iter().take(10) {
        eprintln!("  {f}");
    }
    if findings.len() > 10 {
        eprintln!("  ...and {} more", findings.len() - 10);
    }
    if interactive && ui::confirm(&format!("Send the diff to {provider} anyway?"), false)? {
        return Ok(());
    }
    if interactive {
        return Err(Error::Cancelled);
    }
    Err(Error::Usage(format!(
        "not sending the diff to {provider}. Remove the secrets, exclude the files (`exclude` in the config), or pass --no-secret-check"
    )))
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
