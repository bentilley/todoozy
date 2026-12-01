use crate::cli::config::Config;
use crate::cli::error::Result;
use todoozy::provider::{
    vcs::{create_vcs_backend, CommitMetadata, VcsBackend},
    FileSystemProvider, Provider,
};
use todoozy::todo::address::Address;
use todoozy::todo::{Todo, Todos};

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

    /// Todos in the current worktree snapshot matching the address.
    pub fn find_current(&self, addr: &Address) -> Result<Vec<Todo>> {
        match addr {
            Address::Ref(prefix) => Ok(self
                .fs
                .get_todos()?
                .by_ref_prefix(prefix)
                .into_iter()
                .cloned()
                .collect()),
            Address::PathLine(path, line) => Ok(self
                .fs
                .parse_file(path)?
                .into_iter()
                .filter(|t| t.location.start_line_num == *line)
                .collect()),
            Address::TagGroup(tag) => Ok(self
                .fs
                .get_todos()?
                .into_iter()
                .filter(|t| t.has_tag(tag))
                .collect()),
        }
    }

    /// Todos matching the address at a specific VCS version.
    pub fn find_for_version(&self, addr: &Address, version: &str) -> Result<Vec<Todo>> {
        let vcs = self.vcs.as_ref().ok_or("No VCS backend available")?;
        let todos = vcs.get_todos_for_version(version)?;
        Ok(match addr {
            Address::Ref(prefix) => todos
                .by_ref_prefix(prefix)
                .into_iter()
                .cloned()
                .collect(),
            Address::PathLine(path, line) => todos
                .iter()
                .filter(|t| {
                    t.location.start_line_num == *line
                        && t.location
                            .file_path
                            .as_deref()
                            .map(|p| {
                                todoozy::todo::normalize_ref_path(p)
                                    == todoozy::todo::normalize_ref_path(path)
                            })
                            .unwrap_or(false)
                })
                .cloned()
                .collect(),
            Address::TagGroup(tag) => {
                todos.iter().filter(|t| t.has_tag(tag)).cloned().collect()
            }
        })
    }

    /// Current snapshot first; falls back to VCS history at HEAD.
    pub fn find(&self, addr: &Address) -> Result<Vec<Todo>> {
        let current = self.find_current(addr)?;
        if !current.is_empty() {
            return Ok(current);
        }
        self.find_for_version(addr, "HEAD")
    }

    /// Members of a tag group: current snapshot, or all of history.
    pub fn find_group(&self, tag: &str, include_completed: bool) -> Result<Vec<Todo>> {
        let todos = if include_completed {
            self.get_all_todos()?
        } else {
            self.get_current_todos()?
        };
        Ok(todos.into_iter().filter(|t| t.has_tag(tag)).collect())
    }

    /// Stage exactly the removal of a todo's comment lines into the index.
    ///
    /// Uses a synthetic patch covering only the todo's lines, so unrelated
    /// worktree changes (even in the same file) stay unstaged and out of the
    /// completion commit.
    pub fn stage_todo_removal(&mut self, todo: &Todo) -> Result<()> {
        let vcs = self
            .vcs
            .as_mut()
            .ok_or("todo commit requires a git repository")?;
        Ok(vcs.stage_todo_removal(todo)?)
    }

    /// Commit the currently staged index contents on top of HEAD.
    pub fn commit(&mut self, message: &str) -> Result<()> {
        let vcs = self
            .vcs
            .as_mut()
            .ok_or("todo commit requires a git repository")?;
        Ok(vcs.commit(message)?)
    }

    /// Trace a todo's history through the VCS (blame-driven).
    pub fn trace(&self, todo: &Todo) -> Result<Vec<(CommitMetadata, Todo)>> {
        let vcs = self
            .vcs
            .as_ref()
            .ok_or("todo trace requires a git repository")?;
        Ok(vcs.trace_todo(todo)?)
    }
}
