use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use rusqlite::{params, Connection};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::Config;

#[derive(Debug, Clone)]
pub struct DirEntry {
    pub path: String,
    pub last_access: DateTime<Utc>,
    pub visits: u32,
    pub rank: f64,
}

#[derive(Debug)]
pub struct Bookmark {
    pub name: String,
    pub path: String,
}

#[derive(Debug)]
pub struct Stats {
    pub total_entries: u32,
    pub total_visits: u32,
    pub most_visited: Vec<DirEntry>,
    pub recently_visited: Vec<DirEntry>,
}

pub struct Database {
    conn: Connection,
    config: Config,
}

/// Lexically normalises a path without touching the filesystem: collapses
/// repeated separators and `.`, and resolves `..` the way `cd` does. Symlinks
/// are deliberately left alone, so a directory keeps the name the user sees.
fn normalize_path(path: &str) -> String {
    let mut normalized = std::path::PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            std::path::Component::CurDir => {}
            // `pop` is a no-op at the root, so `/..` stays `/`.
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized.to_string_lossy().into_owned()
}

impl Database {
    /// Bump this when the schema changes, then add the matching step to
    /// [`Database::migrate`].
    pub(crate) const SCHEMA_VERSION: i64 = 1;

    #[allow(dead_code)]
    pub fn new(config: Config) -> Result<Self> {
        Self::new_with_options(config, true)
    }

    pub fn new_with_options(config: Config, run_auto_clean: bool) -> Result<Self> {
        Self::open_at(Self::default_path()?, config, run_auto_clean)
    }

    /// Where the database lives for the current user.
    pub fn default_path() -> Result<PathBuf> {
        Ok(dirs::data_dir()
            .context("Failed to find user's data directory")?
            .join("xneo/db.sqlite"))
    }

    /// Opens (creating and migrating as needed) the database at an explicit
    /// path. Tests use this so they never touch the user's real database —
    /// `dirs::data_dir()` ignores `XDG_DATA_HOME` on macOS and Windows.
    pub fn open_at(
        db_path: impl AsRef<Path>,
        config: Config,
        run_auto_clean: bool,
    ) -> Result<Self> {
        let db_path = db_path.as_ref();

        if let Some(parent_dir) = db_path.parent() {
            std::fs::create_dir_all(parent_dir).with_context(|| {
                format!("Failed to create database directory at {:?}", parent_dir)
            })?;
        }

        let conn = Connection::open(db_path)
            .with_context(|| format!("Failed to open or create database at {:?}", db_path))?;

        // Every prompt in every open terminal fires an `xneo add`, so writes
        // collide; the default 200ms timeout drops records under load.
        conn.busy_timeout(Duration::from_millis(3000))?;
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");

        Self::migrate(&conn)?;

        let mut db = Database { conn, config };

        // Auto-clean stale entries on startup when enabled
        if run_auto_clean && db.config.auto_clean_on_startup {
            let _ = db.auto_clean();
        }

        Ok(db)
    }

    /// Brings an existing database up to [`Database::SCHEMA_VERSION`].
    /// `PRAGMA user_version` is only raised once the step has succeeded, so a
    /// failed migration is retried on the next run instead of being skipped.
    fn migrate(conn: &Connection) -> Result<()> {
        let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if current >= Self::SCHEMA_VERSION {
            return Ok(());
        }

        // v0 -> v1: the initial schema. `IF NOT EXISTS` also picks up databases
        // created before versioning existed.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS dirs (
                path         TEXT PRIMARY KEY,
                last_access  INTEGER NOT NULL,
                visits_total INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS bookmarks (
                name TEXT PRIMARY KEY,
                path TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_dirs_visits ON dirs(visits_total DESC);
            CREATE INDEX IF NOT EXISTS idx_dirs_access ON dirs(last_access DESC);",
        )?;

        conn.pragma_update(None, "user_version", Self::SCHEMA_VERSION)?;
        Ok(())
    }

    pub fn add(&mut self, path: &str) -> Result<()> {
        let path = normalize_path(path);

        // Check if this path should be ignored
        if self.config.is_ignored(&path) {
            return Ok(());
        }

        let now = Utc::now();
        self.conn.execute(
            "INSERT INTO dirs (path, last_access, visits_total) VALUES (?1, ?2, 1)
             ON CONFLICT(path) DO UPDATE SET
                last_access = excluded.last_access,
                visits_total = visits_total + 1",
            params![path, now],
        )?;

        // If the number of entries exceeds the limit, delete the oldest entries
        self.maintain_size_limit()?;

        Ok(())
    }

    pub fn query(&self, keywords: &[String]) -> Result<Vec<DirEntry>> {
        if keywords.is_empty() {
            return Ok(Vec::new());
        }

        // Get all entries
        let mut stmt = self.conn.prepare(
            "SELECT path, last_access, visits_total FROM dirs ORDER BY visits_total DESC",
        )?;

        let now = Utc::now();
        let all_entries: Vec<DirEntry> = stmt
            .query_map([], |row| {
                let path: String = row.get(0)?;
                let last_access: DateTime<Utc> = row.get(1)?;
                let visits: u32 = row.get(2)?;
                let rank = self.calculate_rank(visits, &last_access, &now);

                Ok(DirEntry {
                    path,
                    last_access,
                    visits,
                    rank,
                })
            })?
            .filter_map(Result::ok)
            .collect();

        let keyword = keywords.join(" ");
        let mut matches = Vec::new();

        // 1. Exact match (full path, trailing segment, or joined path segments).
        // Windows paths use `\\`, so both separators are accepted there.
        let separators: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
        let suffixes = |segment: &str| -> Vec<String> {
            separators
                .iter()
                .map(|separator| format!("{separator}{segment}"))
                .collect()
        };
        let keyword_suffixes = suffixes(&keyword);
        let joined_suffixes = suffixes(&keywords.join("/"));
        for entry in &all_entries {
            let is_exact = entry.path == keyword
                || keyword_suffixes
                    .iter()
                    .any(|suffix| entry.path.ends_with(suffix.as_str()))
                || (keywords.len() > 1
                    && joined_suffixes
                        .iter()
                        .any(|suffix| entry.path.ends_with(suffix.as_str())));
            if is_exact {
                matches.push(entry.clone());
            }
        }

        if !matches.is_empty() {
            matches.sort_by(|a, b| b.rank.total_cmp(&a.rank));
            return Ok(matches);
        }

        // 2. Exact directory name / ordered segment match
        if keywords.len() == 1 {
            let mut dir_matches = HashSet::new();
            for entry in &all_entries {
                for ancestor in Path::new(&entry.path).ancestors() {
                    if let Some(dir_name) = ancestor.file_name().and_then(|s| s.to_str()) {
                        if dir_name == keyword {
                            if let Some(ancestor_str) = ancestor.to_str() {
                                dir_matches.insert(ancestor_str.to_string());
                            }
                        }
                    }
                }
            }

            for ancestor_path in dir_matches {
                // Prefer the directory itself, otherwise the shallowest tracked
                // directory below it. `strip_prefix` compares whole components,
                // so `/proj2` is not treated as living inside `/proj`.
                let best = all_entries
                    .iter()
                    .filter(|entry| {
                        entry.path == ancestor_path
                            || Path::new(&entry.path)
                                .strip_prefix(&ancestor_path)
                                .is_ok_and(|rest| !rest.as_os_str().is_empty())
                    })
                    .min_by_key(|entry| entry.path.len());

                if let Some(entry) = best {
                    matches.push(entry.clone());
                }
            }
        } else {
            let lower_keywords: Vec<String> = keywords.iter().map(|k| k.to_lowercase()).collect();
            for entry in &all_entries {
                if Self::matches_segments_in_order(&entry.path, &lower_keywords) {
                    matches.push(entry.clone());
                }
            }
        }

        if !matches.is_empty() {
            matches.sort_by(|a, b| b.rank.total_cmp(&a.rank));
            return Ok(matches);
        }

        // 3. Fuzzy match (if enabled)
        if self.config.enable_fuzzy_matching {
            let matcher = SkimMatcherV2::default();
            let mut fuzzy_matches = Vec::new();

            for entry in &all_entries {
                // Every keyword must match; scores are summed so multi-keyword
                // queries rank by overall closeness rather than one word.
                let mut total_score: i64 = 0;
                let mut all_matched = true;
                for kw in keywords {
                    match matcher.fuzzy_match(&entry.path, kw) {
                        Some(score) => total_score += score,
                        None => {
                            all_matched = false;
                            break;
                        }
                    }
                }
                if all_matched {
                    let combined_score = (total_score as f64) * entry.rank;
                    fuzzy_matches.push((entry.clone(), combined_score));
                }
            }

            fuzzy_matches.sort_by(|a, b| b.1.total_cmp(&a.1));
            matches = fuzzy_matches.into_iter().map(|(entry, _)| entry).collect();
        }

        // 4. Ordered substring match (as a fallback)
        if matches.is_empty() {
            let lower_keywords: Vec<String> = keywords.iter().map(|k| k.to_lowercase()).collect();
            for entry in &all_entries {
                let lower_path = entry.path.to_lowercase();
                let mut search_from = 0;
                let mut all_found = true;
                for kw in &lower_keywords {
                    if let Some(pos) = lower_path[search_from..].find(kw.as_str()) {
                        search_from += pos + kw.len();
                    } else {
                        all_found = false;
                        break;
                    }
                }
                if all_found {
                    matches.push(entry.clone());
                }
            }
            matches.sort_by(|a, b| b.rank.total_cmp(&a.rank));
        }

        Ok(matches.into_iter().take(20).collect()) // Limit the number of results
    }

    fn matches_segments_in_order(path: &str, lower_keywords: &[String]) -> bool {
        let components: Vec<String> = Path::new(path)
            .components()
            .filter_map(|c| c.as_os_str().to_str().map(|s| s.to_lowercase()))
            .collect();

        // Each keyword must match a component at or after the previous match.
        let mut remaining = components.iter();
        lower_keywords
            .iter()
            .all(|kw| remaining.any(|component| component.contains(kw.as_str())))
    }

    pub fn list_all(&self) -> Result<Vec<DirEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT path, last_access, visits_total FROM dirs ORDER BY visits_total DESC",
        )?;

        let now = Utc::now();
        let mut entries: Vec<DirEntry> = stmt
            .query_map([], |row| {
                let path: String = row.get(0)?;
                let last_access: DateTime<Utc> = row.get(1)?;
                let visits: u32 = row.get(2)?;
                let rank = self.calculate_rank(visits, &last_access, &now);

                Ok(DirEntry {
                    path,
                    last_access,
                    visits,
                    rank,
                })
            })?
            .filter_map(Result::ok)
            .collect();

        entries.sort_by(|a, b| b.rank.total_cmp(&a.rank));
        Ok(entries)
    }

    pub fn remove(&mut self, path: &str) -> Result<bool> {
        let path = normalize_path(path);
        let changes = self
            .conn
            .execute("DELETE FROM dirs WHERE path = ?1", params![path])?;
        Ok(changes > 0)
    }

    pub fn import_entries(&mut self, entries: &[(String, u32, DateTime<Utc>)]) -> Result<usize> {
        if entries.is_empty() {
            return Ok(0);
        }

        let tx = self.conn.transaction()?;
        let mut imported = 0;

        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO dirs (path, last_access, visits_total) VALUES (?1, ?2, ?3)
                 ON CONFLICT(path) DO UPDATE SET
                    last_access = MAX(last_access, excluded.last_access),
                    visits_total = visits_total + excluded.visits_total",
            )?;

            for (path, visits, last_access) in entries {
                let path = normalize_path(path);
                if self.config.is_ignored(&path) || !Path::new(&path).is_dir() {
                    continue;
                }
                let visits_val = (*visits).max(1);
                stmt.execute(params![path, last_access, visits_val])?;
                imported += 1;
            }
        }

        tx.commit()?;
        self.maintain_size_limit()?;
        Ok(imported)
    }

    fn calculate_rank(&self, visits: u32, last_access: &DateTime<Utc>, now: &DateTime<Utc>) -> f64 {
        let age_in_hours = ((now.timestamp() - last_access.timestamp()) as f64 / 3600.0).max(0.0);
        let frequency_score = (visits as f64).ln() + 1.0; // Log-scale visit count
        let half_life = self.config.update_threshold_hours.max(1) as f64; // Hours; never 0 (avoids NaN)
        let recency_score = half_life / (age_in_hours + half_life); // Half-life time decay

        frequency_score * 0.7 + recency_score * 0.3
    }

    pub fn find_stale(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT path FROM dirs")?;
        let paths = stmt
            .query_map([], |row| row.get(0))?
            .filter_map(Result::ok)
            .collect::<Vec<String>>();

        let mut stale_paths = Vec::new();
        for path_str in paths {
            if !Path::new(&path_str).exists() {
                stale_paths.push(path_str);
            }
        }

        Ok(stale_paths)
    }

    pub fn purge(&mut self, paths_to_delete: &[String]) -> Result<usize> {
        if paths_to_delete.is_empty() {
            return Ok(0);
        }

        let tx = self.conn.transaction()?;
        let mut deleted_count = 0;

        {
            let mut stmt = tx.prepare_cached("DELETE FROM dirs WHERE path = ?")?;
            for path in paths_to_delete {
                let changed_rows = stmt.execute(params![path])?;
                deleted_count += changed_rows;
            }
        }

        tx.commit()?;
        Ok(deleted_count)
    }

    fn maintain_size_limit(&mut self) -> Result<()> {
        let count: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM dirs", [], |row| row.get(0))?;

        if count > self.config.max_entries as u32 {
            let excess = count - self.config.max_entries as u32;
            self.conn.execute(
                "DELETE FROM dirs WHERE path IN (
                    SELECT path FROM dirs 
                    ORDER BY last_access ASC 
                    LIMIT ?1
                )",
                params![excess],
            )?;
        }

        Ok(())
    }

    fn auto_clean(&mut self) -> Result<usize> {
        let stale_paths = self.find_stale()?;
        self.purge(&stale_paths)
    }

    // Bookmark functions
    pub fn add_bookmark(&mut self, name: &str, path: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO bookmarks (name, path) VALUES (?1, ?2)",
            params![name, path],
        )?;
        Ok(())
    }

    pub fn remove_bookmark(&mut self, name: &str) -> Result<bool> {
        let changes = self
            .conn
            .execute("DELETE FROM bookmarks WHERE name = ?1", params![name])?;
        Ok(changes > 0)
    }

    pub fn get_bookmarks(&self) -> Result<Vec<Bookmark>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, path FROM bookmarks ORDER BY name")?;

        let bookmarks = stmt
            .query_map([], |row| {
                Ok(Bookmark {
                    name: row.get(0)?,
                    path: row.get(1)?,
                })
            })?
            .filter_map(Result::ok)
            .collect();

        Ok(bookmarks)
    }

    pub fn get_bookmark(&self, name: &str) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path FROM bookmarks WHERE name = ?1")?;
        let mut rows = stmt.query_map(params![name], |row| row.get(0))?;

        if let Some(row) = rows.next() {
            Ok(Some(row?))
        } else {
            Ok(None)
        }
    }

    // Statistics functions
    pub fn get_stats(&self) -> Result<Stats> {
        let total_entries: u32 = self
            .conn
            .query_row("SELECT COUNT(*) FROM dirs", [], |row| row.get(0))?;

        let total_visits: u32 = self.conn.query_row(
            "SELECT COALESCE(SUM(visits_total), 0) FROM dirs",
            [],
            |row| row.get(0),
        )?;

        // Most visited directories
        let mut stmt = self.conn.prepare(
            "SELECT path, last_access, visits_total FROM dirs 
             ORDER BY visits_total DESC LIMIT 10",
        )?;

        let most_visited = stmt
            .query_map([], |row| {
                let path: String = row.get(0)?;
                let last_access: DateTime<Utc> = row.get(1)?;
                let visits: u32 = row.get(2)?;
                let rank = self.calculate_rank(visits, &last_access, &Utc::now());

                Ok(DirEntry {
                    path,
                    last_access,
                    visits,
                    rank,
                })
            })?
            .filter_map(Result::ok)
            .collect();

        // Recently visited directories
        let mut stmt = self.conn.prepare(
            "SELECT path, last_access, visits_total FROM dirs 
             ORDER BY last_access DESC LIMIT 10",
        )?;

        let recently_visited = stmt
            .query_map([], |row| {
                let path: String = row.get(0)?;
                let last_access: DateTime<Utc> = row.get(1)?;
                let visits: u32 = row.get(2)?;
                let rank = self.calculate_rank(visits, &last_access, &Utc::now());

                Ok(DirEntry {
                    path,
                    last_access,
                    visits,
                    rank,
                })
            })?
            .filter_map(Result::ok)
            .collect();

        Ok(Stats {
            total_entries,
            total_visits,
            most_visited,
            recently_visited,
        })
    }
}
