use std::time::{Duration, Instant};

use platform::{Color, Painter, Rect};

use crate::ink::dist_sq_point_to_segment;

const SHAPE_HOLD_DELAY: Duration = Duration::from_millis(350);

/// Tipos de formas geométricas disponibles en el popover de Formas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Line,
    Arrow,
    Rect,
    Circle,
}

impl ShapeKind {
    pub const fn label(self) -> &'static str {
        match self {
            ShapeKind::Line => "Línea",
            ShapeKind::Arrow => "Flecha",
            ShapeKind::Rect => "Cuadrado",
            ShapeKind::Circle => "Círculo",
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            ShapeKind::Line => 0,
            ShapeKind::Arrow => 1,
            ShapeKind::Rect => 2,
            ShapeKind::Circle => 3,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => ShapeKind::Arrow,
            2 => ShapeKind::Rect,
            3 => ShapeKind::Circle,
            _ => ShapeKind::Line,
        }
    }
}

/// Forma geométrica guardada en **coordenadas de página** (escala con el zoom y scroll).
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub page_index: u32,
    pub kind: ShapeKind,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub color_hex: u32,
    pub stroke_width: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

#[derive(Default)]
pub struct ShapeLayer {
    pub shapes: Vec<Shape>,
    pub active_shape: Option<Shape>,
    last_move_at: Option<Instant>,
    hold_anchor: Option<(f32, f32)>,
    snapped: bool,
}

impl ShapeLayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_drawing(&self) -> bool {
        self.active_shape.is_some()
    }

    pub fn begin(
        &mut self,
        page_index: u32,
        kind: ShapeKind,
        x: f32,
        y: f32,
        color_hex: u32,
        stroke_width: f32,
    ) {
        self.active_shape = Some(Shape {
            page_index,
            kind,
            x1: x,
            y1: y,
            x2: x,
            y2: y,
            color_hex,
            stroke_width,
            created_rev: 0,
            deleted_rev: None,
        });
        self.last_move_at = Some(Instant::now());
        self.hold_anchor = Some((x, y));
        self.snapped = false;
    }

    pub fn update(&mut self, page_index: u32, x: f32, y: f32, constrain: bool) -> bool {
        let Some(shape) = &mut self.active_shape else {
            return false;
        };
        if shape.page_index != page_index {
            return false;
        }

        if let Some((ax, ay)) = self.hold_anchor {
            let adx = x - ax;
            let ady = y - ay;
            if adx * adx + ady * ady > 8.0 * 8.0 {
                self.last_move_at = Some(Instant::now());
                self.hold_anchor = Some((x, y));
                self.snapped = false;
            }
        }

        if constrain || self.snapped {
            constrain_shape(shape, x, y);
        } else {
            shape.x2 = x;
            shape.y2 = y;
        }
        true
    }

    /// Si se mantiene quieto ≥350 ms al dibujar una forma, la ajusta a 45° o proporción 1:1 (cuadrado/círculo perfecto).
    pub fn check_hold_snap(&mut self) -> bool {
        if self.snapped {
            return false;
        }
        let Some(since) = self.last_move_at else {
            return false;
        };
        if since.elapsed() < SHAPE_HOLD_DELAY {
            return false;
        }
        let Some(shape) = &mut self.active_shape else {
            return false;
        };
        let dx = shape.x2 - shape.x1;
        let dy = shape.y2 - shape.y1;
        if dx * dx + dy * dy < 16.0 * 16.0 {
            return false;
        }
        let (x2, y2) = (shape.x2, shape.y2);
        constrain_shape(shape, x2, y2);
        self.snapped = true;
        true
    }

    pub fn end(&mut self, rev: u64) -> bool {
        self.last_move_at = None;
        self.hold_anchor = None;
        self.snapped = false;
        if let Some(mut shape) = self.active_shape.take() {
            let dx = shape.x2 - shape.x1;
            let dy = shape.y2 - shape.y1;
            // Evitar guardar formas diminutas por un clic accidental
            if dx * dx + dy * dy >= 9.0 {
                shape.created_rev = rev;
                shape.deleted_rev = None;
                self.shapes.push(shape);
                return true;
            }
        }
        false
    }

    pub fn truncate_after(&mut self, rev: u64) {
        self.shapes.retain(|s| s.created_rev <= rev);
        for s in &mut self.shapes {
            if s.deleted_rev.is_some_and(|d| d > rev) {
                s.deleted_rev = None;
            }
        }
    }

    /// Busca la forma visible más reciente en `(x, y)` (para la herramienta `Selector`).
    pub fn hit_test(&self, page_index: u32, x: f32, y: f32, rev: u64) -> Option<usize> {
        let r_sq = 12.0 * 12.0;
        for (i, s) in self.shapes.iter().enumerate().rev() {
            if s.page_index != page_index
                || !(s.created_rev <= rev && s.deleted_rev.is_none_or(|d| d > rev))
            {
                continue;
            }
            let hit = match s.kind {
                ShapeKind::Line | ShapeKind::Arrow => {
                    dist_sq_point_to_segment(x, y, s.x1, s.y1, s.x2, s.y2) <= r_sq
                }
                ShapeKind::Rect | ShapeKind::Circle => {
                    let min_x = s.x1.min(s.x2) - 8.0;
                    let max_x = s.x1.max(s.x2) + 8.0;
                    let min_y = s.y1.min(s.y2) - 8.0;
                    let max_y = s.y1.max(s.y2) + 8.0;
                    x >= min_x && x <= max_x && y >= min_y && y <= max_y
                }
            };
            if hit {
                return Some(i);
            }
        }
        None
    }

    pub fn move_by(&mut self, idx: usize, dx: f32, dy: f32) {
        if let Some(s) = self.shapes.get_mut(idx) {
            s.x1 += dx;
            s.y1 += dy;
            s.x2 += dx;
            s.y2 += dy;
        }
    }

    /// Redimensiona la forma arrastrando el tirador inferior derecho (o extremo final en líneas/flechas).
    pub fn resize_to(&mut self, idx: usize, px: f32, py: f32, constrain: bool) {
        let Some(s) = self.shapes.get_mut(idx) else {
            return;
        };
        match s.kind {
            ShapeKind::Line | ShapeKind::Arrow => {
                if constrain {
                    constrain_shape(s, px, py);
                } else {
                    s.x2 = px;
                    s.y2 = py;
                }
            }
            ShapeKind::Rect | ShapeKind::Circle => {
                let min_x = s.x1.min(s.x2);
                let min_y = s.y1.min(s.y2);
                s.x1 = min_x;
                s.y1 = min_y;
                let nx = px.max(min_x + 12.0);
                let ny = py.max(min_y + 12.0);
                if constrain {
                    constrain_shape(s, nx, ny);
                } else {
                    s.x2 = nx;
                    s.y2 = ny;
                }
            }
        }
    }

    pub fn bounds_of(&self, idx: usize) -> Option<Rect> {
        let s = self.shapes.get(idx)?;
        let min_x = s.x1.min(s.x2) - 6.0;
        let min_y = s.y1.min(s.y2) - 6.0;
        let w = (s.x2 - s.x1).abs() + 12.0;
        let h = (s.y2 - s.y1).abs() + 12.0;
        Some(Rect { x: min_x, y: min_y, w, h })
    }

    /// Borra cualquier forma visible en `rev` que intersecte `area` (para scribble-to-erase).
    pub fn erase_in_rect(&mut self, page_index: u32, area: Rect, rev: u64) -> bool {
        let mut erased = false;
        for s in &mut self.shapes {
            if s.page_index != page_index {
                continue;
            }
            if !(s.created_rev <= rev && s.deleted_rev.is_none_or(|d| d > rev)) {
                continue;
            }
            let min_x = s.x1.min(s.x2);
            let max_x = s.x1.max(s.x2);
            let min_y = s.y1.min(s.y2);
            let max_y = s.y1.max(s.y2);
            let intersects = max_x >= area.x
                && min_x <= area.x + area.w
                && max_y >= area.y
                && min_y <= area.y + area.h;
            if intersects {
                s.deleted_rev = Some(rev);
                erased = true;
            }
        }
        erased
    }

    /// Borra cualquier forma visible en `rev` (marcando `deleted_rev`, reversible con `Ctrl+Z`).
    pub fn erase_at(&mut self, page_index: u32, x: f32, y: f32, radius: f32, rev: u64) -> bool {
        let mut erased = false;
        for s in &mut self.shapes {
            if s.page_index != page_index {
                continue;
            }
            if !(s.created_rev <= rev && s.deleted_rev.is_none_or(|d| d > rev)) {
                continue;
            }
            let min_x = s.x1.min(s.x2) - radius;
            let max_x = s.x1.max(s.x2) + radius;
            let min_y = s.y1.min(s.y2) - radius;
            let max_y = s.y1.max(s.y2) + radius;
            if x >= min_x && x <= max_x && y >= min_y && y <= max_y {
                s.deleted_rev = Some(rev);
                erased = true;
            }
        }
        erased
    }

    pub fn draw_page(
        &self,
        painter: &Painter,
        page_index: u32,
        page_rect: Rect,
        src_w: f32,
        src_h: f32,
        rev: u64,
    ) {
        if src_w <= 0.0 || src_h <= 0.0 {
            return;
        }
        let scale_x = page_rect.w / src_w;
        let scale_y = page_rect.h / src_h;
        let scale_w = (scale_x + scale_y) * 0.5;

        let draw_one = |s: &Shape| {
            if s.page_index != page_index {
                return;
            }
            let sx1 = page_rect.x + s.x1 * scale_x;
            let sy1 = page_rect.y + s.y1 * scale_y;
            let sx2 = page_rect.x + s.x2 * scale_x;
            let sy2 = page_rect.y + s.y2 * scale_y;
            let color = Color::from_hex(s.color_hex);
            let width = (s.stroke_width * scale_w).max(1.0);

            match s.kind {
                ShapeKind::Line => {
                    painter.draw_line_round(sx1, sy1, sx2, sy2, width, color);
                }
                ShapeKind::Arrow => {
                    painter.draw_line_round(sx1, sy1, sx2, sy2, width, color);
                    let dx = sx2 - sx1;
                    let dy = sy2 - sy1;
                    let len = (dx * dx + dy * dy).sqrt();
                    if len > 4.0 {
                        let angle = dy.atan2(dx);
                        let head_len = (10.0 + width * 2.2).min(len * 0.45);
                        let spread = 0.48_f32; // ~27.5 grados
                        let hx1 = sx2 - head_len * (angle - spread).cos();
                        let hy1 = sy2 - head_len * (angle - spread).sin();
                        let hx2 = sx2 - head_len * (angle + spread).cos();
                        let hy2 = sy2 - head_len * (angle + spread).sin();
                        painter.draw_line_round(sx2, sy2, hx1, hy1, width, color);
                        painter.draw_line_round(sx2, sy2, hx2, hy2, width, color);
                    }
                }
                ShapeKind::Rect => {
                    let rect = Rect {
                        x: sx1.min(sx2),
                        y: sy1.min(sy2),
                        w: (sx2 - sx1).abs(),
                        h: (sy2 - sy1).abs(),
                    };
                    painter.stroke_rounded_rect(rect, 2.0, color, width);
                }
                ShapeKind::Circle => {
                    let rect = Rect {
                        x: sx1.min(sx2),
                        y: sy1.min(sy2),
                        w: (sx2 - sx1).abs(),
                        h: (sy2 - sy1).abs(),
                    };
                    painter.stroke_ellipse(rect, color, width);
                }
            }
        };

        for shape in &self.shapes {
            if shape.created_rev <= rev && shape.deleted_rev.is_none_or(|d| d > rev) {
                draw_one(shape);
            }
        }
        if let Some(active) = &self.active_shape {
            draw_one(active);
        }
    }
}

fn constrain_shape(shape: &mut Shape, x: f32, y: f32) {
    let dx = x - shape.x1;
    let dy = y - shape.y1;
    match shape.kind {
        ShapeKind::Line | ShapeKind::Arrow => {
            // Ajusta exactamente al múltiplo de 45° más cercano (0°, 45°, 90°, 135°, ...)
            let len = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx);
            let step = std::f32::consts::FRAC_PI_4;
            let snapped = (angle / step).round() * step;
            shape.x2 = shape.x1 + len * snapped.cos();
            shape.y2 = shape.y1 + len * snapped.sin();
        }
        ShapeKind::Rect | ShapeKind::Circle => {
            // Cuadrado o circunferencia perfecta (proporción 1:1)
            let side = dx.abs().max(dy.abs());
            let sx = if dx < 0.0 { -1.0 } else { 1.0 };
            let sy = if dy < 0.0 { -1.0 } else { 1.0 };
            shape.x2 = shape.x1 + side * sx;
            shape.y2 = shape.y1 + side * sy;
        }
    }
}

