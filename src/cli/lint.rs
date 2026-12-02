use super::args::Mode;
use super::config;
use super::error;
use std::process::ExitCode;
use todoozy::provider::{FileSystemProvider, Provider};

pub const USAGE: &str = r#"Validate todo structure

Usage: tdz lint [OPTIONS]

Options:
    --fix   Auto-fix issues where possible (strips legacy `#<n>`/`&<n>`
            tokens from TODO lines; duplicate titles must be fixed by hand)
    --help  Print help

Checks for:
    - Multiple priorities in one todo (`(A) ... (C)` silently keeps the
      first; tags/metadata are multi-value, priorities are not)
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

/// `(A) (C)` for a todo's first + extra priorities, for lint messages.
fn describe_priorities(first: Option<char>, extras: &[char]) -> String {
    std::iter::once(first.unwrap_or('Z'))
        .chain(extras.iter().copied())
        .map(|c| format!("({})", c))
        .collect::<Vec<_>>()
        .join(" ")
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

/// Strip the legacy `#<n>`/`&<n>` token from a TODO source line. Scans
/// the words after the todo token (skipping e.g. a priority) and removes
/// the first one shaped like `#<digits>`/`&<digits>`, plus surrounding
/// whitespace. Returns the modified line, or None if no token matched.
fn strip_legacy_token(line: &str, todo_token: &str) -> Option<String> {
    let after = line.find(todo_token)? + todo_token.len();
    let rest = &line[after..];
    let mut search = 0;
    while search < rest.len() {
        let word_start = search + rest[search..].find(|c: char| !c.is_whitespace())?;
        let word_len = rest[word_start..]
            .find(|c: char| c.is_whitespace())
            .unwrap_or(rest.len() - word_start);
        let word_end = word_start + word_len;
        let word = &rest[word_start..word_end];
        let mut chars = word.chars();
        if matches!(chars.next(), Some('#') | Some('&'))
            && chars.next().is_some_and(|c| c.is_ascii_digit())
        {
            // Remove the word and any whitespace run after it; if nothing
            // follows, trim the whitespace before it instead.
            let mut end = word_end;
            while end < rest.len() && rest.as_bytes()[end].is_ascii_whitespace() {
                end += 1;
            }
            let mut out = String::with_capacity(line.len());
            out.push_str(&line[..after]);
            if end == rest.len() {
                out.push_str(rest[..word_start].trim_end());
            } else {
                out.push_str(&rest[..word_start]);
                out.push_str(&rest[end..]);
            }
            return Some(out);
        }
        search = word_end;
    }
    None
}

/// Apply `strip_legacy_token` to the given 1-indexed lines of a file.
/// Returns the number of lines actually fixed.
fn fix_file(path: &std::path::Path, lines: &[usize], todo_token: &str) -> error::Result<usize> {
    let content = std::fs::read_to_string(path)?;
    let mut fixed = 0;
    let mut out = String::with_capacity(content.len());
    for (idx, line) in content.split_inclusive('\n').enumerate() {
        let line_num = idx + 1;
        let (body, ending) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        if lines.contains(&line_num) {
            if let Some(stripped) = strip_legacy_token(body, todo_token) {
                out.push_str(&stripped);
                out.push_str(ending);
                fixed += 1;
                continue;
            }
            eprintln!(
                "warning: no legacy token found on {}:{}",
                path.display(),
                line_num
            );
        }
        out.push_str(line);
    }
    if fixed > 0 {
        std::fs::write(path, out)?;
    }
    Ok(fixed)
}

pub fn lint(conf: &config::Config, opts: &LintOptions) -> error::Result<ExitCode> {
    let todo_token = conf.get_todo_token();
    let todos = FileSystemProvider::new(&todo_token, conf.exclude.clone()).get_todos()?;

    let mut issues = 0;
    let mut legacy_lines: std::collections::HashMap<std::path::PathBuf, Vec<usize>> =
        std::collections::HashMap::new();

    for todo in todos.iter() {
        if !todo.extra_priorities.is_empty() {
            let all = describe_priorities(todo.priority, &todo.extra_priorities);
            eprintln!(
                "Multiple priorities {} at {}: {}",
                all, todo.location, todo.title
            );
            issues += 1;
        }
        if has_legacy_token(&todo.title) {
            eprintln!(
                "Legacy ID token in title at {}: {}",
                todo.location, todo.title
            );
            issues += 1;
            if opts.fix {
                if let Some(path) = &todo.location.file_path {
                    legacy_lines
                        .entry(path.clone())
                        .or_default()
                        .push(todo.location.start_line_num);
                }
            }
        }
    }

    if opts.fix && !legacy_lines.is_empty() {
        let mut fixed = 0;
        for (path, lines) in &legacy_lines {
            fixed += fix_file(path, lines, &todo_token)?;
        }
        eprintln!("Fixed {} legacy ID token(s)", fixed);
        issues -= fixed;
    }

    // Identical titles in one file share a ref.
    let mut by_file_title: std::collections::HashMap<
        (Option<std::path::PathBuf>, &str),
        Vec<usize>,
    > = std::collections::HashMap::new();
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
    fn test_describe_priorities() {
        assert_eq!(describe_priorities(Some('A'), &['C']), "(A) (C)");
        assert_eq!(describe_priorities(Some('A'), &[]), "(A)");
        assert_eq!(describe_priorities(None, &['B']), "(Z) (B)");
    }

    #[test]
    fn test_has_legacy_token() {
        assert!(has_legacy_token("#42 fix the bug"));
        assert!(has_legacy_token("&7 reference"));
        assert!(!has_legacy_token("fix the bug"));
        assert!(!has_legacy_token("# comment without digits"));
        assert!(!has_legacy_token(""));
    }

    #[test]
    fn test_strip_legacy_token() {
        // Token right after the todo token.
        assert_eq!(
            strip_legacy_token("// TODO #77 fix the bug +cli", "TODO"),
            Some("// TODO fix the bug +cli".to_string())
        );
        // Token after a priority.
        assert_eq!(
            strip_legacy_token("// TODO (C) &7 reference", "TODO"),
            Some("// TODO (C) reference".to_string())
        );
        // Token at end of line: preceding whitespace is trimmed.
        assert_eq!(
            strip_legacy_token("# TODO do the thing #3", "TODO"),
            Some("# TODO do the thing".to_string())
        );
        // Non-digit # words and digit-having words elsewhere are left alone.
        assert_eq!(
            strip_legacy_token("// TODO fix #hashtag and code42 things", "TODO"),
            None
        );
        // No todo token on the line.
        assert_eq!(strip_legacy_token("// just a #1 comment", "TODO"), None);
        // Custom todo token.
        assert_eq!(
            strip_legacy_token("// FIXME #9 later", "FIXME"),
            Some("// FIXME later".to_string())
        );
    }
}
