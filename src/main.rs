use std::path::{Path, PathBuf};
use std::process::ExitCode as StdExitCode;
use std::time::Duration;

use clap::Parser;
use commitsmith::cli::{
    Cli, Command, ExplainArgs, GenerateArgs, HookCommand, HookRunArgs, IgnoreArgs, PrArgs, Scope,
    Style,
};
use commitsmith::config::{Config, Layers};
use commitsmith::convention::{Convention, HISTORY};
use commitsmith::doctor;
use commitsmith::error::{Error, ExitCode};
use commitsmith::explain::{self, Explanation};
use commitsmith::git::commit::Committed;
use commitsmith::git::{self, Changes, CollectOptions, Repo};
use commitsmith::hook::{self, Installed};
use commitsmith::ignore::{self, Action};
use commitsmith::message::{self, CommitMessage};
use commitsmith::pr::{self, PrDescription};
use commitsmith::process;
use commitsmith::prompt::{self, PromptInput, Revision};
use commitsmith::provider::{self, GenerateRequest, Provider};
use commitsmith::secrets;
use commitsmith::ui::paint::{self, Paint};
use commitsmith::ui::review::{self, Outcome};
use commitsmith::ui::{self, TermUi};

fn main() -> StdExitCode {
    paint::init();
    let cli = Cli::parse();

    let result = match cli.command {
        Some(Command::Doctor) => run_doctor(),
        Some(Command::Config) => run_config(&cli.generate),
        Some(Command::Explain(ref args)) => run_explain(args, &cli.generate),
        Some(Command::Pr(ref args)) => run_pr(args, &cli.generate),
        Some(Command::Ignore(ref args)) => run_ignore(args, &cli.generate),
        Some(Command::Hook(HookCommand::Install { edit })) => run_hook_install(edit, &cli.generate),
        Some(Command::Hook(HookCommand::Uninstall)) => run_hook_uninstall(&cli.generate),
        Some(Command::Hook(HookCommand::Run(ref args))) => run_hook(args, &cli.generate),
        None => run_generate(&cli.generate),
    };

    match result {
        Ok(code) => code.into(),
        Err(e) => {
            eprintln!("{} {e}", Paint::stderr().error_prefix());
            e.exit_code().into()
        }
    }
}

fn run_doctor() -> Result<ExitCode, Error> {
    let report = doctor::run();
    print!("{}", report.render(Paint::stdout()));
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
    print!("{}", config.render(&locations, Paint::stdout()));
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

    let (convention, recent) = conventions(&repo, config.style.value)?;

    // Status goes to stderr; stdout is kept for the message itself.
    let paint = Paint::stderr();
    eprintln!("{}Repo: {}", paint.check(), paint.repo(&repo));
    eprintln!("{}Changes: {}", paint.check(), paint.summary(&changes));
    show_convention(&convention, config.style.value);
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
    let ctx = DraftContext {
        args,
        config: &config,
        repo: &repo,
        changes: &changes,
        convention: &convention,
        recent: &recent,
        provider: provider.as_ref(),
    };

    let first = ctx.draft(&[], &format!("Asking {}…", provider.name()))?;
    let text = first.render(&convention);

    if args.dry_run {
        print_result(args, provider.name(), &text, Some(&first), None);
        return Ok(ExitCode::Ok);
    }

    if args.yes {
        if !args.json {
            ui::show_draft(&text);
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
            Ok(ctx.draft(history, &status)?.render(&convention))
        },
    )?;
    match outcome {
        Outcome::Commit(message) => {
            let committed = commit(&repo, &changes, &message)?;
            report_commit(&committed);
            Ok(ExitCode::Ok)
        }
        Outcome::Print(message) => {
            print!("{}", Paint::stdout_result().message(&message));
            Ok(ExitCode::Ok)
        }
        Outcome::Quit => Err(Error::Cancelled),
    }
}

/// `smith explain`: explain the uncommitted changes in plain words. Read-only: nothing is
/// staged or committed, so it also works during a merge or rebase.
/// `top` holds the flags given before `explain`.
fn run_explain(explain_args: &ExplainArgs, top: &GenerateArgs) -> Result<ExitCode, Error> {
    let args = explain_args.generate_args(top);
    let repo = Repo::discover(&start_dir(&args)?)?;
    let (layers, _) = Layers::load(Some(&repo.root))?;
    let config = Config::resolve(&layers, &args)?;
    let changes = match git::changes::collect(
        &repo,
        &CollectOptions {
            scope: config.scope.value,
            stage_all: false,
            max_file_bytes: config.max_file_bytes.value,
            max_diff_bytes: config.max_diff_bytes.value,
            exclude: config.exclude.value.clone(),
        },
    ) {
        Err(Error::NothingToCommit(m)) if m == "there are no changes to commit" => {
            return Err(Error::NothingToCommit(
                "there are no uncommitted changes to explain".into(),
            ));
        }
        other => other?,
    };

    let paint = Paint::stderr();
    eprintln!("{}Repo: {}", paint.check(), paint.repo(&repo));
    eprintln!("{}Changes: {}", paint.check(), paint.summary(&changes));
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

    let interactive = !args.json && ui::is_interactive();
    if interactive {
        ui::install_ctrlc_handler();
    }
    let provider = provider::select(config.provider.value)?;
    if config.secret_check.value {
        check_secrets(&changes, provider.name(), interactive)?;
    }

    let prompt = explain::build_prompt(&explain::PromptInput {
        repo: &repo,
        changes: &changes,
        hint: args.hint.as_deref(),
        language: &config.language.value,
    });
    let spinner = ui::Spinner::start(&format!("Asking {}…", provider.name()), !args.verbose);
    let generated = provider::generate_validated(
        provider.as_ref(),
        GenerateRequest {
            repo_root: &repo.root,
            system: explain::SYSTEM,
            prompt,
            schema: explain::schema(),
            model: config.model.value.as_deref(),
            timeout: Duration::from_secs(config.timeout_secs.value),
            verbose: args.verbose,
        },
        explain::from_json,
    );
    spinner.finish();
    let generated = generated?;
    if args.verbose {
        for d in &generated.details {
            eprintln!("{d}");
        }
    }
    print_explanation(&args, provider.name(), &changes, &generated.message);
    Ok(ExitCode::Ok)
}

/// The explanation on stdout, or JSON with `--json`. Status stays on stderr.
fn print_explanation(args: &GenerateArgs, provider: &str, changes: &Changes, e: &Explanation) {
    if args.json {
        let out = serde_json::json!({
            "summary": e.summary,
            "points": e.points,
            "text": e.render(),
            "provider": provider,
            "files": changes.files.len(),
        });
        println!("{out:#}");
    } else {
        eprintln!();
        print!("{}", e.render());
    }
}

/// `smith pr`: describe the branch's commits as a pull request, review it, and optionally
/// create it with gh.
/// `top` holds the flags given before `pr`.
fn run_pr(pr_args: &PrArgs, top: &GenerateArgs) -> Result<ExitCode, Error> {
    let args = pr_args.generate_args(top);
    let repo = Repo::discover(&start_dir(&args)?)?;
    let (layers, _) = Layers::load(Some(&repo.root))?;
    let config = Config::resolve(&layers, &args)?;
    let base = git::branch::find_base(&repo, pr_args.base.as_deref())?;
    let commits = git::branch::commits(&repo, &base.merge_base)?;
    if commits.is_empty() {
        return Err(Error::NothingToCommit(format!(
            "the branch has no commits that aren't on {}",
            base.name
        )));
    }
    let changes = git::changes::collect_range(
        &repo,
        &base.merge_base,
        &CollectOptions {
            max_file_bytes: config.max_file_bytes.value,
            max_diff_bytes: config.max_diff_bytes.value,
            exclude: config.exclude.value.clone(),
            ..CollectOptions::default()
        },
    )?;
    let template = pr::find_template(&repo.root);
    let (convention, _) = conventions(&repo, config.style.value)?;

    let paint = Paint::stderr();
    eprintln!("{}Repo: {}", paint.check(), paint.repo(&repo));
    let n = commits.len();
    eprintln!(
        "{}Into {}: {n} commit{}, {}",
        paint.check(),
        paint.magenta(&base.name),
        if n == 1 { "" } else { "s" },
        paint.summary(&changes)
    );
    show_convention(&convention, config.style.value);
    if git::branch::has_uncommitted(&repo)? {
        eprintln!(
            "{}Uncommitted changes are not part of the pull request.",
            paint.warn()
        );
    }
    if let Some((path, _)) = &template {
        eprintln!("{}Template: {}", paint.check(), paint.cyan(path.display()));
    }
    if args.verbose {
        for c in &commits {
            eprintln!("  {} {}", paint.yellow(&c.hash), c.subject);
        }
        eprint!("\n{}", changes.overview());
        if changes.truncated {
            eprintln!("(diff cut to fit the size budget)");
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
    let gh = process::locate("gh");
    // gh takes a branch name, not a remote-tracking ref; without --base it picks the default.
    let gh_base = pr_args
        .base
        .as_ref()
        .map(|_| git::branch::branch_on_remote(&repo, &base.name));

    let draft = |revisions: &[prompt::Revision], status: &str| -> Result<PrDescription, Error> {
        let prompt = pr::build_prompt(&pr::PromptInput {
            repo: &repo,
            base: &base.name,
            commits: &commits,
            changes: &changes,
            convention: &convention,
            hint: args.hint.as_deref(),
            language: &config.language.value,
            template: template.as_ref().map(|(_, t)| t.as_str()),
            revisions,
        });
        let spinner = ui::Spinner::start(status, !args.verbose);
        let generated = provider::generate_validated(
            provider.as_ref(),
            GenerateRequest {
                repo_root: &repo.root,
                system: pr::SYSTEM,
                prompt,
                schema: pr::schema(),
                model: config.model.value.as_deref(),
                timeout: Duration::from_secs(config.timeout_secs.value),
                verbose: args.verbose,
            },
            pr::from_json,
        );
        spinner.finish();
        let generated = generated?;
        if args.verbose {
            for d in &generated.details {
                eprintln!("{d}");
            }
        }
        Ok(generated.message)
    };
    let create = |d: &PrDescription| -> Result<String, Error> {
        let gh = gh.as_deref().ok_or_else(|| {
            Error::Usage(format!(
                "gh was not found on PATH; install the GitHub CLI from {}, or use --dry-run to print the description",
                pr::GH_INSTALL
            ))
        })?;
        pr::create_with_gh(gh, &repo, d, gh_base.as_deref(), pr_args.draft)
    };
    let report = PrReport {
        json: args.json,
        provider: provider.name(),
        base: &base.name,
        commits: n,
    };

    let first = draft(&[], &format!("Asking {}…", provider.name()))?;

    if args.dry_run {
        report.print(&first, None);
        return Ok(ExitCode::Ok);
    }
    if args.yes {
        if !args.json {
            ui::show_draft(&first.render());
        }
        let url = create(&first)?;
        report.print(&first, Some(&url));
        return Ok(ExitCode::Ok);
    }
    if !interactive {
        report.print(&first, None);
        eprintln!(
            "\nNo pull request was created: smith only asks in a terminal. Run `smith pr --yes` to create it with gh without asking."
        );
        return Ok(ExitCode::Ok);
    }

    let mut term = TermUi::for_pr(&repo, gh.is_some());
    let outcome = review::run(&mut term, first.render(), false, |history| {
        let status = format!("Revising with {}…", provider.name());
        Ok(draft(history, &status)?.render())
    })?;
    match outcome {
        Outcome::Commit(text) => {
            let d = PrDescription::parse(&text)
                .ok_or_else(|| Error::Usage("the description is empty".into()))?;
            let url = create(&d)?;
            report.print(&d, Some(&url));
            Ok(ExitCode::Ok)
        }
        Outcome::Print(text) => {
            print!("{}", Paint::stdout_result().message(&text));
            Ok(ExitCode::Ok)
        }
        Outcome::Quit => Err(Error::Cancelled),
    }
}

/// `smith ignore`: add patterns to the top `.gitignore`, only when something matches them.
/// `top` holds the flags given before `ignore`.
fn run_ignore(args: &IgnoreArgs, top: &GenerateArgs) -> Result<ExitCode, Error> {
    let start = match args.directory.clone().or_else(|| top.directory.clone()) {
        Some(dir) => dir,
        None => std::env::current_dir()
            .map_err(|e| Error::Usage(format!("can't read the current directory: {e}")))?,
    };
    let dry_run = args.dry_run || top.dry_run;
    let repo = Repo::discover(&start)?;
    let plans = ignore::plan(&repo, &start, &args.patterns)?;
    if !dry_run {
        ignore::apply(&repo, &plans)?;
    }
    let paint = Paint::stderr();
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });

    for plan in &plans {
        let line = paint.cyan(&plan.line);
        let n = plan.matches.len();
        match &plan.action {
            Action::Listed { line: at } => eprintln!(
                "{}{line} is already in {} (line {at}); nothing to add.",
                paint.check(),
                ignore::FILE
            ),
            Action::Covered => {
                let rules: Vec<String> =
                    plan.covering_rules().iter().map(|r| r.describe()).collect();
                let what = if n == 1 {
                    "the 1 path it matches is".to_string()
                } else {
                    format!("all {n} paths it matches are")
                };
                eprintln!(
                    "{}{line}: nothing to add, {what} already ignored by {}.",
                    paint.check(),
                    rules.join(", ")
                );
            }
            Action::Add => {
                let verb = if dry_run { "Would add" } else { "Added" };
                eprintln!(
                    "{}{verb} {line} to {} (matches {})",
                    paint.check(),
                    ignore::FILE,
                    count(n, "path")
                );
                let covered = plan.matches.iter().filter(|m| m.covered()).count();
                if covered > 0 {
                    let rules: Vec<String> =
                        plan.covering_rules().iter().map(|r| r.describe()).collect();
                    eprintln!(
                        "  {covered} of them {} already ignored by {}.",
                        if covered == 1 { "was" } else { "were" },
                        rules.join(", ")
                    );
                }
                let kept: Vec<_> = plan.matches.iter().filter(|m| m.kept()).collect();
                if let Some(first) = kept.first() {
                    let rule = first
                        .rule
                        .as_ref()
                        .map(|r| r.describe())
                        .unwrap_or_default();
                    eprintln!(
                        "{}{} un-ignored by {rule}; the new line comes after it, so {} ignored.",
                        paint.warn(),
                        if kept.len() == 1 {
                            format!("{} is", first.display())
                        } else {
                            format!("{} paths are", kept.len())
                        },
                        if kept.len() == 1 {
                            "it will be"
                        } else {
                            "they will be"
                        },
                    );
                }
            }
        }
        let tracked = plan.tracked();
        if !tracked.is_empty() {
            let shown: Vec<String> = tracked.iter().take(3).map(|m| m.display()).collect();
            let more = if tracked.len() > 3 { " …" } else { "" };
            eprintln!(
                "{}{} tracked by git, and ignoring doesn't untrack. To stop tracking: git rm -r --cached -- {}{more}",
                paint.warn(),
                if tracked.len() == 1 {
                    "1 matching file is".to_string()
                } else {
                    format!("{} matching files are", tracked.len())
                },
                shown.join(" ")
            );
        }
    }

    if dry_run {
        eprintln!("Dry run: {} was not changed.", ignore::FILE);
    }
    Ok(ExitCode::Ok)
}

fn run_hook_install(edit: bool, args: &GenerateArgs) -> Result<ExitCode, Error> {
    let repo = Repo::discover(&start_dir(args)?)?;
    let paint = Paint::stderr();
    match hook::install(&repo, edit)? {
        Installed::New(path) => {
            eprintln!("{}Installed {}", paint.check(), paint.cyan(path.display()))
        }
        Installed::Already(path) => eprintln!(
            "{}Already installed: {}",
            paint.check(),
            paint.cyan(path.display())
        ),
    }
    let effect = if edit {
        "opens your editor with a drafted message"
    } else {
        "drafts the message and commits with it, without opening your editor"
    };
    eprintln!("A plain `git commit` here now {effect}. `smith hook uninstall` turns this off.");
    if !edit && std::env::var_os("GIT_EDITOR").is_some() {
        eprintln!(
            "{}GIT_EDITOR is set and overrides the repository's settings, so your editor will still open.",
            paint.warn()
        );
    }
    if process::locate("smith").is_none() {
        eprintln!(
            "{}smith is not on your PATH, so the hook can't find it yet.",
            paint.warn()
        );
    }
    Ok(ExitCode::Ok)
}

fn run_hook_uninstall(args: &GenerateArgs) -> Result<ExitCode, Error> {
    let repo = Repo::discover(&start_dir(args)?)?;
    let paint = Paint::stderr();
    match hook::uninstall(&repo)? {
        Some(path) => eprintln!("{}Removed {}", paint.check(), paint.cyan(path.display())),
        None => eprintln!("{}The hook is not installed.", paint.check()),
    }
    Ok(ExitCode::Ok)
}

/// `smith hook run`, called by git. A failing hook would stop the commit, so problems are only
/// reported and the editor opens with git's usual empty message.
fn run_hook(hook_args: &HookRunArgs, args: &GenerateArgs) -> Result<ExitCode, Error> {
    // Left behind when another editor was used.
    let _ = std::fs::remove_file(hook::draft_path(&hook_args.file));
    if !hook::wants_draft(hook_args.source.as_deref()) {
        return Ok(ExitCode::Ok);
    }
    if let Err(e) = draft_into(&hook_args.file, args) {
        eprintln!("{} no drafted message: {e}", Paint::stderr().error_prefix());
    }
    Ok(ExitCode::Ok)
}

/// Write a draft for the staged changes into git's message file, if it has no message yet.
fn draft_into(file: &Path, args: &GenerateArgs) -> Result<(), Error> {
    let io = |e: std::io::Error| Error::Other(anyhow::anyhow!("{}: {e}", file.display()));
    let repo = Repo::discover(&start_dir(args)?)?;
    if repo.operation_in_progress().is_some() {
        return Ok(());
    }
    let before = std::fs::read(file).map_err(io)?;
    let comment = hook::comment_prefix(&repo);
    if hook::has_text(&before, &comment) {
        return Ok(());
    }
    let (layers, _) = Layers::load(Some(&repo.root))?;
    let config = Config::resolve(&layers, args)?;
    let collected = git::changes::collect(
        &repo,
        &CollectOptions {
            // Whatever `scope` says, git commits what is in the index it gave the hook.
            scope: Scope::Staged,
            stage_all: false,
            max_file_bytes: config.max_file_bytes.value,
            max_diff_bytes: config.max_diff_bytes.value,
            exclude: config.exclude.value.clone(),
        },
    );
    let changes = match collected {
        Ok(c) => c,
        // `git commit --allow-empty`.
        Err(Error::NothingToCommit(_)) => return Ok(()),
        Err(e) => return Err(e),
    };
    if config.secret_check.value && report_secrets(&changes) {
        return Err(Error::Usage(
            "the diff was not sent. If these aren't secrets, use `smith --no-secret-check` for this commit, or `exclude` or `secret_check` in the config".into(),
        ));
    }

    let (convention, recent) = conventions(&repo, config.style.value)?;
    let provider = provider::select(config.provider.value)?;
    ui::install_ctrlc_handler();
    let ctx = DraftContext {
        args,
        config: &config,
        repo: &repo,
        changes: &changes,
        convention: &convention,
        recent: &recent,
        provider: provider.as_ref(),
    };
    let status = format!("Drafting a commit message with {}…", provider.name());
    let text = ctx.draft(&[], &status)?.render(&convention);
    let mut contents = hook::insert(&before, &text, &comment, provider.name());
    if hook::commits_draft(&repo) {
        contents = hook::message_only(&contents, &comment);
        ui::show_draft(&String::from_utf8_lossy(&contents));
        // If this fails, the editor opens with the draft.
        let _ = std::fs::write(hook::draft_path(file), &contents);
    }
    std::fs::write(file, contents).map_err(io)
}

/// How `smith pr` prints its result.
struct PrReport<'a> {
    json: bool,
    provider: &'a str,
    base: &'a str,
    commits: usize,
}

impl PrReport<'_> {
    /// The description on stdout (or JSON with `--json`); with `url`, the new pull
    /// request's address instead.
    fn print(&self, d: &PrDescription, url: Option<&str>) {
        if self.json {
            let out = serde_json::json!({
                "title": d.title,
                "body": d.body,
                "provider": self.provider,
                "base": self.base,
                "commits": self.commits,
                "created": url.is_some(),
                "url": url,
            });
            println!("{out:#}");
        } else if let Some(url) = url {
            eprintln!("{}Created the pull request.", Paint::stderr().check());
            if !url.is_empty() {
                println!("{}", Paint::stdout_result().cyan(url));
            }
        } else {
            eprintln!();
            print!("{}", Paint::stdout_result().message(&d.render()));
        }
    }
}

/// What every draft is built from.
struct DraftContext<'a> {
    args: &'a GenerateArgs,
    config: &'a Config,
    repo: &'a Repo,
    changes: &'a Changes,
    convention: &'a Convention,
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
            convention: self.convention,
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
                system: prompt::SYSTEM,
                prompt,
                schema: message::schema(self.convention.issue.is_some()),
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
        let mut message = generated.message;
        let sources: Vec<&str> = [self.repo.branch.as_deref(), self.args.hint.as_deref()]
            .into_iter()
            .flatten()
            .chain(revisions.iter().map(|r| r.feedback.as_str()))
            .collect();
        message.check_issue(self.convention.issue.as_ref(), &sources);
        Ok(message)
    }
}

/// The conventions to write in and the recent commit subjects. The history is read only with
/// `style = "repo"`.
fn conventions(repo: &Repo, style: Style) -> Result<(Convention, Vec<String>), Error> {
    if style != Style::Repo {
        return Ok((Convention::preset(style), Vec::new()));
    }
    let history = repo.recent_commits(HISTORY)?;
    let convention = Convention::learn(&history);
    Ok((convention, history.into_iter().map(|c| c.subject).collect()))
}

/// Say which style was learned from the history.
fn show_convention(convention: &Convention, style: Style) {
    if style != Style::Repo {
        return;
    }
    let paint = Paint::stderr();
    if convention.commits > 0 {
        eprintln!("{}Style: {}", paint.check(), convention.describe());
    } else {
        eprintln!(
            "{}Style: Conventional Commits (too few commits to learn from)",
            paint.check()
        );
    }
}

/// Stop before sending a diff that seems to contain secrets, unless the user says so.
fn check_secrets(changes: &Changes, provider: &str, interactive: bool) -> Result<(), Error> {
    if !report_secrets(changes) {
        return Ok(());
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

/// List what looks like secrets in the changes. False when there is nothing.
fn report_secrets(changes: &Changes) -> bool {
    let findings = secrets::scan(changes);
    if findings.is_empty() {
        return false;
    }
    let paint = Paint::stderr();
    eprintln!(
        "{}{}",
        paint.warn(),
        paint.bold("The changes seem to contain secrets:")
    );
    for f in findings.iter().take(10) {
        eprintln!("  {f}");
    }
    if findings.len() > 10 {
        eprintln!("  ...and {} more", findings.len() - 10);
    }
    true
}

/// Stage everything if the described changes need it, then commit.
fn commit(repo: &Repo, changes: &Changes, message: &str) -> Result<Committed, Error> {
    if changes.needs_staging {
        git::commit::stage_all(repo)?;
    }
    git::commit::commit(repo, message)
}

fn report_commit(committed: &Committed) {
    let paint = Paint::stderr();
    eprintln!(
        "{}Committed {}.",
        paint.check(),
        paint.yellow(&committed.hash)
    );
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
        report_commit(c);
    } else {
        eprintln!();
        print!("{}", Paint::stdout_result().message(text));
    }
}
