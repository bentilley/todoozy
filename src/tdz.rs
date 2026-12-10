//! The todoozy entry point.
//!
//! [`Tdz`] owns a filesystem provider and (best-effort) a VCS backend, and provides the operations
//! callers need on top of them: querying todos at various [`Scope`]s, addressing them, tracing
//! their history, and completing them. Both the CLI and the TUI construct a `Tdz` and talk to it
//! — all fs/vcs coordination lives here.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::error::Result;
use crate::provider::vcs::{create_vcs_backend, CommitMetadata, MatchOptions, VcsBackend};
use crate::provider::FileSystemProvider;
use crate::todo::address::Address;
use crate::todo::filter::Filter;
use crate::todo::sort::Sorter;
use crate::todo::{normalize_ref_path, CommitStatus, Todo};

/// Which universe of todos a query draws from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Todos in the current worktree snapshot only.
    Worktree,
    /// Worktree todos merged with VCS history: worktree versions win, history supplies dates and
    /// completed todos. Requires a VCS backend.
    Merged,
    /// Todos reconstructed from VCS history at HEAD. Requires a VCS backend.
    History,
    /// Todos as they stood at a specific commit/tag/branch.
    Version(String),
}

/// Parse Scope from CLI-style strings: `worktree`, `merged`, `history`, or `version:<rev>` — the
/// rev after the first colon is opaque, so git rev syntax (`:0:path`, `:/text`) still works.
impl std::str::FromStr for Scope {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "worktree" => Ok(Scope::Worktree),
            "merged" => Ok(Scope::Merged),
            "history" => Ok(Scope::History),
            other => match other.split_once(':') {
                Some(("version", rev)) if !rev.is_empty() => {
                    Ok(Scope::Version(rev.to_string()))
                }
                Some(("version", "")) => {
                    Err("empty revision after 'version:'".to_string())
                }
                _ => Err(format!(
                    "unknown scope '{}', expected worktree, merged, history, or version:<rev>",
                    other
                )),
            },
        }
    }
}

/// Options for opening a [`Tdz`].
#[derive(Debug, Clone)]
pub struct TdzOptions {
    pub todo_token: String,
    pub exclude: Vec<String>,
    pub cwd: Option<PathBuf>,
}

impl Default for TdzOptions {
    fn default() -> Self {
        Self {
            todo_token: "TODO".to_string(),
            exclude: Vec::new(),
            cwd: None,
        }
    }
}

pub struct Tdz {
    fs: FileSystemProvider,
    vcs: Option<Box<dyn VcsBackend>>,
    todo_token: String,
    exclude: Vec<String>,
    cwd: PathBuf,
}

impl Tdz {
    /// Open a Tdz for `options.cwd` (default: the current directory).
    ///
    /// The VCS backend is best-effort: outside a repository, queries that need history return
    /// errors, worktree queries still work.
    pub fn open(options: TdzOptions) -> Result<Self> {
        let cwd = match options.cwd {
            Some(cwd) => cwd,
            None => std::env::current_dir()?,
        };
        let fs = FileSystemProvider::new(&options.todo_token, options.exclude.clone());
        let vcs = create_vcs_backend(&cwd, &options.todo_token, None).ok();
        Ok(Self {
            fs,
            vcs,
            todo_token: options.todo_token,
            exclude: options.exclude,
            cwd,
        })
    }

    /// Start building a query over the given scope.
    pub fn query(&self, scope: Scope) -> Query<'_> {
        Query {
            tdz: self,
            scope,
            addr: None,
            filters: Vec::new(),
            sorter: None,
            limit: None,
        }
    }

    // TODO (B) Generalize comment editing: `Tdz::edit_todo` and `GitBackend::stage_todo_edit` 
    //
    // +lib +vcs +project
    //
    // Prerequisite for the tdz tag/metadata mutation commands (see the TODOs in
    // src/cli/tag/mod.rs and src/cli/args.rs) and `tdz todo remove --with-*`.
    // Today the only supported comment mutation is removal:
    //
    // - `Todo::remove()` deletes the todo's comment lines from the worktree file.
    // - `GitBackend::stage_todo_removal` builds a synthetic patch (from the
    //   index->worktree diff) that stages exactly the removal of the lines spanning
    //   [start_line, end_line], leaving unrelated changes unstaged.
    //
    // Add the general form:
    //
    // - `Tdz::edit_todo(&mut self, todo: &Todo, new_text: &str) -> Result<()>`:
    //   replace the todo's comment lines in the worktree file with `new_text`
    //   (typically the same comment with tags/metadata added or removed on the
    //   header line). Mirrors `remove_todo`.
    // - `GitBackend::stage_todo_edit`: same synthetic-patch machinery as
    //   stage_todo_removal, but the patch replaces the comment lines instead of
    //   deleting them: old lines removed, new lines added in place.
    //
    // Constraints that must hold:
    // - Ref stability: a todo's ref is xxh64(repo-relative path + title). Only
    //   tags, metadata, and description may change - the title and file path
    //   must be untouched, or the ref changes and history tracking loses the todo.
    // - Refuse when unrelated changes are already staged, as stage_todo_removal
    //   already does.
    // - Callers commit with the convention `docs(tdz): <verb> <ref> <detail>`
    //   (see Tdz::complete), e.g. `docs(tdz): tag a3b8cf +done`.
    //
    // Consumers: tdz tag add/remove, tdz metadata set/remove, tdz todo remove
    // --with-tag/--with-metadata.
    // ----- mutation -----

    /// Delete a todo comment from the worktree. Completion is recorded by version control: use
    /// [`Tdz::complete`] to commit the removal.
    pub fn remove_todo(&self, todo: &Todo) -> Result<()> {
        Ok(todo.remove()?)
    }

    /// Complete a todo: remove its comment and commit the removal with the canonical message. Only
    /// the todo's lines are staged: unrelated worktree changes, even in the same file, stay out
    /// of the commit.
    pub fn complete(&mut self, todo: &Todo) -> Result<()> {
        let message = format!("docs(tdz): complete {} {}", todo.display_ref(6), todo.title);
        self.remove_todo(todo)?;
        self.stage_todo_removal(todo)?;
        self.commit(&message)
    }

    /// Stage exactly the removal of a todo's comment lines into the index. Unrelated worktree and
    /// index changes stay unstaged.
    pub fn stage_todo_removal(&mut self, todo: &Todo) -> Result<()> {
        let vcs = self.vcs.as_mut().ok_or("stage requires a git repository")?;
        Ok(vcs.stage_todo_removal(todo)?)
    }

    /// Commit the currently staged index contents on top of HEAD.
    pub fn commit(&mut self, message: &str) -> Result<()> {
        let vcs = self
            .vcs
            .as_mut()
            .ok_or("commit requires a git repository")?;
        Ok(vcs.commit(message)?)
    }

    /// Trace a todo's history through the VCS (blame-driven).
    pub fn trace(&self, todo: &Todo, options: MatchOptions) -> Result<Vec<(CommitMetadata, Todo)>> {
        let vcs = self.vcs.as_ref().ok_or("trace requires a git repository")?;
        Ok(vcs.trace_todo(todo, options)?)
    }

    // ----- universes -----

    /// Worktree todos, with commit status set when a VCS backend is available.
    fn worktree_todos(&self, addr: Option<&Address>) -> Result<Vec<Todo>> {
        let mut todos: Vec<Todo> = match addr {
            // Pushdown: a path:line address only needs one file.
            Some(Address::PathLine(path, line)) => self
                .fs
                .parse_file(path)?
                .into_iter()
                .filter(|t| t.location.start_line_num == *line)
                .collect(),
            _ => self.fs.get_todos()?.into(),
        };
        if let Some(vcs) = self.vcs.as_ref() {
            for todo in todos.iter_mut() {
                todo.commit_status = vcs.commit_status(todo).ok();
            }
        }
        Ok(todos)
    }

    /// Worktree todos merged with todos reconstructed from history.
    ///
    /// Worktree versions win; history supplies creation dates (and full todos for work the worktree
    /// no longer has — i.e. completed todos). Matching is by ref (path + title), which stays stable
    /// across line drift; worktree todos whose lines have shifted still merge.
    fn merged_todos(&self, addr: Option<&Address>) -> Result<Vec<Todo>> {
        // The worktree side honors path:line pushdown; the history side always scans fully. An
        // address (if any) is applied after the merge, so history todos shadowed by worktree todos
        // elsewhere simply get filtered out.
        let mut todos = self.worktree_todos(addr)?;
        let vcs = self
            .vcs
            .as_ref()
            .ok_or("Scope::Merged requires a VCS repository")?;
        let history = vcs.get_all_todos()?.into_iter().collect::<Vec<_>>();

        let mut unmatched: HashMap<u64, Todo> = HashMap::new();
        for todo in history {
            unmatched.insert(todo.ref_hash(), todo);
        }

        for todo in &mut todos {
            if let Some(hist) = unmatched.remove(&todo.ref_hash()) {
                if todo.creation_date.is_none() {
                    todo.creation_date = hist.creation_date;
                }
            }
        }

        // Whatever remains in history is absent from the worktree: completed todos (or todos edited
        // by uncommitted changes). The VCS already stamped them Committed.
        todos.extend(unmatched.into_values());
        Ok(todos)
    }

    /// Todos reconstructed from VCS history at HEAD.
    fn history_todos(&self) -> Result<Vec<Todo>> {
        let vcs = self
            .vcs
            .as_ref()
            .ok_or("Scope::History requires a VCS repository")?;
        Ok(vcs.get_all_todos()?.into())
    }

    /// Todos as they stood at a specific version.
    fn version_todos(&self, version: &str) -> Result<Vec<Todo>> {
        let vcs = self
            .vcs
            .as_ref()
            .ok_or("Scope::Version requires a VCS repository")?;
        Ok(vcs.get_todos_for_version(version)?.into())
    }
}

/// The identity of a todo for merge/dedup purposes: normalized (repo-relative) file path plus start
/// line. Matches the fs and VCS providers' path conventions so refs and locations line up.
pub fn todo_key(todo: &Todo) -> Option<(PathBuf, usize)> {
    todo.location
        .file_path
        .as_ref()
        .map(|p| (normalize_ref_path(p), todo.location.start_line_num))
}

/// Key matching a todo across the fs/VCS providers: (normalized file path, start line).
pub type TodoKey = (PathBuf, usize);

/// An event from a [`Tdz`] todo scan.
///
/// Consumers only see hydrated todos: commit status, creation / completion dates. The stream closes
/// after `ScanDone`. Dropping the receiver cancels the scan.
#[derive(Debug)]
pub enum StreamEvent {
    Todo(Todo),
    ScanDone,
    Error(String),
}

impl Tdz {
    /// Stream a live scan of `scope`'s universe into a channel.
    ///
    /// `Scope::Merged`: the worktree scan streams todos immediately (worktree-only todos have
    /// nothing to hydrate), the history scan runs in parallel and dates the committed todos as they
    /// pop off — no per-todo blame walk — then emits completed history todos. `Scope::Worktree` is
    /// the same without the history-only emission. Other scopes don't stream.
    pub fn scan_stream(&self, scope: Scope) -> Result<Receiver<StreamEvent>> {
        let include_history = match scope {
            Scope::Merged => true,
            Scope::Worktree => false,
            other => {
                return Err(format!(
                    "Scope::{:?} does not stream; only Worktree and Merged do",
                    other
                )
                .into())
            }
        };

        let (tx, rx) = channel::<StreamEvent>();
        let (committed_tx, committed_rx) = channel::<Vec<Todo>>();

        // Stage A: worktree scan. Todos that the VCS can't have history for (worktree-only, or no
        // backend) stream out as found; committed ones are queued for the history stage, which
        // dates them.
        {
            let tx = tx.clone();
            let todo_token = self.todo_token.clone();
            let exclude = self.exclude.clone();
            let cwd = self.cwd.clone();
            std::thread::spawn(move || {
                let fs = FileSystemProvider::new(&todo_token, exclude);
                let vcs = Arc::new(Mutex::new(create_vcs_backend(&cwd, &todo_token, None).ok()));
                let committed: Arc<Mutex<Vec<Todo>>> = Arc::new(Mutex::new(Vec::new()));

                let scan_result = fs.scan_streaming(|mut todo| {
                    let vcs = vcs.lock().unwrap();
                    let status = vcs.as_ref().and_then(|v| v.commit_status(&todo).ok());
                    todo.commit_status = status;
                    drop(vcs);

                    match status {
                        // Committed todos are dated by the history stage.
                        Some(CommitStatus::Committed) | Some(CommitStatus::Dirty) => {
                            committed.lock().unwrap().push(todo);
                            true
                        }
                        // Worktree-only: nothing to hydrate, ship it now.
                        Some(CommitStatus::WorktreeOnly) | None => {
                            tx.send(StreamEvent::Todo(todo)).is_ok()
                        }
                    }
                });

                if let Err(e) = scan_result {
                    let _ = tx.send(StreamEvent::Error(format!("scan error: {}", e)));
                }
                let _ = committed_tx.send(
                    Arc::try_unwrap(committed)
                        .expect("scan completed")
                        .into_inner()
                        .unwrap(),
                );
            });
        }

        // Stage B: history scan. One full-history pass supplies dates for every committed worktree
        // todo (matched by ref) and, for the Merged scope, emits todos the worktree no longer has.
        // When the history is unusable the queued todos still stream, just undated.
        {
            let tx = tx.clone();
            let todo_token = self.todo_token.clone();
            let cwd = self.cwd.clone();
            std::thread::spawn(move || {
                let committed = committed_rx.recv().unwrap_or_default();
                let emit_all = |tx: &Sender<StreamEvent>, todos: Vec<Todo>| {
                    for todo in todos {
                        if tx.send(StreamEvent::Todo(todo)).is_err() {
                            return false;
                        }
                    }
                    true
                };

                match create_vcs_backend(&cwd, &todo_token, None)
                    .and_then(|v| v.get_all_todos().map(|t| t))
                {
                    Ok(history) => {
                        let mut by_ref: HashMap<u64, Todo> = HashMap::new();
                        for todo in history {
                            by_ref.insert(todo.ref_hash(), todo);
                        }
                        let mut hydrated = committed;
                        for todo in &mut hydrated {
                            if let Some(h) = by_ref.remove(&todo.ref_hash()) {
                                if todo.creation_date.is_none() {
                                    todo.creation_date = h.creation_date;
                                }
                            }
                        }
                        if !emit_all(&tx, hydrated) {
                            return;
                        }
                        if include_history {
                            emit_all(&tx, by_ref.into_values().collect());
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(StreamEvent::Error(format!("vcs scan error: {}", e)));
                        if !emit_all(&tx, committed) {
                            return;
                        }
                    }
                }
                let _ = tx.send(StreamEvent::ScanDone);
            });
        }

        Ok(rx)
    }
}

/// A query over a [`Scope`]: the selectable universe, narrowed by an [`Address`], then by filters,
/// then sorted and limited.
///
/// ```ignore
/// let todos = tdz.query(Scope::Merged).addr(&addr).filter(f).get()?;
/// ```
///
/// Sort and limit are not meaningful on a live stream, but `get()` returns a complete, finished
/// result and may compose everything.
pub struct Query<'a> {
    tdz: &'a Tdz,
    scope: Scope,
    addr: Option<Address>,
    filters: Vec<Box<dyn Filter>>,
    sorter: Option<Box<dyn Sorter>>,
    limit: Option<usize>,
}

impl<'a> Query<'a> {
    /// Restrict the query to todos addressed by `addr` (a ref prefix, path:line, or +tag group).
    /// Addressing is a selector over the universe: zero matches means not found, more than one
    /// means ambiguous, and callers apply their own resolution policy.
    pub fn addr(mut self, addr: &Address) -> Self {
        self.addr = Some(addr.clone());
        self
    }

    // TODO (C) Merge Address into the Filter vocabulary +refactor +query
    //
    // Addressing is already set reduction in disguise (filter::positional already converts
    // `+tag`/path-prefix positionals into filters), so an address could become just another Filter.
    // Two things to carry over:
    //
    // 1. Pushdown: `path:line` currently prunes the fs walk to one file via the worktree candidate
    //    set. As an anonymous filter it can't. The clean fix is generic: let filters that constrain
    //    paths expose an optional path hint the query uses to prune the walk — that also lets any
    //    `path^=` filter prune, not just addressed ones.
    //
    // 2. Policy stays CLI-side but needs the address visible: ambiguity / collision handling keys
    //    off "the user addressed a todo". The CLI knows that from argv, so nothing is lost — just
    //    don't drop classify_ref_matches-style classification in the conversion.

    /// Add a filter. Multiple filters are conjunctive.
    pub fn filter(mut self, filter: &dyn Filter) -> Self {
        self.filters.push(filter.box_clone());
        self
    }

    pub fn sort(mut self, sorter: Box<dyn Sorter>) -> Self {
        self.sorter = Some(sorter);
        self
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Stream the scoped universe live into a channel. Only raw scopes stream: refinement beyond
    /// the scope (addresses, filters, sorts, limits) is not supported — streams emit todos as they
    /// finish and consumers refine what they render.
    //
    // TODO (C) Let stream() refine by filter and address +refactor
    //
    // There's no real obstacle: the workers can check `filter(todo)` / match the address before
    // pushing to the channel. The only wrinkle is that `Box<dyn Filter>` isn't `Send`, so
    // refinement values need a Send supertrait or newtype wrapper. Sort/limit should stay errors on
    // streams regardless.
    pub fn stream(self) -> Result<Receiver<StreamEvent>> {
        if self.sorter.is_some()
            || self.limit.is_some()
            || !self.filters.is_empty()
            || self.addr.is_some()
        {
            return Err(
                "stream() only refines by scope; use get() for addressed/filtered/sorted results"
                    .into(),
            );
        }
        self.tdz.scan_stream(self.scope)
    }

    /// Run the query, returning a complete, ordered result.
    pub fn get(self) -> Result<Vec<Todo>> {
        let addr = self.addr.as_ref();
        let todos = match &self.scope {
            Scope::Worktree => self.tdz.worktree_todos(addr)?,
            Scope::Merged => self.tdz.merged_todos(addr)?,
            Scope::History => self.tdz.history_todos()?,
            Scope::Version(rev) => self.tdz.version_todos(rev)?,
        };

        // Apply the address to the universe (a no-op for the pushdown case, where the universe was
        // already narrowed by it).
        let todos = match addr {
            Some(addr) => todos
                .into_iter()
                .filter(|t| addr_matches(addr, t))
                .collect::<Vec<_>>(),
            None => todos,
        };

        let mut todos = todos;
        for f in &self.filters {
            todos.retain(|t| f.filter(t));
        }

        if let Some(sorter) = &self.sorter {
            todos.sort_by(|a, b| sorter.compare(a, b));
        }

        if let Some(limit) = self.limit {
            todos.truncate(limit);
        }
        Ok(todos)
    }
}

/// Does a todo match an address? Ref prefixes and tag groups match by content; path:line matches by
/// normalized path and start line.
fn addr_matches(addr: &Address, todo: &Todo) -> bool {
    match addr {
        Address::Ref(prefix) => todo.display_ref(prefix.len()) == *prefix,
        Address::PathLine(path, line) => {
            todo.location.start_line_num == *line
                && todo
                    .location
                    .file_path
                    .as_ref()
                    .map(|p| normalize_ref_path(p) == normalize_ref_path(path))
                    .unwrap_or(false)
        }
        Address::TagGroup(tag) => todo.has_tag(tag),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Mutex;
    use tempfile::TempDir;

    /// Walk and vcs creation depend on the process cwd; serialize tests that change it.
    static CWD_LOCK: Mutex<()> = Mutex::new(());

    fn commit_files(dir: &Path, files: &[(&str, &str)], message: &str) {
        for (filename, content) in files {
            let file_path = dir.join(filename);
            if let Some(parent) = file_path.parent() {
                fs::create_dir_all(parent).expect("failed to create parent directories");
            }
            fs::write(&file_path, content).expect("failed to write file");
        }

        let repo = git2::Repository::open(dir).expect("failed to open repo");
        let mut index = repo.index().expect("failed to get index");
        for (filename, _) in files {
            index.add_path(std::path::Path::new(filename)).unwrap();
        }
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let signature = git2::Signature::now("test", "test@example.com").unwrap();
        let parent = repo.head().ok().map(|head| head.peel_to_commit().unwrap());
        let mut parents = Vec::new();
        if let Some(ref c) = parent {
            parents.push(c);
        }
        let commit = repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                message,
                &tree,
                &parents,
            )
            .unwrap();
        let _ = commit;
    }

    /// A repo with two committed todos (one tagged) and one worktree-only todo.
    fn test_repo() -> TempDir {
        let dir = TempDir::new().unwrap();
        let output = Command::new("git")
            .args(["init", dir.path().to_str().unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success(), "git init failed");
        commit_files(
            dir.path(),
            &[(
                "src/lib.rs",
                "// TODO (A) Committed todo +testing\n// TODO (B) Second committed todo\nfn main() {}\n",
            )],
            "initial commit",
        );
        dir
    }

    fn open_tdz(path: &Path) -> Tdz {
        Tdz::open(TdzOptions {
            cwd: Some(path.to_path_buf()),
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn test_scopes_and_merge() {
        let _guard = CWD_LOCK.lock().unwrap();
        let dir = test_repo();
        fs::write(
            dir.path().join("src/new.rs"),
            "// TODO (A) Worktree only todo\n",
        )
        .unwrap();
        std::env::set_current_dir(dir.path()).unwrap();

        let tdz = open_tdz(dir.path());

        let worktree = tdz.query(Scope::Worktree).get().unwrap();
        assert_eq!(worktree.len(), 3);
        let statuses: Vec<_> = worktree.iter().map(|t| t.commit_status).collect();
        assert!(statuses.contains(&Some(CommitStatus::WorktreeOnly)));
        assert_eq!(
            statuses
                .iter()
                .filter(|s| **s == Some(CommitStatus::Committed))
                .count(),
            2
        );
        assert!(statuses.iter().all(|s| *s != None));

        let history = tdz.query(Scope::History).get().unwrap();
        assert_eq!(history.len(), 2);
        assert!(history.iter().all(|t| t.creation_date.is_some()));

        let merged = tdz.query(Scope::Merged).get().unwrap();
        assert_eq!(
            merged.len(),
            3,
            "merged should not duplicate committed todos"
        );
        // Committed worktree todos got dates hydrated from history.
        for todo in &merged {
            if todo.commit_status == Some(CommitStatus::Committed) {
                assert!(todo.creation_date.is_some(), "committed todo lacks a date");
            }
        }
    }

    #[test]
    fn test_merged_todos_dedup_across_line_drift() {
        let _guard = CWD_LOCK.lock().unwrap();
        let dir = test_repo();
        // The committed todo is at src/lib.rs:2; deleting line 1 in the
        // worktree shifts it to line 1. Merging keys on ref, not line, so
        // the history version must not leak in as a duplicate.
        fs::write(
            dir.path().join("src/lib.rs"),
            "// TODO (B) Second committed todo\n",
        )
        .unwrap();
        std::env::set_current_dir(dir.path()).unwrap();

        let tdz = open_tdz(dir.path());
        let merged = tdz.query(Scope::Merged).get().unwrap();
        let count = merged
            .iter()
            .filter(|t| t.title == "Second committed todo")
            .count();
        assert_eq!(count, 1, "line-drifted todo should merge into one");
        // And it still has a date hydrated from history.
        let drifted = merged
            .iter()
            .find(|t| t.title == "Second committed todo")
            .unwrap();
        assert!(drifted.creation_date.is_some());
    }

    #[test]
    fn test_at_addressing() {
        let _guard = CWD_LOCK.lock().unwrap();
        let dir = test_repo();
        std::env::set_current_dir(dir.path()).unwrap();

        let tdz = open_tdz(dir.path());

        // path:line pushdown finds the todo at src/lib.rs:1
        let by_path = tdz
            .query(Scope::Worktree)
            .addr(&Address::PathLine("src/lib.rs".into(), 1))
            .get()
            .unwrap();
        assert_eq!(by_path.len(), 1);
        assert_eq!(by_path[0].title, "Committed todo");

        // Tag group
        let by_tag = tdz
            .query(Scope::Worktree)
            .addr(&Address::TagGroup("testing".into()))
            .get()
            .unwrap();
        assert_eq!(by_tag.len(), 1);
        assert_eq!(by_tag[0].title, "Committed todo");

        // Ref prefix over merged scope resolves to one todo
        let ref_prefix = tdz
            .query(Scope::Merged)
            .addr(&Address::Ref(by_path[0].display_ref(16)))
            .get()
            .unwrap();
        assert_eq!(ref_prefix.len(), 1);
    }

    #[test]
    fn test_merged_requires_vcs() {
        let _guard = CWD_LOCK.lock().unwrap();
        let no_vcs = TempDir::new().unwrap();
        fs::write(no_vcs.path().join("plain.rs"), "// TODO plain\n").unwrap();
        std::env::set_current_dir(no_vcs.path()).unwrap();
        let tdz = Tdz::open(TdzOptions::default()).unwrap();
        assert!(tdz.query(Scope::Merged).get().is_err());
        assert!(tdz.query(Scope::History).get().is_err());
        // ...but worktree queries still work outside a repository.
        let worktree = tdz.query(Scope::Worktree).get().unwrap();
        assert_eq!(worktree.len(), 1);
        assert_eq!(worktree[0].commit_status, None);
    }

    #[test]
    fn test_filter_sort_limit() {
        let _guard = CWD_LOCK.lock().unwrap();
        let dir = test_repo();
        std::env::set_current_dir(dir.path()).unwrap();

        let tdz = open_tdz(dir.path());
        let tag_filter: Box<dyn Filter> = "tag=testing".parse().unwrap();
        let todos = tdz
            .query(Scope::Worktree)
            .filter(tag_filter.as_ref())
            .get()
            .unwrap();
        assert_eq!(todos.len(), 1);

        let todos = tdz.query(Scope::Worktree).limit(1).get().unwrap();
        assert_eq!(todos.len(), 1);
    }

    #[test]
    fn test_stream_emits_finished_todos() {
        let _guard = CWD_LOCK.lock().unwrap();
        let dir = test_repo();
        fs::write(
            dir.path().join("src/new.rs"),
            "// TODO (A) Worktree only todo\n",
        )
        .unwrap();
        std::env::set_current_dir(dir.path()).unwrap();

        let tdz = open_tdz(dir.path());
        let rx = tdz.query(Scope::Merged).stream().unwrap();

        let mut todos = Vec::new();
        let mut done = false;
        for event in rx.iter() {
            match event {
                StreamEvent::Todo(todo) => todos.push(todo),
                StreamEvent::ScanDone => done = true,
                StreamEvent::Error(e) => panic!("stream error: {}", e),
            }
        }
        assert!(done, "stream should close with ScanDone");
        assert_eq!(todos.len(), 3, "no duplicates in the merged stream");
        for todo in &todos {
            assert!(
                todo.creation_date.is_some()
                    || todo.commit_status == Some(CommitStatus::WorktreeOnly),
                "{}: finished todos are dated or worktree-only",
                todo.title
            );
        }
    }

    #[test]
    fn test_stream_rejects_refinements() {
        let _guard = CWD_LOCK.lock().unwrap();
        let dir = test_repo();
        std::env::set_current_dir(dir.path()).unwrap();

        let tdz = open_tdz(dir.path());
        let filter: Box<dyn Filter> = "tag=testing".parse().unwrap();
        assert!(tdz
            .query(Scope::Worktree)
            .filter(filter.as_ref())
            .stream()
            .is_err());
        assert!(tdz.query(Scope::Worktree).limit(1).stream().is_err());
        assert!(tdz
            .query(Scope::Worktree)
            .addr(&Address::TagGroup("testing".into()))
            .stream()
            .is_err());
        assert!(tdz.query(Scope::History).stream().is_err());
    }

    #[test]
    fn test_scope_from_str() {
        assert!(matches!("worktree".parse::<Scope>(), Ok(Scope::Worktree)));
        assert!(matches!("merged".parse::<Scope>(), Ok(Scope::Merged)));
        assert!(matches!("history".parse::<Scope>(), Ok(Scope::History)));
        assert!(matches!(
            "version:v1.2".parse::<Scope>(),
            Ok(Scope::Version(rev)) if rev == "v1.2"
        ));
        // Everything after the first colon is the rev, colons included.
        assert!(matches!(
            "version::0:main.rs".parse::<Scope>(),
            Ok(Scope::Version(_))
        ));
        assert!("version:".parse::<Scope>().is_err());
        assert!("bogus".parse::<Scope>().is_err());
    }
}
