---

# xneo

A smarter `cd` command with memory and intelligence.

`xneo` learns from your directory navigation patterns and provides instant, intelligent directory jumping using a **frecency** algorithm (frequency + recency). It acts as a powerful replacement for the standard `cd` command, allowing you to navigate your filesystem with minimal keystrokes.

## Features

- **Smart Navigation**: Learns your habits and jumps to the most relevant directories based on frequency and recency.
- **Instant Jumping**: Navigate to any deep-nested directory by matching parts of its name.
- **Bookmarks**: Create short, memorable aliases for your most-used directories.
- **Context-Aware**: Intelligently finds ancestor directories in your current path (e.g., jump from `~/project/src/api` to `~/project` with `x project`).
- **Fuzzy Matching**: Finds directories even if you have typos in your query.
- **Cross-Shell Support**: Works seamlessly with `fish`, `bash`, `zsh`, and PowerShell.
- **History Import**: Bring your existing history over from `z`, `zoxide`, or `autojump`.
- **Health Check**: `xneo doctor` verifies your config, database, `fzf`, and shell setup.
- **Usage Statistics**: Get insights into your navigation patterns.
- **Auto-Cleanup**: Automatically finds and purges stale, non-existent directory entries from its database.
- **Customizable**: Fine-tune its behavior, from ignored directories to `fzf` integration options, via a simple JSON config.

## Requirements

- **`fzf` is optional but recommended.** It is only needed for interactive selection: when a query returns more than one match (`x`), and for `xi` (browse all tracked directories).
- Without `fzf`, a single match still jumps straight to the directory; a multi-match result cannot be selected interactively.
- `xneo` itself is a plain Rust binary with an embedded SQLite database; everything else is built in (only `xneo import --from zoxide` shells out to `zoxide`).

## Quick Start

### 1. Installation

You'll need Rust and Cargo installed.

```bash
# Clone the repository
git clone https://github.com/Rkorona/xneo.git
cd xneo

# Install the binary
cargo install --path .
```

### 2. Shell Integration

`xneo` works by hooking into your shell. Add the following line to your shell's configuration file:

#### Fish

```fish
# Add to ~/.config/fish/config.fish
xneo init fish | source
```

#### Bash

```bash
# Add to ~/.bashrc
eval "$(xneo init bash)"
```

#### Zsh

```zsh
# Add to ~/.zshrc
eval "$(xneo init zsh)"
```

#### PowerShell

```powershell
# Add to $PROFILE (run `echo $PROFILE` to find it)
xneo init powershell | Out-String | Invoke-Expression
# or, after saving the script once:
Invoke-Expression (& xneo init powershell)
```

On Windows the typical setup is to put the output of `xneo init powershell` into your `$PROFILE` file; PowerShell loads it on every new session.

After adding the line, restart your shell or source the config file (e.g., `source ~/.bashrc`). This will define the `x` and `xi` shell functions, the `xb` shell function for bookmarks, and the directory-change hook that records visits.

## Usage

### Basic Navigation

The `x` command replaces `cd`. It automatically records every directory you visit.

```bash
# Jump to a directory by name
x my-project

# Jump to a nested directory instantly
x api/v2

# Go to your home directory
x

# It still works with direct paths
x /etc/nginx
x ../../
```

### Context-Aware Navigation

This is one of `xneo`'s most powerful features. It can find parent directories by name from your current location.

```bash
# You are in /home/user/work/project-alpha/src/components

# Jump up to the 'project-alpha' directory
x project-alpha
# -> Navigates to /home/user/work/project-alpha

# Jump up to 'work'
x work
# -> Navigates to /home/user/work
```

### Bookmarks

`xb` is a shell function that wraps `xneo bookmark`, so you can manage bookmarks for frequently accessed paths.

```bash
# Bookmark the current directory as 'dotfiles'
xb add dotfiles

# Bookmark a specific path
xb add server /var/www/my-app

# Jump to a bookmark
x dotfiles
# -> Navigates to the bookmarked path

# List all your bookmarks
xb list

# Remove a bookmark
xb remove server
```

### Interactive Selection with FZF

If your query matches multiple directories, `xneo` will automatically open an `fzf` menu for you to choose from (requires `fzf` in `PATH`).

```bash
# You have ~/dev/project-a and ~/work/project-b
x project

# fzf will open with:
# > ~/dev/project-a
#   ~/work/project-b
```

### Interactive Selection with `xi`

`xi` opens `fzf` on the full list of tracked directories instead of jumping to the single best match.

```bash
# Browse all tracked directories in fzf (requires fzf)
xi

# Browse only the directories matching a keyword
xi proj
```

### Statistics & Maintenance

```bash
# View your navigation statistics
xneo stats

# Find and remove non-existent directories from the database
xneo clean

# Run cleanup without the confirmation prompt
xneo clean --yes
```

### Configuration

```bash
# View the current configuration
xneo config show

# Open the config file in your default editor
xneo config edit

# Reset the configuration to its default values
xneo config reset
```

## CLI Reference

Jumping itself is done by the shell functions, which call these commands under the hood.

### Data management

| Command | Description |
| :--- | :--- |
| `xneo add <path>` | Record a directory visit (called by the shell hook; ignored paths are skipped). |
| `xneo query <keywords>...` | Print matching paths, ranked by frecency (at most 20 matches). |
| `xneo query --ancestor <name>` | Find a matching ancestor directory of the current path. |
| `xneo query --suggest <keywords>...` | Print up to 10 suggestions, used by tab completion. |
| `xneo query --all [keywords]...` | Print every tracked directory, or the ranked matches for the keywords (used by `xi`). |
| `xneo remove <path>` | Remove one directory from the database. |
| `xneo import --from z\|zoxide\|autojump [path]` | Import history from `z` (default `~/.z`), `autojump` (default `<data dir>/autojump/autojump.txt`), or `zoxide` (default: runs `zoxide query -ls`). An explicit `path` reads that file instead. |
| `xneo stats` | Show total directories, total visits, most visited, recently visited, and bookmarks. |
| `xneo clean [--yes]` | Remove database entries whose directories no longer exist; `--yes` skips the confirmation prompt. |

### Bookmarks

| Command | Description |
| :--- | :--- |
| `xneo bookmark add <name> [path]` | Bookmark the current directory, or the given path. |
| `xneo bookmark remove <name>` | Delete a bookmark. |
| `xneo bookmark list` | List all bookmarks. |
| `xneo bookmark get <name>` | Print a bookmark's path (used internally by the `x` shell function). |

### Shell and health

| Command | Description |
| :--- | :--- |
| `xneo init <fish\|bash\|zsh\|powershell>` | Print the shell initialization script for `eval` / `source`. |
| `xneo doctor` | Check the config file, database, `fzf` availability, and detected shell. |

### Configuration commands

| Command | Description |
| :--- | :--- |
| `xneo config show` | Print the effective configuration (this is also the default when no subcommand is given). |
| `xneo config edit` | Open `config.json` in `$VISUAL` / `$EDITOR` (falls back to `code`, `vim`, `nano`, `vi`, `emacs`, `notepad`). |
| `xneo config reset` | Write the default configuration back to disk. |
| `xneo config get <key>` | Print one value for the shell scripts; currently only `fzf_options` is supported. |

Running `xneo` with no arguments prints your home directory.

## How It Works

`xneo` maintains a small SQLite database of the directories you visit, tracking frequency and recency.

The ranking formula (`calculate_rank` in `src/db.rs`):

```text
age_hours = max((now - last_access) / 3600, 0)
frequency = ln(visits) + 1
recency   = H / (age_hours + H)      # H = update_threshold_hours (default 168)
rank      = 0.7 * frequency + 0.3 * recency
```

`update_threshold_hours` is the **half-life of the frecency decay, in hours** (not a refresh threshold): with the default of 168, a directory that has not been visited for a week keeps half of its recency score. Frequency is log-scaled so that a directory visited 100 times does not drown out everything else. This ensures frequently used and recently accessed directories appear first.

1.  **Recording**: A shell hook automatically calls `xneo add "$PWD"` every time your current directory changes, updating the database.
2.  **Ranking**: When you use `x`, it queries the database and ranks results using a **frecency** algorithm. The rank is a weighted score of:
    - **Frequency**: How many times you've visited a directory.
    - **Recency**: How recently you visited it (older entries have their score decay over time).
3.  **Querying**: The `x` function is smart and tries the following logic in order:
    1.  No arguments? Go to your home directory. `x -` is a plain `cd -`.
    2.  Is it a bookmark?
    3.  Is it a valid, direct path (e.g., `../`, `/tmp`)?
    4.  Is it an ancestor of the current directory?
    5.  Otherwise query the database by frecency rank: exact path / trailing segment matches first, then directory-name segment matches, then fuzzy matching (when `enable_fuzzy_matching` is on), then ordered substring matching. One match jumps directly; several matches open `fzf`.

## Configuration

You can customize `xneo` by editing `~/.config/xneo/config.json`.

```json
{
  "max_entries": 1000,
  "ignored_patterns": [
    "**/node_modules",
    "**/node_modules/**",
    "**/.git",
    "**/.git/**",
    "**/target",
    "**/target/**",
    "**/.cache",
    "**/.cache/**",
    "**/build",
    "**/build/**",
    "**/dist",
    "**/dist/**",
    "**/*.log",
    "**/*.tmp"
  ],
  "update_threshold_hours": 168,
  "enable_fuzzy_matching": true,
  "show_stats_on_query": false,
  "auto_clean_on_startup": false,
  "fzf_options": "--height=40% --reverse --border"
}
```

| Key | Default | Meaning |
| :--- | :--- | :--- |
| `max_entries` | `1000` | Max number of directory records kept; when exceeded, the least recently accessed entries are deleted. |
| `ignored_patterns` | see above | **Glob patterns**; matching paths are never recorded. |
| `update_threshold_hours` | `168` | **Half-life (hours) of the frecency recency decay.** Never treated as 0 (values below 1 are clamped to 1). |
| `enable_fuzzy_matching` | `true` | Fall back to fuzzy (`skim`-style) matching when no exact or segment match exists. |
| `show_stats_on_query` | `false` | Print match count, top rank, and visit count of the best match to stderr whenever a query returns matches. |
| `auto_clean_on_startup` | `false` | Purge non-existent directories when the database is opened (all commands except `add`). |
| `fzf_options` | `--height=40% --reverse --border` | Extra command-line options passed to `fzf` by the shell integration. |

---

## Acknowledgments

Inspired by amazing tools like [zoxide](https://github.com/ajeetdsouza/zoxide), [autojump](https://github.com/wting/autojump), and [z](https://github.com/rupa/z).

---

## Happy navigating

