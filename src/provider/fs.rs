use crate::fs::{FileTypeAwarePath, Walk, WalkConfig};
use crate::todo::{parser::TodoParser, Todo, Todos};
use super::error::Result;
use std::sync::{Arc, Mutex};

pub struct FileSystemProvider {
    exclude: Vec<String>,
    todo_parser: TodoParser,
}

impl FileSystemProvider {
    pub fn new(todo_token: &str, exclude: Vec<String>) -> Self {
        Self {
            exclude,
            todo_parser: TodoParser::new(todo_token),
        }
    }

    fn parse_files(&self, files: Walk) -> Result<Todos> {
        let todos: Arc<Mutex<Vec<Todo>>> = Arc::new(Mutex::new(Vec::new()));

        files.run(|| {
            let todos = Arc::clone(&todos);
            move |path: &std::path::Path| -> bool {
                if let Ok(ref mut tdz) = self.parse_file(path) {
                    todos.lock().unwrap().append(tdz);
                }
                true
            }
        });

        let todos = Arc::try_unwrap(todos)
            .expect("Walk should have completed")
            .into_inner()
            .unwrap();
        Ok(todos.into())
    }

    // TODO (C) Is there a way to implement this more like a go channel +async-refactor
    //
    // i.e. can we return a stream of todos as they're found, rather than having the caller pass
    // a callback? I'm not too confident that this would be strictly better, or just more resemble
    // code that I'm more familiar with...
    /// Stream todos to `on_todo` as they're found (order unspecified).
    ///
    /// The callback returns whether to keep scanning; returning `false`
    /// quits the walk early (consumer shutdown).
    pub fn scan_streaming(&self, on_todo: impl Fn(Todo) -> bool + Send + Sync) -> Result<()> {
        let walk = Walk::new(&WalkConfig::new(".", Some(&self.exclude)));
        walk.run(|| {
            let on_todo = &on_todo;
            move |path: &std::path::Path| -> bool {
                if let Ok(todos) = self.parse_file(path) {
                    for todo in todos {
                        if !on_todo(todo) {
                            return false;
                        }
                    }
                }
                true
            }
        });
        Ok(())
    }

    /// Todos in the current worktree snapshot.
    pub fn get_todos(&self) -> Result<Todos> {
        let walk = Walk::new(&WalkConfig::new(".", Some(&self.exclude)));
        self.parse_files(walk)
    }

    pub fn parse_file(&self, file_path: &std::path::Path) -> Result<Vec<Todo>> {
        let file_type = file_path.get_filetype().ok_or("Invalid file type")?;
        let file_name = file_path.to_str().ok_or("Invalid file path")?;

        let text = match std::fs::read_to_string(file_path) {
            Ok(text) => text,
            Err(_) => return Err(format!("Failed to read file: {}", file_name).into()),
        };

        Ok(self
            .todo_parser
            .parse_text(&text, file_type)
            .into_iter()
            .map(|mut todo| {
                todo.location.file_path = Some(file_path.to_path_buf());
                todo
            })
            .collect())
    }
}
