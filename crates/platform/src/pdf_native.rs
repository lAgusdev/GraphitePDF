use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use windows::{
    Data::Pdf::{PdfDocument, PdfPage},
    Storage::StorageFile,
    core::HSTRING,
};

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
                .and_then(|p| p.Size().ok())
                .map(|s| (s.Width, s.Height))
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
}
