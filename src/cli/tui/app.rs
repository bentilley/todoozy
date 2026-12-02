use std::cell::RefCell;
use std::io;
use std::io::stdout;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::pipeline;

use ratatui::{
    backend::Backend,
    buffer::Buffer,
    crossterm::{
        event::{self, Event, KeyCode, KeyEvent, KeyEventKind},
        terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
        ExecutableCommand,
    },
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    symbols,
    text::{Line, Span, Text},
    widgets::{
        Block, Borders, HighlightSpacing, List, ListItem, ListState, Paragraph, StatefulWidget,
        Widget, Wrap,
    },
    Frame, Terminal,
};

use super::input::{Input, InputFor};
use todoozy::todo::filter;
use todoozy::todo::sort;
use todoozy::Todo;

// TODO (D) Come up with a way to refactor the TodoList struct into a Widget +refactor
//
// This feels like something that has to happen so that it doesn't have to live in the same file as
// the App. They're quite interlinked atm.
#[derive(Debug, Default)]
struct TodoList {
    items: Vec<TodoItem>,
    state: ListState,
    horizontal_scroll: u16,
}

impl TodoList {
    fn new(
        todo_view: Vec<Rc<RefCell<Todo>>>,
        filter: &Box<dyn filter::Filter>,
        sorter: &Box<dyn sort::Sorter>,
    ) -> Self {
        let mut state = ListState::default();

        let mut items: Vec<TodoItem> = todo_view
            .into_iter()
            .filter(|t| filter.filter(&t.borrow()))
            .map(|todo| {
                let status = if todo.borrow().completion_date.is_some() {
                    Status::Completed
                } else {
                    Status::Todo
                };
                TodoItem::new(status, todo)
            })
            .collect();

        items.sort_unstable_by(|a, b| sorter.compare(&a.todo.borrow(), &b.todo.borrow()));

        if !items.is_empty() {
            state.select(Some(0));
        }

        Self {
            items,
            state,
            horizontal_scroll: 0,
        }
    }

    fn selected(&self) -> Option<&TodoItem> {
        match self.state.selected() {
            Some(i) => {
                let idx = std::cmp::min(i, self.items.len() - 1);
                Some(&self.items[idx])
            }
            None => None,
        }
    }
}

#[derive(Debug, Clone)]
struct TodoItem {
    todo: Rc<RefCell<Todo>>,
    status: Status,
    /// Whether the todo is in git history yet; None while unknown (not
    /// traced yet, or no VCS backend). False = worktree-only.
    committed: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Status {
    Todo,
    Completed,
}

impl TodoItem {
    fn new(status: Status, todo: Rc<RefCell<Todo>>) -> Self {
        Self {
            status,
            todo,
            committed: None,
        }
    }
}

use crate::cli::config::Config;

/// This struct holds the current state of the app. In particular, it has the `todo_list` field
/// which is a wrapper around `ListState`. Keeping track of the state lets us render the
/// associated widget with its state and have access to features such as natural scrolling.
///
/// Check the event handling at the bottom to see how to change the state on incoming events. Check
/// the drawing logic for items on how to specify the highlighting style for selected items.
pub struct App {
    should_exit: bool,

    /// The complete list of todos that this app manages.
    todo_view: Vec<Rc<RefCell<Todo>>>,

    /// The list of todos that are currently displayed after filters / sorts have been applied.
    todo_list: TodoList,
    selected: Option<usize>,

    filter: Box<dyn filter::Filter>,

    sorter: Box<dyn sort::Sorter>,

    input: Option<Input>,
    input_for: Option<InputFor>,
    message: Option<String>,

    /// Background loading pipeline (see `pipeline.rs`).
    pipeline_rx: std::sync::mpsc::Receiver<pipeline::PipelineMsg>,
    /// Bumped on refresh; stale pipeline workers check it and wind down.
    generation: Arc<AtomicU64>,
    scanning: bool,
    todo_token: String,
    exclude: Vec<String>,
    include_vcs: bool,
}

impl App {
    pub fn new(config: Config, include_vcs: bool) -> Result<Self, Box<dyn std::error::Error>> {
        // Kick off the background loading pipeline; the TUI is interactive
        // immediately and todos stream in as they're found (see
        // `pipeline.rs`). Dates for fs todos hydrate via background tracing.
        let generation = Arc::new(AtomicU64::new(0));
        let pipeline_rx = pipeline::start(
            config.get_todo_token(),
            config.exclude.clone(),
            include_vcs,
            Arc::clone(&generation),
        );

        let todo_view: Vec<Rc<RefCell<Todo>>> = Vec::new();

        let filter = config
            .filter
            .clone()
            .unwrap_or(Box::new(filter::All::default()));
        let sorter = config
            .sorter
            .clone()
            .unwrap_or(Box::new(sort::SortPipeline::app_default()));

        let mut app = Self {
            should_exit: false,
            todo_view,
            todo_list: TodoList::default(),
            selected: None,
            filter,
            sorter,
            input: None,
            input_for: None,
            message: Some("Scanning todos…".to_string()),
            pipeline_rx,
            generation,
            scanning: true,
            todo_token: config.get_todo_token(),
            exclude: config.exclude.clone(),
            include_vcs,
        };

        app.todo_list = TodoList::new(app.todo_view.clone(), &app.filter, &app.sorter);

        Ok(app)
    }

    pub fn run(&mut self, mut terminal: Terminal<impl Backend>) -> io::Result<()> {
        while !self.should_exit {
            self.drain_pipeline();
            terminal.draw(|f| {
                f.render_widget(&mut *self, f.area());
                self.set_cursor_position(f);
            })?;
            if event::poll(std::time::Duration::from_millis(100))? {
                if let Event::Key(key) = event::read()? {
                    self.handle_key(key, &mut terminal);
                };
            }
        }
        Ok(())
    }

    /// Apply pending pipeline messages. Only membership changes rebuild
    /// the list (preserving the selected todo): date hydration mutates the
    /// todo in place, avoiding visible reshuffling while the sort includes
    /// dates.
    fn drain_pipeline(&mut self) {
        let msgs: Vec<pipeline::PipelineMsg> = self.pipeline_rx.try_iter().collect();
        if msgs.is_empty() {
            return;
        }
        let mut membership_changed = false;
        for msg in msgs {
            if matches!(
                msg,
                pipeline::PipelineMsg::FsTodo(_) | pipeline::PipelineMsg::VcsTodos(_)
            ) {
                membership_changed = true;
            }
            self.apply_pipeline_msg(msg);
        }
        if membership_changed {
            let selected_key = self.selected_key();
            self.todo_list = TodoList::new(self.todo_view.clone(), &self.filter, &self.sorter);
            self.restore_selection(selected_key);
        }
    }

    fn apply_pipeline_msg(&mut self, msg: pipeline::PipelineMsg) {
        use pipeline::PipelineMsg::*;
        match msg {
            FsTodo(todo) => self.todo_view.push(Rc::new(RefCell::new(todo))),
            FsScanDone => {
                self.scanning = false;
                self.message = None;
            }
            VcsTodos(todos) => {
                // Merge history todos (committed + completed), skipping any
                // already found by the fs scan (the worktree version wins).
                // Keys are normalized: fs paths are `./`-prefixed while VCS
                // paths are repo-relative.
                let existing: std::collections::HashSet<pipeline::TodoKey> = self
                    .todo_view
                    .iter()
                    .filter_map(|cell| pipeline::todo_key(&cell.borrow()))
                    .map(|(p, l)| (todoozy::todo::normalize_ref_path(&p), l))
                    .collect();
                for todo in todos {
                    match pipeline::todo_key(&todo) {
                        Some((p, l))
                            if existing.contains(&(todoozy::todo::normalize_ref_path(&p), l)) =>
                        {
                            // The fs scan already found this todo; worktree wins.
                            // Take the VCS dates though, in case tracing hasn't.
                            if let Some(cell) = self.todo_view.iter().find(|cell| {
                                pipeline::todo_key(&cell.borrow())
                                    .map(|(cp, cl)| {
                                        (todoozy::todo::normalize_ref_path(&cp), cl)
                                            == (todoozy::todo::normalize_ref_path(&p), l)
                                    })
                                    .unwrap_or(false)
                            }) {
                                let mut t = cell.borrow_mut();
                                if t.creation_date.is_none() {
                                    t.creation_date = todo.creation_date;
                                }
                            }
                        }
                        _ => self.todo_view.push(Rc::new(RefCell::new(todo))),
                    }
                }
            }
            Traced {
                key,
                creation,
                committed,
            } => {
                for item in &mut self.todo_list.items {
                    if pipeline::todo_key(&item.todo.borrow()).as_ref() == Some(&key) {
                        let mut todo = item.todo.borrow_mut();
                        if let Some(creation) = creation {
                            if todo.creation_date.is_none() {
                                todo.creation_date = Some(creation);
                            }
                        }
                        item.committed = committed;
                        break;
                    }
                }
            }
            Error(e) => self.message = Some(e),
        }
    }

    fn selected_key(&self) -> Option<pipeline::TodoKey> {
        self.todo_list
            .selected()
            .and_then(|item| pipeline::todo_key(&item.todo.borrow()))
    }

    fn restore_selection(&mut self, key: Option<pipeline::TodoKey>) {
        let Some(key) = key else { return };
        if let Some(idx) = self
            .todo_list
            .items
            .iter()
            .position(|item| pipeline::todo_key(&item.todo.borrow()).as_ref() == Some(&key))
        {
            self.todo_list.state.select(Some(idx));
        }
    }

    fn set_cursor_position(&mut self, frame: &mut Frame) {
        if let Some(ref input) = self.input {
            input.set_cursor_position(frame);
        }
    }

    fn handle_key(&mut self, key: KeyEvent, terminal: &mut Terminal<impl Backend>) {
        if key.kind != KeyEventKind::Press {
            return;
        }

        // Clear any messages that are currently displayed when a key is pressed.
        if self.message.is_some() {
            self.message = None;
        }

        match self.input {
            None => match key.code {
                KeyCode::Char('q') | KeyCode::Esc => {
                    if self.selected.is_some() {
                        self.selected = None;
                    } else {
                        self.should_exit = true
                    }
                }
                KeyCode::Char('0') => self.select_none(),
                KeyCode::Char('d') => self.remove_selected(),
                KeyCode::Char('e') => self.edit_selected(terminal).unwrap(),
                KeyCode::Char('j') | KeyCode::Down => self.select_next(),
                KeyCode::Char('k') | KeyCode::Up => self.select_previous(),
                KeyCode::Char('f') => self.get_input(InputFor::Filter),
                KeyCode::Char('F') => self.reset_filter(),
                KeyCode::Char('g') | KeyCode::Home => self.select_first(),
                KeyCode::Char('G') | KeyCode::End => self.select_last(),
                KeyCode::Char('h') | KeyCode::Left => self.scroll_left(),
                KeyCode::Char('l') | KeyCode::Right => self.scroll_right(),
                KeyCode::Enter => {
                    self.selected = self.todo_list.state.selected();
                }
                KeyCode::Char(' ') => self.toggle_status(),
                KeyCode::Char('R') => self.refresh_todos(),
                KeyCode::Char('s') => self.get_input(InputFor::Sort),
                KeyCode::Char('S') => self.reset_sort(),
                _ => {}
            },
            Some(ref mut input) => match key.code {
                KeyCode::Enter => {
                    let output = input.submit();
                    self.handle_input(output);
                    self.input = None;
                }
                KeyCode::Char(to_insert) => input.enter_char(to_insert),
                KeyCode::Backspace => input.delete_char(),
                KeyCode::Left => input.move_cursor_left(),
                KeyCode::Right => input.move_cursor_right(),
                KeyCode::Esc => self.input = None,
                _ => {}
            },
        }
    }

    fn select_none(&mut self) {
        self.todo_list.state.select(None);
    }

    fn select_next(&mut self) {
        self.todo_list.state.select_next();
    }
    fn select_previous(&mut self) {
        self.todo_list.state.select_previous();
    }

    fn select_first(&mut self) {
        self.todo_list.state.select_first();
    }

    fn select_last(&mut self) {
        self.todo_list.state.select_last();
    }

    fn scroll_left(&mut self) {
        self.todo_list.horizontal_scroll = self.todo_list.horizontal_scroll.saturating_sub(4);
    }

    fn scroll_right(&mut self) {
        self.todo_list.horizontal_scroll = self.todo_list.horizontal_scroll.saturating_add(4);
    }

    fn edit_selected(&mut self, terminal: &mut Terminal<impl Backend>) -> io::Result<()> {
        if let Some(item) = self.todo_list.selected() {
            let editor_cmd = item
                .todo
                .borrow()
                .editor_command()
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;

            stdout().execute(LeaveAlternateScreen)?;
            disable_raw_mode()?;
            let _ = editor_cmd.execute();
            stdout().execute(EnterAlternateScreen)?;
            enable_raw_mode()?;
            terminal.clear()?;
        }
        Ok(())
    }

    /// Changes the status of the selected list item
    fn toggle_status(&mut self) {
        if let Some(i) = self.todo_list.state.selected() {
            self.todo_list.items[i].status = match self.todo_list.items[i].status {
                Status::Completed => Status::Todo,
                Status::Todo => Status::Completed,
            }
        }
    }

    fn get_input(&mut self, input_for: InputFor) {
        self.input = match input_for {
            InputFor::Filter => Some(Input::new("filter:".to_string())),
            InputFor::Sort => Some(Input::new("sort:".to_string())),
        };
        self.input_for = Some(input_for);
    }

    fn handle_input(&mut self, input: String) {
        match self.input_for {
            Some(InputFor::Filter) => self.set_filter(input),
            Some(InputFor::Sort) => self.set_sort(input),
            None => {}
        };
    }

    fn set_filter(&mut self, filter: String) {
        match filter.parse() {
            Ok(f) => {
                self.filter = f;
                self.todo_list = TodoList::new(self.todo_view.clone(), &self.filter, &self.sorter);
            }
            Err(_) => {}
        };
    }

    fn reset_filter(&mut self) {
        self.filter = Box::new(filter::All::default());
        self.todo_list = TodoList::new(self.todo_view.clone(), &self.filter, &self.sorter);
    }

    fn set_sort(&mut self, sort: String) {
        match sort.parse() {
            Ok(s) => {
                self.sorter = s;
                self.todo_list = TodoList::new(self.todo_view.clone(), &self.filter, &self.sorter);
            }
            Err(_) => {}
        };
    }

    fn reset_sort(&mut self) {
        self.sorter = Box::new(sort::SortPipeline::app_default());
        self.todo_list = TodoList::new(self.todo_view.clone(), &self.filter, &self.sorter);
    }

    fn refresh_todos(&mut self) {
        // Abandon the current pipeline (its workers check `generation` and
        // wind down) and rescan from scratch.
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.todo_view.clear();
        self.todo_list = TodoList::default();
        self.scanning = true;
        self.message = Some("Scanning todos…".to_string());
        self.pipeline_rx = pipeline::start(
            self.todo_token.clone(),
            self.exclude.clone(),
            self.include_vcs,
            Arc::clone(&self.generation),
        );
    }

    fn remove_selected(&mut self) {
        if let Some(todo_item) = self.todo_list.selected() {
            let todo = todo_item.todo.borrow();
            let title = todo.title.clone();
            let ref_display = todo.display_ref(6);

            match todo.remove() {
                Ok(_) => {
                    drop(todo); // Release borrow before refresh
                    self.message = Some(format!("Removed: {} {}", ref_display, title));
                    self.refresh_todos();
                }
                Err(e) => {
                    self.message = Some(format!("Error removing todo: {}", e));
                }
            }
        }
    }
}

impl Widget for &mut App {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let [main_area, footer_area, input_area] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);

        match self.selected {
            Some(_) => {
                let [list_area, item_area] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Fill(1)]).areas(main_area);

                self.render_list(list_area, buf);
                self.render_selected_item(item_area, buf);
            }
            None => {
                self.render_list(main_area, buf);
            }
        }

        self.render_footer(footer_area, buf);

        match self.input {
            Some(ref mut input) => input.render(input_area, buf),
            None => match self.message {
                Some(ref message) => {
                    Paragraph::new(message.clone())
                        //.bg(Color::Black)
                        .fg(Color::Yellow)
                        .render(input_area, buf);
                }
                None => {}
            },
        }
    }
}

impl App {
    fn render_footer(&mut self, area: Rect, buf: &mut Buffer) {
        let [left, right] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(area);

        Paragraph::new(format!("{}", self.filter))
            .bg(Color::Magenta)
            .fg(Color::Black)
            .render(left, buf);
        Paragraph::new(format!("{}", self.sorter))
            .bg(Color::Magenta)
            .fg(Color::Black)
            .alignment(Alignment::Right)
            .render(right, buf);
    }

    fn render_list(&mut self, area: Rect, buf: &mut Buffer) {
        let short_paths: Vec<String> = self
            .todo_list
            .items
            .iter()
            .map(|t| super::display::truncate_path(&t.todo.borrow().location.display_start()))
            .collect();
        let max_path_width = short_paths.iter().map(|s| s.len()).max().unwrap_or(0);
        let ref_len = 6;

        let horizontal_scroll = self.todo_list.horizontal_scroll;
        let items: Vec<ListItem> = self
            .todo_list
            .items
            .iter()
            .map(|todo_item| {
                App::make_listitem(todo_item, ref_len, max_path_width, horizontal_scroll)
            })
            .collect();

        let highlight_style = match self.todo_list.selected() {
            Some(_) => Style::new().fg(Color::Black).bg(Color::Green),
            None => Style::new(),
        };

        let list = List::new(items)
            .highlight_style(highlight_style)
            .highlight_symbol(">")
            .highlight_spacing(HighlightSpacing::Always);

        // We need to disambiguate this trait method as both `Widget` and `StatefulWidget` share the
        // same method name `render`.
        StatefulWidget::render(list, area, buf, &mut self.todo_list.state);
    }

    fn render_selected_item(&self, area: Rect, buf: &mut Buffer) {
        let selected = self.todo_list.selected().unwrap();
        let todo = &selected.todo;

        let block = Block::new()
            .title(Line::raw(format!("[selected]")).left_aligned())
            .borders(Borders::TOP)
            .border_set(symbols::border::EMPTY)
            .border_style(Style::new().fg(Color::Black).bg(Color::Blue));

        let mut text = Text::default();

        let mut spans: Vec<Span> = Vec::new();
        spans.push(Span::styled(
            format!("{} ", todo.borrow().display_ref(6)),
            // Worktree-only todos get a yellow ref, like the old
            // untracked styling; committed ones are green.
            Style::new().fg(match selected.committed {
                Some(false) => Color::Yellow,
                _ => Color::Green,
            }),
        ));
        spans.push(Span::styled(
            todo.borrow().title.clone(),
            Style::new().fg(Color::White),
        ));
        text.push_line(Line::default().spans(spans));

        text.push_line("\n");

        // TODO (E) Make it so the status reflects todos done since opening the tui
        // +feature
        //
        // While you're editing todos in the app it keeps track of which ones you've deleted since
        // you started your session. This requires all todos to have an ID so that we can actually
        // keep track of which todo is which.
        //
        // This feature needs some work before implementing. Philosophically, the old todos are
        // being managed in the version control system anyway. Having a way of viewing old todos
        // (i.e. any todos that appear in the commit history) is a must then. If a user adds a todo
        // while coding and then deletes it before they come to commit, then I kinda think it
        // wasn't important enough to capture ¯\_(ツ)_/¯
        text.push_line(Line::styled(
            "status: in progress",
            Style::new().fg(Color::Magenta),
        ));

        text.push_line(Line::styled(
            format!("location: {}", todo.borrow().location),
            Style::new().fg(Color::Magenta),
        ));

        if let Some(priority) = todo.borrow().priority {
            text.push_line(Line::styled(
                format!("priority: ({}) ", priority),
                Style::new().fg(Color::Yellow),
            ));
        }

        if let Some(creation_date) = todo.borrow().creation_date {
            text.push_line(Line::styled(
                format!("creation_date: {}", creation_date),
                Style::new().fg(Color::Red),
            ));
        }

        if let Some(completion_date) = todo.borrow().completion_date {
            text.push_line(Line::styled(
                format!("completion_date: {}", completion_date),
                Style::new().fg(Color::Red),
            ));
        }

        text.push_line("\n");

        if !todo.borrow().metadata.is_empty() {
            for (key, values) in todo.borrow().metadata.iter() {
                text.push_line(Line::styled(
                    format!("{}: {}", key, values),
                    Style::new().fg(Color::Cyan),
                ));
            }
            text.push_line("\n");
        }

        if let Some(ref description) = todo.borrow().description {
            for line in Text::from(description.clone()).iter() {
                text.push_line(line.clone());
            }
        }

        Paragraph::new(text)
            .block(block)
            .fg(Color::White)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn make_listitem<'a>(
        todo_item: &TodoItem,
        ref_len: usize,
        max_path_width: usize,
        horizontal_scroll: u16,
    ) -> ListItem<'a> {
        let mut location = super::display::truncate_path(
            todo_item.todo.borrow().location.display_start().as_str(),
        );
        if location.len() < max_path_width {
            location.push_str(&" ".repeat(max_path_width - location.len()));
        }

        let tags: Vec<Span> = todo_item
            .todo
            .borrow()
            .tags
            .iter()
            .map(|t| Span::styled(format!(" +{}", t), Style::new().fg(Color::Magenta)))
            .collect();

        let spans: Vec<Span> = vec![
            Span::styled(
                format!(
                    "{:<width$} ",
                    todo_item.todo.borrow().display_ref(ref_len),
                    width = ref_len
                ),
                // Worktree-only todos get a yellow ref, like the old
                // untracked styling; committed ones are green.
                Style::new().fg(match todo_item.committed {
                    Some(false) => Color::Yellow,
                    _ => Color::Green,
                }),
            ),
            // TODO (E) What are we going to do with the [ ] checkbox in the UI?
            //
            // Not sure how useful this is as toggling the status of todos from the UI is still
            // not well defined. It would be nice to see in progress etc. especially if someone
            // was working on one on another branch but it wasn't finished yet and they're
            // partially committed their work.
            //
            // Currently, we just have a list, and when you complete stuff it disappears, which
            // feels like it might not be the most satisfying experience (although it has been
            // motivating me for a few weeks now on this project).
            Span::styled(
                match todo_item.status {
                    Status::Completed => "[x] ",
                    Status::Todo => "[ ] ",
                },
                Style::new().fg(Color::Red),
            ),
            Span::styled(format!("{} ", location), Style::new().fg(Color::Blue)),
            Span::styled(
                format!("({}) ", todo_item.todo.borrow().priority.unwrap_or('Z')),
                Style::new().fg(Color::Yellow),
            ),
            Span::styled(
                todo_item.todo.borrow().title.clone(),
                Style::new().fg(Color::White),
            ),
        ]
        .into_iter()
        .chain(tags.into_iter())
        .collect();

        let scrolled_spans = Self::scroll_spans(spans, horizontal_scroll as usize);
        ListItem::new(Line::from(scrolled_spans))
    }

    /// Scrolls a list of spans by skipping the first `offset` characters.
    fn scroll_spans(spans: Vec<Span<'_>>, offset: usize) -> Vec<Span<'_>> {
        if offset == 0 {
            return spans;
        }

        let mut remaining_offset = offset;
        let mut result = Vec::new();

        for span in spans {
            let span_len = span.content.chars().count();

            if remaining_offset >= span_len {
                // Skip this entire span
                remaining_offset -= span_len;
            } else if remaining_offset > 0 {
                // Partially skip this span
                let new_content: String = span.content.chars().skip(remaining_offset).collect();
                result.push(Span::styled(new_content, span.style));
                remaining_offset = 0;
            } else {
                // No more offset to apply, keep span as-is
                result.push(span);
            }
        }

        result
    }
}
