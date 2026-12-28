use std::time::{Duration, Instant};

use graphite_core::ShapeData;
use platform::{Color, Painter, Rect};

use crate::geometry::{
    Xform, dist_point_to_ellipse, dist_point_to_polyline, point_in_polygon, rotate_point,
    rotated_rect_bounds,
};

const SHAPE_HOLD_DELAY: Duration = Duration::from_millis(350);
/// Opacidad del relleno de figuras cerradas (igual en pantalla y en el PDF exportado).
pub const SHAPE_FILL_ALPHA: f32 = 0.3;

/// Tipos de formas geométricas disponibles en el popover de Formas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Line,
    Arrow,
    Rect,
    Circle,
    Triangle,
    DoubleArrow,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 6] = [
        ShapeKind::Line,
        ShapeKind::Arrow,
        ShapeKind::DoubleArrow,
        ShapeKind::Rect,
        ShapeKind::Circle,
        ShapeKind::Triangle,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            ShapeKind::Line => "Línea",
            ShapeKind::Arrow => "Flecha",
            ShapeKind::Rect => "Rectángulo",
            ShapeKind::Circle => "Elipse",
            ShapeKind::Triangle => "Triángulo",
            ShapeKind::DoubleArrow => "Doble flecha",
        }
    }

    pub const fn label_en(self) -> &'static str {
        match self {
            ShapeKind::Line => "Line",
            ShapeKind::Arrow => "Arrow",
            ShapeKind::Rect => "Rectangle",
            ShapeKind::Circle => "Ellipse",
            ShapeKind::Triangle => "Triangle",
            ShapeKind::DoubleArrow => "Double arrow",
        }
    }

    pub const fn is_closed(self) -> bool {
        matches!(self, ShapeKind::Rect | ShapeKind::Circle | ShapeKind::Triangle)
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            ShapeKind::Line => 0,
            ShapeKind::Arrow => 1,
            ShapeKind::Rect => 2,
            ShapeKind::Circle => 3,
            ShapeKind::Triangle => 4,
            ShapeKind::DoubleArrow => 5,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => ShapeKind::Arrow,
            2 => ShapeKind::Rect,
            3 => ShapeKind::Circle,
            4 => ShapeKind::Triangle,
            5 => ShapeKind::DoubleArrow,
            _ => ShapeKind::Line,
        }
    }
}

/// Forma geométrica guardada en **coordenadas de página** (escala con el zoom y scroll).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub uid: u64,
    pub page_index: u32,
    pub kind: ShapeKind,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub color_hex: u32,
    pub stroke_width: f32,
    pub fill_hex: Option<u32>,
    pub dashed: bool,
    /// Rotación en radianes alrededor del centro (figuras cerradas).
    pub rotation: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

impl Shape {
    pub fn from_data(d: ShapeData) -> Self {
        Self {
            uid: d.uid,
            page_index: d.page_index,
            kind: ShapeKind::from_u8(d.kind),
            x1: d.x1,
            y1: d.y1,
            x2: d.x2,
            y2: d.y2,
            color_hex: d.color_hex,
            stroke_width: d.stroke_width,
            fill_hex: d.fill_hex,
            dashed: d.dashed,
            rotation: d.rotation,
            created_rev: d.created_rev,
            deleted_rev: d.deleted_rev,
        }
    }

    pub fn to_data(&self) -> ShapeData {
        ShapeData {
            uid: self.uid,
            page_index: self.page_index,
            kind: self.kind.to_u8(),
            x1: self.x1,
            y1: self.y1,
            x2: self.x2,
            y2: self.y2,
            color_hex: self.color_hex,
            stroke_width: self.stroke_width,
            fill_hex: self.fill_hex,
            dashed: self.dashed,
            rotation: self.rotation,
            created_rev: self.created_rev,
            deleted_rev: self.deleted_rev,
        }
    }

    pub fn is_visible(&self, rev: u64) -> bool {
        self.created_rev <= rev && self.deleted_rev.is_none_or(|d| d > rev)
    }

    fn norm_rect(&self) -> Rect {
        Rect {
            x: self.x1.min(self.x2),
            y: self.y1.min(self.y2),
            w: (self.x2 - self.x1).abs(),
            h: (self.y2 - self.y1).abs(),
        }
    }

    /// Caja contenedora en unidades de página (incluye grosor, rotación y puntas de flecha).
    pub fn bounds(&self) -> Rect {
        let extra = self.stroke_width * 0.5
            + if matches!(self.kind, ShapeKind::Arrow | ShapeKind::DoubleArrow) {
                10.0 + self.stroke_width * 2.2
            } else {
                0.0
            };
        let base = if self.kind.is_closed() {
            rotated_rect_bounds(self.norm_rect(), self.rotation)
        } else {
            self.norm_rect()
        };
        base.inflate(extra + 1.0)
    }

    /// Vértices del triángulo (isósceles inscrito en la caja).
    pub fn triangle_points(&self) -> [(f32, f32); 3] {
        let r = self.norm_rect();
        // Si se dibujó de abajo hacia arriba, el vértice queda abajo
        if self.y2 < self.y1 {
            [(r.x + r.w * 0.5, r.y + r.h), (r.x + r.w, r.y), (r.x, r.y)]
        } else {
            [(r.x + r.w * 0.5, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)]
        }
    }

    /// Distancia de `(x, y)` al trazo de la forma (0 si cae dentro de una figura rellena).
    pub fn distance_to(&self, x: f32, y: f32) -> f32 {
        let r = self.norm_rect();
        let (x, y) = if self.kind.is_closed() && self.rotation.abs() > 1e-4 {
            rotate_point(x, y, r.x + r.w * 0.5, r.y + r.h * 0.5, -self.rotation)
        } else {
            (x, y)
        };
        match self.kind {
            ShapeKind::Line | ShapeKind::Arrow | ShapeKind::DoubleArrow => {
                dist_point_to_polyline(x, y, &[(self.x1, self.y1), (self.x2, self.y2)], false)
            }
            ShapeKind::Rect => {
                let poly = [(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)];
                if self.fill_hex.is_some() && point_in_polygon(x, y, &poly) {
                    0.0
                } else {
                    dist_point_to_polyline(x, y, &poly, true)
                }
            }
            ShapeKind::Triangle => {
                let poly = self.triangle_points();
                if self.fill_hex.is_some() && point_in_polygon(x, y, &poly) {
                    0.0
                } else {
                    dist_point_to_polyline(x, y, &poly, true)
                }
            }
            ShapeKind::Circle => {
                let (cx, cy, rx, ry) = (r.x + r.w * 0.5, r.y + r.h * 0.5, r.w * 0.5, r.h * 0.5);
                let inside = rx > 0.0
                    && ry > 0.0
                    && ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0;
                if self.fill_hex.is_some() && inside {
                    0.0
                } else {
                    dist_point_to_ellipse(x, y, cx, cy, rx, ry)
                }
            }
        }
    }

    pub fn hit(&self, x: f32, y: f32, tolerance: f32) -> bool {
        self.bounds().inflate(tolerance).contains(x, y)
            && self.distance_to(x, y) <= tolerance + self.stroke_width * 0.5
    }

    fn apply_xform(&mut self, xf: &Xform) {
        let (x1, y1) = xf.apply(self.x1, self.y1);
        let (x2, y2) = xf.apply(self.x2, self.y2);
        self.x1 = x1;
        self.y1 = y1;
        self.x2 = x2;
        self.y2 = y2;
        self.stroke_width = (self.stroke_width * xf.width_scale()).clamp(0.3, 120.0);
    }

    fn apply_rotation(&mut self, cx: f32, cy: f32, angle: f32) {
        if self.kind.is_closed() {
            let mx = (self.x1 + self.x2) * 0.5;
            let my = (self.y1 + self.y2) * 0.5;
            let (nx, ny) = rotate_point(mx, my, cx, cy, angle);
            let dx = nx - mx;
            let dy = ny - my;
            self.x1 += dx;
            self.y1 += dy;
            self.x2 += dx;
            self.y2 += dy;
            self.rotation = (self.rotation + angle).rem_euclid(std::f32::consts::TAU);
        } else {
            let (x1, y1) = rotate_point(self.x1, self.y1, cx, cy, angle);
            let (x2, y2) = rotate_point(self.x2, self.y2, cx, cy, angle);
            self.x1 = x1;
            self.y1 = y1;
            self.x2 = x2;
            self.y2 = y2;
        }
    }
}

#[derive(Default)]
pub struct ShapeLayer {
    pub shapes: Vec<Shape>,
    pub active_shape: Option<Shape>,
    last_move_at: Option<Instant>,
    hold_anchor: Option<(f32, f32)>,
    snapped: bool,
    screen_scale: f32,
}

impl ShapeLayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_data(data: Vec<ShapeData>) -> Self {
        Self {
            shapes: data.into_iter().map(Shape::from_data).collect(),
            ..Default::default()
        }
    }

    pub fn is_drawing(&self) -> bool {
        self.active_shape.is_some()
    }

    fn px(&self, screen_px: f32) -> f32 {
        screen_px / self.screen_scale.max(0.05)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        page_index: u32,
        kind: ShapeKind,
        x: f32,
        y: f32,
        color_hex: u32,
        stroke_width: f32,
        fill_hex: Option<u32>,
        dashed: bool,
        screen_scale: f32,
    ) {
        self.active_shape = Some(Shape {
            uid: 0,
            page_index,
            kind,
            x1: x,
            y1: y,
            x2: x,
            y2: y,
            color_hex,
            stroke_width,
            fill_hex: if kind.is_closed() { fill_hex } else { None },
            dashed,
            rotation: 0.0,
            created_rev: 0,
            deleted_rev: None,
        });
        self.screen_scale = screen_scale.max(0.05);
        self.last_move_at = Some(Instant::now());
        self.hold_anchor = Some((x, y));
        self.snapped = false;
    }

    pub fn update(&mut self, page_index: u32, x: f32, y: f32, constrain: bool) -> bool {
        let hold = self.px(8.0);
        let Some(shape) = &mut self.active_shape else {
            return false;
        };
        if shape.page_index != page_index {
            return false;
        }

        if let Some((ax, ay)) = self.hold_anchor {
            let adx = x - ax;
            let ady = y - ay;
            if adx * adx + ady * ady > hold * hold {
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

    /// Si se mantiene quieto ≥350 ms al dibujar una forma, la ajusta a 45° o proporción 1:1.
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
        let min = self.px(16.0);
        let Some(shape) = &mut self.active_shape else {
            return false;
        };
        let dx = shape.x2 - shape.x1;
        let dy = shape.y2 - shape.y1;
        if dx * dx + dy * dy < min * min {
            return false;
        }
        let (x2, y2) = (shape.x2, shape.y2);
        constrain_shape(shape, x2, y2);
        self.snapped = true;
        true
    }

    pub fn cancel(&mut self) {
        self.active_shape = None;
        self.last_move_at = None;
        self.hold_anchor = None;
        self.snapped = false;
    }

    pub fn end(&mut self, rev: u64, uid: u64) -> bool {
        let min = self.px(3.0);
        self.last_move_at = None;
        self.hold_anchor = None;
        self.snapped = false;
        if let Some(mut shape) = self.active_shape.take() {
            let dx = shape.x2 - shape.x1;
            let dy = shape.y2 - shape.y1;
            // Evitar guardar formas diminutas por un clic accidental
            if dx * dx + dy * dy >= min * min {
                shape.uid = uid;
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

    pub fn compact_before(&mut self, min_rev: u64) -> usize {
        let before = self.shapes.len();
        self.shapes.retain(|s| s.deleted_rev.is_none_or(|d| d > min_rev));
        before - self.shapes.len()
    }

    /// Forma visible más reciente bajo `(x, y)` (para el selector). `tolerance` en unidades de página.
    pub fn hit_test(&self, page_index: u32, x: f32, y: f32, rev: u64, tolerance: f32) -> Option<u64> {
        self.shapes
            .iter()
            .rev()
            .find(|s| s.page_index == page_index && s.is_visible(rev) && s.hit(x, y, tolerance))
            .map(|s| s.uid)
    }

    pub fn get(&self, uid: u64) -> Option<&Shape> {
        self.shapes.iter().find(|s| s.uid == uid)
    }

    pub fn bounds_of(&self, uids: &[u64]) -> Option<Rect> {
        self.shapes
            .iter()
            .filter(|s| uids.contains(&s.uid))
            .map(|s| s.bounds())
            .reduce(|a, b| a.union(&b))
    }

    /// Borra cualquier forma visible cuyo trazo pase por `area` (para scribble-to-erase).
    pub fn erase_in_rect(&mut self, page_index: u32, area: Rect, rev: u64) -> bool {
        let mut erased = false;
        let (cx, cy) = (area.x + area.w * 0.5, area.y + area.h * 0.5);
        let reach = (area.w.max(area.h)) * 0.5;
        for s in &mut self.shapes {
            if s.page_index != page_index || !s.is_visible(rev) || !s.bounds().intersects(&area) {
                continue;
            }
            if s.distance_to(cx, cy) <= reach {
                s.deleted_rev = Some(rev);
                erased = true;
            }
        }
        erased
    }

    /// Borra la forma cuyo contorno toca la goma (reversible con `Ctrl+Z`).
    pub fn erase_at(&mut self, page_index: u32, x: f32, y: f32, radius: f32, rev: u64) -> bool {
        let mut erased = false;
        self.shapes.retain_mut(|s| {
            if s.page_index != page_index || !s.is_visible(rev) || !s.hit(x, y, radius) {
                return true;
            }
            erased = true;
            if s.created_rev == rev {
                return false;
            }
            s.deleted_rev = Some(rev);
            true
        });
        erased
    }

    pub fn select_in_polygon(&self, page_index: u32, polygon: &[(f32, f32)], rev: u64) -> Vec<u64> {
        self.shapes
            .iter()
            .filter(|s| s.page_index == page_index && s.is_visible(rev))
            .filter(|s| {
                let r = s.norm_rect();
                let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
                point_in_polygon(s.x1, s.y1, polygon) && point_in_polygon(s.x2, s.y2, polygon)
                    || point_in_polygon(cx, cy, polygon) && s.kind.is_closed()
            })
            .map(|s| s.uid)
            .collect()
    }

    fn copy_on_write(&mut self, uid: u64, rev: u64, next_uid: &mut u64) -> Option<usize> {
        let idx = self.shapes.iter().position(|s| s.uid == uid && s.is_visible(rev))?;
        if self.shapes[idx].created_rev == rev {
            return Some(idx);
        }
        self.shapes[idx].deleted_rev = Some(rev);
        let mut copy = self.shapes[idx];
        copy.uid = *next_uid;
        *next_uid += 1;
        copy.created_rev = rev;
        copy.deleted_rev = None;
        self.shapes.push(copy);
        Some(self.shapes.len() - 1)
    }

    pub fn move_endpoint(
        &mut self,
        uid: u64,
        end_is_p2: bool,
        px: f32,
        py: f32,
        constrain: bool,
        rev: u64,
        next_uid: &mut u64,
    ) -> Option<u64> {
        let i = self.copy_on_write(uid, rev, next_uid)?;
        let s = &mut self.shapes[i];
        if end_is_p2 {
            if constrain {
                constrain_shape(s, px, py);
            } else {
                s.x2 = px;
                s.y2 = py;
            }
        } else if constrain {
            // Anclar en (x2, y2) y ajustar (x1, y1) a múltiplos de 45°
            let (ax, ay) = (s.x2, s.y2);
            let mut tmp = *s;
            tmp.x1 = ax;
            tmp.y1 = ay;
            constrain_shape(&mut tmp, px, py);
            s.x1 = tmp.x2;
            s.y1 = tmp.y2;
        } else {
            s.x1 = px;
            s.y1 = py;
        }
        Some(s.uid)
    }

    pub fn transform(&mut self, uids: &[u64], xf: &Xform, rev: u64, next_uid: &mut u64) -> Vec<u64> {
        let mut out = Vec::new();
        for &uid in uids {
            if let Some(i) = self.copy_on_write(uid, rev, next_uid) {
                self.shapes[i].apply_xform(xf);
                out.push(self.shapes[i].uid);
            }
        }
        out
    }

    pub fn rotate(
        &mut self,
        uids: &[u64],
        cx: f32,
        cy: f32,
        angle: f32,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::new();
        for &uid in uids {
            if let Some(i) = self.copy_on_write(uid, rev, next_uid) {
                self.shapes[i].apply_rotation(cx, cy, angle);
                out.push(self.shapes[i].uid);
            }
        }
        out
    }

    /// Cambia color, relleno y/o estilo de línea (copia-en-escritura, se puede deshacer).
    pub fn restyle(
        &mut self,
        uids: &[u64],
        color_hex: Option<u32>,
        fill: Option<Option<u32>>,
        dashed: Option<bool>,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::new();
        for &uid in uids {
            if let Some(i) = self.copy_on_write(uid, rev, next_uid) {
                let s = &mut self.shapes[i];
                if let Some(c) = color_hex {
                    s.color_hex = c;
                }
                if let Some(f) = fill
                    && s.kind.is_closed()
                {
                    s.fill_hex = f;
                }
                if let Some(d) = dashed {
                    s.dashed = d;
                }
                out.push(s.uid);
            }
        }
        out
    }

    pub fn delete(&mut self, uids: &[u64], rev: u64) -> bool {
        let mut any = false;
        self.shapes.retain_mut(|s| {
            if !uids.contains(&s.uid) || !s.is_visible(rev) {
                return true;
            }
            any = true;
            if s.created_rev == rev {
                return false;
            }
            s.deleted_rev = Some(rev);
            true
        });
        any
    }

    pub fn insert_copies(
        &mut self,
        sources: &[Shape],
        page_index: u32,
        xf: &Xform,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::new();
        for src in sources {
            let mut s = *src;
            s.apply_xform(xf);
            s.uid = *next_uid;
            *next_uid += 1;
            s.page_index = page_index;
            s.created_rev = rev;
            s.deleted_rev = None;
            out.push(s.uid);
            self.shapes.push(s);
        }
        out
    }

    pub fn duplicate_page(&mut self, from_page: u32, to_page: u32, rev: u64, next_uid: &mut u64) {
        let sources: Vec<Shape> = self
            .shapes
            .iter()
            .filter(|s| s.page_index == from_page && s.is_visible(rev))
            .copied()
            .collect();
        self.insert_copies(&sources, to_page, &Xform::identity(), rev, next_uid);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_page(
        &self,
        painter: &Painter,
        page_index: u32,
        page_rect: Rect,
        src_w: f32,
        src_h: f32,
        rev: u64,
        view: Rect,
    ) {
        if src_w <= 0.0 || src_h <= 0.0 {
            return;
        }
        let scale_x = page_rect.w / src_w;
        let scale_y = page_rect.h / src_h;
        let scale_w = (scale_x + scale_y) * 0.5;
        let to_screen = |x: f32, y: f32| (page_rect.x + x * scale_x, page_rect.y + y * scale_y);

        let draw_one = |s: &Shape| {
            if s.page_index != page_index {
                return;
            }
            let b = s.bounds();
            let (bx, by) = to_screen(b.x, b.y);
            // El margen cubre el grosor mínimo de 1 px y las puntas de flecha con poco zoom
            let on_screen = Rect { x: bx, y: by, w: b.w * scale_x, h: b.h * scale_y }.inflate(16.0);
            if !on_screen.intersects(&view) {
                return;
            }
            let (sx1, sy1) = to_screen(s.x1, s.y1);
            let (sx2, sy2) = to_screen(s.x2, s.y2);
            let color = Color::from_hex(s.color_hex);
            let width = (s.stroke_width * scale_w).max(1.0);
            let fill = s.fill_hex.map(|f| Color::from_hex_alpha(f, SHAPE_FILL_ALPHA));
            let rect = Rect {
                x: sx1.min(sx2),
                y: sy1.min(sy2),
                w: (sx2 - sx1).abs(),
                h: (sy2 - sy1).abs(),
            };

            match s.kind {
                ShapeKind::Line => {
                    painter.draw_line_styled(sx1, sy1, sx2, sy2, width, color, s.dashed);
                }
                ShapeKind::Arrow | ShapeKind::DoubleArrow => {
                    let head = arrow_head_len(width, ((sx2 - sx1).powi(2) + (sy2 - sy1).powi(2)).sqrt());
                    // La línea se acorta para que la punta quede nítida
                    let (lx1, ly1) = if s.kind == ShapeKind::DoubleArrow {
                        shorten(sx2, sy2, sx1, sy1, head * 0.7)
                    } else {
                        (sx1, sy1)
                    };
                    let (lx2, ly2) = shorten(sx1, sy1, sx2, sy2, head * 0.7);
                    painter.draw_line_styled(lx1, ly1, lx2, ly2, width, color, s.dashed);
                    if let Some(tri) = arrow_head(sx1, sy1, sx2, sy2, head) {
                        painter.fill_polygon(&tri, color);
                    }
                    if s.kind == ShapeKind::DoubleArrow
                        && let Some(tri) = arrow_head(sx2, sy2, sx1, sy1, head)
                    {
                        painter.fill_polygon(&tri, color);
                    }
                }
                ShapeKind::Rect => {
                    let cx = rect.x + rect.w * 0.5;
                    let cy = rect.y + rect.h * 0.5;
                    painter.with_rotation(cx, cy, s.rotation, || {
                        if let Some(f) = fill {
                            painter.fill_rect(rect, f);
                        }
                        painter.stroke_rect_styled(rect, color, width, s.dashed);
                    });
                }
                ShapeKind::Circle => {
                    let cx = rect.x + rect.w * 0.5;
                    let cy = rect.y + rect.h * 0.5;
                    painter.with_rotation(cx, cy, s.rotation, || {
                        if let Some(f) = fill {
                            painter.fill_ellipse(rect, f);
                        }
                        painter.stroke_ellipse_styled(rect, color, width, s.dashed);
                    });
                }
                ShapeKind::Triangle => {
                    let cx = rect.x + rect.w * 0.5;
                    let cy = rect.y + rect.h * 0.5;
                    let pts: Vec<(f32, f32)> =
                        s.triangle_points().iter().map(|&(x, y)| to_screen(x, y)).collect();
                    painter.with_rotation(cx, cy, s.rotation, || {
                        if let Some(f) = fill {
                            painter.fill_polygon(&pts, f);
                        }
                        painter.stroke_polyline(&pts, width, color, true, s.dashed);
                    });
                }
            }
        };

        for shape in &self.shapes {
            if shape.is_visible(rev) {
                draw_one(shape);
            }
        }
        if let Some(active) = &self.active_shape {
            draw_one(active);
        }
    }
}

/// Largo de la punta de flecha (proporcional al grosor, sin superar la mitad de la línea).
pub fn arrow_head_len(width: f32, line_len: f32) -> f32 {
    (10.0 + width * 2.6).min(line_len * 0.45)
}

fn shorten(x1: f32, y1: f32, x2: f32, y2: f32, by: f32) -> (f32, f32) {
    let len = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
    if len <= by + 0.01 {
        return (x2, y2);
    }
    let t = (len - by) / len;
    (x1 + (x2 - x1) * t, y1 + (y2 - y1) * t)
}

/// Triángulo de la punta en `(x2, y2)` apuntando desde `(x1, y1)`.
pub fn arrow_head(x1: f32, y1: f32, x2: f32, y2: f32, head_len: f32) -> Option<Vec<(f32, f32)>> {
    let dx = x2 - x1;
    let dy = y2 - y1;
    if dx * dx + dy * dy < 16.0 {
        return None;
    }
    let angle = dy.atan2(dx);
    let spread = 0.46_f32;
    Some(vec![
        (x2, y2),
        (x2 - head_len * (angle - spread).cos(), y2 - head_len * (angle - spread).sin()),
        (x2 - head_len * (angle + spread).cos(), y2 - head_len * (angle + spread).sin()),
    ])
}

fn constrain_shape(shape: &mut Shape, x: f32, y: f32) {
    let dx = x - shape.x1;
    let dy = y - shape.y1;
    if shape.kind.is_closed() {
        // Cuadrado, círculo o triángulo con proporción 1:1
        let side = dx.abs().max(dy.abs());
        let sx = if dx < 0.0 { -1.0 } else { 1.0 };
        let sy = if dy < 0.0 { -1.0 } else { 1.0 };
        shape.x2 = shape.x1 + side * sx;
        shape.y2 = shape.y1 + side * sy;
    } else {
        // Ajusta exactamente al múltiplo de 45° más cercano (0°, 45°, 90°, 135°, ...)
        let len = (dx * dx + dy * dy).sqrt();
        let angle = dy.atan2(dx);
        let step = std::f32::consts::FRAC_PI_4;
        let snapped = (angle / step).round() * step;
        shape.x2 = shape.x1 + len * snapped.cos();
        shape.y2 = shape.y1 + len * snapped.sin();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle(fill: Option<u32>) -> Shape {
        Shape {
            uid: 1,
            page_index: 0,
            kind: ShapeKind::Circle,
            x1: 0.0,
            y1: 0.0,
            x2: 200.0,
            y2: 200.0,
            color_hex: 0,
            stroke_width: 2.0,
            fill_hex: fill,
            dashed: false,
            rotation: 0.0,
            created_rev: 1,
            deleted_rev: None,
        }
    }

    #[test]
    fn erase_hits_outline_not_bounding_box() {
        let mut l = ShapeLayer::new();
        l.shapes.push(circle(None));
        // La esquina de la caja está lejos del contorno del círculo: no debe borrar
        assert!(!l.erase_at(0, 5.0, 5.0, 4.0, 2));
        // El centro tampoco (sin relleno)
        assert!(!l.erase_at(0, 100.0, 100.0, 4.0, 2));
        // Sobre el contorno sí
        assert!(l.erase_at(0, 200.0, 100.0, 4.0, 2));
    }

    #[test]
    fn filled_shapes_hit_inside() {
        let s = circle(Some(0xFF0000));
        assert!(s.hit(100.0, 100.0, 2.0));
    }

    #[test]
    fn restyle_and_undo() {
        let mut l = ShapeLayer::new();
        l.shapes.push(circle(None));
        let mut next = 5;
        let new = l.restyle(&[1], Some(0x00FF00), Some(Some(0x0000FF)), Some(true), 2, &mut next);
        assert_eq!(new, vec![5]);
        assert!(l.get(1).unwrap().is_visible(1));
        assert!(!l.get(1).unwrap().is_visible(2));
        assert_eq!(l.get(5).unwrap().fill_hex, Some(0x0000FF));
        assert!(l.get(5).unwrap().dashed);
    }
}
