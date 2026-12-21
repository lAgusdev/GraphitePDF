use std::path::{Path, PathBuf};

/// Clave normalizada para comparar rutas en Windows (absoluta, sin `\\?\`, separadores `\`,
/// sin distinguir mayúsculas). Evita duplicados como `C:\Docs\A.pdf` y `c:/docs/a.PDF`.
pub fn path_key(path: &Path) -> String {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches('\\').to_lowercase()
}

/// `true` si ambas rutas apuntan al mismo archivo (comparación normalizada).
pub fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("GraphitePDF")
}

/// `%APPDATA%\GraphitePDF` (biblioteca, cuadernos internos y PDFs restaurados).
pub fn app_data_dir() -> PathBuf {
    let dir = env_dir("APPDATA");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `%LOCALAPPDATA%\GraphitePDF\logs` (registros de errores, no se sincronizan con el perfil).
pub fn logs_dir() -> PathBuf {
    let dir = env_dir("LOCALAPPDATA").join("logs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Carpeta interna para PDFs restaurados desde respaldos `.zip`.
pub fn internal_pdfs_dir() -> PathBuf {
    let dir = app_data_dir().join("pdfs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Reemplaza caracteres prohibidos en nombres de archivo de Windows.
pub fn sanitize_file_name(name: &str, fallback: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    // Nombres reservados de Windows
    let upper = cleaned.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    let reserved = matches!(stem, "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if cleaned.is_empty() || reserved {
        fallback.to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_ignore_case_and_separators() {
        assert_eq!(path_key(Path::new(r"C:\Docs\A.pdf")), path_key(Path::new("c:/docs/a.PDF")));
        assert!(same_path(Path::new(r"\\?\C:\x\y.pdf"), Path::new(r"C:\X\Y.PDF")));
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_file_name("a/b:c", "x"), "a_b_c");
        assert_eq!(sanitize_file_name("  ", "x"), "x");
        assert_eq!(sanitize_file_name("CON", "x"), "x");
        assert_eq!(sanitize_file_name("Notas.", "x"), "Notas");
    }
}
