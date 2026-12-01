use super::{OutputFormat, TodoCommand};
use crate::cli::address;
use crate::cli::args::{Command, Mode};
use crate::cli::config;
use crate::cli::error;
use std::process::ExitCode;
use todoozy::todo::address::Address;
use todoozy::todo::Todo;

pub const USAGE: &str = r#"Show full details for a specific todo

Usage: tdz todo get [OPTIONS] <ADDRESS>

Arguments:
    <ADDRESS>    Ref prefix, path:line, or +tag (merged group view)

Options:
    -a, --all              Search VCS history if not found in filesystem
        --version <REV>    Get todo at a specific commit/tag/branch (implies --all;
                           not supported for +tag groups)
        --format <FORMAT>  Output format: raw, json (default: raw)
        --help             Print help
"#;

pub struct TodoGetOptions {
    pub addr: Address,
    pub format: OutputFormat,
    pub include_completed: bool,
    pub version: Option<String>,
}

// TODO (C) Bare `tdz todo get` opens an interactive fuzzy picker +hash-refactor
//
// Lists refs + titles for selection, prints the chosen todo. For quick
// terminal use; the TUI remains the richer interface.
pub fn parse_opts(mut parser: lexopt::Parser) -> error::Result<Mode> {
    use lexopt::prelude::*;

    let mut addr: Option<Address> = None;
    let mut format = OutputFormat::Raw;
    let mut include_completed = false;
    let mut version: Option<String> = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('a') | Long("all") => include_completed = true,
            Long("version") => version = Some(parser.value()?.parse()?),
            Long("format") => format = parser.value()?.parse()?,
            Long("help") => return Ok(Mode::Help(USAGE)),
            Value(val) if addr.is_none() => {
                addr = Some(val.parse()?);
            }
            _ => return Err(arg.unexpected().into()),
        }
    }

    let addr = addr.ok_or_else(|| error::Error::from("missing ADDRESS argument"))?;

    Ok(Mode::Cli(Command::Todo(TodoCommand::Get(TodoGetOptions {
        addr,
        format,
        include_completed,
        version,
    }))))
}

pub fn get(conf: &config::Config, opts: &TodoGetOptions) -> error::Result<ExitCode> {
    let tdz = crate::cli::tdz::Tdz::open(conf)?;

    // Tag groups: merged view over the snapshot (or history with --all).
    if let Address::TagGroup(tag) = &opts.addr {
        if opts.version.is_some() {
            return Err("--version is not supported for tag groups".into());
        }
        let members = tdz.find_group(tag, opts.include_completed)?;
        if members.is_empty() {
            return Err(format!("No todos found with tag +{}", tag).into());
        }
        match opts.format {
            OutputFormat::Raw => write_group_raw(&mut std::io::stdout(), tag, &members)?,
            OutputFormat::Json => write_group_json(&mut std::io::stdout(), tag, &members)?,
        }
        return Ok(ExitCode::SUCCESS);
    }

    let matches = if let Some(ref version) = opts.version {
        tdz.find_for_version(&opts.addr, version)?
    } else if opts.include_completed {
        tdz.find(&opts.addr)?
    } else {
        tdz.find_current(&opts.addr)?
    };

    let (todo, warning) = match address::resolve_for_read(&opts.addr, matches)? {
        Some(resolved) => resolved,
        None => {
            let hint = if !opts.include_completed && opts.version.is_none() {
                " (try --all to search history)"
            } else {
                ""
            };
            return Err(format!("Todo '{}' not found{}", opts.addr, hint).into());
        }
    };
    if let Some(warning) = warning {
        eprintln!("Warning: {}", warning);
    }

    match opts.format {
        OutputFormat::Raw => print_raw(&todo, opts.version.as_deref()),
        OutputFormat::Json => print_json(&todo, opts.version.as_deref()),
    };

    Ok(ExitCode::SUCCESS)
}

fn print_raw(todo: &todoozy::todo::Todo, version: Option<&str>) {
    write_raw(&mut std::io::stdout(), todo, version).unwrap();
}

/// The aggregate view for `tdz todo get +tag`: all member locations, the union of tags, and each
/// member's title and description merged into one synthetic todo.
fn write_group_raw(
    w: &mut impl std::io::Write,
    tag: &str,
    members: &[Todo],
) -> std::io::Result<()> {
    writeln!(w, "Group:       +{}", tag)?;
    writeln!(w, "Todos:       {}", members.len())?;

    writeln!(w)?;
    writeln!(w, "Locations:")?;
    for todo in members {
        writeln!(w, "  {}", todo.location)?;
    }

    let mut tags = vec![tag.to_string()];
    for todo in members {
        for t in &todo.tags {
            if !tags.contains(t) {
                tags.push(t.clone());
            }
        }
    }
    writeln!(w)?;
    writeln!(
        w,
        "Tags:        {}",
        tags.iter()
            .map(|t| format!("+{}", t))
            .collect::<Vec<_>>()
            .join(" ")
    )?;

    for todo in members {
        writeln!(w)?;
        writeln!(w, "## {}", todo.title)?;
        if let Some(ref desc) = todo.description {
            for line in desc.lines() {
                writeln!(w, "  {}", line)?;
            }
        }
    }

    Ok(())
}

fn write_raw(
    w: &mut impl std::io::Write,
    todo: &todoozy::todo::Todo,
    version: Option<&str>,
) -> std::io::Result<()> {
    // Ref and priority
    writeln!(w, "Ref:         {}", todo.display_ref(16))?;
    writeln!(w, "Priority:    {}", todo.display_priority())?;
    if let Some(v) = version {
        writeln!(w, "Version:     {}", v)?;
    }

    // Dates
    if let Some(date) = todo.creation_date {
        writeln!(w, "Created:     {}", date)?;
    }
    if let Some(date) = todo.completion_date {
        writeln!(w, "Completed:   {}", date)?;
    }

    // Location with line range
    writeln!(w, "Location:    {}", todo.location)?;

    // Tags
    if !todo.tags.is_empty() {
        writeln!(w, "Tags:        {}", todo.display_tags())?;
    }

    // Title
    writeln!(w)?;
    writeln!(w, "Title:")?;
    writeln!(w, "  {}", todo.title)?;

    // Description
    if let Some(ref desc) = todo.description {
        writeln!(w)?;
        writeln!(w, "Description:")?;
        for line in desc.lines() {
            writeln!(w, "  {}", line)?;
        }
    }

    // Metadata
    if !todo.metadata.is_empty() {
        writeln!(w)?;
        writeln!(w, "Metadata:")?;
        for (key, values) in todo.metadata.iter() {
            writeln!(w, "  {}: {}", key, values)?;
        }
    }

    Ok(())
}

fn print_json(todo: &todoozy::todo::Todo, version: Option<&str>) {
    write_json(&mut std::io::stdout(), todo, version).unwrap();
}

#[derive(serde::Serialize)]
struct GroupOutput {
    group: String,
    todos: Vec<serde_json::Value>,
}

fn write_group_json(
    w: &mut impl std::io::Write,
    tag: &str,
    members: &[Todo],
) -> std::io::Result<()> {
    let todos = members
        .iter()
        .map(|t| {
            let mut buf = Vec::new();
            write_json(&mut buf, t, None)?;
            Ok(serde_json::from_slice(&buf).unwrap())
        })
        .collect::<std::io::Result<Vec<serde_json::Value>>>()?;
    let output = GroupOutput {
        group: tag.to_string(),
        todos,
    };
    serde_json::to_writer_pretty(&mut *w, &output)?;
    writeln!(w)?;
    Ok(())
}

#[derive(serde::Serialize)]
struct TodoFullOutput {
    r#ref: String,
    priority: Option<char>,
    creation_date: Option<String>,
    completion_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    file: Option<String>,
    line_number: Option<usize>,
    end_line_number: Option<usize>,
    title: String,
    description: Option<String>,
    tags: Vec<String>,
    metadata: std::collections::HashMap<String, Vec<String>>,
}

fn write_json(
    w: &mut impl std::io::Write,
    todo: &todoozy::todo::Todo,
    version: Option<&str>,
) -> std::io::Result<()> {
    let output = TodoFullOutput {
        r#ref: todo.display_ref(16),
        priority: todo.priority,
        creation_date: todo.creation_date.map(|d| d.to_string()),
        completion_date: todo.completion_date.map(|d| d.to_string()),
        version: version.map(|v| v.to_string()),
        file: todo.location.file_path_string(),
        line_number: Some(todo.location.start_line_num),
        end_line_number: Some(todo.location.end_line_num),
        title: todo.title.clone(),
        description: todo.description.clone(),
        tags: todo.tags.clone(),
        metadata: todo
            .metadata
            .keys()
            .map(|k| (k.clone(), todo.metadata.get(k).unwrap().to_vec()))
            .collect(),
    };

    serde_json::to_writer_pretty(&mut *w, &output)?;
    writeln!(w)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use todoozy::todo::{Location, Metadata, Todo, TodoInfoBuilder};

    #[test]
    fn test_write_raw_format() {
        let mut metadata = Metadata::new();
        metadata.set("depends", "42");
        metadata.set("depends", "41");
        metadata.set("owner", "alice");

        let todo = Todo::new(
            TodoInfoBuilder::default()
                .priority(Some('A'))
                .title("Test todo title".to_string())
                .description(Some("Test description".to_string()))
                .tags(vec!["feature".to_string(), "urgent".to_string()])
                .metadata(metadata)
                .build()
                .unwrap(),
            Location::new(Some("src/main.rs".to_string()), 10, 15),
        );

        let mut buf = Vec::new();
        write_raw(&mut buf, &todo, None).unwrap();
        let output = String::from_utf8(buf).unwrap();

        // Check basic fields
        assert!(output.contains(&format!("Ref:         {}", todo.display_ref(16))));
        assert!(output.contains("Priority:    (A)"));
        assert!(!output.contains("Version:"));
        assert!(output.contains("Location:    src/main.rs:10-15"));
        assert!(output.contains("Tags:        +feature +urgent"));
        assert!(output.contains("Title:"));
        assert!(output.contains("  Test todo title"));
        assert!(output.contains("Description:"));
        assert!(output.contains("  Test description"));

        // Check multi-value metadata is displayed correctly
        assert!(output.contains("Metadata:"));
        assert!(output.contains("depends: 42"));
        assert!(output.contains("depends: 41"));
        assert!(output.contains("owner: alice"));
    }

    #[test]
    fn test_write_json_format() {
        let mut metadata = Metadata::new();
        metadata.set("depends", "42");
        metadata.set("depends", "41");
        metadata.set("owner", "alice");

        let todo = Todo::new(
            TodoInfoBuilder::default()
                .priority(Some('A'))
                .title("Test todo title".to_string())
                .description(Some("Test description".to_string()))
                .tags(vec!["feature".to_string(), "urgent".to_string()])
                .metadata(metadata)
                .build()
                .unwrap(),
            Location::new(Some("src/main.rs".to_string()), 10, 15),
        );

        let mut buf = Vec::new();
        write_json(&mut buf, &todo, None).unwrap();
        let output = String::from_utf8(buf).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();

        // Check basic fields
        assert_eq!(parsed["ref"], todo.display_ref(16));
        assert_eq!(parsed["priority"], "A");
        assert!(parsed.get("version").is_none());
        assert_eq!(parsed["title"], "Test todo title");
        assert_eq!(parsed["description"], "Test description");
        assert_eq!(parsed["file"], "src/main.rs");
        assert_eq!(parsed["line_number"], 10);
        assert_eq!(parsed["end_line_number"], 15);

        // Check tags array
        assert_eq!(parsed["tags"], serde_json::json!(["feature", "urgent"]));

        // Check multi-value metadata is serialized as arrays
        assert_eq!(
            parsed["metadata"]["depends"],
            serde_json::json!(["42", "41"])
        );
        assert_eq!(parsed["metadata"]["owner"], serde_json::json!(["alice"]));
    }
}
