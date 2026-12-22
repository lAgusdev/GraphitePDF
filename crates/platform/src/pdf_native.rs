use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use windows::{
    Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions},
    Foundation::Rect as WinRect,
    Storage::{
        StorageFile,
        Streams::{DataReader, InMemoryRandomAccessStream},
    },
    core::{GUID, HSTRING},
};

use crate::d2d::Rect;

/// `Windows.Graphics.Imaging.BitmapEncoder.PngEncoderId` (distinto de `GUID_ContainerFormatPng` de WIC).
const WINRT_PNG_ENCODER_ID: GUID = GUID::from_u128(0x2794_9969_876a_41d7_9447_568f_6a35_a4dc);

static NEXT_PDF_ID: AtomicU64 = AtomicU64::new(1);

/// Documento PDF abierto mediante la API nativa `Windows.Data.Pdf` de Windows 11.
pub struct NativePdf {
    id: u64,
    doc: PdfDocument,
    /// Tamaño de cada página en DIPs, leído una sola vez al abrir (evita llamadas WinRT por cuadro).
    sizes: Vec<(f32, f32)>,
}

impl NativePdf {
    pub fn open(path: &Path) -> Result<Self, String> {
        // StorageFile exige una ruta absoluta estándar de Windows (sin prefijo \\?\)
        let abs_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let path_str = abs_path
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string();

        let hpath = HSTRING::from(path_str);
        let file = StorageFile::GetFileFromPathAsync(&hpath)
            .map_err(|e| format!("No se pudo acceder al archivo: {e}"))?
            .join()
            .map_err(|e| format!("Error abriendo StorageFile: {e}"))?;

        let doc = PdfDocument::LoadFromFileAsync(&file)
            .map_err(|e| format!("No se pudo cargar el PDF: {e}"))?
            .join()
            .map_err(|e| format!("PDF inválido o protegido con contraseña: {e}"))?;

        let count = doc.PageCount().unwrap_or(0);
        let mut sizes = Vec::with_capacity(count as usize);
        for i in 0..count {
            let size = doc
                .GetPage(i)
                .ok()
                .map(|p| {
                    let s = p
                        .Size()
                        .ok()
                        .map(|s| (s.Width, s.Height))
                        .unwrap_or((816.0, 1056.0));
                    let _ = p.Close();
                    s
                })
                .unwrap_or((816.0, 1056.0));
            sizes.push(size);
        }

        Ok(Self {
            id: NEXT_PDF_ID.fetch_add(1, Ordering::Relaxed),
            doc,
            sizes,
        })
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub fn page_count(&self) -> u32 {
        self.sizes.len() as u32
    }

    /// Devuelve `(ancho, alto)` de la página en DIPs (1 DIP = 1/96 de pulgada; ya considera CropBox y rotación).
    pub fn page_size(&self, index: u32) -> Option<(f32, f32)> {
        self.sizes.get(index as usize).copied()
    }

    pub(crate) fn raw_page(&self, index: u32) -> Option<PdfPage> {
        self.doc.GetPage(index).ok()
    }

    /// Renderiza un recorte rectangular `crop` (en DIPs de la página) directamente a PNG nítido.
    pub fn render_crop_png(&self, index: u32, crop: Rect, scale: f32) -> Result<Vec<u8>, String> {
        let (pw, ph) = self
            .page_size(index)
            .ok_or_else(|| "Página PDF fuera de rango".to_string())?;
        let x0 = crop.x.clamp(0.0, pw).floor();
        let y0 = crop.y.clamp(0.0, ph).floor();
        let x1 = (crop.x + crop.w).clamp(0.0, pw).ceil().min(pw);
        let y1 = (crop.y + crop.h).clamp(0.0, ph).ceil().min(ph);
        let w = (x1 - x0).min(pw - x0);
        let h = (y1 - y0).min(ph - y0);
        if w < 4.0 || h < 4.0 {
            return Err("El área seleccionada es demasiado chica".to_string());
        }

        const MAX_CROP_PX: f32 = 1800.0;
        let raw_w = (w * scale).max(1.0);
        let raw_h = (h * scale).max(1.0);
        let cap = (MAX_CROP_PX / raw_w.max(raw_h)).min(1.0);
        let dst_w = (raw_w * cap).round().max(1.0) as u32;
        let dst_h = (raw_h * cap).round().max(1.0) as u32;

        let page = self
            .raw_page(index)
            .ok_or_else(|| "No se pudo acceder a la página del PDF".to_string())?;
        let options = PdfPageRenderOptions::new().map_err(|e| e.to_string())?;
        options
            .SetSourceRect(WinRect {
                X: x0,
                Y: y0,
                Width: w,
                Height: h,
            })
            .map_err(|e| e.to_string())?;
        options.SetDestinationWidth(dst_w).map_err(|e| e.to_string())?;
        options.SetDestinationHeight(dst_h).map_err(|e| e.to_string())?;
        options
            .SetBitmapEncoderId(WINRT_PNG_ENCODER_ID)
            .map_err(|e| e.to_string())?;

        let stream = InMemoryRandomAccessStream::new().map_err(|e| e.to_string())?;
        let render_res = page
            .RenderWithOptionsToStreamAsync(&stream, &options)
            .map_err(|e| format!("Error iniciando captura PDF: {e}"))
            .and_then(|op| {
                op.join()
                    .map_err(|e| format!("Error capturando recorte PDF: {e}"))
            });
        let _ = page.Close();
        render_res?;

        let size = stream.Size().map_err(|e| e.to_string())?;
        let len = u32::try_from(size).map_err(|_| "Captura demasiado grande".to_string())?;
        if len == 0 {
            return Err("La captura quedó vacía".to_string());
        }
        let input = stream.GetInputStreamAt(0).map_err(|e| e.to_string())?;
        let reader = DataReader::CreateDataReader(&input).map_err(|e| e.to_string())?;
        reader
            .LoadAsync(len)
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|e| e.to_string())?;
        let mut bytes = vec![0u8; len as usize];
        reader.ReadBytes(&mut bytes).map_err(|e| e.to_string())?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_pdf_crop_to_valid_png() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
        }
        // PDF mínimo válido de 1 página (200×200 pt)
        let pdf_bytes = b"%PDF-1.4\n\
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R>>endobj\n\
4 0 obj<</Length 24>>stream\n\
0 0 1 rg 20 20 160 160 re f\n\
endstream\nendobj\n\
xref\n0 5\n\
0000000000 65535 f \n\
0000000009 00000 n \n\
0000000052 00000 n \n\
0000000101 00000 n \n\
0000000174 00000 n \n\
trailer<</Size 5/Root 1 0 R>>\nstartxref\n247\n%%EOF\n";

        let tmp = std::env::temp_dir().join("graphite_test_pdf_crop.pdf");
        std::fs::write(&tmp, pdf_bytes).unwrap();
        let doc = NativePdf::open(&tmp).expect("NativePdf::open");
        let png = doc
            .render_crop_png(0, Rect { x: 10.0, y: 10.0, w: 80.0, h: 60.0 }, 2.0)
            .expect("render_crop_png");
        let _ = std::fs::remove_file(&tmp);

        let (w, h, rgb) = crate::image::decode_png_rgb(&png).expect("decode_png_rgb");
        assert!(w >= 80 && h >= 60, "unexpected size {w}x{h}");
        assert_eq!(w * 3, h * 4, "aspect ratio mismatch {w}x{h}");
        // El rectángulo azul (20..180 pt = ~26.7..240 DIPs) cae en la esquina inferior derecha del recorte
        let br = ((h as usize - 2) * w as usize + (w as usize - 2)) * 3;
        assert!(rgb[br + 2] > 200 && rgb[br] < 50, "expected blue pixel at bottom-right, got {:?}", &rgb[br..br + 3]);
    }
}
