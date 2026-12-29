//! Commitsmith: generate commit messages for uncommitted changes using the
//! Claude Code (`claude`) or Codex (`codex`) CLI.

pub mod cli;
pub mod config;
pub mod convention;
pub mod doctor;
pub mod error;
pub mod explain;
pub mod git;
pub mod hook;
pub mod ignore;
pub mod message;
pub mod pr;
pub mod process;
pub mod prompt;
pub mod provider;
pub mod secrets;
pub mod ui;
