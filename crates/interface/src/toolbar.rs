use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Instant,
};

use canvas::{
    ContinuousLayout, InkLayer, InkPoint, PenStyle, Shape, ShapeKind, ShapeLayer, Stroke, TextBox,
    TextBoxLayer,
};
use graphite_core::{
    FolderEntry, LibraryStore, NotebookSnapshot, PagePaper, PageTemplate, PointData, RecentEntry,
    ShapeData, StrokeData, TextBoxData,
};
use pdf::Document as PdfDocument;
use platform::{
    Color, Key, Modifiers, MouseEvent, Painter, PointerEvent, PointerKind, PointerPhase,
    PointerResult, Rect, SpellError, TextAlign,
};

use crate::{
    color_picker::{ColorPickerAction, ColorPickerModal},
    export_modal::{ExportModal, ExportModalAction},
    i18n::Lang,
    icons::{
        draw_export_icon, draw_home_icon, draw_import_icon, draw_page_design_icon,
        draw_pen_style_icon, draw_redo_icon, draw_scribble_icon, draw_shape_icon,
        draw_snap_shape_icon, draw_soft_shadow, draw_straighten_icon, draw_theme_icon,
        draw_tool_icon, draw_undo_icon,
    },
    template_modal::{TemplateModal, TemplateModalAction, paper_bg_color, paper_line_color},
    theme::Theme,
};

/// Herramientas principales de la isla flotante estilo Noteastic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Pen,
    Eraser,
    Text,
    Shapes,
}

impl Tool {
    pub const fn label(self) -> &'static str {
        match self {
            Tool::Select => "Selector",
            Tool::Pen => "Lápiz",
            Tool::Eraser => "Borrador",
            Tool::Text => "Texto",
            Tool::Shapes => "Formas",
        }
    }
}

const ALL_TOOLS: [Tool; 5] = [
    Tool::Select,
    Tool::Pen,
    Tool::Shapes,
    Tool::Text,
    Tool::Eraser,
];

/// Vista actual: Menú de Inicio o un cuaderno abierto por índice de pestaña.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Notebook(usize),
}

pub struct NotebookTab {
    pub title: String,
    pub file_path: Option<PathBuf>,
    pub folder_id: Option<i64>,
    pub page_template: PageTemplate,
    pub page_paper: PagePaper,
    pub pdf: Option<PdfDocument>,
    pub layout: ContinuousLayout,
    pub ink: InkLayer,
    pub shapes: ShapeLayer,
    pub text_boxes: TextBoxLayer,
    pub current_rev: u64,
    pub max_rev: u64,
    pub dirty: bool,
    eraser_rev: Option<u64>,
    needs_fit_width: bool,
    pub current_page: u32,
    pub zoom: f32,
    pub scroll_x: f32,
    pub scroll_y: f32,
}

impl NotebookTab {
    fn blank(title: String, pages: u32, template: PageTemplate, paper: PagePaper) -> Self {
        Self {
            title,
            file_path: None,
            folder_id: None,
            page_template: template,
            page_paper: paper,
            pdf: None,
            layout: ContinuousLayout::blank_notebook(pages),
            ink: InkLayer::new(),
            shapes: ShapeLayer::new(),
            text_boxes: TextBoxLayer::new(),
            current_rev: 0,
            max_rev: 0,
            dirty: false,
            eraser_rev: None,
            needs_fit_width: true,
            current_page: 0,
            zoom: 1.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
        }
    }

    fn begin_new_revision(&mut self) -> u64 {
        self.ink.truncate_after(self.current_rev);
        self.shapes.truncate_after(self.current_rev);
        self.text_boxes.truncate_after(self.current_rev);
        self.current_rev += 1;
        self.max_rev = self.current_rev;
        self.dirty = true;
        self.current_rev
    }

    fn undo(&mut self) -> bool {
        self.text_boxes.finish_editing();
        if self.current_rev > 0 {
            self.current_rev -= 1;
            self.dirty = true;
            return true;
        }
        false
    }

    fn redo(&mut self) -> bool {
        self.text_boxes.finish_editing();
        if self.current_rev < self.max_rev {
            self.current_rev += 1;
            self.dirty = true;
            return true;
        }
        false
    }

    /// Si el cuaderno ya está guardado en un archivo `.cuaderno`, guarda automáticamente en disco.
    fn autosave_if_linked(&mut self) {
        if !self.dirty {
            return;
        }
        let Some(path) = self.file_path.clone() else {
            return;
        };
        let snap = self.to_snapshot();
        if graphite_core::save_notebook(&path, &snap).is_ok() {
            self.dirty = false;
        }
    }

    fn to_snapshot(&self) -> NotebookSnapshot {
        let pdf_path = self
            .pdf
            .as_ref()
            .map(|d| d.path().to_string_lossy().to_string());
        let pdf_blake3 = self
            .pdf
            .as_ref()
            .and_then(|d| graphite_core::hash_file_blake3(d.path()).ok());

        let strokes = self
            .ink
            .strokes
            .iter()
            .map(|s| StrokeData {
                page_index: s.page_index,
                color_hex: s.color_hex,
                base_width: s.base_width,
                style: s.style.to_u8(),
                points: s
                    .points
                    .iter()
                    .map(|p| PointData {
                        x: p.x,
                        y: p.y,
                        pressure: p.pressure,
                    })
                    .collect(),
                created_rev: s.created_rev,
                deleted_rev: s.deleted_rev,
            })
            .collect();

        let shapes = self
            .shapes
            .shapes
            .iter()
            .map(|sh| ShapeData {
                page_index: sh.page_index,
                kind: sh.kind.to_u8(),
                x1: sh.x1,
                y1: sh.y1,
                x2: sh.x2,
                y2: sh.y2,
                color_hex: sh.color_hex,
                stroke_width: sh.stroke_width,
                created_rev: sh.created_rev,
                deleted_rev: sh.deleted_rev,
            })
            .collect();

        let text_boxes = self
            .text_boxes
            .boxes
            .iter()
            .map(|tb| TextBoxData {
                page_index: tb.page_index,
                x: tb.x,
                y: tb.y,
                text: tb.text.clone(),
                color_hex: tb.color_hex,
                font_size: tb.font_size,
                created_rev: tb.created_rev,
                deleted_rev: tb.deleted_rev,
            })
            .collect();

        NotebookSnapshot {
            title: self.title.clone(),
            pdf_path,
            pdf_blake3,
            page_count: self.layout.page_count(),
            page_template: self.page_template,
            page_paper: self.page_paper,
            current_rev: self.current_rev,
            max_rev: self.max_rev,
            strokes,
            shapes,
            text_boxes,
        }
    }
}

/// Qué elemento está bajo el cursor (solo repintamos si cambia).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    Logo,
    TabScrollLeft,
    TabScrollRight,
    Tab(usize),
    TabClose(usize),
    NewTabBtn,
    ExportPdfBtn,
    SaveBtn,
    PresentBtn,
    LangToggle,
    DefaultTemplateBtn,
    ThemeToggle,
    Tool(Tool),
    UndoBtn,
    RedoBtn,
    Color(usize),
    ColorDelete(usize),
    CustomColorBtn,
    ColorPickerArea,
    PenStyleOption(PenStyle),
    ShapeOption(ShapeKind),
    WidthPreset(usize),
    WidthDec,
    WidthInc,
    WidthSave,
    ToggleAutoStraighten,
    ToggleScribbleErase,
    ToggleStabilizer,
    InkToTextBtn,
    ToggleAutoShapeSnap,
    SpellSuggestion(usize),
    PrevPage,
    NextPage,
    ZoomOut,
    ZoomIn,
    FitWidth,
    FitHeight,
    PresentPenToggle,
    PresentEraserToggle,
    PresentExit,
    HomeNewNotebook,
    HomeOpenPdf,
    HomeImportNotebooks,
    HomeExportNotebooks,
    HomeFolderAll,
    HomeFolderExpand(i64),
    HomeFolder(i64),
    HomeFolderRename(i64),
    HomeFolderDelete(i64),
    HomeFolderBackBtn,
    HomeSubfolderCard(i64),
    HomeNewFolderBtn,
    HomeTabCard(usize),
    HomeTabRename(usize),
    HomeRecentCard(usize),
    HomeRecentRename(usize),
}

#[derive(Debug, Clone, Copy)]
enum DragSource {
    Tab(usize),
    Recent(usize),
    Folder(i64),
}

#[derive(Debug, Clone)]
struct HomeDrag {
    source: DragSource,
    label: String,
    start_x: f32,
    start_y: f32,
    curr_x: f32,
    curr_y: f32,
    dragging: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingClose {
    Tab(usize),
    Window,
}

#[derive(Debug, Clone)]
enum RenameTarget {
    Tab(usize),
    Recent(PathBuf),
    Folder(i64),
}

#[derive(Debug, Clone)]
struct RenameDialog {
    target: RenameTarget,
    text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectedItem {
    TextBox(usize),
    Shape(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectDragMode {
    Move,
    Resize,
}

#[derive(Debug, Clone, Copy)]
struct SelectDrag {
    page_index: u32,
    item: SelectedItem,
    mode: SelectDragMode,
    was_already_selected: bool,
    last_px: f32,
    last_py: f32,
    moved: bool,
}

const STRIP_H: f32 = 40.0;

const ALL_PEN_STYLES: [PenStyle; 3] = [PenStyle::Pen, PenStyle::Brush, PenStyle::Highlighter];

const ALL_SHAPES: [ShapeKind; 4] = [
    ShapeKind::Line,
    ShapeKind::Arrow,
    ShapeKind::Rect,
    ShapeKind::Circle,
];

pub struct UiState {
    pub theme: Theme,
    pub lang: Lang,
    pub screen: Screen,
    pub presentation_mode: bool,
    pub tabs: Vec<NotebookTab>,
    pub default_template: PageTemplate,
    pub default_paper: PagePaper,
    pub active_tool: Tool,
    last_left_tool: Tool,
    pub active_pen_style: PenStyle,
    pub active_shape: ShapeKind,
    pub stroke_widths: Vec<f32>,
    pub active_stroke_width: f32,
    pub auto_straighten_enabled: bool,
    pub scribble_erase_enabled: bool,
    pub stabilizer_enabled: bool,
    pub auto_shape_snap_enabled: bool,
    spell_errors: Vec<SpellError>,
    pub preset_colors: Vec<u32>,
    pub active_color_hex: u32,
    pub color_picker: ColorPickerModal,
    export_modal: ExportModal,
    template_modal: TemplateModal,
    pending_close: Option<PendingClose>,
    pub wants_close: bool,
    rename_dialog: Option<RenameDialog>,
    library: Option<LibraryStore>,
    folders: Vec<FolderEntry>,
    expanded_folders: HashSet<i64>,
    recents: Vec<RecentEntry>,
    selected_folder: Option<i64>,
    creating_folder: bool,
    new_folder_name: String,
    home_drag: Option<HomeDrag>,
    selected_item: Option<(u32, SelectedItem)>,
    select_drag: Option<SelectDrag>,
    touch_points: Vec<(u32, f32, f32)>,
    touch_tap_start: Option<Instant>,
    touch_max_fingers: usize,
    touch_moved_far: bool,
    last_click: Option<(Instant, HoverTarget)>,
    left_anim: f32,
    right_anim: f32,
    picker_anim: f32,
    next_notebook_num: usize,
    tab_scroll_start: usize,
    pending_open_paths: Vec<PathBuf>,
    status_hint: Option<String>,
    hover: Option<HoverTarget>,
    last_width: f32,
    last_height: f32,
}

impl UiState {
    pub fn new() -> Self {
        let initial_presets = vec![
            0xF4F4F5, // Blanco/Grafito
            0x3B82F6, // Azul
            0xEF4444, // Rojo
            0x22C55E, // Verde
            0xF59E0B, // Ámbar
        ];
        let library = LibraryStore::open_default();
        let lang = library
            .as_ref()
            .and_then(|l| l.get_pref("ui_lang"))
            .and_then(|c| Lang::from_code(&c))
            .unwrap_or_else(|| {
                if platform::system_prefers_spanish() {
                    Lang::Es
                } else {
                    Lang::En
                }
            });
        let prefer_dark = library
            .as_ref()
            .and_then(|l| l.get_pref("ui_theme"))
            .map(|v| v != "light")
            .unwrap_or_else(platform::system_prefers_dark_theme);
        let theme = if prefer_dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        let mut initial_presets = initial_presets;
        let base_ink = if prefer_dark { 0xF4F4F5 } else { 0x18181B };
        initial_presets[0] = base_ink;

        let default_template = library
            .as_ref()
            .and_then(|l| l.get_pref("default_page_template"))
            .and_then(|v| v.parse::<u8>().ok())
            .map(PageTemplate::from_u8)
            .unwrap_or_default();
        let default_paper = library
            .as_ref()
            .and_then(|l| l.get_pref("default_page_paper"))
            .and_then(|v| v.parse::<u8>().ok())
            .map(PagePaper::from_u8)
            .unwrap_or_default();
        let folders = library.as_ref().map(|l| l.list_folders()).unwrap_or_default();
        let recents = library
            .as_ref()
            .map(|l| l.list_recents(None))
            .unwrap_or_default();

        let first_title = lang.tr("Cuaderno 1", "Notebook 1").to_string();
        Self {
            theme,
            lang,
            screen: Screen::Notebook(0),
            presentation_mode: false,
            tabs: vec![NotebookTab::blank(
                first_title,
                1,
                default_template,
                default_paper,
            )],
            default_template,
            default_paper,
            active_tool: Tool::Pen,
            last_left_tool: Tool::Pen,
            active_pen_style: PenStyle::Pen,
            active_shape: ShapeKind::Arrow,
            stroke_widths: vec![1.5, 2.8, 4.8, 7.5],
            active_stroke_width: 2.8,
            auto_straighten_enabled: true,
            scribble_erase_enabled: true,
            stabilizer_enabled: true,
            auto_shape_snap_enabled: true,
            spell_errors: Vec::new(),
            preset_colors: initial_presets,
            active_color_hex: base_ink,
            color_picker: ColorPickerModal::new(0xA855F7),
            export_modal: ExportModal::new(),
            template_modal: TemplateModal::new(default_template, default_paper),
            pending_close: None,
            wants_close: false,
            rename_dialog: None,
            library,
            folders,
            expanded_folders: HashSet::new(),
            recents,
            selected_folder: None,
            creating_folder: false,
            new_folder_name: String::new(),
            home_drag: None,
            selected_item: None,
            select_drag: None,
            touch_points: Vec::new(),
            touch_tap_start: None,
            touch_max_fingers: 0,
            touch_moved_far: false,
            last_click: None,
            left_anim: 1.0,
            right_anim: 1.0,
            picker_anim: 0.0,
            next_notebook_num: 2,
            tab_scroll_start: 0,
            pending_open_paths: Vec::new(),
            status_hint: None,
            hover: None,
            last_width: 1280.0,
            last_height: 800.0,
        }
    }

    pub fn has_active_animation(&self) -> bool {
        let left_target = if self.show_left_panel() { 1.0 } else { 0.0 };
        let right_target = if self.show_right_colors() { 1.0 } else { 0.0 };
        let picker_target = if self.color_picker.open { 1.0 } else { 0.0 };
        (self.left_anim - left_target).abs() > 0.01
            || (self.right_anim - right_target).abs() > 0.01
            || (self.picker_anim - picker_target).abs() > 0.01
    }

    pub fn tick_animation(&mut self) -> bool {
        let step = 0.14_f32;
        let mut changed = false;

        let mut advance = |val: &mut f32, target: f32| {
            let diff = target - *val;
            if diff.abs() <= step {
                if (*val - target).abs() > 0.001 {
                    *val = target;
                    changed = true;
                }
            } else {
                *val += diff.signum() * step;
                changed = true;
            }
        };

        let left_target = if self.show_left_panel() { 1.0 } else { 0.0 };
        let right_target = if self.show_right_colors() { 1.0 } else { 0.0 };
        let picker_target = if self.color_picker.open { 1.0 } else { 0.0 };
        advance(&mut self.left_anim, left_target);
        advance(&mut self.right_anim, right_target);
        advance(&mut self.picker_anim, picker_target);
        changed
    }

    fn delete_preset_color(&mut self, idx: usize) -> bool {
        // Dejamos siempre al menos 1 color base
        if idx == 0 || idx >= self.preset_colors.len() {
            return false;
        }
        let removed = self.preset_colors.remove(idx);
        if self.active_color_hex == removed
            && let Some(&fallback) = self.preset_colors.get(idx.saturating_sub(1))
        {
            self.active_color_hex = fallback;
        }
        true
    }

    fn dynamic_tool_label(&self, tool: Tool) -> &'static str {
        let l = self.lang;
        match tool {
            Tool::Select => l.tr("Selector", "Select"),
            Tool::Pen => match self.active_pen_style {
                PenStyle::Pen => l.tr("Lápiz", "Pen"),
                PenStyle::Brush => l.tr("Pincel", "Brush"),
                PenStyle::Highlighter => l.tr("Resaltar", "Highlight"),
            },
            Tool::Eraser => l.tr("Borrador", "Eraser"),
            Tool::Text => l.tr("Texto", "Text"),
            Tool::Shapes => match self.active_shape {
                ShapeKind::Line => l.tr("Línea", "Line"),
                ShapeKind::Arrow => l.tr("Flecha", "Arrow"),
                ShapeKind::Rect => l.tr("Cuadro", "Rect"),
                ShapeKind::Circle => l.tr("Círculo", "Circle"),
            },
        }
    }

    pub fn active_stroke_width(&self) -> f32 {
        self.active_stroke_width
    }

    pub fn active_color(&self) -> Color {
        Color::from_hex(self.active_color_hex)
    }

    pub fn active_color_hex(&self) -> u32 {
        self.active_color_hex
    }

    fn show_left_panel(&self) -> bool {
        !self.presentation_mode && matches!(self.active_tool, Tool::Pen | Tool::Shapes)
    }

    fn left_panel_tool(&self) -> Tool {
        if self.show_left_panel() {
            self.active_tool
        } else {
            self.last_left_tool
        }
    }

    fn show_right_colors(&self) -> bool {
        !self.presentation_mode
            && matches!(self.active_tool, Tool::Pen | Tool::Shapes | Tool::Text)
    }

    fn active_tab_is_pdf(&self) -> bool {
        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get(idx)
        {
            return tab.pdf.is_some();
        }
        false
    }

    fn toggle_presentation_mode(&mut self) -> bool {
        if !self.presentation_mode && !self.active_tab_is_pdf() {
            return false;
        }
        self.presentation_mode = !self.presentation_mode;
        self.color_picker.open = false;
        self.hover = None;
        true
    }

    /// Rectángulo centrado al máximo tamaño para la diapositiva/página en Modo Presentación.
    fn presentation_page_rect(&self, tab: &NotebookTab) -> (Rect, f32, f32) {
        let (src_w, src_h) = tab.layout.page_size(tab.current_page);
        let avail_w = (self.last_width - 48.0).max(200.0);
        let avail_h = (self.last_height - 84.0).max(200.0);
        let scale = (avail_w / src_w).min(avail_h / src_h);
        let pw = src_w * scale;
        let ph = src_h * scale;
        (
            Rect {
                x: (self.last_width - pw) * 0.5,
                y: ((self.last_height - 56.0 - ph) * 0.5).max(16.0),
                w: pw,
                h: ph,
            },
            src_w,
            src_h,
        )
    }

    fn selected_folder_entry(&self) -> Option<FolderEntry> {
        let fid = self.selected_folder?;
        self.library.as_ref()?.get_folder(fid)
    }

    fn selected_folder_name(&self) -> Option<String> {
        self.selected_folder_entry().map(|f| f.name)
    }

    fn visible_home_tab_indices(&self) -> Vec<usize> {
        match self.selected_folder {
            None => (0..self.tabs.len()).collect(),
            Some(fid) => self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.folder_id == Some(fid))
                .map(|(i, _)| i)
                .collect(),
        }
    }

    fn create_notebook(&mut self) {
        let num = self.next_notebook_num;
        self.next_notebook_num += 1;
        let mut tab = NotebookTab::blank(
            format!("Cuaderno {num}"),
            1,
            self.default_template,
            self.default_paper,
        );
        tab.folder_id = self.selected_folder;
        self.tabs.push(tab);
        let new_idx = self.tabs.len() - 1;
        self.screen = Screen::Notebook(new_idx);
        self.ensure_tab_visible(new_idx);
        self.status_hint = None;
    }

    fn refresh_library(&mut self) {
        if let Some(lib) = &self.library {
            self.folders = lib.list_folders();
            self.recents = lib.list_recents(self.selected_folder);
        }
    }

    /// Construye la lista plana del árbol expandible de carpetas: `(carpeta, nivel, tiene_hijos)`.
    fn visible_folder_tree(&self) -> Vec<(FolderEntry, usize, bool)> {
        fn walk(
            all: &[FolderEntry],
            expanded: &HashSet<i64>,
            parent_id: Option<i64>,
            depth: usize,
            out: &mut Vec<(FolderEntry, usize, bool)>,
        ) {
            if depth > 6 {
                return;
            }
            for f in all.iter().filter(|f| f.parent_id == parent_id) {
                let has_children = all.iter().any(|c| c.parent_id == Some(f.id));
                out.push((f.clone(), depth, has_children));
                if has_children && expanded.contains(&f.id) {
                    walk(all, expanded, Some(f.id), depth + 1, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.folders, &self.expanded_folders, None, 0, &mut out);
        out
    }

    fn direct_subfolders(&self) -> Vec<FolderEntry> {
        let Some(fid) = self.selected_folder else {
            return Vec::new();
        };
        self.folders
            .iter()
            .filter(|f| f.parent_id == Some(fid))
            .cloned()
            .collect()
    }

    fn open_pdf_path(&mut self, path: &Path) {
        match PdfDocument::open(path) {
            Ok(doc) => {
                let title = doc.file_name();
                let existing_folder = self.library.as_ref().and_then(|l| l.folder_of_path(path));
                let target_folder = existing_folder.or(self.selected_folder);
                if let Some(lib) = &self.library {
                    lib.record_recent(path, &title, "pdf", target_folder);
                }
                let layout = ContinuousLayout::from_source(&doc);
                let mut tab = NotebookTab::blank(
                    title,
                    layout.page_count(),
                    PageTemplate::Blank,
                    PagePaper::Light,
                );
                tab.folder_id = target_folder;
                tab.pdf = Some(doc);
                tab.layout = layout;
                self.tabs.push(tab);
                self.screen = Screen::Notebook(self.tabs.len() - 1);
                self.status_hint = None;
                self.refresh_library();
            }
            Err(err) => {
                self.status_hint = Some(format!("No se pudo abrir el PDF: {err}"));
            }
        }
    }

    fn open_pdf_dialog(&mut self) {
        let Some(path) = platform::pick_pdf_file() else {
            return;
        };
        self.open_pdf_path(&path);
    }

    fn export_current_pdf(&mut self) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        tab.text_boxes.finish_editing();
        let title = tab.title.clone();
        let Some(out_path) = platform::save_pdf_file(&title) else {
            return false;
        };
        let snap = tab.to_snapshot();
        match pdf::export_notebook_to_pdf(&out_path, &snap) {
            Ok(()) => {
                self.status_hint = Some(
                    self.lang
                        .tr("PDF exportado correctamente", "PDF exported successfully")
                        .to_string(),
                );
            }
            Err(err) => {
                self.status_hint = Some(format!(
                    "{}: {err}",
                    self.lang.tr("Error al exportar PDF", "PDF export error")
                ));
            }
        }
        true
    }

    fn save_current_notebook(&mut self) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        tab.text_boxes.finish_editing();

        let target_path = if let Some(p) = &tab.file_path {
            p.clone()
        } else if tab.pdf.is_some() {
            // Para PDFs (mientras no esté la exportación), sigue abriendo el diálogo para guardar el .notebook
            let Some(chosen) = platform::save_notebook_file(&tab.title) else {
                return false;
            };
            chosen
        } else {
            // Para cuadernos propios, se guarda en la carpeta interna oculta al Acceso rápido (%APPDATA%\GraphitePDF\notebooks)
            graphite_core::allocate_internal_notebook_path(&tab.title)
        };

        let snap = tab.to_snapshot();
        match graphite_core::save_notebook(&target_path, &snap) {
            Ok(()) => {
                let title = target_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Notebook")
                    .to_string();
                tab.title = title.clone();
                tab.file_path = Some(target_path.clone());
                tab.dirty = false;
                let target_folder = tab.folder_id.or(self.selected_folder);
                tab.folder_id = target_folder;
                if let Some(lib) = &self.library {
                    lib.record_recent(&target_path, &title, "notebook", target_folder);
                }
                self.status_hint = Some("Notebook guardado".to_string());
                self.refresh_library();
                true
            }
            Err(err) => {
                self.status_hint = Some(format!("Error al guardar: {err}"));
                true
            }
        }
    }

    fn open_notebook_path(&mut self, path: &Path) {
        match graphite_core::load_notebook(path) {
            Ok(snap) => {
                let existing_folder = self.library.as_ref().and_then(|l| l.folder_of_path(path));
                let target_folder = existing_folder.or(self.selected_folder);
                if let Some(lib) = &self.library {
                    lib.record_recent(path, &snap.title, "notebook", target_folder);
                }
                let mut tab = NotebookTab::blank(
                    snap.title.clone(),
                    snap.page_count,
                    snap.page_template,
                    snap.page_paper,
                );
                tab.file_path = Some(path.to_path_buf());
                tab.folder_id = target_folder;
                tab.current_rev = snap.current_rev;
                tab.max_rev = snap.max_rev;

                // Si el cuaderno tenía un PDF vinculado, lo reabrimos sin modificarlo
                if let Some(pdf_path_str) = &snap.pdf_path {
                    let pdf_path = Path::new(pdf_path_str);
                    match PdfDocument::open(pdf_path) {
                        Ok(doc) => {
                            let layout = ContinuousLayout::from_source(&doc);
                            tab.pdf = Some(doc);
                            tab.layout = layout;
                            if let Some(expected_hash) = &snap.pdf_blake3
                                && let Ok(actual_hash) = graphite_core::hash_file_blake3(pdf_path)
                                && actual_hash != *expected_hash
                            {
                                self.status_hint = Some(
                                    "Aviso: el PDF original cambió desde la última vez".to_string(),
                                );
                            }
                        }
                        Err(_) => {
                            self.status_hint = Some(format!(
                                "No se encontró el PDF vinculado: {pdf_path_str}"
                            ));
                        }
                    }
                }

                tab.ink.strokes = snap
                    .strokes
                    .into_iter()
                    .map(|s| Stroke {
                        page_index: s.page_index,
                        color_hex: s.color_hex,
                        base_width: s.base_width,
                        style: PenStyle::from_u8(s.style),
                        points: s
                            .points
                            .into_iter()
                            .map(|p| InkPoint {
                                x: p.x,
                                y: p.y,
                                pressure: p.pressure,
                            })
                            .collect(),
                        created_rev: s.created_rev,
                        deleted_rev: s.deleted_rev,
                    })
                    .collect();

                tab.shapes.shapes = snap
                    .shapes
                    .into_iter()
                    .map(|sh| Shape {
                        page_index: sh.page_index,
                        kind: ShapeKind::from_u8(sh.kind),
                        x1: sh.x1,
                        y1: sh.y1,
                        x2: sh.x2,
                        y2: sh.y2,
                        color_hex: sh.color_hex,
                        stroke_width: sh.stroke_width,
                        created_rev: sh.created_rev,
                        deleted_rev: sh.deleted_rev,
                    })
                    .collect();

                tab.text_boxes.boxes = snap
                    .text_boxes
                    .into_iter()
                    .map(|tb| TextBox {
                        page_index: tb.page_index,
                        x: tb.x,
                        y: tb.y,
                        text: tb.text,
                        color_hex: tb.color_hex,
                        font_size: tb.font_size,
                        created_rev: tb.created_rev,
                        deleted_rev: tb.deleted_rev,
                    })
                    .collect();

                self.tabs.push(tab);
                self.screen = Screen::Notebook(self.tabs.len() - 1);
                self.refresh_library();
            }
            Err(err) => {
                self.status_hint = Some(format!("No se pudo abrir .notebook: {err}"));
            }
        }
    }

    fn import_notebooks_dialog(&mut self) {
        let paths = platform::pick_import_notebooks();
        if paths.is_empty() {
            return;
        }
        match graphite_core::import_notebooks_from_paths(
            &paths,
            self.library.as_ref(),
            self.selected_folder,
        ) {
            Ok(0) => {
                self.status_hint = Some("No se encontraron cuadernos para importar".to_string());
            }
            Ok(1) => {
                self.refresh_library();
                self.status_hint = Some("1 cuaderno importado".to_string());
            }
            Ok(n) => {
                self.refresh_library();
                self.status_hint = Some(format!("{n} cuadernos importados"));
            }
            Err(err) => {
                self.status_hint = Some(format!("Error al importar: {err}"));
            }
        }
    }

    fn open_export_modal(&mut self) {
        // Primero auto-guardamos cualquier cuaderno ya vinculado para exportar la versión más reciente
        for tab in &mut self.tabs {
            tab.autosave_if_linked();
        }
        let all_folders = self
            .library
            .as_ref()
            .map(|l| l.list_folders())
            .unwrap_or_default();
        let all_notebooks = self
            .library
            .as_ref()
            .map(|l| l.list_all_notebooks())
            .unwrap_or_default();
        self.export_modal.open_with(&all_folders, &all_notebooks);
        self.hover = None;
    }

    fn autosave_tab(&mut self, idx: usize) {
        let Some(tab) = self.tabs.get_mut(idx) else {
            return;
        };
        if !tab.dirty {
            return;
        }
        // Si es un cuaderno propio sin archivo todavía, le asignamos automáticamente su ruta interna .notebook
        let path = if let Some(p) = &tab.file_path {
            p.clone()
        } else if tab.pdf.is_none() {
            graphite_core::allocate_internal_notebook_path(&tab.title)
        } else {
            // PDF con anotaciones nuevas: espera a que el usuario elija dónde guardar o confirme al cerrar
            return;
        };

        let snap = tab.to_snapshot();
        if graphite_core::save_notebook(&path, &snap).is_ok() {
            let is_new = tab.file_path.is_none();
            tab.file_path = Some(path.clone());
            tab.dirty = false;
            let title = tab.title.clone();
            let folder_id = tab.folder_id;
            if let Some(lib) = &self.library {
                lib.record_recent(&path, &title, "notebook", folder_id);
                if folder_id.is_some() {
                    lib.set_recent_folder(&path, folder_id);
                }
            }
            if is_new {
                self.refresh_library();
            }
        }
    }

    /// Llamado al intentar cerrar la ventana (`WM_CLOSE`).
    /// Auto-guarda todos los cuadernos propios y los ya vinculados; si queda algún PDF anotado sin guardar,
    /// abre nuestra modal propia de GraphitePDF y devuelve `false` para esperar la decisión del usuario.
    pub fn on_close_request(&mut self) -> bool {
        if self.wants_close {
            return true;
        }
        self.finish_active_text();

        for i in 0..self.tabs.len() {
            self.autosave_tab(i);
        }

        let has_unsaved = self.tabs.iter().any(|t| t.dirty);
        if !has_unsaved {
            return true;
        }

        self.pending_close = Some(PendingClose::Window);
        false
    }

    fn close_modal_rect(&self) -> Rect {
        let w = 410.0_f32.min((self.last_width - 40.0).max(300.0));
        let h = 166.0;
        Rect {
            x: (self.last_width - w) * 0.5,
            y: (self.last_height - h) * 0.5,
            w,
            h,
        }
    }

    fn rename_modal_rect(&self) -> Rect {
        let w = 436.0_f32.min((self.last_width - 40.0).max(320.0));
        let h = 168.0;
        Rect {
            x: (self.last_width - w) * 0.5,
            y: (self.last_height - h) * 0.5,
            w,
            h,
        }
    }

    fn apply_rename_dialog(&mut self) {
        let Some(dlg) = self.rename_dialog.take() else {
            return;
        };
        let new_name = dlg.text.trim().to_string();
        if new_name.is_empty() {
            return;
        }
        match dlg.target {
            RenameTarget::Tab(idx) => {
                if let Some(tab) = self.tabs.get_mut(idx) {
                    tab.title = new_name.clone();
                    if let Some(p) = tab.file_path.clone() {
                        if let Some(lib) = &self.library {
                            lib.rename_recent(&p, &new_name);
                        }
                        let snap = tab.to_snapshot();
                        let _ = graphite_core::save_notebook(&p, &snap);
                    }
                    self.refresh_library();
                }
            }
            RenameTarget::Recent(path) => {
                if let Some(lib) = &self.library {
                    lib.rename_recent(&path, &new_name);
                }
                for tab in &mut self.tabs {
                    if tab.file_path.as_deref() == Some(path.as_path()) {
                        tab.title = new_name.clone();
                        let snap = tab.to_snapshot();
                        let _ = graphite_core::save_notebook(&path, &snap);
                    }
                }
                self.refresh_library();
            }
            RenameTarget::Folder(fid) => {
                if let Some(lib) = &self.library {
                    lib.rename_folder(fid, &new_name);
                }
                self.refresh_library();
            }
        }
    }

    fn remove_tab_unchecked(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        self.screen = match self.screen {
            Screen::Home => Screen::Home,
            Screen::Notebook(active) => {
                if self.tabs.is_empty() {
                    Screen::Home
                } else if active == idx {
                    Screen::Notebook(idx.saturating_sub(1))
                } else if active > idx {
                    Screen::Notebook(active - 1)
                } else {
                    Screen::Notebook(active)
                }
            }
        };
    }

    fn execute_close_save(&mut self, pending: PendingClose) {
        match pending {
            PendingClose::Tab(idx) => {
                if idx < self.tabs.len() {
                    let title = self.tabs[idx].title.clone();
                    let Some(chosen) = platform::save_notebook_file(&title) else {
                        return;
                    };
                    let snap = self.tabs[idx].to_snapshot();
                    if graphite_core::save_notebook(&chosen, &snap).is_err() {
                        return;
                    }
                    let stem = chosen
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Notebook")
                        .to_string();
                    let target_folder = self.tabs[idx].folder_id.or(self.selected_folder);
                    if let Some(lib) = &self.library {
                        lib.record_recent(&chosen, &stem, "notebook", target_folder);
                    }
                    self.refresh_library();
                    self.remove_tab_unchecked(idx);
                }
            }
            PendingClose::Window => {
                let unsaved: Vec<usize> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.dirty)
                    .map(|(i, _)| i)
                    .collect();
                for idx in unsaved {
                    let title = self.tabs[idx].title.clone();
                    let Some(chosen) = platform::save_notebook_file(&title) else {
                        return;
                    };
                    let snap = self.tabs[idx].to_snapshot();
                    if graphite_core::save_notebook(&chosen, &snap).is_err() {
                        return;
                    }
                    let stem = chosen
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Notebook")
                        .to_string();
                    let target_folder = self.tabs[idx].folder_id.or(self.selected_folder);
                    if let Some(lib) = &self.library {
                        lib.record_recent(&chosen, &stem, "notebook", target_folder);
                    }
                    self.tabs[idx].dirty = false;
                }
                self.wants_close = true;
            }
        }
    }

    /// Convierte un punto de pantalla `(x, y)` a `(page_index, page_x, page_y)` si cae sobre una página.
    fn screen_to_page(&self, tab_idx: usize, x: f32, y: f32) -> Option<(u32, f32, f32)> {
        let tab = self.tabs.get(tab_idx)?;
        if self.presentation_mode {
            let (rect, src_w, src_h) = self.presentation_page_rect(tab);
            if rect.contains(x, y) {
                let px = (x - rect.x) / rect.w * src_w;
                let py = (y - rect.y) / rect.h * src_h;
                return Some((tab.current_page, px, py));
            }
            return None;
        }
        let (max_x, max_y) = tab.layout.max_scroll(self.last_width, self.last_height, tab.zoom);
        let sx = tab.scroll_x.clamp(-max_x, max_x);
        let sy = tab.scroll_y.clamp(0.0, max_y);
        for visible in tab
            .layout
            .visible_pages(self.last_width, self.last_height, tab.zoom, sx, sy)
        {
            if visible.rect.contains(x, y) {
                let (src_w, src_h) = tab.layout.page_size(visible.index);
                let px = (x - visible.rect.x) / visible.rect.w * src_w;
                let py = (y - visible.rect.y) / visible.rect.h * src_h;
                return Some((visible.index, px, py));
            }
        }
        None
    }

    fn is_over_ui(&self, _tab_idx: usize, x: f32, y: f32) -> bool {
        if self.pending_close.is_some()
            || self.rename_dialog.is_some()
            || self.template_modal.open
            || self.export_modal.open
        {
            return true;
        }
        if self.presentation_mode {
            return self.present_bar_rect().contains(x, y);
        }
        if y <= STRIP_H || self.pill_rect().contains(x, y) || self.nav_pill_rect().contains(x, y) {
            return true;
        }
        if self.show_left_panel() && self.left_panel_rect().contains(x, y) {
            return true;
        }
        if self.show_right_colors() && self.right_color_dock_rect().contains(x, y) {
            return true;
        }
        if !self.spell_errors.is_empty() && self.spell_bar_rect().contains(x, y) {
            return true;
        }
        if self.color_picker.contains(self.last_width, self.last_height, x, y) {
            return true;
        }
        false
    }

    fn refresh_spell_check(&mut self) {
        self.spell_errors.clear();
        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get(idx)
            && let Some(text) = tab.text_boxes.active_text()
        {
            self.spell_errors = platform::check_spelling(text, self.lang == Lang::Es);
        }
    }

    fn apply_spell_suggestion(&mut self, suggestion_idx: usize) -> bool {
        let Some(first_err) = self.spell_errors.first().cloned() else {
            return false;
        };
        let Some(replacement) = first_err.suggestions.get(suggestion_idx) else {
            return false;
        };
        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get_mut(idx)
            && tab
                .text_boxes
                .replace_active_range(first_err.start, first_err.len, replacement)
        {
            tab.dirty = true;
            self.autosave_tab(idx);
            self.refresh_spell_check();
            return true;
        }
        false
    }

    fn convert_handwriting_to_text(&mut self) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let Some(tab) = self.tabs.get(idx) else {
            return false;
        };
        let page = tab.current_page;
        let (strokes, anchor) = tab.ink.handwriting_strokes_on_page(page, tab.current_rev);
        if strokes.is_empty() {
            self.status_hint = Some(
                self.lang
                    .tr(
                        "No hay trazos manuscritos en esta página",
                        "No handwritten strokes on this page",
                    )
                    .to_string(),
            );
            return true;
        }
        let Some((ax, ay)) = anchor else {
            return false;
        };

        match platform::recognize_handwriting(&strokes, self.lang == Lang::Es) {
            Ok(recognized) => {
                let color_hex = self.active_color_hex();
                if let Some(tab) = self.tabs.get_mut(idx) {
                    let rev = tab.begin_new_revision();
                    tab.ink.soft_delete_handwriting_on_page(page, rev);
                    tab.text_boxes
                        .add_box(page, ax, ay, recognized, color_hex, 16.0, rev);
                    self.autosave_tab(idx);
                }
                self.status_hint = Some(
                    self.lang
                        .tr(
                            "Escritura convertida a texto (Ctrl+Z para deshacer)",
                            "Handwriting converted to text (Ctrl+Z to undo)",
                        )
                        .to_string(),
                );
            }
            Err(err) => {
                self.status_hint = Some(err);
            }
        }
        true
    }

    fn finish_active_text(&mut self) {
        self.spell_errors.clear();
        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            if tab.text_boxes.finish_editing() {
                self.autosave_tab(idx);
            }
        }
    }

    /// Procesa entrada de lápiz Windows Ink (con presión), gestos táctiles (1 dedo pan / 2 dedos pinch-zoom) o mouse.
    pub fn on_pointer(&mut self, event: PointerEvent) -> PointerResult {
        let Screen::Notebook(tab_idx) = self.screen else {
            self.touch_points.clear();
            return PointerResult::Ignored;
        };

        // Gestos táctiles nativos (PT_TOUCH): 1 dedo desplaza, 2 dedos pinch-to-zoom + pan,
        // tap rápido de 2 dedos = Deshacer, tap rápido de 3 dedos = Rehacer (estilo Noteastic)
        if event.kind == PointerKind::Touch {
            match event.phase {
                PointerPhase::Down => {
                    if self.is_over_ui(tab_idx, event.x, event.y) {
                        return PointerResult::Ignored;
                    }
                    if self.touch_points.is_empty() {
                        self.touch_tap_start = Some(Instant::now());
                        self.touch_max_fingers = 0;
                        self.touch_moved_far = false;
                    }
                    self.touch_points.retain(|(id, _, _)| *id != event.pointer_id);
                    self.touch_points.push((event.pointer_id, event.x, event.y));
                    self.touch_max_fingers = self.touch_max_fingers.max(self.touch_points.len());
                    return PointerResult::Consumed;
                }
                PointerPhase::Move => {
                    if self.touch_points.is_empty() {
                        return PointerResult::Ignored;
                    }
                    let prev_pts = self.touch_points.clone();
                    if let Some(slot) = self
                        .touch_points
                        .iter_mut()
                        .find(|(id, _, _)| *id == event.pointer_id)
                    {
                        if (event.x - slot.1).hypot(event.y - slot.2) > 4.0 {
                            self.touch_moved_far = true;
                        }
                        slot.1 = event.x;
                        slot.2 = event.y;
                    } else {
                        return PointerResult::Ignored;
                    }

                    if prev_pts.len() >= 2 && self.touch_points.len() >= 2 {
                        let (_, ax0, ay0) = prev_pts[0];
                        let (_, bx0, by0) = prev_pts[1];
                        let (_, ax1, ay1) = self.touch_points[0];
                        let (_, bx1, by1) = self.touch_points[1];
                        let d0 = ((bx0 - ax0).hypot(by0 - ay0)).max(1.0);
                        let d1 = ((bx1 - ax1).hypot(by1 - ay1)).max(1.0);
                        let mx0 = (ax0 + bx0) * 0.5;
                        let my0 = (ay0 + by0) * 0.5;
                        let mx1 = (ax1 + bx1) * 0.5;
                        let my1 = (ay1 + by1) * 0.5;

                        if (d1 - d0).abs() > 3.0 || (mx1 - mx0).hypot(my1 - my0) > 3.0 {
                            self.touch_moved_far = true;
                        }
                        if let Some(tab) = self.tabs.get_mut(tab_idx) {
                            let ratio = (d1 / d0).clamp(0.85, 1.15);
                            tab.zoom = (tab.zoom * ratio).clamp(0.5, 3.0);
                            tab.scroll_x -= mx1 - mx0;
                            tab.scroll_y -= my1 - my0;
                        }
                        self.clamp_tab_scroll(tab_idx);
                    } else if prev_pts.len() == 1 && self.touch_points.len() == 1 {
                        let dx = self.touch_points[0].1 - prev_pts[0].1;
                        let dy = self.touch_points[0].2 - prev_pts[0].2;
                        if let Some(tab) = self.tabs.get_mut(tab_idx) {
                            tab.scroll_x -= dx;
                            tab.scroll_y -= dy;
                        }
                        self.clamp_tab_scroll(tab_idx);
                    }
                    return PointerResult::Consumed;
                }
                PointerPhase::Up => {
                    let had = self.touch_points.iter().any(|(id, _, _)| *id == event.pointer_id);
                    self.touch_points.retain(|(id, _, _)| *id != event.pointer_id);
                    if self.touch_points.is_empty() {
                        if !self.touch_moved_far
                            && let Some(t0) = self.touch_tap_start.take()
                            && t0.elapsed().as_millis() < 320
                        {
                            if self.touch_max_fingers == 2 {
                                if let Some(tab) = self.tabs.get_mut(tab_idx)
                                    && tab.undo()
                                {
                                    self.autosave_tab(tab_idx);
                                }
                            } else if self.touch_max_fingers == 3 {
                                if let Some(tab) = self.tabs.get_mut(tab_idx)
                                    && tab.redo()
                                {
                                    self.autosave_tab(tab_idx);
                                }
                            }
                        }
                        self.touch_tap_start = None;
                        self.touch_max_fingers = 0;
                        self.touch_moved_far = false;
                    }
                    return if had {
                        PointerResult::Consumed
                    } else {
                        PointerResult::Ignored
                    };
                }
            }
        }

        let using_eraser = event.is_eraser || self.active_tool == Tool::Eraser;
        let using_select = !using_eraser && self.active_tool == Tool::Select;
        let using_pen = !using_eraser && self.active_tool == Tool::Pen;
        let using_shapes = !using_eraser && self.active_tool == Tool::Shapes;
        let using_text = !using_eraser && self.active_tool == Tool::Text;
        if !using_select && !using_pen && !using_eraser && !using_shapes && !using_text {
            return PointerResult::Ignored;
        }

        if using_select {
            return match event.phase {
                PointerPhase::Down => {
                    if self.is_over_ui(tab_idx, event.x, event.y) {
                        return PointerResult::Ignored;
                    }
                    let Some((page_idx, px, py)) = self.screen_to_page(tab_idx, event.x, event.y)
                    else {
                        let had = self.selected_item.take().is_some();
                        self.select_drag = None;
                        self.finish_active_text();
                        return if had {
                            PointerResult::Consumed
                        } else {
                            PointerResult::Ignored
                        };
                    };

                    // 1. Si ya hay un objeto seleccionado en esta página, revisar primero su tirador de tamaño
                    if let Some((sel_page, sel_item)) = self.selected_item
                        && sel_page == page_idx
                        && let Some(tab) = self.tabs.get(tab_idx)
                    {
                        let handle_pt = match sel_item {
                            SelectedItem::TextBox(i) => {
                                tab.text_boxes.bounds_of(i).map(|b| (b.x + b.w, b.y + b.h))
                            }
                            SelectedItem::Shape(i) => tab.shapes.shapes.get(i).map(|s| {
                                if matches!(s.kind, ShapeKind::Line | ShapeKind::Arrow) {
                                    (s.x2, s.y2)
                                } else {
                                    (s.x1.max(s.x2) + 6.0, s.y1.max(s.y2) + 6.0)
                                }
                            }),
                        };
                        if let Some((hx, hy)) = handle_pt
                            && (px - hx).hypot(py - hy) <= 16.0
                        {
                            self.finish_active_text();
                            self.select_drag = Some(SelectDrag {
                                page_index: page_idx,
                                item: sel_item,
                                mode: SelectDragMode::Resize,
                                was_already_selected: true,
                                last_px: px,
                                last_py: py,
                                moved: false,
                            });
                            return PointerResult::Consumed;
                        }
                    }

                    // 2. Buscar si el clic cayó sobre un cuadro de texto o una forma
                    let found = if let Some(tab) = self.tabs.get(tab_idx) {
                        let rev = tab.current_rev;
                        tab.text_boxes
                            .hit_test(page_idx, px, py, rev)
                            .map(SelectedItem::TextBox)
                            .or_else(|| {
                                tab.shapes
                                    .hit_test(page_idx, px, py, rev)
                                    .map(SelectedItem::Shape)
                            })
                    } else {
                        None
                    };

                    if let Some(item) = found {
                        let was_already = self.selected_item == Some((page_idx, item));
                        if !was_already {
                            self.finish_active_text();
                        }
                        self.selected_item = Some((page_idx, item));
                        self.select_drag = Some(SelectDrag {
                            page_index: page_idx,
                            item,
                            mode: SelectDragMode::Move,
                            was_already_selected: was_already,
                            last_px: px,
                            last_py: py,
                            moved: false,
                        });
                        return PointerResult::Consumed;
                    }

                    // 3. Clic fuera de cualquier objeto: deseleccionar y cerrar edición de texto
                    let had = self.selected_item.take().is_some();
                    self.select_drag = None;
                    self.finish_active_text();
                    if had {
                        PointerResult::Consumed
                    } else {
                        PointerResult::Ignored
                    }
                }
                PointerPhase::Move => {
                    let Some(mut drag) = self.select_drag else {
                        return PointerResult::Ignored;
                    };
                    if let Some((page_idx, px, py)) = self.screen_to_page(tab_idx, event.x, event.y)
                        && page_idx == drag.page_index
                        && let Some(tab) = self.tabs.get_mut(tab_idx)
                    {
                        let dx = px - drag.last_px;
                        let dy = py - drag.last_py;
                        if dx.abs() > 0.5 || dy.abs() > 0.5 {
                            match drag.mode {
                                SelectDragMode::Move => {
                                    tab.text_boxes.finish_editing();
                                    match drag.item {
                                        SelectedItem::TextBox(i) => {
                                            tab.text_boxes.move_by(i, dx, dy)
                                        }
                                        SelectedItem::Shape(i) => tab.shapes.move_by(i, dx, dy),
                                    }
                                }
                                SelectDragMode::Resize => match drag.item {
                                    SelectedItem::TextBox(i) => {
                                        tab.text_boxes.resize_font_to(i, px, py)
                                    }
                                    SelectedItem::Shape(i) => {
                                        tab.shapes.resize_to(i, px, py, event.shift)
                                    }
                                },
                            }
                            drag.last_px = px;
                            drag.last_py = py;
                            drag.moved = true;
                            self.select_drag = Some(drag);
                        }
                    }
                    PointerResult::Consumed
                }
                PointerPhase::Up => {
                    let Some(drag) = self.select_drag.take() else {
                        return PointerResult::Ignored;
                    };
                    if drag.moved {
                        if let Some(tab) = self.tabs.get_mut(tab_idx) {
                            tab.dirty = true;
                        }
                        self.autosave_tab(tab_idx);
                    } else if drag.was_already_selected
                        && drag.mode == SelectDragMode::Move
                        && let SelectedItem::TextBox(i) = drag.item
                    {
                        // Tocar un cuadro de texto ya seleccionado permite editarlo directamente
                        if let Some(tab) = self.tabs.get_mut(tab_idx) {
                            tab.text_boxes.start_editing(i);
                        }
                        self.refresh_spell_check();
                    }
                    PointerResult::Consumed
                }
            };
        }

        match event.phase {
            PointerPhase::Down => {
                if self.is_over_ui(tab_idx, event.x, event.y) {
                    return PointerResult::Ignored;
                }
                let Some((page_idx, px, py)) = self.screen_to_page(tab_idx, event.x, event.y)
                else {
                    self.finish_active_text();
                    return PointerResult::Ignored;
                };

                self.color_picker.open = false;

                let color_hex = self.active_color_hex();
                let width = self.active_stroke_width();
                let pen_style = self.active_pen_style;
                let shape_kind = self.active_shape;

                if let Some(tab) = self.tabs.get_mut(tab_idx) {
                    if using_text {
                        let rev = tab.current_rev + 1;
                        if tab
                            .text_boxes
                            .click_at(page_idx, px, py, color_hex, 16.0, rev)
                        {
                            tab.ink.truncate_after(tab.current_rev);
                            tab.shapes.truncate_after(tab.current_rev);
                            tab.current_rev = rev;
                            tab.max_rev = rev;
                            tab.dirty = true;
                        }
                        self.refresh_spell_check();
                    } else {
                        tab.text_boxes.finish_editing();
                        if using_eraser {
                            let rev = tab.current_rev + 1;
                            let e1 = tab.ink.erase_at(page_idx, px, py, 14.0, rev);
                            let e2 = tab.shapes.erase_at(page_idx, px, py, 14.0, rev);
                            let e3 = tab.text_boxes.erase_at(page_idx, px, py, 10.0, rev);
                            if e1 || e2 || e3 {
                                tab.ink.truncate_after(rev);
                                tab.shapes.truncate_after(rev);
                                tab.text_boxes.truncate_after(rev);
                                tab.current_rev = rev;
                                tab.max_rev = rev;
                                tab.eraser_rev = Some(rev);
                                tab.dirty = true;
                            }
                        } else if using_shapes {
                            tab.shapes
                                .begin(page_idx, shape_kind, px, py, color_hex, width);
                        } else {
                            tab.ink.begin_stroke(
                                page_idx,
                                px,
                                py,
                                event.pressure,
                                color_hex,
                                width,
                                pen_style,
                            );
                        }
                    }
                }
                PointerResult::Consumed
            }
            PointerPhase::Move => {
                if using_text {
                    return PointerResult::Ignored;
                }
                let is_drawing = self
                    .tabs
                    .get(tab_idx)
                    .is_some_and(|t| t.ink.is_drawing() || t.shapes.is_drawing());
                if !is_drawing && !using_eraser {
                    return PointerResult::Ignored;
                }
                let over_ui = self.is_over_ui(tab_idx, event.x, event.y);
                if let Some((page_idx, px, py)) = self.screen_to_page(tab_idx, event.x, event.y)
                    && let Some(tab) = self.tabs.get_mut(tab_idx)
                {
                    if using_eraser {
                        if !over_ui {
                            let rev = tab.eraser_rev.unwrap_or(tab.current_rev + 1);
                            let e1 = tab.ink.erase_at(page_idx, px, py, 14.0, rev);
                            let e2 = tab.shapes.erase_at(page_idx, px, py, 14.0, rev);
                            let e3 = tab.text_boxes.erase_at(page_idx, px, py, 10.0, rev);
                            if (e1 || e2 || e3) && tab.eraser_rev.is_none() {
                                tab.current_rev = rev;
                                tab.max_rev = rev;
                                tab.eraser_rev = Some(rev);
                                tab.dirty = true;
                            }
                        }
                    } else if using_shapes {
                        tab.shapes.update(page_idx, px, py, event.shift);
                    } else {
                        tab.ink.push_point(
                            page_idx,
                            px,
                            py,
                            event.pressure,
                            self.stabilizer_enabled,
                        );
                    }
                    return PointerResult::Consumed;
                }
                if is_drawing {
                    PointerResult::Consumed
                } else {
                    PointerResult::Ignored
                }
            }
            PointerPhase::Up => {
                let mut should_autosave = false;
                let mut consumed = false;
                if let Some(tab) = self.tabs.get_mut(tab_idx) {
                    let was_erasing = tab.eraser_rev.take().is_some();
                    let has_ink = tab.ink.is_drawing();
                    let has_shape = tab.shapes.is_drawing();
                    if has_ink || has_shape {
                        consumed = true;
                        // Detectar "tachar para borrar" (scribble-to-erase) si está activado
                        if has_ink
                            && self.scribble_erase_enabled
                            && let Some((page_idx, area)) = tab.ink.take_if_scribble()
                        {
                            let rev = tab.current_rev + 1;
                            let e1 = tab.ink.erase_in_rect(page_idx, area, rev);
                            let e2 = tab.shapes.erase_in_rect(page_idx, area, rev);
                            let e3 = tab.text_boxes.erase_in_rect(page_idx, area, rev);
                            if e1 || e2 || e3 {
                                tab.ink.truncate_after(rev);
                                tab.shapes.truncate_after(rev);
                                tab.text_boxes.truncate_after(rev);
                                tab.current_rev = rev;
                                tab.max_rev = rev;
                                tab.dirty = true;
                                should_autosave = true;
                            }
                        } else {
                            let rev = tab.begin_new_revision();
                            let ended_ink = tab.ink.end_stroke(rev);
                            let ended_shape = tab.shapes.end(rev);
                            if !ended_ink && !ended_shape {
                                tab.current_rev = tab.current_rev.saturating_sub(1);
                                tab.max_rev = tab.current_rev;
                            } else {
                                should_autosave = true;
                            }
                        }
                    } else if was_erasing {
                        should_autosave = true;
                    }
                }
                if should_autosave {
                    self.autosave_tab(tab_idx);
                }
                if consumed {
                    PointerResult::Consumed
                } else {
                    PointerResult::Ignored
                }
            }
        }
    }

    /// Llamado periódicamente solo mientras se mantiene un trazo o forma (endereza/ajusta al sostener quieto).
    pub fn on_tick(&mut self) -> bool {
        let Screen::Notebook(tab_idx) = self.screen else {
            return false;
        };
        if let Some(tab) = self.tabs.get_mut(tab_idx) {
            let ink_snapped =
                self.auto_straighten_enabled && tab.ink.check_hold_straighten();
            let shape_snapped =
                self.auto_shape_snap_enabled && tab.shapes.check_hold_snap();
            return ink_snapped || shape_snapped;
        }
        false
    }

    fn clamp_tab_scroll(&mut self, idx: usize) {
        let w = self.last_width;
        let h = self.last_height;
        let Some(tab) = self.tabs.get_mut(idx) else {
            return;
        };
        let (max_x, max_y) = tab.layout.max_scroll(w, h, tab.zoom);
        tab.scroll_x = tab.scroll_x.clamp(-max_x, max_x);
        tab.scroll_y = tab.scroll_y.clamp(0.0, max_y);
        tab.current_page = tab.layout.current_page(w, h, tab.zoom, tab.scroll_y);
    }

    fn step_page(&mut self, delta: i32) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let w = self.last_width;
        let h = self.last_height;
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let total = tab.layout.page_count();
        if total == 0 {
            return false;
        }
        // En cuadernos en blanco, avanzar desde la última página agrega una hoja nueva automáticamente
        if tab.pdf.is_none() && delta > 0 && tab.current_page + 1 >= total {
            let new_idx = tab.layout.add_blank_page();
            tab.current_page = new_idx;
            tab.scroll_y = tab.layout.scroll_y_for_page(new_idx, w, h, tab.zoom);
            return true;
        }
        let next = (tab.current_page as i32 + delta).clamp(0, (total - 1) as i32) as u32;
        if next != tab.current_page {
            tab.current_page = next;
            tab.scroll_y = tab.layout.scroll_y_for_page(next, w, h, tab.zoom);
            return true;
        }
        false
    }

    fn step_zoom(&mut self, delta: f32) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let w = self.last_width;
        let h = self.last_height;
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let next = (tab.zoom + delta).clamp(0.5, 3.0);
        if (next - tab.zoom).abs() > 0.001 {
            let page = tab.current_page;
            tab.zoom = next;
            tab.scroll_y = tab.layout.scroll_y_for_page(page, w, h, next);
            self.clamp_tab_scroll(idx);
            return true;
        }
        false
    }

    fn fit_width(&mut self) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let w = self.last_width;
        let h = self.last_height;
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let page = tab.current_page;
        let target_zoom = tab.layout.fit_width_zoom(page, w, h);
        tab.zoom = target_zoom;
        tab.scroll_x = 0.0;
        tab.scroll_y = tab.layout.scroll_y_for_page(page, w, h, target_zoom);
        true
    }

    fn fit_height(&mut self) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let w = self.last_width;
        let h = self.last_height;
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let page = tab.current_page;
        tab.zoom = 1.0;
        tab.scroll_x = 0.0;
        tab.scroll_y = tab.layout.scroll_y_for_page(page, w, h, 1.0);
        true
    }

    fn scroll_vertical(&mut self, dy: f32) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let w = self.last_width;
        let h = self.last_height;
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let (_, max_y) = tab.layout.max_scroll(w, h, tab.zoom);
        let next = (tab.scroll_y + dy).clamp(0.0, max_y);
        if (next - tab.scroll_y).abs() > 0.5 {
            tab.scroll_y = next;
            tab.current_page = tab.layout.current_page(w, h, tab.zoom, next);
            return true;
        }
        false
    }

    fn scroll_horizontal(&mut self, dx: f32) -> bool {
        let Screen::Notebook(idx) = self.screen else {
            return false;
        };
        let w = self.last_width;
        let h = self.last_height;
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let (max_x, _) = tab.layout.max_scroll(w, h, tab.zoom);
        if max_x <= 1.0 {
            return false;
        }
        let next = (tab.scroll_x + dx).clamp(-max_x, max_x);
        if (next - tab.scroll_x).abs() > 0.5 {
            tab.scroll_x = next;
            return true;
        }
        false
    }

    fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs[idx].text_boxes.finish_editing();
        self.autosave_tab(idx);

        // Si todavía tiene cambios sin guardar (ej. un PDF anotado sin archivo .notebook), abrir modal propia
        if self.tabs[idx].dirty {
            self.pending_close = Some(PendingClose::Tab(idx));
            return;
        }

        self.remove_tab_unchecked(idx);
    }

    // --- Layout de la barra superior de pestañas ---

    fn logo_rect(&self) -> Rect {
        Rect {
            x: 8.0,
            y: 5.0,
            w: 78.0,
            h: 30.0,
        }
    }

    /// Ancho dinámico de cada pestaña: mínimo 164px, crece hasta 236px según el título.
    fn tab_width(&self, idx: usize) -> f32 {
        let len = self
            .tabs
            .get(idx)
            .map(|t| t.title.chars().count() + if t.dirty { 2 } else { 0 })
            .unwrap_or(10);
        ((len as f32) * 7.6 + 52.0).clamp(164.0, 236.0)
    }

    fn show_export_pdf_btn(&self) -> bool {
        matches!(self.screen, Screen::Notebook(_)) && !self.active_tab_is_pdf()
    }

    fn right_controls_left_x(&self) -> f32 {
        match self.screen {
            Screen::Home => self.lang_rect().x,
            Screen::Notebook(_) => {
                if self.show_export_pdf_btn() {
                    self.export_pdf_btn_rect().x
                } else {
                    self.save_btn_rect().x
                }
            }
        }
    }

    /// Calcula qué pestañas caben en la barra superior, si hay overflow y los rects exactos.
    /// Devuelve `(overflows, vec_de_(tab_idx, rect), right_edge_despues_de_tabs)`.
    fn visible_tab_slots(&self) -> (bool, Vec<(usize, Rect)>, f32) {
        let start_x = 94.0;
        let right_limit = (self.right_controls_left_x() - 10.0).max(start_x + 120.0);

        let total_w: f32 = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, _)| self.tab_width(i) + 6.0)
            .sum();

        // Si todas caben junto al botón '+', no mostramos flechas
        if start_x + total_w + 28.0 <= right_limit {
            let mut x = start_x;
            let mut out = Vec::with_capacity(self.tabs.len());
            for i in 0..self.tabs.len() {
                let w = self.tab_width(i);
                out.push((i, Rect { x, y: 5.0, w, h: 30.0 }));
                x += w + 6.0;
            }
            return (false, out, x);
        }

        // Con overflow: reservamos ‹ (24+4) a la izquierda y › (24+4) + '+' (28) a la derecha
        let tabs_left = start_x + 28.0;
        let tabs_max_x = (right_limit - 58.0).max(tabs_left + 80.0);
        let first = self
            .tab_scroll_start
            .min(self.tabs.len().saturating_sub(1));

        let mut x = tabs_left;
        let mut out = Vec::new();
        for i in first..self.tabs.len() {
            let w = self.tab_width(i);
            if !out.is_empty() && x + w > tabs_max_x {
                break;
            }
            let clamped_w = w.min((tabs_max_x - x).max(80.0));
            out.push((i, Rect { x, y: 5.0, w: clamped_w, h: 30.0 }));
            x += clamped_w + 6.0;
        }
        (true, out, x)
    }

    fn tab_scroll_left_rect(&self) -> Rect {
        Rect { x: 94.0, y: 6.0, w: 24.0, h: 28.0 }
    }

    fn tab_scroll_right_rect(&self) -> Rect {
        let (_, _, end_x) = self.visible_tab_slots();
        Rect { x: end_x, y: 6.0, w: 24.0, h: 28.0 }
    }

    fn ensure_tab_visible(&mut self, idx: usize) {
        if self.tabs.is_empty() {
            self.tab_scroll_start = 0;
            return;
        }
        if idx < self.tab_scroll_start {
            self.tab_scroll_start = idx;
            return;
        }
        loop {
            let (overflows, slots, _) = self.visible_tab_slots();
            if !overflows || slots.iter().any(|(i, _)| *i == idx) {
                break;
            }
            if self.tab_scroll_start + 1 >= self.tabs.len() {
                break;
            }
            self.tab_scroll_start += 1;
        }
    }

    fn tab_close_rect_for(t: Rect) -> Rect {
        Rect {
            x: t.x + t.w - 24.0,
            y: t.y + 5.0,
            w: 20.0,
            h: 20.0,
        }
    }

    fn new_tab_rect(&self) -> Rect {
        let (overflows, _, end_x) = self.visible_tab_slots();
        let x = if overflows { end_x + 28.0 } else { end_x };
        Rect {
            x,
            y: 6.0,
            w: 28.0,
            h: 28.0,
        }
    }

    fn export_pdf_btn_rect(&self) -> Rect {
        let save_r = self.save_btn_rect();
        Rect {
            x: (save_r.x - 102.0).max(200.0),
            y: 6.0,
            w: 94.0,
            h: 28.0,
        }
    }

    fn save_btn_rect(&self) -> Rect {
        let right_offset = if self.active_tab_is_pdf() {
            188.0
        } else {
            94.0
        };
        Rect {
            x: (self.last_width - right_offset).max(200.0),
            y: 6.0,
            w: 84.0,
            h: 28.0,
        }
    }

    fn present_btn_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - 96.0).max(200.0),
            y: 6.0,
            w: 86.0,
            h: 28.0,
        }
    }

    fn lang_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - 270.0).max(200.0),
            y: 6.0,
            w: 38.0,
            h: 28.0,
        }
    }

    fn default_template_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - 224.0).max(200.0),
            y: 6.0,
            w: 124.0,
            h: 28.0,
        }
    }

    fn theme_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - 92.0).max(200.0),
            y: 6.0,
            w: 82.0,
            h: 28.0,
        }
    }

    // --- Layout de la isla flotante (pill) centrada: 5 herramientas + separador + Deshacer / Rehacer ---

    fn pill_rect(&self) -> Rect {
        let pill_w = 672.0;
        Rect {
            x: ((self.last_width - pill_w) / 2.0).max(16.0),
            y: STRIP_H + 14.0,
            w: pill_w,
            h: 50.0,
        }
    }

    fn tool_rect(&self, idx: usize) -> Rect {
        let pill = self.pill_rect();
        Rect {
            x: pill.x + 10.0 + (idx as f32) * 114.0,
            y: pill.y + 6.0,
            w: 108.0,
            h: 38.0,
        }
    }

    fn undo_btn_rect(&self) -> Rect {
        let pill = self.pill_rect();
        Rect {
            x: pill.x + 586.0,
            y: pill.y + 6.0,
            w: 36.0,
            h: 38.0,
        }
    }

    fn redo_btn_rect(&self) -> Rect {
        let pill = self.pill_rect();
        Rect {
            x: pill.x + 626.0,
            y: pill.y + 6.0,
            w: 36.0,
            h: 38.0,
        }
    }

    // --- Layout del panel lateral IZQUIERDO ultra-compacto solo íconos (simétrico al dock derecho) ---

    fn left_panel_rect(&self) -> Rect {
        let panel_tool = self.left_panel_tool();
        let mode_count = if panel_tool == Tool::Pen { 3 } else { 4 };
        let preset_count = self.stroke_widths.len();
        let toggle_count = if panel_tool == Tool::Pen { 4 } else { 1 };
        // Arriba: modos (34px c/u) + sep (12) + presets grosor (28px c/u) + stepper (+/val/-, 62px)
        // + favorito ★ (28px) + sep (12) + toggles (34px c/u) + padding (20px)
        let h = 16.0
            + (mode_count as f32) * 34.0
            + 12.0
            + (preset_count as f32) * 28.0
            + 62.0
            + 28.0
            + 12.0
            + (toggle_count as f32) * 34.0
            + 10.0;
        Rect {
            x: 16.0,
            y: ((self.last_height - h) * 0.5).max(108.0),
            w: 48.0,
            h,
        }
    }

    fn pen_style_rect(&self, idx: usize) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + 10.0 + (idx as f32) * 34.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn shape_option_rect(&self, idx: usize) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + 10.0 + (idx as f32) * 34.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn left_presets_start_y(&self) -> f32 {
        let p = self.left_panel_rect();
        let mode_count = if self.left_panel_tool() == Tool::Pen { 3 } else { 4 };
        p.y + 10.0 + (mode_count as f32) * 34.0 + 16.0
    }

    fn left_width_preset_center(&self, idx: usize) -> (f32, f32) {
        let p = self.left_panel_rect();
        (p.x + p.w * 0.5, self.left_presets_start_y() + (idx as f32) * 28.0 + 10.0)
    }

    fn width_stepper_y(&self) -> f32 {
        self.left_presets_start_y() + (self.stroke_widths.len() as f32) * 28.0 + 4.0
    }

    fn width_inc_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect { x: p.x + 11.0, y: self.width_stepper_y(), w: 26.0, h: 20.0 }
    }

    fn width_dec_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect { x: p.x + 11.0, y: self.width_stepper_y() + 38.0, w: 26.0, h: 20.0 }
    }

    /// Botón compacto de favorito ★ separado debajo del stepper de grosor.
    fn width_save_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 11.0,
            y: self.width_stepper_y() + 64.0,
            w: 26.0,
            h: 22.0,
        }
    }

    fn toggle_auto_straighten_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + p.h - 144.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn toggle_scribble_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + p.h - 110.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn toggle_stabilizer_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + p.h - 76.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn ink_to_text_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + p.h - 42.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn spell_bar_rect(&self) -> Rect {
        let w = 420.0_f32.min((self.last_width - 32.0).max(260.0));
        Rect {
            x: ((self.last_width - w) * 0.5).max(16.0),
            y: (self.last_height - 98.0).max(120.0),
            w,
            h: 34.0,
        }
    }

    fn spell_suggestion_rect(&self, idx: usize) -> Rect {
        let b = self.spell_bar_rect();
        Rect {
            x: b.x + 126.0 + (idx as f32) * 94.0,
            y: b.y + 4.0,
            w: 88.0,
            h: 26.0,
        }
    }

    fn toggle_auto_shape_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + p.h - 42.0,
            w: 34.0,
            h: 30.0,
        }
    }

    // --- Layout del panel lateral DERECHO de colores, centrado verticalmente ---

    fn right_color_dock_rect(&self) -> Rect {
        let count = self.preset_colors.len() + 1; // presets + botón '+'
        let h = 18.0 + (count as f32) * 34.0;
        Rect {
            x: (self.last_width - 62.0).max(200.0),
            y: ((self.last_height - h) * 0.5).max(112.0),
            w: 46.0,
            h,
        }
    }

    // --- Layout de la barra discreta en Modo Presentación ---

    fn present_bar_rect(&self) -> Rect {
        let w = 392.0;
        Rect {
            x: ((self.last_width - w) * 0.5).max(16.0),
            y: (self.last_height - 48.0).max(100.0),
            w,
            h: 36.0,
        }
    }

    fn present_prev_rect(&self) -> Rect {
        let b = self.present_bar_rect();
        Rect { x: b.x + 8.0, y: b.y + 4.0, w: 28.0, h: 28.0 }
    }

    fn present_next_rect(&self) -> Rect {
        let b = self.present_bar_rect();
        Rect { x: b.x + 108.0, y: b.y + 4.0, w: 28.0, h: 28.0 }
    }

    fn present_pen_rect(&self) -> Rect {
        let b = self.present_bar_rect();
        Rect { x: b.x + 148.0, y: b.y + 4.0, w: 68.0, h: 28.0 }
    }

    fn present_eraser_rect(&self) -> Rect {
        let b = self.present_bar_rect();
        Rect { x: b.x + 222.0, y: b.y + 4.0, w: 78.0, h: 28.0 }
    }

    fn present_exit_rect(&self) -> Rect {
        let b = self.present_bar_rect();
        Rect { x: b.x + 306.0, y: b.y + 4.0, w: 78.0, h: 28.0 }
    }

    fn color_center(&self, idx: usize) -> (f32, f32) {
        let dock = self.right_color_dock_rect();
        (dock.x + dock.w * 0.5, dock.y + 26.0 + (idx as f32) * 34.0)
    }

    fn color_delete_rect(&self, idx: usize) -> Rect {
        let (cx, cy) = self.color_center(idx);
        Rect {
            x: cx + 4.0,
            y: cy - 15.0,
            w: 14.0,
            h: 14.0,
        }
    }

    fn custom_color_center(&self) -> (f32, f32) {
        self.color_center(self.preset_colors.len())
    }

    // --- Layout de la píldora inferior de navegación PDF ---

    fn nav_pill_rect(&self) -> Rect {
        let w = 420.0;
        Rect {
            x: ((self.last_width - w) / 2.0).max(16.0),
            y: (self.last_height - 54.0).max(140.0),
            w,
            h: 38.0,
        }
    }

    fn nav_prev_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 8.0, y: n.y + 5.0, w: 28.0, h: 28.0 }
    }

    fn nav_next_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 132.0, y: n.y + 5.0, w: 28.0, h: 28.0 }
    }

    fn nav_zoom_out_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 178.0, y: n.y + 5.0, w: 28.0, h: 28.0 }
    }

    fn nav_zoom_in_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 260.0, y: n.y + 5.0, w: 28.0, h: 28.0 }
    }

    fn nav_fit_width_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 304.0, y: n.y + 5.0, w: 54.0, h: 28.0 }
    }

    fn nav_fit_height_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 362.0, y: n.y + 5.0, w: 48.0, h: 28.0 }
    }

    // --- Layout de la pantalla de Inicio (Home): 3 tarjetas + Carpetas (izq) + Abiertos/Recientes (der) ---

    fn home_origin_x(&self) -> f32 {
        (self.last_width * 0.5 - 350.0).max(24.0)
    }

    fn home_new_card(&self) -> Rect {
        let ox = self.home_origin_x();
        Rect { x: ox, y: 158.0, w: 222.0, h: 84.0 }
    }

    fn home_pdf_card(&self) -> Rect {
        let ox = self.home_origin_x();
        Rect { x: ox + 239.0, y: 158.0, w: 222.0, h: 84.0 }
    }

    fn home_import_card(&self) -> Rect {
        let ox = self.home_origin_x();
        Rect { x: ox + 478.0, y: 158.0, w: 106.0, h: 84.0 }
    }

    fn home_export_card(&self) -> Rect {
        let ox = self.home_origin_x();
        Rect { x: ox + 594.0, y: 158.0, w: 106.0, h: 84.0 }
    }

    fn home_folder_all_rect(&self) -> Rect {
        let ox = self.home_origin_x();
        Rect { x: ox, y: 292.0, w: 184.0, h: 32.0 }
    }

    fn home_tree_row_rect(&self, slot: usize) -> Rect {
        let ox = self.home_origin_x();
        Rect {
            x: ox,
            y: 328.0 + (slot as f32) * 32.0,
            w: 184.0,
            h: 28.0,
        }
    }

    fn home_new_folder_rect(&self) -> Rect {
        let ox = self.home_origin_x();
        let rows = self.visible_folder_tree().len();
        Rect {
            x: ox,
            y: 328.0 + (rows as f32) * 32.0 + 6.0,
            w: 184.0,
            h: 30.0,
        }
    }

    fn home_folder_back_rect(&self) -> Rect {
        let rx = self.home_origin_x() + 208.0;
        Rect { x: rx + 412.0, y: 258.0, w: 80.0, h: 26.0 }
    }

    fn home_subfolder_card(&self, slot: usize) -> Rect {
        let rx = self.home_origin_x() + 208.0;
        Rect {
            x: rx,
            y: 292.0 + (slot as f32) * 44.0,
            w: 492.0,
            h: 38.0,
        }
    }

    fn home_tab_card(&self, slot: usize) -> Rect {
        let rx = self.home_origin_x() + 208.0;
        let sub_offset = if self.selected_folder.is_some() {
            (self.direct_subfolders().len() as f32) * 44.0
        } else {
            0.0
        };
        Rect {
            x: rx,
            y: 292.0 + sub_offset + (slot as f32) * 44.0,
            w: 492.0,
            h: 38.0,
        }
    }

    fn home_recents_start_y(&self) -> f32 {
        if self.selected_folder.is_some() {
            let subs = self.direct_subfolders().len() as f32;
            let tabs = self.visible_home_tab_indices().len() as f32;
            292.0 + (subs + tabs) * 44.0
        } else {
            let tabs_h = (self.visible_home_tab_indices().len().max(1) as f32) * 44.0;
            292.0 + tabs_h + 36.0
        }
    }

    fn home_recent_card(&self, idx: usize) -> Rect {
        let rx = self.home_origin_x() + 208.0;
        Rect {
            x: rx,
            y: self.home_recents_start_y() + (idx as f32) * 44.0,
            w: 492.0,
            h: 38.0,
        }
    }

    // --- Hit-testing ---

    fn hit_test(&self, x: f32, y: f32) -> Option<HoverTarget> {
        if self.presentation_mode {
            if self.present_prev_rect().contains(x, y) {
                return Some(HoverTarget::PrevPage);
            }
            if self.present_next_rect().contains(x, y) {
                return Some(HoverTarget::NextPage);
            }
            if self.present_pen_rect().contains(x, y) {
                return Some(HoverTarget::PresentPenToggle);
            }
            if self.present_eraser_rect().contains(x, y) {
                return Some(HoverTarget::PresentEraserToggle);
            }
            if self.present_exit_rect().contains(x, y) {
                return Some(HoverTarget::PresentExit);
            }
            return None;
        }

        // 1. Barra superior (siempre visible en Home y Notebook)
        if self.logo_rect().contains(x, y) {
            return Some(HoverTarget::Logo);
        }
        let (overflows, slots, _) = self.visible_tab_slots();
        if overflows && self.tab_scroll_left_rect().contains(x, y) {
            return Some(HoverTarget::TabScrollLeft);
        }
        for (i, r) in slots {
            if Self::tab_close_rect_for(r).contains(x, y) {
                return Some(HoverTarget::TabClose(i));
            }
            if r.contains(x, y) {
                return Some(HoverTarget::Tab(i));
            }
        }
        if overflows && self.tab_scroll_right_rect().contains(x, y) {
            return Some(HoverTarget::TabScrollRight);
        }
        if self.new_tab_rect().contains(x, y) {
            return Some(HoverTarget::NewTabBtn);
        }
        if self.show_export_pdf_btn() && self.export_pdf_btn_rect().contains(x, y) {
            return Some(HoverTarget::ExportPdfBtn);
        }
        if matches!(self.screen, Screen::Notebook(_)) && self.save_btn_rect().contains(x, y) {
            return Some(HoverTarget::SaveBtn);
        }
        if self.active_tab_is_pdf() && self.present_btn_rect().contains(x, y) {
            return Some(HoverTarget::PresentBtn);
        }
        // Botones de Idioma, Hoja predeterminada y Claro / Oscuro ÚNICAMENTE en la pantalla de Inicio
        if self.screen == Screen::Home && self.lang_rect().contains(x, y) {
            return Some(HoverTarget::LangToggle);
        }
        if self.screen == Screen::Home && self.default_template_rect().contains(x, y) {
            return Some(HoverTarget::DefaultTemplateBtn);
        }
        if self.screen == Screen::Home && self.theme_rect().contains(x, y) {
            return Some(HoverTarget::ThemeToggle);
        }

        // 2. Controles según la pantalla activa
        match self.screen {
            Screen::Notebook(_) => {
                if self.nav_prev_rect().contains(x, y) {
                    return Some(HoverTarget::PrevPage);
                }
                if self.nav_next_rect().contains(x, y) {
                    return Some(HoverTarget::NextPage);
                }
                if self.nav_zoom_out_rect().contains(x, y) {
                    return Some(HoverTarget::ZoomOut);
                }
                if self.nav_zoom_in_rect().contains(x, y) {
                    return Some(HoverTarget::ZoomIn);
                }
                if self.nav_fit_width_rect().contains(x, y) {
                    return Some(HoverTarget::FitWidth);
                }
                if self.nav_fit_height_rect().contains(x, y) {
                    return Some(HoverTarget::FitHeight);
                }
                if self.color_picker.contains(self.last_width, self.last_height, x, y) {
                    return Some(HoverTarget::ColorPickerArea);
                }
                if !self.spell_errors.is_empty()
                    && let Some(first) = self.spell_errors.first()
                {
                    for i in 0..first.suggestions.len().min(3) {
                        if self.spell_suggestion_rect(i).contains(x, y) {
                            return Some(HoverTarget::SpellSuggestion(i));
                        }
                    }
                }
                if self.show_left_panel() {
                    if self.active_tool == Tool::Pen {
                        for (i, &style) in ALL_PEN_STYLES.iter().enumerate() {
                            if self.pen_style_rect(i).contains(x, y) {
                                return Some(HoverTarget::PenStyleOption(style));
                            }
                        }
                        if self.toggle_auto_straighten_rect().contains(x, y) {
                            return Some(HoverTarget::ToggleAutoStraighten);
                        }
                        if self.toggle_scribble_rect().contains(x, y) {
                            return Some(HoverTarget::ToggleScribbleErase);
                        }
                        if self.toggle_stabilizer_rect().contains(x, y) {
                            return Some(HoverTarget::ToggleStabilizer);
                        }
                        if self.ink_to_text_rect().contains(x, y) {
                            return Some(HoverTarget::InkToTextBtn);
                        }
                    } else if self.active_tool == Tool::Shapes {
                        for (i, &kind) in ALL_SHAPES.iter().enumerate() {
                            if self.shape_option_rect(i).contains(x, y) {
                                return Some(HoverTarget::ShapeOption(kind));
                            }
                        }
                        if self.toggle_auto_shape_rect().contains(x, y) {
                            return Some(HoverTarget::ToggleAutoShapeSnap);
                        }
                    }
                    for i in 0..self.stroke_widths.len() {
                        let (cx, cy) = self.left_width_preset_center(i);
                        let dx = x - cx;
                        let dy = y - cy;
                        if dx * dx + dy * dy <= 12.0 * 12.0 {
                            return Some(HoverTarget::WidthPreset(i));
                        }
                    }
                    if self.width_dec_rect().contains(x, y) {
                        return Some(HoverTarget::WidthDec);
                    }
                    if self.width_inc_rect().contains(x, y) {
                        return Some(HoverTarget::WidthInc);
                    }
                    if self.width_save_rect().contains(x, y) {
                        return Some(HoverTarget::WidthSave);
                    }
                }
                for (i, &tool) in ALL_TOOLS.iter().enumerate() {
                    if self.tool_rect(i).contains(x, y) {
                        return Some(HoverTarget::Tool(tool));
                    }
                }
                if self.undo_btn_rect().contains(x, y) {
                    return Some(HoverTarget::UndoBtn);
                }
                if self.redo_btn_rect().contains(x, y) {
                    return Some(HoverTarget::RedoBtn);
                }
                if self.show_right_colors() {
                    for i in 0..self.preset_colors.len() {
                        if i > 0 && self.color_delete_rect(i).contains(x, y) {
                            return Some(HoverTarget::ColorDelete(i));
                        }
                        let (cx, cy) = self.color_center(i);
                        let dx = x - cx;
                        let dy = y - cy;
                        if dx * dx + dy * dy <= 14.0 * 14.0 {
                            return Some(HoverTarget::Color(i));
                        }
                    }
                    let (ccx, ccy) = self.custom_color_center();
                    let dx = x - ccx;
                    let dy = y - ccy;
                    if dx * dx + dy * dy <= 14.0 * 14.0 {
                        return Some(HoverTarget::CustomColorBtn);
                    }
                }
            }
            Screen::Home => {
                if self.home_new_card().contains(x, y) {
                    return Some(HoverTarget::HomeNewNotebook);
                }
                if self.home_pdf_card().contains(x, y) {
                    return Some(HoverTarget::HomeOpenPdf);
                }
                if self.home_import_card().contains(x, y) {
                    return Some(HoverTarget::HomeImportNotebooks);
                }
                if self.home_export_card().contains(x, y) {
                    return Some(HoverTarget::HomeExportNotebooks);
                }
                if self.home_folder_all_rect().contains(x, y) {
                    return Some(HoverTarget::HomeFolderAll);
                }
                for (slot, (folder, depth, has_children)) in
                    self.visible_folder_tree().into_iter().enumerate()
                {
                    let fr = self.home_tree_row_rect(slot);
                    if fr.contains(x, y) {
                        let del_r = Rect { x: fr.x + fr.w - 22.0, y: fr.y + 4.0, w: 20.0, h: 20.0 };
                        let ren_r = Rect { x: fr.x + fr.w - 44.0, y: fr.y + 4.0, w: 20.0, h: 20.0 };
                        let exp_r = Rect {
                            x: fr.x + 4.0 + (depth as f32) * 12.0,
                            y: fr.y,
                            w: 18.0,
                            h: fr.h,
                        };
                        if del_r.contains(x, y) {
                            return Some(HoverTarget::HomeFolderDelete(folder.id));
                        }
                        if ren_r.contains(x, y) {
                            return Some(HoverTarget::HomeFolderRename(folder.id));
                        }
                        if has_children && exp_r.contains(x, y) {
                            return Some(HoverTarget::HomeFolderExpand(folder.id));
                        }
                        return Some(HoverTarget::HomeFolder(folder.id));
                    }
                }
                if self.home_new_folder_rect().contains(x, y) {
                    return Some(HoverTarget::HomeNewFolderBtn);
                }
                if self.selected_folder.is_some() {
                    if self.home_folder_back_rect().contains(x, y) {
                        return Some(HoverTarget::HomeFolderBackBtn);
                    }
                    for (slot, sub) in self.direct_subfolders().into_iter().enumerate() {
                        let sr = self.home_subfolder_card(slot);
                        if sr.contains(x, y) {
                            let del_r = Rect { x: sr.x + sr.w - 30.0, y: sr.y + 7.0, w: 24.0, h: 24.0 };
                            let ren_r = Rect { x: sr.x + sr.w - 58.0, y: sr.y + 7.0, w: 24.0, h: 24.0 };
                            if del_r.contains(x, y) {
                                return Some(HoverTarget::HomeFolderDelete(sub.id));
                            }
                            if ren_r.contains(x, y) {
                                return Some(HoverTarget::HomeFolderRename(sub.id));
                            }
                            return Some(HoverTarget::HomeSubfolderCard(sub.id));
                        }
                    }
                }
                for (slot, tab_idx) in self.visible_home_tab_indices().into_iter().enumerate() {
                    let r = self.home_tab_card(slot);
                    if r.contains(x, y) {
                        let ren_r = Rect { x: r.x + r.w - 114.0, y: r.y + 7.0, w: 24.0, h: 24.0 };
                        if ren_r.contains(x, y) {
                            return Some(HoverTarget::HomeTabRename(tab_idx));
                        }
                        return Some(HoverTarget::HomeTabCard(tab_idx));
                    }
                }
                for i in 0..self.recents.len().min(6) {
                    let r = self.home_recent_card(i);
                    if r.contains(x, y) {
                        let ren_r = Rect { x: r.x + r.w - 114.0, y: r.y + 7.0, w: 24.0, h: 24.0 };
                        if ren_r.contains(x, y) {
                            return Some(HoverTarget::HomeRecentRename(i));
                        }
                        return Some(HoverTarget::HomeRecentCard(i));
                    }
                }
            }
        }

        None
    }

    /// Procesa eventos del mouse. Devuelve `true` solo si hace falta repintar.
    pub fn on_mouse(&mut self, event: MouseEvent) -> bool {
        if let Some(pending) = self.pending_close {
            if let MouseEvent::Down { x, y } = event {
                let m = self.close_modal_rect();
                let no_save_r = Rect { x: m.x + 20.0, y: m.y + m.h - 48.0, w: 102.0, h: 32.0 };
                let cancel_r = Rect { x: m.x + m.w - 208.0, y: m.y + m.h - 48.0, w: 90.0, h: 32.0 };
                let save_r = Rect { x: m.x + m.w - 110.0, y: m.y + m.h - 48.0, w: 90.0, h: 32.0 };
                if !m.contains(x, y) || cancel_r.contains(x, y) {
                    self.pending_close = None;
                    return true;
                }
                if no_save_r.contains(x, y) {
                    self.pending_close = None;
                    match pending {
                        PendingClose::Tab(idx) => self.remove_tab_unchecked(idx),
                        PendingClose::Window => self.wants_close = true,
                    }
                    return true;
                }
                if save_r.contains(x, y) {
                    self.pending_close = None;
                    self.execute_close_save(pending);
                    return true;
                }
            }
            return false;
        }

        if let Some(dlg) = self.rename_dialog.clone() {
            if let MouseEvent::Down { x, y } = event {
                let m = self.rename_modal_rect();
                let del_r = Rect { x: m.x + 20.0, y: m.y + m.h - 48.0, w: 126.0, h: 32.0 };
                let cancel_r = Rect { x: m.x + m.w - 204.0, y: m.y + m.h - 48.0, w: 88.0, h: 32.0 };
                let save_r = Rect { x: m.x + m.w - 108.0, y: m.y + m.h - 48.0, w: 88.0, h: 32.0 };
                if !m.contains(x, y) || cancel_r.contains(x, y) {
                    self.rename_dialog = None;
                    return true;
                }
                if save_r.contains(x, y) {
                    self.apply_rename_dialog();
                    return true;
                }
                if del_r.contains(x, y) {
                    let internal_dir = graphite_core::internal_notebooks_dir();
                    match dlg.target {
                        RenameTarget::Folder(fid) => {
                            if let Some(lib) = &self.library {
                                lib.delete_folder(fid);
                            }
                            if self.selected_folder == Some(fid) {
                                self.selected_folder = None;
                            }
                            self.expanded_folders.remove(&fid);
                        }
                        RenameTarget::Tab(idx) => {
                            if let Some(tab) = self.tabs.get(idx) {
                                if let Some(p) = tab.file_path.clone() {
                                    if let Some(lib) = &self.library {
                                        lib.delete_recent(&p);
                                    }
                                    if p.starts_with(&internal_dir) {
                                        let _ = std::fs::remove_file(&p);
                                    }
                                }
                                self.remove_tab_unchecked(idx);
                            }
                        }
                        RenameTarget::Recent(path) => {
                            if let Some(lib) = &self.library {
                                lib.delete_recent(&path);
                            }
                            if path.starts_with(&internal_dir) {
                                let _ = std::fs::remove_file(&path);
                            }
                            if let Some(open_idx) = self
                                .tabs
                                .iter()
                                .position(|tb| tb.file_path.as_deref() == Some(path.as_path()))
                            {
                                self.remove_tab_unchecked(open_idx);
                            }
                        }
                    }
                    self.rename_dialog = None;
                    self.refresh_library();
                    return true;
                }
            }
            return false;
        }

        if self.template_modal.open {
            return match event {
                MouseEvent::Down { x, y } => {
                    match self
                        .template_modal
                        .on_click(self.last_width, self.last_height, x, y)
                    {
                        TemplateModalAction::None => false,
                        TemplateModalAction::Redraw | TemplateModalAction::Close => true,
                        TemplateModalAction::Confirm(tpl, paper) => {
                            self.default_template = tpl;
                            self.default_paper = paper;
                            if let Some(lib) = &self.library {
                                lib.set_pref("default_page_template", &tpl.to_u8().to_string());
                                lib.set_pref("default_page_paper", &paper.to_u8().to_string());
                            }
                            // Actualizar también cualquier cuaderno nuevo vacío que ya estuviera abierto
                            for tab in &mut self.tabs {
                                if tab.pdf.is_none()
                                    && tab.file_path.is_none()
                                    && !tab.dirty
                                    && tab.current_rev == 0
                                {
                                    tab.page_template = tpl;
                                    tab.page_paper = paper;
                                }
                            }
                            self.status_hint = Some(format!(
                                "Diseño guardado: {} ({})",
                                tpl.label(),
                                paper.label()
                            ));
                            true
                        }
                    }
                }
                _ => false,
            };
        }

        if self.export_modal.open {
            return match event {
                MouseEvent::Down { x, y } => {
                    match self
                        .export_modal
                        .on_click(self.last_width, self.last_height, x, y)
                    {
                        ExportModalAction::None => false,
                        ExportModalAction::Redraw | ExportModalAction::Close => true,
                        ExportModalAction::Confirm(items) => {
                            if let Some(zip_path) = platform::save_zip_file("GraphitePDF_notebooks") {
                                match graphite_core::export_notebooks_to_zip(&zip_path, &items) {
                                    Ok(1) => {
                                        self.status_hint =
                                            Some("1 cuaderno exportado a .zip".to_string());
                                    }
                                    Ok(n) => {
                                        self.status_hint =
                                            Some(format!("{n} cuadernos exportados a .zip"));
                                    }
                                    Err(err) => {
                                        self.status_hint =
                                            Some(format!("Error al exportar: {err}"));
                                    }
                                }
                            }
                            true
                        }
                    }
                }
                MouseEvent::Wheel { delta, .. } => {
                    self.export_modal
                        .on_wheel(delta, self.last_width, self.last_height)
                }
                _ => false,
            };
        }

        match event {
            MouseEvent::Move { x, y } => {
                if let Some(drag) = &mut self.home_drag {
                    drag.curr_x = x;
                    drag.curr_y = y;
                    if !drag.dragging {
                        let dx = x - drag.start_x;
                        let dy = y - drag.start_y;
                        if dx * dx + dy * dy > 144.0 {
                            drag.dragging = true;
                        }
                    }
                    let is_dragging = drag.dragging;
                    let next = self.hit_test(x, y);
                    let hover_changed = next != self.hover;
                    self.hover = next;
                    return is_dragging || hover_changed;
                }
                if self.color_picker.is_dragging() {
                    if let ColorPickerAction::Changed(hex) =
                        self.color_picker
                            .on_move(self.last_width, self.last_height, x, y)
                    {
                        self.active_color_hex = hex;
                        return true;
                    }
                }
                let next = self.hit_test(x, y);
                if next != self.hover {
                    self.hover = next;
                    return true;
                }
                false
            }
            MouseEvent::Down { x, y } => match self.hit_test(x, y) {
                Some(HoverTarget::ColorPickerArea) => {
                    match self
                        .color_picker
                        .on_down(self.last_width, self.last_height, x, y)
                    {
                        ColorPickerAction::Changed(hex) => {
                            self.active_color_hex = hex;
                            true
                        }
                        ColorPickerAction::AddPreset(hex) => {
                            if !self.preset_colors.contains(&hex) && self.preset_colors.len() < 12 {
                                self.preset_colors.push(hex);
                            }
                            self.active_color_hex = hex;
                            true
                        }
                        ColorPickerAction::Close => true,
                        ColorPickerAction::None => false,
                    }
                }
                Some(HoverTarget::ExportPdfBtn) => self.export_current_pdf(),
                Some(HoverTarget::SaveBtn) => self.save_current_notebook(),
                Some(HoverTarget::PresentBtn) | Some(HoverTarget::PresentExit) => {
                    self.toggle_presentation_mode()
                }
                Some(HoverTarget::PresentPenToggle) => {
                    self.active_tool = if self.active_tool == Tool::Pen {
                        Tool::Select
                    } else {
                        Tool::Pen
                    };
                    true
                }
                Some(HoverTarget::PresentEraserToggle) => {
                    self.active_tool = if self.active_tool == Tool::Eraser {
                        Tool::Select
                    } else {
                        Tool::Eraser
                    };
                    true
                }
                Some(HoverTarget::TabScrollLeft) => {
                    if self.tab_scroll_start > 0 {
                        self.tab_scroll_start -= 1;
                        return true;
                    }
                    false
                }
                Some(HoverTarget::TabScrollRight) => {
                    let (_, slots, _) = self.visible_tab_slots();
                    let last_visible = slots.last().map(|(i, _)| *i).unwrap_or(0);
                    if last_visible + 1 < self.tabs.len() {
                        self.tab_scroll_start += 1;
                        return true;
                    }
                    false
                }
                Some(HoverTarget::Logo) => {
                    self.screen = Screen::Home;
                    self.color_picker.open = false;
                    self.hover = None;
                    true
                }
                Some(HoverTarget::Tab(idx)) => {
                    let now = Instant::now();
                    let is_double = self.last_click.is_some_and(|(t, target)| {
                        target == HoverTarget::Tab(idx) && now.duration_since(t).as_millis() < 400
                    });
                    if is_double {
                        self.last_click = None;
                        if let Some(tab) = self.tabs.get(idx) {
                            self.rename_dialog = Some(RenameDialog {
                                target: RenameTarget::Tab(idx),
                                text: tab.title.clone(),
                            });
                        }
                    } else {
                        self.last_click = Some((now, HoverTarget::Tab(idx)));
                        self.screen = Screen::Notebook(idx);
                    }
                    self.color_picker.open = false;
                    self.hover = None;
                    true
                }
                Some(HoverTarget::HomeTabRename(idx)) => {
                    if let Some(tab) = self.tabs.get(idx) {
                        self.rename_dialog = Some(RenameDialog {
                            target: RenameTarget::Tab(idx),
                            text: tab.title.clone(),
                        });
                        self.hover = None;
                    }
                    true
                }
                Some(HoverTarget::HomeRecentRename(idx)) => {
                    if let Some(entry) = self.recents.get(idx) {
                        self.rename_dialog = Some(RenameDialog {
                            target: RenameTarget::Recent(PathBuf::from(&entry.path)),
                            text: entry.title.clone(),
                        });
                        self.hover = None;
                    }
                    true
                }
                Some(HoverTarget::HomeFolderRename(fid)) => {
                    if let Some(f) = self.folders.iter().find(|f| f.id == fid) {
                        self.rename_dialog = Some(RenameDialog {
                            target: RenameTarget::Folder(fid),
                            text: f.name.clone(),
                        });
                        self.hover = None;
                    }
                    true
                }
                Some(HoverTarget::HomeFolderDelete(fid)) => {
                    if let Some(lib) = &self.library {
                        lib.delete_folder(fid);
                    }
                    if self.selected_folder == Some(fid) {
                        self.selected_folder = None;
                    }
                    self.expanded_folders.remove(&fid);
                    self.hover = None;
                    self.refresh_library();
                    true
                }
                Some(HoverTarget::HomeFolderExpand(fid)) => {
                    if !self.expanded_folders.remove(&fid) {
                        self.expanded_folders.insert(fid);
                    }
                    true
                }
                Some(HoverTarget::HomeFolderBackBtn) => {
                    let parent = self.selected_folder_entry().and_then(|f| f.parent_id);
                    self.selected_folder = parent;
                    self.creating_folder = false;
                    self.status_hint = None;
                    self.refresh_library();
                    true
                }
                Some(HoverTarget::HomeTabCard(idx)) => {
                    if let Some(tab) = self.tabs.get(idx) {
                        self.home_drag = Some(HomeDrag {
                            source: DragSource::Tab(idx),
                            label: tab.title.clone(),
                            start_x: x,
                            start_y: y,
                            curr_x: x,
                            curr_y: y,
                            dragging: false,
                        });
                    }
                    false
                }
                Some(HoverTarget::TabClose(idx)) => {
                    self.close_tab(idx);
                    self.hover = None;
                    true
                }
                Some(HoverTarget::NewTabBtn) | Some(HoverTarget::HomeNewNotebook) => {
                    self.create_notebook();
                    self.hover = None;
                    true
                }
                Some(HoverTarget::HomeOpenPdf) => {
                    self.open_pdf_dialog();
                    self.hover = None;
                    true
                }
                Some(HoverTarget::HomeImportNotebooks) => {
                    self.import_notebooks_dialog();
                    self.hover = None;
                    true
                }
                Some(HoverTarget::HomeExportNotebooks) => {
                    self.open_export_modal();
                    true
                }
                Some(HoverTarget::HomeFolderAll) => {
                    self.selected_folder = None;
                    self.creating_folder = false;
                    self.status_hint = None;
                    self.refresh_library();
                    true
                }
                Some(HoverTarget::HomeFolder(fid)) | Some(HoverTarget::HomeSubfolderCard(fid)) => {
                    if let Some(f) = self.folders.iter().find(|f| f.id == fid) {
                        self.home_drag = Some(HomeDrag {
                            source: DragSource::Folder(fid),
                            label: f.name.clone(),
                            start_x: x,
                            start_y: y,
                            curr_x: x,
                            curr_y: y,
                            dragging: false,
                        });
                    }
                    false
                }
                Some(HoverTarget::HomeNewFolderBtn) => {
                    self.creating_folder = true;
                    self.new_folder_name.clear();
                    true
                }
                Some(HoverTarget::HomeRecentCard(idx)) => {
                    if let Some(entry) = self.recents.get(idx) {
                        self.home_drag = Some(HomeDrag {
                            source: DragSource::Recent(idx),
                            label: entry.title.clone(),
                            start_x: x,
                            start_y: y,
                            curr_x: x,
                            curr_y: y,
                            dragging: false,
                        });
                    }
                    false
                }
                Some(HoverTarget::LangToggle) => {
                    self.lang = self.lang.toggle();
                    if let Some(lib) = &self.library {
                        lib.set_pref("ui_lang", self.lang.code());
                    }
                    true
                }
                Some(HoverTarget::DefaultTemplateBtn) => {
                    self.template_modal
                        .open_with(self.default_template, self.default_paper);
                    self.hover = None;
                    true
                }
                Some(HoverTarget::ThemeToggle) => {
                    let was_dark = self.theme.is_dark;
                    self.theme = if was_dark {
                        Theme::light()
                    } else {
                        Theme::dark()
                    };
                    if let Some(lib) = &self.library {
                        lib.set_pref("ui_theme", if self.theme.is_dark { "dark" } else { "light" });
                    }
                    // Ajusta el primer color predeterminado (tinta base) según el tema
                    if let Some(first) = self.preset_colors.first_mut() {
                        if was_dark && *first == 0xF4F4F5 {
                            *first = 0x18181B;
                            if self.active_color_hex == 0xF4F4F5 {
                                self.active_color_hex = 0x18181B;
                            }
                        } else if !was_dark && *first == 0x18181B {
                            *first = 0xF4F4F5;
                            if self.active_color_hex == 0x18181B {
                                self.active_color_hex = 0xF4F4F5;
                            }
                        }
                    }
                    true
                }
                Some(HoverTarget::Tool(tool)) => {
                    self.finish_active_text();
                    self.selected_item = None;
                    self.select_drag = None;
                    let prev_left = self.show_left_panel();
                    let prev_right = self.show_right_colors();
                    let prev_tool = self.active_tool;
                    if matches!(tool, Tool::Pen | Tool::Shapes) {
                        self.last_left_tool = tool;
                    }
                    self.active_tool = tool;
                    self.color_picker.open = false;
                    // Dispara animación de entrada suave al aparecer o cambiar el panel contextual
                    if self.show_left_panel() && (!prev_left || prev_tool != tool) {
                        self.left_anim = 0.0;
                    }
                    if self.show_right_colors() && !prev_right {
                        self.right_anim = 0.0;
                    }
                    true
                }
                Some(HoverTarget::UndoBtn) => {
                    if let Screen::Notebook(idx) = self.screen
                        && let Some(tab) = self.tabs.get_mut(idx)
                        && tab.undo()
                    {
                        self.autosave_tab(idx);
                        true
                    } else {
                        false
                    }
                }
                Some(HoverTarget::RedoBtn) => {
                    if let Screen::Notebook(idx) = self.screen
                        && let Some(tab) = self.tabs.get_mut(idx)
                        && tab.redo()
                    {
                        self.autosave_tab(idx);
                        true
                    } else {
                        false
                    }
                }
                Some(HoverTarget::Color(idx)) => {
                    if let Some(&hex) = self.preset_colors.get(idx) {
                        self.active_color_hex = hex;
                    }
                    self.color_picker.open = false;
                    true
                }
                Some(HoverTarget::ColorDelete(idx)) => {
                    self.hover = None;
                    self.delete_preset_color(idx)
                }
                Some(HoverTarget::CustomColorBtn) => {
                    if self.color_picker.open {
                        self.color_picker.open = false;
                    } else {
                        self.color_picker.open_with(self.active_color_hex);
                        self.picker_anim = 0.0;
                    }
                    true
                }
                Some(HoverTarget::PenStyleOption(style)) => {
                    self.active_pen_style = style;
                    self.active_tool = Tool::Pen;
                    true
                }
                Some(HoverTarget::ShapeOption(kind)) => {
                    self.active_shape = kind;
                    self.active_tool = Tool::Shapes;
                    true
                }
                Some(HoverTarget::WidthPreset(idx)) => {
                    if let Some(&w) = self.stroke_widths.get(idx) {
                        self.active_stroke_width = w;
                    }
                    true
                }
                Some(HoverTarget::WidthDec) => {
                    self.active_stroke_width = (self.active_stroke_width - 0.5).clamp(0.5, 16.0);
                    true
                }
                Some(HoverTarget::WidthInc) => {
                    self.active_stroke_width = (self.active_stroke_width + 0.5).clamp(0.5, 16.0);
                    true
                }
                Some(HoverTarget::WidthSave) => {
                    let w = (self.active_stroke_width * 2.0).round() / 2.0;
                    if self.stroke_widths.len() < 8
                        && !self.stroke_widths.iter().any(|&v| (v - w).abs() < 0.05)
                    {
                        self.stroke_widths.push(w);
                    }
                    true
                }
                Some(HoverTarget::ToggleAutoStraighten) => {
                    self.auto_straighten_enabled = !self.auto_straighten_enabled;
                    true
                }
                Some(HoverTarget::ToggleScribbleErase) => {
                    self.scribble_erase_enabled = !self.scribble_erase_enabled;
                    true
                }
                Some(HoverTarget::ToggleStabilizer) => {
                    self.stabilizer_enabled = !self.stabilizer_enabled;
                    true
                }
                Some(HoverTarget::InkToTextBtn) => self.convert_handwriting_to_text(),
                Some(HoverTarget::SpellSuggestion(idx)) => self.apply_spell_suggestion(idx),
                Some(HoverTarget::ToggleAutoShapeSnap) => {
                    self.auto_shape_snap_enabled = !self.auto_shape_snap_enabled;
                    true
                }
                Some(HoverTarget::PrevPage) => self.step_page(-1),
                Some(HoverTarget::NextPage) => self.step_page(1),
                Some(HoverTarget::ZoomOut) => self.step_zoom(-0.15),
                Some(HoverTarget::ZoomIn) => self.step_zoom(0.15),
                Some(HoverTarget::FitWidth) => self.fit_width(),
                Some(HoverTarget::FitHeight) => self.fit_height(),
                None => {
                    if self.color_picker.open {
                        self.color_picker.open = false;
                        true
                    } else {
                        false
                    }
                }
            },
            MouseEvent::Up { x, y } => {
                self.color_picker.on_up();
                if let Some(drag) = self.home_drag.take() {
                    if !drag.dragging {
                        // Fue un clic normal sin arrastrar: abrimos el cuaderno o archivo
                        match drag.source {
                            DragSource::Tab(idx) => {
                                if idx < self.tabs.len() {
                                    self.screen = Screen::Notebook(idx);
                                    self.color_picker.open = false;
                                    self.hover = None;
                                }
                            }
                            DragSource::Recent(idx) => {
                                if let Some(entry) = self.recents.get(idx).cloned() {
                                    let p = PathBuf::from(&entry.path);
                                    if entry.kind == "pdf" {
                                        self.open_pdf_path(&p);
                                    } else {
                                        self.open_notebook_path(&p);
                                    }
                                    self.hover = None;
                                }
                            }
                            DragSource::Folder(fid) => {
                                let now = Instant::now();
                                let is_double = self.last_click.is_some_and(|(t, target)| {
                                    target == HoverTarget::HomeFolder(fid)
                                        && now.duration_since(t).as_millis() < 400
                                });
                                if is_double {
                                    self.last_click = None;
                                    if let Some(f) = self.folders.iter().find(|f| f.id == fid) {
                                        self.rename_dialog = Some(RenameDialog {
                                            target: RenameTarget::Folder(fid),
                                            text: f.name.clone(),
                                        });
                                    }
                                } else {
                                    self.last_click = Some((now, HoverTarget::HomeFolder(fid)));
                                    self.selected_folder = Some(fid);
                                    self.expanded_folders.insert(fid);
                                    self.creating_folder = false;
                                    self.status_hint = None;
                                    self.refresh_library();
                                }
                                self.hover = None;
                            }
                        }
                        return true;
                    }

                    // Fue un drag & drop: vemos si se soltó sobre una carpeta del árbol, una subcarpeta o "Todos los archivos"
                    let drop_target = match self.hit_test(x, y) {
                        Some(HoverTarget::HomeFolder(fid))
                        | Some(HoverTarget::HomeSubfolderCard(fid)) => self
                            .folders
                            .iter()
                            .find(|f| f.id == fid)
                            .map(|f| (Some(f.id), f.name.clone())),
                        Some(HoverTarget::HomeFolderAll) => {
                            Some((None, "Todos los archivos".to_string()))
                        }
                        Some(HoverTarget::HomeFolderBackBtn) => {
                            let parent = self.selected_folder_entry().and_then(|f| f.parent_id);
                            let parent_name = parent
                                .and_then(|pid| self.library.as_ref()?.get_folder(pid))
                                .map(|f| f.name)
                                .unwrap_or_else(|| "Todos los archivos".to_string());
                            Some((parent, parent_name))
                        }
                        _ => None,
                    };

                    if let Some((target_folder, folder_name)) = drop_target {
                        match drag.source {
                            DragSource::Tab(tab_idx) => {
                                if let Some(tab) = self.tabs.get_mut(tab_idx) {
                                    tab.folder_id = target_folder;
                                    let disk_path = tab
                                        .file_path
                                        .clone()
                                        .or_else(|| tab.pdf.as_ref().map(|d| d.path().to_path_buf()));
                                    let kind = if tab.file_path.is_some() {
                                        "notebook"
                                    } else {
                                        "pdf"
                                    };
                                    let title = tab.title.clone();
                                    if let (Some(lib), Some(p)) = (&self.library, disk_path) {
                                        lib.record_recent(&p, &title, kind, target_folder);
                                        lib.set_recent_folder(&p, target_folder);
                                    }
                                }
                                self.status_hint = Some(format!("Movido a «{folder_name}»"));
                            }
                            DragSource::Recent(rec_idx) => {
                                if let Some(entry) = self.recents.get(rec_idx).cloned() {
                                    let p = PathBuf::from(&entry.path);
                                    if let Some(lib) = &self.library {
                                        lib.set_recent_folder(&p, target_folder);
                                    }
                                    for tab in &mut self.tabs {
                                        let matches_file = tab.file_path.as_deref() == Some(p.as_path());
                                        let matches_pdf = tab
                                            .pdf
                                            .as_ref()
                                            .is_some_and(|d| d.path() == p.as_path());
                                        if matches_file || matches_pdf {
                                            tab.folder_id = target_folder;
                                        }
                                    }
                                }
                                self.status_hint = Some(format!("Movido a «{folder_name}»"));
                            }
                            DragSource::Folder(src_fid) => {
                                if let Some(src_folder) =
                                    self.folders.iter().find(|f| f.id == src_fid).cloned()
                                {
                                    if target_folder == Some(src_folder.id) {
                                        self.selected_folder = Some(src_folder.id);
                                        self.expanded_folders.insert(src_folder.id);
                                        self.creating_folder = false;
                                        self.status_hint = None;
                                    } else if let Some(lib) = &self.library
                                        && lib.move_folder(src_folder.id, target_folder)
                                    {
                                        if let Some(dst_fid) = target_folder {
                                            self.expanded_folders.insert(dst_fid);
                                        }
                                        self.status_hint = Some(format!(
                                            "Carpeta «{}» movida a «{folder_name}»",
                                            src_folder.name
                                        ));
                                    }
                                }
                            }
                        }
                        self.refresh_library();
                    }
                    self.hover = self.hit_test(x, y);
                    return true;
                }
                false
            }
            MouseEvent::RightDown { x, y } => match self.hit_test(x, y) {
                Some(HoverTarget::Color(idx)) | Some(HoverTarget::ColorDelete(idx)) => {
                    self.hover = None;
                    self.delete_preset_color(idx)
                }
                Some(HoverTarget::WidthPreset(idx)) => {
                    if self.stroke_widths.len() > 1 && idx < self.stroke_widths.len() {
                        self.stroke_widths.remove(idx);
                        self.hover = None;
                        true
                    } else {
                        false
                    }
                }
                Some(HoverTarget::Tab(idx)) | Some(HoverTarget::HomeTabCard(idx)) => {
                    if let Some(tab) = self.tabs.get(idx) {
                        self.rename_dialog = Some(RenameDialog {
                            target: RenameTarget::Tab(idx),
                            text: tab.title.clone(),
                        });
                        self.hover = None;
                        true
                    } else {
                        false
                    }
                }
                Some(HoverTarget::HomeRecentCard(idx)) => {
                    if let Some(entry) = self.recents.get(idx) {
                        self.rename_dialog = Some(RenameDialog {
                            target: RenameTarget::Recent(PathBuf::from(&entry.path)),
                            text: entry.title.clone(),
                        });
                        self.hover = None;
                        true
                    } else {
                        false
                    }
                }
                Some(HoverTarget::HomeFolder(fid))
                | Some(HoverTarget::HomeSubfolderCard(fid)) => {
                    if let Some(f) = self.folders.iter().find(|f| f.id == fid).cloned() {
                        self.rename_dialog = Some(RenameDialog {
                            target: RenameTarget::Folder(f.id),
                            text: f.name,
                        });
                        self.hover = None;
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            },
            MouseEvent::Wheel { delta, mods, .. } => {
                if self.presentation_mode {
                    return if delta < 0 {
                        self.step_page(1)
                    } else if delta > 0 {
                        self.step_page(-1)
                    } else {
                        false
                    };
                }
                if mods.ctrl {
                    if delta > 0 {
                        self.step_zoom(0.15)
                    } else {
                        self.step_zoom(-0.15)
                    }
                } else if mods.shift {
                    if delta > 0 {
                        self.scroll_horizontal(-64.0)
                    } else {
                        self.scroll_horizontal(64.0)
                    }
                } else if delta < 0 {
                    self.scroll_vertical(96.0)
                } else if delta > 0 {
                    self.scroll_vertical(-96.0)
                } else {
                    false
                }
            }
            MouseEvent::HWheel { delta, .. } => self.scroll_horizontal(delta as f32 * 0.8),
            MouseEvent::DoubleClick { x, y } => self.on_mouse(MouseEvent::Down { x, y }),
            MouseEvent::Cancel => false,
        }
    }

    /// Procesa atajos de teclado y teclas de edición (`Backspace`, `Enter`, `Escape`).
    pub fn on_key(&mut self, key: Key, mods: Modifiers) -> bool {
        if self.pending_close.is_some() {
            if key == Key::Escape {
                self.pending_close = None;
                return true;
            }
            return false;
        }

        if let Some(dlg) = &mut self.rename_dialog {
            return match key {
                Key::Backspace => dlg.text.pop().is_some(),
                Key::Enter => {
                    self.apply_rename_dialog();
                    true
                }
                Key::Escape => {
                    self.rename_dialog = None;
                    true
                }
                _ => false,
            };
        }

        if self.template_modal.open {
            if key == Key::Escape {
                self.template_modal.open = false;
                return true;
            }
            return false;
        }

        if self.export_modal.open {
            if key == Key::Escape {
                self.export_modal.open = false;
                return true;
            }
            return false;
        }

        if key == Key::F11 {
            return self.toggle_presentation_mode();
        }

        if self.presentation_mode {
            if mods.ctrl {
                return match key {
                    Key::Z => {
                        if let Screen::Notebook(idx) = self.screen
                            && let Some(tab) = self.tabs.get_mut(idx)
                        {
                            let changed = if mods.shift { tab.redo() } else { tab.undo() };
                            if changed {
                                tab.autosave_if_linked();
                            }
                            changed
                        } else {
                            false
                        }
                    }
                    Key::Y => {
                        if let Screen::Notebook(idx) = self.screen
                            && let Some(tab) = self.tabs.get_mut(idx)
                        {
                            let changed = tab.redo();
                            if changed {
                                tab.autosave_if_linked();
                            }
                            changed
                        } else {
                            false
                        }
                    }
                    _ => false,
                };
            }
            return match key {
                Key::Escape => self.toggle_presentation_mode(),
                Key::Right | Key::PageDown | Key::Down | Key::Space => self.step_page(1),
                Key::Left | Key::PageUp | Key::Up => self.step_page(-1),
                _ => false,
            };
        }

        // 0. Si estamos escribiendo el nombre de una nueva carpeta en Inicio
        if self.screen == Screen::Home && self.creating_folder {
            return match key {
                Key::Backspace => self.new_folder_name.pop().is_some(),
                Key::Enter => {
                    if let Some(lib) = &self.library {
                        let _ = lib.create_folder_in(&self.new_folder_name, self.selected_folder);
                        if let Some(pid) = self.selected_folder {
                            self.expanded_folders.insert(pid);
                        }
                    }
                    self.creating_folder = false;
                    self.new_folder_name.clear();
                    self.refresh_library();
                    true
                }
                Key::Escape => {
                    self.creating_folder = false;
                    self.new_folder_name.clear();
                    true
                }
                _ => false,
            };
        }

        // 1. Si el selector HSV de color está abierto, maneja edición del #HEX
        if self.color_picker.open {
            match key {
                Key::Backspace => {
                    return self.color_picker.on_backspace();
                }
                Key::Enter => {
                    self.active_color_hex = self.color_picker.current_hex();
                    self.color_picker.open = false;
                    return true;
                }
                Key::Escape => {
                    self.color_picker.open = false;
                    return true;
                }
                _ => {}
            }
        }

        // 2. Si hay un cuadro de texto activo en edición, intercepta Backspace / Enter / Escape
        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get_mut(idx)
            && tab.text_boxes.is_editing()
        {
            return match key {
                Key::Backspace => {
                    let changed = tab.text_boxes.backspace();
                    if changed {
                        tab.dirty = true;
                        // Si ya había errores visibles, actualizamos; evitamos grabar SQLite por cada tecla
                        if !self.spell_errors.is_empty() {
                            self.refresh_spell_check();
                        }
                    }
                    changed
                }
                Key::Enter => {
                    let changed = tab.text_boxes.newline();
                    if changed {
                        tab.dirty = true;
                        self.refresh_spell_check();
                    }
                    changed
                }
                Key::Escape => {
                    let finished = tab.text_boxes.finish_editing();
                    if finished {
                        self.spell_errors.clear();
                        self.autosave_tab(idx);
                    }
                    finished
                }
                _ => false,
            };
        }

        if mods.ctrl {
            return match key {
                Key::Plus => self.step_zoom(0.15),
                Key::Minus => self.step_zoom(-0.15),
                Key::Zero => self.fit_height(),
                Key::O => {
                    self.open_pdf_dialog();
                    true
                }
                Key::S => self.save_current_notebook(),
                Key::Z => {
                    if let Screen::Notebook(idx) = self.screen
                        && let Some(tab) = self.tabs.get_mut(idx)
                    {
                        let changed = if mods.shift { tab.redo() } else { tab.undo() };
                        if changed {
                            tab.autosave_if_linked();
                        }
                        changed
                    } else {
                        false
                    }
                }
                Key::Y => {
                    if let Screen::Notebook(idx) = self.screen
                        && let Some(tab) = self.tabs.get_mut(idx)
                    {
                        let changed = tab.redo();
                        if changed {
                            tab.autosave_if_linked();
                        }
                        changed
                    } else {
                        false
                    }
                }
                _ => false,
            };
        }

        match key {
            Key::Right | Key::PageDown => self.step_page(1),
            Key::Left | Key::PageUp => self.step_page(-1),
            Key::Down => self.scroll_vertical(72.0),
            Key::Up => self.scroll_vertical(-72.0),
            Key::Escape => {
                if self.color_picker.open {
                    self.color_picker.open = false;
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    /// Recibe caracteres Unicode (`WM_CHAR`) para escribir en cuadros de texto, carpetas, renombrar o `#RRGGBB`.
    pub fn on_char(&mut self, ch: char) -> bool {
        if let Some(dlg) = &mut self.rename_dialog {
            if dlg.text.chars().count() < 48 {
                dlg.text.push(ch);
                return true;
            }
            return false;
        }

        if self.screen == Screen::Home && self.creating_folder {
            if self.new_folder_name.chars().count() < 36 {
                self.new_folder_name.push(ch);
                return true;
            }
            return false;
        }

        if self.color_picker.open {
            if let ColorPickerAction::Changed(hex) = self.color_picker.on_char(ch) {
                self.active_color_hex = hex;
                return true;
            }
            return false;
        }

        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get_mut(idx)
            && tab.text_boxes.is_editing()
        {
            let changed = tab.text_boxes.push_char(ch);
            if changed {
                tab.dirty = true;
                // Revisar ortografía al terminar cada palabra (espacio o puntuación), sin bloquear por tecla
                if ch.is_whitespace() || matches!(ch, '.' | ',' | ';' | ':' | '!' | '?') {
                    self.refresh_spell_check();
                }
            }
            return changed;
        }

        false
    }

    // --- Dibujado completo ---

    /// Encola archivos pasados por línea de comandos (ej. doble clic en un `.pdf` o `.notebook` en Windows).
    pub fn queue_open_paths(&mut self, paths: Vec<PathBuf>) {
        self.pending_open_paths.extend(paths);
    }

    fn process_pending_opens(&mut self) {
        if self.pending_open_paths.is_empty() {
            return;
        }
        let paths = std::mem::take(&mut self.pending_open_paths);
        let initial_blank_only = self.tabs.len() == 1
            && self.tabs[0].file_path.is_none()
            && self.tabs[0].pdf.is_none()
            && !self.tabs[0].dirty
            && self.tabs[0].current_rev == 0;

        let mut opened_any = false;
        for path in paths {
            if !path.exists() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext == "pdf" {
                self.open_pdf_path(&path);
                opened_any = true;
            } else if ext == "notebook" || ext == "cuaderno" {
                self.open_notebook_path(&path);
                opened_any = true;
            }
        }

        // Si arrancamos abriendo un archivo externo, cerramos el "Cuaderno 1" vacío inicial
        if opened_any && initial_blank_only && self.tabs.len() > 1 {
            self.tabs.remove(0);
            if let Screen::Notebook(idx) = self.screen {
                self.screen = Screen::Notebook(idx.saturating_sub(1));
            }
        }
    }

    pub fn draw(&mut self, painter: &Painter) {
        self.process_pending_opens();
        let (w, h) = painter.size();
        self.last_width = w;
        self.last_height = h;
        let t = self.theme;

        // Ajustar al ancho automáticamente la primera vez que se muestra cualquier cuaderno o PDF
        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get_mut(idx)
            && tab.needs_fit_width
        {
            let page = tab.current_page;
            tab.zoom = tab.layout.fit_width_zoom(page, w, h);
            tab.scroll_x = 0.0;
            tab.scroll_y = tab.layout.scroll_y_for_page(page, w, h, tab.zoom);
            tab.needs_fit_width = false;
        }

        painter.clear(if self.presentation_mode {
            Color::from_hex(0x09090B)
        } else {
            t.bg_canvas
        });

        match self.screen {
            Screen::Notebook(idx) => {
                if self.tabs.get(idx).is_some_and(|tb| tb.pdf.is_none()) {
                    painter.clear_pdf_cache();
                }
                if self.presentation_mode {
                    self.draw_presentation_view(painter, idx);
                } else {
                    self.draw_notebook_view(painter, idx, w, h);
                }
            }
            Screen::Home => {
                painter.clear_pdf_cache();
                self.draw_home_view(painter, w);
            }
        }

        // La barra de pestañas + Logo se oculta en Modo Presentación
        if !self.presentation_mode {
            self.draw_top_strip(painter, w);
        }

        if self.export_modal.open {
            self.export_modal.draw(painter, w, h, t);
        }
        if self.template_modal.open {
            self.template_modal.draw(painter, w, h, t);
        }
        if self.rename_dialog.is_some() {
            self.draw_rename_modal(painter, w, h, t);
        }
        if self.pending_close.is_some() {
            self.draw_close_confirm_modal(painter, w, h, t);
        }
    }

    fn draw_close_confirm_modal(&self, painter: &Painter, w: f32, h: f32, t: Theme) {
        let Some(pending) = self.pending_close else {
            return;
        };
        painter.fill_rect(
            Rect { x: 0.0, y: 0.0, w, h },
            Color::from_hex_alpha(0x000000, 0.48),
        );
        let m = self.close_modal_rect();
        draw_soft_shadow(painter, m, 14.0, t.is_dark);
        painter.fill_rounded_rect(m, 14.0, t.pill_bg);
        painter.stroke_rounded_rect(m, 14.0, t.border, 1.2);

        painter.draw_text(
            "¿Guardar cambios?",
            Rect { x: m.x + 20.0, y: m.y + 18.0, w: m.w - 40.0, h: 26.0 },
            16.0,
            true,
            TextAlign::Left,
            t.text_primary,
        );

        let desc = match pending {
            PendingClose::Tab(idx) => {
                let title = self
                    .tabs
                    .get(idx)
                    .map(|tb| truncate_ellipsis(&tb.title, 28))
                    .unwrap_or_else(|| "este documento".to_string());
                format!("Tenés anotaciones sin guardar en «{title}».")
            }
            PendingClose::Window => {
                "Tenés anotaciones sin guardar antes de salir de GraphitePDF.".to_string()
            }
        };
        painter.draw_text(
            &desc,
            Rect { x: m.x + 20.0, y: m.y + 52.0, w: m.w - 40.0, h: 36.0 },
            12.5,
            false,
            TextAlign::Left,
            t.text_muted,
        );

        let no_save_r = Rect { x: m.x + 20.0, y: m.y + m.h - 48.0, w: 102.0, h: 32.0 };
        painter.fill_rounded_rect(no_save_r, 8.0, t.card_bg);
        painter.stroke_rounded_rect(no_save_r, 8.0, Color::from_hex_alpha(0xEF4444, 0.55), 1.0);
        painter.draw_text(
            "No guardar",
            no_save_r,
            12.0,
            false,
            TextAlign::Center,
            Color::from_hex(0xEF4444),
        );

        let cancel_r = Rect { x: m.x + m.w - 208.0, y: m.y + m.h - 48.0, w: 90.0, h: 32.0 };
        painter.fill_rounded_rect(cancel_r, 8.0, t.card_bg);
        painter.stroke_rounded_rect(cancel_r, 8.0, t.border, 1.0);
        painter.draw_text("Cancelar", cancel_r, 12.0, false, TextAlign::Center, t.text_primary);

        let save_r = Rect { x: m.x + m.w - 110.0, y: m.y + m.h - 48.0, w: 90.0, h: 32.0 };
        painter.fill_rounded_rect(save_r, 8.0, t.btn_active);
        painter.draw_text(
            "Guardar",
            save_r,
            12.0,
            true,
            TextAlign::Center,
            Color::from_hex(0xFFFFFF),
        );
    }

    fn draw_rename_modal(&self, painter: &Painter, w: f32, h: f32, t: Theme) {
        let Some(dlg) = &self.rename_dialog else {
            return;
        };
        painter.fill_rect(
            Rect { x: 0.0, y: 0.0, w, h },
            Color::from_hex_alpha(0x000000, 0.48),
        );
        let m = self.rename_modal_rect();
        draw_soft_shadow(painter, m, 14.0, t.is_dark);
        painter.fill_rounded_rect(m, 14.0, t.pill_bg);
        painter.stroke_rounded_rect(m, 14.0, t.border, 1.2);

        let l = self.lang;
        let heading = match dlg.target {
            RenameTarget::Folder(_) => l.tr("Renombrar carpeta", "Rename folder"),
            _ => l.tr("Renombrar cuaderno", "Rename notebook"),
        };
        painter.draw_text(
            heading,
            Rect { x: m.x + 20.0, y: m.y + 18.0, w: m.w - 40.0, h: 26.0 },
            15.5,
            true,
            TextAlign::Left,
            t.text_primary,
        );

        let input_r = Rect { x: m.x + 20.0, y: m.y + 58.0, w: m.w - 40.0, h: 36.0 };
        painter.fill_rounded_rect(input_r, 8.0, t.strip_bg);
        painter.stroke_rounded_rect(input_r, 8.0, t.accent, 1.5);
        let display = format!("{}|", dlg.text);
        painter.draw_text(
            &display,
            Rect { x: input_r.x + 12.0, y: input_r.y, w: input_r.w - 24.0, h: input_r.h },
            13.0,
            false,
            TextAlign::Left,
            t.text_primary,
        );

        let del_r = Rect { x: m.x + 20.0, y: m.y + m.h - 48.0, w: 126.0, h: 32.0 };
        let del_label = match dlg.target {
            RenameTarget::Folder(_) => l.tr("Borrar carpeta", "Delete folder"),
            _ => l.tr("Borrar cuaderno", "Delete notebook"),
        };
        painter.fill_rounded_rect(del_r, 8.0, t.card_bg);
        painter.stroke_rounded_rect(del_r, 8.0, Color::from_hex_alpha(0xEF4444, 0.55), 1.0);
        painter.draw_text(
            del_label,
            del_r,
            12.0,
            false,
            TextAlign::Center,
            Color::from_hex(0xEF4444),
        );

        let cancel_r = Rect { x: m.x + m.w - 204.0, y: m.y + m.h - 48.0, w: 88.0, h: 32.0 };
        painter.fill_rounded_rect(cancel_r, 8.0, t.card_bg);
        painter.stroke_rounded_rect(cancel_r, 8.0, t.border, 1.0);
        painter.draw_text(
            l.tr("Cancelar", "Cancel"),
            cancel_r,
            12.0,
            false,
            TextAlign::Center,
            t.text_primary,
        );

        let save_r = Rect { x: m.x + m.w - 108.0, y: m.y + m.h - 48.0, w: 88.0, h: 32.0 };
        painter.fill_rounded_rect(save_r, 8.0, t.btn_active);
        painter.draw_text(
            l.tr("Guardar", "Save"),
            save_r,
            12.0,
            true,
            TextAlign::Center,
            Color::from_hex(0xFFFFFF),
        );
    }

    fn draw_top_strip(&self, painter: &Painter, w: f32) {
        let t = self.theme;
        painter.fill_rounded_rect(
            Rect { x: 0.0, y: 0.0, w, h: STRIP_H },
            0.0,
            t.strip_bg,
        );
        painter.fill_rounded_rect(
            Rect { x: 0.0, y: STRIP_H - 1.0, w, h: 1.0 },
            0.0,
            t.border,
        );

        // 1. Botón Inicio con el logo real de la app + texto "Inicio"
        let logo = self.logo_rect();
        let is_home = self.screen == Screen::Home;
        let logo_bg = if is_home {
            t.btn_active
        } else if self.hover == Some(HoverTarget::Logo) {
            t.btn_hover
        } else {
            t.pill_bg
        };
        painter.fill_rounded_rect(logo, 8.0, logo_bg);
        painter.stroke_rounded_rect(logo, 8.0, t.border, 1.0);
        let logo_icon_rect = Rect {
            x: logo.x + 8.0,
            y: logo.y + 6.0,
            w: 18.0,
            h: 18.0,
        };
        let logo_fg = if is_home {
            Color::from_hex(0xFFFFFF)
        } else {
            t.text_primary
        };
        if !painter.draw_app_logo(logo_icon_rect) {
            painter.draw_text("G", logo_icon_rect, 13.0, true, TextAlign::Center, logo_fg);
        }
        let l = self.lang;
        painter.draw_text(
            l.tr("Inicio", "Home"),
            Rect { x: logo.x + 32.0, y: logo.y, w: logo.w - 38.0, h: logo.h },
            12.5,
            true,
            TextAlign::Left,
            logo_fg,
        );

        // 2. Pestañas de cuadernos abiertos (deslizantes con flechas ‹ › cuando superan el ancho)
        let (overflows, slots, _) = self.visible_tab_slots();
        if overflows {
            let lr = self.tab_scroll_left_rect();
            let can_left = self.tab_scroll_start > 0;
            if can_left && self.hover == Some(HoverTarget::TabScrollLeft) {
                painter.fill_rounded_rect(lr, 7.0, t.btn_hover);
            }
            painter.draw_text(
                "‹",
                lr,
                16.0,
                can_left,
                TextAlign::Center,
                if can_left { t.text_primary } else { t.separator },
            );
        }

        let last_visible_idx = slots.last().map(|(i, _)| *i).unwrap_or(0);
        for (i, r) in slots {
            let tab = &self.tabs[i];
            let is_active = self.screen == Screen::Notebook(i);
            let is_hover = self.hover == Some(HoverTarget::Tab(i))
                || self.hover == Some(HoverTarget::TabClose(i));

            if is_active {
                painter.fill_rounded_rect(r, 8.0, t.pill_bg);
                painter.stroke_rounded_rect(r, 8.0, t.border, 1.0);
            } else if is_hover {
                painter.fill_rounded_rect(r, 8.0, t.btn_hover);
            }

            let title_rect = Rect {
                x: r.x + 12.0,
                y: r.y,
                w: (r.w - 38.0).max(24.0),
                h: r.h,
            };
            let fg = if is_active {
                t.text_primary
            } else {
                t.text_muted
            };
            let raw_label = if tab.dirty {
                format!("• {}", tab.title)
            } else {
                tab.title.clone()
            };
            let max_chars = ((title_rect.w / 7.4).floor() as usize).max(6);
            let tab_label = truncate_ellipsis(&raw_label, max_chars);
            painter.draw_text(&tab_label, title_rect, 12.5, is_active, TextAlign::Left, fg);

            let cr = Self::tab_close_rect_for(r);
            if self.hover == Some(HoverTarget::TabClose(i)) {
                painter.fill_rounded_rect(cr, 5.0, t.btn_hover);
            }
            painter.draw_text("×", cr, 14.0, false, TextAlign::Center, t.text_muted);
        }

        if overflows {
            let rr = self.tab_scroll_right_rect();
            let can_right = last_visible_idx + 1 < self.tabs.len();
            if can_right && self.hover == Some(HoverTarget::TabScrollRight) {
                painter.fill_rounded_rect(rr, 7.0, t.btn_hover);
            }
            painter.draw_text(
                "›",
                rr,
                16.0,
                can_right,
                TextAlign::Center,
                if can_right { t.text_primary } else { t.separator },
            );
        }

        // 3. Botón "+" para abrir una nueva pestaña
        let nr = self.new_tab_rect();
        if self.hover == Some(HoverTarget::NewTabBtn) {
            painter.fill_rounded_rect(nr, 7.0, t.btn_hover);
        }
        painter.draw_text("+", nr, 16.0, false, TextAlign::Center, t.text_muted);

        // 3.3 Botón "Exportar PDF" únicamente en cuadernos propios (no cuando ya estamos viendo un PDF)
        if self.show_export_pdf_btn() {
            let er = self.export_pdf_btn_rect();
            let er_bg = if self.hover == Some(HoverTarget::ExportPdfBtn) {
                t.btn_hover
            } else {
                t.pill_bg
            };
            painter.fill_rounded_rect(er, 8.0, er_bg);
            painter.stroke_rounded_rect(er, 8.0, t.border, 1.0);
            painter.draw_text(
                l.tr("Exportar PDF", "Export PDF"),
                er,
                11.5,
                false,
                TextAlign::Center,
                t.text_primary,
            );
        }

        // 3.4 Botón "Guardar" / "Guardado" cuando estamos en un cuaderno o PDF
        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get(idx)
        {
            let sr = self.save_btn_rect();
            let sr_bg = if self.hover == Some(HoverTarget::SaveBtn) {
                t.btn_hover
            } else {
                t.pill_bg
            };
            let sr_border = if tab.dirty { t.accent } else { t.border };
            let (sr_label, sr_fg) = if tab.dirty {
                (l.tr("• Guardar", "• Save"), t.text_primary)
            } else if tab.file_path.is_some() {
                (l.tr("Guardado", "Saved"), t.text_muted)
            } else {
                (l.tr("Guardar", "Save"), t.text_primary)
            };
            painter.fill_rounded_rect(sr, 8.0, sr_bg);
            painter.stroke_rounded_rect(sr, 8.0, sr_border, 1.0);
            painter.draw_text(sr_label, sr, 11.5, tab.dirty, TextAlign::Center, sr_fg);
        }

        // 3.5 Botón "Presentar" (F11) únicamente cuando hay un PDF abierto
        if self.active_tab_is_pdf() {
            let pr = self.present_btn_rect();
            let pr_bg = if self.hover == Some(HoverTarget::PresentBtn) {
                t.btn_hover
            } else {
                t.pill_bg
            };
            painter.fill_rounded_rect(pr, 8.0, pr_bg);
            painter.stroke_rounded_rect(pr, 8.0, t.border, 1.0);
            painter.draw_text(
                l.tr("▶ Presentar", "▶ Present"),
                pr,
                11.5,
                false,
                TextAlign::Center,
                t.text_primary,
            );
        }

        // 4. Botones Idioma (ES/EN) + Editar diseño + Tema Claro/Oscuro ÚNICAMENTE en la pantalla de Inicio
        if self.screen == Screen::Home {
            let lr = self.lang_rect();
            let lr_bg = if self.hover == Some(HoverTarget::LangToggle) {
                t.btn_hover
            } else {
                t.pill_bg
            };
            painter.fill_rounded_rect(lr, 8.0, lr_bg);
            painter.stroke_rounded_rect(lr, 8.0, t.border, 1.0);
            painter.draw_text(l.badge(), lr, 11.5, true, TextAlign::Center, t.text_primary);

            let dtr = self.default_template_rect();
            let dtr_bg = if self.hover == Some(HoverTarget::DefaultTemplateBtn) {
                t.btn_hover
            } else {
                t.pill_bg
            };
            painter.fill_rounded_rect(dtr, 8.0, dtr_bg);
            painter.stroke_rounded_rect(dtr, 8.0, t.border, 1.0);
            draw_page_design_icon(
                painter,
                Rect { x: dtr.x + 6.0, y: dtr.y + 4.0, w: 20.0, h: 20.0 },
                t.text_primary,
                self.default_template.to_u8(),
                self.default_paper == PagePaper::Light,
            );
            painter.draw_text(
                l.tr("Editar diseño", "Page design"),
                Rect { x: dtr.x + 28.0, y: dtr.y, w: dtr.w - 34.0, h: dtr.h },
                11.5,
                false,
                TextAlign::Left,
                t.text_primary,
            );

            let tr = self.theme_rect();
            let tr_bg = if self.hover == Some(HoverTarget::ThemeToggle) {
                t.btn_hover
            } else {
                t.pill_bg
            };
            painter.fill_rounded_rect(tr, 8.0, tr_bg);
            painter.stroke_rounded_rect(tr, 8.0, t.border, 1.0);
            draw_theme_icon(
                painter,
                t.is_dark,
                Rect { x: tr.x + 5.0, y: tr.y + 4.0, w: 20.0, h: 20.0 },
                t.text_primary,
            );
            let theme_label = if t.is_dark {
                l.tr("Claro", "Light")
            } else {
                l.tr("Oscuro", "Dark")
            };
            painter.draw_text(
                theme_label,
                Rect { x: tr.x + 26.0, y: tr.y, w: tr.w - 30.0, h: tr.h },
                11.5,
                false,
                TextAlign::Center,
                t.text_primary,
            );
        }
    }

    fn draw_notebook_view(&self, painter: &Painter, tab_idx: usize, w: f32, h: f32) {
        let t = self.theme;
        let tab = self.tabs.get(tab_idx);

        // 1. Scroll continuo unificado para PDFs y cuadernos en blanco
        if let Some(tab) = tab {
            let (max_x, max_y) = tab.layout.max_scroll(w, h, tab.zoom);
            let sx = tab.scroll_x.clamp(-max_x, max_x);
            let sy = tab.scroll_y.clamp(0.0, max_y);

            for visible in tab.layout.visible_pages(w, h, tab.zoom, sx, sy) {
                let (src_w, src_h) = tab.layout.page_size(visible.index);
                if let Some(doc) = &tab.pdf {
                    painter.draw_pdf_page(doc.native(), visible.index, visible.rect);
                } else {
                    painter.fill_rounded_rect(visible.rect, 6.0, paper_bg_color(tab.page_paper));
                    draw_page_template(
                        painter,
                        visible.rect,
                        src_w,
                        src_h,
                        tab.page_template,
                        tab.page_paper,
                    );
                }
                let rev = tab.current_rev;
                tab.ink
                    .draw_page(painter, visible.index, visible.rect, src_w, src_h, rev);
                tab.shapes
                    .draw_page(painter, visible.index, visible.rect, src_w, src_h, rev);
                tab.text_boxes.draw_page(
                    painter,
                    visible.index,
                    visible.rect,
                    src_w,
                    src_h,
                    t.accent,
                    rev,
                );
                // Marco de selección persistente + tirador circular de redimensión en la esquina inferior derecha
                if self.active_tool == Tool::Select
                    && let Some((sel_page, sel_item)) = self.selected_item
                    && sel_page == visible.index
                {
                    let sx = visible.rect.w / src_w;
                    let sy = visible.rect.h / src_h;
                    let bounds = match sel_item {
                        SelectedItem::TextBox(i) => tab.text_boxes.bounds_of(i),
                        SelectedItem::Shape(i) => tab.shapes.bounds_of(i),
                    };
                    if let Some(b) = bounds {
                        let sel_r = Rect {
                            x: visible.rect.x + b.x * sx - 3.0,
                            y: visible.rect.y + b.y * sy - 3.0,
                            w: b.w * sx + 6.0,
                            h: b.h * sy + 6.0,
                        };
                        painter.stroke_rounded_rect(sel_r, 6.0, t.accent, 1.5);

                        let (hx, hy) = match sel_item {
                            SelectedItem::TextBox(_) => (sel_r.x + sel_r.w, sel_r.y + sel_r.h),
                            SelectedItem::Shape(i) => tab
                                .shapes
                                .shapes
                                .get(i)
                                .filter(|s| matches!(s.kind, ShapeKind::Line | ShapeKind::Arrow))
                                .map(|s| (visible.rect.x + s.x2 * sx, visible.rect.y + s.y2 * sy))
                                .unwrap_or((sel_r.x + sel_r.w, sel_r.y + sel_r.h)),
                        };
                        painter.fill_circle(hx, hy, 6.0, Color::from_hex(0xFFFFFF));
                        painter.stroke_circle(hx, hy, 6.0, t.accent, 2.0);
                    }
                }
                painter.stroke_rounded_rect(visible.rect, 2.0, t.border, 1.0);
            }
        }

        // 2. Isla flotante (pill) centrada: ícono + gap claro + texto, con mayor padding
        let pill = self.pill_rect();
        draw_soft_shadow(painter, pill, 25.0, t.is_dark);
        painter.fill_rounded_rect(pill, 25.0, t.pill_bg);
        painter.stroke_rounded_rect(pill, 25.0, t.border, 1.0);

        for (i, &tool) in ALL_TOOLS.iter().enumerate() {
            let r = self.tool_rect(i);
            let is_active = self.active_tool == tool;
            let is_hover = self.hover == Some(HoverTarget::Tool(tool));

            if is_active {
                painter.fill_rounded_rect(r, 19.0, t.btn_active);
            } else if is_hover {
                painter.fill_rounded_rect(r, 19.0, t.btn_hover);
            }

            let fg = if is_active {
                Color::from_hex(0xFFFFFF)
            } else {
                t.text_primary
            };
            let label = self.dynamic_tool_label(tool);
            let icon_w = 20.0;
            let gap = 6.0;
            let text_w: f32 = label
                .chars()
                .map(|c| match c {
                    'i' | 'í' | 'l' | 't' | 'f' | 'r' => 4.2,
                    'm' | 'w' | 'M' | 'W' => 9.5,
                    _ => 6.7,
                })
                .sum();
            let content_w = icon_w + gap + text_w;
            let start_x = r.x + ((r.w - content_w) * 0.5).max(8.0);
            let icon_rect = Rect {
                x: start_x,
                y: r.y + (r.h - 22.0) * 0.5,
                w: icon_w,
                h: 22.0,
            };
            draw_tool_icon(
                painter,
                tool,
                self.active_pen_style,
                self.active_shape,
                icon_rect,
                fg,
            );
            let label_rect = Rect {
                x: start_x + icon_w + gap,
                y: r.y,
                w: (r.x + r.w - (start_x + icon_w + gap)).max(20.0),
                h: r.h,
            };
            painter.draw_text(
                label,
                label_rect,
                12.0,
                is_active,
                TextAlign::Left,
                fg,
            );
        }

        // Separador + botones Deshacer y Rehacer dentro de la pill principal
        painter.fill_rounded_rect(
            Rect { x: pill.x + 579.0, y: pill.y + 12.0, w: 1.0, h: 26.0 },
            0.0,
            t.separator,
        );
        let can_undo = tab.is_some_and(|tb| tb.current_rev > 0);
        let can_redo = tab.is_some_and(|tb| tb.current_rev < tb.max_rev);

        let ur = self.undo_btn_rect();
        if can_undo && self.hover == Some(HoverTarget::UndoBtn) {
            painter.fill_rounded_rect(ur, 18.0, t.btn_hover);
        }
        draw_undo_icon(
            painter,
            ur,
            if can_undo { t.text_primary } else { t.separator },
        );

        let rr = self.redo_btn_rect();
        if can_redo && self.hover == Some(HoverTarget::RedoBtn) {
            painter.fill_rounded_rect(rr, 18.0, t.btn_hover);
        }
        draw_redo_icon(
            painter,
            rr,
            if can_redo { t.text_primary } else { t.separator },
        );

        // 3. Panel lateral IZQUIERDO ultra-compacto solo íconos con animación simétrica de entrada y salida
        if self.show_left_panel() || self.left_anim > 0.01 {
            let panel_tool = self.left_panel_tool();
            let ease = ease_out_cubic(self.left_anim);
            let slide_x = -68.0 * (1.0 - ease);
            let mut p = self.left_panel_rect();
            p.x += slide_x;
            draw_soft_shadow(painter, p, 24.0, t.is_dark);
            painter.fill_rounded_rect(p, 24.0, t.pill_bg);
            painter.stroke_rounded_rect(p, 24.0, t.border, 1.0);

            let mut tooltip: Option<(f32, String)> = None;

            if panel_tool == Tool::Pen {
                for (i, &style) in ALL_PEN_STYLES.iter().enumerate() {
                    let mut r = self.pen_style_rect(i);
                    r.x += slide_x;
                    let is_active = self.active_pen_style == style;
                    let is_hover = self.hover == Some(HoverTarget::PenStyleOption(style));
                    if is_active {
                        painter.fill_rounded_rect(r, 15.0, t.btn_active);
                    } else if is_hover {
                        painter.fill_rounded_rect(r, 15.0, t.btn_hover);
                    }
                    let fg = if is_active {
                        Color::from_hex(0xFFFFFF)
                    } else {
                        t.text_primary
                    };
                    draw_pen_style_icon(painter, style, r, fg);
                    if is_hover {
                        tooltip = Some((r.y + r.h * 0.5, style.label().to_string()));
                    }
                }
            } else if panel_tool == Tool::Shapes {
                for (i, &kind) in ALL_SHAPES.iter().enumerate() {
                    let mut r = self.shape_option_rect(i);
                    r.x += slide_x;
                    let is_active = self.active_shape == kind;
                    let is_hover = self.hover == Some(HoverTarget::ShapeOption(kind));
                    if is_active {
                        painter.fill_rounded_rect(r, 15.0, t.btn_active);
                    } else if is_hover {
                        painter.fill_rounded_rect(r, 15.0, t.btn_hover);
                    }
                    let fg = if is_active {
                        Color::from_hex(0xFFFFFF)
                    } else {
                        t.text_primary
                    };
                    draw_shape_icon(painter, kind, r, fg);
                    if is_hover {
                        tooltip = Some((r.y + r.h * 0.5, kind.label().to_string()));
                    }
                }
            }

            // Separador sutil entre modos y grosores
            let sep1_y = self.left_presets_start_y() - 9.0;
            painter.fill_rounded_rect(
                Rect { x: p.x + 11.0, y: sep1_y, w: p.w - 22.0, h: 1.0 },
                0.0,
                t.separator,
            );

            // Columna de presets de grosor (click para elegir, clic derecho para borrar)
            let active_col = if panel_tool == Tool::Pen {
                Color::from_hex_alpha(
                    self.active_color_hex,
                    self.active_pen_style.alpha().max(0.5),
                )
            } else {
                self.active_color()
            };
            for (i, &w_val) in self.stroke_widths.iter().enumerate() {
                let (mut cx, cy) = self.left_width_preset_center(i);
                cx += slide_x;
                let is_active = (self.active_stroke_width - w_val).abs() < 0.05;
                let is_hover = self.hover == Some(HoverTarget::WidthPreset(i));
                if is_active {
                    painter.stroke_circle(cx, cy, 11.0, t.accent, 1.8);
                } else if is_hover {
                    painter.stroke_circle(cx, cy, 11.0, t.separator, 1.2);
                }
                painter.fill_circle(cx, cy, (w_val * 0.92).clamp(2.0, 8.2), active_col);
                if is_hover {
                    tooltip = Some((cy, format!("Grosor {w_val:.1} (clic der. borra)")));
                }
            }

            // Stepper vertical compacto: + / valor / − y abajo botón favorito ★
            let mut inc_r = self.width_inc_rect();
            let mut dec_r = self.width_dec_rect();
            let mut save_r = self.width_save_rect();
            inc_r.x += slide_x;
            dec_r.x += slide_x;
            save_r.x += slide_x;

            let inc_hover = self.hover == Some(HoverTarget::WidthInc);
            painter.fill_rounded_rect(inc_r, 8.0, if inc_hover { t.btn_hover } else { t.strip_bg });
            painter.draw_text("+", inc_r, 12.0, true, TextAlign::Center, t.text_primary);
            if inc_hover {
                tooltip = Some((inc_r.y + inc_r.h * 0.5, "Subir grosor".to_string()));
            }

            let val_label = format!("{:.1}", self.active_stroke_width);
            painter.draw_text(
                &val_label,
                Rect { x: p.x + 4.0, y: inc_r.y + 20.0, w: p.w - 8.0, h: 18.0 },
                10.5,
                true,
                TextAlign::Center,
                t.text_muted,
            );

            let dec_hover = self.hover == Some(HoverTarget::WidthDec);
            painter.fill_rounded_rect(dec_r, 8.0, if dec_hover { t.btn_hover } else { t.strip_bg });
            painter.draw_text("−", dec_r, 12.0, true, TextAlign::Center, t.text_primary);
            if dec_hover {
                tooltip = Some((dec_r.y + dec_r.h * 0.5, "Bajar grosor".to_string()));
            }

            let save_hover = self.hover == Some(HoverTarget::WidthSave);
            painter.fill_rounded_rect(
                save_r,
                9.0,
                if save_hover { t.btn_active } else { t.strip_bg },
            );
            painter.stroke_rounded_rect(save_r, 9.0, t.border, 1.0);
            painter.draw_text(
                "★",
                save_r,
                10.5,
                false,
                TextAlign::Center,
                if save_hover { Color::from_hex(0xFFFFFF) } else { t.text_muted },
            );
            if save_hover {
                tooltip = Some((save_r.y + save_r.h * 0.5, "Guardar grosor predeterminado".to_string()));
            }

            // Separador sutil antes de los íconos toggle de asistencia
            let sep2_y = if panel_tool == Tool::Pen {
                p.y + p.h - 152.0
            } else {
                p.y + p.h - 50.0
            };
            painter.fill_rounded_rect(
                Rect { x: p.x + 11.0, y: sep2_y, w: p.w - 22.0, h: 1.0 },
                0.0,
                t.separator,
            );

            if panel_tool == Tool::Pen {
                // Toggle Auto-recta (solo ícono)
                let mut ar = self.toggle_auto_straighten_rect();
                ar.x += slide_x;
                let ar_hover = self.hover == Some(HoverTarget::ToggleAutoStraighten);
                if self.auto_straighten_enabled {
                    painter.fill_rounded_rect(ar, 15.0, t.btn_active);
                } else if ar_hover {
                    painter.fill_rounded_rect(ar, 15.0, t.btn_hover);
                }
                draw_straighten_icon(
                    painter,
                    ar,
                    if self.auto_straighten_enabled { Color::from_hex(0xFFFFFF) } else { t.text_muted },
                );
                if ar_hover {
                    let st = if self.auto_straighten_enabled { "ON" } else { "OFF" };
                    tooltip = Some((ar.y + ar.h * 0.5, format!("Auto-recta ({st})")));
                }

                // Toggle Tachar para borrar (solo ícono)
                let mut sr = self.toggle_scribble_rect();
                sr.x += slide_x;
                let sr_hover = self.hover == Some(HoverTarget::ToggleScribbleErase);
                if self.scribble_erase_enabled {
                    painter.fill_rounded_rect(sr, 15.0, t.btn_active);
                } else if sr_hover {
                    painter.fill_rounded_rect(sr, 15.0, t.btn_hover);
                }
                draw_scribble_icon(
                    painter,
                    sr,
                    if self.scribble_erase_enabled { Color::from_hex(0xFFFFFF) } else { t.text_muted },
                );
                if sr_hover {
                    let st = if self.scribble_erase_enabled { "ON" } else { "OFF" };
                    tooltip = Some((sr.y + sr.h * 0.5, format!("Tachar para borrar ({st})")));
                }

                // Toggle Estabilizador de escritura (One Euro Filter)
                let mut st_r = self.toggle_stabilizer_rect();
                st_r.x += slide_x;
                let st_hover = self.hover == Some(HoverTarget::ToggleStabilizer);
                if self.stabilizer_enabled {
                    painter.fill_rounded_rect(st_r, 15.0, t.btn_active);
                } else if st_hover {
                    painter.fill_rounded_rect(st_r, 15.0, t.btn_hover);
                }
                painter.draw_text(
                    "~",
                    st_r,
                    16.0,
                    true,
                    TextAlign::Center,
                    if self.stabilizer_enabled { Color::from_hex(0xFFFFFF) } else { t.text_muted },
                );
                if st_hover {
                    let st = if self.stabilizer_enabled { "ON" } else { "OFF" };
                    tooltip = Some((
                        st_r.y + st_r.h * 0.5,
                        format!(
                            "{} ({st})",
                            self.lang.tr("Estabilizador de escritura", "Handwriting stabilizer")
                        ),
                    ));
                }

                // Botón Convertir escritura manuscrita a texto (Windows Ink-to-Text)
                let mut ocr_r = self.ink_to_text_rect();
                ocr_r.x += slide_x;
                let ocr_hover = self.hover == Some(HoverTarget::InkToTextBtn);
                if ocr_hover {
                    painter.fill_rounded_rect(ocr_r, 15.0, t.btn_hover);
                }
                painter.draw_text("Aa", ocr_r, 12.0, true, TextAlign::Center, t.text_primary);
                if ocr_hover {
                    tooltip = Some((
                        ocr_r.y + ocr_r.h * 0.5,
                        self.lang
                            .tr("Convertir escritura a texto", "Handwriting to text")
                            .to_string(),
                    ));
                }
            } else if panel_tool == Tool::Shapes {
                // Toggle Auto-ajuste de formas 1:1 / 45° (solo ícono)
                let mut fr = self.toggle_auto_shape_rect();
                fr.x += slide_x;
                let fr_hover = self.hover == Some(HoverTarget::ToggleAutoShapeSnap);
                if self.auto_shape_snap_enabled {
                    painter.fill_rounded_rect(fr, 15.0, t.btn_active);
                } else if fr_hover {
                    painter.fill_rounded_rect(fr, 15.0, t.btn_hover);
                }
                draw_snap_shape_icon(
                    painter,
                    fr,
                    if self.auto_shape_snap_enabled { Color::from_hex(0xFFFFFF) } else { t.text_muted },
                );
                if fr_hover {
                    let st = if self.auto_shape_snap_enabled { "ON" } else { "OFF" };
                    tooltip = Some((fr.y + fr.h * 0.5, format!("Auto-ajuste 1:1 / 45° ({st})")));
                }
            }

            // Tooltip flotante al hacer hover sobre cualquier ícono del panel izquierdo
            if let Some((ty, text)) = tooltip {
                let tip_w = (text.chars().count() as f32 * 6.8 + 22.0).clamp(76.0, 230.0);
                let tip_rect = Rect {
                    x: p.x + p.w + 10.0,
                    y: ty - 14.0,
                    w: tip_w,
                    h: 28.0,
                };
                draw_soft_shadow(painter, tip_rect, 8.0, t.is_dark);
                painter.fill_rounded_rect(tip_rect, 8.0, t.pill_bg);
                painter.stroke_rounded_rect(tip_rect, 8.0, t.border, 1.0);
                painter.draw_text(&text, tip_rect, 11.5, false, TextAlign::Center, t.text_primary);
            }
        }

        // 4. Panel lateral DERECHO de colores con animación simétrica de entrada y salida
        if self.show_right_colors() || self.right_anim > 0.01 {
            let ease = ease_out_cubic(self.right_anim);
            let slide_x = 68.0 * (1.0 - ease);
            let mut dock = self.right_color_dock_rect();
            dock.x += slide_x;
            draw_soft_shadow(painter, dock, 23.0, t.is_dark);
            painter.fill_rounded_rect(dock, 23.0, t.pill_bg);
            painter.stroke_rounded_rect(dock, 23.0, t.border, 1.0);

            for (i, &hex) in self.preset_colors.iter().enumerate() {
                let (mut cx, cy) = self.color_center(i);
                cx += slide_x;
                let is_active = self.active_color_hex == hex;
                let is_hover = self.hover == Some(HoverTarget::Color(i))
                    || self.hover == Some(HoverTarget::ColorDelete(i));
                if is_active {
                    painter.stroke_circle(cx, cy, 13.0, t.accent, 2.0);
                } else if is_hover {
                    painter.stroke_circle(cx, cy, 13.0, t.separator, 1.5);
                }
                painter.fill_circle(cx, cy, 9.5, Color::from_hex(hex));

                // Mini botón '×' en hover (o clic derecho) para eliminar colores (excepto el 1.° base)
                if i > 0 && is_hover {
                    let mut dr = self.color_delete_rect(i);
                    dr.x += slide_x;
                    painter.fill_circle(
                        dr.x + dr.w * 0.5,
                        dr.y + dr.h * 0.5,
                        6.5,
                        Color::from_hex(0xEF4444),
                    );
                    painter.draw_text("×", dr, 9.5, true, TextAlign::Center, Color::from_hex(0xFFFFFF));
                }
            }

            // Botón '+' al final para abrir el selector HSV flotante
            let (mut ccx, ccy) = self.custom_color_center();
            ccx += slide_x;
            if self.color_picker.open {
                painter.stroke_circle(ccx, ccy, 13.0, t.accent, 2.0);
            } else if self.hover == Some(HoverTarget::CustomColorBtn) {
                painter.stroke_circle(ccx, ccy, 13.0, t.separator, 1.5);
            }
            painter.fill_circle(ccx, ccy, 9.5, t.btn_hover);
            painter.draw_text(
                "+",
                Rect { x: ccx - 9.0, y: ccy - 10.0, w: 18.0, h: 19.0 },
                14.0,
                true,
                TextAlign::Center,
                t.text_primary,
            );
        }

        // 5. Ventana flotante del selector de color HSV con animación de entrada
        let picker_slide = 22.0 * (1.0 - ease_out_cubic(self.picker_anim));
        self.color_picker.draw(painter, w, h, t, picker_slide);

        // 5.5 Barra flotante discreta de sugerencias ortográficas (solo mientras editás texto con errores)
        if let Some(first_err) = self.spell_errors.first()
            && !first_err.suggestions.is_empty()
        {
            let sb = self.spell_bar_rect();
            draw_soft_shadow(painter, sb, 17.0, t.is_dark);
            painter.fill_rounded_rect(sb, 17.0, t.pill_bg);
            painter.stroke_rounded_rect(sb, 17.0, t.border, 1.0);

            let word_lbl = format!("{} →", truncate_ellipsis(&first_err.word, 12));
            painter.draw_text(
                &word_lbl,
                Rect { x: sb.x + 12.0, y: sb.y, w: 108.0, h: sb.h },
                11.5,
                true,
                TextAlign::Left,
                Color::from_hex(0xEF4444),
            );
            for (i, sugg) in first_err.suggestions.iter().take(3).enumerate() {
                let sr = self.spell_suggestion_rect(i);
                let is_h = self.hover == Some(HoverTarget::SpellSuggestion(i));
                painter.fill_rounded_rect(sr, 12.0, if is_h { t.btn_active } else { t.card_bg });
                painter.stroke_rounded_rect(sr, 12.0, t.border, 1.0);
                let s_lbl = truncate_ellipsis(sugg, 11);
                painter.draw_text(
                    &s_lbl,
                    sr,
                    11.5,
                    is_h,
                    TextAlign::Center,
                    if is_h { Color::from_hex(0xFFFFFF) } else { t.text_primary },
                );
            }
        }

        // 6. Sombra sutil en la píldora inferior de navegación
        if let Some(tab) = tab {
            let nav = self.nav_pill_rect();
            draw_soft_shadow(painter, nav, 19.0, t.is_dark);
            painter.fill_rounded_rect(nav, 19.0, t.pill_bg);
            painter.stroke_rounded_rect(nav, 19.0, t.border, 1.0);

            let prev_r = self.nav_prev_rect();
            if self.hover == Some(HoverTarget::PrevPage) {
                painter.fill_rounded_rect(prev_r, 14.0, t.btn_hover);
            }
            painter.draw_text("◀", prev_r, 11.0, false, TextAlign::Center, t.text_primary);

            let page_label = format!("{} / {}", tab.current_page + 1, tab.layout.page_count());
            painter.draw_text(
                &page_label,
                Rect {
                    x: nav.x + 38.0,
                    y: nav.y,
                    w: 92.0,
                    h: nav.h,
                },
                12.5,
                true,
                TextAlign::Center,
                t.text_primary,
            );

            let next_r = self.nav_next_rect();
            if self.hover == Some(HoverTarget::NextPage) {
                painter.fill_rounded_rect(next_r, 14.0, t.btn_hover);
            }
            painter.draw_text("▶", next_r, 11.0, false, TextAlign::Center, t.text_primary);

            painter.fill_rounded_rect(
                Rect { x: nav.x + 168.0, y: nav.y + 9.0, w: 1.0, h: 20.0 },
                0.0,
                t.separator,
            );

            let zout_r = self.nav_zoom_out_rect();
            if self.hover == Some(HoverTarget::ZoomOut) {
                painter.fill_rounded_rect(zout_r, 14.0, t.btn_hover);
            }
            painter.draw_text("−", zout_r, 14.0, true, TextAlign::Center, t.text_primary);

            let zoom_label = format!("{}%", (tab.zoom * 100.0).round() as i32);
            painter.draw_text(
                &zoom_label,
                Rect {
                    x: nav.x + 206.0,
                    y: nav.y,
                    w: 54.0,
                    h: nav.h,
                },
                12.5,
                false,
                TextAlign::Center,
                t.text_muted,
            );

            let zin_r = self.nav_zoom_in_rect();
            if self.hover == Some(HoverTarget::ZoomIn) {
                painter.fill_rounded_rect(zin_r, 14.0, t.btn_hover);
            }
            painter.draw_text("+", zin_r, 14.0, true, TextAlign::Center, t.text_primary);

            painter.fill_rounded_rect(
                Rect { x: nav.x + 295.0, y: nav.y + 9.0, w: 1.0, h: 20.0 },
                0.0,
                t.separator,
            );

            let fw_r = self.nav_fit_width_rect();
            if self.hover == Some(HoverTarget::FitWidth) {
                painter.fill_rounded_rect(fw_r, 14.0, t.btn_hover);
            }
            painter.draw_text(
                self.lang.tr("Ancho", "Width"),
                fw_r,
                11.5,
                false,
                TextAlign::Center,
                t.text_primary,
            );

            let fh_r = self.nav_fit_height_rect();
            if self.hover == Some(HoverTarget::FitHeight) {
                painter.fill_rounded_rect(fh_r, 14.0, t.btn_hover);
            }
            painter.draw_text(
                self.lang.tr("Alto", "Height"),
                fh_r,
                11.5,
                false,
                TextAlign::Center,
                t.text_primary,
            );
        }
    }

    /// Vista limpia de pantalla completa (Modo Presentación — `F11` / `Esc`).
    fn draw_presentation_view(&self, painter: &Painter, tab_idx: usize) {
        let Some(tab) = self.tabs.get(tab_idx) else {
            return;
        };
        let t = self.theme;
        let (page, src_w, src_h) = self.presentation_page_rect(tab);

        if let Some(doc) = &tab.pdf {
            painter.draw_pdf_page(doc.native(), tab.current_page, page);
        } else {
            painter.fill_rounded_rect(page, 6.0, paper_bg_color(tab.page_paper));
            draw_page_template(
                painter,
                page,
                src_w,
                src_h,
                tab.page_template,
                tab.page_paper,
            );
        }

        let rev = tab.current_rev;
        tab.ink
            .draw_page(painter, tab.current_page, page, src_w, src_h, rev);
        tab.shapes
            .draw_page(painter, tab.current_page, page, src_w, src_h, rev);
        tab.text_boxes
            .draw_page(painter, tab.current_page, page, src_w, src_h, t.accent, rev);

        // Barra discreta inferior de presentación
        let bar = self.present_bar_rect();
        draw_soft_shadow(painter, bar, 18.0, true);
        painter.fill_rounded_rect(bar, 18.0, Color::from_hex_alpha(0x1E1E26, 0.92));
        painter.stroke_rounded_rect(bar, 18.0, Color::from_hex(0x363646), 1.0);

        let prev_r = self.present_prev_rect();
        if self.hover == Some(HoverTarget::PrevPage) {
            painter.fill_rounded_rect(prev_r, 14.0, Color::from_hex(0x323240));
        }
        painter.draw_text("◀", prev_r, 11.0, false, TextAlign::Center, Color::from_hex(0xF4F4F5));

        let label = format!("{} / {}", tab.current_page + 1, tab.layout.page_count());
        painter.draw_text(
            &label,
            Rect { x: bar.x + 38.0, y: bar.y, w: 68.0, h: bar.h },
            12.0,
            true,
            TextAlign::Center,
            Color::from_hex(0xF4F4F5),
        );

        let next_r = self.present_next_rect();
        if self.hover == Some(HoverTarget::NextPage) {
            painter.fill_rounded_rect(next_r, 14.0, Color::from_hex(0x323240));
        }
        painter.draw_text("▶", next_r, 11.0, false, TextAlign::Center, Color::from_hex(0xF4F4F5));

        let pen_r = self.present_pen_rect();
        let pen_on = self.active_tool == Tool::Pen;
        if pen_on {
            painter.fill_rounded_rect(pen_r, 14.0, t.btn_active);
        } else if self.hover == Some(HoverTarget::PresentPenToggle) {
            painter.fill_rounded_rect(pen_r, 14.0, Color::from_hex(0x323240));
        }
        painter.draw_text("Lápiz", pen_r, 11.5, pen_on, TextAlign::Center, Color::from_hex(0xF4F4F5));

        let eraser_r = self.present_eraser_rect();
        let eraser_on = self.active_tool == Tool::Eraser;
        if eraser_on {
            painter.fill_rounded_rect(eraser_r, 14.0, t.btn_active);
        } else if self.hover == Some(HoverTarget::PresentEraserToggle) {
            painter.fill_rounded_rect(eraser_r, 14.0, Color::from_hex(0x323240));
        }
        painter.draw_text(
            "Borrador",
            eraser_r,
            11.5,
            eraser_on,
            TextAlign::Center,
            Color::from_hex(0xF4F4F5),
        );

        let exit_r = self.present_exit_rect();
        if self.hover == Some(HoverTarget::PresentExit) {
            painter.fill_rounded_rect(exit_r, 14.0, Color::from_hex(0xEF4444));
        }
        painter.draw_text("Salir", exit_r, 11.5, false, TextAlign::Center, Color::from_hex(0xF4F4F5));
    }

    fn draw_home_view(&self, painter: &Painter, _w: f32) {
        let t = self.theme;
        let ox = self.home_origin_x();

        // Encabezado del Menú de Inicio
        painter.draw_text(
            "GraphitePDF",
            Rect { x: ox, y: 74.0, w: 700.0, h: 36.0 },
            26.0,
            true,
            TextAlign::Left,
            t.text_primary,
        );
        painter.draw_text(
            self.lang.tr(
                "Arrastrá cuadernos o carpetas para organizar · clic derecho o ✎ para renombrar",
                "Drag notebooks or folders to organize · right-click or ✎ to rename",
            ),
            Rect { x: ox, y: 112.0, w: 700.0, h: 22.0 },
            13.0,
            false,
            TextAlign::Left,
            t.text_muted,
        );

        // Tarjeta: Nuevo cuaderno
        let new_card = self.home_new_card();
        draw_soft_shadow(painter, new_card, 12.0, t.is_dark);
        let new_bg = if self.hover == Some(HoverTarget::HomeNewNotebook) {
            t.btn_hover
        } else {
            t.card_bg
        };
        painter.fill_rounded_rect(new_card, 12.0, new_bg);
        painter.stroke_rounded_rect(new_card, 12.0, t.accent, 1.5);
        draw_home_icon(
            painter,
            0,
            Rect { x: new_card.x + 14.0, y: new_card.y + 16.0, w: 22.0, h: 24.0 },
            t.accent,
        );
        let l = self.lang;
        painter.draw_text(
            l.tr("Nuevo cuaderno", "New notebook"),
            Rect { x: new_card.x + 42.0, y: new_card.y + 16.0, w: new_card.w - 54.0, h: 24.0 },
            14.5,
            true,
            TextAlign::Left,
            t.text_primary,
        );
        let new_sub = if let Some(fname) = self.selected_folder_name() {
            format!("{}: {}", l.tr("En", "In"), truncate_ellipsis(&fname, 20))
        } else {
            l.tr("Hoja A4 en nueva pestaña", "A4 sheet in new tab").to_string()
        };
        painter.draw_text(
            &new_sub,
            Rect { x: new_card.x + 14.0, y: new_card.y + 48.0, w: new_card.w - 28.0, h: 22.0 },
            11.5,
            false,
            TextAlign::Left,
            if self.selected_folder.is_some() { t.accent } else { t.text_muted },
        );

        // Tarjeta: Abrir PDF
        let pdf_card = self.home_pdf_card();
        draw_soft_shadow(painter, pdf_card, 12.0, t.is_dark);
        let pdf_bg = if self.hover == Some(HoverTarget::HomeOpenPdf) {
            t.btn_hover
        } else {
            t.card_bg
        };
        painter.fill_rounded_rect(pdf_card, 12.0, pdf_bg);
        painter.stroke_rounded_rect(pdf_card, 12.0, t.border, 1.0);
        draw_home_icon(
            painter,
            1,
            Rect { x: pdf_card.x + 14.0, y: pdf_card.y + 16.0, w: 22.0, h: 24.0 },
            t.text_primary,
        );
        painter.draw_text(
            l.tr("Abrir PDF", "Open PDF"),
            Rect { x: pdf_card.x + 42.0, y: pdf_card.y + 16.0, w: pdf_card.w - 54.0, h: 24.0 },
            14.5,
            true,
            TextAlign::Left,
            t.text_primary,
        );
        painter.draw_text(
            l.tr("Vincular PDF para anotar", "Link PDF to annotate"),
            Rect { x: pdf_card.x + 14.0, y: pdf_card.y + 48.0, w: pdf_card.w - 28.0, h: 22.0 },
            11.5,
            false,
            TextAlign::Left,
            t.text_muted,
        );

        // Dos cuadrados verticales lado a lado: Importar (izq) y Exportar (der)
        let imp_card = self.home_import_card();
        draw_soft_shadow(painter, imp_card, 12.0, t.is_dark);
        let imp_bg = if self.hover == Some(HoverTarget::HomeImportNotebooks) {
            t.btn_hover
        } else {
            t.card_bg
        };
        painter.fill_rounded_rect(imp_card, 12.0, imp_bg);
        painter.stroke_rounded_rect(imp_card, 12.0, t.border, 1.0);
        draw_import_icon(
            painter,
            Rect { x: imp_card.x, y: imp_card.y + 14.0, w: imp_card.w, h: 30.0 },
            t.text_primary,
        );
        painter.draw_text(
            l.tr("Importar", "Import"),
            Rect { x: imp_card.x + 6.0, y: imp_card.y + 48.0, w: imp_card.w - 12.0, h: 24.0 },
            13.0,
            true,
            TextAlign::Center,
            t.text_primary,
        );

        let exp_card = self.home_export_card();
        draw_soft_shadow(painter, exp_card, 12.0, t.is_dark);
        let exp_bg = if self.hover == Some(HoverTarget::HomeExportNotebooks) {
            t.btn_hover
        } else {
            t.card_bg
        };
        painter.fill_rounded_rect(exp_card, 12.0, exp_bg);
        painter.stroke_rounded_rect(exp_card, 12.0, t.border, 1.0);
        draw_export_icon(
            painter,
            Rect { x: exp_card.x, y: exp_card.y + 14.0, w: exp_card.w, h: 30.0 },
            t.text_primary,
        );
        painter.draw_text(
            l.tr("Exportar", "Export"),
            Rect { x: exp_card.x + 6.0, y: exp_card.y + 48.0, w: exp_card.w - 12.0, h: 24.0 },
            13.0,
            true,
            TextAlign::Center,
            t.text_primary,
        );

        // --- Columna izquierda: Árbol expandible de carpetas ---
        painter.draw_text(
            l.tr("Carpetas", "Folders"),
            Rect { x: ox, y: 262.0, w: 184.0, h: 22.0 },
            13.0,
            true,
            TextAlign::Left,
            t.text_muted,
        );

        let is_dragging = self.home_drag.as_ref().is_some_and(|d| d.dragging);
        let all_r = self.home_folder_all_rect();
        let in_root = self.selected_folder.is_none();
        let all_drop = is_dragging && self.hover == Some(HoverTarget::HomeFolderAll);
        if in_root {
            painter.fill_rounded_rect(all_r, 8.0, t.btn_active);
        } else if all_drop || self.hover == Some(HoverTarget::HomeFolderAll) {
            painter.fill_rounded_rect(all_r, 8.0, t.btn_hover);
        }
        if all_drop {
            painter.stroke_rounded_rect(all_r, 8.0, t.accent, 2.0);
        }
        painter.draw_text(
            l.tr("Todos los archivos", "All files"),
            Rect { x: all_r.x + 12.0, y: all_r.y, w: all_r.w - 20.0, h: all_r.h },
            12.5,
            in_root || all_drop,
            TextAlign::Left,
            if in_root { Color::from_hex(0xFFFFFF) } else { t.text_primary },
        );

        let dragged_folder_id = match &self.home_drag {
            Some(d) if d.dragging => match d.source {
                DragSource::Folder(fid) => Some(fid),
                _ => None,
            },
            _ => None,
        };
        let tree = self.visible_folder_tree();
        for (slot, (folder, depth, has_children)) in tree.iter().enumerate() {
            let fr = self.home_tree_row_rect(slot);
            let is_sel = self.selected_folder == Some(folder.id);
            let row_hover = matches!(
                self.hover,
                Some(HoverTarget::HomeFolder(id))
                    | Some(HoverTarget::HomeFolderExpand(id))
                    | Some(HoverTarget::HomeFolderRename(id))
                    | Some(HoverTarget::HomeFolderDelete(id))
                    if id == folder.id
            );
            let is_drop = is_dragging
                && dragged_folder_id != Some(folder.id)
                && self.hover == Some(HoverTarget::HomeFolder(folder.id));

            if is_sel {
                painter.fill_rounded_rect(fr, 7.0, t.btn_active);
            } else if is_drop || row_hover {
                painter.fill_rounded_rect(fr, 7.0, t.btn_hover);
            }
            if is_drop {
                painter.stroke_rounded_rect(fr, 7.0, t.accent, 2.0);
            }

            let indent = (*depth as f32) * 12.0;
            let fg = if is_sel {
                Color::from_hex(0xFFFFFF)
            } else {
                t.text_primary
            };
            if *has_children {
                let arrow = if self.expanded_folders.contains(&folder.id) {
                    "▾"
                } else {
                    "▸"
                };
                painter.draw_text(
                    arrow,
                    Rect { x: fr.x + 4.0 + indent, y: fr.y, w: 16.0, h: fr.h },
                    11.5,
                    false,
                    TextAlign::Center,
                    if is_sel { Color::from_hex(0xFFFFFF) } else { t.text_muted },
                );
            }

            let name_x = fr.x + 20.0 + indent;
            let right_pad = if row_hover { 46.0 } else { 8.0 };
            let max_c = (((fr.x + fr.w - right_pad - name_x) / 6.8).floor() as usize).max(5);
            let label = truncate_ellipsis(&folder.name, max_c);
            painter.draw_text(
                &label,
                Rect {
                    x: name_x,
                    y: fr.y,
                    w: (fr.x + fr.w - right_pad - name_x).max(20.0),
                    h: fr.h,
                },
                12.5,
                is_sel || is_drop,
                TextAlign::Left,
                fg,
            );

            // Mini íconos ✎ (renombrar) y × (eliminar) visibles en hover (ideal para lápiz)
            if row_hover && !is_dragging {
                let ren_r = Rect { x: fr.x + fr.w - 44.0, y: fr.y + 4.0, w: 20.0, h: 20.0 };
                let del_r = Rect { x: fr.x + fr.w - 22.0, y: fr.y + 4.0, w: 20.0, h: 20.0 };
                if self.hover == Some(HoverTarget::HomeFolderRename(folder.id)) {
                    painter.fill_rounded_rect(ren_r, 5.0, t.pill_bg);
                }
                painter.draw_text("✎", ren_r, 11.5, false, TextAlign::Center, fg);
                if self.hover == Some(HoverTarget::HomeFolderDelete(folder.id)) {
                    painter.fill_rounded_rect(del_r, 5.0, Color::from_hex(0xEF4444));
                    painter.draw_text("×", del_r, 13.0, true, TextAlign::Center, Color::from_hex(0xFFFFFF));
                } else {
                    painter.draw_text("×", del_r, 13.0, false, TextAlign::Center, fg);
                }
            }
        }

        let nf_r = self.home_new_folder_rect();
        if self.creating_folder {
            painter.fill_rounded_rect(nf_r, 8.0, t.strip_bg);
            painter.stroke_rounded_rect(nf_r, 8.0, t.accent, 1.5);
            let display = format!("{}|", self.new_folder_name);
            painter.draw_text(
                &display,
                Rect { x: nf_r.x + 10.0, y: nf_r.y, w: nf_r.w - 16.0, h: nf_r.h },
                12.0,
                false,
                TextAlign::Left,
                t.text_primary,
            );
        } else {
            if self.hover == Some(HoverTarget::HomeNewFolderBtn) {
                painter.fill_rounded_rect(nf_r, 8.0, t.btn_hover);
            } else {
                painter.stroke_rounded_rect(nf_r, 8.0, t.border, 1.0);
            }
            let new_f_label = if self.selected_folder.is_some() {
                l.tr("+ Nueva subcarpeta", "+ New subfolder")
            } else {
                l.tr("+ Nueva carpeta", "+ New folder")
            };
            painter.draw_text(
                new_f_label,
                nf_r,
                12.0,
                false,
                TextAlign::Center,
                t.text_muted,
            );
        }

        // --- Columna derecha: en raíz muestra Abiertos/Recientes; dentro de una carpeta muestra vista tipo Drive ---
        let rx = ox + 208.0;
        let visible_tabs = self.visible_home_tab_indices();
        let rec_y = self.home_recents_start_y();

        if let Some(folder_name) = self.selected_folder_name() {
            // Vista tipo Google Drive dentro de la carpeta (sin títulos "Abiertos ahora" ni "Recientes")
            let header = truncate_ellipsis(&folder_name, 38);
            painter.draw_text(
                &header,
                Rect { x: rx, y: 260.0, w: 400.0, h: 24.0 },
                14.5,
                true,
                TextAlign::Left,
                t.text_primary,
            );
            let back_r = self.home_folder_back_rect();
            let back_drop = is_dragging && self.hover == Some(HoverTarget::HomeFolderBackBtn);
            if back_drop || self.hover == Some(HoverTarget::HomeFolderBackBtn) {
                painter.fill_rounded_rect(back_r, 7.0, t.btn_hover);
            } else {
                painter.fill_rounded_rect(back_r, 7.0, t.card_bg);
            }
            painter.stroke_rounded_rect(
                back_r,
                7.0,
                if back_drop { t.accent } else { t.border },
                if back_drop { 2.0 } else { 1.0 },
            );
            painter.draw_text("← Volver", back_r, 11.5, false, TextAlign::Center, t.text_primary);

            let subs = self.direct_subfolders();
            for (slot, sub) in subs.iter().enumerate() {
                let sr = self.home_subfolder_card(slot);
                let sub_hover = matches!(
                    self.hover,
                    Some(HoverTarget::HomeSubfolderCard(id))
                        | Some(HoverTarget::HomeFolderRename(id))
                        | Some(HoverTarget::HomeFolderDelete(id))
                        if id == sub.id
                );
                let sub_drop = is_dragging
                    && dragged_folder_id != Some(sub.id)
                    && self.hover == Some(HoverTarget::HomeSubfolderCard(sub.id));
                painter.fill_rounded_rect(
                    sr,
                    9.0,
                    if sub_drop || sub_hover { t.btn_hover } else { t.card_bg },
                );
                painter.stroke_rounded_rect(
                    sr,
                    9.0,
                    if sub_drop { t.accent } else { t.border },
                    if sub_drop { 2.0 } else { 1.0 },
                );
                let label = format!("📁  {}", truncate_ellipsis(&sub.name, 38));
                painter.draw_text(
                    &label,
                    Rect { x: sr.x + 14.0, y: sr.y, w: sr.w - 84.0, h: sr.h },
                    13.0,
                    true,
                    TextAlign::Left,
                    t.text_primary,
                );
                if sub_hover && !is_dragging {
                    let ren_r = Rect { x: sr.x + sr.w - 58.0, y: sr.y + 7.0, w: 24.0, h: 24.0 };
                    let del_r = Rect { x: sr.x + sr.w - 30.0, y: sr.y + 7.0, w: 24.0, h: 24.0 };
                    if self.hover == Some(HoverTarget::HomeFolderRename(sub.id)) {
                        painter.fill_rounded_rect(ren_r, 6.0, t.pill_bg);
                    }
                    painter.draw_text("✎", ren_r, 12.5, false, TextAlign::Center, t.text_primary);
                    if self.hover == Some(HoverTarget::HomeFolderDelete(sub.id)) {
                        painter.fill_rounded_rect(del_r, 6.0, Color::from_hex(0xEF4444));
                        painter.draw_text("×", del_r, 14.0, true, TextAlign::Center, Color::from_hex(0xFFFFFF));
                    } else {
                        painter.draw_text("×", del_r, 14.0, false, TextAlign::Center, t.text_muted);
                    }
                }
            }

            for (slot, &tab_idx) in visible_tabs.iter().enumerate() {
                let tab = &self.tabs[tab_idx];
                let r = self.home_tab_card(slot);
                let row_hover = self.hover == Some(HoverTarget::HomeTabCard(tab_idx))
                    || self.hover == Some(HoverTarget::HomeTabRename(tab_idx));
                painter.fill_rounded_rect(r, 9.0, if row_hover { t.btn_hover } else { t.card_bg });
                painter.stroke_rounded_rect(r, 9.0, t.border, 1.0);
                let title = truncate_ellipsis(&tab.title, 40);
                painter.draw_text(
                    &title,
                    Rect { x: r.x + 14.0, y: r.y, w: r.w - 134.0, h: r.h },
                    13.0,
                    true,
                    TextAlign::Left,
                    t.text_primary,
                );
                if row_hover && !is_dragging {
                    let ren_r = Rect { x: r.x + r.w - 114.0, y: r.y + 7.0, w: 24.0, h: 24.0 };
                    if self.hover == Some(HoverTarget::HomeTabRename(tab_idx)) {
                        painter.fill_rounded_rect(ren_r, 6.0, t.pill_bg);
                    }
                    painter.draw_text("✎", ren_r, 12.5, false, TextAlign::Center, t.text_primary);
                }
                painter.draw_text(
                    "Abierto →",
                    Rect { x: r.x + r.w - 86.0, y: r.y, w: 74.0, h: r.h },
                    11.5,
                    false,
                    TextAlign::Center,
                    t.accent,
                );
            }

            for (i, entry) in self.recents.iter().take(6).enumerate() {
                let r = self.home_recent_card(i);
                let row_hover = self.hover == Some(HoverTarget::HomeRecentCard(i))
                    || self.hover == Some(HoverTarget::HomeRecentRename(i));
                painter.fill_rounded_rect(r, 9.0, if row_hover { t.btn_hover } else { t.card_bg });
                painter.stroke_rounded_rect(r, 9.0, t.border, 1.0);
                let title = truncate_ellipsis(&entry.title, 40);
                painter.draw_text(
                    &title,
                    Rect { x: r.x + 14.0, y: r.y, w: r.w - 134.0, h: r.h },
                    13.0,
                    false,
                    TextAlign::Left,
                    t.text_primary,
                );
                if row_hover && !is_dragging {
                    let ren_r = Rect { x: r.x + r.w - 114.0, y: r.y + 7.0, w: 24.0, h: 24.0 };
                    if self.hover == Some(HoverTarget::HomeRecentRename(i)) {
                        painter.fill_rounded_rect(ren_r, 6.0, t.pill_bg);
                    }
                    painter.draw_text("✎", ren_r, 12.5, false, TextAlign::Center, t.text_primary);
                }
                let badge = if entry.kind == "pdf" { "PDF" } else { ".notebook" };
                painter.draw_text(
                    badge,
                    Rect { x: r.x + r.w - 88.0, y: r.y, w: 76.0, h: r.h },
                    11.5,
                    true,
                    TextAlign::Center,
                    t.text_muted,
                );
            }

            if subs.is_empty() && visible_tabs.is_empty() && self.recents.is_empty() {
                painter.draw_text(
                    "Esta carpeta está vacía. Creá un cuaderno o arrastrá archivos acá.",
                    Rect { x: rx, y: 298.0, w: 492.0, h: 28.0 },
                    12.5,
                    false,
                    TextAlign::Left,
                    t.text_muted,
                );
            }
        } else {
            // Vista raíz ("Todos los archivos"): Abiertos ahora + Recientes
            painter.draw_text(
                l.tr("Abiertos ahora", "Open now"),
                Rect { x: rx, y: 262.0, w: 492.0, h: 22.0 },
                13.0,
                true,
                TextAlign::Left,
                t.text_muted,
            );

            if visible_tabs.is_empty() {
                painter.draw_text(
                    "No hay pestañas abiertas.",
                    Rect { x: rx, y: 292.0, w: 492.0, h: 32.0 },
                    12.5,
                    false,
                    TextAlign::Left,
                    t.text_muted,
                );
            } else {
                for (slot, &tab_idx) in visible_tabs.iter().enumerate() {
                    let tab = &self.tabs[tab_idx];
                    let r = self.home_tab_card(slot);
                    let row_hover = self.hover == Some(HoverTarget::HomeTabCard(tab_idx))
                        || self.hover == Some(HoverTarget::HomeTabRename(tab_idx));
                    painter.fill_rounded_rect(r, 9.0, if row_hover { t.btn_hover } else { t.card_bg });
                    painter.stroke_rounded_rect(r, 9.0, t.border, 1.0);
                    let title = truncate_ellipsis(&tab.title, 40);
                    painter.draw_text(
                        &title,
                        Rect { x: r.x + 14.0, y: r.y, w: r.w - 134.0, h: r.h },
                        13.0,
                        true,
                        TextAlign::Left,
                        t.text_primary,
                    );
                    if row_hover && !is_dragging {
                        let ren_r = Rect { x: r.x + r.w - 114.0, y: r.y + 7.0, w: 24.0, h: 24.0 };
                        if self.hover == Some(HoverTarget::HomeTabRename(tab_idx)) {
                            painter.fill_rounded_rect(ren_r, 6.0, t.pill_bg);
                        }
                        painter.draw_text("✎", ren_r, 12.5, false, TextAlign::Center, t.text_primary);
                    }
                    painter.draw_text(
                        "Volver →",
                        Rect { x: r.x + r.w - 86.0, y: r.y, w: 74.0, h: r.h },
                        12.0,
                        false,
                        TextAlign::Center,
                        t.accent,
                    );
                }
            }

            painter.draw_text(
                l.tr("Recientes", "Recent"),
                Rect { x: rx, y: rec_y - 28.0, w: 492.0, h: 22.0 },
                13.0,
                true,
                TextAlign::Left,
                t.text_muted,
            );

            if self.recents.is_empty() {
                painter.draw_text(
                    "Los PDFs y .notebook que abras o guardes aparecerán acá.",
                    Rect { x: rx, y: rec_y, w: 492.0, h: 28.0 },
                    12.5,
                    false,
                    TextAlign::Left,
                    t.text_muted,
                );
            } else {
                for (i, entry) in self.recents.iter().take(6).enumerate() {
                    let r = self.home_recent_card(i);
                    let row_hover = self.hover == Some(HoverTarget::HomeRecentCard(i))
                        || self.hover == Some(HoverTarget::HomeRecentRename(i));
                    painter.fill_rounded_rect(r, 9.0, if row_hover { t.btn_hover } else { t.card_bg });
                    painter.stroke_rounded_rect(r, 9.0, t.border, 1.0);
                    let title = truncate_ellipsis(&entry.title, 40);
                    painter.draw_text(
                        &title,
                        Rect { x: r.x + 14.0, y: r.y, w: r.w - 134.0, h: r.h },
                        13.0,
                        false,
                        TextAlign::Left,
                        t.text_primary,
                    );
                    if row_hover && !is_dragging {
                        let ren_r = Rect { x: r.x + r.w - 114.0, y: r.y + 7.0, w: 24.0, h: 24.0 };
                        if self.hover == Some(HoverTarget::HomeRecentRename(i)) {
                            painter.fill_rounded_rect(ren_r, 6.0, t.pill_bg);
                        }
                        painter.draw_text("✎", ren_r, 12.5, false, TextAlign::Center, t.text_primary);
                    }
                    let badge = if entry.kind == "pdf" { "PDF" } else { ".notebook" };
                    painter.draw_text(
                        badge,
                        Rect { x: r.x + r.w - 88.0, y: r.y, w: 76.0, h: r.h },
                        11.5,
                        true,
                        TextAlign::Center,
                        t.text_muted,
                    );
                }
            }
        }

        if let Some(hint) = &self.status_hint {
            let left_bottom = nf_r.y + nf_r.h;
            let right_bottom = rec_y + (self.recents.len().min(6).max(1) as f32) * 44.0;
            let hint_y = left_bottom.max(right_bottom) + 18.0;
            painter.draw_text(
                hint,
                Rect {
                    x: ox,
                    y: hint_y,
                    w: 700.0,
                    h: 24.0,
                },
                12.5,
                false,
                TextAlign::Left,
                t.accent,
            );
        }

        // Tarjeta fantasma flotante mientras arrastrás un cuaderno o PDF hacia una carpeta
        if let Some(drag) = &self.home_drag
            && drag.dragging
        {
            let ghost = Rect {
                x: drag.curr_x + 14.0,
                y: drag.curr_y - 16.0,
                w: 186.0,
                h: 32.0,
            };
            draw_soft_shadow(painter, ghost, 10.0, t.is_dark);
            painter.fill_rounded_rect(ghost, 10.0, t.pill_bg);
            painter.stroke_rounded_rect(ghost, 10.0, t.accent, 1.5);
            let label = truncate_ellipsis(&drag.label, 22);
            painter.draw_text(
                &label,
                Rect { x: ghost.x + 12.0, y: ghost.y, w: ghost.w - 20.0, h: ghost.h },
                12.0,
                true,
                TextAlign::Left,
                t.text_primary,
            );
        }
    }
}

/// Trunca un texto con puntos suspensivos `…` cuando supera `max_chars` (equivalente a `text-overflow: ellipsis`).
fn truncate_ellipsis(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars || max_chars < 3 {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

/// Dibuja la plantilla de hoja (Lisa, Rayada o Cuadriculada) escalada en coordenadas de página.
fn draw_page_template(
    painter: &Painter,
    rect: Rect,
    src_w: f32,
    src_h: f32,
    template: PageTemplate,
    paper: PagePaper,
) {
    if template == PageTemplate::Blank || src_w <= 0.0 || src_h <= 0.0 {
        return;
    }

    let sx = rect.w / src_w;
    let sy = rect.h / src_h;
    let line_col = paper_line_color(paper);

    match template {
        PageTemplate::Blank => {}
        PageTemplate::Ruled => {
            let margin_x = 24.0 * sx;
            let mut py = 64.0;
            while py <= src_h - 32.0 {
                let y = rect.y + py * sy;
                painter.draw_line_round(
                    rect.x + margin_x,
                    y,
                    rect.x + rect.w - margin_x,
                    y,
                    1.0,
                    line_col,
                );
                py += 28.0;
            }
        }
        PageTemplate::Grid => {
            let step = 24.0;
            let mut px = step;
            while px <= src_w - step * 0.5 {
                let x = rect.x + px * sx;
                painter.draw_line_round(x, rect.y + 8.0, x, rect.y + rect.h - 8.0, 1.0, line_col);
                px += step;
            }
            let mut py = step;
            while py <= src_h - step * 0.5 {
                let y = rect.y + py * sy;
                painter.draw_line_round(rect.x + 8.0, y, rect.x + rect.w - 8.0, y, 1.0, line_col);
                py += step;
            }
        }
    }
}

