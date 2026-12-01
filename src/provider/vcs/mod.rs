// VCS interface for extracting todo history (TODO #64)
//
// This module provides a VCS abstraction layer that extracts TODO lifecycle data
// (creation/completion dates, authors) from git history. The VCS becomes the source
// of truth for dates rather than in-comment fields.

use std::path::Path;

pub mod error;
pub mod git;

use super::Provider;
use crate::todo::{Todo, Todos};
use error::{Error, Result};

pub use git::CommitMetadata;

/// Trait for VCS backends that can extract TODO lifecycle data.
///
/// This trait allows for different VCS implementations (git, hg, svn)
/// to provide TODO history information. Each implementation defines its
/// own metadata type via the associated `Meta` type.
// TODO (A) Rekey history lookups on refs, not u32 IDs +hash-refactor
//
// get_todo_for_version / get_todos_for_version become ref-based (hash prefix
// and revision are orthogonal), unblocking `tdz todo get <hash> --version`,
// which today errors "--version only supports legacy numeric IDs".
// Provider::get_todo (provider/mod.rs) changes likewise.
pub trait VcsBackend: Send {
    /// Scan the entire VCS history for all TODOs
    fn get_all_todos(&self) -> Result<Todos>;

    /// Get TODOs by ID for a specific version (commit/tag/branch).
    fn get_todo_for_version(&self, id: u32, version: &str) -> Result<Todo> {
        self.get_todos_for_version(&[id], version)?
            .get(&id)
            .cloned()
            .ok_or_else(|| {
                Error::Custom(format!(
                    "TODO with id {} not found in version {}",
                    id, version
                ))
            })
    }

    /// Get multiple TODOs by ID for a specific version (commit/tag/branch).
    fn get_todos_for_version(&self, id: &[u32], version: &str) -> Result<Todos>;

    /// Trace the history of a TODO through the VCS.
    fn trace_todo(&self, todo: &Todo) -> Result<Vec<(CommitMetadata, Todo)>>;

    /// Stage a TODO's source-line change into the VCS index.
    ///
    /// Builds a synthetic patch covering exactly the TODO's comment lines
    /// (as currently written in the working tree) and applies it to the
    /// index, without touching any other unstaged changes in the file.
    fn stage_todo(&mut self, todo: &mut Todo) -> Result<()>;

    /// Stage the full current working-tree contents of `path` into the index.
    ///
    /// Equivalent to `git add <path>`. Used to additionally stage files that
    /// are not part of a TODO's source change (e.g. an ID-tracking file)
    fn stage_file(&mut self, path: &Path) -> Result<()>;

    /// Commit the currently staged index contents on top of HEAD.
    fn commit(&mut self, message: &str) -> Result<()>;

    // fn get_all_todos_for_version(&self, version: String) -> Result<Todos>;
    // fn hydrate_todo(&self, todo: &mut Todo) -> Result<()>;
    // fn hydrate_todos(&self, todos: &mut [&mut Todo]) -> Result<()>;
    // fn get_all_ids(&self) -> Result<HashSet<u32>>;
    // fn get_ids_for_version(&self, version: String) -> Result<HashSet<u32>>;
    // fn get_max_id(&self) -> Result<u32>;
    // fn get_most_recent_version(&self) -> Result<String>;
}

impl Provider for dyn VcsBackend {
    fn get_todos(&self) -> super::Result<crate::todo::Todos> {
        Ok(self.get_all_todos()?)
    }

    fn get_todo(&self, id: u32) -> super::Result<Option<Todo>> {
        Ok(self.get_todos()?.get(&id).cloned())
    }
}

/// Create a VCS backend for the given repository path.
///
/// # Arguments
/// * `path` - Path to the repository
/// * `todo_token` - The token used to identify TODOs (e.g., "TODO")
/// * `cutoff` - Optional commit-ish (tag, branch, SHA) that limits how far back to scan.
///   Commits before the cutoff are excluded from history. The cutoff commit itself is included.
pub fn create_vcs_backend(
    path: &Path,
    todo_token: &str,
    cutoff: Option<String>,
) -> Result<Box<dyn VcsBackend>> {
    // For now, we only support git. In the future, we could add support for other VCS types.
    Ok(Box::new(git::GitBackend::new(path, todo_token, cutoff)?))
}
