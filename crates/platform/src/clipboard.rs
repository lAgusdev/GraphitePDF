use windows::{
    Win32::{
        Foundation::{HANDLE, HGLOBAL},
        Graphics::Gdi::{BI_BITFIELDS, BI_RGB, BITMAPINFOHEADER},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_DIB, CF_DIBV5, CF_UNICODETEXT},
        },
    },
    core::w,
};

use crate::{
    image::{decode_png_bgra, encode_bgra_to_png, png_dimensions},
    window::main_hwnd,
};

/// Número de secuencia del portapapeles de Windows (cambia cada vez que cualquier app copia algo).
pub fn clipboard_seq() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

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

fn png_clipboard_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("PNG")) }
}

unsafe fn read_hglobal_bytes(handle: HANDLE) -> Option<Vec<u8>> {
    let hglobal = HGLOBAL(handle.0);
    let size = unsafe { GlobalSize(hglobal) };
    if size == 0 {
        return None;
    }
    let ptr = unsafe { GlobalLock(hglobal) } as *const u8;
    if ptr.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, size) }.to_vec();
    let _ = unsafe { GlobalUnlock(hglobal) };
    Some(bytes)
}

unsafe fn set_hglobal_bytes(format: u32, data: &[u8]) -> Option<()> {
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) }.ok()?;
    let ptr = unsafe { GlobalLock(hglobal) } as *mut u8;
    if ptr.is_null() {
        return None;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        let _ = GlobalUnlock(hglobal);
        // Tras SetClipboardData el sistema es dueño de la memoria
        SetClipboardData(format, Some(HANDLE(hglobal.0))).ok()?;
    }
    Some(())
}

/// Convierte un DIB de Windows (`CF_DIB` / `CF_DIBV5`, 24 o 32 bpp) a PNG.
fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let hdr_min = std::mem::size_of::<BITMAPINFOHEADER>();
    if dib.len() < hdr_min {
        return None;
    }
    let hdr = unsafe { std::ptr::read_unaligned(dib.as_ptr() as *const BITMAPINFOHEADER) };
    let header_size = hdr.biSize as usize;
    if header_size < hdr_min || header_size > dib.len() {
        return None;
    }
    let width = u32::try_from(hdr.biWidth).ok()?;
    let top_down = hdr.biHeight < 0;
    let height = hdr.biHeight.unsigned_abs();
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return None;
    }
    let bpp = hdr.biBitCount;
    if bpp != 24 && bpp != 32 {
        return None;
    }
    let comp = hdr.biCompression;
    let extra_masks = if comp == BI_BITFIELDS.0 && header_size == hdr_min { 12 } else { 0 };
    if comp != BI_RGB.0 && comp != BI_BITFIELDS.0 {
        return None;
    }
    let palette_bytes = (hdr.biClrUsed as usize).saturating_mul(4);
    let data_offset = header_size.saturating_add(extra_masks).saturating_add(palette_bytes);
    let src_stride = ((width as usize * bpp as usize).div_ceil(32)) * 4;
    let needed = data_offset.checked_add(src_stride.checked_mul(height as usize)?)?;
    if dib.len() < needed {
        return None;
    }

    let pixels = &dib[data_offset..];
    let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height as usize {
        let src_y = if top_down { y } else { (height as usize - 1) - y };
        let src_row = &pixels[src_y * src_stride..src_y * src_stride + src_stride];
        let dst_row = &mut bgra[y * width as usize * 4..(y + 1) * width as usize * 4];
        if bpp == 32 {
            for x in 0..width as usize {
                let s = x * 4;
                dst_row[s] = src_row[s];
                dst_row[s + 1] = src_row[s + 1];
                dst_row[s + 2] = src_row[s + 2];
                // En capturas GDI/DIB el canal alfa suele venir en 0: forzamos opaco si todos son 0
                dst_row[s + 3] = 255;
            }
        } else {
            for x in 0..width as usize {
                let s = x * 3;
                let d = x * 4;
                dst_row[d] = src_row[s];
                dst_row[d + 1] = src_row[s + 1];
                dst_row[d + 2] = src_row[s + 2];
                dst_row[d + 3] = 255;
            }
        }
    }
    encode_bgra_to_png(width, height, &bgra)
}

/// Lee una imagen del portapapeles de Windows (formato `PNG` o `CF_DIB` / `CF_DIBV5`) como PNG.
pub fn clipboard_image_png() -> Option<Vec<u8>> {
    let png_fmt = png_clipboard_format();
    if !open() {
        return None;
    }
    let result = unsafe {
        if png_fmt != 0
            && let Ok(handle) = GetClipboardData(png_fmt)
            && let Some(bytes) = read_hglobal_bytes(handle)
            && png_dimensions(&bytes).is_some()
        {
            Some(bytes)
        } else if let Ok(handle) = GetClipboardData(CF_DIBV5.0 as u32)
            && let Some(dib) = read_hglobal_bytes(handle)
            && let Some(png) = dib_to_png(&dib)
        {
            Some(png)
        } else if let Ok(handle) = GetClipboardData(CF_DIB.0 as u32)
            && let Some(dib) = read_hglobal_bytes(handle)
        {
            dib_to_png(&dib)
        } else {
            None
        }
    };
    unsafe {
        let _ = CloseClipboard();
    }
    result
}

/// Copia una imagen PNG al portapapeles de Windows (en formato `CF_DIB` y `PNG`).
pub fn set_clipboard_image_png(png: &[u8]) -> bool {
    let Some((w, h, bgra)) = decode_png_bgra(png) else {
        return false;
    };
    let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let row_bytes = (w as usize) * 4;
    let img_bytes = row_bytes * (h as usize);
    let hdr = BITMAPINFOHEADER {
        biSize: hdr_size as u32,
        biWidth: w as i32,
        biHeight: h as i32, // positivo = bottom-up (el más compatible en Windows)
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: img_bytes as u32,
        ..Default::default()
    };
    let mut dib = vec![0u8; hdr_size + img_bytes];
    unsafe {
        std::ptr::copy_nonoverlapping(
            &hdr as *const BITMAPINFOHEADER as *const u8,
            dib.as_mut_ptr(),
            hdr_size,
        );
    }
    for y in 0..h as usize {
        let src_y = (h as usize - 1) - y;
        let src = &bgra[src_y * row_bytes..(src_y + 1) * row_bytes];
        let dst = &mut dib[hdr_size + y * row_bytes..hdr_size + (y + 1) * row_bytes];
        dst.copy_from_slice(src);
    }

    let png_fmt = png_clipboard_format();
    if !open() {
        return false;
    }
    let ok = unsafe {
        (|| {
            EmptyClipboard().ok()?;
            set_hglobal_bytes(CF_DIB.0 as u32, &dib)?;
            if png_fmt != 0 {
                let _ = set_hglobal_bytes(png_fmt, png);
            }
            Some(())
        })()
        .is_some()
    };
    unsafe {
        let _ = CloseClipboard();
    }
    ok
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
