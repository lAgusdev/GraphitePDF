use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{
    LibraryStore, allocate_internal_notebook_path,
    hash::hash_file_blake3,
    paths::{internal_pdfs_dir, sanitize_file_name},
    storage::{read_notebook_pdf_link, relink_notebook_pdf},
};

/// Tope por entrada descomprimida (protege contra "zip bombs").
const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Carpeta dentro del `.zip` donde viajan los PDFs vinculados.
const PDF_DIR: &str = "_pdfs";

/// Item listo para exportar dentro de un respaldo `.zip`.
#[derive(Debug, Clone)]
pub struct ExportItem {
    /// Ruta de carpetas de la biblioteca (`["Facultad", "Parciales"]`), vacía si está en la raíz.
    pub folder_path: Vec<String>,
    /// Ruta actual del archivo `.notebook` en disco.
    pub path: PathBuf,
    /// Título del cuaderno.
    pub title: String,
}

/// Resultado de exportar o importar: cuántos se procesaron y qué falló (sin cortar el resto).
#[derive(Debug, Default, Clone)]
pub struct ArchiveReport {
    pub count: usize,
    pub pdfs: usize,
    pub errors: Vec<String>,
}

/// Empaqueta los `.notebook` elegidos en un `.zip`, respetando su jerarquía de carpetas e
/// incluyendo los PDFs vinculados (una sola copia por contenido).
pub fn export_notebooks_to_zip(zip_path: &Path, items: &[ExportItem]) -> Result<ArchiveReport, String> {
    if items.is_empty() {
        return Err("No hay cuadernos seleccionados para exportar".to_string());
    }

    // Escribimos a un temporal y renombramos al final: un fallo no deja un .zip a medias
    let tmp_path = zip_path.with_extension("zip.part");
    let file = File::create(&tmp_path).map_err(|e| format!("No se pudo crear el .zip: {e}"))?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    let stored = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(true);

    let mut report = ArchiveReport::default();
    let mut used_names = HashSet::new();
    let mut packed_pdfs = HashSet::new();

    for item in items {
        if !item.path.exists() {
            report.errors.push(format!("{}: el archivo ya no existe", item.title));
            continue;
        }
        let prefix: String = item
            .folder_path
            .iter()
            .map(|f| format!("{}/", sanitize_file_name(f, "Carpeta")))
            .collect();
        let base_title = sanitize_file_name(&item.title, "Notebook");
        let mut entry_name = format!("{prefix}{base_title}.notebook");
        let mut suffix = 2usize;
        while !used_names.insert(entry_name.to_lowercase()) {
            entry_name = format!("{prefix}{base_title}-{suffix}.notebook");
            suffix += 1;
        }

        let res = (|| -> Result<(), String> {
            let mut src = File::open(&item.path).map_err(|e| e.to_string())?;
            writer.start_file(&entry_name, options).map_err(|e| e.to_string())?;
            io::copy(&mut src, &mut writer).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if let Err(e) = res {
            report.errors.push(format!("{}: {e}", item.title));
            continue;
        }
        report.count += 1;

        // PDF vinculado: viaja una sola vez por contenido (hash)
        if let Some((Some(pdf_path), hash)) = read_notebook_pdf_link(&item.path) {
            let pdf = PathBuf::from(&pdf_path);
            if !pdf.exists() {
                continue;
            }
            let hash = match hash {
                Some(h) => h,
                None => match hash_file_blake3(&pdf) {
                    Ok(h) => h,
                    Err(_) => continue,
                },
            };
            if !packed_pdfs.insert(hash.clone()) {
                continue;
            }
            let res = (|| -> Result<(), String> {
                let mut src = File::open(&pdf).map_err(|e| e.to_string())?;
                // Los PDF ya vienen comprimidos: guardarlos sin recomprimir es mucho más rápido
                writer
                    .start_file(format!("{PDF_DIR}/{hash}.pdf"), stored)
                    .map_err(|e| e.to_string())?;
                io::copy(&mut src, &mut writer).map_err(|e| e.to_string())?;
                Ok(())
            })();
            match res {
                Ok(()) => report.pdfs += 1,
                Err(e) => report.errors.push(format!("PDF de {}: {e}", item.title)),
            }
        }
    }

    writer
        .finish()
        .map_err(|e| format!("Error cerrando el .zip: {e}"))?;
    if report.count == 0 {
        let _ = fs::remove_file(&tmp_path);
        return Err(report
            .errors
            .first()
            .cloned()
            .unwrap_or_else(|| "No se exportó ningún cuaderno".to_string()));
    }
    let _ = fs::remove_file(zip_path);
    fs::rename(&tmp_path, zip_path).map_err(|e| format!("No se pudo guardar el .zip: {e}"))?;
    Ok(report)
}

/// Importa uno o varios `.notebook` o archivos `.zip` hacia el almacenamiento interno,
/// recreando la jerarquía de carpetas y restaurando los PDFs incluidos.
pub fn import_notebooks_from_paths(
    paths: &[PathBuf],
    library: Option<&LibraryStore>,
    default_folder_id: Option<i64>,
) -> ArchiveReport {
    let mut report = ArchiveReport::default();
    for path in paths {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if ext == "zip" {
            if let Err(e) = import_single_zip(path, library, default_folder_id, &mut report) {
                report.errors.push(format!("{name}: {e}"));
            }
        } else if ext == "notebook" || ext == "cuaderno" {
            match import_single_notebook_file(path, library, default_folder_id) {
                Ok(()) => report.count += 1,
                Err(e) => report.errors.push(format!("{name}: {e}")),
            }
        }
    }
    report
}

fn register(library: Option<&LibraryStore>, dest: &Path, folder_id: Option<i64>) {
    let final_title = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Notebook")
        .to_string();
    if let Some(lib) = library {
        lib.record_recent(dest, &final_title, "notebook", folder_id);
        if folder_id.is_some() {
            lib.set_recent_folder(dest, folder_id);
        }
    }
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
    fs::copy(src, &dest).map_err(|e| format!("No se pudo copiar: {e}"))?;
    register(library, &dest, folder_id);
    Ok(())
}

/// Extrae una entrada a `dest` respetando el tope de tamaño (borra el parcial si falla).
fn extract_entry(entry: &mut impl Read, declared: u64, dest: &Path) -> Result<(), String> {
    if declared > MAX_ENTRY_BYTES {
        return Err("entrada demasiado grande".into());
    }
    let res = (|| -> Result<(), String> {
        let mut out = File::create(dest).map_err(|e| e.to_string())?;
        let copied = io::copy(&mut entry.take(MAX_ENTRY_BYTES + 1), &mut out).map_err(|e| e.to_string())?;
        if copied > MAX_ENTRY_BYTES {
            return Err("entrada demasiado grande".into());
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(dest);
    }
    res
}

fn import_single_zip(
    zip_path: &Path,
    library: Option<&LibraryStore>,
    default_folder_id: Option<i64>,
    report: &mut ArchiveReport,
) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| format!("No se pudo abrir el .zip: {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Archivo .zip inválido: {e}"))?;

    // 1) PDFs incluidos → carpeta interna (nombre = hash, así no se duplican)
    let pdf_dir = internal_pdfs_dir();
    let mut restored_pdfs: Vec<(String, PathBuf)> = Vec::new();
    for i in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(i) else { continue };
        let Some(enclosed) = entry.enclosed_name() else { continue };
        let mut comps = enclosed.components();
        let is_pdf_dir = comps
            .next()
            .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case(PDF_DIR));
        if !is_pdf_dir || entry.is_dir() {
            continue;
        }
        let Some(hash) = enclosed.file_stem().and_then(|s| s.to_str()).map(|s| s.to_string()) else {
            continue;
        };
        if !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let dest = pdf_dir.join(format!("{hash}.pdf"));
        if !dest.exists() {
            let size = entry.size();
            if let Err(e) = extract_entry(&mut entry, size, &dest) {
                report.errors.push(format!("PDF {hash}: {e}"));
                continue;
            }
            report.pdfs += 1;
        }
        restored_pdfs.push((hash, dest));
    }

    // 2) Cuadernos, recreando toda la jerarquía de carpetas
    for i in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(i) else {
            report.errors.push(format!("Entrada {i} ilegible"));
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else { continue };
        let ext = enclosed
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext != "notebook" && ext != "cuaderno" {
            continue;
        }
        let title = enclosed
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Notebook")
            .to_string();

        let segments: Vec<String> = enclosed
            .parent()
            .map(|p| {
                p.components()
                    .map(|c| c.as_os_str().to_string_lossy().to_string())
                    .filter(|s| !s.trim().is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let folder_id = match library {
            Some(lib) if !segments.is_empty() => {
                lib.ensure_folder_path(&segments, default_folder_id).or(default_folder_id)
            }
            _ => default_folder_id,
        };

        let dest = allocate_internal_notebook_path(&title);
        let size = entry.size();
        if let Err(e) = extract_entry(&mut entry, size, &dest) {
            report.errors.push(format!("{title}: {e}"));
            continue;
        }

        // Si el PDF original no está en esta PC pero vino en el respaldo, lo vinculamos
        if let Some((pdf_path, Some(hash))) = read_notebook_pdf_link(&dest) {
            let missing = pdf_path.as_ref().is_none_or(|p| !Path::new(p).exists());
            if missing
                && let Some((_, restored)) = restored_pdfs.iter().find(|(h, _)| *h == hash)
            {
                let _ = relink_notebook_pdf(&dest, restored);
            }
        }

        register(library, &dest, folder_id);
        report.count += 1;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NotebookSnapshot, load_notebook, save_notebook};

    #[test]
    fn zip_roundtrip_keeps_hierarchy_and_pdf() {
        let root = std::env::temp_dir().join(format!("graphite_zip_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        // Aislamos %APPDATA% para no tocar la biblioteca real
        unsafe {
            std::env::set_var("APPDATA", root.join("appdata"));
        }

        let pdf = root.join("doc.pdf");
        fs::write(&pdf, b"%PDF-1.4 fake").unwrap();
        let hash = hash_file_blake3(&pdf).unwrap();
        let nb = root.join("Apuntes.notebook");
        save_notebook(
            &nb,
            &NotebookSnapshot {
                title: "Apuntes".into(),
                page_count: 1,
                pdf_path: Some(pdf.to_string_lossy().to_string()),
                pdf_blake3: Some(hash.clone()),
                ..Default::default()
            },
        )
        .unwrap();

        let zip = root.join("backup.zip");
        let rep = export_notebooks_to_zip(
            &zip,
            &[ExportItem {
                folder_path: vec!["Facultad".into(), "Parciales".into()],
                path: nb.clone(),
                title: "Apuntes".into(),
            }],
        )
        .unwrap();
        assert_eq!((rep.count, rep.pdfs), (1, 1));

        // Simulamos otra PC: el PDF original ya no está
        fs::remove_file(&pdf).unwrap();
        let lib = LibraryStore::open_in_memory().unwrap();
        let rep = import_notebooks_from_paths(&[zip], Some(&lib), None);
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(rep.count, 1);

        let recents = lib.list_recents(None, None);
        assert_eq!(recents.len(), 1);
        let folder = recents[0].folder_id.unwrap();
        assert_eq!(lib.folder_path(folder), vec!["Facultad".to_string(), "Parciales".to_string()]);
        let restored = load_notebook(Path::new(&recents[0].path)).unwrap();
        let restored_pdf = PathBuf::from(restored.pdf_path.unwrap());
        assert!(restored_pdf.exists());
        assert!(restored_pdf.to_string_lossy().contains(&hash));

        let _ = fs::remove_dir_all(&root);
    }
}
