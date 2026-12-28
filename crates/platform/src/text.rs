use std::{cell::RefCell, collections::HashMap, hash::Hash};

use windows::{
    Win32::{
        Graphics::DirectWrite::{
            DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
            DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
            DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
        },
    },
    core::w,
};

/// Alineación horizontal del texto (tipo seguro para el front).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Left,
    Center,
}

/// Métricas de un bloque de texto medido con DirectWrite.
#[derive(Debug, Clone, Copy, Default)]
pub struct TextMetrics {
    pub width: f32,
    pub height: f32,
    pub line_count: u32,
}

/// Rectángulo de una porción de texto (para dibujar la selección).
#[derive(Debug, Clone, Copy, Default)]
pub struct TextRangeRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Clave de caché de formatos: tamaño (en centésimas), negrita, alineación, multilínea.
type FormatKey = (u32, bool, TextAlign, bool);
/// Clave de caché de layouts: texto, tamaño, flags (negrita/subrayado/tachado), ancho máximo.
type LayoutKey = (String, u32, u8, u32);
/// Clave de caché de etiquetas de una línea: texto, tamaño, negrita, alineación, ancho y alto.
type LabelKey = (String, u32, bool, TextAlign, u32, u32);

const MAX_CACHED_FORMATS: usize = 48;
const MAX_CACHED_LAYOUTS: usize = 192;
const MAX_CACHED_LABELS: usize = 256;

/// Caché de dos generaciones: al llenarse, lo que no se volvió a usar desde la vez anterior se
/// descarta. Vaciarla entera haría que una página con muchos textos los rehaga todos en cada cuadro.
struct GenCache<K, V> {
    recent: HashMap<K, V>,
    old: HashMap<K, V>,
    cap: usize,
}

impl<K: Hash + Eq, V: Clone> GenCache<K, V> {
    fn new(cap: usize) -> Self {
        Self { recent: HashMap::new(), old: HashMap::new(), cap }
    }

    fn get(&mut self, key: &K) -> Option<V> {
        if let Some(v) = self.recent.get(key) {
            return Some(v.clone());
        }
        let (k, v) = self.old.remove_entry(key)?;
        self.insert(k, v.clone());
        Some(v)
    }

    fn insert(&mut self, key: K, value: V) {
        if self.recent.len() >= self.cap {
            self.old = std::mem::take(&mut self.recent);
        }
        self.recent.insert(key, value);
    }

    fn clear(&mut self) {
        self.recent = HashMap::new();
        self.old = HashMap::new();
    }
}

/// Motor DirectWrite encapsulado en `platform`, con cachés de formatos y layouts.
pub(crate) struct TextEngine {
    factory: IDWriteFactory,
    formats: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
    layouts: RefCell<GenCache<LayoutKey, IDWriteTextLayout>>,
    labels: RefCell<GenCache<LabelKey, IDWriteTextLayout>>,
}

thread_local! {
    static ENGINE: Option<TextEngine> = TextEngine::new().ok();
}

/// Ejecuta `f` con el motor de texto del hilo actual (hilo de UI).
pub(crate) fn with_engine<R>(f: impl FnOnce(&TextEngine) -> R) -> Option<R> {
    ENGINE.with(|e| e.as_ref().map(f))
}

/// Libera las cachés de formatos y layouts de DirectWrite (al minimizar o limpiar memoria).
pub(crate) fn clear_caches() {
    let _ = with_engine(|e| {
        e.formats.borrow_mut().clear();
        e.layouts.borrow_mut().clear();
        e.labels.borrow_mut().clear();
    });
}

impl TextEngine {
    pub fn new() -> Result<Self, String> {
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
            .map_err(|e| format!("DWriteCreateFactory falló: {e}"))?;
        Ok(Self {
            factory,
            formats: RefCell::new(HashMap::new()),
            layouts: RefCell::new(GenCache::new(MAX_CACHED_LAYOUTS)),
            labels: RefCell::new(GenCache::new(MAX_CACHED_LABELS)),
        })
    }

    /// Devuelve un `IDWriteTextFormat` cacheado (crear uno por cada llamada es costoso).
    pub fn format(
        &self,
        size: f32,
        bold: bool,
        align: TextAlign,
        multiline: bool,
    ) -> Option<IDWriteTextFormat> {
        let key = ((size * 100.0).round() as u32, bold, align, multiline);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Some(f.clone());
        }
        let weight = if bold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_REGULAR
        };
        let format = unsafe {
            self.factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size.max(1.0),
                w!(""),
            )
        }
        .ok()?;
        let text_align = match align {
            TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
        };
        unsafe {
            let _ = format.SetTextAlignment(text_align);
            if multiline {
                let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            } else {
                let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            }
        }
        let mut cache = self.formats.borrow_mut();
        if cache.len() >= MAX_CACHED_FORMATS {
            cache.clear();
        }
        cache.insert(key, format.clone());
        Some(format)
    }

    /// Etiqueta de una línea ya maquetada dentro de una caja `w` × `h` (evita maquetar en cada cuadro).
    pub fn label_layout(
        &self,
        text: &str,
        size: f32,
        bold: bool,
        align: TextAlign,
        w: f32,
        h: f32,
    ) -> Option<IDWriteTextLayout> {
        let key: LabelKey = (
            text.to_string(),
            (size * 100.0).round() as u32,
            bold,
            align,
            w.to_bits(),
            h.to_bits(),
        );
        if let Some(l) = self.labels.borrow_mut().get(&key) {
            return Some(l);
        }
        let format = self.format(size, bold, align, false)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe { self.factory.CreateTextLayout(&utf16, &format, w, h) }.ok()?;
        self.labels.borrow_mut().insert(key, layout.clone());
        Some(layout)
    }

    /// Devuelve un layout multilínea cacheado (salto de línea automático si `max_width > 0`).
    pub fn layout(&self, text: &str, size: f32, bold: bool, max_width: f32) -> Option<IDWriteTextLayout> {
        self.layout_styled(text, size, bold, false, false, max_width)
    }

    /// Devuelve un layout multilínea cacheado con estilos tipográficos (negrita, subrayado, tachado).
    pub fn layout_styled(
        &self,
        text: &str,
        size: f32,
        bold: bool,
        underline: bool,
        strikethrough: bool,
        max_width: f32,
    ) -> Option<IDWriteTextLayout> {
        let flags = (bold as u8) | ((underline as u8) << 1) | ((strikethrough as u8) << 2);
        let key: LayoutKey = (
            text.to_string(),
            (size * 100.0).round() as u32,
            flags,
            (max_width.max(0.0) * 100.0).round() as u32,
        );
        if let Some(l) = self.layouts.borrow_mut().get(&key) {
            return Some(l);
        }
        let format = self.format(size, bold, TextAlign::Left, max_width > 0.0)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let width = if max_width > 0.0 { max_width } else { 100_000.0 };
        let layout = unsafe { self.factory.CreateTextLayout(&utf16, &format, width, 100_000.0) }.ok()?;
        unsafe {
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            if !utf16.is_empty() {
                let range = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: utf16.len() as u32,
                };
                if underline {
                    let _ = layout.SetUnderline(true, range);
                }
                if strikethrough {
                    let _ = layout.SetStrikethrough(true, range);
                }
            }
        }
        self.layouts.borrow_mut().insert(key, layout.clone());
        Some(layout)
    }
}

fn layout_metrics(layout: &IDWriteTextLayout) -> TextMetrics {
    let mut m = DWRITE_TEXT_METRICS::default();
    if unsafe { layout.GetMetrics(&mut m) }.is_ok() {
        TextMetrics {
            width: m.widthIncludingTrailingWhitespace,
            height: m.height,
            line_count: m.lineCount,
        }
    } else {
        TextMetrics::default()
    }
}

/// Mide un texto (multilínea si `max_width > 0`). Las posiciones están en DIPs.
pub fn measure_text(text: &str, size: f32, bold: bool, max_width: f32) -> TextMetrics {
    with_engine(|e| {
        e.layout(text, size, bold, max_width)
            .map(|l| layout_metrics(&l))
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

/// Devuelve la posición (en unidades UTF-16) más cercana al punto `(x, y)` relativo al origen del texto.
pub fn text_hit_test(text: &str, size: f32, bold: bool, max_width: f32, x: f32, y: f32) -> usize {
    with_engine(|e| {
        let Some(layout) = e.layout(text, size, bold, max_width) else {
            return 0;
        };
        let mut trailing = windows::core::BOOL::default();
        let mut inside = windows::core::BOOL::default();
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        if unsafe { layout.HitTestPoint(x, y, &mut trailing, &mut inside, &mut m) }.is_ok() {
            let pos = m.textPosition as usize + if trailing.as_bool() { m.length as usize } else { 0 };
            pos.min(text.encode_utf16().count())
        } else {
            0
        }
    })
    .unwrap_or(0)
}

/// Devuelve `(x, y, alto)` del cursor ubicado en la posición UTF-16 `pos`.
pub fn text_caret_position(text: &str, size: f32, bold: bool, max_width: f32, pos: usize) -> (f32, f32, f32) {
    with_engine(|e| {
        let Some(layout) = e.layout(text, size, bold, max_width) else {
            return (0.0, 0.0, size * 1.3);
        };
        let mut px = 0.0;
        let mut py = 0.0;
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        if unsafe { layout.HitTestTextPosition(pos as u32, false, &mut px, &mut py, &mut m) }.is_ok() {
            (px, py, m.height.max(size))
        } else {
            (0.0, 0.0, size * 1.3)
        }
    })
    .unwrap_or((0.0, 0.0, size * 1.3))
}

/// Rectángulos que cubren el rango UTF-16 `[start, end)` (uno por línea).
pub fn text_range_rects(
    text: &str,
    size: f32,
    bold: bool,
    max_width: f32,
    start: usize,
    end: usize,
) -> Vec<TextRangeRect> {
    if end <= start {
        return Vec::new();
    }
    with_engine(|e| {
        let Some(layout) = e.layout(text, size, bold, max_width) else {
            return Vec::new();
        };
        let mut count = 0u32;
        let _ = unsafe {
            layout.HitTestTextRange(start as u32, (end - start) as u32, 0.0, 0.0, None, &mut count)
        };
        if count == 0 {
            return Vec::new();
        }
        let mut buf = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
        if unsafe {
            layout.HitTestTextRange(
                start as u32,
                (end - start) as u32,
                0.0,
                0.0,
                Some(&mut buf),
                &mut count,
            )
        }
        .is_err()
        {
            return Vec::new();
        }
        buf.iter()
            .take(count as usize)
            .map(|m| TextRangeRect {
                x: m.left,
                y: m.top,
                w: m.width.max(2.0),
                h: m.height,
            })
            .collect()
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_keeps_what_is_still_in_use() {
        let mut c = GenCache::new(4);
        for k in 0..100 {
            if c.get(&k).is_none() {
                c.insert(k, k);
            }
            // La clave 0 se usa siempre: nunca se pierde aunque pasen muchas otras
            assert_eq!(c.get(&0), Some(0));
        }
        assert!(c.recent.len() + c.old.len() <= 8);
        // Un conjunto que entra en la caché no se rehace en cada vuelta
        let mut c = GenCache::new(4);
        let mut misses = 0;
        for _ in 0..10 {
            for k in 0..4 {
                if c.get(&k).is_none() {
                    misses += 1;
                    c.insert(k, k);
                }
            }
        }
        assert_eq!(misses, 4);
    }
}

/// Una línea de un texto ajustado por DirectWrite.
#[derive(Debug, Clone, Copy, Default)]
pub struct TextLine {
    /// Inicio de la línea en unidades UTF-16.
    pub start: usize,
    /// Largo en unidades UTF-16 (incluye espacios y salto de línea finales).
    pub len: usize,
    /// Distancia desde el borde superior del bloque hasta la línea base.
    pub baseline_y: f32,
    pub height: f32,
}

/// Cortes de línea exactamente iguales a los que se ven en pantalla (para exportar a PDF).
pub fn text_lines(text: &str, size: f32, bold: bool, max_width: f32) -> Vec<TextLine> {
    use windows::Win32::Graphics::DirectWrite::DWRITE_LINE_METRICS;
    with_engine(|e| {
        let Some(layout) = e.layout(text, size, bold, max_width) else {
            return Vec::new();
        };
        let mut count = 0u32;
        let _ = unsafe { layout.GetLineMetrics(None, &mut count) };
        if count == 0 {
            return Vec::new();
        }
        let mut buf = vec![DWRITE_LINE_METRICS::default(); count as usize];
        if unsafe { layout.GetLineMetrics(Some(&mut buf), &mut count) }.is_err() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(count as usize);
        let mut start = 0usize;
        let mut top = 0.0f32;
        for m in buf.iter().take(count as usize) {
            out.push(TextLine {
                start,
                len: m.length as usize,
                baseline_y: top + m.baseline,
                height: m.height,
            });
            start += m.length as usize;
            top += m.height;
        }
        out
    })
    .unwrap_or_default()
}
