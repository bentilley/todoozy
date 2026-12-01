---
name: tdz
description: Manage TODO comments in a codebase with the `tdz` CLI (todoozy). Use when listing, querying, adding, editing, tracing, or removing TODO comments embedded in source files, or when writing TODO comments in the todoozy format (refs, priorities, tags, metadata).
---

# tdz — TODO comments as project management

`tdz` (todoozy) is a CLI that scans a codebase for specially formatted TODO
comments and treats them as trackable tasks: it filters, sorts, links into
git history, and can edit/remove the comments in place. It supports
25+ languages (Rust, Go, Python, TypeScript, shell, CSS/SCSS/LESS, Terraform,
YAML, Markdown, Makefile, Dockerfile, Java, Protobuf, …) and respects
`.gitignore`. The contract is to add todo comments to VCS to create them, and
delete them to mark them as done.

Todos have no assigned IDs. A todo is identified by its **ref**: a hash of
its repo-relative file path and title, computed on the fly and displayed as
a git-style hex prefix (e.g. `a3b8cf`). Refs stay stable as long as the
title and file path do; `tdz todo trace` follows todos through title edits
and file moves via git blame.

The binary is `tdz`. Verify availability with `tdz --help`.

## TODO comment format

The token is `TODO` by default (configurable via `todo_token` in
`todoozy.json`). General shape:

```
TODO [(PRIORITY)] TITLE [+tag ...] [key:value ...]

[DESCRIPTION]
```

| Component  | Syntax                     | Notes                                             |
|------------|----------------------------|---------------------------------------------------|
| Priority   | `(A)`–`(Z)`                | `(A)` = highest; any position in the title        |
| Tag        | `+project`                 | Tags; `tdz tag list` aggregates them              |
| Metadata   | `key:value`                | e.g. `assignee:john`; keys starting `_` reserved  |
| Body       | following comment lines    | Continuation comment lines become the description |

Words that look like syntax (`+tags`, `key:value` metadata) are only special
as bare words. To include one literally in a title or description, wrap it in
backticks — it is kept like a Markdown code span: `` `+billing` `` stays in
the title instead of becoming a tag. Tag names may contain any characters
except whitespace, backticks, and colons.

Examples:

```rust
// TODO Fix the login bug
// TODO (B) Refactor database layer +backend db:postgresql
//
// The current implementation needs abstraction.
```

```go
/* TODO (C) Add caching +performance

   Cache API responses to reduce latency.
*/
```

```python
# TODO (B) Rework billing schema +billing
# TODO Also update the DAO tests +billing
```

When you write TODO comments: include meaningful `+tags`, use `key:value`
metadata sparingly, keep the title on the first line, put longer explanation in
following comment lines. Give todos distinctive titles — a todo's ref is
derived from its title + file path, so identical titles in one file collide.
Group related todos with a shared `+tag` rather than numbering them - useful
for larger projects, or work items that span multiple files.

## CLI usage

The `tdz` CLI commands all support --help to explain usage / syntax, etc.

Specifically, see `tdz todo list --help` for full filter / sort syntax and
options (also referenced from `tdz todo --help`).

Commands that take a todo accept three address forms:

| Form        | Example            | Resolves to                            |
|-------------|--------------------|----------------------------------------|
| ref prefix  | `a3b8cf`           | The todo whose ref starts with it      |
| `path:line` | `src/main.rs:42`   | The todo starting at that line         |
| `+tag`      | `+billing`         | All todos with that tag (a group)      |

### Notes

- To "complete" a todo, remove it (`tdz todo remove`) — its completion is
  recorded by version control. Prefer asking the user before removing, unless
  removal was requested.
- `tdz todo get +tag` shows a merged group view; `tdz todo edit +tag` opens
  all member files (with a quickfix list in vim-style editors).
- `tdz todo trace <ref>` shows the commit history of a todo.
- `tdz lint` flags duplicate titles (colliding refs) and legacy `#id`/`&id`
  tokens.
- Standalone `.tdz` files are also scanned: a line starting with `# TODO `
  defines a todo, following lines are its description.
- Without a git repository, history features (`trace`, `--all`, dates) are
  unavailable; everything else works.

## Configuration

`todoozy.json` at the repository root (all fields optional):

```json
{
  "exclude": ["vendor", "node_modules"],
  "filter": "priority>=z",
  "sorter": "priority:asc > creation_date:desc",
  "todo_token": null
}
```

- `exclude` — paths skipped when scanning (also `-E "a,b"` on the CLI).
- `filter` / `sorter` — defaults applied to listings (override with `-f`/`-s`;
  pass an empty string to unset).
- `todo_token` — comment keyword to scan for (default `TODO`).
