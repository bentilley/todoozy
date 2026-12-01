use std::process::ExitCode;

use super::TodoCommand;
use crate::cli::args::{Command, Mode};
use crate::cli::config;
use crate::cli::error;
use todoozy::todo::address::Address;

pub const USAGE: &str = r#"Mark a todo as done by removing its comment

Usage: tdz todo done <ID> [--commit]

Arguments:
    <ID>    The todo ref prefix (or path:line) to complete

Options:
    --commit  Also record a "Complete todo <ref>: <title>" commit
    --help    Print help

Note: This permanently deletes the TODO comment from the source file;
version control records its completion. With --commit, only the todo's
lines are committed - other changes in the worktree stay unstaged.
"#;

pub struct TodoDoneOptions {
    pub addr: Address,
    pub commit: bool,
}

pub fn parse_opts(mut parser: lexopt::Parser) -> error::Result<Mode> {
    use lexopt::prelude::*;

    let mut addr: Option<Address> = None;
    let mut commit = false;

    while let Some(arg) = parser.next()? {
        match arg {
            Long("help") => return Ok(Mode::Help(USAGE)),
            Long("commit") => commit = true,
            Value(val) if addr.is_none() => {
                addr = Some(val.parse()?);
            }
            _ => return Err(arg.unexpected().into()),
        }
    }

    let addr = addr.ok_or_else(|| error::Error::from("missing ADDRESS argument"))?;

    Ok(Mode::Cli(Command::Todo(TodoCommand::Done(
        TodoDoneOptions { addr, commit },
    ))))
}

pub fn done(conf: &config::Config, opts: &TodoDoneOptions) -> error::Result<ExitCode> {
    let mut tdz = crate::cli::tdz::Tdz::open(conf)?;
    let matches = tdz.find_current(&opts.addr)?;
    let todo = crate::cli::address::resolve_for_mutation(&opts.addr, matches)?
        .ok_or_else(|| format!("Todo '{}' not found", &opts.addr))?;

    todo.location
        .file_path
        .as_ref()
        .ok_or_else(|| format!("Todo '{}' has no file path", todo.display_ref(16)))?;

    let ref_display = todo.display_ref(6);
    let title = todo.title.clone();

    // Remove the comment from the worktree first: the synthetic patch is
    // built from the resulting index→worktree diff.
    todo.remove()
        .map_err(|e| format!("Error removing todo: {}", e))?;

    if opts.commit {
        let message = format!("docs(tdz): complete {} {}", ref_display, title);
        tdz.stage_todo_removal(&todo)
            .map_err(|e| format!("Error staging todo completion: {}", e))?;
        tdz.commit(&message)
            .map_err(|e| format!("Error committing completion: {}", e))?;
        println!("Committed: {}", message);
    }

    println!("Done: {} {}", ref_display, title);

    Ok(ExitCode::SUCCESS)
}
