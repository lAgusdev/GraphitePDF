use std::path::PathBuf;

use windows::{
    Win32::{
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FileOpenDialog, FileSaveDialog,
                IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                IDNO, IDYES, MB_ICONWARNING, MB_YESNOCANCEL, MessageBoxW,
            },
        },
    },
    core::{PCWSTR, w},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavePromptChoice {
    Yes,
    No,
    Cancel,
}

/// Pregunta nativa de Windows al cerrar si hay cuadernos nuevos con cambios sin guardar.
pub fn confirm_unsaved_changes() -> SavePromptChoice {
    let res = unsafe {
        MessageBoxW(
            None,
            w!("Tenés cambios sin guardar en uno o más cuadernos.\n¿Querés guardarlos antes de salir?"),
            w!("GraphitePDF"),
            MB_YESNOCANCEL | MB_ICONWARNING,
        )
    };
    if res == IDYES {
        SavePromptChoice::Yes
    } else if res == IDNO {
        SavePromptChoice::No
    } else {
        SavePromptChoice::Cancel
    }
}

fn pick_file(title: PCWSTR, filter_name: PCWSTR, filter_spec: PCWSTR) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;

        let filters = [COMDLG_FILTERSPEC {
            pszName: filter_name,
            pszSpec: filter_spec,
        }];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetTitle(title);

        dialog.Show(None).ok()?;

        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));

        path_str.map(PathBuf::from)
    }
}

/// Abre el diálogo nativo moderno de Windows 11 filtrado a archivos PDF.
pub fn pick_pdf_file() -> Option<PathBuf> {
    pick_file(
        w!("Abrir PDF en GraphitePDF"),
        w!("Documentos PDF (*.pdf)"),
        w!("*.pdf"),
    )
}

/// Abre el diálogo nativo moderno de Windows 11 filtrado a archivos `.notebook`.
pub fn pick_notebook_file() -> Option<PathBuf> {
    pick_file(
        w!("Abrir notebook en GraphitePDF"),
        w!("GraphitePDF Notebooks (*.notebook)"),
        w!("*.notebook"),
    )
}

/// Abre el diálogo nativo Guardar como de Windows 11 para archivos `.notebook`.
pub fn save_notebook_file(default_name: &str) -> Option<PathBuf> {
    let clean_name = default_name
        .trim_end_matches(".pdf")
        .trim_end_matches(".notebook")
        .trim_end_matches(".cuaderno");
    let suggested: Vec<u16> = format!("{clean_name}.notebook")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;

        let filters = [COMDLG_FILTERSPEC {
            pszName: w!("GraphitePDF Notebooks (*.notebook)"),
            pszSpec: w!("*.notebook"),
        }];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetDefaultExtension(w!("notebook"));
        let _ = dialog.SetFileName(PCWSTR(suggested.as_ptr()));
        let _ = dialog.SetTitle(w!("Guardar notebook"));

        dialog.Show(None).ok()?;

        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));

        path_str.map(PathBuf::from)
    }
}

/// Abre el diálogo nativo de Windows 11 con selección múltiple para importar `.notebook` y/o `.zip`.
pub fn pick_import_notebooks() -> Vec<PathBuf> {
    unsafe {
        let Ok(dialog): Result<IFileOpenDialog, _> =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };

        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_ALLOWMULTISELECT);
        }

        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("Cuadernos y respaldos (*.notebook; *.zip)"),
                pszSpec: w!("*.notebook;*.zip"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("Notebooks (*.notebook)"),
                pszSpec: w!("*.notebook"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("Respaldos ZIP (*.zip)"),
                pszSpec: w!("*.zip"),
            },
        ];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetTitle(w!("Importar cuadernos"));

        if dialog.Show(None).is_err() {
            return Vec::new();
        }

        let Ok(results) = dialog.GetResults() else {
            return Vec::new();
        };
        let count = results.GetCount().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(item) = results.GetItemAt(i)
                && let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH)
            {
                if let Ok(s) = pwstr.to_string() {
                    out.push(PathBuf::from(s));
                }
                CoTaskMemFree(Some(pwstr.0 as *const _));
            }
        }
        out
    }
}

/// Abre el diálogo nativo Guardar como de Windows 11 para exportar un respaldo `.zip`.
pub fn save_zip_file(default_name: &str) -> Option<PathBuf> {
    let clean_name = default_name.trim_end_matches(".zip");
    let suggested: Vec<u16> = format!("{clean_name}.zip")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;

        let filters = [COMDLG_FILTERSPEC {
            pszName: w!("Respaldo ZIP (*.zip)"),
            pszSpec: w!("*.zip"),
        }];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetDefaultExtension(w!("zip"));
        let _ = dialog.SetFileName(PCWSTR(suggested.as_ptr()));
        let _ = dialog.SetTitle(w!("Exportar cuadernos"));

        dialog.Show(None).ok()?;

        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));

        path_str.map(PathBuf::from)
    }
}

/// Abre el diálogo nativo Guardar como de Windows 11 para exportar a `.pdf`.
pub fn save_pdf_file(default_name: &str) -> Option<PathBuf> {
    let clean_name = default_name
        .trim_end_matches(".pdf")
        .trim_end_matches(".notebook");
    let suggested: Vec<u16> = format!("{clean_name}.pdf")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;

        let filters = [COMDLG_FILTERSPEC {
            pszName: w!("PDF Document (*.pdf)"),
            pszSpec: w!("*.pdf"),
        }];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetDefaultExtension(w!("pdf"));
        let _ = dialog.SetFileName(PCWSTR(suggested.as_ptr()));
        let _ = dialog.SetTitle(w!("Exportar PDF"));

        dialog.Show(None).ok()?;

        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));

        path_str.map(PathBuf::from)
    }
}
