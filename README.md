# GraphitePDF

A lightweight, native **Windows 11** PDF reader and digital notebook written in **Rust** directly on top of native Windows APIs (**Win32, Direct3D 11, Direct2D, DirectWrite, WIC, `WM_POINTER`, and `Windows.Data.Pdf`**).

Built with a strict focus on **efficiency** (`0%` idle CPU, minimal RAM footprint), **low-latency Windows Ink pen input**, and a clean dark/light graphite interface.

---

## Key Features

- **Native GPU-Accelerated PDF Reader**
  - Direct GPU rendering via `Windows.Data.Pdf` with a bounded VRAM LRU page cache (`ID2D1Bitmap1`).
  - Continuous vertical scrolling, zoom up to 300%, automatic fit-to-width / fit-to-height, and **Presentation Mode (`F11`)** with pen, eraser, and `Ctrl+Z` / `Ctrl+Y`.
  - Original PDF files are never modified: annotations are linked by path and `blake3` hash.

- **Digital Notebook & Annotations**
  - Smooth quadratic Bézier ink rendering: **Pen**, **Brush**, and **Highlighter**, with **Windows Ink** pressure sensitivity and palm rejection.
  - Optional smart assists: **Hold-to-straighten** lines and **Scribble-to-erase**.
  - **Geometric shapes** (Line, Arrow, Rectangle, Circle) with `Shift` or hold-to-snap 1:1 / 45°.
  - **Editable keyboard text boxes** and a floating **HSV + `#RRGGBB` color picker** with customizable presets.
  - Customizable **page templates** (**Blank**, **Ruled**, **Grid**) with independent **Dark** or **Light** paper backgrounds (leaving PDFs untouched).

- **Library, Folders & `.zip` Backups**
  - Automatic background saving to compact `.notebook` files (SQLite with `postcard`-encoded strokes and revision-based undo/redo).
  - Expandable folder & subfolder tree with drag-and-drop organization and quick rename (`✎` / double-click / right-click).
  - **`.zip` export & import** preserving folder hierarchy.

---

## Workspace Architecture

Core design rule: `graphite_core` is 100% pure Rust with zero Windows dependencies, and all `unsafe` code is isolated inside `crates/platform`.

```
GraphitePDF/
├─ app/                  # GraphitePDF.exe executable (DPI manifest, icon, entry point)
└─ crates/
   ├─ platform/          # Win32, D3D11, Direct2D, DirectWrite, WM_POINTER, native dialogs
   ├─ graphite_core/     # Data model, SQLite (.notebook), library, blake3, zip archives
   ├─ pdf/               # PdfSource trait and Windows.Data.Pdf integration
   ├─ canvas/            # Continuous layout, ink, shapes, text boxes
   └─ interface/         # Tab bar, floating pill, contextual side docks, modals & Home
```

---

## Requirements & Building

- **OS:** Windows 11 (x64)
- **Toolchain:** [Rust](https://rustup.rs/) (MSVC) + Visual Studio Build Tools (Desktop development with C++)

```powershell
# Run optimized build
cargo run --release

# Build standalone executable (target\release\GraphitePDF.exe)
cargo build --release
```

### Set as Default PDF Viewer on Windows 11

1. Build with `cargo build --release`.
2. Right-click any `.pdf` file → **Open with** → **Choose another app** → **Choose an app on your PC**.
3. Select `target\release\GraphitePDF.exe` and click **Always**.

---

## License

Dual-licensed at your option under either:

- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))
