//! Rust-owned SQLite database (REQUIREMENTS.md section 14).
//! One connection behind a mutex (bounded, no pool). Calls are blocking:
//! async callers wrap them in `spawn_blocking`/a worker. Holds no credentials.

use crate::error::{CoreError, CoreResult};
use rusqlite::Connection;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Account id of the unauthenticated guest. Never owns private library rows.
pub const GUEST_ACCOUNT: i64 = 1;

/// Ordered, append-only list of migrations. Index + 1 == schema version.
const MIGRATIONS: &[&str] = &[MIGRATION_1, MIGRATION_2, MIGRATION_3];

pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

pub(crate) const MIGRATION_1: &str = r#"
CREATE TABLE accounts(
  id INTEGER PRIMARY KEY,
  account_key TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL
);
INSERT INTO accounts(id, account_key, created_at) VALUES (1, 'guest', 0);

CREATE TABLE tracks(
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  duration_s INTEGER,
  artist_name TEXT NOT NULL DEFAULT '',
  artist_id TEXT,
  album_id TEXT,
  album_title TEXT,
  cover_url TEXT,
  fetched_at INTEGER NOT NULL
);
CREATE TABLE albums(
  id TEXT PRIMARY KEY,
  playlist_id TEXT,
  title TEXT NOT NULL,
  artist_name TEXT NOT NULL DEFAULT '',
  artist_id TEXT,
  year INTEGER,
  cover_url TEXT,
  fetched_at INTEGER NOT NULL
);
CREATE TABLE artists(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  avatar_url TEXT,
  fetched_at INTEGER NOT NULL
);

-- Which items an account has seen. Local search only returns seen items, so a
-- guest or another account never gets rows cached from someone else's library.
CREATE TABLE seen(
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('t','a','r')),
  item_id TEXT NOT NULL,
  PRIMARY KEY(account_id, kind, item_id)
);

CREATE TABLE playlists(
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  id TEXT NOT NULL,
  title TEXT NOT NULL,
  thumbnail_url TEXT,
  track_count INTEGER,
  owned INTEGER NOT NULL DEFAULT 0,
  in_library INTEGER NOT NULL DEFAULT 1,
  position INTEGER NOT NULL DEFAULT 0,
  fetched_at INTEGER NOT NULL,
  PRIMARY KEY(account_id, id)
);
CREATE TABLE playlist_entries(
  entry_id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id INTEGER NOT NULL,
  playlist_id TEXT NOT NULL,
  position INTEGER NOT NULL,
  track_id TEXT NOT NULL REFERENCES tracks(id),
  remote_set_video_id TEXT,
  FOREIGN KEY(account_id, playlist_id) REFERENCES playlists(account_id, id)
    ON DELETE CASCADE ON UPDATE CASCADE
);
CREATE INDEX ix_playlist_entries ON playlist_entries(account_id, playlist_id, position);

CREATE TABLE liked_tracks(
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  track_id TEXT NOT NULL REFERENCES tracks(id),
  position INTEGER NOT NULL,
  PRIMARY KEY(account_id, track_id)
);
CREATE TABLE saved_albums(
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  album_id TEXT NOT NULL REFERENCES albums(id),
  position INTEGER NOT NULL,
  PRIMARY KEY(account_id, album_id)
);
CREATE TABLE history(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  track_id TEXT NOT NULL REFERENCES tracks(id),
  position INTEGER NOT NULL,
  played_label TEXT,
  source TEXT NOT NULL CHECK(source IN ('remote','local')),
  played_at INTEGER
);
CREATE INDEX ix_history ON history(account_id, position);

-- Device-local, not account-scoped, not synced (section 16.3).
CREATE TABLE search_history(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  query TEXT NOT NULL UNIQUE COLLATE NOCASE
);

-- TTL bookkeeping, stale-refresh guard (epoch) and the live continuation.
CREATE TABLE fetch_state(
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  scope TEXT NOT NULL,
  fetched_at INTEGER NOT NULL DEFAULT 0,
  epoch INTEGER NOT NULL DEFAULT 0,
  continuation TEXT,
  PRIMARY KEY(account_id, scope)
);

CREATE TABLE playback_session(
  slot TEXT PRIMARY KEY,
  state_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE settings(
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#;

pub(crate) const MIGRATION_2: &str = r#"
CREATE TABLE listens(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL UNIQUE,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  track_id TEXT NOT NULL,
  title TEXT NOT NULL,
  artist_name TEXT NOT NULL DEFAULT '',
  artist_id TEXT,
  album_id TEXT,
  album_title TEXT,
  cover_url TEXT,
  started_at INTEGER NOT NULL,
  ended_at INTEGER NOT NULL,
  listened_ms INTEGER NOT NULL CHECK(listened_ms >= 0),
  track_duration_ms INTEGER,
  qualified_play INTEGER NOT NULL CHECK(qualified_play IN (0, 1)),
  skipped INTEGER NOT NULL CHECK(skipped IN (0, 1)),
  end_reason TEXT NOT NULL CHECK(end_reason IN ('active', 'completed', 'skipped', 'stopped', 'shutdown')),
  source_context TEXT,
  timeline_json TEXT
);
CREATE INDEX ix_listens_account_time ON listens(account_id, started_at);
CREATE INDEX ix_listens_account_track ON listens(account_id, track_id);
"#;

/// Phase 7.1 (see docs/migration3-schema.md): saved artists and playlist descriptions. Additive only.
const MIGRATION_3: &str = r#"
CREATE TABLE saved_artists(
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  artist_id TEXT NOT NULL REFERENCES artists(id),
  position INTEGER NOT NULL,
  PRIMARY KEY(account_id, artist_id)
);
ALTER TABLE playlists ADD COLUMN description TEXT;
"#;

pub struct Db {
    conn: Mutex<Connection>,
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Db {
    /// Open (creating if needed) the on-disk database, enable WAL and migrate.
    pub fn open(path: &Path) -> CoreResult<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|_| CoreError::Database("cannot create data directory".into()))?;
        }
        Self::init(Connection::open(path)?, Some(path))
    }

    /// In-memory database (tests). WAL is not applicable to memory databases.
    pub fn open_in_memory() -> CoreResult<Self> {
        Self::init(Connection::open_in_memory()?, None)
    }

    fn init(conn: Connection, path: Option<&Path>) -> CoreResult<Self> {
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        // journal_mode returns a row; it is "memory" for in-memory databases.
        let _mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let mut db = Db { conn: Mutex::new(conn) };
        db.migrate(path)?;
        Ok(db)
    }

    fn migrate(&mut self, path: Option<&Path>) -> CoreResult<()> {
        let conn = self.conn.get_mut().unwrap();
        let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if current > SCHEMA_VERSION {
            return Err(CoreError::Database(
                "database is newer than this build (downgrade refused)".into(),
            ));
        }
        if let Some(db_path) = path {
            if current >= 1 && current < SCHEMA_VERSION {
                backup_before_migration(conn, db_path, current)?;
            }
        }
        for (i, sql) in MIGRATIONS.iter().enumerate() {
            let version = i as i64 + 1;
            if version <= current {
                continue;
            }
            // One transaction per migration; a crash leaves the previous version.
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", version)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Run `f` with the connection. Blocking; keep closures short.
    pub fn with<R>(&self, f: impl FnOnce(&mut Connection) -> CoreResult<R>) -> CoreResult<R> {
        let mut guard = self.conn.lock().map_err(|_| CoreError::Database("lock poisoned".into()))?;
        f(&mut guard)
    }

    pub fn journal_mode(&self) -> CoreResult<String> {
        self.with(|c| Ok(c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?))
    }

    pub fn schema_version(&self) -> CoreResult<i64> {
        self.with(|c| Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?))
    }

    /// Account row for a stable account key; created on first use.
    pub fn ensure_account(&self, key: &str) -> CoreResult<i64> {
        if key.is_empty() {
            return Err(CoreError::InvalidInput("empty account key"));
        }
        self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO accounts(account_key, created_at) VALUES (?1, ?2)",
                (key, now_secs()),
            )?;
            Ok(c.query_row("SELECT id FROM accounts WHERE account_key=?1", [key], |r| r.get(0))?)
        })
    }

    pub fn get_setting(&self, key: &str) -> CoreResult<Option<String>> {
        self.with(|c| {
            Ok(c.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0))
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    e => Err(e),
                })?)
        })
    }

    pub fn set_setting(&self, key: &str, value: &str) -> CoreResult<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                (key, value),
            )?;
            Ok(())
        })
    }

    /// Persist a local playback session blob (queue, position...). Section 15.3:
    /// per device, never synced.
    pub fn save_playback_session(&self, slot: &str, state_json: &str) -> CoreResult<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO playback_session(slot,state_json,updated_at) VALUES(?1,?2,?3)
                 ON CONFLICT(slot) DO UPDATE SET state_json=excluded.state_json,
                 updated_at=excluded.updated_at",
                (slot, state_json, now_secs()),
            )?;
            Ok(())
        })
    }

    pub fn load_playback_session(&self, slot: &str) -> CoreResult<Option<String>> {
        self.with(|c| {
            match c.query_row("SELECT state_json FROM playback_session WHERE slot=?1", [slot], |r| r.get(0)) {
                Ok(v) => Ok(Some(v)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(e.into()),
            }
        })
    }
}


fn validate_sqlite_backup(conn: &Connection, expected_version: Option<i64>) -> CoreResult<()> {
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        return Err(CoreError::Database(format!("backup integrity check failed: {integrity}")));
    }
    let fk_errors: i64 = conn
        .prepare("PRAGMA foreign_key_check")?
        .query_map([], |_| Ok(()))?
        .count() as i64;
    if fk_errors > 0 {
        return Err(CoreError::Database("backup foreign key check failed".into()));
    }
    if let Some(expected) = expected_version {
        let ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if ver != expected {
            return Err(CoreError::Database(format!(
                "backup user_version mismatch: expected {expected}, got {ver}"
            )));
        }
    }
    Ok(())
}

/// Create a verified consistent backup via SQLite's online Backup API before upgrading.
fn backup_before_migration(src: &Connection, db_path: &Path, current_version: i64) -> CoreResult<()> {
    let name = db_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("app.db");
    let bak_path = db_path.with_file_name(format!("{name}.pre-v{}.bak", current_version + 1));
    if bak_path.exists() {
        let check = Connection::open_with_flags(
            &bak_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        return validate_sqlite_backup(&check, Some(current_version));
    }
    let tmp_path = db_path.with_file_name(format!("{name}.pre-v{}.bak.tmp", current_version + 1));
    let _ = std::fs::remove_file(&tmp_path);
    let res = (|| -> CoreResult<()> {
        let mut dst = Connection::open(&tmp_path)?;
        {
            let backup = rusqlite::backup::Backup::new(src, &mut dst)?;
            backup.run_to_completion(128, std::time::Duration::from_millis(5), None)?;
        }
        validate_sqlite_backup(&dst, Some(current_version))?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    std::fs::rename(&tmp_path, &bak_path)
        .map_err(|e| CoreError::Database(format!("backup rename failed: {e}")))?;
    Ok(())
}

/// Restore `db_path` from a verified SQLite backup file using the SQLite Backup API.
pub fn restore_from_backup(db_path: &Path, backup_path: &Path) -> CoreResult<()> {
    let src = Connection::open_with_flags(
        backup_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    validate_sqlite_backup(&src, None)?;
    for suffix in ["-wal", "-shm"] {
        let side = format!("{}{}", db_path.display(), suffix);
        let _ = std::fs::remove_file(Path::new(&side));
    }
    let mut dst = Connection::open(db_path)?;
    {
        let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
        backup.run_to_completion(128, std::time::Duration::from_millis(5), None)?;
    }
    validate_sqlite_backup(&dst, None)?;
    Ok(())
}
