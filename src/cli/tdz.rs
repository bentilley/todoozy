use crate::cli::config::Config;
use crate::cli::error::Result;
use todoozy::provider::{
    vcs::{create_vcs_backend, CommitMetadata, VcsBackend},
    FileSystemProvider, Provider,
};
use todoozy::todo::{Todo, Todos};

// TODO (A) Replace TodoID with an Address enum + resolution pipeline +hash-refactor
//
// CLI <ID> arguments resolve in order:
//   1. RefPrefix(String)  - unique hash prefix in the current snapshot;
//      ambiguous prefixes error listing candidates (providers should return
//      candidate lists, not first-match).
//   2. PathLine(PathBuf, usize) - `src/main.rs:42`, first-class everywhere.
//   3. TagGroup(String)   - `+name` renders the merged group view.
// Identical refs (duplicate titles in one file) degrade, not break:
// lookups return the first match + warn; mutating commands refuse and
// suggest `path:line`.
// No legacy numeric support: `#<id>`s are dropped as a breaking change.
// With --all, resolution repeats against VCS-history todos (incl. completed).

/// A todo ref prefix (hex), as accepted on the command line.
///
/// Interim type: the Address pipeline (TODO above) subsumes it.
#[derive(Debug, PartialEq)]
pub struct TodoID(pub String);

impl std::str::FromStr for TodoID {
    type Err = String;
    fn from_str(s: &str) -> core::result::Result<Self, Self::Err> {
        let s = s.to_ascii_lowercase();
        if !s.is_empty() && s.len() <= 16 && s.chars().all(|c| c.is_ascii_hexdigit()) {
            Ok(TodoID(s))
        } else {
            Err(format!(
                "invalid ref '{}', expected a hexadecimal hash prefix",
                s
            ))
        }
    }
}

impl std::fmt::Display for TodoID {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

pub struct Tdz {
    fs: FileSystemProvider,
    vcs: Option<Box<dyn VcsBackend>>,
}

impl Tdz {
    pub fn open(conf: &Config) -> Result<Self> {
        let fs = FileSystemProvider::new(&conf.get_todo_token(), conf.exclude.clone());
        let cwd = std::env::current_dir()?;
        let vcs = create_vcs_backend(&cwd, &conf.get_todo_token(), None).ok();
        Ok(Tdz { fs, vcs })
    }

    pub fn get_current_todos(&self) -> Result<Todos> {
        let todos = self.fs.get_todos()?;
        Ok(todos.into())
    }

    pub fn get_all_todos(&self) -> Result<Todos> {
        match &self.vcs {
            Some(vcs_backend) => {
                let mut vcs_todos = vcs_backend.get_all_todos()?;
                let fs_todos = self.fs.get_todos()?;

                vcs_todos.merge(fs_todos);
                Ok(vcs_todos.into())
            }
            None => Err("No VCS backend available".into()),
        }
    }

    pub fn get_todo(&self, id: &TodoID) -> Result<Option<Todo>> {
        match self.fs_lookup(id)? {
            Some(todo) => Ok(Some(todo)),
            None => self.vcs_lookup(id, "HEAD"),
        }
    }

    pub fn get_current_todo(&self, id: &TodoID) -> Result<Option<Todo>> {
        self.fs_lookup(id)
    }

    pub fn get_todo_for_version(&self, id: &TodoID, version: &str) -> Result<Option<Todo>> {
        self.vcs_lookup(id, version)
    }

    fn fs_lookup(&self, id: &TodoID) -> Result<Option<Todo>> {
        Ok(self.fs.get_todo_from_hash(&id.0)?)
    }

    fn vcs_lookup(&self, id: &TodoID, version: &str) -> Result<Option<Todo>> {
        match &self.vcs {
            Some(vcs_backend) => {
                let todos = vcs_backend.get_todos_for_version(version)?;
                Ok(todos.by_ref_prefix(&id.0).into_iter().next().cloned())
            }
            None => Err("No VCS backend available".into()),
        }
    }

    pub fn remove_todo(&self, id: &TodoID) -> Result<Todo> {
        let todo = self
            .fs_lookup(id)?
            .ok_or_else(|| format!("Todo {} not found", id))?;
        todo.remove()
            .map_err(|e| format!("Error removing todo: {}", e))?;
        Ok(todo)
    }

    pub fn trace_todo(&self, id: &TodoID) -> Result<(Todo, Vec<(CommitMetadata, Todo)>)> {
        let vcs = self
            .vcs
            .as_ref()
            .ok_or("todo trace requires a git repository")?;

        let todo = match self.fs_lookup(id)? {
            Some(todo) => todo,
            None => match self.vcs_lookup(id, "HEAD")? {
                Some(todo) => todo,
                None => return Err(format!("Todo {} not found", id).into()),
            },
        };

        let history = vcs.trace_todo(&todo)?;
        Ok((todo, history))
    }
}
