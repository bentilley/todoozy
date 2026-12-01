# todoozy

> para todos ;)

CLI for managing todo comment based project management.

> [doozy](https://dictionary.cambridge.org/dictionary/english/doozy)
>
> - something special or unusual, especially something unusually bad

<!-- TODO (B) Rewrite docs for hash refs +hash-refactor

Breaking change: drop the #ID/&ref syntax sections and numeric-ID examples;
document ref addressing (hash prefix, path:line, `+tag` group view), the UX
conveniences (positional list filters, bare-get picker, todo done), the
widened tag charset, and non-VCS degradation (live-todo features work, no
history features or dates).
-->

## Features

- **Multi-language support** - Parse TODO comments from 25+ languages including
  Rust, Go, Python, TypeScript, C, C++, C#, Java, Kotlin, Ruby, PHP, Swift,
  SQL, HTML, CSS, SCSS, LESS, Bash, Terraform, and more
- **Rich TODO metadata** - IDs, references, priorities (A-Z), tags
  (`+project`), and custom `key:value` pairs
- **Standalone todo files** - Dedicated `.tdz` files for TODOs that don't
  belong in source code
- **Interactive TUI** - Full-screen terminal interface for browsing, filtering,
  and managing TODOs
- **Filtering & sorting** - Flexible query expressions to find exactly what you
  need
- **Auto-import** - Automatically assign tracking IDs to untracked TODOs
- **Git integration** - Automatically finds repository root, respects
  .gitignore, and derives creation/completion dates and history from version
  control

## Installation

Build from source using Cargo:

```bash
cargo install --path .
```

The binary `tdz` will be available in your cargo `bin` directory.

## Usage

### Basic Commands

```bash
# Launch interactive TUI (default)
tdz

# List todos in compact table format
tdz todo list

# Show full details for a specific todo
tdz todo get 42

# Assign IDs to untracked TODOs
tdz todo add --all
tdz todo add --location src/main.rs:42

# Edit or remove a todo
tdz todo edit 42
tdz todo remove 42

# Show the commit history of a todo
tdz todo trace 42

# Restore the todo store from VCS history
tdz todo import

# List all tags with counts
tdz tag list

# Summary statistics
tdz summary

# Validate todo structure (duplicate IDs, orphan references)
tdz lint
tdz lint --fix

# Filter and sort (see 'tdz todo list --help' for full syntax)
tdz todo list -f "priority=A"
tdz todo list -s "priority:asc > creation_date:desc"

# Machine-readable output
tdz todo list --format json

# Exclude paths (TUI)
tdz -E "vendor,node_modules"
```

### TUI Keyboard Shortcuts

| Key          | Action               |
|--------------|----------------------|
| `q` / `Esc`  | Exit / deselect      |
| `j` / `↓`    | Next TODO            |
| `k` / `↑`    | Previous TODO        |
| `g` / `Home` | First TODO           |
| `G` / `End`  | Last TODO            |
| `h` / `←`    | Scroll left          |
| `l` / `→`    | Scroll right         |
| `0`          | Deselect             |
| `Space`      | Toggle status        |
| `Enter`      | View TODO details    |
| `e`          | Edit TODO in editor  |
| `d`          | Remove TODO          |
| `f`          | Filter TODOs         |
| `F`          | Reset filter         |
| `s`          | Sort TODOs           |
| `S`          | Reset sort           |
| `i`          | Import selected TODO |
| `I`          | Import all TODOs     |
| `R`          | Refresh from disk    |

## TODO Comment Format

Todoozy parses TODO comments with a flexible syntax:

```todoozy
TODO [#ID] [(PRIORITY)] TITLE [+tag] [key:value]

[DESCRIPTION]
```

### Components

| Component   | Format         | Example         | Notes                              |
|-------------|----------------|-----------------|------------------------------------|
| Primary ID  | `#` + number   | `#42`           | Assigned by `tdz todo add`         |
| Reference   | `&` + number   | `&42`           | Links a comment to todo `#42`      |
| Priority    | `(A)` to `(Z)` | `(A)` = highest | Follows the ID                     |
| Tag         | `+` + name     | `+backend`      | Multiple tags allowed              |
| Metadata    | `key:value`    | `assignee:john` | Keys starting with `_` are reserved |
| Description | Comment lines  | see below       | Following comment lines            |

Creation and completion dates are tracked automatically via version control,
not written into the comment.

### Special characters

Words that look like syntax — `+tags`, `key:value` metadata, `#`/`&`
references — are only special when they appear as bare words. Wrap a word in
backticks to include it in the title or description literally:

```rust
// TODO (B) Update the `+billing` migration guide docs:internal
```

Here `` `+billing` `` stays part of the title (backticks included, like
Markdown code spans) instead of becoming a tag, while `docs:internal` is
still parsed as metadata. Tag names may contain any characters except
whitespace, backticks, and colons.

### Examples

Simple TODO:

```rust
// TODO Fix the login bug
```

With priority and tags:

```rust
// TODO (A) Implement authentication +backend +security
```

Tracked todo with metadata and description:

```rust
// TODO #15 (B) Refactor database layer +backend db:postgresql
//
// The current implementation needs abstraction.
// Create a proper DAO layer with traits.
```

Multiline in block comment:

```go
/* TODO #23 (C) Add caching +performance

   We need to cache API responses to reduce latency.
   Consider using Redis or in-memory cache.
*/
```

A reference to another todo:

```python
# TODO &15 Also update the DAO tests +backend
```

### Standalone `.tdz` files

Files with a `.tdz` extension use a Markdown-like format: a line starting
with `# TODO ` defines a todo, and following lines form its description:

```todoozy
# TODO (B) Write contributor docs +docs

Cover the comment format, filters, and sorters.
```

## Supported Languages

| Language   | Extensions / Filenames                                |
|------------|-------------------------------------------------------|
| Bash       | `.bash` (+ shebang)                                   |
| C          | `.c`, `.h`                                            |
| C++        | `.cc`, `.cpp`, `.cxx`, `.hh`, `.hpp`, `.hxx`          |
| C#         | `.cs`                                                 |
| CSS        | `.css`                                                |
| Dockerfile | `Dockerfile`, `.dockerfile`                           |
| Go         | `.go`                                                 |
| HTML       | `.html`, `.htm`                                       |
| Java       | `.java`                                               |
| JavaScript | `.js`, `.jsx`                                         |
| Kotlin     | `.kt`, `.kts`                                         |
| Ksh        | `.ksh` (+ shebang)                                    |
| LESS       | `.less`                                               |
| Makefile   | `Makefile`, `makefile`, `GNUmakefile`, `.mk`          |
| Markdown   | `.md`                                                 |
| PHP        | `.php`                                                |
| Protobuf   | `.proto`                                              |
| Python     | `.py`                                                 |
| Ruby       | `.rb`                                                 |
| Rust       | `.rs`                                                 |
| SCSS       | `.scss`                                               |
| Shell      | `.sh` (+ shebang)                                     |
| SQL        | `.sql`                                                |
| Swift      | `.swift`                                              |
| Terraform  | `.tf`                                                 |
| Todoozy    | `.tdz`                                                |
| TypeScript | `.ts`, `.tsx`                                         |
| YAML       | `.yaml`, `.yml`                                       |
| Zsh        | `.zsh` (+ shebang)                                    |

## Configuration

Todoozy uses a `todoozy.json` file in your repository root (all fields
optional):

```json
{
  "exclude": ["vendor", "node_modules"],
  "filter": "priority>=z",
  "sorter": "priority:asc > creation_date:desc",
  "todo_token": null
}
```

| Field        | Description                                  |
|--------------|----------------------------------------------|
| `exclude`    | Paths to exclude from scanning               |
| `filter`     | Default filter expression                    |
| `sorter`     | Default sort expression                      |
| `todo_token` | Comment keyword to scan for (default `TODO`) |

Issued todo IDs are tracked in `.tdz/ids` at the repository root; commit this
file so IDs stay stable across machines.

### Filter Syntax

`<property><relation><value>`, combined with `and`, `or`, `not`, and
parentheses.

- **Properties**: `file`, `priority`, `tag`, `creation_date`,
  `completion_date`
- **Relations**: `=`, `!=`, `>`, `>=`, `<`, `<=`
- **Values**: priority letter (`A` highest, so `priority>B` means *higher*
  than B), date (`YYYY-MM-DD`), tag name, or file path

```bash
priority=A
tag=backend
creation_date>=2024-03-01
(priority=A or priority=B) and tag=backend
not tag=personal
```

### Sort Syntax

`<field>[:asc|:desc]`, chained with `>` (left-to-right precedence). Direction
defaults to `asc`.

- **Fields**: `id`, `title`, `file`, `line_number`, `priority`,
  `creation_date`, `completion_date`
- **Special**: `tag:<name>` sorts todos that have the tag first

```bash
priority:asc
priority:asc > creation_date:desc
tag:backend > file:asc > line_number:asc
```

## Objectives

As a user I want to...

- ...view TODO comments in my codebase;
- ...interact with my codebase via TODO comments (e.g. jump to them, delete
  them if done, etc.);
- ...view previous TODO comments stored in version control history;
- ...run queries over current and history todos;
- ...sync these todos with external project management tool (e.g. Github
  Issues);
