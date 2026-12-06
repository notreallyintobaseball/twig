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

fn styled_diff(lines: &[String]) -> Vec<Line<'static>> {
    lines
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
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Staged,
    Unstaged,
}

struct StatusEntry {
    path: String,
    marker: char,
}

struct StagingView {
    staged: Vec<StatusEntry>,
    unstaged: Vec<StatusEntry>,
    staged_state: ListState,
    unstaged_state: ListState,
    focus: Focus,
    lines: Vec<String>,
    scroll: u16,
}

fn load_status(repo: &Repository) -> Result<(Vec<StatusEntry>, Vec<StatusEntry>)> {
    use git2::Status as S;
    let mut opts = git2::StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true);
    let statuses = repo.statuses(Some(&mut opts))?;
    let (mut staged, mut unstaged) = (Vec::new(), Vec::new());
    for e in statuses.iter() {
        let st = e.status();
        let Ok(path) = e.path() else { continue };
        let index_marker = [
            (S::INDEX_NEW, 'A'),
            (S::INDEX_MODIFIED, 'M'),
            (S::INDEX_DELETED, 'D'),
            (S::INDEX_RENAMED, 'R'),
            (S::INDEX_TYPECHANGE, 'T'),
        ]
        .into_iter()
        .find(|(f, _)| st.contains(*f))
        .map(|(_, c)| c);
        let wt_marker = [
            (S::WT_NEW, '?'),
            (S::WT_MODIFIED, 'M'),
            (S::WT_DELETED, 'D'),
            (S::WT_RENAMED, 'R'),
            (S::WT_TYPECHANGE, 'T'),
        ]
        .into_iter()
        .find(|(f, _)| st.contains(*f))
        .map(|(_, c)| c);
        if let Some(marker) = index_marker {
            staged.push(StatusEntry { path: path.to_string(), marker });
        }
        if let Some(marker) = wt_marker {
            unstaged.push(StatusEntry { path: path.to_string(), marker });
        }
    }
    Ok((staged, unstaged))
}

fn load_file_diff(repo: &Repository, path: &str, staged: bool) -> Result<Vec<String>> {
    let mut opts = git2::DiffOptions::new();
    opts.pathspec(path)
        .disable_pathspec_match(true)
        .include_untracked(true)
        .show_untracked_content(true);
    let diff = if staged {
        let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        repo.diff_tree_to_index(head.as_ref(), None, Some(&mut opts))?
    } else {
        repo.diff_index_to_workdir(None, Some(&mut opts))?
    };
    let mut lines = Vec::new();
    for i in 0..diff.deltas().len() {
        if let Some(mut patch) = git2::Patch::from_diff(&diff, i)? {
            let buf = patch.to_buf()?;
            lines.extend(
                String::from_utf8_lossy(&buf)
                    .lines()
                    .map(|l| l.replace('\t', "    ")),
            );
        }
    }
    if lines.is_empty() {
        lines.push("(no textual diff)".to_string());
    }
    Ok(lines)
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
    staging: Option<StagingView>,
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
            staging: None,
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

    fn open_staging(&mut self) -> Result<()> {
        let (staged, unstaged) = load_status(&self.repo)?;
        let select = |v: &[StatusEntry]| {
            let mut st = ListState::default();
            if !v.is_empty() {
                st.select(Some(0));
            }
            st
        };
        let focus = if staged.is_empty() && !unstaged.is_empty() {
            Focus::Unstaged
        } else {
            Focus::Staged
        };
        self.staging = Some(StagingView {
            staged_state: select(&staged),
            unstaged_state: select(&unstaged),
            staged,
            unstaged,
            focus,
            lines: Vec::new(),
            scroll: 0,
        });
        self.refresh_staging_diff()
    }

    fn refresh_staging_diff(&mut self) -> Result<()> {
        let Some(v) = self.staging.as_mut() else { return Ok(()) };
        let (list, state, staged) = match v.focus {
            Focus::Staged => (&v.staged, &v.staged_state, true),
            Focus::Unstaged => (&v.unstaged, &v.unstaged_state, false),
        };
        v.scroll = 0;
        v.lines = match state.selected().and_then(|i| list.get(i)) {
            Some(e) => load_file_diff(&self.repo, &e.path, staged)?,
            None => Vec::new(),
        };
        Ok(())
    }

    /// Stage the selected unstaged file, or unstage the selected staged file.
    fn toggle_staged(&mut self) -> Result<()> {
        let Some(v) = self.staging.as_ref() else { return Ok(()) };
        let (list, state, stage) = match v.focus {
            Focus::Staged => (&v.staged, &v.staged_state, false),
            Focus::Unstaged => (&v.unstaged, &v.unstaged_state, true),
        };
        let Some(entry) = state.selected().and_then(|i| list.get(i)) else {
            return Ok(());
        };
        let path = std::path::Path::new(&entry.path);
        let mut index = self.repo.index()?;
        if stage {
            let exists = self
                .repo
                .workdir()
                .is_some_and(|w| w.join(path).symlink_metadata().is_ok());
            if exists {
                index.add_path(path)?;
            } else {
                index.remove_path(path)?;
            }
            index.write()?;
        } else {
            match self.repo.head().and_then(|h| h.peel(git2::ObjectType::Commit)) {
                Ok(head) => self.repo.reset_default(Some(&head), [path])?,
                Err(_) => {
                    // No commits yet: unstaging means dropping the entry.
                    index.remove_path(path)?;
                    index.write()?;
                }
            }
        }
        Ok(())
    }

    /// Re-read file lists, keep selections in range, and refresh the diff.
    fn reload_staging(&mut self) -> Result<()> {
        let (staged, unstaged) = load_status(&self.repo)?;
        let Some(v) = self.staging.as_mut() else { return Ok(()) };
        let clamp = |st: &mut ListState, len: usize| {
            st.select(if len == 0 {
                None
            } else {
                Some(st.selected().unwrap_or(0).min(len - 1))
            });
        };
        clamp(&mut v.staged_state, staged.len());
        clamp(&mut v.unstaged_state, unstaged.len());
        v.staged = staged;
        v.unstaged = unstaged;
        self.refresh_staging_diff()
    }

    fn on_staging_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        match code {
            KeyCode::Char('-') => self.direction = Direction::Vertical,
            KeyCode::Char('|') => self.direction = Direction::Horizontal,
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => self.quit = true,
            _ => {}
        }
        match code {
            KeyCode::Enter => {
                self.toggle_staged()?;
                return self.reload_staging();
            }
            KeyCode::Char('r') => return self.reload_staging(),
            _ => {}
        }
        let Some(v) = self.staging.as_mut() else { return Ok(()) };
        let max_scroll = v.lines.len().saturating_sub(1) as u16;
        let mut changed = false;
        match code {
            KeyCode::Esc | KeyCode::Backspace => self.staging = None,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('s') => {
                changed = v.focus != Focus::Staged;
                v.focus = Focus::Staged;
            }
            KeyCode::Char('u') => {
                changed = v.focus != Focus::Unstaged;
                v.focus = Focus::Unstaged;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Up | KeyCode::Char('k') => {
                let down = matches!(code, KeyCode::Down | KeyCode::Char('j'));
                let (len, st) = match v.focus {
                    Focus::Staged => (v.staged.len(), &mut v.staged_state),
                    Focus::Unstaged => (v.unstaged.len(), &mut v.unstaged_state),
                };
                if len > 0 {
                    let cur = st.selected().unwrap_or(0);
                    let next = if down { (cur + 1).min(len - 1) } else { cur.saturating_sub(1) };
                    changed = next != cur;
                    st.select(Some(next));
                }
            }
            KeyCode::PageDown | KeyCode::Char(' ') => v.scroll = (v.scroll + 15).min(max_scroll),
            KeyCode::PageUp => v.scroll = v.scroll.saturating_sub(15),
            KeyCode::Home | KeyCode::Char('g') => v.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => v.scroll = max_scroll,
            _ => {}
        }
        if changed {
            self.refresh_staging_diff()?;
        }
        Ok(())
    }

    fn draw_staging(&mut self, f: &mut Frame, area: ratatui::layout::Rect) {
        let Some(v) = self.staging.as_mut() else { return };
        let [left, right] = Layout::new(
            self.direction,
            [Constraint::Percentage(35), Constraint::Percentage(65)],
        )
        .areas(area);
        let [top, bottom] =
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(left);

        let panel = |entries: &[StatusEntry], title: String, focused: bool| {
            let items: Vec<ListItem> = entries
                .iter()
                .map(|e| {
                    let color = match e.marker {
                        'A' | '?' => Color::Green,
                        'D' => Color::Red,
                        _ => Color::Yellow,
                    };
                    ListItem::new(Span::styled(
                        format!("{} {}", e.marker, e.path),
                        Style::new().fg(color),
                    ))
                })
                .collect();
            let border = if focused {
                Style::new().fg(Color::Cyan)
            } else {
                Style::new().fg(Color::DarkGray)
            };
            let hl = if focused {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new()
            };
            List::new(items)
                .block(Block::bordered().border_style(border).title(title))
                .highlight_style(hl)
                .highlight_symbol(if focused { "> " } else { "  " })
        };
        let staged_list = panel(
            &v.staged,
            format!(" Staged [s] ({}) ", v.staged.len()),
            v.focus == Focus::Staged,
        );
        let unstaged_list = panel(
            &v.unstaged,
            format!(" Unstaged / untracked [u] ({}) ", v.unstaged.len()),
            v.focus == Focus::Unstaged,
        );
        f.render_stateful_widget(staged_list, top, &mut v.staged_state);
        f.render_stateful_widget(unstaged_list, bottom, &mut v.unstaged_state);

        let lines = if v.lines.is_empty() {
            vec![Line::raw("No file selected")]
        } else {
            styled_diff(&v.lines)
        };
        f.render_widget(
            Paragraph::new(lines)
                .scroll((v.scroll, 0))
                .block(Block::bordered().title(" Diff ")),
            right,
        );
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
            KeyCode::Esc | KeyCode::Backspace => self.diff = None,
            KeyCode::Char('q') => self.quit = true,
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
        if self.staging.is_some() {
            return self.on_staging_key(code, mods);
        }
        if !self.filtering && code == KeyCode::Char('s') {
            return self.open_staging();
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
            Some(file) => styled_diff(&file.lines),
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
        let in_staging = self.staging.is_some();
        let help_line = Line::from(if in_staging {
            [
                key("s", "staged"),
                key("u", "unstaged"),
                key("j/k ↑/↓", "file"),
                key("PgUp/PgDn", "scroll"),
                key("Enter", "stage/unstage"),
                key("r", "refresh"),
                key("-", "split top/bottom"),
                key("|", "split left/right"),
                key("Esc", "back"),
                key("q", "quit"),
            ]
            .concat()
        } else if in_diff {
            [
                key("j/k ↑/↓", "file"),
                key("PgUp/PgDn", "scroll"),
                key("g/G", "top/bottom"),
                key("-", "split top/bottom"),
                key("|", "split left/right"),
                key("Esc", "back"),
                key("q", "quit"),
            ]
            .concat()
        } else {
            [
                key("j/k ↑/↓", "move"),
                key("PgUp/PgDn", "page"),
                key("g/G", "top/bottom"),
                key("Enter", "diff"),
                key("s", "staging"),
                key("/", "filter"),
                key("-", "split top/bottom"),
                key("|", "split left/right"),
                key("q", "quit"),
            ]
            .concat()
        });
        let heading = if in_staging {
            "git staging"
        } else if in_diff {
            "git diff"
        } else {
            "git logs"
        };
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
        if self.staging.is_some() {
            self.draw_staging(f, main);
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
