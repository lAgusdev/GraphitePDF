use windows::Win32::{
    Foundation::{HWND, POINT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::{
        Input::Pointer::{GetPointerInfo, GetPointerPenInfo, GetPointerType, POINTER_INFO, POINTER_PEN_INFO},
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
    /// Coordenadas en píxeles lógicos (DIPs) relativas al área cliente de la ventana.
    pub x: f32,
    pub y: f32,
    /// Presión normalizada en `0.0..=1.0` (Windows Ink entrega `0..=1024`).
    pub pressure: f32,
    /// `true` si el usuario está usando el botón borrador o la goma trasera del lápiz.
    pub is_eraser: bool,
    /// `true` si `Shift` está presionado (para restringir líneas/formas a 45° / 1:1).
    pub shift: bool,
}

/// Indica si el lienzo consumió el evento (tinta) o si debe seguir hacia la UI/Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerResult {
    Ignored,
    Consumed,
}

/// Bit `PEN_FLAG_ERASER` definido por Win32 para `POINTER_PEN_INFO.penFlags`.
const PEN_FLAG_ERASER_MASK: u32 = 0x0000_0004;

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

pub(crate) fn read_pointer_event(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    dpi: f32,
    shift: bool,
) -> Option<PointerEvent> {
    let phase = match msg {
        WM_POINTERDOWN => PointerPhase::Down,
        WM_POINTERUPDATE => PointerPhase::Move,
        WM_POINTERUP => PointerPhase::Up,
        _ => return None,
    };

    let pointer_id = (wparam.0 & 0xFFFF) as u32;
    let kind = pointer_type_from_wparam(wparam)?;
    let scale = dpi / 96.0;

    let (screen_pt, pressure, is_eraser) = if kind == PointerKind::Pen {
        let mut pen_info = POINTER_PEN_INFO::default();
        unsafe { GetPointerPenInfo(pointer_id, &mut pen_info).ok()? };
        let pressure = if pen_info.pressure > 0 {
            (pen_info.pressure as f32 / 1024.0).clamp(0.05, 1.0)
        } else {
            0.5
        };
        let is_eraser = (pen_info.penFlags & PEN_FLAG_ERASER_MASK) != 0;
        (pen_info.pointerInfo.ptPixelLocation, pressure, is_eraser)
    } else {
        let mut info = POINTER_INFO::default();
        unsafe { GetPointerInfo(pointer_id, &mut info).ok()? };
        (info.ptPixelLocation, 0.5, false)
    };

    let mut client_pt = POINT {
        x: screen_pt.x,
        y: screen_pt.y,
    };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut client_pt);
    }

    Some(PointerEvent {
        pointer_id,
        kind,
        phase,
        x: client_pt.x as f32 / scale,
        y: client_pt.y as f32 / scale,
        pressure,
        is_eraser,
        shift,
    })
}
