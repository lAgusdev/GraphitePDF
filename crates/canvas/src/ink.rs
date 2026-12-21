use std::time::{Duration, Instant};

use platform::{Color, Painter, Rect};

/// Un punto de tinta guardado en **coordenadas de página** (independiente del zoom/scroll).
#[derive(Debug, Clone, Copy)]
pub struct InkPoint {
    pub x: f32,
    pub y: f32,
    /// Presión normalizada `0.0..=1.0`.
    pub pressure: f32,
}

/// Tipo de punta para la herramienta Lápiz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PenStyle {
    Pen,
    Brush,
    Highlighter,
}

impl PenStyle {
    pub const fn label(self) -> &'static str {
        match self {
            PenStyle::Pen => "Lápiz",
            PenStyle::Brush => "Pincel",
            PenStyle::Highlighter => "Resaltador",
        }
    }

    pub const fn alpha(self) -> f32 {
        match self {
            PenStyle::Pen => 1.0,
            PenStyle::Brush => 0.92,
            PenStyle::Highlighter => 0.35,
        }
    }

    pub const fn width_multiplier(self) -> f32 {
        match self {
            PenStyle::Pen => 1.0,
            PenStyle::Brush => 1.85,
            PenStyle::Highlighter => 4.2,
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            PenStyle::Pen => 0,
            PenStyle::Brush => 1,
            PenStyle::Highlighter => 2,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => PenStyle::Brush,
            2 => PenStyle::Highlighter,
            _ => PenStyle::Pen,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Stroke {
    pub page_index: u32,
    pub color_hex: u32,
    pub base_width: f32,
    pub style: PenStyle,
    pub points: Vec<InkPoint>,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

/// Filtro adaptativo *One Euro Filter* en 2D: elimina el micro-temblor al escribir lento
/// y mantiene latencia cero al mover rápido (0 heap allocations).
#[derive(Debug, Clone, Copy)]
struct OneEuroFilter2D {
    x_prev: f32,
    y_prev: f32,
    dx_prev: f32,
    dy_prev: f32,
    last_time: Instant,
}

impl OneEuroFilter2D {
    fn new(x: f32, y: f32) -> Self {
        Self {
            x_prev: x,
            y_prev: y,
            dx_prev: 0.0,
            dy_prev: 0.0,
            last_time: Instant::now(),
        }
    }

    fn alpha(dt: f32, cutoff: f32) -> f32 {
        let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff);
        1.0 / (1.0 + tau / dt)
    }

    fn filter(&mut self, x: f32, y: f32) -> (f32, f32) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_time).as_secs_f32().clamp(0.002, 0.1);
        self.last_time = now;

        let a_d = Self::alpha(dt, 1.0);
        let dx = (x - self.x_prev) / dt;
        let dy = (y - self.y_prev) / dt;
        let dx_hat = a_d * dx + (1.0 - a_d) * self.dx_prev;
        let dy_hat = a_d * dy + (1.0 - a_d) * self.dy_prev;
        self.dx_prev = dx_hat;
        self.dy_prev = dy_hat;

        let speed = dx_hat.hypot(dy_hat);
        let cutoff = 1.6 + 0.025 * speed;
        let a = Self::alpha(dt, cutoff);
        let x_hat = a * x + (1.0 - a) * self.x_prev;
        let y_hat = a * y + (1.0 - a) * self.y_prev;
        self.x_prev = x_hat;
        self.y_prev = y_hat;
        (x_hat, y_hat)
    }
}

/// Capa de tinta por cuaderno/PDF (100% Rust puro, sin `unsafe`).
#[derive(Default)]
pub struct InkLayer {
    pub strokes: Vec<Stroke>,
    pub active_stroke: Option<Stroke>,
    filter: Option<OneEuroFilter2D>,
    last_move_at: Option<Instant>,
    hold_anchor: Option<(f32, f32)>,
    snapped_straight: bool,
}

const HOLD_STRAIGHTEN_DELAY: Duration = Duration::from_millis(350);

impl InkLayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_drawing(&self) -> bool {
        self.active_stroke.is_some()
    }

    pub fn begin_stroke(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        pressure: f32,
        color_hex: u32,
        base_width: f32,
        style: PenStyle,
    ) {
        self.active_stroke = Some(Stroke {
            page_index,
            color_hex,
            base_width,
            style,
            points: vec![InkPoint { x, y, pressure }],
            created_rev: 0,
            deleted_rev: None,
        });
        self.filter = Some(OneEuroFilter2D::new(x, y));
        self.last_move_at = Some(Instant::now());
        self.hold_anchor = Some((x, y));
        self.snapped_straight = false;
    }

    pub fn push_point(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        pressure: f32,
        stabilize: bool,
    ) -> bool {
        let Some(stroke) = &mut self.active_stroke else {
            return false;
        };
        if stroke.page_index != page_index {
            return false;
        }

        // Si ya se enderezó al mantener quieto, arrastrar ajusta el extremo de la línea recta en vivo
        if self.snapped_straight {
            if let Some(first) = stroke.points.first().copied() {
                let (nx, ny) = snap_nearly_axis_aligned(first.x, first.y, x, y);
                let avg_p = stroke.points.last().map(|p| p.pressure).unwrap_or(pressure);
                stroke.points.truncate(1);
                stroke.points.push(InkPoint {
                    x: nx,
                    y: ny,
                    pressure: avg_p,
                });
                return true;
            }
        }

        let (fx, fy) = if stabilize && let Some(f) = &mut self.filter {
            f.filter(x, y)
        } else {
            (x, y)
        };

        if let Some((ax, ay)) = self.hold_anchor {
            let adx = fx - ax;
            let ady = fy - ay;
            if adx * adx + ady * ady > 8.0 * 8.0 {
                self.last_move_at = Some(Instant::now());
                self.hold_anchor = Some((fx, fy));
            }
        }

        if let Some(last) = stroke.points.last() {
            let dx = fx - last.x;
            let dy = fy - last.y;
            // Filtro mínimo para evitar duplicar puntos en el mismo lugar
            if dx * dx + dy * dy < 1.2 * 1.2 {
                return false;
            }
        }
        stroke.points.push(InkPoint { x: fx, y: fy, pressure });
        true
    }

    /// Extrae los trazos visibles de lápiz/pincel de una página junto con su bounding box `(min_x, min_y)`
    /// para reconocimiento de escritura a mano (Ink-to-Text).
    pub fn handwriting_strokes_on_page(
        &self,
        page_index: u32,
        current_rev: u64,
    ) -> (Vec<Vec<(f32, f32)>>, Option<(f32, f32)>) {
        let mut out = Vec::new();
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        for s in &self.strokes {
            if s.page_index != page_index
                || s.style == PenStyle::Highlighter
                || s.created_rev > current_rev
                || s.deleted_rev.is_some_and(|d| d <= current_rev)
            {
                continue;
            }
            let pts: Vec<(f32, f32)> = s.points.iter().map(|p| (p.x, p.y)).collect();
            if pts.len() >= 2 {
                for &(px, py) in &pts {
                    min_x = min_x.min(px);
                    min_y = min_y.min(py);
                }
                out.push(pts);
            }
        }
        let anchor = if min_x.is_finite() && min_y.is_finite() {
            Some((min_x, min_y))
        } else {
            None
        };
        (out, anchor)
    }

    /// Marca como borrados (reversibles con Ctrl+Z) los trazos de lápiz/pincel visibles de una página.
    pub fn soft_delete_handwriting_on_page(&mut self, page_index: u32, rev: u64) {
        for s in &mut self.strokes {
            if s.page_index == page_index
                && s.style != PenStyle::Highlighter
                && s.created_rev < rev
                && s.deleted_rev.is_none()
            {
                s.deleted_rev = Some(rev);
            }
        }
    }

    /// Si el usuario mantuvo la punta quieta ≥450 ms al final de un trazo, lo endereza a línea recta.
    pub fn check_hold_straighten(&mut self) -> bool {
        if self.snapped_straight {
            return false;
        }
        let Some(since) = self.last_move_at else {
            return false;
        };
        if since.elapsed() < HOLD_STRAIGHTEN_DELAY {
            return false;
        }
        let Some(stroke) = &mut self.active_stroke else {
            return false;
        };
        if stroke.points.len() < 3 {
            return false;
        }

        let first = stroke.points[0];
        let last = *stroke.points.last().unwrap();
        let dx = last.x - first.x;
        let dy = last.y - first.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 18.0 {
            return false;
        }

        // Promedio de presión para que la línea recta quede uniforme y prolija
        let avg_p =
            stroke.points.iter().map(|p| p.pressure).sum::<f32>() / stroke.points.len() as f32;
        let (nx, ny) = snap_nearly_axis_aligned(first.x, first.y, last.x, last.y);

        stroke.points = vec![
            InkPoint {
                x: first.x,
                y: first.y,
                pressure: avg_p,
            },
            InkPoint {
                x: nx,
                y: ny,
                pressure: avg_p,
            },
        ];
        self.snapped_straight = true;
        true
    }

    /// Detecta si el trazo en curso es un "tachón" (ida y vuelta rápido ≥4 cambios de dirección
    /// sobre una zona compacta) para activar el borrado por tachado (scribble-to-erase).
    pub fn take_if_scribble(&mut self) -> Option<(u32, Rect)> {
        let stroke = self.active_stroke.as_ref()?;
        if self.snapped_straight || stroke.style == PenStyle::Highlighter || stroke.points.len() < 12
        {
            return None;
        }

        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        let mut total_len = 0.0_f32;
        let mut reversals = 0_u32;
        let mut prev_dir: Option<(f32, f32)> = None;

        for p in &stroke.points {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }

        let mut anchor = stroke.points[0];
        for &p in &stroke.points[1..] {
            let dx = p.x - anchor.x;
            let dy = p.y - anchor.y;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist >= 6.0 {
                total_len += dist;
                let dir = (dx / dist, dy / dist);
                if let Some((px, py)) = prev_dir {
                    let dot = px * dir.0 + py * dir.1;
                    if dot < -0.35 {
                        reversals += 1;
                    }
                }
                prev_dir = Some(dir);
                anchor = p;
            }
        }

        let bw = (max_x - min_x).max(1.0);
        let bh = (max_y - min_y).max(1.0);
        let diag = (bw * bw + bh * bh).sqrt();

        // Un tachón recorre >3.2 veces la diagonal de su caja y tiene ≥4 giros bruscos ida y vuelta
        if reversals >= 4 && total_len >= 130.0 && (total_len / diag) >= 3.2 {
            let page_index = stroke.page_index;
            self.active_stroke = None;
            self.last_move_at = None;
            self.hold_anchor = None;
            self.snapped_straight = false;
            return Some((
                page_index,
                Rect {
                    x: min_x - 6.0,
                    y: min_y - 6.0,
                    w: bw + 12.0,
                    h: bh + 12.0,
                },
            ));
        }

        None
    }

    /// Borra todos los trazos visibles en `rev` que pasen por dentro de `area` (para scribble-to-erase).
    pub fn erase_in_rect(&mut self, page_index: u32, area: Rect, rev: u64) -> bool {
        let mut erased = false;
        for s in &mut self.strokes {
            if s.page_index != page_index {
                continue;
            }
            if !(s.created_rev <= rev && s.deleted_rev.is_none_or(|d| d > rev)) {
                continue;
            }
            if s.points.iter().any(|p| area.contains(p.x, p.y)) {
                s.deleted_rev = Some(rev);
                erased = true;
            }
        }
        erased
    }

    pub fn end_stroke(&mut self, rev: u64) -> bool {
        self.last_move_at = None;
        self.hold_anchor = None;
        self.snapped_straight = false;
        if let Some(mut stroke) = self.active_stroke.take() {
            if !stroke.points.is_empty() {
                stroke.created_rev = rev;
                stroke.deleted_rev = None;
                self.strokes.push(stroke);
                return true;
            }
        }
        false
    }

    /// Descarta historial futuro al hacer una acción nueva después de deshacer (`Ctrl+Z`).
    pub fn truncate_after(&mut self, rev: u64) {
        self.strokes.retain(|s| s.created_rev <= rev);
        for s in &mut self.strokes {
            if s.deleted_rev.is_some_and(|d| d > rev) {
                s.deleted_rev = None;
            }
        }
    }

    /// Borrador por trazo completo: marca `deleted_rev = Some(rev)` (reversible con `Ctrl+Z`).
    pub fn erase_at(&mut self, page_index: u32, x: f32, y: f32, radius: f32, rev: u64) -> bool {
        let mut erased = false;
        for s in &mut self.strokes {
            if s.page_index != page_index || s.points.is_empty() {
                continue;
            }
            if !(s.created_rev <= rev && s.deleted_rev.is_none_or(|d| d > rev)) {
                continue;
            }
            let hit_r = radius + s.base_width * s.style.width_multiplier() * 0.5;
            let r2 = hit_r * hit_r;
            let hit = if s.points.len() == 1 {
                let p = s.points[0];
                let dx = p.x - x;
                let dy = p.y - y;
                dx * dx + dy * dy <= r2
            } else {
                s.points.windows(2).any(|pair| {
                    dist_sq_point_to_segment(x, y, pair[0].x, pair[0].y, pair[1].x, pair[1].y) <= r2
                })
            };
            if hit {
                s.deleted_rev = Some(rev);
                erased = true;
            }
        }
        erased
    }

    /// Dibuja todos los trazos visibles en la revisión `rev` sobre `page_index`.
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

        let draw_one = |stroke: &Stroke| {
            if stroke.page_index != page_index || stroke.points.is_empty() {
                return;
            }
            let color = Color::from_hex_alpha(stroke.color_hex, stroke.style.alpha());
            let mult = stroke.style.width_multiplier();
            let pressure_factor = |p: f32| match stroke.style {
                PenStyle::Pen => 0.4 + 1.15 * p,
                PenStyle::Brush => 0.25 + 1.65 * p,
                PenStyle::Highlighter => 1.0, // El resaltador mantiene ancho parejo
            };

            if stroke.points.len() == 1 {
                let p = stroke.points[0];
                let sx = page_rect.x + p.x * scale_x;
                let sy = page_rect.y + p.y * scale_y;
                let r = (stroke.base_width * mult * pressure_factor(p.pressure) * scale_w) * 0.5;
                painter.fill_circle(sx, sy, r.max(0.8), color);
                return;
            }

            // El resaltador y los trazos de presión uniforme (ej. mouse o línea recta)
            // se dibujan en 1 sola pasada GPU como curva cuadrática de Bézier (sedosa y sin vértices).
            let (min_p, max_p) = stroke
                .points
                .iter()
                .fold((1.0_f32, 0.0_f32), |(lo, hi), p| (lo.min(p.pressure), hi.max(p.pressure)));
            let uniform_pressure = (max_p - min_p) < 0.06;

            if stroke.style == PenStyle::Highlighter || uniform_pressure {
                let avg_p = (min_p + max_p) * 0.5;
                let width = (stroke.base_width * mult * pressure_factor(avg_p) * scale_w).max(0.9);
                let screen_pts: Vec<(f32, f32)> = stroke
                    .points
                    .iter()
                    .map(|p| (page_rect.x + p.x * scale_x, page_rect.y + p.y * scale_y))
                    .collect();
                painter.draw_smooth_curve(&screen_pts, width, color);
                return;
            }

            // Con presión variable real (Surface Pen), evaluamos curvas cuadráticas suaves
            // por tramos de 3 sub-segmentos sin guardar puntos extra en RAM.
            let n = stroke.points.len();
            let to_screen = |p: InkPoint| (page_rect.x + p.x * scale_x, page_rect.y + p.y * scale_y);
            let mut prev_pt = to_screen(stroke.points[0]);
            let mut prev_p = stroke.points[0].pressure;

            for i in 1..n {
                let ctrl = to_screen(stroke.points[i]);
                let ctrl_p = stroke.points[i].pressure;
                let (end_pt, end_p) = if i + 1 < n {
                    let next = to_screen(stroke.points[i + 1]);
                    (
                        ((ctrl.0 + next.0) * 0.5, (ctrl.1 + next.1) * 0.5),
                        (ctrl_p + stroke.points[i + 1].pressure) * 0.5,
                    )
                } else {
                    (ctrl, ctrl_p)
                };

                let mut seg_start = prev_pt;
                let mut seg_p = prev_p;
                for step in 1..=3 {
                    let t = step as f32 / 3.0;
                    let u = 1.0 - t;
                    let x = u * u * prev_pt.0 + 2.0 * u * t * ctrl.0 + t * t * end_pt.0;
                    let y = u * u * prev_pt.1 + 2.0 * u * t * ctrl.1 + t * t * end_pt.1;
                    let cur_p = u * u * prev_p + 2.0 * u * t * ctrl_p + t * t * end_p;
                    let w = (stroke.base_width * mult * pressure_factor((seg_p + cur_p) * 0.5) * scale_w)
                        .max(0.9);
                    painter.draw_line_round(seg_start.0, seg_start.1, x, y, w, color);
                    seg_start = (x, y);
                    seg_p = cur_p;
                }
                prev_pt = end_pt;
                prev_p = end_p;
            }
        };

        for stroke in &self.strokes {
            if stroke.created_rev <= rev && stroke.deleted_rev.is_none_or(|d| d > rev) {
                draw_one(stroke);
            }
        }
        if let Some(active) = &self.active_stroke {
            draw_one(active);
        }
    }
}

/// Distancia al cuadrado entre un punto `(px, py)` y el segmento `(ax, ay) -> (bx, by)`.
pub(crate) fn dist_sq_point_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1e-6 {
        let dx = px - ax;
        let dy = py - ay;
        return dx * dx + dy * dy;
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = ax + t * abx;
    let cy = ay + t * aby;
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

/// Si la línea está a menos de ~6° de ser horizontal o vertical exacta, la imanta al eje.
fn snap_nearly_axis_aligned(x1: f32, y1: f32, x2: f32, y2: f32) -> (f32, f32) {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let threshold = 0.105_f32; // tan(6°) ≈ 0.105
    if dx.abs() > 1.0 && (dy.abs() / dx.abs()) < threshold {
        (x2, y1)
    } else if dy.abs() > 1.0 && (dx.abs() / dy.abs()) < threshold {
        (x1, y2)
    } else {
        (x2, y2)
    }
}

