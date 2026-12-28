#![allow(clippy::too_many_arguments)]

mod clipboard;
mod d2d;
mod dialogs;
mod gpu;
mod image;
mod instance;
mod pdf_native;
mod pointer;
mod spell;
mod system;
mod text;
mod window;

pub use clipboard::{
    clipboard_image_png, clipboard_seq, clipboard_text, set_clipboard_image_png, set_clipboard_text,
};
pub use d2d::{Color, Geometry, Painter, Rect, Transform2D};
pub use dialogs::{
    pick_document_files, pick_import_notebooks, pick_notebook_file, pick_pdf_file,
    save_notebook_file, save_pdf_file, save_zip_file, set_dialog_language_spanish,
};
pub use image::{decode_png_rgb, encode_bgra_to_png, png_dimensions};
pub use instance::forward_to_running_instance;
pub use pdf_native::NativePdf;
pub use pointer::{PointerEvent, PointerKind, PointerPhase, PointerResult};
pub use spell::{SpellError, check_spelling};
pub use system::{set_current_thread_background, system_prefers_dark_theme, system_prefers_spanish};
pub use text::{
    TextAlign, TextLine, TextMetrics, TextRangeRect, measure_text, text_lines, text_caret_position, text_hit_test,
    text_range_rects,
};
pub use window::{
    CursorKind, InkTrailStyle, Key, Modifiers, MouseEvent, WindowCommand, WindowHandler,
    monitor_logical_width, run_window, send_window_command, set_window_dark_mode, wake_ui,
    window_is_maximized,
};
