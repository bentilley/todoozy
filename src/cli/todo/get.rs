use super::{OutputFormat, TodoCommand};
use crate::cli::args::{Command, Mode};
use crate::cli::config;
use crate::cli::error;
use crate::cli::tdz::TodoID;
use std::process::ExitCode;

// TODO (B) Support `+name` group addressing with a merged group view +hash-refactor
//
// `tdz todo get +billing` shows a synthetic todo merging all members with
// that tag: locations listed, descriptions merged under `## <title>`
// subtitles, tags unioned. Reuse Todo::display_merged_* (currently backing
// `&<id>` references, which this replaces).
pub const USAGE: &str = r#"Show full details for a specific todo

Usage: tdz todo get [OPTIONS] <ID>

Arguments:
    <ID>    The todo ID to display

Options:
    -a, --all              Search VCS history if not found in filesystem
        --version <REV>    Get todo at a specific commit/tag/branch (implies --all)
        --format <FORMAT>  Output format: raw, json (default: raw)
        --help             Print help
"#;

pub struct TodoGetOptions {
    pub id: TodoID,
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

    let mut id: Option<TodoID> = None;
    let mut format = OutputFormat::Raw;
    let mut include_completed = false;
    let mut version: Option<String> = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('a') | Long("all") => include_completed = true,
            Long("version") => version = Some(parser.value()?.parse()?),
            Long("format") => format = parser.value()?.parse()?,
            Long("help") => return Ok(Mode::Help(USAGE)),
            Value(val) if id.is_none() => {
                id = Some(val.parse()?);
            }
            _ => return Err(arg.unexpected().into()),
        }
    }

    let id = id.ok_or_else(|| error::Error::from("missing ID argument"))?;

    Ok(Mode::Cli(Command::Todo(TodoCommand::Get(TodoGetOptions {
        id,
        format,
        include_completed,
        version,
    }))))
}

pub fn get(conf: &config::Config, opts: &TodoGetOptions) -> error::Result<ExitCode> {
    let tdz = crate::cli::tdz::Tdz::open(conf)?;

    let todo = if let Some(ref version) = opts.version {
        tdz.get_todo_for_version(&opts.id, version)?
    } else if opts.include_completed {
        tdz.get_todo(&opts.id)?
    } else {
        tdz.get_current_todo(&opts.id)?
    };

    match todo {
        Some(todo) => match opts.format {
            OutputFormat::Raw => print_raw(&todo, opts.version.as_deref()),
            OutputFormat::Json => print_json(&todo, opts.version.as_deref()),
        },
        None => {
            let hint = if !opts.include_completed && opts.version.is_none() {
                " (try --all to search history)"
            } else {
                ""
            };
            return Err(format!("Todo #{} not found{}", opts.id, hint).into());
        }
    };

    Ok(ExitCode::SUCCESS)
}

fn print_raw(todo: &todoozy::todo::Todo, version: Option<&str>) {
    write_raw(&mut std::io::stdout(), todo, version).unwrap();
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
