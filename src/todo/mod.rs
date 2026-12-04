pub mod address;
pub mod editor;
pub mod error;
pub mod filter;
pub mod parser;
pub mod sort;
pub mod syntax;

use derive_builder::Builder;
use std::fs::File;
use std::io::{prelude::*, BufReader, BufWriter};
use std::path::PathBuf;

use crate::fs::FileTypeAwarePath;

use tempfile::NamedTempFile;

use std::collections::HashMap;
use std::hash::Hasher;

pub use error::Result;
pub use syntax::{TodoInfo, TodoInfoBuilder};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata(HashMap<String, Vec<String>>);

impl Metadata {
    pub fn new() -> Self {
        Metadata(HashMap::new())
    }

    /// Returns all values for the given key.
    pub fn get(&self, key: &str) -> Option<&[String]> {
        self.0.get(key).map(|v| v.as_slice())
    }

    /// Appends a value for the given key. Multiple values can be set for the same key.
    pub fn set(&mut self, key: &str, value: &str) {
        self.0
            .entry(key.to_string())
            .or_default()
            .push(value.to_string());
    }

    /// Returns an iterator over all (key, value) pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0
            .iter()
            .flat_map(|(k, vs)| vs.iter().map(move |v| (k, v)))
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }
}

// TODO (E) Deprecate in-comment created/completed dates +model +vcs
//
// With VCS integration providing accurate created/completed dates from git
// history, the in-comment date fields become redundant:
//
//   `// TODO #43 (A) 2024-08-05 Fix bug   <- 2024-08-05 is duplicating git info`
//
// Options:
// 1. Remove date parsing entirely (breaking change)
// 2. Keep parsing but ignore in favor of VCS dates (silent deprecation)
// 3. Keep as optional override (explicit > inferred)
//
// Recommendation: Option 2 initially, then Option 1 in a future major version.
// Display VCS dates in UI/CLI, but don't break existing TODOs that have dates.

impl FromIterator<(std::string::String, std::string::String)> for Metadata {
    fn from_iter<I: IntoIterator<Item = (std::string::String, std::string::String)>>(
        iter: I,
    ) -> Self {
        let mut metadata = Metadata::new();
        for (key, value) in iter {
            metadata.set(&key, &value);
        }
        metadata
    }
}

/// Normalize a todo's file path for ref hashing: strip leading `./` components, and for absolute
/// paths attempt to make them repo-relative via git repo discovery, so refs are stable across
/// machines/checkouts and match between the fs and VCS providers.
pub fn normalize_ref_path(path: &std::path::Path) -> PathBuf {
    use std::path::Component;

    if path.is_absolute() {
        if let Ok(repo) = git2::Repository::discover(path) {
            if let Some(workdir) = repo.workdir() {
                if let Ok(rel) = path.strip_prefix(workdir) {
                    return rel.to_path_buf();
                }
            }
        }
        return path.to_path_buf();
    }

    path.components()
        .skip_while(|c| matches!(c, Component::CurDir))
        .collect()
}

/// Shortest ref prefix length (hex chars) that distinguishes all the given hashes. Fully-colliding
/// hashes (identical titles in one file) report full length.
pub fn unique_ref_prefix_len(hashes: &[u64]) -> usize {
    let mut hexes: Vec<String> = hashes.iter().map(|h| format!("{:016x}", h)).collect();
    hexes.sort();

    let mut len = 1;
    for pair in hexes.windows(2) {
        let common = pair[0]
            .bytes()
            .zip(pair[1].bytes())
            .take_while(|(a, b)| a == b)
            .count();
        if common >= len {
            len = (common + 1).min(16);
        }
    }
    len
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Location {
    pub file_path: Option<PathBuf>,
    pub start_line_num: usize,
    pub end_line_num: usize,
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let file_display = self.file_location_prefix();
        if self.start_line_num == self.end_line_num {
            return write!(f, "{}{}", file_display, self.start_line_num);
        }
        write!(
            f,
            "{}{}-{}",
            file_display, self.start_line_num, self.end_line_num
        )
    }
}

impl Location {
    pub fn new<P: Into<PathBuf>>(
        file: Option<P>,
        line_number: usize,
        end_line_number: usize,
    ) -> Self {
        Location {
            file_path: file.map(Into::into),
            start_line_num: line_number,
            end_line_num: end_line_number,
        }
    }

    fn file_location_prefix(&self) -> String {
        self.file_path
            .as_ref()
            .map_or("".to_string(), |p| format!("{}:", p.display()))
    }

    pub fn from_file_line<P: Into<PathBuf>>(file: Option<P>, line_number: usize) -> Self {
        Location {
            file_path: file.map(Into::into),
            start_line_num: line_number,
            end_line_num: line_number,
        }
    }

    pub fn file_path_string(&self) -> Option<String> {
        self.file_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
    }

    pub fn display_start(&self) -> String {
        format!("{}{}", self.file_location_prefix(), self.start_line_num)
    }

    pub fn load(&self, parser: &parser::TodoParser) -> Result<Todo> {
        let file_path = self
            .file_path
            .as_ref()
            .ok_or("Cannot load: No file path in location")?;

        let path = file_path.as_path();
        let file_type = path
            .get_filetype_from_name()
            .ok_or_else(|| format!("Cannot load: Unknown file type for {}", path.display()))?;

        let file = File::open(path)
            .map_err(|e| format!("Cannot load: Failed to open file {}: {}", path.display(), e))?;
        let reader = BufReader::new(file);

        // Extract lines from start to end (1-indexed)
        let lines: Vec<String> = reader
            .lines()
            .enumerate()
            .filter_map(|(i, line)| {
                let line_num = i + 1;
                if line_num >= self.start_line_num && line_num <= self.end_line_num {
                    line.ok()
                } else {
                    None
                }
            })
            .collect();

        let text = lines.join("\n");

        match parser.parse_text(&text, file_type).pop() {
            Some(todo) => Ok(todo),
            None => Err(format!(
                "Cannot load: No TODO found at {}:{}",
                path.display(),
                self.start_line_num
            )
            .into()),
        }
    }
}

/// How a todo relates to version control history.
///
/// The VCS reports status as far as its own data goes: anything it returns from history is
/// `Committed` by definition. A fresher source (e.g. the worktree scan, which knows the
/// worktree-vs-HEAD relation) overrides where it has better information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitStatus {
    /// Recorded in the VCS. For worktree todos: present in HEAD at the same path (matched by title
    /// or line).
    #[default]
    Committed,
    /// Present in HEAD, but the file has uncommitted changes, line numbers may not line up.
    Dirty,
    /// Only exists in the worktree (or its file is untracked) — it is not in vcs history yet.
    WorktreeOnly,
}

#[derive(Builder, Clone, Debug, Default, PartialEq)]
pub struct Todo {
    #[builder(default)]
    pub priority: Option<char>,
    /// Priorities beyond the first from parsing. For reporting.
    #[builder(default)]
    pub extra_priorities: Vec<char>,
    #[builder(default)]
    pub completion_date: Option<chrono::DateTime<chrono::Utc>>,
    #[builder(default)]
    pub creation_date: Option<chrono::DateTime<chrono::Utc>>,
    /// Whether the todo stands in VCS history.
    #[builder(default)]
    pub commit_status: Option<CommitStatus>,

    #[builder(default)]
    pub title: String,
    #[builder(default)]
    pub description: Option<String>,

    #[builder(default)]
    pub tags: Vec<String>,
    #[builder(default)]
    pub metadata: Metadata,

    #[builder(default)]
    pub location: Location,
}

impl TryFrom<crate::lang::RawTodo> for Todo {
    type Error = String;

    fn try_from(raw_todo: crate::lang::RawTodo) -> std::result::Result<Self, Self::Error> {
        let (start, end, text) = raw_todo;
        let location = Location::new(None::<PathBuf>, start, end);
        let info = syntax::TodoInfo::try_from(text.as_str()).map_err(|e| format!("{}", e))?;
        Ok(Todo::new(info, location))
    }
}

impl Todo {
    pub fn new(info: syntax::TodoInfo, location: Location) -> Self {
        Todo {
            priority: info.priority,
            extra_priorities: info.extra_priorities,
            completion_date: None,
            commit_status: None,
            creation_date: None,
            title: info.title,
            description: info.description,
            tags: info.tags,
            metadata: info.metadata,
            location,
        }
    }

    /// The todo's ref: a stable identifier derived from its content.
    ///
    /// xxh64 (fixed algorithm — refs are user-facing and live in commit
    /// messages, scripts, and shell history) over the repo-relative file
    /// path and title. Line numbers are deliberately excluded: they drift
    /// as code above the todo changes. Tags, metadata, and description are
    /// excluded for the same reason. Identical titles in one file collide
    /// fully; `path:line` addressing disambiguates.
    pub fn ref_hash(&self) -> u64 {
        use xxhash_rust::xxh64::Xxh64;
        let mut h = Xxh64::new(0);
        if let Some(ref p) = self.location.file_path {
            h.write(normalize_ref_path(p).to_string_lossy().as_bytes());
        }
        h.write(&[0]);
        h.write(self.title.as_bytes());
        h.finish()
    }

    /// Full 16-hex-char ref, or the first `len` chars of it.
    ///
    /// Display-only; resolving a prefix against a snapshot is the caller's
    /// job (see `unique_ref_prefix_len`).
    pub fn display_ref(&self, len: usize) -> String {
        format!("{:016x}", self.ref_hash())[..len.clamp(1, 16)].to_string()
    }

    pub fn remove(&self) -> Result<()> {
        let file_path = self
            .location
            .file_path
            .as_ref()
            .ok_or("Cannot remove: No file path in location")?;

        let file = File::open(file_path)?;
        let reader = BufReader::new(file);
        let tmp_file = NamedTempFile::new()?;
        let mut writer = BufWriter::new(tmp_file.as_file());

        for (i, line) in reader.lines().enumerate() {
            let line_num = i + 1;
            let content = line?;
            if line_num >= self.location.start_line_num && line_num <= self.location.end_line_num {
                continue;
            }
            writeln!(writer, "{}", content)?;
        }

        writer.flush()?;
        std::fs::copy(tmp_file.path(), file_path)?;
        Ok(())
    }

    pub fn editor_command(&self) -> Result<editor::EditorCommand> {
        let file_path = self
            .location
            .file_path
            .as_ref()
            .ok_or("Cannot edit: No file path in location")?;
        Ok(editor::EditorCommand::from_env()?
            .with_location(file_path, self.location.start_line_num))
    }

    pub fn display_priority(&self) -> String {
        match self.priority {
            Some(priority) => format!("({})", priority),
            None => "(Z)".to_string(),
        }
    }

    pub fn display_tags(&self) -> String {
        self.tags
            .iter()
            .map(|t| format!("+{}", t))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }

    /// Load TODO content from its source file location.
    ///
    /// This reads the file at `self.location.file_path`, extracts the lines from `start_line_num`
    /// to `end_line_num`, parses that text to get the TODO content, and updates this Todo's fields
    /// (title, priority, tags, etc.).
    ///
    /// Lifecycle data (creation_date, completion_date) is preserved.
    pub fn load(&mut self, parser: &parser::TodoParser) -> Result<()> {
        let loaded = self.location.load(parser)?;
        self.priority = loaded.priority;
        self.title = loaded.title;
        self.description = loaded.description;
        self.tags = loaded.tags;
        self.metadata = loaded.metadata;
        Ok(())
    }
}

impl std::fmt::Display for Todo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let completed_marker = if self.completion_date.is_some() {
            "[x]"
        } else {
            "[ ]"
        };
        let created_date_str = self
            .creation_date
            .map_or("          ".to_string(), |d| format!("{}", d));
        write!(
            f,
            "{} ({}) {} {} {} {}",
            completed_marker,
            created_date_str,
            self.display_ref(6),
            self.display_priority(),
            self.title,
            self.display_tags()
        )
    }
}

/// A flat collection of todos.
///
/// Tolerates ref collisions (identical titles in one file): todos are never
/// keyed on or dropped by ref. Lookups go through `by_ref_prefix`, and
/// callers decide how to surface ambiguity.
#[derive(Clone, Default)]
pub struct Todos {
    todos: Vec<Todo>,
}

impl Todos {
    pub fn len(&self) -> usize {
        self.todos.len()
    }

    pub fn is_empty(&self) -> bool {
        self.todos.is_empty()
    }

    /// Returns an iterator over all todos.
    pub fn iter(&self) -> impl Iterator<Item = &Todo> {
        self.todos.iter()
    }

    /// All todos whose ref starts with the given hex prefix
    /// (case-insensitive). An empty result also covers invalid input
    /// (non-hex or over-long prefixes).
    pub fn by_ref_prefix(&self, prefix: &str) -> Vec<&Todo> {
        if prefix.is_empty() || prefix.len() > 16 {
            return Vec::new();
        }
        let prefix = prefix.to_ascii_lowercase();
        if !prefix.chars().all(|c| c.is_ascii_hexdigit()) {
            return Vec::new();
        }
        self.todos
            .iter()
            .filter(|t| t.display_ref(prefix.len()) == prefix)
            .collect()
    }

    // /// Returns a sorted Vec of all todos (primaries + unimported)
    // pub fn sorted<F>(&self, sorter: F) -> Vec<&Todo>
    // where
    //     F: Fn(&Todo, &Todo) -> std::cmp::Ordering,
    // {
    //     let mut todos: Vec<&Todo> = self.iter().collect();
    //     todos.sort_by(|a, b| sorter(a, b));
    //     todos
    // }

    /// Consumes self and returns a sorted Vec of all todos
    pub fn into_sorted<F>(self, sorter: F) -> Vec<Todo>
    where
        F: Fn(&Todo, &Todo) -> std::cmp::Ordering,
    {
        let mut all: Vec<Todo> = self.into();
        all.sort_by(sorter);
        all
    }

    pub fn apply_filter<F>(&mut self, filter: F)
    where
        F: Fn(&Todo) -> bool,
    {
        self.todos.retain(filter);
    }

    /// Merge another Todos into this one.
    pub fn merge(&mut self, other: Todos) {
        self.todos.extend(other.todos);
    }

    /// Ref display prefix length for this collection: the shortest prefix that distinguishes every
    /// todo, raised to at least `min` so refs keep a uniform, stable shape.
    pub fn ref_prefix_len(&self, min: usize) -> usize {
        let hashes: Vec<u64> = self.iter().map(|t| t.ref_hash()).collect();
        unique_ref_prefix_len(&hashes).max(min).min(16)
    }
}

impl From<Vec<Todo>> for Todos {
    fn from(todos: Vec<Todo>) -> Self {
        Self { todos }
    }
}

impl From<Todos> for Vec<Todo> {
    fn from(todos: Todos) -> Self {
        todos.todos
    }
}

impl IntoIterator for Todos {
    type Item = Todo;
    type IntoIter = std::vec::IntoIter<Todo>;

    fn into_iter(self) -> Self::IntoIter {
        self.todos.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use syntax::TodoInfoBuilder;

    fn ref_todo(path: &str, title: &str) -> Todo {
        let mut todo = Todo::new(
            TodoInfoBuilder::default()
                .title(title.to_string())
                .build()
                .unwrap(),
            Location::new(Some(path), 10, 12),
        );
        todo.priority = Some('B');
        todo.tags = vec!["backend".to_string()];
        todo.metadata.set("assignee", "john");
        todo.description = Some("some longer explanation".to_string());
        todo
    }

    #[test]
    fn test_ref_hash_stable_across_line_moves() {
        let mut moved = ref_todo("src/main.rs", "fix the bug");
        moved.location.start_line_num = 87;
        moved.location.end_line_num = 90;
        assert_eq!(
            ref_todo("src/main.rs", "fix the bug").ref_hash(),
            moved.ref_hash()
        );
    }

    #[test]
    fn test_ref_hash_ignores_annotations() {
        // Priority, tags, metadata, description never affect the ref.
        let mut bare = ref_todo("src/main.rs", "fix the bug");
        bare.priority = None;
        bare.tags.clear();
        bare.metadata = Metadata::new();
        bare.description = None;
        assert_eq!(
            ref_todo("src/main.rs", "fix the bug").ref_hash(),
            bare.ref_hash()
        );
    }

    #[test]
    fn test_ref_hash_changes_with_title_and_path() {
        let base = ref_todo("src/main.rs", "fix the bug").ref_hash();
        assert_ne!(
            base,
            ref_todo("src/main.rs", "fix the other bug").ref_hash()
        );
        assert_ne!(base, ref_todo("src/lib.rs", "fix the bug").ref_hash());
    }

    #[test]
    fn test_ref_hash_normalizes_dot_prefix() {
        assert_eq!(
            ref_todo("./src/main.rs", "fix the bug").ref_hash(),
            ref_todo("src/main.rs", "fix the bug").ref_hash()
        );
    }

    #[test]
    fn test_display_ref() {
        let todo = ref_todo("src/main.rs", "fix the bug");
        assert_eq!(todo.display_ref(16).len(), 16);
        assert_eq!(todo.display_ref(6).len(), 6);
        assert!(todo.display_ref(16).starts_with(&todo.display_ref(6)));
        assert_eq!(todo.display_ref(99).len(), 16); // clamped to full length
    }

    #[test]
    fn test_unique_ref_prefix_len() {
        let h = |s: &str| u64::from_str_radix(s, 16).unwrap();
        // Distinct immediately: a single char suffices.
        assert_eq!(
            unique_ref_prefix_len(&[h("a000000000000000"), h("b000000000000000")]),
            1
        );
        // Shared prefix: extend past it.
        assert_eq!(
            unique_ref_prefix_len(&[h("abcdef0000000000"), h("abcdef1000000000")]),
            7
        );
        // Full collision: full length.
        assert_eq!(
            unique_ref_prefix_len(&[h("abcdef1000000000"), h("abcdef1000000000")]),
            16
        );
        // Empty and singleton inputs need just one char.
        assert_eq!(unique_ref_prefix_len(&[]), 1);
        assert_eq!(unique_ref_prefix_len(&[h("a000000000000000")]), 1);
    }

    #[test]
    fn test_ref_prefix_len_applies_min() {
        let todos: Todos = vec![
            ref_todo("src/main.rs", "fix the bug"),
            ref_todo("src/lib.rs", "fix the bug"),
        ]
        .into();
        // Unique prefix is 1, but the display floor wins...
        assert_eq!(todos.ref_prefix_len(6), 6);
        // ...clamped to full hash length.
        assert_eq!(todos.ref_prefix_len(99), 16);
    }

    #[test]
    fn test_todos() {
        let todos: Todos = vec![
            Todo::new(
                TodoInfoBuilder::default().build().unwrap(),
                Location::default(),
            ),
            Todo::new(
                TodoInfoBuilder::default().build().unwrap(),
                Location::default(),
            ),
        ]
        .into();
        assert_eq!(todos.len(), 2);
    }

    #[test]
    fn test_metadata_get_missing_key() {
        let metadata = Metadata::new();
        assert_eq!(metadata.get("nonexistent"), None);
    }

    #[test]
    fn test_metadata_single_value() {
        let mut metadata = Metadata::new();
        metadata.set("key", "value");

        assert_eq!(
            metadata.get("key"),
            Some(vec!["value".to_string()].as_slice())
        );
        assert!(metadata.contains_key("key"));
        assert!(!metadata.is_empty());
        assert_eq!(metadata.len(), 1);
    }

    #[test]
    fn test_metadata_multi_value() {
        let mut metadata = Metadata::new();
        metadata.set("depends", "42");
        metadata.set("depends", "41");
        metadata.set("depends", "40");

        assert_eq!(metadata.len(), 1);
        assert_eq!(
            metadata.keys().collect::<Vec<_>>(),
            vec![&"depends".to_string()]
        );

        assert_eq!(
            metadata.get("depends"), // get() returns values in insertion order
            Some(vec!["42".to_string(), "41".to_string(), "40".to_string()].as_slice())
        );
    }

    #[test]
    fn test_metadata_iter_flattens() {
        let mut metadata = Metadata::new();
        metadata.set("depends", "42");
        metadata.set("depends", "41");
        metadata.set("owner", "alice");

        assert_eq!(metadata.len(), 2);
        let keys = metadata.keys().collect::<Vec<_>>();
        assert_eq!(keys.contains(&&"depends".to_string()), true);
        assert_eq!(keys.contains(&&"owner".to_string()), true);

        let pairs: Vec<_> = metadata.iter().collect();
        assert_eq!(pairs.len(), 3);
    }

    #[test]
    fn test_metadata_from_iterator() {
        let metadata: Metadata = vec![
            ("key1".to_string(), "value1".to_string()),
            ("key1".to_string(), "value2".to_string()),
            ("key2".to_string(), "value3".to_string()),
        ]
        .into_iter()
        .collect();

        assert_eq!(metadata.len(), 2);
        let keys = metadata.keys().collect::<Vec<_>>();
        assert_eq!(keys.contains(&&"key1".to_string()), true);
        assert_eq!(keys.contains(&&"key2".to_string()), true);

        assert_eq!(
            metadata.get("key1"),
            Some(vec!["value1".to_string(), "value2".to_string()].as_slice())
        );
        assert_eq!(metadata.get("key2").unwrap()[0], "value3");
    }

    #[test]
    fn test_todos_iter() {
        let todos: Todos = vec![
            Todo::new(
                TodoInfoBuilder::default()
                    .title("Primary 1".to_string())
                    .build()
                    .unwrap(),
                Location::default(),
            ),
            Todo::new(
                TodoInfoBuilder::default()
                    .title("Unimported".to_string())
                    .build()
                    .unwrap(),
                Location::default(),
            ),
        ]
        .into();

        let titles: Vec<_> = todos.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles.len(), 2);
        assert!(titles.contains(&"Primary 1"));
        assert!(titles.contains(&"Unimported"));
    }

    #[test]
    fn test_todos_into_sorted() {
        let todos: Todos = vec![
            Todo::new(
                TodoInfoBuilder::default()
                    .title("C".to_string())
                    .build()
                    .unwrap(),
                Location::default(),
            ),
            Todo::new(
                TodoInfoBuilder::default()
                    .title("A".to_string())
                    .build()
                    .unwrap(),
                Location::default(),
            ),
            Todo::new(
                TodoInfoBuilder::default()
                    .title("B".to_string())
                    .build()
                    .unwrap(),
                Location::default(),
            ),
        ]
        .into();

        let sorted = todos.into_sorted(|a, b| a.title.cmp(&b.title));
        assert_eq!(sorted.len(), 3);
        assert_eq!(sorted[0].title, "A");
        assert_eq!(sorted[1].title, "B");
        assert_eq!(sorted[2].title, "C");
    }

    #[test]
    fn test_todos_apply_filter() {
        let mut todos: Todos = vec![
            Todo::new(
                TodoInfoBuilder::default()
                    .priority(Some('A'))
                    .build()
                    .unwrap(),
                Location::default(),
            ),
            Todo::new(
                TodoInfoBuilder::default()
                    .priority(Some('C'))
                    .build()
                    .unwrap(),
                Location::default(),
            ),
            Todo::new(
                TodoInfoBuilder::default()
                    .priority(Some('A'))
                    .build()
                    .unwrap(),
                Location::default(),
            ),
        ]
        .into();

        todos.apply_filter(|t| t.priority == Some('A'));
        let remaining: Vec<_> = todos.iter().collect();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|t| t.priority == Some('A')));
    }

    #[test]
    fn test_todos_into_vec() {
        let todos: Todos = vec![
            ref_todo("src/main.rs", "Primary"),
            ref_todo("src/lib.rs", "Unimported"),
        ]
        .into();

        let vec: Vec<Todo> = todos.into();
        assert_eq!(vec.len(), 2);
        let titles: Vec<_> = vec.iter().map(|t| t.title.as_str()).collect();
        assert!(titles.contains(&"Primary"));
        assert!(titles.contains(&"Unimported"));
    }

    #[test]
    fn test_todos_into_iterator() {
        let todos: Todos = vec![
            ref_todo("src/main.rs", "One"),
            ref_todo("src/lib.rs", "Two"),
        ]
        .into();

        let collected: Vec<Todo> = todos.into_iter().collect();
        assert_eq!(collected.len(), 2);
    }

    #[test]
    fn test_todos_empty() {
        let todos: Todos = Vec::new().into();
        assert_eq!(todos.len(), 0);
        assert!(todos.is_empty());
        assert_eq!(todos.iter().count(), 0);
    }

    #[test]
    fn test_todos_merge_appends() {
        let mut base: Todos = vec![ref_todo("src/main.rs", "First")].into();
        let other: Todos = vec![ref_todo("src/lib.rs", "Second")].into();

        base.merge(other);

        assert_eq!(base.len(), 2);
        let titles: Vec<_> = base.iter().map(|t| t.title.as_str()).collect();
        assert!(titles.contains(&"First"));
        assert!(titles.contains(&"Second"));
    }

    #[test]
    fn test_todos_by_ref_prefix() {
        let target = ref_todo("src/main.rs", "fix the bug");
        let prefix = target.display_ref(6);
        let todos: Todos = vec![target, ref_todo("src/lib.rs", "fix the bug")].into();

        let matches = todos.by_ref_prefix(&prefix);
        assert_eq!(matches.len(), 1);
        assert_eq!(
            matches[0].location.file_path.as_deref(),
            Some(Path::new("src/main.rs"))
        );

        // Identical titles in one file collide: both are returned.
        let colliding: Todos = vec![
            ref_todo("src/main.rs", "fix the bug"),
            ref_todo("src/main.rs", "fix the bug"),
        ]
        .into();
        assert_eq!(colliding.by_ref_prefix(&prefix).len(), 2);

        // Invalid and non-matching prefixes return nothing.
        assert!(todos.by_ref_prefix("").is_empty());
        assert!(todos.by_ref_prefix("zzzz").is_empty());
        assert!(todos.by_ref_prefix("f".repeat(17).as_str()).is_empty());
    }
}
