# todoozy

> para todos ;)

CLI for managing todo comment based project management.

> [doozy](https://dictionary.cambridge.org/dictionary/english/doozy)
>
> - something special or unusual, especially something unusually bad

## Features

- **Multi-language support** - Parse TODO comments from 25+ languages including
  Rust, Go, Python, TypeScript, C, C++, C#, Java, Kotlin, Ruby, PHP, Swift,
  SQL, HTML, CSS, SCSS, LESS, Bash, Terraform, and more
- **Rich TODO metadata** - priorities (A-Z), tags (`+project`), and custom
  `key:value` pairs
- **Content-derived refs** - no assigned IDs to maintain; every todo is
  identified by a stable hash of its file path and title, displayed and
  addressed git-style (`a3b8cf`)
- **Tag groups** - address a set of related todos as one: `tdz todo get
  +billing` shows a merged view
- **Standalone todo files** - Dedicated `.tdz` files for TODOs that don't
  belong in source code
- **Interactive TUI** - Full-screen terminal interface for browsing, filtering,
  and managing TODOs
- **Filtering & sorting** - Flexible query expressions to find exactly what you
  need
- **Git integration** - Automatically finds repository root, respects
  .gitignore, and derives creation/completion dates and history from version
  control

## Philosophy

The system of record is your codebase: TODO comments in source files, plus
version control history. Everything todoozy knows is derived from those on
demand — there is no database, no assigned IDs, no bookkeeping files to keep
in sync. Identity is a heuristic (a todo is its file path + title), and
history navigation is only ever as good as the underlying VCS — which, for
git, is very good indeed.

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

# Show full details for a specific todo, addressed by ref prefix,
# path:line, or +tag (merged group view)
tdz todo get a3b8cf
tdz todo get src/main.rs:42
tdz todo get +billing

# Edit or remove a todo
tdz todo edit a3b8cf
tdz todo edit +billing    # opens all member files (quickfix list in vim)
tdz todo remove a3b8cf

# Show the commit history of a todo
tdz todo trace a3b8cf

# List all tags with counts
tdz tag list

# Summary statistics
tdz summary

# Validate todo structure (duplicate titles, legacy #id tokens)
tdz lint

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
| `R`          | Refresh from disk    |

## TODO Comment Format

Todoozy parses TODO comments with a flexible syntax:

```todoozy
TODO [(PRIORITY)] TITLE [+tag] [key:value]

[DESCRIPTION]
```

There are no assigned IDs. A todo is identified by its **ref**: a hash of
its repo-relative file path and title, computed on the fly and displayed
with a git-style prefix. See [Addressing](#addressing).

### Components

| Component   | Format         | Example         | Notes                               |
|-------------|----------------|-----------------|-------------------------------------|
| Priority    | `(A)` to `(Z)` | `(A)` = highest | Any position in the title; only one |
| Tag         | `+` + name     | `+backend`      | Multiple tags allowed               |
| Metadata    | `key:value`    | `assignee:john` | Keys starting with `_` are reserved |
| Description | Comment lines  | see below       | Following comment lines             |

Creation and completion dates are tracked automatically via version control,
not written into the comment.

### Special characters

Words that look like syntax — priorities, `+tags`, `key:value` metadata —
are only special when they appear as bare words. Wrap a word in backticks to
include it in the title or description literally:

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

With priority, metadata, and description:

```rust
// TODO (B) Refactor database layer +backend db:postgresql
//
// The current implementation needs abstraction.
// Create a proper DAO layer with traits.
```

Multiline in block comment:

```go
/* TODO (C) Add caching +performance

   We need to cache API responses to reduce latency.
   Consider using Redis or in-memory cache.
*/
```

Group related todos with a shared tag, then work with them as one:

```python
# TODO (B) Rework billing schema +billing
# TODO Update the DAO tests +billing
```

```bash
tdz todo get +billing   # merged view of both todos
```

### Addressing

Commands that take a todo accept three forms:

| Form        | Example            | Resolves to                                |
|-------------|--------------------|--------------------------------------------|
| ref prefix  | `a3b8cf`           | The todo whose ref starts with the prefix  |
| `path:line` | `src/main.rs:42`   | The todo starting at that line             |
| `+tag`      | `+billing`         | All todos with that tag (group view)       |

Refs are stable as long as the title and file path are: moving a todo within
its file, editing code around it, or adding tags/metadata/description keeps
the ref; renaming the file or editing the title changes it (history
navigation via `trace` follows such changes through git blame).

Two todos in one file with identical titles share a ref. Listings show both;
`get` returns the first with a warning; mutating commands refuse and ask for
`path:line` instead. `tdz lint` warns on duplicate titles.

Without a git repository, everything except history features works: listing,
addressing, groups, editing. Creation/completion dates, `trace`, and `--all`
require git.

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

- **Fields**: `id` (sorts by ref), `title`, `file`, `line_number`, `priority`,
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
