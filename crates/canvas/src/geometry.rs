use platform::Rect;

/// Transformación de elementos en coordenadas de página: escala alrededor de `(ox, oy)` y desplaza.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Xform {
    pub sx: f32,
    pub sy: f32,
    pub ox: f32,
    pub oy: f32,
    pub dx: f32,
    pub dy: f32,
}

impl Xform {
    pub const fn identity() -> Self {
        Self { sx: 1.0, sy: 1.0, ox: 0.0, oy: 0.0, dx: 0.0, dy: 0.0 }
    }

    pub const fn translate(dx: f32, dy: f32) -> Self {
        Self { sx: 1.0, sy: 1.0, ox: 0.0, oy: 0.0, dx, dy }
    }

    pub const fn scale_about(ox: f32, oy: f32, sx: f32, sy: f32) -> Self {
        Self { sx, sy, ox, oy, dx: 0.0, dy: 0.0 }
    }

    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.ox + (x - self.ox) * self.sx + self.dx,
            self.oy + (y - self.oy) * self.sy + self.dy,
        )
    }

    /// Factor para grosores y tamaños de letra (media geométrica de la escala).
    pub fn width_scale(&self) -> f32 {
        (self.sx.abs() * self.sy.abs()).sqrt().max(0.01)
    }
}

/// Rota `(x, y)` un ángulo `angle` (radianes) alrededor de `(cx, cy)`.
pub fn rotate_point(x: f32, y: f32, cx: f32, cy: f32, angle: f32) -> (f32, f32) {
    if angle.abs() < 1e-5 {
        return (x, y);
    }
    let (s, c) = angle.sin_cos();
    let dx = x - cx;
    let dy = y - cy;
    (cx + dx * c - dy * s, cy + dx * s + dy * c)
}

/// Caja contenedora alineada a los ejes de un rectángulo rotado alrededor de su propio centro.
pub fn rotated_rect_bounds(r: Rect, angle: f32) -> Rect {
    if angle.abs() < 1e-4 {
        return r;
    }
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;
    let corners = [
        rotate_point(r.x, r.y, cx, cy, angle),
        rotate_point(r.x + r.w, r.y, cx, cy, angle),
        rotate_point(r.x + r.w, r.y + r.h, cx, cy, angle),
        rotate_point(r.x, r.y + r.h, cx, cy, angle),
    ];
    Rect::from_points(corners).unwrap_or(r)
}

/// Distancia al cuadrado entre un punto `(px, py)` y el segmento `(ax, ay) -> (bx, by)`.
pub fn dist_sq_point_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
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

/// Distancia mínima de un punto a una polilínea (cerrada o abierta).
pub fn dist_point_to_polyline(px: f32, py: f32, pts: &[(f32, f32)], closed: bool) -> f32 {
    if pts.is_empty() {
        return f32::INFINITY;
    }
    if pts.len() == 1 {
        return ((px - pts[0].0).powi(2) + (py - pts[0].1).powi(2)).sqrt();
    }
    let mut best = f32::INFINITY;
    for w in pts.windows(2) {
        best = best.min(dist_sq_point_to_segment(px, py, w[0].0, w[0].1, w[1].0, w[1].1));
    }
    if closed {
        let (a, b) = (pts[pts.len() - 1], pts[0]);
        best = best.min(dist_sq_point_to_segment(px, py, a.0, a.1, b.0, b.1));
    }
    best.sqrt()
}

/// Distancia aproximada de un punto al contorno de una elipse con centro `(cx, cy)` y semiejes `rx, ry`.
pub fn dist_point_to_ellipse(px: f32, py: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    let rx = rx.abs().max(0.01);
    let ry = ry.abs().max(0.01);
    // Muestreo del contorno: suficiente para hit-testing a escala de dedo/lápiz
    let mut best = f32::INFINITY;
    let n = 64;
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let ex = cx + rx * a.cos();
        let ey = cy + ry * a.sin();
        best = best.min((px - ex).powi(2) + (py - ey).powi(2));
    }
    best.sqrt()
}

/// Punto dentro de un polígono (regla par-impar).
pub fn point_in_polygon(x: f32, y: f32, poly: &[(f32, f32)]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi + f32::EPSILON) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xform_scales_about_origin_then_moves() {
        let x = Xform { sx: 2.0, sy: 2.0, ox: 10.0, oy: 10.0, dx: 1.0, dy: 0.0 };
        assert_eq!(x.apply(10.0, 10.0), (11.0, 10.0));
        assert_eq!(x.apply(20.0, 10.0), (31.0, 10.0));
    }

    #[test]
    fn polygon_contains() {
        let sq = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(point_in_polygon(5.0, 5.0, &sq));
        assert!(!point_in_polygon(15.0, 5.0, &sq));
    }

    #[test]
    fn ellipse_distance() {
        let d = dist_point_to_ellipse(0.0, 0.0, 0.0, 0.0, 10.0, 10.0);
        assert!((d - 10.0).abs() < 0.1);
        let d = dist_point_to_ellipse(10.0, 0.0, 0.0, 0.0, 10.0, 10.0);
        assert!(d < 0.1);
    }
}
