use anyhow::Result;
use clap::{Parser, Subcommand};
use colored::*;
use std::env;
use std::io::{self, Write};

mod config;
mod db;
mod shell;

use config::Config;
use db::Database;

#[derive(Parser, Debug)]
#[command(name = "xneo", version)]
#[command(about = "A smarter cd command with memory and intelligence")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// [Internal] Adds a directory to the database
    Add { path: String },

    /// [Internal] Queries the database for directories
    Query {
        keywords: Vec<String>,

        /// Show suggestions for similar paths
        #[arg(long)]
        suggest: bool,

        /// [Internal] Find a matching ancestor directory
        #[arg(long)]
        ancestor: bool,

        /// Return all tracked directories (optionally filtered by keywords)
        #[arg(long)]
        all: bool,
    },

    /// Generates shell initialization script
    Init {
        /// Shell type: fish, bash, zsh, powershell
        shell: String,
    },

    /// Manages bookmarks
    Bookmark {
        #[command(subcommand)]
        action: BookmarkAction,
    },

    /// Remove a directory from the database
    Remove { path: String },

    /// Import directory history from z, zoxide, or autojump
    Import {
        /// Source format: z, zoxide, autojump
        #[arg(long)]
        from: String,

        /// Optional path to the source file (uses default location if omitted)
        path: Option<String>,
    },

    /// Check environment, configuration, and shell integration health
    Doctor,

    /// Shows usage statistics
    Stats,

    /// Database maintenance
    Clean {
        /// Skip confirmation prompt
        #[arg(short, long)]
        yes: bool,
    },

    /// Configuration management
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
}

#[derive(Subcommand, Debug)]
enum BookmarkAction {
    /// Add a bookmark for current or specified directory
    Add { name: String, path: Option<String> },
    /// Remove a bookmark
    Remove { name: String },
    /// List all bookmarks
    List,
    /// Get bookmark path (internal use)
    Get { name: String },
}

#[derive(Subcommand, Debug)]
enum ConfigAction {
    /// Show current configuration
    Show,
    /// Edit configuration file
    Edit,
    /// Reset to default configuration
    Reset,
    /// [Internal] Get a specific config value
    Get { key: String },
}

/// Rust ignores `SIGPIPE`, so writing to a closed pipe — `xneo query --all | head`,
/// or `| fzf` after the user hits Esc — panics with a "Broken pipe" message.
/// Restoring the default disposition makes the process exit quietly instead.
#[cfg(unix)]
fn restore_default_sigpipe() {
    // SAFETY: resetting a signal to SIG_DFL is async-signal-safe and touches no
    // shared state of this program.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[cfg(not(unix))]
fn restore_default_sigpipe() {}

fn main() -> Result<()> {
    restore_default_sigpipe();

    if env::var("RUST_BACKTRACE").is_err() {
        env::set_var("RUST_BACKTRACE", "0");
    }

    let cli = Cli::parse();
    let config = Config::load()?;
    let run_auto_clean = !matches!(cli.command, Some(Commands::Add { .. }));
    let mut db = Database::new_with_options(config.clone(), run_auto_clean)?;

    match cli.command {
        Some(Commands::Init { shell }) => handle_init(&shell)?,
        Some(Commands::Add { path }) => db.add(&path)?,

        // Update Query matching
        Some(Commands::Query {
            keywords,
            suggest,
            ancestor,
            all,
        }) => {
            if ancestor {
                // If it's an ancestor query, call the new dedicated function
                handle_ancestor_query(&keywords)?;
            } else {
                // Otherwise, use the original query logic
                handle_query(&db, &config, &keywords, suggest, all)?;
            }
        }

        Some(Commands::Bookmark { action }) => handle_bookmark(&mut db, action)?,
        Some(Commands::Remove { path }) => handle_remove(&mut db, &path)?,
        Some(Commands::Import { from, path }) => handle_import(&mut db, &from, path.as_deref())?,
        Some(Commands::Doctor) => handle_doctor(&db, &config)?,
        Some(Commands::Stats) => handle_stats(&db)?,
        Some(Commands::Clean { yes }) => handle_clean(&mut db, yes)?,
        Some(Commands::Config { action }) => handle_config(&config, action)?,
        None => {
            if let Some(home) = dirs::home_dir() {
                print!("{}", home.display());
            }
        }
    }

    Ok(())
}

// New: function to handle parent directory queries
fn handle_ancestor_query(keywords: &[String]) -> Result<()> {
    // Parent directory query only accepts a single word
    if keywords.len() != 1 {
        return Ok(());
    }
    let name_to_find = &keywords[0];

    let current_dir = env::current_dir()?;
    for ancestor in current_dir.ancestors() {
        if let Some(dir_name) = ancestor.file_name().and_then(|s| s.to_str()) {
            if dir_name == name_to_find {
                // Found! Print the path and exit successfully
                print!("{}", ancestor.display());
                return Ok(());
            }
        }
    }

    // If the loop finishes without finding anything, print nothing and exit quietly
    // The shell script will decide what to do next based on whether there is output
    Ok(())
}

fn handle_init(shell: &str) -> Result<()> {
    match shell {
        "fish" => print!("{}", shell::FISH_INIT_SCRIPT),
        "bash" => print!("{}", shell::BASH_INIT_SCRIPT),
        "zsh" => print!("{}", shell::ZSH_INIT_SCRIPT),
        "powershell" => print!("{}", shell::POWERSHELL_INIT_SCRIPT),
        _ => {
            eprintln!("{}: Unsupported shell: {}", "Error".red().bold(), shell);
            eprintln!("Supported shells: fish, bash, zsh, powershell");
            std::process::exit(1);
        }
    }
    Ok(())
}

fn handle_query(
    db: &Database,
    config: &Config,
    keywords: &[String],
    suggest: bool,
    all: bool,
) -> Result<()> {
    if all {
        let entries = if keywords.is_empty() {
            db.list_all()?
        } else {
            db.query(keywords)?
        };
        for entry in entries {
            println!("{}", entry.path);
        }
        return Ok(());
    }

    if keywords.is_empty() {
        return Ok(());
    }

    // Prioritize checking bookmarks
    let keyword = keywords.join(" ");
    if keywords.len() == 1 {
        if let Some(path) = db.get_bookmark(&keyword)? {
            println!("{}", path);
            return Ok(());
        }
    }

    let results = db.query(keywords)?;

    if suggest {
        // For suggestion mode, only return a list of paths
        for entry in results.iter().take(10) {
            println!("{}", entry.path);
        }
    } else {
        // Normal query mode
        if results.is_empty() {
            // Try to provide suggestions
            if let Ok(suggestions) = db.query(&[keyword.chars().take(3).collect()]) {
                if !suggestions.is_empty() {
                    eprintln!("{}: No exact match found", "Info".yellow().bold());
                    eprintln!("Similar paths:");
                    for (i, entry) in suggestions.iter().take(3).enumerate() {
                        eprintln!("  {}) {}", i + 1, entry.path.bright_blue());
                    }
                    return Ok(());
                }
            }
        } else {
            if config.show_stats_on_query {
                eprintln!(
                    "[xneo] {} match(es) | top rank: {:.2}, visits: {}",
                    results.len(),
                    results[0].rank,
                    results[0].visits
                );
            }
            for entry in results {
                println!("{}", entry.path);
            }
        }
    }

    Ok(())
}

fn handle_bookmark(db: &mut Database, action: BookmarkAction) -> Result<()> {
    match action {
        BookmarkAction::Add { name, path } => {
            let target_path = match path {
                Some(p) => shellexpand::tilde(&p).to_string(),
                None => env::current_dir()?.to_string_lossy().to_string(),
            };

            if !std::path::Path::new(&target_path).exists() {
                eprintln!(
                    "{}: Path does not exist: {}",
                    "Error".red().bold(),
                    target_path
                );
                std::process::exit(1);
            }

            db.add_bookmark(&name, &target_path)?;
            println!(
                "{}: Bookmark '{}' created for {}",
                "Success".green().bold(),
                name.bright_yellow(),
                target_path.bright_blue()
            );
        }
        BookmarkAction::Remove { name } => {
            if db.remove_bookmark(&name)? {
                println!(
                    "{}: Bookmark '{}' removed",
                    "Success".green().bold(),
                    name.bright_yellow()
                );
            } else {
                eprintln!(
                    "{}: Bookmark '{}' not found",
                    "Error".red().bold(),
                    name.bright_yellow()
                );
                std::process::exit(1);
            }
        }
        BookmarkAction::List => {
            let bookmarks = db.get_bookmarks()?;
            if bookmarks.is_empty() {
                println!("No bookmarks found.");
            } else {
                println!("{}", "Bookmarks:".bright_green().bold());
                for bookmark in bookmarks {
                    println!(
                        "  {} -> {}",
                        bookmark.name.bright_yellow(),
                        bookmark.path.bright_blue()
                    );
                }
            }
        }
        BookmarkAction::Get { name } => {
            if let Some(path) = db.get_bookmark(&name)? {
                print!("{}", path);
            }
        }
    }
    Ok(())
}

fn handle_remove(db: &mut Database, raw_path: &str) -> Result<()> {
    let expanded = shellexpand::tilde(raw_path).to_string();

    // Paths are recorded as typed, so fall back to the canonical form.
    let removed = if db.remove(&expanded)? {
        true
    } else {
        match std::fs::canonicalize(&expanded) {
            Ok(canonical) => db.remove(&canonical.to_string_lossy())?,
            Err(_) => false,
        }
    };

    if removed {
        println!(
            "{}: Removed '{}' from database",
            "Success".green().bold(),
            expanded.bright_blue()
        );
    } else {
        eprintln!(
            "{}: Path '{}' not found in database",
            "Error".red().bold(),
            expanded.bright_blue()
        );
        std::process::exit(1);
    }

    Ok(())
}

fn handle_import(db: &mut Database, from: &str, custom_path: Option<&str>) -> Result<()> {
    use chrono::{DateTime, TimeZone, Utc};

    let source = from.to_lowercase();
    let content = match (source.as_str(), custom_path) {
        ("z", Some(p)) | ("autojump", Some(p)) | ("zoxide", Some(p)) => {
            let expanded = shellexpand::tilde(p).to_string();
            std::fs::read_to_string(&expanded)?
        }
        ("z", None) => {
            let home =
                dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Failed to find home directory"))?;
            let path = home.join(".z");
            std::fs::read_to_string(&path)?
        }
        ("autojump", None) => {
            let data_dir =
                dirs::data_dir().ok_or_else(|| anyhow::anyhow!("Failed to find data directory"))?;
            let path = data_dir.join("autojump/autojump.txt");
            std::fs::read_to_string(&path)?
        }
        ("zoxide", None) => {
            let output = std::process::Command::new("zoxide")
                .args(["query", "-ls"])
                .output()?;
            if !output.status.success() {
                anyhow::bail!("Failed to run 'zoxide query -ls'");
            }
            String::from_utf8_lossy(&output.stdout).to_string()
        }
        _ => {
            eprintln!(
                "{}: Unsupported import source '{}'. Supported: z, zoxide, autojump",
                "Error".red().bold(),
                from
            );
            std::process::exit(1);
        }
    };

    let now = Utc::now();
    let mut parsed: Vec<(String, u32, DateTime<Utc>)> = Vec::new();

    match source.as_str() {
        "z" => {
            for line in content.lines() {
                let mut parts = line.split('|');
                if let (Some(path), Some(rank), Some(timestamp)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    let path = path.trim().to_string();
                    let rank: f64 = rank.trim().parse().unwrap_or(1.0);
                    let timestamp: i64 = timestamp.trim().parse().unwrap_or(now.timestamp());
                    let last_access = Utc.timestamp_opt(timestamp, 0).single().unwrap_or(now);
                    parsed.push((path, (rank.round() as u32).max(1), last_access));
                }
            }
        }
        "autojump" => {
            for line in content.lines() {
                let mut parts = line.splitn(2, '\t');
                if let (Some(weight_str), Some(path)) = (parts.next(), parts.next()) {
                    let weight: f64 = weight_str.trim().parse().unwrap_or(1.0);
                    parsed.push((path.trim().to_string(), (weight.round() as u32).max(1), now));
                }
            }
        }
        "zoxide" => {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some((score_str, path)) = trimmed.split_once(char::is_whitespace) {
                    let score: f64 = score_str.trim().parse().unwrap_or(1.0);
                    parsed.push((path.trim().to_string(), (score.round() as u32).max(1), now));
                }
            }
        }
        _ => {}
    }

    let imported = db.import_entries(&parsed)?;
    println!(
        "{}: Imported {} valid directories from {}",
        "✓".green().bold(),
        imported.to_string().bright_cyan(),
        from.bright_yellow()
    );

    Ok(())
}

fn handle_doctor(db: &Database, config: &Config) -> Result<()> {
    println!("{}", "🩺 xneo Doctor".bright_green().bold());
    println!("──────────────────────────────");

    // 1. Config check
    if let Some(config_dir) = dirs::config_dir() {
        let config_path = config_dir.join("xneo").join("config.json");
        if config_path.exists() {
            println!(
                "{} Config file: {}",
                "✓".green().bold(),
                config_path.display().to_string().bright_blue()
            );
        } else {
            println!(
                "{} Config file not found (will use defaults): {}",
                "⚠".yellow().bold(),
                config_path.display()
            );
        }
    }
    println!(
        "  Ignored patterns: {}, Update threshold: {}h",
        config.ignored_patterns.len().to_string().bright_cyan(),
        config.update_threshold_hours.to_string().bright_cyan()
    );

    // 2. Database check
    if let Some(data_dir) = dirs::data_dir() {
        let db_path = data_dir.join("xneo").join("db.sqlite");
        let stats = db.get_stats()?;
        let bookmarks = db.get_bookmarks()?;
        println!(
            "{} Database: {} ({} dirs, {} bookmarks)",
            "✓".green().bold(),
            db_path.display().to_string().bright_blue(),
            stats.total_entries.to_string().bright_cyan(),
            bookmarks.len().to_string().bright_cyan()
        );
    }

    // 3. fzf check
    match std::process::Command::new("fzf").arg("--version").output() {
        Ok(out) if out.status.success() => {
            let ver = String::from_utf8_lossy(&out.stdout);
            println!(
                "{} fzf installed: {}",
                "✓".green().bold(),
                ver.trim().bright_cyan()
            );
        }
        _ => {
            println!(
                "{} fzf not found in PATH (interactive selection and 'xi' require fzf)",
                "⚠".yellow().bold()
            );
        }
    }

    // 4. Shell check
    let shell_env = env::var("SHELL").unwrap_or_default();
    let shell_name = std::path::Path::new(&shell_env)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown");
    let supported = matches!(shell_name, "fish" | "bash" | "zsh" | "pwsh" | "powershell");
    if supported {
        println!(
            "{} Detected shell: {} (init via `xneo init {}`)",
            "✓".green().bold(),
            shell_name.bright_cyan(),
            shell_name
        );
    } else {
        println!(
            "{} Detected shell: {} (supported: fish, bash, zsh, powershell)",
            "ℹ".blue().bold(),
            shell_name
        );
    }

    Ok(())
}

fn handle_stats(db: &Database) -> Result<()> {
    let stats = db.get_stats()?;

    println!("{}", "📊 xneo Statistics".bright_green().bold());
    println!("──────────────────────────────");
    println!(
        "Total directories: {}",
        stats.total_entries.to_string().bright_cyan()
    );
    println!(
        "Total visits: {}",
        stats.total_visits.to_string().bright_cyan()
    );

    if !stats.most_visited.is_empty() {
        println!("\n{}", "🔥 Most Visited:".bright_yellow().bold());
        for (i, entry) in stats.most_visited.iter().enumerate() {
            println!(
                "  {}. {} ({} visits)",
                (i + 1).to_string().bright_white(),
                entry.path.bright_blue(),
                entry.visits.to_string().bright_green()
            );
        }
    }

    if !stats.recently_visited.is_empty() {
        println!("\n{}", "⏰ Recently Visited:".bright_yellow().bold());
        for (i, entry) in stats.recently_visited.iter().enumerate() {
            let time_ago = format_time_ago(&entry.last_access);
            println!(
                "  {}. {} ({})",
                (i + 1).to_string().bright_white(),
                entry.path.bright_blue(),
                time_ago.bright_green()
            );
        }
    }

    let bookmarks = db.get_bookmarks()?;
    if !bookmarks.is_empty() {
        println!("\n{}", "🔖 Bookmarks:".bright_yellow().bold());
        for bookmark in bookmarks.iter().take(5) {
            println!(
                "  {} -> {}",
                bookmark.name.bright_yellow(),
                bookmark.path.bright_blue()
            );
        }
        if bookmarks.len() > 5 {
            println!(
                "  ... and {} more",
                (bookmarks.len() - 5).to_string().bright_cyan()
            );
        }
    }

    Ok(())
}

fn format_time_ago(datetime: &chrono::DateTime<chrono::Utc>) -> String {
    let now = chrono::Utc::now();
    let duration = now.signed_duration_since(*datetime);

    if duration.num_days() > 0 {
        format!("{} days ago", duration.num_days())
    } else if duration.num_hours() > 0 {
        format!("{} hours ago", duration.num_hours())
    } else if duration.num_minutes() > 0 {
        format!("{} minutes ago", duration.num_minutes())
    } else {
        "just now".to_string()
    }
}

fn handle_clean(db: &mut Database, yes: bool) -> Result<()> {
    use indicatif::{ProgressBar, ProgressStyle};

    println!("{}", "🔍 Scanning for stale entries...".bright_blue());

    let pb = ProgressBar::new_spinner();
    pb.set_style(
        ProgressStyle::default_spinner()
            .template("{spinner:.green} {msg}")
            .unwrap(),
    );
    pb.set_message("Checking directories...");

    let stale_entries = db.find_stale()?;
    pb.finish_and_clear();

    if stale_entries.is_empty() {
        println!(
            "{}: Database is clean. No stale entries found.",
            "✓".green().bold()
        );
        return Ok(());
    }

    println!(
        "{}: Found {} stale entries:",
        "⚠".yellow().bold(),
        stale_entries.len().to_string().bright_red()
    );

    for (i, entry) in stale_entries.iter().enumerate() {
        if i < 10 {
            println!("  - {}", entry.bright_red());
        } else if i == 10 {
            println!(
                "  ... and {} more",
                (stale_entries.len() - 10).to_string().bright_cyan()
            );
            break;
        }
    }

    let mut confirmed = yes;
    if !confirmed {
        print!("\n{} [y/N] ", "Do you want to remove them?".bright_yellow());
        io::stdout().flush()?;
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        confirmed = input.trim().eq_ignore_ascii_case("y");
    }

    if confirmed {
        let pb = ProgressBar::new(stale_entries.len() as u64);
        pb.set_style(
            ProgressStyle::default_bar()
                .template("{bar:40.cyan/blue} {pos:>7}/{len:7} {msg}")
                .unwrap(),
        );
        pb.set_message("Cleaning...");

        let cleaned_count = db.purge(&stale_entries)?;
        pb.finish_with_message("Done!");

        println!(
            "\n{}: Successfully removed {} stale entries.",
            "✓".green().bold(),
            cleaned_count.to_string().bright_green()
        );
    } else {
        println!("\n{}: No changes were made.", "ℹ".blue().bold());
    }

    Ok(())
}

fn handle_config(config: &Config, action: Option<ConfigAction>) -> Result<()> {
    match action {
        Some(ConfigAction::Show) | None => {
            println!("{}", "🔧 xneo Configuration".bright_green().bold());
            println!("──────────────────────────────");
            println!(
                "Max entries: {}",
                config.max_entries.to_string().bright_cyan()
            );
            println!(
                "Update threshold: {} hours",
                config.update_threshold_hours.to_string().bright_cyan()
            );
            println!(
                "Fuzzy matching: {}",
                if config.enable_fuzzy_matching {
                    "enabled".green()
                } else {
                    "disabled".red()
                }
            );
            println!(
                "Show stats on query: {}",
                if config.show_stats_on_query {
                    "enabled".green()
                } else {
                    "disabled".red()
                }
            );
            println!(
                "Auto clean on startup: {}",
                if config.auto_clean_on_startup {
                    "enabled".green()
                } else {
                    "disabled".red()
                }
            );
            println!("FZF options: {}", config.fzf_options.bright_blue());

            if !config.ignored_patterns.is_empty() {
                println!("\n{}", "🚫 Ignored patterns:".bright_yellow().bold());
                for pattern in &config.ignored_patterns {
                    println!("  - {}", pattern.bright_red());
                }
            }
        }
        Some(ConfigAction::Edit) => {
            let config_path = dirs::config_dir()
                .ok_or_else(|| anyhow::anyhow!("Failed to find user's config directory"))?
                .join("xneo")
                .join("config.json");

            println!(
                "Opening config file: {}",
                config_path.display().to_string().bright_blue()
            );

            // Prefer the user's editor, then common fallbacks.
            let candidates: Vec<String> = ["VISUAL", "EDITOR"]
                .iter()
                .filter_map(|var| env::var(var).ok())
                .filter(|value| !value.trim().is_empty())
                .chain(["code", "vim", "nano", "vi", "emacs", "notepad"].map(String::from))
                .collect();

            let opened = candidates.iter().any(|editor| {
                std::process::Command::new(editor)
                    .arg(&config_path)
                    .status()
                    .is_ok_and(|status| status.success())
            });

            if !opened {
                println!("{}: Could not find a suitable editor", "Error".red().bold());
                println!("Please edit the file manually: {}", config_path.display());
            }
        }
        Some(ConfigAction::Reset) => {
            let new_config = Config::default();
            new_config.save()?;
            println!("{}: Configuration reset to defaults", "✓".green().bold());
        }
        // New: handle get command
        Some(ConfigAction::Get { key }) => match key.as_str() {
            "fzf_options" => print!("{}", config.fzf_options),
            _ => {
                eprintln!("{}: Unknown config key: {}", "Error".red().bold(), key);
                std::process::exit(1);
            }
        },
    }
    Ok(())
}
