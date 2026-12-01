pub mod error;
pub mod fs;
pub mod vcs;

pub use fs::FileSystemProvider;

use error::Result;

use crate::todo::Todos;

pub trait Provider {
    fn get_todos(&self) -> Result<Todos>;

    // TODO Async streaming todo method? +async-refactor
    //
    // Related to scan_streaming - can we add a method here that streams back todos (either
    // callback, or return async stream of some kind). Then it would replace scan_streaming on
    // FileSystemProvider and VCS providers would have to implement something similar.
}
