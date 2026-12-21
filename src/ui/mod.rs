//! The interactive side: the review menu, feedback prompt and editor.

pub mod editor;
pub mod paint;
pub mod review;

use std::io::IsTerminal;

use console::{Style, style};
use dialoguer::theme::ColorfulTheme;
use dialoguer::{Confirm, Input, Select};

use crate::error::Error;
use crate::git::Repo;
use paint::Paint;
use review::{Action, Purpose, Ui};

/// True when stdin, stdout and stderr are all terminals, so the menu can be shown.
pub fn is_interactive() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
}

/// Make Ctrl-C exit with code 130 and give the cursor back, even while a menu has hidden it.
pub fn install_ctrlc_handler() {
    let _ = ctrlc::set_handler(|| {
        let term = console::Term::stderr();
        let _ = term.show_cursor();
        let _ = term.write_line("");
        std::process::exit(crate::error::ExitCode::Cancelled as i32);
    });
}

/// Indent each line of `text` by two spaces, for showing a draft on the terminal.
pub fn indent(text: &str) -> String {
    text.lines()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("  {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// dialoguer's theme in smith's colors: a green `?`, and cyan for the active entry and for
/// what the user picked or typed.
fn theme() -> ColorfulTheme {
    let err = || Style::new().for_stderr();
    let sign = |s: &str| style(s.to_string()).for_stderr();
    ColorfulTheme {
        prompt_prefix: sign("?").green(),
        prompt_suffix: sign("›").dim(),
        success_suffix: sign("·").dim(),
        hint_style: err().dim(),
        values_style: err().cyan(),
        active_item_prefix: sign("❯").cyan().bold(),
        active_item_style: err().cyan().bold(),
        ..ColorfulTheme::default()
    }
}

/// Show a draft on stderr, indented and in color.
pub fn show_draft(draft: &str) {
    eprintln!("\n{}\n", indent(&Paint::stderr().message(draft)));
}

/// Ask a yes/no question on stderr.
pub fn confirm(question: &str, default: bool) -> Result<bool, Error> {
    Confirm::with_theme(&theme())
        .with_prompt(question)
        .default(default)
        .interact()
        .map_err(io_error)
}

/// A spinner on stderr while a provider works. Without a terminal on stderr it prints the
/// status once instead.
pub struct Spinner(Option<indicatif::ProgressBar>);

impl Spinner {
    pub fn start(status: &str, animate: bool) -> Spinner {
        if animate && std::io::stderr().is_terminal() {
            let bar = indicatif::ProgressBar::new_spinner().with_style(
                indicatif::ProgressStyle::with_template("{spinner:.cyan} {msg}")
                    .expect("valid template"),
            );
            bar.set_message(status.to_string());
            bar.enable_steady_tick(std::time::Duration::from_millis(100));
            Spinner(Some(bar))
        } else {
            eprintln!("{status}");
            Spinner(None)
        }
    }

    pub fn finish(self) {
        if let Some(bar) = self.0 {
            bar.finish_and_clear();
        }
    }
}

/// The real terminal, drawn on stderr with dialoguer.
pub struct TermUi<'a> {
    repo: &'a Repo,
    staged_files: usize,
    purpose: Purpose,
    theme: ColorfulTheme,
}

impl<'a> TermUi<'a> {
    /// `files` is how many files would be staged if the user agrees to stage everything.
    pub fn new(repo: &'a Repo, files: usize) -> Self {
        TermUi {
            repo,
            staged_files: files,
            purpose: Purpose::Commit,
            theme: theme(),
        }
    }

    /// The menu for a pull request description. `can_create` says whether gh is installed.
    pub fn for_pr(repo: &'a Repo, can_create: bool) -> Self {
        TermUi {
            repo,
            staged_files: 0,
            purpose: Purpose::PullRequest { can_create },
            theme: theme(),
        }
    }
}

fn io_error(e: dialoguer::Error) -> Error {
    let dialoguer::Error::IO(e) = e;
    if e.kind() == std::io::ErrorKind::Interrupted {
        Error::Cancelled
    } else {
        Error::Other(anyhow::anyhow!("terminal error: {e}"))
    }
}

impl Ui for TermUi<'_> {
    fn show_draft(&mut self, draft: &str) {
        show_draft(draft);
    }

    fn choose(&mut self) -> Result<Action, Error> {
        let menu = Action::menu(self.purpose);
        let labels: Vec<&str> = menu.iter().map(|a| a.label(self.purpose)).collect();
        let picked = Select::with_theme(&self.theme)
            .with_prompt("What next?")
            .items(&labels)
            .default(0)
            .interact_opt()
            .map_err(io_error)?;
        Ok(picked.map(|i| menu[i]).unwrap_or(Action::Quit))
    }

    fn feedback(&mut self) -> Result<Option<String>, Error> {
        let text: String = Input::with_theme(&self.theme)
            .with_prompt("Feedback (empty to go back)")
            .allow_empty(true)
            .interact_text()
            .map_err(io_error)?;
        let text = text.trim().to_string();
        Ok((!text.is_empty()).then_some(text))
    }

    fn confirm_staging(&mut self) -> Result<bool, Error> {
        let files = match self.staged_files {
            1 => "the 1 changed file".to_string(),
            n => format!("all {n} changed files"),
        };
        Confirm::with_theme(&self.theme)
            .with_prompt(format!(
                "Nothing is staged. Stage {files} (git add --all) and commit?"
            ))
            .default(true)
            .interact()
            .map_err(io_error)
    }

    fn edit(&mut self, draft: &str) -> Result<Option<String>, Error> {
        editor::edit(self.repo, draft)
    }

    fn report(&mut self, problem: &str) {
        eprintln!("{} {problem}", Paint::stderr().error_prefix());
    }
}
