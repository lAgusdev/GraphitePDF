use platform::{Color, Painter, Rect, TextAlign};

use crate::{
    i18n::Lang,
    icons::{Icon, draw_icon_sized, draw_soft_shadow},
    theme::Theme,
};

/// Resultado de una interacción dentro de la ventana flotante de color HSV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPickerAction {
    None,
    Changed(u32),
    /// Color elegido de una muestra: se aplica también a la selección.
    Pick(u32),
    AddPreset(u32),
    /// Tomar un color de la pantalla.
    Eyedropper,
}

/// Parte del selector bajo el puntero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerPart {
    SatVal,
    Hue,
    Eyedropper,
    Swatch(usize),
    Save,
    Body,
}

/// Lugar para guardar colores propios en la isla derecha.
pub const MAX_PRESETS: usize = 12;

/// Colores listos para apuntes: fila intensa para escribir, fila suave para resaltar.
const SWATCHES: [u32; 16] = [
    0xE03131, 0xE8590C, 0xF2B705, 0x2F9E44, 0x0C8599, 0x1C6FD6, 0x7048E8, 0xD6336C, //
    0xFFA8A8, 0xFFC078, 0xFFE66D, 0x8CE99A, 0x66D9E8, 0x91C5FF, 0xC4B0FF, 0xFAA2C1,
];

const PAD: f32 = 16.0;
const SV_H: f32 = 150.0;
const RADIUS: f32 = 18.0;

/// Selector de color HSV flotante.
pub struct ColorPickerModal {
    pub open: bool,
    pub hue: f32, // 0.0..360.0
    pub sat: f32, // 0.0..=1.0
    pub val: f32, // 0.0..=1.0
    pub hex_input: String,
    /// Color que había al abrir, para comparar.
    initial: u32,
    dragging_sv: bool,
    dragging_hue: bool,
}

impl ColorPickerModal {
    pub fn new(initial_hex: u32) -> Self {
        let mut m = Self {
            open: false,
            hue: 0.0,
            sat: 0.0,
            val: 0.0,
            hex_input: String::new(),
            initial: initial_hex,
            dragging_sv: false,
            dragging_hue: false,
        };
        m.set_hex(initial_hex);
        m
    }

    pub fn open_with(&mut self, hex: u32) {
        self.set_hex(hex);
        self.initial = hex;
        self.on_up();
        self.open = true;
    }

    /// Reabre después del gotero: conserva el color anterior para comparar.
    pub fn resume_with(&mut self, hex: u32) {
        self.set_hex(hex);
        self.on_up();
        self.open = true;
    }

    fn set_hex(&mut self, hex: u32) {
        let (h, s, v) = hex_to_hsv(hex);
        self.hue = h;
        self.sat = s;
        self.val = v;
        self.hex_input = format!("{hex:06X}");
    }

    pub fn current_hex(&self) -> u32 {
        hsv_to_hex(self.hue, self.sat, self.val)
    }

    pub fn rect(&self, viewport_w: f32, viewport_h: f32) -> Rect {
        let (w, h) = (264.0, 382.0);
        Rect {
            x: (viewport_w - 76.0 - w).max(16.0),
            y: ((viewport_h - h) * 0.5).max(112.0).min((viewport_h - h - 8.0).max(8.0)),
            w,
            h,
        }
    }

    fn sv_rect(p: Rect) -> Rect {
        Rect { x: p.x + PAD, y: p.y + PAD, w: p.w - PAD * 2.0, h: SV_H }
    }

    fn hue_rect(p: Rect) -> Rect {
        Rect { x: p.x + PAD, y: p.y + PAD + SV_H + 16.0, w: p.w - PAD * 2.0, h: 14.0 }
    }

    fn row_y(p: Rect) -> f32 {
        p.y + PAD + SV_H + 46.0
    }

    fn preview_rect(p: Rect) -> Rect {
        Rect { x: p.x + PAD, y: Self::row_y(p), w: 52.0, h: 34.0 }
    }

    fn hex_box_rect(p: Rect) -> Rect {
        Rect { x: p.x + PAD + 60.0, y: Self::row_y(p), w: 130.0, h: 34.0 }
    }

    fn dropper_rect(p: Rect) -> Rect {
        Rect { x: p.x + p.w - PAD - 34.0, y: Self::row_y(p), w: 34.0, h: 34.0 }
    }

    /// Celda de la muestra `i` (el círculo dibujado es algo más chico).
    fn swatch_rect(p: Rect, i: usize) -> Rect {
        let w = (p.w - PAD * 2.0) / 8.0;
        let (col, row) = ((i % 8) as f32, (i / 8) as f32);
        Rect { x: p.x + PAD + col * w, y: Self::row_y(p) + 46.0 + row * 30.0, w, h: 30.0 }
    }

    fn save_rect(p: Rect) -> Rect {
        Rect { x: p.x + PAD, y: p.y + p.h - PAD - 36.0, w: p.w - PAD * 2.0, h: 36.0 }
    }

    pub fn contains(&self, viewport_w: f32, viewport_h: f32, x: f32, y: f32) -> bool {
        self.open && self.rect(viewport_w, viewport_h).contains(x, y)
    }

    pub fn part_at(&self, viewport_w: f32, viewport_h: f32, x: f32, y: f32) -> Option<PickerPart> {
        if !self.contains(viewport_w, viewport_h, x, y) {
            return None;
        }
        let p = self.rect(viewport_w, viewport_h);
        Some(if Self::sv_rect(p).contains(x, y) {
            PickerPart::SatVal
        } else if Self::hue_rect(p).inflate(7.0).contains(x, y) {
            // La barra es fina: vale tocar un poco afuera
            PickerPart::Hue
        } else if Self::dropper_rect(p).contains(x, y) {
            PickerPart::Eyedropper
        } else if Self::save_rect(p).contains(x, y) {
            PickerPart::Save
        } else if let Some(i) = (0..SWATCHES.len()).find(|&i| Self::swatch_rect(p, i).contains(x, y)) {
            PickerPart::Swatch(i)
        } else {
            PickerPart::Body
        })
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging_sv || self.dragging_hue
    }

    fn update_sv(&mut self, p: Rect, x: f32, y: f32) -> u32 {
        let sv = Self::sv_rect(p);
        self.sat = ((x - sv.x) / sv.w).clamp(0.0, 1.0);
        self.val = (1.0 - (y - sv.y) / sv.h).clamp(0.0, 1.0);
        let hex = self.current_hex();
        self.hex_input = format!("{hex:06X}");
        hex
    }

    fn update_hue(&mut self, p: Rect, x: f32) -> u32 {
        let hr = Self::hue_rect(p);
        self.hue = (((x - hr.x) / hr.w).clamp(0.0, 0.9999)) * 360.0;
        let hex = self.current_hex();
        self.hex_input = format!("{hex:06X}");
        hex
    }

    pub fn on_down(&mut self, viewport_w: f32, viewport_h: f32, x: f32, y: f32) -> ColorPickerAction {
        let p = self.rect(viewport_w, viewport_h);
        match self.part_at(viewport_w, viewport_h, x, y) {
            Some(PickerPart::SatVal) => {
                self.dragging_sv = true;
                ColorPickerAction::Changed(self.update_sv(p, x, y))
            }
            Some(PickerPart::Hue) => {
                self.dragging_hue = true;
                ColorPickerAction::Changed(self.update_hue(p, x))
            }
            Some(PickerPart::Eyedropper) => ColorPickerAction::Eyedropper,
            Some(PickerPart::Swatch(i)) => {
                self.set_hex(SWATCHES[i]);
                ColorPickerAction::Pick(SWATCHES[i])
            }
            Some(PickerPart::Save) => ColorPickerAction::AddPreset(self.current_hex()),
            Some(PickerPart::Body) | None => ColorPickerAction::None,
        }
    }

    pub fn on_move(&mut self, viewport_w: f32, viewport_h: f32, x: f32, y: f32) -> ColorPickerAction {
        let p = self.rect(viewport_w, viewport_h);
        if self.dragging_sv {
            return ColorPickerAction::Changed(self.update_sv(p, x, y));
        }
        if self.dragging_hue {
            return ColorPickerAction::Changed(self.update_hue(p, x));
        }
        ColorPickerAction::None
    }

    pub fn on_up(&mut self) {
        self.dragging_sv = false;
        self.dragging_hue = false;
    }

    pub fn on_char(&mut self, ch: char) -> ColorPickerAction {
        if !self.open || ch == '#' {
            return ColorPickerAction::None;
        }
        if ch.is_ascii_hexdigit() && self.hex_input.len() < 6 {
            self.hex_input.push(ch.to_ascii_uppercase());
            if self.hex_input.len() == 6
                && let Ok(hex) = u32::from_str_radix(&self.hex_input, 16)
            {
                self.set_hex(hex);
                return ColorPickerAction::Changed(hex);
            }
            return ColorPickerAction::Changed(self.current_hex());
        }
        ColorPickerAction::None
    }

    pub fn on_backspace(&mut self) -> bool {
        self.open && self.hex_input.pop().is_some()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        painter: &Painter,
        viewport_w: f32,
        viewport_h: f32,
        t: Theme,
        lang: Lang,
        presets: &[u32],
        hover: Option<PickerPart>,
        slide_x: f32,
    ) {
        if !self.open {
            return;
        }
        let white = Color::from_hex(0xFFFFFF);
        let black = Color::from_hex(0x000000);
        let current = self.current_hex();
        let mut p = self.rect(viewport_w, viewport_h);
        p.x += slide_x;
        draw_soft_shadow(painter, p, RADIUS, t.is_dark);
        painter.fill_rounded_rect(p, RADIUS, t.pill_bg);
        painter.stroke_rounded_rect(p, RADIUS, t.border, 1.0);

        // Marcador redondo: aro blanco relleno con el color, con una sombra fina
        let thumb = |x: f32, y: f32, r: f32, fill: u32| {
            painter.fill_circle(x, y + 1.0, r + 1.5, black.with_alpha(0.28));
            painter.fill_circle(x, y, r, white);
            painter.fill_circle(x, y, r - 2.5, Color::from_hex(fill));
        };

        // 1. Saturación × brillo: el matiz, aclarado hacia la izquierda y oscurecido hacia abajo
        let sv = Self::sv_rect(p);
        painter.fill_rounded_rect(sv, 12.0, Color::from_hex(hsv_to_hex(self.hue, 1.0, 1.0)));
        painter.fill_rounded_rect_gradient(sv, 12.0, &[(0.0, white), (1.0, white.with_alpha(0.0))], false);
        painter.fill_rounded_rect_gradient(sv, 12.0, &[(0.0, black.with_alpha(0.0)), (1.0, black)], true);
        thumb(sv.x + self.sat * sv.w, sv.y + (1.0 - self.val) * sv.h, 9.5, current);

        // 2. Matiz
        let hr = Self::hue_rect(p);
        let stops: Vec<(f32, Color)> = (0..=6)
            .map(|i| (i as f32 / 6.0, Color::from_hex(hsv_to_hex(i as f32 * 60.0, 1.0, 1.0))))
            .collect();
        painter.fill_rounded_rect_gradient(hr, hr.h * 0.5, &stops, false);
        let hue_x = hr.x + (self.hue / 360.0).clamp(0.0, 1.0) * hr.w;
        thumb(
            hue_x.clamp(hr.x + 7.0, hr.x + hr.w - 7.0),
            hr.y + hr.h * 0.5,
            10.0,
            hsv_to_hex(self.hue, 1.0, 1.0),
        );

        // 3. Color anterior | nuevo, código y gotero
        let pr = Self::preview_rect(p);
        painter.fill_rounded_rect(pr, 10.0, Color::from_hex(current));
        painter.push_clip(Rect { w: pr.w * 0.5, ..pr });
        painter.fill_rounded_rect(pr, 10.0, Color::from_hex(self.initial));
        painter.pop_clip();
        painter.stroke_rounded_rect(pr, 10.0, t.border, 1.0);

        let hb = Self::hex_box_rect(p);
        painter.fill_rounded_rect(hb, 10.0, t.strip_bg);
        painter.stroke_rounded_rect(hb, 10.0, t.border, 1.0);
        painter.draw_text(
            "HEX",
            Rect { x: hb.x + 10.0, y: hb.y, w: 30.0, h: hb.h },
            11.5,
            false,
            TextAlign::Left,
            t.text_muted,
        );
        // El cursor solo aparece mientras falta completar el código
        let caret = if self.hex_input.len() < 6 { "|" } else { "" };
        painter.draw_text(
            &format!("#{}{caret}", self.hex_input),
            Rect { x: hb.x + 42.0, y: hb.y, w: hb.w - 46.0, h: hb.h },
            13.5,
            true,
            TextAlign::Left,
            t.text_primary,
        );

        let dr = Self::dropper_rect(p);
        let dropper_hover = hover == Some(PickerPart::Eyedropper);
        painter.fill_rounded_rect(dr, 10.0, if dropper_hover { t.btn_hover } else { t.strip_bg });
        painter.stroke_rounded_rect(dr, 10.0, if dropper_hover { t.accent } else { t.border }, 1.0);
        draw_icon_sized(painter, Icon::Eyedropper, dr, 19.0, if dropper_hover { t.accent } else { t.text_primary });

        // 4. Muestras
        for (i, &hex) in SWATCHES.iter().enumerate() {
            let r = Self::swatch_rect(p, i);
            let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            let hovered = hover == Some(PickerPart::Swatch(i));
            painter.fill_circle(cx, cy, if hovered { 11.5 } else { 10.0 }, Color::from_hex(hex));
            if hex == current {
                painter.stroke_circle(cx, cy, 13.0, t.text_primary, 1.8);
            }
        }

        // 5. Guardar en la isla de colores
        let sr = Self::save_rect(p);
        let saved = presets.contains(&current);
        let full = presets.len() >= MAX_PRESETS;
        let (icon, label, enabled) = if saved {
            (Icon::Check, lang.tr("Ya está en tu paleta", "Already in your palette"), false)
        } else if full {
            (Icon::Close, lang.tr("Paleta llena", "Palette is full"), false)
        } else {
            (Icon::Plus, lang.tr("Guardar en la paleta", "Save to palette"), true)
        };
        let fg = if enabled { white } else { t.text_muted };
        if enabled {
            painter.fill_rounded_rect(sr, 12.0, t.btn_active);
            if hover == Some(PickerPart::Save) {
                painter.fill_rounded_rect(sr, 12.0, white.with_alpha(0.10));
            }
        } else {
            painter.fill_rounded_rect(sr, 12.0, t.strip_bg);
        }
        let text_w = label.chars().count() as f32 * 6.9;
        let x = sr.x + (sr.w - text_w - 24.0) * 0.5;
        draw_icon_sized(painter, icon, Rect { x, y: sr.y, w: 18.0, h: sr.h }, 16.0, fg);
        painter.draw_text(
            label,
            Rect { x: x + 24.0, y: sr.y, w: text_w + 16.0, h: sr.h },
            13.0,
            enabled,
            TextAlign::Left,
            fg,
        );
    }
}

pub fn hsv_to_hex(h: f32, s: f32, v: f32) -> u32 {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let r = ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    let g = ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    let b = ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

pub fn hex_to_hsv(hex: u32) -> (f32, f32, f32) {
    let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (hex & 0xFF) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let h = if delta <= 1e-6 {
        0.0
    } else if (max - r).abs() <= 1e-6 {
        60.0 * (((g - b) / delta) % 6.0)
    } else if (max - g).abs() <= 1e-6 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    (h, s, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_swatch_is_reachable_and_parts_do_not_overlap() {
        let mut m = ColorPickerModal::new(0);
        m.open_with(0x336699);
        let (w, h) = (1400.0, 900.0);
        let p = m.rect(w, h);
        for (i, &hex) in SWATCHES.iter().enumerate() {
            let r = ColorPickerModal::swatch_rect(p, i);
            assert!(r.y + r.h <= ColorPickerModal::save_rect(p).y);
            let hit = m.on_down(w, h, r.x + r.w * 0.5, r.y + r.h * 0.5);
            assert_eq!(hit, ColorPickerAction::Pick(hex));
            assert_eq!(m.current_hex(), hex);
        }
        assert_eq!(m.part_at(w, h, p.x - 1.0, p.y), None);
    }
}
