//! Geometría de trazos compartida entre la pantalla y la exportación a PDF
//! (así lo exportado coincide con lo que se ve).

use crate::model::PointData;

/// Opacidad de cada punta: `0 = Lápiz`, `1 = Pincel`, `2 = Resaltador`.
pub const fn pen_alpha(style: u8) -> f32 {
    match style {
        1 => 0.92,
        2 => 0.35,
        _ => 1.0,
    }
}

/// Multiplicador de grosor de cada punta.
pub const fn pen_width_multiplier(style: u8) -> f32 {
    match style {
        1 => 1.85,
        2 => 4.2,
        _ => 1.0,
    }
}

/// Grosor relativo según la presión (el resaltador mantiene ancho parejo).
pub fn pen_pressure_factor(style: u8, p: f32) -> f32 {
    match style {
        1 => 0.25 + 1.65 * p,
        2 => 1.0,
        _ => 0.4 + 1.15 * p,
    }
}

/// `true` si el trazo se dibuja con ancho constante (resaltador o presión casi uniforme).
pub fn is_uniform_width(style: u8, points: &[PointData]) -> (bool, f32) {
    let (lo, hi) = points
        .iter()
        .fold((1.0_f32, 0.0_f32), |(lo, hi), p| (lo.min(p.pressure), hi.max(p.pressure)));
    (style == 2 || (hi - lo) < 0.06, (lo + hi) * 0.5)
}

/// Densifica la línea central con Bézier cuadráticas por puntos medios (mismo suavizado que en pantalla).
pub fn smooth_centerline(points: &[PointData]) -> Vec<PointData> {
    let n = points.len();
    if n < 3 {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(n * 4);
    out.push(points[0]);
    let mut start = points[0];
    for i in 1..n {
        let ctrl = points[i];
        let end = if i + 1 < n {
            let nx = points[i + 1];
            PointData {
                x: (ctrl.x + nx.x) * 0.5,
                y: (ctrl.y + nx.y) * 0.5,
                pressure: (ctrl.pressure + nx.pressure) * 0.5,
            }
        } else {
            ctrl
        };
        let seg_len = ((end.x - start.x).powi(2) + (end.y - start.y).powi(2)).sqrt();
        let steps = ((seg_len / 1.5).ceil() as usize).clamp(1, 6);
        for s in 1..=steps {
            let t = s as f32 / steps as f32;
            let u = 1.0 - t;
            out.push(PointData {
                x: u * u * start.x + 2.0 * u * t * ctrl.x + t * t * end.x,
                y: u * u * start.y + 2.0 * u * t * ctrl.y + t * t * end.y,
                pressure: u * u * start.pressure + 2.0 * u * t * ctrl.pressure + t * t * end.pressure,
            });
        }
        start = end;
    }
    out
}

/// Contorno cerrado de un trazo de ancho variable: lado izquierdo, tapa final redonda,
/// lado derecho de vuelta y tapa inicial. Se rellena con regla *nonzero/winding*.
pub fn variable_width_outline(points: &[PointData], half_width: impl Fn(f32) -> f32) -> Vec<(f32, f32)> {
    let c = smooth_centerline(points);
    let n = c.len();
    if n == 0 {
        return Vec::new();
    }
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    let mut last_dir = (1.0_f32, 0.0_f32);
    for i in 0..n {
        let prev = c[i.saturating_sub(1)];
        let next = c[(i + 1).min(n - 1)];
        let (dx, dy) = (next.x - prev.x, next.y - prev.y);
        let len = (dx * dx + dy * dy).sqrt();
        if len > 1e-4 {
            last_dir = (dx / len, dy / len);
        }
        let (nx, ny) = (-last_dir.1, last_dir.0);
        let w = half_width(c[i].pressure);
        left.push((c[i].x + nx * w, c[i].y + ny * w));
        right.push((c[i].x - nx * w, c[i].y - ny * w));
    }
    let cap = |center: PointData, from: (f32, f32), w: f32, out: &mut Vec<(f32, f32)>| {
        // Semicírculo desde `from` girando 180° alrededor de `center`
        let a0 = (from.1 - center.y).atan2(from.0 - center.x);
        for k in 1..8 {
            let a = a0 - std::f32::consts::PI * k as f32 / 8.0;
            out.push((center.x + a.cos() * w, center.y + a.sin() * w));
        }
    };
    let mut outline = Vec::with_capacity(n * 2 + 16);
    outline.extend_from_slice(&left);
    cap(c[n - 1], left[n - 1], half_width(c[n - 1].pressure), &mut outline);
    outline.extend(right.iter().rev());
    cap(c[0], right[0], half_width(c[0].pressure), &mut outline);
    outline
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_is_closed_and_wraps_points() {
        let pts: Vec<PointData> = (0..5)
            .map(|i| PointData { x: i as f32 * 10.0, y: 0.0, pressure: 0.5 })
            .collect();
        let o = variable_width_outline(&pts, |_| 2.0);
        assert!(o.len() > 10);
        let max_y = o.iter().map(|p| p.1.abs()).fold(0.0, f32::max);
        assert!((max_y - 2.0).abs() < 0.01);
    }
}
