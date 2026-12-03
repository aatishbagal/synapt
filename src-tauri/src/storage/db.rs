use sqlx::sqlite::SqlitePoolOptions;
use sqlx::SqlitePool;
use thiserror::Error;

/// Errors raised by the database layer.
#[derive(Debug, Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("path error: {0}")]
    Path(String),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
}

/// Local device identity row stored under the fixed primary key 'self'.
#[derive(Debug, sqlx::FromRow, Clone)]
pub struct LocalDeviceRow {
    pub device_id:   String,
    pub device_name: String,
    pub pubkey_b64:  String,
    pub privkey_b64: String,
}

/// A row in the trusted_peers table.
#[derive(Debug, sqlx::FromRow, Clone)]
pub struct TrustedPeerRow {
    pub device_id:   String,
    pub device_name: String,
    pub pubkey_b64:  String,
    pub fingerprint: String,
    pub paired_at:   i64,
    pub last_seen:   Option<i64>,
}

/// A row in the transfer_history table (without the auto-increment id).
#[derive(Debug, sqlx::FromRow, Clone, serde::Serialize)]
pub struct TransferHistoryRow {
    pub peer_device_id: String,
    pub filename:       String,
    pub remote_path:    String,
    pub local_path:     String,
    pub size:           Option<i64>,
    pub bytes_received: i64,
    pub status:         String,
    pub started_at:     i64,
    pub completed_at:   Option<i64>,
    pub transfer_id:    Option<String>,
}

/// A row in the files index table.
#[derive(Debug, sqlx::FromRow, Clone)]
pub struct FileRow {
    pub name:          String,
    pub path:          String,
    pub parent_path:   String,
    pub file_type:     String,
    pub size:          Option<i64>,
    pub last_modified: Option<i64>,
    pub extension:     Option<String>,
    pub is_hidden:     i64,
}

/// Most application rows a single name search returns.
pub const APP_SEARCH_LIMIT: i64 = 20;

/// A row in the applications table (a discovered installed application).
#[derive(Debug, sqlx::FromRow, Clone, serde::Serialize)]
pub struct AppRow {
    pub id:          i64,
    pub name:        String,
    pub exec:        String,
    pub icon_path:   Option<String>,
    pub platform:    String,
    pub source_path: String,
}

/// A row in the indexed_dirs table.
#[derive(Debug, sqlx::FromRow, Clone, serde::Serialize)]
pub struct IndexedDirRow {
    pub path:         String,
    pub file_count:   i64,
    pub last_indexed: Option<i64>,
}

/// Handle to the SQLite connection pool.
pub struct Db {
    pool: SqlitePool,
}

impl Db {
    /// Open or create the database at the platform data dir and run migrations.
    pub async fn open() -> Result<Self, DbError> {
        let mut path = dirs::data_dir().ok_or_else(|| DbError::Path("no data dir".into()))?;
        path.push("synapt");
        std::fs::create_dir_all(&path).map_err(|e| DbError::Path(e.to_string()))?;
        path.push("synapt.db");

        let url = format!("sqlite://{}?mode=rwc", path.display());
        let pool = SqlitePoolOptions::new().max_connections(4).connect(&url).await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }

    /// Get a setting value by key.
    pub async fn get_setting(&self, key: &str) -> Result<Option<String>, DbError> {
        let value = sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(value)
    }

    /// Get every setting as a key/value map.
    pub async fn get_all_settings(
        &self,
    ) -> Result<std::collections::HashMap<String, String>, DbError> {
        let rows = sqlx::query_as::<_, (String, String)>("SELECT key, value FROM settings")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().collect())
    }

    /// Set a setting value.
    pub async fn set_setting(&self, key: &str, value: &str) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Load all trusted peers ordered by device_name.
    pub async fn get_trusted_peers(&self) -> Result<Vec<TrustedPeerRow>, DbError> {
        let rows = sqlx::query_as::<_, TrustedPeerRow>(
            "SELECT device_id, device_name, pubkey_b64, fingerprint, paired_at, last_seen \
             FROM trusted_peers ORDER BY device_name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Upsert a trusted peer (used after pairing).
    pub async fn upsert_trusted_peer(&self, peer: &TrustedPeerRow) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO trusted_peers \
               (device_id, device_name, pubkey_b64, fingerprint, paired_at, last_seen) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(device_id) DO UPDATE SET \
               device_name = excluded.device_name, \
               pubkey_b64  = excluded.pubkey_b64, \
               fingerprint = excluded.fingerprint, \
               paired_at   = excluded.paired_at, \
               last_seen   = excluded.last_seen",
        )
        .bind(&peer.device_id)
        .bind(&peer.device_name)
        .bind(&peer.pubkey_b64)
        .bind(&peer.fingerprint)
        .bind(peer.paired_at)
        .bind(peer.last_seen)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Remove a trusted peer by device_id.
    pub async fn remove_trusted_peer(&self, device_id: &str) -> Result<(), DbError> {
        // The clipboard grant goes with the trust, in one transaction, so a
        // device paired again later starts without access.
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM trusted_peers WHERE device_id = ?")
            .bind(device_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM clipboard_grants WHERE device_id = ?")
            .bind(device_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether a device was granted access to this device's clipboard history.
    pub async fn has_clipboard_grant(&self, device_id: &str) -> Result<bool, DbError> {
        let found = sqlx::query_scalar::<_, i64>("SELECT 1 FROM clipboard_grants WHERE device_id = ?")
            .bind(device_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(found.is_some())
    }

    /// Grant or remove clipboard access for one device.
    pub async fn set_clipboard_grant(&self, device_id: &str, granted: bool, now: i64) -> Result<(), DbError> {
        if granted {
            sqlx::query("INSERT OR IGNORE INTO clipboard_grants (device_id, granted_at) VALUES (?, ?)")
                .bind(device_id)
                .bind(now)
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("DELETE FROM clipboard_grants WHERE device_id = ?")
                .bind(device_id)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// Every clipboard grant as (device_id, granted_at).
    pub async fn get_clipboard_grants(&self) -> Result<Vec<(String, i64)>, DbError> {
        Ok(sqlx::query_as::<_, (String, i64)>(
            "SELECT device_id, granted_at FROM clipboard_grants ORDER BY device_id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Load the local device identity row.
    pub async fn get_local_device(&self) -> Result<Option<LocalDeviceRow>, DbError> {
        let row = sqlx::query_as::<_, LocalDeviceRow>(
            "SELECT device_id, device_name, pubkey_b64, privkey_b64 \
             FROM local_device WHERE id = 'self'",
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Rename the local device identity row.
    pub async fn update_local_device_name(&self, name: &str) -> Result<(), DbError> {
        sqlx::query("UPDATE local_device SET device_name = ? WHERE id = 'self'")
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Insert the local device identity (first run only).
    pub async fn insert_local_device(&self, row: &LocalDeviceRow) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO local_device (id, device_id, device_name, pubkey_b64, privkey_b64) \
             VALUES ('self', ?, ?, ?, ?)",
        )
        .bind(&row.device_id)
        .bind(&row.device_name)
        .bind(&row.pubkey_b64)
        .bind(&row.privkey_b64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Get shared directory paths.
    pub async fn get_shared_dirs(&self) -> Result<Vec<String>, DbError> {
        let paths = sqlx::query_scalar::<_, String>("SELECT path FROM shared_dirs ORDER BY path")
            .fetch_all(&self.pool)
            .await?;
        Ok(paths)
    }

    /// Add a shared directory.
    pub async fn add_shared_dir(&self, path: &str) -> Result<(), DbError> {
        sqlx::query("INSERT OR IGNORE INTO shared_dirs (path) VALUES (?)")
            .bind(path)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Remove a shared directory.
    pub async fn remove_shared_dir(&self, path: &str) -> Result<(), DbError> {
        sqlx::query("DELETE FROM shared_dirs WHERE path = ?")
            .bind(path)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Insert a transfer history record, return the new row id.
    pub async fn insert_transfer(&self, t: &TransferHistoryRow) -> Result<i64, DbError> {
        let id = sqlx::query(
            "INSERT INTO transfer_history \
               (peer_device_id, filename, remote_path, local_path, size, \
                bytes_received, status, started_at, completed_at, transfer_id) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&t.peer_device_id)
        .bind(&t.filename)
        .bind(&t.remote_path)
        .bind(&t.local_path)
        .bind(t.size)
        .bind(t.bytes_received)
        .bind(&t.status)
        .bind(t.started_at)
        .bind(t.completed_at)
        .bind(&t.transfer_id)
        .execute(&self.pool)
        .await?
        .last_insert_rowid();
        Ok(id)
    }

    /// Update transfer status by id.
    pub async fn update_transfer_status(
        &self,
        id: i64,
        bytes_received: u64,
        status: &str,
        completed_at: Option<i64>,
    ) -> Result<(), DbError> {
        sqlx::query(
            "UPDATE transfer_history \
             SET bytes_received = ?, status = ?, completed_at = ? WHERE id = ?",
        )
        .bind(bytes_received as i64)
        .bind(status)
        .bind(completed_at)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Get all transfer history rows ordered by started_at DESC.
    pub async fn get_transfer_history(&self) -> Result<Vec<TransferHistoryRow>, DbError> {
        let rows = sqlx::query_as::<_, TransferHistoryRow>(
            "SELECT peer_device_id, filename, remote_path, local_path, size, \
                    bytes_received, status, started_at, completed_at, transfer_id \
             FROM transfer_history ORDER BY started_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Set only the status column for a transfer row, leaving progress untouched.
    pub async fn set_transfer_status(&self, id: i64, status: &str) -> Result<(), DbError> {
        sqlx::query("UPDATE transfer_history SET status = ? WHERE id = ?")
            .bind(status)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Read the current bytes_received for a transfer row.
    pub async fn get_transfer_bytes(&self, id: i64) -> Result<Option<i64>, DbError> {
        let bytes = sqlx::query_scalar::<_, i64>(
            "SELECT bytes_received FROM transfer_history WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(bytes)
    }

    /// Find the most recent partial transfer for a peer and remote path, if any.
    /// Returns (row id, transfer_id, bytes_received).
    pub async fn find_partial_transfer(
        &self,
        peer_device_id: &str,
        remote_path: &str,
    ) -> Result<Option<(i64, Option<String>, i64)>, DbError> {
        let row = sqlx::query_as::<_, (i64, Option<String>, i64)>(
            "SELECT id, transfer_id, bytes_received FROM transfer_history \
             WHERE peer_device_id = ? AND remote_path = ? AND status = 'partial' \
             ORDER BY started_at DESC LIMIT 1",
        )
        .bind(peer_device_id)
        .bind(remote_path)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Insert or update a single file row in the index.
    #[cfg(test)]
    pub async fn upsert_file(&self, row: &FileRow) -> Result<(), DbError> {
        self.upsert_files(std::slice::from_ref(row)).await
    }

    /// Insert or update file rows in one transaction.
    ///
    /// A row whose stored values already match is left untouched, so rescanning
    /// an unchanged tree writes almost nothing. Committing once per call rather
    /// than once per row avoids a journal write and fsync for every file.
    pub async fn upsert_files(&self, rows: &[FileRow]) -> Result<(), DbError> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for row in rows {
            sqlx::query(
                "INSERT INTO files \
                   (name, path, parent_path, type, size, last_modified, extension, is_hidden) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(path) DO UPDATE SET \
                   name = excluded.name, parent_path = excluded.parent_path, \
                   type = excluded.type, size = excluded.size, \
                   last_modified = excluded.last_modified, extension = excluded.extension, \
                   is_hidden = excluded.is_hidden \
                 WHERE files.name IS NOT excluded.name \
                    OR files.parent_path IS NOT excluded.parent_path \
                    OR files.type IS NOT excluded.type \
                    OR files.size IS NOT excluded.size \
                    OR files.last_modified IS NOT excluded.last_modified \
                    OR files.extension IS NOT excluded.extension \
                    OR files.is_hidden IS NOT excluded.is_hidden",
            )
            .bind(&row.name)
            .bind(&row.path)
            .bind(&row.parent_path)
            .bind(&row.file_type)
            .bind(row.size)
            .bind(row.last_modified)
            .bind(&row.extension)
            .bind(row.is_hidden)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Delete indexed files by absolute path in one transaction.
    pub async fn delete_files_by_path(&self, paths: &[String]) -> Result<(), DbError> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for path in paths {
            sqlx::query("DELETE FROM files WHERE path = ?")
                .bind(path)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Delete every indexed row at or below the folder `root`, except rows at or
    /// below any folder in `keep`. Paths are compared case-sensitively by prefix,
    /// so `/a/b` never matches `/a/bc`. Returns the number of rows removed.
    pub async fn delete_files_under(&self, root: &str, keep: &[String]) -> Result<u64, DbError> {
        let mut sql = String::from(
            "DELETE FROM files WHERE (path = ? OR substr(path, 1, length(?)) = ?)",
        );
        for _ in keep {
            sql.push_str(" AND NOT (path = ? OR substr(path, 1, length(?)) = ?)");
        }
        let root_prefix = folder_prefix(root);
        let mut query = sqlx::query(&sql).bind(root).bind(&root_prefix).bind(&root_prefix);
        let keep_prefixes: Vec<String> = keep.iter().map(|k| folder_prefix(k)).collect();
        for (k, prefix) in keep.iter().zip(&keep_prefixes) {
            query = query.bind(k).bind(prefix).bind(prefix);
        }
        let result = query.execute(&self.pool).await?;
        Ok(result.rows_affected())
    }

    /// Return every indexed file path.
    pub async fn get_all_file_paths(&self) -> Result<Vec<String>, DbError> {
        let paths = sqlx::query_scalar::<_, String>("SELECT path FROM files")
            .fetch_all(&self.pool)
            .await?;
        Ok(paths)
    }

    /// Return all configured indexed directories.
    pub async fn get_indexed_dirs(&self) -> Result<Vec<IndexedDirRow>, DbError> {
        let rows = sqlx::query_as::<_, IndexedDirRow>(
            "SELECT path, file_count, last_indexed FROM indexed_dirs ORDER BY path",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Return indexed directories with their file counts and last-scan times.
    pub async fn get_indexed_dir_stats(&self) -> Result<Vec<IndexedDirRow>, DbError> {
        let rows = sqlx::query_as::<_, IndexedDirRow>(
            "SELECT path, file_count, last_indexed FROM indexed_dirs ORDER BY path ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Add a directory to the search index set. No-op if already present.
    pub async fn add_indexed_dir(&self, path: &str) -> Result<(), DbError> {
        sqlx::query("INSERT OR IGNORE INTO indexed_dirs (path) VALUES (?)")
            .bind(path)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Remove a directory from the search index set.
    pub async fn remove_indexed_dir(&self, path: &str) -> Result<(), DbError> {
        sqlx::query("DELETE FROM indexed_dirs WHERE path = ?")
            .bind(path)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Count the total number of indexed files.
    pub async fn count_files(&self) -> Result<i64, DbError> {
        let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM files")
            .fetch_one(&self.pool)
            .await?;
        Ok(count)
    }

    /// Count indexed directory entries (folder search readiness).
    pub async fn count_dirs(&self) -> Result<i64, DbError> {
        let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM files WHERE type = 'dir'")
            .fetch_one(&self.pool)
            .await?;
        Ok(count)
    }

    /// Most recent last_indexed timestamp across all indexed directories.
    pub async fn get_last_scan(&self) -> Result<Option<i64>, DbError> {
        let ts = sqlx::query_scalar::<_, Option<i64>>("SELECT MAX(last_indexed) FROM indexed_dirs")
            .fetch_one(&self.pool)
            .await?;
        Ok(ts)
    }

    /// Update the cached file count and last-indexed time for a directory.
    pub async fn update_indexed_dir_count(&self, path: &str, count: i64) -> Result<(), DbError> {
        sqlx::query("UPDATE indexed_dirs SET file_count = ?, last_indexed = unixepoch() WHERE path = ?")
            .bind(count)
            .bind(path)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Load every indexed file ordered by name, for rebuilding the full-text index.
    pub async fn get_all_files_for_index(&self) -> Result<Vec<FileRow>, DbError> {
        let rows = sqlx::query_as::<_, FileRow>(
            "SELECT name, path, parent_path, type AS file_type, size, last_modified, \
                    extension, is_hidden \
             FROM files ORDER BY name ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Substring search over indexed file names.
    pub async fn search_files_by_name(
        &self,
        query: &str,
        limit: i64,
    ) -> Result<Vec<FileRow>, DbError> {
        let rows = sqlx::query_as::<_, FileRow>(
            "SELECT name, path, parent_path, type AS file_type, size, last_modified, \
                    extension, is_hidden \
             FROM files WHERE name LIKE ? LIMIT ?",
        )
        .bind(format!("%{}%", query))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Substring search over indexed directory names (type = 'dir'), for the
    /// folder search mode. LIKE is case-insensitive for ASCII in SQLite.
    pub async fn search_dirs_by_name(
        &self,
        query: &str,
        limit: i64,
    ) -> Result<Vec<FileRow>, DbError> {
        let rows = sqlx::query_as::<_, FileRow>(
            "SELECT name, path, parent_path, type AS file_type, size, last_modified, \
                    extension, is_hidden \
             FROM files WHERE type = 'dir' AND name LIKE ? ORDER BY name ASC LIMIT ?",
        )
        .bind(format!("%{}%", query))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Indexed folders whose name equals `name` in its typed, lower, upper or
    /// capitalised form. Each form is an exact lookup on the name index, so this
    /// stays fast on large indexes without a case-insensitive index.
    pub async fn dirs_named(&self, name: &str, limit: i64) -> Result<Vec<String>, DbError> {
        let lower = name.to_lowercase();
        let upper = name.to_uppercase();
        let mut chars = lower.chars();
        let capitalised: String = match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        };
        let paths = sqlx::query_scalar::<_, String>(
            "SELECT path FROM files WHERE type = 'dir' AND name IN (?, ?, ?, ?) \
             ORDER BY length(path) ASC, path ASC LIMIT ?",
        )
        .bind(name)
        .bind(&lower)
        .bind(&upper)
        .bind(&capitalised)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        if !paths.is_empty() {
            return Ok(paths);
        }
        // Mixed case such as "MyDocs" typed as "mydocs": fall back to LIKE, which
        // ignores ASCII case but cannot use the index. Only runs on a miss.
        let escaped = name.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let mut paths = sqlx::query_scalar::<_, String>(
            "SELECT path FROM files WHERE type = 'dir' AND name LIKE ? ESCAPE '\\' LIMIT ?",
        )
        .bind(escaped)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        paths.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
        Ok(paths)
    }

    /// Insert or replace a discovered application, keyed on its unique source path.
    #[cfg(test)]
    pub async fn upsert_app(&self, row: &AppRow) -> Result<(), DbError> {
        sqlx::query(
            "INSERT OR REPLACE INTO applications \
               (name, exec, icon_path, platform, source_path) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&row.name)
        .bind(&row.exec)
        .bind(&row.icon_path)
        .bind(&row.platform)
        .bind(&row.source_path)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Number of indexed applications.
    pub async fn count_apps(&self) -> Result<i64, DbError> {
        let count = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM applications")
            .fetch_one(&self.pool)
            .await?;
        Ok(count)
    }

    /// Return every indexed application ordered by name.
    pub async fn get_all_apps(&self) -> Result<Vec<AppRow>, DbError> {
        let rows = sqlx::query_as::<_, AppRow>(
            "SELECT id, name, exec, icon_path, platform, source_path \
             FROM applications ORDER BY name ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Substring search over indexed application names, capped at [`APP_SEARCH_LIMIT`].
    pub async fn search_apps_by_name(&self, query: &str) -> Result<Vec<AppRow>, DbError> {
        let rows = sqlx::query_as::<_, AppRow>(
            "SELECT id, name, exec, icon_path, platform, source_path \
             FROM applications WHERE name LIKE ? ORDER BY name ASC LIMIT ?",
        )
        .bind(format!("%{}%", query))
        .bind(APP_SEARCH_LIMIT)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Bring the applications table in line with `apps`, keyed on source path.
    ///
    /// Rows that are gone are deleted and new or changed rows are written, all
    /// in one transaction. When nothing differs no write is made at all, so an
    /// unchanged scan on launch leaves the database file untouched. Returns
    /// whether anything was written.
    pub async fn sync_apps(&self, apps: &[AppRow]) -> Result<bool, DbError> {
        use std::collections::HashMap;

        let existing = self.get_all_apps().await?;
        let stored: HashMap<&str, &AppRow> =
            existing.iter().map(|a| (a.source_path.as_str(), a)).collect();
        let wanted: HashMap<&str, &AppRow> =
            apps.iter().map(|a| (a.source_path.as_str(), a)).collect();

        let removed: Vec<&str> = stored
            .keys()
            .filter(|path| !wanted.contains_key(*path))
            .copied()
            .collect();
        let upserts: Vec<&AppRow> = wanted
            .values()
            .filter(|app| match stored.get(app.source_path.as_str()) {
                Some(old) => {
                    old.name != app.name
                        || old.exec != app.exec
                        || old.icon_path != app.icon_path
                        || old.platform != app.platform
                }
                None => true,
            })
            .copied()
            .collect();

        if removed.is_empty() && upserts.is_empty() {
            return Ok(false);
        }

        let mut tx = self.pool.begin().await?;
        for path in &removed {
            sqlx::query("DELETE FROM applications WHERE source_path = ?")
                .bind(path)
                .execute(&mut *tx)
                .await?;
        }
        for app in &upserts {
            sqlx::query(
                "INSERT INTO applications (name, exec, icon_path, platform, source_path) \
                 VALUES (?, ?, ?, ?, ?) \
                 ON CONFLICT(source_path) DO UPDATE SET \
                   name = excluded.name, exec = excluded.exec, \
                   icon_path = excluded.icon_path, platform = excluded.platform",
            )
            .bind(&app.name)
            .bind(&app.exec)
            .bind(&app.icon_path)
            .bind(&app.platform)
            .bind(&app.source_path)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Look up the indexed exec string for an application by its source path.
    /// Used to validate remote launch requests against the local app index.
    pub async fn app_exec_by_source_path(
        &self,
        source_path: &str,
    ) -> Result<Option<String>, DbError> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT exec FROM applications WHERE source_path = ?")
                .bind(source_path)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|r| r.0))
    }

    /// Record one open of a file or app: a single upsert per user action.
    pub async fn record_usage(&self, kind: &str, key: &str, now: i64) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO usage_stats (kind, key, open_count, last_opened) VALUES (?, ?, 1, ?) \
             ON CONFLICT(kind, key) DO UPDATE SET \
               open_count = open_count + 1, last_opened = excluded.last_opened",
        )
        .bind(kind)
        .bind(key)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Usage rows for a set of keys, in one query. Returns (kind, key, open_count, last_opened).
    pub async fn usage_for_keys(
        &self,
        keys: &[String],
    ) -> Result<Vec<(String, String, i64, i64)>, DbError> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; keys.len()].join(", ");
        let sql = format!(
            "SELECT kind, key, open_count, last_opened FROM usage_stats WHERE key IN ({placeholders})"
        );
        let mut query = sqlx::query_as::<_, (String, String, i64, i64)>(&sql);
        for key in keys {
            query = query.bind(key);
        }
        Ok(query.fetch_all(&self.pool).await?)
    }

    /// Delete all usage history. Returns how many rows were removed.
    pub async fn clear_usage(&self) -> Result<u64, DbError> {
        let done = sqlx::query("DELETE FROM usage_stats").execute(&self.pool).await?;
        Ok(done.rows_affected())
    }

    /// The source path of the indexed app with this exec string, if any.
    pub async fn app_source_path_by_exec(&self, exec: &str) -> Result<Option<String>, DbError> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT source_path FROM applications WHERE exec = ? LIMIT 1")
                .bind(exec)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|r| r.0))
    }

    /// Open a database file at an explicit path with migrations applied, for
    /// tests against a copy of a real database only.
    #[cfg(test)]
    pub async fn open_at(path: &std::path::Path) -> Result<Self, DbError> {
        let url = format!("sqlite://{}?mode=rw", path.display());
        let pool = SqlitePoolOptions::new().max_connections(1).connect(&url).await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }

    /// Open an in-memory database with migrations applied, for tests only.
    #[cfg(test)]
    pub async fn open_in_memory() -> Result<Self, DbError> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }
}

/// The prefix every path inside `folder` starts with: the folder plus one
/// separator, unless it already ends in one (such as `/` or `C:\`).
fn folder_prefix(folder: &str) -> String {
    if folder.ends_with('/') || folder.ends_with('\\') {
        folder.to_string()
    } else {
        format!("{folder}{}", std::path::MAIN_SEPARATOR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bundled_sqlite_contains_wal_memory_disclosure_fix() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let version: String = sqlx::query_scalar("SELECT sqlite_version()")
            .fetch_one(&pool).await.unwrap();
        let parts: Vec<u32> = version.split('.')
            .map(|part| part.parse().unwrap()).collect();
        assert!(parts.as_slice() >= &[3, 54, 0], "unpatched SQLite {version}");
    }


    fn file_row(path: &str, size: i64) -> FileRow {
        FileRow {
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            path: path.to_string(),
            parent_path: "/tmp".to_string(),
            file_type: "file".to_string(),
            size: Some(size),
            last_modified: Some(1),
            extension: None,
            is_hidden: 0,
        }
    }

    async fn row_id(db: &Db, path: &str) -> i64 {
        sqlx::query_scalar("SELECT id FROM files WHERE path = ?")
            .bind(path)
            .fetch_one(&db.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn upsert_files_inserts_every_row() {
        let db = Db::open_in_memory().await.unwrap();
        let rows: Vec<FileRow> = (0..5).map(|i| file_row(&format!("/tmp/f{i}"), i)).collect();
        db.upsert_files(&rows).await.unwrap();
        assert_eq!(db.count_files().await.unwrap(), 5);
    }

    #[tokio::test]
    async fn upsert_files_leaves_unchanged_rows_in_place() {
        // INSERT OR REPLACE deleted and reinserted every row on each rescan; the
        // upsert must keep an unchanged row (and its id) as it is.
        let db = Db::open_in_memory().await.unwrap();
        db.upsert_files(&[file_row("/tmp/a", 10)]).await.unwrap();
        let before = row_id(&db, "/tmp/a").await;
        db.upsert_files(&[file_row("/tmp/a", 10)]).await.unwrap();
        assert_eq!(row_id(&db, "/tmp/a").await, before);
        assert_eq!(db.count_files().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn upsert_files_updates_changed_rows() {
        let db = Db::open_in_memory().await.unwrap();
        db.upsert_files(&[file_row("/tmp/a", 10)]).await.unwrap();
        db.upsert_files(&[file_row("/tmp/a", 99)]).await.unwrap();
        let rows = db.get_all_files_for_index().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].size, Some(99));
    }

    #[tokio::test]
    async fn delete_files_by_path_removes_only_listed_rows() {
        let db = Db::open_in_memory().await.unwrap();
        let rows: Vec<FileRow> = ["/tmp/a", "/tmp/b", "/tmp/c"].iter().map(|p| file_row(p, 1)).collect();
        db.upsert_files(&rows).await.unwrap();
        db.delete_files_by_path(&["/tmp/a".to_string(), "/tmp/c".to_string()]).await.unwrap();
        assert_eq!(db.get_all_file_paths().await.unwrap(), vec!["/tmp/b".to_string()]);
    }

    fn sorted_paths(mut paths: Vec<String>) -> Vec<String> {
        paths.sort();
        paths
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delete_files_under_removes_folder_rows_only() {
        let db = Db::open_in_memory().await.unwrap();
        let rows: Vec<FileRow> = ["/data/docs", "/data/docs/a", "/data/docs/sub/b", "/data/docsx/c", "/data/other"]
            .iter()
            .map(|p| file_row(p, 1))
            .collect();
        db.upsert_files(&rows).await.unwrap();
        let removed = db.delete_files_under("/data/docs", &[]).await.unwrap();
        assert_eq!(removed, 3);
        assert_eq!(
            sorted_paths(db.get_all_file_paths().await.unwrap()),
            vec!["/data/docsx/c".to_string(), "/data/other".to_string()],
            "a sibling folder sharing the name prefix must survive"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delete_files_under_keeps_listed_subfolders() {
        let db = Db::open_in_memory().await.unwrap();
        let rows: Vec<FileRow> = ["/data/a", "/data/keep/b", "/data/keep/deep/c"]
            .iter()
            .map(|p| file_row(p, 1))
            .collect();
        db.upsert_files(&rows).await.unwrap();
        let removed = db.delete_files_under("/data", &["/data/keep".to_string()]).await.unwrap();
        assert_eq!(removed, 1);
        assert_eq!(
            sorted_paths(db.get_all_file_paths().await.unwrap()),
            vec!["/data/keep/b".to_string(), "/data/keep/deep/c".to_string()]
        );
    }

    #[test]
    fn folder_prefix_adds_one_separator() {
        assert_eq!(folder_prefix("/"), "/");
        assert_eq!(folder_prefix("C:\\"), "C:\\");
        assert_eq!(folder_prefix("/a/b"), format!("/a/b{}", std::path::MAIN_SEPARATOR));
    }

    #[tokio::test]
    async fn usage_upsert_counts_and_keeps_latest_time() {
        let db = Db::open_in_memory().await.unwrap();
        db.record_usage("file", "/a/report.pdf", 100).await.unwrap();
        db.record_usage("file", "/a/report.pdf", 250).await.unwrap();
        db.record_usage("app", "/Applications/Notes.app", 300).await.unwrap();
        let mut rows = db
            .usage_for_keys(&["/a/report.pdf".into(), "/Applications/Notes.app".into(), "/none".into()])
            .await
            .unwrap();
        rows.sort();
        assert_eq!(
            rows,
            vec![
                ("app".into(), "/Applications/Notes.app".into(), 1, 300),
                ("file".into(), "/a/report.pdf".into(), 2, 250),
            ]
        );
        assert!(db.usage_for_keys(&[]).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn usage_kind_is_constrained() {
        let db = Db::open_in_memory().await.unwrap();
        assert!(db.record_usage("dir", "/x", 1).await.is_err());
    }

    #[tokio::test]
    async fn clear_usage_empties_the_table() {
        let db = Db::open_in_memory().await.unwrap();
        db.record_usage("file", "/a", 1).await.unwrap();
        db.record_usage("file", "/b", 1).await.unwrap();
        assert_eq!(db.clear_usage().await.unwrap(), 2);
        assert!(db.usage_for_keys(&["/a".into(), "/b".into()]).await.unwrap().is_empty());
        assert_eq!(db.clear_usage().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn app_source_path_is_found_by_exec() {
        let db = Db::open_in_memory().await.unwrap();
        db.upsert_app(&AppRow {
            id: 0,
            name: "Notes".into(),
            exec: "/Applications/Notes.app".into(),
            icon_path: None,
            platform: "macos".into(),
            source_path: "/Applications/Notes.app".into(),
        })
        .await
        .unwrap();
        assert_eq!(
            db.app_source_path_by_exec("/Applications/Notes.app").await.unwrap().as_deref(),
            Some("/Applications/Notes.app")
        );
        assert_eq!(db.app_source_path_by_exec("/nope").await.unwrap(), None);
    }

    #[tokio::test]
    async fn dirs_named_matches_case_variants_and_mixed_case() {
        let db = Db::open_in_memory().await.unwrap();
        let mut rows: Vec<FileRow> = ["/w/Docs", "/h/docs", "/deep/x/MyDocs"]
            .iter()
            .map(|p| file_row(p, 1))
            .collect();
        for r in &mut rows {
            r.file_type = "dir".into();
        }
        db.upsert_files(&rows).await.unwrap();
        let mut found = db.dirs_named("docs", 10).await.unwrap();
        found.sort();
        assert_eq!(found, vec!["/h/docs".to_string(), "/w/Docs".to_string()]);
        assert_eq!(db.dirs_named("mydocs", 10).await.unwrap(), vec!["/deep/x/MyDocs".to_string()]);
        assert!(db.dirs_named("my_ocs", 10).await.unwrap().is_empty());
    }

    /// Runs every migration against a copy of a real database. Point
    /// SYNAPT_TEST_DB_COPY at a throwaway copy (never the live file) and run
    /// with `cargo test -- --ignored migrations_apply_to_a_real_copy`.
    #[tokio::test]
    #[ignore]
    async fn migrations_apply_to_a_real_copy() {
        let Ok(path) = std::env::var("SYNAPT_TEST_DB_COPY") else {
            panic!("set SYNAPT_TEST_DB_COPY to a copy of synapt.db");
        };
        let live = dirs::data_dir().map(|d| d.join("synapt").join("synapt.db"));
        assert_ne!(Some(std::path::PathBuf::from(&path)), live, "refusing to touch the live database");
        let db = Db::open_at(std::path::Path::new(&path)).await.unwrap();
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
        )
        .fetch_all(&db.pool)
        .await
        .unwrap();
        println!("tables after migration: {tables:?}");
        assert!(tables.contains(&"usage_stats".to_string()));
        assert!(tables.contains(&"clipboard_grants".to_string()));
        let files: i64 = sqlx::query_scalar("SELECT count(*) FROM files").fetch_one(&db.pool).await.unwrap();
        assert!(files > 0, "the copy should keep its indexed files");
        db.record_usage("file", "/tmp/x", 1).await.unwrap();
        assert_eq!(db.clear_usage().await.unwrap(), 1);
    }

    /// Measures what blended ranking adds to a search on a real-sized index:
    /// one usage lookup for a full result set plus the reorder. Run like
    /// `migrations_apply_to_a_real_copy`, against a throwaway copy.
    #[tokio::test]
    #[ignore]
    async fn blended_overhead_on_a_real_copy() {
        use crate::search::engine::{ResultSource, ResultType, SearchResult};
        use crate::search::frecency::{self, Usage, UsageKind};
        let Ok(path) = std::env::var("SYNAPT_TEST_DB_COPY") else {
            panic!("set SYNAPT_TEST_DB_COPY to a copy of synapt.db");
        };
        let db = Db::open_at(std::path::Path::new(&path)).await.unwrap();
        let paths: Vec<String> =
            sqlx::query_scalar("SELECT path FROM files ORDER BY id LIMIT 2000").fetch_all(&db.pool).await.unwrap();
        // A realistic history: 2,000 opened items, a few hundred in any result set.
        for (i, p) in paths.iter().enumerate() {
            db.record_usage("file", p, 1_800_000_000 - (i as i64) * 3_600).await.unwrap();
        }
        let results: Vec<SearchResult> = paths
            .iter()
            .step_by(28)
            .take(70)
            .map(|p| SearchResult {
                name: p.rsplit('/').next().unwrap_or(p).to_string(),
                path: p.clone(),
                exec: None,
                result_type: ResultType::File,
                source: ResultSource::LocalFile,
                score: 1.0,
                icon_path: None,
            })
            .collect();
        let runs = 200;
        let started = std::time::Instant::now();
        for _ in 0..runs {
            let keys: Vec<String> = results.iter().map(|r| r.path.clone()).collect();
            let rows = db.usage_for_keys(&keys).await.unwrap();
            let usage: std::collections::HashMap<(UsageKind, String), Usage> = rows
                .into_iter()
                .filter_map(|(k, key, c, l)| {
                    UsageKind::parse(&k).map(|k| ((k, key), Usage { open_count: c, last_opened: l }))
                })
                .collect();
            let out = frecency::blend(results.clone(), &usage, 1_800_000_000);
            assert_eq!(out.len(), results.len());
        }
        let per = started.elapsed() / runs;
        println!("blended overhead per search (70 results, 2000 usage rows): {per:?}");
        db.clear_usage().await.unwrap();
    }

    #[tokio::test]
    async fn clipboard_grants_set_list_and_remove() {
        let db = Db::open_in_memory().await.unwrap();
        assert!(!db.has_clipboard_grant("dev-1").await.unwrap());
        db.set_clipboard_grant("dev-1", true, 10).await.unwrap();
        db.set_clipboard_grant("dev-1", true, 20).await.unwrap();
        assert!(db.has_clipboard_grant("dev-1").await.unwrap());
        assert_eq!(db.get_clipboard_grants().await.unwrap(), vec![("dev-1".to_string(), 10)]);
        db.set_clipboard_grant("dev-1", false, 30).await.unwrap();
        assert!(!db.has_clipboard_grant("dev-1").await.unwrap());
    }

    #[tokio::test]
    async fn removing_a_trusted_peer_removes_its_grant_only() {
        let db = Db::open_in_memory().await.unwrap();
        db.set_clipboard_grant("dev-1", true, 1).await.unwrap();
        db.set_clipboard_grant("dev-2", true, 1).await.unwrap();
        db.remove_trusted_peer("dev-1").await.unwrap();
        assert!(!db.has_clipboard_grant("dev-1").await.unwrap());
        assert!(db.has_clipboard_grant("dev-2").await.unwrap());
    }
}
