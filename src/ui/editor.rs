//! Opening the user's editor on the draft message.

use std::path::Path;
use std::process::Command;

use crate::error::Error;
use crate::git::Repo;

/// Name of the file in the git dir that the editor opens.
pub const EDIT_FILE: &str = "COMMITSMITH_EDITMSG";

/// Everything from this line down is removed from the edited message, like git's own
/// scissors line, so a body line that starts with `#` is kept.
pub const SCISSORS: &str = "# ------------------------ >8 ------------------------";

const HELP: &str = "# Edit the commit message above, then save and close the editor.\n\
# Everything from the line above down is removed.\n\
# An empty message keeps the previous draft.\n";

const DEFAULT_EDITOR: &str = if cfg!(windows) { "notepad" } else { "vi" };

/// Pick the editor the way git does: `GIT_EDITOR`, `core.editor`, `VISUAL`, `EDITOR`,
/// then `notepad` on Windows or `vi` elsewhere.
pub fn resolve(repo: &Repo) -> String {
    let core_editor = crate::git::config_value(&repo.root, "core.editor");
    resolve_with(|k| std::env::var(k).ok(), core_editor)
}

fn resolve_with(env: impl Fn(&str) -> Option<String>, core_editor: Option<String>) -> String {
    let non_empty = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    non_empty(env("GIT_EDITOR"))
        .or_else(|| non_empty(core_editor))
        .or_else(|| non_empty(env("VISUAL")))
        .or_else(|| non_empty(env("EDITOR")))
        .unwrap_or_else(|| DEFAULT_EDITOR.to_string())
}

/// The text the editor opens: the draft, then the scissors line and a short help.
pub fn file_contents(draft: &str) -> String {
    let mut s = draft.trim_end().to_string();
    s.push_str("\n\n");
    s.push_str(SCISSORS);
    s.push('\n');
    s.push_str(HELP);
    s
}

/// The message from the edited file: everything above the scissors line, with Windows
/// line endings and a byte-order mark removed and blank edges trimmed. `None` when
/// nothing is left.
pub fn parse(edited: &str) -> Option<String> {
    let text = edited.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let kept: Vec<&str> = text
        .lines()
        .take_while(|l| l.trim_end() != SCISSORS)
        .map(str::trim_end)
        .collect();
    let message = kept.join("\n");
    let message = message.trim_matches('\n');
    if message.trim().is_empty() {
        None
    } else {
        Some(format!("{message}\n"))
    }
}

/// Open the editor on `draft` and return the edited message, or `None` if the user
/// emptied it.
pub fn edit(repo: &Repo, draft: &str) -> Result<Option<String>, Error> {
    let path = repo.git_dir.join(EDIT_FILE);
    std::fs::write(&path, file_contents(draft))
        .map_err(|e| Error::Editor(format!("could not write {}: {e}", path.display())))?;
    let editor = resolve(repo);
    // `:` is git's "don't edit" editor.
    if editor.trim() != ":" {
        run_editor(&editor, &path, &repo.root)?;
    }
    let edited = std::fs::read(&path)
        .map_err(|e| Error::Editor(format!("could not read {}: {e}", path.display())))?;
    let _ = std::fs::remove_file(&path);
    Ok(parse(&String::from_utf8_lossy(&edited)))
}

fn run_editor(editor: &str, file: &Path, cwd: &Path) -> Result<(), Error> {
    let mut cmd = editor_command(editor)?;
    let status = cmd
        .arg(file)
        .current_dir(cwd)
        .status()
        .map_err(|e| Error::Editor(format!("could not start the editor `{editor}`: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Editor(format!(
            "the editor `{editor}` exited with an error; keeping the previous draft"
        )))
    }
}

/// On Unix, run the editor string through `sh` the way git does, so values such as
/// `code --wait` or `emacs -nw` work.
#[cfg(not(windows))]
fn editor_command(editor: &str) -> Result<Command, Error> {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(format!("{editor} \"$@\"")).arg(editor);
    Ok(cmd)
}

/// On Windows there may be no `sh`, so split the editor string into words (double
/// quotes group words; backslashes are kept, since they are path separators) and run the
/// program directly.
#[cfg(windows)]
fn editor_command(editor: &str) -> Result<Command, Error> {
    let words = split_words(editor);
    let Some((program, args)) = words.split_first() else {
        return Err(Error::Editor("the editor setting is empty".into()));
    };
    let path = crate::process::locate(program).unwrap_or_else(|| program.into());
    let mut cmd = Command::new(path);
    cmd.args(args);
    Ok(cmd)
}

/// Split a command line into words. Double or single quotes group words; there are no
/// escapes, so Windows paths keep their backslashes.
#[cfg_attr(not(windows), allow(dead_code))]
fn split_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                in_word = true;
            }
            None if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            None => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(current);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_order_follows_git() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        const ALL: &[(&str, &str)] = &[("GIT_EDITOR", "ge"), ("VISUAL", "vis"), ("EDITOR", "ed")];
        assert_eq!(resolve_with(env(ALL), Some("core".into())), "ge");
        const NO_GIT: &[(&str, &str)] = &[("VISUAL", "vis"), ("EDITOR", "ed")];
        assert_eq!(resolve_with(env(NO_GIT), Some("core".into())), "core");
        assert_eq!(resolve_with(env(NO_GIT), None), "vis");
        assert_eq!(resolve_with(env(&[("EDITOR", "ed")]), None), "ed");
        assert_eq!(
            resolve_with(env(&[("GIT_EDITOR", "  ")]), Some(String::new())),
            DEFAULT_EDITOR
        );
    }

    #[test]
    fn round_trip_keeps_the_message() {
        let draft = "feat: add x\n\nBody line\n#123 is kept\n";
        assert_eq!(parse(&file_contents(draft)).as_deref(), Some(draft));
    }

    #[test]
    fn parse_cleans_up_editor_output() {
        let edited = format!("\u{feff}\r\nfix: y  \r\n\r\nbody\r\n\r\n{SCISSORS}\r\n# help\r\n");
        assert_eq!(parse(&edited).as_deref(), Some("fix: y\n\nbody\n"));
        assert_eq!(parse(&format!("  \n{SCISSORS}\nfeat: z\n")), None);
        assert_eq!(parse(""), None);
        // Without a scissors line, the whole file is the message.
        assert_eq!(parse("docs: a\n").as_deref(), Some("docs: a\n"));
    }

    #[test]
    fn splits_editor_words() {
        assert_eq!(split_words("code --wait"), ["code", "--wait"]);
        assert_eq!(
            split_words(r#""C:\Program Files\Notepad++\notepad++.exe" -multiInst  -nosession"#),
            [
                r"C:\Program Files\Notepad++\notepad++.exe",
                "-multiInst",
                "-nosession"
            ]
        );
        assert_eq!(split_words("'a b' c"), ["a b", "c"]);
        assert!(split_words("   ").is_empty());
    }
}
