use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{LibraryStore, allocate_internal_notebook_path};

/// Item listo para exportar dentro de un respaldo `.zip`.
#[derive(Debug, Clone)]
pub struct ExportItem {
    /// Nombre de la carpeta de la app (si pertenece a alguna).
    pub folder_name: Option<String>,
    /// Ruta actual del archivo `.notebook` en disco.
    pub path: PathBuf,
    /// Título del cuaderno.
    pub title: String,
}

fn sanitize_segment(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    if cleaned.is_empty() {
        "Notebook".to_string()
    } else {
        cleaned
    }
}

/// Empaqueta los `.notebook` elegidos en un archivo `.zip`, respetando sus carpetas.
pub fn export_notebooks_to_zip(zip_path: &Path, items: &[ExportItem]) -> Result<usize, String> {
    if items.is_empty() {
        return Err("No hay cuadernos seleccionados para exportar".to_string());
    }

    let file = File::create(zip_path).map_err(|e| format!("No se pudo crear el .zip: {e}"))?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut used_names = HashSet::new();
    let mut exported = 0usize;

    for item in items {
        if !item.path.exists() {
            continue;
        }
        let bytes = fs::read(&item.path)
            .map_err(|e| format!("Error leyendo {}: {e}", item.title))?;

        let base_title = sanitize_segment(&item.title);
        let prefix = item
            .folder_name
            .as_deref()
            .map(|f| format!("{}/", sanitize_segment(f)))
            .unwrap_or_default();

        let mut entry_name = format!("{prefix}{base_title}.notebook");
        let mut suffix = 2usize;
        while !used_names.insert(entry_name.to_lowercase()) {
            entry_name = format!("{prefix}{base_title}-{suffix}.notebook");
            suffix += 1;
        }

        writer
            .start_file(&entry_name, options)
            .map_err(|e| format!("Error iniciando entrada .zip: {e}"))?;
        writer
            .write_all(&bytes)
            .map_err(|e| format!("Error escribiendo entrada .zip: {e}"))?;
        exported += 1;
    }

    writer
        .finish()
        .map_err(|e| format!("Error cerrando el .zip: {e}"))?;
    Ok(exported)
}

/// Importa uno o varios `.notebook` o archivos `.zip` (descomprimiendo sus `.notebook`)
/// hacia el almacenamiento interno `%APPDATA%\GraphitePDF\notebooks\`, recreando sus carpetas.
pub fn import_notebooks_from_paths(
    paths: &[PathBuf],
    library: Option<&LibraryStore>,
    default_folder_id: Option<i64>,
) -> Result<usize, String> {
    let mut imported = 0usize;

    for path in paths {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        if ext == "zip" {
            imported += import_single_zip(path, library, default_folder_id)?;
        } else if ext == "notebook" || ext == "cuaderno" {
            import_single_notebook_file(path, library, default_folder_id)?;
            imported += 1;
        }
    }

    Ok(imported)
}

fn import_single_notebook_file(
    src: &Path,
    library: Option<&LibraryStore>,
    folder_id: Option<i64>,
) -> Result<(), String> {
    let title = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Notebook")
        .to_string();
    let dest = allocate_internal_notebook_path(&title);
    fs::copy(src, &dest).map_err(|e| format!("No se pudo copiar {}: {e}", title))?;

    let final_title = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&title)
        .to_string();

    if let Some(lib) = library {
        lib.record_recent(&dest, &final_title, "notebook", folder_id);
        if folder_id.is_some() {
            lib.set_recent_folder(&dest, folder_id);
        }
    }
    Ok(())
}

fn import_single_zip(
    zip_path: &Path,
    library: Option<&LibraryStore>,
    default_folder_id: Option<i64>,
) -> Result<usize, String> {
    let file = File::open(zip_path).map_err(|e| format!("No se pudo abrir el .zip: {e}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| format!("Archivo .zip inválido: {e}"))?;

    let mut count = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Error leyendo entrada del .zip: {e}"))?;
        if entry.is_dir() {
            continue;
        }

        let enclosed = match entry.enclosed_name() {
            Some(p) => p.to_path_buf(),
            None => continue,
        };

        let ext = enclosed
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext != "notebook" && ext != "cuaderno" {
            continue;
        }

        // Si el .notebook venía dentro de una subcarpeta en el .zip, recreamos esa carpeta
        let mut folder_id = default_folder_id;
        if let Some(parent) = enclosed.parent()
            && let Some(folder_os) = parent.file_name()
            && let Some(folder_name) = folder_os.to_str()
            && !folder_name.trim().is_empty()
            && let Some(lib) = library
            && let Some(fid) = lib.create_folder(folder_name)
        {
            folder_id = Some(fid);
        }

        let title = enclosed
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Notebook")
            .to_string();

        let dest = allocate_internal_notebook_path(&title);
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("Error descomprimiendo {}: {e}", title))?;
        fs::write(&dest, &buf)
            .map_err(|e| format!("Error guardando {}: {e}", title))?;

        let final_title = dest
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&title)
            .to_string();

        if let Some(lib) = library {
            lib.record_recent(&dest, &final_title, "notebook", folder_id);
            if folder_id.is_some() {
                lib.set_recent_folder(&dest, folder_id);
            }
        }
        count += 1;
    }

    Ok(count)
}
