//! Commitsmith: generate commit messages for uncommitted changes using the
//! Claude Code (`claude`) or Codex (`codex`) CLI.

pub mod cli;
pub mod doctor;
pub mod error;
pub mod git;
pub mod message;
pub mod process;
pub mod prompt;
pub mod provider;
pub mod ui;
