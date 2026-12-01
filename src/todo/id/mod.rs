// TODO (A) Delete the id module +hash-refactor
//
// No assigned IDs: IDStrategy, MergeFileIDStrategy and GitIDStrategy (with
// its tdz/* tag fetch/push and credential handling) all go, along with
// Todo::add_id/write_id/rewrite_id and the stage_todo/stage_file machinery
// that existed to commit ID mutations.
mod error;
mod git;
mod local;

use crate::todo::Todo;
use error::Result;

pub use git::GitIDStrategy;
pub use local::MergeFileIDStrategy;

pub trait IDStrategy {
    fn next(&mut self, todo: &Todo) -> Result<u32>;

    fn file_path(&self) -> Option<&std::path::Path> {
        None
    }
}
