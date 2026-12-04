use super::TodoCommand;
use crate::cli::args::{Command, Mode};
use crate::cli::config;
use crate::cli::error;
use std::process::ExitCode;

pub const USAGE: &str = r#"Open todo in $EDITOR at its file location

Usage: tdz todo edit <ADDRESS>

Arguments:
    <ADDRESS>    Ref prefix, path:line, or +tag (opens all member files;
                 vim-style editors also get a quickfix list of locations)

Options:
    --help  Print help

Environment:
    EDITOR  Editor to use (falls back to VISUAL, then vi)
"#;

pub struct TodoEditOptions {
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

    Ok(Mode::Cli(Command::Todo(TodoCommand::Edit(
        TodoEditOptions { addr },
    ))))
}

pub fn edit(conf: &config::Config, opts: &TodoEditOptions) -> error::Result<ExitCode> {
    let tdz = conf.tdz()?;

    // Tag groups: open all member files, cursor on the first member.
    if let todoozy::todo::address::Address::TagGroup(tag) = &opts.addr {
        let mut members = tdz
            .query(todoozy::Scope::Worktree)
            .addr(&opts.addr)
            .get()?;
        if members.is_empty() {
            return Err(format!("No todos found with tag +{}", tag).into());
        }
        members.sort_by(|a, b| {
            a.location
                .file_path
                .cmp(&b.location.file_path)
                .then(a.location.start_line_num.cmp(&b.location.start_line_num))
        });
        let locations: Vec<(std::path::PathBuf, usize, String)> = members
            .iter()
            .filter_map(|t| {
                t.location
                    .file_path
                    .clone()
                    .map(|p| (p, t.location.start_line_num, t.title.clone()))
            })
            .collect();
        if locations.is_empty() {
            return Err(format!("No todos with file locations in group +{}", tag).into());
        }
        let editor_cmd =
            todoozy::todo::editor::EditorCommand::from_env()?.with_locations(&locations);
        editor_cmd.execute().map_err(|e| format!("{}", e))?;
        return Ok(ExitCode::SUCCESS);
    }

    let matches = tdz.query(todoozy::Scope::Worktree).addr(&opts.addr).get()?;
    let todo = crate::cli::address::resolve_for_mutation(&opts.addr, matches)?
        .ok_or_else(|| format!("Todo '{}' not found", &opts.addr))?;

    let editor_cmd = todo.editor_command().map_err(|e| format!("{}", e))?;

    editor_cmd.execute().map_err(|e| format!("{}", e))?;

    Ok(ExitCode::SUCCESS)
}
