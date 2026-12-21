use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, params};

#[derive(Debug, Clone)]
pub struct FolderEntry {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct RecentEntry {
    pub path: String,
    pub title: String,
    /// `"pdf"` o `"cuaderno"`
    pub kind: String,
    pub folder_id: Option<i64>,
}

/// Biblioteca local persistida en `%APPDATA%\GraphitePDF\library.db` (carpetas + historial de recientes).
pub struct LibraryStore {
    conn: Connection,
}

impl LibraryStore {
    pub fn open_default() -> Option<Self> {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("GraphitePDF");
        let _ = std::fs::create_dir_all(&dir);
        let db_path = dir.join("library.db");
        let conn = Connection::open(db_path).ok()?;
        let _ = conn.execute_batch(
            "
            PRAGMA journal_mode = DELETE;
            CREATE TABLE IF NOT EXISTS folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                parent_id INTEGER
            );
            CREATE TABLE IF NOT EXISTS recent_files (
                path TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                kind TEXT NOT NULL,
                folder_id INTEGER,
                last_opened INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS prefs (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        );
        // Migración suave para bibliotecas ya creadas sin columna parent_id
        let _ = conn.execute("ALTER TABLE folders ADD COLUMN parent_id INTEGER", []);
        Some(Self { conn })
    }

    pub fn record_recent(
        &self,
        path: &Path,
        title: &str,
        kind: &str,
        folder_id: Option<i64>,
    ) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let path_str = path.to_string_lossy().to_string();
        let _ = self.conn.execute(
            "INSERT INTO recent_files (path, title, kind, folder_id, last_opened)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET
                title = excluded.title,
                kind = excluded.kind,
                folder_id = COALESCE(excluded.folder_id, recent_files.folder_id),
                last_opened = excluded.last_opened",
            params![path_str, title, kind, folder_id, now],
        );
    }

    pub fn list_recents(&self, folder_id: Option<i64>) -> Vec<RecentEntry> {
        let mut out = Vec::new();
        if let Some(fid) = folder_id {
            if let Ok(mut stmt) = self.conn.prepare(
                "SELECT path, title, kind, folder_id FROM recent_files
                 WHERE folder_id = ?1 ORDER BY last_opened DESC LIMIT 12",
            ) && let Ok(rows) = stmt.query_map(params![fid], |row| {
                Ok(RecentEntry {
                    path: row.get(0)?,
                    title: row.get(1)?,
                    kind: row.get(2)?,
                    folder_id: row.get(3)?,
                })
            }) {
                for r in rows.flatten() {
                    out.push(r);
                }
            }
        } else if let Ok(mut stmt) = self.conn.prepare(
            "SELECT path, title, kind, folder_id FROM recent_files
             ORDER BY last_opened DESC LIMIT 12",
        ) && let Ok(rows) = stmt.query_map([], |row| {
            Ok(RecentEntry {
                path: row.get(0)?,
                title: row.get(1)?,
                kind: row.get(2)?,
                folder_id: row.get(3)?,
            })
        }) {
            for r in rows.flatten() {
                out.push(r);
            }
        }
        out
    }

    pub fn list_all_notebooks(&self) -> Vec<RecentEntry> {
        let mut out = Vec::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT path, title, kind, folder_id FROM recent_files
             WHERE kind != 'pdf' ORDER BY title ASC",
        ) && let Ok(rows) = stmt.query_map([], |row| {
            Ok(RecentEntry {
                path: row.get(0)?,
                title: row.get(1)?,
                kind: row.get(2)?,
                folder_id: row.get(3)?,
            })
        }) {
            for r in rows.flatten() {
                out.push(r);
            }
        }
        out
    }

    pub fn list_folders(&self) -> Vec<FolderEntry> {
        let mut out = Vec::new();
        if let Ok(mut stmt) = self
            .conn
            .prepare("SELECT id, name, parent_id FROM folders ORDER BY name ASC")
            && let Ok(rows) = stmt.query_map([], |row| {
                Ok(FolderEntry {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    parent_id: row.get(2)?,
                })
            })
        {
            for r in rows.flatten() {
                out.push(r);
            }
        }
        out
    }

    pub fn list_child_folders(&self, parent_id: Option<i64>) -> Vec<FolderEntry> {
        let mut out = Vec::new();
        if let Some(pid) = parent_id {
            if let Ok(mut stmt) = self.conn.prepare(
                "SELECT id, name, parent_id FROM folders WHERE parent_id = ?1 ORDER BY name ASC",
            ) && let Ok(rows) = stmt.query_map(params![pid], |row| {
                Ok(FolderEntry {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    parent_id: row.get(2)?,
                })
            }) {
                for r in rows.flatten() {
                    out.push(r);
                }
            }
        } else if let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, name, parent_id FROM folders WHERE parent_id IS NULL ORDER BY name ASC",
        ) && let Ok(rows) = stmt.query_map([], |row| {
            Ok(FolderEntry {
                id: row.get(0)?,
                name: row.get(1)?,
                parent_id: row.get(2)?,
            })
        }) {
            for r in rows.flatten() {
                out.push(r);
            }
        }
        out
    }

    pub fn get_folder(&self, id: i64) -> Option<FolderEntry> {
        self.conn
            .query_row(
                "SELECT id, name, parent_id FROM folders WHERE id = ?1",
                params![id],
                |row| {
                    Ok(FolderEntry {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        parent_id: row.get(2)?,
                    })
                },
            )
            .ok()
    }

    pub fn create_folder(&self, name: &str) -> Option<i64> {
        self.create_folder_in(name, None)
    }

    pub fn create_folder_in(&self, name: &str, parent_id: Option<i64>) -> Option<i64> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO folders (name, parent_id) VALUES (?1, ?2)",
                params![trimmed, parent_id],
            )
            .ok()?;
        self.conn
            .query_row(
                "SELECT id FROM folders WHERE name = ?1",
                params![trimmed],
                |row| row.get(0),
            )
            .ok()
    }

    pub fn move_folder(&self, id: i64, new_parent_id: Option<i64>) -> bool {
        if Some(id) == new_parent_id {
            return false;
        }
        // Evitar ciclos: verificar que new_parent_id no sea descendiente de id
        let mut cursor = new_parent_id;
        while let Some(cid) = cursor {
            if cid == id {
                return false;
            }
            cursor = self.get_folder(cid).and_then(|f| f.parent_id);
        }
        self.conn
            .execute(
                "UPDATE folders SET parent_id = ?1 WHERE id = ?2",
                params![new_parent_id, id],
            )
            .is_ok()
    }

    pub fn delete_folder(&self, id: i64) {
        let parent_id = self.get_folder(id).and_then(|f| f.parent_id);
        let _ = self.conn.execute(
            "UPDATE folders SET parent_id = ?1 WHERE parent_id = ?2",
            params![parent_id, id],
        );
        let _ = self.conn.execute(
            "UPDATE recent_files SET folder_id = ?1 WHERE folder_id = ?2",
            params![parent_id, id],
        );
        let _ = self
            .conn
            .execute("DELETE FROM folders WHERE id = ?1", params![id]);
    }

    pub fn rename_folder(&self, id: i64, new_name: &str) -> bool {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.conn
            .execute(
                "UPDATE folders SET name = ?1 WHERE id = ?2",
                params![trimmed, id],
            )
            .is_ok()
    }

    pub fn rename_recent(&self, path: &Path, new_title: &str) -> bool {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            return false;
        }
        let path_str = path.to_string_lossy().to_string();
        self.conn
            .execute(
                "UPDATE recent_files SET title = ?1 WHERE path = ?2",
                params![trimmed, path_str],
            )
            .is_ok()
    }

    pub fn delete_recent(&self, path: &Path) {
        let path_str = path.to_string_lossy().to_string();
        let _ = self.conn.execute(
            "DELETE FROM recent_files WHERE path = ?1",
            params![path_str],
        );
    }

    pub fn set_recent_folder(&self, path: &Path, folder_id: Option<i64>) {
        let path_str = path.to_string_lossy().to_string();
        let _ = self.conn.execute(
            "UPDATE recent_files SET folder_id = ?1 WHERE path = ?2",
            params![folder_id, path_str],
        );
    }

    pub fn folder_of_path(&self, path: &Path) -> Option<i64> {
        let path_str = path.to_string_lossy().to_string();
        self.conn
            .query_row(
                "SELECT folder_id FROM recent_files WHERE path = ?1",
                params![path_str],
                |row| row.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
    }

    pub fn get_pref(&self, key: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT value FROM prefs WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .ok()
    }

    pub fn set_pref(&self, key: &str, value: &str) {
        let _ = self.conn.execute(
            "INSERT INTO prefs (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        );
    }
}

/// Carpeta interna oculta al Acceso rápido donde se guardan los `.notebook` propios (`%APPDATA%\GraphitePDF\notebooks`).
pub fn internal_notebooks_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("GraphitePDF").join("notebooks");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Genera una ruta única `.notebook` dentro del almacenamiento interno de la app.
pub fn allocate_internal_notebook_path(title: &str) -> PathBuf {
    let dir = internal_notebooks_dir();
    let sanitized: String = title
        .trim()
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let base_name = if sanitized.is_empty() {
        "Notebook".to_string()
    } else {
        sanitized
    };

    let candidate = dir.join(format!("{base_name}.notebook"));
    if !candidate.exists() {
        return candidate;
    }
    for n in 2..10_000 {
        let alt = dir.join(format!("{base_name}-{n}.notebook"));
        if !alt.exists() {
            return alt;
        }
    }
    candidate
}
