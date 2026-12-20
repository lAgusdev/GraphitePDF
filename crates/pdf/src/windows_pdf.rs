use std::path::{Path, PathBuf};

use platform::NativePdf;

use crate::source::PdfSource;

/// Documento PDF abierto en solo-lectura (el archivo original nunca se modifica).
pub struct Document {
    path: PathBuf,
    native: NativePdf,
}

impl Document {
    pub fn open(path: &Path) -> Result<Self, String> {
        let native = NativePdf::open(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            native,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Documento.pdf")
            .to_string()
    }

    pub fn native(&self) -> &NativePdf {
        &self.native
    }
}

impl PdfSource for Document {
    fn page_count(&self) -> u32 {
        self.native.page_count()
    }

    fn page_size(&self, index: u32) -> Option<(f32, f32)> {
        self.native.page_size(index)
    }
}
