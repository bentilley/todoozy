pub mod list;

use super::args::Mode;
use super::error;

pub const USAGE: &str = r#"Manage tags

Usage: tdz tag <COMMAND>

Commands:
    list    List all tags with counts

Options:
    --help  Print help
"#;

pub enum TagCommand {
    List(list::TagListOptions),
}

pub use list::list;

pub fn parse_cmd(mut parser: lexopt::Parser) -> error::Result<Mode> {
    use lexopt::prelude::*;

    match parser.next()? {
        Some(Value(val)) if val == "list" => list::parse_opts(parser),
        Some(Long("help")) => Ok(Mode::Help(USAGE)),
        Some(Value(other)) => {
            Err(format!("unknown tag action '{}'", other.to_string_lossy()).into())
        }
        _ => Err("missing tag action (e.g., 'list')".into()),
    }
}

// TODO (C) Implement `tdz tag add` and `tdz tag remove` commands +cli +project
//
// Top-level tag mutation commands, next to the existing `tdz tag list`.
// Addressing, semantics, and prerequisites:
//
//   tdz tag add <ADDRESS> <TAG> [--commit]
//   tdz tag remove <ADDRESS> <TAG> [--commit]
//
// ADDRESS is a todo address: ref prefix, path:line, or a `+tag` group (a group
// address retags every member in one pass). <TAG> accepts an optional
// leading '+': store without it.
//
// Semantics:
// - Edits the todo's comment header line to add/remove the tag, e.g.
//   `// TODO (B) Fix login +billing +done`.
// - Adding an existing tag is an idempotent no-op; removing an absent tag
//   is a no-op (not an error), so scripts stay safe.
// - Group addressing skips members whose tags would not change, and reports
//   a summary (N updated, M already in the requested state).
// - --commit stages exactly the comment edit via the synthetic patch and
//   commits with `docs(tdz): tag <ref> +<tag>`.
//
// Requires the comment-edit primitives: see the TODO "Generalize comment
// editing: Tdz::edit_todo and GitBackend::stage_todo_edit" in src/tdz.rs.
//
// Why this matters: a closed-with-comment workflow is built from these
// primitives - `tdz tag add <ref> done --commit` keeps the comment in the
// file with a `+done` marker, and `tdz todo list -f 'not tag=done'` (or the
// `filter` key in todoozy.json) keeps closed todos out of default views.
// No tag name is reserved by tdz, and tags never affect a todo's ref
// (path + title), so the edit cannot lose a todo's history.
