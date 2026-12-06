# twig

A terminal UI for browsing the commit log and diffs of a git repository, built with [ratatui](https://ratatui.rs) and [git2](https://crates.io/crates/git2).

## Installation

```sh
cargo install --locked --git https://github.com/notreallyintobaseball/twig
```

This installs the `twig` binary into `~/.cargo/bin`. Prebuilt Linux and Windows binaries are also attached to each [GitHub release](https://github.com/notreallyintobaseball/twig/releases).

## Usage

Run `twig` inside a git repository:

```sh
twig
```

To open a repository elsewhere, pass its path:

```sh
twig /path/to/repo
```

## Screens

**git logs**: commits reachable from HEAD, newest first, with a details pane (full hash, author, date, message, changed files).

**git diff**: opened with `Enter` on a commit. The left or top pane lists the files changed by the commit, and the other pane shows the diff of the selected file.

**git staging**: opened with `s` on the log screen. The left side has two panels: files in the staging area (top) and files that are modified but not staged, or untracked (bottom). The right pane shows the diff of the selected file. `Enter` stages the selected file when the unstaged panel is focused, and unstages it when the staged panel is focused.

## Keybindings

### Log screen

| Key | Action |
| --- | --- |
| `j` / `k`, `↓` / `↑` | Move selection |
| `PgUp` / `PgDn` | Move 15 commits |
| `g` / `G` | Jump to top / bottom |
| `Enter` | Open diff of the selected commit |
| `s` | Open staging screen |
| `/` | Filter by summary, author or hash prefix (`Enter` keeps, `Esc` clears) |
| `-` | Split top/bottom |
| `\|` | Split left/right |
| `Esc` | Clear the active filter |
| `q` | Quit |

### Diff screen

| Key | Action |
| --- | --- |
| `j` / `k`, `↓` / `↑` | Select file |
| `PgUp` / `PgDn`, `Space` | Scroll diff |
| `g` / `G` | Top / bottom of diff |
| `-` / `\|` | Split top/bottom / left/right |
| `Esc` / `Backspace` | Back to log |
| `q` | Quit |

### Staging screen

| Key | Action |
| --- | --- |
| `s` / `u` | Focus the staged / unstaged panel |
| `j` / `k`, `↓` / `↑` | Select file in the focused panel |
| `PgUp` / `PgDn`, `Space` | Scroll diff |
| `g` / `G` | Top / bottom of diff |
| `Enter` | Stage (unstaged panel) / unstage (staged panel) the selected file |
| `r` | Refresh status |
| `-` / `\|` | Split top/bottom / left/right |
| `Esc` / `Backspace` | Back to log |
| `q` | Quit |

## Notes

- Merge commits are diffed against their first parent.
- Long diff lines are truncated, not wrapped.
