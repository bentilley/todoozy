// VCS interface for extracting todo history (TODO #64)
//
// This module provides a VCS abstraction layer that extracts TODO lifecycle data
// (creation/completion dates, authors) from git history. The VCS becomes the source of truth for
// dates rather than in-comment fields.

use std::path::Path;

pub mod error;
pub mod git;

use crate::todo::{Todo, Todos};
use error::Result;

pub use git::{CommitMetadata, MatchAlgorithm, MatchOptions};
pub use crate::todo::CommitStatus;

/// Trait for VCS backends that can extract TODO lifecycle data.
///
/// This trait allows for different VCS implementations (git, hg, svn) to provide TODO history
/// information. Each implementation defines its own metadata type via the associated `Meta` type.
pub trait VcsBackend: Send {
    /// Scan the entire VCS history for all TODOs
    ///
    /// Returned todos are stamped `CommitStatus::Committed`: anything the VCS returns is committed
    /// by definition.
    fn get_all_todos(&self) -> Result<Todos>;

    /// Get all TODOs at a specific version (commit/tag/branch).
    ///
    /// Callers match refs against the result — addressing (hash prefix) and revision are
    /// orthogonal. Returned todos are stamped `CommitStatus::Committed`, as
    /// for [`VcsBackend::get_all_todos`].
    fn get_todos_for_version(&self, version: &str) -> Result<Todos>;

    /// Trace the history of a TODO through the VCS.
    ///
    /// `options` selects how the walk finds a todo's previous incarnation in each parent commit,
    /// and how chatty the walk is about it (see `MatchOptions`).
    fn trace_todo(&self, todo: &Todo, options: MatchOptions)
        -> Result<Vec<(CommitMetadata, Todo)>>;

    /// Cheaply classify a worktree todo's committed-ness against HEAD (no blame walk). Backends
    /// without a worktree/HEAD distinction may always report `Committed`.
    fn commit_status(&self, todo: &Todo) -> Result<CommitStatus>;

    /// Commit the currently staged index contents on top of HEAD.
    fn commit(&mut self, message: &str) -> Result<()>;

    /// Stage exactly the removal of a todo's comment lines into the index, leaving all other
    /// worktree and index changes untouched.
    fn stage_todo_removal(&mut self, todo: &Todo) -> Result<()>;

    // fn get_all_todos_for_version(&self, version: String) -> Result<Todos>;
    // fn hydrate_todo(&self, todo: &mut Todo) -> Result<()>;
    // fn hydrate_todos(&self, todos: &mut [&mut Todo]) -> Result<()>;
    // fn get_most_recent_version(&self) -> Result<String>;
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
