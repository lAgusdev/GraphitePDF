mod archive;
mod hash;
mod ink_geom;
mod library;
mod model;
mod paths;
mod saver;
mod storage;

pub use archive::{ArchiveReport, ExportItem, export_notebooks_to_zip, import_notebooks_from_paths};
pub use hash::hash_file_blake3;
pub use ink_geom::{
    is_uniform_width, pen_alpha, pen_pressure_factor, pen_width_multiplier, smooth_centerline,
    variable_width_outline,
};
pub use library::{
    DocViewState, FolderEntry, LibraryStore, RecentEntry, allocate_internal_notebook_path,
    allocate_unique_path, internal_notebooks_dir,
};
pub use model::{
    BLANK_PAGE_SIZE, ImageData, NotebookSnapshot, PageInfo, PagePaper, PageTemplate, PageVersion, PointData,
    ShapeData, StrokeData, TEXT_AUTO_MAX_WIDTH, TemplateGeometry, TEXT_MIN_WIDTH, TEXT_PAD, TextBoxData, pages_at,
    text_wrap_width,
};
pub use paths::{app_data_dir, internal_pdfs_dir, logs_dir, path_key, same_path, sanitize_file_name};
pub use saver::{SaveJob, SaveOutcome, SaveWorker};
pub use storage::{
    SCHEMA_VERSION, SavedState, load_notebook, load_notebook_with_state, read_notebook_pdf_link,
    relink_notebook_pdf, save_notebook, save_notebook_incremental,
};
