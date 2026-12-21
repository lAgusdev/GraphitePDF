use platform::{Color, Painter, Rect, TextAlign};

/// Cuadro de texto guardado en **coordenadas de página** (escala con el zoom y scroll).
#[derive(Debug, Clone)]
pub struct TextBox {
    pub page_index: u32,
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub color_hex: u32,
    pub font_size: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

impl TextBox {
    fn bounds_page(&self) -> Rect {
        let lines = self.text.split('\n').count().max(1) as f32;
        let max_chars = self
            .text
            .split('\n')
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(0)
            .max(10) as f32;
        let w = (max_chars * self.font_size * 0.62 + 24.0).clamp(130.0, 420.0);
        let h = lines * (self.font_size * 1.4) + 12.0;
        Rect {
            x: self.x,
            y: self.y,
            w,
            h,
        }
    }
}

#[derive(Default)]
pub struct TextBoxLayer {
    pub boxes: Vec<TextBox>,
    pub editing: Option<usize>,
}

impl TextBoxLayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Busca el cuadro de texto visible más reciente en `(x, y)` (para la herramienta `Selector`).
    pub fn hit_test(&self, page_index: u32, x: f32, y: f32, rev: u64) -> Option<usize> {
        for (i, b) in self.boxes.iter().enumerate().rev() {
            if b.page_index == page_index
                && b.created_rev <= rev
                && b.deleted_rev.is_none_or(|d| d > rev)
                && b.bounds_page().contains(x, y)
            {
                return Some(i);
            }
        }
        None
    }

    pub fn move_by(&mut self, idx: usize, dx: f32, dy: f32) {
        if let Some(b) = self.boxes.get_mut(idx) {
            b.x = (b.x + dx).max(0.0);
            b.y = (b.y + dy).max(0.0);
        }
    }

    /// Ajusta el tamaño de fuente del cuadro de texto arrastrando su tirador inferior derecho.
    pub fn resize_font_to(&mut self, idx: usize, px: f32, py: f32) {
        let Some(b) = self.boxes.get_mut(idx) else {
            return;
        };
        let lines = b.text.split('\n').count().max(1) as f32;
        let max_chars = b
            .text
            .split('\n')
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(0)
            .max(6) as f32;
        let target_h = (py - b.y - 12.0).max(10.0);
        let target_w = (px - b.x - 24.0).max(20.0);
        let from_h = target_h / (lines * 1.4);
        let from_w = target_w / (max_chars * 0.62);
        b.font_size = from_h.max(from_w * 0.75).clamp(10.0, 72.0);
    }

    pub fn start_editing(&mut self, idx: usize) {
        if idx < self.boxes.len() {
            self.editing = Some(idx);
        }
    }

    pub fn bounds_of(&self, idx: usize) -> Option<Rect> {
        self.boxes.get(idx).map(|b| b.bounds_page())
    }

    pub fn active_text(&self) -> Option<&str> {
        self.editing
            .and_then(|idx| self.boxes.get(idx))
            .map(|tb| tb.text.as_str())
    }

    /// Reemplaza un rango en unidades UTF-16 dentro del cuadro de texto en edición (para corrector ortográfico).
    pub fn replace_active_range(
        &mut self,
        start_u16: usize,
        len_u16: usize,
        replacement: &str,
    ) -> bool {
        let Some(idx) = self.editing else {
            return false;
        };
        let Some(tb) = self.boxes.get_mut(idx) else {
            return false;
        };
        let mut units: Vec<u16> = tb.text.encode_utf16().collect();
        if start_u16 + len_u16 > units.len() {
            return false;
        }
        let rep_u16: Vec<u16> = replacement.encode_utf16().collect();
        units.splice(start_u16..start_u16 + len_u16, rep_u16);
        tb.text = String::from_utf16_lossy(&units);
        true
    }

    /// Inserta un cuadro de texto ya escrito (ej. desde reconocimiento de escritura a mano Ink-to-Text).
    pub fn add_box(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        text: String,
        color_hex: u32,
        font_size: f32,
        rev: u64,
    ) {
        self.finish_editing();
        self.boxes.push(TextBox {
            page_index,
            x,
            y,
            text,
            color_hex,
            font_size,
            created_rev: rev,
            deleted_rev: None,
        });
    }

    /// Al hacer clic con la herramienta `Texto`, edita un cuadro existente o crea uno nuevo.
    /// Devuelve `true` si creó un cuadro nuevo (para avanzar la revisión).
    pub fn click_at(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        color_hex: u32,
        font_size: f32,
        rev: u64,
    ) -> bool {
        self.finish_editing();

        // Si clickeó sobre un cuadro visible existente, lo vuelve a abrir para editar
        if let Some(idx) = self.boxes.iter().position(|b| {
            b.page_index == page_index
                && b.created_rev <= rev
                && b.deleted_rev.is_none_or(|d| d > rev)
                && b.bounds_page().contains(x, y)
        }) {
            self.editing = Some(idx);
            return false;
        }

        self.boxes.push(TextBox {
            page_index,
            x,
            y: (y - font_size * 0.7).max(0.0),
            text: String::new(),
            color_hex,
            font_size,
            created_rev: rev,
            deleted_rev: None,
        });
        self.editing = Some(self.boxes.len() - 1);
        true
    }

    pub fn push_char(&mut self, ch: char) -> bool {
        let Some(idx) = self.editing else {
            return false;
        };
        if let Some(tb) = self.boxes.get_mut(idx) {
            tb.text.push(ch);
            return true;
        }
        false
    }

    pub fn backspace(&mut self) -> bool {
        let Some(idx) = self.editing else {
            return false;
        };
        if let Some(tb) = self.boxes.get_mut(idx) {
            return tb.text.pop().is_some();
        }
        false
    }

    pub fn newline(&mut self) -> bool {
        self.push_char('\n')
    }

    pub fn finish_editing(&mut self) -> bool {
        let Some(idx) = self.editing.take() else {
            return false;
        };
        if let Some(tb) = self.boxes.get(idx)
            && tb.text.trim().is_empty()
        {
            self.boxes.remove(idx);
        }
        true
    }

    pub fn truncate_after(&mut self, rev: u64) {
        self.finish_editing();
        self.boxes.retain(|b| b.created_rev <= rev);
        for b in &mut self.boxes {
            if b.deleted_rev.is_some_and(|d| d > rev) {
                b.deleted_rev = None;
            }
        }
    }

    pub fn erase_in_rect(&mut self, page_index: u32, area: Rect, rev: u64) -> bool {
        self.finish_editing();
        let mut erased = false;
        for b in &mut self.boxes {
            if b.page_index != page_index {
                continue;
            }
            if !(b.created_rev <= rev && b.deleted_rev.is_none_or(|d| d > rev)) {
                continue;
            }
            let r = b.bounds_page();
            let intersects = r.x + r.w >= area.x
                && r.x <= area.x + area.w
                && r.y + r.h >= area.y
                && r.y <= area.y + area.h;
            if intersects {
                b.deleted_rev = Some(rev);
                erased = true;
            }
        }
        erased
    }

    pub fn erase_at(&mut self, page_index: u32, x: f32, y: f32, radius: f32, rev: u64) -> bool {
        self.finish_editing();
        let mut erased = false;
        for b in &mut self.boxes {
            if b.page_index != page_index {
                continue;
            }
            if !(b.created_rev <= rev && b.deleted_rev.is_none_or(|d| d > rev)) {
                continue;
            }
            let r = b.bounds_page();
            let expanded = Rect {
                x: r.x - radius,
                y: r.y - radius,
                w: r.w + radius * 2.0,
                h: r.h + radius * 2.0,
            };
            if expanded.contains(x, y) {
                b.deleted_rev = Some(rev);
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
        accent: Color,
        rev: u64,
    ) {
        if src_w <= 0.0 || src_h <= 0.0 {
            return;
        }
        let scale_x = page_rect.w / src_w;
        let scale_y = page_rect.h / src_h;
        let scale = (scale_x + scale_y) * 0.5;

        for (i, tb) in self.boxes.iter().enumerate() {
            if tb.page_index != page_index {
                continue;
            }
            if !(tb.created_rev <= rev && tb.deleted_rev.is_none_or(|d| d > rev)) {
                continue;
            }
            let is_editing = self.editing == Some(i);
            let b = tb.bounds_page();
            let screen_box = Rect {
                x: page_rect.x + b.x * scale_x,
                y: page_rect.y + b.y * scale_y,
                w: b.w * scale_x,
                h: b.h * scale_y,
            };

            if is_editing {
                painter.stroke_rounded_rect(screen_box, 4.0, accent, 1.5);
            }

            let font_px = (tb.font_size * scale).clamp(8.0, 96.0);
            let line_h = font_px * 1.38;
            let color = Color::from_hex(tb.color_hex);

            let lines: Vec<&str> = tb.text.split('\n').collect();
            for (li, line) in lines.iter().enumerate() {
                let display = if is_editing && li + 1 == lines.len() {
                    format!("{line}|")
                } else {
                    (*line).to_string()
                };
                let line_rect = Rect {
                    x: screen_box.x + 6.0 * scale,
                    y: screen_box.y + 4.0 * scale + (li as f32) * line_h,
                    w: (screen_box.w - 12.0 * scale).max(20.0),
                    h: line_h,
                };
                painter.draw_text(&display, line_rect, font_px, false, TextAlign::Left, color);
            }
        }
    }
}
