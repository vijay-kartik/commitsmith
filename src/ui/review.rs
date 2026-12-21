//! The review loop: show the draft, then commit, revise with feedback, edit, regenerate,
//! print, or quit. The terminal side is behind the [`Ui`] trait so the loop can be tested
//! with scripted answers.

use crate::error::Error;
use crate::prompt::Revision;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Commit,
    Feedback,
    Edit,
    Regenerate,
    PrintOnly,
    Quit,
}

impl Action {
    /// The menu, in the order it is shown. The first entry is the default.
    pub const MENU: [Action; 6] = [
        Action::Commit,
        Action::Feedback,
        Action::Edit,
        Action::Regenerate,
        Action::PrintOnly,
        Action::Quit,
    ];

    /// The menu for `purpose`, in the order it is shown. The first entry is the default.
    pub fn menu(purpose: Purpose) -> Vec<Action> {
        Action::MENU
            .into_iter()
            .filter(|a| {
                *a != Action::Commit || purpose != Purpose::PullRequest { can_create: false }
            })
            .collect()
    }

    pub fn label(self, purpose: Purpose) -> &'static str {
        match self {
            Action::Commit if purpose != Purpose::Commit => {
                "Create the pull request (gh pr create)"
            }
            Action::Commit => "Commit",
            Action::Feedback => "Give feedback and regenerate",
            Action::Edit => "Edit in your editor",
            Action::Regenerate => "Regenerate",
            Action::PrintOnly => "Print only",
            Action::Quit => "Quit",
        }
    }
}

/// What the loop is reviewing. [`Action::Commit`] is the main action either way: commit
/// the message, or create the pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Commit,
    /// `can_create` is false when gh isn't installed, so the menu has no create entry.
    PullRequest {
        can_create: bool,
    },
}

/// Feedback added (for that one call only) when the user asks for another draft.
pub const REGENERATE_FEEDBACK: &str =
    "Write a different version of this message: change the wording, keep it accurate.";

/// The terminal side of the loop.
pub trait Ui {
    /// Show the current draft.
    fn show_draft(&mut self, draft: &str);
    /// Ask what to do next. Escape or `q` means Quit.
    fn choose(&mut self) -> Result<Action, Error>;
    /// Ask for one line of feedback. `None` when the user entered nothing.
    fn feedback(&mut self) -> Result<Option<String>, Error>;
    /// Nothing is staged: ask whether to stage everything and commit.
    fn confirm_staging(&mut self) -> Result<bool, Error>;
    /// Open the editor on the draft. `None` when the user emptied the message.
    fn edit(&mut self, draft: &str) -> Result<Option<String>, Error>;
    /// Tell the user something went wrong; the loop carries on.
    fn report(&mut self, problem: &str);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Commit this message (staging first if it was needed and accepted).
    Commit(String),
    /// Print this message and exit without committing.
    Print(String),
    /// Exit without doing anything.
    Quit,
}

/// Run the loop from the first draft. `regenerate` gets the history of drafts and
/// feedback, oldest first, and returns a new draft. A failed regeneration is reported
/// and the previous draft is kept.
pub fn run(
    ui: &mut dyn Ui,
    first_draft: String,
    needs_staging: bool,
    mut regenerate: impl FnMut(&[Revision]) -> Result<String, Error>,
) -> Result<Outcome, Error> {
    let mut draft = first_draft;
    let mut history: Vec<Revision> = Vec::new();
    let mut show = true;
    loop {
        if show {
            ui.show_draft(&draft);
        }
        show = true;
        match ui.choose()? {
            Action::Commit => {
                if needs_staging && !ui.confirm_staging()? {
                    show = false;
                    continue;
                }
                return Ok(Outcome::Commit(draft));
            }
            Action::Feedback => {
                let Some(feedback) = ui.feedback()? else {
                    show = false;
                    continue;
                };
                history.push(Revision {
                    draft: draft.clone(),
                    feedback,
                });
                match regenerate(&history) {
                    Ok(d) => draft = d,
                    Err(e) => {
                        history.pop();
                        ui.report(&format!(
                            "{e}\nThe feedback wasn't applied; the draft is unchanged."
                        ));
                    }
                }
            }
            Action::Regenerate => {
                let mut attempt = history.clone();
                attempt.push(Revision {
                    draft: draft.clone(),
                    feedback: REGENERATE_FEEDBACK.into(),
                });
                match regenerate(&attempt) {
                    Ok(d) => draft = d,
                    Err(e) => ui.report(&format!("{e}\nThe draft is unchanged.")),
                }
            }
            Action::Edit => match ui.edit(&draft) {
                Ok(Some(edited)) => draft = edited,
                Ok(None) => ui.report("The edited message was empty; keeping the previous draft."),
                Err(e) => ui.report(&e.to_string()),
            },
            Action::PrintOnly => return Ok(Outcome::Print(draft)),
            Action::Quit => return Ok(Outcome::Quit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Scripted {
        actions: VecDeque<Action>,
        feedback: VecDeque<Option<String>>,
        staging: VecDeque<bool>,
        edits: VecDeque<Result<Option<String>, Error>>,
        shown: Vec<String>,
        reports: Vec<String>,
    }

    impl Ui for Scripted {
        fn show_draft(&mut self, draft: &str) {
            self.shown.push(draft.to_string());
        }
        fn choose(&mut self) -> Result<Action, Error> {
            Ok(self.actions.pop_front().expect("no more actions"))
        }
        fn feedback(&mut self) -> Result<Option<String>, Error> {
            Ok(self.feedback.pop_front().expect("no more feedback"))
        }
        fn confirm_staging(&mut self) -> Result<bool, Error> {
            Ok(self.staging.pop_front().expect("no more staging answers"))
        }
        fn edit(&mut self, _draft: &str) -> Result<Option<String>, Error> {
            self.edits.pop_front().expect("no more edits")
        }
        fn report(&mut self, problem: &str) {
            self.reports.push(problem.to_string());
        }
    }

    fn ui(actions: &[Action]) -> Scripted {
        Scripted {
            actions: actions.iter().copied().collect(),
            ..Scripted::default()
        }
    }

    fn no_regen(_: &[Revision]) -> Result<String, Error> {
        panic!("regenerate should not be called")
    }

    #[test]
    fn commit_first_draft() {
        let mut u = ui(&[Action::Commit]);
        let out = run(&mut u, "feat: a\n".into(), false, no_regen).unwrap();
        assert_eq!(out, Outcome::Commit("feat: a\n".into()));
        assert_eq!(u.shown, ["feat: a\n"]);
    }

    #[test]
    fn feedback_accumulates_history() {
        let mut u = ui(&[Action::Feedback, Action::Feedback, Action::Commit]);
        u.feedback = [Some("shorter".into()), Some("mention expiry".into())].into();
        let mut calls: Vec<Vec<(String, String)>> = Vec::new();
        let out = run(&mut u, "d0\n".into(), false, |h| {
            calls.push(
                h.iter()
                    .map(|r| (r.draft.clone(), r.feedback.clone()))
                    .collect(),
            );
            Ok(format!("d{}\n", calls.len()))
        })
        .unwrap();
        assert_eq!(out, Outcome::Commit("d2\n".into()));
        assert_eq!(calls[0], [("d0\n".into(), "shorter".into())]);
        assert_eq!(
            calls[1],
            [
                ("d0\n".to_string(), "shorter".to_string()),
                ("d1\n".to_string(), "mention expiry".to_string())
            ]
        );
        assert_eq!(u.shown, ["d0\n", "d1\n", "d2\n"]);
    }

    #[test]
    fn empty_feedback_goes_back_to_the_menu() {
        let mut u = ui(&[Action::Feedback, Action::PrintOnly]);
        u.feedback = [None].into();
        let out = run(&mut u, "d0\n".into(), false, no_regen).unwrap();
        assert_eq!(out, Outcome::Print("d0\n".into()));
        // The draft isn't shown again when nothing changed.
        assert_eq!(u.shown.len(), 1);
    }

    #[test]
    fn regenerate_doesnt_keep_its_note_in_the_history() {
        let mut u = ui(&[Action::Regenerate, Action::Feedback, Action::Commit]);
        u.feedback = [Some("fb".into())].into();
        let mut calls = Vec::new();
        run(&mut u, "d0\n".into(), false, |h| {
            calls.push(h.iter().map(|r| r.feedback.clone()).collect::<Vec<_>>());
            Ok(format!("d{}\n", calls.len()))
        })
        .unwrap();
        assert_eq!(calls[0], [REGENERATE_FEEDBACK]);
        assert_eq!(calls[1], ["fb"]);
    }

    #[test]
    fn failed_regeneration_keeps_the_draft() {
        let mut u = ui(&[Action::Feedback, Action::Feedback, Action::Commit]);
        u.feedback = [Some("one".into()), Some("two".into())].into();
        let mut n = 0;
        let mut seen = Vec::new();
        let out = run(&mut u, "d0\n".into(), false, |h| {
            n += 1;
            seen.push(h.len());
            if n == 1 {
                Err(Error::ProviderOutput("timed out".into()))
            } else {
                Ok("d1\n".into())
            }
        })
        .unwrap();
        assert_eq!(out, Outcome::Commit("d1\n".into()));
        // The failed feedback was dropped from the history.
        assert_eq!(seen, [1, 1]);
        assert!(u.reports[0].contains("timed out"));
    }

    #[test]
    fn edit_replaces_the_draft_and_empty_edit_keeps_it() {
        let mut u = ui(&[Action::Edit, Action::Edit, Action::Edit, Action::Commit]);
        u.edits = [
            Ok(Some("mine\n".into())),
            Ok(None),
            Err(Error::Editor("no editor".into())),
        ]
        .into();
        let out = run(&mut u, "d0\n".into(), false, no_regen).unwrap();
        assert_eq!(out, Outcome::Commit("mine\n".into()));
        assert_eq!(u.reports.len(), 2);
        assert!(u.reports[1].contains("no editor"));
    }

    #[test]
    fn staging_is_confirmed_before_commit() {
        let mut u = ui(&[Action::Commit, Action::Commit]);
        u.staging = [false, true].into();
        let out = run(&mut u, "d0\n".into(), true, no_regen).unwrap();
        assert_eq!(out, Outcome::Commit("d0\n".into()));
        assert!(u.staging.is_empty());
    }

    #[test]
    fn pull_request_menu() {
        let with_gh = Purpose::PullRequest { can_create: true };
        let without = Purpose::PullRequest { can_create: false };
        assert_eq!(Action::menu(Purpose::Commit), Action::MENU);
        assert_eq!(Action::menu(with_gh)[0], Action::Commit);
        assert!(Action::Commit.label(with_gh).contains("gh pr create"));
        assert_eq!(Action::menu(without)[0], Action::Feedback);
        assert_eq!(Action::menu(without).len(), 5);
    }

    #[test]
    fn quit() {
        let mut u = ui(&[Action::Quit]);
        assert_eq!(
            run(&mut u, "d0\n".into(), false, no_regen).unwrap(),
            Outcome::Quit
        );
    }
}
