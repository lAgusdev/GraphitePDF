use canvas::{PenStyle, ShapeKind};
use platform::{Color, Painter, Rect, TextAlign};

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

/// Ícono vectorial para cada tipo de punta (`Lápiz`, `Pincel`, `Resaltador`).
pub fn draw_pen_style_icon(painter: &Painter, style: PenStyle, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;

    match style {
        PenStyle::Pen => {
            // Lápiz fino diagonal con punta
            painter.draw_line_round(cx - 5.5, cy + 5.5, cx + 5.5, cy - 5.5, 2.0, color);
            painter.draw_line_round(cx - 7.0, cy + 7.0, cx - 4.0, cy + 4.0, 1.3, color);
            painter.draw_line_round(cx + 3.0, cy - 7.0, cx + 7.0, cy - 3.0, 1.8, color);
        }
        PenStyle::Brush => {
            // Pincel con mango y punta gota más gruesa
            painter.draw_line_round(cx - 2.0, cy + 2.0, cx + 6.0, cy - 6.0, 2.2, color);
            painter.fill_circle(cx - 4.0, cy + 4.0, 3.4, color);
            painter.draw_line_round(cx - 7.2, cy + 7.2, cx - 4.0, cy + 4.0, 2.0, color);
        }
        PenStyle::Highlighter => {
            // Resaltador biselado + subrayado translúcido debajo
            painter.draw_line_round(cx - 3.5, cy + 2.5, cx + 5.0, cy - 6.0, 4.2, color);
            painter.draw_line_round(
                cx - 7.0,
                cy + 6.5,
                cx + 6.5,
                cy + 6.5,
                2.4,
                Color { a: 0.45, ..color },
            );
        }
    }
}

/// Ícono vectorial para cada forma (`Línea`, `Flecha`, `Cuadrado`, `Círculo`).
pub fn draw_shape_icon(painter: &Painter, kind: ShapeKind, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;

    match kind {
        ShapeKind::Line => {
            painter.draw_line_round(cx - 6.5, cy + 5.5, cx + 6.5, cy - 5.5, 2.0, color);
        }
        ShapeKind::Arrow => {
            painter.draw_line_round(cx - 6.5, cy + 5.5, cx + 6.0, cy - 5.5, 1.9, color);
            painter.draw_line_round(cx + 6.0, cy - 5.5, cx + 0.5, cy - 5.5, 1.9, color);
            painter.draw_line_round(cx + 6.0, cy - 5.5, cx + 6.0, cy, 1.9, color);
        }
        ShapeKind::Rect => {
            painter.stroke_rounded_rect(
                Rect { x: cx - 6.5, y: cy - 6.0, w: 13.0, h: 12.0 },
                2.0,
                color,
                1.8,
            );
        }
        ShapeKind::Circle => {
            painter.stroke_circle(cx, cy, 6.5, color, 1.8);
        }
        ShapeKind::DoubleArrow => {
            painter.draw_line_round(cx - 6.0, cy + 5.5, cx + 6.0, cy - 5.5, 1.9, color);
            painter.draw_line_round(cx + 6.0, cy - 5.5, cx + 1.0, cy - 5.5, 1.9, color);
            painter.draw_line_round(cx + 6.0, cy - 5.5, cx + 6.0, cy - 0.5, 1.9, color);
            painter.draw_line_round(cx - 6.0, cy + 5.5, cx - 1.0, cy + 5.5, 1.9, color);
            painter.draw_line_round(cx - 6.0, cy + 5.5, cx - 6.0, cy + 0.5, 1.9, color);
        }
        ShapeKind::Triangle => {
            let pts = [(cx, cy - 6.5), (cx + 7.0, cy + 6.0), (cx - 7.0, cy + 6.0)];
            painter.stroke_polyline(&pts, 1.8, color, true, false);
        }
    }
}

/// Dibuja el ícono dinámico de cada herramienta de la pill superior.
pub fn draw_tool_icon(
    painter: &Painter,
    tool: Tool,
    pen_style: PenStyle,
    shape_kind: ShapeKind,
    rect: Rect,
    color: Color,
) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;

    match tool {
        Tool::Select => {
            painter.draw_line_round(cx - 4.5, cy - 7.0, cx - 4.5, cy + 6.0, 1.8, color);
            painter.draw_line_round(cx - 4.5, cy - 7.0, cx + 5.5, cy + 2.0, 1.8, color);
            painter.draw_line_round(cx - 4.5, cy + 6.0, cx - 0.5, cy + 2.5, 1.8, color);
            painter.draw_line_round(cx - 0.5, cy + 2.5, cx + 5.5, cy + 2.0, 1.8, color);
        }
        Tool::Pen => draw_pen_style_icon(painter, pen_style, rect, color),
        Tool::Eraser => {
            painter.stroke_rounded_rect(
                Rect { x: cx - 7.5, y: cy - 4.5, w: 15.0, h: 9.0 },
                2.2,
                color,
                1.8,
            );
            painter.draw_line_round(cx - 1.0, cy - 4.5, cx - 1.0, cy + 4.5, 1.6, color);
        }
        Tool::Text => {
            painter.draw_text("T", rect, 16.0, true, TextAlign::Center, color);
        }
        Tool::Shapes => draw_shape_icon(painter, shape_kind, rect, color),
    }
}

/// Ícono de Sol (en modo oscuro para pasar a claro) o Luna (en modo claro para pasar a oscuro).
pub fn draw_theme_icon(painter: &Painter, is_dark: bool, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    if is_dark {
        // Sol
        painter.fill_circle(cx, cy, 3.6, color);
        for i in 0..8 {
            let a = (i as f32) * std::f32::consts::FRAC_PI_4;
            painter.draw_line_round(
                cx + a.cos() * 5.6,
                cy + a.sin() * 5.6,
                cx + a.cos() * 7.4,
                cy + a.sin() * 7.4,
                1.4,
                color,
            );
        }
    } else {
        // Luna creciente
        painter.stroke_circle(cx, cy, 5.8, color, 1.8);
        painter.fill_circle(cx - 2.0, cy + 1.0, 3.2, color);
    }
}

/// Íconos vectoriales para las 3 tarjetas de la pantalla de Inicio.
pub fn draw_home_icon(painter: &Painter, kind: u8, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    match kind {
        0 => {
            // Hoja nueva con '+'
            painter.stroke_rounded_rect(
                Rect { x: cx - 7.0, y: cy - 9.0, w: 14.0, h: 18.0 },
                2.0,
                color,
                1.6,
            );
            painter.draw_line_round(cx - 3.5, cy, cx + 3.5, cy, 1.6, color);
            painter.draw_line_round(cx, cy - 3.5, cx, cy + 3.5, 1.6, color);
        }
        1 => {
            // Documento PDF con líneas
            painter.stroke_rounded_rect(
                Rect { x: cx - 7.0, y: cy - 9.0, w: 14.0, h: 18.0 },
                2.0,
                color,
                1.6,
            );
            painter.draw_line_round(cx - 4.0, cy - 3.0, cx + 4.0, cy - 3.0, 1.4, color);
            painter.draw_line_round(cx - 4.0, cy + 1.0, cx + 4.0, cy + 1.0, 1.4, color);
            painter.draw_line_round(cx - 4.0, cy + 5.0, cx + 1.5, cy + 5.0, 1.4, color);
        }
        _ => {
            // Cuaderno (.cuaderno) con espiral
            painter.stroke_rounded_rect(
                Rect { x: cx - 7.5, y: cy - 8.5, w: 15.0, h: 17.0 },
                2.5,
                color,
                1.6,
            );
            painter.draw_line_round(cx - 3.0, cy - 8.5, cx - 3.0, cy + 8.5, 1.4, color);
            painter.fill_circle(cx + 2.5, cy - 2.0, 2.0, color);
        }
    }
}

/// Ícono para el toggle Auto-recta (línea recta con dos puntos de anclaje).
pub fn draw_straighten_icon(painter: &Painter, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    painter.draw_line_round(cx - 6.0, cy + 5.0, cx + 6.0, cy - 5.0, 1.9, color);
    painter.fill_circle(cx - 6.0, cy + 5.0, 2.3, color);
    painter.fill_circle(cx + 6.0, cy - 5.0, 2.3, color);
}

/// Ícono para el toggle Tachar para borrar (zig-zag rápido).
pub fn draw_scribble_icon(painter: &Painter, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    let pts = [
        (cx - 7.0, cy - 4.0),
        (cx + 6.0, cy - 4.0),
        (cx - 6.0, cy),
        (cx + 7.0, cy),
        (cx - 5.0, cy + 4.5),
        (cx + 5.0, cy + 4.5),
    ];
    painter.draw_polyline_round(&pts, 1.7, color);
}

/// Ícono para el toggle Auto-ajuste de formas (escuadra / proporción 1:1).
pub fn draw_snap_shape_icon(painter: &Painter, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    painter.stroke_rounded_rect(
        Rect { x: cx - 6.5, y: cy - 6.5, w: 13.0, h: 13.0 },
        2.0,
        color,
        1.7,
    );
    painter.fill_circle(cx, cy, 2.0, color);
}

/// Ícono vectorial de Importar (bandeja + flecha entrando hacia abajo).
pub fn draw_import_icon(painter: &Painter, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    // Flecha vertical hacia abajo
    painter.draw_line_round(cx, cy - 8.5, cx, cy + 2.5, 1.9, color);
    painter.draw_polyline_round(
        &[(cx - 4.5, cy - 1.5), (cx, cy + 3.0), (cx + 4.5, cy - 1.5)],
        1.9,
        color,
    );
    // Bandeja inferior
    painter.draw_polyline_round(
        &[
            (cx - 8.0, cy + 3.5),
            (cx - 8.0, cy + 7.5),
            (cx + 8.0, cy + 7.5),
            (cx + 8.0, cy + 3.5),
        ],
        1.9,
        color,
    );
}

/// Ícono vectorial de Exportar (bandeja + flecha saliendo hacia arriba).
pub fn draw_export_icon(painter: &Painter, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    // Flecha vertical hacia arriba
    painter.draw_line_round(cx, cy + 2.5, cx, cy - 8.5, 1.9, color);
    painter.draw_polyline_round(
        &[(cx - 4.5, cy - 4.0), (cx, cy - 8.5), (cx + 4.5, cy - 4.0)],
        1.9,
        color,
    );
    // Bandeja inferior
    painter.draw_polyline_round(
        &[
            (cx - 8.0, cy + 3.5),
            (cx - 8.0, cy + 7.5),
            (cx + 8.0, cy + 7.5),
            (cx + 8.0, cy + 3.5),
        ],
        1.9,
        color,
    );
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
        _ => {} // Lisa
    }
}

/// Ícono vectorial de Deshacer (flecha curva hacia la izquierda).
pub fn draw_undo_icon(painter: &Painter, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    // Punta de flecha izquierda
    painter.draw_polyline_round(
        &[
            (cx - 2.5, cy - 6.0),
            (cx - 6.5, cy - 2.5),
            (cx - 2.5, cy + 1.0),
        ],
        1.8,
        color,
    );
    // Arco hacia la derecha y abajo
    painter.draw_polyline_round(
        &[
            (cx - 6.0, cy - 2.5),
            (cx + 2.5, cy - 2.5),
            (cx + 5.5, cy - 0.5),
            (cx + 6.0, cy + 2.5),
            (cx + 4.0, cy + 5.0),
            (cx + 0.5, cy + 5.5),
        ],
        1.8,
        color,
    );
}

/// Ícono vectorial de Rehacer (flecha curva hacia la derecha).
pub fn draw_redo_icon(painter: &Painter, rect: Rect, color: Color) {
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    // Punta de flecha derecha
    painter.draw_polyline_round(
        &[
            (cx + 2.5, cy - 6.0),
            (cx + 6.5, cy - 2.5),
            (cx + 2.5, cy + 1.0),
        ],
        1.8,
        color,
    );
    // Arco hacia la izquierda y abajo
    painter.draw_polyline_round(
        &[
            (cx + 6.0, cy - 2.5),
            (cx - 2.5, cy - 2.5),
            (cx - 5.5, cy - 0.5),
            (cx - 6.0, cy + 2.5),
            (cx - 4.0, cy + 5.0),
            (cx - 0.5, cy + 5.5),
        ],
        1.8,
        color,
    );
}

