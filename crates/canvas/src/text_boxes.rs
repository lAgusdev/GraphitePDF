use graphite_core::{TEXT_MIN_WIDTH as MIN_WIDTH, TextBoxData, text_wrap_width};
pub use graphite_core::TEXT_PAD;
use platform::{
    Color, Painter, Rect, measure_text, text_caret_position, text_hit_test, text_range_rects,
};

use crate::geometry::{Xform, point_in_polygon, rotate_point, rotated_rect_bounds};


/// Cuadro de texto guardado en **coordenadas de página** (escala con el zoom y scroll).
#[derive(Debug, Clone, PartialEq)]
pub struct TextBox {
    pub uid: u64,
    pub page_index: u32,
    pub x: f32,
    pub y: f32,
    pub text: String,
    pub color_hex: u32,
    pub font_size: f32,
    pub bold: bool,
    pub underline: bool,
    pub strikethrough: bool,
    /// Ancho de ajuste de línea (`0` = automático).
    pub width: f32,
    /// Rotación en radianes alrededor del centro del cuadro.
    pub rotation: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

impl TextBox {
    pub fn from_data(d: TextBoxData) -> Self {
        Self {
            uid: d.uid,
            page_index: d.page_index,
            x: d.x,
            y: d.y,
            text: d.text,
            color_hex: d.color_hex,
            font_size: d.font_size,
            bold: d.bold,
            underline: d.underline,
            strikethrough: d.strikethrough,
            width: d.width,
            rotation: d.rotation,
            created_rev: d.created_rev,
            deleted_rev: d.deleted_rev,
        }
    }

    pub fn to_data(&self) -> TextBoxData {
        TextBoxData {
            uid: self.uid,
            page_index: self.page_index,
            x: self.x,
            y: self.y,
            text: self.text.clone(),
            color_hex: self.color_hex,
            font_size: self.font_size,
            bold: self.bold,
            underline: self.underline,
            strikethrough: self.strikethrough,
            width: self.width,
            rotation: self.rotation,
            created_rev: self.created_rev,
            deleted_rev: self.deleted_rev,
        }
    }

    pub fn is_visible(&self, rev: u64) -> bool {
        self.created_rev <= rev && self.deleted_rev.is_none_or(|d| d > rev)
    }

    /// Ancho de ajuste del texto (sin márgenes), en unidades de página.
    pub fn wrap_width(&self) -> f32 {
        let natural = if self.width > 0.0 {
            0.0
        } else {
            measure_text(&self.text, self.font_size, self.bold, 0.0).width
        };
        text_wrap_width(self.width, natural)
    }

    /// Caja sin rotación en unidades de página (medida real con DirectWrite).
    pub fn raw_bounds(&self) -> Rect {
        let wrap = self.wrap_width();
        let sample = if self.text.is_empty() { "M" } else { &self.text };
        let m = measure_text(sample, self.font_size, self.bold, wrap);
        let line_h = self.font_size * 1.33;
        let text_w = if self.width > 0.0 {
            wrap
        } else if self.text.is_empty() {
            MIN_WIDTH
        } else {
            m.width.max(MIN_WIDTH * 0.5)
        };
        // El texto que termina en salto de línea agrega una línea vacía
        let extra = if self.text.ends_with('\n') { line_h } else { 0.0 };
        Rect {
            x: self.x,
            y: self.y,
            w: text_w + 2.0 * TEXT_PAD,
            h: m.height.max(line_h) + extra + 2.0 * TEXT_PAD,
        }
    }

    /// Caja contenedora en unidades de página (considerando rotación).
    pub fn bounds(&self) -> Rect {
        rotated_rect_bounds(self.raw_bounds(), self.rotation)
    }

    fn apply_xform(&mut self, xf: &Xform) {
        let raw_w = self.raw_bounds().w;
        let (x, y) = xf.apply(self.x, self.y);
        self.x = x;
        self.y = y;
        let width_only = (xf.sy - 1.0).abs() < 1e-4 && (xf.sx - 1.0).abs() > 1e-4;
        let height_only = (xf.sx - 1.0).abs() < 1e-4 && (xf.sy - 1.0).abs() > 1e-4;
        if width_only {
            self.width = (raw_w * xf.sx.abs()).max(MIN_WIDTH + 2.0 * TEXT_PAD);
        } else if height_only {
            self.font_size = (self.font_size * xf.sy.abs()).clamp(6.0, 160.0);
        } else {
            let s = xf.width_scale();
            self.font_size = (self.font_size * s).clamp(6.0, 160.0);
            if self.width > 0.0 {
                self.width = (self.width * xf.sx.abs()).max(MIN_WIDTH + 2.0 * TEXT_PAD);
            }
        }
    }

    fn apply_rotation(&mut self, cx: f32, cy: f32, angle: f32) {
        let rb = self.raw_bounds();
        let mx = rb.x + rb.w * 0.5;
        let my = rb.y + rb.h * 0.5;
        let (nx, ny) = rotate_point(mx, my, cx, cy, angle);
        self.x += nx - mx;
        self.y += ny - my;
        self.rotation = (self.rotation + angle).rem_euclid(std::f32::consts::TAU);
    }
}

/// Convierte un índice de byte (en límite de carácter) a unidades UTF-16.
fn byte_to_u16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

/// Convierte unidades UTF-16 a índice de byte (redondeando al carácter).
fn u16_to_byte(text: &str, units: usize) -> usize {
    let mut count = 0;
    for (i, ch) in text.char_indices() {
        if count >= units {
            return i;
        }
        count += ch.len_utf16();
    }
    text.len()
}

fn prev_char(text: &str, i: usize) -> usize {
    text[..i].char_indices().next_back().map(|(j, _)| j).unwrap_or(0)
}

fn next_char(text: &str, i: usize) -> usize {
    text[i..].chars().next().map(|c| i + c.len_utf8()).unwrap_or(text.len())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_word(text: &str, i: usize) -> usize {
    let mut j = i;
    // saltar espacios/puntuación y luego la palabra
    while j > 0 {
        let p = prev_char(text, j);
        if is_word(text[p..].chars().next().unwrap_or(' ')) {
            break;
        }
        j = p;
    }
    while j > 0 {
        let p = prev_char(text, j);
        if !is_word(text[p..].chars().next().unwrap_or(' ')) {
            break;
        }
        j = p;
    }
    j
}

fn next_word(text: &str, i: usize) -> usize {
    let mut j = i;
    while j < text.len() && !is_word(text[j..].chars().next().unwrap_or(' ')) {
        j = next_char(text, j);
    }
    while j < text.len() && is_word(text[j..].chars().next().unwrap_or(' ')) {
        j = next_char(text, j);
    }
    j
}

/// Estado del cuadro en edición. Los índices son bytes en límites de carácter.
#[derive(Debug, Clone)]
pub struct TextEditor {
    pub uid: u64,
    pub caret: usize,
    pub anchor: usize,
    /// Uid del cuadro original si se está editando una copia (copia-en-escritura).
    original: Option<u64>,
    /// Texto/estilo al empezar, para saber si hubo cambios.
    initial: Option<TextBox>,
    /// Columna horizontal preferida al moverse con ↑/↓.
    preferred_x: Option<f32>,
}

impl TextEditor {
    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn range(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }
}

/// Resultado de terminar una edición.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishOutcome {
    /// No había edición activa.
    None,
    /// Hubo cambios reales (queda en el historial).
    Changed,
    /// Sin cambios: se revirtió la copia y la revisión puede descartarse.
    Unchanged,
}

#[derive(Default)]
pub struct TextBoxLayer {
    pub boxes: Vec<TextBox>,
    pub editor: Option<TextEditor>,
}

impl TextBoxLayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_data(data: Vec<TextBoxData>) -> Self {
        Self {
            boxes: data.into_iter().map(TextBox::from_data).collect(),
            editor: None,
        }
    }

    pub fn is_editing(&self) -> bool {
        self.editor.is_some()
    }

    pub fn editing_uid(&self) -> Option<u64> {
        self.editor.as_ref().map(|e| e.uid)
    }

    fn idx(&self, uid: u64) -> Option<usize> {
        self.boxes.iter().position(|b| b.uid == uid)
    }

    pub fn get(&self, uid: u64) -> Option<&TextBox> {
        self.boxes.iter().find(|b| b.uid == uid)
    }

    fn active(&self) -> Option<(&TextEditor, &TextBox)> {
        let ed = self.editor.as_ref()?;
        let b = self.get(ed.uid)?;
        Some((ed, b))
    }

    fn active_mut(&mut self) -> Option<(&mut TextEditor, &mut TextBox)> {
        let ed = self.editor.as_mut()?;
        let b = self.boxes.iter_mut().find(|b| b.uid == ed.uid)?;
        Some((ed, b))
    }

    /// Cuadro de texto visible más reciente en `(x, y)`.
    pub fn hit_test(&self, page_index: u32, x: f32, y: f32, rev: u64) -> Option<u64> {
        self.boxes
            .iter()
            .rev()
            .find(|b| {
                if b.page_index != page_index || !b.is_visible(rev) {
                    return false;
                }
                let rb = b.raw_bounds();
                let (lx, ly) = rotate_point(x, y, rb.x + rb.w * 0.5, rb.y + rb.h * 0.5, -b.rotation);
                rb.contains(lx, ly)
            })
            .map(|b| b.uid)
    }

    pub fn bounds_of(&self, uids: &[u64]) -> Option<Rect> {
        self.boxes
            .iter()
            .filter(|b| uids.contains(&b.uid))
            .map(|b| b.bounds())
            .reduce(|a, b| a.union(&b))
    }

    pub fn active_text(&self) -> Option<&str> {
        self.active().map(|(_, b)| b.text.as_str())
    }

    pub fn active_box(&self) -> Option<&TextBox> {
        self.active().map(|(_, b)| b)
    }

    /// Crea un cuadro nuevo y lo deja en edición.
    #[allow(clippy::too_many_arguments)]
    pub fn new_box(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        color_hex: u32,
        font_size: f32,
        bold: bool,
        underline: bool,
        strikethrough: bool,
        rev: u64,
        uid: u64,
    ) {
        self.boxes.push(TextBox {
            uid,
            page_index,
            x,
            y: (y - font_size * 0.7 - TEXT_PAD).max(0.0),
            text: String::new(),
            color_hex,
            font_size,
            bold,
            underline,
            strikethrough,
            width: 0.0,
            rotation: 0.0,
            created_rev: rev,
            deleted_rev: None,
        });
        self.editor = Some(TextEditor {
            uid,
            caret: 0,
            anchor: 0,
            original: None,
            initial: None,
            preferred_x: None,
        });
    }

    /// Inserta un cuadro ya escrito (ej. reconocimiento de escritura a mano o pegar texto).
    #[allow(clippy::too_many_arguments)]
    pub fn add_box(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        text: String,
        color_hex: u32,
        font_size: f32,
        rev: u64,
        uid: u64,
    ) {
        self.boxes.push(TextBox {
            uid,
            page_index,
            x,
            y,
            text,
            color_hex,
            font_size,
            bold: false,
            underline: false,
            strikethrough: false,
            width: 0.0,
            rotation: 0.0,
            created_rev: rev,
            deleted_rev: None,
        });
    }

    /// Empieza a editar un cuadro existente. Si nació en una revisión anterior se edita una copia,
    /// así `Ctrl+Z` devuelve el texto previo. `(px, py)` ubica el cursor (unidades de página).
    pub fn begin_edit(&mut self, uid: u64, rev: u64, next_uid: &mut u64, at: Option<(f32, f32)>) -> bool {
        let Some(i) = self.idx(uid) else { return false };
        if !self.boxes[i].is_visible(rev) {
            return false;
        }
        let initial = self.boxes[i].clone();
        let (edit_uid, original) = if self.boxes[i].created_rev == rev {
            (uid, None)
        } else {
            self.boxes[i].deleted_rev = Some(rev);
            let mut copy = self.boxes[i].clone();
            copy.uid = *next_uid;
            *next_uid += 1;
            copy.created_rev = rev;
            copy.deleted_rev = None;
            let new_uid = copy.uid;
            self.boxes.push(copy);
            (new_uid, Some(uid))
        };
        let len = initial.text.len();
        self.editor = Some(TextEditor {
            uid: edit_uid,
            caret: len,
            anchor: len,
            original,
            initial: Some(initial),
            preferred_x: None,
        });
        if let Some((px, py)) = at {
            self.place_caret(px, py, false);
        }
        true
    }

    /// Termina la edición. Los cuadros vacíos se eliminan; si no cambió nada se revierte la copia.
    pub fn finish_editing(&mut self) -> FinishOutcome {
        let Some(ed) = self.editor.take() else {
            return FinishOutcome::None;
        };
        let Some(i) = self.idx(ed.uid) else {
            return FinishOutcome::None;
        };
        let current = self.boxes[i].clone();
        let unchanged = ed.initial.as_ref().is_some_and(|init| {
            init.text == current.text
                && init.font_size == current.font_size
                && init.bold == current.bold
                && init.underline == current.underline
                && init.strikethrough == current.strikethrough
                && init.color_hex == current.color_hex
                && init.width == current.width
                && init.x == current.x
                && init.y == current.y
                && init.rotation == current.rotation
        });
        if unchanged {
            // Deshacemos la copia: el original vuelve a estar vigente
            if let Some(orig) = ed.original {
                self.boxes.remove(i);
                if let Some(o) = self.boxes.iter_mut().find(|b| b.uid == orig) {
                    o.deleted_rev = None;
                }
            }
            return FinishOutcome::Unchanged;
        }
        if current.text.trim().is_empty() {
            // Vacío: si era nuevo, desaparece; si era una copia, el original queda borrado (borrar texto)
            self.boxes.remove(i);
            return if ed.original.is_some() {
                FinishOutcome::Changed
            } else {
                FinishOutcome::Unchanged
            };
        }
        FinishOutcome::Changed
    }

    // ───────────── edición ─────────────

    fn delete_selection(ed: &mut TextEditor, b: &mut TextBox) -> bool {
        if !ed.has_selection() {
            return false;
        }
        let (s, e) = ed.range();
        b.text.replace_range(s..e, "");
        ed.caret = s;
        ed.anchor = s;
        true
    }

    pub fn insert_str(&mut self, s: &str) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        Self::delete_selection(ed, b);
        let clean: String = s.replace("\r\n", "\n").replace('\r', "\n");
        b.text.insert_str(ed.caret, &clean);
        ed.caret += clean.len();
        ed.anchor = ed.caret;
        ed.preferred_x = None;
        true
    }

    pub fn push_char(&mut self, ch: char) -> bool {
        let mut buf = [0u8; 4];
        self.insert_str(ch.encode_utf8(&mut buf))
    }

    pub fn newline(&mut self) -> bool {
        self.insert_str("\n")
    }

    /// Retroceso: borra la selección o el carácter anterior (`word` = palabra entera, Ctrl).
    pub fn backspace(&mut self, word: bool) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        if Self::delete_selection(ed, b) {
            return true;
        }
        if ed.caret == 0 {
            return false;
        }
        let start = if word { prev_word(&b.text, ed.caret) } else { prev_char(&b.text, ed.caret) };
        b.text.replace_range(start..ed.caret, "");
        ed.caret = start;
        ed.anchor = start;
        ed.preferred_x = None;
        true
    }

    /// Supr: borra la selección o el carácter siguiente (`word` = palabra entera, Ctrl).
    pub fn delete_forward(&mut self, word: bool) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        if Self::delete_selection(ed, b) {
            return true;
        }
        if ed.caret >= b.text.len() {
            return false;
        }
        let end = if word { next_word(&b.text, ed.caret) } else { next_char(&b.text, ed.caret) };
        b.text.replace_range(ed.caret..end, "");
        ed.preferred_x = None;
        true
    }

    fn set_caret(ed: &mut TextEditor, pos: usize, extend: bool) {
        ed.caret = pos;
        if !extend {
            ed.anchor = pos;
        }
    }

    pub fn move_left(&mut self, word: bool, extend: bool) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        let pos = if !extend && ed.has_selection() {
            ed.range().0
        } else if word {
            prev_word(&b.text, ed.caret)
        } else {
            prev_char(&b.text, ed.caret)
        };
        Self::set_caret(ed, pos, extend);
        ed.preferred_x = None;
        true
    }

    pub fn move_right(&mut self, word: bool, extend: bool) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        let pos = if !extend && ed.has_selection() {
            ed.range().1
        } else if word {
            next_word(&b.text, ed.caret)
        } else {
            next_char(&b.text, ed.caret)
        };
        Self::set_caret(ed, pos, extend);
        ed.preferred_x = None;
        true
    }

    /// Inicio/Fin de la línea visual (o del texto con `whole`, Ctrl).
    pub fn move_home_end(&mut self, end: bool, whole: bool, extend: bool) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        let pos = if whole {
            if end { b.text.len() } else { 0 }
        } else {
            let wrap = b.wrap_width();
            let caret16 = byte_to_u16(&b.text, ed.caret);
            let (_, cy, lh) = text_caret_position(&b.text, b.font_size, b.bold, wrap, caret16);
            let target_x = if end { 1.0e6 } else { -1.0e6 };
            let hit = text_hit_test(&b.text, b.font_size, b.bold, wrap, target_x, cy + lh * 0.5);
            u16_to_byte(&b.text, hit)
        };
        Self::set_caret(ed, pos, extend);
        ed.preferred_x = None;
        true
    }

    /// ↑/↓ entre líneas visuales manteniendo la columna.
    pub fn move_vertical(&mut self, down: bool, extend: bool) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        let wrap = b.wrap_width();
        let caret16 = byte_to_u16(&b.text, ed.caret);
        let (cx, cy, lh) = text_caret_position(&b.text, b.font_size, b.bold, wrap, caret16);
        let x = *ed.preferred_x.get_or_insert(cx);
        let ty = if down { cy + lh * 1.5 } else { cy - lh * 0.5 };
        let pos = if ty < 0.0 {
            0
        } else {
            u16_to_byte(&b.text, text_hit_test(&b.text, b.font_size, b.bold, wrap, x, ty))
        };
        let pref = ed.preferred_x;
        Self::set_caret(ed, pos, extend);
        ed.preferred_x = pref;
        true
    }

    pub fn select_all(&mut self) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        ed.anchor = 0;
        ed.caret = b.text.len();
        true
    }

    /// Selecciona la palabra bajo el cursor (doble clic).
    pub fn select_word_at_caret(&mut self) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        let start = prev_word(&b.text, next_char(&b.text, ed.caret).min(b.text.len()));
        let end = next_word(&b.text, start);
        ed.anchor = start;
        ed.caret = end;
        true
    }

    pub fn selected_text(&self) -> Option<String> {
        let (ed, b) = self.active()?;
        ed.has_selection().then(|| {
            let (s, e) = ed.range();
            b.text[s..e].to_string()
        })
    }

    /// Corta la selección y la devuelve (para el portapapeles).
    pub fn cut_selection(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        let (ed, b) = self.active_mut()?;
        Self::delete_selection(ed, b);
        Some(text)
    }

    /// Ubica el cursor en el punto `(px, py)` (unidades de página). `extend` = arrastre/Shift.
    pub fn place_caret(&mut self, px: f32, py: f32, extend: bool) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        let wrap = b.wrap_width();
        let rb = b.raw_bounds();
        let (rx, ry) = rotate_point(px, py, rb.x + rb.w * 0.5, rb.y + rb.h * 0.5, -b.rotation);
        let lx = rx - b.x - TEXT_PAD;
        let ly = ry - b.y - TEXT_PAD;
        let hit = text_hit_test(&b.text, b.font_size, b.bold, wrap, lx, ly);
        Self::set_caret(ed, u16_to_byte(&b.text, hit), extend);
        ed.preferred_x = None;
        true
    }

    /// Reemplaza un rango en unidades UTF-16 del cuadro en edición (corrector ortográfico).
    pub fn replace_active_range(&mut self, start_u16: usize, len_u16: usize, replacement: &str) -> bool {
        let Some((ed, b)) = self.active_mut() else { return false };
        let s = u16_to_byte(&b.text, start_u16);
        let e = u16_to_byte(&b.text, start_u16 + len_u16);
        if e < s || e > b.text.len() {
            return false;
        }
        b.text.replace_range(s..e, replacement);
        ed.caret = s + replacement.len();
        ed.anchor = ed.caret;
        true
    }

    /// Cambia negrita / tamaño / color del cuadro en edición.
    pub fn style_active(
        &mut self,
        bold: Option<bool>,
        underline: Option<bool>,
        strikethrough: Option<bool>,
        font_size: Option<f32>,
        color: Option<u32>,
    ) -> bool {
        let Some((_, b)) = self.active_mut() else { return false };
        if let Some(v) = bold {
            b.bold = v;
        }
        if let Some(v) = underline {
            b.underline = v;
        }
        if let Some(v) = strikethrough {
            b.strikethrough = v;
        }
        if let Some(v) = font_size {
            b.font_size = v.clamp(6.0, 160.0);
        }
        if let Some(v) = color {
            b.color_hex = v;
        }
        true
    }

    /// Fija el ancho de ajuste del cuadro en edición (tirador lateral).
    pub fn set_active_width(&mut self, width: f32) -> bool {
        let Some((_, b)) = self.active_mut() else { return false };
        b.width = width.max(MIN_WIDTH + 2.0 * TEXT_PAD);
        true
    }

    // ───────────── historial y selección ─────────────

    pub fn truncate_after(&mut self, rev: u64) {
        self.finish_editing();
        self.boxes.retain(|b| b.created_rev <= rev);
        for b in &mut self.boxes {
            if b.deleted_rev.is_some_and(|d| d > rev) {
                b.deleted_rev = None;
            }
        }
    }

    pub fn compact_before(&mut self, min_rev: u64) -> usize {
        let before = self.boxes.len();
        self.boxes.retain(|b| b.deleted_rev.is_none_or(|d| d > min_rev));
        before - self.boxes.len()
    }

    pub fn erase_in_rect(&mut self, page_index: u32, area: Rect, rev: u64) -> bool {
        let mut erased = false;
        for b in &mut self.boxes {
            if b.page_index == page_index && b.is_visible(rev) && b.bounds().intersects(&area) {
                b.deleted_rev = Some(rev);
                erased = true;
            }
        }
        erased
    }

    pub fn erase_at(&mut self, page_index: u32, x: f32, y: f32, radius: f32, rev: u64) -> bool {
        let mut erased = false;
        let editing = self.editing_uid();
        self.boxes.retain_mut(|b| {
            if Some(b.uid) == editing
                || b.page_index != page_index
                || !b.is_visible(rev)
                || !b.bounds().inflate(radius).contains(x, y)
            {
                return true;
            }
            erased = true;
            if b.created_rev == rev {
                return false;
            }
            b.deleted_rev = Some(rev);
            true
        });
        erased
    }

    pub fn select_in_polygon(&self, page_index: u32, polygon: &[(f32, f32)], rev: u64) -> Vec<u64> {
        self.boxes
            .iter()
            .filter(|b| b.page_index == page_index && b.is_visible(rev))
            .filter(|b| {
                let r = b.bounds();
                point_in_polygon(r.x + r.w * 0.5, r.y + r.h * 0.5, polygon)
            })
            .map(|b| b.uid)
            .collect()
    }

    fn copy_on_write(&mut self, uid: u64, rev: u64, next_uid: &mut u64) -> Option<usize> {
        let i = self.boxes.iter().position(|b| b.uid == uid && b.is_visible(rev))?;
        if self.boxes[i].created_rev == rev {
            return Some(i);
        }
        self.boxes[i].deleted_rev = Some(rev);
        let mut copy = self.boxes[i].clone();
        copy.uid = *next_uid;
        *next_uid += 1;
        copy.created_rev = rev;
        copy.deleted_rev = None;
        self.boxes.push(copy);
        Some(self.boxes.len() - 1)
    }

    pub fn transform(&mut self, uids: &[u64], xf: &Xform, rev: u64, next_uid: &mut u64) -> Vec<u64> {
        let mut out = Vec::new();
        for &uid in uids {
            if let Some(i) = self.copy_on_write(uid, rev, next_uid) {
                self.boxes[i].apply_xform(xf);
                out.push(self.boxes[i].uid);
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
                self.boxes[i].apply_rotation(cx, cy, angle);
                out.push(self.boxes[i].uid);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restyle(
        &mut self,
        uids: &[u64],
        color: Option<u32>,
        bold: Option<bool>,
        underline: Option<bool>,
        strikethrough: Option<bool>,
        font_size: Option<f32>,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::new();
        for &uid in uids {
            if let Some(i) = self.copy_on_write(uid, rev, next_uid) {
                let b = &mut self.boxes[i];
                if let Some(c) = color {
                    b.color_hex = c;
                }
                if let Some(v) = bold {
                    b.bold = v;
                }
                if let Some(v) = underline {
                    b.underline = v;
                }
                if let Some(v) = strikethrough {
                    b.strikethrough = v;
                }
                if let Some(v) = font_size {
                    b.font_size = v.clamp(6.0, 160.0);
                }
                out.push(b.uid);
            }
        }
        out
    }

    pub fn delete(&mut self, uids: &[u64], rev: u64) -> bool {
        let mut any = false;
        self.boxes.retain_mut(|b| {
            if !uids.contains(&b.uid) || !b.is_visible(rev) {
                return true;
            }
            any = true;
            if b.created_rev == rev {
                return false;
            }
            b.deleted_rev = Some(rev);
            true
        });
        any
    }

    pub fn insert_copies(
        &mut self,
        sources: &[TextBox],
        page_index: u32,
        xf: &Xform,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::new();
        for src in sources {
            let mut b = src.clone();
            b.apply_xform(xf);
            b.uid = *next_uid;
            *next_uid += 1;
            b.page_index = page_index;
            b.created_rev = rev;
            b.deleted_rev = None;
            out.push(b.uid);
            self.boxes.push(b);
        }
        out
    }

    pub fn duplicate_page(&mut self, from_page: u32, to_page: u32, rev: u64, next_uid: &mut u64) {
        let sources: Vec<TextBox> = self
            .boxes
            .iter()
            .filter(|b| b.page_index == from_page && b.is_visible(rev))
            .cloned()
            .collect();
        self.insert_copies(&sources, to_page, &Xform::identity(), rev, next_uid);
    }

    // ───────────── dibujo ─────────────

    #[allow(clippy::too_many_arguments)]
    pub fn draw_page(
        &self,
        painter: &Painter,
        page_index: u32,
        page_rect: Rect,
        src_w: f32,
        src_h: f32,
        accent: Color,
        rev: u64,
        caret_visible: bool,
        view: Rect,
    ) {
        if src_w <= 0.0 || src_h <= 0.0 {
            return;
        }
        let scale_x = page_rect.w / src_w;
        let scale_y = page_rect.h / src_h;
        let scale = (scale_x + scale_y) * 0.5;
        let editing = self.editor.as_ref();

        for tb in &self.boxes {
            if tb.page_index != page_index || !tb.is_visible(rev) {
                continue;
            }
            let is_editing = editing.is_some_and(|e| e.uid == tb.uid);
            // Debajo de lo visible: ni siquiera hace falta medirlo
            if !is_editing && tb.rotation == 0.0 && page_rect.y + tb.y * scale_y > view.y + view.h {
                continue;
            }
            let b = tb.raw_bounds();
            let screen_box = Rect {
                x: page_rect.x + b.x * scale_x,
                y: page_rect.y + b.y * scale_y,
                w: b.w * scale_x,
                h: b.h * scale_y,
            };
            let reach = rotated_rect_bounds(screen_box, tb.rotation).inflate(tb.font_size * scale);
            if !is_editing && !reach.intersects(&view) {
                continue;
            }
            let origin_x = screen_box.x + TEXT_PAD * scale_x;
            let origin_y = screen_box.y + TEXT_PAD * scale_y;
            let wrap = tb.wrap_width();
            let font_px = tb.font_size * scale;
            let scx = screen_box.x + screen_box.w * 0.5;
            let scy = screen_box.y + screen_box.h * 0.5;

            painter.with_rotation(scx, scy, tb.rotation, || {
                if is_editing {
                    painter.stroke_rounded_rect(screen_box, 4.0, accent, 1.5);
                    let ed = editing.unwrap();
                    if ed.has_selection() {
                        let (s, e) = ed.range();
                        let rects = text_range_rects(
                            &tb.text,
                            tb.font_size,
                            tb.bold,
                            wrap,
                            byte_to_u16(&tb.text, s),
                            byte_to_u16(&tb.text, e),
                        );
                        for r in rects {
                            painter.fill_rect(
                                Rect {
                                    x: origin_x + r.x * scale,
                                    y: origin_y + r.y * scale,
                                    w: r.w * scale,
                                    h: r.h * scale,
                                },
                                accent.with_alpha(0.28),
                            );
                        }
                    }
                }

                painter.draw_text_block_styled(
                    &tb.text,
                    origin_x,
                    origin_y,
                    wrap * scale,
                    font_px,
                    tb.bold,
                    tb.underline,
                    tb.strikethrough,
                    Color::from_hex(tb.color_hex),
                );

                if is_editing && caret_visible {
                    let ed = editing.unwrap();
                    let (cx, cy, ch) = text_caret_position(
                        &tb.text,
                        tb.font_size,
                        tb.bold,
                        wrap,
                        byte_to_u16(&tb.text, ed.caret),
                    );
                    let x = origin_x + cx * scale;
                    let y = origin_y + cy * scale;
                    painter.fill_rect(
                        Rect { x: x - 0.75, y, w: 1.5, h: ch * scale },
                        Color::from_hex(tb.color_hex),
                    );
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editing_layer(text: &str) -> TextBoxLayer {
        let mut l = TextBoxLayer::new();
        l.new_box(0, 0.0, 0.0, 0, 16.0, false, false, false, 1, 1);
        l.insert_str(text);
        l
    }

    #[test]
    fn caret_editing_and_words() {
        let mut l = editing_layer("hola mundo");
        l.move_left(true, false);
        assert_eq!(l.editor.as_ref().unwrap().caret, 5);
        l.insert_str("lindo ");
        assert_eq!(l.active_text(), Some("hola lindo mundo"));
        l.backspace(true);
        assert_eq!(l.active_text(), Some("hola mundo"));
        l.move_home_end(false, true, false);
        l.delete_forward(true);
        assert_eq!(l.active_text(), Some(" mundo"));
    }

    #[test]
    fn selection_cut_and_unicode() {
        let mut l = editing_layer("año 😀 fin");
        l.select_all();
        assert_eq!(l.selected_text().as_deref(), Some("año 😀 fin"));
        l.move_home_end(false, true, false);
        l.move_right(false, true);
        l.move_right(false, true);
        assert_eq!(l.cut_selection().as_deref(), Some("añ"));
        assert_eq!(l.active_text(), Some("o 😀 fin"));
        // Rango UTF-16 del corrector: "😀" ocupa 2 unidades
        assert!(l.replace_active_range(2, 2, ":)"));
        assert_eq!(l.active_text(), Some("o :) fin"));
    }

    #[test]
    fn editing_existing_box_is_undoable_and_noop_reverts() {
        let mut l = TextBoxLayer::new();
        l.add_box(0, 0.0, 0.0, "viejo".into(), 0, 16.0, 1, 1);
        let mut next = 10;
        // Editar sin cambios no deja rastros
        assert!(l.begin_edit(1, 2, &mut next, None));
        assert_eq!(l.finish_editing(), FinishOutcome::Unchanged);
        assert_eq!(l.boxes.len(), 1);
        assert!(l.boxes[0].is_visible(2));
        // Editar con cambios crea una copia; la revisión anterior conserva el original
        assert!(l.begin_edit(1, 2, &mut next, None));
        l.insert_str(" nuevo");
        assert_eq!(l.finish_editing(), FinishOutcome::Changed);
        let at1: Vec<_> = l.boxes.iter().filter(|b| b.is_visible(1)).collect();
        let at2: Vec<_> = l.boxes.iter().filter(|b| b.is_visible(2)).collect();
        assert_eq!(at1[0].text, "viejo");
        assert_eq!(at2[0].text, "viejo nuevo");
    }

    #[test]
    fn new_empty_box_disappears() {
        let mut l = TextBoxLayer::new();
        l.new_box(0, 0.0, 0.0, 0, 16.0, false, false, false, 1, 1);
        assert_eq!(l.finish_editing(), FinishOutcome::Unchanged);
        assert!(l.boxes.is_empty());
    }
}
