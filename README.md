# GraphitePDF

Lector de PDF y cuaderno nativo para **Windows 11**, escrito en **Rust** directamente sobre las APIs nativas de Windows (**Win32, Direct3D 11, Direct2D, DirectWrite, WIC, `WM_POINTER` y `Windows.Data.Pdf`**).

Diseñado con foco en **eficiencia extrema** (~0% CPU en reposo, consumo mínimo de RAM), **baja latencia con lápiz Windows Ink** y una interfaz limpia en modo oscuro y claro.

---

## Características principales

- **Lector de PDF nativo y fluido**
  - Renderizado acelerado por GPU con `Windows.Data.Pdf` + caché LRU acotada en VRAM (`ID2D1Bitmap1`).
  - Scroll continuo, zoom hasta 300%, ajuste automático al ancho/alto y **Modo Presentación (`F11`)** con lápiz, borrador y `Ctrl+Z` / `Ctrl+Y`.
  - El archivo PDF original nunca se modifica: las anotaciones se vinculan por ruta y hash `blake3`.

- **Cuaderno de notas y anotaciones**
  - Tinta suave con curvas Bézier cuadráticas: **Lápiz**, **Pincel** y **Resaltador**, con soporte para presión de **Windows Ink** y rechazo de palma.
  - Asistencia inteligente opcional: **Auto-recta** al sostener quieto y **Tachar para borrar** (*scribble-to-erase*).
  - **Formas geométricas** (Línea, Flecha, Cuadrado, Círculo) con `Shift` o auto-ajuste 1:1 / 45°.
  - **Cuadros de texto** editables con teclado y **Selector de color HSV + `#RRGGBB`** con paleta personalizable.
  - **Plantillas de hoja** personalizables (**Lisa**, **Rayada**, **Cuadriculada**) con fondo **Oscuro** o **Blanco** independiente del tema de la app.

- **Biblioteca, carpetas y respaldos `.zip`**
  - Auto-guardado automático en archivos `.notebook` (SQLite con trazos comprimidos en `postcard` e historial por revisiones).
  - Árbol expandible de carpetas y subcarpetas con arrastrar y soltar, renombrado rápido (`✎` / doble clic / clic derecho).
  - **Exportación e importación en `.zip`** conservando la estructura de carpetas.

---

## Arquitectura del workspace

La regla principal del proyecto: `graphite_core` es Rust puro sin dependencias de Windows, y todo el código `unsafe` queda aislado en `crates/platform`.

```
GraphitePDF/
├─ app/                  # Ejecutable GraphitePDF.exe (manifiesto DPI, ícono, entrada)
└─ crates/
   ├─ platform/          # Frontera Win32, D3D11, Direct2D, DirectWrite, WM_POINTER, diálogos
   ├─ graphite_core/     # Modelo de datos, SQLite (.notebook), biblioteca, blake3, zip
   ├─ pdf/               # Trait PdfSource e integración con Windows.Data.Pdf
   ├─ canvas/            # Scroll continuo, tinta, formas, cuadros de texto
   └─ interface/         # Barra de pestañas, isla flotante, paneles laterales, modales e Inicio
```

---

## Requisitos y compilación

- **Sistema operativo:** Windows 11 (x64)
- **Toolchain:** [Rust](https://rustup.rs/) (MSVC) + Visual Studio Build Tools (C++ Desktop)

```powershell
# Ejecutar en modo optimizado
cargo run --release

# Compilar el ejecutable final (target\release\GraphitePDF.exe)
cargo build --release
```

### Establecer como lector de PDF predeterminado en Windows 11

1. Compilá con `cargo build --release`.
2. Hacé clic derecho en cualquier `.pdf` → **Abrir con** → **Elegir otra aplicación** → **Elegir una aplicación en el equipo**.
3. Seleccioná `target\release\GraphitePDF.exe` y tocá **Siempre**.

---

## Licencia

Este proyecto tiene licencia dual, a tu elección:

- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))
