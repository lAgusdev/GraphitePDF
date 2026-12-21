#![allow(clippy::too_many_arguments)]

mod clipboard;
mod d2d;
mod dialogs;
mod gpu;
mod ink_ocr;
mod instance;
mod pdf_native;
mod pointer;
mod spell;
mod system;
mod text;
mod window;

pub use clipboard::{clipboard_text, set_clipboard_text};
pub use d2d::{Color, Geometry, Painter, Rect, Transform2D};
pub use dialogs::{
    pick_document_files, pick_import_notebooks, pick_notebook_file, pick_pdf_file,
    save_notebook_file, save_pdf_file, save_zip_file, set_dialog_language_spanish,
};
pub use ink_ocr::recognize_handwriting;
pub use instance::forward_to_running_instance;
pub use pdf_native::NativePdf;
pub use pointer::{PointerEvent, PointerKind, PointerPhase, PointerResult};
pub use spell::{SpellError, check_spelling};
pub use system::{system_prefers_dark_theme, system_prefers_spanish};
pub use text::{
    TextAlign, TextLine, TextMetrics, TextRangeRect, measure_text, text_lines, text_caret_position, text_hit_test,
    text_range_rects,
};
pub use window::{
    CursorKind, InkTrailStyle, Key, Modifiers, MouseEvent, WindowHandler, run_window, wake_ui,
};
