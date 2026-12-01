use super::TodoCommand;
use crate::cli::args::{Command, Mode};
use crate::cli::config;
use crate::cli::error;
use std::process::ExitCode;
use todoozy::provider::vcs::CommitMetadata;
use todoozy::todo::Todo;

// TODO (C) Clear error for worktree-only todos and dirty files +trace +hash-refactor
//
// Tracing a todo that exists only in the worktree (or whose file has
// uncommitted changes shifting blame line numbers) currently fails with an
// opaque "todo not found in blamed commit". Detect the case (file dirty /
// todo absent from HEAD) and say so plainly. Shares committed-ness
// detection with the worktree-vs-committed display work in the TUI.
pub const USAGE: &str = r#"Show the commit history of a todo

Usage: tdz todo trace <ID>

Arguments:
    <ID>    The todo ID to trace

Options:
    --help    Print help
"#;

pub struct TodoTraceOptions {
    pub addr: todoozy::todo::address::Address,
}

pub fn parse_opts(mut parser: lexopt::Parser) -> error::Result<Mode> {
    use lexopt::prelude::*;

    let mut addr: Option<todoozy::todo::address::Address> = None;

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

    Ok(Mode::Cli(Command::Todo(TodoCommand::Trace(
        TodoTraceOptions { addr },
    ))))
}

pub fn trace(conf: &config::Config, opts: &TodoTraceOptions) -> error::Result<ExitCode> {
    let tdz = crate::cli::tdz::Tdz::open(conf)?;

    if let todoozy::todo::address::Address::TagGroup(_) = &opts.addr {
        return Err("cannot trace a tag group; address a single todo by ref or path:line".into());
    }

    let matches = tdz.find(&opts.addr)?;
    let (todo, warning) = crate::cli::address::resolve_for_read(&opts.addr, matches)?
        .ok_or_else(|| format!("Todo '{}' not found", &opts.addr))?;
    if let Some(warning) = warning {
        eprintln!("Warning: {}", warning);
    }

    let history = tdz.trace(&todo)?;
    print_raw(&todo, &history);
    Ok(ExitCode::SUCCESS)
}

fn print_raw(todo: &Todo, history: &[(CommitMetadata, Todo)]) {
    write_raw(&mut std::io::stdout(), todo, history).unwrap();
}

fn write_raw(
    w: &mut impl std::io::Write,
    todo: &Todo,
    history: &[(CommitMetadata, Todo)],
) -> std::io::Result<()> {
    writeln!(w, "commit HEAD")?;
    writeln!(w, "    {}", todo.title)?;
    writeln!(w, "    {}", todo.location)?;

    if history.is_empty() {
        writeln!(w)?;
        writeln!(w, "No commit history found.")?;
        return Ok(());
    }

    for (commit, entry) in history {
        writeln!(w)?;
        writeln!(w, "commit {}", commit.sha)?;
        writeln!(
            w,
            "Author: {} <{}>",
            commit.author_name, commit.author_email
        )?;
        writeln!(w, "Date:   {}", commit.timestamp)?;
        writeln!(w)?;
        writeln!(w, "    {}", entry.title)?;
        writeln!(w, "    {}", entry.location)?;
    }

    Ok(())
}
