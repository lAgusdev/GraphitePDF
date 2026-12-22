use pdf::PdfSource;
use platform::Rect;

const PAGE_GAP: f32 = 18.0;
const TOP_MARGIN: f32 = 124.0;
const BOTTOM_MARGIN: f32 = 84.0;

#[derive(Debug, Clone, Copy)]
pub struct VisiblePage {
    pub index: u32,
    pub rect: Rect,
}

/// Diseño vertical continuo de un documento de N páginas (100% Rust seguro, sin `unsafe`).
pub struct ContinuousLayout {
    /// Tamaño original `(ancho, alto)` en DIPs de cada página, leído una sola vez al abrir.
    page_sizes: Vec<(f32, f32)>,
}

impl ContinuousLayout {
    pub fn from_source(source: &impl PdfSource) -> Self {
        let count = source.page_count();
        let mut page_sizes = Vec::with_capacity(count as usize);
        for i in 0..count {
            let size = source.page_size(i).unwrap_or((595.0, 842.0));
            page_sizes.push(size);
        }
        Self { page_sizes }
    }

    /// Diseño a partir de los tamaños de cada página (en el orden en que se muestran).
    pub fn from_sizes(page_sizes: Vec<(f32, f32)>) -> Self {
        let page_sizes = if page_sizes.is_empty() { vec![(595.0, 842.0)] } else { page_sizes };
        Self { page_sizes }
    }

    /// Crea un cuaderno en blanco con páginas A4 (`595 × 842` DIPs).
    pub fn blank_notebook(pages: u32) -> Self {
        Self {
            page_sizes: vec![(595.0, 842.0); pages.max(1) as usize],
        }
    }

    /// Agrega una nueva hoja A4 al final del cuaderno en blanco y devuelve su índice.
    pub fn add_blank_page(&mut self) -> u32 {
        self.page_sizes.push((595.0, 842.0));
        (self.page_sizes.len() - 1) as u32
    }

    pub fn page_count(&self) -> u32 {
        self.page_sizes.len() as u32
    }

    pub fn page_size(&self, index: u32) -> (f32, f32) {
        self.page_sizes
            .get(index as usize)
            .copied()
            .unwrap_or((595.0, 842.0))
    }

    /// Píxeles de pantalla por unidad de página con el zoom dado.
    pub fn scale(&self, viewport_w: f32, viewport_h: f32, zoom: f32) -> f32 {
        self.base_scale(viewport_w, viewport_h) * zoom
    }

    /// Rectángulo en pantalla de una página (aunque no esté visible).
    pub fn page_rect(
        &self,
        page_index: u32,
        viewport_w: f32,
        viewport_h: f32,
        zoom: f32,
        scroll_x: f32,
        scroll_y: f32,
    ) -> Option<Rect> {
        let scale = self.scale(viewport_w, viewport_h, zoom);
        let mut y = TOP_MARGIN;
        for (i, &(w, h)) in self.page_sizes.iter().enumerate() {
            let (pw, ph) = (w * scale, h * scale);
            if i as u32 == page_index {
                return Some(Rect {
                    x: (viewport_w - pw) / 2.0 - scroll_x,
                    y: y - scroll_y,
                    w: pw,
                    h: ph,
                });
            }
            y += ph + PAGE_GAP;
        }
        None
    }

    fn base_scale(&self, viewport_w: f32, viewport_h: f32) -> f32 {
        let (ref_w, ref_h) = self.page_sizes.first().copied().unwrap_or((595.0, 842.0));
        let avail_w = (viewport_w - 80.0).max(200.0);
        let avail_h = (viewport_h - 196.0).max(200.0);
        (avail_w / ref_w).min(avail_h / ref_h)
    }

    /// Calcula el factor `zoom` necesario para ajustar la página actual al ancho de pantalla.
    pub fn fit_width_zoom(&self, page_index: u32, viewport_w: f32, viewport_h: f32) -> f32 {
        self.fit_width_zoom_with_margin(page_index, viewport_w, viewport_h, 80.0)
    }

    /// Igual que [`fit_width_zoom`](Self::fit_width_zoom), descontando un margen horizontal total
    /// (por ejemplo para no quedar debajo de los paneles laterales flotantes).
    pub fn fit_width_zoom_with_margin(
        &self,
        page_index: u32,
        viewport_w: f32,
        viewport_h: f32,
        horizontal_margin: f32,
    ) -> f32 {
        let (src_w, _) = self
            .page_sizes
            .get(page_index as usize)
            .copied()
            .unwrap_or((595.0, 842.0));
        let avail_w = (viewport_w - horizontal_margin).max(200.0);
        let base = self.base_scale(viewport_w, viewport_h);
        ((avail_w / src_w) / base).clamp(0.5, 3.0)
    }

    /// Devuelve `(max_scroll_x, max_scroll_y)` para limitar el desplazamiento del documento.
    pub fn max_scroll(&self, viewport_w: f32, viewport_h: f32, zoom: f32) -> (f32, f32) {
        let scale = self.base_scale(viewport_w, viewport_h) * zoom;
        let avail_w = (viewport_w - 80.0).max(200.0);

        let mut max_page_w = 0.0_f32;
        let mut y = TOP_MARGIN;
        for &(w, h) in &self.page_sizes {
            let pw = w * scale;
            let ph = h * scale;
            max_page_w = max_page_w.max(pw);
            y += ph + PAGE_GAP;
        }
        let total_h = (y - PAGE_GAP + BOTTOM_MARGIN).max(viewport_h);
        let max_scroll_x = ((max_page_w - avail_w) / 2.0).max(0.0);
        let max_scroll_y = (total_h - viewport_h).max(0.0);
        (max_scroll_x, max_scroll_y)
    }

    /// Devuelve el `scroll_y` exacto para ubicar `page_index` al inicio del área de lectura.
    pub fn scroll_y_for_page(
        &self,
        page_index: u32,
        viewport_w: f32,
        viewport_h: f32,
        zoom: f32,
    ) -> f32 {
        let scale = self.base_scale(viewport_w, viewport_h) * zoom;
        let mut y = 0.0_f32;
        let target = (page_index as usize).min(self.page_sizes.len().saturating_sub(1));
        for &(_, h) in &self.page_sizes[..target] {
            y += h * scale + PAGE_GAP;
        }
        let (_, max_y) = self.max_scroll(viewport_w, viewport_h, zoom);
        y.clamp(0.0, max_y)
    }

    /// Determina qué página está en el centro vertical de la pantalla.
    pub fn current_page(&self, viewport_w: f32, viewport_h: f32, zoom: f32, scroll_y: f32) -> u32 {
        let scale = self.base_scale(viewport_w, viewport_h) * zoom;
        let center_doc_y = scroll_y + viewport_h * 0.45;
        let mut y = TOP_MARGIN;
        for (i, &(_, h)) in self.page_sizes.iter().enumerate() {
            let ph = h * scale;
            if center_doc_y <= y + ph + PAGE_GAP * 0.5 {
                return i as u32;
            }
            y += ph + PAGE_GAP;
        }
        self.page_count().saturating_sub(1)
    }

    /// Devuelve únicamente las páginas que intersectan la ventana visible (culling).
    pub fn visible_pages(
        &self,
        viewport_w: f32,
        viewport_h: f32,
        zoom: f32,
        scroll_x: f32,
        scroll_y: f32,
    ) -> Vec<VisiblePage> {
        let scale = self.base_scale(viewport_w, viewport_h) * zoom;
        let mut result = Vec::with_capacity(4);
        let mut y = TOP_MARGIN;

        for (i, &(w, h)) in self.page_sizes.iter().enumerate() {
            let pw = w * scale;
            let ph = h * scale;
            let screen_y = y - scroll_y;

            if screen_y + ph >= 0.0 && screen_y <= viewport_h {
                result.push(VisiblePage {
                    index: i as u32,
                    rect: Rect {
                        x: (viewport_w - pw) / 2.0 - scroll_x,
                        y: screen_y,
                        w: pw,
                        h: ph,
                    },
                });
            } else if screen_y > viewport_h {
                // Como las páginas están ordenadas verticalmente, ya no hay más visibles
                break;
            }

            y += ph + PAGE_GAP;
        }

        result
    }
}
