use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Weak},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::model::{
    BLANK_PAGE_SIZE, ImageData, NotebookSnapshot, PageInfo, PagePaper, PageTemplate, PageVersion, PointData,
    ShapeData, StrokeData, TextBoxData,
};

/// Versión del formato que escribe esta app.
pub const SCHEMA_VERSION: u32 = 2;

const SCHEMA_V2: &str = "
    CREATE TABLE IF NOT EXISTS metadata (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS strokes (
        uid INTEGER PRIMARY KEY,
        page_index INTEGER NOT NULL,
        color_hex INTEGER NOT NULL,
        base_width REAL NOT NULL,
        style INTEGER NOT NULL,
        points_blob BLOB NOT NULL,
        created_rev INTEGER NOT NULL,
        deleted_rev INTEGER
    );
    CREATE TABLE IF NOT EXISTS shapes (
        uid INTEGER PRIMARY KEY,
        page_index INTEGER NOT NULL,
        kind INTEGER NOT NULL,
        x1 REAL NOT NULL,
        y1 REAL NOT NULL,
        x2 REAL NOT NULL,
        y2 REAL NOT NULL,
        color_hex INTEGER NOT NULL,
        stroke_width REAL NOT NULL,
        fill_hex INTEGER,
        dashed INTEGER NOT NULL DEFAULT 0,
        rotation REAL NOT NULL DEFAULT 0,
        created_rev INTEGER NOT NULL,
        deleted_rev INTEGER
    );
    CREATE TABLE IF NOT EXISTS text_boxes (
        uid INTEGER PRIMARY KEY,
        page_index INTEGER NOT NULL,
        x REAL NOT NULL,
        y REAL NOT NULL,
        text TEXT NOT NULL,
        color_hex INTEGER NOT NULL,
        font_size REAL NOT NULL,
        bold INTEGER NOT NULL DEFAULT 0,
        underline INTEGER NOT NULL DEFAULT 0,
        strikethrough INTEGER NOT NULL DEFAULT 0,
        width REAL NOT NULL DEFAULT 0,
        rotation REAL NOT NULL DEFAULT 0,
        created_rev INTEGER NOT NULL,
        deleted_rev INTEGER
    );
    CREATE TABLE IF NOT EXISTS images (
        uid INTEGER PRIMARY KEY,
        page_index INTEGER NOT NULL,
        x REAL NOT NULL,
        y REAL NOT NULL,
        w REAL NOT NULL,
        h REAL NOT NULL,
        png_blob BLOB NOT NULL,
        rotation REAL NOT NULL DEFAULT 0,
        created_rev INTEGER NOT NULL,
        deleted_rev INTEGER
    );
    CREATE TABLE IF NOT EXISTS pages (
        rev INTEGER NOT NULL,
        position INTEGER NOT NULL,
        page_id INTEGER NOT NULL,
        source INTEGER,
        template INTEGER NOT NULL,
        width REAL NOT NULL,
        height REAL NOT NULL,
        PRIMARY KEY (rev, position)
    );
";

fn open_conn(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("No se pudo abrir/crear el cuaderno: {e}"))?;
    let _ = conn.busy_timeout(Duration::from_secs(3));
    // Sin WAL para mantener un único archivo `.notebook` limpio y portable
    conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA synchronous = NORMAL;")
        .map_err(|e| format!("Error configurando SQLite: {e}"))?;
    Ok(conn)
}

fn read_schema_version(conn: &Connection) -> Option<u32> {
    let has_meta: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'metadata'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false);
    if !has_meta {
        return None;
    }
    conn.query_row(
        "SELECT value FROM metadata WHERE key = 'schema_version'",
        [],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .and_then(|v| v.trim().parse().ok())
}

/// Lo que quedó escrito en disco de un trazo.
#[derive(Debug, Clone)]
struct SavedStroke {
    page_index: u32,
    color_hex: u32,
    base_width: u32,
    style: u8,
    created_rev: u64,
    deleted_rev: Option<u64>,
    /// Identifica el buffer de puntos sin retenerlo: mientras exista este `Weak`, la dirección no
    /// se reutiliza, así que dos punteros iguales son siempre los mismos puntos.
    points: Weak<Vec<PointData>>,
}

impl SavedStroke {
    fn of(s: &StrokeData) -> Self {
        Self {
            page_index: s.page_index,
            color_hex: s.color_hex,
            base_width: s.base_width.to_bits(),
            style: s.style,
            created_rev: s.created_rev,
            deleted_rev: s.deleted_rev,
            points: Arc::downgrade(&s.points),
        }
    }

    /// `true` si en disco ya están los mismos puntos y el mismo aspecto (solo pudo cambiar el historial).
    fn same_content(&self, s: &StrokeData) -> bool {
        std::ptr::eq(self.points.as_ptr(), Arc::as_ptr(&s.points))
            && self.page_index == s.page_index
            && self.color_hex == s.color_hex
            && self.base_width == s.base_width.to_bits()
            && self.style == s.style
    }

    fn same_revs(&self, s: &StrokeData) -> bool {
        self.created_rev == s.created_rev && self.deleted_rev == s.deleted_rev
    }
}

/// Lo que quedó escrito en disco en el último guardado (para escribir solo las diferencias).
#[derive(Debug, Default, Clone)]
pub struct SavedState {
    strokes: HashMap<u64, SavedStroke>,
    shapes: HashMap<u64, ShapeData>,
    text_boxes: HashMap<u64, TextBoxData>,
    images: HashMap<u64, (u32, u32, u32, u32, u32, u32, u64, Option<u64>, usize)>,
    pages: Vec<PageVersion>,
}

fn image_key(img: &ImageData) -> (u32, u32, u32, u32, u32, u32, u64, Option<u64>, usize) {
    (
        img.page_index,
        img.x.to_bits(),
        img.y.to_bits(),
        img.w.to_bits(),
        img.h.to_bits(),
        img.rotation.to_bits(),
        img.created_rev,
        img.deleted_rev,
        img.png_bytes.len(),
    )
}

fn write_meta(tx: &Transaction, snap: &NotebookSnapshot) -> Result<(), String> {
    let mut stmt = tx
        .prepare_cached("INSERT OR REPLACE INTO metadata (key, value) VALUES (?1, ?2)")
        .map_err(|e| e.to_string())?;
    let mut set = |k: &str, v: &str| stmt.execute(params![k, v]).map(|_| ()).map_err(|e| e.to_string());
    set("schema_version", &SCHEMA_VERSION.to_string())?;
    set("title", &snap.title)?;
    set("page_count", &snap.page_count.to_string())?;
    set("page_template", &snap.page_template.to_u8().to_string())?;
    set("page_paper", &snap.page_paper.to_u8().to_string())?;
    set("current_rev", &snap.current_rev.to_string())?;
    set("max_rev", &snap.max_rev.to_string())?;
    set("min_rev", &snap.min_rev.to_string())?;
    set("next_uid", &snap.next_uid.max(snap.compute_next_uid()).to_string())?;
    drop(stmt);
    match &snap.pdf_path {
        Some(p) => tx.execute("INSERT OR REPLACE INTO metadata (key, value) VALUES ('pdf_path', ?1)", params![p]),
        None => tx.execute("DELETE FROM metadata WHERE key = 'pdf_path'", []),
    }
    .map_err(|e| e.to_string())?;
    match &snap.pdf_blake3 {
        Some(h) => tx.execute("INSERT OR REPLACE INTO metadata (key, value) VALUES ('pdf_blake3', ?1)", params![h]),
        None => tx.execute("DELETE FROM metadata WHERE key = 'pdf_blake3'", []),
    }
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn insert_stroke(tx: &Transaction, s: &StrokeData) -> Result<(), String> {
    let blob = postcard::to_allocvec(s.points.as_slice()).map_err(|e| format!("Error serializando puntos: {e}"))?;
    tx.prepare_cached(
        "INSERT OR REPLACE INTO strokes (uid, page_index, color_hex, base_width, style, points_blob, created_rev, deleted_rev)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .and_then(|mut st| {
        st.execute(params![
            s.uid as i64,
            s.page_index,
            s.color_hex,
            s.base_width,
            s.style,
            blob,
            s.created_rev as i64,
            s.deleted_rev.map(|r| r as i64),
        ])
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn insert_shape(tx: &Transaction, sh: &ShapeData) -> Result<(), String> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO shapes (uid, page_index, kind, x1, y1, x2, y2, color_hex, stroke_width, fill_hex, dashed, rotation, created_rev, deleted_rev)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )
    .and_then(|mut st| {
        st.execute(params![
            sh.uid as i64,
            sh.page_index,
            sh.kind,
            sh.x1,
            sh.y1,
            sh.x2,
            sh.y2,
            sh.color_hex,
            sh.stroke_width,
            sh.fill_hex,
            sh.dashed as i64,
            sh.rotation,
            sh.created_rev as i64,
            sh.deleted_rev.map(|r| r as i64),
        ])
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn has_column(conn: &Connection, table: &str, col: &str) -> bool {
    let sql = format!("PRAGMA table_info({table})");
    let Ok(mut stmt) = conn.prepare(&sql) else { return false };
    let Ok(mut rows) = stmt.query([]) else { return false };
    while let Ok(Some(row)) = rows.next() {
        if row.get::<_, String>(1).is_ok_and(|name| name == col) {
            return true;
        }
    }
    false
}

fn ensure_text_box_columns(tx: &Transaction) {
    let _ = tx.execute(
        "ALTER TABLE shapes ADD COLUMN rotation REAL NOT NULL DEFAULT 0",
        [],
    );
    let _ = tx.execute(
        "ALTER TABLE text_boxes ADD COLUMN underline INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = tx.execute(
        "ALTER TABLE text_boxes ADD COLUMN strikethrough INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = tx.execute(
        "ALTER TABLE text_boxes ADD COLUMN rotation REAL NOT NULL DEFAULT 0",
        [],
    );
    let _ = tx.execute(
        "ALTER TABLE images ADD COLUMN rotation REAL NOT NULL DEFAULT 0",
        [],
    );
}

fn insert_text(tx: &Transaction, tb: &TextBoxData) -> Result<(), String> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO text_boxes (uid, page_index, x, y, text, color_hex, font_size, bold, underline, strikethrough, width, rotation, created_rev, deleted_rev)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )
    .and_then(|mut st| {
        st.execute(params![
            tb.uid as i64,
            tb.page_index,
            tb.x,
            tb.y,
            &tb.text,
            tb.color_hex,
            tb.font_size,
            tb.bold as i64,
            tb.underline as i64,
            tb.strikethrough as i64,
            tb.width,
            tb.rotation,
            tb.created_rev as i64,
            tb.deleted_rev.map(|r| r as i64),
        ])
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn insert_image(tx: &Transaction, img: &ImageData) -> Result<(), String> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO images (uid, page_index, x, y, w, h, png_blob, rotation, created_rev, deleted_rev)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .and_then(|mut st| {
        st.execute(params![
            img.uid as i64,
            img.page_index,
            img.x,
            img.y,
            img.w,
            img.h,
            img.png_bytes.as_slice(),
            img.rotation,
            img.created_rev as i64,
            img.deleted_rev.map(|r| r as i64),
        ])
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn write_pages(tx: &Transaction, versions: &[PageVersion]) -> Result<(), String> {
    tx.execute("DELETE FROM pages", []).map_err(|e| e.to_string())?;
    let mut st = tx
        .prepare_cached(
            "INSERT INTO pages (rev, position, page_id, source, template, width, height)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .map_err(|e| e.to_string())?;
    for v in versions {
        for (pos, p) in v.pages.iter().enumerate() {
            st.execute(params![
                v.rev as i64,
                pos as i64,
                p.id,
                p.source,
                p.template.to_u8(),
                p.width,
                p.height,
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn delete_uid(tx: &Transaction, table: &str, uid: u64) -> Result<(), String> {
    tx.execute(&format!("DELETE FROM {table} WHERE uid = ?1"), params![uid as i64])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Guarda el cuaderno completo en una sola transacción atómica (reescribe todo).
pub fn save_notebook(path: &Path, snap: &NotebookSnapshot) -> Result<SavedState, String> {
    save_notebook_incremental(path, snap, None)
}

/// Guarda el cuaderno escribiendo solo lo que cambió desde `prev` (el estado devuelto por el
/// guardado anterior del mismo archivo). Sin `prev`, o si el archivo es de otra versión, reescribe todo.
pub fn save_notebook_incremental(
    path: &Path,
    snap: &NotebookSnapshot,
    prev: Option<&SavedState>,
) -> Result<SavedState, String> {
    let mut conn = open_conn(path)?;
    let version = read_schema_version(&conn);
    let full = prev.is_none() || version != Some(SCHEMA_VERSION);

    let tx = conn
        .transaction()
        .map_err(|e| format!("Error iniciando transacción SQLite: {e}"))?;

    if full {
        tx.execute_batch(
            "DROP TABLE IF EXISTS metadata;
             DROP TABLE IF EXISTS strokes;
             DROP TABLE IF EXISTS shapes;
             DROP TABLE IF EXISTS text_boxes;
             DROP TABLE IF EXISTS images;
             DROP TABLE IF EXISTS pages;",
        )
        .map_err(|e| e.to_string())?;
    }
    tx.execute_batch(SCHEMA_V2)
        .map_err(|e| format!("Error inicializando esquema SQLite: {e}"))?;
    if !full {
        ensure_text_box_columns(&tx);
    }

    write_meta(&tx, snap)?;

    let empty = SavedState::default();
    let prev = if full { &empty } else { prev.unwrap_or(&empty) };
    let mut next = SavedState::default();

    for s in &snap.strokes {
        match prev.strokes.get(&s.uid) {
            Some(old) if old.same_content(s) && old.same_revs(s) => {}
            Some(old) if old.same_content(s) => {
                // Solo cambió el estado de borrado: no reescribimos los puntos
                tx.prepare_cached("UPDATE strokes SET created_rev = ?1, deleted_rev = ?2 WHERE uid = ?3")
                    .and_then(|mut st| {
                        st.execute(params![
                            s.created_rev as i64,
                            s.deleted_rev.map(|r| r as i64),
                            s.uid as i64
                        ])
                    })
                    .map_err(|e| e.to_string())?;
            }
            _ => insert_stroke(&tx, s)?,
        }
        next.strokes.insert(s.uid, SavedStroke::of(s));
    }
    for uid in prev.strokes.keys() {
        if !next.strokes.contains_key(uid) {
            delete_uid(&tx, "strokes", *uid)?;
        }
    }

    for sh in &snap.shapes {
        if prev.shapes.get(&sh.uid) != Some(sh) {
            insert_shape(&tx, sh)?;
        }
        next.shapes.insert(sh.uid, sh.clone());
    }
    for uid in prev.shapes.keys() {
        if !next.shapes.contains_key(uid) {
            delete_uid(&tx, "shapes", *uid)?;
        }
    }

    for tb in &snap.text_boxes {
        if prev.text_boxes.get(&tb.uid) != Some(tb) {
            insert_text(&tx, tb)?;
        }
        next.text_boxes.insert(tb.uid, tb.clone());
    }
    for uid in prev.text_boxes.keys() {
        if !next.text_boxes.contains_key(uid) {
            delete_uid(&tx, "text_boxes", *uid)?;
        }
    }

    for img in &snap.images {
        let key = image_key(img);
        match prev.images.get(&img.uid) {
            Some(old) if *old == key => {}
            Some(old) if old.8 == key.8 && old.0 == key.0 => {
                tx.prepare_cached(
                    "UPDATE images SET x = ?1, y = ?2, w = ?3, h = ?4, rotation = ?5, created_rev = ?6, deleted_rev = ?7 WHERE uid = ?8",
                )
                .and_then(|mut st| {
                    st.execute(params![
                        img.x,
                        img.y,
                        img.w,
                        img.h,
                        img.rotation,
                        img.created_rev as i64,
                        img.deleted_rev.map(|r| r as i64),
                        img.uid as i64,
                    ])
                })
                .map_err(|e| e.to_string())?;
            }
            _ => insert_image(&tx, img)?,
        }
        next.images.insert(img.uid, key);
    }
    for uid in prev.images.keys() {
        if !next.images.contains_key(uid) {
            delete_uid(&tx, "images", *uid)?;
        }
    }

    if full || prev.pages != snap.page_versions {
        write_pages(&tx, &snap.page_versions)?;
    }
    next.pages = snap.page_versions.clone();

    tx.commit()
        .map_err(|e| format!("Error guardando transacción SQLite: {e}"))?;
    Ok(next)
}

/// Abre un `.notebook` desde SQLite y reconstruye trazos, formas, textos, páginas e historial.
/// Devuelve también el [`SavedState`] para que el próximo guardado sea incremental.
pub fn load_notebook_with_state(path: &Path) -> Result<(NotebookSnapshot, SavedState), String> {
    if !path.exists() {
        return Err("El archivo no existe".to_string());
    }
    let conn = open_conn(path)?;
    let version = read_schema_version(&conn);
    if let Some(v) = version
        && v > SCHEMA_VERSION
    {
        return Err(format!(
            "Este cuaderno fue creado con una versión más nueva de GraphitePDF (formato {v}). Actualizá la app para abrirlo."
        ));
    }
    let is_v2 = version == Some(SCHEMA_VERSION);

    let get_meta = |key: &str| -> Option<String> {
        conn.query_row("SELECT value FROM metadata WHERE key = ?1", params![key], |row| row.get(0))
            .ok()
    };
    if version.is_none() && get_meta("title").is_none() {
        return Err("El archivo no es un cuaderno de GraphitePDF válido".to_string());
    }

    let title = get_meta("title").unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Cuaderno")
            .to_string()
    });
    let parse_u64 = |k: &str| get_meta(k).and_then(|v| v.parse::<u64>().ok());
    let page_count = get_meta("page_count")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
    let current_rev = parse_u64("current_rev").unwrap_or(0);
    let max_rev = parse_u64("max_rev").unwrap_or(current_rev).max(current_rev);
    let min_rev = parse_u64("min_rev").unwrap_or(0).min(current_rev);
    let page_template = get_meta("page_template")
        .and_then(|v| v.parse::<u8>().ok())
        .map(PageTemplate::from_u8)
        .unwrap_or_default();
    let page_paper = get_meta("page_paper")
        .and_then(|v| v.parse::<u8>().ok())
        .map(PagePaper::from_u8)
        .unwrap_or_default();
    let pdf_path = get_meta("pdf_path");
    let pdf_blake3 = get_meta("pdf_blake3");

    let mut warnings = Vec::new();
    let mut corrupt = 0usize;
    // En v1 no había uid: asignamos uno global y secuencial respetando el orden original
    let id_col = if is_v2 { "uid" } else { "id" };
    let mut next_uid = 1u64;
    let mut assign = |raw: i64| -> u64 {
        if is_v2 {
            raw as u64
        } else {
            let u = next_uid;
            next_uid += 1;
            u
        }
    };

    let mut strokes = Vec::new();
    {
        let sql = format!(
            "SELECT {id_col}, page_index, color_hex, base_width, style, points_blob, created_rev, deleted_rev
             FROM strokes ORDER BY {id_col} ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("Error leyendo trazos: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let raw_id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let uid = assign(raw_id);
            let blob: Vec<u8> = row.get(5).map_err(|e| e.to_string())?;
            let points: Vec<PointData> = match postcard::from_bytes(&blob) {
                Ok(p) => p,
                Err(_) => {
                    corrupt += 1;
                    continue;
                }
            };
            let deleted: Option<i64> = row.get(7).map_err(|e| e.to_string())?;
            strokes.push(StrokeData {
                uid,
                page_index: row.get(1).map_err(|e| e.to_string())?,
                color_hex: row.get(2).map_err(|e| e.to_string())?,
                base_width: row.get(3).map_err(|e| e.to_string())?,
                style: row.get(4).map_err(|e| e.to_string())?,
                points: Arc::new(points),
                created_rev: row.get::<_, i64>(6).map_err(|e| e.to_string())? as u64,
                deleted_rev: deleted.map(|d| d as u64),
            });
        }
    }
    if corrupt > 0 {
        warnings.push(format!("Se omitieron {corrupt} trazos dañados"));
    }

    let mut shapes = Vec::new();
    {
        let has_rot = is_v2 && has_column(&conn, "shapes", "rotation");
        let sql = if has_rot {
            "SELECT uid, page_index, kind, x1, y1, x2, y2, color_hex, stroke_width, created_rev, deleted_rev, fill_hex, dashed, rotation
             FROM shapes ORDER BY uid ASC"
        } else if is_v2 {
            "SELECT uid, page_index, kind, x1, y1, x2, y2, color_hex, stroke_width, created_rev, deleted_rev, fill_hex, dashed, 0.0
             FROM shapes ORDER BY uid ASC"
        } else {
            "SELECT id, page_index, kind, x1, y1, x2, y2, color_hex, stroke_width, created_rev, deleted_rev, NULL, 0, 0.0
             FROM shapes ORDER BY id ASC"
        };
        let mut stmt = conn.prepare(sql).map_err(|e| format!("Error leyendo formas: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let raw_id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let deleted: Option<i64> = row.get(10).map_err(|e| e.to_string())?;
            shapes.push(ShapeData {
                uid: assign(raw_id),
                page_index: row.get(1).map_err(|e| e.to_string())?,
                kind: row.get(2).map_err(|e| e.to_string())?,
                x1: row.get(3).map_err(|e| e.to_string())?,
                y1: row.get(4).map_err(|e| e.to_string())?,
                x2: row.get(5).map_err(|e| e.to_string())?,
                y2: row.get(6).map_err(|e| e.to_string())?,
                color_hex: row.get(7).map_err(|e| e.to_string())?,
                stroke_width: row.get(8).map_err(|e| e.to_string())?,
                created_rev: row.get::<_, i64>(9).map_err(|e| e.to_string())? as u64,
                deleted_rev: deleted.map(|d| d as u64),
                fill_hex: row.get(11).map_err(|e| e.to_string())?,
                dashed: row.get::<_, i64>(12).map_err(|e| e.to_string())? != 0,
                rotation: row.get(13).map_err(|e| e.to_string())?,
            });
        }
    }

    let mut text_boxes = Vec::new();
    {
        let has_decor = is_v2
            && has_column(&conn, "text_boxes", "underline")
            && has_column(&conn, "text_boxes", "strikethrough");
        let has_rot = is_v2 && has_column(&conn, "text_boxes", "rotation");
        let sql = if has_decor && has_rot {
            "SELECT uid, page_index, x, y, text, color_hex, font_size, created_rev, deleted_rev, bold, width, underline, strikethrough, rotation
             FROM text_boxes ORDER BY uid ASC"
        } else if has_decor {
            "SELECT uid, page_index, x, y, text, color_hex, font_size, created_rev, deleted_rev, bold, width, underline, strikethrough, 0.0
             FROM text_boxes ORDER BY uid ASC"
        } else if is_v2 {
            "SELECT uid, page_index, x, y, text, color_hex, font_size, created_rev, deleted_rev, bold, width, 0, 0, 0.0
             FROM text_boxes ORDER BY uid ASC"
        } else {
            "SELECT id, page_index, x, y, text, color_hex, font_size, created_rev, deleted_rev, 0, 0.0, 0, 0, 0.0
             FROM text_boxes ORDER BY id ASC"
        };
        let mut stmt = conn.prepare(sql).map_err(|e| format!("Error leyendo textos: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let raw_id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let deleted: Option<i64> = row.get(8).map_err(|e| e.to_string())?;
            text_boxes.push(TextBoxData {
                uid: assign(raw_id),
                page_index: row.get(1).map_err(|e| e.to_string())?,
                x: row.get(2).map_err(|e| e.to_string())?,
                y: row.get(3).map_err(|e| e.to_string())?,
                text: row.get(4).map_err(|e| e.to_string())?,
                color_hex: row.get(5).map_err(|e| e.to_string())?,
                font_size: row.get(6).map_err(|e| e.to_string())?,
                created_rev: row.get::<_, i64>(7).map_err(|e| e.to_string())? as u64,
                deleted_rev: deleted.map(|d| d as u64),
                bold: row.get::<_, i64>(9).map_err(|e| e.to_string())? != 0,
                underline: row.get::<_, i64>(11).map_err(|e| e.to_string())? != 0,
                strikethrough: row.get::<_, i64>(12).map_err(|e| e.to_string())? != 0,
                width: row.get(10).map_err(|e| e.to_string())?,
                rotation: row.get(13).map_err(|e| e.to_string())?,
            });
        }
    }

    let mut images = Vec::new();
    let has_images_table: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'images'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false);
    if has_images_table {
        let has_rot = has_column(&conn, "images", "rotation");
        let sql = if has_rot {
            "SELECT uid, page_index, x, y, w, h, png_blob, created_rev, deleted_rev, rotation
             FROM images ORDER BY uid ASC"
        } else {
            "SELECT uid, page_index, x, y, w, h, png_blob, created_rev, deleted_rev, 0.0
             FROM images ORDER BY uid ASC"
        };
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("Error leyendo imágenes: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let raw_id: i64 = row.get(0).map_err(|e| e.to_string())?;
            let deleted: Option<i64> = row.get(8).map_err(|e| e.to_string())?;
            let blob: Vec<u8> = row.get(6).map_err(|e| e.to_string())?;
            images.push(ImageData {
                uid: assign(raw_id),
                page_index: row.get(1).map_err(|e| e.to_string())?,
                x: row.get(2).map_err(|e| e.to_string())?,
                y: row.get(3).map_err(|e| e.to_string())?,
                w: row.get(4).map_err(|e| e.to_string())?,
                h: row.get(5).map_err(|e| e.to_string())?,
                png_bytes: Arc::new(blob),
                rotation: row.get(9).map_err(|e| e.to_string())?,
                created_rev: row.get::<_, i64>(7).map_err(|e| e.to_string())? as u64,
                deleted_rev: deleted.map(|d| d as u64),
            });
        }
    }

    let mut page_versions: Vec<PageVersion> = Vec::new();
    if is_v2 {
        let mut stmt = conn
            .prepare(
                "SELECT rev, page_id, source, template, width, height FROM pages ORDER BY rev ASC, position ASC",
            )
            .map_err(|e| format!("Error leyendo páginas: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let rev = row.get::<_, i64>(0).map_err(|e| e.to_string())? as u64;
            let info = PageInfo {
                id: row.get(1).map_err(|e| e.to_string())?,
                source: row.get(2).map_err(|e| e.to_string())?,
                template: PageTemplate::from_u8(row.get(3).map_err(|e| e.to_string())?),
                width: row.get(4).map_err(|e| e.to_string())?,
                height: row.get(5).map_err(|e| e.to_string())?,
            };
            match page_versions.last_mut() {
                Some(v) if v.rev == rev => v.pages.push(info),
                _ => page_versions.push(PageVersion { rev, pages: vec![info] }),
            }
        }
    }
    if page_versions.is_empty() {
        // Archivos v1: página i ↔ id i. Las páginas de PDF toman su tamaño real al abrir el PDF.
        let has_pdf = pdf_path.is_some();
        let pages = (0..page_count)
            .map(|i| PageInfo {
                id: i,
                source: has_pdf.then_some(i),
                template: page_template,
                width: BLANK_PAGE_SIZE.0,
                height: BLANK_PAGE_SIZE.1,
            })
            .collect();
        page_versions.push(PageVersion { rev: 0, pages });
    }

    let mut snap = NotebookSnapshot {
        title,
        pdf_path,
        pdf_blake3,
        page_count,
        page_template,
        page_paper,
        current_rev,
        max_rev,
        min_rev,
        next_uid: 0,
        page_versions,
        strokes,
        shapes,
        text_boxes,
        images,
        load_warnings: warnings,
    };
    let stored_next = parse_u64("next_uid").unwrap_or(0);
    snap.next_uid = stored_next.max(snap.compute_next_uid());

    // El estado "en disco" solo sirve para guardados incrementales si el archivo ya es v2
    // y no se omitió nada (si se omitió algo, el próximo guardado reescribe todo).
    let state = if is_v2 && corrupt == 0 {
        SavedState {
            strokes: snap.strokes.iter().map(|s| (s.uid, SavedStroke::of(s))).collect(),
            shapes: snap.shapes.iter().map(|s| (s.uid, s.clone())).collect(),
            text_boxes: snap.text_boxes.iter().map(|t| (t.uid, t.clone())).collect(),
            images: snap.images.iter().map(|im| (im.uid, image_key(im))).collect(),
            pages: snap.page_versions.clone(),
        }
    } else {
        SavedState::default()
    };
    Ok((snap, state))
}

/// Abre un `.notebook` (ver [`load_notebook_with_state`]).
pub fn load_notebook(path: &Path) -> Result<NotebookSnapshot, String> {
    load_notebook_with_state(path).map(|(s, _)| s)
}

/// Lee solo el hash del PDF vinculado y su ruta (rápido: no carga los trazos).
pub fn read_notebook_pdf_link(path: &Path) -> Option<(Option<String>, Option<String>)> {
    let conn = Connection::open(path).ok()?;
    let get = |k: &str| -> Option<String> {
        conn.query_row("SELECT value FROM metadata WHERE key = ?1", params![k], |r| r.get(0))
            .ok()
    };
    Some((get("pdf_path"), get("pdf_blake3")))
}

/// Actualiza la ruta del PDF vinculado sin tocar el resto (PDF movido o restaurado de un respaldo).
pub fn relink_notebook_pdf(path: &Path, pdf_path: &Path) -> Result<(), String> {
    let conn = open_conn(path)?;
    conn.execute(
        "INSERT OR REPLACE INTO metadata (key, value) VALUES ('pdf_path', ?1)",
        params![pdf_path.to_string_lossy().to_string()],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("graphite_core_tests");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join(format!("{name}-{}.notebook", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn stroke(uid: u64, page: u32, rev: u64) -> StrokeData {
        StrokeData {
            uid,
            page_index: page,
            color_hex: 0xFF0000,
            base_width: 2.0,
            style: 0,
            points: Arc::new(vec![
                PointData { x: 1.0, y: 2.0, pressure: 0.5 },
                PointData { x: 3.0, y: 4.0, pressure: 0.7 },
            ]),
            created_rev: rev,
            deleted_rev: None,
        }
    }

    fn sample() -> NotebookSnapshot {
        NotebookSnapshot {
            title: "Prueba ñ".into(),
            page_count: 2,
            current_rev: 3,
            max_rev: 3,
            next_uid: 10,
            page_versions: vec![PageVersion {
                rev: 0,
                pages: vec![PageInfo::blank(0, PageTemplate::Ruled), PageInfo::blank(1, PageTemplate::Dotted)],
            }],
            strokes: vec![stroke(1, 0, 1), stroke(2, 1, 2)],
            shapes: vec![ShapeData {
                uid: 3,
                page_index: 0,
                kind: 4,
                x1: 0.0,
                y1: 0.0,
                x2: 10.0,
                y2: 10.0,
                color_hex: 0x00FF00,
                stroke_width: 2.0,
                fill_hex: Some(0x123456),
                dashed: true,
                rotation: 0.5,
                created_rev: 3,
                deleted_rev: None,
            }],
            text_boxes: vec![TextBoxData {
                uid: 4,
                page_index: 1,
                x: 5.0,
                y: 6.0,
                text: "hola 😀".into(),
                color_hex: 0,
                font_size: 18.0,
                bold: true,
                underline: true,
                strikethrough: true,
                width: 200.0,
                rotation: 0.25,
                created_rev: 2,
                deleted_rev: None,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn roundtrip_v2() {
        let p = temp_path("roundtrip");
        let snap = sample();
        save_notebook(&p, &snap).unwrap();
        let (loaded, _) = load_notebook_with_state(&p).unwrap();
        assert_eq!(loaded.title, snap.title);
        assert_eq!(loaded.strokes, snap.strokes);
        assert_eq!(loaded.shapes, snap.shapes);
        assert_eq!(loaded.text_boxes, snap.text_boxes);
        assert_eq!(loaded.page_versions, snap.page_versions);
        assert_eq!(loaded.next_uid, 10);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn incremental_save_applies_diffs() {
        let p = temp_path("incremental");
        let mut snap = sample();
        let state = save_notebook(&p, &snap).unwrap();
        // borrar uno, marcar otro como borrado, agregar uno nuevo, cambiar texto y páginas
        snap.strokes.remove(0);
        snap.strokes[0].deleted_rev = Some(4);
        snap.strokes.push(stroke(11, 0, 4));
        snap.text_boxes[0].text = "chau".into();
        snap.page_versions.push(PageVersion { rev: 4, pages: vec![PageInfo::blank(1, PageTemplate::Grid)] });
        let state2 = save_notebook_incremental(&p, &snap, Some(&state)).unwrap();
        let (loaded, _) = load_notebook_with_state(&p).unwrap();
        assert_eq!(loaded.strokes, snap.strokes);
        assert_eq!(loaded.text_boxes[0].text, "chau");
        assert_eq!(loaded.page_versions.len(), 2);
        // Guardar sin cambios no debe fallar
        save_notebook_incremental(&p, &snap, Some(&state2)).unwrap();
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn incremental_save_notices_moved_or_recolored_strokes() {
        let p = temp_path("moved");
        let mut snap = sample();
        save_notebook(&p, &snap).unwrap();
        let (_, state) = {
            // Mismo recorrido que la app: abrir y seguir guardando sobre ese estado
            let (loaded, state) = load_notebook_with_state(&p).unwrap();
            snap = loaded.clone();
            (loaded, state)
        };
        // Un arrastre conserva uid, revisión y cantidad de puntos: solo cambian las posiciones
        let moved: Vec<PointData> = snap.strokes[0].points.iter().map(|q| PointData { x: q.x + 50.0, ..*q }).collect();
        snap.strokes[0].points = Arc::new(moved);
        snap.strokes[1].color_hex = 0x00AA00;
        let state = save_notebook_incremental(&p, &snap, Some(&state)).unwrap();
        let (loaded, _) = load_notebook_with_state(&p).unwrap();
        assert_eq!(loaded.strokes, snap.strokes);
        // Marcar como borrado sin tocar los puntos sigue siendo un cambio menor
        snap.strokes[0].deleted_rev = Some(9);
        assert!(state.strokes[&1].same_content(&snap.strokes[0]));
        save_notebook_incremental(&p, &snap, Some(&state)).unwrap();
        let (loaded, _) = load_notebook_with_state(&p).unwrap();
        assert_eq!(loaded.strokes, snap.strokes);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn reads_v1_files_and_reports_corruption() {
        let p = temp_path("v1");
        {
            let conn = Connection::open(&p).unwrap();
            conn.execute_batch(
                "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE strokes (id INTEGER PRIMARY KEY AUTOINCREMENT, page_index INTEGER NOT NULL, color_hex INTEGER NOT NULL, base_width REAL NOT NULL, style INTEGER NOT NULL, points_blob BLOB NOT NULL, created_rev INTEGER NOT NULL, deleted_rev INTEGER);
                 CREATE TABLE shapes (id INTEGER PRIMARY KEY AUTOINCREMENT, page_index INTEGER NOT NULL, kind INTEGER NOT NULL, x1 REAL NOT NULL, y1 REAL NOT NULL, x2 REAL NOT NULL, y2 REAL NOT NULL, color_hex INTEGER NOT NULL, stroke_width REAL NOT NULL, created_rev INTEGER NOT NULL, deleted_rev INTEGER);
                 CREATE TABLE text_boxes (id INTEGER PRIMARY KEY AUTOINCREMENT, page_index INTEGER NOT NULL, x REAL NOT NULL, y REAL NOT NULL, text TEXT NOT NULL, color_hex INTEGER NOT NULL, font_size REAL NOT NULL, created_rev INTEGER NOT NULL, deleted_rev INTEGER);
                 INSERT INTO metadata VALUES ('schema_version','1'),('title','Viejo'),('page_count','3'),('current_rev','2'),('max_rev','2');
                 INSERT INTO shapes (page_index, kind, x1, y1, x2, y2, color_hex, stroke_width, created_rev) VALUES (1, 2, 0, 0, 5, 5, 255, 2, 1);
                 INSERT INTO text_boxes (page_index, x, y, text, color_hex, font_size, created_rev) VALUES (2, 1, 1, 'hola', 0, 16, 2);",
            )
            .unwrap();
            let good = postcard::to_allocvec(&vec![PointData { x: 1.0, y: 1.0, pressure: 0.5 }]).unwrap();
            conn.execute(
                "INSERT INTO strokes (page_index, color_hex, base_width, style, points_blob, created_rev) VALUES (0, 0, 2, 0, ?1, 1)",
                params![good],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO strokes (page_index, color_hex, base_width, style, points_blob, created_rev) VALUES (0, 0, 2, 0, ?1, 1)",
                params![vec![0xFFu8; 3]],
            )
            .unwrap();
        }
        let (snap, state) = load_notebook_with_state(&p).unwrap();
        assert_eq!(snap.title, "Viejo");
        assert_eq!(snap.strokes.len(), 1);
        assert_eq!(snap.load_warnings.len(), 1);
        assert_eq!(snap.page_versions[0].pages.len(), 3);
        let mut uids: Vec<u64> = snap.strokes.iter().map(|s| s.uid).collect();
        uids.extend(snap.shapes.iter().map(|s| s.uid));
        uids.extend(snap.text_boxes.iter().map(|s| s.uid));
        let unique: std::collections::HashSet<_> = uids.iter().collect();
        assert_eq!(unique.len(), uids.len());
        // Guardar migra a v2
        save_notebook_incremental(&p, &snap, Some(&state)).unwrap();
        let (again, _) = load_notebook_with_state(&p).unwrap();
        assert_eq!(again.shapes.len(), 1);
        assert_eq!(again.text_boxes[0].text, "hola");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn rejects_newer_schema() {
        let p = temp_path("future");
        {
            let conn = Connection::open(&p).unwrap();
            conn.execute_batch(
                "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO metadata VALUES ('schema_version','99'),('title','x');",
            )
            .unwrap();
        }
        assert!(load_notebook(&p).is_err());
        let _ = std::fs::remove_file(&p);
    }
}
