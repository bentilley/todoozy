use std::process::ExitCode;

use super::TodoCommand;
use crate::cli::args::{Command, Mode};
use crate::cli::config;
use crate::cli::error;
use todoozy::todo::address::Address;

pub const USAGE: &str = r#"Delete a todo comment from its source file

Usage: tdz todo remove|done <ADDRESS> [--commit]

Arguments:
    <ADDRESS>    The todo ref prefix (or path:line) to remove

Options:
    --commit  Also record a "Complete todo <ref>: <title>" commit
    --help    Print help

Note: This permanently deletes the TODO comment from the source file;
version control records its completion. With --commit, only the todo's
lines are committed - other changes in the worktree stay unstaged.
"#;

pub struct TodoRemoveOptions {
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

    Ok(Mode::Cli(Command::Todo(TodoCommand::Remove(
        TodoRemoveOptions { addr, commit },
    ))))
}

// TODO (C) Support --with-tag / --with-metadata on `tdz todo remove` +cli +project
//
// Sugar for the close-then-remove workflow: record a tag or reason on the
// todo, commit it, then delete the comment and commit that. The reason
// stays discoverable afterwards via `tdz todo get <ref> --all`.
//
//   tdz todo remove <ADDRESS> --commit --with-metadata closed:"no longer needed"
//   tdz todo remove <ADDRESS> --commit --with-tag done
//
// Semantics:
// - Requires --commit. Without it, the edit and the removal collapse into
//   one worktree state and no commit ever records the close event - error
//   if --with-* is passed without --commit.
// - Two commits, in order: (1) the comment edit staged as a synthetic
//   patch and committed as `docs(tdz): set <ref> closed:"..."` or
//   `docs(tdz): tag <ref> +<tag>`; (2) the existing complete flow -
//   comment removed, `docs(tdz): complete <ref> <title>`. A single
//   commit would erase the close event from history.
// - Metadata keys and tags are user-chosen: tdz reserves nothing.
//   Closed-with-comment workflows are composed from the generic tdz
//   tag/metadata commands (see their TODOs in src/cli/tag/mod.rs and
//   src/cli/args.rs).
//
// Depends on the comment-edit primitives: see the TODO "Generalize
// comment editing: Tdz::edit_todo and GitBackend::stage_todo_edit" in
// src/tdz.rs.

pub fn remove(conf: &config::Config, opts: &TodoRemoveOptions) -> error::Result<ExitCode> {
    let mut tdz = conf.tdz()?;
    let matches = tdz.query(todoozy::Scope::Worktree).addr(&opts.addr).get()?;
    let todo = crate::cli::address::resolve_for_mutation(&opts.addr, matches)?
        .ok_or_else(|| format!("Todo '{}' not found", &opts.addr))?;

    let ref_display = todo.display_ref(6);
    let title = todo.title.clone();

    if opts.commit {
        tdz.complete(&todo)
            .map_err(|e| format!("Error completing todo: {}", e))?;
    } else {
        tdz.remove_todo(&todo)
            .map_err(|e| format!("Error removing todo: {}", e))?;
    }

    if opts.commit {
        println!("Committed: docs(tdz): complete {} {}", ref_display, title);
        println!("Done: {} {}", ref_display, title);
    } else {
        println!("Removed: {} {}", ref_display, title);
    }

    Ok(ExitCode::SUCCESS)
}
