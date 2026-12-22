//! Documento abierto en una pestaña: capas de anotaciones, lista de páginas versionada,
//! historial (deshacer/rehacer), selección y portapapeles interno.

use std::{path::PathBuf, sync::Arc, time::Instant};

use canvas::{
    CanvasImage, ContinuousLayout, ImageLayer, InkLayer, Shape, ShapeLayer, Stroke, TextBox,
    TextBoxLayer, Xform,
};
use graphite_core::{
    BLANK_PAGE_SIZE, NotebookSnapshot, PageInfo, PagePaper, PageTemplate, PageVersion, pages_at,
};
use pdf::{Document as PdfDocument, PdfInfo, PdfSource};
use platform::Rect;

/// Cantidad de revisiones a partir de la cual se compacta el historial más viejo.
const HISTORY_LIMIT: u64 = 600;
const HISTORY_KEEP: u64 = 400;

static NEXT_TAB_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Elementos seleccionados con el lazo (todos en la misma página).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Selection {
    pub page_id: u32,
    pub strokes: Vec<u64>,
    pub shapes: Vec<u64>,
    pub texts: Vec<u64>,
    pub images: Vec<u64>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
            && self.shapes.is_empty()
            && self.texts.is_empty()
            && self.images.is_empty()
    }

    pub fn len(&self) -> usize {
        self.strokes.len() + self.shapes.len() + self.texts.len() + self.images.len()
    }
}

/// Copia de elementos para pegar (`Ctrl+C` / `Ctrl+V`), también entre pestañas.
#[derive(Clone, Default)]
pub struct ClipboardContent {
    pub strokes: Vec<Stroke>,
    pub shapes: Vec<Shape>,
    pub texts: Vec<TextBox>,
    pub images: Vec<CanvasImage>,
    pub bounds: Option<Rect>,
}

impl ClipboardContent {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
            && self.shapes.is_empty()
            && self.texts.is_empty()
            && self.images.is_empty()
    }
}

pub struct NotebookTab {
    /// Identificador único de la pestaña (para resultados de tareas en segundo plano).
    pub key: u64,
    pub title: String,
    pub file_path: Option<PathBuf>,
    pub folder_id: Option<i64>,
    /// Diseño por defecto para hojas nuevas.
    pub page_template: PageTemplate,
    pub page_paper: PagePaper,
    pub pdf: Option<PdfDocument>,
    /// Hash blake3 del PDF (se calcula una sola vez, en segundo plano).
    pub pdf_hash: Option<String>,
    /// Índice y texto del PDF (se carga bajo demanda al abrir Índice o Buscar para ahorrar RAM).
    pub pdf_info: Option<Arc<PdfInfo>>,
    /// `true` mientras un hilo de fondo está leyendo el índice y texto del PDF.
    pub pdf_info_loading: bool,
    pub layout: ContinuousLayout,
    layout_pages: Vec<PageInfo>,
    pub ink: InkLayer,
    pub shapes: ShapeLayer,
    pub text_boxes: TextBoxLayer,
    pub images: ImageLayer,
    pub page_versions: Vec<PageVersion>,
    pub current_rev: u64,
    pub max_rev: u64,
    pub min_rev: u64,
    pub next_uid: u64,
    pub dirty: bool,
    /// Contador de cambios: el guardado en segundo plano solo limpia `dirty` si no hubo cambios nuevos.
    pub edit_gen: u64,
    /// `(dirty, edit_gen)` antes de la última revisión, para poder descartarla sin dejar rastro.
    before_revision: Option<(bool, u64)>,
    /// Momento en que corresponde guardar automáticamente (con demora para agrupar cambios).
    pub autosave_due: Option<Instant>,
    /// El último guardado falló: se avisa en el botón hasta que uno salga bien.
    pub save_failed: bool,
    /// Revisión del gesto en curso (borrador o arrastre), creada recién con el primer cambio real.
    pub gesture_rev: Option<u64>,
    pub needs_fit_width: bool,
    pub current_page: u32,
    pub zoom: f32,
    pub scroll_x: f32,
    pub scroll_y: f32,
}

impl NotebookTab {
    fn empty(title: String, template: PageTemplate, paper: PagePaper) -> Self {
        Self {
            key: NEXT_TAB_KEY.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            title,
            file_path: None,
            folder_id: None,
            page_template: template,
            page_paper: paper,
            pdf: None,
            pdf_hash: None,
            pdf_info: None,
            pdf_info_loading: false,
            layout: ContinuousLayout::blank_notebook(1),
            layout_pages: Vec::new(),
            ink: InkLayer::new(),
            shapes: ShapeLayer::new(),
            text_boxes: TextBoxLayer::new(),
            images: ImageLayer::new(),
            page_versions: Vec::new(),
            current_rev: 0,
            max_rev: 0,
            min_rev: 0,
            next_uid: 1,
            dirty: false,
            edit_gen: 0,
            before_revision: None,
            autosave_due: None,
            save_failed: false,
            gesture_rev: None,
            needs_fit_width: true,
            current_page: 0,
            zoom: 1.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
        }
    }

    /// Cuaderno nuevo en blanco con una hoja.
    pub fn blank(title: String, template: PageTemplate, paper: PagePaper) -> Self {
        let mut tab = Self::empty(title, template, paper);
        tab.page_versions = vec![PageVersion {
            rev: 0,
            pages: vec![PageInfo::blank(0, template)],
        }];
        tab.sync_layout();
        tab
    }

    /// PDF recién abierto (sin anotaciones todavía).
    pub fn from_pdf(title: String, doc: PdfDocument) -> Self {
        let mut tab = Self::empty(title, PageTemplate::Blank, PagePaper::Light);
        let pages = (0..doc.page_count())
            .map(|i| {
                let (w, h) = doc.page_size(i).unwrap_or(BLANK_PAGE_SIZE);
                PageInfo {
                    id: i,
                    source: Some(i),
                    template: PageTemplate::Blank,
                    width: w,
                    height: h,
                }
            })
            .collect();
        tab.page_versions = vec![PageVersion { rev: 0, pages }];
        tab.pdf = Some(doc);
        tab.sync_layout();
        tab
    }

    /// Cuaderno cargado desde disco (con o sin PDF vinculado ya abierto).
    pub fn from_snapshot(snap: NotebookSnapshot, path: PathBuf, pdf: Option<PdfDocument>) -> Self {
        let mut tab = Self::empty(snap.title.clone(), snap.page_template, snap.page_paper);
        tab.file_path = Some(path);
        tab.current_rev = snap.current_rev;
        tab.max_rev = snap.max_rev.max(snap.current_rev);
        tab.min_rev = snap.min_rev.min(tab.current_rev);
        tab.next_uid = snap.next_uid.max(snap.compute_next_uid());
        tab.pdf_hash = snap.pdf_blake3.clone();
        tab.page_versions = snap.page_versions;
        if tab.page_versions.is_empty() {
            tab.page_versions = vec![PageVersion {
                rev: 0,
                pages: (0..snap.page_count.max(1))
                    .map(|i| PageInfo::blank(i, snap.page_template))
                    .collect(),
            }];
        }
        // Tamaños reales de las páginas del PDF (los v1 no los guardaban)
        if let Some(doc) = &pdf {
            let count = doc.page_count();
            for v in &mut tab.page_versions {
                for p in &mut v.pages {
                    match p.source {
                        Some(s) if s < count => {
                            let (w, h) = doc.page_size(s).unwrap_or(BLANK_PAGE_SIZE);
                            p.width = w;
                            p.height = h;
                        }
                        // La página ya no existe en el PDF: queda como hoja en blanco
                        Some(_) => p.source = None,
                        None => {}
                    }
                }
            }
        }
        tab.pdf = pdf;
        tab.ink = InkLayer::from_data(snap.strokes);
        tab.shapes = ShapeLayer::from_data(snap.shapes);
        tab.text_boxes = TextBoxLayer::from_data(snap.text_boxes);
        tab.images = ImageLayer::from_data(snap.images);
        tab.sync_layout();
        tab
    }

    // ───────────── páginas ─────────────

    /// Lista de páginas vigente en la revisión actual.
    pub fn pages(&self) -> &[PageInfo] {
        pages_at(&self.page_versions, self.current_rev)
            .map(|v| v.pages.as_slice())
            .unwrap_or(&[])
    }

    pub fn page_count(&self) -> u32 {
        self.pages().len() as u32
    }

    pub fn page_info(&self, index: u32) -> Option<PageInfo> {
        self.pages().get(index as usize).copied()
    }

    /// Id estable de la página que se muestra en la posición `index`.
    pub fn page_id(&self, index: u32) -> Option<u32> {
        self.page_info(index).map(|p| p.id)
    }

    pub fn index_of_page_id(&self, id: u32) -> Option<u32> {
        self.pages().iter().position(|p| p.id == id).map(|i| i as u32)
    }

    /// Reconstruye el diseño continuo si cambió la lista de páginas (insertar, borrar, deshacer...).
    pub fn sync_layout(&mut self) {
        let pages = self.pages().to_vec();
        if pages == self.layout_pages {
            return;
        }
        self.layout = ContinuousLayout::from_sizes(pages.iter().map(|p| (p.width, p.height)).collect());
        self.layout_pages = pages;
        let last = self.layout.page_count().saturating_sub(1);
        self.current_page = self.current_page.min(last);
    }

    fn next_page_id(&self) -> u32 {
        self.page_versions
            .iter()
            .flat_map(|v| v.pages.iter().map(|p| p.id))
            .max()
            .map(|m| m + 1)
            .unwrap_or(0)
    }

    /// Guarda una nueva lista de páginas en la revisión `rev`.
    fn set_pages(&mut self, rev: u64, pages: Vec<PageInfo>) {
        self.page_versions.retain(|v| v.rev != rev);
        self.page_versions.push(PageVersion { rev, pages });
        self.page_versions.sort_by_key(|v| v.rev);
        self.sync_layout();
    }

    /// Tamaño de una hoja en blanco nueva: A4, o el de su vecina en un PDF.
    fn blank_size_near(&self, index: usize) -> (f32, f32) {
        let pages = self.pages();
        if self.pdf.is_some()
            && let Some(p) = pages.get(index).or_else(|| pages.last())
        {
            return (p.width, p.height);
        }
        BLANK_PAGE_SIZE
    }

    /// Inserta una hoja en blanco después de `index` y devuelve su posición.
    pub fn insert_page_after(&mut self, index: u32, template: PageTemplate) -> u32 {
        let rev = self.begin_new_revision();
        let mut pages = self.pages().to_vec();
        let (w, h) = self.blank_size_near(index as usize);
        let at = (index as usize + 1).min(pages.len());
        pages.insert(
            at,
            PageInfo {
                id: self.next_page_id(),
                source: None,
                template,
                width: w,
                height: h,
            },
        );
        self.set_pages(rev, pages);
        at as u32
    }

    /// Agrega una hoja al final (al avanzar desde la última página).
    pub fn append_page(&mut self) -> u32 {
        let last = self.page_count().saturating_sub(1);
        let tpl = self.page_info(last).map(|p| p.template).unwrap_or(self.page_template);
        let tpl = if self.pdf.is_some() && self.page_info(last).is_some_and(|p| p.source.is_some()) {
            self.page_template
        } else {
            tpl
        };
        self.insert_page_after(last, tpl)
    }

    /// Duplica la página (fondo y anotaciones) y devuelve la posición de la copia.
    pub fn duplicate_page(&mut self, index: u32) -> Option<u32> {
        let info = self.page_info(index)?;
        let rev = self.begin_new_revision();
        let new_id = self.next_page_id();
        let mut pages = self.pages().to_vec();
        pages.insert(index as usize + 1, PageInfo { id: new_id, ..info });
        self.set_pages(rev, pages);
        self.ink.duplicate_page(info.id, new_id, rev, &mut self.next_uid);
        self.shapes.duplicate_page(info.id, new_id, rev, &mut self.next_uid);
        self.text_boxes.duplicate_page(info.id, new_id, rev, &mut self.next_uid);
        self.images.duplicate_page(info.id, new_id, rev, &mut self.next_uid);
        Some(index + 1)
    }

    /// Quita la página de la lista (sus anotaciones vuelven con `Ctrl+Z`). Siempre queda al menos una.
    pub fn delete_page(&mut self, index: u32) -> bool {
        if self.page_count() <= 1 || index >= self.page_count() {
            return false;
        }
        let rev = self.begin_new_revision();
        let mut pages = self.pages().to_vec();
        pages.remove(index as usize);
        self.set_pages(rev, pages);
        true
    }

    /// Mueve la página una posición (`delta` = -1 arriba, +1 abajo). Devuelve la nueva posición.
    pub fn move_page(&mut self, index: u32, delta: i32) -> Option<u32> {
        let count = self.page_count() as i32;
        let target = index as i32 + delta;
        if target < 0 || target >= count || delta == 0 {
            return None;
        }
        let rev = self.begin_new_revision();
        let mut pages = self.pages().to_vec();
        let p = pages.remove(index as usize);
        pages.insert(target as usize, p);
        self.set_pages(rev, pages);
        Some(target as u32)
    }

    /// Cambia el diseño (rayado, cuadriculado...) de una hoja en blanco.
    pub fn set_page_template(&mut self, index: u32, template: PageTemplate) -> bool {
        let Some(info) = self.page_info(index) else { return false };
        if info.template == template {
            return false;
        }
        let rev = self.begin_new_revision();
        let mut pages = self.pages().to_vec();
        pages[index as usize].template = template;
        self.set_pages(rev, pages);
        true
    }

    // ───────────── historial ─────────────

    /// Empieza una acción nueva: descarta lo que se podía rehacer y devuelve la revisión nueva.
    pub fn begin_new_revision(&mut self) -> u64 {
        let keep = self.current_rev;
        // Si había algo para rehacer, crear la revisión ya lo descarta: eso sí es un cambio
        self.before_revision = (self.max_rev == keep).then_some((self.dirty, self.edit_gen));
        self.ink.truncate_after(keep);
        self.shapes.truncate_after(keep);
        self.text_boxes.truncate_after(keep);
        self.images.truncate_after(keep);
        self.page_versions.retain(|v| v.rev <= keep);
        self.current_rev += 1;
        self.max_rev = self.current_rev;
        self.mark_changed();
        self.maybe_compact();
        self.current_rev
    }

    /// Descarta una revisión recién creada en la que al final no cambió nada.
    pub fn discard_revision(&mut self, rev: u64) {
        if self.current_rev == rev && self.max_rev == rev && rev > self.min_rev {
            self.page_versions.retain(|v| v.rev != rev);
            self.current_rev -= 1;
            self.max_rev = self.current_rev;
            if let Some((dirty, edit_gen)) = self.before_revision.take()
                && self.edit_gen == edit_gen + 1
            {
                self.dirty = dirty;
                self.edit_gen = edit_gen;
            }
        }
    }

    pub fn mark_changed(&mut self) {
        self.dirty = true;
        self.edit_gen += 1;
    }

    pub fn can_undo(&self) -> bool {
        self.current_rev > self.min_rev
    }

    pub fn can_redo(&self) -> bool {
        self.current_rev < self.max_rev
    }

    pub fn undo(&mut self) -> bool {
        self.finish_text_editing();
        if !self.can_undo() {
            return false;
        }
        self.current_rev -= 1;
        self.mark_changed();
        self.sync_layout();
        true
    }

    pub fn redo(&mut self) -> bool {
        self.finish_text_editing();
        if !self.can_redo() {
            return false;
        }
        self.current_rev += 1;
        self.mark_changed();
        self.sync_layout();
        true
    }

    /// Cierra la edición de texto; si no cambió nada, descarta la revisión que se había abierto.
    pub fn finish_text_editing(&mut self) -> bool {
        match self.text_boxes.finish_editing() {
            canvas::FinishOutcome::Changed => {
                self.mark_changed();
                true
            }
            canvas::FinishOutcome::Unchanged => {
                let rev = self.current_rev;
                self.discard_revision(rev);
                false
            }
            canvas::FinishOutcome::None => false,
        }
    }

    /// Compacta el historial muy viejo para que el archivo y la memoria no crezcan sin límite.
    fn maybe_compact(&mut self) {
        if self.current_rev.saturating_sub(self.min_rev) <= HISTORY_LIMIT {
            return;
        }
        let new_min = self.current_rev - HISTORY_KEEP;
        self.ink.compact_before(new_min);
        self.shapes.compact_before(new_min);
        self.text_boxes.compact_before(new_min);
        self.images.compact_before(new_min);
        // De las versiones de páginas anteriores a new_min alcanza con la última
        if let Some(base) = pages_at(&self.page_versions, new_min).cloned() {
            self.page_versions.retain(|v| v.rev > new_min);
            self.page_versions.insert(0, PageVersion { rev: new_min, pages: base.pages });
        }
        self.min_rev = new_min;
    }

    // ───────────── selección y portapapeles ─────────────

    pub fn select_in_polygon(&self, page_id: u32, polygon: &[(f32, f32)]) -> Selection {
        let rev = self.current_rev;
        Selection {
            page_id,
            strokes: self.ink.select_in_polygon(page_id, polygon, rev),
            shapes: self.shapes.select_in_polygon(page_id, polygon, rev),
            texts: self.text_boxes.select_in_polygon(page_id, polygon, rev),
            images: self.images.select_in_polygon(page_id, polygon, rev),
        }
    }

    /// Elemento individual bajo el puntero (texto, figura, trazo o imagen), como selección.
    pub fn select_at(&self, page_id: u32, x: f32, y: f32, tolerance: f32) -> Option<Selection> {
        let rev = self.current_rev;
        let mut sel = Selection { page_id, ..Default::default() };
        if let Some(uid) = self.text_boxes.hit_test(page_id, x, y, rev) {
            sel.texts.push(uid);
        } else if let Some(uid) = self.shapes.hit_test(page_id, x, y, rev, tolerance) {
            sel.shapes.push(uid);
        } else if let Some(s) = self
            .ink
            .strokes
            .iter()
            .rev()
            .find(|s| s.page_index == page_id && s.is_visible(rev) && s.hit(x, y, tolerance))
        {
            sel.strokes.push(s.uid);
        } else if let Some(uid) = self.images.hit_test(page_id, x, y, rev) {
            sel.images.push(uid);
        } else {
            return None;
        }
        Some(sel)
    }

    pub fn selection_bounds(&self, sel: &Selection) -> Option<Rect> {
        [
            self.ink.bounds_of(&sel.strokes),
            self.shapes.bounds_of(&sel.shapes),
            self.text_boxes.bounds_of(&sel.texts),
            self.images.bounds_of(&sel.images),
        ]
        .into_iter()
        .flatten()
        .reduce(|a, b| a.union(&b))
    }

    /// Mueve/escala la selección en la revisión `rev` y devuelve la selección con los uids nuevos.
    pub fn transform_selection(&mut self, sel: &Selection, xf: &Xform, rev: u64) -> Selection {
        Selection {
            page_id: sel.page_id,
            strokes: self.ink.transform(&sel.strokes, xf, rev, &mut self.next_uid),
            shapes: self.shapes.transform(&sel.shapes, xf, rev, &mut self.next_uid),
            texts: self.text_boxes.transform(&sel.texts, xf, rev, &mut self.next_uid),
            images: self.images.transform(&sel.images, xf, rev, &mut self.next_uid),
        }
    }

    /// Rota la selección alrededor de `(cx, cy)` por `angle` radianes en la revisión `rev`.
    pub fn rotate_selection(
        &mut self,
        sel: &Selection,
        cx: f32,
        cy: f32,
        angle: f32,
        rev: u64,
    ) -> Selection {
        Selection {
            page_id: sel.page_id,
            strokes: self.ink.rotate(&sel.strokes, cx, cy, angle, rev, &mut self.next_uid),
            shapes: self.shapes.rotate(&sel.shapes, cx, cy, angle, rev, &mut self.next_uid),
            texts: self.text_boxes.rotate(&sel.texts, cx, cy, angle, rev, &mut self.next_uid),
            images: self.images.rotate(&sel.images, cx, cy, angle, rev, &mut self.next_uid),
        }
    }

    pub fn recolor_selection(&mut self, sel: &Selection, color: u32) -> Option<Selection> {
        if sel.strokes.is_empty() && sel.shapes.is_empty() && sel.texts.is_empty() {
            return None;
        }
        let rev = self.begin_new_revision();
        Some(Selection {
            page_id: sel.page_id,
            strokes: self.ink.recolor(&sel.strokes, color, rev, &mut self.next_uid),
            shapes: self.shapes.restyle(&sel.shapes, Some(color), None, None, rev, &mut self.next_uid),
            texts: self.text_boxes.restyle(&sel.texts, Some(color), None, None, None, None, rev, &mut self.next_uid),
            images: sel.images.clone(),
        })
    }

    pub fn delete_selection(&mut self, sel: &Selection) -> bool {
        if sel.is_empty() {
            return false;
        }
        let rev = self.begin_new_revision();
        let a = self.ink.delete(&sel.strokes, rev);
        let b = self.shapes.delete(&sel.shapes, rev);
        let c = self.text_boxes.delete(&sel.texts, rev);
        let d = self.images.delete(&sel.images, rev);
        if !(a || b || c || d) {
            self.discard_revision(rev);
            return false;
        }
        true
    }

    pub fn copy_selection(&self, sel: &Selection) -> ClipboardContent {
        ClipboardContent {
            strokes: sel.strokes.iter().filter_map(|u| self.ink.get(*u).cloned()).collect(),
            shapes: sel.shapes.iter().filter_map(|u| self.shapes.get(*u).copied()).collect(),
            texts: sel.texts.iter().filter_map(|u| self.text_boxes.get(*u).cloned()).collect(),
            images: sel.images.iter().filter_map(|u| self.images.get(*u).cloned()).collect(),
            bounds: self.selection_bounds(sel),
        }
    }

    /// Pega el contenido en la página `page_id`, con su esquina superior izquierda en `at`
    /// (o desplazado un poco respecto del original si `at` es `None`).
    pub fn paste(&mut self, clip: &ClipboardContent, page_id: u32, at: Option<(f32, f32)>) -> Option<Selection> {
        if clip.is_empty() {
            return None;
        }
        let b = clip.bounds.unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
        let (dx, dy) = match at {
            Some((x, y)) => (x - b.x, y - b.y),
            None => (18.0, 18.0),
        };
        let xf = Xform::translate(dx, dy);
        let rev = self.begin_new_revision();
        Some(Selection {
            page_id,
            strokes: self.ink.insert_copies(&clip.strokes, page_id, &xf, rev, &mut self.next_uid),
            shapes: self.shapes.insert_copies(&clip.shapes, page_id, &xf, rev, &mut self.next_uid),
            texts: self.text_boxes.insert_copies(&clip.texts, page_id, &xf, rev, &mut self.next_uid),
            images: self.images.insert_copies(&clip.images, page_id, &xf, rev, &mut self.next_uid),
        })
    }

    /// `true` si hay algo borrable en ese punto (para no abrir revisiones vacías con el borrador).
    pub fn hits_anything(&self, page_id: u32, x: f32, y: f32, radius: f32) -> bool {
        let rev = self.current_rev;
        self.ink
            .strokes
            .iter()
            .any(|s| s.page_index == page_id && s.is_visible(rev) && s.hit(x, y, radius))
            || self
                .shapes
                .shapes
                .iter()
                .any(|s| s.page_index == page_id && s.is_visible(rev) && s.hit(x, y, radius))
            || self.text_boxes.hit_test(page_id, x, y, rev).is_some()
    }

    /// Borra en `(x, y)`. `partial` corta trazos en vez de borrarlos enteros.
    pub fn erase_at(&mut self, page_id: u32, x: f32, y: f32, radius: f32, partial: bool, rev: u64) -> bool {
        let e1 = if partial {
            self.ink.erase_partial_at(page_id, x, y, radius, rev, &mut self.next_uid)
        } else {
            self.ink.erase_at(page_id, x, y, radius, rev)
        };
        let e2 = self.shapes.erase_at(page_id, x, y, radius, rev);
        let e3 = !partial && self.text_boxes.erase_at(page_id, x, y, radius * 0.7, rev);
        e1 || e2 || e3
    }

    // ───────────── persistencia ─────────────

    pub fn to_snapshot(&self) -> NotebookSnapshot {
        NotebookSnapshot {
            title: self.title.clone(),
            pdf_path: self
                .pdf
                .as_ref()
                .map(|d| d.path().to_string_lossy().to_string()),
            pdf_blake3: self.pdf_hash.clone(),
            page_count: self.page_count(),
            page_template: self.page_template,
            page_paper: self.page_paper,
            current_rev: self.current_rev,
            max_rev: self.max_rev,
            min_rev: self.min_rev,
            next_uid: self.next_uid,
            page_versions: self.page_versions.clone(),
            strokes: self.ink.strokes.iter().map(Stroke::to_data).collect(),
            shapes: self.shapes.shapes.iter().map(Shape::to_data).collect(),
            text_boxes: self.text_boxes.boxes.iter().map(TextBox::to_data).collect(),
            images: self.images.images.iter().map(CanvasImage::to_data).collect(),
            load_warnings: Vec::new(),
        }
    }

    /// `true` si la pestaña es un cuaderno vacío recién creado (se puede reemplazar al abrir otro).
    pub fn is_pristine(&self) -> bool {
        self.file_path.is_none() && self.pdf.is_none() && !self.dirty && self.max_rev == 0
    }

    /// Hay anotaciones visibles (en un PDF esto decide si vale la pena guardarlas).
    pub fn has_annotations(&self) -> bool {
        let rev = self.current_rev;
        self.ink.strokes.iter().any(|s| s.is_visible(rev))
            || self.shapes.shapes.iter().any(|s| s.is_visible(rev))
            || self.text_boxes.boxes.iter().any(|b| b.is_visible(rev))
            || self.images.images.iter().any(|im| im.is_visible(rev))
            || self.max_rev > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discarded_revision_leaves_document_clean() {
        let mut t = NotebookTab::blank("x".into(), PageTemplate::default(), PagePaper::default());
        let rev = t.begin_new_revision();
        assert!(t.dirty);
        t.discard_revision(rev);
        assert!(!t.dirty && t.edit_gen == 0 && t.is_pristine());

        // Con cambios previos sin guardar, sigue pendiente
        t.begin_new_revision();
        let generation = t.edit_gen;
        let rev = t.begin_new_revision();
        t.discard_revision(rev);
        assert!(t.dirty && t.edit_gen == generation);
    }

    #[test]
    fn page_operations_are_undoable() {
        let mut tab = NotebookTab::blank("t".into(), PageTemplate::Ruled, PagePaper::Light);
        assert_eq!(tab.page_count(), 1);
        let i = tab.insert_page_after(0, PageTemplate::Grid);
        assert_eq!(i, 1);
        assert_eq!(tab.page_count(), 2);
        assert_eq!(tab.layout.page_count(), 2);
        tab.duplicate_page(1).unwrap();
        assert_eq!(tab.page_count(), 3);
        assert!(tab.move_page(2, -2).is_some());
        assert!(tab.delete_page(0));
        assert_eq!(tab.page_count(), 2);
        tab.undo();
        assert_eq!(tab.page_count(), 3);
        tab.undo();
        tab.undo();
        tab.undo();
        assert_eq!(tab.page_count(), 1);
        assert_eq!(tab.layout.page_count(), 1);
        tab.redo();
        assert_eq!(tab.page_count(), 2);
        // Una acción nueva descarta las versiones futuras de páginas
        tab.set_page_template(0, PageTemplate::Dotted);
        assert!(!tab.can_redo());
        assert_eq!(tab.page_count(), 2);
    }

    #[test]
    fn erase_after_undo_does_not_resurrect() {
        let mut tab = NotebookTab::blank("t".into(), PageTemplate::Blank, PagePaper::Light);
        // Trazo en rev 1
        tab.ink.begin_stroke(0, 10.0, 10.0, 0.5, 0, 2.0, canvas::PenStyle::Pen, 0, 1.0);
        tab.ink.push_point(0, 50.0, 10.0, 0.5, false, 16);
        let rev = tab.begin_new_revision();
        let uid = tab.next_uid;
        tab.next_uid += 1;
        assert!(tab.ink.end_stroke(rev, uid));
        // Deshacer y borrar en el mismo lugar: no debe aparecer nada
        tab.undo();
        assert!(!tab.hits_anything(0, 30.0, 10.0, 6.0));
        // Rehacer y borrar
        tab.redo();
        assert!(tab.hits_anything(0, 30.0, 10.0, 6.0));
        let rev = tab.begin_new_revision();
        assert!(tab.erase_at(0, 30.0, 10.0, 6.0, false, rev));
        tab.undo();
        assert!(tab.hits_anything(0, 30.0, 10.0, 6.0));
    }

    #[test]
    fn copy_paste_and_delete_selection() {
        let mut tab = NotebookTab::blank("t".into(), PageTemplate::Blank, PagePaper::Light);
        let rev = tab.begin_new_revision();
        let uid = tab.next_uid;
        tab.next_uid += 1;
        tab.text_boxes.add_box(0, 10.0, 10.0, "hola".into(), 0, 16.0, rev, uid);
        let sel = Selection { page_id: 0, texts: vec![uid], ..Default::default() };
        let clip = tab.copy_selection(&sel);
        let pasted = tab.paste(&clip, 0, None).unwrap();
        assert_eq!(pasted.texts.len(), 1);
        assert_ne!(pasted.texts[0], uid);
        assert!(tab.delete_selection(&pasted));
        let visible = tab.text_boxes.boxes.iter().filter(|b| b.is_visible(tab.current_rev)).count();
        assert_eq!(visible, 1);
    }
}
