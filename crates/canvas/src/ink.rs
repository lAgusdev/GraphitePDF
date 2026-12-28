use std::{
    cell::RefCell,
    sync::Arc,
    time::{Duration, Instant},
};

use graphite_core::{PointData, StrokeData, variable_width_outline};
use platform::{Color, Geometry, Painter, Rect, Transform2D};

use crate::geometry::{Xform, dist_sq_point_to_segment, point_in_polygon, rotate_point};

/// Un punto de tinta guardado en **coordenadas de página** (independiente del zoom/scroll).
pub type InkPoint = PointData;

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

    pub const fn label_en(self) -> &'static str {
        match self {
            PenStyle::Pen => "Pen",
            PenStyle::Brush => "Brush",
            PenStyle::Highlighter => "Highlighter",
        }
    }

    pub const fn alpha(self) -> f32 {
        graphite_core::pen_alpha(self.to_u8())
    }

    pub const fn width_multiplier(self) -> f32 {
        graphite_core::pen_width_multiplier(self.to_u8())
    }

    /// Ancho relativo según la presión (el resaltador mantiene ancho parejo).
    pub fn pressure_factor(self, p: f32) -> f32 {
        graphite_core::pen_pressure_factor(self.to_u8(), p)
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

/// Geometría de un trazo terminado, construida una sola vez y reutilizada en cada cuadro.
#[derive(Clone, Default)]
struct StrokeRender {
    /// `Some(fill)` = contorno de ancho variable (relleno). `None` + `path` = trazado de ancho fijo.
    fill: Option<Geometry>,
    path: Option<Geometry>,
    /// Ancho fijo en unidades de página para `path`.
    width: f32,
    built: bool,
}

#[derive(Clone)]
pub struct Stroke {
    pub uid: u64,
    /// Identificador estable de la página.
    pub page_index: u32,
    pub color_hex: u32,
    pub base_width: f32,
    pub style: PenStyle,
    pub points: Arc<Vec<InkPoint>>,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
    bounds: Rect,
    render: RefCell<StrokeRender>,
}

impl std::fmt::Debug for Stroke {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stroke")
            .field("uid", &self.uid)
            .field("page", &self.page_index)
            .field("points", &self.points.len())
            .field("created_rev", &self.created_rev)
            .field("deleted_rev", &self.deleted_rev)
            .finish()
    }
}

impl Stroke {
    pub fn new(
        uid: u64,
        page_index: u32,
        color_hex: u32,
        base_width: f32,
        style: PenStyle,
        points: Vec<InkPoint>,
        created_rev: u64,
    ) -> Self {
        let mut s = Self {
            uid,
            page_index,
            color_hex,
            base_width,
            style,
            points: Arc::new(points),
            created_rev,
            deleted_rev: None,
            bounds: Rect::default(),
            render: RefCell::new(StrokeRender::default()),
        };
        s.refresh_bounds();
        s
    }

    pub fn from_data(d: StrokeData) -> Self {
        let mut s = Self {
            uid: d.uid,
            page_index: d.page_index,
            color_hex: d.color_hex,
            base_width: d.base_width,
            style: PenStyle::from_u8(d.style),
            points: d.points,
            created_rev: d.created_rev,
            deleted_rev: d.deleted_rev,
            bounds: Rect::default(),
            render: RefCell::new(StrokeRender::default()),
        };
        s.refresh_bounds();
        s
    }

    pub fn to_data(&self) -> StrokeData {
        StrokeData {
            uid: self.uid,
            page_index: self.page_index,
            color_hex: self.color_hex,
            base_width: self.base_width,
            style: self.style.to_u8(),
            points: self.points.clone(),
            created_rev: self.created_rev,
            deleted_rev: self.deleted_rev,
        }
    }

    pub fn is_visible(&self, rev: u64) -> bool {
        self.created_rev <= rev && self.deleted_rev.is_none_or(|d| d > rev)
    }

    /// Medio ancho máximo del trazo en unidades de página.
    pub fn half_width(&self) -> f32 {
        self.base_width * self.style.width_multiplier() * self.style.pressure_factor(1.0) * 0.5
    }

    /// Caja contenedora en unidades de página (incluye el grosor).
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    fn refresh_bounds(&mut self) {
        let hw = self.half_width();
        self.bounds = Rect::from_points(self.points.iter().map(|p| (p.x, p.y)))
            .unwrap_or_default()
            .inflate(hw + 1.0);
        *self.render.borrow_mut() = StrokeRender::default();
    }

    fn set_points(&mut self, points: Vec<InkPoint>) {
        self.points = Arc::new(points);
        self.refresh_bounds();
    }

    /// `true` si algún tramo pasa a menos de `radius` de `(x, y)`.
    pub fn hit(&self, x: f32, y: f32, radius: f32) -> bool {
        let hit_r = radius + self.base_width * self.style.width_multiplier() * 0.5;
        if !self.bounds.inflate(radius).contains(x, y) {
            return false;
        }
        let r2 = hit_r * hit_r;
        if self.points.len() == 1 {
            let p = self.points[0];
            return (p.x - x).powi(2) + (p.y - y).powi(2) <= r2;
        }
        self.points
            .windows(2)
            .any(|w| dist_sq_point_to_segment(x, y, w[0].x, w[0].y, w[1].x, w[1].y) <= r2)
    }

    /// Construye (una vez) la geometría en coordenadas de página.
    fn ensure_render(&self, painter: &Painter) {
        if self.render.borrow().built {
            return;
        }
        let mut r = StrokeRender {
            built: true,
            ..Default::default()
        };
        let pts = &self.points;
        let mult = self.style.width_multiplier();
        if pts.len() >= 2 {
            let (min_p, max_p) = pts
                .iter()
                .fold((1.0_f32, 0.0_f32), |(lo, hi), p| (lo.min(p.pressure), hi.max(p.pressure)));
            let uniform = self.style == PenStyle::Highlighter || (max_p - min_p) < 0.06;
            if uniform {
                let avg = (min_p + max_p) * 0.5;
                r.width = (self.base_width * mult * self.style.pressure_factor(avg)).max(0.3);
                let screen: Vec<(f32, f32)> = pts.iter().map(|p| (p.x, p.y)).collect();
                r.path = painter.build_stroke_path(&screen, true);
            } else {
                let outline = variable_width_outline(pts, |p| {
                    (self.base_width * mult * self.style.pressure_factor(p) * 0.5).max(0.25)
                });
                r.fill = painter.build_fill_geometry(&[outline]);
            }
        }
        *self.render.borrow_mut() = r;
    }

    fn draw(&self, painter: &Painter, xf: Transform2D, scale: f32) {
        let color = Color::from_hex_alpha(self.color_hex, self.style.alpha());
        if self.points.is_empty() {
            return;
        }
        if self.points.len() == 1 {
            let p = self.points[0];
            let r = self.base_width * self.style.width_multiplier() * self.style.pressure_factor(p.pressure) * 0.5 * scale;
            painter.fill_circle(xf.tx + p.x * xf.sx, xf.ty + p.y * xf.sy, r.max(0.8), color);
            return;
        }
        self.ensure_render(painter);
        let r = self.render.borrow();
        if let Some(fill) = &r.fill {
            painter.fill_geometry(fill, xf, color);
        } else if let Some(path) = &r.path {
            painter.stroke_geometry(path, xf, (r.width * scale).max(0.9), color);
        }
    }
}

/// Filtro adaptativo *One Euro Filter* en 2D: elimina el micro-temblor al escribir lento
/// y mantiene latencia mínima al mover rápido. Usa la marca de tiempo real de cada evento.
#[derive(Debug, Clone, Copy)]
struct OneEuroFilter2D {
    x_prev: f32,
    y_prev: f32,
    dx_prev: f32,
    dy_prev: f32,
    last_ms: u32,
    /// Píxeles de pantalla por unidad de página (los parámetros están pensados en píxeles).
    scale: f32,
}

impl OneEuroFilter2D {
    fn new(x: f32, y: f32, time_ms: u32, scale: f32) -> Self {
        Self {
            x_prev: x,
            y_prev: y,
            dx_prev: 0.0,
            dy_prev: 0.0,
            last_ms: time_ms,
            scale: scale.max(0.05),
        }
    }

    fn alpha(dt: f32, cutoff: f32) -> f32 {
        let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff);
        1.0 / (1.0 + tau / dt)
    }

    fn filter(&mut self, x: f32, y: f32, time_ms: u32) -> (f32, f32) {
        let dt = (time_ms.wrapping_sub(self.last_ms) as f32 / 1000.0).clamp(0.002, 0.1);
        self.last_ms = time_ms;

        let a_d = Self::alpha(dt, 1.0);
        let dx = (x - self.x_prev) / dt;
        let dy = (y - self.y_prev) / dt;
        let dx_hat = a_d * dx + (1.0 - a_d) * self.dx_prev;
        let dy_hat = a_d * dy + (1.0 - a_d) * self.dy_prev;
        self.dx_prev = dx_hat;
        self.dy_prev = dy_hat;

        // Velocidad en píxeles de pantalla por segundo
        let speed = dx_hat.hypot(dy_hat) * self.scale;
        let cutoff = 1.6 + 0.025 * speed;
        let a = Self::alpha(dt, cutoff);
        let x_hat = a * x + (1.0 - a) * self.x_prev;
        let y_hat = a * y + (1.0 - a) * self.y_prev;
        self.x_prev = x_hat;
        self.y_prev = y_hat;
        (x_hat, y_hat)
    }
}

/// Trazo en curso (todavía no forma parte del historial).
#[derive(Debug, Clone)]
pub struct ActiveStroke {
    pub page_index: u32,
    pub color_hex: u32,
    pub base_width: f32,
    pub style: PenStyle,
    pub points: Vec<InkPoint>,
    /// Tramos ya terminados del trazo: solo se recalcula la cola en cada cuadro.
    frozen: RefCell<FrozenChunks>,
}

/// Geometría de los tramos del trazo en curso que ya no van a cambiar.
#[derive(Debug, Clone, Default)]
struct FrozenChunks {
    chunks: Vec<Geometry>,
    /// Índice del punto donde empieza la cola y copia de ese punto (detecta si el trazo se reescribió).
    end: usize,
    anchor: Option<InkPoint>,
    uniform: bool,
    scale: f32,
}

/// Puntos por tramo congelado.
const CHUNK_POINTS: usize = 48;

/// Capa de tinta por cuaderno/PDF (100% Rust puro, sin `unsafe`).
#[derive(Default)]
pub struct InkLayer {
    pub strokes: Vec<Stroke>,
    pub active_stroke: Option<ActiveStroke>,
    filter: Option<OneEuroFilter2D>,
    /// Último punto crudo (sin filtrar): el trazo termina exactamente donde se levantó el lápiz.
    raw_last: Option<InkPoint>,
    /// Píxeles de pantalla por unidad de página al empezar el trazo (umbrales en pantalla).
    screen_scale: f32,
    /// Número del trazo en curso: cambia cada vez que se empieza uno.
    stroke_serial: u64,
    last_move_at: Option<Instant>,
    hold_anchor: Option<(f32, f32)>,
    snapped_straight: bool,
}

const HOLD_STRAIGHTEN_DELAY: Duration = Duration::from_millis(350);
/// Distancia mínima entre puntos guardados, en píxeles de pantalla.
const MIN_POINT_DIST_PX: f32 = 0.9;
/// Movimiento que reinicia la espera de "mantener para enderezar", en píxeles de pantalla.
const HOLD_MOVE_PX: f32 = 8.0;

impl InkLayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_data(data: Vec<StrokeData>) -> Self {
        Self {
            strokes: data.into_iter().map(Stroke::from_data).collect(),
            ..Default::default()
        }
    }

    pub fn is_drawing(&self) -> bool {
        self.active_stroke.is_some()
    }

    /// Suelta las geometrías ya armadas (se rehacen solas al volver a dibujar cada trazo).
    pub fn release_geometry(&self) {
        for s in &self.strokes {
            *s.render.borrow_mut() = StrokeRender::default();
        }
    }

    pub fn stroke_serial(&self) -> u64 {
        self.stroke_serial
    }

    fn px(&self, screen_px: f32) -> f32 {
        screen_px / self.screen_scale.max(0.05)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_stroke(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        pressure: f32,
        color_hex: u32,
        base_width: f32,
        style: PenStyle,
        time_ms: u32,
        screen_scale: f32,
    ) {
        self.active_stroke = Some(ActiveStroke {
            page_index,
            color_hex,
            base_width,
            style,
            points: vec![InkPoint { x, y, pressure }],
            frozen: RefCell::default(),
        });
        self.stroke_serial += 1;
        self.screen_scale = screen_scale.max(0.05);
        self.filter = Some(OneEuroFilter2D::new(x, y, time_ms, self.screen_scale));
        self.raw_last = None;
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
        time_ms: u32,
    ) -> bool {
        let min_dist = self.px(MIN_POINT_DIST_PX);
        let hold_dist = self.px(HOLD_MOVE_PX);
        let Some(stroke) = &mut self.active_stroke else {
            return false;
        };
        if stroke.page_index != page_index {
            return false;
        }
        self.raw_last = Some(InkPoint { x, y, pressure });

        // Si ya se enderezó al mantener quieto, arrastrar ajusta el extremo de la línea recta en vivo
        if self.snapped_straight
            && let Some(first) = stroke.points.first().copied()
        {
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

        let (fx, fy) = match (&mut self.filter, stabilize) {
            (Some(f), true) => f.filter(x, y, time_ms),
            _ => (x, y),
        };

        if let Some((ax, ay)) = self.hold_anchor {
            let adx = fx - ax;
            let ady = fy - ay;
            if adx * adx + ady * ady > hold_dist * hold_dist {
                self.last_move_at = Some(Instant::now());
                self.hold_anchor = Some((fx, fy));
            }
        }

        if let Some(last) = stroke.points.last() {
            let dx = fx - last.x;
            let dy = fy - last.y;
            // Filtro mínimo para evitar duplicar puntos en el mismo lugar
            if dx * dx + dy * dy < min_dist * min_dist {
                return false;
            }
        }
        stroke.points.push(InkPoint { x: fx, y: fy, pressure });
        true
    }

    /// Si el usuario mantuvo la punta quieta ≥350 ms al final de un trazo, lo endereza a línea recta.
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
        let min_len = self.px(18.0);
        let Some(stroke) = &mut self.active_stroke else {
            return false;
        };
        if stroke.points.len() < 3 {
            return false;
        }

        let first = stroke.points[0];
        let last = *stroke.points.last().unwrap();
        let len = ((last.x - first.x).powi(2) + (last.y - first.y).powi(2)).sqrt();
        if len < min_len {
            return false;
        }

        // Promedio de presión para que la línea recta quede uniforme y prolija
        let avg_p = stroke.points.iter().map(|p| p.pressure).sum::<f32>() / stroke.points.len() as f32;
        let (nx, ny) = snap_nearly_axis_aligned(first.x, first.y, last.x, last.y);
        stroke.points = vec![
            InkPoint { x: first.x, y: first.y, pressure: avg_p },
            InkPoint { x: nx, y: ny, pressure: avg_p },
        ];
        self.snapped_straight = true;
        true
    }

    /// Detecta si el trazo en curso es un "tachón" (ida y vuelta rápido ≥4 cambios de dirección
    /// sobre una zona compacta) para activar el borrado por tachado (scribble-to-erase).
    pub fn take_if_scribble(&mut self) -> Option<(u32, Rect)> {
        let step = self.px(6.0);
        let min_total = self.px(130.0);
        let margin = self.px(6.0);
        let stroke = self.active_stroke.as_ref()?;
        if self.snapped_straight || stroke.style == PenStyle::Highlighter || stroke.points.len() < 12 {
            return None;
        }

        let bounds = Rect::from_points(stroke.points.iter().map(|p| (p.x, p.y)))?;
        let mut total_len = 0.0_f32;
        let mut reversals = 0_u32;
        let mut prev_dir: Option<(f32, f32)> = None;
        let mut anchor = stroke.points[0];
        for &p in &stroke.points[1..] {
            let dx = p.x - anchor.x;
            let dy = p.y - anchor.y;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist >= step {
                total_len += dist;
                let dir = (dx / dist, dy / dist);
                if let Some((px, py)) = prev_dir
                    && px * dir.0 + py * dir.1 < -0.35
                {
                    reversals += 1;
                }
                prev_dir = Some(dir);
                anchor = p;
            }
        }

        let bw = bounds.w.max(1.0);
        let bh = bounds.h.max(1.0);
        let diag = (bw * bw + bh * bh).sqrt();

        // Un tachón recorre >3.2 veces la diagonal de su caja y tiene ≥4 giros bruscos ida y vuelta
        if reversals >= 4 && total_len >= min_total && (total_len / diag) >= 3.2 {
            let page_index = stroke.page_index;
            self.cancel_stroke();
            return Some((page_index, bounds.inflate(margin)));
        }
        None
    }

    /// Descarta el trazo en curso sin agregarlo al historial.
    pub fn cancel_stroke(&mut self) {
        self.active_stroke = None;
        self.last_move_at = None;
        self.hold_anchor = None;
        self.snapped_straight = false;
        self.raw_last = None;
    }

    /// Borra todos los trazos visibles en `rev` que pasen por dentro de `area` (para scribble-to-erase).
    pub fn erase_in_rect(&mut self, page_index: u32, area: Rect, rev: u64) -> bool {
        let mut erased = false;
        for s in &mut self.strokes {
            if s.page_index != page_index || !s.is_visible(rev) || !s.bounds.intersects(&area) {
                continue;
            }
            if s.points.iter().any(|p| area.contains(p.x, p.y)) {
                s.deleted_rev = Some(rev);
                erased = true;
            }
        }
        erased
    }

    /// Termina el trazo en curso y lo agrega al historial con el `uid` dado.
    pub fn end_stroke(&mut self, rev: u64, uid: u64) -> bool {
        self.last_move_at = None;
        self.hold_anchor = None;
        let snapped = std::mem::take(&mut self.snapped_straight);
        let raw_last = self.raw_last.take();
        let Some(mut active) = self.active_stroke.take() else {
            return false;
        };
        if active.points.is_empty() {
            return false;
        }
        // El filtro deja el final un poco atrás: agregamos el punto real donde se levantó el lápiz
        if !snapped
            && let (Some(raw), Some(last)) = (raw_last, active.points.last().copied())
            && ((raw.x - last.x).powi(2) + (raw.y - last.y).powi(2)) > 0.01
        {
            active.points.push(raw);
        }
        self.strokes.push(Stroke::new(
            uid,
            active.page_index,
            active.color_hex,
            active.base_width,
            active.style,
            active.points,
            rev,
        ));
        true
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

    /// Elimina definitivamente lo borrado antes de `min_rev` (compactación del historial).
    pub fn compact_before(&mut self, min_rev: u64) -> usize {
        let before = self.strokes.len();
        self.strokes.retain(|s| s.deleted_rev.is_none_or(|d| d > min_rev));
        before - self.strokes.len()
    }

    /// Borrador por trazo completo: marca `deleted_rev = Some(rev)` (reversible con `Ctrl+Z`).
    pub fn erase_at(&mut self, page_index: u32, x: f32, y: f32, radius: f32, rev: u64) -> bool {
        let mut erased = false;
        let mut i = 0;
        while i < self.strokes.len() {
            let s = &mut self.strokes[i];
            if s.page_index == page_index && s.is_visible(rev) && s.hit(x, y, radius) {
                erased = true;
                if s.created_rev == rev {
                    // Creado en esta misma revisión: no hace falta conservarlo para deshacer
                    self.strokes.remove(i);
                    continue;
                }
                s.deleted_rev = Some(rev);
            }
            i += 1;
        }
        erased
    }

    /// Borrador parcial: corta los trazos por donde pasa la goma y conserva los pedazos.
    /// Los originales quedan borrados en `rev` y los pedazos nacen en `rev` (todo se deshace junto).
    pub fn erase_partial_at(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        radius: f32,
        rev: u64,
        next_uid: &mut u64,
    ) -> bool {
        let mut changed = false;
        let mut new_strokes = Vec::new();
        let mut i = 0;
        while i < self.strokes.len() {
            let s = &self.strokes[i];
            if s.page_index != page_index || !s.is_visible(rev) || !s.hit(x, y, radius) {
                i += 1;
                continue;
            }
            let cut_r = radius + s.base_width * s.style.width_multiplier() * 0.35;
            let Some(pieces) = split_outside_circle(&s.points, x, y, cut_r) else {
                // La goma roza el trazo pero no llega a cortarlo: queda como está
                i += 1;
                continue;
            };
            changed = true;
            let template = s.clone();
            if s.created_rev == rev {
                self.strokes.remove(i);
            } else {
                self.strokes[i].deleted_rev = Some(rev);
                i += 1;
            }
            for piece in pieces {
                let uid = *next_uid;
                *next_uid += 1;
                new_strokes.push(Stroke::new(
                    uid,
                    template.page_index,
                    template.color_hex,
                    template.base_width,
                    template.style,
                    piece,
                    rev,
                ));
            }
        }
        self.strokes.extend(new_strokes);
        changed
    }

    /// Trazos visibles cuya mayoría de puntos cae dentro del lazo (`polygon` en unidades de página).
    pub fn select_in_polygon(&self, page_index: u32, polygon: &[(f32, f32)], rev: u64) -> Vec<u64> {
        let Some(pb) = Rect::from_points(polygon.iter().copied()) else {
            return Vec::new();
        };
        self.strokes
            .iter()
            .filter(|s| s.page_index == page_index && s.is_visible(rev) && s.bounds.intersects(&pb))
            .filter(|s| {
                let inside = s.points.iter().filter(|p| point_in_polygon(p.x, p.y, polygon)).count();
                inside * 10 >= s.points.len() * 6 && inside > 0
            })
            .map(|s| s.uid)
            .collect()
    }

    pub fn get(&self, uid: u64) -> Option<&Stroke> {
        self.strokes.iter().find(|s| s.uid == uid)
    }

    /// Copia-en-escritura: el trazo original queda borrado en `rev` y su reemplazo nace en `rev`.
    /// Si ya era una copia creada en `rev`, se modifica en el lugar (arrastre continuo).
    fn copy_on_write(&mut self, uid: u64, rev: u64, next_uid: &mut u64) -> Option<usize> {
        let idx = self.strokes.iter().position(|s| s.uid == uid && s.is_visible(rev))?;
        if self.strokes[idx].created_rev == rev {
            return Some(idx);
        }
        self.strokes[idx].deleted_rev = Some(rev);
        let mut copy = self.strokes[idx].clone();
        copy.uid = *next_uid;
        *next_uid += 1;
        copy.created_rev = rev;
        copy.deleted_rev = None;
        self.strokes.push(copy);
        Some(self.strokes.len() - 1)
    }

    /// Aplica una transformación (mover/escalar) a los trazos y devuelve sus nuevos uids.
    pub fn transform(&mut self, uids: &[u64], xf: &Xform, rev: u64, next_uid: &mut u64) -> Vec<u64> {
        let mut out = Vec::with_capacity(uids.len());
        for &uid in uids {
            let Some(idx) = self.copy_on_write(uid, rev, next_uid) else { continue };
            let s = &mut self.strokes[idx];
            let pts: Vec<InkPoint> = s
                .points
                .iter()
                .map(|p| {
                    let (x, y) = xf.apply(p.x, p.y);
                    InkPoint { x, y, pressure: p.pressure }
                })
                .collect();
            s.base_width = (s.base_width * xf.width_scale()).clamp(0.3, 200.0);
            s.set_points(pts);
            out.push(s.uid);
        }
        out
    }

    /// Rota los trazos seleccionados alrededor de `(cx, cy)` (copia-en-escritura).
    pub fn rotate(
        &mut self,
        uids: &[u64],
        cx: f32,
        cy: f32,
        angle: f32,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::with_capacity(uids.len());
        for &uid in uids {
            let Some(idx) = self.copy_on_write(uid, rev, next_uid) else { continue };
            let s = &mut self.strokes[idx];
            let pts: Vec<InkPoint> = s
                .points
                .iter()
                .map(|p| {
                    let (x, y) = rotate_point(p.x, p.y, cx, cy, angle);
                    InkPoint { x, y, pressure: p.pressure }
                })
                .collect();
            s.set_points(pts);
            out.push(s.uid);
        }
        out
    }

    pub fn recolor(&mut self, uids: &[u64], color_hex: u32, rev: u64, next_uid: &mut u64) -> Vec<u64> {
        let mut out = Vec::with_capacity(uids.len());
        for &uid in uids {
            let Some(idx) = self.copy_on_write(uid, rev, next_uid) else { continue };
            self.strokes[idx].color_hex = color_hex;
            out.push(self.strokes[idx].uid);
        }
        out
    }

    /// Borra (reversible) los trazos indicados.
    pub fn delete(&mut self, uids: &[u64], rev: u64) -> bool {
        let mut any = false;
        self.strokes.retain_mut(|s| {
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

    /// Inserta copias de trazos (pegar/duplicar) en otra página y posición. Devuelve los uids nuevos.
    pub fn insert_copies(
        &mut self,
        sources: &[Stroke],
        page_index: u32,
        xf: &Xform,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::with_capacity(sources.len());
        for src in sources {
            let pts: Vec<InkPoint> = src
                .points
                .iter()
                .map(|p| {
                    let (x, y) = xf.apply(p.x, p.y);
                    InkPoint { x, y, pressure: p.pressure }
                })
                .collect();
            let uid = *next_uid;
            *next_uid += 1;
            self.strokes.push(Stroke::new(
                uid,
                page_index,
                src.color_hex,
                src.base_width * xf.width_scale(),
                src.style,
                pts,
                rev,
            ));
            out.push(uid);
        }
        out
    }

    /// Copia todos los trazos visibles de una página a otra (duplicar página).
    pub fn duplicate_page(&mut self, from_page: u32, to_page: u32, rev: u64, next_uid: &mut u64) {
        let sources: Vec<Stroke> = self
            .strokes
            .iter()
            .filter(|s| s.page_index == from_page && s.is_visible(rev))
            .cloned()
            .collect();
        self.insert_copies(&sources, to_page, &Xform::identity(), rev, next_uid);
    }

    /// Caja contenedora (unidades de página) de los uids dados.
    pub fn bounds_of(&self, uids: &[u64]) -> Option<Rect> {
        self.strokes
            .iter()
            .filter(|s| uids.contains(&s.uid))
            .map(|s| s.bounds)
            .reduce(|a, b| a.union(&b))
    }

    /// Dibuja los trazos visibles en la revisión `rev` sobre la página `page_index`.
    /// `visible` es el área de pantalla visible (para no procesar trazos fuera de vista).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_page(
        &self,
        painter: &Painter,
        page_index: u32,
        page_rect: Rect,
        src_w: f32,
        src_h: f32,
        rev: u64,
        visible: Rect,
    ) {
        self.draw_committed(painter, page_index, page_rect, src_w, src_h, rev, visible);
        self.draw_active(painter, page_index, page_rect, src_w, src_h);
    }

    /// Solo los trazos terminados (lo que no cambia mientras se escribe).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_committed(
        &self,
        painter: &Painter,
        page_index: u32,
        page_rect: Rect,
        src_w: f32,
        src_h: f32,
        rev: u64,
        visible: Rect,
    ) {
        if src_w <= 0.0 || src_h <= 0.0 {
            return;
        }
        let xf = Transform2D {
            sx: page_rect.w / src_w,
            sy: page_rect.h / src_h,
            tx: page_rect.x,
            ty: page_rect.y,
        };
        let scale = (xf.sx + xf.sy) * 0.5;
        // Área visible expresada en unidades de página
        let view_page = Rect {
            x: (visible.x - xf.tx) / xf.sx,
            y: (visible.y - xf.ty) / xf.sy,
            w: visible.w / xf.sx,
            h: visible.h / xf.sy,
        };

        for stroke in &self.strokes {
            if stroke.page_index == page_index
                && stroke.is_visible(rev)
                && stroke.bounds.intersects(&view_page)
            {
                stroke.draw(painter, xf, scale);
            }
        }
    }

    /// Solo el trazo en curso, si está en esta página.
    pub fn draw_active(&self, painter: &Painter, page_index: u32, page_rect: Rect, src_w: f32, src_h: f32) {
        if src_w <= 0.0 || src_h <= 0.0 {
            return;
        }
        if let Some(active) = &self.active_stroke
            && active.page_index == page_index
        {
            let xf = Transform2D {
                sx: page_rect.w / src_w,
                sy: page_rect.h / src_h,
                tx: page_rect.x,
                ty: page_rect.y,
            };
            draw_active(painter, active, xf, (xf.sx + xf.sy) * 0.5);
        }
    }
}

fn midpoint(a: InkPoint, b: InkPoint) -> InkPoint {
    InkPoint {
        x: (a.x + b.x) * 0.5,
        y: (a.y + b.y) * 0.5,
        pressure: (a.pressure + b.pressure) * 0.5,
    }
}

/// Puntos `from..=to` recortados en los puntos medios de los extremos interiores: es donde la curva
/// suavizada pasa exactamente, así los tramos empalman sin saltos.
fn chunk_points(points: &[InkPoint], from: usize, to: usize) -> Vec<InkPoint> {
    let mut out = points[from..=to].to_vec();
    let n = out.len();
    if from > 0 {
        out[0] = midpoint(points[from], points[from + 1]);
    }
    if to + 1 < points.len() {
        out[n - 1] = midpoint(points[to - 1], points[to]);
    }
    out
}

/// El trazo en curso cambia en cada evento: los tramos viejos se guardan y solo se recalcula la cola.
fn draw_active(painter: &Painter, s: &ActiveStroke, xf: Transform2D, scale: f32) {
    let alpha = s.style.alpha();
    let mult = s.style.width_multiplier();
    let half = |p: f32| s.base_width * mult * s.style.pressure_factor(p) * 0.5;
    if s.points.len() < 2 {
        if let Some(p) = s.points.first() {
            let color = Color::from_hex_alpha(s.color_hex, alpha);
            let (x, y) = (xf.tx + p.x * xf.sx, xf.ty + p.y * xf.sy);
            painter.fill_circle(x, y, (half(p.pressure) * scale).max(0.8), color);
        }
        return;
    }
    let (min_p, max_p) = s
        .points
        .iter()
        .fold((1.0_f32, 0.0_f32), |(lo, hi), p| (lo.min(p.pressure), hi.max(p.pressure)));
    let uniform = s.style == PenStyle::Highlighter || (max_p - min_p) < 0.06;
    let min_half = 0.45 / scale.max(1e-4);
    let build = |pts: &[InkPoint]| {
        if uniform {
            let line: Vec<(f32, f32)> = pts.iter().map(|p| (p.x, p.y)).collect();
            painter.build_stroke_path(&line, true)
        } else {
            painter.build_fill_geometry(&[variable_width_outline(pts, |p| half(p).max(min_half))])
        }
    };

    let mut f = s.frozen.borrow_mut();
    let still_valid = f.uniform == uniform
        && f.scale == scale
        && f.anchor.is_none_or(|a| {
            s.points
                .get(f.end)
                .is_some_and(|p| (p.x, p.y, p.pressure) == (a.x, a.y, a.pressure))
        });
    if !still_valid {
        *f = FrozenChunks { uniform, scale, ..Default::default() };
    }
    // Se deja siempre una cola de al menos 2 puntos más allá del tramo congelado
    while s.points.len() > f.end + CHUNK_POINTS + 2 {
        let to = f.end + CHUNK_POINTS;
        let Some(g) = build(&chunk_points(&s.points, f.end, to)) else { break };
        f.chunks.push(g);
        // El tramo termina en el punto medio (to-1, to): el próximo arranca ahí mismo
        f.end = to - 1;
        f.anchor = Some(s.points[to - 1]);
    }
    let tail = build(&chunk_points(&s.points, f.end, s.points.len() - 1));

    let width = (half((min_p + max_p) * 0.5) * 2.0 * scale).max(0.9);
    // Con más de un tramo, la transparencia se aplica al conjunto para que los empalmes no se noten
    let grouped = alpha < 0.999 && !f.chunks.is_empty();
    let color = Color::from_hex_alpha(s.color_hex, if grouped { 1.0 } else { alpha });
    let draw = || {
        for g in &f.chunks {
            if uniform {
                painter.stroke_geometry(g, xf, width, color);
            } else {
                painter.fill_geometry(g, xf, color);
            }
        }
        // La cola es una geometría nueva en cada cuadro: no tiene sentido guardar su teselado
        if let Some(g) = &tail {
            if uniform {
                painter.stroke_geometry_once(g, xf, width, color);
            } else {
                painter.fill_geometry_once(g, xf, color);
            }
        }
    };
    if !grouped {
        draw();
        return;
    }
    let screen = s.points.iter().map(|p| (xf.tx + p.x * xf.sx, xf.ty + p.y * xf.sy));
    if let Some(bounds) = Rect::from_points(screen) {
        painter.with_opacity(bounds.inflate(half(max_p) * 2.0 * scale + 4.0), alpha, draw);
    }
}

/// Parte una polilínea en los tramos que quedan fuera del círculo `(cx, cy, r)`,
/// interpolando los puntos de corte en el borde. `None` si el círculo no toca la polilínea.
fn split_outside_circle(points: &[InkPoint], cx: f32, cy: f32, r: f32) -> Option<Vec<Vec<InkPoint>>> {
    let inside = |p: &InkPoint| (p.x - cx).powi(2) + (p.y - cy).powi(2) <= r * r;
    let mut pieces: Vec<Vec<InkPoint>> = Vec::new();
    let mut current: Vec<InkPoint> = Vec::new();
    let mut touched = false;
    let lerp = |a: &InkPoint, b: &InkPoint, t: f32| InkPoint {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
        pressure: a.pressure + (b.pressure - a.pressure) * t,
    };
    for (i, p) in points.iter().enumerate() {
        let p_in = inside(p);
        touched |= p_in;
        if i > 0 {
            let prev = points[i - 1];
            let prev_in = inside(&prev);
            if prev_in != p_in {
                // Punto de cruce con el borde del círculo
                if let Some((t_in, t_out)) = segment_circle_ts(&prev, p, cx, cy, r) {
                    // Saliendo del círculo usamos la raíz mayor; entrando, la menor
                    let cut = lerp(&prev, p, if prev_in { t_out } else { t_in }.clamp(0.0, 1.0));
                    if p_in {
                        current.push(cut);
                        pieces.push(std::mem::take(&mut current));
                    } else {
                        current.push(cut);
                    }
                }
            } else if !p_in
                && let Some((t_in, t_out)) = segment_circle_ts(&prev, p, cx, cy, r)
                && t_in > 0.0
                && t_out < 1.0
            {
                // Los dos extremos quedan afuera pero la goma pasa por el medio (rectas de dos
                // puntos, trazos rápidos con puntos muy separados)
                touched = true;
                current.push(lerp(&prev, p, t_in));
                pieces.push(std::mem::take(&mut current));
                current.push(lerp(&prev, p, t_out));
            }
        }
        if !p_in {
            current.push(*p);
        }
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    if !touched {
        return None;
    }
    // Pedacitos de un solo punto casi invisibles: fuera
    pieces.retain(|p| {
        p.len() >= 2 && {
            let a = p[0];
            let b = p[p.len() - 1];
            p.len() > 2 || (a.x - b.x).abs() + (a.y - b.y).abs() > 0.5
        }
    });
    Some(pieces)
}

/// Parámetros `t` (entrada, salida) donde la recta `a → b` cruza el círculo.
fn segment_circle_ts(a: &InkPoint, b: &InkPoint, cx: f32, cy: f32, r: f32) -> Option<(f32, f32)> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let fx = a.x - cx;
    let fy = a.y - cy;
    let qa = dx * dx + dy * dy;
    if qa < 1e-9 {
        return None;
    }
    let qb = 2.0 * (fx * dx + fy * dy);
    let qc = fx * fx + fy * fy - r * r;
    let disc = qb * qb - 4.0 * qa * qc;
    if disc < 0.0 {
        return None;
    }
    let sq = disc.sqrt();
    Some(((-qb - sq) / (2.0 * qa), (-qb + sq) / (2.0 * qa)))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn line(n: usize) -> Vec<InkPoint> {
        (0..n)
            .map(|i| InkPoint { x: i as f32 * 10.0, y: 0.0, pressure: 0.5 })
            .collect()
    }

    fn layer_with_line() -> InkLayer {
        let mut l = InkLayer::new();
        l.strokes.push(Stroke::new(1, 0, 0, 2.0, PenStyle::Pen, line(11), 1));
        l
    }

    #[test]
    fn chunks_join_at_the_same_point() {
        let pts = line(120);
        let a = chunk_points(&pts, 0, 48);
        let b = chunk_points(&pts, 47, 95);
        let (end, start) = (a.last().unwrap(), b[0]);
        assert_eq!((end.x, end.y), (start.x, start.y));
        // La cola llega hasta el último punto real
        let t = chunk_points(&pts, 94, 119);
        assert_eq!(t.last().unwrap().x, pts[119].x);
    }

    #[test]
    fn partial_erase_splits_and_undo_restores() {
        let mut l = layer_with_line();
        let mut next = 10;
        assert!(l.erase_partial_at(0, 50.0, 0.0, 6.0, 2, &mut next));
        let visible: Vec<_> = l.strokes.iter().filter(|s| s.is_visible(2)).collect();
        assert_eq!(visible.len(), 2);
        assert!(visible.iter().all(|s| s.points.iter().all(|p| (p.x - 50.0).abs() >= 5.0)));
        // Deshacer: en la revisión 1 se ve el original entero
        let at1: Vec<_> = l.strokes.iter().filter(|s| s.is_visible(1)).collect();
        assert_eq!(at1.len(), 1);
        assert_eq!(at1[0].points.len(), 11);
        // Nueva acción tras deshacer descarta los pedazos y restaura el original
        l.truncate_after(1);
        assert_eq!(l.strokes.len(), 1);
        assert!(l.strokes[0].deleted_rev.is_none());
    }

    #[test]
    fn partial_erase_cuts_a_two_point_line_and_ignores_grazes() {
        let ends = vec![
            InkPoint { x: 0.0, y: 0.0, pressure: 0.5 },
            InkPoint { x: 100.0, y: 0.0, pressure: 0.5 },
        ];
        let mut l = InkLayer::new();
        l.strokes.push(Stroke::new(1, 0, 0, 2.0, PenStyle::Pen, ends, 1));
        let mut next = 10;
        assert!(l.erase_partial_at(0, 50.0, 0.0, 6.0, 2, &mut next));
        let visible: Vec<_> = l.strokes.iter().filter(|s| s.is_visible(2)).collect();
        assert_eq!(visible.len(), 2);
        assert!(visible.iter().all(|s| s.points.iter().all(|p| (p.x - 50.0).abs() >= 5.0)));
        // Lejos del trazo: ni cambia ni gasta identificadores
        let before = next;
        assert!(!l.erase_partial_at(0, 50.0, 40.0, 6.0, 3, &mut next));
        assert_eq!(next, before);
        assert!(split_outside_circle(&line(3), 10.0, 30.0, 5.0).is_none());
    }

    #[test]
    fn transform_is_copy_on_write() {
        let mut l = layer_with_line();
        let mut next = 10;
        let moved = l.transform(&[1], &Xform::translate(5.0, 5.0), 2, &mut next);
        assert_eq!(moved, vec![10]);
        // Segundo movimiento en la misma revisión modifica la copia, no crea otra
        let moved2 = l.transform(&moved, &Xform::translate(5.0, 0.0), 2, &mut next);
        assert_eq!(moved2, vec![10]);
        assert_eq!(l.strokes.len(), 2);
        assert_eq!(l.get(10).unwrap().points[0].x, 10.0);
        assert!(l.get(1).unwrap().is_visible(1));
        assert!(!l.get(1).unwrap().is_visible(2));
    }

    #[test]
    fn lasso_selects_contained_strokes() {
        let l = layer_with_line();
        let poly = [(-5.0, -5.0), (200.0, -5.0), (200.0, 5.0), (-5.0, 5.0)];
        assert_eq!(l.select_in_polygon(0, &poly, 1), vec![1]);
        let small = [(-5.0, -5.0), (20.0, -5.0), (20.0, 5.0), (-5.0, 5.0)];
        assert!(l.select_in_polygon(0, &small, 1).is_empty());
    }

    #[test]
    fn erase_in_same_rev_removes_physically() {
        let mut l = InkLayer::new();
        l.strokes.push(Stroke::new(1, 0, 0, 2.0, PenStyle::Pen, line(3), 5));
        assert!(l.erase_at(0, 10.0, 0.0, 3.0, 5));
        assert!(l.strokes.is_empty());
    }
}
