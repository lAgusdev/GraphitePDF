/// Contrato común para cualquier fuente de páginas (PDF nativo de Windows, plantillas, etc.).
pub trait PdfSource {
    fn page_count(&self) -> u32;
    /// Tamaño de la página en DIPs `(ancho, alto)`.
    fn page_size(&self, index: u32) -> Option<(f32, f32)>;
}
