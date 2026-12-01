use std::process::ExitCode;

use super::TodoCommand;
use crate::cli::args::{Command, Mode};
use crate::cli::config;
use crate::cli::error;
use todoozy::todo::address::Address;

// TODO (C) Add `tdz todo done` as remove sugar with optional --commit +hash-refactor
//
// `tdz todo done <ref> [--commit]` removes the comment; --commit records
// "Complete todo <ref>: <title>" so refs land in commit messages, feeding
// `git log --grep` and giving history human context. Commit stays opt-in.
pub const USAGE: &str = r#"Delete a todo comment from its source file

Usage: tdz todo remove <ID>

Arguments:
    <ID>    The todo ID to remove

Options:
    --help  Print help

Note: This permanently deletes the TODO comment from the source file.
"#;

pub struct TodoRemoveOptions {
    pub addr: Address,
}

pub fn parse_opts(mut parser: lexopt::Parser) -> error::Result<Mode> {
    use lexopt::prelude::*;

    let mut addr: Option<Address> = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Long("help") => return Ok(Mode::Help(USAGE)),
            Value(val) if addr.is_none() => {
                addr = Some(val.parse()?);
            }
            _ => return Err(arg.unexpected().into()),
        }
    }

    let addr = addr.ok_or_else(|| error::Error::from("missing ADDRESS argument"))?;

    Ok(Mode::Cli(Command::Todo(TodoCommand::Remove(
        TodoRemoveOptions { addr },
    ))))
}

pub fn remove(conf: &config::Config, opts: &TodoRemoveOptions) -> error::Result<ExitCode> {
    let tdz = crate::cli::tdz::Tdz::open(conf)?;
    let matches = tdz.find_current(&opts.addr)?;
    let todo = crate::cli::address::resolve_for_mutation(&opts.addr, matches)?
        .ok_or_else(|| format!("Todo '{}' not found", &opts.addr))?;
    todo.remove()
        .map_err(|e| format!("Error removing todo: {}", e))?;

    println!("Removed: {} {}", opts.addr, todo.title);

    Ok(ExitCode::SUCCESS)
}
