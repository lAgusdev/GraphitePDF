use std::{
    fs::File,
    io::{BufReader, Read},
    path::Path,
};

/// Calcula el hash criptográfico `blake3` de un archivo en streaming (usa solo 64 KB de RAM).
pub fn hash_file_blake3(path: &Path) -> Result<String, String> {
    let file = File::open(path).map_err(|e| format!("No se pudo abrir archivo para hash: {e}"))?;
    let mut reader = BufReader::new(file);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Error leyendo archivo para hash: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    Ok(hasher.finalize().to_hex().to_string())
}
