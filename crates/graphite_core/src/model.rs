use serde::{Deserialize, Serialize};

/// Punto de tinta serializable en BLOB compacto con `postcard`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PointData {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
}

#[derive(Debug, Clone)]
pub struct StrokeData {
    pub page_index: u32,
    pub color_hex: u32,
    pub base_width: f32,
    /// `0 = Pen`, `1 = Brush`, `2 = Highlighter`
    pub style: u8,
    pub points: Vec<PointData>,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ShapeData {
    pub page_index: u32,
    /// `0 = Line`, `1 = Arrow`, `2 = Rect`, `3 = Circle`
    pub kind: u8,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub color_hex: u32,
    pub stroke_width: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct TextBoxData {
    pub page_index: u32,
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub color_hex: u32,
    pub font_size: f32,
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
}

impl PageTemplate {
    pub const fn to_u8(self) -> u8 {
        match self {
            PageTemplate::Blank => 0,
            PageTemplate::Ruled => 1,
            PageTemplate::Grid => 2,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => PageTemplate::Ruled,
            2 => PageTemplate::Grid,
            _ => PageTemplate::Blank,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            PageTemplate::Blank => "Lisa",
            PageTemplate::Ruled => "Rayada",
            PageTemplate::Grid => "Cuadriculada",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            PageTemplate::Blank => PageTemplate::Ruled,
            PageTemplate::Ruled => PageTemplate::Grid,
            PageTemplate::Grid => PageTemplate::Blank,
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
}

/// Fotografía completa de un `.notebook` (metadatos, PDF vinculado e historial por revisiones).
#[derive(Debug, Clone)]
pub struct NotebookSnapshot {
    pub title: String,
    pub pdf_path: Option<String>,
    pub pdf_blake3: Option<String>,
    pub page_count: u32,
    pub page_template: PageTemplate,
    pub page_paper: PagePaper,
    pub current_rev: u64,
    pub max_rev: u64,
    pub strokes: Vec<StrokeData>,
    pub shapes: Vec<ShapeData>,
    pub text_boxes: Vec<TextBoxData>,
}
