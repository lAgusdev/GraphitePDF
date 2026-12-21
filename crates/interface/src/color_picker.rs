use platform::{Color, Painter, Rect, TextAlign};

use crate::{
    icons::{Icon, draw_icon_sized, draw_soft_shadow},
    theme::Theme,
};

/// Resultado de una interacción dentro de la ventana flotante de color HSV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPickerAction {
    None,
    Changed(u32),
    AddPreset(u32),
    Close,
}

/// Selector de color HSV flotante estilo VS Code / HTML `<input type="color">`.
pub struct ColorPickerModal {
    pub open: bool,
    pub hue: f32, // 0.0..360.0
    pub sat: f32, // 0.0..=1.0
    pub val: f32, // 0.0..=1.0
    pub hex_input: String,
    dragging_sv: bool,
    dragging_hue: bool,
}

impl ColorPickerModal {
    pub fn new(initial_hex: u32) -> Self {
        let (h, s, v) = hex_to_hsv(initial_hex);
        Self {
            open: false,
            hue: h,
            sat: s,
            val: v,
            hex_input: format!("{initial_hex:06X}"),
            dragging_sv: false,
            dragging_hue: false,
        }
    }

    pub fn open_with(&mut self, hex: u32) {
        let (h, s, v) = hex_to_hsv(hex);
        self.hue = h;
        self.sat = s;
        self.val = v;
        self.hex_input = format!("{hex:06X}");
        self.dragging_sv = false;
        self.dragging_hue = false;
        self.open = true;
    }

    pub fn current_hex(&self) -> u32 {
        hsv_to_hex(self.hue, self.sat, self.val)
    }

    pub fn rect(&self, viewport_w: f32, viewport_h: f32) -> Rect {
        let w = 232.0;
        let h = 278.0;
        Rect {
            x: (viewport_w - 76.0 - w).max(16.0),
            y: ((viewport_h - h) * 0.5).max(112.0),
            w,
            h,
        }
    }

    fn sv_rect(&self, viewport_w: f32, viewport_h: f32) -> Rect {
        let p = self.rect(viewport_w, viewport_h);
        Rect {
            x: p.x + 14.0,
            y: p.y + 34.0,
            w: p.w - 28.0,
            h: 132.0,
        }
    }

    fn hue_rect(&self, viewport_w: f32, viewport_h: f32) -> Rect {
        let p = self.rect(viewport_w, viewport_h);
        Rect {
            x: p.x + 14.0,
            y: p.y + 176.0,
            w: p.w - 28.0,
            h: 16.0,
        }
    }

    fn hex_box_rect(&self, viewport_w: f32, viewport_h: f32) -> Rect {
        let p = self.rect(viewport_w, viewport_h);
        Rect {
            x: p.x + 50.0,
            y: p.y + 202.0,
            w: p.w - 64.0,
            h: 28.0,
        }
    }

    fn add_preset_rect(&self, viewport_w: f32, viewport_h: f32) -> Rect {
        let p = self.rect(viewport_w, viewport_h);
        Rect {
            x: p.x + 14.0,
            y: p.y + 238.0,
            w: p.w - 28.0,
            h: 28.0,
        }
    }

    fn close_btn_rect(&self, viewport_w: f32, viewport_h: f32) -> Rect {
        let p = self.rect(viewport_w, viewport_h);
        Rect {
            x: p.x + p.w - 30.0,
            y: p.y + 6.0,
            w: 22.0,
            h: 22.0,
        }
    }

    pub fn contains(&self, viewport_w: f32, viewport_h: f32, x: f32, y: f32) -> bool {
        self.open && self.rect(viewport_w, viewport_h).contains(x, y)
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging_sv || self.dragging_hue
    }

    fn update_sv(&mut self, viewport_w: f32, viewport_h: f32, x: f32, y: f32) -> u32 {
        let sv = self.sv_rect(viewport_w, viewport_h);
        self.sat = ((x - sv.x) / sv.w).clamp(0.0, 1.0);
        self.val = (1.0 - (y - sv.y) / sv.h).clamp(0.0, 1.0);
        let hex = self.current_hex();
        self.hex_input = format!("{hex:06X}");
        hex
    }

    fn update_hue(&mut self, viewport_w: f32, viewport_h: f32, x: f32) -> u32 {
        let hr = self.hue_rect(viewport_w, viewport_h);
        self.hue = (((x - hr.x) / hr.w).clamp(0.0, 0.9999)) * 360.0;
        let hex = self.current_hex();
        self.hex_input = format!("{hex:06X}");
        hex
    }

    pub fn on_down(
        &mut self,
        viewport_w: f32,
        viewport_h: f32,
        x: f32,
        y: f32,
    ) -> ColorPickerAction {
        if !self.open {
            return ColorPickerAction::None;
        }
        if self.close_btn_rect(viewport_w, viewport_h).contains(x, y) {
            self.open = false;
            return ColorPickerAction::Close;
        }
        if self.sv_rect(viewport_w, viewport_h).contains(x, y) {
            self.dragging_sv = true;
            return ColorPickerAction::Changed(self.update_sv(viewport_w, viewport_h, x, y));
        }
        if self.hue_rect(viewport_w, viewport_h).contains(x, y) {
            self.dragging_hue = true;
            return ColorPickerAction::Changed(self.update_hue(viewport_w, viewport_h, x));
        }
        if self.add_preset_rect(viewport_w, viewport_h).contains(x, y) {
            return ColorPickerAction::AddPreset(self.current_hex());
        }
        ColorPickerAction::None
    }

    pub fn on_move(
        &mut self,
        viewport_w: f32,
        viewport_h: f32,
        x: f32,
        y: f32,
    ) -> ColorPickerAction {
        if self.dragging_sv {
            return ColorPickerAction::Changed(self.update_sv(viewport_w, viewport_h, x, y));
        }
        if self.dragging_hue {
            return ColorPickerAction::Changed(self.update_hue(viewport_w, viewport_h, x));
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
                let (h, s, v) = hex_to_hsv(hex);
                self.hue = h;
                self.sat = s;
                self.val = v;
                return ColorPickerAction::Changed(hex);
            }
            return ColorPickerAction::Changed(self.current_hex());
        }
        ColorPickerAction::None
    }

    pub fn on_backspace(&mut self) -> bool {
        self.open && self.hex_input.pop().is_some()
    }

    pub fn draw(&self, painter: &Painter, viewport_w: f32, viewport_h: f32, t: Theme, slide_x: f32) {
        if !self.open {
            return;
        }
        let mut p = self.rect(viewport_w, viewport_h);
        p.x += slide_x;
        draw_soft_shadow(painter, p, 14.0, t.is_dark);
        painter.fill_rounded_rect(p, 14.0, t.pill_bg);
        painter.stroke_rounded_rect(p, 14.0, t.border, 1.0);

        // Encabezado + botón cerrar
        painter.draw_text(
            "Selector de color",
            Rect { x: p.x + 14.0, y: p.y + 8.0, w: p.w - 48.0, h: 20.0 },
            12.0,
            true,
            TextAlign::Left,
            t.text_primary,
        );
        let mut cr = self.close_btn_rect(viewport_w, viewport_h);
        cr.x += slide_x;
        draw_icon_sized(painter, Icon::Close, cr, 18.0, t.text_muted);

        // 1. Cuadrado 2D Saturación × Brillo (renderizado por celdas en GPU, <0.15ms)
        let mut sv = self.sv_rect(viewport_w, viewport_h);
        sv.x += slide_x;
        let cols = 22usize;
        let rows = 15usize;
        let cw = sv.w / cols as f32;
        let ch = sv.h / rows as f32;
        for r in 0..rows {
            let v = 1.0 - (r as f32 + 0.5) / rows as f32;
            for c in 0..cols {
                let s = (c as f32 + 0.5) / cols as f32;
                let hex = hsv_to_hex(self.hue, s, v);
                painter.fill_rect(
                    Rect {
                        x: sv.x + c as f32 * cw,
                        y: sv.y + r as f32 * ch,
                        w: cw + 0.6,
                        h: ch + 0.6,
                    },
                    Color::from_hex(hex),
                );
            }
        }
        painter.stroke_rounded_rect(sv, 2.0, t.border, 1.0);

        // Indicador actual en el cuadrado SV
        let ind_x = sv.x + self.sat * sv.w;
        let ind_y = sv.y + (1.0 - self.val) * sv.h;
        painter.stroke_circle(ind_x, ind_y, 6.5, Color::from_hex(0x000000), 2.5);
        painter.stroke_circle(ind_x, ind_y, 5.5, Color::from_hex(0xFFFFFF), 1.8);

        // 2. Barra arcoíris de Matiz (Hue 0°..360°)
        let mut hr = self.hue_rect(viewport_w, viewport_h);
        hr.x += slide_x;
        let steps = 36usize;
        let sw = hr.w / steps as f32;
        for i in 0..steps {
            let h_deg = (i as f32 + 0.5) / steps as f32 * 360.0;
            let hex = hsv_to_hex(h_deg, 1.0, 1.0);
            painter.fill_rect(
                Rect {
                    x: hr.x + i as f32 * sw,
                    y: hr.y,
                    w: sw + 0.6,
                    h: hr.h,
                },
                Color::from_hex(hex),
            );
        }
        painter.stroke_rounded_rect(hr, 2.0, t.border, 1.0);

        // Indicador de matiz
        let hue_x = hr.x + (self.hue / 360.0).clamp(0.0, 1.0) * hr.w;
        painter.fill_rounded_rect(
            Rect { x: hue_x - 3.0, y: hr.y - 2.0, w: 6.0, h: hr.h + 4.0 },
            2.0,
            Color::from_hex(0xFFFFFF),
        );
        painter.stroke_rounded_rect(
            Rect { x: hue_x - 3.0, y: hr.y - 2.0, w: 6.0, h: hr.h + 4.0 },
            2.0,
            Color::from_hex(0x18181B),
            1.2,
        );

        // 3. Muestra de color + caja editable #RRGGBB|
        let cur_hex = self.current_hex();
        painter.fill_rounded_rect(
            Rect { x: p.x + 14.0, y: p.y + 202.0, w: 28.0, h: 28.0 },
            6.0,
            Color::from_hex(cur_hex),
        );
        painter.stroke_rounded_rect(
            Rect { x: p.x + 14.0, y: p.y + 202.0, w: 28.0, h: 28.0 },
            6.0,
            t.border,
            1.0,
        );

        let mut hb = self.hex_box_rect(viewport_w, viewport_h);
        hb.x += slide_x;
        painter.fill_rounded_rect(hb, 6.0, t.strip_bg);
        painter.stroke_rounded_rect(hb, 6.0, t.accent, 1.2);
        let hex_text = format!("#{}|", self.hex_input);
        painter.draw_text(
            &hex_text,
            Rect { x: hb.x + 10.0, y: hb.y, w: hb.w - 16.0, h: hb.h },
            13.0,
            true,
            TextAlign::Left,
            t.text_primary,
        );

        // 4. Botón "+ Guardar en paleta"
        let mut add_r = self.add_preset_rect(viewport_w, viewport_h);
        add_r.x += slide_x;
        painter.fill_rounded_rect(add_r, 7.0, t.btn_active);
        painter.draw_text(
            "+ Guardar en paleta",
            add_r,
            12.0,
            true,
            TextAlign::Center,
            Color::from_hex(0xFFFFFF),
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
