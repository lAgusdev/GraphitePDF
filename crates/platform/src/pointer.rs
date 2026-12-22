use std::{cell::RefCell, collections::HashMap};

use windows::Win32::{
    Foundation::{HANDLE, HWND, POINT, RECT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    UI::{
        Input::Pointer::{
            GetPointerDeviceRects, GetPointerInfo, GetPointerPenInfo, GetPointerPenInfoHistory,
            GetPointerType, POINTER_INFO, POINTER_PEN_INFO,
        },
        WindowsAndMessaging::{
            POINTER_INPUT_TYPE, PT_MOUSE, PT_PEN, PT_TOUCH, WM_POINTERDOWN, WM_POINTERUP,
            WM_POINTERUPDATE,
        },
    },
};

/// Tipo de dispositivo físico detectado por Windows (`WM_POINTER`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerKind {
    Pen,
    Mouse,
    Touch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPhase {
    Down,
    Move,
    Up,
}

#[derive(Debug, Clone, Copy)]
pub struct PointerEvent {
    pub pointer_id: u32,
    pub kind: PointerKind,
    pub phase: PointerPhase,
    /// Coordenadas en píxeles lógicos (DIPs) relativas al área cliente de la ventana (con precisión subpíxel en lápiz).
    pub x: f32,
    pub y: f32,
    /// Presión normalizada en `0.0..=1.0` (Windows Ink entrega `0..=1024`).
    pub pressure: f32,
    /// `true` si el usuario está usando el botón borrador o la goma trasera del lápiz.
    pub is_eraser: bool,
    /// `true` si está presionado el botón lateral secundario (barrel) del lápiz (modo Selector/lazo).
    pub is_barrel: bool,
    /// `true` si `Shift` está presionado (para restringir líneas/formas a 45° / 1:1).
    pub shift: bool,
    /// Marca de tiempo del evento en milisegundos (reloj del sistema, para filtros de suavizado).
    pub time_ms: u32,
}

/// Indica si el lienzo consumió el evento (tinta) o si debe seguir hacia la UI/Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerResult {
    Ignored,
    Consumed,
}

/// Bits de `POINTER_PEN_INFO.penFlags`: botón lateral (barrel), goma trasera invertida y borrador.
const PEN_FLAG_BARREL: u32 = 0x0000_0001;
const PEN_FLAG_INVERTED: u32 = 0x0000_0002;
const PEN_FLAG_ERASER: u32 = 0x0000_0004;
/// Bit de `POINTER_INFO.pointerFlags` usado por algunos drivers de lápiz para el 2.º botón lateral.
const POINTER_FLAG_SECONDBUTTON: u32 = 0x0000_0020;
/// Tope de puntos históricos por mensaje (los digitalizadores de 240 Hz agrupan pocos por cuadro).
const MAX_HISTORY: u32 = 64;

thread_local! {
    /// Caché de `(rect_dispositivo_himetric, rect_pantalla_px)` por digitalizador.
    static DEVICE_RECTS: RefCell<HashMap<isize, Option<(RECT, RECT)>>> = RefCell::new(HashMap::new());
}

pub(crate) fn pointer_type_from_wparam(wparam: WPARAM) -> Option<PointerKind> {
    let pointer_id = (wparam.0 & 0xFFFF) as u32;
    let mut pt = POINTER_INPUT_TYPE::default();
    unsafe { GetPointerType(pointer_id, &mut pt).ok()? };
    match pt {
        x if x == PT_PEN => Some(PointerKind::Pen),
        x if x == PT_TOUCH => Some(PointerKind::Touch),
        x if x == PT_MOUSE => Some(PointerKind::Mouse),
        _ => None,
    }
}

fn device_rects(device: HANDLE) -> Option<(RECT, RECT)> {
    DEVICE_RECTS.with(|cache| {
        *cache.borrow_mut().entry(device.0 as isize).or_insert_with(|| {
            let mut dev = RECT::default();
            let mut disp = RECT::default();
            unsafe { GetPointerDeviceRects(device, &mut dev, &mut disp) }
                .ok()
                .filter(|_| dev.right > dev.left && dev.bottom > dev.top)
                .map(|_| (dev, disp))
        })
    })
}

/// Olvida la caché de digitalizadores (cambió la configuración de monitores o el DPI).
pub(crate) fn reset_device_cache() {
    DEVICE_RECTS.with(|c| c.borrow_mut().clear());
}

/// Posición en píxeles de pantalla con precisión subpíxel a partir de HIMETRIC (si el dispositivo lo permite).
fn precise_screen_point(info: &POINTER_INFO) -> (f32, f32) {
    if let Some((dev, disp)) = device_rects(info.sourceDevice) {
        let him = info.ptHimetricLocation;
        let sx = (disp.right - disp.left) as f32 / (dev.right - dev.left) as f32;
        let sy = (disp.bottom - disp.top) as f32 / (dev.bottom - dev.top) as f32;
        let x = disp.left as f32 + (him.x - dev.left) as f32 * sx;
        let y = disp.top as f32 + (him.y - dev.top) as f32 * sy;
        // Si el mapeo se aleja del punto en píxeles, confiamos en los píxeles (pantallas rotadas, etc.)
        let px = info.ptPixelLocation;
        if (x - px.x as f32).abs() <= 2.0 && (y - px.y as f32).abs() <= 2.0 {
            return (x, y);
        }
    }
    (info.ptPixelLocation.x as f32, info.ptPixelLocation.y as f32)
}

fn pen_event(
    pen: &POINTER_PEN_INFO,
    pointer_id: u32,
    phase: PointerPhase,
    origin: (f32, f32),
    scale: f32,
    shift: bool,
) -> PointerEvent {
    let pressure = if pen.pressure > 0 {
        (pen.pressure as f32 / 1024.0).clamp(0.05, 1.0)
    } else {
        0.5
    };
    let is_eraser = (pen.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED)) != 0;
    let is_barrel = !is_eraser
        && ((pen.penFlags & PEN_FLAG_BARREL) != 0
            || (pen.pointerInfo.pointerFlags.0 & POINTER_FLAG_SECONDBUTTON) != 0);
    let (sx, sy) = precise_screen_point(&pen.pointerInfo);
    PointerEvent {
        pointer_id,
        kind: PointerKind::Pen,
        phase,
        x: (sx - origin.0) / scale,
        y: (sy - origin.1) / scale,
        pressure,
        is_eraser,
        is_barrel,
        shift,
        time_ms: pen.pointerInfo.dwTime,
    }
}

/// Lee el evento de puntero y, para el lápiz en movimiento, también los puntos intermedios agrupados
/// por Windows (`GetPointerPenInfoHistory`), del más viejo al más nuevo: trazos más fieles a alta velocidad.
pub(crate) fn read_pointer_events(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    dpi: f32,
    shift: bool,
) -> Vec<PointerEvent> {
    let phase = match msg {
        WM_POINTERDOWN => PointerPhase::Down,
        WM_POINTERUPDATE => PointerPhase::Move,
        WM_POINTERUP => PointerPhase::Up,
        _ => return Vec::new(),
    };

    let pointer_id = (wparam.0 & 0xFFFF) as u32;
    let Some(kind) = pointer_type_from_wparam(wparam) else {
        return Vec::new();
    };
    let scale = dpi / 96.0;
    let mut origin_pt = POINT { x: 0, y: 0 };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut origin_pt);
    }
    let origin = (origin_pt.x as f32, origin_pt.y as f32);

    if kind == PointerKind::Pen {
        let mut pen_info = POINTER_PEN_INFO::default();
        if unsafe { GetPointerPenInfo(pointer_id, &mut pen_info) }.is_err() {
            return Vec::new();
        }
        let history = pen_info.pointerInfo.historyCount.min(MAX_HISTORY);
        if phase == PointerPhase::Move && history > 1 {
            let mut count = history;
            let mut buf = vec![POINTER_PEN_INFO::default(); history as usize];
            if unsafe { GetPointerPenInfoHistory(pointer_id, &mut count, Some(buf.as_mut_ptr())) }.is_ok() {
                let n = (count.min(history)) as usize;
                // El índice 0 es el más reciente: los entregamos en orden cronológico
                return buf[..n]
                    .iter()
                    .rev()
                    .map(|p| pen_event(p, pointer_id, phase, origin, scale, shift))
                    .collect();
            }
        }
        return vec![pen_event(&pen_info, pointer_id, phase, origin, scale, shift)];
    }

    let mut info = POINTER_INFO::default();
    if unsafe { GetPointerInfo(pointer_id, &mut info) }.is_err() {
        return Vec::new();
    }
    vec![PointerEvent {
        pointer_id,
        kind,
        phase,
        x: (info.ptPixelLocation.x as f32 - origin.0) / scale,
        y: (info.ptPixelLocation.y as f32 - origin.1) / scale,
        pressure: 0.5,
        is_eraser: false,
        is_barrel: false,
        shift,
        time_ms: info.dwTime,
    }]
}
