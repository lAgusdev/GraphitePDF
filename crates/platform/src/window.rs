use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    sync::atomic::{AtomicIsize, Ordering},
};

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{
                DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
            },
            Gdi::{
                BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST,
                MONITORINFO, MonitorFromWindow, PAINTSTRUCT, ScreenToClient,
            },
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            DataExchange::COPYDATASTRUCT,
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            Controls::{MARGINS, WM_MOUSELEAVE},
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{
                GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
                TrackMouseEvent, VK_ADD, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
                VK_ESCAPE, VK_F2, VK_F3, VK_F5, VK_F11, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT,
                VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
                VK_SUBTRACT, VK_TAB, VK_UP,
            },
            Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP},
            WindowsAndMessaging::{
                CS_DBLCLKS, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
                DispatchMessageW, GWL_STYLE, GWLP_USERDATA, GetClientRect, GetMessageTime,
                GetMessageW, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, HTBOTTOM,
                HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP,
                HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL,
                IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IsZoomed, KillTimer, LoadCursorW, LoadIconW, MINMAXINFO, MSG,
                NCCALCSIZE_PARAMS, PostMessageW, PostQuitMessage, RegisterClassW, SIZE_MINIMIZED,
                SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
                SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
                SWP_NOZORDER, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPlacement,
                SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOWPLACEMENT,
                WM_APP, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COPYDATA, WM_DESTROY,
                WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_ENDSESSION, WM_ERASEBKGND,
                WM_GETMINMAXINFO, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL,
                WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT,
                WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERENTER, WM_POINTERLEAVE,
                WM_POINTERUP, WM_POINTERUPDATE,
                WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SIZE, WM_TIMER, WNDCLASSW, WS_CAPTION,
                WS_MAXIMIZE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
            },
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    d2d::{D2dRenderer, Painter, RenderOutcome, create_factory},
    gpu::GpuContext,
    pointer::{
        PointerEvent, PointerKind, PointerPhase, PointerResult, pointer_type_from_wparam,
        read_pointer_events, reset_device_cache,
    },
};
use windows::Win32::Graphics::Direct2D::ID2D1Factory1;
use windows::Win32::UI::WindowsAndMessaging::HICON;

/// Nombre de clase de la ventana principal (lo usa la instancia única para encontrarla).
pub(crate) const WINDOW_CLASS: PCWSTR = w!("GraphitePDFWindow");
/// Identificador de los mensajes `WM_COPYDATA` que envía una segunda instancia ("GPDF").
pub(crate) const COPYDATA_OPEN_PATHS: usize = 0x4750_4446;
/// Mensaje propio para despertar la UI desde hilos de fondo.
const WM_APP_WAKE: u32 = WM_APP + 1;

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

/// Ventana principal (dueña de los diálogos nativos para que sean modales).
pub(crate) fn main_hwnd() -> Option<HWND> {
    let raw = MAIN_HWND.load(Ordering::Acquire);
    (raw != 0).then_some(HWND(raw as *mut _))
}

/// Comandos de control de la ventana desde la barra de título personalizada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Close,
}

/// `true` si la ventana principal está maximizada.
pub fn window_is_maximized() -> bool {
    main_hwnd().is_some_and(|hwnd| unsafe { IsZoomed(hwnd).as_bool() })
}

/// Ancho lógico (DIPs) del monitor donde está la ventana principal (para adaptar la UI al tamaño de pantalla).
pub fn monitor_logical_width() -> f32 {
    let Some(hwnd) = main_hwnd() else { return 1280.0 };
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut mi).as_bool() {
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let scale = dpi / 96.0;
            let w = (mi.rcWork.right - mi.rcWork.left).max(640) as f32;
            return w / scale;
        }
    }
    1280.0
}

/// Ejecuta minimizar, maximizar/restaurar o cerrar sobre la ventana principal.
pub fn send_window_command(cmd: WindowCommand) {
    let Some(hwnd) = main_hwnd() else { return };
    unsafe {
        match cmd {
            WindowCommand::Minimize => {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            WindowCommand::ToggleMaximize => {
                let sw = if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
                let _ = ShowWindow(hwnd, sw);
            }
            WindowCommand::Close => {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Ajusta el borde DWM de Windows 11 al tema claro u oscuro de la app.
pub fn set_window_dark_mode(dark: bool) {
    let Some(hwnd) = main_hwnd() else { return };
    apply_dwm_dark_mode(hwnd, dark);
}

fn apply_dwm_dark_mode(hwnd: HWND, dark: bool) {
    let val: i32 = if dark { 1 } else { 0 };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &val as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

/// Despierta el hilo de UI desde cualquier hilo (p. ej. al terminar un guardado o una apertura en
/// segundo plano). La ventana llamará a [`WindowHandler::on_wake`].
pub fn wake_ui() {
    if let Some(hwnd) = main_hwnd() {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Plus,
    Minus,
    Zero,
    A,
    B,
    C,
    D,
    F,
    G,
    N,
    O,
    P,
    S,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Backspace,
    Delete,
    Enter,
    Escape,
    Space,
    Tab,
    F2,
    F3,
    F5,
    F11,
}

#[derive(Debug, Clone, Copy)]
pub enum MouseEvent {
    Move { x: f32, y: f32 },
    Down { x: f32, y: f32 },
    DoubleClick { x: f32, y: f32 },
    Up { x: f32, y: f32 },
    RightDown { x: f32, y: f32 },
    /// Rueda vertical: positivo = arriba (120 por "muesca"; los touchpads envían valores menores).
    /// `x`/`y` es la posición del cursor en DIPs (para anclar el zoom).
    Wheel { delta: i32, x: f32, y: f32, mods: Modifiers },
    /// Rueda horizontal / desplazamiento lateral del touchpad: positivo = derecha.
    HWheel { delta: i32, x: f32, y: f32, mods: Modifiers },
    /// El mouse perdió la captura (Alt+Tab, diálogo) en medio de un arrastre.
    Cancel,
}

/// Cursor que la app quiere mostrar sobre el área cliente.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorKind {
    #[default]
    Arrow,
    Hand,
    IBeam,
    Cross,
    Move,
    ResizeDiagonal,
    ResizeEW,
    ResizeNS,
}

/// Aspecto del rastro de tinta que Windows dibuja por adelantado mientras el lápiz se mueve
/// (tinta delegada). El radio, en DIPs, se interpola linealmente según la presión.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InkTrailStyle {
    /// Color `0xRRGGBB`.
    pub color: u32,
    pub alpha: f32,
    /// Radio con presión 0.
    pub radius_min: f32,
    /// Radio con presión 1.
    pub radius_max: f32,
}

impl InkTrailStyle {
    pub fn radius(&self, pressure: f32) -> f32 {
        let p = pressure.clamp(0.0, 1.0);
        (self.radius_min + (self.radius_max - self.radius_min) * p).max(0.5)
    }
}

/// Contrato que implementa la app/front para dibujar sin tocar Win32 ni `unsafe`.
pub trait WindowHandler {
    fn on_paint(&mut self, painter: &mut Painter);
    /// Devuelve `true` solo si cambió algo visual y hace falta repintar (0% CPU si devuelve `false`).
    fn on_mouse(&mut self, event: MouseEvent) -> bool;
    fn on_key(&mut self, _key: Key, _mods: Modifiers) -> bool {
        false
    }
    /// Carácter Unicode ya traducido por Windows (`WM_CHAR`: tildes, ñ, emojis, letras, dígitos).
    fn on_char(&mut self, _ch: char) -> bool {
        false
    }
    fn on_pointer(&mut self, _event: PointerEvent) -> PointerResult {
        PointerResult::Ignored
    }
    /// Si se está dibujando un trazo a mano alzada, cómo debe verse el rastro de baja latencia.
    /// `None` = no hay trazo (o no conviene adelantarlo, p. ej. resaltador translúcido).
    fn ink_trail_style(&self) -> Option<InkTrailStyle> {
        None
    }
    /// Llamado cada 80 ms solo mientras se dibuja un trazo (ej. mantener para enderezar).
    fn on_tick(&mut self) -> bool {
        false
    }
    /// Devuelve `true` mientras haya una animación UI activa; al terminar se apaga el timer (0% CPU).
    fn tick_animation(&mut self) -> bool {
        false
    }
    fn has_active_animation(&self) -> bool {
        false
    }
    /// Milisegundos hasta el próximo evento programado por la app (autoguardado diferido,
    /// parpadeo del cursor de texto, mensajes temporales). `None` = nada pendiente.
    fn next_timer_ms(&self) -> Option<u32> {
        None
    }
    /// Se dispara cuando vence el plazo pedido con [`WindowHandler::next_timer_ms`].
    fn on_timer(&mut self) -> bool {
        false
    }
    /// Un hilo de fondo llamó a [`wake_ui`] (guardado terminado, PDF abierto, etc.).
    fn on_wake(&mut self) -> bool {
        false
    }
    /// La ventana ganó o perdió el foco del teclado.
    fn on_focus_change(&mut self, _focused: bool) -> bool {
        false
    }
    /// La ventana se minimizó (`true`) o volvió a mostrarse (`false`).
    fn on_minimized(&mut self, _minimized: bool) {}
    /// Los dedos apoyados dejaron de valer (palma rechazada, gesto que se quedó Windows): hay que
    /// olvidarlos sin interpretarlos como un toque.
    fn on_touch_cancel(&mut self) -> bool {
        false
    }
    /// Archivos soltados sobre la ventana o enviados por una segunda instancia de la app.
    fn on_files_dropped(&mut self, _paths: Vec<PathBuf>) -> bool {
        false
    }
    /// Cursor deseado en la posición `(x, y)` (DIPs).
    fn cursor_at(&self, _x: f32, _y: f32) -> CursorKind {
        CursorKind::Arrow
    }
    /// Devuelve `true` cuando la app solicita pantalla completa sin bordes (Modo Presentación).
    fn wants_fullscreen(&self) -> bool {
        false
    }
    /// Llamado al intentar cerrar la ventana (`WM_CLOSE`). Devolver `false` cancela el cierre.
    fn on_close_request(&mut self) -> bool {
        true
    }
    /// Devuelve `true` cuando la app confirmó el cierre desde su modal propia.
    fn wants_close(&self) -> bool {
        false
    }
    /// Altura en DIPs de la barra de título personalizada (`0.0` en pantalla completa).
    fn title_bar_height(&self) -> f32 {
        0.0
    }
    /// Ancho en DIPs reservado a la derecha para los botones Minimizar/Maximizar/Cerrar.
    fn caption_buttons_width(&self) -> f32 {
        0.0
    }
    /// Tema inicial/actual para sincronizar el borde DWM de Windows 11.
    fn is_dark_theme(&self) -> bool {
        true
    }
}

const HOLD_TIMER_ID: usize = 1;
const ANIM_TIMER_ID: usize = 2;
const APP_TIMER_ID: usize = 3;
const REFINE_TIMER_ID: usize = 4;
const IDLE_TRIM_TIMER_ID: usize = 5;
const REFINE_DELAY_MS: u32 = 40;
/// Espera antes de volver a intentar crear la GPU si no se pudo recuperar.
const RECOVER_RETRY_MS: u32 = 1000;
const IDLE_TRIM_DELAY_MS: u32 = 3000;
const MIN_WINDOW_W: f32 = 480.0;
const MIN_WINDOW_H: f32 = 400.0;

fn current_modifiers() -> Modifiers {
    unsafe {
        Modifiers {
            ctrl: GetKeyState(VK_CONTROL.0 as i32) < 0,
            shift: GetKeyState(VK_SHIFT.0 as i32) < 0,
            alt: GetKeyState(VK_MENU.0 as i32) < 0,
        }
    }
}

/// Trabajo que llegó mientras la app estaba ocupada (p. ej. con un diálogo modal abierto):
/// se aplica al volver, en vez de reentrar al estado (lo que sería comportamiento indefinido).
#[derive(Default, Clone, Copy)]
struct Deferred {
    size: Option<(u32, u32)>,
    minimized: bool,
    dpi: Option<f32>,
    focus: Option<bool>,
    paint: bool,
    wake: bool,
    close: bool,
}

thread_local! {
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static DEFERRED: Cell<Deferred> = Cell::new(Deferred::default());
    static HIGH_SURROGATE: Cell<Option<u16>> = const { Cell::new(None) };
    /// Rechazo de palma: mientras el lápiz esté en rango (hover o apoyado), se ignoran toques.
    /// Vive fuera del estado para poder actualizarlo aunque la app esté ocupada (diálogo abierto).
    static PEN_IN_RANGE: Cell<bool> = const { Cell::new(false) };
    /// Archivos enviados por otra instancia mientras había un diálogo abierto.
    static DEFERRED_PATHS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

fn defer(f: impl FnOnce(&mut Deferred)) {
    DEFERRED.with(|d| {
        let mut v = d.get();
        f(&mut v);
        d.set(v);
    });
}

/// Estado interno asociado al HWND (los campos se liberan en orden de declaración: D2D antes que GPU).
struct WindowState {
    d2d: D2dRenderer,
    gpu: GpuContext,
    factory: ID2D1Factory1,
    icon: HICON,
    dpi: f32,
    width_px: u32,
    height_px: u32,
    /// Lápiz y dedos apoyados que la app está siguiendo (último evento de cada uno).
    contacts: Vec<PointerEvent>,
    /// Puntero táctil (`pointer_id`) que comenzó sobre la UI y se traduce directo a click/arrastre.
    touch_ui_pointer: Option<u32>,
    /// Rastro de tinta delegada en curso (puntero y estilo).
    ink_trail: Option<(u32, InkTrailStyle)>,
    /// Última generación de puntos agregada al rastro y aún no retirada.
    ink_trail_gen: Option<u32>,
    /// Botón del mouse que está dibujando/borrando en el lienzo (`false` = izquierdo, `true` = derecho/borrador).
    mouse_drawing_eraser: Option<bool>,
    mouse_captured: bool,
    tracking_mouse_leave: bool,
    last_mouse: (f32, f32),
    anim_timer_running: bool,
    app_timer_running: bool,
    refine_timer_running: bool,
    minimized: bool,
    is_fullscreen: bool,
    saved_style: isize,
    saved_placement: WINDOWPLACEMENT,
    handler: Box<dyn WindowHandler>,
}

impl WindowState {
    fn invalidate(hwnd: HWND) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    /// Sincronización común después de cualquier evento entregado a la app.
    fn after_event(&mut self, hwnd: HWND, changed: bool) {
        if self.handler.wants_close() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        self.sync_anim_timer(hwnd);
        self.sync_app_timer(hwnd);
        self.sync_fullscreen(hwnd);
        if changed {
            Self::invalidate(hwnd);
        }
    }

    fn sync_fullscreen(&mut self, hwnd: HWND) {
        let want = self.handler.wants_fullscreen();
        if want == self.is_fullscreen {
            return;
        }
        unsafe {
            if want {
                self.saved_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                self.saved_placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(hwnd, &mut self.saved_placement);
                let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                    let r = mi.rcMonitor;
                    let borderless = self.saved_style & !(WS_OVERLAPPEDWINDOW.0 as isize);
                    SetWindowLongPtrW(hwnd, GWL_STYLE, borderless);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOZORDER,
                    );
                    self.is_fullscreen = true;
                }
            } else {
                // Restaurar estilo y ubicación exacta (incluye el estado maximizado previo)
                SetWindowLongPtrW(hwnd, GWL_STYLE, self.saved_style);
                let _ = SetWindowPlacement(hwnd, &self.saved_placement);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOOWNERZORDER
                        | SWP_FRAMECHANGED
                        | SWP_NOZORDER
                        | SWP_NOACTIVATE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
                );
                self.is_fullscreen = false;
            }
        }
    }

    fn sync_anim_timer(&mut self, hwnd: HWND) {
        let want = !self.minimized && self.handler.has_active_animation();
        if want && !self.anim_timer_running {
            unsafe {
                let _ = SetTimer(Some(hwnd), ANIM_TIMER_ID, 16, None);
            }
            self.anim_timer_running = true;
        } else if !want && self.anim_timer_running {
            unsafe {
                let _ = KillTimer(Some(hwnd), ANIM_TIMER_ID);
            }
            self.anim_timer_running = false;
        }
    }

    fn sync_app_timer(&mut self, hwnd: HWND) {
        match self.handler.next_timer_ms() {
            Some(ms) => {
                unsafe {
                    let _ = SetTimer(Some(hwnd), APP_TIMER_ID, ms.max(10), None);
                }
                self.app_timer_running = true;
            }
            None if self.app_timer_running => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), APP_TIMER_ID);
                }
                self.app_timer_running = false;
            }
            None => {}
        }
    }

    fn resize(&mut self, width_px: u32, height_px: u32) {
        if width_px == 0 || height_px == 0 {
            return;
        }
        self.width_px = width_px;
        self.height_px = height_px;
        self.d2d.detach_target();
        if self.gpu.resize(width_px, height_px).is_ok() {
            let _ = self.d2d.attach_swap_chain(&self.gpu.swap_chain, self.dpi);
        }
    }

    fn set_dpi(&mut self, dpi: f32) {
        if (dpi - self.dpi).abs() < 0.01 {
            return;
        }
        self.dpi = dpi;
        reset_device_cache();
        self.d2d.clear_cache();
        self.d2d.detach_target();
        let _ = self.d2d.attach_swap_chain(&self.gpu.swap_chain, dpi);
        self.gpu.trim();
    }

    /// Recrea D3D11 + Direct2D tras perder el dispositivo (driver actualizado, GPU desconectada).
    /// Si todavía no se puede (driver a medio reiniciar), vuelve a intentarlo en un rato.
    fn recover_device(&mut self, hwnd: HWND) {
        if !self.try_recover_device(hwnd) {
            unsafe {
                let _ = SetTimer(Some(hwnd), REFINE_TIMER_ID, RECOVER_RETRY_MS, None);
            }
            self.refine_timer_running = true;
        }
    }

    fn try_recover_device(&mut self, hwnd: HWND) -> bool {
        // La ventana admite un solo árbol de composición: soltamos el anterior antes de crear otro
        self.gpu.release_composition();
        self.ink_trail = None;
        self.ink_trail_gen = None;
        let Ok(gpu) = GpuContext::new(hwnd, self.width_px, self.height_px) else {
            return false;
        };
        let Ok(d2d) = D2dRenderer::new(
            &self.factory,
            &gpu.dxgi_device,
            &gpu.swap_chain,
            self.dpi,
            self.icon,
            gpu.shared_memory_gpu,
        )
        else {
            return false;
        };
        // Primero D2D (depende del dispositivo viejo), después la GPU
        self.d2d = d2d;
        self.gpu = gpu;
        Self::invalidate(hwnd);
        true
    }

    fn paint(&mut self, hwnd: HWND) {
        if self.minimized {
            return;
        }
        let scale = self.dpi / 96.0;
        let logical_w = self.width_px as f32 / scale;
        let logical_h = self.height_px as f32 / scale;

        let handler = &mut self.handler;
        let dpi = self.dpi;
        // Todo lo agregado al rastro hasta acá queda incluido en este cuadro
        let drawn_gen = self.ink_trail_gen;
        let outcome = self.d2d.render(dpi, logical_w, logical_h, |painter| {
            handler.on_paint(painter);
        });
        let presented = self.gpu.present();
        if let Some(generation) = drawn_gen {
            // Sincronizado con el Present: el sistema deja de dibujar lo que la app ya pintó
            self.gpu.ink_trail_remove(generation);
            if self.ink_trail_gen == Some(generation) {
                self.ink_trail_gen = None;
            }
        }
        if outcome == RenderOutcome::DeviceLost || !presented {
            self.recover_device(hwnd);
            return;
        }
        if self.d2d.take_needs_trim() {
            self.d2d.clear_device_resources();
            self.gpu.trim();
        }
        // Quedaron páginas PDF por rasterizar en alta resolución: las refinamos en breve
        if self.d2d.take_pending() && !self.refine_timer_running {
            unsafe {
                let _ = SetTimer(Some(hwnd), REFINE_TIMER_ID, REFINE_DELAY_MS, None);
            }
            self.refine_timer_running = true;
        }
        // Temporizador de un solo disparo: 3 s sin interacción libera cachés fuera de pantalla y RAM de GPU
        unsafe {
            let _ = SetTimer(Some(hwnd), IDLE_TRIM_TIMER_ID, IDLE_TRIM_DELAY_MS, None);
        }
        self.sync_anim_timer(hwnd);
        self.sync_app_timer(hwnd);
    }

    fn on_minimize(&mut self, hwnd: HWND) {
        if self.minimized {
            return;
        }
        self.minimized = true;
        // Detenemos todos los temporizadores visuales mientras está minimizada (0% CPU)
        unsafe {
            let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
            let _ = KillTimer(Some(hwnd), ANIM_TIMER_ID);
            let _ = KillTimer(Some(hwnd), REFINE_TIMER_ID);
            let _ = KillTimer(Some(hwnd), IDLE_TRIM_TIMER_ID);
            let _ = KillTimer(Some(hwnd), APP_TIMER_ID);
        }
        self.anim_timer_running = false;
        self.app_timer_running = false;
        self.refine_timer_running = false;
        // Lo que esté por guardarse se guarda ya, y se sueltan los recursos que solo sirven a la vista
        self.handler.on_minimized(true);
        self.sync_app_timer(hwnd);

        // Liberamos cachés Direct2D, texto y el backbuffer del swap chain (1x1 ahorra 16–32 MB de VRAM/RAM)
        self.d2d.clear_cache();
        self.d2d.detach_target();
        let _ = self.gpu.resize(1, 1);
        crate::text::clear_caches();
        self.gpu.trim();

        // Modo eficiencia + recorte del working set de Windows (RAM mínima en segundo plano)
        crate::system::set_process_eco_qos(true);
        crate::system::trim_process_working_set();
    }

    fn on_restore_or_resize(&mut self, hwnd: HWND, width: u32, height: u32) {
        let was_minimized = self.minimized;
        if was_minimized {
            self.minimized = false;
            crate::system::set_process_eco_qos(false);
            self.handler.on_minimized(false);
        }
        self.resize(width, height);
        if was_minimized {
            self.sync_anim_timer(hwnd);
            self.sync_app_timer(hwnd);
        }
    }

    fn logical_from_lparam(&self, lparam: LPARAM) -> (f32, f32) {
        // En Win32 las coordenadas vienen empaquetadas como dos i16 con signo en lparam
        let raw_x = (lparam.0 & 0xFFFF) as i16 as f32;
        let raw_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        let scale = self.dpi / 96.0;
        (raw_x / scale, raw_y / scale)
    }

    fn mouse_pointer_event(&self, phase: PointerPhase, x: f32, y: f32, is_eraser: bool) -> PointerEvent {
        PointerEvent {
            pointer_id: 0,
            kind: PointerKind::Mouse,
            phase,
            x,
            y,
            pressure: 0.5,
            is_eraser,
            is_barrel: false,
            shift: current_modifiers().shift,
            time_ms: unsafe { GetMessageTime() } as u32,
        }
    }

    fn capture(&mut self, hwnd: HWND) {
        if !self.mouse_captured {
            unsafe {
                SetCapture(hwnd);
            }
            self.mouse_captured = true;
        }
    }

    fn release_capture(&mut self) {
        if self.mouse_captured {
            self.mouse_captured = false;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    fn handle_mouse(&mut self, hwnd: HWND, msg: u32, lparam: LPARAM) {
        let (x, y) = self.logical_from_lparam(lparam);
        self.last_mouse = (x, y);
        if msg == WM_MOUSEMOVE && !self.tracking_mouse_leave {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            if unsafe { TrackMouseEvent(&mut tme).is_ok() } {
                self.tracking_mouse_leave = true;
            }
        }

        // Doble clic: la interfaz decide si lo usa (p. ej. seleccionar una palabra);
        // si no, se trata como un clic normal (así también se puede dibujar o tocar botones)
        if msg == WM_LBUTTONDBLCLK {
            if self.handler.on_mouse(MouseEvent::DoubleClick { x, y }) {
                self.after_event(hwnd, true);
                return;
            }
            return self.handle_mouse(hwnd, WM_LBUTTONDOWN, lparam);
        }

        // Permitir dibujar/borrar también con mouse si no estamos sobre la UI
        match msg {
            WM_LBUTTONDOWN if self.mouse_drawing_eraser.is_none() => {
                let pe = self.mouse_pointer_event(PointerPhase::Down, x, y, false);
                if self.handler.on_pointer(pe) == PointerResult::Consumed {
                    self.mouse_drawing_eraser = Some(false);
                    self.capture(hwnd);
                    unsafe {
                        let _ = SetTimer(Some(hwnd), HOLD_TIMER_ID, 80, None);
                    }
                    self.after_event(hwnd, true);
                    return;
                }
            }
            WM_RBUTTONDOWN if self.mouse_drawing_eraser.is_none() => {
                let pe = self.mouse_pointer_event(PointerPhase::Down, x, y, true);
                if self.handler.on_pointer(pe) == PointerResult::Consumed {
                    self.mouse_drawing_eraser = Some(true);
                    self.capture(hwnd);
                    self.after_event(hwnd, true);
                    return;
                }
            }
            WM_MOUSEMOVE if self.mouse_drawing_eraser.is_some() => {
                let is_eraser = self.mouse_drawing_eraser == Some(true);
                let pe = self.mouse_pointer_event(PointerPhase::Move, x, y, is_eraser);
                if self.handler.on_pointer(pe) == PointerResult::Consumed {
                    Self::invalidate(hwnd);
                }
                return;
            }
            WM_LBUTTONUP if self.mouse_drawing_eraser == Some(false) => {
                self.finish_mouse_drawing(hwnd, x, y);
                return;
            }
            WM_RBUTTONUP if self.mouse_drawing_eraser == Some(true) => {
                self.finish_mouse_drawing(hwnd, x, y);
                return;
            }
            _ => {}
        }

        let event = match msg {
            WM_MOUSEMOVE => MouseEvent::Move { x, y },
            WM_LBUTTONDOWN => {
                self.capture(hwnd);
                MouseEvent::Down { x, y }
            }
            WM_LBUTTONUP => {
                self.release_capture();
                MouseEvent::Up { x, y }
            }
            WM_RBUTTONDOWN => MouseEvent::RightDown { x, y },
            _ => return,
        };

        let changed = self.handler.on_mouse(event);
        self.after_event(hwnd, changed);
    }

    fn finish_mouse_drawing(&mut self, hwnd: HWND, x: f32, y: f32) {
        let is_eraser = self.mouse_drawing_eraser.take() == Some(true);
        self.release_capture();
        let pe = self.mouse_pointer_event(PointerPhase::Up, x, y, is_eraser);
        let _ = self.handler.on_pointer(pe);
        unsafe {
            let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
        }
        self.after_event(hwnd, true);
    }

    fn handle_capture_lost(&mut self, hwnd: HWND) {
        if !self.mouse_captured {
            return;
        }
        self.mouse_captured = false;
        if let Some(is_eraser) = self.mouse_drawing_eraser.take() {
            // Cerramos el trazo en el último punto conocido para no dejarlo "colgado"
            let (lx, ly) = self.last_mouse;
            let pe = self.mouse_pointer_event(PointerPhase::Up, lx, ly, is_eraser);
            let _ = self.handler.on_pointer(pe);
            unsafe {
                let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
            }
            self.after_event(hwnd, true);
        } else {
            let changed = self.handler.on_mouse(MouseEvent::Cancel);
            self.after_event(hwnd, changed);
        }
    }

    /// Decide si el evento del lápiz alimenta el rastro de tinta delegada y acumula sus puntos.
    fn feed_ink_trail(&mut self, ev: &PointerEvent, px_scale: f32, out: &mut Vec<(f32, f32, f32)>) {
        match ev.phase {
            PointerPhase::Down => {
                self.ink_trail = None;
                if let Some(style) = self.handler.ink_trail_style()
                    && self.gpu.ink_trail_start(style.color, style.alpha)
                {
                    self.ink_trail = Some((ev.pointer_id, style));
                }
            }
            PointerPhase::Up => {
                if self.ink_trail.is_some_and(|(id, _)| id == ev.pointer_id) {
                    self.ink_trail = None;
                }
                return;
            }
            PointerPhase::Move => {
                // La app pudo cortar el trazo (borrado con garabato, cambio de herramienta...)
                if self.ink_trail.is_some() && self.handler.ink_trail_style().is_none() {
                    self.ink_trail = None;
                }
            }
        }
        if let Some((id, style)) = self.ink_trail
            && id == ev.pointer_id
        {
            out.push((ev.x * px_scale, ev.y * px_scale, style.radius(ev.pressure) * px_scale));
        }
    }

    fn handle_pointer(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM) -> PointerResult {
        let shift = current_modifiers().shift;
        let events = read_pointer_events(hwnd, msg, wparam, self.dpi, shift);
        let Some(first) = events.first().copied() else {
            return PointerResult::Ignored;
        };

        if first.kind == PointerKind::Touch {
            let known = self.contacts.iter().any(|c| c.pointer_id == first.pointer_id);
            // Rechazo de palma: si el lápiz está cerca o apoyado, descartamos contactos táctiles.
            // Los que ya estaban apoyados se cancelan: si solo se ignoraran, la app nunca se
            // enteraría de que se levantaron y el próximo dedo contaría como el segundo de un zoom
            if PEN_IN_RANGE.get() {
                if known {
                    self.cancel_touch(hwnd);
                }
                return PointerResult::Consumed;
            }
            // Resto de un contacto rechazado o cancelado
            if first.phase != PointerPhase::Down && !known {
                return PointerResult::Consumed;
            }
            self.track_contact(events.last().unwrap_or(&first));
        }
        if first.kind == PointerKind::Mouse {
            return PointerResult::Ignored;
        }

        // Contacto táctil que comenzó sobre la interfaz (botones, pestañas, Inicio, modales, barra lateral):
        // lo entregamos directamente como MouseEvent para respuesta instantánea sin retraso de gestos.
        if first.kind == PointerKind::Touch {
            if self.touch_ui_pointer == Some(first.pointer_id) {
                let changed = match first.phase {
                    PointerPhase::Move => self.handler.on_mouse(MouseEvent::Move { x: first.x, y: first.y }),
                    PointerPhase::Up => {
                        self.touch_ui_pointer = None;
                        let c1 = self.handler.on_mouse(MouseEvent::Up { x: first.x, y: first.y });
                        let c2 = self.handler.on_mouse(MouseEvent::Move { x: -1.0, y: -1.0 });
                        c1 || c2
                    }
                    PointerPhase::Down => false,
                };
                self.after_event(hwnd, changed);
                return PointerResult::Consumed;
            }
            if first.phase == PointerPhase::Down {
                self.touch_ui_pointer = None;
            }
        }

        let mut res = PointerResult::Ignored;
        let mut trail_points: Vec<(f32, f32, f32)> = Vec::new();
        let px_scale = self.dpi / 96.0;
        for ev in &events {
            if self.handler.on_pointer(*ev) == PointerResult::Consumed {
                res = PointerResult::Consumed;
            }
            if ev.kind == PointerKind::Pen && self.gpu.has_ink_trail() {
                self.feed_ink_trail(ev, px_scale, &mut trail_points);
            }
        }
        if let Some(generation) = self.gpu.ink_trail_add(&trail_points) {
            self.ink_trail_gen = Some(generation);
        }
        if res == PointerResult::Ignored
            && first.kind == PointerKind::Touch
            && first.phase == PointerPhase::Down
        {
            self.touch_ui_pointer = Some(first.pointer_id);
            let c1 = self.handler.on_mouse(MouseEvent::Move { x: first.x, y: first.y });
            let c2 = self.handler.on_mouse(MouseEvent::Down { x: first.x, y: first.y });
            self.after_event(hwnd, c1 || c2);
            return PointerResult::Consumed;
        }
        if first.kind == PointerKind::Pen
            && (res == PointerResult::Consumed || first.phase != PointerPhase::Down)
        {
            self.track_contact(events.last().unwrap_or(&first));
        }
        if res == PointerResult::Consumed {
            if first.kind == PointerKind::Pen {
                unsafe {
                    match first.phase {
                        PointerPhase::Down => {
                            let _ = SetTimer(Some(hwnd), HOLD_TIMER_ID, 80, None);
                        }
                        PointerPhase::Up => {
                            let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
                        }
                        PointerPhase::Move => {}
                    }
                }
            }
            if first.phase == PointerPhase::Move {
                Self::invalidate(hwnd);
            } else {
                self.after_event(hwnd, true);
            }
        }
        res
    }

    /// Anota el último evento de un contacto en curso (`Up` lo quita; un `Move` suelto no lo agrega).
    fn track_contact(&mut self, ev: &PointerEvent) {
        let slot = self.contacts.iter().position(|c| c.pointer_id == ev.pointer_id);
        match (ev.phase, slot) {
            (PointerPhase::Up, Some(i)) => {
                self.contacts.swap_remove(i);
            }
            (PointerPhase::Down | PointerPhase::Move, Some(i)) => self.contacts[i] = *ev,
            (PointerPhase::Down, None) => self.contacts.push(*ev),
            _ => {}
        }
    }

    /// Descarta los dedos apoyados sin que cuenten como toque.
    fn cancel_touch(&mut self, hwnd: HWND) {
        self.contacts.retain(|c| c.kind != PointerKind::Touch);
        let mut changed = self.handler.on_touch_cancel();
        if self.touch_ui_pointer.take().is_some() {
            changed |= self.handler.on_mouse(MouseEvent::Cancel);
            changed |= self.handler.on_mouse(MouseEvent::Move { x: -1.0, y: -1.0 });
        }
        self.after_event(hwnd, changed);
    }

    /// Windows se quedó con un contacto en curso (gesto del sistema, diálogo): no va a llegar su `Up`.
    fn handle_pointer_capture_lost(&mut self, hwnd: HWND, pointer_id: u32) {
        let Some(i) = self.contacts.iter().position(|c| c.pointer_id == pointer_id) else {
            return;
        };
        if self.contacts[i].kind == PointerKind::Touch {
            self.cancel_touch(hwnd);
            return;
        }
        // Cerramos el trazo en el último punto conocido para no dejarlo "colgado"
        let last = self.contacts.swap_remove(i);
        let _ = self.handler.on_pointer(PointerEvent { phase: PointerPhase::Up, ..last });
        if self.ink_trail.is_some_and(|(id, _)| id == pointer_id) {
            self.ink_trail = None;
        }
        unsafe {
            let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
        }
        self.after_event(hwnd, true);
    }

    fn handle_focus(&mut self, hwnd: HWND, focused: bool) {
        let changed = self.handler.on_focus_change(focused);
        self.after_event(hwnd, changed);
    }

    fn handle_timer(&mut self, hwnd: HWND, wparam: WPARAM) {
        match wparam.0 {
            HOLD_TIMER_ID => {
                if self.handler.on_tick() {
                    Self::invalidate(hwnd);
                }
            }
            ANIM_TIMER_ID => {
                if self.handler.tick_animation() {
                    Self::invalidate(hwnd);
                }
                self.sync_anim_timer(hwnd);
            }
            APP_TIMER_ID => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), APP_TIMER_ID);
                }
                self.app_timer_running = false;
                let changed = self.handler.on_timer();
                self.after_event(hwnd, changed);
            }
            REFINE_TIMER_ID => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), REFINE_TIMER_ID);
                }
                self.refine_timer_running = false;
                Self::invalidate(hwnd);
            }
            IDLE_TRIM_TIMER_ID => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), IDLE_TRIM_TIMER_ID);
                }
                self.d2d.trim_idle();
                self.gpu.trim();
            }
            _ => {}
        }
    }

    fn handle_wheel(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) {
        let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
        let mods = current_modifiers();
        // Las coordenadas de la rueda vienen en pantalla: pasamos a área cliente
        let mut pt = POINT {
            x: (lparam.0 & 0xFFFF) as i16 as i32,
            y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
        };
        unsafe {
            let _ = ScreenToClient(hwnd, &mut pt);
        }
        let scale = self.dpi / 96.0;
        let (x, y) = (pt.x as f32 / scale, pt.y as f32 / scale);
        let event = if msg == WM_MOUSEHWHEEL {
            MouseEvent::HWheel { delta, x, y, mods }
        } else {
            MouseEvent::Wheel { delta, x, y, mods }
        };
        let changed = self.handler.on_mouse(event);
        self.after_event(hwnd, changed);
    }

    fn handle_key(&mut self, hwnd: HWND, wparam: WPARAM) {
        let vk = wparam.0 as u16;
        let key = match vk {
            x if x == VK_LEFT.0 => Key::Left,
            x if x == VK_RIGHT.0 => Key::Right,
            x if x == VK_UP.0 => Key::Up,
            x if x == VK_DOWN.0 => Key::Down,
            x if x == VK_PRIOR.0 => Key::PageUp,
            x if x == VK_NEXT.0 => Key::PageDown,
            x if x == VK_HOME.0 => Key::Home,
            x if x == VK_END.0 => Key::End,
            x if x == VK_OEM_PLUS.0 || x == VK_ADD.0 => Key::Plus,
            x if x == VK_OEM_MINUS.0 || x == VK_SUBTRACT.0 => Key::Minus,
            0x30 | 0x60 => Key::Zero,
            0x41 => Key::A,
            0x42 => Key::B,
            0x43 => Key::C,
            0x44 => Key::D,
            0x46 => Key::F,
            0x47 => Key::G,
            0x4E => Key::N,
            0x4F => Key::O,
            0x50 => Key::P,
            0x53 => Key::S,
            0x55 => Key::U,
            0x56 => Key::V,
            0x57 => Key::W,
            0x58 => Key::X,
            0x59 => Key::Y,
            0x5A => Key::Z,
            x if x == VK_BACK.0 => Key::Backspace,
            x if x == VK_DELETE.0 => Key::Delete,
            x if x == VK_RETURN.0 => Key::Enter,
            x if x == VK_ESCAPE.0 => Key::Escape,
            x if x == VK_SPACE.0 => Key::Space,
            x if x == VK_TAB.0 => Key::Tab,
            x if x == VK_F2.0 => Key::F2,
            x if x == VK_F3.0 => Key::F3,
            x if x == VK_F5.0 => Key::F5,
            x if x == VK_F11.0 => Key::F11,
            _ => return,
        };
        let mut mods = current_modifiers();
        // AltGr llega como Ctrl+Alt: escribir `]` o `~` no es un atajo (Ctrl y + haría zoom)
        mods.ctrl &= !mods.alt;
        let changed = self.handler.on_key(key, mods);
        self.after_event(hwnd, changed);
    }

    fn handle_char(&mut self, hwnd: HWND, wparam: WPARAM) {
        let unit = wparam.0 as u32;
        // Pares sustitutos UTF-16: emojis y caracteres fuera del plano básico llegan en dos WM_CHAR
        let code = match unit {
            0xD800..=0xDBFF => {
                HIGH_SURROGATE.with(|h| h.set(Some(unit as u16)));
                return;
            }
            0xDC00..=0xDFFF => {
                let Some(high) = HIGH_SURROGATE.with(|h| h.take()) else {
                    return;
                };
                0x10000 + (((high as u32) - 0xD800) << 10) + (unit - 0xDC00)
            }
            _ => {
                HIGH_SURROGATE.with(|h| h.set(None));
                unit
            }
        };
        // Ignorar caracteres de control (Backspace/Enter/Esc/Tab se manejan en WM_KEYDOWN)
        if code < 0x20 || code == 0x7F {
            return;
        }
        // Ctrl+letra genera caracteres de control; Ctrl+Alt (AltGr) sí produce texto (ej. @ en teclado español)
        if let Some(ch) = char::from_u32(code) {
            let changed = self.handler.on_char(ch);
            self.after_event(hwnd, changed);
        }
    }

    fn handle_drop(&mut self, hwnd: HWND, wparam: WPARAM) {
        let hdrop = HDROP(wparam.0 as *mut _);
        let mut paths = Vec::new();
        unsafe {
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
                paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..got])));
            }
            DragFinish(hdrop);
        }
        if !paths.is_empty() {
            let changed = self.handler.on_files_dropped(paths);
            self.after_event(hwnd, changed);
        }
    }

    fn open_paths(&mut self, hwnd: HWND, paths: Vec<PathBuf>) {
        let _ = self.handler.on_files_dropped(paths);
        self.after_event(hwnd, true);
    }

    fn handle_nchittest(&self, hwnd: HWND, lparam: LPARAM) -> Option<LRESULT> {
        if self.is_fullscreen {
            return Some(LRESULT(HTCLIENT as isize));
        }
        let sx = (lparam.0 & 0xFFFF) as i16 as i32;
        let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
        let scale = self.dpi / 96.0;

        // En ventana restaurada, bordes de 6 DIPs para redimensionar en las 8 direcciones
        if !unsafe { IsZoomed(hwnd).as_bool() } {
            let mut wr = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut wr).is_ok() } {
                let border = (6.0 * scale).round() as i32;
                let left = sx < wr.left + border;
                let right = sx >= wr.right - border;
                let top = sy < wr.top + border;
                let bottom = sy >= wr.bottom - border;
                let hit = match (left, right, top, bottom) {
                    (true, _, true, _) => Some(HTTOPLEFT),
                    (_, true, true, _) => Some(HTTOPRIGHT),
                    (true, _, _, true) => Some(HTBOTTOMLEFT),
                    (_, true, _, true) => Some(HTBOTTOMRIGHT),
                    (true, _, _, _) => Some(HTLEFT),
                    (_, true, _, _) => Some(HTRIGHT),
                    (_, _, true, _) => Some(HTTOP),
                    (_, _, _, true) => Some(HTBOTTOM),
                    _ => None,
                };
                if let Some(h) = hit {
                    return Some(LRESULT(h as isize));
                }
            }
        }

        let title_h = self.handler.title_bar_height();
        if title_h > 0.0 {
            let mut pt = POINT { x: sx, y: sy };
            if unsafe { ScreenToClient(hwnd, &mut pt).as_bool() } {
                let lx = pt.x as f32 / scale;
                let ly = pt.y as f32 / scale;
                if ly >= 0.0 && ly < title_h {
                    let logical_w = self.width_px as f32 / scale;
                    let btns_w = self.handler.caption_buttons_width();
                    if lx >= logical_w - btns_w {
                        return Some(LRESULT(HTCLIENT as isize));
                    }
                    return Some(LRESULT(HTCAPTION as isize));
                }
            }
        }
        Some(LRESULT(HTCLIENT as isize))
    }

    fn handle_mouse_leave(&mut self, hwnd: HWND) {
        self.tracking_mouse_leave = false;
        let changed = self.handler.on_mouse(MouseEvent::Move { x: -1.0, y: -1.0 });
        self.after_event(hwnd, changed);
    }

    fn handle_setcursor(&self, hwnd: HWND) -> bool {
        let mut pt = POINT::default();
        unsafe {
            if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt).is_err() {
                return false;
            }
            let _ = ScreenToClient(hwnd, &mut pt);
        }
        let scale = self.dpi / 96.0;
        let kind = self.handler.cursor_at(pt.x as f32 / scale, pt.y as f32 / scale);
        let id = match kind {
            CursorKind::Arrow => IDC_ARROW,
            CursorKind::Hand => IDC_HAND,
            CursorKind::IBeam => IDC_IBEAM,
            CursorKind::Cross => IDC_CROSS,
            CursorKind::Move => IDC_SIZEALL,
            CursorKind::ResizeDiagonal => IDC_SIZENWSE,
            CursorKind::ResizeEW => IDC_SIZEWE,
            CursorKind::ResizeNS => IDC_SIZENS,
        };
        unsafe {
            if let Ok(c) = LoadCursorW(None, id) {
                SetCursor(Some(c));
                return true;
            }
        }
        false
    }

    /// Aplica lo que llegó mientras la app estaba ocupada.
    fn apply_deferred(&mut self, hwnd: HWND) {
        let d = DEFERRED.with(|d| d.replace(Deferred::default()));
        if let Some(dpi) = d.dpi {
            self.set_dpi(dpi);
        }
        if let Some(focused) = d.focus {
            self.handle_focus(hwnd, focused);
        }
        let paths = DEFERRED_PATHS.take();
        if !paths.is_empty() {
            self.open_paths(hwnd, paths);
        }
        if d.minimized {
            self.on_minimize(hwnd);
        }
        if let Some((w, h)) = d.size {
            self.on_restore_or_resize(hwnd, w, h);
        }
        if d.wake {
            let changed = self.handler.on_wake();
            self.after_event(hwnd, changed);
        }
        if d.close && self.handler.on_close_request() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        if d.paint || d.size.is_some() || d.dpi.is_some() || d.close {
            Self::invalidate(hwnd);
        }
    }
}

pub fn run_window(title: &str, handler: impl WindowHandler + 'static) -> Result<(), String> {
    unsafe {
        // Necesario para diálogos nativos de Windows (IFileOpenDialog) y WinRT (Windows.Data.Pdf)
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let hmodule = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
    let hinstance = HINSTANCE(hmodule.0);

    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| e.to_string())?;
    // Carga el ícono incrustado (ID 1 por winresource) para barra de título y barra de tareas
    let icon = unsafe { LoadIconW(Some(hinstance), PCWSTR(std::ptr::without_provenance(1))) }.unwrap_or_default();

    let wc = WNDCLASSW {
        style: CS_DBLCLKS,
        hCursor: cursor,
        hIcon: icon,
        hInstance: hinstance,
        lpszClassName: WINDOW_CLASS,
        lpfnWndProc: Some(wnd_proc),
        ..Default::default()
    };

    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err("No se pudo registrar la clase de ventana".to_string());
    }

    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WINDOW_CLASS,
            PCWSTR(title_wide.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_MAXIMIZE | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            800,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| e.to_string())?;

    // Marco DWM moderno sin barra de título nativa (mantiene sombra y esquinas redondeadas de Win11)
    let initial_dark = handler.is_dark_theme();
    unsafe {
        let margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 1,
            cyBottomHeight: 0,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        apply_dwm_dark_mode(hwnd, initial_dark);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    // Medimos el área cliente real y el DPI inicial de la ventana
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    let width_px = (rect.right - rect.left).max(1) as u32;
    let height_px = (rect.bottom - rect.top).max(1) as u32;
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;

    // Inicializamos GPU + Direct2D (pasando el ícono incrustado para dibujarlo en la UI)
    let factory = create_factory()?;
    let gpu = GpuContext::new(hwnd, width_px, height_px)?;
    let d2d = D2dRenderer::new(
        &factory,
        &gpu.dxgi_device,
        &gpu.swap_chain,
        dpi,
        icon,
        gpu.shared_memory_gpu,
    )?;

    // Guardamos un puntero al estado en GWLP_USERDATA (clásico patrón de Win32 en C)
    let mut state = Box::new(WindowState {
        d2d,
        gpu,
        factory,
        icon,
        dpi,
        width_px,
        height_px,
        contacts: Vec::new(),
        touch_ui_pointer: None,
        ink_trail: None,
        ink_trail_gen: None,
        mouse_drawing_eraser: None,
        mouse_captured: false,
        tracking_mouse_leave: false,
        last_mouse: (0.0, 0.0),
        anim_timer_running: false,
        app_timer_running: false,
        refine_timer_running: false,
        minimized: false,
        is_fullscreen: false,
        saved_style: 0,
        saved_placement: WINDOWPLACEMENT::default(),
        handler: Box::new(handler),
    });

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut WindowState) as isize);
        MAIN_HWND.store(hwnd.0 as isize, Ordering::Release);
        DragAcceptFiles(hwnd, true);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    state.sync_app_timer(hwnd);

    // Bucle de mensajes (0% CPU en reposo)
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Desconectamos el puntero antes de que `state` se libere automáticamente al salir
        MAIN_HWND.store(0, Ordering::Release);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    drop(state);
    unsafe {
        CoUninitialize();
    }

    Ok(())
}

/// Ejecuta `f` con el estado de la ventana, salvo que ya estemos dentro de la app (reentrada desde
/// un bucle modal, p. ej. un diálogo de archivo): en ese caso devuelve `None` sin tocar el estado.
fn with_state<R>(hwnd: HWND, f: impl FnOnce(&mut WindowState) -> R) -> Option<R> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
    if ptr.is_null() || BUSY.with(|b| b.get()) {
        return None;
    }
    BUSY.with(|b| b.set(true));
    // SAFETY: el puntero vive mientras dure el bucle de mensajes y la guardia BUSY impide
    // crear una segunda referencia mutable desde mensajes reentrantes.
    let result = f(unsafe { &mut *ptr });
    BUSY.with(|b| b.set(false));
    let has_deferred = || DEFERRED.with(|d| {
        let v = d.get();
        v.size.is_some() || v.dpi.is_some() || v.focus.is_some() || v.paint || v.wake || v.close || v.minimized
    }) || DEFERRED_PATHS.with_borrow(|p| !p.is_empty());
    // Aplicar lo pendiente puede dejar algo nuevo pendiente (un cambio de tamaño pide pintar)
    for _ in 0..4 {
        if !has_deferred() {
            break;
        }
        BUSY.with(|b| b.set(true));
        unsafe { &mut *ptr }.apply_deferred(hwnd);
        BUSY.with(|b| b.set(false));
    }
    Some(result)
}

/// Rutas que manda otra instancia de la app por `WM_COPYDATA`.
fn read_copydata_paths(lparam: LPARAM) -> Option<Vec<PathBuf>> {
    let cds = lparam.0 as *const COPYDATASTRUCT;
    if cds.is_null() {
        return None;
    }
    // SAFETY: Windows garantiza la estructura y su buffer mientras se procesa el mensaje.
    let cds = unsafe { &*cds };
    if cds.dwData != COPYDATA_OPEN_PATHS || cds.lpData.is_null() {
        return None;
    }
    let units = cds.cbData as usize / 2;
    let data = unsafe { std::slice::from_raw_parts(cds.lpData as *const u16, units) };
    Some(
        data.split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(|s| PathBuf::from(String::from_utf16_lossy(s)))
            .collect(),
    )
}

fn is_busy() -> bool {
    BUSY.with(|b| b.get())
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        // Evita que Windows pinte un flash blanco antes de Direct2D
        WM_ERASEBKGND => LRESULT(1),

        // Elimina la barra de título clásica de Win32 dejando solo nuestra barra moderna Direct2D
        WM_NCCALCSIZE if wparam.0 != 0 => {
            let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
            if !params.is_null() {
                let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
                let has_caption = (style & WS_CAPTION.0) != 0;
                if has_caption && unsafe { IsZoomed(hwnd).as_bool() } {
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                    let pad = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
                    let fx = unsafe { GetSystemMetricsForDpi(SM_CXFRAME, dpi) } + pad;
                    let fy = unsafe { GetSystemMetricsForDpi(SM_CYFRAME, dpi) } + pad;
                    unsafe {
                        let r = &mut (*params).rgrc[0];
                        r.left += fx;
                        r.right -= fx;
                        r.top += fy;
                        r.bottom -= fy;
                    }
                }
            }
            LRESULT(0)
        }

        WM_NCHITTEST => {
            if let Some(Some(hit)) = with_state(hwnd, |s| s.handle_nchittest(hwnd, lparam)) {
                return hit;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_MOUSELEAVE => {
            with_state(hwnd, |s| s.handle_mouse_leave(hwnd));
            LRESULT(0)
        }

        WM_GETMINMAXINFO => {
            let info = lparam.0 as *mut MINMAXINFO;
            if !info.is_null() {
                let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
                unsafe {
                    (*info).ptMinTrackSize.x = (MIN_WINDOW_W * scale) as i32;
                    (*info).ptMinTrackSize.y = (MIN_WINDOW_H * scale) as i32;
                }
            }
            LRESULT(0)
        }

        WM_SIZE => {
            let minimized = wparam.0 as u32 == SIZE_MINIMIZED;
            let width = (lparam.0 & 0xFFFF) as u32;
            let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if is_busy() {
                defer(|d| {
                    if minimized {
                        // Lo último que pasó es minimizarse: un tamaño anterior la daría por restaurada
                        d.minimized = true;
                        d.size = None;
                    } else {
                        d.size = Some((width, height));
                    }
                });
            } else {
                with_state(hwnd, |s| {
                    if minimized {
                        s.on_minimize(hwnd);
                    } else {
                        s.on_restore_or_resize(hwnd, width, height);
                        WindowState::invalidate(hwnd);
                    }
                });
            }
            LRESULT(0)
        }

        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96) as f32;
            // Windows sugiere el rectángulo correcto para el monitor nuevo
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                let r = unsafe { *suggested };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            if is_busy() {
                defer(|d| d.dpi = Some(new_dpi));
            } else {
                with_state(hwnd, |s| {
                    s.set_dpi(new_dpi);
                    WindowState::invalidate(hwnd);
                });
            }
            LRESULT(0)
        }

        WM_DISPLAYCHANGE => {
            reset_device_cache();
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            if is_busy() {
                defer(|d| d.paint = true);
            } else {
                with_state(hwnd, |s| s.paint(hwnd));
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }

        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
            if !is_busy() && with_state(hwnd, |s| s.handle_setcursor(hwnd)) == Some(true) {
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_POINTERENTER | WM_POINTERLEAVE => {
            if pointer_type_from_wparam(wparam) == Some(PointerKind::Pen) {
                PEN_IN_RANGE.set(msg == WM_POINTERENTER);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_POINTERCAPTURECHANGED => {
            with_state(hwnd, |s| s.handle_pointer_capture_lost(hwnd, (wparam.0 & 0xFFFF) as u32));
            LRESULT(0)
        }

        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
            if let Some(PointerResult::Consumed) = with_state(hwnd, |s| s.handle_pointer(hwnd, msg, wparam)) {
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => {
            with_state(hwnd, |s| s.handle_mouse(hwnd, msg, lparam));
            LRESULT(0)
        }

        WM_CAPTURECHANGED => {
            with_state(hwnd, |s| s.handle_capture_lost(hwnd));
            LRESULT(0)
        }

        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            with_state(hwnd, |s| s.handle_wheel(hwnd, msg, wparam, lparam));
            // WM_MOUSEHWHEEL debe devolver TRUE para que el driver siga enviando eventos
            LRESULT(if msg == WM_MOUSEHWHEEL { 1 } else { 0 })
        }

        WM_KEYDOWN => {
            with_state(hwnd, |s| s.handle_key(hwnd, wparam));
            LRESULT(0)
        }

        WM_CHAR => {
            with_state(hwnd, |s| s.handle_char(hwnd, wparam));
            LRESULT(0)
        }

        WM_TIMER => {
            with_state(hwnd, |s| s.handle_timer(hwnd, wparam));
            LRESULT(0)
        }

        WM_DROPFILES => {
            if with_state(hwnd, |s| s.handle_drop(hwnd, wparam)).is_none() {
                unsafe { DragFinish(HDROP(wparam.0 as *mut _)) };
            }
            LRESULT(0)
        }

        WM_COPYDATA => {
            let Some(paths) = read_copydata_paths(lparam) else { return LRESULT(0) };
            if is_busy() {
                // Hay un diálogo abierto: se abren al cerrarlo
                DEFERRED_PATHS.with_borrow_mut(|p| p.extend(paths));
            } else {
                with_state(hwnd, |s| s.open_paths(hwnd, paths));
            }
            LRESULT(1)
        }

        WM_SETFOCUS | WM_KILLFOCUS => {
            let focused = msg == WM_SETFOCUS;
            if is_busy() {
                defer(|d| d.focus = Some(focused));
            } else {
                with_state(hwnd, |s| s.handle_focus(hwnd, focused));
            }
            LRESULT(0)
        }

        // Windows se apaga o cierra la sesión: después de esto el proceso termina sin más aviso
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                with_state(hwnd, |s| s.handler.on_close_request());
            }
            LRESULT(0)
        }

        WM_APP_WAKE => {
            if is_busy() {
                defer(|d| d.wake = true);
            } else {
                with_state(hwnd, |s| {
                    let changed = s.handler.on_wake();
                    s.after_event(hwnd, changed);
                });
            }
            LRESULT(0)
        }

        WM_CLOSE => {
            if is_busy() {
                defer(|d| d.close = true);
                return LRESULT(0);
            }
            let allow_close = with_state(hwnd, |s| {
                let allow = s.handler.on_close_request();
                if !allow {
                    s.after_event(hwnd, true);
                }
                allow
            })
            .unwrap_or(true);
            if allow_close {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }

        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }

        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
