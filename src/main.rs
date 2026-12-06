use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::{DateTime, FixedOffset};
use git2::{Repository, Sort};
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};

struct CommitInfo {
    id: String,
    summary: String,
    message: String,
    author: String,
    email: String,
    date: String,
    parents: usize,
    files: Vec<String>,
}

fn format_time(t: git2::Time) -> String {
    let Some(offset) = FixedOffset::east_opt(t.offset_minutes() * 60) else {
        return String::from("?");
    };
    match DateTime::from_timestamp(t.seconds(), 0) {
        Some(utc) => utc
            .with_timezone(&offset)
            .format("%Y-%m-%d %H:%M %z")
            .to_string(),
        None => String::from("?"),
    }
}

fn load_commits(repo: &Repository) -> Result<Vec<CommitInfo>> {
    let mut walk = repo.revwalk()?;
    walk.set_sorting(Sort::TIME)?;
    if walk.push_head().is_err() {
        return Ok(Vec::new()); // empty repository
    }
    let mut out = Vec::new();
    for oid in walk {
        let commit = repo.find_commit(oid?)?;
        let tree = commit.tree()?;
        let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());
        let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;
        let files = diff
            .deltas()
            .filter_map(|d| {
                let p = d.new_file().path()?.display().to_string();
                Some(format!("{} {p}", status_char(d.status())))
            })
            .collect();
        let author = commit.author();
        out.push(CommitInfo {
            id: commit.id().to_string(),
            summary: commit.summary().ok().flatten().unwrap_or("").to_string(),
            message: commit.message().unwrap_or("").trim_end().to_string(),
            author: author.name().unwrap_or("?").to_string(),
            email: author.email().unwrap_or("").to_string(),
            date: format_time(commit.time()),
            parents: commit.parent_count(),
            files,
        });
    }
    Ok(out)
}

fn status_char(s: git2::Delta) -> char {
    match s {
        git2::Delta::Added => 'A',
        git2::Delta::Deleted => 'D',
        git2::Delta::Modified => 'M',
        git2::Delta::Renamed => 'R',
        git2::Delta::Copied => 'C',
        _ => '?',
    }
}

struct FileDiff {
    label: String,
    status: char,
    lines: Vec<String>,
}

struct DiffView {
    commit_id: String,
    summary: String,
    files: Vec<FileDiff>,
    state: ListState,
    scroll: u16,
}

fn load_diff(repo: &Repository, id: &str) -> Result<Vec<FileDiff>> {
    let commit = repo.find_commit(git2::Oid::from_str(id)?)?;
    let tree = commit.tree()?;
    let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());
    let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;
    let mut files = Vec::new();
    for i in 0..diff.deltas().len() {
        let Some(delta) = diff.get_delta(i) else { continue };
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let status = status_char(delta.status());
        let lines = match git2::Patch::from_diff(&diff, i)? {
            Some(mut patch) => {
                let buf = patch.to_buf()?;
                String::from_utf8_lossy(&buf)
                    .lines()
                    .map(|l| l.replace('\t', "    "))
                    .collect()
            }
            None => vec!["(no textual diff)".to_string()],
        };
        files.push(FileDiff { label: format!("{status} {path}"), status, lines });
    }
    Ok(files)
}

struct App {
    repo: Repository,
    diff: Option<DiffView>,
    commits: Vec<CommitInfo>,
    /// Indices into `commits` that match the current filter.
    visible: Vec<usize>,
    state: ListState,
    filter: String,
    filtering: bool,
    repo_name: String,
    quit: bool,
    direction: Direction,
}

impl App {
    fn new(repo: Repository, commits: Vec<CommitInfo>, repo_name: String) -> Self {
        let mut app = Self {
            repo,
            diff: None,
            commits,
            visible: Vec::new(),
            state: ListState::default(),
            filter: String::new(),
            filtering: false,
            repo_name,
            quit: false,
            direction: Direction::Horizontal,
        };
        app.apply_filter();
        app
    }

    fn apply_filter(&mut self) {
        let q = self.filter.to_lowercase();
        self.visible = self
            .commits
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                q.is_empty()
                    || c.summary.to_lowercase().contains(&q)
                    || c.author.to_lowercase().contains(&q)
                    || c.id.starts_with(&q)
            })
            .map(|(i, _)| i)
            .collect();
        self.state
            .select(if self.visible.is_empty() { None } else { Some(0) });
    }

    fn selected(&self) -> Option<&CommitInfo> {
        self.state
            .selected()
            .and_then(|i| self.visible.get(i))
            .map(|&i| &self.commits[i])
    }

    fn move_by(&mut self, delta: isize) {
        if self.visible.is_empty() {
            return;
        }
        let cur = self.state.selected().unwrap_or(0) as isize;
        let max = self.visible.len() as isize - 1;
        self.state.select(Some((cur + delta).clamp(0, max) as usize));
    }

    fn open_diff(&mut self) -> Result<()> {
        let Some(c) = self.selected() else { return Ok(()) };
        let (id, summary) = (c.id.clone(), c.summary.clone());
        let files = load_diff(&self.repo, &id)?;
        let mut state = ListState::default();
        if !files.is_empty() {
            state.select(Some(0));
        }
        self.diff = Some(DiffView { commit_id: id, summary, files, state, scroll: 0 });
        Ok(())
    }

    fn on_diff_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        match code {
            KeyCode::Char('-') => self.direction = Direction::Vertical,
            KeyCode::Char('|') => self.direction = Direction::Horizontal,
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => self.quit = true,
            _ => {}
        }
        let Some(d) = self.diff.as_mut() else { return };
        let last = d.files.len().saturating_sub(1);
        let cur = d.state.selected().unwrap_or(0);
        let max_scroll = d
            .state
            .selected()
            .map_or(0, |i| d.files[i].lines.len().saturating_sub(1)) as u16;
        match code {
            KeyCode::Char('q') | KeyCode::Esc | KeyCode::Backspace => self.diff = None,
            KeyCode::Down | KeyCode::Char('j') if !d.files.is_empty() => {
                d.state.select(Some((cur + 1).min(last)));
                d.scroll = 0;
            }
            KeyCode::Up | KeyCode::Char('k') if !d.files.is_empty() => {
                d.state.select(Some(cur.saturating_sub(1)));
                d.scroll = 0;
            }
            KeyCode::PageDown | KeyCode::Char(' ') => d.scroll = (d.scroll + 15).min(max_scroll),
            KeyCode::PageUp => d.scroll = d.scroll.saturating_sub(15),
            KeyCode::Home | KeyCode::Char('g') => d.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => d.scroll = max_scroll,
            _ => {}
        }
    }

    fn on_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        if self.diff.is_some() {
            self.on_diff_key(code, mods);
            return Ok(());
        }
        if !self.filtering && code == KeyCode::Enter {
            return self.open_diff();
        }
        self.on_log_key(code, mods);
        Ok(())
    }

    fn on_log_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        if self.filtering {
            match code {
                KeyCode::Esc => {
                    self.filtering = false;
                    self.filter.clear();
                    self.apply_filter();
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                    self.apply_filter();
                }
                KeyCode::Char(c) => {
                    self.filter.push(c);
                    self.apply_filter();
                }
                KeyCode::Down => self.move_by(1),
                KeyCode::Up => self.move_by(-1),
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => self.quit = true,
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.apply_filter();
            }
            KeyCode::Esc => self.quit = true,
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Char('-') => self.direction = Direction::Vertical,
            KeyCode::Char('|') => self.direction = Direction::Horizontal,
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::PageDown => self.move_by(15),
            KeyCode::PageUp => self.move_by(-15),
            KeyCode::Home | KeyCode::Char('g') => self.state.select_first(),
            KeyCode::End | KeyCode::Char('G') => self.state.select_last(),
            _ => {}
        }
    }

    fn draw_diff(&mut self, f: &mut Frame, area: ratatui::layout::Rect) {
        let Some(d) = self.diff.as_mut() else { return };
        let [files_area, diff_area] = Layout::new(
            self.direction,
            [Constraint::Percentage(30), Constraint::Percentage(70)],
        )
        .areas(area);

        let items: Vec<ListItem> = d
            .files
            .iter()
            .map(|file| {
                let color = match file.status {
                    'A' => Color::Green,
                    'D' => Color::Red,
                    _ => Color::Reset,
                };
                ListItem::new(Span::styled(file.label.clone(), Style::new().fg(color)))
            })
            .collect();
        let title = format!(" Files ({}) {} {} ", d.files.len(), &d.commit_id[..7], d.summary);
        let list = List::new(items)
            .block(Block::bordered().title(title))
            .highlight_style(Style::new().add_modifier(Modifier::REVERSED))
            .highlight_symbol("> ");
        f.render_stateful_widget(list, files_area, &mut d.state);

        let lines: Vec<Line> = match d.state.selected().map(|i| &d.files[i]) {
            Some(file) => file
                .lines
                .iter()
                .map(|l| {
                    let style = if l.starts_with("+++") || l.starts_with("---") || l.starts_with("diff ") {
                        Style::new().bold()
                    } else if l.starts_with('+') {
                        Style::new().fg(Color::Green)
                    } else if l.starts_with('-') {
                        Style::new().fg(Color::Red)
                    } else if l.starts_with("@@") {
                        Style::new().fg(Color::Cyan)
                    } else {
                        Style::new()
                    };
                    Line::styled(l.clone(), style)
                })
                .collect(),
            None => vec![Line::raw("No changes")],
        };
        f.render_widget(
            Paragraph::new(lines)
                .scroll((d.scroll, 0))
                .block(Block::bordered().title(" Diff ")),
            diff_area,
        );
    }

    fn draw(&mut self, f: &mut Frame) {
        let [title, help, main, status] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(f.area());
        let key = |k: &'static str, d: &'static str| {
            [
                Span::styled(format!(" {k} "), Style::new().black().on_gray()),
                Span::raw(format!(" {d}  ")),
            ]
        };
        let in_diff = self.diff.is_some();
        let help_line = Line::from(if in_diff {
            [
                key("j/k ↑/↓", "file"),
                key("PgUp/PgDn", "scroll"),
                key("g/G", "top/bottom"),
                key("-", "split top/bottom"),
                key("|", "split left/right"),
                key("Esc/q", "back"),
            ]
            .concat()
        } else {
            [
                key("j/k ↑/↓", "move"),
                key("PgUp/PgDn", "page"),
                key("g/G", "top/bottom"),
                key("Enter", "diff"),
                key("/", "filter"),
                key("-", "split top/bottom"),
                key("|", "split left/right"),
                key("q", "quit"),
            ]
            .concat()
        });
        let heading = if in_diff { "git diff" } else { "git logs" };
        f.render_widget(
            Paragraph::new(format!("{heading} - {}", self.repo_name))
                .bold()
                .cyan()
                .centered(),
            title,
        );
        f.render_widget(Paragraph::new(help_line), help);
        if self.diff.is_some() {
            self.draw_diff(f, main);
            return;
        }
        let [left, right] =
            Layout::new(
                self.direction,
                [Constraint::Percentage(50), Constraint::Percentage(50)],
            )
            .areas(main);

        let items: Vec<ListItem> = self
            .visible
            .iter()
            .map(|&i| {
                let c = &self.commits[i];
                ListItem::new(Line::from(vec![
                    Span::styled(c.id[..7].to_string(), Style::new().fg(Color::Yellow)),
                    Span::raw(" "),
                    Span::raw(c.summary.clone()),
                    Span::styled(format!("  {}", c.author), Style::new().fg(Color::Cyan)),
                ]))
            })
            .collect();
        let title = format!(
            " Commits ({}/{}) ",
            self.visible.len(),
            self.commits.len()
        );
        let list = List::new(items)
            .block(Block::bordered().title(title))
            .highlight_style(Style::new().add_modifier(Modifier::REVERSED))
            .highlight_symbol("> ");
        f.render_stateful_widget(list, left, &mut self.state);

        let detail = match self.selected() {
            Some(c) => {
                let label = |s: &str| Span::styled(s.to_string(), Style::new().bold());
                let mut lines = vec![
                    Line::from(vec![label("commit  "), Span::styled(c.id.clone(), Style::new().fg(Color::Yellow))]),
                    Line::from(vec![label("author  "), Span::raw(format!("{} <{}>", c.author, c.email))]),
                    Line::from(vec![label("date    "), Span::raw(c.date.clone())]),
                    Line::from(vec![label("parents "), Span::raw(c.parents.to_string())]),
                    Line::raw(""),
                ];
                lines.extend(c.message.lines().map(|l| Line::raw(format!("  {l}"))));
                lines.push(Line::raw(""));
                lines.push(Line::from(label(format!("{} file(s) changed", c.files.len()).as_str())));
                lines.extend(c.files.iter().map(|p| {
                    let color = match p.chars().next() {
                        Some('A') => Color::Green,
                        Some('D') => Color::Red,
                        _ => Color::Reset,
                    };
                    Line::styled(format!("  {p}"), Style::new().fg(color))
                }));
                lines
            }
            None => vec![Line::raw("No commits")],
        };
        f.render_widget(
            Paragraph::new(detail)
                .wrap(Wrap { trim: false })
                .block(Block::bordered().title(" Details ")),
            right,
        );

        let status_line = if self.filtering {
            Line::from(vec![
                Span::styled("/", Style::new().fg(Color::Green)),
                Span::raw(self.filter.clone()),
                Span::styled("█", Style::new().fg(Color::Gray)),
                Span::raw("  (Enter: keep, Esc: clear)"),
            ])
        } else if !self.filter.is_empty() {
            Line::raw(format!("filter: {}  (Esc: clear, /: edit)", self.filter))
        } else {
            Line::raw("")
        };
        f.render_widget(Paragraph::new(status_line).dark_gray(), status);
    }
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    while !app.quit {
        terminal.draw(|f| app.draw(f))?;
        if let Event::Key(k) = event::read()?
            && k.kind == KeyEventKind::Press
        {
            app.on_key(k.code, k.modifiers)?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let path: PathBuf = std::env::args_os().nth(1).unwrap_or_else(|| ".".into()).into();
    let repo = Repository::discover(&path)
        .with_context(|| format!("not a git repository: {}", path.display()))?;
    let commits = load_commits(&repo)?;
    let name = repo
        .workdir()
        .unwrap_or_else(|| repo.path())
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "repository".into());

    let mut app = App::new(repo, commits, name);
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &mut app);
    ratatui::restore();
    result
}
