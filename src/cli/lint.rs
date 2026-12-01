use super::args::Mode;
use super::config;
use super::error;
use std::process::ExitCode;
use todoozy::provider::{FileSystemProvider, Provider};

// TODO (C) Implement lint --fix +hash-refactor
//
// --fix currently only reports. It should strip legacy `#<n>`/`&<n>` tokens
// from the TODO line in source files.

// TODO (D) Flag todos with multiple priorities +hash-refactor
//
// Priority is the only single-valued token: `(A) ... (C)` silently keeps
// the first. Tags/metadata are multi-value, so this asymmetry surprises.
// Detection needs the parser to surface discarded priorities (currently
// dropped during word folding) - e.g. a `TodoInfo.extras` sink.

pub const USAGE: &str = r#"Validate todo structure

Usage: tdz lint [OPTIONS]

Options:
    --fix   Auto-fix issues where possible (not yet implemented)
    --help  Print help

Checks for:
    - Duplicate titles within a file (their refs collide, so commands
      degrade: get warns, mutating commands refuse)
    - Legacy `#<n>`/`&<n>` tokens (no longer parsed; they end up as title
      text and should be stripped)

Exit codes:
    0  No issues found
    1  Issues found
"#;

pub struct LintOptions {
    pub fix: bool,
}

impl Default for LintOptions {
    fn default() -> Self {
        Self { fix: false }
    }
}

pub fn parse_opts(mut parser: lexopt::Parser) -> error::Result<Mode> {
    use super::args::Command;
    use lexopt::prelude::*;

    let mut opts = LintOptions::default();

    while let Some(arg) = parser.next()? {
        match arg {
            Long("fix") => opts.fix = true,
            Long("help") => return Ok(Mode::Help(USAGE)),
            _ => return Err(arg.unexpected().into()),
        }
    }

    Ok(Mode::Cli(Command::Lint(opts)))
}

/// A legacy `#<n>`/`&<n>` token at the start of the title (such tokens were
/// previously parsed as IDs; now they land in the title as plain text).
fn has_legacy_token(title: &str) -> bool {
    let mut chars = title.chars();
    match chars.next() {
        Some('#') | Some('&') => chars.next().is_some_and(|c| c.is_ascii_digit()),
        _ => false,
    }
}

pub fn lint(conf: &config::Config, opts: &LintOptions) -> error::Result<ExitCode> {
    let todos =
        FileSystemProvider::new(&conf.get_todo_token(), conf.exclude.clone()).get_todos()?;

    let mut issues = 0;

    for todo in todos.iter() {
        if has_legacy_token(&todo.title) {
            eprintln!(
                "Legacy ID token in title at {}: {}",
                todo.location, todo.title
            );
            issues += 1;
        }
    }

    // Identical titles in one file share a ref.
    let mut by_file_title: std::collections::HashMap<(Option<std::path::PathBuf>, &str), Vec<usize>> =
        std::collections::HashMap::new();
    for todo in todos.iter() {
        by_file_title
            .entry((todo.location.file_path.clone(), &todo.title))
            .or_default()
            .push(todo.location.start_line_num);
    }
    for ((path, title), lines) in by_file_title {
        if lines.len() > 1 {
            let lines = lines
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!(
                "Duplicate title '{}' at {} (lines {})",
                title,
                path.map(|p| p.display().to_string()).unwrap_or_default(),
                lines,
            );
            issues += 1;
        }
    }

    if issues > 0 && opts.fix {
        eprintln!("--fix is not yet implemented");
    }

    Ok(if issues == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_has_legacy_token() {
        assert!(has_legacy_token("#42 fix the bug"));
        assert!(has_legacy_token("&7 reference"));
        assert!(!has_legacy_token("fix the bug"));
        assert!(!has_legacy_token("# comment without digits"));
        assert!(!has_legacy_token(""));
    }
}
