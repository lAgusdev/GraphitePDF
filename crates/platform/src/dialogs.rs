use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use windows::{
    Win32::{
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FileOpenDialog, FileSaveDialog,
            IFileOpenDialog, IFileSaveDialog, IShellItem, SIGDN_FILESYSPATH,
        },
    },
    core::{HSTRING, PCWSTR},
};

use crate::window::main_hwnd;

static UI_SPANISH: AtomicBool = AtomicBool::new(true);

/// Idioma de los diálogos nativos (títulos y filtros).
pub fn set_dialog_language_spanish(spanish: bool) {
    UI_SPANISH.store(spanish, Ordering::Relaxed);
}

fn tr(es: &'static str, en: &'static str) -> &'static str {
    if UI_SPANISH.load(Ordering::Relaxed) { es } else { en }
}

/// Filtro de archivos `(nombre, patrón)`.
type Filter = (&'static str, &'static str);

fn item_path(item: &IShellItem) -> Option<PathBuf> {
    unsafe {
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn set_filters(dialog_filters: &[Filter]) -> (Vec<HSTRING>, Vec<COMDLG_FILTERSPEC>) {
    let mut storage = Vec::with_capacity(dialog_filters.len() * 2);
    for (name, spec) in dialog_filters {
        storage.push(HSTRING::from(*name));
        storage.push(HSTRING::from(*spec));
    }
    let specs = storage
        .chunks(2)
        .map(|pair| COMDLG_FILTERSPEC {
            pszName: PCWSTR(pair[0].as_ptr()),
            pszSpec: PCWSTR(pair[1].as_ptr()),
        })
        .collect();
    (storage, specs)
}

/// Diálogo nativo "Abrir" (modal respecto de la ventana principal, para que no reciba clics mientras tanto).
fn open_dialog(title: &str, filters: &[Filter], multi: bool) -> Vec<PathBuf> {
    unsafe {
        let Ok(dialog): Result<IFileOpenDialog, _> =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        if multi && let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_ALLOWMULTISELECT);
        }
        let (_keep, specs) = set_filters(filters);
        let _ = dialog.SetFileTypes(&specs);
        let _ = dialog.SetTitle(&HSTRING::from(title));
        if dialog.Show(main_hwnd()).is_err() {
            return Vec::new();
        }
        let Ok(results) = dialog.GetResults() else {
            return Vec::new();
        };
        let count = results.GetCount().unwrap_or(0);
        (0..count)
            .filter_map(|i| results.GetItemAt(i).ok())
            .filter_map(|item| item_path(&item))
            .collect()
    }
}

/// Diálogo nativo "Guardar como".
fn save_dialog(title: &str, filters: &[Filter], ext: &str, suggested: &str) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;
        let (_keep, specs) = set_filters(filters);
        let _ = dialog.SetFileTypes(&specs);
        let _ = dialog.SetDefaultExtension(&HSTRING::from(ext));
        let _ = dialog.SetFileName(&HSTRING::from(suggested));
        let _ = dialog.SetTitle(&HSTRING::from(title));
        dialog.Show(main_hwnd()).ok()?;
        let item = dialog.GetResult().ok()?;
        item_path(&item)
    }
}

/// Quita una extensión conocida al final del nombre sin importar mayúsculas (`Doc.PDF` → `Doc`).
fn strip_known_ext(name: &str) -> &str {
    let mut out = name.trim();
    loop {
        let lower = out.to_ascii_lowercase();
        let mut changed = false;
        for ext in [".pdf", ".notebook", ".cuaderno", ".zip"] {
            if lower.ends_with(ext) && out.len() > ext.len() {
                out = &out[..out.len() - ext.len()];
                changed = true;
            }
        }
        if !changed {
            return out;
        }
    }
}

/// Abre el diálogo nativo filtrado a archivos PDF.
pub fn pick_pdf_file() -> Option<PathBuf> {
    open_dialog(
        tr("Abrir PDF en GraphitePDF", "Open PDF in GraphitePDF"),
        &[(tr("Documentos PDF (*.pdf)", "PDF documents (*.pdf)"), "*.pdf")],
        false,
    )
    .into_iter()
    .next()
}

/// Abre el diálogo nativo para PDFs y cuadernos `.notebook` (Ctrl+O).
pub fn pick_document_files() -> Vec<PathBuf> {
    open_dialog(
        tr("Abrir en GraphitePDF", "Open in GraphitePDF"),
        &[
            (
                tr("PDF y cuadernos (*.pdf; *.notebook)", "PDF and notebooks (*.pdf; *.notebook)"),
                "*.pdf;*.notebook;*.cuaderno",
            ),
            (tr("Documentos PDF (*.pdf)", "PDF documents (*.pdf)"), "*.pdf"),
            (tr("Cuadernos (*.notebook)", "Notebooks (*.notebook)"), "*.notebook;*.cuaderno"),
        ],
        true,
    )
}

/// Abre el diálogo nativo filtrado a archivos `.notebook`.
pub fn pick_notebook_file() -> Option<PathBuf> {
    open_dialog(
        tr("Abrir cuaderno", "Open notebook"),
        &[(tr("Cuadernos (*.notebook)", "Notebooks (*.notebook)"), "*.notebook;*.cuaderno")],
        false,
    )
    .into_iter()
    .next()
}

/// Selección múltiple para importar `.notebook` y/o `.zip`.
pub fn pick_import_notebooks() -> Vec<PathBuf> {
    open_dialog(
        tr("Importar cuadernos", "Import notebooks"),
        &[
            (
                tr("Cuadernos y respaldos (*.notebook; *.zip)", "Notebooks and backups (*.notebook; *.zip)"),
                "*.notebook;*.cuaderno;*.zip",
            ),
            (tr("Cuadernos (*.notebook)", "Notebooks (*.notebook)"), "*.notebook;*.cuaderno"),
            (tr("Respaldos ZIP (*.zip)", "ZIP backups (*.zip)"), "*.zip"),
        ],
        true,
    )
}

/// "Guardar como" para archivos `.notebook`.
pub fn save_notebook_file(default_name: &str) -> Option<PathBuf> {
    let name = format!("{}.notebook", strip_known_ext(default_name));
    save_dialog(
        tr("Guardar cuaderno", "Save notebook"),
        &[(tr("Cuadernos (*.notebook)", "Notebooks (*.notebook)"), "*.notebook")],
        "notebook",
        &name,
    )
}

/// "Guardar como" para un respaldo `.zip`.
pub fn save_zip_file(default_name: &str) -> Option<PathBuf> {
    let name = format!("{}.zip", strip_known_ext(default_name));
    save_dialog(
        tr("Exportar cuadernos", "Export notebooks"),
        &[(tr("Respaldo ZIP (*.zip)", "ZIP backup (*.zip)"), "*.zip")],
        "zip",
        &name,
    )
}

/// "Guardar como" para exportar a `.pdf`.
pub fn save_pdf_file(default_name: &str) -> Option<PathBuf> {
    let name = format!("{}.pdf", strip_known_ext(default_name));
    save_dialog(
        tr("Exportar PDF", "Export PDF"),
        &[(tr("Documento PDF (*.pdf)", "PDF document (*.pdf)"), "*.pdf")],
        "pdf",
        &name,
    )
}

#[cfg(test)]
mod tests {
    use super::strip_known_ext;

    #[test]
    fn strips_extensions_case_insensitively() {
        assert_eq!(strip_known_ext("Doc.PDF"), "Doc");
        assert_eq!(strip_known_ext("Apuntes.pdf.notebook"), "Apuntes");
        assert_eq!(strip_known_ext("Sin extension"), "Sin extension");
        assert_eq!(strip_known_ext(".pdf"), ".pdf");
    }
}
