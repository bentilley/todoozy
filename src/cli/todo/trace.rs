use super::TodoCommand;
use crate::cli::args::{Command, Mode};
use crate::cli::config;
use crate::cli::error;
use std::process::ExitCode;
use todoozy::provider::vcs::{CommitMetadata, MatchAlgorithm, MatchOptions};
use todoozy::todo::Todo;

pub const USAGE: &str = r#"Show the commit history of a todo

Usage: tdz todo trace [OPTIONS] <ADDRESS>

Arguments:
    <ADDRESS>    Ref prefix or path:line

Options:
    -m, --match <ALGORITHM>  How the walk matches a todo in parent commits:
                             title (exact title/line, default) or fuzzy
                             (similarity-scored, bounded by the commit<->parent
                             diff; for todos whose title, line, and/or path all
                             changed in one commit)
    -v, --verbose            Annotate non-obvious matches on stderr (e.g. fuzzy
                             picks with their confidence)
    --help    Print help
"#;

pub struct TodoTraceOptions {
    pub addr: todoozy::todo::address::Address,
    pub algorithm: MatchAlgorithm,
    pub verbose: bool,
}

pub fn parse_opts(mut parser: lexopt::Parser) -> error::Result<Mode> {
    use lexopt::prelude::*;

    let mut addr: Option<todoozy::todo::address::Address> = None;
    let mut algorithm = MatchAlgorithm::default();
    let mut verbose = false;

    while let Some(arg) = parser.next()? {
        match arg {
            Long("help") => return Ok(Mode::Help(USAGE)),
            Long("match") | Short('m') => {
                algorithm = parser.value()?.parse()?;
            }
            Long("verbose") | Short('v') => verbose = true,
            Value(val) if addr.is_none() => {
                addr = Some(val.parse()?);
            }
            _ => return Err(arg.unexpected().into()),
        }
    }

    let addr = addr.ok_or_else(|| error::Error::from("missing ADDRESS argument"))?;

    Ok(Mode::Cli(Command::Todo(TodoCommand::Trace(
        TodoTraceOptions {
            addr,
            algorithm,
            verbose,
        },
    ))))
}

pub fn trace(conf: &config::Config, opts: &TodoTraceOptions) -> error::Result<ExitCode> {
    let tdz = conf.tdz()?;

    if let todoozy::todo::address::Address::TagGroup(_) = &opts.addr {
        return Err("cannot trace a tag group; address a single todo by ref or path:line".into());
    }

    // Resolve over the merged universe: the worktree incarnation wins for committed todos;
    // completed todos resolve to their last history version. Either way there is a single,
    // most-recent version to walk.
    let matches = tdz.query(todoozy::Scope::Merged).addr(&opts.addr).get()?;
    let (todo, warning) = crate::cli::address::resolve_for_read(&opts.addr, matches)?
        .ok_or_else(|| format!("Todo '{}' not found", &opts.addr))?;
    if let Some(warning) = warning {
        eprintln!("Warning: {}", warning);
    }

    let history = tdz.trace(
        &todo,
        MatchOptions {
            algorithm: opts.algorithm,
            verbose: opts.verbose,
        },
    )?;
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
