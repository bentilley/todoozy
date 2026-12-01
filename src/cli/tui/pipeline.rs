//! Background todo-loading pipeline for the TUI.
//!
//! Stages:
//!   1. The filesystem scan streams todos to the app as they're found
//!      (plus a VCS history scan in parallel, if requested — those todos
//!      carry their own dates).
//!   2. Each fs todo is queued for background tracing to hydrate its
//!      creation date, one VCS backend per rayon worker.
//!
//! Refresh: the app bumps `generation` and starts a new pipeline; stale
//! workers check it before sending and wind down quietly.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rayon::prelude::*;
use todoozy::provider::vcs::{create_vcs_backend, CommitStatus};
use todoozy::provider::FileSystemProvider;
use todoozy::todo::Todo;

/// Key matching pipeline results back to todos: (file_path, start_line).
pub type TodoKey = (PathBuf, usize);

pub enum PipelineMsg {
    /// A todo found by the filesystem scan.
    FsTodo(Todo),
    /// The filesystem scan finished (traces may still be running).
    FsScanDone,
    /// Todos reconstructed from VCS history (carry their own dates).
    VcsTodos(Vec<Todo>),
    /// A background trace hydrated a todo's creation date.
    /// `committed` is None when there's no VCS backend to ask.
    Traced {
        key: TodoKey,
        creation: Option<DateTime<Utc>>,
        committed: Option<bool>,
    },
    /// Non-fatal worker error.
    Error(String),
}

pub fn todo_key(todo: &Todo) -> Option<TodoKey> {
    todo.location
        .file_path
        .clone()
        .map(|p| (p, todo.location.start_line_num))
}

pub fn start(
    todo_token: String,
    exclude: Vec<String>,
    include_vcs: bool,
    generation: Arc<AtomicU64>,
) -> Receiver<PipelineMsg> {
    let gen = generation.load(Ordering::SeqCst);
    let (tx, rx) = channel();

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let alive = move |generation: &Arc<AtomicU64>| generation.load(Ordering::SeqCst) == gen;

    // Stage 1 + 2: fs scan streaming into the app and the trace queue.
    {
        let tx = tx.clone();
        let generation = Arc::clone(&generation);
        let cwd = cwd.clone();
        let todo_token = todo_token.clone();
        std::thread::spawn(move || {
            let provider = FileSystemProvider::new(&todo_token, exclude);
            let (trace_tx, trace_rx) = channel::<Todo>();

            let scan_result = provider.scan_streaming(|todo| {
                if !alive(&generation) {
                    return;
                }
                if todo.location.file_path.is_some() {
                    let _ = trace_tx.send(todo.clone());
                }
                let _ = tx.send(PipelineMsg::FsTodo(todo));
            });

            if let Err(e) = scan_result {
                let _ = tx.send(PipelineMsg::Error(format!("scan error: {}", e)));
            }
            // Close the trace queue so workers wind down, then tell the app.
            drop(trace_tx);
            let _ = tx.send(PipelineMsg::FsScanDone);

            // Stage 2 (cont.): background tracing, one backend per worker.
            trace_rx
                .into_iter()
                .par_bridge()
                .map_init(
                    || create_vcs_backend(&cwd, &todo_token, None).ok(),
                    |vcs, todo| {
                        if !alive(&generation) {
                            return;
                        }
                        let Some(vcs) = vcs.as_ref() else {
                            return;
                        };
                        let key = (
                            todo.location.file_path.clone().unwrap_or_default(),
                            todo.location.start_line_num,
                        );
                        // Committed-ness first (cheap HEAD comparison):
                        // worktree-only todos can't be traced, so skip the
                        // blame walk for them.
                        let committed = vcs
                            .commit_status(&todo)
                            .ok()
                            .map(|status| status != CommitStatus::WorktreeOnly);
                        let creation = match committed {
                            Some(false) => None,
                            _ => vcs
                                .trace_todo(&todo)
                                .ok()
                                .and_then(|history| history.last().map(|(meta, _)| meta.timestamp)),
                        };
                        if alive(&generation) {
                            let _ = tx.send(PipelineMsg::Traced {
                                key,
                                creation,
                                committed,
                            });
                        }
                    },
                )
                .collect::<()>()
        });
    }

    // Stage 1 (parallel): VCS history scan, only if requested.
    if include_vcs {
        let tx = tx.clone();
        let generation = Arc::clone(&generation);
        std::thread::spawn(move || {
            match create_vcs_backend(&cwd, &todo_token, None) {
                Ok(vcs) => match vcs.get_all_todos() {
                    Ok(todos) if alive(&generation) => {
                        let _ = tx.send(PipelineMsg::VcsTodos(todos.into_iter().collect()));
                    }
                    Err(e) => {
                        let _ = tx.send(PipelineMsg::Error(format!("vcs scan error: {}", e)));
                    }
                    _ => {}
                },
                Err(_) => {
                    let _ = tx.send(PipelineMsg::Error("no VCS backend available".into()));
                }
            }
        });
    }

    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pipeline_streams_fs_and_vcs_todos() {
        let generation = Arc::new(AtomicU64::new(0));
        let rx = start("TODO".to_string(), vec![], true, generation);

        let mut fs = 0;
        let mut vcs = 0;
        let mut fs_done = false;
        for msg in rx.iter() {
            match msg {
                PipelineMsg::FsTodo(_) => fs += 1,
                PipelineMsg::FsScanDone => fs_done = true,
                PipelineMsg::VcsTodos(todos) => vcs += todos.len(),
                PipelineMsg::Traced { .. } => {}
                PipelineMsg::Error(e) => panic!("pipeline error: {}", e),
            }
        }

        assert!(fs > 0, "fs todos should stream");
        assert!(fs_done, "fs scan should complete");
        assert!(vcs > 0, "vcs todos should arrive in a git repo");
    }
}
