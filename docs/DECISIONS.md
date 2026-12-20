# GraphitePDF — Decisiones de Arquitectura y Plan

## Objetivo
App de escritorio nativa para **Windows 11** en **Rust** que combina un lector de PDF liviano y un cuaderno con lápiz Windows Ink y cuadros de texto.

## Prioridades (en orden)
1. Batería y consumo mínimo en reposo (0% CPU con `GetMessageW`, redibujar solo cuando cambia algo).
2. Latencia del lápiz (medida con PresentMon).
3. Fluidez en documentos largos (500+ páginas, caché de tiles con tope fijo en GPU).
4. Aprovechar las APIs nativas de Windows 11 sin reinventar la rueda.

## Stack decidido
- **Crate `windows`:** Win32, Direct3D 11, Direct2D, DirectComposition, DirectWrite, WIC, `WM_POINTER`, DirectManipulation, Delegated Ink Trail, EcoQoS y Thread Pool de Windows.
- **PDF:** `Windows.Data.Pdf` (vía `IPdfRendererNative`) para renderizado directo en GPU; PDFium opcional bajo demanda solo para búsqueda/selección de texto.
- **Persistencia (próximas fases):** `rusqlite` (SQLite, una fila por trazo + BLOB con `postcard`), `rstar` (índice espacial), `blake3` (hash de PDF vinculado), `lopdf` (exportar).
- **Licencias:** solo licencias permisivas (MIT/Apache-2.0) pensando en posible publicación open-source.

## Descartado (no volver a proponer)
- `winit` (no expone presión ni inclinación del lápiz).
- `wgpu`, `egui`, `iced`, `Slint`, `Tauri` (más capas y mayor consumo).
- `lyon`, `tiny-skia`, `vello` (Direct2D ya lo resuelve).
- `MuPDF` (licencia AGPL).
- Formato binario propio (SQLite lo reemplaza).

## Reglas de diseño
- Todo el código `unsafe` vive encerrado en `crates/platform`.
- `crates/graphite_core` es Rust puro sin dependencias de Windows.
- Los PDFs originales nunca se modifican (vinculados por ruta y hash `blake3`).
- Fondo de páginas PDF siempre blanco (`#FFFFFF`) sin importar el tema oscuro/claro.

## Hoja de ruta (próximas fases)
- [x] **Fase 1:** Workspace de 6 crates, ventana Win32 `GetMessage`, DPI PerMonitorV2, D3D11 + Direct2D.
- [x] **Fase 2:** Front nativo en `crates/interface` con DirectWrite, pestañas + pantalla Inicio, isla flotante (*pill*) estilo Noteastic, paleta de colores con popover, tema claro/oscuro.
- [x] **Fase 3:** Lector de PDF nativo (`Windows.Data.Pdf` + `IFileOpenDialog`), zoom hasta 300%, pan vertical/horizontal, ajuste a Ancho/Alto y atajos de teclado.
- [x] **Fase 4:** Scroll continuo entre páginas + caché LRU en GPU (`crates/canvas`) + optimización de memoria (`IDXGIDevice3::Trim()` al minimizar).
- [x] **Fase 5:** Tinta real con `WM_POINTER` (presión de Windows Ink, rechazo de palma, borrador punto-a-segmento, Lápiz/Pincel/Resaltador con `PathGeometry`, Formas + `Shift` + hold-to-straighten). *(Pendiente pulido con Delegated Ink Trail + DirectComposition al probar en Surface.)*
- [x] **Fase 6:** Cuadros de texto con teclado (`WM_CHAR`) sobre hojas/PDFs + edición manual de códigos `#HEX`.
- [x] **Fase 7:** Persistencia `.cuaderno` en SQLite (`crates/graphite_core` con `rusqlite` + `postcard` + `blake3`), historial por revisiones (`created_rev` / `deleted_rev`), `Ctrl+Z` / `Ctrl+Y` y `Ctrl+S`.
- [ ] **Fase 8:** Pulido de interfaz: íconos SVG, paneles laterales (miniaturas, versiones, búsqueda con PDFium), **Modo Presentación** (pantalla completa limpia para exponer/dar clases con puntero/tinta rápida) y exportación PDF (`lopdf`).
