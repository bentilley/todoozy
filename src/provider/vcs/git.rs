// Git backend for VCS TODO history extraction

use super::{
    error::{Error, Result},
    CommitStatus, VcsBackend,
};
use crate::fs::{FileType, FileTypeAwarePath};
use crate::todo::{parser::TodoParser, Todo, Todos};
use chrono::{DateTime, TimeZone, Utc};
use git2::{ApplyLocation, BlameOptions, Commit, Diff, DiffOptions, Oid, Repository};
use itertools::Itertools;
use rayon::prelude::*;
use std::collections::HashMap;
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};

/// How the trace walk locates a todo's previous incarnation in a parent commit: the parent-lookup
/// step maps `(todo, commit) -> prev_todo?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MatchAlgorithm {
    /// Exact title-or-line match, bounded by blame. Only reports what blame supports; the default.
    #[default]
    Title,
    /// Falls back to similarity-scored matching, bounded by the commit<->parent diff, when exact
    /// lookup dead-ends. Used for todos whose title, line, and/or path all changed in one commit.
    Fuzzy,
}

impl std::str::FromStr for MatchAlgorithm {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "title" => Ok(MatchAlgorithm::Title),
            "fuzzy" => Ok(MatchAlgorithm::Fuzzy),
            other => Err(format!(
                "unknown match algorithm '{}', expected 'title' or 'fuzzy'",
                other
            )),
        }
    }
}

/// Knobs for a trace walk: which parent-lookup algorithm to use, and
/// whether to annotate non-obvious matches on stderr.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MatchOptions {
    pub algorithm: MatchAlgorithm,
    pub verbose: bool,
}

impl MatchAlgorithm {
    /// Pick the previous incarnation of `current` out of parent-side `candidates` (todos with their
    /// `location.file_path` set).
    ///
    /// `Title` matches by title or line number. `Fuzzy` scores every candidate (title dominates,
    /// then path relationship, then body) and returns the best above the threshold; near-ties are
    /// an error rather than a guess. Non-exact fuzzy picks are annotated on stderr when `verbose`
    /// is set, so trace output shows where blame support ends.
    pub fn find<'a>(
        &self,
        current: &Todo,
        candidates: &'a [Todo],
        verbose: bool,
    ) -> std::result::Result<Option<&'a Todo>, Error> {
        match self {
            MatchAlgorithm::Title => Ok(candidates
                .iter()
                .find(|t| t.title == current.title)
                .or_else(|| {
                    candidates
                        .iter()
                        .find(|t| t.location.start_line_num == current.location.start_line_num)
                })),
            MatchAlgorithm::Fuzzy => {
                let mut scored: Vec<(f64, &Todo)> = candidates
                    .iter()
                    .map(|cand| (match_score(current, cand), cand))
                    .filter(|(score, _)| *score >= FUZZY_MIN_SCORE)
                    .collect();
                scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
                match scored.as_slice() {
                    [] => Ok(None),
                    [(score, cand)] => {
                        Self::annotate(current, cand, *score, verbose);
                        Ok(Some(cand))
                    }
                    [(best_score, best), (runner_up_score, runner_up), ..]
                        if best_score - runner_up_score <= FUZZY_AMBIGUITY_MARGIN =>
                    {
                        Err(Error::Custom(format!(
                            "ambiguous fuzzy match for '{}': '{}' ({}) and '{}' ({}) score within {:.2}",
                            current.title,
                            best.title,
                            best.location,
                            runner_up.title,
                            runner_up.location,
                            FUZZY_AMBIGUITY_MARGIN
                        )))
                    }
                    [(score, cand), ..] => {
                        Self::annotate(current, cand, *score, verbose);
                        Ok(Some(cand))
                    }
                }
            }
        }
    }

    /// One-line stderr note for a fuzzy pick that isn't an exact match.
    fn annotate(current: &Todo, cand: &Todo, score: f64, verbose: bool) {
        if verbose && score < 1.0 {
            eprintln!(
                "trace: fuzzy match for '{}' -> '{}' at {} ({:.0}% confidence)",
                current.title,
                cand.title,
                cand.location,
                score * 100.0
            );
        }
    }
}

/// Weight of title similarity in the fuzzy match score.
const FUZZY_TITLE_WEIGHT: f64 = 0.6;
/// Weight of the path relationship in the fuzzy match score.
const FUZZY_PATH_WEIGHT: f64 = 0.25;
/// Weight of body (description) similarity in the fuzzy match score.
const FUZZY_BODY_WEIGHT: f64 = 0.15;
/// Fuzzy candidates below this score are never matched.
const FUZZY_MIN_SCORE: f64 = 0.55;
/// Two fuzzy candidates scoring within this margin are ambiguous.
const FUZZY_AMBIGUITY_MARGIN: f64 = 0.05;

/// Similarity of `current` (as of the walked commit) to a candidate todo from a parent: title
/// dominates, path relationship second, body last.
fn match_score(current: &Todo, cand: &Todo) -> f64 {
    let path_of = |t: &Todo| {
        t.location
            .file_path
            .as_deref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let (current_path, cand_path) = (path_of(current), path_of(cand));
    let path = if current_path == cand_path {
        1.0
    } else {
        string_similarity(&current_path, &cand_path)
    };
    FUZZY_TITLE_WEIGHT * string_similarity(&current.title, &cand.title)
        + FUZZY_PATH_WEIGHT * path
        + FUZZY_BODY_WEIGHT
            * string_similarity(
                current.description.as_deref().unwrap_or(""),
                cand.description.as_deref().unwrap_or(""),
            )
}

/// Case-insensitive normalized Levenshtein similarity (strsim): 1.0
/// (identical) to 0.0 (disjoint). Levenshtein treats substitutions,
/// insertions, and deletions symmetrically, which is how todo titles
/// drift between commits (word swaps, rewording, typos).
fn string_similarity(a: &str, b: &str) -> f64 {
    strsim::normalized_levenshtein(&a.to_lowercase(), &b.to_lowercase())
}

/// Metadata extracted from a commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommitMetadata {
    pub sha: String,
    pub timestamp: DateTime<Utc>,
    pub author_name: String,
    pub author_email: String,
}

impl From<&Commit<'_>> for CommitMetadata {
    fn from(commit: &Commit) -> Self {
        let timestamp = Utc
            .timestamp_opt(commit.time().seconds(), 0)
            .single()
            .unwrap_or_else(Utc::now);
        let author = commit.author();
        Self {
            sha: commit.id().to_string(),
            timestamp,
            author_name: author.name().unwrap_or("Unknown").to_string(),
            author_email: author.email().unwrap_or("").to_string(),
        }
    }
}

#[derive(Debug, Clone)]
enum Event {
    Add(Oid, String),
    Update(Oid, String),
    Remove(Oid, String),
}

/// Git-based VCS backend for extracting TODO lifecycle data.
pub struct GitBackend {
    repo: Repository,
    /// Optional commit-ish that limits how far back to scan. Commits before this are excluded.
    cutoff: Option<String>,
    parser: TodoParser,
    /// Commit status per worktree file. `commit_status` parses the HEAD
    /// version of the file and checks its index/worktree state, so todos
    /// sharing a file share the cost.
    ///
    /// Validity contract: entries hold while HEAD, the index, and the
    /// worktree status of the file are unchanged. The backend invalidates
    /// on its own mutations (`commit`, `stage_todo_removal`); changes made
    /// outside the backend (e.g. `git commit` in another terminal) are
    /// invisible until a fresh backend is created.
    status_cache: RefCell<HashMap<PathBuf, CommitStatus>>,
}

impl GitBackend {
    /// Create a new GitBackend for the repository at the given path.
    ///
    /// # Arguments
    /// * `path` - Path within the repository
    /// * `todo_token` - The token used to identify TODOs (e.g., "TODO")
    /// * `cutoff` - Optional commit-ish (tag, branch, SHA) that limits how far back to scan.
    ///   Commits before the cutoff are excluded. The cutoff commit itself is included.
    pub fn new(path: &Path, todo_token: &str, cutoff: Option<String>) -> Result<Self> {
        let repo = Repository::discover(path).map_err(|e| {
            if e.code() == git2::ErrorCode::NotFound {
                Error::NotARepository
            } else {
                Error::from(e)
            }
        })?;

        Ok(GitBackend {
            repo,
            cutoff,
            parser: TodoParser::new(todo_token),
            status_cache: RefCell::new(HashMap::new()),
        })
    }

    fn get_repo_path(&self) -> PathBuf {
        self.repo
            .workdir()
            .unwrap_or_else(|| self.repo.path())
            .to_path_buf()
    }

    /// Resolve `path` to a path relative to the repository root, suitable for
    /// use as a git2 pathspec or `Index::add_path` argument.
    ///
    /// Canonicalizes `path` first so that relative paths (e.g. `./src/lib.rs`
    /// from `Walk`) are resolved to absolute before stripping the repo-root
    /// prefix, otherwise git2 pathspec matching fails. If the canonicalized
    /// path does not live under the repo root, it is returned unchanged.
    fn to_repo_relative_path(&self, path: &Path) -> Result<PathBuf> {
        let repo_root = self.get_repo_path();
        let abs_path = path
            .canonicalize()
            .map_err(|e| Error::Custom(e.to_string()))?;
        Ok(match abs_path.strip_prefix(&repo_root) {
            Ok(rel) => rel.to_path_buf(),
            Err(_) => abs_path,
        })
    }

    /// Resolve the cutoff commit if one was specified.
    fn get_cutoff_commit(&self) -> Result<Option<Commit<'_>>> {
        if let Some(ref cutoff) = self.cutoff {
            match self.repo.revparse_single(cutoff) {
                Ok(obj) => Ok(Some(obj.peel_to_commit().map_err(|e| {
                    Error::GitError(format!(
                        "cutoff `{}` is not a commit: {}",
                        cutoff,
                        e.message()
                    ))
                })?)),
                Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
                Err(e) => Err(Error::GitError(format!(
                    "failed to resolve cutoff `{}`: {}",
                    cutoff,
                    e.message()
                ))),
            }
        } else {
            Ok(None)
        }
    }

    fn parse_commit(
        repo: &Repository,
        parser: &TodoParser,
        oid: Oid,
        cutoff: Oid,
    ) -> Result<HashMap<u64, Vec<Event>>> {
        let commit = repo.find_commit(oid)?;

        // For root commits (no parents or cutoff commit), diff against empty tree
        let parents = if commit.parent_count() == 0 || oid == cutoff {
            vec![None]
        } else {
            commit.parents().map(Some).collect()
        };

        let mut events: HashMap<u64, Vec<Event>> = HashMap::new();

        for parent in parents {
            let parent_tree = parent.as_ref().map(|p| p.tree()).transpose()?;

            let mut line_changes: HashMap<u64, Event> = HashMap::new();

            let mut diff_opts = DiffOptions::new();
            diff_opts.skip_binary_check(true);
            for pattern in FileType::supported_pathspecs() {
                diff_opts.pathspec(pattern);
            }
            let diff = repo.diff_tree_to_tree(
                parent_tree.as_ref(),
                Some(&commit.tree()?),
                Some(&mut diff_opts),
            )?;

            diff.foreach(
                &mut |_file: git2::DiffDelta<'_>, _| true,
                None,
                None,
                Some(&mut |file: git2::DiffDelta<'_>, _, line: git2::DiffLine| {
                    let file_path = match line.origin() {
                        '+' => file.new_file().path(),
                        '-' => file.old_file().path(),
                        _ => return true,
                    };
                    let file_type = match file_path.and_then(|p| p.get_filetype_from_name()) {
                        Some(ft) => ft,
                        None => return true,
                    };
                    let file_path_name = match file_path.and_then(|p| p.to_str()) {
                        Some(name) => name,
                        None => return true,
                    }
                    .to_string();
                    let status = match line.origin() {
                        '+' => Event::Add(oid, file_path_name.clone()),
                        '-' => {
                            let parent_oid = parent.as_ref().unwrap().id();
                            Event::Remove(parent_oid, file_path_name.clone())
                        }
                        _ => return true,
                    };
                    let mut todo = match parser
                        .parse_bytes(line.content(), file_type)
                        .into_iter()
                        .exactly_one()
                    {
                        Ok(todo) => todo,
                        Err(_) => return true, // Skip
                    };
                    // Events are keyed by the todo's ref (path + title). Note: a title edit within
                    // one commit looks like a removal + a new todo here; accepted (heuristic
                    // identity - trace follows the truth via blame).
                    todo.location.file_path = Some(file_path_name.clone().into());
                    let ref_hash = todo.ref_hash();
                    use Event::*;
                    match line_changes.get(&ref_hash) {
                        Some(existing) => match (existing, status) {
                            (Add(_, _), Remove(oid, file_path_name))
                            | (Remove(_, _), Add(oid, file_path_name)) => {
                                // Add + Remove => Move
                                line_changes.insert(ref_hash, Update(oid, file_path_name));
                            }
                            // Same kind seen twice: keep the existing event. (No logging here
                            // - background TUI workers must never write to the terminal.)
                            // TODO (C) Consider ways to surface these errors to the user +errors
                            //
                            // We can't log to the terminal as that messes up the CLI output, and
                            // especially the TUI, but don't want to just ignore these
                            _ => {}
                        },
                        None => {
                            line_changes.insert(ref_hash, status);
                        }
                    }
                    true
                }),
            )?;

            for (ref_hash, event) in line_changes {
                events.entry(ref_hash).or_default().push(event);
            }
        }

        Ok(events)
    }

    fn revparse_todos(&self, for_commit: Oid) -> Result<Todos> {
        let mut revwalk = self.repo.revwalk()?;

        revwalk.push(for_commit).map_err(|e| {
            if e.code() == git2::ErrorCode::NotFound {
                return Error::GitError(format!("commit {} not found", for_commit));
            }
            Error::from(e)
        })?;
        // revwalk.push_head().map_err(|e| {
        //     if e.code() == git2::ErrorCode::UnbornBranch {
        //         return Error::GitError("repository has no commits".to_string());
        //     }
        //     Error::from(e)
        // })?;

        if let Some(cutoff_commit) = self.get_cutoff_commit()? {
            for parent in cutoff_commit.parents() {
                revwalk.hide(parent.id())?;
            }
        }
        let cutoff_oid = if let Some(cutoff_commit) = self.get_cutoff_commit()? {
            cutoff_commit.id()
        } else {
            Oid::zero() // Dummy OID that won't match any real commit
        };

        revwalk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME | git2::Sort::REVERSE)?;

        let mut todos: HashMap<u64, Todo> = HashMap::new();

        let repo_path = &self.get_repo_path();
        let parser = &self.parser;

        let oids: Vec<Oid> = revwalk
            .into_iter()
            .filter_map(|oid_result| oid_result.ok())
            .collect();

        let results: Vec<Result<HashMap<u64, Vec<Event>>>> = oids
            .par_iter()
            .map(|oid| {
                let thread_repo = Repository::open(repo_path)?;
                Self::parse_commit(&thread_repo, parser, *oid, cutoff_oid)
            })
            .collect();

        let mut events: HashMap<u64, Vec<Event>> = HashMap::new();

        for result in results {
            match result {
                Ok(commit_events) => {
                    for (ref_hash, evs) in commit_events {
                        events.entry(ref_hash).or_default().extend(evs);
                    }
                }
                Err(e) => eprintln!("Error parsing commit: {:?}", e),
            }
        }

        for (ref_hash, events) in events.iter() {
            use Event::*;
            let created_datetime = match events.first() {
                Some(event) => match event {
                    Add(oid, _) => {
                        let commit = self.repo.find_commit(*oid)?;
                        Utc.timestamp_opt(commit.time().seconds(), 0)
                            .single()
                            .unwrap_or_else(Utc::now)
                    }
                    _ => unreachable!("First event must be an add.."),
                },
                None => continue,
            };
            let todo = match events.last() {
                Some(event) => match event {
                    Remove(oid, path) => {
                        let commit = self.repo.find_commit(*oid)?;
                        let file_blob = commit
                            .tree()?
                            .get_path(Path::new(path))?
                            .to_object(&self.repo)?
                            .peel_to_blob()?;
                        let mut t = match self
                            .parser
                            .parse_bytes(
                                file_blob.content(),
                                Path::new(path).get_filetype_from_name().unwrap(),
                            )
                            .into_iter()
                            .map(|mut todo| {
                                todo.location.file_path = Some(path.clone().into());
                                todo
                            })
                            .find(|todo| todo.ref_hash() == *ref_hash)
                        {
                            Some(todo) => todo,
                            None => continue,
                        };
                        t.creation_date = Some(created_datetime);
                        t.completion_date = Some(
                            Utc.timestamp_opt(commit.time().seconds(), 0)
                                .single()
                                .unwrap_or_else(Utc::now),
                        );
                        t
                    }
                    Add(oid, path) | Update(oid, path) => {
                        let commit = self.repo.find_commit(*oid)?;
                        let file_blob = commit
                            .tree()?
                            .get_path(Path::new(path))?
                            .to_object(&self.repo)?
                            .peel_to_blob()?;
                        let mut t = match self
                            .parser
                            .parse_bytes(
                                file_blob.content(),
                                Path::new(path).get_filetype_from_name().unwrap(),
                            )
                            .into_iter()
                            .map(|mut todo| {
                                todo.location.file_path = Some(path.clone().into());
                                todo
                            })
                            .find(|todo| todo.ref_hash() == *ref_hash)
                        {
                            Some(todo) => todo,
                            None => continue,
                        };
                        t.creation_date = Some(created_datetime);
                        t
                    }
                },
                None => continue,
            };
            // Anything the VCS returns is committed by definition.
            let mut todo = todo;
            todo.commit_status = Some(CommitStatus::Committed);
            todos.insert(*ref_hash, todo);
        }

        Ok(todos.into_values().collect::<Vec<_>>().into())
    }

    /// Build a synthetic unified-diff patch that stages exactly the removal of the TODO comment
    /// spanning `[start_line, end_line]` (1-based, inclusive, in the worktree file as it was before
    /// removal).
    ///
    /// The patch is built from the index→worktree diff: deletion lines whose worktree position
    /// falls in the range are included verbatim, plus one context line on each side. All other
    /// changes — unstaged WIP anywhere in the file — are ignored, so applying the patch to the
    /// index stages exactly the todo removal.
    fn build_todo_removal_patch(
        &self,
        diff: &Diff<'_>,
        start_line: u32,
        end_line: u32,
    ) -> Result<Vec<u8>> {
        let mut patch: Vec<u8> = Vec::new();
        let mut lines: Vec<u8> = Vec::new();

        let mut num_context: u32 = 0;
        let mut num_deletions: u32 = 0;
        // Additions seen so far in the diff. A deletion line only carries an index (old-file) line
        // number; index number plus this shift gives its position in worktree numbering, which is
        // what `[start_line, end_line]` uses (the todo's lines were numbered before removal).
        let mut worktree_shift: u32 = 0;
        // Old-file position where the synthetic hunk starts.
        let mut hunk_start: u32 = end_line;

        diff.foreach(
            &mut |delta, _| {
                let index_file = delta.old_file();
                let workdir_file = delta.new_file();

                let index_path = match index_file.path() {
                    Some(p) => p.display().to_string(),
                    None => return false,
                };
                let workdir_path = match workdir_file.path() {
                    Some(p) => p.display().to_string(),
                    None => return false,
                };

                let index_oid = index_file.id().to_string();
                let workdir_oid = workdir_file.id().to_string();
                let mode = u32::from(workdir_file.mode());

                write!(
                    &mut patch,
                    "diff --git i/{} w/{}\nindex {}..{} {:o}\n--- i/{}\n+++ w/{}\n",
                    index_path,
                    workdir_path,
                    &index_oid[..7],
                    &workdir_oid[..7],
                    mode,
                    index_path,
                    workdir_path,
                )
                .unwrap();

                true
            },
            None,
            None,
            Some(&mut |_delta, _hunk, line| {
                use git2::DiffLineType::*;
                match line.origin_value() {
                    Addition => {
                        worktree_shift += 1;
                    }
                    Deletion => {
                        let old_lineno = line.old_lineno().unwrap();
                        let worktree_pos = old_lineno + worktree_shift;
                        if worktree_pos >= start_line && worktree_pos <= end_line {
                            if old_lineno < hunk_start {
                                hunk_start = old_lineno;
                            }
                            num_deletions += 1;
                            lines.push(b'-');
                            lines.extend_from_slice(line.content());
                        }
                    }
                    Context => {
                        // Context lines already carry worktree numbering in new_lineno.
                        let new_lineno = line.new_lineno().unwrap();
                        if new_lineno >= start_line.saturating_sub(1) && new_lineno <= end_line + 1
                        {
                            let old_lineno = line.old_lineno().unwrap();
                            if old_lineno < hunk_start {
                                hunk_start = old_lineno;
                            }
                            num_context += 1;
                            lines.push(b' ');
                            lines.extend_from_slice(line.content());
                        }
                    }
                    _ => {}
                }

                true
            }),
        )?;

        if num_deletions == 0 {
            return Err(Error::Custom(format!(
                "TODO at lines {start_line}-{end_line} not found in unstaged changes; \
                 it may already be committed, or the removal was staged elsewhere"
            )));
        }

        // Single hunk applied to the index: the new-file start matches the old-file start because
        // nothing before the hunk shifts line numbers in the index version.
        writeln!(
            &mut patch,
            "@@ -{0},{1} +{0},{2} @@",
            hunk_start,
            num_deletions + num_context,
            num_context,
        )
        .unwrap();
        patch.extend(lines);

        Ok(patch)
    }

    /// Parse all TODOs from `rel_path` as it exists in `commit`.
    ///
    /// Returns an empty `Vec` if the file does not exist in `commit` (e.g. it was added later or
    /// already deleted at this point in history).
    fn todos_in_commit_file(&self, commit: &Commit<'_>, rel_path: &Path) -> Result<Vec<Todo>> {
        let entry = match commit.tree()?.get_path(rel_path) {
            Ok(entry) => entry,
            Err(_) => return Ok(Vec::new()),
        };
        let blob = entry.to_object(&self.repo)?.peel_to_blob()?;
        let file_type = rel_path.get_filetype_from_name().ok_or_else(|| {
            Error::Custom(format!("unsupported file type: {}", rel_path.display()))
        })?;
        Ok(self.parser.parse_bytes(blob.content(), file_type))
    }

    /// A plain-English reason a todo cannot be traced, when the worktree-vs-HEAD relationship
    /// explains it. Returns None when the todo's committed state doesn't obviously explain a trace
    /// failure.
    fn explain_trace_failure(&self, todo: &Todo, rel_path: &Path) -> Option<Error> {
        // A completed todo is no longer at HEAD by definition, so the blame walk (anchored on the
        // HEAD file) cannot follow it. That is not a worktree state to fix - say what happened
        // instead of misreporting it as worktree-only.
        if let Some(completion) = todo.completion_date {
            return Some(Error::Custom(format!(
                "todo was completed {}; blame tracing only covers todos still present at HEAD",
                completion.format("%Y-%m-%d"),
            )));
        }
        match self.commit_status(todo) {
            Ok(CommitStatus::WorktreeOnly) => Some(Error::Custom(
                "todo only exists in the worktree (not yet committed); commit it before tracing"
                    .to_string(),
            )),
            Ok(CommitStatus::Dirty) => Some(Error::Custom(format!(
                "file {} has uncommitted changes; blame line numbers may not line up - commit or stash the file and retry",
                rel_path.display()
            ))),
            _ => None,
        }
    }

    fn get_history_for_todo(
        &self,
        todo: &Todo,
        options: MatchOptions,
    ) -> Result<Vec<(CommitMetadata, Todo)>> {
        // TODO (B) Reconcile the blame-walk and event-walk trace paths +vcs +refactor
        //
        // trace_todo (this blame walk) and revparse_todos (the event walk
        // behind get_all_todos/get_todos_for_version) are two parallel
        // todo-history mechanisms with inconsistent coverage:
        //
        // - The blame walk anchors on the todo's line in the HEAD/worktree
        //   file, so it can only trace todos still present at HEAD. A todo
        //   completed before HEAD has no anchor: its lines are gone, and
        //   the failure surfaces as explain_trace_failure ("todo was
        //   completed ...", "worktree-only", "no blame info") rather than
        //   as the history it actually has.
        // - The event walk knows the full lifecycle of every todo (Add ->
        //   Update* -> Remove per ref), completed ones included, but keys
        //   strictly on ref (path + title), so it sees a title edit as
        //   remove+add rather than one todo evolving - which is exactly
        //   what the blame walk's fuzzy matching exists for.
        //
        // Fix rather than report: a unified trace should seed from the
        // event history (exact for completed todos) and only fall back to
        // blame where the event chain has a gap (renames, title changes),
        // so trace works for any todo that ever existed and both paths
        // agree on what a todo's history is.
        // 1. get the file path for the todo
        let file_path = todo
            .location
            .file_path
            .as_ref()
            .ok_or_else(|| Error::Custom("todo has no file path".to_string()))?;
        // `file_path` on todos from `get_all_todos`/`revparse_todos` is already
        // repo-relative (and may no longer exist on disk for removed todos), so
        // only resolve it when it can be canonicalized; otherwise use it as-is.
        let rel_path = self
            .to_repo_relative_path(file_path)
            .unwrap_or_else(|_| file_path.clone());

        // 2. get the git blame for that file path
        let blame = self.repo.blame_file(&rel_path, None).map_err(|e| {
            self.explain_trace_failure(todo, &rel_path)
                .unwrap_or(e.into())
        })?;
        // 3. get the blame hunk for the start line of the todo
        let hunk = blame
            .get_line(todo.location.start_line_num)
            .ok_or_else(|| {
                self.explain_trace_failure(todo, &rel_path).unwrap_or_else(|| {
                    Error::Custom(format!(
                        "no blame info for {}:{}",
                        rel_path.display(),
                        todo.location.start_line_num
                    ))
                })
            })?;
        // 4. get the commit for that hunk (target commit)
        let mut commit = self.repo.find_commit(hunk.final_commit_id())?;

        // The hunk's path is the path of the file as it existed in `commit`,
        // which may differ from `rel_path` (HEAD's path) if the file was
        // renamed at some point between `commit` and HEAD.
        let mut tracking_path = hunk
            .path()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| rel_path.clone());

        // 5. get the blob for the target commit and file path and parse all todos from that blob
        //
        // The hunk covers a contiguous run of lines starting at `hunk.final_start_line()` (HEAD's
        // numbering) / `hunk.orig_start_line()` (the target commit's own numbering). Translate the
        // todo's HEAD line number to the target commit's numbering by applying the same offset from
        // the start of the hunk.
        let target_line =
            hunk.orig_start_line() + (todo.location.start_line_num - hunk.final_start_line());
        let todos = self.todos_in_commit_file(&commit, &tracking_path)?;
        let mut current = todos
            .into_iter()
            .find(|t| t.location.start_line_num == target_line)
            .ok_or_else(|| {
                // The todo may be worktree-only, or uncommitted edits may have shifted blame lines;
                // say so plainly if so.
                self.explain_trace_failure(todo, &rel_path)
                    .unwrap_or_else(|| Error::Custom("todo not found in blamed commit".to_string()))
            })?;
        current.location.file_path = Some(tracking_path.clone());

        let mut history = Vec::new();

        loop {
            history.push((CommitMetadata::from(&commit), current.clone()));

            // 6. For each parent, locate this todo's previous incarnation (per the match
            //    algorithm), then re-blame the file it was found in with that parent set as the
            //    *newest* commit to consider. The resulting hunk for the todo's line tells us the
            //    commit that actually last touched it before `parent` - which may be the parent
            //    itself, or an earlier ancestor if the parent simply inherited the line unchanged
            //    (e.g. unrelated edits elsewhere in the file, or merge commits).
            let mut next: Option<(git2::Oid, PathBuf, usize)> = None;

            for parent in commit.parents() {
                let candidates =
                    self.parent_candidates(&commit, &parent, &tracking_path, options.algorithm)?;
                let parent_todo =
                    match options
                        .algorithm
                        .find(&current, &candidates, options.verbose)
                    {
                        Ok(Some(todo)) => todo,
                        Ok(None) => continue, // todo doesn't exist on this parent's side
                        Err(e) => return Err(e),
                    };

                let blame_path = parent_todo
                    .location
                    .file_path
                    .clone()
                    .unwrap_or_else(|| tracking_path.clone());
                let mut opts = BlameOptions::new();
                opts.newest_commit(parent.id());
                let parent_blame = self.repo.blame_file(&blame_path, Some(&mut opts))?;
                let parent_hunk = parent_blame
                    .get_line(parent_todo.location.start_line_num)
                    .ok_or_else(|| {
                        Error::Custom(format!(
                            "no blame info for {}:{}",
                            blame_path.display(),
                            parent_todo.location.start_line_num
                        ))
                    })?;

                let next_path = parent_hunk
                    .path()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| blame_path.clone());
                // The hunk covers a contiguous run of lines; translate the
                // todo's line within the hunk the same way step 5 does, so
                // `next_line` is the todo's line in the blamed commit's own
                // numbering (not merely the hunk's start line).
                let next_line = parent_hunk.orig_start_line()
                    + (parent_todo.location.start_line_num - parent_hunk.final_start_line());

                next = Some((parent_hunk.final_commit_id(), next_path, next_line));
                break;
            }

            // 7. If no parent has this todo, `commit` is the one that created
            //    it and we're done. Otherwise go back to 5. with the commit
            //    and line found above as the new target.
            let Some((next_id, next_path, next_line)) = next else {
                break;
            };
            let next_commit = self.repo.find_commit(next_id)?;
            let next_todos = self.todos_in_commit_file(&next_commit, &next_path)?;
            let mut next_todo = next_todos
                .into_iter()
                .find(|t| t.location.start_line_num == next_line)
                .ok_or_else(|| Error::Custom("todo not found in blamed commit".to_string()))?;
            next_todo.location.file_path = Some(next_path.clone());

            commit = next_commit;
            tracking_path = next_path;
            current = next_todo;
        }

        // `history` was built newest-first (target commit -> creation commit);
        // reverse so callers see chronological order (creation first).
        // history.reverse();
        Ok(history)
    }

    /// The candidate todos a parent may carry the previous incarnation of the todo in: the walked
    /// algorithm decides how wide the net is. All candidates get their `location.file_path` set to
    /// the parent-side file they were parsed from.
    fn parent_candidates(
        &self,
        commit: &Commit<'_>,
        parent: &Commit<'_>,
        tracking_path: &Path,
        algorithm: MatchAlgorithm,
    ) -> Result<Vec<Todo>> {
        match algorithm {
            MatchAlgorithm::Title => {
                let mut todos = self.todos_in_commit_file(parent, tracking_path)?;
                for todo in &mut todos {
                    todo.location.file_path = Some(tracking_path.to_path_buf());
                }
                Ok(todos)
            }
            MatchAlgorithm::Fuzzy => {
                // Bound the search by the commit<->parent diff (rename detection on). The tracked
                // path is always included: if the commit didn't touch the todo's file, the todo
                // lives on unchanged in the parent's version of it.
                let mut paths = self.changed_parent_paths(commit, parent)?;
                paths.push(tracking_path.to_path_buf());
                paths.sort();
                paths.dedup();
                let mut candidates = Vec::new();
                for path in paths {
                    // Diff paths include files the todo parser can't handle (e.g. JSON); they can't
                    // contain todos, so skip them.
                    if path.get_filetype_from_name().is_none() {
                        continue;
                    }
                    for mut todo in self.todos_in_commit_file(parent, &path)? {
                        todo.location.file_path = Some(path.clone());
                        candidates.push(todo);
                    }
                }
                Ok(candidates)
            }
        }
    }

    /// Parent-side paths of the files changed between `parent` and
    /// `commit`, with rename detection on (so a moved file's pre-rename
    /// path is included).
    fn changed_parent_paths(
        &self,
        commit: &Commit<'_>,
        parent: &Commit<'_>,
    ) -> Result<Vec<PathBuf>> {
        let mut diff_opts = git2::DiffOptions::new();
        let mut diff = self.repo.diff_tree_to_tree(
            Some(&parent.tree()?),
            Some(&commit.tree()?),
            Some(&mut diff_opts),
        )?;
        let mut find_opts = git2::DiffFindOptions::new();
        find_opts.renames(true);
        diff.find_similar(Some(&mut find_opts))?;

        let mut paths: Vec<PathBuf> = Vec::new();
        diff.foreach(
            &mut |delta, _| {
                if let Some(path) = delta.old_file().path() {
                    paths.push(path.to_path_buf());
                }
                true
            },
            None,
            None,
            None,
        )?;
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

impl VcsBackend for GitBackend {
    fn get_all_todos(&self) -> Result<Todos> {
        let head = self.repo.head()?.peel_to_commit()?.id();
        self.revparse_todos(head)
    }

    fn get_todos_for_version(&self, version: &str) -> Result<Todos> {
        let oid = self.repo.revparse_single(version)?.id();
        self.revparse_todos(oid)
    }

    fn trace_todo(
        &self,
        todo: &Todo,
        options: MatchOptions,
    ) -> Result<Vec<(CommitMetadata, Todo)>> {
        self.get_history_for_todo(todo, options)
    }

    fn commit_status(&self, todo: &Todo) -> Result<CommitStatus> {
        let Some(file_path) = todo.location.file_path.as_ref() else {
            return Ok(CommitStatus::WorktreeOnly);
        };
        let rel_path = self
            .to_repo_relative_path(file_path)
            .unwrap_or_else(|_| file_path.clone());

        if let Some(status) = self.status_cache.borrow().get(&rel_path) {
            return Ok(*status);
        }

        // Compare against HEAD. Worktree-only detection matches by title or
        // line (the same heuristic the trace walk uses for parent lookup),
        // so todos whose lines drifted with uncommitted edits still count
        // as committed.
        let head = match self.repo.head() {
            Ok(head) => head.peel_to_commit()?,
            // Unborn branch: nothing is committed yet.
            Err(_) => return Ok(CommitStatus::WorktreeOnly),
        };
        let head_todos = self.todos_in_commit_file(&head, &rel_path)?;
        let in_head = head_todos.iter().any(|t| {
            t.title == todo.title || t.location.start_line_num == todo.location.start_line_num
        });
        if !in_head {
            self.status_cache
                .borrow_mut()
                .insert(rel_path, CommitStatus::WorktreeOnly);
            return Ok(CommitStatus::WorktreeOnly);
        }

        let dirty = match self.repo.status_file(&rel_path) {
            Ok(status) => status != git2::Status::CURRENT,
            // Untracked (or unreadable) paths count as dirty.
            Err(_) => true,
        };
        let status = if dirty {
            CommitStatus::Dirty
        } else {
            CommitStatus::Committed
        };
        self.status_cache.borrow_mut().insert(rel_path, status);
        Ok(status)
    }

    /// Commit the staged index contents on top of HEAD by shelling out to
    /// the git CLI. libgit2 cannot create signatures (it has no gpg/ssh
    /// integration), so its commit API ignores the user's signing config
    /// (`commit.gpgsign`, `gpg.format`, `user.signingkey`); the CLI honors
    /// all of it. Hooks are deliberately skipped to keep todo commits
    /// mechanical.
    fn commit(&mut self, message: &str) -> Result<()> {
        // A commit moves HEAD, invalidating every cached status.
        self.status_cache.borrow_mut().clear();
        let workdir = self
            .repo
            .workdir()
            .ok_or_else(|| Error::Custom("repository has no workdir".to_string()))?;
        let output = std::process::Command::new("git")
            .args(["commit", "-m", message, "--no-verify"])
            .current_dir(workdir)
            .output()
            .map_err(|e| Error::Custom(format!("failed to run git commit: {}", e)))?;
        if !output.status.success() {
            return Err(Error::Custom(format!(
                "git commit failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }

        Ok(())
    }

    fn stage_todo_removal(&mut self, todo: &Todo) -> Result<()> {
        // Staging changes the index, invalidating every cached status.
        self.status_cache.borrow_mut().clear();
        let file_path = todo
            .location
            .file_path
            .as_ref()
            .ok_or_else(|| Error::Custom("todo has no file path".to_string()))?;
        let diff_path = self.to_repo_relative_path(file_path)?;

        // The index is committed as-is, so refuse if unrelated changes are
        // already staged: the completion commit would sweep them in.
        // (Passing None for the tree would diff against the *empty* tree.)
        let head_tree = self.repo.head()?.peel_to_commit()?.tree()?;
        let staged = self.repo.diff_tree_to_index(Some(&head_tree), None, None)?;
        if staged.deltas().count() > 0 {
            return Err(Error::Custom(
                "other changes are already staged; commit or unstage them \
                 before committing a todo completion"
                    .to_string(),
            ));
        }

        let diff_spec = diff_path
            .to_str()
            .ok_or_else(|| Error::Custom("todo file path is not valid UTF-8".to_string()))?;
        let mut diff_opts = DiffOptions::new();
        diff_opts.pathspec(diff_spec);
        let workdir_diff = self
            .repo
            .diff_index_to_workdir(None, Some(&mut diff_opts))?;

        let patch = self.build_todo_removal_patch(
            &workdir_diff,
            todo.location.start_line_num as u32,
            todo.location.end_line_num as u32,
        )?;
        let synthetic_diff = Diff::from_buffer(&patch)?;
        self.repo
            .apply(&synthetic_diff, ApplyLocation::Index, None)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::FileSystemProvider;
    use crate::todo::{Location, TodoInfo};
    use std::fs;
    use std::process::Command;
    use tempfile::TempDir;

    /// Helper to create a test git repository.
    fn create_test_repo() -> TempDir {
        let dir = TempDir::new().expect("failed to create temp dir");

        let repo = Repository::init(dir.path()).expect("failed to init repo");
        let mut config = repo.config().expect("failed to get config");
        config
            .set_str("user.email", "test@example.com")
            .expect("failed email");
        config
            .set_str("user.name", "Test User")
            .expect("failed name");
        config
            .set_bool("commit.gpgsign", false)
            .expect("failed gpgsign");

        dir
    }

    /// Helper to commit a file.
    fn commit_files(dir: &Path, files: &[(&str, &str)], message: &str) {
        for (filename, content) in files {
            let file_path = dir.join(filename);
            if let Some(parent) = file_path.parent() {
                fs::create_dir_all(parent).expect("failed to create parent directories");
            }
            fs::write(&file_path, content).expect("failed to write file");
        }

        let repo = Repository::open(dir).expect("failed to open repo");
        let mut index = repo.index().expect("failed to get index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("failed to add files to index");
        index.write().expect("failed to write index");

        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = repo.signature().unwrap();
        let parents: Vec<git2::Commit> = match repo.head() {
            Ok(head) => vec![head.peel_to_commit().unwrap()],
            Err(_) => vec![],
        };
        let parent_refs: Vec<&git2::Commit> = parents.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, &message, &tree, &parent_refs)
            .unwrap();
    }

    fn commit_file(dir: &Path, filename: &str, content: &str, message: &str) {
        commit_files(dir, &[(filename, content)], message);
    }

    fn tag_head(dir: &Path, name: &str) {
        Command::new("git")
            .args(["update-ref", &format!("refs/tags/{name}"), "HEAD"])
            .current_dir(dir)
            .output()
            .expect("failed to tag HEAD");
    }

    fn assert_path_ends_with(actual: &Option<PathBuf>, expected_suffix: &str) {
        let actual = actual.as_deref().expect("expected file path");
        assert!(
            actual.ends_with(expected_suffix),
            "expected path `{}` to end with `{expected_suffix}`",
            actual.display()
        );
    }

    /// Returns the SHA of the current HEAD commit.
    fn head_sha(dir: &Path) -> String {
        let repo = Repository::open(dir).expect("failed to open repo");
        let sha = repo
            .head()
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .id()
            .to_string();
        sha
    }

    /// Returns the content of a file as it exists in the HEAD commit tree.
    fn head_file_content(dir: &Path, filename: &str) -> String {
        let repo = Repository::open(dir).expect("failed to open repo");
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        let entry = head.tree().unwrap().get_path(Path::new(filename)).unwrap();
        let blob = entry.to_object(&repo).unwrap().peel_to_blob().unwrap();
        String::from_utf8_lossy(blob.content()).to_string()
    }

    /// Returns the lines added (+) and removed (-) by the HEAD commit vs its parent.
    fn head_commit_diff(dir: &Path) -> (Vec<String>, Vec<String>) {
        let repo = Repository::open(dir).expect("failed to open repo");
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        let parent = head.parent(0).unwrap();
        let diff = repo
            .diff_tree_to_tree(
                Some(&parent.tree().unwrap()),
                Some(&head.tree().unwrap()),
                None,
            )
            .unwrap();
        let mut added = Vec::new();
        let mut removed = Vec::new();
        diff.foreach(
            &mut |_, _| true,
            None,
            None,
            Some(&mut |_, _, line| {
                let s = String::from_utf8_lossy(line.content())
                    .trim_end()
                    .to_string();
                match line.origin() {
                    '+' => added.push(s),
                    '-' => removed.push(s),
                    _ => {}
                }
                true
            }),
        )
        .unwrap();
        (added, removed)
    }

    /// Returns the lines added (+) and removed (-) between the HEAD tree and
    /// the current workdir — i.e. what is still uncommitted.
    fn workdir_diff_vs_head(dir: &Path) -> (Vec<String>, Vec<String>) {
        let repo = Repository::open(dir).expect("failed to open repo");
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        let diff = repo
            .diff_tree_to_workdir(Some(&head.tree().unwrap()), None)
            .unwrap();
        let mut added = Vec::new();
        let mut removed = Vec::new();
        diff.foreach(
            &mut |_, _| true,
            None,
            None,
            Some(&mut |_, _, line| {
                let s = String::from_utf8_lossy(line.content())
                    .trim_end()
                    .to_string();
                match line.origin_value() {
                    git2::DiffLineType::Addition => added.push(s),
                    git2::DiffLineType::Deletion => removed.push(s),
                    _ => {}
                }
                true
            }),
        )
        .unwrap();
        (added, removed)
    }

    /// Stages every change in the workdir (simulating `git add .`).
    fn stage_all(dir: &Path) {
        let repo = Repository::open(dir).expect("failed to open repo");
        let mut index = repo.index().expect("failed to get index");
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .expect("failed to add files to index");
        index.write().expect("failed to write index");
    }

    /// Parses the first todo from a worktree file (its location carries
    /// worktree line numbers, as in the real `done` flow).
    fn parse_todo(file: &Path) -> Todo {
        let fsp = FileSystemProvider::new("TODO", Vec::new());
        let todos = fsp.parse_file(file).expect("failed to parse file");
        todos.into_iter().next().expect("should have a todo")
    }

    /// Find a todo by a fragment of its title (fixture titles carry their
    /// legacy `#N` prefixes, which keep them distinctive across commits).
    fn get_by_title<'a>(todos: &'a Todos, fragment: &str) -> Option<&'a Todo> {
        todos.iter().find(|t| t.title.contains(fragment))
    }

    #[test]
    fn test_git_backend_not_a_repo() {
        let dir = TempDir::new().expect("failed to create temp dir");
        let result = GitBackend::new(dir.path(), "TODO", None);
        assert!(matches!(result, Err(Error::NotARepository)));
    }

    // ====== stage_todo_removal tests ======

    #[test]
    fn test_remove_todo_single_line_stages_only_the_todo() {
        let dir = create_test_repo();
        commit_file(
            dir.path(),
            "main.rs",
            "fn main() {}\n// TODO Fix bug\nfn last() {}\n",
            "Initial",
        );

        // Worktree: the todo still present, plus unrelated WIP appended.
        fs::write(
            dir.path().join("main.rs"),
            "fn main() {}\n// TODO Fix bug\nfn last() {}\nfn wip() {}\n",
        )
        .unwrap();

        let todo = parse_todo(&dir.path().join("main.rs"));
        todo.remove().expect("failed to remove todo from worktree");

        let mut backend =
            GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        backend
            .stage_todo_removal(&todo)
            .expect("stage_todo_removal failed");
        backend
            .commit("Complete todo: Fix bug")
            .expect("commit failed");

        let (added, removed) = head_commit_diff(dir.path());
        assert_eq!(
            removed,
            vec!["// TODO Fix bug"],
            "only the TODO line should be removed"
        );
        assert!(added.is_empty(), "nothing should be added");

        // The unrelated WIP stays out of the commit and unstaged.
        assert!(
            !head_file_content(dir.path(), "main.rs").contains("fn wip"),
            "WIP should not be committed"
        );
        let (wip_added, wip_removed) = workdir_diff_vs_head(dir.path());
        assert_eq!(
            wip_added,
            vec!["fn wip() {}"],
            "WIP should remain uncommitted"
        );
        assert!(wip_removed.is_empty());
    }

    #[test]
    fn test_remove_todo_multiline_stages_entire_comment_block() {
        let dir = create_test_repo();
        commit_file(
            dir.path(),
            "main.rs",
            "fn main() {}\n// TODO Fix bug\n// Detail line 1\n// Detail line 2\nfn last() {}\n",
            "Initial",
        );

        fs::write(
            dir.path().join("main.rs"),
            "fn main() {}\n// TODO Fix bug\n// Detail line 1\n// Detail line 2\nfn last() {}\nfn wip() {}\n",
        )
        .unwrap();

        let todo = parse_todo(&dir.path().join("main.rs"));
        todo.remove().expect("failed to remove todo from worktree");

        let mut backend =
            GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        backend
            .stage_todo_removal(&todo)
            .expect("stage_todo_removal failed");
        backend
            .commit("Complete todo: Fix bug")
            .expect("commit failed");

        let (added, removed) = head_commit_diff(dir.path());
        assert_eq!(
            removed,
            vec!["// TODO Fix bug", "// Detail line 1", "// Detail line 2"],
            "all three comment lines should be staged for removal"
        );
        assert!(added.is_empty());
        assert!(
            !head_file_content(dir.path(), "main.rs").contains("fn wip"),
            "WIP should not be committed"
        );
    }

    #[test]
    fn test_remove_todo_with_preceding_unstaged_additions() {
        let dir = create_test_repo();
        commit_file(
            dir.path(),
            "main.rs",
            "fn a() {}\nfn b() {}\n// TODO Fix bug\nfn c() {}\n",
            "Initial",
        );

        // Worktree: WIP inserted above the todo (shifting its worktree line
        // number relative to the index) and WIP appended below.
        fs::write(
            dir.path().join("main.rs"),
            "fn a() {}\nfn wip() {}\nfn b() {}\n// TODO Fix bug\nfn c() {}\nfn wip2() {}\n",
        )
        .unwrap();

        let todo = parse_todo(&dir.path().join("main.rs"));
        assert_eq!(todo.location.start_line_num, 4);
        todo.remove().expect("failed to remove todo from worktree");

        let mut backend =
            GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        backend
            .stage_todo_removal(&todo)
            .expect("stage_todo_removal failed");
        backend
            .commit("Complete todo: Fix bug")
            .expect("commit failed");

        let (added, removed) = head_commit_diff(dir.path());
        assert_eq!(removed, vec!["// TODO Fix bug"]);
        assert!(added.is_empty());

        // Both WIP insertions stay uncommitted.
        let (wip_added, _) = workdir_diff_vs_head(dir.path());
        assert_eq!(
            wip_added,
            vec!["fn wip() {}", "fn wip2() {}"],
            "WIP around the todo should remain uncommitted"
        );
    }

    #[test]
    fn test_remove_todo_errors_when_todo_still_in_worktree() {
        let dir = create_test_repo();
        commit_file(
            dir.path(),
            "main.rs",
            "fn main() {}\n// TODO Fix bug\n",
            "Initial",
        );

        // Worktree unchanged: no removal in the index→worktree diff to stage.
        let todo = parse_todo(&dir.path().join("main.rs"));
        let mut backend =
            GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        assert!(
            backend.stage_todo_removal(&todo).is_err(),
            "should return Err when the todo's lines were not removed from the worktree"
        );
    }

    #[test]
    fn test_remove_todo_refuses_with_other_staged_changes() {
        let dir = create_test_repo();
        commit_file(
            dir.path(),
            "main.rs",
            "fn main() {}\n// TODO Fix bug\n",
            "Initial",
        );

        // Worktree: todo removed by hand, then everything staged (including
        // an unrelated new file).
        fs::write(dir.path().join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(dir.path().join("other.rs"), "fn other() {}\n").unwrap();
        stage_all(dir.path());

        // No todo in the worktree anymore; simulate the removal record the
        // done flow would use by pointing at the file's former todo location.
        let todo = Todo::new(
            TodoInfo::default(),
            Location::new(Some(dir.path().join("main.rs")), 2, 2),
        );

        let head_before = head_sha(dir.path());
        let mut backend =
            GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        assert!(
            backend.stage_todo_removal(&todo).is_err(),
            "should return Err when unrelated changes are already staged"
        );
        assert_eq!(
            head_sha(dir.path()),
            head_before,
            "HEAD should be untouched when staging is refused"
        );
    }

    #[test]
    fn test_git_backend_detects_todo_creation() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Fix this bug\nfn main() {}",
            "Add TODO #1",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 1);
        let todo = get_by_title(&todos, "Fix this bug").expect("todo should exist");
        assert_eq!(todo.title, "Fix this bug");
        assert!(todo.creation_date.is_some());
        assert!(todo.completion_date.is_none()); // Not removed
    }

    #[test]
    fn test_git_backend_detects_todo_removal() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Fix this\nfn main() {}",
            "Add TODO",
        );

        commit_file(dir.path(), "main.rs", "fn main() {}", "Remove TODO");

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        // The todo should still exist but with a completion_date set
        assert_eq!(todos.len(), 1);
        let todo = get_by_title(&todos, "Fix this").expect("todo should exist");
        assert!(todo.creation_date.is_some());
        assert!(todo.completion_date.is_some()); // Marked as removed
    }

    #[test]
    fn test_git_backend_multiple_todos() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO First\n// TODO Second\nfn main() {}",
            "Add multiple TODOs",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 2);
        let titles: Vec<_> = todos.iter().map(|t| t.title.as_str()).collect();
        assert!(titles.contains(&"First"));
        assert!(titles.contains(&"Second"));
    }

    #[test]
    fn test_git_backend_extracts_todo_content() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO (A) Fix bug +urgent\nfn main() {}",
            "Add TODO",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 1);
        let todo = get_by_title(&todos, "Fix bug").expect("todo should exist");
        assert_eq!(todo.title, "Fix bug");
        assert_eq!(todo.priority, Some('A'));
        assert!(todo.tags.contains(&"urgent".to_string()));
    }

    #[test]
    fn test_git_backend_starts_from_history_ref() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Before adoption\nfn main() {}",
            "Add TODO before adoption",
        );

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Start here\nfn main() {}",
            "Start using todoozy",
        );
        tag_head(dir.path(), "tdz_cutoff");

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Start here\n// TODO After adoption\nfn main() {}",
            "Add TODO after adoption",
        );

        let backend = GitBackend::new(dir.path(), "TODO", Some("tdz_cutoff".to_string()))
            .expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert!(
            get_by_title(&todos, "Before adoption").is_none(),
            "TODO before cutoff should be ignored"
        );
        assert!(
            get_by_title(&todos, "Start here").is_some(),
            "cutoff commit should be included"
        );
        assert!(
            get_by_title(&todos, "After adoption").is_some(),
            "TODO after cutoff should be included"
        );
    }

    #[test]
    fn test_git_backend_missing_history_ref_includes_full_history() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Before missing ref\nfn main() {}",
            "Add first TODO",
        );

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Before missing ref\n// TODO After missing ref\nfn main() {}",
            "Add second TODO",
        );

        let backend = GitBackend::new(dir.path(), "TODO", Some("does-not-exist".to_string()))
            .expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 2);
        assert!(
            get_by_title(&todos, "Before missing ref").is_some(),
            "missing history ref should not hide old TODOs"
        );
        assert!(
            get_by_title(&todos, "After missing ref").is_some(),
            "missing history ref should still include new TODOs"
        );
    }

    #[test]
    // Refs are path + title, so a file move changes the ref: revparse sees
    // a completion (a.rs) and a creation (b.rs). trace_todo is what
    // connects the two via blame.
    fn test_git_backend_move_looks_like_completion_and_creation() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "a.rs",
            "fn old_place() {}\n// TODO Track moved todo\n",
            "Add TODO in original file",
        );

        commit_files(
            dir.path(),
            &[
                ("a.rs", "fn old_place() {}\n"),
                ("b.rs", "fn new_place() {}\n\n// TODO Track moved todo\n"),
            ],
            "Move TODO to new file",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 2);
        let (open, completed): (Vec<_>, Vec<_>) =
            todos.iter().partition(|t| t.completion_date.is_none());

        assert_eq!(open.len(), 1);
        assert_eq!(open[0].title, "Track moved todo");
        assert!(Path::new(open[0].location.file_path.as_deref().unwrap()).ends_with("b.rs"));
        assert_eq!(open[0].location.start_line_num, 3);

        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].title, "Track moved todo");
        assert!(Path::new(completed[0].location.file_path.as_deref().unwrap()).ends_with("a.rs"));
    }

    #[test]
    fn test_git_backend_loads_removed_todo_from_last_seen_location() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Removed task\nfn main() {}",
            "Add TODO",
        );

        commit_file(dir.path(), "main.rs", "fn main() {}", "Remove TODO");

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        let todo =
            get_by_title(&todos, "Removed task").expect("removed todo should still be returned");
        // Removed TODOs now load successfully from their last seen location
        assert_eq!(todo.title, "Removed task");
        assert!(todo.creation_date.is_some());
        assert!(todo.completion_date.is_some());
        assert_path_ends_with(&todo.location.file_path, "main.rs");
    }

    // ====== revparse_todos tests ======

    #[test]
    fn test_revparse_detects_todo_in_initial_commit() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO First todo ever\nfn main() {}",
            "Initial commit with TODO",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 1, "should detect TODO in initial commit");
        let todo = get_by_title(&todos, "First todo ever").expect("todo should exist");
        assert_eq!(todo.title, "First todo ever");
    }

    #[test]
    fn test_revparse_detects_todo_added_in_subsequent_commit() {
        let dir = create_test_repo();

        commit_file(dir.path(), "main.rs", "fn main() {}", "Initial commit");

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Added later\nfn main() {}",
            "Add TODO",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 1);
        let todo = get_by_title(&todos, "Added later").expect("todo should exist");
        assert_eq!(todo.title, "Added later");
        assert!(todo.creation_date.is_some());
    }

    #[test]
    fn test_revparse_detects_todo_removal() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Will be removed\nfn main() {}",
            "Add TODO",
        );

        commit_file(dir.path(), "main.rs", "fn main() {}", "Remove TODO");

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 1);
        let todo = get_by_title(&todos, "Will be removed").expect("todo should exist");
        assert!(
            todo.completion_date.is_some(),
            "removed TODO should have completion_date"
        );
    }

    #[test]
    // Refs are path + title, so a title edit changes the ref: revparse sees
    // a completion and a creation. trace_todo connects the two via blame.
    fn test_revparse_title_edit_looks_like_completion_and_creation() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Original title\nfn main() {}",
            "Add TODO",
        );

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO (A) Modified title +urgent\nfn main() {}",
            "Modify TODO",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 2);
        let (open, completed): (Vec<_>, Vec<_>) =
            todos.iter().partition(|t| t.completion_date.is_none());

        assert_eq!(open.len(), 1);
        assert_eq!(open[0].title, "Modified title");
        assert_eq!(open[0].priority, Some('A'));
        assert_eq!(open[0].tags, vec!["urgent".to_string()]);

        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].title, "Original title");
    }

    #[test]
    fn test_revparse_sets_file_path_on_todo() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "src/lib.rs",
            "// TODO Has location\nfn foo() {}",
            "Add TODO",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        let todo = get_by_title(&todos, "Has location").expect("todo should exist");
        assert!(
            todo.location.file_path.is_some(),
            "TODO should have file_path set"
        );
        assert!(
            todo.location
                .file_path
                .as_deref()
                .unwrap()
                .ends_with("src/lib.rs"),
            "file_path should end with src/lib.rs"
        );
    }

    #[test]
    fn test_revparse_multiple_todos_in_single_commit() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO First\n// TODO Second\n// TODO Third\nfn main() {}",
            "Add multiple TODOs",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 3);
        assert!(get_by_title(&todos, "First").is_some());
        assert!(get_by_title(&todos, "Second").is_some());
        assert!(get_by_title(&todos, "Third").is_some());
    }

    #[test]
    fn test_revparse_todo_in_deleted_file() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "temp.rs",
            "// TODO In temp file\nfn temp() {}",
            "Add temp file with TODO",
        );

        // Delete the file
        std::fs::remove_file(dir.path().join("temp.rs")).expect("failed to remove file");
        Command::new("git")
            .args(["add", "temp.rs"])
            .current_dir(dir.path())
            .output()
            .expect("failed to stage deletion");
        Command::new("git")
            .args(["commit", "-m", "Delete temp file"])
            .current_dir(dir.path())
            .output()
            .expect("failed to commit deletion");

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 1);
        let todo = get_by_title(&todos, "In temp file").expect("todo should exist");
        assert!(
            todo.completion_date.is_some(),
            "TODO in deleted file should be marked complete"
        );
    }

    #[test]
    // Refs are path + title, so a move between files changes the ref:
    // revparse sees a completion (old.rs) and a creation (new.rs).
    fn test_revparse_move_between_files_looks_like_completion_and_creation() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "old.rs",
            "// TODO Moving todo\nfn old() {}",
            "Add TODO in old.rs",
        );

        commit_files(
            dir.path(),
            &[
                ("old.rs", "fn old() {}"),
                ("new.rs", "// TODO Moving todo\nfn new() {}"),
            ],
            "Move TODO to new.rs",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert_eq!(todos.len(), 2);
        let (open, completed): (Vec<_>, Vec<_>) =
            todos.iter().partition(|t| t.completion_date.is_none());

        assert_eq!(open.len(), 1);
        assert!(open[0].completion_date.is_none());
        assert!(Path::new(open[0].location.file_path.as_deref().unwrap()).ends_with("new.rs"));

        assert_eq!(completed.len(), 1);
        assert!(Path::new(completed[0].location.file_path.as_deref().unwrap()).ends_with("old.rs"));
    }

    #[test]
    fn test_revparse_respects_cutoff() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Before cutoff\nfn main() {}",
            "Pre-cutoff commit",
        );

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO At cutoff\nfn main() {}",
            "Cutoff commit",
        );
        tag_head(dir.path(), "cutoff");

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO At cutoff\n// TODO After cutoff\nfn main() {}",
            "Post-cutoff commit",
        );

        let backend = GitBackend::new(dir.path(), "TODO", Some("cutoff".to_string()))
            .expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");

        assert!(
            get_by_title(&todos, "Before cutoff").is_none(),
            "TODO from before cutoff should be excluded"
        );
        assert!(
            get_by_title(&todos, "At cutoff").is_some(),
            "TODO from cutoff commit should be included"
        );
        assert!(
            get_by_title(&todos, "After cutoff").is_some(),
            "TODO after cutoff should be included"
        );
    }

    // ====== get_history_for_todo / trace_todo tests ======

    #[test]
    fn test_string_similarity() {
        assert_eq!(string_similarity("abc", "abc"), 1.0);
        assert_eq!(string_similarity("ABC", "abc"), 1.0);
        assert!(string_similarity("abcd", "wxyz") < 0.01);
        assert_eq!(string_similarity("", ""), 1.0);
        assert_eq!(string_similarity("", "abc"), 0.0);
        assert_eq!(string_similarity("x", "x"), 1.0);
        assert_eq!(string_similarity("x", "y"), 0.0);
        // Word swaps and typos score high; word order matters.
        assert!(string_similarity("login flow", "login bug") > 0.5);
        assert!(string_similarity("logn", "login") > 0.5);
        assert!(string_similarity("login flow", "flow login") < 1.0);
    }

    #[test]
    fn test_match_score_weights() {
        let make = |title: &str, path: Option<&str>| {
            Todo::new(
                crate::todo::TodoInfoBuilder::default()
                    .title(title.to_string())
                    .build()
                    .unwrap(),
                Location::new(path.map(|p| p.to_string()), 1, 1),
            )
        };
        // Identical title + path is a perfect match.
        assert_eq!(
            match_score(
                &make("Fix bug", Some("src/a.rs")),
                &make("Fix bug", Some("src/a.rs"))
            ),
            1.0
        );
        // Title dominates path: an identical title in another file outscores
        // a different title in the same file.
        let same_title_other_path = match_score(
            &make("Fix bug", Some("src/a.rs")),
            &make("Fix bug", Some("src/b.rs")),
        );
        let same_path_other_title = match_score(
            &make("Fix bug", Some("src/a.rs")),
            &make("Rework auth", Some("src/a.rs")),
        );
        assert!(same_title_other_path > same_path_other_title);
        // Unrelated candidates sink below the threshold.
        assert!(
            match_score(
                &make("Fix bug", Some("src/a.rs")),
                &make("Rework auth", Some("src/other.rs"))
            ) < FUZZY_MIN_SCORE
        );
    }

    #[test]
    fn test_trace_fuzzy_follows_title_line_and_path_change() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "src/auth.rs",
            "// TODO Fix login bug\nfn main() {}\n",
            "Add TODO",
        );
        let sha_a = head_sha(dir.path());

        // One commit renames the file, retitles the todo, and shifts its
        // line: exact (title) matching dead-ends here.
        std::fs::remove_file(dir.path().join("src/auth.rs")).unwrap();
        commit_file(
            dir.path(),
            "src/auth/flow.rs",
            "fn helper() {}\n// TODO (B) Fix login flow\nfn main() {}\n",
            "Rename and rework",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Fix login flow")
            .expect("todo should exist")
            .clone();

        // Plain title matching misidentifies the edit commit as creation.
        let title_history = backend
            .trace_todo(&todo, MatchOptions::default())
            .expect("trace failed");
        assert_eq!(title_history.len(), 1, "title matching should dead-end");

        // Fuzzy follows through the rename.
        let history = backend
            .trace_todo(
                &todo,
                MatchOptions {
                    algorithm: MatchAlgorithm::Fuzzy,
                    verbose: false,
                },
            )
            .expect("fuzzy trace failed");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].0.sha, head_sha(dir.path()));
        assert_eq!(history[0].1.title, "Fix login flow");
        assert_eq!(
            history[1].0.sha, sha_a,
            "oldest entry should be the creation commit"
        );
        assert_eq!(history[1].1.title, "Fix login bug");
        assert_eq!(history[1].1.location.start_line_num, 1);
        assert!(history[1]
            .1
            .location
            .file_path
            .as_deref()
            .unwrap()
            .ends_with("src/auth.rs"));
    }

    #[test]
    fn test_trace_fuzzy_follows_title_and_line_change() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "src/tool.rs",
            "// TODO Sharpen blade\nfn main() {}\n",
            "Add TODO",
        );
        let sha_a = head_sha(dir.path());

        // Same file, but the todo is retitled and shifts down a line in
        // one commit: exact (title) matching dead-ends here.
        commit_file(
            dir.path(),
            "src/tool.rs",
            "fn helper() {}\n// TODO Hone the blade\nfn main() {}\n",
            "Rework TODO",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Hone the blade")
            .expect("todo should exist")
            .clone();

        let title_history = backend
            .trace_todo(&todo, MatchOptions::default())
            .expect("trace failed");
        assert_eq!(title_history.len(), 1, "title matching should dead-end");

        let history = backend
            .trace_todo(
                &todo,
                MatchOptions {
                    algorithm: MatchAlgorithm::Fuzzy,
                    verbose: false,
                },
            )
            .expect("fuzzy trace failed");
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].0.sha, sha_a);
        assert_eq!(history[1].1.title, "Sharpen blade");
        assert_eq!(history[1].1.location.start_line_num, 1);
    }

    #[test]
    fn test_trace_fuzzy_ambiguous_candidates_error() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "a.rs",
            "// TODO Fix bug\nfn main() {}\n// TODO Fix bug\nfn other() {}\n",
            "Add identical todos",
        );

        // Shift both todos down and retitle them identically: two equally
        // scored candidates in the parent.
        commit_file(
            dir.path(),
            "a.rs",
            "fn pad() {}\n// TODO Fix bugs\nfn main() {}\n// TODO Fix bugs\nfn other() {}\n",
            "Retitle both",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Fix bugs")
            .expect("todo should exist")
            .clone();

        let result = backend.trace_todo(
            &todo,
            MatchOptions {
                algorithm: MatchAlgorithm::Fuzzy,
                verbose: false,
            },
        );
        let err = format!("{}", result.expect_err("expected ambiguity error"));
        assert!(err.contains("ambiguous"), "unexpected error: {err}");
    }

    #[test]
    fn test_trace_title_prefers_exact_title_over_line_collision() {
        let dir = create_test_repo();

        // Parent: an unrelated todo sits on line 1; the todo we trace sits
        // further down.
        commit_file(
            dir.path(),
            "a.rs",
            "// TODO W\nfn a() {}\n// TODO Fix bug\nfn b() {}\n",
            "Add todos",
        );

        // The commit removes the unrelated todo and moves the traced todo
        // onto its old line. The added `(A)` priority marker changes the
        // line content, so blame attributes the line to this commit rather
        // than following the move back - the walk must rely on matching to
        // find the todo's previous incarnation in the parent.
        commit_file(
            dir.path(),
            "a.rs",
            "// TODO (A) Fix bug\nfn b() {}\n",
            "Remove W, promote Fix bug",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Fix bug")
            .expect("todo should exist")
            .clone();

        let history = backend
            .trace_todo(&todo, MatchOptions::default())
            .expect("trace failed");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].0.sha, head_sha(dir.path()));
        assert_eq!(history[0].1.title, "Fix bug");
        // The line-number collision with the removed todo (W sat on line 1,
        // earlier in the file than the true predecessor) must not hijack the
        // trace onto W's lineage: the title-exact match wins.
        assert_eq!(
            history[1].1.title, "Fix bug",
            "line collision hijacked the trace onto the removed todo"
        );
        assert_eq!(history[1].1.location.start_line_num, 3);
    }

    #[test]
    fn test_trace_todo_single_commit() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Fix bug\nfn main() {}",
            "Add TODO",
        );
        let sha = head_sha(dir.path());

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Fix bug")
            .expect("todo should exist")
            .clone();

        let history = backend
            .trace_todo(&todo, MatchOptions::default())
            .expect("trace_todo failed");

        assert_eq!(history.len(), 1, "should have exactly one history entry");
        assert_eq!(history[0].0.sha, sha);
        assert_eq!(history[0].1.title, "Fix bug");
    }

    #[test]
    fn test_trace_todo_tracks_edits() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Original title\nfn main() {}",
            "Add TODO",
        );
        let sha_a = head_sha(dir.path());

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO (A) Modified title +urgent\nfn main() {}",
            "Modify TODO",
        );
        let sha_b = head_sha(dir.path());

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Modified title")
            .expect("todo should exist")
            .clone();

        let history = backend
            .trace_todo(&todo, MatchOptions::default())
            .expect("trace_todo failed");

        assert_eq!(
            history.len(),
            2,
            "should track both the creation and the edit"
        );
        assert_eq!(
            history[1].0.sha, sha_a,
            "oldest entry should be the creation commit"
        );
        assert_eq!(history[1].1.title, "Original title");
        assert_eq!(
            history[0].0.sha, sha_b,
            "newest entry should be the edit commit"
        );
        assert_eq!(history[0].1.title, "Modified title");
    }

    #[test]
    fn test_trace_todo_tracks_moves_via_title() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Stable title\nfn main() {}",
            "Add TODO",
        );
        let sha_a = head_sha(dir.path());

        // Insert a line above the TODO and add a priority/tag to it. The
        // edited TODO line keeps its title but moves to line 2, so blame
        // attributes line 2 to this commit while the parent's matching
        // todo is found by title rather than start line.
        commit_file(
            dir.path(),
            "main.rs",
            "fn helper() {}\n// TODO (A) Stable title +urgent\nfn main() {}",
            "Annotate and shift TODO",
        );
        let sha_b = head_sha(dir.path());

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Stable title")
            .expect("todo should exist")
            .clone();
        assert_eq!(todo.location.start_line_num, 2);

        let history = backend
            .trace_todo(&todo, MatchOptions::default())
            .expect("trace_todo failed");

        assert_eq!(
            history.len(),
            2,
            "should track creation and the title-matched move"
        );
        assert_eq!(history[1].0.sha, sha_a);
        assert_eq!(history[1].1.location.start_line_num, 1);
        assert_eq!(history[1].1.title, "Stable title");
        assert_eq!(history[0].0.sha, sha_b);
        assert_eq!(history[0].1.location.start_line_num, 2);
        assert_eq!(history[0].1.title, "Stable title");
    }

    #[test]
    fn test_trace_todo_skips_unrelated_intermediate_commits() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Fix bug\nfn main() {}\n",
            "Add TODO",
        );
        let sha_a = head_sha(dir.path());

        // Unrelated change: insert a line above the TODO, shifting it from
        // line 1 to line 2 without altering its content. This commit must
        // not appear in the trace.
        commit_file(
            dir.path(),
            "main.rs",
            "fn helper() {}\n// TODO Fix bug\nfn main() {}\n",
            "Add helper function",
        );

        // Edit the TODO itself.
        commit_file(
            dir.path(),
            "main.rs",
            "fn helper() {}\n// TODO (A) Fixed bug +urgent\nfn main() {}\n",
            "Modify TODO",
        );
        let sha_c = head_sha(dir.path());

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Fixed bug")
            .expect("todo should exist")
            .clone();
        assert_eq!(todo.location.start_line_num, 2);

        let history = backend
            .trace_todo(&todo, MatchOptions::default())
            .expect("trace_todo failed");

        assert_eq!(
            history.len(),
            2,
            "the unrelated intermediate commit should not appear in the trace, got: {history:#?}"
        );
        assert_eq!(history[1].0.sha, sha_a);
        assert_eq!(history[1].1.location.start_line_num, 1);
        assert_eq!(history[1].1.title, "Fix bug");
        assert_eq!(history[0].0.sha, sha_c);
        assert_eq!(history[0].1.location.start_line_num, 2);
        assert_eq!(history[0].1.title, "Fixed bug");
    }

    #[test]
    fn test_trace_todo_stops_at_root_commit() {
        let dir = create_test_repo();

        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Fix bug\nfn main() {}",
            "Add TODO",
        );
        let sha_a = head_sha(dir.path());

        // A later, unrelated commit that doesn't touch main.rs.
        commit_file(dir.path(), "other.rs", "fn other() {}", "Add other file");

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");
        let todos = backend.get_all_todos().expect("failed to scan");
        let todo = get_by_title(&todos, "Fix bug")
            .expect("todo should exist")
            .clone();

        let history = backend
            .trace_todo(&todo, MatchOptions::default())
            .expect("trace_todo failed");

        assert_eq!(
            history.len(),
            1,
            "history should stop at the root commit that created the todo"
        );
        assert_eq!(history[0].0.sha, sha_a);
    }

    #[test]
    fn test_trace_todo_requires_file_path() {
        let dir = create_test_repo();
        commit_file(
            dir.path(),
            "main.rs",
            "// TODO Fix bug\nfn main() {}",
            "Add TODO",
        );

        let backend = GitBackend::new(dir.path(), "TODO", None).expect("failed to create backend");

        let todo = Todo {
            title: "Fix bug".to_string(),
            location: crate::todo::Location {
                file_path: None,
                start_line_num: 1,
                end_line_num: 1,
            },
            ..Default::default()
        };

        let result = backend.trace_todo(&todo, MatchOptions::default());
        assert!(
            matches!(result, Err(Error::Custom(_))),
            "expected Error::Custom when todo has no file path, got {:?}",
            result
        );
    }
}
