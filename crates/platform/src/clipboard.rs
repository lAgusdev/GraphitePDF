use windows::Win32::{
    Foundation::{HANDLE, HGLOBAL},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::CF_UNICODETEXT,
    },
};

use crate::window::main_hwnd;

/// Abre el portapapeles reintentando unos milisegundos (otra app puede tenerlo tomado).
fn open() -> bool {
    for _ in 0..8 {
        if unsafe { OpenClipboard(main_hwnd()) }.is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(6));
    }
    false
}

/// Lee texto Unicode del portapapeles de Windows.
pub fn clipboard_text() -> Option<String> {
    if !open() {
        return None;
    }
    let result = unsafe {
        (|| {
            let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let max_units = GlobalSize(hglobal) / 2;
            let slice = std::slice::from_raw_parts(ptr, max_units);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(max_units);
            let text = String::from_utf16_lossy(&slice[..len]);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })()
    };
    unsafe {
        let _ = CloseClipboard();
    }
    result
}

/// Copia texto Unicode al portapapeles de Windows (`\n` se convierte a `\r\n`).
pub fn set_clipboard_text(text: &str) -> bool {
    let normalized = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let utf16: Vec<u16> = normalized.encode_utf16().chain(std::iter::once(0)).collect();
    if !open() {
        return false;
    }
    let ok = unsafe {
        (|| {
            EmptyClipboard().ok()?;
            let hglobal = GlobalAlloc(GMEM_MOVEABLE, utf16.len() * 2).ok()?;
            let ptr = GlobalLock(hglobal) as *mut u16;
            if ptr.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
            let _ = GlobalUnlock(hglobal);
            // Tras SetClipboardData el sistema es dueño de la memoria
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hglobal.0))).ok()?;
            Some(())
        })()
        .is_some()
    };
    unsafe {
        let _ = CloseClipboard();
    }
    ok
}
