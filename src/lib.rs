//! # xneo
//!
//! A smarter `cd` command with memory and intelligence.
//!
//! xneo learns from your directory navigation patterns and provides:
//! - Intelligent directory jumping with frecency algorithm
//! - Bookmark management
//! - Context-aware ancestor matching
//! - Fuzzy matching support
//! - Cross-shell compatibility (Fish, Bash, Zsh, PowerShell)
//!
//! ## Quick Start
//!
//! ```bash
//! # Install shell integration
//! xneo init fish >> ~/.config/fish/config.fish
//!
//! # Use the enhanced cd command
//! x project    # Jump to any directory containing "project"
//! x src        # Smart jump to src directory
//! xb add work  # Bookmark current directory as "work"
//! x work       # Jump to work bookmark
//! ```

pub mod config;
pub mod db;
pub mod shell;

pub use config::Config;
pub use db::{Bookmark, Database, DirEntry, Stats};

/// Version information
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const NAME: &str = env!("CARGO_PKG_NAME");
pub const DESCRIPTION: &str = env!("CARGO_PKG_DESCRIPTION");

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// `XDG_DATA_HOME` is process-global, so tests that repoint it at their own
    /// temp directory must not run concurrently.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn lock_env() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Opens the database inside `dir` by pointing `XDG_DATA_HOME` at it.
    fn database_in(dir: &TestTempDir) -> anyhow::Result<Database> {
        std::env::set_var("XDG_DATA_HOME", dir.path());
        Database::new(Config::default())
    }

    /// Self-cleaning temporary directory, so tests need no extra dev-dependency.
    struct TestTempDir {
        dir: PathBuf,
    }

    impl TestTempDir {
        fn new() -> anyhow::Result<Self> {
            let unique = format!(
                "xneo_test_{}_{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
            );
            let dir = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&dir)?;
            Ok(Self { dir })
        }

        fn path(&self) -> &Path {
            &self.dir
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn test_config_default() {
        let config = Config::default();
        assert_eq!(config.max_entries, 1000);
        assert!(config.enable_fuzzy_matching);
        assert!(!config.ignored_patterns.is_empty());
    }

    #[test]
    fn test_database_operations() -> anyhow::Result<()> {
        let _guard = lock_env();
        let temp_dir = TestTempDir::new()?;
        let mut db = database_in(&temp_dir)?;

        // Test adding directories
        let test_path = "/tmp/test/project";
        db.add(test_path)?;

        // Test querying
        let results = db.query(&["project".to_string()])?;
        assert!(!results.is_empty());
        assert_eq!(results[0].path, test_path);

        // Test bookmarks
        db.add_bookmark("test", test_path)?;
        let bookmark_path = db.get_bookmark("test")?;
        assert_eq!(bookmark_path, Some(test_path.to_string()));

        // Test stats
        let stats = db.get_stats()?;
        assert!(stats.total_entries > 0);

        Ok(())
    }

    #[test]
    fn test_ignored_patterns() {
        let config = Config::default();

        // Should ignore common build/cache directories
        assert!(config.is_ignored("/project/node_modules/package"));
        assert!(config.is_ignored("/project/.git/hooks"));
        assert!(config.is_ignored("/rust/project/target/debug"));

        // Should not ignore regular directories
        assert!(!config.is_ignored("/home/user/projects"));
        assert!(!config.is_ignored("/usr/local/bin"));
    }

    #[test]
    fn test_shell_scripts_exist() {
        // Fish/PowerShell declare functions, bash/zsh use the `name() {` form.
        let scripts = [
            ("fish", shell::FISH_INIT_SCRIPT, "function x", "function xi"),
            ("bash", shell::BASH_INIT_SCRIPT, "x() {", "xi() {"),
            ("zsh", shell::ZSH_INIT_SCRIPT, "x() {", "xi() {"),
            (
                "powershell",
                shell::POWERSHELL_INIT_SCRIPT,
                "function x",
                "function xi",
            ),
        ];

        for (name, script, x_def, xi_def) in scripts {
            assert!(!script.is_empty(), "{name} init script is empty");
            assert!(script.contains(x_def), "{name} script must define `x`");
            assert!(script.contains(xi_def), "{name} script must define `xi`");
        }
    }

    #[test]
    fn test_multi_keyword_remove_and_import() -> anyhow::Result<()> {
        let _guard = lock_env();
        let temp_dir = TestTempDir::new()?;
        let mut db = database_in(&temp_dir)?;

        let existing_dir = temp_dir
            .path()
            .join("work")
            .join("proj")
            .join("src")
            .join("api");
        std::fs::create_dir_all(&existing_dir)?;
        let existing_str = existing_dir.to_string_lossy().to_string();

        db.import_entries(&[(existing_str.clone(), 5, chrono::Utc::now())])?;

        // Multi-keyword ordered segment query
        let results = db.query(&["work".to_string(), "api".to_string()])?;
        assert!(!results.is_empty());
        assert_eq!(results[0].path, existing_str);

        // list_all
        let all = db.list_all()?;
        assert!(all.iter().any(|e| e.path == existing_str));

        // remove
        assert!(db.remove(&existing_str)?);
        assert!(!db.remove(&existing_str)?);

        Ok(())
    }

    /// Regression: matching a directory by name used to return any tracked path
    /// that merely *started with* it, so `proj` could land in `proj2` or in a
    /// deep child picked by visit count instead of the shallowest one.
    #[test]
    fn test_named_directory_match_is_not_a_prefix_match() -> anyhow::Result<()> {
        let _guard = lock_env();
        let temp_dir = TestTempDir::new()?;
        let mut db = database_in(&temp_dir)?;

        let root = temp_dir.path().join("work");
        let sibling = root.join("proj2");
        let src = root.join("proj").join("src");
        let api = src.join("api");
        for dir in [&sibling, &src, &api] {
            std::fs::create_dir_all(dir)?;
        }

        let now = chrono::Utc::now();
        db.import_entries(&[
            // The sibling has the most visits, the deep child the next most.
            (sibling.to_string_lossy().into_owned(), 10, now),
            (api.to_string_lossy().into_owned(), 5, now),
            (src.to_string_lossy().into_owned(), 1, now),
        ])?;

        let results = db.query(&["proj".to_string()])?;
        assert_eq!(results.len(), 1, "expected a single match: {results:?}");
        assert_eq!(results[0].path, src.to_string_lossy());

        Ok(())
    }

    #[test]
    fn test_paths_are_normalised_before_storage() -> anyhow::Result<()> {
        let _guard = lock_env();
        let temp_dir = TestTempDir::new()?;
        let mut db = database_in(&temp_dir)?;

        let dir = temp_dir.path().join("work").join("proj");
        std::fs::create_dir_all(&dir)?;
        let clean = dir.to_string_lossy().to_string();

        db.add(&format!("{clean}/"))?;
        db.add(&format!("{clean}/./"))?;
        db.add(&format!(
            "{}//work/../work/proj",
            temp_dir.path().to_string_lossy()
        ))?;

        let entries: Vec<_> = db
            .list_all()?
            .into_iter()
            .filter(|entry| entry.path == clean)
            .collect();

        assert_eq!(entries.len(), 1, "variants of one path must collapse");
        assert_eq!(entries[0].visits, 3);

        Ok(())
    }

    /// A database created before schema versioning existed must be upgraded in
    /// place, keeping its rows, and stamped with the current version.
    #[test]
    fn test_legacy_database_is_migrated() -> anyhow::Result<()> {
        let _guard = lock_env();
        let temp_dir = TestTempDir::new()?;
        let db_dir = temp_dir.path().join("xneo");
        std::fs::create_dir_all(&db_dir)?;
        let db_path = db_dir.join("db.sqlite");

        {
            let conn = rusqlite::Connection::open(&db_path)?;
            conn.execute_batch(
                "CREATE TABLE dirs (
                    path TEXT PRIMARY KEY,
                    last_access INTEGER NOT NULL,
                    visits_total INTEGER NOT NULL
                );
                CREATE TABLE bookmarks (name TEXT PRIMARY KEY, path TEXT NOT NULL);
                INSERT INTO dirs (path, last_access, visits_total)
                    VALUES ('/legacy/kept', 1700000000, 4);",
            )?;

            let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            assert_eq!(version, 0, "pre-versioning database expected");
        }

        std::env::set_var("XDG_DATA_HOME", temp_dir.path());
        let db = Database::new(Config::default())?;

        assert!(
            db.list_all()?.iter().any(|e| e.path == "/legacy/kept"),
            "existing rows must survive the migration"
        );

        let conn = rusqlite::Connection::open(&db_path)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        assert_eq!(version, Database::SCHEMA_VERSION);

        Ok(())
    }
}
