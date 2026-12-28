use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use canvas::{PenStyle, ShapeKind, Xform};
use graphite_core::{
    DocViewState, ExportItem, FolderEntry, LibraryStore, PagePaper, PageTemplate, RecentEntry,
    SaveJob, SaveWorker,
};
use pdf::{Document as PdfDocument, PdfInfo, SearchHit};
use platform::{
    Color, CursorKind, Key, Modifiers, MouseEvent, Painter, PointerEvent, PointerKind,
    PointerPhase, PointerResult, Rect, SpellError, TextAlign, WindowCommand,
};

use crate::{
    color_picker::{ColorPickerAction, ColorPickerModal, MAX_PRESETS, PickerPart},
    export_modal::{ExportModal, ExportModalAction},
    i18n::Lang,
    icons::{
        draw_export_icon, draw_home_icon, draw_import_icon, draw_page_design_icon,
        draw_page_shadow, draw_pen_style_icon, draw_redo_icon, draw_scribble_icon, draw_shape_icon,
        draw_snap_shape_icon, draw_soft_shadow, draw_straighten_icon, draw_theme_icon,
        draw_tool_icon, draw_undo_icon, draw_icon, draw_icon_sized, Icon,
    },
    notebook::{ClipboardContent, NotebookTab, Selection},
    template_modal::{TemplateModal, TemplateModalAction, paper_bg_color, paper_dot_color, paper_line_color},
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

/// Qué elemento está bajo el cursor (solo repintamos si cambia).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    WinMinimize,
    WinMaximize,
    WinClose,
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
    PasteBtn,
    CaptureBtn,
    Color(usize),
    ColorDelete(usize),
    CustomColorBtn,
    Picker(PickerPart),
    PenStyleOption(PenStyle),
    ShapeOption(ShapeKind),
    WidthPreset(usize),
    WidthDec,
    WidthInc,
    WidthSave,
    ToggleAutoStraighten,
    ToggleScribbleErase,
    ToggleStabilizer,
    ToggleAutoShapeSnap,
    SpellSuggestion(usize),
    PrevPage,
    NextPage,
    ZoomOut,
    ZoomIn,
    FitWidth,
    FitHeight,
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
    SidebarToggle,
    SidebarTab(SideTab),
    SidebarThumb(u32),
    SidebarOutline(usize),
    SidebarSearchBox,
    SidebarSearchHit(usize),
    PageAct(PageAction),
    PagesToggle,
    PagesPanel,
    PagesThumb(u32),
    PagesAdd,
    PageLabel,
    TextBold,
    TextUnderline,
    TextStrikethrough,
    TextSizeUp,
    TextSizeDown,
    EraserMode(bool),
    ShapeFillToggle,
    ShapeDashToggle,
    Sel(SelAction),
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

/// Qué está haciendo el arrastre dentro del gestor de páginas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageDragMode {
    /// Todavía puede ser un clic.
    Pending,
    /// El dedo desplaza la grilla.
    Scroll,
    Reorder,
}

/// Puntero apoyado en el gestor de páginas (`from` = miniatura de origen, si hay).
#[derive(Debug, Clone, Copy)]
struct PageDrag {
    from: Option<u32>,
    start: (f32, f32),
    cur: (f32, f32),
    since: Instant,
    mode: PageDragMode,
}

/// Gotero activo: el color se lee de lo dibujado en la ventana.
#[derive(Debug, Clone, Copy, Default)]
struct Eyedropper {
    pos: Option<(f32, f32)>,
    pressed: bool,
    /// Se soltó el puntero: el próximo cuadro toma el color.
    pick: bool,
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

/// Gesto en curso con la herramienta de selección (lazo).
#[derive(Debug, Clone)]
enum SelectGesture {
    /// Dibujando el lazo (puntos en unidades de página).
    Lasso { page_id: u32, points: Vec<(f32, f32)> },
    /// Moviendo la selección; la revisión se crea con el primer movimiento real.
    Move { last: (f32, f32), rev: Option<u64>, tap_edit_text: Option<u64> },
    /// Escalando proporcionalmente desde el tirador inferior derecho (ancla = esquina opuesta).
    Scale { anchor: (f32, f32), start_diag: f32, last_scale: f32, rev: Option<u64> },
    /// Cambiando solo el ancho desde el tirador derecho.
    ScaleWidth { anchor_x: f32, anchor_y: f32, start_w: f32, last_scale: f32, rev: Option<u64> },
    /// Cambiando solo el alto desde el tirador inferior.
    ScaleHeight { anchor_x: f32, anchor_y: f32, start_h: f32, last_scale: f32, rev: Option<u64> },
    /// Rotando alrededor del centro de la selección (Shift ajusta cada 15°).
    Rotate { center: (f32, f32), start_angle: f32, applied_angle: f32, rev: Option<u64> },
    /// Moviendo libremente un extremo `(x1, y1)` o `(x2, y2)` de una línea/flecha (cambia ángulo y longitud).
    LineEndpoint { uid: u64, end_is_p2: bool, rev: Option<u64> },
}

/// Posiciones en unidades de página de los tiradores de una selección rectangular.
#[derive(Debug, Clone, Copy)]
struct SelectionHandles {
    bounds: Rect,
    corner: (f32, f32),
    right_mid: (f32, f32),
    bottom_mid: (f32, f32),
    rotate: (f32, f32),
}

/// Pestaña del panel lateral de páginas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SideTab {
    Pages,
    Outline,
    Search,
}

/// Acciones sobre la página actual (panel de páginas).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageAction {
    Insert,
    Duplicate,
    Delete,
    MoveUp,
    MoveDown,
    Template,
}

/// Acciones rápidas sobre la selección.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelAction {
    Copy,
    Cut,
    Paste,
    Duplicate,
    Delete,
}

/// Campo de texto de la interfaz que recibe el teclado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextFocus {
    Search,
    GoToPage,
    ExportRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportRange {
    All,
    Current,
    Custom,
}

/// Recorte rectangular en curso sobre una página PDF.
#[derive(Debug, Clone, Copy)]
struct CaptureDrag {
    page_id: u32,
    source_page: u32,
    start: (f32, f32),
    end: (f32, f32),
}

/// Diálogo de exportación a PDF (rango de páginas y modo impresión).
#[derive(Debug, Clone)]
struct PdfExportDialog {
    range: ExportRange,
    custom: String,
    print_friendly: bool,
}

/// Resultados de tareas en segundo plano.
enum BgResult {
    PdfHash { tab_key: u64, hash: Option<String> },
    PdfInfo { tab_key: u64, info: Result<PdfInfo, String> },
    Exported(Result<PathBuf, String>),
}

/// Altura de la barra de título moderna superior (logo + nombre + minimizar/maximizar/cerrar).
/// Tinta base sobre hojas oscuras y sobre PDFs u hojas claras.
const INK_ON_DARK: u32 = 0xF4F4F5;
const INK_ON_LIGHT: u32 = 0x18181B;

fn base_ink_for(on_pdf: bool, paper: PagePaper) -> u32 {
    if on_pdf || paper == PagePaper::Light { INK_ON_LIGHT } else { INK_ON_DARK }
}

const TITLE_H: f32 = 34.0;
/// Ancho de cada botón de control de ventana (estilo Windows 11).
const CAPTION_BTN_W: f32 = 46.0;
/// Margen alrededor de un control en el que un toque con el dedo todavía lo activa.
const TOUCH_MARGIN: f32 = 10.0;
/// Ancho de la zona para cerrar una pestaña con el dedo.
const TOUCH_CLOSE_W: f32 = 40.0;

/// Muestra de color; si se confunde con el fondo de la isla lleva un borde fino.
fn draw_swatch(painter: &Painter, cx: f32, cy: f32, radius: f32, color: Color, t: Theme) {
    painter.fill_circle(cx, cy, radius, color);
    let luma = |c: Color| 0.299 * c.r + 0.587 * c.g + 0.114 * c.b;
    if (luma(color) - luma(t.pill_bg)).abs() < 0.12 {
        painter.stroke_circle(cx, cy, radius, t.text_muted, 1.0);
    }
}

/// Puntos alrededor de `(x, y)`, de más cerca a más lejos.
fn touch_probes(x: f32, y: f32) -> impl Iterator<Item = (f32, f32)> {
    [0.35_f32, 0.7, 1.0].into_iter().flat_map(move |k| {
        (0..8).map(move |i| {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            (x + a.cos() * TOUCH_MARGIN * k, y + a.sin() * TOUCH_MARGIN * k)
        })
    })
}
/// Altura de la tira de pestañas debajo de la barra de título.
const STRIP_H: f32 = 40.0;
/// Altura total del encabezado superior (`TITLE_H + STRIP_H`).
const HEADER_H: f32 = TITLE_H + STRIP_H;

const ALL_PEN_STYLES: [PenStyle; 3] = [PenStyle::Pen, PenStyle::Brush, PenStyle::Highlighter];

const ALL_SHAPES: [ShapeKind; 6] = ShapeKind::ALL;

const SIDEBAR_W: f32 = 236.0;
/// Demora del guardado automático después del último cambio.
const AUTOSAVE_DELAY: Duration = Duration::from_millis(700);
const CARET_BLINK_MS: u64 = 530;
/// Medios ciclos que parpadea el cursor sin actividad: después queda fijo, como en el resto de
/// Windows, y la app puede quedarse en reposo. Tiene que ser par (termina visible).
const CARET_BLINK_PHASES: u64 = 10;
/// Pausa tras el último paso de zoom antes de rasterizar el PDF a la resolución nueva.
const ZOOM_SETTLE: Duration = Duration::from_millis(120);
/// Gestor de páginas de los cuadernos: columnas, celda, margen, encabezado y pie.
const PAGES_COLS: u32 = 4;
const PAGES_CELL_W: f32 = 118.0;
const PAGES_CELL_H: f32 = 160.0;
const PAGES_PAD: f32 = 14.0;
const PAGES_HEAD_H: f32 = 52.0;
const PAGES_FOOT_H: f32 = 54.0;
/// Con el dedo, mantener apoyado este tiempo antes de mover sirve para reordenar.
const PAGES_HOLD: Duration = Duration::from_millis(280);
/// Píxeles por lado que amplía la lupa del gotero.
const LOUPE_CELLS: u32 = 13;
const TOAST_DURATION: Duration = Duration::from_millis(4200);
/// Cantidad de recientes en la vista raíz del Inicio.
const HOME_RECENTS_ROOT: usize = 6;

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
    last_aux_tool: Tool,
    last_aux_items: Vec<HoverTarget>,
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
    /// Hay un dedo apoyado: las zonas de toque se agrandan (el dibujo no cambia).
    touching: bool,
    /// Ya se explicó en esta sesión el borrado por tachado.
    scribble_hint_shown: bool,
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
    /// Selección de la herramienta Selector (pestaña activa).
    selection: Option<Selection>,
    select_gesture: Option<SelectGesture>,
    /// Portapapeles interno de anotaciones (se comparte entre pestañas).
    clipboard: ClipboardContent,
    internal_clip_seq: u32,
    capture_mode: bool,
    capture_drag: Option<CaptureDrag>,
    /// Herramienta temporal activada por un botón físico del lápiz durante el gesto en curso.
    pen_override_tool: Option<Tool>,
    /// Página (id) en la que se está seleccionando texto arrastrando.
    text_drag_page: Option<u32>,
    /// Borrador parcial (corta trazos) en vez de borrar trazos completos.
    partial_eraser: bool,
    shape_fill: bool,
    shape_dashed: bool,
    text_bold: bool,
    text_underline: bool,
    text_strikethrough: bool,
    text_size: f32,
    sidebar_open: bool,
    side_tab: SideTab,
    sidebar_scroll: f32,
    search_query: String,
    search_hits: Vec<SearchHit>,
    search_index: usize,
    goto_text: String,
    text_focus: Option<TextFocus>,
    export_dialog: Option<PdfExportDialog>,
    exporting: bool,
    home_scroll: f32,
    caret_epoch: Instant,
    /// Si el cursor de texto estaba encendido en el último cuadro dibujado.
    caret_shown: bool,
    window_focused: bool,
    window_minimized: bool,
    zoomed_at: Option<Instant>,
    /// Rueda acumulada en Modo Presentación (los touchpads mandan muchos pasos chicos).
    present_wheel: i32,
    status_until: Option<Instant>,
    saver: SaveWorker,
    bg_tx: mpsc::Sender<BgResult>,
    bg_rx: mpsc::Receiver<BgResult>,
    touch_points: Vec<(u32, f32, f32)>,
    touch_tap_start: Option<Instant>,
    touch_down_pos: Option<(f32, f32)>,
    touch_max_fingers: usize,
    touch_moved_far: bool,
    touch_forwarded_pointer: Option<u32>,
    last_click: Option<(Instant, HoverTarget)>,
    left_anim: f32,
    aux_anim: f32,
    right_anim: f32,
    picker_anim: f32,
    eyedropper: Option<Eyedropper>,
    /// Gestor de páginas (solo cuadernos).
    pages_open: bool,
    pages_anim: f32,
    pages_scroll: f32,
    page_drag: Option<PageDrag>,
    next_notebook_num: usize,
    tab_scroll_start: usize,
    pending_open_paths: Vec<PathBuf>,
    pdf_cache_prune_needed: bool,
    status_hint: Option<String>,
    hover: Option<HoverTarget>,
    last_width: f32,
    last_height: f32,
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
}

impl UiState {
    pub fn new() -> Self {
        let library = LibraryStore::open_default();
        let pref = |key: &str| library.as_ref().and_then(|l| l.get_pref(key));
        let lang = pref("ui_lang")
            .and_then(|c| Lang::from_code(&c))
            .unwrap_or_else(|| {
                if platform::system_prefers_spanish() {
                    Lang::Es
                } else {
                    Lang::En
                }
            });
        platform::set_dialog_language_spanish(lang == Lang::Es);
        let prefer_dark = pref("ui_theme")
            .map(|v| v != "light")
            .unwrap_or_else(platform::system_prefers_dark_theme);
        let theme = if prefer_dark { Theme::dark() } else { Theme::light() };
        let base_ink = base_ink_for(
            false,
            pref("default_page_paper")
                .and_then(|v| v.parse::<u8>().ok())
                .map(PagePaper::from_u8)
                .unwrap_or_default(),
        );

        // Preferencias de herramientas guardadas
        let preset_colors = pref("tool_colors")
            .map(|v| {
                v.split(',')
                    .filter_map(|c| u32::from_str_radix(c.trim(), 16).ok())
                    .filter(|c| *c <= 0xFFFFFF)
                    .collect::<Vec<u32>>()
            })
            .filter(|v| !v.is_empty())
            .map(|mut v| {
                v[0] = base_ink;
                v.truncate(12);
                v
            })
            .unwrap_or_else(|| vec![base_ink, 0x3B82F6, 0xEF4444, 0x22C55E, 0xF59E0B]);
        let stroke_widths = pref("tool_widths")
            .map(|v| {
                v.split(',')
                    .filter_map(|w| w.trim().parse::<f32>().ok())
                    .filter(|w| (0.5..=16.0).contains(w))
                    .collect::<Vec<f32>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![1.5, 2.8, 4.8, 7.5]);
        let active_stroke_width = pref("tool_width")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|w| (0.5..=16.0).contains(w))
            .unwrap_or(2.8);
        let active_color_hex = pref("tool_color")
            .and_then(|v| u32::from_str_radix(&v, 16).ok())
            .filter(|c| preset_colors.contains(c))
            .unwrap_or(base_ink);
        let active_pen_style = pref("tool_pen_style")
            .and_then(|v| v.parse::<u8>().ok())
            .map(PenStyle::from_u8)
            .unwrap_or(PenStyle::Pen);
        let active_shape = pref("tool_shape")
            .and_then(|v| v.parse::<u8>().ok())
            .map(ShapeKind::from_u8)
            .unwrap_or(ShapeKind::Arrow);
        let flag = |key: &str, default: bool| pref(key).map(|v| v == "1").unwrap_or(default);

        let default_template = pref("default_page_template")
            .and_then(|v| v.parse::<u8>().ok())
            .map(PageTemplate::from_u8)
            .unwrap_or_default();
        let default_paper = pref("default_page_paper")
            .and_then(|v| v.parse::<u8>().ok())
            .map(PagePaper::from_u8)
            .unwrap_or_default();
        if let Some(lib) = &library {
            // Quita de recientes los archivos que ya no existen
            lib.remove_missing_recents();
        }
        let folders = library.as_ref().map(|l| l.list_folders()).unwrap_or_default();
        let recents = library
            .as_ref()
            .map(|l| l.list_recents(None, Some(HOME_RECENTS_ROOT)))
            .unwrap_or_default();

        let partial_eraser = flag("tool_partial_eraser", false);
        let shape_fill = flag("tool_shape_fill", false);
        let shape_dashed = flag("tool_shape_dashed", false);
        let text_bold = flag("tool_text_bold", false);
        let text_underline = flag("tool_text_underline", false);
        let text_strikethrough = flag("tool_text_strikethrough", false);
        let sidebar_open = flag("ui_sidebar", false);
        let auto_straighten_enabled = flag("tool_auto_straighten", true);
        let scribble_erase_enabled = flag("tool_scribble_erase", true);
        let stabilizer_enabled = flag("tool_stabilizer", true);
        let auto_shape_snap_enabled = flag("tool_shape_snap", true);
        let text_size = pref("tool_text_size")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| (8.0..=96.0).contains(v))
            .unwrap_or(16.0);

        let (bg_tx, bg_rx) = mpsc::channel();
        let library_missing = library.is_none();
        let mut ui = Self {
            theme,
            lang,
            screen: Screen::Home,
            presentation_mode: false,
            tabs: Vec::new(),
            default_template,
            default_paper,
            active_tool: Tool::Pen,
            last_left_tool: Tool::Pen,
            last_aux_tool: Tool::Select,
            last_aux_items: Vec::new(),
            active_pen_style,
            active_shape,
            stroke_widths,
            active_stroke_width,
            auto_straighten_enabled,
            scribble_erase_enabled,
            stabilizer_enabled,
            auto_shape_snap_enabled,
            spell_errors: Vec::new(),
            preset_colors,
            active_color_hex,
            touching: false,
            scribble_hint_shown: false,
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
            selection: None,
            select_gesture: None,
            clipboard: ClipboardContent::default(),
            internal_clip_seq: 0,
            capture_mode: false,
            capture_drag: None,
            pen_override_tool: None,
            text_drag_page: None,
            partial_eraser,
            shape_fill,
            shape_dashed,
            text_bold,
            text_underline,
            text_strikethrough,
            text_size,
            sidebar_open,
            side_tab: SideTab::Pages,
            sidebar_scroll: 0.0,
            search_query: String::new(),
            search_hits: Vec::new(),
            search_index: 0,
            goto_text: String::new(),
            text_focus: None,
            export_dialog: None,
            exporting: false,
            home_scroll: 0.0,
            caret_epoch: Instant::now(),
            caret_shown: false,
            window_focused: true,
            window_minimized: false,
            zoomed_at: None,
            present_wheel: 0,
            status_until: None,
            saver: SaveWorker::with_thread_setup(platform::set_current_thread_background, platform::wake_ui),
            bg_tx,
            bg_rx,
            touch_points: Vec::new(),
            touch_tap_start: None,
            touch_down_pos: None,
            touch_max_fingers: 0,
            touch_moved_far: false,
            touch_forwarded_pointer: None,
            last_click: None,
            left_anim: 1.0,
            aux_anim: 0.0,
            right_anim: 1.0,
            picker_anim: 0.0,
            eyedropper: None,
            pages_open: false,
            pages_anim: 0.0,
            pages_scroll: 0.0,
            page_drag: None,
            next_notebook_num: 1,
            tab_scroll_start: 0,
            pending_open_paths: Vec::new(),
            pdf_cache_prune_needed: false,
            status_hint: None,
            hover: None,
            last_width: 1280.0,
            last_height: 800.0,
        };
        if library_missing {
            ui.toast(ui.lang.tr(
                "No se pudo abrir la biblioteca: recientes y carpetas no se guardarán",
                "Could not open the library: recents and folders won't be saved",
            ));
        }
        ui
    }

    /// Muestra un aviso temporal en la parte inferior de la ventana.
    fn toast(&mut self, text: impl Into<String>) {
        self.status_hint = Some(text.into());
        self.status_until = Some(Instant::now() + TOAST_DURATION);
    }

    /// Dice qué hace una asistencia al cambiarla (con el dedo no hay texto emergente).
    fn toast_assist(&mut self, on: bool, name: &str, what: &str) {
        let text = if on {
            format!("{name}: {} · {what}", self.lang.tr("activado", "on"))
        } else {
            format!("{name}: {}", self.lang.tr("desactivado", "off"))
        };
        self.toast(text);
    }

    /// Guarda las preferencias de herramientas (se llama al cambiarlas).
    fn save_tool_prefs(&self) {
        let Some(lib) = &self.library else { return };
        let colors: Vec<String> = self.preset_colors.iter().map(|c| format!("{c:06X}")).collect();
        let widths: Vec<String> = self.stroke_widths.iter().map(|w| format!("{w:.1}")).collect();
        let b = |v: bool| if v { "1" } else { "0" }.to_string();
        // Todo junto y solo lo que cambió: una escritura a disco en vez de una por preferencia
        lib.set_prefs(&[
            ("tool_colors", colors.join(",")),
            ("tool_widths", widths.join(",")),
            ("tool_width", format!("{:.1}", self.active_stroke_width)),
            ("tool_color", format!("{:06X}", self.active_color_hex)),
            ("tool_pen_style", self.active_pen_style.to_u8().to_string()),
            ("tool_shape", self.active_shape.to_u8().to_string()),
            ("tool_auto_straighten", b(self.auto_straighten_enabled)),
            ("tool_scribble_erase", b(self.scribble_erase_enabled)),
            ("tool_stabilizer", b(self.stabilizer_enabled)),
            ("tool_shape_snap", b(self.auto_shape_snap_enabled)),
            ("tool_partial_eraser", b(self.partial_eraser)),
            ("tool_shape_fill", b(self.shape_fill)),
            ("tool_shape_dashed", b(self.shape_dashed)),
            ("tool_text_bold", b(self.text_bold)),
            ("tool_text_underline", b(self.text_underline)),
            ("tool_text_strikethrough", b(self.text_strikethrough)),
            ("tool_text_size", format!("{:.0}", self.text_size)),
            ("ui_sidebar", b(self.sidebar_open)),
        ]);
    }

    pub fn has_active_animation(&self) -> bool {
        let left_target = if self.show_left_panel() { 1.0 } else { 0.0 };
        let aux_target = if self.show_aux_panel() { 1.0 } else { 0.0 };
        let right_target = if self.show_right_colors() { 1.0 } else { 0.0 };
        let picker_target = if self.color_picker.open { 1.0 } else { 0.0 };
        let pages_target = if self.pages_visible() { 1.0 } else { 0.0 };
        (self.left_anim - left_target).abs() > 0.01
            || (self.aux_anim - aux_target).abs() > 0.01
            || (self.right_anim - right_target).abs() > 0.01
            || (self.picker_anim - picker_target).abs() > 0.01
            || (self.pages_anim - pages_target).abs() > 0.01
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
        let aux_visible = self.show_aux_panel();
        if aux_visible {
            self.last_aux_tool = self.active_tool;
            self.last_aux_items = self.aux_items_for(self.active_tool);
        }
        let aux_target = if aux_visible { 1.0 } else { 0.0 };
        let right_target = if self.show_right_colors() { 1.0 } else { 0.0 };
        let picker_target = if self.color_picker.open { 1.0 } else { 0.0 };
        let pages_target = if self.pages_visible() { 1.0 } else { 0.0 };
        advance(&mut self.left_anim, left_target);
        advance(&mut self.aux_anim, aux_target);
        advance(&mut self.right_anim, right_target);
        advance(&mut self.picker_anim, picker_target);
        advance(&mut self.pages_anim, pages_target);
        changed
    }

    /// El primer color es la tinta base: oscura sobre PDFs y hojas claras, clara sobre hojas oscuras.
    fn sync_base_ink(&mut self) {
        let Some(tab) = self.active_idx().and_then(|i| self.tabs.get(i)) else { return };
        let on_pdf = tab.pdf.is_some()
            && tab.page_info(tab.current_page).is_none_or(|p| p.source.is_some());
        let ink = base_ink_for(on_pdf, tab.page_paper);
        let Some(first) = self.preset_colors.first_mut() else { return };
        if *first != ink && matches!(*first, INK_ON_DARK | INK_ON_LIGHT) {
            if self.active_color_hex == *first {
                self.active_color_hex = ink;
            }
            *first = ink;
        }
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
                ShapeKind::Triangle => l.tr("Triángulo", "Triangle"),
                ShapeKind::DoubleArrow => l.tr("Doble flecha", "Double arrow"),
            },
        }
    }

    pub fn title_bar_height(&self) -> f32 {
        if self.presentation_mode { 0.0 } else { TITLE_H }
    }

    pub fn caption_buttons_width(&self) -> f32 {
        if self.presentation_mode { 0.0 } else { CAPTION_BTN_W * 3.0 }
    }

    fn win_minimize_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - CAPTION_BTN_W * 3.0).max(0.0),
            y: 0.0,
            w: CAPTION_BTN_W,
            h: TITLE_H,
        }
    }

    fn win_maximize_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - CAPTION_BTN_W * 2.0).max(0.0),
            y: 0.0,
            w: CAPTION_BTN_W,
            h: TITLE_H,
        }
    }

    fn win_close_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - CAPTION_BTN_W).max(0.0),
            y: 0.0,
            w: CAPTION_BTN_W,
            h: TITLE_H,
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

    /// Panel auxiliar para Texto (negrita/tamaño), Borrador (modo) y Selector (acciones).
    fn show_aux_panel(&self) -> bool {
        !self.presentation_mode
            && matches!(self.screen, Screen::Notebook(_))
            && match self.active_tool {
                Tool::Text | Tool::Eraser => true,
                Tool::Select => self.selection.is_some() || !self.clipboard.is_empty(),
                _ => false,
            }
    }

    fn aux_panel_tool(&self) -> Tool {
        if self.show_aux_panel() {
            self.active_tool
        } else {
            self.last_aux_tool
        }
    }

    fn aux_items_for(&self, tool: Tool) -> Vec<HoverTarget> {
        match tool {
            Tool::Text => vec![
                HoverTarget::TextBold,
                HoverTarget::TextUnderline,
                HoverTarget::TextStrikethrough,
                HoverTarget::TextSizeUp,
                HoverTarget::TextSizeDown,
            ],
            Tool::Eraser => vec![HoverTarget::EraserMode(false), HoverTarget::EraserMode(true)],
            Tool::Select => {
                let mut v = Vec::new();
                if self.selection.is_some() {
                    v.extend([
                        HoverTarget::Sel(SelAction::Copy),
                        HoverTarget::Sel(SelAction::Cut),
                        HoverTarget::Sel(SelAction::Duplicate),
                        HoverTarget::Sel(SelAction::Delete),
                    ]);
                }
                if !self.clipboard.is_empty() {
                    v.push(HoverTarget::Sel(SelAction::Paste));
                }
                v
            }
            _ => Vec::new(),
        }
    }

    fn aux_items(&self) -> Vec<HoverTarget> {
        if self.show_aux_panel() {
            self.aux_items_for(self.active_tool)
        } else {
            self.last_aux_items.clone()
        }
    }

    fn aux_panel_rect(&self) -> Rect {
        let tool = self.aux_panel_tool();
        let n = self.aux_items().len().max(1);
        let extra = if tool == Tool::Text { 22.0 } else { 0.0 };
        let h = 14.0 + n as f32 * 36.0 + extra;
        Rect {
            x: 16.0 + self.doc_x(),
            y: ((self.last_height - h) * 0.5).max(HEADER_H + 68.0),
            w: 48.0,
            h,
        }
    }

    fn aux_item_rect(&self, i: usize) -> Rect {
        let tool = self.aux_panel_tool();
        let p = self.aux_panel_rect();
        // En Texto, el tamaño se muestra entre A+ (índice 3) y A− (índice 4)
        let extra = if tool == Tool::Text && i >= 4 { 22.0 } else { 0.0 };
        Rect { x: p.x + 7.0, y: p.y + 8.0 + i as f32 * 36.0 + extra, w: 34.0, h: 32.0 }
    }

    fn selection_can_recolor(&self) -> bool {
        self.selection.as_ref().is_some_and(|sel| {
            !sel.strokes.is_empty() || !sel.shapes.is_empty() || !sel.texts.is_empty()
        })
    }

    fn show_right_colors(&self) -> bool {
        !self.presentation_mode
            && (matches!(self.active_tool, Tool::Pen | Tool::Shapes | Tool::Text)
                || (self.active_tool == Tool::Select && self.selection_can_recolor()))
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
        if self.presentation_mode {
            self.finish_active_text();
            self.selection = None;
            self.select_gesture = None;
        }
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
        // De la lista en memoria: Inicio lo pide varias veces por cuadro
        let fid = self.selected_folder?;
        self.folders.iter().find(|f| f.id == fid).cloned()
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

    // ───────────── documento activo y área de páginas ─────────────

    fn active_idx(&self) -> Option<usize> {
        match self.screen {
            Screen::Notebook(i) if i < self.tabs.len() => Some(i),
            _ => None,
        }
    }

    fn sidebar_visible(&self) -> bool {
        self.sidebar_open && !self.presentation_mode && self.active_tab_is_pdf()
    }

    /// Borde izquierdo del área de páginas (a la derecha del panel lateral si está abierto).
    fn doc_x(&self) -> f32 {
        if self.sidebar_visible() { SIDEBAR_W } else { 0.0 }
    }

    fn doc_w(&self) -> f32 {
        (self.last_width - self.doc_x()).max(200.0)
    }

    /// Páginas visibles con sus rectángulos ya en coordenadas de ventana.
    fn visible_pages(&self, tab: &NotebookTab) -> Vec<canvas::VisiblePage> {
        let (w, h) = (self.doc_w(), self.last_height);
        let (max_x, max_y) = tab.layout.max_scroll(w, h, tab.zoom);
        let sx = tab.scroll_x.clamp(-max_x, max_x);
        let sy = tab.scroll_y.clamp(0.0, max_y);
        let dx = self.doc_x();
        tab.layout
            .visible_pages(w, h, tab.zoom, sx, sy)
            .into_iter()
            .map(|mut v| {
                v.rect.x += dx;
                v
            })
            .collect()
    }

    /// Píxeles de pantalla por unidad de página (para umbrales del lápiz en píxeles).
    fn screen_scale(&self, tab: &NotebookTab) -> f32 {
        if self.presentation_mode {
            let (rect, src_w, _) = self.presentation_page_rect(tab);
            return rect.w / src_w.max(1.0);
        }
        tab.layout.scale(self.doc_w(), self.last_height, tab.zoom)
    }

    fn create_notebook(&mut self) {
        let num = self.next_notebook_num;
        self.next_notebook_num += 1;
        let title = format!("{} {num}", self.lang.tr("Cuaderno", "Notebook"));
        let mut tab = NotebookTab::blank(title, self.default_template, self.default_paper);
        tab.folder_id = self.selected_folder;
        self.push_tab(tab);
    }

    fn push_tab(&mut self, tab: NotebookTab) {
        self.tabs.push(tab);
        let new_idx = self.tabs.len() - 1;
        self.switch_to_tab(new_idx);
        self.ensure_tab_visible(new_idx);
    }

    /// Cambia de pestaña cerrando lo que quedaba a medio hacer en la anterior.
    fn switch_to_tab(&mut self, idx: usize) {
        if let Some(prev) = self.active_idx()
            && prev != idx
        {
            self.finish_active_text();
            self.remember_view_state(prev);
            if let Some(tab) = self.tabs.get(prev) {
                tab.ink.release_geometry();
            }
        }
        self.selection = None;
        self.select_gesture = None;
        self.touch_points.clear();
        self.touch_forwarded_pointer = None;
        self.touch_down_pos = None;
        self.capture_mode = false;
        self.capture_drag = None;
        self.search_hits.clear();
        self.screen = Screen::Notebook(idx);
        self.color_picker.open = false;
        self.eyedropper = None;
        self.pages_open = false;
        self.page_drag = None;
        self.hover = None;
        if self.sidebar_visible() && self.side_tab != SideTab::Pages {
            self.ensure_pdf_info(idx);
        }
    }

    fn refresh_library(&mut self) {
        if let Some(lib) = &self.library {
            self.folders = lib.list_folders();
            // En la raíz se muestran los últimos; dentro de una carpeta, todos (con scroll)
            let limit = if self.selected_folder.is_some() { None } else { Some(HOME_RECENTS_ROOT) };
            self.recents = lib.list_recents(self.selected_folder, limit);
        }
        self.home_scroll = self.home_scroll.min(self.home_max_scroll());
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

    /// Pestaña que ya tiene abierto ese archivo (cuaderno o PDF).
    fn find_open_tab(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|t| {
            t.file_path.as_deref().is_some_and(|p| graphite_core::same_path(p, path))
                || t.pdf.as_ref().is_some_and(|d| graphite_core::same_path(d.path(), path))
        })
    }

    /// Calcula en segundo plano solo el hash `blake3` del PDF (en streaming, 64 KB de RAM).
    fn spawn_pdf_hash(&self, tab_key: u64, path: PathBuf) {
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            platform::set_current_thread_background();
            let hash = graphite_core::hash_file_blake3(&path).ok();
            let _ = tx.send(BgResult::PdfHash { tab_key, hash });
            platform::wake_ui();
        });
    }

    /// Carga índice y texto buscable del PDF bajo demanda (solo al abrir Índice o Buscar).
    fn ensure_pdf_info(&mut self, idx: usize) {
        let Some(tab) = self.tabs.get_mut(idx) else { return };
        if tab.pdf_info.is_some() || tab.pdf_info_loading {
            return;
        }
        let Some(path) = tab.pdf.as_ref().map(|d| d.path().to_path_buf()) else { return };
        tab.pdf_info_loading = true;
        let tab_key = tab.key;
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            platform::set_current_thread_background();
            let info = pdf::read_pdf_info(&path);
            let _ = tx.send(BgResult::PdfInfo { tab_key, info });
            platform::wake_ui();
        });
    }

    fn open_pdf_path(&mut self, path: &Path) {
        if let Some(idx) = self.find_open_tab(path) {
            self.switch_to_tab(idx);
            return;
        }
        match PdfDocument::open(path) {
            Ok(doc) => {
                let title = doc.file_name();
                let existing_folder = self.library.as_ref().and_then(|l| l.folder_of_path(path));
                let target_folder = existing_folder.or(self.selected_folder);
                if let Some(lib) = &self.library {
                    lib.record_recent(path, &title, "pdf", target_folder);
                }
                let mut tab = NotebookTab::from_pdf(title, doc);
                tab.folder_id = target_folder;
                self.restore_view_state(&mut tab, path);
                let key = tab.key;
                self.push_tab(tab);
                self.spawn_pdf_hash(key, path.to_path_buf());
                self.refresh_library();
            }
            Err(err) => {
                self.toast(format!("{}: {err}", self.lang.tr("No se pudo abrir el PDF", "Could not open the PDF")));
            }
        }
    }

    fn open_documents_dialog(&mut self) {
        let paths = platform::pick_document_files();
        self.queue_open_paths(paths);
        self.process_pending_opens();
    }

    fn open_notebook_path(&mut self, path: &Path) {
        if let Some(idx) = self.find_open_tab(path) {
            self.switch_to_tab(idx);
            return;
        }
        if let Some(tab) = self.load_notebook_tab(path) {
            self.push_tab(tab);
        }
    }

    /// Lee un cuaderno del disco y arma su pestaña, sin agregarla todavía a la lista.
    fn load_notebook_tab(&mut self, path: &Path) -> Option<NotebookTab> {
        let (snap, state) = match graphite_core::load_notebook_with_state(path) {
            Ok(v) => v,
            Err(err) => {
                self.toast(format!("{}: {err}", self.lang.tr("No se pudo abrir el cuaderno", "Could not open the notebook")));
                return None;
            }
        };
        let existing_folder = self.library.as_ref().and_then(|l| l.folder_of_path(path));
        let target_folder = existing_folder.or(self.selected_folder);
        if let Some(lib) = &self.library {
            lib.record_recent(path, &snap.title, "notebook", target_folder);
        }
        let mut warnings = snap.load_warnings.clone();

        // Si el cuaderno tenía un PDF vinculado, lo reabrimos sin modificarlo
        let mut pdf_doc = None;
        if let Some(pdf_path_str) = &snap.pdf_path {
            match PdfDocument::open(Path::new(pdf_path_str)) {
                Ok(doc) => pdf_doc = Some(doc),
                Err(_) => warnings.push(format!(
                    "{}: {pdf_path_str}",
                    self.lang.tr("No se encontró el PDF vinculado", "Linked PDF not found")
                )),
            }
        }
        let pdf_path = pdf_doc.as_ref().map(|d| d.path().to_path_buf());
        let mut tab = NotebookTab::from_snapshot(snap, path.to_path_buf(), pdf_doc);
        tab.folder_id = target_folder;
        self.saver.seed_state(path, state);
        self.restore_view_state(&mut tab, path);
        if let Some(p) = pdf_path {
            // Se recalcula el hash para avisar si el PDF original cambió
            self.spawn_pdf_hash(tab.key, p);
        }
        if !warnings.is_empty() {
            self.toast(warnings.join(" · "));
        }
        self.refresh_library();
        Some(tab)
    }

    /// Vuelve a la página y zoom que tenía el documento la última vez.
    fn restore_view_state(&self, tab: &mut NotebookTab, path: &Path) {
        if let Some(st) = self.library.as_ref().and_then(|l| l.doc_state(path)) {
            tab.current_page = st.page.min(tab.page_count().saturating_sub(1));
            tab.zoom = st.zoom.clamp(0.3, 4.0);
            tab.scroll_y = st.scroll_y.max(0.0);
            tab.needs_fit_width = false;
        }
    }

    fn remember_view_state(&self, idx: usize) {
        let (Some(lib), Some(tab)) = (&self.library, self.tabs.get(idx)) else { return };
        let path = tab
            .file_path
            .clone()
            .or_else(|| tab.pdf.as_ref().map(|d| d.path().to_path_buf()));
        if let Some(p) = path {
            lib.set_doc_state(
                &p,
                DocViewState { page: tab.current_page, zoom: tab.zoom, scroll_y: tab.scroll_y },
            );
        }
    }

    // ───────────── exportación a PDF ─────────────

    fn export_current_pdf(&mut self) -> bool {
        if self.active_idx().is_none() {
            return false;
        }
        if self.exporting {
            self.toast(self.lang.tr("Ya hay una exportación en curso", "An export is already running"));
            return true;
        }
        self.finish_active_text();
        self.export_dialog = Some(PdfExportDialog {
            range: ExportRange::All,
            custom: String::new(),
            print_friendly: false,
        });
        self.text_focus = None;
        self.hover = None;
        true
    }

    /// Interpreta rangos como `1-3, 5, 8-` (1-based) y devuelve índices 0-based en orden.
    fn parse_page_range(text: &str, count: u32) -> Vec<u32> {
        let mut out = Vec::new();
        for part in text.split([',', ';']) {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (a, b) = match part.split_once('-') {
                Some((a, b)) => {
                    let a = a.trim().parse::<u32>().unwrap_or(1);
                    let b = if b.trim().is_empty() { count } else { b.trim().parse::<u32>().unwrap_or(0) };
                    (a, b)
                }
                None => match part.parse::<u32>() {
                    Ok(n) => (n, n),
                    Err(_) => continue,
                },
            };
            let (a, b) = (a.max(1), b.min(count));
            for p in a..=b {
                if !out.contains(&(p - 1)) {
                    out.push(p - 1);
                }
            }
        }
        out
    }

    fn run_pdf_export(&mut self) {
        let Some(dlg) = self.export_dialog.take() else { return };
        let Some(idx) = self.active_idx() else { return };
        let tab = &self.tabs[idx];
        let all = tab.pages().to_vec();
        let indices: Vec<u32> = match dlg.range {
            ExportRange::All => (0..all.len() as u32).collect(),
            ExportRange::Current => vec![tab.current_page.min((all.len() as u32).saturating_sub(1))],
            ExportRange::Custom => Self::parse_page_range(&dlg.custom, all.len() as u32),
        };
        if indices.is_empty() {
            self.export_dialog = Some(dlg);
            self.toast(self.lang.tr("El rango de páginas no es válido", "Invalid page range"));
            return;
        }
        let title = tab.title.clone();
        let Some(out_path) = platform::save_pdf_file(&title) else {
            return;
        };
        let snap = tab.to_snapshot();
        let options = pdf::ExportOptions {
            pages: indices.iter().filter_map(|&i| all.get(i as usize).copied()).collect(),
            print_friendly: dlg.print_friendly,
        };
        let tx = self.bg_tx.clone();
        self.exporting = true;
        self.toast(self.lang.tr("Exportando PDF…", "Exporting PDF…"));
        std::thread::spawn(move || {
            platform::set_current_thread_background();
            let result = pdf::export_notebook_to_pdf(&out_path, &snap, &options).map(|_| out_path);
            let _ = tx.send(BgResult::Exported(result));
            platform::wake_ui();
        });
    }

    // ───────────── guardado ─────────────

    /// Ruta donde se guarda la pestaña. Los cuadernos propios y los PDFs anotados se guardan solos
    /// en la carpeta interna; el PDF original nunca se modifica.
    fn ensure_save_path(&mut self, idx: usize) -> Option<PathBuf> {
        let tab = self.tabs.get(idx)?;
        if let Some(p) = &tab.file_path {
            return Some(p.clone());
        }
        if tab.pdf.is_some() && !tab.dirty && !tab.has_annotations() {
            return None;
        }
        let path = graphite_core::allocate_internal_notebook_path(&tab.title);
        let tab = &mut self.tabs[idx];
        tab.file_path = Some(path.clone());
        let title = tab.title.clone();
        let folder_id = tab.folder_id;
        let pdf_path = tab.pdf.as_ref().map(|d| d.path().to_path_buf());
        let hash = tab.pdf_hash.clone();
        if let Some(lib) = &self.library {
            lib.record_recent(&path, &title, "notebook", folder_id);
            if let (Some(h), Some(pp)) = (hash, pdf_path) {
                // Al volver a abrir este PDF se recuperan sus anotaciones
                lib.set_annotation_for_pdf(&h, &path, &pp);
            }
        }
        self.refresh_library();
        Some(path)
    }

    fn submit_save(&mut self, idx: usize) -> bool {
        let Some(path) = self.ensure_save_path(idx) else { return false };
        let tab = &mut self.tabs[idx];
        tab.autosave_due = None;
        self.saver.submit(SaveJob {
            key: tab.key,
            path,
            snapshot: tab.to_snapshot(),
            generation: tab.edit_gen,
            full: false,
        });
        true
    }

    /// Programa el guardado automático (agrupa ráfagas de cambios).
    fn schedule_autosave(&mut self, idx: usize) {
        if let Some(tab) = self.tabs.get_mut(idx)
            && tab.dirty
        {
            tab.autosave_due = Some(Instant::now() + AUTOSAVE_DELAY);
        }
    }

    fn autosave_tab(&mut self, idx: usize) {
        self.schedule_autosave(idx);
    }

    fn run_due_saves(&mut self, force: bool) {
        let now = Instant::now();
        for idx in 0..self.tabs.len() {
            let due = self.tabs[idx].autosave_due.is_some_and(|d| force || d <= now);
            if due && (force || !self.tab_busy(idx)) {
                self.submit_save(idx);
            }
        }
    }

    /// Hay algo a medio hacer (trazo, forma, texto, borrado, selección que se arrastra): se guarda
    /// recién cuando termina.
    fn tab_busy(&self, idx: usize) -> bool {
        let tab = &self.tabs[idx];
        tab.ink.is_drawing()
            || tab.shapes.is_drawing()
            || tab.text_boxes.is_editing()
            || tab.gesture_rev.is_some()
            || (self.select_gesture.is_some() && self.active_idx() == Some(idx))
    }

    /// Procesa resultados de guardados y tareas en segundo plano. Devuelve `true` si hay que repintar.
    fn poll_background(&mut self) -> bool {
        let mut changed = false;
        for out in self.saver.take_results() {
            let Some(tab) = self.tabs.iter_mut().find(|t| t.key == out.key) else { continue };
            match out.result {
                Ok(()) => {
                    if tab.edit_gen == out.generation {
                        tab.dirty = false;
                    }
                    tab.save_failed = false;
                }
                Err(err) => {
                    tab.save_failed = true;
                    let msg = format!("{}: {err}", self.lang.tr("Error al guardar", "Save error"));
                    self.status_hint = Some(msg);
                    self.status_until = Some(Instant::now() + TOAST_DURATION);
                }
            }
            changed = true;
        }
        while let Ok(res) = self.bg_rx.try_recv() {
            changed = true;
            match res {
                BgResult::PdfHash { tab_key, hash } => self.on_pdf_hash(tab_key, hash),
                BgResult::PdfInfo { tab_key, info } => {
                    if let Some(idx) = self.tabs.iter().position(|t| t.key == tab_key) {
                        self.tabs[idx].pdf_info_loading = false;
                        self.tabs[idx].pdf_info = Some(Arc::new(info.unwrap_or_default()));
                        if self.active_idx() == Some(idx)
                            && self.sidebar_visible()
                            && self.side_tab == SideTab::Search
                            && !self.search_query.trim().is_empty()
                            && self.search_hits.is_empty()
                        {
                            self.run_search();
                        }
                    }
                }
                BgResult::Exported(result) => {
                    self.exporting = false;
                    match result {
                        Ok(p) => self.toast(format!(
                            "{}: {}",
                            self.lang.tr("PDF exportado", "PDF exported"),
                            p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                        )),
                        Err(err) => self.toast(format!("{}: {err}", self.lang.tr("Error al exportar PDF", "PDF export error"))),
                    }
                }
            }
        }
        changed
    }

    fn on_pdf_hash(&mut self, tab_key: u64, hash: Option<String>) {
        let Some(idx) = self.tabs.iter().position(|t| t.key == tab_key) else { return };
        let Some(hash) = hash else { return };
        let previous = self.tabs[idx].pdf_hash.replace(hash.clone());
        let tab = &self.tabs[idx];
        if let Some(nb) = tab.file_path.clone() {
            // Mantiene el vínculo PDF → anotaciones al día
            if let (Some(lib), Some(pdf)) = (&self.library, &tab.pdf) {
                lib.set_annotation_for_pdf(&hash, &nb, pdf.path());
            }
            if previous.is_some_and(|p| p != hash) {
                self.toast(self.lang.tr(
                    "Aviso: el PDF original cambió desde la última vez",
                    "Warning: the original PDF changed since last time",
                ));
            }
            return;
        }
        // PDF recién abierto: si ya tenía anotaciones guardadas, las reabrimos en su lugar
        if tab.max_rev > 0 {
            return;
        }
        let Some(nb_path) = self.library.as_ref().and_then(|l| l.annotation_for_pdf(&hash)) else {
            return;
        };
        let pdf_path = tab.pdf.as_ref().map(|d| d.path().to_path_buf());
        let was_active = self.active_idx() == Some(idx);
        // Si el PDF se movió de lugar, actualizamos el vínculo del cuaderno antes de abrirlo
        if let Some(pp) = &pdf_path
            && graphite_core::read_notebook_pdf_link(&nb_path)
                .and_then(|(p, _)| p)
                .is_none_or(|p| !graphite_core::same_path(Path::new(&p), pp))
        {
            let _ = graphite_core::relink_notebook_pdf(&nb_path, pp);
        }
        if self.find_open_tab(&nb_path).is_some() {
            // El cuaderno ya estaba abierto en otra pestaña: alcanza con esa
            self.remove_tab_unchecked(idx);
            if was_active && let Some(open) = self.find_open_tab(&nb_path) {
                self.switch_to_tab(open);
            }
        } else {
            // Ocupa el lugar del PDF recién abierto; si no se puede leer, el PDF queda como estaba
            let Some(tab) = self.load_notebook_tab(&nb_path) else { return };
            self.tabs[idx] = tab;
            self.pdf_cache_prune_needed = true;
            if was_active {
                self.switch_to_tab(idx);
            }
        }
        self.toast(self.lang.tr(
            "Se reabrieron tus anotaciones de este PDF",
            "Your annotations for this PDF were restored",
        ));
    }

    fn save_current_notebook(&mut self) -> bool {
        let Some(idx) = self.active_idx() else {
            return false;
        };
        self.finish_active_text();
        let tab = &self.tabs[idx];
        if tab.file_path.is_none() && tab.pdf.is_some() {
            // PDF anotado: se elige dónde guardar el .notebook (el PDF original no se toca)
            let Some(chosen) = platform::save_notebook_file(&tab.title) else {
                return false;
            };
            self.tabs[idx].file_path = Some(chosen.clone());
            let title = self.tabs[idx].title.clone();
            let folder = self.tabs[idx].folder_id.or(self.selected_folder);
            self.tabs[idx].folder_id = folder;
            if let Some(lib) = &self.library {
                lib.record_recent(&chosen, &title, "notebook", folder);
                if let (Some(h), Some(pdf)) = (&self.tabs[idx].pdf_hash, &self.tabs[idx].pdf) {
                    lib.set_annotation_for_pdf(h, &chosen, pdf.path());
                }
            }
        }
        // Guardar no cambia el título de la pestaña
        self.tabs[idx].mark_changed();
        if self.submit_save(idx) {
            self.saver.flush();
            self.poll_background();
            if !self.tabs[idx].dirty {
                self.toast(self.lang.tr("Cuaderno guardado", "Notebook saved"));
            }
            self.refresh_library();
        }
        true
    }

    fn import_notebooks_dialog(&mut self) {
        let paths = platform::pick_import_notebooks();
        if paths.is_empty() {
            return;
        }
        let report = graphite_core::import_notebooks_from_paths(&paths, self.library.as_ref(), self.selected_folder);
        self.refresh_library();
        let mut msg = match report.count {
            0 => self.lang.tr("No se encontraron cuadernos para importar", "No notebooks found to import").to_string(),
            1 => self.lang.tr("1 cuaderno importado", "1 notebook imported").to_string(),
            n => format!("{n} {}", self.lang.tr("cuadernos importados", "notebooks imported")),
        };
        if !report.errors.is_empty() {
            msg.push_str(&format!(" · {} {}", report.errors.len(), self.lang.tr("con errores", "with errors")));
        }
        self.toast(msg);
    }

    fn open_export_modal(&mut self) {
        // Primero guardamos todo para exportar la versión más reciente
        self.finish_active_text();
        self.run_due_saves(true);
        for i in 0..self.tabs.len() {
            if self.tabs[i].dirty && self.tabs[i].file_path.is_some() {
                self.submit_save(i);
            }
        }
        self.saver.flush();
        self.poll_background();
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

    /// Llamado al intentar cerrar la ventana (`WM_CLOSE`).
    /// Guarda todo (cuadernos propios y PDFs anotados van a la carpeta interna) y espera a que termine.
    pub fn on_close_request(&mut self) -> bool {
        if self.wants_close {
            return true;
        }
        self.finish_active_text();
        if let Some(idx) = self.active_idx() {
            self.remember_view_state(idx);
        }
        self.save_tool_prefs();
        for i in 0..self.tabs.len() {
            if self.tabs[i].dirty {
                self.submit_save(i);
            }
        }
        self.saver.flush();
        self.poll_background();

        if !self.tabs.iter().any(|t| t.dirty) {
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
                    tab.mark_changed();
                    if let Some(p) = tab.file_path.clone()
                        && let Some(lib) = &self.library
                    {
                        lib.rename_recent(&p, &new_name);
                    }
                    self.submit_save(idx);
                    self.refresh_library();
                }
            }
            RenameTarget::Recent(path) => {
                if let Some(lib) = &self.library {
                    lib.rename_recent(&path, &new_name);
                }
                if let Some(idx) = self.find_open_tab(&path) {
                    self.tabs[idx].title = new_name.clone();
                    self.tabs[idx].mark_changed();
                    self.submit_save(idx);
                } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("notebook"))
                    && let Ok((mut snap, state)) = graphite_core::load_notebook_with_state(&path)
                {
                    snap.title = new_name.clone();
                    let _ = graphite_core::save_notebook_incremental(&path, &snap, Some(&state));
                }
                self.refresh_library();
            }
            RenameTarget::Folder(fid) => {
                let ok = self.library.as_ref().is_some_and(|lib| lib.rename_folder(fid, &new_name));
                if !ok {
                    self.toast(self.lang.tr(
                        "Ya existe una carpeta con ese nombre acá",
                        "A folder with that name already exists here",
                    ));
                }
                self.refresh_library();
            }
        }
    }

    fn remove_tab_unchecked(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.remember_view_state(idx);
        if self.active_idx() == Some(idx) {
            self.search_hits.clear();
        }
        let removed = self.tabs.remove(idx);
        if removed.pdf.is_some() {
            self.pdf_cache_prune_needed = true;
        }
        if let Some(path) = &removed.file_path {
            self.saver.forget(path);
        }
        self.selection = None;
        self.select_gesture = None;
        self.screen = match self.screen {
            Screen::Home => Screen::Home,
            Screen::Notebook(active) => {
                if self.tabs.is_empty() {
                    Screen::Home
                } else if active == idx {
                    Screen::Notebook(idx.saturating_sub(1).min(self.tabs.len() - 1))
                } else if active > idx {
                    Screen::Notebook(active - 1)
                } else {
                    Screen::Notebook(active)
                }
            }
        };
    }

    /// Guarda con diálogo (cuando no se pudo guardar solo) y cierra.
    fn save_with_dialog(&mut self, idx: usize) -> bool {
        let title = self.tabs[idx].title.clone();
        let Some(chosen) = platform::save_notebook_file(&title) else {
            return false;
        };
        self.tabs[idx].file_path = Some(chosen.clone());
        let target_folder = self.tabs[idx].folder_id.or(self.selected_folder);
        if let Some(lib) = &self.library {
            lib.record_recent(&chosen, &title, "notebook", target_folder);
        }
        self.submit_save(idx);
        self.saver.flush();
        self.poll_background();
        !self.tabs[idx].dirty
    }

    fn execute_close_save(&mut self, pending: PendingClose) {
        match pending {
            PendingClose::Tab(idx) => {
                if idx < self.tabs.len() && self.save_with_dialog(idx) {
                    self.refresh_library();
                    self.remove_tab_unchecked(idx);
                }
            }
            PendingClose::Window => {
                for idx in 0..self.tabs.len() {
                    if self.tabs[idx].dirty && !self.save_with_dialog(idx) {
                        return;
                    }
                }
                self.wants_close = true;
            }
        }
    }

    /// Convierte un punto de pantalla `(x, y)` a `(posición de página, x, y)` si cae sobre una página.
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
        for visible in self.visible_pages(tab) {
            if visible.rect.contains(x, y) {
                let (src_w, src_h) = tab.layout.page_size(visible.index);
                let px = (x - visible.rect.x) / visible.rect.w * src_w;
                let py = (y - visible.rect.y) / visible.rect.h * src_h;
                return Some((visible.index, px, py));
            }
        }
        None
    }

    /// Como `screen_to_page` pero sin exigir que el punto caiga dentro (para arrastres que salen de la hoja).
    fn screen_to_page_index(&self, tab_idx: usize, index: u32, x: f32, y: f32) -> Option<(f32, f32)> {
        let tab = self.tabs.get(tab_idx)?;
        let (src_w, src_h) = tab.layout.page_size(index);
        let rect = if self.presentation_mode {
            self.presentation_page_rect(tab).0
        } else {
            let (w, h) = (self.doc_w(), self.last_height);
            let (mx, my) = tab.layout.max_scroll(w, h, tab.zoom);
            let mut r = tab.layout.page_rect(
                index,
                w,
                h,
                tab.zoom,
                tab.scroll_x.clamp(-mx, mx),
                tab.scroll_y.clamp(0.0, my),
            )?;
            r.x += self.doc_x();
            r
        };
        Some(((x - rect.x) / rect.w * src_w, (y - rect.y) / rect.h * src_h))
    }

    fn is_over_ui(&self, _tab_idx: usize, x: f32, y: f32) -> bool {
        if self.pending_close.is_some()
            || self.rename_dialog.is_some()
            || self.template_modal.open
            || self.export_modal.open
            || self.export_dialog.is_some()
        {
            return true;
        }
        // Gotero y gestor de páginas: el primer toque sobre la hoja es para ellos, no dibuja
        if self.eyedropper.is_some() || self.pages_visible() {
            return true;
        }
        if self.presentation_mode {
            let margin = if self.touching { TOUCH_MARGIN } else { 0.0 };
            return self.present_bar_rect().inflate(margin).contains(x, y);
        }
        if y <= HEADER_H || self.pill_rect().contains(x, y) || self.nav_pill_rect().contains(x, y) {
            return true;
        }
        if self.sidebar_visible() && x < SIDEBAR_W {
            return true;
        }
        if self.show_left_panel() && self.left_panel_rect().contains(x, y) {
            return true;
        }
        if self.show_aux_panel() && self.aux_panel_rect().contains(x, y) {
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
        if let Some(idx) = self.active_idx()
            && let Some(text) = self.tabs[idx].text_boxes.active_text()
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
        if let Some(idx) = self.active_idx()
            && self.tabs[idx]
                .text_boxes
                .replace_active_range(first_err.start, first_err.len, replacement)
        {
            self.tabs[idx].mark_changed();
            self.refresh_spell_check();
            return true;
        }
        false
    }

    fn finish_active_text(&mut self) {
        self.spell_errors.clear();
        self.text_drag_page = None;
        if let Some(idx) = self.active_idx()
            && self.tabs[idx].finish_text_editing()
        {
            self.autosave_tab(idx);
        }
    }

    // ───────────── entrada de lápiz / mouse / táctil sobre las páginas ─────────────

    /// Procesa entrada de lápiz Windows Ink (con presión), gestos táctiles (1 dedo pan/tocar / 2 dedos pinch-zoom) o mouse.
    pub fn on_pointer(&mut self, event: PointerEvent) -> PointerResult {
        self.touching = event.kind == PointerKind::Touch && event.phase != PointerPhase::Up;
        let Some(tab_idx) = self.active_idx() else {
            self.touch_points.clear();
            self.touch_forwarded_pointer = None;
            self.touch_down_pos = None;
            return PointerResult::Ignored;
        };

        // Gestos táctiles nativos (PT_TOUCH): 1 dedo desplaza, 2 dedos pinch-to-zoom + pan,
        // tap rápido de 2 dedos = Deshacer, tap rápido de 3 dedos = Rehacer
        if event.kind == PointerKind::Touch {
            return self.on_touch(tab_idx, &event);
        }

        // Fuera de Modo Presentación, el clic derecho del mouse se maneja como acción de UI (no borrador)
        if !self.presentation_mode && event.kind == PointerKind::Mouse && event.is_eraser {
            return PointerResult::Ignored;
        }

        // Los campos de texto de la interfaz pierden el foco al tocar las páginas
        if event.phase == PointerPhase::Down {
            self.text_focus = None;
            self.pen_override_tool = if self.presentation_mode {
                Some(if event.is_eraser { Tool::Eraser } else { Tool::Pen })
            } else if event.is_eraser {
                Some(Tool::Eraser)
            } else if event.is_barrel {
                Some(Tool::Select)
            } else {
                None
            };
        }

        if !self.presentation_mode
            && self.capture_mode
            && self.active_tab_is_pdf()
            && self.pen_override_tool.is_none()
        {
            return self.pointer_capture(tab_idx, &event);
        }

        let override_tool = self.pen_override_tool;
        let tool = override_tool.unwrap_or(self.active_tool);
        let result = match tool {
            Tool::Select => self.pointer_select(tab_idx, &event),
            Tool::Text => self.pointer_text(tab_idx, &event),
            Tool::Eraser => self.pointer_eraser(tab_idx, &event),
            Tool::Pen | Tool::Shapes => self.pointer_draw(tab_idx, &event, tool),
        };
        if event.phase == PointerPhase::Down && result == PointerResult::Ignored {
            self.pen_override_tool = None;
        }
        if event.phase == PointerPhase::Up {
            self.pen_override_tool = None;
            // Si el 2.º botón del lápiz seleccionó algo, pasamos a Selector para ver el marco y mover/editar
            if override_tool == Some(Tool::Select)
                && self.selection.is_some()
                && self.active_tool != Tool::Select
            {
                let prev_right = self.show_right_colors();
                self.active_tool = Tool::Select;
                self.left_anim = 0.0;
                self.aux_anim = 0.0;
                if self.show_right_colors() && !prev_right {
                    self.right_anim = 0.0;
                }
            }
        }
        result
    }

    /// `true` si un toque táctil en `(x, y)` cae sobre un tirador, la selección activa,
    /// el cuadro de texto en edición o un elemento seleccionable de la página.
    fn touch_hits_select_target(&self, tab_idx: usize, x: f32, y: f32) -> bool {
        let tab = &self.tabs[tab_idx];
        let tol = 14.0 / self.screen_scale(tab).max(0.05);
        if let Some(sel) = &self.selection
            && let Some(sel_idx) = tab.index_of_page_id(sel.page_id)
            && let Some((spx, spy)) = self.screen_to_page_index(tab_idx, sel_idx, x, y)
        {
            if let Some((_, (x1, y1), (x2, y2))) = self.single_selected_line(tab, sel) {
                if (spx - x1).hypot(spy - y1) <= tol * 1.8 || (spx - x2).hypot(spy - y2) <= tol * 1.8 {
                    return true;
                }
            } else if let Some(h) = self.selection_handles(tab, sel)
                && ((spx - h.rotate.0).hypot(spy - h.rotate.1) <= tol * 1.8
                    || (spx - h.corner.0).hypot(spy - h.corner.1) <= tol * 1.6
                    || (spx - h.right_mid.0).hypot(spy - h.right_mid.1) <= tol * 1.6
                    || (spx - h.bottom_mid.0).hypot(spy - h.bottom_mid.1) <= tol * 1.6
                    || h.bounds.inflate(tol).contains(spx, spy))
            {
                return true;
            }
        }
        let Some((index, px, py)) = self.screen_to_page(tab_idx, x, y) else {
            return false;
        };
        let Some(page_id) = tab.page_id(index) else {
            return false;
        };
        if let Some(editing) = tab.text_boxes.editing_uid()
            && tab.text_boxes.hit_test(page_id, px, py, tab.current_rev) == Some(editing)
        {
            return true;
        }
        tab.select_at(page_id, px, py, tol).is_some()
    }

    /// Los dedos apoyados dejaron de valer (palma rechazada, gesto que se quedó Windows).
    pub fn on_touch_cancel(&mut self) -> bool {
        self.touching = false;
        self.touch_points.clear();
        self.touch_tap_start = None;
        self.touch_down_pos = None;
        self.touch_max_fingers = 0;
        self.touch_moved_far = false;
        if self.touch_forwarded_pointer.take().is_none() {
            return false;
        }
        self.capture_drag = None;
        // Lo que ya se movió queda donde está
        if self.select_gesture.take().is_some()
            && let Some(idx) = self.active_idx()
            && self.tabs[idx].dirty
        {
            self.autosave_tab(idx);
        }
        true
    }

    fn on_touch(&mut self, tab_idx: usize, event: &PointerEvent) -> PointerResult {
        // Si este dedo está arrastrando/seleccionando un objeto, tirador o captura PDF, reenviamos directo
        if let Some(fwd_id) = self.touch_forwarded_pointer {
            if event.pointer_id == fwd_id {
                if event.phase == PointerPhase::Up {
                    self.touch_forwarded_pointer = None;
                    self.touch_down_pos = None;
                }
                if self.capture_mode && self.active_tab_is_pdf() {
                    return self.pointer_capture(tab_idx, event);
                }
                if self.active_tool == Tool::Select {
                    return self.pointer_select(tab_idx, event);
                }
                return PointerResult::Consumed;
            }
            // Si cae un 2.º dedo antes de haber movido el elemento, pasamos suavemente a pinch-zoom
            if event.phase == PointerPhase::Down
                && matches!(
                    self.select_gesture,
                    Some(SelectGesture::Move { rev: None, .. } | SelectGesture::Lasso { .. })
                )
            {
                self.select_gesture = None;
                self.touch_forwarded_pointer = None;
                if let Some((x0, y0)) = self.touch_down_pos {
                    self.touch_points.clear();
                    self.touch_points.push((fwd_id, x0, y0));
                    self.touch_points.push((event.pointer_id, event.x, event.y));
                    self.touch_tap_start = Some(Instant::now());
                    self.touch_max_fingers = 2;
                    self.touch_moved_far = false;
                }
                return PointerResult::Consumed;
            }
            return PointerResult::Consumed;
        }

        match event.phase {
            PointerPhase::Down => {
                if self.is_over_ui(tab_idx, event.x, event.y) {
                    return PointerResult::Ignored;
                }
                self.text_focus = None;
                self.color_picker.open = false;

                if self.touch_points.is_empty() {
                    if self.capture_mode && self.active_tab_is_pdf() {
                        self.touch_forwarded_pointer = Some(event.pointer_id);
                        self.touch_down_pos = Some((event.x, event.y));
                        return self.pointer_capture(tab_idx, event);
                    }
                    if self.active_tool == Tool::Select
                        && self.touch_hits_select_target(tab_idx, event.x, event.y)
                    {
                        self.touch_forwarded_pointer = Some(event.pointer_id);
                        self.touch_down_pos = Some((event.x, event.y));
                        return self.pointer_select(tab_idx, event);
                    }
                    self.touch_tap_start = Some(Instant::now());
                    self.touch_down_pos = Some((event.x, event.y));
                    self.touch_max_fingers = 0;
                    self.touch_moved_far = false;
                }
                self.touch_points.retain(|(id, _, _)| *id != event.pointer_id);
                self.touch_points.push((event.pointer_id, event.x, event.y));
                self.touch_max_fingers = self.touch_max_fingers.max(self.touch_points.len());
                PointerResult::Consumed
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
                    if let Some((x0, y0)) = self.touch_down_pos
                        && prev_pts.len() == 1
                        && (event.x - x0).hypot(event.y - y0) > 8.0
                    {
                        self.touch_moved_far = true;
                    } else if (event.x - slot.1).hypot(event.y - slot.2) > 6.0 {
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
                    let (mx0, my0) = ((ax0 + bx0) * 0.5, (ay0 + by0) * 0.5);
                    let (mx1, my1) = ((ax1 + bx1) * 0.5, (ay1 + by1) * 0.5);
                    if (d1 - d0).abs() > 4.0 || (mx1 - mx0).hypot(my1 - my0) > 4.0 {
                        self.touch_moved_far = true;
                    }
                    self.zoom_at(tab_idx, (d1 / d0).clamp(0.85, 1.15), mx1, my1);
                    if let Some(tab) = self.tabs.get_mut(tab_idx) {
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
                PointerResult::Consumed
            }
            PointerPhase::Up => {
                let had = self.touch_points.iter().any(|(id, _, _)| *id == event.pointer_id);
                self.touch_points.retain(|(id, _, _)| *id != event.pointer_id);
                if self.touch_points.is_empty() {
                    if !self.touch_moved_far
                        && let Some(t0) = self.touch_tap_start.take()
                        && t0.elapsed().as_millis() < 350
                    {
                        if self.touch_max_fingers == 1 {
                            let down_ev = PointerEvent { phase: PointerPhase::Down, ..*event };
                            let up_ev = PointerEvent { phase: PointerPhase::Up, ..*event };
                            match self.active_tool {
                                Tool::Text => {
                                    self.pointer_text(tab_idx, &down_ev);
                                    self.pointer_text(tab_idx, &up_ev);
                                }
                                Tool::Select => {
                                    self.pointer_select(tab_idx, &down_ev);
                                    self.pointer_select(tab_idx, &up_ev);
                                }
                                _ => {
                                    self.finish_active_text();
                                }
                            }
                        } else if self.touch_max_fingers == 2 {
                            self.undo_active();
                        } else if self.touch_max_fingers == 3 {
                            self.redo_active();
                        }
                    }
                    self.touch_tap_start = None;
                    self.touch_down_pos = None;
                    self.touch_max_fingers = 0;
                    self.touch_moved_far = false;
                }
                if had { PointerResult::Consumed } else { PointerResult::Ignored }
            }
        }
    }

    fn undo_active(&mut self) -> bool {
        let Some(idx) = self.active_idx() else { return false };
        self.spell_errors.clear();
        self.selection = None;
        self.select_gesture = None;
        let changed = self.tabs[idx].undo();
        if changed {
            self.clamp_tab_scroll(idx);
            self.autosave_tab(idx);
        }
        changed
    }

    fn redo_active(&mut self) -> bool {
        let Some(idx) = self.active_idx() else { return false };
        self.spell_errors.clear();
        self.selection = None;
        self.select_gesture = None;
        let changed = self.tabs[idx].redo();
        if changed {
            self.clamp_tab_scroll(idx);
            self.autosave_tab(idx);
        }
        changed
    }

    /// Si la selección es exactamente una línea/flecha, devuelve `(uid, (x1, y1), (x2, y2))`.
    fn pointer_capture(&mut self, tab_idx: usize, event: &PointerEvent) -> PointerResult {
        match event.phase {
            PointerPhase::Down => {
                if self.is_over_ui(tab_idx, event.x, event.y) {
                    return PointerResult::Ignored;
                }
                let Some((index, px, py)) = self.screen_to_page(tab_idx, event.x, event.y) else {
                    return PointerResult::Ignored;
                };
                let Some(info) = self.tabs[tab_idx].page_info(index) else {
                    return PointerResult::Ignored;
                };
                let Some(source_page) = info.source else {
                    self.toast(self.lang.tr(
                        "La captura se realiza sobre páginas del PDF",
                        "Capture works on PDF pages",
                    ));
                    return PointerResult::Consumed;
                };
                let clamped = (px.clamp(0.0, info.width), py.clamp(0.0, info.height));
                self.capture_drag = Some(CaptureDrag {
                    page_id: info.id,
                    source_page,
                    start: clamped,
                    end: clamped,
                });
                PointerResult::Consumed
            }
            PointerPhase::Move => {
                let Some(drag) = &mut self.capture_drag else {
                    return PointerResult::Ignored;
                };
                let page_id = drag.page_id;
                let Some(index) = self.tabs[tab_idx].index_of_page_id(page_id) else {
                    return PointerResult::Ignored;
                };
                let Some(info) = self.tabs[tab_idx].page_info(index) else {
                    return PointerResult::Ignored;
                };
                if let Some((px, py)) = self.screen_to_page_index(tab_idx, index, event.x, event.y)
                    && let Some(drag) = &mut self.capture_drag
                {
                    drag.end = (px.clamp(0.0, info.width), py.clamp(0.0, info.height));
                }
                PointerResult::Consumed
            }
            PointerPhase::Up => {
                let Some(drag) = self.capture_drag.take() else {
                    return PointerResult::Ignored;
                };
                let x = drag.start.0.min(drag.end.0);
                let y = drag.start.1.min(drag.end.1);
                let w = (drag.end.0 - drag.start.0).abs();
                let h = (drag.end.1 - drag.start.1).abs();
                if w < 8.0 || h < 8.0 {
                    self.toast(self.lang.tr(
                        "Arrastrá un rectángulo más grande para capturar",
                        "Drag a larger rectangle to capture",
                    ));
                    return PointerResult::Consumed;
                }
                let crop = Rect { x, y, w, h };
                let result = self.tabs[tab_idx]
                    .pdf
                    .as_ref()
                    .ok_or_else(|| "No hay un PDF abierto".to_string())
                    .and_then(|doc| doc.native().render_crop_png(drag.source_page, crop, 2.0));
                match result {
                    Ok(png) => {
                        if platform::set_clipboard_image_png(&png) {
                            self.clipboard = ClipboardContent::default();
                            self.capture_mode = false;
                            self.toast(self.lang.tr(
                                "Captura copiada · Pegala en un cuaderno (Ctrl+V)",
                                "Capture copied · Paste it in a notebook (Ctrl+V)",
                            ));
                        } else {
                            self.toast(self.lang.tr(
                                "No se pudo copiar la captura al portapapeles",
                                "Could not copy capture to clipboard",
                            ));
                        }
                    }
                    Err(err) => {
                        self.toast(format!(
                            "{}: {err}",
                            self.lang.tr("Error al capturar", "Capture error")
                        ));
                    }
                }
                PointerResult::Consumed
            }
        }
    }

    fn single_selected_line(
        &self,
        tab: &NotebookTab,
        sel: &Selection,
    ) -> Option<(u64, (f32, f32), (f32, f32))> {
        if !sel.strokes.is_empty() || !sel.texts.is_empty() || !sel.images.is_empty() || sel.shapes.len() != 1 {
            return None;
        }
        let uid = sel.shapes[0];
        let s = tab.shapes.get(uid)?;
        if s.kind.is_closed() || !s.is_visible(tab.current_rev) {
            return None;
        }
        Some((uid, (s.x1, s.y1), (s.x2, s.y2)))
    }

    /// Tiradores de la selección (esquina proporcional, ancho derecho, alto inferior y rotación),
    /// en unidades de página.
    fn selection_handles(&self, tab: &NotebookTab, sel: &Selection) -> Option<SelectionHandles> {
        let b = tab.selection_bounds(sel)?;
        let scale = self.screen_scale(tab).max(0.05);
        let pad = 4.0 / scale;
        Some(SelectionHandles {
            bounds: b,
            corner: (b.x + b.w + pad, b.y + b.h + pad),
            right_mid: (b.x + b.w + pad, b.y + b.h * 0.5),
            bottom_mid: (b.x + b.w * 0.5, b.y + b.h + pad),
            rotate: (b.x + b.w * 0.5, b.y - pad - 22.0 / scale),
        })
    }

    fn pointer_select(&mut self, tab_idx: usize, event: &PointerEvent) -> PointerResult {
        match event.phase {
            PointerPhase::Down => {
                if self.is_over_ui(tab_idx, event.x, event.y) {
                    return PointerResult::Ignored;
                }
                // Primero verificamos tiradores de la selección activa incluso si sobresalen del borde de la página
                // (por ejemplo el tirador de rotación arriba de un elemento cerca del margen superior).
                if let Some(sel) = self.selection.clone()
                    && let Some(sel_idx) = self.tabs[tab_idx].index_of_page_id(sel.page_id)
                    && let Some((spx, spy)) = self.screen_to_page_index(tab_idx, sel_idx, event.x, event.y)
                {
                    let tab = &self.tabs[tab_idx];
                    let base_tol = if event.kind == PointerKind::Touch { 14.0 } else { 8.0 };
                    let tol = base_tol / self.screen_scale(tab).max(0.05);
                    if let Some((uid, (x1, y1), (x2, y2))) = self.single_selected_line(tab, &sel) {
                        if (spx - x2).hypot(spy - y2) <= tol * 1.8 {
                            self.finish_active_text();
                            self.select_gesture = Some(SelectGesture::LineEndpoint {
                                uid,
                                end_is_p2: true,
                                rev: None,
                            });
                            return PointerResult::Consumed;
                        }
                        if (spx - x1).hypot(spy - y1) <= tol * 1.8 {
                            self.finish_active_text();
                            self.select_gesture = Some(SelectGesture::LineEndpoint {
                                uid,
                                end_is_p2: false,
                                rev: None,
                            });
                            return PointerResult::Consumed;
                        }
                    } else if let Some(h) = self.selection_handles(tab, &sel) {
                        let b = h.bounds;
                        if (spx - h.rotate.0).hypot(spy - h.rotate.1) <= tol * 1.8 {
                            self.finish_active_text();
                            let center = (b.x + b.w * 0.5, b.y + b.h * 0.5);
                            let start_angle = (spy - center.1).atan2(spx - center.0);
                            self.select_gesture = Some(SelectGesture::Rotate {
                                center,
                                start_angle,
                                applied_angle: 0.0,
                                rev: None,
                            });
                            return PointerResult::Consumed;
                        }
                        if (spx - h.corner.0).hypot(spy - h.corner.1) <= tol * 1.6 {
                            self.finish_active_text();
                            let diag = (b.w.max(1.0)).hypot(b.h.max(1.0));
                            self.select_gesture = Some(SelectGesture::Scale {
                                anchor: (b.x, b.y),
                                start_diag: diag,
                                last_scale: 1.0,
                                rev: None,
                            });
                            return PointerResult::Consumed;
                        }
                        if (spx - h.right_mid.0).hypot(spy - h.right_mid.1) <= tol * 1.6 {
                            self.finish_active_text();
                            self.select_gesture = Some(SelectGesture::ScaleWidth {
                                anchor_x: b.x,
                                anchor_y: b.y + b.h * 0.5,
                                start_w: b.w.max(4.0),
                                last_scale: 1.0,
                                rev: None,
                            });
                            return PointerResult::Consumed;
                        }
                        if (spx - h.bottom_mid.0).hypot(spy - h.bottom_mid.1) <= tol * 1.6 {
                            self.finish_active_text();
                            self.select_gesture = Some(SelectGesture::ScaleHeight {
                                anchor_x: b.x + b.w * 0.5,
                                anchor_y: b.y,
                                start_h: b.h.max(4.0),
                                last_scale: 1.0,
                                rev: None,
                            });
                            return PointerResult::Consumed;
                        }
                    }
                }

                let tab = &self.tabs[tab_idx];
                let editing = tab.text_boxes.editing_uid();
                let Some((index, px, py)) = self.screen_to_page(tab_idx, event.x, event.y) else {
                    self.finish_active_text();
                    let had = self.selection.take().is_some();
                    return if had { PointerResult::Consumed } else { PointerResult::Ignored };
                };
                let Some(page_id) = self.tabs[tab_idx].page_id(index) else { return PointerResult::Ignored };
                let hit_text = self.tabs[tab_idx].text_boxes.hit_test(page_id, px, py, self.tabs[tab_idx].current_rev);
                if hit_text.is_some() && hit_text == editing {
                    self.tabs[tab_idx].text_boxes.place_caret(px, py, event.shift);
                    self.caret_epoch = Instant::now();
                    return PointerResult::Consumed;
                }
                self.finish_active_text();

                let tab = &self.tabs[tab_idx];
                let base_tol = if event.kind == PointerKind::Touch { 14.0 } else { 8.0 };
                let tol = base_tol / self.screen_scale(tab).max(0.05);

                // 1. Arrastre dentro de la selección actual
                if let Some(sel) = self.selection.clone()
                    && sel.page_id == page_id
                    && let Some(h) = self.selection_handles(tab, &sel)
                    && h.bounds.inflate(tol).contains(px, py)
                {
                    let tap_edit_text = if sel.strokes.is_empty()
                        && sel.shapes.is_empty()
                        && sel.images.is_empty()
                        && sel.texts.len() == 1
                    {
                        Some(sel.texts[0])
                    } else {
                        None
                    };
                    self.select_gesture = Some(SelectGesture::Move {
                        last: (px, py),
                        rev: None,
                        tap_edit_text,
                    });
                    return PointerResult::Consumed;
                }

                // 2. Clic sobre un elemento: se selecciona y se puede arrastrar enseguida
                if let Some(sel) = tab.select_at(page_id, px, py, tol) {
                    self.selection = Some(sel);
                    self.select_gesture = Some(SelectGesture::Move {
                        last: (px, py),
                        rev: None,
                        tap_edit_text: None,
                    });
                    return PointerResult::Consumed;
                }

                // 3. Zona vacía: empieza un lazo
                self.selection = None;
                self.select_gesture = Some(SelectGesture::Lasso { page_id, points: vec![(px, py)] });
                PointerResult::Consumed
            }
            PointerPhase::Move => {
                let Some(gesture) = self.select_gesture.take() else {
                    return PointerResult::Ignored;
                };
                let page_id = match &gesture {
                    SelectGesture::Lasso { page_id, .. } => *page_id,
                    _ => match &self.selection {
                        Some(s) => s.page_id,
                        None => return PointerResult::Consumed,
                    },
                };
                let Some(index) = self.tabs[tab_idx].index_of_page_id(page_id) else {
                    return PointerResult::Consumed;
                };
                let Some((px, py)) = self.screen_to_page_index(tab_idx, index, event.x, event.y) else {
                    return PointerResult::Consumed;
                };
                let next = match gesture {
                    SelectGesture::Lasso { page_id, mut points } => {
                        if points.last().is_none_or(|&(lx, ly)| (lx - px).hypot(ly - py) > 1.5) {
                            points.push((px, py));
                        }
                        SelectGesture::Lasso { page_id, points }
                    }
                    SelectGesture::Move { last, mut rev, tap_edit_text } => {
                        let (dx, dy) = (px - last.0, py - last.1);
                        if (dx.abs() > 0.5 || dy.abs() > 0.5)
                            && let Some(sel) = self.selection.clone()
                        {
                            let tab = &mut self.tabs[tab_idx];
                            let r = *rev.get_or_insert_with(|| tab.begin_new_revision());
                            self.selection = Some(tab.transform_selection(&sel, &Xform::translate(dx, dy), r));
                            SelectGesture::Move { last: (px, py), rev, tap_edit_text: None }
                        } else {
                            SelectGesture::Move { last, rev, tap_edit_text }
                        }
                    }
                    SelectGesture::Scale { anchor, start_diag, last_scale, mut rev } => {
                        let diag = (px - anchor.0).max(1.0).hypot((py - anchor.1).max(1.0));
                        let scale = (diag / start_diag).clamp(0.05, 20.0);
                        let ratio = scale / last_scale;
                        if (ratio - 1.0).abs() > 0.002
                            && let Some(sel) = self.selection.clone()
                        {
                            let tab = &mut self.tabs[tab_idx];
                            let r = *rev.get_or_insert_with(|| tab.begin_new_revision());
                            let xf = Xform::scale_about(anchor.0, anchor.1, ratio, ratio);
                            self.selection = Some(tab.transform_selection(&sel, &xf, r));
                            SelectGesture::Scale { anchor, start_diag, last_scale: scale, rev }
                        } else {
                            SelectGesture::Scale { anchor, start_diag, last_scale, rev }
                        }
                    }
                    SelectGesture::ScaleWidth { anchor_x, anchor_y, start_w, last_scale, mut rev } => {
                        let w = (px - anchor_x).max(6.0);
                        let scale = (w / start_w).clamp(0.05, 20.0);
                        let ratio = scale / last_scale;
                        if (ratio - 1.0).abs() > 0.002
                            && let Some(sel) = self.selection.clone()
                        {
                            let tab = &mut self.tabs[tab_idx];
                            let r = *rev.get_or_insert_with(|| tab.begin_new_revision());
                            let xf = Xform::scale_about(anchor_x, anchor_y, ratio, 1.0);
                            self.selection = Some(tab.transform_selection(&sel, &xf, r));
                            SelectGesture::ScaleWidth { anchor_x, anchor_y, start_w, last_scale: scale, rev }
                        } else {
                            SelectGesture::ScaleWidth { anchor_x, anchor_y, start_w, last_scale, rev }
                        }
                    }
                    SelectGesture::ScaleHeight { anchor_x, anchor_y, start_h, last_scale, mut rev } => {
                        let h = (py - anchor_y).max(6.0);
                        let scale = (h / start_h).clamp(0.05, 20.0);
                        let ratio = scale / last_scale;
                        if (ratio - 1.0).abs() > 0.002
                            && let Some(sel) = self.selection.clone()
                        {
                            let tab = &mut self.tabs[tab_idx];
                            let r = *rev.get_or_insert_with(|| tab.begin_new_revision());
                            let xf = Xform::scale_about(anchor_x, anchor_y, 1.0, ratio);
                            self.selection = Some(tab.transform_selection(&sel, &xf, r));
                            SelectGesture::ScaleHeight { anchor_x, anchor_y, start_h, last_scale: scale, rev }
                        } else {
                            SelectGesture::ScaleHeight { anchor_x, anchor_y, start_h, last_scale, rev }
                        }
                    }
                    SelectGesture::Rotate { center, start_angle, applied_angle, mut rev } => {
                        let cur_angle = (py - center.1).atan2(px - center.0);
                        let mut target_delta = cur_angle - start_angle;
                        while target_delta - applied_angle > std::f32::consts::PI {
                            target_delta -= std::f32::consts::TAU;
                        }
                        while target_delta - applied_angle < -std::f32::consts::PI {
                            target_delta += std::f32::consts::TAU;
                        }
                        if event.shift {
                            let snap = std::f32::consts::FRAC_PI_6 * 0.5; // 15°
                            target_delta = (target_delta / snap).round() * snap;
                        }
                        let step = target_delta - applied_angle;
                        if step.abs() > 0.002
                            && let Some(sel) = self.selection.clone()
                        {
                            let tab = &mut self.tabs[tab_idx];
                            let r = *rev.get_or_insert_with(|| tab.begin_new_revision());
                            self.selection = Some(tab.rotate_selection(&sel, center.0, center.1, step, r));
                            SelectGesture::Rotate {
                                center,
                                start_angle,
                                applied_angle: target_delta,
                                rev,
                            }
                        } else {
                            SelectGesture::Rotate { center, start_angle, applied_angle, rev }
                        }
                    }
                    SelectGesture::LineEndpoint { mut uid, end_is_p2, mut rev } => {
                        let tab = &mut self.tabs[tab_idx];
                        let r = *rev.get_or_insert_with(|| tab.begin_new_revision());
                        if let Some(new_uid) = tab.shapes.move_endpoint(
                            uid,
                            end_is_p2,
                            px,
                            py,
                            event.shift,
                            r,
                            &mut tab.next_uid,
                        ) {
                            uid = new_uid;
                            if let Some(sel) = &mut self.selection {
                                sel.shapes = vec![new_uid];
                            }
                        }
                        SelectGesture::LineEndpoint { uid, end_is_p2, rev }
                    }
                };
                self.select_gesture = Some(next);
                PointerResult::Consumed
            }
            PointerPhase::Up => {
                let Some(gesture) = self.select_gesture.take() else {
                    return PointerResult::Ignored;
                };
                match gesture {
                    SelectGesture::Lasso { page_id, points } => {
                        if points.len() >= 3 {
                            let sel = self.tabs[tab_idx].select_in_polygon(page_id, &points);
                            self.selection = (!sel.is_empty()).then_some(sel);
                        }
                    }
                    SelectGesture::Move { rev: Some(_), .. }
                    | SelectGesture::Scale { rev: Some(_), .. }
                    | SelectGesture::ScaleWidth { rev: Some(_), .. }
                    | SelectGesture::ScaleHeight { rev: Some(_), .. }
                    | SelectGesture::Rotate { rev: Some(_), .. }
                    | SelectGesture::LineEndpoint { rev: Some(_), .. } => {
                        self.autosave_tab(tab_idx);
                    }
                    SelectGesture::Move { rev: None, tap_edit_text: Some(uid), .. } => {
                        // Tocar un cuadro de texto ya seleccionado entra directo en modo edición
                        let tab = &mut self.tabs[tab_idx];
                        let rev = tab.begin_new_revision();
                        if !tab.text_boxes.begin_edit(uid, rev, &mut tab.next_uid, None) {
                            tab.discard_revision(rev);
                        } else {
                            self.selection = None;
                            self.caret_epoch = Instant::now();
                            self.refresh_spell_check();
                        }
                    }
                    _ => {}
                }
                PointerResult::Consumed
            }
        }
    }

    fn pointer_text(&mut self, tab_idx: usize, event: &PointerEvent) -> PointerResult {
        match event.phase {
            PointerPhase::Down => {
                if self.is_over_ui(tab_idx, event.x, event.y) {
                    return PointerResult::Ignored;
                }
                let Some((index, px, py)) = self.screen_to_page(tab_idx, event.x, event.y) else {
                    self.finish_active_text();
                    return PointerResult::Ignored;
                };
                self.color_picker.open = false;
                let Some(page_id) = self.tabs[tab_idx].page_id(index) else { return PointerResult::Ignored };
                self.caret_epoch = Instant::now();
                let tab = &self.tabs[tab_idx];
                let hit = tab.text_boxes.hit_test(page_id, px, py, tab.current_rev);
                let editing = tab.text_boxes.editing_uid();

                // Clic dentro del cuadro que se está editando: mover el cursor (Shift extiende)
                if hit.is_some() && hit == editing {
                    let tab = &mut self.tabs[tab_idx];
                    tab.text_boxes.place_caret(px, py, event.shift);
                    self.text_drag_page = Some(page_id);
                    return PointerResult::Consumed;
                }

                self.finish_active_text();
                let color = self.active_color_hex;
                let (size, bold, underline, strikethrough) = (
                    self.text_size,
                    self.text_bold,
                    self.text_underline,
                    self.text_strikethrough,
                );
                let tab = &mut self.tabs[tab_idx];
                if let Some(uid) = hit {
                    // Editar un cuadro existente (copia en una revisión nueva: Ctrl+Z vuelve al texto previo)
                    let rev = tab.begin_new_revision();
                    if !tab.text_boxes.begin_edit(uid, rev, &mut tab.next_uid, Some((px, py))) {
                        tab.discard_revision(rev);
                    } else if let Some(b) = tab.text_boxes.active_box() {
                        self.text_bold = b.bold;
                        self.text_underline = b.underline;
                        self.text_strikethrough = b.strikethrough;
                        self.text_size = b.font_size;
                    }
                } else {
                    let rev = tab.begin_new_revision();
                    let uid = tab.next_uid;
                    tab.next_uid += 1;
                    tab.text_boxes.new_box(
                        page_id,
                        px,
                        py,
                        color,
                        size,
                        bold,
                        underline,
                        strikethrough,
                        rev,
                        uid,
                    );
                }
                self.text_drag_page = Some(page_id);
                self.refresh_spell_check();
                PointerResult::Consumed
            }
            PointerPhase::Move => {
                let Some(page_id) = self.text_drag_page else { return PointerResult::Ignored };
                let Some(index) = self.tabs[tab_idx].index_of_page_id(page_id) else {
                    return PointerResult::Ignored;
                };
                if let Some((px, py)) = self.screen_to_page_index(tab_idx, index, event.x, event.y) {
                    self.tabs[tab_idx].text_boxes.place_caret(px, py, true);
                    self.caret_epoch = Instant::now();
                }
                PointerResult::Consumed
            }
            PointerPhase::Up => {
                if self.text_drag_page.take().is_some() {
                    PointerResult::Consumed
                } else {
                    PointerResult::Ignored
                }
            }
        }
    }

    fn pointer_eraser(&mut self, tab_idx: usize, event: &PointerEvent) -> PointerResult {
        match event.phase {
            PointerPhase::Down | PointerPhase::Move => {
                if event.phase == PointerPhase::Down {
                    if self.is_over_ui(tab_idx, event.x, event.y) {
                        return PointerResult::Ignored;
                    }
                    self.finish_active_text();
                    self.color_picker.open = false;
                    // El gesto empieza sin revisión: se crea con el primer borrado real
                    self.tabs[tab_idx].gesture_rev = None;
                    self.tabs[tab_idx].ink.cancel_stroke();
                } else if self.is_over_ui(tab_idx, event.x, event.y) {
                    return PointerResult::Consumed;
                }
                let Some((index, px, py)) = self.screen_to_page(tab_idx, event.x, event.y) else {
                    return PointerResult::Consumed;
                };
                let partial = self.partial_eraser;
                let tab = &mut self.tabs[tab_idx];
                let Some(page_id) = tab.page_id(index) else { return PointerResult::Consumed };
                let radius = 12.0 / self.screen_scale(&self.tabs[tab_idx]).max(0.05);
                let tab = &mut self.tabs[tab_idx];
                if tab.hits_anything(page_id, px, py, radius) {
                    let rev = match tab.gesture_rev {
                        Some(r) if r == tab.current_rev => r,
                        _ => {
                            let r = tab.begin_new_revision();
                            tab.gesture_rev = Some(r);
                            r
                        }
                    };
                    tab.erase_at(page_id, px, py, radius, partial, rev);
                }
                PointerResult::Consumed
            }
            PointerPhase::Up => {
                if self.tabs[tab_idx].gesture_rev.take().is_some() {
                    self.autosave_tab(tab_idx);
                }
                PointerResult::Consumed
            }
        }
    }

    fn pointer_draw(&mut self, tab_idx: usize, event: &PointerEvent, tool: Tool) -> PointerResult {
        match event.phase {
            PointerPhase::Down => {
                if self.is_over_ui(tab_idx, event.x, event.y) {
                    return PointerResult::Ignored;
                }
                let Some((index, px, py)) = self.screen_to_page(tab_idx, event.x, event.y) else {
                    self.finish_active_text();
                    return PointerResult::Ignored;
                };
                self.color_picker.open = false;
                self.finish_active_text();
                self.selection = None;
                let scale = self.screen_scale(&self.tabs[tab_idx]);
                let color_hex = self.active_color_hex;
                let width = self.active_stroke_width;
                let fill = self.shape_fill.then_some(color_hex);
                let dashed = self.shape_dashed;
                let pen_style = self.active_pen_style;
                let shape_kind = self.active_shape;
                let tab = &mut self.tabs[tab_idx];
                let Some(page_id) = tab.page_id(index) else { return PointerResult::Ignored };
                if tool == Tool::Shapes {
                    tab.shapes.begin(page_id, shape_kind, px, py, color_hex, width, fill, dashed, scale);
                } else {
                    tab.ink.begin_stroke(
                        page_id,
                        px,
                        py,
                        event.pressure,
                        color_hex,
                        width,
                        pen_style,
                        event.time_ms,
                        scale,
                    );
                }
                PointerResult::Consumed
            }
            PointerPhase::Move => {
                let tab = &self.tabs[tab_idx];
                let page_id = tab
                    .ink
                    .active_stroke
                    .as_ref()
                    .map(|s| s.page_index)
                    .or_else(|| tab.shapes.active_shape.as_ref().map(|s| s.page_index));
                let Some(page_id) = page_id else { return PointerResult::Ignored };
                let Some(index) = tab.index_of_page_id(page_id) else { return PointerResult::Consumed };
                // Seguimos el trazo aunque el puntero salga un poco de la hoja o pase sobre la interfaz
                let Some((px, py)) = self.screen_to_page_index(tab_idx, index, event.x, event.y) else {
                    return PointerResult::Consumed;
                };
                let stabilize = self.stabilizer_enabled;
                let tab = &mut self.tabs[tab_idx];
                if tool == Tool::Shapes {
                    tab.shapes.update(page_id, px, py, event.shift);
                } else {
                    tab.ink.push_point(page_id, px, py, event.pressure, stabilize, event.time_ms);
                }
                PointerResult::Consumed
            }
            PointerPhase::Up => {
                let scribble = self.scribble_erase_enabled;
                let tab = &mut self.tabs[tab_idx];
                let has_ink = tab.ink.is_drawing();
                let has_shape = tab.shapes.is_drawing();
                if !has_ink && !has_shape {
                    return PointerResult::Ignored;
                }
                // "Tachar para borrar" (scribble-to-erase)
                if has_ink
                    && scribble
                    && let Some((page_id, area)) = tab.ink.take_if_scribble()
                {
                    let rev = tab.begin_new_revision();
                    let e1 = tab.ink.erase_in_rect(page_id, area, rev);
                    let e2 = tab.shapes.erase_in_rect(page_id, area, rev);
                    let e3 = tab.text_boxes.erase_in_rect(page_id, area, rev);
                    if !(e1 || e2 || e3) {
                        tab.discard_revision(rev);
                    } else {
                        self.autosave_tab(tab_idx);
                        if !std::mem::replace(&mut self.scribble_hint_shown, true) {
                            self.toast(self.lang.tr(
                                "Borraste tachando · Ctrl+Z para deshacer",
                                "Erased by scribbling · Ctrl+Z to undo",
                            ));
                        }
                    }
                    return PointerResult::Consumed;
                }
                let rev = tab.begin_new_revision();
                let uid = tab.next_uid;
                let ended = if has_ink { tab.ink.end_stroke(rev, uid) } else { tab.shapes.end(rev, uid) };
                if ended {
                    tab.next_uid += 1;
                    self.autosave_tab(tab_idx);
                } else {
                    tab.discard_revision(rev);
                }
                PointerResult::Consumed
            }
        }
    }

    /// Llamado periódicamente solo mientras se mantiene un trazo o forma (endereza/ajusta al sostener quieto).
    pub fn on_tick(&mut self) -> bool {
        let Some(tab_idx) = self.active_idx() else {
            return false;
        };
        let tab = &mut self.tabs[tab_idx];
        let ink_snapped = self.auto_straighten_enabled && tab.ink.check_hold_straighten();
        let shape_snapped = self.auto_shape_snap_enabled && tab.shapes.check_hold_snap();
        ink_snapped || shape_snapped
    }

    fn clamp_tab_scroll(&mut self, idx: usize) {
        let w = self.doc_w();
        let h = self.last_height;
        let Some(tab) = self.tabs.get_mut(idx) else {
            return;
        };
        tab.sync_layout();
        let (max_x, max_y) = tab.layout.max_scroll(w, h, tab.zoom);
        tab.scroll_x = tab.scroll_x.clamp(-max_x, max_x);
        tab.scroll_y = tab.scroll_y.clamp(0.0, max_y);
        if !self.presentation_mode {
            tab.current_page = tab.layout.current_page(w, h, tab.zoom, tab.scroll_y);
        }
    }

    /// Lleva la vista a la página `index` (posición en la lista).
    fn go_to_page(&mut self, index: u32) -> bool {
        let Some(idx) = self.active_idx() else { return false };
        let w = self.doc_w();
        let h = self.last_height;
        let tab = &mut self.tabs[idx];
        let total = tab.page_count();
        if total == 0 {
            return false;
        }
        let index = index.min(total - 1);
        tab.current_page = index;
        tab.scroll_y = tab.layout.scroll_y_for_page(index, w, h, tab.zoom);
        self.reveal_page_thumb(index);
        true
    }

    fn step_page(&mut self, delta: i32) -> bool {
        let Some(idx) = self.active_idx() else {
            return false;
        };
        let tab = &mut self.tabs[idx];
        let total = tab.page_count();
        if total == 0 {
            return false;
        }
        // En cuadernos en blanco, avanzar desde la última página agrega una hoja nueva automáticamente
        if tab.pdf.is_none() && delta > 0 && tab.current_page + 1 >= total && !self.presentation_mode {
            let new_idx = tab.append_page();
            self.autosave_tab(idx);
            return self.go_to_page(new_idx);
        }
        let next = (tab.current_page as i32 + delta).clamp(0, (total - 1) as i32) as u32;
        if next != tab.current_page {
            return self.go_to_page(next);
        }
        false
    }

    fn step_zoom(&mut self, delta: f32) -> bool {
        let cx = self.doc_x() + self.doc_w() * 0.5;
        let cy = self.last_height * 0.5;
        let Some(idx) = self.active_idx() else { return false };
        let z = self.tabs[idx].zoom;
        self.zoom_at(idx, (z + delta) / z, cx, cy)
    }

    /// Zoom por un factor manteniendo fijo el punto de pantalla `(x, y)`.
    fn zoom_at(&mut self, idx: usize, factor: f32, x: f32, y: f32) -> bool {
        let (w, h, dx) = (self.doc_w(), self.last_height, self.doc_x());
        let Some(tab) = self.tabs.get_mut(idx) else { return false };
        let old = tab.zoom;
        let next = (old * factor).clamp(0.3, 4.0);
        if (next - old).abs() < 0.0005 {
            return false;
        }
        // Contenido bajo el cursor antes del zoom (coordenadas de documento sin escalar)
        let s_old = tab.layout.scale(w, h, old);
        let s_new = tab.layout.scale(w, h, next);
        let ratio = s_new / s_old.max(1e-4);
        let local_x = x - dx - w * 0.5;
        tab.scroll_y = (tab.scroll_y + y) * ratio - y;
        tab.scroll_x = (tab.scroll_x + local_x) * ratio - local_x;
        tab.zoom = next;
        self.zoomed_at = Some(Instant::now());
        self.clamp_tab_scroll(idx);
        true
    }

    /// Margen horizontal total para "Ajustar al ancho" respetando los paneles laterales flotantes.
    fn fit_width_margin(&self) -> f32 {
        if self.presentation_mode {
            return 80.0;
        }
        let left: f32 = if self.show_left_panel() || self.show_aux_panel() { 84.0 } else { 40.0 };
        let right: f32 = if self.show_right_colors() { 84.0 } else { 40.0 };
        2.0 * left.max(right)
    }

    fn fit_width(&mut self) -> bool {
        let Some(idx) = self.active_idx() else {
            return false;
        };
        let (w, h) = (self.doc_w(), self.last_height);
        let margin = self.fit_width_margin();
        let tab = &mut self.tabs[idx];
        let page = tab.current_page;
        let target_zoom = tab.layout.fit_width_zoom_with_margin(page, w, h, margin);
        tab.zoom = target_zoom;
        tab.scroll_x = 0.0;
        tab.scroll_y = tab.layout.scroll_y_for_page(page, w, h, target_zoom);
        true
    }

    fn fit_height(&mut self) -> bool {
        let Some(idx) = self.active_idx() else {
            return false;
        };
        let (w, h) = (self.doc_w(), self.last_height);
        let tab = &mut self.tabs[idx];
        let page = tab.current_page;
        tab.zoom = 1.0;
        tab.scroll_x = 0.0;
        tab.scroll_y = tab.layout.scroll_y_for_page(page, w, h, 1.0);
        true
    }

    fn scroll_vertical(&mut self, dy: f32) -> bool {
        let Some(idx) = self.active_idx() else {
            return false;
        };
        let (w, h) = (self.doc_w(), self.last_height);
        let tab = &mut self.tabs[idx];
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
        let Some(idx) = self.active_idx() else {
            return false;
        };
        let (w, h) = (self.doc_w(), self.last_height);
        let tab = &mut self.tabs[idx];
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
        if self.active_idx() == Some(idx) {
            self.finish_active_text();
        } else {
            self.tabs[idx].finish_text_editing();
        }
        if self.tabs[idx].dirty {
            self.submit_save(idx);
            self.saver.flush();
            self.poll_background();
        }
        // Si todavía tiene cambios sin guardar, se pregunta con la modal propia
        if self.tabs[idx].dirty {
            self.pending_close = Some(PendingClose::Tab(idx));
            return;
        }
        self.remove_tab_unchecked(idx);
    }

    // ───────────── acciones ─────────────

    fn export_dialog_click(&mut self, x: f32, y: f32) -> bool {
        if !self.export_dialog_rect().contains(x, y) || self.export_cancel_rect().contains(x, y) {
            self.export_dialog = None;
            self.text_focus = None;
            return true;
        }
        if self.export_ok_rect().contains(x, y) {
            self.text_focus = None;
            self.run_pdf_export();
            return true;
        }
        let option = (0..3).find(|&i| self.export_option_rect(i).contains(x, y));
        let print = self.export_print_rect().contains(x, y);
        let Some(dlg) = self.export_dialog.as_mut() else { return false };
        if let Some(i) = option {
            dlg.range = [ExportRange::All, ExportRange::Current, ExportRange::Custom][i];
            self.text_focus = (i == 2).then_some(TextFocus::ExportRange);
            return true;
        }
        if print {
            dlg.print_friendly = !dlg.print_friendly;
            return true;
        }
        false
    }

    fn export_zip(&mut self, items: Vec<ExportItem>) {
        let Some(zip_path) = platform::save_zip_file("GraphitePDF_notebooks") else { return };
        match graphite_core::export_notebooks_to_zip(&zip_path, &items) {
            Ok(report) => {
                let mut msg = format!(
                    "{} {}",
                    report.count,
                    self.lang.tr("cuadernos exportados a .zip", "notebooks exported to .zip")
                );
                if report.pdfs > 0 {
                    msg.push_str(&format!(" ({} PDF)", report.pdfs));
                }
                if !report.errors.is_empty() {
                    msg.push_str(&format!(" · {} {}", report.errors.len(), self.lang.tr("con errores", "with errors")));
                }
                self.toast(msg);
            }
            Err(err) => self.toast(format!("{}: {err}", self.lang.tr("Error al exportar", "Export error"))),
        }
    }

    /// Posición en la lista de la página que muestra la página `source` del PDF original.
    fn index_of_source(tab: &NotebookTab, source: u32) -> Option<u32> {
        tab.pages().iter().position(|p| p.source == Some(source)).map(|i| i as u32)
    }

    fn run_search(&mut self) {
        self.search_hits.clear();
        self.search_index = 0;
        self.sidebar_scroll = 0.0;
        let Some(idx) = self.active_idx() else { return };
        let Some(info) = self.tabs[idx].pdf_info.clone() else {
            if self.tabs[idx].pdf.is_some() {
                self.ensure_pdf_info(idx);
                self.toast(self.lang.tr("Todavía se está leyendo el texto del PDF…", "Still reading the PDF text…"));
            }
            return;
        };
        self.search_hits = pdf::search_pages(&info.page_texts, &self.search_query, 500);
        if self.search_hits.is_empty() && !self.search_query.trim().is_empty() {
            let msg = if info.page_texts.iter().all(|t| t.is_empty()) {
                self.lang.tr("Este PDF no tiene texto para buscar (¿es escaneado?)", "This PDF has no searchable text (scanned?)")
            } else {
                self.lang.tr("Sin resultados", "No results")
            };
            self.toast(msg);
        }
    }

    fn go_to_search_hit(&mut self) -> bool {
        let Some(idx) = self.active_idx() else { return false };
        let Some(hit) = self.search_hits.get(self.search_index).cloned() else { return false };
        match Self::index_of_source(&self.tabs[idx], hit.page) {
            Some(p) => self.go_to_page(p),
            None => false,
        }
    }

    fn step_search(&mut self, forward: bool) -> bool {
        if self.search_hits.is_empty() {
            return false;
        }
        let n = self.search_hits.len();
        self.search_index = if forward { (self.search_index + 1) % n } else { (self.search_index + n - 1) % n };
        // Mantener visible el resultado en la lista
        let row = self.sidebar_row_rect(self.search_index, Self::HIT_ROW_H);
        let list = self.sidebar_list_rect();
        if row.y < list.y || row.y + row.h > list.y + list.h {
            self.sidebar_scroll = (self.search_index as f32 * Self::HIT_ROW_H).min(self.sidebar_max_scroll());
        }
        self.go_to_search_hit()
    }

    // --- Gestor de páginas de los cuadernos ---

    fn pages_visible(&self) -> bool {
        self.pages_open && !self.presentation_mode && self.active_idx().is_some() && !self.active_tab_is_pdf()
    }

    fn toggle_pages(&mut self) -> bool {
        if self.active_idx().is_none() || self.active_tab_is_pdf() || self.presentation_mode {
            return false;
        }
        self.finish_active_text();
        self.color_picker.open = false;
        self.page_drag = None;
        self.pages_open = !self.pages_open;
        if self.pages_open {
            let current = self.active_idx().map_or(0, |i| self.tabs[i].current_page);
            self.reveal_page_thumb(current);
        }
        true
    }

    /// Desplaza la grilla lo justo para que la miniatura `index` quede entera a la vista.
    fn reveal_page_thumb(&mut self, index: u32) {
        let top = (index / PAGES_COLS) as f32 * PAGES_CELL_H;
        let grid_h = self.pages_grid_rect().h;
        self.pages_scroll = self
            .pages_scroll
            .min(top)
            .max(top + PAGES_CELL_H - grid_h)
            .clamp(0.0, self.pages_max_scroll());
    }

    fn scroll_pages(&mut self, dy: f32) -> bool {
        let next = (self.pages_scroll + dy).clamp(0.0, self.pages_max_scroll());
        let changed = (next - self.pages_scroll).abs() > 0.1;
        self.pages_scroll = next;
        changed
    }

    /// Sigue al puntero apoyado en el gestor. Devuelve `true` si hay que repintar.
    fn drag_pages(&mut self, x: f32, y: f32) -> bool {
        let Some(mut drag) = self.page_drag else { return false };
        // Aviso de "el puntero salió de la ventana", no una posición real
        if (x, y) == (-1.0, -1.0) {
            return false;
        }
        let dy = y - drag.cur.1;
        drag.cur = (x, y);
        if drag.mode == PageDragMode::Pending
            && (x - drag.start.0).hypot(y - drag.start.1) > if self.touching { 9.0 } else { 6.0 }
        {
            let finger_scroll = self.touching && drag.since.elapsed() < PAGES_HOLD;
            drag.mode = if drag.from.is_none() || finger_scroll {
                PageDragMode::Scroll
            } else {
                PageDragMode::Reorder
            };
        }
        self.page_drag = Some(drag);
        match drag.mode {
            PageDragMode::Pending => false,
            PageDragMode::Scroll => self.scroll_pages(-dy),
            PageDragMode::Reorder => {
                // Cerca del borde, la grilla acompaña
                let grid = self.pages_grid_rect();
                if y < grid.y + 24.0 {
                    self.scroll_pages(-10.0);
                } else if y > grid.y + grid.h - 24.0 {
                    self.scroll_pages(10.0);
                }
                true
            }
        }
    }

    fn end_pages_drag(&mut self, drag: PageDrag) -> bool {
        let Some(from) = drag.from else { return true };
        match drag.mode {
            PageDragMode::Pending => self.go_to_page(from),
            PageDragMode::Scroll => true,
            PageDragMode::Reorder => {
                let Some(idx) = self.active_idx() else { return true };
                let count = self.tabs[idx].page_count();
                let slot = self.pages_drop_slot(drag.cur.0, drag.cur.1, count);
                let target = drop_target(from, slot);
                if from < count && target != from {
                    self.selection = None;
                    if let Some(at) = self.tabs[idx].move_page(from, target as i32 - from as i32) {
                        self.clamp_tab_scroll(idx);
                        self.go_to_page(at);
                        self.autosave_tab(idx);
                    }
                }
                true
            }
        }
    }

    /// Lugar entre hojas (0..=count) donde caería la que se arrastra.
    fn pages_drop_slot(&self, x: f32, y: f32, count: u32) -> u32 {
        let grid = self.pages_grid_rect();
        let row = ((y - grid.y + self.pages_scroll) / PAGES_CELL_H).floor().max(0.0) as u32;
        let col = ((x - grid.x) / PAGES_CELL_W).round().clamp(0.0, PAGES_COLS as f32) as u32;
        (row * PAGES_COLS + col).min(count)
    }

    fn eyedropper_mouse(&mut self, event: MouseEvent) -> bool {
        let Some(ed) = &mut self.eyedropper else { return false };
        match event {
            // Al levantar el dedo llega un movimiento fuera de la ventana: se conserva el punto
            MouseEvent::Move { x, .. } if ed.pick || x < 0.0 => false,
            MouseEvent::Move { x, y } => {
                ed.pos = Some((x, y));
                true
            }
            MouseEvent::Down { x, y } => {
                ed.pos = Some((x, y));
                ed.pressed = true;
                true
            }
            MouseEvent::Up { x, y } => {
                if ed.pressed {
                    ed.pos = Some((x, y));
                    ed.pick = true;
                }
                true
            }
            MouseEvent::RightDown { .. } => self.cancel_eyedropper(),
            _ => {
                ed.pressed = false;
                false
            }
        }
    }

    /// Sale del gotero sin cambiar el color y vuelve al selector.
    fn cancel_eyedropper(&mut self) -> bool {
        self.eyedropper = None;
        self.color_picker.open = true;
        true
    }

    fn page_action(&mut self, action: PageAction) -> bool {
        let Some(idx) = self.active_idx() else { return false };
        self.finish_active_text();
        self.selection = None;
        let tpl = self.default_template;
        let tab = &mut self.tabs[idx];
        let cur = tab.current_page;
        let target = match action {
            PageAction::Insert => Some(tab.insert_page_after(cur, tpl)),
            PageAction::Duplicate => tab.duplicate_page(cur),
            PageAction::Delete => {
                if tab.delete_page(cur) {
                    Some(cur.min(tab.page_count().saturating_sub(1)))
                } else {
                    self.toast(self.lang.tr("El documento necesita al menos una página", "The document needs at least one page"));
                    return true;
                }
            }
            PageAction::MoveUp => tab.move_page(cur, -1),
            PageAction::MoveDown => tab.move_page(cur, 1),
            PageAction::Template => {
                let info = tab.page_info(cur);
                if info.is_some_and(|p| p.source.is_some()) {
                    self.toast(self.lang.tr(
                        "El diseño solo se aplica a hojas en blanco",
                        "Designs only apply to blank sheets",
                    ));
                    return true;
                }
                let next = info.map(|p| p.template.next()).unwrap_or(tpl);
                tab.set_page_template(cur, next).then_some(cur)
            }
        };
        let Some(target) = target else { return false };
        self.clamp_tab_scroll(idx);
        self.go_to_page(target);
        // La miniatura de la página actual queda visible
        let row_y = target as f32 * Self::THUMB_ROW_H;
        let list_h = self.sidebar_list_rect().h;
        if row_y < self.sidebar_scroll || row_y + Self::THUMB_ROW_H > self.sidebar_scroll + list_h {
            self.sidebar_scroll = (row_y - list_h * 0.3).clamp(0.0, self.sidebar_max_scroll());
        }
        self.autosave_tab(idx);
        true
    }

    fn step_text_size(&mut self, up: bool) -> bool {
        let step = if self.text_size >= 24.0 { 4.0 } else { 2.0 };
        self.text_size = (self.text_size + if up { step } else { -step }).clamp(8.0, 96.0);
        let size = self.text_size;
        self.style_active_text(None, None, None, Some(size), None);
        self.save_tool_prefs();
        true
    }

    /// Cambia el estilo del texto que se está editando, o de los cuadros seleccionados.
    fn style_active_text(
        &mut self,
        bold: Option<bool>,
        underline: Option<bool>,
        strikethrough: Option<bool>,
        size: Option<f32>,
        color: Option<u32>,
    ) {
        let Some(idx) = self.active_idx() else { return };
        let tab = &mut self.tabs[idx];
        if tab.text_boxes.is_editing() {
            if tab.text_boxes.style_active(bold, underline, strikethrough, size, color) {
                tab.mark_changed();
            }
            return;
        }
        if let Some(sel) = self.selection.clone()
            && !sel.texts.is_empty()
        {
            let rev = tab.begin_new_revision();
            let texts = tab.text_boxes.restyle(
                &sel.texts,
                color,
                bold,
                underline,
                strikethrough,
                size,
                rev,
                &mut tab.next_uid,
            );
            self.selection = Some(Selection { texts, ..sel });
            self.autosave_tab(idx);
        }
    }

    /// Elegir un color también lo aplica a la selección o al texto en edición.
    fn apply_color(&mut self, hex: u32) {
        self.active_color_hex = hex;
        self.save_tool_prefs();
        let Some(idx) = self.active_idx() else { return };
        if self.tabs[idx].text_boxes.is_editing() {
            self.style_active_text(None, None, None, None, Some(hex));
            return;
        }
        if self.active_tool == Tool::Select
            && let Some(sel) = self.selection.clone()
            && let Some(new_sel) = self.tabs[idx].recolor_selection(&sel, hex)
        {
            self.selection = Some(new_sel);
            self.autosave_tab(idx);
        }
    }

    fn sel_action(&mut self, action: SelAction) -> bool {
        let Some(idx) = self.active_idx() else { return false };
        match action {
            SelAction::Copy | SelAction::Cut => {
                let Some(sel) = self.selection.clone() else { return false };
                self.clipboard = self.tabs[idx].copy_selection(&sel);
                if self.clipboard.images.len() == 1
                    && self.clipboard.strokes.is_empty()
                    && self.clipboard.shapes.is_empty()
                    && self.clipboard.texts.is_empty()
                {
                    let _ = platform::set_clipboard_image_png(&self.clipboard.images[0].png_bytes);
                }
                self.internal_clip_seq = platform::clipboard_seq();
                if action == SelAction::Cut {
                    self.tabs[idx].delete_selection(&sel);
                    self.selection = None;
                    self.autosave_tab(idx);
                }
                true
            }
            SelAction::Paste => {
                if self.clipboard.is_empty() {
                    return false;
                }
                let tab = &self.tabs[idx];
                // Se pega en la página actual; si es otra página, en la misma posición
                let Some(page_id) = tab.page_id(tab.current_page) else { return false };
                let same_page = self.selection.as_ref().is_some_and(|s| s.page_id == page_id);
                let at = if same_page { None } else { self.clipboard.bounds.map(|b| (b.x, b.y)) };
                let clip = self.clipboard.clone();
                let tab = &mut self.tabs[idx];
                self.selection = tab.paste(&clip, page_id, at);
                // La próxima vez se pega un poco más abajo
                if let Some(b) = &mut self.clipboard.bounds
                    && at.is_none()
                {
                    b.x += 18.0;
                    b.y += 18.0;
                }
                self.active_tool = Tool::Select;
                self.autosave_tab(idx);
                true
            }
            SelAction::Duplicate => {
                let Some(sel) = self.selection.clone() else { return false };
                let clip = self.tabs[idx].copy_selection(&sel);
                self.selection = self.tabs[idx].paste(&clip, sel.page_id, None);
                self.autosave_tab(idx);
                true
            }
            SelAction::Delete => {
                let Some(sel) = self.selection.take() else { return false };
                if self.tabs[idx].delete_selection(&sel) {
                    self.autosave_tab(idx);
                }
                true
            }
        }
    }

    // --- Layout de la barra superior de pestañas ---

    fn logo_rect(&self) -> Rect {
        Rect {
            x: 8.0,
            y: TITLE_H + 5.0,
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
        matches!(self.screen, Screen::Notebook(_))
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
                out.push((i, Rect { x, y: TITLE_H + 5.0, w, h: 30.0 }));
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
            out.push((i, Rect { x, y: TITLE_H + 5.0, w: clamped_w, h: 30.0 }));
            x += clamped_w + 6.0;
        }
        (true, out, x)
    }

    fn tab_scroll_left_rect(&self) -> Rect {
        Rect { x: 94.0, y: TITLE_H + 6.0, w: 24.0, h: 28.0 }
    }

    fn tab_scroll_right_rect(&self) -> Rect {
        let (_, _, end_x) = self.visible_tab_slots();
        Rect { x: end_x, y: TITLE_H + 6.0, w: 24.0, h: 28.0 }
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
            y: TITLE_H + 6.0,
            w: 28.0,
            h: 28.0,
        }
    }

    fn export_pdf_btn_rect(&self) -> Rect {
        let save_r = self.save_btn_rect();
        Rect {
            x: (save_r.x - 128.0).max(200.0),
            y: TITLE_H + 6.0,
            w: 120.0,
            h: 28.0,
        }
    }

    fn save_btn_rect(&self) -> Rect {
        let right_offset = if self.active_tab_is_pdf() {
            226.0
        } else {
            120.0
        };
        Rect {
            x: (self.last_width - right_offset).max(200.0),
            y: TITLE_H + 6.0,
            w: 110.0,
            h: 28.0,
        }
    }

    fn present_btn_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - 108.0).max(200.0),
            y: TITLE_H + 6.0,
            w: 98.0,
            h: 28.0,
        }
    }

    fn lang_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - 270.0).max(200.0),
            y: TITLE_H + 6.0,
            w: 38.0,
            h: 28.0,
        }
    }

    fn default_template_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - 224.0).max(200.0),
            y: TITLE_H + 6.0,
            w: 124.0,
            h: 28.0,
        }
    }

    fn theme_rect(&self) -> Rect {
        Rect {
            x: (self.last_width - 92.0).max(200.0),
            y: TITLE_H + 6.0,
            w: 82.0,
            h: 28.0,
        }
    }

    // --- Layout de la isla flotante (pill) centrada: 5 herramientas + separador + Deshacer / Rehacer + Pegar o Capturar ---

    /// Cuando la ventana ocupa menos de 3/4 de la pantalla (o el área del documento es angosta),
    /// ocultamos el texto de las herramientas en la píldora superior para que entre cómodamente.
    fn compact_top_pill(&self) -> bool {
        let mon_w = platform::monitor_logical_width();
        self.last_width < mon_w * 0.75 || self.doc_w() < 840.0
    }

    fn pill_rect(&self) -> Rect {
        let pill_w = if self.compact_top_pill() { 352.0 } else { 712.0 };
        Rect {
            x: (self.doc_x() + (self.doc_w() - pill_w) / 2.0).max(self.doc_x() + 12.0),
            y: HEADER_H + 14.0,
            w: pill_w,
            h: 50.0,
        }
    }

    fn tool_rect(&self, idx: usize) -> Rect {
        let pill = self.pill_rect();
        if self.compact_top_pill() {
            Rect {
                x: pill.x + 8.0 + (idx as f32) * 42.0,
                y: pill.y + 6.0,
                w: 38.0,
                h: 38.0,
            }
        } else {
            Rect {
                x: pill.x + 10.0 + (idx as f32) * 114.0,
                y: pill.y + 6.0,
                w: 108.0,
                h: 38.0,
            }
        }
    }

    fn undo_btn_rect(&self) -> Rect {
        let pill = self.pill_rect();
        let ox = if self.compact_top_pill() { 228.0 } else { 586.0 };
        Rect {
            x: pill.x + ox,
            y: pill.y + 6.0,
            w: 36.0,
            h: 38.0,
        }
    }

    fn redo_btn_rect(&self) -> Rect {
        let pill = self.pill_rect();
        let ox = if self.compact_top_pill() { 266.0 } else { 626.0 };
        Rect {
            x: pill.x + ox,
            y: pill.y + 6.0,
            w: 36.0,
            h: 38.0,
        }
    }

    /// Botón contextual a la derecha de Deshacer/Rehacer: Capturar recorte en PDFs, Pegar en cuadernos.
    fn pill_extra_btn_rect(&self) -> Rect {
        let pill = self.pill_rect();
        let ox = if self.compact_top_pill() { 304.0 } else { 666.0 };
        Rect {
            x: pill.x + ox,
            y: pill.y + 6.0,
            w: 36.0,
            h: 38.0,
        }
    }

    // --- Layout del panel lateral IZQUIERDO ultra-compacto solo íconos (simétrico al dock derecho) ---

    fn left_panel_rect(&self) -> Rect {
        let panel_tool = self.left_panel_tool();
        let mode_count = if panel_tool == Tool::Pen { 3 } else { ALL_SHAPES.len() };
        let preset_count = self.stroke_widths.len();
        let toggle_count = if panel_tool == Tool::Pen { 3 } else { 3 };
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
            x: 16.0 + self.doc_x(),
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
        let mode_count = if self.left_panel_tool() == Tool::Pen { 3 } else { ALL_SHAPES.len() };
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
            y: p.y + p.h - 110.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn toggle_scribble_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + p.h - 76.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn toggle_stabilizer_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect {
            x: p.x + 7.0,
            y: p.y + p.h - 42.0,
            w: 34.0,
            h: 30.0,
        }
    }

    fn spell_bar_rect(&self) -> Rect {
        let w = 420.0_f32.min((self.doc_w() - 32.0).max(260.0));
        Rect {
            x: (self.doc_x() + (self.doc_w() - w) * 0.5).max(16.0),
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

    fn toggle_shape_fill_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect { x: p.x + 7.0, y: p.y + p.h - 110.0, w: 34.0, h: 30.0 }
    }

    fn toggle_shape_dash_rect(&self) -> Rect {
        let p = self.left_panel_rect();
        Rect { x: p.x + 7.0, y: p.y + p.h - 76.0, w: 34.0, h: 30.0 }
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
            y: ((self.last_height - h) * 0.5).max(HEADER_H + 72.0),
            w: 46.0,
            h,
        }
    }

    // --- Layout de la barra discreta en Modo Presentación ---

    fn present_bar_rect(&self) -> Rect {
        let w = 226.0;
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

    fn present_exit_rect(&self) -> Rect {
        let b = self.present_bar_rect();
        Rect { x: b.x + 150.0, y: b.y + 4.0, w: 68.0, h: 28.0 }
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

    // --- Layout de la píldora inferior de navegación ---

    fn nav_pill_rect(&self) -> Rect {
        let w = 458.0;
        Rect {
            x: (self.doc_x() + (self.doc_w() - w) / 2.0).max(16.0),
            y: (self.last_height - 54.0).max(140.0),
            w,
            h: 38.0,
        }
    }

    /// Primer botón de la isla: panel lateral en los PDFs, gestor de páginas en los cuadernos.
    fn nav_sidebar_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 6.0, y: n.y + 5.0, w: 30.0, h: 28.0 }
    }

    fn nav_prev_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 44.0, y: n.y + 5.0, w: 28.0, h: 28.0 }
    }

    /// Indicador de página: clic para escribir a qué página ir (también `Ctrl+G`).
    fn nav_page_label_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 74.0, y: n.y + 5.0, w: 92.0, h: 28.0 }
    }

    fn nav_next_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 168.0, y: n.y + 5.0, w: 28.0, h: 28.0 }
    }

    fn nav_zoom_out_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 214.0, y: n.y + 5.0, w: 28.0, h: 28.0 }
    }

    fn nav_zoom_in_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 296.0, y: n.y + 5.0, w: 28.0, h: 28.0 }
    }

    fn nav_fit_width_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 340.0, y: n.y + 5.0, w: 54.0, h: 28.0 }
    }

    fn nav_fit_height_rect(&self) -> Rect {
        let n = self.nav_pill_rect();
        Rect { x: n.x + 398.0, y: n.y + 5.0, w: 52.0, h: 28.0 }
    }

    // --- Layout del gestor de páginas ---

    fn pages_content_h(&self) -> f32 {
        let count = self.active_idx().map_or(0, |i| self.tabs[i].page_count());
        // La última celda es "agregar hoja"
        (count + 1).div_ceil(PAGES_COLS) as f32 * PAGES_CELL_H
    }

    fn pages_panel_rect(&self) -> Rect {
        let nav = self.nav_pill_rect();
        let bottom = nav.y - 10.0;
        let room = bottom - (HEADER_H + 76.0) - PAGES_HEAD_H - PAGES_FOOT_H;
        // Dos filas y media: la mitad cortada avisa que hay más
        let grid_h = self.pages_content_h().min(PAGES_CELL_H * 2.5).min(room.max(PAGES_CELL_H));
        let (w, h) = (PAGES_CELL_W * PAGES_COLS as f32 + PAGES_PAD * 2.0, grid_h + PAGES_HEAD_H + PAGES_FOOT_H);
        Rect { x: (nav.x + (nav.w - w) * 0.5).max(8.0), y: bottom - h, w, h }
    }

    fn pages_grid_rect(&self) -> Rect {
        let p = self.pages_panel_rect();
        Rect {
            x: p.x + PAGES_PAD,
            y: p.y + PAGES_HEAD_H,
            w: p.w - PAGES_PAD * 2.0,
            h: p.h - PAGES_HEAD_H - PAGES_FOOT_H,
        }
    }

    fn pages_max_scroll(&self) -> f32 {
        (self.pages_content_h() - self.pages_grid_rect().h).max(0.0)
    }

    /// Celda `i` de la grilla (con el desplazamiento aplicado).
    fn pages_cell_rect(&self, i: u32) -> Rect {
        let g = self.pages_grid_rect();
        Rect {
            x: g.x + (i % PAGES_COLS) as f32 * PAGES_CELL_W,
            y: g.y + (i / PAGES_COLS) as f32 * PAGES_CELL_H - self.pages_scroll,
            w: PAGES_CELL_W,
            h: PAGES_CELL_H,
        }
    }

    fn pages_insert_rect(&self) -> Rect {
        let p = self.pages_panel_rect();
        Rect { x: p.x + p.w - PAGES_PAD - 116.0, y: p.y + 11.0, w: 116.0, h: 32.0 }
    }

    /// Acciones del pie, sobre la hoja actual.
    fn pages_footer(&self) -> [(PageAction, Rect); 5] {
        let p = self.pages_panel_rect();
        let y = p.y + p.h - PAGES_FOOT_H + 11.0;
        let mut x = p.x + PAGES_PAD;
        [
            (PageAction::Duplicate, 112.0),
            (PageAction::Template, 100.0),
            (PageAction::MoveUp, 44.0),
            (PageAction::MoveDown, 44.0),
            (PageAction::Delete, 100.0),
        ]
        .map(|(action, w)| {
            // "Borrar" va contra el borde derecho, lejos del resto
            let bx = if action == PageAction::Delete { p.x + p.w - PAGES_PAD - w } else { x };
            x += w + 6.0;
            (action, Rect { x: bx, y, w, h: 32.0 })
        })
    }

    fn pages_hit(&self, x: f32, y: f32) -> Option<HoverTarget> {
        if !self.pages_visible() || !self.pages_panel_rect().contains(x, y) {
            return None;
        }
        if self.pages_insert_rect().contains(x, y) {
            return Some(HoverTarget::PageAct(PageAction::Insert));
        }
        if let Some((action, _)) = self.pages_footer().into_iter().find(|(_, r)| r.contains(x, y)) {
            return Some(HoverTarget::PageAct(action));
        }
        let grid = self.pages_grid_rect();
        if grid.contains(x, y) {
            let count = self.active_idx().map_or(0, |i| self.tabs[i].page_count());
            let col = ((x - grid.x) / PAGES_CELL_W).floor().clamp(0.0, (PAGES_COLS - 1) as f32) as u32;
            let row = ((y - grid.y + self.pages_scroll) / PAGES_CELL_H).floor().max(0.0) as u32;
            match row * PAGES_COLS + col {
                i if i < count => return Some(HoverTarget::PagesThumb(i)),
                i if i == count => return Some(HoverTarget::PagesAdd),
                _ => {}
            }
        }
        Some(HoverTarget::PagesPanel)
    }

    // --- Panel lateral de páginas / índice / búsqueda ---

    fn sidebar_rect(&self) -> Rect {
        Rect { x: 0.0, y: HEADER_H, w: SIDEBAR_W, h: (self.last_height - HEADER_H).max(100.0) }
    }

    fn sidebar_tab_rect(&self, i: usize) -> Rect {
        let w = (SIDEBAR_W - 16.0) / 3.0;
        Rect { x: 8.0 + i as f32 * w, y: HEADER_H + 8.0, w: w - 4.0, h: 28.0 }
    }

    /// Zona con scroll del panel lateral (debajo de las pestañas y del buscador).
    fn sidebar_list_rect(&self) -> Rect {
        let top = HEADER_H + 44.0 + if self.side_tab == SideTab::Search { 40.0 } else { 0.0 };
        let bottom_pad = if self.side_tab == SideTab::Pages { 84.0 } else { 8.0 };
        Rect { x: 0.0, y: top, w: SIDEBAR_W, h: (self.last_height - top - bottom_pad).max(40.0) }
    }

    fn sidebar_search_rect(&self) -> Rect {
        Rect { x: 10.0, y: HEADER_H + 44.0, w: SIDEBAR_W - 20.0, h: 30.0 }
    }

    const THUMB_ROW_H: f32 = 168.0;
    const LIST_ROW_H: f32 = 30.0;
    const HIT_ROW_H: f32 = 52.0;

    /// Rectángulo de la miniatura `i` (sin recortar por el scroll).
    fn sidebar_thumb_rect(&self, tab: &NotebookTab, i: u32) -> Rect {
        let list = self.sidebar_list_rect();
        let (pw, ph) = tab.layout.page_size(i);
        let max_w = SIDEBAR_W - 72.0;
        let max_h = Self::THUMB_ROW_H - 30.0;
        let k = (max_w / pw.max(1.0)).min(max_h / ph.max(1.0));
        let (w, h) = (pw * k, ph * k);
        let row_y = list.y + i as f32 * Self::THUMB_ROW_H - self.sidebar_scroll;
        Rect { x: (SIDEBAR_W - w) * 0.5, y: row_y + 6.0, w, h }
    }

    fn sidebar_row_rect(&self, i: usize, row_h: f32) -> Rect {
        let list = self.sidebar_list_rect();
        Rect { x: 8.0, y: list.y + i as f32 * row_h - self.sidebar_scroll, w: SIDEBAR_W - 16.0, h: row_h - 4.0 }
    }

    fn sidebar_content_h(&self) -> f32 {
        let Some(idx) = self.active_idx() else { return 0.0 };
        let tab = &self.tabs[idx];
        match self.side_tab {
            SideTab::Pages => tab.page_count() as f32 * Self::THUMB_ROW_H,
            SideTab::Outline => {
                tab.pdf_info.as_ref().map(|i| i.outline.len()).unwrap_or(0) as f32 * Self::LIST_ROW_H
            }
            SideTab::Search => self.search_hits.len() as f32 * Self::HIT_ROW_H,
        }
    }

    fn sidebar_max_scroll(&self) -> f32 {
        (self.sidebar_content_h() - self.sidebar_list_rect().h).max(0.0)
    }

    const PAGE_ACTIONS: [PageAction; 6] = [
        PageAction::Insert,
        PageAction::Duplicate,
        PageAction::Delete,
        PageAction::MoveUp,
        PageAction::MoveDown,
        PageAction::Template,
    ];

    fn page_action_rect(&self, i: usize) -> Rect {
        let w = (SIDEBAR_W - 20.0) / 3.0;
        let (col, row) = (i % 3, i / 3);
        Rect {
            x: 10.0 + col as f32 * w,
            y: self.last_height - 80.0 + row as f32 * 36.0,
            w: w - 4.0,
            h: 32.0,
        }
    }

    // --- Diálogo de exportación a PDF ---

    fn export_dialog_rect(&self) -> Rect {
        let (w, h) = (420.0, 258.0);
        Rect { x: (self.last_width - w) * 0.5, y: (self.last_height - h) * 0.5, w, h }
    }

    fn export_option_rect(&self, i: usize) -> Rect {
        let m = self.export_dialog_rect();
        Rect { x: m.x + 20.0, y: m.y + 54.0 + i as f32 * 34.0, w: m.w - 40.0, h: 30.0 }
    }

    fn export_range_input_rect(&self) -> Rect {
        let r = self.export_option_rect(2);
        Rect { x: r.x + 150.0, y: r.y + 2.0, w: r.w - 152.0, h: r.h - 4.0 }
    }

    fn export_print_rect(&self) -> Rect {
        self.export_option_rect(3)
    }

    fn export_cancel_rect(&self) -> Rect {
        let m = self.export_dialog_rect();
        Rect { x: m.x + m.w - 216.0, y: m.y + m.h - 48.0, w: 96.0, h: 32.0 }
    }

    fn export_ok_rect(&self) -> Rect {
        let m = self.export_dialog_rect();
        Rect { x: m.x + m.w - 112.0, y: m.y + m.h - 48.0, w: 92.0, h: 32.0 }
    }

    // --- Layout adaptable de la pantalla de Inicio (Home): tarjetas (1 fila o 2x2) + Carpetas + Abiertos/Recientes ---

    fn home_content_w(&self) -> f32 {
        (self.last_width - 40.0).clamp(360.0, 700.0)
    }

    fn home_compact(&self) -> bool {
        self.home_content_w() < 620.0
    }

    fn home_origin_x(&self) -> f32 {
        ((self.last_width - self.home_content_w()) * 0.5).max(20.0)
    }

    fn home_folders_w(&self) -> f32 {
        if self.home_content_w() < 540.0 { 138.0 } else { 184.0 }
    }

    fn home_col_gap(&self) -> f32 {
        if self.home_content_w() < 540.0 { 14.0 } else { 24.0 }
    }

    fn home_right_x(&self) -> f32 {
        self.home_origin_x() + self.home_folders_w() + self.home_col_gap()
    }

    fn home_right_w(&self) -> f32 {
        (self.home_content_w() - self.home_folders_w() - self.home_col_gap()).max(180.0)
    }

    fn home_body_y(&self) -> f32 {
        if self.home_compact() { 326.0 } else { 288.0 }
    }

    fn home_action_rects(&self) -> (Rect, Rect, Rect, Rect) {
        let ox = self.home_origin_x();
        let cw = self.home_content_w();
        if self.home_compact() {
            let gap = 10.0;
            let w = (cw - gap) * 0.5;
            let h = 62.0;
            let y1 = 180.0;
            let y2 = y1 + h + gap;
            (
                Rect { x: ox, y: y1, w, h },
                Rect { x: ox + w + gap, y: y1, w, h },
                Rect { x: ox, y: y2, w, h },
                Rect { x: ox + w + gap, y: y2, w, h },
            )
        } else {
            let gap = if cw >= 690.0 { 17.0 } else { 10.0 };
            let small_gap = 10.0;
            let small_w = if cw >= 690.0 { 106.0 } else { 90.0 };
            let big_w = ((cw - small_w * 2.0 - gap * 2.0 - small_gap) * 0.5).max(160.0);
            let y = 184.0;
            let h = 84.0;
            (
                Rect { x: ox, y, w: big_w, h },
                Rect { x: ox + big_w + gap, y, w: big_w, h },
                Rect { x: ox + (big_w + gap) * 2.0, y, w: small_w, h },
                Rect { x: ox + (big_w + gap) * 2.0 + small_w + small_gap, y, w: small_w, h },
            )
        }
    }

    fn home_new_card(&self) -> Rect {
        self.home_action_rects().0
    }

    fn home_pdf_card(&self) -> Rect {
        self.home_action_rects().1
    }

    fn home_import_card(&self) -> Rect {
        self.home_action_rects().2
    }

    fn home_export_card(&self) -> Rect {
        self.home_action_rects().3
    }

    fn home_folder_all_rect(&self) -> Rect {
        Rect {
            x: self.home_origin_x(),
            y: self.home_body_y() + 30.0,
            w: self.home_folders_w(),
            h: 32.0,
        }
    }

    fn home_tree_row_rect(&self, slot: usize) -> Rect {
        Rect {
            x: self.home_origin_x(),
            y: self.home_body_y() + 66.0 + (slot as f32) * 32.0,
            w: self.home_folders_w(),
            h: 28.0,
        }
    }

    fn home_new_folder_rect(&self) -> Rect {
        let rows = self.visible_folder_tree().len();
        Rect {
            x: self.home_origin_x(),
            y: self.home_body_y() + 66.0 + (rows as f32) * 32.0 + 6.0,
            w: self.home_folders_w(),
            h: 30.0,
        }
    }

    fn home_folder_back_rect(&self) -> Rect {
        let rx = self.home_right_x();
        let rw = self.home_right_w();
        Rect { x: rx + rw - 80.0, y: self.home_body_y() - 4.0, w: 80.0, h: 26.0 }
    }

    /// Desplazamiento vertical de la columna derecha del Inicio (solo dentro de una carpeta).
    fn home_col_scroll(&self) -> f32 {
        if self.selected_folder.is_some() { self.home_scroll } else { 0.0 }
    }

    fn home_recents_count(&self) -> usize {
        if self.selected_folder.is_some() {
            self.recents.len()
        } else {
            self.recents.len().min(HOME_RECENTS_ROOT)
        }
    }

    fn home_max_scroll(&self) -> f32 {
        if self.selected_folder.is_none() {
            return 0.0;
        }
        let bottom = self.home_recents_start_y() + self.home_recents_count() as f32 * 44.0;
        (bottom - (self.last_height - 24.0)).max(0.0)
    }

    fn home_subfolder_card(&self, slot: usize) -> Rect {
        Rect {
            x: self.home_right_x(),
            y: self.home_body_y() + 30.0 + (slot as f32) * 44.0 - self.home_col_scroll(),
            w: self.home_right_w(),
            h: 38.0,
        }
    }

    fn home_tab_card(&self, slot: usize) -> Rect {
        let sub_offset = if self.selected_folder.is_some() {
            (self.direct_subfolders().len() as f32) * 44.0
        } else {
            0.0
        };
        Rect {
            x: self.home_right_x(),
            y: self.home_body_y() + 30.0 + sub_offset + (slot as f32) * 44.0 - self.home_col_scroll(),
            w: self.home_right_w(),
            h: 38.0,
        }
    }

    fn home_recents_start_y(&self) -> f32 {
        let list_y = self.home_body_y() + 30.0;
        if self.selected_folder.is_some() {
            let subs = self.direct_subfolders().len() as f32;
            let tabs = self.visible_home_tab_indices().len() as f32;
            list_y + (subs + tabs) * 44.0
        } else {
            let tabs_h = (self.visible_home_tab_indices().len().max(1) as f32) * 44.0;
            list_y + tabs_h + 36.0
        }
    }

    fn home_recent_card(&self, idx: usize) -> Rect {
        Rect {
            x: self.home_right_x(),
            y: self.home_recents_start_y() + (idx as f32) * 44.0 - self.home_col_scroll(),
            w: self.home_right_w(),
            h: 38.0,
        }
    }

    // --- Hit-testing ---

    fn sidebar_hit(&self, x: f32, y: f32) -> Option<HoverTarget> {
        for (i, t) in [SideTab::Pages, SideTab::Outline, SideTab::Search].into_iter().enumerate() {
            if self.sidebar_tab_rect(i).contains(x, y) {
                return Some(HoverTarget::SidebarTab(t));
            }
        }
        let idx = self.active_idx()?;
        let tab = &self.tabs[idx];
        if self.side_tab == SideTab::Pages {
            for (i, a) in Self::PAGE_ACTIONS.iter().enumerate() {
                if self.page_action_rect(i).contains(x, y) {
                    return Some(HoverTarget::PageAct(*a));
                }
            }
        }
        if self.side_tab == SideTab::Search && self.sidebar_search_rect().contains(x, y) {
            return Some(HoverTarget::SidebarSearchBox);
        }
        let list = self.sidebar_list_rect();
        if !list.contains(x, y) {
            return None;
        }
        let rel = y - list.y + self.sidebar_scroll;
        match self.side_tab {
            SideTab::Pages => {
                let i = (rel / Self::THUMB_ROW_H).floor();
                (i >= 0.0 && (i as u32) < tab.page_count()).then_some(HoverTarget::SidebarThumb(i as u32))
            }
            SideTab::Outline => {
                let i = (rel / Self::LIST_ROW_H).floor() as usize;
                let n = tab.pdf_info.as_ref().map(|p| p.outline.len()).unwrap_or(0);
                (rel >= 0.0 && i < n).then_some(HoverTarget::SidebarOutline(i))
            }
            SideTab::Search => {
                let i = (rel / Self::HIT_ROW_H).floor() as usize;
                (rel >= 0.0 && i < self.search_hits.len()).then_some(HoverTarget::SidebarSearchHit(i))
            }
        }
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<HoverTarget> {
        let exact = self.hit_exact(x, y);
        if !self.touching {
            return exact;
        }
        match exact {
            // Con el dedo no se ve la "×": tocar un color siempre lo elige
            Some(HoverTarget::ColorDelete(i)) => return Some(HoverTarget::Color(i)),
            Some(HoverTarget::Tab(i)) => {
                let near_close = self.visible_tab_slots().1.into_iter().any(|(t, r)| {
                    t == i && x >= r.x + r.w - TOUCH_CLOSE_W.min(r.w * 0.4)
                });
                return Some(if near_close { HoverTarget::TabClose(i) } else { HoverTarget::Tab(i) });
            }
            Some(h) => return Some(h),
            None => {}
        }
        // Toque entre botones o en el borde de una isla: vale el control más cercano
        let on_ui = self.active_idx().is_some_and(|i| self.is_over_ui(i, x, y));
        if !on_ui || self.color_picker.open {
            return None;
        }
        touch_probes(x, y).find_map(|(px, py)| match self.hit_exact(px, py) {
            Some(HoverTarget::ColorDelete(i)) => Some(HoverTarget::Color(i)),
            // Cerrar algo por aproximación sería peor que no responder
            Some(HoverTarget::TabClose(_) | HoverTarget::WinClose) => None,
            hit => hit,
        })
    }

    fn hit_exact(&self, x: f32, y: f32) -> Option<HoverTarget> {
        if self.presentation_mode {
            if self.present_prev_rect().contains(x, y) {
                return Some(HoverTarget::PrevPage);
            }
            if self.present_next_rect().contains(x, y) {
                return Some(HoverTarget::NextPage);
            }
            if self.present_exit_rect().contains(x, y) {
                return Some(HoverTarget::PresentExit);
            }
            return None;
        }

        // 0. Botones de ventana en la barra de título personalizada (Minimizar / Maximizar / Cerrar)
        if self.win_close_rect().contains(x, y) {
            return Some(HoverTarget::WinClose);
        }
        if self.win_maximize_rect().contains(x, y) {
            return Some(HoverTarget::WinMaximize);
        }
        if self.win_minimize_rect().contains(x, y) {
            return Some(HoverTarget::WinMinimize);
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
        if matches!(self.screen, Screen::Notebook(_)) && self.export_pdf_btn_rect().contains(x, y) {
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
                if let Some(part) = self.color_picker.part_at(self.last_width, self.last_height, x, y) {
                    return Some(HoverTarget::Picker(part));
                }
                if let Some(hit) = self.pages_hit(x, y) {
                    return Some(hit);
                }
                if self.sidebar_visible() && x < SIDEBAR_W {
                    return self.sidebar_hit(x, y);
                }
                if self.nav_sidebar_rect().contains(x, y) {
                    return Some(if self.active_tab_is_pdf() {
                        HoverTarget::SidebarToggle
                    } else {
                        HoverTarget::PagesToggle
                    });
                }
                if self.nav_page_label_rect().contains(x, y) {
                    return Some(HoverTarget::PageLabel);
                }
                if self.show_aux_panel() {
                    for (i, item) in self.aux_items().into_iter().enumerate() {
                        if self.aux_item_rect(i).contains(x, y) {
                            return Some(item);
                        }
                    }
                }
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
                    } else if self.active_tool == Tool::Shapes {
                        for (i, &kind) in ALL_SHAPES.iter().enumerate() {
                            if self.shape_option_rect(i).contains(x, y) {
                                return Some(HoverTarget::ShapeOption(kind));
                            }
                        }
                        if self.toggle_auto_shape_rect().contains(x, y) {
                            return Some(HoverTarget::ToggleAutoShapeSnap);
                        }
                        if self.toggle_shape_fill_rect().contains(x, y) {
                            return Some(HoverTarget::ShapeFillToggle);
                        }
                        if self.toggle_shape_dash_rect().contains(x, y) {
                            return Some(HoverTarget::ShapeDashToggle);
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
                if self.pill_extra_btn_rect().contains(x, y) {
                    return Some(if self.active_tab_is_pdf() {
                        HoverTarget::CaptureBtn
                    } else {
                        HoverTarget::PasteBtn
                    });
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
                for i in 0..self.home_recents_count() {
                    let r = self.home_recent_card(i);
                    if r.y >= self.home_body_y() - 2.0 && r.contains(x, y) {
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
        let changed = self.handle_mouse(event);
        // Al levantar el dedo de la interfaz, la ventana manda un movimiento fuera del área
        if matches!(event, MouseEvent::Cancel) || matches!(event, MouseEvent::Move { x, .. } if x < 0.0) {
            self.touching = false;
        }
        changed
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> bool {
        // Con el gotero se puede seguir desplazando la hoja; todo lo demás es para elegir el color
        if self.eyedropper.is_some()
            && !matches!(event, MouseEvent::Wheel { .. } | MouseEvent::HWheel { .. })
        {
            return self.eyedropper_mouse(event);
        }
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

        if self.export_dialog.is_some() {
            return match event {
                MouseEvent::Down { x, y } => self.export_dialog_click(x, y),
                MouseEvent::Move { x, y } => {
                    let next = self.export_dialog_rect().contains(x, y).then_some(HoverTarget::PageLabel);
                    let changed = next != self.hover;
                    self.hover = next;
                    changed
                }
                _ => false,
            };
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
                                if tab.is_pristine() {
                                    tab.page_template = tpl;
                                    tab.page_paper = paper;
                                    for v in &mut tab.page_versions {
                                        for p in &mut v.pages {
                                            p.template = tpl;
                                        }
                                    }
                                }
                            }
                            let (tl, pl) = if self.lang == Lang::Es {
                                (tpl.label(), paper.label())
                            } else {
                                (tpl.label_en(), paper.label_en())
                            };
                            self.toast(format!("{}: {tl} ({pl})", self.lang.tr("Diseño guardado", "Design saved")));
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
                            self.export_zip(items);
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
                if self.page_drag.is_some() {
                    return self.drag_pages(x, y);
                }
                if self.color_picker.is_dragging()
                    && let ColorPickerAction::Changed(hex) =
                        self.color_picker
                            .on_move(self.last_width, self.last_height, x, y)
                    {
                        self.active_color_hex = hex;
                        return true;
                    }
                let next = self.hit_test(x, y);
                if next != self.hover {
                    self.hover = next;
                    return true;
                }
                false
            }
            MouseEvent::Down { x, y } => match self.hit_test(x, y) {
                Some(HoverTarget::Picker(_)) => {
                    match self
                        .color_picker
                        .on_down(self.last_width, self.last_height, x, y)
                    {
                        ColorPickerAction::Changed(hex) => {
                            self.active_color_hex = hex;
                            true
                        }
                        ColorPickerAction::AddPreset(hex) => {
                            if !self.preset_colors.contains(&hex) && self.preset_colors.len() < MAX_PRESETS {
                                self.preset_colors.push(hex);
                            }
                            self.apply_color(hex);
                            self.save_tool_prefs();
                            true
                        }
                        ColorPickerAction::Pick(hex) => {
                            self.apply_color(hex);
                            true
                        }
                        ColorPickerAction::Eyedropper => {
                            self.color_picker.open = false;
                            self.capture_mode = false;
                            self.capture_drag = None;
                            self.hover = None;
                            self.eyedropper = Some(Eyedropper::default());
                            true
                        }
                        ColorPickerAction::None => false,
                    }
                }
                Some(HoverTarget::ExportPdfBtn) => self.export_current_pdf(),
                Some(HoverTarget::SidebarToggle) => {
                    if !self.active_tab_is_pdf() {
                        return false;
                    }
                    self.sidebar_open = !self.sidebar_open;
                    self.sidebar_scroll = 0.0;
                    if let Some(idx) = self.active_idx() {
                        self.clamp_tab_scroll(idx);
                        if self.sidebar_visible() && self.side_tab != SideTab::Pages {
                            self.ensure_pdf_info(idx);
                        }
                    }
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::SidebarTab(t)) => {
                    self.side_tab = t;
                    self.sidebar_scroll = 0.0;
                    self.text_focus = (t == SideTab::Search).then_some(TextFocus::Search);
                    if t != SideTab::Pages
                        && let Some(idx) = self.active_idx()
                    {
                        self.ensure_pdf_info(idx);
                    }
                    true
                }
                Some(HoverTarget::SidebarThumb(i)) => self.go_to_page(i),
                Some(HoverTarget::SidebarOutline(i)) => {
                    let target = self.active_idx().and_then(|idx| {
                        let tab = &self.tabs[idx];
                        let item = tab.pdf_info.as_ref()?.outline.get(i)?.clone();
                        Self::index_of_source(tab, item.page)
                    });
                    target.is_some_and(|p| self.go_to_page(p))
                }
                Some(HoverTarget::SidebarSearchBox) => {
                    self.text_focus = Some(TextFocus::Search);
                    true
                }
                Some(HoverTarget::SidebarSearchHit(i)) => {
                    self.search_index = i;
                    self.go_to_search_hit()
                }
                Some(HoverTarget::PageAct(a)) => self.page_action(a),
                Some(HoverTarget::PagesToggle) => self.toggle_pages(),
                Some(HoverTarget::PagesAdd) => {
                    let Some(idx) = self.active_idx() else { return false };
                    self.selection = None;
                    let at = self.tabs[idx].append_page();
                    self.autosave_tab(idx);
                    self.go_to_page(at)
                }
                Some(target @ (HoverTarget::PagesThumb(_) | HoverTarget::PagesPanel)) => {
                    let from = if let HoverTarget::PagesThumb(i) = target { Some(i) } else { None };
                    self.page_drag = Some(PageDrag {
                        from,
                        start: (x, y),
                        cur: (x, y),
                        since: Instant::now(),
                        mode: PageDragMode::Pending,
                    });
                    false
                }
                Some(HoverTarget::PageLabel) => {
                    self.text_focus = Some(TextFocus::GoToPage);
                    self.goto_text.clear();
                    true
                }
                Some(HoverTarget::TextBold) => {
                    self.text_bold = !self.text_bold;
                    let bold = self.text_bold;
                    self.style_active_text(Some(bold), None, None, None, None);
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::TextUnderline) => {
                    self.text_underline = !self.text_underline;
                    let underline = self.text_underline;
                    self.style_active_text(None, Some(underline), None, None, None);
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::TextStrikethrough) => {
                    self.text_strikethrough = !self.text_strikethrough;
                    let strikethrough = self.text_strikethrough;
                    self.style_active_text(None, None, Some(strikethrough), None, None);
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::TextSizeUp) => self.step_text_size(true),
                Some(HoverTarget::TextSizeDown) => self.step_text_size(false),
                Some(HoverTarget::EraserMode(partial)) => {
                    self.partial_eraser = partial;
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::ShapeFillToggle) => {
                    self.shape_fill = !self.shape_fill;
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::ShapeDashToggle) => {
                    self.shape_dashed = !self.shape_dashed;
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::Sel(a)) => self.sel_action(a),
                Some(HoverTarget::SaveBtn) => self.save_current_notebook(),
                Some(HoverTarget::PresentBtn) | Some(HoverTarget::PresentExit) => {
                    self.toggle_presentation_mode()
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
                Some(HoverTarget::WinMinimize) => {
                    platform::send_window_command(WindowCommand::Minimize);
                    self.hover = None;
                    true
                }
                Some(HoverTarget::WinMaximize) => {
                    platform::send_window_command(WindowCommand::ToggleMaximize);
                    true
                }
                Some(HoverTarget::WinClose) => {
                    platform::send_window_command(WindowCommand::Close);
                    true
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
                        self.switch_to_tab(idx);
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
                    self.home_scroll = 0.0;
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
                    self.open_documents_dialog();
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
                    self.home_scroll = 0.0;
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
                    platform::set_dialog_language_spanish(self.lang == Lang::Es);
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
                    platform::set_window_dark_mode(self.theme.is_dark);
                    if let Some(lib) = &self.library {
                        lib.set_pref("ui_theme", if self.theme.is_dark { "dark" } else { "light" });
                    }
                    true
                }
                Some(HoverTarget::Tool(tool)) => {
                    self.finish_active_text();
                    self.selection = None;
                    self.select_gesture = None;
                    self.capture_mode = false;
                    self.capture_drag = None;
                    let prev_left = self.show_left_panel();
                    let prev_aux = self.show_aux_panel();
                    let prev_right = self.show_right_colors();
                    let prev_tool = self.active_tool;
                    if matches!(tool, Tool::Pen | Tool::Shapes) {
                        self.last_left_tool = tool;
                    } else if matches!(tool, Tool::Text | Tool::Eraser) {
                        self.last_aux_tool = tool;
                        self.last_aux_items = self.aux_items_for(tool);
                    }
                    self.active_tool = tool;
                    self.color_picker.open = false;
                    self.pages_open = false;
                    // Dispara animación de entrada suave al aparecer o cambiar el panel izquierdo/auxiliar
                    if self.show_left_panel() {
                        if !prev_left || prev_tool != tool {
                            self.left_anim = 0.0;
                        }
                        self.aux_anim = 0.0;
                    } else if self.show_aux_panel() {
                        if !prev_aux || prev_tool != tool {
                            self.aux_anim = 0.0;
                        }
                        self.left_anim = 0.0;
                    }
                    if self.show_right_colors() && !prev_right {
                        self.right_anim = 0.0;
                    }
                    true
                }
                Some(HoverTarget::UndoBtn) => self.undo_active(),
                Some(HoverTarget::RedoBtn) => self.redo_active(),
                Some(HoverTarget::PasteBtn) => {
                    if !self.paste_any() {
                        self.toast(self.lang.tr(
                            "No hay nada en el portapapeles para pegar",
                            "Nothing in clipboard to paste",
                        ));
                    }
                    true
                }
                Some(HoverTarget::CaptureBtn) => {
                    if !self.active_tab_is_pdf() {
                        return false;
                    }
                    self.finish_active_text();
                    self.selection = None;
                    self.select_gesture = None;
                    self.capture_drag = None;
                    self.capture_mode = !self.capture_mode;
                    if self.capture_mode {
                        self.toast(self.lang.tr(
                            "Arrastrá sobre el PDF para capturar un recorte (Esc para salir)",
                            "Drag over the PDF to capture a snip (Esc to cancel)",
                        ));
                    }
                    true
                }
                Some(HoverTarget::Color(idx)) => {
                    if let Some(&hex) = self.preset_colors.get(idx) {
                        self.apply_color(hex);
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
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::ShapeOption(kind)) => {
                    self.active_shape = kind;
                    self.active_tool = Tool::Shapes;
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::WidthPreset(idx)) => {
                    if let Some(&w) = self.stroke_widths.get(idx) {
                        self.active_stroke_width = w;
                    }
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::WidthDec) => {
                    self.active_stroke_width = (self.active_stroke_width - 0.5).clamp(0.5, 16.0);
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::WidthInc) => {
                    self.active_stroke_width = (self.active_stroke_width + 0.5).clamp(0.5, 16.0);
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::WidthSave) => {
                    let w = (self.active_stroke_width * 2.0).round() / 2.0;
                    if self.stroke_widths.len() < 8
                        && !self.stroke_widths.iter().any(|&v| (v - w).abs() < 0.05)
                    {
                        self.stroke_widths.push(w);
                    }
                    self.save_tool_prefs();
                    true
                }
                Some(HoverTarget::ToggleAutoStraighten) => {
                    self.auto_straighten_enabled = !self.auto_straighten_enabled;
                    self.save_tool_prefs();
                    self.toast_assist(
                        self.auto_straighten_enabled,
                        self.lang.tr("Auto-recta", "Auto-straighten"),
                        self.lang.tr("mantené quieto el lápiz al final para enderezar", "hold the pen still at the end to straighten"),
                    );
                    true
                }
                Some(HoverTarget::ToggleScribbleErase) => {
                    self.scribble_erase_enabled = !self.scribble_erase_enabled;
                    self.save_tool_prefs();
                    self.toast_assist(
                        self.scribble_erase_enabled,
                        self.lang.tr("Tachar para borrar", "Scribble to erase"),
                        self.lang.tr("garabateá encima de algo para borrarlo", "scribble over something to erase it"),
                    );
                    true
                }
                Some(HoverTarget::ToggleStabilizer) => {
                    self.stabilizer_enabled = !self.stabilizer_enabled;
                    self.save_tool_prefs();
                    self.toast_assist(
                        self.stabilizer_enabled,
                        self.lang.tr("Estabilizador", "Stabilizer"),
                        self.lang.tr("suaviza el temblor de la mano", "smooths out hand tremor"),
                    );
                    true
                }
                Some(HoverTarget::SpellSuggestion(idx)) => self.apply_spell_suggestion(idx),
                Some(HoverTarget::ToggleAutoShapeSnap) => {
                    self.auto_shape_snap_enabled = !self.auto_shape_snap_enabled;
                    self.save_tool_prefs();
                    self.toast_assist(
                        self.auto_shape_snap_enabled,
                        self.lang.tr("Auto-forma", "Shape snap"),
                        self.lang.tr("mantené quieto para ajustar la forma", "hold still to snap the shape"),
                    );
                    true
                }
                Some(HoverTarget::PrevPage) => self.step_page(-1),
                Some(HoverTarget::NextPage) => self.step_page(1),
                Some(HoverTarget::ZoomOut) => self.step_zoom(-0.15),
                Some(HoverTarget::ZoomIn) => self.step_zoom(0.15),
                Some(HoverTarget::FitWidth) => self.fit_width(),
                Some(HoverTarget::FitHeight) => self.fit_height(),
                None => {
                    let mut changed = self.text_focus.take().is_some();
                    if self.pages_open {
                        self.pages_open = false;
                        changed = true;
                    }
                    if self.color_picker.open {
                        self.color_picker.open = false;
                        changed = true;
                    }
                    changed
                }
            },
            MouseEvent::Up { x, y } => {
                self.color_picker.on_up();
                if let Some(drag) = self.page_drag.take() {
                    let changed = self.end_pages_drag(drag);
                    self.hover = self.hit_test(x, y);
                    return changed;
                }
                if let Some(drag) = self.home_drag.take() {
                    if !drag.dragging {
                        // Fue un clic normal sin arrastrar: abrimos el cuaderno o archivo
                        match drag.source {
                            DragSource::Tab(idx) => {
                                if idx < self.tabs.len() {
                                    self.switch_to_tab(idx);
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
                                    self.home_scroll = 0.0;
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
            MouseEvent::Wheel { delta, x, y, mods } => {
                // Rueda: 120 unidades por muesca (los touchpads mandan valores más chicos)
                let steps = delta as f32 / 120.0;
                if self.presentation_mode {
                    if self.present_wheel.signum() != delta.signum() {
                        self.present_wheel = 0;
                    }
                    self.present_wheel += delta;
                    if self.present_wheel.abs() < 120 {
                        return false;
                    }
                    let forward = self.present_wheel < 0;
                    self.present_wheel = 0;
                    return self.step_page(if forward { 1 } else { -1 });
                }
                if self.screen == Screen::Home {
                    let next = (self.home_scroll - steps * 60.0).clamp(0.0, self.home_max_scroll());
                    let changed = (next - self.home_scroll).abs() > 0.1;
                    self.home_scroll = next;
                    return changed;
                }
                if self.sidebar_visible() && x < SIDEBAR_W {
                    let next = (self.sidebar_scroll - steps * 60.0).clamp(0.0, self.sidebar_max_scroll());
                    let changed = (next - self.sidebar_scroll).abs() > 0.1;
                    self.sidebar_scroll = next;
                    return changed;
                }
                if self.pages_visible() && self.pages_panel_rect().contains(x, y) {
                    let changed = self.scroll_pages(-steps * 80.0);
                    self.hover = self.hit_test(x, y);
                    return changed;
                }
                if mods.ctrl {
                    // Zoom anclado al puntero
                    let Some(idx) = self.active_idx() else { return false };
                    self.zoom_at(idx, 1.12_f32.powf(steps), x, y)
                } else if mods.shift {
                    self.scroll_horizontal(-steps * 64.0)
                } else {
                    self.scroll_vertical(-steps * 96.0)
                }
            }
            MouseEvent::HWheel { delta, .. } => self.scroll_horizontal(delta as f32 / 120.0 * 64.0),
            MouseEvent::DoubleClick { x, y } => {
                // Doble clic dentro del texto que se edita: selecciona la palabra
                if self.active_tool == Tool::Text
                    && let Some(idx) = self.active_idx()
                    && self.tabs[idx].text_boxes.is_editing()
                    && !self.is_over_ui(idx, x, y)
                {
                    self.text_drag_page = None;
                    return self.tabs[idx].text_boxes.select_word_at_caret();
                }
                false
            }
            MouseEvent::Cancel => {
                self.color_picker.on_up();
                let home = self.home_drag.take().is_some();
                self.page_drag.take().is_some() || home
            }
        }
    }

    /// Procesa atajos de teclado y teclas de edición.
    pub fn on_key(&mut self, key: Key, mods: Modifiers) -> bool {
        self.caret_epoch = Instant::now();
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
                Key::V if mods.ctrl => {
                    if let Some(t) = platform::clipboard_text() {
                        let line: String = t.lines().next().unwrap_or("").chars().take(48).collect();
                        dlg.text.push_str(&line);
                        dlg.text = dlg.text.chars().take(48).collect();
                    }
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

        if self.export_dialog.is_some() {
            return match key {
                Key::Escape => {
                    self.export_dialog = None;
                    self.text_focus = None;
                    true
                }
                Key::Enter => {
                    self.text_focus = None;
                    self.run_pdf_export();
                    true
                }
                Key::Backspace if self.text_focus == Some(TextFocus::ExportRange) => {
                    self.export_dialog.as_mut().is_some_and(|d| d.custom.pop().is_some())
                }
                _ => false,
            };
        }

        // Campos de texto de la interfaz (búsqueda e "ir a página")
        if let Some(focus) = self.text_focus {
            match (focus, key) {
                (_, Key::Escape) => {
                    self.text_focus = None;
                    return true;
                }
                (TextFocus::Search, Key::Backspace) => {
                    if self.search_query.pop().is_some() {
                        self.run_search();
                    }
                    return true;
                }
                (TextFocus::Search, Key::Enter) => {
                    if self.search_hits.is_empty() {
                        self.run_search();
                        return self.go_to_search_hit() || true;
                    }
                    return self.step_search(!mods.shift);
                }
                (TextFocus::Search, Key::V) if mods.ctrl => {
                    if let Some(t) = platform::clipboard_text() {
                        self.search_query.push_str(t.lines().next().unwrap_or("").trim());
                        self.run_search();
                    }
                    return true;
                }
                (TextFocus::GoToPage, Key::Backspace) => return self.goto_text.pop().is_some(),
                (TextFocus::GoToPage, Key::Enter) => {
                    self.text_focus = None;
                    if let Ok(n) = self.goto_text.trim().parse::<u32>() {
                        self.go_to_page(n.saturating_sub(1));
                    }
                    self.goto_text.clear();
                    return true;
                }
                // Escribiendo en un campo, estas teclas no pasan páginas ni borran la selección
                (_, Key::Left | Key::Right | Key::Home | Key::End | Key::Delete) if !mods.ctrl => return false,
                (TextFocus::ExportRange, _) => {}
                _ => {}
            }
        }

        if key == Key::F11 {
            return self.toggle_presentation_mode();
        }

        if self.presentation_mode {
            if mods.ctrl {
                return match key {
                    Key::Z if mods.shift => self.redo_active(),
                    Key::Z => self.undo_active(),
                    Key::Y => self.redo_active(),
                    _ => false,
                };
            }
            return match key {
                Key::Escape => self.toggle_presentation_mode(),
                Key::Right | Key::PageDown | Key::Down | Key::Space => self.step_page(1),
                Key::Left | Key::PageUp | Key::Up => self.step_page(-1),
                Key::Home => self.go_to_page(0),
                Key::End => self.go_to_page(u32::MAX),
                _ => false,
            };
        }

        // 0. Si estamos escribiendo el nombre de una nueva carpeta en Inicio
        if self.screen == Screen::Home && self.creating_folder {
            return match key {
                Key::Backspace => self.new_folder_name.pop().is_some(),
                Key::Enter => {
                    let created = self
                        .library
                        .as_ref()
                        .and_then(|lib| lib.create_folder_in(&self.new_folder_name, self.selected_folder));
                    if created.is_none() && !self.new_folder_name.trim().is_empty() {
                        self.toast(self.lang.tr(
                            "Ya existe una carpeta con ese nombre acá",
                            "A folder with that name already exists here",
                        ));
                    }
                    if let Some(pid) = self.selected_folder {
                        self.expanded_folders.insert(pid);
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

        if self.eyedropper.is_some() && key == Key::Escape {
            return self.cancel_eyedropper();
        }

        // 1. Si el selector HSV de color está abierto, maneja edición del #HEX
        if self.color_picker.open {
            match key {
                Key::Backspace => {
                    return self.color_picker.on_backspace();
                }
                Key::Enter => {
                    let hex = self.color_picker.current_hex();
                    self.apply_color(hex);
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

        // 2. Cuadro de texto en edición: teclas de edición y atajos propios del texto
        if let Some(idx) = self.active_idx()
            && self.tabs[idx].text_boxes.is_editing()
            && let Some(handled) = self.on_text_edit_key(idx, key, mods) {
                return handled;
            }

        if mods.ctrl {
            return match key {
                Key::Plus => self.step_zoom(0.15),
                Key::Minus => self.step_zoom(-0.15),
                Key::Zero => self.fit_height(),
                Key::O => {
                    self.open_documents_dialog();
                    true
                }
                Key::N => {
                    self.create_notebook();
                    true
                }
                Key::S => self.save_current_notebook(),
                Key::P => self.export_current_pdf(),
                Key::Z if mods.shift => self.redo_active(),
                Key::Z => self.undo_active(),
                Key::Y => self.redo_active(),
                Key::A => self.select_all_on_page(),
                Key::C => self.sel_action(SelAction::Copy),
                Key::X => self.sel_action(SelAction::Cut),
                Key::V => self.paste_any(),
                Key::D => self.sel_action(SelAction::Duplicate),
                Key::G => {
                    if self.active_idx().is_some() {
                        self.text_focus = Some(TextFocus::GoToPage);
                        self.goto_text.clear();
                        true
                    } else {
                        false
                    }
                }
                Key::F => {
                    if self.active_tab_is_pdf()
                        && let Some(idx) = self.active_idx()
                    {
                        self.sidebar_open = true;
                        self.side_tab = SideTab::Search;
                        self.text_focus = Some(TextFocus::Search);
                        self.ensure_pdf_info(idx);
                        true
                    } else {
                        false
                    }
                }
                Key::B if self.active_idx().is_some() && !self.active_tab_is_pdf() => self.toggle_pages(),
                Key::B => {
                    if self.active_tab_is_pdf()
                        && let Some(idx) = self.active_idx()
                    {
                        self.sidebar_open = !self.sidebar_open;
                        if self.sidebar_visible() && self.side_tab != SideTab::Pages {
                            self.ensure_pdf_info(idx);
                        }
                        self.save_tool_prefs();
                        true
                    } else {
                        false
                    }
                }
                Key::W => {
                    if let Some(idx) = self.active_idx() {
                        self.close_tab(idx);
                        true
                    } else {
                        false
                    }
                }
                Key::Tab => {
                    if self.tabs.is_empty() {
                        return false;
                    }
                    let cur = self.active_idx().unwrap_or(0);
                    let n = self.tabs.len();
                    let next = if mods.shift { (cur + n - 1) % n } else { (cur + 1) % n };
                    self.switch_to_tab(next);
                    self.ensure_tab_visible(next);
                    true
                }
                Key::Home => self.go_to_page(0),
                Key::End => self.go_to_page(u32::MAX),
                _ => false,
            };
        }

        match key {
            Key::Right | Key::PageDown => self.step_page(1),
            Key::Left | Key::PageUp => self.step_page(-1),
            Key::Down => self.scroll_vertical(72.0),
            Key::Up => self.scroll_vertical(-72.0),
            Key::Home => self.go_to_page(0),
            Key::End => self.go_to_page(u32::MAX),
            Key::F3 => self.step_search(!mods.shift),
            Key::Delete | Key::Backspace => self.sel_action(SelAction::Delete),
            Key::Escape => {
                if self.capture_mode || self.capture_drag.is_some() {
                    self.capture_mode = false;
                    self.capture_drag = None;
                    true
                } else if self.color_picker.open {
                    self.color_picker.open = false;
                    true
                } else if self.pages_visible() {
                    self.pages_open = false;
                    self.page_drag = None;
                    true
                } else if self.selection.is_some() {
                    self.selection = None;
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    /// Teclas mientras se edita un cuadro de texto. `None` = la tecla sigue a los atajos generales.
    fn on_text_edit_key(&mut self, idx: usize, key: Key, mods: Modifiers) -> Option<bool> {
        self.caret_epoch = Instant::now();
        let word = mods.ctrl;
        let extend = mods.shift;
        let tb = &mut self.tabs[idx].text_boxes;
        let (handled, edited) = match key {
            Key::Backspace => (true, tb.backspace(word)),
            Key::Delete => (true, tb.delete_forward(word)),
            Key::Enter => (true, tb.newline()),
            Key::Left => (tb.move_left(word, extend) || true, false),
            Key::Right => (tb.move_right(word, extend) || true, false),
            Key::Up => (tb.move_vertical(false, extend) || true, false),
            Key::Down => (tb.move_vertical(true, extend) || true, false),
            Key::Home => (tb.move_home_end(false, mods.ctrl, extend) || true, false),
            Key::End => (tb.move_home_end(true, mods.ctrl, extend) || true, false),
            Key::A if mods.ctrl => (tb.select_all() || true, false),
            Key::C if mods.ctrl => {
                if let Some(t) = tb.selected_text() {
                    platform::set_clipboard_text(&t);
                }
                (true, false)
            }
            Key::X if mods.ctrl && !mods.shift => match tb.cut_selection() {
                Some(t) => {
                    platform::set_clipboard_text(&t);
                    (true, true)
                }
                None => (true, false),
            },
            Key::V if mods.ctrl => match platform::clipboard_text() {
                Some(t) => {
                    let t = t.replace("\r\n", "\n").replace('\r', "\n");
                    (true, tb.insert_str(&t))
                }
                None => (true, false),
            },
            Key::B if mods.ctrl => {
                let bold = !tb.active_box().is_some_and(|b| b.bold);
                self.text_bold = bold;
                (true, self.tabs[idx].text_boxes.style_active(Some(bold), None, None, None, None))
            }
            Key::U if mods.ctrl => {
                let underline = !tb.active_box().is_some_and(|b| b.underline);
                self.text_underline = underline;
                (true, self.tabs[idx].text_boxes.style_active(None, Some(underline), None, None, None))
            }
            Key::X if mods.ctrl => {
                let strike = !tb.active_box().is_some_and(|b| b.strikethrough);
                self.text_strikethrough = strike;
                (true, self.tabs[idx].text_boxes.style_active(None, None, Some(strike), None, None))
            }
            Key::Escape | Key::Tab => {
                self.finish_active_text();
                return Some(true);
            }
            // Deshacer/rehacer cierran la edición y siguen al historial general
            Key::Z | Key::Y if mods.ctrl => {
                self.finish_active_text();
                return None;
            }
            _ => (false, false),
        };
        if edited {
            self.tabs[idx].mark_changed();
            if !self.spell_errors.is_empty() || key == Key::Enter {
                self.refresh_spell_check();
            }
        }
        if handled { Some(true) } else if mods.ctrl { None } else { Some(false) }
    }

    /// Selecciona todo lo de la página actual (herramienta Selector).
    fn select_all_on_page(&mut self) -> bool {
        let Some(idx) = self.active_idx() else { return false };
        let tab = &self.tabs[idx];
        let Some(page_id) = tab.page_id(tab.current_page) else { return false };
        let (w, h) = tab.layout.page_size(tab.current_page);
        let poly = [(-1.0, -1.0), (w + 1.0, -1.0), (w + 1.0, h + 1.0), (-1.0, h + 1.0)];
        let sel = tab.select_in_polygon(page_id, &poly);
        self.active_tool = Tool::Select;
        self.selection = (!sel.is_empty()).then_some(sel);
        true
    }

    /// Pega una imagen PNG centrada en la página actual y la deja seleccionada para mover/escalar.
    fn paste_image_png(&mut self, png: Vec<u8>) -> bool {
        let Some((px_w, px_h)) = platform::png_dimensions(&png) else {
            return false;
        };
        let Some(idx) = self.active_idx() else { return false };
        let tab = &mut self.tabs[idx];
        let Some(info) = tab.page_info(tab.current_page) else { return false };
        let (pw, ph) = (info.width.max(100.0), info.height.max(100.0));
        // Las capturas de PDF se renderizan a 2×: arrancamos a mitad de píxeles para respetar tamaño real
        let mut w = (px_w as f32 * 0.5).max(48.0);
        let mut h = (px_h as f32 * 0.5).max(48.0);
        let max_w = (pw - 48.0).max(80.0);
        let max_h = (ph - 48.0).max(80.0);
        let fit = (max_w / w).min(max_h / h).min(1.0);
        w *= fit;
        h *= fit;
        let x = ((pw - w) * 0.5).max(16.0);
        let y = 64.0_f32.min((ph - h - 24.0).max(16.0));
        let rev = tab.begin_new_revision();
        let uid = tab.next_uid;
        tab.next_uid += 1;
        tab.images.add_image(info.id, x, y, w, h, Arc::new(png), rev, uid);
        self.capture_mode = false;
        self.capture_drag = None;
        self.selection = Some(Selection {
            page_id: info.id,
            images: vec![uid],
            ..Default::default()
        });
        self.active_tool = Tool::Select;
        self.left_anim = 0.0;
        self.aux_anim = 0.0;
        self.autosave_tab(idx);
        true
    }

    /// `Ctrl+V` / botón Pegar: pega selección interna, captura/imagen del portapapeles de Windows o texto.
    fn paste_any(&mut self) -> bool {
        if !self.clipboard.is_empty() && platform::clipboard_seq() == self.internal_clip_seq {
            return self.sel_action(SelAction::Paste);
        }
        if let Some(png) = platform::clipboard_image_png() {
            return self.paste_image_png(png);
        }
        let Some(text) = platform::clipboard_text().filter(|t| !t.trim().is_empty()) else {
            return self.sel_action(SelAction::Paste);
        };
        let Some(idx) = self.active_idx() else { return false };
        let color = self.active_color_hex;
        let size = self.text_size;
        let tab = &mut self.tabs[idx];
        let Some(page_id) = tab.page_id(tab.current_page) else { return false };
        let rev = tab.begin_new_revision();
        let uid = tab.next_uid;
        tab.next_uid += 1;
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        tab.text_boxes.add_box(page_id, 48.0, 64.0, text, color, size, rev, uid);
        self.selection = Some(Selection { page_id, texts: vec![uid], ..Default::default() });
        self.active_tool = Tool::Select;
        self.autosave_tab(idx);
        true
    }

    /// Recibe caracteres Unicode (`WM_CHAR`) para escribir en cuadros de texto, carpetas, renombrar o `#RRGGBB`.
    pub fn on_char(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        self.caret_epoch = Instant::now();
        if let Some(dlg) = &mut self.rename_dialog {
            if dlg.text.chars().count() < 48 {
                dlg.text.push(ch);
                return true;
            }
            return false;
        }

        if let Some(focus) = self.text_focus {
            match focus {
                TextFocus::Search => {
                    if self.search_query.chars().count() < 80 {
                        self.search_query.push(ch);
                        self.run_search();
                    }
                }
                TextFocus::GoToPage => {
                    if ch.is_ascii_digit() && self.goto_text.len() < 6 {
                        self.goto_text.push(ch);
                    }
                }
                TextFocus::ExportRange => {
                    if (ch.is_ascii_digit() || matches!(ch, '-' | ',' | ' ' | ';'))
                        && let Some(d) = &mut self.export_dialog
                        && d.custom.len() < 60
                    {
                        d.custom.push(ch);
                        d.range = ExportRange::Custom;
                    }
                }
            }
            return true;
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

        if let Some(idx) = self.active_idx()
            && self.tabs[idx].text_boxes.is_editing()
        {
            self.caret_epoch = Instant::now();
            let changed = self.tabs[idx].text_boxes.push_char(ch);
            if changed {
                self.tabs[idx].mark_changed();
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
        let initial_blank_only = self.tabs.len() == 1 && self.tabs[0].is_pristine();
        let blank_key = self.tabs.first().map(|t| t.key);

        let mut opened_any = false;
        let mut skipped = 0;
        for path in paths {
            if !path.exists() {
                skipped += 1;
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            match ext.as_str() {
                "pdf" => {
                    self.open_pdf_path(&path);
                    opened_any = true;
                }
                "notebook" | "cuaderno" => {
                    self.open_notebook_path(&path);
                    opened_any = true;
                }
                "zip" => {
                    let report = graphite_core::import_notebooks_from_paths(
                        std::slice::from_ref(&path),
                        self.library.as_ref(),
                        self.selected_folder,
                    );
                    self.refresh_library();
                    self.toast(format!(
                        "{} {}",
                        report.count,
                        self.lang.tr("cuadernos importados", "notebooks imported")
                    ));
                }
                _ => skipped += 1,
            }
        }
        if skipped > 0 {
            self.toast(self.lang.tr(
                "Algunos archivos no se pudieron abrir (solo PDF, .notebook y .zip)",
                "Some files could not be opened (only PDF, .notebook and .zip)",
            ));
        }

        // Si arrancamos abriendo un archivo externo, cerramos el "Cuaderno 1" vacío inicial
        if opened_any
            && initial_blank_only
            && self.tabs.len() > 1
            && let Some(pos) = self.tabs.iter().position(|t| Some(t.key) == blank_key && t.is_pristine())
        {
            self.tabs.remove(pos);
            if let Screen::Notebook(idx) = self.screen
                && idx >= pos
            {
                self.screen = Screen::Notebook(idx.saturating_sub(1));
            }
        }
    }

    /// Archivos soltados sobre la ventana o enviados desde otra instancia.
    pub fn on_files_dropped(&mut self, paths: Vec<PathBuf>) -> bool {
        self.queue_open_paths(paths);
        self.process_pending_opens();
        true
    }

    /// Resultados de hilos de fondo (guardado, hash, índice del PDF, exportación).
    pub fn on_wake(&mut self) -> bool {
        self.poll_background()
    }

    /// Próximo momento en que la interfaz necesita despertarse (guardado diferido, cursor, avisos).
    pub fn next_timer_ms(&self) -> Option<u32> {
        let now = Instant::now();
        let mut next: Option<Duration> = None;
        let mut consider = |d: Duration| next = Some(next.map_or(d, |n| n.min(d)));
        for (idx, tab) in self.tabs.iter().enumerate() {
            // Mientras algo está a medio hacer no se guarda: despertarse no serviría de nada.
            // Al terminar llega otro evento y se vuelve a calcular el plazo
            if let Some(due) = tab.autosave_due
                && !self.tab_busy(idx)
            {
                consider(due.saturating_duration_since(now));
            }
        }
        if self.window_minimized {
            // Nada de lo visual importa hasta que vuelva
            return next.map(|d| (d.as_millis() as u32).max(15));
        }
        if let Some(until) = self.status_until {
            consider(until.saturating_duration_since(now));
        }
        if self.caret_blinking() {
            let elapsed = self.caret_epoch.elapsed().as_millis() as u64;
            consider(Duration::from_millis(CARET_BLINK_MS - elapsed % CARET_BLINK_MS));
        }
        next.map(|d| (d.as_millis() as u32).max(15))
    }

    pub fn on_timer(&mut self) -> bool {
        let mut changed = false;
        self.run_due_saves(false);
        if self.status_until.is_some_and(|u| u <= Instant::now()) {
            self.status_until = None;
            self.status_hint = None;
            changed = true;
        }
        // Solo se repinta si el cursor cambió de encendido a apagado (o al revés)
        if self.has_caret() && self.caret_visible() != self.caret_shown {
            changed = true;
        }
        changed | self.poll_background()
    }

    /// La ventana ganó o perdió el foco: sin foco no hay cursor de texto (ni parpadeo que repinte).
    pub fn on_focus_change(&mut self, focused: bool) -> bool {
        self.window_focused = focused;
        self.caret_epoch = Instant::now();
        self.has_caret() && self.caret_visible() != self.caret_shown
    }

    /// Al minimizar se guarda lo pendiente y se sueltan las geometrías de los trazos.
    pub fn on_minimized(&mut self, minimized: bool) {
        self.window_minimized = minimized;
        if !minimized {
            return;
        }
        for idx in 0..self.tabs.len() {
            if self.tabs[idx].autosave_due.is_some() && !self.tab_busy(idx) {
                self.submit_save(idx);
            }
            self.tabs[idx].ink.release_geometry();
        }
    }

    /// Hay un campo o cuadro de texto que muestra cursor.
    fn has_caret(&self) -> bool {
        self.active_idx().is_some_and(|i| self.tabs[i].text_boxes.is_editing())
            || self.text_focus.is_some()
    }

    fn caret_blinking(&self) -> bool {
        self.has_caret() && self.window_focused && self.caret_phase() < CARET_BLINK_PHASES
    }

    fn caret_phase(&self) -> u64 {
        self.caret_epoch.elapsed().as_millis() as u64 / CARET_BLINK_MS
    }

    fn caret_visible(&self) -> bool {
        let phase = self.caret_phase();
        self.window_focused && (phase >= CARET_BLINK_PHASES || phase.is_multiple_of(2))
    }

    /// Estilo del rastro de tinta delegada mientras se dibuja con lápiz o pluma.
    /// El resaltador queda afuera: sus círculos translúcidos superpuestos no coincidirían con el trazo.
    pub fn ink_trail_style(&self) -> Option<platform::InkTrailStyle> {
        let tab = &self.tabs[self.active_idx()?];
        let stroke = tab.ink.active_stroke.as_ref()?;
        if stroke.style == PenStyle::Highlighter {
            return None;
        }
        let half = stroke.base_width * stroke.style.width_multiplier() * 0.5 * self.screen_scale(tab);
        Some(platform::InkTrailStyle {
            color: stroke.color_hex,
            alpha: stroke.style.alpha(),
            radius_min: half * stroke.style.pressure_factor(0.0),
            radius_max: half * stroke.style.pressure_factor(1.0),
        })
    }

    /// Cursor según lo que hay debajo del puntero.
    pub fn cursor_at(&self, x: f32, y: f32) -> CursorKind {
        if self.eyedropper.is_some() {
            return CursorKind::Cross;
        }
        let Some(idx) = self.active_idx() else {
            return match self.hit_test(x, y) {
                Some(HoverTarget::WinMinimize | HoverTarget::WinMaximize | HoverTarget::WinClose)
                | None => CursorKind::Arrow,
                Some(_) => CursorKind::Hand,
            };
        };
        if self.is_over_ui(idx, x, y) {
            if self.export_dialog.as_ref().is_some_and(|_| self.export_range_input_rect().contains(x, y))
                || (self.sidebar_visible() && self.side_tab == SideTab::Search && self.sidebar_search_rect().contains(x, y))
            {
                return CursorKind::IBeam;
            }
            return match self.hit_test(x, y) {
                Some(HoverTarget::WinMinimize | HoverTarget::WinMaximize | HoverTarget::WinClose)
                | Some(HoverTarget::PagesPanel | HoverTarget::Picker(PickerPart::Body))
                | None => CursorKind::Arrow,
                Some(_) => CursorKind::Hand,
            };
        }
        if self.presentation_mode {
            return if self.screen_to_page(idx, x, y).is_some() {
                CursorKind::Cross
            } else {
                CursorKind::Arrow
            };
        }
        let tab = &self.tabs[idx];
        if self.active_tool == Tool::Select
            && let Some(sel) = &self.selection
            && let Some(sel_idx) = tab.index_of_page_id(sel.page_id)
            && let Some((spx, spy)) = self.screen_to_page_index(idx, sel_idx, x, y)
        {
            let tol = 8.0 / self.screen_scale(tab).max(0.05);
            if let Some((_, (x1, y1), (x2, y2))) = self.single_selected_line(tab, sel) {
                if (spx - x1).hypot(spy - y1) <= tol * 1.8 || (spx - x2).hypot(spy - y2) <= tol * 1.8 {
                    return CursorKind::Hand;
                }
            } else if let Some(h) = self.selection_handles(tab, sel) {
                if (spx - h.rotate.0).hypot(spy - h.rotate.1) <= tol * 1.8 {
                    return CursorKind::Hand;
                }
                if (spx - h.corner.0).hypot(spy - h.corner.1) <= tol * 1.6 {
                    return CursorKind::ResizeDiagonal;
                }
                if (spx - h.right_mid.0).hypot(spy - h.right_mid.1) <= tol * 1.6 {
                    return CursorKind::ResizeEW;
                }
                if (spx - h.bottom_mid.0).hypot(spy - h.bottom_mid.1) <= tol * 1.6 {
                    return CursorKind::ResizeNS;
                }
                if h.bounds.inflate(tol).contains(spx, spy) {
                    return CursorKind::Move;
                }
            }
        }
        let Some((_, _, _)) = self.screen_to_page(idx, x, y) else { return CursorKind::Arrow };
        if self.capture_mode && self.active_tab_is_pdf() {
            return CursorKind::Cross;
        }
        match self.active_tool {
            Tool::Pen | Tool::Shapes | Tool::Eraser => CursorKind::Cross,
            Tool::Text => CursorKind::IBeam,
            Tool::Select => CursorKind::Arrow,
        }
    }

    pub fn draw(&mut self, painter: &Painter) {
        self.process_pending_opens();
        self.sync_base_ink();
        let (w, h) = painter.size();
        self.last_width = w;
        self.last_height = h;
        self.caret_shown = self.caret_visible();
        // En pleno zoom se estira lo que ya hay; la versión nítida se hace al detenerse
        painter.set_defer_pdf_renders(self.zoomed_at.is_some_and(|t| t.elapsed() < ZOOM_SETTLE));
        if self.show_aux_panel() {
            self.last_aux_tool = self.active_tool;
            self.last_aux_items = self.aux_items_for(self.active_tool);
        }
        let t = self.theme;

        // Ajustar al ancho automáticamente la primera vez que se muestra cualquier cuaderno o PDF
        let doc_w = self.doc_w();
        let fit_margin = self.fit_width_margin();
        if let Some(idx) = self.active_idx() {
            let tab = &mut self.tabs[idx];
            tab.sync_layout();
            if tab.needs_fit_width {
                let page = tab.current_page;
                tab.zoom = tab.layout.fit_width_zoom_with_margin(page, doc_w, h, fit_margin);
                tab.scroll_x = 0.0;
                tab.scroll_y = tab.layout.scroll_y_for_page(page, doc_w, h, tab.zoom);
                tab.needs_fit_width = false;
            }
        }

        painter.clear(if self.presentation_mode {
            Color::from_hex(0x09090B)
        } else {
            t.bg_canvas
        });

        if self.pdf_cache_prune_needed {
            self.pdf_cache_prune_needed = false;
            let open_pdfs: Vec<&platform::NativePdf> = self
                .tabs
                .iter()
                .filter_map(|tb| tb.pdf.as_ref().map(|d| d.native()))
                .collect();
            painter.retain_pdf_cache(&open_pdfs);
        }

        match self.screen {
            Screen::Notebook(idx) => {
                if self.tabs.get(idx).is_some_and(|tb| tb.pdf.is_none()) {
                    painter.clear_pdf_cache();
                } else if !self.sidebar_visible() || self.side_tab != SideTab::Pages {
                    painter.clear_thumb_cache();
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
        if self.export_dialog.is_some() {
            self.draw_export_dialog(painter, w, h, t);
        }
        if self.rename_dialog.is_some() {
            self.draw_rename_modal(painter, w, h, t);
        }
        if self.pending_close.is_some() {
            self.draw_close_confirm_modal(painter, w, h, t);
        }
        self.draw_toast(painter, w, h, t);
        if let Some(ed) = self.eyedropper
            && let Some((x, y)) = ed.pos
        {
            let pixels = painter.read_pixels(x, y, LOUPE_CELLS).unwrap_or_default();
            let center = pixels.get(pixels.len() / 2).copied().flatten();
            if ed.pick {
                self.eyedropper = None;
                if let Some(hex) = center {
                    self.apply_color(hex);
                }
                self.color_picker.resume_with(self.active_color_hex);
                self.picker_anim = 1.0;
                // El cuadro ya dibujado muestra el estado anterior: se rehace completo
                self.draw(painter);
            } else if let Some(hex) = center {
                draw_loupe(painter, x, y, w, &pixels, hex, t);
            }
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
        painter.stroke_rounded_rect(no_save_r, 8.0, t.danger.with_alpha(0.55), 1.0);
        painter.draw_text(
            "No guardar",
            no_save_r,
            12.0,
            false,
            TextAlign::Center,
            t.danger,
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
        painter.stroke_rounded_rect(del_r, 8.0, t.danger.with_alpha(0.55), 1.0);
        painter.draw_text(
            del_label,
            del_r,
            12.0,
            false,
            TextAlign::Center,
            t.danger,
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
        painter.fill_rect(
            Rect { x: 0.0, y: 0.0, w, h: HEADER_H },
            t.strip_bg,
        );
        painter.fill_rect(
            Rect { x: 0.0, y: HEADER_H - 1.0, w, h: 1.0 },
            t.border,
        );

        // 0. Barra de título moderna integrada (logo + "GraphitePDF" + Minimizar / Maximizar / Cerrar)
        let title_icon = Rect { x: 12.0, y: 8.0, w: 18.0, h: 18.0 };
        if !painter.draw_app_logo(title_icon) {
            painter.draw_text("G", title_icon, 13.0, true, TextAlign::Center, t.text_primary);
        }
        painter.draw_text(
            "GraphitePDF",
            Rect { x: 37.0, y: 0.0, w: 180.0, h: TITLE_H },
            13.0,
            true,
            TextAlign::Left,
            t.text_primary,
        );

        // Nombre del cuaderno/documento seleccionado centrado en la barra de título
        if let Screen::Notebook(idx) = self.screen
            && let Some(tab) = self.tabs.get(idx)
        {
            let side_pad = 168.0_f32;
            let center_w = w - side_pad * 2.0;
            if center_w >= 80.0 {
                let max_chars = ((center_w / 7.4).floor() as usize).max(8);
                let centered_title = truncate_ellipsis(&tab.title, max_chars);
                painter.draw_text(
                    &centered_title,
                    Rect { x: side_pad, y: 0.0, w: center_w, h: TITLE_H },
                    12.5,
                    true,
                    TextAlign::Center,
                    t.text_primary,
                );
            }
        }

        let min_r = self.win_minimize_rect();
        if self.hover == Some(HoverTarget::WinMinimize) {
            painter.fill_rect(min_r, t.btn_hover);
        }
        let mcx = min_r.x + min_r.w * 0.5;
        let mcy = min_r.y + min_r.h * 0.5;
        painter.draw_line_round(mcx - 5.0, mcy, mcx + 5.0, mcy, 1.15, t.text_primary);

        let max_r = self.win_maximize_rect();
        if self.hover == Some(HoverTarget::WinMaximize) {
            painter.fill_rect(max_r, t.btn_hover);
        }
        let xcx = max_r.x + max_r.w * 0.5;
        let xcy = max_r.y + max_r.h * 0.5;
        if platform::window_is_maximized() {
            // Ícono Restaurar (dos cuadrados superpuestos estilo Windows 11)
            let back = Rect { x: xcx - 3.0, y: xcy - 5.0, w: 8.0, h: 8.0 };
            painter.stroke_rounded_rect(back, 1.2, t.text_primary, 1.1);
            let front = Rect { x: xcx - 5.0, y: xcy - 3.0, w: 8.0, h: 8.0 };
            painter.fill_rounded_rect(
                front,
                1.2,
                if self.hover == Some(HoverTarget::WinMaximize) { t.btn_hover } else { t.strip_bg },
            );
            painter.stroke_rounded_rect(front, 1.2, t.text_primary, 1.1);
        } else {
            let box_r = Rect { x: xcx - 4.5, y: xcy - 4.5, w: 9.0, h: 9.0 };
            painter.stroke_rounded_rect(box_r, 1.4, t.text_primary, 1.1);
        }

        let close_r = self.win_close_rect();
        let close_hover = self.hover == Some(HoverTarget::WinClose);
        if close_hover {
            painter.fill_rect(close_r, Color::from_hex(0xE81123));
        }
        let ccx = close_r.x + close_r.w * 0.5;
        let ccy = close_r.y + close_r.h * 0.5;
        let close_fg = if close_hover { Color::from_hex(0xFFFFFF) } else { t.text_primary };
        painter.draw_line_round(ccx - 4.5, ccy - 4.5, ccx + 4.5, ccy + 4.5, 1.2, close_fg);
        painter.draw_line_round(ccx + 4.5, ccy - 4.5, ccx - 4.5, ccy + 4.5, 1.2, close_fg);

        // 1. Botón Inicio con el logo real de la app + texto "Inicio"
        let logo = self.logo_rect();
        let is_home = self.screen == Screen::Home;
        let logo_bg = if is_home {
            // Neutro: el logo ya es rojo
            t.tab_active_bg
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
        let logo_fg = t.text_primary;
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
            draw_icon_sized(
                painter,
                Icon::ChevronLeft,
                lr,
                16.0,
                if can_left { t.text_primary } else { t.separator },
            );
        }

        let last_visible_idx = slots.last().map(|(i, _)| *i).unwrap_or(0);
        for (i, r) in slots {
            let tab = &self.tabs[i];
            let is_active = self.screen == Screen::Notebook(i);
            let is_hover = self.hover == Some(HoverTarget::Tab(i))
                || self.hover == Some(HoverTarget::TabClose(i));

            let (tab_bg, tab_border) = if is_active {
                (t.tab_active_bg, t.tab_active_border)
            } else if is_hover {
                (t.btn_hover, t.tab_active_border)
            } else {
                (t.tab_inactive_bg, t.tab_inactive_border)
            };
            painter.fill_rounded_rect(r, 8.0, tab_bg);
            painter.stroke_rounded_rect(r, 8.0, tab_border, 1.0);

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
            draw_icon_sized(painter, Icon::Close, cr, 17.0, t.text_muted);
        }

        if overflows {
            let rr = self.tab_scroll_right_rect();
            let can_right = last_visible_idx + 1 < self.tabs.len();
            if can_right && self.hover == Some(HoverTarget::TabScrollRight) {
                painter.fill_rounded_rect(rr, 7.0, t.btn_hover);
            }
            draw_icon_sized(
                painter,
                Icon::ChevronRight,
                rr,
                16.0,
                if can_right { t.text_primary } else { t.separator },
            );
        }

        // 3. Botón "+" para abrir una nueva pestaña
        let nr = self.new_tab_rect();
        if self.hover == Some(HoverTarget::NewTabBtn) {
            painter.fill_rounded_rect(nr, 7.0, t.btn_hover);
        }
        draw_icon_sized(painter, Icon::Plus, nr, 18.0, t.text_muted);

        // 3.3 Botón "Exportar PDF"
        if self.show_export_pdf_btn() {
            let er = self.export_pdf_btn_rect();
            let er_bg = if self.hover == Some(HoverTarget::ExportPdfBtn) {
                t.btn_hover
            } else {
                t.pill_bg
            };
            painter.fill_rounded_rect(er, 8.0, er_bg);
            painter.stroke_rounded_rect(er, 8.0, t.border, 1.0);
            draw_icon_sized(
                painter,
                Icon::Export,
                Rect { x: er.x + 8.0, y: er.y + 5.0, w: 18.0, h: 18.0 },
                15.0,
                t.text_primary,
            );
            painter.draw_text(
                l.tr("Exportar PDF", "Export PDF"),
                Rect { x: er.x + 28.0, y: er.y, w: er.w - 34.0, h: er.h },
                12.5,
                false,
                TextAlign::Left,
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
            // Se guarda solo: el botón informa sin llamar la atención, salvo que algo falle
            let danger = t.danger;
            let (sr_label, sr_fg, sr_border, sr_icon) = if tab.save_failed {
                (l.tr("Reintentar", "Retry"), danger, danger, Icon::Save)
            } else if tab.dirty && (tab.autosave_due.is_some() || !self.saver.is_idle()) {
                (l.tr("Guardando…", "Saving…"), t.text_muted, t.border, Icon::Save)
            } else if !tab.dirty && tab.file_path.is_some() {
                (l.tr("Guardado", "Saved"), t.text_muted, t.border, Icon::Check)
            } else {
                (l.tr("Guardar", "Save"), t.text_primary, t.border, Icon::Save)
            };
            painter.fill_rounded_rect(sr, 8.0, sr_bg);
            painter.stroke_rounded_rect(sr, 8.0, sr_border, 1.0);
            draw_icon_sized(
                painter,
                sr_icon,
                Rect { x: sr.x + 8.0, y: sr.y + 5.0, w: 18.0, h: 18.0 },
                15.0,
                sr_fg,
            );
            painter.draw_text(
                sr_label,
                Rect { x: sr.x + 28.0, y: sr.y, w: sr.w - 34.0, h: sr.h },
                12.5,
                tab.save_failed,
                TextAlign::Left,
                sr_fg,
            );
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
            draw_icon_sized(
                painter,
                Icon::Present,
                Rect { x: pr.x + 8.0, y: pr.y + 5.0, w: 18.0, h: 18.0 },
                15.0,
                t.text_primary,
            );
            painter.draw_text(
                l.tr("Presentar", "Present"),
                Rect { x: pr.x + 29.0, y: pr.y, w: pr.w - 33.0, h: pr.h },
                12.5,
                false,
                TextAlign::Left,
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
            painter.draw_text(l.badge(), lr, 12.5, true, TextAlign::Center, t.text_primary);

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
                12.5,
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
                12.5,
                false,
                TextAlign::Center,
                t.text_primary,
            );
        }
    }

    /// Dibuja las páginas visibles. Mientras se escribe, lo que no cambia (fondo, PDF, imágenes y trazos
    /// terminados) sale de una capa ya dibujada, y en cada cuadro solo se rehace lo que va encima.
    fn draw_pages(
        &self,
        painter: &Painter,
        tab: &NotebookTab,
        pages: &[(graphite_core::PageInfo, Rect)],
        view: Rect,
        backdrop: Color,
        caret_on: bool,
        shadow: bool,
    ) {
        // Todas las sombras van antes que las hojas: ninguna cae sobre la hoja vecina
        let shadows = |p: &Painter| {
            if shadow {
                for (_, rect) in pages {
                    draw_page_shadow(p, *rect, self.theme.is_dark);
                }
                // Hoja oscura sobre fondo oscuro: la sombra no alcanza, un filo tenue marca el borde
                if self.theme.is_dark && tab.pdf.is_none() && tab.page_paper == PagePaper::Dark {
                    for (_, rect) in pages {
                        p.fill_rounded_rect(rect.inflate(1.0), 7.0, self.theme.border);
                    }
                }
            }
        };
        let layered = tab.ink.is_drawing()
            && painter.draw_static_layer(&self.static_layer_key(tab, pages, view, backdrop), |p| {
                p.clear(backdrop);
                p.push_clip(view);
                shadows(p);
                for (info, rect) in pages {
                    self.draw_page_base(p, tab, info, *rect, view);
                }
                p.pop_clip();
            });
        painter.push_clip(view);
        if !layered {
            shadows(painter);
        }
        for (info, rect) in pages {
            if !layered {
                self.draw_page_base(painter, tab, info, *rect, view);
            }
            self.draw_page_overlay(painter, tab, info, *rect, view, caret_on);
        }
        painter.pop_clip();
    }

    /// Todo lo que define el contenido de la capa estática: si algo cambia, se vuelve a dibujar.
    fn static_layer_key(
        &self,
        tab: &NotebookTab,
        pages: &[(graphite_core::PageInfo, Rect)],
        view: Rect,
        backdrop: Color,
    ) -> Vec<u64> {
        let rect_bits = |r: &Rect| [r.x, r.y, r.w, r.h].map(|v| v.to_bits() as u64);
        let mut key = vec![
            tab.key,
            tab.ink.stroke_serial(),
            tab.ink.strokes.len() as u64,
            tab.current_rev,
            tab.pdf.as_ref().map_or(0, |d| d.native().id()),
            backdrop.to_rgba_u32() as u64,
            tab.page_paper as u64,
        ];
        key.extend(rect_bits(&view));
        for (info, rect) in pages {
            key.push(info.id as u64);
            key.extend(rect_bits(rect));
        }
        key
    }

    /// Fondo de la página, imágenes y trazos terminados.
    fn draw_page_base(
        &self,
        painter: &Painter,
        tab: &NotebookTab,
        info: &graphite_core::PageInfo,
        rect: Rect,
        view: Rect,
    ) {
        let (src_w, src_h) = (info.width.max(1.0), info.height.max(1.0));
        match (info.source, &tab.pdf) {
            (Some(src), Some(doc)) => painter.draw_pdf_page(doc.native(), src, rect),
            _ => {
                painter.fill_rounded_rect(rect, 6.0, paper_bg_color(tab.page_paper));
                draw_page_template(painter, rect, src_w, src_h, info.template, tab.page_paper, view);
            }
        }
        let rev = tab.current_rev;
        tab.images.draw_page(painter, info.id, rect, src_w, src_h, rev, view);
        tab.ink.draw_committed(painter, info.id, rect, src_w, src_h, rev, view);
    }

    /// Lo que va encima: trazo en curso, formas, textos, selección y recorte.
    fn draw_page_overlay(
        &self,
        painter: &Painter,
        tab: &NotebookTab,
        info: &graphite_core::PageInfo,
        rect: Rect,
        view: Rect,
        caret_on: bool,
    ) {
        let t = self.theme;
        let (src_w, src_h) = (info.width.max(1.0), info.height.max(1.0));
        let rev = tab.current_rev;
        tab.ink.draw_active(painter, info.id, rect, src_w, src_h);
        tab.shapes.draw_page(painter, info.id, rect, src_w, src_h, rev, view);
        tab.text_boxes
            .draw_page(painter, info.id, rect, src_w, src_h, t.accent, rev, caret_on, view);

        let (sx, sy) = (rect.w / src_w, rect.h / src_h);
        let to_screen = |x: f32, y: f32| (rect.x + x * sx, rect.y + y * sy);

        // Marco de la selección con su tirador de escala (o 2 tiradores libres en líneas/flechas)
        if self.active_tool == Tool::Select
            && let Some(sel) = &self.selection
            && sel.page_id == info.id
        {
            if let Some((_, (x1, y1), (x2, y2))) = self.single_selected_line(tab, sel) {
                let (sx1, sy1) = to_screen(x1, y1);
                let (sx2, sy2) = to_screen(x2, y2);
                painter.draw_line_round(sx1, sy1, sx2, sy2, 1.5, t.accent.with_alpha(0.5));
                for (px, py) in [(sx1, sy1), (sx2, sy2)] {
                    painter.fill_circle(px, py, 6.5, Color::from_hex(0xFFFFFF));
                    painter.stroke_circle(px, py, 6.5, t.accent, 2.0);
                }
            } else if let Some(h) = self.selection_handles(tab, sel) {
                let b = h.bounds;
                let r = Rect {
                    x: rect.x + b.x * sx - 4.0,
                    y: rect.y + b.y * sy - 4.0,
                    w: b.w * sx + 8.0,
                    h: b.h * sy + 8.0,
                };
                painter.fill_rect(r, t.accent.with_alpha(0.06));
                painter.stroke_rect_styled(r, t.accent, 1.5, true);

                // Tallo y tirador superior de rotación
                let (rx, ry) = to_screen(h.rotate.0, h.rotate.1);
                painter.draw_line_round(r.x + r.w * 0.5, r.y, rx, ry + 7.5, 1.5, t.accent);
                painter.fill_circle(rx, ry, 7.5, Color::from_hex(0xFFFFFF));
                painter.stroke_circle(rx, ry, 7.5, t.accent, 2.0);
                // Pequeño arco de flecha circular dentro del tirador de rotación
                let arc: Vec<(f32, f32)> = (0..=8)
                    .map(|k| {
                        let a = -std::f32::consts::FRAC_PI_2 + (k as f32 / 8.0) * (std::f32::consts::TAU * 0.72);
                        (rx + a.cos() * 3.5, ry + a.sin() * 3.5)
                    })
                    .collect();
                painter.stroke_polyline(&arc, 1.4, t.accent, false, false);
                if let Some(&(ex, ey)) = arc.last() {
                    painter.fill_circle(ex, ey, 1.4, t.accent);
                }

                // Insignia de grados en vivo mientras se rota
                if let Some(SelectGesture::Rotate { applied_angle, .. }) = &self.select_gesture {
                    let deg = applied_angle.to_degrees().round() as i32;
                    let badge = Rect { x: rx - 22.0, y: ry - 30.0, w: 44.0, h: 19.0 };
                    painter.fill_rounded_rect(badge, 6.0, t.pill_bg);
                    painter.stroke_rounded_rect(badge, 6.0, t.border, 1.0);
                    painter.draw_text(
                        &format!("{deg}°"),
                        badge,
                        12.0,
                        true,
                        TextAlign::Center,
                        t.text_primary,
                    );
                }

                // Tirador derecho (solo ancho)
                let (rmx, rmy) = to_screen(h.right_mid.0, h.right_mid.1);
                let rw = Rect { x: rmx - 3.5, y: rmy - 8.0, w: 7.0, h: 16.0 };
                painter.fill_rounded_rect(rw, 3.5, Color::from_hex(0xFFFFFF));
                painter.stroke_rounded_rect(rw, 3.5, t.accent, 1.8);

                // Tirador inferior (solo alto)
                let (bmx, bmy) = to_screen(h.bottom_mid.0, h.bottom_mid.1);
                let bh = Rect { x: bmx - 8.0, y: bmy - 3.5, w: 16.0, h: 7.0 };
                painter.fill_rounded_rect(bh, 3.5, Color::from_hex(0xFFFFFF));
                painter.stroke_rounded_rect(bh, 3.5, t.accent, 1.8);

                // Tirador inferior derecho (escala proporcional)
                let (cx, cy) = to_screen(h.corner.0, h.corner.1);
                painter.fill_circle(cx, cy, 6.5, Color::from_hex(0xFFFFFF));
                painter.stroke_circle(cx, cy, 6.5, t.accent, 2.0);
            }
        }

        // Lazo en curso
        if let Some(SelectGesture::Lasso { page_id, points }) = &self.select_gesture
            && *page_id == info.id
            && points.len() > 1
        {
            let pts: Vec<(f32, f32)> = points.iter().map(|&(x, y)| to_screen(x, y)).collect();
            if pts.len() > 2 {
                painter.fill_polygon(&pts, t.accent.with_alpha(0.08));
            }
            painter.stroke_polyline(&pts, 1.5, t.accent, true, true);
        }

        // Recorte rectangular de captura PDF en curso
        if let Some(drag) = self.capture_drag
            && drag.page_id == info.id
        {
            let (sx0, sy0) = to_screen(drag.start.0.min(drag.end.0), drag.start.1.min(drag.end.1));
            let (sx1, sy1) = to_screen(drag.start.0.max(drag.end.0), drag.start.1.max(drag.end.1));
            let r = Rect { x: sx0, y: sy0, w: (sx1 - sx0).max(1.0), h: (sy1 - sy0).max(1.0) };
            painter.fill_rect(r, t.accent.with_alpha(0.14));
            painter.stroke_rect_styled(r, t.accent, 2.0, true);
        }
    }

    fn draw_notebook_view(&self, painter: &Painter, tab_idx: usize, w: f32, h: f32) {
        let t = self.theme;
        let tab = self.tabs.get(tab_idx);

        // 1. Scroll continuo unificado para PDFs y cuadernos en blanco
        if let Some(tab) = tab {
            let view = Rect { x: self.doc_x(), y: 0.0, w: self.doc_w(), h };
            let caret_on = self.caret_visible();
            let pages: Vec<_> = self
                .visible_pages(tab)
                .into_iter()
                .filter_map(|v| tab.page_info(v.index).map(|info| (info, v.rect)))
                .collect();
            self.draw_pages(painter, tab, &pages, view, t.bg_canvas, caret_on, true);
            if self.sidebar_visible() {
                self.draw_sidebar(painter, tab);
            }
        }

        // 2. Isla flotante (pill) centrada: con texto en ventana normal, solo íconos en ventana angosta (< 3/4)
        let compact_pill = self.compact_top_pill();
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
            if compact_pill {
                draw_tool_icon(
                    painter,
                    tool,
                    self.active_pen_style,
                    self.active_shape,
                    r,
                    fg,
                );
            } else {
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
        }

        // Separador + botones Deshacer y Rehacer dentro de la pill principal
        let sep_x = if compact_pill { pill.x + 221.0 } else { pill.x + 579.0 };
        painter.fill_rounded_rect(
            Rect { x: sep_x, y: pill.y + 12.0, w: 1.0, h: 26.0 },
            0.0,
            t.separator,
        );
        let can_undo = tab.is_some_and(|tb| tb.can_undo());
        let can_redo = tab.is_some_and(|tb| tb.can_redo());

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

        // Botón contextual a la derecha de Deshacer/Rehacer: Capturar recorte en PDFs o Pegar en cuadernos
        let er = self.pill_extra_btn_rect();
        let is_pdf = self.active_tab_is_pdf();
        let extra_active = is_pdf && self.capture_mode;
        let extra_hover = self.hover == Some(if is_pdf { HoverTarget::CaptureBtn } else { HoverTarget::PasteBtn });
        if extra_active {
            painter.fill_rounded_rect(er, 18.0, t.btn_active);
        } else if extra_hover {
            painter.fill_rounded_rect(er, 18.0, t.btn_hover);
        }
        let extra_fg = if extra_active { Color::from_hex(0xFFFFFF) } else { t.text_primary };
        draw_icon(painter, if is_pdf { Icon::Capture } else { Icon::Paste }, er, extra_fg);

        let pill_tip = match self.hover {
            Some(HoverTarget::Tool(tool)) if compact_pill => ALL_TOOLS
                .iter()
                .position(|&x| x == tool)
                .map(|idx| (self.tool_rect(idx), self.dynamic_tool_label(tool))),
            Some(HoverTarget::UndoBtn) => Some((ur, self.lang.tr("Deshacer (Ctrl+Z)", "Undo (Ctrl+Z)"))),
            Some(HoverTarget::RedoBtn) => Some((rr, self.lang.tr("Rehacer (Ctrl+Y)", "Redo (Ctrl+Y)"))),
            Some(HoverTarget::CaptureBtn) => Some((er, self.lang.tr("Capturar recorte del PDF", "Capture PDF snip"))),
            Some(HoverTarget::PasteBtn) => Some((er, self.lang.tr("Pegar (Ctrl+V)", "Paste (Ctrl+V)"))),
            _ => None,
        };
        if let Some((btn, text)) = pill_tip {
            let tw = (text.chars().count() as f32 * 7.0 + 20.0).clamp(80.0, 250.0);
            let tr = Rect {
                x: (btn.x + (btn.w - tw) * 0.5).clamp(8.0, (w - tw - 8.0).max(8.0)),
                y: pill.y + pill.h + 8.0,
                w: tw,
                h: 26.0,
            };
            draw_soft_shadow(painter, tr, 8.0, t.is_dark);
            painter.fill_rounded_rect(tr, 8.0, t.pill_bg);
            painter.stroke_rounded_rect(tr, 8.0, t.border, 1.0);
            painter.draw_text(text, tr, 12.0, false, TextAlign::Center, t.text_primary);
        }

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
                        painter.fill_rounded_rect(r, 15.0, t.accent_soft());
                    } else if is_hover {
                        painter.fill_rounded_rect(r, 15.0, t.btn_hover);
                    }
                    let fg = if is_active {
                        t.accent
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
                        painter.fill_rounded_rect(r, 15.0, t.accent_soft());
                    } else if is_hover {
                        painter.fill_rounded_rect(r, 15.0, t.btn_hover);
                    }
                    let fg = if is_active {
                        t.accent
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
                draw_swatch(painter, cx, cy, (w_val * 0.92).clamp(2.0, 8.2), active_col, t);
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
            draw_icon_sized(painter, Icon::Plus, inc_r, 14.0, t.text_primary);
            if inc_hover {
                tooltip = Some((inc_r.y + inc_r.h * 0.5, "Subir grosor".to_string()));
            }

            let val_label = format!("{:.1}", self.active_stroke_width);
            painter.draw_text(
                &val_label,
                Rect { x: p.x + 4.0, y: inc_r.y + 20.0, w: p.w - 8.0, h: 18.0 },
                12.0,
                true,
                TextAlign::Center,
                t.text_muted,
            );

            let dec_hover = self.hover == Some(HoverTarget::WidthDec);
            painter.fill_rounded_rect(dec_r, 8.0, if dec_hover { t.btn_hover } else { t.strip_bg });
            draw_icon_sized(painter, Icon::Minus, dec_r, 14.0, t.text_primary);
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
            draw_icon_sized(
                painter,
                Icon::Star,
                save_r,
                15.0,
                if save_hover { Color::from_hex(0xFFFFFF) } else { t.text_muted },
            );
            if save_hover {
                tooltip = Some((save_r.y + save_r.h * 0.5, "Guardar grosor predeterminado".to_string()));
            }

            // Separador sutil antes de los íconos toggle de asistencia
            let sep2_y = if panel_tool == Tool::Pen {
                p.y + p.h - 118.0
            } else {
                p.y + p.h - 118.0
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
                    painter.fill_rounded_rect(ar, 15.0, t.accent_soft());
                } else if ar_hover {
                    painter.fill_rounded_rect(ar, 15.0, t.btn_hover);
                }
                draw_straighten_icon(
                    painter,
                    ar,
                    if self.auto_straighten_enabled { t.accent } else { t.text_muted },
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
                    painter.fill_rounded_rect(sr, 15.0, t.accent_soft());
                } else if sr_hover {
                    painter.fill_rounded_rect(sr, 15.0, t.btn_hover);
                }
                draw_scribble_icon(
                    painter,
                    sr,
                    if self.scribble_erase_enabled { t.accent } else { t.text_muted },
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
                    painter.fill_rounded_rect(st_r, 15.0, t.accent_soft());
                } else if st_hover {
                    painter.fill_rounded_rect(st_r, 15.0, t.btn_hover);
                }
                draw_icon(
                    painter,
                    Icon::Stabilizer,
                    st_r,
                    if self.stabilizer_enabled { t.accent } else { t.text_muted },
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
            } else if panel_tool == Tool::Shapes {
                // Toggle Auto-ajuste de formas 1:1 / 45° (solo ícono)
                let mut fr = self.toggle_auto_shape_rect();
                fr.x += slide_x;
                let fr_hover = self.hover == Some(HoverTarget::ToggleAutoShapeSnap);
                if self.auto_shape_snap_enabled {
                    painter.fill_rounded_rect(fr, 15.0, t.accent_soft());
                } else if fr_hover {
                    painter.fill_rounded_rect(fr, 15.0, t.btn_hover);
                }
                draw_snap_shape_icon(
                    painter,
                    fr,
                    if self.auto_shape_snap_enabled { t.accent } else { t.text_muted },
                );
                if fr_hover {
                    let st = if self.auto_shape_snap_enabled { "ON" } else { "OFF" };
                    tooltip = Some((
                        fr.y + fr.h * 0.5,
                        format!("{} ({st})", self.lang.tr("Auto-ajuste 1:1 / 45°", "Snap 1:1 / 45°")),
                    ));
                }

                // Relleno translúcido de figuras cerradas
                let mut fill_r = self.toggle_shape_fill_rect();
                fill_r.x += slide_x;
                let fill_hover = self.hover == Some(HoverTarget::ShapeFillToggle);
                if self.shape_fill {
                    painter.fill_rounded_rect(fill_r, 15.0, t.accent_soft());
                } else if fill_hover {
                    painter.fill_rounded_rect(fill_r, 15.0, t.btn_hover);
                }
                let fg = if self.shape_fill { t.accent } else { t.text_muted };
                draw_icon(painter, Icon::ShapeFill, fill_r, fg);
                if fill_hover {
                    let st = if self.shape_fill { "ON" } else { "OFF" };
                    tooltip = Some((fill_r.y + fill_r.h * 0.5, format!("{} ({st})", self.lang.tr("Relleno", "Fill"))));
                }

                // Línea punteada
                let mut dash_r = self.toggle_shape_dash_rect();
                dash_r.x += slide_x;
                let dash_hover = self.hover == Some(HoverTarget::ShapeDashToggle);
                if self.shape_dashed {
                    painter.fill_rounded_rect(dash_r, 15.0, t.accent_soft());
                } else if dash_hover {
                    painter.fill_rounded_rect(dash_r, 15.0, t.btn_hover);
                }
                let fg = if self.shape_dashed { t.accent } else { t.text_muted };
                draw_icon(painter, Icon::ShapeDash, dash_r, fg);
                if dash_hover {
                    let st = if self.shape_dashed { "ON" } else { "OFF" };
                    tooltip = Some((dash_r.y + dash_r.h * 0.5, format!("{} ({st})", self.lang.tr("Punteada", "Dashed"))));
                }
            }

            // Tooltip flotante al hacer hover sobre cualquier ícono del panel izquierdo
            if let Some((ty, text)) = tooltip {
                let tip_w = (text.chars().count() as f32 * 7.3 + 22.0).clamp(76.0, 270.0);
                let tip_rect = Rect {
                    x: p.x + p.w + 10.0,
                    y: ty - 14.0,
                    w: tip_w,
                    h: 28.0,
                };
                draw_soft_shadow(painter, tip_rect, 8.0, t.is_dark);
                painter.fill_rounded_rect(tip_rect, 8.0, t.pill_bg);
                painter.stroke_rounded_rect(tip_rect, 8.0, t.border, 1.0);
                painter.draw_text(&text, tip_rect, 12.5, false, TextAlign::Center, t.text_primary);
            }
        }

        // 3.5 Panel auxiliar: texto (negrita/subrayado/tachado/tamaño), borrador (modo) o acciones de selección
        if self.show_aux_panel() || self.aux_anim > 0.01 {
            let panel_tool = self.aux_panel_tool();
            let items = self.aux_items();
            if !items.is_empty() {
                let ease = ease_out_cubic(self.aux_anim);
                let slide_x = -68.0 * (1.0 - ease);
                let mut p = self.aux_panel_rect();
                p.x += slide_x;
                draw_soft_shadow(painter, p, 24.0, t.is_dark);
                painter.fill_rounded_rect(p, 24.0, t.pill_bg);
                painter.stroke_rounded_rect(p, 24.0, t.border, 1.0);
                let mut tooltip: Option<(f32, String)> = None;
                let l = self.lang;
                for (i, item) in items.into_iter().enumerate() {
                    let mut r = self.aux_item_rect(i);
                    r.x += slide_x;
                    let active = match item {
                        HoverTarget::TextBold => self.text_bold,
                        HoverTarget::TextUnderline => self.text_underline,
                        HoverTarget::TextStrikethrough => self.text_strikethrough,
                        HoverTarget::EraserMode(partial) => self.partial_eraser == partial,
                        _ => false,
                    };
                    let hover = self.hover == Some(item);
                    if active {
                        painter.fill_rounded_rect(r, 15.0, t.accent_soft());
                    } else if hover {
                        painter.fill_rounded_rect(r, 15.0, t.btn_hover);
                    }
                    let fg = if active { t.accent } else { t.text_primary };
                    let (glyph, icon, tip) = match item {
                        HoverTarget::TextBold => ("B", None, l.tr("Negrita (Ctrl+B)", "Bold (Ctrl+B)")),
                        HoverTarget::TextUnderline => ("U", None, l.tr("Subrayado (Ctrl+U)", "Underline (Ctrl+U)")),
                        HoverTarget::TextStrikethrough => ("S", None, l.tr("Tachado (Ctrl+Shift+X)", "Strikethrough (Ctrl+Shift+X)")),
                        HoverTarget::TextSizeUp => ("A+", None, l.tr("Texto más grande", "Larger text")),
                        HoverTarget::TextSizeDown => ("A−", None, l.tr("Texto más chico", "Smaller text")),
                        HoverTarget::EraserMode(false) => {
                            ("", Some(Icon::EraserWhole), l.tr("Borrar trazos completos", "Erase whole strokes"))
                        }
                        HoverTarget::EraserMode(true) => (
                            "",
                            Some(Icon::EraserPartial),
                            l.tr("Borrador parcial (corta trazos)", "Partial eraser (cuts strokes)"),
                        ),
                        HoverTarget::Sel(SelAction::Copy) => ("", Some(Icon::Copy), l.tr("Copiar (Ctrl+C)", "Copy (Ctrl+C)")),
                        HoverTarget::Sel(SelAction::Cut) => ("", Some(Icon::Cut), l.tr("Cortar (Ctrl+X)", "Cut (Ctrl+X)")),
                        HoverTarget::Sel(SelAction::Paste) => ("", Some(Icon::Paste), l.tr("Pegar (Ctrl+V)", "Paste (Ctrl+V)")),
                        HoverTarget::Sel(SelAction::Duplicate) => {
                            ("", Some(Icon::Duplicate), l.tr("Duplicar (Ctrl+D)", "Duplicate (Ctrl+D)"))
                        }
                        HoverTarget::Sel(SelAction::Delete) => ("", Some(Icon::Trash), l.tr("Borrar (Supr)", "Delete (Del)")),
                        _ => ("", None, ""),
                    };
                    match icon {
                        Some(icon) => draw_icon(painter, icon, r, fg),
                        None => {
                            painter.draw_text(glyph, r, 13.0, true, TextAlign::Center, fg);
                            if item == HoverTarget::TextUnderline {
                                let y = r.y + r.h * 0.5 + 7.5;
                                painter.draw_line_round(r.x + 11.5, y, r.x + r.w - 11.5, y, 1.4, fg);
                            } else if item == HoverTarget::TextStrikethrough {
                                let y = r.y + r.h * 0.5 + 0.5;
                                painter.draw_line_round(r.x + 10.5, y, r.x + r.w - 10.5, y, 1.4, fg);
                            }
                        }
                    }
                    if hover {
                        tooltip = Some((r.y + r.h * 0.5, tip.to_string()));
                    }
                }
                if panel_tool == Tool::Text {
                    let r3 = self.aux_item_rect(3);
                    painter.draw_text(
                        &format!("{:.0}", self.text_size),
                        Rect { x: p.x, y: r3.y + r3.h + 1.0, w: p.w, h: 20.0 },
                        12.0,
                        true,
                        TextAlign::Center,
                        t.text_muted,
                    );
                }
                if let Some((ty, text)) = tooltip {
                    let tip_w = (text.chars().count() as f32 * 7.3 + 22.0).clamp(76.0, 290.0);
                    let tip_rect = Rect { x: p.x + p.w + 10.0, y: ty - 14.0, w: tip_w, h: 28.0 };
                    draw_soft_shadow(painter, tip_rect, 8.0, t.is_dark);
                    painter.fill_rounded_rect(tip_rect, 8.0, t.pill_bg);
                    painter.stroke_rounded_rect(tip_rect, 8.0, t.border, 1.0);
                    painter.draw_text(&text, tip_rect, 12.5, false, TextAlign::Center, t.text_primary);
                }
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
                draw_swatch(painter, cx, cy, 9.5, Color::from_hex(hex), t);

                // Mini botón '×' en hover (o clic derecho) para eliminar colores (excepto el 1.° base)
                if i > 0 && is_hover {
                    let mut dr = self.color_delete_rect(i);
                    dr.x += slide_x;
                    painter.fill_circle(
                        dr.x + dr.w * 0.5,
                        dr.y + dr.h * 0.5,
                        6.5,
                        Color::from_hex(0x52525B),
                    );
                    draw_icon_sized(painter, Icon::Close, dr, 12.5, Color::from_hex(0xFFFFFF));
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
            let r = Rect { x: ccx - 10.0, y: ccy - 10.0, w: 20.0, h: 20.0 };
            draw_icon_sized(painter, Icon::ColorAdd, r, 20.0, t.text_primary);
        }

        // 5. Ventana flotante del selector de color HSV con animación de entrada
        let picker_slide = 22.0 * (1.0 - ease_out_cubic(self.picker_anim));
        let part = if let Some(HoverTarget::Picker(part)) = self.hover { Some(part) } else { None };
        self.color_picker.draw(painter, w, h, t, self.lang, &self.preset_colors, part, picker_slide);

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
                12.5,
                true,
                TextAlign::Left,
                t.danger,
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
                    12.5,
                    is_h,
                    TextAlign::Center,
                    if is_h { Color::from_hex(0xFFFFFF) } else { t.text_primary },
                );
            }
        }

        // Gestor de páginas (debajo de la isla para que sus tooltips queden encima)
        if let Some(tab) = tab
            && tab.pdf.is_none()
            && self.pages_anim > 0.01
        {
            self.draw_pages_panel(painter, tab);
        }

        // 6. Sombra sutil en la píldora inferior de navegación
        if let Some(tab) = tab {
            let nav = self.nav_pill_rect();
            draw_soft_shadow(painter, nav, 19.0, t.is_dark);
            painter.fill_rounded_rect(nav, 19.0, t.pill_bg);
            painter.stroke_rounded_rect(nav, 19.0, t.border, 1.0);

            let sb_r = self.nav_sidebar_rect();
            if self.active_tab_is_pdf() {
                if self.sidebar_open {
                    painter.fill_rounded_rect(sb_r, 14.0, t.btn_active);
                } else if self.hover == Some(HoverTarget::SidebarToggle) {
                    painter.fill_rounded_rect(sb_r, 14.0, t.btn_hover);
                }
                draw_icon_sized(
                    painter,
                    Icon::Sidebar,
                    sb_r,
                    18.0,
                    if self.sidebar_open { Color::from_hex(0xFFFFFF) } else { t.text_primary },
                );
            } else {
                if self.pages_open {
                    painter.fill_rounded_rect(sb_r, 14.0, t.btn_active);
                } else if self.hover == Some(HoverTarget::PagesToggle) {
                    painter.fill_rounded_rect(sb_r, 14.0, t.btn_hover);
                }
                let fg = if self.pages_open { Color::from_hex(0xFFFFFF) } else { t.text_primary };
                draw_icon_sized(painter, Icon::Pages, sb_r, 18.0, fg);
            }

            let prev_r = self.nav_prev_rect();
            if self.hover == Some(HoverTarget::PrevPage) {
                painter.fill_rounded_rect(prev_r, 14.0, t.btn_hover);
            }
            draw_icon_sized(painter, Icon::ChevronLeft, prev_r, 16.0, t.text_primary);

            // Indicador de página editable (clic o Ctrl+G)
            let pl_r = self.nav_page_label_rect();
            let editing_goto = self.text_focus == Some(TextFocus::GoToPage);
            if editing_goto {
                painter.fill_rounded_rect(pl_r, 8.0, t.card_bg);
                painter.stroke_rounded_rect(pl_r, 8.0, t.accent, 1.5);
            } else if self.hover == Some(HoverTarget::PageLabel) {
                painter.fill_rounded_rect(pl_r, 8.0, t.btn_hover);
            }
            let page_label = if editing_goto {
                let caret = if self.caret_visible() { "|" } else { " " };
                format!("{}{caret} / {}", self.goto_text, tab.page_count())
            } else {
                format!("{} / {}", tab.current_page + 1, tab.page_count())
            };
            painter.draw_text(&page_label, pl_r, 12.5, true, TextAlign::Center, t.text_primary);

            let next_r = self.nav_next_rect();
            if self.hover == Some(HoverTarget::NextPage) {
                painter.fill_rounded_rect(next_r, 14.0, t.btn_hover);
            }
            draw_icon_sized(painter, Icon::ChevronRight, next_r, 16.0, t.text_primary);

            painter.fill_rounded_rect(
                Rect { x: nav.x + 204.0, y: nav.y + 9.0, w: 1.0, h: 20.0 },
                0.0,
                t.separator,
            );

            let zout_r = self.nav_zoom_out_rect();
            if self.hover == Some(HoverTarget::ZoomOut) {
                painter.fill_rounded_rect(zout_r, 14.0, t.btn_hover);
            }
            draw_icon_sized(painter, Icon::Minus, zout_r, 16.0, t.text_primary);

            let zoom_label = format!("{}%", (tab.zoom * 100.0).round() as i32);
            painter.draw_text(
                &zoom_label,
                Rect {
                    x: nav.x + 242.0,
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
            draw_icon_sized(painter, Icon::Plus, zin_r, 16.0, t.text_primary);

            painter.fill_rounded_rect(
                Rect { x: nav.x + 331.0, y: nav.y + 9.0, w: 1.0, h: 20.0 },
                0.0,
                t.separator,
            );

            let fw_r = self.nav_fit_width_rect();
            if self.hover == Some(HoverTarget::FitWidth) {
                painter.fill_rounded_rect(fw_r, 14.0, t.btn_hover);
            }
            draw_icon_sized(painter, Icon::FitWidth, fw_r, 19.0, t.text_primary);

            let fh_r = self.nav_fit_height_rect();
            if self.hover == Some(HoverTarget::FitHeight) {
                painter.fill_rounded_rect(fh_r, 14.0, t.btn_hover);
            }
            draw_icon_sized(painter, Icon::FitHeight, fh_r, 19.0, t.text_primary);

            // Tooltip de los botones de la píldora de navegación
            let l = self.lang;
            let footer_rect = |a| self.pages_footer().into_iter().find(|(b, _)| *b == a).map(|(_, r)| r);
            let tip = match self.hover {
                Some(HoverTarget::PagesToggle) => Some((sb_r, l.tr("Páginas (Ctrl+B)", "Pages (Ctrl+B)"))),
                Some(HoverTarget::PageAct(PageAction::MoveUp)) if self.pages_visible() => {
                    footer_rect(PageAction::MoveUp).map(|r| (r, l.tr("Mover antes", "Move earlier")))
                }
                Some(HoverTarget::PageAct(PageAction::MoveDown)) if self.pages_visible() => {
                    footer_rect(PageAction::MoveDown).map(|r| (r, l.tr("Mover después", "Move later")))
                }
                Some(HoverTarget::SidebarToggle) => Some((sb_r, l.tr("Panel lateral (Ctrl+B)", "Side panel (Ctrl+B)"))),
                Some(HoverTarget::PrevPage) => Some((prev_r, l.tr("Página anterior", "Previous page"))),
                Some(HoverTarget::NextPage) => Some((next_r, l.tr("Página siguiente", "Next page"))),
                Some(HoverTarget::PageLabel) => Some((pl_r, l.tr("Ir a página (Ctrl+G)", "Go to page (Ctrl+G)"))),
                Some(HoverTarget::ZoomOut) => Some((zout_r, l.tr("Alejar (Ctrl −)", "Zoom out (Ctrl −)"))),
                Some(HoverTarget::ZoomIn) => Some((self.nav_zoom_in_rect(), l.tr("Acercar (Ctrl +)", "Zoom in (Ctrl +)"))),
                Some(HoverTarget::FitWidth) => Some((fw_r, l.tr("Ajustar al ancho", "Fit width"))),
                Some(HoverTarget::FitHeight) => Some((fh_r, l.tr("Ajustar al alto (Ctrl 0)", "Fit height (Ctrl 0)"))),
                _ => None,
            };
            if let Some((anchor, text)) = tip {
                let tw = (text.chars().count() as f32 * 7.3 + 22.0).clamp(70.0, 260.0);
                let tr = Rect {
                    x: (anchor.x + anchor.w * 0.5 - tw * 0.5).max(4.0),
                    y: anchor.y.min(nav.y) - 36.0,
                    w: tw,
                    h: 28.0,
                };
                draw_soft_shadow(painter, tr, 8.0, t.is_dark);
                painter.fill_rounded_rect(tr, 8.0, t.pill_bg);
                painter.stroke_rounded_rect(tr, 8.0, t.border, 1.0);
                painter.draw_text(text, tr, 12.5, false, TextAlign::Center, t.text_primary);
            }
        }
    }

    /// Gestor de páginas de un cuaderno: grilla de miniaturas y acciones sobre la hoja actual.
    fn draw_pages_panel(&self, painter: &Painter, tab: &NotebookTab) {
        let ease = ease_out_cubic(self.pages_anim);
        let bounds = Rect { x: 0.0, y: 0.0, w: self.last_width, h: self.last_height };
        painter.with_opacity(bounds, ease, || self.draw_pages_panel_content(painter, tab));
    }

    fn draw_pages_panel_content(&self, painter: &Painter, tab: &NotebookTab) {
        let t = self.theme;
        let l = self.lang;
        let white = Color::from_hex(0xFFFFFF);
        let p = self.pages_panel_rect();
        let count = tab.page_count();
        draw_soft_shadow(painter, p, 20.0, t.is_dark);
        painter.fill_rounded_rect(p, 20.0, t.pill_bg);
        painter.stroke_rounded_rect(p, 20.0, t.border, 1.0);

        // Encabezado
        painter.draw_text(
            l.tr("Páginas", "Pages"),
            Rect { x: p.x + PAGES_PAD + 6.0, y: p.y + 11.0, w: 80.0, h: 32.0 },
            15.0,
            true,
            TextAlign::Left,
            t.text_primary,
        );
        painter.draw_text(
            &count.to_string(),
            Rect { x: p.x + PAGES_PAD + if l == Lang::Es { 74.0 } else { 60.0 }, y: p.y + 12.0, w: 60.0, h: 32.0 },
            13.0,
            false,
            TextAlign::Left,
            t.text_muted,
        );
        let button = |r: Rect, action: PageAction, icon: Icon, label: &str, enabled: bool| {
            let hover = enabled && self.hover == Some(HoverTarget::PageAct(action));
            painter.fill_rounded_rect(r, 12.0, if hover { t.btn_hover } else { t.strip_bg });
            let fg = match (enabled, hover, action) {
                (false, ..) => t.separator,
                (_, true, PageAction::Delete) => t.danger,
                _ => t.text_primary,
            };
            if label.is_empty() {
                draw_icon_sized(painter, icon, r, 17.0, fg);
                return;
            }
            draw_icon_sized(painter, icon, Rect { x: r.x + 10.0, y: r.y, w: 18.0, h: r.h }, 17.0, fg);
            painter.draw_text(
                label,
                Rect { x: r.x + 34.0, y: r.y, w: r.w - 38.0, h: r.h },
                12.5,
                false,
                TextAlign::Left,
                fg,
            );
        };
        button(self.pages_insert_rect(), PageAction::Insert, Icon::Plus, l.tr("Hoja nueva", "New page"), true);

        // Grilla
        let grid = self.pages_grid_rect();
        let clip = Rect { x: p.x + 1.0, w: p.w - 2.0, ..grid };
        painter.push_clip(clip);
        let drag = self.page_drag.filter(|d| d.mode == PageDragMode::Reorder);
        let first = (self.pages_scroll / PAGES_CELL_H).floor().max(0.0) as u32 * PAGES_COLS;
        let last = ((self.pages_scroll + grid.h) / PAGES_CELL_H).ceil() as u32 * PAGES_COLS;
        for i in first..last.min(count) {
            let Some(info) = tab.page_info(i) else { continue };
            let r = thumb_in_cell(self.pages_cell_rect(i), info.width, info.height);
            if drag.is_some_and(|d| d.from == Some(i)) {
                // Queda el hueco: la hoja va con el puntero
                painter.stroke_rounded_rect(r, 7.0, t.separator, 1.2);
                continue;
            }
            let current = i == tab.current_page;
            let hover = self.hover == Some(HoverTarget::PagesThumb(i)) && drag.is_none();
            self.draw_page_thumb(painter, tab, &info, r, clip);
            let (color, width) = if current {
                (t.accent, 2.5)
            } else if hover {
                (t.text_muted, 1.5)
            } else {
                (t.border, 1.0)
            };
            painter.stroke_rounded_rect(r.inflate(width * 0.5), 7.0, color, width);
            let label = (i + 1).to_string();
            let pw = 16.0 + label.len() as f32 * 7.5;
            let pill = Rect { x: r.x + (r.w - pw) * 0.5, y: r.y + r.h - 28.0, w: pw, h: 21.0 };
            painter.fill_rounded_rect(pill, 7.0, if current { t.btn_active } else { t.pill_bg.with_alpha(0.92) });
            if !current {
                painter.stroke_rounded_rect(pill, 7.0, t.border, 1.0);
            }
            painter.draw_text(&label, pill, 12.5, true, TextAlign::Center, if current { white } else { t.text_primary });
        }
        if (first..last).contains(&count) {
            let (pw, ph) = tab.page_info(count.saturating_sub(1)).map_or((595.0, 842.0), |i| (i.width, i.height));
            let r = thumb_in_cell(self.pages_cell_rect(count), pw, ph);
            let hover = self.hover == Some(HoverTarget::PagesAdd);
            painter.fill_rounded_rect(r, 7.0, if hover { t.btn_hover } else { t.strip_bg });
            painter.stroke_rounded_rect(r, 7.0, if hover { t.accent } else { t.border }, 1.2);
            draw_icon_sized(painter, Icon::Plus, r, 26.0, if hover { t.accent } else { t.text_muted });
        }
        if let Some(d) = drag {
            // Barra donde va a caer (al final de una fila se dibuja en esa fila, no en la siguiente)
            let slot = self.pages_drop_slot(d.cur.0, d.cur.1, count);
            let row_end = slot > 0 && slot % PAGES_COLS == 0 && d.cur.0 > grid.x + grid.w * 0.5;
            let c = self.pages_cell_rect(if row_end { slot - 1 } else { slot });
            let x = if row_end { c.x + c.w } else { c.x };
            painter.fill_rounded_rect(Rect { x: x - 1.5, y: c.y + 8.0, w: 3.0, h: c.h - 16.0 }, 1.5, t.accent);
        }
        painter.pop_clip();

        // Indicador de desplazamiento
        let max = self.pages_max_scroll();
        if max > 0.5 {
            let bar_h = (grid.h * grid.h / self.pages_content_h()).max(28.0);
            let y = grid.y + (grid.h - bar_h) * (self.pages_scroll / max);
            painter.fill_rounded_rect(Rect { x: p.x + p.w - 8.0, y, w: 3.0, h: bar_h }, 1.5, t.separator);
        }

        // Pie
        for (action, r) in self.pages_footer() {
            let (icon, label, enabled) = match action {
                PageAction::Duplicate => (Icon::Duplicate, l.tr("Duplicar", "Duplicate"), true),
                PageAction::Template => (Icon::Notebook, l.tr("Diseño", "Design"), true),
                PageAction::MoveUp => (Icon::ChevronLeft, "", tab.current_page > 0),
                PageAction::MoveDown => (Icon::ChevronRight, "", tab.current_page + 1 < count),
                _ => (Icon::Trash, l.tr("Borrar", "Delete"), count > 1),
            };
            button(r, action, icon, label, enabled);
        }

        // La hoja que se arrastra, por encima de todo
        if let Some(d) = drag
            && let Some(info) = d.from.and_then(|i| tab.page_info(i))
        {
            let cell = Rect {
                x: d.cur.0 - PAGES_CELL_W * 0.5,
                y: d.cur.1 - PAGES_CELL_H * 0.5,
                w: PAGES_CELL_W,
                h: PAGES_CELL_H,
            };
            let r = thumb_in_cell(cell, info.width, info.height);
            draw_page_shadow(painter, r, t.is_dark);
            self.draw_page_thumb(painter, tab, &info, r, r);
            painter.stroke_rounded_rect(r, 7.0, t.accent, 2.0);
        }
    }

    /// Miniatura completa de una hoja de cuaderno.
    fn draw_page_thumb(
        &self,
        painter: &Painter,
        tab: &NotebookTab,
        info: &graphite_core::PageInfo,
        r: Rect,
        clip: Rect,
    ) {
        let (w, h) = (info.width.max(1.0), info.height.max(1.0));
        let rev = tab.current_rev;
        painter.fill_rounded_rect(r, 7.0, paper_bg_color(tab.page_paper));
        painter.push_clip(r);
        draw_page_template(painter, r, w, h, info.template, tab.page_paper, clip);
        tab.images.draw_page(painter, info.id, r, w, h, rev, clip);
        tab.ink.draw_page(painter, info.id, r, w, h, rev, clip);
        tab.shapes.draw_page(painter, info.id, r, w, h, rev, clip);
        tab.text_boxes.draw_page(painter, info.id, r, w, h, self.theme.accent, rev, false, clip);
        painter.pop_clip();
    }

    /// Vista limpia de pantalla completa (Modo Presentación — `F11` / `Esc`).
    fn draw_presentation_view(&self, painter: &Painter, tab_idx: usize) {
        let Some(tab) = self.tabs.get(tab_idx) else {
            return;
        };
        let t = self.theme;
        let (page, _, _) = self.presentation_page_rect(tab);
        if let Some(info) = tab.page_info(tab.current_page) {
            let view = Rect { x: 0.0, y: 0.0, w: self.last_width, h: self.last_height };
            self.draw_pages(painter, tab, &[(info, page)], view, Color::from_hex(0x09090B), false, false);
        }

        // Barra discreta inferior de presentación
        let bar = self.present_bar_rect();
        draw_soft_shadow(painter, bar, 18.0, true);
        painter.fill_rounded_rect(bar, 18.0, Color::from_hex_alpha(0x1E1E26, 0.92));
        painter.stroke_rounded_rect(bar, 18.0, Color::from_hex(0x363646), 1.0);

        let prev_r = self.present_prev_rect();
        if self.hover == Some(HoverTarget::PrevPage) {
            painter.fill_rounded_rect(prev_r, 14.0, Color::from_hex(0x323240));
        }
        draw_icon_sized(painter, Icon::ChevronLeft, prev_r, 16.0, Color::from_hex(0xF4F4F5));

        let label = format!("{} / {}", tab.current_page + 1, tab.page_count());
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
        draw_icon_sized(painter, Icon::ChevronRight, next_r, 16.0, Color::from_hex(0xF4F4F5));

        painter.fill_rect(
            Rect { x: bar.x + 142.0, y: bar.y + 9.0, w: 1.0, h: 18.0 },
            Color::from_hex(0x363646),
        );

        let exit_r = self.present_exit_rect();
        if self.hover == Some(HoverTarget::PresentExit) {
            painter.fill_rounded_rect(exit_r, 14.0, t.btn_active);
        }
        painter.draw_text(
            self.lang.tr("Salir", "Exit"),
            exit_r,
            12.5,
            false,
            TextAlign::Center,
            Color::from_hex(0xF4F4F5),
        );
    }

    /// Panel lateral: miniaturas con gestión de páginas, índice del PDF y búsqueda.
    fn draw_sidebar(&self, painter: &Painter, tab: &NotebookTab) {
        let t = self.theme;
        let l = self.lang;
        let sr = self.sidebar_rect();
        painter.fill_rect(sr, t.strip_bg);
        painter.fill_rect(Rect { x: sr.x + sr.w - 1.0, y: sr.y, w: 1.0, h: sr.h }, t.border);

        let labels = [
            (SideTab::Pages, l.tr("Páginas", "Pages")),
            (SideTab::Outline, l.tr("Índice", "Outline")),
            (SideTab::Search, l.tr("Buscar", "Search")),
        ];
        for (i, (st, label)) in labels.into_iter().enumerate() {
            let r = self.sidebar_tab_rect(i);
            let active = self.side_tab == st;
            if active {
                painter.fill_rounded_rect(r, 8.0, t.btn_active);
            } else if self.hover == Some(HoverTarget::SidebarTab(st)) {
                painter.fill_rounded_rect(r, 8.0, t.btn_hover);
            }
            let fg = if active { Color::from_hex(0xFFFFFF) } else { t.text_primary };
            painter.draw_text(label, r, 12.5, active, TextAlign::Center, fg);
        }

        if self.side_tab == SideTab::Search {
            let br = self.sidebar_search_rect();
            let focused = self.text_focus == Some(TextFocus::Search);
            painter.fill_rounded_rect(br, 8.0, t.card_bg);
            painter.stroke_rounded_rect(br, 8.0, if focused { t.accent } else { t.border }, if focused { 1.5 } else { 1.0 });
            let caret = if focused && self.caret_visible() { "|" } else { "" };
            let (txt, fg) = if self.search_query.is_empty() && !focused {
                (l.tr("Buscar en el PDF (Ctrl+F)", "Search the PDF (Ctrl+F)").to_string(), t.text_muted)
            } else {
                (format!("{}{caret}", self.search_query), t.text_primary)
            };
            painter.draw_text(
                &truncate_ellipsis(&txt, 30),
                Rect { x: br.x + 10.0, y: br.y, w: br.w - 64.0, h: br.h },
                12.0,
                false,
                TextAlign::Left,
                fg,
            );
            if !self.search_hits.is_empty() {
                painter.draw_text(
                    &format!("{}/{}", self.search_index + 1, self.search_hits.len()),
                    Rect { x: br.x + br.w - 58.0, y: br.y, w: 52.0, h: br.h },
                    12.0,
                    false,
                    TextAlign::Center,
                    t.text_muted,
                );
            }
        }

        let list = self.sidebar_list_rect();
        painter.push_clip(list);
        match self.side_tab {
            SideTab::Pages => {
                let first = (self.sidebar_scroll / Self::THUMB_ROW_H).floor().max(0.0) as u32;
                let last = ((self.sidebar_scroll + list.h) / Self::THUMB_ROW_H).ceil() as u32;
                for i in first..last.min(tab.page_count()) {
                    let Some(info) = tab.page_info(i) else { continue };
                    let r = self.sidebar_thumb_rect(tab, i);
                    let current = i == tab.current_page;
                    let hover = self.hover == Some(HoverTarget::SidebarThumb(i));
                    let frame = r.inflate(4.0);
                    if current {
                        painter.fill_rounded_rect(frame, 6.0, t.accent.with_alpha(0.18));
                    } else if hover {
                        painter.fill_rounded_rect(frame, 6.0, t.btn_hover);
                    }
                    // Fondo de la miniatura (miniatura del PDF en caché; si no, hoja con su diseño)
                    let drew_pdf = match (info.source, &tab.pdf) {
                        // Las que falten se van haciendo de a pocas por cuadro
                        (Some(src), Some(doc)) => painter.draw_pdf_thumbnail(doc.native(), src, r),
                        _ => false,
                    };
                    if !drew_pdf {
                        let bg = if info.source.is_some() { Color::from_hex(0xFFFFFF) } else { paper_bg_color(tab.page_paper) };
                        painter.fill_rect(r, bg);
                        if info.source.is_none() {
                            draw_page_template(painter, r, info.width, info.height, info.template, tab.page_paper, list);
                        }
                    }
                    let rev = tab.current_rev;
                    tab.ink.draw_page(painter, info.id, r, info.width, info.height, rev, list);
                    tab.shapes.draw_page(painter, info.id, r, info.width, info.height, rev, list);
                    painter.stroke_rect_styled(r, if current { t.accent } else { t.border }, if current { 2.0 } else { 1.0 }, false);
                    painter.draw_text(
                        &(i + 1).to_string(),
                        Rect { x: 0.0, y: r.y + r.h + 4.0, w: SIDEBAR_W, h: 18.0 },
                        12.0,
                        current,
                        TextAlign::Center,
                        if current { t.accent } else { t.text_muted },
                    );
                }
            }
            SideTab::Outline => match &tab.pdf_info {
                Some(info) if !info.outline.is_empty() => {
                    for (i, item) in info.outline.iter().enumerate() {
                        let r = self.sidebar_row_rect(i, Self::LIST_ROW_H);
                        if r.y + r.h < list.y || r.y > list.y + list.h {
                            continue;
                        }
                        if self.hover == Some(HoverTarget::SidebarOutline(i)) {
                            painter.fill_rounded_rect(r, 6.0, t.btn_hover);
                        }
                        let indent = (item.level.min(5) as f32) * 12.0;
                        painter.draw_text(
                            &truncate_ellipsis(&item.title, 27 - item.level.min(5) as usize * 2),
                            Rect { x: r.x + 6.0 + indent, y: r.y, w: r.w - 44.0 - indent, h: r.h },
                            12.5,
                            item.level == 0,
                            TextAlign::Left,
                            t.text_primary,
                        );
                        painter.draw_text(
                            &(item.page + 1).to_string(),
                            Rect { x: r.x + r.w - 38.0, y: r.y, w: 34.0, h: r.h },
                            12.0,
                            false,
                            TextAlign::Center,
                            t.text_muted,
                        );
                    }
                }
                _ => {
                    let msg = if tab.pdf.is_none() {
                        l.tr("Los cuadernos no tienen índice.", "Notebooks have no outline.")
                    } else if tab.pdf_info.is_none() {
                        l.tr("Leyendo el índice…", "Reading the outline…")
                    } else {
                        l.tr("Este PDF no tiene índice.", "This PDF has no outline.")
                    };
                    painter.draw_text(msg, Rect { x: 12.0, y: list.y + 8.0, w: SIDEBAR_W - 24.0, h: 24.0 }, 12.5, false, TextAlign::Left, t.text_muted);
                }
            },
            SideTab::Search => {
                if tab.pdf.is_none() {
                    painter.draw_text(
                        l.tr("La búsqueda funciona en el texto de los PDFs.", "Search works on PDF text."),
                        Rect { x: 12.0, y: list.y + 8.0, w: SIDEBAR_W - 24.0, h: 24.0 },
                        12.0,
                        false,
                        TextAlign::Left,
                        t.text_muted,
                    );
                }
                for (i, hit) in self.search_hits.iter().enumerate() {
                    let r = self.sidebar_row_rect(i, Self::HIT_ROW_H);
                    if r.y + r.h < list.y || r.y > list.y + list.h {
                        continue;
                    }
                    let active = i == self.search_index;
                    if active {
                        painter.fill_rounded_rect(r, 6.0, t.accent.with_alpha(0.18));
                    } else if self.hover == Some(HoverTarget::SidebarSearchHit(i)) {
                        painter.fill_rounded_rect(r, 6.0, t.btn_hover);
                    }
                    painter.draw_text(
                        &format!("{} {}", l.tr("Página", "Page"), hit.page + 1),
                        Rect { x: r.x + 8.0, y: r.y + 2.0, w: r.w - 16.0, h: 18.0 },
                        12.0,
                        true,
                        TextAlign::Left,
                        t.accent,
                    );
                    painter.draw_text_block(&hit.snippet, r.x + 8.0, r.y + 20.0, r.w - 16.0, 11.5, false, t.text_primary);
                }
            }
        }
        painter.pop_clip();

        // Acciones sobre la página actual
        if self.side_tab == SideTab::Pages {
            let labels: [(&str, &str); 6] = [
                ("+ Hoja", "+ Page"),
                ("Duplicar", "Duplicate"),
                ("Borrar", "Delete"),
                ("▲ Subir", "▲ Up"),
                ("▼ Bajar", "▼ Down"),
                ("Diseño", "Design"),
            ];
            for (i, (a, (es, en))) in Self::PAGE_ACTIONS.iter().zip(labels).enumerate() {
                let r = self.page_action_rect(i);
                let hover = self.hover == Some(HoverTarget::PageAct(*a));
                painter.fill_rounded_rect(r, 7.0, if hover { t.btn_hover } else { t.card_bg });
                painter.stroke_rounded_rect(r, 7.0, t.border, 1.0);
                painter.draw_text(l.tr(es, en), r, 12.0, false, TextAlign::Center, t.text_primary);
            }
        }
    }

    fn draw_export_dialog(&self, painter: &Painter, w: f32, h: f32, t: Theme) {
        let Some(dlg) = &self.export_dialog else { return };
        let l = self.lang;
        painter.fill_rect(Rect { x: 0.0, y: 0.0, w, h }, Color::from_hex_alpha(0x000000, 0.35));
        let m = self.export_dialog_rect();
        draw_soft_shadow(painter, m, 14.0, t.is_dark);
        painter.fill_rounded_rect(m, 14.0, t.pill_bg);
        painter.stroke_rounded_rect(m, 14.0, t.border, 1.0);
        painter.draw_text(
            l.tr("Exportar a PDF", "Export to PDF"),
            Rect { x: m.x + 20.0, y: m.y + 14.0, w: m.w - 40.0, h: 28.0 },
            15.0,
            true,
            TextAlign::Left,
            t.text_primary,
        );
        let count = self.active_idx().map(|i| self.tabs[i].page_count()).unwrap_or(0);
        let options = [
            (ExportRange::All, format!("{} ({count})", l.tr("Todas las páginas", "All pages"))),
            (ExportRange::Current, l.tr("Página actual", "Current page").to_string()),
            (ExportRange::Custom, l.tr("Páginas:", "Pages:").to_string()),
        ];
        for (i, (range, label)) in options.iter().enumerate() {
            let r = self.export_option_rect(i);
            let on = dlg.range == *range;
            painter.stroke_circle(r.x + 10.0, r.y + r.h * 0.5, 7.0, if on { t.accent } else { t.border }, 1.5);
            if on {
                painter.fill_circle(r.x + 10.0, r.y + r.h * 0.5, 4.0, t.accent);
            }
            painter.draw_text(label, Rect { x: r.x + 26.0, y: r.y, w: 220.0, h: r.h }, 12.5, false, TextAlign::Left, t.text_primary);
        }
        let ir = self.export_range_input_rect();
        let focused = self.text_focus == Some(TextFocus::ExportRange);
        painter.fill_rounded_rect(ir, 6.0, t.card_bg);
        painter.stroke_rounded_rect(ir, 6.0, if focused { t.accent } else { t.border }, 1.0);
        let caret = if focused && self.caret_visible() { "|" } else { "" };
        let (txt, fg) = if dlg.custom.is_empty() && !focused {
            ("1-3, 5".to_string(), t.text_muted)
        } else {
            (format!("{}{caret}", dlg.custom), t.text_primary)
        };
        painter.draw_text(&txt, Rect { x: ir.x + 8.0, y: ir.y, w: ir.w - 12.0, h: ir.h }, 12.0, false, TextAlign::Left, fg);

        let pr = self.export_print_rect();
        let cb = Rect { x: pr.x + 3.0, y: pr.y + 7.0, w: 16.0, h: 16.0 };
        painter.stroke_rounded_rect(cb, 4.0, if dlg.print_friendly { t.accent } else { t.border }, 1.5);
        if dlg.print_friendly {
            painter.fill_rounded_rect(cb.inflate(-3.0), 2.0, t.accent);
        }
        painter.draw_text(
            l.tr("Modo impresión (hoja blanca, tinta clara en negro)", "Print mode (white paper, light ink as black)"),
            Rect { x: pr.x + 26.0, y: pr.y, w: pr.w - 26.0, h: pr.h },
            12.0,
            false,
            TextAlign::Left,
            t.text_primary,
        );

        let cr = self.export_cancel_rect();
        painter.fill_rounded_rect(cr, 8.0, t.card_bg);
        painter.stroke_rounded_rect(cr, 8.0, t.border, 1.0);
        painter.draw_text(l.tr("Cancelar", "Cancel"), cr, 12.0, false, TextAlign::Center, t.text_primary);
        let or = self.export_ok_rect();
        painter.fill_rounded_rect(or, 8.0, t.btn_active);
        painter.draw_text(l.tr("Exportar", "Export"), or, 12.0, true, TextAlign::Center, Color::from_hex(0xFFFFFF));
    }

    /// Aviso flotante (guardado, errores, exportación...) visible en cualquier pantalla.
    fn draw_toast(&self, painter: &Painter, w: f32, h: f32, t: Theme) {
        let Some(hint) = &self.status_hint else { return };
        if self.status_until.is_none() {
            return;
        }
        let text = truncate_ellipsis(hint, 110);
        let tw = (text.chars().count() as f32 * 6.9 + 36.0).clamp(160.0, (w - 40.0).max(160.0));
        let bottom = if matches!(self.screen, Screen::Notebook(_)) && !self.presentation_mode { 108.0 } else { 64.0 };
        let r = Rect { x: (w - tw) * 0.5, y: (h - bottom).max(60.0), w: tw, h: 34.0 };
        draw_soft_shadow(painter, r, 17.0, t.is_dark);
        painter.fill_rounded_rect(r, 17.0, t.pill_bg);
        painter.stroke_rounded_rect(r, 17.0, t.accent, 1.0);
        painter.draw_text(&text, r, 12.0, false, TextAlign::Center, t.text_primary);
    }

    fn draw_home_view(&self, painter: &Painter, _w: f32) {
        let t = self.theme;
        let ox = self.home_origin_x();
        let cw = self.home_content_w();
        let compact = self.home_compact();
        let fw = self.home_folders_w();
        let body_y = self.home_body_y();

        // Encabezado del Menú de Inicio
        painter.draw_text(
            "GraphitePDF",
            Rect { x: ox, y: 100.0, w: cw, h: 36.0 },
            if compact { 23.0 } else { 26.0 },
            true,
            TextAlign::Left,
            t.text_primary,
        );
        let subtitle = if compact {
            self.lang.tr(
                "Arrastrá para organizar · clic derecho o ✎ para renombrar",
                "Drag to organize · right-click or ✎ to rename",
            )
        } else {
            self.lang.tr(
                "Arrastrá cuadernos o carpetas para organizar · clic derecho o ✎ para renombrar",
                "Drag notebooks or folders to organize · right-click or ✎ to rename",
            )
        };
        painter.draw_text(
            subtitle,
            Rect { x: ox, y: 138.0, w: cw, h: 22.0 },
            if compact { 12.0 } else { 13.0 },
            false,
            TextAlign::Left,
            t.text_muted,
        );

        let l = self.lang;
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
        if compact {
            draw_icon_sized(
                painter,
                Icon::NewNotebook,
                Rect { x: new_card.x + 12.0, y: new_card.y + 10.0, w: 20.0, h: 22.0 },
                18.0,
                t.accent,
            );
            painter.draw_text(
                l.tr("Nuevo cuaderno", "New notebook"),
                Rect { x: new_card.x + 36.0, y: new_card.y + 10.0, w: new_card.w - 44.0, h: 22.0 },
                13.0,
                true,
                TextAlign::Left,
                t.text_primary,
            );
            let new_sub = if let Some(fname) = self.selected_folder_name() {
                format!("{}: {}", l.tr("En", "In"), truncate_ellipsis(&fname, 16))
            } else {
                l.tr("Hoja A4 nueva", "New A4 sheet").to_string()
            };
            painter.draw_text(
                &new_sub,
                Rect { x: new_card.x + 12.0, y: new_card.y + 35.0, w: new_card.w - 22.0, h: 18.0 },
                11.5,
                false,
                TextAlign::Left,
                if self.selected_folder.is_some() { t.accent } else { t.text_muted },
            );
        } else {
            draw_home_icon(
                painter,
                0,
                Rect { x: new_card.x + 14.0, y: new_card.y + 16.0, w: 22.0, h: 24.0 },
                t.accent,
            );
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
                12.5,
                false,
                TextAlign::Left,
                if self.selected_folder.is_some() { t.accent } else { t.text_muted },
            );
        }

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
        if compact {
            draw_icon_sized(
                painter,
                Icon::OpenDocument,
                Rect { x: pdf_card.x + 12.0, y: pdf_card.y + 10.0, w: 20.0, h: 22.0 },
                18.0,
                t.text_primary,
            );
            painter.draw_text(
                l.tr("Abrir PDF", "Open PDF"),
                Rect { x: pdf_card.x + 36.0, y: pdf_card.y + 10.0, w: pdf_card.w - 44.0, h: 22.0 },
                13.0,
                true,
                TextAlign::Left,
                t.text_primary,
            );
            painter.draw_text(
                l.tr("Anotar un PDF", "Annotate a PDF"),
                Rect { x: pdf_card.x + 12.0, y: pdf_card.y + 35.0, w: pdf_card.w - 22.0, h: 18.0 },
                11.5,
                false,
                TextAlign::Left,
                t.text_muted,
            );
        } else {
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
                12.5,
                false,
                TextAlign::Left,
                t.text_muted,
            );
        }

        // Tarjetas: Importar y Exportar (verticales en ventana ancha, 2.ª fila compacta en 2×2)
        let imp_card = self.home_import_card();
        draw_soft_shadow(painter, imp_card, 12.0, t.is_dark);
        let imp_bg = if self.hover == Some(HoverTarget::HomeImportNotebooks) {
            t.btn_hover
        } else {
            t.card_bg
        };
        painter.fill_rounded_rect(imp_card, 12.0, imp_bg);
        painter.stroke_rounded_rect(imp_card, 12.0, t.border, 1.0);
        if compact {
            draw_icon_sized(
                painter,
                Icon::Import,
                Rect { x: imp_card.x + 12.0, y: imp_card.y + 10.0, w: 20.0, h: 22.0 },
                18.0,
                t.text_primary,
            );
            painter.draw_text(
                l.tr("Importar", "Import"),
                Rect { x: imp_card.x + 36.0, y: imp_card.y + 10.0, w: imp_card.w - 44.0, h: 22.0 },
                13.0,
                true,
                TextAlign::Left,
                t.text_primary,
            );
            painter.draw_text(
                l.tr("Cuadernos o .zip", "Notebooks or .zip"),
                Rect { x: imp_card.x + 12.0, y: imp_card.y + 35.0, w: imp_card.w - 22.0, h: 18.0 },
                11.5,
                false,
                TextAlign::Left,
                t.text_muted,
            );
        } else {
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
        }

        let exp_card = self.home_export_card();
        draw_soft_shadow(painter, exp_card, 12.0, t.is_dark);
        let exp_bg = if self.hover == Some(HoverTarget::HomeExportNotebooks) {
            t.btn_hover
        } else {
            t.card_bg
        };
        painter.fill_rounded_rect(exp_card, 12.0, exp_bg);
        painter.stroke_rounded_rect(exp_card, 12.0, t.border, 1.0);
        if compact {
            draw_icon_sized(
                painter,
                Icon::Export,
                Rect { x: exp_card.x + 12.0, y: exp_card.y + 10.0, w: 20.0, h: 22.0 },
                18.0,
                t.text_primary,
            );
            painter.draw_text(
                l.tr("Exportar", "Export"),
                Rect { x: exp_card.x + 36.0, y: exp_card.y + 10.0, w: exp_card.w - 44.0, h: 22.0 },
                13.0,
                true,
                TextAlign::Left,
                t.text_primary,
            );
            painter.draw_text(
                l.tr("Respaldo .zip", ".zip backup"),
                Rect { x: exp_card.x + 12.0, y: exp_card.y + 35.0, w: exp_card.w - 22.0, h: 18.0 },
                11.5,
                false,
                TextAlign::Left,
                t.text_muted,
            );
        } else {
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
        }

        // --- Columna izquierda: Árbol expandible de carpetas ---
        painter.draw_text(
            l.tr("Carpetas", "Folders"),
            Rect { x: ox, y: body_y, w: fw, h: 22.0 },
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
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                draw_icon_sized(
                    painter,
                    arrow,
                    Rect { x: fr.x + 4.0 + indent, y: fr.y, w: 16.0, h: fr.h },
                    14.0,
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
                draw_icon_sized(painter, Icon::Edit, ren_r, 14.5, fg);
                if self.hover == Some(HoverTarget::HomeFolderDelete(folder.id)) {
                    painter.fill_rounded_rect(del_r, 5.0, Color::from_hex(0x52525B));
                    draw_icon_sized(painter, Icon::Close, del_r, 16.0, Color::from_hex(0xFFFFFF));
                } else {
                    draw_icon_sized(painter, Icon::Close, del_r, 16.0, fg);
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
        let rx = self.home_right_x();
        let rw = self.home_right_w();
        let list_y = body_y + 30.0;
        let visible_tabs = self.visible_home_tab_indices();
        let rec_y = self.home_recents_start_y();
        let title_max_chars = (((rw - 134.0) / 7.2).floor() as usize).max(10);

        if let Some(folder_name) = self.selected_folder_name() {
            // Vista tipo Google Drive dentro de la carpeta (sin títulos "Abiertos ahora" ni "Recientes")
            let header = truncate_ellipsis(&folder_name, (((rw - 92.0) / 7.8).floor() as usize).max(10));
            painter.draw_text(
                &header,
                Rect { x: rx, y: body_y - 2.0, w: (rw - 88.0).max(80.0), h: 24.0 },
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
            painter.draw_text("← Volver", back_r, 12.5, false, TextAlign::Center, t.text_primary);

            let subs = self.direct_subfolders();
            // La columna se desplaza con la rueda dentro de la carpeta
            let clip_y = list_y - 4.0;
            painter.push_clip(Rect { x: rx - 4.0, y: clip_y, w: rw + 12.0, h: (self.last_height - clip_y).max(10.0) });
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
                let sub_max = (((sr.w - 84.0) / 7.5).floor() as usize).max(10);
                let label = format!("📁  {}", truncate_ellipsis(&sub.name, sub_max));
                painter.draw_text(
                    &label,
                    Rect { x: sr.x + 14.0, y: sr.y, w: (sr.w - 84.0).max(40.0), h: sr.h },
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
                    draw_icon_sized(painter, Icon::Edit, ren_r, 15.5, t.text_primary);
                    if self.hover == Some(HoverTarget::HomeFolderDelete(sub.id)) {
                        painter.fill_rounded_rect(del_r, 6.0, Color::from_hex(0x52525B));
                        draw_icon_sized(painter, Icon::Close, del_r, 17.0, Color::from_hex(0xFFFFFF));
                    } else {
                        draw_icon_sized(painter, Icon::Close, del_r, 17.0, t.text_muted);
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
                let title = truncate_ellipsis(&tab.title, title_max_chars);
                painter.draw_text(
                    &title,
                    Rect { x: r.x + 14.0, y: r.y, w: (r.w - 134.0).max(40.0), h: r.h },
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
                    draw_icon_sized(painter, Icon::Edit, ren_r, 15.5, t.text_primary);
                }
                painter.draw_text(
                    "Abierto →",
                    Rect { x: r.x + r.w - 86.0, y: r.y, w: 74.0, h: r.h },
                    12.5,
                    false,
                    TextAlign::Center,
                    t.accent,
                );
            }

            for (i, entry) in self.recents.iter().enumerate() {
                let r = self.home_recent_card(i);
                let row_hover = self.hover == Some(HoverTarget::HomeRecentCard(i))
                    || self.hover == Some(HoverTarget::HomeRecentRename(i));
                painter.fill_rounded_rect(r, 9.0, if row_hover { t.btn_hover } else { t.card_bg });
                painter.stroke_rounded_rect(r, 9.0, t.border, 1.0);
                let title = truncate_ellipsis(&entry.title, title_max_chars);
                painter.draw_text(
                    &title,
                    Rect { x: r.x + 14.0, y: r.y, w: (r.w - 134.0).max(40.0), h: r.h },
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
                    draw_icon_sized(painter, Icon::Edit, ren_r, 15.5, t.text_primary);
                }
                let badge = if entry.kind == "pdf" { "PDF" } else { ".notebook" };
                painter.draw_text(
                    badge,
                    Rect { x: r.x + r.w - 88.0, y: r.y, w: 76.0, h: r.h },
                    12.5,
                    true,
                    TextAlign::Center,
                    t.text_muted,
                );
            }

            painter.pop_clip();
            if subs.is_empty() && visible_tabs.is_empty() && self.recents.is_empty() {
                painter.draw_text(
                    l.tr(
                        "Esta carpeta está vacía. Creá un cuaderno o arrastrá archivos acá.",
                        "This folder is empty. Create a notebook or drop files here.",
                    ),
                    Rect { x: rx, y: list_y + 6.0, w: rw, h: 28.0 },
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
                Rect { x: rx, y: body_y, w: rw, h: 22.0 },
                13.0,
                true,
                TextAlign::Left,
                t.text_muted,
            );

            if visible_tabs.is_empty() {
                painter.draw_text(
                    l.tr("No hay pestañas abiertas.", "No open tabs."),
                    Rect { x: rx, y: list_y, w: rw, h: 32.0 },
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
                    let title = truncate_ellipsis(&tab.title, title_max_chars);
                    painter.draw_text(
                        &title,
                        Rect { x: r.x + 14.0, y: r.y, w: (r.w - 134.0).max(40.0), h: r.h },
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
                        draw_icon_sized(painter, Icon::Edit, ren_r, 15.5, t.text_primary);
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
                Rect { x: rx, y: rec_y - 28.0, w: rw, h: 22.0 },
                13.0,
                true,
                TextAlign::Left,
                t.text_muted,
            );

            if self.recents.is_empty() {
                painter.draw_text(
                    l.tr(
                        "Los PDFs y .notebook que abras o guardes aparecerán acá.",
                        "PDFs and notebooks you open or save will appear here.",
                    ),
                    Rect { x: rx, y: rec_y, w: rw, h: 28.0 },
                    12.5,
                    false,
                    TextAlign::Left,
                    t.text_muted,
                );
            } else {
                for (i, entry) in self.recents.iter().take(HOME_RECENTS_ROOT).enumerate() {
                    let r = self.home_recent_card(i);
                    let row_hover = self.hover == Some(HoverTarget::HomeRecentCard(i))
                        || self.hover == Some(HoverTarget::HomeRecentRename(i));
                    painter.fill_rounded_rect(r, 9.0, if row_hover { t.btn_hover } else { t.card_bg });
                    painter.stroke_rounded_rect(r, 9.0, t.border, 1.0);
                    let title = truncate_ellipsis(&entry.title, title_max_chars);
                    painter.draw_text(
                        &title,
                        Rect { x: r.x + 14.0, y: r.y, w: (r.w - 134.0).max(40.0), h: r.h },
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
                        draw_icon_sized(painter, Icon::Edit, ren_r, 15.5, t.text_primary);
                    }
                    let badge = if entry.kind == "pdf" { "PDF" } else { ".notebook" };
                    painter.draw_text(
                        badge,
                        Rect { x: r.x + r.w - 88.0, y: r.y, w: 76.0, h: r.h },
                        12.5,
                        true,
                        TextAlign::Center,
                        t.text_muted,
                    );
                }
            }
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
/// Índice final de la hoja `from` si se suelta en el lugar `slot` (contado antes de sacarla).
fn drop_target(from: u32, slot: u32) -> u32 {
    if slot > from { slot - 1 } else { slot }
}

/// Hoja de `w`×`h` centrada en una celda del gestor de páginas.
fn thumb_in_cell(cell: Rect, w: f32, h: f32) -> Rect {
    let k = ((cell.w - 18.0) / w.max(1.0)).min((cell.h - 18.0) / h.max(1.0));
    let (tw, th) = (w * k, h * k);
    Rect { x: cell.x + (cell.w - tw) * 0.5, y: cell.y + (cell.h - th) * 0.5, w: tw, h: th }
}

/// Lupa del gotero: píxeles ampliados alrededor del puntero y el código del color central.
fn draw_loupe(painter: &Painter, x: f32, y: f32, w: f32, pixels: &[Option<u32>], hex: u32, t: Theme) {
    let r = 54.0;
    let cell = r * 2.0 / LOUPE_CELLS as f32;
    // Arriba del puntero para que no lo tapen el dedo ni el lápiz; abajo si no entra
    let cx = x.clamp(r + 8.0, (w - r - 8.0).max(r + 8.0));
    let cy = if y - r * 2.0 - 30.0 > 0.0 { y - r - 28.0 } else { y + r + 34.0 };
    painter.fill_circle(cx, cy + 2.0, r + 6.0, Color::from_hex_alpha(0x000000, 0.18));
    painter.fill_circle(cx, cy, r + 3.0, t.pill_bg);
    let half = LOUPE_CELLS as f32 * 0.5;
    for (i, px) in pixels.iter().enumerate() {
        let col = (i as u32 % LOUPE_CELLS) as f32 + 0.5 - half;
        let row = (i as u32 / LOUPE_CELLS) as f32 + 0.5 - half;
        // Recorte circular: el aro de afuera tapa el escalonado
        if col.hypot(row) > half - 0.35 {
            continue;
        }
        let cell_rect = Rect {
            x: cx + (col - 0.5) * cell,
            y: cy + (row - 0.5) * cell,
            w: cell + 0.4,
            h: cell + 0.4,
        };
        painter.fill_rect(cell_rect, px.map_or(t.bg_canvas, Color::from_hex));
    }
    painter.stroke_circle(cx, cy, r - 1.0, Color::from_hex(hex), 9.0);
    painter.stroke_circle(cx, cy, r + 3.5, Color::from_hex(0xFFFFFF), 2.0);
    painter.stroke_circle(cx, cy, r - 5.5, Color::from_hex_alpha(0xFFFFFF, 0.8), 1.2);
    let mark = Rect { x: cx - cell * 0.5, y: cy - cell * 0.5, w: cell, h: cell };
    painter.stroke_rounded_rect(mark.inflate(1.4), 2.0, Color::from_hex(0x18181B), 1.4);
    painter.stroke_rounded_rect(mark, 1.0, Color::from_hex(0xFFFFFF), 1.4);
    let tag = Rect { x: cx - 38.0, y: cy + r - 14.0, w: 76.0, h: 24.0 };
    painter.fill_rounded_rect(tag, 12.0, t.pill_bg);
    painter.stroke_rounded_rect(tag, 12.0, t.border, 1.0);
    painter.draw_text(&format!("#{hex:06X}"), tag, 12.5, true, TextAlign::Center, t.text_primary);
}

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
    view: Rect,
) {
    if template == PageTemplate::Blank || src_w <= 0.0 || src_h <= 0.0 {
        return;
    }
    let sx = rect.w / src_w;
    let sy = rect.h / src_h;
    let line_col = paper_line_color(paper);
    let dot_col = paper_dot_color(paper);
    // Misma geometría que en el PDF exportado
    let g = template.geometry(src_w, src_h);
    let width = (sx.min(sy)).clamp(0.4, 1.0);
    let view = view.inflate(3.0);
    for ((x1, y1), (x2, y2)) in g.lines {
        let (x1, y1, x2, y2) = (rect.x + x1 * sx, rect.y + y1 * sy, rect.x + x2 * sx, rect.y + y2 * sy);
        // Todas van de izquierda a derecha o de arriba a abajo
        if view.intersects(&Rect { x: x1, y: y1, w: x2 - x1, h: y2 - y1 }) {
            painter.draw_line_round(x1, y1, x2, y2, width, line_col);
        }
    }
    let dot_r = (1.35 * sx.min(sy)).clamp(0.75, 2.5);
    for (x, y) in g.dots {
        let (x, y) = (rect.x + x * sx, rect.y + y * sy);
        if view.contains(x, y) {
            painter.fill_circle(x, y, dot_r, dot_col);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_ink_contrasts_with_paper() {
        assert_eq!(base_ink_for(true, PagePaper::Dark), INK_ON_LIGHT);
        assert_eq!(base_ink_for(false, PagePaper::Light), INK_ON_LIGHT);
        assert_eq!(base_ink_for(false, PagePaper::Dark), INK_ON_DARK);
    }

    #[test]
    fn touch_probes_go_from_near_to_far_within_margin() {
        let d: Vec<f32> = touch_probes(5.0, 5.0).map(|(x, y)| (x - 5.0).hypot(y - 5.0)).collect();
        assert!(d.windows(2).all(|w| w[1] >= w[0] - 1e-3));
        assert!(d.iter().all(|&v| v <= TOUCH_MARGIN + 1e-3));
    }

    #[test]
    fn dropping_a_page_lands_where_the_bar_shows() {
        // Hojas A B C D; el lugar cuenta los huecos antes de sacar la hoja
        let after = |from: u32, slot: u32| {
            let mut v = vec!['A', 'B', 'C', 'D'];
            let p = v.remove(from as usize);
            v.insert(drop_target(from, slot) as usize, p);
            v.into_iter().collect::<String>()
        };
        assert_eq!(after(0, 0), "ABCD");
        assert_eq!(after(0, 1), "ABCD");
        assert_eq!(after(0, 2), "BACD");
        assert_eq!(after(0, 4), "BCDA");
        assert_eq!(after(3, 0), "DABC");
        assert_eq!(after(2, 1), "ACBD");
    }
}
