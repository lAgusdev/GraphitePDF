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

        Ok(Self {
            id: NEXT_PDF_ID.fetch_add(1, Ordering::Relaxed),
            doc,
        })
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub fn page_count(&self) -> u32 {
        self.doc.PageCount().unwrap_or(0)
    }

    /// Devuelve `(ancho, alto)` de la página en DIPs.
    pub fn page_size(&self, index: u32) -> Option<(f32, f32)> {
        let page = self.doc.GetPage(index).ok()?;
        let size = page.Size().ok()?;
        Some((size.Width, size.Height))
    }

    pub(crate) fn raw_page(&self, index: u32) -> Option<PdfPage> {
        self.doc.GetPage(index).ok()
    }
}
