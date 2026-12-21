mod d2d;
mod dialogs;
mod gpu;
mod ink_ocr;
mod pdf_native;
mod pointer;
mod spell;
mod system;
mod text;
mod window;

pub use d2d::{Color, Painter, Rect};
pub use dialogs::{
    SavePromptChoice, confirm_unsaved_changes, pick_import_notebooks, pick_notebook_file,
    pick_pdf_file, save_notebook_file, save_pdf_file, save_zip_file,
};
pub use ink_ocr::recognize_handwriting;
pub use pdf_native::NativePdf;
pub use pointer::{PointerEvent, PointerKind, PointerPhase, PointerResult};
pub use spell::{SpellError, check_spelling};
pub use system::{system_prefers_dark_theme, system_prefers_spanish};
pub use text::TextAlign;
pub use window::{Key, Modifiers, MouseEvent, WindowHandler, run_window};
