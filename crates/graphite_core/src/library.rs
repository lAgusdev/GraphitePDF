use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::paths::{app_data_dir, path_key, sanitize_file_name};

#[derive(Debug, Clone, PartialEq)]
pub struct FolderEntry {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecentEntry {
    pub path: String,
    pub title: String,
    /// `"pdf"` o `"notebook"`
    pub kind: String,
    pub folder_id: Option<i64>,
}

/// Estado de vista guardado por documento (página, zoom y desplazamiento).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DocViewState {
    pub page: u32,
    pub zoom: f32,
    pub scroll_y: f32,
}

/// Biblioteca local persistida en `%APPDATA%\GraphitePDF\library.db`.
pub struct LibraryStore {
    conn: Connection,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn row_recent(row: &Row) -> rusqlite::Result<RecentEntry> {
    Ok(RecentEntry {
        path: row.get(0)?,
        title: row.get(1)?,
        kind: row.get(2)?,
        folder_id: row.get(3)?,
    })
}

fn row_folder(row: &Row) -> rusqlite::Result<FolderEntry> {
    Ok(FolderEntry {
        id: row.get(0)?,
        name: row.get(1)?,
        parent_id: row.get(2)?,
    })
}

impl LibraryStore {
    pub fn open_default() -> Option<Self> {
        Self::open_at(&app_data_dir().join("library.db"))
    }

    pub fn open_at(db_path: &Path) -> Option<Self> {
        let conn = Connection::open(db_path).ok()?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
        let store = Self { conn };
        store.migrate();
        Some(store)
    }

    pub fn open_in_memory() -> Option<Self> {
        let store = Self {
            conn: Connection::open_in_memory().ok()?,
        };
        store.migrate();
        Some(store)
    }

    fn migrate(&self) {
        let c = &self.conn;
        let _ = c.execute_batch(
            "
            PRAGMA journal_mode = DELETE;
            PRAGMA synchronous = NORMAL;
            CREATE TABLE IF NOT EXISTS folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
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
            CREATE TABLE IF NOT EXISTS pdf_annotations (
                pdf_hash TEXT PRIMARY KEY,
                notebook_path TEXT NOT NULL,
                pdf_path TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS doc_state (
                path_key TEXT PRIMARY KEY,
                page INTEGER NOT NULL,
                zoom REAL NOT NULL,
                scroll_y REAL NOT NULL
            );
            ",
        );
        // Bibliotecas muy viejas sin parent_id
        let _ = c.execute("ALTER TABLE folders ADD COLUMN parent_id INTEGER", []);

        // v1 tenía `name UNIQUE` global (no se podían tener dos "Parciales" en carpetas distintas):
        // reconstruimos la tabla y la unicidad pasa a ser por (nombre, carpeta padre).
        let sql: Option<String> = c
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'folders'",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if sql.is_some_and(|s| s.to_ascii_uppercase().contains("UNIQUE")) {
            let _ = c.execute_batch(
                "BEGIN;
                 CREATE TABLE folders_new (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL,
                     parent_id INTEGER
                 );
                 INSERT INTO folders_new (id, name, parent_id) SELECT id, name, parent_id FROM folders;
                 DROP TABLE folders;
                 ALTER TABLE folders_new RENAME TO folders;
                 COMMIT;",
            );
        }
        let _ = c.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS folders_name_parent
             ON folders (name COLLATE NOCASE, IFNULL(parent_id, 0));",
        );

        // Recientes: clave normalizada para no duplicar la misma ruta escrita distinto
        if c.execute("ALTER TABLE recent_files ADD COLUMN path_key TEXT", []).is_ok() {
            let rows: Vec<(String, i64)> = c
                .prepare("SELECT path, last_opened FROM recent_files ORDER BY last_opened DESC")
                .and_then(|mut st| {
                    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                        .map(|it| it.flatten().collect())
                })
                .unwrap_or_default();
            let mut seen = std::collections::HashSet::new();
            for (path, _) in rows {
                let key = path_key(Path::new(&path));
                if seen.insert(key.clone()) {
                    let _ = c.execute(
                        "UPDATE recent_files SET path_key = ?1 WHERE path = ?2",
                        params![key, path],
                    );
                } else {
                    let _ = c.execute("DELETE FROM recent_files WHERE path = ?1", params![path]);
                }
            }
        }
        let _ = c.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS recent_files_key ON recent_files (path_key);",
        );
        // Los cuadernos viejos se guardaban con kind = 'cuaderno'
        let _ = c.execute(
            "UPDATE recent_files SET kind = 'notebook' WHERE kind = 'cuaderno'",
            [],
        );
    }

    pub fn record_recent(&self, path: &Path, title: &str, kind: &str, folder_id: Option<i64>) {
        let path_str = path.to_string_lossy().to_string();
        let key = path_key(path);
        let _ = self.conn.execute(
            "INSERT INTO recent_files (path, title, kind, folder_id, last_opened, path_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path_key) DO UPDATE SET
                path = excluded.path,
                title = excluded.title,
                kind = excluded.kind,
                folder_id = COALESCE(excluded.folder_id, recent_files.folder_id),
                last_opened = excluded.last_opened",
            params![path_str, title, kind, folder_id, now_secs(), key],
        );
    }

    /// Recientes (de una carpeta o de toda la biblioteca), del más nuevo al más viejo.
    pub fn list_recents(&self, folder_id: Option<i64>, limit: Option<usize>) -> Vec<RecentEntry> {
        let limit = limit.map(|l| l as i64).unwrap_or(-1);
        let result = match folder_id {
            Some(fid) => self
                .conn
                .prepare(
                    "SELECT path, title, kind, folder_id FROM recent_files
                     WHERE folder_id = ?1 ORDER BY last_opened DESC LIMIT ?2",
                )
                .and_then(|mut st| {
                    st.query_map(params![fid, limit], row_recent)
                        .map(|it| it.flatten().collect())
                }),
            None => self
                .conn
                .prepare(
                    "SELECT path, title, kind, folder_id FROM recent_files
                     ORDER BY last_opened DESC LIMIT ?1",
                )
                .and_then(|mut st| {
                    st.query_map(params![limit], row_recent)
                        .map(|it| it.flatten().collect())
                }),
        };
        result.unwrap_or_default()
    }

    pub fn list_all_notebooks(&self) -> Vec<RecentEntry> {
        self.conn
            .prepare(
                "SELECT path, title, kind, folder_id FROM recent_files
                 WHERE kind != 'pdf' ORDER BY title COLLATE NOCASE ASC",
            )
            .and_then(|mut st| st.query_map([], row_recent).map(|it| it.flatten().collect()))
            .unwrap_or_default()
    }

    /// Quita de la biblioteca los archivos que ya no existen. Devuelve cuántos se quitaron.
    pub fn remove_missing_recents(&self) -> usize {
        let all = self.list_recents(None, None);
        let mut removed = 0;
        for r in all {
            if !Path::new(&r.path).exists() {
                self.delete_recent(Path::new(&r.path));
                removed += 1;
            }
        }
        removed
    }

    pub fn list_folders(&self) -> Vec<FolderEntry> {
        self.conn
            .prepare("SELECT id, name, parent_id FROM folders ORDER BY name COLLATE NOCASE ASC")
            .and_then(|mut st| st.query_map([], row_folder).map(|it| it.flatten().collect()))
            .unwrap_or_default()
    }

    pub fn list_child_folders(&self, parent_id: Option<i64>) -> Vec<FolderEntry> {
        self.conn
            .prepare(
                "SELECT id, name, parent_id FROM folders WHERE parent_id IS ?1
                 ORDER BY name COLLATE NOCASE ASC",
            )
            .and_then(|mut st| {
                st.query_map(params![parent_id], row_folder)
                    .map(|it| it.flatten().collect())
            })
            .unwrap_or_default()
    }

    pub fn get_folder(&self, id: i64) -> Option<FolderEntry> {
        self.conn
            .query_row(
                "SELECT id, name, parent_id FROM folders WHERE id = ?1",
                params![id],
                row_folder,
            )
            .ok()
    }

    /// Ruta de nombres desde la raíz hasta la carpeta (`["Facultad", "Parciales"]`).
    pub fn folder_path(&self, id: i64) -> Vec<String> {
        let mut out = Vec::new();
        let mut cursor = Some(id);
        let mut guard = 0;
        while let Some(cid) = cursor {
            guard += 1;
            if guard > 64 {
                break;
            }
            let Some(f) = self.get_folder(cid) else { break };
            out.push(f.name);
            cursor = f.parent_id;
        }
        out.reverse();
        out
    }

    pub fn create_folder(&self, name: &str) -> Option<i64> {
        self.create_folder_in(name, None)
    }

    /// Crea (o reutiliza, si ya existe con ese nombre en el mismo padre) una carpeta.
    pub fn create_folder_in(&self, name: &str, parent_id: Option<i64>) -> Option<i64> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO folders (name, parent_id) VALUES (?1, ?2)",
            params![trimmed, parent_id],
        );
        self.conn
            .query_row(
                "SELECT id FROM folders WHERE name = ?1 COLLATE NOCASE AND parent_id IS ?2",
                params![trimmed, parent_id],
                |row| row.get(0),
            )
            .ok()
    }

    /// Crea toda la jerarquía `segments` debajo de `base` y devuelve la carpeta más profunda.
    pub fn ensure_folder_path(&self, segments: &[String], base: Option<i64>) -> Option<i64> {
        let mut parent = base;
        for seg in segments {
            if seg.trim().is_empty() {
                continue;
            }
            parent = Some(self.create_folder_in(seg, parent)?);
        }
        parent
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
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn delete_folder(&self, id: i64) {
        let parent_id = self.get_folder(id).and_then(|f| f.parent_id);
        // Las subcarpetas suben un nivel; si chocan de nombre, se renombran con sufijo
        for child in self.list_child_folders(Some(id)) {
            if self
                .conn
                .execute(
                    "UPDATE folders SET parent_id = ?1 WHERE id = ?2",
                    params![parent_id, child.id],
                )
                .is_err()
            {
                for n in 2..1000 {
                    let alt = format!("{} ({n})", child.name);
                    if self
                        .conn
                        .execute(
                            "UPDATE folders SET parent_id = ?1, name = ?2 WHERE id = ?3",
                            params![parent_id, alt, child.id],
                        )
                        .is_ok()
                    {
                        break;
                    }
                }
            }
        }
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
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn rename_recent(&self, path: &Path, new_title: &str) -> bool {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.conn
            .execute(
                "UPDATE recent_files SET title = ?1 WHERE path_key = ?2",
                params![trimmed, path_key(path)],
            )
            .is_ok()
    }

    /// Cambia la ruta de un reciente (archivo movido o renombrado en disco).
    pub fn repath_recent(&self, old: &Path, new: &Path) {
        let _ = self.conn.execute(
            "DELETE FROM recent_files WHERE path_key = ?1",
            params![path_key(new)],
        );
        let _ = self.conn.execute(
            "UPDATE recent_files SET path = ?1, path_key = ?2 WHERE path_key = ?3",
            params![new.to_string_lossy().to_string(), path_key(new), path_key(old)],
        );
    }

    pub fn delete_recent(&self, path: &Path) {
        let _ = self.conn.execute(
            "DELETE FROM recent_files WHERE path_key = ?1",
            params![path_key(path)],
        );
    }

    pub fn set_recent_folder(&self, path: &Path, folder_id: Option<i64>) {
        let _ = self.conn.execute(
            "UPDATE recent_files SET folder_id = ?1 WHERE path_key = ?2",
            params![folder_id, path_key(path)],
        );
    }

    pub fn folder_of_path(&self, path: &Path) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT folder_id FROM recent_files WHERE path_key = ?1",
                params![path_key(path)],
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

    /// Guarda varias preferencias en una sola transacción, escribiendo solo las que cambiaron
    /// (si no cambió ninguna, no toca el disco).
    pub fn set_prefs(&self, prefs: &[(&str, String)]) {
        let changed: Vec<_> = prefs
            .iter()
            .filter(|(k, v)| self.get_pref(k).as_deref() != Some(v.as_str()))
            .collect();
        if changed.is_empty() {
            return;
        }
        let Ok(tx) = self.conn.unchecked_transaction() else { return };
        for (k, v) in changed {
            self.set_pref(k, v);
        }
        let _ = tx.commit();
    }

    /// Cuaderno de anotaciones asociado a un PDF (por contenido, aunque el PDF se haya movido).
    pub fn annotation_for_pdf(&self, pdf_hash: &str) -> Option<PathBuf> {
        let path: String = self
            .conn
            .query_row(
                "SELECT notebook_path FROM pdf_annotations WHERE pdf_hash = ?1",
                params![pdf_hash],
                |r| r.get(0),
            )
            .ok()?;
        let p = PathBuf::from(path);
        if p.exists() {
            Some(p)
        } else {
            let _ = self.conn.execute(
                "DELETE FROM pdf_annotations WHERE pdf_hash = ?1",
                params![pdf_hash],
            );
            None
        }
    }

    pub fn set_annotation_for_pdf(&self, pdf_hash: &str, notebook: &Path, pdf_path: &Path) {
        let _ = self.conn.execute(
            "INSERT INTO pdf_annotations (pdf_hash, notebook_path, pdf_path, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(pdf_hash) DO UPDATE SET
                notebook_path = excluded.notebook_path,
                pdf_path = excluded.pdf_path,
                updated_at = excluded.updated_at",
            params![
                pdf_hash,
                notebook.to_string_lossy().to_string(),
                pdf_path.to_string_lossy().to_string(),
                now_secs()
            ],
        );
    }

    pub fn doc_state(&self, path: &Path) -> Option<DocViewState> {
        self.conn
            .query_row(
                "SELECT page, zoom, scroll_y FROM doc_state WHERE path_key = ?1",
                params![path_key(path)],
                |r| {
                    Ok(DocViewState {
                        page: r.get(0)?,
                        zoom: r.get::<_, f64>(1)? as f32,
                        scroll_y: r.get::<_, f64>(2)? as f32,
                    })
                },
            )
            .ok()
    }

    pub fn set_doc_state(&self, path: &Path, state: DocViewState) {
        let _ = self.conn.execute(
            "INSERT INTO doc_state (path_key, page, zoom, scroll_y) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path_key) DO UPDATE SET page = excluded.page, zoom = excluded.zoom,
                scroll_y = excluded.scroll_y",
            params![path_key(path), state.page, state.zoom as f64, state.scroll_y as f64],
        );
    }
}

/// Carpeta interna donde se guardan los `.notebook` propios (`%APPDATA%\GraphitePDF\notebooks`).
pub fn internal_notebooks_dir() -> PathBuf {
    let dir = app_data_dir().join("notebooks");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Genera una ruta única dentro de `dir` con el nombre y la extensión pedidos.
pub fn allocate_unique_path(dir: &Path, title: &str, ext: &str, fallback: &str) -> PathBuf {
    let base_name = sanitize_file_name(title, fallback);
    let candidate = dir.join(format!("{base_name}.{ext}"));
    if !candidate.exists() {
        return candidate;
    }
    for n in 2..10_000 {
        let alt = dir.join(format!("{base_name}-{n}.{ext}"));
        if !alt.exists() {
            return alt;
        }
    }
    candidate
}

/// Genera una ruta única `.notebook` dentro del almacenamiento interno de la app.
pub fn allocate_internal_notebook_path(title: &str) -> PathBuf {
    allocate_unique_path(&internal_notebooks_dir(), title, "notebook", "Notebook")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_folder_name_allowed_under_different_parents() {
        let lib = LibraryStore::open_in_memory().unwrap();
        let a = lib.create_folder("Facultad").unwrap();
        let b = lib.create_folder("Trabajo").unwrap();
        let pa = lib.create_folder_in("Parciales", Some(a)).unwrap();
        let pb = lib.create_folder_in("Parciales", Some(b)).unwrap();
        assert_ne!(pa, pb);
        // Reutiliza la existente dentro del mismo padre (sin distinguir mayúsculas)
        assert_eq!(lib.create_folder_in("parciales", Some(a)), Some(pa));
        assert_eq!(lib.folder_path(pb), vec!["Trabajo".to_string(), "Parciales".to_string()]);
        let deep = lib
            .ensure_folder_path(&["X".into(), "Y".into(), "Z".into()], Some(a))
            .unwrap();
        assert_eq!(lib.folder_path(deep).len(), 4);
    }

    #[test]
    fn migrates_global_unique_folders() {
        let dir = std::env::temp_dir().join("graphite_core_tests");
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join(format!("lib-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db);
        {
            let c = Connection::open(&db).unwrap();
            c.execute_batch(
                "CREATE TABLE folders (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, parent_id INTEGER);
                 CREATE TABLE recent_files (path TEXT PRIMARY KEY, title TEXT NOT NULL, kind TEXT NOT NULL, folder_id INTEGER, last_opened INTEGER NOT NULL);
                 INSERT INTO folders (name) VALUES ('A'), ('B');
                 INSERT INTO recent_files VALUES ('C:\\x\\Uno.pdf', 'Uno', 'pdf', 1, 10);
                 INSERT INTO recent_files VALUES ('c:/X/uno.PDF', 'Uno', 'pdf', NULL, 5);",
            )
            .unwrap();
        }
        let lib = LibraryStore::open_at(&db).unwrap();
        assert_eq!(lib.list_folders().len(), 2);
        let a = lib.list_folders()[0].id;
        let b = lib.list_folders()[1].id;
        assert!(lib.create_folder_in("A", Some(b)).is_some());
        assert_eq!(lib.list_folders().len(), 3);
        // Los duplicados por mayúsculas/separadores se unificaron
        assert_eq!(lib.list_recents(None, None).len(), 1);
        assert_eq!(lib.folder_of_path(Path::new("C:/X/UNO.pdf")), Some(a));
        drop(lib);
        let _ = std::fs::remove_file(&db);
    }

    #[test]
    fn recents_without_limit_and_cleanup() {
        let lib = LibraryStore::open_in_memory().unwrap();
        for i in 0..30 {
            lib.record_recent(Path::new(&format!("C:\\no-existe\\{i}.pdf")), "x", "pdf", None);
        }
        assert_eq!(lib.list_recents(None, None).len(), 30);
        lib.record_recent(Path::new("C:\\no-existe\\0.pdf"), "y", "pdf", None);
        lib.record_recent(Path::new("c:/NO-EXISTE/0.PDF"), "z", "pdf", None);
        assert_eq!(lib.list_recents(None, None).len(), 30);
        assert_eq!(lib.list_recents(None, Some(6)).len(), 6);
        assert_eq!(lib.remove_missing_recents(), 30);
        assert!(lib.list_recents(None, None).is_empty());
    }

    #[test]
    fn set_prefs_writes_only_what_changed() {
        let lib = LibraryStore::open_in_memory().unwrap();
        lib.set_prefs(&[("a", "1".into()), ("b", "2".into())]);
        assert_eq!(lib.get_pref("a").as_deref(), Some("1"));
        assert_eq!(lib.get_pref("b").as_deref(), Some("2"));
        let before = lib.conn.total_changes();
        lib.set_prefs(&[("a", "1".into()), ("b", "2".into())]);
        assert_eq!(lib.conn.total_changes(), before);
        lib.set_prefs(&[("a", "1".into()), ("b", "3".into())]);
        assert_eq!(lib.conn.total_changes(), before + 1);
        assert_eq!(lib.get_pref("b").as_deref(), Some("3"));
    }

    #[test]
    fn annotations_and_doc_state() {
        let lib = LibraryStore::open_in_memory().unwrap();
        let tmp = std::env::temp_dir().join(format!("ann-{}.notebook", std::process::id()));
        std::fs::write(&tmp, b"x").unwrap();
        lib.set_annotation_for_pdf("abc", &tmp, Path::new("C:\\a.pdf"));
        assert_eq!(lib.annotation_for_pdf("abc"), Some(tmp.clone()));
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(lib.annotation_for_pdf("abc"), None);
        let st = DocViewState { page: 3, zoom: 1.5, scroll_y: 1200.0 };
        lib.set_doc_state(Path::new("C:\\a.pdf"), st);
        assert_eq!(lib.doc_state(Path::new("c:/A.PDF")), Some(st));
    }
}
