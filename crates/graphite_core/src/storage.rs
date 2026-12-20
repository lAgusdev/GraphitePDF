use std::path::Path;

use rusqlite::{Connection, params};

use crate::model::{
    NotebookSnapshot, PagePaper, PageTemplate, PointData, ShapeData, StrokeData, TextBoxData,
};

const SCHEMA_VERSION: &str = "1";

fn init_schema(conn: &Connection) -> Result<(), String> {
    // Sin WAL para mantener un único archivo `.cuaderno` limpio y portable
    conn.execute_batch(
        "
        PRAGMA journal_mode = DELETE;
        PRAGMA synchronous = NORMAL;

        CREATE TABLE IF NOT EXISTS metadata (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS strokes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            page_index INTEGER NOT NULL,
            color_hex INTEGER NOT NULL,
            base_width REAL NOT NULL,
            style INTEGER NOT NULL,
            points_blob BLOB NOT NULL,
            created_rev INTEGER NOT NULL,
            deleted_rev INTEGER
        );

        CREATE TABLE IF NOT EXISTS shapes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            page_index INTEGER NOT NULL,
            kind INTEGER NOT NULL,
            x1 REAL NOT NULL,
            y1 REAL NOT NULL,
            x2 REAL NOT NULL,
            y2 REAL NOT NULL,
            color_hex INTEGER NOT NULL,
            stroke_width REAL NOT NULL,
            created_rev INTEGER NOT NULL,
            deleted_rev INTEGER
        );

        CREATE TABLE IF NOT EXISTS text_boxes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            page_index INTEGER NOT NULL,
            x REAL NOT NULL,
            y REAL NOT NULL,
            text TEXT NOT NULL,
            color_hex INTEGER NOT NULL,
            font_size REAL NOT NULL,
            created_rev INTEGER NOT NULL,
            deleted_rev INTEGER
        );
        ",
    )
    .map_err(|e| format!("Error inicializando esquema SQLite: {e}"))
}

/// Guarda el cuaderno completo en una sola transacción atómica (una fila por trazo + BLOB `postcard`).
pub fn save_notebook(path: &Path, snap: &NotebookSnapshot) -> Result<(), String> {
    let mut conn =
        Connection::open(path).map_err(|e| format!("No se pudo abrir/crear .cuaderno: {e}"))?;
    init_schema(&conn)?;

    let tx = conn
        .transaction()
        .map_err(|e| format!("Error iniciando transacción SQLite: {e}"))?;

    tx.execute("DELETE FROM metadata", [])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM strokes", [])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM shapes", [])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM text_boxes", [])
        .map_err(|e| e.to_string())?;

    let set_meta = |k: &str, v: &str| -> Result<(), String> {
        tx.execute(
            "INSERT INTO metadata (key, value) VALUES (?1, ?2)",
            params![k, v],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    };

    set_meta("schema_version", SCHEMA_VERSION)?;
    set_meta("title", &snap.title)?;
    set_meta("page_count", &snap.page_count.to_string())?;
    set_meta("page_template", &snap.page_template.to_u8().to_string())?;
    set_meta("page_paper", &snap.page_paper.to_u8().to_string())?;
    set_meta("current_rev", &snap.current_rev.to_string())?;
    set_meta("max_rev", &snap.max_rev.to_string())?;
    if let Some(pdf_path) = &snap.pdf_path {
        set_meta("pdf_path", pdf_path)?;
    }
    if let Some(hash) = &snap.pdf_blake3 {
        set_meta("pdf_blake3", hash)?;
    }

    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO strokes (page_index, color_hex, base_width, style, points_blob, created_rev, deleted_rev)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .map_err(|e| e.to_string())?;
        for s in &snap.strokes {
            let blob = postcard::to_allocvec(&s.points)
                .map_err(|e| format!("Error serializando puntos: {e}"))?;
            stmt.execute(params![
                s.page_index,
                s.color_hex,
                s.base_width,
                s.style,
                blob,
                s.created_rev as i64,
                s.deleted_rev.map(|r| r as i64),
            ])
            .map_err(|e| e.to_string())?;
        }
    }

    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO shapes (page_index, kind, x1, y1, x2, y2, color_hex, stroke_width, created_rev, deleted_rev)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .map_err(|e| e.to_string())?;
        for sh in &snap.shapes {
            stmt.execute(params![
                sh.page_index,
                sh.kind,
                sh.x1,
                sh.y1,
                sh.x2,
                sh.y2,
                sh.color_hex,
                sh.stroke_width,
                sh.created_rev as i64,
                sh.deleted_rev.map(|r| r as i64),
            ])
            .map_err(|e| e.to_string())?;
        }
    }

    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO text_boxes (page_index, x, y, text, color_hex, font_size, created_rev, deleted_rev)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .map_err(|e| e.to_string())?;
        for tb in &snap.text_boxes {
            stmt.execute(params![
                tb.page_index,
                tb.x,
                tb.y,
                &tb.text,
                tb.color_hex,
                tb.font_size,
                tb.created_rev as i64,
                tb.deleted_rev.map(|r| r as i64),
            ])
            .map_err(|e| e.to_string())?;
        }
    }

    tx.commit()
        .map_err(|e| format!("Error guardando transacción SQLite: {e}"))
}

/// Abre un `.cuaderno` desde SQLite y reconstruye trazos, formas, textos e historial de revisiones.
pub fn load_notebook(path: &Path) -> Result<NotebookSnapshot, String> {
    let conn = Connection::open(path).map_err(|e| format!("No se pudo abrir .cuaderno: {e}"))?;

    let get_meta = |key: &str| -> Option<String> {
        conn.query_row(
            "SELECT value FROM metadata WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .ok()
    };

    let title = get_meta("title").unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Cuaderno")
            .to_string()
    });
    let pdf_path = get_meta("pdf_path");
    let pdf_blake3 = get_meta("pdf_blake3");
    let page_count = get_meta("page_count")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
    let current_rev = get_meta("current_rev")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let max_rev = get_meta("max_rev")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(current_rev);

    let mut strokes = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT page_index, color_hex, base_width, style, points_blob, created_rev, deleted_rev
                 FROM strokes ORDER BY id ASC",
            )
            .map_err(|e| format!("Error leyendo trazos: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                let blob: Vec<u8> = row.get(4)?;
                let points: Vec<PointData> = postcard::from_bytes(&blob).unwrap_or_default();
                let deleted: Option<i64> = row.get(6)?;
                Ok(StrokeData {
                    page_index: row.get(0)?,
                    color_hex: row.get(1)?,
                    base_width: row.get(2)?,
                    style: row.get(3)?,
                    points,
                    created_rev: row.get::<_, i64>(5)? as u64,
                    deleted_rev: deleted.map(|d| d as u64),
                })
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            strokes.push(r.map_err(|e| e.to_string())?);
        }
    }

    let mut shapes = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT page_index, kind, x1, y1, x2, y2, color_hex, stroke_width, created_rev, deleted_rev
                 FROM shapes ORDER BY id ASC",
            )
            .map_err(|e| format!("Error leyendo formas: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                let deleted: Option<i64> = row.get(9)?;
                Ok(ShapeData {
                    page_index: row.get(0)?,
                    kind: row.get(1)?,
                    x1: row.get(2)?,
                    y1: row.get(3)?,
                    x2: row.get(4)?,
                    y2: row.get(5)?,
                    color_hex: row.get(6)?,
                    stroke_width: row.get(7)?,
                    created_rev: row.get::<_, i64>(8)? as u64,
                    deleted_rev: deleted.map(|d| d as u64),
                })
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            shapes.push(r.map_err(|e| e.to_string())?);
        }
    }

    let mut text_boxes = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT page_index, x, y, text, color_hex, font_size, created_rev, deleted_rev
                 FROM text_boxes ORDER BY id ASC",
            )
            .map_err(|e| format!("Error leyendo textos: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                let deleted: Option<i64> = row.get(7)?;
                Ok(TextBoxData {
                    page_index: row.get(0)?,
                    x: row.get(1)?,
                    y: row.get(2)?,
                    text: row.get(3)?,
                    color_hex: row.get(4)?,
                    font_size: row.get(5)?,
                    created_rev: row.get::<_, i64>(6)? as u64,
                    deleted_rev: deleted.map(|d| d as u64),
                })
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            text_boxes.push(r.map_err(|e| e.to_string())?);
        }
    }

    let page_template = get_meta("page_template")
        .and_then(|v| v.parse::<u8>().ok())
        .map(PageTemplate::from_u8)
        .unwrap_or_default();
    let page_paper = get_meta("page_paper")
        .and_then(|v| v.parse::<u8>().ok())
        .map(PagePaper::from_u8)
        .unwrap_or_default();

    Ok(NotebookSnapshot {
        title,
        pdf_path,
        pdf_blake3,
        page_count,
        page_template,
        page_paper,
        current_rev,
        max_rev,
        strokes,
        shapes,
        text_boxes,
    })
}
