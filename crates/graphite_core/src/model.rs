use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Tamaño de una hoja en blanco (A4 en unidades de página).
pub const BLANK_PAGE_SIZE: (f32, f32) = (595.0, 842.0);

/// Punto de tinta serializable en BLOB compacto con `postcard`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PointData {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}

/// Trazo de tinta. Los puntos de un trazo terminado no cambian nunca: se comparten con `Arc`
/// (copiar un cuaderno entero para guardarlo en segundo plano no duplica la memoria).
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeData {
    pub uid: u64,
    /// Identificador estable de la página (ver [`PageInfo::id`]).
    pub page_index: u32,
    pub color_hex: u32,
    pub base_width: f32,
    /// `0 = Pen`, `1 = Brush`, `2 = Highlighter`
    pub style: u8,
    pub points: Arc<Vec<PointData>>,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShapeData {
    pub uid: u64,
    pub page_index: u32,
    /// `0 = Line`, `1 = Arrow`, `2 = Rect`, `3 = Circle`, `4 = Triangle`, `5 = DoubleArrow`
    pub kind: u8,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub color_hex: u32,
    pub stroke_width: f32,
    /// Color de relleno (solo figuras cerradas).
    pub fill_hex: Option<u32>,
    pub dashed: bool,
    /// Rotación en radianes alrededor del centro (figuras cerradas).
    pub rotation: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextBoxData {
    pub uid: u64,
    pub page_index: u32,
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub color_hex: u32,
    pub font_size: f32,
    pub bold: bool,
    pub underline: bool,
    pub strikethrough: bool,
    /// Ancho de ajuste de línea en unidades de página (`0` = automático).
    pub width: f32,
    /// Rotación en radianes alrededor del centro del cuadro.
    pub rotation: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

/// Imagen pegada (captura de PDF o imagen del portapapeles), compartida con `Arc` para no duplicar bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageData {
    pub uid: u64,
    pub page_index: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub png_bytes: Arc<Vec<u8>>,
    /// Rotación en radianes alrededor del centro de la imagen.
    pub rotation: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

/// Diseño de hoja para cuadernos sin PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageTemplate {
    #[default]
    Blank,
    Ruled,
    Grid,
    Dotted,
}

impl PageTemplate {
    pub const ALL: [PageTemplate; 4] = [
        PageTemplate::Blank,
        PageTemplate::Ruled,
        PageTemplate::Grid,
        PageTemplate::Dotted,
    ];

    pub const fn to_u8(self) -> u8 {
        match self {
            PageTemplate::Blank => 0,
            PageTemplate::Ruled => 1,
            PageTemplate::Grid => 2,
            PageTemplate::Dotted => 3,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => PageTemplate::Ruled,
            2 => PageTemplate::Grid,
            3 => PageTemplate::Dotted,
            _ => PageTemplate::Blank,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            PageTemplate::Blank => "Lisa",
            PageTemplate::Ruled => "Rayada",
            PageTemplate::Grid => "Cuadriculada",
            PageTemplate::Dotted => "Punteada",
        }
    }

    pub const fn label_en(self) -> &'static str {
        match self {
            PageTemplate::Blank => "Plain",
            PageTemplate::Ruled => "Ruled",
            PageTemplate::Grid => "Grid",
            PageTemplate::Dotted => "Dotted",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            PageTemplate::Blank => PageTemplate::Ruled,
            PageTemplate::Ruled => PageTemplate::Grid,
            PageTemplate::Grid => PageTemplate::Dotted,
            PageTemplate::Dotted => PageTemplate::Blank,
        }
    }
}

/// Color de fondo de la hoja en cuadernos (independiente del tema Claro/Oscuro de la app; no afecta PDFs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PagePaper {
    #[default]
    Dark,
    Light,
}

impl PagePaper {
    pub const fn to_u8(self) -> u8 {
        match self {
            PagePaper::Dark => 0,
            PagePaper::Light => 1,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => PagePaper::Light,
            _ => PagePaper::Dark,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            PagePaper::Dark => "Oscura",
            PagePaper::Light => "Blanca",
        }
    }

    pub const fn label_en(self) -> &'static str {
        match self {
            PagePaper::Dark => "Dark",
            PagePaper::Light => "White",
        }
    }
}

/// Una página del documento con identidad estable (las anotaciones la referencian por `id`,
/// así se pueden insertar, borrar o reordenar páginas sin reescribir los trazos).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageInfo {
    pub id: u32,
    /// Página del PDF de origen que se muestra de fondo (`None` = hoja en blanco).
    pub source: Option<u32>,
    pub template: PageTemplate,
    /// Tamaño en unidades de página (DIPs para páginas de PDF).
    pub width: f32,
    pub height: f32,
}

impl PageInfo {
    pub fn blank(id: u32, template: PageTemplate) -> Self {
        Self {
            id,
            source: None,
            template,
            width: BLANK_PAGE_SIZE.0,
            height: BLANK_PAGE_SIZE.1,
        }
    }
}

/// Lista de páginas vigente desde la revisión `rev` (historial para deshacer cambios de páginas).
#[derive(Debug, Clone, PartialEq)]
pub struct PageVersion {
    pub rev: u64,
    pub pages: Vec<PageInfo>,
}

/// Devuelve la lista de páginas vigente en la revisión `rev`.
pub fn pages_at(versions: &[PageVersion], rev: u64) -> Option<&PageVersion> {
    versions.iter().filter(|v| v.rev <= rev).max_by_key(|v| v.rev)
}

/// Fotografía completa de un `.notebook` (metadatos, PDF vinculado e historial por revisiones).
#[derive(Debug, Clone, Default)]
pub struct NotebookSnapshot {
    pub title: String,
    pub pdf_path: Option<String>,
    pub pdf_blake3: Option<String>,
    /// Cantidad de páginas vigentes (compatibilidad con archivos v1).
    pub page_count: u32,
    /// Diseño por defecto para hojas nuevas.
    pub page_template: PageTemplate,
    pub page_paper: PagePaper,
    pub current_rev: u64,
    pub max_rev: u64,
    /// Revisión más antigua a la que se puede deshacer (historial compactado).
    pub min_rev: u64,
    pub next_uid: u64,
    /// Historial de la lista de páginas. Vacío en archivos v1 (se reconstruye al abrir).
    pub page_versions: Vec<PageVersion>,
    pub strokes: Vec<StrokeData>,
    pub shapes: Vec<ShapeData>,
    pub text_boxes: Vec<TextBoxData>,
    pub images: Vec<ImageData>,
    /// Problemas no fatales encontrados al abrir (p. ej. trazos dañados que se omitieron).
    pub load_warnings: Vec<String>,
}

impl NotebookSnapshot {
    /// Primer uid libre (mayor a todos los existentes).
    pub fn compute_next_uid(&self) -> u64 {
        let max_s = self.strokes.iter().map(|s| s.uid).max().unwrap_or(0);
        let max_sh = self.shapes.iter().map(|s| s.uid).max().unwrap_or(0);
        let max_t = self.text_boxes.iter().map(|s| s.uid).max().unwrap_or(0);
        let max_i = self.images.iter().map(|s| s.uid).max().unwrap_or(0);
        max_s.max(max_sh).max(max_t).max(max_i) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_at_picks_latest_not_after_rev() {
        let v = vec![
            PageVersion { rev: 0, pages: vec![PageInfo::blank(0, PageTemplate::Blank)] },
            PageVersion {
                rev: 5,
                pages: vec![
                    PageInfo::blank(0, PageTemplate::Blank),
                    PageInfo::blank(1, PageTemplate::Grid),
                ],
            },
        ];
        assert_eq!(pages_at(&v, 3).unwrap().pages.len(), 1);
        assert_eq!(pages_at(&v, 5).unwrap().pages.len(), 2);
        assert_eq!(pages_at(&v, 99).unwrap().pages.len(), 2);
    }

    #[test]
    fn template_roundtrip() {
        for t in PageTemplate::ALL {
            assert_eq!(PageTemplate::from_u8(t.to_u8()), t);
        }
    }
}

/// Margen interno de los cuadros de texto (unidades de página).
pub const TEXT_PAD: f32 = 6.0;
/// Ancho automático máximo antes de ajustar líneas (unidades de página).
pub const TEXT_AUTO_MAX_WIDTH: f32 = 420.0;
/// Ancho mínimo de texto (unidades de página).
pub const TEXT_MIN_WIDTH: f32 = 40.0;

/// Ancho de ajuste de línea de un cuadro de texto (`0` = sin ajuste). `natural_width` es el ancho
/// del texto en una sola línea por párrafo.
pub fn text_wrap_width(width: f32, natural_width: f32) -> f32 {
    if width > 0.0 {
        (width - 2.0 * TEXT_PAD).max(TEXT_MIN_WIDTH)
    } else if natural_width > TEXT_AUTO_MAX_WIDTH {
        TEXT_AUTO_MAX_WIDTH
    } else {
        0.0
    }
}

/// Líneas y puntos de una plantilla de hoja, en unidades de página (iguales en pantalla y PDF).
#[derive(Debug, Default, Clone)]
pub struct TemplateGeometry {
    pub lines: Vec<((f32, f32), (f32, f32))>,
    pub dots: Vec<(f32, f32)>,
}

impl PageTemplate {
    pub fn geometry(self, w: f32, h: f32) -> TemplateGeometry {
        let mut g = TemplateGeometry::default();
        match self {
            PageTemplate::Blank => {}
            PageTemplate::Ruled => {
                let mut y = 64.0;
                while y <= h - 32.0 {
                    g.lines.push(((24.0, y), (w - 24.0, y)));
                    y += 28.0;
                }
            }
            PageTemplate::Grid => {
                let step = 24.0;
                let mut x = step;
                while x <= w - step * 0.5 {
                    g.lines.push(((x, 8.0), (x, h - 8.0)));
                    x += step;
                }
                let mut y = step;
                while y <= h - step * 0.5 {
                    g.lines.push(((8.0, y), (w - 8.0, y)));
                    y += step;
                }
            }
            PageTemplate::Dotted => {
                let step = 24.0;
                let mut y = step;
                while y <= h - step * 0.5 {
                    let mut x = step;
                    while x <= w - step * 0.5 {
                        g.dots.push((x, y));
                        x += step;
                    }
                    y += step;
                }
            }
        }
        g
    }
}
