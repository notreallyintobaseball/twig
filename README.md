# twig

A terminal UI for browsing the commit log and diffs of a git repository, built with [ratatui](https://ratatui.rs) and [git2](https://crates.io/crates/git2).

## Usage

```sh
cargo run --release -- [path]
```

`path` defaults to the current directory and can be anywhere inside a repository.

## Screens

**git logs**: commits reachable from HEAD, newest first, with a details pane (full hash, author, date, message, changed files).

**git diff**: opened with `Enter` on a commit. The left or top pane lists the files changed by the commit, and the other pane shows the diff of the selected file.

## Keybindings

### Log screen

| Key | Action |
| --- | --- |
| `j` / `k`, `↓` / `↑` | Move selection |
| `PgUp` / `PgDn` | Move 15 commits |
| `g` / `G` | Jump to top / bottom |
| `Enter` | Open diff of the selected commit |
| `/` | Filter by summary, author or hash prefix (`Enter` keeps, `Esc` clears) |
| `-` | Split top/bottom |
| `\|` | Split left/right |
| `q` / `Esc` | Quit |

### Diff screen

| Key | Action |
| --- | --- |
| `j` / `k`, `↓` / `↑` | Select file |
| `PgUp` / `PgDn`, `Space` | Scroll diff |
| `g` / `G` | Top / bottom of diff |
| `-` / `\|` | Split top/bottom / left/right |
| `Esc` / `q` / `Backspace` | Back to log |

## Notes

- Merge commits are diffed against their first parent.
- Long diff lines are truncated, not wrapped.
