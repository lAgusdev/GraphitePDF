use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MonitorFromWindow, PAINTSTRUCT,
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetProcessDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{
                GetKeyState, VK_ADD, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F11, VK_LEFT,
                VK_MENU, VK_NEXT, VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT,
                VK_SHIFT, VK_SPACE, VK_SUBTRACT, VK_UP,
            },
            WindowsAndMessaging::{
                CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GWL_STYLE, GWLP_USERDATA, GetClientRect, GetMessageW, GetWindowLongPtrW,
                GetWindowRect, IDC_ARROW, KillTimer, LoadCursorW, LoadIconW, MSG, PostQuitMessage,
                RegisterClassW, SIZE_MINIMIZED, SWP_FRAMECHANGED, SWP_NOOWNERZORDER, SWP_NOZORDER,
                SetTimer, SetWindowLongPtrW, SetWindowPos, TranslateMessage, WINDOW_EX_STYLE,
                WM_CHAR, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_POINTERDOWN,
                WM_POINTERENTER, WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE, WM_RBUTTONDOWN,
                WM_SIZE, WM_TIMER, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
            },
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    d2d::{D2dRenderer, Painter},
    gpu::GpuContext,
    pointer::{
        PointerEvent, PointerKind, PointerPhase, PointerResult, pointer_type_from_wparam,
        read_pointer_event,
    },
};

#[derive(Debug, Clone, Copy, Default)]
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
    Plus,
    Minus,
    Zero,
    O,
    S,
    Z,
    Y,
    Backspace,
    Enter,
    Escape,
    Space,
    F11,
}

#[derive(Debug, Clone, Copy)]
pub enum MouseEvent {
    Move { x: f32, y: f32 },
    Down { x: f32, y: f32 },
    Up { x: f32, y: f32 },
    RightDown { x: f32, y: f32 },
    /// Rueda del mouse: positivo = arriba, negativo = abajo (múltiplos de 120 en Win32).
    Wheel { delta: i32, mods: Modifiers },
}

/// Contrato que implementa la app/front para dibujar sin tocar Win32 ni `unsafe`.
pub trait WindowHandler {
    fn on_paint(&mut self, painter: &mut Painter);
    /// Devuelve `true` solo si cambió algo visual y hace falta repintar (0% CPU si devuelve `false`).
    fn on_mouse(&mut self, event: MouseEvent) -> bool;
    fn on_key(&mut self, _key: Key, _mods: Modifiers) -> bool {
        false
    }
    /// Carácter Unicode ya traducido por Windows (`WM_CHAR`: tildes, ñ, letras, dígitos).
    fn on_char(&mut self, _ch: char) -> bool {
        false
    }
    fn on_pointer(&mut self, _event: PointerEvent) -> PointerResult {
        PointerResult::Ignored
    }
    /// Llamado brevemente solo mientras se dibuja un trazo (ej. hold-to-straighten).
    fn on_tick(&mut self) -> bool {
        false
    }
    /// Devuelve `true` mientras haya una animación UI activa (~180ms); al terminar se apaga el timer (0% CPU).
    fn tick_animation(&mut self) -> bool {
        false
    }
    fn has_active_animation(&self) -> bool {
        false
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
}

const HOLD_TIMER_ID: usize = 1;
const ANIM_TIMER_ID: usize = 2;

fn current_modifiers() -> Modifiers {
    unsafe {
        Modifiers {
            ctrl: GetKeyState(VK_CONTROL.0 as i32) < 0,
            shift: GetKeyState(VK_SHIFT.0 as i32) < 0,
            alt: GetKeyState(VK_MENU.0 as i32) < 0,
        }
    }
}

/// Estado interno asociado al HWND (los campos se liberan en orden de declaración: D2D antes que GPU).
struct WindowState {
    d2d: D2dRenderer,
    gpu: GpuContext,
    dpi: f32,
    width_px: u32,
    height_px: u32,
    /// Rechazo de palma: mientras el lápiz esté en rango (hover o apoyado), se ignoran toques.
    pen_in_range: bool,
    mouse_drawing: bool,
    anim_timer_running: bool,
    is_fullscreen: bool,
    saved_style: isize,
    saved_rect: RECT,
    handler: Box<dyn WindowHandler>,
}

impl WindowState {
    fn sync_fullscreen(&mut self, hwnd: HWND) {
        let want = self.handler.wants_fullscreen();
        if want == self.is_fullscreen {
            return;
        }
        unsafe {
            if want {
                self.saved_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                let _ = GetWindowRect(hwnd, &mut self.saved_rect);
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
                SetWindowLongPtrW(hwnd, GWL_STYLE, self.saved_style);
                let r = self.saved_rect;
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOOWNERZORDER | SWP_FRAMECHANGED | SWP_NOZORDER,
                );
                self.is_fullscreen = false;
            }
        }
    }
    fn sync_anim_timer(&mut self, hwnd: HWND) {
        let want = self.handler.has_active_animation();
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

    fn paint(&mut self) {
        let scale = self.dpi / 96.0;
        let logical_w = self.width_px as f32 / scale;
        let logical_h = self.height_px as f32 / scale;

        let handler = &mut self.handler;
        let dpi = self.dpi;
        self.d2d.render(dpi, logical_w, logical_h, |painter| {
            handler.on_paint(painter);
        });
        self.gpu.present();
    }

    fn on_minimize(&mut self) {
        self.d2d.clear_cache();
        self.gpu.trim();
    }

        fn handle_mouse(&mut self, hwnd: HWND, msg: u32, lparam: LPARAM) {
        // En Win32 las coordenadas vienen empaquetadas como dos i16 con signo en lparam
        let raw_x = (lparam.0 & 0xFFFF) as i16 as f32;
        let raw_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        let scale = self.dpi / 96.0;
        let x = raw_x / scale;
        let y = raw_y / scale;

        // Permitir dibujar también con mouse si no estamos sobre la UI
        let shift = current_modifiers().shift;
        match msg {
            WM_LBUTTONDOWN => {
                let pe = PointerEvent {
                    pointer_id: 0,
                    kind: PointerKind::Mouse,
                    phase: PointerPhase::Down,
                    x,
                    y,
                    pressure: 0.5,
                    is_eraser: false,
                    shift,
                };
                if self.handler.on_pointer(pe) == PointerResult::Consumed {
                    self.mouse_drawing = true;
                    unsafe {
                        let _ = SetTimer(Some(hwnd), HOLD_TIMER_ID, 80, None);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return;
                }
            }
            WM_MOUSEMOVE if self.mouse_drawing => {
                let pe = PointerEvent {
                    pointer_id: 0,
                    kind: PointerKind::Mouse,
                    phase: PointerPhase::Move,
                    x,
                    y,
                    pressure: 0.5,
                    is_eraser: false,
                    shift,
                };
                if self.handler.on_pointer(pe) == PointerResult::Consumed {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return;
                }
            }
            WM_LBUTTONUP if self.mouse_drawing => {
                self.mouse_drawing = false;
                let pe = PointerEvent {
                    pointer_id: 0,
                    kind: PointerKind::Mouse,
                    phase: PointerPhase::Up,
                    x,
                    y,
                    pressure: 0.5,
                    is_eraser: false,
                    shift,
                };
                let _ = self.handler.on_pointer(pe);
                unsafe {
                    let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return;
            }
            _ => {}
        }

        let event = match msg {
            WM_MOUSEMOVE => MouseEvent::Move { x, y },
            WM_LBUTTONDOWN => MouseEvent::Down { x, y },
            WM_LBUTTONUP => MouseEvent::Up { x, y },
            WM_RBUTTONDOWN => MouseEvent::RightDown { x, y },
            _ => return,
        };

        if self.handler.on_mouse(event) {
            if self.handler.wants_close() {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return;
            }
            self.sync_anim_timer(hwnd);
            self.sync_fullscreen(hwnd);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    fn handle_pointer(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM) -> PointerResult {
        let shift = current_modifiers().shift;
        let Some(event) = read_pointer_event(hwnd, msg, wparam, self.dpi, shift) else {
            return PointerResult::Ignored;
        };

        // Rechazo de palma: si el lápiz está cerca o apoyado, descartamos contactos táctiles
        if event.kind == PointerKind::Touch && self.pen_in_range {
            return PointerResult::Consumed;
        }

        if event.kind == PointerKind::Pen || event.kind == PointerKind::Touch {
            let res = self.handler.on_pointer(event);
            if res == PointerResult::Consumed {
                unsafe {
                    if event.kind == PointerKind::Pen {
                        match event.phase {
                            PointerPhase::Down => {
                                let _ = SetTimer(Some(hwnd), HOLD_TIMER_ID, 80, None);
                            }
                            PointerPhase::Up => {
                                let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
                            }
                            PointerPhase::Move => {}
                        }
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            return res;
        }

        PointerResult::Ignored
    }

    fn handle_timer(&mut self, hwnd: HWND, wparam: WPARAM) {
        if wparam.0 == HOLD_TIMER_ID && self.handler.on_tick() {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        } else if wparam.0 == ANIM_TIMER_ID {
            if self.handler.tick_animation() {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            self.sync_anim_timer(hwnd);
        }
    }

    fn handle_wheel(&mut self, hwnd: HWND, wparam: WPARAM) {
        let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
        let mods = current_modifiers();
        if self.handler.on_mouse(MouseEvent::Wheel { delta, mods }) {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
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
            x if x == VK_OEM_PLUS.0 || x == VK_ADD.0 => Key::Plus,
            x if x == VK_OEM_MINUS.0 || x == VK_SUBTRACT.0 => Key::Minus,
            0x30 | 0x60 => Key::Zero,
            0x4F => Key::O,
            0x53 => Key::S,
            0x5A => Key::Z,
            0x59 => Key::Y,
            x if x == VK_BACK.0 => Key::Backspace,
            x if x == VK_RETURN.0 => Key::Enter,
            x if x == VK_ESCAPE.0 => Key::Escape,
            x if x == VK_SPACE.0 => Key::Space,
            x if x == VK_F11.0 => Key::F11,
            _ => return,
        };
        let mods = current_modifiers();
        if self.handler.on_key(key, mods) {
            if self.handler.wants_close() {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return;
            }
            self.sync_anim_timer(hwnd);
            self.sync_fullscreen(hwnd);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    fn handle_char(&mut self, hwnd: HWND, wparam: WPARAM) {
        let code = wparam.0 as u32;
        // Ignorar caracteres de control (Backspace/Enter/Esc se manejan en WM_KEYDOWN)
        if code < 0x20 || code == 0x7F {
            return;
        }
        if let Some(ch) = char::from_u32(code)
            && self.handler.on_char(ch)
        {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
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

    let class_name = w!("GraphitePDFWindow");
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| e.to_string())?;
    // Carga el ícono incrustado (ID 1 por winresource) para barra de título y barra de tareas
    let icon = unsafe { LoadIconW(Some(hinstance), PCWSTR(1 as *const u16)) }.unwrap_or_default();

    let wc = WNDCLASSW {
        hCursor: cursor,
        hIcon: icon,
        hInstance: hinstance,
        lpszClassName: class_name,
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
            class_name,
            PCWSTR(title_wide.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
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

    // Medimos el área cliente real y el DPI inicial de la ventana
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    let width_px = (rect.right - rect.left).max(1) as u32;
    let height_px = (rect.bottom - rect.top).max(1) as u32;
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;

    // Inicializamos GPU + Direct2D (pasando el ícono incrustado para dibujarlo en la UI)
    let gpu = GpuContext::new(hwnd, width_px, height_px)?;
    let d2d = D2dRenderer::new(&gpu.dxgi_device, &gpu.swap_chain, dpi, icon)?;

    // Guardamos un puntero al estado en GWLP_USERDATA (clásico patrón de Win32 en C)
    let mut state = Box::new(WindowState {
        d2d,
        gpu,
        dpi,
        width_px,
        height_px,
        pen_in_range: false,
        mouse_drawing: false,
        anim_timer_running: false,
        is_fullscreen: false,
        saved_style: 0,
        saved_rect: RECT::default(),
        handler: Box::new(handler),
    });

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut WindowState) as isize);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }

    // Bucle de mensajes (0% CPU en reposo)
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Desconectamos el puntero antes de que `state` se libere automáticamente al salir
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        CoUninitialize();
    }

    Ok(())
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;

    match msg {
        // Evita que Windows pinte un flash blanco antes de Direct2D
        WM_ERASEBKGND => LRESULT(1),

        WM_SIZE => {
            if !state_ptr.is_null() {
                if wparam.0 as u32 == SIZE_MINIMIZED {
                    unsafe {
                        (*state_ptr).on_minimize();
                    }
                } else {
                    let width = (lparam.0 & 0xFFFF) as u32;
                    let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
                    unsafe {
                        (*state_ptr).resize(width, height);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
                if !state_ptr.is_null() {
                    (*state_ptr).paint();
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }

        WM_POINTERENTER => {
            if !state_ptr.is_null() && pointer_type_from_wparam(wparam) == Some(PointerKind::Pen) {
                unsafe {
                    (*state_ptr).pen_in_range = true;
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_POINTERLEAVE => {
            if !state_ptr.is_null() && pointer_type_from_wparam(wparam) == Some(PointerKind::Pen) {
                unsafe {
                    (*state_ptr).pen_in_range = false;
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
            if !state_ptr.is_null() {
                let res = unsafe { (*state_ptr).handle_pointer(hwnd, msg, wparam) };
                if res == PointerResult::Consumed {
                    return LRESULT(0);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).handle_mouse(hwnd, msg, lparam);
                }
            }
            LRESULT(0)
        }

        WM_MOUSEWHEEL => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).handle_wheel(hwnd, wparam);
                }
            }
            LRESULT(0)
        }

        WM_KEYDOWN => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).handle_key(hwnd, wparam);
                }
            }
            LRESULT(0)
        }

        WM_CHAR => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).handle_char(hwnd, wparam);
                }
            }
            LRESULT(0)
        }

        WM_TIMER => {
            if !state_ptr.is_null() {
                unsafe {
                    (*state_ptr).handle_timer(hwnd, wparam);
                }
            }
            LRESULT(0)
        }

        WM_CLOSE => {
            if !state_ptr.is_null() {
                let allow_close = unsafe { (*state_ptr).handler.on_close_request() };
                if !allow_close {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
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
