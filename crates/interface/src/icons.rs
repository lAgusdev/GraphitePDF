use canvas::{PenStyle, ShapeKind};
use platform::{Color, Painter, Rect};

use crate::toolbar::Tool;

/// Dibuja una sombra suave multicapa debajo de paneles y pills flotantes (estilo Windows 11).
pub fn draw_soft_shadow(painter: &Painter, rect: Rect, radius: f32, is_dark: bool) {
    let base_alpha = if is_dark { 0.22 } else { 0.08 };
    for (i, expand) in [6.0_f32, 3.0, 1.0].iter().enumerate() {
        let a = base_alpha * match i {
            0 => 0.35,
            1 => 0.65,
            _ => 1.0,
        };
        painter.fill_rounded_rect(
            Rect {
                x: rect.x - expand * 0.5,
                y: rect.y + expand * 0.75,
                w: rect.w + expand,
                h: rect.h + expand * 0.6,
            },
            radius + expand * 0.4,
            Color::from_hex_alpha(0x000000, a),
        );
    }
}

/// Sombra ancha y difusa para las hojas: las separa del fondo sin necesidad de un borde.
pub fn draw_page_shadow(painter: &Painter, rect: Rect, is_dark: bool) {
    let alpha = if is_dark { 0.10 } else { 0.028 };
    for spread in [9.0_f32, 6.5, 4.5, 2.8, 1.4, 0.6] {
        painter.fill_rounded_rect(
            Rect {
                x: rect.x - spread,
                y: rect.y - spread * 0.45,
                w: rect.w + spread * 2.0,
                h: rect.h + spread * 1.75,
            },
            6.0 + spread,
            Color::from_hex_alpha(0x000000, alpha),
        );
    }
}

/// Íconos de la interfaz: SVG en `app/resources/icons/ui/`, incrustados en el ejecutable y
/// dibujados con el motor SVG de Direct2D (nítidos a cualquier escala). Usan `currentColor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Brush,
    Capture,
    Check,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    Close,
    ColorAdd,
    Copy,
    Cut,
    Duplicate,
    Edit,
    Eraser,
    EraserPartial,
    EraserWhole,
    Export,
    Eyedropper,
    FitHeight,
    FitWidth,
    Highlighter,
    Import,
    Minus,
    Moon,
    NewNotebook,
    Notebook,
    OpenDocument,
    Pages,
    Paste,
    Pen,
    Plus,
    Present,
    Redo,
    Save,
    Scribble,
    Select,
    ShapeArrow,
    ShapeCircle,
    ShapeDash,
    ShapeDoubleArrow,
    ShapeFill,
    ShapeLine,
    ShapeRect,
    ShapeTriangle,
    Sidebar,
    Snap,
    Stabilizer,
    Star,
    Straighten,
    Sun,
    Text,
    Trash,
    Undo,
}

impl Icon {
    fn source(self) -> &'static str {
        match self {
            Icon::Brush => include_str!("../../../app/resources/icons/ui/brush.svg"),
            Icon::Capture => include_str!("../../../app/resources/icons/ui/capture.svg"),
            Icon::Check => include_str!("../../../app/resources/icons/ui/check.svg"),
            Icon::ChevronDown => include_str!("../../../app/resources/icons/ui/chevron-down.svg"),
            Icon::ChevronLeft => include_str!("../../../app/resources/icons/ui/chevron-left.svg"),
            Icon::ChevronRight => include_str!("../../../app/resources/icons/ui/chevron-right.svg"),
            Icon::Close => include_str!("../../../app/resources/icons/ui/close.svg"),
            Icon::ColorAdd => include_str!("../../../app/resources/icons/ui/color-add.svg"),
            Icon::Copy => include_str!("../../../app/resources/icons/ui/copy.svg"),
            Icon::Cut => include_str!("../../../app/resources/icons/ui/cut.svg"),
            Icon::Duplicate => include_str!("../../../app/resources/icons/ui/duplicate.svg"),
            Icon::Edit => include_str!("../../../app/resources/icons/ui/edit.svg"),
            Icon::Eraser => include_str!("../../../app/resources/icons/ui/eraser.svg"),
            Icon::EraserPartial => include_str!("../../../app/resources/icons/ui/eraser-partial.svg"),
            Icon::EraserWhole => include_str!("../../../app/resources/icons/ui/eraser-whole.svg"),
            Icon::Export => include_str!("../../../app/resources/icons/ui/export.svg"),
            Icon::Eyedropper => include_str!("../../../app/resources/icons/ui/eyedropper.svg"),
            Icon::FitHeight => include_str!("../../../app/resources/icons/ui/fit-height.svg"),
            Icon::FitWidth => include_str!("../../../app/resources/icons/ui/fit-width.svg"),
            Icon::Highlighter => include_str!("../../../app/resources/icons/ui/highlighter.svg"),
            Icon::Import => include_str!("../../../app/resources/icons/ui/import.svg"),
            Icon::Minus => include_str!("../../../app/resources/icons/ui/minus.svg"),
            Icon::Moon => include_str!("../../../app/resources/icons/ui/moon.svg"),
            Icon::NewNotebook => include_str!("../../../app/resources/icons/ui/new-notebook.svg"),
            Icon::Notebook => include_str!("../../../app/resources/icons/ui/notebook.svg"),
            Icon::OpenDocument => include_str!("../../../app/resources/icons/ui/open-document.svg"),
            Icon::Pages => include_str!("../../../app/resources/icons/ui/pages.svg"),
            Icon::Paste => include_str!("../../../app/resources/icons/ui/paste.svg"),
            Icon::Pen => include_str!("../../../app/resources/icons/ui/pen.svg"),
            Icon::Plus => include_str!("../../../app/resources/icons/ui/plus.svg"),
            Icon::Present => include_str!("../../../app/resources/icons/ui/present.svg"),
            Icon::Redo => include_str!("../../../app/resources/icons/ui/redo.svg"),
            Icon::Save => include_str!("../../../app/resources/icons/ui/save.svg"),
            Icon::Scribble => include_str!("../../../app/resources/icons/ui/scribble.svg"),
            Icon::Select => include_str!("../../../app/resources/icons/ui/select.svg"),
            Icon::ShapeArrow => include_str!("../../../app/resources/icons/ui/shape-arrow.svg"),
            Icon::ShapeCircle => include_str!("../../../app/resources/icons/ui/shape-circle.svg"),
            Icon::ShapeDash => include_str!("../../../app/resources/icons/ui/shape-dash.svg"),
            Icon::ShapeDoubleArrow => include_str!("../../../app/resources/icons/ui/shape-double-arrow.svg"),
            Icon::ShapeFill => include_str!("../../../app/resources/icons/ui/shape-fill.svg"),
            Icon::ShapeLine => include_str!("../../../app/resources/icons/ui/shape-line.svg"),
            Icon::ShapeRect => include_str!("../../../app/resources/icons/ui/shape-rect.svg"),
            Icon::ShapeTriangle => include_str!("../../../app/resources/icons/ui/shape-triangle.svg"),
            Icon::Sidebar => include_str!("../../../app/resources/icons/ui/sidebar.svg"),
            Icon::Snap => include_str!("../../../app/resources/icons/ui/snap.svg"),
            Icon::Stabilizer => include_str!("../../../app/resources/icons/ui/stabilizer.svg"),
            Icon::Star => include_str!("../../../app/resources/icons/ui/star.svg"),
            Icon::Straighten => include_str!("../../../app/resources/icons/ui/straighten.svg"),
            Icon::Sun => include_str!("../../../app/resources/icons/ui/sun.svg"),
            Icon::Text => include_str!("../../../app/resources/icons/ui/text.svg"),
            Icon::Trash => include_str!("../../../app/resources/icons/ui/trash.svg"),
            Icon::Undo => include_str!("../../../app/resources/icons/ui/undo.svg"),
        }
    }
}

/// Lado del ícono dibujado dentro de su botón (DIPs).
pub const ICON_SIZE: f32 = 20.0;

/// Dibuja `icon` centrado en `rect` con el tamaño estándar.
pub fn draw_icon(painter: &Painter, icon: Icon, rect: Rect, color: Color) {
    draw_icon_sized(painter, icon, rect, ICON_SIZE, color);
}

/// Dibuja `icon` centrado en `rect` con lado `size`.
pub fn draw_icon_sized(painter: &Painter, icon: Icon, rect: Rect, size: f32, color: Color) {
    let side = size.min(rect.w).min(rect.h);
    let r = Rect {
        x: rect.x + (rect.w - side) * 0.5,
        y: rect.y + (rect.h - side) * 0.5,
        w: side,
        h: side,
    };
    painter.draw_svg(icon.source(), 24.0, r, color);
}

/// Ícono para cada tipo de punta (`Lápiz`, `Pincel`, `Resaltador`).
pub fn draw_pen_style_icon(painter: &Painter, style: PenStyle, rect: Rect, color: Color) {
    let icon = match style {
        PenStyle::Pen => Icon::Pen,
        PenStyle::Brush => Icon::Brush,
        PenStyle::Highlighter => Icon::Highlighter,
    };
    draw_icon(painter, icon, rect, color);
}

/// Ícono para cada figura.
pub fn draw_shape_icon(painter: &Painter, kind: ShapeKind, rect: Rect, color: Color) {
    let icon = match kind {
        ShapeKind::Line => Icon::ShapeLine,
        ShapeKind::Arrow => Icon::ShapeArrow,
        ShapeKind::DoubleArrow => Icon::ShapeDoubleArrow,
        ShapeKind::Rect => Icon::ShapeRect,
        ShapeKind::Circle => Icon::ShapeCircle,
        ShapeKind::Triangle => Icon::ShapeTriangle,
    };
    draw_icon(painter, icon, rect, color);
}

/// Ícono dinámico de cada herramienta de la pill superior.
pub fn draw_tool_icon(
    painter: &Painter,
    tool: Tool,
    pen_style: PenStyle,
    shape_kind: ShapeKind,
    rect: Rect,
    color: Color,
) {
    match tool {
        Tool::Select => draw_icon(painter, Icon::Select, rect, color),
        Tool::Pen => draw_pen_style_icon(painter, pen_style, rect, color),
        Tool::Eraser => draw_icon(painter, Icon::Eraser, rect, color),
        Tool::Text => draw_icon(painter, Icon::Text, rect, color),
        Tool::Shapes => draw_shape_icon(painter, shape_kind, rect, color),
    }
}

/// Sol (en modo oscuro, para pasar a claro) o Luna (en modo claro, para pasar a oscuro).
pub fn draw_theme_icon(painter: &Painter, is_dark: bool, rect: Rect, color: Color) {
    draw_icon(painter, if is_dark { Icon::Sun } else { Icon::Moon }, rect, color);
}

/// Íconos de las 3 tarjetas de la pantalla de Inicio.
pub fn draw_home_icon(painter: &Painter, kind: u8, rect: Rect, color: Color) {
    let icon = match kind {
        0 => Icon::NewNotebook,
        1 => Icon::OpenDocument,
        _ => Icon::Notebook,
    };
    draw_icon_sized(painter, icon, rect, 22.0, color);
}

pub fn draw_straighten_icon(painter: &Painter, rect: Rect, color: Color) {
    draw_icon(painter, Icon::Straighten, rect, color);
}

pub fn draw_scribble_icon(painter: &Painter, rect: Rect, color: Color) {
    draw_icon(painter, Icon::Scribble, rect, color);
}

pub fn draw_snap_shape_icon(painter: &Painter, rect: Rect, color: Color) {
    draw_icon(painter, Icon::Snap, rect, color);
}

pub fn draw_import_icon(painter: &Painter, rect: Rect, color: Color) {
    draw_icon(painter, Icon::Import, rect, color);
}

pub fn draw_export_icon(painter: &Painter, rect: Rect, color: Color) {
    draw_icon(painter, Icon::Export, rect, color);
}

pub fn draw_undo_icon(painter: &Painter, rect: Rect, color: Color) {
    draw_icon(painter, Icon::Undo, rect, color);
}

pub fn draw_redo_icon(painter: &Painter, rect: Rect, color: Color) {
    draw_icon(painter, Icon::Redo, rect, color);
}

/// Ícono vectorial dinámico de diseño de hoja: refleja Lisa / Rayada / Cuadriculada y fondo Oscuro / Blanco.
pub fn draw_page_design_icon(
    painter: &Painter,
    rect: Rect,
    color: Color,
    template_u8: u8,
    paper_light: bool,
) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    let box_r = Rect {
        x: cx - 6.5,
        y: cy - 6.5,
        w: 13.0,
        h: 13.0,
    };
    if paper_light {
        painter.fill_rounded_rect(box_r, 2.2, Color::from_hex(0xFFFFFF));
    } else {
        painter.fill_rounded_rect(box_r, 2.2, Color::from_hex(0x141418));
    }
    painter.stroke_rounded_rect(box_r, 2.2, color, 1.3);

    let line_c = if paper_light {
        Color::from_hex_alpha(0x18181B, 0.55)
    } else {
        Color::from_hex_alpha(0xFFFFFF, 0.55)
    };
    match template_u8 {
        1 => {
            // Rayada
            painter.draw_line_round(box_r.x + 2.5, cy - 3.0, box_r.x + box_r.w - 2.5, cy - 3.0, 1.0, line_c);
            painter.draw_line_round(box_r.x + 2.5, cy, box_r.x + box_r.w - 2.5, cy, 1.0, line_c);
            painter.draw_line_round(box_r.x + 2.5, cy + 3.0, box_r.x + box_r.w - 2.5, cy + 3.0, 1.0, line_c);
        }
        2 => {
            // Cuadriculada
            painter.draw_line_round(cx - 2.2, box_r.y + 1.5, cx - 2.2, box_r.y + box_r.h - 1.5, 1.0, line_c);
            painter.draw_line_round(cx + 2.2, box_r.y + 1.5, cx + 2.2, box_r.y + box_r.h - 1.5, 1.0, line_c);
            painter.draw_line_round(box_r.x + 1.5, cy - 2.2, box_r.x + box_r.w - 1.5, cy - 2.2, 1.0, line_c);
            painter.draw_line_round(box_r.x + 1.5, cy + 2.2, box_r.x + box_r.w - 1.5, cy + 2.2, 1.0, line_c);
        }
        3 => {
            // Punteada
            for dy in [-3.0_f32, 0.0, 3.0] {
                for dx in [-3.0_f32, 0.0, 3.0] {
                    painter.fill_circle(cx + dx, cy + dy, 0.85, line_c);
                }
            }
        }
        _ => {} // Lisa
    }
}
