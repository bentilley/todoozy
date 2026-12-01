// TODO (A) Delete the store +hash-refactor
//
// Delete outright rather than feature-flagging, so nothing can wire it back
// into the core path. If a cache returns later it must be rebuildable and
// disposable: deleting it changes latency, never results.
mod error;
mod sqlite;

use super::Todo;
use error::Result;

pub use sqlite::SqliteStore;

pub struct Query {}

pub trait Store {
    fn get_todo(&self, id: u32) -> Option<Todo>;
    fn set_todo(&self, todo: &Todo) -> Result<u32>;
    fn import_todo(&self, id: u32, todo: &Todo) -> Result<()>;
    fn update_todo(&self, id: u32, todo: Todo) -> Result<()>;

    fn get_todos(&self) -> Vec<Todo>;
    fn query_todos(&self, query: &Query) -> Vec<Todo>;
}
