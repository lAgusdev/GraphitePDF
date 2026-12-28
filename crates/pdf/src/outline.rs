use std::{collections::HashMap, path::Path};

use lopdf::{Dictionary, Document as LoDoc, Object, ObjectId, decode_text_string};

/// Entrada del índice (marcadores) del PDF.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineItem {
    pub title: String,
    /// Índice de página (0-based) en el PDF original.
    pub page: u32,
    /// Nivel de anidamiento (0 = raíz).
    pub level: u32,
}

/// Texto y estructura del PDF que se calculan en segundo plano al abrirlo.
#[derive(Debug, Clone, Default)]
pub struct PdfInfo {
    pub outline: Vec<OutlineItem>,
    /// Texto plano de cada página (para buscar). Vacío si el PDF no tiene texto (escaneado).
    pub page_texts: Vec<String>,
}

/// Filtra flujos pesados que no aportan ni texto ni índice (imágenes, fuentes binarias, metadatos)
/// para evitar que `lopdf` multiplique el consumo de RAM en PDFs escaneados o con muchas fotos.
fn filter_for_text_and_outline(id: ObjectId, obj: &mut Object) -> Option<(ObjectId, Object)> {
    if let Object::Stream(stream) = obj {
        let skip_subtype = stream
            .dict
            .get(b"Subtype")
            .ok()
            .and_then(|v| v.as_name().ok())
            .is_some_and(|n| matches!(n, b"Image" | b"Type1C" | b"CIDFontType0C" | b"OpenType" | b"XML"));
        let skip_type = stream
            .dict
            .get(b"Type")
            .ok()
            .and_then(|v| v.as_name().ok())
            .is_some_and(|n| n == b"Metadata");
        let skip_font_binary = stream.dict.has(b"Length1");
        if skip_subtype || skip_type || skip_font_binary {
            return None;
        }
        // Los streams no pueden existir dentro de `ObjStm` (PDF §7.5.7); fuera de `ObjStm`
        // `lopdf` descarta el valor devuelto y conserva `obj` sin necesidad de clonar el buffer.
        return Some((id, Object::Null));
    }
    Some((id, obj.clone()))
}

/// Lee índice y texto del PDF (lento en PDFs grandes: llamar desde un hilo de fondo).
pub fn read_pdf_info(path: &Path) -> Result<PdfInfo, String> {
    let doc = LoDoc::load_filtered(path, filter_for_text_and_outline)
        .map_err(|e| format!("No se pudo leer el PDF: {e}"))?;
    let pages = doc.get_pages();
    let page_of: HashMap<ObjectId, u32> = pages.iter().map(|(n, id)| (*id, n - 1)).collect();
    let outline = read_outline(&doc, &page_of);
    let page_texts = pages
        .keys()
        .map(|n| {
            doc.extract_text(&[*n])
                .map(|t| normalize_ws(&t))
                .unwrap_or_default()
        })
        .collect();
    Ok(PdfInfo { outline, page_texts })
}

fn normalize_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

fn deref<'a>(doc: &'a LoDoc, o: &'a Object) -> &'a Object {
    doc.dereference(o).map(|(_, o)| o).unwrap_or(o)
}

fn read_outline(doc: &LoDoc, page_of: &HashMap<ObjectId, u32>) -> Vec<OutlineItem> {
    let mut out = Vec::new();
    let Ok(catalog) = doc.catalog() else { return out };
    let Ok(outlines) = catalog.get(b"Outlines").map(|o| deref(doc, o)) else {
        return out;
    };
    let Ok(outlines) = outlines.as_dict() else { return out };
    if let Ok(first) = outlines.get(b"First").and_then(|o| o.as_reference()) {
        walk(doc, first, 0, page_of, &mut out, &mut 0);
    }
    out
}

fn walk(
    doc: &LoDoc,
    first: ObjectId,
    level: u32,
    page_of: &HashMap<ObjectId, u32>,
    out: &mut Vec<OutlineItem>,
    guard: &mut usize,
) {
    let mut cursor = Some(first);
    while let Some(id) = cursor {
        *guard += 1;
        // Protección contra índices circulares o enormes
        if *guard > 20_000 || level > 32 {
            return;
        }
        let Ok(item) = doc.get_dictionary(id) else { return };
        let title = item
            .get(b"Title")
            .map(|t| deref(doc, t))
            .ok()
            .and_then(|t| decode_text_string(t).ok())
            .unwrap_or_default();
        if let Some(page) = destination_page(doc, item, page_of) {
            out.push(OutlineItem {
                title: title.trim().to_string(),
                page,
                level,
            });
        }
        if let Ok(child) = item.get(b"First").and_then(|o| o.as_reference()) {
            walk(doc, child, level + 1, page_of, out, guard);
        }
        cursor = item.get(b"Next").and_then(|o| o.as_reference()).ok();
    }
}

fn destination_page(doc: &LoDoc, item: &Dictionary, page_of: &HashMap<ObjectId, u32>) -> Option<u32> {
    let dest = if let Ok(d) = item.get(b"Dest") {
        deref(doc, d).clone()
    } else {
        let action = deref(doc, item.get(b"A").ok()?).as_dict().ok()?;
        if action.get(b"S").ok()?.as_name().ok()? != b"GoTo" {
            return None;
        }
        deref(doc, action.get(b"D").ok()?).clone()
    };
    resolve_dest(doc, &dest, page_of, 0)
}

fn resolve_dest(doc: &LoDoc, dest: &Object, page_of: &HashMap<ObjectId, u32>, depth: u32) -> Option<u32> {
    if depth > 4 {
        return None;
    }
    match dest {
        Object::Array(arr) => {
            let first = arr.first()?;
            match first {
                Object::Reference(id) => page_of.get(id).copied(),
                Object::Integer(n) => u32::try_from(*n).ok(),
                _ => None,
            }
        }
        Object::Dictionary(d) => resolve_dest(doc, deref(doc, d.get(b"D").ok()?), page_of, depth + 1),
        Object::Name(name) | Object::String(name, _) => {
            let target = named_destination(doc, name)?;
            resolve_dest(doc, &target, page_of, depth + 1)
        }
        Object::Reference(_) => resolve_dest(doc, deref(doc, dest), page_of, depth + 1),
        _ => None,
    }
}

/// Busca un destino con nombre en `/Dests` (PDF 1.1) o en el árbol `/Names /Dests`.
fn named_destination(doc: &LoDoc, name: &[u8]) -> Option<Object> {
    let catalog = doc.catalog().ok()?;
    if let Ok(dests) = catalog.get(b"Dests").map(|o| deref(doc, o))
        && let Ok(d) = dests.as_dict()
        && let Ok(v) = d.get(name)
    {
        return Some(deref(doc, v).clone());
    }
    let names = deref(doc, catalog.get(b"Names").ok()?).as_dict().ok()?;
    let root = deref(doc, names.get(b"Dests").ok()?).as_dict().ok()?;
    search_name_tree(doc, root, name, 0)
}

fn search_name_tree(doc: &LoDoc, node: &Dictionary, name: &[u8], depth: u32) -> Option<Object> {
    if depth > 24 {
        return None;
    }
    if let Ok(names) = node.get(b"Names").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
        for pair in names.chunks(2) {
            if let [Object::String(k, _), v] = pair
                && k.as_slice() == name
            {
                return Some(deref(doc, v).clone());
            }
        }
    }
    if let Ok(kids) = node.get(b"Kids").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
        for kid in kids {
            if let Ok(k) = deref(doc, kid).as_dict()
                && let Some(found) = search_name_tree(doc, k, name, depth + 1)
            {
                return Some(found);
            }
        }
    }
    None
}

/// Resultado de búsqueda: página y fragmento de contexto.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub page: u32,
    pub snippet: String,
}

fn fold(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            c => c,
        })
        .collect()
}

/// Busca `query` (sin distinguir mayúsculas ni tildes) en el texto de cada página.
pub fn search_pages(page_texts: &[String], query: &str, max_hits: usize) -> Vec<SearchHit> {
    let q = fold(query.trim());
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let qn: Vec<char> = q.chars().collect();
    for (page, text) in page_texts.iter().enumerate() {
        let folded = fold(text);
        // Se busca con cada tecla: la mayoría de las páginas se descarta sin armar las listas
        if !folded.contains(&q) {
            continue;
        }
        let folded: Vec<char> = folded.chars().collect();
        let original: Vec<char> = text.chars().collect();
        // `fold` conserva la cantidad de caracteres salvo minúsculas expandidas (raro): usamos el menor
        let mut i = 0;
        while i + qn.len() <= folded.len() {
            if folded[i..i + qn.len()] == qn[..] {
                let from = i.saturating_sub(30).min(original.len());
                let to = (i + qn.len() + 40).min(original.len());
                let mut snippet: String = original[from..to].iter().collect();
                if from > 0 {
                    snippet.insert(0, '…');
                }
                if to < original.len() {
                    snippet.push('…');
                }
                hits.push(SearchHit { page: page as u32, snippet });
                if hits.len() >= max_hits {
                    return hits;
                }
                i += qn.len().max(1);
            } else {
                i += 1;
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ignores_case_and_accents() {
        let pages = vec!["Introducción a la Física".to_string(), "nada".into(), "FISICA cuántica".into()];
        let hits = search_pages(&pages, "fisica", 10);
        assert_eq!(hits.iter().map(|h| h.page).collect::<Vec<_>>(), vec![0, 2]);
        assert!(hits[0].snippet.contains("Física"));
    }

    #[test]
    fn filtered_load_skips_images_and_keeps_text_and_outline() {
        use lopdf::{Stream, content::{Content, Operation}, dictionary};

        let mut doc = LoDoc::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let img_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 1,
                "Height" => 1,
            },
            vec![0xFF; 64 * 1024],
        ));
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "XObject" => dictionary! { "Im1" => img_id },
        });
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Tj", vec![Object::string_literal("Hola Graphite")]),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let outline_item_id = doc.add_object(dictionary! {
            "Title" => Object::string_literal("Capitulo 1"),
            "Dest" => vec![page_id.into(), Object::Name(b"Fit".to_vec())],
        });
        let outlines_id = doc.add_object(dictionary! {
            "Type" => "Outlines",
            "First" => outline_item_id,
            "Last" => outline_item_id,
            "Count" => 1,
        });
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
            "Outlines" => outlines_id,
        });
        doc.trailer.set("Root", catalog_id);

        let tmp = std::env::temp_dir().join("graphite_test_filtered_pdf.pdf");
        doc.save(&tmp).unwrap();
        let info = read_pdf_info(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(info.outline.len(), 1);
        assert_eq!(info.outline[0].title, "Capitulo 1");
        assert_eq!(info.outline[0].page, 0);
        assert!(info.page_texts.first().is_some_and(|t| t.contains("Hola Graphite")));
    }
}
